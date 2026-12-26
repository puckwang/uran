//! 漏洞資料：每天由 OSV 的 bucket 下載，放在 volume，供 OSV-Scanner 離線比對

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use reqwest::header::{ETAG, IF_NONE_MATCH};
use tokio::io::AsyncWriteExt;

use crate::lockfile::Eco;
use crate::lookup::client;

pub const EVERY: Duration = Duration::from_secs(24 * 3600);
/// 超過這個時間沒有更新，結果要寫明資料過舊
pub const STALE: Duration = Duration::from_secs(3 * 24 * 3600);
/// 單一檔案的上限 (目前最大的 npm 約 226 MB)
const MAX_FILE: u64 = 1024 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(1800);

/// OSV-Scanner 2.3 讀取的位置：`<cache>/osv-scanner/<ecosystem>/all.zip`
pub fn path(data: &Path, eco: Eco) -> PathBuf {
    data.join("osv-scanner").join(eco.osv()).join("all.zip")
}

/// 上次確認是最新的時間 (檔案的 mtime)；沒有資料時是 `None`
pub fn checked(data: &Path, eco: Eco) -> Option<SystemTime> {
    std::fs::metadata(path(data, eco)).ok()?.modified().ok()
}

fn age(t: SystemTime) -> Duration {
    t.elapsed().unwrap_or_default()
}

/// 每個生態系的資料多久沒更新 (秒)；`None` 是還沒下載
pub fn ages(data: &Path) -> BTreeMap<Eco, Option<u64>> {
    Eco::ALL
        .into_iter()
        .map(|e| (e, checked(data, e).map(|t| age(t).as_secs())))
        .collect()
}

/// ZIP 的結尾紀錄：下載中斷或不是 ZIP 時不取代舊資料
async fn is_zip(file: &Path) -> bool {
    let Ok(bytes) = tail(file).await else { return false };
    bytes.windows(4).any(|w| w == b"PK\x05\x06")
}

async fn tail(file: &Path) -> std::io::Result<Vec<u8>> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let mut f = tokio::fs::File::open(file).await?;
    let len = f.metadata().await?.len();
    f.seek(std::io::SeekFrom::Start(len.saturating_sub(1024))).await?;
    let mut out = Vec::new();
    f.read_to_end(&mut out).await?;
    Ok(out)
}

/// 下載一個生態系的資料；沒有變時只更新檢查時間。先寫到暫存檔，完整才取代
pub async fn update(data: &Path, base: &str, eco: Eco) -> Result<(), String> {
    let target = path(data, eco);
    let dir = target.parent().ok_or("no parent directory")?;
    let io = |e: std::io::Error| format!("{}: {e}", eco.osv());
    tokio::fs::create_dir_all(dir).await.map_err(io)?;
    let tag_file = dir.join("etag");
    let old = match target.exists() {
        true => tokio::fs::read_to_string(&tag_file).await.ok(),
        false => None,
    };
    let client = client().timeout(TIMEOUT).build().map_err(|e| e.to_string())?;
    let mut req = client.get(format!("{base}/{}/all.zip", eco.osv()));
    if let Some(tag) = &old {
        req = req.header(IF_NONE_MATCH, tag);
    }
    let failed = |_| format!("{}: download failed", eco.osv());
    let mut res = req.send().await.map_err(failed)?;
    if res.status().as_u16() == 304 && old.is_some() {
        let file = std::fs::File::options().append(true).open(&target).map_err(io)?;
        return file.set_modified(SystemTime::now()).map_err(io);
    }
    if res.status().as_u16() != 200 {
        return Err(format!("{}: HTTP {}", eco.osv(), res.status().as_u16()));
    }
    let tag = res
        .headers()
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let part = dir.join("all.zip.part");
    let mut file = tokio::fs::File::create(&part).await.map_err(io)?;
    let mut size = 0;
    while let Some(chunk) = res.chunk().await.map_err(failed)? {
        size += chunk.len() as u64;
        if size > MAX_FILE {
            return Err(format!("{}: file too large", eco.osv()));
        }
        file.write_all(&chunk).await.map_err(io)?;
    }
    file.sync_all().await.map_err(io)?;
    drop(file);
    if !is_zip(&part).await {
        return Err(format!("{}: not a complete ZIP file", eco.osv()));
    }
    // 先刪 etag：在兩步之間中斷時，下次會重新下載，不會把舊資料當成最新
    let _ = tokio::fs::remove_file(&tag_file).await;
    tokio::fs::rename(&part, &target).await.map_err(io)?;
    if let Some(tag) = tag {
        tokio::fs::write(&tag_file, tag).await.map_err(io)?;
    }
    Ok(())
}

/// 到期的生態系各更新一次；回傳是否全部成功
pub async fn refresh(data: &Path, base: &str) -> bool {
    let mut ok = true;
    for eco in Eco::ALL {
        if checked(data, eco).is_some_and(|t| age(t) < EVERY) {
            continue;
        }
        match update(data, base, eco).await {
            Ok(()) => eprintln!("cressida: {} vulnerability data is up to date", eco.osv()),
            Err(e) => {
                eprintln!("cressida: vulnerability data: {e}");
                ok = false;
            }
        }
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path as url_path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn zip(extra: &str) -> Vec<u8> {
        [extra.as_bytes(), b"PK\x05\x06", &[0; 18]].concat()
    }

    #[tokio::test]
    async fn keeps_the_old_file_unless_the_new_one_is_complete() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let get = |r: ResponseTemplate| Mock::given(method("GET")).and(url_path("/npm/all.zip")).respond_with(r);
        {
            let _ok = get(ResponseTemplate::new(200)
                .insert_header("etag", "\"1\"")
                .set_body_bytes(zip("one")))
            .mount_as_scoped(&server)
            .await;
            update(dir.path(), &server.uri(), Eco::Npm).await.unwrap();
        }
        let file = path(dir.path(), Eco::Npm);
        assert_eq!(std::fs::read(&file).unwrap(), zip("one"));

        for bad in [
            ResponseTemplate::new(200).set_body_bytes(b"PK\x03\x04 cut".to_vec()),
            ResponseTemplate::new(200).set_body_string("<html>login</html>"),
            ResponseTemplate::new(302).insert_header("location", "https://evil.example/all.zip"),
            ResponseTemplate::new(500),
        ] {
            let _bad = get(bad).mount_as_scoped(&server).await;
            assert!(update(dir.path(), &server.uri(), Eco::Npm).await.is_err());
            assert_eq!(std::fs::read(&file).unwrap(), zip("one"));
        }

        // 沒有變：只更新檢查時間
        let old = SystemTime::now() - STALE;
        std::fs::File::options()
            .append(true)
            .open(&file)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let _same = Mock::given(header("if-none-match", "\"1\""))
            .respond_with(ResponseTemplate::new(304))
            .mount_as_scoped(&server)
            .await;
        update(dir.path(), &server.uri(), Eco::Npm).await.unwrap();
        assert!(ages(dir.path())[&Eco::Npm].unwrap() < 60);
        assert_eq!(ages(dir.path())[&Eco::Pypi], None);
    }
}

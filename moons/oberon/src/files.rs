//! 加入 Claude 的 skill、plugin 等時，以 git 讀出 GitLab repo 某個 commit 的檔案 (`repo_files`)。
//!
//! - 只取一個 commit 的 tree (`--depth 1 --filter=blob:none`)，檢查後再一次取得路徑底下的內容：
//!   請求數與檔案數無關 (不受 GitLab API 的限流)，大 repo 也只下載需要的檔案。GitLab 不支援 filter 時 git 會取得整個 commit
//! - 不經 mirror ([`crate::mirror`])：mirror 會取得全部歷史，而且 agent 讀得到
//! - 在 oberon 私有的暫存目錄執行，不 checkout (repo 裡的 hook、filter 不會執行)，結束時刪除

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::git::Git;
use crate::github::{MAX_FILES, MAX_TOTAL_BYTES, plan};

/// 整個取得的期限 (小於 core 的 `CHECKOUT_TIMEOUT`，600 秒)
const BUDGET: Duration = Duration::from_secs(570);

/// 第一次 fetch 可用的磁碟 (伺服器不支援 filter 時是整個 commit)：暫存區與 checkout、push 共用，不能寫滿
const MAX_TREE_DISK: u64 = 768 * 1024 * 1024;
/// 下載內容可用的磁碟：合計上限，加上壓縮不了的內容與 pack 的額外大小
const MAX_BLOB_DISK: u64 = MAX_TOTAL_BYTES + MAX_TOTAL_BYTES / 8;
/// 暫時的錯誤 (限流、伺服器重啟) 後再試之前等待的秒數
const RETRY_WAITS: [u64; 4] = [2, 10, 30, 60];

/// 路徑底下的檔案；`single`：路徑本身就是檔案 (只有一筆，路徑為檔名)
#[derive(Debug)]
pub struct Files {
    pub single: bool,
    pub files: Vec<(String, Vec<u8>)>,
}

/// 暫存目錄：結束 (成功、失敗、逾時) 時刪除
struct Work(PathBuf);
impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `url` 的 commit `sha` 底下 `path` (空字串為整個 repo) 的檔案。symlink、submodule、不安全的路徑、
/// 超過上限時整個拒絕 (在下載內容之前先檢查清單)
pub async fn fetch(
    git: &Git,
    url: &str,
    auth: Option<&str>,
    sha: &str,
    path: &str,
    stage: &Path,
) -> Result<Files, String> {
    if !crate::git::valid_sha(sha) {
        return Err("the commit must be a full 40-character lowercase SHA".into());
    }
    fetch_all(git, url, auth, sha, path, stage).await
}

async fn fetch_all(
    git: &Git,
    url: &str,
    auth: Option<&str>,
    sha: &str,
    path: &str,
    stage: &Path,
) -> Result<Files, String> {
    let work = Work(stage.join(format!("files-{}", crate::checkout::nonce())));
    std::fs::create_dir_all(&work.0).map_err(|e| format!("stage: {e}"))?;
    let (single, files) = read(git, url, auth, sha, path, &work.0).await?;
    Ok(Files {
        single,
        files: files.into_iter().map(|(rel, _, data)| (rel, data)).collect(),
    })
}

/// 把 commit `sha` 底下 `path` 的檔案取到 `dir` (空目錄) 並讀出：(路徑本身就是檔案, (相對路徑, 可執行, 內容))。
/// 只下載清單與需要的內容；GitHub 來源 ([`crate::github::fetch`]) 共用
pub(crate) async fn read(
    git: &Git,
    url: &str,
    auth: Option<&str>,
    sha: &str,
    path: &str,
    dir: &Path,
) -> Result<(bool, Vec<(String, bool, Vec<u8>)>), String> {
    tokio::time::timeout(BUDGET, read_all(git, url, auth, sha, path, dir))
        .await
        .map_err(|_| {
            format!(
                "fetching the files took longer than {} seconds; add a subfolder or try again",
                BUDGET.as_secs()
            )
        })?
}

async fn read_all(
    git: &Git,
    url: &str,
    auth: Option<&str>,
    sha: &str,
    path: &str,
    dir: &Path,
) -> Result<(bool, Vec<(String, bool, Vec<u8>)>), String> {
    git.init_partial(dir, url).await?;
    retried(&RETRY_WAITS, || {
        within_disk(dir, MAX_TREE_DISK, "this commit", git.fetch_tree(dir, auth, sha))
    })
    .await?;
    let items = git.ls_tree(dir, sha, path, MAX_FILES, false).await?;
    let single = items.len() == 1 && !path.is_empty() && items[0].path == path;
    let ids: Vec<String> = plan(path, items, false)?.into_iter().map(|(_, id, _)| id).collect();
    retried(&RETRY_WAITS, || {
        within_disk(dir, MAX_BLOB_DISK, "this folder", git.fetch_blobs(dir, auth, &ids))
    })
    .await?;
    // 內容都在本機了：再以實際的大小檢查一次，才讀進記憶體
    let items = git.ls_tree(dir, sha, path, MAX_FILES, true).await?;
    let (names, ids): (Vec<_>, Vec<_>) = plan(path, items, true)?
        .into_iter()
        .map(|(rel, id, exec)| ((rel, exec), id))
        .unzip();
    let data = git.blobs(dir, &ids, MAX_TOTAL_BYTES).await?;
    let files = names.into_iter().zip(data).map(|((rel, exec), d)| (rel, exec, d));
    Ok((single, files.collect()))
}

/// 執行 `run`；錯誤是暫時的時，依 `waits` 等待後再試
async fn retried<F: Future<Output = Result<(), String>>>(
    waits: &[u64],
    mut run: impl FnMut() -> F,
) -> Result<(), String> {
    for secs in waits {
        match run().await {
            Err(e) if temporary(&e) => tokio::time::sleep(Duration::from_secs(*secs)).await,
            r => return r,
        }
    }
    run().await
}

/// git 的錯誤是限流 (429) 或暫時不能用 (502、503、504)
fn temporary(e: &str) -> bool {
    ["429", "502", "503", "504"]
        .iter()
        .any(|c| e.contains(&format!("returned error: {c}")))
}

/// 執行 `run` (git 寫入 `dir`)，`dir` 比開始時多出 `max` bytes 時中止：檔案的大小要下載後才知道
async fn within_disk(
    dir: &Path,
    max: u64,
    what: &str,
    run: impl Future<Output = Result<(), String>>,
) -> Result<(), String> {
    let limit = disk(dir).saturating_add(max);
    let mut tick = tokio::time::interval(Duration::from_millis(200));
    tokio::pin!(run);
    loop {
        tokio::select! {
            r = &mut run => return r,
            _ = tick.tick() => {
                if disk(dir) > limit {
                    return Err(format!("{what} is larger than {} MiB; add a smaller subfolder", max / 1024 / 1024));
                }
            }
        }
    }
}

/// 目錄底下所有檔案的大小合計 (不跟隨 symlink；途中消失的暫存檔略過)
fn disk(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => disk(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_temporary_errors_are_retried() {
        for (error, waits, calls) in [
            ("git fetch failed: The requested URL returned error: 429", 3, 4),
            ("git fetch failed: The requested URL returned error: 502", 1, 2),
            ("git fetch failed: The requested URL returned error: 403", 3, 1),
            ("git fetch: timed out", 3, 1),
        ] {
            let mut n = 0;
            let r = retried(&vec![0; waits], || {
                n += 1;
                async move { Err(error.to_string()) }
            })
            .await;
            assert_eq!((r, n), (Err(error.to_string()), calls), "{error}");
        }
        let mut n = 0;
        let r = retried(&[0, 0], || {
            n += 1;
            let ok = n == 2;
            async move { if ok { Ok(()) } else { Err("returned error: 503".into()) } }
        })
        .await;
        assert_eq!((r, n), (Ok(()), 2));
    }

    #[tokio::test]
    async fn downloads_stop_when_the_disk_limit_is_passed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::create_dir(dir.join("pack")).unwrap();
        std::fs::write(dir.join("pack/old"), vec![0; 5000]).unwrap();
        assert_eq!(disk(dir), 5000);
        // 原有的 5000 不算；多 1000 剛好在上限內
        let write = |n: usize| async move {
            std::fs::write(dir.join("pack/new"), vec![0; n]).unwrap();
            tokio::time::sleep(Duration::from_millis(500)).await;
            Ok(())
        };
        assert_eq!(within_disk(dir, 1000, "x", write(1000)).await, Ok(()));
        std::fs::remove_file(dir.join("pack/new")).unwrap();
        let e = within_disk(dir, 1000, "x", write(1001)).await.unwrap_err();
        assert!(e.contains("x is larger than"), "{e}");
    }
}

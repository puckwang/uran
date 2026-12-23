//! `portia latest <時間>`：npm registry 上 Claude Code 可以安裝的最新版本 (uran 每天查一次，以及 `uran update`)。
//! 主機不連 npm registry，由本來就連得到它的 portia 查。套件與網址固定，不帶憑證、不跟隨 redirect；
//! 不經代理的路由，所以不寫稽核。

use std::collections::HashMap;
use std::time::Duration;

use serde::Deserialize;

const PACKAGE_URL: &str = "https://registry.npmjs.org/@anthropic-ai%2fclaude-code";
/// metadata 的上限 (解壓後；目前約 2 MB)
const MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Deserialize)]
struct Packument {
    #[serde(rename = "dist-tags")]
    tags: HashMap<String, String>,
    versions: HashMap<String, Meta>,
    time: HashMap<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct Meta {
    #[serde(default)]
    deprecated: Option<serde_json::Value>,
}

/// `x.y.z` (只有數字)
fn version(v: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = v
        .split('.')
        .map(|p| {
            ((1..=9).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
                .then(|| p.parse().ok())
                .flatten()
        })
        .collect::<Option<_>>()?;
    parts.try_into().ok()
}

/// `YYYY-MM-DDTHH:MM:SS` 開頭、UTC (`Z` 結尾)：回傳可直接比大小的前 19 個字元
fn utc(t: &str) -> Option<&str> {
    let head = t.strip_suffix('Z')?.get(..19)?;
    let shape = head.bytes().enumerate().all(|(i, b)| match i {
        4 | 7 => b == b'-',
        10 => b == b'T',
        13 | 16 => b == b':',
        _ => b.is_ascii_digit(),
    });
    shape.then_some(head)
}

/// 與 `npm install --before=<before> <套件>@latest` 相同的選擇：`latest` 發佈得夠久時是它，否則是比它舊、
/// 發佈得夠久的最新一版 (先挑沒有 deprecated 的)。沒有發佈時間的版本不算
fn pick(doc: &Packument, before: &str) -> Option<String> {
    let before = utc(before)?;
    let latest = version(doc.tags.get("latest")?)?;
    let old_enough = |v: &str| {
        doc.time
            .get(v)
            .and_then(|t| t.as_str())
            .and_then(utc)
            .is_some_and(|t| t < before)
    };
    // `npm undeprecate` 留下空字串
    let deprecated = |m: &Meta| match &m.deprecated {
        None | Some(serde_json::Value::Null | serde_json::Value::Bool(false)) => false,
        Some(d) => d.as_str() != Some(""),
    };
    doc.versions
        .iter()
        .filter_map(|(v, m)| version(v).map(|n| (n, v, m)))
        .filter(|(n, v, _)| *n <= latest && old_enough(v))
        .max_by_key(|(n, _, m)| (*n == latest || !deprecated(m), *n))
        .map(|(_, v, _)| v.clone())
}

pub async fn claude_code(before: &str) -> Result<String, String> {
    from(PACKAGE_URL, before).await
}

/// `url`：測試以外固定為 [`PACKAGE_URL`]
pub async fn from(url: &str, before: &str) -> Result<String, String> {
    if utc(before).is_none() {
        return Err("expected a UTC time like 2026-12-20T10:40:00Z".into());
    }
    // 與其他上游相同的 client：不跟隨 redirect，不連解析到本機與 metadata 的位址
    let mut resp = crate::upstream::client(None, true)?
        .get(url)
        .timeout(Duration::from_secs(45))
        .header("accept", "application/json")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if resp.status() != reqwest::StatusCode::OK {
        return Err(format!("npm registry: {}", resp.status()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        if body.len() + chunk.len() > MAX_BYTES {
            return Err("npm registry: the metadata is too large".into());
        }
        body.extend_from_slice(&chunk);
    }
    let doc: Packument = serde_json::from_slice(&body).map_err(|e| format!("npm registry: {e}"))?;
    pick(&doc, before).ok_or_else(|| "no version is old enough".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> Packument {
        serde_json::from_value(serde_json::json!({
            "dist-tags": {"latest": "2.1.10", "next": "2.2.0"},
            "versions": {"2.1.8": {}, "2.1.9": {}, "2.1.10": {}, "2.2.0": {}, "2.1.9-beta": {}, "2.0.0": {}},
            "time": {
                "created": "2026-01-01T00:00:00.000Z",
                "2.1.8": "2026-12-16T10:00:00.000Z",
                "2.1.9": "2026-12-18T10:00:00.000Z",
                "2.1.9-beta": "2026-12-19T10:00:00.000Z",
                "2.1.10": "2026-12-22T10:00:00.000Z",
                "2.2.0": "2026-12-01T10:00:00.000Z"
            }
        }))
        .unwrap()
    }

    #[test]
    fn picks_what_npm_would_install() {
        let d = doc();
        let at = |t| pick(&d, t);
        assert_eq!(at("2026-12-23T00:00:00Z").as_deref(), Some("2.1.10"));
        assert_eq!(
            at("2026-12-20T00:00:00Z").as_deref(),
            Some("2.1.9"),
            "next and beta are ignored"
        );
        assert_eq!(at("2026-12-18T10:00:00Z").as_deref(), Some("2.1.8"));
        assert_eq!(at("2026-12-01T00:00:00Z"), None, "2.0.0 has no publish time");
    }

    #[test]
    fn deprecated_versions_are_the_last_choice() {
        let mut d = doc();
        let why = Some(serde_json::json!("broken"));
        d.versions.get_mut("2.1.9").unwrap().deprecated = why.clone();
        assert_eq!(pick(&d, "2026-12-20T00:00:00Z").as_deref(), Some("2.1.8"));
        d.versions.get_mut("2.1.8").unwrap().deprecated = why;
        assert_eq!(pick(&d, "2026-12-20T00:00:00Z").as_deref(), Some("2.1.9"));
        // 撤回 deprecated 之後 npm 留下空字串
        d.versions.get_mut("2.1.8").unwrap().deprecated = Some(serde_json::json!(""));
        assert_eq!(pick(&d, "2026-12-20T00:00:00Z").as_deref(), Some("2.1.8"));
    }

    #[test]
    fn bad_times_never_count_as_old_enough() {
        for bad in [
            "",
            "Z",
            "2026-12-20",
            "2026-12-20T00:00:00",
            "2026-12-20T00:00:00+08:00",
            "0000-00-00 00:00:00Z",
            "２026-12-20T00:00:00Z",
        ] {
            assert_eq!(pick(&doc(), bad), None, "{bad:?}");
            let mut d = doc();
            d.time.insert("2.1.10".into(), bad.into());
            assert_eq!(pick(&d, "2026-12-23T00:00:00Z").as_deref(), Some("2.1.9"), "{bad:?}");
        }
    }
}

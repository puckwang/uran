//! 執行 OSV-Scanner：離線比對漏洞與惡意套件，同時列出每個 lockfile 的套件

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tokio::io::AsyncReadExt;

use crate::lockfile::Eco;

const TIMEOUT: Duration = Duration::from_secs(90);
const MAX_OUTPUT: u64 = 256 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Vuln {
    /// GHSA、CVE、RUSTSEC、PYSEC 或 `MAL-` 編號
    pub id: String,
    pub malware: bool,
    /// `critical`、`high`、`medium`、`low`、`unknown`
    pub severity: &'static str,
    /// 比目前新、修好的最小版本
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fixed: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Found {
    pub eco: Eco,
    pub name: String,
    pub version: String,
    pub vulns: Vec<Vuln>,
}

/// 已知有漏洞的版本：每次掃描都放進去，掃不出來就當成沒有檢查。
/// OSV-Scanner 讀不到某個生態系的資料時可能不回報錯誤 (2.7.0 對 npm 實測如此)，只看結束碼會誤判成沒有漏洞
fn canary(eco: Eco) -> (&'static str, &'static str) {
    match eco {
        Eco::Npm => (
            "package-lock.json",
            r#"{"lockfileVersion":3,"packages":{"node_modules/lodash":{"version":"4.17.15"}}}"#,
        ),
        Eco::Pypi => ("requirements.txt", "jinja2==2.10\n"),
        Eco::Nuget => (
            "packages.lock.json",
            r#"{"version":1,"dependencies":{"net":{"Newtonsoft.Json":{"type":"Direct","resolved":"12.0.1"}}}}"#,
        ),
        Eco::Cargo => (
            "Cargo.lock",
            "version = 3\n\n[[package]]\nname = \"smallvec\"\nversion = \"0.6.6\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n",
        ),
    }
}

const CANARY: &str = "canary";

/// 每個檔案 (依寫出時的相對路徑) 的套件
pub type Scanned = BTreeMap<String, Vec<Found>>;

/// 數字段逐段比較；預覽版 (`-`) 比同號的正式版舊。只用來挑「修好的版本」，不影響有沒有漏洞的判斷
fn newer(a: &str, b: &str) -> bool {
    let split = |v: &str| {
        let v = v
            .trim_start_matches('v')
            .split('+')
            .next()
            .unwrap_or_default()
            .to_string();
        let (core, pre) = v.split_once('-').map_or((v.as_str(), false), |(c, _)| (c, true));
        let mut nums: Vec<u64> = core.split('.').map(|p| p.parse().unwrap_or(0)).collect();
        while nums.last() == Some(&0) {
            nums.pop();
        }
        (nums, !pre)
    };
    split(a) > split(b)
}

fn severity(score: &str, vuln: &Value) -> &'static str {
    match score.parse::<f64>() {
        Ok(s) if s >= 9.0 => "critical",
        Ok(s) if s >= 7.0 => "high",
        Ok(s) if s >= 4.0 => "medium",
        Ok(s) if s > 0.0 => "low",
        _ => match vuln["database_specific"]["severity"].as_str().unwrap_or_default() {
            "CRITICAL" => "critical",
            "HIGH" => "high",
            "MODERATE" | "MEDIUM" => "medium",
            "LOW" => "low",
            _ => "unknown",
        },
    }
}

fn fixed(vuln: &Value, eco: Eco, name: &str, version: &str) -> Option<String> {
    let mut best: Option<&str> = None;
    let affected = vuln["affected"].as_array().into_iter().flatten().filter(|a| {
        let p = &a["package"];
        p["ecosystem"] == eco.osv() && p["name"].as_str().is_some_and(|n| eco.key(n) == eco.key(name))
    });
    for range in affected
        .flat_map(|a| a["ranges"].as_array().into_iter().flatten())
        .filter(|r| r["type"] != "GIT")
    {
        for f in range["events"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| e["fixed"].as_str())
        {
            if newer(f, version) && best.is_none_or(|b| newer(b, f)) {
                best = Some(f);
            }
        }
    }
    best.map(str::to_string)
}

/// 解析 OSV-Scanner 的 JSON；路徑去掉 `root`
pub fn parse(doc: &Value, root: &str) -> Scanned {
    let mut out = Scanned::new();
    for result in doc["results"].as_array().into_iter().flatten() {
        let Some(path) = result["source"]["path"].as_str().and_then(|p| p.strip_prefix(root)) else {
            continue;
        };
        let list = out.entry(path.trim_start_matches('/').to_string()).or_default();
        for p in result["packages"].as_array().into_iter().flatten() {
            let package = &p["package"];
            let field = |k: &str| package[k].as_str().unwrap_or_default().to_string();
            let Some(eco) = Eco::from_osv(&field("ecosystem")) else {
                continue;
            };
            let (name, version) = (field("name"), field("version"));
            let by_id: HashMap<&str, &Value> = p["vulnerabilities"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| Some((v["id"].as_str()?, v)))
                .collect();
            // 同一個漏洞的多個編號 (GHSA、CVE、PYSEC) 在同一組，只報一次
            let groups = p["groups"].as_array().into_iter().flatten();
            let vulns = groups
                .filter_map(|g| {
                    let ids: Vec<&str> = g["ids"].as_array()?.iter().filter_map(|i| i.as_str()).collect();
                    let id = ids.iter().find(|i| i.starts_with("MAL-")).or(ids.first())?;
                    let none = Value::Null;
                    let vuln = by_id.get(id).copied().unwrap_or(&none);
                    // 已撤回的紀錄不算
                    if !vuln["withdrawn"].is_null() {
                        return None;
                    }
                    Some(Vuln {
                        id: id.to_string(),
                        malware: id.starts_with("MAL-"),
                        severity: severity(g["max_severity"].as_str().unwrap_or_default(), vuln),
                        fixed: fixed(vuln, eco, &name, &version),
                    })
                })
                .collect();
            list.push(Found {
                eco,
                name,
                version,
                vulns,
            });
        }
    }
    out
}

/// 掃描 `dir`，並確認 `ecos` 的漏洞資料真的有用到
pub async fn run(bin: &Path, data: &Path, dir: &Path, ecos: &BTreeSet<Eco>) -> Result<Scanned, String> {
    let place = |eco: Eco| format!("{CANARY}/{}/{}", eco.osv(), canary(eco).0);
    for eco in ecos {
        let file = dir.join(place(*eco));
        std::fs::create_dir_all(file.parent().unwrap_or(dir)).map_err(|e| e.to_string())?;
        std::fs::write(file, canary(*eco).1).map_err(|e| e.to_string())?;
    }
    let mut out = execute(bin, data, dir).await?;
    for eco in ecos {
        let hit = out
            .get(&place(*eco))
            .is_some_and(|l| l.iter().any(|f| !f.vulns.is_empty()));
        if !hit {
            return Err(format!("OSV-Scanner did not use the {} vulnerability data", eco.osv()));
        }
    }
    out.retain(|path, _| !path.starts_with(CANARY));
    Ok(out)
}

/// 環境變數全部清掉：沒有 proxy 就沒有網路，也讀不到別的設定
async fn execute(bin: &Path, data: &Path, dir: &Path) -> Result<Scanned, String> {
    let config = dir.join("osv-scanner.toml");
    tokio::fs::write(&config, "").await.map_err(|e| e.to_string())?;
    let mut child = tokio::process::Command::new(bin)
        .args([
            "scan",
            "source",
            "--offline",
            "--all-packages",
            "--no-ignore",
            "--format",
            "json",
            "--config",
        ])
        .arg(&config)
        .arg("-r")
        .arg(dir)
        .env_clear()
        .env("HOME", "/tmp")
        .env("OSV_SCANNER_LOCAL_DB_CACHE_DIRECTORY", data)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("OSV-Scanner did not start: {e}"))?;
    let (Some(stdout), Some(mut stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err("OSV-Scanner has no output".into());
    };
    let run = async {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut limited = stdout.take(MAX_OUTPUT);
        let (a, b) = tokio::join!(limited.read_to_end(&mut out), async {
            // 超過的部分仍要讀完，否則它會卡在寫 stderr
            let mut buf = [0; 8192];
            loop {
                match stderr.read(&mut buf).await {
                    Ok(0) => return Ok(()),
                    Ok(n) if err.len() < 64 * 1024 => err.extend_from_slice(&buf[..n]),
                    Ok(_) => {}
                    Err(e) => return Err(e),
                }
            }
        });
        a.and(b).map_err(|e| e.to_string())?;
        let status = child.wait().await.map_err(|e| e.to_string())?;
        Ok::<_, String>((status, out, String::from_utf8_lossy(&err).into_owned()))
    };
    let (status, out, err) = tokio::time::timeout(TIMEOUT, run)
        .await
        .map_err(|_| "OSV-Scanner timed out".to_string())??;
    match status.code() {
        // 1：有漏洞
        Some(0 | 1) => {}
        // 128：沒有找到任何套件
        Some(128) => return Ok(Scanned::new()),
        code => {
            let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or_default();
            return Err(format!(
                "OSV-Scanner failed ({}): {}",
                code.unwrap_or(-1),
                last.chars().take(200).collect::<String>()
            ));
        }
    }
    let doc: Value = serde_json::from_slice(&out).map_err(|_| "OSV-Scanner returned unreadable output".to_string())?;
    Ok(parse(&doc, &dir.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn versions_compare_by_number() {
        for (a, b, want) in [
            ("1.10.0", "1.9.9", true),
            ("1.0.0", "1.0.0-rc1", true),
            ("1.0", "1.0.0", false),
            ("2.0.0-rc1", "1.9", true),
            ("1.0.0+x", "1.0.0", false),
        ] {
            assert_eq!(newer(a, b), want, "{a} {b}");
        }
    }

    #[test]
    fn groups_become_one_finding_each() {
        let doc = json!({"results": [{"source": {"path": "/s/n/0/package-lock.json"}, "packages": [
            {"package": {"name": "axios", "version": "1.5.0", "ecosystem": "npm"},
             "vulnerabilities": [
                {"id": "MAL-2026-1", "affected": []},
                {"id": "GHSA-a", "affected": [
                    {"package": {"ecosystem": "npm", "name": "axios"}, "ranges": [{"type": "SEMVER", "events": [
                        {"introduced": "0"}, {"fixed": "0.30.0"}]}, {"type": "SEMVER", "events": [{"introduced": "1.0.0"}, {"fixed": "1.10.0"}, {"fixed": "1.8.2"}]}]},
                    {"package": {"ecosystem": "npm", "name": "other"}, "ranges": [{"type": "SEMVER", "events": [{"fixed": "1.6.0"}]}]}]},
                {"id": "GHSA-gone", "withdrawn": "2026-01-01T00:00:00Z"}],
             "groups": [
                {"ids": ["GHSA-m", "MAL-2026-1"], "max_severity": ""},
                {"ids": ["GHSA-a"], "max_severity": "7.5"},
                {"ids": ["GHSA-gone"], "max_severity": "9.8"}]},
            {"package": {"name": "x", "version": "1", "ecosystem": "Go"}}]}]});
        let out = parse(&doc, "/s");
        let list = &out["n/0/package-lock.json"];
        assert_eq!(list.len(), 1);
        assert_eq!(
            list[0].vulns,
            [
                Vuln {
                    id: "MAL-2026-1".into(),
                    malware: true,
                    severity: "unknown",
                    fixed: None
                },
                Vuln {
                    id: "GHSA-a".into(),
                    malware: false,
                    severity: "high",
                    fixed: Some("1.8.2".into())
                },
            ]
        );
    }
}

//! `cressida info`：審查套件時顯示的資料 (下載數、star、repo、授權、首次發佈、安裝腳本、惡意紀錄)

use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::license::{self, Class};
use crate::lockfile::Eco;
use crate::lookup::{Lookup, sane};
use crate::scan::{File, Input, Options, Scanner, age_days, clean, matches, shown};
use crate::scanner::Vuln;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub ecosystem: String,
    pub name: String,
    /// 沒填時用最新版
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub options: Options,
}

#[derive(Debug, Serialize)]
pub struct Info {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// 公開的 registry 上沒有這個套件或版本
    pub missing: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    pub license_class: Class,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub downloads: Option<u64>,
    /// 下載數是近 30 天的；否則是累計
    pub downloads_monthly: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stars: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    pub repo_verified: bool,
    /// 套件第一次發佈距今幾天
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_days: Option<u64>,
    /// 這個版本發佈距今幾天
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version_days: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub scripts: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub vulns: Vec<Vuln>,
    /// 沒查的原因 (私有套件)，或查詢失敗的部分
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unchecked: Option<String>,
}

/// 只含一個套件的 lockfile，用來比對漏洞
fn single(eco: Eco, name: &str, version: &str) -> Option<File> {
    use serde_json::json;
    let (path, new) = match eco {
        Eco::Npm => {
            let mut packages = serde_json::Map::new();
            packages.insert(format!("node_modules/{name}"), json!({ "version": version }));
            (
                "package-lock.json",
                json!({ "lockfileVersion": 3, "packages": packages }).to_string(),
            )
        }
        Eco::Pypi => ("requirements.txt", format!("{name}=={version}\n")),
        Eco::Nuget => (
            "packages.lock.json",
            json!({ "version": 1, "dependencies": { "net": { name: { "type": "Direct", "resolved": version } } } })
                .to_string(),
        ),
        Eco::Cargo => return None,
    };
    Some(File {
        path: path.into(),
        old: None,
        new,
        skipped: None,
        manifest: None,
    })
}

pub async fn info(scanner: &Scanner, q: Query) -> Result<Info, String> {
    let eco = Eco::from_osv(&q.ecosystem).ok_or("unknown ecosystem")?;
    if !sane(&q.name) || q.version.as_deref().is_some_and(|v| !sane(v)) {
        return Err("name or version is malformed".into());
    }
    let mut out = Info {
        name: clean(&q.name, 214),
        version: q.version.as_deref().map(|v| clean(v, 100)),
        missing: false,
        license: None,
        license_class: Class::Unknown,
        downloads: None,
        downloads_monthly: false,
        stars: None,
        repo: None,
        repo_verified: false,
        first_days: None,
        version_days: None,
        scripts: Vec::new(),
        vulns: Vec::new(),
        unchecked: None,
    };
    let key = eco.key(&q.name);
    if q.options.private.iter().any(|p| matches(&eco.key_pattern(p), &key)) {
        out.unchecked = Some("private".into());
        return Ok(out);
    }
    if q.options.private.is_empty() && q.options.ambiguous.iter().any(|a| a.eq_ignore_ascii_case(eco.osv())) {
        out.unchecked = Some("maybe_private".into());
        return Ok(out);
    }
    let lookup = Lookup::new(scanner.at.clone(), q.options.lookup)?;
    let now = SystemTime::now();
    let mut failed = Vec::new();
    let (package, downloads) = tokio::join!(lookup.package(eco, &q.name), lookup.downloads(eco, &q.name));
    match package {
        Ok(Some((latest, first))) => {
            if out.version.is_none() {
                out.version = latest;
            }
            out.first_days = first.and_then(|t| age_days(&t, now));
        }
        Ok(None) => out.missing = true,
        Err(e) => failed.push(e),
    }
    match downloads {
        Ok(Some((n, monthly))) => (out.downloads, out.downloads_monthly) = (Some(n), monthly),
        Ok(None) => {}
        Err(e) => failed.push(e),
    }
    if let Some(version) = out.version.clone().filter(|v| sane(v)) {
        let vulns = async {
            match single(eco, &q.name, &version) {
                // 只比對漏洞，不再對外查一次：名稱設成私有
                Some(f) => {
                    let options = Options {
                        private: vec!["*".into()],
                        ..Options::default()
                    };
                    scanner
                        .scan(Input {
                            files: vec![f],
                            options,
                        })
                        .await
                        .map(Some)
                }
                None => Ok(None),
            }
        };
        let (f, vulns) = tokio::join!(lookup.version(eco, &q.name, &version), vulns);
        out.missing |= f.missing;
        out.license_class = license::strictest(&f.licenses);
        out.license = (!f.licenses.is_empty()).then(|| clean(&shown(&f.licenses), 200));
        out.version_days = f.published.as_deref().and_then(|t| age_days(t, now));
        out.scripts = f.scripts.iter().map(|s| clean(s, 200)).collect();
        (out.repo, out.repo_verified) = (f.repo, f.repo_verified);
        failed.extend(f.failed);
        match vulns {
            Ok(Some(r)) => {
                failed.extend(r.vulns_unchecked);
                out.vulns = r.packages.into_iter().flat_map(|p| p.vulns).collect();
            }
            Ok(None) => {}
            Err(e) => failed.push(e),
        }
        out.version = Some(clean(&version, 100));
    }
    if let Some(repo) = &out.repo {
        match lookup.stars(repo).await {
            Ok(n) => out.stars = n,
            Err(e) => failed.push(e),
        }
    }
    failed.dedup();
    out.unchecked = (!failed.is_empty()).then(|| clean(&failed.join("; "), 300));
    Ok(out)
}

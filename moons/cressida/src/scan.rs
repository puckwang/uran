//! `cressida scan`：比較新舊 lockfile，標出新增與升級的套件有什麼問題
//!
//! 輸入 (stdin) 與輸出 (stdout) 都是 JSON，格式見 `docs/protocol.md`。這裡只陳述查到的事實，
//! 要不要提醒或核准由 core 依設定決定。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

use crate::db;
use crate::license::{self, Class};
use crate::lockfile::{self, Eco, Entry, Kind, Lock, Origin};
use crate::lookup::{Endpoints, Facts, Lookup, sane};
use crate::scanner::{self, Found, Vuln};

pub const MAX_INPUT: u64 = 128 * 1024 * 1024;
const MAX_FILES: usize = 200;
/// 一次最多查幾個套件；超過的只比對漏洞
const MAX_LOOKUPS: usize = 500;
/// 輸出最多列幾個套件 (有問題的排前面)
const MAX_LISTED: usize = 300;
const PARALLEL: usize = 16;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub files: Vec<File>,
    #[serde(default)]
    pub options: Options,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct File {
    pub path: String,
    /// 變更前的內容；新增的檔案是 `null`
    #[serde(default)]
    pub old: Option<String>,
    #[serde(default)]
    pub new: String,
    /// 有這個檔案，但沒有取出內容的原因 (太大、symlink)
    #[serde(default)]
    pub skipped: Option<String>,
    /// 同一個目錄的 `package.json` (只用於 npm)
    #[serde(default)]
    pub manifest: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    /// 查 deps.dev
    pub lookup: bool,
    pub min_age_days: u64,
    /// 私有套件的名稱，可用 `*`
    pub private: Vec<String>,
    /// 設了私有 registry 的生態系：`private` 沒填時分不出哪些是私有的
    pub ambiguous: Vec<String>,
    /// Portia 的網址
    pub portia: Vec<String>,
    /// 使用者設定的私有 registry 的網址
    pub registries: Vec<String>,
    /// 查詢資料的總時限
    pub lookup_seconds: u64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            lookup: true,
            min_age_days: 7,
            private: Vec::new(),
            ambiguous: Vec::new(),
            portia: Vec::new(),
            registries: Vec::new(),
            lookup_seconds: 40,
        }
    }
}

#[derive(Debug, Default, Serialize)]
pub struct Report {
    /// 每個生態系的漏洞資料多久沒更新 (小時)；`null` 是還沒下載。只列這次用到的
    pub data_hours: BTreeMap<&'static str, Option<u64>>,
    /// 漏洞沒有比對的原因；有值時不能當成沒有漏洞
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vulns_unchecked: Option<String>,
    pub files: Vec<FileReport>,
    /// 新增或換版本的套件數
    pub changed: usize,
    pub packages: Vec<Package>,
    /// 沒有列出的套件數 (超過上限)
    pub omitted: usize,
    /// 原本就有、這次沒改的套件：有漏洞的數量
    pub existing_vulnerable: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct FileReport {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// `package.json` 與 lockfile 不同的直接相依
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub manifest_mismatch: Vec<String>,
    /// 檔案新指定的非官方 registry 或下載網址
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub registries: Vec<String>,
    /// 新出現、沒有固定版本的相依：沒有檢查
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unresolved: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Package {
    pub ecosystem: Eco,
    pub name: String,
    pub version: String,
    /// 原本的版本；新增的套件沒有
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// 版本沒有變更：因為是惡意套件，或來源、雜湊值被改過才列出
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub existing: bool,
    pub files: Vec<String>,
    /// 由哪個直接相依帶進來
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub dev: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    pub license_class: Class,
    /// 授權只有 lockfile 自己寫，沒有查證過 (寫的人可以造假)
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub license_claimed: bool,
    /// 升級前的授權 (分類不同時才列)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub license_from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub age_days: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub vulns: Vec<Vuln>,
    /// 發佈不到 `min_age_days` 天
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub fresh: bool,
    /// registry 上找不到這個版本
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub missing: bool,
    /// 新出現的安裝腳本
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub scripts: Vec<String>,
    /// 下載來源不是官方或設定的 registry，或指到別的套件
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// 雜湊值有問題：`changed` (同版本卻變了)、`registry` (與 registry 公布的不同)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub integrity: Option<&'static str>,
    /// 沒有對外查的原因：`private`、`maybe_private`、`other_source` (不是從 registry 下載)、`off`、`limit`、`timeout`、`failed`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unchecked: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unchecked_detail: Option<String>,
}

impl Package {
    /// 排序用：越小越前面
    fn rank(&self) -> u8 {
        if self.vulns.iter().any(|v| v.malware) {
            0
        } else if self.integrity.is_some() || self.source.is_some() || self.missing {
            1
        } else if self.license_class >= Class::Gpl {
            2
        } else if !self.vulns.is_empty() {
            3
        } else if self.fresh || !self.scripts.is_empty() {
            4
        } else if self.license_class == Class::Unknown || self.unchecked.is_some() {
            5
        } else {
            6
        }
    }
}

/// 給人與 Agent 看的文字：只留可見 ASCII，去掉 Markdown 與 HTML 會用到的符號
pub fn clean(s: &str, max: usize) -> String {
    let ok = |c: char| (c.is_ascii_graphic() || c == ' ') && !"`<>|[]\\*".contains(c);
    let mut out: String = s.chars().take(max).map(|c| if ok(c) { c } else { '?' }).collect();
    if s.chars().nth(max).is_some() {
        out.push_str("...");
    }
    out
}

/// `*` 比對任意長度 (含 `/`)
pub fn matches(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    let mut parts = parts.peekable();
    if parts.peek().is_none() {
        return rest.is_empty();
    }
    while let Some(p) = parts.next() {
        if parts.peek().is_none() {
            return rest.ends_with(p);
        }
        match rest.find(p) {
            Some(i) => rest = &rest[i + p.len()..],
            None => return false,
        }
    }
    true
}

/// RFC 3339 (UTC) → 距今天數
pub fn age_days(published: &str, now: SystemTime) -> Option<u64> {
    let num = |r: std::ops::Range<usize>| published.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let time = published
        .get(11..19)
        .and_then(|_| Some(num(11..13)? * 3600 + num(14..16)? * 60 + num(17..19)?));
    // Howard Hinnant 的 days_from_civil
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    let secs = days * 86_400 + time.unwrap_or(0);
    let now = i64::try_from(now.duration_since(UNIX_EPOCH).ok()?.as_secs()).ok()?;
    Some(u64::try_from((now - secs).max(0)).ok()? / 86_400)
}

type Key = (Eco, String, String);

fn key(eco: Eco, name: &str, version: &str) -> Key {
    let version = if eco == Eco::Nuget {
        version.to_ascii_lowercase()
    } else {
        version.to_string()
    };
    (eco, eco.key(name), version)
}

/// 一邊 (新或舊) 的全部套件：lockfile 自己的紀錄加上 OSV-Scanner 的結果
struct Side {
    packages: BTreeMap<Key, (Entry, Vec<Vuln>)>,
    via: HashMap<String, String>,
    registries: BTreeSet<String>,
    unresolved: BTreeSet<String>,
}

fn side(eco: Eco, lock: &Lock, found: Option<&Vec<Found>>) -> Side {
    let mut packages: BTreeMap<Key, (Entry, Vec<Vuln>)> = BTreeMap::new();
    let mut registries = lock.registries.clone();
    let mut unresolved = lock.unresolved.clone();
    for e in &lock.entries {
        if e.version.is_empty() || e.version.contains('*') {
            // 直接從 git、網址安裝的可以沒有版本：另列為檔案的下載來源
            registries.extend(e.source.clone());
            unresolved.insert(e.name.clone());
            continue;
        }
        let slot = packages
            .entry(key(eco, &e.name, &e.version))
            .or_insert_with(|| (e.clone(), Vec::new()));
        slot.0.hashes.extend(e.hashes.iter().cloned());
        slot.0.script |= e.script;
        slot.0.dev &= e.dev;
        // 同一個版本出現多次時，來源不是官方的那一筆才是要看的
        if lockfile::origin(eco, e, &[], &[]) != Origin::Official && e.source.is_some() {
            slot.0.source = e.source.clone();
        }
    }
    let mut unpinned: BTreeSet<String> = unresolved.iter().map(|n| eco.key(n)).collect();
    let local: BTreeSet<Key> = lock.local.iter().map(|(n, v)| key(eco, n, v)).collect();
    for f in found.into_iter().flatten() {
        let k = key(f.eco, &f.name, &f.version);
        if f.version.is_empty() {
            // npm 連到 repo 內目錄的套件也沒有版本
            if !local.contains(&k) && unpinned.insert(k.1) {
                unresolved.insert(f.name.clone());
            }
            continue;
        }
        let own = ["workspace:", "link:"].iter().any(|p| f.version.starts_with(p));
        // 同名同版也從 registry 安裝時照樣檢查：不能靠寫成自己的套件來略過
        // 沒寫固定版本時，OSV-Scanner 列的是最低版本，不是會裝到的那一版
        if own || ((local.contains(&k) || unpinned.contains(&k.1)) && !packages.contains_key(&k)) {
            continue;
        }
        let new = || {
            (
                Entry {
                    name: f.name.clone(),
                    version: f.version.clone(),
                    ..Entry::default()
                },
                Vec::new(),
            )
        };
        packages.entry(key(f.eco, &f.name, &f.version)).or_insert_with(new).1 = f.vulns.clone();
    }
    Side {
        packages,
        via: lock
            .via()
            .into_iter()
            .map(|(k, v)| (eco.key(k), v.to_string()))
            .collect(),
        registries,
        unresolved,
    }
}

pub struct Scanner {
    pub bin: PathBuf,
    pub data: PathBuf,
    /// 暫存檔的上層目錄 (tmpfs)
    pub work: PathBuf,
    pub at: Endpoints,
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_dir(parent: &Path) -> Result<TempDir, String> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = parent.join(format!("scan-{}-{nanos}", std::process::id()));
    // 已存在時失敗，不共用別人的目錄
    std::fs::create_dir(&dir).map_err(|e| format!("cannot create a temporary directory: {e}"))?;
    Ok(TempDir(dir))
}

struct Parsed {
    path: String,
    kind: Kind,
    old: Lock,
    new: Lock,
}

impl Scanner {
    /// 把新舊檔案寫成 `<n|o>/<序號>/<檔名>`，跑一次 OSV-Scanner
    async fn vulnerabilities(
        &self,
        dir: &Path,
        files: &[(Kind, Option<String>, String)],
    ) -> Result<scanner::Scanned, String> {
        for (i, (kind, old, new)) in files.iter().enumerate() {
            for (side, text) in [("o", old.as_ref()), ("n", Some(new))] {
                let Some(text) = text else { continue };
                let dir = dir.join(side).join(i.to_string());
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                std::fs::write(dir.join(kind.scanner_name()), text).map_err(|e| e.to_string())?;
            }
        }
        let ecos = files.iter().map(|(kind, ..)| kind.eco()).collect();
        scanner::run(&self.bin, &self.data, dir, &ecos).await
    }

    pub async fn scan(&self, input: Input) -> Result<Report, String> {
        if input.files.len() > MAX_FILES {
            return Err(format!("too many lockfiles ({}, limit {MAX_FILES})", input.files.len()));
        }
        let mut report = Report::default();
        let mut parsed = Vec::new();
        let mut texts = Vec::new();
        for f in input.files {
            let mut fr = FileReport {
                path: clean(&f.path, 300),
                ..FileReport::default()
            };
            if let Some(why) = &f.skipped {
                fr.error = Some(clean(why, 100));
                report.files.push(fr);
                continue;
            }
            let Some(kind) = Kind::of(&f.path) else {
                fr.error = Some("not a supported lockfile".into());
                report.files.push(fr);
                continue;
            };
            let new = match lockfile::parse(kind, &f.new) {
                Ok(l) => l,
                Err(e) => {
                    fr.error = Some(e);
                    report.files.push(fr);
                    continue;
                }
            };
            // 舊的讀不懂：當成沒有舊檔，全部套件都列為新增
            let old_ok = f.old.as_deref().map(|o| lockfile::parse(kind, o)).and_then(Result::ok);
            if kind == Kind::PackageLock
                && let Some(m) = &f.manifest
                && let Ok(list) = lockfile::manifest_mismatch(m, &f.new)
            {
                fr.manifest_mismatch = list.iter().take(20).map(|n| clean(n, 214)).collect();
            }
            let text = |raw: String, lock: &Lock| match kind {
                Kind::Requirements => lockfile::plain_requirements(&raw),
                Kind::NugetXml => lockfile::as_nuget_lock(lock),
                _ => raw,
            };
            let old_text = old_ok.as_ref().and_then(|l| Some(text(f.old?, l)));
            texts.push((kind, old_text, text(f.new, &new)));
            parsed.push(Parsed {
                path: fr.path.clone(),
                kind,
                old: old_ok.unwrap_or_default(),
                new,
            });
            report.files.push(fr);
        }

        let used: BTreeSet<Eco> = parsed.iter().map(|p| p.kind.eco()).collect();
        let ages = db::ages(&self.data);
        report.data_hours = used.iter().map(|e| (e.osv(), ages[e].map(|s| s / 3600))).collect();
        let absent: Vec<_> = used.iter().filter(|e| ages[e].is_none()).map(|e| e.osv()).collect();
        let scanned = if parsed.is_empty() {
            scanner::Scanned::new()
        } else if !absent.is_empty() {
            report.vulns_unchecked = Some(format!(
                "vulnerability data for {} is not downloaded yet",
                absent.join(", ")
            ));
            scanner::Scanned::new()
        } else {
            let dir = temp_dir(&self.work)?;
            match self.vulnerabilities(&dir.0, &texts).await {
                Ok(s) => s,
                Err(e) => {
                    report.vulns_unchecked = Some(clean(&e, 300));
                    scanner::Scanned::new()
                }
            }
        };
        drop(texts);

        // NuGet 的專案檔可以把版本寫在 `Directory.Packages.props`
        let pinned: BTreeSet<String> = parsed
            .iter()
            .filter(|p| p.kind == Kind::NugetXml)
            .flat_map(|p| p.new.entries.iter().map(|e| Eco::Nuget.key(&e.name)))
            .collect();
        let mut changed: BTreeMap<Key, (Package, Entry)> = BTreeMap::new();
        let mut vulnerable = BTreeSet::new();
        for (i, p) in parsed.iter().enumerate() {
            let eco = p.kind.eco();
            let at = |s: &str| scanned.get(&format!("{s}/{i}/{}", p.kind.scanner_name()));
            let (old, new) = (side(eco, &p.old, at("o")), side(eco, &p.new, at("n")));
            // bun.lock 等只有 OSV-Scanner 讀得懂的檔案：它沒跑成就沒有清單
            if new.packages.is_empty()
                && p.kind == Kind::Bun
                && report.vulns_unchecked.is_some()
                && let Some(f) = report.files.iter_mut().find(|f| f.path == p.path)
            {
                f.error = report.vulns_unchecked.clone();
            }
            let fresh_registries: Vec<String> = new
                .registries
                .difference(&old.registries)
                .filter_map(|r| {
                    let e = Entry {
                        source: Some(r.clone()),
                        ..Entry::default()
                    };
                    match lockfile::origin(eco, &e, &input.options.portia, &input.options.registries) {
                        Origin::Other(o) => Some(clean(&o, 200)),
                        _ => None,
                    }
                })
                .take(20)
                .collect();
            if let Some(f) = report.files.iter_mut().find(|f| f.path == p.path) {
                f.registries = fresh_registries;
                f.unresolved = new
                    .unresolved
                    .difference(&old.unresolved)
                    .filter(|n| p.kind != Kind::NugetXml || !pinned.contains(&eco.key(n)))
                    .map(|n| clean(n, 100))
                    .take(20)
                    .collect();
            }
            for (k, (e, vulns)) in &new.packages {
                let before = old.packages.get(k);
                // 同一個版本，雜湊值卻整個不同
                let swapped = before.is_some_and(|(o, _)| {
                    !o.hashes.is_empty()
                        && !e.hashes.is_empty()
                        && o.hashes.is_disjoint(&e.hashes)
                        && same_algorithm(o, e)
                });
                let source = match lockfile::origin(eco, e, &input.options.portia, &input.options.registries) {
                    Origin::Other(o) | Origin::WrongPackage(o) => Some(clean(&o, 300)),
                    _ => None,
                };
                // 版本沒變，下載來源卻換成別的地方
                let moved = source.is_some() && before.is_some_and(|(o, _)| o.source != e.source);
                let malware = vulns.iter().any(|v| v.malware);
                if before.is_some() && !swapped && !moved && !malware {
                    if !vulns.is_empty() {
                        vulnerable.insert(k.clone());
                    }
                    continue;
                }
                let from: Vec<_> = old
                    .packages
                    .iter()
                    .filter(|((ke, kn, _), _)| (*ke, kn) == (k.0, &k.1))
                    .map(|(_, (o, _))| clean(&o.version, 100))
                    .collect();
                let slot = changed.entry(k.clone()).or_insert_with(|| {
                    let package = Package {
                        ecosystem: k.0,
                        name: clean(&e.name, 214),
                        version: clean(&e.version, 100),
                        from: (!from.is_empty()).then(|| from.join(", ")),
                        existing: before.is_some(),
                        files: Vec::new(),
                        via: new.via.get(&k.1).map(|v| clean(v, 214)),
                        dev: true,
                        license: None,
                        license_class: Class::Unknown,
                        license_claimed: false,
                        license_from: None,
                        published: None,
                        age_days: None,
                        vulns: vulns.clone(),
                        fresh: false,
                        missing: false,
                        scripts: Vec::new(),
                        source: None,
                        integrity: None,
                        unchecked: None,
                        unchecked_detail: None,
                    };
                    (package, e.clone())
                });
                slot.0.files.push(p.path.clone());
                slot.0.dev &= e.dev;
                slot.0.existing &= before.is_some();
                if source.is_some() {
                    slot.0.source = source;
                    slot.1.source = e.source.clone();
                }
                if swapped {
                    slot.0.integrity = Some("changed");
                }
                // 不同檔案各寫各的雜湊值，任何一個不對都要看得到
                slot.1.hashes.extend(e.hashes.iter().cloned());
                slot.1.script |= e.script;
            }
        }
        vulnerable.retain(|k| !changed.contains_key(k));
        report.existing_vulnerable = vulnerable.len();
        report.changed = changed.len();
        report.packages = self.look_up(changed, &input.options).await?;
        report.packages.sort_by_key(Package::rank);
        report.omitted = report.packages.len().saturating_sub(MAX_LISTED);
        report.packages.truncate(MAX_LISTED);
        Ok(report)
    }

    async fn look_up(&self, changed: BTreeMap<Key, (Package, Entry)>, opt: &Options) -> Result<Vec<Package>, String> {
        let lookup = Arc::new(Lookup::new(self.at.clone(), opt.lookup)?);
        let slots = Arc::new(Semaphore::new(PARALLEL));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(opt.lookup_seconds);
        let now = SystemTime::now();
        let mut out = Vec::new();
        let mut tasks = Vec::new();
        for (n, ((eco, ..), (mut p, e))) in changed.into_iter().enumerate() {
            p.unchecked = private(eco, &e, opt).or((tasks.len() >= MAX_LOOKUPS).then_some("limit"));
            // lockfile 自己寫的授權 (npm)：對外查不到或不能查時使用
            if let Some(l) = &e.license {
                (p.license, p.license_class, p.license_claimed) = (Some(clean(l, 200)), license::classify(l), true);
            }
            if p.unchecked.is_some() {
                if e.script {
                    p.scripts.push("install script".into());
                }
                out.push((n, p));
                continue;
            }
            let (lookup, slots) = (lookup.clone(), slots.clone());
            let min_age = opt.min_age_days;
            tasks.push((
                n,
                p.clone(),
                tokio::spawn(async move {
                    let work = async {
                        let _slot = slots.acquire().await.ok();
                        check(&lookup, eco, &mut p, &e, now, min_age).await;
                    };
                    if tokio::time::timeout_at(deadline, work).await.is_err() {
                        p.unchecked = Some("timeout");
                    }
                    p
                }),
            ));
        }
        for (n, mut shell, task) in tasks {
            out.push((
                n,
                task.await.unwrap_or_else(|_| {
                    shell.unchecked = Some("failed");
                    shell
                }),
            ));
        }
        out.sort_by_key(|(n, _)| *n);
        Ok(out.into_iter().map(|(_, p)| p).collect())
    }
}

/// 雜湊演算法換了 (例如 sha1 換成 sha512) 不算被改過
fn same_algorithm(a: &Entry, b: &Entry) -> bool {
    let algorithms = |e: &Entry| -> BTreeSet<String> {
        e.hashes
            .iter()
            .map(|h| h.split(['-', ':']).next().unwrap_or_default().to_string())
            .collect()
    };
    let (a, b) = (algorithms(a), algorithms(b));
    !a.is_disjoint(&b) || a.iter().chain(&b).all(|x| x.len() > 10)
}

/// 不能對外查的原因
fn private(eco: Eco, e: &Entry, opt: &Options) -> Option<&'static str> {
    let name = eco.key(&e.name);
    // crates.io 不在白名單內，只能查 deps.dev
    if eco == Eco::Cargo && !opt.lookup {
        return Some("off");
    }
    if opt.private.iter().any(|w| matches(&eco.key_pattern(w), &name)) {
        return Some("private");
    }
    match lockfile::origin(eco, e, &opt.portia, &opt.registries) {
        Origin::Private => return Some("private"),
        // 來源是別的地方：名稱可能是內部的，registry 上的同名套件也不是它
        Origin::Other(_) => return Some("other_source"),
        Origin::Official | Origin::WrongPackage(_) => return None,
        Origin::Portia | Origin::Unstated => {}
    }
    let ambiguous = opt.ambiguous.iter().any(|a| a.eq_ignore_ascii_case(eco.osv()));
    (ambiguous && opt.private.is_empty()).then_some("maybe_private")
}

async fn check(lookup: &Lookup, eco: Eco, p: &mut Package, e: &Entry, now: SystemTime, min_age: u64) {
    let f = lookup.version(eco, &e.name, &e.version).await;
    let before = p
        .from
        .clone()
        .filter(|v| !v.contains(',') && *v != p.version && sane(v));
    p.missing = f.missing && !e.minimum;
    apply_license(p, &f);
    p.published = f.published.as_deref().map(|t| clean(t.get(..10).unwrap_or(t), 10));
    p.age_days = f.published.as_deref().and_then(|t| age_days(t, now));
    p.fresh = p.age_days.is_some_and(|d| d < min_age);
    p.scripts = f.scripts.iter().map(|s| clean(s, 200)).collect();
    if e.script && p.scripts.is_empty() {
        p.scripts.push("install script".into());
    }
    if p.integrity.is_none() && differs(&e.hashes, &f.hashes) {
        p.integrity = Some("registry");
    }
    if f.missing && e.minimum {
        p.unchecked = Some("failed");
        p.unchecked_detail = Some("the registry does not have this exact version; NuGet installs the next one".into());
    }
    if !f.failed.is_empty() {
        p.unchecked = Some("failed");
        p.unchecked_detail = Some(clean(&f.failed.join("; "), 300));
    }
    // 升級：原本就有的安裝腳本不再提醒；授權分類變了要寫出原本的
    if let Some(old) = before.filter(|_| !p.scripts.is_empty() || p.license_class > Class::Weak) {
        let o = lookup.version(eco, &e.name, &old).await;
        if !o.scripts.is_empty() && o.failed.is_empty() && same_steps(&o.scripts, &f.scripts) {
            p.scripts.clear();
        }
        if !o.licenses.is_empty() && license::strictest(&o.licenses) != p.license_class {
            p.license_from = Some(clean(&shown(&o.licenses), 200));
        }
    }
}

/// 沒有多出新的步驟 (preinstall、postinstall 等)
fn same_steps(old: &[String], new: &[String]) -> bool {
    let steps = |l: &[String]| {
        l.iter()
            .map(|s| s.split(':').next().unwrap_or_default().to_string())
            .collect::<BTreeSet<_>>()
    };
    steps(new).is_subset(&steps(old))
}

/// 顯示用：PyPI 的 classifier 只留最後一段
pub fn shown(licenses: &[String]) -> String {
    licenses
        .iter()
        .map(|l| l.rsplit(" :: ").next().unwrap_or(l))
        .collect::<Vec<_>>()
        .join(", ")
}

fn apply_license(p: &mut Package, f: &Facts) {
    if !f.licenses.is_empty() {
        let class = license::strictest(&f.licenses);
        // lockfile 寫得比較嚴時保留，不因對外查到較寬的而變寬
        if p.license.is_none() || p.license_class == Class::Unknown || class > p.license_class {
            (p.license, p.license_class) = (Some(clean(&shown(&f.licenses), 200)), class);
        }
        p.license_claimed = false;
    } else if f.failed.is_empty() && p.license_class <= Class::Weak {
        // 查到了，但 registry 沒有寫授權：不採用 lockfile 說的
        p.license_class = Class::Unknown;
    }
}

/// lockfile 的雜湊值不在 registry 公布的清單內。只比對兩邊都有的演算法
fn differs(lock: &BTreeSet<String>, registry: &BTreeSet<String>) -> bool {
    ["sha512-", "sha256:"].iter().any(|algorithm| {
        let of = |set: &BTreeSet<String>| -> BTreeSet<String> {
            set.iter().filter(|h| h.starts_with(algorithm)).cloned().collect()
        };
        let (a, b) = (of(lock), of(registry));
        !b.is_empty() && !a.is_subset(&b)
    })
}

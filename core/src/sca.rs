//! 套件檢查的結果 (`moons/cressida`)：呼叫 cressida、依 `[sca]` 設定判斷哪些要提醒或核准，寫成給使用者與 agent 的文字。
//!
//! lockfile 由 repo 的作者決定，套件資料由套件作者自己填：都不可信，內容重新檢查後才顯示。
//! 沒有檢查成功時一律說明原因，不當成沒有問題。

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::approval_text::one_line;
use crate::cli::Ecosystem;
use crate::config::{Config, ScaConfig};
use crate::engine::Engine;

const CONTAINER: &str = "uran-cressida";
/// OSV-Scanner (90 秒) 加上查詢 (40 秒)
const SCAN_TIMEOUT: Duration = Duration::from_secs(150);
const INFO_TIMEOUT: Duration = Duration::from_secs(60);
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_LOCKFILES: usize = 128 * 1024 * 1024;
const MAX_REPORT: usize = 16 * 1024 * 1024;
/// 核准摘要、給 agent 的結果最多列幾個套件
const MAX_SHOWN: usize = 8;
const MAX_FOR_AGENT: usize = 50;
const MAX_GAPS: usize = 3;
/// 漏洞資料超過幾小時沒更新要寫出來
const STALE_HOURS: u64 = 72;

/// 送給 cressida 的請求
pub enum Call<'a> {
    /// oberon 取出的 lockfile (`container` 為 oberon 或 oberon-github)
    Lockfiles { container: &'a str, id: &'a str },
    /// 直接給內容 (`[{"path", "old", "new", "manifest"}]`)
    Files(Value),
    /// 一個套件的資料
    Info {
        ecosystem: &'a str,
        name: &'a str,
        version: Option<&'a str>,
    },
}

/// (請求, 選項, 最多等多久) → cressida 的 JSON
pub type Runner = dyn Fn(Call, Value, Duration) -> Result<Value, String> + Send + Sync;

pub fn runner(engine: Engine) -> Arc<Runner> {
    Arc::new(move |call, options, limit: Duration| {
        let exec = |container: &str, argv: &[&str], input: Option<&[u8]>, timeout, max| {
            let mut cmd = engine.cli();
            cmd.arg("exec");
            if input.is_some() {
                cmd.arg("-i");
            }
            cmd.arg(container).args(argv);
            crate::process::capture(&mut cmd, input, timeout, max)
        };
        let (op, body, timeout) = match call {
            Call::Lockfiles { container, id } => {
                let raw = exec(
                    container,
                    &["/oberon", "lockfiles", id],
                    None,
                    READ_TIMEOUT.min(limit),
                    MAX_LOCKFILES,
                )
                .ok_or("could not read the lockfiles")?;
                let files: Value = serde_json::from_slice(&raw).map_err(|_| "could not read the lockfiles")?;
                ("scan", json!({"files": files, "options": options}), SCAN_TIMEOUT)
            }
            Call::Files(files) => ("scan", json!({"files": files, "options": options}), SCAN_TIMEOUT),
            Call::Info {
                ecosystem,
                name,
                version,
            } => (
                "info",
                json!({"ecosystem": ecosystem, "name": name, "version": version, "options": options}),
                INFO_TIMEOUT,
            ),
        };
        let out = exec(
            CONTAINER,
            &["/cressida", op],
            Some(body.to_string().as_bytes()),
            timeout.min(limit),
            MAX_REPORT,
        )
        .ok_or("the dependency check service (cressida) is not running or timed out")?;
        serde_json::from_slice(&out).map_err(|_| "the dependency check returned an unreadable result".into())
    })
}

/// 這次檢查最多等多久：tool 呼叫剩下時間的一半，另一半留給檢查之後的 push
fn limit() -> Duration {
    crate::commands::oberon::remaining().map_or(SCAN_TIMEOUT, |d| d / 2)
}

/// cressida 的選項：私有 registry 的網址由設定帶入
pub fn options(cfg: &Config) -> Value {
    let up = &cfg.package.upstreams;
    let private = |eco: Ecosystem| up.all().any(|(e, u)| e == eco && !u.is_public());
    let ambiguous: Vec<&str> = [(Ecosystem::Npm, "npm"), (Ecosystem::Nuget, "NuGet")]
        .into_iter()
        .filter(|(e, _)| private(*e))
        .map(|(_, n)| n)
        .collect();
    let registries: Vec<&String> = up.private().filter_map(|u| u.url.as_ref()).collect();
    let s = &cfg.sca;
    json!({"lookup": s.lookup, "min_age_days": s.min_age_days, "private": s.private, "ambiguous": ambiguous,
        "portia": ["https://portia:8443"], "registries": registries})
}

#[derive(Debug, Deserialize)]
struct Report {
    data_hours: BTreeMap<String, Option<u64>>,
    #[serde(default)]
    vulns_unchecked: Option<String>,
    files: Vec<FileReport>,
    changed: u64,
    packages: Vec<Package>,
    omitted: u64,
    existing_vulnerable: u64,
}

#[derive(Debug, Deserialize)]
struct FileReport {
    path: String,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    manifest_mismatch: Vec<String>,
    #[serde(default)]
    registries: Vec<String>,
    /// 沒有固定版本的相依
    #[serde(default)]
    unresolved: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Class {
    Ok,
    Weak,
    Unknown,
    Gpl,
    Agpl,
}

#[derive(Debug, Deserialize)]
struct Vuln {
    id: String,
    malware: bool,
    severity: String,
    #[serde(default)]
    fixed: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Package {
    ecosystem: String,
    name: String,
    version: String,
    #[serde(default)]
    from: Option<String>,
    #[serde(default)]
    via: Option<String>,
    #[serde(default)]
    dev: bool,
    #[serde(default)]
    license: Option<String>,
    license_class: Class,
    /// 授權只有 lockfile 自己寫，沒有查證過
    #[serde(default)]
    license_claimed: bool,
    #[serde(default)]
    license_from: Option<String>,
    #[serde(default)]
    age_days: Option<u64>,
    #[serde(default)]
    vulns: Vec<Vuln>,
    #[serde(default)]
    fresh: bool,
    #[serde(default)]
    missing: bool,
    #[serde(default)]
    scripts: Vec<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    integrity: Option<String>,
    #[serde(default)]
    unchecked: Option<String>,
}

/// 要看一眼的套件或檔案
#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    /// `npm axios@1.14.1`，或 lockfile 的路徑
    what: String,
    flags: Vec<String>,
    /// 沒有核准頁可看時也要通知使用者
    notify: bool,
    /// 依設定要先核准
    ask: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Checked {
    changed: u64,
    items: Vec<Item>,
    /// (授權, 套件數)，多的在前
    licenses: Vec<(String, u64)>,
    existing_vulnerable: u64,
    /// 沒有檢查到的部分
    gaps: Vec<String>,
    /// 沒有對外查詢的套件數 (私有，或分不出是不是私有)
    private: u64,
    maybe_private: u64,
    /// 有授權沒有查到 (查詢失敗、來源不是 registry、分不出是不是私有、lockfile 讀不懂、數量超過上限)：
    /// 設成 `ask` 時不能當成沒問題
    blind: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sca {
    result: Result<Checked, String>,
    /// 沒有檢查成功時也要核准 (有任何授權設成 `ask`)
    asks: bool,
}

/// 摘要的格式用到的符號：值裡面不能有 (WebUI 依它們拆欄位)
fn value(s: &str, max: usize) -> String {
    one_line(s, max)
        .chars()
        .map(|c| match c {
            '(' => '[',
            ')' => ']',
            ',' | ';' => '/',
            '"' | '\\' | '`' => '\'',
            // `…` 是「沒有列完要核准的內容」的記號
            '…' => '.',
            c => c,
        })
        .collect()
}

fn severity(s: &str) -> Option<&'static str> {
    ["critical", "high", "medium", "low"].into_iter().find(|x| *x == s)
}

impl Package {
    fn item(&self, cfg: &ScaConfig) -> Option<Item> {
        let mut flags = Vec::new();
        let (mut notify, mut ask) = (false, false);
        if let Some(m) = self.vulns.iter().find(|v| v.malware) {
            flags.push(format!("malware {}", value(&m.id, 40)));
            notify = true;
        }
        let vulns: Vec<&Vuln> = self.vulns.iter().filter(|v| !v.malware).collect();
        if !vulns.is_empty() {
            let worst = ["critical", "high", "medium", "low"]
                .into_iter()
                .find(|s| vulns.iter().any(|v| severity(&v.severity) == Some(s)));
            notify |= matches!(worst, Some("critical" | "high"));
            flags.push(
                format!(
                    "{} known, worst {}",
                    plural(vulns.len(), "vulnerability", "vulnerabilities"),
                    worst.unwrap_or("unknown")
                )
                .replace(',', " /"),
            );
        }
        if let Some(s) = &self.source {
            flags.push(format!("downloads from {}", value(s, 120)));
            notify = true;
        }
        match self.integrity.as_deref() {
            Some("changed") => flags.push("hash changed for the same version".into()),
            Some(_) => flags.push("hash differs from the registry".into()),
            None => {}
        }
        notify |= self.integrity.is_some();
        if self.missing {
            flags.push("not in the registry".into());
            notify = true;
        }
        let mode = match self.license_class {
            Class::Ok | Class::Weak => "off",
            // 沒有對外查的私有套件：不知道授權是預期的
            Class::Unknown if self.is_private() => "off",
            Class::Unknown => &cfg.license_unknown,
            Class::Gpl => &cfg.license_gpl,
            Class::Agpl => &cfg.license_agpl,
        };
        if mode != "off" {
            let text = self.license.as_deref().map(|l| value(l, 60));
            flags.push(match (self.license_class, text) {
                (Class::Unknown, None) => "unknown license".into(),
                (Class::Unknown, Some(l)) => format!("unrecognized license {l}"),
                (_, l) => format!("license {}", l.unwrap_or_default()),
            });
            if let Some(from) = &self.license_from {
                flags.push(format!("license was {}", value(from, 60)));
            }
            notify |= self.license_class != Class::Unknown;
            ask = mode == "ask";
        }
        if self.fresh {
            flags.push(format!(
                "published {} ago",
                plural(self.age_days.unwrap_or(0) as usize, "day", "days")
            ));
            notify = true;
        }
        if !self.scripts.is_empty() {
            flags.push("runs a script when installed".into());
        }
        if self.unchecked.is_some() && !self.is_private() && !flags.is_empty() {
            flags.push("not fully checked".into());
        }
        if self.is_private() && !flags.is_empty() {
            let maybe = self.unchecked.as_deref() == Some("maybe_private");
            flags.push(format!(
                "not looked up online: {} private",
                if maybe { "may be" } else { "is" }
            ));
        }
        (!flags.is_empty()).then(|| {
            if let Some(via) = &self.via {
                flags.push(format!("needed by {}", value(via, 100)));
            }
            if self.dev {
                flags.push("development only".into());
            }
            let mut what = format!(
                "{} {}@{}",
                value(&self.ecosystem, 20),
                value(&self.name, 100),
                value(&self.version, 40)
            );
            if let Some(from) = self.from.as_ref().filter(|f| **f != self.version) {
                what.push_str(&format!(" from {}", value(from, 60)));
            }
            Item {
                what,
                flags,
                notify,
                ask,
            }
        })
    }

    fn is_private(&self) -> bool {
        matches!(self.unchecked.as_deref(), Some("private" | "maybe_private"))
    }

    /// 給 agent 的修法：能修好所有漏洞的版本不一定存在，只列各自修好的版本
    fn fixes(&self) -> Vec<String> {
        self.vulns
            .iter()
            .take(10)
            .map(|v| match &v.fixed {
                Some(f) => format!("{} (fixed in {})", value(&v.id, 40), value(f, 40)),
                None => value(&v.id, 40),
            })
            .collect()
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl Sca {
    /// 檢查一組 lockfile；`hide`：不能顯示的路徑換成說明
    pub fn run(run: Option<&Runner>, call: Call, cfg: &Config, hide: impl Fn(&str) -> Option<String>) -> (Self, Value) {
        let asks = cfg.sca.asks();
        let out = run
            .ok_or_else(|| "container engine is not available".to_string())
            .and_then(|r| r(call, options(cfg), limit()));
        let out = match out {
            Ok(v) => v,
            Err(e) => return (Self::failed(&e, asks), Value::Null),
        };
        let result = serde_json::from_value::<Report>(out)
            .map_err(|_| "invalid result".to_string())
            .map(|r| (checked(&r, &cfg.sca, hide), details(&r)));
        match result {
            Ok((c, d)) => (Self { result: Ok(c), asks }, d),
            Err(e) => (Self::failed(&e, asks), Value::Null),
        }
    }

    pub fn failed(why: &str, asks: bool) -> Self {
        Self {
            result: Err(value(why, 160)),
            asks,
        }
    }

    /// 依設定要先核准才能 push
    pub fn needs_approval(&self) -> bool {
        self.asks
            && match &self.result {
                Ok(c) => c.blind || c.items.iter().any(|i| i.ask),
                Err(_) => true,
            }
    }

    /// 一行的數量 (任務紀錄、核准摘要)
    pub fn counts(&self) -> String {
        let c = match &self.result {
            Ok(c) => c,
            Err(e) => return format!("not checked (\"{e}\")"),
        };
        let mut out = format!("{} changed, {} to check", c.changed, c.items.len());
        if c.existing_vulnerable > 0 {
            out.push_str(&format!(", {} already vulnerable before", c.existing_vulnerable));
        }
        let private = c.private + c.maybe_private;
        if private > 0 {
            out.push_str(&format!(", {private} not looked up"));
        }
        if !c.licenses.is_empty() {
            let list: Vec<String> = c.licenses.iter().take(4).map(|(l, n)| format!("{l} {n}")).collect();
            let more = c.licenses.len().saturating_sub(4);
            let more = if more > 0 {
                format!(" / {more} more")
            } else {
                String::new()
            };
            out.push_str(&format!(", licenses \"{}{more}\"", list.join(" / ")));
        }
        // 讀不懂的檔案可以有很多個，不能把要注意的套件擠掉
        for g in c.gaps.iter().take(MAX_GAPS) {
            let g: String = g.chars().take(120).collect();
            out.push_str(&format!(", incomplete \"{g}\""));
        }
        if c.gaps.len() > MAX_GAPS {
            out.push_str(&format!(", incomplete \"{} more problems\"", c.gaps.len() - MAX_GAPS));
        }
        out
    }

    /// 核准摘要的開頭。`short`：只留數量
    fn head(&self, short: bool) -> String {
        let ask = if self.needs_approval() { "NEEDS APPROVAL: " } else { "" };
        let counts = match &self.result {
            Ok(c) if short => {
                let gaps = match c.gaps.len() {
                    0 => String::new(),
                    n => format!(", incomplete \"{n} problems\""),
                };
                format!("{} changed, {} to check{gaps}", c.changed, c.items.len())
            }
            _ => self.counts(),
        };
        format!("PACKAGES: {ask}{counts}")
    }

    /// 核准摘要的一段。`room`：可用的字元數；放不下時依序省略細節、套件，只有提醒時才整段省略
    pub fn approval_note(&self, room: usize) -> String {
        // 至少留得下一個套件，否則開頭改用短的
        let first = match &self.result {
            Ok(c) => c.items.first().map_or(0, |i| i.text().chars().count() + 2),
            Err(_) => 0,
        };
        let full = self.head(false);
        let mut out = if full.chars().count() + first + 42 > room {
            self.head(true)
        } else {
            full
        };
        if let Ok(c) = &self.result {
            // 結尾的 `, ... and N more; ` 一定放得下
            let reserve = 40;
            let mut shown = 0;
            for i in c.items.iter().take(MAX_SHOWN) {
                let item = format!("{}{}", if shown == 0 { ": " } else { ", " }, i.text());
                if out.chars().count() + item.chars().count() + reserve > room {
                    break;
                }
                out.push_str(&item);
                shown += 1;
            }
            if shown > 0 && c.items.len() > shown {
                out.push_str(&format!(", ... and {} more", c.items.len() - shown));
            }
        }
        out.push_str("; ");
        if out.chars().count() > room && !self.needs_approval() {
            return String::new();
        }
        out
    }

    /// 只有數量時的長度：CI 檔案清單列不完時先留給它
    pub fn min_len(&self) -> usize {
        self.head(true).chars().count() + 2
    }

    /// 已經 push、沒有核准頁可看時通知使用者的內容；沒有要注意的為 `None`
    pub fn notice(&self) -> Option<String> {
        let c = match &self.result {
            Ok(c) => c,
            Err(e) => return Some(format!("its packages: the dependency check did not run (\"{e}\")")),
        };
        let items: Vec<String> = c.items.iter().filter(|i| i.notify).map(Item::text).collect();
        if items.is_empty() {
            let gap = c.gaps.first()?;
            return Some(format!("its packages: the dependency check is incomplete (\"{gap}\")"));
        }
        let more = items.len().saturating_sub(MAX_SHOWN);
        let more = if more > 0 {
            format!(" and {more} more")
        } else {
            String::new()
        };
        Some(format!(
            "its packages: {}{more}",
            items[..items.len().min(MAX_SHOWN)].join("; ")
        ))
    }

    /// 給 agent 的結果
    pub fn for_agent(&self) -> Value {
        let c = match &self.result {
            Ok(c) => c,
            Err(e) => return json!({"error": e}),
        };
        let list: Vec<String> = c.items.iter().take(MAX_FOR_AGENT).map(Item::text).collect();
        let mut v = json!({"changed": c.changed, "to_check": list});
        let more = c.items.len().saturating_sub(MAX_FOR_AGENT);
        for (k, n) in [
            ("not_listed", more as u64),
            ("already_vulnerable_before", c.existing_vulnerable),
        ] {
            if n > 0 {
                v[k] = json!(n);
            }
        }
        if c.private + c.maybe_private > 0 {
            v["not_looked_up_online"] = json!({
                "private": c.private,
                "maybe_private": c.maybe_private,
                "skipped": NOT_LOOKED_UP,
                "still_checked": STILL_CHECKED,
            });
            if c.maybe_private > 0 {
                v["not_looked_up_online"]["maybe_private_why"] = json!(MAYBE_PRIVATE);
            }
        }
        if !c.gaps.is_empty() {
            v["incomplete"] = json!(c.gaps);
        }
        if !c.licenses.is_empty() {
            v["licenses"] = json!(c.licenses.iter().map(|(l, n)| format!("{l}: {n}")).collect::<Vec<_>>());
        }
        v
    }
}

/// 私有 (或分不出來) 的套件不送名稱出去，所以沒有的資料；漏洞在本機比對，仍然有
const NOT_LOOKED_UP: &str = "their names were not sent to a registry or deps.dev, so uran does not know their license (beyond what the \
                             lockfile says), publish date, install scripts (except where the lockfile marks them), whether the version exists there, or whether the hash matches";
const STILL_CHECKED: &str = "known vulnerabilities and malware (compared offline: they can be in to_check too), and the source and hash \
                             in the lockfile";
const MAYBE_PRIVATE: &str = "a private registry is set, but not which packages are private (sca.private), so uran cannot tell. Once the \
                             user fills that in, the others are looked up";

impl Item {
    fn text(&self) -> String {
        format!("\"{}\" ({})", self.what, self.flags.join(", "))
    }
}

/// `scan_packages` 的完整結果：每個套件的授權，與漏洞在哪個版本修好
fn details(r: &Report) -> Value {
    let list: Vec<Value> = r
        .packages
        .iter()
        .filter(|p| !p.vulns.is_empty())
        .take(MAX_FOR_AGENT)
        .map(|p| json!({"package": format!("{} {}@{}", value(&p.ecosystem, 20), value(&p.name, 100), value(&p.version, 40)), "advisories": p.fixes()}))
        .collect();
    json!(list)
}

fn checked(r: &Report, cfg: &ScaConfig, hide: impl Fn(&str) -> Option<String>) -> Checked {
    let path = |f: &str| value(&hide(f).unwrap_or_else(|| f.to_string()), 200);
    let mut items = Vec::new();
    let mut gaps = Vec::new();
    for f in &r.files {
        let mut flags = Vec::new();
        if !f.manifest_mismatch.is_empty() {
            let names: Vec<String> = f.manifest_mismatch.iter().take(5).map(|n| value(n, 60)).collect();
            flags.push(format!("does not match package.json: {}", names.join(" ")));
        }
        for r in f.registries.iter().take(5) {
            flags.push(format!("downloads from {}", value(r, 120)));
        }
        let notify = !flags.is_empty();
        if !f.unresolved.is_empty() {
            let names: Vec<String> = f.unresolved.iter().take(5).map(|n| value(n, 60)).collect();
            let more = f.unresolved.len().saturating_sub(5);
            let more = if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            };
            flags.push(format!("no fixed version: {}{more}", names.join(" ")));
        }
        if !flags.is_empty() {
            items.push(Item {
                what: path(&f.path),
                flags,
                notify,
                ask: false,
            });
        }
        if let Some(e) = &f.error {
            gaps.push(format!("{}: {}", path(&f.path), value(e, 80)));
        }
    }
    items.extend(r.packages.iter().filter_map(|p| p.item(cfg)));
    // 列不完時最重要的要在前面：惡意套件、要核准的、要通知的
    items.sort_by_key(|i| {
        let malware = i.flags.first().is_some_and(|f| f.starts_with("malware "));
        (!malware, !i.ask, !i.notify)
    });
    if let Some(e) = &r.vulns_unchecked {
        gaps.push(format!("vulnerabilities: {}", value(e, 120)));
    }
    if let Some(h) = r.data_hours.values().flatten().max().filter(|h| **h >= STALE_HOURS) {
        gaps.push(format!("vulnerability data is {} days old", h / 24));
    }
    if r.omitted > 0 {
        gaps.push(format!("{} packages are not listed", r.omitted));
    }
    let failed = r
        .packages
        .iter()
        .filter(|p| matches!(p.unchecked.as_deref(), Some("failed" | "timeout" | "limit")))
        .count();
    if failed > 0 {
        gaps.push(format!("could not look up {}", plural(failed, "package", "packages")));
    }
    let mut licenses: BTreeMap<String, u64> = BTreeMap::new();
    for p in r.packages.iter().filter(|p| !p.is_private()) {
        let name = p.license.as_deref().map_or("unknown".to_string(), |l| value(l, 40));
        *licenses.entry(name).or_default() += 1;
    }
    let mut licenses: Vec<(String, u64)> = licenses.into_iter().collect();
    licenses.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    let count = |why: &str| {
        r.packages
            .iter()
            .filter(|p| p.unchecked.as_deref() == Some(why))
            .count() as u64
    };
    let unseen = |p: &&Package| {
        (p.license_class == Class::Unknown || p.license_claimed)
            && p.unchecked.as_deref().is_some_and(|u| u != "private")
    };
    // 裝到的不一定是查到的那一個：授權不能算數
    let doubtful = |p: &Package| p.missing || p.source.is_some() || p.integrity.is_some();
    let blind_file = |f: &FileReport| {
        f.error.is_some() || !f.registries.is_empty() || !f.unresolved.is_empty() || !f.manifest_mismatch.is_empty()
    };
    let blind = r.omitted > 0 || r.files.iter().any(blind_file) || r.packages.iter().any(|p| unseen(&p) || doubtful(p));
    Checked {
        blind,
        changed: r.changed,
        items,
        licenses,
        existing_vulnerable: r.existing_vulnerable,
        gaps,
        private: count("private"),
        maybe_private: count("maybe_private"),
    }
}

/// 在 agent 容器內讀 lockfile 的 script：`$1` 為 workspace 內的目錄。
/// 每個檔案一行 JSON。不看 `node_modules` 等安裝出來的目錄；symlink、太大的檔案與第 100 個之後的不讀，但會寫出來
pub const READ_SCRIPT: &str = r#"cd "$1" || exit 1
find . \( -name node_modules -o -name .git -o -name target -o -name .venv \) -prune -o \( -type f -o -type l \) \( \
  -name package-lock.json -o -name npm-shrinkwrap.json -o -name yarn.lock -o -name pnpm-lock.yaml -o -name bun.lock \
  -o -name Cargo.lock -o -name uv.lock -o -name poetry.lock -o -name pdm.lock -o -name Pipfile.lock \
  -o -name packages.lock.json -o -name 'requirements*.txt' -o -name Directory.Packages.props -o -name packages.config \
  -o -name '*.csproj' -o -name '*.fsproj' -o -name '*.vbproj' \) -print | { n=0; while IFS= read -r f; do
  n=$((n + 1)); why=
  if [ "$n" -gt 100 ]; then f=./; why='more than 100 lockfiles, the rest were not read'
  elif [ -L "$f" ]; then why='a symlink, not read'
  elif [ ! -r "$f" ]; then why='could not be read'
  elif [ "$(wc -c < "$f")" -gt 16777216 ]; then why='larger than 16 MB, not read'
  fi
  if [ -n "$why" ]; then jq -nc --arg p "${f#./}" --arg s "$why" '{path: $p, skipped: $s}'
  else jq -Rsc --arg p "${f#./}" '{path: $p, new: .}' "$f"; fi
  [ "$n" -le 100 ] || break
done; }"#;

/// [`READ_SCRIPT`] 的輸出 → [`Call::Files`]
pub fn read_files(out: &[u8]) -> Option<Value> {
    let files: Option<Vec<Value>> = String::from_utf8_lossy(out)
        .lines()
        .map(|l| {
            let v: Value = serde_json::from_str(l).ok()?;
            let path = v.get("path")?.as_str()?;
            Some(match v.get("skipped").and_then(Value::as_str) {
                Some(why) => json!({"path": path, "skipped": why}),
                None => json!({"path": path, "new": v.get("new")?.as_str()?}),
            })
        })
        .collect();
    files.map(Value::Array)
}

/// 審查套件時顯示的資料 (`cressida info`)，檢查過的欄位；失敗時為原因
pub fn info(run: Option<&Runner>, cfg: &Config, eco: &str, name: &str, version: Option<&str>) -> Result<Value, String> {
    #[derive(Deserialize)]
    struct Info {
        #[serde(default)]
        version: Option<String>,
        missing: bool,
        #[serde(default)]
        license: Option<String>,
        license_class: Class,
        #[serde(default)]
        downloads: Option<u64>,
        downloads_monthly: bool,
        #[serde(default)]
        stars: Option<u64>,
        #[serde(default)]
        repo: Option<String>,
        repo_verified: bool,
        #[serde(default)]
        first_days: Option<u64>,
        #[serde(default)]
        version_days: Option<u64>,
        #[serde(default)]
        scripts: Vec<String>,
        #[serde(default)]
        vulns: Vec<Vuln>,
        #[serde(default)]
        unchecked: Option<String>,
    }
    let run = run.ok_or("container engine is not available")?;
    let out = run(
        Call::Info {
            ecosystem: eco,
            name,
            version,
        },
        options(cfg),
        limit(),
    )?;
    let i: Info = serde_json::from_value(out).map_err(|_| "invalid result")?;
    // 網址只接受固定的形狀，WebUI 才組成連結
    let repo = i.repo.filter(|r| {
        let mut p = r.split('/');
        matches!(p.next(), Some("github.com" | "gitlab.com" | "bitbucket.org"))
            && p.clone().count() == 2
            && p.all(|s| {
                !s.is_empty()
                    && !s.starts_with('.')
                    && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            })
    });
    let malware = i.vulns.iter().find(|v| v.malware).map(|v| value(&v.id, 40));
    let license_class = match i.license_class {
        Class::Ok => "ok",
        Class::Weak => "weak",
        Class::Unknown => "unknown",
        Class::Gpl => "gpl",
        Class::Agpl => "agpl",
    };
    Ok(json!({
        "version": i.version.map(|v| value(&v, 60)),
        "missing": i.missing,
        "license": i.license.map(|l| one_line(&l, 120)),
        "license_class": license_class,
        "downloads": i.downloads,
        "downloads_monthly": i.downloads_monthly,
        "stars": i.stars,
        "repo": repo,
        "repo_verified": i.repo_verified,
        "first_days": i.first_days,
        "version_days": i.version_days,
        "fresh": i.version_days.is_some_and(|d| d < u64::from(cfg.sca.min_age_days)),
        "scripts": i.scripts.iter().take(5).map(|s| one_line(s, 200)).collect::<Vec<_>>(),
        "malware": malware,
        "vulns": i.vulns.iter().filter(|v| !v.malware).count(),
        "unchecked": i.unchecked.map(|u| one_line(&u, 200)),
    }))
}

/// WebUI 解析的樣本 (`approval_text.rs` 的測試)
#[cfg(test)]
pub(crate) fn sample(report: Value, license_agpl: &str) -> Sca {
    let mut cfg = Config::default();
    cfg.sca.license_agpl = license_agpl.into();
    let run: Arc<Runner> = Arc::new(move |_, _, _| {
        let out = report.clone();
        out.get("error")
            .and_then(Value::as_str)
            .map_or(Ok(out.clone()), |e| Err(e.into()))
    });
    Sca::run(Some(&*run), Call::Files(json!([])), &cfg, |_| None).0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(packages: Value) -> Value {
        json!({"data_hours": {"npm": 2}, "files": [{"path": "web/package-lock.json"}], "changed": 3,
            "packages": packages, "omitted": 0, "existing_vulnerable": 0})
    }

    fn run(out: Value, cfg: &Config) -> Sca {
        let r: Arc<Runner> = Arc::new(move |_, _, _| Ok(out.clone()));
        Sca::run(Some(&*r), Call::Files(json!([])), cfg, |p| {
            p.contains("secret").then(|| "(hidden)".into())
        })
        .0
    }

    fn pkg(name: &str, class: &str, extra: Value) -> Value {
        let mut v = json!({"ecosystem": "npm", "name": name, "version": "1.0.0", "files": [], "license_class": class});
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        v
    }

    #[test]
    fn flags_follow_the_settings() {
        let mut cfg = Config::default();
        let out = report(json!([
            pkg(
                "bad",
                "ok",
                json!({"license": "MIT", "vulns": [{"id": "MAL-1", "malware": true, "severity": "unknown"},
                {"id": "GHSA-1", "malware": false, "severity": "high", "fixed": "2.0.0"}]})
            ),
            pkg(
                "net",
                "agpl",
                json!({"license": "AGPL-3.0-only", "license_from": "MIT", "from": "0.9.0", "via": "app"})
            ),
            pkg("mine", "unknown", json!({"unchecked": "private"})),
            pkg("fine", "ok", json!({"license": "MIT"})),
            pkg(
                "new",
                "unknown",
                json!({"fresh": true, "age_days": 1, "scripts": ["install: x"], "dev": true})
            ),
        ]));
        let s = run(out.clone(), &cfg);
        assert_eq!(
            s.approval_note(2000),
            "PACKAGES: 3 changed, 3 to check, 1 not looked up, licenses \"MIT 2 / AGPL-3.0-only 1 / unknown 1\": \
             \"npm bad@1.0.0\" (malware MAL-1, 1 vulnerability known / worst high), \
             \"npm net@1.0.0 from 0.9.0\" (license AGPL-3.0-only, license was MIT, needed by app), \
             \"npm new@1.0.0\" (unknown license, published 1 day ago, runs a script when installed, development only); "
        );
        assert!(!s.needs_approval() && s.notice().unwrap().contains("AGPL"));
        // 放不下：只列數量；連數量都放不下時省略 (只是提醒)
        assert_eq!(s.approval_note(130).matches("npm").count(), 0);
        assert_eq!(s.approval_note(20), "");

        cfg.sca.license_agpl = "ask".into();
        let s = run(out.clone(), &cfg);
        assert!(s.needs_approval());
        let note = s.approval_note(20);
        assert!(
            note.starts_with("PACKAGES: NEEDS APPROVAL: 3 changed"),
            "要核准的一定寫出來：{note}"
        );
        // 惡意套件最先，再來是要核准的
        let at = |what: &str| s.approval_note(2000).find(what).unwrap();
        assert!(at("npm bad") < at("npm net") && at("npm net") < at("npm new"));

        cfg.sca.license_agpl = "off".into();
        cfg.sca.license_unknown = "off".into();
        assert!(!run(out, &cfg).counts().is_empty());
        let only = report(json!([pkg("net", "agpl", json!({"license": "AGPL-3.0-only"}))]));
        assert_eq!(run(only, &cfg).for_agent()["to_check"], json!([]));
    }

    #[test]
    fn a_check_that_did_not_run_is_not_a_pass() {
        let mut cfg = Config::default();
        let fail: Arc<Runner> = Arc::new(|_, _, _| Err("cressida (x); \"y\"".into()));
        for ask in [false, true] {
            if ask {
                cfg.sca.license_gpl = "ask".into();
            }
            let bad = [
                Sca::run(None, Call::Files(json!([])), &cfg, |_| None).0,
                Sca::run(Some(&*fail), Call::Files(json!([])), &cfg, |_| None).0,
                run(json!({"changed": 0}), &cfg),
            ];
            for s in bad {
                assert_eq!(s.needs_approval(), ask);
                assert!(s.notice().unwrap().contains("did not run"));
                assert!(s.for_agent()["error"].is_string());
                assert!(s.approval_note(2000).contains("not checked (\""));
            }
        }
        // 沒有查證的授權：設成 `ask` 時要核准；真的私有與查證過的不用
        let mut cfg = Config::default();
        cfg.sca.license_agpl = "ask".into();
        for (extra, ask) in [
            (json!({"unchecked": "limit", "license_claimed": true}), true),
            (json!({"unchecked": "timeout", "license_claimed": true}), true),
            (json!({"unchecked": "other_source", "license_claimed": true}), true),
            (json!({"unchecked": "failed"}), false),
            (json!({"unchecked": "private", "license_claimed": true}), false),
            (json!({}), false),
        ] {
            let s = run(report(json!([pkg("x", "ok", extra.clone())])), &cfg);
            assert_eq!(s.needs_approval(), ask, "{extra}");
        }
        for (extra, ask) in [
            (json!({"missing": true}), true),
            (json!({"source": "https://registry.npmjs.org/y"}), true),
            (json!({"integrity": "registry"}), true),
            (json!({"fresh": true}), false),
        ] {
            let s = run(report(json!([pkg("x", "ok", extra.clone())])), &cfg);
            assert_eq!(s.needs_approval(), ask, "{extra}");
        }
        for (key, value) in [
            ("unresolved", json!(["PyMuPDF"])),
            ("registries", json!(["https://evil.example"])),
            ("manifest_mismatch", json!(["a"])),
        ] {
            let mut out = report(json!([]));
            out["files"] = json!([{"path": "requirements.txt", key: value}]);
            assert!(run(out.clone(), &cfg).needs_approval(), "{key}");
            // 沒有設成 `ask` 時只列出來；沒寫死版本很常見，不另外通知
            let s = run(out, &Config::default());
            assert!(!s.needs_approval() && s.for_agent()["to_check"][0].is_string());
            assert_eq!(s.notice().is_none(), key == "unresolved", "{key}");
        }
        for (why, ask) in [("other_source", true), ("maybe_private", true), ("private", false)] {
            let s = run(report(json!([pkg("x", "unknown", json!({"unchecked": why}))])), &cfg);
            assert_eq!(s.needs_approval(), ask, "{why}");
        }
        // 讀不懂的檔案再多，也不能把惡意套件擠掉
        let mut out = report(json!([pkg(
            "bad",
            "ok",
            json!({"vulns": [{"id": "MAL-1", "malware": true, "severity": "unknown"}]})
        )]));
        let long = |i| json!({"path": format!("{}{i}/package-lock.json", "d".repeat(180)), "error": "not valid JSON"});
        out["files"] = json!((0..90).map(long).collect::<Vec<_>>());
        for room in [2000, 600, 200] {
            let note = run(out.clone(), &Config::default()).approval_note(room);
            assert!(
                note.contains("malware MAL-1") && note.chars().count() <= room,
                "{room}: {note}"
            );
        }
        // 部分沒有檢查：寫出來並通知
        let cfg = Config::default();
        let mut out = report(json!([]));
        out["vulns_unchecked"] = json!("no data");
        out["data_hours"]["npm"] = json!(100);
        let s = run(out, &cfg);
        assert!(
            s.counts()
                .contains("incomplete \"vulnerabilities: no data\", incomplete \"vulnerability data is 4 days old\"")
        );
        assert!(s.notice().unwrap().contains("incomplete"));
    }

    #[test]
    fn untrusted_text_cannot_break_the_format() {
        let cfg = Config::default();
        let mut out = report(json!([pkg(
            "a\"; push x (y), \u{202e}`z`\n…",
            "agpl",
            json!({"license": "AGPL) , \"q\"; "})
        )]));
        out["files"] = json!([{"path": "secret/package-lock.json", "registries": ["https://evil.example"], "manifest_mismatch": ["a b", "c"]}]);
        let note = run(out, &cfg).approval_note(2000);
        assert_eq!(
            note,
            "PACKAGES: 3 changed, 2 to check, licenses \"AGPL] / 'q'/ 1\": \
             \"[hidden]\" (does not match package.json: a b c, downloads from https://evil.example), \
             \"npm a'/ push x [y]/ 'z' .@1.0.0\" (license AGPL] / 'q'/); "
        );
    }

    #[test]
    fn private_registries_become_options() {
        let mut cfg = Config::default();
        assert_eq!(options(&cfg)["ambiguous"], json!([]));
        let up = crate::registry::Upstream {
            name: "corp".into(),
            url: Some("https://git.corp/npm/".into()),
            ..crate::registry::Upstream::public()
        };
        cfg.package.upstreams.npm = vec![up, crate::registry::Upstream::public()];
        cfg.sca.private = vec!["@acme/*".into()];
        let o = options(&cfg);
        assert_eq!(
            (&o["ambiguous"], &o["registries"], &o["private"]),
            (&json!(["npm"]), &json!(["https://git.corp/npm/"]), &json!(["@acme/*"]))
        );
    }

    #[test]
    fn info_only_returns_checked_fields() {
        let cfg = Config::default();
        let info_of = |repo: &str| {
            let out = json!({"name": "x", "version": "1", "missing": false, "license": "MIT", "license_class": "ok", "downloads": 5,
                "downloads_monthly": true, "repo": repo, "repo_verified": false, "version_days": 2,
                "vulns": [{"id": "MAL-1", "malware": true, "severity": "unknown"}]});
            let r: Arc<Runner> = Arc::new(move |_, _, _| Ok(out.clone()));
            info(Some(&*r), &cfg, "npm", "x", None).unwrap()
        };
        let i = info_of("github.com/a/b");
        assert_eq!(
            (&i["repo"], &i["fresh"], &i["malware"]),
            (&json!("github.com/a/b"), &json!(true), &json!("MAL-1"))
        );
        for bad in [
            "github.com/a",
            "evil.example/a/b",
            "github.com/a/b/c",
            "github.com/../b",
            "github.com/a/b?x",
            "javascript:x//y",
        ] {
            assert_eq!(info_of(bad)["repo"], Value::Null, "{bad}");
        }
    }

    #[test]
    fn reads_the_lockfiles_of_a_folder() {
        if !std::process::Command::new("jq")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
        {
            assert!(std::env::var_os("URAN_REQUIRE_TOOL_TESTS").is_none(), "jq is missing");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let write = |p: &str, t: &str| {
            let p = dir.path().join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, t).unwrap();
        };
        write("a b/package-lock.json", "{\"x\":\"\\n\"}\n");
        write("node_modules/x/package-lock.json", "no");
        write("readme.md", "no");
        std::os::unix::fs::symlink("/etc/passwd", dir.path().join("yarn.lock")).unwrap();
        let out = std::process::Command::new("sh")
            .args(["-c", READ_SCRIPT, "sh"])
            .arg(dir.path())
            .output()
            .unwrap();
        // find 的順序依檔案系統
        let sorted = |out: &[u8]| {
            let mut files: Vec<Value> = serde_json::from_value(read_files(out).unwrap()).unwrap();
            files.sort_by_key(|f| f["path"].to_string());
            json!(files)
        };
        assert_eq!(
            sorted(&out.stdout),
            json!([{"path": "a b/package-lock.json", "new": "{\"x\":\"\\n\"}\n"}, {"path": "yarn.lock", "skipped": "a symlink, not read"}])
        );
        // 檔名有換行：讀不到，但要說出來
        write("n\nl/requirements.txt", "x==1\n");
        let out = std::process::Command::new("sh")
            .args(["-c", READ_SCRIPT, "sh"])
            .arg(dir.path())
            .output()
            .unwrap();
        assert!(sorted(&out.stdout).to_string().contains("could not be read"));
        // 太大與太多的不讀，但要說出來
        std::fs::File::create(dir.path().join("Cargo.lock"))
            .unwrap()
            .set_len(16 * 1024 * 1024 + 1)
            .unwrap();
        for i in 0..110 {
            write(&format!("p/{i}.csproj"), "<x/>");
        }
        let out = std::process::Command::new("sh")
            .args(["-c", READ_SCRIPT, "sh"])
            .arg(dir.path())
            .output()
            .unwrap();
        let files = read_files(&out.stdout).unwrap();
        let files = files.as_array().unwrap();
        assert_eq!(files.len(), 101);
        assert_eq!(files[100]["skipped"], "more than 100 lockfiles, the rest were not read");
        let big = files.iter().find(|f| f["path"] == "Cargo.lock");
        assert!(big.is_none_or(|f| f["skipped"] == "larger than 16 MB, not read"));
        assert!(read_files(b"not json").is_none());
    }
}

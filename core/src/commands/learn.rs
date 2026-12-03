//! `uran package learn`：學習模式。期間 Portia 對不在白名單的套件只記錄、不阻擋，
//! 到期由 Portia 自行恢復阻擋 (`[learn] until_unix`)；`stop` 可提早結束。
//! 結束後 `review` 從稽核報表取出「下載了但不在白名單」的套件，確認後加入白名單。
//!
//! 狀態在 `~/.uran/state/learn.toml` (只有主機可寫)；存在即代表學習中或待審查。
//! 讀不到或格式錯誤時視為沒有學習模式 (fail closed：Portia 照常阻擋)。

use std::io::{BufRead, IsTerminal, Write};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Context, audit, policy, services};
use crate::assets;
use crate::cli::{Ecosystem, LearnCmd, Service};
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::time;

const FILE: &str = "learn.toml";
pub const MAX_MINUTES: u64 = 60;
/// 報表一次取回的上限 (prospero `--limit` 的最大值)。
const REPORT_LIMIT: usize = 10_000;
/// 報表容器的時間與輸出上限 (titania 等待寫入類與報表 90 秒)
const REPORT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
const REPORT_MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub started_unix: u64,
    pub until_unix: u64,
    /// 到期 (依主機時鐘) 後，Portia 已以沒有 `[learn]` 的設定重建 (或沒在執行)。
    #[serde(default)]
    pub ended: bool,
}

impl State {
    fn active(&self, now: u64) -> bool {
        !self.ended && now < self.until_unix
    }
}

fn now_unix() -> u64 {
    (time::now_ms() / 1000).max(0) as u64
}

pub fn load(home: &Home) -> Option<State> {
    home::read_state::<State>(home, FILE).filter(window_ok)
}

/// 狀態檔的學習期必須在 0..=[`MAX_MINUTES`] 分鐘之內 (被竄改成更長時視為沒有學習模式)。
fn window_ok(s: &State) -> bool {
    s.started_unix <= s.until_unix && s.until_unix - s.started_unix <= MAX_MINUTES * 60
}

fn check_minutes(minutes: u64) -> Result<()> {
    if (1..=MAX_MINUTES).contains(&minutes) {
        Ok(())
    } else {
        Err(Error::new(format!("--minutes must be 1..={MAX_MINUTES}")))
    }
}

/// 報表筆數達到 [`REPORT_LIMIT`] 時可能被截斷。
fn report_truncated(entries: usize) -> bool {
    entries >= REPORT_LIMIT
}

fn save(home: &Home, s: &State) -> Result<()> {
    home::write_state(home, FILE, s)
}

fn clear(home: &Home) -> Result<()> {
    home::remove_state(home, FILE)
}

/// 交給 Portia 的 `until_unix`：只在主機時鐘判斷仍在學習時帶入。
/// Portia 自己也會到期，但容器 (macOS 為 VM) 的時鐘可能落後主機；到期後一律移除 `[learn]`。
pub fn portia_until(home: &Home) -> Option<u64> {
    load(home).filter(|s| s.active(now_unix())).map(|s| s.until_unix)
}

/// 主機時鐘已到期、但 Portia 還沒以新設定重建時，重建 Portia 並標記 `ended`。
fn end(ctx: &Context, s: &mut State) -> Result<()> {
    if s.ended {
        return Ok(());
    }
    apply(ctx)?;
    s.ended = true;
    save(&ctx.home, s)
}

/// 其他指令開頭：到期後確保 Portia 已恢復阻擋，失敗只警告 (下次指令再試)。
pub fn expire(ctx: &Context) {
    let Some(mut s) = load(&ctx.home) else { return };
    if s.ended || s.active(now_unix()) {
        return;
    }
    if let Err(e) = end(ctx, &mut s) {
        eprintln!(
            "[uran] warning: could not restart portia after learn mode ({e}); it may still allow unlisted packages"
        );
    }
}

/// 其他指令開頭的提示。
pub fn notice(home: &Home) {
    let Some(s) = load(home) else { return };
    let now = now_unix();
    if s.active(now) {
        eprintln!(
            "[uran] package learn mode: unlisted packages are allowed for {} more min (uran package learn stop)",
            (s.until_unix - now).div_ceil(60)
        );
    } else {
        eprintln!("[uran] package learn mode ended; run `uran package learn review`");
    }
}

/// 寫入 `build/` 並重建執行中的 Portia；沒在執行時下次啟動才套用。
fn apply(ctx: &Context) -> Result<bool> {
    assets::write_build_dir(&ctx.home.build_dir(), &ctx.cfg, portia_until(&ctx.home))?;
    match ctx.engine() {
        Ok(_) => services::recreate(ctx, Service::Portia),
        Err(_) => Ok(false),
    }
}

// ---- WebUI：與 CLI 相同的條件；`ctx` 是 daemon 以最新設定建立的 (只用已偵測的容器引擎，不重新偵測)

/// `off`、`active`、`review` 與狀態檔
pub fn web_state(home: &Home) -> (&'static str, Option<State>) {
    match load(home) {
        None => ("off", None),
        Some(s) if s.active(now_unix()) => ("active", Some(s)),
        Some(s) => ("review", Some(s)),
    }
}

/// 學習期已到期 (主機時鐘)、但還沒以新設定重建 Portia：[`web_candidates`] 會結束它 (之前先寫稽核)
pub fn web_needs_end(home: &Home) -> bool {
    load(home).is_some_and(|s| !s.ended && !s.active(now_unix()))
}

/// 開始前的檢查 (稽核之前：不會留下沒發生的開始)
pub fn web_check_start(home: &Home, minutes: u64) -> Result<()> {
    check_minutes(minutes)?;
    match web_state(home).0 {
        "off" => Ok(()),
        "active" => Err(Error::new("package learn mode is already active")),
        _ => Err(Error::new("the last learn window is not reviewed yet")),
    }
}

/// 寫入 `build/`；容器引擎已偵測時重建 Portia
fn web_apply(ctx: &Context) -> Result<()> {
    assets::write_build_dir(&ctx.home.build_dir(), &ctx.cfg, portia_until(&ctx.home))?;
    if ctx.engine.get().is_some() {
        services::recreate(ctx, Service::Portia)?;
    }
    Ok(())
}

pub fn web_begin(ctx: &Context, minutes: u64) -> Result<()> {
    let now = now_unix();
    save(
        &ctx.home,
        &State {
            started_unix: now,
            until_unix: now + minutes * 60,
            ended: false,
        },
    )?;
    web_apply(ctx)
}

/// 提早結束 (Portia 恢復阻擋)；之後進入待審查
pub fn web_stop(ctx: &Context) -> Result<()> {
    let Some(mut s) = load(&ctx.home).filter(|s| s.active(now_unix())) else {
        return Err(Error::new("package learn mode is not active"));
    };
    s.until_unix = now_unix().max(s.started_unix);
    save(&ctx.home, &s)?;
    web_apply(ctx)?;
    s.ended = true;
    save(&ctx.home, &s)
}

/// 待審查時：學習期間下載、不在白名單的套件 (確認 Portia 已恢復阻擋後才讀報表)
pub fn web_candidates(ctx: &Context) -> Result<Vec<(Ecosystem, String)>> {
    let Some(mut s) = load(&ctx.home).filter(|s| !s.active(now_unix())) else {
        return Err(Error::new("nothing to review"));
    };
    if !s.ended {
        web_apply(ctx)?;
        s.ended = true;
        save(&ctx.home, &s)?;
    }
    if ctx.engine.get().is_none() {
        return Err(Error::new("the container engine is not available yet"));
    }
    Ok(learned(&report(ctx, &s)?, &ctx.cfg).0)
}

/// 審查結束 (加入或捨棄之後)
pub fn web_finish(home: &Home) -> Result<()> {
    clear(home)
}

pub fn run(ctx: &mut Context, cmd: LearnCmd) -> Result<()> {
    match cmd {
        LearnCmd::Start { minutes, yes } => start(ctx, minutes, yes),
        LearnCmd::Stop { yes } => {
            let Some(mut s) = load(&ctx.home) else {
                return Err(Error::new("package learn mode is not active"));
            };
            let now = now_unix();
            if s.active(now) {
                let until = s.until_unix;
                s.until_unix = now.max(s.started_unix);
                save(&ctx.home, &s)?;
                policy::audit(ctx, json!({"key": "package.learn", "op": "stop"}));
                end(ctx, &mut s).map_err(|e| {
                    Error::new(format!(
                        "portia was not restarted ({e}); it allows unlisted packages until {} (retried by the next uran command)",
                        time::friendly(until as i64 * 1000)
                    ))
                })?;
                println!("learn mode stopped; unlisted packages are blocked again");
            }
            review(ctx, yes)
        }
        LearnCmd::Review { yes } => review(ctx, yes),
    }
}

fn start(ctx: &Context, minutes: u64, yes: bool) -> Result<()> {
    check_minutes(minutes)?;
    if let Some(s) = load(&ctx.home) {
        return Err(Error::new(if s.active(now_unix()) {
            "package learn mode is already active (uran package learn stop)"
        } else {
            "the last learn window is not reviewed yet (uran package learn review)"
        }));
    }
    if !yes {
        return Err(Error::new(format!(
            "agents can download any npm/NuGet/PyPI package for {minutes} min; add --yes to confirm"
        )));
    }
    let now = now_unix();
    let s = State {
        started_unix: now,
        until_unix: now + minutes * 60,
        ended: false,
    };
    save(&ctx.home, &s)?;
    policy::audit(ctx, json!({"key": "package.learn", "op": "start", "minutes": minutes}));
    if apply(ctx)? {
        println!("learn mode on for {minutes} min; Portia blocks again by itself when it ends");
    } else {
        println!("learn mode on for {minutes} min (applies when services start: uran start)");
    }
    println!("when done: uran package learn stop");
    Ok(())
}

/// 學習期間下載、但不在白名單的套件。名稱不合法 (含 `*`) 的略過並列出。
fn learned(report: &Value, cfg: &crate::config::Config) -> (Vec<(Ecosystem, String)>, Vec<String>) {
    let mut out: Vec<(Ecosystem, String)> = Vec::new();
    let mut skipped = Vec::new();
    let items = report
        .pointer("/packages/downloaded")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    for item in items {
        let eco = item.get("ecosystem").and_then(Value::as_str).unwrap_or_default();
        let name = item.get("package").and_then(Value::as_str).unwrap_or_default();
        let Some(e) = [Ecosystem::Npm, Ecosystem::Nuget, Ecosystem::Pypi]
            .into_iter()
            .find(|e| e.name() == eco)
        else {
            continue;
        };
        // `*` 會變成萬用字元：學到的名稱一律不接受
        if !matches!(policy::parse_package(e, name), Ok(false)) {
            skipped.push(format!("{eco} {name:?}"));
            continue;
        }
        let fold = |s: &str| fold_name(e, s);
        let allowed = policy::allowlist(cfg, e).iter().any(|p| glob(&fold(p), &fold(name)));
        if !allowed && !out.iter().any(|(oe, on)| *oe == e && on == name) {
            out.push((e, name.to_string()));
        }
    }
    (out, skipped)
}

/// 與 Portia 相同的正規化：NuGet 小寫；PyPI 依 PEP 503 (小寫，連續的 `-_.` 換成 `-`)。
fn fold_name(e: Ecosystem, s: &str) -> String {
    match e {
        Ecosystem::Npm => s.to_string(),
        Ecosystem::Nuget => s.to_ascii_lowercase(),
        Ecosystem::Pypi => {
            let mut out = String::with_capacity(s.len());
            for c in s.chars() {
                if matches!(c, '-' | '_' | '.') {
                    if !out.ends_with('-') {
                        out.push('-');
                    }
                } else {
                    out.push(c.to_ascii_lowercase());
                }
            }
            out
        }
    }
}

/// 與 Portia 相同的 `*` 比對。
fn glob(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == b'*')
}

/// 開始日 (主機時區) 的報表；以日為單位，可能含同一天稍早的下載，由使用者確認。
fn report(ctx: &Context, s: &State) -> Result<Value> {
    let tz = Some(time::display_tz());
    let offset_s = tz.as_deref().and_then(time::offset_secs).unwrap_or(0);
    let since = time::date((s.started_unix as i64 + offset_s) * 1000);
    let limit = REPORT_LIMIT.to_string();
    let args: Vec<String> = ["--since", &since, "--section", "packages", "--json", "--limit", &limit]
        .iter()
        .map(|a| a.to_string())
        .collect();
    ctx.engine()?;
    let out = audit::capture_report(
        ctx,
        None,
        &audit::report_args(&args, tz)?,
        None,
        REPORT_TIMEOUT,
        REPORT_MAX_BYTES,
    )
    .ok_or_else(|| Error::new("the audit report failed, timed out or was too large"))?;
    serde_json::from_slice(&out).map_err(|e| Error::new(format!("audit report: {e}")))
}

fn confirm(question: &str) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        return Err(Error::new("not a terminal; add --yes to confirm"));
    }
    eprint!("{question} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| Error::io("stdin", e))?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes"))
}

fn review(ctx: &mut Context, yes: bool) -> Result<()> {
    let Some(mut s) = load(&ctx.home) else {
        return Err(Error::new("nothing to review (uran package learn start)"));
    };
    let now = now_unix();
    if s.active(now) {
        return Err(Error::new(format!(
            "learn mode is still on for {} min; use `uran package learn stop`",
            (s.until_unix - now).div_ceil(60)
        )));
    }
    // 確認 Portia 已恢復阻擋後才審查 (學習中的下載不會漏掉)
    end(ctx, &mut s)?;
    let report = report(ctx, &s)?;
    let (found, skipped) = learned(&report, &ctx.cfg);
    for s in &skipped {
        eprintln!("[uran] skipped (invalid name, add by hand if needed): {s}");
    }
    let truncated = report
        .pointer("/packages/downloaded")
        .and_then(Value::as_array)
        .is_some_and(|a| report_truncated(a.len()));
    if truncated {
        eprintln!("[uran] warning: the report hit {REPORT_LIMIT} entries; some packages may be missing");
    }
    if found.is_empty() {
        println!("no new packages");
        policy::audit(ctx, json!({"key": "package.learn", "op": "review", "added": 0}));
        return clear(&ctx.home);
    }
    for (e, n) in &found {
        println!("{} {n}", e.name());
    }
    if !yes && !confirm(&format!("add these {} packages to the allowlist?", found.len()))? {
        println!("discarded; nothing added");
        policy::audit(ctx, json!({"key": "package.learn", "op": "discard"}));
        return clear(&ctx.home);
    }
    // 確認期間 WebUI 可能改過 settings.toml：取得鎖後重讀，再加入 (已存在的略過)
    let _lock = policy::lock_and_reload(ctx)?;
    let mut cfg = ctx.cfg.clone();
    for (e, n) in &found {
        let list = policy::allowlist_mut(&mut cfg, *e);
        if !list.contains(n) {
            list.push(n.clone());
        }
    }
    let added: Vec<String> = found.iter().map(|(e, n)| format!("{} {n}", e.name())).collect();
    // 白名單存檔成功後才清除狀態 (失敗時可重新 review)
    policy::save_and_apply(
        ctx,
        cfg,
        Service::Portia,
        json!({"key": "package.learn", "op": "review", "added": added}),
    )?;
    clear(&ctx.home)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn learn_bounds_are_exact() {
        // --minutes：1..=60
        for (m, ok) in [
            (0, false),
            (1, true),
            (59, true),
            (60, true),
            (61, false),
            (u64::MAX, false),
        ] {
            assert_eq!(check_minutes(m).is_ok(), ok, "{m}");
        }
        // 狀態檔的學習期：0..=3600 秒 (60 × 60)
        let st = |a, b| State {
            started_unix: a,
            until_unix: b,
            ended: false,
        };
        assert!(window_ok(&st(1000, 1000)), "zero-length window");
        assert!(window_ok(&st(1000, 4600)), "exactly 3600 s");
        assert!(!window_ok(&st(1000, 4601)), "3601 s");
        assert!(!window_ok(&st(1001, 1000)), "ends before it starts");
        assert!(!window_ok(&st(0, u64::MAX)));
        // 報表截斷判斷：10000 筆
        assert!(!report_truncated(0));
        assert!(!report_truncated(9_999));
        assert!(report_truncated(10_000));
        assert!(report_truncated(10_001));
    }

    #[test]
    fn state_is_bounded_and_fails_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let h = Home::open_at(&tmp.path().join("u")).unwrap();
        assert_eq!(load(&h), None);
        let s = State {
            started_unix: 1000,
            until_unix: 1900,
            ended: false,
        };
        save(&h, &s).unwrap();
        assert_eq!(load(&h), Some(s));
        assert_eq!(portia_until(&h), None, "expired by the host clock");
        let now = now_unix();
        let live = State {
            started_unix: now,
            until_unix: now + 600,
            ended: false,
        };
        save(&h, &live).unwrap();
        assert_eq!(portia_until(&h), Some(now + 600));
        save(&h, &State { ended: true, ..live }).unwrap();
        assert_eq!(portia_until(&h), None, "ended (stopped early)");
        let path = h.path(home::STATE).join(FILE);
        for bad in [
            "started_unix = 1000\nuntil_unix = 99999",
            "started_unix = 2000\nuntil_unix = 1000",
            "started_unix = 1\nuntil_unix = 2\nextra = 1",
            "not toml",
        ] {
            std::fs::write(&path, bad).unwrap();
            assert_eq!(load(&h), None, "{bad}");
        }
        clear(&h).unwrap();
        clear(&h).unwrap();
        #[cfg(unix)]
        {
            let real = tmp.path().join("real.toml");
            std::fs::write(&real, "started_unix = 1000\nuntil_unix = 1900").unwrap();
            std::os::unix::fs::symlink(&real, &path).unwrap();
            assert_eq!(load(&h), None, "symlink is not followed");
        }
    }

    #[test]
    fn learned_excludes_allowlisted_and_wildcards() {
        let mut cfg = Config::default();
        cfg.package.npm = vec!["react".into(), "@types/*".into()];
        cfg.package.pypi = vec!["Django".into(), "typing_extensions".into()];
        let report = json!({"packages": {"downloaded": [
            {"ecosystem": "npm", "package": "react", "version": "18.0.0", "count": 1},
            {"ecosystem": "npm", "package": "@types/node", "version": "1", "count": 1},
            {"ecosystem": "npm", "package": "loose-envify", "version": "1.4.0", "count": 1},
            {"ecosystem": "npm", "package": "loose-envify", "version": "1.3.0", "count": 1},
            {"ecosystem": "npm", "package": "evil*", "version": "1", "count": 1},
            {"ecosystem": "npm", "package": "JSONStream", "version": "1", "count": 1},
            {"ecosystem": "pypi", "package": "django", "version": "5", "count": 1},
            {"ecosystem": "pypi", "package": "requests", "version": "2", "count": 1},
            {"ecosystem": "pypi", "package": "typing-extensions", "version": "4", "count": 1},
            {"ecosystem": "nuget", "package": "newtonsoft.json", "version": "13", "count": 1},
            {"ecosystem": "cargo", "package": "serde", "version": "1", "count": 1},
            {"ecosystem": "npm", "package": 5},
        ]}});
        let (found, skipped) = learned(&report, &cfg);
        assert_eq!(
            found,
            vec![
                (Ecosystem::Npm, "loose-envify".to_string()),
                (Ecosystem::Pypi, "requests".to_string()),
                (Ecosystem::Nuget, "newtonsoft.json".to_string()),
            ]
        );
        assert_eq!(skipped, ["npm \"evil*\"", "npm \"JSONStream\"", "npm \"\""]);
        assert_eq!(learned(&json!({}), &cfg), (vec![], vec![]));
    }

    #[test]
    fn names_fold_like_portia() {
        assert_eq!(fold_name(Ecosystem::Pypi, "Typing_Extensions"), "typing-extensions");
        assert_eq!(fold_name(Ecosystem::Pypi, "zope.._interface"), "zope-interface");
        assert_eq!(fold_name(Ecosystem::Nuget, "Newtonsoft.Json"), "newtonsoft.json");
        assert_eq!(fold_name(Ecosystem::Npm, "JSONStream"), "JSONStream");
    }

    #[test]
    fn glob_matches_portia() {
        assert!(glob("react", "react"));
        assert!(!glob("react", "react-dom"));
        assert!(glob("@company/*", "@company/ui"));
        assert!(!glob("@company/*", "@other/ui"));
        assert!(glob("a*b*c", "axxbyyc"));
        assert!(!glob("a*b*c", "axxbyy"));
    }
}

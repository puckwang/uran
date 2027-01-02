//! `uran package learn`：學習模式。期間 Portia 對不在白名單的套件只記錄、不阻擋，
//! 到期由 Portia 自行恢復阻擋 (`[learn] until_unix`)；`stop` 可提早結束。
//! 結束後 `review` 從稽核報表取出「下載了但不在白名單」的套件，確認後加入白名單。
//!
//! 狀態在 `~/.uran/state/learn.toml` (只有主機可寫)；存在即代表學習中或待審查。
//! 讀不到或格式錯誤時視為沒有學習模式 (fail closed：Portia 照常阻擋)。

use std::io::{BufRead, IsTerminal, Write};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::daemon::{Env, LEARN_ACTION, payload_hash, session_task};
use super::{Context, audit, envs, policy, services};
use crate::cli::{Ecosystem, LearnCmd, Service};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::lock::{self, Lock};
use crate::tasks::{Approval, Store};
use crate::{approval_text, assets, time};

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

fn truncated(report: &Value) -> bool {
    report
        .pointer("/packages/downloaded")
        .and_then(Value::as_array)
        .is_some_and(|a| report_truncated(a.len()))
}

pub(crate) fn save(home: &Home, s: &State) -> Result<()> {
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

/// 到期的學習期：恢復 Portia 的阻擋 (呼叫端持有全域鎖；鎖內重讀狀態，WebUI 可能已結束或審查完)
fn end_expired(ctx: &Context) -> Result<()> {
    match load(&ctx.home) {
        Some(mut s) if !s.active(now_unix()) => end(ctx, &mut s),
        _ => Ok(()),
    }
}

/// 其他指令開頭：到期後確保 Portia 已恢復阻擋，失敗只警告 (下次指令再試)。
/// 不等全域鎖：`uran start` 等持有它時啟動的 daemon 也會執行到這裡
pub fn expire(ctx: &mut Context) {
    if !web_needs_end(&ctx.home) {
        return;
    }
    let ended = Lock::acquire_at(&ctx.path(lock::START_FILE), BUSY).and_then(|_lock| {
        ctx.reload()?;
        end_expired(ctx)
    });
    if let Err(e) = ended {
        eprintln!("[uran] {}", expire_note(&e));
    }
}

const BUSY: &str = "another uran is starting services";

/// [`expire`] 沒有完成的說明：別的 uran 持有鎖是預期的情況 (下次指令再試)，其他的是失敗
fn expire_note(e: &Error) -> String {
    if e.0.starts_with(BUSY) {
        format!(
            "package learn mode ended; portia still allows unlisted packages until the next uran command restores the block ({e})"
        )
    } else {
        format!("warning: could not restart portia after learn mode ({e}); it may still allow unlisted packages")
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

// ---- Agent 申請 (MCP tool `request_learn_mode`)，一律由使用者核准：`learn` 不在 `permits::ACTIONS` 與 `APPROVABLE`

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearnArgs {
    minutes: u64,
    reason: String,
}

/// 原因的字元數上限 (同 `request_package`)
const MAX_REASON: usize = 1000;
const REVIEW_FIRST: &str =
    "the packages of the last learn window wait for the user's review (WebUI settings or `uran package learn review`)";

/// 建立核准 [`LEARN_ACTION`]；核准後由 [`apply_approved`] 開始。已在學習中時直接回覆
pub fn propose(
    store: &Store,
    env: &Env,
    agent: &str,
    session: &str,
    source: Option<&str>,
    a: LearnArgs,
) -> Result<Value> {
    let cfg = env.strict_config()?;
    let from = super::uran_skill::caller(store, env, &cfg, agent, session, source)?;
    if from.untrusted {
        return Err(Error::new(
            "this session handled an untrusted task, so it cannot ask for learn mode; ask for the packages one by one with request_package",
        ));
    }
    if !(1..=MAX_MINUTES).contains(&a.minutes) {
        return Err(Error::new(format!("minutes must be 1 to {MAX_MINUTES}")));
    }
    let reason = crate::tasks::clean_line(&a.reason, MAX_REASON, "reason")?;
    let environment = crate::agents::environment(&cfg.environments, &from.environment)
        .cloned()
        .unwrap_or_default();
    if environment.package_requests != "approve" {
        return Err(Error::new(format!(
            "package requests are turned off for the {} environment; ask the user",
            from.environment
        )));
    }
    let home = env
        .home
        .as_ref()
        .ok_or_else(|| Error::new("learn mode is not available"))?;
    match web_state(home) {
        ("active", Some(s)) => {
            let left = s.until_unix.saturating_sub(now_unix()).div_ceil(60);
            return Ok(json!({"status": "active", "minutes_left": left,
                "message": "learn mode is already on: install the packages now"}));
        }
        ("review", _) => return Err(Error::new(format!("{REVIEW_FIRST}; ask the user to finish it first"))),
        _ => {}
    }
    let hash = payload_hash(&json!({"op": "request_learn_mode", "agent": agent, "minutes": a.minutes}));
    env.check_per_action(store, agent, LEARN_ACTION, &hash, "learn mode requests")?;
    let task = session_task(store, agent, session)?.unwrap_or(0);
    let summary = approval_text::learn(agent, a.minutes, &reason);
    let ap = env.request_approval(
        store,
        task,
        agent,
        LEARN_ACTION,
        &hash,
        &summary,
        &a.minutes.to_string(),
    )?;
    Ok(json!({
        "pending_approval": ap,
        "message": format!("asked the user to approve (uran approval approve {ap}); the {} minutes start at approval, so install everything right then. Afterwards the user picks which packages stay allowed", a.minutes),
    }))
}

/// 套用使用者核准的學習模式 (由 [`super::envs::after_approval`] 呼叫)；時間從套用時起算
pub fn apply_approved(ctx: &Context, store: &Store, ap: &Approval) -> Result<Option<String>> {
    let minutes = match ap.detail.parse::<u64>() {
        Ok(m) if (1..=MAX_MINUTES).contains(&m) && m.to_string() == ap.detail => m,
        _ => return envs::refuse_approved(store, ap, "invalid learn mode approval"),
    };
    let _lock = Lock::wait_at(&ctx.path(lock::START_FILE), BUSY, 30)?;
    if !envs::still_approved(store, ap.id)? {
        return Ok(None);
    }
    match web_state(&ctx.home).0 {
        "off" => {}
        "active" => return envs::refuse_approved(store, ap, "learn mode is already on"),
        // 申請後才結束的學習：放回等待中，使用者審查完再核准
        _ => {
            if store.reopen_approval(ap.id)? {
                let _ = store.event(
                    ap.task_id,
                    "uran",
                    &format!("approval_reopened {}: {REVIEW_FIRST}", ap.id),
                );
            }
            return Err(envs::still_pending(ap.id, &Error::new(REVIEW_FIRST)));
        }
    }
    let cfg = Config::load(&ctx.home)?;
    if cfg.pending_migration.is_some() {
        return Err(Error::new(
            "settings.toml needs a confirmed migration first; run `uran config migrate`",
        ));
    }
    envs::audit_required(
        ctx,
        json!({"key": "package.learn", "op": "start", "minutes": minutes, "agent": ap.agent, "approval": ap.id, "loosening": true}),
    )?;
    // 先取用：之後的步驟失敗也不會再開始一次
    if !store.take_approval(ap.id)? {
        return Ok(None);
    }
    let fresh = super::web::fresh(ctx, cfg);
    // `web_apply` 只用已偵測的容器引擎
    let _ = fresh.engine();
    let mut msg = format!("package learn mode is on for {minutes} min");
    if let Err(e) = web_begin(&fresh, minutes) {
        // 狀態檔沒寫進去：沒有開始，改為 denied，agent 可重新申請
        if web_state(&ctx.home).0 != "active" {
            store.refuse_taken(ap.id)?;
            return Err(Error::new(format!(
                "learn mode did not start: {}; approval {} is now denied",
                e.0, ap.id
            )));
        }
        msg.push_str(&format!(
            " (portia not reloaded: {}; run `uran start`)",
            crate::sanitize::terminal_safe(&e.0)
        ));
    }
    Ok(Some(msg))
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

/// 學到的套件與它在 Portia 稽核的彙整 (WebUI 的審查表格)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub ecosystem: Ecosystem,
    pub name: String,
    pub versions: Vec<String>,
    pub count: u64,
    pub first_ms: Option<i64>,
    pub last_ms: Option<i64>,
    pub clients: Vec<String>,
    pub similar_to: Option<String>,
}

/// 疑似 typosquat 的比對對象 (只用本機的名單，不連外)：各生態系常見的套件
const POPULAR_NPM: &[&str] = &[
    "react",
    "react-dom",
    "lodash",
    "express",
    "axios",
    "chalk",
    "commander",
    "debug",
    "moment",
    "vue",
    "typescript",
    "webpack",
    "vite",
    "eslint",
    "prettier",
    "jest",
    "mocha",
    "request",
    "async",
    "uuid",
    "dotenv",
    "yargs",
    "glob",
    "semver",
    "minimist",
    "body-parser",
    "cors",
    "jsonwebtoken",
    "bcrypt",
    "mongoose",
    "redis",
    "socket.io",
    "next",
    "nodemon",
    "rxjs",
    "tslib",
    "classnames",
    "underscore",
    "jquery",
    "bootstrap",
    "colors",
    "cross-env",
    "electron",
    "puppeteer",
    "playwright",
    "zod",
];
const POPULAR_PYPI: &[&str] = &[
    "requests",
    "numpy",
    "pandas",
    "django",
    "flask",
    "urllib3",
    "setuptools",
    "boto3",
    "botocore",
    "six",
    "pyyaml",
    "python-dateutil",
    "certifi",
    "idna",
    "charset-normalizer",
    "cryptography",
    "pytest",
    "jinja2",
    "click",
    "sqlalchemy",
    "pillow",
    "scipy",
    "matplotlib",
    "fastapi",
    "pydantic",
    "httpx",
    "aiohttp",
    "beautifulsoup4",
    "lxml",
    "selenium",
    "tensorflow",
    "torch",
    "scikit-learn",
    "openai",
    "anthropic",
    "colorama",
    "tqdm",
    "psycopg2",
    "redis",
    "celery",
    "uvicorn",
    "gunicorn",
];
const POPULAR_NUGET: &[&str] = &[
    "newtonsoft.json",
    "serilog",
    "automapper",
    "dapper",
    "polly",
    "xunit",
    "nunit",
    "moq",
    "fluentvalidation",
    "mediatr",
    "swashbuckle.aspnetcore",
    "microsoft.entityframeworkcore",
    "microsoft.extensions.logging",
    "microsoft.extensions.dependencyinjection",
    "system.text.json",
    "fluentassertions",
    "nlog",
    "restsharp",
    "stackexchange.redis",
    "npgsql",
    "bogus",
    "humanizer",
];

/// Damerau-Levenshtein 距離 (相鄰對調算一次)；超過 `max` 時回 `max + 1`
fn edit_distance(a: &str, b: &str, max: usize) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > max {
        return max + 1;
    }
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()].min(max + 1)
}

/// 名稱與常見套件或白名單內的套件只差一點：分隔字元與大小寫不同，或 (4 個字元以上) 編輯距離 1。相同的不算
fn similar_to(e: Ecosystem, name: &str, cfg: &crate::config::Config) -> Option<String> {
    let squash = |s: &str| {
        s.to_ascii_lowercase()
            .chars()
            .filter(|c| !matches!(c, '-' | '_' | '.'))
            .collect::<String>()
    };
    let popular: &[&str] = match e {
        Ecosystem::Npm => POPULAR_NPM,
        Ecosystem::Pypi => POPULAR_PYPI,
        Ecosystem::Nuget => POPULAR_NUGET,
    };
    let allow = policy::allowlist(cfg, e);
    let known = popular
        .iter()
        .map(|s| s.to_string())
        .chain(allow.iter().filter(|p| !p.contains('*')).cloned());
    let me = fold_name(e, name);
    for k in known {
        let kf = fold_name(e, &k);
        if kf == me {
            continue;
        }
        let close = squash(&kf) == squash(&me) || (me.chars().count() >= 4 && edit_distance(&kf, &me, 1) <= 1);
        if close {
            return Some(k);
        }
    }
    None
}

/// 學到的套件 (`found`) 在報表中的彙整：版本、次數、第一次與最後一次的時間、來源；疑似 typosquat
fn details(report: &Value, found: &[(Ecosystem, String)], cfg: &crate::config::Config) -> Vec<Candidate> {
    let items = report
        .pointer("/packages/downloaded")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    found
        .iter()
        .map(|(e, name)| {
            let mut c = Candidate {
                ecosystem: *e,
                name: name.clone(),
                versions: Vec::new(),
                count: 0,
                first_ms: None,
                last_ms: None,
                clients: Vec::new(),
                similar_to: similar_to(*e, name, cfg),
            };
            for it in items.iter().filter(|it| {
                it.get("ecosystem").and_then(Value::as_str) == Some(e.name())
                    && it.get("package").and_then(Value::as_str) == Some(name.as_str())
            }) {
                c.count += it.get("count").and_then(Value::as_u64).unwrap_or(0);
                if let Some(v) = it.get("version").and_then(Value::as_str)
                    && c.versions.len() < 20
                    && !c.versions.iter().any(|x| x == v)
                {
                    c.versions.push(v.to_string());
                }
                let ms = |k: &str| it.get(k).and_then(Value::as_i64);
                if let Some(f) = ms("first_ms") {
                    c.first_ms = Some(c.first_ms.map_or(f, |x| x.min(f)));
                }
                if let Some(l) = ms("last_ms") {
                    c.last_ms = Some(c.last_ms.map_or(l, |x| x.max(l)));
                }
                for cl in it.get("clients").and_then(Value::as_array).into_iter().flatten() {
                    if let Some(cl) = cl.as_str()
                        && crate::agents::valid_name(cl)
                        && !c.clients.iter().any(|x| x == cl)
                    {
                        c.clients.push(cl.to_string());
                    }
                }
            }
            c.clients.sort();
            c
        })
        .collect()
}

/// 審查的內容 (WebUI)
pub struct Review {
    pub items: Vec<Candidate>,
    /// 報表達到上限，可能有遺漏
    pub truncated: bool,
    /// 名稱不合法而略過的
    pub skipped: Vec<String>,
}

/// 待審查時：學習期間下載、不在白名單的套件與它們的彙整 (確認 Portia 已恢復阻擋後才讀報表)
pub fn web_candidate_details(ctx: &Context) -> Result<Review> {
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
    let report = report(ctx, &s)?;
    let (found, skipped) = learned(&report, &ctx.cfg);
    Ok(Review {
        items: details(&report, &found, &ctx.cfg),
        truncated: truncated(&report),
        skipped,
    })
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
            let lock = policy::lock_and_reload(ctx)?;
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
            drop(lock);
            review(ctx, yes)
        }
        LearnCmd::Review { yes } => review(ctx, yes),
    }
}

fn start(ctx: &mut Context, minutes: u64, yes: bool) -> Result<()> {
    check_minutes(minutes)?;
    // 狀態的檢查、寫入與 build/ 都在全域鎖內 (WebUI 可能同時存白名單或開始學習)
    let _lock = policy::lock_and_reload(ctx)?;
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
    policy::audit(
        ctx,
        json!({"key": "package.learn", "op": "start", "minutes": minutes, "loosening": true}),
    );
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
        let matches = |list: &[String]| list.iter().any(|p| glob(&fold(p), &fold(name)));
        // 下載它的每個 Environment 自己都已允許 (`append`、`ignore` 的清單)：不是這次學到的
        let clients: Vec<&str> = item
            .get("clients")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let own = !clients.is_empty()
            && clients.iter().all(|c| {
                crate::agents::environment(&cfg.environments, c)
                    .is_some_and(|env| matches(&assets::environment_packages(cfg, env, wire(e))))
            });
        let allowed = own || matches(policy::allowlist(cfg, e));
        // 去重也以正規化後的名稱比對 (PyPI 的 `Requests` 與 `requests`、NuGet 的大小寫是同一個套件)
        if !allowed && !out.iter().any(|(oe, on)| *oe == e && fold(on) == fold(name)) {
            out.push((e, name.to_string()));
        }
    }
    (out, skipped)
}

fn wire(e: Ecosystem) -> uran_web_proto::Ecosystem {
    match e {
        Ecosystem::Npm => uran_web_proto::Ecosystem::Npm,
        Ecosystem::Nuget => uran_web_proto::Ecosystem::Nuget,
        Ecosystem::Pypi => uran_web_proto::Ecosystem::Pypi,
    }
}

/// 下載了學到的套件、但只用自己的清單 (`packages_mode = ignore`) 的 Environment：加入全域對它們無效
fn ignoring(details: &[Candidate], cfg: &crate::config::Config) -> Vec<String> {
    crate::agents::environment_names(&cfg.environments)
        .into_iter()
        .filter(|n| details.iter().any(|d| d.clients.contains(n)))
        .filter(|n| {
            crate::agents::environment(&cfg.environments, n)
                .is_some_and(|e| e.packages_mode == crate::agents::Inherit::Ignore)
        })
        .collect()
}

/// 與 Portia 相同的正規化：NuGet 小寫；PyPI 依 PEP 503 (小寫，連續的 `-_.` 換成一個 `-`；
/// 同 Portia，開頭與結尾的分隔字元去掉)。
pub(super) fn fold_name(e: Ecosystem, s: &str) -> String {
    match e {
        Ecosystem::Npm => s.to_string(),
        Ecosystem::Nuget => s.to_ascii_lowercase(),
        Ecosystem::Pypi => {
            let mut out = String::with_capacity(s.len());
            let mut sep = false;
            for c in s.chars() {
                if matches!(c, '-' | '_' | '.') {
                    sep = true;
                    continue;
                }
                if sep && !out.is_empty() {
                    out.push('-');
                }
                sep = false;
                out.push(c.to_ascii_lowercase());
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

/// 狀態檔還是審查開始時的那一次學習 (同樣的起訖時間；`ended` 可能剛被標記)
fn same_window(home: &Home, s: &State) -> Result<()> {
    match load(home) {
        Some(now) if (now.started_unix, now.until_unix) == (s.started_unix, s.until_unix) => Ok(()),
        _ => Err(Error::new(
            "this learn window was already reviewed or replaced elsewhere (WebUI); nothing was changed",
        )),
    }
}

fn review(ctx: &mut Context, yes: bool) -> Result<()> {
    let Some(s) = load(&ctx.home) else {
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
    if !s.ended {
        let _lock = policy::lock_and_reload(ctx)?;
        end_expired(ctx)?;
    }
    // 下載報表與等待確認時沒有持有鎖：結束審查前取鎖，確認還是同一次學習 (WebUI 可能已審查並重新開始)
    let finish = |ctx: &mut Context| -> Result<crate::lock::Lock> {
        let lock = policy::lock_and_reload(ctx)?;
        same_window(&ctx.home, &s).map(|()| lock)
    };
    let report = report(ctx, &s)?;
    let (mut found, skipped) = learned(&report, &ctx.cfg);
    for s in &skipped {
        eprintln!("[uran] skipped (invalid name, add by hand if needed): {s}");
    }
    if truncated(&report) {
        eprintln!("[uran] warning: the report hit {REPORT_LIMIT} entries; some packages may be missing");
    }
    if found.is_empty() {
        let _lock = finish(ctx)?;
        println!("no new packages");
        policy::audit(ctx, json!({"key": "package.learn", "op": "review", "added": 0}));
        return clear(&ctx.home);
    }
    for (e, n) in &found {
        println!("{} {n}", e.name());
    }
    for env in ignoring(&details(&report, &found, &ctx.cfg), &ctx.cfg) {
        println!(
            "note: {env} uses only its own list (packages_mode = ignore), so these stay blocked there; add them with `uran env set {env} npm|nuget|pypi ...`"
        );
    }
    if !yes && !confirm(&format!("add these {} packages to the global allowlist?", found.len()))? {
        let _lock = finish(ctx)?;
        println!("discarded; nothing added");
        policy::audit(ctx, json!({"key": "package.learn", "op": "discard"}));
        return clear(&ctx.home);
    }
    // 確認期間 WebUI 可能改過 settings.toml：取得鎖後重讀，再加入 (已存在的略過)
    let _lock = finish(ctx)?;
    let mut cfg = ctx.cfg.clone();
    found.retain(|(e, n)| {
        let added = policy::allow_package(&mut cfg, *e, n);
        if let Err(why) = &added {
            println!("skipped: {why}");
        }
        added.is_ok()
    });
    let added: Vec<String> = found.iter().map(|(e, n)| format!("{} {n}", e.name())).collect();
    // 白名單存檔成功後才清除狀態 (失敗時可重新 review)
    policy::save_and_apply(
        ctx,
        cfg,
        Service::Portia,
        json!({"key": "package.learn", "op": "review", "added": added, "loosening": true}),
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

    /// 疑似 typosquat：常見套件或白名單的名稱只差一個字元、相鄰對調、分隔字元或大小寫；相同的、差很多的、太短的不算
    #[test]
    fn similar_names_are_flagged() {
        let mut cfg = Config::default();
        cfg.package.npm = vec!["company-ui".into(), "@types/*".into()];
        let sim = |e, n: &str| similar_to(e, n, &cfg);
        assert_eq!(
            sim(Ecosystem::Npm, "lodahs").as_deref(),
            Some("lodash"),
            "transposition"
        );
        assert_eq!(sim(Ecosystem::Npm, "expres").as_deref(), Some("express"), "deletion");
        assert_eq!(sim(Ecosystem::Npm, "reactt").as_deref(), Some("react"));
        assert_eq!(
            sim(Ecosystem::Npm, "company_ui").as_deref(),
            Some("company-ui"),
            "allowlist, separator"
        );
        assert_eq!(sim(Ecosystem::Pypi, "reqeusts").as_deref(), Some("requests"));
        assert_eq!(
            sim(Ecosystem::Pypi, "python_dateutil"),
            None,
            "same name after PEP 503 folding"
        );
        assert_eq!(sim(Ecosystem::Pypi, "py-yaml").as_deref(), Some("pyyaml"));
        assert_eq!(
            sim(Ecosystem::Nuget, "Newtonsoft.Jsom").as_deref(),
            Some("newtonsoft.json")
        );
        assert_eq!(sim(Ecosystem::Npm, "lodash"), None, "the real one");
        assert_eq!(sim(Ecosystem::Npm, "Lodash").as_deref(), Some("lodash"), "case");
        assert_eq!(sim(Ecosystem::Npm, "left-pad"), None);
        assert_eq!(sim(Ecosystem::Npm, "vu"), None, "too short for distance 1");
        assert_eq!(edit_distance("abcd", "abdc", 1), 1);
        assert_eq!(edit_distance("abc", "xyz", 1), 2);
        assert_eq!(edit_distance("a", "abcdef", 1), 2);
    }

    /// 審查表格的彙整：同名的各版本合併 (次數相加、時間取最早與最晚、來源不重複且依名稱)；不合法的來源名稱略過
    #[test]
    fn candidate_details_are_aggregated() {
        let cfg = Config::default();
        let report = json!({"packages": {"downloaded": [
            {"ecosystem": "npm", "package": "left-pad", "version": "1.3.0", "count": 2,
             "first_ms": 2000, "last_ms": 5000, "clients": ["web", "default"]},
            {"ecosystem": "npm", "package": "left-pad", "version": "1.2.0", "count": 1,
             "first_ms": 1000, "last_ms": 1000, "clients": ["web", "Bad Name"]},
            {"ecosystem": "pypi", "package": "left-pad", "version": "9", "count": 7},
        ]}});
        let d = details(&report, &[(Ecosystem::Npm, "left-pad".into())], &cfg);
        assert_eq!(
            d,
            [Candidate {
                ecosystem: Ecosystem::Npm,
                name: "left-pad".into(),
                versions: vec!["1.3.0".into(), "1.2.0".into()],
                count: 3,
                first_ms: Some(1000),
                last_ms: Some(5000),
                clients: vec!["default".into(), "web".into()],
                similar_to: None,
            }]
        );
    }

    /// 審查等待確認期間，WebUI 結束了這次學習或重新開始：不能動新的狀態
    #[test]
    fn a_review_only_ends_its_own_window() {
        let tmp = tempfile::tempdir().unwrap();
        let h = Home::open_at(&tmp.path().join("u")).unwrap();
        let mine = State {
            started_unix: 1000,
            until_unix: 1600,
            ended: false,
        };
        assert!(same_window(&h, &mine).is_err(), "already reviewed elsewhere");
        save(&h, &State { ended: true, ..mine }).unwrap();
        assert!(same_window(&h, &mine).is_ok(), "only marked as ended");
        for (a, b) in [(2000, 2600), (1000, 1601), (999, 1600)] {
            let other = State {
                started_unix: a,
                until_unix: b,
                ended: false,
            };
            save(&h, &other).unwrap();
            assert!(same_window(&h, &mine).is_err(), "{a} {b}");
            assert_eq!(load(&h), Some(other));
        }
    }

    #[test]
    fn reports_at_the_limit_are_marked_truncated() {
        let of = |n: usize| json!({"packages": {"downloaded": vec![json!({}); n]}});
        assert!(!truncated(&of(REPORT_LIMIT - 1)) && !truncated(&json!({})));
        assert!(truncated(&of(REPORT_LIMIT)));
    }

    #[test]
    fn learned_excludes_allowlisted_and_wildcards() {
        let mut cfg = Config::default();
        // npm 大小寫完全相同才算已允許：JSONStream 與 jsonstream 各自列出
        cfg.package.npm = vec!["react".into(), "@types/*".into(), "Buffers".into(), "JSONSTREAM".into()];
        cfg.package.pypi = vec!["Django".into(), "typing_extensions".into()];
        let report = json!({"packages": {"downloaded": [
            {"ecosystem": "npm", "package": "react", "version": "18.0.0", "count": 1},
            {"ecosystem": "npm", "package": "@types/node", "version": "1", "count": 1},
            {"ecosystem": "npm", "package": "loose-envify", "version": "1.4.0", "count": 1},
            {"ecosystem": "npm", "package": "loose-envify", "version": "1.3.0", "count": 1},
            {"ecosystem": "npm", "package": "evil*", "version": "1", "count": 1},
            {"ecosystem": "npm", "package": "JSONStream", "version": "1", "count": 1},
            {"ecosystem": "npm", "package": "jsonstream", "version": "1", "count": 1},
            {"ecosystem": "npm", "package": "JSONStre%61m", "version": "1", "count": 1},
            {"ecosystem": "npm", "package": "Buffers", "version": "1", "count": 1},
            {"ecosystem": "pypi", "package": "django", "version": "5", "count": 1},
            {"ecosystem": "pypi", "package": "requests", "version": "2", "count": 1},
            {"ecosystem": "pypi", "package": "typing-extensions", "version": "4", "count": 1},
            {"ecosystem": "nuget", "package": "newtonsoft.json", "version": "13", "count": 1},
            {"ecosystem": "pypi", "package": "Requests", "version": "2", "count": 1},
            {"ecosystem": "nuget", "package": "Newtonsoft.Json", "version": "13", "count": 1},
            {"ecosystem": "cargo", "package": "serde", "version": "1", "count": 1},
            {"ecosystem": "npm", "package": 5},
        ]}});
        let (found, skipped) = learned(&report, &cfg);
        assert_eq!(
            found,
            vec![
                (Ecosystem::Npm, "loose-envify".to_string()),
                (Ecosystem::Npm, "JSONStream".to_string()),
                (Ecosystem::Npm, "jsonstream".to_string()),
                (Ecosystem::Pypi, "requests".to_string()),
                (Ecosystem::Nuget, "newtonsoft.json".to_string()),
            ]
        );
        assert_eq!(skipped, ["npm \"evil*\"", "npm \"JSONStre%61m\"", "npm \"\""]);
        assert_eq!(learned(&json!({}), &cfg), (vec![], vec![]));
    }

    /// Environment 自己已允許的套件不是學到的 (加入全域會放寬所有 Environment)；另有不允許的來源、
    /// 來源不明時照樣列出
    #[test]
    fn learned_excludes_packages_its_environments_already_allow() {
        let mut cfg = Config::default();
        cfg.environments.insert(
            "web".into(),
            crate::agents::EnvironmentConfig {
                packages_mode: crate::agents::Inherit::Append,
                npm: vec!["left-pad".into(), "both".into(), "gone".into()],
                pypi: vec!["My_Tool".into()],
                ..Default::default()
            },
        );
        cfg.environments.insert(
            "own".into(),
            crate::agents::EnvironmentConfig {
                packages_mode: crate::agents::Inherit::Ignore,
                ..Default::default()
            },
        );
        let item = |eco: &str, name: &str, clients: Value| json!({"ecosystem": eco, "package": name, "version": "1", "count": 1, "clients": clients});
        let report = json!({"packages": {"downloaded": [
            item("npm", "left-pad", json!(["web"])),
            item("pypi", "my-tool", json!(["web"])),
            item("npm", "both", json!(["web", "default"])),
            item("npm", "gone", json!(["removed"])),
            item("npm", "unknown", json!([])),
            item("npm", "fresh", json!(["own"])),
        ]}});
        let (found, _) = learned(&report, &cfg);
        let names: Vec<&str> = found.iter().map(|(_, n)| n.as_str()).collect();
        assert_eq!(names, ["both", "gone", "unknown", "fresh"]);
        assert_eq!(ignoring(&details(&report, &found, &cfg), &cfg), ["own"]);
        assert!(ignoring(&details(&report, &found[..1], &cfg), &cfg).is_empty());
    }

    #[test]
    fn names_fold_like_portia() {
        assert_eq!(fold_name(Ecosystem::Pypi, "Typing_Extensions"), "typing-extensions");
        assert_eq!(fold_name(Ecosystem::Pypi, "zope.._interface"), "zope-interface");
        assert_eq!(fold_name(Ecosystem::Nuget, "Newtonsoft.Json"), "newtonsoft.json");
        assert_eq!(fold_name(Ecosystem::Npm, "JSONStream"), "JSONStream");
        // 開頭與結尾的分隔字元 (同 Portia 的 normalize)
        assert_eq!(fold_name(Ecosystem::Pypi, "Foo__Bar-.baz"), "foo-bar-baz");
        assert_eq!(fold_name(Ecosystem::Pypi, "_foo_"), "foo");
        assert_eq!(fold_name(Ecosystem::Pypi, ".-x"), "x");
        assert_eq!(fold_name(Ecosystem::Pypi, "django-*"), "django-*");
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

    // ---- Agent 申請 (`request_learn_mode`)

    const SESSION: &str = "0123456789abcdef";

    struct World {
        _tmp: tempfile::TempDir,
        home: Home,
        store: Store,
    }

    impl World {
        fn new(edit: impl FnOnce(&mut Config)) -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let home = Home::open_at(&tmp.path().join("u")).unwrap();
            let mut cfg = Config::default();
            cfg.agents.insert("dev".into(), Default::default());
            edit(&mut cfg);
            cfg.save(&home).unwrap();
            let store = Store::open(&home).unwrap();
            Self { _tmp: tmp, home, store }
        }

        fn ask_from(&self, source: Option<&str>, args: Value) -> Result<Value> {
            let env = Env {
                home: Some(self.home.clone()),
                sessions_override: Some(vec![crate::commands::agent::LiveSession {
                    pid: 1,
                    id: SESSION.into(),
                    agent: "dev".into(),
                    environment: crate::agents::DEFAULT_ENV.into(),
                    kind: "agent",
                    task: None,
                }]),
                ..Default::default()
            };
            let a = serde_json::from_value(args).map_err(|e| Error::new(e.to_string()))?;
            propose(&self.store, &env, "dev", SESSION, source, a)
        }

        fn ask(&self, minutes: u64) -> Result<Value> {
            let ip = crate::agents::ip_of(&Config::default().environments, crate::agents::DEFAULT_ENV);
            self.ask_from(ip.as_deref(), json!({"minutes": minutes, "reason": "big tree"}))
        }

        fn pending(&self, minutes: u64) -> Approval {
            let r = self.ask(minutes).unwrap();
            let id = r["pending_approval"].as_i64().unwrap_or_else(|| panic!("{r}"));
            self.store.approval(id).unwrap().unwrap()
        }

        fn approve(&self, id: i64) -> Result<Option<String>> {
            self.store.decide(id, true)?;
            let ctx = Context::for_test(self.home.clone(), Config::load(&self.home)?);
            envs::apply_approval(&ctx, &self.store, id)
        }

        fn status(&self, id: i64) -> String {
            self.store.approval(id).unwrap().unwrap().status
        }

        fn window(&self, started_unix: u64, until_unix: u64) {
            save(
                &self.home,
                &State {
                    started_unix,
                    until_unix,
                    ended: true,
                },
            )
            .unwrap();
        }
    }

    /// 核准前不開始；核准後由套用時起算、寫稽核、只開始一次；學習中再申請直接回覆
    #[test]
    fn an_approved_request_starts_the_window_once() {
        let w = World::new(|_| {});
        let ap = w.pending(15);
        assert_eq!((ap.action.as_str(), ap.detail.as_str()), (LEARN_ACTION, "15"));
        assert!(ap.summary.contains("for 15 minutes; LOOSENS: every agent") && ap.summary.ends_with("big tree"));
        assert_eq!(web_state(&w.home).0, "off");
        // 同樣的請求沿用同一筆
        assert_eq!(w.pending(15).id, ap.id);
        let before = now_unix();
        let done = w.approve(ap.id).unwrap().unwrap();
        assert!(done.starts_with("package learn mode is on for 15 min"), "{done}");
        let (state, s) = web_state(&w.home);
        let s = s.unwrap();
        assert_eq!((state, s.until_unix - s.started_unix), ("active", 900));
        assert!((before..=now_unix()).contains(&s.started_unix));
        assert_eq!(portia_until(&w.home), Some(s.until_unix));
        assert_eq!(w.status(ap.id), "used");
        let ctx = Context::for_test(w.home.clone(), Config::load(&w.home).unwrap());
        assert_eq!(envs::after_approval(&ctx, &w.store, ap.id).unwrap(), None);
        let log: String = std::fs::read_dir(w.home.root.join(crate::audit::HOST_DIR))
            .unwrap()
            .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap_or_default())
            .collect();
        assert_eq!(log.matches("package.learn").count(), 1, "{log}");
        assert!(
            log.contains("\"loosening\":true") && log.contains("\"agent\":\"dev\""),
            "{log}"
        );
        let r = w.ask(5).unwrap();
        assert_eq!(
            (r["status"].as_str(), r["minutes_left"].as_u64()),
            (Some("active"), Some(15))
        );
    }

    /// 繞過：分鐘數超出範圍、多的欄位、別的來源 IP、關閉套件申請的 Environment、處理過不受信任任務的 session
    #[test]
    fn requests_are_refused_outside_the_rules() {
        let w = World::new(|_| {});
        let ip = crate::agents::ip_of(&Config::default().environments, crate::agents::DEFAULT_ENV);
        for bad in [
            json!({"minutes": 0, "reason": "x"}),
            json!({"minutes": 61, "reason": "x"}),
            json!({"minutes": u64::MAX, "reason": "x"}),
            json!({"minutes": -1, "reason": "x"}),
            json!({"minutes": "15", "reason": "x"}),
            json!({"minutes": 15, "reason": " "}),
            json!({"minutes": 15}),
            json!({"minutes": 15, "reason": "x", "approve": true}),
        ] {
            assert!(w.ask_from(ip.as_deref(), bad.clone()).is_err(), "{bad}");
        }
        for source in [None, Some("10.0.0.1")] {
            assert!(
                w.ask_from(source, json!({"minutes": 15, "reason": "x"})).is_err(),
                "{source:?}"
            );
        }
        let off = World::new(|c| {
            let e = c.environments.entry(crate::agents::DEFAULT_ENV.into()).or_default();
            e.package_requests = "deny".into();
        });
        assert!(off.ask(15).unwrap_err().0.contains("turned off"));
        let id = w.store.add("t", "", "user").unwrap();
        w.store.claim(id, "dev").unwrap();
        w.ask(15).unwrap();
        w.store
            .conn_for_tests()
            .execute("UPDATE tasks SET untrusted = 1 WHERE id = ?1", [id])
            .unwrap();
        assert!(w.ask(20).unwrap_err().0.contains("untrusted"));
    }

    /// 上一次還沒審查：不能申請；申請後才有的放回等待中。已在學習中、被竄改的內容改為 denied，不延長
    #[test]
    fn a_window_is_never_replaced_or_extended() {
        let w = World::new(|_| {});
        let ap = w.pending(30);
        w.window(now_unix() - 600, now_unix() - 60);
        assert!(w.ask(30).unwrap_err().0.contains("review"));
        let e = w.approve(ap.id).unwrap_err().0;
        assert!(e.contains("review") && e.contains("still pending"), "{e}");
        assert_eq!((w.status(ap.id).as_str(), web_state(&w.home).0), ("pending", "review"));
        // 審查完再核准：開始
        web_finish(&w.home).unwrap();
        w.approve(ap.id).unwrap().unwrap();
        let s = load(&w.home).unwrap();
        for detail in ["60", "61", "0", "+5", "05", "x", ""] {
            let id = w
                .store
                .request_approval(0, "dev", LEARN_ACTION, &format!("h{detail}"), "s", detail)
                .unwrap();
            assert!(w.approve(id).is_err(), "{detail}");
            assert_eq!(w.status(id), "denied", "{detail}");
        }
        assert_eq!(load(&w.home), Some(s));
    }

    /// 狀態檔寫不進去：沒有開始，說明失敗，不能說成已開始
    #[test]
    fn a_window_that_cannot_be_saved_is_reported() {
        let w = World::new(|_| {});
        let ap = w.pending(5);
        std::fs::create_dir(w.home.path("state").join(FILE)).unwrap();
        let e = w.approve(ap.id).unwrap_err().0;
        assert!(e.contains("did not start"), "{e}");
        assert_eq!((w.status(ap.id).as_str(), web_state(&w.home).0), ("denied", "off"));
    }

    /// 一律由使用者決定：不能設定權限模式，主對話勾了全部也不能代核准
    #[test]
    fn only_the_user_can_approve_a_request() {
        use crate::permits;
        let w = World::new(|_| {});
        for mode in ["notify", "silent", "ask"] {
            let mut cfg = Config::load(&w.home).unwrap();
            cfg.permissions.actions.insert(LEARN_ACTION.into(), mode.into());
            assert!(cfg.check().is_err(), "{mode}");
        }
        let ap = w.pending(5);
        assert_eq!((ap.status.as_str(), ap.decided_by.as_deref()), ("pending", None));
        let mut all: Vec<String> = permits::APPROVABLE.iter().map(|s| s.to_string()).collect();
        all.push(LEARN_ACTION.into());
        assert!(!permits::parent_may_approve(&all, &ap));
        assert!(!permits::ACTIONS.contains(&LEARN_ACTION) && !permits::APPROVABLE.contains(&LEARN_ACTION));
    }

    /// 別的 uran 持有鎖不是失敗；其他的錯誤才是警告
    #[test]
    fn a_busy_lock_is_not_a_failure() {
        let busy = expire_note(&Error::new(format!("{BUSY} (pid 1)")));
        assert!(
            !busy.contains("warning") && busy.contains("until the next uran command"),
            "{busy}"
        );
        let failed = expire_note(&Error::new("compose failed"));
        assert!(failed.starts_with("warning: could not restart portia"), "{failed}");
    }
}

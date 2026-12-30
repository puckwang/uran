//! 新版本的檢查與更新 (docs/cli/README.md「uran update」)：
//! - Claude Code：由 portia 容器查 npm registry (`portia latest`)，只算過了 `agent.npm_min_age_days` 冷卻期的版本
//! - uran：主機的 curl 對 GitHub 的 `releases/latest` 送一個 HEAD，從 redirect 的網址讀出版本 (不跟隨)
//!
//! 版本頁的「更新」(`system.update_claude`)：daemon 在背景執行獨立的 `uran update claude`。
//!
//! 只通知，不自動更新；查不到時保留上次的結果，不影響其他功能。

use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::json;
use uran_web_proto::Username;

use super::web::{Masker, OpResult, audit_first, internal, load_cfg};
use super::{Context, daemon, restart, services};
use crate::cli::UpdateTarget;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::{lock, process, sanitize, time};

/// 查到的版本 (`state/`)
const STATE_FILE: &str = "updates.toml";
/// `uran update claude` 裝的版本：之後重建 image 時沿用 (`state/`)
const PIN_FILE: &str = "claude-code.toml";

const HOUR_MS: i64 = 3_600_000;
const EVERY_MS: i64 = 24 * HOUR_MS;
/// 失敗 (例如沒有網路) 時多久後再試
const RETRY_MS: i64 = 6 * HOUR_MS;
/// Homebrew 的 formula 比 Release 晚更新：第一次看到新版後過這麼久才通知
const BREW_LAG_MS: i64 = 24 * HOUR_MS;

const RELEASES: &str = "https://github.com/puckwang/uran/releases";
const CURL: &str = "/usr/bin/curl";

type Version = (u32, u32, u32);

/// `x.y.z`：只有數字、恰好三段
pub(super) fn parse(v: &str) -> Option<Version> {
    let mut it = v.split('.').map(|p| {
        ((1..=9).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
            .then(|| p.parse::<u32>().ok())
            .flatten()
    });
    let out = (it.next()??, it.next()??, it.next()??);
    it.next().is_none().then_some(out)
}

/// 兩個都是合法的版本而且 `new` 比較新
fn newer(new: &str, old: &str) -> bool {
    matches!((parse(new), parse(old)), (Some(n), Some(o)) if n > o)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Seen {
    version: String,
    /// 第一次看到這個版本的時間 (通知的識別：略過之後，更新的版本會再通知)
    seen_ms: i64,
}

impl Seen {
    fn valid(self) -> Option<Self> {
        parse(&self.version).is_some().then_some(self)
    }
}

/// 同一個版本沿用第一次看到的時間
fn seen(old: Option<Seen>, version: String, now: i64) -> Seen {
    match old {
        Some(o) if o.version == version && o.seen_ms <= now => o,
        _ => Seen { version, seen_ms: now },
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct State {
    /// 最後一次嘗試與兩個都查到的時間
    attempted_ms: i64,
    checked_ms: i64,
    /// 查詢時的 `agent.npm_min_age_days`：改變後要重查
    npm_min_age_days: u32,
    claude_code: Option<Seen>,
    uran: Option<Seen>,
}

fn load(home: &Home) -> State {
    let s: State = home::read_state(home, STATE_FILE).unwrap_or_default();
    State {
        claude_code: s.claude_code.and_then(Seen::valid),
        uran: s.uran.and_then(Seen::valid),
        ..s
    }
}

/// 該不該查：上次成功後 24 小時，失敗後 6 小時；冷卻期改變或時鐘倒退時立即
fn due(s: &State, now: i64, days: u32) -> bool {
    let wait = if s.checked_ms == s.attempted_ms {
        EVERY_MS
    } else {
        RETRY_MS
    };
    s.attempted_ms > now || now - s.attempted_ms >= wait || s.npm_min_age_days != days
}

/// `npm install --before` 用的時間：`YYYY-MM-DDTHH:MM:SSZ`
fn before(now: i64, days: u32) -> String {
    format!("{}Z", &time::rfc3339(now - i64::from(days) * EVERY_MS)[..19])
}

/// portia 容器查 npm registry (主機不直接連線)
fn claude_latest(ctx: &Context, now: i64) -> Result<String> {
    let at = before(now, ctx.applied().agent.npm_min_age_days);
    let mut cmd = ctx.compose_all()?;
    cmd.args(["exec", "-T", "portia", "/portia", "latest", &at]);
    let out = process::output_timeout(&mut cmd, Duration::from_secs(60)).map_err(|_| {
        Error::new("could not read the Claude Code versions through portia (is uran running? `uran start`)")
    })?;
    let v = out.trim();
    parse(v)
        .map(|_| v.to_string())
        .ok_or_else(|| Error::new("portia returned an invalid Claude Code version"))
}

/// curl 的參數：不讀 curlrc、只用 HTTPS、不跟隨 redirect、不送出任何識別 (User-Agent 固定)
fn curl_args() -> [String; 13] {
    [
        "--disable",
        "--silent",
        "--head",
        "--proto",
        "=https",
        "--max-time",
        "20",
        "--user-agent",
        "curl",
        "--output",
        "/dev/null",
        "--write-out",
        "%{http_code} %{redirect_url}",
    ]
    .map(String::from)
}

/// `releases/latest` 的回應 (`<狀態碼> <redirect 的網址>`) → 版本：只接受這個 repo 的 `vX.Y.Z` tag
fn release_version(out: &str) -> Option<String> {
    let v = out
        .strip_prefix("302 ")?
        .strip_prefix(RELEASES)?
        .strip_prefix("/tag/v")?;
    parse(v).map(|_| v.to_string())
}

fn uran_latest() -> Result<String> {
    let mut cmd = Command::new(CURL);
    cmd.args(curl_args()).arg(format!("{RELEASES}/latest"));
    process::output_within(&mut cmd, Duration::from_secs(25))
        .as_deref()
        .and_then(release_version)
        .ok_or_else(|| Error::new("could not read the latest uran release from github.com"))
}

/// 查兩者並記錄；其中一個失敗時保留它上次的結果，回傳失敗的原因
fn check(ctx: &Context) -> Result<(State, Vec<String>)> {
    let now = time::now_ms();
    let (claude, uran) = std::thread::scope(|s| {
        let u = s.spawn(uran_latest);
        (
            claude_latest(ctx, now),
            u.join().unwrap_or_else(|_| Err(Error::new("the uran check failed"))),
        )
    });
    let days = ctx.applied().agent.npm_min_age_days;
    let (state, errors) = merge(load(&ctx.home), claude, uran, now, days);
    home::write_state(&ctx.home, STATE_FILE, &state)?;
    Ok((state, errors))
}

fn merge(old: State, claude: Result<String>, uran: Result<String>, now: i64, days: u32) -> (State, Vec<String>) {
    let mut errors = Vec::new();
    let mut take = |r: Result<String>, old: Option<Seen>| match r {
        Ok(v) => Some(seen(old, v, now)),
        Err(e) => {
            errors.push(sanitize::terminal_safe(&e.0));
            old
        }
    };
    // 冷卻期改變後，以舊的天數算出的版本可能裝不到
    let kept = old.claude_code.filter(|_| old.npm_min_age_days == days);
    let claude_code = take(claude, kept);
    let uran = take(uran, old.uran);
    let state = State {
        attempted_ms: now,
        checked_ms: if errors.is_empty() { now } else { old.checked_ms },
        npm_min_age_days: days,
        claude_code,
        uran,
    };
    (state, errors)
}

/// daemon：啟動 2 分鐘後，之後每 10 分鐘看是不是該查了
pub(super) fn watch(ctx: &Context) {
    std::thread::sleep(Duration::from_secs(120));
    loop {
        // 每次重讀設定：開關與冷卻期不需要重啟 daemon
        if let Ok(cfg) = Config::load_readonly(&ctx.home)
            && cfg.updates.check
            && due(&load(&ctx.home), time::now_ms(), cfg.agent.npm_min_age_days)
        {
            let now = Context::with(ctx.home.clone(), cfg);
            match check(&now) {
                Ok((_, errors)) => errors.iter().for_each(|e| eprintln!("[updates] {e}")),
                Err(e) => eprintln!("[updates] {}", sanitize::terminal_safe(&e.0)),
            }
        }
        std::thread::sleep(Duration::from_secs(600));
    }
}

// ---------------------------------------------------------------- 顯示

/// 有新版時的版本與第一次看到的時間
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Available {
    pub claude_code: Option<(String, i64)>,
    pub uran: Option<(String, i64)>,
    pub checked_ms: Option<i64>,
}

/// `image`：agent image 內的 Claude Code 版本
fn available(s: State, cfg: &Config, image: Option<&str>, homebrew: bool, now: i64) -> Available {
    if !cfg.updates.check {
        return Available::default();
    }
    let wait = if homebrew { BREW_LAG_MS } else { 0 };
    Available {
        claude_code: s
            .claude_code
            .filter(|c| s.npm_min_age_days == cfg.agent.npm_min_age_days && image.is_some_and(|i| newer(&c.version, i)))
            .map(|c| (c.version, c.seen_ms)),
        uran: s
            .uran
            .filter(|u| newer(&u.version, env!("CARGO_PKG_VERSION")) && now - u.seen_ms >= wait)
            .map(|u| (u.version, u.seen_ms)),
        checked_ms: Some(s.checked_ms).filter(|t| *t > 0),
    }
}

/// 讀過的 image 與它的 Claude Code 版本 (`state/`)：image 沒換就不重讀 (每次要起一個容器)
const IMAGE_FILE: &str = "agent-image.toml";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Image {
    created_ms: i64,
    pub claude_code: String,
    /// 系統套件的安裝時間：只更新 Claude Code 時不變，過舊的提醒以它計算
    pub tools_ms: i64,
}

/// agent image 的內容；`created`：image 的建置時間，image 不存在時為 `None`
pub(super) fn image(ctx: &Context, created: Option<i64>, timeout: Duration) -> Option<Image> {
    let created_ms = created?;
    if let Some(i) = home::read_state::<Image>(&ctx.home, IMAGE_FILE)
        && i.created_ms == created_ms
        && parse(&i.claude_code).is_some()
    {
        return Some(i);
    }
    let (claude_code, tools_ms) = services::image_contents(ctx, timeout)?;
    let image = Image {
        created_ms,
        claude_code,
        tools_ms,
    };
    if let Err(e) = home::write_state(&ctx.home, IMAGE_FILE, &image) {
        eprintln!("[uran] warning: {}", sanitize::terminal_safe(&e.0));
    }
    Some(image)
}

fn installed(ctx: &Context) -> Option<String> {
    let created = services::agent_image_created_within(ctx, Duration::from_secs(15));
    image(ctx, created, Duration::from_secs(60)).map(|i| i.claude_code)
}

/// 有沒有新版 (讀上次查到的結果，不連線)
pub(super) fn status(ctx: &Context, cfg: &Config, image: Option<&Image>) -> Available {
    available(
        load(&ctx.home),
        cfg,
        image.map(|i| i.claude_code.as_str()),
        homebrew(),
        time::now_ms(),
    )
}

/// 執行檔在 Homebrew 的 Cellar 內
pub(super) fn homebrew() -> bool {
    std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .is_ok_and(|p| p.components().any(|c| c.as_os_str() == "Cellar"))
}

fn uran_hint(version: &str, homebrew: bool) -> String {
    if homebrew {
        "執行 `brew update && brew upgrade uran`，再執行 `uran start`".into()
    } else {
        format!("下載：{RELEASES}/tag/v{version}")
    }
}

/// `uran start`、`uran agent`：有新版時在 stderr 各提醒一行 (不連線)
pub(super) fn warn(ctx: &Context) {
    let state = load(&ctx.home);
    if !ctx.cfg.updates.check || (state.claude_code.is_none() && state.uran.is_none()) {
        return;
    }
    let image = installed(ctx);
    let a = available(state, &ctx.cfg, image.as_deref(), homebrew(), time::now_ms());
    if let (Some((v, _)), Some(old)) = (&a.claude_code, &image) {
        eprintln!("[uran] Claude Code 有新版：{old} → {v}；執行 `uran update claude` 更新");
    }
    if let Some((v, _)) = &a.uran {
        eprintln!(
            "[uran] uran 有新版：{} → {v}；{}",
            env!("CARGO_PKG_VERSION"),
            uran_hint(v, homebrew())
        );
    }
}

// ---------------------------------------------------------------- 更新

#[derive(Debug, Serialize, Deserialize)]
struct Pin {
    version: String,
    npm_min_age_days: u32,
}

/// 上次 `uran update claude` 裝的版本。冷卻期改變後不沿用：版本可能還在新的冷卻期內，npm 會拒絕安裝
pub(super) fn pinned(ctx: &Context) -> Option<String> {
    let p: Pin = home::read_state(&ctx.home, PIN_FILE)?;
    (p.npm_min_age_days == ctx.cfg.agent.npm_min_age_days && parse(&p.version).is_some()).then_some(p.version)
}

pub(super) fn pin(ctx: &Context, version: &str) -> Result<()> {
    let p = Pin {
        version: version.to_string(),
        npm_min_age_days: ctx.cfg.agent.npm_min_age_days,
    };
    home::write_state(&ctx.home, PIN_FILE, &p)
}

/// `uran start --rebuild` 裝了最新版：不再固定
pub(super) fn unpin(home: &Home) -> Result<()> {
    home::remove_state(home, PIN_FILE)
}

pub(super) fn run(ctx: &mut Context, what: Option<UpdateTarget>) -> Result<()> {
    match what {
        None => show(ctx),
        Some(UpdateTarget::Claude) => {
            let home = ctx.home.clone();
            let from_web = std::env::var_os(RESULT_ENV).is_some();
            if from_web {
                begin(&home);
            }
            let result = claude(ctx, from_web);
            if from_web {
                settle(&home, result.as_ref().err().map(|e| e.0.as_str()));
            } else if result.is_ok() {
                // 版本頁不再顯示先前的失敗
                let _ = home::remove_state(&home, RUN_FILE);
            }
            result
        }
    }
}

/// `uran update`：立即查一次並列出 (使用者要求的，`updates.check` 關閉時也查)
fn show(ctx: &Context) -> Result<()> {
    let (state, errors) = check(ctx)?;
    for e in &errors {
        eprintln!("[uran] warning: {e}");
    }
    let image = installed(ctx);
    let current = env!("CARGO_PKG_VERSION");
    println!(
        "{}",
        line(
            "Claude Code",
            image.as_deref(),
            state.claude_code.as_ref(),
            "`uran update claude`"
        )
    );
    let hint = state
        .uran
        .as_ref()
        .map(|u| uran_hint(&u.version, homebrew()))
        .unwrap_or_default();
    println!("{}", line("uran", Some(current), state.uran.as_ref(), &hint));
    if errors.is_empty() {
        Ok(())
    } else {
        Err(Error::new(
            "some versions could not be checked (see the warnings above)",
        ))
    }
}

fn line(name: &str, current: Option<&str>, latest: Option<&Seen>, how: &str) -> String {
    match (current, latest) {
        (None, _) => format!("{name}: not installed yet (uran start)"),
        (Some(c), None) => format!("{name}: {c}; latest unknown"),
        (Some(c), Some(l)) if newer(&l.version, c) => format!("{name}: {c} -> {} available; {how}", l.version),
        (Some(c), Some(_)) => format!("{name}: {c} (up to date)"),
    }
}

/// `uran update claude`：先確定服務在執行、image 是目前的設定，再裝冷卻期內能裝的最新版。
/// 開著的 session 沿用原本的容器，結束後下次使用時換上。
/// `from_web`：版本頁開始的，只換 image，不執行 `uran start`：不順便套用等著的設定、不重啟 daemon；容器一樣在下次使用時換上
fn claude(ctx: &mut Context, from_web: bool) -> Result<()> {
    if !from_web {
        super::agent::ensure_default_agent(ctx)?;
        services::start_quiet(ctx)?;
    }
    let latest = claude_latest(ctx, time::now_ms())?;
    let current = installed(ctx)
        .ok_or_else(|| Error::new("cannot read the Claude Code version of the agent image; try again in a minute"))?;
    if !newer(&latest, &current) {
        println!("{}", up_to_date(&current, ctx.cfg.agent.npm_min_age_days));
        return Ok(());
    }
    services::update_claude(ctx, &latest)?;
    // 新的 image 第一次啟動比較慢：先讀好它的內容，版本頁才不會逾時而看不出已裝好
    installed(ctx);
    if !from_web {
        services::start_quiet(ctx)?;
    }
    println!("Claude Code {current} -> {latest}; open sessions keep {current} until they end");
    Ok(())
}

fn up_to_date(current: &str, days: u32) -> String {
    match days {
        0 => format!("Claude Code {current} is up to date"),
        d => format!(
            "Claude Code {current} is up to date (versions younger than {d} days are skipped: agent.npm_min_age_days)"
        ),
    }
}

// ---------------------------------------------------------------- WebUI

/// 由 daemon 啟動的 `uran update claude` 才有：結束時把結果寫進 [`RUN_FILE`]
pub const RESULT_ENV: &str = "URAN_UPDATE_RESULT";
/// 最近一次由版本頁開始的更新 (`state/`)
const RUN_FILE: &str = "claude-update.toml";
/// 失敗的原因顯示多久
const FAILED_MS: i64 = 24 * HOUR_MS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Run {
    /// 進行中時為執行它的程序 (剛開始時是 daemon)；結束後為 `None`
    pid: Option<u32>,
    /// 寫下 `pid` 或結果的時間
    at_ms: i64,
    error: Option<String>,
}

impl Run {
    fn started() -> Self {
        Run {
            pid: Some(std::process::id()),
            at_ms: time::now_ms(),
            error: None,
        }
    }

    fn running(&self) -> bool {
        let since = UNIX_EPOCH + Duration::from_millis(u64::try_from(self.at_ms).unwrap_or(0));
        self.pid.is_some_and(|p| lock::alive_since(p, since))
    }
}

/// `uran update claude` 開始時換成自己的 pid：daemon 中途重啟時，新的 daemon 仍知道它在執行
fn begin(home: &Home) {
    let _ = home::write_state(home, RUN_FILE, &Run::started());
}

/// 記下結果；已經記過時不動
fn settle(home: &Home, error: Option<&str>) {
    let Some(mut r) = home::read_state::<Run>(home, RUN_FILE).filter(|r| r.pid.is_some()) else {
        return;
    };
    r.pid = None;
    r.at_ms = time::now_ms();
    r.error = error.map(sanitize::terminal_safe);
    if let Err(e) = home::write_state(home, RUN_FILE, &r) {
        eprintln!(
            "[uran] warning: could not record the update: {}",
            sanitize::terminal_safe(&e.0)
        );
    }
}

/// 版本頁：是否正在更新，與上次失敗的原因
pub(super) fn progress(ctx: &Context, mask: &Masker) -> (bool, Option<String>) {
    match home::read_state::<Run>(&ctx.home, RUN_FILE) {
        Some(r) if r.running() => (true, None),
        Some(r) if time::now_ms() - r.at_ms < FAILED_MS => {
            let error = match (r.pid, r.error) {
                (Some(_), _) => Some("`uran update claude` ended without a result; see the daemon log".into()),
                (None, e) => e,
            };
            (false, error.map(|e| mask.field(&restart::without_paths(&ctx.home, &e))))
        }
        _ => (false, None),
    }
}

/// `system.update_claude`：沒有參數，執行的一律是同一個執行檔的 `uran update claude`，版本由它自己查。
/// 不套用等著的設定；設定改變而要重建整個 image，或換過執行檔時拒絕：由使用者先重啟
pub(super) fn act(ctx: &Context, actor: &Username) -> OpResult {
    let exe = std::env::current_exe().unwrap_or_default();
    act_with(ctx, actor, || {
        restart::detached(ctx, &exe, &["update", "claude"], RESULT_ENV)
    })
}

fn act_with(ctx: &Context, actor: &Username, command: impl FnOnce() -> Result<Command>) -> OpResult {
    // 檢查到記下之間，不讓第二個請求進來
    static STARTING: Mutex<()> = Mutex::new(());
    let _one = STARTING.lock().unwrap_or_else(|e| e.into_inner());
    let cfg = load_cfg(ctx)?;
    if cfg.pending_migration.is_some() {
        return Err("settings.toml needs a confirmed migration first; run `uran config migrate --yes`".into());
    }
    if home::read_state::<Run>(&ctx.home, RUN_FILE).is_some_and(|r| r.running()) {
        return Err("Claude Code is already being updated".into());
    }
    if restart::planned(&ctx.home) {
        return Err("a restart is waiting or running; update Claude Code after it".into());
    }
    if daemon::binary_replaced() {
        return Err("uran was updated; run `uran start` in a terminal first".into());
    }
    if services::images_changed(&super::web::fresh(ctx, cfg)).unwrap_or(true) {
        return Err("the settings need a full image rebuild; run `uran start` first".into());
    }
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "agent.image", "op": "update_claude", "loosening": false}),
    )?;
    home::write_state(&ctx.home, RUN_FILE, &Run::started()).map_err(internal)?;
    let child = command().and_then(|mut c| c.spawn().map_err(|e| Error::io("start uran", e)));
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            settle(&ctx.home, Some(&e.0));
            return Err(internal(e));
        }
    };
    let home = ctx.home.clone();
    std::thread::spawn(move || {
        let status = child.wait();
        // 它自己記了結果時不動
        let error = match status {
            Ok(s) if s.success() => None,
            Ok(s) => Some(format!("`uran update claude` failed ({s}); see the daemon log")),
            Err(e) => Some(format!("wait for uran: {e}")),
        };
        settle(&home, error.as_deref());
        super::web_admin::forget_image();
    });
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400_000;

    fn ok(v: &str) -> Result<String> {
        Ok(v.into())
    }

    fn state(claude: &str, uran: &str) -> State {
        merge(State::default(), ok(claude), ok(uran), 1_000, 3).0
    }

    #[test]
    fn versions_compare_as_numbers() {
        for (new, old, want) in [
            ("2.1.10", "2.1.9", true),
            ("2.10.0", "2.9.9", true),
            ("10.0.0", "9.9.9", true),
            ("2.1.9", "2.1.10", false),
            ("2.1.9", "2.1.9", false),
        ] {
            assert_eq!(newer(new, old), want, "{new} {old}");
        }
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "v1.2.3",
            "1.2.3-rc1",
            " 1.2.3",
            "1.2.3\n",
            "+1.2.3",
            "1..3",
            "１.2.3",
            "1.2.9999999999",
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
            assert!(!newer(bad, "0.0.1") && !newer("9.9.9", bad), "{bad:?}");
        }
    }

    /// 繞過：其他 repo、host、scheme、路徑、狀態碼、tag 格式都不接受
    #[test]
    fn release_redirects_are_matched_exactly() {
        let good = "302 https://github.com/puckwang/uran/releases/tag/v0.6.2";
        assert_eq!(release_version(good).as_deref(), Some("0.6.2"));
        for bad in [
            "",
            "200 ",
            "302 ",
            "301 https://github.com/puckwang/uran/releases/tag/v0.6.2",
            "302 http://github.com/puckwang/uran/releases/tag/v0.6.2",
            "302 https://github.com.evil.example/puckwang/uran/releases/tag/v0.6.2",
            "302 https://github.com@evil.example/puckwang/uran/releases/tag/v0.6.2",
            "302 https://evil.example/https://github.com/puckwang/uran/releases/tag/v0.6.2",
            "302 https://github.com/puckwang/uran2/releases/tag/v0.6.2",
            "302 https://github.com/puckwang/uran/releases",
            "302 https://github.com/puckwang/uran/releases/tag/0.6.2",
            "302 https://github.com/puckwang/uran/releases/tag/v0.6.2/../v9.9.9",
            "302 https://github.com/puckwang/uran/releases/tag/v0.6.2?x=1",
            "302 https://github.com/puckwang/uran/releases/tag/v0.6.2-rc1",
            "302 https://github.com/puckwang/uran/releases/tag/v0.6.2\n302 x",
            "302 https://GITHUB.com/puckwang/uran/releases/tag/v0.6.2",
        ] {
            assert_eq!(release_version(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn curl_never_follows_or_identifies() {
        let a = curl_args();
        assert_eq!(a[0], "--disable", "curlrc is ignored only when it comes first");
        assert!(
            !a.iter()
                .any(|x| x == "--location" || x == "-L" || x.contains("insecure"))
        );
        let ua = a.iter().position(|x| x == "--user-agent").unwrap();
        assert_eq!(a[ua + 1], "curl");
        assert!(RELEASES.starts_with("https://github.com/"));
        // 系統的 curl 認得每個選項：本機沒有人聽的 port 回 7 (連不上)，不是 2 (參數錯誤)；http 被 --proto 擋下 (1)
        if std::path::Path::new(CURL).exists() {
            for (url, code) in [("https://127.0.0.1:1/", 7), ("http://127.0.0.1:1/", 1)] {
                let out = Command::new(CURL)
                    .args(&a)
                    .args(["--noproxy", "*", url])
                    .output()
                    .unwrap();
                assert_eq!(out.status.code(), Some(code), "{url}");
            }
        }
    }

    #[test]
    fn cooldown_time_is_exact() {
        // 獨立驗算：date -u -d @1798022400 → 2026-12-23T10:40:00Z
        assert_eq!(before(1_798_022_400_999, 0), "2026-12-23T10:40:00Z");
        assert_eq!(before(1_798_022_400_999, 3), "2026-12-20T10:40:00Z");
        assert_eq!(before(1_798_022_400_999, 365), "2025-12-23T10:40:00Z");
    }

    #[test]
    fn checks_once_a_day_and_retries_failures_sooner() {
        let s = state("2.1.353", "0.6.2");
        assert!(due(&State::default(), 1_798_022_400_000, 3));
        assert!(!due(&s, 1_000 + DAY - 1, 3));
        assert!(due(&s, 1_000 + DAY, 3));
        assert!(due(&s, 2_000, 4), "the cooldown changed");
        assert!(due(&s, 999, 3), "the clock went back");
        let (failed, errors) = merge(s.clone(), Err(Error::new("no\u{1b}[31m")), ok("0.6.3"), 5_000, 3);
        assert_eq!(errors.len(), 1);
        assert!(!errors[0].contains('\u{1b}'));
        assert_eq!(failed.claude_code, s.claude_code, "the last result is kept");
        assert_eq!(failed.uran.as_ref().unwrap().version, "0.6.3");
        assert_eq!((failed.checked_ms, failed.attempted_ms), (1_000, 5_000));
        assert!(!due(&failed, 5_000 + DAY / 4 - 1, 3) && due(&failed, 5_000 + DAY / 4, 3));
        // 冷卻期改變而查詢失敗：以舊天數算的版本不留
        assert_eq!(
            merge(s, Err(Error::new("x")), ok("0.6.2"), 5_000, 4).0.claude_code,
            None
        );
    }

    #[test]
    fn the_first_sighting_is_kept_per_version() {
        let s = state("2.1.353", "0.6.2");
        let again = merge(s.clone(), ok("2.1.353"), ok("0.6.3"), 9_000, 3).0;
        assert_eq!(again.claude_code.unwrap().seen_ms, 1_000);
        assert_eq!(again.uran.unwrap().seen_ms, 9_000);
    }

    #[test]
    fn notices_need_a_newer_version_and_the_setting() {
        let mut cfg = Config::default();
        let next = "999.0.0";
        let s = || state("2.1.353", next);
        let a = available(s(), &cfg, Some("2.1.352"), false, 1_000);
        assert_eq!(a.claude_code, Some(("2.1.353".into(), 1_000)));
        // 測試版 (x.y.z-beta.N) 不和正式版比較，一律不提醒
        let stable = parse(env!("CARGO_PKG_VERSION")).is_some();
        assert_eq!(a.uran, stable.then(|| (next.into(), 1_000)));
        for image in [Some("2.1.353"), Some("2.1.400"), None] {
            assert_eq!(available(s(), &cfg, image, false, 1_000).claude_code, None, "{image:?}");
        }
        assert_eq!(
            available(state("1.0.0", env!("CARGO_PKG_VERSION")), &cfg, None, false, 1).uran,
            None
        );
        // Homebrew：formula 比較晚更新，24 小時後才通知
        assert_eq!(available(s(), &cfg, None, true, 1_000 + DAY - 1).uran, None);
        assert_eq!(available(s(), &cfg, None, true, 1_000 + DAY).uran.is_some(), stable);
        cfg.agent.npm_min_age_days = 7;
        assert_eq!(available(s(), &cfg, Some("2.1.352"), false, 1_000).claude_code, None);
        cfg.updates.check = false;
        assert_eq!(
            available(s(), &cfg, Some("2.1.352"), false, 1_000),
            Available::default()
        );
    }

    #[test]
    fn damaged_state_is_ignored_and_the_pin_follows_the_cooldown() {
        let t = tempfile::tempdir().unwrap();
        let home = Home::open_at(&t.path().join("u")).unwrap();
        let mut ctx = Context::for_test(home, Config::default());
        assert_eq!(pinned(&ctx), None);
        pin(&ctx, "2.1.353").unwrap();
        assert_eq!(pinned(&ctx).as_deref(), Some("2.1.353"));
        ctx.cfg.agent.npm_min_age_days = 14;
        assert_eq!(pinned(&ctx), None);
        ctx.cfg.agent.npm_min_age_days = 3;
        unpin(&ctx.home).unwrap();
        assert_eq!(pinned(&ctx), None);
        pin(&ctx, "2.1.353 --x").unwrap();
        assert_eq!(pinned(&ctx), None);

        home::write_state(&ctx.home, STATE_FILE, &state("2.1.353", "0.6.2")).unwrap();
        assert_eq!(load(&ctx.home), state("2.1.353", "0.6.2"));
        home::write_state(&ctx.home, STATE_FILE, &state("latest", "\u{1b}[31m")).unwrap();
        let s = load(&ctx.home);
        assert_eq!((s.claude_code, s.uran), (None, None));
    }

    /// daemon 以預設值執行中
    fn daemon_ctx() -> (tempfile::TempDir, Context) {
        let t = tempfile::tempdir().unwrap();
        let ctx = Context::for_test(Home::open_at(&t.path().join("u")).unwrap(), Config::default());
        std::fs::create_dir_all(ctx.path("state")).unwrap();
        ctx.cfg.save(&ctx.home).unwrap();
        let stamp = daemon::Stamp::current(&ctx).unwrap().render();
        home::write_atomic(&ctx.path(daemon::STAMP_FILE), stamp.as_bytes()).unwrap();
        crate::commands::settings::write_build(&ctx.home, &ctx.cfg).unwrap();
        services::stamp_for_test(&ctx);
        (t, ctx)
    }

    fn start(ctx: &Context, script: &str) -> OpResult {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        act_with(ctx, &Username::parse("uran").unwrap(), || Ok(c))
    }

    fn ended(ctx: &Context) -> Option<String> {
        for _ in 0..200 {
            if let (false, e) = progress(ctx, &Masker::new(&[])) {
                return e;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("still running");
    }

    #[test]
    fn updates_from_the_web_run_once_and_record_the_result() {
        let (_t, c) = daemon_ctx();
        let mask = Masker::new(&[]);
        assert_eq!(progress(&c, &mask), (false, None));
        let go = c.path("state/go");
        start(
            &c,
            &format!("while [ ! -e '{}' ]; do sleep 0.02; done; exit 3", go.display()),
        )
        .unwrap();
        assert_eq!(progress(&c, &mask), (true, None));
        assert_eq!(start(&c, "true").unwrap_err(), "Claude Code is already being updated");
        std::fs::write(&go, "").unwrap();
        assert!(ended(&c).unwrap().contains("exit status: 3"));
        // 再試一次成功：清掉上次的錯誤
        start(&c, "true").unwrap();
        assert_eq!(ended(&c), None);
        let log: String = std::fs::read_dir(c.path("state/audit"))
            .unwrap()
            .flatten()
            .map(|f| std::fs::read_to_string(f.path()).unwrap())
            .collect();
        assert_eq!(
            log.matches("\"update_claude\"").count(),
            2,
            "the refused one is not recorded"
        );
    }

    /// `uran update claude` 自己記的原因優先，路徑與控制字元不外流；沒有留下結果就結束也看得出來
    #[test]
    fn results_are_kept_masked_and_never_stuck() {
        let (_t, c) = daemon_ctx();
        let mask = Masker::new(&["sekrit-token-123".into()]);
        begin(&c.home);
        assert!(progress(&c, &mask).0);
        let root = c.home.root.display();
        settle(&c.home, Some(&format!("{root}/build \u{1b}[31msekrit-token-123")));
        settle(&c.home, Some("later"));
        let e = progress(&c, &mask).1.unwrap();
        assert!(
            e.starts_with("<uran>/build ") && !e.contains('\u{1b}') && !e.contains("sekrit"),
            "{e}"
        );
        let mut child = Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        let dead = Run {
            pid: Some(pid),
            ..Run::started()
        };
        home::write_state(&c.home, RUN_FILE, &dead).unwrap();
        let (running, e) = progress(&c, &mask);
        assert!(!running && e.unwrap().contains("without a result"));
    }

    /// 繞過：不能以更新重建整個 image (帶入等著的設定)、略過遷移的確認，或與重啟同時進行
    #[test]
    fn updates_are_refused_when_more_than_claude_would_change() {
        let (_t, c) = daemon_ctx();
        let refused = |why: &str| {
            let ran = c.path("state/ran");
            let e = start(&c, &format!("touch '{}'", ran.display())).unwrap_err();
            assert!(e.contains(why), "{e}");
            assert_eq!(progress(&c, &Masker::new(&[])), (false, None));
            assert!(!ran.exists());
        };
        let mut loose = Config::default();
        loose.agent.npm_min_age_days = 0;
        loose.save(&c.home).unwrap();
        refused("need a full image rebuild");
        c.cfg.save(&c.home).unwrap();
        restart::wait_for_test(true);
        refused("a restart is waiting");
        restart::wait_for_test(false);
        std::fs::write(c.path("settings.toml"), "engine = [").unwrap();
        assert!(start(&c, "true").is_err());
    }

    /// 繞過：沒有任何參數可以帶 (版本、執行檔、旗標)，op 名稱不接受變形；執行的一律是 `<執行檔> update claude`
    #[test]
    fn the_web_op_takes_no_arguments() {
        use crate::commands::web::{Limiter, handle};
        let (_t, c) = daemon_ctx();
        let call = |op: &str, args: &str| {
            let line = format!(r#"{{"id":1,"op":"{op}","actor":"uran","args":{args}}}"#);
            let out = handle(&c, &Masker::new(&[]), &Limiter::default(), line.as_bytes());
            serde_json::from_str::<serde_json::Value>(&out).unwrap()
        };
        for args in [
            r#"{"version":"1.0.0"}"#,
            r#"{"exe":"/bin/sh"}"#,
            r#"{"args":["--rebuild"]}"#,
            r#"{"\u0076ersion":"latest"}"#,
            "[]",
            "null",
            r#""claude""#,
        ] {
            let r = call("system.update_claude", args);
            assert!(r["error"].is_string(), "{args}: {r}");
        }
        for op in [
            "system.Update_claude",
            "system.update_claude ",
            "system.update",
            "update",
        ] {
            assert!(call(op, "{}")["error"].is_string(), "{op}");
        }
        assert_eq!(progress(&c, &Masker::new(&[])), (false, None));
        let exe = c.path("state/uran");
        std::fs::write(&exe, "").unwrap();
        let cmd = restart::detached(&c, &exe, &["update", "claude"], RESULT_ENV).unwrap();
        assert_eq!(cmd.get_program(), exe.as_os_str());
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["update", "claude"]);
    }

    #[test]
    fn lines_say_what_to_do() {
        let l = Seen {
            version: "2.0.0".into(),
            seen_ms: 0,
        };
        assert_eq!(
            line("X", Some("1.9.9"), Some(&l), "`do`"),
            "X: 1.9.9 -> 2.0.0 available; `do`"
        );
        assert_eq!(line("X", Some("2.0.0"), Some(&l), ""), "X: 2.0.0 (up to date)");
        assert_eq!(line("X", Some("2.0.0"), None, ""), "X: 2.0.0; latest unknown");
        assert!(uran_hint("0.6.2", true).contains("brew upgrade uran"));
        assert!(uran_hint("0.6.2", false).ends_with("/uran/releases/tag/v0.6.2"));
    }
}

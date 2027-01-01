//! `uran start`、`down`、`status`、`logs`：建置 image 並啟動整個系統 (含 agent 容器)。

use std::path::Path;
use std::time::{Duration, Instant};

use super::{Context, agent, build, clock, daemon};
use crate::assets::{self, SERVICES_STAMP};
use crate::cli::Service;
use crate::config;
use crate::engine::Kind;
use crate::error::{Error, Result};
use crate::home;
use crate::lock::{self, Lock};
use crate::process;
use crate::time::{self, DAY_MS};

/// image 的輸入 hash (見 [`build_hash`])；不同就重建
const BUILD_STAMP: &str = "state/build.stamp";
/// agent 容器的輸入 (image、compose、compose 變數：token、路徑、身分) 的 hash；不同就重建 agent
const AGENT_STAMP: &str = "state/agent.stamp";

const AGENT_IMAGE: &str = "localhost/uran-agent:latest";
/// agent image 內記錄的 Claude Code 版本 (`runtime/agent/Containerfile` 安裝後寫入，root 擁有、agent 不可寫)
const CLAUDE_CODE_VERSION_FILE: &str = "/opt/uran/claude-code-version";

const IMAGES: [&str; 6] = [
    AGENT_IMAGE,
    "localhost/uran-ariel:latest",
    "localhost/uran-miranda:latest",
    "localhost/uran-oberon:latest",
    "localhost/uran-portia:latest",
    "localhost/uran-prospero:latest",
];
/// WebUI (web.enabled 時才建置)
const TITANIA_IMAGE: &str = "localhost/uran-titania:latest";
const CRESSIDA_IMAGE: &str = "localhost/uran-cressida:latest";
const UMBRIEL_IMAGE: &str = "localhost/uran-umbriel:latest";

/// daemon 也會執行的 compose 與引擎指令的時間上限：引擎卡住 (VM 休眠、Docker Desktop 更新) 時不會一直持有全域鎖
const UP_TIMEOUT: Duration = Duration::from_secs(600);
#[cfg(not(test))]
const STOP_TIMEOUT: Duration = Duration::from_secs(60);
#[cfg(not(test))]
const QUERY_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(test)]
const STOP_TIMEOUT: Duration = Duration::from_secs(3);
#[cfg(test)]
const QUERY_TIMEOUT: Duration = Duration::from_secs(3);

/// 查詢引擎的狀態 (`ps`)：最多 [`QUERY_TIMEOUT`]
fn query(cmd: &mut std::process::Command) -> Result<String> {
    process::output_timeout(cmd, QUERY_TIMEOUT)
}

/// `uran start`：image 缺少或過期就建置，服務缺少或設定改變就啟動。
/// 任何步驟失敗都中止 (不沿用舊 image)；同時只有一個程序在做 (全域鎖)。
/// `rebuild`：agent image 不用快取重建 (取得最新的 Claude Code) 並重建 agent 容器；有 session 時拒絕。
pub fn start(ctx: &mut Context, rebuild: bool) -> Result<()> {
    let result = start_inner(ctx, rebuild);
    if rebuild && result.is_ok() {
        super::env_components::refresh_browsers(ctx);
    }
    let missing = super::env_components::missing_names(&ctx.home, &ctx.cfg);
    if result.is_ok() && !missing.is_empty() {
        eprintln!(
            "[uran] {} are installed in the background (a few minutes); `uran env components <environment> list` shows the result",
            missing.join(", ")
        );
    }
    super::update::warn(ctx);
    result
}

/// [`start`]，不提醒有新版 (正在更新)
pub(super) fn start_quiet(ctx: &mut Context) -> Result<()> {
    start_inner(ctx, false)
}

fn start_inner(ctx: &mut Context, rebuild: bool) -> Result<()> {
    let rebuild_note = " (--rebuild recreates the agent container)";
    if rebuild {
        // 先檢查一次：不必準備路徑或等待鎖就能回報
        require_no_sessions(&ctx.path(home::STATE), rebuild_note)?;
    }
    agent::prepare(ctx)?;
    for (domain, why) in super::policy::disallowed_entries(&ctx.cfg) {
        eprintln!(
            "[uran] warning: the egress allowlist has {domain}, which is no longer allowed ({why}); \
             remove it with `uran network remove {domain}`"
        );
    }
    let _lock = Lock::wait_at(&ctx.path(lock::START_FILE), "another uran is starting services", 900)?;
    if ctx.reload()? {
        agent::prepare(ctx)?;
    }
    // 手動改的設定：暫停的機密檔案移出掛載的目錄
    super::env_secret_files::sync(&ctx.home, &ctx.cfg)?;
    if rebuild {
        // session 在持有全域鎖時登記：取得鎖後再確認一次
        require_no_sessions(&ctx.path(home::STATE), rebuild_note)?;
        rebuild_agent(ctx)?;
    }
    if std::env::var_os(super::reload::ONLY_ENV).is_some()
        && daemon::start_needed(&ctx.home, &ctx.cfg)
        && !daemon::will_reload(ctx)
    {
        // 動任何服務之前先確認：不能等到重啟 daemon 時才發現
        super::reload::refuse_restart()?;
    }
    // 搬移要用到新的 image，也要在容器啟動之前
    if !crate::vm_files::pending(&ctx.cfg, &crate::vm_files::placement(&ctx.home)?).is_empty() {
        ensure_images(ctx)?;
        super::vm_files::apply(ctx)?;
    }
    let failed = start_locked(ctx)?;
    // core daemon：接上 miranda (與啟用時的 oberon) 的控制通道；失敗時 `uran start` 失敗。
    // daemon 啟動時讀入 GitLab 設定與秘密：改變時重啟 daemon
    let deferred = daemon::restart_if_changed(ctx, false)?;
    if !deferred {
        update_kept_services(ctx)?;
    }
    retry_webui(ctx)?;
    daemon::ensure_running(ctx)?;
    warn_if_image_stale(ctx);
    if crate::secrets::is_set(&ctx.home, crate::secrets::OLD_GITHUB_PAT)? {
        eprintln!(
            "[uran] warning: the stored `github` token is no longer used: revoke it on GitHub and run `uran secret unset github` \
             (agent containers with an open session keep it until they are recreated); to use private repositories, connect a GitHub App (WebUI: Settings > GitHub)"
        );
    }
    warn_terms(ctx);
    warn_webui(ctx, deferred);
    if !failed.is_empty() {
        return Err(Error::new(format!(
            "uran is running, but {} did not start (see the warnings above); fix it and run `uran start` again",
            failed.join(", ")
        )));
    }
    println!("uran is running (uran agent to open a session, uran stop to stop)");
    Ok(())
}

/// 執行中的 daemon 沒能啟動 WebUI (例如 port 被占用) 時重啟它再試一次：設定沒變時 daemon 不會自己重試。
/// 有回合在跑時不重啟 (之後的 [`warn_webui`] 說明原因)
fn retry_webui(ctx: &Context) -> Result<()> {
    if ctx.cfg.web.enabled
        && let Ok(Some(pid)) = daemon::running(ctx)
        && matches!(super::web::failure(ctx, pid), Some(Some(_)))
        && agent::live_turns(&ctx.path(home::STATE)) == 0
    {
        eprintln!("[uran] restarting the core daemon (the WebUI did not start)");
        daemon::stop(ctx)?;
    }
    Ok(())
}

/// WebUI 啟用但沒有啟動時警告並附上原因：等剛啟動的 daemon 回報 (最多 5 秒)。
/// `deferred`：daemon 延後重啟，仍是舊版 (可能不會回報)，沒有回報時不等也不當成沒有啟動
fn warn_webui(ctx: &Context, deferred: bool) {
    if !ctx.cfg.web.enabled {
        return;
    }
    for _ in 0..if deferred { 1 } else { 50 } {
        if let Ok(Some(pid)) = daemon::running(ctx)
            && let Some(result) = super::web::failure(ctx, pid)
        {
            if let Some(why) = result {
                eprintln!("[uran] warning: the WebUI is not running: {why}; fix it and run `uran start` again");
            }
            return;
        }
        if !deferred {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    if deferred {
        eprintln!("[uran] the WebUI is updated when the core daemon restarts");
        return;
    }
    eprintln!("[uran] warning: no report about the WebUI from the core daemon; see `uran logs daemon`");
}

/// 仍有 agent session 時拒絕 (重建或停止 agent 容器會中斷它們)。
fn require_no_sessions(state: &Path, why: &str) -> Result<()> {
    match (agent::live_sessions(state), agent::live_turns(state)) {
        (0, _) => Ok(()),
        (n, 0)
            if agent::live_session_list(state)
                .iter()
                .any(|s| s.kind == agent::SessionKind::Remote.as_str()) =>
        {
            Err(Error::new(format!(
                "{n} agent session(s) are open, including Remote Control: exit them, or turn off Remote Control on the agent page{why}"
            )))
        }
        (n, 0) => Err(Error::new(format!(
            "{n} agent session(s) are open; exit them first{why}"
        ))),
        (n, turns) => Err(Error::new(format!(
            "{n} agent session(s) are open ({turns} running a task or chat turn: stop them in the WebUI or with `uran chat stop <id>`); exit them first{why}"
        ))),
    }
}

/// agent image 不用快取重建，之後由 [`ensure_services`] 重建 agent 容器 (image 的 id 不同：執行中的下次使用或
/// 「套用」時重建，停止的啟動時重建)。
/// 其他 image 照常 (由 [`ensure_images`] 依輸入判斷)；它們之後的建置會沿用這次新建的 agent 層。
/// 建置失敗時舊的 image 與容器不動。
fn rebuild_agent(ctx: &Context) -> Result<()> {
    eprintln!("[uran] rebuilding the agent image without cache (latest Claude Code; this can take several minutes)");
    clock::checked(ctx, || build::rebuild_agent(ctx))?;
    super::update::unpin(&ctx.home)
}

/// 以指定的 Claude Code 版本重建 agent image (其他步驟沿用快取)，之後每個 Environment 的容器在沒有 session 時換上。
/// image 的輸入已改變時拒絕：要先由 [`start`] 建置。建置失敗時舊的 image 與容器不動
pub(super) fn update_claude(ctx: &mut Context, version: &str) -> Result<()> {
    let _lock = Lock::wait_at(&ctx.path(lock::START_FILE), "another uran is starting services", 900)?;
    if ctx.reload()? {
        agent::prepare(ctx)?;
    }
    if read_stamp(ctx, BUILD_STAMP) != build_hash(ctx)? {
        return Err(Error::new(
            "the settings changed meanwhile; run `uran update claude` again",
        ));
    }
    eprintln!("[uran] updating the agent image to Claude Code {version}");
    // 先記下版本：建置完成後才被中斷時，之後的建置也不會退回舊的 latest (裝不了時改裝 latest)
    super::update::pin(ctx, version)?;
    clock::checked(ctx, || build::update_claude(ctx, version))
}

/// `image inspect --format '{{json .Created}}'` 的輸出 → epoch 毫秒。Docker 與 Podman 都是帶引號的 RFC 3339；
/// 也接受 Go `time.Time` 的字串格式 (`2026-11-21 08:22:03.123456789 +0000 UTC`)。無法解析時為 `None`。
pub fn parse_image_created(raw: &str) -> Option<i64> {
    let s = raw.trim();
    let s = s.strip_prefix('"').and_then(|x| x.strip_suffix('"')).unwrap_or(s);
    if let Some(ms) = time::parse_rfc3339(s) {
        return Some(ms);
    }
    let parts: Vec<&str> = s.split(' ').collect();
    let (date, clock, offset) = match parts[..] {
        [d, c, o] | [d, c, o, _] => (d, c, o),
        _ => return None,
    };
    let ob = offset.as_bytes();
    if ob.len() != 5 || !matches!(ob[0], b'+' | b'-') || !offset.is_ascii() {
        return None;
    }
    time::parse_rfc3339(&format!("{date}T{clock}{}:{}", &offset[..3], &offset[3..]))
}

/// image 已建置的天數 (無條件捨去)，只在超過 `max_days` 時回傳：0 為不提醒；剛好 `max_days` 天不提醒；
/// 建置時間在未來 (時鐘偏差) 不提醒。
pub fn stale_days(created_ms: i64, now_ms: i64, max_days: u32) -> Option<i64> {
    if max_days == 0 {
        return None;
    }
    let age = now_ms.checked_sub(created_ms)?;
    (age > i64::from(max_days) * DAY_MS).then_some(age / DAY_MS)
}

/// `x.y.z` (只有數字)。
fn valid_version(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

pub fn stale_message(days: i64, claude_code: Option<&str>) -> String {
    let version = claude_code.map_or_else(|| "版本不明".to_string(), str::to_string);
    format!(
        "Agent 的系統套件或 Chromium 已安裝 {days} 天 (Claude Code {version})；執行 `uran start --rebuild` 取得最新版"
    )
}

/// agent image 的建置時間；image 不存在或查不到時為 `None`。
fn agent_image_created(ctx: &Context) -> Option<i64> {
    agent_image_created_within(ctx, Duration::from_secs(15))
}

pub(super) fn agent_image_created_within(ctx: &Context, timeout: Duration) -> Option<i64> {
    let engine = ctx.engine().ok()?;
    let out = process::output_within(
        engine
            .cli()
            .args(["image", "inspect", "--format", "{{json .Created}}", AGENT_IMAGE]),
        timeout,
    )?;
    parse_image_created(&out)
}

/// 執行中的 agent 容器內記錄的版本檔 (絕對路徑的 cat，不經 agent 可寫的 PATH)；`valid` 不通過時為 `None`。
fn installed_file(ctx: &Context, file: &str, valid: fn(&str) -> bool) -> Option<String> {
    installed_file_within(ctx, file, valid, Duration::from_secs(15))
}

fn installed_file_within(ctx: &Context, file: &str, valid: fn(&str) -> bool, timeout: Duration) -> Option<String> {
    let engine = ctx.engine().ok()?;
    let out = process::output_within(engine.cli().args(["exec", agent::CONTAINER, "/bin/cat", file]), timeout)?;
    let v = out.trim();
    valid(v).then(|| v.to_string())
}

/// Claude Code 的版本 (只接受 x.y.z)。
fn installed_claude_code(ctx: &Context) -> Option<String> {
    installed_file(ctx, CLAUDE_CODE_VERSION_FILE, valid_version)
}

/// WebUI 的版本頁：agent image 的建置時間，與執行中 agent 容器內的 Claude Code 版本。
/// 同時讀取；image 不存在時不讀。總時間不超過 [`VERSIONS_STEP`] 的兩倍 (小於 titania 等待 core 的 15 秒)。
pub struct Versions {
    pub image_created_ms: Option<i64>,
    /// agent image 的內容 (執行中的容器可能還是舊的 image)
    pub(super) image: Option<super::update::Image>,
    pub claude_code: Option<String>,
}

const VERSIONS_STEP: Duration = Duration::from_secs(6);

pub fn versions(ctx: &Context) -> Versions {
    let image_created_ms = agent_image_created_within(ctx, VERSIONS_STEP);
    if image_created_ms.is_none() {
        return Versions {
            image_created_ms,
            image: None,
            claude_code: None,
        };
    }
    std::thread::scope(|s| {
        let read = |file, valid| installed_file_within(ctx, file, valid, VERSIONS_STEP);
        let image = s.spawn(move || super::update::image(ctx, image_created_ms, VERSIONS_STEP));
        let cc = s.spawn(move || read(CLAUDE_CODE_VERSION_FILE, valid_version));
        Versions {
            image_created_ms,
            image: image.join().ok().flatten(),
            claude_code: cc.join().ok().flatten(),
        }
    })
}

/// `uran status` 的 GitLab 輪詢一行 (core daemon 依 oberon 的回報寫的 `state/gitlab-poll.json`)。
/// 超過 3 個輪詢間隔沒有新的回報時標示為停滯。內容清除控制字元。
pub fn poll_status(state: Option<&str>, clock: &time::Clock, poll_secs: u64) -> String {
    let now_ms = clock.now_ms;
    let Some(v) = state.and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok()) else {
        return "gitlab poll: no report yet (the core daemon is not connected to oberon; see `uran logs daemon`)"
            .into();
    };
    let at = v["at_ms"].as_i64().unwrap_or(0);
    let age_s = now_ms.saturating_sub(at).max(0) / 1000;
    let stale = age_s > i64::try_from(poll_secs).unwrap_or(i64::MAX / 4).saturating_mul(3);
    let when = format!(
        "{}{}",
        clock.at(at),
        if stale { "; STALE: oberon stopped reporting" } else { "" }
    );
    if v["ok"].as_bool() == Some(true) {
        format!(
            "gitlab poll: last {when}; ok, {} pending To-Do(s), {} new task(s); skipped To-Dos are logged (`uran logs daemon`)",
            v["todos"].as_u64().unwrap_or(0),
            v["tasks"].as_u64().unwrap_or(0)
        )
    } else {
        format!(
            "gitlab poll: last {when}; FAILED: {}",
            crate::sanitize::terminal_safe(v["error"].as_str().unwrap_or("unknown error"))
        )
    }
}

/// `uran status` 的留言可見度一行 (附上修改方式)
pub fn comments_status(visibility: &str) -> String {
    if visibility == "public" {
        "gitlab comments: public (replies inside an internal thread stay internal; \
         `uran config set gitlab.comment_visibility internal` to post internal notes)"
            .into()
    } else {
        "gitlab comments: internal notes (`uran config set gitlab.comment_visibility public --yes` to post public comments)"
            .into()
    }
}

/// `uran status`：預設要詢問、卻改成不經核准的關卡 (`gitlab.approval.* = auto`)；沒有時不顯示
pub fn auto_approval_status(a: &crate::config::ApprovalConfig) -> Option<String> {
    let defaults = crate::config::ApprovalConfig::default();
    let auto: Vec<&str> = a
        .entries()
        .iter()
        .zip(defaults.entries())
        .filter(|((_, v), (_, d))| *v == "auto" && *d != "auto")
        .map(|((k, _), _)| *k)
        .collect();
    (!auto.is_empty()).then(|| {
        format!(
            "gitlab approval: AUTO for {} (no `uran approval` needed; `uran config set gitlab.approval.<name> ask` to restore)",
            auto.join(", ")
        )
    })
}

/// 觸發 label 的說明 (清除控制字元)
fn label_note(label: &str) -> String {
    if label.is_empty() {
        " off".into()
    } else {
        format!(" {:?}", crate::sanitize::terminal_safe(label))
    }
}

/// `uran status` 的 Claude 設定一行的結尾：每個執行中的 Environment 的掛載配置；不符的逐一列出，
/// 沒有執行中的不顯示
fn mounts_status(checked: &[(String, Layout, Result<()>)]) -> String {
    let mut out = String::new();
    for (_, _, r) in checked {
        if let Err(e) = r {
            out.push_str(&format!(
                "; WARNING: {} (exit all sessions and run `uran start`)",
                crate::sanitize::terminal_safe(&e.0)
            ));
        }
    }
    for (env, layout, r) in checked {
        if r.is_ok() && *layout == Layout::AgentEditing {
            out.push_str(&format!(
                "; agents can change CLAUDE.md and settings.json of {env} (uran env claude {env} stop)"
            ));
        }
    }
    if out.is_empty() && !checked.is_empty() {
        out.push_str("; mounted read-only");
    }
    out
}

/// `uran status` 的 npm 冷卻期一行 (下次建置時生效)。
pub fn cooldown_status(days: u32) -> String {
    match days {
        0 => "npm cooldown: off (agent.npm_min_age_days = 0)".into(),
        d => format!("npm cooldown: {d} days (Claude Code and its dependencies)"),
    }
}

/// `uran status` 的 agent image 一行：建置時間 (UTC)、天數、Claude Code 版本。
pub fn image_status(created: Option<i64>, clock: &time::Clock, claude_code: Option<&str>) -> String {
    let Some(created) = created else {
        return "agent image: not built (uran start)".into();
    };
    let version = claude_code.unwrap_or("unknown (agent container not running)");
    format!("agent image: built {}; Claude Code {version}", clock.at(created))
}

/// `uran start`、`uran agent`：agent image 的系統套件或 Playwright 元件安裝超過 `agent.image_max_age_days` 天時提醒 (stderr，不影響結果)。
/// 查不到建置時間時不提醒。
pub fn warn_if_image_stale(ctx: &Context) {
    let max = ctx.cfg.agent.image_max_age_days;
    if max == 0 {
        return;
    }
    let Some(created) = agent_image_created(ctx) else {
        return;
    };
    let image = super::update::image(ctx, Some(created), VERSIONS_STEP);
    let tools = tools_ms(ctx, &ctx.cfg, image.as_ref().map(|i| i.tools_ms).or(Some(created))).unwrap_or(created);
    if let Some(days) = stale_days(tools, time::now_ms(), max) {
        eprintln!(
            "[uran] {}",
            stale_message(days, image.map(|i| i.claude_code).as_deref())
        );
    }
}

/// 過舊的提醒看的時間：image 的系統套件與使用中的 Playwright 元件，較早的那個 (`uran start --rebuild` 都更新)
pub(super) fn tools_ms(ctx: &Context, cfg: &crate::config::Config, image: Option<i64>) -> Option<i64> {
    let image = image?;
    Some(super::env_components::browser_ms(&ctx.home, cfg).map_or(image, |b| b.min(image)))
}

/// agent image 內的 Claude Code 版本 (執行中的容器可能還是舊的 image) 與系統套件的安裝時間 (epoch 毫秒)：
/// 以沒有網路的一次性容器讀取，image 不存在時為 `None`
pub(super) fn image_contents(ctx: &Context, timeout: Duration) -> Option<(String, i64)> {
    let engine = ctx.engine().ok()?;
    let name = super::audit::report_name();
    let mut cmd = engine.cli();
    cmd.args(["run", "--rm", "--name", &name]).args(IMAGE_CONTENTS_ARGS);
    let out = process::output_within(&mut cmd, timeout);
    if out.is_none() {
        // 逾時只終止 client，容器可能留下。不等它：呼叫端 (版本頁、待處理) 有時限
        let mut rm = engine.cli();
        rm.args(["rm", "-f", &name]);
        std::thread::spawn(move || process::succeeds_within(&mut rm, Duration::from_secs(30)));
    }
    parse_image_contents(&out?)
}

/// 第一行版本、第二行秒數
fn parse_image_contents(out: &str) -> Option<(String, i64)> {
    let (version, secs) = out.trim_end().split_once('\n')?;
    if !valid_version(version) || secs.is_empty() || !secs.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((version.to_string(), secs.parse::<i64>().ok()?.checked_mul(1000)?))
}

/// image-packages 在安裝系統套件的步驟寫入：沿用快取的建置 (`uran update claude`) 不改變它的時間
const IMAGE_CONTENTS_ARGS: [&str; 10] = [
    "--pull=never",
    "--network=none",
    "--read-only",
    "--cap-drop=ALL",
    "--security-opt=no-new-privileges",
    "--user=1000:1000",
    "--entrypoint=/bin/sh",
    AGENT_IMAGE,
    "-c",
    "cat /opt/uran/claude-code-version && stat -c %Y /opt/uran/image-packages",
];

/// 呼叫端已持有全域鎖，並已呼叫 [`agent::prepare`]。回傳沒有啟動的常駐 Environment (已印出原因)
pub fn start_locked(ctx: &Context) -> Result<Vec<String>> {
    ensure_images(ctx)?;
    ensure_services(ctx)
}

/// `uran agent` 用：GitLab 設定或秘密改變時重啟 daemon (與 `uran start` 相同)，再確認它在執行；
/// 失敗時只警告 (Task List 是選用功能，不影響對話)。呼叫端持有全域鎖。
pub fn ensure_daemon_or_warn(ctx: &Context) {
    let ready = daemon::restart_if_changed(ctx, true).and_then(|deferred| {
        if !deferred {
            update_kept_services(ctx)?;
        }
        daemon::ensure_running(ctx)
    });
    if let Err(e) = ready {
        eprintln!("[uran] warning: {e}; Task List tools (MCP) are unavailable until `uran start` succeeds");
    }
}

/// [`ensure_services`] 因為還有回合而沿用舊的服務，但回合在那之後結束、core daemon 會換成新版：服務也換，
/// 新的 core 不和舊的衛星一起執行
fn update_kept_services(ctx: &Context) -> Result<()> {
    if read_stamp(ctx, SERVICES_STAMP) != services_hash(ctx)? {
        ensure_services(ctx)?;
    }
    Ok(())
}

fn read_stamp(ctx: &Context, rel: &str) -> String {
    std::fs::read_to_string(ctx.path(rel))
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// `uran status` 的 LSP 一行；含 C# 時註明會執行 repo 的程式
fn lsp_status(langs: &str) -> String {
    if langs.split(' ').any(|l| l == config::LSP_RUNS_REPO_CODE) {
        format!("agent lsp: {langs} (csharp runs MSBuild on the repo; not for untrusted auto tasks)")
    } else {
        format!("agent lsp: {langs}")
    }
}

fn write_stamp(ctx: &Context, rel: &str, value: &str) -> Result<()> {
    home::write_atomic(&ctx.path(rel), format!("{value}\n").as_bytes())
}

/// 套用變更前刪掉 stamp：中斷時容器可能已用新設定，之後改回原設定也要再重建。刪不掉時失敗 (不套用)：
/// 留著的舊紀錄會讓改回原設定被當成已套用
fn clear_stamp(ctx: &Context, rel: &str) -> Result<()> {
    let p = ctx.path(rel);
    match std::fs::remove_file(&p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Error::io(p.display(), e)),
        _ => Ok(()),
    }
}

/// image 的輸入：內嵌原始碼 ([`assets::image_inputs_hash`]) 與 agent image 的 build arg (`agent.apt_packages`、
/// `agent.npm_min_age_days`、`agent.lsp`、有沒有 SSH 金鑰)。
/// 清單不合法時失敗 (不建置)。
fn build_hash(ctx: &Context) -> Result<String> {
    let cfg = &ctx.cfg;
    let mut buf = assets::image_inputs_hash().into_bytes();
    buf.push(0);
    buf.extend_from_slice(cfg.agent.apt_packages_arg()?.as_bytes());
    buf.push(0);
    buf.extend_from_slice(cfg.agent.npm_min_age_days.to_string().as_bytes());
    buf.push(0);
    buf.extend_from_slice(cfg.agent.lsp_arg()?.as_bytes());
    // WebUI 啟用時才建置 titania：啟用後第一次 `uran start` 要重新建置
    buf.push(0);
    buf.push(u8::from(cfg.web.enabled));
    // 有第一把 SSH 金鑰時才安裝 openssh-client
    buf.push(u8::from(!cfg.ssh.is_empty()));
    // 套件檢查啟用時才建置 cressida
    buf.push(u8::from(cfg.sca.enabled));
    if umbriel(ctx) {
        buf.push(1);
    }
    Ok(assets::sha256_hex(&buf))
}

/// 這台用到的 image：[`BUILD_STAMP`] 涵蓋的
fn own_images(ctx: &Context) -> impl Iterator<Item = &'static str> {
    IMAGES
        .into_iter()
        .chain(ctx.cfg.web.enabled.then_some(TITANIA_IMAGE))
        .chain(ctx.cfg.sca.enabled.then_some(CRESSIDA_IMAGE))
        .chain(umbriel(ctx).then_some(UMBRIEL_IMAGE))
}

/// `uplink`、`outlet` 使用 umbriel 的 image。HTTPS 轉送用到時才另外建置
fn umbriel(ctx: &Context) -> bool {
    crate::uplink::on(&ctx.cfg) || serves_hosts(ctx)
}

/// 提供對外網路給其他主機
fn serves_hosts(ctx: &Context) -> bool {
    crate::uplink::guests(&ctx.cfg).next().is_some()
}

fn ensure_images(ctx: &Context) -> Result<()> {
    let want = build_hash(ctx)?;
    let engine = ctx.engine()?;
    let present = own_images(ctx).all(|i| process::succeeds(engine.cli().args(["image", "inspect", i])));
    if present && read_stamp(ctx, BUILD_STAMP) == want {
        return Ok(());
    }
    eprintln!("[uran] building images (first run or after an update; this can take several minutes)");
    // 建置中斷時下次一定重建
    clear_stamp(ctx, BUILD_STAMP)?;
    clock::checked(ctx, || build_images(ctx)).map_err(|e| match crate::uplink::on(&ctx.cfg) {
        // `uran host egress` 不包含建置
        true => Error::new(format!(
            "{}\nimages are downloaded by this computer itself, not through the computer it follows; building them needs internet access here",
            e.0
        )),
        false => e,
    })?;
    write_stamp(ctx, BUILD_STAMP, &want)
}

/// 建置所有 image：先用固定的 Claude Code 版本，裝不了才改裝 latest
fn build_images(ctx: &Context) -> Result<()> {
    match super::update::pinned(ctx) {
        // 固定的版本可能已從 npm 撤下：改裝 latest，不讓 uran 起不來
        Some(v) if build::run(ctx, Some(&v)).is_ok() => return Ok(()),
        // agent image 裝得了這個版本：失敗的是別的，不能因此換版本
        Some(v) if build::update_claude(ctx, &v).is_ok() => return build::run(ctx, Some(&v)),
        Some(v) => {
            eprintln!("[uran] the build with Claude Code {v} failed; trying the latest version");
            build::run(ctx, None)?;
            // 快取裡的 latest 可能是更早裝的舊版
            build::rebuild_agent(ctx)?;
        }
        None => build::run(ctx, None)?,
    }
    // 裝了 latest：不合目前冷卻期的紀錄也刪掉，之後改回原本的冷卻期時不會退回舊版
    super::update::unpin(&ctx.home)
}

fn hash_files(ctx: &Context, buf: &mut Vec<u8>, files: &[&str]) -> Result<()> {
    let build = ctx.home.build_dir();
    for rel in files {
        let p = build.join(rel);
        buf.extend_from_slice(&std::fs::read(&p).map_err(|e| Error::io(p.display(), e))?);
        buf.push(0);
    }
    Ok(())
}

/// agent 以外的服務設定的 hash，每行一個 (`<名稱> <hash>`)：`release` 為 image 的輸入與 compose (只隨 uran 的版本改變)；
/// `base` 為 workspace 的位置與放在虛擬機的 Agent (oberon 掛載它們；agent 的部分在 compose 變數裡)；`db`、`titania`、`oberon`、`github` 為選用的服務有沒有啟用
/// (`oberon` 另含它的白名單)；`egress`、`portia` 為可單獨套用的服務 ([`apply`]、[`recreate`]) 自己的設定檔。
/// `uplink` 為對外網路經 manager 時的 compose 覆寫；`egress-hosts` 為提供給其他主機的那一組。
/// 分開記錄：只重建有變的，只套用其中一個時，其他還沒套用的變更仍由 `uran start` 套用
fn services_hash(ctx: &Context) -> Result<String> {
    let mut buf = assets::image_inputs_hash().into_bytes();
    hash_files(ctx, &mut buf, &["compose.yml", "compose.podman.yml"])?;
    let mut lines = vec![format!("{RELEASE_LINE} {}", assets::sha256_hex(&buf))];
    let workspace = agent::workspace_path(&ctx.cfg)?;
    let mut base = workspace.as_os_str().as_encoded_bytes().to_vec();
    base.extend_from_slice(crate::vm_files::fingerprint(&crate::vm_files::placement(&ctx.home)?).as_bytes());
    lines.push(format!("base {}", assets::sha256_hex(&base)));
    let enabled = ctx.services();
    for s in [
        Service::Db,
        Service::Titania,
        Service::OberonGithub,
        Service::Oberon,
        Service::Cressida,
    ] {
        let mut buf = vec![u8::from(enabled.contains(&s))];
        if s == Service::Oberon {
            hash_files(ctx, &mut buf, &[assets::ALLOWLIST_OBERON])?;
        }
        lines.push(format!("{} {}", optional_line(s), assets::sha256_hex(&buf)));
    }
    let uplink = crate::uplink::compose(&ctx.cfg)
        .map(|(s, n)| s + &n)
        .unwrap_or_default();
    lines.push(format!("{UPLINK_LINE} {}", assets::sha256_hex(uplink.as_bytes())));
    for s in [Service::Egress, Service::Portia, Service::EgressHosts] {
        lines.push(format!("{} {}", s.name(), service_hash(ctx, s)?));
    }
    Ok(lines.join("\n"))
}

const RELEASE_LINE: &str = "release";
/// 對外的網路換了：連外的服務都要重建
const UPLINK_LINE: &str = "uplink";

/// 服務自己的設定在 [`services_hash`] 的哪一行 (connector 與它的 egress 同一行)
fn optional_line(s: Service) -> &'static str {
    match s {
        Service::EgressOberon => Service::Oberon.name(),
        Service::OberonGithub | Service::EgressGithub => "github",
        Service::EgressCressida => Service::Cressida.name(),
        Service::Outlet => Service::EgressHosts.name(),
        s => s.name(),
    }
}

/// 上次套用的紀錄 (`old`) 與現在 (`want`，[`services_hash`]) 不同的行；有任何一行對不上 (舊版的紀錄、沒有紀錄) 時為 `None`
fn changed_lines<'a>(old: &str, want: &'a str) -> Option<Vec<&'a str>> {
    let name = |l: &'a str| l.split(' ').next().unwrap_or_default();
    let value = |n: &str| old.lines().find_map(|l| l.strip_prefix(n)?.strip_prefix(' '));
    let mut out = Vec::new();
    for l in want.lines() {
        let n = name(l);
        if value(n)? != l.get(n.len() + 1..)? {
            out.push(n);
        }
    }
    Some(out)
}

/// 強制重建時要重建哪些服務。只重建設定改變的：miranda 的設定只隨 uran 的版本改變 (沒有掛載、變數)，
/// 重建它會讓執行中的 agent 暫時沒有 MCP tool (`ENOTFOUND miranda`)
fn to_recreate(changed: Option<&[&str]>, services: &[Service]) -> Vec<Service> {
    let Some(changed) = changed.filter(|c| !c.is_empty() && !c.contains(&RELEASE_LINE)) else {
        return services.to_vec();
    };
    let all = changed.contains(&"base") || changed.contains(&UPLINK_LINE);
    services
        .iter()
        .copied()
        .filter(|s| *s != Service::Miranda && (all || changed.contains(&optional_line(*s))))
        .collect()
}

/// 要 `up` 的服務：改變的 (見 [`to_recreate`]) 與沒在執行的。設定都沒變時照舊全部交給 compose 判斷
fn targets(changed: Option<&[&str]>, services: &[Service], stopped: &[Service]) -> Vec<Service> {
    let recreate = to_recreate(changed, services);
    services
        .iter()
        .copied()
        .filter(|s| recreate.contains(s) || stopped.contains(s))
        .collect()
}

/// agent 以外的服務與上次啟動時的設定不同：下次 [`ensure_services`] 會重建它們
pub(super) fn services_changed(ctx: &Context) -> Result<bool> {
    Ok(read_stamp(ctx, SERVICES_STAMP) != services_hash(ctx)?)
}

/// 同 [`services_changed`]，但不含只影響 db、connector 或 WebUI 自己的：這些會中斷 agent 的對外連線
pub(super) fn shared_services_changed(ctx: &Context) -> Result<bool> {
    let want = services_hash(ctx)?;
    let changed = changed_lines(&read_stamp(ctx, SERVICES_STAMP), &want);
    Ok(changed.is_none_or(|c| {
        c.iter()
            .any(|l| [RELEASE_LINE, "base", UPLINK_LINE, "egress", "portia"].contains(l))
    }))
}

/// image 的輸入與上次建置時不同：下次 [`ensure_images`] 會重建
pub(super) fn images_changed(ctx: &Context) -> Result<bool> {
    Ok(read_stamp(ctx, BUILD_STAMP) != build_hash(ctx)?)
}

/// 測試用：記成 image 與服務已用現在的設定建置、啟動
#[cfg(test)]
pub(super) fn stamp_for_test(ctx: &Context) {
    write_stamp(ctx, SERVICES_STAMP, &services_hash(ctx).unwrap()).unwrap();
    write_stamp(ctx, BUILD_STAMP, &build_hash(ctx).unwrap()).unwrap();
}

/// 可單獨套用的服務 (egress、portia、egress-hosts) 自己的設定檔的 hash
fn service_hash(ctx: &Context, service: Service) -> Result<String> {
    let build = ctx.home.build_dir();
    let mut buf = Vec::new();
    if let Some(files) = egress_files(ctx, service)? {
        match service {
            Service::Egress => hash_files(ctx, &mut buf, &[assets::ALLOWLIST])?,
            _ => buf.push(u8::from(serves_hosts(ctx))),
        }
        for (host, inside) in files {
            buf.extend_from_slice(inside.as_bytes());
            buf.push(0);
            buf.extend_from_slice(&std::fs::read(&host).map_err(|e| Error::io(host.display(), e))?);
            buf.push(0);
        }
        return Ok(assets::sha256_hex(&buf));
    }
    // Portia 的憑證 (單檔 bind mount：換了要重建 portia) 與 agent 信任的 CA
    // 私有 registry 的憑證與 CA (Portia 只在啟動時讀取)
    for f in crate::tls::published(&build)
        .into_iter()
        .chain(assets::registry_files(&build))
    {
        buf.extend_from_slice(f.as_os_str().as_encoded_bytes());
        buf.push(0);
        buf.extend_from_slice(&std::fs::read(&f).unwrap_or_default());
        buf.push(0);
    }
    hash_files(ctx, &mut buf, &[assets::PORTIA])?;
    Ok(assets::sha256_hex(&buf))
}

/// `service` 上次套用的設定檔就是現在的 (沒有紀錄時為 `false`)
fn stamped(ctx: &Context, service: Service) -> Result<bool> {
    let line = format!("{} {}", service.name(), service_hash(ctx, service)?);
    Ok(read_stamp(ctx, SERVICES_STAMP).lines().any(|l| l == line))
}

/// 只套用了 `service` (`hash`：套用前的 [`service_hash`])：stamp 只更新它的那一行。其他行保留舊的，
/// 還沒套用的變更 (其他服務、compose、image) 下次 `uran start` 才會套用；沒有這一行 (舊版的 stamp、還沒啟動過) 時不動
fn stamp_service(ctx: &Context, service: Service, hash: &str) -> Result<()> {
    assets::set_stamp_line(&ctx.home.root, service.name(), hash)
}

/// agent 容器的 hash：image 的輸入、compose、compose 變數 (值的 hash)。使用者層級的 Claude 設定 (`~/.uran/claude/`)
/// 不算在內：容器看得到新內容，不必重建 ([`crate::claude::replace`])；格式不符時仍拒絕 (fail closed)。
fn agent_hash(ctx: &Context) -> Result<String> {
    let mut buf = assets::image_inputs_hash().into_bytes();
    buf.extend_from_slice(ctx.engine()?.env_fingerprint().as_bytes());
    crate::claude::read(&ctx.home)?;
    // 掛進容器的 managed 設定：原地覆寫 (容器看得到新內容)，仍納入 hash，內容改變時一併重建
    hash_files(ctx, &mut buf, &["compose.yml", "compose.podman.yml"])?;
    hash_files(ctx, &mut buf, &assets::AGENT_MOUNTED_FILES)?;
    buf.extend_from_slice(assets::skill_hash().as_bytes());
    buf.extend_from_slice(crate::vm_files::fingerprint(&crate::vm_files::placement(&ctx.home)?).as_bytes());
    Ok(assets::sha256_hex(&buf))
}

/// 掛載配置：一般 agent 容器、「讓 Agent 修改 Claude 設定」生效中的 agent 容器 (Environment 的 `~/.claude/CLAUDE.md`、
/// `settings.json` 可寫)，或編輯容器 (`uran agent --edit-claude`：使用者層級的設定可寫)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Agent,
    AgentEditing,
    Edit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Want {
    Any,
    Ro,
    Rw,
}

const CLAUDE_HOME: &str = "/home/agent/.claude";
const MANAGED_DIR: &str = "/etc/claude-code";
/// oberon 的 mirror (`~/.uran/mirrors`)：agent 唯讀，編輯容器不掛載
const MIRRORS: &str = "/mirrors";
/// oberon-github 的 mirror (`~/.uran/mirrors-github`)：同上
const MIRRORS_GITHUB: &str = "/mirrors-github";
/// 交接的檔案 (`~/.uran/handoff`)：agent 唯讀，編輯容器不掛載
const HANDOFF: &str = super::handoff::MOUNT;
/// 使用者上傳的檔案 (`~/.uran/uploads/<slot>`)：同上
const UPLOADS: &str = super::uploads::MOUNT;
/// 給 agent 的機密檔案 (`~/.uran/secret-files/<slot>`)：同上
const SECRET_FILES: &str = super::env_secret_files::MOUNT;
const ENV_COMPONENTS: &str = "/opt/env";

/// 預期的掛載點與讀寫方式 (`runtime/compose.yml` 的 agent、agent-edit)。
fn expected_mounts(layout: Layout) -> Vec<(String, Want)> {
    let user = if layout == Layout::Edit { Want::Rw } else { Want::Ro };
    // Environment 的 settings.json 與 CLAUDE.md：「讓 Agent 修改」期間可寫
    let env_layer = if layout == Layout::Agent { Want::Ro } else { Want::Rw };
    let mut out = vec![
        ("/workspace".to_string(), Want::Any),
        ("/home/agent".to_string(), Want::Any),
        (CLAUDE_HOME.to_string(), Want::Any),
        ("/opt/uran/hooks".to_string(), Want::Ro),
    ];
    for name in [crate::claude::SETTINGS, crate::claude::MEMORY]
        .into_iter()
        .chain(crate::claude::SUBDIRS)
    {
        let want = if matches!(name, crate::claude::SETTINGS | crate::claude::MEMORY) {
            env_layer
        } else {
            user
        };
        out.push((format!("{CLAUDE_HOME}/{name}"), want));
    }
    for name in ["managed-settings.json", "managed-mcp.json", "CLAUDE.md"] {
        out.push((format!("{MANAGED_DIR}/{name}"), Want::Ro));
    }
    for name in ["CLAUDE.md", "CLAUDE.local.md", ".claude"] {
        out.push((format!("/workspace/{name}"), Want::Ro));
    }
    if layout != Layout::Edit {
        out.push((MIRRORS.to_string(), Want::Ro));
        out.push((MIRRORS_GITHUB.to_string(), Want::Ro));
        out.push((HANDOFF.to_string(), Want::Ro));
        out.push((UPLOADS.to_string(), Want::Ro));
        out.push((SECRET_FILES.to_string(), Want::Ro));
        // 環境元件：只有 env-store 寫入
        out.push((ENV_COMPONENTS.to_string(), Want::Ro));
        // Agent 的 Tool 權限、全域的 CLAUDE.md：主機管理、唯讀
        out.push((crate::claude::AGENTS_MOUNT.to_string(), Want::Ro));
        out.push((crate::claude::GLOBAL_MEMORY_MOUNT.to_string(), Want::Ro));
        // 使用者加入的 plugin (--plugin-dir)：唯讀
        out.push((crate::claude::PLUGINS_MOUNT.to_string(), Want::Ro));
        // 內建的 uran Skill
        out.push((crate::skill::MOUNT.to_string(), Want::Ro));
    }
    out
}

/// mountinfo (`ID 上層 主:次 root 掛載點 選項 …`) 是否符合預期的掛載配置：
/// - 每個預期的掛載點恰好一筆、讀寫方式正確，來源檔案沒有被刪除 (`//deleted`)
/// - `~/.claude` 底下、`/etc/claude-code`、`/mirrors`、`/mirrors-github`、`/handoff`、`/uploads`、`/secrets` 與 `/opt/env` (含本身) 沒有其他掛載點 (編輯容器沒有後六個)
/// - 預期掛載點的上層 (`/`、預期的掛載點本身以外) 不是掛載點
///
/// 主機上的掛載點被換成 symlink 時，掛載會落在 symlink 指向的位置 (例如蓋住 managed-settings)：
/// 預期的掛載點就會缺少、重複或多出上層的掛載，一律拒絕。
/// - 檔案放在虛擬機的 Agent (`placed`)：`/workspace/<Agent>` 可寫，來源是它自己的 volume。少了它 agent 會寫進主機上的
///   空資料夾；主機上的資料夾被換成 symlink 時掛載會落在別處。別處不能掛著 Agent 的 volume
/// - `/cache` 可以沒有 (設定改變而容器還沒重建)；有的話必須是快取的 volume，底下沒有其他掛載點
pub fn check_mounts(
    mountinfo: &str,
    layout: Layout,
    placed: &crate::vm_files::Placement,
) -> std::result::Result<(), String> {
    let mut points: std::collections::HashMap<&str, Vec<(&str, &str)>> = std::collections::HashMap::new();
    for line in mountinfo.lines() {
        let f: Vec<&str> = line.split(' ').collect();
        if f.len() > 5 {
            points.entry(f[4]).or_default().push((f[3], f[5]));
        }
    }
    let mut expected = expected_mounts(layout);
    let mut volumes: Vec<(String, &str)> = Vec::new();
    if layout != Layout::Edit {
        for (agent, p) in placed {
            let point = format!("/workspace/{agent}");
            expected.push((point.clone(), Want::Rw));
            volumes.push((point, &p.volume));
        }
        if points.contains_key(crate::vm_files::CACHE) {
            expected.push((crate::vm_files::CACHE.into(), Want::Rw));
            volumes.push((crate::vm_files::CACHE.into(), crate::vm_files::CACHE_VOLUME));
        }
    }
    let is_expected = |p: &str| expected.iter().any(|(e, _)| e == p);
    for (point, want) in &expected {
        let entries = points.get(point.as_str()).map(Vec::as_slice).unwrap_or_default();
        let [(root, opts)] = entries else {
            return Err(format!("{point}: expected one mount, found {}", entries.len()));
        };
        if root.ends_with("//deleted") {
            return Err(format!("{point}: the mounted file was replaced on the host"));
        }
        let ro = opts.split(',').any(|o| o == "ro");
        match want {
            Want::Ro if !ro => return Err(format!("{point}: must be read-only")),
            Want::Rw if ro => return Err(format!("{point}: must be writable")),
            _ => {}
        }
        if let Some((_, volume)) = volumes.iter().find(|(p, _)| p == point)
            && !crate::vm_files::is_volume_root(root, volume)
        {
            return Err(format!("{point}: not mounted from {volume}"));
        }
        let mut up = std::path::Path::new(point.as_str()).parent();
        while let Some(dir) = up.and_then(std::path::Path::to_str) {
            if dir != "/" && !is_expected(dir) && points.contains_key(dir) {
                return Err(format!("{dir}: unexpected mount above {point}"));
            }
            up = std::path::Path::new(dir).parent();
        }
    }
    // 已經搬走的 volume 還掛著 (容器沒有重建)：agent 會改到舊的那一份
    for (point, entries) in &points {
        if !is_expected(point) && entries.iter().any(|(root, _)| crate::vm_files::is_agent_volume(root)) {
            return Err(format!("{point}: unexpected mount of an agent's files"));
        }
    }
    for point in points.keys() {
        let under = |base: &str| {
            point
                .strip_prefix(base)
                .is_some_and(|r| r.is_empty() || r.starts_with('/'))
        };
        if [
            CLAUDE_HOME,
            MANAGED_DIR,
            MIRRORS,
            MIRRORS_GITHUB,
            HANDOFF,
            UPLOADS,
            SECRET_FILES,
            ENV_COMPONENTS,
            crate::vm_files::CACHE,
        ]
        .iter()
        .any(|b| under(b))
            && !is_expected(point)
        {
            return Err(format!("{point}: unexpected mount"));
        }
    }
    Ok(())
}

/// 容器內 `/etc/claude-code` 的檔案與主機上的來源 (`build/`)：掛載點與它的來源。
/// 「讓 Agent 修改 Claude 設定」生效中時，managed-settings 是允許編輯 `~/.claude/CLAUDE.md` 的版本
fn managed_files(layout: Layout, env: &str) -> [(&'static str, String); 3] {
    let settings = if layout == Layout::AgentEditing {
        assets::MANAGED_SETTINGS_CLAUDE_EDIT
    } else {
        assets::MANAGED_SETTINGS
    };
    [
        (CONTAINER_MANAGED_SETTINGS, settings.to_string()),
        (CONTAINER_MANAGED_MCP, assets::environment_mcp(env)),
        (CONTAINER_MANAGED_MEMORY, assets::MANAGED_MEMORY.to_string()),
    ]
}

const CONTAINER_MANAGED_SETTINGS: &str = "/etc/claude-code/managed-settings.json";
const CONTAINER_MANAGED_MCP: &str = "/etc/claude-code/managed-mcp.json";
const CONTAINER_MANAGED_MEMORY: &str = "/etc/claude-code/CLAUDE.md";

/// `exec` 讀容器內檔案失敗的說明：檔案本身讀不到 (`cat` 的錯誤，例如掛載的檔案在主機上被換掉或刪除)，
/// 與檢查沒做成 (引擎的錯誤、逾時) 分開，都附上實際的錯誤
fn unreadable(why: &str) -> String {
    if why.starts_with("/bin/cat: ") {
        format!("cannot be read inside the container; the file was probably replaced or removed on the host ({why})")
    } else {
        format!("could not be checked, so it is not known whether it is wrong ({why})")
    }
}

/// 容器內讀到的內容 (`Err`：讀不到的原因) 必須與主機上的來源完全相同。
/// 讀不到時 Claude Code 會在沒有 managed 設定 (hook、deny 與 ask 規則) 的狀態下執行，一律拒絕 (fail closed)
pub fn check_managed_file(
    point: &str,
    host: &[u8],
    container: std::result::Result<&[u8], &str>,
) -> std::result::Result<(), String> {
    match container {
        Err(why) => Err(format!("{point}: {}", unreadable(why))),
        Ok(c) if c != host => Err(format!("{point}: differs from the host copy")),
        Ok(_) => Ok(()),
    }
}

/// 執行中的容器的 managed 設定 ([`check_managed_file`])：以容器內的 root 讀取 (同 [`verify_mounts`]，agent 無法
/// 干擾輸出；舊的掛載對 root 一樣讀不到)。不依賴 mountinfo 的 `//deleted` (macOS 的 virtiofs 不會標示)。
/// agent 讀得到由檔案權限保證 (0644，[`assets::write_file`])
pub fn verify_managed_files(ctx: &Context, env: &str, container: &str, layout: Layout) -> Result<()> {
    let engine = ctx.engine()?;
    let build = ctx.home.build_dir();
    for (point, rel) in managed_files(layout, env) {
        let src = build.join(&rel);
        let host = home::open_nofollow(&src).and_then(|mut f| {
            let mut buf = Vec::new();
            std::io::Read::read_to_end(&mut f, &mut buf).map_err(|e| Error::io(src.display(), e))?;
            Ok(buf)
        })?;
        let inside = process::output_bytes_or_reason(
            engine
                .cli()
                .args(["exec", "--user", "0", container, "/bin/cat", "--", point]),
            Duration::from_secs(15),
        );
        check_managed_file(point, &host, inside.as_deref().map_err(String::as_str))
            .map_err(|e| Error::new(format!("{container}: {e}")))?;
    }
    Ok(())
}

/// 掛載配置與 managed 設定 ([`verify_mounts`]、[`verify_managed_files`])。不符時隔一段時間再檢查，每次都不符才算：
/// 主機忙碌時 `exec` 逾時、macOS 的 virtiofs 還沒看到新內容、另一個 uran 正在寫檔都只是暫時的，不為此重建或移除容器。
/// 檢查完之前不讓 session 開始 (fail closed)
fn verify_container(ctx: &Context, env: &str, container: &str, layout: Layout) -> Result<()> {
    persistent(&VERIFY_WAITS, || {
        verify_mounts(ctx, container, layout)?;
        verify_managed_files(ctx, env, container, layout)
    })
}

/// 檢查不符後再檢查之前的等待
const VERIFY_WAITS: [Duration; 3] = if cfg!(test) {
    [Duration::from_millis(1); 3]
} else {
    [Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(4)]
};

/// 成功就回傳；每次等待後都仍失敗時為最後一次的錯誤
fn persistent(waits: &[Duration], check: impl Fn() -> Result<()>) -> Result<()> {
    let mut last = check();
    for w in waits {
        if last.is_ok() {
            break;
        }
        std::thread::sleep(*w);
        last = check();
    }
    last
}

/// 執行中的容器的掛載配置 ([`check_mounts`])。以容器內的 root 讀取 mountinfo：agent (非 root、沒有
/// capability) 無法干擾這個程序的輸出。讀不到時視為不符 (fail closed)。
pub fn verify_mounts(ctx: &Context, container: &str, layout: Layout) -> Result<()> {
    let engine = ctx.engine()?;
    let mountinfo = process::output_bytes_or_reason(
        engine
            .cli()
            .args(["exec", "--user", "0", container, "/bin/cat", "/proc/self/mountinfo"]),
        Duration::from_secs(15),
    )
    .and_then(|out| String::from_utf8(out).map_err(|_| "non UTF-8 output".into()))
    .map_err(|why| Error::new(format!("{container}: the mount table {}", unreadable(&why))))?;
    let placed = crate::vm_files::placement(&ctx.home)?;
    check_mounts(&mountinfo, layout, &placed).map_err(|e| Error::new(format!("{container}: {e}")))
}

/// agent 以外要執行的服務。
fn non_agent(ctx: &Context) -> Vec<Service> {
    ctx.services().into_iter().filter(|s| *s != Service::Agent).collect()
}

pub(super) fn running_services(ctx: &Context) -> Result<Vec<String>> {
    running_in(ctx.engine()?)
}

/// 同 [`running_services`]，只需要容器引擎 (daemon 處理 `uran_info` 時沒有 [`Context`])
pub(super) fn running_in(engine: &crate::engine::Engine) -> Result<Vec<String>> {
    let out = query(super::compose_all_of(engine).args(["ps", "--services", "--status", "running"]))?;
    Ok(out
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect())
}

/// 需要的服務都在執行 (稽核不在時不啟動 agent，fail closed)。
pub fn require_services(ctx: &Context) -> Result<()> {
    let running = running_services(ctx)?;
    let default_locked = super::decoy::check_unlocked(&ctx.home, crate::agents::DEFAULT_ENV).is_err();
    let missing: Vec<&str> = required(ctx.services(), default_locked)
        .into_iter()
        .map(Service::name)
        .filter(|s| !running.iter().any(|r| r == s))
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(Error::new(format!("services not running: {}", missing.join(", "))))
    }
}

/// 必須在執行的服務：誘餌檔鎖住 default 時不含它的 agent 容器 (其他 Environment 照常使用；
/// default 的 session 與 Auto 由 [`ensure_environment`] 以鎖拒絕)
fn required(services: Vec<Service>, default_locked: bool) -> Vec<Service> {
    services
        .into_iter()
        .filter(|s| !(default_locked && *s == Service::Agent))
        .collect()
}

/// [`up`]，成功後記下 stamp；重建前先刪掉 ([`clear_stamp`])
fn up_stamped(ctx: &Context, services: &[Service], force: bool, want: &str) -> Result<()> {
    if force {
        clear_stamp(ctx, SERVICES_STAMP)?;
    }
    up(ctx, services, force)?;
    write_stamp(ctx, SERVICES_STAMP, want)
}

/// 服務與 agent 分開判斷：agent 內有 session 時，其他服務照樣套用新設定 (白名單、Portia、image)，
/// 只有 agent 容器沿用 (重建會中斷 session)。
/// 常駐的 Environment 啟動失敗時繼續其他的，回傳失敗的名稱 (default 失敗時中止)
fn ensure_services(ctx: &Context) -> Result<Vec<String>> {
    check_single_instance(ctx)?;
    check_previous_engine(ctx)?;
    super::vm_files::check_volumes(ctx)?;
    let services = non_agent(ctx);
    let want = services_hash(ctx)?;
    let up_now = running_services(ctx)?;
    let stopped: Vec<Service> = services
        .iter()
        .copied()
        .filter(|s| !up_now.iter().any(|r| r == s.name()))
        .collect();
    let running = stopped.is_empty();
    let old = read_stamp(ctx, SERVICES_STAMP);
    let changed = changed_lines(&old, &want);
    if running && changed.as_deref() == Some(&[RELEASE_LINE]) && daemon::keeps_old_version(ctx)? {
        // 只換了 uran 的版本而仍有回合：core daemon 沿用舊版 (`daemon::restart_if_changed` 會說明)，服務也沿用，
        // 不中斷執行中的 agent 的 MCP 與對外連線。紀錄不更新，回合結束後的 `uran start` 再重建
        eprintln!("[uran] the services keep the old version until the running task or chat turns finish");
    } else if let Some(force) = up_plan(running, old != want) {
        // 只重建改變的，並啟動停止的 (含剛啟用的)
        up_stamped(ctx, &targets(changed.as_deref(), &services, &stopped), force, &want)?;
    }
    // core daemon 不重啟就換設定時，執行中的 agent 容器由它重建 (`web_agents::apply_pending`)：
    // 只有它知道哪些回合正要開始，而且它還以舊的 compose 變數判斷容器是不是最新
    let reloads = daemon::will_reload(ctx);
    let keep = |env: &str| reloads && up_now.contains(&crate::agents::service(env));
    // 誘餌檔鎖住的 default 不啟動 (其他服務與 Environment 照常，require_services 不要求它；
    // default 的 session 與 Auto 在 ensure_environment 拒絕)
    match super::decoy::check_unlocked(&ctx.home, crate::agents::DEFAULT_ENV) {
        Ok(()) if keep(crate::agents::DEFAULT_ENV) => {}
        Ok(()) => ensure_agent_container(ctx, crate::agents::DEFAULT_ENV)?,
        Err(e) => eprintln!("warning: {}", e.0),
    }
    // 常駐的 Environment 一併啟動；已刪除的 Environment 的容器移除
    let always = crate::agents::environment_names(&ctx.cfg.environments)
        .into_iter()
        .skip(1)
        .filter(|env| crate::agents::environment(&ctx.cfg.environments, env).is_some_and(|e| e.lifecycle == "always"))
        .collect();
    let failed = start_each(always, |env| {
        if let Err(e) = super::decoy::check_unlocked(&ctx.home, env) {
            eprintln!("warning: {}", e.0);
            return Ok(());
        }
        if keep(env) {
            return Ok(());
        }
        ensure_agent_container(ctx, env)
    });
    remove_stale_environments(ctx)?;
    require_services(ctx)?;
    Ok(failed)
}

/// 逐一啟動；一個失敗時警告並繼續，回傳失敗的名稱
fn start_each(envs: Vec<String>, start: impl Fn(&str) -> Result<()>) -> Vec<String> {
    envs.into_iter()
        .filter(|env| match start(env) {
            Ok(()) => false,
            Err(e) => {
                eprintln!(
                    "[uran] warning: environment {env}: {}",
                    crate::sanitize::terminal_safe(&e.0)
                );
                true
            }
        })
        .collect()
}

/// 一個 Environment 的 agent 容器 (`default` 為 compose 的 `agent`，其他在 `compose.environments.yml`)：
/// 沒在執行、設定改變或掛載配置不符時建立或重建；仍有這個 Environment 的 session 時沿用 (掛載不符時拒絕)。
/// 同一個 Environment 同時只有一個呼叫端在做：後面的等前面的完成，再重新判斷 (不會重建剛建立好的容器)
pub fn ensure_agent_container(ctx: &Context, env: &str) -> Result<()> {
    let lock = container_lock(env);
    let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
    // 誘餌檔被碰到後鎖住的 Environment：使用者確認前不啟動
    super::decoy::check_unlocked(&ctx.home, env)?;
    prepare_agent_container(ctx, env).map_err(|e| match unavailable(&e.0) {
        Some(_) => e,
        None => Error::new(format!("{NOT_READY}{}", e.0)),
    })
}

/// Environment 的容器要重建，但還有 session 在用：session 結束後就能重建
const IN_USE: &str = "the environment is waiting to be rebuilt: ";
/// Environment 的容器現在起不來 (建立、檢查失敗，或容器引擎沒有回應)
const NOT_READY: &str = "the environment is not ready: ";

/// 容器暫時不能用的原因
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    /// 等執行中的 session 結束
    InUse,
    /// 再試可能就好
    NotReady,
}

/// [`ensure_environment`] 的錯誤是不是暫時的 (排入的回合留著再試)；鎖住、Environment 不存在等要使用者處理的為 `None`
pub fn unavailable(err: &str) -> Option<Unavailable> {
    if err.starts_with(IN_USE) {
        Some(Unavailable::InUse)
    } else if err.starts_with(NOT_READY) {
        Some(Unavailable::NotReady)
    } else {
        None
    }
}

/// [`ensure_agent_container`] (呼叫端持有這個 Environment 的鎖)
fn prepare_agent_container(ctx: &Context, env: &str) -> Result<()> {
    let service = crate::agents::service(env);
    let container = crate::agents::container(env);
    // 「讓 Agent 修改 Claude 設定」的開關改變掛載：狀態不同時重建 (等 session 結束由 daemon 進行)
    let editing = crate::env_claude::editing(&ctx.home, env);
    let layout = if editing { Layout::AgentEditing } else { Layout::Agent };
    let (stamp, want) = env_stamp(ctx, env)?;
    let running = running_services(ctx)?;
    let agent_running = running.contains(&service);
    let changed = read_stamp(ctx, &stamp) != want;
    // 掛載配置不符 (主機上直接編輯了掛載點、掛載點被換掉)、容器內讀不到 managed 設定或內容不同時也重建。
    // 設定改變而沿用容器時 (有 session) 也檢查：新的 session 不可進入沒有 managed 設定的容器
    let broken = agent_running
        .then(|| verify_container(ctx, env, &container, layout).err())
        .flatten();
    let broken_any = broken.is_some();
    if agent_running && !changed && !broken_any {
        ensure_signer(ctx, env, false);
        return Ok(());
    }
    if agent_running {
        wait_for_session(ctx, env);
    }
    let sessions = sessions_in(ctx, env);
    if agent_running && sessions > 0 {
        if let Some(e) = broken {
            audit_broken(ctx, env, &e);
            // 不能讓新的 session 進入設定可能被改過的容器 (fail closed)；既有的 session 由使用者決定
            return Err(Error::new(format!(
                "{IN_USE}the agent container of {env} has unexpected mounts or managed settings ({}); {sessions} session(s) are open, so it is kept. It is recreated when they end",
                e.0
            )));
        }
        eprintln!(
            "[uran] the agent container of {env} needs to be recreated (image, token or settings changed); {sessions} session(s) are open, so it is kept. Exit them and run `uran start` to apply"
        );
        ensure_signer(ctx, env, false);
        return Ok(());
    }
    if let Some(e) = broken {
        audit_broken(ctx, env, &e);
        eprintln!("[uran] recreating the agent container of {env}: {}", e.0);
    }
    clear_stamp(ctx, &stamp)?;
    // 環境元件：Environment 新增、刪除後 volume 的內容跟著設定
    super::env_components::sync(ctx);
    // 掛載點在 agent 可寫的位置：建立容器前再確認一次，建立後以 mountinfo 驗證
    agent::prepare_claude_mountpoints(&ctx.home)?;
    super::vm_files::prepare_mountpoints(&ctx.home, &agent::workspace_path(&ctx.cfg)?)?;
    crate::claude::ensure_environment_memory(&ctx.home, env)?;
    // 單檔掛載的來源要先存在 (不存在時引擎會建立目錄)：合併後的 settings.json 與 MCP Server。
    // 以現在的設定寫：呼叫端的 `cfg` 可能是較早讀的，不可蓋回舊的 MCP Server
    let now = crate::config::Config::load_readonly(&ctx.home)?;
    assets::write_claude_layers(&ctx.home.build_dir(), &now)?;
    let force = up_plan(agent_running, changed || broken_any).unwrap_or(true);
    // 依賴的服務都在執行時不帶它們：compose 會重建它認為改變了的依賴 (miranda、egress)，中斷其他 Environment 的 session
    let deps_running = non_agent(ctx).iter().all(|s| running.iter().any(|r| r == s.name()))
        && (!crate::ssh::enabled(&ctx.cfg, env) || running.contains(&crate::ssh::service(env)));
    let switched = uplink_applied(ctx)?;
    let up = |force: bool| {
        let mut cmd = ctx.compose_all()?;
        cmd.args(up_args(force));
        if deps_running || !switched {
            cmd.arg("--no-deps");
        }
        process::run_timeout(cmd.arg(&service), UP_TIMEOUT)?;
        Ok(verify_container(ctx, env, &container, layout).err())
    };
    // 建立後檢查不符：再重建一次；仍不符就移除 (不留下設定不明的容器)
    let mut bad: Option<Error> = up(force)?;
    if let Some(e) = &bad {
        audit_broken(ctx, env, e);
        eprintln!("[uran] recreating the agent container of {env} once more: {}", e.0);
        // 重建失敗 (逾時、引擎錯誤) 也往下移除：不符的容器不能留著執行
        bad = up(true).unwrap_or_else(Some);
    }
    if let Some(e) = bad {
        audit_broken(ctx, env, &e);
        let _ = process::run_timeout(ctx.compose_all()?.args(["rm", "-s", "-f", &service]), STOP_TIMEOUT);
        return Err(Error::new(format!(
            "{}; the agent container of {env} was removed. Run `uran start` again (a mountpoint under ~/.uran/agent may have been replaced)",
            e.0
        )));
    }
    // 簽章容器隨 agent 容器啟動 (depends_on)
    ensure_signer(ctx, env, true);
    write_stamp(ctx, &stamp, &want)
}

/// 有 SSH 金鑰的 Environment：簽章容器沒在執行，或金鑰與上次載入時不同 (移除最後一把後再加入) 時重建並載入金鑰。
/// 沒在執行而 image 還沒以目前的設定建置時 (加入第一把後還沒 `uran start`，image 沒有 ssh-agent) 不啟動：起不來。
/// `started`：agent 容器剛建立，簽章容器可能也剛啟動 (記憶體沒有金鑰)，一律載入。
/// 不動 agent 容器 (socket 在共用的 volume)。失敗時 agent 照常可用，載入由 daemon 再試，啟動由下一次 `uran start`
fn ensure_signer(ctx: &Context, env: &str, started: bool) {
    if !crate::ssh::enabled(&ctx.cfg, env) {
        return;
    }
    let service = crate::ssh::service(env);
    let (stamp, want) = (signer_stamp(env), super::ssh::stamp(ctx, env));
    let apply = || -> Result<()> {
        let running = running_services(ctx)?.contains(&service);
        if !running && read_stamp(ctx, BUILD_STAMP) != build_hash(ctx)? {
            return Ok(());
        }
        if read_stamp(ctx, &stamp) != want || !running {
            clear_stamp(ctx, &stamp)?;
            process::run_timeout(ctx.compose_all()?.args(up_args(true)).arg(&service), UP_TIMEOUT)?;
            write_stamp(ctx, &stamp, &want)?;
        } else if !started {
            return Ok(());
        }
        super::ssh::load(ctx, env)
    };
    if let Err(e) = apply() {
        eprintln!("[uran] ssh: {}", e.0);
    }
}

fn signer_stamp(env: &str) -> String {
    format!("state/ssh-{env}.stamp")
}

/// `uran ssh add|remove` 已對執行中的簽章容器載入或收回金鑰：更新紀錄，下一個回合不必重建 (會清掉其他 session 正在用的)。
/// `before`：變更前的 [`super::ssh::stamp`]。與紀錄不同時 (例如先前收不回來) 不更新：容器內可能是舊的限定，仍要重建
pub fn signer_changed(ctx: &Context, env: &str, before: &str) -> Result<()> {
    let stamp = signer_stamp(env);
    if read_stamp(ctx, &stamp) == before {
        write_stamp(ctx, &stamp, &super::ssh::stamp(ctx, env))?;
    }
    Ok(())
}

/// 稽核：agent 容器的掛載或 managed 設定不符 (重建、拒絕新 session 或移除容器之前)
fn audit_broken(ctx: &Context, env: &str, e: &Error) {
    if let Ok(a) = crate::audit::Audit::open_host(&ctx.home.root) {
        a.record(
            "agent_container_mismatch",
            serde_json::json!({"environment": env, "reason": e.0}),
        );
    }
}

/// agent image 的 id：重建後不同 (hash 只含建置的輸入，看不出 `--rebuild` 與 `uran update claude`)
fn agent_image_id(ctx: &Context) -> Result<String> {
    let mut cmd = ctx.engine()?.cli();
    cmd.args(["image", "inspect", "--format", "{{.Id}}", AGENT_IMAGE]);
    process::output_within(&mut cmd, Duration::from_secs(15))
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .ok_or_else(|| Error::new("cannot read the agent image; run `uran start`"))
}

/// stamp 的位置與期望值 (設定、image、掛載的開關改變時不同)
fn env_stamp(ctx: &Context, env: &str) -> Result<(String, String)> {
    let stamp = if env == crate::agents::DEFAULT_ENV {
        AGENT_STAMP.to_string()
    } else {
        format!("state/agent-{env}.stamp")
    };
    Ok((stamp, env_hash(ctx, env, &agent_image_id(ctx)?)?))
}

fn env_hash(ctx: &Context, env: &str, image: &str) -> Result<String> {
    let editing = crate::env_claude::editing(&ctx.home, env);
    // 有沒有 SSH 金鑰改變 socket 的掛載
    let ssh = if crate::ssh::enabled(&ctx.cfg, env) {
        "\0ssh"
    } else {
        ""
    };
    // 指到 Portia 的 npm registry 主機 (extra_hosts、NO_PROXY)
    let registries = assets::portia_hosts(&ctx.cfg, env).join(",");
    let hash = agent_hash(ctx)?;
    Ok(assets::sha256_hex(
        format!("{hash}\0{env}\0{editing}{ssh}\0{image}\0{registries}").as_bytes(),
    ))
}

/// 執行中、但設定已改變需要重建的 Environment 容器 (系統頁的「套用」)；查不到 (引擎沒有回應等) 時為錯誤，不當成沒有
pub fn outdated_environments(ctx: &Context) -> Result<Vec<uran_web_proto::admin::OutdatedEnv>> {
    let cfg = crate::config::Config::load_readonly(&ctx.home)?;
    let fresh = super::web::fresh(ctx, cfg.clone());
    let running = running_services(&fresh)?;
    let sessions = agent::live_session_list(&ctx.path(home::STATE));
    let mut out = Vec::new();
    for env in crate::agents::environment_names(&cfg.environments) {
        if !running.contains(&crate::agents::service(&env)) {
            continue;
        }
        let (stamp, want) = env_stamp(&fresh, &env)?;
        if read_stamp(&fresh, &stamp) != want {
            out.push(uran_web_proto::admin::OutdatedEnv {
                sessions: sessions.iter().filter(|s| s.environment == env).count() as u32,
                environment: env,
            });
        }
    }
    Ok(out)
}

/// 沒有持有全域鎖的呼叫端 (系統頁的「套用」、「讓 Agent 修改」的開關) 重建容器：取得全域鎖後再做，不和 `uran start`、
/// `uran agent` 同時重建同一個容器；其他 uran 持有時回錯誤 (之後再試)。
/// 有 session 而沿用舊容器時為 `false` (還沒套用)
pub fn recreate_environment(ctx: &Context, env: &str) -> Result<bool> {
    let _lock = Lock::acquire_at(&ctx.path(lock::START_FILE), "another uran is starting services")?;
    ensure_agent_container(ctx, env)?;
    let (stamp, want) = env_stamp(ctx, env)?;
    Ok(read_stamp(ctx, &stamp) == want)
}

/// `uran agent`、Auto 開始前：這個 Environment 的容器在執行 (閒置停止的會再啟動)
pub fn ensure_environment(ctx: &Context, env: &str) -> Result<()> {
    if crate::agents::environment(&ctx.cfg.environments, env).is_none() {
        return Err(Error::new(format!("no environment {env}")));
    }
    #[cfg(test)]
    if TEST_READY.get() {
        return Ok(());
    }
    #[cfg(test)]
    if let Some(e) = TEST_FAIL.get() {
        return Err(Error::new(e));
    }
    // 開始前後都標記：閒置停止正在停這個容器時等它停完 (之後看到沒在執行而啟動)，之後也不會在 session 登記前停掉它
    mark_used(env);
    let ready = PREPARING.run(env, || ensure_agent_container(ctx, env));
    mark_used(env);
    if ready.is_ok() {
        READY
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(env.to_string(), std::time::Instant::now());
    }
    ready
}

/// 進行中的 [`ensure_environment`] (這個程序內)：容器可能要啟動數分鐘，期間 session 還沒登記
#[derive(Default)]
struct Preparing(std::sync::Mutex<Starts>);

#[derive(Default)]
struct Starts {
    /// 進行中的啟動，各自從什麼時候起算準備中 (重試晚 [`RETRY_QUIET`])
    running: Vec<Instant>,
    /// 各 Environment 連續的失敗 (成功後移除)
    failed: std::collections::BTreeMap<String, Failing>,
}

/// 連續的啟動失敗，每次都在前一次的 [`PREPARE_RETRY`] 內重試
#[derive(Clone, Copy)]
struct Failing {
    first: Instant,
    last: Instant,
}

impl Failing {
    /// `now` 開始的啟動是不是這串失敗的重試
    fn retried_at(self, now: Instant) -> bool {
        now.saturating_duration_since(self.last) < PREPARE_RETRY
    }

    /// `now` 開始的重試從什麼時候起算準備中
    fn counts_from(self, now: Instant) -> Option<Instant> {
        (now.saturating_duration_since(self.first) < RETRY_LIMIT).then(|| now + RETRY_QUIET)
    }
}

static PREPARING: Preparing = Preparing(std::sync::Mutex::new(Starts {
    running: Vec::new(),
    failed: std::collections::BTreeMap::new(),
}));

/// 啟動失敗後多久內再啟動算重試。比任務分派與 Thread 喚醒的重試間隔 (最多 60 秒) 長，又短到使用者修好後再送出的照常算；
/// 稍後喚醒每 5 分鐘重試，但最多 3 次
const PREPARE_RETRY: Duration = Duration::from_secs(90);
/// 重試執行多久後才算準備中：很快又失敗的不算，容器一直起不來時不能因此一直不休眠；
/// 執行得久的多半正在建立容器。加上失敗後 60 秒的重試間隔，仍在 `keep_awake::LINGER` (120 秒) 內，第一次重試接得上
const RETRY_QUIET: Duration = Duration::from_secs(30);
/// 連續失敗多久後，重試一律不算：每次都要很久才失敗 (例如引擎卡住，等到 `compose up` 逾時) 時也要能休眠
const RETRY_LIMIT: Duration = Duration::from_secs(30 * 60);

impl Preparing {
    fn lock(&self) -> std::sync::MutexGuard<'_, Starts> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `now` 時有啟動算準備中
    fn counts(&self, now: Instant) -> bool {
        self.lock().running.iter().any(|from| *from <= now)
    }

    fn run<T>(&self, env: &str, start: impl FnOnce() -> Result<T>) -> Result<T> {
        /// drop 時移除 (panic 也會)
        struct Running<'a>(&'a Preparing, Instant);
        impl Drop for Running<'_> {
            fn drop(&mut self) {
                let mut s = self.0.lock();
                if let Some(i) = s.running.iter().position(|from| *from == self.1) {
                    s.running.swap_remove(i);
                }
            }
        }
        let (failing, running) = {
            let mut s = self.lock();
            let now = Instant::now();
            let failing = s.failed.get(env).copied().filter(|f| f.retried_at(now));
            let from = failing.map_or(Some(now), |f| f.counts_from(now));
            s.running.extend(from);
            (failing, from.map(|from| Running(self, from)))
        };
        let r = start();
        drop(running);
        let mut s = self.lock();
        if r.is_ok() {
            s.failed.remove(env);
        } else {
            let last = Instant::now();
            let first = failing.map_or(last, |f| f.first);
            s.failed.insert(env.to_string(), Failing { first, last });
        }
        r
    }
}

/// 有 Environment 的容器正在為回合啟動 (失敗後的重試見 [`RETRY_QUIET`])
pub fn preparing() -> bool {
    PREPARING.counts(Instant::now())
}

#[cfg(test)]
thread_local! {
    /// 這個測試 thread 的 Environment 一律當成已啟動 (不呼叫容器引擎)
    pub static TEST_READY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// 這個測試 thread 的 Environment 以這個錯誤開始不了
    pub static TEST_FAIL: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

/// 每個 Environment 的 [`ensure_agent_container`] 的鎖 (同一個程序內；CLI 與 daemon 之間以全域鎖互斥)
fn container_lock(env: &str) -> std::sync::Arc<std::sync::Mutex<()>> {
    static LOCKS: std::sync::Mutex<std::collections::BTreeMap<String, std::sync::Arc<std::sync::Mutex<()>>>> =
        std::sync::Mutex::new(std::collections::BTreeMap::new());
    LOCKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(env.to_string())
        .or_default()
        .clone()
}

/// 不讓這個程序同時準備這個 Environment 的容器 (會以較早讀到的設定載入 SSH 金鑰)。準備中時最多等 10 秒
pub fn with_container<T>(env: &str, f: impl FnOnce() -> Result<T>) -> Result<T> {
    use std::sync::TryLockError;
    let lock = container_lock(env);
    for _ in 0..100 {
        match lock.try_lock() {
            Ok(_held) => return f(),
            Err(TryLockError::Poisoned(e)) => {
                let _held = e.into_inner();
                return f();
            }
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    Err(Error::new(format!("environment {env} is starting; try again")))
}

/// [`ensure_environment`] 確認容器可用的時間 (之後呼叫端馬上開始 session)
static READY: std::sync::Mutex<std::collections::BTreeMap<String, std::time::Instant>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// 確認容器可用到 session 登記之間最多等多久
const SESSION_GRACE: Duration = Duration::from_secs(5);

/// 重建執行中的容器之前：剛確認可用、session 還沒登記的回合先讓它登記 (登記後容器沿用，回合不會被中斷)
fn wait_for_session(ctx: &Context, env: &str) {
    let ready = READY.lock().unwrap_or_else(|e| e.into_inner()).get(env).copied();
    while ready.is_some_and(|t| t.elapsed() < SESSION_GRACE) && sessions_in(ctx, env) == 0 {
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Environment 執行中的 session 數
fn sessions_in(ctx: &Context, env: &str) -> usize {
    agent::live_session_list(&ctx.path(home::STATE))
        .iter()
        .filter(|s| s.environment == env)
        .count()
}

/// Environment 最後一次要開始 session 的時間 (daemon 內；`uran agent` 以全域鎖互斥)。
/// 閒置停止在停止容器期間持有這個鎖
static STARTING: std::sync::Mutex<std::collections::BTreeMap<String, std::time::Instant>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

fn mark_used(env: &str) {
    let mut m = STARTING.lock().unwrap_or_else(|e| e.into_inner());
    m.insert(env.to_string(), std::time::Instant::now());
}

/// Environment 的 agent 容器載入了 API key (`ANTHROPIC_API_KEY` 非空)：以容器內的 root 檢查，值不離開容器。
/// 容器的環境變數在建立時決定，agent 改不了；沒在執行、檢查失敗或逾時都視為沒有 (fail closed)。
/// 結果保留 [`KEY_CHECK_TTL`]：WebUI 的待辦與 Auto 每輪不必各自 `exec` (容器重建後最多晚這麼久反映)。
pub fn container_has_api_key(ctx: &Context, env: &str) -> bool {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<KeyCache>> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let now = std::time::Instant::now();
    if let Some(v) = cache.lock().ok().and_then(|c| c.get(env, now)) {
        return v;
    }
    let v = exec_has_api_key(ctx, env);
    if let Ok(mut c) = cache.lock() {
        c.put(env, v, now);
    }
    v
}

const KEY_CHECK_TTL: Duration = Duration::from_secs(30);

/// [`container_has_api_key`] 的快取 (Environment → 檢查時間、結果)
#[derive(Default)]
struct KeyCache(std::collections::HashMap<String, (std::time::Instant, bool)>);

impl KeyCache {
    fn get(&self, env: &str, now: std::time::Instant) -> Option<bool> {
        self.0
            .get(env)
            .filter(|(at, _)| now.saturating_duration_since(*at) < KEY_CHECK_TTL)
            .map(|(_, v)| *v)
    }

    fn put(&mut self, env: &str, v: bool, now: std::time::Instant) {
        self.0.insert(env.to_string(), (now, v));
    }
}

fn exec_has_api_key(ctx: &Context, env: &str) -> bool {
    let Ok(engine) = ctx.engine() else {
        return false;
    };
    let container = crate::agents::container(env);
    process::succeeds_within(
        engine.cli().args([
            "exec",
            "--user",
            "0",
            &container,
            "/bin/sh",
            "-c",
            "test -n \"$ANTHROPIC_API_KEY\"",
        ]),
        Duration::from_secs(15),
    )
}

/// 執行中、沒有載入 API key 的 Environment (警告 D)
pub fn environments_missing_api_key(ctx: &Context) -> Vec<String> {
    let cfg = crate::config::Config::load_readonly(&ctx.home).unwrap_or_else(|_| ctx.cfg.clone());
    let running = running_services(ctx).unwrap_or_default();
    crate::agents::environment_names(&cfg.environments)
        .into_iter()
        .filter(|env| running.contains(&crate::agents::service(env)))
        .filter(|env| !container_has_api_key(ctx, env))
        .collect()
}

/// CLI 的條款風險警告 (A、D：`uran start`、`status`、`auto start`)：停止處理 GitLab 任務時印到 stderr
pub fn warn_terms(ctx: &Context) {
    print_terms_warning(&terms_status(ctx));
}

fn print_terms_warning(st: &crate::terms::Status) {
    if let (true, Some(msg)) = (st.stopped(), st.message()) {
        eprintln!("[uran] warning: {}", crate::sanitize::terminal_safe(&msg));
        if st.level == crate::terms::Level::Blocked {
            eprintln!(
                "[uran] see {}; change it with `uran config set gitlab.trigger_users ...`",
                crate::terms::LEGAL_URL
            );
        }
    }
}

/// 條款風險的警告 (CLI、WebUI 共用)
pub fn terms_status(ctx: &Context) -> crate::terms::Status {
    crate::terms::Status::of(crate::terms::Terms::load(&ctx.home), || {
        environments_missing_api_key(ctx)
    })
}

/// 刪除 Environment 的前提：沒有 session (稽核前先確認，不留下沒發生的刪除)
pub fn check_environment_removable(ctx: &Context, env: &str) -> Result<()> {
    let sessions = agent::live_session_list(&ctx.path(home::STATE))
        .iter()
        .filter(|s| s.environment == env)
        .count();
    if sessions > 0 {
        return Err(Error::new(format!(
            "environment {env} has {sessions} session(s); exit them first"
        )));
    }
    Ok(())
}

/// Environment 的容器是否在執行；確認不了時回錯誤 (fail closed)
pub fn environment_running(ctx: &Context, env: &str) -> Result<bool> {
    let engine = ctx
        .engine()
        .map_err(|e| Error::new(format!("cannot check the container of {env}: {}", e.0)))?;
    let container = crate::agents::container(env);
    Ok(query(engine.cli().args([
        "ps",
        "--filter",
        &format!("name=^{container}$"),
        "--filter",
        "status=running",
        "--format",
        "{{.Names}}",
    ]))
    .map_err(|e| Error::new(format!("cannot check the container of {env}: {}", e.0)))?
    .lines()
    .any(|l| l.trim() == container))
}

/// 刪除 Environment 前移除它的容器：有 session 時拒絕。容器留著的話，它的固定 IP 之後可能分給新的 Environment，
/// 讓它套用新 Environment 的白名單
pub fn remove_environment_container(ctx: &Context, env: &str) -> Result<()> {
    check_environment_removable(ctx, env)?;
    // 確認不了容器在不在就拒絕 (fail closed)：留著的容器會在 slot 重用時套用新 Environment 的白名單
    let engine = ctx
        .engine()
        .map_err(|e| Error::new(format!("cannot check the container of {env}: {}", e.0)))?;
    let container = crate::agents::container(env);
    let exists = query(engine.cli().args([
        "ps",
        "-a",
        "--filter",
        &format!("name=^{container}$"),
        "--format",
        "{{.Names}}",
    ]))
    .map_err(|e| Error::new(format!("cannot check the container of {env}: {}", e.0)))?
    .lines()
    .any(|l| l.trim() == container);
    if exists {
        process::run_timeout(engine.cli().args(["rm", "-f", &container]), STOP_TIMEOUT)?;
    }
    if crate::ssh::enabled(&ctx.cfg, env) {
        super::ssh::remove_container(ctx, env)?;
    }
    Ok(())
}

/// 已刪除的 Environment 留下的容器 (compose 的服務名稱為 `agent-env-*`，設定中沒有的)：移除
fn remove_stale_environments(ctx: &Context) -> Result<()> {
    let out = query(ctx.engine()?.cli().args([
        "ps",
        "-a",
        "--filter",
        "label=com.docker.compose.project=uran",
        "--format",
        r#"{{.Label "com.docker.compose.service"}}"#,
    ]))?;
    let names = crate::agents::environment_names(&ctx.cfg.environments);
    for svc in out.lines().map(str::trim) {
        let Some(env) = svc.strip_prefix("agent-env-") else {
            continue;
        };
        if names.iter().any(|n| n == env) || !crate::agents::valid_name(env) {
            continue;
        }
        let sessions = agent::live_session_list(&ctx.path(home::STATE))
            .iter()
            .filter(|s| s.environment == env)
            .count();
        if sessions > 0 {
            eprintln!("[uran] environment {env} was removed but has {sessions} session(s); its container is kept");
            continue;
        }
        let _ = process::run(ctx.engine()?.cli().args(["rm", "-f", &crate::agents::container(env)]));
    }
    // 移除不了時服務照常啟動，daemon 之後再試
    if let Err(e) = super::ssh::remove_unused(ctx) {
        eprintln!("[uran] ssh: {}", e.0);
    }
    Ok(())
}

/// 閒置的 Environment 容器停止 (daemon 每分鐘)：`lifecycle = "idle"`、沒有 session、閒置超過 `idle_minutes`。
/// `last_used` 記著每個 Environment 最後一次有 session 的時間 (daemon 的記憶體)
pub fn stop_idle_environments(ctx: &Context, last_used: &mut std::collections::HashMap<String, std::time::Instant>) {
    let cfg = match crate::config::Config::load_readonly(&ctx.home) {
        Ok(c) => c,
        Err(_) => return,
    };
    let Ok(running) = running_services(ctx) else { return };
    let now = std::time::Instant::now();
    for env in crate::agents::environment_names(&cfg.environments) {
        let Some(e) = crate::agents::environment(&cfg.environments, &env) else {
            continue;
        };
        let svc = crate::agents::service(&env);
        if !running.contains(&svc) {
            last_used.remove(&env);
            continue;
        }
        let used = last_used.entry(env.clone()).or_insert(now);
        if in_use(ctx, &env, e) {
            *used = now;
            continue;
        }
        let idle = Duration::from_secs(u64::from(e.idle_minutes) * 60);
        if e.lifecycle != "idle" || now.duration_since(*used) < idle {
            continue;
        }
        let stopped = stop_if_idle(ctx, &env, idle, || stop_service(ctx, &svc));
        if stopped {
            dlog!("environment {env}: stopped after {} idle minutes", e.idle_minutes);
            last_used.remove(&env);
        }
    }
}

/// 停止一個服務，最多 [`STOP_TIMEOUT`] (呼叫端持有全域鎖)；失敗時寫 log，下一輪再試
fn stop_service(ctx: &Context, svc: &str) -> bool {
    ctx.compose_all()
        .and_then(|mut cmd| process::run_timeout(cmd.args(["stop", svc]), STOP_TIMEOUT))
        .inspect_err(|e| dlog!("{svc}: {}", crate::sanitize::terminal_safe(&e.0)))
        .is_ok()
}

/// 停止前在鎖內重查 (前面的檢查之後、停其他容器的期間可能有 session 開始)：全域鎖擋 `uran agent`
/// (在鎖內登記 session；有人持有時這輪不停)，[`STARTING`] 擋 daemon 的回合。回傳是否已停止
fn stop_if_idle(ctx: &Context, env: &str, idle: Duration, stop: impl FnOnce() -> bool) -> bool {
    let Ok(_lock) = Lock::acquire_at(&ctx.path(lock::START_FILE), "another uran is starting services") else {
        return false;
    };
    let starting = STARTING.lock().unwrap_or_else(|e| e.into_inner());
    if starting.get(env).is_some_and(|t| t.elapsed() < idle) {
        return false;
    }
    let Ok(cfg) = crate::config::Config::load_readonly(&ctx.home) else {
        return false;
    };
    match crate::agents::environment(&cfg.environments, env) {
        Some(e) if e.lifecycle == "idle" && !in_use(ctx, env, e) => stop(),
        _ => false,
    }
}

/// Environment 是否在使用中 (閒置停止不算它)：有 session、遠端控制、永久轉送、執行中的暫時轉送 (daemon 的記憶體) 或
/// `uran forward` (停止容器會讓轉送與 agent 起的 dev server 一起失效)
fn in_use(ctx: &Context, env: &str, e: &crate::agents::EnvironmentConfig) -> bool {
    let state = ctx.path(home::STATE);
    !e.forwards.is_empty()
        || agent::live_session_list(&state).iter().any(|s| s.environment == env)
        || super::remote::uses(env)
        || super::web_agents::forwarded_environments().iter().any(|f| f == env)
        || super::forward::running(&state, env)
        || super::host_agents::servers::uses(&ctx.home, env)
}

/// 是否要 `compose up`，以及是否強制重建 (`Some(force)`)：
/// - 執行中且設定沒變：不動 (`None`)
/// - 設定或 image 改變 (stamp 不同)：強制重建。單檔 bind mount 換了 inode、image 換了，compose 都不會自行重建；
///   `uran stop` 保留容器與 stamp，停止期間改了設定也在這裡重建
/// - 已停止 (`uran stop`) 且設定沒變：沿用舊容器啟動
/// - 執行中但需要重建 (掛載配置不符)：以 `changed` 傳入，強制重建
fn up_plan(running: bool, changed: bool) -> Option<bool> {
    (!running || changed).then_some(changed)
}

/// 改用另一個引擎前：舊引擎上仍有這個資料目錄的容器時拒絕 (之後 `uran stop`、`uran down` 都管不到它們，
/// 而它們帶著憑證)。舊引擎不能用時不擋
pub fn check_engine_change(ctx: &Context, new: config::EnginePref) -> Result<()> {
    if new == ctx.cfg.engine {
        return Ok(());
    }
    let Ok(old) = ctx.engine() else { return Ok(()) };
    let new = match new {
        config::EnginePref::Podman => Kind::Podman,
        config::EnginePref::Docker => Kind::Docker,
        config::EnginePref::Auto => super::detect_engine(&ctx.home, new, super::probe_engine).unwrap_or(old.kind),
    };
    engine_change(old.kind, new, &super::home_id(&ctx.home), || home_labels(old))
}

/// [`check_engine_change`] 的判斷；`labels` 為舊引擎上 uran 容器的標籤
fn engine_change(old: Kind, new: Kind, ours: &str, labels: impl FnOnce() -> Result<Vec<String>>) -> Result<()> {
    if old == new || !labels()?.iter().any(|l| l == ours) {
        return Ok(());
    }
    Err(Error::new(format!(
        "{} still has the containers of uran, which `uran down` cannot reach after the change; run `uran down` first",
        old.program()
    )))
}

/// 啟動服務前：這次的引擎與上次的不同 (手動改了設定、WebUI 改了 `engine`、`auto` 時上次的引擎不能用) 而上次的引擎
/// 還有 uran 的容器時拒絕。上次的引擎沒有回應時只警告 (它的容器也沒在執行)。通過後記下這次的引擎
fn check_previous_engine(ctx: &Context) -> Result<()> {
    let now = ctx.engine()?.kind;
    if let Some(old) = super::last_engine(&ctx.home).filter(|k| *k != now) {
        let labels = home_labels(&crate::engine::Engine::new(old, &ctx.home.build_dir()));
        if let Some(warning) = previous_engine(old, now, &super::home_id(&ctx.home), labels)? {
            eprintln!("[uran] warning: {warning}");
        }
    }
    write_stamp(ctx, super::ENGINE_FILE, now.program())
}

/// [`check_previous_engine`] 的判斷；回傳警告
fn previous_engine(old: Kind, new: Kind, ours: &str, labels: Result<Vec<String>>) -> Result<Option<String>> {
    let (old, new) = (old.program(), new.program());
    match labels {
        Ok(l) if l.iter().any(|l| l == ours) => Err(Error::new(format!(
            "uran was started on {old}, which still has its containers, but {new} is used now; \
             make {old} usable again (and `engine` auto or {old}) and run `uran down` before switching to {new}"
        ))),
        Ok(_) => Ok(None),
        Err(_) => Ok(Some(format!(
            "uran was started on {old}, which does not answer; using {new} from now on. \
             When {old} runs again, remove the old containers there with `{old} compose -p uran down`"
        ))),
    }
}

/// 引擎上 uran 容器 (含已停止的) 的 `io.uran.home` 標籤
fn home_labels(engine: &crate::engine::Engine) -> Result<Vec<String>> {
    let out = query(engine.cli().args([
        "ps",
        "-a",
        "--filter",
        "label=com.docker.compose.project=uran",
        "--format",
        r#"{{.Label "io.uran.home"}}"#,
    ]))?;
    Ok(out.lines().map(|l| l.trim().to_string()).collect())
}

/// 同一個容器引擎上的服務必須屬於這個資料目錄 (標籤 `io.uran.home`)；否則兩邊會互相覆蓋白名單。
fn check_single_instance(ctx: &Context) -> Result<()> {
    let ours = super::home_id(&ctx.home);
    let other = home_labels(ctx.engine()?)?
        .into_iter()
        .find(|l| !l.is_empty() && *l != ours && l != "_");
    match other {
        Some(id) => Err(Error::new(format!(
            "this container engine already runs uran for another data directory ({id}); run `uran down` there first"
        ))),
        None => Ok(()),
    }
}

/// `compose up -d --no-build`：image 只來自內嵌原始碼的建置；egress 等 audit 健康才啟動 (compose 的 depends_on)。
/// `recreate`：服務已在執行但設定或 image 改變，強制重建。只動指定的服務與它們的依賴；
/// 沒有服務依賴 agent，所以不指定 agent 時 agent 不會被重建。
/// 失敗時 (例如舊版留下的已停止容器重新啟動失敗) 以 `--force-recreate` 重建一次再判斷。
fn up(ctx: &Context, services: &[Service], recreate: bool) -> Result<()> {
    let run = |force: bool| -> Result<()> {
        let mut cmd = ctx.compose_all()?;
        cmd.args(up_args(force));
        cmd.args(services.iter().map(|s| s.name()));
        process::run(&mut cmd)
    };
    // 只停用了服務時沒有要啟動的 (不帶名稱的 `up` 會啟動全部)
    if services.is_empty() {
        return remove_disabled(ctx);
    }
    if let Err(e) = run(recreate) {
        if recreate {
            return Err(e);
        }
        eprintln!("[uran] {}; recreating the containers and retrying once", e.0);
        run(true)?;
    }
    remove_disabled(ctx)?;
    for s in [Service::Egress, Service::EgressHosts] {
        if services.contains(&s) {
            verify_egress(ctx, s)?;
        }
    }
    Ok(())
}

/// 停用的服務不留在執行中：titania 記憶體中仍有舊的密碼雜湊與 TLS 私鑰，connector 的 egress 仍有對外路由
fn remove_disabled(ctx: &Context) -> Result<()> {
    let enabled = ctx.services();
    let disabled: Vec<&str> = [
        Service::Db,
        Service::Titania,
        Service::Oberon,
        Service::EgressOberon,
        Service::OberonGithub,
        Service::EgressGithub,
        Service::Cressida,
        Service::EgressCressida,
        Service::Uplink,
        Service::Outlet,
        Service::EgressHosts,
    ]
    .into_iter()
    .filter(|s| !enabled.contains(s))
    .map(Service::name)
    .collect();
    if disabled.is_empty() {
        return Ok(());
    }
    process::run(ctx.compose_all()?.args(["rm", "-s", "-f"]).args(disabled))
}

fn up_args(force: bool) -> &'static [&'static str] {
    if force {
        &["up", "-d", "--no-build", "--force-recreate"]
    } else {
        &["up", "-d", "--no-build"]
    }
}

/// egress 讀取的設定檔 (主機上 `build/` 的路徑, 容器內的路徑)：`access.conf` 與 `config/egress/` 的每個白名單
/// (Environment 的、全域的 `_global.txt` 與 `host:port` 的 `ports.conf`)。`access.conf` 是單檔 bind mount：以 rename 換掉後容器仍看到舊檔，
/// 比對不符時只能重建；`config/egress/` 是目錄掛載，rename 換掉的新檔容器看得到 (可以熱載)。
/// `egress-hosts` 有自己的一組；其他服務為 `None`
fn egress_files(ctx: &Context, service: Service) -> Result<Option<Vec<(std::path::PathBuf, String)>>> {
    let (access, dir) = match service {
        Service::Egress => (assets::EGRESS_ACCESS, assets::EGRESS_ENV_DIR),
        Service::EgressHosts => (assets::HOSTS_ACCESS, assets::HOSTS_ENV_DIR),
        _ => return Ok(None),
    };
    let build = ctx.home.build_dir();
    let mut out = vec![(build.join(access), "/etc/squid/access.conf".to_string())];
    let dir = build.join(dir);
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .map_err(|e| Error::io(dir.display(), e))?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.ends_with(".txt") || n.ends_with(".conf"))
        .collect();
    names.sort();
    for n in names {
        out.push((dir.join(&n), format!("/etc/squid/env/{n}")));
    }
    Ok(Some(out))
}

/// `sha256sum` 的輸出與預期 (容器內路徑, hash) 完全相同 (缺一個、多一個或不同都是不符)
fn sha256sum_matches(out: &str, want: &[(String, String)]) -> bool {
    let mut got: Vec<(String, String)> = out
        .lines()
        .filter_map(|l| {
            let (hash, path) = l.split_once("  ")?;
            Some((path.to_string(), hash.to_string()))
        })
        .collect();
    let mut want = want.to_vec();
    got.sort();
    want.sort();
    !want.is_empty() && got == want
}

fn container_id(ctx: &Context, service: Service) -> Result<String> {
    let id = query(ctx.compose_all()?.args(["ps", "-q", service.name()]))?;
    let id = id.lines().next().unwrap_or_default().trim().to_string();
    if id.is_empty() {
        return Err(Error::new(format!("{} is not running", service.name())));
    }
    Ok(id)
}

/// 容器內看到的設定檔與 `build/` 的相同
fn egress_sees_files(ctx: &Context, service: Service, id: &str) -> Result<bool> {
    egress_sees(ctx, id, &egress_files(ctx, service)?.unwrap_or_default())
}

/// 容器內的這些檔案 (主機路徑, 容器內路徑) 與主機的相同
fn egress_sees(ctx: &Context, id: &str, files: &[(std::path::PathBuf, String)]) -> Result<bool> {
    let mut want = Vec::new();
    for (host, inside) in files {
        let data = std::fs::read(host).map_err(|e| Error::io(host.display(), e))?;
        want.push((inside.clone(), assets::sha256_hex(&data)));
    }
    let mut cmd = ctx.engine()?.cli();
    cmd.args(["exec", id, "sha256sum"]).args(want.iter().map(|(p, _)| p));
    // 容器內缺檔時 sha256sum 失敗：視為不符 (重建)
    let out = process::output_within(&mut cmd, Duration::from_secs(10)).unwrap_or_default();
    Ok(sha256sum_matches(&out, &want))
}

/// 容器內的白名單與放行規則必須與 `build/` 的相同 (單檔 bind mount 在 rename 後可能還看到舊檔)。
fn verify_egress(ctx: &Context, service: Service) -> Result<()> {
    if egress_sees_files(ctx, service, &container_id(ctx, service)?)? {
        Ok(())
    } else {
        Err(Error::new(format!(
            "{} did not pick up the allowlist; run `uran down` and `uran start`",
            service.name()
        )))
    }
}

/// Squid 在 cache log (容器的 stderr) 印的重新載入標記：開始 (`Reconfiguring Squid Cache`) 與重新開始接受連線
/// (`Accepting HTTP Socket connections`；重新載入期間 listen 的 port 關閉，新的連線不會以舊規則放行)
const RECONFIGURING: &str = "Reconfiguring Squid Cache";
const ACCEPTING: &str = "Accepting HTTP Socket connections";

/// log 中 (開始, 接受連線) 的次數
fn reconfigure_marks(log: &str) -> (usize, usize) {
    log.lines().fold((0, 0), |(r, a), l| {
        (
            r + usize::from(l.contains(RECONFIGURING)),
            a + usize::from(l.contains(ACCEPTING)),
        )
    })
}

/// 送出 SIGHUP 後兩個標記都多了：重新載入完成 (失敗時 Squid 結束，不會印出接受連線)
fn reconfigured(before: (usize, usize), after: (usize, usize)) -> bool {
    after.0 > before.0 && after.1 > before.1
}

/// 熱載 egress 的步驟 (測試以假的實作驗證失敗時的處理)
trait EgressReload {
    /// 容器內的 `access.conf` 與 `build/` 的相同 (單檔掛載：不同時等待也看不到新檔)
    fn access_matches(&self) -> Result<bool>;
    /// 容器看得到 `build/` 的新檔案
    fn sees_files(&self) -> Result<bool>;
    /// 目前 log 中的標記次數
    fn marks(&self) -> Result<(usize, usize)>;
    /// 對 Squid (容器的 PID 1) 送 SIGHUP
    fn hangup(&self) -> Result<()>;
    /// 重建容器 (fail closed 的退路)；回傳是否已重建
    fn recreate(&self) -> Result<bool>;
    fn wait(&self);
}

/// 等待容器看到新檔案、等待 Squid 確認重新載入的輪詢次數 (間隔見 [`EgressReload::wait`])
const RELOAD_POLLS: usize = 30;
/// 輪詢的間隔 (等待新檔案最多 [`RELOAD_POLLS`] × 200 ms = 6 秒；`docs/architecture.md`)
const RELOAD_POLL_INTERVAL: Duration = Duration::from_millis(200);
/// 讀 egress log 的時間與位元組上限 (引擎卡住時不無限等待)
const RELOAD_LOG_TIMEOUT: Duration = Duration::from_secs(10);
const RELOAD_LOG_MAX: usize = 4 * 1024 * 1024;

/// 熱載：`access.conf` 相同 → 容器看到新檔案 → SIGHUP → 等 Squid 確認重新載入完成。任何一步失敗或逾時都改為重建
/// (`access.conf` 不同時不等待，直接重建)
/// (重建會切斷既有連線，但保證新的白名單生效)；重建也失敗時回報錯誤 (不回報成功)
fn reload_or_recreate(r: &dyn EgressReload) -> Result<bool> {
    match hot_reload(r) {
        Ok(()) => Ok(true),
        Err(why) => {
            eprintln!("[uran] egress hot reload failed ({}); recreating egress", why.0);
            if r.recreate()? {
                Ok(true)
            } else {
                Err(Error::new("egress could not be reloaded or recreated"))
            }
        }
    }
}

fn hot_reload(r: &dyn EgressReload) -> Result<()> {
    if !r.access_matches()? {
        return Err(Error::new(
            "access.conf changed (a single-file mount does not see the new file)",
        ));
    }
    // 目錄掛載的白名單：rename 換掉的新檔可能稍後才看得到 (virtiofs 快取)，輪詢等待
    let mut seen = false;
    for _ in 0..RELOAD_POLLS {
        if r.sees_files()? {
            seen = true;
            break;
        }
        r.wait();
    }
    if !seen {
        return Err(Error::new("the container does not see the new allowlist"));
    }
    let before = r.marks()?;
    r.hangup()?;
    for _ in 0..RELOAD_POLLS {
        r.wait();
        if reconfigured(before, r.marks()?) {
            // 送出 SIGHUP 後才換的檔案 (同時的另一個變更) 由它自己的熱載處理；這裡再確認一次內容
            return if r.sees_files()? {
                Ok(())
            } else {
                Err(Error::new("the allowlist changed during the reload"))
            };
        }
    }
    Err(Error::new("squid did not confirm the reload"))
}

/// 實際的容器引擎
struct Engine<'a> {
    ctx: &'a Context,
    service: Service,
    id: String,
    /// 讀 log 的起點 (epoch 秒)：送出 SIGHUP 前 60 秒 (容許主機與 VM 的時鐘差)；前後以次數比較
    since: String,
}

impl EgressReload for Engine<'_> {
    fn access_matches(&self) -> Result<bool> {
        let files = egress_files(self.ctx, self.service)?.unwrap_or_default();
        egress_sees(self.ctx, &self.id, files.get(..1).unwrap_or_default())
    }

    fn sees_files(&self) -> Result<bool> {
        egress_sees_files(self.ctx, self.service, &self.id)
    }

    fn marks(&self) -> Result<(usize, usize)> {
        // 只讀 cache log (容器的 stderr)：access log 在 stdout，內容含 agent 的請求，不計入
        let mut cmd = self.ctx.engine()?.cli();
        cmd.args(["logs", "--since", &self.since, &self.id]);
        let err = process::capture_stderr(&mut cmd, RELOAD_LOG_TIMEOUT, RELOAD_LOG_MAX)
            .ok_or_else(|| Error::new("reading the egress log failed"))?;
        Ok(reconfigure_marks(&String::from_utf8_lossy(&err)))
    }

    fn hangup(&self) -> Result<()> {
        // squid 以 -N 執行 (PID 1、沒有 pid 檔，`squid -k reconfigure` 不能用)；exec 與 squid 同為 squid 使用者
        process::run_timeout(
            self.ctx.engine()?.cli().args(["exec", &self.id, "kill", "-HUP", "1"]),
            Duration::from_secs(10),
        )
    }

    fn recreate(&self) -> Result<bool> {
        recreate(self.ctx, self.service)
    }

    fn wait(&self) {
        std::thread::sleep(RELOAD_POLL_INTERVAL);
    }
}

/// Portia 啟動時讀取的憑證：HTTPS 的名稱跟著上游，私有 registry 的憑證寫到 build 目錄。
/// 缺少 registry 的憑證時照樣重建：Portia 拒絕啟動 (fail closed)，不沿用舊的白名單
fn prepare_portia(ctx: &Context) -> Result<()> {
    crate::tls::ensure(&ctx.home, &crate::registry::host_names(&ctx.cfg.package.upstreams))?;
    assets::write_registry_credentials(&ctx.home, &ctx.cfg).map(|_| ())
}

/// 更新 uran 之後、還沒 `uran start` 時不重建 Portia：舊的 image 不一定認得新的設定，會起不來而讓所有安裝失敗
fn portia_matches_release(ctx: &Context) -> Result<()> {
    let old = read_stamp(ctx, SERVICES_STAMP);
    let want = services_hash(ctx)?;
    let release = |s: &str| s.lines().find(|l| l.starts_with(RELEASE_LINE)).map(str::to_string);
    if release(&old).is_some_and(|r| Some(r) != release(&want))
        && running_services(ctx)?.iter().any(|s| s == Service::Portia.name())
    {
        return Err(Error::new(
            "uran was updated since its services started, so the package proxy still uses the previous settings; run `uran start` to apply this change",
        ));
    }
    Ok(())
}

/// 白名單改變後套用到執行中的服務；未執行時不動作，回傳是否已套用。
/// egress：熱載 (Squid 重新讀取白名單，既有連線不中斷)，失敗時重建；portia：自己的設定檔改變時才重建
/// (Portia 只在啟動時讀設定；重建會中斷所有 Environment 的下載)。
/// 其他主機用的 egress-hosts 以同一份白名單放行：有變時一起套用
pub fn apply(ctx: &Context, service: Service) -> Result<bool> {
    let applied = apply_one(ctx, service);
    // 前一個失敗時照樣套用：其他主機的也要收回
    if service != Service::EgressHosts && serves_hosts(ctx) && !stamped(ctx, Service::EgressHosts)? {
        apply_one(ctx, Service::EgressHosts)?;
    }
    applied
}

/// 執行中的服務的對外網路與現在的設定相同 (沒有紀錄時不判斷)。不同時要等 `uran start` 一起重建：
/// 只重建其中一個會接到還沒有出口的網路，所以在那之前只原地重啟 ([`recreate`])
fn uplink_applied(ctx: &Context) -> Result<bool> {
    let line = |s: &str| {
        s.lines()
            .find(|l| l.split(' ').next() == Some(UPLINK_LINE))
            .map(str::to_string)
    };
    let old = line(&read_stamp(ctx, SERVICES_STAMP));
    Ok(old.is_none() || old == line(&services_hash(ctx)?))
}

fn apply_one(ctx: &Context, service: Service) -> Result<bool> {
    let squid = [Service::Egress, Service::EgressHosts].contains(&service);
    if service == Service::Portia {
        portia_matches_release(ctx)?;
        prepare_portia(ctx)?;
    }
    if !squid && !stamped(ctx, service)? {
        return recreate(ctx, service);
    }
    if squid {
        // 熱載中斷時 Squid 可能已用新的白名單 (同 `recreate`)
        stamp_service(ctx, service, "pending")?;
    }
    if !running_services(ctx)?.iter().any(|s| s == service.name()) {
        return Ok(false);
    }
    if !squid {
        return Ok(true);
    }
    let hash = service_hash(ctx, service)?;
    let since = (time::now_ms() / 1000 - 60).to_string();
    let engine = Engine {
        ctx,
        service,
        id: container_id(ctx, service)?,
        since,
    };
    let applied = reload_or_recreate(&engine)?;
    stamp_service(ctx, service, &hash)?;
    Ok(applied)
}

/// 重建 egress 或 portia (設定檔改變後)；未執行時不動作，回傳是否已重建。
pub fn recreate(ctx: &Context, service: Service) -> Result<bool> {
    if service == Service::Portia {
        portia_matches_release(ctx)?;
    }
    // 重建中斷時服務可能已用新設定，引擎沒有回應時容器之後自行重啟也會讀到：先讓紀錄失效 (寫不進去時不重建)，
    // 之後改回原設定 (收回白名單) 也會再重建
    stamp_service(ctx, service, "pending")?;
    if !running_services(ctx)?.iter().any(|s| s == service.name()) {
        return Ok(false);
    }
    let hash = service_hash(ctx, service)?;
    if uplink_applied(ctx)? {
        process::run_timeout(
            ctx.compose_all()?
                .args(["up", "-d", "--no-build", "--no-deps", "--force-recreate"])
                .arg(service.name()),
            UP_TIMEOUT,
        )?;
    } else {
        // 重新啟動也會重新掛載設定檔：收回的白名單立即生效，網路不變
        let id = container_id(ctx, service)?;
        process::run_timeout(ctx.engine()?.cli().args(["restart", &id]), UP_TIMEOUT)?;
    }
    if service != Service::Portia {
        verify_egress(ctx, service)?;
    }
    stamp_service(ctx, service, &hash)?;
    Ok(true)
}

/// 開啟加密時，刪掉只有執行中的容器與 ssh 需要的明文 (下次 `uran start` 再寫)
pub(super) fn remove_plain(ctx: &Context) -> Result<()> {
    if !crate::vault::on(&ctx.home) {
        return Ok(());
    }
    super::env_secret_files::remove_plain(&ctx.home)?;
    let build = ctx.home.build_dir();
    let mut gone = vec![
        build.join(crate::tls::BUILD_DIR).join("portia.key"),
        ctx.path(super::host_link::FILES_DIR),
    ];
    for u in ctx.cfg.package.upstreams.private() {
        gone.push(build.join(assets::REGISTRY_DIR).join(&u.name));
    }
    gone.iter().try_for_each(|p| assets::remove_tree(p))
}

/// `uran stop`：停止 core daemon 與所有容器，容器保留 (下次 `uran start` 沿用；設定改變時重建)。
/// 有 agent session (含編輯容器) 時拒絕。
pub fn stop(ctx: &Context) -> Result<()> {
    let _lock = Lock::wait_at(&ctx.path(lock::START_FILE), "another uran is starting services", 900)?;
    require_no_sessions(&ctx.path(home::STATE), "")?;
    daemon::stop(ctx)?;
    process::run(ctx.compose_all()?.arg("stop"))?;
    remove_plain(ctx)?;
    println!("uran stopped (containers kept; `uran start` resumes them, `uran down` removes them)");
    Ok(())
}

/// `uran down`：停止並移除所有容器與網路 (image、volume、workspace 與設定保留)。有 agent session 時拒絕 (會被中斷)。
pub fn down(ctx: &Context) -> Result<()> {
    let _lock = Lock::wait_at(&ctx.path(lock::START_FILE), "another uran is starting services", 900)?;
    require_no_sessions(&ctx.path(home::STATE), "")?;
    daemon::stop(ctx)?;
    // --remove-orphans：舊版留下的 job 與 egress-job 容器 (agent 現在也是 compose 管理的服務)
    process::run(ctx.compose_all()?.args(["down", "--remove-orphans"]))?;
    remove_plain(ctx)?;
    let _ = std::fs::remove_file(ctx.path(SERVICES_STAMP));
    let _ = std::fs::remove_file(ctx.path(AGENT_STAMP));
    // 下次重新偵測引擎；上次啟動在另一個引擎時保留紀錄 (它的容器還在)
    if super::last_engine(&ctx.home) == Some(ctx.engine()?.kind) {
        let _ = std::fs::remove_file(ctx.path(super::ENGINE_FILE));
    }
    match agent::workspace_path(&ctx.cfg) {
        Ok(ws) => println!(
            "uran stopped and containers removed (volumes and {} kept)",
            ws.display()
        ),
        Err(_) => println!("uran stopped and containers removed (volumes and the workspace kept)"),
    }
    Ok(())
}

pub fn status(ctx: &Context) -> Result<()> {
    process::run(ctx.compose_all()?.args(["ps", "-a"]))?;
    println!("\nagent sessions: {}", agent::live_sessions(&ctx.path(home::STATE)));
    let created = agent_image_created(ctx);
    let version = created.and_then(|_| installed_claude_code(ctx));
    println!("{}", image_status(created, &time::Clock::now(), version.as_deref()));
    // 檢查通過才輸出 (只有 [a-z0-9+.-] 與空白)
    if let Ok(pkgs) = ctx.cfg.agent.apt_packages_arg()
        && !pkgs.is_empty()
    {
        println!("agent apt packages: {pkgs}");
    }
    println!("{}", cooldown_status(ctx.cfg.agent.npm_min_age_days));
    // 檢查通過才輸出 (固定的語言名稱)
    if let Ok(langs) = ctx.cfg.agent.lsp_arg()
        && !langs.is_empty()
    {
        println!("{}", lsp_status(&langs));
    }
    if ctx.cfg.agent.telemetry {
        println!("claude code telemetry: on (agent.telemetry; usage data is sent to Anthropic)");
    }
    // 使用者層級的 Claude 設定：來源與唯讀掛載是否仍有效 (每個執行中的 Environment)
    let claude_dir = crate::claude::dir(&ctx.home);
    let mounts = if created.is_none() {
        String::new()
    } else {
        let running = running_services(ctx).unwrap_or_default();
        let checked: Vec<(String, Layout, Result<()>)> = crate::agents::environment_names(&ctx.cfg.environments)
            .into_iter()
            .filter(|env| running.contains(&crate::agents::service(env)))
            .map(|env| {
                let layout = if crate::env_claude::editing(&ctx.home, &env) {
                    Layout::AgentEditing
                } else {
                    Layout::Agent
                };
                let r = verify_mounts(ctx, &crate::agents::container(&env), layout);
                (env, layout, r)
            })
            .collect();
        mounts_status(&checked)
    };
    println!(
        "claude settings: {} (`uran config edit claude|claude-settings`, `uran agent --edit-claude`){mounts}",
        claude_dir.display()
    );
    let terms = terms_status(ctx);
    println!(
        "claude auth: {} ({} can trigger GitLab tasks)",
        if terms.terms.auth == crate::terms::Auth::ApiKey {
            "api key"
        } else {
            "subscription (oauth)"
        },
        terms.terms.people.len()
    );
    print_terms_warning(&terms);
    let running = daemon::running(ctx);
    match &running {
        Ok(Some(pid)) => {
            let outdated = daemon::outdated(ctx)
                .map(|why| format!("; {why} since it started: run `uran start` to apply"))
                .unwrap_or_default();
            println!("core daemon: running (pid {pid}){outdated}");
        }
        Ok(None) => println!("core daemon: not running (uran start)"),
        Err(_) => println!("core daemon: starting"),
    }
    if let Ok(pid) = running
        && let Some(line) = super::web::status_line(ctx, pid)
    {
        println!("{line}");
    }
    if let Ok(store) = crate::tasks::Store::open(&ctx.home) {
        for line in waiting_status(&store) {
            println!("{line}");
        }
    }
    let gitlab = &ctx.cfg.gitlab;
    if gitlab.enabled && !crate::agents::any_tasks(&ctx.cfg.agents) {
        println!(
            "gitlab polling: off (no agent has the task queue on{}); GitLab tools still work",
            task_queue_hint(&ctx.cfg.agents)
        );
    } else if gitlab.enabled {
        println!(
            "{}",
            poll_status(
                std::fs::read_to_string(ctx.path(super::oberon::POLL_FILE))
                    .ok()
                    .as_deref(),
                &time::Clock::now(),
                gitlab.poll_interval,
            )
        );
    }
    if gitlab.enabled {
        let token = crate::secrets::is_set(&ctx.home, "gitlab-bot-token").unwrap_or(false);
        let off: Vec<&str> = gitlab
            .allow
            .entries()
            .iter()
            .filter(|(_, on)| !on)
            .map(|(k, _)| *k)
            .collect();
        println!(
            "gitlab: enabled ({}; {} projects, {} groups; label mr{} issue{}; off: {}{}){}",
            gitlab.url,
            gitlab.projects.len(),
            gitlab.groups.len(),
            label_note(&gitlab.mr.label),
            label_note(&gitlab.issue.label),
            if off.is_empty() {
                "none".to_string()
            } else {
                off.join(", ")
            },
            if gitlab.state_labels {
                "; agent:: state labels"
            } else {
                ""
            },
            if token {
                ""
            } else {
                "; gitlab-bot-token is not set, oberon does not start"
            }
        );
        println!("{}", comments_status(&gitlab.comment_visibility));
        if let Some(line) = auto_approval_status(&gitlab.approval) {
            println!("{line}");
        }
    } else if let Some(p) = &ctx.cfg.pending_migration {
        println!(
            "gitlab: disabled until the settings migration {} {} is confirmed (uran config migrate)",
            p.id, p.name
        );
    } else {
        println!("gitlab: disabled");
    }
    println!("{}", github_status(&ctx.home, &ctx.cfg));
    Ok(())
}

/// `uran status` 的 GitHub connector
fn github_status(home: &crate::home::Home, cfg: &crate::config::Config) -> String {
    let g = &cfg.github;
    if !g.enabled {
        return "github: disabled".into();
    }
    let off: Vec<&str> = [
        ("clone", g.allow.clone),
        ("push", g.allow.push),
        ("create_pr", g.allow.create_pr),
    ]
    .into_iter()
    .filter(|(_, on)| !on)
    .map(|(k, _)| k)
    .collect();
    format!(
        "github: enabled (App {}; {} repos, {} owners; public repositories: {}; off: {}){}",
        g.app_id,
        g.repos.len(),
        g.owners.len(),
        g.public_repos,
        if off.is_empty() { "none".into() } else { off.join(", ") },
        if crate::github::ready(home, cfg) {
            ""
        } else {
            "; github-app-key is not set, oberon-github does not start"
        }
    )
}

/// `uran status` 等使用者處理的項目 (不論 GitLab 是否啟用)：agent 的提問、待核准 (含保留中的大 MR)
fn waiting_status(store: &crate::tasks::Store) -> Vec<String> {
    let questions = store.open_questions().map_or(0, |q| q.len());
    let approvals = store.approvals(false).map_or(0, |a| a.len());
    [
        (
            questions,
            "question(s) from agents wait for your answer (uran task questions)",
        ),
        (approvals, "approval(s) wait for your decision (uran approval list)"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| format!("tasks: {n} {what}"))
    .collect()
}

/// 打開任務佇列的指令：`--modes` 是整個取代，所以列出該 Agent 現有的模式加上 `tasks` (以第一個 Agent 為例)
fn task_queue_hint(agents: &std::collections::BTreeMap<String, crate::agents::AgentEntry>) -> String {
    agents.iter().next().map_or_else(String::new, |(name, a)| {
        let mut modes = a.modes.clone();
        modes.push(crate::agents::MODE_TASKS.to_string());
        format!(
            "; for {name}: uran agent {name} --modes {} (--modes replaces the whole list)",
            modes.join(",")
        )
    })
}

/// `uran logs` 的 compose 服務：指定的一個，或所有要啟動的服務與每個 Environment 的 agent 容器
/// (default 的 `agent` 已在 [`Context::services`] 內)。指定的 Environment 不在設定中時拒絕
pub fn log_services(ctx: &Context, source: Option<&crate::cli::LogSource>) -> Result<Vec<String>> {
    use crate::cli::LogSource;
    match source {
        Some(LogSource::Service(s)) => Ok(vec![s.name().to_string()]),
        Some(LogSource::Environment(env)) => {
            if crate::agents::environment(&ctx.cfg.environments, env).is_none() {
                return Err(Error::new(format!("no environment {env}")));
            }
            Ok(vec![crate::agents::service(env)])
        }
        Some(LogSource::Daemon | LogSource::Tasks) => Err(Error::new("not a container log")),
        None => {
            let mut out: Vec<String> = ctx.services().into_iter().map(|s| s.name().to_string()).collect();
            for env in crate::agents::environment_names(&ctx.cfg.environments) {
                let svc = crate::agents::service(&env);
                if !out.contains(&svc) {
                    out.push(svc);
                }
            }
            Ok(out)
        }
    }
}

pub fn logs(ctx: &Context, follow: bool, source: Option<crate::cli::LogSource>) -> Result<()> {
    let services = log_services(ctx, source.as_ref())?;
    let mut cmd = ctx.compose_all()?;
    // 時間以主機時區顯示 (容器的 log 為 UTC)
    cmd.args(["logs", "--timestamps"]);
    if follow {
        cmd.arg("-f");
    }
    cmd.args(services);
    // log 內容來自容器 (agent 可控制)：清除終端機控制序列、bidi 與零寬字元後才輸出
    process::run_terminal_safe_with(&mut cmd, |w| {
        Box::new(super::monitor::LocalTimeLines::new(w, crate::time::display_offset()))
    })
}

#[cfg(test)]
pub(super) mod tests {
    use std::cell::{Cell, RefCell};

    /// 假的 egress：每一步的結果可設定，記錄呼叫
    #[derive(Default)]
    struct Fake {
        /// 容器內的 `access.conf` 不同 (Environment 增減)
        stale_access: bool,
        /// 容器看不到新檔案
        stale_files: bool,
        hangup_fails: bool,
        /// SIGHUP 後 Squid 印出的標記 (開始, 接受連線)
        after_hup: (usize, usize),
        /// 重建的結果 (`None`：失敗)
        recreate: Option<bool>,
        hup: Cell<bool>,
        recreated: Cell<bool>,
        log: RefCell<Vec<&'static str>>,
    }

    impl EgressReload for Fake {
        fn access_matches(&self) -> Result<bool> {
            self.log.borrow_mut().push("access");
            Ok(!self.stale_access)
        }
        fn sees_files(&self) -> Result<bool> {
            self.log.borrow_mut().push("files");
            Ok(!self.stale_files)
        }
        fn marks(&self) -> Result<(usize, usize)> {
            Ok(if self.hup.get() { self.after_hup } else { (2, 3) })
        }
        fn hangup(&self) -> Result<()> {
            self.log.borrow_mut().push("hup");
            if self.hangup_fails {
                return Err(Error::new("exec failed"));
            }
            self.hup.set(true);
            Ok(())
        }
        fn recreate(&self) -> Result<bool> {
            self.log.borrow_mut().push("recreate");
            self.recreated.set(true);
            self.recreate.ok_or_else(|| Error::new("up failed"))
        }
        fn wait(&self) {}
    }

    /// 熱載：容器看到新檔案、Squid 確認重新載入 (開始與接受連線都多了) 才算成功，不重建
    #[test]
    fn egress_hot_reload_succeeds_only_when_squid_confirms() {
        let ok = Fake {
            after_hup: (3, 4),
            ..Default::default()
        };
        assert!(reload_or_recreate(&ok).unwrap());
        assert!(!ok.recreated.get());
        assert_eq!(ok.log.borrow().as_slice(), ["access", "files", "hup", "files"]);
    }

    /// 繞過：熱載的任何一步失敗都不能回報成功卻沿用舊的白名單 (移除的網域仍放行)：一律改為重建；
    /// 重建也失敗時是錯誤
    #[test]
    fn egress_hot_reload_failures_fall_back_to_recreate() {
        let cases = [
            // 容器看不到新檔案 (virtiofs 快取)：輪詢後不送 SIGHUP
            Fake {
                stale_files: true,
                after_hup: (3, 4),
                ..Default::default()
            },
            // access.conf 不同 (單檔掛載)：不輪詢、不送 SIGHUP
            Fake {
                stale_access: true,
                after_hup: (3, 4),
                ..Default::default()
            },
            // exec 失敗
            Fake {
                hangup_fails: true,
                after_hup: (3, 4),
                ..Default::default()
            },
            // 只開始、沒有重新接受連線 (設定錯誤時 Squid 結束)
            Fake {
                after_hup: (3, 3),
                ..Default::default()
            },
            // 沒有任何標記 (訊號沒送到、log 格式不同)
            Fake {
                after_hup: (2, 3),
                ..Default::default()
            },
        ];
        for (i, f) in cases.into_iter().enumerate() {
            let f = Fake {
                recreate: Some(true),
                ..f
            };
            assert!(reload_or_recreate(&f).unwrap(), "case {i}");
            assert!(f.recreated.get(), "case {i}: recreated");
            if i == 0 {
                assert!(!f.log.borrow().contains(&"hup"), "no SIGHUP when the files are stale");
                let polls = f.log.borrow().iter().filter(|s| **s == "files").count();
                assert_eq!(polls, RELOAD_POLLS);
                // 文件寫的「最多等 6 秒」
                assert_eq!(RELOAD_POLL_INTERVAL * RELOAD_POLLS as u32, Duration::from_secs(6));
            }
            if i == 1 {
                assert_eq!(
                    f.log.borrow().as_slice(),
                    ["access", "recreate"],
                    "recreated without polling"
                );
            }
            // 重建失敗、或服務已不在 (沒有重建)：錯誤
            for recreate in [None, Some(false)] {
                let g = Fake {
                    stale_access: f.stale_access,
                    stale_files: f.stale_files,
                    hangup_fails: f.hangup_fails,
                    after_hup: f.after_hup,
                    recreate,
                    ..Default::default()
                };
                assert!(reload_or_recreate(&g).is_err(), "case {i} {recreate:?}");
            }
        }
    }

    #[test]
    fn squid_reconfigure_marks_are_counted() {
        let log = "2026/12/10 kid1| Reconfiguring Squid Cache (version 6.13)...\n\
                   1765400000.000 0 10.231.0.10 TCP_DENIED/403 3900 CONNECT example.com:443 - HIER_NONE/- text/html\n\
                   2026/12/10 kid1| Accepting HTTP Socket connections at conn5 local=[::]:3128 remote=[::] FD 12 flags=9\n";
        assert_eq!(reconfigure_marks(log), (1, 1));
        assert!(reconfigured((0, 1), (1, 2)));
        assert!(!reconfigured((1, 2), (2, 2)), "started but not accepting");
        assert!(!reconfigured((1, 2), (1, 3)), "accepting without a reconfigure");
    }

    /// 容器內的 hash 要與每個檔案完全相同：少一個、多一個、不同、格式不對都是不符
    #[test]
    fn egress_file_hashes_must_all_match() {
        let want = vec![
            ("/etc/squid/access.conf".to_string(), "aa".to_string()),
            ("/etc/squid/env/_global.txt".to_string(), "bb".to_string()),
        ];
        assert!(sha256sum_matches(
            "bb  /etc/squid/env/_global.txt\naa  /etc/squid/access.conf\n",
            &want
        ));
        for bad in [
            "aa  /etc/squid/access.conf\n",
            "aa  /etc/squid/access.conf\ncc  /etc/squid/env/_global.txt\n",
            "aa  /etc/squid/access.conf\nbb  /etc/squid/env/_global.txt\nbb  /etc/squid/env/x.txt\n",
            "aa /etc/squid/access.conf\nbb /etc/squid/env/_global.txt\n",
            "",
        ] {
            assert!(!sha256sum_matches(bad, &want), "{bad:?}");
        }
        assert!(!sha256sum_matches("", &[]), "nothing to compare is not a match");
    }

    /// 容器內的 managed 設定：讀不到 (rename 換掉、刪除)、被截斷、內容不同時一律拒絕
    #[test]
    fn managed_files_must_match_the_host() {
        let p = "/etc/claude-code/managed-settings.json";
        let host = br#"{"hooks":{}}"#;
        assert!(check_managed_file(p, host, Ok(host)).is_ok());
        // 讀不到 (virtiofs 上 rename 後的舊掛載、檔案被刪除、exec 失敗或逾時)
        let replaced = "/bin/cat: /etc/claude-code/managed-settings.json: Stale file handle";
        let e = check_managed_file(p, host, Err(replaced)).unwrap_err();
        assert!(
            e.contains("replaced or removed") && e.contains("Stale file handle"),
            "{e}"
        );
        // 檢查沒做成：不說檔案被換掉，但一樣拒絕
        for why in ["timed out after 15s", "Error response from daemon: x: /bin/cat: y"] {
            let e = check_managed_file(p, host, Err(why)).unwrap_err();
            assert!(
                e.contains("could not be checked") && e.contains(why) && !e.contains("replaced"),
                "{e}"
            );
        }
        // 寫一半 (截斷)、空檔、多出內容、大小寫或空白不同
        for bad in [
            &b""[..],
            &host[..5],
            br#"{"hooks":{}} "#,
            br#"{"Hooks":{}}"#,
            br#"{"hooks":{}}
"#,
        ] {
            assert!(
                check_managed_file(p, host, Ok(bad)).unwrap_err().contains("differs"),
                "{bad:?}"
            );
        }
    }

    /// 檢查的掛載點與來源：「讓 Agent 修改 Claude 設定」生效中時比對允許編輯的版本
    #[test]
    fn managed_files_follow_the_layout() {
        let files = |l, env| managed_files(l, env).map(|(p, rel)| format!("{p} {rel}"));
        assert_eq!(
            files(Layout::Agent, "web"),
            [
                "/etc/claude-code/managed-settings.json config/managed-settings.json",
                "/etc/claude-code/managed-mcp.json claude/web/managed-mcp.json",
                "/etc/claude-code/CLAUDE.md workspace/CLAUDE.md",
            ]
        );
        let editing = files(Layout::AgentEditing, "default");
        assert!(
            editing[0].ends_with(assets::MANAGED_SETTINGS_CLAUDE_EDIT),
            "{editing:?}"
        );
        assert!(editing[1].ends_with(" claude/default/managed-mcp.json"), "{editing:?}");
    }

    use super::*;

    /// `uran logs`：無參數時含每個 Environment 的 agent 容器；指定的 Environment 要存在
    #[test]
    fn logs_include_environment_containers() {
        use crate::cli::LogSource;
        let tmp = tempfile::tempdir().unwrap();
        let home = home::Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::default();
        cfg.environments.insert(
            "web".into(),
            crate::agents::EnvironmentConfig {
                slot: 1,
                ..Default::default()
            },
        );
        let ctx = Context::for_test(home, cfg);
        let all = log_services(&ctx, None).unwrap();
        assert!(
            all.contains(&"agent".to_string()) && all.contains(&"agent-env-web".to_string()),
            "{all:?}"
        );
        assert_eq!(all.iter().filter(|s| *s == "agent").count(), 1);
        assert_eq!(
            log_services(&ctx, Some(&LogSource::Environment("web".into()))).unwrap(),
            ["agent-env-web"]
        );
        assert!(log_services(&ctx, Some(&LogSource::Environment("api".into()))).is_err());
        assert_eq!(
            log_services(&ctx, Some(&LogSource::Service(Service::Egress))).unwrap(),
            ["egress"]
        );
    }

    /// 閒置停止：session、永久轉送、暫時轉送都算使用中
    #[test]
    fn temporary_forwards_keep_an_environment_in_use() {
        let e = crate::agents::EnvironmentConfig::default();
        let (_t, ctx) = idle_ctx();
        assert!(!in_use(&ctx, "idle-a", &e));
        let permanent = crate::agents::EnvironmentConfig {
            forwards: vec![3000.into()],
            ..Default::default()
        };
        assert!(in_use(&ctx, "idle-a", &permanent));
        let state = ctx.path(home::STATE);
        let session = idle_session(&state, "idle-a");
        assert!(in_use(&ctx, "idle-a", &e));
        assert!(!in_use(&ctx, "idle-b", &e));
        std::fs::remove_file(session).unwrap();
        // `uran forward` 的紀錄：內容是 Environment (空的為 default)；程序已不在的不算 (並清除)
        std::fs::create_dir_all(state.join("forwards")).unwrap();
        std::fs::write(state.join("forwards/4194300"), "").unwrap();
        assert!(!in_use(&ctx, "default", &e));
        assert!(!state.join("forwards/4194300").exists());
        std::fs::write(state.join("forwards").join(std::process::id().to_string()), "").unwrap();
        assert!(in_use(&ctx, "default", &e));
        assert!(!in_use(&ctx, "idle-a", &e));
        std::fs::write(state.join("forwards").join(std::process::id().to_string()), "idle-a").unwrap();
        assert!(in_use(&ctx, "idle-a", &e));
        assert!(!in_use(&ctx, "default", &e) && !in_use(&ctx, "idle-b", &e));
    }

    /// Environment `idle-a`、`idle-b` (lifecycle 預設 idle)
    fn idle_ctx() -> (tempfile::TempDir, Context) {
        let tmp = tempfile::tempdir().unwrap();
        let home = home::Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::default();
        for (slot, n) in [(1, "idle-a"), (2, "idle-b")] {
            cfg.environments.insert(
                n.into(),
                crate::agents::EnvironmentConfig {
                    slot,
                    ..Default::default()
                },
            );
        }
        cfg.save(&home).unwrap();
        (tmp, Context::for_test(home, cfg))
    }

    fn idle_session(state: &Path, env: &str) -> std::path::PathBuf {
        let label = agent::session_label(agent::SessionKind::Chat, "a", "0123456789abcdef", env, None);
        agent::Session::record(state, std::process::id(), &label).unwrap()
    }

    /// 停止前在鎖內重查：檢查之後才開始的 session、正要開始的回合 (容器已確認、session 還沒登記)、
    /// 有人持有全域鎖 (`uran agent` 正在開始)、改成 always 時都不停
    #[test]
    fn idle_stop_rechecks_under_the_lock() {
        let (_t, ctx) = idle_ctx();
        let idle = Duration::from_secs(300);
        let stops = |env: &str| {
            let mut called = false;
            let r = stop_if_idle(&ctx, env, idle, || {
                called = true;
                true
            });
            assert_eq!(r, called, "{env}");
            r
        };
        assert!(stops("idle-a"));
        let session = idle_session(&ctx.path(home::STATE), "idle-a");
        assert!(!stops("idle-a"));
        std::fs::remove_file(session).unwrap();
        {
            let _held = Lock::acquire_at(&ctx.path(lock::START_FILE), "busy").unwrap();
            assert!(!stops("idle-a"));
        }
        // 測試沒有容器引擎：開始失敗也留下標記
        assert!(ensure_environment(&ctx, "idle-b").is_err());
        assert!(!stops("idle-b"));
        let mut cfg = ctx.cfg.clone();
        cfg.environments.get_mut("idle-a").unwrap().lifecycle = "always".into();
        cfg.save(&ctx.home).unwrap();
        assert!(!stops("idle-a"));
        assert!(!stops("missing"));
    }

    /// 誘餌檔鎖住 default：不再要求它的 agent 容器 (其他 Environment 的 session 與 Auto 仍可啟動)，其他服務照常要求；
    /// default 與別的 Environment 被鎖住、鎖檔壞掉時，鎖住的 Environment 都由 check_unlocked 拒絕
    #[test]
    fn a_locked_default_does_not_block_other_environments() {
        let t = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&t.path().join("u")).unwrap();
        let cfg = crate::config::Config::default();
        let all = crate::commands::services_for(&home, &cfg);
        assert!(all.contains(&Service::Agent));
        assert_eq!(required(all.clone(), false), all);
        let locked = required(all.clone(), true);
        assert!(!locked.contains(&Service::Agent));
        assert_eq!(locked.len(), all.len() - 1, "only the default agent is dropped");
        super::super::decoy::lock(&home, crate::agents::DEFAULT_ENV, "/opt/backup/.env", &["open".into()]).unwrap();
        assert!(super::super::decoy::check_unlocked(&home, crate::agents::DEFAULT_ENV).is_err());
        assert!(super::super::decoy::check_unlocked(&home, "web").is_ok());
        // 鎖檔壞掉：全部拒絕 (fail closed)
        std::fs::write(home.path(crate::home::STATE).join(super::super::decoy::LOCK_FILE), b"[").unwrap();
        assert!(super::super::decoy::check_unlocked(&home, "web").is_err());
    }
    use crate::config::Config;
    use crate::engine::{Engine, Kind};

    /// 2026-11-21T08:22:03Z：20778 天 × 86400 + 30123 秒 (days_from_civil(2026, 11, 21) = 20778，獨立驗算)
    const CREATED: i64 = 1_795_249_323_000;

    #[test]
    fn image_created_is_parsed_from_both_engines() {
        assert_eq!(crate::time::days_from_civil(2026, 11, 21), 20_778);
        assert_eq!(CREATED, (20_778 * 86_400 + 30_123) * 1000);
        for raw in [
            // Docker：`{{json .Created}}` 為字串
            "\"2026-11-21T08:22:03.000000000Z\"\n",
            "\"2026-11-21T08:22:03Z\"",
            // Podman：time.Time 的 JSON (RFC 3339Nano，可能帶本地位移)
            "\"2026-11-21T16:22:03.000000000+08:00\"",
            "2026-11-21T08:22:03Z",
            // Go 的 time.String()
            "2026-11-21 08:22:03 +0000 UTC",
            "2026-11-21 16:22:03.000 +0800 CST",
            "2026-11-21 03:22:03 -0500",
        ] {
            assert_eq!(parse_image_created(raw), Some(CREATED), "{raw:?}");
        }
        assert_eq!(parse_image_created("\"2026-11-21T08:22:03.5Z\""), Some(CREATED + 500));
        for bad in [
            "",
            "\"\"",
            "null",
            "<no value>",
            "2026-11-21",
            "2026-11-21 08:22:03",
            "2026-11-21 08:22:03 +00:00 UTC",
            "2026-11-21 08:22:03 +0000 UTC extra",
            "2026-11-21 08:22:03 +0０0",
            "2026-13-21T08:22:03Z",
            "\"2026-11-21T08:22:03Z",
        ] {
            assert_eq!(parse_image_created(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn stale_days_boundaries() {
        let day = DAY_MS;
        // 剛好 7 天：不提醒；多 1 秒 (或 1 ms)：提醒，天數無條件捨去
        assert_eq!(stale_days(CREATED, CREATED + 7 * day, 7), None);
        assert_eq!(stale_days(CREATED, CREATED + 7 * day + 1000, 7), Some(7));
        assert_eq!(stale_days(CREATED, CREATED + 7 * day + 1, 7), Some(7));
        assert_eq!(stale_days(CREATED, CREATED + 8 * day, 7), Some(8));
        assert_eq!(stale_days(CREATED, CREATED + 8 * day + day - 1, 7), Some(8));
        // 1 天、365 天的邊界
        assert_eq!(stale_days(CREATED, CREATED + day, 1), None);
        assert_eq!(stale_days(CREATED, CREATED + day + 1000, 1), Some(1));
        assert_eq!(stale_days(CREATED, CREATED + 365 * day, 365), None);
        assert_eq!(stale_days(CREATED, CREATED + 365 * day + 1000, 365), Some(365));
        // 0 為不提醒
        assert_eq!(stale_days(CREATED, CREATED + 1000 * day, 0), None);
        // 時鐘偏差：建置時間在未來
        assert_eq!(stale_days(CREATED, CREATED - 1000, 7), None);
        assert_eq!(stale_days(CREATED, CREATED - 30 * day, 7), None);
        // 極端值不 panic
        assert_eq!(stale_days(i64::MAX, i64::MIN, 7), None);
        assert_eq!(stale_days(i64::MIN, i64::MAX, 7), None);
        assert_eq!(stale_days(0, i64::MAX, 365), Some(i64::MAX / day));
    }

    #[test]
    fn image_contents_are_validated() {
        assert_eq!(
            parse_image_contents("2.1.353\n1764633600\n"),
            Some(("2.1.353".into(), 1_764_633_600_000))
        );
        for bad in [
            "",
            "2.1.353",
            "2.1.353\n",
            "latest\n1",
            "2.1.353\n-1",
            "2.1.353\n1\n2",
            "2.1.353\n99999999999999999999",
        ] {
            assert_eq!(parse_image_contents(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn stale_message_and_status_line() {
        assert_eq!(
            stale_message(8, Some("2.1.318")),
            "Agent 的系統套件或 Chromium 已安裝 8 天 (Claude Code 2.1.318)；執行 `uran start --rebuild` 取得最新版"
        );
        assert!(stale_message(8, None).contains("(Claude Code 版本不明)"));
        // 主機時區 +0800：08:22 UTC 是 16:22
        let clock = |now| time::Clock {
            now_ms: now,
            offset_s: 8 * 3600,
            utc: false,
        };
        let now = CREATED + 8 * DAY_MS + 5000;
        assert_eq!(
            image_status(Some(CREATED), &clock(now), Some("2.1.318")),
            "agent image: built 2026-11-21 16:22 (8 days ago); Claude Code 2.1.318"
        );
        assert_eq!(
            image_status(Some(CREATED), &clock(now), None),
            "agent image: built 2026-11-21 16:22 (8 days ago); Claude Code unknown (agent container not running)"
        );
        // 時鐘偏差 (建置時間在未來)
        assert!(image_status(Some(CREATED), &clock(CREATED - DAY_MS), None).contains("(in 24 h)"));
        assert_eq!(
            image_status(None, &clock(now), None),
            "agent image: not built (uran start)"
        );
        let utc = time::Clock {
            now_ms: now,
            offset_s: 0,
            utc: true,
        };
        assert!(image_status(Some(CREATED), &utc, None).contains("built 2026-11-21 08:22 UTC (8 days ago)"));
    }

    /// 容器內的版本檔只接受 x.y.z (agent 可影響容器內的程序，輸出不直接印到終端機)
    #[test]
    fn installed_version_is_strict() {
        for ok in ["2.1.318", "0.0.0", "10.20.30"] {
            assert!(valid_version(ok), "{ok}");
        }
        for bad in [
            "",
            "latest",
            "2.1",
            "2.1.318.1",
            "2.1.318-beta",
            "v2.1.318",
            "2..1",
            ".2.1",
            "2.1.",
            "2.1.3\x1b[2J",
            "２.1.3",
            "2.1.3 ",
        ] {
            assert!(!valid_version(bad), "{bad:?}");
        }
    }

    /// 換了引擎而舊引擎上還有這個資料目錄的容器：拒絕；舊引擎沒有回應：只警告，並說明怎麼清掉
    #[test]
    fn services_do_not_start_twice_on_two_engines() {
        let labels = |l: &[&str]| Ok(l.iter().map(|s| s.to_string()).collect());
        let e = previous_engine(Kind::Docker, Kind::Podman, "id1", labels(&["", "id1"]))
            .unwrap_err()
            .0;
        assert!(e.contains("started on docker") && e.contains("uran down"), "{e}");
        assert_eq!(
            previous_engine(Kind::Docker, Kind::Podman, "id1", labels(&["id2"])),
            Ok(None)
        );
        let w = previous_engine(Kind::Podman, Kind::Docker, "id1", Err(Error::new("x")))
            .unwrap()
            .unwrap();
        assert!(w.contains("podman compose -p uran down"), "{w}");
    }

    /// 等使用者處理的提問與核准：沒有 GitLab 任務時也列出；沒有時不顯示
    #[test]
    fn status_lists_what_waits_for_the_user() {
        let tmp = tempfile::tempdir().unwrap();
        let s = crate::tasks::Store::open_at(&tmp.path().join("tasks.db"), None).unwrap();
        assert!(waiting_status(&s).is_empty());
        let t = s.add("t", "", "user").unwrap();
        s.claim(t, "main").unwrap();
        s.request_approval(t, "main", "forward", "h", "forward 3000", "")
            .unwrap();
        assert_eq!(
            waiting_status(&s),
            ["tasks: 1 approval(s) wait for your decision (uran approval list)"]
        );
        s.ask(t, "main", "which db?").unwrap();
        assert!(waiting_status(&s)[0].starts_with("tasks: 1 question(s)"));
    }

    /// 提示的 `--modes` 保留既有的模式 (照做不會關掉指揮)
    #[test]
    fn task_queue_hint_keeps_the_other_modes() {
        let mut cfg = Config::default();
        assert_eq!(task_queue_hint(&cfg.agents), "");
        assert!(agent::add_default_agent(&mut cfg));
        let hint = task_queue_hint(&cfg.agents);
        assert!(
            hint.contains("uran agent default --modes coordinate,tasks (--modes replaces"),
            "{hint}"
        );
    }

    #[test]
    fn rebuild_and_down_are_refused_with_live_sessions() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(require_no_sessions(tmp.path(), " (x)"), Ok(()));
        let dir = tmp.path().join("sessions");
        std::fs::create_dir(&dir).unwrap();
        // 已結束的 session 不算
        std::fs::write(dir.join("4194300"), "").unwrap();
        assert_eq!(require_no_sessions(tmp.path(), " (x)"), Ok(()));
        std::fs::write(dir.join(std::process::id().to_string()), "").unwrap();
        let err = require_no_sessions(tmp.path(), " (--rebuild recreates the agent container)")
            .unwrap_err()
            .0;
        assert_eq!(
            err,
            "1 agent session(s) are open; exit them first (--rebuild recreates the agent container)"
        );
        assert_eq!(
            require_no_sessions(tmp.path(), "").unwrap_err().0,
            "1 agent session(s) are open; exit them first"
        );
    }

    /// agent.apt_packages 改變時 build.stamp (重建 image) 與 agent.stamp (compose 變數) 都改變；
    /// 不合法的清單 (手動修改 settings.toml) 不產生 hash (不建置)
    #[test]
    fn stamps_change_with_apt_packages() {
        let tmp = tempfile::tempdir().unwrap();
        let hashes = |pkgs: &[&str]| {
            let home = home::Home::open_at(&tmp.path().join("u")).unwrap();
            crate::claude::ensure(&home).unwrap();
            let mut cfg = Config::default();
            cfg.agent.apt_packages = pkgs.iter().map(|p| p.to_string()).collect();
            let env = super::super::compose_env(&home, &cfg).unwrap();
            let ctx = Context::for_test(home, cfg);
            let _ = ctx
                .engine
                .set(Engine::new(Kind::Docker, &ctx.home.build_dir()).with_env(env));
            (
                build_hash(&ctx).unwrap(),
                agent_hash(&ctx).unwrap(),
                services_hash(&ctx).unwrap(),
            )
        };
        let (b0, a0, s0) = hashes(&[]);
        let (b1, a1, s1) = hashes(&["ffmpeg"]);
        let (b2, a2, _) = hashes(&["ffmpeg", "imagemagick"]);
        let (b3, a3, _) = hashes(&["imagemagick", "ffmpeg"]);
        for (x, y) in [(&b0, &b1), (&b1, &b2), (&b2, &b3), (&a0, &a1), (&a1, &a2), (&a2, &a3)] {
            assert_ne!(x, y);
        }
        assert_eq!(s0, s1, "other services are not recreated");
        assert_eq!(hashes(&["ffmpeg"]).0, b1, "stable");
        // 關閉後重新啟用套件檢查：要建置 cressida
        let build = |enabled| {
            let home = home::Home::open_at(&tmp.path().join("u")).unwrap();
            let mut cfg = Config::default();
            cfg.sca.enabled = enabled;
            build_hash(&Context::for_test(home, cfg)).unwrap()
        };
        assert!(build(true) != build(false) && build(true) == b0);
        // 與只含內嵌原始碼的舊版 stamp 不同：升級後建置一次 (沿用快取)
        assert_ne!(b0, assets::image_inputs_hash());
        let home = home::Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::default();
        cfg.agent.apt_packages = vec!["-oDpkg::Pre-Invoke=id".into()];
        let ctx = Context::with(home, cfg);
        assert!(build_hash(&ctx).is_err());
    }

    /// 對外網路改由 manager 提供：網路換了，服務要重啟 (只換 Agent 不夠)
    #[test]
    fn a_new_way_out_restarts_services() {
        let tmp = tempfile::tempdir().unwrap();
        let home = home::Home::open_at(&tmp.path().join("u")).unwrap();
        crate::claude::ensure(&home).unwrap();
        let ctx = |uplink| {
            let mut cfg = Config::default();
            cfg.host_access.enabled = true;
            cfg.host_access.follows = Some("SHA256:x".into());
            cfg.host_access.uplink = uplink;
            Context::for_test(home.clone(), cfg)
        };
        let (own, lent) = (ctx(false), ctx(true));
        stamp_for_test(&own);
        assert!(uplink_applied(&own).unwrap() && !uplink_applied(&lent).unwrap());
        assert!(images_changed(&lent).unwrap(), "the image of umbriel");
    }

    /// agent.lsp 改變時 build.stamp 改變 (重建 image)，順序不影響；不合法的清單不產生 hash (不建置)
    #[test]
    fn build_stamp_changes_with_lsp() {
        let tmp = tempfile::tempdir().unwrap();
        let hash = |langs: &[&str]| {
            let home = home::Home::open_at(&tmp.path().join("u")).unwrap();
            let mut cfg = Config::default();
            cfg.agent.lsp = langs.iter().map(|p| p.to_string()).collect();
            let env = super::super::compose_env(&home, &cfg);
            let ctx = Context::for_test(home, cfg);
            (
                env.map(|e| e.into_iter().find(|(k, _)| k == "URAN_LSP").unwrap().1),
                build_hash(&ctx),
            )
        };
        let (e0, b0) = hash(&[]);
        let (e1, b1) = hash(&["python", "typescript"]);
        let (e2, b2) = hash(&["typescript", "python"]);
        let (_, b3) = hash(&["typescript", "python", "csharp"]);
        assert_eq!(e0.unwrap(), "");
        assert_eq!(e1.unwrap(), "typescript python");
        assert_eq!(e2.unwrap(), "typescript python");
        let (b0, b1, b2, b3) = (b0.unwrap(), b1.unwrap(), b2.unwrap(), b3.unwrap());
        assert_eq!(b1, b2);
        assert!(b0 != b1 && b1 != b3);
        for bad in [&["CSharp"][..], &["python", "python"], &["rust"], &["csharp\u{0}"]] {
            let (e, b) = hash(bad);
            assert!(e.is_err() && b.is_err(), "{bad:?}");
        }
        assert_eq!(lsp_status("typescript python"), "agent lsp: typescript python");
        assert!(lsp_status("python csharp").contains("runs MSBuild"));
    }

    /// 第一把 SSH 金鑰讓 image 重建 (安裝 openssh-client)，之後的不會；有金鑰的 Environment 才重建容器
    #[test]
    fn build_stamp_changes_with_the_first_ssh_key() {
        let tmp = tempfile::tempdir().unwrap();
        let hash = |keys: &[&str]| {
            let home = home::Home::open_at(&tmp.path().join("u")).unwrap();
            let mut cfg = Config::default();
            for k in keys {
                cfg.ssh
                    .insert(k.to_string(), crate::ssh::tests::key("default", "a@x.example"));
            }
            let env = super::super::compose_env(&home, &cfg).unwrap();
            let ctx = Context::for_test(home, cfg);
            (
                env.into_iter().find(|(k, _)| k == "URAN_SSH").unwrap().1,
                build_hash(&ctx).unwrap(),
            )
        };
        let (none, one, two) = (hash(&[]), hash(&["a"]), hash(&["a", "b"]));
        assert_eq!(none.0, "");
        assert!(one.0.parse::<u32>().is_ok(), "the uid");
        assert_ne!(none.1, one.1);
        assert_eq!(one, two);
    }

    /// agent.npm_min_age_days 改變時 build.stamp 改變 (以新的冷卻期重建 image)，其他服務不重建
    #[test]
    fn build_stamp_changes_with_npm_cooldown() {
        let tmp = tempfile::tempdir().unwrap();
        let hashes = |days: u32| {
            let home = home::Home::open_at(&tmp.path().join("u")).unwrap();
            let mut cfg = Config::default();
            cfg.agent.npm_min_age_days = days;
            let env = super::super::compose_env(&home, &cfg).unwrap();
            assert!(env.contains(&("URAN_NPM_MIN_AGE_DAYS".into(), days.to_string())));
            let ctx = Context::for_test(home, cfg);
            let _ = ctx
                .engine
                .set(Engine::new(Kind::Docker, &ctx.home.build_dir()).with_env(env));
            (build_hash(&ctx).unwrap(), services_hash(&ctx).unwrap())
        };
        let (b3, s3) = hashes(3);
        let (b0, s0) = hashes(0);
        let (b30, _) = hashes(30);
        assert!(b3 != b0 && b0 != b30 && b3 != b30);
        assert_eq!(s3, s0);
        assert_eq!(hashes(3).0, b3, "stable");
        assert_eq!(cooldown_status(0), "npm cooldown: off (agent.npm_min_age_days = 0)");
        assert_eq!(
            cooldown_status(3),
            "npm cooldown: 3 days (Claude Code and its dependencies)"
        );
    }

    /// 實際的 mountinfo 格式 (每個預期的掛載點一筆，加上引擎自己的掛載)
    fn mountinfo(layout: Layout) -> Vec<String> {
        let mut v = vec![
            "1 0 0:30 / / rw,relatime - overlay overlay rw".to_string(),
            "2 1 0:31 / /proc rw,nosuid - proc proc rw".to_string(),
            "3 1 0:32 /etc/hosts /etc/hosts rw - virtiofs a rw".to_string(),
        ];
        for (i, (point, want)) in expected_mounts(layout).into_iter().enumerate() {
            let opts = if want == Want::Ro { "ro,relatime" } else { "rw,relatime" };
            v.push(format!(
                "{} 1 0:{} /src{point} {point} {opts} - virtiofs a rw",
                i + 10,
                i + 40
            ));
        }
        v
    }

    fn ok(lines: &[String], layout: Layout) -> bool {
        check_mounts(&lines.join("\n"), layout, &Default::default()).is_ok()
    }

    fn without(lines: &[String], point: &str) -> Vec<String> {
        lines
            .iter()
            .filter(|l| l.split(' ').nth(4) != Some(point))
            .cloned()
            .collect()
    }

    fn with(lines: &[String], extra: &str) -> Vec<String> {
        let mut v = lines.to_vec();
        v.push(extra.to_string());
        v
    }

    /// 檔案放在虛擬機的 Agent：掛載點一定是它自己的 volume、可寫，落在別處 (symlink)、換成別的來源都拒絕；
    /// 快取可以沒有，有的話來源也要對，底下不能再有掛載
    #[test]
    fn placed_agents_and_the_cache_must_be_their_own_volumes() {
        let placed = crate::vm_files::placed(&["dev", "main"]);
        let vol = |at: &str, name: &str, opts: &str| {
            format!("80 1 0:9 /v/volumes/{name}/_data {at} {opts} - ext4 /dev/vda4 rw")
        };
        let dev = vol("/workspace/dev", "uran-files-dev-0123abcd", "rw,relatime");
        let main = vol("/workspace/main", "uran-files-main-0123abcd", "rw,relatime");
        let cache = vol("/cache", "uran-agent-cache", "rw,relatime");
        for layout in [Layout::Agent, Layout::AgentEditing] {
            let base = mountinfo(layout);
            let check = |extra: &[&str]| {
                let lines: Vec<String> = base
                    .iter()
                    .cloned()
                    .chain(extra.iter().map(|s| s.to_string()))
                    .collect();
                check_mounts(&lines.join("\n"), layout, &placed)
            };
            check(&[&dev, &main]).unwrap();
            check(&[&dev, &main, &cache]).unwrap();
            let bad: Vec<(&str, Vec<String>)> = vec![
                ("missing", vec![dev.clone()]),
                ("twice", vec![dev.clone(), dev.clone(), main.clone()]),
                (
                    "read-only",
                    vec![dev.replace("rw,relatime", "ro,relatime"), main.clone()],
                ),
                (
                    "another agent's",
                    vec![vol("/workspace/dev", "uran-files-main-0123abcd", "rw"), main.clone()],
                ),
                (
                    "an older volume",
                    vec![vol("/workspace/dev", "uran-files-dev-ffffffff", "rw"), main.clone()],
                ),
                (
                    "the host folder",
                    vec![
                        dev.replace("/v/volumes/uran-files-dev-0123abcd/_data", "/Users/x/ws/dev"),
                        main.clone(),
                    ],
                ),
                (
                    "case",
                    vec![vol("/workspace/DEV", "uran-files-dev-0123abcd", "rw"), main.clone()],
                ),
                (
                    "landed elsewhere",
                    vec![
                        dev.clone(),
                        main.clone(),
                        vol("/etc/ssh", "uran-files-old-0123abcd", "rw"),
                    ],
                ),
                (
                    "over the workspace",
                    vec![
                        dev.clone(),
                        main.clone(),
                        vol("/workspace/old", "uran-files-old-0123abcd", "rw"),
                    ],
                ),
                (
                    "inside ~/.claude",
                    vec![dev.clone(), main.clone(), vol("/home/agent/.claude/x", "y", "rw")],
                ),
                (
                    "another cache",
                    vec![dev.clone(), main.clone(), vol("/cache", "uran_db-data", "rw")],
                ),
                (
                    "the host as the cache",
                    vec![
                        dev.clone(),
                        main.clone(),
                        "81 1 0:9 /Users/x /cache rw - virtiofs a rw".into(),
                    ],
                ),
                (
                    "under the cache",
                    vec![dev.clone(), main.clone(), cache.clone(), vol("/cache/npm", "y", "rw")],
                ),
                (
                    "under a missing cache",
                    vec![dev.clone(), main.clone(), vol("/cache/npm", "y", "rw")],
                ),
                (
                    "cache twice",
                    vec![dev.clone(), main.clone(), cache.clone(), cache.clone()],
                ),
            ];
            for (what, lines) in bad {
                assert!(
                    check(&lines.iter().map(String::as_str).collect::<Vec<_>>()).is_err(),
                    "{what}"
                );
            }
        }
        // 沒有 Agent 在虛擬機時，留著舊的 volume 也拒絕
        assert!(!ok(&with(&mountinfo(Layout::Agent), &dev), Layout::Agent));
        // 編輯容器都不掛
        assert!(check_mounts(&mountinfo(Layout::Edit).join("\n"), Layout::Edit, &placed).is_ok());
        assert!(!ok(&with(&mountinfo(Layout::Edit), &cache), Layout::Edit));
    }

    /// GitLab 輪詢的狀態行：沒有回報、成功、失敗、停滯 (超過 3 個間隔)；錯誤訊息清除控制字元
    #[test]
    fn auto_approval_is_visible_in_status() {
        let mut a = crate::config::ApprovalConfig::default();
        assert_eq!(auto_approval_status(&a), None);
        a.push_ci = "auto".into();
        assert!(auto_approval_status(&a).unwrap().contains("AUTO for push_ci ("));
        a.approve = "auto".into();
        assert!(auto_approval_status(&a).unwrap().contains("AUTO for push_ci, approve"));
    }

    #[test]
    fn comments_status_shows_how_to_change_it() {
        assert!(comments_status("internal").contains("gitlab.comment_visibility public --yes"));
        assert!(comments_status("public").contains("gitlab.comment_visibility internal`"));
    }

    #[test]
    fn gitlab_poll_status_line() {
        let now = 1_796_105_822_000;
        let now = &time::Clock {
            now_ms: now,
            offset_s: 0,
            utc: true,
        };
        assert!(poll_status(None, now, 60).starts_with("gitlab poll: no report yet"));
        assert!(poll_status(Some("not json"), now, 60).starts_with("gitlab poll: no report yet"));
        let ok = format!(
            r#"{{"at_ms":{},"ok":true,"error":null,"todos":2,"tasks":1}}"#,
            now.now_ms - 30_000
        );
        let line = poll_status(Some(&ok), now, 60);
        assert!(
            line.contains("UTC (just now)") && line.contains("2 pending To-Do(s), 1 new task(s)"),
            "{line}"
        );
        assert!(!line.contains("STALE"));
        // 剛好 3 個間隔不算停滯，多 1 秒才算
        let at = |age: i64| {
            format!(
                r#"{{"at_ms":{},"ok":true,"todos":0,"tasks":0}}"#,
                now.now_ms - age * 1000
            )
        };
        assert!(!poll_status(Some(&at(180)), now, 60).contains("STALE"));
        assert!(poll_status(Some(&at(181)), now, 60).contains("STALE"));
        let failed = format!(
            r#"{{"at_ms":{},"ok":false,"error":"GET /todos: HTTP 403\u001b[2J","todos":0,"tasks":0}}"#,
            now.now_ms
        );
        let line = poll_status(Some(&failed), now, 60);
        assert!(line.contains("FAILED: GET /todos: HTTP 403?[2J"), "{line}");
        assert!(!line.contains('\u{1b}'));
    }

    /// stop 後沿用舊容器；設定改變時 (含 stop 期間) 一律強制重建；執行中且沒變時不動
    #[test]
    fn up_plan_recreates_whenever_settings_changed() {
        assert_eq!(up_plan(true, false), None);
        assert_eq!(up_plan(false, false), Some(false), "resume stopped containers");
        assert_eq!(up_plan(false, true), Some(true), "changed while stopped");
        assert_eq!(up_plan(true, true), Some(true));
    }

    /// image 一律來自內嵌原始碼的建置 (重試時也不建置、不拉取)
    #[test]
    fn up_never_builds() {
        assert_eq!(up_args(false), ["up", "-d", "--no-build"]);
        assert_eq!(up_args(true), ["up", "-d", "--no-build", "--force-recreate"]);
    }

    /// 掛載配置：每個預期的掛載點恰好一筆且讀寫方式正確；掛載點被換成 symlink 造成的缺少、重複、
    /// 落在其他位置一律拒絕
    #[test]
    fn mounts_are_checked_against_the_layout() {
        let agent = mountinfo(Layout::Agent);
        assert!(ok(&agent, Layout::Agent));
        assert!(ok(&mountinfo(Layout::Edit), Layout::Edit));
        // 兩種配置不可互換：編輯容器的使用者設定可寫，agent 的必須唯讀
        assert!(!ok(&mountinfo(Layout::Edit), Layout::Agent));
        assert!(!ok(&agent, Layout::Edit));
        assert!(!ok(&[], Layout::Agent));
        let s = "/home/agent/.claude/settings.json";
        // 每個預期的掛載點缺少時都拒絕
        for (point, _) in expected_mounts(Layout::Agent) {
            assert!(!ok(&without(&agent, &point), Layout::Agent), "missing {point}");
        }
        // settings.json 的掛載點是 symlink → 唯讀檔落在 managed-settings 上 (重複)，~/.claude 的掛載點消失
        let redirected = with(
            &without(&agent, s),
            "99 1 0:9 /src/claude/settings.json /etc/claude-code/managed-settings.json ro - virtiofs a rw",
        );
        assert!(!ok(&redirected, Layout::Agent));
        // 只有重複 (被另一個掛載蓋住) 也拒絕，唯讀的也一樣
        assert!(!ok(
            &with(&agent, &format!("99 1 0:9 /x {s} ro - virtiofs a rw")),
            Layout::Agent
        ));
        // ~/.claude 的掛載點是 symlink → 可寫的狀態目錄落在 /etc/claude-code、/opt/uran、/etc
        for dir in ["/etc/claude-code", "/opt/uran", "/etc", "/home", "/opt"] {
            let moved = with(
                &without(&agent, "/home/agent/.claude"),
                &format!("99 1 0:9 /state {dir} rw - virtiofs a rw"),
            );
            assert!(!ok(&moved, Layout::Agent), "{dir}");
            // 即使 ~/.claude 本身沒少，多出上層的掛載也拒絕
            assert!(
                !ok(
                    &with(&agent, &format!("99 1 0:9 /state {dir} rw - virtiofs a rw")),
                    Layout::Agent
                ),
                "{dir}"
            );
        }
        // ~/.claude 底下、/etc/claude-code 底下多出的掛載
        for extra in [
            "/home/agent/.claude/plugins",
            "/home/agent/.claude/rules/x",
            "/etc/claude-code/managed-settings.d",
        ] {
            assert!(
                !ok(
                    &with(&agent, &format!("99 1 0:9 /x {extra} ro - virtiofs a rw")),
                    Layout::Agent
                ),
                "{extra}"
            );
        }
        // 前綴相同的路徑不算 ~/.claude 底下 (例如 ~/.claude-x)；也不能代替預期的掛載點
        assert!(ok(
            &with(&agent, "99 1 0:9 /x /home/agent/.claude-x rw - virtiofs a rw"),
            Layout::Agent
        ));
        let similar: Vec<String> = agent
            .iter()
            .map(|l| l.replace(&format!(" {s} "), &format!(" {s}.bak ")))
            .collect();
        assert!(!ok(&similar, Layout::Agent));
        // 唯讀改成可寫、"ro" 只是其他選項的前綴 (rootcontext=…)
        let rw: Vec<String> = agent
            .iter()
            .map(|l| l.replace(&format!(" {s} ro,relatime"), &format!(" {s} rw,relatime")))
            .collect();
        assert!(!ok(&rw, Layout::Agent));
        let prefix: Vec<String> = agent
            .iter()
            .map(|l| l.replace(&format!(" {s} ro,relatime"), &format!(" {s} rw,rootcontext=ro")))
            .collect();
        assert!(!ok(&prefix, Layout::Agent));
        // 來源檔案已被刪除 (主機上以 rename 存檔：單檔的 bind mount 仍指向舊的 inode)
        let deleted: Vec<String> = agent
            .iter()
            .map(|l| l.replace(&format!("/src{s} {s}"), &format!("/src{s}//deleted {s}")))
            .collect();
        assert!(!ok(&deleted, Layout::Agent));
    }

    /// 內建的 uran Skill：agent 必須唯讀、恰好一筆，旁邊不可多出其他 managed Skill；編輯容器不可掛載
    #[test]
    fn the_uran_skill_is_read_only_and_the_only_managed_skill() {
        let agent = mountinfo(Layout::Agent);
        let s = crate::skill::MOUNT;
        assert!(!ok(&without(&agent, s), Layout::Agent), "missing");
        let rw: Vec<String> = agent
            .iter()
            .map(|l| l.replace(&format!(" {s} ro,"), &format!(" {s} rw,")))
            .collect();
        assert!(!ok(&rw, Layout::Agent), "writable");
        for extra in [
            s.to_string(),
            format!("{s}/docs"),
            format!("{s}-x"),
            "/etc/claude-code/.claude/skills/other".into(),
            "/etc/claude-code/.claude/skills".into(),
            "/etc/claude-code/.claude".into(),
        ] {
            let line = format!("99 1 0:9 /x {extra} ro - virtiofs a rw");
            assert!(!ok(&with(&agent, &line), Layout::Agent), "{extra}");
        }
        let line = format!("99 1 0:9 /x {s} ro - virtiofs a rw");
        assert!(!ok(&with(&mountinfo(Layout::Edit), &line), Layout::Edit));
    }

    /// mirror：agent 必須唯讀、恰好一筆，底下不可有其他掛載 (例如可寫的單一 mirror)；編輯容器不可掛載
    #[test]
    fn mirrors_are_read_only_for_the_agent_and_absent_from_the_edit_container() {
        let agent = mountinfo(Layout::Agent);
        let edit = mountinfo(Layout::Edit);
        // 交接的檔案、上傳的檔案：同樣的規則
        for h in ["/handoff", "/uploads", "/secrets"] {
            assert!(!ok(&without(&agent, h), Layout::Agent), "{h} missing");
            let rw = format!("99 1 0:9 /x {h} rw,relatime - virtiofs a rw");
            assert!(!ok(&with(&without(&agent, h), &rw), Layout::Agent), "{h} writable");
        }
        for extra in [
            "/handoff rw",
            "/handoff/7 rw",
            "/handoff/7 ro",
            "/uploads rw",
            "/uploads/x rw",
            "/uploads/x ro",
            "/secrets rw",
            "/secrets/app.env rw",
            "/secrets/app.env ro",
        ] {
            let line = format!("99 1 0:9 /x {extra} - virtiofs a rw");
            assert!(!ok(&with(&agent, &line), Layout::Agent), "{extra}");
            assert!(!ok(&with(&edit, &line), Layout::Edit), "{extra}");
        }
        let m = "/mirrors";
        assert!(!ok(&without(&agent, m), Layout::Agent), "missing");
        let rw: Vec<String> = agent
            .iter()
            .map(|l| l.replace(&format!(" {m} ro,relatime"), &format!(" {m} rw,relatime")))
            .collect();
        assert!(!ok(&rw, Layout::Agent), "writable");
        for extra in [
            "99 1 0:9 /x /mirrors rw - virtiofs a rw",
            "99 1 0:9 /x /mirrors/7.git rw - virtiofs a rw",
            "99 1 0:9 /x /mirrors/7.git/objects ro - virtiofs a rw",
        ] {
            assert!(!ok(&with(&agent, extra), Layout::Agent), "{extra}");
        }
        for extra in [
            "99 1 0:9 /x /mirrors ro - virtiofs a rw",
            "99 1 0:9 /x /mirrors/7.git ro - virtiofs a rw",
        ] {
            assert!(!ok(&with(&edit, extra), Layout::Edit), "{extra}");
        }
        // 前綴相同的路徑不算
        assert!(ok(
            &with(&agent, "99 1 0:9 /x /mirrors-x rw - virtiofs a rw"),
            Layout::Agent
        ));
        assert!(ok(
            &with(&edit, "99 1 0:9 /x /mirrorsx rw - virtiofs a rw"),
            Layout::Edit
        ));
    }

    /// ~/.uran/claude/ 的內容改變時不重建任何容器 (掛載的目錄看得到新內容)；格式錯誤時拒絕 (不建立容器)
    #[test]
    fn claude_settings_do_not_recreate_containers() {
        let tmp = tempfile::tempdir().unwrap();
        let home = home::Home::open_at(&tmp.path().join("u")).unwrap();
        let dir = crate::claude::ensure(&home).unwrap();
        let cfg = Config::default();
        let env = super::super::compose_env(&home, &cfg).unwrap();
        assert!(env.contains(&("URAN_CLAUDE_DIR".into(), dir.display().to_string())));
        let ctx = Context::for_test(home, cfg);
        let _ = ctx
            .engine
            .set(Engine::new(Kind::Docker, &ctx.home.build_dir()).with_env(env));
        let (a0, s0) = (agent_hash(&ctx).unwrap(), services_hash(&ctx).unwrap());
        std::fs::write(dir.join("CLAUDE.md"), "# Puck\n").unwrap();
        std::fs::write(dir.join("settings.json"), "{\"effortLevel\":\"high\"}").unwrap();
        std::fs::write(dir.join("rules/x.md"), "x").unwrap();
        assert_eq!(agent_hash(&ctx).unwrap(), a0);
        assert_eq!(services_hash(&ctx).unwrap(), s0);
        std::os::unix::fs::symlink("/etc/passwd", dir.join("rules/evil.md")).unwrap();
        assert!(agent_hash(&ctx).is_err(), "symlink: refuse (fail closed)");
        std::fs::remove_file(dir.join("rules/evil.md")).unwrap();
        std::fs::write(dir.join("settings.json"), "[]").unwrap();
        assert!(agent_hash(&ctx).is_err(), "invalid settings: refuse (fail closed)");
    }

    /// workspace 改變時 services.stamp (oberon 的掛載) 與 agent.stamp (compose 變數) 都改變，下次 `uran start` 重建
    #[test]
    fn stamps_change_with_the_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let hashes = |ws: Option<&str>| {
            let home = home::Home::open_at(&tmp.path().join("u")).unwrap();
            crate::claude::ensure(&home).unwrap();
            let cfg = Config::with_workspace(ws);
            let env = super::super::compose_env(&home, &cfg).unwrap();
            let ctx = Context::for_test(home, cfg);
            let _ = ctx
                .engine
                .set(Engine::new(Kind::Docker, &ctx.home.build_dir()).with_env(env));
            (services_hash(&ctx).unwrap(), agent_hash(&ctx).unwrap())
        };
        let (s1, a1) = hashes(Some("/Volumes/a/ws"));
        let (s2, a2) = hashes(Some("/Volumes/b/ws"));
        let (s3, a3) = hashes(None);
        assert_ne!(s1, s2);
        assert_ne!(a1, a2);
        assert_ne!(s1, s3);
        assert_ne!(a1, a3);
        assert_eq!(hashes(Some("/Volumes/a/ws")), (s1, a1), "stable");
    }

    #[test]
    fn api_key_checks_are_kept_for_a_while() {
        let t = std::time::Instant::now();
        let mut c = KeyCache::default();
        assert_eq!(c.get("default", t), None);
        c.put("default", true, t);
        assert_eq!(c.get("default", t + KEY_CHECK_TTL - Duration::from_secs(1)), Some(true));
        assert_eq!(c.get("default", t + KEY_CHECK_TTL), None);
        assert_eq!(c.get("other", t), None);
    }

    /// 假的 `docker` (compose 以 `PATH` 找到它)：`ps` 列出 `running`，其他指令執行 `script`
    pub(in crate::commands) fn fake_docker(running: &str, script: &str) -> (tempfile::TempDir, Context) {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let bin = t.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let docker = bin.join("docker");
        let body = format!(
            "#!/bin/sh\nPATH=/usr/bin:/bin\nDIR={}\ncase \"$*\" in\n'image inspect --format {{{{.Id}}}} '*) echo sha256:fake ;;\n*' ps '*) {running} ;;\n*) {script} ;;\nesac\n",
            t.path().display()
        );
        std::fs::write(&docker, body).unwrap();
        std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
        let home = home::Home::open_at(&t.path().join("u")).unwrap();
        crate::claude::ensure(&home).unwrap();
        let cfg = Config::default();
        assets::write_build_dir(&home.build_dir(), &cfg, None).unwrap();
        let ctx = Context::for_test(home, cfg);
        prepare_portia(&ctx).unwrap();
        let engine = Engine::new(Kind::Docker, &ctx.home.build_dir());
        let _ = ctx
            .engine
            .set(engine.with_env(vec![("PATH".into(), bin.display().to_string())]));
        (t, ctx)
    }

    /// 只重建 portia 時，其他服務還沒套用的變更 (白名單、oberon 的白名單) 仍由下次 `uran start` 套用
    /// (compose 只隨 uran 的版本改變，見 `portia_is_not_recreated_from_an_older_image`)
    #[test]
    fn applying_one_service_keeps_the_pending_changes_of_the_others() {
        let (_t, ctx) = fake_docker("echo portia", "true");
        let build = ctx.home.build_dir();
        write_stamp(&ctx, SERVICES_STAMP, &services_hash(&ctx).unwrap()).unwrap();
        let append = |rel: &str| {
            let p = build.join(rel);
            let old = std::fs::read_to_string(&p).unwrap();
            std::fs::write(&p, format!("{old}# x\n")).unwrap();
        };
        let current = || read_stamp(&ctx, SERVICES_STAMP) == services_hash(&ctx).unwrap();
        // 只有 portia 自己改變：重建後就是最新
        append(assets::PORTIA);
        assert!(!current());
        assert!(recreate(&ctx, Service::Portia).unwrap());
        assert!(current());
        // 繞過：先改白名單 (套用失敗或還沒套用)，再改套件：移除的網域不能因此留到之後
        for rel in [assets::ALLOWLIST, assets::EGRESS_ACCESS, assets::ALLOWLIST_OBERON] {
            append(rel);
            append(assets::PORTIA);
            assert!(recreate(&ctx, Service::Portia).unwrap());
            assert!(!current(), "{rel}: `uran start` must still apply it");
            write_stamp(&ctx, SERVICES_STAMP, &services_hash(&ctx).unwrap()).unwrap();
        }
        // 沒有紀錄 (舊版的 stamp、`uran down` 之後)：不補成最新
        for old in ["", "0123abcd"] {
            write_stamp(&ctx, SERVICES_STAMP, old).unwrap();
            assert!(recreate(&ctx, Service::Portia).unwrap());
            assert!(!current(), "{old:?}");
        }
    }

    /// 對外的網路換了、還沒 `uran start`：不重建 (會接到還沒有出口的網路)，但收回的白名單仍要立即生效
    #[test]
    fn a_pending_way_out_does_not_delay_revoking() {
        let (t, ctx) = fake_docker("echo portia", "echo \"$*\" >> $DIR/did");
        let did = || std::fs::read_to_string(t.path().join("did")).unwrap_or_default();
        let old = services_hash(&ctx).unwrap().replace("uplink ", "uplink 0");
        write_stamp(&ctx, SERVICES_STAMP, &old).unwrap();
        assert!(!uplink_applied(&ctx).unwrap());
        assert!(
            apply(&ctx, Service::Portia).unwrap() && did().is_empty(),
            "nothing changed"
        );
        let p = ctx.home.build_dir().join(assets::PORTIA);
        std::fs::write(&p, std::fs::read_to_string(&p).unwrap() + "# x\n").unwrap();
        assert!(apply(&ctx, Service::Portia).unwrap());
        assert_eq!(did(), "restart portia\n");
        assert!(
            !uplink_applied(&ctx).unwrap(),
            "`uran start` still replaces the network"
        );
    }

    /// 繞過：重建失敗或中斷 (portia 可能已用新的白名單) 後改回原設定：仍要重建，不能只看上次成功的紀錄就說已套用
    #[test]
    fn an_interrupted_apply_is_not_trusted_after_reverting() {
        let up = "case \"$*\" in *' up '*) echo x >> $DIR/ups; [ ! -e $DIR/fail ] ;; esac";
        let (t, ctx) = fake_docker("echo portia", up);
        let ups = || std::fs::read_to_string(t.path().join("ups")).map_or(0, |s| s.lines().count());
        let p = ctx.home.build_dir().join(assets::PORTIA);
        let old = std::fs::read_to_string(&p).unwrap();
        write_stamp(&ctx, SERVICES_STAMP, &services_hash(&ctx).unwrap()).unwrap();
        assert!(apply(&ctx, Service::Portia).unwrap());
        assert_eq!(ups(), 0, "nothing changed");
        std::fs::write(t.path().join("fail"), "").unwrap();
        std::fs::write(&p, format!("{old}# allow x\n")).unwrap();
        assert!(apply(&ctx, Service::Portia).is_err());
        std::fs::write(&p, &old).unwrap();
        assert_ne!(
            read_stamp(&ctx, SERVICES_STAMP),
            services_hash(&ctx).unwrap(),
            "`uran start` recreates too"
        );
        assert!(apply(&ctx, Service::Portia).is_err());
        std::fs::remove_file(t.path().join("fail")).unwrap();
        assert!(apply(&ctx, Service::Portia).unwrap());
        assert_eq!(ups(), 3);
        assert_eq!(read_stamp(&ctx, SERVICES_STAMP), services_hash(&ctx).unwrap());
        assert!(apply(&ctx, Service::Portia).unwrap());
        assert_eq!(ups(), 3, "up to date");
        // `uran start` 套用新設定時中斷也一樣
        std::fs::write(t.path().join("fail"), "").unwrap();
        let services = [Service::Portia];
        assert!(up_stamped(&ctx, &services, true, "new").is_err());
        assert_eq!(read_stamp(&ctx, SERVICES_STAMP), "");
        std::fs::remove_file(t.path().join("fail")).unwrap();
        up_stamped(&ctx, &services, true, "new").unwrap();
        assert_eq!(read_stamp(&ctx, SERVICES_STAMP), "new");
        // 舊紀錄刪不掉時不重建 (目錄在這裡代表 unlink 失敗)
        let before = ups();
        std::fs::remove_file(ctx.path(SERVICES_STAMP)).unwrap();
        std::fs::create_dir(ctx.path(SERVICES_STAMP)).unwrap();
        assert!(up_stamped(&ctx, &services, true, "newer").is_err());
        assert_eq!(ups(), before);
    }

    /// 繞過：放寬白名單時引擎沒有回應 (一開始，或熱載到一半：Squid 可能已載入)，改回時也套用失敗：
    /// 之後 `uran start` 仍要重建，不能只看上次成功的紀錄就當成已收回
    #[test]
    fn an_interrupted_hot_reload_is_not_trusted_after_reverting() {
        // `mid`：查到容器後引擎才沒有回應
        let running = "[ ! -e $DIR/down ] || exit 1; echo egress; case \"$*\" in *' -q '*) [ ! -e $DIR/mid ] || touch $DIR/down ;; esac";
        let (t, ctx) = fake_docker(running, "exit 1");
        let list = ctx.home.build_dir().join(assets::EGRESS_ENV_DIR).join("_global.txt");
        let old = std::fs::read_to_string(&list).unwrap();
        for broken in ["down", "mid"] {
            write_stamp(&ctx, SERVICES_STAMP, &services_hash(&ctx).unwrap()).unwrap();
            std::fs::write(t.path().join(broken), "").unwrap();
            std::fs::write(&list, format!("{old}x.example\n")).unwrap();
            assert!(apply(&ctx, Service::Egress).is_err(), "{broken}");
            std::fs::write(&list, &old).unwrap();
            assert!(apply(&ctx, Service::Egress).is_err(), "{broken}");
            assert_ne!(
                read_stamp(&ctx, SERVICES_STAMP),
                services_hash(&ctx).unwrap(),
                "{broken}: `uran start` must recreate"
            );
            std::fs::remove_file(t.path().join("down")).unwrap();
        }
    }

    /// 繞過：沒有容器引擎時存檔 (容器沒有 `uran stop`，引擎恢復後自行啟動並讀到新的設定)，之後改回：不能因為內容與
    /// 上次成功的紀錄相同就說已套用。每個改變 egress、portia 設定的呼叫端都經過寫檔的地方
    #[test]
    fn a_change_saved_without_an_engine_is_not_trusted_after_reverting() {
        use super::super::{envs, learn, policy, web};
        type Change = fn(&mut Context);
        fn with_package(c: &Context) -> Config {
            let mut cfg = c.cfg.clone();
            cfg.package.npm.push("leftpad".into());
            cfg
        }
        fn with_domain(c: &Context) -> Config {
            let mut cfg = c.cfg.clone();
            assert!(policy::allow_domain(&mut cfg, "x.example").unwrap());
            cfg
        }
        let cases: [(&str, &str, Change); 8] = [
            ("policy package", "portia", |c| {
                let cfg = with_package(c);
                policy::save_and_apply(c, cfg, Service::Portia, serde_json::json!({})).unwrap();
            }),
            ("policy network", "egress", |c| {
                let cfg = with_domain(c);
                policy::save_and_apply(c, cfg, Service::Egress, serde_json::json!({})).unwrap();
            }),
            ("env package", "portia", |c| {
                let cfg = with_package(c);
                envs::save(c, cfg, serde_json::json!({})).unwrap();
            }),
            ("env network", "egress", |c| {
                let cfg = with_domain(c);
                envs::save(c, cfg, serde_json::json!({})).unwrap();
            }),
            ("web package", "portia", |c| {
                let user = uran_web_proto::Username::parse("uran").unwrap();
                let event = serde_json::json!({});
                web::apply_settings(c, c.cfg.clone(), &user, Service::Portia, event, |cfg| {
                    cfg.package.npm.push("leftpad".into());
                    Ok(())
                })
                .unwrap();
            }),
            ("web learn", "portia", |c| learn::web_begin(c, 5).unwrap()),
            ("settings.toml edited", "egress", |c| {
                with_domain(c).save(&c.home).unwrap();
                assert!(c.reload().unwrap());
            }),
            ("gitlab host", "oberon", |c| {
                let mut cfg = c.cfg.clone();
                cfg.gitlab.enabled = true;
                cfg.gitlab.url = "https://gitlab.example.com".into();
                assets::write_build_dir(&c.home.build_dir(), &cfg, None).unwrap();
            }),
        ];
        let up = "case \"$*\" in *' up '*) echo x >> $DIR/ups ;; esac";
        for (name, line, change) in cases {
            let (t, ctx) = fake_docker("echo portia", up);
            let ups = || std::fs::read_to_string(t.path().join("ups")).map_or(0, |s| s.lines().count());
            let current = services_hash(&ctx).unwrap();
            write_stamp(&ctx, SERVICES_STAMP, &current).unwrap();
            // 內容沒有改變：紀錄不動
            assets::write_build_dir(&ctx.home.build_dir(), &ctx.cfg, None).unwrap();
            assert_eq!(read_stamp(&ctx, SERVICES_STAMP), current, "{name}");
            let mut offline = Context::for_test(ctx.home.clone(), ctx.cfg.clone());
            assert!(offline.engine().is_err());
            change(&mut offline);
            // 引擎恢復，改回原設定
            assets::write_build_dir(&ctx.home.build_dir(), &ctx.cfg, None).unwrap();
            assert_eq!(services_hash(&ctx).unwrap(), current, "{name}");
            let stamp = read_stamp(&ctx, SERVICES_STAMP);
            for (old, new) in current.lines().zip(stamp.lines()) {
                assert_eq!(old != new, old.starts_with(line), "{name}: {new}");
            }
            assert!(apply(&ctx, Service::Portia).unwrap(), "{name}");
            assert_eq!(ups(), usize::from(line == "portia"), "{name}");
        }
    }

    /// 同一個 Environment 的容器同時只有一個呼叫端在建立；不同的 Environment 互不等待
    #[test]
    fn an_agent_container_is_not_recreated_by_two_callers_at_once() {
        // `mkdir` 是原子的：前一個 `up` 還沒完成時記下 overlap
        let up = "case \"$*\" in *' up '*) mkdir $DIR/busy || touch $DIR/overlap; echo x >> $DIR/ups; sleep 0.5; rmdir $DIR/busy ;; esac";
        let (t, ctx) = fake_docker("true", up);
        std::fs::create_dir_all(agent::agent_home_path(&ctx.home)).unwrap();
        std::fs::create_dir_all(agent::agent_claude_path(&ctx.home)).unwrap();
        std::thread::scope(|s| {
            for _ in 0..3 {
                // 沒有真的容器：建立後的驗證失敗 (不影響這裡要看的先後)
                s.spawn(|| assert!(ensure_agent_container(&ctx, crate::agents::DEFAULT_ENV).is_err()));
            }
        });
        assert_eq!(
            std::fs::read_to_string(t.path().join("ups")).unwrap().lines().count(),
            6,
            "each caller recreates it once more before giving up"
        );
        assert!(!t.path().join("overlap").exists());
        assert!(std::sync::Arc::ptr_eq(
            &container_lock("lock-a"),
            &container_lock("lock-a")
        ));
        assert!(!std::sync::Arc::ptr_eq(
            &container_lock("lock-a"),
            &container_lock("lock-b")
        ));
    }

    /// 剛確認可用的 Environment：等 session 登記後才決定要不要重建；沒有人要用時不等
    #[test]
    fn recreating_waits_for_a_session_that_is_about_to_register() {
        let (_t, ctx) = idle_ctx();
        let started = std::time::Instant::now();
        wait_for_session(&ctx, "grace-none");
        assert!(started.elapsed() < Duration::from_secs(1));
        READY
            .lock()
            .unwrap()
            .insert("grace-a".into(), std::time::Instant::now());
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                idle_session(&ctx.path(home::STATE), "grace-a");
            });
            wait_for_session(&ctx, "grace-a");
            assert_eq!(sessions_in(&ctx, "grace-a"), 1);
        });
    }

    /// 容器引擎沒有回應：查詢與停止在時間內失敗，不會一直持有鎖
    #[test]
    fn a_stuck_engine_does_not_hold_the_lock_forever() {
        let started = std::time::Instant::now();
        let (_t, ctx) = fake_docker("exec sleep 60", "exec sleep 60");
        assert!(running_services(&ctx).unwrap_err().0.contains("timed out"));
        assert!(!stop_service(&ctx, "agent"));
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    /// image 換了 (`--rebuild`、`uran update claude`) 而設定沒變：每個 Environment 的容器都要重建，不只 default
    #[test]
    fn a_new_agent_image_changes_every_environment_stamp() {
        let (_t, ctx) = fake_docker("true", "true");
        for env in ["default", "web"] {
            let hash = |image| env_hash(&ctx, env, image).unwrap();
            assert_eq!(hash("sha256:aa"), hash("sha256:aa"));
            assert_ne!(hash("sha256:aa"), hash("sha256:bb"), "{env}");
        }
    }

    /// 更新 uran 之後、`uran start` 之前：不以舊的 image 重建 portia，也不換 agent 信任的 CA，並說明要做什麼
    #[test]
    fn portia_is_not_recreated_from_an_older_image() {
        let (t, mut ctx) = fake_docker("echo portia", "echo \"$*\" >> $DIR/log");
        let hash = services_hash(&ctx).unwrap();
        let old = hash.replacen("release ", "release 0", 1);
        write_stamp(&ctx, SERVICES_STAMP, &old).unwrap();
        ctx.cfg.package.upstreams.npm = vec![crate::registry::Upstream {
            name: "corp".into(),
            url: Some("https://npm.corp.example/".into()),
            ..crate::registry::Upstream::public()
        }];
        let before = service_hash(&ctx, Service::Portia).unwrap();
        for run in [apply, recreate] {
            let e = run(&ctx, Service::Portia).unwrap_err().0;
            assert!(e.contains("uran start"), "{e}");
        }
        assert_eq!(service_hash(&ctx, Service::Portia).unwrap(), before);
        assert_eq!(read_stamp(&ctx, SERVICES_STAMP), old);
        assert!(
            !std::fs::read_to_string(t.path().join("log"))
                .unwrap_or_default()
                .contains(" up ")
        );
    }

    /// 缺少 registry 的憑證時仍套用：Portia 起不來，不留下還在用舊白名單的
    #[test]
    fn a_missing_registry_credential_does_not_keep_the_old_portia() {
        let (t, mut ctx) = fake_docker("echo portia", "echo \"$*\" >> $DIR/log");
        ctx.cfg.package.upstreams.npm = vec![crate::registry::Upstream {
            name: "corp".into(),
            url: Some("https://npm.corp.example/".into()),
            auth: crate::registry::Auth::Bearer,
            ..crate::registry::Upstream::public()
        }];
        assert!(apply(&ctx, Service::Portia).unwrap());
        assert!(std::fs::read_to_string(t.path().join("log")).unwrap().contains(" up "));
    }

    /// 只改網域、閒置時間等時不重建 portia (會中斷所有 Environment 的下載)；套件改變、沒有紀錄時照樣重建
    #[test]
    fn portia_is_recreated_only_when_its_own_files_change() {
        let (t, ctx) = fake_docker("echo portia", "echo \"$*\" >> $DIR/log");
        let ups = || {
            std::fs::read_to_string(t.path().join("log"))
                .unwrap_or_default()
                .lines()
                .filter(|l| l.contains(" up "))
                .count()
        };
        write_stamp(&ctx, SERVICES_STAMP, &services_hash(&ctx).unwrap()).unwrap();
        assert!(apply(&ctx, Service::Portia).unwrap());
        assert_eq!(ups(), 0, "nothing changed");
        let p = ctx.home.build_dir().join(assets::PORTIA);
        std::fs::write(&p, std::fs::read_to_string(&p).unwrap() + "# x\n").unwrap();
        assert!(apply(&ctx, Service::Portia).unwrap());
        assert_eq!(ups(), 1, "changed");
        assert!(apply(&ctx, Service::Portia).unwrap());
        assert_eq!(ups(), 1, "already applied");
        write_stamp(&ctx, SERVICES_STAMP, "").unwrap();
        assert!(apply(&ctx, Service::Portia).unwrap());
        assert_eq!(ups(), 2, "no record: recreate");
    }

    /// 「套用」等背景的重建：其他 uran 持有全域鎖時不動容器
    #[test]
    fn background_recreation_does_not_race_another_uran() {
        let (t, ctx) = fake_docker("true", "echo \"$*\" >> $DIR/log");
        std::fs::create_dir_all(agent::agent_home_path(&ctx.home)).unwrap();
        std::fs::create_dir_all(agent::agent_claude_path(&ctx.home)).unwrap();
        let held = Lock::acquire_at(&ctx.path(lock::START_FILE), "x").unwrap();
        let e = recreate_environment(&ctx, crate::agents::DEFAULT_ENV).unwrap_err().0;
        assert!(e.contains("another uran"), "{e}");
        assert!(!t.path().join("log").exists());
        drop(held);
        let _ = recreate_environment(&ctx, crate::agents::DEFAULT_ENV);
        assert!(std::fs::read_to_string(t.path().join("log")).unwrap().contains(" up "));
    }

    /// 換 SSH 金鑰 (移除最後一把再加入) 後，agent 容器不必重建，簽章容器也要重新啟動；沒有改變時不動。
    /// `uran ssh add|remove` 已載入的不重建；image 還沒重建時不啟動
    #[test]
    fn the_signing_container_follows_the_ssh_keys() {
        let key = |env: &str| crate::ssh::tests::key(env, "deploy@x.example");
        for (running, starts) in [("true", true), ("echo ssh-default", false)] {
            let (t, mut ctx) = fake_docker(running, "echo \"$*\" >> $DIR/log");
            let ups = || {
                let log = std::fs::read_to_string(t.path().join("log")).unwrap_or_default();
                log.lines()
                    .filter(|l| l.contains(" up ") && l.ends_with(" ssh-default"))
                    .count()
            };
            let env = crate::agents::DEFAULT_ENV;
            ensure_signer(&ctx, env, false);
            assert_eq!(ups(), 0, "no key");
            ctx.cfg.ssh.insert("prod".into(), key(env));
            crate::secrets::set(&ctx.home, "ssh-prod", &crate::ssh::tests::private_key(1)).unwrap();
            // 還沒 `uran start`：image 沒有 ssh-agent，每個回合都不去啟動
            if starts {
                ensure_signer(&ctx, env, false);
                assert_eq!(ups(), 0, "the image is not built with this setting yet");
            }
            write_stamp(&ctx, BUILD_STAMP, &build_hash(&ctx).unwrap()).unwrap();
            ensure_signer(&ctx, env, false);
            assert_eq!(ups(), 1, "first key");
            // 同一把：在執行就不動，不在執行 (最後一把移除時刪掉了) 就啟動
            ensure_signer(&ctx, env, false);
            let base = if starts { 2 } else { 1 };
            assert_eq!(ups(), base, "same key, {running}");
            // 換了一把
            let old = crate::commands::ssh::stamp(&ctx, env);
            crate::secrets::set(&ctx.home, "ssh-prod", &crate::ssh::tests::private_key(2)).unwrap();
            assert_ne!(crate::commands::ssh::stamp(&ctx, env), old);
            ensure_signer(&ctx, env, false);
            assert_eq!(ups(), base + 1, "another key");
            // 其他 Environment 的金鑰不算
            ctx.cfg.ssh.insert("web".into(), key("web"));
            assert_eq!(
                read_stamp(&ctx, "state/ssh-default.stamp"),
                crate::commands::ssh::stamp(&ctx, env)
            );
            // `uran ssh add` 已載入第二把：不重建。變更前就和紀錄不同 (先前收不回來) 的照樣重建
            if !starts {
                for (name, known) in [("second", true), ("third", false)] {
                    let before = crate::commands::ssh::stamp(&ctx, env);
                    ctx.cfg.ssh.insert(name.into(), key(env));
                    let before = if known { before } else { "x".into() };
                    signer_changed(&ctx, env, &before).unwrap();
                    ensure_signer(&ctx, env, false);
                    assert_eq!(ups(), base + 1 + usize::from(!known), "{name}");
                }
            }
        }
    }

    /// GitLab 停用 (或沒有 token) 時移除還在執行的 oberon 與 egress-oberon
    #[test]
    fn disabled_gitlab_containers_are_removed() {
        let (t, ctx) = fake_docker("true", "echo \"$*\" >> $DIR/log");
        // 沒有真的 egress：最後的驗證失敗 (不影響這裡要看的移除)
        let _ = up(&ctx, &non_agent(&ctx), true);
        let log = std::fs::read_to_string(t.path().join("log")).unwrap();
        assert!(
            log.contains("rm -s -f db titania oberon egress-oberon oberon-github egress-github"),
            "{log}"
        );
    }

    /// 檢查暫時失敗 (exec 逾時等)：之後成功就算相符；每次都不符才算不符，錯誤為最後一次的
    #[test]
    fn a_passing_failure_is_not_a_mismatch() {
        let waits = [Duration::ZERO; 3];
        for (failures, ok) in [(0, true), (1, true), (3, true), (4, false)] {
            let n = std::cell::Cell::new(0);
            let r = persistent(&waits, || {
                n.set(n.get() + 1);
                if n.get() <= failures {
                    Err(Error::new(format!("try {}", n.get())))
                } else {
                    Ok(())
                }
            });
            assert_eq!(r.is_ok(), ok, "{failures}");
            assert_eq!(n.get(), (failures + 1).min(4), "{failures}");
            if let Err(e) = r {
                assert_eq!(e.0, "try 4");
            }
        }
    }

    /// 建立後一直不符：再重建一次後移除，錯誤標為暫時的；依賴的服務都在執行時不帶它們 (`--no-deps`)，有停止的才帶
    #[test]
    fn a_bad_container_is_rebuilt_once_then_removed() {
        for no_deps in [true, false] {
            let (t, ctx) = fake_docker("cat $DIR/running", "echo \"$*\" >> $DIR/log");
            std::fs::create_dir_all(agent::agent_home_path(&ctx.home)).unwrap();
            std::fs::create_dir_all(agent::agent_claude_path(&ctx.home)).unwrap();
            let names: Vec<&str> = non_agent(&ctx).iter().map(|s| s.name()).collect();
            let running = if no_deps { &names[..] } else { &names[1..] };
            std::fs::write(t.path().join("running"), running.join("\n") + "\n").unwrap();
            let e = ensure_agent_container(&ctx, crate::agents::DEFAULT_ENV).unwrap_err().0;
            assert_eq!(unavailable(&e), Some(Unavailable::NotReady), "{e}");
            let log = std::fs::read_to_string(t.path().join("log")).unwrap();
            let ups: Vec<&str> = log.lines().filter(|l| l.contains(" up ")).collect();
            assert_eq!(ups.len(), 2, "{log}");
            assert!(ups.iter().all(|u| u.contains("--no-deps") == no_deps), "{log}");
            assert!(ups[1].contains("--force-recreate"), "{log}");
            assert!(
                log.trim_end().lines().last().unwrap().contains("rm -s -f agent"),
                "{log}"
            );
        }
    }

    /// 第一次建立成功但檢查不符，再重建時引擎失敗：不符的容器一樣移除，不留著執行
    #[test]
    fn a_bad_container_is_removed_when_the_rebuild_fails() {
        let up =
            "echo \"$*\" >> $DIR/log; case \"$*\" in *' up '*) [ ! -e $DIR/once ] || exit 1; touch $DIR/once ;; esac";
        let (t, ctx) = fake_docker("true", up);
        std::fs::create_dir_all(agent::agent_home_path(&ctx.home)).unwrap();
        std::fs::create_dir_all(agent::agent_claude_path(&ctx.home)).unwrap();
        ensure_agent_container(&ctx, crate::agents::DEFAULT_ENV).unwrap_err();
        let log = std::fs::read_to_string(t.path().join("log")).unwrap();
        assert_eq!(log.lines().filter(|l| l.contains(" up ")).count(), 2, "{log}");
        assert!(
            log.trim_end().lines().last().unwrap().contains("rm -s -f agent"),
            "{log}"
        );
    }

    /// 暫時的錯誤只認開頭：別處提到同樣的文字、誘餌檔鎖住、Environment 不存在都不算 (不會一直重試)
    #[test]
    fn only_container_problems_are_retried() {
        let (_t, ctx) = fake_docker("true", "true");
        let e = ensure_environment(&ctx, "ghost").unwrap_err().0;
        assert_eq!(unavailable(&e), None, "{e}");
        super::super::decoy::lock(&ctx.home, crate::agents::DEFAULT_ENV, "/opt/x", &["open".into()]).unwrap();
        let e = ensure_environment(&ctx, crate::agents::DEFAULT_ENV).unwrap_err().0;
        assert_eq!(unavailable(&e), None, "{e}");
        assert_eq!(unavailable(&format!("x {NOT_READY}")), None);
        assert_eq!(unavailable(&IN_USE.to_uppercase()), None);
        assert_eq!(unavailable(&format!("{IN_USE}x")), Some(Unavailable::InUse));
    }

    /// 只重建設定改變的服務；miranda 只在換版本時重建。沒有紀錄或舊版的紀錄時全部重建
    #[test]
    fn only_changed_services_are_recreated() {
        use Service::{Egress, Miranda, Portia};
        let want = "release a\nbase b\negress c\nportia d";
        let all = [Egress, Portia, Miranda];
        let plan = |old: &str| to_recreate(changed_lines(old, want).as_deref(), &all);
        assert_eq!(plan("release a\nbase b\negress x\nportia d"), [Egress]);
        assert_eq!(plan("release a\nbase b\negress x\nportia y"), [Egress, Portia]);
        assert_eq!(plan("release a\nbase x\negress c\nportia d"), [Egress, Portia]);
        assert_eq!(plan("release x\nbase b\negress c\nportia d"), all);
        for old in [
            "",
            "base b\negress c\nportia d",
            "release a",
            "releasea\nbase b\negress c\nportia d",
            "RELEASE a",
        ] {
            assert_eq!(plan(old), all, "{old:?}");
        }
        assert_eq!(changed_lines(want, want), Some(vec![]));
    }

    /// 選用的服務各自一行：開關 db 或 connector 不重建 egress、portia；停止的才另外啟動
    #[test]
    fn optional_services_do_not_recreate_the_shared_ones() {
        use Service::*;
        let all = [Egress, Portia, Miranda, Db, Oberon, EgressOberon, Titania];
        let of = |changed: &[&str], stopped: &[Service]| targets(Some(changed), &all, stopped);
        assert_eq!(of(&["db"], &[Db]), [Db]);
        assert_eq!(of(&["oberon"], &[]), [Oberon, EgressOberon]);
        assert_eq!(of(&["titania"], &[Miranda]), [Miranda, Titania]);
        assert_eq!(of(&[], &[]), all, "compose compares the containers");
        // 停用了 GitHub：沒有要啟動的
        assert_eq!(of(&["github"], &[]), []);
        assert_eq!(targets(None, &all, &[]), all);

        let (_t, ctx) = fake_docker("true", "true");
        let base = services_hash(&ctx).unwrap();
        let lines = |f: fn(&mut Config)| {
            let mut cfg = ctx.cfg.clone();
            f(&mut cfg);
            let c = Context::for_test(ctx.home.clone(), cfg);
            changed_lines(&base, &services_hash(&c).unwrap())
                .unwrap()
                .into_iter()
                .map(String::from)
                .collect::<Vec<_>>()
        };
        assert_eq!(lines(|c| c.db.enabled = !c.db.enabled), ["db"]);
        assert_eq!(lines(|c| c.gitlab.comment_suffix = "x".into()), [""; 0]);
        assert_eq!(lines(|c| c.agent.memory = "3g".into()), [""; 0]);
    }

    /// 只停用了服務：移除它的容器，不以沒有名稱的 `up` 啟動全部
    #[test]
    fn nothing_to_start_does_not_start_everything() {
        let (t, ctx) = fake_docker("true", "echo \"$*\" >> $DIR/log");
        up(&ctx, &[], false).unwrap();
        let log = std::fs::read_to_string(t.path().join("log")).unwrap();
        assert!(log.contains(" rm -s -f ") && !log.contains(" up "), "{log}");
    }

    /// 一個常駐的 Environment 失敗時，後面的照樣啟動
    #[test]
    fn one_failing_environment_does_not_stop_the_others() {
        let seen = std::cell::RefCell::new(Vec::new());
        let failed = start_each(["a", "b", "c"].map(String::from).to_vec(), |env| {
            seen.borrow_mut().push(env.to_string());
            if env == "a" { Err(Error::new("mounts")) } else { Ok(()) }
        });
        assert_eq!(failed, ["a"]);
        assert_eq!(*seen.borrow(), ["a", "b", "c"]);
    }

    /// `uran status` 列出每個不符的 Environment，不只 default
    #[test]
    fn mount_problems_of_every_environment_are_shown() {
        let row = |env: &str, l, r: std::result::Result<(), &str>| (env.to_string(), l, r.map_err(Error::new));
        assert_eq!(mounts_status(&[]), "");
        assert_eq!(
            mounts_status(&[row("default", Layout::Agent, Ok(())), row("web", Layout::Agent, Ok(()))]),
            "; mounted read-only"
        );
        let out = mounts_status(&[
            row("default", Layout::AgentEditing, Ok(())),
            row("web", Layout::Agent, Err("uran-agent-web: bad")),
        ]);
        assert!(out.contains("WARNING: uran-agent-web: bad"), "{out}");
        assert!(out.contains("settings.json of default"), "{out}");
        assert!(!out.contains("mounted read-only"), "{out}");
    }

    /// 舊引擎上還有這個資料目錄的容器時不能改引擎；沒有、查的是同一個引擎時可以
    #[test]
    fn the_engine_cannot_change_while_the_old_one_has_our_containers() {
        let labels = |l: &[&str]| Ok(l.iter().map(|x| x.to_string()).collect::<Vec<_>>());
        let e = engine_change(Kind::Podman, Kind::Docker, "id1", || labels(&["", "id1"]))
            .unwrap_err()
            .0;
        assert!(e.contains("podman") && e.contains("uran down"), "{e}");
        assert!(engine_change(Kind::Podman, Kind::Docker, "id1", || labels(&["id2"])).is_ok());
        assert!(engine_change(Kind::Docker, Kind::Docker, "id1", || labels(&["id1"])).is_ok());
        // 查不到時不當成沒有
        assert!(engine_change(Kind::Podman, Kind::Docker, "id1", || Err(Error::new("x"))).is_err());
    }

    /// 失敗後的重試執行得久才算準備中，其他 Environment 不受影響；成功後恢復；panic 不會留下
    #[test]
    fn quick_retries_of_failed_starts_do_not_count_as_preparing() {
        let p = Preparing::default();
        // 啟動期間：(現在算，執行 RETRY_QUIET 後算)
        let run = |env: &str, ok: bool| {
            let mut during = (false, false);
            let _ = p.run(env, || {
                let now = Instant::now();
                during = (p.counts(now), p.counts(now + RETRY_QUIET));
                if ok { Ok(()) } else { Err(Error::new("x")) }
            });
            assert!(p.lock().running.is_empty());
            during
        };
        assert_eq!(run("a", false), (true, true));
        let first = p.lock().failed["a"].first;
        assert_eq!(run("a", false), (false, true), "a retry");
        let f = p.lock().failed["a"];
        assert!(f.first == first && f.last >= first, "the same series of failures");
        // 連續失敗太久後不再算；隔得夠久的啟動不是重試
        let at = |secs| first + Duration::from_secs(secs);
        assert!(f.counts_from(at(1799)).is_some() && f.counts_from(at(1800)).is_none());
        assert!(f.retried_at(at(89)) && !f.retried_at(f.last + PREPARE_RETRY));
        assert_eq!(run("b", true), (true, true), "another environment");
        assert_eq!(run("a", true), (false, true));
        assert_eq!(run("a", true), (true, true), "it started again");
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _: Result<()> = p.run("c", || panic!("test"));
        }));
        assert!(panicked.is_err());
        assert!(p.lock().running.is_empty());
    }
}

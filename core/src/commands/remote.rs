//! 遠端控制 (`agents.<名稱>.remote`)：core daemon 為開啟的 Agent 常駐一個 Remote Control server
//! (`claude remote-control`，與 `uran agent <名稱> --remote` 相同的參數與環境)，結束時自動再啟動，關閉設定時停止。
//!
//! server 記在 `state/remote` ([`agent::record_remote_server`])：daemon 異常結束後，由下一個 daemon 停止留下的 server。
//! session 紀錄 (`state/sessions`) 只在遠端對話最近有動作時才有：只是開著時不擋 `uran stop`、重建容器與自動重啟。

use std::collections::{BTreeMap, VecDeque};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use uran_web_proto::agents::{RemoteChat, RemoteLog, RemoteView, remote_url_byte, remote_url_ok};
use uran_web_proto::chats::{ChatEvent, ChatId, MAX_EVENTS};

use super::{Context, agent, services};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::tasks::{Store, chats};
use crate::{home, sanitize, time, transcript};

/// 多久檢查一次
const TICK: Duration = Duration::from_secs(5);
/// 啟動後這麼久還在執行才算可以連線 (輸出有網址時立即算)
const SETTLE: Duration = Duration::from_secs(15);
/// 要使用者先登入或確認時，多久再試一次
const SETUP_RETRY: Duration = Duration::from_secs(60);
/// 其他失敗的間隔：從 [`RETRY_MIN`] 起每次加倍，最多 [`RETRY_MAX`]。一直再試：斷網、Mac 休眠後會自己恢復
const RETRY_MIN: Duration = Duration::from_secs(10);
const RETRY_MAX: Duration = Duration::from_secs(300);
/// 遠端對話最近這麼久內有動作才算使用中的 session
const ACTIVE: Duration = Duration::from_secs(10 * 60);
/// 設定改變後，遠端對話安靜這麼久就重新啟動；一直有動作時最多等 [`CHANGE_MAX`]
const QUIET: Duration = Duration::from_secs(60);
const CHANGE_MAX: Duration = Duration::from_secs(10 * 60);
/// server 的輸出只留最後這麼多 (判斷結束的原因)
const OUTPUT: usize = 8 * 1024;
/// 每個 Agent 記住幾個 server 的 id (列出它們的對話)、列出幾段對話
const KEEP_IDS: usize = 20;
const MAX_CHATS: usize = 10;

/// 給 WebUI 看的狀態
#[derive(Debug, Clone, PartialEq, Eq)]
struct Status {
    /// [`uran_web_proto::agents::REMOTE_STATES`] 之一
    state: &'static str,
    message: Option<String>,
    url: Option<String>,
    environment: String,
    /// 這個 daemon 啟動過的 server 的 session id
    ids: Vec<String>,
}

#[cfg(not(test))]
static STATUS: Mutex<BTreeMap<String, Status>> = Mutex::new(BTreeMap::new());

// 測試：每個測試 thread 各一份，不影響同時執行的其他測試
#[cfg(test)]
thread_local! {
    static STATUS: &'static Mutex<BTreeMap<String, Status>> = Box::leak(Box::default());
}

fn status() -> std::sync::MutexGuard<'static, BTreeMap<String, Status>> {
    #[cfg(test)]
    let map = STATUS.with(|s| *s);
    #[cfg(not(test))]
    let map = &STATUS;
    map.lock().unwrap_or_else(|e| e.into_inner())
}

/// 有遠端控制開著 (休眠時會斷線)
pub(super) fn any_on() -> bool {
    status().values().any(|s| matches!(s.state, "starting" | "on"))
}

/// 這個 Environment 有開了遠端控制的 Agent：容器不因閒置停止
pub(super) fn uses(env: &str) -> bool {
    status().values().any(|s| s.environment == env)
}

/// 總開關關閉時的狀態
pub(super) fn switched_off() -> RemoteView {
    RemoteView {
        state: "disabled".into(),
        message: None,
        url: None,
        chats: Vec::new(),
    }
}

/// WebUI 的狀態與最近的遠端對話。標題與網址來自容器，不可信：遮蔽、檢查格式，只供顯示
pub(super) fn view(ctx: &Context, store: &Store, mask: &super::web::Masker, agent: &str) -> RemoteView {
    let Some(s) = status().get(agent).cloned() else {
        return RemoteView {
            state: "starting".into(),
            message: None,
            url: None,
            chats: Vec::new(),
        };
    };
    let claude = agent::agent_claude_path(&ctx.home);
    let chats = store.claude_sessions_of(agent, &s.ids, MAX_CHATS).unwrap_or_default();
    RemoteView {
        state: s.state.into(),
        message: s.message.map(|m| mask.field(&m)),
        url: s.url.filter(|u| !mask.has_secret(u)),
        chats: chats
            .into_iter()
            .map(|(id, last_ms)| RemoteChat {
                id: ChatId::parse(&id).ok(),
                title: mask.field(&transcript::first_prompt(&claude, &id).unwrap_or_default()),
                last_ms,
            })
            .collect(),
    }
}

/// 一段遠端對話的內容最多幾個事件 (整個回覆另以 [`LOG_BYTES`] 限制)
const LOG_EVENTS: usize = 5 * MAX_EVENTS;
const LOG_BYTES: usize = 700 * 1024;

/// 一段遠端對話的內容 (唯讀)：由 agent 容器裡的 session 紀錄讀出，不可信，遮蔽後只供顯示。
/// 只讀 [`view`] 列得出來的對話：別的 session id 一律拒絕
pub(super) fn log(
    ctx: &Context,
    store: &Store,
    mask: &super::web::Masker,
    agent: &str,
    id: &ChatId,
) -> std::result::Result<RemoteLog, String> {
    let ids = status().get(agent).map(|s| s.ids.clone()).unwrap_or_default();
    let chats = store
        .claude_sessions_of(agent, &ids, MAX_CHATS)
        .map_err(|e| mask.field(&e.0))?;
    let Some((_, last_ms)) = chats.into_iter().find(|(c, _)| c == id.as_str()) else {
        return Err("no such remote conversation".into());
    };
    let claude = agent::agent_claude_path(&ctx.home);
    let (lines, cut) = transcript::tail_lines(&claude, id.as_str())
        .map_err(|e| mask.field(&e.0))?
        .ok_or("the conversation is no longer on this machine")?;
    let (events, dropped) = log_events(&lines, &|s| mask.stored(s));
    Ok(RemoteLog {
        title: mask.field(&transcript::first_prompt(&claude, id.as_str()).unwrap_or_default()),
        last_ms,
        events,
        truncated: cut || dropped,
    })
}

/// session 紀錄 → 對話的事件 (同 [`chats::parse_line`]，另外加上使用者的文字)，只留放得下的最後幾個
fn log_events(lines: &[serde_json::Value], mask: &dyn Fn(&str) -> String) -> (Vec<ChatEvent>, bool) {
    let mut out: VecDeque<ChatEvent> = VecDeque::new();
    let (mut bytes, mut dropped) = (0, false);
    // 新的在前：放滿就停，不必處理更舊的
    'lines: for v in lines.iter().rev() {
        let ts = v
            .get("timestamp")
            .and_then(serde_json::Value::as_str)
            .and_then(time::parse_rfc3339)
            .unwrap_or(0);
        let mut events: Vec<ChatEvent> = user_text(v)
            .map(|t| {
                let (text, truncated) = chats::clean(&t, mask);
                ChatEvent {
                    truncated,
                    ..chats::event("user", Some(text))
                }
            })
            .into_iter()
            .collect();
        events.extend(chats::parse_line(&v.to_string(), mask).unwrap_or_default());
        for mut e in events.into_iter().rev().filter(|e| e.kind != "turn_end") {
            e.ts_ms = ts;
            e.turn = 1;
            // 這份紀錄沒有對話的序號：不標回覆哪一則
            e.reply = None;
            bytes += serde_json::to_string(&e).map_or(0, |s| s.len());
            if out.len() >= LOG_EVENTS || bytes > LOG_BYTES {
                dropped = true;
                break 'lines;
            }
            out.push_front(e);
        }
    }
    for (e, seq) in out.iter_mut().zip(1..) {
        e.seq = seq;
    }
    (out.into(), dropped)
}

/// 使用者說的文字；Claude Code 自己加的 (`<` 開頭的標籤) 與只有 tool 結果的為 `None`
fn user_text(v: &serde_json::Value) -> Option<String> {
    use serde_json::Value;
    // 壓縮後的摘要也記成使用者的訊息
    if v.get("type")?.as_str()? != "user" || v.get("isCompactSummary") == Some(&Value::Bool(true)) {
        return None;
    }
    let text = match v.pointer("/message/content")? {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .filter(|c| c.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|c| c.get("text")?.as_str())
            .filter(|t| !t.trim_start().starts_with('<'))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return None,
    };
    let text = text.trim();
    (!text.is_empty() && !text.starts_with('<')).then(|| text.to_string())
}

/// 執行中的 server
struct Server {
    env: String,
    id: String,
    child: Child,
    record: agent::ServerRecord,
    /// 啟動時的設定 ([`settings_of`])
    settings: String,
    /// 發現設定改變的時間
    changed: Option<Instant>,
    started: Instant,
    output: Output,
    /// 使用中的 session 紀錄
    session: Option<PathBuf>,
}

/// 一個開了遠端控制的 Agent
#[derive(Default)]
struct Slot {
    server: Option<Server>,
    /// 在別的 thread 準備 Environment 的容器 (可能要幾分鐘)：不擋其他 Agent，也不擋關閉
    preparing: Option<JoinHandle<Result<()>>>,
    state: &'static str,
    message: Option<String>,
    failures: u32,
    /// 什麼時候可以再試；`None` 為現在
    next: Option<Instant>,
    ids: VecDeque<String>,
}

impl Slot {
    fn set(&mut self, state: &'static str, message: Option<String>) {
        self.state = state;
        self.message = message;
    }

    /// server 結束或啟動不了：依原因決定狀態與下次再試的時間
    fn failed(&mut self, end: End, now: Instant) {
        let wait = match end {
            End::Login | End::Setup => {
                self.failures = 0;
                SETUP_RETRY
            }
            End::Other(_) => {
                self.failures += 1;
                backoff(self.failures)
            }
        };
        self.next = Some(now + wait);
        match end {
            End::Login => self.set("login", None),
            End::Setup => self.set("setup", None),
            End::Other(m) => self.set("retry", Some(m)),
        }
    }
}

fn backoff(failures: u32) -> Duration {
    (RETRY_MIN * 2u32.pow(failures.saturating_sub(1).min(10))).min(RETRY_MAX)
}

/// server 結束的原因
#[derive(Debug, PartialEq, Eq)]
enum End {
    /// 沒有登入 claude.ai，或登入已過期
    Login,
    /// 資料夾還沒信任，或還沒同意啟用 Remote Control：沒有終端機時 Claude Code 不能問，直接結束
    Setup,
    Other(String),
}

/// 由輸出判斷結束的原因 (Claude Code 2.1.358 的文字)；認不得的附上最後的錯誤
fn end_of(output: &str) -> End {
    let lower = output.to_lowercase();
    let has = |list: &[&str]| list.iter().any(|s| lower.contains(s));
    if has(&["workspace not trusted", "answer y once", "enable remote control?"]) {
        return End::Setup;
    }
    if has(&["must be logged in", "claude auth login", "/login"]) {
        return End::Login;
    }
    let lines: Vec<&str> = output.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let line = lines.iter().rev().find(|l| l.starts_with("Error")).or(lines.last());
    End::Other(line.map_or_else(
        || "Claude Code ended without a message".to_string(),
        // 整行留著：先遮蔽秘密才能截短 ([`view`])
        |l| sanitize::terminal_safe(l),
    ))
}

/// 去掉終端機的控制序列 (`ESC [ … 字母`)
fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\u{1b}' {
            out.push(c);
        } else if it.as_str().starts_with('[') {
            it.next();
            it.by_ref().find(|c| ('@'..='~').contains(c));
        }
    }
    out
}

/// 輸出中的 claude.ai 網址
fn url_in(output: &str) -> Option<String> {
    const PREFIX: &str = "https://claude.ai/code";
    let at = output.rfind(PREFIX)?;
    let rest = &output[at + PREFIX.len()..];
    let len = rest.bytes().take_while(|b| remote_url_byte(*b)).count();
    Some(format!("{PREFIX}{}", &rest[..len])).filter(|u| remote_url_ok(u))
}

/// server 的輸出 (stdout、stderr 合在一起)：只留最後 [`OUTPUT`] bytes；網址可能在啟動時只印一次，另外記
#[derive(Clone, Default)]
struct Output(Arc<Mutex<(Vec<u8>, Option<String>)>>);

impl Output {
    fn read(&self, mut from: impl Read + Send + 'static) {
        let out = self.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n @ 1..) = from.read(&mut buf) {
                out.add(&buf[..n]);
            }
        });
    }

    fn add(&self, bytes: &[u8]) {
        let mut o = self.0.lock().unwrap_or_else(|e| e.into_inner());
        o.0.extend_from_slice(bytes);
        let extra = o.0.len().saturating_sub(OUTPUT);
        o.0.drain(..extra);
        if let Some(u) = url_in(&plain(&String::from_utf8_lossy(&o.0))) {
            o.1 = Some(u);
        }
    }

    /// 最後的輸出；前面截掉過時，第一行不完整 (可能從秘密的中間開始)，不要
    fn text(&self) -> String {
        let o = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let from = match o.0.len() < OUTPUT {
            true => 0,
            false => o.0.iter().position(|b| *b == b'\n').unwrap_or(OUTPUT),
        };
        plain(&String::from_utf8_lossy(&o.0[from..]))
    }

    fn url(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).1.clone()
    }
}

/// server 啟動時讀一次的設定：改變時要重新啟動 (Claude Code 發現設定檔變過就不再開新的 session)
fn settings_of(ctx: &Context, agent: &str) -> Result<String> {
    let a = entry(&ctx.cfg, agent)?;
    let text = crate::claude::session_settings_text(&ctx.home, &ctx.cfg, agent, None, false)?;
    // 環境變數只在啟動時帶入；只留雜湊，不留值
    let secrets = super::env_secrets::values(&ctx.home, &ctx.cfg, &a.environment)?;
    let secrets = crate::assets::sha256_hex(format!("{secrets:?}").as_bytes());
    // 能用的 MCP Server：server 啟動時連線
    let servers = crate::agents::environment(&ctx.cfg.environments, &a.environment).map(|e| &e.mcp);
    let mcp: Vec<_> = a.mcp.iter().map(|n| (n, servers.and_then(|s| s.get(n)))).collect();
    // plugin 只在啟動時載入：更新後也要重新啟動
    let plugins = crate::claude::plugin_versions(&ctx.home);
    Ok(format!(
        "{:?} {} {:?} {secrets} {mcp:?} {plugins:?}\n{text}",
        a.model,
        ctx.cfg.agent.telemetry,
        ctx.cfg.agent.lsp_languages(true)
    ))
}

fn entry<'a>(cfg: &'a Config, agent: &str) -> Result<&'a crate::agents::AgentEntry> {
    cfg.agents
        .get(agent)
        .ok_or_else(|| Error::new(format!("no agent {agent}")))
}

/// daemon 的 thread：每 [`TICK`] 檢查一次 (每次重讀設定，不需要重啟 daemon)
pub(super) fn watch_loop(ctx: &Context) {
    let mut slots = BTreeMap::new();
    loop {
        // 讀不到 (例如手動改壞) 時維持現狀
        if let Ok(cfg) = Config::load_readonly(&ctx.home) {
            tick(
                &super::web::fresh(ctx, cfg),
                &mut slots,
                &Launch { prepare, start: &start },
            );
        }
        std::thread::sleep(TICK);
    }
}

/// 啟動 server 的兩步 (測試換成不需要容器的)
struct Launch<'a> {
    prepare: fn(&Context, &str) -> Result<()>,
    start: &'a dyn Fn(&Context, &str) -> Result<Server>,
}

fn tick(ctx: &Context, slots: &mut BTreeMap<String, Slot>, launch: &Launch<'_>) {
    // 總開關 (`agent.remote_control`) 關閉時全部停止
    let allowed = ctx.cfg.agent.remote_control;
    let on = |name: &str| allowed && ctx.cfg.agents.get(name).is_some_and(|a| a.remote);
    // 先停止關掉的：啟動別的 Agent 可能要等容器
    slots.retain(|name, slot| {
        if !on(name) {
            if let Some(s) = slot.server.take() {
                stop(ctx, name, s, "turned off");
            }
            status().remove(name);
        }
        on(name)
    });
    if !allowed {
        agent::stop_remote_servers(ctx);
    }
    for (name, a) in ctx.cfg.agents.iter().filter(|(name, _)| on(name)) {
        let slot = slots.entry(name.clone()).or_default();
        if slot.state.is_empty() {
            slot.set("starting", None);
            publish(name, &a.environment, slot);
        }
        step(ctx, name, slot, launch);
        publish(name, &a.environment, slot);
    }
}

fn publish(name: &str, env: &str, slot: &Slot) {
    let s = Status {
        state: slot.state,
        message: slot.message.clone(),
        url: slot.server.as_ref().and_then(|s| s.output.url()),
        environment: env.to_string(),
        ids: slot.ids.iter().cloned().collect(),
    };
    status().insert(name.to_string(), s);
}

fn step(ctx: &Context, name: &str, slot: &mut Slot, launch: &Launch<'_>) {
    let now = Instant::now();
    if let Some(mut s) = slot.server.take() {
        match s.child.try_wait() {
            Ok(None) => {
                if should_restart(ctx, name, &mut s, now) {
                    stop(ctx, name, s, "its settings changed");
                    slot.next = None;
                } else {
                    mark_session(ctx, name, &mut s);
                    let ready = s.output.url().is_some() || s.started.elapsed() >= SETTLE;
                    slot.set(if ready { "on" } else { "starting" }, None);
                    slot.server = Some(s);
                    return;
                }
            }
            end => {
                // 輸出的 thread 可能還沒讀完最後一段
                std::thread::sleep(Duration::from_millis(100));
                let why = end_of(&s.output.text());
                if s.started.elapsed() >= SETUP_RETRY {
                    slot.failures = 0;
                }
                dlog!(
                    "remote control of {name}: ended ({}): {}",
                    end.map_or_else(|e| e.to_string(), |s| s.map_or_else(String::new, |s| s.to_string())),
                    match &why {
                        End::Login => "not logged in to claude.ai",
                        End::Setup => "the folder is not trusted or Remote Control is not enabled yet",
                        End::Other(m) => m,
                    }
                );
                // 容器引擎的 client 結束時，容器內的 server 可能還在
                finish(ctx, name, s);
                slot.failed(why, now);
                return;
            }
        }
    }
    // 終端機的 `uran agent --remote` 開著：結束後馬上接手 (可能剛登入或確認)
    let records = match agent::remote_servers(&ctx.path(home::STATE)) {
        Ok(r) => r,
        Err(e) => return slot.failed(End::Other(e.0), now),
    };
    let mut mine = records.iter().filter(|r| r.agent == name).peekable();
    if mine.peek().is_some() {
        if mine.any(|r| r.in_use()) {
            slot.failures = 0;
            slot.next = None;
            return slot.set("terminal", None);
        }
        // 上一個 daemon 或終端機留下的：先停止，同一個資料夾只能有一個 server
        if let Some(why) = agent::sweep_remote_servers(ctx).into_iter().next() {
            return slot.failed(End::Other(why), now);
        }
    }
    if slot.next.is_some_and(|t| now < t) {
        return;
    }
    if !matches!(slot.state, "login" | "setup" | "retry") {
        slot.set("starting", None);
    }
    let started = match slot.preparing.take() {
        None => {
            let (prepare, ctx, name) = (
                launch.prepare,
                super::web::fresh(ctx, ctx.cfg.clone()),
                name.to_string(),
            );
            slot.preparing = Some(std::thread::spawn(move || prepare(&ctx, &name)));
            return;
        }
        Some(p) if !p.is_finished() => {
            slot.preparing = Some(p);
            return;
        }
        Some(p) => p
            .join()
            .unwrap_or_else(|_| Err(Error::new("could not prepare the container")))
            .and_then(|()| (launch.start)(ctx, name)),
    };
    match started {
        Ok(s) => {
            slot.ids.push_back(s.id.clone());
            if slot.ids.len() > KEEP_IDS {
                slot.ids.pop_front();
            }
            slot.server = Some(s);
        }
        Err(e) => {
            dlog!("remote control of {name}: {}", sanitize::terminal_safe(&e.0));
            slot.failed(End::Other(e.0), Instant::now());
        }
    }
}

/// 準備 Agent 的資料夾與它的 Environment 的容器
fn prepare(ctx: &Context, name: &str) -> Result<()> {
    home::create_dirs_nofollow(&agent::workspace_path(&ctx.cfg)?, std::path::Path::new(name))?;
    services::ensure_environment(ctx, &entry(&ctx.cfg, name)?.environment)
}

/// 啟動 server：沒有終端機，要先登入、信任資料夾並同意啟用過 ([`End`])
fn start(ctx: &Context, name: &str) -> Result<Server> {
    let a = entry(&ctx.cfg, name)?;
    let env = a.environment.clone();
    let settings = settings_of(ctx, name)?;
    let secrets = super::env_secrets::values(&ctx.home, &ctx.cfg, &env)?;
    crate::claude::write_session_settings(&ctx.home, &ctx.cfg, name)?;
    let id = agent::new_session_id();
    let mut cmd = agent::exec_command(
        ctx.engine()?,
        &agent::Exec {
            env: &env,
            agent: name,
            session: &id,
            interactive: false,
            program: agent::Program::Remote,
            telemetry: ctx.cfg.agent.telemetry,
            lsp: &ctx.cfg.agent.lsp_languages(true),
            plugins: &crate::claude::installed_plugins(&ctx.home),
            model: a.model.as_deref(),
            secrets: &secrets,
        },
        &[],
    );
    let record = agent::record_only_server(&ctx.path(home::STATE), &id, &env, name, 1)?;
    // stdin 由 `Child` 持有、不寫入：server 不會讀到 EOF
    let spawned = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            record.stop(ctx, &env, &id);
            return Err(Error::io("exec claude remote-control", e));
        }
    };
    let output = Output::default();
    if let Some(o) = child.stdout.take() {
        output.read(o);
    }
    if let Some(e) = child.stderr.take() {
        output.read(e);
    }
    dlog!("remote control of {name}: started in environment {env}");
    Ok(Server {
        env,
        id,
        child,
        record,
        settings,
        changed: None,
        started: Instant::now(),
        output,
        session: None,
    })
}

/// 設定改變了，而且遠端對話安靜了 (或等太久)。移到別的 Environment 也算；讀不到設定時不動
fn should_restart(ctx: &Context, name: &str, s: &mut Server, now: Instant) -> bool {
    let same_env = entry(&ctx.cfg, name).is_ok_and(|a| a.environment == s.env);
    if same_env && settings_of(ctx, name).map_or(true, |now| now == s.settings) {
        s.changed = None;
        return false;
    }
    let since = *s.changed.get_or_insert(now);
    now.duration_since(since) >= CHANGE_MAX || !active(ctx, name, &s.id, QUIET)
}

/// server `id` 的遠端對話在 `window` 內有動作：hook 的回報，或 Claude Code 寫入 session 紀錄 (收到訊息、開始 tool 時)。
/// 同一個 Agent 的對話與終端機也寫在那裡：不算；終端機還沒回報過、分不出來時當成遠端的
fn active(ctx: &Context, name: &str, id: &str, window: Duration) -> bool {
    let Ok(store) = Store::open(&ctx.home) else {
        return true;
    };
    // 重新啟動後接回的對話以前屬於上一個 server：用量紀錄的 session 不同，但 hook 之後會以這個 id 回報
    let others = |claude: &str| {
        store.chat(claude).is_ok_and(|c| c.is_some()) || store.usage_from_other(name, claude, id).unwrap_or(false)
    };
    store
        .usage_reported_since(id, time::now_ms() - window.as_millis() as i64)
        .unwrap_or(true)
        || transcript::written_within(&agent::agent_claude_path(&ctx.home), name, window, others)
}

/// 遠端對話使用中時留著 session 紀錄 (停止系統、重建容器前會先問)，安靜 [`ACTIVE`] 後刪除
fn mark_session(ctx: &Context, name: &str, s: &mut Server) {
    if active(ctx, name, &s.id, ACTIVE) {
        if s.session.as_ref().is_none_or(|f| !f.exists()) {
            let label = agent::session_label(agent::SessionKind::Remote, name, &s.id, &s.env, None);
            s.session = agent::Session::record(&ctx.path(home::STATE), s.child.id(), &label)
                .inspect_err(|e| dlog!("remote control of {name}: {}", e.0))
                .ok();
        }
    } else if let Some(f) = s.session.take() {
        let _ = std::fs::remove_file(f);
    }
}

fn stop(ctx: &Context, name: &str, s: Server, why: &str) {
    dlog!("remote control of {name}: stopping ({why})");
    finish(ctx, name, s);
}

/// 停止容器內的 server 與容器引擎的 client，清掉紀錄
fn finish(ctx: &Context, name: &str, mut s: Server) {
    if !s.record.stop(ctx, &s.env, &s.id) {
        dlog!("remote: {}", agent::still_running(name, &s.env));
    }
    let _ = s.child.kill();
    let _ = s.child.wait();
    if let Some(f) = s.session {
        let _ = std::fs::remove_file(f);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::UsageEvent;

    /// 開了遠端控制的 Agent `name`；停止 server 一律成功
    fn setup(name: &str) -> (tempfile::TempDir, Context) {
        agent::TEST_STOPPED.set(Some(true));
        let tmp = tempfile::tempdir().unwrap();
        let home = home::Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::default();
        cfg.agent.remote_control = true;
        let entry = crate::agents::AgentEntry {
            remote: true,
            ..Default::default()
        };
        cfg.agents.insert(name.into(), entry);
        (tmp, Context::for_test(home, cfg))
    }

    /// 以 `sh -c script` 代替 server
    fn fake(script: &'static str) -> impl Fn(&Context, &str) -> Result<Server> {
        move |ctx, name| {
            let id = agent::new_session_id();
            let env = ctx.cfg.agents[name].environment.clone();
            let record = agent::record_remote_server(&ctx.path(home::STATE), &id, &env, name)?;
            let settings = settings_of(ctx, name)?;
            let mut child = std::process::Command::new("sh")
                .args(["-c", script])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let output = Output::default();
            output.read(child.stdout.take().unwrap());
            Ok(Server {
                record,
                settings,
                env,
                id,
                child,
                changed: None,
                started: Instant::now(),
                output,
                session: None,
            })
        }
    }

    /// 一次 tick；開始準備容器時再跑一次，讓 server 啟動
    fn run(ctx: &Context, slots: &mut BTreeMap<String, Slot>, start: &dyn Fn(&Context, &str) -> Result<Server>) {
        let launch = Launch {
            prepare: |_, _| Ok(()),
            start,
        };
        tick(ctx, slots, &launch);
        if slots.values().any(|s| s.preparing.is_some()) {
            wait(|| {
                slots
                    .values()
                    .all(|s| s.preparing.as_ref().is_none_or(|p| p.is_finished()))
            });
            tick(ctx, slots, &launch);
        }
    }

    fn state(name: &str) -> Option<&'static str> {
        status().get(name).map(|s| s.state)
    }

    fn wait(mut done: impl FnMut() -> bool) {
        for _ in 0..200 {
            if done() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out");
    }

    fn records(ctx: &Context) -> usize {
        agent::remote_servers(&ctx.path(home::STATE)).unwrap().len()
    }

    #[test]
    fn the_server_follows_the_setting() {
        let (_t, mut ctx) = setup("follow");
        let mut slots = BTreeMap::new();
        let start = fake("echo 'Open https://claude.ai/code?environment=env_1a'; exec sleep 60");
        run(&ctx, &mut slots, &start);
        assert_eq!((state("follow"), records(&ctx)), (Some("starting"), 1));
        wait(|| {
            run(&ctx, &mut slots, &start);
            state("follow") == Some("on")
        });
        assert!(any_on() && uses("default"));
        assert_eq!(slots["follow"].ids.len(), 1, "started once");
        let store = Store::open(&ctx.home).unwrap();
        let shown = view(&ctx, &store, &crate::commands::web::Masker::new(&[]), "follow");
        assert_eq!(shown.url.as_deref(), Some("https://claude.ai/code?environment=env_1a"));
        // 沒有遠端對話時不算 session：不擋 `uran stop`
        assert!(agent::live_session_list(&ctx.path(home::STATE)).is_empty());

        ctx.cfg.agents.get_mut("follow").unwrap().remote = false;
        let pid = slots["follow"].server.as_ref().unwrap().child.id();
        run(&ctx, &mut slots, &start);
        assert_eq!((state("follow"), records(&ctx), slots.len()), (None, 0, 0));
        assert!(!crate::lock::alive(pid), "the client is gone");
    }

    /// 一個 Agent 的容器準備很久時，別的 Agent 照常啟動，關閉也立即生效
    #[test]
    fn a_slow_container_does_not_hold_up_the_others() {
        let (_t, mut ctx) = setup("a-slow");
        let entry = ctx.cfg.agents["a-slow"].clone();
        ctx.cfg.agents.insert("b-fast".into(), entry);
        let start = fake("exec sleep 60");
        let launch = Launch {
            prepare: |_, name| {
                if name == "a-slow" {
                    std::thread::sleep(Duration::from_secs(5));
                }
                Ok(())
            },
            start: &start,
        };
        let mut slots = BTreeMap::new();
        let began = Instant::now();
        wait(|| {
            tick(&ctx, &mut slots, &launch);
            slots["b-fast"].server.is_some()
        });
        assert_eq!((state("a-slow"), records(&ctx)), (Some("starting"), 1));
        for a in ctx.cfg.agents.values_mut() {
            a.remote = false;
        }
        tick(&ctx, &mut slots, &launch);
        assert_eq!((slots.len(), records(&ctx), any_on()), (0, 0, false));
        assert!(began.elapsed() < Duration::from_secs(4));
    }

    /// 秘密跨過截短的位置時仍會遮蔽
    #[test]
    fn a_secret_across_the_cut_is_masked() {
        let (_t, ctx) = setup("cut");
        let secret = "s3cr3t-value-0123456789";
        let line = |pad: usize| format!("Error: {}{secret} tail", "p".repeat(pad));
        let store = Store::open(&ctx.home).unwrap();
        let mask = crate::commands::web::Masker::new(&[secret.to_string()]);
        for pad in (270..310).chain(1960..2010) {
            let mut slot = Slot::default();
            slot.failed(end_of(&line(pad)), Instant::now());
            publish("cut", "default", &slot);
            let shown = view(&ctx, &store, &mask, "cut").message.unwrap();
            assert!(!shown.contains("s3cr"), "{pad}: {shown}");
        }
    }

    #[test]
    fn a_missing_login_is_shown_and_retried_later() {
        let (_t, ctx) = setup("login");
        let mut slots = BTreeMap::new();
        let start = fake("echo 'Error: You must be logged in to use Remote Control.'; exit 1");
        wait(|| {
            run(&ctx, &mut slots, &start);
            state("login") == Some("login")
        });
        run(&ctx, &mut slots, &start);
        assert!(slots["login"].server.is_none(), "waits before the next try");
        assert_eq!(records(&ctx), 0);
        slots.get_mut("login").unwrap().next = None;
        run(&ctx, &mut slots, &start);
        assert!(slots["login"].server.is_some());
        assert_eq!(state("login"), Some("login"), "no flicker while trying again");
        finish(&ctx, "login", slots.remove("login").unwrap().server.unwrap());
    }

    /// 終端機的 `uran agent --remote` 開著時不啟動第二個；結束後馬上接手
    #[test]
    fn a_terminal_server_goes_first() {
        let (_t, ctx) = setup("term");
        let mut slots = BTreeMap::new();
        let start = fake("exec sleep 60");
        let dir = ctx.path(home::STATE);
        let terminal = agent::record_remote_server(&dir, "0123456789abcdef", "default", "term").unwrap();
        run(&ctx, &mut slots, &start);
        assert_eq!((state("term"), records(&ctx)), (Some("terminal"), 1));
        assert!(terminal.stop(&ctx, "default", "0123456789abcdef"));
        run(&ctx, &mut slots, &start);
        assert_eq!((state("term"), records(&ctx)), (Some("starting"), 1));
        finish(&ctx, "term", slots.remove("term").unwrap().server.unwrap());
    }

    /// 停不了上一個 daemon 留下的 server 時不啟動新的
    #[test]
    fn a_leftover_server_that_does_not_stop_blocks_a_new_one() {
        let (_t, ctx) = setup("left");
        let old = agent::record_remote_server(&ctx.path(home::STATE), "0123456789abcdef", "default", "left").unwrap();
        drop(old);
        let file = ctx.path(home::STATE).join("remote/0123456789abcdef");
        let past = std::time::SystemTime::now() - Duration::from_secs(120);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(past)
            .unwrap();
        agent::TEST_STOPPED.set(Some(false));
        let mut slots = BTreeMap::new();
        let start = fake("exec sleep 60");
        run(&ctx, &mut slots, &start);
        assert_eq!(state("left"), Some("retry"));
        assert!(slots["left"].server.is_none());
        agent::TEST_STOPPED.set(Some(true));
        slots.get_mut("left").unwrap().next = None;
        run(&ctx, &mut slots, &start);
        assert!(slots["left"].server.is_some() && !file.exists());
        finish(&ctx, "left", slots.remove("left").unwrap().server.unwrap());
    }

    /// 給 agent 的 secret 只在啟動時帶入：設定、換值、移除後要重新啟動。比對用的設定不含值；讀不到值時不啟動
    #[test]
    fn a_changed_agent_secret_restarts_the_server() {
        let (_t, mut ctx) = setup("tok");
        let before = settings_of(&ctx, "tok").unwrap();
        let secrets = [("SENTRY_TOKEN".to_string(), "Sentry".to_string())].into();
        ctx.cfg.environments.entry("default".into()).or_default().secrets = secrets;
        assert!(settings_of(&ctx, "tok").is_err(), "no value yet");
        let file = crate::secrets::env_file("default", "SENTRY_TOKEN");
        let mut seen = vec![before];
        for value in ["sntrys-0123456789", "sntrys-9876543210"] {
            crate::secrets::set(&ctx.home, &file, value).unwrap();
            let now = settings_of(&ctx, "tok").unwrap();
            assert!(!now.contains("sntrys") && !seen.contains(&now), "{now}");
            seen.push(now);
        }

        let mut slots = BTreeMap::new();
        let start = fake("exec sleep 60");
        run(&ctx, &mut slots, &start);
        let id = slots["tok"].server.as_ref().unwrap().id.clone();
        run(&ctx, &mut slots, &start);
        assert_eq!(slots["tok"].server.as_ref().unwrap().id, id, "nothing changed");
        crate::secrets::set(&ctx.home, &file, "sntrys-5555555555").unwrap();
        run(&ctx, &mut slots, &start);
        assert_ne!(slots["tok"].server.as_ref().unwrap().id, id);
        finish(&ctx, "tok", slots.remove("tok").unwrap().server.unwrap());
    }

    /// 加入 plugin 後不重建容器：server 要重新啟動才會載入
    #[test]
    fn an_added_or_updated_plugin_changes_the_server_settings() {
        let (_t, ctx) = setup("p");
        crate::claude::ensure(&ctx.home).unwrap();
        let before = settings_of(&ctx, "p").unwrap();
        let manifest = crate::claude::dir(&ctx.home).join("plugins/kit/.claude-plugin/plugin.json");
        std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        std::fs::write(manifest, "{}").unwrap();
        let added = settings_of(&ctx, "p").unwrap();
        assert_ne!(added, before);
        let mut files = crate::claude::read(&ctx.home).unwrap();
        crate::claude::replace(&ctx.home, &files).unwrap();
        let same = settings_of(&ctx, "p").unwrap();
        crate::claude::replace(&ctx.home, &files).unwrap();
        assert_eq!(settings_of(&ctx, "p").unwrap(), same, "nothing changed");
        files.push(("plugins/kit/commands/x.md".into(), b"new".to_vec()));
        crate::claude::replace(&ctx.home, &files).unwrap();
        assert_ne!(settings_of(&ctx, "p").unwrap(), same, "updated");
    }

    /// 設定改變時重新啟動；遠端對話正在進行時先等它安靜。對話有動作時留著 session 紀錄
    #[test]
    fn changed_settings_wait_for_a_quiet_chat() {
        let (_t, mut ctx) = setup("busy");
        let mut slots = BTreeMap::new();
        let start = fake("exec sleep 60");
        run(&ctx, &mut slots, &start);
        let id = slots["busy"].server.as_ref().unwrap().id.clone();
        let store = Store::open(&ctx.home).unwrap();
        let claude = "11111111-2222-4333-8444-555555555555";
        let ev = UsageEvent {
            kind: "tool".into(),
            tool: Some("Bash".into()),
            claude_session: Some(claude.into()),
            ..Default::default()
        };
        assert!(store.usage_add("busy", &id, &ev).unwrap());
        ctx.cfg.agents.get_mut("busy").unwrap().model = Some("opus".into());
        run(&ctx, &mut slots, &start);
        assert_eq!(slots["busy"].server.as_ref().unwrap().id, id, "a remote chat is active");
        let live = agent::live_session_list(&ctx.path(home::STATE));
        assert_eq!(
            (live.len(), live[0].kind, live[0].id.as_str()),
            (1, "remote", id.as_str())
        );

        // 對話列在 WebUI：標題是第一則訊息，秘密遮蔽
        let dir = agent::agent_claude_path(&ctx.home).join("projects/-workspace-busy");
        std::fs::create_dir_all(&dir).unwrap();
        let line = |v: serde_json::Value| format!("{v}\n");
        let text = [
            line(serde_json::json!({"type": "user", "isMeta": true, "message": {"content": "meta"}})),
            line(serde_json::json!({"type": "user", "message": {"content": "<command-name>/x</command-name>"}})),
            line(
                serde_json::json!({"type": "user", "message": {"content": [{"type": "text", "text": "fix hunter2secret"}]}}),
            ),
        ];
        std::fs::write(dir.join(format!("{claude}.jsonl")), text.concat()).unwrap();
        let mask = crate::commands::web::Masker::new(&["hunter2secret".to_string()]);
        let shown = view(&ctx, &store, &mask, "busy");
        assert_eq!(shown.chats.len(), 1);
        assert!(shown.chats[0].title.starts_with("fix ") && !shown.chats[0].title.contains("hunter2"));

        // 已回報在別的 session (例如剛關掉的終端機) 的對話不算這個 server 的；還沒回報的算
        let window = Duration::from_secs(600);
        let other = agent::new_session_id();
        assert!(!active(&ctx, "busy", &other, window));
        std::fs::write(dir.join("22222222-2222-4333-8444-555555555555.jsonl"), "").unwrap();
        assert!(active(&ctx, "busy", &other, window));

        // 一直有動作：等到上限就重新啟動
        let s = slots.get_mut("busy").unwrap().server.as_mut().unwrap();
        s.changed = Instant::now().checked_sub(CHANGE_MAX);
        assert!(s.changed.is_some());
        run(&ctx, &mut slots, &start);
        assert_ne!(slots["busy"].server.as_ref().unwrap().id, id);
        assert_eq!(slots["busy"].ids.len(), 2, "earlier chats stay listed");
        finish(&ctx, "busy", slots.remove("busy").unwrap().server.unwrap());
        assert!(agent::live_session_list(&ctx.path(home::STATE)).is_empty());
    }

    /// 總開關關閉：執行中的 server 停止、不再啟動；各 Agent 自己的設定保留，重新開啟後恢復
    #[test]
    fn the_main_switch_stops_every_server() {
        let (_t, mut ctx) = setup("all");
        let mut slots = BTreeMap::new();
        let start = fake("exec sleep 60");
        run(&ctx, &mut slots, &start);
        assert!(slots["all"].server.is_some() && uses("default"));
        // 另一個終端機的 `uran agent --remote` (持有紀錄的鎖)：總開關開著時不碰，關閉時也停止
        let (terminal, home_state) = (agent::new_session_id(), ctx.path(home::STATE));
        let record = agent::record_remote_server(&home_state, &terminal, "default", "all").unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(30);
        let file = home_state.join("remote").join(&terminal);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let asked = || agent::TEST_STOPS.with_borrow(|x| x.contains(&terminal));
        run(&ctx, &mut slots, &start);
        assert!(!asked());
        ctx.cfg.agent.remote_control = false;
        run(&ctx, &mut slots, &start);
        assert!(slots.is_empty() && state("all").is_none() && !uses("default"));
        assert!(asked());
        assert!(record.stop(&ctx, "default", &terminal));
        assert!(agent::remote_servers(&home_state).unwrap().is_empty());
        ctx.cfg.agent.remote_control = true;
        run(&ctx, &mut slots, &start);
        finish(&ctx, "all", slots.remove("all").unwrap().server.unwrap());
    }

    /// 遠端對話的內容：只能看列得出來的，秘密遮蔽，不跟隨 symlink，subagent 與 Claude Code 自己加的不列
    #[test]
    fn only_listed_remote_chats_can_be_read() {
        let (_t, ctx) = setup("logs");
        let mut slots = BTreeMap::new();
        run(&ctx, &mut slots, &fake("exec sleep 60"));
        let server = slots["logs"].server.as_ref().unwrap().id.clone();
        let store = Store::open(&ctx.home).unwrap();
        let claude = "11111111-2222-4333-8444-555555555555";
        let local = "22222222-2222-4333-8444-555555555555";
        let used = |session: &str, claude: &str| {
            let ev = UsageEvent {
                kind: "tool".into(),
                tool: Some("Bash".into()),
                claude_session: Some(claude.into()),
                ..Default::default()
            };
            assert!(store.usage_add("logs", session, &ev).unwrap());
        };
        used(&server, claude);
        // 終端機的 session：有紀錄，但不是遠端對話
        used(&agent::new_session_id(), local);
        let dir = agent::agent_claude_path(&ctx.home).join("projects/-workspace-logs");
        std::fs::create_dir_all(&dir).unwrap();
        let at = "2026-12-17T14:00:01Z";
        let lines = [
            serde_json::json!({"type": "user", "isMeta": true, "message": {"content": "meta"}}),
            serde_json::json!({"type": "user", "message": {"content": "<command-name>/x</command-name>"}}),
            serde_json::json!({"type": "user", "timestamp": at, "message": {"content": "fix hunter2secret"}}),
            serde_json::json!({"type": "user", "isCompactSummary": true, "message": {"content": "continued summary"}}),
            serde_json::json!({"type": "assistant", "isSidechain": true, "message": {"content": [{"type": "text", "text": "sub"}]}}),
            serde_json::json!({"type": "assistant", "message": {"content": [
                {"type": "thinking", "thinking": "hidden"},
                {"type": "text", "text": "using hunter2secret\u{202e}"},
                {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "echo hunter2secret"}}]}}),
            serde_json::json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "content": "hunter2secret"}]}}),
        ];
        let text = lines.iter().map(|l| format!("{l}\n")).collect::<String>() + "not json\n";
        for id in [claude, local] {
            std::fs::write(dir.join(format!("{id}.jsonl")), &text).unwrap();
        }
        let mask = crate::commands::web::Masker::new(&["hunter2secret".to_string()]);
        let read = |agent: &str, id: &str| log(&ctx, &store, &mask, agent, &ChatId::parse(id).unwrap());
        let got = read("logs", claude).unwrap();
        let kinds: Vec<_> = got.events.iter().map(|e| (e.seq, e.kind.as_str())).collect();
        assert_eq!(kinds, [(1, "user"), (2, "text"), (3, "tool_use"), (4, "tool_result")]);
        assert_eq!(got.events[0].ts_ms, 1_797_516_001_000);
        assert!(!got.truncated && got.title.starts_with("fix "));
        let json = serde_json::to_string(&got).unwrap();
        for hidden in [
            "hunter2",
            "\u{202e}",
            "hidden",
            "meta",
            "continued",
            "command-name",
            "\"sub\"",
        ] {
            assert!(!json.contains(hidden), "{hidden}");
        }
        // 別的 session、別的 Agent、沒開遠端控制的 Agent
        assert!(read("logs", local).is_err());
        assert!(read("other", claude).is_err());
        assert!(read("logs", "33333333-2222-4333-8444-555555555555").is_err());
        // agent 把紀錄換成 symlink：不跟隨
        let file = dir.join(format!("{claude}.jsonl"));
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(dir.join(format!("{local}.jsonl")), &file).unwrap();
        assert!(read("logs", claude).is_err());
        std::fs::remove_file(&file).unwrap();
        assert!(read("logs", claude).unwrap_err().contains("no longer"));
        // 太長：只留放得進一行回覆的最後幾個
        let big = |i: usize| {
            let text = format!("{i} {}", "x".repeat(60 * 1024));
            format!(
                "{}\n",
                serde_json::json!({"type": "user", "message": {"content": text}})
            )
        };
        std::fs::write(&file, (0..200).map(big).collect::<String>()).unwrap();
        let got = read("logs", claude).unwrap();
        assert!(got.truncated && got.events[0].seq == 1);
        assert!(got.events.last().unwrap().text.as_ref().unwrap().starts_with("199 "));
        assert!(serde_json::to_string(&got).unwrap().len() < uran_web_proto::wire::MAX_LINE);
        finish(&ctx, "logs", slots.remove("logs").unwrap().server.unwrap());
        // 關掉之後就看不到了
        status().remove("logs");
        assert!(read("logs", claude).is_err());
    }

    #[test]
    fn the_reason_comes_from_the_output() {
        for s in [
            "Error: Workspace not trusted. Please run `claude` in /workspace/main first",
            "(run it and answer y once; it won't ask again.)",
        ] {
            assert_eq!(end_of(s), End::Setup, "{s}");
        }
        for s in [
            "Error: You must be logged in to use Remote Control.\n\nRun `claude auth login`",
            "session expired, use /login",
        ] {
            assert_eq!(end_of(s), End::Login, "{s}");
        }
        assert_eq!(end_of("a\nError: boom\u{202E}\nbye"), End::Other("Error: boom?".into()));
        assert_eq!(end_of("a\nlast\n\n"), End::Other("last".into()));
        assert!(matches!(end_of(""), End::Other(m) if !m.is_empty()));
    }

    /// 網址來自容器：只收 claude.ai/code，繞過的寫法不收或截掉
    #[test]
    fn only_claude_code_urls_are_kept() {
        let ok = |s: &str| url_in(&plain(s));
        assert_eq!(
            ok("\u{1b}[1mhttps://claude.ai/code/session_1?x=1\u{1b}[0m now").as_deref(),
            Some("https://claude.ai/code/session_1?x=1")
        );
        for bad in [
            "https://claude.ai.evil.com/code",
            "https://claude.ai/codex",
            "http://claude.ai/code",
            "https://evil.com/?u=https:/claude.ai/code",
            "javascript:alert(1)",
        ] {
            assert_eq!(ok(bad), None, "{bad}");
        }
        assert_eq!(
            ok("https://claude.ai/code\"><script>").as_deref(),
            Some("https://claude.ai/code")
        );
        assert!(!remote_url_ok("https://claude.ai/code/%2e%2e"));
        assert!(!remote_url_ok("https://claude.ai/code@evil.com"));
        assert!(!remote_url_ok("https://claude.ai/code/\u{202E}"));
        assert!(!remote_url_ok("HTTPS://claude.ai/code"));
    }

    #[test]
    fn retries_slow_down_to_five_minutes() {
        let secs: Vec<u64> = [1, 2, 3, 5, 6, 40].iter().map(|n| backoff(*n).as_secs()).collect();
        assert_eq!(secs, [10, 20, 40, 160, 300, 300]);
    }

    /// 輸出只留最後一段，啟動時印的網址仍記得
    #[test]
    fn long_output_is_cut_but_the_url_is_kept() {
        let out = Output::default();
        out.add(b"https://claude.ai/code?environment=env_9\n");
        out.add(&vec![b'x'; OUTPUT * 2]);
        assert_eq!(out.text(), "", "the first line is cut");
        out.add(b"\nError: the last line");
        assert_eq!(out.text().trim(), "Error: the last line");
        assert_eq!(out.url().as_deref(), Some("https://claude.ai/code?environment=env_9"));
    }
}

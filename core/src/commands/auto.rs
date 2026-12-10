//! Auto：每個 Agent 各自開關 (到期時間)，core daemon 依 Agent 的規則把 queued 的任務交給它，在它的 Environment 的
//! 容器內以 headless 的 `claude -p` 執行。
//!
//! - 開關在 `~/.uran/state/auto.toml` 的 `[agents.<名稱>]` (只有主機可寫)；讀不到、格式錯誤或期間超過上限時視為關閉
//!   (fail closed)。沒有全域開關與每日上限
//! - 分派：任務依 id 先後，交給指定的 Agent，或依 `auto.order` 第一個規則符合的 Agent；它忙碌 (執行中的 session 數達到
//!   並行數，互動 session 也算) 時等它，不交給下一個
//! - 不受信任的 MR、Issue：先建立核准 (綁定任務內容與 MR 的 HEAD)，核准後照常分派
//! - 每次執行記在 `auto_runs` (開始、結束、結果)；提示只含任務 id 與類型，agent 照常經 miranda 使用 tools

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::daemon::{Env, LogWriter};
use super::{Context, agent, policy, services};
use crate::cli::AutoCmd;
use crate::config::{Config, MAX_AUTO_MINUTES};
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::lock::{self, Lock};
use crate::sanitize;
use crate::tasks::{Status, Store, Task};
use crate::time;

/// agent 的輸出 (`uran logs auto`)
pub const LOG_FILE: &str = "state/auto.log";
const FILE: &str = "auto.toml";
/// `auto.toml` 讀改寫的鎖檔 (`flock`；CLI 與 WebUI 同時開關不同 Agent 時不互相蓋掉)
const LOCK_FILE: &str = "auto.lock";
/// 等鎖的上限
const LOCK_WAIT: Duration = Duration::from_secs(10);
/// 提示開頭的標記：停止時以 `pkill -f` 找到容器內的 agent (`<MARKER> <session> `)
const MARKER: &str = "uran-auto-run";
/// daemon 檢查的間隔
pub const TICK: Duration = Duration::from_secs(10);
/// 容器內的 `timeout` 比 daemon 的期限多這麼久：daemon 先停止並寫下原因；daemon 不在時由 `timeout` 保證停止
const GRACE_SECS: u64 = 30;
/// agent 的一行輸出寫進 auto.log 的上限
const MAX_LINE: usize = 64 * 1024;
/// 不受信任的任務交給 Auto 之前的核准
pub const UNTRUSTED_ACTION: &str = "auto untrusted";

/// 一個 Agent 的開關期間
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Window {
    pub started_unix: u64,
    pub until_unix: u64,
}

impl Window {
    fn active(&self, now: u64) -> bool {
        now < self.until_unix
    }

    /// 期間必須在 0..=[`MAX_AUTO_MINUTES`] 分鐘之內 (被竄改成更長時視為關閉)
    fn ok(&self) -> bool {
        self.started_unix <= self.until_unix && self.until_unix - self.started_unix <= MAX_AUTO_MINUTES * 60
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    #[serde(default)]
    pub agents: BTreeMap<String, Window>,
}

fn now_unix() -> u64 {
    (time::now_ms() / 1000).max(0) as u64
}

/// 開關的狀態：不合規則的 Agent 名稱與期間略過
pub fn load(home: &Home) -> State {
    let mut s = home::read_state::<State>(home, FILE).unwrap_or_default();
    s.agents.retain(|n, w| agent::parse_name(n).is_ok() && w.ok());
    s
}

/// 開啟中的 Agent 與到期時間 (epoch 秒)
pub fn active(home: &Home) -> BTreeMap<String, u64> {
    let now = now_unix();
    load(home)
        .agents
        .into_iter()
        .filter(|(_, w)| w.active(now))
        .map(|(n, w)| (n, w.until_unix))
        .collect()
}

/// `auto.toml` 的讀改寫鎖 (`flock`，程序結束或 drop 時釋放)：其他程序或 thread 持有時短暫等待，
/// 逾時或開不了鎖檔時失敗 (不在沒鎖的情況下寫入)。鎖檔不跟隨 symlink
fn state_lock(home: &Home) -> Result<std::fs::File> {
    let dir = home::create_dirs_nofollow(&home.root, Path::new(home::STATE))?;
    let path = dir.join(LOCK_FILE);
    if let Err(e) = home::write_new_private(&path, b"")
        && std::fs::symlink_metadata(&path).is_err()
    {
        return Err(e);
    }
    let f = home::open_nofollow(&path)?;
    let start = Instant::now();
    loop {
        match f.try_lock() {
            Ok(()) => return Ok(f),
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < LOCK_WAIT => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(Error::new("auto.toml is being changed by another uran; try again"));
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(Error::io(path.display(), e)),
        }
    }
}

/// 開啟 (已開啟時以新的期間取代)：Agent 必須存在。回傳到期時間 (epoch 秒)
pub fn switch_on(cfg: &Config, home: &Home, agent: &str, minutes: u64) -> Result<u64> {
    check_minutes(minutes)?;
    if !cfg.agents.contains_key(agent) {
        return Err(Error::new(format!(
            "no agent {agent} (it is created by `uran agent {agent}`)"
        )));
    }
    let _lock = state_lock(home)?;
    let mut s = load(home);
    let now = now_unix();
    let until = now + minutes * 60;
    s.agents.insert(
        agent.to_string(),
        Window {
            started_unix: now,
            until_unix: until,
        },
    );
    home::write_state(home, FILE, &s)?;
    Ok(until)
}

/// 關閉 (`None` 為全部)；daemon 在下一輪停止執行中的 session，任務標為 failed。回傳關掉的 Agent
pub fn switch_off(home: &Home, agent: Option<&str>) -> Result<Vec<String>> {
    let _lock = state_lock(home)?;
    let mut s = load(home);
    let off: Vec<String> = match agent {
        Some(a) => s.agents.remove(a).map(|_| vec![a.to_string()]).unwrap_or_default(),
        None => std::mem::take(&mut s.agents).into_keys().collect(),
    };
    if s.agents.is_empty() {
        home::remove_state(home, FILE)?;
    } else {
        home::write_state(home, FILE, &s)?;
    }
    Ok(off)
}

fn check_minutes(minutes: u64) -> Result<()> {
    if (1..=MAX_AUTO_MINUTES).contains(&minutes) {
        Ok(())
    } else {
        Err(Error::new(format!("--minutes must be 1..={MAX_AUTO_MINUTES}")))
    }
}

pub fn run(ctx: &mut Context, cmd: AutoCmd) -> Result<()> {
    match cmd {
        AutoCmd::Start { agent, minutes, yes } => {
            let minutes = minutes.unwrap_or(ctx.cfg.auto.duration_minutes);
            start(ctx, &agent, minutes, yes)
        }
        AutoCmd::Stop { agent, all } => stop(ctx, agent.as_deref(), all),
        AutoCmd::Status => {
            println!("{}", status_text(ctx));
            Ok(())
        }
        AutoCmd::Rule { cmd } => rule(ctx, cmd),
        AutoCmd::Order { agents } => {
            let _lock = super::policy::lock_and_reload(ctx)?;
            let mut cfg = ctx.cfg.clone();
            cfg.auto.order = agents;
            cfg.check()?;
            cfg.save(&ctx.home)?;
            policy::audit(ctx, json!({"key": "auto.order", "op": "set", "value": cfg.auto.order}));
            ctx.cfg = cfg;
            println!(
                "dispatch order: {}",
                crate::agents::dispatch_order(&ctx.cfg.agents, &ctx.cfg.auto.order).join(", ")
            );
            Ok(())
        }
    }
}

fn start(ctx: &mut Context, name: &str, minutes: u64, yes: bool) -> Result<()> {
    check_minutes(minutes)?;
    let name = agent::parse_name(name)?.to_string();
    let a = ctx
        .cfg
        .agents
        .get(&name)
        .ok_or_else(|| Error::new(format!("no agent {name} (it is created by `uran agent {name}`)")))?
        .clone();
    if !yes {
        return Err(Error::new(format!(
            "for {minutes} min, {name} works unattended on queued tasks assigned to it or matching its rules (up to {} at a time, {} min each); \
             untrusted tasks and actions that need approval still need `uran approval`. Add --yes to confirm",
            a.auto.concurrency, a.auto.task_minutes
        )));
    }
    // 系統與 daemon 沒在執行時啟動 (同 `uran agent`)
    agent::prepare(ctx)?;
    let lock = Lock::wait_at(&ctx.path(lock::START_FILE), "another uran is starting services", 900)?;
    services::start_locked(ctx)?;
    services::ensure_daemon_or_warn(ctx);
    drop(lock);
    let until = switch_on(&ctx.cfg, &ctx.home, &name, minutes)?;
    policy::audit(
        ctx,
        json!({"key": "auto", "op": "start", "agent": name, "minutes": minutes}),
    );
    if super::daemon::running(ctx).ok().flatten().is_none() {
        eprintln!("[uran] warning: the core daemon is not running, so no task is started; see `uran logs daemon`");
    }
    services::warn_terms(ctx);
    println!(
        "auto on for {name} until {}; see `uran auto status`, `uran logs auto -f`; stop with `uran auto stop {name}`",
        time::friendly((until * 1000) as i64)
    );
    Ok(())
}

fn stop(ctx: &Context, agent: Option<&str>, all: bool) -> Result<()> {
    let agent = match (agent, all) {
        (Some(a), false) => Some(agent::parse_name(a)?),
        (None, true) => None,
        _ => return Err(Error::new("give an agent or --all")),
    };
    let off = switch_off(&ctx.home, agent)?;
    policy::audit(ctx, json!({"key": "auto", "op": "stop", "agent": agent.unwrap_or("*")}));
    // daemon 在下一輪 (最多 10 秒) 停止它啟動的 session；daemon 不在時直接停止容器內的
    if !off.is_empty() && super::daemon::running(ctx).ok().flatten().is_none() {
        match agent {
            // 只停這個 Agent 的執行 (auto_runs 中未結束的 session)；其他 Agent 的 Auto 不受影響
            Some(name) => {
                let env = ctx
                    .cfg
                    .agents
                    .get(name)
                    .map_or(crate::agents::DEFAULT_ENV.to_string(), |a| a.environment.clone());
                let runs = Store::open(&ctx.home)
                    .and_then(|s| s.auto_runs(true, 1000))
                    .unwrap_or_default();
                for r in runs.iter().filter(|r| r.agent == name) {
                    kill_in_container(ctx, &env, Some(&r.session));
                }
            }
            None => {
                for env in crate::agents::environment_names(&ctx.cfg.environments) {
                    kill_in_container(ctx, &env, None);
                }
            }
        }
    }
    println!(
        "{}",
        if off.is_empty() {
            "auto is already off".to_string()
        } else {
            format!(
                "auto stopped for {}; running sessions are stopped within 10 s (their tasks are marked failed)",
                off.join(", ")
            )
        }
    );
    Ok(())
}

/// `uran auto status`：開啟中的 Agent、執行中的任務
pub fn status_text(ctx: &Context) -> String {
    let on = active(&ctx.home);
    let running = Store::open(&ctx.home)
        .and_then(|s| s.auto_runs(true, 100))
        .unwrap_or_default();
    if on.is_empty() && running.is_empty() {
        return "auto: off (uran auto start <agent> --yes)".into();
    }
    let mut out = String::from("auto:");
    for (a, until) in &on {
        let n = running.iter().filter(|r| &r.agent == a).count();
        out.push_str(&format!(
            "\n  {a}: on until {}; {n} running",
            time::friendly((*until * 1000) as i64)
        ));
    }
    for r in running.iter().filter(|r| !on.contains_key(&r.agent)) {
        out.push_str(&format!("\n  {}: off (finishing task {})", r.agent, r.task_id));
    }
    if super::daemon::running(ctx).ok().flatten().is_none() {
        out.push_str("\n  (the core daemon is not running: uran start)");
    }
    out
}

/// `uran status` 的一行
pub fn status_line(ctx: &Context) -> String {
    let on = active(&ctx.home);
    if on.is_empty() {
        "auto: off".into()
    } else {
        format!("auto: on for {}", on.into_keys().collect::<Vec<_>>().join(", "))
    }
}

fn rule(ctx: &mut Context, cmd: crate::cli::AutoRuleCmd) -> Result<()> {
    use crate::cli::AutoRuleCmd;
    let _lock = match cmd {
        AutoRuleCmd::List { .. } => None,
        _ => Some(super::policy::lock_and_reload(ctx)?),
    };
    let mut cfg = ctx.cfg.clone();
    match cmd {
        AutoRuleCmd::List { agent } => {
            for (name, a) in &cfg.agents {
                if agent.as_deref().is_some_and(|x| x != name) {
                    continue;
                }
                println!(
                    "{name} (environment {}, {} at a time, {} min per task)",
                    a.environment, a.auto.concurrency, a.auto.task_minutes
                );
                if a.auto.rules.is_empty() {
                    println!("  (no rules)");
                }
                for (i, r) in a.auto.rules.iter().enumerate() {
                    println!("  {}: {}", i + 1, rule_text(r));
                }
            }
            return Ok(());
        }
        AutoRuleCmd::Add {
            agent,
            kind,
            project,
            group,
        } => {
            let a = cfg
                .agents
                .get_mut(&agent)
                .ok_or_else(|| Error::new(format!("no agent {agent}")))?;
            let projects = project
                .iter()
                .map(|p| match p.parse::<u64>() {
                    Ok(n) => crate::config::ProjectRef::Id(n),
                    Err(_) => crate::config::ProjectRef::Path(p.clone()),
                })
                .collect();
            a.auto.rules.push(crate::agents::AutoRule {
                kinds: kind,
                projects,
                groups: group,
            });
        }
        AutoRuleCmd::Remove { agent, index } => {
            let a = cfg
                .agents
                .get_mut(&agent)
                .ok_or_else(|| Error::new(format!("no agent {agent}")))?;
            if index == 0 || index > a.auto.rules.len() {
                return Err(Error::new(format!("{agent} has {} rules", a.auto.rules.len())));
            }
            a.auto.rules.remove(index - 1);
        }
        AutoRuleCmd::Limits {
            agent,
            concurrency,
            task_minutes,
        } => {
            let a = cfg
                .agents
                .get_mut(&agent)
                .ok_or_else(|| Error::new(format!("no agent {agent}")))?;
            if let Some(c) = concurrency {
                a.auto.concurrency = c;
            }
            if let Some(m) = task_minutes {
                a.auto.task_minutes = m;
            }
        }
    }
    cfg.check()?;
    cfg.save(&ctx.home)?;
    policy::audit(
        ctx,
        json!({"key": "agents", "op": "auto", "value": serde_json::to_value(&cfg.agents).unwrap_or_default()}),
    );
    ctx.cfg = cfg;
    println!("saved");
    Ok(())
}

/// 規則的一行說明
pub fn rule_text(r: &crate::agents::AutoRule) -> String {
    let mut scope: Vec<String> = r
        .projects
        .iter()
        .map(|p| match p {
            crate::config::ProjectRef::Id(n) => n.to_string(),
            crate::config::ProjectRef::Path(s) => s.clone(),
        })
        .collect();
    scope.extend(r.groups.iter().map(|g| format!("{g}/*")));
    format!(
        "{} in {}",
        r.kinds.join(", "),
        if scope.is_empty() {
            "the whole gitlab scope".to_string()
        } else {
            scope.join(", ")
        }
    )
}

/// 容器內以 `pkill -f` 停止 Auto 的 session (`session` 為 `None` 時全部)。只是保險：失敗只略過。
fn kill_in_container(ctx: &Context, env: &str, session: Option<&str>) {
    let Ok(engine) = ctx.engine() else { return };
    let pattern = match session {
        Some(s) => format!("{MARKER} {s} "),
        None => format!("{MARKER} "),
    };
    let _ = engine
        .cli()
        .args([
            "exec",
            &crate::agents::container(env),
            "pkill",
            "-TERM",
            "-f",
            "--",
            &pattern,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// 給 headless agent 的提示：只含 session、agent 名稱、任務 id、類型與時間 (不含任何外部文字)。
fn prompt(session: &str, agent: &str, id: i64, kind: &str, minutes: u64) -> String {
    let what = match kind {
        "mr" => "GitLab merge request",
        "issue" => "GitLab issue",
        _ => "task added by the user",
    };
    let how = if matches!(kind, "mr" | "issue") {
        "Use the uran MCP tools: checkout {\"id\": ID}, read CONTEXT.md and do what the trusted request asks, following \
         the managed rules. Reply on GitLab with comment."
            .replace("ID", &id.to_string())
    } else {
        "Read the task body (list_tasks shows it as claimed by you) and do what it asks, following the managed rules."
            .to_string()
    };
    format!(
        "[{MARKER} {session} {agent} task {id}] You are running unattended in uran Auto: nobody watches this session \
         and questions in your replies are not answered. Task {id} ({what}) in the uran Task List is already claimed by you ({agent}). \
         Work only on this task; do not claim other tasks. If list_tasks shows `questions` for task {id}, they are \
         your earlier ask_human questions with the user's answers: use them. {how} \
         If an action needs the user's approval, request it, say so in your reply and finish instead of waiting. \
         If you cannot go on without the user's answer, call ask_human {{\"id\": {id}, \"question\": …}} and end the \
         session (the task is queued for you again with the answer); if only a person can do it, call \
         request_human_takeover {{\"id\": {id}, \"reason\": …}} instead of complete_task. Otherwise finish with complete_task {{\"id\": {id}, \"status\": \"done\" or \"failed\", \"result\": a short summary}}. \
         You have {minutes} minutes."
    )
}

/// `claude` 的額外參數：LSP、plugin 與模型 (Agent 的 `model`)
struct Extras<'a> {
    lsp: &'a [&'a str],
    plugins: &'a [String],
    model: Option<&'a str>,
}

/// `timeout` 包住 `claude -p` (帶 Agent 的 Tool 權限)：daemon 不在 (重啟、停止) 時，容器內的 agent 也會在期限後停止。
fn agent_args(session: &str, agent: &str, id: i64, kind: &str, minutes: u64, x: Extras) -> Vec<OsString> {
    let Extras { lsp, plugins, model } = x;
    [
        "/usr/bin/timeout".to_string(),
        "-k".into(),
        "30s".into(),
        format!("{}s", minutes * 60 + GRACE_SECS),
        "claude".into(),
        "--settings".into(),
        format!(
            "{}/{agent}/{}",
            crate::claude::AGENTS_MOUNT,
            crate::claude::SESSION_SETTINGS
        ),
    ]
    .into_iter()
    .chain(agent::lsp_args(lsp))
    .chain(crate::claude::plugin_args(plugins))
    .chain(agent::model_args(model, &[]))
    .chain(["-p".into(), prompt(session, agent, id, kind, minutes)])
    .map(OsString::from)
    .collect()
}

/// 任務的類型 (Auto 規則用)：GitLab 的 `mr`、`issue`，手動新增的 `task`；其他 (repo) 為 `None`
pub fn task_kind(t: &Task) -> Option<&str> {
    match t.ext.as_ref() {
        None => Some("task"),
        Some(e) if matches!(e.kind.as_str(), "mr" | "issue") => Some(e.kind.as_str()),
        Some(_) => None,
    }
}

/// 任務要交給的 Agent：指定的，或依分派順序第一個規則符合的 (沒有時為 `None`)
pub fn target_agent(cfg: &Config, t: &Task) -> Option<String> {
    if let Some(a) = &t.assignee {
        return cfg.agents.contains_key(a).then(|| a.clone());
    }
    task_kind(t)?;
    crate::agents::dispatch_order(&cfg.agents, &cfg.auto.order)
        .into_iter()
        .find(|n| super::daemon::may_take(cfg, n, t))
}

/// 任務沒有交給 Auto 的原因 (WebUI 的 Auto 歷程)；會交給時為 `None`
pub fn waiting_reason(
    cfg: &Config,
    home: &Home,
    store: &Store,
    sessions: &[agent::LiveSession],
    t: &Task,
) -> Option<String> {
    if t.held {
        // ask_human 的任務也是保留中：等的是使用者的回答，不是核准
        let asked = store
            .questions(t.id)
            .is_ok_and(|qs| qs.iter().any(|q| q.answer.is_none()));
        return Some(if asked {
            "held (waiting for the user's answer: uran task questions)".into()
        } else {
            "held (waiting for the user's approval)".into()
        });
    }
    let Some(agent) = target_agent(cfg, t) else {
        return Some("no agent's rules match".into());
    };
    if !active(home).contains_key(&agent) {
        return Some(format!("{agent}: auto is off"));
    }
    if t.untrusted && untrusted_approval(store, t).is_none() {
        // 依最新的核准說明：還沒建立核准 (要先從 GitLab 取得 MR 的 HEAD) 時不說「等待核准」
        let latest = store.latest_approval(t.id, UNTRUSTED_ACTION).ok().flatten();
        return Some(match latest.as_ref().map(|a| a.status.as_str()) {
            Some("pending") => "untrusted: waiting for the user's approval".into(),
            Some("denied") if declined(store, t) => {
                "untrusted: the user denied unattended work (claim it in a session, or cancel it)".into()
            }
            _ => "untrusted: asking for the user's approval (needs the merge request's commit from GitLab)".into(),
        });
    }
    let busy = busy_count(store, sessions, &agent);
    let limit = cfg.agents.get(&agent).map_or(1, |a| a.auto.concurrency) as usize;
    if busy >= limit {
        return Some(format!("{agent} is busy ({busy}/{limit})"));
    }
    None
}

/// Agent 佔用的名額：執行中的 Auto 與互動 session
fn busy_count(store: &Store, sessions: &[agent::LiveSession], agent: &str) -> usize {
    // 查不到執行中的 Auto 時當作已滿 (fail closed：不超過並行上限)
    let Ok(runs) = store.auto_runs(true, 100) else {
        return usize::MAX;
    };
    let auto = runs.iter().filter(|x| x.agent == agent).count();
    auto + sessions
        .iter()
        .filter(|s| s.agent == agent && s.kind == "agent")
        .count()
}

/// 不受信任的任務的核准：已核准且內容沒變的核准 id
fn untrusted_approval(store: &Store, t: &Task) -> Option<i64> {
    let ap = store.latest_approval(t.id, UNTRUSTED_ACTION).ok().flatten()?;
    (ap.status == "approved").then_some(ap.id)
}

/// 使用者拒絕了這個任務的無人值守執行 (最新的核准是拒絕，且在任務最後一次送回佇列之後)：
/// Auto 不再請求 (只有任務內容或 MR 的 HEAD 改變、或使用者送回佇列後才再問)
fn declined(store: &Store, t: &Task) -> bool {
    store
        .latest_approval(t.id, UNTRUSTED_ACTION)
        .ok()
        .flatten()
        .is_some_and(|ap| ap.status == "denied" && store.decided_after_requeue(ap.id, t.id).unwrap_or(true))
}

/// 執行中的 Auto session 要不要因任務而停：任務已取消、被轉移或交給別人 (不再是這個 agent claim 中)。
/// 完成 (done、failed) 的讓 agent 自己結束；`ask_human` 後保留給自己的也讓它結束 (提示要它結束 session)
fn task_reason(t: Option<&Task>, agent: &str) -> Option<String> {
    let Some(t) = t else {
        return Some("auto: the task no longer exists".into());
    };
    match t.status {
        Status::Done | Status::Failed => None,
        Status::Claimed if t.claimed_by.as_deref() == Some(agent) => None,
        Status::Queued if t.held && t.assignee.as_deref() == Some(agent) => None,
        Status::Cancelled => Some("auto: the task was cancelled".into()),
        _ => Some(format!("auto: the task is no longer claimed by {agent}")),
    }
}

/// 核准綁定的內容：任務的標題、內文、GitLab 的對應與 MR 的 HEAD (有新的 commit 時要重新核准)
fn untrusted_hash(t: &Task, head: &str) -> String {
    crate::assets::sha256_hex(
        json!({"op": "auto untrusted", "task": t.id, "title": t.title, "body": t.body,
               "ext": t.ext, "head": head})
        .to_string()
        .as_bytes(),
    )
}

struct Run {
    agent: String,
    env: String,
    session: String,
    task: i64,
    run_id: i64,
    child: Child,
    started: Instant,
    limit: Duration,
    record: PathBuf,
}

/// daemon 端：執行中的 Auto session。
#[derive(Default)]
pub struct Runner {
    runs: Vec<Run>,
    cleaned: bool,
    /// 上一次因條款風險暫停的原因 (相同的只寫一次 log)
    held_by_terms: Option<String>,
    /// 使用者拒絕、內容也沒變的不受信任任務：任務 id → (拒絕的核准 id, 任務的 `updated`)，不再查 GitLab
    declined: BTreeMap<i64, (i64, String)>,
}

impl Runner {
    /// daemon 的 thread：每 [`TICK`] 執行一次 [`Runner::tick`]。
    pub fn serve(ctx: &Context, env: &Env) -> ! {
        let mut runner = Runner::default();
        if let Err(e) = super::daemon::auto_log_to(&ctx.path(LOG_FILE)) {
            dlog!("auto: {}", sanitize::terminal_safe(&e.0));
        }
        loop {
            if let Err(e) = Store::open(&ctx.home).and_then(|s| runner.tick(ctx, &s, env)) {
                dlog!("auto: {}", sanitize::terminal_safe(&e.0));
            }
            std::thread::sleep(TICK);
        }
    }

    fn tick(&mut self, ctx: &Context, store: &Store, env: &Env) -> Result<()> {
        // 設定每輪重讀 (規則、並行數、Environment 不必重啟 daemon)；讀不到時這輪不啟動 (fail closed)
        let cfg = Config::load_readonly(&ctx.home)?;
        if !self.cleaned {
            // 上一個 daemon 留下的：結束紀錄、任務標為 failed、容器內的 session 停止
            for r in store.auto_runs(true, 1000)? {
                let reason = "auto: the core daemon restarted";
                store.auto_run_end(r.run_id, reason)?;
                fail_task(store, env, &r.agent, r.task_id, reason);
            }
            for e in crate::agents::environment_names(&cfg.environments) {
                kill_in_container(ctx, &e, None);
            }
            self.cleaned = true;
        }
        let on = active(&ctx.home);
        // 停止 = 使用者關閉 (視窗從 auto.toml 移除)；到期只是不再啟動新任務，執行中的跑完 (最多 task_minutes)
        let kept: std::collections::BTreeSet<String> = load(&ctx.home).agents.into_keys().collect();
        self.reap(ctx, store, env, &kept);
        if on.is_empty() {
            return Ok(());
        }
        self.launch(ctx, store, env, &cfg, &on)
    }

    /// 結束的、超過時間的、被關掉的：收尾 (任務還是這個 agent claim 中的標為 failed)。
    fn reap(&mut self, ctx: &Context, store: &Store, env: &Env, kept: &std::collections::BTreeSet<String>) {
        let mut keep = Vec::new();
        for mut run in std::mem::take(&mut self.runs) {
            let reason = match run.child.try_wait() {
                Ok(Some(st)) => Some(format!("auto: the agent exited ({st})")),
                Err(e) => Some(format!("auto: lost the agent process: {e}")),
                Ok(None) => running_reason(kept.contains(&run.agent), run.started.elapsed(), run.limit).or_else(|| {
                    // 讀不到任務時這輪不判斷 (資料庫暫時忙碌)；任務被取消或轉走時停止，不跑到 task_minutes
                    match store.get(run.task) {
                        Ok(t) => task_reason(t.as_ref(), &run.agent),
                        Err(_) => None,
                    }
                }),
            };
            let Some(reason) = reason else {
                keep.push(run);
                continue;
            };
            if run.child.try_wait().ok().flatten().is_none() {
                let _ = run.child.kill();
                let _ = run.child.wait();
                kill_in_container(ctx, &run.env, Some(&run.session));
            }
            let _ = std::fs::remove_file(&run.record);
            // 結果：agent 完成的 (done、failed 與它寫的結果)，否則為上面的原因 (任務標為 failed)
            let result = match store.get(run.task) {
                Ok(Some(t)) if matches!(t.status, Status::Done | Status::Failed) => {
                    format!("{}: {}", t.status.as_str(), t.result.unwrap_or_default())
                }
                Ok(Some(t)) if t.status == Status::Claimed && t.claimed_by.as_deref() == Some(run.agent.as_str()) => {
                    fail_task(
                        store,
                        env,
                        &run.agent,
                        run.task,
                        &format!("{reason} without completing the task"),
                    );
                    format!("failed: {reason} without completing the task")
                }
                Ok(Some(t)) => format!("{}: {reason}", t.status.as_str()),
                _ => reason.clone(),
            };
            let _ = store.auto_run_end(run.run_id, &result);
            dlog!(
                "auto: {} finished task {} ({})",
                run.agent,
                run.task,
                sanitize::terminal_safe(&result)
            );
        }
        self.runs = keep;
    }

    fn launch(
        &mut self,
        ctx: &Context,
        store: &Store,
        env: &Env,
        cfg: &Config,
        on: &BTreeMap<String, u64>,
    ) -> Result<()> {
        let sessions = agent::live_session_list(&ctx.path(home::STATE));
        // 條款風險：每輪重讀設定與 Secret (移除 API key 立即套用 OAuth 的限制)
        let terms = crate::terms::Terms::load(&ctx.home);
        let mut held: Option<String> = None;
        let mut keyed: BTreeMap<String, bool> = BTreeMap::new();
        for task in store.list(false)? {
            if task.status != Status::Queued || task.held || task_kind(&task).is_none() {
                continue;
            }
            match terms_gate(&terms, &task, None) {
                Gate::Run => {}
                Gate::Hold(why) => {
                    held = Some(why);
                    continue;
                }
                Gate::Refuse(why) => {
                    // 觸發者已不在名單：不再執行，取消並記下原因
                    let _ = store.close(task.id, "uran", &why);
                    dlog!("auto: task {} not run: {}", task.id, sanitize::terminal_safe(&why));
                    continue;
                }
            }
            // GitLab 任務需要 oberon 連線 (checkout、留言)
            if task.ext.is_some() && !env.oberon.as_ref().is_some_and(|l| l.connected_now()) {
                continue;
            }
            let Some(name) = target_agent(cfg, &task) else { continue };
            if !on.contains_key(&name) {
                continue;
            }
            let Some(a) = cfg.agents.get(&name) else { continue };
            if busy_count(store, &sessions, &name) >= a.auto.concurrency as usize {
                continue;
            }
            let untrusted_ap = if task.untrusted {
                match self.check_untrusted(store, env, &task, &name)? {
                    Some(ap) => Some(ap),
                    None => continue,
                }
            } else {
                None
            };
            // 每輪重讀的設定 (daemon 啟動後新增的 Environment 也找得到)
            if let Err(e) = services::ensure_environment(&super::web::fresh(ctx, cfg.clone()), &a.environment) {
                dlog!("auto: environment {}: {}", a.environment, sanitize::terminal_safe(&e.0));
                continue;
            }
            // API key 且多人可觸發：容器要載入 API key (key 設定前建立、session 未結束而沿用的容器不執行)
            let key = needs_container_key(&terms, &task).then(|| {
                *keyed
                    .entry(a.environment.clone())
                    .or_insert_with(|| services::container_has_api_key(ctx, &a.environment))
            });
            if let Gate::Hold(why) = terms_gate(&terms, &task, key.map(|k| (a.environment.as_str(), k))) {
                held = Some(why);
                continue;
            }
            // 同一個 Environment 有互動 session 時，core 不把這個 Auto 的請求當成 Auto (容器內可冒用 session id)
            if needs_container_key(&terms, &task)
                && sessions
                    .iter()
                    .any(|s| s.environment == a.environment && s.kind != "auto")
            {
                held = Some(format!(
                    "Environment {} has an interactive session; GitLab tasks run only when no interactive session shares the container",
                    a.environment
                ));
                continue;
            }
            // 使用者或其他 agent 先 claim 了：換下一個
            if store.claim(task.id, &name).is_err() {
                continue;
            }
            if let Some(ap) = untrusted_ap {
                let _ = store.use_approval(ap);
            }
            let sid = agent::new_session_id();
            // 每一次執行都記錄：寫不進去時不啟動 (fail closed)，任務標為 failed
            let run_id = match store.auto_run_start(&name, task.id, &sid) {
                Ok(id) => id,
                Err(e) => {
                    fail_task(store, env, &name, task.id, "auto: could not record the start");
                    return Err(e);
                }
            };
            super::daemon::notify_claimed_state(store, env, task.id);
            let kind = task_kind(&task).unwrap_or("task").to_string();
            match spawn(
                ctx,
                cfg,
                &name,
                &a.environment,
                &sid,
                task.id,
                &kind,
                u64::from(a.auto.task_minutes),
                task.untrusted,
            ) {
                Ok((child, record)) => {
                    dlog!("auto: {name} started task {}", task.id);
                    self.runs.push(Run {
                        agent: name,
                        env: a.environment.clone(),
                        session: sid,
                        task: task.id,
                        run_id,
                        child,
                        started: Instant::now(),
                        limit: Duration::from_secs(u64::from(a.auto.task_minutes) * 60),
                        record,
                    });
                }
                Err(e) => {
                    let why = format!("auto: could not start the agent: {}", e.0);
                    fail_task(store, env, &name, task.id, &why);
                    let _ = store.auto_run_end(run_id, &format!("failed: {why}"));
                }
            }
        }
        if held != self.held_by_terms {
            if let Some(why) = &held {
                dlog!("auto: GitLab tasks are on hold: {}", sanitize::terminal_safe(why));
            }
            self.held_by_terms = held;
        }
        Ok(())
    }

    /// 不受信任的任務：已核准且內容 (MR 的 HEAD) 沒變時回傳核准；否則請使用者核准 (同一個內容只建立一次)
    fn check_untrusted(&mut self, store: &Store, env: &Env, t: &Task, agent: &str) -> Result<Option<i64>> {
        let latest = store.latest_approval(t.id, UNTRUSTED_ACTION)?;
        // 等使用者核准的期間不再查 GitLab (每輪都查會對每個等待中的 MR 每 10 秒打一次 API)
        if latest
            .as_ref()
            .is_some_and(|ap| ap.status == "pending" && ap.agent == agent)
        {
            return Ok(None);
        }
        // 使用者拒絕、而且已確認過內容沒變的：不再查 GitLab (任務送回佇列後 `updated` 會變)
        let denied = latest
            .as_ref()
            .filter(|ap| ap.status == "denied" && declined(store, t))
            .map(|ap| (ap.id, t.updated.clone()));
        if denied.is_some() && self.declined.get(&t.id) == denied.as_ref() {
            return Ok(None);
        }
        let head = match t.ext.as_ref() {
            Some(e) if e.kind == "mr" => {
                let Some(link) = env.oberon.as_ref() else {
                    return Ok(None);
                };
                match link.call(
                    "mr_info",
                    json!({"project": e.project_id.to_string(), "iid": e.iid}),
                    super::oberon::COMMENT_TIMEOUT,
                ) {
                    Ok(v) => v
                        .get("sha")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    Err(e) => {
                        // 取不到 HEAD 就不建立核准 (下一輪再試)；WebUI 的原因不顯示「等待核准」
                        dlog!(
                            "auto: task {}: could not read the merge request: {}",
                            t.id,
                            sanitize::terminal_safe(&e.0)
                        );
                        return Ok(None);
                    }
                }
            }
            _ => String::new(),
        };
        let hash = untrusted_hash(t, &head);
        if let Some(ap) = &latest
            && ap.status == "approved"
            && store
                .check_approved(ap.id, t.id, agent, UNTRUSTED_ACTION, &hash)
                .is_ok()
        {
            return Ok(Some(ap.id));
        }
        // 使用者拒絕了同樣的內容：不再請求 (拒絕要有效果；內容或 HEAD 改變時才再問)
        if let Some(ap) = &latest
            && denied.is_some()
            && store.approval_matches(ap.id, t.id, agent, UNTRUSTED_ACTION, &hash)?
        {
            self.declined.insert(t.id, (ap.id, t.updated.clone()));
            return Ok(None);
        }
        let summary = format!(
            "let {agent} handle untrusted task {} ({}) unattended{}",
            t.id,
            t.title.chars().take(200).collect::<String>(),
            if head.is_empty() {
                String::new()
            } else {
                format!(" at commit {head}")
            }
        );
        store.request_approval(t.id, agent, UNTRUSTED_ACTION, &hash, &summary, &head)?;
        Ok(None)
    }
}

/// Auto 啟動一筆任務前的條款風險判斷 ([`crate::terms`])
#[derive(Debug, PartialEq, Eq)]
enum Gate {
    Run,
    /// 暫停 (條件解除後照常執行)
    Hold(String),
    /// 不再執行 (觸發者已不在名單)
    Refuse(String),
}

/// API key 且多人可觸發的 GitLab 任務：要確認容器載入了 API key
fn needs_container_key(terms: &crate::terms::Terms, task: &Task) -> bool {
    task.ext.as_ref().is_some_and(|e| e.kind == "mr" || e.kind == "issue")
        && terms.auth == crate::terms::Auth::ApiKey
        && terms.many()
}

/// `key`：(Environment, 容器有沒有 API key)，只在 [`needs_container_key`] 時給
fn terms_gate(terms: &crate::terms::Terms, task: &Task, key: Option<(&str, bool)>) -> Gate {
    if let Err(e) = terms.check_run(task, true) {
        return if terms.author_refused(task) {
            Gate::Refuse(e.0)
        } else {
            Gate::Hold(e.0)
        };
    }
    match key {
        Some((env, false)) => Gate::Hold(crate::terms::missing_key_message(env)),
        None if needs_container_key(terms, task) => Gate::Hold("API key not checked".into()),
        _ => Gate::Run,
    }
}

/// 任務還是這個 agent claim 中的：標為 failed 並通知 GitLab
fn fail_task(store: &Store, env: &Env, agent: &str, id: i64, reason: &str) {
    if store.complete(id, agent, Status::Failed, reason).is_ok() {
        super::daemon::notify_failed_state(store, env, id);
    }
}

/// `cfg` 是這一輪重讀的設定；workspace 用 daemon 啟動時的 (與 agent 容器的掛載一致，改變時 daemon 會重啟)。
#[allow(clippy::too_many_arguments)]
fn spawn(
    ctx: &Context,
    cfg: &Config,
    name: &str,
    environment: &str,
    sid: &str,
    id: i64,
    kind: &str,
    minutes: u64,
    untrusted: bool,
) -> Result<(Child, PathBuf)> {
    let workspace = agent::workspace_path(&ctx.cfg)?;
    // agent 可能把資料夾換成 symlink：不跟隨 (fail closed)
    home::create_dirs_nofollow(&workspace, Path::new(name))?;
    crate::claude::write_session_settings(&ctx.home, cfg, name)?;
    let mut cmd = agent::exec_command(
        ctx.engine()?,
        &agent::Exec {
            env: environment,
            agent: name,
            session: sid,
            interactive: false,
            shell: true,
            telemetry: cfg.agent.telemetry,
            lsp: &[],
            plugins: &[],
            model: None,
        },
        // untrusted 任務不載入會執行 repo 程式的 LSP (C#)
        &agent_args(
            sid,
            name,
            id,
            kind,
            minutes,
            Extras {
                lsp: &cfg.agent.lsp_languages(!untrusted),
                plugins: &super::services::container_plugins(ctx, environment),
                model: cfg.agents.get(name).and_then(|a| a.model.as_deref()),
            },
        ),
    );
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| Error::io("exec agent", e))?;
    // 之後失敗時停止已啟動的 agent (不留下沒人追蹤的程序)
    let record = match agent::Session::record(
        &ctx.path(home::STATE),
        child.id(),
        &agent::session_label("auto", name, sid, environment, Some(id)),
    ) {
        Ok(s) => s,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            kill_in_container(ctx, environment, Some(sid));
            return Err(e);
        }
    };
    let tag = format!("[{name} #{id}] ");
    for out in [
        child
            .stdout
            .take()
            .map(|o| Box::new(o) as Box<dyn std::io::Read + Send>),
        child
            .stderr
            .take()
            .map(|o| Box::new(o) as Box<dyn std::io::Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let tag = tag.clone();
        std::thread::spawn(move || copy_lines(out, &tag, LogWriter::auto()));
    }
    Ok((child, record))
}

/// agent 的輸出逐行加上時間與前綴、清除控制字元後寫入 (一行一次寫入，不與其他 agent 交錯)。
/// 超過 [`MAX_LINE`] 的行截斷並繼續讀 (不停止讀取：pipe 塞住或關閉會讓 agent 卡住或結束)。
pub(super) fn copy_lines<R: std::io::Read, W: std::io::Write>(r: R, tag: &str, mut w: W) {
    copy_lines_at(r, tag, &mut w, &|| time::rfc3339(time::now_ms()));
}

fn copy_lines_at<R: std::io::Read, W: std::io::Write>(r: R, tag: &str, w: &mut W, now: &dyn Fn() -> String) {
    use std::io::{BufRead, Read};
    let mut reader = BufReader::new(r);
    loop {
        let (mut line, mut cut, mut eof) = (Vec::new(), false, false);
        // 一次最多讀 MAX_LINE + 1；沒遇到換行就丟掉其餘部分直到換行 (讀取錯誤視同結束)
        loop {
            let mut part = Vec::new();
            let n = Read::take(&mut reader, (MAX_LINE + 1) as u64)
                .read_until(b'\n', &mut part)
                .unwrap_or(0);
            if n == 0 {
                eof = true;
                break;
            }
            let done = part.last() == Some(&b'\n');
            if done {
                part.pop();
            }
            let room = MAX_LINE.saturating_sub(line.len());
            cut |= part.len() > room;
            line.extend_from_slice(&part[..part.len().min(room)]);
            if done {
                break;
            }
        }
        if eof && line.is_empty() && !cut {
            return;
        }
        let text = sanitize::terminal_safe(&String::from_utf8_lossy(&line));
        let mark = if cut { " … (truncated)" } else { "" };
        if w.write_all(format!("{} {tag}{}{mark}\n", now(), text.trim_end()).as_bytes())
            .is_err()
        {
            return;
        }
    }
}

/// 執行中的 agent 要不要停：使用者關閉 (視窗從 auto.toml 移除) 或超過任務時間。
/// 視窗到期只是不再啟動新任務，執行中的跑完 (最多 task_minutes)
fn running_reason(kept: bool, elapsed: Duration, limit: Duration) -> Option<String> {
    if !kept {
        Some("auto: stopped".to_string())
    } else if elapsed > limit {
        Some(format!("auto: timed out after {} minutes", limit.as_secs() / 60))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_does_not_stop_running_agents() {
        let (min, limit) = (Duration::from_secs(60), Duration::from_secs(30 * 60));
        assert_eq!(
            running_reason(true, min, limit),
            None,
            "window expired but still in auto.toml"
        );
        assert_eq!(running_reason(false, min, limit).as_deref(), Some("auto: stopped"));
        assert_eq!(
            running_reason(true, limit + min, limit).as_deref(),
            Some("auto: timed out after 30 minutes")
        );
    }

    #[test]
    fn window_is_bounded() {
        let w = |a, b| Window {
            started_unix: a,
            until_unix: b,
        };
        assert!(w(100, 100).ok());
        assert!(w(100, 100 + 1440 * 60).ok());
        // 被竄改成超過 24 小時、或倒過來：視為關閉
        assert!(!w(100, 100 + 1440 * 60 + 1).ok());
        assert!(!w(101, 100).ok());
        assert!(w(0, 10).active(9));
        assert!(!w(0, 10).active(10));
    }

    #[test]
    fn minutes_bounds() {
        assert!(check_minutes(0).is_err());
        assert!(check_minutes(1).is_ok());
        assert!(check_minutes(1440).is_ok());
        assert!(check_minutes(1441).is_err());
    }

    #[test]
    fn switches_are_per_agent_and_fail_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::default();
        assert!(switch_on(&cfg, &home, "main", 10).is_err(), "unknown agent");
        cfg.agents.insert("main".into(), crate::agents::AgentEntry::default());
        cfg.agents.insert("review".into(), crate::agents::AgentEntry::default());
        switch_on(&cfg, &home, "main", 10).unwrap();
        switch_on(&cfg, &home, "review", 1).unwrap();
        assert_eq!(active(&home).keys().collect::<Vec<_>>(), ["main", "review"]);
        assert_eq!(switch_off(&home, Some("main")).unwrap(), ["main"]);
        assert_eq!(active(&home).keys().collect::<Vec<_>>(), ["review"]);
        assert!(switch_off(&home, Some("main")).unwrap().is_empty());
        assert_eq!(switch_off(&home, None).unwrap(), ["review"]);
        assert!(active(&home).is_empty());
        let path = home.path(home::STATE).join(FILE);
        // 未知欄位、格式錯誤：全部關閉；不合規則的名稱、超過上限的期間：只略過那一筆
        for (bad, want) in [
            ("[agents.main]\nstarted_unix = 1\nuntil_unix = 61\nextra = 1\n", 0),
            ("nonsense", 0),
            ("[agents.main]\nstarted_unix = 1\nuntil_unix = 86402\n", 0),
            (
                "[agents.Bad]\nstarted_unix = 1\nuntil_unix = 61\n[agents.ok]\nstarted_unix = 1\nuntil_unix = 61\n",
                1,
            ),
        ] {
            std::fs::write(&path, bad).unwrap();
            assert_eq!(load(&home).agents.len(), want, "{bad}");
        }
        // symlink：不跟隨
        std::fs::remove_file(&path).unwrap();
        let target = tmp.path().join("elsewhere.toml");
        std::fs::write(&target, "[agents.main]\nstarted_unix = 1\nuntil_unix = 61\n").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(load(&home).agents.is_empty());
    }

    /// 同時開關不同 Agent (CLI 與 WebUI)：讀改寫有鎖，不會互相蓋掉
    #[test]
    fn concurrent_switches_do_not_lose_updates() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::default();
        let names: Vec<String> = (0..8).map(|i| format!("a{i}")).collect();
        for n in &names {
            cfg.agents.insert(n.clone(), crate::agents::AgentEntry::default());
        }
        std::thread::scope(|s| {
            for n in &names {
                let (cfg, home) = (&cfg, &home);
                s.spawn(move || {
                    for _ in 0..5 {
                        switch_on(cfg, home, n, 10).unwrap();
                    }
                });
            }
        });
        assert_eq!(active(&home).len(), names.len());
        std::thread::scope(|s| {
            for n in names.iter().skip(4) {
                let home = &home;
                s.spawn(move || switch_off(home, Some(n)).unwrap());
            }
        });
        assert_eq!(active(&home).keys().collect::<Vec<_>>(), ["a0", "a1", "a2", "a3"]);
        // 鎖檔是 symlink：拒絕 (不跟隨)
        let lock = home.path(home::STATE).join(LOCK_FILE);
        std::fs::remove_file(&lock).unwrap();
        std::os::unix::fs::symlink(tmp.path().join("elsewhere"), &lock).unwrap();
        assert!(switch_on(&cfg, &home, "a0", 10).is_err());
        assert!(!tmp.path().join("elsewhere").exists());
    }

    /// 執行中的 Auto session：任務被取消、轉移或交給別人時停止；完成、ask_human 後保留給自己的讓 agent 自己結束
    #[test]
    fn running_sessions_stop_when_the_task_is_taken_away() {
        let mut t = task(1, Some("mr"), 7, "g/p");
        t.status = Status::Claimed;
        t.claimed_by = Some("main".into());
        assert_eq!(task_reason(Some(&t), "main"), None);
        // 大小寫變形、前綴相同的名稱都不是同一個 agent
        for other in ["Main", "main2", "mai"] {
            assert!(task_reason(Some(&t), other).is_some(), "{other}");
        }
        let mut cancelled = t.clone();
        cancelled.status = Status::Cancelled;
        assert_eq!(
            task_reason(Some(&cancelled), "main").as_deref(),
            Some("auto: the task was cancelled")
        );
        let mut moved = t.clone();
        moved.claimed_by = Some("other".into());
        assert!(task_reason(Some(&moved), "main").is_some(), "claimed by another agent");
        // 轉移：回到 queued 並指定給對方
        let mut transferred = t.clone();
        (transferred.status, transferred.claimed_by, transferred.assignee) =
            (Status::Queued, None, Some("other".into()));
        assert!(task_reason(Some(&transferred), "main").is_some());
        // ask_human：保留並指定給自己 (提示要它結束 session)
        let mut asked = transferred.clone();
        (asked.held, asked.assignee) = (true, Some("main".into()));
        assert_eq!(task_reason(Some(&asked), "main"), None);
        asked.held = false;
        assert!(
            task_reason(Some(&asked), "main").is_some(),
            "queued again without a hold"
        );
        for done in [Status::Done, Status::Failed] {
            let mut d = t.clone();
            d.status = done;
            assert_eq!(task_reason(Some(&d), "main"), None);
        }
        assert!(task_reason(None, "main").is_some());
    }

    /// 等待原因：提問與核准分開；不受信任的任務依核准的狀態說明；使用者拒絕後不再每輪重新請求 (送回佇列後才再問)
    #[test]
    fn untrusted_tasks_respect_the_users_denial() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::default();
        cfg.agents.insert("main".into(), crate::agents::AgentEntry::default());
        switch_on(&cfg, &home, "main", 10).unwrap();
        let s = Store::open_at(&tmp.path().join("t.db"), None).unwrap();
        let reason = |id: i64| waiting_reason(&cfg, &home, &s, &[], &s.get(id).unwrap().unwrap()).unwrap_or_default();
        // ask_human：等的是回答
        let q = s.add_for("q", "", "user", Some("main")).unwrap();
        s.claim(q, "main").unwrap();
        let qid = s.ask(q, "main", "which one?").unwrap();
        assert!(reason(q).contains("answer"), "{}", reason(q));
        s.answer(qid, "this one", "user").unwrap();
        // 其他保留 (例如大 MR 的確認)：等的是核准
        let held = s.add_for("h", "", "user", Some("main")).unwrap();
        s.set_held(held, true).unwrap();
        assert!(reason(held).contains("approval"), "{}", reason(held));
        // 不受信任的 Issue
        let mut ext = task(0, Some("issue"), 7, "g/p").ext.unwrap();
        ext.web_url = "https://gitlab.example.com/g/p/-/issues/1".into();
        let (u, _) = s.add_external("issue", "", "gitlab", "k", &ext, true).unwrap();
        s.assign(u, Some("main"), "user").unwrap();
        assert!(reason(u).contains("asking"), "no approval yet: {}", reason(u));
        let mut runner = Runner::default();
        let env = super::super::daemon::Env::default();
        let check = |runner: &mut Runner| {
            runner
                .check_untrusted(&s, &env, &s.get(u).unwrap().unwrap(), "main")
                .unwrap()
        };
        let count = || s.approvals(true).unwrap().iter().filter(|a| a.task_id == u).count();
        assert_eq!(check(&mut runner), None);
        assert_eq!(count(), 1);
        assert!(reason(u).contains("waiting for the user's approval"), "{}", reason(u));
        let ap = s.latest_approval(u, UNTRUSTED_ACTION).unwrap().unwrap().id;
        s.decide(ap, false).unwrap();
        for _ in 0..3 {
            assert_eq!(check(&mut runner), None);
        }
        assert_eq!(count(), 1, "a denial is not asked again every tick");
        assert!(reason(u).contains("denied"), "{}", reason(u));
        // 新的 Runner (daemon 重啟) 也一樣
        assert_eq!(check(&mut Runner::default()), None);
        assert_eq!(count(), 1);
        // 使用者送回佇列：再問一次；核准後可以執行
        s.cancel(u).unwrap();
        std::thread::sleep(Duration::from_millis(2));
        s.requeue(u, "user").unwrap();
        s.assign(u, Some("main"), "user").unwrap();
        assert_eq!(check(&mut runner), None);
        assert_eq!(count(), 2);
        let ap2 = s.latest_approval(u, UNTRUSTED_ACTION).unwrap().unwrap().id;
        s.decide(ap2, true).unwrap();
        assert_eq!(check(&mut runner), Some(ap2));
    }

    fn task(id: i64, kind: Option<&str>, project: u64, path: &str) -> Task {
        Task {
            id,
            title: "t".into(),
            body: String::new(),
            source: "gitlab".into(),
            status: Status::Queued,
            claimed_by: None,
            created: String::new(),
            updated: String::new(),
            result: None,
            untrusted: false,
            ext: kind.map(|k| crate::tasks::External {
                kind: k.into(),
                project_id: project,
                iid: 1,
                note_id: None,
                author: "alice".into(),
                web_url: String::new(),
                path: path.into(),
                creator: "alice".into(),
            }),
            held: false,
            assignee: None,
        }
    }

    /// 條款風險 (繞過)：OAuth 多人暫停、觸發者不在名單的取消、API key 多人時容器沒有 key 暫停
    #[test]
    fn auto_follows_the_terms_gate() {
        use crate::terms::{Auth, Terms};
        let gl = |users: &[&str]| crate::config::GitlabConfig {
            trusted_users: users.iter().map(|s| s.to_string()).collect(),
            bot_username: "uran-bot".into(),
            ..Default::default()
        };
        let mr = task(1, Some("mr"), 7, "g/p");
        let mut bob = mr.clone();
        bob.ext.as_mut().unwrap().author = "bob".into();
        let plain = task(2, None, 0, "");
        // OAuth 一人
        let one = Terms::new(Auth::Oauth, &gl(&["alice", "uran-bot"]));
        assert_eq!(terms_gate(&one, &mr, None), Gate::Run);
        assert!(matches!(terms_gate(&one, &bob, None), Gate::Refuse(w) if w.contains("bob")));
        // OAuth 兩人：暫停 (不取消)
        let two = Terms::new(Auth::Oauth, &gl(&["alice", "bob"]));
        assert!(matches!(terms_gate(&two, &mr, None), Gate::Hold(w) if w.contains("有 2 人可觸發")));
        assert!(matches!(terms_gate(&two, &bob, None), Gate::Hold(_)));
        assert_eq!(terms_gate(&two, &plain, None), Gate::Run);
        // API key 兩人：容器有 key 才執行；沒有確認也不執行
        let key = Terms::new(Auth::ApiKey, &gl(&["alice", "bob"]));
        assert!(needs_container_key(&key, &bob) && !needs_container_key(&key, &plain));
        assert_eq!(terms_gate(&key, &bob, Some(("default", true))), Gate::Run);
        assert_eq!(
            terms_gate(&key, &bob, Some(("default", false))),
            Gate::Hold(crate::terms::missing_key_message("default"))
        );
        assert!(matches!(terms_gate(&key, &bob, None), Gate::Hold(_)));
        // API key 一人：不需要確認容器
        assert!(!needs_container_key(&Terms::new(Auth::ApiKey, &gl(&["alice"])), &mr));
    }

    #[test]
    fn dispatch_goes_to_the_first_matching_agent_in_order() {
        use crate::agents::{AgentEntry, AutoRule};
        let mut cfg = Config::default();
        let rule = |kinds: &[&str], groups: &[&str]| AutoRule {
            kinds: kinds.iter().map(|s| s.to_string()).collect(),
            groups: groups.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        };
        let mut a = AgentEntry::default();
        a.auto.rules = vec![rule(&["mr"], &["team"])];
        cfg.agents.insert("reviewer".into(), a);
        let mut b = AgentEntry::default();
        b.auto.rules = vec![rule(&["mr", "issue"], &[])];
        cfg.agents.insert("anyone".into(), b);
        let mut c = AgentEntry::default();
        c.auto.rules = vec![rule(&["task"], &[])];
        cfg.agents.insert("worker".into(), c);
        // 名稱順序 (沒有 auto.order)：anyone 在 reviewer 之前
        assert_eq!(
            target_agent(&cfg, &task(1, Some("mr"), 7, "team/app")).as_deref(),
            Some("anyone")
        );
        cfg.auto.order = vec!["reviewer".into()];
        assert_eq!(
            target_agent(&cfg, &task(1, Some("mr"), 7, "team/app")).as_deref(),
            Some("reviewer")
        );
        assert_eq!(
            target_agent(&cfg, &task(1, Some("mr"), 7, "other/app")).as_deref(),
            Some("anyone")
        );
        assert_eq!(
            target_agent(&cfg, &task(1, Some("issue"), 7, "team/app")).as_deref(),
            Some("anyone")
        );
        assert_eq!(target_agent(&cfg, &task(1, None, 0, "")).as_deref(), Some("worker"));
        // repo 任務不交給 Auto
        assert_eq!(target_agent(&cfg, &task(1, Some("repo"), 7, "team/app")), None);
        // 指定的 Agent：只交給它 (不看規則)；不存在的 Agent 不交給任何人
        let mut t = task(1, Some("issue"), 7, "team/app");
        t.assignee = Some("reviewer".into());
        assert_eq!(target_agent(&cfg, &t).as_deref(), Some("reviewer"));
        t.assignee = Some("ghost".into());
        assert_eq!(target_agent(&cfg, &t), None);
        cfg.agents.clear();
        assert_eq!(target_agent(&cfg, &task(1, Some("mr"), 7, "team/app")), None);
    }

    #[test]
    fn prompt_has_only_the_session_id_and_kind() {
        let sid = "0123456789abcdef";
        let p = prompt(sid, "reviewer", 12, "mr", 15);
        assert!(p.starts_with("[uran-auto-run 0123456789abcdef reviewer task 12] "));
        assert!(p.contains("GitLab merge request") && p.contains("15 minutes") && p.contains("checkout {\"id\": 12}"));
        assert!(prompt(sid, "x", 3, "issue", 1).contains("GitLab issue"));
        assert!(p.contains("ask_human {\"id\": 12,") && p.contains("request_human_takeover {\"id\": 12,"));
        // 回答後再啟動的 Auto：從 list_tasks 的 questions 拿到回答
        assert!(p.contains("If list_tasks shows `questions` for task 12"));
        assert!(prompt(sid, "x", 3, "task", 1).contains("task added by the user"));
        let args = agent_args(
            sid,
            "reviewer",
            12,
            "mr",
            15,
            Extras {
                lsp: &[],
                plugins: &[],
                model: None,
            },
        );
        let args: Vec<_> = args.iter().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(
            &args[..8],
            [
                "/usr/bin/timeout",
                "-k",
                "30s",
                "930s",
                "claude",
                "--settings",
                "/etc/uran/agents/reviewer/session.json",
                "-p"
            ]
        );
        assert_eq!(args.len(), 9);
    }

    /// LSP plugin 接在 --settings 之後、-p 之前；untrusted 任務不載入 C#；設定不合法時都不載入
    #[test]
    fn auto_lsp_plugins_skip_repo_code_for_untrusted() {
        let mut cfg = Config::default();
        cfg.agent.lsp = vec!["csharp".into(), "python".into()];
        let run = |untrusted: bool, cfg: &Config| -> Vec<String> {
            agent_args(
                "0123456789abcdef",
                "main",
                1,
                "mr",
                1,
                Extras {
                    lsp: &cfg.agent.lsp_languages(!untrusted),
                    plugins: &[],
                    model: None,
                },
            )
            .iter()
            .map(|a| a.to_str().unwrap().to_string())
            .collect()
        };
        let trusted = run(false, &cfg);
        assert_eq!(
            &trusted[7..12],
            [
                "--plugin-dir",
                "/opt/uran/lsp/python",
                "--plugin-dir",
                "/opt/uran/lsp/csharp",
                "-p"
            ]
        );
        let untrusted = run(true, &cfg);
        assert_eq!(&untrusted[7..10], ["--plugin-dir", "/opt/uran/lsp/python", "-p"]);
        // 使用者加入的 plugin 接在 LSP 之後
        let with = agent_args(
            "0123456789abcdef",
            "main",
            1,
            "mr",
            1,
            Extras {
                lsp: &[],
                plugins: &["review".into()],
                model: None,
            },
        );
        // Agent 的模型：-p 之前帶 --model
        let m = agent_args(
            "0123456789abcdef",
            "main",
            1,
            "mr",
            1,
            Extras {
                lsp: &[],
                plugins: &[],
                model: Some("opus"),
            },
        );
        let i = m.iter().position(|a| a == "--model").unwrap();
        assert_eq!(m[i + 1], "opus");
        assert!(i < m.iter().position(|a| a == "-p").unwrap());
        assert_eq!(&with[7..10], ["--plugin-dir", "/etc/uran/plugins/review", "-p"]);
        assert!(!untrusted.iter().any(|a| a.contains("csharp")));
        for bad in [
            vec!["CSharp".to_string()],
            vec!["csharp".into(), "csharp".into()],
            vec!["../csharp".into()],
        ] {
            cfg.agent.lsp = bad;
            assert!(!run(false, &cfg).iter().any(|a| a == "--plugin-dir"));
        }
    }

    #[test]
    fn output_lines_are_prefixed_and_cleaned() {
        let mut out = Vec::new();
        copy_lines_at(&b"ok\n\x1b[2Jbad\r\npartial"[..], "P ", &mut out, &|| "T".into());
        assert_eq!(String::from_utf8(out).unwrap(), "T P ok\nT P ?[2Jbad?\nT P partial\n");
    }

    #[test]
    fn long_lines_are_truncated_and_reading_continues() {
        let mut input = vec![b'a'; MAX_LINE];
        input.extend_from_slice(b"\n");
        input.extend(vec![b'b'; MAX_LINE + 1]);
        input.extend(vec![b'c'; 3 * MAX_LINE]);
        input.extend_from_slice(b"\nnext\n");
        let mut out = Vec::new();
        copy_lines_at(&input[..], "", &mut out, &|| "T".into());
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{}", lines.iter().map(|l| l.len()).sum::<usize>());
        // 剛好 MAX_LINE：不截斷
        assert_eq!(lines[0], format!("T {}", "a".repeat(MAX_LINE)));
        // MAX_LINE + 1 以上：截斷到 MAX_LINE 並標示，之後的行照常
        assert_eq!(lines[1], format!("T {} … (truncated)", "b".repeat(MAX_LINE)));
        assert_eq!(lines[2], "T next");
    }
}

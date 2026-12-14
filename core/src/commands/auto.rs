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
use std::io::BufReader;
use std::path::Path;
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
/// daemon 檢查的間隔
pub const TICK: Duration = Duration::from_secs(10);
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
    if plan_only(&a) {
        eprintln!("[uran] warning: {}", plan_only_reason(&name));
    }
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
                    super::chat::kill_in_container(ctx, &env, Some(&r.session));
                }
            }
            None => {
                for env in crate::agents::environment_names(&ctx.cfg.environments) {
                    super::chat::kill_in_container(ctx, &env, None);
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

/// 給 headless agent 的提示 (接在對話的標記之後)：只含 agent 名稱、任務 id、類型與時間 (不含任何外部文字)。
pub(super) fn prompt(agent: &str, id: i64, kind: &str, minutes: u64) -> String {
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
        "You are running unattended in uran Auto: nobody watches this session \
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

/// Agent 的 `permission_mode` 是 `plan`：只能提出計畫、不能改檔，無人值守的任務一定做不完，Auto 不交給它
pub fn plan_only(a: &crate::agents::AgentEntry) -> bool {
    a.permission_mode.as_deref() == Some("plan")
}

/// [`plan_only`] 的 Agent 不交給 Auto 的原因 (WebUI 的等待原因、`uran auto start` 的警告)
pub fn plan_only_reason(agent: &str) -> String {
    format!("{agent}: permission_mode is plan, which cannot finish a task unattended; Auto does not start it")
}

/// 任務沒有交給 Auto 的原因 (WebUI 的 Auto 歷程)；會交給時為 `None`。
/// `gitlab`：oberon 已連線 (GitLab 任務要它才能 checkout、留言)。與 [`Runner::launch`] 跳過的情況一致；
/// 容器的掛載、managed 設定不符等要實際啟動才知道的不在這裡
pub fn waiting_reason(cfg: &Config, home: &Home, store: &Store, t: &Task, gitlab: bool) -> Option<String> {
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
    let entry = cfg.agents.get(&agent)?;
    if plan_only(entry) {
        return Some(plan_only_reason(&agent));
    }
    if t.ext.is_some() && !gitlab {
        return Some("the GitLab connector (oberon) is not connected".into());
    }
    match super::decoy::locks(home) {
        Ok(l) if l.contains_key(&entry.environment) => {
            return Some(format!(
                "Environment {} is locked by a decoy file; check the audit log, then uran decoy ack {}",
                entry.environment, entry.environment
            ));
        }
        Ok(_) => {}
        Err(_) => return Some("cannot read the decoy locks".into()),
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
    let busy = busy_count(store, &agent);
    let limit = entry.auto.concurrency as usize;
    if busy >= limit {
        return Some(format!("{agent} is busy ({busy}/{limit})"));
    }
    None
}

/// Agent 佔用的 Auto 名額：Auto 自己開始、執行中的。使用者開的 (`uran agent`、WebUI 的對話與立即開始) 不算，
/// 也不受 `auto.concurrency` 限制
pub(super) fn busy_count(store: &Store, agent: &str) -> usize {
    // 查不到時當作已滿 (fail closed：不超過並行上限)
    store.auto_busy(agent).unwrap_or(usize::MAX)
}

/// 不受信任的任務的核准：已核准且內容沒變的核准 id
pub(super) fn untrusted_approval(store: &Store, t: &Task) -> Option<i64> {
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
pub(super) fn task_reason(t: Option<&Task>, agent: &str) -> Option<String> {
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

/// 執行中的 Auto 任務：回合的程序在對話的執行環境 ([`super::chat`])，這裡只收尾任務
pub(super) struct Run {
    pub agent: String,
    pub task: i64,
    pub run_id: i64,
    pub chat: String,
    pub turn: i64,
    /// 在 WebUI 立即開始的：Auto 關閉時不停止
    pub manual: bool,
}

/// WebUI 立即開始的任務：交給 Auto 的 thread 收尾 (下一輪取走)
static ADOPT: std::sync::Mutex<Vec<Run>> = std::sync::Mutex::new(Vec::new());

pub(super) fn adopt(run: Run) {
    ADOPT.lock().unwrap_or_else(|e| e.into_inner()).push(run);
}

/// daemon 端：執行中的 Auto session。
#[derive(Default)]
pub struct Runner {
    runs: Vec<Run>,
    /// 上一次因條款風險暫停的原因 (相同的只寫一次 log)
    held_by_terms: Option<String>,
    /// 使用者拒絕、內容也沒變的不受信任任務：任務 id → (拒絕的核准 id, 任務的 `updated`)，不再查 GitLab
    declined: BTreeMap<i64, (i64, String)>,
    /// 啟動前查過的 MR／Issue 狀態：任務 id → (查的時間, 開啟中)。[`STATE_RETRY`] 內不再查 GitLab
    /// (其他條件讓任務一直等待時，不會每輪都查)；讀不到的這段時間內不啟動
    state_checked: BTreeMap<i64, (Instant, bool)>,
}

/// 同一個任務的 MR／Issue 狀態再查的間隔
const STATE_RETRY: Duration = Duration::from_secs(60);

/// oberon `mr_info`／`issue_info` 的結果：開啟中 `Ok(None)`；已合併、關閉等 `Ok(Some(狀態))`。
/// iid 不符、沒有狀態或狀態格式不對時 `Err` (不啟動，fail closed)
fn closed_state(iid: u64, v: &serde_json::Value) -> Result<Option<String>> {
    let invalid = || Error::new("oberon: invalid state of the merge request or issue");
    if v.get("iid").and_then(serde_json::Value::as_u64) != Some(iid) {
        return Err(invalid());
    }
    match v.get("state").and_then(serde_json::Value::as_str) {
        Some("opened") => Ok(None),
        Some(s) if (1..=20).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') => {
            Ok(Some(s.to_string()))
        }
        _ => Err(invalid()),
    }
}

/// Auto 啟動 GitLab 任務前確認 MR／Issue 仍開啟 (排隊期間合併或關閉的不再開 session)
fn item_closed(env: &Env, e: &crate::tasks::External) -> Result<Option<String>> {
    let link = env
        .oberon
        .as_ref()
        .ok_or_else(|| Error::new("GitLab connector is not running"))?;
    let op = if e.kind == "mr" { "mr_info" } else { "issue_info" };
    let v = link.call(
        op,
        json!({"project": e.project_id.to_string(), "iid": e.iid}),
        super::oberon::COMMENT_TIMEOUT,
    )?;
    closed_state(e.iid, &v)
}

/// daemon 啟動時 (其他 thread 啟動前，見 `daemon::run`)：上一個 daemon 留下、未結束的執行結束紀錄。
/// 任務仍由那個 Agent claim 中的送回佇列一次 (之後照常分派)；已因重啟送回過的與「立即開始」的標為 failed。
/// 容器內的 session 由 [`super::chat::recover`] 停止。之後才開始的執行 (Auto、立即開始) 不受影響
pub(super) fn recover(store: &Store, env: &Env) -> Result<()> {
    for r in store.auto_runs(true, 1000)? {
        let reason = "auto: the core daemon restarted";
        store.auto_run_end(r.run_id, reason)?;
        // 使用者以「立即開始」開始的：不送回 Auto 的佇列 (不在無人看著時重跑)
        if r.by_user {
            fail_task(store, env, &r.agent, r.task_id, reason);
            continue;
        }
        match store.requeue_interrupted(r.task_id, &r.agent) {
            Ok(true) => {
                log_line(&format!("[{} #{}] queued again: {reason}", r.agent, r.task_id));
                dlog!("auto: task {} queued again after the restart", r.task_id);
            }
            Ok(false) => fail_task(store, env, &r.agent, r.task_id, reason),
            Err(e) => {
                dlog!("auto: task {}: {}", r.task_id, sanitize::terminal_safe(&e.0));
                fail_task(store, env, &r.agent, r.task_id, reason);
            }
        }
    }
    Ok(())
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
        let on = active(&ctx.home);
        // 停止 = 使用者關閉 (視窗從 auto.toml 移除)；到期只是不再啟動新任務，執行中的跑完 (最多 task_minutes)
        let kept: std::collections::BTreeSet<String> = load(&ctx.home).agents.into_keys().collect();
        self.reap(ctx, store, env, &kept);
        if on.is_empty() {
            return Ok(());
        }
        self.launch(ctx, store, env, &cfg, &on)
    }

    /// 結束的、被關掉的、任務被拿走的：收尾 (任務還是這個 agent claim 中的標為 failed)。逾時由對話的執行環境停止
    fn reap(&mut self, _ctx: &Context, store: &Store, env: &Env, kept: &std::collections::BTreeSet<String>) {
        let adopted: Vec<Run> = std::mem::take(&mut *ADOPT.lock().unwrap_or_else(|e| e.into_inner()));
        for r in &adopted {
            super::daemon::notify_claimed_state(store, env, r.task);
        }
        self.runs.extend(adopted);
        let mut keep = Vec::new();
        for run in std::mem::take(&mut self.runs) {
            let reason = match super::chat::take_outcome(&run.chat, run.turn) {
                Some(o) => match (o.stopped, o.error) {
                    (_, Some(e)) => format!("auto: {e}"),
                    (Some(s), None) => format!("auto: {s}"),
                    (None, None) => "auto: the agent finished".to_string(),
                },
                None if super::chat::running(&run.chat) => {
                    let why =
                        running_reason(kept.contains(&run.agent), run.manual).or_else(|| match store.get(run.task) {
                            // 讀不到任務時這輪不判斷 (資料庫暫時忙碌)
                            Ok(t) => task_reason(t.as_ref(), &run.agent),
                            Err(_) => None,
                        });
                    if let Some(why) = why {
                        super::chat::stop(&run.chat, Some(why.trim_start_matches("auto: ")));
                    }
                    keep.push(run);
                    continue;
                }
                None => "auto: lost the agent process".to_string(),
            };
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
            log_line(&format!("[{} #{}] finished: {result}", run.agent, run.task));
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
        self.state_checked.retain(|_, (at, _)| at.elapsed() < STATE_RETRY);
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
            if plan_only(a) || busy_count(store, &name) >= a.auto.concurrency as usize {
                continue;
            }
            // 存檔後收緊的 GitLab 設定 (範圍、排除、信任的人、類型開關)：不再符合的任務不啟動 (留在佇列，放寬並重啟後再跑)
            if let Some(e) = &task.ext
                && super::daemon::still_allowed(&env.gitlab(), &task.source, e).is_err()
            {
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
            // 排隊期間 MR 已合併或關閉、Issue 已關閉：取消，不開 session (不留言、不改 label)。
            // 在不受信任任務的核准之後才查 (等使用者核准的期間不查 GitLab)。
            // 讀不到狀態時這輪不啟動 (fail closed)，同一個任務 [`STATE_RETRY`] 後再查
            if let Some(e) = task.ext.as_ref().filter(|e| e.kind == "mr" || e.kind == "issue") {
                let opened = match self.state_checked.get(&task.id) {
                    Some((_, opened)) => *opened,
                    None => match item_closed(env, e) {
                        Ok(None) => true,
                        Ok(Some(state)) => {
                            let what = if e.kind == "mr" { "merge request" } else { "issue" };
                            let why = format!("auto: the {what} is {state}; not started");
                            let _ = store.close(task.id, "uran", &why);
                            dlog!("auto: task {} not run: the {what} is {state}", task.id);
                            continue;
                        }
                        Err(err) => {
                            dlog!(
                                "auto: task {}: could not read the state on GitLab: {}",
                                task.id,
                                sanitize::terminal_safe(&err.0)
                            );
                            false
                        }
                    },
                };
                self.state_checked.entry(task.id).or_insert((Instant::now(), opened));
                if !opened {
                    continue;
                }
            }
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
            // 同一個 Environment 有互動 session 時，core 不把這個 Auto 的請求當成 Auto (容器內可冒用 session id)；
            // WebUI 對話的回合不算 ([`agent::LiveSession::demotes_auto`])
            if needs_container_key(&terms, &task)
                && sessions
                    .iter()
                    .any(|s| s.environment == a.environment && s.demotes_auto())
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
            match start_turn(ctx, cfg, store, &name, &task, &kind, &sid, run_id, "auto", false) {
                Ok(run) => {
                    dlog!("auto: {name} started task {}", task.id);
                    self.runs.push(run);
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

/// 任務的回合 (Auto 與 WebUI 的立即開始)：`chat` 為 `None` 時建立來源為 `origin` 的新對話，否則接續那段對話。
/// 呼叫端已 claim 任務並記下 `auto_runs`；`cfg` 是這一輪重讀的設定
#[allow(clippy::too_many_arguments)]
pub(super) fn start_turn(
    ctx: &Context,
    cfg: &Config,
    store: &Store,
    agent: &str,
    task: &Task,
    kind: &str,
    sid: &str,
    run_id: i64,
    origin: &str,
    web: bool,
) -> Result<Run> {
    start_turn_in(ctx, cfg, store, agent, task, kind, sid, run_id, origin, web, None)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn start_turn_in(
    ctx: &Context,
    cfg: &Config,
    store: &Store,
    agent: &str,
    task: &Task,
    kind: &str,
    sid: &str,
    run_id: i64,
    origin: &str,
    web: bool,
    chat: Option<&str>,
) -> Result<Run> {
    let a = cfg
        .agents
        .get(agent)
        .ok_or_else(|| Error::new(format!("no agent {agent}")))?;
    let chat = match chat {
        Some(id) => {
            store.chat_set_task(id, task.id)?;
            store.chat(id)?.ok_or_else(|| Error::new("no such chat"))?
        }
        None => store.chat_create(
            &super::chat::new_uuid()?,
            agent,
            &a.environment,
            origin,
            Some(task.id),
            &super::chat::masked_title(&task.title),
        )?,
    };
    store.auto_run_chat(run_id, &chat.id)?;
    log_line(&format!("[{agent} #{}] started (chat {})", task.id, chat.id));
    super::chat::begin(
        ctx,
        cfg,
        super::chat::Spec {
            chat: &chat,
            session: sid.to_string(),
            kind: "auto",
            web,
            user_text: None,
            prompt: prompt(agent, task.id, kind, super::chat::turn_minutes(cfg, a, web)),
            task: Some(task.id),
            // 接續的對話曾經處理過不受信任的任務時，受信任的任務也當不受信任 (上下文已被污染)
            untrusted: task.untrusted || chat.untrusted,
            from: None,
            notice: None,
        },
    )?;
    Ok(Run {
        agent: agent.to_string(),
        task: task.id,
        run_id,
        chat: chat.id.clone(),
        turn: chat.turn + 1,
        manual: web,
    })
}

/// `uran logs auto`：每次執行的開始與結束 (agent 的輸出在對話裡)
fn log_line(s: &str) {
    use std::io::Write;
    let line = format!("{} {}\n", time::rfc3339(time::now_ms()), sanitize::terminal_safe(s));
    let _ = LogWriter::auto().write_all(line.as_bytes());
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

/// 執行中的 agent 要不要停：使用者關閉 Auto (視窗從 auto.toml 移除)。視窗到期只是不再啟動新任務，
/// 執行中的跑完 (最多 task_minutes，由對話的執行環境停止)；WebUI 立即開始的不受 Auto 開關影響
fn running_reason(kept: bool, manual: bool) -> Option<String> {
    (!kept && !manual).then(|| "auto: stopped".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_does_not_stop_running_agents() {
        assert_eq!(
            running_reason(true, false),
            None,
            "window expired but still in auto.toml"
        );
        assert_eq!(running_reason(false, false).as_deref(), Some("auto: stopped"));
        assert_eq!(running_reason(false, true), None, "started from the WebUI");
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
        let reason = |id: i64| waiting_reason(&cfg, &home, &s, &s.get(id).unwrap().unwrap(), true).unwrap_or_default();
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

    /// 等待原因與 launch 跳過的情況一致：permission_mode 為 plan、oberon 沒連線 (GitLab 任務)、Environment 被誘餌鎖住、
    /// 誘餌鎖讀不到 (fail closed)
    #[test]
    fn waiting_reasons_follow_the_launch_skips() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::default();
        cfg.agents.insert("main".into(), crate::agents::AgentEntry::default());
        switch_on(&cfg, &home, "main", 10).unwrap();
        let s = Store::open_at(&tmp.path().join("t.db"), None).unwrap();
        let manual = s.add_for("m", "", "user", Some("main")).unwrap();
        let mut ext = task(0, Some("issue"), 7, "g/p").ext.unwrap();
        ext.web_url = "https://gitlab.example.com/g/p/-/issues/1".into();
        let (gl, _) = s.add_external("issue", "", "gitlab", "k", &ext, false).unwrap();
        s.assign(gl, Some("main"), "user").unwrap();
        let reason =
            |cfg: &Config, id: i64, gitlab: bool| waiting_reason(cfg, &home, &s, &s.get(id).unwrap().unwrap(), gitlab);
        assert_eq!(reason(&cfg, manual, false), None, "manual tasks do not need oberon");
        assert_eq!(reason(&cfg, gl, true), None);
        assert!(reason(&cfg, gl, false).unwrap().contains("oberon"));
        // plan：手動與 GitLab 的任務都不交給它
        let mut plan = cfg.clone();
        plan.agents.get_mut("main").unwrap().permission_mode = Some("plan".into());
        for id in [manual, gl] {
            assert_eq!(reason(&plan, id, true), Some(plan_only_reason("main")));
        }
        // 誘餌鎖：鎖住這個 Agent 的 Environment 時等待；鎖住別的不影響；讀不到時也等待
        let locks = home.path(home::STATE).join(super::super::decoy::LOCK_FILE);
        std::fs::write(
            &locks,
            r#"{"other":{"path":"/x","events":[],"at":"2026-12-10T00:00:00Z"}}"#,
        )
        .unwrap();
        assert_eq!(reason(&cfg, manual, true), None);
        std::fs::write(
            &locks,
            r#"{"default":{"path":"/x","events":[],"at":"2026-12-10T00:00:00Z"}}"#,
        )
        .unwrap();
        assert!(reason(&cfg, manual, true).unwrap().contains("decoy ack default"));
        std::fs::write(&locks, "not json").unwrap();
        assert!(
            reason(&cfg, manual, true)
                .unwrap()
                .contains("cannot read the decoy locks")
        );
    }

    /// daemon 重啟時執行中的 Auto 任務：送回佇列一次並記下事件；已因重啟送回過的、已不是它 claim 的不送回
    #[test]
    fn a_restart_queues_interrupted_tasks_once() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::default();
        cfg.agents.insert("main".into(), crate::agents::AgentEntry::default());
        cfg.save(&home).unwrap();
        let s = Store::open(&home).unwrap();
        let first = s.add_for("a", "", "user", Some("main")).unwrap();
        s.claim(first, "main").unwrap();
        s.auto_run_start("main", first, "0123456789abcdef").unwrap();
        // 已因重啟送回過一次
        let again = s.add_for("b", "", "user", Some("main")).unwrap();
        s.claim(again, "main").unwrap();
        assert!(s.requeue_interrupted(again, "main").unwrap());
        assert!(!s.requeue_interrupted(again, "main").unwrap(), "not claimed");
        s.claim(again, "main").unwrap();
        s.auto_run_start("main", again, "1123456789abcdef").unwrap();
        // 立即開始的 (使用者開始)：不送回佇列
        let manual = s.add_for("c", "", "user", Some("main")).unwrap();
        s.claim(manual, "main").unwrap();
        s.auto_run_start_by("main", manual, "2123456789abcdef", true).unwrap();
        let env = super::super::daemon::Env::default();
        recover(&s, &env).unwrap();
        let t = s.get(first).unwrap().unwrap();
        assert_eq!(
            (t.status, t.claimed_by, t.assignee.as_deref()),
            (Status::Queued, None, Some("main"))
        );
        let evs = s.task_events(first, 50).unwrap();
        assert!(
            evs.iter().any(|(_, _, e)| e == crate::tasks::REQUEUE_INTERRUPTED),
            "{evs:?}"
        );
        assert_eq!(s.get(again).unwrap().unwrap().status, Status::Failed);
        assert_eq!(s.get(manual).unwrap().unwrap().status, Status::Failed);
        assert!(s.auto_runs(true, 10).unwrap().is_empty(), "runs are ended");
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

    /// 啟動前的 MR／Issue 狀態：只有 `opened` 會啟動；iid 不符、沒有或奇怪的狀態都不啟動 (fail closed)
    #[test]
    fn closed_items_are_not_started() {
        assert_eq!(closed_state(3, &json!({"iid": 3, "state": "opened"})).unwrap(), None);
        assert_eq!(
            closed_state(3, &json!({"iid": 3, "state": "merged"}))
                .unwrap()
                .as_deref(),
            Some("merged")
        );
        assert_eq!(
            closed_state(3, &json!({"iid": 3, "state": "closed"}))
                .unwrap()
                .as_deref(),
            Some("closed")
        );
        for bad in [
            json!({"iid": 4, "state": "opened"}),
            json!({"iid": "3", "state": "opened"}),
            json!({"iid": 3}),
            json!({"iid": 3, "state": "Opened"}),
            json!({"iid": 3, "state": "opened "}),
            json!({"iid": 3, "state": ""}),
            json!({"iid": 3, "state": "x".repeat(21)}),
            json!({"iid": 3, "state": "closed\u{1b}[2J"}),
            json!({"iid": 3, "state": ["opened"]}),
        ] {
            assert!(closed_state(3, &bad).is_err(), "{bad}");
        }
        // MR 用 mr_info、Issue 用 issue_info；oberon 沒有啟動或回錯誤時不啟動
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = calls.clone();
        let mut env = super::super::daemon::Env::default();
        let e = task(0, Some("mr"), 7, "g/p").ext.unwrap();
        assert!(item_closed(&env, &e).is_err(), "no oberon");
        env.oberon = Some(super::super::oberon::Oberon::fake(move |op, a| {
            seen.lock().unwrap().push((op.to_string(), a.clone()));
            match a["iid"].as_u64() {
                Some(9) => Err("boom".into()),
                Some(i) => Ok(json!({"iid": i, "state": if op == "issue_info" { "closed" } else { "merged" }})),
                None => Err("bad".into()),
            }
        }));
        assert_eq!(item_closed(&env, &e).unwrap().as_deref(), Some("merged"));
        let mut issue = task(0, Some("issue"), 7, "g/p").ext.unwrap();
        assert_eq!(item_closed(&env, &issue).unwrap().as_deref(), Some("closed"));
        issue.iid = 9;
        assert!(item_closed(&env, &issue).is_err());
        let calls = calls.lock().unwrap();
        assert_eq!(calls[0].0, "mr_info");
        assert_eq!(calls[0].1, json!({"project": "7", "iid": e.iid}));
        assert_eq!(calls[1].0, "issue_info");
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
    fn prompt_has_only_the_task_id_and_kind() {
        let p = prompt("reviewer", 12, "mr", 15);
        assert!(p.starts_with("You are running unattended in uran Auto"));
        assert!(p.contains("GitLab merge request") && p.contains("15 minutes") && p.contains("checkout {\"id\": 12}"));
        assert!(prompt("x", 3, "issue", 1).contains("GitLab issue"));
        assert!(p.contains("ask_human {\"id\": 12,") && p.contains("request_human_takeover {\"id\": 12,"));
        // 回答後再啟動的 Auto：從 list_tasks 的 questions 拿到回答
        assert!(p.contains("If list_tasks shows `questions` for task 12"));
        assert!(prompt("x", 3, "task", 1).contains("task added by the user"));
    }

    fn chat_for(task: i64) -> crate::tasks::chats::Chat {
        crate::tasks::chats::Chat {
            id: "0f8fad5b-d9cb-469f-a165-70867728950e".into(),
            agent: "main".into(),
            environment: "default".into(),
            origin: "auto".into(),
            state: crate::tasks::chats::State::Running,
            task_id: Some(task),
            title: String::new(),
            turn: 1,
            session_started: false,
            seq: 0,
            bytes: 0,
            created_ms: 0,
            updated_ms: 0,
            untrusted: false,
            parent: None,
            report: None,
            review_pending: false,
        }
    }

    /// LSP plugin 接在 --settings 之後；untrusted 任務不載入 C#；設定不合法時都不載入；Auto 的回合沒有權限詢問
    #[test]
    fn auto_lsp_plugins_skip_repo_code_for_untrusted() {
        let mut cfg = Config::default();
        cfg.agent.lsp = vec!["csharp".into(), "python".into()];
        let args = |lsp: &[&str], plugins: &[String], model: Option<&str>| -> Vec<String> {
            super::super::chat::turn_args(&chat_for(1), "0123456789abcdef", 1, false, "p", lsp, plugins, model)
                .iter()
                .map(|a| a.to_str().unwrap().to_string())
                .collect()
        };
        let run = |untrusted: bool, cfg: &Config| args(&cfg.agent.lsp_languages(!untrusted), &[], None);
        let trusted = run(false, &cfg);
        assert_eq!(&trusted[5..7], ["--settings", "/etc/uran/agents/main/session.json"]);
        assert_eq!(
            &trusted[7..11],
            [
                "--plugin-dir",
                "/opt/uran/lsp/python",
                "--plugin-dir",
                "/opt/uran/lsp/csharp"
            ]
        );
        assert!(!trusted.iter().any(|a| a == "--permission-prompt-tool"));
        let untrusted = run(true, &cfg);
        assert_eq!(&untrusted[7..9], ["--plugin-dir", "/opt/uran/lsp/python"]);
        assert!(!untrusted.iter().any(|a| a.contains("csharp")));
        // 使用者加入的 plugin 接在 LSP 之後
        let with = args(&[], &["review".into()], None);
        assert_eq!(&with[7..9], ["--plugin-dir", "/etc/uran/plugins/review"]);
        // Agent 的模型：-p 之前帶 --model
        let m = args(&[], &[], Some("opus"));
        let i = m.iter().position(|a| a == "--model").unwrap();
        assert_eq!(m[i + 1], "opus");
        assert!(i < m.iter().position(|a| a == "-p").unwrap());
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

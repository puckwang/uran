//! `uran auto`：一段時間內，core daemon 以 headless 的 `claude -p` 自動處理 queued 的 GitLab 任務。
//!
//! 狀態在 `~/.uran/state/auto.toml` (只有主機可寫)；不存在、讀不到、格式錯誤或期間超過上限時視為關閉 (fail closed)。
//! daemon 每 [`TICK`] 檢查一次：期間內 claim 可信的 MR／Issue 任務，以 `auto-<n>` 的名義在 agent 容器內執行；
//! 到期後不再啟動新的任務 (執行中的跑完，最多 `auto.task_minutes`)；`uran auto stop` 立即停止執行中的 agent。
//! 提示只含任務 id 與類型 (不含任何外部文字)；agent 照常經 miranda 使用 tools，核准關卡不變。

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
use crate::tasks::{Status, Store};
use crate::time;

/// agent 的輸出 (`uran logs auto`)
pub const LOG_FILE: &str = "state/auto.log";
const FILE: &str = "auto.toml";
/// auto 的 agent 名稱：`auto-1` .. `auto-<max_agents>` (上限 4)
const AGENT_PREFIX: &str = "auto-";
const MAX_AGENTS: u64 = 4;
/// 提示開頭的標記：停止時以 `pkill -f` 找到容器內的 agent
const MARKER: &str = "uran-auto-run";
/// daemon 檢查的間隔
pub const TICK: Duration = Duration::from_secs(10);
/// 容器內的 `timeout` 比 daemon 的期限多這麼久：daemon 先停止並寫下原因；daemon 不在時由 `timeout` 保證停止
const GRACE_SECS: u64 = 30;
/// agent 的一行輸出寫進 auto.log 的上限
const MAX_LINE: usize = 64 * 1024;
/// 每日上限的滾動區間 (24 小時)
const DAY_MS: i64 = 86_400_000;
/// session 紀錄的內容 (`state/sessions/<pid>`)：區分 auto 與使用者開的 session
pub const SESSION_LABEL: &str = "auto";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub started_unix: u64,
    pub until_unix: u64,
}

impl State {
    fn active(&self, now: u64) -> bool {
        now < self.until_unix
    }
}

/// `uran auto` 專用的 agent 名稱 (`uran agent` 不可使用：daemon 重啟時會把它們的任務標為 failed)。
pub fn reserved(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with(AGENT_PREFIX)
}

fn now_unix() -> u64 {
    (time::now_ms() / 1000).max(0) as u64
}

/// 期間必須在 0..=[`MAX_AUTO_MINUTES`] 分鐘之內 (被竄改成更長時視為關閉)。
fn window_ok(s: &State) -> bool {
    s.started_unix <= s.until_unix && s.until_unix - s.started_unix <= MAX_AUTO_MINUTES * 60
}

pub fn load(home: &Home) -> Option<State> {
    home::read_state::<State>(home, FILE).filter(window_ok)
}

/// WebUI：auto 是否開啟中與到期時間 (epoch 秒)
pub fn active_until(home: &Home) -> Option<u64> {
    load(home).filter(|s| s.active(now_unix())).map(|s| s.until_unix)
}

/// WebUI：執行中的 auto agent 與它的任務、24 小時內啟動的任務數
pub fn running(store: &Store) -> Result<(Vec<(String, i64)>, u64)> {
    let runs = store
        .list(false)?
        .into_iter()
        .filter(|t| t.status == Status::Claimed)
        .filter_map(|t| Some((t.claimed_by.filter(|a| a.starts_with(AGENT_PREFIX))?, t.id)))
        .collect();
    Ok((runs, store.auto_started_since(time::now_ms() - DAY_MS)?))
}

/// WebUI 的啟動：條件同 `uran auto start --yes` (GitLab 啟用、bot token 已設定、期間 1..=1440 分鐘)；
/// 只寫入期間 (服務與 daemon 已由 `uran start` 啟動，WebUI 才會在執行)。已在執行時以新的期間取代。
pub fn check_start(cfg: &Config, home: &Home, minutes: u64) -> Result<()> {
    check_minutes(minutes)?;
    if !cfg.gitlab.enabled {
        return Err(Error::new("auto mode handles GitLab tasks; enable GitLab first"));
    }
    if !crate::secrets::is_set(home, "gitlab-bot-token")? {
        return Err(Error::new("auto mode needs the GitLab bot token"));
    }
    Ok(())
}

pub fn save_window(home: &Home, minutes: u64) -> Result<u64> {
    let now = now_unix();
    let until = now + minutes * 60;
    home::write_state(
        home,
        FILE,
        &State {
            started_unix: now,
            until_unix: until,
        },
    )?;
    Ok(until)
}

/// WebUI 的停止：同 `uran auto stop` (daemon 在下一輪停止執行中的 auto agent，任務標為 failed)
pub fn clear(home: &Home) -> Result<()> {
    home::remove_state(home, FILE)
}

fn check_minutes(minutes: u64) -> Result<()> {
    if (1..=MAX_AUTO_MINUTES).contains(&minutes) {
        Ok(())
    } else {
        Err(Error::new(format!("--minutes must be 1..={MAX_AUTO_MINUTES}")))
    }
}

pub fn run(ctx: &Context, cmd: AutoCmd) -> Result<()> {
    match cmd {
        AutoCmd::Start { minutes, yes } => start(ctx, minutes.unwrap_or(ctx.cfg.auto.duration_minutes), yes),
        AutoCmd::Stop => stop(ctx),
        AutoCmd::Status => {
            println!("{}", status_line(ctx));
            Ok(())
        }
    }
}

fn start(ctx: &Context, minutes: u64, yes: bool) -> Result<()> {
    check_minutes(minutes)?;
    if !ctx.cfg.gitlab.enabled {
        return Err(Error::new(
            "auto mode handles GitLab tasks; set up GitLab first (see docs/configuration.md)",
        ));
    }
    // daemon 只在有 bot token 時連 GitLab：沒有時 auto mode 不會啟動任何任務
    if super::daemon::gitlab_token(ctx)?.is_none() {
        return Err(Error::new(
            "auto mode needs the GitLab bot token: uran secret set gitlab-bot-token",
        ));
    }
    let a = &ctx.cfg.auto;
    if !yes {
        return Err(Error::new(format!(
            "for {minutes} min, up to {} unattended agents claim queued GitLab MR/Issue tasks from trusted users \
             and act on them with the allowed GitLab abilities ({} min per task, {} tasks per 24 h); \
             approvals still need `uran approval`. Add --yes to confirm",
            a.max_agents, a.task_minutes, a.daily_limit
        )));
    }
    // 系統與 daemon 沒在執行時啟動 (同 `uran agent`)
    agent::prepare(ctx)?;
    let lock = Lock::wait_at(&ctx.path(lock::START_FILE), "another uran is starting services", 900)?;
    services::start_locked(ctx)?;
    services::ensure_daemon_or_warn(ctx);
    drop(lock);
    let now = now_unix();
    // 已在執行時以新的期間取代 (延長或縮短)
    home::write_state(
        &ctx.home,
        FILE,
        &State {
            started_unix: now,
            until_unix: now + minutes * 60,
        },
    )?;
    policy::audit(ctx, json!({"key": "auto", "op": "start", "minutes": minutes}));
    if super::daemon::running(ctx).ok().flatten().is_none() {
        eprintln!("[uran] warning: the core daemon is not running, so no task is started; see `uran logs daemon`");
    }
    println!(
        "auto mode on until {}; see `uran auto status`, `uran logs auto -f`; stop with `uran auto stop`",
        time::friendly(((now + minutes * 60) * 1000) as i64)
    );
    Ok(())
}

fn stop(ctx: &Context) -> Result<()> {
    let state = load(&ctx.home);
    home::remove_state(&ctx.home, FILE)?;
    policy::audit(ctx, json!({"key": "auto", "op": "stop"}));
    // daemon 在下一輪 (最多 10 秒) 停止它啟動的 agent；daemon 不在時直接停止容器內的
    if state.is_some() && super::daemon::running(ctx).ok().flatten().is_none() {
        kill_in_container(ctx, None);
    }
    println!(
        "{}",
        if state.is_some() {
            "auto mode stopped; auto agents still running are stopped within 10 s (their tasks are marked failed)"
        } else {
            "auto mode is off"
        }
    );
    Ok(())
}

/// `uran auto status`、`uran status` 的一行。
pub fn status_line(ctx: &Context) -> String {
    let (running, today) = Store::open(&ctx.home)
        .and_then(|s| {
            let running = s
                .list(false)?
                .iter()
                .filter(|t| {
                    t.status == Status::Claimed && t.claimed_by.as_deref().is_some_and(|a| a.starts_with(AGENT_PREFIX))
                })
                .count();
            Ok((running, s.auto_started_since(time::now_ms() - DAY_MS)?))
        })
        .unwrap_or((0, 0));
    let a = &ctx.cfg.auto;
    let counts = format!(
        "{running} running (max {}), {today}/{} started in 24 h",
        a.max_agents, a.daily_limit
    );
    match load(&ctx.home) {
        Some(s) if s.active(now_unix()) => format!(
            "auto: ON until {}; {counts}{}",
            time::friendly((s.until_unix * 1000) as i64),
            if super::daemon::running(ctx).ok().flatten().is_none() {
                " (the core daemon is not running: uran start)"
            } else {
                ""
            }
        ),
        _ if running > 0 => format!("auto: off (finishing); {counts}"),
        _ => "auto: off (uran auto start --yes)".into(),
    }
}

/// 容器內以 `pkill -f` 停止 auto 的 agent (`agent` 為 `None` 時全部)。只是保險：失敗只略過。
fn kill_in_container(ctx: &Context, agent: Option<&str>) {
    let Ok(engine) = ctx.engine() else { return };
    let pattern = match agent {
        Some(a) => format!("{MARKER} {a} "),
        None => format!("{MARKER} "),
    };
    let _ = engine
        .cli()
        .args(["exec", agent::CONTAINER, "pkill", "-TERM", "-f", "--", &pattern])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// 給 headless agent 的提示：只含 agent 名稱、任務 id、類型與時間 (不含任何外部文字)。
fn prompt(agent: &str, id: i64, kind: &str, minutes: u64) -> String {
    let what = if kind == "mr" {
        "GitLab merge request"
    } else {
        "GitLab issue"
    };
    format!(
        "[{MARKER} {agent} task {id}] You are running unattended in uran auto mode: nobody reads your questions \
         and nobody will answer them. Task {id} ({what}) in the uran Task List is already claimed by you ({agent}). \
         Work only on this task; do not claim other tasks. Use the uran MCP tools: checkout {{\"id\": {id}}}, read \
         CONTEXT.md and do what the trusted request asks, following the managed rules. Reply on GitLab with comment. \
         If an action needs the user's approval, request it, say so in your reply and finish instead of waiting. \
         Finish with complete_task {{\"id\": {id}, \"status\": \"done\" or \"failed\", \"result\": a short summary}}. \
         You have {minutes} minutes."
    )
}

/// `timeout` 包住 `claude -p`：daemon 不在 (重啟、停止) 時，容器內的 agent 也會在期限後停止。
fn agent_args(agent: &str, id: i64, kind: &str, minutes: u64) -> Vec<OsString> {
    [
        "/usr/bin/timeout".to_string(),
        "-k".into(),
        "30s".into(),
        format!("{}s", minutes * 60 + GRACE_SECS),
        "claude".into(),
        "-p".into(),
        prompt(agent, id, kind, minutes),
    ]
    .into_iter()
    .map(OsString::from)
    .collect()
}

struct Run {
    agent: String,
    task: i64,
    child: Child,
    started: Instant,
    limit: Duration,
    session: PathBuf,
}

/// daemon 端：執行中的 auto agent。
#[derive(Default)]
pub struct Runner {
    runs: Vec<Run>,
    cleaned: bool,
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
        if !self.cleaned {
            // 上一個 daemon 留下的：任務標為 failed，容器內的 agent 停止
            for n in 1..=MAX_AGENTS {
                fail_claimed(
                    store,
                    env,
                    &format!("{AGENT_PREFIX}{n}"),
                    "auto: the core daemon restarted",
                );
            }
            if store.list(false)?.iter().any(|t| t.status == Status::Claimed) || load(&ctx.home).is_some() {
                kill_in_container(ctx, None);
            }
            self.cleaned = true;
        }
        let state = load(&ctx.home);
        self.reap(ctx, store, env, state.is_none());
        if !state.is_some_and(|s| s.active(now_unix())) {
            return Ok(());
        }
        // 設定每輪重讀 (`uran config set auto.*` 不必重啟 daemon)；讀不到時這輪不啟動 (fail closed)
        let cfg = Config::load_readonly(&ctx.home)?;
        if !cfg.gitlab.enabled || !env.oberon.as_ref().is_some_and(|l| l.connected_now()) {
            return Ok(());
        }
        self.launch(ctx, store, env, &cfg)
    }

    /// 結束的、超過時間的、被 `uran auto stop` 停止的：收尾。
    fn reap(&mut self, ctx: &Context, store: &Store, env: &Env, stopped: bool) {
        let mut keep = Vec::new();
        for mut run in std::mem::take(&mut self.runs) {
            let reason = match run.child.try_wait() {
                Ok(Some(st)) => Some(format!("auto: the agent exited ({st}) without completing the task")),
                Err(e) => Some(format!("auto: lost the agent process: {e}")),
                Ok(None) if stopped => Some("auto: stopped by uran auto stop".to_string()),
                Ok(None) if run.started.elapsed() > run.limit => {
                    Some(format!("auto: timed out after {} minutes", run.limit.as_secs() / 60))
                }
                Ok(None) => None,
            };
            match reason {
                None => keep.push(run),
                Some(reason) => {
                    if run.child.try_wait().ok().flatten().is_none() {
                        let _ = run.child.kill();
                        let _ = run.child.wait();
                        kill_in_container(ctx, Some(&run.agent));
                    }
                    let _ = std::fs::remove_file(&run.session);
                    fail_claimed(store, env, &run.agent, &reason);
                    dlog!("auto: {} finished task {}", run.agent, run.task);
                }
            }
        }
        self.runs = keep;
    }

    fn launch(&mut self, ctx: &Context, store: &Store, env: &Env, cfg: &Config) -> Result<()> {
        let a = &cfg.auto;
        let mut started = store.auto_started_since(time::now_ms() - DAY_MS)?;
        for task in store.auto_candidates()? {
            if self.runs.len() as u64 >= a.max_agents.min(MAX_AGENTS) || started >= a.daily_limit {
                break;
            }
            let Some(name) = (1..=a.max_agents.min(MAX_AGENTS))
                .map(|n| format!("{AGENT_PREFIX}{n}"))
                .find(|n| !self.runs.iter().any(|r| &r.agent == n))
            else {
                break;
            };
            // 使用者或其他 agent 先 claim 了：換下一個
            if store.claim(task.id, &name).is_err() {
                continue;
            }
            // 每日上限依這個事件計算：寫不進去時不啟動 (fail closed)，任務標為 failed
            if let Err(e) = store.event(task.id, "uran", &format!("auto start {name}")) {
                fail_claimed(store, env, &name, "auto: could not record the start");
                return Err(e);
            }
            started += 1;
            let kind = task.ext.as_ref().map_or("mr", |e| e.kind.as_str()).to_string();
            super::daemon::notify_claimed_state(store, env, task.id);
            match spawn(ctx, cfg, &name, task.id, &kind) {
                Ok(run) => {
                    dlog!("auto: {name} started task {}", task.id);
                    self.runs.push(run);
                }
                Err(e) => fail_claimed(store, env, &name, &format!("auto: could not start the agent: {}", e.0)),
            }
        }
        Ok(())
    }
}

/// 這個 auto agent claim 的任務 (含 agent 自己另外 claim 的) 標為 failed。
fn fail_claimed(store: &Store, env: &Env, agent: &str, reason: &str) {
    for id in store.claimed_by(agent).unwrap_or_default() {
        if store.complete(id, agent, Status::Failed, reason).is_ok() {
            super::daemon::notify_failed_state(store, env, id);
        }
    }
}

/// `cfg` 是這一輪重讀的設定 (`agent.telemetry`、`[auto]`)；workspace 用 daemon 啟動時的 (與 agent 容器的掛載一致，改變時 daemon 會重啟)。
fn spawn(ctx: &Context, cfg: &Config, name: &str, id: i64, kind: &str) -> Result<Run> {
    let workspace = agent::workspace_path(&ctx.cfg)?;
    // agent 可能把資料夾換成 symlink：不跟隨 (fail closed)
    home::create_dirs_nofollow(&workspace, Path::new(name))?;
    let minutes = cfg.auto.task_minutes;
    let mut cmd = agent::exec_command(
        ctx.engine()?,
        name,
        false,
        true,
        cfg.agent.telemetry,
        &agent_args(name, id, kind, minutes),
    );
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| Error::io("exec agent", e))?;
    // 之後失敗時停止已啟動的 agent (不留下沒人追蹤的程序)
    let session = match agent::Session::record(&ctx.path(home::STATE), child.id(), SESSION_LABEL) {
        Ok(s) => s,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            kill_in_container(ctx, Some(name));
            return Err(e);
        }
    };
    let tag = format!("[{name} task {id}] ");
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
    Ok(Run {
        agent: name.to_string(),
        task: id,
        child,
        started: Instant::now(),
        limit: Duration::from_secs(minutes * 60),
        session,
    })
}

/// agent 的輸出逐行加上時間與前綴、清除控制字元後寫入 (一行一次寫入，不與其他 agent 交錯)。
/// 超過 [`MAX_LINE`] 的行截斷並繼續讀 (不停止讀取：pipe 塞住或關閉會讓 agent 卡住或結束)。
fn copy_lines<R: std::io::Read, W: std::io::Write>(r: R, tag: &str, mut w: W) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_is_bounded() {
        let s = |a, b| State {
            started_unix: a,
            until_unix: b,
        };
        assert!(window_ok(&s(100, 100)));
        assert!(window_ok(&s(100, 100 + 1440 * 60)));
        // 被竄改成超過 24 小時、或倒過來：視為關閉
        assert!(!window_ok(&s(100, 100 + 1440 * 60 + 1)));
        assert!(!window_ok(&s(101, 100)));
        assert!(s(0, 10).active(9));
        assert!(!s(0, 10).active(10));
    }

    #[test]
    fn auto_names_are_reserved() {
        for n in ["auto-1", "auto-4", "auto-x", "AUTO-1", "Auto-2"] {
            assert!(reserved(n), "{n}");
        }
        for n in ["main", "auto", "autox", "my-auto-1"] {
            assert!(!reserved(n), "{n}");
        }
    }

    #[test]
    fn minutes_bounds() {
        assert!(check_minutes(0).is_err());
        assert!(check_minutes(1).is_ok());
        assert!(check_minutes(1440).is_ok());
        assert!(check_minutes(1441).is_err());
    }

    #[test]
    fn state_file_is_fail_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        assert_eq!(load(&home), None);
        home::write_state(
            &home,
            FILE,
            &State {
                started_unix: 1,
                until_unix: 61,
            },
        )
        .unwrap();
        assert_eq!(
            load(&home),
            Some(State {
                started_unix: 1,
                until_unix: 61
            })
        );
        let path = home.path(home::STATE).join(FILE);
        // 未知欄位、格式錯誤、超過上限：關閉
        for bad in [
            "started_unix = 1\nuntil_unix = 61\nextra = 1\n",
            "started_unix = 1\n",
            "nonsense",
            "started_unix = 1\nuntil_unix = 86402\n",
        ] {
            std::fs::write(&path, bad).unwrap();
            assert_eq!(load(&home), None, "{bad}");
        }
        // symlink：不跟隨
        std::fs::remove_file(&path).unwrap();
        let target = tmp.path().join("elsewhere.toml");
        std::fs::write(&target, "started_unix = 1\nuntil_unix = 61\n").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert_eq!(load(&home), None);
        home::remove_state(&home, FILE).unwrap();
        home::remove_state(&home, FILE).unwrap();
    }

    #[test]
    fn prompt_has_only_the_id_and_kind() {
        let p = prompt("auto-1", 12, "mr", 15);
        assert!(p.starts_with("[uran-auto-run auto-1 task 12] "));
        assert!(p.contains("GitLab merge request") && p.contains("15 minutes"));
        assert!(prompt("auto-2", 3, "issue", 1).contains("GitLab issue"));
        // pkill 的樣式：auto-1 不會比對到 auto-10 之類的名稱 (以空白結尾)
        assert!(!prompt("auto-10", 1, "mr", 1).contains(&format!("{MARKER} auto-1 ")));
        let args = agent_args("auto-1", 12, "mr", 15);
        let args: Vec<_> = args.iter().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(&args[..6], ["/usr/bin/timeout", "-k", "30s", "930s", "claude", "-p"]);
        assert_eq!(args.len(), 7);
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

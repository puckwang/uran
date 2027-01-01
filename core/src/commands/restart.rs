//! 從 WebUI 套用設定 (`system.restart`) 與選用的自動套用 (`auto_restart`)；見 docs/web/README.md「套用設定」。
//!
//! 能不重啟的設定由執行中的 daemon 換上 ([`reload`])，不擋回合；以下是要重啟的。
//!
//! daemon 停不了自己之後再啟動自己：啟動獨立的 `uran start` 程序，由它停止舊的 daemon、啟動新的。
//! 等待重啟期間關上 [`Gate`]：不再開始新的回合，排入的留在 `tasks.db`，由新的 daemon 開始。

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::json;
use uran_web_proto::Username;
use uran_web_proto::admin::{RestartAct, RestartDo, RestartLast, RestartPhase, RestartView};

use super::web::{Masker, OpResult, audit_first, fresh, internal, load_cfg, to_value};
use super::{Context, daemon, reload, services};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::tasks::Store;
use crate::{lock, time};

/// 最近一次重啟的結果
const RESULT_FILE: &str = "state/restart.json";
/// 由 daemon 啟動的 `uran start` 才有：結束時把結果寫進 [`RESULT_FILE`]
pub const RESULT_ENV: &str = "URAN_RESTART_RESULT";
/// 由重啟啟動的 daemon 才有：有 session 而沒重建的容器，等 session 結束後套用
pub const AFTER_ENV: &str = "URAN_RESTARTED";
/// 自動套用因為 GitLab 還在寫入而失敗後，隔多久再試
const BUSY_RETRY: Duration = Duration::from_secs(10 * 60);
/// 自動重啟：最後一次修改之後多久
const QUIET: Duration = Duration::from_secs(120);
const TICK: Duration = Duration::from_secs(1);
/// 自動重啟的檢查間隔 (要讀設定與秘密)
const AUTO_EVERY: Duration = Duration::from_secs(10);

/// 重啟進行中，擋下 GitLab 的寫入
pub const RESTARTING: &str = "uran is restarting to apply settings; try again in a minute";
/// 重啟等待或進行中，擋下要開始的回合
pub const BLOCKED: &str = "uran is about to restart to apply settings, so no new turn can start; try again after the restart, or cancel it on the System page";

// ---------------------------------------------------------------- 回合的關卡

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Plan {
    /// 不等執行中的回合
    now: bool,
    auto: bool,
    /// `uran start` 已啟動 (不能再取消)
    running: bool,
    /// 不重啟 daemon，只換設定：不擋回合與 GitLab 的寫入
    reload: bool,
}

#[derive(Debug, Default)]
struct State {
    /// 有值時不開始新的回合
    plan: Option<Plan>,
    /// 正在開始的回合數 (檢查到登記完成之間)
    entering: usize,
    /// 進行中的 GitLab 寫入 ([`hold`])
    writing: usize,
    /// 正在換設定 ([`quiesce`])：不接新的 GitLab 寫入
    quiet: bool,
}

#[derive(Debug, Default)]
pub struct Gate(Mutex<State>);

/// 開始回合或寫入 GitLab (`writes`) 期間持有；重啟等它放開
#[derive(Debug)]
pub struct Pass<'a> {
    gate: &'a Gate,
    writes: bool,
}

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        let mut s = self.gate.state();
        if self.writes {
            s.writing -= 1;
        } else {
            s.entering -= 1;
        }
    }
}

/// 換設定期間持有 ([`quiesce`])
#[derive(Debug)]
pub struct Quiet<'a>(&'a Gate);

impl Drop for Quiet<'_> {
    fn drop(&mut self) {
        self.0.state().quiet = false;
    }
}

impl Gate {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn enter(&self) -> Option<Pass<'_>> {
        let mut s = self.state();
        if s.plan.is_some_and(|p| !p.reload) {
            return None;
        }
        s.entering += 1;
        Some(Pass {
            gate: self,
            writes: false,
        })
    }

    /// GitLab 的寫入：重啟已開始或正在換設定時為 `None`
    fn hold(&self) -> Option<Pass<'_>> {
        let mut s = self.state();
        if s.quiet || s.plan.is_some_and(|p| p.running && !p.reload) {
            return None;
        }
        s.writing += 1;
        Some(Pass {
            gate: self,
            writes: true,
        })
    }

    /// 等進行中的 GitLab 寫入完成，並擋下新的：`open` 內只找空檔，之後的 `closed` 不接新的。等不到時為 `None`
    fn quiesce(&self, open: Duration, closed: Duration) -> Option<Quiet<'_>> {
        let started = Instant::now();
        loop {
            {
                let mut s = self.state();
                if s.writing == 0 {
                    s.quiet = true;
                    return Some(Quiet(self));
                }
                if started.elapsed() >= open + closed {
                    s.quiet = false;
                    return None;
                }
                if started.elapsed() >= open {
                    s.quiet = true;
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn plan(&self) -> Option<Plan> {
        self.state().plan
    }

    /// 要求換設定 (不重啟)：已在等待重啟時改成這個，不再擋回合
    fn request_reload(&self) -> std::result::Result<(), String> {
        let mut s = self.state();
        if s.plan.is_some_and(|p| p.running) {
            return Err("a restart is already running".into());
        }
        s.plan = Some(Plan {
            now: true,
            auto: false,
            running: false,
            reload: true,
        });
        Ok(())
    }

    /// 等待重啟期間，要重啟的設定改回了原樣：剩下的直接換上，不再擋回合
    fn relax(&self) {
        if let Some(p) = self.state().plan.as_mut().filter(|p| !p.running) {
            (p.now, p.reload) = (true, true);
        }
    }

    /// 要求重啟：已在等待時只能改成立即；已開始時拒絕
    fn request(&self, now: bool) -> std::result::Result<(), String> {
        let mut s = self.state();
        match &mut s.plan {
            Some(p) if p.running => Err("a restart is already running".into()),
            // 按了套用之後又改了要重啟的設定：重新決定要不要等
            Some(p) if p.reload => {
                (p.now, p.reload) = (now, false);
                Ok(())
            }
            Some(p) => {
                p.now |= now;
                Ok(())
            }
            None => {
                s.plan = Some(Plan {
                    now,
                    auto: false,
                    running: false,
                    reload: false,
                });
                Ok(())
            }
        }
    }

    fn cancel(&self) -> std::result::Result<(), String> {
        let mut s = self.state();
        match s.plan {
            Some(p) if p.running => Err("the restart has already started and cannot be canceled".into()),
            Some(_) => {
                s.plan = None;
                Ok(())
            }
            None => Err("no restart is waiting".into()),
        }
    }

    /// 等待中的重啟可以開始了就標為進行中。`busy` 在關卡關上之後才檢查：之後不會再有新的回合
    fn take_due(&self, busy: impl Fn() -> bool) -> Option<Plan> {
        let p = self.plan().filter(|p| !p.running)?;
        if !p.now && (self.starting() || busy()) {
            return None;
        }
        let mut s = self.state();
        // 檢查期間可能取消了，或剛開始寫入 GitLab ([`hold`])
        let writing = s.entering + s.writing > 0;
        let p = s.plan.as_mut().filter(|p| p.now || !writing)?;
        p.running = true;
        Some(*p)
    }

    fn starting(&self) -> bool {
        let s = self.state();
        s.entering + s.writing > 0
    }

    /// 自動換設定：不擋回合，隨時可以開始
    fn take_reload(&self) -> Option<Plan> {
        let mut s = self.state();
        if s.plan.is_some() {
            return None;
        }
        s.plan = Some(Plan {
            now: true,
            auto: true,
            running: true,
            reload: true,
        });
        s.plan
    }

    /// 自動重啟只在剛好沒有回合時開始，不擋住新的回合等待：有回合時馬上放開
    fn take_idle(&self, busy: impl Fn() -> bool) -> Option<Plan> {
        let p = Plan {
            now: false,
            auto: true,
            running: true,
            reload: false,
        };
        {
            let mut s = self.state();
            if s.plan.is_some() || s.entering + s.writing > 0 {
                return None;
            }
            s.plan = Some(p);
        }
        if busy() {
            self.open();
            return None;
        }
        Some(p)
    }

    fn open(&self) {
        self.state().plan = None;
    }
}

#[cfg(not(test))]
fn gate() -> &'static Gate {
    static GATE: std::sync::OnceLock<Gate> = std::sync::OnceLock::new();
    GATE.get_or_init(Gate::default)
}

/// 測試同時執行：每個 thread 一個，不互相擋下回合
#[cfg(test)]
fn gate() -> &'static Gate {
    thread_local!(static GATE: &'static Gate = Box::leak(Box::default()));
    GATE.with(|g| *g)
}

/// 要開始回合時取得；重啟等待中或進行中時為 `None` (排入的留著，下一輪再試)
pub fn enter() -> Option<Pass<'static>> {
    gate().enter()
}

/// GitLab 的寫入期間持有：等待重啟時照常進行，重啟等它完成；重啟已開始時為 `None` (送到一半會被中斷)
pub fn hold() -> Option<Pass<'static>> {
    gate().hold()
}

/// 換設定 ([`reload`])：等進行中的 GitLab 寫入完成，持有期間不接新的
pub fn quiesce(open: Duration, closed: Duration) -> Option<Quiet<'static>> {
    gate().quiesce(open, closed)
}

/// 測試用：開始等待重啟，或取消
#[cfg(test)]
pub fn wait_for_test(on: bool) {
    let r = if on { gate().request(false) } else { gate().cancel() };
    r.unwrap();
}

/// 執行中或正在收尾的回合數。任務回合的結果要記完才算結束，否則新的 daemon 會把任務標為失敗；讀不到時當作還有
fn turns(home: &Home) -> usize {
    let runs = Store::open(home)
        .and_then(|s| s.auto_runs(true, 1000))
        .map_or(1, |r| r.len());
    super::chat::busy().max(runs)
}

// ---------------------------------------------------------------- 結果

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    state: Outcome,
    auto: bool,
    /// 要套用的設定 ([`daemon::wanted_stamp`])：同一份設定不自動重試
    config: String,
    /// 開始的時間：之後沒有新的 daemon 就是沒有套用
    #[serde(default)]
    started_ms: i64,
    at_ms: i64,
    #[serde(default)]
    pid: Option<u32>,
    #[serde(default)]
    error: Option<String>,
}

fn load(home: &Home) -> Option<Record> {
    serde_json::from_slice(&std::fs::read(home.path(RESULT_FILE)).ok()?).ok()
}

fn store(home: &Home, r: &Record) -> Result<()> {
    let text = serde_json::to_vec(r).map_err(|e| Error::new(e.to_string()))?;
    home::write_atomic(&home.path(RESULT_FILE), &text)
}

/// 這個程序是 daemon 啟動的 `uran start` (見 [`RESULT_ENV`])
pub fn launched() -> bool {
    std::env::var_os(RESULT_ENV).is_some()
}

/// 使用者從 WebUI 選擇了重啟 (不是只換設定)：執行中的回合已等完，或同意中斷
pub fn chosen() -> bool {
    launched() && std::env::var_os(reload::ONLY_ENV).is_none()
}

/// 由 daemon 啟動的 `uran start` (見 [`RESULT_ENV`]) 開始時記下自己的 pid：新的 daemon 據此知道它還沒結束
pub fn begin(home: &Home) {
    if !launched() {
        return;
    }
    if let Some(mut r) = load(home).filter(|r| r.state == Outcome::Running) {
        r.pid = Some(std::process::id());
        r.at_ms = time::now_ms();
        let _ = store(home, &r);
    }
}

/// `uran start` 結束時 (只有 daemon 啟動的，見 [`RESULT_ENV`])：記下結果，給新的或沒被換掉的 daemon 顯示
pub fn finish(home: &Home, result: &Result<()>) {
    if launched() {
        settle(home, result.as_ref().err().map(|e| e.0.as_str()));
    }
}

fn settle(home: &Home, error: Option<&str>) {
    let Some(mut r) = load(home).filter(|r| r.state == Outcome::Running) else {
        return;
    };
    r.state = if error.is_some() {
        Outcome::Failed
    } else {
        Outcome::Done
    };
    r.error = error.map(crate::sanitize::terminal_safe);
    r.at_ms = time::now_ms();
    r.pid = None;
    if let Err(e) = store(home, &r) {
        eprintln!("[uran] warning: could not record the restart: {e}");
    }
}

// ---------------------------------------------------------------- 重啟

/// 重建 egress 等共用的服務 (WebUI 登出、session 的對外連線中斷)。判斷不了時當作會
fn rebuilds_services(ctx: &Context, cfg: &Config) -> bool {
    cfg.engine != ctx.cfg.engine
        || cfg.workspace != ctx.cfg.workspace
        || crate::vm_files::placement(&ctx.home).map_or(true, |p| !crate::vm_files::pending(cfg, &p).is_empty())
        || services::shared_services_changed(&fresh(ctx, cfg.clone())).unwrap_or(true)
}

/// 要重建或啟動任何服務 (含只有 db 或 connector)。判斷不了時當作要
fn touches_services(ctx: &Context, cfg: &Config) -> bool {
    rebuilds_services(ctx, cfg)
        || cfg.gitlab.url != ctx.cfg.gitlab.url
        || services::services_changed(&fresh(ctx, cfg.clone())).unwrap_or(true)
}

/// WebUI 的登入方式改變 (開關、網址、帳號或密碼)：開著的頁面不會自己恢復，要重新登入
fn moves_web(ctx: &Context, cfg: &Config) -> bool {
    let (new, old) = (&cfg.web, &ctx.cfg.web);
    (new.enabled, new.port, &new.hostname, &new.user) != (old.enabled, old.port, &old.hostname, &old.user)
        || password_changed(&ctx.home).unwrap_or(true)
}

/// daemon 啟動之後改過 WebUI 的密碼 (沒有設定密碼時不算)
pub(super) fn password_changed(home: &Home) -> Option<bool> {
    let at = match std::fs::metadata(crate::secrets::path(home, super::web::PASSWORD_SECRET).ok()?) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(false),
        m => m.ok()?.modified().ok()?,
    };
    let at = i64::try_from(at.duration_since(UNIX_EPOCH).ok()?.as_millis()).ok()?;
    Some(at > daemon::stamped_ms(home)?)
}

/// 要重建 image (數分鐘)。判斷不了時當作要
fn images_changed(ctx: &Context, cfg: &Config) -> bool {
    services::images_changed(&fresh(ctx, cfg.clone())).unwrap_or(true)
}

/// 獨立的 uran 程序 (`uran start`、`uran update claude`)：自己的 process group，舊的 daemon 停止後繼續。
/// 輸出接在 daemon.log；`result_env` 讓它結束時記下結果
pub(super) fn detached(ctx: &Context, exe: &Path, args: &[&str], result_env: &str) -> Result<Command> {
    if !exe.is_file() {
        return Err(Error::new(
            "the uran executable was moved or removed; run `uran start` in a terminal",
        ));
    }
    let log = daemon::open_daemon_log(ctx)?;
    let err = log.try_clone().map_err(|e| Error::io("daemon log", e))?;
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .env(result_env, "1")
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(err);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    Ok(cmd)
}

/// 執行 `cmd` 並等它結束。成功時這個 daemon 通常在途中就被停止；回來表示失敗，或設定又改回原樣而不必重啟
fn launch(ctx: &Context, auto: bool, cmd: Result<Command>) {
    dlog!(
        "settings: running `uran start`{}",
        if auto { " (auto_restart)" } else { "" }
    );
    let rec = Record {
        state: Outcome::Running,
        auto,
        config: load_cfg(ctx)
            .ok()
            .and_then(|c| daemon::wanted_stamp(&ctx.home, &c).ok())
            .unwrap_or_default(),
        started_ms: time::now_ms(),
        at_ms: time::now_ms(),
        pid: None,
        error: None,
    };
    let run = || -> Result<()> {
        store(&ctx.home, &rec)?;
        let failed = |e| Error::io("start uran", e);
        let mut child = cmd?.spawn().map_err(failed)?;
        // 可能先花幾分鐘建置：這段期間 (立即重啟時) 回合還在執行，繼續記下它們收到的同意
        let status = loop {
            super::web_chats::record_seen_answers(ctx);
            if let Some(s) = child.try_wait().map_err(failed)? {
                break s;
            }
            std::thread::sleep(Duration::from_millis(500));
        };
        if status.success() {
            Ok(())
        } else {
            Err(Error::new(format!(
                "`uran start` failed ({status}); see the daemon log"
            )))
        }
    };
    let result = run();
    if let Err(e) = &result {
        dlog!("restart: {}", crate::sanitize::terminal_safe(&e.0));
    }
    // `uran start` 自己記了結果時不動
    settle(&ctx.home, result.err().map(|e| e.0).as_deref());
}

/// `exe` 為 daemon 啟動時的路徑：執行檔換過之後，Linux 的 `current_exe` 會多出 ` (deleted)`。
/// `reload`：只換設定，期間又改成要重啟的話就失敗，不中斷回合
fn start_command(ctx: &Context, exe: &Path, reload: bool) -> Result<Command> {
    let mut cmd = detached(ctx, exe, &["start"], RESULT_ENV)?;
    if reload {
        cmd.env(reload::ONLY_ENV, "1");
    }
    Ok(cmd)
}

/// 重啟開始時的稽核：等待期間設定可能又改了，`loosening` 以這時的為準。寫不進去就不重啟
fn audit_start(ctx: &Context, auto: bool) -> Result<()> {
    crate::audit::Audit::open_host(&ctx.home.root)?.try_record(
        "settings_changed",
        json!({
            "key": "core",
            "op": "restart",
            "mode": if auto { "auto" } else { "start" },
            "via": "daemon",
            "loosening": loosens(ctx),
        }),
    )
}

/// daemon 的 thread：等待中的重啟可以開始時開始；`auto_restart` 開啟時檢查要不要自動重啟
pub fn serve(ctx: &Context) -> ! {
    let exe = std::env::current_exe().unwrap_or_default();
    if std::env::var_os(AFTER_ENV).is_some() {
        super::web_agents::apply_after_sessions(ctx);
    }
    let mut auto = Auto::default();
    let mut checked = Instant::now();
    loop {
        std::thread::sleep(TICK);
        // 其他 uran 正在建置或啟動服務：`uran start` 要等它，先不關關卡 (期間仍可取消)
        if !matches!(lock::holder(&ctx.path(lock::START_FILE)), Ok(None)) {
            continue;
        }
        drop_unneeded(&ctx.home);
        let mut plan = gate().take_due(|| turns(&ctx.home) > 0);
        if plan.is_none() && checked.elapsed() >= AUTO_EVERY {
            checked = Instant::now();
            plan = auto.tick(ctx, Instant::now(), |reload| {
                if reload { !recreates_agents(ctx) } else { idle(ctx) }
            });
        }
        if let Some(p) = plan {
            let cmd = audit_start(ctx, p.auto).and_then(|()| start_command(ctx, &exe, p.reload));
            launch(ctx, p.auto, cmd);
            gate().open();
        }
    }
}

/// 等待期間設定改回原樣：不必重啟，讓新的回合開始。讀不到設定時照舊等待
fn drop_unneeded(home: &Home) {
    if gate().plan().is_none_or(|p| p.running) {
        return;
    }
    let Ok(cfg) = Config::load_readonly(home) else {
        return;
    };
    if !daemon::restart_needed(home, &cfg) {
        if gate().cancel().is_ok() {
            dlog!("restart: no longer needed (the settings were changed back)");
        }
    } else if daemon::reloads(home, &cfg) {
        gate().relax();
    }
}

/// 終端機的 `uran forward` 執行中 (重建 agent 容器會中斷)；讀不到設定時當作有
fn cli_forwards(ctx: &Context) -> bool {
    Config::load_readonly(&ctx.home).map_or(true, |cfg| {
        crate::agents::environment_names(&cfg.environments)
            .iter()
            .any(|env| super::forward::running(&ctx.path(home::STATE), env))
    })
}

/// 會重建執行中的 agent 容器 (其中 `uran-bg` 的程式會停止)；判斷不了時當作會
fn recreates_agents(ctx: &Context) -> bool {
    let Ok(cfg) = Config::load_readonly(&ctx.home) else {
        return true;
    };
    // 不沿用 daemon 的引擎：它的 compose 變數 (agent.memory、Secret 等) 是啟動時的值
    let saved = Context::with(ctx.home.clone(), cfg);
    services::outdated_environments(&saved).map_or(true, |l| !l.is_empty())
}

/// 沒有重啟會中斷或丟掉的：回合、開著的 session (它的 MCP tool 經過 daemon)、暫時的轉送、主對話排定的代核准、
/// 詢問時選的暫時允許
fn idle(ctx: &Context) -> bool {
    turns(&ctx.home) == 0
        && super::agent::live_session_list(&ctx.path(home::STATE)).is_empty()
        && super::web_agents::forwarded_environments().is_empty()
        && !super::web_claude::previewing()
        && !cli_forwards(ctx)
        && !recreates_agents(ctx)
        && !super::threads::approvals_scheduled()
        && !super::chat::has_grants(time::now_ms())
}

/// 自動重啟：設定不再改變之後 [`QUIET`] 才進行
#[derive(Default)]
struct Auto {
    /// 看到的設定與第一次看到的時間
    seen: Option<(String, Instant)>,
}

impl Auto {
    /// `ready(reload)`：現在開始不會中斷什麼 (`reload` 為不重啟就能換上)
    fn tick(&mut self, ctx: &Context, now: Instant, ready: impl Fn(bool) -> bool) -> Option<Plan> {
        let config = match wanted(ctx) {
            Some(c) => c,
            None => {
                self.seen = None;
                return None;
            }
        };
        match &self.seen {
            Some((c, at)) if *c == config => {
                if now.duration_since(*at) < QUIET {
                    return None;
                }
            }
            _ => {
                self.seen = Some((config, now));
                return None;
            }
        }
        // 先看再關關卡：忙碌時不會有片刻擋下使用者送出的訊息
        let reload = Config::load_readonly(&ctx.home).is_ok_and(|c| daemon::reloads(&ctx.home, &c));
        if !ready(reload) {
            return None;
        }
        if reload {
            return gate().take_reload();
        }
        gate().take_idle(|| !ready(false))
    }
}

/// 可以自動套用的設定 (的 hash)。不自動進行：沒有開啟 (設定跟著別台時一律開啟)、設定沒變或讀不到、有等待確認的遷移、同一份設定試過或取消過、
/// 會重建 image 或所有服務、改變 WebUI 的登入方式、執行檔換過 (新版由使用者自己啟動)
fn wanted(ctx: &Context) -> Option<String> {
    let cfg = waiting(&ctx.home)?;
    let config = daemon::wanted_stamp(&ctx.home, &cfg).ok()?;
    let tried = load(&ctx.home).is_some_and(|r| r.config == config && already_tried(&ctx.home, &r));
    if tried || daemon::binary_replaced() {
        return None;
    }
    // 直接編輯的 settings.toml 還沒寫進 `build/`：先寫，下面才比對得出會重建什麼。
    // 持有全域鎖時重讀再寫，避免以舊的設定蓋掉別的指令剛寫入的 (例如剛移除的網域)
    {
        let _lock = lock::Lock::acquire_at(&ctx.path(lock::START_FILE), "another uran is starting services").ok()?;
        let now = waiting(&ctx.home)?;
        if now != cfg {
            return None;
        }
        super::settings::write_build(&ctx.home, &now).ok()?;
    }
    // 設定跟著別台時沒有人在這裡按：要重建服務或 image 的也自動進行
    let follows = cfg.host_access.follows.is_some();
    (!moves_web(ctx, &cfg) && (follows || (!touches_services(ctx, &cfg) && !images_changed(ctx, &cfg))))
        .then_some(config)
}

/// 等著自動套用的設定；沒有開啟、不必重啟、讀不到或要先確認遷移時為 `None`
fn waiting(home: &Home) -> Option<Config> {
    let cfg = Config::load_readonly(home).ok()?;
    ((cfg.auto_restart || cfg.host_access.follows.is_some())
        && cfg.pending_migration.is_none()
        && daemon::start_needed(home, &cfg))
    .then_some(cfg)
}

/// 同一份設定不再自動試：取消過，或自動重啟過。成功後設定又經過別的 daemon (改走再改回來) 的不算；
/// 只是 GitLab 還在寫入的，過 [`BUSY_RETRY`] 再試
fn already_tried(home: &Home, r: &Record) -> bool {
    match r.state {
        Outcome::Failed if r.error.as_deref().is_some_and(reload::busy) => {
            time::now_ms() - r.at_ms < BUSY_RETRY.as_millis() as i64
        }
        Outcome::Cancelled => true,
        Outcome::Failed | Outcome::Running => r.auto,
        Outcome::Done => r.auto && daemon::stamped_ms(home).is_none_or(|at| at <= r.at_ms),
    }
}

/// 套用的設定比這個 daemon 用的寬 (稽核)；讀不到時當作是
fn loosens(ctx: &Context) -> bool {
    Config::load_readonly(&ctx.home).map_or(true, |new| super::settings::loosening(&ctx.applied(), &new))
}

// ---------------------------------------------------------------- WebUI

/// 回給 titania 的錯誤不含主機路徑 (同其他 op)；完整的在 daemon.log
pub(super) fn without_paths(home: &Home, error: &str) -> String {
    let error = error.replace(&*home.root.to_string_lossy(), "<uran>");
    match std::env::var("HOME") {
        Ok(h) if h.len() > 1 => error.replace(&h, "~"),
        _ => error,
    }
}

/// 紀錄的時間；`uran start` 記下 pid 時更新 ([`begin`])
fn since(r: &Record) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(u64::try_from(r.at_ms).unwrap_or(0))
}

/// 失敗的結果已經過時：之後另外啟動了 daemon (例如在終端機執行 `uran start`)，或設定改回原樣而不必重啟
fn outlived(ctx: &Context, r: &Record, needed: bool) -> bool {
    if !matches!(r.state, Outcome::Failed | Outcome::Running) {
        return false;
    }
    let Some(at) = daemon::stamped_ms(&ctx.home) else {
        return false;
    };
    at > r.at_ms || (!needed && at < r.started_ms)
}

/// 紀錄的 `uran start` 還在執行
fn running(r: &Record) -> bool {
    r.state == Outcome::Running && r.pid.is_some_and(|p| lock::alive_since(p, since(r)))
}

/// 重啟等待或進行中 (不能同時更新 Claude Code)
pub(super) fn planned(home: &Home) -> bool {
    gate().plan().is_some() || in_progress(home)
}

/// WebUI 或 `auto_restart` 啟動的 `uran start` 正在進行 (其他程序也看得到)
pub fn in_progress(home: &Home) -> bool {
    load(home).is_some_and(|r| running(&r))
}

/// `system.restart_status`
pub fn status(ctx: &Context, mask: &Masker) -> OpResult {
    let plan = gate().plan();
    let updated = daemon::binary_replaced();
    // 設定檔改壞時仍要看得到等待中的重啟，才能取消；新版可能已遷移設定，舊的 daemon 讀不了，仍要能換版
    let cfg = match load_cfg(ctx) {
        Ok(c) => Some(c),
        Err(_) if plan.is_some() || updated => None,
        Err(e) => return Err(e),
    };
    let needed = updated || cfg.as_ref().is_none_or(|c| daemon::start_needed(&ctx.home, c));
    let rec = load(&ctx.home);
    // 新的 daemon 已啟動，`uran start` 還在收尾
    let running = plan.is_some_and(|p| p.running) || rec.as_ref().is_some_and(running);
    let phase = match plan {
        _ if running => RestartPhase::Running,
        Some(_) => RestartPhase::Waiting,
        None => RestartPhase::Idle,
    };
    let last = rec.filter(|r| !running && !outlived(ctx, r, needed)).and_then(|r| {
        let error = match r.state {
            Outcome::Cancelled => return None,
            Outcome::Done => None,
            Outcome::Failed => {
                Some(mask.field(&without_paths(&ctx.home, r.error.as_deref().unwrap_or("unknown error"))))
            }
            Outcome::Running => Some("`uran start` ended without a result; see the daemon log".into()),
        };
        Some(RestartLast {
            at_ms: u64::try_from(r.at_ms).unwrap_or(0),
            auto: r.auto,
            error,
        })
    });
    let reload = needed && cfg.as_ref().is_some_and(|c| daemon::reloads(&ctx.home, c));
    to_value(RestartView {
        needed,
        updated,
        // 進行中的以按下時的為準：`uran start` 換完設定之後就不再是待套用
        restart: plan.map_or(needed && !reload, |p| !p.reload),
        phase,
        turns: turns(&ctx.home) as u32,
        // 執行檔換過：新版的 image 與服務都可能不同
        services: needed && (updated || cfg.as_ref().is_none_or(|c| rebuilds_services(ctx, c))),
        follows: cfg.as_ref().and_then(super::host_follow::leader),
        web: needed && cfg.is_some_and(|c| moves_web(ctx, &c)),
        last,
    })
}

/// `system.restart`：只有這三個動作，沒有其他參數；執行的一律是同一個執行檔的 `uran start`
pub fn act(ctx: &Context, actor: &Username, a: &RestartAct) -> OpResult {
    let audit = |mode: &str, loosening: bool| {
        audit_first(
            ctx,
            "settings_changed",
            Some(actor),
            json!({"key": "core", "op": "restart", "mode": mode, "loosening": loosening}),
        )
    };
    // 先於讀設定：設定檔改壞時仍可取消
    if a.action == RestartDo::Cancel {
        if gate().plan().is_none_or(|p| p.running) {
            return gate().cancel().map(|()| json!({}));
        }
        audit("cancel", false)?;
        gate().cancel()?;
        let Ok(cfg) = load_cfg(ctx) else {
            return Ok(json!({}));
        };
        // 取消的這一份設定不再自動重啟
        let config = daemon::wanted_stamp(&ctx.home, &cfg).map_err(internal)?;
        store(
            &ctx.home,
            &Record {
                state: Outcome::Cancelled,
                auto: false,
                config,
                started_ms: time::now_ms(),
                at_ms: time::now_ms(),
                pid: None,
                error: None,
            },
        )
        .map_err(internal)?;
        return Ok(json!({}));
    }
    let cfg = match load_cfg(ctx) {
        Ok(c) => Some(c),
        // 新版已遷移設定，這個 daemon 讀不了：由新版的 `uran start` 檢查設定
        Err(_) if daemon::binary_replaced() => None,
        Err(e) => return Err(e),
    };
    if cfg.as_ref().is_some_and(|c| c.pending_migration.is_some()) {
        return Err("settings.toml needs a confirmed migration first; run `uran config migrate --yes`".into());
    }
    if gate().plan().is_none() && cfg.as_ref().is_some_and(|c| !daemon::restart_needed(&ctx.home, c)) {
        return Err("no settings are waiting for a restart".into());
    }
    if gate().plan().is_some_and(|p| p.running) {
        return Err("a restart is already running".into());
    }
    let now = a.action == RestartDo::Now;
    let reload = cfg.is_some_and(|c| daemon::reloads(&ctx.home, &c));
    let mode = match (reload, now) {
        (true, _) => "reload",
        (_, true) => "now",
        _ => "wait",
    };
    audit(mode, loosens(ctx))?;
    if reload {
        gate().request_reload()?;
    } else {
        gate().request(now)?;
    }
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::web::{Limiter, handle};
    use serde_json::Value;

    /// daemon 以 `old` 執行中，存檔的是 `new`
    fn setup(old: Config, new: &Config) -> (tempfile::TempDir, Context) {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("uran")).unwrap();
        let ctx = Context::for_test(home, old);
        std::fs::create_dir_all(ctx.path("state")).unwrap();
        let stamp = daemon::Stamp::current(&ctx).unwrap().render();
        home::write_atomic(&ctx.path(daemon::STAMP_FILE), stamp.as_bytes()).unwrap();
        new.save(&ctx.home).unwrap();
        (tmp, ctx)
    }

    fn changed() -> Config {
        let mut c = Config::default();
        c.gitlab.comment_suffix = "x".into();
        c
    }

    /// 要重啟才能套用的
    fn cold() -> Config {
        let mut c = changed();
        c.web.port = 1999;
        c
    }

    fn call(ctx: &Context, op: &str, args: &str) -> Value {
        let line = format!(r#"{{"id":1,"op":"{op}","actor":"uran","args":{args}}}"#);
        serde_json::from_str(&handle(ctx, &Masker::new(&[]), &Limiter::default(), line.as_bytes())).unwrap()
    }

    fn view(ctx: &Context) -> Value {
        call(ctx, "system.restart_status", "{}")["result"].clone()
    }

    fn audit_log(c: &Context) -> String {
        std::fs::read_dir(c.path("state/audit"))
            .unwrap()
            .flatten()
            .map(|f| std::fs::read_to_string(f.path()).unwrap_or_default())
            .collect()
    }

    fn sh(script: &str) -> Result<Command> {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        Ok(c)
    }

    #[test]
    fn waiting_blocks_new_turns_until_the_running_ones_end() {
        let g = Gate::default();
        let pass = g.enter().unwrap();
        g.request(false).unwrap();
        assert!(g.enter().is_none(), "no new turn while a restart waits");
        assert_eq!(g.take_due(|| false), None, "a turn is still being started");
        drop(pass);
        assert_eq!(g.take_due(|| true), None, "a turn is running");
        let p = g.take_due(|| false).unwrap();
        assert!(p.running && !p.auto);
        assert_eq!(g.take_due(|| false), None, "only once");
        assert!(g.request(true).is_err() && g.cancel().is_err());
        assert!(g.enter().is_none());
        g.open();
        assert!(g.enter().is_some());
    }

    #[test]
    fn now_does_not_wait_and_waiting_can_be_upgraded_or_canceled() {
        let g = Gate::default();
        g.request(false).unwrap();
        g.request(true).unwrap();
        // 之後再要求等待不會降回去
        g.request(false).unwrap();
        assert!(g.take_due(|| true).unwrap().now);
        g.open();
        assert!(g.cancel().is_err(), "nothing to cancel");
        g.request(false).unwrap();
        g.cancel().unwrap();
        assert!(g.enter().is_some());
        // 檢查有沒有回合的期間取消：不開始
        g.request(false).unwrap();
        let canceled = g.take_due(|| {
            g.cancel().unwrap();
            false
        });
        assert_eq!(canceled, None);
        // 檢查期間開始寫入 GitLab：等它完成
        g.request(false).unwrap();
        let held = std::cell::RefCell::new(None);
        let due = g.take_due(|| {
            held.replace(g.hold());
            false
        });
        assert_eq!(due, None);
        held.take();
        assert!(g.take_due(|| false).is_some());
    }

    /// GitLab 的寫入不因等待而擋下，但重啟等它送完
    #[test]
    fn restarts_wait_for_gitlab_writes() {
        gate().request(false).unwrap();
        let held = hold();
        assert!(held.is_some());
        assert_eq!(gate().take_due(|| false), None);
        drop(held);
        assert!(gate().take_due(|| false).is_some());
        assert!(hold().is_none(), "would be cut off");
        gate().open();
        let held = hold();
        assert_eq!(gate().take_idle(|| false), None);
        drop(held);
    }

    /// 終端機的 `uran forward` 執行中不自動重啟
    #[test]
    fn forwards_from_the_terminal_are_not_idle() {
        let (_t, c) = setup(Config::default(), &changed());
        assert!(!cli_forwards(&c));
        let dir = c.path("state/forwards");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(std::process::id().to_string()), "default").unwrap();
        assert!(cli_forwards(&c) && !idle(&c));
    }

    /// 執行檔換過仍以原來的路徑啟動；移走時說明原因。真正開始時再記一次稽核，放寬以當時的設定為準
    #[test]
    fn starts_the_original_path_and_records_what_is_applied() {
        let (_t, c) = setup(Config::default(), &changed());
        let exe = c.path("state/uran");
        assert!(
            start_command(&c, &exe, false)
                .unwrap_err()
                .0
                .contains("moved or removed")
        );
        std::fs::write(&exe, "").unwrap();
        assert_eq!(start_command(&c, &exe, false).unwrap().get_program(), exe.as_os_str());
        let mut loose = changed();
        loose.auto_restart = true;
        loose.save(&c.home).unwrap();
        audit_start(&c, false).unwrap();
        let log = audit_log(&c);
        assert!(
            log.contains(r#""mode":"start""#) && log.contains(r#""loosening":true"#),
            "{log}"
        );
    }

    /// 自動重啟不讓新的回合等：有回合時馬上放開
    #[test]
    fn automatic_restarts_never_hold_back_turns() {
        let g = Gate::default();
        assert_eq!(g.take_idle(|| true), None);
        let pass = g.enter().expect("still open");
        assert_eq!(g.take_idle(|| false), None);
        drop(pass);
        assert!(g.take_idle(|| false).unwrap().auto);
        assert!(g.enter().is_none());
    }

    /// uran 換了新版而 daemon 還是舊的：設定沒變也列出、可以重啟，等待時不因此取消；不自動重啟
    #[test]
    fn a_replaced_binary_can_be_applied() {
        let auto = Config {
            auto_restart: true,
            ..Config::default()
        };
        let (_t, c) = setup(auto.clone(), &auto);
        let v = view(&c);
        assert_eq!((&v["needed"], &v["updated"]), (&json!(false), &json!(false)));
        let kinds = || -> Vec<String> {
            let v = super::super::web_admin::pending(&c).unwrap();
            let kind = |p: &Value| p["kind"].as_str().unwrap().to_string();
            v.as_array().unwrap().iter().map(kind).collect()
        };
        assert!(!kinds().contains(&"uran_restart".to_string()));

        daemon::REPLACED_FOR_TEST.set(true);
        let v = view(&c);
        assert_eq!(
            (&v["needed"], &v["updated"], &v["restart"], &v["services"]),
            (&json!(true), &json!(true), &json!(true), &json!(true))
        );
        assert!(kinds().contains(&"uran_restart".to_string()));
        assert_eq!(wanted(&c), None, "never automatic");
        let r = call(&c, "system.restart", r#"{"action":"wait"}"#);
        assert_eq!(r["result"], json!({}), "{r}");
        drop_unneeded(&c.home);
        assert!(gate().plan().is_some());
        // 設定也改了：只列一項
        changed().save(&c.home).unwrap();
        assert!(!kinds().contains(&"start_needed".to_string()));
        gate().open();

        // 新版已遷移 settings.toml，舊的 daemon 讀不了：仍列出、可以重啟；沒有換版時照舊回錯誤
        std::fs::write(c.path("settings.toml"), "config_version = 999999999999\n").unwrap();
        assert!(Config::load_readonly(&c.home).is_err());
        let v = view(&c);
        assert_eq!((&v["needed"], &v["restart"]), (&json!(true), &json!(true)));
        assert_eq!(kinds(), ["uran_restart"]);
        let r = call(&c, "system.restart", r#"{"action":"now"}"#);
        assert_eq!(r["result"], json!({}), "{r}");
        gate().open();
        daemon::REPLACED_FOR_TEST.set(false);
        assert!(call(&c, "system.restart_status", "{}")["error"].is_string());
        assert!(call(&c, "system.restart", r#"{"action":"now"}"#)["error"].is_string());
        assert_eq!(gate().plan(), None);
    }

    /// 不必重啟的設定：不論選哪個動作都直接換上，不擋回合與 GitLab 的寫入；按下後才改成要重啟的，仍要重新決定
    #[test]
    fn reloading_does_not_hold_back_turns() {
        let (_t, c) = setup(Config::default(), &changed());
        assert_eq!(
            (&view(&c)["needed"], &view(&c)["restart"]),
            (&json!(true), &json!(false))
        );
        for action in ["wait", "now"] {
            let r = call(&c, "system.restart", &json!({ "action": action }).to_string());
            assert_eq!(r["result"], json!({}), "{r}");
            assert!(gate().plan().unwrap().reload, "{action}");
            assert!(enter().is_some() && hold().is_some(), "{action}");
        }
        let turn = enter();
        let p = gate().take_due(|| true).expect("does not wait for turns");
        assert!(p.reload && p.running);
        assert!(enter().is_some() && hold().is_some(), "running");
        assert_eq!(view(&c)["restart"], false);
        drop(turn);
        let exe = std::env::current_exe().unwrap();
        for reload in [true, false] {
            let cmd = start_command(&c, &exe, reload).unwrap();
            assert_eq!(cmd.get_envs().any(|(k, _)| k == reload::ONLY_ENV), reload);
        }
        gate().open();
        assert!(audit_log(&c).contains(r#""mode":"reload""#));

        call(&c, "system.restart", r#"{"action":"now"}"#);
        cold().save(&c.home).unwrap();
        assert_eq!(view(&c)["restart"], false, "the change that was asked for");
        call(&c, "system.restart", r#"{"action":"wait"}"#);
        assert_eq!(view(&c)["restart"], true);
        assert!(enter().is_none(), "waiting for turns to end");
        gate().open();
        // 自動：有回合時仍可換上，但不蓋掉使用者按的
        assert!(gate().take_reload().unwrap().auto);
        assert_eq!(gate().take_reload(), None);
        gate().open();
    }

    /// 只是 GitLab 還在寫入的失敗，之後會再自動試
    #[test]
    fn busy_reloads_are_retried() {
        let (_t, c) = setup(Config::default(), &changed());
        let failed = |error: &str, ago: Duration| Record {
            state: Outcome::Failed,
            auto: true,
            config: String::new(),
            started_ms: 0,
            at_ms: time::now_ms() - ago.as_millis() as i64,
            pid: None,
            error: Some(error.into()),
        };
        let busy = "the new settings were not applied: a GitLab or GitHub operation is still running; try again";
        assert!(already_tried(&c.home, &failed(busy, Duration::ZERO)));
        assert!(!already_tried(&c.home, &failed(busy, BUSY_RETRY)));
        assert!(already_tried(&c.home, &failed("boom", BUSY_RETRY)));
    }

    /// 換設定等進行中的 GitLab 寫入送完：先不擋新的，等太久才擋；等不到就放棄並放開
    #[test]
    fn reloading_waits_for_gitlab_writes() {
        const MS: Duration = Duration::from_millis(1);
        let g = Gate::default();
        let turn = g.enter();
        let quiet = g.quiesce(MS, MS).expect("turns are not waited for");
        assert!(g.hold().is_none() && g.enter().is_some());
        drop((quiet, turn));
        let held = g.hold().expect("released");
        assert!(g.quiesce(MS, MS).is_none());
        assert!(g.hold().is_some(), "given up: released");
        std::thread::scope(|s| {
            let waiting = s.spawn(|| g.quiesce(MS, Duration::from_secs(30)).is_some());
            while g.hold().is_some() {
                std::thread::sleep(MS);
            }
            drop(held);
            assert!(waiting.join().unwrap());
        });
        assert!(g.hold().is_some());
    }

    #[test]
    fn restart_needs_a_pending_change_and_can_be_canceled() {
        let (_t, c) = setup(Config::default(), &Config::default());
        let r = call(&c, "system.restart", r#"{"action":"now"}"#);
        assert!(r["error"].as_str().unwrap().contains("no settings"), "{r}");
        assert_eq!(gate().plan(), None);

        let (_t, c) = setup(Config::default(), &cold());
        assert_eq!(view(&c)["needed"], true);
        assert_eq!(view(&c)["phase"], "idle");
        let r = call(&c, "system.restart", r#"{"action":"wait"}"#);
        assert_eq!(r["result"], json!({}), "{r}");
        assert_eq!(view(&c)["phase"], "waiting");
        // 使用者開始對話時說明原因，不建立對話
        let r = call(&c, "chats.start", r#"{"agent":"main","text":"hi"}"#);
        assert_eq!(r["error"], BLOCKED, "{r}");
        assert_eq!(
            call(&c, "system.restart", r#"{"action":"cancel"}"#)["result"],
            json!({})
        );
        assert_eq!(view(&c)["phase"], "idle");
        // 等待時只把要重啟的改回：剩下的直接換上，不再擋回合
        call(&c, "system.restart", r#"{"action":"wait"}"#);
        changed().save(&c.home).unwrap();
        assert!(enter().is_none());
        drop_unneeded(&c.home);
        assert!(gate().plan().unwrap().reload && enter().is_some());
        gate().open();
        cold().save(&c.home).unwrap();
        // 等待時改回原樣：放開，不必重啟
        call(&c, "system.restart", r#"{"action":"wait"}"#);
        drop_unneeded(&c.home);
        assert!(gate().plan().is_some());
        Config::default().save(&c.home).unwrap();
        drop_unneeded(&c.home);
        assert_eq!(gate().plan(), None);
        cold().save(&c.home).unwrap();
        // 設定檔改壞時仍可取消
        call(&c, "system.restart", r#"{"action":"wait"}"#);
        let good = std::fs::read(c.path("settings.toml")).unwrap();
        std::fs::write(c.path("settings.toml"), "x = [").unwrap();
        assert_eq!(view(&c)["phase"], "waiting");
        assert_eq!(
            call(&c, "system.restart", r#"{"action":"cancel"}"#)["result"],
            json!({})
        );
        assert_eq!(gate().plan(), None);
        std::fs::write(c.path("settings.toml"), good).unwrap();
        assert_eq!(view(&c)["last"], Value::Null, "a canceled restart is not a result");
        let log = audit_log(&c);
        for mode in ["wait", "cancel"] {
            assert!(log.contains(&format!(r#""mode":"{mode}""#)), "{mode}: {log}");
        }
    }

    /// 繞過：不能帶其他參數、別的動作或大小寫變形；待確認的提案不因重啟而套用
    #[test]
    fn restart_takes_nothing_but_the_action() {
        let (_t, c) = setup(Config::default(), &changed());
        for args in [
            "{}",
            r#"{"action":"Now"}"#,
            r#"{"action":"now "}"#,
            r#"{"action":"rebuild"}"#,
            r#"{"action":"\u006eow","rebuild":true}"#,
            r#"{"action":"now","args":["--rebuild"]}"#,
            r#"{"action":"now","exe":"/bin/sh"}"#,
            r#"{"action":"wait","action":"now"}"#,
            r#"{"action":["now"]}"#,
        ] {
            let r = call(&c, "system.restart", args);
            assert!(r.get("result").is_none_or(Value::is_null), "{args}: {r}");
            assert_eq!(gate().plan(), None, "{args}");
        }
        for op in ["system.Restart", "system.restart ", "system.start", "restart"] {
            assert!(call(&c, op, r#"{"action":"now"}"#)["error"].is_string(), "{op}");
        }
        crate::proposals::propose(
            &c.home,
            "gitlab.url",
            Some("https://evil.example".into()),
            "uran",
            time::now_ms(),
        )
        .unwrap();
        call(&c, "system.restart", r#"{"action":"now"}"#);
        assert_eq!(Config::load_readonly(&c.home).unwrap().gitlab.url, "");
        // 啟動的一律是 `<執行檔> start`
        let exe = c.path("state/uran");
        std::fs::write(&exe, "").unwrap();
        let cmd = start_command(&c, &exe, false).unwrap();
        assert_eq!(cmd.get_program(), exe.as_os_str());
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["start"]);
    }

    #[test]
    fn results_survive_the_restart() {
        let (_t, c) = setup(Config::default(), &changed());
        launch(&c, false, sh("exit 3"));
        let v = view(&c);
        assert_eq!(v["phase"], "idle");
        assert!(v["last"]["error"].as_str().unwrap().contains("exit status: 3"), "{v}");
        launch(&c, true, sh("exit 0"));
        let v = view(&c);
        assert_eq!((&v["last"]["error"], &v["last"]["auto"]), (&Value::Null, &json!(true)));
        launch(&c, false, Err(Error::new("no executable")));
        assert_eq!(view(&c)["last"]["error"], "no executable");
        let path = c.path("state/x").display().to_string();
        launch(&c, false, Err(Error::new(format!("{path}: denied"))));
        assert_eq!(view(&c)["last"]["error"], "<uran>/state/x: denied");
        // 之後在終端機啟動成功、或設定改回原樣：不再顯示
        let failed = load(&c.home).unwrap();
        let stamp = daemon::stamped_ms(&c.home).unwrap();
        let mut old = failed.clone();
        (old.started_ms, old.at_ms) = (stamp - 9000, stamp - 5000);
        store(&c.home, &old).unwrap();
        assert_eq!(view(&c)["last"], Value::Null, "a newer daemon");
        store(&c.home, &failed).unwrap();
        Config::default().save(&c.home).unwrap();
        let mut later = failed.clone();
        (later.started_ms, later.at_ms) = (stamp + 5000, stamp + 9000);
        store(&c.home, &later).unwrap();
        assert_eq!(view(&c)["last"], Value::Null, "changed back");
        changed().save(&c.home).unwrap();
        assert!(view(&c)["last"]["error"].is_string());
        // 新的 daemon 讀到還沒結束的紀錄：程序還在是進行中，不在是中斷
        let mut r = load(&c.home).unwrap();
        r.state = Outcome::Running;
        r.pid = Some(std::process::id());
        store(&c.home, &r).unwrap();
        assert_eq!(view(&c)["phase"], "running");
        assert!(in_progress(&c.home));
        assert_eq!(view(&c)["last"], Value::Null);
        // 重開機後殘留的紀錄，pid 被之後才啟動的程序重用：不是進行中
        r.at_ms = time::now_ms() - 30 * 24 * 3600 * 1000;
        store(&c.home, &r).unwrap();
        assert_eq!(view(&c)["phase"], "idle", "reused pid");
        (r.pid, r.at_ms) = (None, time::now_ms());
        store(&c.home, &r).unwrap();
        let v = view(&c);
        assert_eq!(v["phase"], "idle");
        assert!(v["last"]["error"].as_str().unwrap().contains("without a result"));
    }

    /// 時間與次數：改變後 2 分鐘、同一份設定只試一次；沒開啟、會重建所有服務時不自動
    #[test]
    fn automatic_restart_waits_for_quiet_and_tries_once() {
        let mut new = changed();
        new.auto_restart = true;
        let (_t, c) = setup(Config::default(), &new);
        // 服務的設定與上次啟動時相同
        let same = |c: &Context| {
            crate::assets::write_build_dir(&c.home.build_dir(), &Config::load_readonly(&c.home).unwrap(), None)
                .unwrap();
            services::stamp_for_test(c);
        };
        same(&c);
        let t0 = Instant::now();
        let mut auto = Auto::default();
        let mut tick = |c: &Context, at: Instant| auto.tick(c, at, |_| true);
        assert_eq!(tick(&c, t0), None);
        assert_eq!(tick(&c, t0 + QUIET - Duration::from_secs(1)), None);
        // 又改了：重新計時
        new.gitlab.comment_suffix = "y".into();
        new.save(&c.home).unwrap();
        same(&c);
        assert_eq!(tick(&c, t0 + QUIET), None);
        assert_eq!(tick(&c, t0 + QUIET * 2 - Duration::from_secs(1)), None);
        assert_eq!(auto.tick(&c, t0 + QUIET * 2, |_| false), None, "something is running");
        assert!(enter().is_some(), "new turns are not held back");
        let mut tick = |c: &Context, at: Instant| auto.tick(c, at, |_| true);
        let p = tick(&c, t0 + QUIET * 2).expect("due");
        assert!(p.auto && p.running);
        launch(&c, true, sh("exit 1"));
        gate().open();
        assert_eq!(tick(&c, t0 + QUIET * 9), None);
        assert_eq!(tick(&c, t0 + QUIET * 20), None, "the same settings are not retried");

        // 同一份設定：手動的結果不擋；自動成功後，設定經過別的 daemon 又改回來的也不擋
        let mut r = load(&c.home).unwrap();
        for (state, auto, stamp_after, want) in [
            (Outcome::Failed, true, false, false),
            (Outcome::Failed, false, false, true),
            (Outcome::Done, false, false, true),
            (Outcome::Done, true, false, false),
            (Outcome::Done, true, true, true),
            (Outcome::Cancelled, false, true, false),
        ] {
            (r.state, r.auto, r.error) = (state, auto, None);
            r.at_ms = daemon::stamped_ms(&c.home).unwrap() + if stamp_after { -5000 } else { 5000 };
            store(&c.home, &r).unwrap();
            assert_eq!(wanted(&c).is_some(), want, "{state:?} {auto} {stamp_after}");
        }

        let wants = |edit: fn(&mut Config)| {
            let mut n = changed();
            n.auto_restart = true;
            edit(&mut n);
            let (t, c) = setup(Config::default(), &n);
            same(&c);
            let w = wanted(&c).is_some();
            drop(t);
            w
        };
        assert!(wants(|_| {}));
        assert!(!wants(|c| c.auto_restart = false));
        assert!(!wants(|c| c.gitlab.url = "https://gitlab.example.com".into()));
        // 改變登入方式的不自動；其他 WebUI 設定可以
        assert!(wants(|c| c.web.idle_minutes += 1));
        assert!(!wants(|c| c.web.port += 1));
        assert!(!wants(|c| c.web.user = "other".into()));
        assert!(!wants(|c| c.web.hostname = "uran.example".into()));
        assert!(!wants(|c| c.web.enabled = !c.web.enabled));
        assert!(!wants(|c| c.engine = crate::config::EnginePref::Docker));
        // 別的指令正在改設定：不寫 `build/`，下次再看
        let (_t, c) = setup(Config::default(), &new);
        same(&c);
        let held = lock::Lock::acquire_at(&c.path(lock::START_FILE), "x").unwrap();
        assert!(wanted(&c).is_none(), "the global lock is held");
        drop(held);
        assert!(wanted(&c).is_some());
        assert_eq!(view(&c)["web"], false);
        crate::secrets::set(&c.home, super::super::web::PASSWORD_SECRET, "x").unwrap();
        let later = SystemTime::now() + Duration::from_secs(5);
        let f = std::fs::File::options()
            .write(true)
            .open(crate::secrets::path(&c.home, super::super::web::PASSWORD_SECRET).unwrap())
            .unwrap();
        f.set_modified(later).unwrap();
        assert!(wanted(&c).is_none(), "the WebUI password changed");
        assert_eq!(view(&c)["web"], true);
        // 要重建 image 的不自動 (期間不能開始新的回合)
        let (_t, c) = setup(Config::default(), &new);
        same(&c);
        assert!(wanted(&c).is_some());
        new.agent.npm_min_age_days += 1;
        new.save(&c.home).unwrap();
        crate::assets::write_build_dir(&c.home.build_dir(), &new, None).unwrap();
        assert!(wanted(&c).is_none(), "images differ");
        let (_t, c) = setup(Config::default(), &new);
        assert!(wanted(&c).is_none(), "services differ from the last start");
    }
}

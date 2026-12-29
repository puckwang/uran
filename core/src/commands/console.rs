//! 手機遙控台 (`console.enabled`，`docs/console.md`)：在自己的容器執行 `claude remote-control`，以手機的 Claude app 指揮
//! 所有 Agent。Claude 在裡面沒有檔案、指令與網頁 tool，只能用 core 提供的 MCP tool ([`super::console_tools`])。
//!
//! ```text
//! 手機 ─ Anthropic ◀─ 只往外連 ─ claude remote-control ─ bridge.mjs mcp ─ unix socket ─ bridge.mjs serve ◀─ exec -i ─ daemon
//! ```
//!
//! 身分由這條 `exec` 決定，不經 miranda：agent 不在這個容器的網路上，也沒有它的 socket。
//! 容器在每次 (重新) 開始時重建：不會留下上一個 daemon 的 server，也換上新的 image。

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::console_tools::{self as tools, Conn, Local, Uran};
use super::remote::{End, Output, SETTLE, SETUP_RETRY, backoff, end_of};
use super::web::{self, Limiter, Masker};
use super::{CONSOLE_PROFILE, Context, agent};
use crate::audit::Audit;
use crate::cli::ConsoleCmd;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::lock::{self, Lock};
use crate::{assets, home, process, sanitize};

const CONTAINER: &str = "uran-console";
const IMAGE: &str = "localhost/uran-agent:latest";
const SERVICES: [&str; 2] = ["console", "egress-console"];
const NODE: &str = "/usr/local/bin/node";
const BRIDGE: &str = "/opt/uran-console/bridge.mjs";
const CLAUDE: &str = "/usr/local/bin/claude";
/// `claude remote-control` 開 session 的資料夾 (容器內；`compose.yml` 的 working_dir)
const WORKDIR: &str = "/home/agent/console";
/// 遙控台自己的資料：`home/` 掛為容器的家目錄 (登入狀態、對話紀錄)
const DIR: &str = "console";
/// `uran console setup` 執行中：daemon 讓出容器
const SETUP_LOCK: &str = "state/console-setup.lock";
/// 給 `uran console status` 看的狀態
const STATUS: &str = "state/console.json";
const TICK: Duration = Duration::from_secs(2);
/// 還沒登入或同意啟用時多久再試：只有 `uran console setup` 能解決，它結束後馬上再試
const SETUP_WAIT: Duration = Duration::from_secs(900);
/// 同時的手機對話
const CAPACITY: &str = "4";
/// 同時處理的請求 (`wait_for_updates` 會一直佔著一個)
const MAX_CALLS: usize = 32;
/// bridge 的一行：MCP 的一行再包一層 JSON
const MAX_LINE: u64 = 5 * 1024 * 1024;

pub fn home_dir(home: &home::Home) -> PathBuf {
    home.path(DIR).join("home")
}

// ---------------------------------------------------------------- 狀態

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Status {
    /// `off`、`starting`、`on`、`setup` (要執行 `uran console setup`)、`retry`
    state: String,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    url: Option<String>,
}

static ON: AtomicBool = AtomicBool::new(false);

/// 正在執行 (休眠時會斷線)
pub(super) fn on() -> bool {
    ON.load(Ordering::SeqCst)
}

/// 狀態改變時寫檔與記 log
struct Report<'a> {
    path: PathBuf,
    mask: &'a Masker,
    last: Option<Status>,
}

impl Report<'_> {
    fn set(&mut self, state: &str, message: Option<&str>, url: Option<String>) {
        ON.store(matches!(state, "starting" | "on"), Ordering::SeqCst);
        let now = Status {
            state: state.into(),
            message: message.map(|m| self.mask.field(m)),
            url,
        };
        if self.last.as_ref() == Some(&now) {
            return;
        }
        if self.last.as_ref().map(|s| (&s.state, &s.message)) != Some((&now.state, &now.message)) {
            let why = now.message.as_deref().map(|m| format!(" ({m})")).unwrap_or_default();
            dlog!("phone console: {state}{}", sanitize::terminal_safe(&why));
        }
        let text = serde_json::to_vec(&now).unwrap_or_default();
        if let Err(e) = home::write_atomic(&self.path, &text) {
            dlog!("phone console: {}", e.0);
        }
        self.last = Some(now);
    }
}

// ---------------------------------------------------------------- daemon

/// 現在要不要執行 (每次重讀設定；讀不到時為 `None`：維持現狀)
fn wanted(ctx: &Context) -> Option<bool> {
    let cfg = Config::load_readonly(&ctx.home).ok()?;
    Some(cfg.console.enabled)
}

/// `uran console setup` 正在使用容器
fn setting_up(ctx: &Context) -> bool {
    lock::holder(&ctx.path(SETUP_LOCK)).is_ok_and(|h| h.is_some())
}

pub(super) fn serve(ctx: &Context, mask: &Masker) {
    let mut report = Report {
        path: ctx.path(STATUS),
        mask,
        last: None,
    };
    let (mut removed, mut failures) = (false, 0);
    loop {
        if wanted(ctx) != Some(true) {
            report.set("off", None, None);
            if !removed {
                removed = remove(ctx);
            }
            failures = 0;
            std::thread::sleep(TICK);
            continue;
        }
        removed = false;
        if setting_up(ctx) {
            report.set("setup", Some("`uran console setup` is running"), None);
            std::thread::sleep(TICK);
            continue;
        }
        report.set("starting", None, None);
        let started = Instant::now();
        let end = up(ctx, false)
            .and_then(|up| if up { session(ctx, mask, &mut report) } else { Ok(None) })
            .unwrap_or_else(|e| Some(End::Other(e.0)));
        ON.store(false, Ordering::SeqCst);
        // 關閉或讓給 setup：不是失敗
        let Some(end) = end else { continue };
        let wait = match &end {
            End::Login => {
                report.set(
                    "setup",
                    Some("not logged in to claude.ai: run `uran console setup`"),
                    None,
                );
                SETUP_WAIT
            }
            End::Setup => {
                report.set(
                    "setup",
                    Some("Remote Control is not enabled yet: run `uran console setup`"),
                    None,
                );
                SETUP_WAIT
            }
            End::Other(why) => {
                failures = if started.elapsed() > SETUP_RETRY {
                    1
                } else {
                    failures + 1
                };
                report.set("retry", Some(why), None);
                backoff(failures)
            }
        };
        let until = Instant::now() + wait;
        let mut paused = false;
        while Instant::now() < until && wanted(ctx) != Some(false) {
            // setup 做完：馬上再試
            let now = setting_up(ctx);
            if paused && !now {
                break;
            }
            paused = now;
            std::thread::sleep(TICK);
        }
    }
}

/// 移除容器 (只動這個資料目錄的)。沒有容器也算完成；有人持有全域鎖時之後再試
fn remove(ctx: &Context) -> bool {
    match ours(ctx) {
        Some(true) => {}
        Some(false) => return true,
        // 問不到容器引擎：不知道還在不在，之後再試
        None => return false,
    }
    let Ok(_lock) = Lock::acquire_at(&ctx.path(lock::START_FILE), "another uran is starting services") else {
        return false;
    };
    ctx.compose_all()
        .and_then(|mut cmd| {
            process::run_timeout(
                cmd.args(["rm", "-s", "-f"]).args(SERVICES).stderr(Stdio::null()),
                Duration::from_secs(60),
            )
        })
        .inspect_err(|e| dlog!("phone console: {}", sanitize::terminal_safe(&e.0)))
        .is_ok()
}

/// 有沒有這個資料目錄的遙控台容器 (含它的 egress)；問不到時為 `None`
fn ours(ctx: &Context) -> Option<bool> {
    let filter = format!("label=io.uran.home={}", super::home_id(&ctx.home));
    let names = process::output_within(
        ctx.engine()
            .ok()?
            .cli()
            .args(["ps", "-a", "--filter", &filter, "--format", "{{.Names}}"]),
        Duration::from_secs(20),
    )?;
    Some(names.lines().any(|n| n == CONTAINER || n.contains(SERVICES[1])))
}

fn check_label(ctx: &Context) -> Result<()> {
    let id = process::output_within(
        ctx.engine()?.cli().args([
            "inspect",
            "--type",
            "container",
            "-f",
            r#"{{index .Config.Labels "io.uran.home"}}"#,
            CONTAINER,
        ]),
        Duration::from_secs(20),
    );
    if id.is_some_and(|i| i.trim() == super::home_id(&ctx.home)) {
        return Ok(());
    }
    Err(Error::new(format!(
        "{CONTAINER} does not belong to this data directory (label io.uran.home); not connecting"
    )))
}

/// 家目錄 (容器可寫；上層由 uran 建立) 與第一次的 `~/.claude.json`：略過介面的導覽，信任自己的空資料夾
fn prepare(h: &home::Home) -> Result<()> {
    let root = home::create_dirs_nofollow(&h.root, Path::new(DIR))?;
    let dir = home::create_dirs_nofollow(&root, Path::new("home"))?;
    home::create_dirs_nofollow(&dir, Path::new("console"))?;
    let first = json!({
        "hasCompletedOnboarding": true,
        "projects": {WORKDIR: {"hasTrustDialogAccepted": true}},
    });
    let file = dir.join(".claude.json");
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&file) {
        Ok(mut f) => f
            .write_all(first.to_string().as_bytes())
            .map_err(|e| Error::io(file.display(), e)),
        // 之後由容器內的 Claude Code 管理：不讀也不改
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(Error::io(file.display(), e)),
    }
}

/// 重建並啟動容器。`setup`：由 `uran console setup` 執行；daemon 等鎖的期間它開始了時讓給它 (不可重建它正在登入的容器)
fn up(ctx: &Context, setup: bool) -> Result<bool> {
    // exec 的內容能操作所有 Agent
    if let Some(why) = web::insecure_engine_host(&|v| std::env::var(v).ok()) {
        return Err(Error::new(why));
    }
    prepare(&ctx.home)?;
    let _lock = Lock::wait_at(&ctx.path(lock::START_FILE), "another uran is starting services", 900)?;
    if !setup && setting_up(ctx) {
        return Ok(false);
    }
    let engine = ctx.engine()?;
    if !process::succeeds(engine.cli().args(["image", "inspect", IMAGE])) {
        return Err(Error::new("the agent image is not built yet; run `uran start`"));
    }
    let mut cmd = engine.compose();
    cmd.args([
        "--profile",
        CONSOLE_PROFILE,
        "up",
        "-d",
        "--no-build",
        "--force-recreate",
    ]);
    process::run(cmd.args(SERVICES))?;
    check_label(ctx)?;
    Ok(true)
}

fn exec(ctx: &Context, tty: bool) -> Result<Command> {
    let mut cmd = ctx.engine()?.cli();
    cmd.args(["exec", if tty { "-it" } else { "-i" }, CONTAINER]);
    Ok(cmd)
}

fn telemetry(ctx: &Context) -> Result<bool> {
    Ok(Config::load_readonly(&ctx.home)?.agent.telemetry)
}

/// `claude remote-control`；不帶 `--settings`：權限只由容器唯讀的 managed-settings 決定
fn claude_server(ctx: &Context, tty: bool) -> Result<Command> {
    let mut cmd = exec(ctx, tty)?;
    if telemetry(ctx)? {
        // Trusted Devices 要有它
        cmd.args(agent::TELEMETRY_ON);
    }
    cmd.args([
        CLAUDE,
        "remote-control",
        "--name",
        "uran",
        "--permission-mode",
        "default",
        "--spawn",
        "same-dir",
        "--capacity",
        CAPACITY,
    ]);
    Ok(cmd)
}

/// 結束時停止 (容器內的程序在下次重建或移除容器時一起結束)
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn(mut cmd: Command, what: &str) -> Result<Running> {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map(Running)
        .map_err(|e| Error::io(what, e))
}

/// 執行到其中一個結束；`None`：關閉了，或 `uran console setup` 要用
fn session(ctx: &Context, mask: &Masker, report: &mut Report<'_>) -> Result<Option<End>> {
    let mut cmd = exec(ctx, false)?;
    cmd.args([NODE, BRIDGE, "serve"]);
    let mut bridge = spawn(cmd, "exec the console bridge")?;
    let (Some(stdin), Some(stdout)) = (bridge.0.stdin.take(), bridge.0.stdout.take()) else {
        return Err(Error::new("console bridge: no stdio"));
    };
    let bridge_log = Output::default();
    if let Some(e) = bridge.0.stderr.take() {
        bridge_log.read(e);
    }
    let local = Local {
        ctx,
        mask,
        limiter: Limiter::default(),
    };
    std::thread::scope(|scope| {
        let relay = scope.spawn(|| relay(&local, stdout, Box::new(stdin)));
        // 先讓 bridge 收到連線，Claude Code 才找得到 tool (它也會自己重試)
        let sends = telemetry(ctx).unwrap_or(false);
        let ended = claude_server(ctx, false).and_then(|cmd| {
            let mut claude = spawn(cmd, "exec claude remote-control")?;
            let started = Instant::now();
            let output = Output::default();
            if let Some(o) = claude.0.stdout.take() {
                output.read(o);
            }
            if let Some(e) = claude.0.stderr.take() {
                output.read(e);
            }
            loop {
                // 改了使用統計：重新啟動才生效
                if wanted(ctx) == Some(false) || setting_up(ctx) || telemetry(ctx).is_ok_and(|t| t != sends) {
                    return Ok(None);
                }
                if relay.is_finished() {
                    return Ok(Some(End::Other(format!(
                        "the console bridge ended: {}",
                        bridge_log.text().trim()
                    ))));
                }
                if !matches!(claude.0.try_wait(), Ok(None)) {
                    // 輸出的 thread 可能還沒讀完最後一段
                    std::thread::sleep(Duration::from_millis(100));
                    return Ok(Some(end_of(&output.text())));
                }
                if output.url().is_some() || started.elapsed() >= SETTLE {
                    report.set("on", None, output.url());
                }
                std::thread::sleep(TICK);
            }
        });
        // 結束 bridge：relay 讀到 EOF，等待中的呼叫也停止
        drop(bridge);
        ended
    })
}

// ---------------------------------------------------------------- bridge

/// bridge 的一行 (`runtime/console/bridge.mjs`)
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Frame {
    c: u64,
    #[serde(default)]
    open: bool,
    #[serde(default)]
    close: bool,
    #[serde(default)]
    m: Option<String>,
}

type Out = Box<dyn Write + Send>;

fn reply(out: &Mutex<Out>, c: u64, m: &str) {
    let line = json!({"c": c, "m": m}).to_string() + "\n";
    let mut o = out.lock().unwrap_or_else(|e| e.into_inner());
    // 寫不進去：bridge 已結束，由讀取的一方發現
    let _ = o.write_all(line.as_bytes()).and_then(|()| o.flush());
}

/// 每條連線的請求 → tool；讀到 EOF 為止。每個請求一個 thread (`wait_for_updates` 會等很久)
fn relay(u: &dyn Uran, from: impl Read, to: Out) {
    let out = Mutex::new(to);
    let calls = AtomicUsize::new(0);
    let mut conns: HashMap<u64, Arc<Conn>> = HashMap::new();
    let mut from = BufReader::new(from);
    std::thread::scope(|scope| {
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match from.by_ref().take(MAX_LINE).read_until(b'\n', &mut buf) {
                Ok(1..) if buf.ends_with(b"\n") => {}
                // EOF，或超過上限的一行
                _ => break,
            }
            let Ok(f) = serde_json::from_slice::<Frame>(&buf) else {
                break;
            };
            if f.open {
                conns.insert(f.c, Arc::default());
            }
            if f.close
                && let Some(c) = conns.remove(&f.c)
            {
                c.closed.store(true, Ordering::SeqCst);
            }
            let (Some(conn), Some(m)) = (conns.get(&f.c).cloned(), f.m) else {
                continue;
            };
            let (out, calls, c) = (&out, &calls, f.c);
            if calls.fetch_add(1, Ordering::SeqCst) >= MAX_CALLS {
                calls.fetch_sub(1, Ordering::SeqCst);
                if let Some(busy) = busy(&m) {
                    reply(out, c, &busy);
                }
                continue;
            }
            scope.spawn(move || {
                if let Some(r) = tools::answer(u, &conn, &m) {
                    reply(out, c, &r);
                }
                calls.fetch_sub(1, Ordering::SeqCst);
            });
        }
        for c in conns.values() {
            c.closed.store(true, Ordering::SeqCst);
        }
    });
}

fn busy(m: &str) -> Option<String> {
    let id = serde_json::from_str::<serde_json::Value>(m).ok()?.get("id")?.clone();
    Some(
        json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": "too many calls at once"}}).to_string(),
    )
}

// ---------------------------------------------------------------- CLI

pub fn run(ctx: &Context, cmd: ConsoleCmd) -> Result<()> {
    match cmd {
        ConsoleCmd::Status => status(ctx),
        ConsoleCmd::Setup => setup(ctx),
        ConsoleCmd::Logout => logout(ctx),
    }
}

fn enabled(ctx: &Context) -> Result<()> {
    if ctx.cfg.console.enabled {
        return Ok(());
    }
    Err(Error::new(
        "the phone console is off; turn it on first with `uran config set console.enabled true --yes`",
    ))
}

fn status(ctx: &Context) -> Result<()> {
    if !ctx.cfg.console.enabled {
        println!("off (uran config set console.enabled true --yes)");
        return Ok(());
    }
    if lock::holder(&ctx.path(super::daemon::PID_FILE))?.is_none() {
        println!("not running: the core daemon is not running (uran start)");
        return Ok(());
    }
    let s: Status = std::fs::read(ctx.path(STATUS))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let what = match s.state.as_str() {
        "on" => "ready: open the Claude app on your phone and pick \"uran\" under Code",
        "setup" => "needs setup",
        "retry" => "not connected; uran keeps trying",
        _ => "starting",
    };
    println!("{what}");
    for line in [s.message, s.url].into_iter().flatten() {
        println!("{}", sanitize::terminal_safe(&line));
    }
    Ok(())
}

fn record(ctx: &Context, op: &str) -> Result<()> {
    Audit::open_host(&ctx.home.root)?.try_record("console", json!({"op": op, "via": "cli"}))
}

/// 登入，並在終端機執行一次 `claude remote-control` 回答它的確認；結束後由 daemon 接手
fn setup(ctx: &Context) -> Result<()> {
    use std::io::IsTerminal;
    enabled(ctx)?;
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        return Err(Error::new("uran console setup needs a terminal"));
    }
    let _setup = Lock::acquire_at(&ctx.path(SETUP_LOCK), "uran console setup is already running")?;
    record(ctx, "setup")?;
    // daemon 看到鎖之後停下；重建容器也會停掉它的 server
    std::thread::sleep(TICK);
    up(ctx, true)?;
    let mut check = exec(ctx, false)?;
    if process::succeeds(check.args([CLAUDE, "auth", "status"]).stdin(Stdio::null())) {
        println!("already logged in to claude.ai (uran console logout to change the account)");
    } else {
        println!("step 1: log in to claude.ai (open the printed link, then paste the code here)\n");
        process::run(exec(ctx, true)?.args([CLAUDE, "auth", "login", "--claudeai"]))?;
    }
    println!(
        "\nstep 2: answer the questions of Remote Control (y). When it shows a link or \"Connected\", press Ctrl-C;\n\
         the core daemon keeps it running from then on.\n"
    );
    // `exec -it` 期間終端機是 raw mode：Ctrl-C 只送到容器內的 server
    let _ = claude_server(ctx, true)?.status();
    println!("\ndone. uran connects within about a minute; check with `uran console status`");
    Ok(())
}

/// 刪除登入狀態與對話紀錄
pub(super) fn forget(h: &home::Home) -> Result<()> {
    assets::remove_tree(&h.path(DIR))
}

fn logout(ctx: &Context) -> Result<()> {
    if wanted(ctx) != Some(false) {
        return Err(Error::new(
            "turn the phone console off first: `uran config set console.enabled false`",
        ));
    }
    record(ctx, "logout")?;
    if !remove(ctx) {
        return Err(Error::new(
            "could not remove its container (the container engine does not answer, or another uran is starting services); try again in a minute",
        ));
    }
    forget(&ctx.home)?;
    println!(
        "removed the login and the transcripts on this computer. also sign it out on claude.ai under Settings > Claude Code"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::console_tools::tests::Fake;
    use super::*;
    use crate::home::Home;

    fn home() -> (tempfile::TempDir, Home) {
        let tmp = tempfile::tempdir().unwrap();
        let h = Home::open_at(&tmp.path().join("home")).unwrap();
        (tmp, h)
    }

    #[test]
    fn the_console_has_its_own_home_and_does_not_follow_links() {
        let (tmp, h) = home();
        prepare(&h).unwrap();
        let dir = home_dir(&h);
        assert!(dir.join("console").is_dir());
        let first = std::fs::read_to_string(dir.join(".claude.json")).unwrap();
        // 只信任自己的空資料夾；啟用 Remote Control 由使用者回答
        let v: serde_json::Value = serde_json::from_str(&first).unwrap();
        assert_eq!(v["projects"].as_object().unwrap().keys().collect::<Vec<_>>(), [WORKDIR]);
        assert!(!first.to_lowercase().contains("remote"));
        // Claude Code 改過的不動
        std::fs::write(dir.join(".claude.json"), "mine").unwrap();
        prepare(&h).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join(".claude.json")).unwrap(), "mine");

        // 容器能把檔案與資料夾換成 symlink：不可寫到外面
        let out = tmp.path().join("outside");
        std::fs::create_dir(&out).unwrap();
        std::fs::remove_file(dir.join(".claude.json")).unwrap();
        std::os::unix::fs::symlink(out.join("x"), dir.join(".claude.json")).unwrap();
        prepare(&h).unwrap();
        assert!(!out.join("x").exists());
        std::fs::remove_dir(dir.join("console")).unwrap();
        std::os::unix::fs::symlink(&out, dir.join("console")).unwrap();
        assert!(prepare(&h).is_err());
        // 刪除時也不跟隨
        std::fs::write(out.join("keep"), "x").unwrap();
        forget(&h).unwrap();
        assert!(!h.path(DIR).exists() && out.join("keep").exists());
        forget(&h).unwrap();
    }

    /// 測試用的輸出
    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);
    impl Write for Sink {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn relayed(input: &str) -> Vec<String> {
        let (f, sink) = (Fake::on(), Sink::default());
        relay(&f, input.as_bytes(), Box::new(sink.clone()));
        let out = sink.0.lock().unwrap().clone();
        String::from_utf8(out).unwrap().lines().map(String::from).collect()
    }

    #[test]
    fn each_connection_gets_its_own_answers() {
        let ping = |c: u64, id: u64| json!({"c": c, "m": json!({"id": id, "method": "ping"}).to_string()}).to_string();
        let open = |c: u64| format!("{{\"c\":{c},\"open\":true}}");
        let mut out = relayed(
            &[open(1), open(2), ping(1, 7), ping(2, 9), ping(3, 1)]
                .map(|l| l + "\n")
                .concat(),
        );
        out.sort();
        assert_eq!(out.len(), 2, "a connection that was not opened gets nothing: {out:?}");
        assert!(
            out[0].starts_with(r#"{"c":1,"#) && out[0].contains(r#"\"id\":7"#),
            "{out:?}"
        );
        assert!(
            out[1].starts_with(r#"{"c":2,"#) && out[1].contains(r#"\"id\":9"#),
            "{out:?}"
        );
        // 關閉後不再回答；認不得的一行結束整條連線
        let closed = "{\"c\":1,\"close\":true}".to_string();
        assert!(relayed(&[open(1), closed, ping(1, 7)].map(|l| l + "\n").concat()).is_empty());
        for bad in ["{", r#"{"c":-1,"open":true}"#, r#"{"c":1,"host":"vm"}"#, "[]"] {
            let lines = [open(1), bad.to_string(), ping(1, 7)].map(|l| l + "\n").concat();
            assert!(relayed(&lines).is_empty(), "{bad}");
        }
    }

    /// 斷線時等待中的 `wait_for_updates` 要結束，不留下 thread
    #[test]
    fn a_waiting_call_ends_with_the_connection() {
        let call = json!({"id": 1, "method": "tools/call", "params": {"name": "wait_for_updates"}}).to_string();
        let lines = format!("{{\"c\":1,\"open\":true}}\n{}\n", json!({"c": 1, "m": call}));
        let out = relayed(&lines);
        assert!(out.len() == 1 && out[0].contains("cancelled"), "{out:?}");
    }

    fn node() -> Option<PathBuf> {
        let found = std::env::var_os("PATH")
            .iter()
            .flat_map(std::env::split_paths)
            .map(|d| d.join("node"))
            .find(|p| p.is_file());
        assert!(
            found.is_some() || std::env::var_os("URAN_REQUIRE_HELPER_TESTS").is_none(),
            "node is missing"
        );
        found
    }

    /// 真的 bridge.mjs：Claude Code 的一方 ↔ socket ↔ core；core 重啟後接得回來
    #[test]
    fn the_bridge_carries_mcp_and_survives_a_restart_of_core() {
        let Some(node) = node() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let start = |mode: &str| {
            let mut c = Command::new(&node);
            c.arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../runtime/console/bridge.mjs"))
                .arg(mode)
                .env("URAN_CONSOLE_SOCKET", tmp.path().join("s"));
            spawn(c, "node").unwrap()
        };
        let mut mcp = start("mcp");
        let mut ask = mcp.0.stdin.take().unwrap();
        let mut answers = BufReader::new(mcp.0.stdout.take().unwrap()).lines();
        let mut send = |id: u64, method: &str, name: &str| {
            writeln!(
                ask,
                "{}",
                json!({"jsonrpc": "2.0", "id": id, "method": method, "params": {"name": name}})
            )
            .unwrap();
        };
        let mut next = || serde_json::from_str::<serde_json::Value>(&answers.next().unwrap().unwrap()).unwrap();
        // 還沒接上：呼叫立即失敗，初始化等接上
        send(1, "tools/call", "overview");
        assert_eq!(next()["error"]["code"], -32000);
        send(2, "initialize", "");
        for round in 0..2 {
            let mut core = start("serve");
            let (i, o) = (core.0.stdin.take().unwrap(), core.0.stdout.take().unwrap());
            std::thread::scope(|s| {
                let done = s.spawn(move || relay(&Fake::on(), o, Box::new(i)));
                if round == 0 {
                    assert_eq!(next()["id"], 2);
                } else {
                    send(10, "tools/list", "");
                    assert_eq!(next()["id"], 10);
                }
                send(3, "tools/call", "list_pending");
                assert_eq!(next()["result"]["isError"], false);
                // 等待中的呼叫：core 結束時回錯誤，不一直等
                send(4, "tools/call", "wait_for_updates");
                std::thread::sleep(Duration::from_millis(200));
                drop(core);
                let r = next();
                assert_eq!((&r["id"], &r["error"]["code"]), (&json!(4), &json!(-32000)));
                done.join().unwrap();
            });
        }
    }
}

//! HTTPS 轉送：`https://<名稱>.localhost:<web.dev_port>` → Environment 容器內的 port。
//!
//! TLS 與 HTTP 的解析都在 umbriel (`moons/umbriel`，沒有網路的容器)，這裡只搬位元組：
//!
//! ```text
//! 瀏覽器 ─ 127.0.0.1:<dev_port> ─ daemon ─ exec umbriel pipe ──▶ umbriel (解 TLS、比對 Host)
//! dev server ◀─ exec node (同一般轉送) ─ daemon ─ exec umbriel attach <id> ◀─┘
//! ```
//!
//! umbriel 只能要求「到某個名稱的連線」：Environment 與 port 由這裡依自己的清單決定。
//! 有 HTTPS 轉送時才建置、啟動 umbriel 並監聽；沒有時停止監聽並移除容器。
//! 轉送的清單在 [`super::web_agents`] (`FORWARDS`)，與一般轉送相同；`uran forward --https` 由紀錄檔加入。

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::process::{Child, ChildStdin, Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Context, HTTPS_PROFILE, agent, build, clock, daemon, forward, web, web_agents};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::lock::{self, Lock};
use crate::{agents, assets, home, process, sanitize, time, tls};

const CONTAINER: &str = "uran-umbriel";
const PROGRAM: &str = "/umbriel";
const IMAGE: &str = "localhost/uran-umbriel:latest";
/// 上次建置 image 時的輸入 ([`assets::image_inputs_hash`])
const STAMP: &str = "state/umbriel.stamp";
/// 給 `uran forward --https` 看的狀態
const STATUS: &str = "state/https-forwards.json";
/// 名稱的上限：都寫在同一張憑證 (umbriel 的上限相同)
pub const MAX_NAMES: usize = 100;
/// 同時的瀏覽器連線、同時到 dev server 的連線
const MAX_CONNECTIONS: usize = 96;
/// umbriel 的一行 (只有編號與名稱)
const MAX_LINE: u64 = 4096;
const TICK: Duration = Duration::from_secs(1);
/// 憑證用這麼久就重新簽發 (有效 397 天)
const RENEW: Duration = Duration::from_secs(300 * 24 * 3600);
const POLL: Duration = Duration::from_millis(100);

static WAKE: daemon::Wake = daemon::Wake::new();

/// 轉送的清單改變：立即套用
pub(super) fn wake() {
    WAKE.wake();
}

/// 使用者開啟的位址
pub(super) fn address(cfg: &Config, port: u16, https: Option<&str>) -> String {
    match https {
        Some(name) => url(name, cfg.web.dev_port),
        None => format!("127.0.0.1:{port}"),
    }
}

fn url(name: &str, dev_port: u16) -> String {
    format!("https://{name}.localhost:{dev_port}")
}

/// 設定中使用這個名稱的永久轉送：(Environment, 容器 port)
pub(super) fn owner(cfg: &Config, name: &str) -> Option<(String, u16)> {
    cfg.environments.iter().find_map(|(env, e)| {
        e.https_forwards()
            .find(|(_, h)| *h == name)
            .map(|(p, _)| (env.clone(), p))
    })
}

pub(super) fn used(name: &str, port: u16, env: &str) -> String {
    format!("{name}.localhost is already used by port {port} of environment {env}; pick another name")
}

/// 一個名稱的目的地
#[derive(Clone)]
pub struct Route {
    pub environment: String,
    pub port: u16,
    pub until_ms: i64,
    pub stop: Arc<AtomicBool>,
}

impl Route {
    fn closed(&self) -> bool {
        self.stop.load(Ordering::SeqCst) || time::now_ms() >= self.until_ms
    }
}

pub type Routes = BTreeMap<String, Route>;

/// 現在的狀態：已可連線的 port 與名稱，或還不能連線的原因
#[derive(Default)]
struct State {
    port: Option<u16>,
    names: Vec<String>,
    error: Option<String>,
}

static STATE: Mutex<State> = Mutex::new(State {
    port: None,
    names: Vec::new(),
    error: None,
});

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// 正在監聽的 port；沒有 HTTPS 轉送或還沒準備好時為 `None`
pub(super) fn listening() -> Option<u16> {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).port
}

/// 這個名稱還不能連線的原因；可以連線時為 `None`
pub(super) fn pending(name: &str) -> Option<String> {
    let s = state();
    if s.port.is_some() && s.names.iter().any(|n| n == name) {
        return None;
    }
    Some(s.error.clone().unwrap_or_else(|| "starting".into()))
}

/// 記下還不能連線的原因；和上次不同時才寫 log
fn note(why: &str) {
    let why = sanitize::terminal_safe(why);
    let mut s = state();
    if s.error.as_deref() != Some(why.as_str()) {
        dlog!("https forward: {why}");
        s.error = Some(why);
    }
}

// ---------------------------------------------------------------- daemon

pub(super) fn serve(ctx: &Context) {
    let mut removed = false;
    let mut backoff = 1;
    let cli = Cli::new(ctx);
    loop {
        cli.sync();
        if web_agents::https_routes().is_empty() {
            if !removed {
                removed = remove(ctx);
            }
            *state() = State::default();
            cli.report();
            backoff = 1;
            WAKE.wait(TICK);
            continue;
        }
        removed = false;
        let started = Instant::now();
        let ended = start(ctx, &cli).and_then(|()| session(ctx, &cli));
        // 建置與等鎖的時間不算：一直失敗時要越等越久
        let served = state().port.take().is_some();
        match ended {
            Ok(()) => continue,
            Err(e) => note(&e.0),
        }
        cli.report();
        if served && started.elapsed() > Duration::from_secs(60) {
            backoff = 1;
        }
        // 等待期間仍處理清單 (例如唯一的轉送已停止)
        let until = Instant::now() + Duration::from_secs(backoff);
        while Instant::now() < until && !web_agents::https_routes().is_empty() {
            WAKE.wait(TICK);
            cli.sync();
        }
        backoff = (backoff * 2).min(60);
    }
}

/// 移除 umbriel (只動這個資料目錄的)。沒有容器也算完成；有人持有全域鎖時之後再試
fn remove(ctx: &Context) -> bool {
    if check_label(ctx).is_err() {
        return true;
    }
    let Ok(_lock) = Lock::acquire_at(&ctx.path(lock::START_FILE), "another uran is starting services") else {
        return false;
    };
    ctx.compose_all()
        .and_then(|mut cmd| {
            process::run_timeout(
                cmd.args(["rm", "-s", "-f", "umbriel"]).stderr(Stdio::null()),
                Duration::from_secs(60),
            )
        })
        .inspect_err(|e| dlog!("https forward: {}", sanitize::terminal_safe(&e.0)))
        .is_ok()
}

fn check_label(ctx: &Context) -> Result<()> {
    let id = process::output(
        ctx.engine()?
            .cli()
            .args([
                "inspect",
                "--type",
                "container",
                "-f",
                r#"{{index .Config.Labels "io.uran.home"}}"#,
                CONTAINER,
            ])
            .stderr(Stdio::null()),
    )?;
    if id.trim() == super::home_id(&ctx.home) {
        return Ok(());
    }
    Err(Error::new(format!(
        "{CONTAINER} does not belong to this data directory (label io.uran.home); not connecting"
    )))
}

/// 建置 (第一次、uran 更新後) 並啟動 umbriel
fn start(ctx: &Context, cli: &Cli) -> Result<()> {
    // exec 的內容含 TLS 私鑰與所有流量
    if let Some(why) = web::insecure_engine_host(&|v| std::env::var(v).ok()) {
        return Err(Error::new(why));
    }
    let _lock = Lock::wait_at(&ctx.path(lock::START_FILE), "another uran is starting services", 900)?;
    let engine = ctx.engine()?;
    let want = assets::image_inputs_hash();
    let stamp = ctx.path(STAMP);
    let current = std::fs::read_to_string(&stamp).is_ok_and(|s| s.trim() == want)
        && process::succeeds(engine.cli().args(["image", "inspect", IMAGE]));
    if !current {
        note("building the HTTPS proxy (first use or after an update; this can take a few minutes)");
        cli.report();
        let _ = std::fs::remove_file(&stamp);
        clock::checked(ctx, || build::run_satellite(ctx, "umbriel"))?;
        note("starting the HTTPS proxy");
    }
    let mut up = engine.compose();
    up.args(["--profile", HTTPS_PROFILE, "up", "-d", "--no-build"]);
    if !current {
        up.arg("--force-recreate");
    }
    process::run(up.arg("umbriel"))?;
    if !current {
        // 換上新的容器之後才寫：中途失敗時下次重來
        home::write_atomic(&stamp, want.as_bytes())?;
    }
    check_label(ctx)
}

fn session(ctx: &Context, cli: &Cli) -> Result<()> {
    let child = daemon::spawn_control(ctx, CONTAINER, PROGRAM)?;
    let real = Real {
        ctx,
        cli,
        engine: ctx.engine()?,
        port: AtomicU16::new(Config::load_readonly(&ctx.home)?.web.dev_port),
    };
    channel(child, &real)
}

// ---------------------------------------------------------------- 連到這台的電腦簽的憑證

/// 沒有再收到多久後，改回這台自己的 CA
const LENT_FOR: Duration = Duration::from_secs(5 * 60);
/// 連到這台的電腦多久送一次
pub const LEND_EVERY: Duration = Duration::from_secs(60);

/// 連到這台的電腦以它自己的 CA 簽的憑證 (`docs/hosts.md`)：它的瀏覽器只要信任它自己的 CA。只在記憶體
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lent {
    pub names: Vec<String>,
    pub cert_pem: String,
    pub key_pem: String,
}

struct Kept {
    from: String,
    lent: Lent,
    until: Instant,
}

/// 目前收到的；過期的不算
#[derive(Default)]
struct Loan(Option<Kept>);

impl Loan {
    /// 同時只用一台的：先來的優先，直到它斷線
    fn take(&mut self, from: &str, lent: Lent, now: Instant) -> std::result::Result<(), String> {
        for n in &lent.names {
            uran_web_proto::agents::HttpsName::parse(n).map_err(|e| e.to_string())?;
        }
        tls::check_custom_pem(lent.cert_pem.as_bytes(), lent.key_pem.as_bytes()).map_err(|e| e.0)?;
        if self.0.as_ref().is_some_and(|k| k.from != from && k.until > now) {
            return Err("another computer already signs the certificate here".into());
        }
        self.0 = Some(Kept {
            from: from.into(),
            lent,
            until: now + LENT_FOR,
        });
        Ok(())
    }

    /// 涵蓋這些名稱的 (憑證, 私鑰)
    fn covering(&self, names: &[String], now: Instant) -> Option<(String, String)> {
        let k = self.0.as_ref().filter(|k| k.until > now)?;
        names
            .iter()
            .all(|n| k.lent.names.contains(n))
            .then(|| (k.lent.cert_pem.clone(), k.lent.key_pem.clone()))
    }
}

static LOAN: Mutex<Loan> = Mutex::new(Loan(None));

fn loan() -> MutexGuard<'static, Loan> {
    LOAN.lock().unwrap_or_else(|e| e.into_inner())
}

/// 收下連到這台的電腦簽的憑證。`from`：它的 key
pub fn borrow(from: &str, lent: Lent) -> std::result::Result<(), String> {
    loan().take(from, lent, Instant::now())?;
    wake();
    Ok(())
}

/// 一條控制通道需要的外部動作 (測試以本機程序代替容器)
pub trait Host: Sync {
    /// 要監聽的主機 port；約每秒一次
    fn port(&self) -> u16;
    /// 現在的名稱；空的就結束
    fn routes(&self) -> Routes;
    /// 涵蓋這些名稱的憑證與私鑰 (PEM)
    fn certificate(&self, names: &[String]) -> Result<(String, String)>;
    /// 簽發者目前的憑證：改變時重新簽發 (例如 `uran web trust` 重建了 CA)
    fn ca(&self) -> Vec<u8>;
    /// 已可連線
    fn ready(&self, port: u16, names: Vec<String>);
    /// 每條瀏覽器連線執行的指令
    fn pipe(&self) -> Command;
    /// 把 `id` 那條連線接進 umbriel 的指令
    fn attach(&self, id: u64) -> Command;
    /// 接到 Environment 容器內 port 的指令
    fn dial(&self, environment: &str, port: u16) -> Command;
    /// Environment 的容器是否執行中
    fn running(&self, environment: &str) -> bool;
}

struct Real<'a> {
    ctx: &'a Context,
    cli: &'a Cli<'a>,
    engine: &'a crate::engine::Engine,
    port: AtomicU16,
}

impl Real<'_> {
    fn umbriel(&self, args: &[&str]) -> Command {
        let mut cmd = self.engine.cli();
        cmd.args(["exec", "-i", CONTAINER, PROGRAM]).args(args);
        cmd
    }
}

impl Host for Real<'_> {
    fn port(&self) -> u16 {
        self.cli.sync();
        // 設定讀不到 (內容有誤) 時沿用
        if let Ok(cfg) = Config::load_readonly(&self.ctx.home) {
            self.port.store(cfg.web.dev_port, Ordering::SeqCst);
        }
        self.port.load(Ordering::SeqCst)
    }

    fn routes(&self) -> Routes {
        web_agents::https_routes()
    }

    fn certificate(&self, names: &[String]) -> Result<(String, String)> {
        let lent = loan().covering(names, Instant::now());
        lent.map_or_else(|| tls::issue_dev(&self.ctx.home, names), Ok)
    }

    fn ca(&self) -> Vec<u8> {
        let names: Vec<String> = self.routes().keys().cloned().collect();
        let lent = loan().covering(&names, Instant::now());
        // 借來的以憑證本身辨認：換了、過期時都會重新送給 umbriel
        lent.map_or_else(
            || std::fs::read(self.ctx.path("tls/web-ca.crt")).unwrap_or_default(),
            |(cert, _)| cert.into_bytes(),
        )
    }

    fn ready(&self, port: u16, names: Vec<String>) {
        *state() = State {
            port: Some(port),
            names,
            error: None,
        };
        self.cli.report();
    }

    fn pipe(&self) -> Command {
        self.umbriel(&["pipe"])
    }

    fn attach(&self, id: u64) -> Command {
        self.umbriel(&["attach", &id.to_string()])
    }

    fn dial(&self, environment: &str, port: u16) -> Command {
        let mut cmd = self.engine.cli();
        cmd.args(forward::exec_args_in(&agents::container(environment), port));
        cmd
    }

    fn running(&self, environment: &str) -> bool {
        let args = ["inspect", "-f", "{{.State.Running}}", &agents::container(environment)];
        process::output_within(self.engine.cli().args(args), Duration::from_secs(5)).is_some_and(|s| s.trim() == "true")
    }
}

/// umbriel → core：只有這一種訊息
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FromUmbriel {
    open: Open,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    id: u64,
    name: String,
}

/// 一條 umbriel 控制通道，執行到沒有 HTTPS 轉送 (`Ok`) 或通道中斷 (`Err`)。`child` 是已啟動的 `umbriel control`。
/// 結束時停止監聽並關閉所有連線
pub fn channel(mut child: Child, host: &dyn Host) -> Result<()> {
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Error::new("umbriel control: no stdio"));
    };
    let control = Mutex::new(stdin);
    let over = AtomicBool::new(false);
    let res = std::thread::scope(|s| {
        s.spawn(|| {
            opens(stdout, host, &control, &over);
            wake();
        });
        let res = steer(s, host, &control, &over);
        over.store(true, Ordering::SeqCst);
        let _ = child.kill();
        res
    });
    let _ = child.wait();
    res
}

/// 目前的憑證
struct Issued {
    names: Vec<String>,
    /// 簽發者
    ca: Vec<u8>,
    cert_pem: String,
    key_pem: String,
    at: Instant,
}

/// 讓 umbriel 的設定與監聽的 port 跟著清單
fn steer<'s, 'e>(
    s: &'s std::thread::Scope<'s, 'e>,
    host: &'e dyn Host,
    control: &Mutex<ChildStdin>,
    over: &'e AtomicBool,
) -> Result<()> {
    let mut sent = None;
    let mut cert: Option<Issued> = None;
    let mut listening: Option<Listening> = None;
    loop {
        if over.load(Ordering::SeqCst) {
            return Err(Error::new("the HTTPS proxy closed its control channel"));
        }
        let port = host.port();
        let routes = host.routes();
        if routes.is_empty() {
            return Ok(());
        }
        let names: Vec<String> = routes.keys().cloned().collect();
        let fresh = cert
            .as_ref()
            .is_some_and(|c| c.names == names && c.ca == host.ca() && c.at.elapsed() < RENEW);
        let targets: BTreeMap<_, _> = routes
            .iter()
            .map(|(n, r)| (n.clone(), json!({"environment": r.environment, "port": r.port})))
            .collect();
        let want = (port, targets);
        if !fresh || sent.as_ref() != Some(&want) {
            if !fresh {
                let (crt, key) = host.certificate(&names)?;
                cert = Some(Issued {
                    names: names.clone(),
                    // 簽發時可能才建立 CA：之後再讀
                    ca: host.ca(),
                    cert_pem: crt,
                    key_pem: key,
                    at: Instant::now(),
                });
            }
            let c = cert.as_ref().ok_or_else(|| Error::new("no certificate"))?;
            let init = json!({"init": {"cert_pem": c.cert_pem, "key_pem": c.key_pem, "port": port, "routes": want.1}});
            send(control, &init).map_err(|e| Error::io("umbriel control", e))?;
            if listening.as_ref().is_none_or(|l| l.port != port) {
                drop(listening.take());
                listening = Some(listen(s, port, host, over)?);
            }
            sent = Some(want);
        }
        host.ready(port, names);
        WAKE.wait(TICK);
    }
}

fn send(control: &Mutex<ChildStdin>, v: &serde_json::Value) -> std::io::Result<()> {
    let mut w = control.lock().unwrap_or_else(|e| e.into_inner());
    w.write_all(format!("{v}\n").as_bytes())?;
    w.flush()
}

/// 監聽中的 port；drop 時停止 (`accept` 會一直等，連一次讓它醒來)
struct Listening {
    port: u16,
    at: Vec<SocketAddr>,
    stop: Arc<AtomicBool>,
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        for a in &self.at {
            let _ = TcpStream::connect_timeout(a, Duration::from_secs(1));
        }
    }
}

/// 在 `127.0.0.1` 與 `[::1]` 監聽 (兩個都要成功，主機沒有 IPv6 時只有前者)；每條連線交給一個 `umbriel pipe`
fn listen<'s, 'e>(
    s: &'s std::thread::Scope<'s, 'e>,
    port: u16,
    host: &'e dyn Host,
    over: &'e AtomicBool,
) -> Result<Listening> {
    let fail = |e| {
        Error::new(format!(
            "cannot listen on 127.0.0.1 and [::1] port {port} ({e}); free the port or change web.dev_port"
        ))
    };
    let mut listeners = vec![TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(fail)?];
    match TcpListener::bind((Ipv6Addr::LOCALHOST, port)) {
        Ok(l) => listeners.push(l),
        Err(e) if no_ipv6(&e) => {}
        Err(e) => return Err(fail(e)),
    }
    let out = Listening {
        port,
        at: listeners
            .iter()
            .map(TcpListener::local_addr)
            .collect::<std::io::Result<_>>()
            .map_err(fail)?,
        stop: Arc::default(),
    };
    let active = Arc::new(AtomicUsize::new(0));
    for l in listeners {
        let (stop, active) = (out.stop.clone(), active.clone());
        s.spawn(move || accept(s, &l, host, over, &stop, &active));
    }
    Ok(out)
}

/// 主機沒有 IPv6 (核心不支援，或 loopback 沒有 `::1`)
fn no_ipv6(e: &std::io::Error) -> bool {
    // EAFNOSUPPORT：Linux 97、macOS 47
    e.kind() == std::io::ErrorKind::AddrNotAvailable || matches!(e.raw_os_error(), Some(97 | 47))
}

fn accept<'s, 'e>(
    s: &'s std::thread::Scope<'s, 'e>,
    listener: &TcpListener,
    host: &'e dyn Host,
    over: &'e AtomicBool,
    stop: &Arc<AtomicBool>,
    active: &Arc<AtomicUsize>,
) {
    for stream in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let Ok(stream) = stream else {
            std::thread::sleep(POLL);
            continue;
        };
        let Some(slot) = Slot::take(active) else {
            let _ = stream.shutdown(Shutdown::Both);
            continue;
        };
        let stop = stop.clone();
        s.spawn(move || {
            let closed = || over.load(Ordering::SeqCst) || stop.load(Ordering::SeqCst);
            let _ = forward::relay_stream(stream, host.pipe(), closed);
            drop(slot);
        });
    }
}

/// 連線數上限 [`MAX_CONNECTIONS`] 的一個位子
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(active: &Arc<AtomicUsize>) -> Option<Self> {
        let slot = Slot(active.clone());
        (active.fetch_add(1, Ordering::SeqCst) < MAX_CONNECTIONS).then_some(slot)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 處理 umbriel 的要求，直到通道結束或內容格式不符；結束時設定 `over`
fn opens<'e>(stdout: impl Read, host: &'e dyn Host, control: &'e Mutex<ChildStdin>, over: &'e AtomicBool) {
    let active = Arc::new(AtomicUsize::new(0));
    let mut reader = BufReader::new(stdout);
    std::thread::scope(|s| {
        loop {
            let mut line = Vec::new();
            let ended = match (&mut reader).take(MAX_LINE).read_until(b'\n', &mut line) {
                Ok(0) => Err("closed".to_string()),
                Err(e) => Err(e.to_string()),
                Ok(_) => serde_json::from_slice(&line).map_err(|_| "unexpected message".to_string()),
            };
            let open = match ended {
                Ok(FromUmbriel { open }) => open,
                Err(why) => {
                    // 其他連線也要結束，否則這裡會一直等它們
                    if !over.swap(true, Ordering::SeqCst) {
                        dlog!("https forward: control channel: {why}");
                    }
                    return;
                }
            };
            let slot = Slot::take(&active);
            s.spawn(move || {
                let failed = match (slot, host.routes().remove(&open.name)) {
                    (Some(_slot), Some(route)) => {
                        let closed = || over.load(Ordering::SeqCst) || route.closed();
                        let failed = |r: &str| fail(control, open.id, r);
                        bridge(host, open.id, &route, &closed, &failed)
                    }
                    _ => Some("other"),
                };
                if let Some(reason) = failed {
                    fail(control, open.id, reason);
                }
            });
        }
    })
}

fn fail(control: &Mutex<ChildStdin>, id: u64, reason: &str) {
    let _ = send(control, &json!({"failed": {"id": id, "reason": reason}}));
}

/// 把 `umbriel attach <id>` 與容器內的 port 直接接在一起 (兩個 pipe，資料不經 daemon)，直到一端結束或 `closed()`。
/// 回傳接不上的原因；容器內沒有程式在聽時立即以 `failed` 通知
fn bridge(
    host: &dyn Host,
    id: u64,
    route: &Route,
    closed: &dyn Fn() -> bool,
    failed: &(dyn Fn(&str) + Sync),
) -> Option<&'static str> {
    let spawned = || -> std::io::Result<(Child, Child)> {
        let (from_umbriel, to_agent) = std::io::pipe()?;
        let (from_agent, to_umbriel) = std::io::pipe()?;
        // `Command` 握有 pipe 的一端：spawn 後立即 drop，對方結束時才讀得到 EOF
        let mut agent = {
            let mut cmd = host.dial(&route.environment, route.port);
            cmd.stdin(from_umbriel)
                .stdout(to_umbriel)
                .stderr(Stdio::piped())
                .spawn()?
        };
        let mut cmd = host.attach(id);
        cmd.stdin(from_agent).stdout(to_agent).stderr(Stdio::null());
        match cmd.spawn() {
            Ok(umbriel) => Ok((umbriel, agent)),
            Err(e) => {
                end(&mut agent);
                Err(e)
            }
        }
    };
    let Ok((mut umbriel, mut agent)) = spawned() else {
        return Some("other");
    };
    let stderr = agent.stderr.take();
    std::thread::scope(|s| {
        let refused = s.spawn(move || {
            let mut refused = false;
            let Some(stderr) = stderr else { return refused };
            forward::for_lines(stderr, |line| {
                if line == forward::REFUSED && !refused {
                    refused = true;
                    failed("refused");
                }
            });
            refused
        });
        let mut reason = None;
        // agent 端結束後，umbriel 把剩下的送完 (瀏覽器可能讀得慢) 就會結束
        let mut agent_done = false;
        loop {
            // umbriel 先看：agent 失敗時兩邊幾乎同時結束，這樣才不會漏掉失敗
            let ended = closed() || !matches!(umbriel.try_wait(), Ok(None));
            if !agent_done && let Ok(Some(status)) = agent.try_wait() {
                agent_done = true;
                if !status.success() {
                    reason = Some(());
                }
            }
            if ended {
                break;
            }
            std::thread::sleep(POLL);
        }
        end(&mut umbriel);
        end(&mut agent);
        let refused = refused.join().unwrap_or(false);
        reason.filter(|()| !refused).map(|()| {
            if host.running(&route.environment) {
                "other"
            } else {
                "stopped"
            }
        })
    })
}

fn end(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

// ---------------------------------------------------------------- `uran forward <port> --https <名稱>`

/// daemon 寫、`uran forward --https` 讀的狀態 ([`STATUS`])
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct Status {
    /// 寫的 daemon：不同時是之前留下的
    pid: u32,
    port: Option<u16>,
    names: Vec<String>,
    error: Option<String>,
    /// 接受與拒絕的 `uran forward` (程序的 pid)
    accepted: Vec<u32>,
    refused: BTreeMap<u32, String>,
}

/// 執行中的 `uran forward --https` (紀錄檔) 與轉送清單的對齊
struct Cli<'a> {
    ctx: &'a Context,
    refused: Mutex<BTreeMap<u32, String>>,
    /// 上次檢查程序是否還在 (每個紀錄要執行一次 `kill -0`)
    checked: Mutex<Option<Instant>>,
    reported: Mutex<Option<Status>>,
}

impl<'a> Cli<'a> {
    fn new(ctx: &'a Context) -> Self {
        Self {
            ctx,
            refused: Mutex::default(),
            checked: Mutex::default(),
            reported: Mutex::default(),
        }
    }

    fn sync(&self) {
        let state = self.ctx.path(home::STATE);
        let records = forward::https_records(&state);
        let held = web_agents::cli_https();
        if records.is_empty() && held.is_empty() {
            return;
        }
        let records = {
            let mut checked = self.checked.lock().unwrap_or_else(|e| e.into_inner());
            if checked.is_some_and(|t| t.elapsed() < 2 * TICK) && records.len() == held.len() {
                return;
            }
            *checked = Some(Instant::now());
            // 清除程序已不在的
            agent::live_records(&forward::records_dir(&state));
            forward::https_records(&state)
        };
        for pid in held.iter().filter(|p| !records.iter().any(|r| r.pid == **p)) {
            web_agents::stop_cli(*pid);
        }
        let mut refused = self.refused.lock().unwrap_or_else(|e| e.into_inner());
        refused.retain(|pid, _| records.iter().any(|r| r.pid == *pid));
        let cfg = match Config::load_readonly(&self.ctx.home) {
            Ok(c) => c,
            Err(e) => {
                note(&e.0);
                drop(refused);
                return self.report();
            }
        };
        for r in records.iter().filter(|r| !held.contains(&r.pid)) {
            match add(&cfg, r) {
                Ok(()) => {
                    refused.remove(&r.pid);
                }
                Err(e) => {
                    refused.insert(r.pid, sanitize::terminal_safe(&e.0));
                }
            }
        }
        drop(refused);
        self.report();
    }

    /// 改變時才寫
    fn report(&self) {
        let status = {
            let s = state();
            Status {
                pid: std::process::id(),
                port: s.port,
                names: s.names.clone(),
                error: s.error.clone(),
                accepted: web_agents::cli_https(),
                refused: self.refused.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            }
        };
        let mut last = self.reported.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_ref() == Some(&status) {
            return;
        }
        let text = serde_json::to_vec(&status).unwrap_or_default();
        match home::write_atomic(&self.ctx.path(STATUS), &text) {
            Ok(()) => *last = Some(status),
            Err(e) => dlog!("https forward: {}", sanitize::terminal_safe(&e.0)),
        }
    }
}

/// 接受一個 `uran forward --https`：檢查與 WebUI 的暫時轉送相同
fn add(cfg: &Config, r: &forward::HttpsRecord) -> Result<()> {
    check(cfg, &r.environment, &r.name)?;
    web_agents::start_https(&r.environment, r.port, &r.name, i64::MAX, false, Some(r.pid)).map_err(Error::new)
}

fn check(cfg: &Config, env: &str, name: &str) -> Result<()> {
    if agents::environment(&cfg.environments, env).is_none() {
        return Err(Error::new(format!("no environment {}", sanitize::terminal_safe(env))));
    }
    cfg.check_https_name(name)?;
    cfg.check_dev_port()?;
    match owner(cfg, name) {
        Some((env, port)) => Err(Error::new(used(name, port, &env))),
        None => Ok(()),
    }
}

fn status(ctx: &Context, daemon: u32) -> Option<Status> {
    let text = std::fs::read(ctx.path(STATUS)).ok()?;
    serde_json::from_slice(&text).ok().filter(|s: &Status| s.pid == daemon)
}

pub fn run(ctx: &Context, env: &str, port: u16, name: &str) -> Result<ExitCode> {
    check(&ctx.cfg, env, name)?;
    forward::require_running(ctx, env)?;
    let stopped = || Error::new("the core daemon is not running; run `uran start` first");
    daemon::running(ctx)?.ok_or_else(stopped)?;
    forward::record(&ctx.path(home::STATE), env, Some((port, name)))?;
    let me = std::process::id();
    let mut shown = None;
    let mut down: Option<Instant> = None;
    // daemon 還沒回答時說明一次在等什麼
    let started = Instant::now();
    let mut hinted = false;
    loop {
        // 重啟中的 daemon 會依紀錄檔恢復
        let Some(daemon) = daemon::running(ctx)? else {
            if down.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(30) {
                return Err(stopped());
            }
            std::thread::sleep(TICK);
            continue;
        };
        down = None;
        let answer = status(ctx, daemon);
        if shown.is_none() && !hinted && started.elapsed() > Duration::from_secs(5) {
            hinted = true;
            let why = answer.as_ref().and_then(|s| s.error.as_deref());
            eprintln!(
                "[uran] waiting for the core daemon: {}",
                why.unwrap_or("no answer yet; if uran was just updated, run `uran start`")
            );
        }
        if let Some(s) = answer {
            if let Some(why) = s.refused.get(&me) {
                return Err(Error::new(why.clone()));
            }
            if s.accepted.contains(&me) {
                let now = match s.port {
                    Some(p) if s.names.iter().any(|n| n == name) => Ok(p),
                    _ => Err(s.error.unwrap_or_else(|| "starting".into())),
                };
                if shown.as_ref() != Some(&now) {
                    match &now {
                        Ok(p) => println!(
                            "{} → {}:{port} (Ctrl-C to stop)\n{}",
                            url(name, *p),
                            agents::container(env),
                            forward::WARNING
                        ),
                        Err(why) => eprintln!("[uran] {why}"),
                    }
                    shown = Some(now);
                }
            }
        }
        std::thread::sleep(if shown.as_ref().is_some_and(|s| s.is_ok()) {
            TICK
        } else {
            2 * POLL
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 以 shell 代替容器：`dial` 是容器內的程式，`attach` 是 umbriel 的那一端
    struct Fake {
        dial: &'static str,
        attach: &'static str,
        running: bool,
    }

    fn sh(script: &str) -> Command {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        c
    }

    impl Host for Fake {
        fn port(&self) -> u16 {
            0
        }
        fn routes(&self) -> Routes {
            [("app".to_string(), route())].into()
        }
        fn certificate(&self, _: &[String]) -> Result<(String, String)> {
            Err(Error::new("unused"))
        }
        fn ca(&self) -> Vec<u8> {
            Vec::new()
        }
        fn ready(&self, _: u16, _: Vec<String>) {}
        fn pipe(&self) -> Command {
            sh("false")
        }
        fn attach(&self, _: u64) -> Command {
            sh(self.attach)
        }
        fn dial(&self, _: &str, _: u16) -> Command {
            sh(self.dial)
        }
        fn running(&self, _: &str) -> bool {
            self.running
        }
    }

    fn route() -> Route {
        Route {
            environment: "web".into(),
            port: 5173,
            until_ms: i64::MAX,
            stop: Arc::default(),
        }
    }

    fn joined(fake: &Fake, closed: &dyn Fn() -> bool) -> (Option<&'static str>, Vec<String>) {
        let route = route();
        let told = Mutex::new(Vec::new());
        let r = bridge(fake, 1, &route, closed, &|r: &str| {
            told.lock().unwrap().push(r.to_string())
        });
        (r, told.into_inner().unwrap())
    }

    /// 兩個程序直接相接；接不上時分辨沒有程式在聽、容器沒在執行與其他原因，每種只回報一次
    /// 借來的憑證：同時只用一台的，涵蓋全部名稱才用，過期就不用；不成對的不收
    #[test]
    fn a_borrowed_certificate_covers_every_name_until_it_expires() {
        let tmp = tempfile::tempdir().unwrap();
        let h = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let names = |l: &[&str]| l.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let lend = |l: &[&str]| {
            let (cert_pem, key_pem) = tls::issue_for_host(&h, &names(l), "uran.localhost").unwrap();
            Lent {
                names: names(l),
                cert_pem,
                key_pem,
            }
        };
        assert!(tls::issue_for_host(&h, &names(&["app", "uran"]), "uran.localhost").is_err());
        assert!(tls::issue_for_host(&h, &names(&["app.evil"]), "uran.localhost").is_err());
        let (now, mut l) = (Instant::now(), Loan::default());
        let a = lend(&["app", "api"]);
        l.take("mac", a.clone(), now).unwrap();
        assert_eq!(l.covering(&names(&["api"]), now).unwrap().0, a.cert_pem);
        assert!(l.covering(&names(&["api", "new"]), now).is_none());
        assert!(l.take("other", lend(&["api"]), now).is_err());
        assert!(l.covering(&names(&["api"]), now + LENT_FOR).is_none());
        l.take("other", lend(&["api"]), now + LENT_FOR).unwrap();
        let mut bad = lend(&["api"]);
        bad.names = names(&["../x"]);
        assert!(l.take("other", bad.clone(), now).is_err());
        bad.names = names(&["api"]);
        bad.key_pem = "x".into();
        assert!(l.take("other", bad, now).is_err());
    }

    #[test]
    fn both_ends_are_joined_and_failures_are_told_apart() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("out");
        let attach = format!("echo hello; cat > {}", out.display());
        let ok = Fake {
            dial: "read x; echo \"got $x\"",
            attach: Box::leak(attach.into_boxed_str()),
            running: true,
        };
        assert_eq!(joined(&ok, &|| false), (None, vec![]));
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "got hello\n");
        let failing = |dial, running| Fake {
            dial,
            attach: "cat >/dev/null",
            running,
        };
        let refused = failing("echo ECONNREFUSED >&2; echo ECONNREFUSED >&2; exit 1", true);
        assert_eq!(joined(&refused, &|| false), (None, vec!["refused".to_string()]));
        assert_eq!(joined(&failing("exit 1", false), &|| false), (Some("stopped"), vec![]));
        assert_eq!(joined(&failing("exit 1", true), &|| false), (Some("other"), vec![]));
    }

    /// 轉送停止時，還開著的連線 (WebSocket) 兩端都結束
    #[test]
    fn stopping_ends_open_connections() {
        let long = Fake {
            dial: "exec sleep 60",
            attach: "exec sleep 60",
            running: true,
        };
        let start = Instant::now();
        joined(&long, &|| start.elapsed() > Duration::from_millis(300));
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    /// 控制通道中斷或內容不符時，開著的連線 (WebSocket) 也結束，才能重新連線
    #[test]
    fn a_lost_control_channel_ends_open_connections() {
        let long = Fake {
            dial: "exec sleep 60",
            attach: "exec sleep 60",
            running: true,
        };
        for lines in [
            "{\"open\":{\"id\":1,\"name\":\"app\"}}\n",
            "{\"open\":{\"id\":1,\"name\":\"app\"}}\n{\"open\":{\"id\":2,\"name\":\"app\",\"port\":22}}\n",
        ] {
            let mut child = Command::new("cat")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            let control = Mutex::new(child.stdin.take().unwrap());
            let over = AtomicBool::new(false);
            let start = Instant::now();
            opens(lines.as_bytes(), &long, &control, &over);
            assert!(over.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(10));
            drop(control);
            child.wait().unwrap();
        }
    }

    /// `uran forward --https` 的檢查與 WebUI 相同
    #[test]
    fn terminal_forwards_are_checked() {
        let mut cfg = Config::default();
        cfg.environments.entry("default".into()).or_default().forwards =
            vec![agents::PermanentForward::new(3000, Some("api"))];
        check(&cfg, "default", "app").unwrap();
        for (env, name) in [("nope", "app"), ("default", "a.b"), ("default", "api"), ("--x", "app")] {
            assert!(check(&cfg, env, name).is_err(), "{env} {name}");
        }
        assert_eq!(address(&cfg, 3000, Some("api")), "https://api.localhost:1782");
        assert_eq!(address(&cfg, 3000, None), "127.0.0.1:3000");
    }
}

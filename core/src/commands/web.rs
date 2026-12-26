//! `uran web passwd|trust|open`，以及 core daemon 的 WebUI 部分 (docs/web/README.md)：
//! - 轉送：daemon 監聽 `127.0.0.1` 與 `[::1]` 的 `web.port`，每條連線執行 `exec -i uran-titania /titania pipe`，只搬位元組。
//! - 控制通道：`exec -i uran-titania /titania control`；第一行送 `init` (帳號、密碼雜湊、TLS)，之後回覆 titania 的 op。
//!
//! titania 被攻破時的最後一道防線在這裡：只接受 op 白名單 ([`Op`])、每個參數以 `uran-web-proto` 再驗證一次、
//! 寫入類 op 先寫稽核 (寫不進去就拒絕)，且回給 titania 的文字一律遮蔽秘密。

use std::collections::HashMap;
use std::io::{BufRead, BufReader, IsTerminal, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener, TcpStream};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};
use uran_web_proto::settings::{
    ConfigCancel, ConfigCheck, ConfigEntry, ConfigSaved, ConfigSet, ConfigView, SETTINGS as WEB_SETTINGS, SecretCopy,
    SecretSet, SettingValue,
};
use uran_web_proto::text::visible;

/// 遮蔽後的秘密
const MASKED_SECRET: &str = "[secret]";
use uran_web_proto::wire::{
    self, ApprovalView, AuditEntry, AuditPage, AuditQuery, AuditSource, Created, Init, InitLine, NetworkEntry, Op,
    PackageEntry, QuestionView, Reply, Request, SecretView, ServiceView, StatusView, TaskCounts, TaskView, VersionView,
};
use uran_web_proto::{Password, Username, WebHost};

use super::settings::{self, Level};
use super::{Context, agent, daemon, forward, services, with_parent};
use crate::audit::Audit;
use crate::cli::{Ecosystem, Service, WebCmd};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::lock::{self, Lock};
use crate::mask::{self, Finder};
use crate::tasks::{Approval, Store, Task};
use crate::{assets, home, process, proposals, secrets, time, tls};

pub const CONTAINER: &str = "uran-titania";
/// image 內的程式 (絕對路徑)
const PROGRAM: &str = "/titania";
/// 密碼雜湊 (argon2id，PHC 格式) 的秘密名稱
pub const PASSWORD_SECRET: &str = "web-password";
/// argon2id 參數 (OWASP 建議的最低值：19 MiB、2 次、1 條)
const ARGON2_M_KIB: u32 = 19_456;
const ARGON2_T: u32 = 2;
const ARGON2_P: u32 = 1;
/// 同時處理中的 op 上限；超過時回錯誤 (titania 被攻破時也無法讓 core 開無限多條 thread)。titania 依同一個值排隊
const MAX_INFLIGHT: usize = wire::MAX_INFLIGHT;
/// 清單類 op 最多回傳的筆數 (新到舊)
pub(super) const LIST_MAX: usize = 200;
/// 清單回覆的累計大小上限 (序列化後)：整行須在 [`wire::MAX_LINE`] 以內 (agent 寫的長摘要不能讓整個清單失敗)
pub(super) const LIST_BYTES: usize = 768 * 1024;
/// 檔案內容最多讀這麼多來遮蔽與顯示：比 [`LIST_BYTES`] 多，截斷處的秘密不會只遮一半
pub(super) const MAX_FILE_TEXT: usize = 1024 * 1024;
/// 回給 titania 的單一文字欄位上限 (字元)
const MAX_FIELD_CHARS: usize = 2000;
/// 清單中任務內文的上限 (字元)：整個回覆須在一行 1 MiB 以內
const MAX_LIST_BODY_CHARS: usize = 1000;
/// 稽核檔每個最多讀的位元組數 (取最後的部分：最新的紀錄)
const MAX_AUDIT_FILE: u64 = 16 * 1024 * 1024;
/// 一次查詢最多讀的位元組數 (所有日檔合計)
const MAX_AUDIT_QUERY: u64 = 64 * 1024 * 1024;
/// 任務事件最多掃描的筆數
const MAX_TASK_EVENTS: usize = 100_000;
/// 秘密遮蔽：短於此長度的值不比對 (避免把一般文字當成秘密)
const MIN_SECRET_LEN: usize = secrets::MIN_SECRET_LEN;
/// 容器標籤的確認結果沿用的秒數 (轉送時每條連線都要確認，避免每次多一次 exec)
const LABEL_TTL: Duration = Duration::from_secs(10);
/// 回覆給 titania 的內部錯誤 (細節只寫 daemon.log)
const INTERNAL: &str = "internal error in the core daemon; see `uran logs daemon`";

pub fn run(ctx: &Context, cmd: WebCmd) -> Result<ExitCode> {
    match cmd {
        WebCmd::Passwd => passwd(ctx).map(|()| ExitCode::SUCCESS),
        WebCmd::Trust => trust(ctx).map(|()| ExitCode::SUCCESS),
        WebCmd::Open => open(ctx),
        WebCmd::Cert { cert, key, remove } => cert_cmd(ctx, cert, key, remove).map(|()| ExitCode::SUCCESS),
    }
}

// ---------------------------------------------------------------- CLI

/// 終端機不回顯的期間 (結束時恢復)。Ctrl-C (SIGINT) 不會執行 drop：提示裡說明用 `stty sane` 恢復。
struct NoEcho;

impl NoEcho {
    fn on() -> Result<Self> {
        let ok = Command::new("stty")
            .arg("-echo")
            .stdin(Stdio::inherit())
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            Ok(Self)
        } else {
            Err(Error::new("cannot turn off terminal echo (stty -echo)"))
        }
    }
}

impl Drop for NoEcho {
    fn drop(&mut self) {
        let _ = Command::new("stty").arg("echo").stdin(Stdio::inherit()).status();
    }
}

/// 讀一行密碼 (不回顯)；只去掉行尾的換行，其他字元原樣保留。
fn read_password(prompt: &str) -> Result<Password> {
    eprint!("{prompt}");
    let _ = std::io::stderr().flush();
    let mut buf = Vec::new();
    {
        let _quiet = NoEcho::on()?;
        std::io::stdin()
            .lock()
            .take(4096)
            .read_until(b'\n', &mut buf)
            .map_err(|e| Error::io("stdin", e))?;
    }
    eprintln!();
    parse_password_line(&buf)
}

fn parse_password_line(line: &[u8]) -> Result<Password> {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let s = std::str::from_utf8(line).map_err(|_| Error::new("password must be UTF-8"))?;
    Password::parse(s).map_err(|e| Error::new(e.to_string()))
}

/// argon2id 的 PHC 字串 (隨機 salt)。
pub fn hash_password(pw: &Password) -> Result<String> {
    use argon2::password_hash::PasswordHasher;
    let params = argon2::Params::new(ARGON2_M_KIB, ARGON2_T, ARGON2_P, None)
        .map_err(|e| Error::new(format!("argon2 parameters: {e}")))?;
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
        .hash_password(pw.expose().as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| Error::new(format!("argon2: {e}")))
}

/// 雜湊必須是 argon2id 且參數不低於 [`ARGON2_M_KIB`] 等 (被換成弱參數的檔案不採用)。
pub fn check_hash(phc: &str) -> std::result::Result<(), &'static str> {
    let rest = phc
        .strip_prefix("$argon2id$v=19$")
        .ok_or("not an argon2id (v=19) hash")?;
    let params = rest.split('$').next().unwrap_or_default();
    let mut m = 0u32;
    let mut t = 0u32;
    let mut p = 0u32;
    for kv in params.split(',') {
        let (k, v) = kv.split_once('=').ok_or("malformed parameters")?;
        let v: u32 = v.parse().map_err(|_| "malformed parameters")?;
        match k {
            "m" => m = v,
            "t" => t = v,
            "p" => p = v,
            _ => return Err("unknown parameter"),
        }
    }
    if m < ARGON2_M_KIB || t < ARGON2_T || p < ARGON2_P {
        return Err("parameters are weaker than uran's minimum");
    }
    if rest.split('$').count() != 3 {
        return Err("salt or hash is missing");
    }
    Ok(())
}

fn passwd(ctx: &Context) -> Result<()> {
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        return Err(Error::new(
            "uran web passwd reads the password from a terminal (not from a pipe or file)",
        ));
    }
    let user = &ctx.cfg.web.user;
    eprintln!("(typing is not shown; if you press Ctrl-C, run `stty sane` to show typing again)");
    let first = read_password(&format!("new WebUI password for {user} (12-128 characters): "))?;
    let second = read_password("again: ")?;
    if first != second {
        return Err(Error::new("the passwords do not match; nothing was changed"));
    }
    let hash = hash_password(&first)?;
    secrets::set(&ctx.home, PASSWORD_SECRET, &hash)?;
    if let Ok(a) = Audit::open_host(&ctx.home.root) {
        a.record(
            "settings_changed",
            json!({"key": "secret", "op": "set", "name": PASSWORD_SECRET}),
        );
    }
    println!("saved; applies on the next `uran start` (existing WebUI sessions end then)");
    Ok(())
}

/// `uran web cert`：複製或移除自備憑證 (下次 `uran start` 生效)
fn cert_cmd(
    ctx: &Context,
    cert: Option<std::path::PathBuf>,
    key: Option<std::path::PathBuf>,
    remove: bool,
) -> Result<()> {
    let audit = |op: &str, extra: Value| {
        if let Ok(a) = Audit::open_host(&ctx.home.root) {
            let mut f = json!({"key": "web.cert", "op": op});
            if let (Some(m), Value::Object(e)) = (f.as_object_mut(), extra) {
                m.extend(e);
            }
            a.record("settings_changed", f);
        }
    };
    if remove {
        if tls::remove_custom_web(&ctx.home)? {
            audit("remove", json!({}));
            println!("removed; the WebUI uses uran's local CA from the next `uran start`");
        } else {
            println!("no certificate was set");
        }
        if ctx.cfg.web.hostname == "localhost" {
            println!(
                "web.hostname is localhost: other localhost servers receive the session cookie; \
                 consider `uran config set web.hostname {} --yes`",
                uran_web_proto::wire::DEFAULT_HOSTNAME
            );
        } else if !WebHost::parse(&ctx.cfg.web.hostname).is_ok_and(|h| h.is_localhost()) {
            eprintln!(
                "web.hostname is {}: the WebUI will not start without a certificate (uran config set web.hostname {} --yes)",
                ctx.cfg.web.hostname,
                uran_web_proto::wire::DEFAULT_HOSTNAME
            );
        }
        return Ok(());
    }
    let (Some(cert), Some(key)) = (cert, key) else {
        return Err(Error::new("usage: uran web cert <cert.pem> <key.pem> (or --remove)"));
    };
    let sha = tls::set_custom_web(&ctx.home, &cert, &key)?;
    audit("set", json!({"cert_sha256": sha}));
    match tls::custom_web_not_after(&ctx.home) {
        Some(t) if t - crate::time::now_ms() < tls::CUSTOM_WARN_DAYS * 86_400_000 => {
            eprintln!("warning: the certificate expires at {}", crate::time::rfc3339(t));
        }
        Some(_) => {}
        None => eprintln!(
            "warning: could not read the certificate's expiry date; uran will not remind you before it expires"
        ),
    }
    println!(
        "saved; applies on the next `uran start`. its names must include web.hostname ({}); \
         if not, the WebUI does not start (see `uran logs daemon`)",
        ctx.cfg.web.hostname
    );
    Ok(())
}

fn trust(ctx: &Context) -> Result<()> {
    let hostname = WebHost::parse(&ctx.cfg.web.hostname).map_err(|e| Error::new(format!("web.hostname: {e}")))?;
    let t = tls::ensure_web(&ctx.home, &hostname)?;
    if tls::custom_web(&ctx.home)?.is_some() || !hostname.is_localhost() {
        println!(
            "the WebUI itself needs or uses your own certificate (uran web cert).\n\
             artifacts are shown from https://{}:{}, which uses uran's local CA: trust it to see them.\n",
            uran_web_proto::artifacts::ARTIFACT_HOST,
            ctx.cfg.web.port
        );
    }
    let ca = t.ca_path.display();
    println!(
        "uran's local CA for the WebUI and HTTPS forwards: {ca}\n\
         it can only sign certificates for `localhost` and `*.localhost` (name constraints).\n\
         to trust it in macOS (once; asks for your password):\n\n  \
         security add-trusted-cert -r trustRoot -p ssl -k ~/Library/Keychains/login.keychain-db {}\n\n\
         uran does not change your keychain itself.",
        shell_quote(&ca.to_string())
    );
    Ok(())
}

/// 單引號包起來 (路徑可能有空白)
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

pub fn url(hostname: &str, port: u16) -> String {
    format!("https://{hostname}:{port}/")
}

fn open(ctx: &Context) -> Result<ExitCode> {
    let port = ctx.cfg.web.port;
    if !ctx.cfg.web.enabled {
        eprintln!("the WebUI is disabled (uran config set web.enabled true --yes, then uran start)");
        return Ok(ExitCode::from(2));
    }
    let listening = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_secs(2)).is_ok();
    if !listening {
        eprintln!(
            "nothing is listening on localhost:{port}; run `uran start` (and `uran web passwd` if no password is set), \
             then see `uran logs daemon`"
        );
        return Ok(ExitCode::from(2));
    }
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let target = url(&ctx.cfg.web.hostname, port);
    // 先印網址：沒有桌面的主機 (沒有 xdg-open) 也看得到，可自行開啟
    println!("{target}");
    if let Err(e) = process::run(Command::new(opener).arg(&target)) {
        eprintln!(
            "[uran] warning: could not open a browser: {}",
            crate::sanitize::terminal_safe(&e.0)
        );
    }
    Ok(ExitCode::SUCCESS)
}

// ---------------------------------------------------------------- daemon：前置條件

/// daemon 啟動 WebUI 需要的設定。
pub struct Web {
    pub user: Username,
    pub password_hash: String,
    pub port: u16,
    pub hostname: WebHost,
    pub idle_minutes: u32,
    pub max_hours: u32,
}

/// 容器引擎經未加密的 TCP 連線時回傳原因 (exec 的內容含 TLS 私鑰與所有 WebUI 流量)。
pub fn insecure_engine_host(get: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let tcp = |v: &str| get(v).is_some_and(|h| h.trim().get(..6).is_some_and(|p| p.eq_ignore_ascii_case("tcp://")));
    // docker 的 tcp:// 只有在 DOCKER_TLS_VERIFY 為非空、非 0 時才走 TLS
    let docker_tls = get("DOCKER_TLS_VERIFY").is_some_and(|v| !v.trim().is_empty() && v.trim() != "0");
    if tcp("DOCKER_HOST") && !docker_tls {
        return Some("DOCKER_HOST is an unencrypted tcp:// address".into());
    }
    if tcp("CONTAINER_HOST") {
        return Some("CONTAINER_HOST is an unencrypted tcp:// address".into());
    }
    None
}

/// WebUI 的前置條件；不符時回傳 `Err(原因)` (daemon 記錄後不監聽，fail closed)。停用時為 `Ok(None)`。
pub fn prepare(ctx: &Context) -> std::result::Result<Option<Web>, String> {
    let w = &ctx.cfg.web;
    if !w.enabled {
        return Ok(None);
    }
    if let Some(why) = insecure_engine_host(&|v| std::env::var(v).ok()) {
        return Err(format!("the WebUI is not started: {why}"));
    }
    let user = Username::parse(&w.user).map_err(|e| format!("web.user: {e}"))?;
    let hostname = WebHost::parse(&w.hostname).map_err(|e| format!("web.hostname: {e}"))?;
    match tls::custom_web(&ctx.home) {
        Err(e) => return Err(format!("the WebUI is not started: {}", e.0)),
        Ok(None) if !hostname.is_localhost() => {
            return Err(format!(
                "the WebUI is not started: web.hostname is {} but no certificate is set (uran web cert <cert> <key>)",
                hostname.as_str()
            ));
        }
        Ok(_) => {}
    }
    let hash = match secrets::get(&ctx.home, PASSWORD_SECRET) {
        Ok(Some(h)) => h,
        Ok(None) => return Err("the WebUI is not started: no password is set (uran web passwd)".into()),
        Err(e) => return Err(format!("the WebUI is not started: {}", e.0)),
    };
    check_hash(&hash).map_err(|why| format!("the WebUI is not started: {PASSWORD_SECRET}: {why} (uran web passwd)"))?;
    Ok(Some(Web {
        user,
        password_hash: hash,
        port: w.port,
        hostname,
        idle_minutes: w.idle_minutes,
        max_hours: w.max_hours,
    }))
}

/// `127.0.0.1` 與 `[::1]` 都要綁定成功，否則都不監聽。
pub fn listen(port: u16) -> std::io::Result<[TcpListener; 2]> {
    let v4 = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
    let v6 = TcpListener::bind((Ipv6Addr::LOCALHOST, port))?;
    Ok([v4, v6])
}

/// titania 容器屬於這個資料目錄 (`io.uran.home` 標籤)；否則不連線 (可能是其他資料目錄或他人建立的同名容器)。
fn check_label(ctx: &Context) -> Result<()> {
    let out = process::output(ctx.engine()?.cli().args([
        "inspect",
        "--type",
        "container",
        "-f",
        r#"{{index .Config.Labels "io.uran.home"}}"#,
        CONTAINER,
    ]))?;
    if out.trim() == super::home_id(&ctx.home) {
        Ok(())
    } else {
        Err(Error::new(format!(
            "{CONTAINER} does not belong to this data directory (label io.uran.home); not connecting"
        )))
    }
}

/// daemon 啟動 WebUI 的結果 (`{pid, error}`)：`uran start`、`uran status` 讀取 ([`failure`])
const REPORT_FILE: &str = "state/web.json";

fn report(ctx: &Context, result: std::result::Result<(), &str>) {
    let v = json!({"pid": std::process::id(), "error": result.err()});
    if let Err(e) = crate::home::write_atomic(&ctx.path(REPORT_FILE), v.to_string().as_bytes()) {
        dlog!("web: {}", crate::sanitize::terminal_safe(&e.0));
    }
}

/// 執行中的 daemon (`pid`) 的 WebUI：`None` 為還沒回報 (或是之前的 daemon 寫的)，`Some(None)` 為已在監聽，
/// `Some(Some(原因))` 為沒有啟動
pub fn failure(ctx: &Context, pid: u32) -> Option<Option<String>> {
    let text = std::fs::read_to_string(ctx.path(REPORT_FILE)).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    (v["pid"].as_u64() == Some(u64::from(pid))).then(|| {
        v["error"].as_str().map(|why| {
            let why = why.strip_prefix("the WebUI is not started: ").unwrap_or(why);
            crate::sanitize::terminal_safe(why)
        })
    })
}

/// `uran status` 的 WebUI 一行；停用時為 `None`
pub fn status_line(ctx: &Context, daemon: Option<u32>) -> Option<String> {
    if !ctx.cfg.web.enabled {
        return None;
    }
    let Some(pid) = daemon else {
        return Some("webui: not running (uran start)".into());
    };
    Some(match failure(ctx, pid) {
        Some(None) => format!("webui: {}", url(&ctx.cfg.web.hostname, ctx.cfg.web.port)),
        Some(Some(why)) => format!("webui: NOT running: {why}; fix it and run `uran start`"),
        // 升級後延後重啟的舊版 daemon 不回報
        None if super::daemon::outdated(ctx).is_some() => {
            "webui: unknown until the core daemon restarts (it still runs the old version or settings; run `uran start`)"
                .into()
        }
        None => "webui: no report from the core daemon (see `uran logs daemon`)".into(),
    })
}

/// daemon 的 WebUI：轉送與控制通道 (不返回)。`mask` 跨通道的重新連線共用：之後寫入的秘密一直遮蔽到 daemon 結束。前置條件不符或 port 綁不到時記錄原因後返回。
pub fn serve_daemon(ctx: &Context, mask: &Masker) {
    let started = prepare(ctx).and_then(|web| {
        let Some(web) = web else { return Ok(None) };
        let listeners = listen(web.port).map_err(|e| {
            format!(
                "the WebUI is not started: cannot listen on 127.0.0.1 and [::1] port {} ({e}); \
                 free the port or change web.port",
                web.port
            )
        })?;
        let engine = ctx.engine().map_err(|e| format!("the WebUI is not started: {}", e.0))?;
        Ok(Some((web, listeners, engine)))
    });
    let (web, listeners, engine) = match started {
        Ok(Some(s)) => s,
        Ok(None) => return,
        Err(why) => {
            dlog!("{why}");
            report(ctx, Err(&why));
            return;
        }
    };
    report(ctx, Ok(()));
    dlog!(
        "WebUI listening on 127.0.0.1 and [::1] port {} ({})",
        web.port,
        url(web.hostname.as_str(), web.port)
    );
    let checked: Mutex<Option<Instant>> = Mutex::new(None);
    let label_ok = || {
        let mut last = checked.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < LABEL_TTL) {
            return true;
        }
        match check_label(ctx) {
            Ok(()) => {
                *last = Some(Instant::now());
                true
            }
            Err(e) => {
                dlog!("{}", e.0);
                false
            }
        }
    };
    let make = || {
        if label_ok() {
            let mut cmd = engine.cli();
            cmd.args(pipe_args());
            cmd
        } else {
            Command::new("false")
        }
    };
    let active = Arc::new(AtomicUsize::new(0));
    std::thread::scope(|scope| {
        for l in listeners {
            let (active, make) = (&active, &make);
            scope.spawn(move || forward::serve_counted(l, forward::MAX_CONNECTIONS, active, make));
        }
        let web = &web;
        scope.spawn(move || daemon::reconnect_forever("titania", || session(ctx, web, mask)));
    });
}

/// 每條瀏覽器連線執行的指令 (容器名稱之後只有固定的程式與子指令)。
pub fn pipe_args() -> [&'static str; 5] {
    ["exec", "-i", CONTAINER, PROGRAM, "pipe"]
}

fn session(ctx: &Context, web: &Web, mask: &Masker) -> Result<()> {
    TITANIA.begin();
    // 執行中可能換過密碼與登入的時限；帳號、port 與網域要重啟才會變
    let web = &refreshed(ctx, web)?;
    check_label(ctx)?;
    // 自備憑證優先 (prepare 已確認不是 localhost、*.localhost 時一定有)；titania 再驗證 SAN 與私鑰配對。
    // Artifact 的網域一律用本機 CA 的憑證
    let local = tls::ensure_web(&ctx.home, &web.hostname)?;
    let own = match tls::custom_web(&ctx.home)? {
        Some(pair) => pair,
        None if web.hostname.is_localhost() => (local.cert_pem.clone(), local.key_pem.clone()),
        None => return Err(Error::new("web.hostname needs a certificate (uran web cert)")),
    };
    // 本機 CA 的憑證快到期 (重新簽發的時間) 時結束這條通道，重新連線時以新的憑證 init
    let renew_at = tls::web_renew_at_ms(&ctx.home);
    let init = init_line(web, own, (local.cert_pem, local.key_pem));
    let mut child = daemon::spawn_control(ctx, CONTAINER, PROGRAM)?;
    if !TITANIA.attach(child.id()) {
        // 開始連線之後設定換過：不以舊的設定連線
        TITANIA.detach();
        let _ = child.kill();
        let _ = child.wait();
        return Ok(());
    }
    serve_control(ctx, mask, child, &init, renew_at)
}

/// 一次連線：`mask` 由呼叫端持有 (重新連線後仍含這段期間寫入的秘密)
fn serve_control(
    ctx: &Context,
    mask: &Masker,
    child: std::process::Child,
    init: &str,
    until_ms: Option<i64>,
) -> Result<()> {
    let limiter = Limiter::default();
    channel_until(child, init, &|line| handle(ctx, mask, &limiter, line), until_ms)
}

/// 執行中換設定時結束與 titania 的連線，重新連線時送出新的 init
pub(super) static TITANIA: super::reload::Reconnect = super::reload::Reconnect::new();

/// 重新連線時的 `web`：密碼由檔案重讀，時限是目前套用的
fn refreshed(ctx: &Context, web: &Web) -> Result<Web> {
    let hash = secrets::get(&ctx.home, PASSWORD_SECRET)?.ok_or_else(|| Error::new("the WebUI password is not set"))?;
    check_hash(&hash).map_err(|why| Error::new(format!("{PASSWORD_SECRET}: {why} (uran web passwd)")))?;
    let now = ctx.applied();
    Ok(Web {
        user: web.user.clone(),
        password_hash: hash,
        port: web.port,
        hostname: web.hostname.clone(),
        idle_minutes: now.web.idle_minutes,
        max_hours: now.web.max_hours,
    })
}

/// `own` 是 `web.hostname` 的憑證與私鑰 (PEM)，`artifact` 是 Artifact 網域的
pub fn init_line(web: &Web, own: (String, String), artifact: (String, String)) -> String {
    serde_json::to_string(&InitLine {
        init: Init {
            user: web.user.clone(),
            password_hash: web.password_hash.clone(),
            cert_pem: own.0,
            key_pem: own.1,
            artifact_cert_pem: artifact.0,
            artifact_key_pem: artifact.1,
            port: web.port,
            hostname: web.hostname.clone(),
            idle_minutes: web.idle_minutes,
            max_hours: web.max_hours,
        },
    })
    .unwrap_or_default()
}

/// 一條控制通道：`child` 是 `titania control` (正式為 `exec -i uran-titania`)。結束時停止 `child`。
pub fn channel(child: std::process::Child, init: &str, handler: &(dyn Fn(&[u8]) -> String + Sync)) -> Result<()> {
    channel_until(child, init, handler, None)
}

/// [`channel_until`] 檢查結束時間的間隔 (以牆上時間比對：睡眠中的電腦醒來後也會結束)
const RENEW_CHECK: Duration = Duration::from_secs(3600);

/// 同 [`channel`]；牆上時間到了 `until_ms` 時結束通道 (回 `Ok`，呼叫端重新連線並重新 init)
pub fn channel_until(
    mut child: std::process::Child,
    init: &str,
    handler: &(dyn Fn(&[u8]) -> String + Sync),
    until_ms: Option<i64>,
) -> Result<()> {
    channel_checked(&mut child, init, handler, until_ms, RENEW_CHECK)
}

fn channel_checked(
    child: &mut std::process::Child,
    init: &str,
    handler: &(dyn Fn(&[u8]) -> String + Sync),
    until_ms: Option<i64>,
    every: Duration,
) -> Result<()> {
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Error::new("titania control: no stdio"));
    };
    let pid = child.id();
    let renewed = std::sync::atomic::AtomicBool::new(false);
    let (done, wait) = std::sync::mpsc::channel::<()>();
    let res = std::thread::scope(|s| {
        if let Some(until) = until_ms {
            let renewed = &renewed;
            s.spawn(move || {
                while crate::time::now_ms() < until {
                    if !matches!(
                        wait.recv_timeout(every),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    ) {
                        return;
                    }
                }
                renewed.store(true, std::sync::atomic::Ordering::SeqCst);
                // 只結束這個子程序 (stdout 收到 EOF，serve_lines 返回)
                let _ = Command::new("kill")
                    .args(["-TERM", &pid.to_string()])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status();
            });
        }
        let res = serve_lines(stdout, stdin, init, 1 + wire::MAX_HOSTS, handler);
        drop(done);
        res
    });
    TITANIA.detach();
    let _ = child.kill();
    let _ = child.wait();
    if renewed.load(std::sync::atomic::Ordering::SeqCst) {
        dlog!("titania: renewing the WebUI certificate");
        return Ok(());
    }
    res
}

/// 請求要在哪一台執行 (`host`)：只用來分開計算名額，不檢查其他欄位
fn lane(line: &[u8]) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Lane {
        host: Option<String>,
    }
    serde_json::from_slice::<Lane>(line).ok()?.host
}

/// 先送 `init`，之後每行一個請求、每個請求一個回覆 (可並行，每台主機各 [`MAX_INFLIGHT`]，最多 `lanes` 台)。
/// 超長的行結束通道。
pub fn serve_lines<R: Read, W: Write + Send>(
    reader: R,
    writer: W,
    init: &str,
    lanes: usize,
    handler: &(dyn Fn(&[u8]) -> String + Sync),
) -> Result<()> {
    let writer = Mutex::new(writer);
    let send = |line: &str| -> Result<()> {
        let mut w = writer.lock().unwrap_or_else(|e| e.into_inner());
        w.write_all(line.as_bytes())
            .and_then(|()| w.write_all(b"\n"))
            .and_then(|()| w.flush())
            .map_err(|e| Error::io("titania control channel", e))
    };
    send(init)?;
    let mut reader = BufReader::new(reader);
    // 只有一種時不看內容 (另一台主機送來的請求)
    let lane = |line: &[u8]| if lanes > 1 { lane(line) } else { None };
    let inflight = Mutex::new(HashMap::<Option<String>, usize>::new());
    let release = |lane: &Option<String>| {
        let mut m = inflight.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = m.get_mut(lane) {
            *n -= 1;
            if *n == 0 {
                m.remove(lane);
            }
        }
    };
    std::thread::scope(|scope| -> Result<()> {
        loop {
            let line = match daemon::read_line(&mut reader, wire::MAX_LINE) {
                Ok(Some(l)) => l,
                Ok(None) => return Ok(()),
                Err(e) => return Err(Error::io("titania control channel", e)),
            };
            let lane = lane(&line);
            let full = {
                let mut m = inflight.lock().unwrap_or_else(|e| e.into_inner());
                let used = m.get(&lane).copied().unwrap_or(0);
                let full = used >= MAX_INFLIGHT || (used == 0 && m.len() >= lanes);
                if !full {
                    m.insert(lane.clone(), used + 1);
                }
                full
            };
            if full {
                let id = Request::parse(&line).map_or_else(|(id, _)| id.unwrap_or(0), |r| r.id);
                send(&reply_line(id, Err("the core daemon is busy; try again".into())))?;
                continue;
            }
            let (send, release) = (&send, &release);
            scope.spawn(move || {
                let reply = handler(&line);
                // 送出回覆之前釋放名額：titania 收到回覆後立即送出的下一個請求不會被拒
                release(&lane);
                let _ = send(&reply);
            });
        }
    })
}

pub fn reply_line(id: u64, res: std::result::Result<Value, String>) -> String {
    let reply = match res {
        Ok(v) => Reply {
            id,
            ok: true,
            result: Some(v),
            error: None,
        },
        Err(e) => Reply {
            id,
            ok: false,
            result: None,
            error: Some(e),
        },
    };
    let line = serde_json::to_string(&reply).unwrap_or_default();
    if line.len() > wire::MAX_LINE {
        return serde_json::to_string(&Reply {
            id,
            ok: false,
            result: None,
            error: Some("the result is too large".into()),
        })
        .unwrap_or_default();
    }
    line
}

/// 一行請求 → 一行回覆。
pub fn handle(ctx: &Context, mask: &Masker, limiter: &Limiter, line: &[u8]) -> String {
    match Request::parse(line) {
        Err((id, invalid)) => reply_line(id.unwrap_or(0), Err(invalid.to_string())),
        // titania 送來的帳號必須是設定的帳號 (被攻破的 titania 不能把操作記到別人名下)
        Ok(req) if req.actor.as_str() != ctx.cfg.web.user => reply_line(req.id, Err("unknown actor".into())),
        Ok(req) => match &req.host {
            None => reply_line(req.id, execute(ctx, mask, limiter, &req)),
            Some(host) => reply_line(req.id, forward(ctx, mask, limiter, host.as_str(), &req)),
        },
    }
}

/// 在加入的主機執行：那一台不允許的設定、秘密與金鑰的變更不送出 (那一台也會拒絕)；寫入在這一台也記一筆稽核
fn forward(ctx: &Context, mask: &Masker, limiter: &Limiter, host: &str, req: &Request) -> OpResult {
    // 內容沒有遮蔽，只在開啟副本時由 core 自己讀，不給 WebUI
    if matches!(req.op, Op::ChatsFileRead(_)) {
        return Err(format!("{} is not available to the WebUI", req.op.name()));
    }
    let link = super::host_link::find(host).ok_or_else(|| format!("{host} is not one of the hosts"))?;
    // 那台的檔案在這台開啟：只向那台讀內容
    if let Op::ChatsFileOpen(a) = &req.op {
        return match limiter.check_on(host, OpClass::Write, time::now_ms()) {
            Verdict::Allowed => super::chat_files::open_from(ctx, mask, &req.actor, host, &link, a),
            _ => Err(format!("too many requests to {host}; try again in a minute")),
        };
    }
    match req.op.from_host() {
        wire::FromHost::Allowed => {}
        // 沒有連上時由下面的 `call` 說明原因
        wire::FromHost::Settings if req.op.followed() || link.follows() == Some(false) => {
            return Err(format!(
                "the settings of {host} cannot be changed from here; if they follow this computer, change them here instead",
            ));
        }
        wire::FromHost::Keys if req.op.followed() || link.follows() == Some(false) => {
            return Err(format!(
                "the secrets and keys of {host} cannot be changed from here unless its settings follow this computer; which ones exist is changed here",
            ));
        }
        wire::FromHost::Settings | wire::FromHost::Keys => {}
        wire::FromHost::WebOnly => return Err(format!("{} is not available for another host", req.op.name())),
    }
    let class = OpClass::of(&req.op);
    match limiter.check_on(host, class, time::now_ms()) {
        Verdict::Allowed => {}
        _ => return Err(format!("too many requests to {host}; try again in a minute")),
    }
    // 上傳的每一段與滑鼠、鍵盤不記 (由送出訊息與接手的那一筆代表)，同本機
    if req.op.writes() && !matches!(class, OpClass::Upload | OpClass::BrowserInput) {
        audit_first(
            ctx,
            "host_forward",
            Some(&req.actor),
            json!({"host": host, "op": req.op.name()}),
        )?;
    }
    if link.lost()
        && let Some(old) = super::backup::offline(ctx, host, &req.op)
    {
        return old;
    }
    let mut result = link.call(&req.op)?;
    Ok(match req.op {
        Op::ForwardList(_) => link.with_local_ports(result),
        // 副本在這台開：用這台選的 App
        Op::ChatsFile(_) if result.is_object() => {
            result["app"] = super::chat_files::text_app(ctx)?.into();
            result
        }
        _ => result,
    })
}

/// 檢查過的請求：限流後執行
pub(super) fn execute(ctx: &Context, mask: &Masker, limiter: &Limiter, req: &Request) -> OpResult {
    super::host_follow::guard(&ctx.home, &req.op)?;
    let class = OpClass::for_request(ctx, &req.op);
    match limiter.check(class, time::now_ms()) {
        Verdict::Allowed => dispatch(ctx, mask, req),
        verdict => {
            // 超過上限時每分鐘只寫一筆「已抑制」(證據保留，數量有上限)
            if verdict == Verdict::FirstRejected
                && let Some(event) = class.suppressed_event()
            {
                let mut fields = json!({"per_minute": class.per_minute()});
                if class == OpClass::LoginSelf {
                    fields["user"] = json!(ctx.cfg.web.user);
                }
                let _ = audit_first(ctx, event, None, fields);
            }
            Err("too many requests; try again in a minute".into())
        }
    }
}

// ---------------------------------------------------------------- 限流

/// op 的限流類別：titania 被攻破時也不能無限寫稽核、daemon.log 與 Task List (core 端的上限，titania 另有自己的)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OpClass {
    /// `login.failed` (其他帳號)：每筆一筆稽核
    Login,
    /// `login.failed` (設定的帳號)：與其他帳號分開計數，其他帳號用光名額時仍會記錄
    LoginSelf,
    /// `csp.report`：每筆一行 daemon.log
    Report,
    /// 寫入類 (任務、核准、設定、白名單)
    Write,
    /// `secrets.set`：另外計數，上限較低
    Secret,
    /// 上傳檔案的一段 (`chats.upload`)
    Upload,
    /// 對話的開始與送出 (每次啟動一個 `claude -p`)
    Turn,
    /// 讀取類
    Read,
    /// 瀏覽器畫面：打開時每秒約 6 次，與其他讀取分開計數
    Browser,
    /// 接手瀏覽器時的滑鼠與鍵盤
    BrowserInput,
    /// 抓取 SSH host key：由主機連到使用者填的主機
    Scan,
    /// 要啟動報表容器或重建 Portia 的讀取 (`audit.records`、`audit.summary`、`learn.review`)
    HeavyRead,
    /// 登入成功、登出、未送出的事件數：每筆一筆稽核；與查看分開 (查看再多也不會擠掉登入、登出的紀錄)
    Session,
    /// 查看：每筆一筆稽核
    View,
    /// GitLab 頁的寫入 (`gitlab.update`、`gitlab.watch`)：以 bot 的身分寫 GitLab
    GitLabWrite,
    /// GitLab 頁的讀取 (清單、詳細、我的 GitLab、追蹤)：要等 GitLab
    GitLabRead,
}

impl OpClass {
    /// 依請求分類：對設定帳號的登入失敗另成一類。
    pub fn for_request(ctx: &Context, op: &Op) -> Self {
        match op {
            Op::LoginFailed(f) if f.user.as_str() == ctx.cfg.web.user => OpClass::LoginSelf,
            _ => Self::of(op),
        }
    }

    pub fn of(op: &Op) -> Self {
        match op {
            Op::LoginFailed(_) => OpClass::Login,
            Op::CspReport(_) => OpClass::Report,
            Op::SecretsSet(_)
            | Op::UpstreamsAdd(_)
            | Op::UpstreamsCredential(_)
            | Op::EnvSecretsSet(_)
            | Op::EnvSecretFilesSet(_) => OpClass::Secret,
            Op::SshEdit(a) if matches!(a.new_key, Some(uran_web_proto::ssh::SshNewKey::Paste(_))) => OpClass::Secret,
            Op::SshScan(_) => OpClass::Scan,
            Op::ChatsUpload(_) => OpClass::Upload,
            Op::ChatsBrowser(_) => OpClass::Browser,
            Op::ChatsBrowserInput(_) => OpClass::BrowserInput,
            Op::WebView(_) => OpClass::View,
            Op::GitLabUpdate(_) | Op::GitLabWatch(_) => OpClass::GitLabWrite,
            Op::GitLabList(_)
            | Op::GitLabItem(_)
            | Op::GitLabMilestones(_)
            | Op::GitLabMine(_)
            | Op::GitLabWatchList(_) => OpClass::GitLabRead,
            // 開啟紀錄：不計入 GitLab 的上限 (同一個項目 10 秒內只記一次)
            Op::GitLabSeen(_) => OpClass::Read,
            _ if op.starts_turn() => OpClass::Turn,
            _ if op.web_event() => OpClass::Session,
            _ if op.writes() => OpClass::Write,
            _ if op.heavy_read() => OpClass::HeavyRead,
            _ => OpClass::Read,
        }
    }

    /// 每分鐘上限
    pub fn per_minute(self) -> u32 {
        match self {
            OpClass::Login | OpClass::Report => 30,
            // titania 的退避下，第一分鐘最多約 10 次失敗：正常情況不會被抑制
            OpClass::LoginSelf => 20,
            OpClass::Write => 60,
            OpClass::Secret => 5,
            OpClass::Scan => 10,
            // 一則訊息最多 10 個 20 MiB 的檔案，每段 512 KiB：400 段
            OpClass::Upload => 900,
            OpClass::Turn => 20,
            OpClass::Read => 1200,
            // 同時最多 4 段對話
            OpClass::Browser => 2400,
            // 前端最快每 60 ms 一批
            OpClass::BrowserInput => 1200,
            OpClass::HeavyRead => 30,
            // 登入有 titania 的退避；登出最多 session 上限的數量
            OpClass::Session => 120,
            // titania 另以每分鐘 60 筆限制；同頁同條件 1 分鐘只送一次
            OpClass::View => 120,
            OpClass::GitLabWrite => 30,
            OpClass::GitLabRead => 120,
        }
    }

    /// 超過上限時寫的「已抑制」事件 (每分鐘第一次被拒時一筆)
    pub fn suppressed_event(self) -> Option<&'static str> {
        match self {
            OpClass::LoginSelf => Some("web_login_failed_suppressed"),
            OpClass::Session => Some("web_session_suppressed"),
            OpClass::View => Some("web_view_suppressed"),
            _ => None,
        }
    }
}

/// (送往的主機，這一台為空字串；類別) → (分鐘, 已允許數, 已拒絕數)
type Windows = HashMap<(String, OpClass), (i64, u32, u32)>;

/// 每個類別以 1 分鐘的固定視窗計數。
#[derive(Default)]
pub struct Limiter {
    windows: Mutex<Windows>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Allowed,
    /// 這一分鐘第一次被拒
    FirstRejected,
    Rejected,
}

impl Limiter {
    pub fn allow(&self, class: OpClass, now_ms: i64) -> bool {
        self.check(class, now_ms) == Verdict::Allowed
    }

    pub fn check(&self, class: OpClass, now_ms: i64) -> Verdict {
        self.check_on("", class, now_ms)
    }

    /// 每台主機分開計數：對一台操作太多，不影響其他台
    pub fn check_on(&self, host: &str, class: OpClass, now_ms: i64) -> Verdict {
        let minute = now_ms.div_euclid(60_000);
        let mut w = self.windows.lock().unwrap_or_else(|e| e.into_inner());
        let slot = w.entry((host.to_string(), class)).or_insert((minute, 0, 0));
        if slot.0 != minute {
            *slot = (minute, 0, 0);
        }
        if slot.1 >= class.per_minute() {
            slot.2 = slot.2.saturating_add(1);
            return if slot.2 == 1 {
                Verdict::FirstRejected
            } else {
                Verdict::Rejected
            };
        }
        slot.1 += 1;
        Verdict::Allowed
    }
}

// ---------------------------------------------------------------- 遮蔽與截斷

/// 回給 titania 的文字：遮蔽已設定的秘密、隱藏字元換成 `�`、限制長度。
pub struct Masker {
    /// 長的在前；網頁寫入 Secret 後立即加入 ([`Masker::add`])
    secrets: RwLock<Vec<String>>,
    finder: RwLock<Finder>,
}

impl Masker {
    pub fn new(secrets: &[String]) -> Self {
        let m = Self {
            secrets: RwLock::new(Vec::new()),
            finder: RwLock::new(Finder::new::<&str>(&[], mask::SHOWN)),
        };
        for s in secrets {
            m.add(s);
        }
        m
    }

    /// 之後的回覆也遮蔽這個值 (短於 [`MIN_SECRET_LEN`] 的不比對)
    pub fn add(&self, secret: &str) {
        if secret.len() < MIN_SECRET_LEN {
            return;
        }
        let mut list = self.secrets.write().unwrap_or_else(|e| e.into_inner());
        if !list.iter().any(|s| s == secret) {
            self.finder.write().unwrap_or_else(|e| e.into_inner()).add(secret);
            list.push(secret.to_string());
            // 長的先換：一個秘密包含另一個時不會留下片段
            list.sort_by_key(|s| std::cmp::Reverse(s.len()));
        }
    }

    pub fn text(&self, s: &str, max_chars: usize) -> String {
        let out = visible(&self.found(s));
        match out.char_indices().nth(max_chars) {
            Some((i, _)) => format!("{}…", &out[..i]),
            None => out,
        }
    }

    /// 秘密 (含 hex、base64 與 token 的片段) 換成 `[secret]`
    fn found(&self, s: &str) -> String {
        let finder = self.finder.read().unwrap_or_else(|e| e.into_inner());
        finder.replace(s, MASKED_SECRET)
    }

    /// 存進對話與流程前：同 [`Masker::text`]，但保留換行、不截斷
    pub fn stored(&self, s: &str) -> String {
        self.editable(&self.found(s))
    }

    /// 編輯器顯示用：秘密的原文換成 `[secret]`、隱藏字元換成 `�`，保留 `\t`、`\r`、`\n`，不截斷 (檔案已有大小上限)。
    /// 存檔前以 [`Masker::check_edit`] 確認不會把遮蔽的結果寫回
    pub(super) fn editable(&self, s: &str) -> String {
        self.redact(s)
            .chars()
            .map(|c| {
                if !matches!(c, '\n' | '\t' | '\r') && uran_web_proto::text::is_hidden(c) {
                    '\u{FFFD}'
                } else {
                    c
                }
            })
            .collect()
    }

    /// 原檔在編輯器裡被遮蔽過 (有秘密或隱藏字元)，而送回的內容還帶著遮蔽的記號：拒絕 (否則把 `[secret]`、`�` 寫回去)
    pub(super) fn check_edit(&self, old: &str, new: &str) -> std::result::Result<(), String> {
        if self.editable(old) != old && (new.contains(MASKED_SECRET) || new.contains('\u{FFFD}')) {
            return Err(format!(
                "the file has a uran secret or hidden characters, shown as {MASKED_SECRET} or \u{FFFD} in the WebUI; \
                 saving would overwrite them, so remove those marks or edit the file outside the WebUI"
            ));
        }
        Ok(())
    }

    /// 含秘密的原文 (二進位檔)
    pub(super) fn in_bytes(&self, body: &[u8]) -> bool {
        let secrets = self.secrets.read().unwrap_or_else(|e| e.into_inner());
        secrets
            .iter()
            .any(|s| !s.is_empty() && body.windows(s.len()).any(|w| w == s.as_bytes()))
    }

    /// 只把秘密換成遮蔽記號，其他字元不動、不截斷
    pub(super) fn redact(&self, s: &str) -> String {
        let mut out = s.to_string();
        let secrets = self.secrets.read().unwrap_or_else(|e| e.into_inner());
        for secret in secrets.iter() {
            if out.contains(secret.as_str()) {
                out = out.replace(secret.as_str(), MASKED_SECRET);
            }
        }
        out
    }

    /// `prospero records --secrets-stdin` 的 stdin：一行 `{"secrets":[…]}` (先遮蔽再比對關鍵字)
    pub fn secrets_line(&self) -> String {
        let secrets = self.secrets.read().unwrap_or_else(|e| e.into_inner());
        json!({ "secrets": *secrets }).to_string() + "\n"
    }

    pub(super) fn field(&self, s: &str) -> String {
        self.text(s, MAX_FIELD_CHARS)
    }

    /// 含已設定的秘密 (原文、base64、hex；[`crate::sanitize::has_secret`])
    pub(super) fn has_secret(&self, s: &str) -> bool {
        let secrets = self.secrets.read().unwrap_or_else(|e| e.into_inner());
        crate::sanitize::has_secret(s, &secrets)
    }
}

// ---------------------------------------------------------------- op 分派

pub(super) type OpResult = std::result::Result<Value, String>;

pub(super) fn to_value<T: Serialize>(v: T) -> OpResult {
    serde_json::to_value(v).map_err(|e| internal(Error::new(e.to_string())))
}

/// 細節寫 daemon.log，回給 titania 的只有固定訊息 (不洩漏主機路徑)。
pub(super) fn internal(e: Error) -> String {
    // 使用者要解鎖才能繼續 (內容是固定的說明)
    if e.0.starts_with(crate::vault::LOCKED) {
        return e.0;
    }
    dlog!("titania op failed: {}", crate::sanitize::terminal_safe(&e.0));
    INTERNAL.to_string()
}

pub(super) fn id_i64(id: wire::Id) -> i64 {
    // Id 不超過 2^53，必定在 i64 範圍內
    id.get() as i64
}

pub(super) fn eco(e: uran_web_proto::Ecosystem) -> Ecosystem {
    match e {
        uran_web_proto::Ecosystem::Npm => Ecosystem::Npm,
        uran_web_proto::Ecosystem::Nuget => Ecosystem::Nuget,
        uran_web_proto::Ecosystem::Pypi => Ecosystem::Pypi,
    }
}

thread_local! {
    /// 這個 thread 正在執行另一台主機送來的請求：對方的 key ([`for_host`])
    static FROM_HOST: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// 執行另一台主機送來的請求：稽核記 `via: host` 與對方的 key，而不是這台的 WebUI
pub(super) fn for_host<T>(key: &str, f: impl FnOnce() -> T) -> T {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            FROM_HOST.with(|h| *h.borrow_mut() = None);
        }
    }
    FROM_HOST.with(|h| *h.borrow_mut() = Some(key.to_string()));
    let _reset = Reset;
    f()
}

/// 正在執行的請求由哪一台送來：它在這裡的名稱
pub(super) fn asker(ctx: &Context) -> Option<String> {
    let key = FROM_HOST.with(|h| h.borrow().clone())?;
    // 名稱在連線後才存進設定：讀現在的
    let cfg = &crate::config::Config::load_readonly(&ctx.home).ok()?;
    let peer = format!("key:{key}");
    let name = crate::hosts::name_of(cfg, &peer).unwrap_or(super::host_agents::UNNAMED);
    Some(name.to_string())
}

/// 稽核的 `via`：`web`，或另一台主機送來的 `host`
pub(super) fn via() -> &'static str {
    if FROM_HOST.with(|h| h.borrow().is_some()) {
        "host"
    } else {
        "web"
    }
}

/// 寫入類 op 執行前的稽核 (`via`：[`via`])；寫不進去就拒絕。
pub(super) fn audit_first(
    ctx: &Context,
    event: &str,
    actor: Option<&Username>,
    mut fields: Value,
) -> std::result::Result<(), String> {
    if let Value::Object(m) = &mut fields {
        m.insert("via".into(), json!(via()));
        if let Some(key) = FROM_HOST.with(|h| h.borrow().clone()) {
            m.insert("host_key".into(), json!(key));
        }
        if let Some(a) = actor {
            m.insert("actor".into(), json!(a.as_str()));
        }
    }
    Audit::open_host(&ctx.home.root)
        .and_then(|a| a.try_record(event, fields))
        .map_err(|e| {
            dlog!("audit: {}", crate::sanitize::terminal_safe(&e.0));
            "the audit log cannot be written, so the operation was refused".to_string()
        })
}

fn dispatch(ctx: &Context, mask: &Masker, req: &Request) -> OpResult {
    let actor = &req.actor;
    let store = || Store::open(&ctx.home).map_err(internal);
    match &req.op {
        Op::Status(_) => status(ctx, &store()?),
        Op::AgentsList(_) => super::web_agents::agents_list(ctx, &store()?, mask),
        Op::TasksList(a) => {
            let s = store()?;
            // 篩選比對畫面上的 (已遮蔽的) 標題：不能以關鍵字猜出被遮蔽的秘密
            let q = a.q.as_str().trim().to_lowercase();
            let keep = |title: &str| mask.field(title).to_lowercase().contains(&q);
            let filter: Option<&dyn Fn(&str) -> bool> = if q.is_empty() { None } else { Some(&keep) };
            let tasks = s
                .recent(
                    a.all,
                    LIST_MAX,
                    filter,
                    Some(a.agent.as_str()).filter(|a| !a.is_empty()),
                )
                .map_err(internal)?;
            let open = s.open_questions().map_err(internal)?;
            to_value(fit(tasks.iter().map(|t| {
                let q = open.iter().rev().find(|q| q.task_id == t.id);
                task_view_in(&s, t, q, mask)
            })))
        }
        Op::TasksAnswer(a) => {
            let s = store()?;
            // 不能回答的 (不存在、已回答、任務已取消) 不寫稽核
            let id = id_i64(a.question_id);
            if !s.open_questions().map_err(internal)?.iter().any(|q| q.id == id) {
                return Err(format!(
                    "question {id} does not exist or is no longer waiting for an answer"
                ));
            }
            audit_first(
                ctx,
                "web",
                Some(actor),
                json!({"op": "tasks.answer", "question_id": a.question_id.get()}),
            )?;
            let task = s
                .answer(id, a.text.as_str(), &format!("web:{}", actor.as_str()))
                .map_err(|e| mask.field(&e.0))?;
            Ok(json!({"task": task}))
        }
        Op::TasksAdd(a) => {
            let s = store()?;
            audit_first(
                ctx,
                "web",
                Some(actor),
                json!({"op": "tasks.add", "title": a.title.as_str(), "body_bytes": a.body.as_str().len()}),
            )?;
            let id = s.add(a.title.as_str(), a.body.as_str(), "user").map_err(internal)?;
            to_value(Created { id: id as u64 })
        }
        Op::TasksCancel(a) => {
            let s = store()?;
            // 不能取消的 (不存在、已結束) 不寫稽核
            match s.get(id_i64(a.id)).map_err(internal)? {
                Some(t) if matches!(t.status, crate::tasks::Status::Queued | crate::tasks::Status::Claimed) => {}
                Some(t) => return Err(format!("task {} is already {}", a.id.get(), t.status.as_str())),
                None => return Err(format!("task {} does not exist", a.id.get())),
            }
            audit_first(
                ctx,
                "web",
                Some(actor),
                json!({"op": "tasks.cancel", "task_id": a.id.get()}),
            )?;
            s.cancel(id_i64(a.id)).map_err(|e| mask.field(&e.0))?;
            Ok(json!({}))
        }
        Op::TasksRequeue(a) => {
            let s = store()?;
            // 不能送回的 (不存在、不是 failed／cancelled) 不寫稽核
            match s.get(id_i64(a.id)).map_err(internal)? {
                Some(t) if matches!(t.status, crate::tasks::Status::Failed | crate::tasks::Status::Cancelled) => {}
                Some(t) => return Err(format!("task {} is {}", a.id.get(), t.status.as_str())),
                None => return Err(format!("task {} does not exist", a.id.get())),
            }
            audit_first(
                ctx,
                "web",
                Some(actor),
                json!({"op": "tasks.requeue", "task_id": a.id.get()}),
            )?;
            s.requeue(id_i64(a.id), "web").map_err(|e| mask.field(&e.0))?;
            Ok(json!({}))
        }
        Op::TasksReopen(a) => {
            let s = store()?;
            // 不能重新開啟的 (不存在、還沒結束) 不寫稽核
            match s.get(id_i64(a.id)).map_err(internal)? {
                Some(t)
                    if matches!(
                        t.status,
                        crate::tasks::Status::Done | crate::tasks::Status::Failed | crate::tasks::Status::Cancelled
                    ) => {}
                Some(t) => return Err(format!("task {} is {}", a.id.get(), t.status.as_str())),
                None => return Err(format!("task {} does not exist", a.id.get())),
            }
            audit_first(
                ctx,
                "web",
                Some(actor),
                json!({"op": "tasks.reopen", "task_id": a.id.get(), "loosening": true}),
            )?;
            let thread = s
                .reopen(&load_cfg(ctx)?.agents, id_i64(a.id), &format!("web:{}", actor.as_str()))
                .map_err(|e| mask.field(&e.0))?;
            Ok(json!({"thread": thread}))
        }
        Op::GitLabList(a) => super::web_gitlab::list(ctx, &*super::web_gitlab::link(ctx)?, &store()?, mask, actor, a),
        Op::GitLabItem(a) => super::web_gitlab::item(ctx, &*super::web_gitlab::link(ctx)?, &store()?, mask, a),
        Op::GitLabMilestones(a) => super::web_gitlab::milestones(ctx, &*super::web_gitlab::link(ctx)?, mask, a),
        Op::GitLabMine(a) => super::web_gitlab::mine(ctx, &*super::web_gitlab::link(ctx)?, &store()?, mask, actor, a),
        Op::GitLabWatchList(_) => super::web_gitlab::watch_list(ctx, &store()?, mask, actor),
        Op::GitLabUpdate(a) => {
            let _held = super::restart::hold().ok_or(super::restart::RESTARTING)?;
            super::web_gitlab::update(ctx, &*super::web_gitlab::link(ctx)?, &store()?, mask, actor, a)
        }
        Op::GitLabWatch(a) => super::web_gitlab::watch(ctx, &*super::web_gitlab::link(ctx)?, &store()?, mask, actor, a),
        Op::GitLabSeen(a) => super::web_gitlab::seen(&store()?, actor, a),
        Op::TasksDrafts(a) => super::web_review::drafts(&store()?, &*super::web_review::link()?, mask, a.id),
        Op::TasksDraftPublish(a) => {
            let _held = super::restart::hold().ok_or(super::restart::RESTARTING)?;
            super::web_review::draft_publish(ctx, &store()?, &*super::web_review::link()?, mask, actor, a)
        }
        Op::TasksDraftDelete(a) => {
            let _held = super::restart::hold().ok_or(super::restart::RESTARTING)?;
            super::web_review::draft_delete(ctx, &store()?, &*super::web_review::link()?, mask, actor, a)
        }
        Op::ApprovalsReply(a) => super::web_review::reply_view(&store()?, mask, a.id),
        Op::ApprovalsText(a) => super::web_review::full_text(&store()?, mask, a.id),
        Op::ApprovalsList(a) => {
            let s = store()?;
            s.expire().map_err(internal)?;
            let list = s.approvals(a.all).map_err(internal)?;
            to_value(approval_list(&list, mask, LIST_BYTES))
        }
        Op::NoticesList(_) => {
            let s = store()?;
            let list = s.notices(NOTICES_MAX).map_err(internal)?;
            to_value(fit(list.iter().map(|n| uran_web_proto::wire::NoticeView {
                id: n.id as u64,
                created: n.created.clone(),
                agent: mask.field(&n.agent),
                kind: n.kind.clone(),
                text: mask.field(&n.text),
                approval_id: n.approval_id.map(|x| x as u64),
                approval_status: n.approval_status.clone(),
                due_ms: n.due_ms,
                chat: n.chat.clone(),
                chat_title: n.chat_title.as_deref().map(|t| mask.field(t)),
                untrusted: n.untrusted,
            })))
        }
        Op::ApprovalsDecide(a) => {
            let s = store()?;
            // 先確認還在等待 (含已過期)：不存在或已處理的不寫稽核 (稽核只記真正送出的決定)
            s.expire().map_err(internal)?;
            match s.approval(id_i64(a.id)).map_err(internal)? {
                Some(ap) if ap.status == "pending" => {
                    if a.approve {
                        super::envs::check_applicable(&load_cfg(ctx)?, &ap).map_err(|e| mask.field(&e.0))?;
                    }
                }
                // 已核准但套用失敗 (套件、轉送、轉移)：再核准一次即重試套用 (編輯內容與拒絕不接受)
                Some(ap) if a.approve && a.text.is_none() && a.confirm.is_none() && super::envs::reapplicable(&ap) => {
                    audit_first(
                        ctx,
                        "web",
                        Some(actor),
                        json!({"op": "approvals.decide", "approval_id": a.id.get(), "approve": true, "retry": true}),
                    )?;
                    let fresh = fresh(ctx, load_cfg(ctx)?);
                    let done = super::envs::apply_approval(&fresh, &s, id_i64(a.id)).map_err(|e| mask.field(&e.0))?;
                    super::web_agents::reconcile_forwards(ctx);
                    return Ok(match done {
                        Some(done) => json!({"applied": mask.field(&done)}),
                        None => json!({}),
                    });
                }
                _ => return Err(format!("approval {} is not pending (or does not exist)", a.id.get())),
            }
            // 回覆的核准 (propose_reply)：發出的內容 (使用者可能編輯過) 與 SHA-256 在核准時一起寫入
            let reply = match super::web_review::prepare_reply(ctx, &s, mask, a)? {
                super::web_review::Prepared::Other => None,
                super::web_review::Prepared::Ready(r) => Some(r),
                // 編輯的內容含 key 形狀：不核准，等使用者確認
                super::web_review::Prepared::Ask(w) => return Ok(json!({"key_warning": w})),
            };
            let mut fields = json!({"op": "approvals.decide", "approval_id": a.id.get(), "approve": a.approve});
            if let Some(r) = &reply {
                fields["reply"] = r.audit.clone();
            }
            audit_first(ctx, "web", Some(actor), fields.clone())?;
            // 回覆：內容與核准在同一個 UPDATE 寫入 (中間不會留下未核准的編輯)
            let decided = match &reply {
                Some(r) => r.decide(&s, mask, a.id, a.approve),
                None => s.decide(id_i64(a.id), a.approve).map_err(|e| mask.field(&e.0)),
            };
            // 稽核之後到寫入之間被其他程序決定、任務被取消或內容被改寫 (compare-and-swap 失敗)：
            // 補一筆 `result: conflict`，稽核看得出上一筆的決定沒有生效
            if let Err(e) = decided {
                fields["result"] = json!("conflict");
                let _ = audit_first(ctx, "web", Some(actor), fields);
                return Err(e);
            }
            if reply.is_some() && a.approve {
                daemon::wake_replies();
                return Ok(json!({"applied": "the reply will be posted by the GitLab bot"}));
            }
            // 套件與轉移的核准：核准後直接套用 (其他由 agent 重試時使用)
            if a.approve {
                let fresh = fresh(ctx, load_cfg(ctx)?);
                if let Some(done) =
                    super::envs::apply_approval(&fresh, &s, id_i64(a.id)).map_err(|e| mask.field(&e.0))?
                {
                    // 轉送的核准：daemon 內直接開始 (不等 30 秒的對齊)
                    super::web_agents::reconcile_forwards(ctx);
                    return Ok(json!({"applied": mask.field(&done)}));
                }
            }
            Ok(json!({}))
        }
        Op::AuditQuery(q) => {
            let page = match q.source {
                AuditSource::Host => host_audit(ctx, mask, q),
                // 只有主機稽核有查看類事件；其他來源帶這個旗標是呼叫端的錯誤 (fail closed)
                AuditSource::Tasks if q.exclude_views => return Err("exclude_views only applies to source host".into()),
                AuditSource::Tasks => task_audit(&store()?, mask, q),
            }?;
            to_value(page)
        }
        Op::NetworkList(_) => to_value(network_list(&load_cfg(ctx)?)),
        Op::NetworkAllow(a) => {
            let domain = uran_web_proto::domain::parse_web_domain(&a.domain, a.include_subdomains)
                .map_err(|why| why.to_string())?;
            change_settings(
                ctx,
                actor,
                Service::Egress,
                json!({"key": "network", "op": "allow", "value": domain, "loosening": true}),
                |cfg| match super::policy::allow_domain(cfg, &domain)? {
                    true => Ok(()),
                    false => Err(format!("{domain} is already allowed")),
                },
            )
        }
        Op::NetworkRemove(a) => {
            let domain = a.domain.clone();
            let mut covered_by = None;
            change_settings(
                ctx,
                actor,
                Service::Egress,
                json!({"key": "network", "op": "remove", "value": domain}),
                |cfg| {
                    super::policy::remove_domain(cfg, &domain)?;
                    covered_by = super::policy::still_allowed_by(cfg, &domain);
                    Ok(())
                },
            )?;
            // 仍被哪個萬用項目、SSH 金鑰或 MCP Server 允許 (agent 還連得到)
            to_value(uran_web_proto::wire::NetworkRemoved { covered_by })
        }
        // 暫停是收緊；恢復是放寬 (WebUI 先確認，稽核記 loosening)
        Op::NetworkPause(a) => {
            let mut still = Vec::new();
            change_settings(
                ctx,
                actor,
                Service::Egress,
                super::policy::pause_event("network", a.domains.iter().cloned().map(Into::into).collect(), a.paused),
                |cfg| {
                    super::policy::set_paused(cfg, &a.domains, a.paused)?;
                    let by = |d: &String| {
                        super::policy::still_allowed_by(cfg, d).map(|by| uran_web_proto::wire::StillAllowed {
                            domain: d.clone(),
                            covered_by: by,
                        })
                    };
                    still = a.domains.iter().filter(|_| a.paused).filter_map(by).collect();
                    Ok(())
                },
            )?;
            to_value(uran_web_proto::wire::NetworkPaused { still })
        }
        Op::PackagesList(_) => to_value(package_list(&load_cfg(ctx)?)),
        Op::PackagesAllow(p) => {
            uran_web_proto::parse_package(p.ecosystem, &p.name).map_err(|why| why.to_string())?;
            let (e, name) = (eco(p.ecosystem), p.name.clone());
            change_settings(
                ctx,
                actor,
                Service::Portia,
                json!({"key": "package", "op": "allow", "ecosystem": e.name(), "value": name, "loosening": true}),
                |cfg| match super::policy::allow_package(cfg, e, &name)? {
                    true => Ok(()),
                    false => Err(format!("{} {name} is already allowed", e.name())),
                },
            )
        }
        Op::PackagesInfo(p) => {
            uran_web_proto::parse_package(p.ecosystem, &p.name).map_err(|why| why.to_string())?;
            let cfg = load_cfg(ctx)?;
            if !cfg.sca.enabled {
                return Err("the dependency check is off (sca.enabled)".into());
            }
            if p.name.contains('*') {
                return Err("a pattern is not one package".into());
            }
            let run = ctx.engine().map(|e| crate::sca::runner(e.clone())).map_err(|e| e.0)?;
            let name = match eco(p.ecosystem) {
                Ecosystem::Npm => "npm",
                Ecosystem::Nuget => "NuGet",
                Ecosystem::Pypi => "PyPI",
            };
            crate::sca::info(Some(&*run), &cfg, name, &p.name, None)
        }
        Op::PackagesRemove(p) => {
            // 批次：全部都在清單上才移除 (有一筆不在就整批拒絕，什麼都不改)；portia 只重建一次
            let items: Vec<(Ecosystem, String)> =
                p.packages.iter().map(|x| (eco(x.ecosystem), x.name.clone())).collect();
            change_settings(
                ctx,
                actor,
                Service::Portia,
                json!({"key": "package", "op": "remove", "items": super::policy::package_items(&items)}),
                |cfg| remove_packages(cfg, &items),
            )
        }
        Op::PackagesPause(p) => {
            let items: Vec<(Ecosystem, String)> =
                p.packages.iter().map(|x| (eco(x.ecosystem), x.name.clone())).collect();
            change_settings(
                ctx,
                actor,
                Service::Portia,
                super::policy::pause_event("package", super::policy::package_items(&items), p.paused),
                |cfg| super::policy::set_packages_paused(cfg, &items, p.paused),
            )
        }
        Op::SecretsStatus(_) => to_value(secret_views(ctx)),
        Op::AccessGet(_) => to_value(super::hosts::access(ctx, mask).map_err(internal)?),
        Op::Version(_) => version(ctx, mask),
        Op::FollowDrop(a) => super::host_follow::drop_extra(ctx, actor, a),
        Op::HostsPort(a) => {
            let link = super::host_link::find(a.host.as_str())
                .ok_or_else(|| format!("{} is not one of the hosts", a.host.as_str()))?;
            audit_first(
                ctx,
                "host_forward",
                Some(actor),
                json!({"host": a.host.as_str(), "op": "hosts.port", "port": a.port, "local_port": a.local_port}),
            )?;
            link.choose_port(&ctx.home, a.port, a.local_port)
        }
        Op::HostsList(_) => {
            let cfg = Config::load_readonly(&ctx.home).map_err(internal)?;
            to_value(super::host_link::views(&store()?, &cfg).map_err(internal)?)
        }
        Op::HostsServers(_) => to_value(super::host_agents::servers::list(&ctx.home).map_err(internal)?),
        Op::HostsEgress(a) => super::hosts::set_egress(ctx, actor, a),
        Op::HostsServerStop(a) => {
            audit_first(
                ctx,
                "host_forward",
                Some(actor),
                json!({"op": "hosts.server_stop", "id": a.id}),
            )?;
            match super::host_agents::servers::stop(&ctx.home, &a.id).map_err(internal)? {
                true => Ok(json!({})),
                false => Err("no such shared server".into()),
            }
        }
        Op::ConfigGet(_) => config_get(ctx, mask),
        Op::ConfigSet(a) => config_set(ctx, actor, a),
        Op::ConfigCheck(a) => config_check(ctx, a),
        Op::TermsGet(_) => terms_get(ctx),
        Op::ConfigCancel(a) => config_cancel(ctx, actor, a),
        Op::SecretsSet(a) => secret_set(ctx, mask, actor, a),
        Op::SecretsCopy(a) => secret_copy(ctx, actor, a),
        Op::LoginFailed(f) => {
            // 輸入的帳號另記為 user；不記 actor (還沒有登入的人)
            audit_first(
                ctx,
                "web_login_failed",
                None,
                json!({"user": f.user.as_str(), "failures": f.failures}),
            )?;
            Ok(json!({}))
        }
        Op::CspReport(r) => {
            dlog!(
                "WebUI: the browser reported a Content-Security-Policy violation ({})",
                crate::sanitize::terminal_safe(&r.directive)
            );
            // 報告由瀏覽器送出 (沒有 session)：不記 actor
            audit_first(ctx, "web_csp_violation", None, json!({"directive": r.directive}))?;
            Ok(json!({}))
        }
        Op::SystemStats(_) => to_value(super::monitor::system(ctx, mask)?),
        Op::AgentsUsage(_) => to_value(super::monitor::agents_usage(ctx, mask)),
        Op::LogsGet(q) => to_value(super::monitor::logs(ctx, mask, q.service, q.lines)?),
        Op::TasksDetail(a) => super::web_admin::task_detail(ctx, &store()?, mask, a.id),
        Op::AutoStatus(_) => super::web_agents::auto_status(ctx, &store()?, mask),
        Op::AgentsGet(a) => super::web_agents::agent_get(ctx, mask, a.name.as_str()),
        Op::AgentsSave(a) => super::web_agents::agent_save(ctx, actor, a),
        Op::AgentsFile(a) => super::web_agents::agent_file(ctx, mask, actor, a),
        Op::EnvironmentsList(_) => super::web_agents::environments_list(ctx, mask),
        Op::EnvironmentsSave(a) => super::web_agents::environment_save(ctx, mask, actor, a),
        Op::EnvironmentsDelete(a) => super::web_agents::environment_delete(ctx, actor, a.name.as_str()),
        Op::AgentsRemoteChat(a) => to_value(super::remote::log(
            ctx,
            &Store::open(&ctx.home).map_err(internal)?,
            mask,
            a.name.as_str(),
            &a.id,
        )?),
        Op::AgentsLessonRemove(a) => super::improve::remove(ctx, mask, actor, a),
        Op::AgentsMemories(a) => super::agent_memory::list(ctx, mask, a),
        Op::AgentsMemory(a) => super::agent_memory::get(ctx, mask, a),
        Op::AgentsMemorySave(a) => super::agent_memory::save(ctx, mask, actor, a),
        Op::AgentsMemoryDelete(a) => super::agent_memory::delete(ctx, mask, actor, a),
        Op::AgentsMemoryBackup(a) => super::agent_memory::backup(ctx, actor, a.name.as_str()),
        Op::AgentsDelete(a) => super::web_agents::agent_delete(ctx, actor, a.name.as_str()),
        Op::EnvironmentsRename(a) => super::web_agents::environment_rename(ctx, actor, a),
        Op::AgentsRename(a) => super::web_agents::agent_rename(ctx, actor, a),
        Op::TasksMr(a) => super::web_agents::tasks_mr(ctx, &store()?, actor, a),
        Op::TasksDispatch(a) => super::web_agents::tasks_dispatch(ctx, &store()?, actor, a),
        Op::TasksTransfer(a) => super::web_agents::tasks_transfer(ctx, &store()?, actor, a),
        Op::MirrorsList(_) => super::web_agents::mirrors_list(ctx, &store()?, mask),
        Op::ClaudeGet(_) => super::web_agents::claude_get(ctx, mask),
        Op::ClaudeSet(a) => super::web_agents::claude_set(ctx, mask, actor, a),
        Op::ClaudeAdd(a) => {
            let _held = super::restart::hold().ok_or(super::restart::RESTARTING)?;
            super::web_claude::claude_add(ctx, mask, actor, a)
        }
        Op::ClaudeAddConfirm(a) => super::web_claude::claude_add_confirm(ctx, actor, a),
        Op::ClaudeRemove(a) => super::web_claude::claude_remove(ctx, actor, a),
        Op::ClaudeUpdate(a) => {
            let _held = super::restart::hold().ok_or(super::restart::RESTARTING)?;
            super::web_claude::claude_update(ctx, mask, actor, a)
        }
        Op::MarketAdd(a) => {
            let _held = super::restart::hold().ok_or(super::restart::RESTARTING)?;
            super::web_claude::market_add(ctx, actor, a)
        }
        Op::MarketRemove(a) => super::web_claude::market_remove(ctx, actor, a),
        Op::MarketBrowse(a) => {
            let _held = super::restart::hold().ok_or(super::restart::RESTARTING)?;
            super::web_claude::market_browse(ctx, mask, actor, a)
        }
        Op::SshScan(a) => super::web_ssh::scan(ctx, actor, a),
        Op::SshAdd(a) => super::web_ssh::add(ctx, mask, actor, a),
        Op::SshEdit(a) => super::web_ssh::edit(ctx, mask, actor, a),
        Op::SshRemove(a) => super::web_ssh::remove(ctx, actor, a),
        Op::SshPause(a) => super::web_ssh::pause(ctx, actor, a),
        Op::EnvSecretsSet(a) => super::env_secrets::set(ctx, mask, actor, a),
        Op::EnvSecretsUnset(a) => super::env_secrets::unset(ctx, actor, a),
        Op::EnvSecretsPause(a) => super::env_secrets::pause(ctx, actor, a),
        Op::EnvSecretFilesSet(a) => super::env_secret_files::set(ctx, mask, actor, a),
        Op::EnvSecretFilesUnset(a) => super::env_secret_files::unset(ctx, actor, a),
        Op::EnvSecretFilesPause(a) => super::env_secret_files::pause(ctx, actor, a),
        Op::EnvSecretFilesInspect(a) => super::env_secret_files::inspect(ctx, mask, a),
        Op::McpAdd(a) => super::env_mcp::add(ctx, actor, a),
        Op::McpRemove(a) => super::env_mcp::remove(ctx, actor, a),
        Op::EnvClaudeSet(a) => super::web_agents::env_claude_set(ctx, mask, actor, a),
        Op::EnvClaudeEdit(a) => super::web_agents::env_claude_edit(ctx, actor, a),
        Op::EnvClaudeEditStop(a) => super::web_agents::env_claude_edit_stop(ctx, actor, a.name.as_str()),
        Op::EnvClaudeReview(a) => super::web_agents::env_claude_review(ctx, actor, a),
        Op::SystemRestart(a) => super::restart::act(ctx, actor, a),
        Op::SystemRestartStatus(_) => super::restart::status(ctx, mask),
        Op::SystemUpdateClaude(_) => super::update::act(ctx, actor),
        Op::EnvComponentsSet(a) => super::web_agents::env_components_set(ctx, actor, a),
        Op::EnvComponentVersions(a) => super::web_agents::env_component_versions(ctx, a.kind),
        Op::EnvComponentsCheck(a) => super::web_agents::env_components_check(ctx, a.name.as_str()),
        Op::SystemApply(_) => super::web_agents::system_apply(ctx, actor),
        Op::ForwardList(_) => super::web_agents::forward_list(ctx),
        Op::ForwardPorts(_) => super::web_agents::forward_ports(ctx),
        Op::ForwardStart(a) => super::web_agents::forward_start(ctx, actor, a),
        Op::ForwardDb(a) => super::web_agents::forward_db(ctx, actor, a),
        Op::ForwardStop(a) => super::web_agents::forward_stop(ctx, actor, a),
        Op::AuditSummary(d) => super::web_admin::audit_summary(ctx, mask, d.days),
        Op::AuditRecords(q) => super::web_admin::audit_records(ctx, mask, q),
        Op::AuditHost(q) => super::web_admin::audit_host(ctx, mask, q),
        Op::PendingList(_) => super::web_admin::pending(ctx),
        Op::LearnStatus(_) => super::web_admin::learn_status(ctx),
        Op::LearnStart(a) => super::web_admin::learn_start(ctx, actor, a.minutes),
        Op::LearnStop(_) => super::web_admin::learn_stop(ctx, actor),
        Op::LearnReview(_) => super::web_admin::learn_review(ctx, mask, actor),
        Op::LearnApply(a) => super::web_admin::learn_apply(ctx, actor, a),
        Op::SessionLogin(_) => super::web_admin::session_login(ctx, actor),
        Op::SessionLogout(a) => super::web_admin::session_logout(ctx, actor, a),
        Op::WebView(v) => super::web_admin::web_view(ctx, mask, actor, v),
        Op::WebSuppressed(s) => super::web_admin::web_suppressed(ctx, actor, s),
        Op::QuotaGet(_) => super::web_dashboard::quota_get(ctx, mask),
        Op::DashboardGet(a) => super::web_dashboard::dashboard_get(ctx, &store()?, mask, a.range),
        Op::UsageGet(a) => super::web_usage::usage_get(ctx, &store()?, mask, a),
        Op::UsageSession(a) => super::web_usage::usage_session(ctx, &store()?, mask, a),
        Op::DecoyAck(a) => super::web_dashboard::decoy_ack(ctx, actor, a),
        Op::ChatsList(a) => super::web_chats::list(ctx, a.all),
        Op::ChatsEvents(a) => super::web_chats::events(ctx, a),
        Op::ChatsDiff(a) => super::web_chats::diff(ctx, mask, a),
        Op::ChatsImage(a) => super::web_chats::image(ctx, a),
        Op::ChatsFile(a) => super::chat_files::view(ctx, mask, a),
        Op::ChatsFiles(a) => super::chat_files::check(ctx, a),
        Op::ChatsFileRead(a) => super::chat_files::read(ctx, mask, a),
        Op::ChatsFileOpen(a) => super::chat_files::open(ctx, mask, actor, a),
        Op::ChatsUpload(a) => super::uploads::receive(ctx, actor, a),
        Op::ChatsUploadRead(a) => super::uploads::image(ctx, a),
        Op::ChatsJobs(a) => super::chat_jobs::list(ctx, mask, a),
        Op::ChatsJobLog(a) => super::chat_jobs::log(ctx, mask, a),
        Op::ChatsJobStop(a) => super::chat_jobs::stop(ctx, mask, actor, a),
        Op::ChatsBrowser(a) => super::browser_view::read(ctx, a),
        Op::ChatsBrowserHold(a) => super::browser_view::hold(ctx, actor, a),
        Op::ChatsBrowserInput(a) => super::browser_view::input(ctx, a),
        Op::ChatsBrowserGo(a) => super::browser_view::go(a),
        Op::ChatsBrowserElements(a) => super::browser_view::elements(a),
        Op::ChatsArtifacts(a) => super::artifacts::list(ctx, a),
        Op::ChatsArtifact(a) => super::artifacts::part(ctx, a),
        Op::ChatsArtifactOpen(a) => super::artifacts::open(ctx, mask, actor, a),
        Op::ChatsThreads(a) => super::web_chats::threads(ctx, a),
        Op::ChatsStart(a) => super::once::by_user(ctx, a.request.as_ref(), "chats.start", a, || {
            super::web_chats::start(ctx, mask, actor, a)
        }),
        Op::ChatsSend(a) => super::once::by_user(ctx, a.request.as_ref(), "chats.send", a, || {
            super::web_chats::send(ctx, mask, actor, a)
        }),
        Op::ChatsStop(a) => super::web_chats::stop(ctx, actor, a),
        Op::ChatsResumeNow(a) => super::web_chats::resume_now(ctx, actor, a),
        Op::ChatsResumeCancel(a) => super::web_chats::resume_cancel(ctx, actor, a),
        Op::ChatsUnsend(a) => super::web_chats::unsend(ctx, actor, a),
        Op::ChatsClose(a) => super::web_chats::close(ctx, actor, a),
        Op::ChatsReopen(a) => super::web_chats::reopen(ctx, actor, a),
        Op::ChatsRename(a) => super::web_chats::rename(ctx, actor, a),
        Op::ChatsModel(a) => super::web_chats::model(ctx, actor, a),
        Op::ChatsUnqueue(a) => super::web_chats::unqueue(ctx, actor, a),
        Op::ChatsSendNow(a) => super::web_chats::send_now(ctx, actor, a),
        Op::ChatsCommands(a) => super::web_chats::commands(ctx, a),
        Op::ChatsPermit(a) => super::web_chats::permit(ctx, actor, a),
        Op::SchedulesList(_) => super::schedules::list(ctx, mask),
        Op::SchedulesSave(a) => super::schedules::save(ctx, mask, actor, a),
        Op::SchedulesAct(a) => super::schedules::act(ctx, mask, actor, a),
        Op::LobbyList(a) => super::lobby::list(ctx, mask, a),
        Op::LobbySend(a) => super::once::by_user(ctx, a.request.as_ref(), "lobby.send", a, || {
            super::lobby::send(ctx, mask, actor, a)
        }),
        Op::LobbyAct(a) => super::lobby::act(ctx, mask, actor, a),
        Op::FlowsList(_) => super::flows::list(ctx, mask),
        Op::FlowsGet(a) => super::flows::get(ctx, mask, a),
        Op::FlowsRun(a) => super::flows::run(ctx, mask, a),
        Op::FlowsSave(a) => super::flows::save(ctx, mask, actor, a),
        Op::FlowsRemove(a) => super::flows::remove(ctx, actor, a),
        Op::FlowsVersions(a) => super::flows::versions(ctx, mask, a),
        Op::FlowsRestore(a) => super::flows::restore(ctx, actor, a),
        Op::FlowsStart(a) => super::flows::begin(ctx, actor, a),
        Op::FlowsAct(a) => super::flows::act(ctx, mask, actor, a),
        Op::MemoriesList(_) => super::memories::views(ctx, mask),
        Op::MemoriesDecide(a) => super::memories::decide(ctx, actor, a),
        Op::DbPair(_) => super::db_choice::pair_view(ctx),
        Op::DbPairAct(a) => super::db_choice::pair_act(ctx, actor, a),
        Op::RestoredList(_) => super::backup::restored_views(ctx, mask),
        Op::RestoredDecide(a) => super::backup::restored_decide(ctx, actor, a),
        Op::ConfirmationsList(_) => super::confirmations::list(ctx, mask),
        Op::ConfirmationsContext(a) => super::confirmations::context(ctx, mask, a),
        Op::ConfirmationsAct(a) => super::confirmations::act(ctx, mask, actor, a),
        Op::ConfirmationsChange(a) => super::confirmations::change(ctx, mask, actor, a),
        Op::ReviewsList(_) => super::comment_reviews::list(&store()?, &ctx.cfg.gitlab, mask),
        Op::ReviewsContext(a) => super::comment_reviews::context(ctx, &store()?, mask, a),
        Op::ReviewsDecide(a) => super::comment_reviews::decide(ctx, &store()?, mask, actor, a),
        Op::ReviewsSubmit(a) => super::comment_reviews::submit(ctx, &store()?, actor, a),
        Op::UpstreamsList(_) => super::web_upkeep::upstreams_list(ctx),
        Op::UpstreamsAdd(a) => super::web_upkeep::upstreams_add(ctx, mask, actor, a),
        Op::UpstreamsRemove(a) => super::web_upkeep::upstreams_remove(ctx, actor, a),
        Op::UpstreamsOrder(a) => super::web_upkeep::upstreams_order(ctx, actor, a),
        Op::UpstreamsRedirect(a) => super::web_upkeep::upstreams_redirect(ctx, actor, a),
        Op::UpstreamsCredential(a) => super::web_upkeep::upstreams_credential(ctx, mask, actor, a),
        Op::PermissionsList(_) => super::web_upkeep::permissions_list(ctx),
        Op::PermissionsSet(a) => super::web_upkeep::permissions_set(ctx, actor, a),
        Op::ToolScanList(_) => super::tool_scan::rules(ctx),
        Op::ToolScanSave(a) => super::tool_scan::save(ctx, mask, actor, a),
        Op::ToolScanRemove(a) => super::tool_scan::unset(ctx, actor, a),
        Op::ToolScanRelease(a) => super::result_scan::release(ctx, actor, a),
        Op::ToolScanTry(a) => super::tool_scan::try_rule(a),
        Op::ReposRemove(a) => super::web_upkeep::repos_remove(ctx, actor, a),
        Op::MirrorsDelete(a) => super::web_upkeep::mirrors_delete(ctx, actor, a),
        Op::CleanupStatus(_) => super::cleanup::status(ctx),
        Op::CleanupRun(a) => super::cleanup::run(ctx, actor, a),
        Op::MigrationsList(_) => super::web_upkeep::migrations_list(ctx, mask),
        Op::MigrationsApply(a) => super::web_upkeep::migrations_apply(ctx, actor, a),
    }
}

/// 依序收集，直到累計大小超過 [`LIST_BYTES`] (新到舊：留下較新的)。
pub(super) fn fit<T: Serialize>(items: impl Iterator<Item = T>) -> Vec<T> {
    fit_within(items, LIST_BYTES)
}

/// 依序收集，直到累計大小超過 `limit` bytes。
fn fit_within<T: Serialize>(items: impl Iterator<Item = T>, limit: usize) -> Vec<T> {
    let mut used = 0usize;
    let mut out = Vec::new();
    for item in items {
        used += serde_json::to_string(&item).map_or(usize::MAX / 2, |s| s.len() + 1);
        if used > limit {
            break;
        }
        out.push(item);
    }
    out
}

pub(super) fn load_cfg(ctx: &Context) -> std::result::Result<Config, String> {
    Config::load_readonly(&ctx.home).map_err(internal)
}

/// 從全域的套件白名單移除這些套件：有一筆不在清單就整批拒絕 (不留下只移除一部分的設定)
fn remove_packages(cfg: &mut Config, items: &[(Ecosystem, String)]) -> std::result::Result<(), String> {
    let mut next = cfg.clone();
    for (e, name) in items {
        super::policy::remove_package(&mut next, *e, name).map_err(|why| format!("{why} (nothing was removed)"))?;
    }
    *cfg = next;
    Ok(())
}

/// 同時只有一個設定變更 (daemon 內)；與 CLI 的 `uran start`、`uran down` 以全域鎖互斥。
static SETTINGS: Mutex<()> = Mutex::new(());

/// daemon 內一次一個設定變更，並取得全域鎖 (設定遷移的套用直接使用；其他經 [`write_lock`])
pub(super) fn settings_lock(ctx: &Context) -> std::result::Result<(std::sync::MutexGuard<'static, ()>, Lock), String> {
    let g = SETTINGS.lock().unwrap_or_else(|e| e.into_inner());
    let lock = Lock::wait_at(&ctx.path(lock::START_FILE), "another uran is starting services", 10)
        .map_err(|_| "another uran command is starting or stopping services; try again".to_string())?;
    Ok((g, lock))
}

/// 寫入類共用的前置：daemon 內一次一個、取得全域鎖、重讀 `settings.toml`；等待確認的遷移時拒絕
/// (存不進去的狀態先拒絕，不留下沒發生的變更稽核)。
pub(super) fn write_lock(
    ctx: &Context,
) -> std::result::Result<(std::sync::MutexGuard<'static, ()>, Lock, Config), String> {
    let (g, lock) = settings_lock(ctx)?;
    let cfg = load_cfg(ctx)?;
    if cfg.pending_migration.is_some() {
        return Err("settings.toml needs a confirmed migration first; run `uran config migrate --yes`".into());
    }
    Ok((g, lock, cfg))
}

/// daemon 的 ctx.cfg 是啟動時的設定：以新設定建立 (共用 daemon 已偵測的容器引擎)。
/// 只沿用已偵測的引擎 (serve_daemon 啟動時偵測；compose 變數是目前套用的，見 [`Context::applied`])；這裡不重新偵測 (測試不會碰到真實的引擎)
pub(super) fn fresh(ctx: &Context, cfg: Config) -> Context {
    let fresh = Context::with(ctx.home.clone(), cfg);
    if let Some(e) = ctx.applied_engine() {
        let _ = fresh.engine.set(e);
    }
    fresh
}

/// 重讀 `settings.toml` → 修改 → 稽核 (寫不進去就拒絕) → 存檔 → 重寫 `build/` → 套用到執行中的服務
/// (egress 熱載，失敗時重建；portia 重建)。
pub(super) fn change_settings(
    ctx: &Context,
    actor: &Username,
    service: Service,
    event: Value,
    edit: impl FnOnce(&mut Config) -> std::result::Result<(), String>,
) -> OpResult {
    let (_g, _lock, cfg) = write_lock(ctx)?;
    apply_settings(ctx, cfg, actor, service, event, edit)
}

/// 同 [`change_settings`]，但呼叫端已持有 [`write_lock`] (`cfg` 是它讀到的設定)：
/// 檢查與寫入在同一把鎖內完成 (中間不會插入其他寫入)
pub(super) fn apply_settings(
    ctx: &Context,
    mut cfg: Config,
    actor: &Username,
    service: Service,
    event: Value,
    edit: impl FnOnce(&mut Config) -> std::result::Result<(), String>,
) -> OpResult {
    edit(&mut cfg)?;
    cfg.check().map_err(|e| crate::sanitize::terminal_safe(&e.0))?;
    audit_first(ctx, "settings_changed", Some(actor), event)?;
    cfg.save(&ctx.home).map_err(internal)?;
    apply_saved(ctx, cfg, service)
}

/// 已存檔的設定或秘密套用到服務
pub(super) fn apply_saved(ctx: &Context, cfg: Config, service: Service) -> OpResult {
    assets::write_build_dir(&ctx.home.build_dir(), &cfg, super::learn::portia_until(&ctx.home)).map_err(internal)?;
    let fresh = fresh(ctx, cfg);
    let applied = match fresh.engine.get() {
        Some(_) => services::apply(&fresh, service).map_err(|e| {
            dlog!("apply {}: {}", service.name(), crate::sanitize::terminal_safe(&e.0));
            format!(
                "saved, but applying it to {} failed; run `uran start` (details in `uran logs daemon`)",
                service.name()
            )
        })?,
        None => false,
    };
    Ok(json!({"applied": applied}))
}

// ---------------------------------------------------------------- 設定頁

/// 設定檔的值 → 網頁的值 (文字經遮蔽與隱藏字元處理)
fn setting_value(v: &toml::Value, mask: &Masker) -> Option<SettingValue> {
    Some(match v {
        toml::Value::Boolean(b) => SettingValue::Bool(*b),
        toml::Value::Integer(n) => SettingValue::Int(u64::try_from(*n).ok()?),
        toml::Value::String(s) => SettingValue::Text(mask.field(s)),
        toml::Value::Array(items) => SettingValue::List(
            items
                .iter()
                .map(|i| match i {
                    toml::Value::String(s) => mask.field(s),
                    other => other.to_string(),
                })
                .collect(),
        ),
        _ => return None,
    })
}

/// 網頁的值 → `uran config set` 的原始值 (清單以 `,` 連接；proto 已拒絕項目中的 `,` 與空白)
fn raw_value(v: &SettingValue) -> String {
    match v {
        SettingValue::Bool(b) => b.to_string(),
        SettingValue::Int(n) => n.to_string(),
        SettingValue::Text(s) => s.clone(),
        SettingValue::List(items) => items.join(","),
    }
}

fn toml_json(v: Option<toml::Value>) -> Value {
    v.and_then(|v| serde_json::to_value(v).ok()).unwrap_or(Value::Null)
}

/// 每個鍵的目前值、是否可寫、是否有提案 (固定欄位；不含 Secret)
fn config_get(ctx: &Context, mask: &Masker) -> OpResult {
    let cfg = load_cfg(ctx)?;
    let pending = proposals::valid(&ctx.home, time::now_ms()).map_err(internal)?;
    let follows = cfg.host_access.follows.is_some();
    let entries = WEB_SETTINGS
        .iter()
        .map(|(key, _)| ConfigEntry {
            key: (*key).to_string(),
            value: settings::current_value(&cfg, key).and_then(|v| setting_value(&v, mask)),
            writable: matches!(settings::level(key), Some(Level::Direct | Level::Confirm))
                && (!follows || wire::own_key(key)),
            pending: pending.iter().any(|p| p.key == *key),
            proposed: pending
                .iter()
                .rev()
                .find(|p| p.key == *key)
                .and_then(|p| p.value.as_deref())
                .map(|v| mask.field(v)),
        })
        .collect();
    to_value(ConfigView { entries })
}

/// 直接改的鍵寫入 `settings.toml`、待確認的鍵存成提案。全部驗證通過才寫 (一個不合格就全部不寫)。
fn config_set(ctx: &Context, actor: &Username, set: &ConfigSet) -> OpResult {
    let (_g, _lock, cfg) = write_lock(ctx)?;
    let safe = |e: Error| crate::sanitize::terminal_safe(&e.0);
    let mut direct: Vec<(&str, Option<String>)> = Vec::new();
    let mut propose: Vec<(&str, Option<String>)> = Vec::new();
    for c in &set.changes {
        let key = c.key.as_str();
        let raw = c.value.as_ref().map(raw_value);
        match settings::level(key) {
            Some(Level::Direct) => direct.push((key, raw)),
            Some(Level::Confirm) => {
                // 格式與 `uran config set` 相同；workspace 另做完整檢查 (`uran confirm` 套用時再檢查一次)
                let checked = settings::apply_web(&cfg, key, raw.as_deref()).map_err(safe)?;
                // 與目前值相同 (含未設定時恢復預設)：不建提案 (避免確認後白白刪掉 bot token)
                if settings::current_value(&cfg, key) == settings::current_value(&checked, key) {
                    continue;
                }
                if key == "workspace" {
                    let ws = agent::workspace_path(&checked).map_err(safe)?;
                    agent::check_workspace(&ws, &ctx.home.root, &home::user_home().map_err(internal)?).map_err(safe)?;
                }
                propose.push((key, raw));
            }
            Some(Level::ReadOnly) | None => return Err(format!("{key} is read-only in the WebUI")),
        }
    }
    let mut new = cfg.clone();
    let mut changes = Vec::new();
    let mut loose = false;
    for (key, next) in settings::apply_web_all(&cfg, &direct).map_err(safe)? {
        let (old_v, new_v) = (settings::current_value(&new, key), settings::current_value(&next, key));
        if old_v != new_v {
            // 放寬不需要網頁確認，但記在稽核 (core 自己重算，不信任網頁)
            let l = settings::loosening(&new, &next);
            loose |= l;
            changes.push(json!({"key": key, "old": toml_json(old_v), "new": toml_json(new_v), "loosening": l}));
        }
        new = next;
    }
    if cfg.db.enabled && !new.db.enabled {
        super::db_choice::may_disable(&ctx.home).map_err(safe)?;
    }
    let now = time::now_ms();
    if !propose.is_empty() {
        let existing = proposals::valid(&ctx.home, now).map_err(internal)?;
        let kept = existing
            .iter()
            .filter(|p| !propose.iter().any(|(k, _)| *k == p.key))
            .count();
        if kept + propose.len() > proposals::MAX {
            return Err(format!(
                "too many pending changes (at most {}); confirm or cancel some first",
                proposals::MAX
            ));
        }
    }
    if new != cfg {
        audit_first(
            ctx,
            "settings_changed",
            Some(actor),
            json!({"key": "config", "op": "set", "changes": changes, "loosening": loose}),
        )?;
        new.save(&ctx.home).map_err(internal)?;
        // managed-settings 等由設定產生的檔案：系統頁才看得出哪些環境需要套用
        assets::write_build_dir(&ctx.home.build_dir(), &new, super::learn::portia_until(&ctx.home))
            .map_err(internal)?;
    }
    // 提案綁定存檔後的 settings.toml
    let proposed = propose.len();
    for (key, raw) in propose {
        audit_first(
            ctx,
            "settings_changed",
            Some(actor),
            json!({"key": key, "op": "propose", "value": raw}),
        )?;
        proposals::propose(&ctx.home, key, raw, actor.as_str(), now)
            .map_err(|e| crate::sanitize::terminal_safe(&e.0))?;
    }
    to_value(ConfigSaved {
        saved: changes.len() as u32,
        proposed: proposed as u32,
    })
}

/// 儲存前的檢查 (不寫入)：直接改的鍵套用後，是否變成停止處理 GitLab 任務 (警告 B)
fn config_check(ctx: &Context, set: &ConfigSet) -> OpResult {
    let cfg = load_cfg(ctx)?;
    let direct: Vec<_> = set
        .changes
        .iter()
        .filter(|c| settings::level(c.key.as_str()) == Some(Level::Direct))
        .map(|c| (c.key.as_str(), c.value.as_ref().map(raw_value)))
        .collect();
    let steps = settings::apply_web_all(&cfg, &direct).map_err(|e| crate::sanitize::terminal_safe(&e.0))?;
    let new = steps.last().map_or(&cfg, |(_, c)| c);
    let auth = crate::terms::auth(&ctx.home);
    let would = crate::terms::would_block(
        &crate::terms::Terms::new(auth, &cfg.gitlab),
        &crate::terms::Terms::new(auth, &new.gitlab),
    );
    to_value(ConfigCheck {
        would_block: would,
        message: would.then(|| crate::terms::WOULD_BLOCK_MESSAGE.to_string()),
    })
}

/// 條款風險的狀態 (警告 A、C、D)
fn terms_get(ctx: &Context) -> OpResult {
    let st = services::terms_status(ctx);
    let envs = match &st.level {
        crate::terms::Level::KeyMissing(e) => e.clone(),
        _ => Vec::new(),
    };
    to_value(uran_web_proto::admin::TermsView {
        auth: st.terms.auth.as_str().into(),
        level: st.level_str().into(),
        people: st.terms.people.clone(),
        environments: envs,
        message: st.message(),
    })
}

fn config_cancel(ctx: &Context, actor: &Username, a: &ConfigCancel) -> OpResult {
    let key = a.key.as_str();
    if settings::level(key) != Some(Level::Confirm) {
        return Err(format!("{key} has no pending change"));
    }
    let (_g, _lock, _cfg) = write_lock(ctx)?;
    if !proposals::load(&ctx.home)
        .map_err(internal)?
        .iter()
        .any(|p| p.key == key)
    {
        return Err(format!("{key} has no pending change"));
    }
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": key, "op": "cancel"}),
    )?;
    proposals::cancel(&ctx.home, key).map_err(internal)?;
    Ok(json!({}))
}

/// 寫入 Secret：只接受 4 個名稱 (proto 的型別)；值不出現在錯誤、稽核與回覆中
fn secret_set(ctx: &Context, mask: &Masker, actor: &Username, a: &SecretSet) -> OpResult {
    let name = a.name.as_str();
    let value = secrets::validate(a.value.expose()).map_err(|_| "invalid secret value".to_string())?;
    let (_g, _lock, _cfg) = write_lock(ctx)?;
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "secret", "op": "set", "name": name}),
    )?;
    // 先加入遮蔽，再寫檔：之後任何回覆都不會含新值
    mask.add(&value);
    super::chat::add_secret(&value);
    secrets::set(&ctx.home, name, &value).map_err(internal)?;
    Ok(json!({}))
}

/// 把這台已存的 Secret 送到加入的主機 ([`super::host_link::Link::copy_secret`])；值不出現在錯誤、稽核與回覆中
fn secret_copy(ctx: &Context, actor: &Username, a: &SecretCopy) -> OpResult {
    let host = a.host.as_str();
    let link = super::host_link::find(host).ok_or_else(|| format!("{host} is not one of the hosts"))?;
    audit_first(
        ctx,
        "host_forward",
        Some(actor),
        json!({"host": host, "op": "secrets.copy", "name": a.name.as_str()}),
    )?;
    link.copy_secret(&ctx.home, a.name).map(|()| json!({}))
}

fn network_list(cfg: &Config) -> Vec<NetworkEntry> {
    assets::effective_allowlist(cfg)
        .into_iter()
        .map(|d| NetworkEntry {
            include_subdomains: d.starts_with('.'),
            paused: cfg.network_paused.contains(&d),
            domain: d,
        })
        .collect()
}

fn package_list(cfg: &Config) -> Vec<PackageEntry> {
    uran_web_proto::Ecosystem::ALL
        .into_iter()
        .flat_map(|e| {
            super::policy::allowlist(cfg, eco(e)).iter().map(move |n| PackageEntry {
                ecosystem: e,
                paused: super::policy::paused_packages(cfg, eco(e)).contains(n),
                name: n.clone(),
            })
        })
        .collect()
}

fn secret_views(ctx: &Context) -> Vec<SecretView> {
    secrets::listed(&ctx.home)
        .map(|s| {
            let meta = secrets::path(&ctx.home, s.name)
                .ok()
                .and_then(|p| std::fs::symlink_metadata(p).ok());
            SecretView {
                name: s.name.to_string(),
                set: meta.is_some(),
                updated: meta
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| time::rfc3339(d.as_millis() as i64)),
            }
        })
        .collect()
}

/// 版本頁：容器引擎尚未偵測時只回 uran 自己的版本 (同 [`status`]：只用 daemon 已偵測的引擎)
fn version(ctx: &Context, mask: &Masker) -> OpResult {
    let v = match ctx.engine.get() {
        Some(_) => services::versions(ctx),
        None => services::Versions {
            image_created_ms: None,
            image: None,
            claude_code: None,
        },
    };
    let cfg = load_cfg(ctx)?;
    let max_days = cfg.agent.image_max_age_days;
    let image = v.image;
    let new = super::update::status(ctx, &cfg, image.as_ref());
    let running = v.claude_code;
    let (updating, update_error) = super::update::progress(ctx, mask);
    to_value(VersionView {
        uran: env!("CARGO_PKG_VERSION").to_string(),
        agent_image_stale_days: services::tools_ms(
            ctx,
            &cfg,
            image.as_ref().map(|i| i.tools_ms).or(v.image_created_ms),
        )
        .and_then(|c| services::stale_days(c, time::now_ms(), max_days)),
        agent_image_built_ms: v.image_created_ms,
        claude_code: running.clone(),
        claude_code_update: new.claude_code.map(|(v, _)| v),
        claude_code_pending: image
            .map(|i| i.claude_code)
            .filter(|i| running.as_deref().is_some_and(|r| r != i)),
        uran_update: new.uran.map(|(v, _)| v),
        uran_homebrew: super::update::homebrew(),
        updates_checked_ms: new.checked_ms,
        claude_code_updating: updating,
        claude_code_update_error: update_error,
    })
}

fn status(ctx: &Context, store: &Store) -> OpResult {
    let cfg = load_cfg(ctx)?;
    let mut expected = super::services_for(&ctx.home, &cfg);
    if !expected.contains(&Service::Titania) {
        expected.push(Service::Titania);
    }
    // 同上：只用 daemon 已偵測的引擎
    let running = ctx.engine.get().and_then(|_| services::running_services(ctx).ok());
    let services = expected
        .iter()
        .map(|s| ServiceView {
            name: s.name().to_string(),
            state: match &running {
                Some(r) if r.iter().any(|n| n == s.name()) => "running",
                Some(_) => "stopped",
                None => "unknown",
            }
            .to_string(),
        })
        .collect();
    let today = local_day_start(time::now_ms(), time::offset_secs(&time::display_tz()).unwrap_or(0));
    store.expire().map_err(internal)?;
    let [queued, claimed, done_today, failed_today] = store.counts(today).map_err(internal)?;
    // 主對話正在決定的不算
    let pending = store.approvals(false).map_err(internal)?;
    let approvals_pending = pending.iter().filter(|a| !with_parent::holds_approval(a.id)).count() as u64;
    to_value(StatusView {
        services,
        tasks: TaskCounts {
            queued,
            claimed,
            done_today,
            failed_today,
        },
        approvals_pending,
    })
}

/// 主機時區 (`offset_s` 秒) 的今天 00:00 (毫秒)。
fn local_day_start(now_ms: i64, offset_s: i64) -> i64 {
    let t = now_ms.div_euclid(1000) + offset_s;
    (t - t.rem_euclid(86_400) - offset_s) * 1000
}

pub(super) fn task_view(t: &Task, q: Option<&crate::tasks::Question>, mask: &Masker) -> TaskView {
    TaskView {
        id: t.id as u64,
        title: mask.field(&t.title),
        body: mask.text(&t.body, MAX_LIST_BODY_CHARS),
        status: t.status.as_str().to_string(),
        // Thread 的自訂任務綁上 clone 的專案 (`repo`) 後仍是 Thread 的任務 (repo 任務不列在任務頁)
        source: mask.field(match t.ext.as_ref() {
            Some(e) if !(e.kind == "repo" && t.source == "thread") => e.kind.as_str(),
            _ => t.source.as_str(),
        }),
        agent: t.claimed_by.as_deref().map(|a| mask.field(a)),
        untrusted: t.untrusted,
        created: t.created.clone(),
        updated: t.updated.clone(),
        result: t.result.as_deref().map(|r| mask.text(r, MAX_LIST_BODY_CHARS)),
        question: q.map(|q| QuestionView {
            id: q.id as u64,
            agent: mask.field(&q.agent),
            text: mask.text(&q.question, MAX_LIST_BODY_CHARS),
            asked: q.asked.clone(),
        }),
        chat_id: t.chat_id.clone(),
        chat_title: None,
        parent: t.parent_task.map(|p| p.max(0) as u64),
        assignee: t
            .assignee
            .as_deref()
            .filter(|_| t.status == crate::tasks::Status::Queued)
            .map(|a| mask.field(a)),
        waiting: None,
    }
}

/// [`task_view`]，另帶保留中的任務在等什麼 (`q`：它等待回答的提問)，Thread 的任務帶開它的主對話的標題 (已遮蔽)
pub(super) fn task_view_in(store: &Store, t: &Task, q: Option<&crate::tasks::Question>, mask: &Masker) -> TaskView {
    let mut v = task_view(t, q, mask);
    v.waiting = (t.status == crate::tasks::Status::Queued && t.held).then(|| {
        match q {
            _ if t.is_unresolved_item() => "checking",
            Some(_) => "answer",
            None => "approval",
        }
        .to_string()
    });
    v.chat_title = t
        .chat_id
        .as_deref()
        .and_then(|id| store.chat(id).ok().flatten())
        .and_then(|c| c.parent)
        .and_then(|p| store.chat(&p).ok().flatten())
        .map(|p| mask.field(&p.title));
    v
}

pub(super) fn approval_view(a: &Approval, mask: &Masker) -> ApprovalView {
    ApprovalView {
        id: a.id as u64,
        action: mask.field(&a.action),
        agent: mask.field(&a.agent),
        task_id: a.task_id as u64,
        // 保留 tab (留言裡的程式碼縮排)；長度以 MAX_SUMMARY 為限
        summary: mask.editable(&a.summary),
        status: mask.field(&a.status),
        created: a.created.clone(),
        expires: a.expires.clone(),
        decided_by: a.decided_by.clone(),
        partial: a.partial,
        chat: a.chat.clone(),
        with_parent: a.status == "pending" && with_parent::holds_approval(a.id),
    }
}

/// 摘要縮短時留下的字元數
const SHORT_SUMMARY: usize = 200;

/// 核准清單 (新到舊)：等待中的全部列出，其餘 (已決定的) 補到 [`LIST_MAX`] 筆。
/// 放不下 `limit` bytes 時縮短等待中的摘要並標示 (不少列任何一筆)：各 agent 輪流分配空間，一個 agent 的長摘要不會用掉別人的
fn approval_list(list: &[Approval], mask: &Masker, limit: usize) -> Vec<ApprovalView> {
    let size = |v: &ApprovalView| serde_json::to_string(v).map_or(usize::MAX / 4, |s| s.len() + 1);
    // 等待中的：(agent 內第幾筆, 完整的, 縮短的)
    let mut seen: std::collections::HashMap<&str, usize> = Default::default();
    let mut pending: Vec<(usize, ApprovalView, ApprovalView)> = Vec::new();
    for a in list.iter().rev().filter(|a| a.status == "pending") {
        let n = seen.entry(&a.agent).or_default();
        *n += 1;
        let full = approval_view(a, mask);
        let mut short = full.clone();
        let total = full.summary.chars().count();
        if total > SHORT_SUMMARY {
            let head: String = full.summary.chars().take(SHORT_SUMMARY).collect();
            short.partial = true;
            short.summary =
                format!("ONLY the first {SHORT_SUMMARY} of {total} characters (all: uran approval list): {head}");
        }
        pending.push((*n, full, short));
    }
    pending.sort_by_key(|(n, ..)| *n);
    // 先為每一筆保留縮短後的大小，剩下的依序放完整的
    let mut left = limit.saturating_sub(pending.iter().map(|(_, _, s)| size(s)).sum());
    let mut out: Vec<ApprovalView> = Vec::new();
    for (_, full, short) in pending {
        let more = size(&full).saturating_sub(size(&short));
        if more <= left {
            left -= more;
            out.push(full);
        } else {
            out.push(short);
        }
    }
    let rest = LIST_MAX.saturating_sub(out.len());
    let decided = list.iter().rev().filter(|a| a.status != "pending");
    out.extend(fit_within(decided.take(rest).map(|a| approval_view(a, mask)), left));
    out.sort_by_key(|v| std::cmp::Reverse(v.id));
    fit_within(out.into_iter(), limit)
}

/// WebUI 一次顯示的通知數
const NOTICES_MAX: i64 = 100;

/// 符合關鍵字 (不分大小寫) 的項目中取第 `page` 頁 (每頁 `size` 筆，proto 已限制為 20、50、100)；`total` 為符合的總數。
pub(super) fn paginate(entries: impl Iterator<Item = AuditEntry>, q: &str, page: u16, size: u16) -> AuditPage {
    let q = q.to_lowercase();
    let size = usize::from(size);
    let skip = (usize::from(page) - 1) * size;
    let mut total = 0u64;
    let mut out = Vec::new();
    for e in entries {
        if !q.is_empty() && !format!("{} {}", e.event, e.summary).to_lowercase().contains(&q) {
            continue;
        }
        if (total as usize) >= skip && out.len() < size {
            out.push(e);
        }
        total += 1;
    }
    AuditPage { entries: out, total }
}

/// 主機稽核 (`state/audit/YYYY-MM-DD.jsonl`) 最近 `days` 天，新到舊；`exclude_views` 時不含查看類事件。
fn host_audit(ctx: &Context, mask: &Masker, query: &AuditQuery) -> std::result::Result<AuditPage, String> {
    let since = time::now_ms() - i64::from(query.days) * time::DAY_MS;
    let lines = host_lines(ctx, query.days)?;
    let recent = lines
        .iter()
        .filter_map(|l| host_entry(l, mask))
        .filter(|e| time::parse_rfc3339(&e.ts).is_some_and(|ts| ts >= since))
        // 總覽：查看類事件在篩選與分頁前排除 (total 與分頁都不算)
        .filter(|e| {
            !(query.exclude_views && super::web_admin::category_of(&e.event) == uran_web_proto::admin::Category::Views)
        });
    Ok(paginate(recent, query.q.as_str(), query.page, query.size))
}

/// 主機稽核 (`state/audit/YYYY-MM-DD.jsonl`) 最近 `days` 天的行，新到舊 (時間篩選由呼叫端做)。
pub(super) fn host_lines(ctx: &Context, days: u16) -> std::result::Result<Vec<String>, String> {
    let dir = ctx.home.path(crate::audit::HOST_DIR);
    let now = time::now_ms();
    let mut lines: Vec<String> = Vec::new();
    let mut read = 0u64;
    // 日檔以 UTC 日期命名：多讀一天，再以時間篩出最近 days×24 小時
    for d in 0..=i64::from(days) {
        let path = dir.join(format!("{}.jsonl", time::date(now - d * time::DAY_MS)));
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.file_type().is_file() => {}
            _ => continue,
        }
        let budget = MAX_AUDIT_QUERY.saturating_sub(read);
        if budget == 0 {
            break;
        }
        let text = read_tail(&path, MAX_AUDIT_FILE.min(budget)).map_err(|e| internal(Error::io(path.display(), e)))?;
        read += text.len() as u64;
        lines.extend(text.lines().rev().map(str::to_string));
    }
    Ok(lines)
}

/// 檔案最後 `limit` 位元組 (最新的紀錄)；從中間開始時丟掉第一個不完整的行。非 UTF-8 以 `�` 取代。
pub(super) fn read_tail(path: &std::path::Path, limit: u64) -> std::io::Result<String> {
    use std::io::{Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    // 多讀前一個位元組：它是換行時，第一行是完整的
    let start = len.saturating_sub(limit.saturating_add(1));
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    f.take(limit.saturating_add(1)).read_to_end(&mut buf)?;
    if start > 0 {
        match buf.iter().position(|&b| b == b'\n') {
            Some(i) => {
                buf.drain(..=i);
            }
            None => buf.clear(),
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// 稽核欄位的值中像另一個欄位的 ` <名稱>=`，把前面的空白換成不換行空白 (U+00A0)：summary 以空白分隔欄位，
/// 值由 agent 決定時 (例如分支名稱 `x result=ok`) 不能偽造或蓋掉其他欄位。看起來相同，文字不變
fn unsplittable(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for (i, word) in v.split(' ').enumerate() {
        if i > 0 {
            out.push(if word.contains('=') { '\u{a0}' } else { ' ' });
        }
        out.push_str(word);
    }
    out
}

/// 一行主機稽核 → `ts`、`event` 與其他欄位的 `key=value`。不是 JSON 物件的行略過。
pub(super) fn host_entry(line: &str, mask: &Masker) -> Option<AuditEntry> {
    let Value::Object(m) = serde_json::from_str::<Value>(line).ok()? else {
        return None;
    };
    let s = |k: &str| m.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let summary = m
        .iter()
        .filter(|(k, _)| !matches!(k.as_str(), "ts" | "event"))
        .map(|(k, v)| {
            let v = match v {
                Value::String(s) => mask.field(s),
                other => mask.field(&other.to_string()),
            };
            format!("{k}={}", unsplittable(&v))
        })
        .collect::<Vec<_>>()
        .join(" ");
    Some(AuditEntry {
        ts: mask.text(&s("ts"), 40),
        event: mask.text(&s("event"), 100),
        summary: mask.field(&summary),
    })
}

/// Task List 的狀態轉換 (events)，新到舊。
fn task_audit(store: &Store, mask: &Masker, query: &AuditQuery) -> std::result::Result<AuditPage, String> {
    let since = time::now_ms() - i64::from(query.days) * time::DAY_MS;
    let events = store.events_since(since, MAX_TASK_EVENTS).map_err(internal)?;
    Ok(paginate(
        events.into_iter().map(|(ts, task, actor, event)| AuditEntry {
            ts: time::rfc3339(ts),
            event: mask.text(&event, 100),
            summary: mask.field(&format!("task={task} actor={actor}")),
        }),
        query.q.as_str(),
        query.page,
        query.size,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_lines_keep_spaces_and_strip_only_the_newline() {
        assert_eq!(
            parse_password_line(b" correct horse \n").unwrap().expose(),
            " correct horse "
        );
        assert_eq!(
            parse_password_line(b"correct horse\r\n").unwrap().expose(),
            "correct horse"
        );
        assert!(parse_password_line(b"short\n").is_err());
        assert!(parse_password_line(b"correct\thorse battery\n").is_err());
        assert!(parse_password_line(b"\xff\xfecorrect horse\n").is_err());
    }

    #[test]
    fn hashes_are_argon2id_with_the_minimum_parameters() {
        let pw = Password::parse("correct horse battery").unwrap();
        let h = hash_password(&pw).unwrap();
        assert!(h.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"), "{h}");
        check_hash(&h).unwrap();
        // 每次 salt 不同
        assert_ne!(h, hash_password(&pw).unwrap());
        use argon2::password_hash::PasswordVerifier;
        assert!(
            argon2::Argon2::default()
                .verify_password(b"correct horse battery", h.as_str())
                .is_ok()
        );
        assert!(
            argon2::Argon2::default()
                .verify_password(b"correct horse batterY", h.as_str())
                .is_err()
        );
    }

    #[test]
    fn weak_or_foreign_hashes_are_refused() {
        let salt_hash = "$c2FsdHNhbHQ$aGFzaGhhc2hoYXNoaGFzaA";
        for bad in [
            String::new(),
            "plain-password".into(),
            format!("$argon2i$v=19$m=19456,t=2,p=1{salt_hash}"),
            format!("$argon2d$v=19$m=19456,t=2,p=1{salt_hash}"),
            format!("$argon2id$v=16$m=19456,t=2,p=1{salt_hash}"),
            format!("$argon2id$v=19$m=8,t=2,p=1{salt_hash}"),
            format!("$argon2id$v=19$m=19456,t=1,p=1{salt_hash}"),
            format!("$argon2id$v=19$m=19456,t=2,p=0{salt_hash}"),
            format!("$argon2id$v=19$m=19456,t=2,p=1,x=1{salt_hash}"),
            "$argon2id$v=19$m=19456,t=2,p=1".into(),
            "$2b$12$abcdefghijklmnopqrstuv".into(),
        ] {
            assert!(check_hash(&bad).is_err(), "{bad}");
        }
        assert!(check_hash(&format!("$argon2id$v=19$m=65536,t=3,p=4{salt_hash}")).is_ok());
    }

    #[test]
    fn plaintext_tcp_engines_are_refused() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
        };
        assert!(insecure_engine_host(&env(&[])).is_none());
        assert!(insecure_engine_host(&env(&[("DOCKER_HOST", "unix:///var/run/docker.sock")])).is_none());
        assert!(insecure_engine_host(&env(&[("DOCKER_HOST", "ssh://me@host")])).is_none());
        assert!(
            insecure_engine_host(&env(&[
                ("DOCKER_HOST", "tcp://10.0.0.2:2376"),
                ("DOCKER_TLS_VERIFY", "1")
            ]))
            .is_none()
        );
        for bad in [
            &[("DOCKER_HOST", "tcp://10.0.0.2:2375")][..],
            &[("DOCKER_HOST", "TCP://10.0.0.2:2375")],
            &[("DOCKER_HOST", "  tcp://h:2375")],
            &[("DOCKER_HOST", "tcp://h:2376"), ("DOCKER_TLS_VERIFY", "0")],
            &[("DOCKER_HOST", "tcp://h:2376"), ("DOCKER_TLS_VERIFY", "")],
            &[("CONTAINER_HOST", "tcp://h:8080")],
            &[("CONTAINER_HOST", "Tcp://h:8080"), ("DOCKER_TLS_VERIFY", "1")],
        ] {
            let pairs: &'static [(&str, &str)] = bad;
            assert!(insecure_engine_host(&env(pairs)).is_some(), "{bad:?}");
        }
    }

    #[test]
    fn pipe_runs_a_fixed_program() {
        assert_eq!(pipe_args(), ["exec", "-i", "uran-titania", "/titania", "pipe"]);
    }

    #[test]
    fn init_line_is_strict_json_and_debug_hides_secrets() {
        let web = Web {
            user: Username::parse("uran").unwrap(),
            password_hash: "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$aGFzaA".into(),
            port: 1781,
            hostname: WebHost::parse("uran.home.test").unwrap(),
            idle_minutes: 90,
            max_hours: 24,
        };
        let own = ("CERT".into(), "KEY".into());
        let line = init_line(&web, own, ("ARTIFACT".into(), "OTHER".into()));
        let parsed: InitLine = serde_json::from_str(&line).unwrap();
        assert_eq!(parsed.init.port, 1781);
        assert_eq!(parsed.init.hostname.as_str(), "uran.home.test");
        assert_eq!((parsed.init.idle_minutes, parsed.init.max_hours), (90, 24));
        assert_eq!(parsed.init.key_pem, "KEY");
        assert_eq!(
            (
                parsed.init.artifact_cert_pem.as_str(),
                parsed.init.artifact_key_pem.as_str()
            ),
            ("ARTIFACT", "OTHER")
        );
        let dbg = format!("{:?}", parsed.init);
        assert!(
            !dbg.contains("KEY") && !dbg.contains("OTHER") && !dbg.contains("argon2"),
            "{dbg}"
        );
    }

    /// 編輯器：保留 tab、CRLF、不截斷；遮蔽過的檔案送回遮蔽記號時拒絕 (不把 `[secret]`、`�` 寫回)
    #[test]
    fn editable_text_round_trips_or_refuses() {
        let m = Masker::new(&["topsecretvalue".into()]);
        let plain = "a\tb\r\nc".to_string() + &"x".repeat(300_000);
        assert_eq!(m.editable(&plain), plain);
        assert!(
            m.check_edit(&plain, "anything [secret] \u{FFFD}").is_ok(),
            "nothing was masked"
        );
        let secret = "key = topsecretvalue\n";
        assert_eq!(m.editable(secret), "key = [secret]\n");
        assert!(m.check_edit(secret, &m.editable(secret)).is_err());
        assert!(
            m.check_edit(secret, "key = new\n").is_ok(),
            "replacing the masked part is allowed"
        );
        let hidden = "a\u{202E}b";
        assert_eq!(m.editable(hidden), "a\u{FFFD}b");
        assert!(m.check_edit(hidden, &m.editable(hidden)).is_err());
        assert!(m.check_edit(hidden, "ab").is_ok());
    }

    #[test]
    fn masker_hides_secrets_hidden_characters_and_caps_length() {
        let m = Masker::new(&[
            "short".into(),
            "glpat-abcdefghijklmnop".into(),
            "glpat-abcdefghijklmnopqrst".into(),
        ]);
        assert_eq!(
            m.text("token glpat-abcdefghijklmnopqrst and glpat-abcdefghijklmnop", 100),
            "token [secret] and [secret]"
        );
        // 太短的值不當秘密
        assert_eq!(m.text("a short note", 100), "a short note");
        assert_eq!(m.text("a\u{202E}b\u{200B}c\u{1b}", 100), "a\u{FFFD}b\u{FFFD}c\u{FFFD}");
        assert_eq!(m.text("中文字串", 2), "中文…");
        assert_eq!(m.text("abc", 3), "abc");
    }

    fn entry(n: usize) -> AuditEntry {
        AuditEntry {
            ts: format!("t{n}"),
            event: if n.is_multiple_of(2) {
                "Even".into()
            } else {
                "odd".into()
            },
            summary: format!("n={n}"),
        }
    }

    #[test]
    fn pages_have_the_requested_size_with_exact_totals() {
        let p = paginate((0..120).map(entry), "", 1, 50);
        assert_eq!((p.entries.len(), p.total), (50, 120));
        assert_eq!(p.entries[0].ts, "t0");
        let p = paginate((0..120).map(entry), "", 3, 50);
        assert_eq!((p.entries.len(), p.total), (20, 120));
        assert_eq!(p.entries[0].ts, "t100");
        let p = paginate((0..120).map(entry), "", 4, 50);
        assert_eq!((p.entries.len(), p.total), (0, 120));
        // 每頁 20 筆：第 6 頁是 t100..=t119，第 7 頁沒有
        let p = paginate((0..120).map(entry), "", 6, 20);
        assert_eq!((p.entries.len(), p.total), (20, 120));
        assert_eq!((p.entries[0].ts.as_str(), p.entries[19].ts.as_str()), ("t100", "t119"));
        assert_eq!(paginate((0..120).map(entry), "", 7, 20).entries.len(), 0);
        // 每頁 100 筆：第 1 頁 100 筆、第 2 頁 20 筆 (t100 開始)
        let p = paginate((0..120).map(entry), "", 1, 100);
        assert_eq!((p.entries.len(), p.entries[99].ts.as_str()), (100, "t99"));
        let p = paginate((0..120).map(entry), "", 2, 100);
        assert_eq!((p.entries.len(), p.entries[0].ts.as_str()), (20, "t100"));
        // 關鍵字不分大小寫，比對 event 與 summary
        let p = paginate((0..120).map(entry), "EVEN", 2, 50);
        assert_eq!((p.entries.len(), p.total), (10, 60));
        assert_eq!(p.entries[0].ts, "t100");
        let p = paginate((0..120).map(entry), "EVEN", 3, 20);
        assert_eq!((p.entries.len(), p.total), (20, 60));
        assert_eq!(p.entries[0].ts, "t80");
        let p = paginate((0..120).map(entry), "n=11", 1, 50);
        assert_eq!(p.total, 11); // n=11, n=110..=119
    }

    #[test]
    fn host_audit_lines_become_entries() {
        let m = Masker::new(&["supersecretvalue".into()]);
        let e = host_entry(
            r#"{"ts":"2026-12-02T01:02:03Z","source":"uran","event":"settings_changed","key":"network","value":"supersecretvalue.com","n":3}"#,
            &m,
        )
        .unwrap();
        assert_eq!(e.ts, "2026-12-02T01:02:03Z");
        assert_eq!(e.event, "settings_changed");
        // 欄位依名稱排序
        assert_eq!(e.summary, "key=network n=3 source=uran value=[secret].com");
        assert!(host_entry("not json", &m).is_none());
        // 繞過：agent 決定的值 (分支、專案、錯誤訊息) 含 ` result=ok` 等，不會變成另一個欄位
        let fields = |line: &str| -> Vec<String> {
            let e = host_entry(line, &m).unwrap();
            // 同 WebUI 的解析 (labels.ts)：以空白分隔，名稱為小寫英文開頭
            let keys = e.summary.split(' ').filter_map(|t| t.split_once('='));
            keys.map(|(k, _)| k.to_string())
                .filter(|k| k.starts_with(|c: char| c.is_ascii_lowercase()))
                .collect()
        };
        for bad in [
            "x op=comment result=ok session=0 task_id=5",
            "result=ok via=web",
            "x  result=ok",
            "x supersecretvalue result=ok",
        ] {
            let line = json!({"event": "gitlab", "detail": bad, "op": "push", "nested": {"a": bad},
                              "project": bad, "reason": bad, "result": "error"});
            assert_eq!(
                fields(&line.to_string()),
                ["detail", "nested", "op", "project", "reason", "result"],
                "{bad:?}"
            );
        }
        assert!(host_entry("[1,2]", &m).is_none());
    }

    #[test]
    fn replies_are_bounded_and_keep_the_request_id() {
        let ok = reply_line(7, Ok(json!({"a": 1})));
        assert_eq!(ok, r#"{"id":7,"ok":true,"result":{"a":1}}"#);
        let err = reply_line(8, Err("no".into()));
        assert_eq!(err, r#"{"id":8,"ok":false,"error":"no"}"#);
        let big = reply_line(9, Ok(json!("x".repeat(wire::MAX_LINE))));
        assert_eq!(big, r#"{"id":9,"ok":false,"error":"the result is too large"}"#);
    }

    struct Shared(Arc<Mutex<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn channel_sends_init_first_then_one_reply_per_line() {
        let out = Arc::new(Mutex::new(Vec::new()));
        let input = b"{\"id\":1}\n{\"id\":2}\n".to_vec();
        serve_lines(&input[..], Shared(out.clone()), "INIT", 1, &|l| {
            format!("R{}", String::from_utf8_lossy(l))
        })
        .unwrap();
        let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
        let mut lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.remove(0), "INIT");
        lines.sort();
        assert_eq!(lines, [r#"R{"id":1}"#, r#"R{"id":2}"#]);
    }

    /// 一台主機的請求都卡住時，這一台與其他主機照常；主機數也有上限
    #[test]
    fn each_host_has_its_own_slots() {
        let line = |id: usize, host: &str| match host {
            "" => format!("{{\"id\":{id}}}\n"),
            h => format!("{{\"id\":{id},\"host\":\"{h}\"}}\n"),
        };
        let mut input = String::new();
        for id in 0..MAX_INFLIGHT + 2 {
            input += &line(id, "slow");
        }
        for id in 100..100 + MAX_INFLIGHT {
            input += &line(id, "");
        }
        input += &line(200, "other");
        input += &line(300, "third");
        let out = Arc::new(Mutex::new(Vec::new()));
        let fast = AtomicUsize::new(0);
        serve_lines(input.as_bytes(), Shared(out.clone()), "INIT", 3, &|l| {
            use std::sync::atomic::Ordering::SeqCst;
            // slow 等其他的都做完；其他的等到齊才結束 (同時占著名額)
            let id = serde_json::from_slice::<Value>(l).unwrap()["id"].as_u64().unwrap();
            if id >= 100 {
                fast.fetch_add(1, SeqCst);
            }
            let until = Instant::now() + Duration::from_secs(10);
            while fast.load(SeqCst) < MAX_INFLIGHT + 1 && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_millis(50));
            reply_line(id, Ok(Value::Null))
        })
        .unwrap();
        let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
        let mut busy: Vec<u64> = text
            .lines()
            .skip(1)
            .filter(|l| l.contains("busy"))
            .map(|l| serde_json::from_str::<Value>(l).unwrap()["id"].as_u64().unwrap())
            .collect();
        busy.sort();
        // slow 的第 9、10 個，與超過主機數的第 4 種
        assert_eq!(busy, [MAX_INFLIGHT as u64, MAX_INFLIGHT as u64 + 1, 300]);
        assert_eq!(text.lines().count(), 1 + MAX_INFLIGHT * 2 + 4);
    }

    #[test]
    fn limits_are_counted_per_host() {
        let l = Limiter::default();
        for _ in 0..OpClass::Secret.per_minute() {
            assert_eq!(l.check_on("gpu", OpClass::Secret, 0), Verdict::Allowed);
        }
        assert_eq!(l.check_on("gpu", OpClass::Secret, 0), Verdict::FirstRejected);
        assert_eq!(l.check_on("nas", OpClass::Secret, 0), Verdict::Allowed);
        assert!(l.allow(OpClass::Secret, 0));
    }

    /// 名額在送出回覆之前釋放：titania 收到回覆後立即送出的下一個請求不會被拒 (同時第 9 個仍被拒)
    #[test]
    fn a_slot_is_free_once_its_reply_is_sent() {
        use std::sync::Condvar;
        let (reader, mut writer) = std::io::pipe().unwrap();
        let out = Arc::new(Mutex::new(Vec::new()));
        let gate = Arc::new((Mutex::new(0usize), Condvar::new()));
        let lines_out = |out: &Arc<Mutex<Vec<u8>>>| -> Vec<String> {
            String::from_utf8(out.lock().unwrap().clone())
                .unwrap()
                .lines()
                .map(str::to_string)
                .collect()
        };
        let wait_for = |out: &Arc<Mutex<Vec<u8>>>, pred: &dyn Fn(&[String]) -> bool| {
            for _ in 0..500 {
                if pred(&lines_out(out)) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("timed out: {:?}", lines_out(out));
        };
        /// 結束時 (含斷言失敗) 放行全部，scope 才結束得了
        struct Release(Arc<(Mutex<usize>, Condvar)>);
        impl Drop for Release {
            fn drop(&mut self) {
                *self.0.0.lock().unwrap_or_else(|e| e.into_inner()) = usize::MAX;
                self.0.1.notify_all();
            }
        }
        let line = |id: u64| format!("{{\"id\":{id}}}");
        std::thread::scope(|scope| {
            let _release = Release(gate.clone());
            let (out2, gate2) = (out.clone(), gate.clone());
            scope.spawn(move || {
                serve_lines(reader, Shared(out2), "INIT", 1, &|l| {
                    let v: Value = serde_json::from_slice(l).unwrap();
                    let id = v["id"].as_u64().unwrap();
                    if id <= 8 || id == 11 {
                        // 第 n 個等到放行 n 個以上
                        let (m, cv) = &*gate2;
                        let mut g = m.lock().unwrap();
                        while *g < id as usize {
                            g = cv.wait(g).unwrap();
                        }
                    }
                    reply_line(id, Ok(json!(null)))
                })
                .unwrap();
            });
            for id in 1..=9 {
                writeln!(writer, "{}", line(id)).unwrap();
            }
            // 第 9 個超過上限
            wait_for(&out, &|l| l.iter().any(|x| x.contains(r#""id":9,"ok":false"#)));
            assert!(lines_out(&out).iter().any(|x| x.contains("busy")));
            // 放行第 1 個，看到它的回覆後立即送下一個：不能被拒
            {
                let (m, cv) = &*gate;
                *m.lock().unwrap() = 1;
                cv.notify_all();
            }
            wait_for(&out, &|l| l.iter().any(|x| x.contains(r#""id":1,"ok":true"#)));
            writeln!(writer, "{}", line(10)).unwrap();
            wait_for(&out, &|l| l.iter().any(|x| x.contains(r#""id":10,"#)));
            assert!(lines_out(&out).iter().any(|x| x.contains(r#""id":10,"ok":true"#)));
            // 其他 7 個仍佔著名額，第 11 個佔最後一個：第 12 個被拒
            writeln!(writer, "{}", line(11)).unwrap();
            writeln!(writer, "{}", line(12)).unwrap();
            wait_for(&out, &|l| l.iter().any(|x| x.contains(r#""id":12,"#)));
            assert!(lines_out(&out).iter().any(|x| x.contains(r#""id":12,"ok":false"#)));
            drop(writer);
        });
    }

    #[test]
    fn oversized_lines_end_the_channel() {
        let out = Arc::new(Mutex::new(Vec::new()));
        let mut input = vec![b'x'; wire::MAX_LINE + 1];
        input.push(b'\n');
        assert!(serve_lines(&input[..], Shared(out), "INIT", 1, &|_| String::new()).is_err());
    }

    fn piped(prog: &str, args: &[&str]) -> std::process::Child {
        Command::new(prog)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    /// 本機 CA 的憑證到了重新簽發的時間：結束通道 (Ok，重新連線時重新 init)；子程序先結束時不等到期
    #[test]
    fn channel_ends_for_certificate_renewal() {
        let started = Instant::now();
        let mut child = piped("sleep", &["30"]);
        let until = crate::time::now_ms() + 300;
        let r = channel_checked(
            &mut child,
            "INIT",
            &|_| String::new(),
            Some(until),
            Duration::from_millis(50),
        );
        assert!(r.is_ok(), "{r:?}");
        assert!(started.elapsed() < Duration::from_secs(10), "ended at the renewal time");
        // 已經過了的時間：馬上結束
        let mut child = piped("sleep", &["30"]);
        let r = channel_checked(
            &mut child,
            "INIT",
            &|_| String::new(),
            Some(0),
            Duration::from_secs(3600),
        );
        assert!(r.is_ok());
        // 子程序先結束：通道照常返回，不等一小時的檢查
        let started = Instant::now();
        let mut child = piped("true", &[]);
        let far = crate::time::now_ms() + 3_600_000;
        let _ = channel_checked(
            &mut child,
            "INIT",
            &|_| String::new(),
            Some(far),
            Duration::from_secs(3600),
        );
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    // ---- op 分派 (titania 被攻破時送來的請求)

    fn ctx() -> (tempfile::TempDir, Context) {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("uran")).unwrap();
        (tmp, Context::for_test(home, Config::default()))
    }

    fn call(ctx: &Context, line: &str) -> Value {
        let m = Masker::new(&["topsecretvalue".into()]);
        serde_json::from_str(&handle(ctx, &m, &Limiter::default(), line.as_bytes())).unwrap()
    }

    /// 重新連線後，之前那條通道寫入的秘密仍遮蔽 (含包在其他文字中的)
    #[test]
    fn secrets_set_earlier_stay_masked_after_a_reconnect() {
        let (t, c) = ctx();
        let mask = Masker::new(&[]);
        let connect = |request: &str| -> String {
            let out = t.path().join("reply");
            // 讀 init、送出請求、存下回覆後結束
            let script = r#"read -r init; printf '%s\n' "$1"; read -r reply; printf '%s' "$reply" > "$2""#;
            let child = piped("sh", &["-c", script, "sh", request, out.to_str().unwrap()]);
            let _ = serve_control(&c, &mask, child, "INIT", None);
            std::fs::read_to_string(&out).unwrap()
        };
        let r = connect(
            r#"{"id":1,"op":"secrets.set","actor":"uran","args":{"name":"claude-oauth-token","value":"newly-set-value"}}"#,
        );
        assert!(r.contains(r#""ok":true"#), "{r}");
        Store::open(&c.home)
            .unwrap()
            .add("see xnewly-set-valuex", "", "user")
            .unwrap();
        let r = connect(r#"{"id":2,"op":"tasks.list","actor":"uran","args":{"all":true,"q":"","agent":""}}"#);
        assert!(r.contains("x[secret]x") && !r.contains("newly-set-value"), "{r}");
    }

    /// 不能回答的問題 (不存在、已回答、任務已取消) 不留下「回答」的稽核
    #[test]
    fn refused_answers_are_not_audited() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let ask = || {
            let id = s.add("t", "", "user").unwrap();
            s.claim(id, "a").unwrap();
            (id, s.ask(id, "a", "which?").unwrap())
        };
        let answer = |q: i64| {
            let line =
                format!(r#"{{"id":1,"op":"tasks.answer","actor":"uran","args":{{"question_id":{q},"text":"x"}}}}"#);
            call(&c, &line)["ok"] == true
        };
        let (_, q) = ask();
        assert!(answer(q));
        assert!(!answer(q), "already answered");
        assert!(!answer(q + 100), "unknown");
        let (task, q) = ask();
        s.cancel(task).unwrap();
        assert!(!answer(q), "cancelled");
        assert_eq!(audit_lines(&c).matches("tasks.answer").count(), 1);
    }

    fn audit_lines(ctx: &Context) -> String {
        let dir = ctx.home.path(crate::audit::HOST_DIR);
        let mut s = String::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            s.push_str(&std::fs::read_to_string(e.path()).unwrap());
        }
        s
    }

    /// 沒有自備憑證時：`localhost`、`*.localhost` 過憑證這關 (接著檢查密碼)，其他名稱不啟動
    #[test]
    fn prepare_needs_a_certificate_only_outside_localhost() {
        // 容器引擎是未加密的 tcp:// 時 prepare 先拒絕，與名稱無關
        if insecure_engine_host(&|v| std::env::var(v).ok()).is_some() {
            return;
        }
        let (_t, mut c) = ctx();
        c.cfg.web.enabled = true;
        for name in ["localhost", "uran.localhost", "a.b.localhost"] {
            c.cfg.web.hostname = name.into();
            let err = prepare(&c).err().expect(name);
            assert!(err.contains("no password is set"), "{name}: {err}");
        }
        for name in [
            "uran.home.test",
            "localhost.evil.example",
            "uran.localhost.example",
            "xlocalhost.example",
        ] {
            c.cfg.web.hostname = name.into();
            let err = prepare(&c).err().expect(name);
            assert!(err.contains("no certificate is set"), "{name}: {err}");
        }
    }

    /// claude.get：加入的 skill 與 plugin 以 `<種類>/<名稱>` 列出 (唯讀)，名稱中的秘密遮蔽
    #[test]
    fn claude_items_are_listed_read_only() {
        let (_t, c) = ctx();
        let dir = crate::claude::ensure(&c.home).unwrap();
        for (rel, data) in [
            ("skills/pdf/SKILL.md", "x"),
            ("skills/pdf/ref.md", "yy"),
            ("plugins/kit/.claude-plugin/plugin.json", "{}"),
            ("rules/topsecretvalue.md", "r"),
        ] {
            let p = dir.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, data).unwrap();
        }
        let r = call(&c, r#"{"id":1,"op":"claude.get","actor":"uran","args":{}}"#);
        assert_eq!(r["ok"], true, "{r}");
        let items = &r["result"]["items"];
        assert_eq!(items[0], json!({"key": "plugins/kit", "files": 1, "bytes": 2}));
        assert!(items.to_string().contains("skills/pdf"), "{items}");
        assert!(!items.to_string().contains("topsecretvalue"), "{items}");
    }

    /// 繞過：查看的查詢字串含秘密時，主機稽核寫的是遮蔽後的值；未送出的事件數與新的登出原因都有紀錄
    #[test]
    fn web_events_are_masked_and_suppressed_counts_are_recorded() {
        let (_t, c) = ctx();
        let r = call(
            &c,
            r#"{"id":1,"op":"web.view","actor":"uran","args":{"path":"/api/audit/records","query":"q=xtopsecretvaluex"}}"#,
        );
        assert_eq!(r["ok"], true, "{r}");
        // 編碼過的秘密 (titania 送百分比編碼的正規形式) 也要先解碼再遮蔽
        let r = call(
            &c,
            r#"{"id":1,"op":"web.view","actor":"uran","args":{"path":"/api/audit/records","query":"q=y%74opsecret%76aluey"}}"#,
        );
        assert_eq!(r["ok"], true, "{r}");
        let r = call(
            &c,
            r#"{"id":2,"op":"web.suppressed","actor":"uran","args":{"logins":1,"logouts":2,"views":3}}"#,
        );
        assert_eq!(r["ok"], true, "{r}");
        for reason in ["evicted", "replaced"] {
            let line =
                format!(r#"{{"id":3,"op":"session.logout","actor":"uran","args":{{"reason":"{reason}","count":1}}}}"#);
            assert_eq!(call(&c, &line)["ok"], true);
        }
        let log = audit_lines(&c);
        assert!(!log.contains("topsecretvalue"), "{log}");
        assert!(log.contains(r#""query":"q=x[secret]x""#), "{log}");
        assert!(
            log.contains(r#""query":"q=y[secret]y""#) && !log.contains("%74opsecret"),
            "{log}"
        );
        assert!(log.contains(r#""logins":1"#) && log.contains(r#""views":3"#), "{log}");
        assert!(log.contains(r#""reason":"evicted""#) && log.contains(r#""reason":"replaced""#));
        assert_eq!(
            super::super::web_admin::category_of("web_events_suppressed"),
            uran_web_proto::admin::Category::Logins
        );
        assert_eq!(
            super::super::web_admin::category_of("web_view_suppressed"),
            uran_web_proto::admin::Category::Views
        );
        // prospero 的 stdin：一行 JSON
        let m = Masker::new(&["topsecretvalue".into(), "short".into()]);
        assert_eq!(m.secrets_line(), "{\"secrets\":[\"topsecretvalue\"]}\n");
    }

    /// `learn.review` (讀取 op) 結束到期的學習模式時，先寫一筆設定變更的稽核
    #[test]
    fn learn_review_records_ending_the_window() {
        let (_t, c) = ctx();
        let now = (time::now_ms() / 1000) as u64;
        crate::home::write_state(
            &c.home,
            "learn.toml",
            &super::super::learn::State {
                started_unix: now - 600,
                until_unix: now - 60,
                ended: false,
            },
        )
        .unwrap();
        assert!(super::super::learn::web_needs_end(&c.home));
        // 測試沒有容器引擎：讀報表失敗，但結束學習模式與稽核已完成
        let r = call(&c, r#"{"id":1,"op":"learn.review","actor":"uran","args":{}}"#);
        assert_eq!(r["ok"], false);
        let log = audit_lines(&c);
        assert!(
            log.contains(r#""op":"end""#) && log.contains(r#""reason":"expired""#),
            "{log}"
        );
        assert!(!super::super::learn::web_needs_end(&c.home));
        // 再讀一次不再重複寫
        call(&c, r#"{"id":2,"op":"learn.review","actor":"uran","args":{}}"#);
        assert_eq!(audit_lines(&c).matches(r#""op":"end""#).count(), 1);
    }

    #[test]
    fn only_whitelisted_ops_with_exact_arguments_run() {
        let (_t, c) = ctx();
        for bad in [
            r#"{"id":1,"op":"secrets.set","actor":"uran","args":{"name":"web-password","value":"x"}}"#,
            r#"{"id":1,"op":"start","actor":"uran","args":{}}"#,
            // 套用提案的 op 不存在 (只有 `uran confirm`)
            r#"{"id":1,"op":"config.confirm","actor":"uran","args":{"key":"workspace"}}"#,
            r#"{"id":1,"op":"config.apply","actor":"uran","args":{"key":"gitlab.url"}}"#,
            r#"{"id":1,"op":"confirm","actor":"uran","args":{}}"#,
            r#"{"id":1,"op":"proposals.apply","actor":"uran","args":{}}"#,
            r#"{"id":1,"op":"tasks.add","actor":"uran","args":{"title":"a","body":"","source":"gitlab"}}"#,
            r#"{"id":1,"op":"tasks.add","actor":"uran","args":{"title":"a\u202eb","body":""}}"#,
            r#"{"id":1,"op":"tasks.add","actor":"uran","args":{"title":"a","title":"b","body":""}}"#,
            r#"{"id":1,"op":"tasks.add","actor":"Uran","args":{"title":"a","body":""}}"#,
            r#"{"id":1,"op":"tasks.cancel","actor":"uran","args":{"id":"1"}}"#,
            r#"{"id":1,"op":"tasks.cancel","actor":"uran","args":{"id":0}}"#,
            r#"{"id":1,"op":"tasks.cancel","actor":"uran","args":{"id":9007199254740992}}"#,
            r#"{"id":1,"op":"approvals.decide","actor":"uran","args":{"id":1,"approve":"true"}}"#,
            r#"{"id":1,"op":"approvals.decide","actor":"uran","args":[1,true]}"#,
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"claude","days":1,"q":"","page":1,"size":50}}"#,
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"host","days":91,"q":"","page":1,"size":50}}"#,
            // 每頁筆數：20、50、100 以外、型別混淆、重複的 key、缺少
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"host","days":1,"q":"","page":1,"size":0}}"#,
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"host","days":1,"q":"","page":1,"size":19}}"#,
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"host","days":1,"q":"","page":1,"size":101}}"#,
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"host","days":1,"q":"","page":1,"size":"50"}}"#,
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"host","days":1,"q":"","page":1,"size":50.0}}"#,
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"host","days":1,"q":"","page":1,"size":20,"size":100}}"#,
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"host","days":1,"q":"","page":1}}"#,
            r#"{"id":1,"op":"network.allow","actor":"uran","args":{"domain":"host.docker.internal","include_subdomains":false}}"#,
            r#"{"id":1,"op":"network.allow","actor":"uran","args":{"domain":"PyPI.org","include_subdomains":false}}"#,
            r#"{"id":1,"op":"network.allow","actor":"uran","args":{"domain":".pypi.org","include_subdomains":true}}"#,
            r#"{"id":1,"op":"network.allow","actor":"uran","args":{"domain":"127.0.0.1","include_subdomains":false}}"#,
            r#"{"id":1,"op":"network.allow","actor":"uran","args":{"domain":"169.254.169.254","include_subdomains":false}}"#,
            r#"{"id":1,"op":"network.allow","actor":"uran","args":{"domain":"10.0.0.1","include_subdomains":true}}"#,
            r#"{"id":1,"op":"packages.allow","actor":"uran","args":{"ecosystem":"maven","name":"x"}}"#,
            r#"{"id":1,"op":"packages.allow","actor":"uran","args":{"ecosystem":"npm","name":"Re%61ct"}}"#,
        ] {
            let r = call(&c, bad);
            assert_eq!(r["ok"], false, "{bad}: {r}");
            assert_eq!(r["id"], 1, "{bad}");
        }
        // 登入失敗的稽核：次數有上限，帳號須符合帳號規則
        for bad in [
            r#"{"id":1,"op":"login.failed","actor":"uran","args":{"user":"x y","failures":1}}"#,
            r#"{"id":1,"op":"login.failed","actor":"uran","args":{"user":"mallory","failures":0}}"#,
            r#"{"id":1,"op":"login.failed","actor":"uran","args":{"user":"mallory","failures":10001}}"#,
        ] {
            assert_eq!(call(&c, bad)["ok"], false, "{bad}");
        }
        // 拒絕的請求不留下任何變更或稽核
        assert!(Store::open(&c.home).unwrap().list(true).unwrap().is_empty());
        assert!(!audit_lines(&c).contains("\"via\":\"web\""));
    }

    /// tasks.list：排隊中的帶指定的 Agent，保留中的帶在等什麼；處理中、結束的都沒有
    #[test]
    fn task_list_shows_the_assignee_and_why_a_task_waits() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let free = s.add("free", "", "user").unwrap();
        let mine = s.add("assigned", "", "user").unwrap();
        s.assign(mine, Some("b"), "user").unwrap();
        let item = s.add_item_request("mr", "7", 3, Some("b"), "").unwrap();
        let asked = s.add("asked", "", "user").unwrap();
        s.claim(asked, "b").unwrap();
        s.ask(asked, "b", "A or B?").unwrap();
        let held = s.add("held", "", "user").unwrap();
        s.set_held(held, true).unwrap();
        let taken = s.add("taken", "", "user").unwrap();
        s.assign(taken, Some("b"), "user").unwrap();
        s.claim(taken, "b").unwrap();
        let r = call(
            &c,
            r#"{"id":1,"op":"tasks.list","actor":"uran","args":{"all":true,"q":"","agent":""}}"#,
        );
        assert_eq!(r["ok"], true, "{r}");
        for (id, assignee, waiting) in [
            (free, Value::Null, Value::Null),
            (mine, json!("b"), Value::Null),
            (item, json!("b"), json!("checking")),
            (asked, json!("b"), json!("answer")),
            (held, Value::Null, json!("approval")),
            (taken, Value::Null, Value::Null),
        ] {
            let t = r["result"].as_array().unwrap().iter().find(|t| t["id"] == id).unwrap();
            assert_eq!((&t["assignee"], &t["waiting"]), (&assignee, &waiting), "{t}");
        }
    }

    /// tasks.list：新的在前、最多 LIST_MAX 筆；關鍵字在 core 篩選 (不分大小寫、比對遮蔽後的標題)，
    /// 不在最新 200 筆內的舊任務也找得到；以關鍵字猜不出被遮蔽的秘密 (大小寫、前後空白、部分字串)
    #[test]
    fn task_list_filters_before_the_limit_and_never_matches_masked_secrets() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        s.add("Old MR !7 修正", "", "user").unwrap();
        s.add("token topsecretvalue here", "", "user").unwrap();
        for i in 0..LIST_MAX {
            s.add(&format!("task {i}"), "", "user").unwrap();
        }
        let list = |q: &str| {
            let line =
                json!({"id": 1, "op": "tasks.list", "actor": "uran", "args": {"all": true, "q": q, "agent": ""}})
                    .to_string();
            let r = call(&c, &line);
            assert_eq!(r["ok"], true, "{r}");
            r["result"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["id"].as_u64().unwrap())
                .collect::<Vec<_>>()
        };
        let all = list("");
        assert_eq!(all.len(), LIST_MAX);
        assert_eq!(all[0], LIST_MAX as u64 + 2);
        assert_eq!(*all.last().unwrap(), 3);
        for q in ["mr !7", "OLD", "  old mr  ", "修正"] {
            assert_eq!(list(q), [1], "{q}");
        }
        for q in [
            "topsecretvalue",
            "TOPSECRETVALUE",
            "secretval",
            " topsecret ",
            "token topsecret",
        ] {
            assert!(list(q).is_empty(), "{q}");
        }
        // 遮蔽記號以外的文字照常比對
        assert_eq!(list("token"), [2]);
    }

    #[test]
    fn task_ops_are_audited_with_the_actor_first() {
        let (_t, c) = ctx();
        let r = call(
            &c,
            r#"{"id":5,"op":"tasks.add","actor":"uran","args":{"title":"修正登入","body":"line1\nline2"}}"#,
        );
        assert_eq!(r, json!({"id":5,"ok":true,"result":{"id":1}}));
        let r = call(
            &c,
            r#"{"id":6,"op":"tasks.list","actor":"uran","args":{"all":false,"q":"","agent":""}}"#,
        );
        assert_eq!(r["result"][0]["title"], "修正登入");
        assert_eq!(r["result"][0]["source"], "user");
        assert_eq!(r["result"][0]["status"], "queued");
        let r = call(&c, r#"{"id":7,"op":"tasks.cancel","actor":"uran","args":{"id":1}}"#);
        assert_eq!(r["ok"], true, "{r}");
        let r = call(&c, r#"{"id":8,"op":"tasks.cancel","actor":"uran","args":{"id":1}}"#);
        assert_eq!(r["ok"], false);
        // 取消的送回佇列；queued 的不行 (不寫稽核)
        let r = call(&c, r#"{"id":11,"op":"tasks.requeue","actor":"uran","args":{"id":1}}"#);
        assert_eq!(r["ok"], true, "{r}");
        let r = call(&c, r#"{"id":12,"op":"tasks.requeue","actor":"uran","args":{"id":1}}"#);
        assert_eq!(r["ok"], false, "{r}");
        assert_eq!(audit_lines(&c).matches(r#""op":"tasks.requeue""#).count(), 1);
        let r = call(&c, r#"{"id":13,"op":"tasks.cancel","actor":"uran","args":{"id":1}}"#);
        assert_eq!(r["ok"], true, "{r}");
        // 重新開啟：結束的 (含 cancelled) 回到佇列；還沒結束的拒絕且不寫稽核；不存在的、id 格式不對的拒絕
        let r = call(&c, r#"{"id":14,"op":"tasks.reopen","actor":"uran","args":{"id":1}}"#);
        assert_eq!(r["ok"], true, "{r}");
        for bad in [
            r#"{"id":15,"op":"tasks.reopen","actor":"uran","args":{"id":1}}"#,
            r#"{"id":16,"op":"tasks.reopen","actor":"uran","args":{"id":99}}"#,
            r#"{"id":17,"op":"tasks.reopen","actor":"uran","args":{"id":0}}"#,
            r#"{"id":18,"op":"tasks.reopen","actor":"uran","args":{"id":"1"}}"#,
        ] {
            assert_eq!(call(&c, bad)["ok"], false, "{bad}");
        }
        assert_eq!(audit_lines(&c).matches(r#""op":"tasks.reopen""#).count(), 1);
        let r = call(&c, r#"{"id":19,"op":"tasks.cancel","actor":"uran","args":{"id":1}}"#);
        assert_eq!(r["ok"], true, "{r}");
        let r = call(
            &c,
            r#"{"id":10,"op":"login.failed","actor":"uran","args":{"user":"mallory","failures":5}}"#,
        );
        assert_eq!(r["ok"], true, "{r}");
        let log = audit_lines(&c);
        assert!(log.contains(r#""event":"web_login_failed""#) && log.contains(r#""user":"mallory""#));
        assert!(
            log.contains(r#""op":"tasks.add""#) && log.contains(r#""via":"web""#) && log.contains(r#""actor":"uran""#)
        );
        assert!(log.contains(r#""op":"tasks.cancel""#));
        let r = call(&c, r#"{"id":9,"op":"status","actor":"uran","args":{}}"#);
        assert_eq!(r["result"]["tasks"]["queued"], 0);
        assert_eq!(r["result"]["approvals_pending"], 0);
    }

    #[test]
    fn approvals_can_be_decided_once_and_only_while_pending() {
        let _one = super::super::web_agents::one_forward_test();
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let task = s.add("t", "", "user").unwrap();
        s.claim(task, "main").unwrap();
        let id = s
            .request_approval(task, "main", "push", "hash", "push 1 commit", "")
            .unwrap();
        let r = call(&c, r#"{"id":1,"op":"agents.list","actor":"uran","args":{}}"#);
        // 設定沒有 Agent：先建立 default (排在前面)
        assert_eq!(r["result"][0]["name"], "default");
        assert_eq!(r["result"][1]["name"], "main");
        assert_eq!(r["result"][1]["state"], "waiting");
        let r = call(
            &c,
            r#"{"id":1,"op":"approvals.list","actor":"uran","args":{"all":false}}"#,
        );
        assert_eq!(r["result"][0]["summary"], "push 1 commit");
        let line = format!(r#"{{"id":2,"op":"approvals.decide","actor":"uran","args":{{"id":{id},"approve":true}}}}"#);
        assert_eq!(call(&c, &line)["ok"], true);
        // 第二次 (已不是 pending) 被拒，且不再寫稽核
        let before = audit_lines(&c).matches("approvals.decide").count();
        assert_eq!(call(&c, &line)["ok"], false);
        assert_eq!(audit_lines(&c).matches("approvals.decide").count(), before);
        assert_eq!(s.approval(id).unwrap().unwrap().status, "approved");
        // 不存在的 id
        let r = call(
            &c,
            r#"{"id":3,"op":"approvals.decide","actor":"uran","args":{"id":99,"approve":false}}"#,
        );
        assert_eq!(r["ok"], false);
    }

    /// 已核准但套用失敗 (轉移、套件、轉送)：再核准一次即重試套用 (稽核記 retry)；
    /// 繞過：拒絕、帶編輯內容、已套用的、不是直接套用的動作 (push) 都不接受
    #[test]
    fn approved_but_unapplied_approvals_can_be_retried() {
        let _one = super::super::web_agents::one_forward_test();
        let (_t, c) = ctx();
        let mut cfg = Config::load(&c.home).unwrap();
        cfg.agents.insert(
            "other".into(),
            crate::agents::AgentEntry {
                modes: vec!["tasks".into()],
                ..Default::default()
            },
        );
        cfg.save(&c.home).unwrap();
        let s = Store::open(&c.home).unwrap();
        let task = s.add("t", "", "user").unwrap();
        s.claim(task, "main").unwrap();
        let id = s
            .request_approval(
                task,
                "main",
                crate::commands::daemon::TRANSFER_ACTION,
                "h",
                "transfer",
                "other",
            )
            .unwrap();
        // 核准寫入了，套用沒有發生 (例如 CLI 核准後套用前就失敗)
        s.decide(id, true).unwrap();
        let decide = |approve: bool, extra: &str| -> Value {
            call(
                &c,
                &format!(
                    r#"{{"id":2,"op":"approvals.decide","actor":"uran","args":{{"id":{id},"approve":{approve}{extra}}}}}"#
                ),
            )
        };
        assert_eq!(decide(false, "")["ok"], false, "deny after approval");
        assert_eq!(decide(true, r#","text":"edited""#)["ok"], false);
        assert_eq!(s.approval(id).unwrap().unwrap().status, "approved");
        let r = decide(true, "");
        assert_eq!(r["ok"], true, "{r}");
        assert!(
            r["result"]["applied"].as_str().unwrap().contains("queued for other"),
            "{r}"
        );
        assert_eq!(s.approval(id).unwrap().unwrap().status, "used");
        assert!(audit_lines(&c).contains(r#""retry":true"#));
        assert_eq!(decide(true, "")["ok"], false, "already applied");
    }

    /// 永久轉送已滿時核准：回錯誤、維持 pending、不寫稽核 (沒有送出決定)；仍可拒絕
    #[test]
    fn approving_a_forward_that_does_not_fit_keeps_it_pending() {
        let (_t, c) = ctx();
        let mut cfg = Config::load(&c.home).unwrap();
        cfg.environments.entry("default".into()).or_default().forwards = (20000..)
            .take(crate::agents::MAX_ENV_FORWARDS)
            .map(crate::agents::PermanentForward::Port)
            .collect();
        cfg.save(&c.home).unwrap();
        let s = Store::open(&c.home).unwrap();
        let id = s
            .request_approval(0, "main", daemon::FORWARD_ACTION, "h", "s", "default 5173")
            .unwrap();
        let decide = |approve: bool| {
            call(
                &c,
                &format!(
                    r#"{{"id":2,"op":"approvals.decide","actor":"uran","args":{{"id":{id},"approve":{approve}}}}}"#
                ),
            )
        };
        let r = decide(true);
        assert!(r["error"].as_str().unwrap().contains("still pending"), "{r}");
        assert_eq!(s.approval(id).unwrap().unwrap().status, "pending");
        assert!(!audit_lines(&c).contains("approvals.decide"));
        assert_eq!(decide(false)["ok"], true);
        assert_eq!(s.approval(id).unwrap().unwrap().status, "denied");
    }

    /// 稽核寫入後核准才失敗 (compare-and-swap：例如任務在這之間被取消)：補寫 `result: conflict` 的稽核
    #[test]
    fn decide_conflicts_are_audited() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let task = s.add("t", "", "user").unwrap();
        s.claim(task, "main").unwrap();
        let id = s
            .request_approval(task, "main", "push", "hash", "push 1 commit", "")
            .unwrap();
        // 核准仍是 pending (事前檢查通過)，但任務已取消：UPDATE 的條件不成立
        let db = rusqlite::Connection::open(c.home.path(crate::tasks::FILE)).unwrap();
        db.execute("UPDATE tasks SET status = 'cancelled' WHERE id = ?1", [task])
            .unwrap();
        assert_eq!(s.approval(id).unwrap().unwrap().status, "pending");
        let line = format!(r#"{{"id":2,"op":"approvals.decide","actor":"uran","args":{{"id":{id},"approve":true}}}}"#);
        assert_eq!(call(&c, &line)["ok"], false);
        let audit = audit_lines(&c);
        let decides: Vec<&str> = audit.lines().filter(|l| l.contains("approvals.decide")).collect();
        assert_eq!(decides.len(), 2, "{audit}");
        assert!(
            !decides[0].contains("conflict") && decides[1].contains(r#""result":"conflict""#),
            "{audit}"
        );
        assert_eq!(s.approval(id).unwrap().unwrap().status, "pending");
    }

    /// 回覆的核准：編輯後的內容只能用在回覆的核准；稽核記錄原文與發出內容的 SHA-256 (不記內容)
    #[test]
    fn reply_approvals_take_the_edited_text() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let task = s.add("t", "", "user").unwrap();
        s.claim(task, "main").unwrap();
        let push = s.request_approval(task, "main", "push", "hash", "push", "").unwrap();
        let detail = daemon::ReplyDetail {
            kind: "issue".into(),
            project_id: 7,
            iid: 3,
            path: "g/p".into(),
            note_id: None,
            body: "hello".into(),
            sha256: assets::sha256_hex(b"hello"),
            edited_body: None,
            final_sha256: None,
            key_shapes_confirmed: false,
        };
        let reply = s
            .request_approval(
                task,
                "main",
                daemon::REPLY_ACTION,
                "h2",
                "reply",
                &serde_json::to_string(&detail).unwrap(),
            )
            .unwrap();
        let decide = |id: i64, rest: &str| {
            call(
                &c,
                &format!(r#"{{"id":2,"op":"approvals.decide","actor":"uran","args":{{"id":{id},{rest}}}}}"#),
            )
        };
        // 繞過：其他核准帶內容、拒絕時帶內容、內容型別不對、未知欄位：拒絕且不寫稽核
        for (id, rest) in [
            (push, r#""approve":true,"text":"x""#),
            (reply, r#""approve":false,"text":"x""#),
            (reply, r#""approve":true,"text":["x"]"#),
            (reply, r#""approve":true,"text":"""#),
            (reply, r#""approve":true,"text":"a\u202eb""#),
            (reply, r#""approve":true,"body":"x""#),
            (reply, r#""approve":true,"text":"x","sha256":"00""#),
        ] {
            assert_eq!(decide(id, rest)["ok"], false, "{rest}");
        }
        assert!(!audit_lines(&c).contains("approvals.decide"));
        assert_eq!(s.approval(push).unwrap().unwrap().status, "pending");
        let r = decide(reply, r#""approve":true,"text":"hi **you**""#);
        assert_eq!(r["ok"], true, "{r}");
        let log = audit_lines(&c);
        assert!(
            log.contains(&assets::sha256_hex(b"hi **you**")) && log.contains(r#""edited":true"#),
            "{log}"
        );
        assert!(!log.contains("hi **you**"));
        let r = call(
            &c,
            &format!(r#"{{"id":3,"op":"approvals.reply","actor":"uran","args":{{"id":{reply}}}}}"#),
        );
        assert_eq!(
            (r["result"]["status"].as_str(), r["result"]["edited"].as_bool()),
            (Some("approved"), Some(true))
        );
        let r = call(
            &c,
            &format!(r#"{{"id":3,"op":"approvals.reply","actor":"uran","args":{{"id":{push}}}}}"#),
        );
        assert_eq!(r["ok"], false);
    }

    #[cfg(unix)]
    #[test]
    fn writes_are_refused_when_the_audit_log_cannot_be_written() {
        use std::os::unix::fs::PermissionsExt;
        let (_t, c) = ctx();
        let dir = c.home.path(crate::audit::HOST_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        // 今天的稽核檔換成目錄：append 一定失敗 (root 也一樣)
        std::fs::create_dir(dir.join(format!("{}.jsonl", time::date(time::now_ms())))).unwrap();
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        let r = call(
            &c,
            r#"{"id":1,"op":"tasks.add","actor":"uran","args":{"title":"x","body":""}}"#,
        );
        assert_eq!(r["ok"], false, "{r}");
        assert!(r["error"].as_str().unwrap().contains("audit"));
        assert!(
            Store::open_at(&Store::path(&c.home), None)
                .unwrap()
                .list(true)
                .unwrap()
                .is_empty()
        );
        let r = call(
            &c,
            r#"{"id":2,"op":"network.allow","actor":"uran","args":{"domain":"pypi.org","include_subdomains":false}}"#,
        );
        assert_eq!(r["ok"], false, "{r}");
        assert!(
            !network_list(&Config::load_readonly(&c.home).unwrap())
                .iter()
                .any(|e| e.domain == "pypi.org")
        );
    }

    /// 暫停：留在清單上 (paused)，egress 的白名單與 Environment 的實際網域都沒有它；恢復記 loosening。
    /// 繞過：大小寫、尾端的點、子網域寫法不同、不在清單上、重複暫停、Claude Code 必要的網域都拒絕；
    /// 移除後暫停狀態也清掉 (之後再加入是生效的)
    #[test]
    fn network_pause_keeps_the_entry_but_blocks_it() {
        let (_t, c) = ctx();
        let op = |id: u32, name: &str, args: Value| {
            call(
                &c,
                &json!({"id": id, "op": name, "actor": "uran", "args": args}).to_string(),
            )
        };
        assert_eq!(
            op(
                1,
                "network.allow",
                json!({"domain": "github.com", "include_subdomains": false})
            )["ok"],
            true
        );
        assert_eq!(
            op(
                2,
                "network.allow",
                json!({"domain": "pypi.org", "include_subdomains": true})
            )["ok"],
            true
        );
        let last_audit = || {
            audit_lines(&c)
                .lines()
                .rev()
                .find(|l| l.contains("settings_changed"))
                .unwrap()
                .to_string()
        };
        assert_eq!(
            op(3, "network.pause", json!({"domains": ["github.com"], "paused": true}))["ok"],
            true
        );
        let line = last_audit();
        assert!(
            line.contains(r#""op":"pause""#) && line.contains(r#""loosening":false"#),
            "{line}"
        );
        let cfg = Config::load_readonly(&c.home).unwrap();
        assert!(network_list(&cfg).contains(&NetworkEntry {
            domain: "github.com".into(),
            include_subdomains: false,
            paused: true,
        }));
        let rendered = assets::render_allowlist(&cfg);
        assert!(!rendered.lines().any(|l| l == "github.com"), "{rendered}");
        assert!(rendered.lines().any(|l| l == ".pypi.org"));
        let env = crate::agents::EnvironmentConfig::default();
        assert!(!assets::environment_domains(&cfg, &env).contains(&"github.com".to_string()));
        for (domain, why) in [
            ("GitHub.com", "case"),
            ("github.com.", "trailing dot"),
            (".github.com", "subdomain form"),
            ("pypi.org", "not the listed form"),
            ("github.com", "already paused"),
            ("api.anthropic.com", "required"),
            ("example.com", "not in the list"),
        ] {
            let r = op(4, "network.pause", json!({"domains": [domain], "paused": true}));
            assert_eq!(r["ok"], false, "{why}: {r}");
        }
        assert_eq!(
            op(5, "network.pause", json!({"domains": ["pypi.org"], "paused": false}))["ok"],
            false
        );
        assert_eq!(
            op(6, "network.pause", json!({"domains": ["github.com"], "paused": false}))["ok"],
            true
        );
        assert!(last_audit().contains(r#""loosening":true"#));
        let cfg = Config::load_readonly(&c.home).unwrap();
        assert!(assets::render_allowlist(&cfg).lines().any(|l| l == "github.com"));
        // 移除暫停中的網域：暫停狀態一併清掉
        assert_eq!(
            op(7, "network.pause", json!({"domains": [".pypi.org"], "paused": true}))["ok"],
            true
        );
        assert_eq!(op(8, "network.remove", json!({"domain": ".pypi.org"}))["ok"], true);
        assert!(Config::load_readonly(&c.home).unwrap().network_paused.is_empty());
        // Claude Code 必要的網域不能移除 (同暫停)，也不留下稽核
        let before = audit_lines(&c);
        let r = op(9, "network.remove", json!({"domain": "api.anthropic.com"}));
        assert_eq!(r["ok"], false, "{r}");
        assert_eq!(audit_lines(&c), before);
        assert_eq!(
            op(
                9,
                "network.allow",
                json!({"domain": "pypi.org", "include_subdomains": true})
            )["ok"],
            true
        );
        let cfg = Config::load_readonly(&c.home).unwrap();
        assert!(assets::render_allowlist(&cfg).lines().any(|l| l == ".pypi.org"));
    }

    #[test]
    fn settings_changes_reload_save_and_audit() {
        let (_t, c) = ctx();
        let r = call(
            &c,
            r#"{"id":1,"op":"network.allow","actor":"uran","args":{"domain":"pypi.org","include_subdomains":true}}"#,
        );
        assert_eq!(r["ok"], true, "{r}");
        let cfg = Config::load_readonly(&c.home).unwrap();
        assert!(network_list(&cfg).contains(&NetworkEntry {
            domain: ".pypi.org".into(),
            include_subdomains: true,
            paused: false,
        }));
        let again = call(
            &c,
            r#"{"id":2,"op":"network.allow","actor":"uran","args":{"domain":"pypi.org","include_subdomains":true}}"#,
        );
        assert_eq!(again["ok"], false);
        let r = call(
            &c,
            r#"{"id":3,"op":"network.remove","actor":"uran","args":{"domain":".pypi.org"}}"#,
        );
        assert_eq!(r["ok"], true, "{r}");
        let r = call(
            &c,
            r#"{"id":4,"op":"network.remove","actor":"uran","args":{"domain":".pypi.org"}}"#,
        );
        assert_eq!(r["ok"], false);
        let r = call(
            &c,
            r#"{"id":5,"op":"packages.allow","actor":"uran","args":{"ecosystem":"npm","name":"@types/*"}}"#,
        );
        assert_eq!(r["ok"], true, "{r}");
        let r = call(&c, r#"{"id":6,"op":"packages.list","actor":"uran","args":{}}"#);
        assert!(
            r["result"]
                .as_array()
                .unwrap()
                .contains(&json!({"ecosystem":"npm","name":"@types/*","paused":false}))
        );
        let r = call(
            &c,
            r#"{"id":7,"op":"packages.remove","actor":"uran","args":{"packages":[{"ecosystem":"pypi","name":"@types/*"}]}}"#,
        );
        assert_eq!(r["ok"], false);
        // 批次中有一筆不在清單：整批拒絕，清單不變、沒有稽核
        let r = call(
            &c,
            r#"{"id":8,"op":"packages.remove","actor":"uran","args":{"packages":[{"ecosystem":"npm","name":"@types/*"},{"ecosystem":"npm","name":"left-pad"}]}}"#,
        );
        assert_eq!(r["ok"], false);
        assert!(r["error"].as_str().unwrap().contains("nothing was removed"), "{r}");
        let listed =
            |c: &Context| call(c, r#"{"id":9,"op":"packages.list","actor":"uran","args":{}}"#)["result"].clone();
        assert!(
            listed(&c)
                .as_array()
                .unwrap()
                .contains(&json!({"ecosystem":"npm","name":"@types/*","paused":false}))
        );
        let r = call(
            &c,
            r#"{"id":10,"op":"packages.allow","actor":"uran","args":{"ecosystem":"pypi","name":"requests"}}"#,
        );
        assert_eq!(r["ok"], true, "{r}");
        // 兩筆一次移除：一個稽核事件 (一次套用)
        let r = call(
            &c,
            r#"{"id":11,"op":"packages.remove","actor":"uran","args":{"packages":[{"ecosystem":"npm","name":"@types/*"},{"ecosystem":"pypi","name":"requests"}]}}"#,
        );
        assert_eq!(r["ok"], true, "{r}");
        assert!(listed(&c).as_array().unwrap().is_empty(), "{}", listed(&c));
        let log = audit_lines(&c);
        assert_eq!(log.matches(r#""event":"settings_changed""#).count(), 5, "{log}");
        assert!(log.contains(r#""value":".pypi.org""#));
        assert!(
            log.contains(r#""items":[{"ecosystem":"npm","value":"@types/*"},{"ecosystem":"pypi","value":"requests"}]"#),
            "{log}"
        );
    }

    /// 批次暫停套件：一個稽核事件；有一個不能改就都不改，也不留稽核。暫停後 agent 不能申請
    #[test]
    fn packages_are_paused_in_one_batch() {
        let (_t, c) = ctx();
        let op = |name: &str, args: Value| {
            call(
                &c,
                &json!({"id": 1, "op": name, "actor": "uran", "args": args}).to_string(),
            )
        };
        let npm = |n: &str| json!({"ecosystem": "npm", "name": n});
        for n in ["react", "vue", "@types/*"] {
            assert_eq!(op("packages.allow", npm(n))["ok"], true);
        }
        let before = audit_lines(&c);
        for bad in [
            npm("left-pad"),
            npm("React"),
            json!({"ecosystem": "pypi", "name": "react"}),
        ] {
            let r = op(
                "packages.pause",
                json!({"packages": [npm("react"), bad], "paused": true}),
            );
            assert_eq!(r["ok"], false, "{r}");
        }
        assert_eq!(audit_lines(&c), before);
        let both = json!([npm("react"), npm("@types/*")]);
        let r = op("packages.pause", json!({"packages": both, "paused": true}));
        assert_eq!(r["ok"], true, "{r}");
        let line = audit_lines(&c).lines().last().unwrap().to_string();
        assert!(
            line.contains(r#""op":"pause""#)
                && line.contains(r#""loosening":false"#)
                && line.contains(
                    r#""items":[{"ecosystem":"npm","value":"react"},{"ecosystem":"npm","value":"@types/*"}]"#
                ),
            "{line}"
        );
        assert_eq!(
            op("packages.list", json!({}))["result"],
            json!([
                {"ecosystem": "npm", "name": "react", "paused": true},
                {"ecosystem": "npm", "name": "vue", "paused": false},
                {"ecosystem": "npm", "name": "@types/*", "paused": true},
            ])
        );
        let mut cfg = Config::load_readonly(&c.home).unwrap();
        for name in ["react", "@types/node"] {
            let e = super::super::envs::add_package(&mut cfg, "default", uran_web_proto::Ecosystem::Npm, name);
            assert!(e.unwrap_err().0.contains("the user paused"), "{name}");
        }
        let r = op("packages.pause", json!({"packages": [npm("react")], "paused": false}));
        assert_eq!(r["ok"], true, "{r}");
        let line = audit_lines(&c).lines().last().unwrap().to_string();
        assert!(
            line.contains(r#""loosening":true"#) && line.contains(r#""value":"react""#),
            "{line}"
        );
        // 移除暫停中的：狀態一併清掉
        assert_eq!(
            op("packages.remove", json!({"packages": [npm("@types/*")]}))["ok"],
            true
        );
        assert!(load_cfg(&c).unwrap().package.npm_paused.is_empty());
    }

    #[test]
    fn secrets_status_never_includes_values() {
        let (_t, c) = ctx();
        secrets::set(&c.home, "claude-oauth-token", "topsecretvalue").unwrap();
        let r = call(&c, r#"{"id":1,"op":"secrets.status","actor":"uran","args":{}}"#);
        let text = r.to_string();
        assert!(!text.contains("topsecretvalue"));
        let status = r["result"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == "claude-oauth-token")
            .unwrap();
        assert_eq!(status["set"], true);
        assert!(status["updated"].as_str().unwrap().ends_with('Z'));
    }

    /// 主機連線與憑證：看得到公鑰與指紋，私鑰不在結果中
    #[test]
    fn access_shows_connections_without_private_keys() {
        const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4f";
        let (_t, c) = ctx();
        let get = || {
            let r = call(&c, r#"{"id":1,"op":"access.get","actor":"uran","args":{}}"#);
            assert_eq!(r["ok"], true, "{r}");
            r["result"].clone()
        };
        let v = get();
        assert_eq!(
            v["home"],
            json!(c.home.root.to_string_lossy()),
            "not the default directory"
        );
        assert_eq!((&v["incoming"], &v["hosts"]), (&json!(false), &json!([])));
        assert_eq!((&v["web_cert_custom"], &v["follows"]), (&json!(false), &Value::Null));

        let from = crate::ssh::host_key_fingerprint(KEY).unwrap();
        let mut cfg = Config::load(&c.home).unwrap();
        for name in ["vm", "gpu"] {
            cfg.hosts.insert(
                name.into(),
                crate::hosts::Host {
                    destination: format!("me@{name}.lan:22"),
                    host_key: KEY.into(),
                    directs: vec!["main".into()],
                    servers: Vec::new(),
                    memory: Default::default(),
                    egress: None,
                },
            );
        }
        cfg.host_access.enabled = true;
        cfg.host_access.names.insert(from.clone(), "laptop".into());
        cfg.host_access.follows = Some(from.clone());
        cfg.save(&c.home).unwrap();
        let line = crate::ssh::generate("vm").unwrap();
        secrets::set(&c.home, "host-vm", &line).unwrap();

        let v = get();
        let public = format!("{} uran-host-vm", crate::ssh::public_key(&line).unwrap());
        assert_eq!(
            v["hosts"][1],
            json!({"name": "vm", "destination": "me@vm.lan:22", "fingerprint": from, "public_key": public, "directs": ["main"], "egress": false})
        );
        assert_eq!(v["hosts"][0]["public_key"], Value::Null, "no key for gpu");
        assert_eq!(v["computers"], json!([{"name": "laptop", "fingerprint": from}]));
        assert_eq!((&v["incoming"], &v["follows"]), (&json!(true), &json!(from)));
        assert!(!v.to_string().contains(&line));
        // 任何參數都拒絕
        let r = call(
            &c,
            r#"{"id":2,"op":"access.get","actor":"uran","args":{"private":true}}"#,
        );
        assert_ne!(r["ok"], true, "{r}");
    }

    #[test]
    fn audit_query_masks_secrets_and_pages() {
        let (_t, c) = ctx();
        let a = Audit::open_host(&c.home.root).unwrap();
        for i in 0..60 {
            a.record("settings_changed", json!({"n": i, "value": "topsecretvalue"}));
        }
        let r = call(
            &c,
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"host","days":1,"q":"","page":2,"size":50}}"#,
        );
        assert_eq!(r["result"]["total"], 60, "{r}");
        assert_eq!(r["result"]["entries"].as_array().unwrap().len(), 10);
        // 新到舊：第 2 頁的第一筆是 n=9
        assert!(r["result"]["entries"][0]["summary"].as_str().unwrap().contains("n=9"));
        assert!(!r.to_string().contains("topsecretvalue"));
        // 每頁 20 筆：第 3 頁是 n=19..=n=0
        let r = call(
            &c,
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"host","days":1,"q":"","page":3,"size":20}}"#,
        );
        assert_eq!(r["result"]["total"], 60, "{r}");
        let e = r["result"]["entries"].as_array().unwrap();
        assert_eq!(e.len(), 20);
        assert!(e[0]["summary"].as_str().unwrap().contains("n=19"));
        assert!(e[19]["summary"].as_str().unwrap().contains("n=0"));
        // 每頁 100 筆：全部 60 筆在第 1 頁
        let r = call(
            &c,
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"host","days":1,"q":"","page":1,"size":100}}"#,
        );
        assert_eq!(r["result"]["entries"].as_array().unwrap().len(), 60, "{r}");
        let s = Store::open(&c.home).unwrap();
        s.add("t", "", "user").unwrap();
        let r = call(
            &c,
            r#"{"id":2,"op":"audit.query","actor":"uran","args":{"source":"tasks","days":1,"q":"ADD","page":1,"size":20}}"#,
        );
        assert_eq!(r["result"]["total"], 1, "{r}");
        assert_eq!(r["result"]["entries"][0]["summary"], "task=1 actor=user");
    }

    #[test]
    fn overview_audit_excludes_views_before_paging() {
        let (_t, c) = ctx();
        let a = Audit::open_host(&c.home.root).unwrap();
        a.record("web_login", json!({"via": "web", "actor": "uran"}));
        a.record("settings_changed", json!({"via": "web", "key": "web.idle_minutes"}));
        for i in 0..100 {
            a.record("web_view", json!({"via": "web", "path": "/api/overview", "n": i}));
        }
        a.record("web_view_suppressed", json!({"via": "web", "per_minute": 60}));
        a.record("web_logout", json!({"via": "web", "reason": "user"}));
        let query = |extra: &str| {
            call(
                &c,
                &format!(
                    r#"{{"id":1,"op":"audit.query","actor":"uran","args":{{"source":"host","days":1,"q":"","page":1,"size":20{extra}}}}}"#
                ),
            )
        };
        let events = |r: &Value| -> Vec<String> {
            r["result"]["entries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["event"].as_str().unwrap().to_string())
                .collect()
        };
        // 總覽：查看類事件不算進 total 與分頁，其他事件新到舊
        let r = query(r#","exclude_views":true"#);
        assert_eq!(r["result"]["total"], 3, "{r}");
        assert_eq!(events(&r), ["web_logout", "settings_changed", "web_login"]);
        // 關鍵字在排除之後篩選：搜尋 web_view 只剩其他事件中符合的 (`web_login`、`web_logout` 不含 web_view)
        let r = call(
            &c,
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"host","days":1,"q":"WEB_VIEW","page":1,"size":20,"exclude_views":true}}"#,
        );
        assert_eq!(r["result"]["total"], 0, "{r}");
        // 稽核頁 (省略或 false)：全部事件，最新的是查看
        for extra in ["", r#","exclude_views":false"#] {
            let r = query(extra);
            assert_eq!(r["result"]["total"], 104, "{r}");
            let e = events(&r);
            assert_eq!(e.len(), 20);
            assert_eq!(e[0], "web_logout");
            assert_eq!(e[1], "web_view_suppressed");
            assert!(e[2..].iter().all(|x| x == "web_view"), "{e:?}");
        }
        // 型別混淆與重複的 key：core 端同樣拒絕
        for bad in [
            r#","exclude_views":"true""#,
            r#","exclude_views":1"#,
            r#","exclude_views":true,"exclude_views":true"#,
            r#","Exclude_views":true"#,
        ] {
            let r = query(bad);
            assert_eq!(r["ok"], false, "{bad}: {r}");
        }
        // 任務稽核沒有查看類事件：帶旗標是呼叫端的錯誤，拒絕而非默默忽略
        let r = call(
            &c,
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"tasks","days":1,"q":"","page":1,"size":20,"exclude_views":true}}"#,
        );
        assert_eq!(r["ok"], false, "{r}");
        assert!(r["error"].as_str().unwrap().contains("exclude_views"), "{r}");
    }

    #[test]
    fn requests_from_another_actor_are_refused() {
        let (_t, c) = ctx();
        let r = call(
            &c,
            r#"{"id":3,"op":"tasks.add","actor":"mallory","args":{"title":"x","body":""}}"#,
        );
        assert_eq!(r, json!({"id":3,"ok":false,"error":"unknown actor"}));
        assert!(Store::open(&c.home).unwrap().list(true).unwrap().is_empty());
    }

    #[test]
    fn login_failures_are_audited_without_an_actor() {
        let (_t, c) = ctx();
        let r = call(
            &c,
            r#"{"id":1,"op":"login.failed","actor":"uran","args":{"user":"mallory","failures":5}}"#,
        );
        assert_eq!(r["ok"], true, "{r}");
        let log = audit_lines(&c);
        assert!(log.contains(r#""event":"web_login_failed""#) && log.contains(r#""user":"mallory""#));
        assert!(!log.contains(r#""actor""#), "{log}");
    }

    #[test]
    fn finished_tasks_and_expired_approvals_are_refused_before_the_audit() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let task = s.add("t", "", "user").unwrap();
        s.claim(task, "main").unwrap();
        let id = s.request_approval(task, "main", "push", "h", "push", "").unwrap();
        // 已過期 (尚未被標記)
        s.conn_for_tests()
            .execute("UPDATE approvals SET expires_ms = 1 WHERE id = ?1", [id])
            .unwrap();
        let line = format!(r#"{{"id":1,"op":"approvals.decide","actor":"uran","args":{{"id":{id},"approve":true}}}}"#);
        assert_eq!(call(&c, &line)["ok"], false);
        let r = call(&c, r#"{"id":2,"op":"status","actor":"uran","args":{}}"#);
        assert_eq!(r["result"]["approvals_pending"], 0, "{r}");
        let r = call(&c, r#"{"id":3,"op":"agents.list","actor":"uran","args":{}}"#);
        // claim 中但沒有執行中的 session：關閉，並標出卡住的任務 (0 是自動建立的 default)
        assert_eq!(
            (&r["result"][1]["state"], &r["result"][1]["stuck_task"]),
            (&json!("off"), &json!(task)),
            "{r}"
        );
        // 等配額重置的任務：claim 著沒有 session 是正常的，不算卡住
        s.quota_wait_put(&crate::tasks::quota_waits::Wait {
            chat: "44444444-4444-4444-8444-444444444444".into(),
            agent: "main".into(),
            window: crate::tasks::quota_waits::Window::FiveHour,
            reset_at: 0,
            resume_ms: i64::MAX / 2,
            attempts: 1,
            source: "limit".into(),
            note: None,
            task_id: Some(task),
            resumed: false,
            created_ms: 0,
        })
        .unwrap();
        let r = call(&c, r#"{"id":3,"op":"agents.list","actor":"uran","args":{}}"#);
        assert_eq!(r["result"][1]["stuck_task"], json!(null), "{r}");
        s.quota_wait_remove("44444444-4444-4444-8444-444444444444").unwrap();
        s.complete(task, "main", crate::tasks::Status::Done, "ok").unwrap();
        let line = format!(r#"{{"id":4,"op":"tasks.cancel","actor":"uran","args":{{"id":{task}}}}}"#);
        let r = call(&c, &line);
        assert_eq!(r["error"], format!("task {task} is already done"));
        let r = call(&c, r#"{"id":5,"op":"tasks.cancel","actor":"uran","args":{"id":99}}"#);
        assert_eq!(r["error"], "task 99 does not exist");
        // clone 建立的 repo 任務 (session 結束後仍持有)：不算卡住
        let ext = crate::tasks::External {
            kind: "repo".into(),
            project_id: 7,
            iid: 0,
            note_id: None,
            author: "main".into(),
            web_url: String::new(),
            path: "g/app".into(),
            creator: "main".into(),
        };
        s.add_claimed_external("clone g/app", "clone:main:7", &ext, "main")
            .unwrap();
        let r = call(&c, r#"{"id":6,"op":"agents.list","actor":"uran","args":{}}"#);
        assert_eq!(
            (&r["result"][1]["state"], &r["result"][1]["stuck_task"]),
            (&json!("off"), &json!(null)),
            "{r}"
        );
        let log = audit_lines(&c);
        assert!(
            !log.contains("approvals.decide") && !log.contains("tasks.cancel"),
            "{log}"
        );
    }

    #[test]
    fn version_without_engine_reports_only_uran() {
        let (_t, c) = ctx();
        let r = call(&c, r#"{"id":1,"op":"version","actor":"uran","args":{}}"#);
        let v = &r["result"];
        assert_eq!(v["uran"], env!("CARGO_PKG_VERSION"));
        for k in [
            "claude_code",
            "agent_image_built_ms",
            "agent_image_stale_days",
            "claude_code_update",
            "claude_code_pending",
            "uran_update",
            "updates_checked_ms",
            "claude_code_update_error",
        ] {
            assert!(v[k].is_null(), "{k}");
        }
    }

    #[test]
    fn status_lists_titania_once() {
        let (_t, c) = ctx();
        let r = call(&c, r#"{"id":1,"op":"status","actor":"uran","args":{}}"#);
        let n = r["result"]["services"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["name"] == "titania")
            .count();
        assert_eq!(n, 1);
    }

    #[test]
    fn local_day_starts_at_local_midnight() {
        // 2026-12-02T23:30:00Z = 台北 2026-12-03 07:30 → 當地今天 00:00 = 2026-12-02T16:00:00Z
        let now = crate::time::parse_rfc3339("2026-12-02T23:30:00Z").unwrap();
        let start = local_day_start(now, 8 * 3600);
        assert_eq!(crate::time::rfc3339(start), "2026-12-02T16:00:00.000Z");
        // UTC
        assert_eq!(
            crate::time::rfc3339(local_day_start(now, 0)),
            "2026-12-02T00:00:00.000Z"
        );
        // 負的時區 (-05:00)：2026-12-02 18:30 當地 → 2026-12-02T05:00:00Z
        assert_eq!(
            crate::time::rfc3339(local_day_start(now, -5 * 3600)),
            "2026-12-02T05:00:00.000Z"
        );
        // 剛好午夜
        let mid = crate::time::parse_rfc3339("2026-12-02T16:00:00.000Z").unwrap();
        assert_eq!(local_day_start(mid, 8 * 3600), mid);
    }

    #[test]
    fn audit_tails_keep_the_newest_whole_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("a.jsonl");
        // 多位元組字元橫跨切點
        std::fs::write(&p, "第一行\n第二行\n最新\n").unwrap();
        assert_eq!(read_tail(&p, 1000).unwrap(), "第一行\n第二行\n最新\n");
        // 檔案 27 bytes：「第一行\n」「第二行\n」各 10、「最新\n」7
        assert_eq!(read_tail(&p, 7).unwrap(), "最新\n");
        assert_eq!(read_tail(&p, 6).unwrap(), "");
        assert_eq!(read_tail(&p, 9).unwrap(), "最新\n");
        assert_eq!(read_tail(&p, 17).unwrap(), "第二行\n最新\n");
        assert_eq!(read_tail(&p, 25).unwrap(), "第二行\n最新\n");
    }

    #[test]
    fn ops_are_rate_limited_per_class_and_minute() {
        let l = Limiter::default();
        let t0 = 120_000; // 第 2 分鐘的開頭
        for _ in 0..30 {
            assert!(l.allow(OpClass::Report, t0));
        }
        assert!(!l.allow(OpClass::Report, t0 + 59_999));
        // 其他類別各自計數
        assert!(l.allow(OpClass::Write, t0));
        // 下一分鐘重新計數
        assert!(l.allow(OpClass::Report, t0 + 60_000));
        let l = Limiter::default();
        for _ in 0..60 {
            assert!(l.allow(OpClass::Write, t0));
        }
        assert!(!l.allow(OpClass::Write, t0));
        assert_eq!(OpClass::Read.per_minute(), 1200);
    }

    #[test]
    fn op_classes_cover_every_write() {
        let parse = |l: &str| Request::parse(l.as_bytes()).unwrap().op;
        assert_eq!(
            OpClass::of(&parse(
                r#"{"id":1,"op":"login.failed","actor":"uran","args":{"user":"x-y","failures":1}}"#
            )),
            OpClass::Login
        );
        assert_eq!(
            OpClass::of(&parse(
                r#"{"id":1,"op":"csp.report","actor":"uran","args":{"directive":"script-src"}}"#
            )),
            OpClass::Report
        );
        assert_eq!(
            OpClass::of(&parse(
                r#"{"id":1,"op":"tasks.add","actor":"uran","args":{"title":"a","body":""}}"#
            )),
            OpClass::Write
        );
        assert_eq!(
            OpClass::of(&parse(
                r#"{"id":1,"op":"network.remove","actor":"uran","args":{"domain":"a.com"}}"#
            )),
            OpClass::Write
        );
        assert_eq!(
            OpClass::of(&parse(r#"{"id":1,"op":"status","actor":"uran","args":{}}"#)),
            OpClass::Read
        );
        // 啟動容器的讀取、登入登出、查看各自一類
        for (line, class) in [
            (
                r#"{"id":1,"op":"audit.summary","actor":"uran","args":{"days":7}}"#,
                OpClass::HeavyRead,
            ),
            (
                r#"{"id":1,"op":"learn.review","actor":"uran","args":{}}"#,
                OpClass::HeavyRead,
            ),
            (
                r#"{"id":1,"op":"audit.records","actor":"uran","args":{"kind":"tools","days":1,"q":"","agent":"","outcome":"all","page":1,"size":20}}"#,
                OpClass::HeavyRead,
            ),
            (
                r#"{"id":1,"op":"claude.market_browse","actor":"uran","args":{"name":"acme"}}"#,
                OpClass::HeavyRead,
            ),
            (
                r#"{"id":1,"op":"session.login","actor":"uran","args":{}}"#,
                OpClass::Session,
            ),
            (
                r#"{"id":1,"op":"session.logout","actor":"uran","args":{"reason":"user","count":1}}"#,
                OpClass::Session,
            ),
            (
                r#"{"id":1,"op":"web.suppressed","actor":"uran","args":{"logins":1,"logouts":0,"views":0}}"#,
                OpClass::Session,
            ),
            (
                r#"{"id":1,"op":"web.view","actor":"uran","args":{"path":"/api/tasks","query":""}}"#,
                OpClass::View,
            ),
        ] {
            assert_eq!(OpClass::of(&parse(line)), class, "{line}");
        }
        assert_eq!(OpClass::HeavyRead.per_minute(), 30);
    }

    /// 繞過：沒有遮蔽的檔案內容不給 WebUI，指名加入的主機也一樣 (不能由那一台的回覆拿到)
    #[test]
    fn unmasked_files_never_reach_the_web() {
        let (_t, c) = ctx();
        let (m, l) = (Masker::new(&[]), Limiter::default());
        for host in ["", r#""host":"vm","#] {
            let line = format!(
                r#"{{"id":1,"op":"chats.file_read",{host}"actor":"uran","args":{{"id":"20000000-0000-4000-8000-000000000003","path":"/workspace/main/a.txt","part":0}}}}"#
            );
            let out = handle(&c, &m, &l, line.as_bytes());
            assert!(
                out.contains("not available to the WebUI") || out.contains("only for another computer"),
                "{out}"
            );
        }
    }

    /// 繞過：查看用光額度後，登入與登出仍會記錄；超過時寫一筆「已抑制」
    #[test]
    fn views_cannot_crowd_out_logins_and_overflow_is_recorded() {
        let (_t, c) = ctx();
        let m = Masker::new(&[]);
        let l = Limiter::default();
        let view = br#"{"id":1,"op":"web.view","actor":"uran","args":{"path":"/api/tasks","query":"status=open"}}"#;
        for _ in 0..OpClass::View.per_minute() {
            assert!(handle(&c, &m, &l, view).contains(r#""ok":true"#));
        }
        for _ in 0..5 {
            assert!(handle(&c, &m, &l, view).contains("too many requests"));
        }
        let login = br#"{"id":2,"op":"session.login","actor":"uran","args":{}}"#;
        assert!(handle(&c, &m, &l, login).contains(r#""ok":true"#));
        let logout = br#"{"id":3,"op":"session.logout","actor":"uran","args":{"reason":"idle","count":1}}"#;
        assert!(handle(&c, &m, &l, logout).contains(r#""ok":true"#));
        let audit = audit_lines(&c);
        // 跨分鐘時最多兩個視窗
        let n = audit.matches("web_view_suppressed").count();
        assert!((1..=2).contains(&n), "{audit}");
        assert!(audit.contains("\"event\":\"web_login\""));
        assert!(audit.contains("\"event\":\"web_logout\""));
    }

    #[test]
    fn limited_requests_never_reach_the_store() {
        let minute = || crate::time::now_ms().div_euclid(60_000);
        // 上限以整分鐘計：跨分鐘時重來 (測試並行時可能剛好跨過)
        for _ in 0..3 {
            let (_t, c) = ctx();
            let m = Masker::new(&[]);
            let l = Limiter::default();
            let line = br#"{"id":1,"op":"tasks.add","actor":"uran","args":{"title":"x","body":""}}"#;
            let start = minute();
            for _ in 0..60 {
                assert!(handle(&c, &m, &l, line).contains(r#""ok":true"#));
            }
            let limited = handle(&c, &m, &l, line);
            if minute() != start {
                continue;
            }
            assert!(limited.contains("too many requests"), "{limited}");
            assert_eq!(Store::open(&c.home).unwrap().list(true).unwrap().len(), 60);
            return;
        }
        panic!("every attempt crossed a minute");
    }

    #[test]
    fn long_lists_are_cut_by_size_not_failed() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let task = s.add("t", "", "user").unwrap();
        s.claim(task, "main").unwrap();
        // 每個 agent 額度用滿、2000 字 CJK 摘要，共 400 筆：遠超過一行 1 MiB
        let max = crate::tasks::MAX_PENDING_PER_AGENT;
        let quiet = s
            .request_approval(task, "quiet", "push", "q", &"問".repeat(2000), "")
            .unwrap();
        for a in 0..20 {
            for i in 0..max {
                s.request_approval(task, &format!("a{a}"), "push", &format!("h{i}"), &"摘".repeat(2000), "")
                    .unwrap();
            }
        }
        let r = call(
            &c,
            r#"{"id":1,"op":"approvals.list","actor":"uran","args":{"all":false}}"#,
        );
        assert_eq!(r["ok"], true, "{}", r["error"]);
        // 等待中的一筆都不少 (使用者才能決定每一筆)；放不下的摘要縮短並標示
        let list = r["result"].as_array().unwrap();
        assert_eq!(list.len() as i64, 20 * max + 1);
        assert!(r.to_string().len() < wire::MAX_LINE);
        let full = |v: &Value| v["summary"].as_str().unwrap().chars().count() == 2000;
        let cut = |v: &Value| {
            v["summary"]
                .as_str()
                .unwrap()
                .starts_with("ONLY the first 200 of 2000 characters")
        };
        assert!(list.iter().all(|v| full(v) || cut(v)));
        assert!(list.iter().any(cut));
        // 最舊、只有一筆的 agent 不受別人的數量影響：摘要是完整的
        let q = list.iter().find(|v| v["id"] == quiet).unwrap();
        assert!(full(q), "{q}");
        // 新到舊：最新的一筆在最前面
        assert_eq!(list[0]["id"], quiet + 20 * max);
        // 含已決定的清單：等待中的仍全部列出
        for i in 0..300 {
            let id = s
                .request_approval(task, "done", "push", &format!("d{i}"), "x", "")
                .unwrap();
            s.decide(id, false).unwrap();
        }
        let r = call(
            &c,
            r#"{"id":2,"op":"approvals.list","actor":"uran","args":{"all":true}}"#,
        );
        let list = r["result"].as_array().unwrap();
        let pending = list.iter().filter(|v| v["status"] == "pending").count();
        assert_eq!(pending as i64, 20 * max + 1);
    }

    #[test]
    fn host_audit_covers_the_last_days_times_24_hours() {
        let (_t, c) = ctx();
        let dir = c.home.path(crate::audit::HOST_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        let now = time::now_ms();
        let line = |ms: i64, n: u32| format!(r#"{{"ts":"{}","event":"e","n":{n}}}"#, time::rfc3339(ms));
        // 昨天的 UTC 日檔：一筆 1 小時前 (若現在剛過 UTC 午夜)、一筆 25 小時前
        let mut by_file: std::collections::BTreeMap<String, String> = Default::default();
        for (ms, n) in [(now - 3_600_000, 1), (now - 25 * 3_600_000, 2), (now - 60_000, 3)] {
            by_file
                .entry(time::date(ms))
                .or_default()
                .push_str(&(line(ms, n) + "\n"));
        }
        for (date, text) in by_file {
            std::fs::write(dir.join(format!("{date}.jsonl")), text).unwrap();
        }
        let r = call(
            &c,
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"host","days":1,"q":"","page":1,"size":50}}"#,
        );
        let sums: Vec<&str> = r["result"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["summary"].as_str().unwrap())
            .collect();
        assert_eq!(sums, ["n=3", "n=1"], "{r}");
        let r = call(
            &c,
            r#"{"id":2,"op":"audit.query","actor":"uran","args":{"source":"host","days":2,"q":"","page":1,"size":50}}"#,
        );
        assert_eq!(r["result"]["total"], 3, "{r}");
    }

    #[test]
    fn floods_of_other_users_do_not_hide_failures_for_the_real_account() {
        let (_t, c) = ctx();
        let m = Masker::new(&[]);
        let l = Limiter::default();
        for i in 0..40 {
            let line = format!(
                r#"{{"id":{i},"op":"login.failed","actor":"uran","args":{{"user":"bot{i:03}","failures":1}}}}"#
            );
            handle(&c, &m, &l, line.as_bytes());
        }
        // 其他帳號的名額已用光
        let r = handle(
            &c,
            &m,
            &l,
            br#"{"id":99,"op":"login.failed","actor":"uran","args":{"user":"bot999","failures":1}}"#,
        );
        assert!(r.contains("too many requests"), "{r}");
        // 設定的帳號 (uran) 仍會寫稽核
        let r = handle(
            &c,
            &m,
            &l,
            br#"{"id":100,"op":"login.failed","actor":"uran","args":{"user":"uran","failures":7}}"#,
        );
        assert!(r.contains(r#""ok":true"#), "{r}");
        assert!(audit_lines(&c).contains(r#""failures":7"#));
        // 被攻破的 titania 以設定帳號灌爆：每分鐘 20 筆，之後每分鐘只寫一筆「已抑制」
        for i in 0..1000 {
            let line =
                format!(r#"{{"id":{i},"op":"login.failed","actor":"uran","args":{{"user":"uran","failures":9}}}}"#);
            handle(&c, &m, &l, line.as_bytes());
        }
        let log = audit_lines(&c);
        // 跨分鐘時最多兩個視窗
        assert!(log.matches(r#""failures":9"#).count() <= 39, "at most 20 per minute");
        let suppressed = log.matches("web_login_failed_suppressed").count();
        assert!((1..=2).contains(&suppressed), "{suppressed}");
        // CSP 回報另外計數
        let r = handle(
            &c,
            &m,
            &l,
            br#"{"id":101,"op":"csp.report","actor":"uran","args":{"directive":"script-src"}}"#,
        );
        assert!(r.contains(r#""ok":true"#), "{r}");
    }

    #[test]
    fn open_agent_sessions_are_listed_without_tasks() {
        let (_t, c) = ctx();
        let dir = c.path(crate::home::STATE).join("sessions");
        std::fs::create_dir_all(&dir).unwrap();
        // 這個測試程序的 pid：存在
        std::fs::write(dir.join(std::process::id().to_string()), "agent test").unwrap();
        // 程序不存在的紀錄、auto 與編輯容器的紀錄、不合規則的名稱：都不列
        std::fs::write(dir.join("4000000000"), "agent ghost").unwrap();
        let r = call(&c, r#"{"id":1,"op":"agents.list","actor":"uran","args":{}}"#);
        // 設定沒有 Agent：建立 default (對話＋指揮)，稽核 agents create
        assert_eq!(r["result"][0]["name"], "default", "{r}");
        assert_eq!(r["result"][0]["modes"], json!(["coordinate"]), "{r}");
        assert!(audit_lines(&c).contains(r#""op":"create""#));
        let cfg = Config::load(&c.home).unwrap();
        assert_eq!(cfg.agents.keys().collect::<Vec<_>>(), ["default"]);
        assert_eq!(cfg.agents["default"].environment, "default");
        assert_eq!(
            json!(r["result"].as_array().unwrap()[1..]),
            json!([{"name":"test","state":"session","task_id":null,"task_title":null,"environment":"default",
                    "sessions":1,"stuck_task":null,"configured":false,"icon":null,"modes":[],"coordinates":[],
                    "thread_depth":1,"effort":null}]),
            "{r}"
        );
        for content in ["auto", "", "agent ../x", "agent Test", "agent test\nenv ../x"] {
            std::fs::write(dir.join(std::process::id().to_string()), content).unwrap();
            let r = call(&c, r#"{"id":2,"op":"agents.list","actor":"uran","args":{}}"#);
            assert_eq!(
                r["result"].as_array().unwrap().len(),
                1,
                "only default: {content:?}: {r}"
            );
        }
        // 有處理中的任務時為 working
        std::fs::write(dir.join(std::process::id().to_string()), "agent test").unwrap();
        let s = Store::open(&c.home).unwrap();
        let t = s.add("t", "", "user").unwrap();
        s.claim(t, "test").unwrap();
        let r = call(&c, r#"{"id":3,"op":"agents.list","actor":"uran","args":{}}"#);
        assert_eq!(r["result"][1]["state"], "working", "{r}");
        assert_eq!(r["result"].as_array().unwrap().len(), 2);
        // 刪到一個都不剩：下次讀清單時再建立
        let mut cfg = Config::load(&c.home).unwrap();
        cfg.agents.clear();
        cfg.save(&c.home).unwrap();
        call(&c, r#"{"id":4,"op":"agents.list","actor":"uran","args":{}}"#);
        assert!(Config::load(&c.home).unwrap().agents.contains_key("default"));
        // 已有 Agent：不建立
        let mut cfg = Config::load(&c.home).unwrap();
        cfg.agents.clear();
        cfg.agents.insert("solo".into(), Default::default());
        cfg.save(&c.home).unwrap();
        call(&c, r#"{"id":5,"op":"agents.list","actor":"uran","args":{}}"#);
        assert_eq!(
            Config::load(&c.home).unwrap().agents.keys().collect::<Vec<_>>(),
            ["solo"]
        );
    }

    // ---- 設定頁

    fn cfg_set(c: &Context, changes: Value) -> Value {
        let line = json!({"id": 1, "op": "config.set", "actor": "uran", "args": {"changes": changes}}).to_string();
        call(c, &line)
    }

    /// 一次填好並啟用 connector：表單的順序是「啟用」在最前面
    #[test]
    fn a_connector_is_enabled_in_the_same_save_as_its_fields() {
        let (_t, c) = ctx();
        let full = json!([
            {"key": "github.enabled", "value": true},
            {"key": "github.app_id", "value": 12345},
            {"key": "github.repos", "value": ["acme/app"]},
        ]);
        // 缺一項：整批不寫入
        let r = cfg_set(&c, json!([full[0], full[1]]));
        assert_eq!(r["error"], "github: set github.repos or github.owners", "{r}");
        assert_eq!(Config::load(&c.home).unwrap().github.app_id, 0);
        let line = json!({"id": 1, "op": "config.check", "actor": "uran", "args": {"changes": full}}).to_string();
        assert_eq!(call(&c, &line)["ok"], true);
        let r = cfg_set(&c, full);
        assert_eq!(r["result"]["saved"], 3, "{r}");
        let cfg = Config::load(&c.home).unwrap();
        assert!(cfg.github.enabled && cfg.github.app_id == 12345);
        // 啟用仍記為放寬
        let log = audit_lines(&c);
        let saved: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
        assert!(
            saved.to_string().contains(r#""key":"github.enabled","loosening":true"#),
            "{saved}"
        );
    }

    /// 只影響 managed-settings 的設定存檔後立即寫出：系統頁據此列出要套用的環境，之後重建的容器用新的設定
    #[test]
    fn saved_settings_reach_the_managed_settings() {
        let (_t, c) = ctx();
        let managed = || {
            let p = c.home.build_dir().join("config/managed-settings.json");
            let v: Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
            v["permissions"].clone()
        };
        let set = |v: &str| {
            let r = cfg_set(&c, json!([{"key": "agent.git_discard", "value": v}]));
            assert_eq!(r["ok"], true, "{r}");
        };
        set("deny");
        let denied = managed();
        set("ask");
        let asked = managed();
        assert_ne!(denied, asked);
        let has = |v: &Value, list: &str| v[list].to_string().contains("git reset --hard");
        assert!(has(&denied, "deny") && !has(&denied, "ask"), "{denied}");
        assert!(!has(&asked, "deny") && has(&asked, "ask"), "{asked}");
        // 收緊同樣立即寫出
        set("deny");
        assert_eq!(managed(), denied);
    }

    /// 條款風險：儲存前的檢查 (B) 與狀態 (A、C)，不寫入；判斷與 CLI 相同 (crate::terms)
    #[test]
    fn terms_check_and_status() {
        let (_t, c) = ctx();
        let check = |changes: Value| {
            let line =
                json!({"id": 1, "op": "config.check", "actor": "uran", "args": {"changes": changes}}).to_string();
            call(&c, &line)
        };
        let terms = || call(&c, r#"{"id":2,"op":"terms.get","actor":"uran","args":{}}"#)["result"].clone();
        assert_eq!(terms()["level"], "none");
        let r = cfg_set(&c, json!([{"key": "gitlab.trigger_users", "value": ["alice"]}]));
        assert_eq!(r["ok"], true, "{r}");
        let t = terms();
        assert_eq!(
            (t["level"].as_str(), t["auth"].as_str()),
            (Some("single"), Some("oauth")),
            "{t}"
        );
        assert_eq!(t["message"], crate::terms::SINGLE_MESSAGE);
        // 加人、類型名單換成別人：會停止；大小寫不同的同一人、加 bot：不會
        for (changes, want) in [
            (
                json!([{"key": "gitlab.trigger_users", "value": ["alice", "bob"]}]),
                true,
            ),
            (json!([{"key": "gitlab.mr.trigger_users", "value": ["carol"]}]), true),
            (
                json!([{"key": "gitlab.trigger_users", "value": ["alice", "ALICE"]}]),
                false,
            ),
            (
                json!([{"key": "gitlab.trigger_users", "value": ["alice"]}, {"key": "gitlab.issue.trigger_users", "value": ["Alice"]}]),
                false,
            ),
            // 信任的使用者不能觸發，不算人數
            (
                json!([{"key": "gitlab.trusted_users", "value": ["bob", "carol"]}, {"key": "gitlab.mr.trusted_users", "value": ["dave"]}]),
                false,
            ),
        ] {
            let r = check(changes.clone());
            assert_eq!(r["result"]["would_block"], want, "{changes} {r}");
            assert_eq!(r["result"]["message"].is_string(), want);
        }
        // 不寫入
        assert_eq!(terms()["level"], "single");
        // 格式錯誤、表外的鍵：拒絕
        assert!(check(json!([{"key": "gitlab.trigger_users", "value": ["a<b"]}]))["error"].is_string());
        assert!(check(json!([{"key": "web.port", "value": "1"}]))["ok"] != true);
        // 存成兩人：A (帳號以純文字放進訊息)
        assert_eq!(
            cfg_set(&c, json!([{"key": "gitlab.trigger_users", "value": ["alice", "bob"]}]))["ok"],
            true
        );
        let t = terms();
        assert_eq!(t["level"], "blocked");
        assert_eq!(t["people"], json!(["alice", "bob"]));
        assert!(t["message"].as_str().unwrap().contains("有 2 人可觸發：alice、bob"));
        // 設定 API key：A 消失 (沒有執行中的容器，不是 D)
        crate::secrets::set(&c.home, crate::terms::API_KEY_SECRET, "sk-ant-api03-zzzzzzzz").unwrap();
        let t = terms();
        assert_eq!(
            (t["level"].as_str(), t["auth"].as_str()),
            (Some("none"), Some("api_key")),
            "{t}"
        );
        assert!(!t.to_string().contains("sk-ant"));
        // API key 時加人不警告
        assert_eq!(
            check(json!([{"key": "gitlab.trigger_users", "value": ["alice", "bob", "carol"]}]))["result"]["would_block"],
            false
        );
    }

    fn config_entry(r: &Value, key: &str) -> Value {
        r["result"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["key"] == key)
            .cloned()
            .unwrap()
    }

    #[test]
    fn config_get_has_fixed_fields_and_no_secrets() {
        let (_t, c) = ctx();
        secrets::set(&c.home, "claude-oauth-token", "topsecretvalue").unwrap();
        let r = call(&c, r#"{"id":1,"op":"config.get","actor":"uran","args":{}}"#);
        assert_eq!(r["ok"], true, "{r}");
        assert!(!r.to_string().contains("topsecretvalue"));
        let entries = r["result"]["entries"].as_array().unwrap();
        assert_eq!(entries.len(), uran_web_proto::settings::SETTINGS.len());
        for e in entries {
            assert_eq!(e.as_object().unwrap().len(), 5, "{e}");
        }
        assert_eq!(
            config_entry(&r, "agent.memory"),
            json!({"key":"agent.memory","value":"8g","writable":true,"pending":false,"proposed":null})
        );
        assert_eq!(config_entry(&r, "engine")["value"], "auto");
        assert_eq!(config_entry(&r, "db.enabled")["value"], false);
        assert_eq!(config_entry(&r, "gitlab.mr.trigger_users")["value"], Value::Null);
        assert_eq!(
            config_entry(&r, "gitlab.repo_claude.keep")["value"],
            json!(["claude_md", "claude_rules"])
        );
        for ro in ["web.enabled", "web.port", "web.user", "agent.apt_packages"] {
            assert_eq!(config_entry(&r, ro)["writable"], false, "{ro}");
        }
        assert_eq!(config_entry(&r, "workspace")["writable"], true);
        assert!(
            config_entry(&r, "workspace")["value"]
                .as_str()
                .unwrap()
                .ends_with("uran-workspace")
        );
    }

    #[test]
    fn direct_keys_are_saved_with_loosening_in_the_audit() {
        let (_t, c) = ctx();
        let r = cfg_set(
            &c,
            json!([
                {"key": "agent.memory", "value": "16g"},
                {"key": "agent.npm_min_age_days", "value": 0},
                {"key": "gitlab.approval.push_ci", "value": "auto"},
                {"key": "db.enabled", "value": true},
                {"key": "engine", "value": "docker"},
                {"key": "gitlab.trigger_users", "value": ["alice", "bob"]}
            ]),
        );
        assert_eq!(r["result"], json!({"saved": 6, "proposed": 0}), "{r}");
        let cfg = Config::load(&c.home).unwrap();
        assert_eq!(cfg.agent.memory, "16g");
        assert_eq!(cfg.agent.npm_min_age_days, 0);
        assert_eq!(cfg.gitlab.approval.push_ci, "auto");
        assert!(cfg.db.enabled);
        assert_eq!(cfg.gitlab.trigger_users, ["alice", "bob"]);
        let log = audit_lines(&c);
        assert!(log.contains(r#""loosening":true"#), "{log}");
        assert!(
            log.contains(r#""key":"agent.memory","loosening":false,"new":"16g","old":"8g""#),
            "{log}"
        );
        assert!(
            log.contains(r#""key":"agent.npm_min_age_days","loosening":true"#),
            "{log}"
        );
        // unset (恢復預設)
        let r = cfg_set(&c, json!([{"key": "agent.memory", "value": null}]));
        assert_eq!(r["result"]["saved"], 1, "{r}");
        assert_eq!(Config::load(&c.home).unwrap().agent.memory, "8g");
        // 沒有變化：不寫檔、不寫稽核
        let before = audit_lines(&c).matches("settings_changed").count();
        let r = cfg_set(&c, json!([{"key": "agent.memory", "value": "8g"}]));
        assert_eq!(r["result"]["saved"], 0, "{r}");
        assert_eq!(audit_lines(&c).matches("settings_changed").count(), before);
    }

    #[test]
    fn read_only_unknown_and_invalid_keys_are_refused_without_partial_writes() {
        let (_t, c) = ctx();
        for bad in [
            json!([{"key": "web.port", "value": 2000}]),
            json!([{"key": "web.enabled", "value": false}]),
            json!([{"key": "web.user", "value": "admin"}]),
            json!([{"key": "web.user", "value": null}]),
            json!([{"key": "agent.apt_packages", "value": ["curl"]}]),
            json!([{"key": "agent.apt_packages", "value": null}]),
            json!([{"key": "gitlab.URL", "value": "https://a.example"}]),
            json!([{"key": "gitlab.url ", "value": "https://a.example"}]),
            json!([{"key": "gitlab..url", "value": "https://a.example"}]),
            json!([{"key": "gitlab.since", "value": "x"}]),
            json!([{"key": "network", "value": ["a.com"]}]),
            json!([{"key": "agent.memory", "value": 16}]),
            json!([{"key": "agent.memory", "value": "16x"}]),
            json!([{"key": "engine", "value": "Docker"}]),
            json!([{"key": "auto.max_agents", "value": 5}]),
            json!([{"key": "gitlab.url", "value": "http://a.example"}]),
            // 一個不合格：前面合格的也不寫
            json!([{"key": "agent.memory", "value": "4g"}, {"key": "web.port", "value": 2000}]),
            json!([{"key": "agent.memory", "value": "4g"}, {"key": "agent.cpus", "value": "0"}]),
        ] {
            let r = cfg_set(&c, bad.clone());
            assert_eq!(r["ok"], false, "{bad}: {r}");
        }
        let cfg = Config::load(&c.home).unwrap();
        assert_eq!(cfg, Config::default());
        assert!(!audit_lines_or_empty(&c).contains("settings_changed"));
        assert!(proposals::load(&c.home).unwrap().is_empty());
    }

    fn audit_lines_or_empty(c: &Context) -> String {
        if c.home.path(crate::audit::HOST_DIR).exists() {
            audit_lines(c)
        } else {
            String::new()
        }
    }

    #[test]
    fn unchanged_confirm_keys_are_not_proposed() {
        let (_t, c) = ctx();
        // 未設定時恢復預設、與目前值相同的網址：都不建提案
        let r = cfg_set(
            &c,
            json!([{"key": "workspace", "value": null}, {"key": "gitlab.url", "value": null}]),
        );
        assert_eq!(r["result"], json!({"saved": 0, "proposed": 0}), "{r}");
        assert!(proposals::load(&c.home).unwrap().is_empty());
    }

    #[test]
    fn confirm_keys_become_proposals_that_can_be_cancelled() {
        let (t, c) = ctx();
        let ws = t.path().canonicalize().unwrap().join("work");
        let r = cfg_set(
            &c,
            json!([
                {"key": "gitlab.url", "value": "https://gitlab.corp.example"},
                {"key": "workspace", "value": ws.display().to_string()},
                {"key": "agent.cpus", "value": "2"}
            ]),
        );
        assert_eq!(r["result"], json!({"saved": 1, "proposed": 2}), "{r}");
        let cfg = Config::load(&c.home).unwrap();
        assert_eq!(cfg.gitlab.url, "", "not applied from the web");
        assert_eq!(cfg.workspace, None);
        assert_eq!(cfg.agent.cpus, "2");
        // 存檔後才存提案：仍然有效
        let r = call(&c, r#"{"id":1,"op":"config.get","actor":"uran","args":{}}"#);
        assert_eq!(config_entry(&r, "gitlab.url")["pending"], true, "{r}");
        assert_eq!(config_entry(&r, "workspace")["pending"], true);
        assert_eq!(config_entry(&r, "gitlab.url")["value"], "");
        // 提議的值 (目前值不變)；沒有提案的鍵為 null
        assert_eq!(
            config_entry(&r, "gitlab.url")["proposed"],
            "https://gitlab.corp.example"
        );
        assert_eq!(config_entry(&r, "workspace")["proposed"], ws.display().to_string());
        assert_eq!(config_entry(&r, "agent.cpus")["proposed"], Value::Null);
        // 取消
        let r = call(
            &c,
            r#"{"id":2,"op":"config.cancel","actor":"uran","args":{"key":"gitlab.url"}}"#,
        );
        assert_eq!(r["ok"], true, "{r}");
        let r = call(
            &c,
            r#"{"id":3,"op":"config.cancel","actor":"uran","args":{"key":"gitlab.url"}}"#,
        );
        assert_eq!(r["ok"], false);
        let r = call(
            &c,
            r#"{"id":4,"op":"config.cancel","actor":"uran","args":{"key":"agent.cpus"}}"#,
        );
        assert_eq!(r["ok"], false);
        // 之後其他設定改變 (例如 Auto 執行中核准套件)：workspace 的提案仍有效
        cfg_set(&c, json!([{"key": "agent.cpus", "value": "3"}]));
        let r = call(&c, r#"{"id":5,"op":"config.get","actor":"uran","args":{}}"#);
        assert_eq!(config_entry(&r, "workspace")["pending"], true, "{r}");
        // workspace 本身改變 (例如在終端機 `uran config set`)：作廢
        let mut cfg = Config::load(&c.home).unwrap();
        cfg.workspace = Some(t.path().join("other").display().to_string());
        cfg.save(&c.home).unwrap();
        let r = call(&c, r#"{"id":6,"op":"config.get","actor":"uran","args":{}}"#);
        assert_eq!(config_entry(&r, "workspace")["pending"], false, "{r}");
        assert_eq!(config_entry(&r, "workspace")["proposed"], Value::Null, "{r}");
        // 恢復預設的提案：pending 但沒有值
        let mut cfg = Config::load(&c.home).unwrap();
        cfg.gitlab.url = "https://gitlab.corp.example".into();
        cfg.save(&c.home).unwrap();
        let r = cfg_set(&c, json!([{"key": "gitlab.url", "value": null}]));
        assert_eq!(r["result"], json!({"saved": 0, "proposed": 1}), "{r}");
        let r = call(&c, r#"{"id":7,"op":"config.get","actor":"uran","args":{}}"#);
        assert_eq!(config_entry(&r, "gitlab.url")["pending"], true, "{r}");
        assert_eq!(config_entry(&r, "gitlab.url")["proposed"], Value::Null, "{r}");
        // 提議的值也遮蔽秘密
        let r = cfg_set(
            &c,
            json!([{"key": "gitlab.url", "value": "https://topsecretvalue.example"}]),
        );
        assert_eq!(r["ok"], true, "{r}");
        let r = call(&c, r#"{"id":8,"op":"config.get","actor":"uran","args":{}}"#);
        assert_eq!(config_entry(&r, "gitlab.url")["pending"], true, "{r}");
        assert!(!r.to_string().contains("topsecretvalue"), "{r}");
        let log = audit_lines(&c);
        assert!(
            log.contains(r#""op":"propose""#) && log.contains(r#""op":"cancel""#),
            "{log}"
        );
        // 不合格的 workspace (相對路徑、系統目錄) 不會成為提案
        for bad in ["relative/path", "/etc", "/"] {
            let r = cfg_set(&c, json!([{"key": "workspace", "value": bad}]));
            assert_eq!(r["ok"], false, "{bad}");
        }
    }

    #[test]
    fn secrets_are_written_masked_and_never_echoed() {
        let (_t, c) = ctx();
        let m = Masker::new(&[]);
        let l = Limiter::default();
        let set = |name: &str, value: &str| {
            let line = json!({"id": 1, "op": "secrets.set", "actor": "uran", "args": {"name": name, "value": value}})
                .to_string();
            serde_json::from_str::<Value>(&handle(&c, &m, &l, line.as_bytes())).unwrap()
        };
        let r = set("gitlab-bot-token", "glpat-newsecretvalue");
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(
            secrets::get(&c.home, "gitlab-bot-token").unwrap().as_deref(),
            Some("glpat-newsecretvalue")
        );
        // 立即遮蔽新值
        assert_eq!(m.text("x glpat-newsecretvalue y", 100), "x [secret] y");
        let log = audit_lines(&c);
        assert!(
            log.contains(r#""name":"gitlab-bot-token""#) && !log.contains("glpat-newsecretvalue"),
            "{log}"
        );
        // 覆蓋已設定的值也直接寫入
        assert_eq!(set("gitlab-bot-token", "glpat-replacedvalue")["ok"], true);
        assert_eq!(
            secrets::get(&c.home, "gitlab-bot-token").unwrap().as_deref(),
            Some("glpat-replacedvalue")
        );
        // 名稱白名單外、值不合格：拒絕且不回顯
        for (name, value) in [
            ("db-password", "abcdefghijkl"),
            ("db-agent-password", "abcdefghijkl"),
            ("web-password", "abcdefghijkl"),
            ("GitHub", "abcdefghijkl"),
            ("github", "abcdefghijkl"),
            ("claude-oauth-token", "has space inside"),
            ("claude-oauth-token", "tab\tinside!!"),
        ] {
            let r = set(name, value);
            assert_eq!(r["ok"], false, "{name}");
            assert!(!r.to_string().contains(value), "{r}");
        }
        assert!(!secrets::is_set(&c.home, "db-password").unwrap());
    }

    #[test]
    fn secret_writes_are_limited_to_five_per_minute() {
        let (_t, c) = ctx();
        let m = Masker::new(&[]);
        let l = Limiter::default();
        let line =
            br#"{"id":1,"op":"secrets.set","actor":"uran","args":{"name":"claude-oauth-token","value":"sk-abcdefgh"}}"#;
        for _ in 0..5 {
            assert!(handle(&c, &m, &l, line).contains(r#""ok":true"#));
        }
        assert!(handle(&c, &m, &l, line).contains("too many requests"));
        // 其他寫入不受影響
        let task = br#"{"id":2,"op":"tasks.add","actor":"uran","args":{"title":"x","body":""}}"#;
        assert!(handle(&c, &m, &l, task).contains(r#""ok":true"#));
        assert_eq!(OpClass::Secret.per_minute(), 5);
    }

    // ---- 系統、auto、學習模式、稽核頁、WebUI 事件

    fn enable_gitlab(c: &mut Context) {
        let mut cfg = Config::load(&c.home).unwrap();
        cfg.gitlab.enabled = true;
        cfg.gitlab.url = "https://gitlab.example.com".into();
        cfg.gitlab.trigger_users = vec!["alice".into()];
        cfg.gitlab.bot_username = "uran-bot".into();
        cfg.gitlab.projects = vec![crate::config::ProjectRef::Path("g/p".into())];
        cfg.save(&c.home).unwrap();
        c.cfg = cfg;
    }

    /// 關掉的內建 tool：存進設定、agents.get 回傳；關掉不是放寬、重新打開是放寬；不認得的名稱拒絕且設定不變
    #[test]
    fn agents_save_disabled_tools() {
        let (_t, c) = ctx();
        let save = |tools: Value| {
            let line = json!({"id": 1, "op": "agents.save", "actor": "uran", "args": {
                "name": "main", "environment": "default", "model": null, "permission_mode": null,
                "coordinates": [], "disabled_tools": tools}});
            call(&c, &line.to_string())
        };
        let loosening = || {
            audit_lines(&c)
                .lines()
                .rev()
                .find(|l| l.contains("settings_changed"))
                .unwrap()
                .contains(r#""loosening":true"#)
        };
        assert_eq!(save(json!(["WebFetch", "Agent"]))["ok"], true);
        assert!(!loosening());
        assert_eq!(
            Config::load(&c.home).unwrap().agents["main"].disabled_tools,
            ["WebFetch", "Agent"]
        );
        let got = call(
            &c,
            r#"{"id":2,"op":"agents.get","actor":"uran","args":{"name":"main"}}"#,
        );
        assert_eq!(got["result"]["disabled_tools"], json!(["WebFetch", "Agent"]), "{got}");
        assert_eq!(save(json!(["WebFetch"]))["ok"], true);
        assert!(loosening(), "Agent is enabled again");
        for bad in [
            json!(["webfetch"]),
            json!(["Bash(rm *)"]),
            json!(["*"]),
            json!(["Read", "Read"]),
        ] {
            assert!(save(bad.clone())["error"].is_string(), "{bad}");
        }
        assert_eq!(
            Config::load(&c.home).unwrap().agents["main"].disabled_tools,
            ["WebFetch"]
        );
    }

    /// Agent 的模型與 permission mode：存檔、清除；非法模型 (選項、大小寫)、bypassPermissions 與變形、
    /// 已移除的監督欄位都拒絕且不改設定；permission mode 放寬時稽核記 loosening，只改模型時不記
    #[test]
    fn agents_save_sets_model_and_permission_mode() {
        let (_t, c) = ctx();
        let save_mode = |name: &str, model: Value, mode: Value| {
            let line = json!({"id": 1, "op": "agents.save", "actor": "uran", "args": {
                "name": name, "environment": "default",
                "model": model, "permission_mode": mode, "coordinates": []}});
            call(&c, &line.to_string())
        };
        let save = |name: &str, model: Value| save_mode(name, model, Value::Null);
        let loosening = || {
            audit_lines(&c)
                .lines()
                .rev()
                .find(|l| l.contains("settings_changed"))
                .unwrap()
                .contains(r#""loosening":true"#)
        };
        assert_eq!(save("boss", json!("opus"))["ok"], true);
        assert_eq!(
            Config::load(&c.home).unwrap().agents["boss"].model.as_deref(),
            Some("opus")
        );
        // 只改模型：不是放寬
        assert_eq!(save("boss", json!("sonnet"))["ok"], true);
        assert!(!loosening());
        // permission mode：plan 收緊、auto 放寬；bypassPermissions 與變形拒絕，設定不變
        assert_eq!(save_mode("boss", json!("sonnet"), json!("plan"))["ok"], true);
        assert!(!loosening());
        assert_eq!(save_mode("boss", json!("sonnet"), json!("auto"))["ok"], true);
        assert!(loosening());
        let before = std::fs::read_to_string(c.home.path("settings.toml")).unwrap();
        for bad in ["bypassPermissions", "BypassPermissions", "acceptedits"] {
            assert!(
                save_mode("boss", json!("sonnet"), json!(bad))["error"].is_string(),
                "{bad}"
            );
        }
        for (model, why) in [
            (json!("--dangerously-skip-permissions"), "option as model"),
            (json!("Opus"), "upper case model"),
        ] {
            let r = save("x", model);
            assert!(r["ok"] != true && r["error"].is_string(), "{why}: {r}");
        }
        let removed = json!({"id": 1, "op": "agents.save", "actor": "uran", "args": {
            "name": "boss", "environment": "default", "model": null, "permission_mode": null,
            "supervises": ["x"], "supervisors": [], "coordinates": []}});
        assert!(call(&c, &removed.to_string())["error"].is_string(), "removed fields");
        assert_eq!(std::fs::read_to_string(c.home.path("settings.toml")).unwrap(), before);
        // 清除
        assert_eq!(save("boss", Value::Null)["ok"], true);
        let cfg = Config::load(&c.home).unwrap();
        assert!(cfg.agents["boss"].model.is_none() && cfg.agents["boss"].permission_mode.is_none());
    }

    /// 工作模式、指揮範圍、Thread 層數、effort：存檔與讀回；開模式、改成 `*`、層數變大記 loosening，關掉不記；
    /// 不存在的 Agent、列自己、`*` 混在清單拒絕且不改設定
    #[test]
    fn agents_save_sets_modes() {
        let (_t, c) = ctx();
        let save = |name: &str, extra: Value| {
            let mut args = json!({"name": name, "environment": "default", "model": null, "permission_mode": null,
                                  "coordinates": []});
            for (k, v) in extra.as_object().unwrap() {
                args[k] = v.clone();
            }
            call(
                &c,
                &json!({"id": 1, "op": "agents.save", "actor": "uran", "args": args}).to_string(),
            )
        };
        let loosening = || {
            audit_lines(&c)
                .lines()
                .rev()
                .find(|l| l.contains("settings_changed"))
                .unwrap()
                .contains(r#""loosening":true"#)
        };
        assert_eq!(save("dev", json!({}))["ok"], true);
        assert!(!loosening(), "a new agent with only chat");
        assert_eq!(save("lead", json!({"modes": ["coordinate"]}))["ok"], true);
        assert!(loosening(), "coordinate on");
        assert_eq!(
            save("lead", json!({"modes": ["coordinate"], "coordinates": ["dev"]}))["ok"],
            true
        );
        assert!(loosening(), "one more agent");
        assert_eq!(
            save("lead", json!({"modes": ["coordinate"], "coordinates": ["*"]}))["ok"],
            true
        );
        assert!(loosening(), "all agents");
        assert_eq!(
            save(
                "lead",
                json!({"modes": ["coordinate"], "coordinates": ["*"], "thread_depth": 2})
            )["ok"],
            true
        );
        assert!(loosening(), "deeper");
        assert_eq!(
            save(
                "lead",
                json!({"modes": ["coordinate", "tasks"], "coordinates": ["*"], "thread_depth": 2,
                                "effort": "high"})
            )["ok"],
            true
        );
        assert!(loosening(), "tasks on");
        let r = call(
            &c,
            r#"{"id":2,"op":"agents.get","actor":"uran","args":{"name":"lead"}}"#,
        );
        let got = &r["result"];
        assert_eq!(
            (&got["modes"], &got["coordinates"], &got["thread_depth"], &got["effort"]),
            (
                &json!(["coordinate", "tasks"]),
                &json!(["*"]),
                &json!(2),
                &json!("high")
            ),
            "{r}"
        );
        let list = call(&c, r#"{"id":3,"op":"agents.list","actor":"uran","args":{}}"#);
        let lead = list["result"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == "lead")
            .unwrap();
        assert_eq!(
            (
                &lead["modes"],
                &lead["coordinates"],
                &lead["thread_depth"],
                &lead["effort"]
            ),
            (
                &json!(["coordinate", "tasks"]),
                &json!(["*"]),
                &json!(2),
                &json!("high")
            )
        );
        assert_eq!(
            save("lead", json!({"modes": ["coordinate"], "coordinates": ["dev"]}))["ok"],
            true
        );
        assert!(!loosening(), "narrower");
        // 交接檔案：省略時保留，多了對象是放寬
        assert_eq!(save("lead", json!({"handoff_to": ["dev"]}))["ok"], true);
        assert!(loosening(), "may hand files to dev");
        assert_eq!(save("lead", json!({}))["ok"], true);
        let r = call(
            &c,
            r#"{"id":4,"op":"agents.get","actor":"uran","args":{"name":"lead"}}"#,
        );
        assert_eq!(r["result"]["handoff_to"], json!(["dev"]), "kept when omitted");
        // MCP Server：只能是所在 Environment 的；省略時保留，多了是放寬
        let add = |name: &str| {
            let args =
                json!({"environment": "default", "name": name, "url": "https://mcp.example.com/", "secret": null});
            let line = json!({"id": 1, "op": "mcp.add", "actor": "uran", "args": args}).to_string();
            assert_eq!(call(&c, &line)["ok"], true);
        };
        add("sentry");
        add("notion");
        assert_eq!(save("lead", json!({"mcp": ["sentry"]}))["ok"], true);
        assert!(loosening(), "may use sentry");
        assert_eq!(save("lead", json!({}))["ok"], true);
        assert!(!loosening());
        let mcp = || Config::load_readonly(&c.home).unwrap().agents["lead"].mcp.clone();
        assert_eq!(mcp(), ["sentry"], "kept when omitted");
        for bad in [
            json!(["ghost"]),
            json!(["*"]),
            json!(["uran"]),
            json!(["sentry", "sentry"]),
            json!(null),
        ] {
            assert_eq!(save("lead", json!({"mcp": bad}))["ok"], false);
        }
        assert_eq!(mcp(), ["sentry"]);
        assert_eq!(save("lead", json!({"mcp": []}))["ok"], true);
        assert!(!loosening() && mcp().is_empty());
        assert_eq!(save("lead", json!({"handoff_to": ["*"]}))["ok"], true);
        assert!(loosening(), "all agents");
        assert_eq!(save("lead", json!({"handoff_to": ["dev"]}))["ok"], true);
        assert!(!loosening(), "narrower");
        let before = std::fs::read_to_string(c.home.path("settings.toml")).unwrap();
        for bad in [
            json!({"coordinates": ["ghost"]}),
            json!({"coordinates": ["lead"]}),
            json!({"coordinates": ["*", "dev"]}),
            json!({"handoff_to": ["ghost"]}),
            json!({"handoff_to": ["lead"]}),
            json!({"handoff_to": ["*", "dev"]}),
            json!({"handoff_to": ["dev", "dev"]}),
            json!({"handoff_to": null}),
            json!({"modes": ["Tasks"]}),
            json!({"modes": ["tasks", "tasks"]}),
            json!({"thread_depth": 4}),
            json!({"effort": "ultra"}),
        ] {
            assert!(save("lead", bad.clone())["error"].is_string(), "{bad}");
        }
        assert_eq!(std::fs::read_to_string(c.home.path("settings.toml")).unwrap(), before);
    }

    /// WebUI 的轉移：Thread 的任務拒絕並說明 (跟著 Thread)，任務不變、不寫稽核；對方沒開任務佇列時拒絕；其他任務照常轉移
    #[test]
    fn tasks_transfer_keeps_thread_tasks() {
        let (_t, c) = ctx();
        let mut cfg = Config::load(&c.home).unwrap();
        for n in ["dev", "web"] {
            cfg.agents.insert(
                n.into(),
                crate::agents::AgentEntry {
                    modes: vec!["tasks".into()],
                    ..Default::default()
                },
            );
        }
        cfg.save(&c.home).unwrap();
        let s = Store::open(&c.home).unwrap();
        let lead = "00000000-0000-4000-8000-000000000001";
        s.chat_create(lead, "web", "default", "web", None, "lead").unwrap();
        let th = s
            .thread_spawn(
                &Default::default(),
                &crate::tasks::chats::NewThread {
                    id: "00000000-0000-4000-8000-000000000002",
                    agent: "dev",
                    environment: "default",
                    parent: lead,
                    title: "fix",
                    depth: 1,
                    task: Some(crate::tasks::chats::ThreadTask {
                        title: "fix",
                        body: "fix it",
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                "fix it",
                "web",
            )
            .unwrap();
        let task = th.task_id.unwrap();
        let transfer = |id: i64, to: &str| {
            call(
                &c,
                &json!({"id": 1, "op": "tasks.transfer", "actor": "uran", "args": {"id": id, "to": to}}).to_string(),
            )
        };
        let audit = audit_lines(&c);
        let r = transfer(task, "web");
        assert!(
            r["error"].as_str().is_some_and(|e| e.contains("belongs to a thread")),
            "{r}"
        );
        let t = s.get(task).unwrap().unwrap();
        assert_eq!(
            (t.status, t.claimed_by.as_deref()),
            (crate::tasks::Status::Claimed, Some("dev"))
        );
        assert_eq!(audit_lines(&c), audit, "nothing is audited");
        let other = s.add("x", "", "user").unwrap();
        s.claim(other, "dev").unwrap();
        // 對方沒開任務佇列：拒絕、不寫稽核 (繞過接單的限制)；設定外的名稱、大小寫變形也拒絕
        let mut cfg = Config::load(&c.home).unwrap();
        cfg.agents.insert("idle".into(), crate::agents::AgentEntry::default());
        cfg.save(&c.home).unwrap();
        let audit = audit_lines(&c);
        let r = transfer(other, "idle");
        assert!(r["error"].as_str().is_some_and(|e| e.contains("task queue off")), "{r}");
        for to in ["ghost", "Web", "web "] {
            assert!(transfer(other, to)["error"].is_string(), "{to}");
        }
        assert_eq!(audit_lines(&c), audit);
        assert_eq!(s.get(other).unwrap().unwrap().claimed_by.as_deref(), Some("dev"));
        assert_eq!(transfer(other, "web")["ok"], true);
        assert_eq!(s.get(other).unwrap().unwrap().assignee.as_deref(), Some("web"));
    }

    /// 檔案放在哪裡：省略保留原值，只收 `mac`、`vm`；存檔後要重新啟動 (要套用的內容改變)，搬完後與之前相同；
    /// 詳細資料列出設定的與實際的位置、沒搬成的原因
    #[test]
    fn agents_save_and_show_where_the_files_are() {
        use super::super::daemon::wanted_stamp;
        let (_t, c) = ctx();
        let save = |extra: Value| {
            let mut args = json!({"name": "dev2", "environment": "default", "model": "opus", "permission_mode": null,
                                  "coordinates": []});
            for (k, v) in extra.as_object().unwrap() {
                args[k] = v.clone();
            }
            call(
                &c,
                &json!({"id": 1, "op": "agents.save", "actor": "uran", "args": args}).to_string(),
            )
        };
        let load = || Config::load(&c.home).unwrap();
        assert_eq!(save(json!({}))["ok"], true);
        let before = wanted_stamp(&c.home, &load()).unwrap();
        for bad in [json!("VM"), json!("linux"), json!(""), json!(null), json!(true)] {
            assert!(save(json!({"files": bad}))["error"].is_string(), "{bad}");
        }
        assert_eq!(save(json!({"files": "vm"}))["ok"], true);
        assert_eq!(save(json!({}))["ok"], true);
        assert_eq!(load().agents["dev2"].files, crate::agents::Files::Vm);
        assert_ne!(wanted_stamp(&c.home, &load()).unwrap(), before);
        let detail = || {
            call(
                &c,
                r#"{"id":1,"op":"agents.get","actor":"uran","args":{"name":"dev2"}}"#,
            )["result"]["files"]
                .clone()
        };
        let mut s = crate::vm_files::State::default();
        s.problems.insert("dev2".into(), "A.md and a.md".into());
        crate::vm_files::save(&c.home, &s).unwrap();
        assert_eq!(
            detail(),
            json!({"want": "vm", "now": "mac", "problem": "A.md and a.md"})
        );
        let s = crate::vm_files::State {
            agents: crate::vm_files::placed(&["dev2"]),
            ..Default::default()
        };
        crate::vm_files::save(&c.home, &s).unwrap();
        assert_eq!(wanted_stamp(&c.home, &load()).unwrap(), before);
        assert_eq!(detail(), json!({"want": "vm", "now": "vm"}));
        assert_eq!(save(json!({"files": "mac"}))["ok"], true);
        assert_eq!(detail(), json!({"want": "mac", "now": "vm"}));
        crate::vm_files::save(&c.home, &Default::default()).unwrap();
        assert_eq!(detail().is_null(), !cfg!(target_os = "macos"));
    }

    /// 只改模型 (WebUI 只在改過時送 modes、thread_depth、effort)：省略的三者保留原值，不關掉指揮與任務佇列；
    /// 有送時才改 (effort 的 null 為清除)；之後再變寬仍記 loosening
    #[test]
    fn agents_save_keeps_omitted_modes() {
        let (_t, c) = ctx();
        let save = |extra: Value| {
            let mut args = json!({"name": "lead", "environment": "default", "model": null, "permission_mode": null,
                                  "coordinates": []});
            for (k, v) in extra.as_object().unwrap() {
                args[k] = v.clone();
            }
            call(
                &c,
                &json!({"id": 1, "op": "agents.save", "actor": "uran", "args": args}).to_string(),
            )
        };
        let loosening = || {
            audit_lines(&c)
                .lines()
                .rev()
                .find(|l| l.contains("settings_changed"))
                .unwrap()
                .contains(r#""loosening":true"#)
        };
        let saved = || {
            let a = Config::load(&c.home).unwrap().agents["lead"].clone();
            (a.modes, a.thread_depth, a.effort, a.model)
        };
        assert_eq!(
            save(json!({"modes": ["coordinate", "tasks"], "thread_depth": 2, "effort": "high"}))["ok"],
            true
        );
        let on = (
            vec!["coordinate".to_string(), "tasks".to_string()],
            2,
            Some("high".to_string()),
            None,
        );
        assert_eq!(saved(), on);
        // 只改模型：三者不變、不是放寬
        assert_eq!(save(json!({"model": "sonnet"}))["ok"], true);
        assert_eq!(saved(), (on.0.clone(), on.1, on.2.clone(), Some("sonnet".to_string())));
        assert!(!loosening(), "model only");
        // 有送才改：關掉任務佇列、層數變小、effort 清除 (null)
        assert_eq!(
            save(json!({"model": "sonnet", "modes": ["coordinate"], "thread_depth": 1, "effort": null}))["ok"],
            true
        );
        assert_eq!(
            saved(),
            (vec!["coordinate".to_string()], 1, None, Some("sonnet".to_string()))
        );
        assert!(!loosening(), "narrower");
        // 再改模型：仍保留 (清除後的 effort 也不會變回來)
        assert_eq!(save(json!({"model": "opus"}))["ok"], true);
        assert_eq!(
            saved(),
            (vec!["coordinate".to_string()], 1, None, Some("opus".to_string()))
        );
        // 變寬仍記 loosening：只送層數、只送模式
        assert_eq!(save(json!({"model": "opus", "thread_depth": 3}))["ok"], true);
        assert!(loosening(), "deeper");
        assert_eq!(saved().1, 3);
        assert_eq!(
            save(json!({"model": "opus", "modes": ["coordinate", "tasks"]}))["ok"],
            true
        );
        assert!(loosening(), "tasks on");
        assert_eq!(saved().0, ["coordinate", "tasks"]);
        // 新建時省略為預設 (只有對話、1 層)
        let new = call(
            &c,
            &json!({"id": 1, "op": "agents.save", "actor": "uran", "args": {
                "name": "fresh", "environment": "default", "model": null, "permission_mode": null, "coordinates": []}})
            .to_string(),
        );
        assert_eq!(new["ok"], true);
        let fresh = Config::load(&c.home).unwrap().agents["fresh"].clone();
        assert_eq!((fresh.modes.len(), fresh.thread_depth, fresh.effort), (0, 1, None));
    }

    /// 等待中的核准上限：agents.save 省略保留、`null` 回到預設；提高記 loosening；範圍外與型別混淆拒絕且設定不變
    #[test]
    fn agents_save_sets_pending_limits() {
        let (_t, c) = ctx();
        let save = |extra: Value| {
            let mut args = json!({"name": "lead", "environment": "default", "model": null, "permission_mode": null,
                                  "coordinates": []});
            for (k, v) in extra.as_object().unwrap() {
                args[k] = v.clone();
            }
            call(
                &c,
                &json!({"id": 1, "op": "agents.save", "actor": "uran", "args": args}).to_string(),
            )
        };
        let looser = || {
            audit_lines(&c)
                .lines()
                .rfind(|l| l.contains("settings_changed"))
                .unwrap()
                .contains(r#""loosening":true"#)
        };
        let limits = || {
            let r = call(
                &c,
                r#"{"id":2,"op":"agents.get","actor":"uran","args":{"name":"lead"}}"#,
            );
            (
                r["result"]["pending_approvals"].clone(),
                r["result"]["pending_per_action"].clone(),
            )
        };
        for (args, want, loosening) in [
            (json!({}), (Value::Null, Value::Null), false),
            (json!({"pending_approvals": 50}), (json!(50), Value::Null), true),
            (json!({"model": "opus"}), (json!(50), Value::Null), false),
            (json!({"pending_per_action": 1}), (json!(50), json!(1)), false),
            (json!({"pending_per_action": null}), (json!(50), Value::Null), true),
            (json!({"pending_approvals": null}), (Value::Null, Value::Null), false),
        ] {
            assert_eq!(save(args.clone())["ok"], true, "{args}");
            assert_eq!((limits(), looser()), (want, loosening), "{args}");
        }
        for bad in [
            json!(0),
            json!(-1),
            json!(101),
            json!(300),
            json!(20.5),
            json!("20"),
            json!(true),
            json!([20]),
        ] {
            assert_eq!(save(json!({"pending_approvals": bad}))["ok"], false, "{bad}");
        }
        assert_eq!(save(json!({"pending_per_action": 21}))["ok"], false);
        assert_eq!(limits(), (Value::Null, Value::Null));
    }

    /// 追認、檢討的開關：預設開，省略時保留；兩個方向都不是放寬；布林以外的拒絕且設定不變
    #[test]
    fn agents_save_sets_confirm_later_and_retro() {
        let (_t, c) = ctx();
        let save = |extra: Value| {
            let mut args = json!({"name": "lead", "environment": "default", "model": null, "permission_mode": null,
                                  "coordinates": []});
            for (k, v) in extra.as_object().unwrap() {
                args[k] = v.clone();
            }
            call(
                &c,
                &json!({"id": 1, "op": "agents.save", "actor": "uran", "args": args}).to_string(),
            )["ok"]
                .clone()
        };
        let get = r#"{"id":2,"op":"agents.get","actor":"uran","args":{"name":"lead"}}"#;
        let on = |key: &str| call(&c, get)["result"][key].clone();
        for (args, want) in [
            (json!({}), [true, true]),
            (json!({"confirm_later": false}), [false, true]),
            (json!({"retro": false}), [false, false]),
            (json!({"model": "opus"}), [false, false]),
            (json!({"confirm_later": true, "retro": true}), [true, true]),
        ] {
            assert_eq!(save(args.clone()), true, "{args}");
            assert_eq!([on("confirm_later"), on("retro")], want, "{args}");
        }
        assert!(!audit_lines(&c).contains(r#""loosening":true"#));
        for bad in [json!("false"), json!(0), json!([])] {
            assert_eq!(save(json!({"confirm_later": bad})), false, "{bad}");
            assert_eq!(save(json!({"retro": bad})), false, "{bad}");
        }
        assert_eq!([on("confirm_later"), on("retro")], [true, true]);
        // 其他預設開的開關：各自獨立，省略時保留
        const KEYS: [&str; 7] = [
            "tune_self",
            "propose_setting",
            "draft_issue",
            "request_learn_mode",
            "uran_skill",
            "browse",
            "learn_flows",
        ];
        let all = || KEYS.map(|k| on(k) == json!(true));
        assert_eq!(all(), [true; 7]);
        for (i, key) in KEYS.iter().enumerate() {
            assert_eq!(save(json!({*key: false})), true, "{key}");
            assert_eq!(save(json!({"model": "opus"})), true);
            assert_eq!(all(), std::array::from_fn(|j| i != j), "{key}");
            assert_eq!(save(json!({*key: "true"})), false, "{key}");
            assert_eq!(save(json!({*key: true})), true, "{key}");
        }
        assert_eq!(all(), [true; 7]);
        assert!(!audit_lines(&c).contains(r#""loosening":true"#));
    }

    /// 頭像的顏色與樣式：省略保留，null 回到由名稱決定；清單外的拒絕且設定不變；都不是放寬
    #[test]
    fn agents_save_sets_the_avatar() {
        let (_t, c) = ctx();
        let save = |extra: Value| {
            let mut args = json!({"name": "lead", "environment": "default", "model": null, "permission_mode": null,
                                  "coordinates": []});
            for (k, v) in extra.as_object().unwrap() {
                args[k] = v.clone();
            }
            call(
                &c,
                &json!({"id": 1, "op": "agents.save", "actor": "uran", "args": args}).to_string(),
            )["ok"]
                .clone()
        };
        let look = |v: &Value| (v["color"].clone(), v["icon_only"].clone());
        let get = || {
            let detail = call(
                &c,
                r#"{"id":2,"op":"agents.get","actor":"uran","args":{"name":"lead"}}"#,
            );
            let list = call(&c, r#"{"id":3,"op":"agents.list","actor":"uran","args":{}}"#);
            let row = list["result"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["name"] == "lead")
                .unwrap();
            assert_eq!(look(&detail["result"]), look(row));
            look(row)
        };
        for (args, want) in [
            (json!({}), (Value::Null, Value::Null)),
            (json!({"color": "sky", "icon_only": true}), (json!("sky"), json!(true))),
            (json!({"model": "opus"}), (json!("sky"), json!(true))),
            (json!({"icon_only": false}), (json!("sky"), Value::Null)),
            (json!({"color": null}), (Value::Null, Value::Null)),
        ] {
            assert_eq!(save(args.clone()), true, "{args}");
            assert_eq!(get(), want, "{args}");
        }
        assert!(!audit_lines(&c).contains(r#""loosening":true"#));
        for bad in [json!("Sky"), json!("#fff"), json!("red;background:url(x)"), json!(1)] {
            assert_eq!(save(json!({"color": bad})), false, "{bad}");
        }
        assert_eq!(save(json!({"icon_only": null})), false);
        assert_eq!(get(), (Value::Null, Value::Null));
    }

    /// 代你核准 (approves)：agents.get 回傳實際的清單 (沒設時為預設)；省略保留、有送才改；多了請求記 loosening，
    /// 收窄不記。繞過：大小寫、空白與隱藏字元、不可代核准的動作、重複、null、型別混淆都拒絕且設定不變
    #[test]
    fn agents_save_sets_approves() {
        let (_t, c) = ctx();
        let save = |extra: Value| {
            let mut args = json!({"name": "lead", "environment": "default", "model": null, "permission_mode": null,
                                  "coordinates": [], "modes": ["coordinate"]});
            for (k, v) in extra.as_object().unwrap() {
                args[k] = v.clone();
            }
            call(
                &c,
                &json!({"id": 1, "op": "agents.save", "actor": "uran", "args": args}).to_string(),
            )
        };
        let last_audit = || {
            audit_lines(&c)
                .lines()
                .rev()
                .find(|l| l.contains("settings_changed"))
                .unwrap()
                .to_string()
        };
        let get = || {
            call(
                &c,
                r#"{"id":2,"op":"agents.get","actor":"uran","args":{"name":"lead"}}"#,
            )["result"]["approves"]
                .clone()
        };
        assert_eq!(save(json!({}))["ok"], true);
        assert_eq!(get(), json!(crate::permits::default_approves()), "default");
        // 收窄：不是放寬，稽核記前後
        assert_eq!(save(json!({"approves": ["comment"]}))["ok"], true);
        let a = last_audit();
        assert!(
            a.contains(r#""loosening":false"#) && a.contains(r#""approves":["comment"]"#),
            "{a}"
        );
        assert_eq!(get(), json!(["comment"]));
        // 省略：保留
        assert_eq!(save(json!({"model": "opus"}))["ok"], true);
        assert_eq!(get(), json!(["comment"]));
        // 多了：放寬
        assert_eq!(save(json!({"approves": ["comment", "clone"]}))["ok"], true);
        assert!(last_audit().contains(r#""loosening":true"#));
        // 空清單：關閉 (不是放寬)
        assert_eq!(save(json!({"approves": []}))["ok"], true);
        assert!(last_audit().contains(r#""loosening":false"#));
        assert_eq!(get(), json!([]));
        assert_eq!(Config::load(&c.home).unwrap().agents["lead"].approves, Some(vec![]));
        // 新建時多了預設以外的請求也是放寬
        let new = call(
            &c,
            &json!({"id": 1, "op": "agents.save", "actor": "uran", "args": {
                "name": "fresh", "environment": "default", "model": null, "permission_mode": null, "coordinates": [],
                "approves": ["comment", "package"]}})
            .to_string(),
        );
        assert_eq!(new["ok"], true);
        assert!(last_audit().contains(r#""loosening":true"#));
        let before = std::fs::read_to_string(c.home.path("settings.toml")).unwrap();
        for bad in [
            json!(["Comment"]),
            json!(["PUSH"]),
            json!(["clone "]),
            json!([" clone"]),
            json!(["clone\u{200b}"]),
            json!(["packages"]),
            json!(["approve"]),
            json!(["force_push"]),
            json!(["gitlab comment"]),
            json!(["*"]),
            json!(["clone", "clone"]),
            json!("clone"),
            json!(null),
            json!([1]),
        ] {
            assert!(save(json!({"approves": bad.clone()}))["error"].is_string(), "{bad}");
        }
        assert_eq!(std::fs::read_to_string(c.home.path("settings.toml")).unwrap(), before);
        assert_eq!(get(), json!([]));
    }

    /// 開啟遠端控制是放寬，關閉不是；省略時保留。布林以外的值拒絕
    #[test]
    fn remote_control_is_a_loosening_switch() {
        let (_t, c) = ctx();
        let save = |extra: Value| {
            let mut args = json!({"name": "far", "environment": "default", "model": null, "permission_mode": null, "coordinates": []});
            args.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            call(
                &c,
                &json!({"id": 1, "op": "agents.save", "actor": "uran", "args": args}).to_string(),
            )
        };
        let loosened = || {
            let log = audit_lines(&c);
            let last = log.lines().rev().find(|l| l.contains("settings_changed")).unwrap();
            last.contains(r#""loosening":true"#)
        };
        let on = || Config::load(&c.home).unwrap().agents["far"].remote;
        assert_eq!(save(json!({}))["ok"], true);
        assert!(!on() && !loosened());
        assert_eq!(save(json!({"remote": true}))["ok"], true);
        assert!(on() && loosened());
        assert_eq!(save(json!({"model": "opus"}))["ok"], true);
        assert!(on() && !loosened(), "kept, and not loosened again");
        for bad in [json!(null), json!("true"), json!(1)] {
            assert!(save(json!({"remote": bad.clone()}))["error"].is_string(), "{bad}");
        }
        assert_eq!(save(json!({"remote": false}))["ok"], true);
        assert!(!on() && !loosened());
        assert!(
            !std::fs::read_to_string(c.home.path("settings.toml"))
                .unwrap()
                .contains("remote = ")
        );
    }

    /// 不能進行的「讓 Agent 修改」開啟、結束、檢視：拒絕且不留稽核
    #[test]
    fn refused_claude_edits_are_not_audited() {
        let (_t, c) = ctx();
        let mut cfg = Config::load(&c.home).unwrap();
        cfg.environments.insert(
            "web".into(),
            crate::agents::EnvironmentConfig {
                slot: 1,
                ..Default::default()
            },
        );
        cfg.save(&c.home).unwrap();
        let op = |op: &str, args: Value| {
            call(
                &c,
                &json!({"id": 1, "op": format!("environments.claude_{op}"), "actor": "uran", "args": args}).to_string(),
            )
        };
        let audited = || {
            let lines = host_lines(&c, 1).unwrap();
            lines.iter().filter(|l| l.contains("\"via\":\"web\"")).count()
        };
        let before = audited();
        assert!(op("edit_stop", json!({"name": "web"}))["error"].is_string());
        for apply in [true, false] {
            assert!(op("review", json!({"name": "web", "apply": apply}))["error"].is_string());
        }
        assert_eq!(audited(), before);
        assert_eq!(op("edit", json!({"name": "web", "minutes": 30}))["ok"], true);
        assert_eq!(audited(), before + 1);
        assert!(op("edit", json!({"name": "web", "minutes": 30}))["error"].is_string());
        assert_eq!(audited(), before + 1);
    }

    /// 環境元件：畫面上的清單過期、格式變形、沒有 Rust 卻開放 crates.io 都在稽核與安裝之前拒絕；
    /// `environments.save` 不能順便改元件
    #[test]
    fn environment_components_are_checked_before_anything_is_installed() {
        // 背景工作的紀錄是整個程序共用的：名稱不與其他測試相同
        let (_t, c) = ctx();
        let mut cfg = Config::load(&c.home).unwrap();
        cfg.environments.insert(
            "tooled".into(),
            crate::agents::EnvironmentConfig {
                slot: 1,
                components: vec!["node@26".into()],
                ..Default::default()
            },
        );
        cfg.save(&c.home).unwrap();
        let before = std::fs::read_to_string(c.home.path("settings.toml")).unwrap();
        let op = |name: &str, args: Value| {
            call(
                &c,
                &json!({"id": 1, "op": name, "actor": "uran", "args": args}).to_string(),
            )
        };
        let set = |env: &str, from: Value, components: Value, crates: bool| {
            op(
                "environments.components_set",
                json!({"name": env, "from": from, "components": components, "update": false, "crates_io": crates, "allow_recent": false}),
            )
        };
        for (env, from, components, crates, why) in [
            ("tooled", json!([]), json!(["node@24"]), false, "changed"),
            ("nowhere", json!([]), json!(["node@24"]), false, "no environment"),
            ("TOOLED", json!(["node@26"]), json!(["node@24"]), false, ""),
            ("tooled", json!(["node@26"]), json!(["node@24"]), true, "rust version"),
            ("tooled", json!(["node@26"]), json!(["node@24", "node@24"]), false, ""),
            ("tooled", json!(["node@26"]), json!(["node@latest"]), false, ""),
            ("tooled", json!(["node@26"]), json!(["evil/node@24"]), false, ""),
            ("tooled", json!(["node@26"]), json!(["node@24/../x"]), false, ""),
            ("tooled", json!(["node@26"]), json!("node@24"), false, ""),
        ] {
            let r = set(env, from.clone(), components.clone(), crates);
            let e = r["error"]
                .as_str()
                .unwrap_or_else(|| panic!("{env} {from} {components}: {r}"));
            assert!(
                e.contains(why) && !e.contains("unknown op"),
                "{env} {from} {components}: {e}"
            );
            assert!(super::super::env_components::job(env).is_none(), "{components}");
        }
        for kind in ["go", "../node", "NODE", ""] {
            let r = op("environments.component_versions", json!({"kind": kind}));
            assert!(r["error"].as_str().is_some(), "{r}");
        }
        assert_eq!(std::fs::read_to_string(c.home.path("settings.toml")).unwrap(), before);
        let lines = host_lines(&c, 1).unwrap_or_default();
        assert!(!lines.iter().any(|l| l.contains("env_components_request")), "{lines:?}");

        let mut save = json!({"name": "tooled", "domains_mode": "inherit", "domains": [], "packages_mode": "inherit",
            "npm": [], "nuget": [], "pypi": [], "package_requests": "approve", "lifecycle": "idle", "idle_minutes": 30});
        assert_eq!(op("environments.save", save.clone())["ok"], true);
        let components = || Config::load(&c.home).unwrap().environments["tooled"].components.clone();
        assert_eq!(components(), ["node@26"], "saving keeps the components");
        save["components"] = json!(["node@24"]);
        assert!(op("environments.save", save)["error"].is_string());
        assert_eq!(components(), ["node@26"]);
    }

    /// 儲存 Environment 時省略 memory：CLAUDE.md 不變；有給時寫入
    #[test]
    fn saving_an_environment_without_memory_keeps_claude_md() {
        let (_t, c) = ctx();
        let save = |memory: Option<&str>| {
            let mut a = json!({"name": "web", "domains_mode": "inherit", "domains": [], "packages_mode": "inherit",
                "npm": [], "nuget": [], "pypi": [], "package_requests": "approve", "lifecycle": "idle", "idle_minutes": 30});
            if let Some(m) = memory {
                a["memory"] = json!(m);
            }
            let line = json!({"id": 1, "op": "environments.save", "actor": "uran", "args": a}).to_string();
            let r = call(&c, &line);
            assert_eq!(r["ok"], true, "{r}");
            crate::claude::read_environment_memory(&c.home, "web").unwrap()
        };
        assert_eq!(save(Some("v1\n")), "v1\n");
        crate::claude::write_environment_memory(&c.home, "web", "v2\n").unwrap();
        assert_eq!(save(None), "v2\n");
    }

    /// `create`：同名的 Environment (含 `default`) 已存在時拒絕，設定與 CLAUDE.md 都不動；省略時照常覆寫
    #[test]
    fn creating_an_environment_never_overwrites_one() {
        let (_t, c) = ctx();
        let save = |name: &str, create: Option<bool>, domains: Value, memory: &str| {
            let mut a = json!({"name": name, "domains_mode": "append", "domains": domains, "packages_mode": "inherit",
                "npm": [], "nuget": [], "pypi": [], "package_requests": "approve", "lifecycle": "idle", "idle_minutes": 30,
                "memory": memory});
            if let Some(create) = create {
                a["create"] = json!(create);
            }
            call(
                &c,
                &json!({"id": 1, "op": "environments.save", "actor": "uran", "args": a}).to_string(),
            )
        };
        assert_eq!(save("web", Some(true), json!(["a.example.com"]), "# web\n")["ok"], true);
        let before = std::fs::read_to_string(c.home.path("settings.toml")).unwrap();
        for name in ["web", "default"] {
            assert_eq!(save(name, Some(true), json!([]), "")["error"], "name: already exists");
        }
        assert_eq!(std::fs::read_to_string(c.home.path("settings.toml")).unwrap(), before);
        let memory = || crate::claude::read_environment_memory(&c.home, "web").unwrap();
        assert_eq!(memory(), "# web\n");
        for create in [None, Some(false)] {
            assert_eq!(save("web", create, json!([]), "v2\n")["ok"], true);
        }
        assert_eq!(memory(), "v2\n");
    }

    /// 加入暫停中的網域：說明已暫停 (不說已經允許)；移除仍被萬用項目涵蓋的網域：回覆是哪一筆
    #[test]
    fn network_replies_say_when_a_domain_is_paused_or_still_allowed() {
        let (_t, c) = ctx();
        let op = |name: &str, args: Value| {
            call(
                &c,
                &json!({"id": 1, "op": name, "actor": "uran", "args": args}).to_string(),
            )
        };
        let allow = |d: &str, sub: bool| op("network.allow", json!({"domain": d, "include_subdomains": sub}));
        assert_eq!(allow("github.com", false)["ok"], true);
        let e = allow("github.com", false);
        assert_eq!(e["error"], "github.com is already allowed");
        op("network.pause", json!({"domains": ["github.com"], "paused": true}));
        let e = allow("github.com", false);
        assert!(e["error"].as_str().unwrap().contains("is paused; resume it"), "{e}");
        let remove = |d: &str| op("network.remove", json!({"domain": d}))["result"].clone();
        assert_eq!(remove("github.com"), json!({}));
        assert_eq!(allow("api.example.com", false)["ok"], true);
        assert_eq!(allow("example.com", true)["ok"], true);
        assert_eq!(remove("api.example.com"), json!({"covered_by": ".example.com"}));
        assert_eq!(remove(".example.com"), json!({}));
        // 仍由 SSH 金鑰放行的 host:port
        let mut cfg = load_cfg(&c).unwrap();
        cfg.ssh
            .insert("prod".into(), crate::ssh::tests::key("default", "a@h.example:22"));
        cfg.save(&c.home).unwrap();
        assert_eq!(allow("h.example:22", false)["ok"], true);
        assert_eq!(remove("h.example:22"), json!({"covered_by": "ssh.prod"}));
    }

    /// WebUI 沒有啟動的原因寫進狀態檔，`uran status` 與 `uran start` 看得到；之前的 daemon 寫的不算
    #[test]
    fn a_webui_that_does_not_start_is_reported() {
        let (_t, mut c) = ctx();
        let pid = std::process::id();
        c.cfg.web.enabled = false;
        serve_daemon(&c, &Masker::new(&[]));
        assert_eq!((failure(&c, pid), status_line(&c, Some(pid))), (None, None), "disabled");
        c.cfg.web.enabled = true;
        assert!(status_line(&c, Some(pid)).unwrap().contains("no report"));
        // 升級後延後重啟的舊版 daemon：不說成沒有回報
        let stamp = c.path(super::super::daemon::STAMP_FILE);
        std::fs::write(&stamp, "0123abcd\n").unwrap();
        let line = status_line(&c, Some(pid)).unwrap();
        assert!(line.contains("until the core daemon restarts"), "{line}");
        std::fs::remove_file(&stamp).unwrap();
        assert!(!crate::secrets::is_set(&c.home, PASSWORD_SECRET).unwrap());
        serve_daemon(&c, &Masker::new(&[]));
        let line = status_line(&c, Some(pid)).unwrap();
        assert!(line.starts_with("webui: NOT running: no password is set"), "{line}");
        assert_eq!(failure(&c, pid + 1), None, "written by another daemon");
        assert_eq!(status_line(&c, None).unwrap(), "webui: not running (uran start)");
        report(&c, Ok(()));
        assert_eq!(failure(&c, pid), Some(None));
        let line = status_line(&c, Some(pid)).unwrap();
        assert!(line.starts_with("webui: https://"), "{line}");
    }

    /// 刪除 Agent：持有任務、指定給它的任務、Auto 開啟時拒絕；刪除設定、分派順序與 Tool 權限，workspace 不動
    #[test]
    fn agents_are_deleted_only_when_idle() {
        let (_t, c) = ctx();
        let mut cfg = Config::load(&c.home).unwrap();
        cfg.agents.insert("x".into(), crate::agents::AgentEntry::default());
        cfg.agents.insert(
            "y".into(),
            crate::agents::AgentEntry {
                coordinates: vec!["x".into()],
                ..Default::default()
            },
        );
        cfg.save(&c.home).unwrap();
        crate::claude::ensure_agent_settings(&c.home, "x").unwrap();
        let del = r#"{"id":1,"op":"agents.delete","actor":"uran","args":{"name":"x"}}"#;
        let s = Store::open(&c.home).unwrap();
        let t = s.add("t", "", "user").unwrap();
        s.assign(t, Some("x"), "user").unwrap();
        assert!(call(&c, del)["error"].as_str().unwrap().contains("assigned"));
        s.claim(t, "x").unwrap();
        assert!(call(&c, del)["error"].as_str().unwrap().contains("holds task"));
        s.close(t, "user", "done").unwrap();
        // 執行中的對話 (session 紀錄)：拒絕；結束後刪除，對話全部 closed
        let chat = s
            .chat_create(
                "0f8fad5b-d9cb-469f-a165-70867728950e",
                "x",
                "default",
                "web",
                None,
                "hi",
            )
            .unwrap();
        let other = s
            .chat_create(
                "1f8fad5b-d9cb-469f-a165-70867728950e",
                "y",
                "default",
                "web",
                None,
                "hi",
            )
            .unwrap();
        let state = c.path(crate::home::STATE);
        let rec = super::super::agent::Session::record(
            &state,
            std::process::id(),
            &super::super::agent::session_label(
                super::super::agent::SessionKind::Chat,
                "x",
                "0123456789abcdef",
                "default",
                None,
            ),
        )
        .unwrap();
        assert_eq!(call(&c, del)["ok"], false, "a running chat turn blocks the delete");
        std::fs::remove_file(rec).unwrap();
        assert_eq!(call(&c, del)["ok"], true);
        assert_eq!(
            s.chat(&chat.id).unwrap().unwrap().state,
            crate::tasks::chats::State::Closed
        );
        assert_ne!(
            s.chat(&other.id).unwrap().unwrap().state,
            crate::tasks::chats::State::Closed
        );
        let cfg = Config::load(&c.home).unwrap();
        assert!(!cfg.agents.contains_key("x") && cfg.agents.contains_key("y"));
        assert!(
            cfg.agents["y"].coordinates.is_empty(),
            "the coordinator no longer lists it"
        );
        assert!(!c.home.path(crate::claude::AGENTS_DIR).join("x").exists());
        assert!(audit_lines(&c).contains(r#""op":"remove""#));
        assert!(call(&c, del)["error"].as_str().unwrap().contains("no agent"));
        assert_eq!(
            call(
                &c,
                r#"{"id":1,"op":"agents.delete","actor":"uran","args":{"name":"../y"}}"#
            )["ok"],
            false
        );
    }

    /// Agent 改名：持有任務、待核准時拒絕；搬移 workspace 與 Tool 權限，改寫設定、分派順序、repo 登記、
    /// 指定給它的任務；已結束的任務維持舊名。繞過：目的地已存在 (含 symlink)、來源是 symlink、名稱格式
    #[test]
    fn agents_are_renamed_only_when_idle() {
        let (t, c) = ctx();
        let ws = t.path().join("ws");
        std::fs::create_dir_all(ws.join("x/gitlab")).unwrap();
        std::fs::write(ws.join("x/CLAUDE.md"), "memory").unwrap();
        let mut cfg = Config::load(&c.home).unwrap();
        cfg.workspace = Some(ws.display().to_string());
        cfg.agents.insert("x".into(), crate::agents::AgentEntry::default());
        cfg.agents.insert(
            "y".into(),
            crate::agents::AgentEntry {
                coordinates: vec!["x".into()],
                ..Default::default()
            },
        );
        cfg.save(&c.home).unwrap();
        crate::claude::ensure_agent_settings(&c.home, "x").unwrap();
        let rename = |to: &str| {
            call(
                &c,
                &format!(r#"{{"id":1,"op":"agents.rename","actor":"uran","args":{{"name":"x","to":"{to}"}}}}"#),
            )
        };
        let s = Store::open(&c.home).unwrap();
        let held = s.add("held", "", "user").unwrap();
        s.claim(held, "x").unwrap();
        assert!(rename("z").to_string().contains("holds task"));
        s.close(held, "x", "done").unwrap();
        let ap = s.request_approval(0, "x", "push", "h", "push", "").unwrap();
        assert!(rename("z").to_string().contains("pending approval"));
        s.decide(ap, false).unwrap();
        // 轉移給 x 的待核准 (由 y 發出，detail 是目標 Agent)：拒絕
        let tr = s
            .request_approval(0, "y", crate::commands::daemon::TRANSFER_ACTION, "t", "transfer", "x")
            .unwrap();
        assert!(rename("z").to_string().contains("pending approval"));
        s.decide(tr, false).unwrap();
        // 移除的 Agent 留下的 repo 登記：改名成它會合併資料，拒絕
        s.register_repo("v", "gitlab/g/p/2/repo", 6, "g/p").unwrap();
        assert!(rename("v").to_string().contains("remains"));
        assert!(Config::load(&c.home).unwrap().agents.contains_key("x"));
        // 已存在的 Agent、同名、格式不對
        assert!(rename("y").to_string().contains("already exists"));
        assert!(rename("x").to_string().contains("same"));
        for bad in ["../z", "Z", "z/../y", ""] {
            assert_eq!(rename(bad)["ok"], false, "{bad}");
        }
        let chat = s
            .chat_create(
                "0f8fad5b-d9cb-469f-a165-70867728950e",
                "x",
                "default",
                "web",
                None,
                "hi",
            )
            .unwrap();
        s.chat_transition(&chat.id, crate::tasks::chats::Transition::StartTurn)
            .unwrap();
        s.chat_transition(&chat.id, crate::tasks::chats::Transition::TurnDone)
            .unwrap();
        // 刪除過的同名 Agent 留下的資料夾：拒絕，對話沒有被封存，也不寫稽核
        std::fs::create_dir(ws.join("z")).unwrap();
        assert!(rename("z").to_string().contains("already exists"));
        assert_eq!(
            s.chat(&chat.id).unwrap().unwrap().state,
            crate::tasks::chats::State::Idle
        );
        assert!(!audit_lines(&c).contains(r#""op":"rename""#));
        std::fs::remove_dir(ws.join("z")).unwrap();
        // 目的地已存在 (agent 先放的 symlink)：拒絕，什麼都不動
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(c.home.path("."), ws.join("z")).unwrap();
            assert!(rename("z").to_string().contains("already exists"));
            assert!(ws.join("x/CLAUDE.md").exists());
            assert!(Config::load(&c.home).unwrap().agents.contains_key("x"));
            std::fs::remove_file(ws.join("z")).unwrap();
        }
        s.register_repo("x", "gitlab/g/p/1/repo", 5, "g/p").unwrap();
        let hunk = crate::tasks::checklists::Hunk {
            file: "a.rs".into(),
            start: 1,
            end: 1,
        };
        s.checklist_add("x", "c", "work/app", "HEAD", &[hunk]).unwrap();
        let queued = s.add("queued", "", "user").unwrap();
        s.assign(queued, Some("x"), "user").unwrap();
        assert_eq!(rename("z")["ok"], true);
        // 對話接續的是舊名的 workspace：結束
        assert_eq!(
            s.chat(&chat.id).unwrap().unwrap().state,
            crate::tasks::chats::State::Closed
        );
        let cfg = Config::load(&c.home).unwrap();
        assert!(!cfg.agents.contains_key("x") && cfg.agents.contains_key("z"));
        assert_eq!(cfg.agents["y"].coordinates, ["z"], "the coordinator follows the rename");
        assert_eq!(s.checklists(Some("z")).unwrap().len(), 1);
        assert!(s.checklists(Some("x")).unwrap().is_empty());
        assert_eq!(std::fs::read_to_string(ws.join("z/CLAUDE.md")).unwrap(), "memory");
        assert!(!ws.join("x").exists());
        let tools = c.home.path(crate::claude::AGENTS_DIR);
        assert!(tools.join("z/settings.json").exists() && !tools.join("x").exists());
        assert_eq!(s.repos(Some("z")).unwrap().len(), 1);
        assert_eq!(s.get(queued).unwrap().unwrap().assignee.as_deref(), Some("z"));
        // 已結束的任務維持舊名
        assert_eq!(s.get(held).unwrap().unwrap().claimed_by.as_deref(), Some("x"));
        assert!(audit_lines(&c).contains(r#""op":"rename""#));
        // 來源是 symlink (agent 把自己的資料夾換掉)：拒絕
        #[cfg(unix)]
        {
            std::fs::rename(ws.join("z"), ws.join("real")).unwrap();
            std::os::unix::fs::symlink(ws.join("real"), ws.join("z")).unwrap();
            let kept = s
                .chat_create(
                    "0f8fad5b-d9cb-469f-a165-70867728950f",
                    "z",
                    "default",
                    "web",
                    None,
                    "hi",
                )
                .unwrap();
            let r = call(
                &c,
                r#"{"id":1,"op":"agents.rename","actor":"uran","args":{"name":"z","to":"w"}}"#,
            );
            assert!(r.to_string().contains("must be a directory"), "{r}");
            assert!(Config::load(&c.home).unwrap().agents.contains_key("z"));
            // 改名途中失敗：對話沒有被封存
            assert_eq!(s.chat(&kept.id).unwrap().unwrap().state, kept.state);
        }
    }

    /// Environment 改名：default 不可改、新名稱已存在、格式不對時拒絕；確認不了容器狀態時拒絕 (fail closed)，設定不變
    #[test]
    fn environments_are_renamed_fail_closed() {
        let (_t, c) = ctx();
        // 容器引擎的指令一律無法執行 (工作目錄不存在)：CI 有 Docker 時也確認不了容器在不在
        assert!(
            c.engine
                .set(crate::engine::Engine::new(
                    crate::engine::Kind::Docker,
                    std::path::Path::new("/nonexistent/uran-test-build"),
                ))
                .is_ok()
        );
        let mut cfg = Config::load(&c.home).unwrap();
        for (n, slot) in [("web", 1), ("api", 2)] {
            cfg.environments.insert(
                n.into(),
                crate::agents::EnvironmentConfig {
                    slot,
                    ..Default::default()
                },
            );
        }
        cfg.save(&c.home).unwrap();
        let rename = |from: &str, to: &str| {
            call(
                &c,
                &format!(
                    r#"{{"id":1,"op":"environments.rename","actor":"uran","args":{{"name":"{from}","to":"{to}"}}}}"#
                ),
            )
        };
        assert!(rename("default", "x").to_string().contains("cannot be renamed"));
        assert!(rename("web", "api").to_string().contains("already exists"));
        assert!(rename("web", "default").to_string().contains("default always exists"));
        assert!(rename("nope", "x").to_string().contains("no environment"));
        assert_eq!(rename("web", "../x")["ok"], false);
        // package 與轉送的待核准 (detail 以 Environment 開頭)：拒絕；別的 Environment 的不影響判斷
        let s = Store::open(&c.home).unwrap();
        for action in [
            crate::commands::daemon::PACKAGE_ACTION,
            crate::commands::daemon::FORWARD_ACTION,
        ] {
            let id = s.request_approval(0, "a", action, action, action, "web 3000").unwrap();
            assert!(
                rename("web", "front").to_string().contains("decide it first"),
                "{action}"
            );
            s.decide(id, false).unwrap();
        }
        let other = s
            .request_approval(0, "a", crate::commands::daemon::FORWARD_ACTION, "o", "o", "webx 3000")
            .unwrap();
        assert!(!rename("web", "front").to_string().contains("decide it first"));
        s.decide(other, false).unwrap();
        // 確認不了容器在不在 → 拒絕 (引擎的工作目錄不存在，見測試開頭)
        assert!(
            rename("web", "front")
                .to_string()
                .contains("cannot check the container")
        );
        assert!(Config::load(&c.home).unwrap().environments.contains_key("web"));
    }

    #[test]
    fn auto_ops_are_gone_and_status_lists_waiting() {
        let (_t, c) = ctx();
        for gone in [
            r#"{"id":1,"op":"auto.start","actor":"uran","args":{"agent":"main","minutes":30}}"#,
            r#"{"id":1,"op":"auto.stop","actor":"uran","args":{}}"#,
            r#"{"id":1,"op":"auto.order","actor":"uran","args":{"order":["main"]}}"#,
        ] {
            assert_eq!(call(&c, gone)["ok"], false, "{gone}");
        }
        let r = call(&c, r#"{"id":2,"op":"auto.status","actor":"uran","args":{}}"#);
        assert_eq!(r["result"]["waiting_total"], 0, "{r}");
        // 等待中的任務超過上限：列出前 100 筆，總數另給
        let store = crate::tasks::Store::open(&c.home).unwrap();
        for i in 0..101 {
            store.add_for(&format!("t{i}"), "", "user", Some("nobody")).unwrap();
        }
        let r = call(&c, r#"{"id":2,"op":"auto.status","actor":"uran","args":{}}"#);
        assert_eq!(r["result"]["waiting"].as_array().unwrap().len(), 100, "{r}");
        assert_eq!(r["result"]["waiting_total"], 101);
    }

    /// 每個未結束的任務都剛好出現一次：等待中、任務回合，或其他處理中的 (Thread、在 session 中接手的)；repo 任務不列
    #[test]
    fn every_open_task_is_on_the_board_once() {
        use crate::tasks::chats::{NewThread, ThreadTask, Transition};
        let (_t, c) = ctx();
        let mut cfg = Config::default();
        for n in ["dev", "lead"] {
            cfg.agents.insert(n.into(), Default::default());
        }
        cfg.save(&c.home).unwrap();
        let s = Store::open(&c.home).unwrap();
        let main = "aaaaaaaa-0000-4000-8000-000000000000";
        s.chat_create(main, "lead", "default", "web", None, "lead").unwrap();
        let thread = |n: usize, steps: &[Transition]| {
            let id = format!("bbbbbbbb-0000-4000-8000-00000000000{n}");
            let t = NewThread {
                id: &id,
                agent: "dev",
                environment: "default",
                parent: main,
                title: "t",
                model: None,
                effort: None,
                depth: 1,
                task: Some(ThreadTask {
                    title: "see topsecretvalue",
                    body: "b",
                    ..Default::default()
                }),
            };
            let task = s
                .thread_spawn(&Default::default(), &t, "go", "lead")
                .unwrap()
                .task_id
                .unwrap();
            if !steps.is_empty() {
                s.thread_dequeue(s.thread_queue().unwrap().last().unwrap().id).unwrap();
            }
            for x in steps {
                s.chat_transition(&id, *x).unwrap();
            }
            s.thread_tasks_end().unwrap();
            task
        };
        let status = || call(&c, r#"{"id":1,"op":"auto.status","actor":"uran","args":{}}"#)["result"].clone();
        let stuck = || {
            let r = call(&c, r#"{"id":2,"op":"agents.list","actor":"uran","args":{}}"#);
            r["result"][0]["stuck_task"].clone()
        };
        use Transition::*;
        // 回合之間的 Thread 沒有 session：不算卡住
        let review = thread(1, &[StartTurn, TurnReview]);
        assert_eq!(stuck(), json!(null));
        let mut want = vec![(review, "review")];
        want.push((thread(2, &[StartTurn, TurnDone]), "idle"));
        want.push((thread(3, &[StartTurn, TurnFailed]), "failed"));
        // 回合進行中的 Thread 有上限：先封存前面的一段，它的任務結束後不再列出
        let closed = thread(4, &[StartTurn, TurnDone, Close]);
        want.push((thread(5, &[StartTurn]), "running"));
        want.push((thread(6, &[StartTurn, Ask]), "waiting"));
        want.push((thread(7, &[]), "queued"));
        // Thread 的任務綁上 clone 的專案後照樣列出
        let mut ext = crate::tasks::External {
            kind: "repo".into(),
            project_id: 7,
            iid: 0,
            note_id: None,
            author: "dev".into(),
            web_url: String::new(),
            path: "g/app".into(),
            creator: "dev".into(),
        };
        assert!(s.bind_project(review, "dev", &ext).unwrap());
        // 在一般對話中接手：看對話的狀態，回合之間不算卡住；對話封存後沒有人處理，才算卡住
        let chat = "cccccccc-0000-4000-8000-000000000000";
        s.chat_create(chat, "dev", "default", "web", None, "c").unwrap();
        let in_chat = s.add("x", "", "user").unwrap();
        s.claim_in(in_chat, "dev", None, "1111111111111111", Some(chat))
            .unwrap();
        assert_eq!(stuck(), json!(null));
        want.push((in_chat, "idle"));
        let archived = "dddddddd-0000-4000-8000-000000000000";
        s.chat_create(archived, "lead", "default", "web", None, "c").unwrap();
        let orphan = s.add("x", "", "user").unwrap();
        s.claim_in(orphan, "lead", None, "2222222222222222", Some(archived))
            .unwrap();
        s.chat_transition(archived, Close).unwrap();
        want.push((orphan, "stuck"));
        // 接手的對話已封存：同一個 Agent 的互動 session 可以接著做
        let old = "eeeeeeee-0000-4000-8000-000000000000";
        s.chat_create(old, "dev", "default", "web", None, "c").unwrap();
        let moved = s.add("x", "", "user").unwrap();
        s.claim_in(moved, "dev", None, "4444444444444444", Some(old)).unwrap();
        s.chat_transition(old, Close).unwrap();
        want.push((moved, "stuck"));
        // 接手的 session 已結束：同一個 Agent 之後有別的 session 也仍是卡住
        let crashed = s.add("x", "", "user").unwrap();
        s.claim_in(crashed, "dev", None, "3333333333333333", None).unwrap();
        want.push((crashed, "stuck"));
        // 沒有 session 的 Agent claim 中的任務 (沒記下是誰接手的)：卡住；有任務回合的只列在執行中
        let claimed = s.add("x", "", "user").unwrap();
        s.claim(claimed, "dev").unwrap();
        want.push((claimed, "stuck"));
        // 等配額重置後續跑的任務：等待 (不算卡住)，對話是要續跑的那段
        let quota = s.add("x", "", "user").unwrap();
        s.claim(quota, "dev").unwrap();
        s.quota_wait_put(&crate::tasks::quota_waits::Wait {
            chat: "ffffffff-0000-4000-8000-000000000000".into(),
            agent: "dev".into(),
            window: crate::tasks::quota_waits::Window::FiveHour,
            reset_at: 0,
            resume_ms: i64::MAX / 2,
            attempts: 1,
            source: "limit".into(),
            note: None,
            task_id: Some(quota),
            resumed: false,
            created_ms: 0,
        })
        .unwrap();
        want.push((quota, "quota"));
        let run = s.add("x", "", "user").unwrap();
        s.claim(run, "dev").unwrap();
        s.auto_run_start("dev", run, "0123456789abcdef").unwrap();
        let queued = s.add("x", "", "user").unwrap();
        ext.path = "g/other".into();
        s.add_claimed_external("clone g/app", "clone:dev:7", &ext, "dev")
            .unwrap();
        let list = |v: &Value| -> Vec<(i64, String)> {
            let mut out: Vec<_> = v["active"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| (t["task_id"].as_i64().unwrap(), t["state"].as_str().unwrap().to_string()))
                .collect();
            out.sort();
            out
        };
        let named = |w: &[(i64, &str)]| {
            let mut out: Vec<_> = w.iter().map(|(i, s)| (*i, s.to_string())).collect();
            out.sort();
            out
        };
        let r = status();
        assert_eq!(list(&r), named(&want), "{r}");
        assert_eq!(r["active_total"], 12);
        assert!(!r.to_string().contains("topsecretvalue"), "{r}");
        assert_eq!(stuck(), json!(moved));
        let running: Vec<_> = r["agents"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|a| a["running"].as_array().unwrap())
            .map(|x| x["task_id"].as_i64().unwrap())
            .collect();
        assert_eq!(running, [run]);
        assert_eq!(
            (r["waiting"][0]["task_id"].as_i64(), &r["waiting_total"]),
            (Some(queued), &json!(1))
        );
        assert!(r["finished"].as_array().unwrap().iter().any(|f| f["task_id"] == closed));
        // 這個 Agent 的任務回合只做它自己的任務：其他的仍是卡住；互動 session 可以接著做
        let dir = c.home.path(crate::home::STATE).join("sessions");
        std::fs::create_dir_all(&dir).unwrap();
        use super::super::agent::{SessionKind, session_label};
        let live = |kind| {
            let label = session_label(kind, "dev", "0123456789abcdef", "default", None);
            std::fs::write(dir.join(std::process::id().to_string()), label).unwrap();
        };
        live(SessionKind::Auto);
        assert_eq!(list(&status()), named(&want));
        live(SessionKind::Agent);
        for w in want.iter_mut().filter(|w| [claimed, crashed, moved].contains(&w.0)) {
            w.1 = "session";
        }
        assert_eq!(list(&status()), named(&want));
        // 超過上限：列新的 100 筆，總數另給
        for _ in 0..100 {
            let id = s.add("y", "", "user").unwrap();
            s.claim(id, "dev").unwrap();
        }
        let r = status();
        assert_eq!(
            (r["active"].as_array().unwrap().len(), &r["active_total"]),
            (100, &json!(112))
        );
        assert!(list(&r).iter().all(|(id, _)| *id > queued));
    }

    #[test]
    fn learn_mode_is_checked_audited_and_bounded() {
        let (_t, c) = ctx();
        let start = r#"{"id":1,"op":"learn.start","actor":"uran","args":{"minutes":10}}"#;
        for bad in [
            r#"{"id":1,"op":"learn.start","actor":"uran","args":{"minutes":61}}"#,
            r#"{"id":1,"op":"learn.start","actor":"uran","args":{"minutes":10,"yes":true}}"#,
        ] {
            assert_eq!(call(&c, bad)["ok"], false, "{bad}");
        }
        let r = call(&c, start);
        assert_eq!(r["ok"], true, "{r}");
        let r = call(&c, r#"{"id":2,"op":"learn.status","actor":"uran","args":{}}"#);
        assert_eq!(r["result"]["state"], "active", "{r}");
        // 學習中再開始、套用：拒絕
        assert_eq!(call(&c, start)["ok"], false);
        let apply =
            r#"{"id":3,"op":"learn.apply","actor":"uran","args":{"packages":[{"ecosystem":"npm","name":"evil"}]}}"#;
        assert_eq!(call(&c, apply)["ok"], false);
        assert_eq!(
            call(&c, r#"{"id":4,"op":"learn.stop","actor":"uran","args":{}}"#)["ok"],
            true
        );
        let r = call(&c, r#"{"id":5,"op":"learn.status","actor":"uran","args":{}}"#);
        assert_eq!(r["result"]["state"], "review", "{r}");
        // 待審查：沒有容器引擎時讀不到報表，不能加入任何套件 (fail closed)
        let r = call(&c, apply);
        assert_eq!(r["ok"], false, "{r}");
        assert!(!Config::load(&c.home).unwrap().package.npm.contains(&"evil".to_string()));
        // 萬用字元在 proto 就被拒絕
        let r = call(
            &c,
            r#"{"id":6,"op":"learn.apply","actor":"uran","args":{"packages":[{"ecosystem":"npm","name":"*"}]}}"#,
        );
        assert_eq!(r["ok"], false);
        let log = audit_lines(&c);
        assert!(
            log.contains(r#""op":"start""#) && log.contains(r#""op":"stop""#),
            "{log}"
        );
        let r = call(&c, r#"{"id":7,"op":"pending.list","actor":"uran","args":{}}"#);
        assert!(
            r["result"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["kind"] == "learn_review"),
            "{r}"
        );
    }

    #[test]
    fn host_audit_filters_by_category_origin_and_event() {
        let (_t, c) = ctx();
        let a = Audit::open_host(&c.home.root).unwrap();
        a.record("settings_changed", json!({"key": "network", "via": "web"}));
        a.record("settings_changed", json!({"key": "network"}));
        a.record("web_login", json!({"via": "web", "actor": "uran"}));
        a.record("web_view", json!({"via": "web", "path": "/api/tasks"}));
        a.record("task", json!({"actor": "auto-1", "op": "claimed"}));
        let q = |category: &str, origin: &str, event: &str| {
            let line = json!({"id": 1, "op": "audit.host", "actor": "uran", "args": {
                "days": 1, "q": "", "category": category, "origin": origin, "event": event, "page": 1, "size": 20}})
            .to_string();
            let r = call(&c, &line);
            assert_eq!(r["ok"], true, "{r}");
            r["result"]["total"].as_u64().unwrap()
        };
        // 預設 (變更 + 登入)：查看不算
        assert_eq!(q("main", "all", ""), 4);
        assert_eq!(q("all", "all", ""), 5);
        assert_eq!(q("views", "all", ""), 1);
        assert_eq!(q("logins", "all", ""), 1);
        assert_eq!(q("changes", "web", ""), 1);
        assert_eq!(q("changes", "cli", ""), 1);
        assert_eq!(q("all", "daemon", ""), 1);
        assert_eq!(q("all", "all", "web_login"), 1);
        // 事件完全相等：前綴不算
        assert_eq!(q("all", "all", "web"), 0);
        for bad in [
            r#"{"id":1,"op":"audit.host","actor":"uran","args":{"days":1,"q":"","category":"main","origin":"all","event":"Web_Login","page":1,"size":20}}"#,
            r#"{"id":1,"op":"audit.host","actor":"uran","args":{"days":91,"q":"","category":"main","origin":"all","event":"","page":1,"size":20}}"#,
            r#"{"id":1,"op":"audit.host","actor":"uran","args":{"days":1,"q":"","category":"main","origin":"agent","event":"","page":1,"size":20}}"#,
        ] {
            assert_eq!(call(&c, bad)["ok"], false, "{bad}");
        }
    }

    #[test]
    fn web_events_and_csp_reports_are_audited() {
        let (_t, c) = ctx();
        for line in [
            r#"{"id":1,"op":"session.login","actor":"uran","args":{}}"#,
            r#"{"id":2,"op":"session.logout","actor":"uran","args":{"reason":"idle","count":1}}"#,
            r#"{"id":3,"op":"web.view","actor":"uran","args":{"path":"/api/tasks","query":"status=open"}}"#,
            r#"{"id":4,"op":"csp.report","actor":"uran","args":{"directive":"style-src-attr"}}"#,
        ] {
            assert_eq!(call(&c, line)["ok"], true, "{line}");
        }
        let log = audit_lines(&c);
        for want in [
            r#""event":"web_login""#,
            r#""event":"web_logout""#,
            r#""reason":"idle""#,
            r#""event":"web_view""#,
            r#""path":"/api/tasks""#,
            r#""event":"web_csp_violation""#,
        ] {
            assert!(log.contains(want), "{want}: {log}");
        }
        // 另一個帳號的名義：拒絕
        let r = call(&c, r#"{"id":5,"op":"session.login","actor":"mallory","args":{}}"#);
        assert_eq!(r["ok"], false);
        // 查看事件的上限：每分鐘 120 筆
        let m = Masker::new(&[]);
        let l = Limiter::default();
        let view = br#"{"id":1,"op":"web.view","actor":"uran","args":{"path":"/api/agents","query":""}}"#;
        for _ in 0..120 {
            assert!(handle(&c, &m, &l, view).contains(r#""ok":true"#));
        }
        assert!(handle(&c, &m, &l, view).contains("too many requests"));
        // 其他類別不受影響
        assert!(handle(&c, &m, &l, br#"{"id":2,"op":"status","actor":"uran","args":{}}"#).contains(r#""ok":true"#));
    }

    #[test]
    fn task_details_have_events_and_only_safe_gitlab_links() {
        let (_t, mut c) = ctx();
        enable_gitlab(&mut c);
        let s = Store::open(&c.home).unwrap();
        let t = s.add("t", "", "user").unwrap();
        s.claim(t, "main").unwrap();
        let r = call(
            &c,
            &format!(r#"{{"id":1,"op":"tasks.detail","actor":"uran","args":{{"id":{t}}}}}"#),
        );
        assert_eq!(r["ok"], true, "{r}");
        let ev = r["result"]["events"].as_array().unwrap();
        assert_eq!(ev.len(), 2, "{r}");
        assert_eq!(ev[1]["actor"], "main");
        assert_eq!(r["result"]["url"], Value::Null);
        assert_eq!(r["result"]["kind"], "manual");
        assert_eq!(r["result"]["repo_url"], Value::Null);
        // 任務本身 (清單外的舊任務也能顯示)：同 tasks.list 的一筆
        assert_eq!(r["result"]["task"]["id"], t);
        assert_eq!(r["result"]["task"]["status"], "claimed");
        assert_eq!(r["result"]["task"]["agent"], "main");
        // MR：MR 與專案的網址、iid；專案路徑不安全時不給專案網址
        let ext = |path: &str| crate::tasks::External {
            kind: "mr".into(),
            project_id: 7,
            iid: 3,
            note_id: None,
            author: "alice".into(),
            web_url: "https://gitlab.example.com/g/p/-/merge_requests/3".into(),
            path: path.into(),
            creator: "alice".into(),
        };
        for (i, (path, repo)) in [
            ("g/p", json!("https://gitlab.example.com/g/p")),
            ("g/../x", Value::Null),
        ]
        .into_iter()
        .enumerate()
        {
            let (mr, _) = s
                .add_external("MR !3", "", "gitlab", &format!("k{i}"), &ext(path), false)
                .unwrap();
            let r = call(
                &c,
                &format!(r#"{{"id":1,"op":"tasks.detail","actor":"uran","args":{{"id":{mr}}}}}"#),
            );
            assert_eq!(r["result"]["kind"], "mr", "{r}");
            assert_eq!(r["result"]["iid"], 3);
            assert_eq!(r["result"]["url"], "https://gitlab.example.com/g/p/-/merge_requests/3");
            assert_eq!(r["result"]["repo_url"], repo, "{path}");
        }
        let r = call(&c, r#"{"id":2,"op":"tasks.detail","actor":"uran","args":{"id":999}}"#);
        assert_eq!(r["error"], "task 999 does not exist");
        // 事件超過上限：留下最新的 500 筆，最前面標示截掉的數量
        for i in 0..510 {
            s.event(t, "uran", &format!("tick {i}")).unwrap();
        }
        let r = call(
            &c,
            &format!(r#"{{"id":1,"op":"tasks.detail","actor":"uran","args":{{"id":{t}}}}}"#),
        );
        let ev = r["result"]["events"].as_array().unwrap();
        assert_eq!(ev.len(), 501, "{r}");
        assert_eq!(ev[0]["event"], "(12 older events not shown)");
        assert_eq!(ev[500]["event"], "tick 509", "the newest event is shown");
    }

    /// Agent 的待辦已移除：`agents.todos` 與其變形都是不認得的 op
    #[test]
    fn agent_todos_op_is_gone() {
        let (_t, c) = ctx();
        for bad in [
            r#"{"id":4,"op":"agents.todos","actor":"uran","args":{}}"#,
            r#"{"id":4,"op":"Agents.todos","actor":"uran","args":{}}"#,
            r#"{"id":4,"op":"todo.list","actor":"uran","args":{}}"#,
        ] {
            let r = call(&c, bad);
            assert_eq!(r["ok"], false, "{bad}: {r}");
        }
    }

    /// usage.get、usage.session：金額依單價計算；session 紀錄只讀 usage 表有的 (agent, session)，
    /// 路徑穿越與別的 Agent 的 session 都讀不到
    #[test]
    fn usage_ops_read_only_known_sessions() {
        let (_t, c) = ctx();
        let store = Store::open(&c.home).unwrap();
        let id = "2926dd8c-1234-4abc-9def-0123456789ab";
        let turn = crate::tasks::UsageEvent {
            kind: "turn".into(),
            model: Some("claude-opus-5-5".into()),
            output_tokens: 1_000_000,
            ..Default::default()
        };
        store.usage_add("main", id, &turn).unwrap();
        let r = call(
            &c,
            r#"{"id":1,"op":"usage.get","actor":"uran","args":{"range":"5h","agent":"","tool":""}}"#,
        );
        assert_eq!(r["result"]["sessions"][0]["session"], id, "{r}");
        assert_eq!(r["result"]["sessions"][0]["cost_micro_usd"], 20_000_000, "{r}");
        assert_eq!(r["result"]["trend"].as_array().unwrap().len(), 60);
        // 關係圖由主機的稽核讀出；只含選的 Agent
        assert_eq!(r["result"]["talks"], json!({"threads": [], "list": []}));
        audit_first(&c, "chat", None, json!({"action": "send", "chat": id, "agent": "main"})).unwrap();
        for (agent, n) in [("", 1), ("main", 1), ("dev", 0)] {
            let r = call(
                &c,
                &format!(
                    r#"{{"id":1,"op":"usage.get","actor":"uran","args":{{"range":"1h","agent":"{agent}","tool":""}}}}"#
                ),
            );
            let list = r["result"]["talks"]["list"].as_array().unwrap();
            assert_eq!(list.len(), n, "{agent}: {r}");
            if n == 1 {
                assert_eq!(list[0]["from"], "you");
                assert_eq!(list[0]["to"], "agent:main");
                assert_eq!(list[0]["kinds"], json!({"say": 1}));
            }
        }
        // 由另一台來看時，附上那一台在這裡的名稱
        let key = format!("SHA256:{}", "A".repeat(43));
        let mut cfg = Config::load(&c.home).unwrap();
        cfg.host_access.names.insert(key.clone(), "mac".into());
        cfg.save(&c.home).unwrap();
        let ask = r#"{"id":1,"op":"usage.get","actor":"uran","args":{"range":"1h","agent":"","tool":""}}"#;
        assert_eq!(for_host(&key, || call(&c, ask))["result"]["talks"]["asker"], "mac");
        assert_eq!(call(&c, ask)["result"]["talks"].get("asker"), None);
        let dir = super::super::agent::agent_claude_path(&c.home).join("projects/p");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{id}.jsonl")),
            r#"{"type":"assistant","timestamp":"2026-12-17T14:00:01Z","message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":1,"output_tokens":2,"cache_read_input_tokens":3,"cache_creation_input_tokens":4}}}"#,
        )
        .unwrap();
        let get = |agent: &str, session: &str| {
            call(
                &c,
                &format!(
                    r#"{{"id":1,"op":"usage.session","actor":"uran","args":{{"agent":"{agent}","session":"{session}"}}}}"#
                ),
            )
        };
        let r = get("main", id);
        assert_eq!(r["result"]["found"], true, "{r}");
        assert_eq!(r["result"]["main"]["peak_context"], 8, "{r}");
        // 別的 Agent 沒有這個 session 的紀錄：不讀
        assert_eq!(get("other", id)["result"]["found"], false);
        for bad in ["../p", "2926DD8C-1234", "a/b", "abc"] {
            assert_eq!(get("main", bad)["ok"], false, "{bad}");
        }
    }

    /// quota.get：沒有回報時全部 null；有回報時百分比取整數，Agent 名稱中的秘密遮蔽
    #[test]
    fn quota_get_reports_the_latest_window() {
        let (_t, c) = ctx();
        let r = call(&c, r#"{"id":1,"op":"quota.get","actor":"uran","args":{}}"#);
        assert_eq!(
            r["result"],
            json!({"agent": null, "updated": null, "five_hour": null, "seven_day": null}),
            "{r}"
        );
        let now = 1_800_000_000u64;
        let report = crate::quota::Report {
            five_hour: Some(crate::quota::Window {
                used_percentage: 41.6,
                resets_at: now + 3600,
            }),
            seven_day: None,
        };
        crate::quota::record(&c.home, "main", report, now).unwrap();
        let r = call(&c, r#"{"id":1,"op":"quota.get","actor":"uran","args":{}}"#);
        assert_eq!(r["result"]["agent"], "main", "{r}");
        assert_eq!(
            r["result"]["five_hour"],
            json!({"used": 42, "resets_at": now + 3600}),
            "{r}"
        );
        assert_eq!(r["result"]["seven_day"], Value::Null, "{r}");
        // 參數一律拒絕 (不能指定 Agent)
        let r = call(&c, r#"{"id":1,"op":"quota.get","actor":"uran","args":{"agent":"x"}}"#);
        assert_eq!(r["ok"], false, "{r}");
    }

    /// dashboard.get：格數依範圍、誘餌鎖
    #[test]
    fn dashboard_get_aggregates_and_masks() {
        let (_t, c) = ctx();
        for (range, n) in [("1h", 60), ("24h", 72), ("7d", 84)] {
            let r = call(
                &c,
                &format!(r#"{{"id":1,"op":"dashboard.get","actor":"uran","args":{{"range":"{range}"}}}}"#),
            );
            assert_eq!(r["ok"], true, "{r}");
            assert_eq!(r["result"]["trend"].as_array().unwrap().len(), n, "{range}");
            assert_eq!(r["result"]["decoys"], json!([]), "{r}");
        }
        super::super::decoy::lock(&c.home, "web", "/opt/backup/.env", &["open".into()]).unwrap();
        let r = call(
            &c,
            r#"{"id":1,"op":"dashboard.get","actor":"uran","args":{"range":"1h"}}"#,
        );
        assert_eq!(r["result"]["decoys"][0]["environment"], "web");
        assert_eq!(r["result"]["decoys"][0]["events"], json!(["open"]));
        // 設定中的 Agent、Environment 的固定 IP、登記的 repo、系統趨勢 (與長條同格數)
        let mut cfg = Config::load(&c.home).unwrap();
        cfg.agents.insert(
            "lead".into(),
            crate::agents::AgentEntry {
                model: Some("opus".into()),
                ..Default::default()
            },
        );
        cfg.save(&c.home).unwrap();
        let store = Store::open(&c.home).unwrap();
        store.register_repo("lead", "gitlab/g/p/1/repo", 5, "g/p").unwrap();
        drop(store);
        let now = time::now_ms();
        crate::trend::record(
            &c.home,
            &crate::trend::Sample {
                t: now - 30_000,
                cpu: Some(480),
                ram: Some(500),
                swap: None,
                disk: Some(730),
            },
        )
        .unwrap();
        let r = call(
            &c,
            r#"{"id":1,"op":"dashboard.get","actor":"uran","args":{"range":"1h"}}"#,
        );
        let meta = r["result"]["agent_meta"].as_array().unwrap();
        let lead = meta.iter().find(|m| m["name"] == "lead").unwrap();
        assert_eq!(
            lead,
            &json!({"name": "lead", "environment": "default", "model": "opus", "repos": 1})
        );
        assert_eq!(
            r["result"]["env_ips"][0],
            json!({"environment": "default", "ip": "10.231.0.10"})
        );
        assert_eq!(r["result"]["repos"][0]["path"], "gitlab/g/p/1/repo");
        assert_eq!(r["result"]["repos"][0]["project"], "g/p");
        // workspace 裡沒有這個 repo：推送狀態不明
        assert_eq!(r["result"]["repos"][0]["state"], "unknown");
        let system = r["result"]["system"].as_array().unwrap();
        assert_eq!(system.len(), 60);
        assert_eq!(
            system.iter().rev().find(|p| !p.is_null()).unwrap(),
            &json!({"cpu": 480, "ram": 500, "swap": null, "disk": 730})
        );
        // 誘餌的稽核 → 安全事件
        assert!(r["result"]["security"].is_array() && r["result"]["gitlab"].is_array());
        for bad in [
            r#"{"id":1,"op":"dashboard.get","actor":"uran","args":{"range":"1H"}}"#,
            r#"{"id":1,"op":"dashboard.get","actor":"uran","args":{"range":"90d"}}"#,
            r#"{"id":1,"op":"dashboard.get","actor":"uran","args":{}}"#,
            r#"{"id":1,"op":"dashboard.get","actor":"uran","args":{"range":"1h","range":"7d"}}"#,
        ] {
            assert_eq!(call(&c, bad)["ok"], false, "{bad}");
        }
    }

    /// decoy.ack：先寫稽核再解除；沒有鎖、名稱變形都拒絕，其他 Environment 的鎖不受影響
    #[test]
    fn decoy_ack_unlocks_only_the_named_environment() {
        let (_t, c) = ctx();
        let lock = |env: &str| super::super::decoy::lock(&c.home, env, "/opt/backup/.env", &["open".into()]).unwrap();
        lock("web");
        lock("api");
        for bad in [
            r#"{"id":1,"op":"decoy.ack","actor":"uran","args":{"name":"Web"}}"#,
            r#"{"id":1,"op":"decoy.ack","actor":"uran","args":{"name":"web "}}"#,
            r#"{"id":1,"op":"decoy.ack","actor":"uran","args":{"name":"../web"}}"#,
            r#"{"id":1,"op":"decoy.ack","actor":"uran","args":{"name":"w%65b"}}"#,
            r#"{"id":1,"op":"decoy.ack","actor":"uran","args":{"name":"other"}}"#,
            r#"{"id":1,"op":"decoy.ack","actor":"uran","args":{"name":"web","all":true}}"#,
            r#"{"id":1,"op":"decoy.ack","actor":"uran","args":{"name":["web"]}}"#,
        ] {
            assert_eq!(call(&c, bad)["ok"], false, "{bad}");
        }
        let left = super::super::decoy::locks(&c.home).unwrap();
        assert_eq!(left.keys().collect::<Vec<_>>(), ["api", "web"]);
        let r = call(&c, r#"{"id":1,"op":"decoy.ack","actor":"uran","args":{"name":"web"}}"#);
        assert_eq!(r["ok"], true, "{r}");
        let left = super::super::decoy::locks(&c.home).unwrap();
        assert_eq!(left.keys().collect::<Vec<_>>(), ["api"]);
        let log = audit_lines(&c);
        assert!(
            log.contains(r#""event":"decoy""#) && log.contains(r#""action":"ack""#),
            "{log}"
        );
        assert!(log.contains(r#""via":"web""#), "{log}");
        // 已解除的再送一次：拒絕
        let r = call(&c, r#"{"id":1,"op":"decoy.ack","actor":"uran","args":{"name":"web"}}"#);
        assert_eq!(r["ok"], false, "{r}");
    }

    #[test]
    fn pending_lists_disallowed_entries_and_missing_secrets() {
        let (_t, mut c) = ctx();
        let r = call(&c, r#"{"id":1,"op":"pending.list","actor":"uran","args":{}}"#);
        assert_eq!(r["result"], json!([]), "{r}");
        enable_gitlab(&mut c);
        let mut cfg = Config::load(&c.home).unwrap();
        cfg.network = Some(vec!["api.anthropic.com".into(), "host.docker.internal".into()]);
        cfg.save(&c.home).unwrap();
        let r = call(&c, r#"{"id":1,"op":"pending.list","actor":"uran","args":{}}"#);
        assert_eq!(
            r["result"],
            json!([{"kind": "network_disallowed", "count": 1, "at_ms": null}, {"kind": "secret_missing", "count": 1, "at_ms": null}]),
            "{r}"
        );
        // 誘餌檔的鎖：時間為鎖住的時間
        super::super::decoy::lock(&c.home, "web", "/opt/backup/.env", &["open".into()]).unwrap();
        let r = call(&c, r#"{"id":1,"op":"pending.list","actor":"uran","args":{}}"#);
        let decoy = r["result"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["kind"] == "decoy")
            .unwrap()
            .clone();
        assert_eq!(decoy["count"], 1);
        let at = decoy["at_ms"].as_u64().unwrap() as i64;
        assert!((time::now_ms() - at).abs() < 5_000, "{decoy}");
        // 提案：最新一筆的建立時間；學習模式結束：結束的時間 (秒 → 毫秒)
        let now = time::now_ms();
        crate::proposals::propose(&c.home, "workspace", Some("/tmp/ws-x".into()), "uran", now - 7_000).unwrap();
        let now_s = (now / 1000) as u64;
        super::super::learn::save(
            &c.home,
            &super::super::learn::State {
                started_unix: now_s - 600,
                until_unix: now_s - 60,
                ended: true,
            },
        )
        .unwrap();
        let r = call(&c, r#"{"id":1,"op":"pending.list","actor":"uran","args":{}}"#);
        let find = |k: &str| {
            r["result"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["kind"] == k)
                .cloned()
                .unwrap_or_default()
        };
        assert_eq!(find("proposals")["at_ms"], json!(now - 7_000), "{r}");
        assert_eq!(find("learn_review")["at_ms"], json!((now_s - 60) * 1000), "{r}");
    }

    #[test]
    fn logs_read_fixed_files_masked_and_without_following_symlinks() {
        let (t, c) = ctx();
        let path = c.path(super::super::task_run::LOG_FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "one\ntwo topsecretvalue\u{1b}[2J\n").unwrap();
        let r = call(
            &c,
            r#"{"id":1,"op":"logs.get","actor":"uran","args":{"service":"tasks","lines":100}}"#,
        );
        let msgs: Vec<&str> = r["result"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["message"].as_str().unwrap())
            .collect();
        assert_eq!(msgs, ["one", "two [secret]\u{FFFD}[2J"], "{r}");
        // symlink 不跟隨
        std::fs::remove_file(&path).unwrap();
        let other = t.path().join("elsewhere");
        std::fs::write(&other, "private\n").unwrap();
        std::os::unix::fs::symlink(&other, &path).unwrap();
        let r = call(
            &c,
            r#"{"id":2,"op":"logs.get","actor":"uran","args":{"service":"tasks","lines":100}}"#,
        );
        assert_eq!(r["result"]["entries"], json!([]), "{r}");
        // 容器的 log：引擎尚未偵測時拒絕 (不重新偵測)
        let r = call(
            &c,
            r#"{"id":3,"op":"logs.get","actor":"uran","args":{"service":"egress","lines":100}}"#,
        );
        assert_eq!(r["ok"], false, "{r}");
        for bad in [
            r#"{"id":1,"op":"logs.get","actor":"uran","args":{"service":"../../etc/passwd","lines":100}}"#,
            r#"{"id":1,"op":"logs.get","actor":"uran","args":{"service":"egress","lines":5000}}"#,
            r#"{"id":1,"op":"logs.get","actor":"uran","args":{"service":"egress --follow","lines":100}}"#,
        ] {
            assert_eq!(call(&c, bad)["ok"], false, "{bad}");
        }
    }

    #[test]
    fn system_and_usage_without_an_engine_are_empty() {
        let (_t, c) = ctx();
        let r = call(&c, r#"{"id":1,"op":"system.stats","actor":"uran","args":{}}"#);
        assert_eq!(r["result"]["containers"], json!([]), "{r}");
        let r = call(&c, r#"{"id":2,"op":"agents.usage","actor":"uran","args":{}}"#);
        assert_eq!(r["result"], json!({"agents": []}), "{r}");
        // 報表需要容器引擎：拒絕 (不重新偵測)
        let r = call(
            &c,
            r#"{"id":3,"op":"audit.records","actor":"uran","args":{"kind":"tools","days":1,"q":"","agent":"","outcome":"all","page":1,"size":20}}"#,
        );
        assert_eq!(r["ok"], false, "{r}");
        // 網站不能依 agent 篩選
        let r = call(
            &c,
            r#"{"id":4,"op":"audit.records","actor":"uran","args":{"kind":"hosts","days":1,"q":"","agent":"main","outcome":"all","page":1,"size":20}}"#,
        );
        assert_eq!(r["ok"], false, "{r}");
    }
}

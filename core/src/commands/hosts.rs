//! `uran host` 的命令，以及被連的一方：其他電腦的 uran 經 SSH 執行 `uran host serve`，把 stdio 接到 daemon 的
//! unix socket，daemon 執行它送來的 op (`docs/hosts.md`)。連到別台的一方在 [`super::host_link`]。
//!
//! 對方只有 `authorized_keys` 裡的那把 key，能做的事由這裡決定：[`Op::from_host`] 放行的 op、固定的帳號、
//! 寫入類同一個編號只執行一次。

use std::collections::HashSet;
use std::io::{BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::json;
use uran_web_proto::chats::PermitGrant;
use uran_web_proto::wire::{FromHost, Op, Request};

use super::web::{self, Limiter, Masker, OpResult};
use super::{Context, daemon, host_agents, host_follow, host_forward, host_link, policy, web_agents};
use crate::cli::HostCmd;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::Home;
use crate::hosts::{self, Destination, Hello, Host, HostRequest};
use crate::tasks::{Store, host_requests::Begin};
use crate::{process, sanitize, secrets, ssh};

/// daemon 監聽的 socket (`state/` 為 0700)
const SOCKET: &str = "state/host.sock";
/// 同時的連線數：每台電腦兩條；斷線後舊的要一段時間才結束，所以留餘裕
const MAX_CONNECTIONS: usize = 32;
/// 對方每 [`host_link::PING`] 至少送一行；超過這個時間沒有收到就當作斷線
const IDLE: Duration = Duration::from_secs(90);
/// 重讀設定的間隔 (`uran host allow`、`--stop` 多久生效)
const RECHECK: Duration = Duration::from_secs(2);
/// 重送的請求等第一次執行完成的上限
const WAIT_RUNNING: Duration = Duration::from_secs(75);
/// ssh 送來的指令：這條連線的用途
pub const MODE_OPS: &str = "ops";
/// 交換信箱 ([`super::host_agents`])；不是 WebUI 的 op
pub const MAIL: &str = "mail";
/// 送來跟著的設定 ([`super::host_follow`])；不是 WebUI 的 op
pub const FOLLOW: &str = "follow";
/// 轉送 ([`super::host_forward`])
pub const MODE_FORWARD: &str = "forward";

// ---------------------------------------------------------------- 命令

pub fn run(ctx: &mut Context, cmd: HostCmd) -> Result<()> {
    let _lock = match cmd {
        HostCmd::List | HostCmd::Serve { .. } => None,
        _ => Some(policy::lock_and_reload(ctx)?),
    };
    match cmd {
        HostCmd::List => list(ctx),
        HostCmd::Add {
            name,
            destination,
            fingerprint,
        } => add(ctx, &name, &destination, fingerprint.as_deref()),
        HostCmd::Remove { name } => remove(ctx, &name),
        HostCmd::Allow {
            key: Some(key),
            name,
            follow,
            ..
        } => allow(ctx, &key, name.as_deref(), follow),
        HostCmd::Allow { key: None, .. } => stop(ctx),
        HostCmd::Direct { name, agent, all, .. } => direct(ctx, &name, if all { vec!["*".into()] } else { agent }),
        // `commands::run` 已先處理
        HostCmd::Serve { key } => serve_stdio(&key).map(|_| ()),
    }
}

fn list(ctx: &Context) -> Result<()> {
    let running = daemon::running(ctx)?.is_some();
    let states = host_link::saved(&ctx.home);
    for (name, h) in &ctx.cfg.hosts {
        let state = match states.get(name) {
            _ if !running => "uran is not running (uran start)".to_string(),
            Some(s) => s.to_string(),
            None => "connecting".into(),
        };
        println!("{name}\t{}\t{state}", h.destination);
        if !h.directs.is_empty() {
            println!("\tits coordinators may direct here: {}", h.directs.join(", "));
        }
        if let Some(line) = secrets::get(&ctx.home, &hosts::secret(name))? {
            println!(
                "\ton {name}: uran host allow '{} uran-host-{name}'",
                ssh::public_key(&line)?
            );
        }
    }
    if ctx.cfg.host_access.enabled {
        println!("other computers can connect to this uran (uran host allow --stop to turn off)");
        for (key, name) in &ctx.cfg.host_access.names {
            println!("\t{name}\t{key}");
        }
        if let Some(key) = &ctx.cfg.host_access.follows {
            println!("\tthe settings here follow {key}");
        }
    }
    Ok(())
}

fn add(ctx: &mut Context, name: &str, destination: &str, fingerprint: Option<&str>) -> Result<()> {
    if !ssh::valid_name(name) {
        return Err(Error::new("names are [a-z][a-z0-9-]{0,31}"));
    }
    if ctx.cfg.hosts.contains_key(name) {
        return Err(Error::new(format!(
            "{name} already exists; remove it first (uran host remove {name})"
        )));
    }
    let dest = Destination::parse(destination)?;
    let host_key = scan(&dest)?;
    let found = ssh::host_key_fingerprint(&host_key)?;
    match fingerprint {
        Some(f) if f == found => {}
        Some(_) => {
            return Err(Error::new(format!(
                "the fingerprint does not match: {dest} has {found}; do not continue unless you know why it changed"
            )));
        }
        None => {
            let kind = host_key.split(' ').next().unwrap_or_default();
            println!("{dest} has the {kind} host key {found}");
            println!(
                "compare it on that computer: ssh-keygen -lf /etc/ssh/ssh_host_{}_key.pub",
                key_file(kind)
            );
            return Err(Error::new(format!(
                "not added yet; if it is the same, run: uran host add {name} {dest} --fingerprint {found}"
            )));
        }
    }
    let mut cfg = ctx.cfg.clone();
    cfg.hosts.insert(
        name.into(),
        Host {
            destination: dest.to_string(),
            host_key,
            directs: Vec::new(),
        },
    );
    cfg.check_saving()?;
    let line = ssh::generate(name)?;
    // 先寫私鑰再存設定：設定沒有存成時不留下私鑰
    secrets::set(&ctx.home, &hosts::secret(name), &line)?;
    if let Err(e) = cfg.save(&ctx.home) {
        secrets::unset(&ctx.home, &hosts::secret(name))?;
        return Err(e);
    }
    ctx.cfg = cfg;
    policy::audit(
        ctx,
        json!({"key": format!("hosts.{name}"), "op": "add", "value": dest.to_string(), "host_key": found, "loosening": true}),
    );
    println!("added {name}; now run this on {name} and follow what it prints:");
    println!(
        "uran host allow '{} uran-host-{name}' --follow",
        ssh::public_key(&line)?
    );
    println!(
        "--follow makes the settings there follow this computer (they replace what is there; secrets and keys are not copied); leave it out to keep them separate"
    );
    Ok(())
}

fn key_file(kind: &str) -> &'static str {
    match kind {
        "ssh-ed25519" => "ed25519",
        "ssh-rsa" => "rsa",
        _ => "ecdsa",
    }
}

fn scan(dest: &Destination) -> Result<String> {
    let mut cmd = std::process::Command::new("ssh-keyscan");
    cmd.args(["-T", "5", "-t", "ed25519,ecdsa,rsa", "-p", &dest.port.to_string()])
        .arg("--")
        .arg(&dest.host);
    process::capture(&mut cmd, None, Duration::from_secs(15), 64 * 1024)
        .and_then(|out| ssh::scanned_host_key(&String::from_utf8_lossy(&out)))
        .ok_or_else(|| {
            Error::new(format!(
                "no SSH server answered at {} port {}; check the address, and that SSH is on there",
                dest.host, dest.port
            ))
        })
}

fn remove(ctx: &mut Context, name: &str) -> Result<()> {
    let mut cfg = ctx.cfg.clone();
    let known = cfg.hosts.remove(name).is_some();
    // `add` 在寫入私鑰後中斷時留下的也刪除
    if !known && !(ssh::valid_name(name) && secrets::is_set(&ctx.home, &hosts::secret(name))?) {
        return Err(Error::new(format!("no host {name} (uran host list)")));
    }
    if known {
        hosts::forget(&mut cfg, name);
        cfg.save(&ctx.home)?;
        ctx.cfg = cfg;
    }
    secrets::unset(&ctx.home, &hosts::secret(name))?;
    policy::audit(ctx, json!({"key": format!("hosts.{name}"), "op": "remove"}));
    println!("removed {name}; also delete its line (ending in uran-host) from ~/.ssh/authorized_keys on that computer");
    Ok(())
}

/// 那台主機的主對話可以指揮的這台電腦的 Agent
fn direct(ctx: &mut Context, name: &str, agents: Vec<String>) -> Result<()> {
    let mut cfg = ctx.cfg.clone();
    if let Some(a) = agents.iter().find(|a| *a != "*" && !cfg.agents.contains_key(*a)) {
        return Err(Error::new(format!("no agent {a:?} here")));
    }
    let h = cfg
        .hosts
        .get_mut(name)
        .ok_or_else(|| Error::new(format!("no host {name} (uran host list)")))?;
    let loosening = agents.iter().any(|a| !h.directs.contains(a));
    h.directs = agents.clone();
    cfg.save(&ctx.home)?;
    ctx.cfg = cfg;
    policy::audit(
        ctx,
        json!({"key": format!("hosts.{name}.directs"), "value": agents, "loosening": loosening}),
    );
    if agents.is_empty() {
        println!("{name} can no longer direct agents here");
    } else {
        println!(
            "coordinator chats on {name} may now open and direct threads here: {}",
            agents.join(", ")
        );
        println!("they cannot approve anything here; you still decide every approval and permission prompt");
        println!(
            "on {name}, name this computer once: uran host allow '<key>' --name <name>, then add <name>/<agent> to that agent's coordinates"
        );
    }
    Ok(())
}

fn allow(ctx: &mut Context, key: &str, name: Option<&str>, follow: bool) -> Result<()> {
    let key = hosts::parse_public_key(key)?;
    let from = ssh::host_key_fingerprint(&key)?;
    let exe = program()?;
    let root = ctx.home.root.to_string_lossy().into_owned();
    let default = crate::home::user_home()
        .ok()
        .and_then(|h| h.join(".uran").canonicalize().ok())
        .is_some_and(|d| d == ctx.home.root);
    let line = hosts::authorized_line(&exe, (!default).then_some(root.as_str()), &key)?;
    let mut cfg = ctx.cfg.clone();
    cfg.host_access.enabled = true;
    // 重新加入的電腦換了 key：名稱改給新的 key，設定不再跟著舊的
    let mut same = cfg.host_access.follows.as_ref() == Some(&from);
    if let Some(n) = name {
        let access = &mut cfg.host_access;
        access.names.retain(|k, old| {
            let keep = old != n;
            if !keep && access.follows.as_ref() == Some(k) {
                access.follows = None;
                same = true;
            }
            keep
        });
    }
    if let Some(n) = name
        && let Some(old) = cfg.host_access.names.insert(from.clone(), n.into())
        && old != n
    {
        hosts::forget(&mut cfg, &old);
    }
    if follow {
        cfg.host_access.follows = Some(from.clone());
    } else if cfg.host_access.follows.as_ref() == Some(&from) {
        cfg.host_access.follows = None;
    }
    // 換成跟著另一台，或不再跟著：上一台送來的紀錄不留
    if cfg.host_access.follows.is_none() || (follow && !same) {
        host_follow::forget(&ctx.home)?;
    }
    if cfg.host_access != ctx.cfg.host_access {
        cfg.save(&ctx.home)?;
        ctx.cfg = cfg;
    }
    policy::audit(
        ctx,
        json!({"key": "host_access", "op": "allow", "host_key": from, "name": name, "follow": follow, "loosening": true}),
    );
    println!("the uran with this key can use the agents here: chats, tasks, approvals and records.");
    println!(
        "it can approve packages, components and forwards that agents ask for, which adds them to the settings here."
    );
    if follow {
        println!("the settings, allowlists, agents, environments and Claude files here now follow that computer:");
        println!(
            "they are replaced when it connects and whenever it changes them. what is here now is kept in {root}/state/follow/before."
        );
        println!("secrets, keys and logins are not copied, and it gets no shell.");
    } else {
        println!("it cannot change anything else in the settings, allowlists or keys, and it gets no shell.");
        println!("to make the settings here follow that computer, run this again with --follow.");
    }
    println!("uran does not edit your SSH files; run this to let it log in:");
    println!("mkdir -p -m 700 ~/.ssh && echo '{line}' >> ~/.ssh/authorized_keys && chmod 600 ~/.ssh/authorized_keys");
    if daemon::running(ctx)?.is_none() {
        println!("then start uran here: uran start");
    }
    Ok(())
}

fn stop(ctx: &mut Context) -> Result<()> {
    let mut cfg = ctx.cfg.clone();
    cfg.host_access.enabled = false;
    // 重新允許時要再指定一次
    cfg.host_access.follows = None;
    cfg.save(&ctx.home)?;
    host_follow::forget(&ctx.home)?;
    ctx.cfg = cfg;
    policy::audit(ctx, json!({"key": "host_access", "op": "stop"}));
    println!(
        "other computers can no longer connect; also delete the lines ending in uran-host from ~/.ssh/authorized_keys"
    );
    Ok(())
}

/// `authorized_keys` 用的執行檔路徑：PATH 中指到同一個檔案的優先 (套件管理工具升級後，真正的路徑會改變)
fn program() -> Result<String> {
    let exe = std::env::current_exe().map_err(|e| Error::io("uran", e))?;
    let real = exe.canonicalize().map_err(|e| Error::io(exe.display(), e))?;
    let in_path = std::env::var_os("PATH").and_then(|p| {
        std::env::split_paths(&p)
            .map(|d| d.join("uran"))
            .find(|p| p.is_absolute() && p.canonicalize().is_ok_and(|c| c == real))
    });
    Ok(in_path.unwrap_or(real).to_string_lossy().into_owned())
}

// ---------------------------------------------------------------- `uran host serve` (sshd 執行)

/// stdio 接到 daemon 的 socket。用途由對方在 ssh 指定的指令決定 (sshd 放在 `SSH_ORIGINAL_COMMAND`)，不是 shell 指令
pub fn serve_stdio(key: &str) -> Result<ExitCode> {
    if !hosts::valid_fingerprint(key) {
        return Err(Error::new("run by sshd only (uran host allow)"));
    }
    let mode = match std::env::var("SSH_ORIGINAL_COMMAND").as_deref() {
        Ok(MODE_OPS) => MODE_OPS,
        Ok(MODE_FORWARD) => MODE_FORWARD,
        _ => {
            return Err(Error::new(
                "this key only connects another uran to this one; it cannot open a shell or run commands",
            ));
        }
    };
    let home = Home::open()?;
    let mut to = UnixStream::connect(home.path(SOCKET)).map_err(|_| {
        Error::new("uran is not running there, or does not accept connections (uran start, uran host allow)")
    })?;
    let io = |e| Error::io("host connection", e);
    let mut from = to.try_clone().map_err(io)?;
    to.write_all(format!("{mode} {key}\n").as_bytes()).map_err(io)?;
    std::thread::spawn(move || {
        let _ = relay(&mut std::io::stdin().lock(), &mut to);
        // SSH 斷線：daemon 收到 EOF 後結束這條連線，下面的 copy 跟著結束
        let _ = to.shutdown(std::net::Shutdown::Write);
    });
    let _ = relay(&mut from, &mut std::io::stdout().lock());
    Ok(ExitCode::SUCCESS)
}

/// 收到多少就送出多少 (`std::io::copy` 會把 stdout 的緩衝裝滿才送)
fn relay(from: &mut impl Read, to: &mut impl Write) -> std::io::Result<()> {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match from.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => to.write_all(&buf[..n]).and_then(|()| to.flush())?,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

// ---------------------------------------------------------------- daemon：接受連線

/// 進行中的連線：關掉 `host_access` 時切斷
#[derive(Default)]
struct Connections(Mutex<Vec<(u64, UnixStream)>>);

impl Connections {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<(u64, UnixStream)>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 名額滿了為 `None`
    fn add(&self, s: &UnixStream) -> Option<u64> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut l = self.lock();
        if l.len() >= MAX_CONNECTIONS {
            return None;
        }
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        l.push((id, s.try_clone().ok()?));
        Some(id)
    }

    fn remove(&self, id: u64) {
        self.lock().retain(|(i, _)| *i != id);
    }

    fn close_all(&self) {
        for (_, s) in self.lock().iter() {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// daemon：`host_access.enabled` 時在 [`SOCKET`] 接受連線，設定改變後 [`RECHECK`] 內生效。讀不到設定時不接受
pub fn serve(ctx: &Context, mask: &Masker) {
    let path = ctx.path(SOCKET);
    let access = Access::default();
    let conns = Connections::default();
    std::thread::scope(|scope| {
        let mut listener: Option<UnixListener> = None;
        let mut failed = false;
        let mut follows = ctx.cfg.host_access.follows.clone();
        loop {
            let now = Config::load_readonly(&ctx.home)
                .map(|c| c.host_access)
                .unwrap_or_default();
            let on = now.enabled;
            // 跟著誰在連上時告訴對方：改變時切斷，對方會自動重連
            if follows != now.follows {
                follows = now.follows;
                conns.close_all();
            }
            if !on {
                if listener.take().is_some() {
                    let _ = std::fs::remove_file(&path);
                    conns.close_all();
                    dlog!("hosts: other computers can no longer connect");
                }
                failed = false;
            } else if listener.is_none() {
                match listen(&path) {
                    Ok(l) => {
                        listener = Some(l);
                        dlog!("hosts: other computers can connect");
                    }
                    Err(e) if !failed => {
                        failed = true;
                        dlog!("hosts: cannot listen on {SOCKET}: {e}");
                    }
                    Err(_) => {}
                }
            }
            let until = Instant::now() + RECHECK;
            while Instant::now() < until {
                let Some(Ok((stream, _))) = listener.as_ref().map(UnixListener::accept) else {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                let Some(id) = conns.add(&stream) else { continue };
                let (access, conns) = (&access, &conns);
                scope.spawn(move || {
                    if let Err(e) = connection(ctx, mask, access, &stream) {
                        dlog!("hosts: {}", sanitize::terminal_safe(&e.0));
                    }
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                    conns.remove(id);
                });
            }
        }
    });
}

fn listen(path: &std::path::Path) -> std::io::Result<UnixListener> {
    use std::os::unix::fs::PermissionsExt;
    // 上一個 daemon 留下的；同時只有一個 daemon (pid 檔的鎖)
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let l = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    l.set_nonblocking(true)?;
    Ok(l)
}

fn connection(ctx: &Context, mask: &Masker, access: &Access, stream: &UnixStream) -> Result<()> {
    let io = |e| Error::io("connection from another computer", e);
    stream.set_nonblocking(false).map_err(io)?;
    stream.set_read_timeout(Some(IDLE)).map_err(io)?;
    stream.set_write_timeout(Some(IDLE)).map_err(io)?;
    let mut reader = BufReader::new(stream);
    let first = daemon::read_line(&mut reader, 256).map_err(io)?.unwrap_or_default();
    let first = String::from_utf8_lossy(&first).into_owned();
    let Some((mode, key)) = first
        .split_once(' ')
        .filter(|(m, k)| [MODE_OPS, MODE_FORWARD].contains(m) && hosts::valid_fingerprint(k))
    else {
        return Err(Error::new(
            "a connection from another computer started with an unknown line",
        ));
    };
    dlog!("hosts: connected ({mode}, {key})");
    let hello = serde_json::to_string(&Hello::current(follows(ctx, key))).map_err(|e| Error::new(e.to_string()))?;
    if mode == MODE_FORWARD {
        let mut out = stream.try_clone().map_err(io)?;
        writeln!(out, "{hello}").map_err(io)?;
        host_forward::Mux::new(Box::new(out)).read(reader, Some(&|port| web_agents::forwarded_ports().contains(&port)));
    } else {
        let _ = web::serve_lines(reader, stream, &hello, 1, &|line| access.handle(ctx, mask, key, line));
    }
    dlog!("hosts: disconnected ({mode}, {key})");
    Ok(())
}

// ---------------------------------------------------------------- daemon：執行請求

/// 所有連線共用：限流，與正在執行的寫入
#[derive(Default)]
pub struct Access {
    limiter: Limiter,
    running: Mutex<HashSet<String>>,
}

/// 執行中的寫入；結束 (含 panic) 時移除
struct Running<'a>(&'a Access, &'a str);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.lock().remove(self.1);
    }
}

impl Access {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.running.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 一行請求 → 一行回覆。`key`：對方的 key，記進稽核
    pub fn handle(&self, ctx: &Context, mask: &Masker, key: &str, line: &[u8]) -> String {
        let Ok(raw) = serde_json::from_slice::<HostRequest>(line) else {
            return web::reply_line(0, Err("request: fields or types do not match".into()));
        };
        let id = raw.id;
        web::reply_line(id, self.answer(ctx, mask, key, raw))
    }

    fn answer(&self, ctx: &Context, mask: &Masker, key: &str, raw: HostRequest) -> OpResult {
        if raw.op == MAIL {
            let bag = serde_json::from_value(raw.args).map_err(|_| "mail: fields or types do not match".to_string())?;
            let out = host_agents::exchange(&ctx.home, &format!("key:{key}"), bag).map_err(web::internal)?;
            return serde_json::to_value(out).map_err(|e| web::internal(Error::new(e.to_string())));
        }
        if raw.op == FOLLOW {
            if !follows(ctx, key) {
                return Err("the settings here do not follow this computer".into());
            }
            return host_follow::receive(ctx, key, raw.args);
        }
        // 帳號由這一方填：對方不能指定
        let line = json!({"id": raw.id, "op": raw.op, "actor": ctx.cfg.web.user, "args": raw.args}).to_string();
        let req = Request::parse(line.as_bytes()).map_err(|(_, why)| why.to_string())?;
        match req.op.from_host() {
            FromHost::Allowed => refused(ctx, key, &req.op)?,
            // 跟著的設定由 [`web::execute`] 擋下；其他的 (重啟、清除 mirror 等) 可以
            FromHost::Settings if follows(ctx, key) => {}
            FromHost::Settings => {
                return Err(format!(
                    "{} changes the settings of this computer; {THERE}",
                    req.op.name()
                ));
            }
            FromHost::Keys => {
                return Err(format!(
                    "{} changes the secrets or keys of this computer; {THERE}",
                    req.op.name()
                ));
            }
            FromHost::WebOnly => return Err(format!("{} is not available from another computer", req.op.name())),
        }
        let run = || web::for_host(key, || web::execute(ctx, mask, &self.limiter, &req));
        if !req.op.writes() {
            return run();
        }
        let Some(request) = raw.request.as_deref().filter(|r| hosts::valid_request(r)) else {
            return Err("request: a write needs a request ID".into());
        };
        self.once(ctx, request, &line_hash(&req), run)
    }

    /// 同一個編號只執行一次；重送時回第一次的結果
    fn once(&self, ctx: &Context, request: &str, hash: &str, run: impl FnOnce() -> OpResult) -> OpResult {
        let store = Store::open(&ctx.home).map_err(web::internal)?;
        let begin = {
            // 登記與加入 running 之間，重送的同一個請求不會看到「沒有在執行」
            let mut running = self.lock();
            let b = store.host_request_begin(request, hash).map_err(web::internal)?;
            if b == Begin::New {
                running.insert(request.to_string());
            }
            b
        };
        let done = match begin {
            Begin::Conflict => return Err("request: this request ID was used for something else".into()),
            Begin::New => {
                let _running = Running(self, request);
                let result = run();
                let reply = serde_json::to_string(&result).map_err(|e| web::internal(Error::new(e.to_string())))?;
                if let Err(e) = store.host_request_finish(request, &reply) {
                    // 已經執行了：照實回覆，只是重送時會說結果不明
                    let _ = web::internal(e);
                }
                return result;
            }
            Begin::Seen(done) => done,
        };
        let deadline = Instant::now() + WAIT_RUNNING;
        let mut done = done;
        loop {
            if let Some(reply) = done {
                return serde_json::from_str::<OpResult>(&reply)
                    .map_err(|e| web::internal(Error::new(e.to_string())))?;
            }
            // 先看有沒有在執行再讀結果：執行完先寫結果才移除，不會兩個都沒看到
            let running = self.lock().contains(request);
            done = match store.host_request_begin(request, hash).map_err(web::internal)? {
                Begin::Seen(r) => r,
                _ => None,
            };
            if done.is_none() && !running {
                return Err(
                    "uran restarted there during this operation, so its result is unknown; check before trying again"
                        .into(),
                );
            }
            if done.is_none() {
                if Instant::now() >= deadline {
                    return Err("this operation is still running there; check its result before trying again".into());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

/// op 與參數的 SHA-256 (解析後的，與欄位順序、空白無關)
fn line_hash(req: &Request) -> String {
    crate::assets::sha256_hex(format!("{}\0{}", req.op.name(), req.op.args_json()).as_bytes())
}

const THERE: &str = "do it there (its own WebUI, or uran in its terminal)";

/// 這台的設定跟著這把 key 的電腦 (`uran host allow --follow`)。每次重讀，收回後立刻生效；讀不到時不是
fn follows(ctx: &Context, key: &str) -> bool {
    Config::load_readonly(&ctx.home)
        .is_ok_and(|c| c.host_access.enabled && c.host_access.follows.as_deref() == Some(key))
}

/// op 放行，但這個內容會改設定：這台跟著的電腦才行 (跟著的設定另由 [`host_follow::guard`] 擋下)
fn refused(ctx: &Context, key: &str, op: &Op) -> std::result::Result<(), String> {
    if follows(ctx, key) {
        return Ok(());
    }
    match op {
        Op::ForwardStart(f) if f.permanent => {
            Err(format!("a permanent forward is a setting of this computer; {THERE}"))
        }
        Op::ForwardDb(f) if f.permanent => Err(format!("a permanent forward is a setting of this computer; {THERE}")),
        Op::ForwardStop(s) if s.permanent => Err(format!("a permanent forward is a setting of this computer; {THERE}")),
        Op::ApprovalsDecide(d) if d.approve => {
            let ap = Store::open(&ctx.home)
                .and_then(|s| s.approval(web::id_i64(d.id)))
                .map_err(web::internal)?;
            match ap {
                Some(a) if a.action == daemon::SETTING_ACTION => Err(format!(
                    "approval {} changes the settings of this computer; {THERE}",
                    a.id
                )),
                _ => Ok(()),
            }
        }
        // 永久允許會改 `permissions.rules`
        Op::ChatsPermit(p) if p.grant == Some(PermitGrant::Always) => Err(format!(
            "always allowing it changes the permission rules of this computer; {THERE}"
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    struct Fixture {
        _tmp: tempfile::TempDir,
        ctx: Context,
        mask: Masker,
        access: Access,
    }

    const KEY: &str = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        Config::default().save(&home).unwrap();
        Fixture {
            _tmp: tmp,
            ctx: Context::for_test(home, Config::default()),
            mask: Masker::new(&[]),
            access: Access::default(),
        }
    }

    impl Fixture {
        fn raw(&self, line: &str) -> std::result::Result<Value, String> {
            let v: Value =
                serde_json::from_str(&self.access.handle(&self.ctx, &self.mask, KEY, line.as_bytes())).unwrap();
            if v["ok"] == true {
                Ok(v["result"].clone())
            } else {
                Err(v["error"].as_str().unwrap().to_string())
            }
        }

        fn call(&self, op: &str, args: Value, request: Option<&str>) -> std::result::Result<Value, String> {
            let mut v = json!({"id": 1, "op": op, "args": args});
            if let Some(r) = request {
                v["request"] = json!(r);
            }
            self.raw(&v.to_string())
        }

        fn titles(&self) -> Vec<String> {
            let s = Store::open(&self.ctx.home).unwrap();
            s.recent(true, 100, None)
                .unwrap()
                .into_iter()
                .map(|t| t.title)
                .collect()
        }

        fn audit(&self) -> String {
            std::fs::read_dir(self.ctx.path("state/audit"))
                .map(|d| {
                    d.flatten()
                        .map(|f| std::fs::read_to_string(f.path()).unwrap_or_default())
                        .collect()
                })
                .unwrap_or_default()
        }
    }

    fn rid(n: u8) -> String {
        format!("{n:02x}").repeat(16)
    }

    #[test]
    fn a_resent_write_runs_once_and_returns_the_first_result() {
        let f = fixture();
        let args = json!({"title": "one", "body": ""});
        let first = f.call("tasks.add", args.clone(), Some(&rid(1))).unwrap();
        assert_eq!(f.call("tasks.add", args.clone(), Some(&rid(1))).unwrap(), first);
        assert_eq!(f.titles(), ["one"]);
        // 同一個編號、不同的內容或 op：不執行
        let other = json!({"title": "two", "body": ""});
        assert!(
            f.call("tasks.add", other, Some(&rid(1)))
                .unwrap_err()
                .contains("something else")
        );
        assert!(f.call("tasks.cancel", json!({"id": 1}), Some(&rid(1))).is_err());
        assert_eq!(f.titles(), ["one"]);
        // 失敗的結果也是第一次的
        let e = f.call("tasks.cancel", json!({"id": 99}), Some(&rid(2))).unwrap_err();
        assert_eq!(f.call("tasks.cancel", json!({"id": 99}), Some(&rid(2))).unwrap_err(), e);
        // 新的編號：另一次操作
        f.call("tasks.add", args, Some(&rid(3))).unwrap();
        assert_eq!(f.titles().len(), 2);
        // 稽核分得出是別台送來的，也記下是哪把 key
        let log = f.audit();
        assert!(log.contains(r#""via":"host""#) && log.contains(KEY), "{log}");
        assert!(!log.contains(r#""via":"web""#), "{log}");
    }

    #[test]
    fn the_same_write_sent_twice_at_once_runs_once() {
        let f = fixture();
        let results: Vec<_> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..6)
                .map(|_| s.spawn(|| f.call("tasks.add", json!({"title": "x", "body": ""}), Some(&rid(1)))))
                .collect();
            hs.into_iter().map(|h| h.join().unwrap().unwrap()).collect()
        });
        assert!(results.iter().all(|r| *r == results[0]));
        assert_eq!(f.titles(), ["x"]);
    }

    /// 執行時 daemon 中斷：不重做，也不說成功
    #[test]
    fn an_interrupted_write_is_reported_as_unknown() {
        let f = fixture();
        let args = json!({"title": "x", "body": ""});
        let line = json!({"id": 1, "op": "tasks.add", "actor": "uran", "args": args}).to_string();
        let hash = line_hash(&Request::parse(line.as_bytes()).unwrap());
        let s = Store::open(&f.ctx.home).unwrap();
        assert_eq!(s.host_request_begin(&rid(1), &hash).unwrap(), Begin::New);
        assert!(
            f.call("tasks.add", args, Some(&rid(1)))
                .unwrap_err()
                .contains("unknown")
        );
        assert!(f.titles().is_empty());
    }

    #[test]
    fn settings_and_keys_cannot_be_changed_from_another_computer() {
        let f = fixture();
        let before = std::fs::read_to_string(f.ctx.path("settings.toml")).unwrap();
        for (op, args) in [
            (
                "network.allow",
                json!({"domain": "example.com", "include_subdomains": false}),
            ),
            ("environments.delete", json!({"name": "default"})),
            ("agents.delete", json!({"name": "default"})),
            ("ssh.remove", json!({"name": "x"})),
            ("system.apply", json!({})),
        ] {
            let e = f.call(op, args, Some(&rid(1))).unwrap_err();
            assert!(e.contains("do it there"), "{op}: {e}");
        }
        for permanent in [
            (
                "forward.start",
                json!({"environment": "default", "port": 3000, "minutes": 1, "permanent": true}),
            ),
            ("forward.db", json!({"port": 15432, "minutes": 1, "permanent": true})),
            (
                "forward.stop",
                json!({"environment": "default", "port": 3000, "permanent": true}),
            ),
        ] {
            let e = f.call(permanent.0, permanent.1, Some(&rid(2))).unwrap_err();
            assert!(e.contains("permanent forward"), "{e}");
        }
        assert!(
            f.call("session.login", json!({}), Some(&rid(3)))
                .unwrap_err()
                .contains("not available")
        );
        assert_eq!(std::fs::read_to_string(f.ctx.path("settings.toml")).unwrap(), before);
        assert!(f.audit().is_empty(), "nothing was accepted");
    }

    /// 設定跟著這把 key 時，它可以改依機器而定的設定；秘密與金鑰、WebUI 自己的事件不行，別把 key 也不行。收回後立刻失效
    #[test]
    fn the_followed_computer_changes_machine_settings_but_not_keys() {
        let mut f = fixture();
        let allow_domain = |d: &str| json!({"domain": d, "include_subdomains": false});
        let set = |f: &mut Fixture, enabled: bool, keys: &[&str]| {
            let mut c = Config::load(&f.ctx.home).unwrap();
            c.host_access.enabled = enabled;
            c.host_access.follows = keys.first().map(|k| k.to_string());
            c.save(&f.ctx.home).unwrap();
        };
        let other = KEY.replace("AAA", "BBB");
        set(&mut f, true, &[&other]);
        assert!(
            f.call("network.allow", allow_domain("a.example"), Some(&rid(1)))
                .is_err()
        );
        set(&mut f, true, &[KEY]);
        // 跟著的設定只由 `follow` 送來；依機器而定的可以從那台改
        let one = |key: &str, v: Value| json!({"changes": [{"key": key, "value": v}]});
        let e = f
            .call("config.set", one("agent.image_max_age_days", json!(123)), Some(&rid(7)))
            .unwrap_err();
        assert!(e.contains("follow"), "{e}");
        f.call("config.set", one("agent.prevent_sleep", json!(false)), Some(&rid(2)))
            .unwrap();
        assert!(!Config::load(&f.ctx.home).unwrap().agent.prevent_sleep);
        for (op, args) in [
            ("secrets.set", json!({"name": "gitlab-bot-token", "value": "x"})),
            ("ssh.remove", json!({"name": "x"})),
            ("env_secrets.unset", json!({"environment": "default", "name": "X"})),
        ] {
            let e = f.call(op, args, Some(&rid(3))).unwrap_err();
            assert!(e.contains("secrets or keys"), "{op}: {e}");
        }
        assert!(
            f.call("session.login", json!({}), Some(&rid(4)))
                .unwrap_err()
                .contains("not available")
        );
        // 不能替自己或別台加權限：沒有這個設定鍵
        for key in ["host_access.follows", "host_access.enabled", "hosts.x.directs"] {
            let args = json!({"changes": [{"key": key, "value": true}]});
            assert!(f.call("config.set", args, Some(&rid(5))).is_err(), "{key}");
        }
        for (enabled, keys) in [(true, &[][..]), (false, &[KEY][..])] {
            set(&mut f, enabled, keys);
            let args = one("agent.prevent_sleep", json!(true));
            let e = f.call("config.set", args, Some(&rid(6))).unwrap_err();
            assert!(e.contains("do it there"), "{e}");
        }
        assert!(!Config::load(&f.ctx.home).unwrap().agent.prevent_sleep);
        // 不跟著的 key 不能送設定
        let e = f.raw(&json!({"id": 1, "op": "follow", "args": {"hash": "x"}}).to_string());
        assert!(e.unwrap_err().contains("do not follow"));
    }

    /// `--follow` 只給那把 key；不帶時收回，換 key 後舊的也不留
    #[test]
    fn only_one_computer_is_followed() {
        let mut f = fixture();
        let keys: Vec<String> = ["a", "b"]
            .map(|n| ssh::public_key(&ssh::generate(n).unwrap()).unwrap())
            .to_vec();
        let print = |k: &str| ssh::host_key_fingerprint(&hosts::parse_public_key(k).unwrap()).unwrap();
        let leader = |f: &Fixture| f.ctx.cfg.host_access.follows.clone();
        allow(&mut f.ctx, &keys[0], Some("mac"), true).unwrap();
        assert_eq!(leader(&f), Some(print(&keys[0])));
        allow(&mut f.ctx, &keys[1], Some("mac"), true).unwrap();
        assert_eq!(leader(&f), Some(print(&keys[1])));
        // 再允許一台不影響
        allow(&mut f.ctx, &keys[0], Some("other"), false).unwrap();
        assert_eq!(leader(&f), Some(print(&keys[1])));
        allow(&mut f.ctx, &keys[1], None, false).unwrap();
        assert!(leader(&f).is_none());
        allow(&mut f.ctx, &keys[1], None, true).unwrap();
        stop(&mut f.ctx).unwrap();
        assert!(leader(&f).is_none());
    }

    /// 權限詢問的「永久允許」改的是規則：只能在那台；其他答案照常處理 (這裡沒有這個詢問)
    #[test]
    fn a_rule_is_not_changed_from_another_computer() {
        let f = fixture();
        let id = "0f8fad5b-d9cb-469f-a165-70867728950e";
        let permit = |grant: &str, r: u8| {
            let args = json!({"id": id, "request_id": id, "allow": true, "grant": grant});
            f.call("chats.permit", args, Some(&rid(r))).unwrap_err()
        };
        assert!(permit("always", 1).contains("do it there"));
        assert!(!permit("hour", 2).contains("do it there"));
    }

    /// 重新加入的電腦有新的 key：名稱跟著換，指揮它的設定不變；用在另一台的名稱仍拒絕
    #[test]
    fn a_name_moves_to_the_new_key() {
        let mut f = fixture();
        let keys: Vec<String> = ["a", "b"]
            .map(|n| ssh::public_key(&ssh::generate(n).unwrap()).unwrap())
            .to_vec();
        allow(&mut f.ctx, &keys[0], Some("mac"), false).unwrap();
        allow(&mut f.ctx, &keys[1], Some("mac"), false).unwrap();
        let names = &f.ctx.cfg.host_access.names;
        assert_eq!(names.len(), 1);
        assert_eq!(names[&ssh::host_key_fingerprint(&keys[1]).unwrap()], "mac");
    }

    /// 變形的請求：大小寫、空白、多餘或重複的欄位、自己帶 actor、缺編號
    #[test]
    fn malformed_requests_are_refused() {
        let f = fixture();
        let r = rid(1);
        let add = r#""args":{"title":"x","body":""}"#;
        for line in [
            format!(r#"{{"id":1,"op":"Tasks.add","request":"{r}",{add}}}"#),
            format!(r#"{{"id":1,"op":"tasks.add ","request":"{r}",{add}}}"#),
            format!(r#"{{"id":1,"op":"tasks.add\u0000","request":"{r}",{add}}}"#),
            format!(r#"{{"id":1,"op":"tasks.add","actor":"root","request":"{r}",{add}}}"#),
            format!(r#"{{"id":1,"op":"status","op":"tasks.add","request":"{r}",{add}}}"#),
            format!(r#"{{"id":1,"op":"tasks.add",{add}}}"#),
            r#"{"id":1,"op":"tasks.add","request":"","args":{"title":"x","body":""}}"#.into(),
            format!(
                r#"{{"id":1,"op":"tasks.add","request":"{}",{add}}}"#,
                rid(0xab).to_uppercase()
            ),
            format!(r#"{{"id":1,"op":"tasks.add","request":"{r}","args":{{"title":"x","body":"","actor":"root"}}}}"#),
            format!(r#"{{"id":-1,"op":"tasks.add","request":"{r}",{add}}}"#),
            "not json".into(),
            "[]".into(),
            format!(
                r#"{{"id":1,"op":"status","args":{}1{}}}"#,
                "[".repeat(100),
                "]".repeat(100)
            ),
        ] {
            assert!(f.raw(&line).is_err(), "{line}");
        }
        assert!(f.titles().is_empty());
    }

    /// Agent 提出的設定變更：從別台只能拒絕，不能核准
    #[test]
    fn setting_approvals_are_decided_on_their_own_computer() {
        let f = fixture();
        let s = Store::open(&f.ctx.home).unwrap();
        let task = s.add("t", "", "user").unwrap();
        let ask = |action: &str, hash: &str| {
            s.request_approval(task, "default", action, hash, "summary", "{}")
                .unwrap()
        };
        let id = ask(daemon::SETTING_ACTION, "h1");
        let e = f
            .call("approvals.decide", json!({"id": id, "approve": true}), Some(&rid(1)))
            .unwrap_err();
        assert!(e.contains("changes the settings"), "{e}");
        assert_eq!(s.approval(id).unwrap().unwrap().status, "pending");
        f.call("approvals.decide", json!({"id": id, "approve": false}), Some(&rid(2)))
            .unwrap();
        assert_eq!(s.approval(id).unwrap().unwrap().status, "denied");
    }
}

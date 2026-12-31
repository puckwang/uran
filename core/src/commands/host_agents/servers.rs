//! `share_server`：Agent 把容器內的 server 分享給另一台主機的 Agent 連 (`docs/hosts.md`「連 server」)。
//!
//! 每一台各記一筆 ([`crate::tasks::server_shares`])，編號相同。連的那台在 Agent 的容器內開 port ([`LISTEN`])，連線經主機
//! 之間的通道 ([`Dest::Server`]) 送到 server 所在的那台。對方只說是哪一個分享：容器與 port 查自己的紀錄，每條連線都再檢查一次。
//! 允不允許由連著兩邊的那台 (manager) 決定 ([`allowed`])。

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uran_web_proto::wire::ServerView;

use super::super::host_forward::{self, Dest, Mux, Reach, Target};
use super::super::sock::Sock;
use super::super::{forward, services, web_chats};
use super::{Call, some};
use crate::agents::{COORDINATE_ALL, MIN_FORWARD_PORT, far_name, host_agent};
use crate::commands::{Context, chat, daemon, threads};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::Home;
use crate::tasks::Store;
use crate::tasks::host_mail::{Directs, Mail};
use crate::tasks::server_shares::Share;
use crate::{hosts, sanitize, time};

pub(in crate::commands) const TOOL: &str = "share_server";
/// 信箱中的種類：這個分享結束了
pub(super) const END: &str = "server_end";
/// 分享時的 WebUI 通知
const NOTICE: &str = "server";
/// 期限的上限，與暫時轉送相同
const MAX_MINUTES: u16 = super::super::web_agents::FORWARD_MAX_MINUTES;
/// 一台的紀錄最多幾筆
const MAX_SHARES: usize = 30;
/// 等連的那台開好 port：可能要先啟動容器。短於呼叫的上限 ([`Call::limit`])
const WAIT_LISTEN: Duration = Duration::from_secs(45);
const LISTEN_POLL: Duration = Duration::from_millis(100);
/// port 被占用時往後找幾個
const NEXT_PORTS: u16 = 50;
const NODE: &str = "/usr/local/bin/node";
const LISTEN: &str = include_str!("listen.js");
/// 像不像瀏覽器的控制 port (DevTools)：分享出去，對方就能操作那個瀏覽器
const PROBE: &str = "const h=require('http'),g=a=>new Promise(r=>{const q=h.get({host:a,port:Number(process.argv[1]),path:'/json/version',timeout:1500},s=>{let b='';\
s.on('data',d=>{b+=d;if(b.length>65536)q.destroy()});s.on('close',()=>r(b.includes('webSocketDebuggerUrl')))});\
q.on('timeout',()=>q.destroy());q.on('error',()=>r(false))});\
Promise.all(['127.0.0.1','::1'].map(g)).then(a=>{process.stdout.write(a.some(Boolean)?'browser':'ok');process.exit(0)})";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    port: u16,
    to: String,
    #[serde(default)]
    minutes: Option<u16>,
}

/// 送到另一台的內容。期限為剩下的時間：兩台的時鐘可能不同
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Offer {
    id: String,
    to: String,
    env: String,
    port: u16,
    for_ms: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct End {
    id: String,
}

fn id_ok(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn dest(id: &str) -> Option<Dest> {
    u128::from_str_radix(id, 16)
        .ok()
        .filter(|_| id_ok(id))
        .map(Dest::Server)
}

/// `host` 可以連哪個 Environment 分享的 server (`uran host share-server <host> --env <env>`)
fn may_connect(cfg: &Config, host: &str, env: &str) -> bool {
    cfg.hosts.get(host).is_some_and(|h| h.servers.iter().any(|e| e == env))
}

/// 這個分享現在還允許嗎。連著兩邊的那台依設定判斷，被連的一台相信它：它本來就能操作這裡全部的 Agent
fn allowed(cfg: &Config, s: &Share) -> bool {
    let host = |p: &str| {
        p.strip_prefix("host:")
            .filter(|n| cfg.hosts.contains_key(*n))
            .map(str::to_string)
    };
    let key = |p: &str| p.starts_with("key:") && cfg.host_access.enabled;
    let env = |e: &str| crate::agents::environment(&cfg.environments, e).is_some();
    match (s.source.as_str(), s.target.as_str()) {
        ("", "") => false,
        ("", t) => env(&s.from_env) && (key(t) || host(t).is_some_and(|h| may_connect(cfg, &h, &s.from_env))),
        (f, "") => {
            let at_home = cfg.agents.get(&s.to_agent).is_some_and(|a| a.environment == s.to_env);
            at_home && (key(f) || host(f).is_some_and(|h| related(cfg, &h, &s.from_agent, &s.to_agent)))
        }
        (f, t) => match (host(f), host(t)) {
            (Some(f), Some(t)) => f != t && may_connect(cfg, &t, &far_name(&f, &s.from_env)),
            _ => false,
        },
    }
}

/// 加入的主機要分享給這台的 `to`：兩個 Agent 之間已經允許指揮，任一個方向都可以
fn related(cfg: &Config, host: &str, from: &str, to: &str) -> bool {
    let directs = cfg
        .hosts
        .get(host)
        .is_some_and(|h| h.directs.iter().any(|a| a == COORDINATE_ALL || a == to));
    let coordinates = cfg
        .agents
        .get(to)
        .is_some_and(|a| a.coordinates_on() && a.coordinates.iter().any(|c| c == from));
    directs || coordinates
}

fn live(cfg: &Config, s: &Share) -> bool {
    s.expires_ms > time::now_ms() && allowed(cfg, s)
}

fn room(store: &Store) -> Result<()> {
    if store.shares()?.len() >= MAX_SHARES {
        return Err(Error::new(format!("at most {MAX_SHARES} shared servers at a time")));
    }
    Ok(())
}

// ---------------------------------------------------------------- 分享的一方

/// 呼叫的 Agent 與它的容器
pub(in crate::commands) struct From<'a> {
    pub agent: &'a str,
    pub environment: &'a str,
}

fn answer(s: &Share) -> Value {
    json!({"to": s.to_agent, "address": format!("127.0.0.1:{}", s.local.unwrap_or(s.port)), "expires_at": time::rfc3339(s.expires_ms)})
}

pub(in crate::commands) fn share(
    store: &Store,
    home: &Home,
    cfg: &Config,
    from: &From,
    exec: &daemon::ContainerExec,
    args: Value,
) -> Result<Value> {
    let a: Args = serde_json::from_value(args).map_err(|e| Error::new(format!("arguments: {e}")))?;
    let (agent, env) = (from.agent, from.environment);
    if a.port < MIN_FORWARD_PORT {
        return Err(Error::new("only ports 1024..=65535 can be shared"));
    }
    let minutes = a.minutes.unwrap_or(MAX_MINUTES);
    if !(1..=MAX_MINUTES).contains(&minutes) {
        return Err(Error::new(format!("minutes must be 1 to {MAX_MINUTES}")));
    }
    let (host, to) = host_agent(&a.to).ok_or_else(|| {
        Error::new(
            "to must be <host>:<agent>; agents on this computer use the port through the same container or not at all",
        )
    })?;
    let at = hosts::route(cfg, host).ok_or_else(|| Error::new(format!("no host {host}")))?;
    if at.peer.starts_with("host:") && !may_connect(cfg, host, env) {
        return Err(Error::new(format!(
            "{host} may not connect to servers here; the user can allow it: uran host share-server {host} --env {env}"
        )));
    }
    let mine = store.shares()?;
    let now = time::now_ms();
    if let Some(s) = mine.iter().find(|s| {
        (s.source.as_str(), s.port, s.local.is_some()) == ("", a.port, true)
            && (s.from_env.as_str(), s.from_agent.as_str(), s.to_agent.as_str()) == (env, agent, a.to.as_str())
            && live(cfg, s)
    }) {
        return Ok(answer(s));
    }
    // 別台分享來的不能再分享出去：會繞過那一台的允許
    if mine
        .iter()
        .any(|s| s.target.is_empty() && s.to_env == env && s.local == Some(a.port))
    {
        return Err(Error::new(format!(
            "port {} is a server another host shared with this environment; it cannot be shared again",
            a.port
        )));
    }
    super::reachable(home, cfg, host)?;
    room(store)?;
    let probe = [NODE.into(), "-e".into(), PROBE.into(), a.port.to_string()];
    match exec(&crate::agents::container(env), &probe).as_deref() {
        Some(b"ok") => {}
        Some(b"browser") => {
            return Err(Error::new(format!(
                "port {} controls a browser; whoever reaches it can drive the browser, so it cannot be shared",
                a.port
            )));
        }
        _ => return Err(Error::new("cannot check that port in your container; try again")),
    }
    let s = Share {
        id: chat::new_uuid()?.replace('-', ""),
        source: String::new(),
        target: at.peer.clone(),
        from_agent: agent.into(),
        to_agent: a.to.clone(),
        from_env: env.into(),
        to_env: String::new(),
        port: a.port,
        local: None,
        created_ms: now,
        expires_ms: now + i64::from(minutes) * 60_000,
    };
    threads::audit_first(home, agent, audit("server_share", &s))?;
    let offer = Offer {
        id: s.id.clone(),
        to: to.into(),
        env: env.into(),
        port: a.port,
        for_ms: s.expires_ms - now,
    };
    let call = Call {
        n: chat::new_uuid()?,
        tool: TOOL.into(),
        args: json!(offer),
        chat: String::new(),
        title: String::new(),
        agent: agent.into(),
        model: String::new(),
        directs: Directs::default(),
        to: some(&at.via),
        from: None,
        thread: None,
    };
    offered(store, home, &at.peer, host, s, call)
}

/// 記下來再問對方，對方開好 port 才算數；沒有成功的不留
fn offered(store: &Store, home: &Home, peer: &str, host: &str, mut s: Share, call: Call) -> Result<Value> {
    store.share_add(&s)?;
    let limit = call.limit()
        - if s.source.is_empty() {
            Duration::ZERO
        } else {
            super::RELAY_EARLIER
        };
    let opened = super::ask(store, home, peer, host, call, limit)
        .map_err(|f| f.why)
        .and_then(|v| {
            let port = v["port"].as_u64().and_then(|p| u16::try_from(p).ok());
            port.filter(|p| *p >= MIN_FORWARD_PORT)
                .ok_or_else(|| Error::new(format!("{host} sent an unusable answer")))
        })
        .and_then(|p| store.share_local(&s.id, p).map(|()| p));
    match opened {
        Ok(p) => {
            s.local = Some(p);
            if peer.starts_with("host:") {
                notify(store, &s);
            }
            Ok(answer(&s))
        }
        Err(e) => {
            end(store, &s, &s.source)?;
            Err(e)
        }
    }
}

fn audit(action: &str, s: &Share) -> Value {
    json!({"action": action, "share": s.id, "from": s.from_agent, "environment": s.from_env, "port": s.port, "to": s.to_agent,
           "loosening": action == "server_share"})
}

/// 只在連著兩邊的那台通知一次
fn notify(store: &Store, s: &Share) {
    let agent = match (s.source.is_empty(), s.target.is_empty()) {
        (true, _) => &s.from_agent,
        (_, true) => &s.to_agent,
        _ => "uran",
    };
    let text = format!("{} shares port {} with {}", s.from_agent, s.port, s.to_agent);
    if let Err(e) = store.notice_add(agent, NOTICE, &text, None) {
        dlog!("servers: {}", sanitize::terminal_safe(&e.0));
    }
}

// ---------------------------------------------------------------- 收到的一方

fn read(call: &Call, name: &str) -> Result<(Offer, Share)> {
    let bad = || Error::new("malformed call");
    let o: Offer = serde_json::from_value(call.args.clone()).map_err(|_| bad())?;
    let ok = id_ok(&o.id)
        && o.port >= MIN_FORWARD_PORT
        && (1..=i64::from(MAX_MINUTES) * 60_000).contains(&o.for_ms)
        && [&o.to, &o.env, &call.agent]
            .iter()
            .all(|n| uran_web_proto::admin::agent_name_ok(n));
    if !ok {
        return Err(bad());
    }
    let now = time::now_ms();
    let s = Share {
        id: o.id.clone(),
        source: String::new(),
        target: String::new(),
        from_agent: far_name(name, &call.agent),
        to_agent: o.to.clone(),
        from_env: o.env.clone(),
        to_env: String::new(),
        port: o.port,
        local: None,
        created_ms: now,
        expires_ms: now + o.for_ms,
    };
    Ok((o, s))
}

/// 分享給這台的 Agent：等 daemon 在它的容器內開好 port ([`serve`])
pub(super) fn accept(store: &Store, home: &Home, cfg: &Config, peer: &str, call: Call) -> Result<Value> {
    let name = call
        .from
        .as_deref()
        .or_else(|| hosts::name_of(cfg, peer))
        .unwrap_or(super::UNNAMED);
    let (o, mut s) = read(&call, name)?;
    s.source = peer.into();
    s.to_env = cfg
        .agents
        .get(&o.to)
        .map(|a| a.environment.clone())
        .ok_or_else(|| Error::new(format!("no agent {}", o.to)))?;
    if !allowed(cfg, &s) {
        return Err(Error::new(format!(
            "{} may not share servers with {}; the user can allow it there: uran host direct {name} --agent {}",
            s.from_agent, s.to_agent, s.to_agent
        )));
    }
    room(store)?;
    threads::audit_first(home, &s.from_agent, audit("server_share", &s))?;
    store.share_add(&s)?;
    let until = Instant::now() + WAIT_LISTEN;
    let why = loop {
        match store.share(&s.id)? {
            Some(Share { local: Some(p), .. }) => {
                if peer.starts_with("host:") {
                    s.local = Some(p);
                    notify(store, &s);
                }
                return Ok(json!({"port": p}));
            }
            Some(_) if Instant::now() < until => std::thread::sleep(LISTEN_POLL),
            Some(_) => break "the port could not be opened in time".to_string(),
            None => break failed(&s.id),
        }
    };
    store.share_remove(&s.id)?;
    Err(Error::new(format!("{}'s container: {why}", s.to_agent)))
}

/// 加入的主機 `source` 分享給加入的另一台 `target`
pub(super) fn relay(
    store: &Store,
    home: &Home,
    cfg: &Config,
    source: &str,
    target: &str,
    mut call: Call,
) -> Result<Value> {
    let (o, mut s) = read(&call, source)?;
    s.source = format!("host:{source}");
    s.target = format!("host:{target}");
    if !allowed(cfg, &s) {
        let known = crate::ssh::valid_name(target);
        let target = if known { target } else { "<host>" };
        return Err(Error::new(format!(
            "{target} may not connect to servers on {source}; the user can allow it on the computer that joined both: uran host share-server {target} --env {source}:{}",
            o.env
        )));
    }
    s.to_agent = far_name(target, &o.to);
    room(store)?;
    threads::audit_first(home, &s.from_agent, audit("server_share", &s))?;
    call.n = chat::new_uuid()?;
    call.from = Some(source.into());
    let peer = s.target.clone();
    offered(store, home, &peer, target, s, call).map(|v| {
        let port = v["address"]
            .as_str()
            .and_then(|a| a.rsplit(':').next()?.parse::<u16>().ok());
        json!({"port": port})
    })
}

/// 另一台的分享結束了
pub(super) fn ended(store: &Store, peer: &str, m: &Mail) -> Result<()> {
    let e: End = serde_json::from_str(&m.body).map_err(|e| Error::new(e.to_string()))?;
    match store.share(&e.id)? {
        Some(s) if s.source == peer || s.target == peer => end(store, &s, peer),
        _ => Ok(()),
    }
}

/// 結束一個分享：切斷連線，告訴其他有紀錄的主機 (`told` 已經知道)
fn end(store: &Store, s: &Share, told: &str) -> Result<()> {
    if !store.share_remove(&s.id)? {
        return Ok(());
    }
    if let Some(d) = dest(&s.id) {
        host_forward::cut(d);
    }
    let body = super::json(&End { id: s.id.clone() })?;
    for p in [&s.source, &s.target] {
        if !p.is_empty() && p != told {
            // 主機已移除、信箱滿了：那一台的到期就結束，連線也已經不接
            if let Err(e) = super::post(store, p, END, &body) {
                dlog!("servers: {}", sanitize::terminal_safe(&e.0));
            }
        }
    }
    Ok(())
}

/// 使用者關閉
pub(in crate::commands) fn stop(home: &Home, id: &str) -> Result<bool> {
    let store = Store::open(home)?;
    let Some(s) = store.share(id)? else { return Ok(false) };
    end(&store, &s, "")?;
    Ok(true)
}

/// 目前的分享，給 WebUI
pub(in crate::commands) fn list(home: &Home) -> Result<Vec<ServerView>> {
    let now = time::now_ms();
    let all = Store::open(home)?.shares()?;
    Ok(all
        .into_iter()
        .filter(|s| s.expires_ms > now)
        .filter_map(|s| {
            Some(ServerView {
                local: s.local?,
                id: s.id,
                from: s.from_agent,
                to: s.to_agent,
                environment: s.from_env,
                port: s.port,
                expires_ms: s.expires_ms,
            })
        })
        .collect())
}

/// `env` 的容器有沒有用在分享：不因閒置停止
pub(in crate::commands) fn uses(home: &Home, env: &str) -> bool {
    let now = time::now_ms();
    let all = Store::open(home).and_then(|s| s.shares()).unwrap_or_default();
    all.iter().any(|s| {
        let here = (s.source.is_empty() && s.from_env == env) || (s.target.is_empty() && s.to_env == env);
        here && s.expires_ms > now
    })
}

/// 每秒：到期的、不再允許的都結束
pub(super) fn tick(store: &Store, home: &Home, cfg: &Config) -> Result<()> {
    let now = time::now_ms();
    for s in store.shares()? {
        if s.expires_ms <= now {
            // 每一台各自到期
            store.share_remove(&s.id)?;
            if let Some(d) = dest(&s.id) {
                host_forward::cut(d);
            }
        } else if !allowed(cfg, &s) {
            end(store, &s, "")?;
        }
    }
    flush(home, false);
    Ok(())
}

// ---------------------------------------------------------------- 連線

/// 還沒寫進稽核的用量：(資料目錄, 編號) → 內容、連線數、送往 server 與送回的位元組數
type Used = HashMap<(PathBuf, String), (Value, u64, u64, u64)>;

static USED: Mutex<Option<(Instant, Used)>> = Mutex::new(None);

/// 頁面一次開很多連線：每分鐘合併成一筆
fn flush(home: &Home, now: bool) {
    let mut g = USED.lock().unwrap_or_else(|e| e.into_inner());
    let Some((at, _)) = g.as_ref() else { return };
    if !now && at.elapsed() < Duration::from_secs(60) {
        return;
    }
    let (mine, other): (Used, Used) = g
        .take()
        .map(|(_, u)| u.into_iter().partition(|((root, _), _)| *root == home.root))
        .unwrap_or_default();
    if !other.is_empty() {
        *g = Some((Instant::now(), other));
    }
    drop(g);
    let Ok(log) = crate::audit::Audit::open_host(&home.root) else {
        return;
    };
    for (_, (mut v, n, up, down)) in mine {
        (v["connections"], v["bytes_in"], v["bytes_out"]) = (json!(n), json!(up), json!(down));
        log.record("chat", v);
    }
}

fn used(home: &Home, s: &Share, (up, down): (u64, u64)) {
    let mut g = USED.lock().unwrap_or_else(|e| e.into_inner());
    let (_, all) = g.get_or_insert_with(|| (Instant::now(), Used::new()));
    let u = all
        .entry((home.root.clone(), s.id.clone()))
        .or_insert_with(|| (audit("server_used", s), 0, 0, 0));
    (u.1, u.2, u.3) = (u.1 + 1, u.2 + up, u.3 + down);
}

/// `peer` 要連分享 `id`：只有它是連的那一方、而且還允許時才接
pub(in crate::commands) fn reach(ctx: &Context, peer: &str, id: u128) -> Option<Reach> {
    reach_with(&ctx.home, peer, id, |container, port| {
        let mut cmd = ctx.engine().ok()?.cli();
        cmd.args(forward::exec_args_in(container, port));
        Some(cmd)
    })
}

pub(super) fn reach_with(
    home: &Home,
    peer: &str,
    id: u128,
    exec: impl FnOnce(&str, u16) -> Option<Command>,
) -> Option<Reach> {
    let s = Store::open(home).ok()?.share(&format!("{id:032x}")).ok()??;
    let cfg = Config::load_readonly(home).ok()?;
    if s.target != peer || !live(&cfg, &s) {
        return None;
    }
    let home = home.clone();
    if s.source.is_empty() {
        let cmd = exec(&crate::agents::container(&s.from_env), s.port)?;
        return Some(Reach::Run(Box::new(move |sock| {
            if let Ok(n) = forward::relay_stream(sock, cmd, || false) {
                used(&home, &s, n);
            }
        })));
    }
    let on = host_forward::mux(&s.source)?;
    Some(Reach::Run(Box::new(move |sock| {
        let n = on.open(sock, Target::Dest(Dest::Server(id)), None);
        used(&home, &s, n);
    })))
}

/// 在容器內開的 port
struct Listener {
    child: Arc<Mutex<Child>>,
    /// 結束後多久才再試
    ended: Option<Instant>,
}

/// 開不了 port 的原因，給等著的 [`accept`]
static FAILED: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn failed(id: &str) -> String {
    lock(&FAILED).remove(id).unwrap_or_else(|| "the share was ended".into())
}

/// 等著的 [`accept`] 看到紀錄不在了，就用這個原因
fn give_up(store: &Store, s: &Share, why: &str) -> Result<()> {
    if s.local.is_none() {
        let mut f = lock(&FAILED);
        if f.len() > MAX_SHARES {
            f.clear();
        }
        f.insert(s.id.clone(), sanitize::terminal_safe(why));
        drop(f);
        return store.share_remove(&s.id).map(drop);
    }
    end(store, s, "")
}

/// 讀 [`LISTEN`] 的第一行：實際開的 port
fn first_line(r: &mut impl Read) -> Option<u16> {
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    while line.len() < 16 {
        r.read_exact(&mut b).ok()?;
        if b[0] == b'\n' {
            let port = std::str::from_utf8(&line).ok()?.strip_prefix("ok ")?;
            return port.parse().ok().filter(|p| *p >= MIN_FORWARD_PORT);
        }
        line.push(b[0]);
    }
    None
}

/// 容器內的一個 port，直到結束。容器內的程式不可信：連線只會送到這一個分享
fn listen(store: &Store, s: &Share, child: &Mutex<Child>) -> Option<()> {
    let (stdin, mut stdout) = {
        let mut c = lock(child);
        (c.stdin.take()?, c.stdout.take()?)
    };
    let port = first_line(&mut stdout)?;
    store.share_local(&s.id, port).ok()?;
    let to = dest(&s.id)?;
    let peer = s.source.clone();
    let mux = Mux::new(Box::new(stdin), false);
    mux.read(stdout, &|t| {
        let Target::Port(_) = t else { return None };
        let on = host_forward::mux(&peer)?;
        Some(Reach::Run(Box::new(move |sock: Sock| {
            on.open(sock, Target::Dest(to), None);
        })))
    });
    Some(())
}

fn listen_args(container: &str, port: u16, more: u16) -> Vec<String> {
    ["exec", "-i", container, NODE, "-e", LISTEN]
        .map(str::to_string)
        .into_iter()
        .chain([port.to_string(), more.to_string()])
        .collect()
}

/// daemon 的 thread：在 Agent 的容器內開分享來的 port；容器停止時結束分享
pub(in crate::commands) fn serve(ctx: &Context) {
    let mut open: HashMap<String, Listener> = HashMap::new();
    let mut looked = Instant::now();
    std::thread::scope(|scope| {
        loop {
            std::thread::sleep(LISTEN_POLL * 2);
            let Ok(store) = Store::open(&ctx.home) else { continue };
            let shares = store.shares().unwrap_or_default();
            open.retain(|id, l| {
                let keep = shares.iter().any(|s| s.id == *id);
                if !keep {
                    let mut c = lock(&l.child);
                    let _ = c.kill();
                    let _ = c.wait();
                }
                keep
            });
            let look = looked.elapsed() > Duration::from_secs(10);
            if look {
                looked = Instant::now();
            }
            for s in shares {
                // 問不到容器引擎時維持原狀
                let stopped = |env: &str| services::environment_running(ctx, env).is_ok_and(|on| !on);
                if s.source.is_empty() {
                    if look && stopped(&s.from_env) {
                        let _ = end(&store, &s, "");
                    }
                    continue;
                }
                if !s.target.is_empty() {
                    continue;
                }
                if let Some(l) = open.get_mut(&s.id) {
                    if matches!(lock(&l.child).try_wait(), Ok(None)) {
                        continue;
                    }
                    // 開過而中斷的：容器還在就用同一個 port 再開
                    let at = *l.ended.get_or_insert_with(Instant::now);
                    if s.local.is_none() {
                        let _ = give_up(&store, &s, "no free port");
                    } else if at.elapsed() < Duration::from_secs(2) {
                        continue;
                    } else if stopped(&s.to_env) {
                        let _ = end(&store, &s, "");
                    }
                    open.remove(&s.id);
                    continue;
                }
                let started = Config::load_readonly(&ctx.home)
                    .map_err(|e| e.0)
                    .and_then(|cfg| match s.local {
                        None => web_chats::check_agent(ctx, &cfg, &s.to_agent),
                        Some(_) => Ok(()),
                    })
                    .and_then(|()| {
                        let (port, more) = s.local.map_or((s.port, NEXT_PORTS), |p| (p, 0));
                        let mut cmd = ctx.engine().map_err(|e| e.0)?.cli();
                        cmd.args(listen_args(&crate::agents::container(&s.to_env), port, more))
                            .stdin(Stdio::piped())
                            .stdout(Stdio::piped())
                            .stderr(Stdio::null())
                            .spawn()
                            .map_err(|e| e.to_string())
                    });
                let child = match started {
                    Ok(c) => Arc::new(Mutex::new(c)),
                    Err(why) => {
                        let _ = give_up(&store, &s, &why);
                        continue;
                    }
                };
                let l = Listener {
                    child: child.clone(),
                    ended: None,
                };
                open.insert(s.id.clone(), l);
                scope.spawn(move || {
                    if let Ok(store) = Store::open(&ctx.home) {
                        listen(&store, &s, &child);
                    }
                    let mut c = lock(&child);
                    let _ = c.kill();
                    let _ = c.wait();
                });
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::os::unix::net::UnixStream;

    const ID: &str = "0123456789abcdef0123456789abcdef";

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

    fn share_here(peer: &str, port: u16) -> Share {
        Share {
            id: ID.into(),
            source: peer.into(),
            target: String::new(),
            from_agent: "vm:dev".into(),
            to_agent: "main".into(),
            from_env: "default".into(),
            to_env: "default".into(),
            port,
            local: None,
            created_ms: 0,
            expires_ms: i64::MAX,
        }
    }

    fn round(port: u16, data: &[u8]) -> Vec<u8> {
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let mut w = c.try_clone().unwrap();
        std::thread::scope(|s| {
            s.spawn(move || {
                let _ = w.write_all(data);
                let _ = w.shutdown(Shutdown::Write);
            });
            let mut out = Vec::new();
            let _ = c.read_to_end(&mut out);
            out
        })
    }

    /// 容器內的程式：port 被占用時用下一個；內容原樣來回，許多條同時也不混淆；對方不接時關閉；stdin 關閉就結束
    #[test]
    fn a_port_in_the_container_reaches_the_shared_server() {
        let Some(node) = node() else { return };
        let echo = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let server = echo.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in echo.incoming().flatten() {
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut &s, &mut &s);
                    let _ = s.shutdown(Shutdown::Write);
                });
            }
        });
        let peer = "host:listen-test";
        let on = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (a, b) = UnixStream::pair().unwrap();
        let far = Mux::new(Box::new(b.try_clone().unwrap()), false);
        let up = on.clone();
        std::thread::spawn(move || {
            far.read(&b, &|t| {
                let ok = t == Target::Dest(dest(ID).unwrap()) && up.load(std::sync::atomic::Ordering::SeqCst);
                ok.then_some(Reach::Port(server))
            });
        });
        let near = Mux::new(Box::new(a.try_clone().unwrap()), true);
        std::thread::spawn(move || host_forward::during(peer, &near, || near.read(&a, &|_| None)));

        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("h")).unwrap();
        let store = Store::open(&home).unwrap();
        // 這個 port 有人用
        let s = share_here(peer, server);
        store.share_add(&s).unwrap();
        let args = listen_args("c", s.port, NEXT_PORTS);
        assert_eq!(args[..5], ["exec", "-i", "c", NODE, "-e"]);
        let child = Command::new(node)
            .args(&args[4..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let child = Mutex::new(child);
        std::thread::scope(|scope| {
            let done = scope.spawn(|| listen(&Store::open(&home).unwrap(), &s, &child));
            let until = Instant::now() + Duration::from_secs(20);
            let port = loop {
                if let Some(p) = store.share(ID).unwrap().unwrap().local {
                    break p;
                }
                assert!(Instant::now() < until, "not listening");
                std::thread::sleep(Duration::from_millis(20));
            };
            assert!(port > server && port <= server + NEXT_PORTS);
            let big: Vec<u8> = (0..5_000_000u32).map(|i| (i % 251) as u8).collect();
            assert!(round(port, &big) == big);
            std::thread::scope(|s| {
                for i in 0..40u32 {
                    s.spawn(move || {
                        let data = vec![i as u8; 100_000 + i as usize];
                        assert!(round(port, &data) == data, "{i}");
                    });
                }
            });
            on.store(false, std::sync::atomic::Ordering::SeqCst);
            assert!(round(port, b"x").is_empty());
            lock(&child).kill().unwrap();
            done.join().unwrap().unwrap();
        });
        let _ = lock(&child).wait();
        // 指定的 port 不能用時說出來
        let taken = server.to_string();
        let out = Command::new(self::node().unwrap())
            .args(["-e", LISTEN, &taken, "0"])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(
            (out.status.success(), out.stdout.as_slice()),
            (false, b"busy\n".as_slice())
        );
    }

    /// 第一行由容器內的程式寫：不合格的都不收
    #[test]
    fn only_a_usable_port_is_read() {
        for (text, want) in [
            ("ok 3000\n", Some(3000)),
            ("ok 80\n", None),
            ("ok 70000\n", None),
            ("busy\n", None),
            ("ok 3000", None),
            ("ok 3000 5432\n", None),
            ("ok 00000000000000003000\n", None),
        ] {
            assert_eq!(first_line(&mut text.as_bytes()), want, "{text:?}");
        }
    }

    /// 瀏覽器的控制 port 認得出來，一般的 server 與沒有人聽的都放行
    #[test]
    fn a_browser_port_is_recognised() {
        let Some(node) = node() else { return };
        let probe = |body: Option<&'static str>| {
            let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = l.local_addr().unwrap().port();
            match body {
                Some(body) => drop(std::thread::spawn(move || {
                    for mut s in l.incoming().flatten() {
                        let _ = s.read(&mut [0; 1024]);
                        let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                    }
                })),
                None => drop(l),
            }
            let out = Command::new(&node)
                .args(["-e", PROBE, &port.to_string()])
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        assert_eq!(probe(Some(r#"{"webSocketDebuggerUrl":"ws://x"}"#)), "browser");
        assert_eq!(probe(Some("<h1>hi</h1>")), "ok");
        assert_eq!(probe(None), "ok");
    }
}

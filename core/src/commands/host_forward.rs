//! 其他主機的轉送在這台電腦開啟 (`docs/hosts.md`「轉送」)：那一台正在轉送的 port，在這台的 `127.0.0.1` 也開一個。
//!
//! 另開一條 `ssh` (`uran host serve` 的 [`super::hosts::MODE_FORWARD`])，所有連線在裡面分流：一個 frame 是種類、
//! 連線編號、長度與內容。每條連線各自有流量控制 ([`WINDOW`])，一條卡住不影響其他的。
//! 其他的目的地 ([`Dest`]，例如資料庫) 兩邊都可以開：只說要哪一種，接到哪個容器與 port 由被要求的一方決定。
//! 不用 `ssh -L`：那要讓 key 能連那台主機的 port。這裡只接到 uran 正在轉送的 port，由那一台判斷。

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::host_gate::{Gate, Hosts};
use super::sock::Sock;
use crate::config::Config;

/// 每台同時的連線數；超過時排隊。被要求的一方收兩倍：剛關閉的還沒清掉時，新的已經送來
const MAX_STREAMS: usize = 64;
/// 每條連線送出後對方還沒處理的上限 (位元組)
const WINDOW: usize = 1 << 20;
const CHUNK: usize = 16 * 1024;
const HEADER: usize = 9;
/// 排隊、等連線的上限
const OPEN_WAIT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const ACCEPT_POLL: Duration = Duration::from_millis(50);
/// 同一台最多在這台電腦開幾個 port
const MAX_PORTS: usize = 64;
/// port 被占用時往後找幾個
const NEXT_PORTS: u16 = 50;

/// 新的連線：內容是那一台的 port (2 bytes)
const OPEN: u8 = 1;
const DATA: u8 = 2;
/// 這個方向不再送
const FIN: u8 = 3;
/// 結束整條連線
const RESET: u8 = 4;
/// 處理完的位元組數 (4 bytes)：對方可以再送這麼多
const CREDIT: u8 = 5;
/// 沒有資料時也送，另一方才分得出斷線
const PING: u8 = 6;
/// 新的連線：內容是 [`Dest`]
const OPEN_DEST: u8 = 7;
const MAX_DEST: usize = 64;
/// [`Dest::Server`] 的開頭，後面是 32 個十六進位數字
const SERVER: &str = "server:";
/// [`Dest::Guest`] 的開頭，後面是編號
const GUEST: &str = "guest:";

/// 不是轉送的目的地。對方只送種類，不送 port
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dest {
    /// 另一台的 PostgreSQL (`docs/hosts.md`「資料庫」)
    Db,
    /// Agent 分享的一個 server (`share_server`)，以編號指定
    Server(u128),
    /// 對外網路：worker 的 egress 交給 manager 的 ([`super::uplink`])
    Egress,
    /// 上面那條在 manager 接到 `outlet` 容器時，是哪一台的 ([`crate::uplink::HostEgress::slot`])。不經 ssh
    Guest(u8),
}

impl Dest {
    fn encode(self) -> String {
        match self {
            Dest::Db => "db".into(),
            Dest::Server(id) => format!("{SERVER}{id:032x}"),
            Dest::Egress => "egress".into(),
            Dest::Guest(n) => format!("{GUEST}{n}"),
        }
    }

    /// 只收 [`Self::encode`] 寫得出來的
    fn parse(b: &[u8]) -> Option<Self> {
        match b {
            b"db" => return Some(Dest::Db),
            b"egress" => return Some(Dest::Egress),
            _ => {}
        }
        let id = std::str::from_utf8(b).ok()?.strip_prefix(SERVER)?;
        let d = Dest::Server(u128::from_str_radix(id, 16).ok()?);
        (d.encode().as_bytes() == b).then_some(d)
    }

    /// 名額一起算的：分享的 server 不論幾個；對外的連線每台各自一份，一台開滿不影響其他台
    fn kind(self) -> (std::mem::Discriminant<Self>, u8) {
        let guest = match self {
            Dest::Guest(n) => n,
            _ => 0,
        };
        (std::mem::discriminant(&self), guest)
    }

    /// 同時的連線數，和轉送分開算：網頁開很多連線時不影響資料庫
    const fn max(self) -> usize {
        match self {
            // PostgreSQL 預設最多 100 條，另留複製用的
            Dest::Db => 110,
            Dest::Server(_) => MAX_STREAMS,
            // umbriel 的 MAX_UPLINK；所有主機合計另有 MAX_OUTLET
            Dest::Egress | Dest::Guest(_) => 256,
        }
    }
}

/// 對方要的目的地
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Port(u16),
    Dest(Dest),
}

impl Target {
    fn dest(self) -> Option<Dest> {
        match self {
            Target::Port(_) => None,
            Target::Dest(d) => Some(d),
        }
    }
}

/// 答應對方之後怎麼接：這台電腦的 port，或交給 `Run` (在自己的 thread，結束就關掉)
pub enum Reach {
    Port(u16),
    Run(Box<dyn FnOnce(Sock) + Send>),
}

/// 被要求的一方判斷；`None` 為不接
pub type Accept<'a> = &'a dyn Fn(Target) -> Option<Reach>;

#[derive(Default)]
struct Flow {
    /// 還可以送出的位元組數
    credit: usize,
    queue: VecDeque<Vec<u8>>,
    queued: usize,
    /// 送出、收到並交出去的位元組數
    sent: u64,
    got: u64,
    fin: bool,
    dead: bool,
    sock: Option<Sock>,
}

struct Stream {
    dest: Option<Dest>,
    flow: Mutex<Flow>,
    changed: Condvar,
}

impl Stream {
    fn lock(&self) -> MutexGuard<'_, Flow> {
        self.flow.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait<'a>(&self, g: MutexGuard<'a, Flow>) -> MutexGuard<'a, Flow> {
        self.changed.wait(g).unwrap_or_else(|e| e.into_inner())
    }

    fn kill(&self) {
        let mut f = self.lock();
        f.dead = true;
        f.queue.clear();
        if let Some(s) = &f.sock {
            let _ = s.shutdown(Shutdown::Both);
        }
        drop(f);
        self.changed.notify_all();
    }
}

type Out = Box<dyn Write + Send>;

/// 一條 ssh 裡的所有連線。斷線時全部結束；重連後換新的
pub struct Mux {
    out: Mutex<Out>,
    streams: Mutex<HashMap<u32, Arc<Stream>>>,
    /// 有連線結束或整條斷線
    freed: Condvar,
    closed: AtomicBool,
    next: AtomicU32,
}

impl Mux {
    /// `first`：連過去的一方。兩邊都會開連線，編號一邊單數、一邊雙數才不相撞
    pub fn new(out: Out, first: bool) -> Arc<Self> {
        Arc::new(Self {
            out: Mutex::new(out),
            streams: Mutex::new(HashMap::new()),
            freed: Condvar::new(),
            closed: AtomicBool::new(false),
            next: AtomicU32::new(if first { 1 } else { 2 }),
        })
    }

    fn streams(&self) -> MutexGuard<'_, HashMap<u32, Arc<Stream>>> {
        self.streams.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn send(&self, kind: u8, id: u32, body: &[u8]) -> bool {
        let mut f = Vec::with_capacity(HEADER + body.len());
        f.push(kind);
        f.extend(id.to_be_bytes());
        f.extend((body.len() as u32).to_be_bytes());
        f.extend(body);
        let mut o = self.out.lock().unwrap_or_else(|e| e.into_inner());
        o.write_all(&f).and_then(|()| o.flush()).is_ok()
    }

    pub fn ping(&self) -> bool {
        self.send(PING, 0, &[])
    }

    fn remove(&self, id: u32) -> Option<Arc<Stream>> {
        let s = self.streams().remove(&id);
        self.freed.notify_all();
        s
    }

    fn kill(&self, id: u32) {
        if let Some(s) = self.remove(id) {
            s.kill();
        }
    }

    fn reset(&self, id: u32) {
        self.send(RESET, id, &[]);
        self.kill(id);
    }

    /// 登記一條連線；`None` 為名額滿了、編號重複，或已斷線
    fn add(&self, id: u32, dest: Option<Dest>, sock: Option<Sock>, max: usize) -> Option<Arc<Stream>> {
        let mut l = self.streams();
        if count(&l, dest) >= max || l.contains_key(&id) || self.closed.load(Ordering::SeqCst) {
            return None;
        }
        let s = Arc::new(Stream {
            dest,
            flow: Mutex::new(Flow {
                credit: WINDOW,
                sock,
                ..Flow::default()
            }),
            changed: Condvar::new(),
        });
        l.insert(id, s.clone());
        Some(s)
    }

    /// 這台電腦的一條連線，接到那一台的 `to`；名額滿時排隊。連線結束才返回，回傳送出與收到的位元組數。
    /// `hosts`：檢查 HTTP 請求的 Host ([`Gate`])
    pub fn open(&self, sock: impl Into<Sock>, to: Target, hosts: Option<Hosts>) -> (u64, u64) {
        let (sock, dest) = (sock.into(), to.dest());
        let max = max(dest);
        let until = Instant::now() + OPEN_WAIT;
        let mut l = self.streams();
        while count(&l, dest) >= max && !self.closed.load(Ordering::SeqCst) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return (0, 0);
            }
            l = self.freed.wait_timeout(l, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        drop(l);
        let id = self.next.fetch_add(2, Ordering::SeqCst);
        let Ok(copy) = sock.try_clone() else { return (0, 0) };
        // 同時排到的可能多出幾條：對方的上限是兩倍
        let Some(s) = self.add(id, dest, Some(copy), max * 2) else {
            return (0, 0);
        };
        match to {
            Target::Port(p) => self.send(OPEN, id, &p.to_be_bytes()),
            Target::Dest(d) => self.send(OPEN_DEST, id, d.encode().as_bytes()),
        };
        self.pump(id, &s, sock, hosts);
        let f = s.lock();
        (f.sent, f.got)
    }

    /// 兩個方向各自搬到結束。`hosts`：見 [`Mux::open`]
    fn pump(&self, id: u32, s: &Stream, sock: Sock, hosts: Option<Hosts>) {
        sock.send_at_once();
        let gate = hosts.map(Gate::new);
        let gate = gate.as_ref();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let head = match gate {
                    Some(g) => g.admit(&sock).ok().flatten(),
                    None => Some(Vec::new()),
                };
                match head {
                    Some(head) => self.upload(id, s, &mut head.as_slice().chain(&sock)),
                    None => self.reset(id),
                }
            });
            self.download(id, s, &sock, gate);
        });
        self.remove(id);
    }

    fn upload(&self, id: u32, s: &Stream, from: &mut dyn Read) {
        let mut buf = [0u8; CHUNK];
        loop {
            let max = {
                let mut f = s.lock();
                while f.credit == 0 && !f.dead {
                    f = s.wait(f);
                }
                if f.dead {
                    return;
                }
                f.credit.min(CHUNK)
            };
            match from.read(&mut buf[..max]) {
                Ok(0) => {
                    self.send(FIN, id, &[]);
                    return;
                }
                Ok(n) => {
                    let mut f = s.lock();
                    f.credit -= n;
                    f.sent += n as u64;
                    drop(f);
                    if !self.send(DATA, id, &buf[..n]) {
                        return;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return self.reset(id),
            }
        }
    }

    fn download(&self, id: u32, s: &Stream, mut sock: &Sock, gate: Option<&Gate>) {
        loop {
            let chunk = {
                let mut f = s.lock();
                loop {
                    if f.dead {
                        return;
                    }
                    if let Some(b) = f.queue.pop_front() {
                        f.queued -= b.len();
                        break Some(b);
                    }
                    if f.fin {
                        break None;
                    }
                    f = s.wait(f);
                }
            };
            let Some(chunk) = chunk else {
                let _ = sock.shutdown(Shutdown::Write);
                return;
            };
            if gate.is_some_and(|g| !g.may_answer()) || sock.write_all(&chunk).is_err() {
                return self.reset(id);
            }
            s.lock().got += chunk.len() as u64;
            self.send(CREDIT, id, &(chunk.len() as u32).to_be_bytes());
        }
    }

    /// 讀到斷線或不合格的 frame 為止；`open` 決定對方要開的連線
    pub fn read(self: &Arc<Self>, mut from: impl Read, open: Accept) {
        while self.frame(&mut from, open).is_some() {}
        self.closed.store(true, Ordering::SeqCst);
        let all: Vec<_> = self.streams().drain().map(|(_, s)| s).collect();
        for s in all {
            s.kill();
        }
        self.freed.notify_all();
    }

    fn frame(self: &Arc<Self>, from: &mut impl Read, open: Accept) -> Option<()> {
        let mut h = [0u8; HEADER];
        from.read_exact(&mut h).ok()?;
        let id = u32::from_be_bytes(h[1..5].try_into().ok()?);
        let len = u32::from_be_bytes(h[5..9].try_into().ok()?) as usize;
        if len > CHUNK {
            return None;
        }
        let mut body = vec![0; len];
        from.read_exact(&mut body).ok()?;
        match h[0] {
            PING => return (len == 0).then_some(()),
            OPEN => {
                let port = u16::from_be_bytes(body.try_into().ok()?);
                return self.accept(id, Target::Port(port), open);
            }
            // 不認得的種類 (較新的版本)：只拒絕這一條
            OPEN_DEST if len <= MAX_DEST => {
                let Some(d) = Dest::parse(&body) else {
                    self.send(RESET, id, &[]);
                    return Some(());
                };
                return self.accept(id, Target::Dest(d), open);
            }
            _ => {}
        }
        // 已經結束的連線：還在路上的丟掉
        let Some(s) = self.streams().get(&id).cloned() else {
            return matches!(h[0], DATA | FIN | RESET | CREDIT).then_some(());
        };
        let mut f = s.lock();
        match h[0] {
            // 沒有額度還送、FIN 之後還送：不是 uran
            DATA if f.fin || f.queued + len > WINDOW => return None,
            DATA => {
                f.queued += len;
                f.queue.push_back(body);
            }
            FIN => f.fin = true,
            CREDIT => {
                let n = u32::from_be_bytes(body.try_into().ok()?) as usize;
                f.credit = f.credit.checked_add(n).filter(|c| *c <= WINDOW)?;
            }
            RESET => {
                drop(f);
                self.kill(id);
                return Some(());
            }
            _ => return None,
        }
        drop(f);
        s.changed.notify_all();
        Some(())
    }

    /// 被要求的一方：接到哪裡由 `open` 決定。在另一個 thread 接，不擋住其他連線
    fn accept(self: &Arc<Self>, id: u32, to: Target, open: Accept) -> Option<()> {
        // 單雙數與這一方相同的編號，對方不會用
        if id % 2 == self.next.load(Ordering::SeqCst) % 2 || self.streams().contains_key(&id) {
            return None;
        }
        let dest = to.dest();
        // 名額在前：滿了時不必準備怎麼接
        let stream = self
            .add(id, dest, None, max(dest) * 2)
            .and_then(|s| open(to).map(|r| (s, r)));
        let Some((s, reach)) = stream else {
            self.reset(id);
            return Some(());
        };
        let mux = self.clone();
        std::thread::spawn(move || {
            let sock = match reach {
                Reach::Port(p) => {
                    let to = std::net::SocketAddr::from(([127, 0, 0, 1], p));
                    TcpStream::connect_timeout(&to, CONNECT_TIMEOUT).map(Sock::from)
                }
                Reach::Run(f) => UnixStream::pair().map(|(ours, theirs)| {
                    std::thread::spawn(move || f(theirs.into()));
                    ours.into()
                }),
            };
            let Some((sock, copy)) = sock.ok().and_then(|x| x.try_clone().ok().map(|y| (x, y))) else {
                return mux.reset(id);
            };
            let mut f = s.lock();
            if f.dead {
                return;
            }
            f.sock = Some(copy);
            drop(f);
            mux.pump(id, &s, sock, None);
        });
        Some(())
    }

    /// 切斷某一種的全部連線 (例如資料庫換了主庫)
    pub fn cut(&self, dest: Dest) {
        let ids: Vec<u32> = self
            .streams()
            .iter()
            .filter(|(_, s)| s.dest == Some(dest))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.reset(id);
        }
    }
}

fn max(dest: Option<Dest>) -> usize {
    dest.map_or(MAX_STREAMS, Dest::max)
}

fn count(l: &HashMap<u32, Arc<Stream>>, dest: Option<Dest>) -> usize {
    let kind = |d: Option<Dest>| d.map(Dest::kind);
    l.values().filter(|s| kind(s.dest) == kind(dest)).count()
}

// ---------------------------------------------------------------- 連著的主機

/// 兩邊都登記：代號 ([`crate::hosts::peer_of`]) → 目前的連線
static LINKED: Mutex<BTreeMap<String, Arc<Mux>>> = Mutex::new(BTreeMap::new());

fn linked() -> MutexGuard<'static, BTreeMap<String, Arc<Mux>>> {
    LINKED.lock().unwrap_or_else(|e| e.into_inner())
}

/// 登記到 `mux` 結束；同一台重連時，舊的結束不會移除新的
pub fn during<T>(peer: &str, mux: &Arc<Mux>, f: impl FnOnce() -> T) -> T {
    linked().insert(peer.into(), mux.clone());
    let out = f();
    let mut l = linked();
    if l.get(peer).is_some_and(|m| Arc::ptr_eq(m, mux)) {
        l.remove(peer);
    }
    out
}

/// 那一台目前的連線；沒有連上為 `None`
pub fn mux(peer: &str) -> Option<Arc<Mux>> {
    linked().get(peer).cloned()
}

/// 切斷每一台到這個目的地的連線
pub fn cut(dest: Dest) {
    let all: Vec<_> = linked().values().cloned().collect();
    for m in all {
        m.cut(dest);
    }
}

/// 答應對方開的連線。資料庫：這台是主庫，而且對方是設定的備庫；分享的 server 見 [`super::host_agents::servers`]
pub fn accept_dest(ctx: &super::Context, peer: &str, d: Dest) -> Option<Reach> {
    match d {
        Dest::Server(id) => super::host_agents::servers::reach(ctx, peer, id),
        Dest::Egress => super::uplink::reach(ctx, peer),
        // 只由這台自己開
        Dest::Guest(_) => None,
        Dest::Db => {
            if !crate::db_pair::serves(&ctx.home, peer) {
                return None;
            }
            let mut cmd = ctx.compose_all().ok()?;
            cmd.args(super::forward::db_peer_args());
            Some(Reach::Run(Box::new(move |sock| {
                let _ = super::forward::relay_stream(sock, cmd, || false);
            })))
        }
    }
}

// ---------------------------------------------------------------- 在這台電腦開的 port

/// 那一台的一個轉送在這台電腦的 port
struct Local {
    port: std::result::Result<u16, String>,
    /// 使用者指定的 port (設定改了就重開)
    asked: Option<u16>,
    stop: Arc<AtomicBool>,
}

impl Drop for Local {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// 一台主機的轉送：連上時跟著那一台，斷線時全部停止
#[derive(Default)]
pub struct Ports {
    /// 那一台的 port → 這台電腦的
    open: Mutex<BTreeMap<u16, Local>>,
    /// 停止過的 (斷線、期限到)：再開時用同一個 port，網址不變
    last: Mutex<HashMap<u16, u16>>,
    mux: Mutex<Option<Arc<Mux>>>,
    ready: Condvar,
}

impl Ports {
    fn open(&self) -> MutexGuard<'_, BTreeMap<u16, Local>> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn is_empty(&self) -> bool {
        self.open().is_empty()
    }

    /// 換上新的連線；`None` 為斷線
    pub fn attach(&self, mux: Option<Arc<Mux>>) {
        *self.mux.lock().unwrap_or_else(|e| e.into_inner()) = mux;
        self.ready.notify_all();
    }

    fn mux(&self) -> Option<Arc<Mux>> {
        let g = self.mux.lock().unwrap_or_else(|e| e.into_inner());
        self.ready
            .wait_timeout_while(g, OPEN_WAIT, |m| m.is_none())
            .unwrap_or_else(|e| e.into_inner())
            .0
            .clone()
    }

    /// 那一台的 port 在這台電腦的 port，或開不了的原因；還沒開時為 `None`
    pub fn local(&self, port: u16) -> Option<std::result::Result<u16, String>> {
        self.open().get(&port).map(|l| l.port.clone())
    }

    /// 全部停止
    pub fn close(&self) {
        self.open().clear();
    }

    /// 對齊那一台正在轉送的 `want`。`asked`：使用者指定的；`reserved`：這台電腦的 uran 自己要用的；`hosts`：這台電腦收哪些 Host
    pub fn sync(self: &Arc<Self>, want: &[u16], asked: &BTreeMap<u16, u16>, reserved: &[u16], hosts: Hosts) {
        let mut open = self.open();
        // 開不了的 (被占用) 每次重試
        open.retain(|p, l| want.contains(p) && l.asked == asked.get(p).copied() && l.port.is_ok());
        for port in want.iter().take(MAX_PORTS) {
            if open.contains_key(port) {
                continue;
            }
            let choice = asked.get(port).copied();
            let last = self.last.lock().unwrap_or_else(|e| e.into_inner()).get(port).copied();
            let stop = Arc::new(AtomicBool::new(false));
            let local = bind(*port, choice, last, reserved).map(|(listener, local)| {
                self.last.lock().unwrap_or_else(|e| e.into_inner()).insert(*port, local);
                let (ports, port, stop) = (self.clone(), *port, stop.clone());
                std::thread::spawn(move || ports.listen(&listener, port, &stop, hosts));
                local
            });
            open.insert(
                *port,
                Local {
                    port: local,
                    asked: choice,
                    stop,
                },
            );
        }
    }

    fn listen(self: &Arc<Self>, listener: &TcpListener, port: u16, stop: &AtomicBool, hosts: Hosts) {
        while !stop.load(Ordering::SeqCst) {
            let Ok((sock, _)) = listener.accept() else {
                std::thread::sleep(ACCEPT_POLL);
                continue;
            };
            let _ = sock.set_nonblocking(false);
            let ports = self.clone();
            std::thread::spawn(move || {
                if let Some(m) = ports.mux() {
                    m.open(sock, Target::Port(port), Some(hosts));
                }
            });
        }
    }
}

/// 使用者指定時只用那一個；否則先用上次的、與那一台相同的，被占用時用下一個空的
fn bind(
    port: u16,
    asked: Option<u16>,
    last: Option<u16>,
    reserved: &[u16],
) -> std::result::Result<(TcpListener, u16), String> {
    let next = (port..=port.saturating_add(NEXT_PORTS)).filter(|p| asked.is_none() && !reserved.contains(p));
    let mut why = format!("port {port} and the next {NEXT_PORTS} are in use on this computer");
    for p in asked
        .into_iter()
        .chain(last.filter(|p| asked.is_none() && !reserved.contains(p)))
        .chain(next)
    {
        match listen_on(p, reserved) {
            Ok(l) => return Ok((l, p)),
            Err(e) if asked.is_some() => why = e,
            Err(_) => {}
        }
    }
    Err(why)
}

fn listen_on(port: u16, reserved: &[u16]) -> std::result::Result<TcpListener, String> {
    if port < crate::agents::MIN_FORWARD_PORT {
        return Err(format!("port {port} is below {}", crate::agents::MIN_FORWARD_PORT));
    }
    if reserved.contains(&port) {
        return Err(format!("port {port} is used by the uran on this computer"));
    }
    let l = TcpListener::bind(("127.0.0.1", port)).map_err(|_| format!("port {port} is in use on this computer"))?;
    l.set_nonblocking(true).map_err(|e| e.to_string())?;
    Ok(l)
}

/// 這台電腦的 uran 自己的 port：WebUI (還沒啟動時也不能占用) 與設定的永久轉送
pub fn reserved(cfg: &Config) -> Vec<u16> {
    let envs = || cfg.environments.values();
    let https = envs().any(|e| e.https_forwards().next().is_some());
    envs()
        .flat_map(|e| e.plain_forwards())
        .chain(cfg.db.forward)
        .chain(https.then_some(cfg.web.dev_port))
        .chain([cfg.web.port])
        .collect()
}

/// 指定的 port 現在能不能用 (正在用它的就是這個轉送時也可以)
pub fn check(port: u16, reserved: &[u16]) -> std::result::Result<(), String> {
    listen_on(port, reserved).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn here() -> Hosts {
        Hosts::of(&Config::default())
    }

    /// 服務：收完一段就照樣送回，直到對方關閉
    fn echo() -> u16 {
        echo_on(TcpListener::bind(("127.0.0.1", 0)).unwrap())
    }

    fn echo_on(l: TcpListener) -> u16 {
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut s.try_clone().unwrap(), &mut &s);
                });
            }
        });
        port
    }

    /// 只有這些 port 可以連
    fn only(ports: &[u16]) -> impl Fn(Target) -> Option<Reach> + '_ {
        |t| match t {
            Target::Port(p) if ports.contains(&p) => Some(Reach::Port(p)),
            _ => None,
        }
    }

    struct Pair {
        ports: Arc<Ports>,
        link: UnixStream,
    }

    /// 兩端以 socket 相接 (實際為 ssh)；`allowed`：那一台正在轉送的
    fn pair(allowed: Vec<u16>) -> Pair {
        let (a, b) = UnixStream::pair().unwrap();
        let remote = Mux::new(Box::new(b.try_clone().unwrap()), false);
        std::thread::spawn(move || {
            remote.read(&b, &only(&allowed));
            let _ = b.shutdown(Shutdown::Both);
        });
        let local = Mux::new(Box::new(a.try_clone().unwrap()), true);
        let ports = Arc::new(Ports::default());
        ports.attach(Some(local.clone()));
        let from = a.try_clone().unwrap();
        std::thread::spawn(move || {
            local.read(&from, &|_| None);
            let _ = from.shutdown(Shutdown::Both);
        });
        Pair { ports, link: a }
    }

    impl Pair {
        fn open(&self, port: u16) -> u16 {
            // 服務在同一台：同號的 port 一定被占用，會用下一個
            self.ports.sync(&[port], &BTreeMap::new(), &[], here());
            self.ports.local(port).unwrap().unwrap()
        }
    }

    fn connect(port: u16) -> TcpStream {
        let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        s
    }

    fn round(port: u16, data: &[u8]) -> Vec<u8> {
        let mut c = connect(port);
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

    /// 有 HTTPS 轉送時才留著它的 port：沒有時讓其他主機的用
    #[test]
    fn the_https_port_is_reserved_only_when_used() {
        let mut cfg = Config::default();
        assert_eq!(reserved(&cfg), [cfg.web.port]);
        cfg.environments.entry("default".into()).or_default().forwards =
            vec![3000.into(), crate::agents::PermanentForward::new(5173, Some("app"))];
        assert_eq!(reserved(&cfg), [3000, cfg.web.dev_port, cfg.web.port]);
    }

    /// 內容原樣來回 (比流量控制的上限大)，許多條同時也不混淆；超過名額的排隊，不拒絕
    #[test]
    fn many_connections_share_one_link() {
        let port = echo();
        let p = pair(vec![port]);
        let local = p.open(port);
        assert_ne!(local, port);
        let big: Vec<u8> = (0..5_000_000u32).map(|i| (i % 251) as u8).collect();
        assert!(round(local, &big) == big);
        std::thread::scope(|s| {
            for i in 0..150u32 {
                s.spawn(move || {
                    let data = vec![(i % 256) as u8; 1000 + i as usize];
                    assert!(round(local, &data) == data, "{i}");
                });
            }
        });
    }

    /// 不讀的連線 (塞滿流量控制) 不影響其他的
    #[test]
    fn a_stuck_connection_does_not_block_others() {
        let port = echo();
        let p = pair(vec![port]);
        let local = p.open(port);
        let mut stuck = connect(local);
        stuck.set_nonblocking(true).unwrap();
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            if stuck.write(&[0u8; 65536]).is_err() {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        let started = Instant::now();
        assert_eq!(round(local, b"hello"), b"hello");
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    /// 沒有在轉送的 port 連不到，即使那裡有服務
    #[test]
    fn only_forwarded_ports_are_reached() {
        let (a, b) = (echo(), echo());
        let p = pair(vec![a]);
        let local = p.open(b);
        assert!(round(local, b"x").is_empty());
        let local = p.open(a);
        assert_eq!(round(local, b"x"), b"x");
    }

    /// 外部網域與 WebUI 的名稱不送到那一台；本機的名稱照常
    #[test]
    fn requests_for_other_hosts_are_refused() {
        let port = echo();
        let p = pair(vec![port]);
        let local = p.open(port);
        let get = |host: &str| format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n").into_bytes();
        for bad in ["evil.example", "uran.localhost"] {
            let out = String::from_utf8(round(local, &get(bad))).unwrap();
            assert!(out.starts_with("HTTP/1.1 403 "), "{bad}: {out}");
        }
        let ok = get(&format!("127.0.0.1:{local}"));
        assert_eq!(round(local, &ok), ok);
        assert_eq!(round(local, &get("localhost")), get("localhost"));
        // 這台的 WebUI 用 `localhost`：遠端的頁面不能收到它的 cookie
        let mut cfg = Config::default();
        cfg.web.hostname = "localhost".into();
        p.ports.close();
        p.ports.sync(&[port], &BTreeMap::new(), &[], Hosts::of(&cfg));
        let local = p.ports.local(port).unwrap().unwrap();
        assert!(round(local, &get("localhost")).starts_with(b"HTTP/1.1 403 "));
        assert_eq!(round(local, &ok), ok);
    }

    #[test]
    fn a_lost_link_ends_every_connection() {
        let port = echo();
        let p = pair(vec![port]);
        let mut c = connect(p.open(port));
        c.write_all(b"a").unwrap();
        let mut one = [0];
        c.read_exact(&mut one).unwrap();
        p.link.shutdown(Shutdown::Both).unwrap();
        let mut rest = Vec::new();
        let _ = c.read_to_end(&mut rest);
        assert!(rest.is_empty());
    }

    /// 停止轉送：不再接受連線，port 還回去
    #[test]
    fn stopping_closes_the_port() {
        // 不用系統配發的 port：放開後可能馬上配給同時執行的其他測試
        let mut free = (21000..31000).filter_map(|p| TcpListener::bind(("127.0.0.1", p)).ok());
        let port = echo_on(free.next().unwrap());
        let p = pair(vec![port]);
        let local = p.open(port);
        p.ports.close();
        assert!(p.ports.local(port).is_none());
        let until = Instant::now() + Duration::from_secs(5);
        while TcpListener::bind(("127.0.0.1", local)).is_err() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(20));
        }
        // 再開時是同一個
        assert_eq!(p.open(port), local);
    }

    fn frame(kind: u8, id: u32, len: u32, body: &[u8]) -> Vec<u8> {
        [&[kind][..], &id.to_be_bytes(), &len.to_be_bytes(), body].concat()
    }

    /// 亂送的資料：整條結束，不會 panic、也不會無限占用記憶體
    #[test]
    fn a_misbehaving_peer_is_cut_off() {
        let port = echo();
        let open = frame(OPEN, 1, 2, &port.to_be_bytes());
        let over: Vec<u8> = std::iter::repeat_n(frame(DATA, 1, CHUNK as u32, &[0; CHUNK]), WINDOW / CHUNK * 40)
            .flatten()
            .collect();
        for (what, bytes) in [
            ("unknown kind", frame(9, 0, 0, &[])),
            ("huge frame", frame(DATA, 1, u32::MAX, &[])),
            ("bad open", frame(OPEN, 1, 3, &[0, 0, 0])),
            ("same id twice", [open.clone(), open.clone()].concat()),
            (
                "credit overflow",
                [open.clone(), frame(CREDIT, 1, 4, &[0xff; 4])].concat(),
            ),
            ("short credit", [open.clone(), frame(CREDIT, 1, 1, &[1])].concat()),
            (
                "data after fin",
                [open.clone(), frame(FIN, 1, 0, &[]), frame(DATA, 1, 1, b"x")].concat(),
            ),
            ("more than the window", [open.clone(), over].concat()),
            ("ping with a body", frame(PING, 0, 1, &[1])),
        ] {
            let (a, b) = UnixStream::pair().unwrap();
            // 對方不讀：回送的額度也卡住
            let m = Mux::new(Box::new(std::io::sink()), false);
            let done = std::thread::spawn(move || {
                m.read(&b, &only(&[port]));
                assert!(m.streams().is_empty());
            });
            let mut w = a.try_clone().unwrap();
            w.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
            let _ = w.write_all(&bytes);
            if what == "more than the window" {
                // 額度由服務消化多少決定；對方關閉時也要結束
                let _ = a.shutdown(Shutdown::Both);
            }
            let until = Instant::now() + Duration::from_secs(10);
            while !done.is_finished() {
                assert!(Instant::now() < until, "{what}: still running");
                std::thread::sleep(Duration::from_millis(10));
            }
            done.join().unwrap();
        }
    }

    /// 兩端互相開資料庫的連線；回傳 (連過去的一方, 被連的一方)
    fn both(accept: fn(Target) -> Option<Reach>) -> (Arc<Mux>, Arc<Mux>) {
        let (a, b) = UnixStream::pair().unwrap();
        let side = |s: UnixStream, first| {
            let m = Mux::new(Box::new(s.try_clone().unwrap()), first);
            let r = m.clone();
            std::thread::spawn(move || r.read(&s, &accept));
            m
        };
        (side(a, true), side(b, false))
    }

    /// 經 `m` 開一條到 `to` 的連線，送出 `data` 後收完
    fn through(m: &Arc<Mux>, to: Target, data: &[u8]) -> Vec<u8> {
        let (mut ours, theirs) = UnixStream::pair().unwrap();
        let m = m.clone();
        std::thread::spawn(move || m.open(theirs, to, None));
        let mut w = ours.try_clone().unwrap();
        std::thread::scope(|s| {
            s.spawn(move || {
                let _ = w.write_all(data);
                let _ = w.shutdown(Shutdown::Write);
            });
            let mut out = Vec::new();
            let _ = ours.read_to_end(&mut out);
            out
        })
    }

    fn echo_db(t: Target) -> Option<Reach> {
        (t == Target::Dest(Dest::Db)).then(|| {
            Reach::Run(Box::new(|s| {
                let _ = std::io::copy(&mut &s, &mut &s);
                let _ = s.shutdown(Shutdown::Write);
            }))
        })
    }

    /// 資料庫的連線兩個方向都能開，同時進行也不混淆；要別的 port 仍然不行
    #[test]
    fn both_sides_reach_the_database() {
        let (a, b) = both(echo_db);
        let port = echo();
        std::thread::scope(|s| {
            for i in 0..60u8 {
                for m in [&a, &b] {
                    s.spawn(move || {
                        let data = vec![i; 200_000];
                        assert!(through(m, Target::Dest(Dest::Db), &data) == data, "{i}");
                    });
                }
            }
        });
        for m in [&a, &b] {
            assert!(through(m, Target::Port(port), b"x").is_empty());
        }
    }

    /// 網頁的連線用完名額時，資料庫照常；切斷資料庫的不影響網頁的
    #[test]
    fn the_database_has_its_own_limit() {
        fn hold(_: Target) -> Option<Reach> {
            Some(Reach::Run(Box::new(|s| {
                let _ = std::io::copy(&mut &s, &mut &s);
            })))
        }
        let (a, _b) = both(hold);
        let mut open = Vec::new();
        for t in std::iter::repeat_n(Target::Port(1), MAX_STREAMS).chain([Target::Dest(Dest::Db)]) {
            let (mut ours, theirs) = UnixStream::pair().unwrap();
            let m = a.clone();
            std::thread::spawn(move || m.open(theirs, t, None));
            ours.write_all(b"x").unwrap();
            ours.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            ours.read_exact(&mut [0]).unwrap();
            open.push(ours);
        }
        a.cut(Dest::Db);
        let mut db = open.pop().unwrap();
        assert_eq!(db.read(&mut [0]).unwrap(), 0, "cut");
        open[0].write_all(b"y").unwrap();
        open[0].read_exact(&mut [0]).unwrap();
    }

    /// 分享的 server 共用一份名額，和資料庫分開；編號原樣送到，切斷一個不影響其他的
    #[test]
    fn shared_servers_share_one_limit() {
        for id in [0, 1, 0xab, u128::MAX] {
            assert_eq!(
                Dest::parse(Dest::Server(id).encode().as_bytes()),
                Some(Dest::Server(id))
            );
        }
        let ids: Vec<Option<Dest>> = (0..3).map(|i| Some(Dest::Server(i))).collect();
        let m = Mux::new(Box::new(std::io::sink()), true);
        for (i, d) in ids.iter().chain([&Some(Dest::Db)]).enumerate() {
            m.add(i as u32 * 2 + 1, *d, None, 9).unwrap();
        }
        assert_eq!(count(&m.streams(), Some(Dest::Server(9))), 3);
        assert!(m.add(9, Some(Dest::Server(9)), None, 3).is_none());
        m.cut(Dest::Server(1));
        assert_eq!(count(&m.streams(), Some(Dest::Server(1))), 2);
        assert_eq!(count(&m.streams(), Some(Dest::Db)), 1);
    }

    /// 只有自己開得了 `guest:`：對方要求時一律不接，也讀不出來
    #[test]
    fn no_peer_speaks_for_a_guest() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let ctx = crate::commands::Context::with(home, Config::default());
        assert_eq!(Dest::parse(Dest::Egress.encode().as_bytes()), Some(Dest::Egress));
        for n in [0, 9, 199] {
            assert_eq!(Dest::parse(Dest::Guest(n).encode().as_bytes()), None);
            assert!(accept_dest(&ctx, "host:vm", Dest::Guest(n)).is_none());
        }
    }

    /// 一台開滿對外的連線時，其他台照常；切斷一台也不影響其他台
    #[test]
    fn each_guest_has_its_own_limit() {
        let m = Mux::new(Box::new(std::io::sink()), true);
        let max = Dest::Guest(0).max();
        for i in 0..max as u32 {
            m.add(i * 2 + 1, Some(Dest::Guest(0)), None, max).unwrap();
        }
        assert!(m.add(9001, Some(Dest::Guest(0)), None, max).is_none());
        assert!(m.add(9003, Some(Dest::Guest(1)), None, max).is_some());
        m.cut(Dest::Guest(0));
        assert_eq!(count(&m.streams(), Some(Dest::Guest(1))), 1);
    }

    /// 不答應的一方：連不到，也不會中斷其他連線；不認得的種類、與自己相同單雙數的編號
    #[test]
    fn a_refused_destination_reaches_nothing() {
        let (a, b) = both(|_| None);
        for m in [&a, &b] {
            assert!(through(m, Target::Dest(Dest::Db), b"x").is_empty());
            assert!(!m.closed.load(Ordering::SeqCst));
        }
        for (what, bytes, ends) in [
            ("unknown", frame(OPEN_DEST, 1, 5, b"other"), false),
            ("a port in disguise", frame(OPEN_DEST, 1, 7, b"db:5432"), false),
            ("other case", frame(OPEN_DEST, 1, 2, b"DB"), false),
            ("a server without a number", frame(OPEN_DEST, 1, 7, b"server:"), false),
            ("a short number", frame(OPEN_DEST, 1, 8, b"server:1"), false),
            (
                "a signed number",
                frame(OPEN_DEST, 1, 39, format!("server:+{:031x}", 1).as_bytes()),
                false,
            ),
            (
                "an upper case number",
                frame(OPEN_DEST, 1, 39, format!("server:{:032X}", 0xab).as_bytes()),
                false,
            ),
            (
                "a number and a port",
                frame(OPEN_DEST, 1, 44, format!("server:{:032x}:5432", 1).as_bytes()),
                false,
            ),
            ("an egress for someone", frame(OPEN_DEST, 1, 8, b"egress:1"), false),
            ("speaking for another host", frame(OPEN_DEST, 1, 7, b"guest:0"), false),
            ("our own number", frame(OPEN_DEST, 2, 2, b"db"), true),
            ("too long", frame(OPEN_DEST, 1, 65, &[b'd'; 65]), true),
        ] {
            let (x, y) = UnixStream::pair().unwrap();
            let m = Mux::new(Box::new(y.try_clone().unwrap()), false);
            let done = std::thread::spawn(move || {
                m.read(&y, &|_| panic!("asked"));
                let _ = y.shutdown(Shutdown::Both);
            });
            (&x).write_all(&bytes).unwrap();
            x.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut head = [0u8; HEADER];
            let answered = (&x).read_exact(&mut head).is_ok();
            assert_eq!(answered, !ends, "{what}");
            assert!(ends || head[0] == RESET, "{what}");
            drop(x);
            done.join().unwrap();
        }
    }

    #[test]
    fn a_reconnected_host_keeps_its_new_link() {
        let new = || Mux::new(Box::new(std::io::sink()), true);
        let (old, now) = (new(), new());
        during("host:t1", &old, || {
            during("host:t1", &now, || {
                assert!(Arc::ptr_eq(&mux("host:t1").unwrap(), &now));
            });
            assert!(mux("host:t1").is_none());
        });
    }

    #[test]
    fn ports_uran_needs_are_not_taken() {
        let taken = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let p = taken.local_addr().unwrap().port();
        // 保留的 (WebUI 還沒啟動，port 是空的) 也跳過
        let (l, got) = bind(p, None, None, &[p + 1]).unwrap();
        assert!(got > p + 1);
        drop(l);
        // 使用者指定的：只用那一個，不能用時說明原因
        assert!(bind(3000, Some(p), None, &[]).unwrap_err().contains("in use"));
        assert!(
            bind(3000, Some(p + 1), None, &[p + 1])
                .unwrap_err()
                .contains("used by the uran")
        );
        assert!(bind(3000, Some(80), None, &[]).unwrap_err().contains("below"));
        assert!(bind(80, None, None, &[]).is_err(), "no fallback into privileged ports");
        assert!(bind(u16::MAX, None, None, &[]).is_ok_and(|(_, p)| p == u16::MAX));
        let cfg = Config::default();
        assert!(reserved(&cfg).contains(&cfg.web.port));
    }
}

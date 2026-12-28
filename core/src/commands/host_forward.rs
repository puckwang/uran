//! 其他主機的轉送在這台電腦開啟 (`docs/hosts.md`「轉送」)：那一台正在轉送的 port，在這台的 `127.0.0.1` 也開一個。
//!
//! 另開一條 `ssh` (`uran host serve` 的 [`super::hosts::MODE_FORWARD`])，所有連線在裡面分流：一個 frame 是種類、
//! 連線編號、長度與內容。每條連線各自有流量控制 ([`WINDOW`])，一條卡住不影響其他的。
//! 不用 `ssh -L`：那要讓 key 能連那台主機的 port。這裡只接到 uran 正在轉送的 port，由那一台判斷。

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::config::Config;

/// 每台同時的連線數；超過時排隊
const MAX_STREAMS: usize = 64;
/// 被連的一方多留一些：剛關閉的還沒清掉時，新的已經送來
const MAX_ACCEPTED: usize = MAX_STREAMS * 2;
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

#[derive(Default)]
struct Flow {
    /// 還可以送出的位元組數
    credit: usize,
    queue: VecDeque<Vec<u8>>,
    queued: usize,
    fin: bool,
    dead: bool,
    sock: Option<TcpStream>,
}

struct Stream {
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
    pub fn new(out: Out) -> Arc<Self> {
        Arc::new(Self {
            out: Mutex::new(out),
            streams: Mutex::new(HashMap::new()),
            freed: Condvar::new(),
            closed: AtomicBool::new(false),
            next: AtomicU32::new(1),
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
    fn add(&self, id: u32, sock: Option<TcpStream>, max: usize) -> Option<Arc<Stream>> {
        let mut l = self.streams();
        if l.len() >= max || l.contains_key(&id) || self.closed.load(Ordering::SeqCst) {
            return None;
        }
        let s = Arc::new(Stream {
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

    /// 這台電腦收到的一條連線，接到那一台的 `port`；名額滿時排隊。連線結束才返回
    fn open(self: &Arc<Self>, sock: TcpStream, port: u16) {
        let until = Instant::now() + OPEN_WAIT;
        let mut l = self.streams();
        while l.len() >= MAX_STREAMS && !self.closed.load(Ordering::SeqCst) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            l = self.freed.wait_timeout(l, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        drop(l);
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let Ok(copy) = sock.try_clone() else { return };
        // 同時排到的可能多出幾條：對方的上限是兩倍
        let Some(s) = self.add(id, Some(copy), MAX_ACCEPTED) else {
            return;
        };
        self.send(OPEN, id, &port.to_be_bytes());
        self.pump(id, &s, sock);
    }

    /// 兩個方向各自搬到結束
    fn pump(&self, id: u32, s: &Stream, sock: TcpStream) {
        let _ = sock.set_nodelay(true);
        std::thread::scope(|scope| {
            scope.spawn(|| self.upload(id, s, &sock));
            self.download(id, s, &sock);
        });
        self.remove(id);
    }

    fn upload(&self, id: u32, s: &Stream, mut sock: &TcpStream) {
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
            match sock.read(&mut buf[..max]) {
                Ok(0) => {
                    self.send(FIN, id, &[]);
                    return;
                }
                Ok(n) => {
                    s.lock().credit -= n;
                    if !self.send(DATA, id, &buf[..n]) {
                        return;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return self.reset(id),
            }
        }
    }

    fn download(&self, id: u32, s: &Stream, mut sock: &TcpStream) {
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
            if sock.write_all(&chunk).is_err() {
                return self.reset(id);
            }
            self.send(CREDIT, id, &(chunk.len() as u32).to_be_bytes());
        }
    }

    /// 讀到斷線或不合格的 frame 為止；`open` 處理對方要開的連線 (`None`：對方不能開)
    pub fn read(self: &Arc<Self>, mut from: impl Read, open: Option<&dyn Fn(u16) -> bool>) {
        while self.frame(&mut from, open).is_some() {}
        self.closed.store(true, Ordering::SeqCst);
        let all: Vec<_> = self.streams().drain().map(|(_, s)| s).collect();
        for s in all {
            s.kill();
        }
        self.freed.notify_all();
    }

    fn frame(self: &Arc<Self>, from: &mut impl Read, open: Option<&dyn Fn(u16) -> bool>) -> Option<()> {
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
                return self.accept(id, port, open?);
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

    /// 被連的一方：只接到 uran 正在轉送的 port。在另一個 thread 連，不擋住其他連線
    fn accept(self: &Arc<Self>, id: u32, port: u16, allowed: &dyn Fn(u16) -> bool) -> Option<()> {
        if self.streams().contains_key(&id) {
            return None;
        }
        let stream = if allowed(port) {
            self.add(id, None, MAX_ACCEPTED)
        } else {
            None
        };
        let Some(s) = stream else {
            self.send(RESET, id, &[]);
            return Some(());
        };
        let mux = self.clone();
        std::thread::spawn(move || {
            let to = std::net::SocketAddr::from(([127, 0, 0, 1], port));
            let sock = TcpStream::connect_timeout(&to, CONNECT_TIMEOUT);
            let Some((sock, copy)) = sock.ok().and_then(|x| x.try_clone().ok().map(|y| (x, y))) else {
                return mux.reset(id);
            };
            let mut f = s.lock();
            if f.dead {
                return;
            }
            f.sock = Some(copy);
            drop(f);
            mux.pump(id, &s, sock);
        });
        Some(())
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

    /// 對齊那一台正在轉送的 `want`。`asked`：使用者指定的；`reserved`：這台電腦的 uran 自己要用的
    pub fn sync(self: &Arc<Self>, want: &[u16], asked: &BTreeMap<u16, u16>, reserved: &[u16]) {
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
                std::thread::spawn(move || ports.listen(&listener, port, &stop));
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

    fn listen(self: &Arc<Self>, listener: &TcpListener, port: u16, stop: &AtomicBool) {
        while !stop.load(Ordering::SeqCst) {
            let Ok((sock, _)) = listener.accept() else {
                std::thread::sleep(ACCEPT_POLL);
                continue;
            };
            let _ = sock.set_nonblocking(false);
            let ports = self.clone();
            std::thread::spawn(move || {
                if let Some(m) = ports.mux() {
                    m.open(sock, port);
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
    use std::os::unix::net::UnixStream;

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

    struct Pair {
        ports: Arc<Ports>,
        link: UnixStream,
    }

    /// 兩端以 socket 相接 (實際為 ssh)；`allowed`：那一台正在轉送的
    fn pair(allowed: Vec<u16>) -> Pair {
        let (a, b) = UnixStream::pair().unwrap();
        let remote = Mux::new(Box::new(b.try_clone().unwrap()));
        std::thread::spawn(move || {
            remote.read(&b, Some(&|p| allowed.contains(&p)));
            let _ = b.shutdown(Shutdown::Both);
        });
        let local = Mux::new(Box::new(a.try_clone().unwrap()));
        let ports = Arc::new(Ports::default());
        ports.attach(Some(local.clone()));
        let from = a.try_clone().unwrap();
        std::thread::spawn(move || {
            local.read(&from, None);
            let _ = from.shutdown(Shutdown::Both);
        });
        Pair { ports, link: a }
    }

    impl Pair {
        fn open(&self, port: u16) -> u16 {
            // 服務在同一台：同號的 port 一定被占用，會用下一個
            self.ports.sync(&[port], &BTreeMap::new(), &[]);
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
        p.ports.sync(&[], &BTreeMap::new(), &[]);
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
            let m = Mux::new(Box::new(std::io::sink()));
            let done = std::thread::spawn(move || {
                m.read(&b, Some(&|p| p == port));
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

    /// 連到的一方不能反過來要這台電腦開連線
    #[test]
    fn the_remote_cannot_open_connections_here() {
        let port = echo();
        let (a, b) = UnixStream::pair().unwrap();
        let m = Mux::new(Box::new(std::io::sink()));
        let done = std::thread::spawn(move || m.read(&b, None));
        (&a).write_all(&frame(OPEN, 1, 2, &port.to_be_bytes())).unwrap();
        done.join().unwrap();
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

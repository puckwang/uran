//! `umbriel relay`：備庫那台的資料庫轉接 (docs/protocol.md「資料庫的轉接」)。
//!
//! 與 `db` 容器同一個 network namespace，所以 agent 照舊連 `db:5432`。只搬位元組，不解析 PostgreSQL 的協定：
//!
//! | 監聽 | 接到 |
//! |---|---|
//! | 容器在內部網路的位址:5432 (agent) | 依 core 指定的 [`Mode`]：主庫，或這台的備庫 |
//! | 127.0.0.1:5434 (這台的 PostgreSQL，複製用) | 一律是主庫 |
//!
//! 到主庫的連線由 core 以 `umbriel attach <id>` 接進來。沒有 core 時不接 agent 的連線。

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream, UnixStream};
use tokio::sync::{Semaphore, mpsc, oneshot, watch};

use crate::control::{ATTACH_TIMEOUT, read_line};
use crate::server::{accept, socket_dir};
use crate::{CONTROL_SOCKET, UPSTREAM_SOCKET};

/// PostgreSQL 的預設上限是 100 條
pub const MAX_CONNECTIONS: usize = 100;
const FIRST_LINE: Duration = Duration::from_secs(10);
const DIAL_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// 不接 agent 的連線 (這台的 PostgreSQL 可能還佔著 port)
    Off,
    /// 主庫
    Upstream,
    /// 這台的備庫
    Local,
}

/// core → umbriel。第一行必須是 `mode`
#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum FromCore {
    Mode(Mode),
    /// 這條連線接不上
    Failed(u64),
}

/// umbriel → core：要一條到主庫的連線
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum ToCore {
    Open { id: u64 },
}

pub struct Ports {
    /// agent 連的位址；`None` 為容器在內部網路的位址
    pub agents: Option<SocketAddr>,
    pub replica: SocketAddr,
    /// 這台的 PostgreSQL
    pub local: SocketAddr,
}

impl Default for Ports {
    fn default() -> Self {
        let here = |p| SocketAddr::from((Ipv4Addr::LOCALHOST, p));
        Self {
            agents: None,
            replica: here(5434),
            local: here(5432),
        }
    }
}

/// 這個 network namespace 的 IPv4 位址 (不含 loopback)：`/proc/net/fib_trie` 裡的 `/32 host LOCAL`
fn own_addresses(trie: &str) -> Vec<Ipv4Addr> {
    let mut out: Vec<Ipv4Addr> = Vec::new();
    let mut last = None;
    for l in trie.lines() {
        if let Some(ip) = l.trim().strip_prefix("|-- ") {
            last = ip.parse().ok();
        } else if l.trim() == "/32 host LOCAL"
            && let Some(ip) = last.filter(|ip: &Ipv4Addr| !ip.is_loopback() && !out.contains(ip))
        {
            out.push(ip);
        }
    }
    out
}

struct Relay {
    mode: watch::Sender<Mode>,
    inner: Mutex<Inner>,
    next: AtomicU64,
    local: SocketAddr,
}

#[derive(Default)]
struct Inner {
    /// 控制通道的寫入端 (連線編號, …)
    core: Option<(u64, mpsc::Sender<String>)>,
    waiting: HashMap<u64, oneshot::Sender<UnixStream>>,
}

impl Relay {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 請 core 接一條到主庫的連線
    async fn upstream(&self) -> Option<UnixStream> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        let core = {
            let mut g = self.lock();
            let core = g.core.as_ref()?.1.clone();
            g.waiting.insert(id, tx);
            core
        };
        let got = async {
            let line = serde_json::to_string(&ToCore::Open { id }).ok()?;
            core.send(line).await.ok()?;
            tokio::time::timeout(ATTACH_TIMEOUT, rx).await.ok()?.ok()
        }
        .await;
        self.lock().waiting.remove(&id);
        got
    }

    /// `umbriel attach <id>`：不是在等的編號就關閉
    async fn attached(&self, mut stream: UnixStream) {
        let mut id = [0u8; 8];
        if !matches!(
            tokio::time::timeout(FIRST_LINE, stream.read_exact(&mut id)).await,
            Ok(Ok(_))
        ) {
            return;
        }
        let waiting = self.lock().waiting.remove(&u64::from_be_bytes(id));
        if let Some(tx) = waiting {
            let _ = tx.send(stream);
        }
    }

    /// agent 的一條連線。改接另一台時中斷：留著會繼續寫到、讀到舊的那台
    async fn agent(&self, mut client: TcpStream) {
        let mut mode = self.mode.subscribe();
        let at = *mode.borrow_and_update();
        let work = async {
            match at {
                Mode::Off => {}
                Mode::Upstream => {
                    if let Some(mut up) = self.upstream().await {
                        let _ = tokio::io::copy_bidirectional(&mut client, &mut up).await;
                    }
                }
                Mode::Local => {
                    if let Ok(Ok(mut db)) = tokio::time::timeout(DIAL_TIMEOUT, TcpStream::connect(self.local)).await {
                        let _ = tokio::io::copy_bidirectional(&mut client, &mut db).await;
                    }
                }
            }
        };
        tokio::select! {
            () = work => {}
            _ = mode.wait_for(|m| *m != at) => {}
        }
    }

    /// 這台的 PostgreSQL 向主庫要資料
    async fn replica(&self, mut client: TcpStream) {
        if let Some(mut up) = self.upstream().await {
            let _ = tokio::io::copy_bidirectional(&mut client, &mut up).await;
        }
    }

    /// 一條控制連線。第一行之前不佔用通道 (healthcheck 只連線、不送)；格式錯誤一律中斷
    async fn control(&self, stream: UnixStream) {
        let (r, mut w) = stream.into_split();
        let mut reader = BufReader::new(r);
        let Ok(Ok(Some(line))) = tokio::time::timeout(FIRST_LINE, read_line(&mut reader)).await else {
            return;
        };
        let Ok(FromCore::Mode(first)) = serde_json::from_str(&line) else {
            return eprintln!("umbriel: control: the first line must be mode");
        };
        let conn = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = mpsc::channel::<String>(64);
        {
            let mut g = self.lock();
            if g.core.is_some() {
                return eprintln!("umbriel: control: already connected");
            }
            g.core = Some((conn, tx));
        }
        self.mode.send_replace(first);
        let send = async {
            while let Some(line) = rx.recv().await {
                if w.write_all(format!("{line}\n").as_bytes()).await.is_err() {
                    break;
                }
            }
        };
        let receive = async {
            while let Ok(Some(line)) = read_line(&mut reader).await {
                match serde_json::from_str(&line) {
                    Ok(FromCore::Mode(m)) => {
                        self.mode.send_if_modified(|now| std::mem::replace(now, m) != m);
                    }
                    Ok(FromCore::Failed(id)) => drop(self.lock().waiting.remove(&id)),
                    Err(_) => return eprintln!("umbriel: control: unexpected line"),
                }
            }
        };
        tokio::select! {
            () = send => {}
            () = receive => {}
        }
        {
            let mut g = self.lock();
            if g.core.as_ref().is_some_and(|c| c.0 == conn) {
                g.core = None;
                // core 停了：不知道這台的內容是不是即將換掉的，不接。在鎖內改，才不會蓋掉下一條連線指定的
                self.mode.send_replace(Mode::Off);
            }
            // 沒有人會接進來了
            g.waiting.clear();
        }
    }
}

async fn tcp(listener: TcpListener, mut each: impl FnMut(TcpStream)) {
    loop {
        match listener.accept().await {
            Ok((s, _)) => {
                let _ = s.set_nodelay(true);
                each(s);
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
}

pub async fn run(dir: &Path, ports: Ports, shutdown: impl Future<Output = ()>) -> Result<(), String> {
    let bind = socket_dir(dir)?;
    let agents = match ports.agents {
        Some(a) => vec![a],
        None => {
            let trie = std::fs::read_to_string("/proc/net/fib_trie").map_err(|e| format!("/proc/net/fib_trie: {e}"))?;
            own_addresses(&trie)
                .into_iter()
                .map(|ip| SocketAddr::from((IpAddr::V4(ip), 5432)))
                .collect()
        }
    };
    if agents.is_empty() {
        return Err("no address on the internal network".into());
    }
    let (upstream, control) = (bind(UPSTREAM_SOCKET)?, bind(CONTROL_SOCKET)?);
    let replica = TcpListener::bind(ports.replica)
        .await
        .map_err(|e| format!("{}: {e}", ports.replica))?;
    let relay = Arc::new(Relay {
        mode: watch::Sender::new(Mode::Off),
        inner: Mutex::default(),
        next: AtomicU64::new(0),
        local: ports.local,
    });
    // 分開算：agent 的連線再多，複製也不會停
    let (slots, own) = (Arc::new(Semaphore::new(MAX_CONNECTIONS)), Arc::new(Semaphore::new(8)));
    let serve_agents = async {
        // 這台的 PostgreSQL 改聽 loopback 之後，core 才會指定 mode
        let _ = relay.mode.subscribe().wait_for(|m| *m != Mode::Off).await;
        let mut all = tokio::task::JoinSet::new();
        for at in agents {
            let listener = loop {
                match TcpListener::bind(at).await {
                    Ok(l) => break l,
                    Err(e) => {
                        eprintln!("umbriel: {at}: {e}");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            };
            let (relay, slots) = (relay.clone(), slots.clone());
            all.spawn(tcp(listener, move |s| {
                let Ok(permit) = slots.clone().try_acquire_owned() else {
                    return;
                };
                let relay = relay.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    relay.agent(s).await;
                });
            }));
        }
        all.join_all().await;
    };
    tokio::select! {
        () = accept(upstream, |s| {
            let relay = relay.clone();
            tokio::spawn(async move { relay.attached(s).await });
        }) => {}
        () = accept(control, |s| {
            let relay = relay.clone();
            tokio::spawn(async move { relay.control(s).await });
        }) => {}
        () = tcp(replica, |s| {
            let Ok(permit) = own.clone().try_acquire_owned() else { return };
            let relay = relay.clone();
            tokio::spawn(async move {
                let _permit = permit;
                relay.replica(s).await;
            });
        }) => {}
        () = serve_agents => {}
        () = shutdown => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listens_only_on_the_internal_address() {
        let trie = "Main:\n  +-- 0.0.0.0/0 3 0 5\n     |-- 0.0.0.0\n        /0 universe UNICAST\n     +-- 127.0.0.0/8 2 0 2\n        |-- 127.0.0.1\n           /32 host LOCAL\n        |-- 127.255.255.255\n           /32 link BROADCAST\n     |-- 172.20.0.5\n        /32 host LOCAL\n     |-- 172.20.255.255\n        /32 link BROADCAST\nLocal:\n     |-- 172.20.0.5\n        /32 host LOCAL\n";
        assert_eq!(own_addresses(trie), [Ipv4Addr::new(172, 20, 0, 5)]);
        assert!(own_addresses("").is_empty());
    }
}

//! 連線的上限與逾時：每個來源 IP 與全部的連線數，以及送出請求、閒置與寫出停滯的期限。
//!
//! `axum::serve` 沒有設定計時器，hyper 的 header 逾時不生效；這裡在 TCP 連線這一層自己計時，逾時時讀寫回錯誤，
//! 由 hyper 關閉連線並釋放資源。上限遠大於正常使用 (多個 Agent 同時安裝套件，每個數十條連線)，只擋住刻意耗盡資源的。
//! moons/miranda 的 `conn.rs` 與這份相同 (image 各自建置，沒有共用的 crate)：修改時兩份一起改。

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Instant, Sleep};

/// 連線數上限與各期限
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub total: usize,
    /// 每個來源 IP (一個 Environment 一個 IP)
    pub per_ip: usize,
    /// 由請求的第一個 byte 到收完 (`Peer::begin` 為止)
    pub request: Duration,
    /// 沒有處理中的請求，也沒有任何讀寫
    pub idle: Duration,
    /// 對方不讀回應，寫出沒有進展
    pub stall: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            total: 8192,
            per_ip: 2048,
            request: Duration::from_secs(60),
            idle: Duration::from_secs(300),
            stall: Duration::from_secs(120),
        }
    }
}

type Counts = Arc<Mutex<HashMap<IpAddr, usize>>>;

/// 佔用的連線名額，連線結束時歸還
#[derive(Debug)]
struct Permit {
    counts: Counts,
    ip: IpAddr,
}

impl Permit {
    fn acquire(counts: &Counts, ip: IpAddr, limits: &Limits) -> Option<Self> {
        let mut map = counts.lock().unwrap_or_else(PoisonError::into_inner);
        let mine = map.get(&ip).copied().unwrap_or(0);
        if mine >= limits.per_ip || map.values().sum::<usize>() >= limits.total {
            return None;
        }
        map.insert(ip, mine + 1);
        Some(Self {
            counts: counts.clone(),
            ip,
        })
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut map = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = map.get_mut(&self.ip) {
            *n -= 1;
            if *n == 0 {
                map.remove(&self.ip);
            }
        }
    }
}

/// 處理中的請求數與開始過的請求數：handler 處理期間不算閒置
#[derive(Debug, Default)]
struct Activity {
    busy: AtomicUsize,
    started: AtomicU64,
}

/// 連線的來源位址與狀態：`ConnectInfo<Peer>`
#[derive(Clone, Debug)]
pub struct Peer {
    pub addr: SocketAddr,
    activity: Arc<Activity>,
}

impl Peer {
    /// 請求已收完、開始處理；回傳值 drop 時結束
    pub fn begin(&self) -> Busy {
        self.activity.started.fetch_add(1, Ordering::SeqCst);
        self.activity.busy.fetch_add(1, Ordering::SeqCst);
        Busy(self.activity.clone())
    }
}

/// 處理中的請求
#[derive(Debug)]
pub struct Busy(Arc<Activity>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.busy.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 有上限的 listener：超過時直接關閉新的連線 (客戶端會重試)
pub struct Listener {
    tcp: TcpListener,
    limits: Limits,
    counts: Counts,
}

impl Listener {
    pub fn new(tcp: TcpListener, limits: Limits) -> Self {
        Self {
            tcp,
            limits,
            counts: Counts::default(),
        }
    }

    /// 另一個 port，與這個 listener 共用連線數的上限
    pub fn also(&self, tcp: TcpListener) -> Self {
        Self {
            tcp,
            limits: self.limits,
            counts: self.counts.clone(),
        }
    }

    pub async fn accept_conn(&self) -> (Conn, Peer) {
        loop {
            let (tcp, addr) = match self.tcp.accept().await {
                Ok(x) => x,
                Err(_) => {
                    // 例如 fd 用完：稍等再試
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            };
            let Some(permit) = Permit::acquire(&self.counts, addr.ip().to_canonical(), &self.limits) else {
                continue;
            };
            let peer = Peer {
                addr,
                activity: Arc::default(),
            };
            let now = Instant::now();
            let conn = Conn {
                tcp,
                peer: peer.clone(),
                limits: self.limits,
                last: now,
                request: None,
                stalled: None,
                timer: Box::pin(tokio::time::sleep_until(now + self.limits.idle)),
                _permit: permit,
            };
            return (conn, peer);
        }
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.tcp.local_addr()
    }
}

impl axum::serve::Listener for Listener {
    type Io = Conn;
    type Addr = Peer;

    async fn accept(&mut self) -> (Conn, Peer) {
        self.accept_conn().await
    }

    fn local_addr(&self) -> io::Result<Peer> {
        Ok(Peer {
            addr: self.tcp.local_addr()?,
            activity: Arc::default(),
        })
    }
}

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, Listener>> for Peer {
    fn connect_info(stream: axum::serve::IncomingStream<'_, Listener>) -> Self {
        stream.remote_addr().clone()
    }
}

/// 一條 TCP 連線：讀寫都沒有進展時檢查期限
#[derive(Debug)]
pub struct Conn {
    tcp: TcpStream,
    peer: Peer,
    limits: Limits,
    /// 最後一次讀到或寫出資料
    last: Instant,
    /// 正在收的請求：(第一個 byte 的時間, 當時開始過的請求數)
    request: Option<(Instant, u64)>,
    /// 寫出停滯的開始
    stalled: Option<Instant>,
    timer: Pin<Box<Sleep>>,
    _permit: Permit,
}

impl Conn {
    fn busy(&self) -> bool {
        self.peer.activity.busy.load(Ordering::SeqCst) > 0
    }

    fn deadline(&self) -> Option<Instant> {
        let stall = self.stalled.map(|t| t + self.limits.stall);
        if self.busy() {
            return stall;
        }
        let started = self.peer.activity.started.load(Ordering::SeqCst);
        let request = self
            .request
            .filter(|(_, n)| *n == started)
            .map(|(t, _)| t + self.limits.request);
        [stall, request, Some(self.last + self.limits.idle)]
            .into_iter()
            .flatten()
            .min()
    }

    /// 等待期間：過了期限回錯誤，否則在期限時喚醒
    fn check(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        while let Some(at) = self.deadline() {
            if Instant::now() >= at {
                return Err(io::ErrorKind::TimedOut.into());
            }
            // 計時器比期限早沒關係：醒來後重算 (不必每次讀寫都重設)
            if at < self.timer.deadline() || self.timer.is_elapsed() {
                self.timer.as_mut().reset(at);
            }
            if self.timer.as_mut().poll(cx).is_pending() {
                break;
            }
        }
        Ok(())
    }

    fn wrote(&mut self, cx: &mut Context<'_>, r: Poll<io::Result<usize>>) -> Poll<io::Result<usize>> {
        match r {
            Poll::Ready(r) => {
                self.last = Instant::now();
                (self.stalled, self.request) = (None, None);
                Poll::Ready(r)
            }
            Poll::Pending => {
                self.stalled.get_or_insert_with(Instant::now);
                self.check(cx)?;
                Poll::Pending
            }
        }
    }
}

impl AsyncRead for Conn {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let before = buf.filled().len();
        if let Poll::Ready(r) = Pin::new(&mut this.tcp).poll_read(cx, buf) {
            if buf.filled().len() > before {
                this.last = Instant::now();
                let started = this.peer.activity.started.load(Ordering::SeqCst);
                if !this.busy() && this.request.is_none_or(|(_, n)| n != started) {
                    this.request = Some((this.last, started));
                }
            }
            return Poll::Ready(r);
        }
        this.check(cx)?;
        Poll::Pending
    }
}

impl AsyncWrite for Conn {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let r = Pin::new(&mut this.tcp).poll_write(cx, buf);
        this.wrote(cx, r)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let r = Pin::new(&mut this.tcp).poll_write_vectored(cx, bufs);
        this.wrote(cx, r)
    }

    fn is_write_vectored(&self) -> bool {
        self.tcp.is_write_vectored()
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().tcp).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().tcp).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::ConnectInfo;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const MS: fn(u64) -> Duration = Duration::from_millis;

    /// `/slow` 處理 1.5 秒；`/big` 回 32 MB；其他立即回應
    async fn serve(limits: Limits) -> SocketAddr {
        let listener = Listener::new(TcpListener::bind("127.0.0.1:0").await.unwrap(), limits);
        let addr = listener.local_addr().unwrap();
        let app = axum::Router::new().fallback(
            |ConnectInfo(peer): ConnectInfo<Peer>, uri: axum::http::Uri| async move {
                let _busy = peer.begin();
                match uri.path() {
                    "/slow" => tokio::time::sleep(MS(1500)).await,
                    "/big" => return vec![b'x'; 32 << 20],
                    _ => {}
                }
                b"ok".to_vec()
            },
        );
        tokio::spawn(async move {
            axum::serve(listener, app.into_make_service_with_connect_info::<Peer>())
                .await
                .unwrap();
        });
        addr
    }

    fn short() -> Limits {
        Limits {
            total: 6,
            per_ip: 4,
            request: MS(500),
            idle: MS(800),
            stall: MS(500),
        }
    }

    async fn get(s: &mut TcpStream, path: &str) -> String {
        s.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut buf = [0u8; 1024];
        let n = tokio::time::timeout(MS(5000), s.read(&mut buf))
            .await
            .unwrap()
            .unwrap_or(0);
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }

    /// 伺服器關閉連線為止的時間；3 秒內沒關閉為 `None`
    async fn closed(s: &mut TcpStream) -> Option<Duration> {
        let started = Instant::now();
        let mut buf = [0u8; 1024];
        tokio::time::timeout(MS(3000), async {
            while matches!(s.read(&mut buf).await, Ok(n) if n > 0) {}
        })
        .await
        .ok()
        .map(|()| started.elapsed())
    }

    /// 慢慢送 header (每次一個 byte 也不延長期限)、什麼都不送、keep-alive 後閒置：都會被關閉
    #[tokio::test]
    async fn unfinished_and_idle_connections_are_closed() {
        let addr = serve(short()).await;
        let mut silent = TcpStream::connect(addr).await.unwrap();
        assert!(closed(&mut silent).await.is_some());
        let mut kept = TcpStream::connect(addr).await.unwrap();
        assert!(get(&mut kept, "/").await.starts_with("HTTP/1.1 200"));
        assert!(closed(&mut kept).await.is_some());

        let mut slow = TcpStream::connect(addr).await.unwrap();
        slow.write_all(b"GET / HTTP/1.1\r\nX: ").await.unwrap();
        let started = Instant::now();
        let mut buf = [0u8; 64];
        loop {
            assert!(
                started.elapsed() < MS(3000),
                "a trickled header kept the connection open"
            );
            let _ = slow.write_all(b"a").await;
            match tokio::time::timeout(MS(100), slow.read(&mut buf)).await {
                Ok(Ok(0)) | Ok(Err(_)) => break,
                _ => {}
            }
        }
    }

    /// 處理時間超過所有期限的請求照常完成，之後的 keep-alive 請求也是
    #[tokio::test]
    async fn long_requests_are_not_cut() {
        let addr = serve(short()).await;
        let mut s = TcpStream::connect(addr).await.unwrap();
        for path in ["/slow", "/", "/slow"] {
            assert!(get(&mut s, path).await.ends_with("ok"), "{path}");
        }
    }

    /// 不讀回應：寫出停滯超過期限即關閉
    #[tokio::test]
    async fn responses_nobody_reads_are_dropped() {
        let addr = serve(short()).await;
        let mut s = TcpStream::connect(addr).await.unwrap();
        s.write_all(b"GET /big HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
        tokio::time::sleep(MS(1500)).await;
        let mut total = 0;
        let mut buf = vec![0u8; 1 << 20];
        while let Ok(n) = tokio::time::timeout(MS(3000), s.read(&mut buf)).await.unwrap() {
            if n == 0 {
                break;
            }
            total += n;
        }
        assert!(total < 32 << 20, "the whole response was still sent");
    }

    /// 每個來源與全部的上限；連線結束後名額歸還
    #[tokio::test]
    async fn connections_are_limited_per_ip() {
        let limits = Limits {
            idle: MS(60_000),
            ..short()
        };
        let addr = serve(limits).await;
        let mut held = Vec::new();
        for _ in 0..4 {
            let mut s = TcpStream::connect(addr).await.unwrap();
            assert!(get(&mut s, "/").await.contains("200"));
            held.push(s);
        }
        let mut extra = TcpStream::connect(addr).await.unwrap();
        assert!(closed(&mut extra).await.is_some());
        // 其他來源不受影響，直到全部的上限
        let from = |ip: &str| {
            let s = tokio::net::TcpSocket::new_v4().unwrap();
            s.bind(format!("{ip}:0").parse().unwrap()).unwrap();
            s.connect(addr)
        };
        for _ in 0..2 {
            let mut s = from("127.0.0.2").await.unwrap();
            assert!(get(&mut s, "/").await.contains("200"));
            held.push(s);
        }
        assert!(closed(&mut from("127.0.0.3").await.unwrap()).await.is_some());
        held.clear();
        tokio::time::sleep(MS(300)).await;
        assert!(
            get(&mut TcpStream::connect(addr).await.unwrap(), "/")
                .await
                .contains("200")
        );
    }

    /// 預設值足夠多個 Agent 同時安裝 (每個數十條連線)
    #[test]
    fn defaults_leave_room_for_parallel_installs() {
        let l = Limits::default();
        assert!(l.per_ip >= 20 * 64 && l.total >= 4 * l.per_ip);
        // 上游最久 60 秒沒有資料，不可先被當成閒置
        assert!(l.idle >= Duration::from_secs(120) && l.stall >= Duration::from_secs(60));
    }
}

//! 一條控制通道裡的許多連線，frame 與 core 的 `host_forward.rs` 相同 (docs/protocol.md「對外網路的分流」)：
//! 種類 (1 byte)、連線編號 (4)、長度 (4)、內容。每條連線各自有額度 ([`WINDOW`])，一條卡住不影響其他的。
//! 這一邊開的連線用雙數編號，core 開的用單數。

use std::collections::HashMap;
use std::io::{Error, Result};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Semaphore, mpsc, watch};

pub const WINDOW: usize = 1 << 20;
pub const CHUNK: usize = 16 * 1024;
const HEADER: usize = 9;
const MAX_DEST: usize = 64;
/// 等著寫出去的 frame；滿了時各連線輪流等
const QUEUE: usize = 64;

const DATA: u8 = 2;
const FIN: u8 = 3;
const RESET: u8 = 4;
const CREDIT: u8 = 5;
const PING: u8 = 6;
const OPEN_DEST: u8 = 7;

/// `None` 為對方不再送
type Input = Option<Vec<u8>>;

struct Stream {
    /// 還可以送出的位元組數
    credit: Semaphore,
    input: mpsc::UnboundedSender<Input>,
    /// 收到還沒交出去的位元組數；不超過 [`WINDOW`]，所以上面的 channel 不必有上限
    queued: AtomicUsize,
    ended: AtomicUsize,
    dead: watch::Sender<bool>,
}

/// 一條控制通道裡的所有連線
pub struct Mux {
    out: mpsc::Sender<Vec<u8>>,
    streams: Mutex<HashMap<u32, Arc<Stream>>>,
    next: AtomicU32,
    max: usize,
}

/// 登記好的一條連線；丟掉時一併移除
pub struct Opened {
    mux: Arc<Mux>,
    id: u32,
    stream: Arc<Stream>,
    input: mpsc::UnboundedReceiver<Input>,
}

impl Drop for Opened {
    fn drop(&mut self) {
        self.mux.streams().remove(&self.id);
    }
}

fn frame(kind: u8, id: u32, body: &[u8]) -> Vec<u8> {
    let mut f = Vec::with_capacity(HEADER + body.len());
    f.push(kind);
    f.extend(id.to_be_bytes());
    f.extend((body.len() as u32).to_be_bytes());
    f.extend(body);
    f
}

impl Mux {
    fn streams(&self) -> MutexGuard<'_, HashMap<u32, Arc<Stream>>> {
        self.streams.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn send(&self, kind: u8, id: u32, body: &[u8]) -> Result<()> {
        let sent = self.out.send(frame(kind, id, body)).await;
        sent.map_err(|_| Error::other("the control channel closed"))
    }

    fn add(self: &Arc<Self>, id: u32) -> Option<Opened> {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut l = self.streams();
        if l.len() >= self.max || l.contains_key(&id) {
            return None;
        }
        let stream = Arc::new(Stream {
            credit: Semaphore::new(WINDOW),
            input: tx,
            queued: AtomicUsize::new(0),
            ended: AtomicUsize::new(0),
            dead: watch::Sender::new(false),
        });
        l.insert(id, stream.clone());
        drop(l);
        Some(Opened {
            mux: self.clone(),
            id,
            stream,
            input: rx,
        })
    }

    /// 請 core 接到 `dest`，搬到兩邊都結束
    pub async fn open(self: &Arc<Self>, dest: &str, sock: impl AsyncRead + AsyncWrite) {
        let id = self.next.fetch_add(2, Ordering::Relaxed);
        let Some(opened) = self.add(id) else { return };
        if self.send(OPEN_DEST, id, dest.as_bytes()).await.is_ok() {
            opened.pump(sock).await;
        }
    }

    /// 處理一個 frame；`None` 為格式錯誤 (整條通道中斷)。`accept`：core 要開的連線
    fn received(
        self: &Arc<Self>,
        kind: u8,
        id: u32,
        body: Vec<u8>,
        accept: &impl Fn(&str, Opened) -> bool,
    ) -> Option<()> {
        match kind {
            PING => return body.is_empty().then_some(()),
            OPEN_DEST => {
                if body.len() > MAX_DEST || id.is_multiple_of(2) || self.streams().contains_key(&id) {
                    return None;
                }
                let dest = std::str::from_utf8(&body).ok()?;
                if !self.add(id).is_some_and(|o| accept(dest, o)) {
                    self.refuse(id);
                }
                return Some(());
            }
            DATA | FIN | RESET | CREDIT => {}
            _ => return None,
        }
        // 已經結束的連線：還在路上的丟掉
        let Some(s) = self.streams().get(&id).cloned() else {
            return Some(());
        };
        match kind {
            DATA => {
                // 沒有額度還送、FIN 之後還送：不是 uran
                let queued = s.queued.fetch_add(body.len(), Ordering::SeqCst) + body.len();
                if queued > WINDOW || s.ended.load(Ordering::SeqCst) != 0 {
                    return None;
                }
                let _ = s.input.send(Some(body));
            }
            FIN => {
                s.ended.store(1, Ordering::SeqCst);
                let _ = s.input.send(None);
            }
            CREDIT => {
                let n = u32::from_be_bytes(body.try_into().ok()?) as usize;
                if n > WINDOW || s.credit.available_permits() + n > WINDOW {
                    return None;
                }
                s.credit.add_permits(n);
            }
            _ => drop(s.dead.send_replace(true)),
        }
        Some(())
    }

    fn refuse(self: &Arc<Self>, id: u32) {
        let mux = self.clone();
        // 讀的一邊不等寫的
        tokio::spawn(async move { mux.send(RESET, id, &[]).await });
    }
}

impl Opened {
    /// 兩個方向各自搬到結束，或對方中斷
    pub async fn pump(mut self, sock: impl AsyncRead + AsyncWrite) {
        let (mut r, mut w) = tokio::io::split(sock);
        let (mux, id, s) = (self.mux.clone(), self.id, self.stream.clone());
        let mut dead = s.dead.subscribe();
        let up = async {
            let mut buf = vec![0u8; CHUNK];
            loop {
                let n = r.read(&mut buf).await?;
                if n == 0 {
                    return mux.send(FIN, id, &[]).await;
                }
                let credit = s.credit.acquire_many(n as u32).await.map_err(Error::other)?;
                credit.forget();
                mux.send(DATA, id, &buf[..n]).await?;
            }
        };
        let down = async {
            while let Some(Some(b)) = self.input.recv().await {
                w.write_all(&b).await?;
                s.queued.fetch_sub(b.len(), Ordering::SeqCst);
                mux.send(CREDIT, id, &(b.len() as u32).to_be_bytes()).await?;
            }
            w.shutdown().await
        };
        let failed = tokio::select! {
            res = async { tokio::try_join!(up, down) } => res.is_err(),
            _ = dead.wait_for(|d| *d) => false,
        };
        if failed {
            let _ = mux.send(RESET, id, &[]).await;
        }
    }

    pub async fn refuse(self) {
        let _ = self.mux.send(RESET, self.id, &[]).await;
    }
}

/// 收到第一個完整的 frame 才算接上 (healthcheck 只連線、不送)
pub async fn first(r: &mut (impl AsyncRead + Unpin)) -> bool {
    matches!(read(r).await, Some((PING, 0, b)) if b.is_empty())
}

async fn read(r: &mut (impl AsyncRead + Unpin)) -> Option<(u8, u32, Vec<u8>)> {
    let mut h = [0u8; HEADER];
    r.read_exact(&mut h).await.ok()?;
    let id = u32::from_be_bytes(h[1..5].try_into().ok()?);
    let len = u32::from_be_bytes(h[5..9].try_into().ok()?) as usize;
    if len > CHUNK {
        return None;
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body).await.ok()?;
    Some((h[0], id, body))
}

/// 建立一條通道：回傳給人開連線用的 [`Mux`]，與執行到斷線的 future。`max`：同時的連線數
pub fn channel<R, W>(
    mut r: R,
    mut w: W,
    max: usize,
    accept: impl Fn(&str, Opened) -> bool,
) -> (Arc<Mux>, impl Future<Output = ()>)
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let (out, mut frames) = mpsc::channel::<Vec<u8>>(QUEUE);
    let mux = Arc::new(Mux {
        out,
        streams: Mutex::default(),
        next: AtomicU32::new(2),
        max,
    });
    let own = mux.clone();
    let run = async move {
        let write = async {
            while let Some(f) = frames.recv().await {
                if w.write_all(&f).await.is_err() {
                    return;
                }
            }
        };
        let receive = async {
            while let Some((kind, id, body)) = read(&mut r).await {
                if own.received(kind, id, body, &accept).is_none() {
                    return eprintln!("umbriel: control: unexpected frame");
                }
            }
        };
        tokio::select! {
            () = write => {}
            () = receive => {}
        }
        frames.close();
        for (_, s) in own.streams().drain() {
            s.dead.send_replace(true);
        }
    };
    (mux, run)
}

//! 其他主機的對外網路 (docs/protocol.md「對外網路的分流」)。兩個容器用同一個 image：
//!
//! - `umbriel uplink`：worker 上。它的 egress 與 Portia 以為這裡是 HTTP proxy，內容原封不動交給 core，core 經主機之間的
//!   ssh 送到 manager。沒有接上時立刻關閉連線，不改走別的路。
//! - `umbriel outlet`：manager 上。core 開的每一條接到 `egress-hosts`，前面加上 PROXY protocol 的一行，
//!   來源位址代表是哪一台 worker；放行與稽核都由那個 egress 依它判斷。
//!
//! 都不解析 HTTP，也不解開 TLS。

use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream, UnixStream};
use tokio::sync::Semaphore;

use crate::CONTROL_SOCKET;
use crate::mux::{self, Mux, Opened};
use crate::server::{accept, socket_dir};

/// worker 同時的連線數；超過時排隊 (與 core 的 `Dest::Egress` 相同)
pub const MAX_UPLINK: usize = 256;
/// manager 上所有 worker 合計
pub const MAX_OUTLET: usize = 1024;
/// worker 的編號
pub const MAX_GUEST: u8 = 199;
const FIRST_FRAME: Duration = Duration::from_secs(10);
const DIAL_TIMEOUT: Duration = Duration::from_secs(5);

/// 目前與 core 的通道；只有一條，已有時新的直接關閉
#[derive(Default)]
struct Link(Mutex<Option<Arc<Mux>>>);

impl Link {
    fn get(&self) -> Option<Arc<Mux>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    async fn control(&self, stream: UnixStream, max: usize, on_open: impl Fn(&str, Opened) -> bool) {
        let (mut r, w) = stream.into_split();
        if !tokio::time::timeout(FIRST_FRAME, mux::first(&mut r))
            .await
            .unwrap_or(false)
        {
            return;
        }
        let (mux, run) = mux::channel(r, w, max, on_open);
        {
            let mut now = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if now.is_some() {
                return eprintln!("umbriel: control: already connected");
            }
            *now = Some(mux);
        }
        run.await;
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

pub async fn uplink(dir: &Path, listen: SocketAddr, shutdown: impl Future<Output = ()>) -> Result<(), String> {
    let control = socket_dir(dir)?(CONTROL_SOCKET)?;
    let listener = TcpListener::bind(listen).await.map_err(|e| format!("{listen}: {e}"))?;
    let link = Arc::new(Link::default());
    let slots = Arc::new(Semaphore::new(MAX_UPLINK));
    let clients = async {
        loop {
            let Ok(permit) = slots.clone().acquire_owned().await else {
                return;
            };
            let Ok((client, _)) = listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            };
            let Some(mux) = link.get() else { continue };
            let _ = client.set_nodelay(true);
            tokio::spawn(async move {
                let _permit = permit;
                mux.open("egress", client).await;
            });
        }
    };
    tokio::select! {
        () = clients => {}
        () = accept(control, |s| {
            let link = link.clone();
            // manager 不會經這裡開連線
            tokio::spawn(async move { link.control(s, MAX_UPLINK, |_, _| false).await });
        }) => {}
        () = shutdown => {}
    }
    Ok(())
}

/// `guest:<編號>` 的編號；只收 core 寫得出來的
fn guest(dest: &str) -> Option<u8> {
    let n = dest.strip_prefix("guest:")?;
    n.parse().ok().filter(|g: &u8| *g <= MAX_GUEST && g.to_string() == n)
}

/// `egress-hosts` 依來源位址分辨 worker：10.231.2.10 起，不是真的位址
fn proxy_line(guest: u8) -> String {
    format!("PROXY TCP4 10.231.2.{} 10.231.2.1 1 5140\r\n", u16::from(guest) + 10)
}

async fn dial(to: &str, guest: u8) -> Option<TcpStream> {
    let mut s = tokio::time::timeout(DIAL_TIMEOUT, TcpStream::connect(to))
        .await
        .ok()?
        .ok()?;
    let _ = s.set_nodelay(true);
    s.write_all(proxy_line(guest).as_bytes()).await.ok()?;
    Some(s)
}

/// `to`：`egress-hosts` 的位址
pub async fn outlet(dir: &Path, to: String, shutdown: impl Future<Output = ()>) -> Result<(), String> {
    let control = socket_dir(dir)?(CONTROL_SOCKET)?;
    let link = Arc::new(Link::default());
    let to: Arc<str> = to.into();
    tokio::select! {
        () = accept(control, |s| {
            let (link, to) = (link.clone(), to.clone());
            tokio::spawn(async move {
                let open = |dest: &str, o: Opened| {
                    let Some(g) = guest(dest) else { return false };
                    let to = to.clone();
                    tokio::spawn(async move {
                        match dial(&to, g).await {
                            Some(s) => o.pump(s).await,
                            None => o.refuse().await,
                        }
                    });
                    true
                };
                link.control(s, MAX_OUTLET, open).await;
            });
        }) => {}
        () = shutdown => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guest_is_a_number_core_would_write() {
        assert_eq!((guest("guest:0"), guest("guest:199")), (Some(0), Some(199)));
        for bad in [
            "guest:200",
            "guest:256",
            "guest:-1",
            "guest:+1",
            "guest:01",
            "guest: 1",
            "guest:",
            "egress",
            "guest:1\r\n",
        ] {
            assert_eq!(guest(bad), None, "{bad:?}");
        }
        assert_eq!(proxy_line(0), "PROXY TCP4 10.231.2.10 10.231.2.1 1 5140\r\n");
        assert!(proxy_line(199).contains(" 10.231.2.209 "));
    }
}

//! `titania serve`：控制通道的 unix socket 與 HTTPS (收到 init 後才開始監聽)。
//!
//! - HTTPS 只有 HTTP/1.1 (ALPN `http/1.1`；不提供 HTTP/2 與 h2c，不處理協定升級)
//! - 同時連線上限 [`MAX_CONNECTIONS`]：超過時新連線直接關閉
//! - TLS 握手與 header 讀取各有時間上限 (慢速連線不會佔住名額)
//! - 每條連線以當下的設定握手：新的 init 換了憑證，之後的連線就用新憑證

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, oneshot};
use tokio_rustls::TlsAcceptor;

use crate::api::{self, App};
use crate::control::Core;
use crate::page::Site;

/// 同時連線上限
pub const MAX_CONNECTIONS: usize = 64;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
/// header 的緩衝上限：cookie 不分 port，瀏覽器會把 localhost 上所有應用的 cookie 一起送來
const MAX_HEADER_BUF: usize = 64 * 1024;

pub struct Options {
    /// 控制通道的 unix socket
    pub socket: PathBuf,
    /// 前端靜態檔 (image 內的 `/web`)
    pub web: PathBuf,
    /// HTTPS 的監聽位址 (容器內 `127.0.0.1:8443`)
    pub listen: String,
    /// 等待 core 回覆的上限
    pub core_timeout: Duration,
}

/// 啟動並執行到 `shutdown` 完成。`ready` 在 HTTPS 開始監聽時收到實際位址 (測試用)。
pub async fn run(
    opts: Options,
    ready: Option<oneshot::Sender<SocketAddr>>,
    shutdown: impl std::future::Future<Output = ()>,
) -> Result<(), String> {
    let site = Site::load(&opts.web)?;
    let core = Core::new(opts.core_timeout);
    control_socket(&opts.socket, core.clone())?;
    let app = App::new(core.clone(), site);
    tokio::select! {
        r = https(&opts.listen, app, ready) => r,
        _ = shutdown => Ok(()),
    }
}

#[cfg(unix)]
fn control_socket(socket: &std::path::Path, core: Arc<Core>) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let dir = socket.parent().ok_or("invalid socket path")?;
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        // 例如 /tmp 不可寫 (tmpfs 的擁有者或權限不對)：回報真正的原因，不讓之後的 set_permissions 以 ENOENT 掩蓋
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    }
    // 既有的目錄也收緊權限 (只有 titania 自己可以進入)
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    let _ = std::fs::remove_file(socket);
    let listener = tokio::net::UnixListener::bind(socket).map_err(|e| format!("{}: {e}", socket.display()))?;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("{}: {e}", socket.display()))?;
    tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let core = core.clone();
                    tokio::spawn(async move {
                        let (r, w) = stream.into_split();
                        core.attach(r, w).await
                    });
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    });
    Ok(())
}

#[cfg(not(unix))]
fn control_socket(_: &std::path::Path, _: Arc<Core>) -> Result<(), String> {
    Err("titania requires unix sockets".into())
}

async fn https(listen: &str, app: Arc<App>, ready: Option<oneshot::Sender<SocketAddr>>) -> Result<(), String> {
    // init 之前不監聽
    let mut rx = app.core.subscribe();
    rx.wait_for(Option::is_some).await.map_err(|e| e.to_string())?;
    let tcp = TcpListener::bind(listen).await.map_err(|e| format!("{listen}: {e}"))?;
    let addr = tcp.local_addr().map_err(|e| e.to_string())?;
    eprintln!("titania: listening on {addr}");
    if let Some(tx) = ready {
        let _ = tx.send(addr);
    }
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let (stream, _) = match tcp.accept().await {
            Ok(x) => x,
            Err(_) => {
                // 例如 fd 用完：稍等再試
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        // 超過上限：直接關閉
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            drop(stream);
            continue;
        };
        let Some(cfg) = app.core.config() else {
            continue;
        };
        let acceptor = TlsAcceptor::from(cfg.tls.clone());
        let app = app.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let Ok(Ok(tls)) = tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await else {
                return;
            };
            let service = hyper::service::service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                let app = app.clone();
                async move { Ok::<_, std::convert::Infallible>(api::handle(app, req.map(Body::new)).await) }
            });
            let _ = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(HEADER_TIMEOUT)
                .max_buf_size(MAX_HEADER_BUF)
                .serve_connection(TokioIo::new(tls), service)
                .await;
        });
    }
}

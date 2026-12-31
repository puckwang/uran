//! `umbriel serve`：三個 unix socket。TLS 端收到 init 之前的連線直接關閉。

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Semaphore;
use tokio_rustls::TlsAcceptor;

use crate::control::Core;
use crate::proxy::Proxy;
use crate::{CONTROL_SOCKET, TLS_SOCKET, UPSTREAM_SOCKET};

/// 瀏覽器連線的上限：超過時新連線直接關閉
pub const MAX_CONNECTIONS: usize = 128;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// 讀完一個請求 header 的時間，也是連線閒置的上限
const HEADER_TIMEOUT: Duration = Duration::from_secs(60);
/// header 的緩衝上限 (到了才停，最多再多讀一次)：cookie 不分 port，瀏覽器會一起送來
const MAX_HEADER_BUF: usize = 64 * 1024;

/// 建立只有自己可以進入的目錄；回傳在裡面監聽的方法
pub(crate) fn socket_dir(dir: &Path) -> Result<impl Fn(&str) -> Result<UnixListener, String>, String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(format!("{}: {e}", dir.display())),
        _ => {}
    }
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(|name: &str| {
        let p = dir.join(name);
        let _ = std::fs::remove_file(&p);
        UnixListener::bind(&p).map_err(|e| format!("{}: {e}", p.display()))
    })
}

pub async fn run(dir: &Path, shutdown: impl Future<Output = ()>) -> Result<(), String> {
    let bind = socket_dir(dir)?;
    let core = Arc::new(Core::default());
    let proxy = Proxy::new(core.clone());
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let (upstream, tls, control) = (bind(UPSTREAM_SOCKET)?, bind(TLS_SOCKET)?, bind(CONTROL_SOCKET)?);
    tokio::select! {
        () = accept(upstream, |s| {
            let core = core.clone();
            tokio::spawn(async move { core.attached(s).await });
        }) => {}
        () = accept(control, |s| {
            let core = core.clone();
            tokio::spawn(async move {
                let (r, w) = s.into_split();
                core.control(r, w).await;
            });
        }) => {}
        () = accept(tls, |s| {
            let Ok(permit) = slots.clone().try_acquire_owned() else { return };
            let proxy = proxy.clone();
            tokio::spawn(async move {
                let _permit = permit;
                browser(s, proxy).await;
            });
        }) => {}
        () = shutdown => {}
    }
    Ok(())
}

pub(crate) async fn accept(listener: UnixListener, mut each: impl FnMut(UnixStream)) {
    loop {
        match listener.accept().await {
            Ok((s, _)) => each(s),
            // 例如 fd 用完：稍等再試
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
}

/// 一條瀏覽器連線 (HTTP/1.1；WebSocket 可升級)
async fn browser(stream: UnixStream, proxy: Arc<Proxy>) {
    let Some(cfg) = proxy.core.config() else { return };
    let acceptor = TlsAcceptor::from(cfg.tls.clone());
    let Ok(Ok(tls)) = tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await else {
        return;
    };
    let service = hyper::service::service_fn(move |req: hyper::Request<Incoming>| {
        let proxy = proxy.clone();
        async move { Ok::<_, std::convert::Infallible>(proxy.handle(req).await) }
    });
    let _ = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_TIMEOUT)
        .max_buf_size(MAX_HEADER_BUF)
        .serve_connection(TokioIo::new(tls), service)
        .with_upgrades()
        .await;
}

//! HTTPS：以 rustls 包裝 [`crate::conn`] 的連線 (上限與逾時)，給 `axum::serve` 使用。
//!
//! TLS 握手在背景各自進行 (慢或惡意的連線不會擋住其他連線)，完成的連線才交給 axum；
//! 握手逾時或失敗的連線直接丟棄。

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::{self, ServerConfig};
use tokio_rustls::server::TlsStream;

use crate::conn::{self, Conn, Peer};

/// 握手的時間上限
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// 等待 axum 接手的已完成連線數
const BACKLOG: usize = 128;

/// 讀 PEM 的憑證鏈與私鑰，建立 rustls 的伺服器設定 (ring、TLS 1.2 以上的安全預設)。
pub fn server_config(cert: &Path, key: &Path) -> Result<Arc<ServerConfig>, String> {
    let certs = CertificateDer::pem_file_iter(cert)
        .and_then(|it| it.collect::<Result<Vec<_>, _>>())
        .map_err(|e| format!("cannot read {}: {e}", cert.display()))?;
    if certs.is_empty() {
        return Err(format!("{}: no certificate", cert.display()));
    }
    let key = PrivateKeyDer::from_pem_file(key).map_err(|e| format!("cannot read {}: {e}", key.display()))?;
    let cfg = ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("invalid certificate or key: {e}"))?;
    Ok(Arc::new(cfg))
}

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, TlsListener>> for Peer {
    fn connect_info(stream: axum::serve::IncomingStream<'_, TlsListener>) -> Self {
        stream.remote_addr().clone()
    }
}

/// TLS 的 listener：`axum::serve(TlsListener::new(..), app)`。
pub struct TlsListener {
    rx: mpsc::Receiver<(TlsStream<Conn>, Peer)>,
    addr: Peer,
}

impl TlsListener {
    pub fn new(tcp: conn::Listener, cfg: Arc<ServerConfig>) -> io::Result<Self> {
        let addr = axum::serve::Listener::local_addr(&tcp)?;
        let acceptor = TlsAcceptor::from(cfg);
        let (tx, rx) = mpsc::channel(BACKLOG);
        tokio::spawn(async move {
            loop {
                let (stream, peer) = tcp.accept_conn().await;
                let acceptor = acceptor.clone();
                let tx = tx.clone();
                tokio::spawn(async move {
                    if let Ok(Ok(tls)) = tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await {
                        let _ = tx.send((tls, peer)).await;
                    }
                });
            }
        });
        Ok(Self { rx, addr })
    }
}

impl axum::serve::Listener for TlsListener {
    type Io = TlsStream<Conn>;
    type Addr = Peer;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.rx.recv().await {
            Some(x) => x,
            // 背景的 accept 迴圈不會結束；萬一結束了就永遠等待 (由 graceful shutdown 結束)
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        Ok(self.addr.clone())
    }
}

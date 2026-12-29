//! 與 core 的控制通道：一行一個 JSON，每行上限 [`MAX_LINE`]。
//!
//! | 方向 | 內容 |
//! |---|---|
//! | core → umbriel | `{"init":{cert_pem, key_pem, port, routes}}`：第一行必須是它；之後再送就整份換掉 |
//! | umbriel → core | `{"open":{id, name}}`：要一條到 `name` 的 dev server 的連線，core 以 `umbriel attach <id>` 接進來 |
//! | core → umbriel | `{"failed":{id, reason}}`：那條連線接不上的原因 (顯示在錯誤頁) |
//!
//! 通道只有一條，已有通道時新的連線直接關閉。格式錯誤一律中斷 (fail closed)。
//! 通道斷掉時設定保留，但開不了新的連線，直到 core 重新連線。

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{mpsc, oneshot};
use tokio_rustls::rustls::ServerConfig;

pub const MAX_LINE: usize = 256 * 1024;
/// 名稱的數量上限 (都寫在同一張憑證)
pub const MAX_ROUTES: usize = 100;
const INIT_TIMEOUT: Duration = Duration::from_secs(10);
/// 等 core 把連線接進來的時間 (兩次 `exec`)
pub const ATTACH_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    /// 只用於錯誤頁
    pub environment: String,
    pub port: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Init {
    pub cert_pem: String,
    pub key_pem: String,
    /// 瀏覽器看到的 port (Host 比對用)
    pub port: u16,
    pub routes: BTreeMap<String, Route>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// 容器內的 port 沒有程式在聽
    Refused,
    /// 容器沒在執行
    Stopped,
    /// 名稱已移除、連線太多或其他原因
    Other,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Failed {
    id: u64,
    reason: Reason,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum FromCore {
    Init(Init),
    Failed(Failed),
}

#[derive(Serialize)]
struct Open<'a> {
    id: u64,
    name: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum ToCore<'a> {
    Open(Open<'a>),
}

/// init 帶來的設定
pub struct Config {
    pub tls: Arc<ServerConfig>,
    pub port: u16,
    pub routes: BTreeMap<String, Route>,
}

impl Config {
    /// Host 對應的名稱：要與 `<名稱>.localhost:<port>` 位元組完全相同，不做正規化
    pub fn route(&self, host: &[u8]) -> Option<(&str, &Route)> {
        let host = std::str::from_utf8(host).ok()?;
        let name = host.strip_suffix(&format!(".localhost:{}", self.port))?;
        self.routes.get_key_value(name).map(|(n, r)| (n.as_str(), r))
    }
}

/// 名稱：1 到 63 個小寫英數與 `-`，頭尾不是 `-`；`xn--` 開頭的 punycode 不收
fn valid_name(s: &str) -> bool {
    (1..=63).contains(&s.len())
        && s.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
        && !s.starts_with('-')
        && !s.ends_with('-')
        && !s.starts_with("xn--")
}

fn configure(init: Init) -> Result<Config, String> {
    if init.port < 1024 {
        return Err("port must be 1024..65535".into());
    }
    if init.routes.len() > MAX_ROUTES || !init.routes.keys().all(|n| valid_name(n)) {
        return Err("invalid routes".into());
    }
    Ok(Config {
        tls: tls_config(&init.cert_pem, &init.key_pem, init.routes.keys())?,
        port: init.port,
        routes: init.routes,
    })
}

/// TLS 1.3、ALPN 只有 `http/1.1`；憑證要涵蓋每個名稱並與私鑰配對
fn tls_config<'a>(
    cert_pem: &str,
    key_pem: &str,
    names: impl Iterator<Item = &'a String>,
) -> Result<Arc<ServerConfig>, String> {
    use tokio_rustls::rustls::client::verify_server_name;
    use tokio_rustls::rustls::pki_types::pem::PemObject;
    use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
    use tokio_rustls::rustls::server::ParsedCertificate;
    use tokio_rustls::rustls::{crypto, version};
    let certs = CertificateDer::pem_slice_iter(cert_pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "invalid certificate PEM".to_string())?;
    let leaf = certs.first().ok_or("no certificate")?;
    let leaf = ParsedCertificate::try_from(leaf).map_err(|_| "unsupported certificate".to_string())?;
    for n in names {
        let name = ServerName::try_from(format!("{n}.localhost")).map_err(|_| "invalid name".to_string())?;
        verify_server_name(&leaf, &name).map_err(|_| format!("the certificate is not valid for {n}.localhost"))?;
    }
    let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes()).map_err(|_| "invalid private key PEM".to_string())?;
    let mut cfg = ServerConfig::builder_with_provider(Arc::new(crypto::ring::default_provider()))
        .with_protocol_versions(&[&version::TLS13])
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|_| "certificate and key do not match or are unsupported".to_string())?;
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(cfg))
}

/// core 接進來的一條連線
pub struct Opened {
    pub stream: UnixStream,
    /// core 回報的失敗原因 (連線成功時不會有)
    pub failed: Failure,
}

/// [`Opened::failed`]：放掉時一併從等待清單移除
pub struct Failure {
    id: u64,
    core: Arc<Core>,
    rx: oneshot::Receiver<Reason>,
}

impl Failure {
    /// 連線沒有回應就關閉時問原因：與 core 的回報沒有先後順序，最多等 2 秒
    pub async fn reason(mut self) -> Reason {
        match tokio::time::timeout(Duration::from_secs(2), &mut self.rx).await {
            Ok(Ok(r)) => r,
            _ => Reason::Other,
        }
    }
}

impl Drop for Failure {
    fn drop(&mut self) {
        self.core.lock().failures.remove(&self.id);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum OpenError {
    /// 控制通道沒有連線
    NotConnected,
    /// core 說接不上
    Failed(Reason),
    Timeout,
}

#[derive(Default)]
struct Inner {
    config: Option<Arc<Config>>,
    /// 控制通道的寫入端 (連線編號, …)
    tx: Option<(u64, mpsc::Sender<String>)>,
    /// 等 `attach` 的連線
    waiting: HashMap<u64, oneshot::Sender<UnixStream>>,
    failures: HashMap<u64, oneshot::Sender<Reason>>,
}

#[derive(Default)]
pub struct Core {
    inner: Mutex<Inner>,
    next: AtomicU64,
}

impl Core {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn config(&self) -> Option<Arc<Config>> {
        self.lock().config.clone()
    }

    /// 請 core 開一條到 `name` 的連線
    pub async fn open(self: &Arc<Self>, name: &str) -> Result<Opened, OpenError> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (stream_tx, stream_rx) = oneshot::channel();
        let (failed_tx, failed_rx) = oneshot::channel();
        let tx = {
            let mut g = self.lock();
            let tx = g.tx.as_ref().ok_or(OpenError::NotConnected)?.1.clone();
            g.waiting.insert(id, stream_tx);
            g.failures.insert(id, failed_tx);
            tx
        };
        let mut failed = Failure {
            id,
            core: self.clone(),
            rx: failed_rx,
        };
        let waiting = Waiting { id, core: self };
        let line = serde_json::to_string(&ToCore::Open(Open { id, name })).unwrap_or_default();
        tx.send(line).await.map_err(|_| OpenError::NotConnected)?;
        let stream = tokio::select! {
            s = stream_rx => s.map_err(|_| OpenError::NotConnected)?,
            Ok(r) = &mut failed.rx => return Err(OpenError::Failed(r)),
            _ = tokio::time::sleep(ATTACH_TIMEOUT) => return Err(OpenError::Timeout),
        };
        drop(waiting);
        Ok(Opened { stream, failed })
    }

    /// `umbriel attach <id>` 的連線：先收 8 bytes 的編號；不是在等的編號就關閉
    pub async fn attached(&self, mut stream: UnixStream) {
        let mut id = [0u8; 8];
        if !matches!(
            tokio::time::timeout(INIT_TIMEOUT, stream.read_exact(&mut id)).await,
            Ok(Ok(_))
        ) {
            return;
        }
        let waiting = self.lock().waiting.remove(&u64::from_be_bytes(id));
        if let Some(tx) = waiting {
            let _ = tx.send(stream);
        }
    }

    /// 一條控制連線，執行到它結束。init 之前不佔用通道 (healthcheck 只連線、不送)
    pub async fn control<R, W>(&self, r: R, mut w: W)
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        let mut reader = BufReader::new(r);
        let first = tokio::time::timeout(INIT_TIMEOUT, read_line(&mut reader)).await;
        let Ok(Ok(Some(line))) = first else { return };
        let config = match serde_json::from_str(&line) {
            Ok(FromCore::Init(init)) => configure(init),
            _ => Err("the first line must be init".into()),
        };
        let config = match config {
            Ok(c) => Arc::new(c),
            Err(e) => return eprintln!("umbriel: control: {e}"),
        };
        let conn = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = mpsc::channel::<String>(64);
        {
            let mut g = self.lock();
            if g.tx.is_some() {
                return eprintln!("umbriel: control: already connected");
            }
            g.tx = Some((conn, tx));
            g.config = Some(config);
        }
        let send = async {
            while let Some(line) = rx.recv().await {
                if w.write_all(line.as_bytes()).await.is_err()
                    || w.write_all(b"\n").await.is_err()
                    || w.flush().await.is_err()
                {
                    break;
                }
            }
        };
        let receive = async {
            loop {
                let line = match read_line(&mut reader).await {
                    Ok(Some(l)) => l,
                    Ok(None) => return Ok(()),
                    Err(e) => return Err(e.to_string()),
                };
                match serde_json::from_str(&line).map_err(|_| "unexpected line".to_string())? {
                    FromCore::Init(init) => {
                        let c = Arc::new(configure(init)?);
                        self.lock().config = Some(c);
                    }
                    FromCore::Failed(f) => {
                        let tx = self.lock().failures.remove(&f.id);
                        if let Some(tx) = tx {
                            let _ = tx.send(f.reason);
                        }
                    }
                }
            }
        };
        tokio::select! {
            _ = send => {}
            r = receive => if let Err(e) = r { eprintln!("umbriel: control: {e}") },
        }
        let mut g = self.lock();
        if g.tx.as_ref().is_some_and(|(id, _)| *id == conn) {
            g.tx = None;
            // 還沒接進來的不會再來了
            g.waiting.clear();
        }
    }
}

/// 不再等 (接上了、放棄、逾時)：之後才到的 `attach` 會被關閉
struct Waiting<'a> {
    id: u64,
    core: &'a Core,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.core.lock().waiting.remove(&self.id);
    }
}

/// 讀一行 (不含換行)；EOF 為 `None`；超過 [`MAX_LINE`]、沒有換行就結束或非 UTF-8 為錯誤
pub(crate) async fn read_line<R: AsyncBufRead + Unpin>(reader: &mut R) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    let n = (&mut *reader)
        .take(MAX_LINE as u64 + 1)
        .read_until(b'\n', &mut buf)
        .await?;
    if n == 0 {
        return Ok(None);
    }
    let invalid = |m: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, m.to_string());
    if buf.pop() != Some(b'\n') {
        return Err(invalid("line too long or incomplete"));
    }
    String::from_utf8(buf).map(Some).map_err(|_| invalid("invalid UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 名稱：只收單一層的小寫標籤
    #[test]
    fn names_are_single_lowercase_labels() {
        for ok in ["app", "a", "my-api", "3000", &"a".repeat(63)] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in [
            "",
            "App",
            "a.b",
            "-a",
            "a-",
            "a_b",
            "a b",
            "a:1",
            "é",
            "xn--app",
            "a/b",
            "a%2e",
            "a\n",
            &"a".repeat(64),
        ] {
            assert!(!valid_name(bad), "{bad:?}");
        }
    }

    /// 設定的路由已建立時，Host 要完全相同；繞過：大小寫、尾點、少 port、別的 port、前後綴、子網域
    #[test]
    fn hosts_match_exactly() {
        let tls = ServerConfig::builder_with_provider(Arc::new(tokio_rustls::rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(tokio_rustls::rustls::server::ResolvesServerCertUsingSni::new()));
        let route = Route {
            environment: "web".into(),
            port: 5173,
        };
        let c = Config {
            tls: Arc::new(tls),
            port: 1782,
            routes: [("app".to_string(), route)].into(),
        };
        assert_eq!(c.route(b"app.localhost:1782").map(|r| r.0), Some("app"));
        for bad in [
            "APP.localhost:1782",
            "app.LOCALHOST:1782",
            "app.localhost",
            "app.localhost.:1782",
            "app.localhost:1781",
            "app.localhost:01782",
            "app.localhost:1782 ",
            " app.localhost:1782",
            "x.app.localhost:1782",
            ".app.localhost:1782",
            "xapp.localhost:1782",
            "app.localhost:1782.evil.example",
            "evil.example",
            "127.0.0.1:1782",
            "[::1]:1782",
            "localhost:1782",
            ".localhost:1782",
            "user@app.localhost:1782",
            "app%2elocalhost:1782",
            "",
        ] {
            assert!(c.route(bad.as_bytes()).is_none(), "{bad:?}");
        }
        assert!(c.route(b"app\xff.localhost:1782").is_none());
    }
}

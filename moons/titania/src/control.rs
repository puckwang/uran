//! 與 core 的控制通道 (一行一個 JSON，每行上限 1 MiB)。
//!
//! - core 以 `exec -i uran-titania /titania control` 把 stdio 接到 serve 的 unix socket
//! - 連線後的第一行必須是 `{"init":{…}}`；在那之前連線不佔用通道 (healthcheck 的連線不會擋住 core)
//! - 通道只有一條：已有通道時，新的連線直接關閉
//! - 之後 titania 送 [`Request`]、core 回 [`Reply`]；格式錯誤的回覆一律中斷連線 (fail closed)
//! - 通道斷掉時，等待中的請求立即失敗；設定 (帳密、憑證) 保留，之後的請求回 503，直到新的 init

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use argon2::{ARGON2ID_IDENT, PasswordHash};
use serde::de::DeserializeOwned;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch};
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::server::{ClientHello, ResolvesServerCert};
use tokio_rustls::rustls::sign::CertifiedKey;
use uran_web_proto::agents::Name;
use uran_web_proto::artifacts::ARTIFACT_HOST;
use uran_web_proto::gitlab::Section;
use uran_web_proto::wire::{
    FromHost, IDLE_MINUTES, Init, InitLine, MAX_HOSTS, MAX_HOURS, MAX_INFLIGHT, MAX_LINE, Op, Reply, Request,
};
use uran_web_proto::{Username, WebHost};

/// 寫入類 op 的等待時間是一般的幾倍 (15 秒 → 90 秒)
const WRITE_FACTOR: u32 = 6;
/// 從 GitHub 或 GitLab 取得 Skill 等 (`claude.add`、`claude.update`、marketplace 的登錄與瀏覽，啟動容器或逐檔讀取
/// 1024 個檔案)：15 秒 → 10 分鐘
const FETCH_FACTOR: u32 = 40;
/// 慢的 op (寫入、啟動容器或讀 GitLab 的讀取、從 GitHub 取得) 同時佔用 core 名額的上限：
/// 其餘名額 ([`MAX_INFLIGHT`] − 這個數) 一定留給一般讀取 (總覽、任務、核准、即時更新)
const MAX_SLOW: usize = 4;
/// 同時查幾個套件的資料與 MR、Issue 的總覽：待辦頁每張卡片可能要一筆，GitLab 很慢時也不佔用寫入 (核准) 的名額
const MAX_INFO: usize = 2;
/// init 前的連線上限與等待時間
const MAX_PENDING: usize = 4;
const INIT_TIMEOUT: Duration = Duration::from_secs(10);

/// init 帶來的設定
pub struct Config {
    pub user: Username,
    pub password_hash: String,
    pub tls: Arc<ServerConfig>,
    pub port: u16,
    /// Host 與 Origin 比對的網域
    pub hostname: WebHost,
    /// session 的閒置上限與登入後的有效時間
    pub limits: crate::session::Limits,
    /// 帳號或密碼雜湊每次改變就加 1 (舊的 session 隨之失效)
    pub credentials: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallError {
    /// core 沒有連線 (503)
    NotConnected,
    /// 等待中連線中斷 (503)
    Disconnected,
    /// 逾時 (504)
    Timeout,
    /// core 拒絕 (錯誤訊息原樣，顯示前另外處理)
    Rejected(String),
    /// 回覆的結構不符 (502)
    BadReply,
}

/// 等待回覆的請求：回覆的去處與 core 端的名額 (收到回覆或通道中斷時才釋放；HTTP 端逾時不釋放)
struct Waiter {
    reply: oneshot::Sender<Result<serde_json::Value, String>>,
    /// 寫入類的 op ([`Op::writes`])
    writes: bool,
    /// 在哪一台執行 (`None` 為這一台)
    host: Option<Name>,
    _permit: OwnedSemaphorePermit,
    _slow: Option<OwnedSemaphorePermit>,
}

#[derive(Default)]
struct Inner {
    /// (連線編號, 寫入端)
    tx: Option<(u64, mpsc::Sender<String>)>,
    pending: HashMap<u64, Waiter>,
    generation: u64,
}

pub struct Core {
    inner: Mutex<Inner>,
    next_id: AtomicU64,
    pending_conns: AtomicUsize,
    slots: Slots,
    /// 加入的主機各自的名額：一台很慢時，其他台與這一台不受影響
    host_slots: std::sync::Mutex<HashMap<Name, Slots>>,
    timeout: Duration,
    config: watch::Sender<Option<Arc<Config>>>,
    /// 寫入的回覆到達時已沒有人在等 (逾時或瀏覽器斷線) 時呼叫 ([`Core::on_late_write`])
    late_write: OnceLock<LateWrite>,
}

type LateWrite = Box<dyn Fn(Option<&Name>) + Send + Sync>;

/// 送往 core、還沒收到回覆的請求 (每台主機一組)
#[derive(Clone)]
struct Slots {
    /// core 的上限 [`MAX_INFLIGHT`]：滿了就排隊，不讓 core 回 busy
    all: Arc<Semaphore>,
    /// 慢的 op 另外要拿的名額 ([`MAX_SLOW`])：先拿這個再拿 `all`，慢的 op 再多也不會佔滿 `all`
    slow: Arc<Semaphore>,
    /// `packages.info` 與 `gitlab.item` 總覽的名額 ([`MAX_INFO`])，取代 `slow`
    info: Arc<Semaphore>,
}

impl Slots {
    fn new() -> Self {
        Self {
            all: Arc::new(Semaphore::new(MAX_INFLIGHT)),
            slow: Arc::new(Semaphore::new(MAX_SLOW)),
            info: Arc::new(Semaphore::new(MAX_INFO)),
        }
    }

    fn idle(&self) -> bool {
        self.all.available_permits() == MAX_INFLIGHT
            && self.slow.available_permits() == MAX_SLOW
            && self.info.available_permits() == MAX_INFO
    }
}

/// 送往哪一台的 op：[`Core`] 加上主機
#[derive(Clone, Copy)]
pub struct Target<'a> {
    core: &'a Core,
    pub host: Option<&'a Name>,
}

impl Target<'_> {
    pub async fn call<T: DeserializeOwned>(&self, actor: &Username, op: Op) -> Result<T, CallError> {
        let value = self.call_raw(actor, op).await?;
        serde_json::from_value(value).map_err(|_| CallError::BadReply)
    }

    pub async fn call_raw(&self, actor: &Username, op: Op) -> Result<serde_json::Value, CallError> {
        self.core.call_on(self.host, actor, op).await
    }
}

/// 讀一行 (不含換行)；EOF 為 `None`；超過 `limit` 或非 UTF-8 為錯誤。
pub async fn read_line<R: AsyncBufRead + Unpin>(reader: &mut R, limit: usize) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    let n = (&mut *reader)
        .take(limit as u64 + 1)
        .read_until(b'\n', &mut buf)
        .await?;
    if n == 0 {
        return Ok(None);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
    } else if buf.len() > limit {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "line too long"));
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid UTF-8"))
}

/// 一組憑證與私鑰。憑證的 SAN 必須涵蓋 `hostname` (使用者自備的憑證填錯名稱時拒絕，不讓瀏覽器顯示警告後被略過)；
/// 私鑰必須與憑證配對 (比對公鑰)。
fn certified(cert_pem: &str, key_pem: &str, hostname: &str) -> Result<Arc<CertifiedKey>, String> {
    use tokio_rustls::rustls::client::verify_server_name;
    use tokio_rustls::rustls::crypto;
    use tokio_rustls::rustls::pki_types::pem::PemObject;
    use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
    use tokio_rustls::rustls::server::ParsedCertificate;
    let certs = CertificateDer::pem_slice_iter(cert_pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "invalid certificate PEM".to_string())?;
    if certs.is_empty() {
        return Err("no certificate".into());
    }
    {
        let leaf = ParsedCertificate::try_from(&certs[0]).map_err(|_| "unsupported certificate".to_string())?;
        let name = ServerName::try_from(hostname).map_err(|_| "invalid hostname".to_string())?;
        verify_server_name(&leaf, &name).map_err(|_| format!("the certificate is not valid for {hostname}"))?;
    }
    let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes()).map_err(|_| "invalid private key PEM".to_string())?;
    CertifiedKey::from_der(certs, key, &crypto::ring::default_provider())
        .map(Arc::new)
        .map_err(|_| "certificate and key do not match or are unsupported".to_string())
}

/// 依 SNI 選憑證：Artifact 專用的網域用它自己的，其他 (含沒有 SNI) 一律用 `web.hostname` 的
#[derive(Debug)]
struct ByName {
    main: Arc<CertifiedKey>,
    artifact: Arc<CertifiedKey>,
}

impl ResolvesServerCert for ByName {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(if hello.server_name() == Some(ARTIFACT_HOST) {
            self.artifact.clone()
        } else {
            self.main.clone()
        })
    }
}

/// init 的 TLS 設定：TLS 1.3、ALPN 只有 `http/1.1` (不提供 HTTP/2)。
pub fn tls_config(init: &Init) -> Result<Arc<ServerConfig>, String> {
    use tokio_rustls::rustls::{crypto, version};
    let certs = ByName {
        main: certified(&init.cert_pem, &init.key_pem, init.hostname.as_str())?,
        artifact: certified(&init.artifact_cert_pem, &init.artifact_key_pem, ARTIFACT_HOST)?,
    };
    let mut cfg = ServerConfig::builder_with_provider(Arc::new(crypto::ring::default_provider()))
        .with_protocol_versions(&[&version::TLS13])
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(certs));
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(cfg))
}

/// 檢查 init：密碼雜湊必須是 argon2id 的 PHC 字串，憑證與私鑰可用
fn configure(init: Init, previous: Option<&Config>) -> Result<Config, String> {
    let hash = PasswordHash::new(&init.password_hash).map_err(|_| "password hash is not a PHC string".to_string())?;
    if hash.algorithm != ARGON2ID_IDENT || hash.salt.is_none() || hash.hash.is_none() {
        return Err("password hash must be argon2id".into());
    }
    if init.port < 1024 {
        return Err("port must be 1024..65535".into());
    }
    if !IDLE_MINUTES.contains(&init.idle_minutes) || !MAX_HOURS.contains(&init.max_hours) {
        return Err("session limits out of range".into());
    }
    let limits = crate::session::Limits {
        idle: Duration::from_secs(u64::from(init.idle_minutes) * 60),
        max_age: Duration::from_secs(u64::from(init.max_hours) * 3600),
    };
    let tls = tls_config(&init)?;
    let credentials = match previous {
        Some(p) if p.user == init.user && p.password_hash == init.password_hash => p.credentials,
        Some(p) => p.credentials + 1,
        None => 1,
    };
    Ok(Config {
        user: init.user,
        password_hash: init.password_hash,
        tls,
        port: init.port,
        hostname: init.hostname,
        limits,
        credentials,
    })
}

impl Core {
    pub fn new(timeout: Duration) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner::default()),
            next_id: AtomicU64::new(1),
            pending_conns: AtomicUsize::new(0),
            slots: Slots::new(),
            host_slots: std::sync::Mutex::default(),
            timeout,
            config: watch::channel(None).0,
            late_write: OnceLock::new(),
        })
    }

    /// core 晚完成的寫入 (HTTP 端已回 504 或已斷線) 由 `f` 更新畫面的資料；只設定一次
    pub fn on_late_write(&self, f: impl Fn(Option<&Name>) + Send + Sync + 'static) {
        let _ = self.late_write.set(Box::new(f));
    }

    /// 目前的設定 (尚未 init 時為 `None`)
    pub fn config(&self) -> Option<Arc<Config>> {
        self.config.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<Option<Arc<Config>>> {
        self.config.subscribe()
    }

    pub async fn connected(&self) -> bool {
        self.inner.lock().await.tx.is_some()
    }

    /// 送出 op 並以 `T` 嚴格解析結果
    pub async fn call<T: DeserializeOwned>(&self, actor: &Username, op: Op) -> Result<T, CallError> {
        self.on(None).call(actor, op).await
    }

    pub async fn call_raw(&self, actor: &Username, op: Op) -> Result<serde_json::Value, CallError> {
        self.call_on(None, actor, op).await
    }

    /// 之後的 op 都送往 `host` (`None` 為這一台)
    pub fn on<'a>(&'a self, host: Option<&'a Name>) -> Target<'a> {
        Target { core: self, host }
    }

    /// 這台主機的名額。沒有在用的主機 (已移除、網址亂填的名稱) 不留著
    fn slots(&self, host: Option<&Name>) -> Result<Slots, CallError> {
        let Some(host) = host else {
            return Ok(self.slots.clone());
        };
        let mut all = self.host_slots.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = all.get(host) {
            return Ok(s.clone());
        }
        if all.len() >= MAX_HOSTS {
            all.retain(|_, s| !s.idle());
            if all.len() >= MAX_HOSTS {
                return Err(CallError::Rejected("too many hosts are in use; try again".into()));
            }
        }
        Ok(all.entry(host.clone()).or_insert_with(Slots::new).clone())
    }

    async fn call_on(&self, host: Option<&Name>, actor: &Username, op: Op) -> Result<serde_json::Value, CallError> {
        // WebUI 自己的事件不送往別台：core 與那一台也各自拒絕。改設定、秘密與金鑰的由那一台決定
        if host.is_some() && op.from_host() == FromHost::WebOnly {
            return Err(CallError::Rejected("not available for another host".into()));
        }
        let slots = self.slots(host)?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        // 白名單的變更要重建 egress 或 Portia (數秒到數十秒)：寫入類等待較久，避免已套用卻回 504、重試又得到「已存在」
        let fetch = op.fetches();
        let slow = fetch || op.slow();
        let writes = op.writes();
        let slow_slots = match op {
            Op::PackagesInfo(_) => &slots.info,
            Op::GitLabItem(ref a) if a.section == Section::Overview => &slots.info,
            _ => &slots.slow,
        }
        .clone();
        let wait = if fetch {
            self.timeout * FETCH_FACTOR
        } else if slow {
            self.timeout * WRITE_FACTOR
        } else {
            self.timeout
        };
        let line = Request {
            id,
            actor: actor.clone(),
            host: host.cloned(),
            op,
        }
        .to_line();
        if line.len() > MAX_LINE {
            return Err(CallError::BadReply);
        }
        // 排隊的時間算在等待時間內
        let deadline = tokio::time::Instant::now() + wait;
        let slow_permit = if slow {
            let Ok(Ok(p)) = tokio::time::timeout_at(deadline, slow_slots.acquire_owned()).await else {
                return Err(CallError::Timeout);
            };
            Some(p)
        } else {
            None
        };
        let Ok(Ok(permit)) = tokio::time::timeout_at(deadline, slots.all.clone().acquire_owned()).await else {
            return Err(CallError::Timeout);
        };
        let (otx, orx) = oneshot::channel();
        let tx = {
            let mut g = self.inner.lock().await;
            let Some((_, tx)) = &g.tx else {
                return Err(CallError::NotConnected);
            };
            let tx = tx.clone();
            let waiter = Waiter {
                reply: otx,
                writes,
                host: host.cloned(),
                _permit: permit,
                _slow: slow_permit,
            };
            g.pending.insert(id, waiter);
            tx
        };
        if tx.send(line).await.is_err() {
            self.inner.lock().await.pending.remove(&id);
            return Err(CallError::NotConnected);
        }
        match tokio::time::timeout_at(deadline, orx).await {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(e))) => Err(CallError::Rejected(e)),
            Ok(Err(_)) => Err(CallError::Disconnected),
            // 不移除 pending：core 還在處理，名額等它回覆 (或通道中斷) 才釋放
            Err(_) => Err(CallError::Timeout),
        }
    }

    /// 服務一條控制連線直到結束。回傳是否成為通道。
    pub async fn attach<R, W>(self: &Arc<Self>, reader: R, mut writer: W) -> bool
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        if self.connected().await {
            return false;
        }
        if self.pending_conns.fetch_add(1, Ordering::SeqCst) >= MAX_PENDING {
            self.pending_conns.fetch_sub(1, Ordering::SeqCst);
            return false;
        }
        let mut reader = BufReader::new(reader);
        let first = tokio::time::timeout(INIT_TIMEOUT, read_line(&mut reader, MAX_LINE)).await;
        self.pending_conns.fetch_sub(1, Ordering::SeqCst);
        let Ok(Ok(Some(first))) = first else {
            return false;
        };
        let init = match serde_json::from_str::<InitLine>(&first) {
            Ok(l) => l.init,
            Err(_) => {
                eprintln!("titania: control: the first line is not a valid init");
                return false;
            }
        };

        let (tx, mut rx) = mpsc::channel::<String>(64);
        let generation = {
            let mut g = self.inner.lock().await;
            if g.tx.is_some() {
                return false;
            }
            let previous = self.config();
            let cfg = match configure(init, previous.as_deref()) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("titania: control: invalid init: {e}");
                    return false;
                }
            };
            self.config.send_replace(Some(Arc::new(cfg)));
            g.generation += 1;
            let n = g.generation;
            g.tx = Some((n, tx));
            n
        };
        eprintln!("titania: control: core connected");
        let write = tokio::spawn(async move {
            while let Some(line) = rx.recv().await {
                if writer.write_all(line.as_bytes()).await.is_err()
                    || writer.write_all(b"\n").await.is_err()
                    || writer.flush().await.is_err()
                {
                    break;
                }
            }
        });
        while let Ok(Some(line)) = read_line(&mut reader, MAX_LINE).await {
            let Ok(reply) = serde_json::from_str::<Reply>(&line) else {
                eprintln!("titania: control: malformed reply; closing the channel");
                break;
            };
            let value = match (reply.ok, reply.result, reply.error) {
                (true, result, None) => Ok(result.unwrap_or(serde_json::Value::Null)),
                (false, None, Some(e)) => Err(e),
                _ => {
                    eprintln!("titania: control: inconsistent reply; closing the channel");
                    break;
                }
            };
            // 名額 (permit) 在這個區塊結束時釋放
            let waiter = self.inner.lock().await.pending.remove(&reply.id);
            if let Some(w) = waiter
                && w.reply.send(value).is_err()
                && w.writes
                && let Some(f) = self.late_write.get()
            {
                f(w.host.as_ref());
            }
        }
        write.abort();
        let mut g = self.inner.lock().await;
        if g.tx.as_ref().is_some_and(|(n, _)| *n == generation) {
            g.tx = None;
            // 等待中的請求立即失敗
            g.pending.clear();
        }
        eprintln!("titania: control: core disconnected");
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uran_web_proto::wire::Empty;

    #[tokio::test]
    async fn line_limit_is_exact() {
        async fn read(input: &[u8], limit: usize) -> std::io::Result<Option<String>> {
            read_line(&mut BufReader::new(input), limit).await
        }
        assert_eq!(read(b"", 4).await.unwrap(), None);
        assert_eq!(read(b"abcd\n", 4).await.unwrap().as_deref(), Some("abcd"));
        assert!(read(b"abcde\n", 4).await.is_err());
        assert!(read(&[0xff, b'\n'], 4).await.is_err());
        let at = [vec![b'a'; MAX_LINE], vec![b'\n']].concat();
        assert_eq!(read(&at, MAX_LINE).await.unwrap().unwrap().len(), MAX_LINE);
        let over = [vec![b'a'; MAX_LINE + 1], vec![b'\n']].concat();
        assert!(read(&over, MAX_LINE).await.is_err());
    }

    #[tokio::test]
    async fn not_connected_fails_fast() {
        let core = Core::new(Duration::from_secs(5));
        let user = Username::parse("uran").unwrap();
        assert_eq!(
            core.call_raw(&user, Op::Status(Empty {})).await,
            Err(CallError::NotConnected)
        );
    }

    #[tokio::test]
    async fn non_init_first_line_is_refused() {
        let core = Core::new(Duration::from_secs(5));
        for first in [
            &b"{\"id\":1,\"ok\":true}\n"[..],
            b"{\"init\":{\"user\":\"uran\"}}\n",
            b"garbage\n",
            b"",
        ] {
            let (w, _r) = tokio::io::duplex(64);
            assert!(!core.attach(first, w).await);
            assert!(!core.connected().await);
            assert!(core.config().is_none());
        }
    }

    #[test]
    fn init_requires_argon2id_and_valid_tls() {
        let init = |hash: &str, cert: &str| Init {
            user: Username::parse("uran").unwrap(),
            password_hash: hash.into(),
            cert_pem: cert.into(),
            key_pem: "-----BEGIN PRIVATE KEY-----\n-----END PRIVATE KEY-----\n".into(),
            artifact_cert_pem: cert.into(),
            artifact_key_pem: String::new(),
            port: 1781,
            hostname: WebHost::parse("localhost").unwrap(),
            idle_minutes: 30,
            max_hours: 12,
        };
        for hash in [
            "",
            "plain",
            "$argon2i$v=19$m=8,t=1,p=1$c2FsdHNhbHQ$aGFzaGhhc2hoYXNoaGFzaA",
            "$argon2id$v=19$m=8,t=1,p=1",
        ] {
            let e = configure(init(hash, ""), None).err().unwrap();
            assert!(e.contains("hash"), "{hash}: {e}");
        }
        let ok_hash = "$argon2id$v=19$m=8,t=1,p=1$c2FsdHNhbHQ$aGFzaGhhc2hoYXNoaGFzaA";
        assert!(configure(init(ok_hash, "not pem"), None).is_err());
        // session 的時間超出範圍：在檢查憑證之前拒絕
        for (idle, max) in [(4, 12), (481, 12), (30, 0), (30, 73), (0, 0)] {
            let mut i = init(ok_hash, "not pem");
            (i.idle_minutes, i.max_hours) = (idle, max);
            assert_eq!(
                configure(i, None).err().unwrap(),
                "session limits out of range",
                "{idle} {max}"
            );
        }
    }

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(name),
        )
        .unwrap()
    }

    #[test]
    fn tls_requires_the_hostname_in_san_and_a_matching_key() {
        let (lc, lk) = (fixture("localhost.pem"), fixture("localhost.key"));
        let (cc, ck) = (fixture("custom.pem"), fixture("custom.key"));
        assert!(certified(&lc, &lk, "localhost").is_ok());
        assert!(certified(&cc, &ck, "uran.home.test").is_ok());
        // 名稱不符 (含子網域、上層網域、相近名稱)
        for (cert, key, h) in [
            (&lc, &lk, "uran.home.test"),
            (&cc, &ck, "localhost"),
            (&cc, &ck, "x.uran.home.test"),
            (&cc, &ck, "home.test"),
            (&cc, &ck, "uran.home.test.evil"),
            (&cc, &ck, "uran-home.test"),
        ] {
            let e = certified(cert, key, h).err().unwrap();
            assert!(e.contains("not valid for"), "{h}: {e}");
        }
        // 私鑰與憑證不配對
        for (cert, key, h) in [(&cc, &lk, "uran.home.test"), (&lc, &ck, "localhost")] {
            let e = certified(cert, key, h).err().unwrap();
            assert!(e.contains("do not match"), "{h}: {e}");
        }
    }
}

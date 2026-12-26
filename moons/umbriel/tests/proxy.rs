//! 啟動真的 `server::run`，以假的 core (unix socket) 與假的 dev server 測試：轉送、改寫、WebSocket 與繞過案例。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::OwnedWriteHalf;
use tokio::sync::Notify;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName};
use tokio_rustls::rustls::{ClientConfig, RootCertStore, crypto, version};
use umbriel::{CONTROL_SOCKET, TLS_SOCKET, UPSTREAM_SOCKET};

fn fixture(name: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name);
    std::fs::read_to_string(p).unwrap()
}

fn init(routes: Value) -> Value {
    json!({"init": {"cert_pem": fixture("dev.pem"), "key_pem": fixture("dev.key"), "port": 1782, "routes": routes}})
}

fn routes() -> Value {
    json!({"app": {"environment": "web", "port": 5173}, "api": {"environment": "web", "port": 9}})
}

/// 執行中的 umbriel 與假的 core
struct Rig {
    dir: PathBuf,
    /// 開過幾條到 dev server 的連線
    opened: Arc<AtomicUsize>,
    /// dev server 收到的請求 header
    seen: Arc<Mutex<Vec<String>>>,
    /// 放行 `/stream` 的後半
    go: Arc<Notify>,
    _tmp: tempfile::TempDir,
}

impl Rig {
    async fn start() -> Rig {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("u");
        let at = dir.clone();
        tokio::spawn(async move { umbriel::server::run(&at, std::future::pending()).await });
        for _ in 0..200 {
            if dir.join(CONTROL_SOCKET).exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Rig {
            dir,
            opened: Arc::default(),
            seen: Arc::default(),
            go: Arc::default(),
            _tmp: tmp,
        }
    }

    /// 接上控制通道；`app` 接到假的 dev server，其他名稱回報沒有程式在聽。丟掉回傳值就斷線
    async fn core(&self, init: &Value) -> Core {
        let s = UnixStream::connect(self.dir.join(CONTROL_SOCKET)).await.unwrap();
        let (r, mut w) = s.into_split();
        w.write_all(format!("{init}\n").as_bytes()).await.unwrap();
        let w = Arc::new(tokio::sync::Mutex::new(w));
        let (dir, opened, seen, go) = (
            self.dir.clone(),
            self.opened.clone(),
            self.seen.clone(),
            self.go.clone(),
        );
        let writer = w.clone();
        let task = tokio::spawn(async move {
            let mut lines = BufReader::new(r).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                let v: Value = serde_json::from_str(&l).unwrap();
                let id = v["open"]["id"].as_u64().unwrap();
                opened.fetch_add(1, Ordering::SeqCst);
                if v["open"]["name"] != "app" {
                    let failed = json!({"failed": {"id": id, "reason": "refused"}});
                    writer
                        .lock()
                        .await
                        .write_all(format!("{failed}\n").as_bytes())
                        .await
                        .unwrap();
                    continue;
                }
                let mut s = UnixStream::connect(dir.join(UPSTREAM_SOCKET)).await.unwrap();
                s.write_all(&id.to_be_bytes()).await.unwrap();
                tokio::spawn(dev_server(s, seen.clone(), go.clone()));
            }
        });
        // umbriel 收到 init 後才接受 TLS
        for _ in 0..200 {
            if connect(&self.dir, client()).await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Core { w, task }
    }

    async fn tls(&self) -> TlsStream<UnixStream> {
        connect(&self.dir, client()).await.unwrap()
    }

    /// 一條新連線送出 `raw`，讀到關閉或 5 秒
    async fn raw(&self, raw: &str) -> String {
        let mut s = self.tls().await;
        s.write_all(raw.as_bytes()).await.unwrap();
        let mut out = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut out)).await;
        String::from_utf8_lossy(&out).into_owned()
    }

    async fn get(&self, host: &str, path: &str) -> String {
        self.raw(&format!(
            "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
        ))
        .await
    }

    fn opened(&self) -> usize {
        self.opened.load(Ordering::SeqCst)
    }

    fn last(&self) -> String {
        self.seen.lock().unwrap().last().cloned().unwrap_or_default()
    }
}

struct Core {
    w: Arc<tokio::sync::Mutex<OwnedWriteHalf>>,
    task: tokio::task::JoinHandle<()>,
}

impl Core {
    async fn send(&self, line: &str) {
        self.w
            .lock()
            .await
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    async fn hang_up(self) {
        self.task.abort();
        let _ = self.task.await;
        drop(self.w);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn client() -> ClientConfig {
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from_pem_slice(fixture("ca.pem").as_bytes()).unwrap())
        .unwrap();
    ClientConfig::builder_with_provider(Arc::new(crypto::ring::default_provider()))
        .with_protocol_versions(&[&version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth()
}

async fn connect(dir: &Path, cfg: ClientConfig) -> std::io::Result<TlsStream<UnixStream>> {
    let s = UnixStream::connect(dir.join(TLS_SOCKET)).await?;
    TlsConnector::from(Arc::new(cfg))
        .connect(ServerName::try_from("app.localhost").unwrap(), s)
        .await
}

/// 讀到空行 (HTTP 的 header)；對方關閉時為 `None`
async fn head(s: &mut (impl AsyncRead + Unpin)) -> Option<String> {
    let mut out = Vec::new();
    while !out.ends_with(b"\r\n\r\n") {
        out.push(s.read_u8().await.ok()?);
    }
    Some(String::from_utf8(out).unwrap())
}

/// 依路徑回應的 dev server
async fn dev_server(mut s: impl AsyncRead + AsyncWrite + Unpin, seen: Arc<Mutex<Vec<String>>>, go: Arc<Notify>) {
    while let Some(h) = head(&mut s).await {
        seen.lock().unwrap().push(h.clone());
        let path = h.split(' ').nth(1).unwrap().to_string();
        match path.as_str() {
            "/ws" => {
                s.write_all(
                    b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: x\r\n\r\n",
                )
                .await
                .unwrap();
                let mut buf = [0u8; 1024];
                while let Ok(n @ 1..) = s.read(&mut buf).await {
                    s.write_all(&buf[..n]).await.unwrap();
                }
                return;
            }
            "/stream" => {
                s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nfirst\r\n")
                    .await
                    .unwrap();
                go.notified().await;
                s.write_all(b"6\r\nsecond\r\n0\r\n\r\n").await.unwrap();
            }
            "/dies" => return,
            _ => s
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nSet-Cookie: a=1; Secure\r\n\r\nhello")
                .await
                .unwrap(),
        }
    }
}

#[tokio::test]
async fn requests_reach_the_dev_server_as_https() {
    let rig = Rig::start().await;
    let _core = rig.core(&init(routes())).await;
    let res = rig
        .raw(
            "GET /a?b=1 HTTP/1.1\r\nHost: app.localhost:1782\r\nCookie: k=v\r\nX-Forwarded-Proto: http\r\n\
             X-Forwarded-Host: evil.example\r\nX-Forwarded-For: 10.0.0.1\r\nForwarded: for=10.0.0.1\r\n\
             Keep-Alive: 1\r\nX-Hop: 1\r\nConnection: close, x-hop, host\r\n\r\n",
        )
        .await;
    assert!(res.starts_with("HTTP/1.1 200 OK"), "{res}");
    assert!(res.to_lowercase().contains("set-cookie: a=1; secure") && res.ends_with("hello"));
    let seen = rig.last().to_lowercase();
    assert!(seen.starts_with("get /a?b=1 http/1.1\r\n"), "{seen}");
    for want in [
        "\r\nhost: app.localhost:1782\r\n",
        "\r\ncookie: k=v\r\n",
        "\r\nx-forwarded-proto: https\r\n",
        "\r\nx-forwarded-host: app.localhost:1782\r\n",
    ] {
        assert_eq!(seen.matches(want).count(), 1, "{want:?} in {seen}");
    }
    for bad in ["evil", "10.0.0.1", "x-hop", "keep-alive", "\r\nforwarded:"] {
        assert!(!seen.contains(bad), "{bad:?} in {seen}");
    }
}

/// Host 與請求形式的繞過：都不會連到容器
#[tokio::test]
async fn other_hosts_and_proxy_requests_never_reach_a_container() {
    let rig = Rig::start().await;
    let _core = rig.core(&init(routes())).await;
    for host in [
        "APP.localhost:1782",
        "app.localhost",
        "app.localhost.:1782",
        "app.localhost:1781",
        "x.app.localhost:1782",
        "localhost:1782",
        "127.0.0.1:1782",
        "evil.example",
        "app.localhost:1782.evil.example",
        "evil@app.localhost:1782",
        "app.localhost:1782, evil.example",
        "other.localhost:1782",
        "",
    ] {
        let res = rig.get(host, "/").await;
        assert!(
            res.starts_with("HTTP/1.1 421") || res.starts_with("HTTP/1.1 400"),
            "{host:?}: {res}"
        );
        assert!(
            host.is_empty() || !res.contains(host),
            "the page does not repeat the host"
        );
    }
    let ok = "Host: app.localhost:1782\r\nConnection: close\r\n";
    for raw in [
        "GET / HTTP/1.1\r\nConnection: close\r\n\r\n".to_string(),
        format!("GET / HTTP/1.1\r\nHost: evil.example\r\n{ok}\r\n"),
        format!("GET / HTTP/1.1\r\n{ok}Host: evil.example\r\n\r\n"),
        format!("GET http://169.254.169.254/ HTTP/1.1\r\n{ok}\r\n"),
        format!("GET https://app.localhost:1782/ HTTP/1.1\r\n{ok}\r\n"),
        format!("CONNECT app.localhost:1782 HTTP/1.1\r\n{ok}\r\n"),
        format!("CONNECT 127.0.0.1:22 HTTP/1.1\r\n{ok}\r\n"),
        format!("GET / HTTP/1.0\r\n{ok}\r\n"),
        format!("GET / HTTP/1.1\r\n{ok}X: a\nb\r\nX : 1\r\n\r\n"),
        format!("GET / HTTP/1.1\r\n{ok}X: {}\r\n\r\n", "a".repeat(200_000)),
    ] {
        let res = rig.raw(&raw).await;
        assert!(
            res.is_empty() || res.starts_with("HTTP/1.1 4") || res.starts_with("HTTP/1.0 4"),
            "{:?}: {res}",
            raw.chars().take(120).collect::<String>()
        );
    }
    assert_eq!(rig.opened(), 0);
}

/// 長度有兩種說法的請求 (request smuggling)：dev server 只看到一種，後面的內容不會變成另一個請求
#[tokio::test]
async fn ambiguous_lengths_are_not_passed_on() {
    let rig = Rig::start().await;
    let _core = rig.core(&init(routes())).await;
    for headers in [
        "Content-Length: 4\r\nTransfer-Encoding: chunked\r\n",
        "Transfer-Encoding: chunked\r\nContent-Length: 4\r\n",
        "Content-Length: 4\r\nContent-Length: 40\r\n",
        "Content-Length: +4\r\n",
        "Transfer-Encoding: xchunked\r\n",
    ] {
        let before = rig.seen.lock().unwrap().len();
        rig.raw(&format!(
            "POST /p HTTP/1.1\r\nHost: app.localhost:1782\r\nConnection: close\r\n{headers}\r\n\
             0\r\n\r\nGET /smuggled HTTP/1.1\r\nHost: app.localhost:1782\r\n\r\n"
        ))
        .await;
        let seen = rig.seen.lock().unwrap();
        for h in &seen[before..] {
            assert!(!h.contains("smuggled"), "{headers:?}: {h}");
            let h = h.to_lowercase();
            let both = h.contains("content-length") && h.contains("transfer-encoding");
            assert!(!both && h.matches("content-length").count() <= 1, "{headers:?}: {h}");
        }
    }
}

#[tokio::test]
async fn connections_are_reused_and_responses_are_streamed() {
    let rig = Rig::start().await;
    let core = rig.core(&init(routes())).await;
    let mut s = rig.tls().await;
    for _ in 0..3 {
        s.write_all(b"GET / HTTP/1.1\r\nHost: app.localhost:1782\r\n\r\n")
            .await
            .unwrap();
        assert!(head(&mut s).await.unwrap().starts_with("HTTP/1.1 200"));
        let mut body = [0u8; 5];
        s.read_exact(&mut body).await.unwrap();
        assert_eq!(&body, b"hello");
        // 連線放回去不是同步的
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(rig.opened(), 1);
    // 前半先送到，後半等放行 (SSE、串流的 SSR)
    s.write_all(b"GET /stream HTTP/1.1\r\nHost: app.localhost:1782\r\n\r\n")
        .await
        .unwrap();
    head(&mut s).await.unwrap();
    let mut first = [0u8; 10];
    tokio::time::timeout(Duration::from_secs(5), s.read_exact(&mut first))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&first, b"5\r\nfirst\r\n");
    rig.go.notify_one();
    let mut rest = [0u8; 16];
    s.read_exact(&mut rest).await.unwrap();
    assert!(rest.starts_with(b"6\r\nsecond\r\n"));
    // 名稱改指到別的 port：不沿用舊的連線
    let before = rig.opened();
    core.send(&init(json!({"app": {"environment": "web", "port": 3000}})).to_string())
        .await;
    assert!(rig.get("app.localhost:1782", "/").await.ends_with("hello"));
    assert_eq!(rig.opened(), before + 1);
}

#[tokio::test]
async fn websockets_are_relayed_and_other_upgrades_are_not() {
    let rig = Rig::start().await;
    let _core = rig.core(&init(routes())).await;
    let mut s = rig.tls().await;
    s.write_all(
        b"GET /ws HTTP/1.1\r\nHost: app.localhost:1782\r\nConnection: keep-alive, Upgrade\r\nUpgrade: websocket\r\n\
          Sec-WebSocket-Key: k\r\nSec-WebSocket-Protocol: vite-hmr\r\n\r\n",
    )
    .await
    .unwrap();
    let h = head(&mut s).await.unwrap().to_lowercase();
    assert!(
        h.starts_with("http/1.1 101") && h.contains("sec-websocket-accept: x"),
        "{h}"
    );
    for i in 0..3u8 {
        s.write_all(&[i; 100]).await.unwrap();
        let mut b = [9u8; 100];
        s.read_exact(&mut b).await.unwrap();
        assert_eq!(b, [i; 100]);
    }
    let seen = rig.last().to_lowercase();
    assert!(seen.contains("sec-websocket-protocol: vite-hmr") && seen.contains("upgrade: websocket"));
    // h2c：不轉送升級的要求
    let res = rig
        .raw("GET / HTTP/1.1\r\nHost: app.localhost:1782\r\nConnection: close, Upgrade, HTTP2-Settings\r\nUpgrade: h2c\r\nHTTP2-Settings: AA\r\n\r\n")
        .await;
    assert!(res.starts_with("HTTP/1.1 200"), "{res}");
    let seen = rig.last().to_lowercase();
    assert!(!seen.contains("h2c") && !seen.contains("http2-settings"), "{seen}");
    // 沒要求升級，dev server 卻回 101
    assert!(rig.get("app.localhost:1782", "/ws").await.starts_with("HTTP/1.1 502"));
}

#[tokio::test]
async fn failures_show_why() {
    let rig = Rig::start().await;
    let core = rig.core(&init(routes())).await;
    let res = rig.get("api.localhost:1782", "/").await;
    assert!(
        res.starts_with("HTTP/1.1 502") && res.contains("容器的 port 9 沒有程式在聽"),
        "{res}"
    );
    let res = rig.get("app.localhost:1782", "/dies").await;
    assert!(res.starts_with("HTTP/1.1 502") && res.contains("沒有回應"), "{res}");
    // 停止轉送：名稱不再接受，已建立的 TLS 連線也一樣
    let mut open = rig.tls().await;
    core.send(&init(json!({"api": {"environment": "web", "port": 9}})).to_string())
        .await;
    open.write_all(b"GET / HTTP/1.1\r\nHost: app.localhost:1782\r\n\r\n")
        .await
        .unwrap();
    assert!(head(&mut open).await.unwrap().starts_with("HTTP/1.1 421"));
    // core 斷線：開不了新的連線
    core.hang_up().await;
    assert!(rig.get("api.localhost:1782", "/").await.starts_with("HTTP/1.1 504"));
    // 重新連上後恢復
    let _core = rig.core(&init(routes())).await;
    assert!(rig.get("app.localhost:1782", "/").await.ends_with("hello"));
}

/// 控制通道：不合格的 init 都不接受，TLS 端維持關閉
#[tokio::test]
async fn invalid_control_lines_are_refused() {
    let rig = Rig::start().await;
    let route = json!({"environment": "web", "port": 5173});
    let with = |k: &str, v: Value| {
        let mut i = init(routes());
        i["init"][k] = v;
        i.to_string()
    };
    for bad in [
        String::new(),
        "{}".into(),
        "init".into(),
        json!({"failed": {"id": 1, "reason": "refused"}}).to_string(),
        with("extra", json!(1)),
        with("port", json!(80)),
        with("key_pem", json!("x")),
        with("cert_pem", json!("")),
        with("routes", json!({"App": route})),
        with("routes", json!({"a.b": route})),
        with("routes", json!({"xn--a": route})),
        // 憑證沒有涵蓋的名稱
        with("routes", json!({"other": route})),
        with(
            "routes",
            json!({"app": {"environment": "web", "port": 5173, "host": "10.0.0.1"}}),
        ),
        with(
            "cert_pem",
            json!(format!("{}{}", fixture("dev.pem"), "\n".repeat(300_000))),
        ),
    ] {
        let mut s = UnixStream::connect(rig.dir.join(CONTROL_SOCKET)).await.unwrap();
        let _ = s.write_all(format!("{bad}\n").as_bytes()).await;
        let mut out = Vec::new();
        let closed = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut out)).await;
        assert!(closed.is_ok() && out.is_empty(), "{}", &bad[..bad.len().min(80)]);
        assert!(connect(&rig.dir, client()).await.is_err());
    }
}

/// ALPN 只有 HTTP/1.1；第二條控制通道、不是在等的 attach 都關閉，不影響執行中的
#[tokio::test]
async fn extra_connections_do_not_take_over() {
    let rig = Rig::start().await;
    let _core = rig.core(&init(routes())).await;
    let mut h2 = client();
    h2.alpn_protocols = vec![b"h2".to_vec()];
    assert!(connect(&rig.dir, h2).await.is_err());
    let mut other = UnixStream::connect(rig.dir.join(CONTROL_SOCKET)).await.unwrap();
    other
        .write_all(format!("{}\n", init(json!({}))).as_bytes())
        .await
        .unwrap();
    let mut out = Vec::new();
    other.read_to_end(&mut out).await.unwrap();
    for id in [0u64, 1, 2, u64::MAX] {
        let mut s = UnixStream::connect(rig.dir.join(UPSTREAM_SOCKET)).await.unwrap();
        s.write_all(&id.to_be_bytes()).await.unwrap();
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\n\r\nfake").await;
        let _ = s.read_to_end(&mut out).await;
    }
    assert!(out.is_empty());
    assert!(rig.get("app.localhost:1782", "/").await.ends_with("hello"));
}

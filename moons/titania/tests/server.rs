//! 端到端：在測試中啟動 `serve` (tempfile 的 socket、自簽憑證、測試用的前端檔案)，
//! 以假的 core 回覆 op，用 TLS client 送出原始 HTTP/1.1 請求 (可以送出瀏覽器不會送的變形 header)。

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use argon2::{Algorithm, Argon2, Params, PasswordHasher, Version};
use axum::http::Method;
use serde_json::{Value, json};
use titania::routes::{self, FIXED, WITH_ID};
use titania::server::{Options, run};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpStream, UnixStream};
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName};
use tokio_rustls::rustls::{ClientConfig, RootCertStore, crypto};

const PORT: u16 = 1781;
/// 自訂網域 (`web.hostname`) 的測試名稱；憑證為 `tests/fixtures/custom.pem`
const ARTIFACT_HOST: &str = "uran-artifact.localhost";
const CUSTOM_HOST: &str = "uran.home.test";
const USER: &str = "uran";
const PASSWORD: &str = "correct horse battery";
/// 獨立驗算：`openssl dgst -sha384 -binary tests/fixtures/web/assets/index-test.js | base64`
const JS_SRI: &str = "sha384-917n860ZS7KAJS85UXa1IKEbOPGK6HqaRezqTFZ/wqjrGN5g0GbZfIuG/q3kZI+B";
const CSS_SRI: &str = "sha384-IBXuE+SKr6nOANxq1LIznMbjQUHDJ3PY6mUpF3ZQCTz1+rK8Fip9GAGqRq59yH3C";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn password_hash() -> String {
    // 測試用的小參數 (正式的雜湊由 core 以 m=19456,t=2,p=1 產生；驗證時使用雜湊內的參數)
    let a = Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::new(8, 1, 1, None).unwrap());
    a.hash_password_with_salt(PASSWORD.as_bytes(), b"titania-test-salt")
        .unwrap()
        .to_string()
}

fn init_line(port: u16) -> String {
    json!({"init": {
        "user": USER,
        "password_hash": password_hash(),
        "cert_pem": std::fs::read_to_string(fixture("localhost.pem")).unwrap(),
        "key_pem": std::fs::read_to_string(fixture("localhost.key")).unwrap(),
        "artifact_cert_pem": std::fs::read_to_string(fixture("artifact.pem")).unwrap(),
        "artifact_key_pem": std::fs::read_to_string(fixture("artifact.key")).unwrap(),
        "port": port,
        // fixture 的憑證只涵蓋 localhost (預設是 uran.localhost)
        "hostname": "localhost",
    }})
    .to_string()
}

type Answer = Arc<dyn Fn(&Value) -> Option<Value> + Send + Sync>;

/// 假的 core：送 init，之後讀請求、記錄、以 `answer` 回覆 (`None` 表示不回覆)
struct FakeCore {
    seen: Arc<Mutex<Vec<Value>>>,
    /// WebUI 自身的事件 (登入、登出、查看)：titania 自動送出，與使用者的操作分開記錄
    events: Arc<Mutex<Vec<Value>>>,
    task: tokio::task::JoinHandle<()>,
}

impl FakeCore {
    async fn connect(socket: &Path, init: String, answer: Answer) -> FakeCore {
        let stream = UnixStream::connect(socket).await.unwrap();
        let (r, mut w) = stream.into_split();
        w.write_all(init.as_bytes()).await.unwrap();
        w.write_all(b"\n").await.unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        let events = Arc::new(Mutex::new(Vec::new()));
        let events2 = events.clone();
        let task = tokio::spawn(async move {
            let mut lines = BufReader::new(r).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let req: Value = serde_json::from_str(&line).unwrap();
                let event = matches!(
                    req["op"].as_str(),
                    Some("session.login" | "session.logout" | "web.view" | "web.suppressed")
                );
                if event { &events2 } else { &seen2 }.lock().unwrap().push(req.clone());
                if let Some(reply) = answer(&req) {
                    w.write_all(reply.to_string().as_bytes()).await.unwrap();
                    w.write_all(b"\n").await.unwrap();
                }
            }
        });
        FakeCore { seen, events, task }
    }

    fn ops(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .map(|v| v["op"].as_str().unwrap().to_string())
            .collect()
    }

    fn last(&self) -> Value {
        self.seen.lock().unwrap().last().cloned().unwrap()
    }

    /// WebUI 自身的事件 (送出是非同步的：等一下再讀)
    async fn events(&self) -> Vec<Value> {
        tokio::time::sleep(Duration::from_millis(100)).await;
        self.events.lock().unwrap().clone()
    }
}

fn reply_ok(req: &Value, result: Value) -> Option<Value> {
    Some(json!({"id": req["id"], "ok": true, "result": result}))
}

fn default_answer() -> Answer {
    Arc::new(|req: &Value| {
        let r = match req["op"].as_str()? {
            "status" => json!({
                "services": [{"name": "egress", "state": "running"}],
                "tasks": {"queued": 2, "claimed": 1, "done_today": 3, "failed_today": 0},
                "approvals_pending": 1
            }),
            "approvals.list" => json!([{
                "id": 4, "action": "push", "agent": "main", "task_id": 7, "summary": "push to main",
                "status": "pending", "created": "2026-12-02T00:00:00Z", "expires": "2026-12-02T01:00:00Z"
            }]),
            "agents.list" => json!([{"name": "main", "state": "working", "task_id": 7, "task_title": "修 bug"}]),
            "audit.query" => {
                let entries: Vec<Value> = (0..15)
                    .map(|i| json!({"ts": format!("2026-12-02T00:00:{i:02}Z"), "event": "settings_changed", "summary": "via=web"}))
                    .collect();
                json!({"entries": entries, "total": 15})
            }
            "tasks.list" => json!([{
                "id": 7, "title": "修 bug", "body": "", "status": "claimed", "source": "web", "agent": "main",
                "untrusted": false, "created": "2026-12-02T00:00:00Z", "updated": "2026-12-02T00:00:00Z"
            }]),
            "tasks.add" => json!({"id": 8}),
            "gitlab.list" => json!({"items": [], "page": 1, "next_page": null}),
            "gitlab.item" if req["args"]["section"] == "labels" => {
                json!({"items": [], "more": false, "path": "team/api"})
            }
            "gitlab.item" if req["args"]["section"] == "uran" => {
                json!({"tasks": [], "approvals": [], "chats": ["0f8fad5b-d9cb-469f-a165-70867728950e"]})
            }
            "gitlab.item" => json!({"items": [], "page": 1, "next_page": null, "path": "team/api", "html": "<b>x</b>"}),
            "gitlab.milestones" if req["args"]["project"] == 8 => {
                json!({"items": [{"id": 1, "title": "x", "group": false, "description": "<b>"}], "more": false, "project_id": 8, "path": "team/api"})
            }
            "gitlab.milestones" => {
                json!({"items": [{"id": 501, "title": "v1.0", "group": true}], "more": false, "project_id": 7, "path": "team/api"})
            }
            "gitlab.mine" | "gitlab.watch_list" => json!({"items": []}),
            "gitlab.update" => json!({"ok": true}),
            "network.allow" | "network.remove" | "packages.allow" | "packages.remove" => json!({"applied": true}),
            // 錯誤訊息含控制字元與 bidi：titania 換成可見的 �
            "tasks.cancel" => {
                return Some(json!({"id": req["id"], "ok": false, "error": "not queued\u{1b}[31m\u{202e}"}));
            }
            // 結構不符的結果：titania 回 502，不轉送
            "network.list" => json!([{"domain": "pypi.org", "include_subdomains": false, "secret": "x"}]),
            "packages.list" => json!([{"ecosystem": "npm", "name": "react"}]),
            "secrets.status" => json!([{"name": "github", "set": true, "updated": null}]),
            "access.get" => {
                json!({"home": null, "web_cert_custom": false, "web_cert_until_ms": null, "hosts": [], "incoming": true, "computers": [], "follows": null})
            }
            "version" => json!({
                "uran": "0.1.0", "claude_code": "2.1.335",
                "agent_image_built_ms": 1764633600000_i64, "agent_image_stale_days": 9,
                "claude_code_update": "2.1.353", "claude_code_pending": null, "uran_update": null,
                "uran_homebrew": false, "updates_checked_ms": 1764633600000_i64,
                "claude_code_updating": false, "claude_code_update_error": null
            }),
            "config.get" => json!({"entries": [
                {"key": "engine", "value": "auto", "writable": true, "pending": false},
                {"key": "workspace", "value": "/home/u/uran-workspace", "writable": true, "pending": true},
                {"key": "web.port", "value": 8443, "writable": false, "pending": false},
                {"key": "gitlab.trusted_users", "value": ["alice"], "writable": true, "pending": false},
                {"key": "gitlab.mr.trusted_users", "value": null, "writable": true, "pending": false}
            ]}),
            // titania 以固定結構重新序列化 (多的欄位 → 502)
            "config.set" => json!({"saved": 1, "proposed": 1}),
            // 不回覆 (逾時)
            "approvals.decide" => return None,
            _ => json!({}),
        };
        reply_ok(req, r)
    })
}

struct Harness {
    addr: SocketAddr,
    socket: PathBuf,
    core: FakeCore,
    _dir: tempfile::TempDir,
}

async fn start_with(answer: Answer) -> Harness {
    let (dir, socket, rx) = launch().await;
    let core = FakeCore::connect(&socket, init_line(PORT), answer).await;
    let addr = tokio::time::timeout(Duration::from_secs(5), rx).await.unwrap().unwrap();
    Harness {
        addr,
        socket,
        core,
        _dir: dir,
    }
}

/// 啟動 serve，等控制 socket 出現 (core 尚未連上)
async fn launch() -> (tempfile::TempDir, PathBuf, tokio::sync::oneshot::Receiver<SocketAddr>) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("run/control.sock");
    let opts = Options {
        socket: socket.clone(),
        web: fixture("web"),
        listen: "127.0.0.1:0".into(),
        core_timeout: Duration::from_millis(800),
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move { run(opts, Some(tx), std::future::pending()).await.unwrap() });
    for _ in 0..200 {
        if socket.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    (dir, socket, rx)
}

async fn start() -> Harness {
    start_with(default_answer()).await
}

fn tls(alpn: &[&[u8]]) -> TlsConnector {
    let mut roots = RootCertStore::empty();
    // custom.pem：自訂網域的自簽憑證 (使用者自備憑證的情境)
    for f in ["ca.pem", "custom.pem", "artifact.pem"] {
        for c in CertificateDer::pem_file_iter(fixture(f)).unwrap() {
            roots.add(c.unwrap()).unwrap();
        }
    }
    let mut cfg = ClientConfig::builder_with_provider(Arc::new(crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    cfg.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    TlsConnector::from(Arc::new(cfg))
}

#[derive(Debug)]
struct Resp {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Resp {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| panic!("not JSON: {}", self.body))
    }
}

/// 送出原始請求 (一條連線一個請求) 並解析回應
async fn raw(addr: SocketAddr, request: &[u8]) -> Resp {
    let tcp = TcpStream::connect(addr).await.unwrap();
    // 自訂網域的測試：SNI 與憑證驗證用 Host 指定的名稱
    let names = [CUSTOM_HOST, ARTIFACT_HOST];
    let sni = names
        .into_iter()
        .find(|n| request.windows(n.len()).any(|w| w == n.as_bytes()))
        .unwrap_or("localhost");
    let mut s = tls(&[b"http/1.1"])
        .connect(ServerName::try_from(sni).unwrap(), tcp)
        .await
        .unwrap();
    s.write_all(request).await.unwrap();
    let mut buf = Vec::new();
    // 伺服器可能不送 close_notify 就關閉：讀到的部分仍然有效
    let _ = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut buf)).await;
    let text = String::from_utf8_lossy(&buf).to_string();
    let (head, body) = text
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("no response: {text:?}"));
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
    let headers = lines
        .map(|l| {
            let (k, v) = l.split_once(':').unwrap();
            (k.trim().to_ascii_lowercase(), v.trim().to_string())
        })
        .collect();
    Resp {
        status,
        headers,
        body: body.to_string(),
    }
}

/// 一般請求：`headers` 為完整的 header 行 (測試可以任意省略或變形)
async fn send(addr: SocketAddr, method: &str, path: &str, headers: &[String], body: &str) -> Resp {
    let mut req = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
    for h in headers {
        req.push_str(h);
        req.push_str("\r\n");
    }
    if !body.is_empty() || method == "POST" {
        req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    req.push_str("\r\n");
    req.push_str(body);
    raw(addr, req.as_bytes()).await
}

fn base() -> Vec<String> {
    vec![format!("Host: localhost:{PORT}"), "Sec-Fetch-Site: same-origin".into()]
}

fn write_headers() -> Vec<String> {
    let mut h = base();
    h.push(format!("Origin: https://localhost:{PORT}"));
    h.push("Content-Type: application/json".into());
    h
}

struct Login {
    cookie: String,
    csrf: String,
}

impl Login {
    /// GET 也要 cookie 與 token 兩者
    fn get(&self) -> Vec<String> {
        let mut h = self.cookie_only();
        h.push(format!("X-Uran-CSRF: {}", self.csrf));
        h
    }

    /// 只有 cookie (假設 cookie 被 localhost 其他 port 的伺服器拿到)
    fn cookie_only(&self) -> Vec<String> {
        let mut h = base();
        h.push(format!("Cookie: {}", self.cookie));
        h
    }

    fn post(&self) -> Vec<String> {
        let mut h = write_headers();
        h.push(format!("Cookie: {}", self.cookie));
        h.push(format!("X-Uran-CSRF: {}", self.csrf));
        h
    }
}

async fn login(addr: SocketAddr) -> Login {
    let r = send(
        addr,
        "POST",
        "/api/login",
        &write_headers(),
        &json!({"user": USER, "password": PASSWORD}).to_string(),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let set = r.header("set-cookie").unwrap();
    let cookie = set.split(';').next().unwrap().to_string();
    Login {
        cookie,
        csrf: r.json()["csrf"].as_str().unwrap().to_string(),
    }
}

fn assert_security_headers(r: &Resp) {
    let csp = r.header("content-security-policy").expect("CSP");
    assert!(csp.starts_with("default-src 'none'; script-src 'nonce-"), "{csp}");
    assert!(csp.contains("require-trusted-types-for 'script'; trusted-types 'none'; report-to csp"));
    for (name, value) in [
        ("reporting-endpoints", "csp=\"/api/csp-report\""),
        ("cross-origin-opener-policy", "same-origin"),
        ("cross-origin-embedder-policy", "require-corp"),
        ("cross-origin-resource-policy", "same-origin"),
        ("origin-agent-cluster", "?1"),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("referrer-policy", "no-referrer"),
        ("cache-control", "no-store"),
        ("x-dns-prefetch-control", "off"),
    ] {
        assert_eq!(r.header(name), Some(value), "{name} on {} {}", r.status, r.body);
    }
    let policy = r.header("permissions-policy").unwrap();
    let artifact = format!("\"https://{ARTIFACT_HOST}:{PORT}\"");
    assert!(
        policy.contains(&format!("clipboard-write=(self {artifact})")),
        "{policy}"
    );
    assert!(
        csp.contains(&format!("frame-src https://{ARTIFACT_HOST}:{PORT};")),
        "{csp}"
    );
    assert!(r.header("server").is_none());
    // 不送 HSTS (會作用於 localhost 的所有 port)
    assert!(r.header("strict-transport-security").is_none());
    assert!(!r.headers.iter().any(|(k, _)| k.starts_with("access-control-")));
}

/// 連續 64 個小寫 hex (CSRF token、session id 的形式)
fn has_hex64(s: &str) -> bool {
    let mut run = 0;
    for b in s.bytes() {
        run = if b.is_ascii_digit() || (b'a'..=b'f').contains(&b) {
            run + 1
        } else {
            0
        };
        if run >= 64 {
            return true;
        }
    }
    false
}

fn nonce_of(csp: &str) -> &str {
    csp.split("'nonce-").nth(1).unwrap().split('\'').next().unwrap()
}

#[tokio::test]
async fn index_has_a_fresh_nonce_sri_and_all_headers() {
    let h = start().await;
    let mut nav = vec![format!("Host: localhost:{PORT}"), "Sec-Fetch-Site: none".into()];
    let r = send(h.addr, "GET", "/", &nav, "").await;
    assert_eq!(r.status, 200);
    assert_security_headers(&r);
    assert_eq!(r.header("content-type"), Some("text/html; charset=utf-8"));
    let nonce = nonce_of(r.header("content-security-policy").unwrap()).to_string();
    assert_eq!(nonce.len(), 24);
    assert!(r.body.contains(&format!(
        r#"<script nonce="{nonce}" integrity="{JS_SRI}" type="module" crossorigin src="/assets/index-test.js">"#
    )));
    assert!(r.body.contains(&format!(
        r#"<link nonce="{nonce}" integrity="{CSS_SRI}" rel="stylesheet" crossorigin href="/assets/index-test.css">"#
    )));
    // 前端路由也回 index.html；nonce 每次不同
    nav[1] = "Sec-Fetch-Site: same-origin".into();
    let r2 = send(h.addr, "GET", "/settings/network?x=1", &nav, "").await;
    assert_eq!(r2.status, 200);
    let n2 = nonce_of(r2.header("content-security-policy").unwrap());
    assert_ne!(n2, nonce);
    assert!(r2.body.contains(&format!("nonce=\"{n2}\"")));
    // 頁面與每個回應 (含 401、404、靜態檔) 帶相同的 build id；請求自己帶的不影響
    let build = r.header("x-uran-build").unwrap().to_string();
    assert!(build.len() == 16 && build.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    assert!(
        r.body
            .contains(&format!(r#"<meta name="uran-build" content="{build}" />"#))
    );
    nav.push("X-Uran-Build: 0000000000000000".into());
    for (path, status) in [
        ("/api/session", 401),
        ("/assets/missing.js", 404),
        ("/assets/index-test.js", 200),
    ] {
        let r = send(h.addr, "GET", path, &nav, "").await;
        assert_eq!(r.status, status, "{path}");
        let sent: Vec<_> = r.headers.iter().filter(|(k, _)| k == "x-uran-build").collect();
        assert_eq!(sent.len(), 1, "{path}");
        assert_eq!(sent[0].1, build, "{path}");
    }
}

#[tokio::test]
async fn static_files_are_exact_and_traversal_is_impossible() {
    let h = start().await;
    let r = send(h.addr, "GET", "/assets/index-test.js", &base(), "").await;
    assert_eq!(r.status, 200);
    assert_eq!(r.header("content-type"), Some("text/javascript; charset=utf-8"));
    assert_eq!(r.body, "console.log(\"titania\")\n");
    assert_security_headers(&r);
    let r = send(h.addr, "GET", "/uran-logo.svg", &base(), "").await;
    assert_eq!((r.status, r.header("content-type")), (200, Some("image/svg+xml")));
    for p in [
        "/assets/../index.html",
        "/assets/../../etc/passwd",
        "/assets/%2e%2e/index.html",
        "/assets/%2E%2E%2Findex.html",
        "/assets/..%2findex.html",
        "/assets/..%5cindex.html",
        "/assets/.%2e/index.html",
        "/assets/index-test.js%00",
        "/assets/INDEX-TEST.JS",
        "/assets//index-test.js",
        "/assets/missing.js",
        "/assets/",
    ] {
        let r = send(h.addr, "GET", p, &base(), "").await;
        assert_eq!(r.status, 404, "{p}");
        assert!(!r.body.contains("console.log") && !r.body.contains("<html"), "{p}");
    }
}

#[tokio::test]
async fn host_must_be_exactly_localhost_and_the_port() {
    let h = start().await;
    for host in [
        "LOCALHOST:1781",
        "Localhost:1781",
        "localhost.:1781",
        "localhost:1781.",
        "127.0.0.1:1781",
        "[::1]:1781",
        "user@localhost:1781",
        "user:pass@localhost:1781",
        "localhost:1782",
        "localhost",
        "localhost:443",
        "evil.example",
        "localhost:1781.evil.example",
        "localhost%2e:1781",
    ] {
        let hdr = vec![format!("Host: {host}"), "Sec-Fetch-Site: none".into()];
        let r = send(h.addr, "GET", "/", &hdr, "").await;
        assert_eq!(r.status, 421, "{host}");
        assert_security_headers(&r);
        assert!(!r.body.contains("<html"));
    }
    // Host 重複、沒有 Host
    let dup = vec![
        format!("Host: localhost:{PORT}"),
        "Host: evil.example".into(),
        "Sec-Fetch-Site: none".into(),
    ];
    let r = send(h.addr, "GET", "/", &dup, "").await;
    assert!(r.status == 421 || r.status == 400, "{}", r.status);
    let r = send(h.addr, "GET", "/", &["Sec-Fetch-Site: none".to_string()], "").await;
    assert!(r.status == 421 || r.status == 400, "{}", r.status);
    // absolute-form：Host 正確也拒絕
    for target in [
        format!("https://localhost:{PORT}/"),
        "http://evil.example/api/session".to_string(),
    ] {
        let r = send(h.addr, "GET", &target, &base(), "").await;
        assert_eq!(r.status, 400, "{target}");
    }
}

#[tokio::test]
async fn sec_fetch_site_is_required() {
    let h = start().await;
    let host = format!("Host: localhost:{PORT}");
    // 頁面
    let r = send(h.addr, "GET", "/", std::slice::from_ref(&host), "").await;
    assert_eq!(r.status, 403, "missing");
    for v in ["cross-site", "same-site", "Same-Origin"] {
        let r = send(h.addr, "GET", "/", &[host.clone(), format!("Sec-Fetch-Site: {v}")], "").await;
        assert_eq!(r.status, 403, "{v}");
    }
    // API 不接受 none
    let r = send(
        h.addr,
        "GET",
        "/api/session",
        &[host.clone(), "Sec-Fetch-Site: none".into()],
        "",
    )
    .await;
    assert_eq!(r.status, 403);
    let r = send(h.addr, "GET", "/api/session", std::slice::from_ref(&host), "").await;
    assert_eq!(r.status, 403);
    // 登入也一樣
    let mut w = write_headers();
    w[1] = "Sec-Fetch-Site: cross-site".into();
    let r = send(
        h.addr,
        "POST",
        "/api/login",
        &w,
        &json!({"user": USER, "password": PASSWORD}).to_string(),
    )
    .await;
    assert_eq!(r.status, 403);
    assert!(h.core.ops().is_empty());
}

#[tokio::test]
async fn methods_are_whitelisted_and_cors_preflight_is_refused() {
    let h = start().await;
    let mut pre = base();
    pre.push(format!("Origin: https://localhost:{PORT}"));
    pre.push("Access-Control-Request-Method: POST".into());
    for (m, p) in [
        ("OPTIONS", "/api/tasks"),
        ("OPTIONS", "/"),
        ("PUT", "/api/tasks"),
        ("DELETE", "/api/tasks/1/cancel"),
        ("PATCH", "/api/settings/network"),
        ("GET", "/api/login"),
        ("POST", "/api/agents"),
        ("POST", "/"),
        ("HEAD", "/"),
        ("TRACE", "/"),
    ] {
        let r = send(h.addr, m, p, &pre, "").await;
        assert_eq!(r.status, 405, "{m} {p}");
        assert_security_headers(&r);
    }
    let r = send(h.addr, "GET", "/api/nope", &base(), "").await;
    assert_eq!(r.status, 404);
}

#[tokio::test]
async fn api_requires_login() {
    let h = start().await;
    for p in [
        "/api/session",
        "/api/overview",
        "/api/agents",
        "/api/tasks?status=open&q=&agent=",
        "/api/settings/secrets",
        "/api/settings/access",
    ] {
        let r = send(h.addr, "GET", p, &base(), "").await;
        assert_eq!(r.status, 401, "{p}");
    }
    let r = send(
        h.addr,
        "POST",
        "/api/tasks",
        &write_headers(),
        r#"{"title":"x","body":""}"#,
    )
    .await;
    assert_eq!(r.status, 401);
    // 偽造的 session id
    let mut hdr = base();
    hdr.push(format!("Cookie: __Host-uran-0000000000000000={}", "a".repeat(64)));
    let r = send(h.addr, "GET", "/api/session", &hdr, "").await;
    assert_eq!(r.status, 401);
    assert!(h.core.ops().is_empty(), "nothing reaches the core");
}

#[tokio::test]
async fn login_session_and_logout() {
    let h = start().await;
    // 錯誤的帳密：401，不分帳號或密碼
    for (u, p) in [(USER, "wrong password!"), ("admin", PASSWORD)] {
        let r = send(
            h.addr,
            "POST",
            "/api/login",
            &write_headers(),
            &json!({"user": u, "password": p}).to_string(),
        )
        .await;
        assert_eq!(r.status, 401);
        assert_eq!(r.json()["error"], "incorrect user or password");
        assert!(r.header("set-cookie").is_none());
    }
    let r = send(
        h.addr,
        "POST",
        "/api/login",
        &write_headers(),
        &json!({"user": USER, "password": PASSWORD}).to_string(),
    )
    .await;
    assert_eq!(r.status, 200);
    assert_security_headers(&r);
    let set = r.header("set-cookie").unwrap().to_string();
    let name = set.split('=').next().unwrap();
    assert!(name.starts_with("__Host-uran-") && name.len() == 28, "{set}");
    assert!(set.ends_with("; Secure; HttpOnly; SameSite=Strict; Path=/"), "{set}");
    assert!(!set.contains("Max-Age") && !set.contains("Domain"));
    let csrf = r.json()["csrf"].as_str().unwrap().to_string();
    assert_eq!(csrf.len(), 64);
    assert_eq!(r.json(), json!({"csrf": csrf}));
    let l = Login {
        cookie: set.split(';').next().unwrap().to_string(),
        csrf: csrf.clone(),
    };
    // GET /api/session 不回 token
    let r = send(h.addr, "GET", "/api/session", &l.get(), "").await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json(), json!({"user": USER}));
    assert!(!has_hex64(&r.body));

    // 登出需要 CSRF
    let mut no_csrf = l.post();
    no_csrf.pop();
    let r = send(h.addr, "POST", "/api/logout", &no_csrf, "{}").await;
    assert_eq!(r.status, 403);
    let r = send(h.addr, "POST", "/api/logout", &l.post(), "{}").await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json(), json!({}));
    // 不送 "cookies" (會清掉整個 localhost 的 cookie)
    assert_eq!(r.header("clear-site-data"), Some("\"cache\", \"storage\""));
    assert!(r.header("set-cookie").unwrap().contains("Max-Age=0"));
    let r = send(h.addr, "GET", "/api/session", &l.get(), "").await;
    assert_eq!(r.status, 401);
}

#[tokio::test]
async fn login_failures_back_off() {
    let h = start().await;
    let wrong = json!({"user": USER, "password": "wrong password!"}).to_string();
    for i in 1..=5 {
        let r = send(h.addr, "POST", "/api/login", &write_headers(), &wrong).await;
        assert_eq!(r.status, 401, "attempt {i}");
    }
    // 第 5 次失敗後等 2^0 = 1 秒：期間連正確的密碼也回 429
    let right = json!({"user": USER, "password": PASSWORD}).to_string();
    let r = send(h.addr, "POST", "/api/login", &write_headers(), &right).await;
    assert_eq!(r.status, 429);
    assert_eq!(r.header("retry-after"), Some("1"));
    // 其他帳號不受影響
    let other = json!({"user": "other", "password": "wrong password!"}).to_string();
    assert_eq!(
        send(h.addr, "POST", "/api/login", &write_headers(), &other)
            .await
            .status,
        401
    );
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let r = send(h.addr, "POST", "/api/login", &write_headers(), &right).await;
    assert_eq!(r.status, 200);
}

#[tokio::test]
async fn writes_check_origin_csrf_and_content_type() {
    let h = start().await;
    let l = login(h.addr).await;
    let body = r#"{"title":"修 bug","body":"第一行\n第二行"}"#;
    let without = |name: &str| -> Vec<String> {
        l.post()
            .into_iter()
            .filter(|x| !x.to_ascii_lowercase().starts_with(name))
            .collect()
    };
    let replace = |name: &str, line: &str| -> Vec<String> {
        let mut v = without(name);
        v.push(line.to_string());
        v
    };
    let cases: Vec<(Vec<String>, u16)> = vec![
        (without("origin:"), 403),
        (replace("origin:", "Origin: https://evil.example"), 403),
        (replace("origin:", "Origin: http://localhost:1781"), 403),
        (replace("origin:", "Origin: https://LOCALHOST:1781"), 403),
        (replace("origin:", "Origin: null"), 403),
        (without("x-uran-csrf:"), 403),
        (replace("x-uran-csrf:", "X-Uran-CSRF: "), 403),
        (
            replace("x-uran-csrf:", &format!("X-Uran-CSRF: {}", "0".repeat(64))),
            403,
        ),
        (
            replace("x-uran-csrf:", &format!("X-Uran-CSRF: {}", l.csrf.to_uppercase())),
            403,
        ),
        (
            replace("x-uran-csrf:", &format!("X-Uran-CSRF: {} ", &l.csrf[..63])),
            403,
        ),
        (
            {
                let mut v = l.post();
                v.push(format!("X-Uran-CSRF: {}", l.csrf));
                v
            },
            403,
        ),
        (replace("content-type:", "Content-Type: text/plain"), 415),
        (
            replace("content-type:", "Content-Type: application/x-www-form-urlencoded"),
            415,
        ),
        (
            replace("content-type:", "Content-Type: multipart/form-data; boundary=x"),
            415,
        ),
        (without("content-type:"), 415),
        // Content-Type 不做正規化：大小寫、多空白、charset 大寫、重複參數、尾分號都拒絕
        (replace("content-type:", "Content-Type: Application/JSON"), 415),
        (
            replace("content-type:", "Content-Type: application/json;  charset=utf-8"),
            415,
        ),
        (
            replace("content-type:", "Content-Type: application/json;charset=utf-8"),
            415,
        ),
        (
            replace("content-type:", "Content-Type: application/json; charset=UTF-8"),
            415,
        ),
        (
            replace(
                "content-type:",
                "Content-Type: application/json; charset=utf-8; charset=utf-8",
            ),
            415,
        ),
        (replace("content-type:", "Content-Type: application/json;"), 415),
        (
            replace("content-type:", "Content-Type: application/json; charset=utf-8;"),
            415,
        ),
        (
            {
                let mut v = l.post();
                v.push("Content-Type: application/json".into());
                v
            },
            415,
        ),
    ];
    for (headers, status) in cases {
        let r = send(h.addr, "POST", "/api/tasks", &headers, body).await;
        assert_eq!(r.status, status, "{headers:?}");
    }
    assert!(h.core.ops().is_empty(), "nothing reaches the core: {:?}", h.core.ops());

    let r = send(h.addr, "POST", "/api/tasks", &l.post(), body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json(), json!({"id": 8}));
    let sent = h.core.last();
    assert_eq!(sent["op"], "tasks.add");
    assert_eq!(sent["actor"], USER);
    assert_eq!(sent["args"], json!({"title": "修 bug", "body": "第一行\n第二行"}));
}

#[tokio::test]
async fn json_is_strict() {
    let h = start().await;
    let l = login(h.addr).await;
    for (body, field) in [
        // 結構不符：不指名欄位
        (r#"{"title":"a","body":"","x":1}"#, None),
        (r#"{"title":"a","title":"b","body":""}"#, None),
        (r#"{"title":1,"body":""}"#, None),
        (r#"{"title":"a","body":null}"#, None),
        (r#"{"title":"a"}"#, None),
        (r#"[{"title":"a","body":""}]"#, None),
        (r#"["a",""]"#, None),
        ("\u{feff}{\"title\":\"a\",\"body\":\"\"}", None),
        (r#"{"title":"a","body":"","n":[[[[[[[[[1]]]]]]]]]}"#, None),
        // 欄位的規則 (proto)：指名欄位
        ("{\"title\":\"a\u{202e}b\",\"body\":\"\"}", Some("title")),
        (r#"{"title":"","body":""}"#, Some("title")),
        (r#"{"title":"a\nb","body":""}"#, Some("title")),
        ("{\"title\":\"a\u{200b}\",\"body\":\"\"}", Some("title")),
        ("{\"title\":\"e\u{301}\",\"body\":\"\"}", Some("title")),
        (r#"{"title":"a","body":"x\r\ny"}"#, Some("body")),
    ] {
        let r = send(h.addr, "POST", "/api/tasks", &l.post(), body).await;
        assert_eq!(r.status, 400, "{body}");
        assert_eq!(r.json()["field"].as_str(), field, "{body}: {}", r.body);
    }
    // 網域：與 CLI 相同的規則；不替使用者修正
    for (d, sub) in [
        ("Example.com", false),
        (" example.com", false),
        (".example.com", false),
        ("localhost", false),
        ("host.docker.internal", false),
        ("127.0.0.1", false),
        ("com.tw", true),
        ("nip.io", false),
    ] {
        let r = send(
            h.addr,
            "POST",
            "/api/settings/network",
            &l.post(),
            &json!({"domain": d, "include_subdomains": sub}).to_string(),
        )
        .await;
        assert_eq!(r.status, 400, "{d}");
        assert_eq!(r.json()["field"], "domain", "{d}");
    }
    let r = send(
        h.addr,
        "POST",
        "/api/settings/network",
        &l.post(),
        r#"{"domain":"pypi.org","include_subdomains":"false"}"#,
    )
    .await;
    assert_eq!(r.status, 400);
    let r = send(
        h.addr,
        "POST",
        "/api/settings/packages",
        &l.post(),
        r#"{"ecosystem":"maven","name":"x"}"#,
    )
    .await;
    assert_eq!(r.status, 400);
    assert_eq!(r.json()["field"], "ecosystem");
    let r = send(
        h.addr,
        "POST",
        "/api/login",
        &write_headers(),
        r#"{"user":"Uran","password":"correct horse battery"}"#,
    )
    .await;
    assert_eq!((r.status, r.json()["field"].as_str()), (400, Some("user")));
    let r = send(
        h.addr,
        "POST",
        "/api/login",
        &write_headers(),
        r#"{"user":"uran","password":"short"}"#,
    )
    .await;
    assert_eq!((r.status, r.json()["field"].as_str()), (400, Some("password")));
    let r = send(
        h.addr,
        "POST",
        "/api/settings/packages",
        &l.post(),
        r#"{"ecosystem":"npm","name":"Re act"}"#,
    )
    .await;
    assert_eq!(r.status, 400);
    assert_eq!(r.json()["field"], "name");
    // 查詢字串
    for p in [
        "/api/tasks",
        "/api/tasks?status=done&q=&agent=",
        "/api/tasks?status=open&status=all&q=&agent=",
        "/api/tasks?status=open&q=&x=1&agent=",
        // 任務的關鍵字：必填、不重複、規則同稽核的關鍵字 (長度、看不見的字元、換行、編碼變形)
        "/api/tasks?status=open&agent=",
        "/api/tasks?status=open&q=a&q=b&agent=",
        "/api/tasks?status=open&q=a&Q=b&agent=",
        "/api/tasks?status=open&q=%E2%80%AE&agent=",
        "/api/tasks?status=open&q=a%0Ab&agent=",
        "/api/tasks?status=open&q=a%00b&agent=",
        "/api/tasks?status=open&q=%zz&agent=",
        "/api/tasks?status=open&q=%C0%AF&agent=",
        "/api/tasks?status=open&q=",
        "/api/tasks?status=open&q=&agent=Main",
        "/api/tasks?status=open&q=&agent=a%27%20OR%201",
        "/api/tasks?status=open&q=&agent=a&agent=b",
        "/api/agents?x=1",
        "/api/audit?source=host&days=0&q=&page=1&size=50",
        "/api/audit?source=host&days=1&q=&page=1001&size=50",
        "/api/audit?source=egress&days=1&q=&page=1&size=50",
        "/api/audit?source=host&days=1&q=%E2%80%AE&page=1&size=50",
        "/api/audit?source=host&days=1&page=1&size=50",
        // 每頁筆數：只接受 20、50、100；缺少、重複、編碼變形、型別混淆都拒絕
        "/api/audit?source=host&days=1&q=&page=1",
        "/api/audit?source=host&days=1&q=&page=1&size=0",
        "/api/audit?source=host&days=1&q=&page=1&size=19",
        "/api/audit?source=host&days=1&q=&page=1&size=21",
        "/api/audit?source=host&days=1&q=&page=1&size=101",
        "/api/audit?source=host&days=1&q=&page=1&size=1000",
        "/api/audit?source=host&days=1&q=&page=1&size=050",
        "/api/audit?source=host&days=1&q=&page=1&size=%2B50",
        "/api/audit?source=host&days=1&q=&page=1&size=-50",
        "/api/audit?source=host&days=1&q=&page=1&size=50.0",
        "/api/audit?source=host&days=1&q=&page=1&size=%2250%22",
        "/api/audit?source=host&days=1&q=&page=1&size=%35%31",
        "/api/audit?source=host&days=1&q=&page=1&size=",
        "/api/audit?source=host&days=1&q=&page=1&size",
        "/api/audit?source=host&days=1&q=&page=1&size=50&size=50",
        "/api/audit?source=host&days=1&q=&page=1&size=20&size=100",
        "/api/audit?source=host&days=1&q=&page=1&Size=50",
        "/api/audit?source=host&days=1&q=&page=1&size=50&siz%65=50",
        // 排除查看類事件只給總覽：稽核頁不接受
        "/api/audit?source=host&days=1&q=&page=1&size=50&exclude_views=true",
        "/api/audit?source=host&days=1&q=&page=1&size=50&exclude_views=false",
    ] {
        let r = send(h.addr, "GET", p, &l.get(), "").await;
        assert_eq!(r.status, 400, "{p}");
    }
    assert!(h.core.ops().is_empty(), "nothing reaches the core: {:?}", h.core.ops());
    // body 上限
    let big = json!({"user": USER, "password": "x".repeat(5000)}).to_string();
    let r = send(h.addr, "POST", "/api/login", &write_headers(), &big).await;
    assert_eq!(r.status, 413);
    let big = json!({"title": "a", "body": "a".repeat(200 * 1024)}).to_string();
    let r = send(h.addr, "POST", "/api/tasks", &l.post(), &big).await;
    assert_eq!(r.status, 413);
}

#[tokio::test]
async fn api_results_have_a_fixed_structure() {
    let h = start().await;
    let l = login(h.addr).await;
    let r = send(h.addr, "GET", "/api/tasks?status=open&q=&agent=", &l.get(), "").await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()[0]["title"], "修 bug");
    assert_eq!(h.core.last()["args"], json!({"all": false, "q": "", "agent": ""}));
    // 關鍵字原樣 (解碼後) 交給 core 篩選
    let r = send(
        h.addr,
        "GET",
        "/api/tasks?status=all&q=MR%20!34&agent=dev",
        &l.get(),
        "",
    )
    .await;
    assert_eq!(r.status, 200);
    assert_eq!(
        h.core.last()["args"],
        json!({"all": true, "q": "MR !34", "agent": "dev"})
    );
    let r = send(h.addr, "GET", "/api/approvals?status=all", &l.get(), "").await;
    assert_eq!(r.json()[0]["id"], 4);
    assert_eq!(h.core.last()["args"], json!({"all": true}));
    let r = send(
        h.addr,
        "GET",
        "/api/audit?source=tasks&days=7&q=%E4%BF%AE+bug&page=2&size=100",
        &l.get(),
        "",
    )
    .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["total"], 15);
    assert_eq!(r.json().as_object().unwrap().len(), 2, "entries and total only");
    assert_eq!(
        h.core.last()["args"],
        json!({"source": "tasks", "days": 7, "q": "修 bug", "page": 2, "size": 100}),
        "the audit page never excludes views"
    );
    let r = send(h.addr, "GET", "/api/settings/secrets", &l.get(), "").await;
    assert_eq!(r.json(), json!([{"name": "github", "set": true, "updated": null}]));
    let r = send(h.addr, "GET", "/api/settings/packages", &l.get(), "").await;
    assert_eq!(
        r.json(),
        json!([{"ecosystem": "npm", "name": "react", "paused": false}])
    );
    // core 的 {"applied":bool} 不轉給前端
    let r = send(
        h.addr,
        "POST",
        "/api/settings/packages",
        &l.post(),
        r#"{"ecosystem":"npm","name":"@types/*"}"#,
    )
    .await;
    assert_eq!((r.status, r.json()), (200, json!({})));
    assert_eq!(h.core.last()["args"], json!({"ecosystem": "npm", "name": "@types/*"}));
    let r = send(
        h.addr,
        "POST",
        "/api/settings/network/remove",
        &l.post(),
        r#"{"domain":".github.com"}"#,
    )
    .await;
    assert_eq!((r.status, r.json()), (200, json!({})));
    assert_eq!(h.core.last()["args"], json!({"domain": ".github.com"}));
    // core 回了多餘的欄位：不轉送
    let r = send(h.addr, "GET", "/api/settings/network", &l.get(), "").await;
    assert_eq!(r.status, 502);
    assert!(!r.body.contains("secret"));
    // 舊版 core 的回覆也是這種情況：提示重新執行 uran start
    assert_eq!(
        r.json()["error"],
        "unexpected reply from uran core; if uran was just updated, run uran start"
    );
    // core 的錯誤：長度限制、控制字元換成 �
    let r = send(h.addr, "POST", "/api/tasks/7/cancel", &l.post(), "").await;
    assert_eq!(r.status, 409);
    assert_eq!(r.json()["error"], "not queued\u{FFFD}[31m\u{FFFD}");
    // 逾時
    let r = send(h.addr, "POST", "/api/approvals/4/approve", &l.post(), "{}").await;
    assert_eq!(r.status, 504);
    assert_eq!(h.core.last()["args"], json!({"id": 4, "approve": true}));
}

#[tokio::test]
async fn overview_is_aggregated_and_cached() {
    let h = start().await;
    let l = login(h.addr).await;
    let r = send(h.addr, "GET", "/api/overview", &l.get(), "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    assert_eq!(v["status"]["tasks"]["queued"], 2);
    assert_eq!(v["approvals"].as_array().unwrap().len(), 1);
    assert_eq!(v["agents"][0]["name"], "main");
    assert_eq!(v["events"].as_array().unwrap().len(), 10, "first 10 entries");
    assert_eq!(v.as_object().unwrap().len(), 4);
    let mut ops = h.core.ops();
    ops.sort();
    assert_eq!(ops, ["agents.list", "approvals.list", "audit.query", "status"]);
    let audit = h
        .core
        .seen
        .lock()
        .unwrap()
        .iter()
        .find(|v| v["op"] == "audit.query")
        .cloned()
        .unwrap();
    assert_eq!(
        audit["args"],
        json!({"source": "host", "days": 1, "q": "", "page": 1, "size": 20, "exclude_views": true})
    );
    let pending = h
        .core
        .seen
        .lock()
        .unwrap()
        .iter()
        .find(|v| v["op"] == "approvals.list")
        .cloned()
        .unwrap();
    assert_eq!(pending["args"], json!({"all": false}));
    // 5 秒內：快取
    let r = send(h.addr, "GET", "/api/overview", &l.get(), "").await;
    assert_eq!(r.json(), v);
    assert_eq!(h.core.ops().len(), 4);
}

/// 核准或拒絕後總覽重新讀取，不回傳決定前的快取；失敗時也一樣 (可能已經處理)
#[tokio::test]
async fn decisions_refresh_the_overview() {
    for (path, body, ok) in [
        ("/api/approvals/4/approve", "{}", true),
        ("/api/approvals/4/deny", "", true),
        ("/api/approvals/4/approve", "{}", false),
    ] {
        let base = default_answer();
        let h = start_with(Arc::new(move |req: &Value| match req["op"].as_str()? {
            "approvals.decide" if ok => reply_ok(req, json!({})),
            "approvals.decide" => reply_ok(req, json!({"unknown": 1})),
            _ => base(req),
        }))
        .await;
        let l = login(h.addr).await;
        let lists = || h.core.ops().iter().filter(|o| *o == "approvals.list").count();
        send(h.addr, "GET", "/api/overview", &l.get(), "").await;
        assert_eq!(lists(), 1);
        let r = send(h.addr, "POST", path, &l.post(), body).await;
        assert_eq!(r.status == 200, ok, "{path}: {}", r.body);
        let r = send(h.addr, "GET", "/api/overview", &l.get(), "").await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(lists(), 2, "{path} {ok}");
    }
}

#[tokio::test]
async fn core_disconnect_keeps_sessions_but_returns_503() {
    let h = start().await;
    let l = login(h.addr).await;
    h.core.task.abort();
    // 控制連線斷掉 (FakeCore 的寫入端隨 task 結束)
    tokio::time::sleep(Duration::from_millis(100)).await;
    let r = send(h.addr, "GET", "/api/agents", &l.get(), "").await;
    assert_eq!(r.status, 503);
    let r = send(h.addr, "GET", "/api/session", &l.get(), "").await;
    assert_eq!(r.status, 200, "session survives");
    // 新的 init (同樣的帳密)：session 仍有效
    let core = FakeCore::connect(&h.socket, init_line(PORT), default_answer()).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let r = send(h.addr, "GET", "/api/agents", &l.get(), "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(core.ops(), ["agents.list"]);
}

#[tokio::test]
async fn second_control_connection_is_closed() {
    let h = start().await;
    let mut s = UnixStream::connect(&h.socket).await.unwrap();
    let mut buf = [0u8; 1];
    let n = tokio::time::timeout(Duration::from_secs(2), s.read(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n, 0, "closed immediately");
    // 原本的通道不受影響
    let l = login(h.addr).await;
    assert_eq!(send(h.addr, "GET", "/api/agents", &l.get(), "").await.status, 200);
}

#[tokio::test]
async fn new_init_with_other_port_and_password_takes_effect() {
    let h = start().await;
    let l = login(h.addr).await;
    h.core.task.abort();
    tokio::time::sleep(Duration::from_millis(100)).await;
    // 換 port 與密碼雜湊 (不同的 salt)
    let mut init: Value = serde_json::from_str(&init_line(1800)).unwrap();
    let a = Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::new(8, 1, 1, None).unwrap());
    init["init"]["password_hash"] = json!(
        a.hash_password_with_salt(PASSWORD.as_bytes(), b"another-salt")
            .unwrap()
            .to_string()
    );
    let _core = FakeCore::connect(&h.socket, init.to_string(), default_answer()).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut hdr = l.get();
    let r = send(h.addr, "GET", "/api/session", &hdr, "").await;
    assert_eq!(r.status, 421, "old port");
    hdr[0] = "Host: localhost:1800".into();
    let r = send(h.addr, "GET", "/api/session", &hdr, "").await;
    assert_eq!(r.status, 401, "credentials changed: old sessions end");
}

/// 自訂網域：Host 與 Origin 改比對 init 的 hostname，localhost 與相近名稱一律拒絕
#[tokio::test]
async fn custom_hostname_replaces_localhost() {
    let h = start().await;
    h.core.task.abort();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut init: Value = serde_json::from_str(&init_line(PORT)).unwrap();
    init["init"]["hostname"] = json!(CUSTOM_HOST);
    init["init"]["cert_pem"] = json!(std::fs::read_to_string(fixture("custom.pem")).unwrap());
    init["init"]["key_pem"] = json!(std::fs::read_to_string(fixture("custom.key")).unwrap());
    let _core = FakeCore::connect(&h.socket, init.to_string(), default_answer()).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let host = format!("Host: {CUSTOM_HOST}:{PORT}");
    let origin = format!("Origin: https://{CUSTOM_HOST}:{PORT}");
    let mut w = vec![
        host.clone(),
        "Sec-Fetch-Site: same-origin".into(),
        origin.clone(),
        "Content-Type: application/json".into(),
    ];
    let body = json!({"user": USER, "password": PASSWORD}).to_string();
    let r = send(h.addr, "POST", "/api/login", &w, &body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    // Origin 是 localhost (舊網址的頁面) 或相近名稱：拒絕
    for bad in [
        format!("Origin: https://localhost:{PORT}"),
        format!("Origin: https://x.{CUSTOM_HOST}:{PORT}"),
        format!("Origin: https://{CUSTOM_HOST}.:{PORT}"),
        format!("Origin: https://URAN.home.test:{PORT}"),
        format!("Origin: http://{CUSTOM_HOST}:{PORT}"),
    ] {
        w[2] = bad.clone();
        assert_eq!(send(h.addr, "POST", "/api/login", &w, &body).await.status, 403, "{bad}");
    }
    // Host 是 localhost 或變形 (SNI 仍是自訂網域)：421
    for bad in [
        format!("Host: localhost:{PORT} {CUSTOM_HOST}"),
        format!("Host: {CUSTOM_HOST}.:{PORT}"),
        format!("Host: x.{CUSTOM_HOST}:{PORT}"),
        format!("Host: {CUSTOM_HOST}:{}", PORT + 1),
    ] {
        let r = send(
            h.addr,
            "GET",
            "/api/session",
            &[bad.clone(), "Sec-Fetch-Site: same-origin".into()],
            "",
        )
        .await;
        assert!(r.status == 421 || r.status == 400, "{bad}: {}", r.status);
    }
}

#[tokio::test]
async fn csp_reports_are_forwarded_and_rate_limited() {
    let h = start().await;
    let mut hdr = base();
    hdr.push(format!("Origin: https://localhost:{PORT}"));
    hdr.push("Content-Type: application/reports+json".into());
    let report = json!([{"type": "csp-violation", "age": 0, "url": "https://localhost:1781/", "user_agent": "x",
        "body": {"effectiveDirective": "script-src-elem", "blockedURL": "inline", "disposition": "enforce"}}])
    .to_string();
    let r = send(h.addr, "POST", "/api/csp-report", &hdr, &report).await;
    assert_eq!((r.status, r.json()), (200, json!({})));
    assert_eq!(h.core.last()["op"], "csp.report");
    assert_eq!(h.core.last()["actor"], USER);
    assert_eq!(h.core.last()["args"], json!({"directive": "script-src-elem"}));
    for _ in 0..9 {
        assert_eq!(send(h.addr, "POST", "/api/csp-report", &hdr, &report).await.status, 200);
    }
    assert_eq!(send(h.addr, "POST", "/api/csp-report", &hdr, &report).await.status, 429);
    assert_eq!(h.core.ops().len(), 10);
    // 上限 8 KB、Content-Type、Origin
    let big = format!("[{}]", vec![r#"{"type":"x"}"#; 1000].join(","));
    assert_eq!(send(h.addr, "POST", "/api/csp-report", &hdr, &big).await.status, 413);
    let mut json_ct = hdr.clone();
    json_ct[3] = "Content-Type: application/json".into();
    assert_eq!(
        send(h.addr, "POST", "/api/csp-report", &json_ct, &report).await.status,
        415
    );
    for ct in [
        "Application/Reports+JSON",
        "application/reports+json; charset=utf-8",
        "application/reports+json;",
        "application/csp-report",
    ] {
        let mut v = hdr.clone();
        v[3] = format!("Content-Type: {ct}");
        assert_eq!(
            send(h.addr, "POST", "/api/csp-report", &v, &report).await.status,
            415,
            "{ct}"
        );
    }
    let mut evil = hdr.clone();
    evil[2] = "Origin: https://evil.example".into();
    assert_eq!(
        send(h.addr, "POST", "/api/csp-report", &evil, &report).await.status,
        403
    );
}

#[tokio::test]
async fn no_http2_and_no_upgrades() {
    let h = start().await;
    // ALPN 只有 h2 的 client：握手失敗
    let tcp = TcpStream::connect(h.addr).await.unwrap();
    let res = tls(&[b"h2"])
        .connect(ServerName::try_from("localhost").unwrap(), tcp)
        .await;
    assert!(res.is_err(), "h2-only ALPN must fail");
    // h2 與 http/1.1 都提供時協商成 http/1.1
    let tcp = TcpStream::connect(h.addr).await.unwrap();
    let s = tls(&[b"h2", b"http/1.1"])
        .connect(ServerName::try_from("localhost").unwrap(), tcp)
        .await
        .unwrap();
    assert_eq!(s.get_ref().1.alpn_protocol(), Some(&b"http/1.1"[..]));
    // HTTP/2 prior knowledge 的連線開頭：沒有 HTTP/2 回應
    let tcp = TcpStream::connect(h.addr).await.unwrap();
    let mut s = tls(&[])
        .connect(ServerName::try_from("localhost").unwrap(), tcp)
        .await
        .unwrap();
    s.write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n").await.unwrap();
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(3), s.read_to_end(&mut buf)).await;
    assert!(!buf.starts_with(b"\x00"), "no HTTP/2 frames");
    assert!(
        buf.is_empty() || buf.starts_with(b"HTTP/1.1 4"),
        "{:?}",
        String::from_utf8_lossy(&buf)
    );
    // h2c upgrade
    let mut hdr = vec![format!("Host: localhost:{PORT}"), "Sec-Fetch-Site: none".into()];
    hdr.push("Upgrade: h2c".into());
    hdr.push("HTTP2-Settings: AAMAAABkAAQAAP__".into());
    let r = send(h.addr, "GET", "/", &hdr, "").await;
    assert_eq!(r.status, 400);
    // 平文 HTTP：TLS 交握失敗，不回 HTTP
    let mut tcp = TcpStream::connect(h.addr).await.unwrap();
    tcp.write_all(b"GET / HTTP/1.1\r\nHost: localhost:1781\r\n\r\n")
        .await
        .unwrap();
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(3), tcp.read_to_end(&mut buf)).await;
    assert!(!String::from_utf8_lossy(&buf).contains("HTTP/1.1"));
}

/// 只帶 cookie 的請求：route 表列出的每一個需要 session 的 API (GET 與 POST)，
/// 即使偽造 `Sec-Fetch-Site`、`Origin` (非瀏覽器的攻擊者可以任意送) 也一律 403，且回應不含 token
#[tokio::test]
async fn cookie_alone_is_useless_on_every_api() {
    let h = start().await;
    let l = login(h.addr).await;
    let mut paths: Vec<String> = FIXED.iter().map(|(p, _)| p.to_string()).collect();
    paths.extend(WITH_ID.iter().map(|t| t.replace("{id}", "4")));
    let mut tested = Vec::new();
    for path in &paths {
        for m in [Method::GET, Method::POST] {
            let r = routes::for_method(routes::route(path).unwrap(), &m);
            if r.method() != m || !r.needs_session() {
                continue;
            }
            // 合法的查詢字串 (確認被擋的是 token，不是查詢字串)
            let target = match path.as_str() {
                "/api/tasks" if m == Method::GET => "/api/tasks?status=open&q=&agent=".to_string(),
                "/api/approvals" => "/api/approvals?status=all".to_string(),
                "/api/audit" => "/api/audit?source=host&days=1&q=&page=1&size=50".to_string(),
                "/api/audit/summary" => "/api/audit/summary?days=1".to_string(),
                "/api/audit/records" => "/api/audit/records?kind=tools&days=1&q=&agent=&outcome=all&page=1&size=20".to_string(),
                "/api/audit/host" => {
                    "/api/audit/host?days=1&q=&category=main&origin=all&event=&page=1&size=20".to_string()
                }
                "/api/logs" => "/api/logs?service=tasks&lines=100".to_string(),
                "/api/dashboard" => "/api/dashboard?range=1h".to_string(),
                "/api/usage" => "/api/usage?range=5h&agent=&tool=".to_string(),
                "/api/usage/session" => "/api/usage/session?agent=main&session=2926dd8c-1234".to_string(),
                "/api/gitlab/list" => "/api/gitlab/list?kind=mr&state=&project=&q=&labels=&author=&assignee=&reviewer=&milestone=&draft=&target=&updated=&sort=&page=".to_string(),
                "/api/gitlab/item" => "/api/gitlab/item?kind=mr&project=1&iid=2&section=overview&page=&q=".to_string(),
                "/api/gitlab/milestones" => "/api/gitlab/milestones?project=1&q=".to_string(),
                "/api/gitlab/mine" => "/api/gitlab/mine?tab=review".to_string(),
                p => p.to_string(),
            };
            let forged = |site: &str| {
                let mut v = l.cookie_only();
                v[1] = format!("Sec-Fetch-Site: {site}");
                v.push(format!("Origin: https://localhost:{PORT}"));
                v.push("Content-Type: application/json".into());
                v
            };
            let body = if m == Method::POST { "{}" } else { "" };
            let r = send(h.addr, m.as_str(), &target, &forged("same-origin"), body).await;
            assert_eq!(r.status, 403, "{m} {target}: {}", r.body);
            assert!(!has_hex64(&r.body) && !r.body.contains(&l.csrf), "{m} {target}");
            assert!(!r.headers.iter().any(|(_, v)| has_hex64(v)), "{m} {target}");
            // 偽造 Sec-Fetch-Site: none (導覽) 也不行
            let r = send(h.addr, m.as_str(), &target, &forged("none"), body).await;
            assert_eq!(r.status, 403, "{m} {target}");
            tested.push(format!("{m} {path}"));
        }
    }
    // 例外只有 login 與 csp-report：其他 217 個 (method, path) 全部測到
    assert_eq!(tested.len(), 217, "{tested:?}");
    for t in [
        "GET /api/system",
        "GET /api/agents/usage",
        "GET /api/pending",
        "GET /api/tasks/4/events",
        "GET /api/audit/records",
        "GET /api/audit/host",
        "GET /api/logs",
        "POST /api/learn/start",
        "POST /api/learn/apply",
        "GET /api/sessions",
        "POST /api/sessions/revoke-others",
        "POST /api/stream",
        "GET /api/settings/config",
        "POST /api/settings/config",
        "POST /api/settings/config/cancel",
        "POST /api/settings/secrets",
        "GET /api/settings/access",
        "GET /api/settings/version",
        "POST /api/system/update-claude",
        "GET /api/quota",
        "GET /api/dashboard",
        "GET /api/usage",
        "GET /api/usage/session",
        "POST /api/decoy/ack",
        "POST /api/settings/claude/update",
        "POST /api/settings/claude/marketplaces/browse",
    ] {
        assert!(tested.contains(&t.to_string()), "{t}");
    }
    assert!(tested.contains(&"GET /api/session".to_string()));
    assert!(tested.contains(&"POST /api/logout".to_string()));
    assert!(h.core.ops().is_empty(), "nothing reaches the core: {:?}", h.core.ops());
    // 只有登入本身的事件 (查看、登出都沒有)
    let ev: Vec<String> = h
        .core
        .events()
        .await
        .iter()
        .map(|v| v["op"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ev, ["session.login"]);
    // 拒絕之後 session 仍然有效 (只是 cookie 不夠)
    assert_eq!(send(h.addr, "GET", "/api/session", &l.get(), "").await.status, 200);
}

fn percent_encode(s: &str) -> String {
    s.bytes().map(|b| format!("%{b:02X}")).collect()
}

/// `X-Uran-CSRF` 的變形：值、header 名稱、帶的位置
#[tokio::test]
async fn csrf_token_variants_are_rejected() {
    let h = start().await;
    let l = login(h.addr).await;
    let other = login(h.addr).await;
    let id = l.cookie.split_once('=').unwrap().1.to_string();
    let t = &l.csrf;
    let with = |extra: &[String]| {
        let mut v = l.cookie_only();
        v.extend(extra.iter().cloned());
        v
    };
    let hdr = |v: &str| vec![format!("X-Uran-CSRF: {v}")];
    let mut cases: Vec<(&str, Vec<String>)> = vec![
        ("uppercase", hdr(&t.to_uppercase())),
        ("url-encoded", hdr(&percent_encode(t))),
        (
            "partly url-encoded",
            hdr(&format!("%{:02x}{}", t.as_bytes()[0], &t[1..])),
        ),
        ("empty", hdr("")),
        ("truncated", hdr(&t[..63])),
        ("one more char", hdr(&format!("{t}0"))),
        ("other session's token", hdr(&other.csrf)),
        ("session id as token", hdr(&id)),
        ("quoted", hdr(&format!("\"{t}\""))),
        ("comma-joined", hdr(&format!("{t}, {t}"))),
        ("inner space", hdr(&format!("{} {}", &t[..32], &t[32..]))),
        ("vertical tab", hdr(&format!("\u{b}{t}"))),
        ("form feed", hdr(&format!("{t}\u{c}"))),
        ("NBSP", hdr(&format!("\u{a0}{t}"))),
        ("zero width", hdr(&format!("{t}\u{200b}"))),
        (
            "duplicate",
            vec![format!("X-Uran-CSRF: {t}"), format!("X-Uran-CSRF: {t}")],
        ),
        (
            "duplicate + wrong",
            vec![format!("X-Uran-CSRF: {t}"), "X-Uran-CSRF: x".into()],
        ),
        ("underscore name", vec![format!("x_uran_csrf: {t}")]),
        ("other name", vec![format!("X-Uran-CSRF-Token: {t}")]),
        ("csrf name", vec![format!("X-CSRF-Token: {t}")]),
        ("as cookie", vec![format!("Cookie: X-Uran-CSRF={t}")]),
        ("in authorization", vec![format!("Authorization: Bearer {t}")]),
        ("none", vec![]),
    ];
    // obs-fold (換行續行)：hyper 回 400
    cases.push(("obs-fold", vec![format!("X-Uran-CSRF:\r\n {t}")]));
    for (name, extra) in &cases {
        for (m, p, body) in [("GET", "/api/session", ""), ("POST", "/api/logout", "{}")] {
            let mut v = with(extra);
            if m == "POST" {
                v.push(format!("Origin: https://localhost:{PORT}"));
                v.push("Content-Type: application/json".into());
            }
            let r = send(h.addr, m, p, &v, body).await;
            // 控制字元與 obs-fold 在 HTTP 解析時就被拒絕 (400)
            let want: &[u16] = if ["obs-fold", "vertical tab", "form feed"].contains(name) {
                &[400, 403]
            } else {
                &[403]
            };
            assert!(want.contains(&r.status), "{name} {m} {p}: {}", r.status);
            assert!(!has_hex64(&r.body), "{name}");
        }
    }
    // 以查詢字串帶 token：查詢字串在 CSRF 之後檢查，所以是 403 (不是 400)
    for p in [
        format!("/api/session?x-uran-csrf={t}"),
        format!("/api/session?csrf={t}"),
        format!("/api/overview?X-Uran-CSRF={t}"),
    ] {
        let r = send(h.addr, "GET", &p, &l.cookie_only(), "").await;
        assert_eq!(r.status, 403, "{p}");
    }
    let mut v = l.post();
    v.retain(|x| !x.starts_with("X-Uran-CSRF"));
    let r = send(h.addr, "POST", &format!("/api/logout?csrf={t}"), &v, "{}").await;
    assert_eq!(r.status, 403);
    // 放在 body 也無效
    let r = send(h.addr, "POST", "/api/logout", &v, &json!({"csrf": t}).to_string()).await;
    assert_eq!(r.status, 403);
    // header 名稱的大小寫不分 (HTTP 規範)；值與 SP/HTAB 以外完全相等時才通過
    let ok = |name: &str| with(&[format!("{name}: {t}")]);
    assert_eq!(
        send(h.addr, "GET", "/api/session", &ok("x-uran-csrf"), "").await.status,
        200
    );
    assert_eq!(
        send(h.addr, "GET", "/api/session", &ok("X-URAN-CSRF"), "").await.status,
        200
    );
    // 前後的 SP/HTAB 是 HTTP 的 OWS，parser 去掉後值就是 token 本身 (RFC 9110 5.5)；必須已知 token，不是繞過
    let r = send(
        h.addr,
        "GET",
        "/api/session",
        &with(&[format!("X-Uran-CSRF: \t{t} \t")]),
        "",
    )
    .await;
    assert_eq!(r.status, 200);
    assert!(h.core.ops().is_empty(), "{:?}", h.core.ops());
}

/// `X-Uran-Poll` (背景輪詢，不延長閒置時間)：只接受正好一個 `1`；其他變形 400，不當成一般請求延長 session，
/// 也不能用來略過 cookie 與 CSRF。閒置時間的計算見 `session.rs` 的單元測試。
#[tokio::test]
async fn poll_header_variants() {
    let h = start().await;
    let l = login(h.addr).await;
    let with = |extra: &[&str]| {
        let mut v = l.get();
        v.extend(extra.iter().map(|s| s.to_string()));
        v
    };
    for p in ["/api/session", "/api/overview"] {
        for ok in [
            &["X-Uran-Poll: 1"][..],
            &["x-uran-poll: 1"],
            &["X-URAN-POLL: 1"],
            // 前後的 SP/HTAB 是 HTTP 的 OWS (RFC 9110 5.5)，parser 去掉後就是 `1`
            &["X-Uran-Poll: \t1 "],
        ] {
            let r = send(h.addr, "GET", p, &with(ok), "").await;
            assert_eq!(r.status, 200, "{ok:?} {p}: {}", r.body);
        }
    }
    let bad: &[(&str, &[&str])] = &[
        ("empty", &["X-Uran-Poll:"]),
        ("zero", &["X-Uran-Poll: 0"]),
        ("leading zero", &["X-Uran-Poll: 01"]),
        ("true", &["X-Uran-Poll: true"]),
        ("upper", &["X-Uran-Poll: TRUE"]),
        ("url-encoded", &["X-Uran-Poll: %31"]),
        ("fullwidth", &["X-Uran-Poll: \u{ff11}"]),
        ("NBSP", &["X-Uran-Poll: \u{a0}1"]),
        ("zero width", &["X-Uran-Poll: 1\u{200b}"]),
        ("comma-joined", &["X-Uran-Poll: 1, 1"]),
        ("inner space", &["X-Uran-Poll: 1 1"]),
        ("duplicate", &["X-Uran-Poll: 1", "X-Uran-Poll: 1"]),
        ("duplicate + other", &["X-Uran-Poll: 1", "X-Uran-Poll: 0"]),
        ("other + duplicate", &["X-Uran-Poll: 0", "X-Uran-Poll: 1"]),
    ];
    for (name, extra) in bad {
        // 已登入、token 正確也一樣 400
        let r = send(h.addr, "GET", "/api/session", &with(extra), "").await;
        assert_eq!(r.status, 400, "{name}: {}", r.body);
        let mut v = l.post();
        v.extend(extra.iter().map(|s| s.to_string()));
        let r = send(h.addr, "POST", "/api/tasks/1/cancel", &v, "{}").await;
        assert_eq!(r.status, 400, "{name} POST: {}", r.body);
    }
    // 其他名稱不是輪詢 header：當成一般請求
    for name in ["X-Uran-Polling: 0", "X-Poll: x", "x_uran_poll: 0"] {
        let r = send(h.addr, "GET", "/api/session", &with(&[name]), "").await;
        assert_eq!(r.status, 200, "{name}");
    }
    // 輪詢也要 cookie 與 token 兩者
    let mut v = l.cookie_only();
    v.push("X-Uran-Poll: 1".into());
    assert_eq!(send(h.addr, "GET", "/api/session", &v, "").await.status, 403);
    let mut v = base();
    v.push(format!("X-Uran-CSRF: {}", l.csrf));
    v.push("X-Uran-Poll: 1".into());
    assert_eq!(send(h.addr, "GET", "/api/session", &v, "").await.status, 401);
    // 變形的 POST 沒有送到 core
    assert!(
        !h.core.ops().iter().any(|o| o.contains("tasks.cancel")),
        "{:?}",
        h.core.ops()
    );
}

/// 登出、session 被淘汰 (過期)、帳密改變、重新登入之後，舊的 token 一律無效
#[tokio::test]
async fn old_tokens_are_rejected() {
    let h = start().await;
    // 登出後：舊 cookie + 舊 token → 401
    let a = login(h.addr).await;
    assert_eq!(send(h.addr, "POST", "/api/logout", &a.post(), "{}").await.status, 200);
    assert_eq!(send(h.addr, "POST", "/api/logout", &a.post(), "{}").await.status, 401);
    assert_eq!(send(h.addr, "GET", "/api/session", &a.get(), "").await.status, 401);

    // 重新登入 (帶著舊 cookie)：舊 session 刪除；新 cookie + 舊 token → 403、舊 cookie + 舊 token → 401
    let b = login(h.addr).await;
    let mut w = write_headers();
    w.push(format!("Cookie: {}", b.cookie));
    let r = send(
        h.addr,
        "POST",
        "/api/login",
        &w,
        &json!({"user": USER, "password": PASSWORD}).to_string(),
    )
    .await;
    assert_eq!(r.status, 200);
    let c = Login {
        cookie: r.header("set-cookie").unwrap().split(';').next().unwrap().to_string(),
        csrf: r.json()["csrf"].as_str().unwrap().to_string(),
    };
    assert_ne!(c.csrf, b.csrf);
    let stale = Login {
        cookie: c.cookie.clone(),
        csrf: b.csrf.clone(),
    };
    assert_eq!(send(h.addr, "GET", "/api/session", &stale.get(), "").await.status, 403);
    assert_eq!(send(h.addr, "GET", "/api/session", &b.get(), "").await.status, 401);
    assert_eq!(send(h.addr, "GET", "/api/session", &c.get(), "").await.status, 200);

    // 過期 (超過 32 個 session 時最舊的失效；時間過期見 session.rs 的單元測試)
    for _ in 0..titania::session::MAX_SESSIONS {
        login(h.addr).await;
    }
    assert_eq!(send(h.addr, "GET", "/api/session", &c.get(), "").await.status, 401);
}

/// 任何回應 (頁面、靜態檔、錯誤、登出) 都不含 token；只有登入的回應有
#[tokio::test]
async fn token_appears_only_in_the_login_response() {
    let h = start().await;
    let l = login(h.addr).await;
    let mut nav = l.cookie_only();
    nav[1] = "Sec-Fetch-Site: none".into();
    let reqs: Vec<(&str, &str, Vec<String>, &str)> = vec![
        ("GET", "/", nav.clone(), ""),
        ("GET", "/tasks", l.cookie_only(), ""),
        ("GET", "/assets/index-test.js", l.get(), ""),
        ("GET", "/uran-logo.svg", l.get(), ""),
        ("GET", "/assets/missing.js", l.get(), ""),
        ("GET", "/api/session", l.get(), ""),
        ("GET", "/api/session", l.cookie_only(), ""),
        ("GET", "/api/overview", l.get(), ""),
        ("GET", "/api/nope", l.get(), ""),
        ("GET", "/api/tasks?status=x&q=&agent=", l.get(), ""),
        ("PUT", "/api/tasks", l.get(), ""),
        ("GET", "/api/login", l.get(), ""),
        ("POST", "/api/tasks", l.post(), "{"),
        ("POST", "/api/logout", l.post(), "{}"),
        ("GET", "/api/session", l.get(), ""),
    ];
    for (m, p, v, body) in reqs {
        let r = send(h.addr, m, p, &v, body).await;
        assert!(!r.body.contains(&l.csrf) && !has_hex64(&r.body), "{m} {p}: {}", r.body);
        assert!(!r.headers.iter().any(|(_, x)| x.contains(&l.csrf)), "{m} {p}");
    }
}

/// 網路白名單的移除：清單上的原樣 (含現在已被禁止的網域) 交給 core 確認；只擋長度與字元集
#[tokio::test]
async fn network_remove_accepts_entries_as_listed() {
    let h = start().await;
    let l = login(h.addr).await;
    for d in [
        "host.docker.internal",
        "localhost",
        "127.0.0.1",
        ".com.tw",
        "Example.com",
        ".github.com",
    ] {
        let r = send(
            h.addr,
            "POST",
            "/api/settings/network/remove",
            &l.post(),
            &json!({ "domain": d }).to_string(),
        )
        .await;
        assert_eq!((r.status, r.json()), (200, json!({})), "{d}");
        let last = h.core.last();
        assert_eq!(
            (last["op"].as_str(), &last["args"]),
            (Some("network.remove"), &json!({ "domain": d }))
        );
    }
    let n = h.core.ops().len();
    // 字元集 (ASCII graphic)、長度、型別、未知欄位、重複的 key
    let long = "a".repeat(255); // 上限 254 (`.` 加上最長 253 的網域)
    for body in [
        json!({"domain": ""}).to_string(),
        json!({"domain": " example.com"}).to_string(),
        json!({"domain": "example.com\n"}).to_string(),
        json!({"domain": "exa\u{0}mple.com"}).to_string(),
        json!({"domain": "ëxample.com"}).to_string(),
        json!({"domain": "example\u{202e}.com"}).to_string(),
        json!({ "domain": long }).to_string(),
        json!({"domain": 1}).to_string(),
        json!({"domain": ["a.com"]}).to_string(),
        json!({"domain": "a.com", "include_subdomains": true}).to_string(),
        r#"{"domain":"a.com","domain":"b.com"}"#.to_string(),
    ] {
        let r = send(h.addr, "POST", "/api/settings/network/remove", &l.post(), &body).await;
        assert_eq!(r.status, 400, "{body}");
    }
    assert_eq!(h.core.ops().len(), n, "nothing reaches the core");
}

/// 移除的結果只轉送 `covered_by`；沒有時為空物件
#[tokio::test]
async fn network_remove_reports_what_still_allows_the_domain() {
    let answer: Answer = Arc::new(|req: &Value| match req["op"].as_str()? {
        "network.remove" if req["args"]["domain"] == "api.example.com" => {
            reply_ok(req, json!({"covered_by": ".example.com"}))
        }
        _ => default_answer()(req),
    });
    let h = start_with(answer).await;
    let l = login(h.addr).await;
    for (domain, want) in [
        ("api.example.com", json!({"covered_by": ".example.com"})),
        ("github.com", json!({})),
    ] {
        let body = json!({ "domain": domain }).to_string();
        let r = send(h.addr, "POST", "/api/settings/network/remove", &l.post(), &body).await;
        assert_eq!((r.status, r.json()), (200, want));
    }
}

/// 批次暫停與恢復：一個請求一個 op，清單原樣交給 core；舊的單筆格式、空的、重複、超過上限、名稱不合規則、型別混淆、
/// 缺欄位、未知欄位、重複的 key 都在 titania 拒絕
#[tokio::test]
async fn pausing_is_one_strict_batch() {
    let h = start_with(Arc::new(|req: &Value| {
        let r = match req["op"].as_str()? {
            "network.pause" => json!({"still": [{"domain": "github.com", "covered_by": "ssh.prod"}]}),
            "ssh.pause" => json!({"start": false}),
            _ => return default_answer()(req),
        };
        reply_ok(req, r)
    }))
    .await;
    let l = login(h.addr).await;
    let npm = |n: &str| json!({"ecosystem": "npm", "name": n});
    let cases = [
        (
            "/api/settings/network/pause",
            "network.pause",
            "domains",
            json!(["github.com", ".Example.com", "10.0.0.5:22"]),
            500,
        ),
        (
            "/api/settings/packages/pause",
            "packages.pause",
            "packages",
            json!([npm("react"), npm("@types/*")]),
            500,
        ),
        (
            "/api/environments/ssh/pause",
            "ssh.pause",
            "names",
            json!(["prod", "stage"]),
            32,
        ),
        (
            "/api/environments/secrets/pause",
            "env_secrets.pause",
            "names",
            json!(["SENTRY_TOKEN", "B"]),
            32,
        ),
        (
            "/api/environments/secret-files/pause",
            "env_secret_files.pause",
            "names",
            json!(["app.env", "a.yml"]),
            16,
        ),
    ];
    for (path, op, key, good, max) in cases {
        let with = |list: Value| {
            let mut a = json!({"paused": true});
            a[key] = list;
            if op.starts_with("env_") {
                a["environment"] = json!("web");
            }
            a
        };
        for paused in [true, false] {
            let mut body = with(good.clone());
            body["paused"] = json!(paused);
            let n = h.core.ops().len();
            let r = send(h.addr, "POST", path, &l.post(), &body.to_string()).await;
            assert_eq!(r.status, 200, "{path}: {}", r.body);
            assert_eq!(h.core.ops().len(), n + 1, "{path}: one op for the batch");
            let last = h.core.last();
            assert_eq!((last["op"].as_str(), &last["args"]), (Some(op), &body));
        }
        let n = h.core.ops().len();
        let one = |s: String| if key == "packages" { npm(&s) } else { json!(s) };
        let many: Vec<Value> = (0..=max).map(|i| one(format!("p{i}"))).collect();
        let text = with(good.clone()).to_string();
        let mut bad = vec![
            with(json!([])).to_string(),
            with(json!(many)).to_string(),
            with(json!([good[0], good[0]])).to_string(),
            with(good[0].clone()).to_string(),
            with(json!([good[0], ""])).to_string(),
            with(json!([one("../../settings.toml\u{0}".into())])).to_string(),
            with(json!([one("a\u{202e}b".into())])).to_string(),
            with(json!([one(" a".into())])).to_string(),
            with(json!([1])).to_string(),
            with(Value::Null).to_string(),
            text.replacen("true", "\"true\"", 1),
            text.replacen("true", "1", 1),
            text.replacen("\"paused\":true", "\"paused\":true,\"paused\":false", 1),
            text.replacen("\"paused\":true", "\"paused\":true,\"all\":true", 1),
            text.replacen(",\"paused\":true", "", 1),
            // 舊的單筆格式
            json!({"domain": "github.com", "paused": true}).to_string(),
        ];
        if op.starts_with("env_") {
            for env in [json!("../web"), json!("Web"), Value::Null] {
                let mut a = with(good.clone());
                a["environment"] = env;
                bad.push(a.to_string());
            }
        }
        for body in bad {
            let r = send(h.addr, "POST", path, &l.post(), &body).await;
            assert_eq!(r.status, 400, "{path} {body}");
        }
        let r = send(h.addr, "GET", path, &l.get(), "").await;
        assert_eq!(r.status, 405);
        assert_eq!(h.core.ops().len(), n, "{path}: nothing reaches the core");
    }
    let body = json!({"domains": ["github.com"], "paused": true}).to_string();
    let r = send(h.addr, "POST", "/api/settings/network/pause", &l.post(), &body).await;
    assert_eq!(r.json()["still"][0]["covered_by"], "ssh.prod");
}

/// 套件的批次移除：一個請求一個 op (core 只重建一次 portia)；舊的單筆格式、空的、重複、超過上限、型別混淆、
/// 未知欄位、重複的 key 都在 titania 拒絕
#[tokio::test]
async fn packages_remove_is_one_batch() {
    let h = start().await;
    let l = login(h.addr).await;
    let body = json!({"packages": [
        {"ecosystem": "npm", "name": "react"},
        {"ecosystem": "pypi", "name": "requests"},
        {"ecosystem": "npm", "name": "@types/*"}
    ]});
    let n = h.core.ops().len();
    let r = send(
        h.addr,
        "POST",
        "/api/settings/packages/remove",
        &l.post(),
        &body.to_string(),
    )
    .await;
    assert_eq!((r.status, r.json()), (200, json!({})), "{}", r.body);
    assert_eq!(h.core.ops().len(), n + 1, "one op for the batch");
    let last = h.core.last();
    assert_eq!((last["op"].as_str(), &last["args"]), (Some("packages.remove"), &body));
    let many: Vec<Value> = (0..501)
        .map(|i| json!({"ecosystem": "npm", "name": format!("p{i}")}))
        .collect();
    let n = h.core.ops().len();
    for body in [
        json!({"ecosystem": "npm", "name": "react"}).to_string(),
        json!({"packages": []}).to_string(),
        json!({ "packages": many }).to_string(),
        json!({"packages": [{"ecosystem": "npm", "name": "react"}, {"ecosystem": "npm", "name": "react"}]}).to_string(),
        json!({"packages": [{"ecosystem": "npm", "name": "Re%61ct"}]}).to_string(),
        json!({"packages": [{"ecosystem": "npm", "name": 1}]}).to_string(),
        json!({"packages": [{"ecosystem": "npm", "name": "react", "environment": "web"}]}).to_string(),
        json!({"packages": [{"ecosystem": "npm", "name": "react"}], "all": true}).to_string(),
        r#"{"packages":[{"ecosystem":"npm","name":"a"}],"packages":[{"ecosystem":"npm","name":"b"}]}"#.to_string(),
        r#"{"packages":[{"ecosystem":"npm","name":"a","name":"b"}]}"#.to_string(),
    ] {
        let r = send(h.addr, "POST", "/api/settings/packages/remove", &l.post(), &body).await;
        assert_eq!(r.status, 400, "{body}");
    }
    assert_eq!(h.core.ops().len(), n, "nothing reaches the core");
}

/// 設定：讀取以固定結構回傳、寫入原樣交給 core、結果重新序列化
#[tokio::test]
async fn settings_config_round_trip() {
    let h = start().await;
    let l = login(h.addr).await;
    let r = send(h.addr, "GET", "/api/settings/config", &l.get(), "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(h.core.last()["op"], "config.get");
    assert_eq!(r.json()["entries"][1]["pending"], true);
    assert_eq!(r.json()["entries"][2]["writable"], false);
    assert_eq!(r.json()["entries"][4]["value"], Value::Null);
    let changes = json!({"changes": [
        {"key": "engine", "value": "docker"},
        {"key": "agent.telemetry", "value": false},
        {"key": "web.chat_minutes", "value": 3},
        {"key": "gitlab.trusted_users", "value": ["alice", "bob"]},
        {"key": "agent.memory", "value": null},
        {"key": "workspace", "value": "/Volumes/Work"}
    ]});
    let r = send(h.addr, "POST", "/api/settings/config", &l.post(), &changes.to_string()).await;
    assert_eq!(
        (r.status, r.json()),
        (200, json!({"saved": 1, "proposed": 1})),
        "{}",
        r.body
    );
    assert_eq!(h.core.last()["op"], "config.set");
    assert_eq!(h.core.last()["args"], changes);
    let r = send(
        h.addr,
        "POST",
        "/api/settings/config/cancel",
        &l.post(),
        r#"{"key":"workspace"}"#,
    )
    .await;
    assert_eq!((r.status, r.json()), (200, json!({})));
    assert_eq!(
        (h.core.last()["op"].as_str(), &h.core.last()["args"]),
        (Some("config.cancel"), &json!({"key": "workspace"}))
    );
    // 允許的 method
    let r = send(h.addr, "PUT", "/api/settings/config", &l.post(), "{}").await;
    assert_eq!(r.status, 405);
    assert_eq!(r.header("allow"), Some("GET, POST"));
    let r = send(h.addr, "GET", "/api/settings/config/cancel", &l.get(), "").await;
    assert_eq!(r.status, 405);
}

/// core 回了多餘或型別不對的欄位：不轉送
#[tokio::test]
async fn settings_config_results_have_a_fixed_structure() {
    let h = start_with(Arc::new(|req: &Value| {
        let r = match req["op"].as_str()? {
            "config.get" => json!({"entries": [
                {"key": "engine", "value": "auto", "writable": true, "pending": false, "secret": "s3cr3t"}
            ]}),
            "config.set" => json!({"saved": 1, "proposed": 0, "token": "s3cr3t"}),
            _ => json!({}),
        };
        reply_ok(req, r)
    }))
    .await;
    let l = login(h.addr).await;
    let r = send(h.addr, "GET", "/api/settings/config", &l.get(), "").await;
    assert_eq!(r.status, 502);
    assert!(!r.body.contains("s3cr3t"));
    let r = send(
        h.addr,
        "POST",
        "/api/settings/config",
        &l.post(),
        r#"{"changes":[{"key":"engine","value":"docker"}]}"#,
    )
    .await;
    assert_eq!(r.status, 502);
    assert!(!r.body.contains("s3cr3t"));
}

/// 鍵 (大小寫、空白、全形、零寬)、型別混淆、結構 (陣列、重複與未知欄位)、數量：一律 400，不到 core
#[tokio::test]
async fn settings_config_rejects_bypass_attempts() {
    let h = start().await;
    let l = login(h.addr).await;
    let n = h.core.ops().len();
    let one = |k: &str, v: Value| json!({"changes": [{"key": k, "value": v}]}).to_string();
    let too_many: Vec<Value> = (0..65).map(|_| json!({"key": "engine", "value": "auto"})).collect();
    let cases: Vec<(String, Option<&str>)> = vec![
        // 鍵
        (one("Engine", json!("auto")), Some("key")),
        (one("engine ", json!("auto")), Some("key")),
        (one("gitlab.URL", json!("https://g")), Some("key")),
        (one("gitlab.ｕrl", json!("https://g")), Some("key")),
        (one("gitlab.url\u{200b}", json!("https://g")), Some("key")),
        (one("../settings", json!("x")), Some("key")),
        (one("gitlab.token", json!("x")), Some("key")),
        (one("secret.github", json!("x")), Some("key")),
        // 型別混淆與選項
        (one("agent.telemetry", json!("true")), Some("value")),
        (one("agent.telemetry", json!(1)), Some("value")),
        (one("web.chat_minutes", json!("3")), Some("value")),
        (one("web.chat_minutes", json!(3.0)), Some("value")),
        (one("web.chat_minutes", json!(-1)), Some("value")),
        (one("agent.memory", json!(["16g"])), Some("value")),
        (one("agent.memory", json!({"a": 1})), Some("value")),
        (one("engine", json!("Docker")), Some("value")),
        (one("agent.git_user_name", json!("a\u{202e}b")), Some("value")),
        (one("gitlab.trusted_users", json!("alice,bob")), Some("value")),
        // 結構
        (r#"{"changes":[["engine","auto"]]}"#.into(), None),
        (r#"{"changes":["engine"]}"#.into(), None),
        (r#"{"changes":{"key":"engine","value":"auto"}}"#.into(), None),
        (r#"{"changes":[{"key":"engine"}]}"#.into(), None),
        (r#"{"changes":[{"value":"auto"}]}"#.into(), None),
        (
            r#"{"changes":[{"key":"engine","value":"auto","level":"direct"}]}"#.into(),
            None,
        ),
        (
            r#"{"changes":[{"key":"engine","value":"auto"}],"confirm":true}"#.into(),
            None,
        ),
        // 重複的 key：欄位歸屬不一定，但一律拒絕
        (
            r#"{"changes":[{"key":"engine","key":"web.port","value":"auto"}]}"#.into(),
            Some("*"),
        ),
        (
            r#"{"changes":[{"key":"agent.memory","value":"8g","value":"16g"}]}"#.into(),
            None,
        ),
        (
            r#"{"changes":[{"key":"engine","value":"auto"}],"changes":[]}"#.into(),
            None,
        ),
        (r#"[{"key":"engine","value":"auto"}]"#.into(), None),
        // 數量與重複的鍵
        (r#"{"changes":[]}"#.into(), Some("changes")),
        (json!({ "changes": too_many }).to_string(), Some("changes")),
        (
            r#"{"changes":[{"key":"engine","value":"auto"},{"key":"engine","value":"docker"}]}"#.into(),
            Some("key"),
        ),
    ];
    for (body, field) in &cases {
        let r = send(h.addr, "POST", "/api/settings/config", &l.post(), body).await;
        assert_eq!(r.status, 400, "{body}: {}", r.body);
        if *field != Some("*") {
            assert_eq!(r.json()["field"].as_str(), *field, "{body}");
        }
    }
    for body in [
        r#"{"key":"Workspace"}"#,
        r#"{"key":"workspace","value":"/x"}"#,
        r#"{"key":["workspace"]}"#,
        r#"{"key":"workspace","key":"gitlab.url"}"#,
        r#"["workspace"]"#,
    ] {
        let r = send(h.addr, "POST", "/api/settings/config/cancel", &l.post(), body).await;
        assert_eq!(r.status, 400, "{body}");
    }
    // 套用提案沒有 API
    for path in [
        "/api/settings/config/apply",
        "/api/settings/config/confirm",
        "/api/settings/config/",
        "/api/settings/CONFIG",
        "/api/settings/config%2Fcancel",
    ] {
        let r = send(h.addr, "POST", path, &l.post(), r#"{"key":"workspace"}"#).await;
        assert_eq!(r.status, 404, "{path}");
    }
    // body 上限 64 KiB
    let big = one("agent.git_user_name", json!("a".repeat(70 * 1024)));
    let r = send(h.addr, "POST", "/api/settings/config", &l.post(), &big).await;
    assert_eq!(r.status, 413);
    assert_eq!(h.core.ops().len(), n, "nothing reaches the core: {:?}", h.core.ops());
}

/// Secret：只寫、值不回傳也不出現在錯誤；名稱完全相等；不能寫 web-password 與 db-*
#[tokio::test]
async fn secrets_are_write_only_and_strict() {
    let h = start().await;
    let l = login(h.addr).await;
    let value = "glpat-SECRETVALUE-1234567890";
    for name in ["anthropic-api-key", "claude-oauth-token", "gitlab-bot-token"] {
        let body = json!({"name": name, "value": value}).to_string();
        let r = send(h.addr, "POST", "/api/settings/secrets", &l.post(), &body).await;
        assert_eq!((r.status, r.json()), (200, json!({})), "{name}");
        assert!(!r.body.contains(value) && !r.headers.iter().any(|(_, v)| v.contains(value)));
        assert_eq!(
            (h.core.last()["op"].as_str(), &h.core.last()["args"]),
            (Some("secrets.set"), &json!({"name": name, "value": value}))
        );
    }
    let n = h.core.ops().len();
    let long = "a".repeat(4096);
    let cases = [
        // 名稱
        (json!({"name": "web-password", "value": value}), Some("name")),
        (json!({"name": "db-password", "value": value}), Some("name")),
        (json!({"name": "github", "value": value}), Some("name")),
        (json!({"name": "db-admin-password", "value": value}), Some("name")),
        (json!({"name": "GitLab-Bot-Token", "value": value}), Some("name")),
        (json!({"name": "gitlab-bot-token ", "value": value}), Some("name")),
        (
            json!({"name": "gitlab-bot-token\u{200b}", "value": value}),
            Some("name"),
        ),
        (json!({"name": "gitlab_bot_token", "value": value}), Some("name")),
        (json!({"name": "../gitlab-bot-token", "value": value}), Some("name")),
        (json!({"name": ["gitlab-bot-token"], "value": value}), None),
        // 值
        (json!({"name": "gitlab-bot-token", "value": ""}), Some("value")),
        (
            json!({"name": "gitlab-bot-token", "value": format!("{value} ")}),
            Some("value"),
        ),
        (
            json!({"name": "gitlab-bot-token", "value": format!("{value}\n")}),
            Some("value"),
        ),
        (
            json!({"name": "gitlab-bot-token", "value": format!("{value}\u{202e}")}),
            Some("value"),
        ),
        (
            json!({"name": "gitlab-bot-token", "value": format!("{value}é")}),
            Some("value"),
        ),
        (json!({ "name": "gitlab-bot-token", "value": long }), Some("value")),
        (json!({"name": "gitlab-bot-token", "value": 1}), None),
        (json!({"name": "gitlab-bot-token", "value": null}), None),
        // 結構
        (json!({"name": "gitlab-bot-token"}), None),
        (
            json!({"name": "gitlab-bot-token", "value": value, "replace": true}),
            None,
        ),
    ];
    for (body, field) in &cases {
        let r = send(h.addr, "POST", "/api/settings/secrets", &l.post(), &body.to_string()).await;
        assert_eq!(r.status, 400, "{body}");
        assert_eq!(r.json()["field"].as_str(), *field, "{body}");
        assert!(!r.body.contains(value), "the value never comes back: {}", r.body);
    }
    for body in [
        format!(r#"{{"name":"gitlab-bot-token","name":"web-password","value":"{value}"}}"#),
        format!(r#"{{"name":"gitlab-bot-token","value":"{value}","value":"x"}}"#),
        format!(r#"["gitlab-bot-token","{value}"]"#),
    ] {
        let r = send(h.addr, "POST", "/api/settings/secrets", &l.post(), &body).await;
        assert_eq!(r.status, 400, "{body}");
        assert!(!r.body.contains(value));
    }
    // 上限 8 KiB；刪除、讀值沒有 API
    let big = json!({"name": "gitlab-bot-token", "value": "a".repeat(9 * 1024)}).to_string();
    assert_eq!(
        send(h.addr, "POST", "/api/settings/secrets", &l.post(), &big)
            .await
            .status,
        413
    );
    for (m, path) in [
        ("POST", "/api/settings/secrets/github"),
        ("GET", "/api/settings/secrets/github"),
        ("DELETE", "/api/settings/secrets"),
        ("POST", "/api/settings/secrets/remove"),
    ] {
        let hd = if m == "GET" { l.get() } else { l.post() };
        let r = send(h.addr, m, path, &hd, "{}").await;
        assert!(r.status == 404 || r.status == 405, "{m} {path}: {}", r.status);
    }
    assert_eq!(h.core.ops().len(), n, "nothing reaches the core: {:?}", h.core.ops());
    // GET 仍只回狀態
    let r = send(h.addr, "GET", "/api/settings/secrets", &l.get(), "").await;
    assert_eq!(r.json(), json!([{"name": "github", "set": true, "updated": null}]));
}

/// 版本：唯讀；需要 session 與 CSRF；以固定結構回傳
#[tokio::test]
async fn version_is_read_only() {
    let h = start().await;
    let l = login(h.addr).await;
    let r = send(h.addr, "GET", "/api/settings/version", &l.get(), "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(h.core.last()["op"], "version");
    assert_eq!(r.json()["claude_code"], "2.1.335");
    assert_eq!(r.json()["agent_image_stale_days"], 9);
    let n = h.core.ops().len();
    let r = send(h.addr, "POST", "/api/settings/version", &l.post(), "{}").await;
    assert_eq!(r.status, 405);
    let r = send(h.addr, "GET", "/api/settings/version?x=1", &l.get(), "").await;
    assert_eq!(r.status, 400);
    assert_eq!(h.core.ops().len(), n, "nothing reaches the core");
}

// ---- 系統、Agent 資源、auto、稽核頁、log、學習模式、session

fn admin_answer() -> Answer {
    let base = default_answer();
    Arc::new(move |req: &Value| {
        let r = match req["op"].as_str()? {
            "system.stats" => json!({"containers": [{"name": "agent", "state": "running", "cpu_x10": 125,
                "mem_used": 1024, "mem_limit": 4096, "swap_used": 0, "swap_total": 10, "net_rx": 1, "net_tx": 2,
                "pids": 3, "ports": ""}], "cpus": 4, "mem_total": 8192, "swap_total": 10, "swap_used": 0}),
            // 多的欄位：502 (不轉送)
            "agents.usage" => json!({"agents": [{"name": "main", "cpu_x10": 1, "mem": 2, "background": 0,
                "procs": [{"pid": 5, "command": "claude", "cpu_x10": 1, "mem": 2, "seconds": 3, "environ": "SECRET=x"}]}]}),
            "tasks.detail" => {
                json!({"events": [{"ts": "2026-12-02T00:00:00Z", "actor": "user", "event": "added"}], "url": null})
            }
            "auto.status" => {
                json!({"agents": [{"name": "reviewer", "environment": "default", "running": []}], "turn_minutes": 300,
                "gitlab_ready": true, "waiting": [], "waiting_total": 0, "history": [], "finished": [], "today_done": 0, "today_failed": 0})
            }
            "agents.get" => {
                json!({"name": "reviewer", "environment": "default", "model": "opus", "coordinates": [], "memory": "", "settings": "{}",
                "memory_sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
                "settings_sha256": "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a",
                "usage": {"tools": [{"name": "Bash", "count": 3, "failures": 1}],
                "skills": [{"name": "pdf", "count": 1}], "tokens": [{"model": "m", "input": 1, "output": 2,
                "cache_read": 3, "cache_creation": 4, "turns": 1}], "last_ms": 1, "hook_warning": false}})
            }
            "environments.list" => json!([{"name": "default", "domains_mode": "inherit", "domains": [],
                "packages_mode": "inherit", "npm": [], "nuget": [], "pypi": [], "package_requests": "approve",
                "lifecycle": "idle", "idle_minutes": 30, "memory": "", "effective_domains": 2, "effective_packages": 0,
                "agents": ["reviewer"], "forwards": [5173], "ssh": [{"name": "prod", "destinations": ["deploy@prod.example.com:22"],
                "fingerprint": null, "authorized_key": null, "host_fingerprints": []}], "secrets": [{"name": "SENTRY_TOKEN", "about": "", "ready": true}],
                "secret_files": [{"name": "app.env", "about": "", "bytes": 12, "ready": true}],
                "mcp": [{"name": "sentry", "url": "https://mcp.example.com/mcp", "secret": "SENTRY_TOKEN", "agents": ["dev"]}],
                "settings": "{}", "claude_edit": {"phase": "review",
                "minutes": 30, "until_ms": null, "proposal": {"settings": "{}", "memory": "", "lost": [], "risky": []}},
                "container": "running", "components": [{"component": "node@26", "version": "26.3.0", "digest": null, "installed_ms": 1}],
                "components_job": null, "crates_io": false}]),
            "environments.component_versions" => json!({"items": ["26.3.0", "26"]}),
            "environments.components_check" => json!({"items": ["node@26"]}),
            "mirrors.list" => json!([{"project_id": 7, "project": "g/p", "bytes": 10, "fetched_ms": 1, "repos": 1}]),
            "claude.get" => json!({"memory": "# m", "settings": "{}"}),
            "claude.set" => json!({"saved": false, "needs_confirm": ["settings.json: hooks"]}),
            "agents.memories" => {
                json!({"files": [{"file": "MEMORY.md", "about": "", "bytes": 3, "lines": 1, "modified_ms": 1,
                "sha256": "ab".repeat(32), "readable": true, "hits": [{"line": 1, "text": "x"}]}], "more": false})
            }
            "agents.memory" | "agents.memory_save" => json!({"text": "- x", "sha256": "ab".repeat(32)}),
            "agents.file" => json!({"text": "# review rules\n- be strict", "sha256": "ab".repeat(32)}),
            "forward.list" => json!([]),
            "forward.ports" => json!([{"environment": "default", "port": 3000, "process": ""}]),
            "tasks.mr" => json!({"id": 9}),
            "tasks.dispatch" => json!({"results": [{"kind": "mr", "project": "g/p", "iid": 5, "task_id": 9,
                "state": "queued", "note": null}]}),
            "audit.summary" => json!({"tool_calls": 1, "tool_failures": 0, "rejected_tools": 0, "egress": 0,
                "egress_blocked": 0, "package_requests": 0, "package_denied": 0, "unparsed": 0, "missing": []}),
            "audit.records" => json!({"entries": [{"ts": "2026-12-02T00:00:00Z", "agent": "main", "name": "Bash",
                "group": "", "detail": "ls", "outcome": "ok"}], "total": 1}),
            "audit.host" => json!({"entries": [], "total": 0}),
            "pending.list" => json!([{"kind": "proposals", "count": 1}]),
            "terms.get" => json!({"auth": "oauth", "level": "blocked", "people": ["alice", "<b>bob</b>"],
                "environments": [], "message": "已停止處理 GitLab 任務"}),
            "config.check" => json!({"would_block": true, "message": "變更後將停止處理 GitLab 任務"}),
            "quota.get" => json!({"agent": "main", "updated": 1, "five_hour": {"used": 42, "resets_at": 2},
                "seven_day": null}),
            "usage.get" => json!({"from_ms": 1, "bucket_ms": 60000, "trend": [{"input": 1, "output": 2,
                "cache_read": 3, "cache_creation": 4, "cache_creation_1h": 1}], "sessions": [], "agents": ["main"], "tool_names": ["Bash"], "session_count": 0, "models": [], "tools": [], "skills": [],
                "talks": {"threads": [{"id": "t1", "agent": "dev", "title": null, "root": "main"}],
                          "list": [{"from": "agent:main", "to": "thread:t1", "count": 2, "last_ms": 1, "kinds": {"spawn": 1, "message": 1}}]}}),
            "usage.session" => json!({"found": false, "main": null, "subagents": []}),
            "dashboard.get" => json!({"from_ms": 1, "bucket_ms": 300000, "trend": [{"done": 1, "failed": 0,
                "approvals": 2}], "approvals": {"requested": 2, "decided": 1, "avg_response_s": 60, "expired": 0},
                "agents": [{"name": "main", "run_ms": 1, "done": 1, "failed": 0, "tools": 3, "tool_failures": 1,
                "input_tokens": 10, "output_tokens": 5, "strip": [0, 1, 2, 3]}], "reviews": [{"agent": "main",
                "name": "mr-34", "repo": "team/app", "items": 4, "tagged": 2, "tags": {"security": 2}}],
                "decoys": [{"environment": "default", "path": "/opt/backup/.env", "events": ["open"],
                "at": "2026-12-07T00:00:00Z"}],
                "agent_meta": [{"name": "main", "environment": "default", "model": "opus",
                "repos": 1}], "env_ips": [{"environment": "default", "ip": "10.231.0.10"}],
                "security": [{"ts_ms": 1, "kind": "decoy", "target": "default: /opt/backup/.env",
                "action": "stopped"}], "gitlab": [{"ts_ms": 1, "kind": "push", "op": "push", "project": "g/p",
                "agent": "main", "result": "ok"}], "gitlab_polled_ms": 1, "repos": [{"agent": "main",
                "path": "gitlab/g/p/1/repo", "project": "g/p", "created_ms": 1, "state": "synced", "ahead": 0, "dirty": true, "bytes": 1024}],
                "system": [{"cpu": 480, "ram": 500, "swap": null, "disk": 730}, null]}),
            "logs.get" => json!({"entries": [{"ts_ms": 1, "source": "egress-1", "message": "a"}]}),
            "learn.status" => json!({"state": "review", "started_ms": 1, "until_ms": 2}),
            "learn.review" => {
                json!({"items": [{"ecosystem": "npm", "name": "left-pad", "versions": ["1.3.0"], "count": 2, "first_ms": 1, "last_ms": 2, "clients": ["default"], "similar_to": null}],
                    "truncated": true, "skipped": ["npm \"evil*\""]})
            }
            "auto.start"
            | "auto.stop"
            | "auto.order"
            | "learn.start"
            | "learn.stop"
            | "learn.apply"
            | "agents.save"
            | "environments.save"
            | "environments.delete"
            | "tasks.transfer"
            | "forward.start"
            | "forward.db"
            | "forward.stop"
            | "decoy.ack" => json!({}),
            "session.login" | "session.logout" | "web.view" | "web.suppressed" => json!({}),
            _ => return base(req),
        };
        reply_ok(req, r)
    })
}

/// 條款風險：`/api/terms` 以固定結構回傳 (core 多送的欄位或型別不對時不轉送)；
/// `/api/settings/config/check` 與儲存相同的格式檢查 (未知欄位、重複的 key、表外的鍵在 titania 就拒絕)，不寫入
#[tokio::test]
async fn terms_and_config_check() {
    let h = start_with(admin_answer()).await;
    let l = login(h.addr).await;
    let r = send(h.addr, "GET", "/api/terms", &l.get(), "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    let v: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["people"], json!(["alice", "<b>bob</b>"]));
    assert_eq!(v["level"], "blocked");
    let ok = r#"{"changes":[{"key":"gitlab.trusted_users","value":["alice","bob"]}]}"#;
    let r = send(h.addr, "POST", "/api/settings/config/check", &l.post(), ok).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(h.core.last()["op"], "config.check");
    assert_eq!(serde_json::from_str::<Value>(&r.body).unwrap()["would_block"], true);
    for bad in [
        r#"{"changes":[{"key":"gitlab.trusted_users","value":["alice"]}],"save":true}"#,
        r#"{"changes":[{"key":"gitlab.trusted_users","value":["a"]},{"key":"gitlab.trusted_users","value":["b"]}]}"#,
        r#"{"changes":[{"key":"GITLAB.trusted_users","value":["a"]}]}"#,
        r#"{"changes":[{"key":"web.password","value":"x"}]}"#,
        r#"{"changes":[]}"#,
        r#"{"changes":"gitlab.trusted_users"}"#,
    ] {
        let before = h.core.ops().len();
        let r = send(h.addr, "POST", "/api/settings/config/check", &l.post(), bad).await;
        assert_eq!(r.status, 400, "{bad}: {}", r.body);
        assert_eq!(h.core.ops().len(), before, "{bad}");
    }
}

/// 新的 GET API：以 proto 的型別嚴格解析 core 的結果、以固定結構回傳
#[tokio::test]
async fn admin_views_have_a_fixed_structure() {
    let h = start_with(admin_answer()).await;
    let l = login(h.addr).await;
    for (path, op) in [
        ("/api/system", "system.stats"),
        ("/api/tasks/7/events", "tasks.detail"),
        ("/api/auto", "auto.status"),
        ("/api/audit/summary?days=7", "audit.summary"),
        (
            "/api/audit/records?kind=tools&days=7&q=git&agent=main&outcome=all&page=1&size=20",
            "audit.records",
        ),
        (
            "/api/audit/host?days=7&q=&category=main&origin=web&event=web_login&page=1&size=50",
            "audit.host",
        ),
        ("/api/pending", "pending.list"),
        ("/api/terms", "terms.get"),
        ("/api/logs?service=egress-oberon&lines=500", "logs.get"),
        ("/api/learn", "learn.status"),
        ("/api/agents/detail?name=reviewer", "agents.get"),
        ("/api/agents/memories?name=reviewer&q=", "agents.memories"),
        ("/api/agents/memories?name=reviewer&q=pnpm", "agents.memories"),
        ("/api/agents/memory?name=reviewer&file=MEMORY.md", "agents.memory"),
        ("/api/environments", "environments.list"),
        ("/api/mirrors", "mirrors.list"),
        ("/api/settings/claude", "claude.get"),
        ("/api/forwards", "forward.list"),
        ("/api/forwards/ports", "forward.ports"),
        ("/api/quota", "quota.get"),
        ("/api/dashboard?range=24h", "dashboard.get"),
        ("/api/learn/review", "learn.review"),
    ] {
        let r = send(h.addr, "GET", path, &l.get(), "").await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        assert_eq!(h.core.last()["op"], op, "{path}");
    }
    assert_eq!(h.core.last()["args"], json!({}), "learn.review takes no arguments");
    let r = send(
        h.addr,
        "GET",
        "/api/audit/records?kind=hosts&days=1&q=&agent=&outcome=all&page=2&size=100",
        &l.get(),
        "",
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        h.core.last()["args"],
        json!({"kind": "hosts", "days": 1, "q": "", "agent": "", "outcome": "all", "page": 2, "size": 100})
    );
    // core 的結果有多的欄位 (例如 environ)：502
    let r = send(h.addr, "GET", "/api/agents/usage", &l.get(), "").await;
    assert_eq!(r.status, 502, "{}", r.body);
    assert!(!r.body.contains("SECRET"));
}

/// Agent 的待辦已移除：`/api/agents/todos` 與其變形都是 404，不送到 core
#[tokio::test]
async fn agent_todos_are_gone() {
    let h = start_with(admin_answer()).await;
    let l = login(h.addr).await;
    let n = h.core.ops().len();
    for (m, path, status) in [
        ("GET", "/api/agents/todos", 404),
        ("GET", "/api/agents/todos?agent=main", 404),
        ("POST", "/api/agents/todos", 404),
        ("GET", "/api/agents/TODOS", 404),
        ("GET", "/api/agents/%74odos", 404),
        ("GET", "/api/todo", 404),
    ] {
        let hdrs = if m == "POST" { l.post() } else { l.get() };
        let body = if m == "POST" { "{}" } else { "" };
        let r = send(h.addr, m, path, &hdrs, body).await;
        assert_eq!(r.status, status, "{m} {path}: {}", r.body);
    }
    assert_eq!(h.core.ops().len(), n, "nothing reaches the core: {:?}", h.core.ops());
}

/// Auto 執行的 session id (16 個小寫 hex 或空字串) 與編號 (0..=999) 照原樣回給畫面；其他 (大小寫、長度、非 hex、隱藏字元、
/// 型別不符、缺少) 502，不轉送
#[tokio::test]
async fn auto_run_session_is_strict() {
    let run = json!({"run_id": 1, "agent": "reviewer", "session": "3f9a2c71d04be58e", "slot": 1, "task_id": 2, "task_title": null,
        "started_ms": 1, "ended_ms": null, "result": null});
    let status = |run: Value| {
        json!({"agents": [{"name": "reviewer", "environment": "default", "running": [run.clone()]}], "turn_minutes": 300,
            "gitlab_ready": true, "waiting": [], "waiting_total": 0, "history": [run], "finished": [], "today_done": 0, "today_failed": 0})
    };
    let with = |f: &dyn Fn(&mut Value)| {
        let mut v = run.clone();
        f(&mut v);
        v
    };
    let cases = [
        (run.clone(), 200),
        (with(&|v| v["session"] = json!("")), 200),
        (with(&|v| v["slot"] = json!(0)), 200),
        (with(&|v| v["slot"] = json!(1000)), 502),
        (with(&|v| v["slot"] = json!(-1)), 502),
        (with(&|v| v["slot"] = json!("1")), 502),
        (with(&|v| v["session"] = json!("3F9A2C71D04BE58E")), 502),
        (with(&|v| v["session"] = json!("3f9a2c71d04be58")), 502),
        (with(&|v| v["session"] = json!("3f9a2c71d04be58e0")), 502),
        (with(&|v| v["session"] = json!("3f9a2c71d04be5\u{e9}")), 502),
        (with(&|v| v["session"] = json!("3f9a2c71d04be58\u{202e}")), 502),
        (with(&|v| v["session"] = json!("SECRET=xxxxxxxxx")), 502),
        (with(&|v| v["session"] = json!(null)), 502),
        (with(&|v| v["session"] = json!(1)), 502),
        (
            with(&|v| {
                v.as_object_mut().unwrap().remove("session");
            }),
            502,
        ),
    ];
    for (run, want) in cases {
        let reply = status(run.clone());
        let h = start_with(Arc::new(move |req: &Value| match req["op"].as_str()? {
            "auto.status" => reply_ok(req, reply.clone()),
            _ => admin_answer()(req),
        }))
        .await;
        let l = login(h.addr).await;
        let r = send(h.addr, "GET", "/api/auto", &l.get(), "").await;
        assert_eq!(r.status, want, "{run}: {}", r.body);
        if want == 200 {
            assert_eq!(r.json()["agents"][0]["running"][0]["session"], run["session"]);
            assert_eq!(r.json()["history"][0]["session"], run["session"]);
            assert_eq!(r.json()["history"][0]["slot"], run["slot"]);
        } else {
            assert!(!r.body.contains("SECRET"), "{}", r.body);
        }
    }
}

/// 查詢字串：key 白名單、全部必填、不可重複；值以 proto 的型別檢查並指出欄位；不合格的不送到 core
#[tokio::test]
async fn admin_queries_reject_bypass_attempts() {
    let h = start_with(admin_answer()).await;
    let l = login(h.addr).await;
    let ok = "kind=tools&days=7&q=&agent=&outcome=all&page=1&size=20";
    for (query, field) in [
        // prompt 不在白名單
        ("kind=prompts&days=7&q=&agent=&outcome=all&page=1&size=20", Some("kind")),
        ("kind=Tools&days=7&q=&agent=&outcome=all&page=1&size=20", Some("kind")),
        ("kind=tools&days=0&q=&agent=&outcome=all&page=1&size=20", Some("days")),
        ("kind=tools&days=91&q=&agent=&outcome=all&page=1&size=20", Some("days")),
        ("kind=tools&days=07&q=&agent=&outcome=all&page=1&size=20", Some("days")),
        (
            "kind=tools&days=%2B7&q=&agent=&outcome=all&page=1&size=20",
            Some("days"),
        ),
        (
            "kind=tools&days=7&q=a%E2%80%AEb&agent=&outcome=all&page=1&size=20",
            Some("q"),
        ),
        ("kind=tools&days=7&q=a%0Ab&agent=&outcome=all&page=1&size=20", Some("q")),
        (
            "kind=tools&days=7&q=&agent=Main&outcome=all&page=1&size=20",
            Some("agent"),
        ),
        (
            "kind=tools&days=7&q=&agent=..%2Fx&outcome=all&page=1&size=20",
            Some("agent"),
        ),
        (
            "kind=tools&days=7&q=&agent=--json&outcome=all&page=1&size=20",
            Some("agent"),
        ),
        (
            "kind=tools&days=7&q=&agent=&outcome=all&page=1001&size=20",
            Some("page"),
        ),
        ("kind=tools&days=7&q=&agent=&outcome=all&page=1&size=21", Some("size")),
        (
            "kind=tools&days=7&q=&agent=&outcome=Failed&page=1&size=20",
            Some("outcome"),
        ),
        ("kind=tools&days=7&q=&agent=&outcome=&page=1&size=20", Some("outcome")),
        (
            "kind=tools&days=7&q=&agent=&outcome=--json&page=1&size=20",
            Some("outcome"),
        ),
        // 重複、未知、缺少
        ("kind=tools&days=7&q=&agent=&page=1&size=20", None),
        (
            "kind=tools&days=7&q=&agent=&outcome=all&outcome=failed&page=1&size=20",
            None,
        ),
        (
            "kind=tools&kind=hosts&days=7&q=&agent=&outcome=all&page=1&size=20",
            None,
        ),
        (
            "kind=tools&days=7&q=&agent=&outcome=all&page=1&size=20&limit=10000",
            None,
        ),
        ("kind=tools&days=7&q=&agent=&outcome=all&page=1", None),
        ("KIND=tools&days=7&q=&agent=&page=1&size=20", None),
    ] {
        let r = send(h.addr, "GET", &format!("/api/audit/records?{query}"), &l.get(), "").await;
        assert_eq!(r.status, 400, "{query}: {}", r.body);
        if let Some(f) = field {
            assert_eq!(r.json()["field"], f, "{query}");
        }
    }
    for path in [
        "/api/audit/host?days=7&q=&category=prompts&origin=all&event=&page=1&size=20",
        "/api/audit/host?days=7&q=&category=main&origin=agent&event=&page=1&size=20",
        "/api/audit/host?days=7&q=&category=main&origin=all&event=Web_Login&page=1&size=20",
        "/api/audit/summary?days=0",
        "/api/audit/summary?days=7&days=7",
        "/api/logs?service=..%2Fdaemon&lines=100",
        "/api/logs?service=agent-edit&lines=100",
        "/api/logs?service=egress&lines=99",
        "/api/logs?service=egress&lines=100&follow=1",
        "/api/system?x=1",
        "/api/tasks/7/events?all=1",
    ] {
        let r = send(h.addr, "GET", path, &l.get(), "").await;
        assert_eq!(r.status, 400, "{path}: {}", r.body);
    }
    assert!(h.core.ops().is_empty(), "nothing reaches the core: {:?}", h.core.ops());
    let r = send(h.addr, "GET", &format!("/api/audit/records?{ok}"), &l.get(), "").await;
    assert_eq!(r.status, 200);
}

/// 用量分析：範圍只有五種、session id 只能是小寫十六進位與 `-` (路徑穿越、大小寫、編碼、重複、多的參數都不送到 core)；
/// core 的結果有多的欄位時 502
#[tokio::test]
async fn usage_is_strict() {
    let h = start_with(admin_answer()).await;
    let l = login(h.addr).await;
    for range in ["1h", "5h", "24h", "7d", "30d"] {
        let r = send(
            h.addr,
            "GET",
            &format!("/api/usage?range={range}&agent=main&tool=Bash"),
            &l.get(),
            "",
        )
        .await;
        assert_eq!(r.status, 200, "{range}: {}", r.body);
        assert_eq!(h.core.last()["op"], "usage.get");
        assert_eq!(
            h.core.last()["args"],
            json!({"range": range, "agent": "main", "tool": "Bash"})
        );
    }
    let r = send(
        h.addr,
        "GET",
        "/api/usage/session?agent=main&session=2926dd8c-1234",
        &l.get(),
        "",
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        h.core.last()["args"],
        json!({"agent": "main", "session": "2926dd8c-1234"})
    );
    let n = h.core.ops().len();
    for path in [
        "/api/usage",
        "/api/usage?range=1H&agent=&tool=",
        "/api/usage?range=90d&agent=&tool=",
        "/api/usage?range=1h",
        "/api/usage?range=1h&agent=Main&tool=",
        "/api/usage?range=1h&agent=..%2Fx&tool=",
        "/api/usage?range=1h&agent=&range=7d&tool=",
        "/api/usage?range=1h&agent=&agent=main&tool=",
        // 每個參數必填、各一次
        "/api/usage?range=1h&agent=",
        "/api/usage?range=1h&agent=&tool=Bash&tool=Read",
        "/api/usage?range=1h&agent=&tool=a%00",
        "/api/usage?range=1h&agent=&tool=a%0Ab",
        "/api/usage?range=1h&agent=&tool=%E2%80%AE",
        "/api/usage?range=1h&agent=&tool=%FF",
        "/api/usage/session?agent=main",
        "/api/usage/session?agent=main&session=..%2F..%2Fetc%2Fpasswd",
        "/api/usage/session?agent=main&session=../x",
        "/api/usage/session?agent=main&session=2926DD8C-1234",
        "/api/usage/session?agent=main&session=2926dd8c%2F1234",
        "/api/usage/session?agent=main&session=2926dd8c%00aaaa",
        "/api/usage/session?agent=..%2Fmain&session=2926dd8c-1234",
        "/api/usage/session?agent=main&session=2926dd8c-1234&session=2926dd8c-5678",
        "/api/usage/session?agent=main&session=2926dd8c-1234&path=x",
    ] {
        let r = send(h.addr, "GET", path, &l.get(), "").await;
        assert_eq!(r.status, 400, "{path}: {}", r.body);
    }
    assert_eq!(h.core.ops().len(), n, "rejected requests do not reach the core");
}

/// 總覽：範圍只有三種 (大小寫、編碼、重複、多的參數都不送到 core)；解除誘餌檔的鎖是寫入 (POST、CSRF)，
/// 名稱照 Agent / Environment 的規則；core 的結果有多的欄位或百分比超出範圍時 502
#[tokio::test]
async fn dashboard_and_decoy_ack_are_strict() {
    let h = start_with(admin_answer()).await;
    let l = login(h.addr).await;
    for range in ["1h", "24h", "7d"] {
        let r = send(h.addr, "GET", &format!("/api/dashboard?range={range}"), &l.get(), "").await;
        assert_eq!(r.status, 200, "{range}: {}", r.body);
        assert_eq!(h.core.last()["args"], json!({"range": range}));
    }
    let n = h.core.ops().len();
    for path in [
        "/api/dashboard",
        "/api/dashboard?range=1H",
        "/api/dashboard?range=30d",
        "/api/dashboard?range=1h&range=7d",
        "/api/dashboard?range=1h&agent=main",
        "/api/dashboard?range=",
        "/api/quota?agent=main",
    ] {
        let r = send(h.addr, "GET", path, &l.get(), "").await;
        assert_eq!(r.status, 400, "{path}: {}", r.body);
    }
    for body in [
        r#"{}"#,
        r#"{"name":"Default"}"#,
        r#"{"name":"../default"}"#,
        r#"{"name":"default","name":"web"}"#,
        r#"{"name":"default","all":true}"#,
        r#"{"name":["default"]}"#,
        r#"["default"]"#,
    ] {
        let r = send(h.addr, "POST", "/api/decoy/ack", &l.post(), body).await;
        assert_eq!(r.status, 400, "{body}: {}", r.body);
    }
    // GET 不行
    let r = send(h.addr, "GET", "/api/decoy/ack", &l.get(), "").await;
    assert_ne!(r.status, 200);
    assert_eq!(h.core.ops().len(), n, "nothing reaches the core");
    let r = send(h.addr, "POST", "/api/decoy/ack", &l.post(), r#"{"name":"default"}"#).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(h.core.last()["op"], "decoy.ack");
    assert_eq!(h.core.last()["args"], json!({"name": "default"}));
}

/// core 的總覽結果多欄位或百分比超出範圍：502 (不轉送)
#[tokio::test]
async fn dashboard_results_are_checked() {
    let h = start_with(Arc::new(|req: &Value| {
        let r = match req["op"].as_str()? {
            "quota.get" => json!({"agent": "main", "updated": 1, "five_hour": {"used": 101, "resets_at": 2},
                "seven_day": null}),
            "dashboard.get" => json!({"from_ms": 1, "bucket_ms": 1, "trend": [], "approvals": {"requested": 0,
                "decided": 0, "avg_response_s": null, "expired": 0}, "agents": [], "reviews": [],
                "decoys": null, "agent_meta": [], "env_ips": [], "security": [], "gitlab": [],
                "gitlab_polled_ms": null, "repos": [], "system": [], "secret": "x"}),
            _ => return default_answer()(req),
        };
        reply_ok(req, r)
    }))
    .await;
    let l = login(h.addr).await;
    for path in ["/api/quota", "/api/dashboard?range=1h"] {
        let r = send(h.addr, "GET", path, &l.get(), "").await;
        assert_eq!(r.status, 502, "{path}: {}", r.body);
        assert!(!r.body.contains("secret"), "{path}");
    }
}

/// CLAUDE.md、Tool 權限的儲存結果：core 回了多餘的欄位 (例如未遮蔽的原文) 或 SHA-256 格式不對 (大寫、長度)：502，不轉送
#[tokio::test]
async fn agent_file_results_are_checked() {
    let base = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    for bad in [
        json!({"text": "[secret]", "sha256": "ab".repeat(32), "raw": "topsecretvalue"}),
        json!({"text": "x", "sha256": "AB".repeat(32)}),
        json!({"text": "x", "sha256": "ab".repeat(31)}),
        json!({"text": "x", "sha256": format!("{}\n", "ab".repeat(32))}),
        json!({"text": "x"}),
        json!({}),
    ] {
        let h = start_with(Arc::new(move |req: &Value| match req["op"].as_str()? {
            "agents.file" => reply_ok(req, bad.clone()),
            _ => default_answer()(req),
        }))
        .await;
        let l = login(h.addr).await;
        let body = format!(r#"{{"name":"rev","file":"memory","text":"x","base":"{base}"}}"#);
        let r = send(h.addr, "POST", "/api/agents/file", &l.post(), &body).await;
        assert_eq!(r.status, 502, "{}", r.body);
        assert!(!r.body.contains("topsecretvalue"));
    }
}

/// auto 與學習模式的寫入：期間的範圍、型別混淆、未知欄位、重複的 key；勾選的套件不可有萬用字元或重複
#[tokio::test]
async fn auto_and_learn_writes_are_strict() {
    let h = start_with(admin_answer()).await;
    let l = login(h.addr).await;
    for (path, body) in [
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","concurrency":5,"task_minutes":15,"rules":[],"model":null,"coordinates":[]}"#,
        ),
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":null,"coordinates":[],"x":1}"#,
        ),
        // 模型、已移除的監督欄位：省略、選項、大小寫、bidi、路徑穿越、重複、重複的 key、型別混淆
        ("/api/agents/save", r#"{"name":"a","environment":"default"}"#),
        // 工作模式、層數、effort、全部 Agent：大小寫、空白、未知、重複、`*` 混在清單、範圍外
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":null,"permission_mode":null,"coordinates":[],"modes":["Tasks"]}"#,
        ),
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":null,"permission_mode":null,"coordinates":[],"modes":["tasks","tasks"]}"#,
        ),
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":null,"permission_mode":null,"coordinates":["*","b"]}"#,
        ),
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":null,"permission_mode":null,"coordinates":[],"thread_depth":9}"#,
        ),
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":null,"permission_mode":null,"coordinates":[],"effort":"HIGH"}"#,
        ),
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":"--help","coordinates":[]}"#,
        ),
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":"Opus","coordinates":[]}"#,
        ),
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":"opus\u202e","coordinates":[]}"#,
        ),
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":null,"supervises":["b"],"coordinates":[]}"#,
        ),
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":null,"supervisors":["b"],"coordinates":[]}"#,
        ),
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":null,"model":"opus","coordinates":[]}"#,
        ),
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":null,"supervises":"b","coordinates":[]}"#,
        ),
        // permission mode：bypassPermissions (含大小寫變形) 與未知值
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":null,"permission_mode":"bypassPermissions","coordinates":[]}"#,
        ),
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":null,"permission_mode":"BYPASSPERMISSIONS","coordinates":[]}"#,
        ),
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":null,"permission_mode":"plan","permission_mode":"bypassPermissions","coordinates":[]}"#,
        ),
        // 指揮：路徑穿越、大小寫、重複、型別混淆、bidi、重複的 key、省略
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":null,"coordinates":["../b"]}"#,
        ),
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":null,"coordinates":["B"]}"#,
        ),
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":null,"coordinates":["b","b"]}"#,
        ),
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":null,"coordinates":"b"}"#,
        ),
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":null,"coordinates":["b\u202e"]}"#,
        ),
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":null,"coordinates":["a"],"coordinates":[]}"#,
        ),
        (
            "/api/agents/save",
            r#"{"name":"a","environment":"default","model":null}"#,
        ),
        (
            "/api/agents/file",
            r#"{"name":"a","file":"hooks","text":"","base":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
        ),
        (
            "/api/agents/file",
            r#"{"name":"a","file":"memory","text":"a\u202eb","base":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
        ),
        // 基準版本：必填、64 個小寫 hex
        ("/api/agents/file", r#"{"name":"a","file":"memory","text":""}"#),
        (
            "/api/agents/file",
            r#"{"name":"a","file":"memory","text":"","base":"0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF"}"#,
        ),
        (
            "/api/agents/file",
            r#"{"name":"a","file":"memory","text":"","base":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcde"}"#,
        ),
        (
            "/api/agents/file",
            r#"{"name":"a","file":"memory","text":"","base":null}"#,
        ),
        (
            "/api/agents/file",
            r#"{"name":"a","file":"memory","text":"","base":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","base":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
        ),
        (
            "/api/agents/memory/delete",
            r#"{"name":"a","file":"../a.md","base":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
        ),
        (
            "/api/agents/memory/delete",
            r#"{"name":"a","file":"a/b.md","base":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
        ),
        (
            "/api/agents/memory/delete",
            r#"{"name":"a","file":"a.txt","base":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
        ),
        (
            "/api/agents/memory/delete",
            r#"{"name":"a","file":".a.md","base":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
        ),
        (
            "/api/agents/memory/delete",
            r#"{"name":"a","file":"a\\b.md","base":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
        ),
        (
            "/api/agents/memory/delete",
            r#"{"name":"a","file":"a\u202e.md","base":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
        ),
        (
            "/api/agents/memory/delete",
            r#"{"name":"a","file":"a\u0000.md","base":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
        ),
        (
            "/api/agents/memory/delete",
            r#"{"name":"a","file":"A.MD","base":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
        ),
        (
            "/api/agents/memory/save",
            r#"{"name":"a","file":"a.md","text":"a\u202eb","base":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
        ),
        ("/api/agents/memory/save", r#"{"name":"a","file":"a.md","text":""}"#),
        (
            "/api/agents/memory/save",
            r#"{"name":"a","file":"a.md","text":"","base":"0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF"}"#,
        ),
        (
            "/api/agents/memory/save",
            r#"{"name":"a","file":"a.md","text":"","base":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","file":"b.md"}"#,
        ),
        (
            "/api/agents/memory/save",
            r#"{"name":"../a","file":"a.md","text":"","base":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
        ),
        (
            "/api/agents/memory/save",
            r#"{"name":"a","file":"a.md","text":"","base":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","path":"/x"}"#,
        ),
        ("/api/agents/memory/backup", r#"{"name":"../a"}"#),
        ("/api/agents/memory/backup", r#"{"name":"a","file":"a.md"}"#),
        ("/api/environments/delete", r#"{"name":"../x"}"#),
        ("/api/agents/rename", r#"{"name":"a","to":"../b"}"#),
        ("/api/agents/rename", r#"{"name":"a","to":"B"}"#),
        ("/api/agents/rename", r#"{"name":"a"}"#),
        ("/api/agents/rename", r#"{"name":"a","to":"b","x":1}"#),
        ("/api/agents/rename", r#"{"name":"a","to":"b","to":"c"}"#),
        ("/api/environments/rename", r#"{"name":"a","to":"b\u200b"}"#),
        ("/api/environments/rename", r#"{"name":["a"],"to":"b"}"#),
        ("/api/tasks/transfer", r#"{"id":0,"to":"a"}"#),
        ("/api/tasks/mr", r#"{"project":"g/p","iid":0,"agent":"a","body":""}"#),
        ("/api/tasks/mr", r#"{"kind":"Issue","project":"g/p","iid":1,"body":""}"#),
        ("/api/tasks/mr", r#"{"kind":"repo","project":"g/p","iid":1,"body":""}"#),
        // 批次分派：空的、重複、kind 大小寫、iid 0、未知欄位、缺 start、Agent 名稱穿越、重複的 key
        (
            "/api/tasks/dispatch",
            r#"{"agent":"a","items":[],"body":"","start":true}"#,
        ),
        (
            "/api/tasks/dispatch",
            r#"{"agent":"a","items":[{"kind":"mr","project":"g/p","iid":1},{"kind":"mr","project":"g/p","iid":1}],"body":"","start":true}"#,
        ),
        (
            "/api/tasks/dispatch",
            r#"{"agent":"a","items":[{"kind":"MR","project":"g/p","iid":1}],"body":"","start":true}"#,
        ),
        (
            "/api/tasks/dispatch",
            r#"{"agent":"a","items":[{"kind":"mr","project":"g/p","iid":0}],"body":"","start":true}"#,
        ),
        (
            "/api/tasks/dispatch",
            r#"{"agent":"a","items":[{"kind":"mr","project":"g/p","iid":1}],"body":"","start":true,"x":1}"#,
        ),
        (
            "/api/tasks/dispatch",
            r#"{"agent":"a","items":[{"kind":"mr","project":"g/p","iid":1}],"body":""}"#,
        ),
        (
            "/api/tasks/dispatch",
            r#"{"agent":"../a","items":[{"kind":"mr","project":"g/p","iid":1}],"body":"","start":true}"#,
        ),
        (
            "/api/tasks/dispatch",
            r#"{"agent":"a","agent":"b","items":[{"kind":"mr","project":"g/p","iid":1}],"body":"","start":true}"#,
        ),
        ("/api/tasks/answer", r#"{"question_id":0,"text":"x"}"#),
        ("/api/tasks/answer", r#"{"question_id":1,"text":"  "}"#),
        ("/api/tasks/answer", r#"{"question_id":1,"text":"a\u202eb"}"#),
        ("/api/tasks/answer", r#"{"question_id":1,"text":"x","text":"y"}"#),
        ("/api/tasks/answer", r#"{"question_id":"1","text":"x"}"#),
        ("/api/tasks/answer", r#"{"question_id":1,"text":"x","agent":"a"}"#),
        ("/api/settings/claude/save", r#"{"file":"rules","text":""}"#),
        // status line：只有固定的名稱；路徑、大小寫、副檔名、穿越、隱藏字元、重複的 key 不行；Environment 沒有
        (
            "/api/settings/claude/save",
            r#"{"file":"hooks/statusline.sh","text":"echo"}"#,
        ),
        ("/api/settings/claude/save", r#"{"file":"statusline.sh","text":"echo"}"#),
        ("/api/settings/claude/save", r#"{"file":"Statusline","text":"echo"}"#),
        ("/api/settings/claude/save", r#"{"file":"../statusline","text":"echo"}"#),
        (
            "/api/settings/claude/save",
            r#"{"file":"statusline\u202e","text":"echo"}"#,
        ),
        (
            "/api/settings/claude/save",
            r#"{"file":"memory","file":"statusline","text":"echo"}"#,
        ),
        (
            "/api/settings/claude/save",
            r#"{"file":"statusline","text":"echo","path":"x"}"#,
        ),
        (
            "/api/environments/claude/save",
            r#"{"name":"web","file":"statusline","text":"echo"}"#,
        ),
        // 環境元件：清單過長、未知欄位、型別混淆、不認得的種類
        (
            "/api/environments/components/save",
            r#"{"name":"web","from":[],"components":["1","2","3","4","5","6","7","8","9","10","11","12","13"]}"#,
        ),
        (
            "/api/environments/components/save",
            r#"{"name":"web","from":[],"components":["node@26"],"image":"evil/node"}"#,
        ),
        (
            "/api/environments/components/save",
            r#"{"name":"web","components":["node@26"]}"#,
        ),
        (
            "/api/environments/components/save",
            r#"{"name":"web","from":[],"components":["node@26\u202e"]}"#,
        ),
        (
            "/api/environments/components/save",
            r#"{"name":"../web","from":[],"components":[]}"#,
        ),
        ("/api/environments/components/versions", r#"{"kind":"ruby"}"#),
        ("/api/environments/components/versions", r#"{"kind":"Node"}"#),
        // 套件資料：名稱會放進網址，穿越、編碼、多的欄位都拒絕
        ("/api/packages/info", r#"{"ecosystem":"npm","name":"a b"}"#),
        ("/api/packages/info", r#"{"ecosystem":"npm","name":"a%2Fb"}"#),
        ("/api/packages/info", r#"{"ecosystem":"npm","name":"a?x=1"}"#),
        ("/api/packages/info", r#"{"ecosystem":"cargo","name":"serde"}"#),
        (
            "/api/packages/info",
            r#"{"ecosystem":"npm","name":"a","url":"https://evil.example"}"#,
        ),
        ("/api/environments/components/check", r#"{"name":"web","kind":"node"}"#),
        // 加入 skill、plugin：本機路徑、其他協定、穿越、大小寫、重複的 key、未知欄位、型別混淆
        ("/api/settings/claude/add", r#"{"source":"/etc/passwd"}"#),
        ("/api/settings/claude/add", r#"{"source":"file:///etc/passwd"}"#),
        ("/api/settings/claude/add", r#"{"source":"GitHub:o/r@aaaa"}"#),
        ("/api/settings/claude/add", r#"{"source":"gitlab:g/p@aaaa/../x y"}"#),
        ("/api/settings/claude/add", r#"{"source":"gitlab:g/p@aaaa/a%2F.."}"#),
        (
            "/api/settings/claude/add",
            r#"{"source":"gitlab:g/p@aaaa","source":"/etc"}"#,
        ),
        (
            "/api/settings/claude/add",
            r#"{"source":"gitlab:g/p@aaaa","path":"/etc"}"#,
        ),
        (
            "/api/settings/claude/add",
            r#"{"source":"gitlab:g/p@aaaa","name":"../x"}"#,
        ),
        (
            "/api/settings/claude/add",
            r#"{"source":"gitlab:g/p@aaaa","kind":"Skill"}"#,
        ),
        ("/api/settings/claude/add", r#"{"source":["gitlab:g/p@aaaa"]}"#),
        ("/api/settings/claude/add/confirm", r#"{"token":"../x"}"#),
        (
            "/api/settings/claude/add/confirm",
            r#"{"token":"00000000000000000000000000000000","typed":"yyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy"}"#,
        ),
        ("/api/settings/claude/remove", r#"{"item":"skills/../x"}"#),
        ("/api/settings/claude/remove", r#"{"item":"settings.json"}"#),
        ("/api/settings/claude/remove", r#"{"item":"SKILLS/x"}"#),
        ("/api/settings/claude/add", r#"{"source":"http://github.com/o/r"}"#),
        (
            "/api/settings/claude/add",
            r#"{"source":"https://github.com/o/r tree"}"#,
        ),
        (
            "/api/settings/claude/add",
            r#"{"source":"https://github.com/o/\u202er"}"#,
        ),
        ("/api/settings/claude/add", r#"{"source":"github:o/r:main@aaaa"}"#),
        ("/api/settings/claude/add", r#"{"source":"../x@kit"}"#),
        ("/api/settings/claude/update", r#"{"item":"skills/../x"}"#),
        ("/api/settings/claude/update", r#"{"item":"plugins/a","yes":true}"#),
        ("/api/settings/claude/marketplaces/add", r#"{"source":"/etc"}"#),
        (
            "/api/settings/claude/marketplaces/add",
            r#"{"source":"https://github.com/o/r","name":"../x"}"#,
        ),
        (
            "/api/settings/claude/marketplaces/add",
            r#"{"source":"https://github.com/o/r","url":"x"}"#,
        ),
        ("/api/settings/claude/marketplaces/remove", r#"{"name":"a/b"}"#),
        ("/api/settings/claude/marketplaces/browse", r#"{"name":["kit"]}"#),
        ("/api/settings/claude/marketplaces/browse", r#"{}"#),
        (
            "/api/forwards/start",
            r#"{"environment":"default","port":3000,"minutes":481}"#,
        ),
        (
            "/api/forwards/start",
            r#"{"environment":"default","port":0,"minutes":30}"#,
        ),
        ("/api/forwards/stop", r#"{"port":"3000"}"#),
        // 主機的 port：0、特權 port、超出範圍、型別混淆、null、重複的 key、未知欄位 (不能指定 bind 的位址)
        (
            "/api/forwards/start",
            r#"{"environment":"web","port":5173,"host_port":0,"minutes":30}"#,
        ),
        (
            "/api/forwards/start",
            r#"{"environment":"web","port":5173,"host_port":443,"minutes":30}"#,
        ),
        (
            "/api/forwards/start",
            r#"{"environment":"web","port":5173,"host_port":65536,"minutes":30}"#,
        ),
        (
            "/api/forwards/start",
            r#"{"environment":"web","port":5173,"host_port":"15173","minutes":30}"#,
        ),
        (
            "/api/forwards/start",
            r#"{"environment":"web","port":5173,"host_port":null,"minutes":30}"#,
        ),
        (
            "/api/forwards/start",
            r#"{"environment":"web","port":5173,"host_port":15173,"host_port":443,"minutes":30}"#,
        ),
        (
            "/api/forwards/start",
            r#"{"environment":"web","port":5173,"host_port":15173,"bind":"0.0.0.0","minutes":30}"#,
        ),
        // HTTPS 名稱：大小寫、多層、連到別的 port、null、重複的 key
        (
            "/api/forwards/start",
            r#"{"environment":"web","port":5173,"https":"App","minutes":30}"#,
        ),
        (
            "/api/forwards/start",
            r#"{"environment":"web","port":5173,"https":"a.b","minutes":30}"#,
        ),
        (
            "/api/forwards/start",
            r#"{"environment":"web","port":5173,"https":"a:80","minutes":30}"#,
        ),
        (
            "/api/forwards/start",
            r#"{"environment":"web","port":5173,"https":null,"minutes":30}"#,
        ),
        (
            "/api/forwards/start",
            r#"{"environment":"web","port":5173,"https":"a","https":"b","minutes":30}"#,
        ),
        (
            "/api/forwards/stop",
            r#"{"port":1782,"environment":"web","https":"../app"}"#,
        ),
        // 停止：對象的名稱格式、null、重複的 key、未知欄位
        ("/api/forwards/stop", r#"{"port":15173,"environment":"../web"}"#),
        ("/api/forwards/stop", r#"{"port":15173,"environment":null}"#),
        (
            "/api/forwards/stop",
            r#"{"port":15173,"environment":"web","environment":"api"}"#,
        ),
        (
            "/api/forwards/stop",
            r#"{"port":15173,"environment":"web","container_port":5173}"#,
        ),
        // db 的轉送：不能指定 Environment 或容器內的 port、型別混淆、超出範圍、重複的 key
        ("/api/forwards/db", r#"{"port":15432,"minutes":481}"#),
        ("/api/forwards/db", r#"{"port":"15432","minutes":30}"#),
        (
            "/api/forwards/db",
            r#"{"port":15432,"minutes":30,"environment":"default"}"#,
        ),
        (
            "/api/forwards/db",
            r#"{"port":15432,"minutes":30,"container_port":5432}"#,
        ),
        ("/api/forwards/db", r#"{"port":15432,"port":22,"minutes":30}"#),
        ("/api/learn/start", r#"{"minutes":61}"#),
        ("/api/learn/stop", r#"{"now":true}"#),
        ("/api/learn/apply", r#"{"packages":[{"ecosystem":"npm","name":"*"}]}"#),
        (
            "/api/learn/apply",
            r#"{"packages":[{"ecosystem":"npm","name":"a"},{"ecosystem":"npm","name":"a"}]}"#,
        ),
        (
            "/api/learn/apply",
            r#"{"packages":[{"ecosystem":"npm","name":"a","name":"b"}]}"#,
        ),
        ("/api/learn/apply", r#"{"packages":[{"ecosystem":"maven","name":"a"}]}"#),
        ("/api/learn/apply", r#"{"packages":[],"all":true}"#),
        ("/api/sessions/revoke-others", r#"{"all":true}"#),
    ] {
        let r = send(h.addr, "POST", path, &l.post(), body).await;
        assert_eq!(r.status, 400, "{path} {body}: {}", r.body);
    }
    let big = format!(
        r#"{{"packages":[{}]}}"#,
        vec![r#"{"ecosystem":"npm","name":"aaaaaaaa"}"#; 6000].join(",")
    );
    let r = send(h.addr, "POST", "/api/learn/apply", &l.post(), &big).await;
    assert_eq!(r.status, 413);
    assert!(h.core.ops().is_empty(), "nothing reaches the core: {:?}", h.core.ops());
    for (path, body, op, args) in [
        (
            "/api/agents/save",
            r#"{"name":"rev","environment":"web","model":"opus","permission_mode":"acceptEdits","coordinates":["b"]}"#,
            "agents.save",
            json!({"name": "rev", "environment": "web",
                   "model": "opus", "permission_mode": "acceptEdits", "coordinates": ["b"],
                   "icon": null, "parallel": 1, "compact": null, "compact_tokens": null,
                   "context_1m": null, "subagent_model": null, "read_gate": null, "disabled_tools": []}),
        ),
        // 省略的 modes、thread_depth、effort 轉送時仍省略 (core 保留原值)；effort 的 null 照送 (清除)
        (
            "/api/agents/save",
            r#"{"name":"rev","environment":"web","model":"opus","permission_mode":null,"coordinates":[],"effort":null}"#,
            "agents.save",
            json!({"name": "rev", "environment": "web",
                   "model": "opus", "permission_mode": null, "coordinates": [],
                   "icon": null, "parallel": 1, "compact": null, "compact_tokens": null,
                   "context_1m": null, "subagent_model": null, "read_gate": null, "disabled_tools": [],
                   "effort": null}),
        ),
        (
            "/api/agents/save",
            r#"{"name":"rev","environment":"web","model":null,"permission_mode":null,"coordinates":["*"],"modes":["coordinate","tasks"],"thread_depth":2,"effort":"max","pending_approvals":50,"pending_per_action":null,"notify":false,"icon":"rocket","parallel":3,"compact":0,"compact_tokens":150000,"context_1m":false,"subagent_model":"sonnet","read_gate":0}"#,
            "agents.save",
            json!({"name": "rev", "environment": "web",
                   "model": null, "permission_mode": null, "coordinates": ["*"],
                   "icon": "rocket", "parallel": 3, "compact": 0, "compact_tokens": 150000, "context_1m": false,
                   "subagent_model": "sonnet", "read_gate": 0, "disabled_tools": [],
                   "modes": ["coordinate", "tasks"], "thread_depth": 2, "effort": "max",
                   "pending_approvals": 50, "pending_per_action": null, "notify": false}),
        ),
        (
            "/api/agents/file",
            r##"{"name":"rev","file":"memory","text":"# review rules\n- be strict","base":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"##,
            "agents.file",
            json!({"name": "rev", "file": "memory", "text": "# review rules\n- be strict", "base": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}),
        ),
        (
            "/api/agents/memory/save",
            r##"{"name":"rev","file":"a.md","text":"# a\n","base":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"##,
            "agents.memory_save",
            json!({"name": "rev", "file": "a.md", "text": "# a\n", "base": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}),
        ),
        (
            "/api/agents/memory/delete",
            r#"{"name":"rev","file":"a.md","base":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
            "agents.memory_delete",
            json!({"name": "rev", "file": "a.md", "base": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}),
        ),
        (
            "/api/settings/claude/save",
            r#"{"file":"statusline","text":"echo hi\n"}"#,
            "claude.set",
            json!({"file": "statusline", "text": "echo hi\n", "confirmed": false}),
        ),
        (
            "/api/environments/delete",
            r#"{"name":"web"}"#,
            "environments.delete",
            json!({"name": "web"}),
        ),
        (
            "/api/agents/rename",
            r#"{"name":"rev","to":"reviewer"}"#,
            "agents.rename",
            json!({"name": "rev", "to": "reviewer"}),
        ),
        (
            "/api/environments/rename",
            r#"{"name":"web","to":"front"}"#,
            "environments.rename",
            json!({"name": "web", "to": "front"}),
        ),
        (
            "/api/tasks/transfer",
            r#"{"id":3,"to":"rev"}"#,
            "tasks.transfer",
            json!({"id": 3, "to": "rev"}),
        ),
        (
            "/api/tasks/answer",
            r#"{"question_id":4,"text":"use postgres\nthanks"}"#,
            "tasks.answer",
            json!({"question_id": 4, "text": "use postgres\nthanks"}),
        ),
        (
            "/api/tasks/mr",
            r#"{"kind":"issue","project":"g/p","iid":5,"body":""}"#,
            "tasks.mr",
            json!({"kind": "issue", "project": "g/p", "iid": 5, "body": ""}),
        ),
        (
            "/api/tasks/dispatch",
            r#"{"agent":"rev","items":[{"kind":"mr","project":"g/p","iid":5}],"body":"look","start":true}"#,
            "tasks.dispatch",
            json!({"agent": "rev", "items": [{"kind": "mr", "project": "g/p", "iid": 5}], "body": "look", "start": true}),
        ),
        (
            "/api/forwards/start",
            r#"{"environment":"default","port":3000,"minutes":30}"#,
            "forward.start",
            json!({"environment": "default", "port": 3000, "minutes": 30, "permanent": false}),
        ),
        (
            "/api/forwards/start",
            r#"{"environment":"web","port":5173,"host_port":15173,"minutes":30}"#,
            "forward.start",
            json!({"environment": "web", "port": 5173, "host_port": 15173, "minutes": 30, "permanent": false}),
        ),
        (
            "/api/forwards/stop",
            r#"{"port":15173,"environment":"web"}"#,
            "forward.stop",
            json!({"port": 15173, "environment": "web"}),
        ),
        (
            "/api/forwards/stop",
            r#"{"port":15432}"#,
            "forward.stop",
            json!({"port": 15432}),
        ),
        (
            "/api/forwards/db",
            r#"{"port":15432,"minutes":30}"#,
            "forward.db",
            json!({"port": 15432, "minutes": 30, "permanent": false}),
        ),
        (
            "/api/learn/start",
            r#"{"minutes":60}"#,
            "learn.start",
            json!({"minutes": 60}),
        ),
        ("/api/learn/stop", "", "learn.stop", json!({})),
        (
            "/api/learn/apply",
            r#"{"packages":[{"ecosystem":"pypi","name":"requests"}]}"#,
            "learn.apply",
            json!({"packages": [{"ecosystem": "pypi", "name": "requests"}]}),
        ),
    ] {
        let r = send(h.addr, "POST", path, &l.post(), body).await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        assert_eq!(
            (h.core.last()["op"].as_str(), &h.core.last()["args"]),
            (Some(op), &args)
        );
        // CLAUDE.md、Tool 權限的儲存：把 core 回傳的內容與 SHA-256 (下一次儲存的基準) 原樣交給頁面
        if path == "/api/agents/file" {
            let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
            assert_eq!(
                v,
                json!({"text": "# review rules\n- be strict", "sha256": "ab".repeat(32)})
            );
        }
    }
    // Auto 的開始、停止、順序已移除
    for path in ["/api/auto/start", "/api/auto/stop", "/api/auto/order"] {
        let r = send(h.addr, "POST", path, &l.post(), r#"{"agent":"reviewer","minutes":30}"#).await;
        assert_eq!(r.status, 404, "{path}");
    }
}

/// WebUI 自身的稽核：登入、登出、查看 (同頁同條件 1 分鐘一次；背景輪詢與確認 session 不記)
#[tokio::test]
async fn web_events_are_sent_to_core() {
    let h = start_with(admin_answer()).await;
    let l = login(h.addr).await;
    let mut poll = l.get();
    poll.push("X-Uran-Poll: 1".into());
    for _ in 0..3 {
        send(h.addr, "GET", "/api/tasks?status=open&q=&agent=", &l.get(), "").await;
    }
    send(h.addr, "GET", "/api/tasks?status=all&q=&agent=", &l.get(), "").await;
    // 編碼變形、型別不合格：同一筆 (合併) 或不記
    send(h.addr, "GET", "/api/tasks?%73tatus=%6Fpen&%71=&%61gent=", &l.get(), "").await;
    assert_eq!(
        send(h.addr, "GET", "/api/tasks?status=OPEN&q=&agent=", &l.get(), "")
            .await
            .status,
        400
    );
    send(h.addr, "GET", "/api/agents", &poll, "").await;
    send(h.addr, "GET", "/api/session", &l.get(), "").await;
    // 被拒絕的請求 (token 錯誤) 不記查看
    send(h.addr, "GET", "/api/agents", &l.cookie_only(), "").await;
    let r = send(h.addr, "POST", "/api/logout", &l.post(), "{}").await;
    assert_eq!(r.status, 200);
    let ev = h.core.events().await;
    let ops: Vec<&str> = ev.iter().map(|v| v["op"].as_str().unwrap()).collect();
    assert_eq!(
        ops,
        ["session.login", "web.view", "web.view", "session.logout"],
        "{ev:?}"
    );
    assert_eq!(
        ev[1]["args"],
        json!({"path": "/api/tasks", "query": "status=open&q=&agent="})
    );
    assert_eq!(
        ev[2]["args"],
        json!({"path": "/api/tasks", "query": "status=all&q=&agent="})
    );
    assert_eq!(ev[3]["args"], json!({"reason": "user", "count": 1}));
    assert!(ev.iter().all(|v| v["actor"] == "uran"));
}

/// session 清單不含 id 與 token；登出其他 session 後，其他 session 的 cookie 與 token 無法再使用
#[tokio::test]
async fn sessions_can_be_listed_and_others_revoked() {
    let h = start_with(admin_answer()).await;
    let a = login(h.addr).await;
    let b = login(h.addr).await;
    let r = send(h.addr, "GET", "/api/sessions", &a.get(), "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(!has_hex64(&r.body), "no ids or tokens: {}", r.body);
    let list = r.json();
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert_eq!(
        list.as_array().unwrap().iter().filter(|s| s["current"] == true).count(),
        1
    );
    for s in list.as_array().unwrap() {
        assert_eq!(s.as_object().unwrap().len(), 3, "{s}");
    }
    let r = send(h.addr, "POST", "/api/sessions/revoke-others", &a.post(), "{}").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json(), json!({"revoked": 1}));
    assert_eq!(send(h.addr, "GET", "/api/session", &b.get(), "").await.status, 401);
    assert_eq!(send(h.addr, "GET", "/api/session", &a.get(), "").await.status, 200);
    let ev = h.core.events().await;
    assert!(
        ev.iter()
            .any(|v| v["op"] == "session.logout" && v["args"] == json!({"reason": "others", "count": 1})),
        "{ev:?}"
    );
    // 只有自己時不送事件
    let r = send(h.addr, "POST", "/api/sessions/revoke-others", &a.post(), "").await;
    assert_eq!(r.json(), json!({"revoked": 0}));
    // 同一個瀏覽器重新登入：換掉的 session 記為 replaced
    let r = send(
        h.addr,
        "POST",
        "/api/login",
        &a.post(),
        &json!({"user": USER, "password": PASSWORD}).to_string(),
    )
    .await;
    assert_eq!(r.status, 200);
    let ev = h.core.events().await;
    assert!(
        ev.iter()
            .any(|v| v["op"] == "session.logout" && v["args"] == json!({"reason": "replaced", "count": 1})),
        "{ev:?}"
    );
}

/// 繞過：查看的參數換順序、編碼、合併 key 不會讓同一頁一直記；驗證不通過的查詢不記；
/// 查看超過每分鐘上限時不再送出，之後在登出送達後補一筆未送出的數量
#[tokio::test]
async fn views_are_merged_canonically_and_capped() {
    let h = start_with(admin_answer()).await;
    let l = login(h.addr).await;
    let base = "kind=tools&days=1&q=ab&agent=&outcome=all&page=1&size=20";
    for q in [
        base,
        "days=1&kind=tools&q=ab&agent=&outcome=all&page=1&size=20",
        "kind=%74ools&days=1&q=%61%62&agent=&outcome=all&page=1&size=20",
        "size=20&page=1&agent=&outcome=all&q=a%62&days=1&kind=tools",
    ] {
        let r = send(h.addr, "GET", &format!("/api/audit/records?{q}"), &l.get(), "").await;
        assert_eq!(r.status, 200, "{q} {}", r.body);
    }
    // 不合格的值：400，不記
    let r = send(
        h.addr,
        "GET",
        "/api/audit/records?kind=prompts&days=1&q=&agent=&outcome=all&page=1&size=20",
        &l.get(),
        "",
    )
    .await;
    assert_eq!(r.status, 400);
    let ev = h.core.events().await;
    let views: Vec<&Value> = ev.iter().filter(|v| v["op"] == "web.view").collect();
    assert_eq!(views.len(), 1, "{ev:?}");
    assert_eq!(views[0]["args"]["query"], base);
    // 每分鐘上限：不同條件的查看超過上限後不再送出
    let extra = 5;
    for i in 0..(titania::api::VIEWS_PER_MINUTE as usize + extra) {
        let q = format!("days=1&q=n{i}&category=all&origin=all&event=&page=1&size=20");
        let r = send(h.addr, "GET", &format!("/api/audit/host?{q}"), &l.get(), "").await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    let r = send(h.addr, "POST", "/api/logout", &l.post(), "{}").await;
    assert_eq!(r.status, 200);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let ev = h.core.events().await;
    let views = ev.iter().filter(|v| v["op"] == "web.view").count();
    assert_eq!(
        views,
        titania::api::VIEWS_PER_MINUTE as usize,
        "1 + 59 within the minute"
    );
    let suppressed: Vec<&Value> = ev.iter().filter(|v| v["op"] == "web.suppressed").collect();
    assert_eq!(suppressed.len(), 1, "{ev:?}");
    assert_eq!(
        suppressed[0]["args"],
        json!({"logins": 0, "logouts": 0, "views": extra + 1})
    );
}

/// core 拒絕 (或斷線) 時登入照常 (fail open)，但沒有記錄的登入會計數，之後補一筆
#[tokio::test]
async fn dropped_logins_are_recorded_later() {
    let rejected = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let r2 = rejected.clone();
    let admin = admin_answer();
    let h = start_with(Arc::new(move |req: &Value| {
        if req["op"] == "session.login" && !r2.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return Some(json!({"id": req["id"], "ok": false, "error": "too many requests"}));
        }
        admin(req)
    }))
    .await;
    let l = login(h.addr).await;
    assert_eq!(send(h.addr, "GET", "/api/session", &l.get(), "").await.status, 200);
    send(h.addr, "GET", "/api/tasks?status=open&q=&agent=", &l.get(), "").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let ev = h.core.events().await;
    let ops: Vec<&str> = ev.iter().map(|v| v["op"].as_str().unwrap()).collect();
    assert_eq!(ops, ["session.login", "web.view", "web.suppressed"], "{ev:?}");
    assert_eq!(ev[2]["args"], json!({"logins": 1, "logouts": 0, "views": 0}));
}

/// 核准的結果：套用的說明換掉隱藏字元後回給畫面；多的欄位 (core 被攻破時夾帶的資料) → 502
#[tokio::test]
async fn approve_result_is_cleaned_and_strict() {
    for (reply, status) in [
        (json!({"applied": "added left-pad\u{202e}\u{1b}[31m"}), 200),
        (json!({}), 200),
        (json!({"applied": "x", "token": "SECRET"}), 502),
        (json!({"applied": 3}), 502),
    ] {
        let reply2 = reply.clone();
        let h = start_with(Arc::new(move |req: &Value| match req["op"].as_str()? {
            "approvals.decide" => reply_ok(req, reply2.clone()),
            _ => reply_ok(req, json!({})),
        }))
        .await;
        let l = login(h.addr).await;
        let r = send(h.addr, "POST", "/api/approvals/4/approve", &l.post(), "{}").await;
        assert_eq!(r.status, status, "{reply}: {}", r.body);
        assert!(
            !r.body.contains('\u{202e}') && !r.body.contains('\u{1b}') && !r.body.contains("SECRET"),
            "{}",
            r.body
        );
        if status == 200 && reply.get("applied").is_some() {
            let v: Value = serde_json::from_str(&r.body).unwrap();
            assert!(v["applied"].as_str().unwrap().starts_with("added left-pad"), "{v}");
        }
    }
}

/// 內容含 key 形狀：core 回 `key_warning` 時為 409 (不是成功)，附位置與確認用的 hash；結構不符為 502
#[tokio::test]
async fn key_warnings_are_conflicts_with_the_positions() {
    let digest = "ab".repeat(32);
    let good = json!({"confirm": digest, "hits": [{"field": "body", "line": 2, "kind": "glpat-"}], "total": 1});
    let mut bad = good.clone();
    bad["hits"][0]["text"] = json!("glpat-secret");
    for (w, status) in [(good.clone(), 409), (bad, 502), (json!(true), 502)] {
        let w2 = w.clone();
        let h = start_with(Arc::new(move |req: &Value| match req["op"].as_str()? {
            "approvals.decide" => reply_ok(req, json!({"key_warning": w2})),
            "gitlab.update" => reply_ok(req, json!({"ok": false, "key_warning": w2})),
            _ => reply_ok(req, json!({})),
        }))
        .await;
        let l = login(h.addr).await;
        for (path, body) in [
            ("/api/approvals/4/approve", r#"{"text":"x"}"#),
            (
                "/api/gitlab/update",
                r#"{"kind":"mr","project":1,"iid":2,"action":"comment","body":"x"}"#,
            ),
        ] {
            let r = send(h.addr, "POST", path, &l.post(), body).await;
            assert_eq!(r.status, status, "{path}: {}", r.body);
            assert!(!r.body.contains("glpat-secret"), "{}", r.body);
            if status == 409 {
                let v: Value = serde_json::from_str(&r.body).unwrap();
                assert_eq!(v["key_warning"], good);
                assert!(v["error"].as_str().unwrap().contains("looks like it contains a key"));
            }
        }
    }
}

/// MR 任務的 draft note 與回覆的事前審查：
/// - 列出、送出、刪除與回覆內容只以固定結構轉送 (多的欄位、型別不符 → 502)
/// - draft id、任務 id 的變形 (0、負數、超大、字串、小數、重複的 key、未知欄位) 與多餘的 body 都 400，不送到 core
/// - 核准可帶編輯後的 `text` (隱藏字元、空白、型別混淆、未知欄位拒絕)；拒絕不能帶 body
#[tokio::test]
async fn drafts_and_reply_review_are_strict() {
    let h = start_with(Arc::new(|req: &Value| {
        let r = match req["op"].as_str()? {
            "tasks.drafts" if req["args"]["id"] == 9 => json!({"total": 1, "drafts": [
                {"id": 5, "note": "x", "truncated": false, "path": null, "line": null, "reply": false, "html": "<b>"}
            ]}),
            "tasks.drafts" => json!({"total": 2, "drafts": [
                {"id": 5, "note": "<script>alert(1)</script>", "truncated": false, "path": "a.rs", "line": 3, "reply": false},
                {"id": 6, "note": "old", "truncated": false, "path": null, "line": null, "reply": false, "task_id": 2,
                 "task_ended": true}
            ]}),
            "tasks.draft_publish" => json!({"published": 2, "total": 2}),
            "approvals.reply" => json!({"id": 4, "task_id": 3, "agent": "main", "kind": "issue", "project": "g/p",
                "iid": 5, "body": "# hi", "sha256": "a".repeat(64), "status": "pending", "edited": false}),
            "approvals.text" if req["args"]["id"] == 9 => json!({"id": 9, "status": "pending", "summary": "s", "text": null, "x": 1}),
            "approvals.text" => json!({"id": 4, "status": "pending", "summary": "s", "text": "a\n\nb"}),
            "approvals.decide" => json!({}),
            _ => json!({}),
        };
        reply_ok(req, r)
    }))
    .await;
    let l = login(h.addr).await;
    let r = send(h.addr, "GET", "/api/tasks/3/drafts", &l.get(), "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    let v: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(
        v["drafts"][0]["note"], "<script>alert(1)</script>",
        "plain text, rendered as text by the UI"
    );
    assert_eq!(h.core.last()["args"], json!({"id": 3}));
    // 建立它的任務 (core 填入；不知道時 null)
    assert_eq!(
        (&v["drafts"][0]["task_id"], &v["drafts"][0]["task_ended"]),
        (&Value::Null, &json!(false))
    );
    assert_eq!(
        (&v["drafts"][1]["task_id"], &v["drafts"][1]["task_ended"]),
        (&json!(2), &json!(true))
    );
    let r = send(h.addr, "GET", "/api/tasks/9/drafts", &l.get(), "").await;
    assert_eq!(r.status, 502, "unknown fields from core: {}", r.body);
    let r = send(h.addr, "GET", "/api/approvals/4/reply", &l.get(), "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(h.core.last()["op"], "approvals.reply");
    let r = send(h.addr, "GET", "/api/approvals/4/text", &l.get(), "").await;
    assert_eq!(
        (r.status, r.json()["text"].clone()),
        (200, json!("a\n\nb")),
        "{}",
        r.body
    );
    assert_eq!(h.core.last()["op"], "approvals.text");
    let r = send(h.addr, "GET", "/api/approvals/9/text", &l.get(), "").await;
    assert_eq!(r.status, 502, "unknown fields from core: {}", r.body);
    for (path, body, op, args) in [
        (
            "/api/tasks/3/drafts/publish",
            r#"{"draft_ids":[501,502]}"#,
            "tasks.draft_publish",
            json!({"id": 3, "draft_ids": [501, 502]}),
        ),
        (
            "/api/tasks/3/drafts/delete",
            r#"{"draft_id":5}"#,
            "tasks.draft_delete",
            json!({"id": 3, "draft_id": 5}),
        ),
        (
            "/api/approvals/4/approve",
            "",
            "approvals.decide",
            json!({"id": 4, "approve": true}),
        ),
        (
            "/api/approvals/4/approve",
            "{}",
            "approvals.decide",
            json!({"id": 4, "approve": true}),
        ),
        (
            "/api/approvals/4/approve",
            r##"{"text":"# 修改後\n\n- a\tb"}"##,
            "approvals.decide",
            json!({"id": 4, "approve": true, "text": "# 修改後\n\n- a\tb"}),
        ),
        (
            "/api/approvals/4/approve",
            r#"{"text":"x","confirm":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
            "approvals.decide",
            json!({"id": 4, "approve": true, "text": "x",
                   "confirm": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}),
        ),
        (
            "/api/approvals/4/deny",
            "",
            "approvals.decide",
            json!({"id": 4, "approve": false}),
        ),
    ] {
        let r = send(h.addr, "POST", path, &l.post(), body).await;
        assert_eq!(r.status, 200, "{path} {body}: {}", r.body);
        assert_eq!(
            (h.core.last()["op"].as_str(), &h.core.last()["args"]),
            (Some(op), &args),
            "{path} {body}"
        );
    }
    let before = h.core.seen.lock().unwrap().len();
    for (path, body) in [
        ("/api/tasks/3/drafts/publish", r#"{"draft_id":5}"#),
        ("/api/tasks/3/drafts/publish", r#"{"id":4}"#),
        // 送出：只限看過的 id (不可省略、空的、重複、超過清單上限、未知欄位、重複的 key)
        ("/api/tasks/3/drafts/publish", ""),
        ("/api/tasks/3/drafts/publish", "{}"),
        ("/api/tasks/3/drafts/publish", r#"{"draft_ids":[]}"#),
        ("/api/tasks/3/drafts/publish", r#"{"draft_ids":[5,5]}"#),
        (
            "/api/tasks/3/drafts/publish",
            r#"{"draft_ids":[1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21]}"#,
        ),
        ("/api/tasks/3/drafts/publish", r#"{"draft_ids":[0]}"#),
        ("/api/tasks/3/drafts/publish", r#"{"draft_ids":["5"]}"#),
        ("/api/tasks/3/drafts/publish", r#"{"draft_ids":[5],"all":true}"#),
        ("/api/tasks/3/drafts/publish", r#"{"draft_ids":[5],"draft_ids":[6]}"#),
        ("/api/tasks/3/drafts/publish", r#"[5]"#),
        ("/api/tasks/3/drafts/delete", ""),
        ("/api/tasks/3/drafts/delete", "{}"),
        ("/api/tasks/3/drafts/delete", r#"{"draft_id":0}"#),
        ("/api/tasks/3/drafts/delete", r#"{"draft_id":-5}"#),
        ("/api/tasks/3/drafts/delete", r#"{"draft_id":9007199254740992}"#),
        ("/api/tasks/3/drafts/delete", r#"{"draft_id":18446744073709551616}"#),
        ("/api/tasks/3/drafts/delete", r#"{"draft_id":"5"}"#),
        ("/api/tasks/3/drafts/delete", r#"{"draft_id":5.0}"#),
        ("/api/tasks/3/drafts/delete", r#"{"draft_id":5,"draft_id":6}"#),
        ("/api/tasks/3/drafts/delete", r#"{"draft_id":5,"id":4}"#),
        ("/api/tasks/3/drafts/delete", r#"{"draft_id":5,"project_id":7,"iid":3}"#),
        ("/api/tasks/3/drafts/delete", r#"[5]"#),
        ("/api/approvals/4/approve", r#"{"text":""}"#),
        ("/api/approvals/4/approve", r#"{"text":"  \n "}"#),
        ("/api/approvals/4/approve", r#"{"text":"a\u202eb"}"#),
        ("/api/approvals/4/approve", r#"{"text":"a\u200bb"}"#),
        ("/api/approvals/4/approve", r#"{"text":"a\u0000b"}"#),
        ("/api/approvals/4/approve", r#"{"text":1}"#),
        ("/api/approvals/4/approve", r#"{"text":["x"]}"#),
        ("/api/approvals/4/approve", r#"{"text":"x","text":"y"}"#),
        ("/api/approvals/4/approve", r#"{"text":"x","sha256":"y"}"#),
        ("/api/approvals/4/approve", r#"{"approve":false}"#),
        ("/api/approvals/4/approve", r#"{"text":"x","confirm":true}"#),
        ("/api/approvals/4/approve", r#"{"text":"x","confirm":"0A"}"#),
        ("/api/approvals/4/deny", r#"{"text":"x"}"#),
        ("/api/approvals/4/deny", "{}x"),
    ] {
        let r = send(h.addr, "POST", path, &l.post(), body).await;
        assert_eq!(r.status, 400, "{path} {body}: {}", r.body);
    }
    // 超過 64 KiB 的內容
    let big = format!(r#"{{"text":"{}"}}"#, "a".repeat(64 * 1024 + 1));
    let r = send(h.addr, "POST", "/api/approvals/4/approve", &l.post(), &big).await;
    assert_eq!(r.status, 400, "{}", r.body);
    // body 上限：拒絕 (deny) 只有 4 KiB
    let big = format!(r#"{{"text":"{}"}}"#, "a".repeat(5000));
    let r = send(h.addr, "POST", "/api/approvals/4/deny", &l.post(), &big).await;
    assert_eq!(r.status, 413, "{}", r.body);
    assert_eq!(h.core.seen.lock().unwrap().len(), before, "nothing reached core");
    // GET 不能送出或刪除
    for p in ["/api/tasks/3/drafts/publish", "/api/tasks/3/drafts/delete"] {
        assert_eq!(send(h.addr, "GET", p, &l.get(), "").await.status, 405, "{p}");
    }
    assert_eq!(
        send(h.addr, "POST", "/api/tasks/3/drafts", &l.post(), "{}")
            .await
            .status,
        405
    );
}

// ---- 送往 core 的排隊與即時更新 (SSE)

/// 手動回覆的 core：請求送進 `requests`，測試以 [`ManualCore::reply`] 決定何時回覆 (WebUI 自身的事件立即回覆)
struct ManualCore {
    requests: tokio::sync::mpsc::UnboundedReceiver<Value>,
    replies: tokio::sync::mpsc::UnboundedSender<String>,
}

impl ManualCore {
    async fn next(&mut self, wait: Duration) -> Option<Value> {
        tokio::time::timeout(wait, self.requests.recv()).await.ok().flatten()
    }

    fn reply(&self, req: &Value, result: Value) {
        let line = json!({"id": req["id"], "ok": true, "result": result}).to_string();
        self.replies.send(line).unwrap();
    }
}

async fn start_manual() -> (SocketAddr, ManualCore, tempfile::TempDir) {
    let (dir, socket, rx) = launch().await;
    let stream = UnixStream::connect(&socket).await.unwrap();
    let (r, mut w) = stream.into_split();
    w.write_all(init_line(PORT).as_bytes()).await.unwrap();
    w.write_all(b"\n").await.unwrap();
    let (req_tx, requests) = tokio::sync::mpsc::unbounded_channel();
    let (replies, mut rep_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let auto = replies.clone();
    tokio::spawn(async move {
        while let Some(l) = rep_rx.recv().await {
            w.write_all(l.as_bytes()).await.unwrap();
            w.write_all(b"\n").await.unwrap();
        }
    });
    tokio::spawn(async move {
        let mut lines = BufReader::new(r).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let v: Value = serde_json::from_str(&line).unwrap();
            let event = matches!(
                v["op"].as_str(),
                Some("session.login" | "session.logout" | "web.view" | "web.suppressed")
            );
            // WebUI 自身的事件立即回覆 (core 也一樣佔名額)
            if event {
                let _ = auto.send(json!({"id": v["id"], "ok": true, "result": {}}).to_string());
            } else {
                let _ = req_tx.send(v);
            }
        }
    });
    let addr = tokio::time::timeout(Duration::from_secs(5), rx).await.unwrap().unwrap();
    (addr, ManualCore { requests, replies }, dir)
}

/// core 同時只會收到 8 個還沒回覆的請求 (多的在 titania 排隊，不會被 core 以 busy 拒絕)；
/// titania 等待逾時 (504) 不釋放名額，core 晚到的回覆才釋放 (core 端不會超過上限)
#[tokio::test]
async fn at_most_eight_requests_wait_on_core_and_timeouts_keep_the_slot() {
    let (addr, mut core, _dir) = start_manual().await;
    let l = login(addr).await;
    let mut pending = Vec::new();
    for _ in 0..10 {
        let h = l.get();
        pending.push(tokio::spawn(
            async move { send(addr, "GET", "/api/agents", &h, "").await },
        ));
    }
    let mut got = Vec::new();
    while let Some(r) = core.next(Duration::from_millis(300)).await {
        got.push(r);
    }
    assert_eq!(got.len(), 8, "{got:?}");
    // 都不回覆：全部 504 (排隊的 2 個也是：排隊的時間算在等待時間內)，core 不會收到第 9 個
    for p in pending {
        assert_eq!(p.await.unwrap().status, 504);
    }
    assert!(core.next(Duration::from_millis(300)).await.is_none());
    // 晚到的回覆釋放一個名額：新的請求送得到 core
    core.reply(&got[0], json!([]));
    let h = l.get();
    let t = tokio::spawn(async move { send(addr, "GET", "/api/agents", &h, "").await });
    let req = core
        .next(Duration::from_secs(2))
        .await
        .expect("a slot is free after the late reply");
    assert_eq!(req["op"], "agents.list");
    assert!(core.next(Duration::from_millis(200)).await.is_none());
    core.reply(&req, json!([]));
    assert_eq!(t.await.unwrap().status, 200);
}

/// 慢的 op (要啟動容器的稽核、寫入等) 同時最多佔 4 個名額：連點稽核分頁時，總覽、任務、核准的讀取
/// 不必排隊等它們 (core 仍不會收到第 9 個)；慢的 op 回覆後，排隊的慢 op 才送出
#[tokio::test]
async fn slow_ops_never_take_every_slot() {
    let (addr, mut core, _dir) = start_manual().await;
    let l = login(addr).await;
    let mut slow = Vec::new();
    for _ in 0..6 {
        let h = l.get();
        slow.push(tokio::spawn(async move {
            send(addr, "GET", "/api/audit/summary?days=7", &h, "").await
        }));
    }
    let mut got = Vec::new();
    while let Some(r) = core.next(Duration::from_millis(300)).await {
        got.push(r);
    }
    assert_eq!(got.len(), 4, "{got:?}");
    assert!(got.iter().all(|r| r["op"] == "audit.summary"), "{got:?}");
    // 一般讀取照樣送到 core (不等慢的 op)
    let mut fast = Vec::new();
    for _ in 0..4 {
        let h = l.get();
        fast.push(tokio::spawn(
            async move { send(addr, "GET", "/api/agents", &h, "").await },
        ));
    }
    let mut reads = Vec::new();
    while let Some(r) = core.next(Duration::from_millis(300)).await {
        reads.push(r);
    }
    assert_eq!(reads.len(), 4, "{reads:?}");
    assert!(reads.iter().all(|r| r["op"] == "agents.list"), "{reads:?}");
    for r in &reads {
        core.reply(r, json!([]));
    }
    for f in fast {
        assert_eq!(f.await.unwrap().status, 200);
    }
    // 慢的 op 回覆一個：排隊的慢 op 送出一個
    core.reply(&got[0], json!({}));
    let next = core
        .next(Duration::from_secs(2))
        .await
        .expect("a queued slow op is sent");
    assert_eq!(next["op"], "audit.summary");
    assert!(core.next(Duration::from_millis(300)).await.is_none());
    for r in got[1..].iter().chain([&next]) {
        core.reply(r, json!({}));
    }
    let last = core
        .next(Duration::from_secs(2))
        .await
        .expect("the last queued slow op is sent");
    core.reply(&last, json!({}));
    for s in slow {
        // 回覆的結構不符 (502) 也表示已送到 core 並收到回覆
        assert_ne!(s.await.unwrap().status, 504);
    }
}

/// 待辦頁一次查很多套件的資料、MR 的標題時，核准不必排隊等它們
#[tokio::test]
async fn card_details_do_not_hold_back_approvals() {
    let (addr, mut core, _dir) = start_manual().await;
    let l = login(addr).await;
    for i in 1..=12 {
        let (h, g) = (l.post(), l.get());
        tokio::spawn(async move {
            let body = format!(r#"{{"ecosystem":"npm","name":"p{i}"}}"#);
            send(addr, "POST", "/api/packages/info", &h, &body).await
        });
        tokio::spawn(async move {
            let path = format!("/api/gitlab/item?project=7&kind=mr&iid={i}&section=overview&page=1");
            send(addr, "GET", &path, &g, "").await
        });
    }
    let mut got = Vec::new();
    while let Some(r) = core.next(Duration::from_millis(300)).await {
        got.push(r);
    }
    assert_eq!(got.len(), 2, "{got:?}");
    let details = |r: &serde_json::Value| r["op"] == "packages.info" || r["op"] == "gitlab.item";
    assert!(got.iter().all(details), "{got:?}");
    let h = l.post();
    let write = tokio::spawn(async move { send(addr, "POST", "/api/tasks/7/cancel", &h, "").await });
    let req = core.next(Duration::from_secs(2)).await.expect("the write is sent");
    assert_eq!(req["op"], "tasks.cancel");
    core.reply(&req, json!({}));
    assert_eq!(write.await.unwrap().status, 200);
}

/// 總覽還在等 core 時，寫入照常立即回應；讀取期間有寫入的總覽不存入快取
#[tokio::test]
async fn a_slow_overview_does_not_hold_back_writes() {
    let (addr, mut core, _dir) = start_manual().await;
    let l = login(addr).await;
    let h = l.get();
    let overview = tokio::spawn(async move { send(addr, "GET", "/api/overview", &h, "").await });
    let mut reads = Vec::new();
    while reads.len() < 4 {
        reads.push(core.next(Duration::from_secs(2)).await.expect("overview reads"));
    }
    let h = l.post();
    let write = tokio::spawn(async move { send(addr, "POST", "/api/tasks/7/cancel", &h, "").await });
    let req = core.next(Duration::from_secs(2)).await.unwrap();
    assert_eq!(req["op"], "tasks.cancel");
    core.reply(&req, json!({}));
    let r = tokio::time::timeout(Duration::from_millis(500), write)
        .await
        .expect("the write waits for the overview");
    assert_eq!(r.unwrap().status, 200);
    let answer = default_answer();
    for r in &reads {
        core.reply(r, answer(r).unwrap()["result"].clone());
    }
    assert_eq!(overview.await.unwrap().status, 200);
    // 寫入前開始讀的結果沒有存入快取：重新讀取
    let h = l.get();
    let _again = tokio::spawn(async move { send(addr, "GET", "/api/overview", &h, "").await });
    assert!(
        core.next(Duration::from_secs(2)).await.is_some(),
        "a stale overview was cached"
    );
}

/// core 沒有回應時，同時等待的總覽共用一次失敗，不依序各等一次
#[tokio::test]
async fn waiting_overviews_share_a_failure() {
    let (addr, mut core, _dir) = start_manual().await;
    let l = login(addr).await;
    let mut all = Vec::new();
    for _ in 0..3 {
        let h = l.get();
        all.push(tokio::spawn(
            async move { send(addr, "GET", "/api/overview", &h, "").await },
        ));
    }
    for t in all {
        assert_eq!(t.await.unwrap().status, 504);
    }
    let mut ops = 0;
    while core.next(Duration::from_millis(100)).await.is_some() {
        ops += 1;
    }
    assert_eq!(ops, 4, "core was asked once");
}

/// 寫入在 titania 逾時 (504) 之後 core 才完成：即時更新的資料在回覆到達時立即重取
#[tokio::test]
async fn a_late_write_refreshes_the_streams() {
    let (addr, mut core, _dir) = start_manual().await;
    let l = login(addr).await;
    let _sse = open_sse(addr, &l.post(), &topics(&["/api/gitlab/mine?tab=review"])).await;
    let first = core.next(Duration::from_secs(2)).await.unwrap();
    assert_eq!(first["op"], "gitlab.mine");
    core.reply(&first, json!({"items": []}));
    let h = l.post();
    let write = tokio::spawn(async move { send(addr, "POST", "/api/tasks/7/cancel", &h, "").await });
    let req = core.next(Duration::from_secs(2)).await.unwrap();
    assert_eq!(req["op"], "tasks.cancel");
    assert_eq!(write.await.unwrap().status, 504);
    // 逾時當下重取一次
    let again = core.next(Duration::from_secs(2)).await.expect("refetch on timeout");
    assert_eq!(again["op"], "gitlab.mine");
    core.reply(&again, json!({"items": []}));
    assert!(core.next(Duration::from_millis(300)).await.is_none());
    // core 晚完成：再重取
    core.reply(&req, json!({}));
    let late = core
        .next(Duration::from_secs(2))
        .await
        .expect("refetch on the late reply");
    assert_eq!(late["op"], "gitlab.mine");
}

/// SSE 的串流 (一條連線，讀到結束或逾時)
struct Sse {
    s: tokio_rustls::client::TlsStream<TcpStream>,
    /// 還沒解開 chunked 的位元組
    raw: Vec<u8>,
    /// 解開 chunked 後的 body
    buf: Vec<u8>,
    /// 讀到最後一個 chunk (大小 0)
    ended: bool,
    status: u16,
    head: String,
}

async fn open_sse(addr: SocketAddr, headers: &[String], body: &str) -> Sse {
    let tcp = TcpStream::connect(addr).await.unwrap();
    let mut s = tls(&[b"http/1.1"])
        .connect(ServerName::try_from("localhost").unwrap(), tcp)
        .await
        .unwrap();
    let mut req = "POST /api/stream HTTP/1.1\r\n".to_string();
    for h in headers {
        req.push_str(h);
        req.push_str("\r\n");
    }
    req.push_str(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));
    s.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        let mut chunk = [0u8; 4096];
        let n = tokio::time::timeout(Duration::from_secs(5), s.read(&mut chunk))
            .await
            .unwrap()
            .unwrap();
        assert!(n > 0, "closed before the headers");
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..end]).to_string();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    buf.drain(..end + 4);
    let mut sse = Sse {
        s,
        raw: buf,
        buf: Vec::new(),
        ended: false,
        status,
        head,
    };
    sse.dechunk();
    sse
}

impl Sse {
    /// `raw` 中完整的 chunk 移到 `buf`
    fn dechunk(&mut self) {
        while !self.ended {
            let Some(eol) = self.raw.windows(2).position(|w| w == b"\r\n") else {
                return;
            };
            let size = usize::from_str_radix(std::str::from_utf8(&self.raw[..eol]).unwrap(), 16).unwrap();
            if self.raw.len() < eol + 2 + size + 2 {
                return;
            }
            self.buf.extend_from_slice(&self.raw[eol + 2..eol + 2 + size]);
            self.raw.drain(..eol + 2 + size + 2);
            self.ended = size == 0;
        }
    }

    /// 讀一次；連線結束或逾時時 false
    async fn read_until(&mut self, deadline: tokio::time::Instant) -> Option<bool> {
        let mut chunk = [0u8; 65536];
        match tokio::time::timeout_at(deadline, self.s.read(&mut chunk)).await {
            Ok(Ok(n)) if n > 0 => {
                self.raw.extend_from_slice(&chunk[..n]);
                self.dechunk();
                Some(true)
            }
            Ok(_) => Some(false),
            Err(_) => None,
        }
    }

    /// 下一個 `data` 事件的 JSON；逾時或連線結束時 `None`
    async fn event(&mut self, wait: Duration) -> Option<Value> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            if let Some(start) = self.buf.windows(6).position(|w| w == b"data: ")
                && let Some(len) = self.buf[start..].windows(2).position(|w| w == b"\n\n")
            {
                let v = serde_json::from_slice(&self.buf[start + 6..start + len]).unwrap();
                self.buf.drain(..start + len + 2);
                return Some(v);
            }
            if self.ended || self.read_until(deadline).await != Some(true) {
                return None;
            }
        }
    }

    /// 伺服器在 `wait` 內結束串流 (chunked 的結尾或關閉連線)
    async fn closes_within(&mut self, wait: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            if self.ended {
                return true;
            }
            match self.read_until(deadline).await {
                Some(true) => {}
                Some(false) => return true,
                None => return false,
            }
        }
    }
}

fn topics(t: &[&str]) -> String {
    json!({ "topics": t }).to_string()
}

/// 與 GET 相同的資料；多條串流共用一次抓取；寫入成功後立即重取並推送改變
#[tokio::test]
async fn stream_pushes_get_results_shares_fetches_and_refreshes_after_writes() {
    let title = Arc::new(Mutex::new("before".to_string()));
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (t2, c2) = (title.clone(), calls.clone());
    let fallback = default_answer();
    let h = start_with(Arc::new(move |req: &Value| match req["op"].as_str()? {
        "agents.list" => {
            c2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let t = t2.lock().unwrap().clone();
            reply_ok(
                req,
                json!([{"name": "main", "state": "working", "task_id": 7, "task_title": t}]),
            )
        }
        "tasks.add" => {
            *t2.lock().unwrap() = "after".into();
            reply_ok(req, json!({"id": 8}))
        }
        _ => fallback(req),
    }))
    .await;
    let l = login(h.addr).await;
    let get = send(h.addr, "GET", "/api/agents", &l.get(), "").await;
    assert_eq!(get.status, 200);
    let calls_now = || calls.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(calls_now(), 1);

    let mut a = open_sse(h.addr, &l.post(), &topics(&["/api/agents"])).await;
    assert_eq!(a.status, 200, "{}", a.head);
    assert!(
        a.head.to_ascii_lowercase().contains("content-type: text/event-stream"),
        "{}",
        a.head
    );
    assert!(
        a.head.to_ascii_lowercase().contains("cache-control: no-store"),
        "{}",
        a.head
    );
    let e = a.event(Duration::from_secs(3)).await.expect("first snapshot");
    assert_eq!(e["topic"], "/api/agents");
    assert_eq!(e["status"], 200);
    assert_eq!(e["body"], get.json());
    // 第一份抓到就送 (不等下一次每秒的檢查)
    assert!(e["age"].as_u64().unwrap() < 500, "{e}");
    assert_eq!(calls_now(), 2);
    // 第二條 (正規化後相同的 topic)：立即拿到同一份，不再向 core 取；age 是那一份開始抓取至今的時間
    tokio::time::sleep(Duration::from_millis(400)).await;
    let mut b = open_sse(h.addr, &l.post(), &topics(&["/api/agents?"])).await;
    let e = b.event(Duration::from_secs(3)).await.expect("shared snapshot");
    assert_eq!(e["topic"], "/api/agents?", "the raw topic string is echoed");
    assert_eq!(e["body"], get.json());
    assert!(e["age"].as_u64().unwrap() >= 400, "{e}");
    assert_eq!(calls_now(), 2);
    // 同一條串流中正規化後相同的兩個 topic：各自的事件，同一份抓取
    let mut c = open_sse(h.addr, &l.post(), &topics(&["/api/agents", "/api/agents?"])).await;
    assert_eq!(c.status, 200, "{}", c.head);
    let mut got = [
        c.event(Duration::from_secs(3)).await.unwrap(),
        c.event(Duration::from_secs(3)).await.unwrap(),
    ]
    .map(|e| e["topic"].as_str().unwrap().to_string());
    got.sort();
    assert_eq!(got, ["/api/agents", "/api/agents?"]);
    assert_eq!(calls_now(), 2);
    drop(c);
    // 沒有改變時不推送
    assert!(a.event(Duration::from_millis(500)).await.is_none());
    // 寫入成功：立即重取 (不等 10 秒)，兩條都收到改變
    let r = send(h.addr, "POST", "/api/tasks", &l.post(), r#"{"title":"x","body":""}"#).await;
    assert_eq!(r.status, 200, "{}", r.body);
    for s in [&mut a, &mut b] {
        let e = s
            .event(Duration::from_millis(500))
            .await
            .expect("pushed right after the write");
        assert_eq!(e["body"][0]["task_title"], "after");
    }
    assert_eq!(calls_now(), 3);
    // 串流不記查看 (只有使用者操作的 GET 記)
    let views: Vec<Value> = h
        .core
        .events()
        .await
        .into_iter()
        .filter(|e| e["op"] == "web.view")
        .collect();
    assert_eq!(views.len(), 1, "{views:?}");
    assert_eq!(views[0]["args"]["path"], "/api/agents");
}

/// 抓取最多同時 4 個：core 的名額至少留一半給使用者的請求
#[tokio::test]
async fn stream_fetches_leave_slots_for_user_requests() {
    let (addr, mut core, _dir) = start_manual().await;
    let l = login(addr).await;
    let all = [
        "/api/agents",
        "/api/system",
        "/api/auto",
        "/api/environments",
        "/api/forwards",
        "/api/mirrors",
    ];
    let s = open_sse(addr, &l.post(), &topics(&all)).await;
    assert_eq!(s.status, 200, "{}", s.head);
    // 都不回覆 (等待時間 800 ms)：同一時間 core 只看到 4 個抓取
    let mut got = Vec::new();
    while let Some(r) = core.next(Duration::from_millis(300)).await {
        got.push(r);
    }
    assert_eq!(got.len(), 4, "{got:?}");
    // 使用者的請求不必等抓取 (抓取逾時前就送到 core)
    let h = l.get();
    let t = tokio::spawn(async move { send(addr, "GET", "/api/quota", &h, "").await });
    let req = core
        .next(Duration::from_millis(300))
        .await
        .expect("the user request reaches core");
    assert_eq!(req["op"], "quota.get", "{req}");
    drop((t, s));
}

/// 待核准等要人回應的 topic 每 3 秒取一次，其他每 10 秒
#[tokio::test]
async fn approvals_are_refetched_every_3_seconds_and_others_every_10() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (approvals, agents) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (ap, ag) = (approvals.clone(), agents.clone());
    let fallback = default_answer();
    let h = start_with(Arc::new(move |req: &Value| match req["op"].as_str()? {
        "approvals.list" => {
            ap.fetch_add(1, Ordering::SeqCst);
            reply_ok(req, json!([]))
        }
        "agents.list" => {
            ag.fetch_add(1, Ordering::SeqCst);
            reply_ok(req, json!([]))
        }
        _ => fallback(req),
    }))
    .await;
    let l = login(h.addr).await;
    let mut s = open_sse(
        h.addr,
        &l.post(),
        &topics(&["/api/approvals?status=pending", "/api/agents"]),
    )
    .await;
    assert_eq!(s.status, 200, "{}", s.head);
    assert!(s.event(Duration::from_secs(3)).await.is_some());
    tokio::time::sleep(Duration::from_millis(3500)).await;
    assert_eq!(approvals.load(Ordering::SeqCst), 2, "fetched again after 3 s");
    assert_eq!(agents.load(Ordering::SeqCst), 1, "not before 10 s");
    drop(s);
}

/// 錯誤也照 GET 的狀態碼與 body 推送 (core 拒絕 → 409)
#[tokio::test]
async fn stream_pushes_errors_like_get() {
    let h = start_with(Arc::new(|req: &Value| match req["op"].as_str()? {
        "agents.list" => Some(json!({"id": req["id"], "ok": false, "error": "nope\u{202e}"})),
        _ => reply_ok(req, json!({})),
    }))
    .await;
    let l = login(h.addr).await;
    let get = send(h.addr, "GET", "/api/agents", &l.get(), "").await;
    let mut s = open_sse(h.addr, &l.post(), &topics(&["/api/agents"])).await;
    let e = s.event(Duration::from_secs(3)).await.unwrap();
    assert_eq!(e["status"], 409);
    assert_eq!(e["body"], get.json());
    assert!(!e.to_string().contains('\u{202e}'));
}

/// 登出 (或 session 失效) 後 1 秒左右結束串流，之後重新連線被拒
#[tokio::test]
async fn stream_ends_when_the_session_ends() {
    let h = start().await;
    let l = login(h.addr).await;
    let mut s = open_sse(h.addr, &l.post(), &topics(&["/api/agents"])).await;
    assert!(s.event(Duration::from_secs(3)).await.is_some());
    assert!(
        !s.closes_within(Duration::from_millis(1500)).await,
        "stays open while the session is valid"
    );
    let r = send(h.addr, "POST", "/api/logout", &l.post(), "{}").await;
    assert_eq!(r.status, 200);
    assert!(s.closes_within(Duration::from_secs(3)).await, "closed after logout");
    let r = send(h.addr, "POST", "/api/stream", &l.post(), &topics(&["/api/agents"])).await;
    assert_eq!(r.status, 401);

    // 別的瀏覽器重新登入換掉 session (同一個 cookie 名稱、新的 token)：舊串流的 token 不再有效
    let l1 = login(h.addr).await;
    let mut s = open_sse(h.addr, &l1.post(), &topics(&["/api/agents"])).await;
    assert!(s.event(Duration::from_secs(3)).await.is_some());
    let mut replaced = l1.post();
    replaced.push(format!("Cookie: {}", l1.cookie));
    let r = send(
        h.addr,
        "POST",
        "/api/login",
        &[write_headers(), vec![format!("Cookie: {}", l1.cookie)]].concat(),
        &json!({"user": USER, "password": PASSWORD}).to_string(),
    )
    .await;
    assert_eq!(r.status, 200);
    assert!(
        s.closes_within(Duration::from_secs(3)).await,
        "closed after the session was replaced"
    );
}

/// 串流的請求檢查與一般 API 相同：CSRF、Origin、Content-Type、method、body 上限、topic 的白名單
#[tokio::test]
async fn stream_requests_are_checked_like_other_writes() {
    let h = start().await;
    let l = login(h.addr).await;
    let ok = topics(&["/api/agents"]);
    let mut no_csrf = write_headers();
    no_csrf.push(format!("Cookie: {}", l.cookie));
    let mut bad_origin = l.post();
    bad_origin[2] = "Origin: https://evil.example".into();
    let mut bad_type = l.post();
    bad_type[3] = "Content-Type: text/plain".into();
    let mut cross = l.post();
    cross[1] = "Sec-Fetch-Site: cross-site".into();
    let mut two_tokens = l.post();
    two_tokens.push(format!("X-Uran-CSRF: {}", l.csrf));
    let mut upper = l.post();
    upper.retain(|h| !h.starts_with("X-Uran-CSRF"));
    upper.push(format!("X-Uran-CSRF: {}", l.csrf.to_uppercase()));
    let mut no_cookie = write_headers();
    no_cookie.push(format!("X-Uran-CSRF: {}", l.csrf));
    for (headers, status) in [
        (no_cookie, 401),
        (no_csrf, 403),
        (two_tokens, 403),
        (upper, 403),
        (bad_origin, 403),
        (bad_type, 415),
        (cross, 403),
    ] {
        let r = send(h.addr, "POST", "/api/stream", &headers, &ok).await;
        assert_eq!(r.status, status, "{headers:?}: {}", r.body);
        assert!(!r.body.contains("event:"), "{}", r.body);
    }
    let r = send(h.addr, "GET", "/api/stream", &l.get(), "").await;
    assert_eq!(r.status, 405);
    let big = topics(&[&format!(
        "/api/audit/host?days=1&q={}&category=main&origin=all&event=&page=1&size=20",
        "a".repeat(70_000)
    )]);
    let r = send(h.addr, "POST", "/api/stream", &l.post(), &big).await;
    assert_eq!(r.status, 413);
    for bad in [
        topics(&[]),
        topics(&["/api/sessions"]),
        topics(&["/api/settings/secrets"]),
        topics(&["/api/agents/detail?name=main"]),
        topics(&["/api/tasks/7/events"]),
        topics(&["/api/%61gents"]),
        topics(&["/api/../api/agents"]),
        topics(&["https://localhost:1781/api/agents"]),
        topics(&["/api/tasks"]),
        topics(&["/api/tasks?status=open&status=all&agent="]),
        topics(&["/api/agents", "/api/agents"]),
    ] {
        let r = send(h.addr, "POST", "/api/stream", &l.post(), &bad).await;
        assert_eq!(r.status, 400, "{bad}: {}", r.body);
        assert_eq!(r.json()["field"], "topics", "{bad}");
    }
    for bad in [
        r#"{"topics":["/api/agents"],"x":1}"#,
        r#"{"topics":"/api/agents"}"#,
        "[]",
        "",
    ] {
        let r = send(h.addr, "POST", "/api/stream", &l.post(), bad).await;
        assert_eq!(r.status, 400, "{bad}: {}", r.body);
    }
    // 檢查不通過的請求不會開始抓取
    assert!(h.core.ops().is_empty(), "{:?}", h.core.ops());
}

/// 串流 16 條、topic 合計 64 個；超過回 503，關閉後名額歸還
#[tokio::test]
async fn stream_and_topic_limits() {
    let h = start().await;
    let l = login(h.addr).await;
    let set = |from: usize| -> String {
        let t: Vec<String> = (from..from + 32)
            .map(|i| format!("/api/logs?service=tasks&lines={}", i + 1))
            .collect();
        let t: Vec<&str> = t.iter().map(String::as_str).collect();
        topics(&t)
    };
    let a = open_sse(h.addr, &l.post(), &set(0)).await;
    assert_eq!(a.status, 200, "{}", a.head);
    let b = open_sse(h.addr, &l.post(), &set(32)).await;
    assert_eq!(b.status, 200, "{}", b.head);
    // 64 個都在抓：再多一個新的 topic 就超過
    let r = send(h.addr, "POST", "/api/stream", &l.post(), &topics(&["/api/agents"])).await;
    assert_eq!(r.status, 503, "{}", r.body);
    // 已在抓的 topic 不算新的
    let mut c = open_sse(h.addr, &l.post(), &topics(&["/api/logs?service=tasks&lines=1"])).await;
    assert_eq!(c.status, 200, "{}", c.head);
    let _ = c.event(Duration::from_secs(2)).await;
    drop((a, b, c));
    // 伺服器寫入 (每秒的 ping) 失敗後才發現連線已關閉
    tokio::time::sleep(Duration::from_secs(3)).await;

    let mut open = Vec::new();
    for _ in 0..16 {
        let s = open_sse(h.addr, &l.post(), &topics(&["/api/agents"])).await;
        assert_eq!(s.status, 200, "{}", s.head);
        open.push(s);
    }
    let r = send(h.addr, "POST", "/api/stream", &l.post(), &topics(&["/api/agents"])).await;
    assert_eq!(r.status, 503, "{}", r.body);
    // 關閉一條：伺服器發現連線斷了就歸還名額
    drop(open.pop());
    let mut ok = false;
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let s = open_sse(h.addr, &l.post(), &topics(&["/api/agents"])).await;
        if s.status == 200 {
            ok = true;
            break;
        }
    }
    assert!(ok, "the slot comes back after a stream closes");
}

/// Artifact 專用的網域：自己的憑證 (SNI)，只有固定的檔案，不經過登入、API 與 core
#[tokio::test]
async fn the_artifact_host_only_serves_fixed_files() {
    let h = start().await;
    let l = login(h.addr).await;
    let host = format!("Host: {ARTIFACT_HOST}:{PORT}");
    let main = format!("https://localhost:{PORT}");
    let own = format!("https://{ARTIFACT_HOST}:{PORT}");
    let from_uran = [host.clone(), "Sec-Fetch-Site: cross-site".to_string()];
    let shell = send(h.addr, "GET", "/", &from_uran, "").await;
    assert_eq!(shell.status, 200);
    assert!(
        shell
            .body
            .contains(&format!(r#"src="{own}/lib/shell.js" data-main="{main}""#))
    );
    assert_eq!(shell.header("connection-allowlist"), Some("(response-origin)"));
    let csp = |script: &str| {
        format!(
            "sandbox allow-scripts allow-downloads allow-modals; default-src 'none'; script-src {script}; \
connect-src {own}/probe {main}/probe; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; \
media-src data: blob:; worker-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors {main}"
        )
    };
    assert_eq!(
        shell.header("content-security-policy").unwrap(),
        csp(&format!("'unsafe-inline' data: {own}/lib/"))
    );
    // 不支援 Connection-Allowlist 時用的：不執行 inline script
    let fixed = send(h.addr, "GET", "/static", &from_uran, "").await;
    assert_eq!(
        fixed.header("content-security-policy").unwrap(),
        csp(&format!("{own}/lib/shell.js {own}/lib/bridge.js"))
    );
    let lib = send(h.addr, "GET", "/lib/shell.js", &from_uran, "").await;
    assert_eq!((lib.status, lib.body.trim()), (200, "// test"));
    assert_eq!(lib.header("content-type"), Some("text/javascript; charset=utf-8"));
    assert_eq!(
        send(h.addr, "GET", "/lib/mermaid@1.2.3/dist/x.mjs", &from_uran, "")
            .await
            .status,
        200
    );
    for r in [&shell, &fixed, &lib] {
        assert_eq!(r.header("cross-origin-embedder-policy"), Some("require-corp"));
        assert_eq!(r.header("cross-origin-resource-policy"), Some("cross-origin"));
        assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(r.header("set-cookie"), None);
    }

    // 帶著有效的登入也拿不到 uran 的頁面與 API；路徑一律完整比對
    let mut signed = l.get();
    signed[0] = host.clone();
    let before = h.core.seen.lock().unwrap().len();
    for path in [
        "/index.html",
        "/assets/index-test.js",
        "/api/session",
        "/api/overview",
        "/lib/",
        "/lib",
        "/lib/../index.html",
        "/lib/%2e%2e/index.html",
        "/lib/..%2findex.html",
        "/lib//shell.js",
        "/lib/./shell.js",
        "/LIB/shell.js",
        "/lib/shell.js/",
        "/lib/shell.js?x",
        "/lib/notes.txt",
        "/lib/.hidden.js",
        "/static/",
        "/?x",
        "/%2f",
    ] {
        assert_eq!(send(h.addr, "GET", path, &signed, "").await.status, 404, "{path}");
    }
    for method in ["POST", "PUT", "OPTIONS", "HEAD", "DELETE"] {
        let r = send(h.addr, method, "/", &signed, "").await;
        assert_eq!((r.status, r.header("allow")), (405, Some("GET")), "{method}");
    }
    assert_eq!(h.core.seen.lock().unwrap().len(), before, "nothing reaches core");

    // 相近的 Host 不是這個網域，也不是 uran
    for bad in [
        format!("Host: {ARTIFACT_HOST}"),
        format!("Host: {ARTIFACT_HOST}.:{PORT}"),
        format!("Host: URAN-artifact.localhost:{PORT}"),
        format!("Host: x.{ARTIFACT_HOST}:{PORT}"),
        format!("Host: {ARTIFACT_HOST}:1"),
    ] {
        let r = send(h.addr, "GET", "/", &[bad.clone(), "Sec-Fetch-Site: none".into()], "").await;
        assert_eq!(r.status, 421, "{bad}");
    }
}

/// `/probe`：兩個網域都是空的 204；uran 的網域只有它接受跨站請求
#[tokio::test]
async fn only_the_probe_accepts_cross_site_requests() {
    let h = start().await;
    let cross = vec![format!("Host: localhost:{PORT}"), "Sec-Fetch-Site: cross-site".into()];
    let own = vec![
        format!("Host: {ARTIFACT_HOST}:{PORT}"),
        "Sec-Fetch-Site: cross-site".into(),
    ];
    for hdr in [&cross, &own] {
        let r = send(h.addr, "GET", "/probe", hdr, "").await;
        assert_eq!((r.status, r.body.as_str()), (204, ""));
        assert_eq!(r.header("access-control-allow-origin"), Some("*"));
        assert_eq!(r.header("cross-origin-resource-policy"), Some("cross-origin"));
        assert_eq!(r.header("set-cookie"), None);
    }
    for path in [
        "/probe/",
        "/probe?x",
        "/Probe",
        "/%70robe",
        "/probe/../",
        "//probe",
        "/",
        "/api/session",
    ] {
        let r = send(h.addr, "GET", path, &cross, "").await;
        assert_eq!(r.status, 403, "{path}");
        assert_eq!(r.header("access-control-allow-origin"), None, "{path}");
        assert_eq!(r.header("cross-origin-resource-policy"), Some("same-origin"), "{path}");
    }
    assert_eq!(send(h.addr, "POST", "/probe", &cross, "").await.status, 403);
}

/// 對話：查詢參數、body 的繞過案例 (大寫 UUID、未知欄位、重複的 key、型別混淆、text 與 task_id 同時或都沒有)
/// 不到 core；回應以固定結構轉送 (core 多給的欄位 502)
#[tokio::test]
async fn chats_are_strict() {
    const ID: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
    const TAB: &str = "8D6F0A3C5E7B9124D0C1E2F3A4B5C6D7";
    const CHANGE: &str = r#"{"items":[{"id":7,"text":"60"}],"reopen":false}"#;
    const SCHEDULE: &str =
        r#"{"agent":"main","title":"daily","text":"hi","cron":"0 9 * * *","same_chat":false,"catch_up":true}"#;
    let h = start_with(Arc::new(|req: &Value| {
        let view = json!({"id": ID, "agent": "main", "environment": "default", "origin": "web", "state": "idle",
            "task_id": null, "title": "t", "turn": 1, "created_ms": 1, "updated_ms": 2, "permits": []});
        let r = match req["op"].as_str()? {
            "chats.list" if req["args"]["all"] == true => json!([view]),
            "chats.list" => json!({"chats": [view], "truncated": true}),
            "chats.events" if req["args"]["after"] == 9 => json!({"chat": view, "events": [], "more": false, "x": 1}),
            "chats.events" => json!({"chat": view, "events": [{"seq": 1, "ts_ms": 1, "turn": 1, "kind": "text",
                "text": "hi", "error": false, "truncated": false}], "more": false}),
            "agents.remote_chat" if req["args"]["name"] == "odd" => json!({"title": "", "last_ms": 1, "events": [], "truncated": false, "x": 1}),
            "agents.remote_chat" => json!({"title": "fix it", "last_ms": 1, "events": [{"seq": 1, "ts_ms": 1, "turn": 1, "kind": "text",
                "text": "hi"}], "truncated": true}),
            "chats.diff" => json!({"repos": ["work/app"], "diff": "a\n", "truncated": true, "running": true}),
            "chats.image" if req["args"]["n"] == 1 => json!({"mime": "", "data": "", "parts": 0, "x": 1}),
            "chats.image" => json!({"mime": "image/png", "data": "QQ==", "parts": 1}),
            "chats.file" if req["args"]["path"] == "odd.md" => json!({"state": "text", "x": 1}),
            "chats.file" => json!({"state": "text", "path": "/workspace/main/a.md", "host_path": null, "bytes": 2, "text": "a\n",
                "truncated": false, "matches": [], "app": "zed"}),
            "chats.file_open" if req["args"]["path"] == "odd.md" => json!({"state": "opened", "copy": false, "matches": [], "text": "x"}),
            "chats.file_open" => json!({"state": "opened", "copy": false, "matches": []}),
            // `short.md`：少回一個
            "chats.files" if req["args"]["paths"][0] == "short.md" => json!({"there": []}),
            "chats.files" => json!({"there": vec![Value::Bool(false); req["args"]["paths"].as_array()?.len()]}),
            "chats.jobs" => json!({"jobs": [{"pid": 7, "start": 9, "command": "npm test", "seconds": 3},
                {"name": "web", "pid": 8, "start": 9, "command": "npm run dev", "seconds": 4}]}),
            "chats.job_log" if req["args"]["lines"] == 9 => json!({"text": "", "more": false, "path": "/x"}),
            "chats.job_log" => json!({"text": "ready\n", "more": true}),
            "chats.browser" if req["args"]["after"] == 9 => json!({"seq": 9, "open": true}),
            "chats.browser" => {
                json!({"seq": 3, "open": true, "shown": TAB, "picked": false, "held": false, "holdable": true,
                "tabs": [{"id": TAB, "url": "http://localhost:3000/", "title": "t"}], "width": 64, "height": 48, "data": "/9j/"})
            }
            "chats.threads" if req["args"]["id"] == ID => {
                let mut t = view.clone();
                t["parent"] = json!(ID);
                t["report"] = json!({"status": "review_ready", "summary": "done", "ts_ms": 3});
                json!({"threads": [t], "truncated": false})
            }
            "chats.threads" => json!({"threads": [], "truncated": false, "x": 1}),
            "chats.start" => json!({"id": ID}),
            "confirmations.change" => json!({"chat": ID}),
            "confirmations.context" if req["args"]["id"] == 8 => json!({"moment": null, "path": "/x"}),
            "confirmations.context" => json!({"moment": {"chat": ID, "seq": 3, "said": [], "edits": [], "related": false, "more": false}}),
            "reviews.context" if req["args"]["id"] == 8 => json!({"moment": null, "path": "/x"}),
            "reviews.context" => json!({"moment": null}),
            "reviews.decide" => json!({"updated_ms": 9}),
            "chats.artifact_open" => json!({"id": ID, "version": 2, "problem": null}),
            "chats.artifacts" => json!({"artifacts": [{"id": ID, "title": "t", "name": "a.html", "kind": "html",
                "chat": ID, "chat_title": "c", "agent": "main", "main": null, "updated_ms": 1,
                "options": ["A", "B"], "recommended": "B", "waiting": true, "answer": null,
                "versions": [{"version": 2, "bytes": 3, "created_ms": 1}]}], "truncated": false}),
            "chats.artifact" => json!({"data": "QUJD", "parts": 1}),
            "chats.browser_elements" => json!({"width": 10, "height": 10, "elements": [{"x": -1, "y": 0, "w": 1, "h": 1, "label": "p"}]}),
            "chats.browser_go" | "chats.browser_hold" | "chats.browser_input" | "chats.send" | "chats.stop" | "chats.job_stop" | "chats.close" | "chats.reopen" | "chats.rename" | "chats.model"
            | "chats.permit" | "reviews.submit" => json!({}),
            _ => return default_answer()(req),
        };
        reply_ok(req, r)
    }))
    .await;
    let l = login(h.addr).await;
    let r = send(h.addr, "GET", "/api/chats?status=open", &l.get(), "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(h.core.last()["args"], json!({"all": false}));
    assert_eq!(r.json()["truncated"], true);
    assert_eq!(r.json()["chats"][0]["id"], ID);
    // 舊的形式 (陣列) 不轉送
    let r = send(h.addr, "GET", "/api/chats?status=all", &l.get(), "").await;
    assert_eq!(r.status, 502, "a bare array from core: {}", r.body);
    let r = send(
        h.addr,
        "GET",
        &format!("/api/chats/events?id={ID}&after=0&before="),
        &l.get(),
        "",
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["events"][0]["text"], "hi");
    assert_eq!(h.core.last()["args"], json!({"id": ID, "after": 0}));
    let path = format!("/api/chats/events?id={ID}&after=0&before=9007199254740991");
    let r = send(h.addr, "GET", &path, &l.get(), "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        h.core.last()["args"],
        json!({"id": ID, "after": 0, "before": 9007199254740991u64})
    );
    let r = send(
        h.addr,
        "GET",
        &format!("/api/chats/events?id={ID}&after=9&before="),
        &l.get(),
        "",
    )
    .await;
    assert_eq!(r.status, 502, "extra field from core: {}", r.body);
    // Thread 清單：parent 與 report 原樣轉送；core 多給的欄位 502
    let r = send(h.addr, "GET", &format!("/api/chats/threads?id={ID}"), &l.get(), "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(h.core.last()["op"], "chats.threads");
    assert_eq!(h.core.last()["args"], json!({"id": ID}));
    assert_eq!(r.json()["threads"][0]["parent"], ID);
    assert_eq!(r.json()["threads"][0]["report"]["status"], "review_ready");
    let other = "0f8fad5b-d9cb-469f-a165-70867728950f";
    let r = send(h.addr, "GET", &format!("/api/chats/threads?id={other}"), &l.get(), "").await;
    assert_eq!(r.status, 502, "extra field from core: {}", r.body);
    let r = send(
        h.addr,
        "GET",
        &format!("/api/chats/diff?id={ID}&repo=work%2Fapp"),
        &l.get(),
        "",
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(h.core.last()["args"], json!({"id": ID, "repo": "work/app"}));
    assert_eq!(
        (r.json()["truncated"].clone(), r.json()["diff"].clone()),
        (json!(true), json!("a\n"))
    );
    // Agent 的記憶：名稱、關鍵字與檔名在送出前檢查，檔名不能帶路徑；不能用 GET 寫入
    let n = h.core.ops().len();
    for q in [
        "memories?name=main",
        "memories?q=",
        "memories?name=..%2Fx&q=",
        "memories?name=main&q=a%E2%80%AEb",
        "memories?name=main&q=&file=a.md",
        "memory?name=main",
        "memory?name=main&file=..%2Fa.md",
        "memory?name=main&file=%2Fetc%2Fa.md",
        "memory?name=main&file=a%5Cb.md",
        "memory?name=main&file=.a.md",
        "memory?name=main&file=a.json",
        "memory?name=main&file=a%00.md",
        "memory?name=main&file=%252e%252e%252fa",
        "memory?name=main&file=a.md&file=b.md",
        "memory/save",
        "memory/delete",
        "memory/backup",
    ] {
        let r = send(h.addr, "GET", &format!("/api/agents/{q}"), &l.get(), "").await;
        assert!(matches!(r.status, 400 | 404 | 405), "{q}: {} {}", r.status, r.body);
    }
    assert_eq!(h.core.ops().len(), n, "nothing reaches the core");
    // 遠端控制的對話：唯讀，core 多給的欄位 502
    let remote = |q: &str| format!("/api/agents/remote-chat?{q}");
    let r = send(h.addr, "GET", &remote(&format!("name=main&id={ID}")), &l.get(), "").await;
    assert_eq!(
        (r.status, r.json()["truncated"].clone()),
        (200, json!(true)),
        "{}",
        r.body
    );
    assert_eq!(h.core.last()["op"], "agents.remote_chat");
    assert_eq!(h.core.last()["args"], json!({"name": "main", "id": ID}));
    let r = send(h.addr, "GET", &remote(&format!("name=odd&id={ID}")), &l.get(), "").await;
    assert_eq!(r.status, 502, "extra field from core: {}", r.body);
    let image = |q: &str| format!("/api/chats/image?id={ID}&{q}");
    let r = send(h.addr, "GET", &image("seq=3&n=0&part=0"), &l.get(), "").await;
    assert_eq!((r.status, r.json()["data"].clone()), (200, json!("QQ==")), "{}", r.body);
    assert_eq!(h.core.last()["args"], json!({"id": ID, "seq": 3, "n": 0, "part": 0}));
    let r = send(h.addr, "GET", &image("seq=3&n=1&part=0"), &l.get(), "").await;
    assert_eq!(r.status, 502, "extra field from core: {}", r.body);
    // 追認當時的對話
    let r = send(h.addr, "GET", "/api/confirmations/context?id=7", &l.get(), "").await;
    assert_eq!(
        (r.status, r.json()["moment"]["seq"].clone()),
        (200, json!(3)),
        "{}",
        r.body
    );
    assert_eq!(h.core.last()["args"], json!({"id": 7}));
    let r = send(h.addr, "GET", "/api/confirmations/context?id=8", &l.get(), "").await;
    assert_eq!(r.status, 502, "extra field from core: {}", r.body);
    // 寫留言時的對話
    let r = send(h.addr, "GET", "/api/reviews/context?id=7", &l.get(), "").await;
    assert_eq!((r.status, r.json()), (200, json!({"moment": null})), "{}", r.body);
    assert_eq!(
        (h.core.last()["op"].clone(), h.core.last()["args"].clone()),
        (json!("reviews.context"), json!({"id": 7}))
    );
    let r = send(h.addr, "GET", "/api/reviews/context?id=8", &l.get(), "").await;
    assert_eq!(r.status, 502, "extra field from core: {}", r.body);
    // 背景工作：清單、輸出
    let r = send(h.addr, "GET", &format!("/api/chats/jobs?id={ID}"), &l.get(), "").await;
    assert_eq!(
        (r.status, r.json()["jobs"][1]["name"].clone()),
        (200, json!("web")),
        "{}",
        r.body
    );
    assert_eq!(h.core.last()["args"], json!({"id": ID}));
    let log = |q: &str| format!("/api/chats/job-log?id={ID}&{q}");
    let r = send(h.addr, "GET", &log("name=web&lines=10"), &l.get(), "").await;
    assert_eq!((r.status, r.json()["more"].clone()), (200, json!(true)), "{}", r.body);
    assert_eq!(h.core.last()["args"], json!({"id": ID, "name": "web", "lines": 10}));
    let r = send(h.addr, "GET", &log("name=web&lines=9"), &l.get(), "").await;
    assert_eq!(r.status, 502, "extra field from core: {}", r.body);
    for bad in [
        "name=..%2Fweb&lines=10",
        "name=Web&lines=10",
        "name=-n&lines=10",
        "name=web&lines=501",
        "name=web&lines=0",
        "name=web",
    ] {
        let r = send(h.addr, "GET", &log(bad), &l.get(), "").await;
        assert_eq!(r.status, 400, "{bad}: {}", r.body);
    }
    let view = |q: &str| format!("/api/chats/file?id={ID}&{q}");
    let r = send(h.addr, "GET", &view("path=docs%2Fa.md"), &l.get(), "").await;
    assert_eq!((r.status, r.json()["text"].clone()), (200, json!("a\n")), "{}", r.body);
    assert_eq!(h.core.last()["args"], json!({"id": ID, "path": "docs/a.md"}));
    let r = send(h.addr, "GET", &view("path=odd.md"), &l.get(), "").await;
    assert_eq!(r.status, 502, "extra field from core: {}", r.body);
    let n = h.core.ops().len();
    for bad in [
        "path=",
        "path=a.md&path=b.md",
        "path=a%0Ab",
        "path=a%00",
        "path=a%E2%80%AEdm",
        "path=a.md&host=x",
        "path=a.md&part=0",
    ] {
        let r = send(h.addr, "GET", &view(bad), &l.get(), "").await;
        assert_eq!(r.status, 400, "{bad}: {}", r.body);
    }
    assert_eq!(h.core.ops().len(), n);
    let r = send(
        h.addr,
        "POST",
        "/api/chats/artifact/open",
        &l.post(),
        &format!(r#"{{"id":"{ID}","path":"out/a.html"}}"#),
    )
    .await;
    assert_eq!(
        (r.status, r.json()),
        (200, json!({"id": ID, "version": 2, "problem": null})),
        "{}",
        r.body
    );
    assert_eq!(h.core.last()["args"], json!({"id": ID, "path": "out/a.html"}));
    let pick = format!(r#"{{"id":"{ID}","text":"a","artifact":{{"id":"{ID}","choice":"B 分頁"}}}}"#);
    let r = send(h.addr, "POST", "/api/chats/send", &l.post(), &pick).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(h.core.last()["args"]["artifact"], json!({"id": ID, "choice": "B 分頁"}));
    let there = "/api/chats/files";
    let paths = |p: &str| format!(r#"{{"id":"{ID}","paths":{p}}}"#);
    let r = send(h.addr, "POST", there, &l.post(), &paths(r#"["docs/a.md","/tmp/b.md"]"#)).await;
    assert_eq!(
        (r.status, r.json()),
        (200, json!({"there": [false, false]})),
        "{}",
        r.body
    );
    assert_eq!(
        h.core.last()["args"],
        json!({"id": ID, "paths": ["docs/a.md", "/tmp/b.md"]})
    );
    let r = send(h.addr, "POST", there, &l.post(), &paths(r#"["short.md"]"#)).await;
    assert_eq!(r.status, 502, "one answer missing: {}", r.body);
    let n = h.core.ops().len();
    for bad in [
        "[]".to_string(),
        r#""a.md""#.into(),
        r#"[""]"#.into(),
        r#"["a.md",null]"#.into(),
        r#"["a\nb"]"#.into(),
        r#"["a\u0000"]"#.into(),
        r#"["a\u202edm"]"#.into(),
        r#"["a.md"],"paths":["b.md"]"#.into(),
        r#"["a.md"],"host":"x""#.into(),
        r#"["a.md"],"max":100"#.into(),
        format!(r#"["{}"]"#, "a".repeat(1025)),
        json!(vec!["a.md"; 51]).to_string(),
    ] {
        let r = send(h.addr, "POST", there, &l.post(), &paths(&bad)).await;
        assert_eq!(r.status, 400, "{bad}: {}", r.body);
    }
    // 用連結打不開 (只有 cookie 的由 cookie_alone_is_useless_on_every_api 檢查)
    let r = send(h.addr, "GET", &format!("{there}?id={ID}"), &l.get(), "").await;
    assert!(r.status >= 400, "{}", r.body);
    assert_eq!(h.core.ops().len(), n);
    let file = |rest: &str| format!(r#"{{"id":"{ID}",{rest}}}"#);
    let open = "/api/chats/file-open";
    let r = send(
        h.addr,
        "POST",
        open,
        &l.post(),
        &file(r#""path":"docs/a.md","reveal":false"#),
    )
    .await;
    assert_eq!(
        (r.status, r.json()["state"].clone()),
        (200, json!("opened")),
        "{}",
        r.body
    );
    assert_eq!(
        h.core.last()["args"],
        json!({"id": ID, "path": "docs/a.md", "reveal": false})
    );
    let r = send(
        h.addr,
        "POST",
        open,
        &l.post(),
        &file(r#""path":"odd.md","reveal":false"#),
    )
    .await;
    assert_eq!(r.status, 502, "extra field from core: {}", r.body);
    let n = h.core.ops().len();
    for bad in [
        r#""path":"a.md""#.to_string(),
        r#""path":"a.md","reveal":1"#.into(),
        r#""path":"","reveal":false"#.to_string(),
        r#""path":null,"reveal":false"#.into(),
        r#""path":["a.md"],"reveal":false"#.into(),
        r#""path":"a.md","path":"b.md","reveal":false"#.into(),
        r#""path":"a\nb","reveal":false"#.into(),
        r#""path":"a\u0000","reveal":false"#.into(),
        r#""path":"a\u202edm","reveal":false"#.into(),
        r#""path":"a.md","app":"Terminal","reveal":false"#.into(),
        r#""path":"a.md","host":"x","reveal":false"#.into(),
        format!(r#""path":"{}","reveal":false"#, "a".repeat(1025)),
    ] {
        let r = send(h.addr, "POST", open, &l.post(), &file(&bad)).await;
        assert_eq!(r.status, 400, "{bad}: {}", r.body);
    }
    // 不能用連結觸發
    let r = send(h.addr, "GET", &format!("{open}?id={ID}&path=a.md"), &l.get(), "").await;
    assert!(r.status >= 400, "{}", r.body);
    assert_eq!(h.core.ops().len(), n);
    let browser = |q: &str| format!("/api/chats/browser?id={ID}&{q}");
    let r = send(
        h.addr,
        "GET",
        &browser("after=1&tab=&site=5173%2Fa%3Fb%3D1"),
        &l.get(),
        "",
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        h.core.last()["args"],
        json!({"id": ID, "after": 1, "site": "5173/a?b=1"})
    );
    for (path, op, args) in [
        (
            format!("/api/chats/artifacts?id={ID}&artifact="),
            "chats.artifacts",
            json!({"id": ID}),
        ),
        (
            format!("/api/chats/artifacts?id=&artifact={ID}"),
            "chats.artifacts",
            json!({"artifact": ID}),
        ),
        (
            "/api/chats/artifacts?id=&artifact=".to_string(),
            "chats.artifacts",
            json!({}),
        ),
        (
            format!("/api/chats/artifact?id={ID}&version=2&part=0"),
            "chats.artifact",
            json!({"id": ID, "version": 2, "part": 0}),
        ),
    ] {
        let r = send(h.addr, "GET", &path, &l.get(), "").await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        let last = h.core.last();
        assert_eq!((&last["op"], &last["args"]), (&json!(op), &args));
    }
    let r = send(h.addr, "GET", &browser("after=1&tab=&site="), &l.get(), "").await;
    assert_eq!((r.status, r.json()["data"].clone()), (200, json!("/9j/")), "{}", r.body);
    assert_eq!(h.core.last()["args"], json!({"id": ID, "after": 1}));
    for tab in ["latest", TAB] {
        let r = send(
            h.addr,
            "GET",
            &browser(&format!("after=1&tab={tab}&site=")),
            &l.get(),
            "",
        )
        .await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(h.core.last()["args"], json!({"id": ID, "after": 1, "tab": tab}));
    }
    let r = send(h.addr, "GET", &browser("after=9&tab=&site="), &l.get(), "").await;
    assert_eq!(r.status, 502, "missing fields from core: {}", r.body);
    let n = h.core.ops().len();
    let upper = ID.to_uppercase();
    for path in [
        "/api/chats".to_string(),
        browser("after=1"),
        browser("after=0&tab="),
        browser("after=-1&tab="),
        browser("after=01&tab="),
        browser("after=1&after=2&tab="),
        browser("after=1&tab=&session=0123456789abcdef"),
        browser(&format!("after=1&tab={}", TAB.to_lowercase())),
        browser(&format!("after=1&tab={TAB}%0A&site=")),
        browser(&format!("after=1&tab={TAB}&tab=latest&site=")),
        browser("after=1&tab=Latest&site="),
        browser("after=1&tab="),
        browser("after=1&tab=&site=80%40evil.example"),
        browser("after=1&tab=&site=http%3A%2F%2Fevil.example"),
        browser("after=1&tab=&site=0"),
        browser("after=1&tab=&site=3000%2Fa%0Ab"),
        format!("/api/chats/artifact?id={ID}&version=0&part=0"),
        format!("/api/chats/artifact?id={ID}&version=1&part=100"),
        format!("/api/chats/artifact?id={ID}&version=..%2F1&part=0"),
        format!("/api/chats/artifact?id=..%2F{ID}&version=1&part=0"),
        format!("/api/chats/artifact?id={ID}&version=1"),
        format!("/api/chats/artifacts?id={upper}&artifact="),
        format!("/api/chats/artifacts?id={ID}&artifact=..%2F{ID}"),
        format!("/api/chats/artifacts?id={ID}"),
        format!("/api/chats/browser?id={ID}&tab=&site="),
        format!("/api/chats/browser?id={upper}&after=1&tab=&site="),
        format!("/api/chats/browser?id=..%2F{ID}&after=1&tab=&site="),
        "/api/chats?status=closed".into(),
        "/api/chats?status=all&status=open".into(),
        format!("/api/chats/events?id={upper}&after=0&before="),
        format!("/api/chats/events?id={{{ID}}}&after=0&before="),
        format!("/api/chats/events?id={ID}&after=-1&before="),
        format!("/api/chats/events?id={ID}&after=00&before="),
        format!("/api/chats/events?id={ID}&after=9007199254740992&before="),
        format!("/api/chats/events?id={ID}"),
        format!("/api/chats/events?id={ID}&after=0"),
        format!("/api/chats/events?id={ID}&after=&before=1"),
        format!("/api/chats/events?id={ID}&after=0&before=&x=1"),
        format!("/api/chats/events?id={ID}&after=0&before=0"),
        format!("/api/chats/events?id={ID}&after=0&before=-1"),
        format!("/api/chats/events?id={ID}&after=0&before=9007199254740992"),
        "/api/chats/threads".to_string(),
        format!("/api/chats/threads?id={upper}"),
        format!("/api/chats/threads?id=..%2F{ID}"),
        format!("/api/chats/threads?id={ID}&id={ID}"),
        format!("/api/chats/threads?id={ID}&x=1"),
        image("seq=0&n=0&part=0"),
        image("seq=03&n=0&part=0"),
        image("seq=3&n=00&part=0"),
        image("seq=3&n=100&part=0"),
        image("seq=3&n=0&part=-1"),
        image("seq=3&n=0&part=+1"),
        image("seq=3&n=0"),
        image("seq=3&n=0&part=0&path=%2Fetc%2Fpasswd"),
        image("seq=3&n=0&n=1&part=0"),
        "/api/confirmations/context".into(),
        "/api/confirmations/context?id=".into(),
        "/api/confirmations/context?id=0".into(),
        "/api/confirmations/context?id=-1".into(),
        "/api/confirmations/context?id=07".into(),
        "/api/confirmations/context?id=7&id=8".into(),
        format!("/api/confirmations/context?id=7&chat={ID}"),
        "/api/confirmations/context?id=..%2F7".into(),
        "/api/reviews/context".into(),
        "/api/reviews/context?id=".into(),
        "/api/reviews/context?id=0".into(),
        "/api/reviews/context?id=-1".into(),
        "/api/reviews/context?id=07".into(),
        "/api/reviews/context?id=7&id=8".into(),
        format!("/api/reviews/context?id=7&chat={ID}"),
        "/api/reviews/context?id=..%2F7".into(),
        format!("/api/chats/image?id={upper}&seq=3&n=0&part=0"),
        remote(&format!("id={ID}")),
        remote("name=main"),
        remote(&format!("name=Main&id={ID}")),
        remote(&format!("name=..%2Fmain&id={ID}")),
        remote(&format!("name=main&id={upper}")),
        remote(&format!("name=main&id=..%2F{ID}")),
        remote(&format!("name=main&id={ID}%00")),
        remote(&format!("name=main&id={ID}&id={ID}")),
        remote(&format!("name=main&id={ID}&path=%2Fetc%2Fpasswd")),
        format!("/api/chats/diff?id={ID}&repo="),
        format!("/api/chats/diff?id={ID}&repo=a%0Ab"),
        format!("/api/chats/diff?id={ID}&repo=a%E2%80%8Bb"),
    ] {
        let r = send(h.addr, "GET", &path, &l.get(), "").await;
        assert_eq!(r.status, 400, "{path}: {}", r.body);
    }
    for (path, body) in [
        ("/api/chats/start", r#"{"agent":"main"}"#.to_string()),
        ("/api/chats/start", r#"{"agent":"main","text":"hi","task_id":1}"#.into()),
        (
            "/api/chats/start",
            format!(r#"{{"agent":"main","text":"hi","chat_id":"{ID}"}}"#),
        ),
        ("/api/chats/start", r#"{"agent":"main","text":"   "}"#.into()),
        ("/api/chats/start", "{\"agent\":\"main\",\"text\":\"a\\u202eb\"}".into()),
        ("/api/chats/start", r#"{"agent":"Main","text":"hi"}"#.into()),
        ("/api/chats/start", r#"{"agent":"main","text":"hi","text":"ho"}"#.into()),
        ("/api/chats/start", r#"{"agent":"main","text":"hi","x":1}"#.into()),
        ("/api/chats/start", r#"{"agent":"main","task_id":"1"}"#.into()),
        ("/api/chats/start", r#"{"agent":"main","task_id":0}"#.into()),
        (
            "/api/chats/start",
            format!(r#"{{"agent":"main","text":"{}"}}"#, "a".repeat(64 * 1024 + 1)),
        ),
        ("/api/chats/send", format!(r#"{{"id":"{upper}","text":"hi"}}"#)),
        ("/api/chats/send", format!(r#"{{"id":"{ID}"}}"#)),
        ("/api/chats/stop", format!(r#"{{"id":"{ID}","force":true}}"#)),
        ("/api/chats/job-stop", format!(r#"{{"id":"{ID}","pid":7}}"#)),
        ("/api/chats/job-stop", format!(r#"{{"id":"{ID}","pid":-7,"start":9}}"#)),
        (
            "/api/chats/job-stop",
            format!(r#"{{"id":"{ID}","name":"a b","pid":7,"start":9}}"#),
        ),
        ("/api/chats/browser/hold", format!(r#"{{"id":"{ID}"}}"#)),
        (
            "/api/chats/browser/go",
            format!(r#"{{"id":"{ID}","site":"80@evil.example"}}"#),
        ),
        ("/api/chats/browser/go", format!(r#"{{"id":"{ID}","url":"80"}}"#)),
        ("/api/chats/browser/elements", format!(r#"{{"id":"{ID}","js":"1"}}"#)),
        ("/api/chats/browser/hold", format!(r#"{{"id":"{ID}","hold":1}}"#)),
        (
            "/api/chats/browser/input",
            format!(r#"{{"id":"{ID}","tab":"{TAB}","events":[]}}"#),
        ),
        (
            "/api/chats/browser/input",
            format!(r#"{{"id":"{ID}","tab":"{TAB}\n","events":[{{"type":"text","text":"a"}}]}}"#),
        ),
        (
            "/api/chats/browser/input",
            format!(r#"{{"id":"{ID}","tab":"{TAB}","events":[{{"type":"text","text":"a\u0000"}}]}}"#),
        ),
        (
            "/api/chats/browser/input",
            format!(r#"{{"id":"{ID}","tab":"{TAB}","events":[{{"type":"eval","text":"a"}}]}}"#),
        ),
        ("/api/chats/resume_now", format!(r#"{{"id":"../{ID}"}}"#)),
        ("/api/chats/resume_now", format!(r#"{{"id":"{ID}","at":0}}"#)),
        ("/api/chats/resume_cancel", format!(r#"{{"id":"{upper}"}}"#)),
        ("/api/chats/unsend", format!(r#"{{"id":"{ID}"}}"#)),
        ("/api/chats/unsend", format!(r#"{{"id":"{ID}","work":"1"}}"#)),
        ("/api/hosts/servers/stop", r#"{"id":"../x"}"#.into()),
        ("/api/hosts/servers/stop", r#"{}"#.into()),
        (
            "/api/hosts/egress",
            r#"{"host":"vm","value":"*.example.com","allow":true}"#.into(),
        ),
        ("/api/hosts/egress", r#"{"host":"vm","value":"a.example.com"}"#.into()),
        ("/api/chats/close", format!(r#"{{"id":["{ID}"]}}"#)),
        ("/api/chats/reopen", format!(r#"{{"id":"{}"}}"#, ID.to_uppercase())),
        ("/api/chats/reopen", format!(r#"{{"id":"{ID}","x":1}}"#)),
        ("/api/chats/reopen", format!(r#"{{"id":"{ID}","id":"{ID}"}}"#)),
        ("/api/chats/reopen", r#"{}"#.into()),
        // 改名：標題同任務標題 (1-200 字元、一行、沒有控制與 bidi 字元、NFC)
        ("/api/chats/send", format!(r#"{{"id":"{ID}","text":"a","now":1}}"#)),
        ("/api/chats/send-now", format!(r#"{{"id":"{ID}"}}"#)),
        (
            "/api/chats/upload",
            r#"{"agent":"main","name":"../../x","bytes":1,"offset":0,"data":""}"#.into(),
        ),
        (
            "/api/chats/upload",
            r#"{"agent":"main","name":"a\\b","bytes":1,"offset":0,"data":""}"#.into(),
        ),
        (
            "/api/chats/upload",
            format!(r#"{{"id":"{upper}","offset":0,"data":""}}"#),
        ),
        (
            "/api/chats/upload",
            format!(r#"{{"id":"{ID}","offset":0,"data":"","path":"/etc/x"}}"#),
        ),
        ("/api/chats/send", format!(r#"{{"id":"{ID}","files":["../x"]}}"#)),
        ("/api/chats/artifact/open", format!(r#"{{"id":"{ID}"}}"#)),
        (
            "/api/chats/artifact/open",
            format!(r#"{{"id":"{ID}","path":"a.html\n"}}"#),
        ),
        (
            "/api/chats/artifact/open",
            format!(r#"{{"id":"{ID}","path":"a.html","agent":"x"}}"#),
        ),
        (
            "/api/chats/send",
            format!(r#"{{"id":"{ID}","text":"a","artifact":{{"id":"../x"}}}}"#),
        ),
        (
            "/api/chats/send",
            format!(r#"{{"id":"{ID}","text":"a","artifact":{{"id":"{ID}","choice":"a\nb"}}}}"#),
        ),
        (
            "/api/chats/send",
            format!(r#"{{"id":"{ID}","text":"a","artifact":{{"id":"{ID}","choice":""}}}}"#),
        ),
        ("/api/chats/send", format!(r#"{{"id":"{ID}","files":["{ID}","{ID}"]}}"#)),
        ("/api/chats/send-now", format!(r#"{{"id":"{ID}","queue_id":0}}"#)),
        (
            "/api/chats/send-now",
            format!(r#"{{"id":"{ID}","queue_id":1,"text":"x"}}"#),
        ),
        ("/api/chats/send-now", format!(r#"{{"id":"{upper}","queue_id":1}}"#)),
        ("/api/chats/rename", format!(r#"{{"id":"{ID}"}}"#)),
        ("/api/chats/rename", format!(r#"{{"id":"{ID}","title":""}}"#)),
        ("/api/chats/rename", format!(r#"{{"id":"{ID}","title":"   "}}"#)),
        ("/api/chats/rename", format!(r#"{{"id":"{ID}","title":"a\nb"}}"#)),
        ("/api/chats/rename", format!(r#"{{"id":"{ID}","title":"a\u202eb"}}"#)),
        ("/api/chats/rename", format!(r#"{{"id":"{ID}","title":"a\u200bb"}}"#)),
        ("/api/chats/rename", format!(r#"{{"id":"{ID}","title":"e\u0301"}}"#)),
        (
            "/api/chats/rename",
            format!(r#"{{"id":"{ID}","title":"{}"}}"#, "字".repeat(201)),
        ),
        ("/api/chats/rename", format!(r#"{{"id":"{ID}","title":1}}"#)),
        (
            "/api/chats/rename",
            format!(r#"{{"id":"{ID}","title":"a","title":"b"}}"#),
        ),
        (
            "/api/chats/rename",
            format!(r#"{{"id":"{ID}","title":"a","by":"agent"}}"#),
        ),
        ("/api/chats/rename", format!(r#"{{"id":"{upper}","title":"a"}}"#)),
        ("/api/chats/rename", format!(r#"{{"id":"../{ID}","title":"a"}}"#)),
        // 模型與 effort：至少一個；模型不能是別的選項，effort 只收固定的值
        ("/api/chats/model", format!(r#"{{"id":"{ID}"}}"#)),
        ("/api/chats/model", format!(r#"{{"id":"{ID}","model":""}}"#)),
        (
            "/api/chats/model",
            format!(r#"{{"id":"{ID}","model":"--dangerously-skip-permissions"}}"#),
        ),
        ("/api/chats/model", format!(r#"{{"id":"{ID}","model":"opus sonnet"}}"#)),
        ("/api/chats/model", format!(r#"{{"id":"{ID}","model":"opus\n"}}"#)),
        (
            "/api/chats/model",
            format!(r#"{{"id":"{ID}","model":"{}"}}"#, "a".repeat(65)),
        ),
        ("/api/chats/model", format!(r#"{{"id":"{ID}","effort":"High"}}"#)),
        ("/api/chats/model", format!(r#"{{"id":"{ID}","effort":"../max"}}"#)),
        ("/api/chats/model", format!(r#"{{"id":"{ID}","effort":""}}"#)),
        (
            "/api/chats/model",
            format!(r#"{{"id":"{ID}","model":"opus","model":"haiku"}}"#),
        ),
        (
            "/api/chats/model",
            format!(r#"{{"id":"{ID}","model":"opus","agent":"main"}}"#),
        ),
        ("/api/chats/model", format!(r#"{{"id":"../{ID}","model":"opus"}}"#)),
        (
            "/api/chats/start",
            r#"{"agent":"main","text":"hi","model":"--resume"}"#.into(),
        ),
        (
            "/api/chats/start",
            r#"{"agent":"main","text":"hi","effort":"ultra"}"#.into(),
        ),
        (
            "/api/chats/start",
            r#"{"agent":"main","task_id":1,"model":"opus"}"#.into(),
        ),
        (
            "/api/chats/permit",
            format!(r#"{{"id":"{ID}","request_id":"{ID}","allow":"true"}}"#),
        ),
        (
            "/api/chats/permit",
            format!(r#"{{"id":"{ID}","request_id":"{ID}","allow":true,"allow":false}}"#),
        ),
        ("/api/chats/permit", format!(r#"{{"id":"{ID}","allow":true}}"#)),
        // 排程：欄位齊全、只有定義的欄位、cron 與內容的規則、id 為正整數
        ("/api/schedules/save", SCHEDULE.replace("0 9 * * *", "0 9 * *")),
        ("/api/schedules/save", SCHEDULE.replace("0 9 * * *", "60 9 * * *")),
        ("/api/schedules/save", SCHEDULE.replace("0 9 * * *", "0 9 30 2 *")),
        (
            "/api/schedules/save",
            SCHEDULE.replace("0 9 * * *", "0 9 * * *\\n* * * * *"),
        ),
        ("/api/schedules/save", SCHEDULE.replace("hi", "  ")),
        ("/api/schedules/save", SCHEDULE.replace("hi", "a\\u202eb")),
        ("/api/schedules/save", SCHEDULE.replace("hi", &"a".repeat(8193))),
        ("/api/schedules/save", SCHEDULE.replace("daily", "a\\nb")),
        ("/api/schedules/save", SCHEDULE.replace("main", "../main")),
        ("/api/schedules/save", SCHEDULE.replace("true", "\"true\"")),
        (
            "/api/schedules/save",
            SCHEDULE.replace("true}", "true,\"catch_up\":false}"),
        ),
        (
            "/api/schedules/save",
            SCHEDULE.replace("true}", "true,\"by_agent\":true}"),
        ),
        (
            "/api/schedules/save",
            SCHEDULE.replace("true}", "true,\"state\":\"active\"}"),
        ),
        ("/api/schedules/save", SCHEDULE.replace("true}", "true,\"id\":0}")),
        ("/api/schedules/save", SCHEDULE.replace("true}", "true,\"id\":\"1\"}")),
        ("/api/schedules/save", r#"{"agent":"main"}"#.into()),
        ("/api/schedules/act", r#"{"id":1}"#.into()),
        ("/api/schedules/act", r#"{"id":-1,"action":"run"}"#.into()),
        ("/api/schedules/act", r#"{"id":1,"action":"Run"}"#.into()),
        ("/api/schedules/act", r#"{"id":1,"action":"approve"}"#.into()),
        (
            "/api/schedules/act",
            r#"{"id":1,"action":"run","action":"remove"}"#.into(),
        ),
        ("/api/schedules/act", r#"{"id":1,"action":"run","agent":"main"}"#.into()),
        // 移除檢討：Agent 的名稱與正整數的 id，沒有其他欄位
        ("/api/agents/lesson-remove", r#"{"name":"main"}"#.into()),
        ("/api/agents/lesson-remove", r#"{"name":"main","id":0}"#.into()),
        ("/api/agents/lesson-remove", r#"{"name":"../x","id":1}"#.into()),
        ("/api/agents/lesson-remove", r#"{"name":"main","id":1,"id":2}"#.into()),
        (
            "/api/agents/lesson-remove",
            r#"{"name":"main","id":1,"lesson":"x"}"#.into(),
        ),
        // 待確認：id 為不重複的正整數，只有定義的動作與欄位；`reopen` 必填
        ("/api/confirmations/act", r#"{"ids":[],"action":"agree"}"#.into()),
        ("/api/confirmations/act", r#"{"ids":[1,1],"action":"agree"}"#.into()),
        ("/api/confirmations/act", r#"{"ids":[0],"action":"agree"}"#.into()),
        ("/api/confirmations/act", r#"{"ids":["1"],"action":"agree"}"#.into()),
        ("/api/confirmations/act", r#"{"ids":[1],"action":"AGREE"}"#.into()),
        ("/api/confirmations/act", r#"{"ids":[1],"action":"withdraw"}"#.into()),
        (
            "/api/confirmations/act",
            r#"{"ids":[1],"action":"later","action":"agree"}"#.into(),
        ),
        (
            "/api/confirmations/act",
            r#"{"ids":[1],"action":"agree","via":"agent"}"#.into(),
        ),
        ("/api/confirmations/change", CHANGE.replace(",\"reopen\":false", "")),
        ("/api/confirmations/change", CHANGE.replace("false", "\"true\"")),
        (
            "/api/confirmations/change",
            CHANGE.replace("false", "false,\"reopen\":true"),
        ),
        (
            "/api/confirmations/change",
            CHANGE.replace("false", "false,\"agent\":\"../main\""),
        ),
        (
            "/api/confirmations/change",
            CHANGE.replace("false", "false,\"untrusted\":false"),
        ),
        ("/api/confirmations/change", CHANGE.replace("60", "a\\u202eb")),
        ("/api/confirmations/change", CHANGE.replace("60", " \\n ")),
        ("/api/confirmations/change", CHANGE.replace("60", &"a".repeat(2001))),
        (
            "/api/confirmations/change",
            CHANGE.replace("[{", "[{\"state\":\"open\","),
        ),
        ("/api/confirmations/change", r#"{"items":[],"reopen":false}"#.into()),
        // 留言審查：只收 id、送或不送、內容；送出要附看過的版本
        ("/api/reviews/decide", r#"{"id":0,"choice":"send"}"#.into()),
        ("/api/reviews/decide", r#"{"id":1,"choice":"SEND"}"#.into()),
        (
            "/api/reviews/decide",
            r#"{"id":1,"choice":"send","state":"queued"}"#.into(),
        ),
        (
            "/api/reviews/decide",
            r#"{"id":1,"choice":"drop","choice":"send"}"#.into(),
        ),
        ("/api/reviews/decide", r#"{"id":1,"text":"a\u202eb"}"#.into()),
        ("/api/reviews/submit", r#"{"items":[]}"#.into()),
        ("/api/reviews/submit", r#"{"items":[{"id":1}]}"#.into()),
        (
            "/api/reviews/submit",
            r#"{"items":[{"id":1,"updated_ms":5},{"id":1,"updated_ms":5}]}"#.into(),
        ),
        (
            "/api/reviews/submit",
            r#"{"items":[{"id":1,"updated_ms":5}],"all":true}"#.into(),
        ),
    ] {
        let r = send(h.addr, "POST", path, &l.post(), &body).await;
        assert!(
            matches!(r.status, 400 | 413),
            "{path} {}: {}",
            &body[..body.len().min(80)],
            r.body
        );
    }
    // GET 不行
    for path in [
        "/api/chats/start",
        "/api/schedules/save",
        "/api/schedules/act",
        "/api/confirmations/act",
        "/api/confirmations/change",
        "/api/reviews/decide",
        "/api/reviews/submit",
        "/api/agents/lesson-remove",
    ] {
        let r = send(h.addr, "GET", path, &l.get(), "").await;
        assert_ne!(r.status, 200, "{path}");
    }
    let r = send(h.addr, "POST", "/api/schedules", &l.post(), "{}").await;
    assert_ne!(r.status, 200);
    assert_eq!(h.core.ops().len(), n, "nothing reaches the core");
    let r = send(
        h.addr,
        "POST",
        "/api/chats/start",
        &l.post(),
        r#"{"agent":"main","text":"hi\nthere"}"#,
    )
    .await;
    assert_eq!((r.status, r.json()["id"].as_str()), (200, Some(ID)), "{}", r.body);
    assert_eq!(h.core.last()["op"], "chats.start");
    for (path, op, body) in [
        ("/api/schedules/save", "schedules.save", SCHEDULE.to_string()),
        (
            "/api/schedules/save",
            "schedules.save",
            SCHEDULE.replace("true}", "true,\"id\":7}"),
        ),
        (
            "/api/schedules/act",
            "schedules.act",
            r#"{"id":7,"action":"run"}"#.into(),
        ),
        (
            "/api/confirmations/act",
            "confirmations.act",
            r#"{"ids":[7,8],"action":"agree"}"#.into(),
        ),
        (
            "/api/agents/lesson-remove",
            "agents.lesson_remove",
            r#"{"name":"main","id":7}"#.into(),
        ),
        ("/api/confirmations/change", "confirmations.change", CHANGE.to_string()),
        (
            "/api/reviews/decide",
            "reviews.decide",
            r#"{"id":7,"choice":"send","text":"fix **this**\n"}"#.into(),
        ),
        (
            "/api/reviews/submit",
            "reviews.submit",
            r#"{"items":[{"id":7,"updated_ms":5}]}"#.into(),
        ),
        (
            "/api/confirmations/change",
            "confirmations.change",
            CHANGE.replace("false", "true,\"agent\":\"main\""),
        ),
        // 最多的 20 筆、每筆都是上限而且全部要跳脫，仍在 body 的上限內
        (
            "/api/confirmations/change",
            "confirmations.change",
            format!(
                r#"{{"items":[{}],"reopen":false}}"#,
                (1..=20)
                    .map(|i| format!(r#"{{"id":{i},"text":"{}"}}"#, "\\\"".repeat(2000)))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        ),
    ] {
        let r = send(h.addr, "POST", path, &l.post(), &body).await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        if op == "confirmations.change" {
            assert_eq!(r.json(), json!({"chat": ID}), "the page links to it");
        }
        assert_eq!(h.core.last()["op"], op);
        assert_eq!(
            h.core.last()["args"],
            serde_json::from_str::<serde_json::Value>(&body).unwrap()
        );
    }
    let r = send(
        h.addr,
        "POST",
        "/api/chats/start",
        &l.post(),
        &format!(r#"{{"agent":"main","task_id":3,"chat_id":"{ID}"}}"#),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    for (path, body, op) in [
        (
            "/api/chats/send",
            format!(r#"{{"id":"{ID}","text":"next"}}"#),
            "chats.send",
        ),
        ("/api/chats/stop", format!(r#"{{"id":"{ID}"}}"#), "chats.stop"),
        (
            "/api/chats/job-stop",
            format!(r#"{{"id":"{ID}","name":"web","pid":7,"start":9}}"#),
            "chats.job_stop",
        ),
        (
            "/api/chats/browser/hold",
            format!(r#"{{"id":"{ID}","hold":true}}"#),
            "chats.browser_hold",
        ),
        (
            "/api/chats/browser/go",
            format!(r#"{{"id":"{ID}","phone":true}}"#),
            "chats.browser_go",
        ),
        (
            "/api/chats/browser/elements",
            format!(r#"{{"id":"{ID}","site":true}}"#),
            "chats.browser_elements",
        ),
        (
            "/api/chats/browser/input",
            format!(r#"{{"id":"{ID}","tab":"{TAB}","events":[{{"type":"text","text":"a\nb"}}]}}"#),
            "chats.browser_input",
        ),
        (
            "/api/chats/resume_now",
            format!(r#"{{"id":"{ID}"}}"#),
            "chats.resume_now",
        ),
        (
            "/api/chats/resume_cancel",
            format!(r#"{{"id":"{ID}"}}"#),
            "chats.resume_cancel",
        ),
        (
            "/api/chats/unsend",
            format!(r#"{{"id":"{ID}","work":7}}"#),
            "chats.unsend",
        ),
        (
            "/api/hosts/servers/stop",
            format!(r#"{{"id":"{}"}}"#, "0a".repeat(16)),
            "hosts.server_stop",
        ),
        (
            "/api/hosts/egress",
            r#"{"host":"vm","value":"a.example.com","allow":true}"#.into(),
            "hosts.egress",
        ),
        ("/api/chats/close", format!(r#"{{"id":"{ID}"}}"#), "chats.close"),
        ("/api/chats/reopen", format!(r#"{{"id":"{ID}"}}"#), "chats.reopen"),
        (
            "/api/chats/rename",
            format!(r#"{{"id":"{ID}","title":"匯出 CSV"}}"#),
            "chats.rename",
        ),
        (
            "/api/chats/model",
            format!(r#"{{"id":"{ID}","model":"sonnet","effort":null}}"#),
            "chats.model",
        ),
        (
            "/api/chats/start",
            r#"{"agent":"main","text":"hi","model":"opus","effort":"high"}"#.into(),
            "chats.start",
        ),
        (
            "/api/chats/permit",
            format!(r#"{{"id":"{ID}","request_id":"{ID}","allow":false}}"#),
            "chats.permit",
        ),
    ] {
        let r = send(h.addr, "POST", path, &l.post(), &body).await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        assert_eq!(h.core.last()["op"], op);
    }
}

/// SSH 登入：body 的繞過案例不到 core；回應以固定結構轉送 (core 多給的欄位，例如私鑰，502)
#[tokio::test]
async fn ssh_logins_are_strict() {
    const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILZ4FXtKVw/c4NjSRemdcUTpaIT+xe0ITOYSmHpG9lg5";
    let extra = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let e = extra.clone();
    let h = start_with(Arc::new(move |req: &Value| {
        let mut key = json!({"name": "prod", "destinations": ["deploy@prod.example.com:22"],
            "fingerprint": "SHA256:x", "authorized_key": "restrict,pty ssh-ed25519 AAAA uran-prod",
            "host_fingerprints": ["SHA256:x"]});
        if e.load(std::sync::atomic::Ordering::SeqCst) {
            key["private_key"] = json!("private-key-material");
        }
        let r = match req["op"].as_str()? {
            "ssh.scan" => json!({"host_key": KEY, "fingerprint": "SHA256:x", "gitlab": false}),
            "ssh.add" => json!({"key": key, "start": true}),
            "ssh.edit" => json!({"key": key, "start": true, "problems": ["load"]}),
            "ssh.remove" => json!({}),
            _ => return default_answer()(req),
        };
        reply_ok(req, r)
    }))
    .await;
    let l = login(h.addr).await;
    let add = |k: &str, v: Value| {
        let mut a = json!({"name": "prod", "environment": "default", "user": "deploy",
            "host": "prod.example.com:22", "host_key": KEY});
        a[k] = v;
        a.to_string()
    };
    let n = h.core.ops().len();
    let edit = "/api/environments/ssh/edit";
    let edited = |k: &str, v: Value| {
        let mut a = json!({"name": "prod", "new_name": "web", "login": null, "new_key": {"paste": "pasted-material"}});
        a[k] = v;
        a.to_string()
    };
    let (scan, added, remove) = (
        "/api/environments/ssh/scan",
        "/api/environments/ssh/add",
        "/api/environments/ssh/remove",
    );
    for (path, body) in [
        (scan, r#"{"host":"127.0.0.1:22"}"#.to_string()),
        (scan, r#"{"host":"localhost:22"}"#.into()),
        (scan, r#"{"host":"169.254.169.254:80"}"#.into()),
        (scan, r#"{"host":"10.231.0.10:22"}"#.into()),
        (scan, r#"{"host":"Prod.example.com:22"}"#.into()),
        (scan, r#"{"host":"prod.example.com"}"#.into()),
        (scan, r#"{"host":"-oProxyCommand=x:22"}"#.into()),
        (scan, r#"{"host":"a.example:22","host":"b.example:22"}"#.into()),
        (scan, r#"{"host":["a.example:22"]}"#.into()),
        (added, add("name", json!("../github"))),
        (added, add("environment", json!("Default"))),
        (added, add("user", json!("*"))),
        (added, add("user", json!("a,b"))),
        (added, add("host", json!("*.example.com:22"))),
        (added, add("host_key", json!(format!("{KEY}\n* {KEY}")))),
        (added, add("host_key", json!(format!("@cert-authority {KEY}")))),
        (added, add("private_key", json!("x"))),
        (edit, edited("new_name", json!("../github"))),
        (edit, edited("environment", json!("other"))),
        (edit, edited("login", json!({"user": "root", "host": "a.example:22"}))),
        (
            edit,
            edited(
                "login",
                json!({"user": "root", "host": "localhost:22", "host_key": KEY}),
            ),
        ),
        (edit, edited("new_key", json!({"paste": "pasted-material\u{0}"}))),
        (edit, edited("new_key", json!({"paste": 12345678}))),
        (edit, edited("private_key", json!("x"))),
        (remove, r#"{"name":"../github"}"#.into()),
        (remove, r#"{"name":"prod","force":true}"#.into()),
        (remove, "{}".into()),
    ] {
        let r = send(h.addr, "POST", path, &l.post(), &body).await;
        assert_eq!(r.status, 400, "{path} {body}: {}", r.body);
        assert!(
            !r.body.contains("pasted-material") && !r.body.contains("12345678"),
            "{}",
            r.body
        );
    }
    assert_eq!(h.core.ops().len(), n, "nothing reaches the core");
    let r = send(h.addr, "POST", edit, &l.post(), &edited("name", json!("prod"))).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(!r.body.contains("pasted-material"));
    assert_eq!(h.core.last()["op"], "ssh.edit");
    let r = send(h.addr, "POST", scan, &l.post(), r#"{"host":"prod.example.com:22"}"#).await;
    assert_eq!(
        (r.status, r.json()["host_key"].as_str()),
        (200, Some(KEY)),
        "{}",
        r.body
    );
    let r = send(h.addr, "POST", added, &l.post(), &add("name", json!("prod"))).await;
    assert_eq!((r.status, r.json()["start"].as_bool()), (200, Some(true)), "{}", r.body);
    let r = send(h.addr, "POST", remove, &l.post(), r#"{"name":"prod"}"#).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(h.core.last()["op"], "ssh.remove");
    extra.store(true, std::sync::atomic::Ordering::SeqCst);
    let r = send(h.addr, "POST", added, &l.post(), &add("name", json!("prod"))).await;
    assert_eq!(r.status, 502, "{}", r.body);
    assert!(!r.body.contains("private-key-material"));
}

/// MCP Server：body 的繞過案例不到 core，錯誤指出是哪一欄；沒有 CSRF 時拒絕
#[tokio::test]
async fn mcp_servers_are_strict() {
    let h = start_with(Arc::new(|req: &Value| match req["op"].as_str()? {
        "mcp.add" | "mcp.remove" => reply_ok(req, json!({})),
        _ => default_answer()(req),
    }))
    .await;
    let l = login(h.addr).await;
    let (add, remove) = ("/api/environments/mcp/add", "/api/environments/mcp/remove");
    let with = |k: &str, v: Value| {
        let mut a =
            json!({"environment": "default", "name": "sentry", "url": "https://mcp.example.com/mcp", "secret": null});
        a[k] = v;
        a.to_string()
    };
    let n = h.core.ops().len();
    for (body, field) in [
        (with("name", json!("uran")), "name"),
        (with("name", json!("a__b")), "name"),
        (with("url", json!("http://mcp.example.com/")), "url"),
        (with("url", json!("https://127.0.0.1:8443/")), "url"),
        (with("url", json!("https://a.example.com@evil.example.net/")), "url"),
        (with("url", json!("https://mcp.example.com/${ANTHROPIC_API_KEY}")), "url"),
        (with("secret", json!("CLAUDE_CODE_OAUTH_TOKEN")), ""),
        (with("environment", json!("../default")), ""),
        (with("command", json!("sh")), ""),
        (
            r#"{"environment":"default","name":"a","url":"https://a.example.com/","url":"https://b.example.com/","secret":null}"#
                .to_string(),
            "",
        ),
    ] {
        let r = send(h.addr, "POST", add, &l.post(), &body).await;
        assert_eq!(r.status, 400, "{body}: {}", r.body);
        assert!(r.body.contains(field) && !r.body.contains("evil"), "{body}: {}", r.body);
    }
    let r = send(h.addr, "POST", add, &l.get(), &with("name", json!("sentry"))).await;
    assert_eq!(r.status, 403, "no CSRF token");
    assert_eq!(h.core.ops().len(), n, "nothing reaches the core");
    let r = send(h.addr, "POST", add, &l.post(), &with("secret", json!("SENTRY_TOKEN"))).await;
    assert_eq!((r.status, h.core.last()["op"].as_str()), (200, Some("mcp.add")));
    let body = r#"{"environment":"default","name":"sentry"}"#;
    let r = send(h.addr, "POST", remove, &l.post(), body).await;
    assert_eq!((r.status, h.core.last()["op"].as_str()), (200, Some("mcp.remove")));
}

/// 給 agent 的 secret：body 的繞過案例不到 core，錯誤不含值；沒有登入、沒有 CSRF 時拒絕；core 多給值時 502
#[tokio::test]
async fn env_secrets_are_strict_and_never_echoed() {
    const VALUE: &str = "sntrys-0123456789";
    let h = start_with(Arc::new(|req: &Value| match req["op"].as_str()? {
        "env_secrets.set" | "env_secrets.unset" => reply_ok(req, json!({})),
        "environments.list" => reply_ok(
            req,
            json!([{"name": "default", "secrets": [{"name": "A", "about": "", "ready": true, "value": VALUE}]}]),
        ),
        _ => default_answer()(req),
    }))
    .await;
    let l = login(h.addr).await;
    let (set, unset) = ("/api/environments/secrets/set", "/api/environments/secrets/unset");
    let with = |k: &str, v: Value| {
        let mut a = json!({"environment": "default", "name": "SENTRY_TOKEN", "about": "查 Sentry", "value": VALUE, "create": true});
        a[k] = v;
        a.to_string()
    };
    let n = h.core.ops().len();
    for body in [
        with("name", json!("LD_PRELOAD")),
        with("name", json!("https_proxy")),
        with("name", json!("A/../../github")),
        with("environment", json!("../default")),
        with("value", json!("sntrys-01 23456789")),
        with("value", json!("sntrys-0123456789\n")),
        with("value", json!([VALUE])),
        with("value", json!({"x": VALUE})),
        with("about", json!("a\u{202e}b")),
        with("yes", json!(true)),
        format!(r#"{{"environment":"default","name":"A","name":"B","about":"","value":"{VALUE}","create":true}}"#),
    ] {
        let r = send(h.addr, "POST", set, &l.post(), &body).await;
        assert_eq!(r.status, 400, "{body}: {}", r.body);
        assert!(
            !r.body.contains("0123456789") && !r.body.contains("23456789"),
            "{}",
            r.body
        );
    }
    let r = send(h.addr, "POST", set, &l.post(), &with("name", json!("PATH"))).await;
    assert!(r.body.contains("this name is used by the system"), "{}", r.body);
    let r = send(
        h.addr,
        "POST",
        unset,
        &l.post(),
        r#"{"environment":"default","name":"../github"}"#,
    )
    .await;
    assert_eq!(r.status, 400);
    let r = send(h.addr, "POST", set, &l.get(), &with("create", json!(true))).await;
    assert_eq!(r.status, 403, "no CSRF token");
    assert_eq!(h.core.ops().len(), n, "nothing reaches the core");
    // 最長的值與說明放得下
    let long = with("value", json!("\"".repeat(4095)));
    assert_eq!(send(h.addr, "POST", set, &l.post(), &long).await.status, 200);
    let r = send(h.addr, "POST", set, &l.post(), &with("create", json!(false))).await;
    assert_eq!((r.status, r.body.contains(VALUE)), (200, false), "{}", r.body);
    assert_eq!(h.core.last()["args"]["value"], VALUE);
    let r = send(
        h.addr,
        "POST",
        unset,
        &l.post(),
        r#"{"environment":"default","name":"SENTRY_TOKEN"}"#,
    )
    .await;
    assert_eq!(
        (r.status, h.core.last()["op"].as_str()),
        (200, Some("env_secrets.unset"))
    );
    let r = send(h.addr, "GET", "/api/environments", &l.get(), "").await;
    assert_eq!((r.status, r.body.contains(VALUE)), (502, false), "{}", r.body);
}

/// 給 agent 的機密檔案：繞過案例不到 core，錯誤不含內容；沒有登入、沒有 CSRF 時拒絕；core 多給內容時 502
#[tokio::test]
async fn env_secret_files_are_strict_and_never_echoed() {
    const DATA: &str = "c2VjcmV0LTAxMjM0NTY3ODk=";
    let h = start_with(Arc::new(|req: &Value| match req["op"].as_str()? {
        "env_secret_files.set" | "env_secret_files.unset" => reply_ok(req, json!({})),
        "env_secret_files.inspect" => {
            let mut keys = json!({"keys": [{"key": "A", "default": true, "masked": true, "short": false}],
                "always": 0, "binary": false, "ssh_key": false, "connector": false});
            if req["args"]["data"] == "AAAA" {
                keys["keys"][0]["value"] = json!(DATA);
            }
            reply_ok(req, keys)
        }
        _ => default_answer()(req),
    }))
    .await;
    let l = login(h.addr).await;
    let at = |what: &str| format!("/api/environments/secret-files/{what}");
    let (set, unset, inspect) = (at("set"), at("unset"), at("inspect"));
    let with = |k: &str, v: Value| {
        let mut a = json!({"environment": "default", "name": "app.env", "about": "for the API", "data": DATA,
            "mask": [], "plain": [], "create": true});
        a[k] = v;
        a.to_string()
    };
    let look = |name: Value, data: Value| json!({"environment": "default", "name": name, "data": data}).to_string();
    let n = h.core.ops().len();
    for body in [
        look(json!("../github"), Value::Null),
        look(json!(".mask.json"), Value::Null),
        json!({"data": DATA}).to_string(),
        json!({"environment": "../default", "name": null, "data": DATA}).to_string(),
        json!({"environment": "default", "data": DATA}).to_string(),
    ] {
        let r = send(h.addr, "POST", &inspect, &l.post(), &body).await;
        assert_eq!(
            (r.status, r.body.contains("c2Vjcm")),
            (400, false),
            "{body}: {}",
            r.body
        );
    }
    for body in [
        with("name", json!("../app.env")),
        with("name", json!(".mask.json")),
        with("name", json!("%2e%2e%2fapp.env")),
        with("name", json!("a\\b")),
        with("name", json!("ａpp.env")),
        with("environment", json!("../default")),
        with("data", json!("secret-0123456789")),
        with("data", json!([DATA])),
        with("data", json!("A".repeat(87_388))),
        with("mask", json!(["a\u{202e}b"])),
        with("mask", json!("A")),
        with("about", json!("a\nb")),
        with("path", json!("/etc/passwd")),
        format!(
            r#"{{"environment":"default","name":"a","name":"../b","about":"","data":"{DATA}","mask":[],"plain":[],"create":true}}"#
        ),
    ] {
        let r = send(h.addr, "POST", &set, &l.post(), &body).await;
        assert_eq!(r.status, 400, "{}", r.body);
        assert!(
            !r.body.contains("c2Vjcm") && !r.body.contains("0123456789"),
            "{}",
            r.body
        );
    }
    let r = send(h.addr, "POST", &set, &l.post(), &with("name", json!(".env"))).await;
    assert!(r.body.contains(r#""field":"name""#), "{}", r.body);
    let gone = r#"{"environment":"default","name":"../github"}"#;
    assert_eq!(send(h.addr, "POST", &unset, &l.post(), gone).await.status, 400);
    for (path, body) in [
        (&set, with("create", json!(true))),
        (&inspect, look(Value::Null, json!(DATA))),
    ] {
        assert_eq!(
            send(h.addr, "POST", path, &l.get(), &body).await.status,
            403,
            "no CSRF token"
        );
    }
    assert_eq!(h.core.ops().len(), n, "nothing reaches the core");

    // 最大的檔案放得下
    let big = with("data", json!("A".repeat(87_380)));
    assert_eq!(send(h.addr, "POST", &set, &l.post(), &big).await.status, 200);
    let gone = r#"{"environment":"default","name":"app.env"}"#;
    assert_eq!(send(h.addr, "POST", &unset, &l.post(), gone).await.status, 200);
    assert_eq!(h.core.last()["op"], "env_secret_files.unset");
    let r = send(
        h.addr,
        "POST",
        &inspect,
        &l.post(),
        &look(json!("app.env"), json!(DATA)),
    )
    .await;
    assert_eq!((r.status, r.body.contains(r#""key":"A""#)), (200, true), "{}", r.body);
    let r = send(h.addr, "POST", &inspect, &l.post(), &look(Value::Null, json!("AAAA"))).await;
    assert_eq!((r.status, r.body.contains(DATA)), (502, false), "{}", r.body);
}

/// 私有 registry、repo 登記的刪除、設定遷移：body 的繞過案例 (大小寫、路徑穿越、未知欄位、重複的 key、型別混淆、
/// 隱藏字元、私鑰) 不到 core；憑證不出現在回應；清單以固定結構轉送 (core 多給的欄位 502)
#[tokio::test]
async fn settings_upkeep_is_strict() {
    const CRED: &str = "registry-token-12345";
    let extra = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let e = extra.clone();
    let h = start_with(Arc::new(move |req: &Value| {
        let mut row = json!({"ecosystem": "npm", "position": 1, "name": "corp", "url": "https://npm.corp.example/",
            "auth": "bearer", "secret": "registry-corp", "credential_set": true, "ca": false, "allow_http": false,
            "default": false});
        if e.load(std::sync::atomic::Ordering::SeqCst) {
            row["credential"] = json!(CRED);
        }
        let r = match req["op"].as_str()? {
            "upstreams.list" => json!([row]),
            "migrations.list" => json!([{"id": 2026120101, "name": "gitlab_single_scope", "reason": "r"}]),
            "upstreams.add"
            | "upstreams.remove"
            | "upstreams.order"
            | "upstreams.redirect"
            | "upstreams.credential"
            | "repos.remove"
            | "mirrors.delete"
            | "cleanup.run" => json!({}),
            "migrations.apply" => json!({"restart": true}),
            _ => return default_answer()(req),
        };
        reply_ok(req, r)
    }))
    .await;
    let l = login(h.addr).await;
    let r = send(h.addr, "GET", "/api/settings/upstreams", &l.get(), "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()[0]["secret"], "registry-corp");
    let r = send(h.addr, "GET", "/api/settings/migrations", &l.get(), "").await;
    assert_eq!(r.json()[0]["name"], "gitlab_single_scope", "{}", r.body);
    extra.store(true, std::sync::atomic::Ordering::SeqCst);
    let r = send(h.addr, "GET", "/api/settings/upstreams", &l.get(), "").await;
    assert_eq!(r.status, 502, "extra field from core: {}", r.body);
    assert!(!r.body.contains(CRED));
    for path in ["/api/settings/upstreams?x=1", "/api/settings/migrations?name=a"] {
        let r = send(h.addr, "GET", path, &l.get(), "").await;
        assert_eq!(r.status, 400, "{path}: {}", r.body);
    }
    let n = h.core.ops().len();
    let pem = "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";
    let key = format!("{pem}-----BEGIN PRIVATE KEY-----\nx\n-----END PRIVATE KEY-----\n");
    for (path, body) in [
        (
            "/api/settings/upstreams",
            r#"{"ecosystem":"pypi","name":"corp","url":"https://x/","auth":"none"}"#.to_string(),
        ),
        (
            "/api/settings/upstreams",
            r#"{"ecosystem":"npm","name":"Corp","url":"https://x/","auth":"none"}"#.into(),
        ),
        (
            "/api/settings/upstreams",
            r#"{"ecosystem":"npm","name":"../corp","url":"https://x/","auth":"none"}"#.into(),
        ),
        (
            "/api/settings/upstreams",
            r#"{"ecosystem":"npm","name":"corp","url":"https://x/ y","auth":"none"}"#.into(),
        ),
        (
            "/api/settings/upstreams",
            "{\"ecosystem\":\"npm\",\"name\":\"corp\",\"url\":\"https://x/\\u202e\",\"auth\":\"none\"}".into(),
        ),
        (
            "/api/settings/upstreams",
            r#"{"ecosystem":"npm","name":"corp","url":"https://x/","auth":"Bearer"}"#.into(),
        ),
        (
            "/api/settings/upstreams",
            r#"{"ecosystem":"npm","name":"corp","url":"https://x/","auth":"none","allow_http":1}"#.into(),
        ),
        (
            "/api/settings/upstreams",
            r#"{"ecosystem":"npm","name":"corp","name":"x","url":"https://x/","auth":"none"}"#.into(),
        ),
        (
            "/api/settings/upstreams",
            r#"{"ecosystem":"npm","name":"corp","url":"https://x/","auth":"none","secret":"github"}"#.into(),
        ),
        (
            "/api/settings/upstreams",
            format!(r#"{{"ecosystem":"npm","name":"corp","url":"https://x/","auth":"bearer","credential":" {CRED}"}}"#),
        ),
        (
            "/api/settings/upstreams",
            format!(
                r#"{{"ecosystem":"npm","name":"corp","url":"https://x/","auth":"none","ca":{}}}"#,
                serde_json::to_string(&key).unwrap()
            ),
        ),
        (
            "/api/settings/upstreams",
            format!(
                r#"{{"ecosystem":"npm","name":"corp","url":"https://x/","auth":"none","ca":"{}"}}"#,
                "a".repeat(64 * 1024 + 1)
            ),
        ),
        ("/api/settings/upstreams/remove", r#"{"ecosystem":"npm"}"#.into()),
        (
            "/api/settings/upstreams/remove",
            r#"{"ecosystem":"npm","name":"PUBLIC"}"#.into(),
        ),
        (
            "/api/settings/upstreams/order",
            r#"{"ecosystem":"npm","names":["a","a"]}"#.into(),
        ),
        (
            "/api/settings/upstreams/order",
            r#"{"ecosystem":"npm","names":[]}"#.into(),
        ),
        (
            "/api/settings/upstreams/order",
            r#"{"ecosystem":"npm","names":"a"}"#.into(),
        ),
        (
            "/api/settings/upstreams",
            r#"{"ecosystem":"npm","name":"corp","url":"https://x/","auth":"none","public_redirect":"follow"}"#.into(),
        ),
        (
            "/api/settings/upstreams/redirect",
            r#"{"ecosystem":"npm","name":"corp"}"#.into(),
        ),
        (
            "/api/settings/upstreams/redirect",
            r#"{"ecosystem":"npm","name":"corp","public_redirect":"Next"}"#.into(),
        ),
        (
            "/api/settings/upstreams/redirect",
            r#"{"ecosystem":"npm","name":"corp","public_redirect":"deny","public_redirect":"next"}"#.into(),
        ),
        (
            "/api/settings/upstreams/redirect",
            r#"{"ecosystem":"npm","name":"corp","public_redirect":"next","loosening":false}"#.into(),
        ),
        ("/api/settings/upstreams/credential", r#"{"name":"corp"}"#.into()),
        (
            "/api/settings/upstreams/credential",
            format!(r#"{{"name":"../corp","url":"https://x/","credential":"{CRED}"}}"#),
        ),
        (
            "/api/settings/upstreams/credential",
            format!(r#"{{"name":"corp","url":"https://x/","credential":"{CRED}\nx"}}"#),
        ),
        (
            "/api/settings/upstreams/credential",
            format!(r#"{{"name":"corp","url":"https://x/","credential":"{CRED}","secret":"gitlab-bot-token"}}"#),
        ),
        ("/api/cleanup/run", "{}".into()),
        ("/api/cleanup/run", r#"{"item":"/"}"#.into()),
        ("/api/cleanup/run", r#"{"item":"tmp","days":0}"#.into()),
        ("/api/mirrors/delete", r#"{"project_id":0}"#.into()),
        ("/api/mirrors/delete", r#"{"project_id":"7"}"#.into()),
        ("/api/mirrors/delete", r#"{"project_id":-7}"#.into()),
        ("/api/mirrors/delete", r#"{"project_id":7,"force":true}"#.into()),
        ("/api/mirrors/delete", r#"{}"#.into()),
        ("/api/repos/remove", r#"{"agent":"main","path":""}"#.into()),
        ("/api/repos/remove", r#"{"agent":"Main","path":"a"}"#.into()),
        ("/api/repos/remove", "{\"agent\":\"main\",\"path\":\"a\\u0000\"}".into()),
        (
            "/api/repos/remove",
            "{\"agent\":\"main\",\"path\":\"a\\u200bb\"}".into(),
        ),
        (
            "/api/repos/remove",
            format!(r#"{{"agent":"main","path":"{}"}}"#, "a".repeat(1025)),
        ),
        (
            "/api/repos/remove",
            r#"{"agent":"main","path":"a","files":true}"#.into(),
        ),
        (
            "/api/settings/migrations/apply",
            r#"{"name":"Gitlab_single_scope"}"#.into(),
        ),
        ("/api/settings/migrations/apply", r#"{"name":"a","yes":true}"#.into()),
        ("/api/settings/migrations/apply", r#"{"id":2026120101}"#.into()),
    ] {
        let r = send(h.addr, "POST", path, &l.post(), &body).await;
        assert!(
            matches!(r.status, 400 | 413),
            "{path} {}: {}",
            &body[..body.len().min(80)],
            r.body
        );
        assert!(!r.body.contains(CRED), "{path}: {}", r.body);
    }
    assert_eq!(h.core.ops().len(), n, "nothing reaches the core");
    let ca = serde_json::to_string(pem).unwrap();
    for (path, body, op) in [
        (
            "/api/settings/upstreams",
            format!(
                r#"{{"ecosystem":"npm","name":"corp","url":"https://npm.corp.example/","auth":"bearer","credential":"{CRED}","ca":{ca}}}"#
            ),
            "upstreams.add",
        ),
        (
            "/api/settings/upstreams/remove",
            r#"{"ecosystem":"npm","name":"public"}"#.into(),
            "upstreams.remove",
        ),
        (
            "/api/settings/upstreams/order",
            r#"{"ecosystem":"nuget","names":["public","corp"]}"#.into(),
            "upstreams.order",
        ),
        (
            "/api/settings/upstreams/redirect",
            r#"{"ecosystem":"npm","name":"corp","public_redirect":"next"}"#.into(),
            "upstreams.redirect",
        ),
        (
            "/api/settings/upstreams/credential",
            // 最長的憑證也放得下
            format!(
                r#"{{"name":"corp","url":"https://x/","credential":"{CRED}{}"}}"#,
                "a".repeat(4095 - CRED.len())
            ),
            "upstreams.credential",
        ),
        (
            "/api/repos/remove",
            r#"{"agent":"main","path":"gitlab/g/p/1/repo"}"#.into(),
            "repos.remove",
        ),
        (
            "/api/settings/migrations/apply",
            r#"{"name":"gitlab_single_scope"}"#.into(),
            "migrations.apply",
        ),
    ] {
        let r = send(h.addr, "POST", path, &l.post(), &body).await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        assert!(!r.body.contains(CRED));
        assert_eq!(h.core.last()["op"], op);
    }
}

/// 權限規則：沒有登入、跨站、未知欄位、重複、控制字元、不認得的模式、漏填模式都不到 core；清單以固定結構轉送
#[tokio::test]
async fn permission_rules_are_strict() {
    let h = start_with(Arc::new(move |req: &Value| match req["op"].as_str()? {
        "permissions.list" => reply_ok(
            req,
            json!([{"name": "Bash(sh)", "kind": "shell", "mode": "ask", "default": "ask"}]),
        ),
        "permissions.set" => reply_ok(req, json!({})),
        _ => default_answer()(req),
    }))
    .await;
    const PATH: &str = "/api/settings/permissions";
    let good = r#"{"names":["Bash(sh)","package"],"mode":"notify"}"#;
    let l = login(h.addr).await;
    let r = send(h.addr, "GET", PATH, &l.get(), "").await;
    assert_eq!((r.status, &r.json()[0]["kind"]), (200, &json!("shell")), "{}", r.body);
    let n = h.core.ops().len();
    for method in ["GET", "POST"] {
        let r = send(
            h.addr,
            method,
            PATH,
            &write_headers(),
            if method == "GET" { "" } else { good },
        )
        .await;
        assert!(matches!(r.status, 401 | 403), "{method}: {}", r.status);
    }
    // 只有讀取用的 header (沒有 Origin)：不能寫
    let r = send(h.addr, "POST", PATH, &l.get(), good).await;
    assert!(r.status >= 400, "{}", r.status);
    for bad in [
        r#"{"names":["Bash(sh)"]}"#,
        r#"{"names":[],"mode":"ask"}"#,
        r#"{"names":["a","a"],"mode":"ask"}"#,
        r#"{"names":["a\u0000"],"mode":"ask"}"#,
        r#"{"names":["a"],"mode":"allow"}"#,
        r#"{"names":["a"],"mode":"ask","mode":"silent"}"#,
        r#"{"names":["a"],"mode":"ask","loosening":false}"#,
    ] {
        let r = send(h.addr, "POST", PATH, &l.post(), bad).await;
        assert_eq!(r.status, 400, "{bad}: {}", r.body);
    }
    assert_eq!(h.core.ops().len(), n, "nothing reaches the core");
    let r = send(h.addr, "POST", PATH, &l.post(), good).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(h.core.last()["op"], "permissions.set");
}

/// 掃描規則：沒有登入、只讀的 header、未知欄位、漏填、看不見的字元、不認得的處置都不到 core；清單與試一段文字以固定結構轉送
#[tokio::test]
async fn scan_rules_are_strict() {
    const RULE: &str = r#"{"name":"my email","pattern":"me@example.com","regex":false,"action":"block","agents":[],"except":[],"tools":null,"results":false,"paused":false}"#;
    let h = start_with(Arc::new(move |req: &Value| match req["op"].as_str()? {
        "tool_scan.list" => reply_ok(req, json!([serde_json::from_str::<Value>(RULE).unwrap()])),
        "tool_scan.save" | "tool_scan.remove" | "tool_scan.release" => reply_ok(req, json!({})),
        "tool_scan.try" => reply_ok(req, json!({"hits": [[0, 3]]})),
        _ => default_answer()(req),
    }))
    .await;
    const PATH: &str = "/api/settings/tool-scan";
    let at = |p: &str| format!("{PATH}/{p}");
    let l = login(h.addr).await;
    let r = send(h.addr, "GET", PATH, &l.get(), "").await;
    assert_eq!((r.status, &r.json()[0]["action"]), (200, &json!("block")), "{}", r.body);
    let save = format!(r#"{{"old":null,"rule":{RULE}}}"#);
    let try_it = r#"{"pattern":"abcd","regex":false,"except":[],"text":"abcd"}"#;
    let good = [
        ("save", save.as_str()),
        ("remove", r#"{"name":"my email"}"#),
        ("release", r#"{"chat":"00000000-0000-4000-8000-000000000001"}"#),
        ("try", try_it),
    ];
    let n = h.core.ops().len();
    assert!(matches!(
        send(h.addr, "GET", PATH, &write_headers(), "").await.status,
        401 | 403
    ));
    for (p, body) in good {
        let r = send(h.addr, "POST", &at(p), &write_headers(), body).await;
        assert!(matches!(r.status, 401 | 403), "{p}: {}", r.status);
        assert!(send(h.addr, "POST", &at(p), &l.get(), body).await.status >= 400, "{p}");
        assert!(send(h.addr, "GET", &at(p), &l.get(), "").await.status >= 400, "{p}");
    }
    let rule = |a: &str, b: &str| {
        assert!(save.contains(a), "{a}");
        save.replace(a, b)
    };
    for bad in [
        rule(r#""action":"block""#, r#""action":"allow""#),
        rule(r#""action":"block""#, r#""action":"block","action":"notify""#),
        rule(r#""paused":false"#, r#""paused":false,"loosening":false"#),
        rule(r#""regex":false,"#, ""),
        rule(r#""results":false,"#, ""),
        rule(r#""results":false"#, r#""results":null"#),
        rule(r#""tools":null"#, r#""tools":["all"]"#),
        rule("my email", r"my\u0000email"),
        rule("my email", r"my\u200bemail"),
        rule("my email", ""),
        rule(r#""agents":[]"#, r#""agents":["a","a"]"#),
        rule("me@example.com", &"x".repeat(501)),
    ] {
        let r = send(h.addr, "POST", &at("save"), &l.post(), &bad).await;
        assert_eq!(r.status, 400, "{bad}: {}", r.body);
    }
    assert_eq!(h.core.ops().len(), n, "nothing reaches the core");
    for (p, body) in good {
        let r = send(h.addr, "POST", &at(p), &l.post(), body).await;
        assert_eq!(r.status, 200, "{p}: {}", r.body);
        assert_eq!(h.core.last()["op"], format!("tool_scan.{p}"));
    }
}

/// GitLab 頁：選填的查詢參數空著時不送、不合格的在 titania 拒絕 (不送到 core)；更新的 body 以 proto 嚴格解析
#[tokio::test]
async fn gitlab_routes_check_queries_and_bodies() {
    let h = start().await;
    let l = login(h.addr).await;
    let r = send(
        h.addr,
        "GET",
        "/api/gitlab/list?kind=issue&state=closed&project=&q=fix%20login&labels=bug,workflow%3A%3Areview&author=&assignee=&reviewer=&milestone=&draft=&target=&updated=&sort=&page=2",
        &l.get(),
        "",
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let last = h.core.last();
    assert_eq!(
        (last["op"].as_str(), &last["args"]),
        (
            Some("gitlab.list"),
            &json!({"kind": "issue", "state": "closed", "q": "fix login", "labels": ["bug", "workflow::review"], "page": 2})
        )
    );
    let r = send(
        h.addr,
        "GET",
        "/api/gitlab/list?kind=mr&state=&project=&q=&labels=&author=&assignee=bob&reviewer=carol&milestone=v1%20%26%20v2&draft=false&target=release%2F1&updated=7d&sort=created_asc&page=",
        &l.get(),
        "",
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        h.core.last()["args"],
        json!({"kind": "mr", "assignee": "bob", "reviewer": "carol", "milestone": "v1 & v2", "draft": false,
            "target": "release/1", "updated": "7d", "sort": "created_asc"})
    );
    let r = send(
        h.addr,
        "GET",
        "/api/gitlab/item?kind=mr&project=7&iid=3&section=labels&page=&q=ui",
        &l.get(),
        "",
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        h.core.last()["args"],
        json!({"kind": "mr", "project": 7, "iid": 3, "section": "labels", "q": "ui"})
    );
    // uran 分頁含開這個 MR 的對話 (merge 前的待確認提醒)
    let r = send(
        h.addr,
        "GET",
        "/api/gitlab/item?kind=mr&project=7&iid=3&section=uran&page=&q=",
        &l.get(),
        "",
    )
    .await;
    assert_eq!(
        (r.status, r.json()["chats"].as_array().map(Vec::len)),
        (200, Some(1)),
        "{}",
        r.body
    );
    let get = l.get();
    let r = send(
        h.addr,
        "GET",
        "/api/gitlab/milestones?project=7&q=v1%20%26%20x",
        &get,
        "",
    )
    .await;
    assert_eq!(
        (r.status, r.json()["items"][0]["id"].clone()),
        (200, json!(501)),
        "{}",
        r.body
    );
    assert_eq!(h.core.last()["args"], json!({"project": 7, "q": "v1 & x"}));
    let r = send(h.addr, "GET", "/api/gitlab/milestones?project=8&q=", &get, "").await;
    assert_eq!(r.status, 502, "{}", r.body);
    // core 的結果有多的欄位：502 (不原樣轉送)
    let r = send(
        h.addr,
        "GET",
        "/api/gitlab/item?kind=mr&project=7&iid=3&section=commits&page=&q=",
        &l.get(),
        "",
    )
    .await;
    assert_eq!(r.status, 502, "{}", r.body);
    assert!(!r.body.contains("<b>"));
    let n = h.core.ops().len();
    for bad in [
        // Issue 沒有 merged、commits；搜尋字只給 labels
        "/api/gitlab/list?kind=issue&state=merged&project=&q=&labels=&author=&assignee=&reviewer=&milestone=&draft=&target=&updated=&sort=&page=",
        "/api/gitlab/list?kind=MR&state=&project=&q=&labels=&author=&assignee=&reviewer=&milestone=&draft=&target=&updated=&sort=&page=",
        "/api/gitlab/list?kind=mr&state=&project=01&q=&labels=&author=&assignee=&reviewer=&milestone=&draft=&target=&updated=&sort=&page=",
        "/api/gitlab/list?kind=mr&state=&project=&q=&labels=&author=&assignee=&reviewer=&milestone=&draft=&target=&updated=&sort=&page=51",
        "/api/gitlab/list?kind=mr&state=&project=&q=&labels=&author=a%20b&assignee=&reviewer=&milestone=&draft=&target=&updated=&sort=&page=",
        "/api/gitlab/list?kind=mr&state=&project=&q=&labels=&author=&assignee=&reviewer=&milestone=&draft=yes&target=&updated=&sort=&page=",
        "/api/gitlab/list?kind=mr&state=&project=&q=&labels=&author=&assignee=&reviewer=&milestone=&draft=&target=..%2Fx&updated=&sort=&page=",
        "/api/gitlab/list?kind=issue&state=&project=&q=&labels=&author=&assignee=&reviewer=bob&milestone=&draft=&target=&updated=&sort=&page=",
        "/api/gitlab/list?kind=mr&state=&project=&q=&labels=&author=&page=",
        "/api/gitlab/list?kind=mr&state=&project=&q=%E2%80%AEx&labels=&author=&assignee=&reviewer=&milestone=&draft=&target=&updated=&sort=&page=",
        "/api/gitlab/list?kind=mr",
        "/api/gitlab/item?kind=issue&project=7&iid=3&section=commits&page=&q=",
        "/api/gitlab/item?kind=mr&project=7&iid=3&section=overview&page=&q=x",
        "/api/gitlab/item?kind=mr&project=7&iid=&section=overview&page=&q=",
        "/api/gitlab/item?kind=mr&project=9007199254740992&iid=3&section=overview&page=&q=",
        "/api/gitlab/item?kind=mr&project=7&iid=3&section=../overview&page=&q=",
        "/api/gitlab/milestones?project=&q=",
        "/api/gitlab/milestones?project=0&q=",
        "/api/gitlab/milestones?project=7%2F..%2F8&q=",
        "/api/gitlab/milestones?project=7&q=%E2%80%AEx",
        "/api/gitlab/milestones?project=7",
        "/api/gitlab/milestones?project=7&q=&state=closed",
        "/api/gitlab/milestones?project=7&project=8&q=",
        "/api/gitlab/mine?tab=all",
        "/api/gitlab/watch?x=1",
    ] {
        let r = send(h.addr, "GET", bad, &l.get(), "").await;
        assert_eq!(r.status, 400, "{bad}: {}", r.body);
    }
    let sha = "0123456789abcdef0123456789abcdef01234567";
    for bad in [
        json!({"kind": "mr", "project": 7, "iid": 3, "action": "merge", "sha": sha.to_uppercase()}),
        json!({"kind": "mr", "project": 7, "iid": 3, "action": "merge", "sha": sha, "should_remove_source_branch": true}),
        json!({"kind": "issue", "project": 7, "iid": 3, "action": "merge", "sha": sha}),
        json!({"kind": "mr", "project": 7, "iid": 3, "action": "confidential", "confidential": true}),
        json!({"kind": "issue", "project": 7, "iid": 3, "action": "confidential", "confidential": false}),
        json!({"kind": "mr", "project": 7, "iid": 3, "action": "comment", "body": " \n"}),
        json!({"kind": "mr", "project": 7, "iid": 3, "action": "comment", "body": "x\u{202e}"}),
        json!({"kind": "mr", "project": 7, "iid": 3, "action": "delete_branch"}),
        json!({"kind": "mr", "project": 7, "iid": 3, "action": "labels", "add": [], "remove": []}),
    ] {
        let r = send(h.addr, "POST", "/api/gitlab/update", &l.post(), &bad.to_string()).await;
        assert_eq!(r.status, 400, "{bad}: {}", r.body);
    }
    assert_eq!(h.core.ops().len(), n, "nothing reaches the core");
    let body = json!({"kind": "mr", "project": 7, "iid": 3, "action": "merge", "sha": sha, "squash": true});
    let r = send(h.addr, "POST", "/api/gitlab/update", &l.post(), &body.to_string()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        (h.core.last()["op"].as_str(), &h.core.last()["args"]),
        (Some("gitlab.update"), &body)
    );
    for (path, op, body) in [
        (
            "/api/gitlab/watch",
            "gitlab.watch",
            json!({"kind": "issue", "project": 7, "iid": 3, "watch": true}),
        ),
        (
            "/api/gitlab/seen",
            "gitlab.seen",
            json!({"kind": "issue", "project": 7, "iid": 3}),
        ),
    ] {
        let r = send(h.addr, "POST", path, &l.post(), &body.to_string()).await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        assert_eq!(
            (h.core.last()["op"].as_str(), &h.core.last()["args"]),
            (Some(op), &body)
        );
    }
    let r = send(h.addr, "GET", "/api/gitlab/watch", &l.get(), "").await;
    assert_eq!(
        (r.status, h.core.last()["op"].as_str()),
        (200, Some("gitlab.watch_list"))
    );
}

/// 流程：壞的輸入 (多的欄位、型別混淆、保留字、隱藏字元、太長、重複的 key、GET 寫入、查詢參數變形) 不到 core；
/// 正確的原樣送達
#[tokio::test]
async fn flows_are_strict() {
    let node = json!({"id": "a", "name": "計畫", "agents": ["main"], "text": "plan", "outcomes": [], "need": null,
        "all": false, "fresh": false, "x": 0, "y": 0});
    let def =
        json!({"start": "a", "max_runs": 3, "nodes": [node], "edges": [{"from": "a", "to": "end", "when": null}]});
    let save = json!({"name": "標準", "def": def}).to_string();
    let run =
        json!({"id": 5, "flow": 1, "name": "標準", "text": "t", "status": "running", "created_ms": 1, "updated_ms": 1});
    let (run2, def2) = (run.clone(), def.clone());
    let h = start_with(Arc::new(move |req: &Value| {
        let r = match req["op"].as_str()? {
            "flows.list" => {
                json!({"flows": [{"id": 1, "rev": 2, "name": "標準", "steps": 1, "updated_ms": 1}], "runs": [run2]})
            }
            "flows.get" => json!({"id": 1, "rev": 2, "name": "標準", "def": def2, "updated_ms": 1}),
            "flows.run" => json!({"run": run2, "rev": "0123456789abcdef", "def": def2, "steps": [], "ended": []}),
            "flows.save" | "flows.restore" => json!({"id": 1, "rev": 3}),
            "flows.versions" => json!([{"rev": 2, "name": "標準", "saved_ms": 1, "agent": "main", "changes": ["x"]}]),
            "flows.start" => json!({"id": 5}),
            _ => json!({}),
        };
        Some(json!({"id": req["id"], "ok": true, "result": r}))
    }))
    .await;
    let l = login(h.addr).await;
    let n = h.core.ops().len();
    let act = |a: Value| json!({"id": 5, "do": a}).to_string();
    for (path, body) in [
        ("save", save.replace("\"plan\"", "\"a\\u202eb\"")),
        ("save", save.replace("\"plan\"", &format!("\"{}\"", "x".repeat(4097)))),
        ("save", save.replace("[\"main\"]", "[\"../main\"]")),
        ("save", save.replace("[\"main\"]", "\"main\"")),
        ("save", save.replace("\"max_runs\":3", "\"max_runs\":\"3\"")),
        ("save", save.replace("\"max_runs\":3", "\"max_runs\":3,\"max_runs\":9")),
        (
            "save",
            save.replace("\"max_runs\":3", "\"max_runs\":3,\"approved\":true"),
        ),
        ("save", save.replace("\"id\":\"a\"", "\"id\":\"end\"")),
        ("save", save.replace("\"標準\"", "\"a\\nb\"")),
        ("save", save.replace("\"to\":\"end\"", "\"to\":\"End\"")),
        ("start", r#"{"id":1,"text":"  "}"#.into()),
        ("start", r#"{"id":"1","text":"x"}"#.into()),
        ("start", r#"{"id":1,"text":"x","agent":"main"}"#.into()),
        ("start", json!({"id": 1, "text": "x".repeat(8193)}).to_string()),
        ("remove", r#"{"id":0}"#.into()),
        ("restore", r#"{"id":1,"rev":2}"#.into()),
        ("restore", r#"{"id":1,"rev":2,"to":0}"#.into()),
        ("restore", r#"{"id":1,"rev":2,"to":"1"}"#.into()),
        ("restore", r#"{"id":1,"rev":2,"to":1,"agent":"main"}"#.into()),
        ("act", act(json!({"action": "approve", "node": "a"}))),
        (
            "act",
            act(json!({"action": "decide", "node": "a", "yes": 1, "note": ""})),
        ),
        ("act", act(json!({"action": "decide", "node": "a", "yes": true}))),
        ("act", act(json!({"action": "stop", "node": "a"}))),
        ("act", act(json!({"action": "Stop"}))),
        ("act", act(json!({"action": "edit", "def": def}))),
        ("act", r#"{"id":5,"action":"stop"}"#.into()),
        ("act", r#"{"id":5,"do":{"action":"stop","action":"resume"}}"#.into()),
    ] {
        let r = send(h.addr, "POST", &format!("/api/flows/{path}"), &l.post(), &body).await;
        assert!(
            matches!(r.status, 400 | 413),
            "{path} {}: {}",
            &body[..body.len().min(200)],
            r.body
        );
    }
    for path in ["save", "remove", "restore", "start", "act"] {
        let r = send(h.addr, "GET", &format!("/api/flows/{path}"), &l.get(), "").await;
        assert_ne!(r.status, 200, "{path}");
    }
    for q in [
        "",
        "?id=",
        "?id=0",
        "?id=01",
        "?id=-1",
        "?id=1&id=2",
        "?id=1&x=1",
        "?id=1%20",
        "?ID=1",
    ] {
        for path in ["flow", "run", "versions"] {
            let r = send(h.addr, "GET", &format!("/api/flows/{path}{q}"), &l.get(), "").await;
            assert_eq!(r.status, 400, "{path}{q}");
        }
    }
    assert_eq!(h.core.ops().len(), n, "nothing reaches the core");
    for (path, op, body) in [
        ("save", "flows.save", save.clone()),
        ("start", "flows.start", r#"{"id":1,"text":"fix\nit"}"#.into()),
        (
            "act",
            "flows.act",
            act(json!({"action": "decide", "node": "a", "yes": false, "note": "no"})),
        ),
        (
            "act",
            "flows.act",
            act(json!({"action": "jump", "node": null, "to": "a"})),
        ),
        ("remove", "flows.remove", r#"{"id":1}"#.into()),
        ("restore", "flows.restore", r#"{"id":1,"rev":2,"to":1}"#.into()),
    ] {
        let r = send(h.addr, "POST", &format!("/api/flows/{path}"), &l.post(), &body).await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        let last = h.core.last();
        assert_eq!(last["op"], op);
        assert_eq!(last["args"], serde_json::from_str::<Value>(&body).unwrap());
    }
    for (path, field) in [("", "flows"), ("/flow?id=1", "def"), ("/run?id=5", "steps")] {
        let r = send(h.addr, "GET", &format!("/api/flows{path}"), &l.get(), "").await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        assert!(!r.json()[field].is_null(), "{path}");
    }
    let r = send(h.addr, "GET", "/api/flows/versions?id=1", &l.get(), "").await;
    assert_eq!(
        (r.status, r.json()[0]["agent"].as_str()),
        (200, Some("main")),
        "{}",
        r.body
    );
}

/// 大廳：@ 的對象只認結構化的清單；壞的輸入、查詢參數變形、GET 寫入不到 core，正確的原樣送達
#[tokio::test]
async fn the_lobby_is_strict() {
    let h = start_with(Arc::new(|req: &Value| {
        let r = match req["op"].as_str()? {
            "lobby.list" => json!({"topics": [], "truncated": false, "mentions": 6}),
            "lobby.send" => json!({"topic": 3}),
            _ => json!({}),
        };
        Some(json!({"id": req["id"], "ok": true, "result": r}))
    }))
    .await;
    let l = login(h.addr).await;
    let n = h.core.ops().len();
    let chat = "0f8fad5b-d9cb-469f-a165-70867728950e";
    for (path, body) in [
        ("send", json!({"text": "@dev hi"})),
        ("send", json!({"agents": [], "text": "hi"})),
        ("send", json!({"agents": "dev", "text": "hi"})),
        ("send", json!({"agents": ["dev", "dev"], "text": "hi"})),
        ("send", json!({"agents": ["@dev"], "text": "hi"})),
        ("send", json!({"agents": ["Dev"], "text": "hi"})),
        ("send", json!({"agents": ["../dev"], "text": "hi"})),
        ("send", json!({"agents": ["dev"], "text": "a\u{202e}b"})),
        ("send", json!({"agents": ["dev"], "text": "x".repeat(65537)})),
        ("send", json!({"agents": ["dev"], "text": "hi", "topic": "1"})),
        ("send", json!({"agents": ["dev"], "text": "hi", "from": "main"})),
        ("act", json!({"topic": 1, "do": {"action": "retry", "chat": "../x"}})),
        (
            "act",
            json!({"topic": 1, "do": {"action": "continue", "message": 1, "times": 9}}),
        ),
        ("act", json!({"topic": 1, "do": {"action": "approve", "chat": chat}})),
        ("act", json!({"topic": 0, "do": {"action": "continue", "message": 1}})),
    ] {
        let body = body.to_string();
        let r = send(h.addr, "POST", &format!("/api/lobby/{path}"), &l.post(), &body).await;
        assert!(matches!(r.status, 400 | 413), "{path}: {}", r.body);
    }
    let twice = r#"{"agents":["dev"],"text":"hi","agents":["infra"]}"#;
    let r = send(h.addr, "POST", "/api/lobby/send", &l.post(), twice).await;
    assert_eq!(r.status, 400, "{}", r.body);
    for path in ["send?status=open", "send", "act"] {
        let r = send(h.addr, "GET", &format!("/api/lobby/{path}"), &l.get(), "").await;
        assert_ne!(r.status, 200, "{path}");
    }
    for q in [
        "",
        "?status=",
        "?status=all",
        "?status=Open",
        "?status=open&status=closed",
        "?status=open&x=1",
    ] {
        let r = send(h.addr, "GET", &format!("/api/lobby{q}"), &l.get(), "").await;
        assert_eq!(r.status, 400, "{q}");
    }
    assert_eq!(h.core.ops().len(), n, "nothing reaches the core");
    for (path, op, body) in [
        (
            "send",
            "lobby.send",
            json!({"agents": ["dev", "reviewer"], "text": "hi\nthere"}),
        ),
        (
            "send",
            "lobby.send",
            json!({"topic": 3, "agents": ["dev"], "text": "@infra hi"}),
        ),
        (
            "act",
            "lobby.act",
            json!({"topic": 3, "do": {"action": "retry", "chat": chat}}),
        ),
        (
            "act",
            "lobby.act",
            json!({"topic": 3, "do": {"action": "continue", "message": 4}}),
        ),
    ] {
        let r = send(
            h.addr,
            "POST",
            &format!("/api/lobby/{path}"),
            &l.post(),
            &body.to_string(),
        )
        .await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        let last = h.core.last();
        assert_eq!((last["op"].as_str(), &last["args"]), (Some(op), &body));
    }
    let r = send(h.addr, "GET", "/api/lobby?status=closed", &l.get(), "").await;
    assert_eq!((r.status, r.json()["mentions"].as_u64()), (200, Some(6)), "{}", r.body);
    assert_eq!(h.core.last()["args"], json!({"closed": true}));
}

// ---- 加入的主機 (`/api/h/<主機>/…`) ----

#[tokio::test]
async fn host_requests_name_the_host_and_nothing_else_reaches_it() {
    let h = start().await;
    let l = login(h.addr).await;
    let r = send(h.addr, "GET", "/api/h/gpu/tasks?status=all&q=&agent=", &l.get(), "").await;
    assert_eq!((r.status, r.json()[0]["id"].as_u64()), (200, Some(7)), "{}", r.body);
    assert_eq!(
        (h.core.last()["host"].clone(), h.core.last()["op"].clone()),
        (json!("gpu"), json!("tasks.list"))
    );
    // 這一台的請求不帶 host
    send(h.addr, "GET", "/api/tasks?status=all&q=&agent=", &l.get(), "").await;
    assert_eq!(h.core.last().get("host"), None);
    let r = send(
        h.addr,
        "POST",
        "/api/h/gpu/tasks",
        &l.post(),
        r#"{"title":"x","body":""}"#,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(h.core.last()["host"], "gpu");
    // 查看的稽核寫得出是哪一台
    let seen = h.core.events().await;
    assert!(
        seen.iter()
            .any(|e| e["op"] == "web.view" && e["args"]["path"] == "/api/h/gpu/tasks" && e.get("host").is_none()),
        "{seen:?}"
    );

    let n = h.core.ops().len();
    // 同一套檢查：session、CSRF、Origin、method、參數
    for (method, path, headers, want) in [
        ("GET", "/api/h/gpu/agents", base(), 401),
        ("GET", "/api/h/gpu/agents", l.cookie_only(), 403),
        ("POST", "/api/h/gpu/tasks", l.get(), 403),
        ("POST", "/api/h/gpu/agents", l.post(), 405),
        ("GET", "/api/h/gpu/agents?host=nas", l.get(), 400),
        ("GET", "/api/h/gpu/hosts", l.get(), 404),
        ("GET", "/api/h/gpu/h/nas/agents", l.get(), 404),
        ("GET", "/api/h/gpu/session", l.get(), 404),
        ("GET", "/api/h/GPU/agents", l.get(), 404),
        ("GET", "/api/h/gpu/%61gents", l.get(), 404),
        ("GET", "/api/h/gpu/../agents", l.get(), 404),
        ("POST", "/api/h/gpu/login", write_headers(), 404),
        ("POST", "/api/h/gpu/csp-report", write_headers(), 404),
    ] {
        let r = send(h.addr, method, path, &headers, "").await;
        assert_eq!(r.status, want, "{method} {path}: {}", r.body);
    }
    // body 不能指定主機
    let r = send(
        h.addr,
        "POST",
        "/api/tasks",
        &l.post(),
        r#"{"title":"x","body":"","host":"gpu"}"#,
    )
    .await;
    assert_eq!(r.status, 400);
    // 改設定、秘密與金鑰：由 core 與那一台決定；值不出現在回覆
    for (path, body) in [
        (
            "/api/h/gpu/settings/secrets",
            r#"{"name":"gitlab-bot-token","value":"xxxxxxxxxxxxxxxx"}"#,
        ),
        ("/api/h/gpu/environments/ssh/remove", r#"{"name":"nas"}"#),
        (
            "/api/h/gpu/environments/secrets/unset",
            r#"{"environment":"default","name":"TOKEN"}"#,
        ),
    ] {
        let r = send(h.addr, "POST", path, &l.post(), body).await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        assert!(!r.body.contains("xxxxxxxx"), "{}", r.body);
        assert_eq!(h.core.last()["host"], "gpu");
    }
    assert_eq!(h.core.ops().len(), n + 3, "{:?}", h.core.ops());
    let body = r#"{"domain":"example.com","include_subdomains":false}"#;
    let r = send(h.addr, "POST", "/api/h/gpu/settings/network", &l.post(), body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        (h.core.last()["host"].clone(), h.core.last()["op"].clone()),
        (json!("gpu"), json!("network.allow"))
    );
}

/// 一台不回覆：它的請求排隊、逾時；這一台、其他主機與即時更新照常
#[tokio::test]
async fn a_stuck_host_does_not_hold_back_the_others() {
    let ok = default_answer();
    let h = start_with(Arc::new(move |req: &Value| {
        if req.get("host") == Some(&json!("stuck")) {
            return None;
        }
        ok(req)
    }))
    .await;
    let l = Arc::new(login(h.addr).await);
    let mut stuck = Vec::new();
    for i in 0..20 {
        let (l, addr) = (l.clone(), h.addr);
        let path = [
            "/api/h/stuck/tasks?status=all&q=&agent=",
            "/api/h/stuck/overview",
            "/api/h/stuck/agents",
        ][i % 3];
        stuck.push(tokio::spawn(async move {
            send(addr, "GET", path, &l.get(), "").await.status
        }));
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let sent = h
        .core
        .seen
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.get("host") == Some(&json!("stuck")))
        .count();
    assert_eq!(sent, 8, "one host uses at most its own slots");
    let quick = async {
        for path in [
            "/api/overview",
            "/api/agents",
            "/api/h/gpu/overview",
            "/api/h/gpu/tasks?status=all&q=&agent=",
        ] {
            assert_eq!(send(h.addr, "GET", path, &l.get(), "").await.status, 200, "{path}");
        }
        let r = send(h.addr, "POST", "/api/tasks", &l.post(), r#"{"title":"x","body":""}"#).await;
        assert_eq!(r.status, 200);
    };
    tokio::time::timeout(Duration::from_millis(500), quick)
        .await
        .expect("other hosts are not delayed");
    for s in stuck {
        assert_eq!(s.await.unwrap(), 504);
    }
}

/// 兩台的 ID 相同也不會混在一起：總覽的快取、共用的抓取各台分開；寫入只重取那一台
#[tokio::test]
async fn hosts_with_the_same_ids_are_kept_apart() {
    let ok = default_answer();
    let h = start_with(Arc::new(move |req: &Value| {
        let mut r = ok(req)?;
        if req["op"] == "agents.list" {
            r["result"][0]["name"] = req.get("host").cloned().unwrap_or(json!("here"));
        }
        Some(r)
    }))
    .await;
    let l = login(h.addr).await;
    for _ in 0..2 {
        for (path, want) in [
            ("/api/overview", "here"),
            ("/api/h/gpu/overview", "gpu"),
            ("/api/h/nas/overview", "nas"),
        ] {
            let r = send(h.addr, "GET", path, &l.get(), "").await;
            assert_eq!(r.json()["agents"][0]["name"], want, "{path}");
        }
    }
    let reads = |host: Option<&str>| {
        let seen = h.core.seen.lock().unwrap();
        seen.iter()
            .filter(|r| r["op"] == "agents.list" && r.get("host").and_then(Value::as_str) == host)
            .count()
    };
    assert_eq!((reads(None), reads(Some("gpu")), reads(Some("nas"))), (1, 1, 1));
    send(
        h.addr,
        "POST",
        "/api/h/gpu/tasks",
        &l.post(),
        r#"{"title":"x","body":""}"#,
    )
    .await;
    for path in ["/api/overview", "/api/h/gpu/overview", "/api/h/nas/overview"] {
        send(h.addr, "GET", path, &l.get(), "").await;
    }
    assert_eq!((reads(None), reads(Some("gpu")), reads(Some("nas"))), (1, 2, 1));
}

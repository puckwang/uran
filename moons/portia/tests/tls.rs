//! HTTPS：以 openssl 產生的 CA (名稱限制只能簽 `portia`) 與伺服器憑證，對實際啟動的 proxy 發請求。

use std::net::SocketAddr;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use portia::audit::Audit;
use portia::config::Config;
use portia::conn::{Limits, Listener, Peer};
use portia::tls::{TlsListener, server_config};
use portia::{AppState, app};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn openssl(dir: &Path, args: &[&str]) {
    let out = Command::new("openssl")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("openssl");
    assert!(
        out.status.success(),
        "openssl {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// CA (`permitted;DNS:portia`) 與 `name` 的伺服器憑證；回傳 (CA PEM, 憑證路徑, 私鑰路徑)。
fn certs(dir: &Path, name: &str) -> (Vec<u8>, std::path::PathBuf, std::path::PathBuf) {
    std::fs::write(
        dir.join("ca.cnf"),
        "[req]\ndistinguished_name = dn\n[dn]\n[v3_ca]\nbasicConstraints = critical,CA:TRUE,pathlen:0\n\
         keyUsage = critical,keyCertSign,cRLSign\nnameConstraints = critical,permitted;DNS:portia\n\
         subjectKeyIdentifier = hash\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("leaf.cnf"),
        format!(
            "[req]\ndistinguished_name = dn\n[dn]\n[v3_leaf]\nbasicConstraints = critical,CA:FALSE\n\
             keyUsage = critical,digitalSignature\nextendedKeyUsage = serverAuth\nsubjectAltName = DNS:{name}\n\
             authorityKeyIdentifier = keyid\n"
        ),
    )
    .unwrap();
    openssl(
        dir,
        &["ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", "ca.key"],
    );
    openssl(
        dir,
        &[
            "req",
            "-x509",
            "-new",
            "-key",
            "ca.key",
            "-sha256",
            "-days",
            "30",
            "-subj",
            "/CN=test CA",
            "-config",
            "ca.cnf",
            "-extensions",
            "v3_ca",
            "-out",
            "ca.crt",
        ],
    );
    openssl(
        dir,
        &[
            "ecparam",
            "-name",
            "prime256v1",
            "-genkey",
            "-noout",
            "-out",
            "leaf.key",
        ],
    );
    openssl(
        dir,
        &[
            "req",
            "-new",
            "-key",
            "leaf.key",
            "-subj",
            &format!("/CN={name}"),
            "-config",
            "leaf.cnf",
            "-out",
            "leaf.csr",
        ],
    );
    openssl(
        dir,
        &[
            "x509",
            "-req",
            "-in",
            "leaf.csr",
            "-CA",
            "ca.crt",
            "-CAkey",
            "ca.key",
            "-set_serial",
            "0x1234",
            "-days",
            "30",
            "-sha256",
            "-extfile",
            "leaf.cnf",
            "-extensions",
            "v3_leaf",
            "-out",
            "leaf.crt",
        ],
    );
    (
        std::fs::read(dir.join("ca.crt")).unwrap(),
        dir.join("leaf.crt"),
        dir.join("leaf.key"),
    )
}

/// HTTPS 的 proxy；`public_url` 為 `https://portia:<port>`。
async fn start(cert: &Path, key: &Path, toml: &str) -> (SocketAddr, tokio::sync::mpsc::Receiver<portia::audit::Event>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cfg = Config::parse(&format!(
        "[server]\npublic_url = \"https://portia:{}\"\ntls_cert = {:?}\ntls_key = {:?}\n{toml}",
        addr.port(),
        cert.display().to_string(),
        key.display().to_string()
    ))
    .unwrap();
    let (audit, events) = Audit::channel();
    let state = AppState::new(&cfg, audit).unwrap();
    let tls = server_config(cert, key).unwrap();
    let listener = TlsListener::new(Listener::new(listener, Limits::default()), tls).unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app(state).into_make_service_with_connect_info::<Peer>())
            .await
            .unwrap();
    });
    (addr, events)
}

fn client(ca: Option<&[u8]>, addr: SocketAddr) -> reqwest::Client {
    let mut b = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .resolve("portia", addr);
    if let Some(ca) = ca {
        b = b.add_root_certificate(reqwest::Certificate::from_pem(ca).unwrap());
    }
    b.build().unwrap()
}

/// 信任 CA 的客戶端可用 HTTPS 取得套件資訊；回應內的網址改寫成 https 的 public_url；稽核記錄 client IP
#[tokio::test]
async fn https_serves_and_rewrites() {
    let tmp = tempfile_dir();
    let (ca, cert, key) = certs(tmp.path(), "portia");
    let up = MockServer::start().await;
    let doc = serde_json::json!({
        "name": "react",
        "versions": { "19.0.0": { "dist": { "tarball": format!("{}/react/-/react-19.0.0.tgz", up.uri()) } } }
    });
    Mock::given(method("GET"))
        .and(path("/react"))
        .respond_with(ResponseTemplate::new(200).set_body_json(doc))
        .mount(&up)
        .await;
    let (addr, mut events) = start(&cert, &key, &format!("[npm]\nupstream = \"{}/\"", up.uri())).await;
    let base = format!("https://portia:{}", addr.port());
    let body = client(Some(&ca), addr)
        .get(format!("{base}/npm/react"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(body.contains(&format!("{base}/npm/react/-/react-19.0.0.tgz")), "{body}");
    let ev = tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ev.client_ip, "127.0.0.1");
}

/// 不信任 CA、用其他名稱連線、以 http 連 TLS port 一律失敗；CA 的名稱限制讓它簽不了 portia 以外的名稱
#[tokio::test]
async fn untrusted_or_wrong_name_or_plain_http_fails() {
    let tmp = tempfile_dir();
    let (ca, cert, key) = certs(tmp.path(), "portia");
    let (addr, _events) = start(&cert, &key, "").await;
    let url = format!("https://portia:{}/npm/react", addr.port());
    assert!(client(None, addr).get(&url).send().await.is_err(), "untrusted CA");
    // 憑證只對 portia 有效
    let other = format!("https://localhost:{}/npm/react", addr.port());
    assert!(client(Some(&ca), addr).get(&other).send().await.is_err(), "wrong name");
    // 以 http 連 TLS port：不會得到正常回應
    let plain = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let r = plain
        .get(format!("http://127.0.0.1:{}/npm/react", addr.port()))
        .send()
        .await;
    assert!(r.is_err() || !r.unwrap().status().is_success(), "plain http");

    // 同一個 CA 簽出 portia 以外的名稱：名稱限制讓客戶端拒絕
    let tmp2 = tempfile_dir();
    let (ca2, cert2, key2) = certs(tmp2.path(), "evil.example");
    let (addr2, _e2) = start(&cert2, &key2, "").await;
    let c = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .resolve("evil.example", addr2)
        .add_root_certificate(reqwest::Certificate::from_pem(&ca2).unwrap())
        .build()
        .unwrap();
    assert!(
        c.get(format!("https://evil.example:{}/npm/react", addr2.port()))
            .send()
            .await
            .is_err(),
        "name constraints"
    );
}

/// 憑證或私鑰讀不到、格式錯誤時拒絕啟動 (fail closed)
#[test]
fn bad_certificates_are_refused() {
    let tmp = tempfile_dir();
    let (_ca, cert, key) = certs(tmp.path(), "portia");
    assert!(server_config(&cert, &key).is_ok());
    assert!(server_config(&tmp.path().join("missing"), &key).is_err());
    assert!(server_config(&cert, &tmp.path().join("missing")).is_err());
    std::fs::write(tmp.path().join("empty.pem"), "").unwrap();
    assert!(server_config(&tmp.path().join("empty.pem"), &key).is_err());
    assert!(server_config(&cert, &tmp.path().join("empty.pem")).is_err());
    // 憑證與私鑰不成對
    let tmp2 = tempfile_dir();
    let (_ca2, _cert2, key2) = certs(tmp2.path(), "portia");
    assert!(server_config(&cert, &key2).is_err());
}

fn tempfile_dir() -> TempDir {
    TempDir::new()
}

/// 測試用暫存目錄 (portia 沒有 tempfile 相依：以 pid 與計數器命名，結束時刪除)
struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new() -> Self {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let p = std::env::temp_dir().join(format!("portia-tls-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

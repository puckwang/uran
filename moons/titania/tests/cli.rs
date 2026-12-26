//! 實際執行 binary：`serve`、`control`、`pipe`、`health` (core 以 `exec -i` 執行的子指令)。

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use argon2::{Algorithm, Argon2, Params, PasswordHasher, Version};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName};
use tokio_rustls::rustls::{ClientConfig, RootCertStore, crypto};

const BIN: &str = env!("CARGO_BIN_EXE_titania");

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct Env {
    socket: PathBuf,
    listen: String,
    _dir: tempfile::TempDir,
}

impl Env {
    fn new() -> Env {
        let dir = tempfile::tempdir().unwrap();
        Env {
            socket: dir.path().join("t/control.sock"),
            listen: format!("127.0.0.1:{}", free_port()),
            _dir: dir,
        }
    }

    fn cmd(&self, sub: &str) -> Command {
        let mut c = Command::new(BIN);
        c.arg(sub)
            .env("TITANIA_SOCKET", &self.socket)
            .env("TITANIA_LISTEN", &self.listen)
            .env("TITANIA_WEB", fixture("web"))
            .kill_on_drop(true);
        c
    }

    async fn serve(&self) -> Child {
        let child = self.cmd("serve").stderr(Stdio::null()).spawn().unwrap();
        for _ in 0..300 {
            if self.socket.exists() {
                return child;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("serve did not create the socket");
    }

    async fn status(&self, sub: &str, stdin: &[u8]) -> (Option<i32>, String) {
        let mut child = self
            .cmd(sub)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(stdin).await.unwrap();
        drop(input);
        let out = tokio::time::timeout(Duration::from_secs(10), child.wait_with_output())
            .await
            .expect("finished")
            .unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stderr).to_string())
    }
}

fn init_line() -> String {
    let a = Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::new(8, 1, 1, None).unwrap());
    let hash = a
        .hash_password_with_salt(b"correct horse battery", b"titania-test-salt")
        .unwrap();
    json!({"init": {
        "user": "uran",
        "password_hash": hash.to_string(),
        "cert_pem": std::fs::read_to_string(fixture("localhost.pem")).unwrap(),
        "key_pem": std::fs::read_to_string(fixture("localhost.key")).unwrap(),
        "artifact_cert_pem": std::fs::read_to_string(fixture("artifact.pem")).unwrap(),
        "artifact_key_pem": std::fs::read_to_string(fixture("artifact.key")).unwrap(),
        "port": 1781,
        // fixture 的憑證只涵蓋 localhost (預設是 uran.localhost)
        "hostname": "localhost",
    }})
    .to_string()
}

#[tokio::test]
async fn control_and_health_without_serve_fail_cleanly() {
    let env = Env::new();
    for sub in ["control", "health", "pipe"] {
        let (code, err) = env.status(sub, b"").await;
        assert_eq!(code, Some(2), "{sub}: {err}");
        assert!(!err.contains("panicked"), "{sub}: {err}");
    }
    let (code, _) = env.status("nope", b"").await;
    assert_eq!(code, Some(2));
}

#[tokio::test]
async fn control_with_empty_stdin_exits_zero() {
    // CI：`printf '' | docker exec -i titania /titania control`
    let env = Env::new();
    let _serve = env.serve().await;
    let (code, err) = env.status("control", b"").await;
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(env.status("health", b"").await.0, Some(0));
    // init 之前 HTTPS 尚未監聽：pipe 失敗
    assert_eq!(env.status("pipe", b"").await.0, Some(2));
}

#[tokio::test]
async fn pipe_carries_tls_to_the_server() {
    let env = Env::new();
    let _serve = env.serve().await;
    // 代替 core：經 control 送出 init (stdin 保持開啟)
    let mut control = env
        .cmd("control")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut cin = control.stdin.take().unwrap();
    cin.write_all(format!("{}\n", init_line()).as_bytes()).await.unwrap();
    cin.flush().await.unwrap();
    // 等 HTTPS 開始監聽
    let mut up = false;
    for _ in 0..300 {
        if tokio::net::TcpStream::connect(&env.listen).await.is_ok() {
            up = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(up, "HTTPS did not start after init");
    // healthcheck 的連線不會搶走通道
    assert_eq!(env.status("health", b"").await.0, Some(0));

    let mut pipe = env
        .cmd("pipe")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let io = tokio::io::join(pipe.stdout.take().unwrap(), pipe.stdin.take().unwrap());
    let mut roots = RootCertStore::empty();
    for c in CertificateDer::pem_file_iter(fixture("ca.pem")).unwrap() {
        roots.add(c.unwrap()).unwrap();
    }
    let cfg = ClientConfig::builder_with_provider(Arc::new(crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let mut tls = TlsConnector::from(Arc::new(cfg))
        .connect(ServerName::try_from("localhost").unwrap(), io)
        .await
        .unwrap();
    tls.write_all(b"GET / HTTP/1.1\r\nHost: localhost:1781\r\nSec-Fetch-Site: none\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), tls.read_to_end(&mut buf)).await;
    let text = String::from_utf8_lossy(&buf);
    assert!(text.starts_with("HTTP/1.1 200"), "{text}");
    assert!(text.contains("<div id=\"root\"></div>"));
    drop(tls);
    let status = tokio::time::timeout(Duration::from_secs(5), pipe.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(status.success());
    drop(cin);
    let status = tokio::time::timeout(Duration::from_secs(5), control.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(status.success(), "control ends when core closes stdin");
}

#[tokio::test]
async fn control_exits_when_serve_stops_even_if_stdin_stays_open() {
    // core 的 stdin 一直開著；serve 結束時 control 必須退出 (core 收到 EOF 後重連)
    let env = Env::new();
    let mut serve = env.serve().await;
    let mut control = env
        .cmd("control")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _cin = control.stdin.take().unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    serve.kill().await.unwrap();
    let status = tokio::time::timeout(Duration::from_secs(10), control.wait())
        .await
        .expect("control exits after serve stops")
        .unwrap();
    assert!(status.code().is_some(), "{status:?}");
    let mut rest = Vec::new();
    control.stdout.take().unwrap().read_to_end(&mut rest).await.unwrap();
}

#[tokio::test]
async fn serve_reports_why_the_socket_directory_cannot_be_created() {
    // /tmp 不可寫時 (例如 Podman 的 tmpfs 擁有者為 root) 要回報真正的原因，不是之後 set_permissions 的 ENOENT
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, b"").unwrap();
    let mut env = Env::new();
    env.socket = blocker.join("t/control.sock");
    let (code, err) = env.status("serve", b"").await;
    assert_ne!(code, Some(0), "{err}");
    assert!(err.contains("blocker/t"), "{err}");
    assert!(!err.contains("No such file"), "{err}");
}

//! 實際執行 binary：`health` 子指令與停止時的稽核紀錄。

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Running {
    child: Child,
    dir: PathBuf,
    port: u16,
    /// `registry_http_ports`
    registry: u16,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn portia(config: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_portia"));
    c.arg("--config").arg(config);
    c
}

fn health(r: &Running) -> bool {
    Command::new(env!("CARGO_BIN_EXE_portia"))
        .args(["health", "--config"])
        .arg(r.dir.join("portia.toml"))
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}

fn start(name: &str, audit: &str, upstream: &str) -> Running {
    let dir = std::env::temp_dir().join(format!("portia-process-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let registry = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let config = dir.join("portia.toml");
    std::fs::write(
        &config,
        format!(
            "[server]\nlisten = \"0.0.0.0:{port}\"\npublic_url = \"http://127.0.0.1:{port}\"\n\
             registry_hosts = true\nregistry_http_ports = [{registry}]\n\
             [audit]\nstdout = false\ndir = \"{}\"\n\
             [npm]\nmode = \"enforce\"\nallow = [\"left-pad\"]\nupstream = \"{upstream}\"\n",
            dir.join(audit).display()
        ),
    )
    .unwrap();
    let child = portia(&config).stderr(Stdio::null()).spawn().unwrap();
    let r = Running {
        child,
        dir,
        port,
        registry,
    };
    let started = Instant::now();
    while !health(&r) {
        assert!(started.elapsed() < Duration::from_secs(20), "did not start");
        std::thread::sleep(Duration::from_millis(100));
    }
    r
}

fn get(port: u16, path: &str) -> TcpStream {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.write_all(format!("GET {path} HTTP/1.1\r\nHost: portia\r\nConnection: close\r\n\r\n").as_bytes())
        .unwrap();
    s
}

fn records(dir: &Path) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    for f in std::fs::read_dir(dir).unwrap() {
        let text = std::fs::read_to_string(f.unwrap().path()).unwrap();
        out.extend(text.lines().map(|l| serde_json::from_str(l).unwrap()));
    }
    out
}

/// 停止時還在傳送的下載：在期限內結束，並留下 `stream-interrupted` 的紀錄
#[test]
fn a_download_cut_by_shutdown_is_still_recorded() {
    // 只送出一部分就停住的上游
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", upstream.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut s, _) = upstream.accept().unwrap();
        let _ = s.read(&mut [0u8; 4096]);
        s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 1000\r\n\r\n12345")
            .unwrap();
        std::thread::sleep(Duration::from_secs(60));
    });
    let mut r = start("shutdown", "audit", &url);
    let mut client = get(r.port, "/npm/left-pad/-/left-pad-1.0.0.tgz");
    let mut seen = Vec::new();
    let mut buf = [0u8; 1024];
    while !seen.ends_with(b"12345") {
        let n = client.read(&mut buf).unwrap();
        assert!(n > 0, "{}", String::from_utf8_lossy(&seen));
        seen.extend_from_slice(&buf[..n]);
    }
    let started = Instant::now();
    assert!(
        Command::new("kill")
            .arg(r.child.id().to_string())
            .status()
            .unwrap()
            .success()
    );
    assert!(r.child.wait().unwrap().success());
    // 期限本身由 main.rs 的常數斷言；這裡只確認會結束 (忙碌的 CI 上 kill 與排程另需時間)
    assert!(started.elapsed() < Duration::from_secs(20));
    let log = records(&r.dir.join("audit"));
    let ev = log.iter().find(|e| e["kind"] == "download").expect("recorded");
    assert_eq!(
        (ev["reason"].as_str(), ev["bytes"].as_u64(), ev["complete"].as_bool()),
        (Some("stream-interrupted"), Some(5), Some(false))
    );
}

/// 稽核檔寫不進去：`health` 失敗、`enforce` 的請求 503 (不向上游請求)；可寫後補寫紀錄並自動恢復
#[test]
fn health_and_enforcement_follow_the_audit_file() {
    let r = start("health", "audit", "http://127.0.0.1:9/");
    let audit = r.dir.join("audit");
    let status = |path: &str| {
        let mut text = String::new();
        get(r.port, path).read_to_string(&mut text).unwrap();
        text.lines()
            .next()
            .unwrap()
            .split(' ')
            .nth(1)
            .unwrap()
            .parse::<u16>()
            .unwrap()
    };
    std::fs::remove_dir(&audit).unwrap();
    assert_eq!(status("/npm/react"), 403);
    std::thread::sleep(Duration::from_millis(300));
    assert!(!health(&r));
    for _ in 0..3 {
        assert_eq!(status("/npm/left-pad"), 503, "allowlisted packages are refused too");
    }
    std::fs::create_dir(&audit).unwrap();
    let started = Instant::now();
    while !health(&r) {
        assert!(started.elapsed() < Duration::from_secs(10), "did not recover");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(status("/npm/react"), 403);
    let started = Instant::now();
    while records(&audit).len() < 5 {
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", records(&audit));
        std::thread::sleep(Duration::from_millis(100));
    }
    let log = records(&audit);
    let reasons: Vec<&str> = log.iter().map(|e| e["reason"].as_str().unwrap()).collect();
    assert_eq!(
        reasons,
        [
            "not-allowlisted",
            "audit-unavailable",
            "audit-unavailable",
            "audit-unavailable",
            "not-allowlisted"
        ]
    );
}

/// 每個 registry port 都有同一個 proxy (白名單相同)，停止時一起結束
#[test]
fn registry_ports_serve_the_same_proxy() {
    let mut r = start("ports", "audit", "http://127.0.0.1:9/");
    for port in [r.port, r.registry] {
        let mut out = String::new();
        get(port, "/npm/evil").read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 403"), "{out}");
    }
    let killed = Command::new("kill").arg(r.child.id().to_string()).status().unwrap();
    assert!(killed.success() && r.child.wait().unwrap().success());
}

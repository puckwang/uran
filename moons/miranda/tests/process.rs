//! 實際執行 binary：停止時不等進行中的長請求。
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// 有請求還在等 core 回覆時收到 SIGTERM：期限內結束，不等到引擎強制終止
#[test]
fn stops_with_a_request_still_waiting() {
    let dir = std::env::temp_dir().join(format!("miranda-process-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("s/control.sock");
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut child = Command::new(env!("CARGO_BIN_EXE_miranda"))
        .arg("serve")
        .env("MIRANDA_LISTEN", format!("127.0.0.1:{port}"))
        .env("MIRANDA_SOCKET", &socket)
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    let mut agent = loop {
        if let Ok(s) = TcpStream::connect(("127.0.0.1", port)) {
            break s;
        }
        assert!(started.elapsed() < Duration::from_secs(20), "did not start");
        std::thread::sleep(Duration::from_millis(50));
    };
    let core = UnixStream::connect(&socket).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let body = r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"claim_task","arguments":{"id":3}}}"#;
    write!(
        agent,
        "POST /mcp HTTP/1.1\r\nHost: miranda\r\nX-Uran-Agent: main\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    // 請求已交給 core，沒有回覆
    let mut line = String::new();
    BufReader::new(&core).read_line(&mut line).unwrap();
    assert!(line.contains("claim_task"), "{line}");
    let asked = Instant::now();
    let kill = Command::new("kill").arg(child.id().to_string()).status().unwrap();
    assert!(kill.success());
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if asked.elapsed() > Duration::from_secs(10) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("still running 10 seconds after SIGTERM");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success());
    let _ = std::fs::remove_dir_all(&dir);
}

/// 建不了控制 socket 的目錄時 (例如 `/tmp` 不可寫) 說明是目錄的問題，不是之後 bind 的 ENOENT
#[test]
fn says_why_the_control_socket_directory_cannot_be_created() {
    let file = std::env::temp_dir().join(format!("miranda-not-a-directory-{}", std::process::id()));
    std::fs::write(&file, "").unwrap();
    let dir = file.join("s");
    let out = Command::new(env!("CARGO_BIN_EXE_miranda"))
        .arg("serve")
        .env("MIRANDA_LISTEN", "127.0.0.1:0")
        .env("MIRANDA_SOCKET", dir.join("control.sock"))
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&file);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.starts_with(&format!("miranda: {}: ", dir.display())), "{err}");
}

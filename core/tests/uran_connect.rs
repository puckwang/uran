//! `runtime/agent/uran-connect.py`：以假的 egress 測試 CONNECT、資料轉送與拒絕時的訊息；主機與 port 不可夾帶 header。

#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../runtime/agent/uran-connect.py");

fn start(proxy: u16, args: &[&str]) -> Child {
    let driver = "import importlib.util, sys\n\
                  sys.dont_write_bytecode = True\n\
                  spec = importlib.util.spec_from_file_location('u', sys.argv[1])\n\
                  u = importlib.util.module_from_spec(spec)\n\
                  spec.loader.exec_module(u)\n\
                  u.PROXY = ('127.0.0.1', int(sys.argv[2]))\n\
                  u.main(sys.argv[3:])";
    Command::new("python3")
        .args(["-I", "-c", driver, SCRIPT, &proxy.to_string()])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("python3 is required to test uran-connect")
}

/// 收下一個 CONNECT，回傳 (請求行, 連線)
fn accept(l: &TcpListener) -> (String, TcpStream) {
    let (mut s, _) = l.accept().unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0];
        s.read_exact(&mut b).unwrap();
        head.push(b[0]);
    }
    let head = String::from_utf8(head).unwrap();
    (head.lines().next().unwrap().to_string(), s)
}

#[test]
fn stdin_and_stdout_are_the_tunnel() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut c = start(l.local_addr().unwrap().port(), &["x.example", "22"]);
    let (line, mut s) = accept(&l);
    assert_eq!(line, "CONNECT x.example:22 HTTP/1.1");
    // 緊接在 header 後的資料不可遺失
    s.write_all(b"HTTP/1.1 200 Connection established\r\n\r\nSSH-2.0-x\r\n")
        .unwrap();
    c.stdin.take().unwrap().write_all(b"hello").unwrap();
    let mut got = String::new();
    // stdin 結束後 tunnel 的寫入端關閉，對方仍可回傳資料
    s.read_to_string(&mut got).unwrap();
    assert_eq!(got, "hello");
    s.write_all(b"bye").unwrap();
    drop(s);
    let out = c.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"SSH-2.0-x\r\nbye");
}

#[test]
fn refusals_say_how_to_allow_the_destination() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    for (answer, want) in [
        (
            "HTTP/1.1 403 Forbidden\r\n\r\n",
            "uran network allow x.example:22 --yes",
        ),
        // 已在白名單、名稱解析到拒絕的位址時 egress 同樣回 403
        (
            "HTTP/1.1 403 Forbidden\r\n\r\n",
            "resolve to an address uran never allows",
        ),
        (
            "HTTP/1.1 503 Service Unavailable\r\n\r\n",
            "cannot reach x.example:22 (egress answered 503)",
        ),
        ("", "egress closed the connection"),
    ] {
        let c = start(l.local_addr().unwrap().port(), &["x.example", "22"]);
        let (_, mut s) = accept(&l);
        s.write_all(answer.as_bytes()).unwrap();
        drop(s);
        let out = c.wait_with_output().unwrap();
        assert!(!out.status.success() && out.stdout.is_empty());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(want), "{err}");
    }
}

#[test]
fn listen_forwards_each_connection_from_loopback_only() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let local = {
        let t = TcpListener::bind("127.0.0.1:0").unwrap();
        t.local_addr().unwrap().port()
    };
    let mut c = start(
        l.local_addr().unwrap().port(),
        &["--listen", &local.to_string(), "db.example:5432"],
    );
    let mut line = String::new();
    BufReader::new(c.stdout.as_mut().unwrap()).read_line(&mut line).unwrap();
    assert_eq!(line, format!("127.0.0.1:{local} -> db.example:5432\n"));
    for n in 0..2 {
        let mut client = TcpStream::connect(("127.0.0.1", local)).unwrap();
        let (line, mut s) = accept(&l);
        assert_eq!(line, "CONNECT db.example:5432 HTTP/1.1");
        s.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
        client.write_all(format!("q{n}").as_bytes()).unwrap();
        let mut b = [0; 2];
        s.read_exact(&mut b).unwrap();
        assert_eq!(b, [b'q', b'0' + n]);
        s.write_all(b"ok").unwrap();
        drop(s);
        let mut got = String::new();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        client.read_to_string(&mut got).unwrap();
        assert_eq!(got, "ok");
    }
    c.kill().unwrap();
    c.wait().unwrap();
}

#[test]
fn hosts_and_ports_cannot_carry_headers() {
    for args in [
        &["x.example\r\nX: y", "22"][..],
        &["x.example/", "22"],
        &["a b", "22"],
        &["", "22"],
        &["x.example", "0"],
        &["x.example", "65536"],
        &["x.example", "22 HTTP/1.1"],
        &["x.example", "２２"],
        &["--listen", "8080", "x.example"],
        &["--listen", "x", "x.example:22"],
        &["x.example"],
        &[],
    ] {
        // port 9 (discard)：檢查在連線前，不會連過去
        let out = start(9, args).wait_with_output().unwrap();
        assert!(!out.status.success(), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("invalid") || err.contains("usage"), "{args:?} {err}");
    }
}

//! `umbriel serve`：容器主程序
//! `umbriel relay`：資料庫轉接容器的主程序 (`control`、`attach`、`health` 共用)
//! `umbriel uplink [位址]`、`umbriel outlet [egress 的位址]`：其他主機的對外網路 (`control`、`health` 共用)；位址只在測試時給
//! `umbriel control`：core 以 `exec -i` 執行，把 stdin/stdout 接到控制 socket
//! `umbriel pipe`：core 為每條瀏覽器連線執行，把 stdin/stdout 接到 TLS 端
//! `umbriel attach <id>`：core 為每條到 dev server 的連線執行，`id` 是 umbriel 在控制通道要求的那一條
//! `umbriel health`：compose healthcheck (image 是 scratch，沒有 shell)

use std::fs::File;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;

use umbriel::{CONTROL_SOCKET, DEFAULT_DIR, TLS_SOCKET, UPSTREAM_SOCKET, outbound};

fn dir() -> PathBuf {
    std::env::var_os("UMBRIEL_DIR").map_or_else(|| DEFAULT_DIR.into(), PathBuf::from)
}

fn uplink(at: SocketAddr) -> Result<(), String> {
    block_on(outbound::uplink(&dir(), at, shutdown()))
}

fn outlet(to: &str) -> Result<(), String> {
    block_on(outbound::outlet(&dir(), to.into(), shutdown()))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["serve"] | [] => serve(),
        ["relay"] => block_on(umbriel::relay::run(&dir(), Default::default(), shutdown())),
        ["uplink"] => uplink((Ipv4Addr::UNSPECIFIED, 3128).into()),
        ["uplink", at] => at.parse().map_err(|_| format!("{at}: not an address")).and_then(uplink),
        ["outlet"] => outlet("egress-hosts:5140"),
        ["outlet", to] => outlet(to),
        ["control"] => connect(CONTROL_SOCKET).and_then(splice),
        ["pipe"] => connect(TLS_SOCKET).and_then(splice),
        ["attach", id] => attach(id),
        ["health"] => connect(CONTROL_SOCKET).map(drop),
        _ => Err("usage: umbriel serve | relay | uplink | outlet | control | pipe | attach <id> | health".to_string()),
    };
    let code = match res {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("umbriel: {e}");
            2
        }
    };
    // 立即結束：讀 stdin 的 thread 還在阻塞時也要退出 (core 才收得到 EOF)
    std::process::exit(code)
}

fn serve() -> Result<(), String> {
    block_on(umbriel::server::run(&dir(), shutdown()))
}

fn block_on(work: impl Future<Output = Result<(), String>>) -> Result<(), String> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(work)
}

/// SIGTERM (容器停止) 或 SIGINT：PID 1 沒有處理 SIGTERM 時會被忽略
async fn shutdown() {
    use tokio::signal::unix::{SignalKind, signal};
    if let Ok(mut term) = signal(SignalKind::terminate()) {
        tokio::select! {
            _ = term.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

fn connect(socket: &str) -> Result<UnixStream, String> {
    let path = dir().join(socket);
    UnixStream::connect(&path).map_err(|e| format!("{}: {e}", path.display()))
}

fn attach(id: &str) -> Result<(), String> {
    let id: u64 = id.parse().map_err(|_| "invalid id".to_string())?;
    let mut s = connect(UPSTREAM_SOCKET)?;
    s.write_all(&id.to_be_bytes()).map_err(|e| e.to_string())?;
    splice(s)
}

/// stdin → socket (結束後半關閉)、socket → stdout；socket 端結束就返回。
/// 用檔案描述符直接複製：`std::io::Stdout` 有 line buffer
fn splice(socket: UnixStream) -> Result<(), String> {
    let e = |e: std::io::Error| e.to_string();
    let mut stdin = File::from(std::io::stdin().as_fd().try_clone_to_owned().map_err(e)?);
    let mut stdout = File::from(std::io::stdout().as_fd().try_clone_to_owned().map_err(e)?);
    let mut up = socket.try_clone().map_err(e)?;
    let mut down = socket;
    std::thread::spawn(move || {
        let _ = copy(&mut stdin, &mut up);
        let _ = up.shutdown(Shutdown::Write);
    });
    copy(&mut down, &mut stdout).map_err(e)
}

fn copy(r: &mut impl Read, w: &mut impl Write) -> std::io::Result<()> {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match r.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => w.write_all(&buf[..n])?,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

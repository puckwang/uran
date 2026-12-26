//! `miranda serve`：容器主程序 (MCP over HTTP + 控制通道的 unix socket)
//! `miranda control`：core 以 `exec -i` 執行，把 stdin/stdout 接到控制 socket
//! `miranda health`：compose healthcheck (image 沒有 shell)

use std::process::ExitCode;
use std::time::Duration;

use miranda::conn::{Limits, Listener, Peer};
use miranda::relay::Relay;
use miranda::server;

const DEFAULT_LISTEN: &str = "0.0.0.0:8080";
/// 容器內 `/tmp` 為 tmpfs；agent 看不到這個 socket (不同容器、沒有共用 volume)
const DEFAULT_SOCKET: &str = "/tmp/miranda/control.sock";
/// 等待 core 回覆的上限
const CORE_TIMEOUT: Duration = Duration::from_secs(15);
/// core 沒連線時 tool 呼叫等它重新連上的上限：daemon 重啟約幾秒，重連的間隔最長 30 秒
const RECONNECT: Duration = Duration::from_secs(45);
/// 收到停止訊號後，等進行中的請求多久：等核准的請求最長 10 分鐘，引擎預設 10 秒後強制結束
const GRACE: Duration = Duration::from_secs(5);
/// 連線上限：每個 Environment (IP) 512 條 (一個等待中的 tool 或 hook 一條)，全部 2048 條
fn limits() -> Limits {
    Limits {
        total: 2048,
        per_ip: 512,
        ..Limits::default()
    }
}

fn env(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["serve"] | [] => serve().await,
        ["control"] => control().await,
        ["health"] => health().await,
        _ => Err("usage: miranda serve | control | health".to_string()),
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("miranda: {e}");
            ExitCode::from(2)
        }
    }
}

async fn serve() -> Result<(), String> {
    let listen = env("MIRANDA_LISTEN", DEFAULT_LISTEN);
    let socket = std::path::PathBuf::from(env("MIRANDA_SOCKET", DEFAULT_SOCKET));
    let relay = Relay::with_reconnect(CORE_TIMEOUT, RECONNECT);

    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let dir = socket.parent().ok_or("invalid MIRANDA_SOCKET")?;
        match std::fs::DirBuilder::new().mode(0o700).create(dir) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(format!("{}: {e}", dir.display())),
            _ => {}
        }
        let _ = std::fs::remove_file(&socket);
        let listener = tokio::net::UnixListener::bind(&socket).map_err(|e| format!("{}: {e}", socket.display()))?;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("{}: {e}", socket.display()))?;
        let relay = relay.clone();
        tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => {
                        let (r, w) = stream.into_split();
                        let relay = relay.clone();
                        tokio::spawn(async move { relay.attach(r, w).await });
                    }
                    // 例如 fd 用完：稍等再試
                    Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                }
            }
        });
    }

    let tcp = tokio::net::TcpListener::bind(&listen)
        .await
        .map_err(|e| format!("{listen}: {e}"))?;
    eprintln!("miranda: listening on {listen}");
    // 來源 IP：core 確認在容器內執行的 tool (checklist_gen) 來自 agent 所屬 Environment 的容器
    let (stopping, stopped) = tokio::sync::oneshot::channel();
    let served = axum::serve(
        Listener::new(tcp, limits()),
        server::router(relay).into_make_service_with_connect_info::<Peer>(),
    )
    .with_graceful_shutdown(async move {
        shutdown().await;
        let _ = stopping.send(());
    });
    tokio::select! {
        r = served => r.map_err(|e| e.to_string()),
        () = async {
            if stopped.await.is_err() {
                std::future::pending::<()>().await;
            }
            tokio::time::sleep(GRACE).await;
        } => {
            eprintln!("miranda: requests are still open after {}s; closing them", GRACE.as_secs());
            Ok(())
        }
    }
}

/// SIGTERM (容器停止) 或 SIGINT：PID 1 沒有處理 SIGTERM 時會被忽略，要等到逾時被 kill
async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(unix)]
async fn control() -> Result<(), String> {
    let socket = env("MIRANDA_SOCKET", DEFAULT_SOCKET);
    let stream = tokio::net::UnixStream::connect(&socket)
        .await
        .map_err(|e| format!("{socket}: {e}"))?;
    let (mut sr, mut sw) = stream.into_split();
    let mut stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    // 任一方向結束 (core 關閉 stdin、miranda 重啟) 就結束，core 會重新連線
    tokio::select! {
        r = tokio::io::copy(&mut stdin, &mut sw) => r.map(|_| ()),
        r = tokio::io::copy(&mut sr, &mut stdout) => r.map(|_| ()),
    }
    .map_err(|e| e.to_string())
}

#[cfg(not(unix))]
async fn control() -> Result<(), String> {
    Err("control requires unix sockets".into())
}

async fn health() -> Result<(), String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let port = env("MIRANDA_LISTEN", DEFAULT_LISTEN)
        .rsplit(':')
        .next()
        .unwrap_or("8080")
        .to_string();
    let check = async {
        let mut s = tokio::net::TcpStream::connect(format!("127.0.0.1:{port}")).await.ok()?;
        s.write_all(b"GET /healthz HTTP/1.0\r\nHost: localhost\r\n\r\n")
            .await
            .ok()?;
        let mut buf = [0u8; 16];
        let n = s.read(&mut buf).await.ok()?;
        buf[..n].windows(3).any(|w| w == b"200").then_some(())
    };
    tokio::time::timeout(Duration::from_secs(3), check)
        .await
        .ok()
        .flatten()
        .ok_or_else(|| "unhealthy".to_string())
}

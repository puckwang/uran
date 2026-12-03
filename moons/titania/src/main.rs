//! `titania serve`：容器主程序 (控制通道的 unix socket；init 後提供 HTTPS)
//! `titania control`：core 以 `exec -i` 執行，把 stdin/stdout 接到控制 socket
//! `titania pipe`：core 為每條瀏覽器連線執行，把 stdin/stdout 接到 HTTPS (`127.0.0.1:8443`)
//! `titania health`：compose healthcheck (image 是 scratch，沒有 shell)

use std::process::ExitCode;
use std::time::Duration;

use titania::server::{Options, run};
use titania::{CORE_TIMEOUT, DEFAULT_LISTEN, DEFAULT_SOCKET, DEFAULT_WEB};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};

fn env(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["serve"] | [] => serve().await,
        ["control"] => control().await,
        ["pipe"] => pipe().await,
        ["health"] => health().await,
        _ => Err("usage: titania serve | control | pipe | health".to_string()),
    };
    let code = match res {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("titania: {e}");
            2
        }
    };
    // 立即結束：tokio 的 stdin 在背景 thread 阻塞讀取，正常返回時 runtime 會等它，
    // `control`、`pipe` 在對方 (serve、TLS 連線) 結束後就不會退出 (core 收不到 EOF、無法重連)
    let _ = std::io::Write::flush(&mut std::io::stdout());
    std::process::exit(code)
}

async fn serve() -> Result<(), String> {
    let opts = Options {
        socket: env("TITANIA_SOCKET", DEFAULT_SOCKET).into(),
        web: env("TITANIA_WEB", DEFAULT_WEB).into(),
        listen: env("TITANIA_LISTEN", DEFAULT_LISTEN),
        core_timeout: CORE_TIMEOUT,
    };
    run(opts, None, shutdown()).await
}

/// SIGTERM (容器停止) 或 SIGINT：PID 1 沒有處理 SIGTERM 時會被忽略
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

/// stdin → `w` (結束後關閉寫入端)、`r` → stdout；任一方向出錯或對方關閉讀取端就結束
async fn splice<R, W>(mut r: R, mut w: W) -> Result<(), String>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let up = async {
        tokio::io::copy(&mut stdin, &mut w).await?;
        // 對方 (瀏覽器、core) 結束送出：半關閉，繼續把回應讀完
        w.shutdown().await?;
        std::future::pending::<std::io::Result<()>>().await
    };
    let down = async {
        tokio::io::copy(&mut r, &mut stdout).await?;
        stdout.flush().await
    };
    tokio::select! {
        r = up => r,
        r = down => r,
    }
    .map_err(|e| e.to_string())
}

#[cfg(unix)]
async fn control() -> Result<(), String> {
    let socket = env("TITANIA_SOCKET", DEFAULT_SOCKET);
    let stream = tokio::net::UnixStream::connect(&socket)
        .await
        .map_err(|e| format!("{socket}: {e}"))?;
    let (r, w) = stream.into_split();
    splice(r, w).await
}

#[cfg(not(unix))]
async fn control() -> Result<(), String> {
    Err("control requires unix sockets".into())
}

async fn pipe() -> Result<(), String> {
    let listen = env("TITANIA_LISTEN", DEFAULT_LISTEN);
    let stream = tokio::time::timeout(Duration::from_secs(5), tokio::net::TcpStream::connect(&listen))
        .await
        .map_err(|_| format!("{listen}: timed out"))?
        .map_err(|e| format!("{listen}: {e}"))?;
    let (r, w) = stream.into_split();
    splice(r, w).await
}

/// 控制 socket 存在且可以連線 (init 之前的連線不佔用通道，不會擋住 core)
async fn health() -> Result<(), String> {
    #[cfg(unix)]
    {
        let socket = env("TITANIA_SOCKET", DEFAULT_SOCKET);
        let connect = tokio::net::UnixStream::connect(&socket);
        match tokio::time::timeout(Duration::from_secs(3), connect).await {
            Ok(Ok(_)) => Ok(()),
            _ => Err("unhealthy".into()),
        }
    }
    #[cfg(not(unix))]
    Err("health requires unix sockets".into())
}

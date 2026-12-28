use std::error::Error;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use portia::audit::Audit;
use portia::config::Config;
use portia::conn::{Limits, Listener, Peer};
use portia::{AppState, app};
use tracing_subscriber::EnvFilter;

const DEFAULT_CONFIG: &str = "portia.toml";

fn main() -> ExitCode {
    // 程式 log 走 stderr；stdout 保留給稽核紀錄
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .init();

    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// 收到停止訊號後，等進行中的連線多久 (引擎預設 10 秒後強制結束，要留時間寫完稽核)
const GRACE: Duration = Duration::from_secs(8);
/// 之後等稽核紀錄寫完的上限
const FLUSH: Duration = Duration::from_millis(1500);
const _: () = assert!(GRACE.as_millis() + FLUSH.as_millis() < 10_000);

fn run() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1).peekable();
    if args.next_if(|a| a == "health").is_some() {
        let cfg = load_config(args)?;
        return Ok(runtime()?.block_on(health(&cfg))?);
    }
    if args.next_if(|a| a == "latest").is_some() {
        let before = args.next().ok_or("latest needs a UTC time")?;
        if let Some(extra) = args.next() {
            return Err(format!("unknown argument: {extra}").into());
        }
        println!("{}", runtime()?.block_on(portia::latest::claude_code(&before))?);
        return Ok(());
    }
    let cfg = load_config(args)?;
    // 稽核寫入與伺服器各用一個 runtime：關閉伺服器的 runtime 會丟棄仍在傳送的連線，
    // 這些下載在丟棄時送出稽核 (`stream-interrupted`)，再由另一個 runtime 寫完
    let writing = runtime()?;
    let (audit, writer) = {
        let _guard = writing.enter();
        Audit::spawn(&cfg.audit)?
    };
    let state = AppState::new(&cfg, audit)?;
    let serving = runtime()?;
    let (stopping, stopped) = tokio::sync::oneshot::channel();
    let served = serving.block_on(async {
        tokio::select! {
            r = serve(&cfg, state, stopping) => r,
            () = async {
                // 還沒收到訊號就結束 (啟動失敗)：由另一邊回報
                if stopped.await.is_err() {
                    std::future::pending::<()>().await;
                }
                tokio::time::sleep(GRACE).await;
            } => {
                tracing::warn!("connections are still open after {}s; closing them", GRACE.as_secs());
                Ok(())
            }
        }
    });
    serving.shutdown_background();
    served?;

    // 所有連線結束後，等稽核紀錄寫完
    writing
        .block_on(async { tokio::time::timeout(FLUSH, writer).await })
        .map_err(|_| "audit records were not all written before exit")??;
    Ok(())
}

fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread().enable_all().build()
}

async fn serve(
    cfg: &Config,
    state: AppState,
    stopping: tokio::sync::oneshot::Sender<()>,
) -> Result<(), Box<dyn Error>> {
    let (stop, stopped) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        shutdown().await;
        let _ = stopping.send(());
        let _ = stop.send(true);
    });
    let listener = Listener::new(
        tokio::net::TcpListener::bind(&cfg.server.listen).await?,
        Limits::default(),
    );
    let tls = match (&cfg.server.tls_cert, &cfg.server.tls_key) {
        (Some(cert), Some(key)) => Some(portia::tls::server_config(cert, key)?),
        _ => None,
    };
    let ip = listener.local_addr()?.ip();
    let mut listeners = Vec::new();
    // registry 主機的 port：設定檢查過，有 TLS 的 port 時一定有憑證
    for (ports, tls) in [
        (&cfg.server.registry_tls_ports, tls.clone()),
        (&cfg.server.registry_http_ports, None),
    ] {
        for port in ports {
            let tcp = tokio::net::TcpListener::bind((ip, *port))
                .await
                .map_err(|e| format!("registry port {port}: {e}"))?;
            listeners.push((listener.also(tcp), tls.clone()));
        }
    }
    listeners.insert(0, (listener, tls));

    let app = app(state);
    let mut serving = tokio::task::JoinSet::new();
    for (listener, tls) in listeners {
        let scheme = if tls.is_some() { "https" } else { "http" };
        tracing::info!(
            "portia {} listening on {scheme}://{}",
            env!("CARGO_PKG_VERSION"),
            listener.local_addr()?
        );
        let app = match &tls {
            Some(_) => app.clone().layer(axum::Extension(portia::OverTls)),
            None => app.clone(),
        };
        let make = app.into_make_service_with_connect_info::<Peer>();
        let mut stopped = stopped.clone();
        let stop = async move {
            let _ = stopped.wait_for(|s| *s).await;
        };
        match tls {
            Some(tls) => {
                let listener = portia::tls::TlsListener::new(listener, tls)?;
                serving.spawn(async move { axum::serve(listener, make).with_graceful_shutdown(stop).await });
            }
            None => {
                serving.spawn(async move { axum::serve(listener, make).with_graceful_shutdown(stop).await });
            }
        }
    }
    while let Some(done) = serving.join_next().await {
        done??;
    }
    Ok(())
}

/// `portia health` (compose healthcheck；image 沒有 shell)：本機的 `/healthz` 回 200 才算健康。
async fn health(cfg: &Config) -> Result<(), String> {
    let mut addr: SocketAddr = cfg
        .server
        .listen
        .parse()
        .map_err(|e| format!("server.listen {}: {e}", cfg.server.listen))?;
    if addr.ip().is_unspecified() {
        addr.set_ip(if addr.is_ipv4() {
            Ipv4Addr::LOCALHOST.into()
        } else {
            Ipv6Addr::LOCALHOST.into()
        });
    }
    let scheme = if cfg.server.tls_cert.is_some() { "https" } else { "http" };
    // 憑證簽給 `server.public_url` 的名稱，這裡以 IP 連自己：不驗證憑證 (不送任何憑證或秘密，只看狀態碼)
    let resp = reqwest::Client::builder()
        .no_proxy()
        .danger_accept_invalid_certs(true)
        .timeout(Duration::from_secs(3))
        .build()
        .map_err(|e| e.to_string())?
        .get(format!("{scheme}://{addr}/healthz"))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if resp.status() == reqwest::StatusCode::OK {
        Ok(())
    } else {
        Err(format!("unhealthy: {}", resp.text().await.unwrap_or_default()))
    }
}

/// `--config <path>` > `PORTIA_CONFIG` > `./portia.toml` (不存在則用預設值)
fn load_config(mut args: impl Iterator<Item = String>) -> Result<Config, String> {
    let mut explicit = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => explicit = Some(PathBuf::from(args.next().ok_or("--config needs a path")?)),
            "-h" | "--help" => {
                println!("usage: portia [health] [--config <path>] | portia latest <UTC time>");
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    let explicit = explicit.or_else(|| std::env::var_os("PORTIA_CONFIG").map(PathBuf::from));

    match explicit {
        Some(path) => Config::load(&path),
        None if PathBuf::from(DEFAULT_CONFIG).exists() => Config::load(DEFAULT_CONFIG.as_ref()),
        None => {
            tracing::warn!("no config file; using defaults");
            Ok(Config::default())
        }
    }
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {}
        () = term => {}
    }
    tracing::info!("shutting down");
}

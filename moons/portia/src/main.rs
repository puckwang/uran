use std::error::Error;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use portia::audit::Audit;
use portia::config::Config;
use portia::{AppState, app};
use tracing_subscriber::EnvFilter;

const DEFAULT_CONFIG: &str = "portia.toml";

#[tokio::main]
async fn main() -> ExitCode {
    // 程式 log 走 stderr；stdout 保留給稽核紀錄
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .init();

    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("{e}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    let cfg = load_config()?;
    let (audit, writer) = Audit::spawn(&cfg.audit)?;
    let state = AppState::new(&cfg, audit)?;

    let listener = tokio::net::TcpListener::bind(&cfg.server.listen).await?;
    match (&cfg.server.tls_cert, &cfg.server.tls_key) {
        (Some(cert), Some(key)) => {
            let tls = portia::tls::server_config(cert, key)?;
            tracing::info!(
                "portia {} listening on https://{}",
                env!("CARGO_PKG_VERSION"),
                cfg.server.listen
            );
            axum::serve(
                portia::tls::TlsListener::new(listener, tls)?,
                app(state).into_make_service_with_connect_info::<portia::tls::TlsPeer>(),
            )
            .with_graceful_shutdown(shutdown())
            .await?;
        }
        _ => {
            tracing::info!(
                "portia {} listening on {}",
                env!("CARGO_PKG_VERSION"),
                cfg.server.listen
            );
            axum::serve(listener, app(state).into_make_service_with_connect_info::<SocketAddr>())
                .with_graceful_shutdown(shutdown())
                .await?;
        }
    }

    // 所有連線結束後，等稽核紀錄寫完
    writer.await?;
    Ok(())
}

/// `--config <path>` > `PORTIA_CONFIG` > `./portia.toml` (不存在則用預設值)
fn load_config() -> Result<Config, String> {
    let mut args = std::env::args().skip(1);
    let mut explicit = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => explicit = Some(PathBuf::from(args.next().ok_or("--config needs a path")?)),
            "-h" | "--help" => {
                println!("usage: portia [--config <path>]");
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

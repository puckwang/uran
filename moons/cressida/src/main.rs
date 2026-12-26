//! `cressida serve`：容器主程序 (每天更新漏洞資料)
//! `cressida scan`、`cressida info`：core 以 `exec -i` 執行，stdin 與 stdout 都是一份 JSON
//! `cressida health`：compose healthcheck

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use cressida::lookup::Endpoints;
use cressida::scan::{MAX_INPUT, Scanner};
use cressida::{db, info};
use serde::de::DeserializeOwned;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const DATA: &str = "/data";
const HEARTBEAT: &str = "/tmp/alive";
const BEAT: Duration = Duration::from_secs(20);

fn scanner() -> Scanner {
    Scanner {
        bin: "/usr/bin/osv-scanner".into(),
        data: DATA.into(),
        work: "/tmp".into(),
        at: Endpoints::default(),
    }
}

async fn read<T: DeserializeOwned>() -> Result<T, String> {
    let mut raw = Vec::new();
    tokio::io::stdin()
        .take(MAX_INPUT + 1)
        .read_to_end(&mut raw)
        .await
        .map_err(|e| e.to_string())?;
    if raw.len() as u64 > MAX_INPUT {
        return Err("input too large".into());
    }
    serde_json::from_slice(&raw).map_err(|e| format!("invalid input: {e}"))
}

async fn write(v: &impl serde::Serialize) -> Result<(), String> {
    let raw = serde_json::to_vec(v).map_err(|e| e.to_string())?;
    let mut out = tokio::io::stdout();
    out.write_all(&raw).await.map_err(|e| e.to_string())?;
    out.flush().await.map_err(|e| e.to_string())
}

async fn serve() -> Result<(), String> {
    let data = PathBuf::from(DATA);
    let at = Endpoints::default();
    tokio::spawn(async move {
        let mut wait = Duration::from_secs(60);
        loop {
            // 失敗時由 1 分鐘開始加倍，最長 1 小時
            let ok = db::refresh(&data, &at.osv).await;
            wait = if ok {
                Duration::from_secs(60)
            } else {
                (wait * 2).min(Duration::from_secs(3600))
            };
            tokio::time::sleep(if ok { Duration::from_secs(1800) } else { wait }).await;
        }
    });
    let mut term =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).map_err(|e| e.to_string())?;
    loop {
        tokio::fs::write(HEARTBEAT, "").await.map_err(|e| e.to_string())?;
        tokio::select! {
            _ = tokio::time::sleep(BEAT) => {}
            _ = term.recv() => return Ok(()),
            _ = tokio::signal::ctrl_c() => return Ok(()),
        }
    }
}

fn health() -> Result<(), String> {
    let modified = std::fs::metadata(HEARTBEAT)
        .and_then(|m| m.modified())
        .map_err(|_| "not running")?;
    if modified.elapsed().unwrap_or_default() > BEAT * 3 {
        return Err("not responding".into());
    }
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["serve"] | [] => serve().await,
        ["health"] => health(),
        ["scan"] => match read().await {
            Ok(input) => match scanner().scan(input).await {
                Ok(r) => write(&r).await,
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        },
        ["info"] => match read().await {
            Ok(q) => match info::info(&scanner(), q).await {
                Ok(r) => write(&r).await,
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        },
        _ => Err("usage: cressida serve | health | scan | info".into()),
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("cressida: {e}");
            ExitCode::from(2)
        }
    }
}

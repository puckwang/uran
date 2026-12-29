//! prospero：Uran System 的稽核報表與 collector 健康檢查。
//!
//! ```text
//! prospero report [--since today|week|all|YYYY-MM-DD] [--until YYYY-MM-DD] [--tz +HHMM]
//!                 [--section summary,tools,bash,rejected,prompts,hosts,denied,packages,worker,requests] [--limit N] [--json]
//!                 [--worker-stdin] [--worker-unreadable]
//! prospero records --kind summary|tools|rejected|hosts|packages --days N [--q TEXT] [--agent NAME] [--outcome failed|blocked|denied] [--page N] [--size N] --secrets-stdin
//! prospero health [HOST:PORT]
//! ```

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use prospero::report::{Dirs, Report, Section};
use prospero::time;

const USAGE: &str = "usage: prospero report [--since today|week|all|YYYY-MM-DD] [--until YYYY-MM-DD] [--tz +HHMM] \
[--section LIST] [--limit N] [--json] [--worker-stdin] [--worker-unreadable]\n       prospero records --kind KIND --days N [--q TEXT] [--agent NAME] [--outcome failed|blocked|denied] [--page N] [--size 20|50|100] --secrets-stdin\n       prospero health [HOST:PORT]";

#[derive(Debug, PartialEq)]
struct ReportArgs {
    since: String,
    until: Option<String>,
    offset_s: i64,
    sections: Vec<Section>,
    limit: usize,
    json: bool,
    /// uran worker 的稽核 JSONL 由 stdin 傳入
    worker_stdin: bool,
    /// uran 讀不到 worker 稽核 (權限不足)：報表明示
    worker_unreadable: bool,
}

fn parse_report(args: &[String]) -> Result<ReportArgs, String> {
    let mut r = ReportArgs {
        since: "today".into(),
        until: None,
        offset_s: 0,
        sections: Section::DEFAULT.to_vec(),
        limit: 20,
        json: false,
        worker_stdin: false,
        worker_unreadable: false,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--since" => r.since = value()?,
            "--until" => r.until = Some(value()?),
            "--tz" => {
                let v = value()?;
                r.offset_s = time::parse_offset(&v).ok_or_else(|| format!("invalid --tz {v:?}"))?;
            }
            "--section" => {
                let v = value()?;
                r.sections = v
                    .split(',')
                    .map(|s| Section::parse(s).ok_or_else(|| format!("unknown section {s:?}")))
                    .collect::<Result<_, _>>()?;
            }
            "--limit" => {
                let v = value()?;
                r.limit = v
                    .parse()
                    .ok()
                    .filter(|n| (1..=10_000).contains(n))
                    .ok_or_else(|| format!("invalid --limit {v:?}"))?;
            }
            "--json" => r.json = true,
            "--worker-stdin" => r.worker_stdin = true,
            "--worker-unreadable" => r.worker_unreadable = true,
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(r)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn dir(var: &str, default: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

fn report(args: &[String]) -> Result<(), String> {
    let a = parse_report(args)?;
    let now = now_ms();
    let range = time::range(&a.since, a.until.as_deref(), now, a.offset_s)
        .ok_or_else(|| format!("invalid range: --since {:?} --until {:?}", a.since, a.until))?;
    let mut data = prospero::report::load(&dirs(), range)?;
    if a.worker_stdin {
        prospero::report::load_worker(std::io::stdin().lock(), range, &mut data)?;
    }
    if a.worker_unreadable {
        data.missing.push("worker (未讀取)".into());
    }
    let r = Report {
        range,
        offset_s: a.offset_s,
        limit: a.limit,
    };
    let out = if a.json {
        prospero::report::escape_json_output(
            &serde_json::to_string_pretty(&r.json(&data, &a.sections)).map_err(|e| e.to_string())?,
        ) + "\n"
    } else {
        r.markdown(&data, &a.sections)
    };
    std::io::stdout().write_all(out.as_bytes()).map_err(|e| e.to_string())
}

fn dirs() -> Dirs {
    Dirs {
        claude: dir("PROSPERO_CLAUDE_DIR", "/var/log/prospero/claude"),
        egress: dir("PROSPERO_EGRESS_DIR", "/var/log/prospero/egress"),
        portia: dir("PROSPERO_PORTIA_DIR", "/var/log/portia"),
    }
}

/// 逐筆紀錄 (WebUI)：篩選與分頁在這裡做
fn records(args: &[String]) -> Result<(), String> {
    use prospero::records::{MAX_SECRETS_INPUT, Secrets};
    let a = prospero::records::parse(args)?;
    // 秘密 (必要)：讀到上限 + 1 位元組，超過或格式不符時拒絕
    let mut input = Vec::new();
    std::io::stdin()
        .lock()
        .take(MAX_SECRETS_INPUT + 1)
        .read_to_end(&mut input)
        .map_err(|e| e.to_string())?;
    let secrets = Secrets::parse(&input)?;
    let range = prospero::records::range(a.days, now_ms());
    let data = prospero::report::load(&dirs(), range)?;
    std::io::stdout()
        .write_all(prospero::records::render(&data, &a, &secrets, range).as_bytes())
        .map_err(|e| e.to_string())
}

/// collector health_check extension 回 200 才算健康 (供 compose healthcheck；image 沒有 shell)。
fn health(args: &[String]) -> Result<(), String> {
    let addr: SocketAddr = args
        .first()
        .map_or("127.0.0.1:13133", String::as_str)
        .parse()
        .map_err(|e| format!("{e}"))?;
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(|e| e.to_string())?;
    s.write_all(b"GET / HTTP/1.0\r\n\r\n").map_err(|e| e.to_string())?;
    let mut buf = [0u8; 32];
    let n = s.read(&mut buf).map_err(|e| e.to_string())?;
    let head = String::from_utf8_lossy(&buf[..n]);
    if head.starts_with("HTTP/1.") && head.get(9..12) == Some("200") {
        Ok(())
    } else {
        Err(format!("unhealthy: {}", head.lines().next().unwrap_or("")))
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("report") => report(&args[1..]),
        Some("records") => records(&args[1..]),
        Some("health") => health(&args[1..]),
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn defaults() {
        let r = parse_report(&[]).unwrap();
        assert_eq!(r.since, "today");
        assert_eq!(r.offset_s, 0);
        assert_eq!(r.sections, Section::DEFAULT);
        assert_eq!(r.limit, 20);
        assert!(!r.json);
    }

    #[test]
    fn all_options() {
        let r = parse_report(&args(&[
            "--since",
            "week",
            "--until",
            "2026-11-04",
            "--tz",
            "+0800",
            "--section",
            "bash,denied",
            "--limit",
            "5",
            "--json",
        ]))
        .unwrap();
        assert_eq!(r.since, "week");
        assert_eq!(r.until.as_deref(), Some("2026-11-04"));
        assert_eq!(r.offset_s, 28_800);
        assert_eq!(r.sections, [Section::Bash, Section::Denied]);
        assert_eq!(r.limit, 5);
        assert!(r.json);
    }

    #[test]
    fn invalid_options() {
        for bad in [
            &["--tz", "8"][..],
            &["--section", "bash,nope"],
            &["--limit", "0"],
            &["--limit", "x"],
            &["--since"],
            &["--bogus"],
        ] {
            assert!(parse_report(&args(bad)).is_err(), "{bad:?}");
        }
    }
}

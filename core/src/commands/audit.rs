//! `uran audit`：以 Prospero 的報表程式讀取稽核 volume (唯讀、無網路的 `audit-report` 容器)。
//!
//! 參數原樣交給 `prospero report`；未指定 `--tz` 時帶入主機時區 (`date +%z`)，
//! 讓「今天」「本週」以主機的當地時間計算。

use std::process::{ExitCode, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use super::Context;
use crate::error::{Error, Result};
use crate::process;

pub const REPORT_SERVICE: &str = "audit-report";

pub(super) fn report_args(args: &[String], tz: Option<String>) -> Result<Vec<String>> {
    // `uran audit --utc`：audit 之後的參數都交給報表，--utc 在這裡轉成 --tz +0000 (與 --tz 同時給時拒絕)
    let utc = args.iter().any(|a| a == "--utc");
    if utc && args.iter().any(|a| a == "--tz" || a.starts_with("--tz=")) {
        return Err(Error::new("--utc and --tz cannot be combined"));
    }
    let args: Vec<String> = args.iter().filter(|a| *a != "--utc").cloned().collect();
    let tz = if utc { Some("+0000".to_string()) } else { tz };
    let mut out = Vec::with_capacity(args.len() + 2);
    if !args.iter().any(|a| a == "--tz")
        && let Some(tz) = tz
    {
        out.extend(["--tz".to_string(), tz]);
    }
    out.extend(args.iter().cloned());
    Ok(out)
}

/// 一次性報表容器的名稱 (每次不同；逾時時以名稱移除)
pub fn report_name() -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    format!(
        "uran-report-{}-{}-{}",
        std::process::id(),
        crate::time::now_ms(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

/// `compose run` 的固定參數 (`--name` 讓逾時時能移除容器：`--rm` 由 compose client 處理，client 被終止時容器會留下)
pub fn report_run_args<'a>(name: &'a str, entrypoint: Option<&'a str>) -> Vec<&'a str> {
    let mut a = vec!["run", "--rm", "--no-deps", "-T", "--name", name];
    if let Some(e) = entrypoint {
        a.extend(["--entrypoint", e]);
    }
    a.push(REPORT_SERVICE);
    a
}

/// 執行一次性的報表容器並擷取 stdout (時間與位元組上限，見 [`process::capture`])；
/// `input` 寫入容器的 stdin。失敗或逾時時以名稱強制移除容器 (不留下殘留的報表容器)。
pub(super) fn capture_report(
    ctx: &Context,
    entrypoint: Option<&str>,
    args: &[String],
    input: Option<&[u8]>,
    timeout: Duration,
    max: usize,
) -> Option<Vec<u8>> {
    let engine = ctx.engine.get()?;
    let name = report_name();
    let mut cmd = engine.compose();
    cmd.args(report_run_args(&name, entrypoint)).args(args);
    let out = process::capture(&mut cmd, input, timeout, max);
    if out.is_none() {
        process::succeeds_within(engine.cli().args(["rm", "-f", &name]), Duration::from_secs(15));
    }
    out
}

pub fn run(ctx: &Context, args: &[String]) -> Result<ExitCode> {
    let status = ctx
        .engine()?
        .compose()
        .args(["run", "--rm", "--no-deps", "-T", REPORT_SERVICE])
        .args(report_args(args, Some(crate::time::display_tz()))?)
        .stdin(Stdio::null())
        .status()
        .map_err(|e| Error::io("failed to run audit-report", e))?;
    Ok(match status.code() {
        Some(0) => ExitCode::SUCCESS,
        Some(code) => ExitCode::from(code.clamp(1, 255) as u8),
        None => ExitCode::FAILURE,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_containers_are_named_so_they_can_be_removed() {
        let (a, b) = (report_name(), report_name());
        assert_ne!(a, b);
        assert!(a.starts_with("uran-report-"));
        assert!(a.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'));
        assert_eq!(
            report_run_args(&a, Some("/prospero")),
            [
                "run",
                "--rm",
                "--no-deps",
                "-T",
                "--name",
                &a,
                "--entrypoint",
                "/prospero",
                REPORT_SERVICE
            ]
        );
        assert_eq!(
            report_run_args(&a, None),
            ["run", "--rm", "--no-deps", "-T", "--name", &a, REPORT_SERVICE]
        );
    }

    #[test]
    fn tz_is_added_only_when_missing() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            report_args(&args(&["--since", "week"]), Some("+0800".into())).unwrap(),
            args(&["--tz", "+0800", "--since", "week"])
        );
        assert_eq!(
            report_args(&args(&["--tz", "+0000"]), Some("+0800".into())).unwrap(),
            args(&["--tz", "+0000"])
        );
        assert_eq!(report_args(&args(&["--json"]), None).unwrap(), args(&["--json"]));
        assert!(report_args(&args(&["--tz", "+0800", "--utc"]), None).is_err());
        assert!(report_args(&args(&["--utc", "--tz=+0800"]), None).is_err());
        assert_eq!(
            report_args(&args(&["--utc", "--since", "week"]), Some("+0800".into())).unwrap(),
            args(&["--tz", "+0000", "--since", "week"])
        );
    }
}

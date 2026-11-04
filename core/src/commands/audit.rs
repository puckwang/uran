//! `uran audit`：以 Prospero 的報表程式讀取稽核 volume (唯讀、無網路的 `audit-report` 容器)。
//!
//! 參數原樣交給 `prospero report`；未指定 `--tz` 時帶入主機時區 (`date +%z`)，
//! 讓「今天」「本週」以主機的當地時間計算。

use std::process::{ExitCode, Stdio};

use super::Context;
use crate::error::{Error, Result};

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

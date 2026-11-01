//! uran：Uran System 的 CLI，在主機上控制沙箱環境。
//!
//! 目前只有骨架，子指令依 `docs/adr/0001-uran-architecture.md` 的 P0 範圍逐步加入。

use std::ffi::OsString;
use std::process::ExitCode;

const USAGE: &str = "usage: uran [--help | --version]";

/// 解析參數後的動作。
#[derive(Debug, PartialEq, Eq)]
enum Action {
    Help,
    Version,
}

/// 解析命令列參數 (不含程式名稱)；無法辨識時回傳錯誤訊息。
///
/// 以 `OsString` 接收，非 UTF-8 參數回傳錯誤而非 panic。
fn parse<I: IntoIterator<Item = OsString>>(args: I) -> Result<Action, String> {
    let mut args = args.into_iter();
    let action = match args.next() {
        None => Action::Help,
        Some(arg) => match arg.to_str() {
            Some("-h" | "--help") => Action::Help,
            Some("-V" | "--version") => Action::Version,
            _ => return Err(format!("unknown argument: {}", arg.to_string_lossy())),
        },
    };
    match args.next() {
        None => Ok(action),
        Some(extra) => Err(format!("unexpected argument: {}", extra.to_string_lossy())),
    }
}

fn main() -> ExitCode {
    match parse(std::env::args_os().skip(1)) {
        Ok(Action::Help) => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(Action::Version) => {
            println!("uran {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("error: {message}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn no_argument_shows_help() {
        assert_eq!(parse(args(&[])), Ok(Action::Help));
    }

    #[test]
    fn help_and_version_flags() {
        assert_eq!(parse(args(&["-h"])), Ok(Action::Help));
        assert_eq!(parse(args(&["--help"])), Ok(Action::Help));
        assert_eq!(parse(args(&["-V"])), Ok(Action::Version));
        assert_eq!(parse(args(&["--version"])), Ok(Action::Version));
    }

    #[test]
    fn unknown_or_extra_argument_is_rejected() {
        assert_eq!(parse(args(&["claude"])), Err("unknown argument: claude".into()));
        assert_eq!(parse(args(&["--HELP"])), Err("unknown argument: --HELP".into()));
        assert_eq!(parse(args(&["-V", "x"])), Err("unexpected argument: x".into()));
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_argument_is_rejected_without_panic() {
        use std::os::unix::ffi::OsStringExt;
        let invalid = OsString::from_vec(vec![b'-', 0xff]);
        assert_eq!(parse([invalid]), Err("unknown argument: -\u{fffd}".into()));
    }
}

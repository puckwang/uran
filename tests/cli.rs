//! 以實際執行 binary 的方式驗證 CLI 的輸出與 exit code。

use std::process::{Command, Output};

fn uran(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_uran"))
        .args(args)
        .output()
        .expect("failed to run uran")
}

#[test]
fn version_prints_package_version() {
    let out = uran(&["--version"]);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("uran {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn help_prints_usage() {
    let out = uran(&["--help"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("usage: uran"));
}

#[test]
fn unknown_argument_exits_with_2() {
    let out = uran(&["no-such-command"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown argument: no-such-command"));
}

#[cfg(unix)]
#[test]
fn non_utf8_argument_exits_with_2() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    let out = Command::new(env!("CARGO_BIN_EXE_uran"))
        .arg(OsString::from_vec(vec![0xff]))
        .output()
        .expect("failed to run uran");
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown argument"));
}

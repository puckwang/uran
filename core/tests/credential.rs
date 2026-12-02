//! `agent/git-credential-env.sh` 的繞過測試：token 只能交給 `https://github.com`。

#![cfg(unix)]

use std::io::Write;
use std::process::{Command, Stdio};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../runtime/agent/git-credential-env.sh");
const TOKEN: &str = "github_pat_test";

fn helper(action: &str, input: &str, token: Option<&str>) -> String {
    let mut cmd = Command::new("bash");
    cmd.arg(SCRIPT).arg(action).env_clear().env("PATH", "/usr/bin:/bin");
    if let Some(t) = token {
        cmd.env("GITHUB_TOKEN", t);
    }
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    // store/erase 時 helper 不讀 stdin 就結束 (設計如此)，寫入可能遇到 BrokenPipe；其他錯誤仍視為失敗
    match child.stdin.take().unwrap().write_all(input.as_bytes()) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {}
        Err(e) => panic!("write to helper: {e}"),
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn github_https_gets_token() {
    let out = helper("get", "protocol=https\nhost=github.com\n\n", Some(TOKEN));
    assert_eq!(out, format!("username=x-access-token\npassword={TOKEN}\n"));
}

#[test]
fn other_hosts_protocols_and_variants_get_nothing() {
    for (proto, host) in [
        ("http", "github.com"),
        ("HTTPS", "github.com"),
        ("ssh", "github.com"),
        ("https", "GitHub.com"),
        ("https", "GITHUB.COM"),
        ("https", "github.com:443"),
        ("https", "github.com."),
        ("https", "github.com.evil.com"),
        ("https", "evil.github.com"),
        ("https", "api.github.com"),
        ("https", "gist.github.com"),
        ("https", "evil.com"),
        ("https", "user@github.com"),
        ("https", "github%2ecom"),
        ("https", " github.com"),
        ("https", ""),
    ] {
        let input = format!("protocol={proto}\nhost={host}\n\n");
        assert_eq!(helper("get", &input, Some(TOKEN)), "", "{proto}://{host}");
    }
}

#[test]
fn later_lines_cannot_override_after_blank_line() {
    // 空行代表輸入結束，之後的 host 不得被採用
    let input = "protocol=https\nhost=evil.com\n\nhost=github.com\n";
    assert_eq!(helper("get", input, Some(TOKEN)), "");
}

#[test]
fn store_erase_and_missing_token_output_nothing() {
    let input = "protocol=https\nhost=github.com\n\n";
    assert_eq!(helper("store", input, Some(TOKEN)), "");
    assert_eq!(helper("erase", input, Some(TOKEN)), "");
    assert_eq!(helper("get", input, None), "");
    assert_eq!(helper("get", input, Some("")), "");
}

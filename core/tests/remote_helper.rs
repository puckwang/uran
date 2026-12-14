//! `agent/git-remote-uran.sh` 的繞過測試：`git push` 只能把本機分支推到同名的分支，經 uran 的 MCP `push`
//! (分支規則與核准由 uran 判斷)；刪除、tag、改名、其他 ref、不合法的分支與 agent 名稱都在送出前拒絕。
//! 需要 git、jq (agent image 內都有)；沒有 jq 時略過 (`URAN_REQUIRE_HELPER_TESTS=1` 時失敗)。

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../runtime/agent/git-remote-uran.sh");

struct Repo {
    _dir: tempfile::TempDir,
    root: PathBuf,
    bin: PathBuf,
    log: PathBuf,
}

fn ready() -> bool {
    let ok = ["git", "jq"].iter().all(|c| {
        Command::new(c)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    });
    assert!(
        ok || std::env::var("URAN_REQUIRE_HELPER_TESTS").is_err(),
        "git and jq are required"
    );
    ok
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// repo (main、feat 兩個分支、一個 tag) 與假的 curl：記下參數與 body，回傳 `REPLY` 檔的內容
fn repo(reply: &str) -> Repo {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    for c in ["user.name=t", "user.email=t@example.com"] {
        let (k, v) = c.split_once('=').unwrap();
        git(&root, &["config", k, v]);
    }
    git(&root, &["commit", "-q", "--allow-empty", "-m", "one"]);
    git(&root, &["branch", "feat"]);
    git(&root, &["commit", "-q", "--allow-empty", "-m", "two"]);
    git(&root, &["tag", "v1"]);
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = dir.path().join("curl.log");
    std::fs::write(dir.path().join("reply"), reply).unwrap();
    let curl = format!(
        "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\" >> '{log}'; done\ncat '{reply}'\n",
        log = log.display(),
        reply = dir.path().join("reply").display()
    );
    std::fs::write(bin.join("curl"), curl).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(bin.join("curl"), std::fs::Permissions::from_mode(0o755)).unwrap();
    Repo {
        _dir: dir,
        root,
        bin,
        log,
    }
}

/// helper 的輸出 (stdout)
fn run(r: &Repo, agent: Option<&str>, input: &str) -> (bool, String) {
    use std::io::Write;
    let mut cmd = Command::new("bash");
    cmd.arg(SCRIPT)
        .arg("origin")
        .arg("uran::/mirrors/7")
        .current_dir(&r.root)
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", r.bin.display()))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("URAN_SESSION", "0123456789abcdef");
    if let Some(a) = agent {
        cmd.env("URAN_AGENT", a);
    }
    let mut child = cmd
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    let out = child.wait_with_output().unwrap();
    (out.status.success(), String::from_utf8(out.stdout).unwrap())
}

fn sent(r: &Repo) -> String {
    std::fs::read_to_string(&r.log).unwrap_or_default()
}

const OK: &str =
    r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"{\"head\":\"x\"}"}],"isError":false}}"#;

#[test]
fn pushes_a_local_branch_through_mcp() {
    if !ready() {
        return;
    }
    let r = repo(OK);
    let (ok, out) = run(&r, Some("main"), "capabilities\n");
    assert!(ok && out == "push\n\n", "{out}");
    let (_, out) = run(&r, Some("main"), "list for-push\n");
    assert_eq!(out, "\n");
    let (ok, out) = run(&r, Some("main"), "push refs/heads/feat:refs/heads/feat\n\n");
    assert!(ok, "{out}");
    assert_eq!(out, "ok refs/heads/feat\n\n");
    let log = sent(&r);
    let body = log.lines().find(|l| l.starts_with('{')).unwrap();
    let v: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(v["method"], "tools/call");
    assert_eq!(v["params"]["name"], "push");
    let repo = std::fs::canonicalize(&r.root).unwrap();
    assert_eq!(
        v["params"]["arguments"],
        serde_json::json!({"repo": repo.display().to_string(), "branch": "feat"})
    );
    assert!(log.contains("X-Uran-Agent: main") && log.contains("X-Uran-Session: 0123456789abcdef"));
    assert!(log.contains("http://miranda:8080/mcp"));
    // HEAD 也可以 (git 把 HEAD 換成目前分支的 ref)；force (+) 交給 uran 判斷
    let (_, out) = run(&r, Some("main"), "push +HEAD:refs/heads/main\n\n");
    assert_eq!(out, "ok refs/heads/main\n\n");
}

#[test]
fn deletes_tags_renames_and_odd_refs_never_reach_mcp() {
    if !ready() {
        return;
    }
    let r = repo(OK);
    for spec in [
        ":refs/heads/feat",
        "refs/tags/v1:refs/tags/v1",
        "refs/heads/main:refs/heads/feat",
        "refs/heads/feat:refs/heads/other",
        "refs/heads/feat:refs/for/main",
        "refs/heads/feat:refs/merge-requests/1/head",
        "refs/heads/feat:feat",
        "refs/heads/feat:refs/heads/feat/../main",
        "refs/heads/feat:refs/heads/-x",
        "refs/heads/feat:refs/heads/a..b",
        "refs/heads/feat:refs/heads/FEAT",
        "refs/heads/feat",
        "v1:refs/heads/feat",
        "nothing:refs/heads/feat",
    ] {
        let (_, out) = run(&r, Some("main"), &format!("push {spec}\n\n"));
        assert!(out.starts_with("error "), "{spec}: {out}");
    }
    assert_eq!(sent(&r), "", "nothing was sent");
    // 不是 agent 容器 (沒有或不合法的 URAN_AGENT)：不送出
    for agent in [
        None,
        Some(""),
        Some("Main"),
        Some("a b"),
        Some("../x"),
        Some("main\nX-Uran-Agent: other"),
    ] {
        let (ok, _) = run(&r, agent, "push refs/heads/feat:refs/heads/feat\n\n");
        assert!(!ok, "{agent:?}");
    }
    assert_eq!(sent(&r), "");
}

#[test]
fn errors_and_pending_approvals_fail_the_push() {
    if !ready() {
        return;
    }
    for reply in [
        r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"branch theirs belongs to someone else"}],"isError":true}}"#,
        r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"{\"pending_approval\":3}"}],"isError":false}}"#,
        // 核准太晚、miranda 沒有重送：已核准但還沒推 (agent 要帶 approval_id 再推一次)
        r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"{\"approval_id\":3,\"approval_status\":\"approved\",\"note\":\"call push again\"}"}],"isError":false}}"#,
        // 沒有 head、head 與 approval_status 並存、不是物件：都不算推送成功
        r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"{\"ok\":true}"}],"isError":false}}"#,
        r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"{\"head\":\"x\",\"approval_status\":\"approved\"}"}],"isError":false}}"#,
        r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"\"head\""}],"isError":false}}"#,
        r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"invalid arguments"}}"#,
        "not json",
        "",
    ] {
        let r = repo(reply);
        let (_, out) = run(&r, Some("main"), "push refs/heads/feat:refs/heads/feat\n\n");
        assert!(out.starts_with("error refs/heads/feat "), "{reply}: {out}");
        assert!(
            out.ends_with("\n\n") && out.trim_end().lines().count() == 1,
            "one line per ref: {out:?}"
        );
    }
}

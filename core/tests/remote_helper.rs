//! `agent/git-remote-uran.sh` 的繞過測試：`git push` 只能把本機分支推到同名的分支，經 uran 的 MCP `push`
//! (分支規則與核准由 uran 判斷)；刪除、tag、改名、其他 ref、不合法的分支與 agent 名稱都在送出前拒絕。
//! `git fetch` 先經 MCP `fetch_repo` 更新 mirror，再列出 mirror 的 ref (只接受 mirror 根目錄下的 `<id>.git`)。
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
    mirrors: PathBuf,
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
    // 唯讀 mirror (/mirrors/7.git 的替身)
    let mirrors = dir.path().join("mirrors");
    std::fs::create_dir(&mirrors).unwrap();
    git(
        dir.path(),
        &["clone", "-q", "--bare", root.to_str().unwrap(), "mirrors/7.git"],
    );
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
        mirrors,
    }
}

/// helper 的輸出 (stdout)
fn run(r: &Repo, agent: Option<&str>, input: &str) -> (bool, String) {
    use std::io::Write;
    let mut cmd = Command::new("bash");
    cmd.arg(SCRIPT)
        .arg("origin")
        .arg(r.mirrors.join("7.git"))
        .current_dir(&r.root)
        .env_clear()
        .env("URAN_MIRRORS_DIR", &r.mirrors)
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
    assert!(ok && out == "fetch\npush\n\n", "{out}");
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

const FETCHED: &str =
    r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"{\"fetched\":true}"}],"isError":false}}"#;

/// `git fetch origin` 經 helper：先呼叫 `fetch_repo`，再從 mirror 取得新的 commit (物件經 alternates)
#[test]
fn fetch_updates_the_mirror_then_reads_it() {
    if !ready() {
        return;
    }
    let r = repo(FETCHED);
    let mirror = r.mirrors.join("7.git");
    // GitLab 上的新 commit：oberon 更新 mirror 後才有
    let work = r._dir.path().join("work");
    git(r._dir.path(), &["clone", "-q", mirror.to_str().unwrap(), "work"]);
    for c in ["user.name=t", "user.email=t@example.com"] {
        let (k, v) = c.split_once('=').unwrap();
        git(&work, &["config", k, v]);
    }
    git(&work, &["commit", "-q", "--allow-empty", "-m", "three"]);
    git(&work, &["push", "-q", "origin", "main"]);
    let new = git(&work, &["rev-parse", "HEAD"]);
    std::fs::write(
        r.root.join(".git/objects/info/alternates"),
        format!("{}\n", mirror.join("objects").display()),
    )
    .unwrap();
    git(&r.root, &["remote", "add", "origin", mirror.to_str().unwrap()]);
    let helper = r.bin.join("git-remote-uran");
    std::fs::write(&helper, format!("#!/bin/sh\nexec bash '{SCRIPT}' \"$@\"\n")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let global = r._dir.path().join("gitconfig");
    std::fs::write(
        &global,
        format!("[url \"uran::\"]\n\tinsteadOf = {}/\n", r.mirrors.display()),
    )
    .unwrap();
    let out = Command::new("git")
        .args(["fetch", "origin"])
        .current_dir(&r.root)
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", r.bin.display()))
        .env("GIT_CONFIG_GLOBAL", &global)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("URAN_AGENT", "main")
        .env("URAN_MIRRORS_DIR", &r.mirrors)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(git(&r.root, &["rev-parse", "refs/remotes/origin/main"]), new);
    let log = sent(&r);
    let body = log.lines().find(|l| l.starts_with('{')).unwrap();
    let v: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(v["params"]["name"], "fetch_repo");
    let repo = std::fs::canonicalize(&r.root).unwrap();
    assert_eq!(
        v["params"]["arguments"],
        serde_json::json!({"repo": repo.display().to_string()})
    );
}

/// 容器內直接 clone mirror (沒有 alternates 的新 repo)：helper 加上 mirror 的 alternates 後讀得到物件
#[test]
fn clone_of_a_mirror_borrows_its_objects() {
    if !ready() {
        return;
    }
    let r = repo(FETCHED);
    let mirror = r.mirrors.join("7.git");
    let helper = r.bin.join("git-remote-uran");
    std::fs::write(&helper, format!("#!/bin/sh\nexec bash '{SCRIPT}' \"$@\"\n")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let global = r._dir.path().join("gitconfig");
    std::fs::write(
        &global,
        format!("[url \"uran::\"]\n\tinsteadOf = {}/\n", r.mirrors.display()),
    )
    .unwrap();
    let dest = r._dir.path().join("copy");
    let out = Command::new("git")
        .args(["clone", "-q", mirror.to_str().unwrap(), dest.to_str().unwrap()])
        .current_dir(r._dir.path())
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", r.bin.display()))
        .env("GIT_CONFIG_GLOBAL", &global)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("URAN_AGENT", "main")
        .env("URAN_MIRRORS_DIR", &r.mirrors)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(
        git(&dest, &["rev-parse", "HEAD"]),
        git(&mirror, &["rev-parse", "refs/heads/main"])
    );
    let alt = std::fs::read_to_string(dest.join(".git/objects/info/alternates")).unwrap();
    assert_eq!(alt.trim(), mirror.join("objects").display().to_string());
}

/// GitHub 的 mirror 在另一個根目錄 (`/mirrors-github`)：insteadOf 換成 `github/<id>.git`；路徑只取最後的 `<id>.git`
#[test]
fn github_mirrors_are_read_from_their_own_folder() {
    if !ready() {
        return;
    }
    let r = repo(FETCHED);
    let root = format!("{}-github", r.mirrors.display());
    std::fs::create_dir(&root).unwrap();
    std::fs::rename(r.mirrors.join("7.git"), format!("{root}/9.git")).unwrap();
    let main = git(&r.root, &["rev-parse", "main"]);
    let list = |url: &str| {
        let out = Command::new("bash")
            .args(["-c", &format!("echo list | bash {SCRIPT} origin \"$1\""), "sh", url])
            .current_dir(&r.root)
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", r.bin.display()))
            .env("URAN_AGENT", "main")
            .env("URAN_MIRRORS_DIR", &r.mirrors)
            .output()
            .unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned())
    };
    for url in [
        "uran::github/9.git",
        "github/9.git",
        &format!("{root}/9.git"),
        "github/../../9.git",
    ] {
        let (ok, out) = list(url);
        assert!(ok && out.contains(&format!("{main} refs/heads/main\n")), "{url}: {out}");
    }
    assert!(sent(&r).contains("fetch_repo"));
    for url in ["9.git", "github/7.git", "github/9", "github/x.git", "github/"] {
        let (ok, out) = list(url);
        assert!(!ok || !out.contains(&main), "{url}: {out}");
    }
}

/// uran 更新失敗 (拒絕、連不上) 時仍列出目前的 mirror；origin 不是 mirror 根目錄下的 `<id>.git` 時不執行
#[test]
fn fetch_falls_back_to_the_mirror_and_only_reads_mirrors() {
    if !ready() {
        return;
    }
    let refused = r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"gitlab clone is not allowed"}],"isError":true}}"#;
    for reply in [refused, "not json", ""] {
        let r = repo(reply);
        let (ok, out) = run(&r, Some("main"), "list\n");
        assert!(ok, "{reply}");
        let main = git(&r.root, &["rev-parse", "main"]);
        assert!(out.contains(&format!("{main} refs/heads/main\n")), "{reply}: {out}");
        assert!(
            out.starts_with("@refs/heads/main HEAD\n") && out.ends_with("\n\n"),
            "{out:?}"
        );
    }
    // agent 的 session 以外 (沒有 URAN_AGENT)：不呼叫 uran，只讀目前的 mirror
    let r = repo(FETCHED);
    let (ok, out) = run(&r, None, "list\n");
    assert!(ok && out.starts_with("@refs/heads/main HEAD\n"), "{out:?}");
    assert_eq!(sent(&r), "", "nothing was sent");
    for url in [
        "/etc/7.git".to_string(),
        format!("{}/../7.git", r.mirrors.display()),
        format!("{}/7.git/../x.git", r.mirrors.display()),
        format!("{}/x.git", r.mirrors.display()),
        format!("{}/7", r.mirrors.display()),
        format!("{}/-7.git", r.mirrors.display()),
        "https://gitlab.example/g/p.git".to_string(),
    ] {
        let out = Command::new("bash")
            .args([SCRIPT, "origin", &url])
            .current_dir(&r.root)
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", r.bin.display()))
            .env("URAN_AGENT", "main")
            .env("URAN_MIRRORS_DIR", &r.mirrors)
            .output()
            .unwrap();
        assert!(!out.status.success(), "{url}");
    }
    assert_eq!(sent(&r), "", "nothing was sent");
    // fetch 的物件必須已在本機 (經 alternates)：不存在的 sha 失敗
    let (ok, _) = run(&r, Some("main"), &format!("fetch {} refs/heads/x\n\n", "0".repeat(40)));
    assert!(!ok);
}

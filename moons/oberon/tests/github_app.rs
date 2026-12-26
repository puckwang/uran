//! GitHub connector：經控制通道操作假的 GitHub (`examples/support/github.rs`)。

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use oberon::control::Link;
use oberon::git::Git;
use oberon::host::GITHUB_ID_BASE;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[path = "../examples/support/github.rs"]
mod github;
#[allow(dead_code)]
#[path = "../examples/support/http.rs"]
mod http;

const JWT: &str = "head.claims.sig";
const PRIVATE: u64 = GITHUB_ID_BASE + 7;
const PUBLIC: u64 = GITHUB_ID_BASE + 8;

fn sh(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(repo: &Path, files: &[(&str, &str)], msg: &str) -> String {
    for (f, text) in files {
        let p = repo.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    sh(repo, &["add", "-A", "--sparse"]);
    sh(repo, &["commit", "-q", "-m", msg]);
    sh(repo, &["rev-parse", "HEAD"])
}

struct World {
    tmp: tempfile::TempDir,
    fake: Arc<Mutex<github::State>>,
    url: String,
    to: tokio::io::WriteHalf<tokio::io::DuplexStream>,
    from: BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>,
    id: u64,
}

impl World {
    async fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let state = tmp.path().join("state");
        let seed = tmp.path().join("seed");
        std::fs::create_dir_all(&seed).unwrap();
        sh(&seed, &["init", "-q", "-b", "main"]);
        commit(
            &seed,
            &[
                ("README.md", "hi\n"),
                (
                    ".github/workflows/ci.yml",
                    "jobs:\n  a:\n    steps:\n      - uses: ./tools/act\n",
                ),
                ("tools/act/action.yml", "runs: {}\n"),
                ("tools/act/run.sh", "echo\n"),
            ],
            "init",
        );
        for name in ["acme/app", "acme/open", "other/app"] {
            let bare = state.join(format!("repos/{name}.git"));
            std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
            sh(
                tmp.path(),
                &["clone", "-q", "--bare", seed.to_str().unwrap(), bare.to_str().unwrap()],
            );
            sh(&bare, &["config", "http.receivepack", "true"]);
        }
        let scenario = json!({"app_id": 42, "slug": "uran-app", "jwt": JWT, "repos": [
            {"id": 7, "full_name": "acme/app", "private": true, "default_branch": "main"},
            {"id": 8, "full_name": "acme/open", "private": false, "default_branch": "main"},
            {"id": 9, "full_name": "other/app", "private": true, "default_branch": "main"},
            {"id": 10, "full_name": "acme/gone", "private": true, "installed": false},
        ]});
        let (addr, fake) = github::start("127.0.0.1:0", state, scenario);
        for d in ["ws/main", "stage", "mirrors-github"] {
            std::fs::create_dir_all(tmp.path().join(d)).unwrap();
        }
        let link = Link::new_github(
            tmp.path().join("ws"),
            tmp.path().join("stage"),
            tmp.path().join("mirrors-github"),
            Git::HTTP_FOR_TESTS,
            true,
        );
        let (a, b) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(b);
        tokio::spawn(async move { link.attach(r, w).await });
        let (from, to) = tokio::io::split(a);
        Self {
            tmp,
            fake,
            url: format!("http://{addr}"),
            to,
            from: BufReader::new(from),
            id: 0,
        }
    }

    fn init_args(&self) -> Value {
        json!({"jwt": JWT, "app_id": 42, "test_url": self.url, "branch_prefix": "uran/", "keep_repo_claude": [],
            "scope": {"project_ids": [], "project_paths": [], "groups": ["acme"]},
            "allow": {"clone": true, "push": true, "create_mr": true}})
    }

    async fn ready() -> Self {
        let mut w = Self::new().await;
        let init = w.init_args();
        assert_eq!(w.call("init", init).await.unwrap(), json!({"app": "uran-app"}));
        w
    }

    async fn call(&mut self, op: &str, args: Value) -> Result<Value, String> {
        self.id += 1;
        let line = json!({"id": self.id, "op": op, "args": args}).to_string();
        self.to.write_all(format!("{line}\n").as_bytes()).await.unwrap();
        loop {
            let mut out = String::new();
            self.from.read_line(&mut out).await.unwrap();
            let v: Value = serde_json::from_str(&out).unwrap();
            if v["id"] == self.id {
                return if v["ok"] == true {
                    Ok(v["result"].clone())
                } else {
                    Err(v["error"].as_str().unwrap().to_string())
                };
            }
        }
    }

    async fn clone(&mut self, id: u64, path: &str, repo: &str) -> Result<Value, String> {
        let args = json!({"jwt": JWT, "path": path, "agent": "main", "project_id": id, "repo": repo});
        self.call("clone", args).await
    }

    async fn push(&mut self, id: u64, path: &str, branch: &str, extra: Value) -> Result<Value, String> {
        let mut args = json!({"jwt": JWT, "path": path, "agent": "main", "project_id": id, "repo": "r", "branch": branch,
            "secret_digests": [], "allow_ci": false});
        args.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        self.call("push", args).await
    }

    fn repo(&self) -> PathBuf {
        self.tmp.path().join("ws/main/r")
    }

    /// 遠端分支的 commit
    fn remote(&self, path: &str, branch: &str) -> Option<String> {
        let bare = self.tmp.path().join(format!("state/repos/{path}.git"));
        http::git(&bare, &["rev-parse", "--verify", "-q", &format!("refs/heads/{branch}")])
    }

    fn log(&self) -> Vec<Value> {
        self.fake.lock().unwrap().log.clone()
    }

    fn set(&self, repo: usize, key: &str, v: Value) {
        self.fake.lock().unwrap().scenario["repos"][repo][key] = v;
    }
}

/// `branch_commits`：以只讀的 token 比對；範圍外的 repo 與壞的分支名稱拒絕
#[tokio::test]
async fn branch_commits_come_from_the_compare_api() {
    let mut w = World::ready().await;
    w.clone(PRIVATE, "acme/app", "r").await.unwrap();
    sh(&w.repo(), &["checkout", "-q", "-b", "uran/x"]);
    commit(&w.repo(), &[("a.txt", "a\n")], "first\n\nwhy");
    w.push(PRIVATE, "acme/app", "uran/x", json!({})).await.unwrap();
    let ask = |branch: &str, target: Value| json!({"jwt": JWT, "path": "acme/app", "project_id": PRIVATE, "branch": branch, "target_branch": target});
    let r = w.call("branch_commits", ask("uran/x", Value::Null)).await.unwrap();
    assert_eq!(r, json!({"messages": ["first\n\nwhy"], "more": false}));
    commit(&w.repo(), &[("b.txt", "b\n")], "second");
    w.push(PRIVATE, "acme/app", "uran/x", json!({})).await.unwrap();
    let r = w.call("branch_commits", ask("uran/x", json!("main"))).await.unwrap();
    assert_eq!(r, json!({"messages": ["first", "second"], "more": false}));
    for (branch, target) in [
        ("a...b", "main"),
        ("uran/x", "../../pulls"),
        ("uran/x", "other:main"),
        ("uran/x", "-x"),
    ] {
        let e = w.call("branch_commits", ask(branch, json!(target))).await.unwrap_err();
        assert!(e.contains("invalid branch"), "{branch} {target}: {e}");
    }
    let outside = json!({"jwt": JWT, "path": "other/app", "project_id": 9, "branch": "uran/x"});
    assert!(w.call("branch_commits", outside).await.is_err());
}

/// clone → push → 開 PR；token 只含這個 repo 與需要的權限，不留在磁碟
#[tokio::test]
async fn clone_push_and_open_a_pull_request() {
    let mut w = World::ready().await;
    let r = w
        .call("resolve_project", json!({"jwt": JWT, "project": "acme/app"}))
        .await
        .unwrap();
    assert_eq!(
        r,
        json!({"project_id": PRIVATE, "path": "github:acme/app", "public": false})
    );
    let c = w.clone(PRIVATE, "acme/app", "r").await.unwrap();
    assert_eq!(
        (&c["project"], &c["branch"]),
        (&json!("github:acme/app"), &json!("main"))
    );
    let repo = w.repo();
    let alternates = std::fs::read_to_string(repo.join(".git/objects/info/alternates")).unwrap();
    assert!(
        alternates.ends_with(&format!("mirrors-github/{PRIVATE}.git/objects\n")),
        "{alternates}"
    );

    sh(&repo, &["checkout", "-q", "-b", "uran/x"]);
    let head = commit(&repo, &[("a.txt", "a\n")], "work");
    let out = w.push(PRIVATE, "acme/app", "uran/x", json!({})).await.unwrap();
    assert_eq!(
        (&out["head"], &out["new_branch"]),
        (&json!(head), &json!(true)),
        "{out}"
    );
    assert_eq!(w.remote("acme/app", "uran/x"), Some(head));

    let pr = json!({"jwt": JWT, "path": "acme/app", "project_id": PRIVATE, "branch": "uran/x", "title": "T", "description": "D"});
    let made = w.call("create_mr", pr.clone()).await.unwrap();
    assert_eq!(made["web_url"], format!("{}/acme/app/pull/{}", w.url, made["iid"]));
    // 再開一次：回傳既有的
    let again = w.call("create_mr", pr).await.unwrap();
    assert_eq!((&again["iid"], &again["existing"]), (&made["iid"], &json!(true)));

    let log = w.log();
    let posts: Vec<&Value> = log
        .iter()
        .filter(|e| e["path"].as_str().unwrap().ends_with("/pulls") && e["method"] == "POST")
        .collect();
    assert_eq!(posts.len(), 1);
    assert_eq!(
        posts[0]["body"],
        json!({"title": "T", "body": "D", "head": "uran/x", "base": "main"})
    );
    // 只有推送時才換有寫入權限的 token，不含 workflows
    let writes: Vec<&Value> = log
        .iter()
        .filter(|e| e["body"]["permissions"]["contents"] == "write")
        .collect();
    assert_eq!(writes.len(), 1);
    assert_eq!(
        writes[0]["body"],
        json!({"repository_ids": [7], "permissions": {"metadata": "read", "contents": "write"}})
    );
    // agent 的 repo 與 mirror 都沒有 token
    for dir in ["ws", "mirrors-github", "stage"] {
        let found = Command::new("grep")
            .args(["-rlE", "ghs_|x-access-token|claims.sig"])
            .arg(w.tmp.path().join(dir))
            .output()
            .unwrap();
        assert!(
            found.stdout.is_empty(),
            "{dir}: {}",
            String::from_utf8_lossy(&found.stdout)
        );
    }
}

/// 公開 repo：push 與開 PR 都要先核准；私有改成公開、欄位缺少時也一樣
#[tokio::test]
async fn public_repositories_need_approval() {
    let mut w = World::ready().await;
    w.clone(PUBLIC, "acme/open", "r").await.unwrap();
    sh(&w.repo(), &["checkout", "-q", "-b", "uran/x"]);
    let head = commit(&w.repo(), &[("a.txt", "a\n")], "work");
    let out = w.push(PUBLIC, "acme/open", "uran/x", json!({})).await.unwrap();
    assert_eq!(
        (&out["needs_approval"], &out["reasons"]),
        (&json!(true), &json!(["public"])),
        "{out}"
    );
    assert_eq!(w.remote("acme/open", "uran/x"), None);
    assert!(
        !w.log().iter().any(|e| e["body"]["permissions"]["contents"] == "write"),
        "no write token before approval"
    );
    // 核准綁定的 commit 不同：不推
    let e = w
        .push(
            PUBLIC,
            "acme/open",
            "uran/x",
            json!({"allow_public": true, "expect_head": "a".repeat(40)}),
        )
        .await
        .unwrap_err();
    assert!(e.contains("changed after approval"), "{e}");
    // 核准其他項目不等於核准公開
    let out = w
        .push(
            PUBLIC,
            "acme/open",
            "uran/x",
            json!({"allow_ci": true, "allow_large": true, "allow_foreign": true}),
        )
        .await
        .unwrap();
    assert_eq!(out["reasons"], json!(["public"]));
    let out = w
        .push(
            PUBLIC,
            "acme/open",
            "uran/x",
            json!({"allow_public": true, "expect_head": head}),
        )
        .await
        .unwrap();
    assert_eq!(out["head"], head);
    let mut pr = json!({"jwt": JWT, "path": "acme/open", "project_id": PUBLIC, "branch": "uran/x", "title": "T", "description": ""});
    assert!(w.call("create_mr", pr.clone()).await.unwrap_err().contains("public"));
    pr["allow_public"] = json!(true);
    w.call("create_mr", pr).await.unwrap();
    // 原本私有的 repo 改成公開、或回應沒有 private：下一次寫入前就要核准
    let mut w = World::ready().await;
    w.clone(PRIVATE, "acme/app", "r").await.unwrap();
    sh(&w.repo(), &["checkout", "-q", "-b", "uran/y"]);
    commit(&w.repo(), &[("a.txt", "a\n")], "work");
    for private in [json!(false), Value::Null] {
        if private.is_null() {
            w.fake.lock().unwrap().scenario["repos"][0]
                .as_object_mut()
                .unwrap()
                .remove("private");
        } else {
            w.set(0, "private", private);
        }
        let out = w.push(PRIVATE, "acme/app", "uran/y", json!({})).await.unwrap();
        assert_eq!(out["reasons"], json!(["public"]));
    }
}

/// workflow、它引用的本機 action 都要核准；只有核准後推送 workflow 才換 `workflows` 權限
#[tokio::test]
async fn ci_changes_need_approval_and_a_wider_token() {
    let mut w = World::ready().await;
    w.clone(PRIVATE, "acme/app", "r").await.unwrap();
    let repo = w.repo();
    sh(&repo, &["checkout", "-q", "-b", "uran/act"]);
    commit(
        &repo,
        &[("tools/act/run.sh", "echo changed\n"), ("src/a.rs", "x\n")],
        "act",
    );
    let out = w.push(PRIVATE, "acme/app", "uran/act", json!({})).await.unwrap();
    assert_eq!(
        (&out["reasons"], &out["ci_files"]),
        (&json!(["ci"]), &json!(["tools/act/run.sh"])),
        "{out}"
    );
    w.push(PRIVATE, "acme/app", "uran/act", json!({"allow_ci": true}))
        .await
        .unwrap();

    // workflow 把 repo 放到子目錄、大小寫不同：一樣要核准
    for used in ["./src/tools/act", "./Tools/Act"] {
        let bare = w.tmp.path().join("state/repos/acme/app.git");
        let other = w.tmp.path().join("other");
        let _ = std::fs::remove_dir_all(&other);
        sh(w.tmp.path(), &["clone", "-q", bare.to_str().unwrap(), "other"]);
        let yaml = format!("jobs:\n  a:\n    steps:\n      - uses: {used}\n");
        let base = commit(&other, &[(".github/workflows/ci.yml", &yaml)], "wf");
        sh(&other, &["push", "-q", "origin", "main"]);
        sh(&repo, &["fetch", "-q", other.to_str().unwrap(), "main"]);
        sh(&repo, &["checkout", "-q", "-B", "uran/sub", &base]);
        commit(&repo, &[("tools/act/run.sh", used)], "act");
        let out = w.push(PRIVATE, "acme/app", "uran/sub", json!({})).await.unwrap();
        assert_eq!(out["ci_files"], json!(["tools/act/run.sh"]), "{used}: {out}");
    }

    sh(&repo, &["checkout", "-q", "-b", "uran/wf", "origin/main"]);
    // 同一次把 action 的引用拿掉並修改它：以新舊兩個版本判斷
    commit(
        &repo,
        &[
            (".github/workflows/ci.yml", "jobs: {}\n"),
            ("tools/act/run.sh", "echo z\n"),
        ],
        "wf",
    );
    let out = w.push(PRIVATE, "acme/app", "uran/wf", json!({})).await.unwrap();
    assert_eq!(out["ci_files"], json!([".github/workflows/ci.yml", "tools/act/run.sh"]));
    assert_eq!(out["ci_primary"], json!([".github/workflows/ci.yml"]));
    assert_eq!(w.remote("acme/app", "uran/wf"), None);
    // 核准前不換改 workflow 的 token
    let wide = |w: &World| w.log().iter().any(|e| e["body"]["permissions"]["workflows"] == "write");
    assert!(!wide(&w));
    w.push(PRIVATE, "acme/app", "uran/wf", json!({"allow_ci": true}))
        .await
        .unwrap();
    let pushes: Vec<Value> = w
        .log()
        .iter()
        .filter(|e| e["git"] == "receive-pack")
        .map(|e| e["permissions"]["workflows"].clone())
        .collect();
    assert_eq!(pushes, [Value::Null, json!("write")]);
}

/// 不能推的分支：預設分支、branch protection、ruleset (不認得的規則也算)；只檢查內容的規則可以推
#[tokio::test]
async fn protected_branches_are_refused() {
    let mut w = World::ready().await;
    w.clone(PRIVATE, "acme/app", "r").await.unwrap();
    let repo = w.repo();
    let bare = w.tmp.path().join("state/repos/acme/app.git");
    for b in ["uran/p", "uran/r", "uran/u", "uran/ok"] {
        sh(&bare, &["branch", b, "main"]);
        sh(&repo, &["checkout", "-q", "-b", b, "origin/main"]);
        commit(&repo, &[("a.txt", b)], "work");
    }
    w.set(0, "protected", json!(["uran/p"]));
    w.set(
        0,
        "rules",
        json!({"uran/r": ["deletion", "pull_request"], "uran/u": ["something_new"],
        "uran/ok": ["deletion", "non_fast_forward", "required_signatures"]}),
    );
    for b in ["uran/p", "uran/r", "uran/u"] {
        let e = w
            .push(
                PRIVATE,
                "acme/app",
                b,
                json!({"allow_ci": true, "allow_foreign": true, "allow_force": true}),
            )
            .await
            .unwrap_err();
        assert!(e.contains("is protected"), "{b}: {e}");
    }
    w.push(PRIVATE, "acme/app", "uran/ok", json!({})).await.unwrap();
    // 免費方案的私有 repo 沒有 ruleset：可以推；branch protection 照樣擋，其他的 403 是錯誤
    commit(&repo, &[("c.txt", "c")], "work");
    w.set(0, "rules_denied", json!("Resource not accessible by integration"));
    let e = w.push(PRIVATE, "acme/app", "uran/ok", json!({})).await.unwrap_err();
    assert!(e.contains("HTTP 403"), "{e}");
    let upgrade = "Upgrade to GitHub Pro or make this repository public to enable this feature.";
    w.set(0, "rules_denied", json!(upgrade));
    let e = w.push(PRIVATE, "acme/app", "uran/p", json!({})).await.unwrap_err();
    assert!(e.contains("is protected"), "{e}");
    w.push(PRIVATE, "acme/app", "uran/ok", json!({})).await.unwrap();
    commit(&repo, &[("b.txt", "b")], "work");
    let e = w
        .push(
            PRIVATE,
            "acme/app",
            "main",
            json!({"allow_ci": true, "allow_foreign": true}),
        )
        .await
        .unwrap_err();
    assert!(e.contains("default branch"), "{e}");
}

/// 範圍、安裝、改名、頂替、網址：都拒絕，而且不跟隨 redirect
#[tokio::test]
async fn repositories_outside_the_scope_or_replaced_are_refused() {
    let mut w = World::ready().await;
    let resolve = |p: &str| json!({"jwt": JWT, "project": p});
    for (p, why) in [
        ("other/app", "not in the github scope"),
        ("acme/gone", "not installed"),
        ("acme/none", "not installed"),
        ("acme", "github:<owner>/<repo>"),
        ("acme/app/x", "github:<owner>/<repo>"),
        ("acme/../other/app", "github:<owner>/<repo>"),
        ("acme/..", "github:<owner>/<repo>"),
        ("acme/app?x", "github:<owner>/<repo>"),
        ("acme%2fapp/x", "github:<owner>/<repo>"),
        ("7", "github:<owner>/<repo>"),
    ] {
        let e = w.call("resolve_project", resolve(p)).await.unwrap_err();
        assert!(e.contains(why), "{p}: {e}");
    }
    // 以別的 repo 的 id、GitLab 的 id、沒有 path
    let e = w.clone(PUBLIC, "acme/app", "r").await.unwrap_err();
    assert!(e.contains("HTTP 422"), "{e}");
    for id in [7, 0, GITHUB_ID_BASE, u64::MAX] {
        assert!(w.clone(id, "acme/app", "r").await.is_err(), "{id}");
    }
    // 範圍外的 repo：id 正確也不行
    let e = w.clone(GITHUB_ID_BASE + 9, "other/app", "r").await.unwrap_err();
    assert!(e.contains("not in the github scope"), "{e}");
    // clone_url 指到別的地方：不送 token
    for url in [
        "http://evil.test/acme/app.git",
        "http://u:p@127.0.0.1/acme/app.git",
        "file:///etc/x.git",
    ] {
        w.set(0, "clone_url", json!(url));
        let e = w.clone(PRIVATE, "acme/app", "r").await.unwrap_err();
        assert!(e.contains("not under the configured GitHub"), "{url}: {e}");
    }
    // 改名：301 不跟隨
    w.set(0, "moved", json!(true));
    let e = w.clone(PRIVATE, "acme/app", "r").await.unwrap_err();
    assert!(e.contains("renamed"), "{e}");
    assert!(
        !w.log()
            .iter()
            .any(|e| e["path"].as_str().unwrap().starts_with("/repositories/"))
    );
    assert!(!w.repo().exists());
}

/// 換 token 失敗時寫入還沒送出：錯誤不帶「可能已處理」，否則 core 會拒絕重試
#[tokio::test]
async fn token_errors_can_be_retried() {
    let mut w = World::ready().await;
    w.fake.lock().unwrap().scenario["token_status"] = json!(500);
    let args = json!({"jwt": JWT, "path": "acme/app", "project_id": PRIVATE, "branch": "uran/x", "title": "t", "description": ""});
    let e = w.call("create_mr", args).await.unwrap_err();
    assert!(e.contains("HTTP 500") && !e.contains("may have been applied"), "{e}");
}

/// 掃描比 JWT 的期限久：寫入的 token 在 fetch 之前就換好，之後 JWT 失效也推得出去
#[tokio::test]
async fn the_write_token_outlives_the_jwt() {
    let mut w = World::ready().await;
    w.clone(PRIVATE, "acme/app", "r").await.unwrap();
    sh(&w.repo(), &["checkout", "-q", "-b", "uran/x", "origin/main"]);
    let head = commit(&w.repo(), &[("a.txt", "a")], "work");
    w.fake.lock().unwrap().scenario["jwt_expires_on_fetch"] = json!(true);
    w.push(PRIVATE, "acme/app", "uran/x", json!({})).await.unwrap();
    assert_eq!(w.fake.lock().unwrap().scenario["jwt"], "expired");
    assert_eq!(w.remote("acme/app", "uran/x"), Some(head));
}

/// submodule：範圍內的交付；範圍外的不查詢，有沒有安裝 App 的訊息都相同
#[tokio::test]
async fn submodules_outside_the_scope_are_not_looked_up() {
    let mut w = World::ready().await;
    let seed = w.tmp.path().join("sub");
    let bare = w.tmp.path().join("state/repos/acme/app.git");
    sh(w.tmp.path(), &["clone", "-q", bare.to_str().unwrap(), "sub"]);
    let sha = sh(&seed, &["rev-parse", "HEAD"]);
    let mut modules = String::new();
    for (name, url) in [
        ("in", "../open.git"),
        ("installed", "../../other/app.git"),
        ("absent", "../../other/none.git"),
        ("dots", "../../acme/../other/app.git"),
        ("elsewhere", "https://evil.example.com/acme/open.git"),
    ] {
        modules += &format!("[submodule \"{name}\"]\n\tpath = {name}\n\turl = {url}\n");
        sh(
            &seed,
            &["update-index", "--add", "--cacheinfo", &format!("160000,{sha},{name}")],
        );
    }
    std::fs::write(seed.join(".gitmodules"), modules).unwrap();
    sh(&seed, &["add", ".gitmodules"]);
    sh(&seed, &["commit", "-q", "-m", "subs"]);
    sh(&seed, &["push", "-q", "origin", "main"]);
    let out = w.clone(PRIVATE, "acme/app", "r").await.unwrap();
    assert_eq!(out["submodules"][0]["project"], "github:acme/open", "{out}");
    let skipped = |p: &str| {
        let list = out["skipped_submodules"].as_array().unwrap();
        list.iter().find(|s| s["path"] == format!("r/{p}")).unwrap()["reason"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(skipped("installed"), "other/app is outside the GitHub scope");
    assert_eq!(skipped("absent"), "other/none is outside the GitHub scope");
    assert_eq!(skipped("dots"), "other/app is outside the GitHub scope");
    assert_eq!(skipped("elsewhere"), "not on the configured GitHub");
    assert!(!w.log().iter().any(|e| e["path"].as_str().unwrap().contains("other")));
}

/// 別人開的 PR 的分支、權限不足、能力關閉
#[tokio::test]
async fn foreign_branches_and_missing_permissions() {
    let mut w = World::ready().await;
    w.clone(PRIVATE, "acme/app", "r").await.unwrap();
    let bare = w.tmp.path().join("state/repos/acme/app.git");
    sh(&bare, &["branch", "uran/x", "main"]);
    sh(&w.repo(), &["checkout", "-q", "-b", "uran/x", "origin/main"]);
    commit(&w.repo(), &[("a.txt", "a")], "work");
    // fork 的同名分支無關；同一個 repo 的 (含 App 開的) 才算
    w.fake.lock().unwrap().scenario["pulls"] = json!([
        {"repo": "acme/app", "number": 1, "head": "uran/x", "base": "main", "user": "mallory", "from": 99},
        {"repo": "acme/app", "number": 2, "head": "uran/x", "base": "main", "user": "dependabot[bot]"}]);
    let out = w.push(PRIVATE, "acme/app", "uran/x", json!({})).await.unwrap();
    assert_eq!(
        (&out["reasons"], &out["foreign_mr"], &out["foreign_author"]),
        (&json!(["foreign"]), &json!(2), &json!("dependabot[bot]")),
        "{out}"
    );
    // fork 已刪除：判斷不出來源，拒絕
    w.fake.lock().unwrap().scenario["pulls"] = json!([
        {"repo": "acme/app", "number": 3, "head": "uran/x", "base": "main", "user": "x", "from": null}]);
    assert!(
        w.push(PRIVATE, "acme/app", "uran/x", json!({}))
            .await
            .unwrap_err()
            .contains("GitHub does not say")
    );
    w.fake.lock().unwrap().scenario["pulls"] = json!([]);
    // App 沒有 contents 權限：說明缺什麼
    w.fake.lock().unwrap().scenario["denied"] = json!(["pull_requests"]);
    let e = w.push(PRIVATE, "acme/app", "uran/x", json!({})).await.unwrap_err();
    assert!(e.contains("lacks a permission") && e.contains("pull_requests"), "{e}");

    let mut w = World::new().await;
    let mut init = w.init_args();
    init["allow"] = json!({"clone": false, "push": false, "create_mr": false});
    w.call("init", init).await.unwrap();
    for (op, args) in [
        ("resolve_project", json!({"jwt": JWT, "project": "acme/app"})),
        (
            "clone",
            json!({"jwt": JWT, "path": "acme/app", "project_id": PRIVATE, "agent": "main", "repo": "r"}),
        ),
        (
            "push",
            json!({"jwt": JWT, "path": "acme/app", "project_id": PRIVATE, "agent": "main", "repo": "r", "branch": "uran/x",
            "secret_digests": [], "allow_ci": true, "allow_public": true}),
        ),
        (
            "create_mr",
            json!({"jwt": JWT, "path": "acme/app", "project_id": PRIVATE, "branch": "uran/x", "title": "t", "description": ""}),
        ),
    ] {
        let e = w.call(op, args).await.unwrap_err();
        assert!(e.starts_with("github.allow."), "{op}: {e}");
    }
}

/// 控制通道：GitLab 的 op、未知欄位、沒有 JWT、不是這個 App 的 key、正式 build 的測試網址都拒絕
#[tokio::test]
async fn control_channel_is_strict() {
    let mut w = World::new().await;
    let clone = json!({"jwt": JWT, "path": "acme/app", "project_id": PRIVATE, "agent": "main", "repo": "r"});
    assert_eq!(w.call("clone", clone.clone()).await.unwrap_err(), "not initialized");
    for (key, v) in [
        ("app_id", json!(43)),
        ("jwt", json!("other.app.jwt")),
        ("jwt", json!("a b.c.d")),
        ("jwt", json!(7)),
        ("token", json!("x")),
        ("scope", json!({"project_ids": [7], "project_paths": [], "groups": []})),
        ("scope", json!({"project_ids": [], "project_paths": [], "groups": []})),
    ] {
        let mut init = w.init_args();
        init[key] = v.clone();
        assert!(w.call("init", init).await.is_err(), "{key}={v}");
    }
    let init = w.init_args();
    w.call("init", init.clone()).await.unwrap();
    for op in ["comment", "read_mr", "web_list", "files", "set_poll", "checkout"] {
        assert!(
            w.call(op, json!({"jwt": JWT}))
                .await
                .unwrap_err()
                .starts_with("unknown op"),
            "{op}"
        );
    }
    for (key, v) in [
        ("extra", json!(1)),
        ("jwt", Value::Null),
        ("path", Value::Null),
        ("agent", json!("../x")),
        ("repo", json!("../r")),
    ] {
        let mut a = clone.clone();
        a[key] = v.clone();
        assert!(w.call("clone", a).await.is_err(), "{key}={v}");
    }
    // 正式的 connector (https_only) 不接受測試網址，也不會連 http
    let link = Link::new_github(
        "/nonexistent".into(),
        "/nonexistent".into(),
        "/nonexistent".into(),
        Git::HTTPS,
        false,
    );
    let (a, b) = tokio::io::duplex(1 << 16);
    let (r, wr) = tokio::io::split(b);
    tokio::spawn(async move { link.attach(r, wr).await });
    let (from, to) = tokio::io::split(a);
    let before = w.log().len();
    (w.from, w.to) = (BufReader::new(from), to);
    assert_eq!(w.call("init", init).await.unwrap_err(), "invalid init arguments");
    assert_eq!(w.log().len(), before);
}

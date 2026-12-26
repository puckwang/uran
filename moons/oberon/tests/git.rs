//! clone 的繞過測試 (本機 file 協定的上游)：憑證不落地、repo 內的 symlink 不會變成真的 symlink、只允許指定協定。

use std::path::Path;
use std::process::Command;

use oberon::git::{Git, auth_header};

const CHECKOUT: std::time::Duration = std::time::Duration::from_secs(60);

fn sh(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn upstream(dir: &Path) -> String {
    std::fs::create_dir_all(dir).unwrap();
    sh(dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("a.txt"), "hello").unwrap();
    std::os::unix::fs::symlink("/etc/passwd", dir.join("link")).unwrap();
    // hook 不應被執行
    std::fs::create_dir_all(dir.join(".githooks")).unwrap();
    sh(dir, &["add", "-A"]);
    sh(dir, &["commit", "-q", "-m", "init"]);
    sh(dir, &["rev-parse", "HEAD"])
}

#[tokio::test]
async fn fetch_leaves_no_credentials_and_no_symlinks() {
    let tmp = tempfile::tempdir().unwrap();
    let up = tmp.path().join("up");
    let head = upstream(&up);
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let git = Git::FILE_FOR_TESTS;
    git.init(&repo).await.unwrap();
    let header = auth_header("glpat-should-not-persist");
    git.fetch(
        &repo,
        &format!("file://{}", up.display()),
        Some(&header),
        &["+refs/heads/main:refs/remotes/origin/target".to_string()],
    )
    .await
    .unwrap();
    git.checkout(&repo, "refs/remotes/origin/target", CHECKOUT)
        .await
        .unwrap();
    assert_eq!(git.head(&repo).await.unwrap(), head);
    let config = std::fs::read_to_string(repo.join(".git/config")).unwrap();
    assert!(
        !config.contains("Authorization") && !config.contains("glpat"),
        "{config}"
    );
    let meta = std::fs::symlink_metadata(repo.join("link")).unwrap();
    assert!(!meta.file_type().is_symlink(), "symlink checked out as a plain file");
    // 逾時：說明是 repo 太大，不只是 timed out
    // (機器忙時 git 可能在第一次檢查前就結束而成功：重試)
    let mut e = None;
    for _ in 0..50 {
        let r = git.checkout(&repo, "refs/remotes/origin/target", std::time::Duration::ZERO);
        e = r.await.err();
        if e.is_some() {
            break;
        }
    }
    let e = e.expect("the checkout never timed out");
    assert!(e.contains("timed out") && e.contains("too large"), "{e}");
}

#[tokio::test]
async fn other_protocols_are_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let up = tmp.path().join("up");
    upstream(&up);
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    // 正式設定只允許 https：file、ext 即使網址有效也失敗
    let git = Git::HTTPS;
    git.init(&repo).await.unwrap();
    let refs = ["+refs/heads/main:refs/remotes/origin/target".to_string()];
    assert!(
        git.fetch(&repo, &format!("file://{}", up.display()), None, &refs)
            .await
            .is_err()
    );
    let marker = tmp.path().join("pwned");
    let ext = format!("ext::sh -c touch% {}", marker.display());
    assert!(git.fetch(&repo, &ext, None, &refs).await.is_err());
    assert!(!marker.exists());
}

/// agent 控制的 repo：惡意的 `.git/config` (fsmonitor、hooksPath、packObjectsHook、sshCommand) 與 hook
/// 在 oberon 從它 fetch 時都不可執行。
#[cfg(unix)]
#[tokio::test]
async fn fetch_from_agent_repo_runs_nothing_from_it() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let agent = tmp.path().join("agent");
    std::fs::create_dir_all(&agent).unwrap();
    sh(&agent, &["init", "-q", "-b", "main"]);
    std::fs::write(agent.join("a.txt"), "x").unwrap();
    sh(&agent, &["add", "-A"]);
    sh(&agent, &["commit", "-q", "-m", "c"]);
    sh(&agent, &["branch", "uran/x"]);
    let marker = tmp.path().join("pwned");
    let hooks = tmp.path().join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let script = format!("#!/bin/sh\ntouch {}\n", marker.display());
    for h in [
        "pre-upload-pack",
        "post-upload-pack",
        "post-checkout",
        "reference-transaction",
        "pre-receive",
    ] {
        std::fs::write(hooks.join(h), &script).unwrap();
        std::fs::set_permissions(hooks.join(h), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    for (k, v) in [
        ("core.fsmonitor", format!("touch {}", marker.display())),
        ("core.hooksPath", hooks.display().to_string()),
        ("uploadpack.packObjectsHook", format!("touch {} &&", marker.display())),
        ("core.sshCommand", format!("touch {}", marker.display())),
        ("core.alternateRefsCommand", format!("touch {}", marker.display())),
    ] {
        sh(&agent, &["config", k, &v]);
    }
    let stage = tmp.path().join("stage");
    std::fs::create_dir_all(&stage).unwrap();
    let git = Git::FILE_FOR_TESTS;
    git.init(&stage).await.unwrap();
    git.fetch_local(
        &stage,
        &format!("file://{}", agent.display()),
        "+refs/heads/uran/x:refs/agent/head",
    )
    .await
    .unwrap();
    let head = git.rev_parse(&stage, "refs/agent/head").await.unwrap();
    assert_eq!(head, sh(&agent, &["rev-parse", "uran/x"]));
    assert!(!marker.exists(), "nothing from the agent repository may run");
    // 其他協定 (ext::) 一律拒絕
    let err = git
        .fetch_local(
            &stage,
            &format!("ext::sh -c touch% {}", marker.display()),
            "+refs/heads/x:refs/x",
        )
        .await
        .unwrap_err();
    assert!(err.contains("fetch"), "{err}");
    assert!(!marker.exists());
    // 不允許以 `+` force push；lease 必須是 SHA、目的地必須是分支
    assert!(git.push(&stage, "file:///nowhere", "h", "+a:b", None).await.is_err());
    let sha = "a".repeat(40);
    for (refspec, lease) in [
        ("a:refs/heads/b", "main"),
        ("a:refs/tags/b", sha.as_str()),
        ("a", sha.as_str()),
    ] {
        let e = git
            .push(&stage, "file:///nowhere", "h", refspec, Some(lease))
            .await
            .unwrap_err();
        assert!(e.contains("invalid force push"), "{refspec} {lease}: {e}");
    }
}

/// force push 只覆蓋 lease 指定的 commit：遠端在那之後被別人更新時拒絕
#[cfg(unix)]
#[tokio::test]
async fn force_push_uses_the_lease() {
    let tmp = tempfile::tempdir().unwrap();
    let remote = tmp.path().join("remote.git");
    std::process::Command::new("git")
        .args(["init", "-q", "--bare"])
        .arg(&remote)
        .status()
        .unwrap();
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    sh(&work, &["init", "-q", "-b", "main"]);
    std::fs::write(work.join("a"), "1").unwrap();
    sh(&work, &["add", "a"]);
    sh(&work, &["commit", "-q", "-m", "one"]);
    let one = sh(&work, &["rev-parse", "HEAD"]);
    std::fs::write(work.join("a"), "2").unwrap();
    sh(&work, &["commit", "-q", "-am", "two"]);
    let two = sh(&work, &["rev-parse", "HEAD"]);
    let url = format!("file://{}", remote.display());
    let git = Git::FILE_FOR_TESTS;
    git.push(&work, &url, "X-Test: 1", &format!("{two}:refs/heads/uran/x"), None)
        .await
        .unwrap();
    // 不是 fast-forward：沒有 lease 時拒絕
    assert!(
        git.push(&work, &url, "X-Test: 1", &format!("{one}:refs/heads/uran/x"), None)
            .await
            .is_err()
    );
    // lease 不是遠端目前的 commit：拒絕
    assert!(
        git.push(
            &work,
            &url,
            "X-Test: 1",
            &format!("{one}:refs/heads/uran/x"),
            Some(&one)
        )
        .await
        .is_err()
    );
    // lease 正確：覆蓋
    git.push(
        &work,
        &url,
        "X-Test: 1",
        &format!("{one}:refs/heads/uran/x"),
        Some(&two),
    )
    .await
    .unwrap();
    let out = std::process::Command::new("git")
        .arg("--git-dir")
        .arg(&remote)
        .args(["rev-parse", "refs/heads/uran/x"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), one);
}

async fn sparse_clone(url: String, keep: Vec<String>, dir: std::path::PathBuf) -> (std::path::PathBuf, String) {
    let git = Git::FILE_FOR_TESTS;
    let refs = ["+refs/heads/main:refs/remotes/origin/target".to_string()];
    std::fs::create_dir_all(&dir).unwrap();
    git.init(&dir).await.unwrap();
    git.fetch(&dir, &url, None, &refs).await.unwrap();
    let paths = git.paths(&dir, "refs/remotes/origin/target", 1000).await.unwrap();
    let patterns = oberon::checkout::sparse_patterns(&keep, &paths).unwrap();
    git.enable_sparse(&dir, &patterns).await.unwrap();
    git.checkout(&dir, "refs/remotes/origin/target", CHECKOUT)
        .await
        .unwrap();
    (dir, patterns)
}

/// sparse-checkout：不保留的 Claude 設定 (含大小寫與 `ſ` 變形、任何深度) 不進工作目錄，git 狀態仍是乾淨的；
/// `commit -a` 不會把它們當成刪除；oberon 更新 mirror 與排除清單後，agent 自己 `git fetch origin`、checkout
/// 的新 commit 也一樣被排除
#[tokio::test]
async fn sparse_checkout_keeps_git_clean_after_agent_fetches() {
    let tmp = tempfile::tempdir().unwrap();
    let up = tmp.path().join("up");
    std::fs::create_dir_all(&up).unwrap();
    sh(&up, &["init", "-q", "-b", "main"]);
    let files = [
        "README.md",
        "CLAUDE.md",
        "sub/CLAUDE.local.md",
        ".claude/settings.json",
        "sub/.Claude/skills/x/SKILL.md",
        ".mcp.json",
        "deep/.mcp.j\u{17f}on",
        ".claude.json",
        "odd [1]*?.md",
        "src/main.rs",
    ];
    for f in files {
        let p = up.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "x").unwrap();
    }
    sh(&up, &["add", "-A"]);
    sh(&up, &["commit", "-q", "-m", "init"]);
    let url = format!("file://{}", up.display());
    let checkout = |keep: Vec<String>, dir: std::path::PathBuf| sparse_clone(url.clone(), keep, dir);
    // 預設：保留 CLAUDE.md
    let (repo, _) = checkout(vec!["claude_md".into()], tmp.path().join("a")).await;
    for kept in [
        "README.md",
        "CLAUDE.md",
        "sub/CLAUDE.local.md",
        "odd [1]*?.md",
        "src/main.rs",
    ] {
        assert!(repo.join(kept).exists(), "{kept}");
    }
    for gone in [
        ".claude",
        "sub/.Claude",
        ".mcp.json",
        "deep/.mcp.j\u{17f}on",
        ".claude.json",
    ] {
        assert!(!repo.join(gone).exists(), "{gone}");
    }
    assert_eq!(sh(&repo, &["status", "--porcelain"]), "", "clean");
    // 全部排除
    let (all, _) = checkout(vec![], tmp.path().join("b")).await;
    assert!(!all.join("CLAUDE.md").exists() && !all.join("sub/CLAUDE.local.md").exists());
    assert!(
        all.join("odd [1]*?.md").exists(),
        "escaped names are not excluded by accident"
    );
    // 全部保留
    let (keep_all, _) = checkout(
        oberon::checkout::LAYERS.iter().map(|s| s.to_string()).collect(),
        tmp.path().join("c"),
    )
    .await;
    assert!(keep_all.join(".claude/settings.json").exists() && keep_all.join(".mcp.json").exists());

    // agent 修改並 commit -a：被排除的檔案不會被提交為刪除
    std::fs::write(repo.join("src/main.rs"), "y").unwrap();
    sh(&repo, &["checkout", "-q", "-b", "uran/x"]);
    sh(&repo, &["commit", "-q", "-am", "change"]);
    assert_eq!(sh(&repo, &["show", "--name-only", "--format=", "HEAD"]), "src/main.rs");

    // 上游新增新的 Claude 設定；oberon 更新 mirror (這裡以另一個本機 repo 代替) 與排除清單後，
    // agent 自己 fetch + checkout 也不會出現
    for f in ["new/.claude/hooks.json", "x/.MCP.json"] {
        let p = up.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "x").unwrap();
    }
    sh(&up, &["add", "-A"]);
    sh(&up, &["commit", "-q", "-m", "more"]);
    let (mirror, patterns) = checkout(vec!["claude_md".into()], tmp.path().join("mirror")).await;
    std::fs::write(repo.join(".git/info/sparse-checkout"), patterns).unwrap();
    sh(
        &repo,
        &[
            "fetch",
            "-q",
            mirror.to_str().unwrap(),
            "refs/remotes/origin/target:refs/remotes/origin/target",
        ],
    );
    sh(&repo, &["checkout", "-q", "-B", "uran/y", "refs/remotes/origin/target"]);
    assert!(!repo.join("new/.claude").exists() && !repo.join("x/.MCP.json").exists());
    assert_eq!(sh(&repo, &["status", "--porcelain"]), "", "clean after the update");
}

/// 交付到已存在的 repo 前的檢查：agent 關掉 sparse-checkout (任何大小寫、`sparse-checkout disable`、cone、include、
/// worktreeConfig) 或把排除的 Claude 設定還原到工作目錄 (`git show`、`git checkout --`) 時，視為不完整 (拒絕，請 agent 換新路徑)
#[tokio::test]
async fn tampered_sparse_checkout_is_detected() {
    use oberon::checkout::sparse_intact;
    let tmp = tempfile::tempdir().unwrap();
    let up = tmp.path().join("up");
    std::fs::create_dir_all(up.join(".claude")).unwrap();
    sh(&up, &["init", "-q", "-b", "main"]);
    std::fs::write(up.join(".claude/settings.json"), "{}").unwrap();
    std::fs::write(up.join("CLAUDE.md"), "x").unwrap();
    std::fs::write(up.join("README.md"), "x").unwrap();
    sh(&up, &["add", "-A"]);
    sh(&up, &["commit", "-q", "-m", "init"]);
    let url = format!("file://{}", up.display());
    let keep: Vec<String> = vec!["claude_md".into()];
    let fresh = |name: &str| sparse_clone(url.clone(), keep.clone(), tmp.path().join(name));
    let (repo, _) = fresh("ok").await;
    assert!(sparse_intact(&repo, &keep).is_ok(), "untouched");
    // 設定被改
    let cases: [&[&str]; 6] = [
        &["config", "core.spArsecheckout", "false"],
        &["sparse-checkout", "disable"],
        &["config", "core.sparseCheckoutCone", "true"],
        &["config", "--unset", "core.sparseCheckoutCone"],
        &["config", "include.path", "/tmp/x"],
        &["config", "extensions.worktreeConfig", "true"],
    ];
    for (i, args) in cases.iter().enumerate() {
        let (r, _) = fresh(&format!("c{i}")).await;
        sh(&r, args);
        assert!(sparse_intact(&r, &keep).is_err(), "{args:?}");
    }
    // 手寫的變形：行尾註解、引號、續行、includeIf、config.worktree、symlink 的 config
    for (i, extra) in [
        "[core]\n\tsparseCheckout = false ; x\n",
        "[core]\n\tsparseCheckoutCone = \"true\"\n",
        "[core]\n\tsparseCheckout = \\\nfalse\n",
        "[includeIf \"gitdir:/\"]\n\tpath = /tmp/x\n",
        "[CORE]\nSPARSECHECKOUT\n[Core]\nsparsecheckoutcone = yes # c\n",
    ]
    .iter()
    .enumerate()
    {
        let (r, _) = fresh(&format!("h{i}")).await;
        let cfg = r.join(".git/config");
        let mut text = std::fs::read_to_string(&cfg).unwrap();
        text.push_str(extra);
        std::fs::write(&cfg, text).unwrap();
        assert!(sparse_intact(&r, &keep).is_err(), "{extra:?}");
    }
    let (r, _) = fresh("wt").await;
    std::fs::write(r.join(".git/config.worktree"), "").unwrap();
    assert!(sparse_intact(&r, &keep).is_err());
    let (r, _) = fresh("link").await;
    std::fs::rename(r.join(".git/config"), r.join(".git/config.real")).unwrap();
    std::os::unix::fs::symlink(r.join(".git/config.real"), r.join(".git/config")).unwrap();
    assert!(sparse_intact(&r, &keep).is_err());
    // 還原到工作目錄 (設定沒動)：任何深度、大小寫變形
    for (i, path) in [".claude/settings.json", "sub/.CLAUDE/x", "a/b/.mcp.json"]
        .iter()
        .enumerate()
    {
        let (r, _) = fresh(&format!("w{i}")).await;
        let p = r.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "{}").unwrap();
        // 錯誤說明是哪一個 (資料夾時到那一層)
        let e = sparse_intact(&r, &keep).unwrap_err();
        let top = path
            .strip_suffix("/settings.json")
            .or(path.strip_suffix("/x"))
            .unwrap_or(path);
        assert!(e.contains(&format!("`{top}`")), "{path}: {e}");
    }
    // 名稱內的控制字元不進錯誤訊息
    let (r, _) = fresh("esc").await;
    std::fs::create_dir_all(r.join("a\u{1b}[2J\nb/.claude")).unwrap();
    let e = sparse_intact(&r, &keep).unwrap_err();
    assert!(e.contains(".claude`") && !e.contains(['\u{1b}', '\n']), "{e}");
    // 保留的層 (CLAUDE.md) 不算
    let (r, _) = fresh("kept").await;
    assert!(r.join("CLAUDE.md").exists() && sparse_intact(&r, &keep).is_ok());
}

/// 只保留 `.claude/rules/` (`claude_rules`，不含 `claude_dir`)：任何深度、大小寫變形的 `rules/` 留下，
/// `.claude/` 底下其他項目、`ruleſ` 變形、rules 內不保留的層都排除；sparse-checkout、tree 掃描、移除、完整性檢查四者一致
#[tokio::test]
async fn rules_only_keeps_claude_rules() {
    use oberon::checkout::{judge, sparse_intact, strip_claude_files};
    let tmp = tempfile::tempdir().unwrap();
    let up = tmp.path().join("up");
    std::fs::create_dir_all(&up).unwrap();
    sh(&up, &["init", "-q", "-b", "main"]);
    let kept = [
        "README.md",
        "CLAUDE.md",
        ".claude/rules/style.md",
        ".claude/rules/CLAUDE.md",
        "sub/.Claude/Rules/deep/a.md",
        "x/rules/y.md",
    ];
    let gone = [
        ".claude/settings.json",
        ".claude/hooks/x.sh",
        ".claude/rules.md",
        ".claude/ruleſ/x.md",
        ".claude/rules/.mcp.json",
        ".claude/rules/sub/.claude/settings.json",
        "sub/.Claude/skills/s/SKILL.md",
        ".mcp.json",
    ];
    for f in kept.iter().chain(gone.iter()) {
        let p = up.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "x").unwrap();
    }
    sh(&up, &["add", "-A"]);
    sh(&up, &["commit", "-q", "-m", "init"]);
    let keep: Vec<String> = vec!["claude_md".into(), "claude_rules".into()];
    let (repo, patterns) = sparse_clone(format!("file://{}", up.display()), keep.clone(), tmp.path().join("a")).await;
    for f in kept {
        assert!(repo.join(f).exists(), "{f}: {patterns}");
    }
    for f in gone {
        assert!(!repo.join(f).exists(), "{f}: {patterns}");
    }
    assert_eq!(sh(&repo, &["status", "--porcelain"]), "", "clean");
    assert!(sparse_intact(&repo, &keep).is_ok());

    // tree 掃描：排除的路徑停在最上層被排除的那一段，保留的 rules 不列出
    let git = Git::FILE_FOR_TESTS;
    let head = sh(&repo, &["rev-parse", "HEAD"]);
    let hits = git
        .tree_hits(&repo, &[head], |name, ctx| judge(&keep, name, ctx))
        .await
        .unwrap();
    let paths: Vec<&str> = hits.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        paths,
        [
            ".claude/hooks",
            ".claude/rules.md",
            ".claude/rules/.mcp.json",
            ".claude/rules/sub/.claude",
            ".claude/ruleſ",
            ".claude/settings.json",
            ".mcp.json",
            "sub/.Claude/skills",
        ]
    );

    // 繞過：排除的目錄底下 (任何深度) 再放 `.claude/rules/`，只靠 sparse-checkout (agent 自己 fetch、checkout，
    // 沒有 strip_claude_files) 也不能出現；kept 的 rules 底下再出現的 `.claude/` 也排除
    let sneaky = [
        ".claude/commands/.claude/rules/evil.md",
        ".claude/agents/.claude/rules/a.md",
        ".claude/agents/x/y/.CLAUDE/RULES/a.md",
        "sub/.claude/hooks/.claude/rules/x.md",
        ".claude/rules/x/.claude/rules/n.md",
        ".claude/.claude/rules/z.md",
    ];
    for f in sneaky {
        let p = up.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "x").unwrap();
    }
    std::fs::write(up.join(".claude/rules/style.md"), "y").unwrap();
    sh(&up, &["add", "-A"]);
    sh(&up, &["commit", "-q", "-m", "sneaky"]);
    sh(&repo, &["fetch", "-q", &format!("file://{}", up.display()), "main"]);
    sh(&repo, &["checkout", "-q", "--detach", "FETCH_HEAD"]);
    assert_eq!(
        std::fs::read_to_string(repo.join(".claude/rules/style.md")).unwrap(),
        "y"
    );
    for f in sneaky {
        assert!(!repo.join(f).exists(), "{f}: {patterns}");
    }
    let head = sh(&repo, &["rev-parse", "HEAD"]);
    let hits = git
        .tree_hits(&repo, &[head], |name, ctx| judge(&keep, name, ctx))
        .await
        .unwrap();
    for p in [
        ".claude/commands",
        ".claude/agents",
        "sub/.claude/hooks",
        ".claude/rules/x/.claude",
        ".claude/.claude",
    ] {
        assert!(hits.contains(&(p.to_string(), true)), "{p}: {hits:?}");
    }

    // 第二道防線：直接放在目錄中的也只留下 rules
    let plain = tmp.path().join("plain");
    for f in kept.iter().chain(gone.iter()) {
        let p = plain.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "x").unwrap();
    }
    strip_claude_files(&plain, &keep).unwrap();
    for f in kept {
        assert!(plain.join(f).exists(), "{f}");
    }
    for f in gone {
        assert!(!plain.join(f).exists(), "{f}");
    }

    // 還原被排除的設定：視為不完整
    for f in [
        ".claude/settings.json",
        "sub/.Claude/skills/s/SKILL.md",
        ".claude/RULEſ/x.md",
    ] {
        let (r, _) = sparse_clone(
            format!("file://{}", up.display()),
            keep.clone(),
            tmp.path().join(format!("r{}", f.len())),
        )
        .await;
        let p = r.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "{}").unwrap();
        assert!(sparse_intact(&r, &keep).is_err(), "{f}");
    }

    // 不保留 rules：整個 .claude 都排除
    let (none, _) = sparse_clone(
        format!("file://{}", up.display()),
        vec!["claude_md".into()],
        tmp.path().join("b"),
    )
    .await;
    assert!(!none.join(".claude").exists() && !none.join("sub/.Claude").exists());
    assert!(none.join("x/rules/y.md").exists());
}

/// 排除清單：換行無法表示 (fail closed)；特殊字元跳脫
#[test]
fn sparse_patterns_escape_and_refuse() {
    let keep: Vec<String> = vec![];
    let p = oberon::checkout::sparse_patterns(&keep, &["a/.mcp.j\u{17f}on".into(), "b*/.Claude/x".into()]).unwrap();
    assert!(p.starts_with("/*\n"));
    assert!(p.contains("!/a/.mcp.j\u{17f}on\n"), "{p}");
    assert!(p.contains("!/b\\*/.Claude/\n"), "{p}");
    assert!(oberon::checkout::sparse_patterns(&keep, &["x\n/.claude/y".into()]).is_err());
    // 保留的層不列出
    let p = oberon::checkout::sparse_patterns(&["claude_md".into()], &["sub/CLAUDE.md".into()]).unwrap();
    assert!(!p.to_lowercase().contains("claude.md"), "{p}");
}

/// 逐 commit 掃描：中間 commit 加入又刪除的秘密、只出現在 commit 訊息的秘密、merge 帶進來的秘密，最終差異看不到但仍會擋下
#[tokio::test]
async fn secrets_in_intermediate_commits_and_messages_are_found() {
    use oberon::git::Scan;
    use oberon::git::ScanLimits;
    use oberon::push::{LeakScanner, SCAN_LIMITS, SecretDigest, rolling};
    use sha2::{Digest, Sha256};
    let digest = |s: &str| SecretDigest {
        secret: 0,
        len: s.len(),
        rk: rolling(s.as_bytes()),
        sha256: Sha256::digest(s.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    };
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("r");
    std::fs::create_dir_all(&repo).unwrap();
    sh(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "base\n").unwrap();
    sh(&repo, &["add", "-A"]);
    sh(&repo, &["commit", "-q", "-m", "base"]);
    let base = sh(&repo, &["rev-parse", "HEAD"]);
    let secret = "s3cr3t-value-123456";
    let git = Git::FILE_FOR_TESTS;
    let digests = [digest(secret)];
    async fn scan(git: &Git, repo: &Path, range: String, digests: &[SecretDigest]) -> (bool, bool, bool) {
        let base = range.split("..").next().unwrap();
        let sc = |all| LeakScanner::new(digests.to_vec(), all);
        (
            git.scan_diff(repo, base, "HEAD", sc(false), SCAN_LIMITS)
                .await
                .unwrap()
                .found(),
            git.scan_log_patches(repo, &range, sc(false), SCAN_LIMITS)
                .await
                .unwrap()
                .found(),
            git.scan_messages(repo, &range, sc(true), SCAN_LIMITS)
                .await
                .unwrap()
                .found(),
        )
    }
    // 1. 加入又刪除：最終差異沒有，逐 commit 有
    sh(&repo, &["checkout", "-q", "-b", "uran/a"]);
    std::fs::write(repo.join("a.txt"), format!("base\ntoken={secret}\n")).unwrap();
    sh(&repo, &["commit", "-qam", "add"]);
    std::fs::write(repo.join("a.txt"), "base\n").unwrap();
    std::fs::write(repo.join("b.txt"), "ok\n").unwrap();
    sh(&repo, &["add", "-A"]);
    sh(&repo, &["commit", "-qm", "remove"]);
    assert_eq!(
        scan(&git, &repo, format!("{base}..HEAD"), &digests).await,
        (false, true, false)
    );
    // 2. 只在 commit 訊息
    sh(&repo, &["checkout", "-q", "-b", "uran/b", &base]);
    std::fs::write(repo.join("c.txt"), "x\n").unwrap();
    sh(&repo, &["add", "-A"]);
    sh(&repo, &["commit", "-qm", &format!("fix\n\npassword: {secret}")]);
    assert_eq!(
        scan(&git, &repo, format!("{base}..HEAD"), &digests).await,
        (false, false, true)
    );
    // 2b. 只在作者 (agent 可以設定 user.name、user.email)
    sh(&repo, &["checkout", "-q", "-b", "uran/b2", &base]);
    std::fs::write(repo.join("c2.txt"), "x\n").unwrap();
    sh(&repo, &["add", "-A"]);
    sh(
        &repo,
        &["commit", "-qm", "fix", &format!("--author=a <{secret}@x.test>")],
    );
    assert_eq!(
        scan(&git, &repo, format!("{base}..HEAD"), &digests).await,
        (false, false, true)
    );
    // 2c. 位置：訊息的命中帶 commit (不帶內容)
    let head = sh(&repo, &["rev-parse", "HEAD"]);
    let hits = git
        .scan_messages(
            &repo,
            &format!("{base}..HEAD"),
            LeakScanner::new(digests.to_vec(), true),
            SCAN_LIMITS,
        )
        .await
        .unwrap()
        .into_hits();
    assert_eq!(hits.len(), 1);
    assert_eq!(
        (hits[0].section, hits[0].commit.as_deref()),
        ("message", Some(head.as_str()))
    );
    // 1b. 加入又刪除：逐 commit 的命中指向加入的 commit、檔案與行號
    let added = sh(&repo, &["rev-parse", "uran/a~1"]);
    let hits = git
        .scan_log_patches(
            &repo,
            &format!("{base}..uran/a"),
            LeakScanner::new(digests.to_vec(), false),
            SCAN_LIMITS,
        )
        .await
        .unwrap()
        .into_hits();
    assert_eq!(hits.len(), 1);
    assert_eq!(
        (
            hits[0].section,
            hits[0].commit.as_deref(),
            hits[0].file.as_deref(),
            hits[0].line
        ),
        ("commit", Some(added.as_str()), Some("a.txt"), Some(2))
    );
    // 3. 乾淨的歷史：都沒有
    sh(&repo, &["checkout", "-q", "-b", "uran/c", &base]);
    std::fs::write(repo.join("d.txt"), "clean\n").unwrap();
    sh(&repo, &["add", "-A"]);
    sh(&repo, &["commit", "-qm", "clean"]);
    assert_eq!(
        scan(&git, &repo, format!("{base}..HEAD"), &digests).await,
        (false, false, false)
    );
    // 4. merge 帶進加入又刪除的歷史：merge 的第一個 parent 之外的 commit 也逐一掃描
    sh(&repo, &["merge", "-q", "--no-ff", "-m", "merge", "uran/a"]);
    assert!(scan(&git, &repo, format!("{base}..HEAD"), &digests).await.1);
    let sc = || LeakScanner::new(digests.to_vec(), false);
    // 5. range 以 `-` 開頭不會被當成選項
    assert!(
        git.scan_log_patches(&repo, "--output=/tmp/x", sc(), SCAN_LIMITS)
            .await
            .is_err()
    );
    // 6. 超過上限：錯誤 (拒絕 push)，訊息說明原因
    let range = format!("{base}..HEAD");
    let e = git
        .scan_log_patches(
            &repo,
            &range,
            sc(),
            ScanLimits {
                line: 1 << 20,
                total: 10,
            },
        )
        .await
        .unwrap_err();
    assert!(e.contains("bytes of changes to scan for secrets"), "{e}");
    let e = git
        .scan_log_patches(
            &repo,
            &range,
            sc(),
            ScanLimits {
                line: 5,
                total: 1 << 30,
            },
        )
        .await
        .unwrap_err();
    assert!(e.contains("cannot be scanned for secrets"), "{e}");
}

/// 掃原始 commit 物件：宣告其他 encoding、NUL 之後、額外的 header 中的秘密都找得到 (`git log` 的輸出看不到)；
/// 不是 UTF-8 的宣告與讀不懂的 header 另外回報，一般與有簽章的 commit 不受影響
#[tokio::test]
async fn raw_commit_objects_are_scanned() {
    use oberon::git::{Scan, ScanLimits};
    use oberon::push::{LeakScanner, SCAN_LIMITS, SecretDigest, rolling};
    use sha2::{Digest, Sha256};
    let secret = "s3cr3t-value-123456";
    let d = SecretDigest {
        secret: 0,
        len: secret.len(),
        rk: rolling(secret.as_bytes()),
        sha256: Sha256::digest(secret.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    };
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("r");
    std::fs::create_dir_all(&repo).unwrap();
    sh(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "base\n").unwrap();
    sh(&repo, &["add", "-A"]);
    sh(&repo, &["commit", "-q", "-m", "base"]);
    let base = sh(&repo, &["rev-parse", "HEAD"]);
    let tree = sh(&repo, &["rev-parse", "HEAD^{tree}"]);
    let object = |headers: &str, message: &[u8]| {
        let who = "a <a@x.test> 1700000000 +0000";
        let mut b = format!("tree {tree}\nparent {base}\nauthor {who}\ncommitter {who}\n{headers}\n").into_bytes();
        b.extend_from_slice(message);
        let f = tmp.path().join("object");
        std::fs::write(&f, b).unwrap();
        let args = ["hash-object", "-t", "commit", "-w", "--literally", f.to_str().unwrap()];
        sh(&repo, &args)
    };
    let git = Git::FILE_FOR_TESTS;
    let sc = || LeakScanner::new(vec![d.clone()], true);
    let plain = format!("fix\n\npassword: {secret}\n");
    let signed = "gpgsig -----BEGIN PGP SIGNATURE-----\n \n iQEzBAABCAAdFiEE\n -----END PGP SIGNATURE-----\n";
    let nul = format!("fix\n\0\n\0{}\npassword: {secret}\n", "f".repeat(40));
    // (header, 訊息, 含秘密, `git log` 的輸出看得到, 讀得懂)
    let cases: Vec<(String, &[u8], bool, bool, bool)> = vec![
        ("encoding IBM037\n".into(), plain.as_bytes(), true, false, false),
        ("encoding UTF-16LE\n".into(), plain.as_bytes(), true, false, false),
        ("Encoding IBM037\n".into(), b"ok\n", false, false, false),
        ("encoding utf-8\nencoding IBM037\n".into(), b"ok\n", false, false, false),
        ("encoding no-such-encoding\n".into(), b"ok\n", false, false, false),
        ("encoding\n".into(), b"ok\n", false, false, false),
        ("x\u{1}y z\n".into(), b"ok\n", false, false, false),
        (String::new(), nul.as_bytes(), true, false, true),
        (format!("x-note {secret}\n"), b"ok\n", true, false, true),
        (format!("x-note a\n {secret}\n"), b"ok\n", true, false, true),
        (format!("x-{secret} a\n"), b"ok\n", true, false, true),
        // 一般的 commit
        (String::new(), plain.as_bytes(), true, true, true),
        (
            String::new(),
            "修正\n\nencoding IBM037\n".as_bytes(),
            false,
            false,
            true,
        ),
        (String::new(), b"", false, false, true),
        ("encoding UTF-8\n".into(), "修正\n".as_bytes(), false, false, true),
        (signed.into(), b"signed\n", false, false, true),
        (
            format!("encoding utf8\n{signed}change-id abc\n"),
            b"signed\n",
            false,
            false,
            true,
        ),
    ];
    let mut ids = Vec::new();
    for (headers, message, leaks, in_log, readable) in &cases {
        let id = object(headers, message);
        let one = [id.clone()];
        let (s, bad) = git.scan_commits(&repo, &one, sc(), SCAN_LIMITS).await.unwrap();
        assert_eq!(s.found(), *leaks, "{headers:?}");
        for h in s.hits() {
            // 訊息中偽造的 `\0<sha>` 不改變回報的 commit
            assert_eq!((h.section, h.commit.as_ref()), ("message", Some(&id)), "{headers:?}");
        }
        // 沒有值的 `encoding` 是讀不懂的 header
        let why = if headers.to_ascii_lowercase().contains("encoding ") {
            "encoding"
        } else {
            "header"
        };
        let want: Vec<_> = (!readable).then(|| (id.clone(), why)).into_iter().collect();
        assert_eq!(bad, want, "{headers:?}");
        let range = format!("{base}..{id}");
        let s = git.scan_messages(&repo, &range, sc(), SCAN_LIMITS).await.unwrap();
        // UTF-16 長度不合時 git 轉換失敗，輸出原文
        if !headers.contains("UTF-16") {
            assert_eq!(s.found(), *in_log, "{headers:?}");
        }
        ids.push(id);
    }
    // 多個一起掃：每處指向自己的 commit，讀不懂的全部回報
    let (s, bad) = git.scan_commits(&repo, &ids, sc(), SCAN_LIMITS).await.unwrap();
    let want: Vec<_> = cases.iter().zip(&ids).filter(|(c, _)| c.2).map(|(_, id)| id).collect();
    assert_eq!(s.hits().iter().flat_map(|h| &h.commit).collect::<Vec<_>>(), want);
    let want: Vec<_> = cases.iter().zip(&ids).filter(|(c, _)| !c.4).map(|(_, id)| id).collect();
    assert_eq!(bad.iter().map(|(id, _)| id).collect::<Vec<_>>(), want);
    // 上限、不是 commit、不存在：錯誤 (拒絕 push)
    for (line, total) in [(100, 1 << 30), (1 << 20, 300)] {
        let e = git.scan_commits(&repo, &ids, sc(), ScanLimits { line, total }).await;
        assert!(e.unwrap_err().contains("secrets"));
    }
    for id in [tree.clone(), "0".repeat(40)] {
        assert!(git.scan_commits(&repo, &[id], sc(), SCAN_LIMITS).await.is_err());
    }
}

/// 路徑中的秘密：空檔、目錄、空目錄、加入又刪除、要跳脫的字元、像 commit 的檔名、非 UTF-8；
/// 已在 GitLab 上的目錄底下新增的檔案不算
#[tokio::test]
async fn secrets_in_new_paths_are_found() {
    use oberon::push::{LeakScanner, SCAN_LIMITS, SecretDigest, rolling};
    use sha2::{Digest, Sha256};
    let digest = |s: &str| SecretDigest {
        secret: 0,
        len: s.len(),
        rk: rolling(s.as_bytes()),
        sha256: Sha256::digest(s.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    };
    let digests: Vec<_> = ["s3cr3t-value", "q\"\\\n密碼-value", "ab+/cd12==", "old-dir-name"]
        .into_iter()
        .enumerate()
        .map(|(secret, s)| SecretDigest { secret, ..digest(s) })
        .collect();
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("r");
    std::fs::create_dir_all(repo.join("old-dir-name")).unwrap();
    sh(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("old-dir-name/a"), "base\n").unwrap();
    sh(&repo, &["add", "-A"]);
    sh(&repo, &["commit", "-q", "-m", "base"]);
    let base = sh(&repo, &["rev-parse", "HEAD"]);
    let git = Git::FILE_FOR_TESTS;
    let add = |paths: &[&str], message: &str| {
        for p in paths {
            let f = repo.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "").unwrap();
        }
        sh(&repo, &["add", "-A"]);
        sh(&repo, &["commit", "-q", "-m", message]);
        sh(&repo, &["rev-parse", "HEAD"])
    };
    let sha_name = "e".repeat(40);
    let clean = add(&["new/x.txt", &sha_name, "old-dir-name/b", "old-dir-name/c/d"], "clean");
    let empty_file = add(&["a-s3cr3t-value.txt"], "empty file");
    sh(&repo, &["rm", "-q", "a-s3cr3t-value.txt"]);
    let split = add(&["x/ab+/cd12==/y"], "removed, and a secret across directories");
    let quoted = add(&["q\"\\\n密碼-value", &format!("{sha_name}2")], "quoted");
    // 新目錄只回報一次；檔名不同的秘密照樣算
    let dir = add(&["s3cr3t-value/1", "s3cr3t-value/2", "s3cr3t-value/ab+/cd12=="], "dir");
    // 空目錄 (差異看不到)
    let empty = tmp.path().join("empty");
    std::fs::write(&empty, "").unwrap();
    let none = sh(&repo, &["hash-object", "-t", "tree", "-w", empty.to_str().unwrap()]);
    let list = tmp.path().join("tree");
    let mut raw = b"40000 z-s3cr3t-value\0".to_vec();
    raw.extend((0..20).map(|i| u8::from_str_radix(&none[2 * i..2 * i + 2], 16).unwrap()));
    std::fs::write(&list, raw).unwrap();
    let args = ["hash-object", "-t", "tree", "-w", "--literally", list.to_str().unwrap()];
    let tree = sh(&repo, &args);
    let empty_dir = sh(&repo, &["commit-tree", &tree, "-p", &dir, "-m", "empty dir"]);
    let scan = async |range: String| {
        let s = LeakScanner::new(digests.clone(), false).paths();
        git.scan_new_paths(&repo, &range, s, SCAN_LIMITS)
            .await
            .unwrap()
            .into_hits()
    };
    assert!(scan(format!("{base}..{clean}")).await.is_empty());
    let mut hits = scan(format!("{base}..{empty_dir}")).await;
    hits.reverse();
    let at: Vec<_> = hits.iter().map(|h| (h.commit.as_deref().unwrap(), h.digest)).collect();
    let mut want = vec![
        (empty_file.as_str(), Some(0)),
        (&split, Some(2)),
        (&quoted, Some(1)),
        (&dir, Some(0)),
        (&dir, Some(2)),
        (&empty_dir, Some(0)),
    ];
    let sorted = |mut v: Vec<(&str, Option<usize>)>| {
        v.sort();
        v.into_iter().map(|(c, d)| (c.to_string(), d)).collect::<Vec<_>>()
    };
    want.sort();
    assert_eq!(sorted(at), sorted(want));
    let wire = serde_json::to_string(&hits).unwrap();
    assert!(!wire.contains("s3cr3t") && !wire.contains("cd12"), "{wire}");
    // 非 UTF-8 的檔名與沒有 parent 的第一個 commit
    use std::os::unix::ffi::OsStrExt;
    std::fs::write(repo.join(std::ffi::OsStr::from_bytes(b"\xff\xc3s3cr3t-value")), "").unwrap();
    let bytes = add(&[], "bytes");
    assert_eq!(scan(format!("{dir}..{bytes}")).await.len(), 1);
    assert_eq!(scan(empty_file).await.len(), 2);
}

/// 大的差異逐批掃描：超過一批 (SCAN_BATCH) 之後、跨批次邊界的秘密也找得到；hunk 狀態跨批保留
#[tokio::test]
async fn large_diffs_are_scanned_in_batches() {
    use oberon::git::SCAN_BATCH;
    use oberon::git::Scan;
    use oberon::push::{LeakScanner, SCAN_LIMITS, SecretDigest, rolling};
    use sha2::{Digest, Sha256};
    let secret = "s3cr3t-value-123456";
    let d = SecretDigest {
        secret: 0,
        len: secret.len(),
        rk: rolling(secret.as_bytes()),
        sha256: Sha256::digest(secret.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    };
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("r");
    std::fs::create_dir_all(&repo).unwrap();
    sh(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "base\n").unwrap();
    sh(&repo, &["add", "-A"]);
    sh(&repo, &["commit", "-q", "-m", "base"]);
    let base = sh(&repo, &["rev-parse", "HEAD"]);
    // 約 3 批的新增行，秘密在最後
    let line = format!("{}\n", "x".repeat(99));
    let filler = line.repeat(3 * SCAN_BATCH / line.len());
    std::fs::write(repo.join("big.txt"), format!("{filler}token={secret}\n")).unwrap();
    sh(&repo, &["add", "-A"]);
    sh(&repo, &["commit", "-q", "-m", "big"]);
    let git = Git::FILE_FOR_TESTS;
    let sc = || LeakScanner::new(vec![d.clone()], false);
    assert!(
        git.scan_diff(&repo, &base, "HEAD", sc(), SCAN_LIMITS)
            .await
            .unwrap()
            .found()
    );
    assert!(
        git.scan_log_patches(&repo, &format!("{base}..HEAD"), sc(), SCAN_LIMITS)
            .await
            .unwrap()
            .found()
    );
    // 沒有秘密時讀完整段並成功結束
    std::fs::write(repo.join("big.txt"), &filler).unwrap();
    sh(&repo, &["commit", "-qam", "clean"]);
    let head1 = sh(&repo, &["rev-parse", "HEAD~1"]);
    assert!(
        !git.scan_diff(&repo, &head1, "HEAD", sc(), SCAN_LIMITS)
            .await
            .unwrap()
            .found()
    );
}

/// mirror 的 MR head：不在開啟中清單的刪除 (只刪 ref，物件保留)；分支、名稱不合格式的 ref 不動
#[tokio::test]
async fn stale_merge_request_refs_are_pruned_but_objects_stay() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("m");
    std::fs::create_dir_all(&repo).unwrap();
    sh(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a"), "1\n").unwrap();
    sh(&repo, &["add", "-A"]);
    sh(&repo, &["commit", "-qm", "a"]);
    let old = sh(&repo, &["rev-parse", "HEAD"]);
    for r in [
        "refs/merge-requests/1/head",
        "refs/merge-requests/2/head",
        "refs/merge-requests/30/head",
        "refs/merge-requests/2/merge",
        "refs/merge-requests/x/head",
        "refs/heads/feature",
    ] {
        sh(&repo, &["update-ref", r, &old]);
    }
    let git = Git::FILE_FOR_TESTS;
    assert_eq!(git.prune_mr_refs(&repo, &[2, 3]).await.unwrap(), 2);
    let refs = sh(&repo, &["for-each-ref", "--format=%(refname)"]);
    let refs: Vec<&str> = refs.lines().collect();
    assert_eq!(
        refs,
        [
            "refs/heads/feature",
            "refs/heads/main",
            "refs/merge-requests/2/head",
            "refs/merge-requests/2/merge",
            "refs/merge-requests/x/head",
        ]
    );
    // 物件仍在 (agent 的 repo 以 alternates 借用)
    sh(&repo, &["cat-file", "-e", &old]);
    assert_eq!(git.prune_mr_refs(&repo, &[2]).await.unwrap(), 0);
}

/// 重新打包不刪除任何物件：可達的收進一個 pack，不可達的 (分支刪除後的 commit、loose blob) 都留著
#[tokio::test]
async fn repack_keeps_unreachable_objects() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("m");
    std::fs::create_dir_all(&repo).unwrap();
    sh(&repo, &["init", "-q", "--bare"]);
    let work = tmp.path().join("w");
    std::fs::create_dir_all(&work).unwrap();
    sh(&work, &["init", "-q", "-b", "main"]);
    std::fs::write(work.join("a"), "1\n").unwrap();
    sh(&work, &["add", "-A"]);
    sh(&work, &["commit", "-qm", "a"]);
    let gone = sh(&work, &["rev-parse", "HEAD"]);
    sh(&work, &["push", "-q", repo.to_str().unwrap(), "main:refs/heads/tmp"]);
    std::fs::write(work.join("a"), "2\n").unwrap();
    sh(&work, &["commit", "-qam", "b"]);
    let kept = sh(&work, &["rev-parse", "HEAD"]);
    sh(&work, &["push", "-q", repo.to_str().unwrap(), "main:refs/heads/main"]);
    // 分支刪除後 commit 不可達；另加一個不可達的 loose blob
    sh(&repo, &["update-ref", "-d", "refs/heads/tmp"]);
    let blob_file = tmp.path().join("blob");
    std::fs::write(&blob_file, "dangling\n").unwrap();
    let blob = sh(&repo, &["hash-object", "-w", blob_file.to_str().unwrap()]);
    let git = Git::FILE_FOR_TESTS;
    let (before, _) = git.object_counts(&repo).await.unwrap();
    git.repack_keep_all(&repo).await.unwrap();
    let (after, packs) = git.object_counts(&repo).await.unwrap();
    assert_eq!(packs, 1);
    assert!(after < before, "{before} -> {after}");
    for obj in [&gone, &kept, &blob] {
        sh(&repo, &["cat-file", "-e", obj]);
    }
}

//! 以實際執行 binary 的方式驗證 CLI 的輸出與 exit code。
//!
//! 不碰容器引擎：只測參數解析、資料目錄、設定與專案檢查這些執行前就會失敗 (或不需要引擎) 的路徑。
//! `HOME` 與 `URAN_HOME` 一律指向暫存目錄，不碰真實的 `~/.uran`。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[cfg(target_os = "linux")]
mod common;

struct Env {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    uran: PathBuf,
}

fn env() -> Env {
    let tmp = tempfile::Builder::new().prefix("uran-cli").tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let home = base.join("home");
    std::fs::create_dir_all(&home).unwrap();
    Env {
        uran: home.join(".uran"),
        home,
        _tmp: tmp,
    }
}

fn run(e: &Env, cwd: &Path, args: &[&str], stdin: Option<&str>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_uran"))
        .args(args)
        .current_dir(cwd)
        .env("HOME", &e.home)
        .env_remove("URAN_HOME")
        // 測試不使用容器引擎：PATH 中沒有 podman、docker
        .env("PATH", "/nonexistent-uran-test")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to run uran");
    if let Some(input) = stdin {
        // uran 提早結束 (例如參數錯誤) 時寫入會 BrokenPipe：以 exit code 與輸出判斷結果
        if let Err(e) = child.stdin.take().unwrap().write_all(input.as_bytes()) {
            assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe, "{e}");
        }
    }
    drop(child.stdin.take());
    child.wait_with_output().unwrap()
}

fn uran(args: &[&str]) -> Output {
    let e = env();
    run(&e, &e.home.clone(), args, None)
}

/// umask 002 (Debian 等的預設) 的電腦也能用：資料夾建成 group 不可寫；舊版建的，錯誤裡的指令一次修好
#[test]
fn claude_dirs_do_not_depend_on_umask() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    let list = || {
        let out = Command::new("/bin/sh")
            .args(["-c", "umask 002; exec \"$0\" claude list", env!("CARGO_BIN_EXE_uran")])
            .env("HOME", &e.home)
            .env_remove("URAN_HOME")
            .output()
            .unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    assert_eq!(list(), (true, String::new()));
    let dir = e.uran.join("claude");
    for sub in ["skills", "rules"] {
        let sub = dir.join(sub);
        let mode = std::fs::metadata(&sub).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
        std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o775)).unwrap();
    }
    let (ok, err) = list();
    assert!(!ok);
    let fix = err.split_once("run: ").unwrap().1.trim();
    assert_eq!(fix, format!("chmod -R go-w '{}'", dir.display()));
    assert!(Command::new("/bin/sh").args(["-c", fix]).status().unwrap().success());
    assert_eq!(list(), (true, String::new()));
}

/// 以 root 執行測試時 (例如容器內)，agent 會在準備階段拒絕
fn is_root() -> bool {
    Command::new("id")
        .arg("-u")
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn version_prints_package_version() {
    let out = uran(&["--version"]);
    assert!(out.status.success());
    assert_eq!(stdout(&out), format!("uran {}\n", env!("CARGO_PKG_VERSION")));
}

#[test]
fn help_lists_subcommands() {
    let out = uran(&["--help"]);
    assert!(out.status.success());
    let text = stdout(&out);
    for sub in [
        "start", "stop", "down", "agent", "status", "audit", "logs", "network", "package", "secret", "config", "db",
        "claude", "update",
    ] {
        assert!(text.contains(&format!("  {sub} ")), "{sub}");
    }
    for gone in ["shell", "project", "worker", "build", "auto"] {
        assert!(!text.contains(&format!("  {gone} ")), "{gone}");
    }
}

#[test]
fn no_argument_shows_help_and_fails() {
    let out = uran(&[]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("Usage"));
}

#[test]
fn unknown_subcommand_exits_with_2() {
    let out = uran(&["no-such-command"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("no-such-command"));
}

#[cfg(unix)]
#[test]
fn data_directory_is_created_private() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    let out = run(&e, &e.home, &["network", "list"], None);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "api.anthropic.com\nplatform.claude.com\n");
    let mode = std::fs::metadata(&e.uran).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
    assert!(e.uran.join("build/compose.yml").is_file());
    assert!(e.uran.join("build/config/egress/_global.txt").is_file());
}

#[test]
fn network_and_package_allowlists_are_edited_through_commands() {
    let e = env();
    let ok = |args: &[&str]| {
        let out = run(&e, &e.home, args, None);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
        out
    };
    // 引擎不在時只存檔
    ok(&["network", "allow", "Example.COM"]);
    // GitHub 預設不放行：使用者加入後才出現在白名單 (大小寫正規化)，也能再移除
    ok(&["network", "allow", "GitHub.com"]);
    assert_eq!(
        stdout(&ok(&["network", "list"])),
        "api.anthropic.com\nplatform.claude.com\nexample.com\ngithub.com\n"
    );
    let allowlist = std::fs::read_to_string(e.uran.join("build/config/egress/_global.txt")).unwrap();
    assert!(allowlist.lines().any(|l| l == "github.com"), "{allowlist}");
    ok(&["network", "remove", "github.com"]);
    assert_eq!(
        run(&e, &e.home, &["network", "remove", "github.com"], None)
            .status
            .code(),
        Some(2),
        "removing an entry that is not there fails"
    );
    // Claude Code 必要的網域不能移除 (不分大小寫)
    for domain in ["api.anthropic.com", "Platform.Claude.com"] {
        let out = run(&e, &e.home, &["network", "remove", domain], None);
        assert_eq!(out.status.code(), Some(2), "{domain}");
        assert!(stderr(&out).contains("cannot be removed"), "{}", stderr(&out));
    }
    // 永久轉送的確認說的是 port，不是網域
    ok(&["env", "add", "dev"]);
    let out = run(&e, &e.home, &["env", "set", "dev", "forwards", "3000"], None);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stderr(&out).contains("ports") && !stderr(&out).contains("domains"),
        "{}",
        stderr(&out)
    );
    ok(&["env", "set", "dev", "domains_mode", "append"]);
    let out = run(&e, &e.home, &["env", "set", "dev", "domains", "a.example.com"], None);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("domains or packages"), "{}", stderr(&out));
    assert_eq!(
        stdout(&ok(&["network", "list"])),
        "api.anthropic.com\nplatform.claude.com\nexample.com\n"
    );
    let allowlist = std::fs::read_to_string(e.uran.join("build/config/egress/_global.txt")).unwrap();
    assert!(
        allowlist.ends_with("api.anthropic.com\nplatform.claude.com\nexample.com\n"),
        "{allowlist}"
    );
    for bad in [
        &["network", "allow", ".com"][..],
        &["network", "allow", "nip.io"],
        &["network", "allow", ".github.com"],
    ] {
        let out = run(&e, &e.home, bad, None);
        assert_eq!(out.status.code(), Some(2), "{bad:?}");
    }
    ok(&["network", "allow", ".github.com", "--yes"]);
    // 暫停：留在清單上 (標 paused)，egress 的白名單沒有它；恢復含子網域的需 --yes；大小寫不同、必要的網域、
    // 重複暫停都拒絕
    let global = || std::fs::read_to_string(e.uran.join("build/config/egress/_global.txt")).unwrap();
    ok(&["network", "pause", ".github.com"]);
    assert!(stdout(&ok(&["network", "list"])).contains(".github.com (paused)\n"));
    assert!(!global().lines().any(|l| l == ".github.com"), "{}", global());
    for bad in [
        &["network", "pause", ".github.com"][..],
        &["network", "pause", "api.anthropic.com"],
        &["network", "pause", "nothere.example"],
        &["network", "resume", ".github.com"],
        &["network", "resume", "example.com"],
    ] {
        assert_eq!(run(&e, &e.home, bad, None).status.code(), Some(2), "{bad:?}");
    }
    ok(&["network", "pause", "EXAMPLE.com"]);
    ok(&["network", "resume", "example.com"]);
    ok(&["network", "resume", ".github.com", "--yes"]);
    assert!(global().lines().any(|l| l == ".github.com"));
    ok(&["package", "allow", "npm", "react"]);
    assert_eq!(
        run(&e, &e.home, &["package", "allow", "npm", "*"], None).status.code(),
        Some(2)
    );
    assert_eq!(stdout(&ok(&["package", "list"])), "npm react\n");
    let portia = std::fs::read_to_string(e.uran.join("build/config/portia.toml")).unwrap();
    assert!(portia.contains("\"react\""), "{portia}");
    let audit = std::fs::read_dir(e.uran.join("state/audit")).unwrap().count();
    assert_eq!(audit, 1, "changes are audited");
}

/// 繞過：網域的移除不分大小寫 (清單已正規化為小寫)；尾點等變形視為不同的項目，移除失敗 (不回報成功)，
/// 清單與 egress 讀取的白名單都不變
#[test]
fn network_remove_variants_never_fake_success() {
    let e = env();
    let ok = |args: &[&str]| {
        let out = run(&e, &e.home, args, None);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
    };
    let global = || std::fs::read_to_string(e.uran.join("build/config/egress/_global.txt")).unwrap();
    ok(&["network", "allow", "example.com"]);
    for bad in [
        "example.com.",
        "www.example.com",
        ".example.com",
        "example.com%2e",
        "example.co",
    ] {
        let out = run(&e, &e.home, &["network", "remove", bad], None);
        assert_eq!(out.status.code(), Some(2), "{bad}");
        assert!(global().lines().any(|l| l == "example.com"), "{bad}: unchanged");
    }
    ok(&["network", "remove", "EXAMPLE.Com"]);
    assert!(!global().to_ascii_lowercase().contains("example.com"), "{}", global());
    // 放行規則只引用目錄掛載的白名單；舊的單檔白名單不再寫出
    let access = std::fs::read_to_string(e.uran.join("build/config/access.conf")).unwrap();
    assert!(
        access.contains("dstdomain -n \"/etc/squid/env/_global.txt\""),
        "{access}"
    );
    assert!(!e.uran.join("build/config/allowlist.txt").exists());
}

/// `uran package upstream`：私有 registry 的新增、順序、移除；憑證只從 stdin 進到秘密與 portia 的掛載目錄，
/// 不出現在 `settings.toml`、`portia.toml`、輸出與稽核。
#[test]
fn package_upstreams_are_managed_through_commands() {
    const TOKEN: &str = "s3cret-registry-token";
    let e = env();
    let go = |args: &[&str], stdin: Option<&str>| run(&e, &e.home, args, stdin);
    let ok = |args: &[&str], stdin: Option<&str>| {
        let out = go(args, stdin);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
        assert!(!stdout(&out).contains(TOKEN) && !stderr(&out).contains(TOKEN));
        stdout(&out)
    };
    let fails = |args: &[&str], stdin: Option<&str>| {
        let out = go(args, stdin);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", stdout(&out));
        assert!(!stderr(&out).contains(TOKEN) && !stderr(&out).contains("hunter2"));
        stderr(&out)
    };
    let read = |rel: &str| std::fs::read_to_string(e.uran.join(rel)).unwrap();
    let default = "npm 1 public https://registry.npmjs.org/ (default)\n\
                   nuget 1 public https://api.nuget.org/v3/index.json (default)\n";
    assert_eq!(ok(&["package", "upstream", "list"], None), default);

    let url = "https://nexus.corp/repository/npm";
    let add = ["package", "upstream", "add", "npm", "nexus", url, "--auth", "bearer"];
    // 需 --yes；拒絕時不讀憑證、不存檔
    assert!(fails(&add, Some(TOKEN)).contains("--yes"));
    assert!(!e.uran.join("secrets/registry-nexus").exists());
    // 繞過：明文、帳密、query、路徑穿越、內部服務、名稱、PyPI、apikey 只限 NuGet
    for bad in [
        &[
            "package",
            "upstream",
            "add",
            "npm",
            "nexus",
            "http://nexus.corp/npm/",
            "--yes",
        ][..],
        &[
            "package",
            "upstream",
            "add",
            "npm",
            "nexus",
            "https://u:hunter2@nexus.corp/",
            "--yes",
        ],
        &[
            "package",
            "upstream",
            "add",
            "npm",
            "nexus",
            "https://nexus.corp/?t=hunter2",
            "--yes",
        ],
        &[
            "package",
            "upstream",
            "add",
            "npm",
            "nexus",
            "https://nexus.corp/a/../b/",
            "--yes",
        ],
        &[
            "package",
            "upstream",
            "add",
            "npm",
            "nexus",
            "https://nexus.corp/a/%2e%2e/",
            "--yes",
        ],
        &[
            "package",
            "upstream",
            "add",
            "npm",
            "nexus",
            "HTTPS://nexus.corp/",
            "--yes",
        ],
        &[
            "package",
            "upstream",
            "add",
            "npm",
            "nexus",
            "https://miranda/",
            "--yes",
        ],
        &[
            "package",
            "upstream",
            "add",
            "npm",
            "nexus",
            "https://localhost/",
            "--yes",
        ],
        &[
            "package",
            "upstream",
            "add",
            "npm",
            "../x",
            "https://nexus.corp/",
            "--yes",
        ],
        &[
            "package",
            "upstream",
            "add",
            "npm",
            "public",
            "https://nexus.corp/",
            "--yes",
        ],
        &[
            "package",
            "upstream",
            "add",
            "pypi",
            "nexus",
            "https://nexus.corp/simple/",
            "--yes",
        ],
        &[
            "package",
            "upstream",
            "add",
            "nuget",
            "nexus",
            "https://nexus.corp/nuget/",
            "--yes",
        ],
        &[
            "package", "upstream", "add", "npm", "nexus", url, "--auth", "apikey", "--yes",
        ],
        &[
            "package",
            "upstream",
            "add",
            "npm",
            "nexus",
            url,
            "--ca",
            "/nonexistent/ca.pem",
            "--yes",
        ],
    ] {
        fails(bad, Some(TOKEN));
    }
    // Basic 必須是 帳號:密碼
    let basic = [
        "package", "upstream", "add", "npm", "nexus", url, "--auth", "basic", "--yes",
    ];
    fails(&basic, Some("hunter2\n"));
    assert_eq!(ok(&["package", "upstream", "list"], None), default, "nothing was saved");
    assert!(!e.uran.join("secrets/registry-nexus").exists());

    let mut yes = add.to_vec();
    yes.push("--yes");
    ok(&yes, Some(&format!("{TOKEN}\n")));
    assert_eq!(
        ok(&["package", "upstream", "list"], None).lines().collect::<Vec<_>>()[..2],
        [
            "npm 1 nexus https://nexus.corp/repository/npm/ auth=bearer secret=registry-nexus",
            "npm 2 public https://registry.npmjs.org/",
        ]
    );
    fails(&yes, Some(TOKEN));
    let portia = read("build/config/portia.toml");
    assert!(
        portia.contains("credential_file = \"/etc/portia/registry/nexus\""),
        "{portia}"
    );
    assert_eq!(read("build/config/registry/nexus"), format!("{TOKEN}\n"));
    assert_eq!(read("secrets/registry-nexus"), format!("{TOKEN}\n"));
    // 憑證只在秘密與 portia 的掛載目錄
    for rel in ["settings.toml", "build/config/portia.toml", "build/compose.yml"] {
        assert!(!read(rel).contains(TOKEN), "{rel}");
    }
    for f in std::fs::read_dir(e.uran.join("state/audit")).unwrap() {
        let text = std::fs::read_to_string(f.unwrap().path()).unwrap();
        assert!(!text.contains(TOKEN), "audit");
        assert!(text.contains("package.upstream"), "{text}");
    }
    // agent 的 egress 白名單不因此放寬
    assert!(!read("build/config/egress/_global.txt").contains("nexus"));
    assert!(ok(&["secret", "list"], None).contains("registry-nexus"));

    // 更換憑證；上游還在時不可刪除；沒有這個上游的名稱不接受
    ok(&["secret", "set", "registry-nexus"], Some("rotated-token\n"));
    assert_eq!(read("build/config/registry/nexus"), "rotated-token\n");
    assert!(fails(&["secret", "unset", "registry-nexus"], None).contains("remove it first"));
    fails(&["secret", "set", "registry-other"], Some("x\n"));
    fails(&["secret", "set", "registry-../github"], Some("x\n"));

    // redirect 到公有 registry 的處理：預設拒絕；改成 next 需 --yes (說明風險)，改回 deny 不必
    let redirect = ["package", "upstream", "public-redirect", "npm", "nexus", "next"];
    let why = fails(&redirect, None);
    assert!(
        why.contains("--yes") && why.contains("public package of the same name"),
        "{why}"
    );
    assert!(!read("build/config/portia.toml").contains("public_redirect"));
    ok(&[&redirect[..], &["--yes"]].concat(), None);
    assert!(ok(&["package", "upstream", "list"], None).contains("secret=registry-nexus public_redirect=next\n"));
    assert!(read("build/config/portia.toml").contains("public_redirect = \"next\""));
    for bad in [
        &[
            "package",
            "upstream",
            "public-redirect",
            "npm",
            "public",
            "next",
            "--yes",
        ][..],
        &[
            "package",
            "upstream",
            "public-redirect",
            "npm",
            "missing",
            "next",
            "--yes",
        ],
        &[
            "package",
            "upstream",
            "public-redirect",
            "nuget",
            "nexus",
            "next",
            "--yes",
        ],
        &[
            "package",
            "upstream",
            "public-redirect",
            "pypi",
            "nexus",
            "next",
            "--yes",
        ],
        &[
            "package",
            "upstream",
            "public-redirect",
            "npm",
            "nexus",
            "follow",
            "--yes",
        ],
        &[
            "package",
            "upstream",
            "public-redirect",
            "npm",
            "nexus",
            "NEXT",
            "--yes",
        ],
    ] {
        fails(bad, None);
    }
    ok(
        &["package", "upstream", "public-redirect", "npm", "nexus", "deny"],
        None,
    );
    assert!(!read("build/config/portia.toml").contains("public_redirect"));
    assert!(!read("settings.toml").contains("public_redirect"));

    // 順序：public 排到私有之前需 --yes
    let order = ["package", "upstream", "order", "npm", "public", "nexus"];
    assert!(fails(&order, None).contains("--yes"));
    fails(&["package", "upstream", "order", "npm", "nexus"], None);
    fails(&["package", "upstream", "order", "npm", "nexus", "nexus"], None);
    ok(&[&order[..], &["--yes"]].concat(), None);
    assert!(ok(&["package", "upstream", "list"], None).starts_with("npm 1 public"));
    ok(&["package", "upstream", "order", "npm", "nexus", "public"], None);

    // 移除私有 registry 會讓它的套件名稱改由公有 registry 解析：需 --yes；憑證一併刪除
    let remove = ["package", "upstream", "remove", "npm", "nexus"];
    assert!(fails(&remove, None).contains("--yes"));
    fails(&["package", "upstream", "remove", "npm", "missing", "--yes"], None);
    ok(&[&remove[..], &["--yes"]].concat(), None);
    assert_eq!(ok(&["package", "upstream", "list"], None), default);
    assert!(!e.uran.join("secrets/registry-nexus").exists());
    assert!(!e.uran.join("build/config/registry/nexus").exists());
    assert!(!read("build/config/portia.toml").contains("upstreams"));
    assert!(!read("settings.toml").contains("upstreams"));

    // 私有 CA 與 http：明確的選項
    let ca = e.home.join("ca.pem");
    std::fs::write(&ca, "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n").unwrap();
    let key = e.home.join("key.pem");
    std::fs::write(&key, "-----BEGIN PRIVATE KEY-----\nMIIB\n-----END PRIVATE KEY-----\n").unwrap();
    let feed = "http://10.1.2.3:8081/repository/nuget/index.json";
    let nuget = |ca: &Path| {
        let ca = ca.to_str().unwrap().to_string();
        [
            "package",
            "upstream",
            "add",
            "nuget",
            "feed",
            feed,
            "--allow-http",
            "--ca",
            &ca,
            "--yes",
        ]
        .map(String::from)
    };
    let args = nuget(&key);
    fails(&args.iter().map(String::as_str).collect::<Vec<_>>(), None);
    let args = nuget(&ca);
    ok(&args.iter().map(String::as_str).collect::<Vec<_>>(), None);
    assert!(
        ok(&["package", "upstream", "list"], None)
            .contains("nuget 1 feed http://10.1.2.3:8081/repository/nuget/index.json ca http\nnuget 2 public"),
    );
    assert!(read("build/config/registry/feed.ca.pem").contains("BEGIN CERTIFICATE"));
    let portia = read("build/config/portia.toml");
    assert!(
        portia.contains("allow_http = true") && portia.contains("ca_file = \"/etc/portia/registry/feed.ca.pem\""),
        "{portia}"
    );
}

/// 主機稽核的全部內容
fn audit_text(e: &Env) -> String {
    std::fs::read_dir(e.uran.join("state/audit"))
        .unwrap()
        .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
        .collect()
}

/// CLI 的放寬記 `loosening: true`，不是放寬的為 `false`
#[test]
fn cli_loosenings_are_audited() {
    let e = env();
    let last = |args: &[&str]| {
        let out = run(&e, &e.home, args, None);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
        audit_text(&e).lines().last().unwrap().to_string()
    };
    last(&["env", "add", "web"]);
    let l = last(&["env", "set", "web", "forwards", "3000", "--yes"]);
    assert!(l.contains("\"loosening\":true"), "{l}");
    let l = last(&["env", "set", "web", "idle_minutes", "45"]);
    assert!(l.contains("\"loosening\":false"), "{l}");
    let l = last(&["config", "set", "agent.decoys", "false", "--yes"]);
    assert!(l.contains("\"loosening\":true"), "{l}");
    let l = last(&["config", "set", "agent.decoys", "true"]);
    assert!(l.contains("\"loosening\":false"), "{l}");
}

/// `uran env mcp`：沒有 `--yes` 不開放網域；沒勾選前沒有 Agent 能用；移除後設定不留下
#[test]
fn env_mcp_servers_need_confirmation_and_an_allowed_agent() {
    let e = env();
    let uran = |args: &[&str]| run(&e, &e.home, args, None);
    let settings = || std::fs::read_to_string(e.uran.join("settings.toml")).unwrap_or_default();
    let url = "https://mcp.example.com/mcp";
    let add = ["env", "mcp", "add", "default", "sentry", url];
    let out = uran(&add);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stderr(&out).contains("connect to mcp.example.com") && stderr(&out).contains("--yes"),
        "{}",
        stderr(&out)
    );
    for bad in [
        ["env", "mcp", "add", "default", "uran", url, "--yes"],
        ["env", "mcp", "add", "default", "x", "http://mcp.example.com/", "--yes"],
        ["env", "mcp", "add", "default", "x", "https://10.0.0.1:8443/", "--yes"],
        ["env", "mcp", "add", "missing", "x", url, "--yes"],
    ] {
        assert_eq!(uran(&bad).status.code(), Some(2), "{bad:?}");
    }
    assert!(!settings().contains("mcp"), "{}", settings());
    let out = uran(&[&add[..], &["--secret", "MISSING", "--yes"]].concat());
    assert!(stderr(&out).contains("no secret MISSING"), "{}", stderr(&out));

    let out = uran(&[&add[..], &["--yes"]].concat());
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(audit_text(&e).contains("environments.default.mcp"));
    assert_eq!(uran(&["agent", "dev", "--mcp", "ghost"]).status.code(), Some(2));
    let out = uran(&["agent", "dev", "--mcp", "sentry"]);
    assert!(
        stdout(&out).contains("MCP servers sentry"),
        "{}{}",
        stdout(&out),
        stderr(&out)
    );
    let list = stdout(&uran(&["env", "mcp", "list", "default"]));
    assert!(list.contains(url) && list.contains("agents: dev"), "{list}");
    let out = uran(&["env", "mcp", "login", "default", "sentry"]);
    assert!(stderr(&out).contains("needs a terminal"), "{}", stderr(&out));

    assert!(uran(&["env", "mcp", "remove", "default", "sentry"]).status.success());
    assert!(!settings().contains("sentry"), "{}", settings());
    assert_eq!(
        uran(&["env", "mcp", "remove", "default", "sentry"]).status.code(),
        Some(2)
    );
}

/// `uran env secret`：值只從 stdin 進來，不出現在輸出、設定與稽核；不能用的名稱在讀值之前就拒絕
#[test]
fn env_secrets_are_set_from_stdin_and_never_shown() {
    let e = env();
    let secret = |args: &[&str], stdin: Option<&str>| {
        let args: Vec<&str> = ["env", "secret"].iter().chain(args).copied().collect();
        let out = run(&e, &e.home, &args, stdin);
        assert!(!format!("{}{}", stdout(&out), stderr(&out)).contains("0123456789"));
        out
    };
    let set = ["set", "default", "SENTRY_TOKEN"];
    let out = secret(
        &[&set[..], &["--about", "read-only"]].concat(),
        Some("sntrys-0123456789\n"),
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let out = secret(&["set", "default", "GITLAB_TOKEN"], Some("token-0123456789"));
    assert!(stderr(&out).contains("without uran's approvals"), "{}", stderr(&out));
    // 省略 --about 時說明不變
    assert!(secret(&set, Some("sntrys-0123456789-new")).status.success());
    let list = stdout(&secret(&["list", "default"], None));
    assert!(list.contains("SENTRY_TOKEN") && list.contains("read-only"), "{list}");
    let file = e.uran.join("secrets/env-default.SENTRY_TOKEN");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "sntrys-0123456789-new\n");
    for (args, value) in [
        (["set", "default", "PATH"], "0123456789"),
        (["set", "default", "https_proxy"], "0123456789"),
        (["set", "default", "../github"], "0123456789"),
        (["set", "missing", "SENTRY_TOKEN"], "0123456789"),
        (["set", "../x", "SENTRY_TOKEN"], "0123456789"),
        (["set", "default", "SHORT"], "0123456"),
        (["set", "default", "TWO_LINES"], "0123456789\n0123456789"),
        (["unset", "default", "MISSING"], ""),
    ] {
        assert_eq!(secret(&args, Some(value)).status.code(), Some(2), "{args:?}");
    }
    // 其他指令不能繞過規則直接寫檔
    let out = run(&e, &e.home, &["secret", "set", "env-default.PATH"], Some("0123456789"));
    assert_eq!(out.status.code(), Some(2));
    let out = run(&e, &e.home, &["secret", "unset", "env-default.SENTRY_TOKEN"], None);
    assert!(stderr(&out).contains("uran env secret unset"), "{}", stderr(&out));
    assert!(file.exists());
    assert!(secret(&["unset", "default", "SENTRY_TOKEN"], None).status.success());
    assert!(!file.exists());
    let toml = std::fs::read_to_string(e.uran.join("settings.toml")).unwrap();
    let log = audit_text(&e);
    assert!(!toml.contains("0123456789") && !toml.contains("SENTRY_TOKEN"), "{toml}");
    assert!(
        !log.contains("0123456789") && log.contains("environments.default.secrets"),
        "{log}"
    );
}

/// `uran env secret-file`：內容不出現在輸出、設定與稽核；不能用的名稱、來源與 key 都不留下檔案
#[test]
fn env_secret_files_are_copied_and_never_shown() {
    let e = env();
    let source = e.home.join("source.env");
    std::fs::write(
        &source,
        "DB_PASSWORD=hunter2-0123456789\nMODE=production\nPIN_KEY=1234\n",
    )
    .unwrap();
    let source = source.to_str().unwrap().to_string();
    let file = |args: &[&str]| {
        let args: Vec<&str> = ["env", "secret-file"].iter().chain(args).copied().collect();
        let out = run(&e, &e.home, &args, None);
        assert!(!format!("{}{}", stdout(&out), stderr(&out)).contains("0123456789"));
        out
    };
    let out = file(&["set", "default", "app.env", &source, "--about", "for the API"]);
    assert_eq!(
        stdout(&out),
        "masked: DB_PASSWORD\nnot masked: MODE\ntoo short to mask: PIN_KEY\nsaved; agents in default can read /secrets/app.env now\n",
        "{}",
        stderr(&out)
    );
    let saved = e.uran.join("secret-files/0/app.env");
    assert!(std::fs::read_to_string(&saved).unwrap().contains("hunter2-0123456789"));
    // 省略來源檔時只改遮蔽的選擇，說明不變
    let out = file(&["set", "default", "app.env", "--mask", "MODE", "--plain", "DB_PASSWORD"]);
    assert!(
        stdout(&out).starts_with("masked: MODE\nnot masked: DB_PASSWORD\n"),
        "{}",
        stderr(&out)
    );
    let list = stdout(&file(&["list", "default"]));
    assert!(list.contains("app.env") && list.contains("for the API"), "{list}");
    let big = e.home.join("big");
    std::fs::write(&big, "x".repeat(65 * 1024)).unwrap();
    let big = big.to_str().unwrap().to_string();
    for args in [
        &["set", "default", "../../secrets/github", &source][..],
        &["set", "default", ".mask.json", &source],
        &["set", "default", "App.env", &source],
        &["set", "missing", "a.env", &source],
        &["set", "../x", "a.env", &source],
        &["set", "default", "a.env", &big],
        &["set", "default", "a.env", "/missing"],
        &["set", "default", "a.env"],
        &["set", "default", "app.env", "--mask", "NOT_THERE"],
        &["unset", "default", "missing"],
    ] {
        assert_eq!(file(args).status.code(), Some(2), "{args:?}");
    }
    assert!(!e.uran.join("secrets/github").exists());
    assert!(file(&["unset", "default", "app.env"]).status.success());
    assert!(!saved.exists());
    // 只留下要檢查哪些工具結果的標記，沒有內容
    let left: Vec<_> = std::fs::read_dir(e.uran.join("secret-files/0"))
        .unwrap()
        .map(|f| f.unwrap().file_name())
        .collect();
    assert_eq!(left, [".scan-results"]);
    let toml = std::fs::read_to_string(e.uran.join("settings.toml")).unwrap();
    let log = audit_text(&e);
    assert!(!toml.contains("0123456789") && !toml.contains("app.env"), "{toml}");
    assert!(
        !log.contains("0123456789") && log.contains("environments.default.secret_files"),
        "{log}"
    );
}

/// `uran claude add`、`remove`：與 WebUI 相同的稽核 (含本機路徑的來源)；別的程序持有全域鎖時等它放開才寫入
#[test]
fn claude_changes_are_audited_and_wait_for_the_lock() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    let skill = e.home.join("review");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "# review").unwrap();
    std::fs::set_permissions(&skill, std::fs::Permissions::from_mode(0o700)).unwrap();
    let ok = |args: &[&str]| {
        let out = run(&e, &e.home, args, None);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
        out
    };
    ok(&["claude", "list"]);
    let lock = uran::lock::Lock::acquire_at(&e.uran.join(uran::lock::START_FILE), "busy").unwrap();
    let held = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(1500));
        drop(lock);
    });
    let out = ok(&["claude", "add", skill.to_str().unwrap(), "--yes"]);
    held.join().unwrap();
    assert!(stderr(&out).contains("waiting"), "{}", stderr(&out));
    let text = audit_text(&e);
    assert!(
        text.contains("\"claude_added\"") && text.contains("skills/review"),
        "{text}"
    );
    ok(&["claude", "remove", "skills/review", "--yes"]);
    assert!(audit_text(&e).contains("\"claude_removed\""));
}

#[test]
fn package_learn_needs_confirmation_and_is_bounded() {
    let e = env();
    let code = |args: &[&str]| run(&e, &e.home, args, None).status.code();
    let portia = || std::fs::read_to_string(e.uran.join("build/config/portia.toml")).unwrap();
    assert_eq!(code(&["package", "learn", "start"]), Some(2), "needs --yes");
    assert_eq!(
        code(&["package", "learn", "start", "--minutes", "61", "--yes"]),
        Some(2)
    );
    assert_eq!(code(&["package", "learn", "start", "--minutes", "0", "--yes"]), Some(2));
    assert_eq!(code(&["package", "learn", "review"]), Some(2), "nothing to review");
    assert!(!e.uran.join("state/learn.toml").exists());
    assert!(!portia().contains("[learn]"));

    let out = run(
        &e,
        &e.home,
        &["package", "learn", "start", "--minutes", "5", "--yes"],
        None,
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(audit_text(&e).contains("\"loosening\":true"));
    let text = portia();
    let until: u64 = text
        .lines()
        .find_map(|l| l.strip_prefix("until_unix = "))
        .expect("[learn] until_unix")
        .parse()
        .unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert!(until > now && until <= now + 5 * 60, "{until} vs {now}");
    assert_eq!(code(&["package", "learn", "start", "--yes"]), Some(2), "already active");
    assert_eq!(code(&["package", "learn", "review"]), Some(2), "still active");
    let status = run(&e, &e.home, &["package", "list"], None);
    assert!(stderr(&status).contains("learn mode"), "{}", stderr(&status));

    // stop：立即結束並移除 [learn]；審查需要容器引擎 (這裡沒有) 而失敗，狀態保留以便重試
    let out = run(&e, &e.home, &["package", "learn", "stop"], None);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stdout(&out).contains("stopped"), "{}", stdout(&out));
    assert!(!portia().contains("[learn]"), "{}", portia());
    let state = std::fs::read_to_string(e.uran.join("state/learn.toml")).unwrap();
    assert!(state.contains("ended = true"), "{state}");
    assert_eq!(code(&["package", "learn", "start", "--yes"]), Some(2), "review first");
    assert_eq!(code(&["package", "learn", "review"]), Some(2), "needs the engine");
    assert!(e.uran.join("state/learn.toml").exists());
}

#[test]
fn secrets_are_read_from_stdin_and_never_printed() {
    let e = env();
    let out = run(
        &e,
        &e.home,
        &["secret", "set", "anthropic-api-key"],
        Some("sk-ant-api03-secretvalue\n"),
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let list = run(&e, &e.home, &["secret", "list"], None);
    let text = stdout(&list);
    assert!(
        text.lines()
            .any(|l| l.starts_with("anthropic-api-key") && l.contains(" set ")),
        "{text}"
    );
    assert!(!text.contains("secretvalue") && !stderr(&list).contains("secretvalue"));
    let audit_dir = e.uran.join("state/audit");
    for entry in std::fs::read_dir(audit_dir).unwrap() {
        let body = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        assert!(!body.contains("secretvalue"), "audit must not contain the value");
    }
    // 值放在參數會被拒絕 (留在 shell history)
    assert_eq!(
        run(&e, &e.home, &["secret", "set", "anthropic-api-key", "v"], None)
            .status
            .code(),
        Some(2)
    );
    // 舊版的 GitHub PAT：不能設定，還存著時列出，可以移除
    let pat = e.uran.join("secrets/github");
    let list = || String::from_utf8(run(&e, &e.home, &["secret", "list"], None).stdout).unwrap();
    assert!(!list().contains("\ngithub "));
    std::fs::write(&pat, "ghp_old\n").unwrap();
    assert!(list().contains("\ngithub ") && !list().contains("ghp_old"));
    assert!(run(&e, &e.home, &["secret", "unset", "github"], None).status.success());
    assert!(!pat.exists());
    // 已移除的秘密名稱一律拒絕
    for gone in [
        "github",
        "job-anthropic-api-key",
        "oberon-token",
        "oberon-webhook-secret",
    ] {
        assert_eq!(
            run(&e, &e.home, &["secret", "set", gone], Some("x")).status.code(),
            Some(2),
            "{gone}"
        );
    }
}

#[test]
fn config_keys_are_checked() {
    let e = env();
    assert!(
        run(&e, &e.home, &["config", "set", "agent.memory", "4g"], None)
            .status
            .success()
    );
    for (k, v) in [
        ("worker.allow_internal", "true"),
        ("project_roots", "/Volumes/x"),
        ("agent.memory", "4x"),
    ] {
        assert_eq!(
            run(&e, &e.home, &["config", "set", k, v], None).status.code(),
            Some(2),
            "{k}"
        );
    }
    let get = run(&e, &e.home, &["config", "get", "agent.memory"], None);
    assert_eq!(stdout(&get).trim(), "\"4g\"");
}

#[test]
fn workspace_is_configured_with_confirmation() {
    let e = env();
    let base = e.home.parent().unwrap().to_path_buf();
    let out = |args: &[&str]| run(&e, &e.home, args, None);
    let get = || stdout(&out(&["config", "get", "workspace"])).trim().to_string();
    let quoted = |p: &Path| format!("{:?}", p.display().to_string());
    // 未設定時顯示實際使用的位置
    assert_eq!(get(), quoted(&e.home.join("uran-workspace")));
    assert!(stdout(&out(&["config", "get"])).contains("workspace = "));
    let ws = base.join("work");
    let ws_s = ws.to_str().unwrap();
    // 需要 --yes
    let r = out(&["config", "set", "workspace", ws_s]);
    assert_eq!(r.status.code(), Some(2));
    assert!(stderr(&r).contains("--yes"), "{}", stderr(&r));
    assert!(!ws.exists());
    let link = base.join("link");
    std::fs::create_dir(base.join("real")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(base.join("real"), &link).unwrap();
    let bad = [
        "relative".to_string(),
        format!("{ws_s}/../x"),
        "/".into(),
        e.home.display().to_string(),
        base.display().to_string(),
        e.uran.join("ws").display().to_string(),
        base.join("unmounted/ws").display().to_string(),
        format!("{ws_s},x"),
        format!("{ws_s}:x"),
        format!("{ws_s}\nx"),
        link.display().to_string(),
        link.join("ws").display().to_string(),
        "/etc/uran".into(),
    ];
    for v in &bad {
        let r = out(&["config", "set", "workspace", v, "--yes"]);
        assert_eq!(r.status.code(), Some(2), "{v:?}: {}", stderr(&r));
    }
    assert!(
        !base.join("unmounted").exists(),
        "intermediate directories are not created"
    );
    assert!(!base.join("real/ws").exists());
    assert_eq!(get(), quoted(&e.home.join("uran-workspace")), "unchanged");
    // 設定：舊位置的資料不搬移
    let r = out(&["config", "set", "workspace", ws_s, "--yes"]);
    assert!(r.status.success(), "{}", stderr(&r));
    assert!(stdout(&r).contains("left as is"), "{}", stdout(&r));
    assert_eq!(get(), quoted(&ws));
    let settings = std::fs::read_to_string(e.uran.join("settings.toml")).unwrap();
    assert!(settings.contains(&format!("workspace = {}", quoted(&ws))), "{settings}");
    // agent 使用設定的位置 (沒有容器引擎：準備好資料夾後失敗)
    if !is_root() {
        assert_eq!(out(&["agent", "reviewer"]).status.code(), Some(2));
        assert!(ws.join("reviewer").is_dir());
        assert!(!e.home.join("uran-workspace").exists());
    }
    // 有 session 時拒絕變更
    let sessions = e.uran.join("state/sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let mine = sessions.join(std::process::id().to_string());
    std::fs::write(&mine, "").unwrap();
    let r = out(&["config", "unset", "workspace"]);
    assert_eq!(r.status.code(), Some(2));
    assert!(stderr(&r).contains("session"), "{}", stderr(&r));
    assert_eq!(get(), quoted(&ws));
    std::fs::remove_file(&mine).unwrap();
    // 恢復預設值不需 --yes
    let r = out(&["config", "unset", "workspace"]);
    assert!(r.status.success(), "{}", stderr(&r));
    assert_eq!(get(), quoted(&e.home.join("uran-workspace")));
    assert!(
        !std::fs::read_to_string(e.uran.join("settings.toml"))
            .unwrap()
            .contains("workspace")
    );
    assert!(ws.join("reviewer").is_dir() || is_root(), "old data is kept");
    assert_eq!(out(&["config", "unset", "nope"]).status.code(), Some(2));
}

#[cfg(unix)]
#[test]
fn hand_edited_workspace_fails_closed_at_start() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    let base = e.home.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&e.uran).unwrap();
    std::fs::set_permissions(&e.uran, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::create_dir(base.join("real")).unwrap();
    std::os::unix::fs::symlink(base.join("real"), base.join("link")).unwrap();
    let settings = e.uran.join("settings.toml");
    for bad in [
        "relative".to_string(),
        "/".into(),
        base.join("link").display().to_string(),
        base.join("unmounted/ws").display().to_string(),
        e.uran.join("ws").display().to_string(),
        e.home.display().to_string(),
        format!("{}/a,b", base.display()),
    ] {
        std::fs::write(&settings, format!("workspace = {bad:?}\n")).unwrap();
        std::fs::set_permissions(&settings, std::fs::Permissions::from_mode(0o600)).unwrap();
        for cmd in [&["start"][..], &["agent"]] {
            let out = run(&e, &e.home, cmd, None);
            assert_eq!(out.status.code(), Some(2), "{bad:?}");
            let err = stderr(&out);
            assert!(
                err.contains("settings.toml") && err.contains("uran config unset workspace"),
                "{bad:?}: {err}"
            );
            assert!(!err.contains("container engine"), "refused before the engine: {err}");
        }
        assert!(!base.join("unmounted").exists());
        assert!(!base.join("real/main").exists());
        // 設定錯了也能恢復預設值
        assert!(
            run(&e, &e.home, &["config", "unset", "workspace"], None)
                .status
                .success()
        );
    }
}

#[test]
fn agent_names_are_validated_before_anything_runs() {
    let e = env();
    for bad in ["Main", "../x", "a/b", "a_b", "1a"] {
        let out = run(&e, &e.home, &["agent", bad], None);
        assert_eq!(out.status.code(), Some(2), "{bad}");
        assert!(stderr(&out).contains("invalid agent name"), "{}", stderr(&out));
    }
    assert!(
        !e.home.join("uran-workspace").exists(),
        "nothing created for invalid names"
    );
}

#[test]
fn agent_prepares_its_folder_and_needs_an_engine() {
    let e = env();
    // 沒有容器引擎：準備好資料夾後失敗 (exit 2)；以 root 執行時在準備階段就拒絕
    let out = run(&e, &e.home, &["agent", "reviewer"], None);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    if is_root() {
        assert!(stderr(&out).contains("owned by root"), "{}", stderr(&out));
        return;
    }
    assert!(stderr(&out).contains("container engine"), "{}", stderr(&out));
    assert!(e.home.join("uran-workspace/reviewer").is_dir());
    // ~/.claude 的來源在 agent home 之外；agent home 裡只有空的掛載點
    assert!(e.uran.join("agent/claude/rules").is_dir());
    assert!(e.uran.join("agent/home/.claude").is_dir());
    assert!(!e.uran.join("agent/home/.claude/rules").exists());
    for cmd in [&["start"][..], &["stop"], &["down"], &["status"]] {
        assert_eq!(run(&e, &e.home, cmd, None).status.code(), Some(2), "{cmd:?}");
    }
}

/// stop、down 會中斷 session：有 session (含編輯容器) 時在碰容器引擎之前拒絕
#[test]
fn stop_and_down_are_refused_while_sessions_are_open() {
    let e = env();
    assert!(run(&e, &e.home, &["network", "list"], None).status.success());
    let sessions = e.uran.join("state/sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::write(sessions.join(std::process::id().to_string()), "").unwrap();
    for cmd in ["stop", "down"] {
        let out = run(&e, &e.home, &[cmd], None);
        assert_eq!(out.status.code(), Some(2), "{cmd}: {}", stderr(&out));
        let err = stderr(&out);
        assert!(
            err.contains("1 agent session(s) are open; exit them first"),
            "{cmd}: {err}"
        );
        assert!(
            !err.contains("container engine"),
            "{cmd}: refused before the engine: {err}"
        );
    }
}

#[test]
fn start_rebuild_is_refused_while_sessions_are_open() {
    let e = env();
    assert!(run(&e, &e.home, &["network", "list"], None).status.success());
    let sessions = e.uran.join("state/sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    // 這個測試程序還活著：視為開著的 session
    let live = sessions.join(std::process::id().to_string());
    std::fs::write(&live, "").unwrap();
    let out = run(&e, &e.home, &["start", "--rebuild"], None);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    let err = stderr(&out);
    assert!(
        err.contains("1 agent session(s) are open; exit them first (--rebuild recreates the agent container)"),
        "{err}"
    );
    assert!(!err.contains("container engine"), "refused before the engine: {err}");
    assert!(
        !e.home.join("uran-workspace").exists(),
        "refused before preparing paths"
    );
    // session 結束後不再因此拒絕 (之後因沒有容器引擎或以 root 執行而失敗)
    std::fs::remove_file(&live).unwrap();
    let out = run(&e, &e.home, &["start", "--rebuild"], None);
    assert_eq!(out.status.code(), Some(2));
    assert!(!stderr(&out).contains("session(s) are open"), "{}", stderr(&out));
}

#[test]
fn image_max_age_days_is_configured() {
    let e = env();
    let get = |e: &Env| stdout(&run(e, &e.home, &["config", "get", "agent.image_max_age_days"], None));
    assert_eq!(get(&e).trim(), "7");
    for v in ["0", "30", "365"] {
        assert!(
            run(&e, &e.home, &["config", "set", "agent.image_max_age_days", v], None)
                .status
                .success(),
            "{v}"
        );
        assert_eq!(get(&e).trim(), v);
    }
    for bad in ["366", "-1", "7d", "", "1.5"] {
        let out = run(&e, &e.home, &["config", "set", "agent.image_max_age_days", bad], None);
        assert_eq!(out.status.code(), Some(2), "{bad}");
    }
    assert_eq!(get(&e).trim(), "365", "unchanged after a rejected value");
    assert!(
        run(&e, &e.home, &["config", "unset", "agent.image_max_age_days"], None)
            .status
            .success()
    );
    assert_eq!(get(&e).trim(), "7");
}

/// agent.npm_min_age_days：預設 3；縮短冷卻期是放寬 (需 --yes)，延長與 unset (回到 3) 不需；不合法的值不寫入
#[test]
fn npm_cooldown_is_configured() {
    let e = env();
    let key = "agent.npm_min_age_days";
    let get = |e: &Env| stdout(&run(e, &e.home, &["config", "get", key], None));
    let set = |e: &Env, v: &str, yes: bool| {
        let mut args = vec!["config", "set", key, v];
        if yes {
            args.push("--yes");
        }
        run(e, &e.home, &args, None)
    };
    assert_eq!(get(&e).trim(), "3");
    assert!(set(&e, "7", false).status.success(), "longer cooldown needs no --yes");
    assert_eq!(get(&e).trim(), "7");
    let out = set(&e, "6", false);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("--yes"), "{}", stderr(&out));
    assert_eq!(get(&e).trim(), "7");
    assert!(!set(&e, "0", false).status.success(), "disabling needs --yes");
    assert!(set(&e, "0", true).status.success());
    assert_eq!(get(&e).trim(), "0");
    for bad in ["366", "-1", "3d", "", "1.5", "+3", "３"] {
        let out = set(&e, bad, true);
        assert_eq!(out.status.code(), Some(2), "{bad}");
    }
    assert_eq!(get(&e).trim(), "0", "unchanged after a rejected value");
    assert!(run(&e, &e.home, &["config", "unset", key], None).status.success());
    assert_eq!(get(&e).trim(), "3");
}

/// agent.apt_packages：加入套件是放寬 (需 --yes)；清空與 unset 不需；不合法的名稱不寫入
#[test]
fn apt_packages_need_confirmation() {
    let e = env();
    let get = |e: &Env| stdout(&run(e, &e.home, &["config", "get", "agent.apt_packages"], None));
    assert_eq!(get(&e).trim(), "[]");
    let out = run(
        &e,
        &e.home,
        &["config", "set", "agent.apt_packages", "ffmpeg imagemagick"],
        None,
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("add --yes"), "{}", stderr(&out));
    assert_eq!(get(&e).trim(), "[]", "not saved without --yes");
    let set = |v: &str| run(&e, &e.home, &["config", "set", "agent.apt_packages", v, "--yes"], None);
    assert!(set("ffmpeg imagemagick").status.success());
    assert_eq!(get(&e).trim(), r#"["ffmpeg", "imagemagick"]"#);
    for bad in [
        "-oDpkg::Pre-Invoke::=id",
        "--allow-unauthenticated",
        "ffmpeg;id",
        "$(id)",
        "pkg=1.0",
        "pkg:amd64",
        "FFmpeg",
        "a",
    ] {
        assert_eq!(set(bad).status.code(), Some(2), "{bad}");
    }
    assert_eq!(
        get(&e).trim(),
        r#"["ffmpeg", "imagemagick"]"#,
        "unchanged after rejected values"
    );
    // 縮小不需 --yes
    let out = run(&e, &e.home, &["config", "set", "agent.apt_packages", "ffmpeg"], None);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        run(&e, &e.home, &["config", "unset", "agent.apt_packages"], None)
            .status
            .success()
    );
    assert_eq!(get(&e).trim(), "[]");
}

/// 手動修改 settings.toml 的不合法套件：`uran start`、`uran agent` 在偵測容器引擎前拒絕，仍可 unset
#[cfg(unix)]
#[test]
fn hand_edited_apt_packages_fail_closed_at_start() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    std::fs::create_dir_all(&e.uran).unwrap();
    std::fs::set_permissions(&e.uran, std::fs::Permissions::from_mode(0o700)).unwrap();
    let settings = e.uran.join("settings.toml");
    for bad in [
        r#"["-oAPT::Get::AllowUnauthenticated=true"]"#,
        r#"["foo bar"]"#,
        r#"["foo\nbar"]"#,
        r#"["pkg=1.0"]"#,
        r#"["jq", "jq"]"#,
        r#"[""]"#,
    ] {
        std::fs::write(&settings, format!("[agent]\napt_packages = {bad}\n")).unwrap();
        std::fs::set_permissions(&settings, std::fs::Permissions::from_mode(0o600)).unwrap();
        for cmd in [&["start"][..], &["start", "--rebuild"], &["agent"]] {
            let out = run(&e, &e.home, cmd, None);
            assert_eq!(out.status.code(), Some(2), "{bad} {cmd:?}");
            let err = stderr(&out);
            assert!(
                err.contains("agent.apt_packages") && err.contains("uran config unset agent.apt_packages"),
                "{bad}: {err}"
            );
            assert!(!err.contains("container engine"), "refused before the engine: {err}");
        }
        assert!(
            run(&e, &e.home, &["config", "unset", "agent.apt_packages"], None)
                .status
                .success(),
            "{bad}"
        );
    }
}

#[cfg(unix)]
#[test]
fn agent_refuses_unsafe_workspaces() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    // workspace 是指向資料目錄的 symlink
    std::fs::create_dir_all(&e.uran).unwrap();
    std::fs::set_permissions(&e.uran, std::fs::Permissions::from_mode(0o700)).unwrap();
    let ws = e.home.join("uran-workspace");
    std::os::unix::fs::symlink(&e.uran, &ws).unwrap();
    let out = run(&e, &e.home, &["agent"], None);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("is a symlink"), "{}", stderr(&out));
    std::fs::remove_file(&ws).unwrap();
    // agent 自己的資料夾被換成 symlink (容器內可寫)：不跟隨
    std::fs::create_dir(&ws).unwrap();
    let outside = e.home.join("secret-stuff");
    std::fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, ws.join("main")).unwrap();
    let out = run(&e, &e.home, &["agent"], None);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(std::fs::read_dir(&outside).unwrap().next().is_none());
}

#[test]
fn data_directory_inside_the_workspace_is_refused() {
    let e = env();
    let ws = e.home.join("uran-workspace");
    let data = ws.join("data");
    std::fs::create_dir_all(&data).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_uran"))
        .args(["agent"])
        .current_dir(&e.home)
        .env("HOME", &e.home)
        .env("URAN_HOME", &data)
        .env("PATH", "/nonexistent-uran-test")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("overlaps"), "{}", stderr(&out));
}

#[test]
fn invalid_settings_are_rejected() {
    let e = env();
    std::fs::create_dir_all(&e.uran).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&e.uran, std::fs::Permissions::from_mode(0o700)).unwrap();
        let settings = e.uran.join("settings.toml");
        std::fs::write(&settings, "engine = \"nerdctl\"").unwrap();
        std::fs::set_permissions(&settings, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let out = run(&e, &e.home, &["status"], None);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("settings.toml"));
}

#[test]
fn tasks_are_managed_without_the_daemon() {
    let e = env();
    let ok = |args: &[&str], stdin: Option<&str>| {
        let out = run(&e, &e.home, args, stdin);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
        stdout(&out)
    };
    assert_eq!(
        ok(&["task", "add", "review MR !3"], Some("please review\n")),
        "added task 1\n"
    );
    // 終端機控制字元與換行在輸出時被換掉 (任務內容可能來自他人)
    ok(&["task", "add", "evil\u{1b}[2J\u{202e}title"], Some(""));
    let list = ok(&["task", "list"], None);
    assert!(list.contains("review MR !3"), "{list}");
    assert!(list.contains("evil?[2J?title"), "{list}");
    assert!(!list.contains('\u{1b}'));
    ok(&["task", "cancel", "1"], None);
    assert!(!ok(&["task", "list"], None).contains("review MR"));
    assert!(ok(&["task", "list", "--all"], None).contains("cancelled"));
    // 再次取消、不存在的任務、空標題、過大的內文
    for (args, stdin) in [
        (&["task", "cancel", "1"][..], None),
        (&["task", "cancel", "99"], None),
        (&["task", "add", "  "], Some("")),
    ] {
        assert_eq!(run(&e, &e.home, args, stdin).status.code(), Some(2), "{args:?}");
    }
    let big = "x".repeat(64 * 1024 + 1);
    assert_eq!(
        run(&e, &e.home, &["task", "add", "t"], Some(&big)).status.code(),
        Some(2)
    );
    // 指定給 Agent：只限開了任務佇列的 (--modes 的 chat 可寫可不寫；大小寫不同的模式拒絕)
    ok(&["agent", "chatty", "--effort", "high"], None);
    ok(&["agent", "queue", "--modes", "chat,tasks"], None);
    let out = run(&e, &e.home, &["agent", "queue", "--modes", "Tasks"], None);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    let out = run(&e, &e.home, &["task", "add", "t", "--agent", "chatty"], Some(""));
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stderr(&out).contains("chatty has the task queue off"),
        "{}",
        stderr(&out)
    );
    ok(&["task", "add", "t", "--agent", "queue"], Some(""));
    let settings = std::fs::read_to_string(e.uran.join("settings.toml")).unwrap();
    assert!(
        settings.contains("modes = [\"tasks\"]") && settings.contains("effort = \"high\""),
        "{settings}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(e.uran.join("state/tasks.db"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn approvals_are_decided_once_from_the_cli() {
    let e = env();
    let ok = |args: &[&str]| {
        let out = run(&e, &e.home, args, None);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
        stdout(&out)
    };
    ok(&["task", "add", "t"]);
    let id = {
        let s = uran::tasks::Store::open_at(&e.uran.join("state/tasks.db"), None).unwrap();
        // 摘要含 GitLab 來的分支名稱：終端機控制字元不可輸出
        s.request_approval(1, "main", "push ci", "h", "push uran/\u{1b}[2Jx", &"a".repeat(40))
            .unwrap();
        s.request_approval(1, "main", "push ci", "h2", "second", "").unwrap()
    };
    let list = ok(&["approval", "list"]);
    assert!(list.contains("push ci") && list.contains("pending"), "{list}");
    assert!(!list.contains('\u{1b}'), "{list}");
    // 留言與描述保留換行：清單仍是一筆一行，內容不能假裝成另一筆
    let fake = {
        let s = uran::tasks::Store::open_at(&e.uran.join("state/tasks.db"), None).unwrap();
        s.request_approval(
            1,
            "main",
            "gitlab comment",
            "h3",
            "comment: hi\n#99  pending  main  push ci\r\n#98\tpending",
            "",
        )
        .unwrap()
    };
    let list = ok(&["approval", "list"]);
    assert_eq!(list.lines().filter(|l| l.contains("pending")).count(), 3, "{list}");
    assert!(!list.lines().any(|l| l.trim_start().starts_with("#9")), "{list}");
    assert!(list.contains("comment: hi #99  pending"), "{list}");
    ok(&["approval", "deny", &fake.to_string()]);
    // 全文：每一行縮排 (不能假裝成別的欄位)，不輸出控制字元
    let long = {
        let s = uran::tasks::Store::open_at(&e.uran.join("state/tasks.db"), None).unwrap();
        s.request_approval_of(
            1,
            "main",
            "gitlab comment",
            "h4",
            "ONLY the first",
            "",
            "a\napproval 9 (approved)\u{1b}[2J\nEND",
            20,
        )
        .unwrap()
    };
    let shown = ok(&["approval", "show", &long.to_string()]);
    assert!(shown.contains("text to send (") && shown.contains("\n  END"), "{shown}");
    assert!(shown.contains("\n  approval 9") && !shown.contains('\u{1b}'), "{shown}");
    assert!(!run(&e, &e.home, &["approval", "show", "999"], None).status.success());
    ok(&["approval", "deny", &long.to_string()]);
    ok(&["approval", "approve", "1"]);
    ok(&["approval", "deny", &id.to_string()]);
    assert!(!ok(&["approval", "list"]).contains("pending"));
    let all = ok(&["approval", "list", "--all"]);
    assert!(all.contains("approved") && all.contains("denied"), "{all}");
    // 已決定、不存在、非數字：不可再改
    for args in [
        &["approval", "approve", "1"][..],
        &["approval", "deny", "1"],
        &["approval", "approve", "99"],
        &["approval", "approve", "-1"],
        &["approval", "approve", "1;x"],
    ] {
        assert_ne!(run(&e, &e.home, args, None).status.code(), Some(0), "{args:?}");
    }
}

/// `uran repo list|remove`：列出登記、只刪登記 (檔案不動)；別的 agent、不存在的路徑、不合法的 agent 名稱拒絕；
/// agent 寫的路徑中的控制字元不輸出
#[test]
fn registered_repos_are_listed_and_removed_from_the_cli() {
    let e = env();
    let ok = |args: &[&str]| {
        let out = run(&e, &e.home, args, None);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
        stdout(&out)
    };
    ok(&["task", "list"]);
    {
        let s = uran::tasks::Store::open_at(&e.uran.join("state/tasks.db"), None).unwrap();
        s.register_repo("main", "gitlab/g/p/-/repo", 7, "g/p").unwrap();
        s.register_repo("main", "work/x\u{1b}[2J", 8, "g/q").unwrap();
        s.register_repo("other", "gitlab/g/p/-/repo", 7, "g/p").unwrap();
    }
    let files = e.home.join("uran-workspace/main/gitlab/g/p/-/repo");
    std::fs::create_dir_all(&files).unwrap();
    let all = ok(&["repo", "list"]);
    assert!(all.contains("other") && all.contains("g/q"), "{all}");
    assert!(!all.contains('\u{1b}'), "{all}");
    assert!(!ok(&["repo", "list", "--agent", "main"]).contains("other"));
    // 大小寫不同、agent 看到的 /workspace 路徑也接受
    let out = ok(&["repo", "remove", "main", "/workspace/main/GitLab/g/p/-/repo/"]);
    assert!(out.contains("removed gitlab/g/p/-/repo"), "{out}");
    assert!(files.is_dir(), "the files are kept");
    let list = ok(&["repo", "list"]);
    assert!(
        list.contains("other") && list.lines().filter(|l| l.contains("gitlab/g/p/-/repo")).count() == 1,
        "{list}"
    );
    for args in [
        &["repo", "remove", "main", "gitlab/g/p/-/repo"][..],
        &["repo", "remove", "nobody", "work/x"],
        &["repo", "remove", "../main", "gitlab/g/p/-/repo"],
        &["repo", "list", "--agent", "Main!"],
    ] {
        assert_ne!(run(&e, &e.home, args, None).status.code(), Some(0), "{args:?}");
    }
}

/// `uran secret set` 在終端機輸入時不回顯 (stty 需要沿用終端機的 stdin；設成 /dev/null 時 stty 失敗、秘密顯示在畫面與
/// scrollback)。以 util-linux 的 `script` 建立 pty 實際輸入；沒有 `script` (例如 macOS 的 BSD 版參數不同) 時略過。
#[cfg(target_os = "linux")]
#[test]
fn secret_input_is_not_echoed_on_a_terminal() {
    let script = Path::new("/usr/bin/script");
    if !script.exists() {
        common::skip("URAN_REQUIRE_TOOL_TESTS", "/usr/bin/script not found");
        return;
    }
    let e = env();
    let cmd = format!("{} secret set claude-oauth-token", env!("CARGO_BIN_EXE_uran"));
    let mut child = Command::new(script)
        .args(["-qec", &cmd, "/dev/null"])
        .env("HOME", &e.home)
        .env_remove("URAN_HOME")
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // 像使用者一樣，看到提示後才輸入
    let mut stdout = child.stdout.take().unwrap();
    let mut shown = Vec::new();
    let mut buf = [0u8; 256];
    while !String::from_utf8_lossy(&shown).contains("claude-oauth-token: ") {
        let n = std::io::Read::read(&mut stdout, &mut buf).unwrap();
        assert!(n > 0, "no prompt: {}", String::from_utf8_lossy(&shown));
        shown.extend_from_slice(&buf[..n]);
    }
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"sk-NOECHO0123456789abcdef\n")
        .unwrap();
    std::io::Read::read_to_end(&mut stdout, &mut shown).unwrap();
    let out = child.wait_with_output().unwrap();
    let shown = String::from_utf8_lossy(&shown);
    assert!(out.status.success(), "{shown}");
    assert!(shown.contains("claude-oauth-token: "), "prompt shown: {shown}");
    assert!(!shown.contains("NOECHO"), "secret echoed on the terminal: {shown}");
    let saved = std::fs::read_to_string(e.uran.join("secrets/claude-oauth-token")).unwrap();
    assert_eq!(saved.trim(), "sk-NOECHO0123456789abcdef", "value saved");
}

/// `uran config edit claude|claude-settings`：以 $EDITOR 編輯 ~/.uran/claude/；格式錯誤、編輯器失敗時原檔不變，
/// symlink 等不安全的狀態在開編輯器前就拒絕
#[test]
fn config_edit_claude_validates_before_saving() {
    let e = env();
    let edit = |target: &str, script: &str| {
        let editor = e.home.join("fake-editor");
        std::fs::write(&editor, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&editor, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        Command::new(env!("CARGO_BIN_EXE_uran"))
            .args(["config", "edit", target])
            .current_dir(&e.home)
            .env("HOME", &e.home)
            .env_remove("URAN_HOME")
            .env_remove("VISUAL")
            .env("EDITOR", &editor)
            .env("PATH", "/nonexistent-uran-test")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let dir = e.uran.join("claude");
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();

    // 第一次：建立預設值；沒有修改
    let out = edit("claude-settings", "exit 0");
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("no changes"));
    let default = read("settings.json");
    assert!(default.contains("\"language\""), "{default}");
    assert!(read("CLAUDE.md").starts_with("# 個人層級指示"));

    // 合法的修改：存檔並提示 uran start
    let out = edit("claude-settings", r#"printf '{"effortLevel":"high"}' > "$1""#);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("uran start"));
    assert_eq!(read("settings.json"), r#"{"effortLevel":"high"}"#);

    // 不合法的 JSON：原檔不變，編輯內容留在 .rejected
    for bad in [
        r#"printf '{effortLevel: high}' > "$1""#,
        r#"printf '[]' > "$1""#,
        r#"printf '' > "$1""#,
    ] {
        let out = edit("claude-settings", bad);
        assert_eq!(out.status.code(), Some(2), "{bad}");
        assert_eq!(read("settings.json"), r#"{"effortLevel":"high"}"#, "{bad}: unchanged");
        assert!(stderr(&out).contains("settings.json.rejected"), "{}", stderr(&out));
    }
    // .rejected 是最後一次被拒絕的編輯內容
    assert_eq!(read("settings.json.rejected"), "");
    // 超過 256 KiB：拒絕 (剛好 256 KiB 可以)
    let sized = |n: usize| format!(r#"/usr/bin/head -c {n} /dev/zero | /usr/bin/tr '\000' a > "$1""#);
    let out = edit("claude", &sized(256 * 1024 + 1));
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("256 KiB"), "{}", stderr(&out));
    assert!(read("CLAUDE.md").starts_with("# 個人層級指示"));
    assert_eq!(read("CLAUDE.md.rejected").len(), 256 * 1024 + 1);
    let out = edit("claude", &sized(256 * 1024));
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(read("CLAUDE.md").len(), 256 * 1024);
    let out = edit("claude", r#"printf '# 個人層級指示\n' > "$1""#);
    assert!(out.status.success(), "{}", stderr(&out));
    // 編輯器把暫存檔換成 symlink：拒絕，不讀連結指向的檔案
    let out = edit("claude", r#"/bin/rm "$1"; /bin/ln -s /etc/passwd "$1""#);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(read("CLAUDE.md").starts_with("# 個人層級指示"));
    // 編輯器失敗：原檔不變
    let out = edit("claude", r#"printf 'half' > "$1"; exit 1"#);
    assert_eq!(out.status.code(), Some(2));
    assert!(read("CLAUDE.md").starts_with("# 個人層級指示"));
    // CLAUDE.md：任意 UTF-8 文字
    let out = edit("claude", r#"printf '# Puck 個人層級指示\n' > "$1""#);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(read("CLAUDE.md"), "# Puck 個人層級指示\n");
    // 非 UTF-8：拒絕
    let out = edit("claude", r#"printf '\377\376' > "$1""#);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(read("CLAUDE.md"), "# Puck 個人層級指示\n");
    // 編輯期間原檔被別人 (WebUI、uran claude add) 改過：不蓋掉，編輯的內容留在 .rejected
    let out = edit(
        "claude",
        &format!(
            r#"printf 'mine\n' > "$1"; printf 'theirs\n' > '{}'"#,
            dir.join("CLAUDE.md").display()
        ),
    );
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("while you were editing"), "{}", stderr(&out));
    assert_eq!(read("CLAUDE.md"), "theirs\n");
    assert_eq!(read("CLAUDE.md.rejected"), "mine\n");
    // 暫存檔不留下
    assert!(!dir.join(".CLAUDE.md.edit").exists() && !dir.join(".settings.json.edit").exists());
    // settings.json 被換成 symlink：開編輯器前就拒絕 (不會讀或寫到連結指向的檔案)
    std::fs::remove_file(dir.join("settings.json")).unwrap();
    std::os::unix::fs::symlink("/etc/passwd", dir.join("settings.json")).unwrap();
    let marker = e.home.join("editor-ran");
    // 以 shell 內建指令建立標記 (PATH 是空的，外部指令一律找不到，不能用來證明編輯器沒執行)
    let out = edit("claude-settings", &format!(": > '{}'", marker.display()));
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("symlink"), "{}", stderr(&out));
    assert!(!marker.exists(), "editor must not run");
    std::fs::remove_file(dir.join("settings.json")).unwrap();
    std::fs::write(dir.join("settings.json"), "{}").unwrap();
    let out = edit("claude-settings", &format!(": > '{}'", marker.display()));
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(marker.exists(), "the marker works when the editor runs");
    // 不支援的對象
    let out = edit("managed-settings", "exit 0");
    assert_eq!(out.status.code(), Some(2));
}

/// 等待確認的遷移：`config set` 與 `unset` 拒絕 (否則會把 fail closed 的設定寫回、丟掉原本的 GitLab 範圍)
#[test]
fn config_set_is_refused_while_a_migration_waits_for_confirmation() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    std::fs::create_dir_all(&e.uran).unwrap();
    std::fs::set_permissions(&e.uran, std::fs::Permissions::from_mode(0o700)).unwrap();
    let settings = e.uran.join("settings.toml");
    let old = "config_version = 2026111501\n[gitlab]\nenabled = true\n[gitlab.mr]\nprojects = [7]\n[gitlab.issue]\nprojects = [8]\n";
    std::fs::write(&settings, old).unwrap();
    std::fs::set_permissions(&settings, std::fs::Permissions::from_mode(0o600)).unwrap();
    for args in [
        &["config", "set", "agent.memory", "4g"][..],
        &["config", "unset", "agent.memory"],
        &["config", "set", "gitlab.mr.label", "x"],
    ] {
        let out = run(&e, &e.home, args, None);
        assert_ne!(out.status.code(), Some(0), "{args:?}");
        assert!(
            stderr(&out).contains("uran config migrate"),
            "{args:?}: {}",
            stderr(&out)
        );
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), old, "{args:?}");
    }
}

/// `uran logs daemon`：不需要容器引擎；控制字元與 bidi 換成 `?`；還沒有 log 時說明
#[test]
fn logs_daemon_reads_the_host_file_safely() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    std::fs::create_dir_all(e.uran.join("state")).unwrap();
    for d in [e.uran.clone(), e.uran.join("state")] {
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let out = run(&e, &e.home, &["logs", "daemon"], None);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(String::from_utf8_lossy(&out.stdout).contains("no log yet"));
    std::fs::write(e.uran.join("state/daemon.log"), "ok 中文\n\x1b[2Jbad\u{202E}x\n").unwrap();
    let out = run(&e, &e.home, &["logs", "daemon"], None);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "ok 中文\n?[2Jbad?x\n");
}

/// `uran claude add|list|remove`：加入 skill (資料夾)、rule (檔案)，列出、移除；不是終端機時要 --yes
#[test]
fn claude_add_list_remove() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    let src = e.home.join("src");
    let skill = src.join("review");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\nname: review\n---\nReview carefully.\n").unwrap();
    let rule = src.join("style.md");
    std::fs::write(&rule, "Be brief.\n").unwrap();
    for d in [&src, &skill] {
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let ok = |args: &[&str]| {
        let out = run(&e, &e.home, args, None);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {}", stderr(&out));
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    let out = run(&e, &e.home, &["claude", "add", skill.to_str().unwrap()], None);
    assert!(stderr(&out).contains("add --yes"), "{}", stderr(&out));
    ok(&["claude", "add", skill.to_str().unwrap(), "--yes"]);
    ok(&["claude", "add", rule.to_str().unwrap(), "--as", "rule", "--yes"]);
    assert!(e.uran.join("claude/skills/review/SKILL.md").is_file());
    let list = ok(&["claude", "list"]);
    assert!(
        list.contains("skills/review") && list.contains("rules/style.md"),
        "{list}"
    );
    ok(&["claude", "remove", "skills/review", "--yes"]);
    assert!(!e.uran.join("claude/skills/review").exists());
    for bad in ["skills/../x", "nope/x", "skills"] {
        let out = run(&e, &e.home, &["claude", "remove", bad, "--yes"], None);
        assert_ne!(out.status.code(), Some(0), "{bad}");
    }
    // agent 的 workspace 內的來源：拒絕 (agent 可在讀取途中換成 symlink)
    let ws_skill = e.home.join("uran-workspace/main/evil");
    std::fs::create_dir_all(&ws_skill).unwrap();
    std::fs::write(ws_skill.join("SKILL.md"), "x").unwrap();
    let out = run(
        &e,
        &e.home,
        &["claude", "add", ws_skill.to_str().unwrap(), "--yes"],
        None,
    );
    assert!(stderr(&out).contains("inside the agent workspace"), "{}", stderr(&out));
    assert!(!e.uran.join("claude/skills/evil").exists());
}

/// `uran auto` 已移除 (任務由使用者指派或開始)：子指令與 `logs auto` 拒絕；任務執行的 log 在 `logs tasks`
#[test]
fn auto_was_removed() {
    let e = env();
    for args in [
        &["auto", "status"][..],
        &["auto", "start", "main", "--yes"],
        &["logs", "auto"],
    ] {
        let out = run(&e, &e.home, args, None);
        assert_ne!(out.status.code(), Some(0), "{args:?}");
    }
    let out = run(&e, &e.home, &["logs", "tasks"], None);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(String::from_utf8_lossy(&out.stdout).contains("no log yet"));
}

/// 不合規則的 agent 名稱：大小寫變形、`--shell`、帶參數都在碰容器引擎之前拒絕
#[test]
fn invalid_agent_names_are_refused_early() {
    for args in [
        &["agent", "AUTO-1"][..],
        &["agent", "Auto-2", "--shell"],
        &["agent", "a_b", "--", "-p", "hi"],
        &["agent", "../x"],
    ] {
        let out = uran(args);
        assert_ne!(out.status.code(), Some(0), "{args:?}");
        let err = stderr(&out);
        assert!(err.contains("invalid agent name"), "{args:?}: {err}");
        assert!(!err.contains("podman") && !err.contains("docker"), "{args:?}: {err}");
    }
}

/// `uran confirm` 只在終端機執行：stdin 是 pipe 時拒絕 (就算送 yes 也不套用)
#[test]
fn confirm_refuses_without_a_terminal() {
    let e = env();
    let out = run(&e, &e.home.clone(), &["confirm"], Some("yes\nyes\n"));
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("terminal"), "{}", stderr(&out));
    let out = run(&e, &e.home.clone(), &["confirm", "--yes"], None);
    assert_eq!(out.status.code(), Some(2), "no --yes flag");
}

/// `uran chat list|show|stop`：開始與送出只在 WebUI；agent 寫的文字中的控制、bidi、零寬字元換成 `?`；
/// 沒有執行中的回合、不合格的 id 拒絕
#[test]
fn chats_are_listed_shown_and_refused_from_the_cli() {
    use uran::tasks::chats;
    let e = env();
    let ok = |args: &[&str]| {
        let out = run(&e, &e.home, args, None);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
        stdout(&out)
    };
    ok(&["task", "list"]);
    const ID: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
    {
        let s = uran::tasks::Store::open_at(&e.uran.join("state/tasks.db"), None).unwrap();
        s.chat_create(ID, "main", "default", "web", None, "fix \u{1b}[2J it")
            .unwrap();
        let home = uran::home::Home::open_at(&e.uran).unwrap();
        let path = chats::event_path(&home, ID).unwrap();
        let ev = |seq, kind: &str, text: &str| uran_web_proto::chats::ChatEvent {
            seq,
            turn: 1,
            ..chats::event(kind, Some(text.into()))
        };
        chats::append(
            &path,
            &[
                ev(1, "user", "hello"),
                ev(2, "text", "line one\nline \u{202e}two\u{200b}"),
                ev(3, "turn_end", "done"),
            ],
            |_| Ok(()),
        )
        .unwrap();
    }
    let list = ok(&["chat", "list"]);
    assert!(list.contains(ID) && list.contains("main"), "{list}");
    assert!(!list.contains('\u{1b}'), "{list}");
    let show = ok(&["chat", "show", ID]);
    assert!(
        show.contains("hello") && show.contains("line one\n    line ?two?"),
        "{show}"
    );
    assert!(!show.contains('\u{202e}') && !show.contains('\u{200b}'), "{show}");
    for args in [
        &["chat", "show", "0F8FAD5B-D9CB-469F-A165-70867728950E"][..],
        &["chat", "show", "../../tasks"],
        &["chat", "show", "0f8fad5b-d9cb-469f-a165-000000000000"],
        &["chat", "stop", ID],
        &["chat", "start", "main"],
        &["chat", "send", ID, "hi"],
    ] {
        assert_ne!(run(&e, &e.home, args, None).status.code(), Some(0), "{args:?}");
    }
    let out = run(&e, &e.home, &["chat", "stop", ID], None);
    assert!(stderr(&out).contains("no running turn"), "{}", stderr(&out));
}

/// 讀取端已關閉的 stdout (例：`uran network list | grep -q`)：不 panic，安靜結束 (exit 141)
#[test]
fn closed_stdout_exits_quietly() {
    let e = env();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let out = Command::new(env!("CARGO_BIN_EXE_uran"))
        .args(["network", "list"])
        .current_dir(&e.home)
        .env("HOME", &e.home)
        .env_remove("URAN_HOME")
        .env("PATH", "/nonexistent-uran-test")
        .stdin(Stdio::null())
        .stdout(writer)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(141), "{stderr}");
    assert!(!stderr.contains("panicked"), "{stderr}");
}

/// (id, title, status, claimed_by, result, chat_id, parent_task)
type TaskRow = (
    i64,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
);

/// 升級前 (工作模式之前) 的 `settings.toml` 與 `tasks.db` 經整串遷移 (實際執行 binary，`uran task list` 讀取時遷移)：
/// `supervises` 刪除、`coordinates` 有值的 Agent 開指揮 (`modes = ["coordinate"]`)、其他 Agent 只有對話；
/// 觸發者為空、信任的使用者與 GitLab 開關不變；`guidance`、`todos` 表刪除，`tasks`、`chats` 的新欄位存在，
/// 既有的任務與對話不變；兩者都先留下備份 (退回上一版用)
#[test]
fn upgrading_to_work_modes_migrates_settings_and_tasks_db() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    std::fs::create_dir_all(e.uran.join("state")).unwrap();
    for d in [e.uran.clone(), e.uran.join("state")] {
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let settings = e.uran.join("settings.toml");
    let old = "config_version = 2026121401\n\
               [agent]\nmemory = \"6g\"\n\
               [gitlab]\nenabled = true\nurl = \"https://gitlab.example.com\"\nbot_username = \"uran-bot\"\n\
               groups = [\"team\"]\ntrusted_users = [\"alice\", \"bob\"]\n\
               [gitlab.mr]\ntrusted_users = [\"carol\"]\n\
               [agents.lead]\nenvironment = \"default\"\ncoordinates = [\"dev\"]\nsupervises = [\"dev\"]\nmodel = \"opus\"\n\
               [agents.dev]\nenvironment = \"default\"\nsupervises = []\n\
               [agents.solo]\nenvironment = \"default\"\ncoordinates = []\n";
    std::fs::write(&settings, old).unwrap();
    std::fs::set_permissions(&settings, std::fs::Permissions::from_mode(0o600)).unwrap();
    // 舊的 tasks.db：遷移到工作模式之前的最後一版 (還有 guidance、todos)
    let db = e.uran.join("state/tasks.db");
    let before = 2026122105;
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        for m in uran::migrations::tasks::ALL.iter().filter(|m| m.id <= before) {
            conn.execute_batch(m.sql).unwrap();
        }
        conn.execute_batch(&format!("PRAGMA user_version = {before};")).unwrap();
        conn.execute_batch(
            "INSERT INTO tasks (title, body, source, status, claimed_by, created_ms, updated_ms, result)
                 VALUES ('Fix the parser', 'steps', 'user', 'done', 'dev', 1, 2, 'fixed');
             INSERT INTO tasks (title, body, source, status, created_ms, updated_ms)
                 VALUES ('Write docs', '', 'user', 'queued', 3, 3);
             INSERT INTO chats (id, agent, environment, origin, state, title, created_ms, updated_ms)
                 VALUES ('0f8fad5b-d9cb-469f-a165-70867728950e', 'lead', 'default', 'web', 'idle', 'lead', 1, 1);
             INSERT INTO chats (id, agent, environment, origin, state, title, created_ms, updated_ms, parent)
                 VALUES ('1b4e28ba-2fa1-41d2-883f-0016d3cca427', 'dev', 'default', 'web', 'review', 'thread', 1, 1,
                         '0f8fad5b-d9cb-469f-a165-70867728950e');
             INSERT INTO guidance (from_agent, to_agent, text, created_ms, task_id) VALUES ('lead', 'dev', 'hint', 1, 1);
             INSERT INTO todos (agent, text, status, created_ms, updated_ms) VALUES ('dev', 'x', 'open', 1, 1);",
        )
        .unwrap();
    }
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o600)).unwrap();

    let out = run(&e, &e.home, &["task", "list", "--all"], None);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stdout(&out).contains("Fix the parser") && stdout(&out).contains("Write docs"),
        "{}",
        stdout(&out)
    );

    // settings.toml
    let now: toml::Table = std::fs::read_to_string(&settings).unwrap().parse().unwrap();
    assert_eq!(
        now["config_version"].as_integer(),
        Some(uran::migrations::latest() as i64)
    );
    let agents = now["agents"].as_table().unwrap();
    for a in agents.values() {
        assert!(!a.as_table().unwrap().contains_key("supervises"), "{now}");
    }
    let lead = agents["lead"].as_table().unwrap();
    assert_eq!(lead["modes"], toml::Value::Array(vec!["coordinate".into()]));
    assert_eq!(lead["coordinates"], toml::Value::Array(vec!["dev".into()]));
    assert_eq!(lead["model"].as_str(), Some("opus"));
    for name in ["dev", "solo"] {
        assert!(!agents[name].as_table().unwrap().contains_key("modes"), "{name}: {now}");
    }
    let g = now["gitlab"].as_table().unwrap();
    assert_eq!(g["trigger_users"], toml::Value::Array(vec![]));
    assert_eq!(g["enabled"].as_bool(), Some(true));
    assert_eq!(
        g["trusted_users"],
        toml::Value::Array(vec!["alice".into(), "bob".into()])
    );
    assert_eq!(g["mr"]["trusted_users"], toml::Value::Array(vec!["carol".into()]));
    assert!(!g["mr"].as_table().unwrap().contains_key("trigger_users"));
    assert_eq!(
        (g["url"].as_str(), g["bot_username"].as_str()),
        (Some("https://gitlab.example.com"), Some("uran-bot"))
    );
    assert_eq!(now["agent"]["memory"].as_str(), Some("6g"));
    let cfg = uran::config::Config::parse(&toml::to_string(&now).unwrap()).unwrap();
    assert!(cfg.agents["lead"].coordinates_on() && !cfg.agents["lead"].tasks_on());
    assert!(!cfg.agents["dev"].coordinates_on() && !uran::agents::any_tasks(&cfg.agents));
    assert!(!cfg.gitlab.can_trigger("mr", "alice") && !cfg.gitlab.can_trigger("mr", "carol"));
    // 設定的備份是升級前的原文
    let backups: Vec<_> = std::fs::read_dir(&e.uran)
        .unwrap()
        .flatten()
        .filter(|d| d.file_name().to_string_lossy().starts_with("settings.toml.bak-"))
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(std::fs::read_to_string(backups[0].path()).unwrap(), old);

    // tasks.db
    let conn = rusqlite::Connection::open(&db).unwrap();
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    assert_eq!(version, uran::migrations::tasks::ALL.last().unwrap().id);
    let table = |name: &str| -> bool {
        conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
            == 1
    };
    assert!(!table("guidance") && !table("todos"));
    let columns = |t: &str| -> Vec<String> {
        let mut st = conn.prepare(&format!("PRAGMA table_info({t})")).unwrap();
        st.query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    for c in ["chat_id", "parent_task"] {
        assert!(columns("tasks").iter().any(|x| x == c), "tasks.{c}");
    }
    for c in ["turn_model", "turn_effort", "depth", "closed_from", "passed_model"] {
        assert!(columns("chats").iter().any(|x| x == c), "chats.{c}");
    }
    let tasks: Vec<TaskRow> = conn
        .prepare("SELECT id, title, status, claimed_by, result, chat_id, parent_task FROM tasks ORDER BY id")
        .unwrap()
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        tasks,
        [
            (
                1,
                "Fix the parser".into(),
                "done".into(),
                Some("dev".into()),
                Some("fixed".into()),
                None,
                None
            ),
            (2, "Write docs".into(), "queued".into(), None, None, None, None),
        ]
    );
    // 既有的 Thread：第 1 層、沒有補建任務；主對話為第 0 層
    let chats: Vec<(String, String, i64, Option<i64>)> = conn
        .prepare("SELECT title, state, depth, task_id FROM chats ORDER BY title")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        chats,
        [
            ("lead".into(), "idle".into(), 0, None),
            ("thread".into(), "review".into(), 1, None)
        ]
    );
    // 封存時記下封存前的狀態 (trigger)
    conn.execute("UPDATE chats SET state = 'closed' WHERE title = 'thread'", [])
        .unwrap();
    let from: Option<String> = conn
        .query_row("SELECT closed_from FROM chats WHERE title = 'thread'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(from.as_deref(), Some("review"));
    // tasks.db 的備份是升級前的版本 (guidance、todos 都還在)
    let bak = rusqlite::Connection::open(e.uran.join(format!("state/tasks.db.bak-{before}"))).unwrap();
    let n: i64 = bak
        .query_row(
            "SELECT (SELECT COUNT(*) FROM guidance) + (SELECT COUNT(*) FROM todos)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 2);
}

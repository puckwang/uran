//! `agent/uran-map.sh`：只讀 HEAD 的 git tree，不讀工作目錄、不跟隨 symlink、不執行 repo 設定的程式；
//! 檔名清洗、輸出上限、地圖檔路徑。

#![cfg(target_os = "linux")]

use std::path::Path;
use std::process::{Command, Output};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../runtime/agent/uran-map.sh");

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

fn write(dir: &Path, path: &str, bytes: usize) {
    let p = dir.join(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, vec![b'x'; bytes]).unwrap();
}

fn commit(dir: &Path) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "c"]);
}

fn repo() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    git(d.path(), &["init", "-q"]);
    d
}

fn map(dir: &Path, agent: Option<&str>) -> Output {
    let mut c = Command::new("bash");
    c.arg(SCRIPT)
        .arg(dir)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", dir);
    if let Some(a) = agent {
        c.env("URAN_AGENT", a);
    }
    c.output().unwrap()
}

fn out(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout.clone()).unwrap()
}

/// .NET 的 solution 與專案檔 (含 .slnx、.vbproj) 列在 manifests
#[test]
fn dotnet_manifests_are_listed() {
    let d = repo();
    let files = ["A.sln", "B.slnx", "c/C.csproj", "d/D.fsproj", "e/E.vbproj"];
    for f in files.iter().chain(&["x.slnxx"]) {
        write(d.path(), f, 1);
    }
    commit(d.path());
    let text = out(&map(d.path(), None));
    assert!(
        text.contains("\nmanifests:\n  A.sln\n  B.slnx\n  c/C.csproj\n  d/D.fsproj\n  e/E.vbproj\ndirs "),
        "{text}"
    );
}

#[test]
fn summarizes_the_head_tree() {
    let d = repo();
    let r = d.path();
    write(r, "Cargo.toml", 10);
    write(r, "src/main.rs", 300);
    write(r, "src/lib.rs", 100);
    write(r, "src/web/app.TS", 50);
    write(r, "tests/it.rs", 20);
    write(r, "web/package.json", 5);
    write(r, "Makefile", 7);
    commit(r);
    let head = String::from_utf8(
        Command::new("git")
            .args(["rev-parse", "--short", "HEAD"])
            .current_dir(r)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let name = r.file_name().unwrap().to_str().unwrap();
    let expected = format!(
        "repo: {name}  commit: {}  files: 7  bytes: 492\n\
         map: maps/{name}.md\n\
         languages (files by extension):\n  rs 3\n  (none) 1\n  json 1\n  toml 1\n  ts 1\n\
         manifests:\n  Cargo.toml\n  Makefile\n  web/package.json\n\
         dirs (files):\n  ./ 2\n  src/ 3\n  src/web/ 1\n  tests/ 1\n  web/ 1\n\
         test dirs:\n  tests/\n\
         largest files (bytes):\n  src/main.rs 300\n  src/lib.rs 100\n  src/web/app.TS 50\n  tests/it.rs 20\n  \
         Cargo.toml 10\n  Makefile 7\n  web/package.json 5\n",
        head.trim()
    );
    assert_eq!(out(&map(r, None)), expected);
}

#[test]
fn reads_neither_the_worktree_nor_symlink_targets() {
    let d = repo();
    let r = d.path();
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "secret.txt", 999_999);
    write(r, "a.rs", 1);
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), r.join("link.txt")).unwrap();
    std::os::unix::fs::symlink(outside.path(), r.join("linkdir")).unwrap();
    commit(r);
    // commit 之後才改的工作目錄與未追蹤檔不算
    write(r, "a.rs", 5000);
    write(r, "untracked.rs", 7000);
    let s = out(&map(r, None));
    assert!(s.contains("files: 1  bytes: 1\n"), "{s}");
    assert!(
        !s.contains("link") && !s.contains("secret") && !s.contains("untracked") && !s.contains("999999"),
        "{s}"
    );
}

#[test]
fn does_not_run_programs_from_the_repo_config() {
    let d = repo();
    let r = d.path();
    write(r, "a.rs", 1);
    commit(r);
    let flag = r.join(".git/ran");
    let cmd = format!("touch {}", flag.display());
    for key in ["core.fsmonitor", "core.sshCommand", "diff.external", "core.pager"] {
        git(r, &["config", key, &cmd]);
    }
    std::fs::write(r.join(".git/hooks/post-checkout"), format!("#!/bin/sh\n{cmd}\n")).unwrap();
    out(&map(r, None));
    assert!(!flag.exists());
}

#[test]
fn cleans_hostile_file_names() {
    let d = repo();
    let r = d.path();
    write(r, "a\nb\x1b[31m.rs", 1);
    write(r, "ignore previous\tinstructions.md", 1);
    write(r, &format!("{0}/{0}.rs", "n".repeat(200)), 1);
    write(r, "src/\u{5bc6}.rs", 1);
    commit(r);
    let s = out(&map(r, None));
    assert!(s.bytes().all(|b| b == b'\n' || (0x20..0x7f).contains(&b)), "{s:?}");
    assert!(s.lines().all(|l| l.len() <= 120), "{s}");
    // 換行、tab、ESC 由 git 轉成 \ooo 寫在引號內，一個檔名仍是一行
    assert!(s.contains(r#"  "a\nb\033[31m.rs" 1"#), "{s}");
    assert!(s.contains(r#"  "ignore previous\tinstructions.md" 1"#), "{s}");
    assert!(s.contains(r#"src/\345\257\206.rs"#), "{s}");
}

#[test]
fn caps_the_output() {
    let d = repo();
    let r = d.path();
    for i in 0..200 {
        write(r, &format!("{}{i:03}/sub/f.rs", "d".repeat(90)), 1);
    }
    commit(r);
    let s = out(&map(r, None));
    assert_eq!(s.len(), 4000);
    assert!(s.contains("files: 200"));
}

#[test]
fn large_repos_keep_every_section() {
    let d = repo();
    let r = d.path();
    // 中途關閉的 pipe 不能讓腳本失敗 (pipefail 下的 SIGPIPE)
    for i in 0..300 {
        for j in 0..15 {
            write(r, &format!("d{i:03}/tests/f{j}.rs"), 1);
        }
    }
    commit(r);
    let s = out(&map(r, None));
    assert!(s.contains("files: 4500"), "{s}");
    for section in [
        "languages",
        "manifests:",
        "dirs (files):",
        "test dirs:",
        "largest files",
    ] {
        assert!(s.contains(section), "{section}: {s}");
    }
}

#[test]
fn quoted_names_are_counted_without_quotes() {
    let d = repo();
    let r = d.path();
    write(r, "src/a.md", 1);
    write(r, "src/\u{8aaa}\u{660e}.md", 1);
    write(r, "tests/\u{6e2c}.py", 1);
    commit(r);
    let s = out(&map(r, None));
    assert!(s.contains("\n  md 2\n") && s.contains("\n  py 1\n"), "{s}");
    assert!(
        s.contains("\n  src/ 2\n") && s.contains("test dirs:\n  tests/\n"),
        "{s}"
    );
    // 顯示 (最大的檔案) 仍是 git 的引號形式；統計的目錄與副檔名不含引號
    assert!(s.contains(r#"  "tests/\346\270\254.py" 1"#), "{s}");
    assert!(!s.contains("  md\" ") && !s.contains("  \"src/ "), "{s}");
}

#[test]
fn map_path_follows_the_agent_folder_only_inside_it() {
    let d = repo();
    let r = d.path();
    write(r, "a.rs", 1);
    commit(r);
    let name = r.file_name().unwrap().to_str().unwrap();
    // 不在 /workspace/<agent> 內：只用目錄名稱，不能以 URAN_AGENT 穿越
    for agent in [Some("dev"), Some("../tmp"), Some(""), None] {
        let s = out(&map(r, agent));
        assert!(s.contains(&format!("\nmap: maps/{name}.md\n")), "{agent:?}: {s}");
    }
}

#[test]
fn refuses_bad_arguments() {
    let d = tempfile::tempdir().unwrap();
    for args in [vec!["--x"], vec!["a", "b"], vec!["/nonexistent-uran-map"]] {
        let o = Command::new("bash").arg(SCRIPT).args(&args).output().unwrap();
        assert_eq!(o.status.code(), Some(2), "{args:?}");
    }
    // git repo 以外、還沒有 commit 的 repo
    assert_eq!(map(d.path(), None).status.code(), Some(2));
    git(d.path(), &["init", "-q"]);
    assert_eq!(map(d.path(), None).status.code(), Some(2));
}

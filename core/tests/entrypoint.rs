//! agent image 的 `entrypoint.sh`：所有 Environment 共用 agent home，同時啟動與殘留的 `.gitconfig.lock` 都不會讓容器啟動失敗。

#![cfg(target_os = "linux")]

use std::path::Path;
use std::process::{Child, Command, Stdio};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../runtime/agent/entrypoint.sh");

fn home() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    // 已有 NuGet 設定時不從 image 複製
    let nuget = t.path().join(".nuget/NuGet");
    std::fs::create_dir_all(&nuget).unwrap();
    std::fs::write(nuget.join("NuGet.Config"), "x").unwrap();
    t
}

/// CMD 印出 fd 9 是否還開著 (鎖不能被 CMD 繼承)
fn start(home: &Path) -> Child {
    Command::new("bash")
        .args([
            SCRIPT,
            "sh",
            "-c",
            "if [ -e /proc/self/fd/9 ]; then echo locked; else echo ok; fi",
        ])
        .env_clear()
        .env("HOME", home)
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn check(c: Child) {
    let o = c.wait_with_output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(String::from_utf8_lossy(&o.stdout), "ok\n");
}

fn git_config(home: &Path, key: &str) -> Vec<String> {
    let o = Command::new("git")
        .args(["config", "--global", "--get-all", key])
        .env("HOME", home)
        .output()
        .unwrap();
    String::from_utf8(o.stdout)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect()
}

#[test]
fn environments_can_start_at_the_same_time() {
    let t = home();
    let kids: Vec<Child> = (0..12).map(|_| start(t.path())).collect();
    kids.into_iter().for_each(check);
    assert_eq!(
        git_config(t.path(), "url.https://github.com/.insteadOf"),
        ["git@github.com:", "ssh://git@github.com/"]
    );
    assert_eq!(git_config(t.path(), "url.uran::.insteadOf"), ["/mirrors/"]);
    let ignore = std::fs::read_to_string(t.path().join(".gitignore_global")).unwrap();
    assert_eq!(ignore, ".DS_Store\n");
}

#[test]
fn a_stale_gitconfig_lock_is_removed() {
    let t = home();
    std::fs::write(t.path().join(".gitconfig.lock"), "").unwrap();
    check(start(t.path()));
    assert!(!t.path().join(".gitconfig.lock").exists());
    assert_eq!(git_config(t.path(), "credential.helper"), ["env"]);
}

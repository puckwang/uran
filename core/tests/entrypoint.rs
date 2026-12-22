//! agent image 的 `entrypoint.sh`：所有 Environment 共用 agent home，同時啟動、殘留的 `.gitconfig.lock` 與
//! 改壞的 `~/.gitconfig` 都不會讓容器啟動失敗。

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

/// 使用者設的 ignore、attributes 檔：目錄不存在時建立、檔尾沒有換行時不接在最後一條規則後面、寫不進去時照常啟動
#[test]
fn custom_ignore_files_never_stop_the_container() {
    let t = home();
    let set = |ignore: &str, attrs: &str| {
        std::fs::write(
            t.path().join(".gitconfig"),
            format!("[core]\n\texcludesFile = {ignore}\n\tattributesFile = {attrs}\n"),
        )
        .unwrap();
    };
    let read = |p: &str| std::fs::read_to_string(t.path().join(p)).unwrap();
    set("~/.config/git/ignore", "~/.config/git/attributes");
    check(start(t.path()));
    assert_eq!(read(".config/git/ignore"), ".DS_Store\n");
    assert!(read(".config/git/attributes").starts_with("# uran: no diff for lock files\npackage-lock.json -diff\n"));

    std::fs::write(t.path().join("ignore"), "node_modules").unwrap();
    std::fs::write(t.path().join("attrs"), "*.png binary").unwrap();
    set("~/ignore", "~/attrs");
    check(start(t.path()));
    check(start(t.path()));
    assert_eq!(read("ignore"), "node_modules\n.DS_Store\n");
    assert!(read("attrs").starts_with("*.png binary\n# uran: no diff for lock files\n"));

    // 上層是檔案、目標是目錄：都寫不進去
    std::fs::create_dir(t.path().join("dir")).unwrap();
    set("~/ignore/x", "~/dir");
    let o = start(t.path()).wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{err}");
    assert_eq!(err.matches("warn: cannot write").count(), 2, "{err}");
}

/// agent home 的 `.cache`、`.nuget`、`.claude.json`、`.gitconfig.lock` 壞掉 (懸空的 symlink、檔案、目錄)：只警告，照常啟動，
/// git 的設定照樣寫入
#[test]
fn broken_agent_home_paths_never_stop_the_container() {
    use std::os::unix::fs::symlink;
    let gone = "/nonexistent-uran/x";
    type Break = fn(&Path, &str);
    let cases: [(&str, &str, Break); 6] = [
        (".cache", "cannot lock", |p, g| symlink(g, p).unwrap()),
        (".cache", "cannot lock", |p, _| std::fs::write(p, "x").unwrap()),
        (".nuget", "NuGet.Config", |p, g| symlink(g, p).unwrap()),
        (".nuget", "NuGet.Config", |p, _| std::fs::write(p, "x").unwrap()),
        (".claude.json", "cannot write ~/.claude.json", |p, _| {
            std::fs::create_dir(p).unwrap()
        }),
        (".gitconfig.lock", "cannot remove", |p, _| {
            std::fs::create_dir(p).unwrap()
        }),
    ];
    for (name, want, broken) in cases {
        let t = home();
        let path = t.path().join(name);
        if name == ".nuget" {
            std::fs::remove_dir_all(&path).unwrap();
        }
        broken(&path, gone);
        let o = start(t.path()).wait_with_output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success(), "{name}: {err}");
        assert_eq!(String::from_utf8_lossy(&o.stdout), "ok\n", "{name}");
        assert!(err.contains(want), "{name}: {err}");
        if name != ".gitconfig.lock" {
            assert_eq!(git_config(t.path(), "credential.helper"), ["env"], "{name}");
        }
    }
}

#[test]
fn a_stale_gitconfig_lock_is_removed() {
    let t = home();
    std::fs::write(t.path().join(".gitconfig.lock"), "").unwrap();
    check(start(t.path()));
    assert!(!t.path().join(".gitconfig.lock").exists());
    assert_eq!(git_config(t.path(), "credential.helper"), ["env"]);
}

/// 單值的鍵有多個值：全部換成 uran 的值，其他設定不動
#[test]
fn repeated_git_settings_are_replaced() {
    let t = home();
    std::fs::write(
        t.path().join(".gitconfig"),
        "[credential]\n\thelper = store\n\thelper = cache\n[status]\n\tshort = false\n\tshort = false\n[user]\n\tname = x\n",
    )
    .unwrap();
    check(start(t.path()));
    assert_eq!(git_config(t.path(), "credential.helper"), ["env"]);
    assert_eq!(git_config(t.path(), "status.short"), ["true"]);
    assert_eq!(git_config(t.path(), "user.name"), ["x"]);
}

/// 語法錯誤的設定檔 (含 XDG 的位置)：改名保留、警告並重建；被 include 的檔案壞掉時也照常啟動
#[test]
fn a_broken_gitconfig_never_stops_the_container() {
    for file in [".gitconfig", ".config/git/config"] {
        let t = home();
        let path = t.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "[core\n").unwrap();
        let o = start(t.path()).wait_with_output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success(), "{file}: {err}");
        assert!(err.contains("cannot be parsed; moved to"), "{file}: {err}");
        assert_eq!(git_config(t.path(), "credential.helper"), ["env"], "{file}");
        assert_eq!(git_config(t.path(), "url.uran::.insteadOf"), ["/mirrors/"], "{file}");
        let kept = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .find(|e| e.file_name().to_string_lossy().contains(".broken-"))
            .unwrap();
        assert_eq!(std::fs::read_to_string(kept.path()).unwrap(), "[core\n", "{file}");
    }
    // 只有 XDG 的壞掉：好的 ~/.gitconfig 不動
    let t = home();
    std::fs::create_dir_all(t.path().join(".config/git")).unwrap();
    std::fs::write(t.path().join(".config/git/config"), "[core\n").unwrap();
    std::fs::write(t.path().join(".gitconfig"), "[user]\n\tname = x\n").unwrap();
    check(start(t.path()));
    assert_eq!(git_config(t.path(), "user.name"), ["x"]);
    let t = home();
    std::fs::write(t.path().join("extra"), "[core\n").unwrap();
    std::fs::write(t.path().join(".gitconfig"), "[include]\n\tpath = ~/extra\n").unwrap();
    let o = start(t.path()).wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{err}");
    assert!(err.contains("warn: git config failed"), "{err}");
}

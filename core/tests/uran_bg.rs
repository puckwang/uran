//! `agent/uran-bg.sh`：背景程式在呼叫的 shell 結束後繼續執行 (新的 process group)，stop 結束整個 group；
//! 名稱、行數、目錄都嚴格檢查 (不能以名稱穿越到狀態目錄外)。

#![cfg(target_os = "linux")]

use std::path::Path;
use std::process::{Command, Output};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../runtime/agent/uran-bg.sh");

fn bg(home: &Path, args: &[&str]) -> Output {
    bg_in(home, "default", args)
}

fn bg_in(home: &Path, environment: &str, args: &[&str]) -> Output {
    Command::new("bash")
        .arg(SCRIPT)
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("URAN_ENVIRONMENT", environment)
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .current_dir(home)
        .output()
        .unwrap()
}

fn text(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn pid(home: &Path, environment: &str, name: &str) -> i32 {
    let f = std::fs::read_to_string(home.join(format!(".cache/uran-bg/{environment}/{name}.pid"))).unwrap();
    f.split(' ').next().unwrap().parse().unwrap()
}

/// process group 還在執行的程序數 (zombie 已經結束，不算)
fn members(pid: i32) -> usize {
    let o = Command::new("ps").args(["-eo", "pgid=,stat="]).output().unwrap();
    text(&o)
        .lines()
        .filter(|l| {
            let mut f = l.split_whitespace();
            f.next() == Some(&pid.to_string()) && !f.next().unwrap().starts_with('Z')
        })
        .count()
}

/// agent home 由所有 Environment 共用：同名的工作互不影響；不合格式的名稱不會寫到狀態目錄外
#[test]
fn environments_do_not_share_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    for e in ["a", "b"] {
        assert!(
            bg_in(home, e, &["start", "web", "--", "sleep", "300"]).status.success(),
            "{e}"
        );
    }
    let (a, b) = (pid(home, "a", "web"), pid(home, "b", "web"));
    assert_ne!(a, b);
    assert_eq!(text(&bg_in(home, "a", &["stop", "web"])), "stopped web\n");
    assert!(text(&bg_in(home, "b", &["list"])).starts_with(&format!("web\trunning pid {b}\t")));
    assert_eq!(text(&bg_in(home, "b", &["stop", "web"])), "stopped web\n");
    assert!(bg_in(home, "../../x", &["list"]).status.success());
    assert!(!home.join("x").exists());
}

/// 容器重啟後 pid 被別的程式重用：不算執行中，stop 不會結束它
#[test]
fn a_reused_pid_is_not_ours() {
    use std::os::unix::process::CommandExt as _;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    assert!(bg(home, &["start", "web", "--", "sleep", "300"]).status.success());
    assert_eq!(text(&bg(home, &["stop", "web"])), "stopped web\n");
    let mut other = Command::new("sleep").arg("300").process_group(0).spawn().unwrap();
    let f = home.join(".cache/uran-bg/default/web.pid");
    for content in [format!("{} 1\n", other.id()), format!("{}\n", other.id())] {
        std::fs::write(&f, &content).unwrap();
        assert!(text(&bg(home, &["list"])).contains("web\texited"), "{content:?}");
        assert_eq!(text(&bg(home, &["stop", "web"])), "web is not running\n");
        assert!(other.try_wait().unwrap().is_none(), "{content:?}");
    }
    other.kill().unwrap();
    other.wait().unwrap();
}

#[test]
fn jobs_outlive_the_caller_and_stop_kills_the_group() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    // 子程序也要一起結束：sh 再開一個 sleep
    let o = bg(
        home,
        &["start", "web", "--", "sh", "-c", "echo hello; sleep 300 & wait"],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let pid = pid(home, "default", "web");
    // 呼叫的 bash 已結束，背景程式仍在，且是自己的 process group leader
    let alive = |p: i32| Path::new(&format!("/proc/{p}")).exists();
    assert!(alive(pid));
    let list = text(&bg(home, &["list"]));
    assert!(list.starts_with(&format!("web\trunning pid {pid}\t")), "{list}");
    assert!(text(&bg(home, &["logs", "web", "5"])).contains("hello"));
    // 同名不能再啟動
    assert!(!bg(home, &["start", "web", "--", "true"]).status.success());
    let o = bg(home, &["stop", "web"]);
    assert_eq!(text(&o), "stopped web\n");
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(members(pid), 0);
    assert!(text(&bg(home, &["list"])).contains("web\texited"));
}

/// leader 先結束而子程序忽略 TERM：stop 仍以 KILL 結束整個 group；leader 自己結束後也停得掉
#[test]
fn stop_kills_children_that_outlive_the_leader() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let child = "(trap '' TERM; sleep 300; sleep 300) &";
    for script in [format!("{child} wait"), format!("{child} sleep 0.2")] {
        assert!(
            bg(home, &["start", "web", "--", "bash", "-c", &script])
                .status
                .success()
        );
        let pid = pid(home, "default", "web");
        assert!(members(pid) > 0);
        assert!(text(&bg(home, &["list"])).contains("running pid"), "{script}");
        assert_eq!(text(&bg(home, &["stop", "web"])), "stopped web\n", "{script}");
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(members(pid), 0, "{script}");
    }
}

#[test]
fn bad_arguments_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    for args in [
        &["start", "../x", "--", "true"][..],
        &["start", "Web", "--", "true"],
        &["start", "-x", "--", "true"],
        &["start", "a/b", "--", "true"],
        &["start", "web", "true"],
        &["start", "web", "--"],
        &["start", "web", "--cwd", "/nonexistent", "--", "true"],
        &["start", "a2345678901234567890123456789012x", "--", "true"],
        &["logs", "web", "0"],
        &["logs", "web", "501"],
        &["logs", "web", "+5"],
        &["logs", "nojob"],
        &["stop", "../../etc"],
        &["rm", "web"],
    ] {
        let o = bg(home, args);
        assert!(!o.status.success(), "{args:?}");
    }
    assert!(!home.join("x.pid").exists());
}

#[test]
fn a_job_that_exits_at_once_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let o = bg(dir.path(), &["start", "quick", "--", "sh", "-c", "echo boom; exit 3"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("boom"));
}

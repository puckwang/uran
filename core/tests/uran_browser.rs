//! `agent/uran-browser.sh`：關閉時拒絕、只用環境元件的 Playwright、不讀 repo 的設定與套件、
//! 暫存資料夾不能被換成連結、session 結束後關閉瀏覽器。

#![cfg(target_os = "linux")]

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../runtime/agent/uran-browser.sh");

struct Env {
    dir: tempfile::TempDir,
    session: String,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.scratch());
    }
}

impl Env {
    /// 假的 npx 把目前的資料夾與參數記到 `log`
    fn new(components: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        for d in ["bin", "env/browsers", "repo"] {
            std::fs::create_dir_all(p.join(d)).unwrap();
        }
        std::fs::write(p.join("env/components"), components).unwrap();
        let npx = p.join("bin/npx");
        std::fs::write(
            &npx,
            format!(
                "#!/bin/bash\nprintf '%s|%s|%s\\n' \"$PWD\" \"$PLAYWRIGHT_MCP_BROWSER\" \"$*\" >>'{}'\n\
                 echo '- [Snapshot](.playwright-cli/page.yml)'\n[ \"$4\" != fail ]\n",
                p.join("log").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&npx, PermissionsExt::from_mode(0o755)).unwrap();
        // tempfile 的名稱每次不同：換成 16 個 hex
        let mut h = std::hash::DefaultHasher::new();
        std::hash::Hash::hash(p, &mut h);
        let session = format!("{:016x}", std::hash::Hasher::finish(&h));
        Self { dir, session }
    }

    fn scratch(&self) -> PathBuf {
        Path::new("/tmp").join(format!("uran-browser-{}", self.session))
    }

    fn command(&self, line: &str) -> Command {
        let p = self.dir.path();
        let mut c = Command::new("bash");
        c.args(["-c", line, "bash", SCRIPT])
            .env_clear()
            .env(
                "PATH",
                format!("{}:{}", p.join("bin").display(), std::env::var("PATH").unwrap()),
            )
            .env("PLAYWRIGHT_BROWSERS_PATH", p.join("env/browsers"))
            .env("URAN_SESSION", &self.session)
            .current_dir(p.join("repo"));
        c
    }

    fn run(&self, line: &str) -> Output {
        self.command(line).output().unwrap()
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("log")).unwrap_or_default()
    }
}

fn refused(o: &Output, why: &str) {
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(2), "{err}");
    assert!(err.contains(why), "{err}");
}

const GOOD: &str = "node 24.1.0\nplaywright 1.59.1\nplaywright 1.63.0\nplaywright 1.60.0\n";

/// 在自己的資料夾執行第一個夠新的版本，參數原樣，路徑改成絕對，結束代碼照舊
#[test]
fn it_runs_the_component_in_its_own_folder() {
    let e = Env::new(GOOD);
    let o = e.run(r#""$1" fill e5 'a b; $(id)'"#);
    assert!(o.status.success(), "{o:?}");
    let scratch = e.scratch().display().to_string();
    assert_eq!(
        e.log(),
        format!("{scratch}|chromium|--yes playwright@1.63.0 cli fill e5 a b; $(id)\n")
    );
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        format!("- [Snapshot]({scratch}/.playwright-cli/page.yml)\n")
    );
    assert_eq!(
        std::fs::metadata(e.scratch()).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(e.run(r#""$1" fail"#).status.code(), Some(1));
}

#[test]
fn it_says_why_it_does_not_run() {
    let e = Env::new(GOOD);
    refused(&e.run(r#"URAN_BROWSE=0 "$1" open x"#), "turned this off");
    for s in ["", "../../etc/passwd", "0123456789abcdeg", "0123456789abcdef0"] {
        refused(
            &e.command(r#""$1" open x"#).env("URAN_SESSION", s).output().unwrap(),
            "URAN_SESSION",
        );
    }
    for c in ["", "node 24.1.0\n", "playwright 1.58.2\n"] {
        refused(&Env::new(c).run(r#""$1" open x"#), "request_component");
    }
    assert_eq!(e.log(), "");
}

/// 別人先放好的連結：不跟著走
#[test]
fn a_linked_folder_is_refused() {
    let e = Env::new(GOOD);
    symlink(e.dir.path().join("repo"), e.scratch()).unwrap();
    refused(&e.run(r#""$1" open x"#), "cannot use");
    assert_eq!(e.log(), "");
    std::fs::remove_file(e.scratch()).unwrap();
}

/// session 的程序還在時開著，結束後關閉瀏覽器並刪除檔案；開兩次只等一份
#[test]
fn the_browser_closes_with_its_session() {
    let e = Env::new(GOOD);
    let mut session = e
        .command(r#""$1" open http://a.test; "$1" open http://b.test; read -r"#)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let until = |what: &str, done: &dyn Fn() -> bool| {
        let t = Instant::now();
        while !done() {
            assert!(t.elapsed() < Duration::from_secs(20), "{what}: {}", e.log());
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    until("opened", &|| e.log().contains("open http://b.test"));
    std::thread::sleep(Duration::from_secs(3));
    assert!(!e.log().contains("cli close"), "{}", e.log());
    drop(session.stdin.take());
    session.wait().unwrap();
    until("closed", &|| e.log().contains("cli close"));
    until("removed", &|| !e.scratch().exists());
    assert_eq!(e.log().matches("cli close").count(), 1);
}

//! `uran claude add github:<owner>/<repo>@<commit SHA>[/<path>]`：以 github-fetch 取得 github.com 公開 repo 的
//! 子目錄，之後與本機路徑相同 (`claude_cmd`：檢查、列出內容、確認才寫入)。
//!
//! - github-fetch 是一次性容器 (`compose run --rm`)：不放任何 token，只經 egress-github-fetch (白名單只有 github.com)
//! - egress-github-fetch 在取得之後才關閉，不讓使用者等它 (約 3 秒)：CLI 在顯示預覽之前交給另一個程序關閉 ([`close`])，
//!   daemon 閒置 [`IDLE`] 後關閉 ([`close_when_idle`])，接著取得的 (marketplace 與它的 plugin) 沿用同一個
//! - 輸出目錄 `~/.uran/github/<隨機>/` (0700) 只掛給這一次的容器；讀完即刪除
//! - `@<SHA>` 為固定的 commit；`:<branch 或 tag>` 由 github-fetch 以 `git ls-remote` 解析成當下的 commit，
//!   之後一律以固定的 commit 顯示與記錄 (分支與 tag 會移動，確認過的內容與之後取得的可能不同)
//! - 格式在這裡只做粗略檢查 (當成單一參數交給容器，不經 shell)；完整的檢查在 oberon (`moons/oberon/src/github.rs`)

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use serde_json::json;

use super::{Context, services};
use crate::audit::Audit;
use crate::error::{Error, Result};
use crate::{home, process};

/// `uran claude add` 的來源前綴
pub const PREFIX: &str = "github:";
/// 資料目錄下的暫存位置
pub const DIR: &str = "github";
const LOCK: &str = "state/github-fetch.lock";
use super::GITHUB_FETCH_PROFILE as PROFILE;
const SERVICE: &str = "github-fetch";
const EGRESS: &str = "egress-github-fetch";
/// daemon：最後一次取得之後，egress-github-fetch 留著等下一次的時間 (它只連得到 github.com，網路上沒有其他容器)
const IDLE: Duration = Duration::from_secs(60);
/// 這個程序取得過、egress-github-fetch 還沒關閉
static OPEN: AtomicBool = AtomicBool::new(false);
/// 取得的次數：閒置期間有新的取得時，由較晚的那一次關閉
static FETCHES: AtomicU64 = AtomicU64::new(0);

/// 取得的內容 (結束時刪除)
pub struct Fetched {
    pub dir: PathBuf,
    /// 來源的預設名稱 (路徑的最後一段，沒有路徑時為 repo 名稱)
    pub name: String,
    /// 路徑是一個檔案時的檔名 (`dir` 底下唯一的一般檔案)
    pub file: Option<PathBuf>,
    /// 來源的 repo (`owner/repo`；GitLab 為專案路徑)：加入會執行程式的內容時要輸入它確認
    pub repo: String,
    /// 固定 commit 的來源 (`github:<o>/<r>@<SHA>[/<path>]`、`gitlab:<專案>@<SHA>[/<path>]`)：預覽顯示、記錄的來源
    pub pinned: String,
    /// GitHub 的取得：持有到用完 (drop 時先刪除輸出目錄再釋放)，其他取得不會清掉使用中的目錄，也不會關閉 egress-github-fetch
    pub(super) _lock: Option<crate::lock::Lock>,
}

impl Drop for Fetched {
    fn drop(&mut self) {
        let _ = crate::assets::remove_tree(&self.dir);
    }
}

/// 粗略的格式檢查並回傳 repo (`owner/repo`)：`<owner>/<repo>@<40 hex>[/<path>]` 或 `<owner>/<repo>:<ref>[/<path>]`，
/// 只含英數與 `._-/@:`，`@`、`:` 只能有一個，不以 `-` 開頭
pub fn check_spec(spec: &str) -> Result<String> {
    let bad = || {
        Error::new(format!(
            "invalid GitHub source {:?}; use a GitHub URL or github:<owner>/<repo>@<full commit SHA>[/<path>]",
            crate::sanitize::terminal_safe(spec)
        ))
    };
    if spec.is_empty()
        || spec.len() > 1200
        || spec.starts_with('-')
        || !spec
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/' | b'@' | b':'))
        || spec.matches(['@', ':']).count() != 1
    {
        return Err(bad());
    }
    let (repo, rest) = spec.split_once(['@', ':']).ok_or_else(bad)?;
    if repo.split('/').count() != 2 || repo.split('/').any(str::is_empty) {
        return Err(bad());
    }
    if spec.contains('@') {
        let sha = rest.split('/').next().unwrap_or_default();
        if !is_sha(sha) {
            return Err(Error::new(
                "the commit must be a full 40-character lowercase SHA (branches and tags can move)",
            ));
        }
    }
    Ok(repo.to_string())
}

fn is_sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// 預設名稱：路徑的最後一段，沒有路徑時為 repo (或專案) 名稱
pub fn default_name(repo: &str, path: &str) -> String {
    let last = |s: &str| {
        s.trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_string()
    };
    let n = last(path);
    if n.is_empty() { last(repo) } else { n }
}

/// github-fetch 的結果 (stdout 最後一行 JSON) 中固定的 commit 與路徑 (格式不合時錯誤)
fn summary_pin(stdout: &str) -> Result<(String, String)> {
    let v = stdout
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .and_then(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .unwrap_or_default();
    let sha = v["sha"].as_str().filter(|s| is_sha(s));
    let path = v["path"].as_str().filter(|p| {
        p.is_empty()
            || (p.len() <= 1024
                && p.split('/').all(|s| {
                    !s.is_empty()
                        && s != "."
                        && s != ".."
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
                }))
    });
    match (sha, path) {
        (Some(s), Some(p)) => Ok((s.to_string(), p.to_string())),
        _ => Err(Error::new("invalid result from github-fetch")),
    }
}

/// 固定 commit 的 spec (`@`)：結果的 commit 與路徑必須與要求的相同 (github-fetch 不應改變它們)
fn check_pin(spec: &str, sha: &str, path: &str) -> Result<()> {
    if let Some((_, rest)) = spec.split_once('@') {
        let (want_sha, want_path) = rest.split_once('/').unwrap_or((rest, ""));
        if want_sha != sha || want_path.trim_end_matches('/') != path {
            return Err(Error::new("github-fetch returned a different commit or path"));
        }
    }
    Ok(())
}

/// github-fetch 的參數 (容器名稱之後只有固定的子指令與 spec)
pub fn run_args(spec: &str) -> [&str; 7] {
    ["--profile", PROFILE, "run", "--rm", SERVICE, "github-fetch", spec]
}

/// 取得 `spec`：需要 `uran start` 過 (image 與稽核服務)。
/// egress-github-fetch 沒有執行時由 compose 啟動，之後由呼叫端關閉 ([`close`]、[`close_when_idle`])；失敗時立即移除
pub fn fetch(ctx: &Context, spec: &str) -> Result<Fetched> {
    let repo = check_spec(spec)?;
    services::require_services(ctx).map_err(|e| Error::new(format!("{} (run `uran start` first)", e.0)))?;
    // 一次只有一個取得 (CLI、WebUI 的各個請求)：清理與關閉 egress-github-fetch 不影響進行中的取得
    let lock = crate::lock::Lock::wait_at(&ctx.home.path(LOCK), "another GitHub fetch is running", 600)?;
    let base = ctx.home.path(DIR);
    home::ensure_private_dir(&base)?;
    remove_stale(&base);
    let dir = base.join(super::agent::new_session_id());
    std::fs::create_dir(&dir).map_err(|e| Error::io(dir.display(), e))?;
    // 之後的任何錯誤都會在 drop 時刪除輸出目錄
    let mut fetched = Fetched {
        dir,
        name: String::new(),
        file: None,
        repo: repo.clone(),
        pinned: String::new(),
        _lock: Some(lock),
    };
    eprintln!("[uran] fetching github.com/{repo} (github-fetch, only github.com)");
    let engine = ctx.engine()?;
    let mut cmd = engine.compose();
    cmd.env("URAN_GITHUB_OUT", &fetched.dir).args(run_args(spec));
    FETCHES.fetch_add(1, Ordering::SeqCst);
    let res = process::output(&mut cmd);
    if res.is_err() {
        // 可能是它有問題：下一次重新啟動
        remove_egress(engine);
    }
    OPEN.store(res.is_ok(), Ordering::SeqCst);
    if let Ok(a) = Audit::open_host(&ctx.home.root) {
        a.record("claude_github_fetch", json!({"source": spec, "ok": res.is_ok()}));
    }
    let stdout = res.map_err(|e| Error::new(format!("{}; see the message above", e.0)))?;
    let (sha, path) = summary_pin(&stdout)?;
    check_pin(spec, &sha, &path)?;
    fetched.name = default_name(&repo, &path);
    fetched.pinned = if path.is_empty() {
        format!("{PREFIX}{repo}@{sha}")
    } else {
        format!("{PREFIX}{repo}@{sha}/{path}")
    };
    if summary_single_file(&stdout) {
        fetched.file = single_file(&fetched.dir);
    }
    Ok(fetched)
}

/// github-fetch 的結果 (stdout 的最後一行 JSON) 是否表示路徑是單一檔案；解析不了時視為目錄
fn summary_single_file(stdout: &str) -> bool {
    stdout
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .and_then(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .is_some_and(|v| v["single_file"] == true)
}

fn remove_cmd(engine: &crate::engine::Engine) -> std::process::Command {
    let mut cmd = engine.compose();
    cmd.args(["--profile", PROFILE, "rm", "-fs", EGRESS]);
    cmd
}

/// 停止並移除 egress-github-fetch。呼叫端持有取得的鎖
fn remove_egress(engine: &crate::engine::Engine) {
    if !process::succeeds(&mut remove_cmd(engine)) {
        eprintln!("warning: could not remove {EGRESS}; run `uran down` to stop it");
    }
}

/// 同 [`remove_egress`]。其他程序正在取得時不動 (它結束後自己關閉)
fn close_now(home: &crate::home::Home, engine: &crate::engine::Engine) {
    if let Ok(_lock) = crate::lock::Lock::acquire_at(&home.path(LOCK), "another GitHub fetch is running") {
        remove_egress(engine);
    }
}

/// CLI：取得都結束後關閉 egress-github-fetch，不等它完成 (這個程序沒有用到時不做事)。
/// 關閉的程序自成一個 process group：預覽時按 Ctrl-C 或指令先結束都不會中斷它；取得的鎖由它持有到結束，
/// 這時開始的下一個取得會等它
pub fn close(ctx: &Context) {
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    if !OPEN.swap(false, Ordering::SeqCst) {
        return;
    }
    let started = || -> Result<()> {
        let mut cmd = remove_cmd(ctx.engine()?);
        let lock = crate::lock::Lock::acquire_at(&ctx.home.path(LOCK), "another GitHub fetch is running")?;
        cmd.stdin(lock.into_stdin()?)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        cmd.spawn().map(drop).map_err(|e| Error::io("compose rm", e))
    };
    // 其他程序正在取得時由它關閉
    let _ = started();
}

/// daemon：[`IDLE`] 之內沒有新的取得就關閉 egress-github-fetch (沒有用到時不做事)
pub fn close_when_idle(ctx: &Context) {
    close_after(ctx, IDLE);
}

fn close_after(ctx: &Context, idle: Duration) {
    if !OPEN.load(Ordering::SeqCst) {
        return;
    }
    let (Ok(engine), home) = (ctx.engine().cloned(), ctx.home.clone()) else {
        return;
    };
    let last = FETCHES.load(Ordering::SeqCst);
    std::thread::spawn(move || {
        std::thread::sleep(idle);
        if FETCHES.load(Ordering::SeqCst) == last && OPEN.swap(false, Ordering::SeqCst) {
            close_now(&home, &engine);
        }
    });
}

/// daemon 啟動時：前一次中斷 (Ctrl-C、daemon 重啟) 可能留著 egress-github-fetch，同樣閒置後關閉
pub fn close_leftover(ctx: &Context) {
    if ctx.home.path(DIR).is_dir() {
        OPEN.store(true, Ordering::SeqCst);
        close_when_idle(ctx);
    }
}

/// 前一次中斷 (Ctrl-C) 留下的輸出目錄 (持有取得的鎖時呼叫：不會有使用中的)
fn remove_stale(base: &Path) {
    if let Ok(entries) = std::fs::read_dir(base) {
        for e in entries.flatten() {
            let _ = crate::assets::remove_tree(&e.path());
        }
    }
}

impl Fetched {
    /// 交給 `uran claude add` 的來源 (單一檔案或目錄)
    pub fn source(&self) -> &Path {
        self.file.as_deref().unwrap_or(&self.dir)
    }
}

/// 目錄底下只有一個一般檔案時回傳它 (路徑指向單一檔案的情況)
fn single_file(dir: &Path) -> Option<PathBuf> {
    let mut it = std::fs::read_dir(dir).ok()?.flatten();
    let first = it.next()?;
    if it.next().is_some() {
        return None;
    }
    std::fs::symlink_metadata(first.path())
        .is_ok_and(|m| m.is_file())
        .then(|| first.path())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    /// proxy 不在取得時關閉：CLI 交給另一個程序關閉，不等它，但下一個取得會等；daemon 閒置後才關閉，期間有新的取得就延後；
    /// 失敗時立即移除；其他程序正在取得時不關
    #[test]
    fn the_proxy_is_closed_after_the_fetch() {
        let result = format!(r#"{{"sha":"{SHA}","path":"","single_file":false}}"#);
        let script = format!(
            "case \"$*\" in *' rm '*) sleep 0.3; echo rm >>$DIR/log ;; *'o/bad@'*) echo run >>$DIR/log; exit 1 ;; *' run '*) echo run >>$DIR/log; echo '{result}' ;; esac"
        );
        let running = "echo egress; echo portia; echo audit; echo agent; echo miranda; echo telemetry; echo egress-cressida; echo cressida";
        let (t, ctx) = services::tests::fake_docker(running, &script);
        let log = || std::fs::read_to_string(t.path().join("log")).unwrap_or_default();
        let get = |repo: &str| fetch(&ctx, &format!("{repo}@{SHA}")).map(drop);

        get("o/r").unwrap();
        get("o/r").unwrap();
        assert_eq!(log(), "run\nrun\n", "the preview does not wait for the proxy");
        close(&ctx);
        assert_eq!(log(), "run\nrun\n", "not waited for");
        get("o/r").unwrap();
        assert_eq!(log(), "run\nrun\nrm\nrun\n", "the next fetch waits until it is closed");
        std::fs::write(t.path().join("log"), "run\nrun\nrm\n").unwrap();
        OPEN.store(false, Ordering::SeqCst);
        close(&ctx);
        close_after(&ctx, Duration::ZERO);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(log(), "run\nrun\nrm\n", "nothing to close");

        std::fs::remove_file(t.path().join("log")).unwrap();
        get("o/bad").unwrap_err();
        assert_eq!(log(), "run\nrm\n", "a broken proxy is not reused");

        std::fs::remove_file(t.path().join("log")).unwrap();
        get("o/r").unwrap();
        close_after(&ctx, Duration::from_millis(300));
        get("o/r").unwrap();
        close_after(&ctx, Duration::from_millis(1500));
        std::thread::sleep(Duration::from_millis(900));
        assert_eq!(log(), "run\nrun\n", "the first timer is outdated");
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(log(), "run\nrun\nrm\n");

        get("o/r").unwrap();
        let other = crate::lock::Lock::acquire_at(&ctx.home.path(LOCK), "x").unwrap();
        close(&ctx);
        std::thread::sleep(Duration::from_millis(500));
        drop(other);
        assert_eq!(log(), "run\nrun\nrm\nrun\n", "another fetch is using it");
    }

    #[test]
    fn specs_are_checked_before_running_a_container() {
        assert_eq!(
            check_spec(&format!("anthropics/skills@{SHA}/skills/pdf")).unwrap(),
            "anthropics/skills"
        );
        assert_eq!(check_spec(&format!("o/review-kit@{SHA}")).unwrap(), "o/review-kit");
        assert_eq!(check_spec("o/r:main/rules/style.md").unwrap(), "o/r");
        assert_eq!(check_spec("o/r:").unwrap(), "o/r");
        assert_eq!(default_name("o/review-kit", ""), "review-kit");
        assert_eq!(default_name("o/r", "rules/style.md"), "style.md");
        for bad in [
            "o/r@main".to_string(),
            format!("o/r:main@{SHA}"),
            "o/r:a:b".to_string(),
            "o/r/x:main".to_string(),
            "/r:main".to_string(),
            "o/r:main/$(id)".to_string(),
            format!("o/r@{}", SHA.to_uppercase()),
            format!("o/r@{}", &SHA[..7]),
            format!("-o/r@{SHA}"),
            format!("o/r@{SHA} --help"),
            format!("o/r@{SHA};id"),
            format!("o/r@{SHA}/a b"),
            format!("o/r@{SHA}/$(id)"),
            format!("https://github.com/o/r@{SHA}"),
            format!("o@{SHA}"),
            String::new(),
        ] {
            assert!(check_spec(&bad).is_err(), "{bad:?}");
        }
        // spec 是 compose run 的最後一個參數 (單一參數，不經 shell)
        let a = run_args("o/r@x");
        assert_eq!(
            a,
            [
                "--profile",
                "github-fetch",
                "run",
                "--rm",
                "github-fetch",
                "github-fetch",
                "o/r@x"
            ]
        );
    }

    #[test]
    fn the_pinned_commit_comes_from_the_summary() {
        assert_eq!(
            summary_pin(&format!("x\n{{\"sha\":\"{SHA}\",\"path\":\"skills/a\"}}\n")).unwrap(),
            (SHA.to_string(), "skills/a".to_string())
        );
        assert_eq!(
            summary_pin(&format!("{{\"sha\":\"{SHA}\",\"path\":\"\"}}")).unwrap().1,
            ""
        );
        for bad in [
            format!("{{\"sha\":\"{}\",\"path\":\"\"}}", SHA.to_uppercase()),
            "{\"sha\":\"main\",\"path\":\"\"}".to_string(),
            format!("{{\"sha\":\"{SHA}\",\"path\":\"../x\"}}"),
            format!("{{\"sha\":\"{SHA}\",\"path\":\"/etc\"}}"),
            format!("{{\"sha\":\"{SHA}\"}}"),
            "not json".to_string(),
        ] {
            assert!(summary_pin(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_pinned_spec_must_come_back_unchanged() {
        assert!(check_pin(&format!("o/r@{SHA}/skills/a"), SHA, "skills/a").is_ok());
        assert!(check_pin(&format!("o/r@{SHA}/skills/a/"), SHA, "skills/a").is_ok());
        assert!(check_pin(&format!("o/r@{SHA}"), SHA, "").is_ok());
        // 分支：結果決定 commit 與路徑
        assert!(check_pin("o/r:main/skills/a", SHA, "skills/a").is_ok());
        let other = "f".repeat(40);
        assert!(check_pin(&format!("o/r@{SHA}/skills/a"), &other, "skills/a").is_err());
        assert!(check_pin(&format!("o/r@{SHA}/skills/a"), SHA, "skills/b").is_err());
        assert!(check_pin(&format!("o/r@{SHA}/skills/a"), SHA, "").is_err());
        assert!(check_pin(&format!("o/r@{SHA}"), SHA, "skills").is_err());
    }

    #[test]
    fn only_the_summary_decides_a_single_file() {
        assert!(summary_single_file(
            "noise\n{\"files\":1,\"bytes\":3,\"single_file\":true}\n"
        ));
        for out in [
            "{\"files\":1,\"bytes\":3,\"single_file\":false}",
            "{\"files\":1,\"bytes\":3}",
            "{\"single_file\":\"true\"}",
            "not json",
            "",
        ] {
            assert!(!summary_single_file(out), "{out}");
        }
    }

    #[test]
    fn a_single_file_is_detected_and_the_directory_is_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("out");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("style.md"), "x").unwrap();
        assert_eq!(single_file(&dir), Some(dir.join("style.md")));
        std::fs::write(dir.join("b.md"), "x").unwrap();
        assert_eq!(single_file(&dir), None);
        {
            let f = Fetched {
                dir: dir.clone(),
                name: "x".into(),
                file: None,
                repo: "o/r".into(),
                pinned: String::new(),
                _lock: None,
            };
            assert_eq!(f.source(), dir.as_path());
        }
        assert!(!dir.exists(), "removed on drop");
    }
}

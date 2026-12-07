//! `uran claude add github:<owner>/<repo>@<commit SHA>[/<path>]`：以 oberon-github 取得 github.com 公開 repo 的
//! 子目錄，之後與本機路徑相同 (`claude_cmd`：檢查、列出內容、確認才寫入)。
//!
//! - oberon-github 是一次性容器 (`compose run --rm`)：不放任何 token，只經 egress-github (白名單只有 github.com)
//! - 輸出目錄 `~/.uran/github/<隨機>/` (0700) 只掛給這一次的容器；讀完即刪除
//! - 只接受完整的 commit SHA (分支與 tag 會移動，確認過的內容與之後取得的可能不同)
//! - 格式在這裡只做粗略檢查 (當成單一參數交給容器，不經 shell)；完整的檢查在 oberon (`moons/oberon/src/github.rs`)

use std::path::{Path, PathBuf};

use serde_json::json;

use super::{Context, services};
use crate::audit::Audit;
use crate::error::{Error, Result};
use crate::{home, process};

/// `uran claude add` 的來源前綴
pub const PREFIX: &str = "github:";
/// 資料目錄下的暫存位置
pub const DIR: &str = "github";
use super::GITHUB_PROFILE as PROFILE;
const SERVICE: &str = "oberon-github";
const EGRESS: &str = "egress-github";

/// 取得的內容 (結束時刪除)
pub struct Fetched {
    pub dir: PathBuf,
    /// 來源的預設名稱 (路徑的最後一段，沒有路徑時為 repo 名稱)
    pub name: String,
    /// 路徑是一個檔案時的檔名 (`dir` 底下唯一的一般檔案)
    pub file: Option<PathBuf>,
    /// 來源的 repo (`owner/repo`；GitLab 為專案路徑)：加入會執行程式的內容時要輸入它確認
    pub repo: String,
}

impl Drop for Fetched {
    fn drop(&mut self) {
        let _ = crate::assets::remove_tree(&self.dir);
    }
}

/// 粗略的格式檢查並回傳預設名稱：`<owner>/<repo>@<40 hex>[/<path>]`，只含英數與 `._-/@`，不以 `-` 開頭
pub fn check_spec(spec: &str) -> Result<String> {
    let bad = || {
        Error::new(format!(
            "invalid GitHub source {:?}; use github:<owner>/<repo>@<full commit SHA>[/<path>]",
            crate::sanitize::terminal_safe(spec)
        ))
    };
    if spec.is_empty()
        || spec.len() > 1200
        || spec.starts_with('-')
        || !spec
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/' | b'@'))
    {
        return Err(bad());
    }
    let (repo, rest) = spec.split_once('@').ok_or_else(bad)?;
    let (_, name) = repo.split_once('/').ok_or_else(bad)?;
    let (sha, path) = rest.split_once('/').unwrap_or((rest, ""));
    if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(Error::new(
            "the commit must be a full 40-character lowercase SHA (branches and tags can move)",
        ));
    }
    let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
    Ok(if last.is_empty() { name } else { last }.to_string())
}

/// oberon-github 的參數 (容器名稱之後只有固定的子指令與 spec)
pub fn run_args(spec: &str) -> [&str; 7] {
    ["--profile", PROFILE, "run", "--rm", SERVICE, "github-fetch", spec]
}

/// 取得 `spec`：需要 `uran start` 過 (image 與稽核服務)。egress-github 用完即移除。
pub fn fetch(ctx: &Context, spec: &str) -> Result<Fetched> {
    let name = check_spec(spec)?;
    services::require_services(ctx).map_err(|e| Error::new(format!("{} (run `uran start` first)", e.0)))?;
    let base = ctx.home.path(DIR);
    home::ensure_private_dir(&base)?;
    cleanup_stale(ctx, &base);
    let dir = base.join(super::agent::new_session_id());
    std::fs::create_dir(&dir).map_err(|e| Error::io(dir.display(), e))?;
    // 之後的任何錯誤都會在 drop 時刪除輸出目錄
    let repo = spec.split('@').next().unwrap_or_default().to_string();
    let mut fetched = Fetched {
        dir,
        name,
        file: None,
        repo,
    };
    eprintln!(
        "[uran] fetching github.com/{} (oberon-github, only github.com)",
        spec.split('@').next().unwrap_or_default()
    );
    let engine = ctx.engine()?;
    let mut cmd = engine.compose();
    cmd.env("URAN_GITHUB_OUT", &fetched.dir).args(run_args(spec));
    let res = process::output(&mut cmd);
    if !process::succeeds(engine.compose().args(["--profile", PROFILE, "rm", "-fs", EGRESS])) {
        eprintln!("warning: could not remove {EGRESS}; run `uran down` to stop it");
    }
    if let Ok(a) = Audit::open_host(&ctx.home.root) {
        a.record("claude_github_fetch", json!({"source": spec, "ok": res.is_ok()}));
    }
    let stdout = res.map_err(|e| Error::new(format!("{}; see the message above", e.0)))?;
    if summary_single_file(&stdout) {
        fetched.file = single_file(&fetched.dir);
    }
    Ok(fetched)
}

/// oberon-github 的結果 (stdout 的最後一行 JSON) 是否表示路徑是單一檔案；解析不了時視為目錄
fn summary_single_file(stdout: &str) -> bool {
    stdout
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .and_then(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .is_some_and(|v| v["single_file"] == true)
}

/// 前一次中斷 (Ctrl-C) 留下的輸出目錄與 egress-github
fn cleanup_stale(ctx: &Context, base: &Path) {
    if let Ok(entries) = std::fs::read_dir(base) {
        for e in entries.flatten() {
            let _ = crate::assets::remove_tree(&e.path());
        }
    }
    if let Ok(engine) = ctx.engine() {
        let _ = process::succeeds(engine.compose().args(["--profile", PROFILE, "rm", "-fs", EGRESS]));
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

    #[test]
    fn specs_are_checked_before_running_a_container() {
        assert_eq!(
            check_spec(&format!("anthropics/skills@{SHA}/skills/pdf")).unwrap(),
            "pdf"
        );
        assert_eq!(check_spec(&format!("o/review-kit@{SHA}")).unwrap(), "review-kit");
        assert_eq!(check_spec(&format!("o/r@{SHA}/rules/style.md")).unwrap(), "style.md");
        for bad in [
            "o/r@main".to_string(),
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
                "github",
                "run",
                "--rm",
                "oberon-github",
                "github-fetch",
                "o/r@x"
            ]
        );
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
            };
            assert_eq!(f.source(), dir.as_path());
        }
        assert!(!dir.exists(), "removed on drop");
    }
}

//! clone 不可信 repo：不讀任何 git 設定檔、不執行 hook 與 filter、只允許 https、不跟隨 redirect。
//!
//! 認證以 `GIT_CONFIG_*` 環境變數暫時提供 `http.extraHeader`：不寫入 `.git/config`、不出現在程序參數；
//! 以 URL fetch，不設定 remote，交給 agent 的 repo 不含任何憑證。

use std::path::Path;
use std::time::Duration;

use tokio::process::Command;

/// 可能把 git 導向其他 repo、物件庫或程式的環境變數，一律清除。
const UNSAFE_ENV: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_NAMESPACE",
    "GIT_CEILING_DIRECTORIES",
    "GIT_SSH",
    "GIT_SSH_COMMAND",
    "GIT_PROXY_COMMAND",
    "GIT_EXEC_PATH",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "GIT_TRACE",
    "GIT_TRACE_CURL",
    "GIT_TRACE_PACKET",
    "GIT_TRACE_SETUP",
    "GIT_CURL_VERBOSE",
    "GIT_SSL_NO_VERIFY",
    "GIT_SSL_CAINFO",
    "GIT_SSL_CAPATH",
];

/// core 等 checkout 的上限是 600 秒：fetch 必須更早結束 (否則重試會與仍在執行的 fetch 重疊)
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(540);
const SHORT_TIMEOUT: Duration = Duration::from_secs(60);

pub struct Git {
    /// 唯一允許的傳輸協定；正式為 `https`，測試以本機 `file` 代替。
    pub protocol: &'static str,
}

/// diff 的大小上限 (含)：超過時整個 push 拒絕 (秘密掃描無法涵蓋)。
fn check_diff_len(len: usize, max: usize) -> Result<(), String> {
    if len > max {
        return Err(format!("the diff is larger than {max} bytes"));
    }
    Ok(())
}

impl Git {
    pub const HTTPS: Git = Git { protocol: "https" };
    #[doc(hidden)]
    pub const FILE_FOR_TESTS: Git = Git { protocol: "file" };
    /// 跨程序整合測試的假 GitLab (http)；只在 [`crate::insecure_test_transport`] 為真時使用
    #[doc(hidden)]
    pub const HTTP_FOR_TESTS: Git = Git { protocol: "http" };

    fn command(&self, dir: &Path) -> Command {
        let mut cmd = Command::new("git");
        for key in UNSAFE_ENV {
            cmd.env_remove(key);
        }
        cmd.env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_LFS_SKIP_SMUDGE", "1")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        for kv in [
            "protocol.allow=never".to_string(),
            format!("protocol.{}.allow=always", self.protocol),
            "http.followRedirects=false".into(),
            "core.hooksPath=/dev/null".into(),
            "core.fsmonitor=false".into(),
            "core.symlinks=false".into(),
            "submodule.recurse=false".into(),
            "fetch.recurseSubmodules=false".into(),
            "advice.detachedHead=false".into(),
            "transfer.fsckObjects=true".into(),
            "filter.lfs.process=".into(),
            "filter.lfs.smudge=".into(),
            "filter.lfs.required=false".into(),
            "http.lowSpeedLimit=1000".into(),
            "http.lowSpeedTime=60".into(),
        ] {
            cmd.arg("-c").arg(kv);
        }
        cmd.arg("-C").arg(dir);
        cmd
    }

    async fn run(mut cmd: Command, timeout: Duration, what: &str) -> Result<String, String> {
        let out = tokio::time::timeout(timeout, cmd.output())
            .await
            .map_err(|_| format!("git {what}: timed out"))?
            .map_err(|e| format!("git {what}: {e}"))?;
        if !out.status.success() {
            // stderr 可能含 URL，但不含 header (token 在環境變數)
            let err = String::from_utf8_lossy(&out.stderr);
            let err: String = crate::clean(err.trim(), 300, true);
            return Err(format!("git {what} failed: {err}"));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    pub async fn init(&self, dir: &Path) -> Result<(), String> {
        let mut c = self.command(dir);
        c.args(["init", "-q"]);
        Self::run(c, SHORT_TIMEOUT, "init").await.map(drop)
    }

    /// fetch `refspecs` (例：`+refs/merge-requests/3/head:refs/remotes/origin/mr`)。
    pub async fn fetch(
        &self,
        dir: &Path,
        url: &str,
        auth_header: Option<&str>,
        refspecs: &[String],
    ) -> Result<(), String> {
        let mut c = self.command(dir);
        if let Some(h) = auth_header {
            c.env("GIT_CONFIG_COUNT", "1")
                .env("GIT_CONFIG_KEY_0", "http.extraHeader")
                .env("GIT_CONFIG_VALUE_0", h);
        }
        c.args(["fetch", "-q", "--no-tags", "--", url]).args(refspecs);
        Self::run(c, FETCH_TIMEOUT, "fetch").await.map(drop)
    }

    pub async fn checkout(&self, dir: &Path, rev: &str) -> Result<(), String> {
        let mut c = self.command(dir);
        c.args(["checkout", "-q", "--detach", rev]);
        Self::run(c, SHORT_TIMEOUT, "checkout").await.map(drop)
    }

    /// `refs/remotes/origin/HEAD` 指向 `refs/remotes/origin/target` (symbolic ref)：
    /// `git diff origin/HEAD...` 這類以 `origin/HEAD` 為基準的工具 (例如 Claude Code 的 `/security-review`) 可直接使用。
    pub async fn set_origin_head(&self, dir: &Path) -> Result<(), String> {
        let mut c = self.command(dir);
        c.args(["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/target"]);
        Self::run(c, SHORT_TIMEOUT, "symbolic-ref").await.map(drop)
    }

    /// `git diff --stat <range>` (不執行外部 diff driver)。
    pub async fn diff_stat(&self, dir: &Path, range: &str) -> Result<String, String> {
        let mut c = self.command(dir);
        c.args(["diff", "--no-ext-diff", "--no-textconv", "--stat=120", range]);
        Self::run(c, SHORT_TIMEOUT, "diff").await
    }

    /// 從 agent 的 repo (`file://`) fetch 一個 ref：在對方 repo 只執行 `git-upload-pack` (不跑 hook)，
    /// 我們的 `-c` 設定 (command scope) 也會傳給它，蓋過對方 repo 的同名設定。不帶任何認證。
    pub async fn fetch_local(&self, dir: &Path, url: &str, refspec: &str) -> Result<(), String> {
        let mut c = self.command(dir);
        c.args(["-c", "protocol.file.allow=always", "-c", "uploadpack.allowFilter=false"])
            .args([
                "fetch",
                "-q",
                "--no-tags",
                "--no-recurse-submodules",
                "--",
                url,
                refspec,
            ]);
        Self::run(c, FETCH_TIMEOUT, "fetch (agent repository)").await.map(drop)
    }

    pub async fn rev_parse(&self, dir: &Path, rev: &str) -> Result<String, String> {
        let mut c = self.command(dir);
        c.args([
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{rev}^{{commit}}"),
        ]);
        let sha = Self::run(c, SHORT_TIMEOUT, "rev-parse").await?;
        if valid_sha(&sha) {
            Ok(sha)
        } else {
            Err("invalid commit".into())
        }
    }

    pub async fn is_ancestor(&self, dir: &Path, ancestor: &str, rev: &str) -> Result<bool, String> {
        let mut c = self.command(dir);
        c.args(["merge-base", "--is-ancestor", ancestor, rev]);
        let out = tokio::time::timeout(SHORT_TIMEOUT, c.output())
            .await
            .map_err(|_| "git merge-base: timed out".to_string())?
            .map_err(|e| format!("git merge-base: {e}"))?;
        match out.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err("git merge-base failed".into()),
        }
    }

    /// `range` 中的 commit 數。
    pub async fn count(&self, dir: &Path, range: &str) -> Result<u64, String> {
        let mut c = self.command(dir);
        c.args(["rev-list", "--count", range]);
        Self::run(c, SHORT_TIMEOUT, "rev-list")
            .await?
            .parse()
            .map_err(|_| "rev-list: invalid count".into())
    }

    /// `range` 新增物件的大小 (bytes)。
    pub async fn disk_usage(&self, dir: &Path, range: &str) -> Result<u64, String> {
        let mut c = self.command(dir);
        c.args(["rev-list", "--objects", "--disk-usage", range]);
        Self::run(c, SHORT_TIMEOUT, "rev-list")
            .await?
            .parse()
            .map_err(|_| "rev-list: invalid size".into())
    }

    /// 兩個 commit 之間變更的檔案 (不偵測 rename：新舊路徑都列出)。
    pub async fn changed_files(&self, dir: &Path, base: &str, head: &str) -> Result<Vec<String>, String> {
        let mut c = self.command(dir);
        c.args([
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--name-only",
            "-z",
            base,
            head,
        ]);
        let out = tokio::time::timeout(SHORT_TIMEOUT, c.output())
            .await
            .map_err(|_| "git diff: timed out".to_string())?
            .map_err(|e| format!("git diff: {e}"))?;
        if !out.status.success() {
            return Err("git diff failed".into());
        }
        Ok(out
            .stdout
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .map(|p| String::from_utf8_lossy(p).into_owned())
            .collect())
    }

    /// 檔案內容 (`rev:path`)；不存在為錯誤。
    pub async fn show(&self, dir: &Path, spec: &str) -> Result<String, String> {
        let mut c = self.command(dir);
        c.args(["cat-file", "blob", spec]);
        Self::run(c, SHORT_TIMEOUT, "cat-file").await
    }

    /// 兩個 commit 之間的 diff (`-U0`，不執行外部 diff 與 textconv)；超過 `max` bytes 為錯誤。
    pub async fn diff(&self, dir: &Path, base: &str, head: &str, max: usize) -> Result<String, String> {
        let mut c = self.command(dir);
        c.args([
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "-U0",
            "--text",
            base,
            head,
        ]);
        let out = tokio::time::timeout(FETCH_TIMEOUT, c.output())
            .await
            .map_err(|_| "git diff: timed out".to_string())?
            .map_err(|e| format!("git diff: {e}"))?;
        if !out.status.success() {
            return Err("git diff failed".into());
        }
        check_diff_len(out.stdout.len(), max)?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// push 一個 refspec (不帶 `+`：不允許 force)；認證以環境變數提供。
    pub async fn push(&self, dir: &Path, url: &str, auth_header: &str, refspec: &str) -> Result<(), String> {
        if refspec.starts_with('+') {
            return Err("force push is not allowed".into());
        }
        let mut c = self.command(dir);
        c.env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "http.extraHeader")
            .env("GIT_CONFIG_VALUE_0", auth_header)
            .args(["push", "-q", "--no-verify", "--", url, refspec]);
        Self::run(c, FETCH_TIMEOUT, "push").await.map(drop)
    }

    /// 在 oberon 私有的 repo 開啟 sparse-checkout (non-cone，gitignore 規則)：`patterns` 寫入 `.git/info/sparse-checkout`，
    /// 之後的 checkout 不把被排除的路徑放進工作目錄。設定隨 `.git` 一起交給 agent。
    pub async fn enable_sparse(&self, dir: &Path, patterns: &str) -> Result<(), String> {
        let info = dir.join(".git/info");
        std::fs::create_dir_all(&info).map_err(|e| format!("sparse-checkout: {e}"))?;
        std::fs::write(info.join("sparse-checkout"), patterns).map_err(|e| format!("sparse-checkout: {e}"))?;
        for (k, v) in [("core.sparseCheckout", "true"), ("core.sparseCheckoutCone", "false")] {
            let mut c = self.command(dir);
            c.args(["config", "--local", k, v]);
            Self::run(c, SHORT_TIMEOUT, "config").await?;
        }
        Ok(())
    }

    /// `rev` 的所有檔案路徑 (含被 sparse-checkout 排除的)；超過 `max` 個為錯誤。
    pub async fn paths(&self, dir: &Path, rev: &str, max: usize) -> Result<Vec<String>, String> {
        let mut c = self.command(dir);
        c.args(["ls-tree", "-r", "--name-only", "-z", "--end-of-options", rev]);
        let out = tokio::time::timeout(SHORT_TIMEOUT, c.output())
            .await
            .map_err(|_| "git ls-tree: timed out".to_string())?
            .map_err(|e| format!("git ls-tree: {e}"))?;
        if !out.status.success() {
            return Err("git ls-tree failed".into());
        }
        let paths: Vec<String> = out
            .stdout
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .map(|p| String::from_utf8_lossy(p).into_owned())
            .collect();
        if paths.len() > max {
            return Err(format!("repository has more than {max} files"));
        }
        Ok(paths)
    }

    /// `git bundle create <file> <refs> [^<exclude>]`。`exclude` 為已交付過的 commit (增量)。
    pub async fn bundle(&self, dir: &Path, file: &Path, refs: &[&str], exclude: Option<&str>) -> Result<(), String> {
        let mut c = self.command(dir);
        c.args(["bundle", "create", "-q"]).arg(file).args(refs);
        if let Some(x) = exclude {
            c.arg(format!("^{x}"));
        }
        Self::run(c, FETCH_TIMEOUT, "bundle").await.map(drop)
    }

    pub async fn head(&self, dir: &Path) -> Result<String, String> {
        let mut c = self.command(dir);
        c.args(["rev-parse", "--verify", "HEAD^{commit}"]);
        Self::run(c, SHORT_TIMEOUT, "rev-parse").await
    }
}

/// `Authorization: Basic base64("oauth2:<token>")` (GitLab 的 git over HTTPS)。
pub fn auth_header(token: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let input = format!("oauth2:{token}");
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    format!("Authorization: Basic {out}")
}

/// 分支名稱：只接受常見字元，不能以 `-` 開頭、不含 `..`、`//`、`.lock` 結尾 (會被當成 git 選項或 refspec 語法的一律拒絕)。
pub fn valid_branch(b: &str) -> bool {
    (1..=255).contains(&b.len())
        && b.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'/'))
        && !b.starts_with(['-', '/', '.'])
        && !b.ends_with(['/', '.'])
        && !b.ends_with(".lock")
        && !b.contains("..")
        && !b.contains("//")
        && !b.contains("/.")
        && !b.contains("/-")
}

/// 暫存目錄名稱用的短 hash (FNV-1a)。
pub fn short_hash(s: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

pub fn valid_sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[cfg(test)]
mod bounds {
    #[test]
    fn diff_limit_is_inclusive() {
        assert!(super::check_diff_len(0, 10).is_ok());
        assert!(super::check_diff_len(10, 10).is_ok());
        assert!(super::check_diff_len(11, 10).is_err());
        assert!(super::check_diff_len(64 * 1024 * 1024, crate::push::MAX_DIFF_BYTES).is_ok());
        assert!(super::check_diff_len(64 * 1024 * 1024 + 1, crate::push::MAX_DIFF_BYTES).is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_auth_header() {
        // printf 'oauth2:glpat-x' | base64 → b2F1dGgyOmdscGF0LXg=
        assert_eq!(auth_header("glpat-x"), "Authorization: Basic b2F1dGgyOmdscGF0LXg=");
    }

    #[test]
    fn branches_and_shas() {
        for ok in ["main", "feature/x-1", "release_2.0"] {
            assert!(valid_branch(ok), "{ok}");
        }
        for bad in [
            "",
            "-x",
            "--upload-pack=x",
            "a..b",
            "a//b",
            "a/",
            ".a",
            "a.lock",
            "a b",
            "a:b",
            "+x",
            "a/.b",
            "a/-b",
            "x\n",
        ] {
            assert!(!valid_branch(bad), "{bad:?}");
        }
        assert!(valid_sha(&"a".repeat(40)));
        assert!(!valid_sha(&"A".repeat(40)));
        assert!(!valid_sha("abc"));
    }
}

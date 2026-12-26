//! clone 不可信 repo：不讀任何 git 設定檔、不執行 hook 與 filter、只允許 https、不跟隨 redirect。
//!
//! 認證以 `GIT_CONFIG_*` 環境變數暫時提供 `http.extraHeader`：不寫入 `.git/config`、不出現在程序參數；
//! 以 URL fetch，不設定 remote，交給 agent 的 repo 不含任何憑證。

use std::path::Path;
use std::time::Duration;

use crate::checkout::{Ctx, Verdict, child};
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

/// core 等 checkout 的上限是 600 秒：fetch 必須更早結束 (否則重試會與仍在執行的 fetch 重疊)。
/// 等同一個 mirror 的 lock 的時間不在內：排隊時 core 可能先逾時，oberon 仍會完成交付 (同一路徑重試得到 `created: false`)
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(540);
const SHORT_TIMEOUT: Duration = Duration::from_secs(60);
/// checkout 工作目錄的時間：交付 (從 mirror 的 fetch 起算) 在 [`FETCH_TIMEOUT`] 內剩下的，至少 [`SHORT_TIMEOUT`]
pub fn checkout_timeout(elapsed: Duration) -> Duration {
    FETCH_TIMEOUT.saturating_sub(elapsed).max(SHORT_TIMEOUT)
}

/// [`Git::tree_hits`] 的上限：不同的 tree 數、所有 tree 的項目總數、一個 tree 的大小、符合的路徑數
const MAX_TREES: usize = 1_000_000;
const MAX_TREE_ENTRIES: usize = 5_000_000;
const MAX_TREE_BYTES: usize = 64 * 1024 * 1024;
const MAX_TREE_HITS: usize = 100_000;

/// tree 物件的一個項目 (只記名稱、是否為 tree 與物件 id)。
struct TreeEntry {
    name: String,
    tree: bool,
    id: String,
}

struct Tree {
    entries: Vec<TreeEntry>,
}

impl Tree {
    /// tree 物件的內容：`<mode> <name>\0<hash_len bytes 的物件 id>` 重複。格式不對時錯誤。
    fn parse(body: &[u8], hash_len: usize) -> Result<Tree, String> {
        let bad = || "git cat-file: malformed tree".to_string();
        let mut entries = Vec::new();
        let mut rest = body;
        while !rest.is_empty() {
            let sp = rest.iter().position(|b| *b == b' ').ok_or_else(bad)?;
            let mode = &rest[..sp];
            let nul = rest[sp + 1..].iter().position(|b| *b == 0).ok_or_else(bad)? + sp + 1;
            let name = &rest[sp + 1..nul];
            let end = nul + 1 + hash_len;
            if mode.is_empty() || name.is_empty() || rest.len() < end {
                return Err(bad());
            }
            let id: String = rest[nul + 1..end].iter().map(|b| format!("{b:02x}")).collect();
            entries.push(TreeEntry {
                // 非 UTF-8 的名稱以 U+FFFD 取代後比對 (Claude 設定的名稱都是 UTF-8)
                name: String::from_utf8_lossy(name).into_owned(),
                tree: mode == b"40000",
                id,
            });
            rest = &rest[end..];
        }
        Ok(Tree { entries })
    }
}

/// [`Git::ls_tree`] 的一個項目
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeItem {
    pub mode: String,
    pub id: String,
    pub size: Option<u64>,
    pub path: String,
}

pub struct Git {
    /// 唯一允許的傳輸協定；正式為 `https`，測試以本機 `file` 代替。
    pub protocol: &'static str,
}

/// 掃描秘密時一行的大小上限 (含)：超過時整個 push 拒絕 (秘密掃描無法涵蓋)。
fn check_line_len(len: usize, max: usize) -> Result<(), String> {
    if len > max {
        return Err(format!(
            "a line of the changes is larger than {max} bytes (e.g. a large binary file), so it cannot be scanned for secrets"
        ));
    }
    Ok(())
}

fn too_much_to_scan(what: &str, max: u64) -> String {
    format!("{what}: more than {max} bytes of changes to scan for secrets; push fewer or smaller commits")
}

/// 在 blocking thread 交給 `scanner` 一批
async fn feed<S: Scan>(mut scanner: S, batch: Vec<u8>) -> Result<(bool, S), String> {
    tokio::task::spawn_blocking(move || (scanner.feed(&batch), scanner))
        .await
        .map_err(|_| "secret scan failed".to_string())
}

/// commit 物件不能確定掃得完整的原因：header 讀不懂 (`header`)，或宣告 UTF-8 以外的 `encoding` (`encoding`；例如
/// UTF-16 在 NUL 截斷、git 不認得的名稱)；掃得完整時為 `None`。每行為 `<key> <value>` 或空白開頭的接續行
/// (`gpgsig`、`mergetag`)
pub fn unscannable_reason(body: &[u8]) -> Option<&'static str> {
    let mut lines = body.split(|b| *b == b'\n').take_while(|l| !l.is_empty()).peekable();
    if lines.peek().is_none_or(|l| l[0] == b' ') {
        return Some("header");
    }
    let mut encoding = None;
    for l in lines.filter(|l| l[0] != b' ') {
        let Some(sp) = l.iter().position(|b| *b == b' ') else {
            return Some("header");
        };
        let (key, value) = (&l[..sp], &l[sp + 1..]);
        if !key.iter().all(u8::is_ascii_graphic) {
            return Some("header");
        }
        if key.eq_ignore_ascii_case(b"encoding")
            && !value.eq_ignore_ascii_case(b"utf-8")
            && !value.eq_ignore_ascii_case(b"utf8")
        {
            encoding = Some("encoding");
        }
    }
    encoding
}

/// `git log` 掃描的 commit：範圍 (`a..b`)，或列出的 commit (不走訪歷史)
#[derive(Debug, Clone, Copy)]
pub enum Revs<'a> {
    Range(&'a str),
    List(&'a [String]),
}

impl<'a> From<&'a str> for Revs<'a> {
    fn from(r: &'a str) -> Self {
        Revs::Range(r)
    }
}

impl<'a> From<&'a String> for Revs<'a> {
    fn from(r: &'a String) -> Self {
        Revs::Range(r)
    }
}

impl Revs<'_> {
    /// 列出的是空的：沒有東西要掃 (不能交給 `git log`：沒有參數時是 HEAD)
    fn is_empty(&self) -> bool {
        matches!(self, Revs::List(l) if l.is_empty())
    }

    fn add_to(&self, c: &mut Command) {
        match self {
            Revs::Range(r) => c.args(["--end-of-options", r]),
            Revs::List(l) => c.args(["--no-walk=unsorted", "--end-of-options"]).args(*l),
        };
    }
}

/// 逐批掃描的對象 (例如秘密掃描)：每批是完整的行，批次之間可保留狀態。不必再讀時回傳 `true`
pub trait Scan: Send + 'static {
    fn feed(&mut self, chunk: &[u8]) -> bool;
    /// 找到了 (掃描結束後判斷)
    fn found(&self) -> bool;
    /// 一行的結尾 (`-z` 的輸出為 NUL)
    fn separator(&self) -> u8 {
        b'\n'
    }
}

/// 每批交給 [`Scan`] 的大約大小
pub const SCAN_BATCH: usize = 4 * 1024 * 1024;

/// 逐批掃描的上限：一行、整段輸出
#[derive(Debug, Clone, Copy)]
pub struct ScanLimits {
    pub line: usize,
    pub total: u64,
}

/// `ls_remote` 的筆數上限
pub const LS_REMOTE_MAX: usize = 100_000;
/// `ls_remote` 讀取的輸出上限 (超過時停止讀取並錯誤；一筆約 41 bytes 加 ref 名稱)
pub const LS_REMOTE_BYTES: u64 = 32 * 1024 * 1024;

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
            // partial clone 缺的物件只由 fetch_blobs 取得，其他指令不自己連線 (git 2.44 起)
            .env("GIT_NO_LAZY_FETCH", "1")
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
            // mirror 與 agent 的 repo 以 alternates 共用物件：任何 repo 都不自動 gc (不刪除物件)
            "gc.auto=0".into(),
            "maintenance.auto=false".into(),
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

    /// bare repo (mirror)。
    pub async fn init_bare(&self, dir: &Path) -> Result<(), String> {
        let mut c = self.command(dir);
        c.args(["init", "-q", "--bare"]);
        Self::run(c, SHORT_TIMEOUT, "init").await.map(drop)
    }

    /// `git config --local <key> <value>` (`add` 時加一個值，不取代既有的)。
    pub async fn config(&self, dir: &Path, key: &str, value: &str, add: bool) -> Result<(), String> {
        let mut c = self.command(dir);
        c.args(["config", "--local"]);
        if add {
            c.arg("--add");
        }
        c.args([key, value]);
        Self::run(c, SHORT_TIMEOUT, "config").await.map(drop)
    }

    /// fetch `refspecs` (例：`+refs/merge-requests/3/head:refs/remotes/origin/mr`)。
    pub async fn fetch(
        &self,
        dir: &Path,
        url: &str,
        auth_header: Option<&str>,
        refspecs: &[String],
    ) -> Result<(), String> {
        self.fetch_with(dir, url, auth_header, refspecs, false).await
    }

    /// mirror 的 fetch：另加 `--prune`，上游已刪除的 ref (`refspecs` 的目的地) 先刪除再 fetch。
    /// 只刪 ref，物件不刪 (不 gc)：以 alternates 借用物件的 agent repo 不受影響；上游刪除 `feature` 後再推
    /// `feature/x` 也不會因 ref 的目錄／檔案衝突而永遠 fetch 失敗。
    pub async fn fetch_mirror(
        &self,
        dir: &Path,
        url: &str,
        auth_header: &str,
        refspecs: &[String],
    ) -> Result<(), String> {
        self.fetch_with(dir, url, Some(auth_header), refspecs, true).await
    }

    /// [`Git::command`]，token 的 header 放在環境變數 (不進參數與設定檔)
    fn authed(&self, dir: &Path, auth_header: Option<&str>) -> Command {
        let mut c = self.command(dir);
        if let Some(h) = auth_header {
            c.env("GIT_CONFIG_COUNT", "1")
                .env("GIT_CONFIG_KEY_0", "http.extraHeader")
                .env("GIT_CONFIG_VALUE_0", h);
        }
        c
    }

    async fn fetch_with(
        &self,
        dir: &Path,
        url: &str,
        auth_header: Option<&str>,
        refspecs: &[String],
        prune: bool,
    ) -> Result<(), String> {
        let mut c = self.authed(dir, auth_header);
        c.args(["fetch", "-q", "--no-tags"]);
        if prune {
            c.arg("--prune");
        }
        c.args(["--", url]).args(refspecs);
        Self::run(c, FETCH_TIMEOUT, "fetch").await.map(drop)
    }

    /// mirror 中不在 `keep` 的 MR head (`refs/merge-requests/<iid>/head`) 刪除 (只刪 ref，物件保留)。回傳刪除的數量
    pub async fn prune_mr_refs(&self, dir: &Path, keep: &[u64]) -> Result<usize, String> {
        use tokio::io::AsyncWriteExt;
        let mut c = self.command(dir);
        c.args(["for-each-ref", "--format=%(refname)", "refs/merge-requests"]);
        let out = Self::run(c, SHORT_TIMEOUT, "for-each-ref").await?;
        let stale: Vec<&str> = out
            .lines()
            .filter(|r| {
                r.strip_prefix("refs/merge-requests/")
                    .and_then(|x| x.strip_suffix("/head"))
                    .and_then(|n| n.parse::<u64>().ok())
                    .is_some_and(|n| !keep.contains(&n))
            })
            .collect();
        if stale.is_empty() {
            return Ok(0);
        }
        let mut input = String::new();
        for r in &stale {
            input.push_str(&format!("delete {r}\n"));
        }
        let mut c = self.command(dir);
        c.args(["update-ref", "--stdin"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let mut child = c.spawn().map_err(|e| format!("git update-ref: {e}"))?;
        let mut stdin = child.stdin.take().ok_or("git update-ref: no stdin")?;
        let res = tokio::time::timeout(SHORT_TIMEOUT, async {
            stdin
                .write_all(input.as_bytes())
                .await
                .map_err(|e| format!("git update-ref: {e}"))?;
            drop(stdin);
            child.wait().await.map_err(|e| format!("git update-ref: {e}"))
        })
        .await
        .map_err(|_| "git update-ref: timed out".to_string())??;
        if !res.success() {
            return Err("git update-ref failed".into());
        }
        Ok(stale.len())
    }

    /// 物件庫的 loose 物件數與 pack 數 (`count-objects -v`)
    pub async fn object_counts(&self, dir: &Path) -> Result<(u64, u64), String> {
        let mut c = self.command(dir);
        c.args(["count-objects", "-v"]);
        let out = Self::run(c, SHORT_TIMEOUT, "count-objects").await?;
        let get = |k: &str| {
            out.lines()
                .find_map(|l| l.strip_prefix(k).and_then(|v| v.trim().parse::<u64>().ok()))
                .unwrap_or(0)
        };
        Ok((get("count:"), get("packs:")))
    }

    /// 重新打包成一個 pack，**不刪除任何物件**：`-a -d --keep-unreachable` 把不可達的物件 (含 loose) 也放進新的 pack，
    /// 不執行 prune (借用物件的 agent repo 不會失效)
    pub async fn repack_keep_all(&self, dir: &Path) -> Result<(), String> {
        let mut c = self.command(dir);
        c.args([
            "repack",
            "-q",
            "-a",
            "-d",
            "--keep-unreachable",
            "--no-write-bitmap-index",
        ]);
        Self::run(c, FETCH_TIMEOUT, "repack").await.map(drop)
    }

    /// `patterns` (例：`refs/heads`) 底下每個 ref 指向的 commit。
    pub async fn ref_tips(&self, dir: &Path, patterns: &[&str]) -> Result<Vec<String>, String> {
        let mut c = self.command(dir);
        c.args(["for-each-ref", "--format=%(objectname)"]).args(patterns);
        let out = Self::run(c, SHORT_TIMEOUT, "for-each-ref").await?;
        let tips: Vec<String> = out.lines().map(str::to_string).collect();
        if tips.iter().any(|t| !valid_sha(t)) {
            return Err("for-each-ref: invalid object name".into());
        }
        Ok(tips)
    }

    /// `rev` 的 tree 中的 submodule (gitlink，mode 160000)：`(commit, 路徑)`，最多 `max` 個 (超過時錯誤)
    pub async fn gitlinks(&self, dir: &Path, rev: &str, max: usize) -> Result<(Vec<(String, String)>, bool), String> {
        if !valid_sha(rev) {
            return Err("invalid revision".into());
        }
        let mut c = self.command(dir);
        c.args(["ls-tree", "-r", "-z", "--full-tree", rev]);
        let out = Self::run(c, SHORT_TIMEOUT, "ls-tree").await?;
        let mut links = Vec::new();
        for entry in out.split('\0').filter(|e| !e.is_empty()) {
            let (meta, path) = entry.split_once('\t').ok_or("ls-tree: invalid output")?;
            let mut f = meta.split(' ');
            if let (Some("160000"), Some("commit"), Some(sha)) = (f.next(), f.next(), f.next()) {
                if !valid_sha(sha) {
                    return Err("ls-tree: invalid object name".into());
                }
                if links.len() == max {
                    return Ok((links, true));
                }
                links.push((sha.to_string(), path.to_string()));
            }
        }
        Ok((links, false))
    }

    /// `rev` 的 `.gitmodules` 中每個 submodule 的 `(path, url)` (以 `git config --blob` 解析，不執行任何設定)；
    /// 沒有 `.gitmodules` 時為空
    pub async fn gitmodules(&self, dir: &Path, rev: &str) -> Result<Vec<(String, String)>, String> {
        if !valid_sha(rev) {
            return Err("invalid revision".into());
        }
        let mut c = self.command(dir);
        c.args(["cat-file", "-e", &format!("{rev}:.gitmodules")]);
        if Self::run(c, SHORT_TIMEOUT, "cat-file").await.is_err() {
            return Ok(Vec::new());
        }
        let mut c = self.command(dir);
        c.args([
            "config",
            "-z",
            "--blob",
            &format!("{rev}:.gitmodules"),
            "--get-regexp",
            r"^submodule\..*\.(path|url)$",
        ]);
        let out = Self::run(c, SHORT_TIMEOUT, "config").await.unwrap_or_default();
        Ok(parse_gitmodules(&out))
    }

    /// `roots` (commit) 的 tree 中，`judge` 判定為排除的路徑 (`(路徑, 是目錄)`；排除的目錄不再往下)。
    /// `judge(名稱, 所在位置)`：子目錄的位置由 [`child`] 決定。
    /// 以一個 `git cat-file --batch` 讀取 tree 物件，同一個 tree 只讀一次 (分支之間共用的子目錄不重複)；
    /// tree 數、項目數、結果數有上限，超過時錯誤 (fail closed)。
    pub async fn tree_hits(
        &self,
        dir: &Path,
        roots: &[String],
        judge: impl Fn(&str, Ctx) -> Verdict,
    ) -> Result<std::collections::BTreeSet<(String, bool)>, String> {
        let (trees, root_ids) = self.read_trees(dir, roots).await?;
        // (tree, 所在位置) 底下 (任何深度) 是否有排除的名稱：DAG 的後序 (以明確的 stack，不遞迴)
        let mut has: std::collections::HashMap<(&str, Ctx), bool> = std::collections::HashMap::new();
        for root in &root_ids {
            let mut stack: Vec<((&str, Ctx), bool)> = vec![((root.as_str(), Ctx::Top), false)];
            while let Some((key, expanded)) = stack.pop() {
                if has.contains_key(&key) {
                    continue;
                }
                let node = &trees[key.0];
                if expanded {
                    let v = node.entries.iter().any(|e| match judge(&e.name, key.1) {
                        Verdict::Drop => true,
                        v => e.tree && has[&(e.id.as_str(), child(key.1, v))],
                    });
                    has.insert(key, v);
                } else {
                    stack.push((key, true));
                    for e in node.entries.iter().filter(|e| e.tree) {
                        let v = judge(&e.name, key.1);
                        let sub = (e.id.as_str(), child(key.1, v));
                        if v != Verdict::Drop && !has.contains_key(&sub) {
                            stack.push((sub, false));
                        }
                    }
                }
            }
        }
        let mut out = std::collections::BTreeSet::new();
        for root in &root_ids {
            let mut stack: Vec<(String, (&str, Ctx))> = vec![(String::new(), (root.as_str(), Ctx::Top))];
            while let Some((prefix, (id, ctx))) = stack.pop() {
                for e in &trees[id].entries {
                    let path = if prefix.is_empty() {
                        e.name.clone()
                    } else {
                        format!("{prefix}/{}", e.name)
                    };
                    let v = judge(&e.name, ctx);
                    if v == Verdict::Drop {
                        out.insert((path, e.tree));
                        if out.len() > MAX_TREE_HITS {
                            return Err(format!(
                                "the repository has more than {MAX_TREE_HITS} Claude settings paths"
                            ));
                        }
                    } else if e.tree && has[&(e.id.as_str(), child(ctx, v))] {
                        stack.push((path, (e.id.as_str(), child(ctx, v))));
                    }
                }
            }
        }
        Ok(out)
    }

    /// 從 `roots` 讀取所有可達的 tree (只有 tree 物件，不讀 blob)。回傳 tree 的內容與每個 root 的 tree id。
    async fn read_trees(
        &self,
        dir: &Path,
        roots: &[String],
    ) -> Result<(std::collections::HashMap<String, Tree>, Vec<String>), String> {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        let mut c = self.command(dir);
        c.args(["cat-file", "--batch"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        let mut child = c.spawn().map_err(|e| format!("git cat-file: {e}"))?;
        let mut input = child.stdin.take().ok_or("git cat-file: no stdin")?;
        let mut output = BufReader::new(child.stdout.take().ok_or("git cat-file: no stdout")?);
        let work = async {
            let mut trees: std::collections::HashMap<String, Tree> = std::collections::HashMap::new();
            let mut root_ids = Vec::new();
            let mut entries_total = 0usize;
            let mut header = String::new();
            // 先依序讀 root 的 tree，之後讀尚未讀過的子 tree
            let mut pending: std::collections::VecDeque<String> =
                roots.iter().map(|r| format!("{r}^{{tree}}")).collect();
            let mut roots_left = roots.len();
            while let Some(name) = pending.pop_front() {
                let is_root = roots_left > 0;
                if !is_root && trees.contains_key(&name) {
                    continue;
                }
                input
                    .write_all(format!("{name}\n").as_bytes())
                    .await
                    .map_err(|e| format!("git cat-file: {e}"))?;
                input.flush().await.map_err(|e| format!("git cat-file: {e}"))?;
                header.clear();
                output
                    .read_line(&mut header)
                    .await
                    .map_err(|e| format!("git cat-file: {e}"))?;
                let parts: Vec<&str> = header.trim_end().split(' ').collect();
                let [id, "tree", size] = parts[..] else {
                    return Err("git cat-file: not a tree".to_string());
                };
                let size: usize = size.parse().map_err(|_| "git cat-file: invalid size")?;
                if !valid_sha(id) || size > MAX_TREE_BYTES {
                    return Err("git cat-file: invalid tree".into());
                }
                let mut body = vec![0u8; size + 1];
                output
                    .read_exact(&mut body)
                    .await
                    .map_err(|e| format!("git cat-file: {e}"))?;
                body.pop();
                let id = id.to_string();
                if is_root {
                    roots_left -= 1;
                    root_ids.push(id.clone());
                }
                if trees.contains_key(&id) {
                    continue;
                }
                let tree = Tree::parse(&body, id.len() / 2)?;
                entries_total += tree.entries.len();
                if trees.len() >= MAX_TREES || entries_total > MAX_TREE_ENTRIES {
                    return Err("the repository is too large to list its Claude settings paths".into());
                }
                for e in tree.entries.iter().filter(|e| e.tree) {
                    if !trees.contains_key(&e.id) {
                        pending.push_back(e.id.clone());
                    }
                }
                trees.insert(id, tree);
            }
            Ok((trees, root_ids))
        };
        let res = tokio::time::timeout(FETCH_TIMEOUT, work)
            .await
            .map_err(|_| "git cat-file: timed out".to_string())?;
        drop(input);
        let _ = child.kill().await;
        res
    }

    /// 工作目錄的大小沒有上限：`timeout` 由呼叫端決定 ([`checkout_timeout`])
    pub async fn checkout(&self, dir: &Path, rev: &str, timeout: Duration) -> Result<(), String> {
        // checkout --detach 不接受 `--end-of-options` (git 2.43)：看起來像選項的 rev 一律拒絕
        if rev.is_empty() || rev.starts_with('-') {
            return Err("invalid revision".into());
        }
        let mut c = self.command(dir);
        c.args(["checkout", "-q", "--detach", rev]);
        Self::run(c, timeout, "checkout").await.map(drop).map_err(|e| {
            if e.ends_with("timed out") {
                format!(
                    "{e} after {} s: the working tree of this repository is too large or the disk is too slow",
                    timeout.as_secs()
                )
            } else {
                e
            }
        })
    }

    /// `refs/remotes/origin/HEAD` 指向 `refs/remotes/origin/<branch>` (symbolic ref)：
    /// `git diff origin/HEAD...` 這類以 `origin/HEAD` 為基準的工具 (例如 Claude Code 的 `/security-review`) 可直接使用。
    pub async fn set_origin_head(&self, dir: &Path, branch: &str) -> Result<(), String> {
        if !valid_branch(branch) {
            return Err("invalid branch".into());
        }
        let mut c = self.command(dir);
        c.args([
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            &format!("refs/remotes/origin/{branch}"),
        ]);
        Self::run(c, SHORT_TIMEOUT, "symbolic-ref").await.map(drop)
    }

    /// 從 `remote.origin.url` (本機的 mirror) fetch `remote.origin.fetch` 的 ref：objects 已經以 alternates 共用，
    /// 只寫入 ref。只在 oberon 私有的 repo 執行；不帶任何認證。
    pub async fn fetch_origin(&self, dir: &Path) -> Result<(), String> {
        let mut c = self.command(dir);
        c.args(["-c", "protocol.file.allow=always"]).args([
            "fetch",
            "-q",
            "--no-tags",
            "--no-recurse-submodules",
            "origin",
        ]);
        Self::run(c, FETCH_TIMEOUT, "fetch (mirror)").await.map(drop)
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

    /// 唯一的 merge base；沒有共同祖先或不只一個 (criss-cross merge) 時為 `None`
    pub async fn merge_base(&self, dir: &Path, a: &str, b: &str) -> Result<Option<String>, String> {
        let mut c = self.command(dir);
        c.args(["merge-base", "--all", a, b]);
        let out = tokio::time::timeout(SHORT_TIMEOUT, c.output())
            .await
            .map_err(|_| "git merge-base: timed out".to_string())?
            .map_err(|e| format!("git merge-base: {e}"))?;
        match out.status.code() {
            Some(0) => {}
            Some(1) => return Ok(None),
            _ => return Err("git merge-base failed".into()),
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let bases: Vec<&str> = text.lines().collect();
        match bases[..] {
            [one] if valid_sha(one) => Ok(Some(one.to_string())),
            [_, _, ..] => Ok(None),
            _ => Err("merge-base: invalid object name".into()),
        }
    }

    /// `range` 的 commit 與各自的 parent (依序)，扣除 `known` (ref 或 `--glob=…`) 走得到的 (最多 `max` 個，超過為錯誤)
    pub async fn new_commits(
        &self,
        dir: &Path,
        range: &str,
        known: &[&str],
        max: u64,
    ) -> Result<Vec<(String, Vec<String>)>, String> {
        let mut c = self.command(dir);
        c.args(["rev-list", "--parents", range, "--not"]).args(known);
        let out = Self::run(c, SHORT_TIMEOUT, "rev-list").await?;
        let mut commits = Vec::new();
        for l in out.lines() {
            let mut ids = l.split(' ').map(str::to_string);
            let id = ids.next().unwrap_or_default();
            let parents: Vec<String> = ids.collect();
            if commits.len() as u64 >= max || !valid_sha(&id) || !parents.iter().all(|p| valid_sha(p)) {
                return Err("rev-list: too many commits or an invalid object name".into());
            }
            commits.push((id, parents));
        }
        Ok(commits)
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

    /// `range` 的 commit (最多 `max` 個，超過為錯誤)。
    pub async fn rev_list(&self, dir: &Path, range: &str, max: u64) -> Result<Vec<String>, String> {
        let mut c = self.command(dir);
        c.args(["rev-list", range]);
        let out = Self::run(c, SHORT_TIMEOUT, "rev-list").await?;
        let ids: Vec<String> = out.lines().map(str::to_string).collect();
        if ids.len() as u64 > max || !ids.iter().all(|i| valid_sha(i)) {
            return Err("rev-list: too many commits or an invalid object name".into());
        }
        Ok(ids)
    }

    /// 一個 commit 變更的檔案 (對每個 parent；第一個 commit 對空 tree；不偵測 rename)。
    /// 路徑不是 UTF-8 時錯誤 (之後的檢查以字串指定路徑，不能讓它對不到而略過)
    pub async fn commit_files(&self, dir: &Path, commit: &str) -> Result<Vec<String>, String> {
        unique_paths(&self.diff_tree(dir, &["-m", "--root", "--no-commit-id", commit]).await?)
    }

    /// `commit` 與 `parent` 不同的檔案 (不偵測 rename；路徑不是 UTF-8 時錯誤)
    pub async fn files_since(&self, dir: &Path, parent: &str, commit: &str) -> Result<Vec<String>, String> {
        unique_paths(&self.diff_tree(dir, &[parent, commit]).await?)
    }

    /// `commit` 比 `parent` 多的路徑 (含目錄，同 [`Git::scan_new_paths`])
    pub async fn paths_added_since(&self, dir: &Path, parent: &str, commit: &str) -> Result<Vec<Vec<u8>>, String> {
        let out = self.diff_tree(dir, &["-t", "--diff-filter=A", parent, commit]).await?;
        Ok(out
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .map(<[u8]>::to_vec)
            .collect())
    }

    /// `git diff-tree -r --name-only -z` 的輸出
    async fn diff_tree(&self, dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
        let mut c = self.command(dir);
        c.args([
            "diff-tree",
            "-r",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--name-only",
            "-z",
        ])
        .args(args);
        let out = tokio::time::timeout(SHORT_TIMEOUT, c.output())
            .await
            .map_err(|_| "git diff-tree: timed out".to_string())?
            .map_err(|e| format!("git diff-tree: {e}"))?;
        if !out.status.success() {
            return Err("git diff-tree failed".into());
        }
        Ok(out.stdout)
    }

    /// `commit` 有兩個以上的 parent
    pub async fn is_merge(&self, dir: &Path, commit: &str) -> bool {
        self.rev_parse(dir, &format!("{commit}^2")).await.is_ok()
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

    /// `rev` 的 `.gitattributes` (任何一層) 有 `filter=lfs`：repo 使用 Git LFS。只讀 tree 中的檔案 (`git grep`，不執行 filter)
    pub async fn uses_lfs(&self, dir: &Path, rev: &str) -> Result<bool, String> {
        let mut c = self.command(dir);
        c.args([
            "grep",
            "-q",
            "-I",
            "--no-textconv",
            "-F",
            "-e",
            "filter=lfs",
            rev,
            "--",
            ".gitattributes",
            ":(glob)**/.gitattributes",
        ]);
        let out = tokio::time::timeout(SHORT_TIMEOUT, c.output())
            .await
            .map_err(|_| "git grep: timed out".to_string())?
            .map_err(|e| format!("git grep: {e}"))?;
        match out.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err("git grep failed".into()),
        }
    }

    /// `files` 之中，依 `rev` 的 `.gitattributes` 由 Git LFS 管理 (`filter=lfs`) 的路徑。
    /// `git check-attr --source` 只讀 tree 中的 `.gitattributes` (私有 repo 的 `info/attributes` 是空的，全域設定已關閉)
    pub async fn lfs_paths(&self, dir: &Path, rev: &str, files: &[String]) -> Result<Vec<String>, String> {
        use tokio::io::AsyncWriteExt;
        if files.is_empty() {
            return Ok(Vec::new());
        }
        let mut c = self.command(dir);
        c.args(["check-attr", "-z", "--stdin"])
            .arg(format!("--source={rev}"))
            .arg("filter")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        let mut child = c.spawn().map_err(|e| format!("git check-attr: {e}"))?;
        let mut input = Vec::new();
        for f in files {
            if f.as_bytes().contains(&0) {
                return Err("git check-attr: invalid path".into());
            }
            input.extend_from_slice(f.as_bytes());
            input.push(0);
        }
        let mut stdin = child.stdin.take().ok_or("git check-attr: no stdin")?;
        let writer = async move {
            let r = stdin.write_all(&input).await;
            drop(stdin);
            r
        };
        let (w, out) = tokio::time::timeout(SHORT_TIMEOUT, async { tokio::join!(writer, child.wait_with_output()) })
            .await
            .map_err(|_| "git check-attr: timed out".to_string())?;
        w.map_err(|e| format!("git check-attr: {e}"))?;
        let out = out.map_err(|e| format!("git check-attr: {e}"))?;
        if !out.status.success() {
            return Err("git check-attr failed".into());
        }
        // 每個路徑三個欄位：`<path>\0filter\0<value>\0`
        let fields: Vec<&[u8]> = out.stdout.split(|b| *b == 0).collect();
        let mut lfs = Vec::new();
        for chunk in fields.chunks(3) {
            if let [path, _, value] = chunk
                && *value == b"lfs"
            {
                lfs.push(String::from_utf8_lossy(path).into_owned());
            }
        }
        Ok(lfs)
    }

    /// `spec` (`<rev>:<path>`) 的 blob：(物件 id, 大小)。不存在 (例如已刪除的檔案) 或不是 blob (submodule) 時為 `None`
    pub async fn blob_at(&self, dir: &Path, spec: &str) -> Result<Option<(String, u64)>, String> {
        let mut c = self.command(dir);
        c.args(["rev-parse", "--verify", "-q", "--end-of-options", spec]);
        let Ok(id) = Self::run(c, SHORT_TIMEOUT, "rev-parse").await else {
            return Ok(None);
        };
        if !valid_sha(&id) {
            return Err("rev-parse: invalid object name".into());
        }
        let mut c = self.command(dir);
        c.args(["cat-file", "-t", &id]);
        if Self::run(c, SHORT_TIMEOUT, "cat-file").await.ok().as_deref() != Some("blob") {
            return Ok(None);
        }
        let mut c = self.command(dir);
        c.args(["cat-file", "-s", &id]);
        let size = Self::run(c, SHORT_TIMEOUT, "cat-file")
            .await?
            .parse()
            .map_err(|_| "cat-file: invalid size".to_string())?;
        Ok(Some((id, size)))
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

    /// 兩個 commit 之間新增或修改的一般檔案 (路徑, blob id)，不偵測 rename；其他變更只有路徑。新增或修改的檔案超過 `max` 個為錯誤
    pub async fn changed_blobs(&self, dir: &Path, base: &str, head: &str, max: usize) -> Result<ChangedBlobs, String> {
        let mut c = self.command(dir);
        c.args([
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--raw",
            "--no-abbrev",
            "-z",
            "--diff-filter=AMTD",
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
        parse_raw_diff(&out.stdout, max)
    }

    /// 檔案內容 (`rev:path`)；不存在為錯誤。
    pub async fn show(&self, dir: &Path, spec: &str) -> Result<String, String> {
        let mut c = self.command(dir);
        c.args(["cat-file", "blob", spec]);
        Self::run(c, SHORT_TIMEOUT, "cat-file").await
    }

    /// `base`..`head` 的最終差異 (`-U0`，二進位檔也以文字展開)，逐批交給 `scanner`，回傳掃描後的 `scanner`。
    pub async fn scan_diff<S: Scan>(
        &self,
        dir: &Path,
        base: &str,
        head: &str,
        scanner: S,
        limits: ScanLimits,
    ) -> Result<S, String> {
        let c = self.command(dir);
        self.diff_with(c, base, head, scanner, limits).await
    }

    /// 同 [`Git::scan_diff`]，但非 ASCII 的檔名照原樣，不寫成加引號的 `"\344…"` (含控制字元、引號、反斜線的仍加引號)
    pub async fn scan_diff_plain_names<S: Scan>(
        &self,
        dir: &Path,
        base: &str,
        head: &str,
        scanner: S,
        limits: ScanLimits,
    ) -> Result<S, String> {
        let mut c = self.command(dir);
        c.args(["-c", "core.quotePath=false"]);
        self.diff_with(c, base, head, scanner, limits).await
    }

    async fn diff_with<S: Scan>(
        &self,
        mut c: Command,
        base: &str,
        head: &str,
        scanner: S,
        limits: ScanLimits,
    ) -> Result<S, String> {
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
        self.scan(c, "git diff", scanner, limits).await
    }

    /// `revs` 中每個 commit 的差異 (`log -p -U0`；merge 以第一個 parent 為準)，以 hunk 格式給秘密掃描：
    /// commit 的分隔行為 `commit <sha>` (不含訊息)，訊息另以 [`Git::scan_messages`] 掃描。
    pub async fn scan_log_patches<S: Scan>(
        &self,
        dir: &Path,
        revs: impl Into<Revs<'_>>,
        scanner: S,
        limits: ScanLimits,
    ) -> Result<S, String> {
        let revs = revs.into();
        if revs.is_empty() {
            return Ok(scanner);
        }
        let mut c = self.command(dir);
        c.args([
            "log",
            "-p",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--diff-merges=first-parent",
            "-U0",
            "--text",
            "--no-color",
            "--format=commit %H",
        ]);
        revs.add_to(&mut c);
        self.scan(c, "git log", scanner, limits).await
    }

    /// `revs` 中每個 commit 新增的路徑 (含目錄：空目錄在差異中看不到；merge 以第一個 parent 為準)，以 NUL 分隔：
    /// 每個 commit 是一個空的項目、`<sha>`、路徑 (`scanner` 用 [`crate::push::LeakScanner::paths`])
    pub async fn scan_new_paths<S: Scan>(
        &self,
        dir: &Path,
        revs: impl Into<Revs<'_>>,
        scanner: S,
        limits: ScanLimits,
    ) -> Result<S, String> {
        let revs = revs.into();
        if revs.is_empty() {
            return Ok(scanner);
        }
        let mut c = self.command(dir);
        c.args([
            "log",
            "-z",
            "-r",
            "-t",
            "--name-only",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--diff-filter=A",
            "--diff-merges=first-parent",
            "--no-color",
            "--format=%x00%H",
        ]);
        revs.add_to(&mut c);
        self.scan(c, "git log", scanner, limits).await
    }

    /// `commits` 的原始物件 (header 與訊息)：實際推上去的 bytes，不經 git 依 `encoding` header 的轉換，也不在 NUL 截斷。
    /// 每個 commit 前是一行 `\0<sha>` (內容的 NUL 換成空白，不能偽造這一行)。
    /// 另回傳不能確定掃得完整的 commit 與原因 ([`unscannable_reason`])：呼叫端要取得使用者核准才能 push
    pub async fn scan_commits<S: Scan>(
        &self,
        dir: &Path,
        commits: &[String],
        mut scanner: S,
        limits: ScanLimits,
    ) -> Result<(S, Vec<(String, &'static str)>), String> {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        let err = |e: std::io::Error| format!("git cat-file: {e}");
        let mut c = self.command(dir);
        c.args(["cat-file", "--batch"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        let mut child = c.spawn().map_err(err)?;
        let mut input = child.stdin.take().ok_or("git cat-file: no stdin")?;
        let mut output = BufReader::new(child.stdout.take().ok_or("git cat-file: no stdout")?);
        let work = async {
            let mut unscannable = Vec::new();
            let mut batch: Vec<u8> = Vec::new();
            let mut header = String::new();
            let mut total: u64 = 0;
            for (i, id) in commits.iter().enumerate() {
                input.write_all(format!("{id}\n").as_bytes()).await.map_err(err)?;
                input.flush().await.map_err(err)?;
                header.clear();
                output.read_line(&mut header).await.map_err(err)?;
                let size: usize = match header.trim_end().split(' ').collect::<Vec<_>>()[..] {
                    [got, "commit", size] if got == id => size.parse().ok(),
                    _ => None,
                }
                .ok_or("git cat-file: not a commit")?;
                // 先看大小再配置記憶體
                check_line_len(size, limits.line)?;
                total += size as u64;
                if total > limits.total {
                    return Err(too_much_to_scan("git cat-file", limits.total));
                }
                let mut body = vec![0u8; size + 1];
                output.read_exact(&mut body).await.map_err(err)?;
                if body.pop() != Some(b'\n') {
                    return Err("git cat-file: malformed output".to_string());
                }
                if let Some(why) = unscannable_reason(&body) {
                    unscannable.push((id.clone(), why));
                }
                batch.extend_from_slice(format!("\0{id}\n").as_bytes());
                batch.extend(body.iter().map(|b| if *b == 0 { b' ' } else { *b }));
                batch.push(b'\n');
                if batch.len() >= SCAN_BATCH || i + 1 == commits.len() {
                    let (stop, s) = feed(scanner, std::mem::take(&mut batch)).await?;
                    scanner = s;
                    if stop {
                        break;
                    }
                }
            }
            Ok((scanner, unscannable))
        };
        // child 在 drop 時結束 (kill_on_drop)
        tokio::time::timeout(FETCH_TIMEOUT, work)
            .await
            .map_err(|_| "git cat-file: timed out".to_string())?
    }

    /// `revs` 中每個 commit 的作者、committer 與訊息，依 commit 的 `encoding` 轉成 UTF-8 後的文字
    /// (原始 bytes 另以 [`Git::scan_commits`] 掃描)；`scanner` 要把每一行當作新增行。
    /// 每個 commit 前是一行 `\0<sha>` (git 輸出的訊息不含 NUL，用來標示位置)。
    pub async fn scan_messages<S: Scan>(
        &self,
        dir: &Path,
        revs: impl Into<Revs<'_>>,
        scanner: S,
        limits: ScanLimits,
    ) -> Result<S, String> {
        let revs = revs.into();
        if revs.is_empty() {
            return Ok(scanner);
        }
        let mut c = self.command(dir);
        // 作者與 committer 的名稱、email 也由 agent 決定：一併掃描
        c.args(["log", "--no-color", "--format=%x00%H%n%an <%ae>%n%cn <%ce>%n%B"]);
        revs.add_to(&mut c);
        self.scan(c, "git log", scanner, limits).await
    }

    /// 逐批讀取 stdout (每批是完整的行，約 [`SCAN_BATCH`] bytes)，在 blocking thread 交給 `scanner`：
    /// 不把整段輸出放進記憶體。`scanner` 不必再讀時停止並結束程序，回傳 `scanner`；單行或總量超過 `limits`、逾時、非 0 結束為錯誤
    async fn scan<S: Scan>(&self, mut c: Command, what: &str, scanner: S, limits: ScanLimits) -> Result<S, String> {
        use tokio::io::AsyncReadExt;
        c.stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        let mut child = c.spawn().map_err(|e| format!("{what}: {e}"))?;
        let mut out = child.stdout.take().ok_or_else(|| format!("{what}: no output"))?;
        let sep = scanner.separator();
        let mut slot = Some(scanner);
        let work = async {
            let mut buf: Vec<u8> = Vec::new();
            let mut chunk = vec![0u8; 64 * 1024];
            let mut total: u64 = 0;
            loop {
                let n = out.read(&mut chunk).await.map_err(|e| format!("{what}: {e}"))?;
                total += n as u64;
                if total > limits.total {
                    return Err(too_much_to_scan(what, limits.total));
                }
                buf.extend_from_slice(&chunk[..n]);
                let eof = n == 0;
                let cut = if eof {
                    buf.len()
                } else {
                    buf.iter().rposition(|b| *b == sep).map_or(0, |i| i + 1)
                };
                // 尚未讀到換行的部分 (一行) 超過上限
                check_line_len(buf.len() - cut, limits.line)?;
                if cut > 0 && (eof || cut >= SCAN_BATCH) {
                    let rest = buf.split_off(cut);
                    let batch = std::mem::replace(&mut buf, rest);
                    for l in batch.split(|b| *b == sep) {
                        check_line_len(l.len(), limits.line)?;
                    }
                    let s = slot.take().ok_or("secret scan failed")?;
                    let (stop, s) = feed(s, batch).await?;
                    slot = Some(s);
                    if stop {
                        return Ok(true);
                    }
                }
                if eof {
                    return Ok(false);
                }
            }
        };
        let stopped = tokio::time::timeout(FETCH_TIMEOUT, work)
            .await
            .map_err(|_| format!("{what}: timed out"))??;
        let scanner = slot.ok_or("secret scan failed")?;
        if stopped {
            let _ = child.kill().await;
            return Ok(scanner);
        }
        let status = child.wait().await.map_err(|e| format!("{what}: {e}"))?;
        if !status.success() {
            return Err(format!("{what} failed"));
        }
        Ok(scanner)
    }

    /// push 一個 refspec (不帶 `+`：不允許 force)；認證以環境變數提供。
    /// `lease` 有值時 force push，但只在遠端的分支仍是那個 commit 時 (`--force-with-lease=<ref>:<sha>`)。
    pub async fn push(
        &self,
        dir: &Path,
        url: &str,
        auth_header: &str,
        refspec: &str,
        lease: Option<&str>,
    ) -> Result<(), String> {
        if refspec.starts_with('+') {
            return Err("force push is not allowed".into());
        }
        let dst = refspec.split_once(':').map(|(_, d)| d).unwrap_or("");
        let lease_arg = match lease {
            None => None,
            Some(sha) if valid_sha(sha) && dst.starts_with("refs/heads/") => {
                Some(format!("--force-with-lease={dst}:{sha}"))
            }
            Some(_) => return Err("invalid force push".into()),
        };
        let mut c = self.command(dir);
        c.env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "http.extraHeader")
            .env("GIT_CONFIG_VALUE_0", auth_header)
            .args(["push", "-q", "--no-verify"]);
        if let Some(l) = &lease_arg {
            c.arg(l);
        }
        c.args(["--", url, refspec]);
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

    /// 遠端的 HEAD、分支與 tag：(commit, ref 名稱)；annotated tag 另有 `<tag>^{}` (指向的 commit)。
    /// 最多 [`LS_REMOTE_MAX`] 筆 (超過為錯誤)
    pub async fn ls_remote(&self, dir: &Path, url: &str) -> Result<Vec<(String, String)>, String> {
        use tokio::io::AsyncReadExt;
        let mut c = self.command(dir);
        c.args(["ls-remote", "--", url, "HEAD", "refs/heads/*", "refs/tags/*"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        let mut child = c.spawn().map_err(|e| format!("git ls-remote: {e}"))?;
        let stdout = child.stdout.take().ok_or("git ls-remote: no output")?;
        // 邊讀邊限制大小：大量的分支與 tag 不會整個讀進記憶體 (超過時 child 在 drop 時結束)
        let mut buf = Vec::new();
        let read = async {
            stdout
                .take(LS_REMOTE_BYTES + 1)
                .read_to_end(&mut buf)
                .await
                .map_err(|e| format!("git ls-remote: {e}"))?;
            if buf.len() as u64 > LS_REMOTE_BYTES {
                return Err(format!(
                    "the branch and tag list is larger than {} MiB",
                    LS_REMOTE_BYTES / 1024 / 1024
                ));
            }
            child.wait().await.map_err(|e| format!("git ls-remote: {e}"))
        };
        let status = tokio::time::timeout(FETCH_TIMEOUT, read)
            .await
            .map_err(|_| "git ls-remote: timed out".to_string())??;
        if !status.success() {
            return Err("git ls-remote failed (the repository may not exist or is not public)".into());
        }
        let out = String::from_utf8_lossy(&buf);
        let refs: Vec<(String, String)> = out
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .map(|(s, r)| (s.to_string(), r.to_string()))
            .collect();
        if refs.len() > LS_REMOTE_MAX {
            return Err(format!(
                "the branch and tag list is larger than {} MiB",
                LS_REMOTE_BYTES / 1024 / 1024
            ));
        }
        Ok(refs)
    }

    /// 只取一個 commit (`--depth 1`；以 SHA fetch，不需要分支名稱)
    pub async fn fetch_commit(&self, dir: &Path, url: &str, sha: &str) -> Result<(), String> {
        if !valid_sha(sha) {
            return Err("invalid commit".into());
        }
        let mut c = self.command(dir);
        c.args(["fetch", "-q", "--no-tags", "--depth", "1", "--", url, sha]);
        Self::run(c, FETCH_TIMEOUT, "fetch").await.map(drop)
    }

    /// 從 `url` 取得部分物件的 bare repo ([`Git::fetch_tree`]、[`Git::fetch_blobs`])：promisor remote，
    /// 缺少內容時 git 不視為損壞
    pub async fn init_partial(&self, dir: &Path, url: &str) -> Result<(), String> {
        self.init_bare(dir).await?;
        for (key, value) in [
            ("core.repositoryformatversion", "1"),
            ("extensions.partialClone", "origin"),
            ("remote.origin.url", url),
            ("remote.origin.promisor", "true"),
            ("remote.origin.partialclonefilter", "blob:none"),
        ] {
            self.config(dir, key, value, false).await?;
        }
        Ok(())
    }

    /// 只取一個 commit 與它的 tree，不含檔案內容 (`dir` 由 [`Git::init_partial`] 建立)
    pub async fn fetch_tree(&self, dir: &Path, auth_header: Option<&str>, sha: &str) -> Result<(), String> {
        if !valid_sha(sha) {
            return Err("invalid commit".into());
        }
        let mut c = self.authed(dir, auth_header);
        c.args([
            "fetch",
            "-q",
            "--no-tags",
            "--depth",
            "1",
            "--filter=blob:none",
            "origin",
            sha,
        ]);
        Self::run(c, FETCH_TIMEOUT, "fetch").await.map(drop)
    }

    /// 一次取得多個 blob 的內容 (同 git 自己補缺少的物件的方式)；已經有的不重抓
    pub async fn fetch_blobs(&self, dir: &Path, auth_header: Option<&str>, ids: &[String]) -> Result<(), String> {
        let mut ids = ids.to_vec();
        ids.sort();
        ids.dedup();
        let list = id_list(dir, &ids)?;
        let mut c = self.authed(dir, auth_header);
        c.args([
            "-c",
            "fetch.negotiationAlgorithm=noop",
            "fetch",
            "-q",
            "--no-tags",
            "--no-write-fetch-head",
            "--filter=blob:none",
            "--stdin",
            "origin",
        ])
        .stdin(list);
        Self::run(c, FETCH_TIMEOUT, "fetch").await.map(drop)
    }

    /// 一次讀出多個 blob (依 `ids` 的順序)；`max`：合計的 bytes 上限 (超過時不讀完)
    pub async fn blobs(&self, dir: &Path, ids: &[String], max: u64) -> Result<Vec<Vec<u8>>, String> {
        self.blobs_with(dir, dir, ids, max).await
    }

    /// 同 [`Git::blobs`]，id 的清單寫在 `tmp` (不寫進 `dir`，例如 mirror)
    pub async fn blobs_with(&self, dir: &Path, tmp: &Path, ids: &[String], max: u64) -> Result<Vec<Vec<u8>>, String> {
        use tokio::io::AsyncReadExt;
        let list = id_list(tmp, ids)?;
        let mut c = self.command(dir);
        c.args(["cat-file", "--batch"])
            .stdin(list)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        let mut child = c.spawn().map_err(|e| format!("git cat-file: {e}"))?;
        let stdout = child.stdout.take().ok_or("git cat-file: no output")?;
        // 每個物件另有一行標頭 (id、種類、大小) 與結尾的換行，不到 100 bytes
        let limit = max + 100 * ids.len() as u64;
        let mut buf = Vec::new();
        tokio::time::timeout(SHORT_TIMEOUT, stdout.take(limit + 1).read_to_end(&mut buf))
            .await
            .map_err(|_| "git cat-file: timed out".to_string())?
            .map_err(|e| format!("git cat-file: {e}"))?;
        if buf.len() as u64 > limit {
            return Err(format!("larger than {max} bytes in total"));
        }
        parse_batch(&buf, ids).ok_or_else(|| "git cat-file: a file is missing".into())
    }

    /// `rev` 底下 `path` 的所有項目 (遞迴)：(mode, 物件 id, 大小, 路徑)。超過 `max` 個為錯誤。
    /// 路徑為空時是整個 tree。非 UTF-8 的路徑為錯誤 (不以替代字元寫出另一個名稱)。
    /// `sizes`：讀大小 (內容要在本機)；否則大小為 `None`
    pub async fn ls_tree(
        &self,
        dir: &Path,
        rev: &str,
        path: &str,
        max: usize,
        sizes: bool,
    ) -> Result<Vec<TreeItem>, String> {
        let mut c = self.command(dir);
        c.args(["ls-tree", "-r", "-z", "--full-tree"]);
        if sizes {
            c.arg("-l");
        }
        c.args(["--end-of-options", rev]);
        if !path.is_empty() {
            c.args(["--", path]);
        }
        let out = tokio::time::timeout(SHORT_TIMEOUT, c.output())
            .await
            .map_err(|_| "git ls-tree: timed out".to_string())?
            .map_err(|e| format!("git ls-tree: {e}"))?;
        if !out.status.success() {
            return Err("git ls-tree failed".into());
        }
        let mut items = Vec::new();
        for rec in out.stdout.split(|b| *b == 0).filter(|r| !r.is_empty()) {
            if items.len() == max {
                return Err(format!("more than {max} files"));
            }
            let tab = rec.iter().position(|b| *b == b'\t').ok_or("git ls-tree: malformed")?;
            let head = std::str::from_utf8(&rec[..tab]).map_err(|_| "git ls-tree: malformed")?;
            let path = String::from_utf8(rec[tab + 1..].to_vec()).map_err(|_| "a path is not UTF-8".to_string())?;
            let f: Vec<&str> = head.split_whitespace().collect();
            let (mode, id, size) = match f[..] {
                [mode, _kind, id, size] if sizes => (mode, id, size),
                [mode, _kind, id] if !sizes => (mode, id, "-"),
                _ => return Err("git ls-tree: malformed".into()),
            };
            items.push(TreeItem {
                mode: mode.to_string(),
                id: id.to_string(),
                // submodule、tree 的大小為 `-`
                size: size.parse().ok(),
                path,
            });
        }
        Ok(items)
    }

    /// blob 的內容 (`max` bytes 以上為錯誤)
    pub async fn blob(&self, dir: &Path, id: &str, max: u64) -> Result<Vec<u8>, String> {
        if !valid_sha(id) {
            return Err("invalid object".into());
        }
        let mut c = self.command(dir);
        c.args(["cat-file", "blob", id]);
        let out = tokio::time::timeout(SHORT_TIMEOUT, c.output())
            .await
            .map_err(|_| "git cat-file: timed out".to_string())?
            .map_err(|e| format!("git cat-file: {e}"))?;
        if !out.status.success() {
            return Err("git cat-file failed".into());
        }
        if out.stdout.len() as u64 > max {
            return Err(format!("a file is larger than {max} bytes"));
        }
        Ok(out.stdout)
    }

    pub async fn head(&self, dir: &Path) -> Result<String, String> {
        let mut c = self.command(dir);
        c.args(["rev-parse", "--verify", "HEAD^{commit}"]);
        Self::run(c, SHORT_TIMEOUT, "rev-parse").await
    }
}

/// [`Git::changed_blobs`] 的結果
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ChangedBlobs {
    pub blobs: Vec<(String, String)>,
    /// `blobs` 中原本就有的一般檔案：路徑 → 變更前的物件 id
    pub before: std::collections::BTreeMap<String, String>,
    /// 其他有變更的路徑：刪除、只改權限、symlink、submodule
    pub others: Vec<String>,
    /// 內容沒有讀的：新增或換過內容的 symlink、submodule，與不是 UTF-8 的路徑 (看不懂的字元換成 `\u{fffd}`)
    pub unread: Vec<String>,
    /// symlink、submodule (內容不在這個 repo) 與不是 UTF-8 的路徑
    pub skipped: u64,
}

/// `git diff --raw --no-abbrev -z` 的輸出：`:<舊 mode> <新 mode> <舊 id> <新 id> <狀態>\0<路徑>\0`
fn parse_raw_diff(out: &[u8], max: usize) -> Result<ChangedBlobs, String> {
    let bad = || "git diff: unexpected output".to_string();
    let mut r = ChangedBlobs::default();
    let mut items = out.strip_suffix(b"\0").unwrap_or(out).split(|b| *b == 0);
    if out.is_empty() {
        return Ok(r);
    }
    while let Some(head) = items.next() {
        let path = items.next().ok_or_else(bad)?;
        let head = std::str::from_utf8(head).map_err(|_| bad())?;
        let f: Vec<&str> = head.strip_prefix(':').ok_or_else(bad)?.split(' ').collect();
        let [old_mode, mode, old, id, _] = f[..] else {
            return Err(bad());
        };
        if !valid_sha(id) {
            return Err(bad());
        }
        let shown = String::from_utf8_lossy(path).into_owned();
        let path = std::str::from_utf8(path).map(String::from);
        // 只改權限 (內容沒有變) 與刪除：沒有要掃描的內容
        if old == id || mode == "000000" {
            r.others.extend(path);
            continue;
        }
        match (mode, path) {
            ("100644" | "100755", Ok(p)) => {
                if matches!(old_mode, "100644" | "100755") && valid_sha(old) {
                    r.before.insert(p.clone(), old.to_string());
                }
                r.blobs.push((p, id.to_string()));
            }
            (_, path) => {
                r.skipped += 1;
                r.unread.push(shown);
                r.others.extend(path);
            }
        }
        if r.blobs.len() > max {
            return Err(format!("more than {max} changed files"));
        }
    }
    Ok(r)
}

/// 物件 id 的清單 (一行一個) 寫成 `dir` 裡的暫存檔，當成 git 的 stdin：不必一邊寫 pipe 一邊讀輸出
fn id_list(dir: &Path, ids: &[String]) -> Result<std::fs::File, String> {
    use std::io::{Seek, Write};
    if ids.is_empty() || !ids.iter().all(|i| valid_sha(i)) {
        return Err("invalid object".into());
    }
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(dir.join("uran-ids"))
        .map_err(|e| format!("stage: {e}"))?;
    f.write_all(format!("{}\n", ids.join("\n")).as_bytes())
        .and_then(|()| f.rewind())
        .map_err(|e| format!("stage: {e}"))?;
    Ok(f)
}

/// `git cat-file --batch` 的輸出：每個物件為 `<id> blob <大小>\n<內容>\n`，依要求的順序；有缺少、不是 blob 或多餘的
/// 內容時為 `None`
fn parse_batch(mut out: &[u8], ids: &[String]) -> Option<Vec<Vec<u8>>> {
    let mut blobs = Vec::with_capacity(ids.len());
    for id in ids {
        let end = out.iter().position(|b| *b == b'\n')?;
        let head = std::str::from_utf8(&out[..end]).ok()?;
        let size: usize = head.strip_prefix(id.as_str())?.strip_prefix(" blob ")?.parse().ok()?;
        out = &out[end + 1..];
        let (data, rest) = out.split_at_checked(size)?;
        blobs.push(data.to_vec());
        out = rest.strip_prefix(b"\n")?;
    }
    out.is_empty().then_some(blobs)
}

/// `Authorization: Basic base64("oauth2:<token>")` (GitLab 的 git over HTTPS)。
pub fn auth_header(token: &str) -> String {
    basic_header("oauth2", token)
}

/// `Authorization: Basic` (`<user>:<token>`)
pub fn basic_header(user: &str, token: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let input = format!("{user}:{token}");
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

/// [`valid_branch`] 不接受的分支：附上名稱與可用的字元
pub fn unsupported_branch(b: &str) -> String {
    format!(
        "unsupported branch name {:?}: uran only handles names made of ASCII letters, digits, `-`, `_`, `.` and `/`",
        crate::clean(b, 255, true)
    )
}

/// 專案的預設分支；沒有、或名稱不是 [`valid_branch`] 時錯誤
pub fn default_branch(name: Option<&str>) -> Result<&str, String> {
    match name.filter(|b| !b.is_empty()) {
        Some(b) if valid_branch(b) => Ok(b),
        Some(b) => Err(format!("default branch: {}", unsupported_branch(b))),
        None => Err("project has no default branch".into()),
    }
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

/// `git config -z --get-regexp` 的輸出 (`submodule.<名稱>.<key>\n<值>\0`) 轉成 `(path, url)`：
/// 同一個名稱的 path 與 url 都有才算；名稱以最後一個 `.` 之前為準 (名稱本身可以有 `.`)
pub fn parse_gitmodules(out: &str) -> Vec<(String, String)> {
    let mut paths: std::collections::BTreeMap<&str, &str> = std::collections::BTreeMap::new();
    let mut urls: std::collections::BTreeMap<&str, &str> = std::collections::BTreeMap::new();
    for e in out.split('\0').filter(|e| !e.is_empty()) {
        let Some((key, value)) = e.split_once('\n') else {
            continue;
        };
        let Some(rest) = key.strip_prefix("submodule.") else {
            continue;
        };
        let Some((name, k)) = rest.rsplit_once('.') else {
            continue;
        };
        match k {
            "path" => {
                paths.insert(name, value);
            }
            "url" => {
                urls.insert(name, value);
            }
            _ => {}
        }
    }
    paths
        .into_iter()
        .filter_map(|(n, p)| urls.get(n).map(|u| (p.to_string(), u.to_string())))
        .collect()
}

#[cfg(test)]
mod bounds {
    use super::{Duration, checkout_timeout, default_branch, unsupported_branch};

    /// checkout 用 fetch 剩下的時間，至少 60 秒，合計不超過 core 等待的 600 秒
    #[test]
    fn checkout_gets_the_time_left_after_the_fetch() {
        let s = Duration::from_secs;
        assert_eq!(checkout_timeout(s(0)), s(540));
        assert_eq!(checkout_timeout(s(100)), s(440));
        assert_eq!(checkout_timeout(s(480)), s(60));
        assert_eq!(checkout_timeout(s(539)), s(60));
        assert_eq!(checkout_timeout(s(9999)), s(60));
    }

    #[test]
    fn unsupported_branches_are_named_with_the_rule() {
        assert_eq!(default_branch(Some("main")), Ok("main"));
        let e = default_branch(Some("release/1.0+hotfix")).unwrap_err();
        assert!(
            e.contains("\"release/1.0+hotfix\"") && e.contains("ASCII letters"),
            "{e}"
        );
        for none in [None, Some("")] {
            assert_eq!(default_branch(none), Err("project has no default branch".into()));
        }
        assert!(!unsupported_branch("a\u{1b}[31m\nb").contains(['\u{1b}', '\n']));
    }

    #[test]
    fn diff_limit_is_inclusive() {
        assert!(super::check_line_len(0, 10).is_ok());
        assert!(super::check_line_len(10, 10).is_ok());
        assert!(super::check_line_len(11, 10).is_err());
        assert!(super::check_line_len(64 * 1024 * 1024, crate::push::MAX_DIFF_BYTES).is_ok());
        assert!(super::check_line_len(64 * 1024 * 1024 + 1, crate::push::MAX_DIFF_BYTES).is_err());
    }
}

/// `-z` 輸出的路徑，依序、不重複 (merge 對每個 parent 各列一次)；不是 UTF-8 時錯誤。檔案數由 agent 決定，不可逐一比對
fn unique_paths(out: &[u8]) -> Result<Vec<String>, String> {
    let mut seen = std::collections::HashSet::new();
    let mut files = Vec::new();
    for p in out.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        let p = std::str::from_utf8(p).map_err(|_| "a changed path is not valid UTF-8".to_string())?;
        if seen.insert(p) {
            files.push(p.to_string());
        }
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_changed_paths_are_listed_once_in_linear_time() {
        assert_eq!(unique_paths(b"b\0a\0\0b\0c\0").unwrap(), ["b", "a", "c"]);
        assert!(unique_paths(b"a\0\xff\0").is_err());
        let one: String = (0..200_000).map(|i| format!("src/dir/{i:08}.txt\0")).collect();
        let started = std::time::Instant::now();
        assert_eq!(unique_paths(one.repeat(2).as_bytes()).unwrap().len(), 200_000);
        assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
    }

    #[test]
    fn batch_output_must_match_the_request() {
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let ids = [a.clone(), b.clone()];
        let ok = format!("{a} blob 3\nx\ny\n{b} blob 0\n\n");
        assert_eq!(parse_batch(ok.as_bytes(), &ids).unwrap(), [b"x\ny".to_vec(), vec![]]);
        for bad in [
            format!("{a} blob 3\nx\ny\n{b} missing\n"),
            format!("{b} blob 0\n\n{a} blob 0\n\n"),
            format!("{a} tree 0\n\n{b} blob 0\n\n"),
            format!("{a} blob 99\nx\n"),
            format!("{ok}extra"),
            String::new(),
        ] {
            assert!(parse_batch(bad.as_bytes(), &ids).is_none(), "{bad}");
        }
    }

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

    /// submodule 換了 commit：內容不在這個 repo，計入沒有掃描的，不能不見
    #[test]
    fn changed_submodules_are_counted_as_skipped() {
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let raw = format!(
            ":160000 160000 {a} {b} M\0sub\0:100644 100644 {a} {b} M\0x\0:000000 120000 {a} {b} A\0l\0:100644 000000 {a} {b} D\0d\0:100644 100755 {a} {a} M\0m\0"
        );
        let r = super::parse_raw_diff(raw.as_bytes(), 9).unwrap();
        assert_eq!((r.blobs, r.skipped), (vec![("x".to_string(), b)], 2));
        assert_eq!(r.others, ["sub", "l", "d", "m"]);
        assert_eq!(r.unread, ["sub", "l"]);
    }
}

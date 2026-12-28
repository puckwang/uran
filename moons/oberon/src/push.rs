//! `push`：把 agent repo 中的一個分支推到 GitLab (只限 bot 的分支前綴)。
//!
//! agent 的 repo 由 agent 控制 (`.git/config`、hooks、alternates 都可能被改寫)，所以 oberon 從不在那裡執行 git：
//!
//! 1. 在 oberon 私有的暫存目錄 (tmpfs) 建立新的 repo，以 token fetch GitLab 上的預設分支 (與既有的 bot 分支)
//! 2. 以 `file://` 從 agent 的 repo **fetch** 該分支：在 agent repo 執行的只有 `git-upload-pack`，它不執行 hook
//!    (`uploadpack.packObjectsHook` 只讀 protected config)，且我們以 `-c` 傳下的 `core.hooksPath=/dev/null`、
//!    `core.fsmonitor=false` 等 (command scope) 蓋過 repo 的設定；agent repo 有 `commondir`、`http-alternates`、
//!    gitfile (`.git` 是檔案)、任何一層是 symlink，或 alternates 不是唯一一行指向 uran 的唯讀 mirror
//!    (`/mirrors/<id>.git/objects`) 時直接拒絕；收到的物件以 `transfer.fsckObjects` 檢查
//! 3. 在暫存 repo 檢查：不是 force push (既有分支必須是祖先)、commit 數與大小上限、diff、commit 物件、路徑與
//!    分支名稱沒有秘密 (前兩者也看 key 形狀)、
//!    是否改到 CI 設定、有沒有掃不到的 commit (需使用者核准)
//! 4. 以 token 從暫存 repo push (不帶 `+`，GitLab 也會拒絕非 fast-forward)
//!
//! token 只在 fetch／push GitLab 時以環境變數提供給 git (不在參數、不寫入任何 `.git/config`)；
//! 從 agent repo fetch 時不帶 token。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::checkout::{Env, scoped_project};
use crate::config::Init;
use crate::dirfd::Dir;
use crate::git::{self, Revs};
use crate::github_ci;
use crate::host::{Access, Ci, RepoHost};
use crate::valid_agent;

pub const MAX_COMMITS: u64 = 50;
pub const MAX_BYTES: u64 = 50 * 1024 * 1024;
/// 使用者核准後的絕對上限 (超過一般上限或空專案的第一次 push)
pub const MAX_APPROVED_COMMITS: u64 = 5000;
pub const MAX_APPROVED_BYTES: u64 = 500 * 1024 * 1024;
/// git 的空 tree：空專案的第一次 push 以它為比對基準
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
/// 掃描秘密時單一行的上限 (`--text` 展開的二進位檔可能是很長的一行；超過即拒絕：無法掃完的不 push)
pub const MAX_DIFF_BYTES: usize = 64 * 1024 * 1024;
/// 掃描秘密時每段輸出 (最終差異、逐 commit 差異、訊息) 的總量上限：核准的大 push (500 MB、5000 commits)
/// 的差異可能大於物件 (逐 commit 展開)；逐批讀取，不受記憶體限制，超過時拒絕並說明
pub const MAX_SCAN_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// push 的秘密掃描上限
pub const SCAN_LIMITS: git::ScanLimits = git::ScanLimits {
    line: MAX_DIFF_BYTES,
    total: MAX_SCAN_BYTES,
};

/// core 交給 oberon 的秘密指紋 (oberon 不知道秘密本身)：第幾個秘密，與它的一種寫法 (原文、hex、base64、
/// token 的片段；每個秘密的第一筆是原文) 的長度、32-bit rolling hash ([`rolling`]，快速篩選) 與 sha256 (確認)。
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SecretDigest {
    pub secret: usize,
    pub len: usize,
    pub rk: u32,
    pub sha256: String,
}

/// Rabin–Karp 的 rolling hash (mod 2^32，base 257)；core 以相同的定義計算 `rk`。
pub const RK_BASE: u32 = 257;

pub fn rolling(b: &[u8]) -> u32 {
    b.iter()
        .fold(0u32, |h, &x| h.wrapping_mul(RK_BASE).wrapping_add(x as u32))
}

pub struct Request<'a> {
    pub agent: &'a str,
    pub project: u64,
    /// agent 資料夾內的相對路徑 (例：`gitlab/7/mr-3/repo`)
    pub repo: &'a str,
    pub branch: &'a str,
    pub digests: &'a [SecretDigest],
    /// 改到 CI 設定也 push (使用者已核准)
    pub allow_ci: bool,
    /// 超過一般上限、或空專案的第一次 push (使用者已核准；仍有絕對上限)
    pub allow_large: bool,
    /// 核准時看到的 commit：不同即拒絕 (核准後 agent 又改了分支)
    pub expect_head: Option<&'a str>,
    /// 不是 fast-forward 也 push (core 依 `gitlab.force_push` 允許或使用者已核准)；分支仍須符合
    /// `force_push_branches`
    pub allow_force: bool,
    /// 核准 force push 時 GitLab 上的分支：現在不同即拒絕 (之後有人 push，核准時沒看到要覆蓋的 commit)
    pub expect_replaces: Option<&'a str>,
    /// 推到別人的分支 (別人開的 MR 的來源分支、或不是 uran 建立的既有分支；使用者已核准或設定為允許；
    /// 仍須 fast-forward)
    pub allow_foreign: bool,
    /// 推到公開的 repo (使用者已核准或設定為允許；只有 GitHub 會要求)
    pub allow_public: bool,
    /// uran 建立的分支最後一次由 uran 推上的 commit (core 的紀錄)：GitLab 上的分支現在就是這個 commit 時，
    /// 不在分支前綴內也算 bot 的分支 (之後有人推過、或刪掉後別人建立同名分支，都算別人的)
    pub own_head: Option<&'a str>,
    /// 每次 push 都要使用者核准 (`gitlab.approval.push = "ask"`)；核准後的呼叫為 false
    pub confirm: bool,
    /// key 形狀只通知 (`gitlab.push_key_shapes = "notify"`)：只有已設定的秘密擋下，key 形狀照常 push，
    /// 結果帶 `shape_hits` 讓 core 通知管理者並寫稽核
    pub notify_shapes: bool,
    /// 內容含已設定的秘密時 (`gitlab.push_secrets`)
    pub secrets: OnSecret,
    /// 使用者看過命中位置後核准的清單 ([`secrets_id`]；只在 [`OnSecret::Ask`] 有作用)；現在的命中不同時要重新核准
    pub allow_secrets: Option<&'a str>,
    /// 掃不到的 commit 也 push：使用者核准時的清單 ([`unscannable_id`])；現在的清單不同時要重新核准
    pub allow_unscannable: Option<&'a str>,
    /// CI 檔以 merge base 比對 (`gitlab.push_ci_merge_base` 有這個專案；見 [`ci_changes`])
    pub ci_merge_base: bool,
    /// merge 進來、已在 GitLab 上的內容不掃 (`gitlab.push_merge_own_only` 有這個專案；見 [`Plan`])
    pub merge_own_only: bool,
    /// 自動靜態掃描 ([`crate::sinks`])；核准後的呼叫 (`expect_head`) 不再掃
    pub static_scan: bool,
    /// 取出改到的 lockfile，交給 cressida 檢查
    pub lockfiles: bool,
    /// 改到 lockfile 時先不 push，回報需要核准 (`packages`)：core 看過檢查結果才決定
    pub hold_lockfiles: bool,
}

/// push 的內容含已設定的秘密時的處理 (`gitlab.push_secrets`)。分支名稱含秘密一律擋下 (改名即可)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OnSecret {
    /// 擋下 (core 沒有給時也是)
    #[default]
    Block,
    /// 不推；使用者看過位置後可以核准這一次 (`allow_secrets`)
    Ask,
    /// 照常 push，結果帶 `pushed_secrets` 讓 core 通知管理者並寫稽核
    Notify,
}

/// 相對路徑：每段為英數與 `._-`，不可為空、`.`、`..`，不以 `.` 開頭 (避免 `.git` 等)。
pub fn valid_rel(rel: &str) -> bool {
    (1..=512).contains(&rel.len())
        && rel.split('/').all(|p| {
            !p.is_empty()
                && !p.starts_with('.')
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
}

/// `*` 萬用字元比對 (`force_push_branches` 的 pattern)。
pub fn glob(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == b'*')
}

/// `objects/info/alternates` 的內容：恰為一行 `<mirrors>/<project_id>.git/objects` (結尾的換行可有可無)；
/// 回傳專案 id。其他行、相對路徑、`..`、其他位置一律 `None`。
pub fn mirror_alternate(text: &[u8], mirrors: &Path) -> Option<u64> {
    let text = std::str::from_utf8(text).ok()?;
    let line = text.strip_suffix('\n').unwrap_or(text);
    let root = mirrors
        .to_str()
        .filter(|r| mirrors.is_absolute() && !r.ends_with('/'))?;
    let id = line
        .strip_prefix(root)?
        .strip_prefix('/')?
        .strip_suffix(".git/objects")?;
    let canonical = (1..=20).contains(&id.len()) && !id.starts_with('0') && id.bytes().all(|b| b.is_ascii_digit());
    canonical.then(|| id.parse().ok()).flatten()
}

/// `alternates` 指向的 mirror：路徑的每一層 (從 `/` 起) 都是目錄、不是 symlink，且 mirror 本身沒有 alternates
/// (git 會遞迴讀取)。
pub fn mirror_objects_ok(mirrors: &Path, id: u64) -> Result<(), String> {
    let mirror = mirrors.join(format!("{id}.git"));
    let objects = mirror.join("objects");
    for p in objects.ancestors().filter(|p| p.parent().is_some()) {
        if !crate::mirror::plain_dir(p) {
            return Err("objects/info/alternates must point to an existing mirror (no symlinks)".into());
        }
    }
    crate::mirror::self_contained(&mirror)
}

/// agent 的 repo：每一層都是目錄 (不是 symlink)，`.git` 是目錄 (不是 gitfile)，沒有 `commondir`、`http-alternates`；
/// `objects/info/alternates` 只能是 [`mirror_alternate`] 的一行，指向 push 的專案 (`project`) 自己的 mirror
/// (與 checkout 的 `existing_repo` 一致)，且是 [`mirror_objects_ok`] 的 mirror。
pub fn agent_repo(root: &Path, mirrors: &Path, project: u64, agent: &str, rel: &str) -> Result<PathBuf, String> {
    if !valid_agent(agent) || !valid_rel(rel) {
        return Err("invalid repository path".into());
    }
    let mut dir = root.join(agent);
    let check = |p: &Path| match std::fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_dir() => Ok(()),
        Ok(_) => Err(format!("{} is not a directory (or is a symlink)", p.display())),
        Err(_) => Err(format!("{} does not exist", p.display())),
    };
    check(&dir)?;
    for part in rel.split('/') {
        dir.push(part);
        check(&dir)?;
    }
    let gitdir = dir.join(".git");
    check(&gitdir).map_err(|_| "the repository must have a .git directory (not a gitfile or symlink)".to_string())?;
    check(&gitdir.join("objects"))?;
    for bad in ["objects/info/http-alternates", "commondir"] {
        if std::fs::symlink_metadata(gitdir.join(bad)).is_ok() {
            return Err(format!(".git/{bad} is not allowed"));
        }
    }
    let info = gitdir.join("objects/info");
    match std::fs::symlink_metadata(&info) {
        Ok(m) if m.file_type().is_dir() => {}
        Ok(_) => return Err(".git/objects/info must be a directory".into()),
        Err(_) => return Ok(dir),
    }
    let alternates = info.join("alternates");
    match std::fs::symlink_metadata(&alternates) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Ok(m) if m.file_type().is_file() && m.len() <= 4096 => {
            let text = std::fs::read(&alternates).map_err(|e| format!(".git/objects/info/alternates: {e}"))?;
            let id = mirror_alternate(&text, mirrors)
                .ok_or(".git/objects/info/alternates must be the single line of a uran mirror")?;
            if id != project {
                return Err(format!(
                    ".git/objects/info/alternates points to the mirror of project {id}, not project {project}"
                ));
            }
            mirror_objects_ok(mirrors, id)?;
        }
        _ => return Err(".git/objects/info/alternates is not allowed".into()),
    }
    Ok(dir)
}

/// push 後把 agent repo 的 `refs/remotes/origin/<branch>` 設為推上去的 commit (WebUI 不再顯示未推送，
/// agent 可以 `origin/<branch>` 比對之後的修改)。agent 的 repo 由 agent 控制：從 `root` 起逐層以 fd 開啟
/// ([`Dir`]：任何一層是 symlink 即失敗)，`.git`、`.git/refs` 必須已是目錄；只寫一個 ref 檔 (40 個 hex 加換行)，
/// 以 `<branch>.lock` 寫好再改名 (git 正在更新同一個 ref 時失敗)。不在 agent repo 執行 git
pub fn set_remote_ref(root: &Path, agent: &str, rel: &str, branch: &str, head: &str) -> Result<(), String> {
    if !valid_agent(agent) || !valid_rel(rel) || !git::valid_branch(branch) || !git::valid_sha(head) {
        return Err("invalid remote ref".into());
    }
    let missing = || "the repository is missing".to_string();
    let mut dir = Dir::open(root)?;
    for part in std::iter::once(agent).chain(rel.split('/')).chain([".git", "refs"]) {
        dir = dir.sub(part)?.ok_or_else(missing)?;
    }
    let mut parts: Vec<&str> = ["remotes", "origin"].into_iter().chain(branch.split('/')).collect();
    let name = parts.pop().ok_or("invalid remote ref")?;
    for part in parts {
        dir = dir.sub_or_create(part)?;
    }
    dir.replace(name, format!("{head}\n").as_bytes())
}

/// push 成功 (或 GitLab 已是這個 commit) 後的同步：mirror 的 `refs/heads/<branch>` 從 GitLab fetch
/// (agent 的 `git fetch origin` 拿得到剛推的分支；mirror 不存在時不建立)，與 agent repo 的 `origin/<branch>`
/// ([`set_remote_ref`])。只是同步，失敗只記 log，不影響 push 的結果
/// push 後同步 mirror 的時間上限
const SYNC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

async fn sync_after_push(env: &Env<'_>, url: &str, header: &str, req: &Request<'_>, head: &str) {
    let mirrors = env.mirrors;
    if std::fs::symlink_metadata(mirrors.path(req.project)).is_ok() {
        // push 已完成：同步最多等 [`SYNC_TIMEOUT`] (mirror 被 checkout 佔用時不拖到 core 的逾時；下次 fetch 時補上)
        let sync = async {
            let _guard = mirrors.lock(req.project).await;
            let refspec = format!("+refs/heads/{0}:refs/heads/{0}", req.branch);
            match mirrors.ensure(env.git, req.project).await {
                Ok(m) => env.git.fetch_mirror(&m, url, header, &[refspec]).await,
                Err(e) => Err(e),
            }
        };
        let res = tokio::time::timeout(SYNC_TIMEOUT, sync)
            .await
            .unwrap_or_else(|_| Err("timed out".into()));
        if let Err(e) = res {
            eprintln!("oberon: push: mirror {} not updated: {e}", req.project);
        }
    }
    if let Err(e) = set_remote_ref(env.root, req.agent, req.repo, req.branch, head) {
        eprintln!("oberon: push: origin/{} of the agent repo not updated: {e}", req.branch);
    }
}

/// 判斷 CI 設定用的資訊
#[derive(Default)]
pub struct CiRules {
    /// 專案自訂的 CI 設定檔 (`ci_config_path`，同一個 repo 內的路徑)
    pub config_path: Option<String>,
    /// 根 CI 設定 (新或舊版本) 以 `local:` 引用的檔案
    pub local_includes: Vec<String>,
    /// 根 CI 設定有 `include`：引用的形式很多 (字串、清單、萬用字元)，任何 YAML 檔都視為 CI 設定 (fail closed)
    pub has_include: bool,
}

/// 改到 GitLab CI 的設定：`.gitlab-ci.yml`、`*.gitlab-ci.yml`、`*.gitlab-ci.yaml`、`.gitlab/` 底下、自訂的設定檔、`local:` 引用的檔案；
/// 根設定有 `include` 時，任何 `.yml`／`.yaml`。
pub fn touches_ci(files: &[String], rules: &CiRules) -> Vec<String> {
    files
        .iter()
        .filter(|f| {
            let name = f.rsplit('/').next().unwrap_or(f);
            let yaml = name.ends_with(".yml") || name.ends_with(".yaml");
            *f == ".gitlab-ci.yml"
                || name.ends_with(".gitlab-ci.yml")
                || name.ends_with(".gitlab-ci.yaml")
                || f.starts_with(".gitlab/")
                || rules.config_path.as_deref() == Some(f.as_str())
                || rules.local_includes.iter().any(|l| l == *f)
                || (rules.has_include && yaml)
        })
        .cloned()
        .collect()
}

/// `ci_files` 中的 CI 設定本身：根設定 (`root`，自訂的設定檔或 `.gitlab-ci.yml`) 排第一，其次是 `.gitlab-ci.yml`
/// 與 `local:` 引用的檔案。core 把它們排在核准摘要的最前面 (agent 可用大量其他檔案把它們擠到後面)。
pub fn primary_ci(ci_files: &[String], root: &str, rules: &CiRules) -> Vec<String> {
    let mut out: Vec<String> = ci_files.iter().filter(|f| *f == root).take(1).cloned().collect();
    for f in ci_files {
        if (f == ".gitlab-ci.yml" || rules.local_includes.contains(f)) && !out.contains(f) {
            out.push(f.clone());
        }
    }
    out
}

/// 專案自訂的 CI 設定檔，只取同一個 repo 內的路徑 (`file@group/project` 等外部引用不在這次的 push 內)。
pub fn config_path(p: Option<&str>) -> Option<String> {
    let p = p?.trim().trim_start_matches('/');
    (!p.is_empty() && !p.contains(['@', ':'])).then(|| p.to_string())
}

/// `.gitlab-ci.yml` 中 `local:` 引用的路徑 (粗略：只認 `local: path` 一行的寫法)。
pub fn local_includes(ci: &str) -> Vec<String> {
    ci.lines()
        .filter_map(|l| {
            let v = l.trim().trim_start_matches("- ").trim().strip_prefix("local:")?;
            let v = v.trim().trim_matches(['"', '\'']).trim_start_matches('/');
            (!v.is_empty()).then(|| v.to_string())
        })
        .collect()
}

pub(crate) fn sha_hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// key 的前綴與其後至少幾個 key 字元；讀取的遮蔽 ([`crate::redact`]) 也用這一份
pub(crate) const KEY_SHAPES: [(&str, usize); 8] = [
    ("sk-ant-", 20),
    ("glpat-", 20),
    ("ghp_", 30),
    ("gho_", 30),
    ("ghu_", 30),
    ("ghs_", 30),
    ("github_pat_", 22),
    ("xoxb-", 20),
];

/// 常見 token 與私鑰的形狀 (不需知道秘密本身)：命中時回傳形狀的前綴 (給 agent 與管理者看的類別)。
fn key_shape(t: &str) -> Option<&'static str> {
    let run = |s: &str, ok: fn(u8) -> bool| s.bytes().take_while(|b| ok(*b)).count();
    let key = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
    if t.contains("PRIVATE KEY-----") {
        return Some("PRIVATE KEY");
    }
    KEY_SHAPES
        .iter()
        .find(|(p, n)| t.match_indices(p).any(|(i, _)| run(&t[i + p.len()..], key) >= *n))
        .map(|(p, _)| *p)
        .or_else(|| {
            t.match_indices("AKIA")
                .any(|(i, _)| {
                    t[i + 4..]
                        .bytes()
                        .take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                        .count()
                        >= 16
                })
                .then_some("AKIA")
        })
}

/// diff (`-U0`) 新增的行是否含秘密或 key 形狀 (整段文字；逐批讀取時用 [`LeakScanner`])。
pub fn leaks(diff: &str, digests: &[SecretDigest]) -> bool {
    let mut s = LeakScanner::new(digests.to_vec(), false);
    s.feed(diff.as_bytes());
    git::Scan::found(&s)
}

/// 掃描的結果：(擋下的, 不直接擋下的)
type Parts = (Vec<Hit>, Vec<Hit>);

/// 一次 push 最多回報的命中數 (每段掃描合計)：夠 agent 修正，也不讓回覆過大
pub const MAX_HITS: usize = 20;

/// 收集命中的上限：逐個 parent 比對 merge commit 時的一個 parent，與不直接擋下的已設定秘密 (合計，超過即擋下)
const MAX_RAW_HITS: usize = 10_000;

/// 掃描到的一處秘密或 key 形狀。不含內容本身：agent 只看到位置與類別，
/// `digest` (core 交付的第幾個秘密) 由 core 換成秘密的名稱，只給管理者看 (不回給 agent)。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct Hit {
    /// `diff` (最終差異)、`commit` (某個 commit 的差異)、`message` (commit 訊息與 header，含作者、committer)、
    /// `branch` (分支名稱)
    pub section: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// 新版本的路徑 (git 的寫法，特殊字元以引號跳脫)；秘密在路徑本身時為 [`SECRET_PATH`]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// 新版本的行號
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    /// `secret` (core 給的秘密) 或 key 形狀的前綴 (`glpat-`、`PRIVATE KEY` 等)
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digest: Option<usize>,
    /// `commit` 是 merge commit：內容可能來自併入的分支，不是 agent 改的
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub merge: bool,
}

/// 秘密在路徑本身：不回報路徑 (core 對含秘密的路徑也以這個文字代替)
const SECRET_PATH: &str = "(a path that contains a secret)";

/// 逐行掃描秘密與 key 形狀，可分批餵入 (每批是完整的行；批次之間保留 hunk 的狀態)。
///
/// - 只看 hunk (`@@`) 之內以 `+` 開頭的行：檔頭的 `+++ b/path` 在 hunk 之外，內容是 `++x` 的新增行仍會檢查
/// - 秘密：每一行每個長度相符的位置先比 rolling hash，相同時再比 sha256 (不切 token，秘密含 `:`、`=` 也找得到)
/// - `all_added`：每一行都當作新增行 (commit 訊息、作者)；`\0<sha>` 開頭的行標示接下來是哪個 commit (仍會掃描)
/// - 位置：`commit <sha>` (逐 commit 的差異)、`+++ b/<path>`、hunk 的新版本起始行號
/// - 收集到 [`MAX_HITS`] 處 (或 [`LeakScanner::with_max`]) 時停止
/// - [`LeakScanner::notify_shapes`]：key 形狀另外收集 (最多 [`MAX_HITS`] 處，不停止、不算找到)
/// - [`LeakScanner::soft_secrets`]：已設定的秘密另外收集 (最多 [`MAX_RAW_HITS`] 處，不停止、不算找到)，一行有多個時每個都報
/// - [`LeakScanner::paths`]：改掃 [`git::Git::scan_new_paths`] 的路徑，只比對已設定的秘密 (檔名常是以 `-` 連接的
///   長字串，key 形狀會誤擋)
#[derive(Debug)]
pub struct LeakScanner {
    digests: Vec<SecretDigest>,
    lengths: Vec<usize>,
    /// (長度, rolling hash) → `digests` 的索引
    index: HashMap<(usize, u32), Vec<usize>>,
    in_hunk: bool,
    all_added: bool,
    /// `Some`：掃路徑；`true` 為下一個項目是 commit
    paths: Option<bool>,
    commit: Option<String>,
    file: Option<String>,
    next_line: u64,
    max: usize,
    hits: Vec<Hit>,
    /// key 形狀、已設定的秘密不直接擋下：收集在 `soft`
    soft_shapes: bool,
    soft_secrets: bool,
    soft: Vec<Hit>,
    /// `soft` 中 key 形狀、已設定的秘密各幾處
    soft_count: [usize; 2],
}

impl LeakScanner {
    pub fn new(digests: Vec<SecretDigest>, all_added: bool) -> Self {
        let mut lengths: Vec<usize> = digests.iter().map(|d| d.len).filter(|l| *l >= 8).collect();
        lengths.sort_unstable();
        lengths.dedup();
        let mut index: HashMap<_, Vec<usize>> = HashMap::new();
        for (i, d) in digests.iter().enumerate() {
            index.entry((d.len, d.rk)).or_default().push(i);
        }
        Self {
            digests,
            lengths,
            index,
            in_hunk: false,
            all_added,
            paths: None,
            commit: None,
            file: None,
            next_line: 0,
            max: MAX_HITS,
            hits: Vec::new(),
            soft_shapes: false,
            soft_secrets: false,
            soft: Vec::new(),
            soft_count: [0; 2],
        }
    }

    /// 掃 [`git::Git::scan_new_paths`] 的輸出
    pub fn paths(mut self) -> Self {
        self.paths = Some(false);
        self
    }

    /// key 形狀只通知 (不擋下)：另外收集，不算找到
    pub fn notify_shapes(mut self, on: bool) -> Self {
        self.soft_shapes = on;
        self
    }

    /// 已設定的秘密不直接擋下 (由 [`run`] 依 [`OnSecret`] 決定)：另外收集，不算找到
    pub fn soft_secrets(mut self, on: bool) -> Self {
        self.soft_secrets = on;
        self
    }

    /// (擋下的, 不直接擋下的：有 `digest` 的是已設定的秘密，其他是 key 形狀)
    pub fn into_parts(self) -> (Vec<Hit>, Vec<Hit>) {
        (self.hits, self.soft)
    }

    /// 記下一處：key 形狀與已設定的秘密各有上限，互不排擠
    fn add(&mut self, hit: Hit) {
        let secret = hit.digest.is_some();
        if !(if secret { self.soft_secrets } else { self.soft_shapes }) {
            self.hits.push(hit);
            return;
        }
        let max = if secret { MAX_RAW_HITS } else { self.max.max(MAX_HITS) };
        let count = &mut self.soft_count[usize::from(secret)];
        if *count < max {
            *count += 1;
            self.soft.push(hit);
        }
    }

    /// 收集到上限，不必再讀 (已設定的秘密多到 [`MAX_RAW_HITS`] 時一律擋下)
    fn full(&self) -> bool {
        self.hits.len() >= self.max || self.soft_count[1] >= MAX_RAW_HITS
    }

    /// 最多收集 `max` 處 (至少 1)
    pub fn with_max(mut self, max: usize) -> Self {
        self.max = max.max(1);
        self
    }

    pub fn hits(&self) -> &[Hit] {
        &self.hits
    }

    pub fn into_hits(self) -> Vec<Hit> {
        self.hits
    }

    /// 一批完整的行 (最後一行可以沒有換行)：收集到上限時回傳 `true` (不必再讀)
    pub fn feed(&mut self, chunk: &[u8]) -> bool {
        if self.paths.is_some() {
            return chunk.strip_suffix(b"\0").unwrap_or(chunk).split(|b| *b == 0).any(|p| {
                self.path(p);
                self.full()
            });
        }
        for line in String::from_utf8_lossy(chunk).split('\n') {
            self.line(line);
            if self.full() {
                return true;
            }
        }
        false
    }

    /// 一個項目：空的 (之後是 commit)、`<sha>` 或路徑。秘密整個在上層目錄時不算：
    /// 新的目錄自己是一個項目，已在 GitLab 上的目錄不是新的洩漏
    fn path(&mut self, p: &[u8]) {
        let sha = std::str::from_utf8(p).ok().filter(|s| git::valid_sha(s));
        match (self.paths, sha) {
            _ if p.is_empty() => self.paths = Some(true),
            (Some(true), Some(sha)) => {
                self.commit = Some(sha.to_string());
                self.paths = Some(false);
            }
            _ => {
                let parent = p.iter().rposition(|b| *b == b'/').unwrap_or(0);
                for i in self.secrets_in(p, parent) {
                    self.add(Hit {
                        section: "commit",
                        commit: self.commit.clone(),
                        file: Some(SECRET_PATH.into()),
                        line: None,
                        kind: "secret",
                        digest: Some(i),
                        merge: false,
                    });
                }
            }
        }
    }

    fn line(&mut self, line: &str) {
        let (added, line_no) = if self.all_added {
            if let Some(sha) = line.strip_prefix('\0').filter(|s| git::valid_sha(s)) {
                self.commit = Some(sha.to_string());
            }
            (line, None)
        } else {
            if let Some(sha) = line.strip_prefix("commit ").filter(|s| git::valid_sha(s)) {
                self.commit = Some(sha.to_string());
                self.file = None;
                self.in_hunk = false;
                return;
            }
            if line.starts_with("diff --git ") {
                self.in_hunk = false;
                self.file = None;
                return;
            }
            if !self.in_hunk
                && let Some(path) = line.strip_prefix("+++ ")
            {
                self.file = new_path(path);
                return;
            }
            if line.starts_with("@@") {
                self.in_hunk = true;
                self.next_line = hunk_start(line).unwrap_or(0);
                return;
            }
            match line.strip_prefix('+').filter(|_| self.in_hunk) {
                Some(a) => {
                    let n = self.next_line;
                    self.next_line += 1;
                    (a, (n > 0).then_some(n))
                }
                None => return,
            }
        };
        let mut found: Vec<(&'static str, Option<usize>)> = self
            .secrets_in(added.as_bytes(), 0)
            .into_iter()
            .map(|i| ("secret", Some(i)))
            .collect();
        // 已設定的秘密優先 (管理者要知道是哪一個，才能換掉)。它不直接擋下時 key 形狀另外算：核准或放行秘密不會連帶放行 key 形狀
        if (found.is_empty() || self.soft_secrets)
            && let Some(shape) = key_shape(added)
        {
            found.push((shape, None));
        }
        if found.is_empty() {
            return;
        }
        let section = if self.all_added {
            "message"
        } else if self.commit.is_some() {
            "commit"
        } else {
            "diff"
        };
        for (kind, digest) in found {
            self.add(Hit {
                section,
                commit: self.commit.clone(),
                file: if self.all_added { None } else { self.file.clone() },
                line: line_no,
                kind,
                digest,
                merge: false,
            });
        }
    }

    /// 這一行含的是第幾個秘密 (不重複；直接擋下時找到第一個就停)；整個在前 `skip` bytes 之內的不算
    fn secrets_in(&self, text: &[u8], skip: usize) -> Vec<usize> {
        let mut found = Vec::new();
        for &len in &self.lengths {
            let b = &text[(skip + 1).saturating_sub(len).min(text.len())..];
            if b.len() < len {
                continue;
            }
            let pow = (1..len).fold(1u32, |p, _| p.wrapping_mul(RK_BASE));
            let mut h = rolling(&b[..len]);
            for start in 0..=b.len() - len {
                if start > 0 {
                    h = h
                        .wrapping_sub((b[start - 1] as u32).wrapping_mul(pow))
                        .wrapping_mul(RK_BASE)
                        .wrapping_add(b[start + len - 1] as u32);
                }
                let w = &b[start..start + len];
                let Some(same) = self.index.get(&(len, h)) else {
                    continue;
                };
                let sha = sha_hex(w);
                if let Some(i) = same.iter().find(|i| self.digests[**i].sha256 == sha)
                    && !found.contains(&self.digests[*i].secret)
                {
                    found.push(self.digests[*i].secret);
                    if !self.soft_secrets {
                        return found;
                    }
                }
            }
        }
        found
    }
}

/// 之後一段掃描的結果 (前面已有的同一處不重複：commit 訊息掃原始與轉換後的文字) 加進 `hits` 與 `soft` (不直接擋下的：key 形狀合計最多 MAX_HITS 處，已設定的秘密最多 MAX_RAW_HITS 處)。
/// 已有命中時，這段失敗 (超過上限、逾時) 不算錯誤：仍以秘密擋下回報 (管理者要知道)；沒掃完，所以不直接擋下的秘密也改為擋下。
/// 只有只通知的 key 形狀時失敗照樣是錯誤 (沒掃完的不 push)
fn add_hits(r: Result<LeakScanner, String>, hits: &mut Vec<Hit>, soft: &mut Vec<Hit>) -> Result<(), String> {
    add_parts(r.map(LeakScanner::into_parts), hits, soft)
}

/// 同 [`add_hits`]：(擋下的, 不直接擋下的)
fn add_parts(r: Result<Parts, String>, hits: &mut Vec<Hit>, soft: &mut Vec<Hit>) -> Result<(), String> {
    match r {
        Ok((mut h, new)) => {
            h.retain(|x| !hits.contains(x));
            hits.extend(h);
            let new: Vec<Hit> = {
                let old: std::collections::HashSet<&Hit> = soft.iter().collect();
                new.into_iter().filter(|x| !old.contains(x)).collect()
            };
            let secrets = soft.iter().filter(|h| h.digest.is_some()).count();
            let (mut secret_room, mut shape_room) = (
                MAX_RAW_HITS.saturating_sub(secrets),
                MAX_HITS.saturating_sub(soft.len() - secrets),
            );
            soft.extend(new.into_iter().filter(|h| {
                let room = if h.digest.is_some() {
                    &mut secret_room
                } else {
                    &mut shape_room
                };
                let fits = *room > 0;
                *room = room.saturating_sub(1);
                fits
            }));
        }
        Err(e) => {
            hits.extend(soft.extract_if(.., |h| h.digest.is_some()));
            if hits.is_empty() {
                return Err(e);
            }
        }
    }
    Ok(())
}

/// 已設定的秘密命中的識別 (核准綁定它)：每處的位置與秘密的指紋。之後多了秘密、位置不同時都不一樣
fn secrets_id(hits: &[Hit], digests: &[SecretDigest]) -> String {
    let mut h = Sha256::new();
    for x in hits {
        let digest = x
            .digest
            .and_then(|i| digests.iter().find(|d| d.secret == i))
            .map(|d| d.sha256.as_str());
        h.update(json!([x.section, x.commit, x.file, x.line, digest]).to_string());
        h.update("\n");
    }
    h.finalize().iter().map(|x| format!("{x:02x}")).collect()
}

/// 回報的命中 (最多 [`MAX_HITS`] 處，依原本的順序)：每個秘密至少一處，管理者才知道有哪些
fn shown_hits(hits: &[Hit]) -> Vec<&Hit> {
    let mut seen = std::collections::HashSet::new();
    let (first, rest): (Vec<usize>, Vec<usize>) = (0..hits.len()).partition(|i| seen.insert(hits[*i].digest));
    let mut pick: Vec<usize> = first.into_iter().chain(rest).take(MAX_HITS).collect();
    pick.sort_unstable();
    pick.into_iter().map(|i| &hits[i]).collect()
}

/// `+++ ` 之後的新版本路徑：`b/x` 或加引號的 `"b/x"` (保留 git 的跳脫)；`/dev/null` 為 `None`
fn new_path(p: &str) -> Option<String> {
    let p = p.strip_suffix('\t').unwrap_or(p);
    if let Some(q) = p.strip_prefix("\"b/") {
        return Some(format!("\"{q}"));
    }
    p.strip_prefix("b/").map(String::from)
}

/// `@@ -a[,b] +c[,d] @@` 的 `c`
fn hunk_start(line: &str) -> Option<u64> {
    let plus = line.split(' ').find_map(|w| w.strip_prefix('+'))?;
    plus.split(',').next()?.parse().ok()
}

impl git::Scan for LeakScanner {
    fn feed(&mut self, chunk: &[u8]) -> bool {
        LeakScanner::feed(self, chunk)
    }

    fn found(&self) -> bool {
        !self.hits.is_empty()
    }

    fn separator(&self) -> u8 {
        if self.paths.is_some() { 0 } else { b'\n' }
    }
}

/// 分支名稱：合法的 ref、不是預設分支 (預設分支一律拒絕)。受保護分支另外查 (既有的受保護分支不推)。
pub fn branch_allowed(branch: &str, default: &str) -> Result<(), String> {
    if !git::valid_branch(branch) {
        return Err(git::unsupported_branch(branch));
    }
    if branch == default {
        return Err("cannot push to the default branch".into());
    }
    Ok(())
}

/// 分支在 bot 的前綴內 (前綴之後至少一個字元；大小寫須相同)
pub fn prefixed(cfg: &Init, branch: &str) -> bool {
    std::iter::once(&cfg.branch_prefix)
        .chain(&cfg.extra_branch_prefixes)
        .any(|p| branch.starts_with(p.as_str()) && branch.len() > p.len())
}

/// 是不是別人的分支 (要核准或依設定)：別人開的 MR 的來源分支；或已存在、不在 bot 前綴內、GitLab 上的 commit 也不是
/// uran 最後推上的 (`own_head`)。新分支與 bot 的分支不是。`existing`：GitLab 上分支現在的 commit (不存在為 `None`)
pub fn foreign_branch(
    cfg: &Init,
    branch: &str,
    existing: Option<&str>,
    own_head: Option<&str>,
    other_mr: bool,
) -> bool {
    let own = existing.is_some_and(|e| own_head.is_some_and(|o| o.eq_ignore_ascii_case(e)));
    other_mr || (existing.is_some() && !own && !prefixed(cfg, branch))
}

/// 分支的開啟中 MR 有不是 bot 開的：回傳 (MR iid, 作者)。來源分支明確在別的專案 (fork) 的略過：
/// 那是另一個 repo 的同名分支，和這個專案的分支無關 (既有分支是誰的仍由 [`foreign_branch`] 判斷)；
/// 判斷不出來源專案時拒絕
fn foreign_mr(
    host: &str,
    cfg: &Init,
    mrs: &[crate::gitlab::MrRef],
    project: u64,
) -> Result<Option<(u64, String)>, String> {
    let mut found = None;
    for mr in mrs {
        if mr.author.username.eq_ignore_ascii_case(&cfg.bot_username) || mr.from_elsewhere(project) {
            continue;
        }
        if mr.source_project_id != project {
            return Err(format!(
                "{host} does not say which project MR !{} comes from (its fork may be deleted); refusing to push to a branch of the same name",
                mr.iid
            ));
        }
        if !crate::config::valid_login(&mr.author.username) {
            return Err(format!("MR !{} has an invalid author", mr.iid));
        }
        found.get_or_insert((mr.iid, mr.author.username.clone()));
    }
    Ok(found)
}

pub async fn run<H: RepoHost>(gl: &H, cfg: &Init, env: &Env<'_>, req: &Request<'_>) -> Result<Value, String> {
    let (git, root, stage, mirrors) = (env.git, env.root, env.stage, env.mirrors.root());
    let project = scoped_project(gl, cfg, req.project).await?;
    let default = git::default_branch(project.default_branch.as_deref())?.to_string();
    // 預設分支一律不推；新分支與 bot 的分支直接推；別人的分支 (別人開的 MR 的來源分支、不是 uran 建立的既有分支)
    // 要核准或依 `gitlab.push_foreign` (core 決定 allow_foreign)；只限同一個專案的分支 (不推 fork)
    branch_allowed(req.branch, &default)?;
    let other_mr = foreign_mr(
        H::NAME,
        cfg,
        &gl.open_mrs_from(req.project, req.branch).await?,
        req.project,
    )?;
    // 已存在且受保護的分支一律不推 (bot 有 Maintainer 權限時 GitLab 可能放行，包含 force push)；
    // 新分支符合受保護的 pattern 時由 GitLab 依權限判斷
    let state = gl.branch_state(req.project, req.branch).await?;
    if state.as_ref().is_some_and(|(_, protected)| *protected) {
        return Err(format!("branch {} is protected", req.branch));
    }
    let foreign = foreign_branch(
        cfg,
        req.branch,
        state.as_ref().map(|(h, _)| h.as_str()),
        req.own_head,
        other_mr.is_some(),
    );
    // 空專案 (預設分支還不存在)：第一次 push 的分支會成為預設分支，需要使用者核准
    let empty = gl.branch_tip(req.project, &default).await?.is_none();
    let src = agent_repo(root, mirrors, req.project, req.agent, req.repo)?;
    let ci_config = config_path(project.ci_config_path.as_deref());
    let existing = state.map(|(sha, _)| sha);
    let work = stage.join(format!(
        "push-{}-{}-{}",
        req.agent,
        req.project,
        git::short_hash(req.branch)
    ));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| format!("stage: {e}"))?;
    let res = async {
        let header = gl.git_header(req.project, Access::Fetch).await?;
        // GitHub 的 JWT 只有 9 分鐘，掃描可能更久：先換好寫入的 token (保留到請求結束)，檢查都通過後才使用。
        // 已知要等核准時不換
        if !req.confirm && (req.allow_public || !project.public) {
            gl.git_header(req.project, Access::Push).await?;
        }
        git.init(&work).await?;
        borrow_mirror(&work, env.mirrors, req.project)?;
        let mut refs = Vec::new();
        if !empty {
            refs.push(format!("+refs/heads/{default}:refs/remotes/origin/default"));
        }
        if existing.is_some() {
            refs.push(format!("+refs/heads/{}:refs/remotes/origin/branch", req.branch));
        }
        if !refs.is_empty() {
            git.fetch(&work, &project.http_url_to_repo, Some(&header), &refs)
                .await
                .map_err(too_large)?;
        }
        let url = format!("file://{}", src.display());
        git.fetch_local(&work, &url, &format!("+refs/heads/{}:refs/agent/head", req.branch))
            .await?;
        // 檢查與 fetch 之間 agent 可能把路徑換成 symlink 或加入 alternates：fetch 之後再檢查一次
        if agent_repo(root, mirrors, req.project, req.agent, req.repo)? != src {
            return Err("the repository changed during the push; retry".into());
        }
        let head = git.rev_parse(&work, "refs/agent/head").await?;
        if let Some(expect) = req.expect_head
            && expect != head
        {
            return Err(format!(
                "the branch changed after approval (now {head}); push again to request a new approval"
            ));
        }
        // GitLab 上的分支已是這個 commit (例如上次的 push 在 agent 收到結果前已完成)：不推送，回報已是最新。
        // 別人開的 MR 的分支要先有核准 (否則 agent 可把本地分支設成遠端的 commit，不經核准就留下 push 紀錄)
        // 每次 push 都要核准時也一樣：沒有東西要推，不需核准
        if existing.as_deref() == Some(head.as_str()) {
            if foreign && !req.allow_foreign {
                return Err(format!("nothing to push: the branch on {} is already at this commit", H::NAME));
            }
            sync_after_push(env, &project.http_url_to_repo, &header, req, &head).await;
            return Ok(json!({"branch": req.branch, "head": head, "commits": 0, "new_branch": false,
                "ci_files": [], "forced": false, "up_to_date": true, "foreign": foreign}));
        }
        // force push：既有分支不是祖先。只限 force_push_branches；比對與掃描的基準改為預設分支
        let mut forced: Option<String> = None;
        let base = if existing.is_some() {
            if git.is_ancestor(&work, "refs/remotes/origin/branch", &head).await? {
                "refs/remotes/origin/branch"
            } else {
                // 別人的分支只能 fast-forward (不覆蓋別人的 commit)
                if foreign {
                    return Err("not a fast-forward of someone else's branch (force push is not allowed there)".into());
                }
                if !cfg.force_push_branches.iter().any(|p| glob(p, req.branch)) {
                    return Err(
                        "not a fast-forward of the existing branch (force push is not allowed for this branch)".into(),
                    );
                }
                let old = git.rev_parse(&work, "refs/remotes/origin/branch").await?;
                if let Some(expect) = req.expect_replaces
                    && expect != old
                {
                    return Err(format!(
                        "the branch on {} changed after approval (now {old}); push again to request a new approval",
                        H::NAME
                    ));
                }
                forced = Some(old);
                if empty {
                    EMPTY_TREE
                } else {
                    "refs/remotes/origin/default"
                }
            }
        } else if empty {
            EMPTY_TREE
        } else {
            "refs/remotes/origin/default"
        };
        // 空專案：所有 commit 都是新的
        let range = if base == EMPTY_TREE {
            head.clone()
        } else {
            format!("{base}..{head}")
        };
        let commits = git.count(&work, &range).await?;
        let bytes = git.disk_usage(&work, &range).await?;
        let large = check_size(commits, bytes, req.allow_large)?;
        let ci = ci_changes(git, &work, base, &head, req.ci_merge_base && !empty).await?;
        // 要掃描的 commit：預設是 `range` 的全部
        let plan = if req.merge_own_only && base != EMPTY_TREE {
            let fetch = Some((project.http_url_to_repo.as_str(), header.as_str()));
            Plan::own_only(git, &work, &range, fetch).await?
        } else {
            Plan::all(git.rev_list(&work, &range, MAX_APPROVED_COMMITS).await?)
        };
        check_lfs(git, &work, base, &plan).await?;
        let revs = || [head.as_str(), base].into_iter().chain(ci.merge_base.as_deref());
        let (ci_files, ci_primary) = match H::CI {
            Ci::GitLab => {
                // 根 CI 設定 (新舊兩個版本)：引用的檔案、是否有 include
                let root_ci = ci_config.clone().unwrap_or_else(|| ".gitlab-ci.yml".into());
                let mut rules = CiRules {
                    config_path: ci_config.clone(),
                    ..Default::default()
                };
                for rev in revs() {
                    let text = git.show(&work, &format!("{rev}:{root_ci}")).await.unwrap_or_default();
                    rules.has_include |= text.contains("include");
                    rules.local_includes.extend(local_includes(&text));
                }
                let files = touches_ci(&ci.files, &rules);
                let primary = primary_ci(&files, &root_ci, &rules);
                (files, primary)
            }
            Ci::GitHub => {
                let mut refs = github_ci::Refs::default();
                for rev in revs().filter(|r| *r != EMPTY_TREE) {
                    refs.merge(github_ci::refs(git, &work, rev).await?);
                }
                let files = github_ci::touches(&ci.files, &refs);
                let primary = github_ci::primary(&files);
                (files, primary)
            }
        };
        let access = if H::CI == Ci::GitHub && ci_files.iter().any(|f| github_ci::is_workflow(f)) {
            Access::PushWorkflows
        } else {
            Access::Push
        };
        // 同上：核准過才換改 workflow 的 token
        if access == Access::PushWorkflows && req.allow_ci {
            gl.git_header(req.project, access).await?;
        }
        // 最終的差異，加上逐 commit 的差異、物件 (header 與訊息) 與新增的路徑：中間 commit 加入又刪除的秘密也會留在推上去的歷史
        // 逐批讀取掃描 (不整段放進記憶體)：大的 push 核准後也掃得完；單行或總量超過上限時拒絕 (無法掃完的不 push)
        // 每段都掃 (合計最多 MAX_HITS 處)：agent 一次看到所有要改的位置
        // key 形狀只通知 (`notify_shapes`)、已設定的秘密不直接擋下 (`secrets`)：另外收集在 `soft`，掃完再決定
        let scanner = |all_added, have: usize| {
            LeakScanner::new(req.digests.to_vec(), all_added)
                .with_max(MAX_HITS.saturating_sub(have))
                .notify_shapes(req.notify_shapes)
                .soft_secrets(req.secrets != OnSecret::Block)
        };
        let (mut hits, mut soft) = (Vec::new(), Vec::new());
        // GitLab 上還沒有的分支名稱 (只比對已設定的秘密，同路徑)
        if existing.is_none()
            && let Some(&i) = scanner(true, 0).secrets_in(req.branch.as_bytes(), 0).first()
        {
            hits.push(Hit {
                section: "branch",
                commit: None,
                file: None,
                line: None,
                kind: "secret",
                digest: Some(i),
                merge: false,
            });
        }
        // 略過 merge 進來的內容時不掃最終差異 (它含那些內容)：自己的每個 commit 都有掃，最終的每一行都由其中一個帶入
        if !plan.skips {
            let r = git.scan_diff(&work, base, &head, scanner(false, hits.len()), SCAN_LIMITS).await;
            add_hits(r, &mut hits, &mut soft)?;
        }
        if hits.len() < MAX_HITS {
            let first_parent = Revs::List(&plan.first_parent);
            let r = git.scan_log_patches(&work, first_parent, scanner(false, hits.len()), SCAN_LIMITS).await;
            add_hits(r, &mut hits, &mut soft)?;
        }
        for m in &plan.merges {
            if hits.len() < MAX_HITS {
                let r = scan_merge(git, &work, m, || scanner(false, 0).with_max(MAX_RAW_HITS)).await;
                let r = r.map(|(mut h, sh)| {
                    h.truncate(MAX_HITS - hits.len());
                    (h, sh)
                });
                add_parts(r, &mut hits, &mut soft)?;
            }
        }
        let mut unscannable = Vec::new();
        if hits.len() < MAX_HITS {
            let r = git.scan_commits(&work, &plan.commits, scanner(true, hits.len()), SCAN_LIMITS).await;
            let r = r.map(|(s, bad)| {
                unscannable = bad;
                s
            });
            add_hits(r, &mut hits, &mut soft)?;
        }
        if hits.len() < MAX_HITS {
            let first_parent = Revs::List(&plan.first_parent);
            let r = git.scan_new_paths(&work, first_parent, scanner(false, hits.len()).paths(), SCAN_LIMITS).await;
            add_hits(r, &mut hits, &mut soft)?;
        }
        for m in &plan.merges {
            if hits.len() < MAX_HITS {
                let r = scan_merge_paths(git, &work, m, scanner(false, hits.len()).paths()).await;
                add_hits(r, &mut hits, &mut soft)?;
            }
        }
        if hits.len() < MAX_HITS {
            let commits = Revs::List(&plan.commits);
            let r = git.scan_messages(&work, commits, scanner(true, hits.len()), SCAN_LIMITS).await;
            add_hits(r, &mut hits, &mut soft)?;
        }
        let (secrets, shapes): (Vec<Hit>, Vec<Hit>) = soft.into_iter().partition(|h| h.digest.is_some());
        if !hits.is_empty() || secrets.len() >= MAX_RAW_HITS {
            // 不 push。回成需要核准 (reasons 為 secret)：不認得 `secret_hits` 的 core 也不會當成已推送 (fail closed)。
            // 不直接擋下的秘密也列出 (不給 `secret_id`：不能核准)
            hits.extend(secrets);
            let shown = marked_hits(git, &work, &hits, &plan.merges).await;
            return Ok(json!({"needs_approval": true, "reasons": ["secret"], "secret_hits": shown, "head": head}));
        }
        // 只是線索：失敗時回報原因，不影響 push
        let (mut static_scan, mut lockfiles) = (None, None);
        if (req.static_scan || req.lockfiles) && req.expect_head.is_none() {
            // 新分支與預設分支比時，預設分支之後的修改不算
            let from = match git.merge_base(&work, base, &head).await {
                Ok(Some(m)) if base != EMPTY_TREE => m,
                _ => base.to_string(),
            };
            if req.static_scan {
                // 不放在 `work` (git repo) 裡面：寫出的 `.gitignore` 會生效
                let name = work.file_name().unwrap_or_default().to_string_lossy();
                let tmp = work.with_file_name(format!("{name}-scan"));
                static_scan = Some(crate::sinks::scan(git, env.tools, &work, &from, &head, &tmp).await);
            }
            if req.lockfiles {
                lockfiles = crate::lockfiles::collect(git, &work, env.stage, &from, &head).await;
            }
        }
        // 需要使用者核准的原因：改到 CI 設定、空專案的第一次 push、超過一般上限、有掃不到的 commit
        let mut reasons = Vec::new();
        if !ci_files.is_empty() && !req.allow_ci {
            reasons.push("ci");
        }
        if empty && !req.allow_large {
            reasons.push("initial");
        }
        if large {
            reasons.push("large");
        }
        if forced.is_some() && !req.allow_force {
            reasons.push("force");
        }
        if foreign && !req.allow_foreign {
            reasons.push("foreign");
        }
        // 沒有命中但不能確定掃得完整：核准綁定這份清單 (與 head)
        let scan_id = (!unscannable.is_empty()).then(|| unscannable_id(&unscannable));
        if scan_id.is_some() && req.allow_unscannable != scan_id.as_deref() {
            reasons.push("unscannable");
        }
        // 全部掃完，只有已設定的秘密：核准綁定這些命中 (與 head)
        let secrets_id = (!secrets.is_empty()).then(|| secrets_id(&secrets, req.digests));
        let ask_secrets =
            secrets_id.is_some() && req.secrets != OnSecret::Notify && req.allow_secrets != secrets_id.as_deref();
        if ask_secrets {
            reasons.push("secret");
        }
        if project.public && !req.allow_public {
            reasons.push("public");
        }
        if req.confirm {
            reasons.push("ask");
        }
        if req.hold_lockfiles && lockfiles.is_some() {
            reasons.push("packages");
        }
        let ci_base = json!({"kind": ci.kind, "commit": ci.commit});
        if !reasons.is_empty() {
            let mut out =
                json!({"needs_approval": true, "reasons": reasons, "head": head, "commits": commits,
                "bytes": bytes, "ci_files": ci_files, "ci_primary": ci_primary, "replaces": forced,
                "new_branch": existing.is_none(), "ci_base": ci_base,
                "foreign_mr": other_mr.as_ref().map(|(iid, _)| iid), "foreign_author": other_mr.as_ref().map(|(_, a)| a)});
            if let Some(id) = scan_id {
                let list: Vec<Value> = unscannable
                    .iter()
                    .take(MAX_UNSCANNABLE_LISTED)
                    .map(|(c, why)| json!({"commit": c, "why": why}))
                    .collect();
                out["unscannable"] = json!({"id": id, "count": unscannable.len(), "commits": list});
            }
            if ask_secrets {
                out["secret_hits"] = json!(marked_hits(git, &work, &secrets, &plan.merges).await);
                out["secret_count"] = json!(secrets.len());
                out["secret_id"] = json!(secrets_id);
            }
            if let Some(s) = static_scan {
                out["static_scan"] = s;
            }
            if let Some(l) = lockfiles {
                out["lockfiles"] = l;
            }
            return Ok(out);
        }
        let write = gl.git_header(req.project, access).await?;
        // force：只覆蓋剛才 fetch 到的那個 commit (--force-with-lease；期間有人 push 時遠端拒絕)
        git.push(
            &work,
            &project.http_url_to_repo,
            &write,
            &format!("{head}:refs/heads/{}", req.branch),
            forced.as_deref(),
        )
        .await?;
        sync_after_push(env, &project.http_url_to_repo, &header, req, &head).await;
        let mut out = json!({"branch": req.branch, "head": head, "commits": commits, "new_branch": existing.is_none(),
            "ci_files": ci_files, "ci_base": ci_base, "forced": forced.is_some(), "foreign": foreign});
        // 只通知的 key 形狀：已 push，core 通知管理者並寫稽核
        if !shapes.is_empty() {
            out["shape_hits"] = json!(marked_hits(git, &work, &shapes, &plan.merges).await);
        }
        // 核准過或只通知的已設定秘密：已 push，core 寫稽核 (只通知時另外通知管理者)
        if !secrets.is_empty() {
            out["pushed_secrets"] = json!(marked_hits(git, &work, &secrets, &plan.merges).await);
            out["secret_count"] = json!(secrets.len());
        }
        if let Some(s) = static_scan {
            out["static_scan"] = s;
        }
        if let Some(l) = lockfiles {
            out["lockfiles"] = l;
        }
        Ok(out)
    }
    .await;
    let _ = std::fs::remove_dir_all(&work);
    res
}

/// CI 檔的比對結果 ([`ci_changes`])
struct CiChanges {
    files: Vec<String>,
    /// 比對的基準：`branch` (GitLab 上的這個分支)、`default` (預設分支)、`merge_base`、
    /// `branch_and_merge_base` (與分支不同，且與 merge base 不同或分支自己改過)、`empty` (空專案)
    kind: &'static str,
    /// 基準的 commit (`branch_and_merge_base` 為 merge base；空專案為 `None`)
    commit: Option<String>,
    merge_base: Option<String>,
}

/// 這次 push 變更的檔案 (判斷是否改到 CI)。預設與 `base` (GitLab 上的這個分支；新分支與 force push 為預設分支) 比對。
///
/// `use_merge_base`：與預設分支的 merge base 比對，預設分支上別人之後的修改不算。merge base 以剛從 GitLab fetch 的
/// 預設分支計算。既有的分支仍與它自己比對，只有這次才併入預設分支時 (merge base 還不在這個分支上)，才扣除與 merge base
/// 相同的檔案：分支本來就有那個 merge base 時，把檔案改回舊版是 agent 的修改。這個分支自己改過的檔案 (與它和預設分支
/// 原本的 merge base 不同) 也不扣除：併入時換成預設分支的版本會還原分支上的修改。沒有共同祖先、或不只一個 merge base
/// (含原本的) 時照預設的規則
async fn ci_changes(
    git: &git::Git,
    work: &Path,
    base: &str,
    head: &str,
    use_merge_base: bool,
) -> Result<CiChanges, String> {
    const DEFAULT: &str = "refs/remotes/origin/default";
    let files = git.changed_files(work, base, head).await?;
    let merge_base = if use_merge_base {
        git.merge_base(work, DEFAULT, head).await?
    } else {
        None
    };
    if let Some(m) = merge_base {
        if base == DEFAULT {
            return Ok(CiChanges {
                files: git.changed_files(work, &m, head).await?,
                kind: "merge_base",
                commit: Some(m.clone()),
                merge_base: Some(m),
            });
        }
        if !git.is_ancestor(work, &m, base).await?
            && let Some(old) = git.merge_base(work, DEFAULT, base).await?
        {
            let mut since: std::collections::HashSet<String> =
                git.changed_files(work, &m, head).await?.into_iter().collect();
            since.extend(git.changed_files(work, &old, base).await?);
            return Ok(CiChanges {
                files: files.into_iter().filter(|f| since.contains(f)).collect(),
                kind: "branch_and_merge_base",
                commit: Some(m.clone()),
                merge_base: Some(m),
            });
        }
    }
    let (kind, commit) = match base {
        EMPTY_TREE => ("empty", None),
        DEFAULT => ("default", Some(git.rev_parse(work, base).await?)),
        _ => ("branch", Some(git.rev_parse(work, base).await?)),
    };
    Ok(CiChanges {
        files,
        kind,
        commit,
        merge_base: None,
    })
}

/// 核准與回報掃不到的 commit 時列出的上限 (總數另外回報)
const MAX_UNSCANNABLE_LISTED: usize = 50;

/// 掃不到的 commit 清單的識別 (核准綁定它)：每個 commit 與原因
fn unscannable_id(list: &[(String, &'static str)]) -> String {
    let text: String = list.iter().map(|(c, why)| format!("{c} {why}\n")).collect();
    sha_hex(text.as_bytes())
}

/// 扣除 merge 進來的內容後才掃的 merge commit
struct Merge {
    commit: String,
    parents: Vec<String>,
    /// `parents` 之中已在 GitLab 上的
    on_gitlab: Vec<String>,
}

/// 要掃描的 commit (秘密、LFS)
struct Plan {
    /// commit 物件、訊息與 LFS：全部
    commits: Vec<String>,
    /// 差異與路徑以第一個 parent 為準的 (`merges` 以外的)
    first_parent: Vec<String>,
    merges: Vec<Merge>,
    /// 有略過的內容 (已在 GitLab 上的 commit，或 `merges`)
    skips: bool,
}

impl Plan {
    fn all(commits: Vec<String>) -> Self {
        Self {
            first_parent: commits.clone(),
            commits,
            merges: Vec::new(),
            skips: false,
        }
    }

    /// `gitlab.push_merge_own_only`：不掃 merge 進來、已在 GitLab 上的 commit (從剛 fetch 的 ref 走得到)；
    /// merge commit 只掃與每個 parent 都不同的內容，前提是第一個 parent 以外的都已在 GitLab 上。併入的有任何一個是
    /// agent 自己的 commit (含 octopus) 時照預設整個掃。agent 自己的 commit、不是 merge 進來的 commit 一律在 `commits` 裡。
    ///
    /// 不漏掉內容：沒掃的行與某個 parent 相同，那個 parent 不是已在 GitLab 上，就是也在 `commits` 裡。
    /// `fetch`：併入還認不出來的 commit 時，另外 fetch GitLab 的所有分支 (可能是預設分支以外的分支)；失敗時當作不在 GitLab 上
    async fn own_only(git: &git::Git, work: &Path, range: &str, fetch: Option<(&str, &str)>) -> Result<Self, String> {
        type Ids = std::collections::HashSet<String>;
        const KNOWN: [&str; 2] = ["refs/remotes/origin/default", "--glob=refs/remotes/gitlab/*"];
        let all = git.new_commits(work, range, &[], MAX_APPROVED_COMMITS).await?;
        // 不在 GitLab 上的 commit (其他的 parent 都從 GitLab 的 ref 走得到)
        let new = async || -> Result<Ids, String> {
            let new = git.new_commits(work, range, &KNOWN, MAX_APPROVED_COMMITS).await?;
            Ok(new.into_iter().map(|(c, _)| c).collect())
        };
        let merged_new = |new: &Ids, parents: &[String]| parents.iter().skip(1).any(|p| new.contains(p));
        let mut ids = new().await?;
        if all.iter().any(|(_, p)| merged_new(&ids, p))
            && let Some((url, header)) = fetch
        {
            let branches = ["+refs/heads/*:refs/remotes/gitlab/*".to_string()];
            match git.fetch(work, url, Some(header), &branches).await {
                Ok(()) => ids = new().await?,
                Err(e) => eprintln!("oberon: push: other branches not fetched, scanning merges in full: {e}"),
            }
        }
        let merged_in: std::collections::BTreeSet<&str> = all
            .iter()
            .flat_map(|(_, p)| p.iter().skip(1))
            .filter(|p| !ids.contains(*p))
            .map(String::as_str)
            .collect();
        let merged_in: Vec<&str> = merged_in.into_iter().collect();
        let own = git.new_commits(work, range, &merged_in, MAX_APPROVED_COMMITS).await?;
        let skipped = own.len() < all.len();
        let mut plan = Self::all(Vec::new());
        for (commit, parents) in own {
            if parents.len() < 2 || merged_new(&ids, &parents) {
                plan.first_parent.push(commit.clone());
            } else {
                plan.merges.push(Merge {
                    commit: commit.clone(),
                    on_gitlab: parents.iter().filter(|p| !ids.contains(*p)).cloned().collect(),
                    parents,
                });
            }
            plan.commits.push(commit);
        }
        plan.skips = skipped || !plan.merges.is_empty();
        Ok(plan)
    }
}

/// merge commit 中與每個 parent 都不同的行的命中：對每個 parent 各掃一次差異，取都有的行 (新版本的檔案與行號)。
/// 不用 git 的 combined diff：它略過二進位檔。命中多到收集不完的 parent 不拿來扣除 (寧可多擋)
async fn scan_merge(
    git: &git::Git,
    work: &Path,
    m: &Merge,
    scanner: impl Fn() -> LeakScanner,
) -> Result<Parts, String> {
    let mut kept: Option<Parts> = None;
    let mut incomplete: Option<Parts> = None;
    // 併入的 parent 先：差異通常只有 agent 的修改，沒有命中就不必再比
    for p in m.parents.iter().rev() {
        let (hits, shapes) = git
            .scan_diff(work, p, &m.commit, scanner(), SCAN_LIMITS)
            .await?
            .into_parts();
        if hits.len() >= MAX_RAW_HITS || shapes.len() >= MAX_RAW_HITS {
            incomplete.get_or_insert((hits, shapes));
            continue;
        }
        kept = Some(match kept {
            None => (hits, shapes),
            Some((h, s)) => (in_both(h, &hits), in_both(s, &shapes)),
        });
        if kept.as_ref().is_some_and(|(h, s)| h.is_empty() && s.is_empty()) {
            break;
        }
    }
    let (mut hits, mut shapes) = kept.or(incomplete).unwrap_or_default();
    for h in hits.iter_mut().chain(&mut shapes) {
        h.section = "commit";
        h.commit = Some(m.commit.clone());
    }
    Ok((hits, shapes))
}

fn in_both(a: Vec<Hit>, b: &[Hit]) -> Vec<Hit> {
    let b: std::collections::HashSet<&Hit> = b.iter().collect();
    a.into_iter().filter(|h| b.contains(h)).collect()
}

/// merge commit 中每個 parent 都沒有的路徑 (`scanner` 為 [`LeakScanner::paths`])
async fn scan_merge_paths(
    git: &git::Git,
    work: &Path,
    m: &Merge,
    mut scanner: LeakScanner,
) -> Result<LeakScanner, String> {
    let mut paths: Option<std::collections::HashSet<Vec<u8>>> = None;
    for p in m.parents.iter().rev() {
        let added = git.paths_added_since(work, p, &m.commit).await?;
        paths = Some(match paths {
            None => added.into_iter().collect(),
            Some(old) => added.into_iter().filter(|p| old.contains(p)).collect(),
        });
    }
    let mut paths: Vec<Vec<u8>> = paths.unwrap_or_default().into_iter().collect();
    paths.sort_unstable();
    // 同 `git log -z --name-only` 的格式：空的項目、commit、路徑
    let mut text = format!("\0{}\0", m.commit).into_bytes();
    for p in paths {
        text.extend(p);
        text.push(0);
    }
    scanner.feed(&text);
    Ok(scanner)
}

/// `commit` 中與每個 `versions` 都不同的檔案
async fn files_new_to(
    git: &git::Git,
    work: &Path,
    versions: impl Iterator<Item = &str>,
    commit: &str,
) -> Result<Vec<String>, String> {
    let mut files: Option<Vec<String>> = None;
    for v in versions {
        let changed = git.files_since(work, v, commit).await?;
        files = Some(match files {
            None => changed,
            Some(old) => {
                let changed: std::collections::HashSet<String> = changed.into_iter().collect();
                old.into_iter().filter(|f| changed.contains(f)).collect()
            }
        });
    }
    Ok(files.unwrap_or_default())
}

/// 私有的 `work` 以 alternates 借用專案的 mirror：fetch 只下載 mirror 沒有的物件，不必每次把整個歷史下載到 tmpfs。
/// 只省下載：基準的 ref 照樣從 GitLab 取得，檢查的範圍不變。mirror 不存在或不是 oberon 的時不借用 (全部下載)
fn borrow_mirror(work: &Path, mirrors: &crate::mirror::Mirrors, project: u64) -> Result<(), String> {
    if mirror_objects_ok(mirrors.root(), project).is_err()
        || crate::mirror::made_by_oberon(&mirrors.path(project)).is_err()
    {
        return Ok(());
    }
    let info = work.join(".git/objects/info");
    std::fs::create_dir_all(&info)
        .and_then(|_| std::fs::write(info.join("alternates"), format!("{}\n", mirrors.alternate(project))))
        .map_err(|e| format!("stage: {e}"))
}

/// 暫存區放不下 GitLab 上的歷史：說明原因與下一步
fn too_large(e: String) -> String {
    if e.contains("No space left on device") {
        return format!(
            "{e}; the history of this project does not fit in oberon's temporary storage (2 GB): \
             run git fetch origin (or clone the project with uran) so that push can reuse the local mirror, then retry"
        );
    }
    e
}

/// 要回報的命中 ([`shown_hits`])，並標出 merge commit。只標這些：每個 commit 要執行一次 git
async fn marked_hits(git: &git::Git, work: &Path, hits: &[Hit], own: &[Merge]) -> Vec<Hit> {
    let mut shown: Vec<Hit> = shown_hits(hits).into_iter().cloned().collect();
    mark_merges(git, work, &mut shown, own).await;
    shown
}

/// 標出位於 merge commit 的命中 (差異以第一個 parent 為準，含併入的分支帶來的內容；`own` 已扣除那些內容，不標)
async fn mark_merges(git: &git::Git, work: &Path, hits: &mut [Hit], own: &[Merge]) {
    let mut known: std::collections::HashMap<String, bool> = own.iter().map(|m| (m.commit.clone(), false)).collect();
    for h in hits.iter_mut().filter(|h| h.section == "commit") {
        let Some(c) = h.commit.clone().filter(|c| git::valid_sha(c)) else {
            continue;
        };
        h.merge = match known.get(&c) {
            Some(m) => *m,
            None => {
                let m = git.is_merge(work, &c).await;
                known.insert(c, m);
                m
            }
        };
    }
}

/// Git LFS 的 pointer 檔 (spec v1) 的大小上限
const MAX_LFS_POINTER: u64 = 1024;
/// push 時檢查的 LFS 檔案數上限 (超過時拒絕：無法檢查完的不 push)
const MAX_LFS_CHECK: usize = 2000;

/// Git LFS 的 pointer 檔 (https://github.com/git-lfs/git-lfs/blob/main/docs/spec.md)：≤ 1024 bytes、UTF-8、
/// 每行 `<key> <value>` 並以換行結尾，第一行 `version https://git-lfs.github.com/spec/v1`，有 `oid sha256:<64 hex>`
/// 與 `size <數字>`。空檔也算 (LFS 不為空檔建立物件)
pub fn is_lfs_pointer(b: &[u8]) -> bool {
    if b.is_empty() {
        return true;
    }
    if b.len() as u64 > MAX_LFS_POINTER || b.last() != Some(&b'\n') {
        return false;
    }
    let Ok(text) = std::str::from_utf8(b) else {
        return false;
    };
    let mut lines = text[..text.len() - 1].split('\n');
    if lines.next() != Some("version https://git-lfs.github.com/spec/v1") {
        return false;
    }
    let (mut oid, mut size) = (false, false);
    let mut prev = "";
    for line in lines {
        let Some((key, value)) = line.split_once(' ') else {
            return false;
        };
        // version 之後的 key 依字母順序、不重複；只有 oid、size 與擴充欄位 (`ext-<n>-<名稱>`)
        let key_ok = key > prev
            && (matches!(key, "oid" | "size")
                || key.strip_prefix("ext-").is_some_and(|k| {
                    !k.is_empty()
                        && k.bytes()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                }));
        prev = key;
        if !key_ok || value.is_empty() || value.contains(' ') {
            return false;
        }
        match key {
            "oid" => {
                oid = value.strip_prefix("sha256:").is_some_and(|h| {
                    h.len() == 64 && h.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                });
                if !oid {
                    return false;
                }
            }
            "size" => {
                size = value.len() <= 20 && value.bytes().all(|c| c.is_ascii_digit());
                if !size {
                    return false;
                }
            }
            _ => {}
        }
    }
    oid && size
}

/// 推上去的每個 commit 中由 Git LFS 管理 (該 commit 的 `.gitattributes` 有 `filter=lfs`) 的變更檔案都必須是 pointer：
/// oberon 不上傳 LFS 物件，原始內容會直接進 git 歷史 (大檔、GitLab 可能拒絕)；中間 commit 放進原始檔、之後改回 pointer
/// 也一樣留在歷史。不是時錯誤
///
/// `plan.merges` 只看與每個已在 GitLab 上的版本 (merge 進來的 parent 與 `base`) 都不同的檔案：agent 自己加的原始檔在併入
/// 新的 `.gitattributes` 後仍查得到
async fn check_lfs(git: &git::Git, work: &Path, base: &str, plan: &Plan) -> Result<(), String> {
    let mut bad = Vec::new();
    let mut merge = None;
    let mut checked = 0;
    for commit in &plan.commits {
        if !git.uses_lfs(work, commit).await? {
            continue;
        }
        let own_merge = plan.merges.iter().find(|m| m.commit == *commit);
        let files = match own_merge {
            Some(m) => files_new_to(git, work, m.on_gitlab.iter().map(String::as_str).chain([base]), commit).await,
            None => git.commit_files(work, commit).await,
        }
        .map_err(|e| format!("push refused: {e}; it cannot be checked for Git LFS"))?;
        let tracked = git.lfs_paths(work, commit, &files).await?;
        checked += tracked.len();
        if checked > MAX_LFS_CHECK {
            return Err(format!(
                "push refused: more than {MAX_LFS_CHECK} changed files are tracked by Git LFS; too many to check"
            ));
        }
        for f in tracked {
            // 這個 commit 刪除的檔案不在它的版本
            let Some((id, size)) = git.blob_at(work, &format!("{commit}:{f}")).await? else {
                continue;
            };
            if (size > MAX_LFS_POINTER || !is_lfs_pointer(&git.blob(work, &id, MAX_LFS_POINTER).await?))
                && !bad.contains(&f)
            {
                if merge.is_none() && own_merge.is_none() && git.is_merge(work, commit).await {
                    merge = Some((f.clone(), commit.clone()));
                }
                bad.push(f);
            }
        }
    }
    match bad.first() {
        None => Ok(()),
        Some(first) => Err(format!(
            "push refused: {} file(s) tracked by Git LFS (filter=lfs in .gitattributes) are not LFS pointers in some commit, for example {}; \
             uran does not upload LFS objects: restore the pointer files (for example with git checkout <base> -- <path>) and rewrite the commits that changed them{}",
            bad.len(),
            crate::clean(first, 255, true),
            merge.map_or(String::new(), |(f, c)| format!(
                ". {} is in merge commit {}: if it came from the merged branch, rebase onto that branch instead of merging it, or ask the user (gitlab.push_merge_own_only)",
                crate::clean(&f, 255, true),
                &c[..12]
            ))
        )),
    }
}

/// commit 數與新物件的大小：超過絕對上限 ([`MAX_APPROVED_COMMITS`]、[`MAX_APPROVED_BYTES`]) 為錯誤；
/// 超過一般上限 ([`MAX_COMMITS`]、[`MAX_BYTES`]，含) 而未核准時回傳 `true` (需要核准)。
fn check_size(commits: u64, bytes: u64, approved: bool) -> Result<bool, String> {
    if commits == 0 {
        return Err("nothing to push".into());
    }
    if commits > MAX_APPROVED_COMMITS {
        return Err(format!("{commits} commits (at most {MAX_APPROVED_COMMITS})"));
    }
    if bytes > MAX_APPROVED_BYTES {
        return Err(format!("{bytes} bytes of new objects (at most {MAX_APPROVED_BYTES})"));
    }
    Ok(!approved && (commits > MAX_COMMITS || bytes > MAX_BYTES))
}

#[cfg(test)]
mod bounds {
    use super::*;

    #[test]
    fn commit_and_size_limits_are_exact() {
        assert!(check_size(0, 0, true).unwrap_err().contains("nothing"));
        // 一般上限 (含)：不需核准；多 1 需要核准 (核准後放行)
        assert_eq!(check_size(1, 0, false), Ok(false));
        assert_eq!(
            check_size(50, 52_428_800, false),
            Ok(false),
            "exactly 50 commits and 50 MiB"
        );
        assert_eq!(check_size(51, 0, false), Ok(true));
        assert_eq!(check_size(1, 52_428_801, false), Ok(true));
        assert_eq!(check_size(51, 52_428_801, true), Ok(false));
        // 絕對上限 (含)：核准也不行
        assert_eq!(check_size(5000, 524_288_000, true), Ok(false));
        assert!(check_size(5001, 0, true).is_err());
        assert!(check_size(1, 524_288_001, true).is_err());
        assert!(check_size(u64::MAX, u64::MAX, true).is_err());
        assert_eq!((MAX_COMMITS, MAX_BYTES, MAX_DIFF_BYTES), (50, 52_428_800, 67_108_864));
        assert_eq!(MAX_SCAN_BYTES, 4_294_967_296);
        assert_eq!((MAX_APPROVED_COMMITS, MAX_APPROVED_BYTES), (5000, 524_288_000));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::tests::sample;

    #[test]
    fn branches() {
        let cfg = sample();
        // 合法的新分支都可以 (不限前綴)；預設分支、不合法的 ref 拒絕
        for ok in ["uran/fix-1", "fix", "release/1", "Uran/x", "feature/a-b"] {
            assert!(branch_allowed(ok, "main").is_ok(), "{ok}");
        }
        for bad in [
            "main",
            "uran/../x",
            "uran/-x",
            "-x",
            "a..b",
            "a b",
            "a~1",
            "a^",
            "a:b",
            "refs/heads/x/../main",
            "x.lock",
            "@",
            "",
        ] {
            assert!(branch_allowed(bad, "main").is_err(), "{bad}");
        }
        assert!(branch_allowed("uran/x", "uran/x").is_err(), "default branch");
        assert!(
            branch_allowed("Main", "main").is_ok(),
            "a different branch (case-sensitive)"
        );
        // 前綴：符合任一組；前綴本身、相似的前綴、大小寫不同都不算
        let mut cfg2 = sample();
        cfg2.extra_branch_prefixes = vec!["fix/".into(), "bot-".into()];
        for ok in ["uran/a", "fix/a", "bot-1"] {
            assert!(prefixed(&cfg2, ok), "{ok}");
        }
        for bad in ["fix/", "bot-", "fixx/a", "Fix/a", "bot/1", "fi/x", "uran/", "Uran/a"] {
            assert!(!prefixed(&cfg2, bad), "{bad}");
        }
        // 別人的分支：別人開的 MR；或已存在、不在前綴、GitLab 上的 commit 不是 uran 最後推上的
        let (h1, h2) = ("a".repeat(40), "b".repeat(40));
        let (h1, h2) = (h1.as_str(), h2.as_str());
        assert!(!foreign_branch(&cfg, "feature/a", None, None, false), "new branch");
        assert!(
            !foreign_branch(&cfg, "feature/a", None, Some(h1), false),
            "new branch (old record)"
        );
        assert!(!foreign_branch(&cfg, "uran/a", Some(h1), None, false), "bot prefix");
        assert!(
            !foreign_branch(&cfg, "feature/a", Some(h1), Some(h1), false),
            "created by uran, unchanged"
        );
        assert!(
            !foreign_branch(&cfg, "feature/a", Some(h1), Some(&h1.to_uppercase()), false),
            "same commit in another case"
        );
        assert!(
            foreign_branch(&cfg, "feature/a", Some(h2), Some(h1), false),
            "someone pushed after uran, or recreated the branch with the same name"
        );
        assert!(
            foreign_branch(&cfg, "feature/a", Some(h1), None, false),
            "someone else's branch"
        );
        assert!(
            foreign_branch(&cfg, "Uran/a", Some(h1), None, false),
            "prefix case differs"
        );
        assert!(
            foreign_branch(&cfg, "uran/a", Some(h1), Some(h1), true),
            "someone else's MR, even on a bot branch"
        );
        assert!(
            foreign_branch(&cfg, "feature/a", None, None, true),
            "an open MR of someone else"
        );
        assert!(glob("*", "x") && glob("a*c", "abbc") && !glob("a*c", "abd"));
    }

    /// 別人開的 MR：bot 的 MR (大小寫不同也算) 不算；fork 的 MR 與不合法的作者名稱拒絕
    #[test]
    fn foreign_mrs() {
        use crate::gitlab::{MrRef, User};
        let cfg = sample();
        let bot = cfg.bot_username.clone();
        let mr = |iid: u64, who: &str, src: u64| MrRef {
            iid,
            author: User {
                id: 1,
                username: who.into(),
            },
            source_project_id: src,
            target_branch: String::new(),
            web_url: String::new(),
        };
        assert_eq!(foreign_mr("GitLab", &cfg, &[], 7).unwrap(), None);
        assert_eq!(foreign_mr("GitLab", &cfg, &[mr(1, &bot, 7)], 7).unwrap(), None);
        assert_eq!(
            foreign_mr("GitLab", &cfg, &[mr(1, &bot.to_uppercase(), 7)], 7).unwrap(),
            None
        );
        assert_eq!(
            foreign_mr("GitLab", &cfg, &[mr(1, &bot, 7), mr(3, "alice", 7)], 7).unwrap(),
            Some((3, "alice".to_string()))
        );
        // fork (來源專案不同，或 GitLab 沒給)：同名分支在別的 repo
        // fork 的同名分支與這個專案的分支無關，也不能蓋住同專案的 MR (不論順序)
        assert_eq!(foreign_mr("GitLab", &cfg, &[mr(3, "alice", 9)], 7).unwrap(), None);
        let own = Some((4, "bob".to_string()));
        assert_eq!(
            foreign_mr("GitLab", &cfg, &[mr(3, "alice", 9), mr(4, "bob", 7)], 7).unwrap(),
            own
        );
        assert_eq!(
            foreign_mr("GitLab", &cfg, &[mr(4, "bob", 7), mr(3, "alice", 9)], 7).unwrap(),
            own
        );
        // 判斷不出來源專案：拒絕，也不因其他 fork 的 MR 而放行
        assert!(foreign_mr("GitLab", &cfg, &[mr(3, "alice", 0)], 7).is_err());
        assert!(foreign_mr("GitLab", &cfg, &[mr(5, "alice", 9), mr(3, "alice", 0)], 7).is_err());
        assert!(foreign_mr("GitLab", &cfg, &[mr(3, "al\u{202e}ice", 7)], 7).is_err());
    }

    #[test]
    fn ci_detection() {
        let f = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let none = CiRules::default();
        assert_eq!(
            touches_ci(&f(&["src/a.rs", ".gitlab-ci.yml"]), &none),
            [".gitlab-ci.yml"]
        );
        assert_eq!(touches_ci(&f(&[".gitlab/ci/build.yml"]), &none).len(), 1);
        assert_eq!(touches_ci(&f(&["ci/deploy.gitlab-ci.yml"]), &none).len(), 1);
        assert!(touches_ci(&f(&["ci/x.yml", "src/gitlab.rs", "README.md"]), &none).is_empty());
        let local = CiRules {
            local_includes: f(&["ci/x.yml"]),
            ..Default::default()
        };
        assert_eq!(touches_ci(&f(&["ci/x.yml"]), &local).len(), 1);
        // include 的其他寫法 (字串、萬用字元)：任何 YAML 都算 (fail closed)
        let any = CiRules {
            has_include: true,
            ..Default::default()
        };
        assert_eq!(
            touches_ci(&f(&["ci/build.yml", "k8s/deploy.yaml", "src/a.rs"]), &any).len(),
            2
        );
        // 自訂的設定檔路徑
        let custom = CiRules {
            config_path: config_path(Some("/ci/pipeline.yml")),
            ..Default::default()
        };
        assert_eq!(touches_ci(&f(&["ci/pipeline.yml"]), &custom).len(), 1);
        assert_eq!(config_path(Some("ci.yml@group/other")), None);
        assert_eq!(config_path(Some("https://x/ci.yml")), None);
        assert_eq!(
            local_includes("include:\n  - local: '/ci/x.yml'\n  - local: ci/y.yml\n"),
            ["ci/x.yml", "ci/y.yml"]
        );
    }

    #[test]
    fn primary_ci_comes_first_even_behind_decoys() {
        let f = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // agent 用排序在前的檔名 (`-`、`.gitlab/`) 與大量 `*.gitlab-ci.yml` 把真正的設定擠到後面
        let mut files: Vec<String> = (0..30).map(|i| format!("-{i:02}.gitlab-ci.yml")).collect();
        files.extend(f(&[
            ".gitlab/ci/a.yml",
            "ci/inc.yml",
            ".gitlab-ci.yml",
            "ci/pipeline.yml",
        ]));
        let rules = CiRules {
            config_path: config_path(Some("ci/pipeline.yml")),
            local_includes: f(&["ci/inc.yml", "ci/absent.yml"]),
            has_include: true,
        };
        let ci = touches_ci(&files, &rules);
        assert_eq!(ci.len(), 34);
        // 自訂設定檔排第一；引用的、`.gitlab-ci.yml` 依出現順序；不在這次改動中的引用不列
        assert_eq!(
            primary_ci(&ci, "ci/pipeline.yml", &rules),
            ["ci/pipeline.yml", "ci/inc.yml", ".gitlab-ci.yml"]
        );
        assert_eq!(
            primary_ci(&ci, ".gitlab-ci.yml", &CiRules::default()),
            [".gitlab-ci.yml"]
        );
        assert!(primary_ci(&f(&["-x.gitlab-ci.yml"]), ".gitlab-ci.yml", &CiRules::default()).is_empty());
    }

    #[test]
    fn secrets_in_added_lines() {
        let d = |s: &str| SecretDigest {
            secret: 0,
            len: s.len(),
            rk: rolling(s.as_bytes()),
            sha256: sha_hex(s.as_bytes()),
        };
        let hunk = |body: &str| format!("diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -0,0 +1 @@\n{body}\n");
        // 與 core 相同的定義：獨立驗算 "abc" = ((97·257) + 98)·257 + 99
        assert_eq!(rolling(b"abc"), 6_432_038);
        let secret = "s3cr3t-value-123456";
        let digests = [d(secret), d("svc:Pa55word!x"), d("zzzzzzzzzzzzzzzzzzzz")];
        assert!(leaks(&hunk(&format!("+let token = \"{secret}\";")), &digests));
        assert!(leaks(&hunk(&format!("+KEY={secret}")), &digests));
        assert!(
            leaks(&hunk(&format!("+xx{secret}yy")), &digests),
            "inside a longer token"
        );
        assert!(
            leaks(&hunk("+DSN=svc:Pa55word!x@db"), &digests),
            "secret with separators"
        );
        // 不是文字的檔案：不合法的 byte 換成 U+FFFD 再比對 (core 的 secret_files 以同樣的寫法算指紋)
        let mut raw = hunk("+").into_bytes();
        raw.truncate(raw.len() - 1);
        raw.extend_from_slice(b"\x00\xff\xfekey \x01material 0x\xe9 end\n");
        let sample = d("\0\u{FFFD}\u{FFFD}key \u{1}material 0x\u{FFFD} end");
        assert!(git::Scan::found(&{
            let mut s = LeakScanner::new(vec![sample], false);
            s.feed(&raw);
            s
        }));
        // 內容以 `++` 開頭的新增行 (diff 中為 `+++…`) 仍要檢查
        assert!(leaks(&hunk(&format!("+++ {secret}")), &digests));
        assert!(leaks(&hunk(&format!("+++glpat-{}", "a".repeat(20))), &[]));
        assert!(
            !leaks(&hunk(&format!("-removed {secret}")), &digests),
            "removed lines are fine"
        );
        // hunk 之外的檔頭不算內容
        assert!(!leaks(&format!("diff --git a/x b/x\n+++ b/{secret}\n"), &digests));
        assert!(leaks(&hunk("+-----BEGIN OPENSSH PRIVATE KEY-----"), &[]));
        assert!(leaks(&hunk(&format!("+k = sk-ant-{}", "a".repeat(30))), &[]));
        assert!(leaks(&hunk(&format!("+t = glpat-{}", "a".repeat(20))), &[]));
        assert!(leaks(&hunk("+AKIAABCDEFGHIJKLMNOP"), &[]));
        assert!(!leaks(&hunk("+uses sk-ant- prefix in docs\n+fn ghp_() {}"), &[]));
        // rolling hash 相同但 sha256 不同的不算 (rolling hash 只用來篩選)
        let fake = SecretDigest {
            secret: 0,
            len: 20,
            rk: rolling(b"zzzzzzzzzzzzzzzzzzzz"),
            sha256: "0".repeat(64),
        };
        assert!(!leaks(&hunk("+zzzzzzzzzzzzzzzzzzzz"), &[fake]));
        // 大量內容：每個位置只算 rolling hash
        let big = format!("+{}", "a".repeat(4 * 1024 * 1024));
        let start = std::time::Instant::now();
        assert!(!leaks(&hunk(&big), &digests));
        assert!(start.elapsed() < std::time::Duration::from_secs(20));
    }

    /// key 形狀只通知：key 形狀另外收集、不算找到也不停止 (之後的秘密仍找得到)；已設定的秘密 (含編碼形式、
    /// 同一行也有 key 形狀) 照樣擋下；add_hits 合計上限，只有 key 形狀時掃描失敗仍是錯誤
    #[test]
    fn notify_shapes_still_blocks_configured_secrets() {
        let d = |s: &str| SecretDigest {
            secret: 0,
            len: s.len(),
            rk: rolling(s.as_bytes()),
            sha256: sha_hex(s.as_bytes()),
        };
        let secret = "s3cr3t-value-123456";
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        let digests = vec![d(secret), d(&hex(secret.as_bytes()))];
        let key = format!("glpat-{}", "a".repeat(20));
        let scan = |text: &str, notify: bool| {
            let mut s = LeakScanner::new(digests.clone(), false).notify_shapes(notify);
            s.feed(text.as_bytes());
            let found = git::Scan::found(&s);
            let (h, sh) = s.into_parts();
            (found, h.len(), sh.len())
        };
        let hunk = |body: &str| {
            format!(
                "diff --git a/x b/x\n+++ b/x\n@@ -0,0 +1,{} @@\n{body}",
                body.lines().count()
            )
        };
        // 只有 key 形狀：擋下 (預設) / 只通知
        let shapes = hunk(&format!("+t={key}\n+-----BEGIN RSA PRIVATE KEY-----\n"));
        assert_eq!(scan(&shapes, false), (true, 2, 0));
        assert_eq!(scan(&shapes, true), (false, 0, 2));
        // 超過 MAX_HITS 個 key 形狀之後的秘密仍找得到 (只通知時不因 key 形狀停止)
        let many: String = (0..MAX_HITS + 5).map(|_| format!("+{key}\n")).collect();
        for tail in [
            secret.to_string(),
            hex(secret.as_bytes()),
            format!("{key} {secret}"),
            secret.to_uppercase(),
        ] {
            let (found, h, sh) = scan(&hunk(&format!("{many}+x={tail}\n")), true);
            if tail == secret.to_uppercase() {
                // 大小寫不同不是同一個秘密：只是文字 (也不是 key 形狀)
                assert_eq!((found, h), (false, 0), "{tail}");
            } else {
                assert_eq!((found, h), (true, 1), "{tail}");
            }
            assert_eq!(sh, MAX_HITS, "shape hits are capped");
        }
        // add_hits：合計上限；有擋下的命中時後段失敗不算錯誤，只有 key 形狀時是錯誤
        let (mut hits, mut sh) = (Vec::new(), Vec::new());
        let mut s = LeakScanner::new(digests.clone(), false).notify_shapes(true);
        s.feed(hunk(&many).as_bytes());
        add_hits(Ok(s), &mut hits, &mut sh).unwrap();
        let mut s = LeakScanner::new(digests.clone(), false).notify_shapes(true);
        s.feed(shapes.as_bytes());
        add_hits(Ok(s), &mut hits, &mut sh).unwrap();
        assert_eq!((hits.len(), sh.len()), (0, MAX_HITS));
        assert!(add_hits(Err("too large".into()), &mut hits, &mut sh).is_err());
        hits.push(sh[0].clone());
        assert!(add_hits(Err("too large".into()), &mut hits, &mut sh).is_ok());
    }

    fn numbered<const N: usize>(digests: [SecretDigest; N]) -> Vec<SecretDigest> {
        let number = |(secret, d)| SecretDigest { secret, ..d };
        digests.into_iter().enumerate().map(number).collect()
    }

    /// 同一個秘密的幾種寫法 (原文與片段) 在同一行只算一次
    #[test]
    fn forms_of_one_secret_count_once() {
        let d = |secret: usize, s: &str| SecretDigest {
            secret,
            len: s.len(),
            rk: rolling(s.as_bytes()),
            sha256: sha_hex(s.as_bytes()),
        };
        let digests = vec![
            d(0, "k3v9x0q2m7w1z8r4t6y5"),
            d(1, "other-secret-1"),
            d(0, "k3v9x0q2m7w1z8r4"),
        ];
        let scan = |line: &str| {
            let mut s = LeakScanner::new(digests.clone(), false).soft_secrets(true);
            s.feed(format!("+++ b/x\n@@ -0,0 +1 @@\n+{line}\n").as_bytes());
            s.into_parts().1.iter().map(|h| h.digest).collect::<Vec<_>>()
        };
        assert_eq!(scan("k3v9x0q2m7w1z8r4t6y5"), [Some(0)]);
        assert_eq!(scan("k3v9x0q2m7w1z8r4 other-secret-1"), [Some(1), Some(0)]);
    }

    /// 已設定的秘密不直接擋下：一行的每個秘密都報、key 形狀照樣擋下 (不因同一行的秘密而略過)；沒掃完、超過上限時改回擋下；
    /// 核准的識別隨位置、秘密改變
    #[test]
    fn soft_secrets_are_listed_and_do_not_allow_key_shapes() {
        let d = |s: &str| SecretDigest {
            secret: 0,
            len: s.len(),
            rk: rolling(s.as_bytes()),
            sha256: sha_hex(s.as_bytes()),
        };
        let digests = numbered([d("weak-pass-1"), d("weak-pass-22")]);
        let scan = |line: &str| {
            let mut s = LeakScanner::new(digests.clone(), false).soft_secrets(true);
            s.feed(format!("+++ b/x\n@@ -0,0 +1 @@\n+{line}\n").as_bytes());
            s.into_parts()
        };
        let (h, soft) = scan("a=weak-pass-1 b=weak-pass-22 c=weak-pass-1");
        assert!(h.is_empty());
        assert_eq!(soft.iter().map(|h| h.digest).collect::<Vec<_>>(), [Some(0), Some(1)]);
        let key = format!("glpat-{}", "a".repeat(20));
        let (h, soft) = scan(&format!("a=weak-pass-1 {key}"));
        assert_eq!((h.len(), h[0].kind, soft.len()), (1, "glpat-", 1));
        // 路徑也一樣
        let mut s = LeakScanner::new(digests.clone(), false).soft_secrets(true).paths();
        s.feed(b"d/weak-pass-1.txt\0ok\0");
        let (h, soft) = s.into_parts();
        assert_eq!((h.len(), soft.len()), (0, 1));
        // 之後的一段沒掃完：改為擋下
        let (mut hits, mut kept) = (Vec::new(), Vec::new());
        add_parts(Ok((Vec::new(), soft.clone())), &mut hits, &mut kept).unwrap();
        add_parts(Ok((Vec::new(), soft.clone())), &mut hits, &mut kept).unwrap();
        assert_eq!((hits.len(), kept.len()), (0, 1), "the same place is counted once");
        add_parts(Err("too large".into()), &mut hits, &mut kept).unwrap();
        assert_eq!((hits.len(), kept.len()), (1, 0));
        // 上限：停止讀取
        let mut s = LeakScanner::new(digests.clone(), true).soft_secrets(true);
        assert!(!s.feed("weak-pass-1\n".repeat(MAX_RAW_HITS - 1).as_bytes()));
        assert!(s.feed("weak-pass-1\n".repeat(5).as_bytes()));
        assert_eq!(s.into_parts().1.len(), MAX_RAW_HITS);
        // 識別：同樣的命中相同；行號、秘密不同時不同
        let at = |line, digest| Hit {
            section: "diff",
            commit: None,
            file: Some("x".into()),
            line: Some(line),
            kind: "secret",
            digest: Some(digest),
            merge: false,
        };
        let id = |h: &[Hit]| secrets_id(h, &digests);
        assert_eq!(id(&[at(1, 0)]), id(&[at(1, 0)]));
        for other in [vec![at(2, 0)], vec![at(1, 1)], vec![at(1, 0), at(2, 0)]] {
            assert_ne!(id(&[at(1, 0)]), id(&other));
        }
        assert_ne!(id(&[at(1, 0)]), secrets_id(&[at(1, 0)], &[d("replaced-pass")]));
        // 回報最多 MAX_HITS 處，後面才出現的秘密也列得到
        let mut many: Vec<Hit> = (1..=50).map(|l| at(l, 0)).collect();
        many.push(at(51, 1));
        let shown = shown_hits(&many);
        assert_eq!(shown.len(), MAX_HITS);
        assert_eq!((shown[0].line, shown[MAX_HITS - 1].digest), (Some(1), Some(1)));
    }

    #[test]
    fn hits_report_where_without_the_secret() {
        let d = |s: &str| SecretDigest {
            secret: 0,
            len: s.len(),
            rk: rolling(s.as_bytes()),
            sha256: sha_hex(s.as_bytes()),
        };
        let secret = "s3cr3t-value-123456";
        let sha = "a".repeat(40);
        let scan = |text: &str, all: bool, max: usize| {
            let mut s = LeakScanner::new(numbered([d("other-secret-1"), d(secret)]), all).with_max(max);
            s.feed(text.as_bytes());
            s.into_hits()
        };
        // 逐 commit 的差異：commit、新版本的路徑與行號 (`-` 行不算行號)；多個檔案、多個 hunk
        let log = format!(
            "commit {sha}\n\ndiff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -3,2 +3,3 @@\n-old\n+ok\n+k={secret}\n\
             diff --git a/\"s p\" b/\"s p\"\n--- /dev/null\n+++ \"b/s p\"\n@@ -0,0 +1 @@\n+t=glpat-{}\n\
             @@ -9 +10,0 @@\n-gone\n@@ -20 +40 @@\n+-----BEGIN RSA PRIVATE KEY-----\n",
            "a".repeat(20)
        );
        let hits = scan(&log, false, MAX_HITS);
        let at = |h: &Hit| (h.section, h.commit.clone(), h.file.clone(), h.line, h.kind, h.digest);
        assert_eq!(
            hits.iter().map(at).collect::<Vec<_>>(),
            [
                (
                    "commit",
                    Some(sha.clone()),
                    Some("x".into()),
                    Some(4),
                    "secret",
                    Some(1)
                ),
                (
                    "commit",
                    Some(sha.clone()),
                    Some("\"s p\"".into()),
                    Some(1),
                    "glpat-",
                    None
                ),
                (
                    "commit",
                    Some(sha.clone()),
                    Some("\"s p\"".into()),
                    Some(40),
                    "PRIVATE KEY",
                    None
                ),
            ]
        );
        // 回給 core 的 JSON 不含秘密或該行的內容
        let wire = serde_json::to_string(&hits).unwrap();
        assert!(!wire.contains(secret) && !wire.contains("glpat-aaaa"), "{wire}");
        // 最終差異：沒有 commit
        let diff = format!("diff --git a/x b/x\n+++ b/x\n@@ -0,0 +7 @@\n+{secret}\n");
        assert_eq!(scan(&diff, false, MAX_HITS)[0].section, "diff");
        assert_eq!(scan(&diff, false, MAX_HITS)[0].commit, None);
        // 訊息：`\0<sha>` 標示 commit；偽造的標示行 (不是 sha) 不改 commit，且仍掃描
        let msg = format!("\0{sha}\nme <me@x>\nme <me@x>\nfix {secret}\n\0{secret}\n");
        let hits = scan(&msg, true, MAX_HITS);
        assert_eq!(hits.len(), 2);
        assert!(
            hits.iter()
                .all(|h| h.section == "message" && h.commit.as_deref() == Some(sha.as_str()))
        );
        assert!(hits.iter().all(|h| h.file.is_none() && h.line.is_none()));
        // 內容中的 `commit <x>`、`+++ b/<x>` (hunk 內) 是新增行，不改位置
        let fake = format!("diff --git a/x b/x\n+++ b/x\n@@ -0,0 +1,2 @@\n+++ b/evil {secret}\n+{secret}\n");
        let hits = scan(&fake, false, MAX_HITS);
        assert_eq!(
            hits.iter().map(|h| (h.file.as_deref(), h.line)).collect::<Vec<_>>(),
            [(Some("x"), Some(1)), (Some("x"), Some(2))]
        );
        // 同一行有 key 形狀與已設定的秘密：報秘密 (管理者才知道要換哪一個)
        let both = format!(
            "diff --git a/x b/x\n+++ b/x\n@@ -0,0 +1 @@\n+glpat-{} {secret}\n",
            "a".repeat(20)
        );
        let h = &scan(&both, false, MAX_HITS)[0];
        assert_eq!((h.kind, h.digest), ("secret", Some(1)));
        // 之後一段掃描失敗：沒有命中時是錯誤；已有命中時保留命中 (仍以秘密擋下，不變成其他錯誤)
        let failed = || Err::<LeakScanner, _>("git log: timed out".to_string());
        let mut none = vec![];
        assert!(add_hits(failed(), &mut none, &mut vec![]).is_err());
        let mut some = scan(&diff, false, MAX_HITS);
        assert!(add_hits(failed(), &mut some, &mut vec![]).is_ok());
        assert_eq!(some.len(), 1);
        // 上限：收集到就停
        let many = format!(
            "diff --git a/x b/x\n+++ b/x\n@@ -0,0 +1,30 @@\n{}",
            format!("+{secret}\n").repeat(30)
        );
        assert_eq!(scan(&many, false, 3).len(), 3);
        assert_eq!(scan(&many, false, MAX_HITS).len(), MAX_HITS);
    }

    #[test]
    fn relative_paths() {
        assert!(valid_rel("gitlab/7/mr-3/repo"));
        for bad in ["", "/abs", "a/../b", "a/./b", ".git", "a/.git", "a//b", "a b", "a\\b"] {
            assert!(!valid_rel(bad), "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn agent_repo_layout_is_checked() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("ws");
        let mirrors = tmp.path().join("mirrors");
        std::fs::create_dir_all(mirrors.join("7.git/objects")).unwrap();
        let repo = root.join("main/w/repo");
        std::fs::create_dir_all(repo.join(".git/objects")).unwrap();
        // objects/info 沒有也可以
        assert_eq!(agent_repo(&root, &mirrors, 7, "main", "w/repo").unwrap(), repo);
        std::fs::create_dir_all(repo.join(".git/objects/info")).unwrap();
        assert_eq!(agent_repo(&root, &mirrors, 7, "main", "w/repo").unwrap(), repo);
        std::fs::write(repo.join(".git/commondir"), "/elsewhere").unwrap();
        assert!(
            agent_repo(&root, &mirrors, 7, "main", "w/repo")
                .unwrap_err()
                .contains("commondir")
        );
        std::fs::remove_file(repo.join(".git/commondir")).unwrap();
        // symlink 的路徑
        std::os::unix::fs::symlink(&repo, root.join("main/link")).unwrap();
        assert!(agent_repo(&root, &mirrors, 7, "main", "link").is_err());
        // gitfile
        let wt = root.join("main/wt");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), "gitdir: /tmp/stage/other/.git\n").unwrap();
        assert!(agent_repo(&root, &mirrors, 7, "main", "wt").is_err());
        assert!(agent_repo(&root, &mirrors, 7, "../x", "w/repo").is_err());
        assert!(agent_repo(&root, &mirrors, 7, "main", "../main/w/repo").is_err());
    }

    /// 放寬的唯一一項：alternates 恰為一行指向 uran 的 mirror。其他寫法 (多行、相對路徑、`../`、workspace、
    /// oberon 的暫存目錄、symlink 的 mirror、nested alternates)、http-alternates 一律拒絕
    #[cfg(unix)]
    #[test]
    fn only_the_mirror_alternate_is_allowed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("ws");
        let mirrors = tmp.path().join("mirrors");
        let m = mirrors.display().to_string();
        std::fs::create_dir_all(mirrors.join("7.git/objects")).unwrap();
        std::fs::create_dir_all(tmp.path().join("stage/x/.git/objects")).unwrap();
        let repo = root.join("main/r");
        let info = repo.join(".git/objects/info");
        std::fs::create_dir_all(&info).unwrap();
        let alternates = info.join("alternates");
        let check = |text: &str| {
            std::fs::write(&alternates, text).unwrap();
            agent_repo(&root, &mirrors, 7, "main", "r")
        };
        assert!(check(&format!("{m}/7.git/objects\n")).is_ok());
        assert!(check(&format!("{m}/7.git/objects")).is_ok(), "no trailing newline");
        let stage = tmp.path().join("stage/x/.git/objects").display().to_string();
        let ws = root.join("main/other/.git/objects").display().to_string();
        for bad in [
            String::new(),
            "\n".into(),
            format!("{m}/7.git/objects\n{m}/7.git/objects\n"),
            format!("{m}/7.git/objects\n{stage}\n"),
            format!("{stage}\n{m}/7.git/objects\n"),
            format!("{m}/7.git/objects\n\n"),
            format!("{m}/7.git/objects\r\n"),
            format!(" {m}/7.git/objects"),
            format!("{m}/7.git/objects/"),
            format!("{m}//7.git/objects"),
            format!("{m}/07.git/objects"),
            format!("{m}/0.git/objects"),
            format!("{m}/7a.git/objects"),
            format!("{m}/-7.git/objects"),
            format!("{m}/../stage/x/.git/objects"),
            format!("{m}/7.git/../../stage/x/.git/objects"),
            format!("{m}/7.git/objects/../../8.git/objects"),
            format!("{m}/7.git/./objects"),
            format!("{m}/7.git"),
            format!("{m}/99999999999999999999999.git/objects"),
            "../../../mirrors/7.git/objects".into(),
            "mirrors/7.git/objects".into(),
            "7.git/objects".into(),
            "/workspace/main/x/.git/objects".into(),
            "/tmp/stage/x/.git/objects".into(),
            "/mirrors/7.git/objects".into(), // 設定的 mirror 不是 /mirrors (測試) 時也不接受
            stage.clone(),
            ws,
            format!("{m}/8.git/objects"), // 不存在
        ] {
            assert!(check(&bad).is_err(), "{bad:?}");
        }
        // 非 UTF-8、過大
        std::fs::write(&alternates, b"\xff\xfe").unwrap();
        assert!(agent_repo(&root, &mirrors, 7, "main", "r").is_err());
        std::fs::write(&alternates, format!("{m}/7.git/objects\n").repeat(200)).unwrap();
        assert!(agent_repo(&root, &mirrors, 7, "main", "r").is_err());
        // alternates 本身是 symlink、目錄
        std::fs::remove_file(&alternates).unwrap();
        let real = tmp.path().join("alt");
        std::fs::write(&real, format!("{m}/7.git/objects\n")).unwrap();
        std::os::unix::fs::symlink(&real, &alternates).unwrap();
        assert!(agent_repo(&root, &mirrors, 7, "main", "r").is_err());
        std::fs::remove_file(&alternates).unwrap();
        std::fs::create_dir(&alternates).unwrap();
        assert!(agent_repo(&root, &mirrors, 7, "main", "r").is_err());
        std::fs::remove_dir(&alternates).unwrap();
        // objects/info 是 symlink (指向放了合法 alternates 的地方)
        std::fs::remove_dir(&info).unwrap();
        let elsewhere = tmp.path().join("info");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("alternates"), format!("{m}/7.git/objects\n")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &info).unwrap();
        assert!(agent_repo(&root, &mirrors, 7, "main", "r").is_err());
        std::fs::remove_file(&info).unwrap();
        std::fs::create_dir(&info).unwrap();
        // http-alternates 一律拒絕 (alternates 正確也一樣)
        std::fs::write(&alternates, format!("{m}/7.git/objects\n")).unwrap();
        std::fs::write(info.join("http-alternates"), "https://evil.example/x\n").unwrap();
        assert!(
            agent_repo(&root, &mirrors, 7, "main", "r")
                .unwrap_err()
                .contains("http-alternates")
        );
        std::fs::remove_file(info.join("http-alternates")).unwrap();
        assert!(agent_repo(&root, &mirrors, 7, "main", "r").is_ok());
        // symlink 的 mirror、mirror 的 objects 是 symlink
        std::fs::create_dir_all(tmp.path().join("stage/y.git/objects")).unwrap();
        std::os::unix::fs::symlink(tmp.path().join("stage/y.git"), mirrors.join("9.git")).unwrap();
        std::fs::write(&alternates, format!("{m}/9.git/objects\n")).unwrap();
        assert!(
            agent_repo(&root, &mirrors, 9, "main", "r")
                .unwrap_err()
                .contains("no symlinks")
        );
        std::fs::create_dir(mirrors.join("10.git")).unwrap();
        std::os::unix::fs::symlink(tmp.path().join("stage/y.git/objects"), mirrors.join("10.git/objects")).unwrap();
        std::fs::write(&alternates, format!("{m}/10.git/objects\n")).unwrap();
        assert!(
            agent_repo(&root, &mirrors, 10, "main", "r")
                .unwrap_err()
                .contains("no symlinks")
        );
        // 其他專案的 mirror (存在、完整)：push 的專案不同即拒絕
        std::fs::create_dir_all(mirrors.join("8.git/objects")).unwrap();
        std::fs::write(&alternates, format!("{m}/8.git/objects\n")).unwrap();
        assert!(agent_repo(&root, &mirrors, 8, "main", "r").is_ok());
        for project in [7, 80, 18, 0] {
            assert!(
                agent_repo(&root, &mirrors, project, "main", "r")
                    .unwrap_err()
                    .contains("mirror of project 8"),
                "{project}"
            );
        }
        // mirror 的上層 (mirrors 本身) 是 symlink
        let linked = tmp.path().join("linked-mirrors");
        std::os::unix::fs::symlink(&mirrors, &linked).unwrap();
        std::fs::write(&alternates, format!("{}/7.git/objects\n", linked.display())).unwrap();
        assert!(agent_repo(&root, &linked, 7, "main", "r").is_err());
        // nested alternates：mirror 本身又指向其他地方 (git 會遞迴讀取)
        for nested in ["objects/info/alternates", "objects/info/http-alternates", "commondir"] {
            let f = mirrors.join("7.git").join(nested);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, format!("{stage}\n")).unwrap();
            assert!(check(&format!("{m}/7.git/objects\n")).is_err(), "{nested}");
            std::fs::remove_file(&f).unwrap();
        }
        assert!(check(&format!("{m}/7.git/objects\n")).is_ok());
        assert_eq!(
            mirror_alternate(format!("{m}/42.git/objects\n").as_bytes(), &mirrors),
            Some(42)
        );
        assert_eq!(
            mirror_alternate(b"/mirrors/42.git/objects", Path::new("/mirrors/")),
            None
        );
        assert_eq!(mirror_alternate(b"mirrors/42.git/objects", Path::new("mirrors")), None);
    }

    /// 測試用的 git：不讀主機的設定 (例如 git-lfs 的 clean filter 會把內容換成 pointer)
    fn sh(dir: &Path, args: &[&str]) -> String {
        let o = std::process::Command::new("git")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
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
        assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    /// agent 的 repo (真的 git)：一個 commit 的 `main`，回傳 (workspace root, commit)
    fn agent_git_repo(tmp: &Path) -> (PathBuf, String) {
        let root = tmp.join("ws");
        let repo = root.join("main/w/repo");
        std::fs::create_dir_all(&repo).unwrap();
        sh(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a"), "1\n").unwrap();
        sh(&repo, &["add", "a"]);
        sh(&repo, &["commit", "-q", "-m", "a"]);
        let head = sh(&repo, &["rev-parse", "HEAD"]);
        (root, head)
    }

    /// push 後 agent repo 的 origin/<branch>：git 讀得到 (蓋過 packed-refs 的舊值)，巢狀的分支名稱建立中間層
    #[test]
    fn remote_ref_is_set_after_push() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, head) = agent_git_repo(tmp.path());
        let repo = root.join("main/w/repo");
        set_remote_ref(&root, "main", "w/repo", "uran/fix-1", &head).unwrap();
        assert_eq!(sh(&repo, &["rev-parse", "refs/remotes/origin/uran/fix-1"]), head);
        // packed-refs 有舊的值：loose ref 優先
        sh(&repo, &["update-ref", "refs/remotes/origin/main", &head]);
        sh(&repo, &["pack-refs", "--all"]);
        std::fs::write(repo.join("b"), "2\n").unwrap();
        sh(&repo, &["add", "b"]);
        sh(&repo, &["commit", "-q", "-m", "b"]);
        let next = sh(&repo, &["rev-parse", "HEAD"]);
        set_remote_ref(&root, "main", "w/repo", "main", &next).unwrap();
        assert_eq!(sh(&repo, &["rev-parse", "origin/main"]), next);
        assert!(!repo.join(".git/refs/remotes/origin/main.lock").exists());
        // 輸入檢查
        for (agent, rel, branch, sha) in [
            ("../x", "w/repo", "main", head.as_str()),
            ("main", "../main/w/repo", "main", head.as_str()),
            ("main", "w/repo", "../../../hooks/pre-commit", head.as_str()),
            ("main", "w/repo", "a/../b", head.as_str()),
            ("main", "w/repo", "x.lock", head.as_str()),
            ("main", "w/repo", "main", "HEAD"),
            ("main", "w/repo", "main", &head.to_uppercase()),
            ("main", "w/repo", "main", "0123"),
        ] {
            assert!(
                set_remote_ref(&root, agent, rel, branch, sha).is_err(),
                "{agent} {rel} {branch} {sha}"
            );
        }
    }

    /// 惡意的 agent repo：任何一層是 symlink、gitfile、ref 位置是目錄、git 正在更新 (lock)：不寫到 repo 以外，
    /// symlink 的 ref 只取代連結本身
    #[test]
    fn remote_ref_never_follows_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, head) = agent_git_repo(tmp.path());
        let repo = root.join("main/w/repo");
        let outside = tmp.path().join("mirrors/7.git/refs/heads");
        std::fs::create_dir_all(&outside).unwrap();
        let untouched = || std::fs::read_dir(&outside).unwrap().count() == 0;
        let git = repo.join(".git");
        std::fs::create_dir_all(git.join("refs/remotes")).unwrap();
        // origin 是指向 mirror 的 symlink
        std::os::unix::fs::symlink(&outside, git.join("refs/remotes/origin")).unwrap();
        assert!(
            set_remote_ref(&root, "main", "w/repo", "x", &head)
                .unwrap_err()
                .contains("symlink")
        );
        assert!(untouched());
        std::fs::remove_file(git.join("refs/remotes/origin")).unwrap();
        // 分支的中間層是 symlink
        std::fs::create_dir_all(git.join("refs/remotes/origin")).unwrap();
        std::os::unix::fs::symlink(&outside, git.join("refs/remotes/origin/uran")).unwrap();
        assert!(set_remote_ref(&root, "main", "w/repo", "uran/x", &head).is_err());
        assert!(untouched());
        std::fs::remove_file(git.join("refs/remotes/origin/uran")).unwrap();
        // ref 本身是 symlink：只取代連結，不寫到目標
        std::os::unix::fs::symlink(outside.join("victim"), git.join("refs/remotes/origin/y")).unwrap();
        set_remote_ref(&root, "main", "w/repo", "y", &head).unwrap();
        assert!(untouched());
        assert!(
            !std::fs::symlink_metadata(git.join("refs/remotes/origin/y"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read_to_string(git.join("refs/remotes/origin/y")).unwrap(),
            format!("{head}\n")
        );
        // git 正在更新同一個 ref：不動 (也不刪別人的 lock)
        std::fs::write(git.join("refs/remotes/origin/z.lock"), "busy").unwrap();
        assert!(set_remote_ref(&root, "main", "w/repo", "z", &head).is_err());
        assert_eq!(
            std::fs::read_to_string(git.join("refs/remotes/origin/z.lock")).unwrap(),
            "busy"
        );
        assert!(!git.join("refs/remotes/origin/z").exists());
        // ref 的位置是目錄：失敗，lock 不留下
        std::fs::create_dir_all(git.join("refs/remotes/origin/d/e")).unwrap();
        assert!(set_remote_ref(&root, "main", "w/repo", "d", &head).is_err());
        assert!(!git.join("refs/remotes/origin/d.lock").exists());
        // refs 是 symlink、.git 是 symlink、gitfile、repo 路徑是 symlink
        let moved = tmp.path().join("moved-refs");
        std::fs::rename(git.join("refs"), &moved).unwrap();
        std::os::unix::fs::symlink(&moved, git.join("refs")).unwrap();
        assert!(set_remote_ref(&root, "main", "w/repo", "q", &head).is_err());
        assert!(!moved.join("remotes/origin/q").exists());
        std::fs::remove_file(git.join("refs")).unwrap();
        std::fs::rename(&moved, git.join("refs")).unwrap();
        let real = tmp.path().join("real-git");
        std::fs::rename(&git, &real).unwrap();
        std::os::unix::fs::symlink(&real, &git).unwrap();
        assert!(set_remote_ref(&root, "main", "w/repo", "q", &head).is_err());
        std::fs::remove_file(&git).unwrap();
        std::fs::write(&git, format!("gitdir: {}\n", real.display())).unwrap();
        assert!(set_remote_ref(&root, "main", "w/repo", "q", &head).is_err());
        assert!(!real.join("refs/remotes/origin/q").exists());
        std::os::unix::fs::symlink(&repo, root.join("main/link")).unwrap();
        assert!(set_remote_ref(&root, "main", "link", "q", &head).is_err());
        assert!(untouched());
    }

    /// push 後的同步：已存在的 mirror 取得剛推的分支 (agent `git fetch origin` 拿得到)，agent repo 的 origin/<branch> 更新；
    /// mirror 不存在時不建立，fetch 失敗也不影響 (只記 log)
    #[tokio::test]
    async fn push_syncs_the_mirror_and_the_agent_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, head) = agent_git_repo(tmp.path());
        let repo = root.join("main/w/repo");
        // GitLab 上的 repo (已收到 push)
        let upstream = tmp.path().join("upstream.git");
        std::fs::create_dir_all(&upstream).unwrap();
        sh(&upstream, &["init", "-q", "--bare"]);
        sh(
            &repo,
            &["push", "-q", upstream.to_str().unwrap(), "main:refs/heads/uran/fix-1"],
        );
        let mirrors_root = tmp.path().join("mirrors");
        std::fs::create_dir_all(&mirrors_root).unwrap();
        let mirrors = crate::mirror::Mirrors::new(mirrors_root.clone());
        let git = git::Git::FILE_FOR_TESTS;
        let stage = tmp.path().join("stage");
        let env = Env {
            git: &git,
            root: &root,
            stage: &stage,
            mirrors: &mirrors,
            tools: &crate::sinks::Tools::default(),
        };
        let req = Request {
            agent: "main",
            project: 7,
            repo: "w/repo",
            branch: "uran/fix-1",
            digests: &[],
            allow_ci: false,
            allow_large: false,
            expect_head: None,
            allow_force: false,
            expect_replaces: None,
            allow_foreign: false,
            allow_public: false,
            own_head: None,
            confirm: false,
            notify_shapes: false,
            secrets: OnSecret::Block,
            allow_secrets: None,
            allow_unscannable: None,
            ci_merge_base: false,
            merge_own_only: false,
            static_scan: false,
            lockfiles: false,
            hold_lockfiles: false,
        };
        let url = format!("file://{}", upstream.display());
        // mirror 不存在：不建立；agent repo 仍更新
        sync_after_push(&env, &url, "", &req, &head).await;
        assert!(!mirrors.path(7).exists());
        assert_eq!(sh(&repo, &["rev-parse", "origin/uran/fix-1"]), head);
        mirrors.ensure(&git, 7).await.unwrap();
        sync_after_push(&env, &url, "", &req, &head).await;
        assert_eq!(sh(&mirrors.path(7), &["rev-parse", "refs/heads/uran/fix-1"]), head);
        // 上游讀不到：不 panic，push 的結果不受影響
        let bad = format!("file://{}", tmp.path().join("nowhere").display());
        sync_after_push(&env, &bad, "", &req, &head).await;
    }

    fn pointer(n: u8) -> String {
        format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize {n}\n",
            format!("{n:02x}").repeat(32)
        )
    }

    #[test]
    fn lfs_pointers_are_recognized_exactly() {
        assert!(is_lfs_pointer(pointer(7).as_bytes()));
        assert!(is_lfs_pointer(b""), "LFS keeps empty files as they are");
        // 擴充欄位 (ext-0-…) 可以有
        let ext = format!(
            "version https://git-lfs.github.com/spec/v1\next-0-foo sha256:{}\noid sha256:{}\nsize 3\n",
            "a".repeat(64),
            "b".repeat(64)
        );
        assert!(is_lfs_pointer(ext.as_bytes()));
        let p = pointer(7);
        for bad in [
            p.trim_end().to_string(),                                    // 沒有結尾換行
            p.replace("spec/v1", "spec/v2"),                             // 版本
            p.replace("version ", "Version "),                           // 大小寫
            format!("\n{p}"),                                            // 第一行不是 version
            p.replace("oid sha256:", "oid sha1:"),                       // 演算法
            p.replace(&"07".repeat(32), &"07".repeat(31)),               // oid 長度
            p.replace(&"07".repeat(32), &"0A".repeat(32)),               // 大寫 hex
            p.replace("size 7", "size -7"),                              // size 不是數字
            p.replace("size 7\n", ""),                                   // 沒有 size
            p.replace(&format!("oid sha256:{}\n", "07".repeat(32)), ""), // 沒有 oid
            format!("{p}raw data\n"),                                    // 多出的行
            format!("{p}{}", "x".repeat(1100)),                          // 超過 1024
            p.replace("size 7", "size\t7"),
        ] {
            assert!(!is_lfs_pointer(bad.as_bytes()), "{bad:?}");
        }
        assert!(!is_lfs_pointer(&[0xff, 0xfe, b'\n']));
        assert!(!is_lfs_pointer(&[0u8; 2000]));
    }

    /// push 前的 LFS 檢查 (真的 git)：`.gitattributes` 的 `filter=lfs` (含子目錄與巨集) 管理的變更檔案必須是 pointer；
    /// 刪除的不檢查；沒有 LFS 的檔案不受影響；檔名是選項形狀或含換行也照樣檢查
    #[tokio::test]
    async fn pushes_refuse_raw_content_in_lfs_files() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("r");
        std::fs::create_dir_all(repo.join("assets/deep")).unwrap();
        sh(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(
            repo.join(".gitattributes"),
            "[attr]big filter=lfs diff=lfs merge=lfs -text\n*.bin filter=lfs diff=lfs merge=lfs -text\n*.psd big\n",
        )
        .unwrap();
        std::fs::write(repo.join("assets/.gitattributes"), "*.png filter=lfs -text\n").unwrap();
        std::fs::write(repo.join("a.bin"), pointer(1)).unwrap();
        std::fs::write(repo.join("old.bin"), pointer(2)).unwrap();
        std::fs::write(repo.join("assets/deep/i.png"), pointer(3)).unwrap();
        std::fs::write(repo.join("x.psd"), pointer(4)).unwrap();
        std::fs::write(repo.join("code.rs"), "fn main() {}\n").unwrap();
        sh(&repo, &["add", "-A"]);
        sh(&repo, &["commit", "-q", "-m", "base"]);
        let base = sh(&repo, &["rev-parse", "HEAD"]);
        let git = git::Git::FILE_FOR_TESTS;
        assert!(git.uses_lfs(&repo, &base).await.unwrap());
        let head = || sh(&repo, &["rev-parse", "HEAD"]);
        // `from` 之後的 commit (push 的 range)
        let check = |from: String| {
            let range = format!("{from}..{}", sh(&repo, &["rev-parse", "HEAD"]));
            let repo = repo.clone();
            async move {
                let git = git::Git::FILE_FOR_TESTS;
                let plan = Plan::all(git.rev_list(&repo, &range, 100).await?);
                check_lfs(&git, &repo, &from, &plan).await
            }
        };
        // pointer 換成另一個 pointer、刪除、一般檔案：可以
        std::fs::write(repo.join("a.bin"), pointer(5)).unwrap();
        std::fs::remove_file(repo.join("old.bin")).unwrap();
        std::fs::write(repo.join("code.rs"), "raw\0binary\n").unwrap();
        sh(&repo, &["add", "-A"]);
        sh(&repo, &["commit", "-q", "-m", "ok"]);
        check(base.clone()).await.unwrap();
        // 原始內容：根目錄的規則、子目錄的 .gitattributes、巨集
        for (f, path) in [("a.bin", "a.bin"), ("i.png", "assets/deep/i.png"), ("x.psd", "x.psd")] {
            let before = head();
            std::fs::write(repo.join(path), [0u8, 1, 2, 3]).unwrap();
            sh(&repo, &["commit", "-q", "-am", f]);
            let err = check(before.clone()).await.unwrap_err();
            assert!(err.contains("Git LFS") && err.contains(path), "{err}");
            let raw = head();
            sh(&repo, &["checkout", "-q", "HEAD~1", "--", path]);
            sh(&repo, &["commit", "-q", "-am", "restore"]);
            check(raw).await.unwrap();
            // 中間的 commit 放了原始內容、之後改回 pointer：原始內容仍在推上去的歷史
            let err = check(before).await.unwrap_err();
            assert!(err.contains(path), "intermediate commit: {err}");
        }
        // 很大的檔案 (不讀進記憶體也拒絕)
        let before = head();
        std::fs::write(repo.join("a.bin"), vec![b'x'; 4096]).unwrap();
        sh(&repo, &["commit", "-q", "-am", "big"]);
        assert!(check(before).await.is_err());
        sh(&repo, &["checkout", "-q", "HEAD~1", "--", "a.bin"]);
        sh(&repo, &["commit", "-q", "-am", "restore"]);
        // 檔名是選項形狀、含空白與換行
        for name in ["-rf.bin", "two words.bin", "new\nline.bin"] {
            let before = head();
            std::fs::write(repo.join(name), b"raw").unwrap();
            sh(&repo, &["add", "--", name]);
            sh(&repo, &["commit", "-q", "-m", "odd"]);
            let err = check(before).await.unwrap_err();
            assert!(err.contains("not LFS pointers"), "{name:?}: {err}");
            sh(&repo, &["rm", "-q", "--", name]);
            sh(&repo, &["commit", "-q", "-m", "drop"]);
        }
        // 不是 UTF-8 的路徑：對不到而略過的話會放行，拒絕
        {
            use std::os::unix::ffi::OsStrExt;
            let before = head();
            let name = std::ffi::OsStr::from_bytes(b"\xff\xfe.bin");
            std::fs::write(repo.join(name), b"raw").unwrap();
            sh(&repo, &["add", "-A"]);
            sh(&repo, &["commit", "-q", "-m", "latin1"]);
            let err = check(before).await.unwrap_err();
            assert!(err.contains("UTF-8"), "{err}");
            sh(&repo, &["rm", "-q", "--cached", "-r", "."]);
            std::fs::remove_file(repo.join(name)).unwrap();
            sh(&repo, &["add", "-A"]);
            sh(&repo, &["commit", "-q", "-m", "drop"]);
        }
        // 中間的 commit 才以 LFS 管理 (加入規則與原始檔，下一個 commit 移除規則)：依那個 commit 的 .gitattributes
        let before = head();
        std::fs::write(
            repo.join("assets/.gitattributes"),
            "*.png filter=lfs -text\n*.dat filter=lfs -text\n",
        )
        .unwrap();
        std::fs::write(repo.join("d.dat"), b"raw").unwrap();
        std::fs::write(repo.join("assets/x.dat"), b"raw").unwrap();
        sh(&repo, &["add", "-A"]);
        sh(&repo, &["commit", "-q", "-m", "lfs for dat"]);
        std::fs::write(repo.join("assets/.gitattributes"), "*.png filter=lfs -text\n").unwrap();
        sh(&repo, &["commit", "-q", "-am", "no more"]);
        let err = check(before).await.unwrap_err();
        assert!(err.contains("assets/x.dat"), "{err}");
        // 併入的分支帶來原始內容：仍拒絕，另指出是哪個 merge commit
        let before = head();
        sh(&repo, &["checkout", "-q", "-b", "other"]);
        std::fs::write(repo.join("theirs.bin"), b"raw").unwrap();
        sh(&repo, &["add", "-A"]);
        sh(&repo, &["commit", "-q", "-m", "theirs"]);
        let theirs = head();
        sh(&repo, &["checkout", "-q", "main"]);
        assert!(!check(theirs.clone()).await.is_err_and(|e| e.contains("merge commit")));
        sh(&repo, &["merge", "-q", "--no-ff", "-m", "merge", "other"]);
        let merge = head();
        let err = check(theirs).await.unwrap_err();
        assert!(
            err.contains(&format!("theirs.bin is in merge commit {}", &merge[..12])) && err.contains("rebase"),
            "{err}"
        );
        assert!(check(before).await.unwrap_err().contains("theirs.bin"));
        // LFS 沒有在用：uses_lfs 為 false
        let plain = tmp.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        sh(&plain, &["init", "-q"]);
        std::fs::write(plain.join(".gitattributes"), "*.txt text\n").unwrap();
        sh(&plain, &["add", "-A"]);
        sh(&plain, &["commit", "-q", "-m", "x"]);
        let h = sh(&plain, &["rev-parse", "HEAD"]);
        assert!(!git.uses_lfs(&plain, &h).await.unwrap());
        check_lfs(&git, &plain, &h, &Plan::all(vec![h.clone()])).await.unwrap();
    }
}

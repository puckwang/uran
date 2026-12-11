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
//! 3. 在暫存 repo 檢查：不是 force push (既有分支必須是祖先)、commit 數與大小上限、diff 中沒有秘密或 key 形狀、
//!    是否改到 CI 設定 (需使用者核准)
//! 4. 以 token 從暫存 repo push (不帶 `+`，GitLab 也會拒絕非 fast-forward)
//!
//! token 只在 fetch／push GitLab 時以環境變數提供給 git (不在參數、不寫入任何 `.git/config`)；
//! 從 agent repo fetch 時不帶 token。

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::checkout::{Env, scoped_project};
use crate::config::Init;
use crate::git;
use crate::gitlab::GitLab;
use crate::valid_agent;

pub const MAX_COMMITS: u64 = 50;
pub const MAX_BYTES: u64 = 50 * 1024 * 1024;
/// 使用者核准後的絕對上限 (超過一般上限或空專案的第一次 push)
pub const MAX_APPROVED_COMMITS: u64 = 5000;
pub const MAX_APPROVED_BYTES: u64 = 500 * 1024 * 1024;
/// git 的空 tree：空專案的第一次 push 以它為比對基準
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
/// 掃描秘密時讀取 diff 的上限 (超過即拒絕：無法掃完的不 push)
pub const MAX_DIFF_BYTES: usize = 64 * 1024 * 1024;

/// core 交給 oberon 的秘密指紋 (oberon 不知道秘密本身)：秘密原文、hex、base64 各自的長度、
/// 32-bit rolling hash ([`rolling`]，快速篩選) 與 sha256 (確認)。
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SecretDigest {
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
    /// 推到別人開的 MR 的來源分支 (使用者已核准；仍須 fast-forward，force 依 `force_push_branches`)
    pub allow_foreign: bool,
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

/// 常見 token 與私鑰的形狀 (不需知道秘密本身)。
fn looks_like_key(t: &str) -> bool {
    let run = |s: &str, ok: fn(u8) -> bool| s.bytes().take_while(|b| ok(*b)).count();
    let key = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
    let shapes: [(&str, usize); 8] = [
        ("sk-ant-", 20),
        ("glpat-", 20),
        ("ghp_", 30),
        ("gho_", 30),
        ("ghu_", 30),
        ("ghs_", 30),
        ("github_pat_", 22),
        ("xoxb-", 20),
    ];
    shapes
        .iter()
        .any(|(p, n)| t.match_indices(p).any(|(i, _)| run(&t[i + p.len()..], key) >= *n))
        || t.match_indices("AKIA").any(|(i, _)| {
            t[i + 4..]
                .bytes()
                .take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                .count()
                >= 16
        })
}

/// diff (`-U0`) 新增的行是否含秘密或 key 形狀。
///
/// - 只看 hunk (`@@`) 之內以 `+` 開頭的行：檔頭的 `+++ b/path` 在 hunk 之外，內容是 `++x` 的新增行仍會檢查
/// - 秘密：每一行每個長度相符的位置先比 rolling hash，相同時再比 sha256 (不切 token，秘密含 `:`、`=` 也找得到)
pub fn leaks(diff: &str, digests: &[SecretDigest]) -> bool {
    let mut lengths: Vec<usize> = digests.iter().map(|d| d.len).filter(|l| *l >= 8).collect();
    lengths.sort_unstable();
    lengths.dedup();
    let mut in_hunk = false;
    for line in diff.split('\n') {
        if line.starts_with("diff --git ") {
            in_hunk = false;
            continue;
        }
        if line.starts_with("@@") {
            in_hunk = true;
            continue;
        }
        let Some(added) = line.strip_prefix('+').filter(|_| in_hunk) else {
            continue;
        };
        if added.contains("PRIVATE KEY-----") || looks_like_key(added) {
            return true;
        }
        let b = added.as_bytes();
        for &len in lengths.iter().filter(|l| **l <= b.len()) {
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
                if digests
                    .iter()
                    .any(|d| d.len == len && d.rk == h && sha_hex(w) == d.sha256)
                {
                    return true;
                }
            }
        }
    }
    false
}

/// 分支名稱：bot 前綴、合法的 ref、不是預設分支。受保護分支不查 (需要 Maintainer 權限讀取設定；GitLab 本身會拒絕
/// 沒有權限的 push)。
pub fn branch_allowed(cfg: &Init, branch: &str, default: &str) -> Result<(), String> {
    let prefixes = || std::iter::once(&cfg.branch_prefix).chain(&cfg.extra_branch_prefixes);
    // 前綴之後至少一個字元 (前綴本身不是分支)
    let prefixed = prefixes().any(|p| branch.starts_with(p.as_str()) && branch.len() > p.len());
    if !prefixed || !git::valid_branch(branch) {
        let list: Vec<&String> = prefixes().collect();
        return Err(format!("branch must start with one of {list:?} and be a valid name"));
    }
    if branch == default {
        return Err("cannot push to the default branch".into());
    }
    Ok(())
}

/// 分支的開啟中 MR 有不是 bot 開的：回傳 (MR iid, 作者)。來源分支在別的專案 (fork) 時拒絕：
/// 那是另一個 repo 的同名分支，push 到這個專案不會更新那個 MR
fn foreign_mr(cfg: &Init, mrs: &[crate::gitlab::MrRef], project: u64) -> Result<Option<(u64, String)>, String> {
    let mut found = None;
    for mr in mrs {
        if mr.author.username.eq_ignore_ascii_case(&cfg.bot_username) {
            continue;
        }
        if mr.source_project_id != project {
            return Err(format!("MR !{} comes from a fork; push to it is not supported", mr.iid));
        }
        if !crate::config::valid_username(&mr.author.username) {
            return Err(format!("MR !{} has an invalid author", mr.iid));
        }
        found.get_or_insert((mr.iid, mr.author.username.clone()));
    }
    Ok(found)
}

pub async fn run(gl: &GitLab, cfg: &Init, env: &Env<'_>, req: &Request<'_>) -> Result<Value, String> {
    let (git, root, stage, mirrors) = (env.git, env.root, env.stage, env.mirrors.root());
    let project = scoped_project(gl, cfg, req.project).await?;
    let default = project
        .default_branch
        .clone()
        .filter(|b| git::valid_branch(b))
        .ok_or("project has no valid default branch")?;
    // 別人開的 MR 的來源分支 (foreign)：每次 push 都要使用者核准；只限同一個專案的分支 (不推 fork)
    let foreign = foreign_mr(cfg, &gl.open_mrs_from(req.project, req.branch).await?, req.project)?;
    match foreign {
        Some(_) if req.branch == default || !git::valid_branch(req.branch) => {
            return Err("cannot push to the default branch or an invalid branch".into());
        }
        Some(_) => {}
        None => branch_allowed(cfg, req.branch, &default)?,
    }
    // 已存在且受保護的分支一律不推 (bot 有 Maintainer 權限時 GitLab 可能放行，包含 force push)；
    // 新分支符合受保護的 pattern 時由 GitLab 依權限判斷
    let state = gl.branch_state_opt(req.project, req.branch).await?;
    if state.as_ref().is_some_and(|(_, protected)| *protected) {
        return Err(format!("branch {} is protected", req.branch));
    }
    // 空專案 (預設分支還不存在)：第一次 push 的分支會成為預設分支，需要使用者核准
    let empty = gl.branch_head_opt(req.project, &default).await?.is_none();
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
        let header = git::auth_header(gl.token());
        git.init(&work).await?;
        let mut refs = Vec::new();
        if !empty {
            refs.push(format!("+refs/heads/{default}:refs/remotes/origin/default"));
        }
        if existing.is_some() {
            refs.push(format!("+refs/heads/{}:refs/remotes/origin/branch", req.branch));
        }
        if !refs.is_empty() {
            git.fetch(&work, &project.http_url_to_repo, Some(&header), &refs)
                .await?;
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
        // force push：既有分支不是祖先。只限 force_push_branches；比對與掃描的基準改為預設分支
        let mut forced: Option<String> = None;
        let base = if existing.is_some() {
            if git.is_ancestor(&work, "refs/remotes/origin/branch", &head).await? {
                "refs/remotes/origin/branch"
            } else {
                // 別人開的 MR 的分支只能 fast-forward (不覆蓋別人的 commit)
                if foreign.is_some() {
                    return Err("not a fast-forward of someone else's merge request branch (force push is not allowed there)".into());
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
                        "the branch on GitLab changed after approval (now {old}); push again to request a new approval"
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
        let files = git.changed_files(&work, base, &head).await?;
        // 根 CI 設定 (新舊兩個版本)：引用的檔案、是否有 include
        let root_ci = ci_config.clone().unwrap_or_else(|| ".gitlab-ci.yml".into());
        let mut rules = CiRules {
            config_path: ci_config.clone(),
            ..Default::default()
        };
        for rev in [head.as_str(), base] {
            let text = git.show(&work, &format!("{rev}:{root_ci}")).await.unwrap_or_default();
            rules.has_include |= text.contains("include");
            rules.local_includes.extend(local_includes(&text));
        }
        let ci_files = touches_ci(&files, &rules);
        let ci_primary = primary_ci(&ci_files, &root_ci, &rules);
        // 最終的差異，加上逐 commit 的差異與訊息：中間 commit 加入又刪除的秘密也會留在推上去的歷史
        let diff = git.diff(&work, base, &head, MAX_DIFF_BYTES).await?;
        let patches = git.log_patches(&work, &range, MAX_DIFF_BYTES).await?;
        let messages = git.messages(&work, &range, MAX_DIFF_BYTES).await?;
        let digests = req.digests.to_vec();
        let leaked = tokio::task::spawn_blocking(move || [diff, patches, messages].iter().any(|d| leaks(d, &digests)))
            .await
            .map_err(|_| "secret scan failed".to_string())?;
        if leaked {
            return Err("push refused: the changes look like they contain a secret or a key".into());
        }
        // 需要使用者核准的原因：改到 CI 設定、空專案的第一次 push、超過一般上限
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
        if foreign.is_some() && !req.allow_foreign {
            reasons.push("foreign");
        }
        if !reasons.is_empty() {
            return Ok(
                json!({"needs_approval": true, "reasons": reasons, "head": head, "commits": commits,
                "bytes": bytes, "ci_files": ci_files, "ci_primary": ci_primary, "replaces": forced,
                "foreign_mr": foreign.as_ref().map(|(iid, _)| iid), "foreign_author": foreign.as_ref().map(|(_, a)| a)}),
            );
        }
        // force：只覆蓋剛才 fetch 到的那個 commit (--force-with-lease；期間有人 push 時 GitLab 拒絕)
        git.push(
            &work,
            &project.http_url_to_repo,
            &header,
            &format!("{head}:refs/heads/{}", req.branch),
            forced.as_deref(),
        )
        .await?;
        Ok(
            json!({"branch": req.branch, "head": head, "commits": commits, "new_branch": existing.is_none(),
            "ci_files": ci_files, "forced": forced.is_some()}),
        )
    }
    .await;
    let _ = std::fs::remove_dir_all(&work);
    res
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
        assert!(branch_allowed(&cfg, "uran/fix-1", "main").is_ok());
        // 受保護分支不再查詢：bot 前綴下的分支都可以 (GitLab 會拒絕沒有權限的 push)
        assert!(branch_allowed(&cfg, "uran/locked-a", "main").is_ok());
        for bad in ["main", "uran/", "fix", "uran/../x", "uran/-x", "release/1", "Uran/x"] {
            assert!(branch_allowed(&cfg, bad, "main").is_err(), "{bad}");
        }
        assert!(branch_allowed(&cfg, "uran/x", "uran/x").is_err(), "default branch");
        // 多組前綴：符合任一組即可；前綴本身、相似的前綴、大小寫、穿越都拒絕；預設分支仍拒絕
        let mut cfg = sample();
        cfg.extra_branch_prefixes = vec!["fix/".into(), "bot-".into()];
        for ok in ["uran/a", "fix/a", "bot-1"] {
            assert!(branch_allowed(&cfg, ok, "main").is_ok(), "{ok}");
        }
        for bad in [
            "fix/",
            "bot-",
            "fixx/a",
            "Fix/a",
            "fix/../main",
            "fix//a",
            "fix/.a",
            "bot/1",
            "fi/x",
        ] {
            assert!(branch_allowed(&cfg, bad, "main").is_err(), "{bad}");
        }
        assert!(branch_allowed(&cfg, "fix/a", "fix/a").is_err(), "default branch");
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
        assert_eq!(foreign_mr(&cfg, &[], 7).unwrap(), None);
        assert_eq!(foreign_mr(&cfg, &[mr(1, &bot, 7)], 7).unwrap(), None);
        assert_eq!(foreign_mr(&cfg, &[mr(1, &bot.to_uppercase(), 7)], 7).unwrap(), None);
        assert_eq!(
            foreign_mr(&cfg, &[mr(1, &bot, 7), mr(3, "alice", 7)], 7).unwrap(),
            Some((3, "alice".to_string()))
        );
        // fork (來源專案不同，或 GitLab 沒給)：同名分支在別的 repo
        assert!(foreign_mr(&cfg, &[mr(3, "alice", 9)], 7).is_err());
        assert!(foreign_mr(&cfg, &[mr(3, "alice", 0)], 7).is_err());
        assert!(foreign_mr(&cfg, &[mr(3, "al\u{202e}ice", 7)], 7).is_err());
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
}

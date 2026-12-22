//! GitHub connector (`oberon-github` 容器)：以 commit SHA 取得公開 repo 的一個子目錄，寫到輸出目錄。
//!
//! - 不持有任何 token；只經 egress-github 連 `github.com` (Squid 白名單只有這個 host)
//! - core 以 `compose run --rm oberon-github github-fetch <owner>/<repo>@<sha>[/<path>]` 執行，每次一個容器
//! - 只寫出一般檔案 (保留可執行位元)：symlink、submodule、非 UTF-8 或不安全的路徑、大小寫衝突、超過上限一律整個拒絕
//! - 內容不檢查 (skill、rule、plugin 由 core 列出並經使用者確認才寫入 Claude 設定)

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;

use crate::git::{Git, valid_sha};

/// 唯一連線的 host
pub const HOST: &str = "github.com";
/// 檔案數、單檔、總大小、目錄層數的上限
pub const MAX_FILES: usize = 4096;
pub const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
/// 從指定的路徑算起；來源可以是整個 repo，安裝後的層數由 core 另外檢查
pub const MAX_DEPTH: usize = 32;
const MAX_PATH: usize = 1024;

/// `<owner>/<repo>@<40 位小寫 hex SHA>[/<path>]`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    pub owner: String,
    pub repo: String,
    pub sha: String,
    /// repo 內的子目錄或檔案 (空字串為整個 repo)
    pub path: String,
}

/// GitHub 的帳號或組織：英數與 `-`，不以 `-` 開頭或結尾，1..=39 字元
fn valid_owner(s: &str) -> bool {
    (1..=39).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
}

/// repo 名稱：英數與 `._-`，不以 `.` 開頭，1..=100 字元
fn valid_repo(s: &str) -> bool {
    (1..=100).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !s.starts_with('.')
}

/// 相對路徑：以 `/` 分隔、每段非空且不是 `.`、`..`，不含 `\`、控制字元與 bidi、零寬字元，層數與長度有上限
pub fn valid_rel(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= MAX_PATH
        && !p.chars().any(|c| c.is_control() || crate::is_unsafe(c))
        && !p.contains('\\')
        && p.split('/').count() <= MAX_DEPTH
        && p.split('/').all(|c| !c.is_empty() && c != "." && c != "..")
}

impl Spec {
    pub fn parse(s: &str) -> Result<Spec, String> {
        let bad = |why: &str| Err(format!("{why}; use <owner>/<repo>@<commit SHA>[/<path>]"));
        let Some((repo_part, rest)) = s.split_once('@') else {
            return bad("missing @<commit SHA>");
        };
        let Some((owner, repo)) = repo_part.split_once('/') else {
            return bad("missing <owner>/<repo>");
        };
        let (sha, path) = rest.split_once('/').unwrap_or((rest, ""));
        if !valid_owner(owner) || !valid_repo(repo) {
            return bad("invalid owner or repository name");
        }
        if !valid_sha(sha) {
            return bad("the commit must be a full 40-character lowercase SHA (branches and tags can move)");
        }
        let path = path.trim_end_matches('/');
        if !path.is_empty() && !valid_rel(path) {
            return bad("invalid path");
        }
        Ok(Spec {
            owner: owner.into(),
            repo: repo.into(),
            sha: sha.into(),
            path: path.into(),
        })
    }

    /// 正式的 git URL (https，只有 github.com)
    pub fn url(&self) -> String {
        format!("https://{HOST}/{}/{}.git", self.owner, self.repo)
    }
}

/// 分支或 tag 的參照：`<ref>[/<path>]` (分支名稱可含 `/`，由實際存在的分支與 tag 決定分界)；
/// 第一段為完整 SHA 時就是那個 commit，`HEAD` (或空字串) 為預設分支。每段只含英數與 `._-`
pub fn valid_ref_rest(rest: &str) -> bool {
    rest.is_empty()
        || (rest.len() <= MAX_PATH
            && rest.split('/').count() <= MAX_DEPTH
            && rest.split('/').all(|s| {
                !s.is_empty()
                    && s != "."
                    && s != ".."
                    && !s.starts_with('-')
                    && !s.ends_with(".lock")
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            }))
}

/// 參照怎麼解析成 commit
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefQuery {
    /// 第一段就是完整 SHA；第二個值為路徑
    Sha(String, String),
    /// 預設分支 (`HEAD` 或空字串)；值為路徑
    Head(String),
    /// 依序嘗試的 (分支或 tag 名稱, 路徑)：名稱最長的在前
    Names(Vec<(String, String)>),
}

/// `<ref>[/<path>]` → 解析方式 (格式不合時錯誤)
pub fn ref_query(rest: &str) -> Result<RefQuery, String> {
    let rest = rest.trim_end_matches('/');
    if !valid_ref_rest(rest) {
        return Err("invalid branch, tag or path (letters, digits, . _ - and / only)".into());
    }
    let segs: Vec<&str> = if rest.is_empty() {
        Vec::new()
    } else {
        rest.split('/').collect()
    };
    match segs.first() {
        None => Ok(RefQuery::Head(String::new())),
        Some(&"HEAD") => Ok(RefQuery::Head(segs[1..].join("/"))),
        Some(s) if valid_sha(s) => Ok(RefQuery::Sha((*s).into(), segs[1..].join("/"))),
        Some(_) => Ok(RefQuery::Names(
            (1..=segs.len())
                .rev()
                .map(|k| (segs[..k].join("/"), segs[k..].join("/")))
                .collect(),
        )),
    }
}

/// 短 SHA 的最短長度 (GitHub、GitLab 網址常見 7 位)
pub const MIN_SHORT_SHA: usize = 7;

/// `rest` 的第一段像短 SHA (7～39 位小寫 hex) 時回傳 (前綴, 路徑)。
/// 同名的分支或 tag 優先，找不到時才當成 commit
pub fn short_sha(rest: &str) -> Option<(String, String)> {
    let rest = rest.trim_end_matches('/');
    let (first, path) = rest.split_once('/').unwrap_or((rest, ""));
    ((MIN_SHORT_SHA..40).contains(&first.len()) && first.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        .then(|| (first.to_string(), path.to_string()))
}

/// 短 SHA 解析不到時的錯誤 (不猜測：要完整的 SHA)
pub fn short_sha_error(prefix: &str) -> String {
    format!("{prefix} looks like a short commit SHA that is not a branch or tag tip; use the full 40-character SHA")
}

/// `git ls-remote` 的結果 (commit, ref 名稱) → `rest` 指的 commit 與路徑。分支優先於 tag；
/// annotated tag 以 `^{}` (指向的 commit) 為準。短 SHA (網址中的 `/tree/a1b2c3d/…`) 只能對到
/// 分支或 tag 指向的 commit (ls-remote 只列這些；git 不能以短 SHA 取得)，且要唯一
pub fn resolve_ref(refs: &[(String, String)], rest: &str) -> Result<(String, String), String> {
    let find = |name: &str| refs.iter().find(|(_, r)| r == name).map(|(s, _)| s.clone());
    let sha = |s: Option<String>| s.filter(|s| valid_sha(s));
    match ref_query(rest)? {
        RefQuery::Sha(s, p) => Ok((s, p)),
        RefQuery::Head(p) => sha(find("HEAD"))
            .map(|s| (s, p))
            .ok_or_else(|| "the repository has no default branch".into()),
        RefQuery::Names(cands) => cands
            .into_iter()
            .find_map(|(name, p)| {
                sha(find(&format!("refs/heads/{name}")))
                    .or_else(|| sha(find(&format!("refs/tags/{name}^{{}}"))))
                    .or_else(|| sha(find(&format!("refs/tags/{name}"))))
                    .map(|s| (s, p))
            })
            .map_or_else(
                || match short_sha(rest) {
                    Some((prefix, p)) => {
                        let mut hits: Vec<&String> = refs
                            .iter()
                            .map(|(s, _)| s)
                            .filter(|s| valid_sha(s) && s.starts_with(&prefix))
                            .collect();
                        hits.sort();
                        hits.dedup();
                        match hits.as_slice() {
                            [one] => Ok(((*one).clone(), p)),
                            _ => Err(short_sha_error(&prefix)),
                        }
                    }
                    None => Err("no such branch or tag (or use a full commit SHA)".into()),
                },
                Ok,
            ),
    }
}

/// `github-fetch` 的參數：`<owner>/<repo>@<SHA>[/<path>]` (固定的 commit) 或 `<owner>/<repo>:<ref>[/<path>]`
/// (分支或 tag，取得前以 `git ls-remote` 解析成 commit)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Pinned(Spec),
    Ref { owner: String, repo: String, rest: String },
}

impl Target {
    pub fn parse(s: &str) -> Result<Target, String> {
        match s.split_once(':') {
            Some((repo_part, rest)) if !repo_part.contains('@') => {
                let Some((owner, repo)) = repo_part.split_once('/') else {
                    return Err("missing <owner>/<repo>".into());
                };
                if !valid_owner(owner) || !valid_repo(repo) {
                    return Err("invalid owner or repository name".into());
                }
                ref_query(rest)?;
                Ok(Target::Ref {
                    owner: owner.into(),
                    repo: repo.into(),
                    rest: rest.trim_end_matches('/').into(),
                })
            }
            _ => Spec::parse(s).map(Target::Pinned),
        }
    }
}

/// 寫出的結果
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub files: usize,
    pub bytes: u64,
    /// `spec.path` 本身是一個檔案 (不是目錄)
    pub single_file: bool,
}

/// 把 [`Target`] 解析成固定的 commit：`Ref` 以 `git ls-remote` (在 `work`) 取得分支與 tag
pub async fn pin(git: &Git, target: Target, work: &Path) -> Result<Spec, String> {
    match target {
        Target::Pinned(s) => Ok(s),
        Target::Ref { owner, repo, rest } => {
            let url = format!("https://{HOST}/{owner}/{repo}.git");
            let _ = std::fs::remove_dir_all(work);
            std::fs::create_dir_all(work).map_err(|e| format!("{}: {e}", work.display()))?;
            git.init(work).await?;
            let refs = git.ls_remote(work, &url).await?;
            let (sha, path) = resolve_ref(&refs, &rest)?;
            if !path.is_empty() && !valid_rel(&path) {
                return Err("invalid path".into());
            }
            Ok(Spec { owner, repo, sha, path })
        }
    }
}

/// `out` 必須是已存在的空目錄 (不是 symlink)
fn check_out(out: &Path) -> Result<(), String> {
    let m = std::fs::symlink_metadata(out).map_err(|e| format!("{}: {e}", out.display()))?;
    if !m.file_type().is_dir() {
        return Err(format!("{}: must be a directory", out.display()));
    }
    let mut it = std::fs::read_dir(out).map_err(|e| format!("{}: {e}", out.display()))?;
    if it.next().is_some() {
        return Err(format!("{}: must be empty", out.display()));
    }
    Ok(())
}

/// 把 `spec` 從 `url` 取到 `work` (git 的暫存區)，再把一般檔案寫到 `out`。
/// 先檢查所有項目 (路徑、mode、宣稱的大小) 再寫出；寫出途中失敗 (例如讀到的 blob 超過上限) 時可能已寫出部分檔案，
/// 由呼叫端 (core) 整個刪除輸出目錄。
pub async fn fetch(git: &Git, url: &str, spec: &Spec, work: &Path, out: &Path) -> Result<Summary, String> {
    check_out(out)?;
    let _ = std::fs::remove_dir_all(work);
    std::fs::create_dir_all(work).map_err(|e| format!("{}: {e}", work.display()))?;
    git.init(work).await?;
    git.fetch_commit(work, url, &spec.sha).await?;
    let items = git.ls_tree(work, &spec.sha, &spec.path, MAX_FILES, true).await?;
    let single_file = items.len() == 1 && !spec.path.is_empty() && items[0].path == spec.path;
    let plan = plan(&spec.path, items, true)?;
    let mut bytes = 0;
    for (rel, id, exec) in &plan {
        let data = git.blob(work, id, MAX_FILE_BYTES).await?;
        bytes += data.len() as u64;
        if bytes > MAX_TOTAL_BYTES {
            return Err(format!("larger than {MAX_TOTAL_BYTES} bytes in total"));
        }
        write_file(out, rel, &data, *exec)?;
    }
    Ok(Summary {
        files: plan.len(),
        bytes,
        single_file,
    })
}

/// 項目 → (相對於 `path` 的路徑, 物件 id, 可執行)。路徑本身是一個檔案時，相對路徑為檔名。
/// `sized` 為否時還不知道大小 (內容還沒下載)，只檢查其他規則。GitLab 來源 ([`crate::files`]) 共用
pub(crate) fn plan(
    path: &str,
    items: Vec<crate::git::TreeItem>,
    sized: bool,
) -> Result<Vec<(String, String, bool)>, String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for it in items {
        let rel = if path.is_empty() {
            it.path.clone()
        } else if it.path == path {
            it.path.rsplit('/').next().unwrap_or_default().to_string()
        } else if let Some(r) = it.path.strip_prefix(&format!("{path}/")) {
            r.to_string()
        } else {
            return Err(format!("unexpected path {:?}", crate::clean(&it.path, 200, true)));
        };
        if rel.split('/').count() > MAX_DEPTH {
            return Err(format!(
                "{} is nested deeper than {MAX_DEPTH} levels",
                crate::clean(&rel, 200, true)
            ));
        }
        if !valid_rel(&rel) {
            return Err(format!("unsafe path {:?}", crate::clean(&it.path, 200, true)));
        }
        let exec = match it.mode.as_str() {
            "100644" => false,
            "100755" => true,
            "120000" => return Err(format!("symlinks are not supported: {}", crate::clean(&rel, 200, true))),
            "160000" => {
                return Err(format!(
                    "submodules are not supported: {}",
                    crate::clean(&rel, 200, true)
                ));
            }
            _ => return Err(format!("unsupported entry: {}", crate::clean(&rel, 200, true))),
        };
        let size = if sized { it.size.ok_or("missing file size")? } else { 0 };
        if size > MAX_FILE_BYTES {
            return Err(format!(
                "{} is larger than {MAX_FILE_BYTES} bytes",
                crate::clean(&rel, 200, true)
            ));
        }
        total += size;
        if total > MAX_TOTAL_BYTES {
            return Err(format!("larger than {MAX_TOTAL_BYTES} bytes in total"));
        }
        // macOS (APFS) 不分大小寫：`A.md` 與 `a.md` 會互相覆蓋
        if !seen.insert(rel.to_lowercase()) {
            return Err(format!("paths differ only in case: {}", crate::clean(&rel, 200, true)));
        }
        out.push((rel, it.id, exec));
    }
    if out.is_empty() {
        return Err("no files at that path".into());
    }
    // 檔案與目錄同名 (`a` 與 `a/b`)：git tree 不會出現，仍然拒絕；只差大小寫的目錄在 macOS 會混在一起
    let mut dirs: HashMap<String, &str> = HashMap::new();
    for (rel, _, _) in &out {
        for (end, _) in rel.match_indices('/') {
            let dir = &rel[..end];
            let key = dir.to_lowercase();
            if seen.contains(&key) {
                return Err(format!(
                    "a file and a folder share a name: {}",
                    crate::clean(dir, 200, true)
                ));
            }
            if *dirs.entry(key).or_insert(dir) != dir {
                return Err(format!("paths differ only in case: {}", crate::clean(dir, 200, true)));
            }
        }
    }
    Ok(out)
}

/// 在 `out` 底下建立 `rel` (新檔；途中的每一層都必須是本程序建立的目錄，不跟隨 symlink)
fn write_file(out: &Path, rel: &str, data: &[u8], exec: bool) -> Result<(), String> {
    let mut dir = out.to_path_buf();
    let parts: Vec<&str> = rel.split('/').collect();
    let (name, dirs) = parts.split_last().ok_or("empty path")?;
    for d in dirs {
        dir.push(d);
        match std::fs::symlink_metadata(&dir) {
            Ok(m) if m.file_type().is_dir() => {}
            Ok(_) => return Err(format!("{}: not a directory", dir.display())),
            Err(_) => std::fs::create_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?,
        }
    }
    let path = dir.join(name);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(if exec { 0o755 } else { 0o644 });
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(crate::dirfd::NOFOLLOW);
    }
    let _ = exec;
    let mut f = opts.open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    f.write_all(data).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::TreeItem;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    fn refs() -> Vec<(String, String)> {
        let r = |c: char, n: &str| (c.to_string().repeat(40), n.to_string());
        vec![
            r('a', "HEAD"),
            r('a', "refs/heads/main"),
            r('b', "refs/heads/feature/x"),
            r('e', "refs/heads/feature"),
            // annotated tag：以 ^{} 指向的 commit 為準
            r('9', "refs/tags/v1"),
            r('c', "refs/tags/v1^{}"),
            r('d', "refs/tags/v2"),
            // 與 tag 同名的分支：分支優先
            r('f', "refs/heads/v2"),
            ("not-a-sha".into(), "refs/heads/bad".into()),
        ]
    }

    #[test]
    fn refs_resolve_to_commits() {
        let x = |c: char| c.to_string().repeat(40);
        for (rest, sha, path) in [
            ("", x('a'), ""),
            ("HEAD/skills/a", x('a'), "skills/a"),
            ("main", x('a'), ""),
            // 名稱最長的優先：feature/x 而不是 feature
            ("feature/x/skills/a", x('b'), "skills/a"),
            ("feature/y", x('e'), "y"),
            ("v1/p", x('c'), "p"),
            ("v2", x('f'), ""),
            (&format!("{SHA}/a"), SHA.to_string(), "a"),
        ] {
            assert_eq!(resolve_ref(&refs(), rest).unwrap(), (sha, path.to_string()), "{rest}");
        }
        for bad in [
            "bad",
            "nope",
            "refs/heads/main",
            "main/../x",
            "main//x",
            "-x",
            "main/a b",
            "x.lock",
            "%2e%2e",
        ] {
            assert!(resolve_ref(&refs(), bad).is_err(), "{bad}");
        }
        assert!(resolve_ref(&[], "").is_err(), "no HEAD");
    }

    /// 短 SHA：同名的分支、tag 優先；否則只對到唯一的 ref tip；大寫、太短、對到多個或都不是 tip 時錯誤並說明要完整 SHA
    #[test]
    fn short_shas_resolve_only_to_unique_tips() {
        let x = |c: char| c.to_string().repeat(40);
        let mut r = refs();
        r.push(("ddd1234".to_string() + &"0".repeat(33), "refs/heads/ddd1234".into()));
        r.push(("ab12345".to_string() + &"1".repeat(33), "refs/heads/z1".into()));
        r.push(("ab12345".to_string() + &"2".repeat(33), "refs/heads/z2".into()));
        // 7 位 a：main 與 HEAD 是同一個 commit (去重後唯一)
        assert_eq!(resolve_ref(&r, "aaaaaaa/skills").unwrap(), (x('a'), "skills".into()));
        assert_eq!(resolve_ref(&r, &"b".repeat(39)).unwrap(), (x('b'), "".into()));
        // 同名的分支優先 (不是以它為前綴的 commit)
        assert_eq!(
            resolve_ref(&r, "ddd1234").unwrap().0,
            "ddd1234".to_string() + &"0".repeat(33)
        );
        for bad in ["ab12345", "1234567", "AAAAAAA", "aaaaaa", "aaaaaaz"] {
            let e = resolve_ref(&r, bad).unwrap_err();
            assert!(e.contains("full") && e.contains("SHA"), "{bad}: {e}");
        }
        assert_eq!(short_sha("a1b2c3d/x/y"), Some(("a1b2c3d".into(), "x/y".into())));
        for no in ["main", "a1b2c3", &"a".repeat(40), "A1B2C3D", "a1b2c3g"] {
            assert_eq!(short_sha(no), None, "{no}");
        }
    }

    #[test]
    fn targets_are_pinned_or_refs() {
        assert_eq!(
            Target::parse(&format!("o/r@{SHA}/a")).unwrap(),
            Target::Pinned(Spec::parse(&format!("o/r@{SHA}/a")).unwrap())
        );
        assert_eq!(
            Target::parse("o/r:main/skills/a/").unwrap(),
            Target::Ref {
                owner: "o".into(),
                repo: "r".into(),
                rest: "main/skills/a".into()
            }
        );
        assert!(matches!(Target::parse("o/r:").unwrap(), Target::Ref { rest, .. } if rest.is_empty()));
        for bad in [
            "o:main",
            "-o/r:main",
            "o/.r:main",
            "o/r:../x",
            "o/r:main/../x",
            "o/r:a:b",
            "o/r@main",
            "o/r",
        ] {
            assert!(Target::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn specs() {
        let s = Spec::parse(&format!("anthropics/skills@{SHA}/skills/pdf")).unwrap();
        assert_eq!(
            (s.owner.as_str(), s.repo.as_str(), s.path.as_str()),
            ("anthropics", "skills", "skills/pdf")
        );
        assert_eq!(s.url(), "https://github.com/anthropics/skills.git");
        assert_eq!(Spec::parse(&format!("a/b.c_d-e@{SHA}")).unwrap().path, "");
        assert_eq!(Spec::parse(&format!("a/b@{SHA}/x/")).unwrap().path, "x");
        for bad in [
            format!("a/b@{}", &SHA[..39]),
            format!("a/b@{}", SHA.to_uppercase()),
            "a/b@main".to_string(),
            "a/b@v1.0".to_string(),
            format!("a/b{SHA}"),
            format!("ab@{SHA}"),
            format!("-a/b@{SHA}"),
            format!("a-/b@{SHA}"),
            format!("a/.git@{SHA}"),
            format!("a/../b@{SHA}"),
            format!("a/b/c@{SHA}"),
            format!("a b/c@{SHA}"),
            format!("a/b@{SHA}/../x"),
            format!("a/b@{SHA}/x/../../y"),
            format!("a/b@{SHA}//x"),
            format!("a/b@{SHA}/./x"),
            format!("a/b@{SHA}/x\\y"),
            format!("a/b@{SHA}/x\u{202E}y"),
            format!("a/b@{SHA}/x\ny"),
            format!("evil.example/b@{SHA}"),
            format!("a/b@{SHA}@x"),
            format!("https://github.com/a/b@{SHA}"),
        ] {
            assert!(Spec::parse(&bad).is_err(), "{bad:?}");
        }
    }

    fn item(mode: &str, path: &str, size: u64) -> TreeItem {
        TreeItem {
            mode: mode.into(),
            id: SHA.into(),
            size: Some(size),
            path: path.into(),
        }
    }

    #[test]
    fn plans_reject_symlinks_submodules_case_collisions_and_limits() {
        let spec = Spec::parse(&format!("a/b@{SHA}/skills/pdf")).unwrap();
        let ok = plan(
            &spec.path,
            vec![
                item("100644", "skills/pdf/SKILL.md", 3),
                item("100755", "skills/pdf/bin/run.sh", 5),
            ],
            true,
        )
        .unwrap();
        assert_eq!(
            ok.iter().map(|(r, _, x)| (r.as_str(), *x)).collect::<Vec<_>>(),
            [("SKILL.md", false), ("bin/run.sh", true)]
        );
        // 單一檔案
        let one = Spec::parse(&format!("a/b@{SHA}/rules/style.md")).unwrap();
        assert_eq!(
            plan(&one.path, vec![item("100644", "rules/style.md", 1)], true).unwrap()[0].0,
            "style.md"
        );
        // 還沒下載內容：沒有大小，其他規則照樣檢查；要大小時不能沒有
        let unsized_item = |mode: &str| {
            let mut i = item(mode, "skills/pdf/x", 1);
            i.size = None;
            vec![i]
        };
        assert_eq!(plan(&spec.path, unsized_item("100644"), false).unwrap().len(), 1);
        assert!(
            plan(&spec.path, unsized_item("120000"), false)
                .unwrap_err()
                .contains("symlinks")
        );
        assert!(plan(&spec.path, unsized_item("100644"), true).is_err());
        for (items, why) in [
            (vec![item("120000", "skills/pdf/link", 10)], "symlinks"),
            (vec![item("160000", "skills/pdf/sub", 0)], "submodules"),
            (vec![item("040000", "skills/pdf/d", 0)], "unsupported"),
            (
                vec![
                    item("100644", "skills/pdf/A.md", 1),
                    item("100644", "skills/pdf/a.md", 1),
                ],
                "only in case",
            ),
            (vec![item("100644", "skills/pdf/x", MAX_FILE_BYTES + 1)], "larger than"),
            (
                (0..=MAX_TOTAL_BYTES / MAX_FILE_BYTES)
                    .map(|i| item("100644", &format!("skills/pdf/{i}"), MAX_FILE_BYTES))
                    .collect(),
                "in total",
            ),
            (vec![item("100644", "skills/pdfx/SKILL.md", 1)], "unexpected path"),
            (vec![item("100644", "skills/pdf/a\u{200B}b", 1)], "unsafe path"),
            (
                vec![item("100644", "skills/pdf/D/a", 1), item("100644", "skills/pdf/d/b", 1)],
                "only in case",
            ),
            (
                vec![item("100644", "skills/pdf/D", 1), item("100644", "skills/pdf/d/x", 1)],
                "share a name",
            ),
            (vec![], "no files"),
        ] {
            let e = plan(&spec.path, items, true).unwrap_err();
            assert!(e.contains(why), "{why}: {e}");
        }
        let deep = format!("skills/pdf/{}", vec!["d"; MAX_DEPTH + 1].join("/"));
        assert!(
            plan(&spec.path, vec![item("100644", &deep, 1)], true)
                .unwrap_err()
                .contains("nested deeper than 32 levels")
        );
    }

    #[test]
    fn output_must_be_an_empty_directory_and_writes_do_not_follow_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("out");
        std::fs::create_dir(&out).unwrap();
        assert!(check_out(&out).is_ok());
        write_file(&out, "a/b.md", b"x", false).unwrap();
        assert!(check_out(&out).unwrap_err().contains("empty"));
        assert!(write_file(&out, "a/b.md", b"y", false).is_err(), "never overwrite");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            write_file(&out, "run.sh", b"#!/bin/sh", true).unwrap();
            let mode = std::fs::metadata(out.join("run.sh")).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o755);
            let elsewhere = tmp.path().join("elsewhere");
            std::fs::create_dir(&elsewhere).unwrap();
            std::os::unix::fs::symlink(&elsewhere, out.join("l")).unwrap();
            assert!(write_file(&out, "l/x", b"x", false).is_err());
            std::os::unix::fs::symlink(elsewhere.join("f"), out.join("f")).unwrap();
            assert!(write_file(&out, "f", b"x", false).is_err());
            assert!(!elsewhere.join("x").exists() && !elsewhere.join("f").exists());
            let link = tmp.path().join("link");
            std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
            assert!(check_out(&link).is_err(), "out is a symlink");
        }
    }
}

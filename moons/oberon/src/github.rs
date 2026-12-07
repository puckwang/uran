//! GitHub connector (`oberon-github` 容器)：以 commit SHA 取得公開 repo 的一個子目錄，寫到輸出目錄。
//!
//! - 不持有任何 token；只經 egress-github 連 `github.com` (Squid 白名單只有這個 host)
//! - core 以 `compose run --rm oberon-github github-fetch <owner>/<repo>@<sha>[/<path>]` 執行，每次一個容器
//! - 只寫出一般檔案 (保留可執行位元)：symlink、submodule、非 UTF-8 或不安全的路徑、大小寫衝突、超過上限一律整個拒絕
//! - 內容不檢查 (skill、rule、plugin 由 core 列出並經使用者確認才寫入 Claude 設定)

use std::collections::HashSet;
use std::io::Write;
use std::path::Path;

use crate::git::{Git, valid_sha};

/// 唯一連線的 host
pub const HOST: &str = "github.com";
/// 檔案數、單檔、總大小、目錄層數的上限
pub const MAX_FILES: usize = 4096;
pub const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_DEPTH: usize = 16;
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

/// 寫出的結果
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub files: usize,
    pub bytes: u64,
    /// `spec.path` 本身是一個檔案 (不是目錄)
    pub single_file: bool,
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
    let items = git.ls_tree(work, &spec.sha, &spec.path, MAX_FILES).await?;
    let single_file = items.len() == 1 && !spec.path.is_empty() && items[0].path == spec.path;
    let plan = plan(spec, items)?;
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

/// 項目 → (相對於 `spec.path` 的路徑, 物件 id, 可執行)。路徑本身是一個檔案時，相對路徑為檔名。
fn plan(spec: &Spec, items: Vec<crate::git::TreeItem>) -> Result<Vec<(String, String, bool)>, String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for it in items {
        let rel = if spec.path.is_empty() {
            it.path.clone()
        } else if it.path == spec.path {
            it.path.rsplit('/').next().unwrap_or_default().to_string()
        } else if let Some(r) = it.path.strip_prefix(&format!("{}/", spec.path)) {
            r.to_string()
        } else {
            return Err(format!("unexpected path {:?}", crate::clean(&it.path, 200, true)));
        };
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
        let size = it.size.ok_or("missing file size")?;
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
    // 檔案與目錄同名 (`a` 與 `a/b`)：git tree 不會出現，仍然拒絕
    for (rel, _, _) in &out {
        let mut prefix = String::new();
        for c in rel
            .split('/')
            .collect::<Vec<_>>()
            .split_last()
            .map(|(_, d)| d)
            .unwrap_or(&[])
        {
            prefix.push_str(c);
            if seen.contains(&prefix.to_lowercase()) {
                return Err(format!(
                    "a file and a folder share a name: {}",
                    crate::clean(&prefix, 200, true)
                ));
            }
            prefix.push('/');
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
            &spec,
            vec![
                item("100644", "skills/pdf/SKILL.md", 3),
                item("100755", "skills/pdf/bin/run.sh", 5),
            ],
        )
        .unwrap();
        assert_eq!(
            ok.iter().map(|(r, _, x)| (r.as_str(), *x)).collect::<Vec<_>>(),
            [("SKILL.md", false), ("bin/run.sh", true)]
        );
        // 單一檔案
        let one = Spec::parse(&format!("a/b@{SHA}/rules/style.md")).unwrap();
        assert_eq!(
            plan(&one, vec![item("100644", "rules/style.md", 1)]).unwrap()[0].0,
            "style.md"
        );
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
                vec![item("100644", "skills/pdf/D", 1), item("100644", "skills/pdf/d/x", 1)],
                "share a name",
            ),
            (vec![], "no files"),
        ] {
            let e = plan(&spec, items).unwrap_err();
            assert!(e.contains(why), "{why}: {e}");
        }
        let deep = format!("skills/pdf/{}", vec!["d"; MAX_DEPTH + 1].join("/"));
        assert!(
            plan(&spec, vec![item("100644", &deep, 1)])
                .unwrap_err()
                .contains("unsafe path")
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

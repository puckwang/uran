//! 取出 MR 或 push 改到的 lockfile，交給 cressida 檢查 (`moons/cressida`；這裡不解析內容)。
//!
//! 內容可能比控制通道的一行大：寫在私有的暫存目錄，控制通道只回傳隨機的 id，
//! core 再以 `exec oberon lockfiles <id>` 讀走 (讀完即刪)。

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::checkout::nonce;
use crate::git::Git;

const MAX_CHANGED: usize = 20_000;
const MAX_FILES: usize = 100;
const MAX_BYTES: u64 = 48 * 1024 * 1024;
const DIR: &str = "lockfiles";
/// core 沒有來讀的檔案留多久
const KEEP: Duration = Duration::from_secs(600);

/// 檔名是 cressida 讀得懂的 lockfile (`moons/cressida/src/lockfile.rs` 的 `Kind::of`；兩邊的測試用同一份清單)
fn is_lockfile(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    const NAMES: [&str; 13] = [
        "package-lock.json",
        "npm-shrinkwrap.json",
        "yarn.lock",
        "pnpm-lock.yaml",
        "bun.lock",
        "cargo.lock",
        "uv.lock",
        "poetry.lock",
        "pdm.lock",
        "pipfile.lock",
        "packages.lock.json",
        "directory.packages.props",
        "packages.config",
    ];
    NAMES.contains(&name.as_str())
        || [".csproj", ".fsproj", ".vbproj"].iter().any(|s| name.ends_with(s))
        || (name.starts_with("requirements") && name.ends_with(".txt"))
}

/// `base`..`head` 改到的 lockfile。沒有時是 `None`；讀不到時是 `{"error": …}` (不當成沒有)
pub async fn collect(git: &Git, repo: &Path, stage: &Path, base: &str, head: &str) -> Option<Value> {
    match run(git, repo, stage, base, head).await {
        Ok(v) => v,
        Err(e) => Some(json!({"error": crate::clean(&e, 200, true)})),
    }
}

async fn run(git: &Git, repo: &Path, stage: &Path, base: &str, head: &str) -> Result<Option<Value>, String> {
    let changed = git.changed_blobs(repo, base, head, MAX_CHANGED).await?;
    // 換成 symlink 或 submodule 的 lockfile：不跟隨，但要說出來 (套件管理工具會跟著讀)
    let links: Vec<&String> = changed.unread.iter().filter(|p| is_lockfile(p)).collect();
    let files: Vec<(String, String)> = changed.blobs.into_iter().filter(|(p, _)| is_lockfile(p)).collect();
    if files.is_empty() && links.is_empty() {
        return Ok(None);
    }
    if files.len() + links.len() > MAX_FILES {
        return Err(format!("more than {MAX_FILES} changed lockfiles"));
    }
    let dir = stage.join(DIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("stage: {e}"))?;
    remove_old(&dir);
    let id = format!("{}{}", nonce(), nonce());
    let tmp = dir.join(format!("{id}.tmp"));
    std::fs::create_dir(&tmp).map_err(|e| format!("stage: {e}"))?;
    let mut ids: Vec<String> = files.iter().map(|(_, id)| id.clone()).collect();
    ids.extend(files.iter().filter_map(|(p, _)| changed.before.get(p).cloned()));
    let blobs = match ids.is_empty() {
        true => Ok(Vec::new()),
        false => git.blobs_with(repo, &tmp, &ids, MAX_BYTES).await,
    };
    let _ = std::fs::remove_dir_all(&tmp);
    let mut blobs = blobs?.into_iter().map(|b| String::from_utf8_lossy(&b).into_owned());
    let new: Vec<String> = blobs.by_ref().take(files.len()).collect();
    let mut out: Vec<Value> = links
        .iter()
        .map(|p| json!({"path": p, "skipped": "a symlink, submodule or unreadable path, not read"}))
        .collect();
    for ((path, _), new) in files.iter().zip(new) {
        let old = changed.before.contains_key(path).then(|| blobs.next()).flatten();
        // npm：與同一個目錄的 package.json 比對直接相依。沒有或讀不到時不比對
        let manifest = match path.to_ascii_lowercase().ends_with("package-lock.json") {
            true => {
                let at = path.rsplit_once('/').map_or(String::new(), |(d, _)| format!("{d}/"));
                git.show(repo, &format!("{head}:{at}package.json")).await.ok()
            }
            false => None,
        };
        out.push(json!({"path": path, "old": old, "new": new, "manifest": manifest}));
    }
    std::fs::write(dir.join(format!("{id}.json")), json!(out).to_string()).map_err(|e| format!("stage: {e}"))?;
    Ok(Some(json!({"id": id, "count": out.len()})))
}

fn remove_old(dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().unwrap_or_default() > KEEP);
        if old {
            let _ = if e.path().is_dir() {
                std::fs::remove_dir_all(e.path())
            } else {
                std::fs::remove_file(e.path())
            };
        }
    }
}

/// 讀走 [`collect`] 寫的檔案
pub fn take(stage: &Path, id: &str) -> Result<Vec<u8>, String> {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid id".into());
    }
    let file: PathBuf = stage.join(DIR).join(format!("{id}.json"));
    let out = std::fs::read(&file).map_err(|_| "no such lockfiles".to_string())?;
    let _ = std::fs::remove_file(file);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(dir: &Path, args: &[&str]) -> String {
        let o = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(o.status.success(), "{args:?}");
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    #[test]
    fn names() {
        for p in [
            "a/package-lock.json",
            "Cargo.lock",
            "x/App.CSPROJ",
            "requirements-dev.txt",
        ] {
            assert!(is_lockfile(p), "{p}");
        }
        for p in [
            "package.json",
            "Cargo.lock/x.md",
            "my-requirements.txt",
            "yarn.lock.bak",
        ] {
            assert!(!is_lockfile(p), "{p}");
        }
    }

    #[tokio::test]
    async fn collects_old_and_new_once() {
        let tmp = tempfile::tempdir().unwrap();
        let (repo, stage) = (tmp.path().join("r"), tmp.path().join("s"));
        std::fs::create_dir_all(repo.join("web")).unwrap();
        sh(&repo, &["init", "-q"]);
        let write = |f: &str, t: &str| std::fs::write(repo.join(f), t).unwrap();
        let commit = || {
            sh(&repo, &["add", "-A"]);
            sh(&repo, &["commit", "-q", "-m", "x"]);
            sh(&repo, &["rev-parse", "HEAD"])
        };
        write("web/package-lock.json", "old");
        write("web/package.json", "{}");
        write("yarn.lock", "gone");
        let base = commit();
        write("web/package-lock.json", "new");
        write("Cargo.lock", "added");
        write("readme.md", "x");
        std::fs::remove_file(repo.join("yarn.lock")).unwrap();
        // symlink 不跟隨，但要說出來
        std::os::unix::fs::symlink("/etc/passwd", repo.join("uv.lock")).unwrap();
        // 不是 UTF-8 的路徑
        use std::os::unix::ffi::OsStrExt;
        let odd = repo.join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
        std::fs::create_dir(&odd).unwrap();
        std::fs::write(odd.join("requirements.txt"), "x").unwrap();
        let head = commit();
        let git = Git::FILE_FOR_TESTS;
        let out = collect(&git, &repo, &stage, &base, &head).await.unwrap();
        assert_eq!(out["count"], 4, "{out}");
        let id = out["id"].as_str().unwrap();
        let got: Value = serde_json::from_slice(&take(&stage, id).unwrap()).unwrap();
        assert_eq!(
            got,
            json!([
                {"path": "caf\u{fffd}/requirements.txt", "skipped": "a symlink, submodule or unreadable path, not read"},
                {"path": "uv.lock", "skipped": "a symlink, submodule or unreadable path, not read"},
                {"path": "Cargo.lock", "old": null, "new": "added", "manifest": null},
                {"path": "web/package-lock.json", "old": "old", "new": "new", "manifest": "{}"}
            ])
        );
        assert!(take(&stage, id).is_err(), "只能讀一次");
        for bad in ["", "../x", &format!("../{}", &id[3..]), &id[1..]] {
            assert!(take(&stage, bad).is_err(), "{bad}");
        }
        assert!(collect(&git, &repo, &stage, &head, &head).await.is_none());
        // 讀不到：不當成沒有改到
        assert!(collect(&git, &repo, &stage, &"0".repeat(40), &head).await.unwrap()["error"].is_string());
    }
}

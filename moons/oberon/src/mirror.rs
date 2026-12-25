//! 唯讀 mirror：每個專案一個 bare repo `<mirrors>/<project_id>.git` (容器內 `/mirrors`；oberon 可寫、agent 唯讀，
//! 兩邊路徑相同)。agent 的 repo 以 `objects/info/alternates` 借用它的物件，`origin` 指向它。
//!
//! - 只有 oberon 更新 (以 [`Git`] 的隔離設定 fetch GitLab)；同一個 mirror 以 [`Mirrors::lock`] 序列化
//! - agent 的 repo 依賴這裡的物件：物件不 prune、不 gc (`gc.auto=0`、`gc.pruneExpire=never`)；fetch 時只 prune ref
//!   (上游刪除的分支 ref 跟著刪除，物件保留)
//! - mirror 本身不可再有 alternates (物件只在這裡)

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::git::Git;

/// mirror 建立時寫入、之後每次使用都檢查的設定：物件永不刪除
const CONFIG: [(&str, &str); 5] = [
    ("gc.auto", "0"),
    ("gc.pruneExpire", "never"),
    ("maintenance.auto", "false"),
    ("fetch.pruneTags", "false"),
    ("core.logAllRefUpdates", "false"),
];
/// 建立時另外寫入、不檢查的設定：上游刪除的分支 ref 跟著刪除 (只刪 ref)。oberon 的 fetch 一律明確帶 `--prune`
/// ([`Git::fetch_mirror`])，所以舊版建立的 mirror (`fetch.prune=false`) 也照樣使用
const CREATE_ONLY: [(&str, &str); 1] = [("fetch.prune", "true")];

pub struct Mirrors {
    root: PathBuf,
    locks: std::sync::Mutex<HashMap<u64, Arc<Mutex<()>>>>,
}

/// 路徑存在且是目錄 (不是 symlink)。
pub fn plain_dir(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_dir())
}

/// mirror 的物件只在它自己裡面：`objects` 是目錄 (不是 symlink)，沒有 alternates、`http-alternates`、`commondir`。
pub fn self_contained(mirror: &Path) -> Result<(), String> {
    if !plain_dir(mirror) || !plain_dir(&mirror.join("objects")) {
        return Err("the mirror is not a directory (or is a symlink)".into());
    }
    for bad in ["objects/info/alternates", "objects/info/http-alternates", "commondir"] {
        if std::fs::symlink_metadata(mirror.join(bad)).is_ok() {
            return Err(format!("the mirror has {bad}"));
        }
    }
    Ok(())
}

/// 已存在的 mirror 是 oberon 建立的：bare repo (沒有 `.git`、`HEAD` 是一般檔案、`refs` 是目錄)，`config` 有
/// `core.bare = true` 與 [`CONFIG`] 的每一項。其他 (例如被寫成工作目錄、只有 `objects/` 的目錄) 一律拒絕
/// (fail closed)，需由使用者移除後重建。
pub fn made_by_oberon(mirror: &Path) -> Result<(), String> {
    let regular =
        |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file() && m.len() <= 64 * 1024);
    let ok = std::fs::symlink_metadata(mirror.join(".git")).is_err()
        && regular(&mirror.join("HEAD"))
        && plain_dir(&mirror.join("refs"))
        && regular(&mirror.join("config"))
        && std::fs::read(mirror.join("config")).is_ok_and(|text| {
            let values = config_values(&String::from_utf8_lossy(&text));
            let has = |k: &str, v: &str| {
                values
                    .iter()
                    .rev()
                    .find(|(key, _)| key.eq_ignore_ascii_case(k))
                    .is_some_and(|(_, x)| x == v)
            };
            has("core.bare", "true") && CONFIG.iter().all(|(k, v)| has(k, v))
        });
    if ok {
        return Ok(());
    }
    let named = |p: Option<&Path>| {
        p.and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    // 容器內與主機的資料夾同名 (`mirrors`、`mirrors-github`)
    let (name, root) = (named(Some(mirror)), named(mirror.parent()));
    Err(format!(
        "the mirror {name} was not created by oberon (not a bare repository with oberon's settings); \
         remove ~/.uran/{root}/{name} on the host and retry"
    ))
}

/// 最小的 git config 解析：`[section]` 下的 `key = value` 為 (`section.key`, value)；子 section、引號等其他寫法略過。
fn config_values(text: &str) -> Vec<(String, String)> {
    let (mut section, mut out) = (None::<String>, Vec::new());
    for raw in text.lines() {
        let line = raw.trim();
        if let Some(rest) = line.strip_prefix('[') {
            section = rest
                .strip_suffix(']')
                .filter(|n| n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
                .map(str::to_string);
            continue;
        }
        if let (Some(sec), Some((k, v))) = (&section, line.split_once('=')) {
            out.push((format!("{sec}.{}", k.trim()), v.trim().to_string()));
        }
    }
    out
}

/// 刪除中斷的 git (逾時、容器停止、磁碟滿) 留下的暫存 pack、物件與 lock：git 不會自己清，每次重試多占一份磁碟，
/// 殘留的 lock 讓之後的 fetch 一直失敗。只由持有 [`Mirrors::lock`] 的呼叫端執行 (oberon 是唯一的寫入者，
/// 沒有 git 正在寫這個 mirror)；不跟隨 symlink，刪不掉只記 log
fn remove_leftovers(mirror: &Path) {
    fn walk(dir: &Path, stale: &dyn Fn(&str) -> bool, depth: usize) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let Ok(ty) = e.file_type() else { continue };
            if ty.is_dir() {
                if depth > 0 {
                    walk(&e.path(), stale, depth - 1);
                }
            } else if e.file_name().to_str().is_some_and(stale)
                && let Err(err) = std::fs::remove_file(e.path())
            {
                eprintln!("oberon: {}: {err}", e.path().display());
            }
        }
    }
    let lock = |n: &str| n.ends_with(".lock");
    walk(mirror, &|n| lock(n) || n == "packed-refs.new", 0);
    // 分支名稱的任何一段都不能以 `.lock` 結尾 (git 的規則)：一定是 lock 檔。深度不超過 ref 名稱的上限
    walk(&mirror.join("refs"), &lock, 256);
    // `tmp_pack_*`、`tmp_idx_*` (fetch)、`.tmp-<pid>-*` (repack)、`<xx>/tmp_obj_*`
    walk(
        &mirror.join("objects"),
        &|n| n.starts_with("tmp_") || n.starts_with(".tmp-"),
        1,
    );
}

/// mirror 在不分大小寫的檔案系統 (`git init` 偵測後寫入 `core.ignorecase`，例如 macOS) 時，只差大小寫的分支共用一個
/// ref 檔而更新失敗：git 的錯誤看不出原因，補上說明
pub fn case_hint(mirror: &Path, e: String) -> String {
    let ignore_case = || {
        std::fs::read(mirror.join("config")).is_ok_and(|text| {
            config_values(&String::from_utf8_lossy(&text))
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("core.ignorecase") && v == "true")
        })
    };
    if (e.contains("cannot lock ref") || e.contains("case-insensitive")) && ignore_case() {
        return format!(
            "{e}; the host file system is case-insensitive: branches that differ only in case cannot be fetched, rename or delete one on GitLab"
        );
    }
    e
}

/// 刪除前 mirror 至少要閒置的時間 (最後一次 fetch 之後)
pub const REMOVE_IDLE: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// 最後一次 fetch 的時間 (`FETCH_HEAD`；沒有時 `packed-refs`、`HEAD` 的修改時間)
fn last_fetch(mirror: &Path) -> Option<std::time::SystemTime> {
    ["FETCH_HEAD", "packed-refs", "HEAD"].iter().find_map(|f| {
        std::fs::symlink_metadata(mirror.join(f))
            .and_then(|m| m.modified())
            .ok()
    })
}

impl Mirrors {
    /// `root`：絕對路徑 (容器內 `/mirrors`)
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            locks: Default::default(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn path(&self, id: u64) -> PathBuf {
        self.root.join(format!("{id}.git"))
    }

    /// agent repo 的 `remote.origin.url`
    pub fn origin(&self, id: u64) -> String {
        self.path(id).display().to_string()
    }

    /// agent repo 的 `objects/info/alternates` (唯一的一行)
    pub fn alternate(&self, id: u64) -> String {
        format!("{}/objects", self.origin(id))
    }

    /// 同一個 mirror 同時只有一個 fetch (與交付)。
    pub async fn lock(&self, id: u64) -> OwnedMutexGuard<()> {
        let m = self
            .locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(id)
            .or_default()
            .clone();
        m.lock_owned().await
    }

    /// 刪除 mirror (WebUI 的「設定 → 維護」；core 已確認沒有登記的 repo 用它)。持有 lock 後再檢查：
    /// 不是 oberon 建立的拒絕；[`REMOVE_IDLE`] 內有 fetch (交付) 的拒絕 (core 確認後才開始的 clone 也擋下)。
    /// 先改名再刪 (中途失敗不留下半個 mirror 被當成可用；留下的由重試或 [`Mirrors::sweep`] 清掉)。回傳是否刪了東西
    pub async fn remove(&self, id: u64, now: std::time::SystemTime) -> Result<bool, String> {
        if id == 0 {
            return Err("invalid project".into());
        }
        let _guard = self.lock(id).await;
        let path = self.path(id);
        let gone = self.root.join(format!(".gone-{id}"));
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.file_type().is_dir() => {}
            Ok(_) => return Err(format!("mirror {id} is not a directory")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // 上次刪到一半留下的 (remove_dir_all 不跟隨 symlink)
                return match std::fs::remove_dir_all(&gone) {
                    Ok(()) => Ok(true),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
                    Err(e) => Err(format!("mirror {id}: {e}")),
                };
            }
            Err(e) => return Err(format!("mirror {id}: {e}")),
        }
        made_by_oberon(&path)?;
        if let Some(t) = last_fetch(&path)
            && now.duration_since(t).map_or(true, |d| d < REMOVE_IDLE)
        {
            return Err(format!(
                "mirror {id} was used in the last {} minutes; try again later",
                REMOVE_IDLE.as_secs() / 60
            ));
        }
        let _ = std::fs::remove_dir_all(&gone);
        std::fs::rename(&path, &gone).map_err(|e| format!("mirror {id}: {e}"))?;
        std::fs::remove_dir_all(&gone).map_err(|e| format!("mirror {id}: {e}"))?;
        Ok(true)
    }

    /// 清掉刪除到一半留下的 `.gone-<id>` (刪除途中容器停止)；oberon 啟動時執行一次。其他名稱不動，失敗只記 log
    pub async fn sweep(&self) {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return;
        };
        let ids: Vec<u64> = entries
            .flatten()
            .filter_map(|e| {
                let id = e.file_name().to_str()?.strip_prefix(".gone-")?.parse().ok()?;
                (e.file_name().to_str() == Some(format!(".gone-{id}").as_str())).then_some(id)
            })
            .collect();
        for id in ids {
            let _guard = self.lock(id).await;
            let gone = self.root.join(format!(".gone-{id}"));
            // 可能有數 GB，不佔用非同步的執行緒
            let done = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(gone)).await;
            if let Ok(Err(e)) = done
                && e.kind() != std::io::ErrorKind::NotFound
            {
                eprintln!("oberon: mirror {id}: {e}");
            }
        }
    }

    /// mirror 的路徑；不存在時建立 (先在 `.new-<id>` 初始化，完成後才改名，避免留下半成品)。
    /// 呼叫端持有 [`Mirrors::lock`]。
    pub async fn ensure(&self, git: &Git, id: u64) -> Result<PathBuf, String> {
        if id == 0 {
            return Err("invalid project".into());
        }
        if !self.root.is_absolute() || !plain_dir(&self.root) {
            return Err("the mirrors directory is missing".into());
        }
        let path = self.path(id);
        match std::fs::symlink_metadata(&path) {
            Ok(_) => {
                self_contained(&path)?;
                made_by_oberon(&path)?;
                remove_leftovers(&path);
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("mirror {id}: {e}")),
        }
        let tmp = self.root.join(format!(".new-{id}"));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir(&tmp).map_err(|e| format!("mirror {id}: {e}"))?;
        let res = async {
            git.init_bare(&tmp).await?;
            for (k, v) in CONFIG.into_iter().chain(CREATE_ONLY) {
                git.config(&tmp, k, v, false).await?;
            }
            std::fs::rename(&tmp, &path).map_err(|e| format!("mirror {id}: {e}"))
        }
        .await;
        if res.is_err() {
            let _ = std::fs::remove_dir_all(&tmp);
        }
        res.map(|_| path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 刪除：閒置 10 分鐘以上才刪；不存在回 false；不是 oberon 建立的、symlink、檔案拒絕 (不跟隨、不刪)；id 0 拒絕
    #[tokio::test]
    async fn mirrors_are_removed_only_when_idle_and_ours() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("m");
        std::fs::create_dir(&root).unwrap();
        let m = Mirrors::new(root.clone());
        let git = Git::FILE_FOR_TESTS;
        let p = m.ensure(&git, 7).await.unwrap();
        let now = std::time::SystemTime::now();
        let later = now + REMOVE_IDLE + std::time::Duration::from_secs(1);
        let e = m.remove(7, now).await.unwrap_err();
        assert!(e.contains("last 10 minutes"), "{e}");
        assert!(p.exists());
        assert!(m.remove(7, later).await.unwrap());
        assert!(!p.exists() && !root.join(".gone-7").exists());
        assert!(!m.remove(7, later).await.unwrap(), "already gone");
        assert!(m.remove(0, later).await.is_err());
        // 不是 oberon 建立的 (一般資料夾)：拒絕、不刪
        let other = root.join("8.git");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("keep"), "x").unwrap();
        assert!(m.remove(8, later).await.unwrap_err().contains("not created by oberon"));
        assert!(other.join("keep").exists());
        // symlink 指向別處：拒絕、不跟隨
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep"), "x").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("9.git")).unwrap();
        assert!(m.remove(9, later).await.is_err());
        assert!(outside.join("keep").exists());
        std::fs::write(root.join("10.git"), "x").unwrap();
        assert!(m.remove(10, later).await.is_err());
    }

    /// 刪除到一半留下的 `.gone-<id>`：重試或啟動時清掉；相似的名稱與 symlink 的目標不動
    #[tokio::test]
    async fn half_removed_mirrors_are_cleaned_up() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("m");
        let outside = tmp.path().join("outside");
        for d in [&root, &outside] {
            std::fs::create_dir(d).unwrap();
        }
        std::fs::write(outside.join("keep"), "x").unwrap();
        let m = Mirrors::new(root.clone());
        let now = std::time::SystemTime::now();
        let leave = |id: &str| {
            std::fs::create_dir_all(root.join(format!(".gone-{id}/objects"))).unwrap();
        };
        leave("7");
        assert!(m.remove(7, now).await.unwrap());
        assert!(!root.join(".gone-7").exists());
        assert!(!m.remove(7, now).await.unwrap());

        for id in ["7", "8", "07", "+7", "x", "7.git"] {
            leave(id);
        }
        std::os::unix::fs::symlink(&outside, root.join(".gone-9")).unwrap();
        std::fs::create_dir(root.join("7.git")).unwrap();
        m.sweep().await;
        let mut left: Vec<String> = std::fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n != ".gone-9")
            .collect();
        left.sort();
        assert_eq!(left, [".gone-+7", ".gone-07", ".gone-7.git", ".gone-x", "7.git"]);
        assert!(outside.join("keep").exists(), "symlink target untouched");
    }

    /// 中斷的 git 留下的暫存 pack、物件與 lock：下次使用前刪除；真的物件、ref 與 symlink 的目標不動
    #[tokio::test]
    async fn interrupted_fetch_leftovers_are_removed_before_use() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("m");
        let outside = tmp.path().join("outside");
        for d in [&root, &outside] {
            std::fs::create_dir(d).unwrap();
        }
        std::fs::write(outside.join("tmp_pack_x"), "x").unwrap();
        let m = Mirrors::new(root);
        let git = Git::FILE_FOR_TESTS;
        let p = m.ensure(&git, 7).await.unwrap();
        let stale = [
            "objects/pack/tmp_pack_AbC123",
            "objects/pack/tmp_idx_AbC123",
            "objects/pack/.tmp-42-pack-0123.pack",
            "objects/ab/tmp_obj_AbC123",
            "packed-refs.lock",
            "packed-refs.new",
            "HEAD.lock",
            "refs/heads/uran/fix.lock",
        ];
        let kept = [
            "objects/pack/pack-0123.pack",
            "objects/ab/cdef",
            "packed-refs",
            "refs/heads/uran/tmp_pack_x",
            "refs/heads/lock",
        ];
        for f in stale.iter().chain(&kept) {
            std::fs::create_dir_all(p.join(f).parent().unwrap()).unwrap();
            std::fs::write(p.join(f), "x").unwrap();
        }
        std::os::unix::fs::symlink(&outside, p.join("objects/cd")).unwrap();
        m.ensure(&git, 7).await.unwrap();
        for f in stale {
            assert!(!p.join(f).exists(), "{f}");
        }
        for f in kept {
            assert!(p.join(f).exists(), "{f}");
        }
        assert!(outside.join("tmp_pack_x").exists(), "symlink target untouched");
    }

    /// 只差大小寫的分支：只有 mirror 在不分大小寫的檔案系統時才補說明
    #[test]
    fn case_conflicts_are_explained_only_on_case_insensitive_hosts() {
        let tmp = tempfile::tempdir().unwrap();
        let e = || "git fetch failed: error: cannot lock ref 'refs/heads/feature/x'".to_string();
        std::fs::write(tmp.path().join("config"), "[core]\n\tbare = true\n").unwrap();
        assert_eq!(case_hint(tmp.path(), e()), e());
        std::fs::write(tmp.path().join("config"), "[core]\n\tignorecase = true\n").unwrap();
        let hint = case_hint(tmp.path(), e());
        assert!(hint.starts_with(&e()) && hint.contains("differ only in case"), "{hint}");
        assert_eq!(
            case_hint(tmp.path(), "git fetch: timed out".into()),
            "git fetch: timed out"
        );
    }

    #[tokio::test]
    async fn mirrors_are_created_once_without_gc() {
        let tmp = tempfile::tempdir().unwrap();
        let m = Mirrors::new(tmp.path().to_path_buf());
        let git = Git::FILE_FOR_TESTS;
        let p = m.ensure(&git, 7).await.unwrap();
        assert_eq!(p, tmp.path().join("7.git"));
        assert_eq!(m.alternate(7), format!("{}/7.git/objects", tmp.path().display()));
        let cfg = std::fs::read_to_string(p.join("config")).unwrap();
        for want in [
            "bare = true",
            "auto = 0",
            "pruneExpire = never",
            "prune = true",
            "pruneTags = false",
        ] {
            assert!(cfg.contains(want), "{want}: {cfg}");
        }
        assert!(!tmp.path().join(".new-7").exists());
        // 第二次沿用
        std::fs::write(p.join("marker"), "x").unwrap();
        m.ensure(&git, 7).await.unwrap();
        assert!(p.join("marker").exists());
        assert!(m.ensure(&git, 0).await.is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn tampered_mirrors_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let m = Mirrors::new(tmp.path().to_path_buf());
        let git = Git::FILE_FOR_TESTS;
        // symlink 的 mirror
        let elsewhere = tmp.path().join("elsewhere.git");
        std::fs::create_dir_all(elsewhere.join("objects")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, tmp.path().join("8.git")).unwrap();
        assert!(m.ensure(&git, 8).await.is_err());
        // nested alternates、http-alternates、commondir
        for bad in ["objects/info/alternates", "objects/info/http-alternates", "commondir"] {
            let p = m.ensure(&git, 9).await.unwrap();
            let f = p.join(bad);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, "/tmp/x\n").unwrap();
            assert!(m.ensure(&git, 9).await.unwrap_err().contains(bad), "{bad}");
            std::fs::remove_file(&f).unwrap();
        }
        // mirror 的根目錄不存在、是 symlink
        let gone = Mirrors::new(tmp.path().join("missing"));
        assert!(gone.ensure(&git, 1).await.is_err());
        std::os::unix::fs::symlink(tmp.path(), tmp.path().join("link")).unwrap();
        assert!(Mirrors::new(tmp.path().join("link")).ensure(&git, 1).await.is_err());
        assert!(Mirrors::new("relative".into()).ensure(&git, 1).await.is_err());
    }

    /// 已存在、但不是 oberon 建立的 mirror (例如被寫成一份工作目錄、只有 objects 的目錄、一般的 bare repo)：拒絕
    #[tokio::test]
    async fn foreign_mirrors_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let m = Mirrors::new(tmp.path().to_path_buf());
        let git = Git::FILE_FOR_TESTS;
        let ours = m.ensure(&git, 7).await.unwrap();
        made_by_oberon(&ours).unwrap();
        let run = |args: &[&str], dir: &Path| {
            assert!(
                std::process::Command::new("git")
                    .args(args)
                    .arg(dir)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        };
        // 工作目錄 (含 .git) 的頂層又有 objects、refs、HEAD、config (例如不受信任的 MR 內容)
        let wt = tmp.path().join("11.git");
        run(&["init", "-q"], &wt);
        std::fs::create_dir_all(wt.join("objects")).unwrap();
        std::fs::create_dir_all(wt.join("refs")).unwrap();
        std::fs::write(wt.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::copy(ours.join("config"), wt.join("config")).unwrap();
        // 只有 objects/ 的目錄
        std::fs::create_dir_all(tmp.path().join("12.git/objects")).unwrap();
        // 一般的 bare repo (沒有 oberon 的設定)
        run(&["init", "-q", "--bare"], &tmp.path().join("13.git"));
        // 設定被改掉 (gc 開啟)
        let gc = m.ensure(&git, 14).await.unwrap();
        let cfg = std::fs::read_to_string(gc.join("config")).unwrap();
        std::fs::write(gc.join("config"), cfg.replace("auto = 0", "auto = 1")).unwrap();
        for id in [11, 12, 13, 14] {
            let err = m.ensure(&git, id).await.unwrap_err();
            assert!(
                err.contains("not created by oberon") && err.contains(&format!("{id}.git")),
                "{id}: {err}"
            );
        }
        assert!(m.ensure(&git, 7).await.is_ok());
        // 舊版建立的 mirror (`fetch.prune = false`) 仍是 oberon 的
        let old = m.ensure(&git, 15).await.unwrap();
        let cfg = std::fs::read_to_string(old.join("config")).unwrap();
        std::fs::write(old.join("config"), cfg.replace("prune = true", "prune = false")).unwrap();
        assert!(m.ensure(&git, 15).await.is_ok());
    }

    #[tokio::test]
    async fn one_fetch_per_mirror_at_a_time() {
        let m = Arc::new(Mirrors::new("/mirrors".into()));
        let g = m.lock(1).await;
        // 其他 mirror 不受影響
        let _other = tokio::time::timeout(std::time::Duration::from_secs(1), m.lock(2))
            .await
            .unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), m.lock(1))
                .await
                .is_err()
        );
        drop(g);
        let _again = tokio::time::timeout(std::time::Duration::from_secs(1), m.lock(1))
            .await
            .unwrap();
    }
}

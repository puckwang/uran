//! uran 資料目錄 (`~/.uran`，可用 `URAN_HOME` 改) 的位置、權限檢查與安全寫入。
//!
//! 信任的路徑 (設定、秘密、狀態、build) 與 agent 可寫的路徑 (`agent/home`) 分開；
//! 只檢查固定的信任路徑，不遞迴進 agent 可寫的目錄。

use std::io::Write;
use std::path::{Component, Path, PathBuf};

use crate::error::{Error, Result};

pub const SETTINGS: &str = "settings.toml";
pub const SECRETS: &str = "secrets";
pub const STATE: &str = "state";
pub const BUILD: &str = "build";
/// agent home 的上層 (信任)；`agent/home` 本身由 agent 寫入
pub const AGENT: &str = "agent";
/// GitLab 專案的 bare mirror (`<project_id>.git`)：oberon 可寫、agent 唯讀；主機不在其中執行 git
pub const MIRRORS: &str = "mirrors";
/// oberon-github 的 mirror
pub const MIRRORS_GITHUB: &str = "mirrors-github";
/// Agent 之間交接的檔案 (`<id>/`)：只有 core 寫入，agent 唯讀
pub const HANDOFF: &str = "handoff";
/// 使用者在對話中上傳的檔案，每個 Environment 一個目錄 (agent 唯讀掛載)
pub const UPLOADS: &str = "uploads";
/// 給 agent 的機密檔案 (每個 Environment 一個目錄，agent 唯讀)
pub const SECRET_FILES: &str = "secret-files";
/// Agent 交給使用者看的 Artifact (`<id>/<版本>`)：不掛進任何容器
pub const ARTIFACTS: &str = "artifacts";

/// 信任的目錄：擁有者為目前使用者、0700、非 symlink。
const TRUSTED_DIRS: [&str; 4] = [SECRETS, STATE, BUILD, AGENT];

#[derive(Clone)]
pub struct Home {
    pub root: PathBuf,
}

impl Home {
    /// 資料目錄就是 `$HOME/.uran`：指令不必帶 `URAN_HOME`
    pub fn is_default(&self) -> bool {
        user_home()
            .ok()
            .and_then(|h| h.join(".uran").canonicalize().ok())
            .is_some_and(|d| d == self.root)
    }

    /// `URAN_HOME` 或 `$HOME/.uran`；建立並檢查信任的目錄。
    pub fn open() -> Result<Self> {
        let root = match std::env::var_os("URAN_HOME") {
            Some(v) if !v.is_empty() => PathBuf::from(v),
            _ => user_home()?.join(".uran"),
        };
        Self::open_at(&root)
    }

    pub fn open_at(root: &Path) -> Result<Self> {
        if !root.is_absolute() {
            return Err(Error::new(format!(
                "URAN_HOME must be an absolute path: {}",
                root.display()
            )));
        }
        ensure_private_dir(root)?;
        let root = root.canonicalize().map_err(|e| Error::io(root.display(), e))?;
        check_mount_safe(&root, "URAN_HOME")?;
        let home = Self { root };
        for dir in TRUSTED_DIRS {
            ensure_private_dir(&home.path(dir))?;
        }
        Ok(home)
    }

    pub fn path(&self, rel: impl AsRef<Path>) -> PathBuf {
        self.root.join(rel)
    }

    pub fn build_dir(&self) -> PathBuf {
        self.path(BUILD)
    }
}

/// `$HOME`；未設定或不是絕對路徑時報錯 (fail closed)。
pub fn user_home() -> Result<PathBuf> {
    match std::env::var_os("HOME") {
        Some(v) if Path::new(&v).is_absolute() => Ok(PathBuf::from(v)),
        _ => Err(Error::new("HOME is not set to an absolute path")),
    }
}

/// 路徑會出現在容器掛載參數中：必須是 UTF-8，且不含 `:`、`,`、`$`、控制字元。
pub fn check_mount_safe(path: &Path, what: &str) -> Result<()> {
    match path.to_str() {
        Some(s) if !s.chars().any(|c| matches!(c, ':' | ',' | '$') || c.is_control()) => Ok(()),
        _ => Err(Error::new(format!(
            "{what} path must be UTF-8 without ':', ',', '$' or control characters: {}",
            path.display()
        ))),
    }
}

/// 目錄存在 (不存在時以 0700 建立)、非 symlink、擁有者為目前使用者、group/other 無權限。
pub fn ensure_private_dir(dir: &Path) -> Result<()> {
    match std::fs::symlink_metadata(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = dir.parent() {
                std::fs::create_dir_all(parent).map_err(|e| Error::io(parent.display(), e))?;
            }
            create_dir_private(dir)?;
        }
        Err(e) => return Err(Error::io(dir.display(), e)),
        Ok(_) => {}
    }
    check_private(dir, true)
}

#[cfg(unix)]
fn create_dir_private(dir: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(Error::io(dir.display(), e)),
    }
}

/// group、other 不可寫，不受 umask (例如 Debian 預設的 002) 影響：`~/.uran/claude` 等會檢查這個權限
#[cfg(unix)]
fn create_dir_unshared(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o755).create(dir)
}

#[cfg(not(unix))]
fn create_dir_unshared(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir(dir)
}

#[cfg(not(unix))]
fn create_dir_private(dir: &Path) -> Result<()> {
    std::fs::create_dir(dir).map_err(|e| Error::io(dir.display(), e))
}

/// 信任路徑的檢查：非 symlink、型別正確、擁有者為目前使用者、group/other 無權限。
pub fn check_private(path: &Path, is_dir: bool) -> Result<()> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| Error::io(path.display(), e))?;
    let ft = meta.file_type();
    if ft.is_symlink() || (is_dir && !ft.is_dir()) || (!is_dir && !ft.is_file()) {
        return Err(Error::new(format!(
            "{}: must be a {} (not a symlink)",
            path.display(),
            if is_dir { "directory" } else { "regular file" }
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if meta.uid() != current_uid()? {
            return Err(Error::new(format!("{}: not owned by the current user", path.display())));
        }
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(Error::new(format!(
                "{}: permissions too open; run `chmod {}` on it",
                path.display(),
                if is_dir { "700" } else { "600" }
            )));
        }
    }
    Ok(())
}

/// 目前使用者的 uid：建立暫存檔後讀它的擁有者 (不需要 libc)。
#[cfg(unix)]
pub fn current_uid() -> Result<u32> {
    use std::os::unix::fs::MetadataExt;
    use std::sync::OnceLock;
    static UID: OnceLock<u32> = OnceLock::new();
    if let Some(uid) = UID.get() {
        return Ok(*uid);
    }
    let file = tempfile_in(&std::env::temp_dir())?;
    let uid = std::fs::metadata(&file.0)
        .map_err(|e| Error::io(file.0.display(), e))?
        .uid();
    Ok(*UID.get_or_init(|| uid))
}

/// 結束時自動刪除的暫存檔。
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn tempfile_in(dir: &Path) -> Result<TempFile> {
    for n in 0..100u32 {
        let p = dir.join(format!(".uran-{}-{n}", std::process::id()));
        match open_new_private(&p) {
            Ok(_) => return Ok(TempFile(p)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(Error::io(p.display(), e)),
        }
    }
    Err(Error::new(format!("{}: cannot create a temporary file", dir.display())))
}

/// `O_CREAT|O_EXCL`、0600，不跟隨 symlink。
fn open_new_private(path: &Path) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

/// 寫入開啟一般檔案，沒有時建立 (0600)；不跟隨 symlink (檢查同 [`open_nofollow`])
pub fn open_write_private(path: &Path) -> Result<std::fs::File> {
    match open_new_private(path) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            open_checked(path, std::fs::OpenOptions::new().write(true))
        }
        r => r.map_err(|e| Error::io(path.display(), e)),
    }
}

/// 唯讀開啟一般檔案，不跟隨 symlink：開啟前 `lstat` 必須是一般檔案，開啟後的檔案 (dev、inode) 必須是同一個
/// (期間被換成 symlink 時拒絕)
pub fn open_nofollow(path: &Path) -> Result<std::fs::File> {
    open_checked(path, std::fs::OpenOptions::new().read(true))
}

/// 附加寫入開啟一般檔案，不跟隨 symlink (檢查同 [`open_nofollow`])
pub fn open_append_nofollow(path: &Path) -> Result<std::fs::File> {
    open_checked(path, std::fs::OpenOptions::new().append(true))
}

fn open_checked(path: &Path, opts: &std::fs::OpenOptions) -> Result<std::fs::File> {
    let before = std::fs::symlink_metadata(path).map_err(|e| Error::io(path.display(), e))?;
    if !before.file_type().is_file() {
        return Err(Error::new(format!("{}: must be a regular file", path.display())));
    }
    let f = opts.open(path).map_err(|e| Error::io(path.display(), e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let after = f.metadata().map_err(|e| Error::io(path.display(), e))?;
        if (after.dev(), after.ino()) != (before.dev(), before.ino()) {
            return Err(Error::new(format!("{}: changed while opening", path.display())));
        }
    }
    Ok(f)
}

/// 新檔 (`O_EXCL`、0600、不跟隨 symlink)：已存在即失敗 (例如備份檔)。
pub fn write_new_private(path: &Path, data: &[u8]) -> Result<()> {
    let mut f = open_new_private(path).map_err(|e| Error::io(path.display(), e))?;
    f.write_all(data).map_err(|e| Error::io(path.display(), e))?;
    f.sync_all().map_err(|e| Error::io(path.display(), e))
}

/// 原子寫入：同目錄暫存檔 (`O_EXCL`、0600) 寫完後 rename；目標是 symlink 時拒絕。
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(Error::new(format!(
            "{}: refusing to overwrite a symlink",
            path.display()
        )));
    }
    let dir = path
        .parent()
        .ok_or_else(|| Error::new(format!("{}: no parent directory", path.display())))?;
    let tmp = tempfile_in(dir)?;
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .open(&tmp.0)
            .map_err(|e| Error::io(tmp.0.display(), e))?;
        f.write_all(data).map_err(|e| Error::io(tmp.0.display(), e))?;
        f.sync_all().map_err(|e| Error::io(tmp.0.display(), e))?;
    }
    std::fs::rename(&tmp.0, path).map_err(|e| Error::io(path.display(), e))?;
    std::mem::forget(tmp);
    Ok(())
}

/// 原地覆寫 (同一個 inode；不存在時建立)：單檔 bind mount 進容器的檔案 (容器看得到新內容)。
/// 不跟隨 symlink、只接受一般檔案；只用在 agent 寫不到的位置 (`build/`)
pub fn write_in_place(path: &Path, data: &[u8]) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return write_atomic(path, data),
        Err(e) => return Err(Error::io(path.display(), e)),
        Ok(m) if !m.file_type().is_file() => {
            return Err(Error::new(format!("{}: must be a regular file", path.display())));
        }
        Ok(m) if hard_linked(&m) => {
            // 其他位置的檔案 (hard link) 會被一起改寫：拒絕
            return Err(Error::new(format!(
                "{}: refusing to overwrite a hard-linked file",
                path.display()
            )));
        }
        Ok(_) => {}
    }
    // 先寫新內容再截斷到新的長度：讀取端不會讀到空檔 (仍可能讀到新舊混合，呼叫端以內容比對補足)
    let mut f = open_nofollow_write(path)?;
    f.write_all(data).map_err(|e| Error::io(path.display(), e))?;
    f.set_len(data.len() as u64).map_err(|e| Error::io(path.display(), e))?;
    f.sync_all().map_err(|e| Error::io(path.display(), e))
}

#[cfg(unix)]
fn hard_linked(m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    m.nlink() > 1
}

#[cfg(not(unix))]
fn hard_linked(_: &std::fs::Metadata) -> bool {
    false
}

#[cfg(unix)]
fn open_nofollow_write(path: &Path) -> Result<std::fs::File> {
    use std::os::unix::fs::MetadataExt;
    let before = std::fs::symlink_metadata(path).map_err(|e| Error::io(path.display(), e))?;
    let f = std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .map_err(|e| Error::io(path.display(), e))?;
    let after = f.metadata().map_err(|e| Error::io(path.display(), e))?;
    // 開啟期間被換成 symlink 或其他檔案：拒絕
    if before.file_type().is_symlink() || before.dev() != after.dev() || before.ino() != after.ino() {
        return Err(Error::new(format!("{}: changed while opening", path.display())));
    }
    Ok(f)
}

#[cfg(not(unix))]
fn open_nofollow_write(path: &Path) -> Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .map_err(|e| Error::io(path.display(), e))
}

/// `state/<file>` 的 TOML 狀態檔 (只有主機可寫)：不是一般檔案 (symlink 等)、讀不到或格式錯誤時為 `None` (fail closed)。
pub fn read_state<T: serde::de::DeserializeOwned>(home: &Home, file: &str) -> Option<T> {
    read_state_for_update(home, file).ok()?
}

/// 同 [`read_state`]，但要以內容為基礎再寫回時用：不存在為 `None`，讀不到或格式錯誤為錯誤 (不能當成空的覆寫掉)
pub fn read_state_for_update<T: serde::de::DeserializeOwned>(home: &Home, file: &str) -> Result<Option<T>> {
    let path = home.path(STATE).join(file);
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::io(path.display(), e)),
        Ok(m) if !m.file_type().is_file() => {
            return Err(Error::new(format!("{} is not a regular file", path.display())));
        }
        Ok(_) => {}
    }
    let text = std::fs::read_to_string(&path).map_err(|e| Error::io(path.display(), e))?;
    toml::from_str(&text).map(Some).map_err(|e| {
        Error::new(format!(
            "{}: cannot be read ({}); it was not changed (made by a newer uran, or damaged: update uran, or move the file away to start over)",
            path.display(),
            e.message()
        ))
    })
}

pub fn write_state<T: serde::Serialize>(home: &Home, file: &str, value: &T) -> Result<()> {
    let dir = create_dirs_nofollow(&home.root, Path::new(STATE))?;
    let text = toml::to_string(value).map_err(|e| Error::new(format!("{file}: {e}")))?;
    write_atomic(&dir.join(file), text.as_bytes())
}

/// 不存在也算成功。
pub fn remove_state(home: &Home, file: &str) -> Result<()> {
    let path = home.path(STATE).join(file);
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Error::io(path.display(), e)),
        _ => Ok(()),
    }
}

/// 讀取 agent 可寫的 `base` 之下的一般檔案。任何一層是 symlink、不是一般檔案、hard link 或超過 `max` 時拒絕，不存在為 `None`。
/// 檢查與開啟之間 agent 可把某一層換成 symlink (TOCTOU)：開啟後確認路徑的實際位置沒有改變，而且仍是開啟的那個檔案
pub fn read_under(base: &Path, rel: &Path, max: u64) -> Result<Option<Vec<u8>>> {
    use std::io::Read;
    use std::os::unix::fs::MetadataExt;
    let path = base.join(rel);
    let mut cur = base.to_path_buf();
    let count = rel.components().count();
    for (i, comp) in rel.components().enumerate() {
        let Component::Normal(name) = comp else {
            return Err(Error::new(format!("invalid path component in {}", rel.display())));
        };
        cur.push(name);
        match std::fs::symlink_metadata(&cur) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(Error::io(cur.display(), e)),
            Ok(m) if i + 1 < count && !m.is_dir() => {
                return Err(Error::new(format!(
                    "{}: must be a directory (not a symlink)",
                    cur.display()
                )));
            }
            Ok(_) => {}
        }
    }
    let f = open_nofollow(&path)?;
    let io = |e| Error::io(path.display(), e);
    let opened = f.metadata().map_err(io)?;
    let real_base = base.canonicalize().map_err(|e| Error::io(base.display(), e))?;
    let now = std::fs::symlink_metadata(&path).map_err(io)?;
    if path.canonicalize().map_err(io)? != real_base.join(rel) || (now.dev(), now.ino()) != (opened.dev(), opened.ino())
    {
        return Err(Error::new(format!("{}: changed while opening", path.display())));
    }
    if opened.nlink() > 1 {
        return Err(Error::new(format!("{}: is a hard link", path.display())));
    }
    let mut out = Vec::new();
    f.take(max + 1).read_to_end(&mut out).map_err(io)?;
    if out.len() as u64 > max {
        return Err(Error::new(format!("{}: larger than {max} bytes", path.display())));
    }
    Ok(Some(out))
}

/// 在 agent 可寫的 `base` 之下建立 `rel` 的每一層：任何一層是 symlink 就拒絕 (不跟隨)。
/// 檢查與建立之間 agent 可把某一層換成 symlink (TOCTOU)：建立後再從 `base` 逐層確認沒有 symlink、
/// 實際位置仍在 `base` 之下；不符時拒絕，並只移除這次建立、身分 (dev、inode) 未變的空目錄。
pub fn create_dirs_nofollow(base: &Path, rel: &Path) -> Result<PathBuf> {
    create_dirs_nofollow_with(base, rel, &mut |_| {})
}

/// [`create_dirs_nofollow`]；`before_create` 在每次 `create_dir` 前呼叫 (測試用來模擬競爭)。
fn create_dirs_nofollow_with(base: &Path, rel: &Path, before_create: &mut dyn FnMut(&Path)) -> Result<PathBuf> {
    let mut cur = base.to_path_buf();
    let mut created = Vec::new();
    let res = (|| {
        for comp in rel.components() {
            let Component::Normal(name) = comp else {
                return Err(Error::new(format!("invalid path component in {}", rel.display())));
            };
            cur.push(name);
            match std::fs::symlink_metadata(&cur) {
                Ok(m) if m.file_type().is_dir() => {}
                Ok(_) => {
                    return Err(Error::new(format!(
                        "{}: must be a directory (not a symlink)",
                        cur.display()
                    )));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    before_create(&cur);
                    match create_dir_unshared(&cur) {
                        Ok(()) => {
                            if let Some(id) = dir_id(&cur) {
                                created.push((cur.clone(), id));
                            }
                        }
                        // 同時建立：再檢查一次型別
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                            if !std::fs::symlink_metadata(&cur).is_ok_and(|m| m.file_type().is_dir()) {
                                return Err(Error::new(format!("{}: must be a directory", cur.display())));
                            }
                        }
                        Err(e) => return Err(Error::io(cur.display(), e)),
                    }
                }
                Err(e) => return Err(Error::io(cur.display(), e)),
            }
        }
        verify_under(base, rel)?;
        Ok(cur.clone())
    })();
    if res.is_err() {
        remove_created(&created);
    }
    res
}

/// 從 `base` 逐層確認 `rel` 的每一層都是目錄 (不是 symlink)，且實際位置在 `base` 之下。
fn verify_under(base: &Path, rel: &Path) -> Result<()> {
    let mut cur = base.to_path_buf();
    for comp in rel.components() {
        cur.push(comp);
        if !std::fs::symlink_metadata(&cur).is_ok_and(|m| m.file_type().is_dir()) {
            return Err(Error::new(format!(
                "{}: changed while it was being created (must be a directory, not a symlink)",
                cur.display()
            )));
        }
    }
    let real_base = base.canonicalize().map_err(|e| Error::io(base.display(), e))?;
    let real = cur.canonicalize().map_err(|e| Error::io(cur.display(), e))?;
    if real != real_base.join(rel) {
        return Err(Error::new(format!(
            "{}: resolves outside {}",
            cur.display(),
            base.display()
        )));
    }
    Ok(())
}

/// 目錄的身分 (dev、inode)；非 Unix 無法辨識，不記錄 (也就不會移除)。
fn dir_id(p: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::symlink_metadata(p)
            .ok()
            .filter(|m| m.file_type().is_dir())
            .map(|m| (m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = p;
        None
    }
}

/// 失敗時移除這次建立的目錄 (由深到淺)：以實際位置 (canonical，不含 symlink) 找到、身分相同時才移除，
/// 且只用 `remove_dir` (只刪空目錄)；路徑已被換掉的不動。
fn remove_created(created: &[(PathBuf, (u64, u64))]) {
    for (p, id) in created.iter().rev() {
        let Ok(real) = p.canonicalize() else { continue };
        if dir_id(&real) == Some(*id) {
            let _ = std::fs::remove_dir(&real);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 原地覆寫：inode 不變；變長、變短都得到完整的新內容；symlink、硬連結、目錄拒絕
    #[cfg(unix)]
    #[test]
    fn write_in_place_keeps_inode_and_exact_content() {
        use std::os::unix::fs::MetadataExt;
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("f.json");
        write_in_place(&p, b"0123456789").unwrap();
        let ino = std::fs::metadata(&p).unwrap().ino();
        for data in [&b"abc"[..], b"", b"0123456789abcdef", b"x"] {
            write_in_place(&p, data).unwrap();
            assert_eq!(std::fs::read(&p).unwrap(), data);
            assert_eq!(std::fs::metadata(&p).unwrap().ino(), ino);
        }
        let outside = t.path().join("outside");
        std::fs::write(&outside, "keep").unwrap();
        let link = t.path().join("link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(write_in_place(&link, b"x").is_err());
        let hard = t.path().join("hard");
        std::fs::hard_link(&outside, &hard).unwrap();
        assert!(write_in_place(&hard, b"x").is_err());
        assert_eq!(std::fs::read(&outside).unwrap(), b"keep");
        assert!(write_in_place(t.path(), b"x").is_err());
    }

    #[cfg(unix)]
    fn mode(p: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[cfg(unix)]
    #[test]
    fn open_creates_private_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("u");
        let home = Home::open_at(&root).unwrap();
        assert_eq!(mode(&home.root), 0o700);
        for d in TRUSTED_DIRS {
            assert_eq!(mode(&home.path(d)), 0o700, "{d}");
        }
    }

    /// mirror 目錄 (`uran start` 時建立)：0700；symlink、權限過寬時拒絕
    #[cfg(unix)]
    #[test]
    fn mirrors_dir_is_private_and_not_a_symlink() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        let m = home.path(MIRRORS);
        ensure_private_dir(&m).unwrap();
        assert_eq!(mode(&m), 0o700);
        ensure_private_dir(&m).unwrap();
        std::fs::set_permissions(&m, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(ensure_private_dir(&m).is_err(), "0755");
        std::fs::remove_dir(&m).unwrap();
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &m).unwrap();
        assert!(ensure_private_dir(&m).is_err(), "symlink");
        std::fs::remove_file(&m).unwrap();
        std::fs::write(&m, "").unwrap();
        assert!(ensure_private_dir(&m).is_err(), "file");
    }

    #[cfg(unix)]
    #[test]
    fn open_rejects_unsafe_roots() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        assert!(Home::open_at(Path::new("relative/dir")).is_err());
        // symlink 的信任目錄
        let root = tmp.path().join("a");
        Home::open_at(&root).unwrap();
        std::fs::remove_dir(root.join(SECRETS)).unwrap();
        std::os::unix::fs::symlink(tmp.path(), root.join(SECRETS)).unwrap();
        assert!(Home::open_at(&root).is_err(), "symlinked secrets");
        // group/other 有權限
        let root = tmp.path().join("b");
        Home::open_at(&root).unwrap();
        std::fs::set_permissions(root.join(STATE), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Home::open_at(&root).is_err(), "0755 state");
        // 掛載參數的分隔字元
        for name in ["c:d", "c,d", "c$d", "c\nd"] {
            let root = tmp.path().join(name);
            assert!(Home::open_at(&root).is_err(), "{name:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_is_private_and_refuses_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("f");
        write_atomic(&p, b"one").unwrap();
        write_atomic(&p, b"two").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"two");
        assert_eq!(mode(&p), 0o600);
        let target = tmp.path().join("target");
        std::fs::write(&target, "x").unwrap();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(write_atomic(&link, b"evil").is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"x");
        // 沒有殘留暫存檔
        let names: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 3, "{names:?}");
    }

    #[cfg(unix)]
    #[test]
    fn nofollow_dirs_refuse_symlinked_components() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("agent");
        std::fs::create_dir(&base).unwrap();
        let made = create_dirs_nofollow(&base, Path::new("p/.claude/rules")).unwrap();
        assert!(made.is_dir());
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, base.join("q")).unwrap();
        assert!(create_dirs_nofollow(&base, Path::new("q/.claude")).is_err());
        assert!(!outside.join(".claude").exists());
        assert!(create_dirs_nofollow(&base, Path::new("../x")).is_err());
        assert!(create_dirs_nofollow(&base, Path::new("/abs")).is_err());
    }

    /// 檢查之後、建立之前，agent 把剛建立的一層換成指向外面的 symlink (TOCTOU)
    #[cfg(unix)]
    #[test]
    fn nofollow_dirs_refuse_a_component_swapped_during_creation() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("agent");
        std::fs::create_dir(&base).unwrap();
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        let swap_at = base.join("p/.claude");
        let mut hook = |next: &Path| {
            if next == swap_at {
                std::fs::remove_dir(base.join("p")).unwrap();
                std::os::unix::fs::symlink(&outside, base.join("p")).unwrap();
            }
        };
        let err = create_dirs_nofollow_with(&base, Path::new("p/.claude/rules"), &mut hook).unwrap_err();
        assert!(err.0.contains("changed while it was being created"), "{err}");
        // 經 symlink 建在外面的目錄已移除，外面沒有留下任何東西；symlink 本身不動 (不跟隨刪除)
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        assert!(
            std::fs::symlink_metadata(base.join("p"))
                .unwrap()
                .file_type()
                .is_symlink()
        );

        // 換成指向 base 內另一處的 symlink 也拒絕 (實際位置不是預期的路徑)
        let base2 = tmp.path().join("agent2");
        std::fs::create_dir_all(base2.join("other")).unwrap();
        let swap_at = base2.join("q/x");
        let mut hook = |next: &Path| {
            if next == swap_at {
                std::fs::remove_dir(base2.join("q")).unwrap();
                std::os::unix::fs::symlink(base2.join("other"), base2.join("q")).unwrap();
            }
        };
        assert!(create_dirs_nofollow_with(&base2, Path::new("q/x"), &mut hook).is_err());
        assert_eq!(std::fs::read_dir(base2.join("other")).unwrap().count(), 0);
    }
}

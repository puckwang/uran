//! 不跟隨 symlink 的目錄 handle：寫入 workspace 時從 `<root>/<agent>` 起逐層以 `O_NOFOLLOW|O_DIRECTORY` 開啟，
//! 之後的建立、寫入、刪除都相對於已開啟的目錄 (`/proc/self/fd/<n>/<name>`)，不再以路徑字串重新解析上層。
//!
//! agent 可以在任何時候把自己資料夾內的目錄換成 symlink (例如指向 oberon 可寫的 `/mirrors` 或其他 agent 的資料夾)；
//! 以路徑字串「先檢查、後寫入」之間有競態。改用 fd 之後：
//! - 開啟時最後一層是 symlink 即失敗 (`O_NOFOLLOW`)，不是目錄即失敗 (`O_DIRECTORY`)
//! - 已開啟的目錄被改名或換掉，之後的寫入仍落在原本那個目錄 (仍在 agent 的資料夾內)，或因目錄已刪除而失敗
//! - `mkdir`、`O_CREAT|O_EXCL`、`unlink` 本身不跟隨最後一層的 symlink
//!
//! 只支援 Linux (oberon 只在 Linux 容器執行)；其他平台一律拒絕 (fail closed)。不使用額外的 crate：
//! 旗標依 Linux 的 ABI 以數值定義，開啟後再以 `fstat` 確認是目錄。

use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

// Linux 的 open(2) 旗標 (asm-generic；arm、aarch64、powerpc 的值不同)
#[cfg(all(
    target_os = "linux",
    any(
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "powerpc",
        target_arch = "powerpc64"
    )
))]
pub(crate) const NOFOLLOW: i32 = 0o100000;
#[cfg(all(
    target_os = "linux",
    any(
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "powerpc",
        target_arch = "powerpc64"
    )
))]
const FLAGS: i32 = 0o40000 /* O_DIRECTORY */ | NOFOLLOW;
#[cfg(all(
    target_os = "linux",
    not(any(
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "powerpc",
        target_arch = "powerpc64"
    ))
))]
pub(crate) const NOFOLLOW: i32 = 0o400000;
#[cfg(all(
    target_os = "linux",
    not(any(
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "powerpc",
        target_arch = "powerpc64"
    ))
))]
const FLAGS: i32 = 0o200000 /* O_DIRECTORY */ | NOFOLLOW;

/// 已開啟的目錄 (不是 symlink)。`path` 只用於顯示與回傳，操作一律經 fd。
#[derive(Debug)]
pub struct Dir {
    file: File,
    path: PathBuf,
}

/// 單一層的名稱：不可為空、`.`、`..`，不可含 `/` 或 NUL。
fn valid_name(name: &OsStr) -> bool {
    let b = name.as_encoded_bytes();
    !b.is_empty() && b != b"." && b != b".." && !b.contains(&b'/') && !b.contains(&0)
}

#[cfg(target_os = "linux")]
fn open_dir(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = OpenOptions::new().read(true).custom_flags(FLAGS).open(path)?;
    if !file.metadata()?.is_dir() {
        return Err(std::io::Error::from(std::io::ErrorKind::NotADirectory));
    }
    Ok(file)
}

#[cfg(not(target_os = "linux"))]
fn open_dir(_: &Path) -> std::io::Result<File> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "safe directory access needs Linux",
    ))
}

impl Dir {
    /// 開啟 `path` (可信的掛載點，例如 `/workspace`)；最後一層是 symlink 或不是目錄時失敗。
    pub fn open(path: &Path) -> Result<Dir, String> {
        open_dir(path)
            .map(|file| Dir {
                file,
                path: path.to_path_buf(),
            })
            .map_err(|e| format!("{} is not a directory: {e}", path.display()))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// `name` 相對於這個已開啟目錄的路徑 (經 `/proc/self/fd`，不重新解析上層)。
    fn at(&self, name: &OsStr) -> Result<PathBuf, String> {
        if !valid_name(name) {
            return Err(format!("invalid name {name:?}"));
        }
        use std::os::fd::AsRawFd;
        Ok(PathBuf::from(format!("/proc/self/fd/{}", self.file.as_raw_fd())).join(name))
    }

    fn shown(&self, name: &OsStr) -> String {
        self.path.join(name).display().to_string()
    }

    /// 子目錄 (不跟隨 symlink)；不存在為 `None`；是 symlink 或其他類型時錯誤。
    pub fn sub<N: AsRef<OsStr>>(&self, name: N) -> Result<Option<Dir>, String> {
        let name = name.as_ref();
        let at = self.at(name)?;
        match open_dir(&at) {
            Ok(file) => Ok(Some(Dir {
                file,
                path: self.path.join(name),
            })),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(match std::fs::symlink_metadata(&at) {
                Ok(m) if m.file_type().is_symlink() => format!("{} is a symlink", self.shown(name)),
                Ok(m) if !m.is_dir() => format!("{} is not a directory", self.shown(name)),
                _ => format!("{}: {e}", self.shown(name)),
            }),
        }
    }

    /// 子目錄；不存在時建立。
    pub fn sub_or_create<N: AsRef<OsStr>>(&self, name: N) -> Result<Dir, String> {
        let name = name.as_ref();
        if let Some(d) = self.sub(name)? {
            return Ok(d);
        }
        self.create_sub(name)
    }

    /// 建立新的子目錄 (已存在，含 symlink，即失敗) 並開啟。
    pub fn create_sub<N: AsRef<OsStr>>(&self, name: N) -> Result<Dir, String> {
        let name = name.as_ref();
        std::fs::create_dir(self.at(name)?).map_err(|e| format!("{}: {e}", self.shown(name)))?;
        self.sub(name)?
            .ok_or_else(|| format!("{} disappeared", self.shown(name)))
    }

    /// 同一層改名：不跟隨 symlink；`to` 已存在時只有空目錄會被取代，有內容的目錄、檔案與 symlink 都失敗
    pub fn rename_dir<N: AsRef<OsStr>>(&self, from: N, to: N) -> Result<(), String> {
        let (from, to) = (from.as_ref(), to.as_ref());
        std::fs::rename(self.at(from)?, self.at(to)?).map_err(|e| format!("{}: {e}", self.shown(to)))
    }

    /// 錯誤訊息改顯示 `name` (還沒改名的暫存目錄)
    pub fn shown_as(mut self, name: &str) -> Dir {
        self.path.set_file_name(name);
        self
    }

    /// 不跟隨 symlink 的 metadata (不存在為 `None`)。
    pub fn entry<N: AsRef<OsStr>>(&self, name: N) -> Result<Option<std::fs::Metadata>, String> {
        let name = name.as_ref();
        match std::fs::symlink_metadata(self.at(name)?) {
            Ok(m) => Ok(Some(m)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", self.shown(name))),
        }
    }

    /// 移除檔案或 symlink (只移除連結本身)；目錄時錯誤；不存在時不做事。
    pub fn remove_file<N: AsRef<OsStr>>(&self, name: N) -> Result<(), String> {
        let name = name.as_ref();
        match self.entry(name)? {
            Some(m) if m.is_dir() => Err(format!("{} is a directory", self.shown(name))),
            Some(_) => std::fs::remove_file(self.at(name)?).map_err(|e| format!("{}: {e}", self.shown(name))),
            None => Ok(()),
        }
    }

    /// 移除這次建立的子目錄 (std 的 `remove_dir_all` 不跟隨 symlink)。
    pub fn remove_tree<N: AsRef<OsStr>>(&self, name: N) {
        let name = name.as_ref();
        if let Ok(at) = self.at(name) {
            let _ = std::fs::remove_dir_all(at);
        }
    }

    /// 建立新檔 (`O_CREAT|O_EXCL`：已存在，含 symlink，即失敗)。
    pub fn create_file<N: AsRef<OsStr>>(&self, name: N, mode: u32) -> Result<File, String> {
        let name = name.as_ref();
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(mode);
        }
        #[cfg(not(unix))]
        let _ = mode;
        opts.open(self.at(name)?)
            .map_err(|e| format!("{}: {e}", self.shown(name)))
    }

    /// 讀取一般檔案 (`O_NOFOLLOW|O_NONBLOCK`：symlink 即失敗、FIFO 不會卡住；不是一般檔案或超過 `max` bytes 時錯誤)；不存在為 `None`。
    #[cfg(target_os = "linux")]
    pub fn read_small<N: AsRef<OsStr>>(&self, name: N, max: usize) -> Result<Option<Vec<u8>>, String> {
        use std::io::Read;
        use std::os::unix::fs::OpenOptionsExt;
        let name = name.as_ref();
        // O_NONBLOCK (0o4000，各架構相同)：FIFO 等特殊檔案不會卡住 open
        let flags = NOFOLLOW | 0o4000;
        let file = match OpenOptions::new().read(true).custom_flags(flags).open(self.at(name)?) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{}: {e}", self.shown(name))),
        };
        let meta = file.metadata().map_err(|e| format!("{}: {e}", self.shown(name)))?;
        if !meta.is_file() || meta.len() > max as u64 {
            return Err(format!(
                "{} is not a regular file of at most {max} bytes",
                self.shown(name)
            ));
        }
        let mut buf = Vec::new();
        file.take(max as u64 + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("{}: {e}", self.shown(name)))?;
        if buf.len() > max {
            return Err(format!("{} is larger than {max} bytes", self.shown(name)));
        }
        Ok(Some(buf))
    }

    #[cfg(not(target_os = "linux"))]
    pub fn read_small<N: AsRef<OsStr>>(&self, _: N, _: usize) -> Result<Option<Vec<u8>>, String> {
        Err("safe file access needs Linux".into())
    }

    /// 以 `<name>.lock` 寫好再改名取代 `name` (同 git 更新 ref 的方式)：`<name>.lock` 已存在 (例如 git 正在更新) 時失敗；
    /// `name` 是 symlink 時只取代連結本身，是目錄時失敗。
    pub fn replace<N: AsRef<OsStr>>(&self, name: N, data: &[u8]) -> Result<(), String> {
        let name = name.as_ref();
        let mut lock = name.to_os_string();
        lock.push(".lock");
        let res = self
            .create_file(&lock, 0o644)?
            .write_all(data)
            .map_err(|e| format!("{}: {e}", self.shown(&lock)))
            .and_then(|_| {
                std::fs::rename(self.at(&lock)?, self.at(name)?).map_err(|e| format!("{}: {e}", self.shown(name)))
            });
        if res.is_err() {
            let _ = std::fs::remove_file(self.at(&lock)?);
        }
        res
    }

    /// 寫一個新檔：已存在的同名檔案或 symlink 先移除 (不跟隨)，再以 `create_new` 建立。
    pub fn write_new<N: AsRef<OsStr>>(&self, name: N, data: &[u8]) -> Result<(), String> {
        let name = name.as_ref();
        self.remove_file(name)?;
        self.create_file(name, 0o644)?
            .write_all(data)
            .map_err(|e| format!("{}: {e}", self.shown(name)))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn symlinks_are_never_followed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let outside = root.join("outside");
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("a/link")).unwrap();
        std::os::unix::fs::symlink(root.join("nowhere"), root.join("a/dangling")).unwrap();
        std::fs::write(root.join("a/file"), "x").unwrap();
        let a = Dir::open(&root.join("a")).unwrap();
        assert!(a.sub("b").unwrap().is_some());
        assert!(a.sub("missing").unwrap().is_none());
        assert!(a.sub("link").unwrap_err().contains("symlink"));
        assert!(a.sub("dangling").unwrap_err().contains("symlink"));
        assert!(a.sub("file").unwrap_err().contains("not a directory"));
        assert!(a.sub_or_create("link").is_err());
        assert!(a.create_sub("link").is_err() && a.create_sub("dangling").is_err());
        assert!(a.create_file("link", 0o644).is_err() && a.create_file("dangling", 0o644).is_err());
        assert!(!root.join("nowhere").exists());
        // write_new：symlink 只移除連結，不寫到目標
        a.write_new("link", b"y").unwrap();
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        assert_eq!(std::fs::read(root.join("a/link")).unwrap(), b"y");
        assert!(
            !std::fs::symlink_metadata(root.join("a/link"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        for bad in ["", ".", "..", "x/y", "../outside", "a\0b"] {
            assert!(a.sub(bad).is_err() && a.create_file(bad, 0o644).is_err(), "{bad:?}");
        }
        // 開啟的起點本身是 symlink
        assert!(Dir::open(&root.join("a/link")).is_err());
        assert!(Dir::open(&root.join("a/file")).is_err());
    }

    /// 開啟之後上層被換成 symlink：寫入仍落在原本開啟的目錄
    #[test]
    fn swapped_parents_do_not_redirect_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let target = root.join("target");
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::create_dir(&target).unwrap();
        let b = Dir::open(&root.join("a")).unwrap().sub("b").unwrap().unwrap();
        std::fs::rename(root.join("a/b"), root.join("a/moved")).unwrap();
        std::os::unix::fs::symlink(&target, root.join("a/b")).unwrap();
        b.write_new("x", b"1").unwrap();
        b.create_sub("d").unwrap();
        assert!(root.join("a/moved/x").exists() && root.join("a/moved/d").is_dir());
        assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
        // 開啟的目錄被刪除：寫入失敗
        std::fs::remove_dir_all(root.join("a/moved")).unwrap();
        assert!(b.write_new("y", b"1").is_err() && b.create_sub("e").is_err());
        assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
    }
}

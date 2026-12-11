//! pid 鎖檔 `state/uran.lock`：建置、啟動與停止服務的全域鎖。pid 已不存在時視為過期鎖並取代。

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

/// 建置、啟動與停止服務的全域鎖
pub const START_FILE: &str = "state/uran.lock";

/// 程序是否存在 (`kill -0`；權限不足也算存在，fail safe)。
/// 超出 `pid_t` (i32) 的 pid 不可能存在：macOS 的 `kill` 對它回報的不是 "No such process"。
pub fn alive(pid: u32) -> bool {
    if pid == 0 || i32::try_from(pid).is_err() {
        return false;
    }
    match std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .env("LC_ALL", "C") // 錯誤訊息比對英文 "No such process"
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
    {
        Ok(out) if out.status.success() => true,
        // ESRCH：No such process；其他錯誤 (EPERM) 視為存在
        Ok(out) => !String::from_utf8_lossy(&out.stderr)
            .to_lowercase()
            .contains("no such process"),
        Err(_) => true,
    }
}

/// 持有鎖的 pid；沒有或程序已不存在為 `None`；內容無法解析 (例如剛建立、尚未寫入 pid) 為錯誤。
/// pid 可能已被其他程序重用，需要確認身分的呼叫端自行檢查。
pub fn holder(p: &Path) -> Result<Option<u32>> {
    running_at(p)
}

/// 同 [`holder`]：內容無法解析時為錯誤，[`Lock::acquire_at`] 因此不會取代它 (fail closed)。
fn running_at(p: &Path) -> Result<Option<u32>> {
    let p = p.to_path_buf();
    match std::fs::read_to_string(&p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io(p.display(), e)),
        Ok(text) => match text.trim().parse::<u32>() {
            Ok(pid) if alive(pid) => Ok(Some(pid)),
            Ok(_) => Ok(None),
            Err(_) => Err(Error::new(format!(
                "{}: unreadable lock; remove it if no uran is running",
                p.display()
            ))),
        },
    }
}

pub struct Lock {
    path: PathBuf,
}

impl Lock {
    /// 其他程序持有時等待 (最多 `wait` 秒)，超過即失敗。
    pub fn wait_at(p: &Path, what: &str, wait: u64) -> Result<Self> {
        let mut told = false;
        for _ in 0..wait.max(1) {
            match Self::acquire_at(p, what) {
                Ok(l) => return Ok(l),
                Err(e) if e.0.starts_with(what) => {
                    if !told {
                        eprintln!("[uran] waiting: {e}");
                        told = true;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
                Err(e) => return Err(e),
            }
        }
        Self::acquire_at(p, what)
    }

    pub fn acquire_at(p: &Path, what: &str) -> Result<Self> {
        let p = p.to_path_buf();
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::io(dir.display(), e))?;
        }
        for _ in 0..2 {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
                Ok(mut f) => {
                    writeln!(f, "{}", std::process::id()).map_err(|e| Error::io(p.display(), e))?;
                    return Ok(Self { path: p });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    if let Some(pid) = running_at(&p)? {
                        return Err(Error::new(format!("{what} (pid {pid})")));
                    }
                    // 過期鎖：移除後重試一次
                    std::fs::remove_file(&p).map_err(|e| Error::io(p.display(), e))?;
                }
                Err(e) => return Err(Error::io(p.display(), e)),
            }
        }
        Err(Error::new(format!("{}: could not acquire lock", p.display())))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_is_exclusive_and_stale_lock_is_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("state/uran.lock");
        let l = Lock::acquire_at(&p, "busy").unwrap();
        assert_eq!(running_at(&p).unwrap(), Some(std::process::id()));
        assert!(
            Lock::acquire_at(&p, "busy")
                .err()
                .is_some_and(|e| e.0.starts_with("busy"))
        );
        drop(l);
        assert_eq!(running_at(&p).unwrap(), None);
        // 不存在的 pid：過期
        std::fs::write(&p, "4194300\n").unwrap();
        assert_eq!(running_at(&p).unwrap(), None);
        let _l = Lock::acquire_at(&p, "busy").unwrap();
    }

    #[test]
    fn pid_beyond_pid_t_is_not_alive() {
        assert!(alive(std::process::id()));
        assert!(!alive(0));
        for pid in [i32::MAX as u32 + 1, 4_000_000_000, u32::MAX] {
            assert!(!alive(pid), "{pid}");
        }
    }

    #[test]
    fn garbage_lock_fails_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("uran.lock");
        std::fs::write(&p, "abc").unwrap();
        assert!(running_at(&p).is_err());
        assert!(Lock::acquire_at(&p, "busy").is_err());
    }
}

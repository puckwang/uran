//! 全域鎖 (`state/uran.lock` 等)：檔案鎖 (flock)，程序結束 (含當機、`kill -9`、重開機) 時由 kernel 釋放。
//! 檔案內容是持有者的 pid，只用來顯示；釋放時清空，檔案本身保留 (刪除會讓等待中的程序鎖到已刪除的檔案)。

use std::fs::{File, TryLockError};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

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

/// `ps` 的經過時間與紀錄時間可容許的差距：`etime` 只到秒，Linux 的 `etime` 以開機後的時間計算，
/// 牆上時鐘往前調 (NTP) 時兩者會差開。只要排除「重開機後 pid 被重用」(差距通常是幾分鐘以上)；
/// 誤判為存在是安全的一方 (不重建容器、不停止系統)，所以取寬
const SINCE_SLACK_SECS: u64 = 600;

/// pid 存在，且從 `since` (紀錄寫入的時間，程序啟動之後) 起就在執行。
/// 當機、重開機後殘留的紀錄，pid 被之後才啟動的程序重用時為 `false` (只看 `kill -0` 時 EPERM 會被當成存在)。
/// 讀不到經過時間時退回 [`alive`] (fail safe：視為存在)。
pub fn alive_since(pid: u32, since: SystemTime) -> bool {
    if pid == 0 || i32::try_from(pid).is_err() {
        return false;
    }
    match elapsed(pid) {
        Some(run) => {
            let age = SystemTime::now().duration_since(since).unwrap_or(Duration::ZERO);
            age.as_secs() <= run.saturating_add(SINCE_SLACK_SECS)
        }
        None => alive(pid),
    }
}

/// 程序已執行的秒數 (`ps -o etime=`，macOS 與 Linux 都有)；程序不存在或無法解析時為 `None`
fn elapsed(pid: u32) -> Option<u64> {
    let out = std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "etime="])
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_etime(std::str::from_utf8(&out.stdout).ok()?)
}

/// `[[DD-]HH:]MM:SS` → 秒
fn parse_etime(s: &str) -> Option<u64> {
    let s = s.trim();
    let (days, rest) = match s.split_once('-') {
        Some((d, r)) => (d.parse::<u64>().ok()?, r),
        None => (0, s),
    };
    let parts: Vec<&str> = rest.split(':').collect();
    if !(2..=3).contains(&parts.len())
        || parts
            .iter()
            .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let n: Vec<u64> = parts.iter().map(|p| p.parse().ok()).collect::<Option<_>>()?;
    let (h, m, sec) = match n[..] {
        [m, s] => (0, m, s),
        [h, m, s] => (h, m, s),
        _ => return None,
    };
    if (parts.len() == 2 && days > 0) || m >= 60 || sec >= 60 {
        return None;
    }
    Some(((days * 24 + h) * 60 + m) * 60 + sec)
}

/// 持有鎖的 pid；沒有人持有為 `None`；持有者剛取得、尚未寫入 pid 時為錯誤 (呼叫端視為啟動中)。
pub fn holder(p: &Path) -> Result<Option<u32>> {
    let mut f = match File::open(p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::io(p.display(), e)),
        Ok(f) => f,
    };
    match f.try_lock_shared() {
        // 共享鎖拿得到：沒有人持有獨佔鎖 (檔案關閉時釋放)
        Ok(()) => Ok(None),
        Err(TryLockError::WouldBlock) => match read_pid(&mut f) {
            Some(pid) => Ok(Some(pid)),
            None => Err(Error::new(format!("{}: the lock holder is starting", p.display()))),
        },
        Err(TryLockError::Error(e)) => Err(Error::io(p.display(), e)),
    }
}

/// 鎖檔記錄的 pid (不論是否有人持有；舊版 uran 的 pid 鎖檔只有這個)
pub fn recorded(p: &Path) -> Option<u32> {
    read_pid(&mut File::open(p).ok()?)
}

fn read_pid(f: &mut File) -> Option<u32> {
    let mut s = String::new();
    f.read_to_string(&mut s).ok()?;
    s.trim().parse().ok().filter(|p| *p != 0)
}

pub struct Lock {
    file: File,
}

/// 其他程序只是短暫以共享鎖查詢 ([`holder`]) 時不算被持有：重試的次數與間隔
const PROBE_RETRIES: u32 = 5;
const PROBE_WAIT: Duration = Duration::from_millis(20);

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
                    std::thread::sleep(Duration::from_secs(1));
                }
                Err(e) => return Err(e),
            }
        }
        Self::acquire_at(p, what)
    }

    /// 取得獨佔鎖；其他程序持有時回 `what` 開頭的錯誤。
    pub fn acquire_at(p: &Path, what: &str) -> Result<Self> {
        let p: PathBuf = p.to_path_buf();
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::io(dir.display(), e))?;
        }
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&p)
            .map_err(|e| Error::io(p.display(), e))?;
        let mut tries = 0;
        loop {
            match file.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if tries < PROBE_RETRIES => {
                    tries += 1;
                    std::thread::sleep(PROBE_WAIT);
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(Error::new(match read_pid(&mut file) {
                        Some(pid) => format!("{what} (pid {pid})"),
                        None => what.to_string(),
                    }));
                }
                Err(TryLockError::Error(e)) => return Err(Error::io(p.display(), e)),
            }
        }
        let io = |e| Error::io(p.display(), e);
        file.set_len(0).map_err(io)?;
        file.rewind().map_err(io)?;
        writeln!(file, "{}", std::process::id()).map_err(io)?;
        file.flush().map_err(io)?;
        Ok(Self { file })
    }
}

impl Lock {
    /// 交給子程序當 stdin：它結束前鎖都還在，即使這個程序先結束
    pub fn into_stdin(self) -> Result<std::process::Stdio> {
        let file = self.file.try_clone().map_err(|e| Error::io("lock", e))?;
        Ok(file.into())
    }
}

impl Drop for Lock {
    /// 清空 pid 後關閉檔案 (釋放鎖)；不刪除檔案
    fn drop(&mut self) {
        let _ = self.file.set_len(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 放開後的 [`holder`]：平行的測試 fork 子程序時，fork 到 exec 之間子程序也持有同一個 open file description，
    /// flock 要等它 exec (close-on-exec) 才真正放開。最多等 2 秒
    fn released(p: &Path) -> Result<Option<u32>> {
        let start = std::time::Instant::now();
        loop {
            let h = holder(p);
            if matches!(h, Ok(None)) || start.elapsed() > Duration::from_secs(2) {
                return h;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn lock_is_exclusive_and_released_on_drop() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("state/uran.lock");
        let l = Lock::acquire_at(&p, "busy").unwrap();
        assert_eq!(holder(&p).unwrap(), Some(std::process::id()));
        assert_eq!(
            Lock::acquire_at(&p, "busy").err().map(|e| e.0),
            Some(format!("busy (pid {})", std::process::id()))
        );
        drop(l);
        assert_eq!(released(&p).unwrap(), None);
        assert!(
            p.exists(),
            "the file is kept: removing it would split waiters onto two files"
        );
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "", "the pid is cleared");
        let _l = Lock::acquire_at(&p, "busy").unwrap();
    }

    /// 殘留的 pid 檔 (斷電、`kill -9`、舊版)：pid 不論存在 (被重用) 與否、內容不論是否可解析，沒有人持有鎖就取得
    #[test]
    fn leftover_content_does_not_block() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("uran.lock");
        for leftover in ["4194300\n", "1\n", &format!("{}\n", std::process::id()), "abc", ""] {
            std::fs::write(&p, leftover).unwrap();
            assert_eq!(released(&p).unwrap(), None, "{leftover:?}");
            let l = Lock::acquire_at(&p, "busy").unwrap();
            assert_eq!(
                std::fs::read_to_string(&p).unwrap(),
                format!("{}\n", std::process::id())
            );
            drop(l);
        }
        std::fs::write(&p, "4194300\n").unwrap();
        assert_eq!(recorded(&p), Some(4194300));
        std::fs::write(&p, "").unwrap();
        assert_eq!(recorded(&p), None);
    }

    /// 持有者剛取得、尚未寫入 pid：查詢者看到「啟動中」(錯誤)，搶鎖者看到被持有 (不是 unreadable 錯誤)
    #[test]
    fn holder_before_pid_is_written() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("uran.lock");
        let f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&p)
            .unwrap();
        f.try_lock().unwrap();
        assert!(holder(&p).is_err());
        assert_eq!(Lock::acquire_at(&p, "busy").err().map(|e| e.0), Some("busy".into()));
        drop(f);
        assert_eq!(released(&p).unwrap(), None);
    }

    /// 兩個 thread 同時搶 (另一個 open file description，同 flock 的跨程序語意)：同時只有一個持有
    #[test]
    fn concurrent_acquire_is_exclusive() {
        let tmp = tempfile::tempdir().unwrap();
        let p = std::sync::Arc::new(tmp.path().join("uran.lock"));
        let inside = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let max = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let hs: Vec<_> = (0..8)
            .map(|_| {
                let (p, inside, max) = (p.clone(), inside.clone(), max.clone());
                std::thread::spawn(move || {
                    for _ in 0..20 {
                        if let Ok(l) = Lock::acquire_at(&p, "busy") {
                            let n = inside.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                            max.fetch_max(n, std::sync::atomic::Ordering::SeqCst);
                            std::thread::sleep(Duration::from_millis(1));
                            inside.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                            drop(l);
                        }
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        assert_eq!(max.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn pid_beyond_pid_t_is_not_alive() {
        assert!(alive(std::process::id()));
        assert!(!alive(0));
        for pid in [i32::MAX as u32 + 1, 4_000_000_000, u32::MAX] {
            assert!(!alive(pid), "{pid}");
            assert!(!alive_since(pid, SystemTime::now()), "{pid}");
        }
    }

    #[test]
    fn etime_is_parsed() {
        for (s, want) in [
            ("00:05", Some(5)),
            ("  59:59\n", Some(3599)),
            ("01:00:00", Some(3600)),
            ("1-00:00:01", Some(86401)),
            ("12-03:04:05", Some(((12 * 24 + 3) * 60 + 4) * 60 + 5)),
            ("", None),
            ("5", None),
            ("1-05:06", None),
            ("00:60", None),
            ("aa:00", None),
            ("-1:00", None),
            ("1:2:3:4", None),
            ("+1:00", None),
        ] {
            assert_eq!(parse_etime(s), want, "{s:?}");
        }
    }

    /// 紀錄比程序早 (pid 被之後才啟動的程序重用)：不算存在；紀錄在程序啟動之後：存在
    #[test]
    fn record_older_than_the_process_is_stale() {
        let me = std::process::id();
        assert!(alive_since(me, SystemTime::now()));
        // 牆上時鐘往前調了幾分鐘 (紀錄看起來比程序早)：仍視為存在
        assert!(alive_since(me, SystemTime::now() - Duration::from_secs(5 * 60)));
        let old = SystemTime::now() - Duration::from_secs(10 * 365 * 24 * 3600);
        assert!(!alive_since(me, old));
        // pid 1：非 root 時 kill -0 為 EPERM，以前會被當成存在
        assert!(!alive_since(1, old));
        assert!(!alive_since(4194300, SystemTime::now()));
    }
}

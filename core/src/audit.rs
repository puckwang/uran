//! 主機端操作的稽核 JSONL (`state/audit/`，例如設定變更)。
//! `YYYY-MM-DD.jsonl` (UTC，0700 目錄，保存 90 天)，不掛給任何容器。
//!
//! 寫入失敗只輸出到 stderr，不中止操作 (使用者已接受「磁碟不該滿」的取捨)。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Map, Value, json};

use crate::error::{Error, Result};
use crate::time;

/// 主機端操作的稽核
pub const HOST_DIR: &str = "state/audit";
pub const RETENTION_DAYS: i64 = 90;
/// 最後一次清除過期日檔的日子 (UTC 日數)
static PRUNED_DAY: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(i64::MIN);

pub struct Audit {
    dir: PathBuf,
    source: &'static str,
    lock: Mutex<()>,
}

/// `YYYY-MM-DD.jsonl` 檔名才算稽核檔。
pub fn file_date(name: &str) -> Option<&str> {
    let d = name.strip_suffix(".jsonl")?;
    let b = d.as_bytes();
    (b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit()))
    .then_some(d)
}

impl Audit {
    /// 主機端操作 (`source` = `uran`)。
    /// 程序內第一次開啟時刪除超過 [`RETENTION_DAYS`] 的日檔 (daemon 長時間執行時，每天第一次寫入也會清一次)。
    pub fn open_host(root: &Path) -> Result<Self> {
        let a = Self::open_dir(&root.join(HOST_DIR), "uran")?;
        let today = time::now_ms().div_euclid(time::DAY_MS);
        if PRUNED_DAY.swap(today, std::sync::atomic::Ordering::SeqCst) != today {
            a.prune(time::now_ms());
        }
        Ok(a)
    }

    fn open_dir(dir: &Path, source: &'static str) -> Result<Self> {
        let dir = dir.to_path_buf();
        std::fs::create_dir_all(&dir).map_err(|e| Error::io(dir.display(), e))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| Error::io(dir.display(), e))?;
        }
        Ok(Self {
            dir,
            source,
            lock: Mutex::new(()),
        })
    }

    /// 寫入一筆：固定欄位 `ts`、`source`、`event`，再加上 `fields`。
    pub fn record(&self, event: &str, fields: Value) {
        if let Err(e) = self.try_record(event, fields) {
            eprintln!("{} audit: {}", self.source, e.0);
        }
    }

    /// 同 [`Audit::record`]，但寫入失敗時回傳錯誤 (呼叫端據此拒絕操作，fail closed)。
    pub fn try_record(&self, event: &str, fields: Value) -> Result<()> {
        let now = time::now_ms();
        let mut obj = Map::new();
        obj.insert("ts".into(), json!(time::rfc3339(now)));
        obj.insert("source".into(), json!(self.source));
        obj.insert("event".into(), json!(event));
        if let Value::Object(m) = fields {
            for (k, v) in m {
                obj.entry(k).or_insert(v);
            }
        }
        // 連同換行一次寫入：daemon 與 CLI 同時寫 (O_APPEND) 時不會接在同一行
        let line = Value::Object(obj).to_string() + "\n";
        let path = self.dir.join(format!("{}.jsonl", time::date(now)));
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let res = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut f| f.write_all(line.as_bytes()));
        res.map_err(|e| Error::io(path.display(), e))
    }

    /// 刪除超過保存期限的日檔 (依檔名日期)。
    pub fn prune(&self, now_ms: i64) {
        let cutoff = time::date(now_ms - RETENTION_DAYS * time::DAY_MS);
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if file_date(name).is_some_and(|d| d < cutoff.as_str()) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 多個程序 (各自的 [`Audit`]，不共用鎖) 同時寫：每行都是完整的一筆
    #[test]
    fn concurrent_writers_do_not_share_a_line() {
        let tmp = tempfile::tempdir().unwrap();
        std::thread::scope(|s| {
            for w in 0..4 {
                let a = Audit::open_host(tmp.path()).unwrap();
                s.spawn(move || (0..500).for_each(|n| a.record("x", json!({"w": w, "n": n}))));
            }
        });
        let mut lines = 0;
        for f in std::fs::read_dir(tmp.path().join(HOST_DIR)).unwrap() {
            for l in std::fs::read_to_string(f.unwrap().path()).unwrap().lines() {
                serde_json::from_str::<Value>(l).unwrap_or_else(|e| panic!("{e}: {l:?}"));
                lines += 1;
            }
        }
        assert_eq!(lines, 2000);
    }

    #[test]
    fn records_are_json_lines_with_fixed_fields() {
        let tmp = tempfile::tempdir().unwrap();
        let a = Audit::open_host(tmp.path()).unwrap();
        // 呼叫端欄位不可覆寫固定欄位
        a.record(
            "settings_changed",
            json!({"key": "network", "event": "forged", "source": "agent"}),
        );
        let file = tmp
            .path()
            .join(HOST_DIR)
            .join(format!("{}.jsonl", time::date(time::now_ms())));
        let text = std::fs::read_to_string(file).unwrap();
        let v: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(
            (v["event"].as_str(), v["source"].as_str(), v["key"].as_str()),
            (Some("settings_changed"), Some("uran"), Some("network"))
        );
    }

    #[test]
    fn prune_keeps_90_days() {
        let tmp = tempfile::tempdir().unwrap();
        let a = Audit::open_host(tmp.path()).unwrap();
        let now = time::days_from_civil(2026, 11, 7) * time::DAY_MS;
        // 2026-11-07 − 90 天 = 2026-08-09
        for name in [
            "2026-08-08.jsonl",
            "2026-08-09.jsonl",
            "2026-11-07.jsonl",
            "notes.txt",
            "2026-01-01.jsonl.bak",
        ] {
            std::fs::write(tmp.path().join(HOST_DIR).join(name), "").unwrap();
        }
        a.prune(now);
        let mut left: Vec<_> = std::fs::read_dir(tmp.path().join(HOST_DIR))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "2026-01-01.jsonl.bak",
                "2026-08-09.jsonl",
                "2026-11-07.jsonl",
                "notes.txt"
            ]
        );
    }

    #[test]
    fn file_date_is_strict() {
        assert_eq!(file_date("2026-11-07.jsonl"), Some("2026-11-07"));
        for n in [
            "2026-11-7.jsonl",
            "../2026-11-07.jsonl",
            "2026-11-07.json",
            "2026a11-07.jsonl",
            "x2026-11-07.jsonl",
        ] {
            assert_eq!(file_date(n), None, "{n}");
        }
    }
}

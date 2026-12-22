//! 稽核紀錄：每個請求一筆 JSON Lines，可同時輸出到 stdout 與每日檔案。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc::{Receiver, Sender, channel};
use tokio::task::JoinHandle;

use crate::adapters::Kind;
use crate::config::AuditConfig;
use crate::policy::Decision;

/// 待寫入紀錄的上限；寫入端卡住時避免記憶體無限成長
const QUEUE_CAPACITY: usize = 100_000;
/// 稽核檔寫入失敗後，多久重試一次
const RETRY: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Serialize)]
pub struct Event {
    pub ts: String,
    pub request_id: String,
    pub client_ip: String,
    /// 來源 IP 符合的 `[[clients]]` 名稱 (uran 的 Environment)；不符時為 null
    pub client_name: Option<String>,
    pub user_agent: Option<String>,
    pub method: String,
    pub path: String,
    pub ecosystem: Option<&'static str>,
    pub kind: Kind,
    pub package: Option<String>,
    pub version: Option<String>,
    pub upstream: Option<String>,
    /// 多個上游 (`upstreams`) 時，實際請求的上游名稱
    pub upstream_name: Option<String>,
    /// 因 redirect 到公有 registry 而視為沒有這個套件的上游 (`public_redirect = "next"`)，依查詢順序
    pub deferred_upstreams: Vec<String>,
    pub decision: Decision,
    pub reason: &'static str,
    pub upstream_status: Option<u16>,
    pub status: u16,
    pub bytes: u64,
    pub sha256: Option<String>,
    /// 回應是否完整送出 (串流中斷時為 false)
    pub complete: bool,
    pub duration_ms: u64,
    #[serde(skip)]
    started: Option<Instant>,
}

impl Event {
    pub fn new(request_id: String, client_ip: String, user_agent: Option<String>, method: &str, path: &str) -> Self {
        Self {
            ts: rfc3339(SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default()),
            request_id,
            client_ip,
            client_name: None,
            user_agent,
            method: method.to_string(),
            path: path.to_string(),
            ecosystem: None,
            kind: Kind::Other,
            package: None,
            version: None,
            upstream: None,
            upstream_name: None,
            deferred_upstreams: Vec::new(),
            decision: Decision::Allow,
            reason: "",
            upstream_status: None,
            status: 0,
            bytes: 0,
            sha256: None,
            complete: false,
            duration_ms: 0,
            started: Some(Instant::now()),
        }
    }
}

/// 稽核紀錄的寫入端，可自由 clone。
///
/// 不健康時 `/healthz` 回 503，`enforce` 的請求全部拒絕：
/// - 稽核檔寫不進去：留住那一筆，每 [`RETRY`] 重試，補寫成功後自動恢復
/// - 已遺失紀錄 (佇列滿、stdout 寫入失敗)：不會自動恢復，需重啟
#[derive(Clone)]
pub struct Audit {
    tx: Sender<Event>,
    health: Arc<Health>,
}

#[derive(Default)]
struct Health {
    /// 稽核檔目前寫不進去 (紀錄還留著)
    stalled: AtomicBool,
    /// 有紀錄遺失
    lost: AtomicBool,
}

impl Health {
    fn ok(&self) -> bool {
        !self.stalled.load(Ordering::Relaxed) && !self.lost.load(Ordering::Relaxed)
    }
}

impl Audit {
    /// 送出一筆紀錄，不阻塞請求。佇列已滿時丟棄並標記為不健康。
    pub fn emit(&self, mut event: Event) {
        if let Some(t) = event.started.take() {
            event.duration_ms = t.elapsed().as_millis() as u64;
        }
        if let Err(e) = self.tx.try_send(event) {
            self.health.lost.store(true, Ordering::Relaxed);
            tracing::error!("audit event dropped: {e}");
        }
    }

    pub fn is_healthy(&self) -> bool {
        self.health.ok()
    }

    /// 測試用：直接拿到紀錄。
    pub fn channel() -> (Self, Receiver<Event>) {
        let (tx, rx) = channel(QUEUE_CAPACITY);
        let health = Arc::default();
        (Self { tx, health }, rx)
    }

    /// 啟動背景寫入。所有 `Audit` 都 drop 後，寫完剩餘紀錄才結束。
    pub fn spawn(cfg: &AuditConfig) -> std::io::Result<(Self, JoinHandle<()>)> {
        if let Some(dir) = &cfg.dir {
            std::fs::create_dir_all(dir)?;
        }
        let (audit, rx) = Self::channel();
        let handle = tokio::spawn(write_loop(
            rx,
            cfg.stdout,
            cfg.dir.clone(),
            cfg.retention_days,
            audit.health.clone(),
        ));
        Ok((audit, handle))
    }
}

async fn write_loop(
    mut rx: Receiver<Event>,
    stdout: bool,
    dir: Option<PathBuf>,
    retention_days: u32,
    health: Arc<Health>,
) {
    let lost = |what: &str, e: &dyn std::fmt::Display| {
        health.lost.store(true, Ordering::Relaxed);
        tracing::error!("{what}: {e}");
    };
    let mut out = tokio::io::stdout();
    let mut file = dir.map(|dir| DailyFile {
        dir,
        retention_days,
        open: None,
        torn: None,
        pruned_day: None,
    });

    while let Some(event) = rx.recv().await {
        let mut line = match serde_json::to_string(&event) {
            Ok(l) => l,
            Err(e) => {
                lost("cannot serialize audit event", &e);
                continue;
            }
        };
        line.push('\n');

        if stdout && let Err(e) = write_flush(&mut out, line.as_bytes()).await {
            lost("cannot write audit to stdout", &e);
        }

        let Some(file) = &mut file else { continue };
        let date = event.ts.get(..10).unwrap_or("unknown");
        while let Err(e) = file.append(date, line.as_bytes()).await {
            if !health.stalled.swap(true, Ordering::Relaxed) {
                tracing::error!("cannot write audit file, retrying: {e}");
            }
            // 正在關閉：不再等，這一筆遺失
            if rx.is_closed() {
                lost("audit event dropped at shutdown", &e);
                break;
            }
            tokio::time::sleep(RETRY).await;
        }
        if !health.lost.load(Ordering::Relaxed) && health.stalled.swap(false, Ordering::Relaxed) {
            tracing::info!("audit file is writable again; no record was lost");
        }
    }
}

/// 每日稽核檔 (`audit-<日期>.jsonl`)，只有這裡寫入。
struct DailyFile {
    dir: PathBuf,
    retention_days: u32,
    /// (日期, 檔案, 已完整寫入的長度)
    open: Option<(String, tokio::fs::File, u64)>,
    /// 上次只寫了一部分的檔案與寫入前的長度：再寫之前先截回，不留下半行
    torn: Option<(PathBuf, u64)>,
    /// 只在日期前進時清檔：跨午夜時事件時間交錯，不會每筆都掃目錄
    pruned_day: Option<i64>,
}

impl DailyFile {
    /// 寫入一行；失敗時可以同一行重試。
    async fn append(&mut self, date: &str, line: &[u8]) -> Result<(), String> {
        let at = |p: &std::path::Path, e: std::io::Error| format!("{}: {e}", p.display());
        if let Some((path, len)) = &self.torn {
            // 檔案已被刪除或清空 (例如騰出磁碟空間)：沒有半行要截；不可用 set_len 把檔案加長
            match tokio::fs::OpenOptions::new().write(true).open(path).await {
                Ok(f) if f.metadata().await.map_err(|e| at(path, e))?.len() > *len => {
                    f.set_len(*len).await.map_err(|e| at(path, e))?;
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(at(path, e)),
            }
            self.torn = None;
        }
        let name = format!("audit-{date}.jsonl");
        let path = self.dir.join(&name);
        if self.open.as_ref().is_none_or(|(d, ..)| d != date) {
            self.open = None;
            let f = tokio::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .await
                .map_err(|e| at(&path, e))?;
            let len = f.metadata().await.map_err(|e| at(&path, e))?.len();
            // 換日 (含啟動後第一筆) 時清除過期檔；失敗只記 log，不影響稽核寫入
            let day = audit_file_day(&name);
            if let Some(day) = day.filter(|d| self.retention_days > 0 && self.pruned_day.is_none_or(|p| *d > p)) {
                prune(&self.dir, day, self.retention_days).await;
                self.pruned_day = Some(day);
            }
            self.open = Some((date.to_string(), f, len));
        }
        if let Some((_, f, len)) = &mut self.open {
            if let Err(e) = write_flush(f, line).await {
                self.torn = Some((path.clone(), *len));
                self.open = None;
                return Err(at(&path, e));
            }
            *len += line.len() as u64;
        }
        Ok(())
    }
}

/// `audit-YYYY-MM-DD.jsonl` 的日期 (1970-01-01 起算天數)；其他檔名回傳 `None`，不會被刪。
fn audit_file_day(name: &str) -> Option<i64> {
    let date = name.strip_prefix("audit-")?.strip_suffix(".jsonl")?;
    let b = date.as_bytes();
    let digits = |r: std::ops::Range<usize>| -> Option<i64> {
        b.get(r.clone())?
            .iter()
            .all(u8::is_ascii_digit)
            .then(|| date[r].parse().ok())?
    };
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let (y, m, d) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
    ((1..=12).contains(&m) && (1..=31).contains(&d)).then(|| days_from_civil(y, m, d))
}

/// 要刪除的檔名。基準日為「今天」與「既有檔案中最新日期的隔天」兩者較早者：
/// 主機時鐘跳到未來時不會一次刪光歷史；一段時間沒有紀錄時只會少刪 (fail safe)。
/// 距基準日已達 `keep_days` 天者刪除；今天與未來的檔案不刪。
fn expired<'a>(names: &[&'a str], today: i64, keep_days: u32) -> Vec<&'a str> {
    let newest_before_today = names
        .iter()
        .filter_map(|n| audit_file_day(n))
        .filter(|d| *d < today)
        .max();
    let reference = newest_before_today.map_or(today, |d| today.min(d + 1));
    names
        .iter()
        .copied()
        .filter(|n| audit_file_day(n).is_some_and(|day| reference - day >= i64::from(keep_days)))
        .collect()
}

/// 刪除過期的稽核檔；只處理一般檔案 (symlink 與目錄不動)。
async fn prune(dir: &std::path::Path, today: i64, keep_days: u32) {
    let mut entries = match tokio::fs::read_dir(dir).await {
        Ok(e) => e,
        Err(e) => return tracing::warn!("cannot list {}: {e}", dir.display()),
    };
    let mut names = Vec::new();
    while let Ok(Some(entry)) = entries.next_entry().await {
        if entry.file_type().await.is_ok_and(|t| t.is_file())
            && let Some(n) = entry.file_name().to_str()
        {
            names.push(n.to_string());
        }
    }
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    for name in expired(&names, today, keep_days) {
        let path = dir.join(name);
        match tokio::fs::remove_file(&path).await {
            Ok(()) => tracing::info!("removed expired audit file {}", path.display()),
            Err(e) => tracing::warn!("cannot remove {}: {e}", path.display()),
        }
    }
}

/// (年, 月, 日) → 1970-01-01 起算的天數。Howard Hinnant 的 days_from_civil 演算法。
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// UNIX 時間 → RFC 3339 (UTC，毫秒)，例：`2026-10-28T01:23:45.678Z`。
fn rfc3339(since_epoch: Duration) -> String {
    let secs = since_epoch.as_secs() as i64;
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    let sod = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        sod / 3600,
        sod % 3600 / 60,
        sod % 60,
        since_epoch.subsec_millis()
    )
}

/// 1970-01-01 起算的天數 → (年, 月, 日)。Howard Hinnant 的 civil_from_days 演算法。
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

async fn write_flush<W: tokio::io::AsyncWrite + Unpin>(w: &mut W, buf: &[u8]) -> std::io::Result<()> {
    w.write_all(buf).await?;
    w.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event() -> Event {
        Event::new("id".into(), "127.0.0.1".into(), None, "GET", "/npm/x")
    }

    #[test]
    fn full_queue_marks_unhealthy() {
        let (audit, _rx) = Audit::channel();
        for _ in 0..QUEUE_CAPACITY {
            audit.emit(event());
        }
        assert!(audit.is_healthy());
        audit.emit(event());
        assert!(!audit.is_healthy());
    }

    async fn until(what: &str, f: impl Fn() -> bool) {
        for _ in 0..100 {
            if f() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("timeout: {what}");
    }

    /// 稽核檔寫不進去：不健康；可寫後補寫留住的紀錄 (一筆不少、依序) 才恢復
    #[tokio::test]
    async fn recovers_only_after_the_held_records_are_written() {
        let dir = std::env::temp_dir().join(format!("portia-recover-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (audit, rx) = Audit::channel();
        let writer = tokio::spawn(write_loop(rx, false, Some(dir.clone()), 0, audit.health.clone()));
        let mut ids = Vec::new();
        for i in 0..3 {
            let mut ev = event();
            ev.ts = "2026-11-04T00:00:00.000Z".into();
            ev.request_id = format!("r{i}");
            ids.push(ev.request_id.clone());
            audit.emit(ev);
        }
        until("unhealthy", || !audit.is_healthy()).await;
        // 還寫不進去：維持不健康 (超過一次重試的時間)
        tokio::time::sleep(RETRY + Duration::from_millis(200)).await;
        assert!(!audit.is_healthy());
        std::fs::create_dir_all(&dir).unwrap();
        until("recovered", || audit.is_healthy()).await;
        drop(audit);
        writer.await.unwrap();
        let text = std::fs::read_to_string(dir.join("audit-2026-11-04.jsonl")).unwrap();
        let got: Vec<String> = text
            .lines()
            .map(|l| {
                serde_json::from_str::<serde_json::Value>(l).unwrap()["request_id"]
                    .as_str()
                    .unwrap()
                    .into()
            })
            .collect();
        assert_eq!(got, ids);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 有紀錄遺失 (佇列滿) 時，稽核檔恢復可寫也不恢復健康
    #[tokio::test]
    async fn lost_records_keep_it_unhealthy() {
        let dir = std::env::temp_dir().join(format!("portia-lost-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (audit, rx) = Audit::channel();
        for _ in 0..=QUEUE_CAPACITY {
            audit.emit(event());
        }
        // 只留幾筆：不必寫完十萬筆
        let mut rx = rx;
        while rx.len() > 3 {
            rx.recv().await.unwrap();
        }
        let writer = tokio::spawn(write_loop(rx, false, Some(dir.clone()), 0, audit.health.clone()));
        let health = audit.health.clone();
        drop(audit);
        writer.await.unwrap();
        assert!(!health.ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 關閉時仍寫不進去：不無限重試，結束後仍是不健康
    #[tokio::test]
    async fn unwritable_dir_does_not_block_shutdown() {
        let (audit, rx) = Audit::channel();
        let writer = tokio::spawn(write_loop(
            rx,
            false,
            Some(PathBuf::from("/nonexistent/portia-audit")),
            0,
            audit.health.clone(),
        ));
        audit.emit(event());
        let health = audit.health.clone();
        drop(audit);
        tokio::time::timeout(Duration::from_secs(5), writer)
            .await
            .expect("shutdown")
            .unwrap();
        assert!(!health.ok());
    }

    /// 只寫了一部分的行 (例如磁碟滿)：重試前截掉，檔案內沒有半行
    #[tokio::test]
    async fn a_torn_line_is_removed_before_the_retry() {
        let dir = std::env::temp_dir().join(format!("portia-torn-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("audit-2026-11-04.jsonl");
        std::fs::write(&path, "{\"a\":1}\n{\"b\"").unwrap();
        let mut f = DailyFile {
            dir: dir.clone(),
            retention_days: 0,
            open: None,
            torn: Some((path.clone(), 8)),
            pruned_day: None,
        };
        f.append("2026-11-04", b"{\"b\":2}\n").await.unwrap();
        f.append("2026-11-04", b"{\"c\":3}\n").await.unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "{\"a\":1}\n{\"b\":2}\n{\"c\":3}\n"
        );
        assert_eq!(f.open.as_ref().unwrap().2, 24, "length is tracked");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 只寫了一部分之後，檔案被刪除或清空 (騰出磁碟空間)：照常補寫，不卡住也不填入 NUL
    #[tokio::test]
    async fn a_deleted_or_emptied_file_does_not_block_the_retry() {
        for emptied in [false, true] {
            let dir = std::env::temp_dir().join(format!("portia-freed-{emptied}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("audit-2026-11-04.jsonl");
            if emptied {
                std::fs::write(&path, "").unwrap();
            }
            let mut f = DailyFile {
                dir: dir.clone(),
                retention_days: 0,
                open: None,
                torn: Some((path.clone(), 8)),
                pruned_day: None,
            };
            let r = f.append("2026-11-04", b"{\"b\":2}\n").await;
            assert_eq!(r, Ok(()), "emptied: {emptied}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"b\":2}\n");
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn audit_file_names() {
        // date -u -d 2026-11-04 +%s / 86400 = 20761
        assert_eq!(audit_file_day("audit-2026-11-04.jsonl"), Some(20_761));
        assert_eq!(audit_file_day("audit-1970-01-01.jsonl"), Some(0));
        for bad in [
            "audit-2026-11-04.jsonl.bak",
            "audit-2026-11-4.jsonl",
            "audit-2026-13-01.jsonl",
            "audit-2026-11-04x.jsonl",
            "audit-../etc.jsonl",
            "x-2026-11-04.jsonl",
            "audit-2026-11-04.json",
            "audit-２０２６-11-04.jsonl",
            "audit-+026-11-04.jsonl",
        ] {
            assert_eq!(audit_file_day(bad), None, "{bad}");
        }
    }

    const TODAY: i64 = 20_761; // 2026-11-04

    #[test]
    fn expired_keeps_exactly_retention_days() {
        // 保留 90 天 (含今天 2026-11-04)：2026-08-07 起保留，2026-08-06 以前刪除
        // date -u -d @$((20671*86400)) +%F = 2026-08-06
        let names = [
            "audit-2026-11-04.jsonl",
            "audit-2026-11-03.jsonl",
            "audit-2026-08-07.jsonl",
            "audit-2026-08-06.jsonl",
            "audit-2025-01-01.jsonl",
            "audit-2026-12-01.jsonl",
            "notes.txt",
            "audit-bad.jsonl",
        ];
        assert_eq!(
            expired(&names, TODAY, 90),
            ["audit-2026-08-06.jsonl", "audit-2025-01-01.jsonl"]
        );
        // 只保留今天：昨天以前 (11-03、08-07、08-06、2025-01-01) 刪除；今天與未來 (12-01) 保留
        assert_eq!(expired(&names, TODAY, 1).len(), 4);
    }

    #[test]
    fn clock_jump_to_future_does_not_wipe_history() {
        // 時鐘跳到 2030-01-01 (date -u -d 2030-01-01 +%s / 86400 = 21915)：基準仍是最新檔 (11-04) 的隔天 11-05 (20762)，
        // 保留 08-08 起的 90 天；08-07 (20672) 與更早的刪除
        let names = [
            "audit-2030-01-01.jsonl",
            "audit-2026-11-04.jsonl",
            "audit-2026-08-07.jsonl",
            "audit-2026-08-05.jsonl",
        ];
        assert_eq!(
            expired(&names, 21_915, 90),
            ["audit-2026-08-07.jsonl", "audit-2026-08-05.jsonl"]
        );
    }

    #[test]
    fn gap_without_records_only_deletes_less() {
        // 最新檔為 10 天前 (10-25)：基準為 10-26，比今天早，因此 08-07 之前 10 天的檔案也保留
        let names = [
            "audit-2026-10-25.jsonl",
            "audit-2026-07-29.jsonl",
            "audit-2026-07-28.jsonl",
        ];
        // 10-26 = 20752；20752 - 90 = 20662 = 2026-07-28 → 只刪 07-28
        assert_eq!(expired(&names, TODAY, 90), ["audit-2026-07-28.jsonl"]);
    }

    #[tokio::test]
    async fn prune_removes_only_expired_regular_files() {
        let tmp = std::env::temp_dir().join(format!("portia-prune-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        for n in [
            "audit-2026-11-04.jsonl",
            "audit-2026-11-03.jsonl",
            "audit-2026-01-01.jsonl",
            "keep.txt",
        ] {
            std::fs::write(tmp.join(n), "x").unwrap();
        }
        std::fs::create_dir(tmp.join("audit-2025-01-01.jsonl")).unwrap();
        #[cfg(unix)]
        {
            let outside = tmp.join("outside");
            std::fs::write(&outside, "x").unwrap();
            std::os::unix::fs::symlink(&outside, tmp.join("audit-2025-02-01.jsonl")).unwrap();
        }
        prune(&tmp, TODAY, 90).await;
        assert!(tmp.join("audit-2026-11-04.jsonl").exists());
        assert!(tmp.join("audit-2026-11-03.jsonl").exists());
        assert!(!tmp.join("audit-2026-01-01.jsonl").exists());
        assert!(tmp.join("keep.txt").exists());
        assert!(tmp.join("audit-2025-01-01.jsonl").is_dir());
        #[cfg(unix)]
        {
            assert!(tmp.join("outside").exists());
            assert!(std::fs::symlink_metadata(tmp.join("audit-2025-02-01.jsonl")).is_ok());
        }
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn rfc3339_matches_known_dates() {
        let cases = [
            (0, "1970-01-01T00:00:00.000Z"),
            (951_782_400, "2000-02-29T00:00:00.000Z"),
            (1_709_251_199, "2024-02-29T23:59:59.000Z"),
            (1_761_615_825, "2025-10-28T01:43:45.000Z"),
            (4_102_444_799, "2099-12-31T23:59:59.000Z"),
        ];
        for (secs, expected) in cases {
            assert_eq!(rfc3339(Duration::from_secs(secs)), expected);
        }
        assert_eq!(rfc3339(Duration::from_millis(1_234)), "1970-01-01T00:00:01.234Z");
    }
}

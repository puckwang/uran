//! 另一台主機的 uran 送來的寫入 (`docs/hosts.md`「斷線」) 與 WebUI 送出的訊息：同一個編號只執行一次。`host_requests` 表，是 [`Store`] 的子模組。

use rusqlite::{OptionalExtension, params};

use super::Store;
use crate::error::Result;
use crate::time;

/// 結果保留多久 (毫秒)：對方斷線後只在這次操作的時限內重送，一天已遠超過
pub const KEEP_MS: i64 = time::DAY_MS;

/// [`Store::host_request_begin`] 的結果
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Begin {
    /// 第一次收到：由呼叫端執行
    New,
    /// 收過，有結果時附上 (`None` 為還在執行，或執行時 daemon 中斷了)
    Seen(Option<String>),
    /// 同一個編號、不同的內容
    Conflict,
}

impl Store {
    /// 執行之前登記；之後才執行，所以中斷時留下的是「收過、沒有結果」，不會再執行一次
    pub fn host_request_begin(&self, id: &str, hash: &str) -> Result<Begin> {
        self.immediate(|| {
            let seen: Option<(String, Option<String>)> = self
                .conn
                .query_row("SELECT hash, reply FROM host_requests WHERE id = ?1", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()
                .map_err(|e| self.db(e))?;
            match seen {
                Some((h, reply)) if h == hash => Ok(Begin::Seen(reply)),
                Some(_) => Ok(Begin::Conflict),
                None => self
                    .conn
                    .execute(
                        "INSERT INTO host_requests (id, hash, created_ms) VALUES (?1, ?2, ?3)",
                        params![id, hash, time::now_ms()],
                    )
                    .map(|_| Begin::New)
                    .map_err(|e| self.db(e)),
            }
        })
    }

    pub fn host_request_finish(&self, id: &str, reply: &str) -> Result<()> {
        self.conn
            .execute("UPDATE host_requests SET reply = ?2 WHERE id = ?1", params![id, reply])
            .map(|_| ())
            .map_err(|e| self.db(e))
    }

    /// 執行完的結果；還沒有時為 `None`
    pub fn host_request_reply(&self, id: &str) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT reply FROM host_requests WHERE id = ?1", [id], |r| r.get(0))
            .optional()
            .map(Option::flatten)
            .map_err(|e| self.db(e))
    }

    /// 什麼都沒做的請求：之後可以用同一個編號再執行
    pub fn host_request_forget(&self, id: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM host_requests WHERE id = ?1", [id])
            .map(|_| ())
            .map_err(|e| self.db(e))
    }

    pub fn host_requests_prune(&self, now_ms: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM host_requests WHERE created_ms < ?1", [now_ms - KEEP_MS])
            .map(|_| ())
            .map_err(|e| self.db(e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_runs_once() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let s = Store::open(&home).unwrap();
        assert_eq!(s.host_request_begin("a", "h1").unwrap(), Begin::New);
        assert_eq!(s.host_request_begin("a", "h1").unwrap(), Begin::Seen(None));
        assert_eq!(s.host_request_begin("a", "h2").unwrap(), Begin::Conflict);
        s.host_request_finish("a", "{}").unwrap();
        assert_eq!(s.host_request_begin("a", "h1").unwrap(), Begin::Seen(Some("{}".into())));
        // 剛好一天時還在，超過才清掉
        let created: i64 = s
            .conn
            .query_row("SELECT created_ms FROM host_requests", [], |r| r.get(0))
            .unwrap();
        s.host_requests_prune(created + KEEP_MS).unwrap();
        assert_ne!(s.host_request_begin("a", "h1").unwrap(), Begin::New);
        s.host_requests_prune(created + KEEP_MS + 1).unwrap();
        assert_eq!(s.host_request_begin("a", "h1").unwrap(), Begin::New);
    }
}

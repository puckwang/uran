//! Agent 分享給其他主機連的 server (`docs/hosts.md`「連 server」)。[`Store`] 的子模組。

use rusqlite::{OptionalExtension, Row, params};

use super::Store;
use crate::error::Result;

/// 一個分享。`source`、`target` 為信箱的代號 ([`crate::hosts::peer_of`])，空的為這台
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Share {
    /// 32 個十六進位數字，每一台相同
    pub id: String,
    /// server 在哪一台
    pub source: String,
    /// 從哪一台連
    pub target: String,
    /// 其他主機的為 `<主機>:<Agent>`
    pub from_agent: String,
    pub to_agent: String,
    /// server 所在的 Environment (在它那一台的名稱)
    pub from_env: String,
    /// 在哪個 Environment 開 port；只有連的那台知道
    pub to_env: String,
    /// server 在它的容器內的 port
    pub port: u16,
    /// 連的那台的容器內開的 port
    pub local: Option<u16>,
    pub created_ms: i64,
    pub expires_ms: i64,
}

const COLS: &str = "id, source, target, from_agent, to_agent, from_env, to_env, port, local, created_ms, expires_ms";

fn row(r: &Row) -> rusqlite::Result<Share> {
    Ok(Share {
        id: r.get(0)?,
        source: r.get(1)?,
        target: r.get(2)?,
        from_agent: r.get(3)?,
        to_agent: r.get(4)?,
        from_env: r.get(5)?,
        to_env: r.get(6)?,
        port: r.get(7)?,
        local: r.get(8)?,
        created_ms: r.get(9)?,
        expires_ms: r.get(10)?,
    })
}

impl Store {
    /// 編號重複時失敗
    pub fn share_add(&self, s: &Share) -> Result<()> {
        self.conn
            .execute(
                &format!("INSERT INTO server_shares ({COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"),
                params![
                    s.id,
                    s.source,
                    s.target,
                    s.from_agent,
                    s.to_agent,
                    s.from_env,
                    s.to_env,
                    s.port,
                    s.local,
                    s.created_ms,
                    s.expires_ms
                ],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 全部，依建立的順序 (含過期、還沒清掉的)
    pub fn shares(&self) -> Result<Vec<Share>> {
        let mut q = self
            .conn
            .prepare(&format!("SELECT {COLS} FROM server_shares ORDER BY created_ms, id"))
            .map_err(|e| self.db(e))?;
        let rows = q.query_map([], row).map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    pub fn share(&self, id: &str) -> Result<Option<Share>> {
        self.conn
            .query_row(&format!("SELECT {COLS} FROM server_shares WHERE id = ?1"), [id], row)
            .optional()
            .map_err(|e| self.db(e))
    }

    pub fn share_local(&self, id: &str, local: u16) -> Result<()> {
        self.conn
            .execute("UPDATE server_shares SET local = ?2 WHERE id = ?1", params![id, local])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 回傳有沒有這一筆
    pub fn share_remove(&self, id: &str) -> Result<bool> {
        self.conn
            .execute("DELETE FROM server_shares WHERE id = ?1", [id])
            .map(|n| n > 0)
            .map_err(|e| self.db(e))
    }
}

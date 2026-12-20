//! 用量的新欄位：
//! - `cache_creation_1h_tokens`：1 小時 TTL 的 cache write (含在 `cache_creation_tokens` 內)，金額依 TTL 計算
//!   (`pricing`)。之前的列為 0 (以 5 分鐘計)
//! - `claude_session`：Claude Code 的 session id (hook 輸入的 `session_id`)。`session` 是 uran 的
//!   `URAN_SESSION` (WebUI 對話每回合一個)，用量分析以這個欄位合併同一段對話、找 transcript。之前的列為 NULL

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026121701,
    name: "usage_columns",
    sql: "
    ALTER TABLE usage ADD COLUMN cache_creation_1h_tokens INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE usage ADD COLUMN claude_session TEXT;
    CREATE INDEX usage_claude_session ON usage (agent, claude_session);
    ",
};

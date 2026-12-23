//! Agent 以 `notify_user` 發的通知記下是哪一段對話 (終端機的 session 為 NULL)，與發的時候是否處理過不受信任的內容。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122331,
    name: "notice_chat",
    sql: "
    ALTER TABLE notices ADD COLUMN chat_id TEXT;
    ALTER TABLE notices ADD COLUMN untrusted INTEGER NOT NULL DEFAULT 0;
",
};

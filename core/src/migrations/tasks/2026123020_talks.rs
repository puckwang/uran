//! 用量分析的關係圖：誰找誰 ([`crate::tasks::talks`])。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026123020,
    name: "talks",
    // 由主機的稽核讀入，不存內容。from_agent 為空字串：你。chat 為 NULL：稽核沒有記是哪段對話
    // talks_read：每個日檔讀到第幾個 byte
    sql: "
    CREATE TABLE talks (
        ts_ms INTEGER NOT NULL,
        kind TEXT NOT NULL,
        from_agent TEXT NOT NULL,
        from_chat TEXT,
        to_agent TEXT NOT NULL,
        to_chat TEXT,
        thread INTEGER NOT NULL
    );
    CREATE INDEX talks_ts ON talks (ts_ms);
    CREATE INDEX talks_to ON talks (to_chat) WHERE thread != 0;
    CREATE TABLE talks_read (
        day TEXT PRIMARY KEY,
        offset INTEGER NOT NULL
    );
",
};

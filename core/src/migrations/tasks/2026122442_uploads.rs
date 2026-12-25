//! 使用者在對話中上傳的檔案 (`docs/web/chats.md`「附加檔案」)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122442,
    name: "uploads",
    // slot：Environment 的編號 (檔案所在的目錄)；done：檔案完整了；chat：附在哪段對話，NULL 為還沒送出
    sql: "
    CREATE TABLE uploads (
        id TEXT PRIMARY KEY,
        agent TEXT NOT NULL,
        slot INTEGER NOT NULL,
        name TEXT NOT NULL,
        bytes INTEGER NOT NULL,
        mime TEXT NOT NULL DEFAULT '',
        done INTEGER NOT NULL DEFAULT 0,
        chat TEXT,
        created_ms INTEGER NOT NULL
    );
    CREATE INDEX uploads_chat ON uploads (chat);
",
};

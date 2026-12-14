//! 回合進行中送出的訊息 (`chat_inbox`)：排入，回合結束後合併成下一個回合自動開始 (開始後才刪除，daemon 重啟後仍在)；
//! 開始前使用者可以取消。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026121401,
    name: "chat_inbox",
    sql: "
    CREATE TABLE chat_inbox (
        id INTEGER PRIMARY KEY,
        chat TEXT NOT NULL,
        text TEXT NOT NULL,
        created_ms INTEGER NOT NULL
    );
    CREATE INDEX chat_inbox_chat ON chat_inbox (chat);
",
};

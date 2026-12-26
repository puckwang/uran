//! 使用者在主對話說的話 (`chat_said`)，主對話以 `quote` 原文轉給 Thread；`quote` 欄是排入的訊息附上的原文。
//! `inbox`：排入的一則在 `chat_inbox` 的 id，取消時一併刪除。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122610,
    name: "chat_quotes",
    sql: "
    CREATE TABLE chat_said (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        chat TEXT NOT NULL,
        text TEXT NOT NULL,
        inbox INTEGER
    );
    CREATE INDEX chat_said_chat ON chat_said (chat);
    ALTER TABLE chat_queue ADD COLUMN quote TEXT;
    ALTER TABLE chat_inbox ADD COLUMN quote TEXT;
",
};

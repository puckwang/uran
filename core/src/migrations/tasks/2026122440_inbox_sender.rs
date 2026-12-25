//! 回合進行中排入的訊息 (`chat_inbox`) 來自主對話時，記下它的 Agent (使用者的為 NULL)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122440,
    name: "inbox_sender",
    sql: "
    ALTER TABLE chat_inbox ADD COLUMN sender TEXT;
",
};

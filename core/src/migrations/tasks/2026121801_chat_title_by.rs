//! 對話標題的來源 (`chats.title_by`)：`auto` (第一句)、`agent` (agent 以 `set_title` 命名)、`user` (使用者改名)。
//! 使用者改過的標題 agent 不再覆蓋。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026121801,
    name: "chat_title_by",
    sql: "ALTER TABLE chats ADD COLUMN title_by TEXT NOT NULL DEFAULT 'auto';",
};

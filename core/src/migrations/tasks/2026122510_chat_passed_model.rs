//! 對話上一次帶給 claude 的 `--model` (`chats.passed_model`)：claude 接續 session 時會沿用上一個回合的模型，
//! 改回沒有指定時要明確帶入 (`docs/web/chats.md`)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122510,
    name: "chat_passed_model",
    sql: "ALTER TABLE chats ADD COLUMN passed_model TEXT;",
};

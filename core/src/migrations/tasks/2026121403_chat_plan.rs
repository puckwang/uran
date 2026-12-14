//! 對話的計畫 (`chats.plan`)：agent 以 Task 工具 (TodoWrite、TaskCreate、TaskUpdate) 列出的步驟與狀態 (JSON)，
//! 由 daemon 讀 claude 的輸出時更新，WebUI 顯示進度。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026121403,
    name: "chat_plan",
    sql: "ALTER TABLE chats ADD COLUMN plan TEXT;",
};

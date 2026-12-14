//! 主對話的 Thread 通知給使用者看的形式 (`chat_wakes.shown`)：`thread:<id>:<狀態>`，WebUI 顯示為頭像、Thread 標題與狀態；
//! 給 agent 的原文 (`text`) 不變。遷移前的通知為 NULL (顯示原文)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026121404,
    name: "wake_shown",
    sql: "ALTER TABLE chat_wakes ADD COLUMN shown TEXT;",
};

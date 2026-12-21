//! 對話最近一個回合實際使用的模型 (`chats.model`，claude 的 init 回報)：WebUI 對話畫面顯示。
//! 之前只記在記憶體 (主對話代核准判斷 Opus 用)，回合結束後就看不到。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122105,
    name: "chat_model",
    sql: "ALTER TABLE chats ADD COLUMN model TEXT;",
};

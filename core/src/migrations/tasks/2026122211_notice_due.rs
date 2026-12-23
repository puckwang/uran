//! 通知記下主對話的核准生效的時間 (epoch ms)：WebUI 依它倒數，不從文字讀。舊的通知為 NULL。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122211,
    name: "notice_due",
    sql: "
    ALTER TABLE notices ADD COLUMN due_ms INTEGER;
",
};

//! 用量的金額 (`usage.cost_usd`)：`claude -p` 回合結束時 core 依 `result` 事件的 `modelUsage` 記錄 (kind `cost`，每個 model 一筆)。
//! hook 回報的列為 0。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026121501,
    name: "usage_cost",
    sql: "ALTER TABLE usage ADD COLUMN cost_usd REAL NOT NULL DEFAULT 0;",
};

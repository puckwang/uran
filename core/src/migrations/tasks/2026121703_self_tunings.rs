//! Agent 以 MCP 的 `tune_self` 調整自己設定的紀錄 (`self_tunings`)：每日次數上限與 WebUI 的調整紀錄。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026121703,
    name: "self_tunings",
    sql: "
    CREATE TABLE self_tunings (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        agent TEXT NOT NULL,
        setting TEXT NOT NULL,
        before TEXT NOT NULL,
        after TEXT NOT NULL,
        reason TEXT NOT NULL,
        at_ms INTEGER NOT NULL
    );
    CREATE INDEX self_tunings_agent ON self_tunings (agent, at_ms);
    ",
};

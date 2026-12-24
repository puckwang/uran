//! 從對話開始的流程 (`docs/web/flows.md`)：哪段對話、哪個 Agent 提出的；不必為它喚醒對話的通知。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122402,
    name: "flow_run_chat",
    sql: "
    ALTER TABLE flow_runs ADD COLUMN chat TEXT;
    ALTER TABLE flow_runs ADD COLUMN agent TEXT;
    ALTER TABLE chat_wakes ADD COLUMN quiet INTEGER NOT NULL DEFAULT 0;
",
};

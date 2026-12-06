//! `auto_runs.slot`：同一個 Agent 的第幾個執行 (WebUI 看板的 `dev-2`)。開始時取這個 Agent 執行中沒用到的最小編號，
//! 結束後釋出；既有紀錄為 0 (沒有編號)

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026120601,
    name: "auto_run_slot",
    sql: "
    ALTER TABLE auto_runs ADD COLUMN slot INTEGER NOT NULL DEFAULT 0;
",
};

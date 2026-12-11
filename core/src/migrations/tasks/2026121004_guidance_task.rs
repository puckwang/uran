//! supervisor 的建議可指定任務 (`guidance.task_id`)：只有處理那個任務的 session 取得。既有的建議不指定 (任一 session)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026121004,
    name: "guidance_task",
    sql: "
    ALTER TABLE guidance ADD COLUMN task_id INTEGER;
",
};

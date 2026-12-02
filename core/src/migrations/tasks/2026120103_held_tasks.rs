//! 既有的已取消 GitLab 任務標為已通知 (升級後不會把舊的 MR／Issue 全部改標 `agent::cancelled`)。
//! 等待使用者確認的任務 (例如超過檔案數上限的 MR，`gitlab.mr.large_mr = "ask"`)：`held` 時 agent 看不到也不能 claim。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026120103,
    name: "held_tasks",
    sql: "
    ALTER TABLE tasks ADD COLUMN held INTEGER NOT NULL DEFAULT 0;
    INSERT INTO events (task_id, ts_ms, actor, event)
        SELECT id, updated_ms, 'uran', 'notified cancelled' FROM tasks WHERE status = 'cancelled' AND source = 'gitlab';
",
};

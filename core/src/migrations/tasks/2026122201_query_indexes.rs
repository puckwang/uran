//! 依任務或事件查詢的 index：`events`、`approvals`、`auto_runs` 不刪除，資料累積後每次查詢都要掃整張表。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122201,
    name: "query_indexes",
    sql: "
    CREATE INDEX events_task ON events (task_id, id);
    CREATE INDEX events_event ON events (event, id);
    CREATE INDEX approvals_task ON approvals (task_id, action);
    CREATE INDEX auto_runs_task ON auto_runs (task_id, id);
",
};

//! 批次分派的任務 (`task_dispatch`)：使用者在 WebUI 一次分派多個 MR、Issue 給一個 Agent 時，
//! 超過 `agents.<名稱>.parallel` 的任務在這裡排隊，daemon 在有空位時依序開始 (開始或放棄後刪除)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026121402,
    name: "task_dispatch",
    sql: "
    CREATE TABLE task_dispatch (
        id INTEGER PRIMARY KEY,
        task_id INTEGER NOT NULL UNIQUE,
        agent TEXT NOT NULL,
        actor TEXT NOT NULL,
        created_ms INTEGER NOT NULL
    );
    CREATE INDEX task_dispatch_agent ON task_dispatch (agent);
",
};

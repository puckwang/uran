//! clone 的 slot 與權杖：每個 agent、每個專案的 repo 資料夾 (`gitlab/<path>/<n>`)；`task_id` 為持有權杖的任務
//! (NULL 為閒置)，`head` 為上次交付的 commit (增量 bundle 的起點)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026120102,
    name: "clone_slots",
    sql: "
    CREATE TABLE slots (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        agent TEXT NOT NULL,
        project_id INTEGER NOT NULL,
        path TEXT NOT NULL,
        n INTEGER NOT NULL,
        task_id INTEGER,
        lease TEXT,
        leased_ms INTEGER,
        head TEXT,
        UNIQUE (agent, project_id, n)
    );
    CREATE UNIQUE INDEX slots_lease ON slots (lease) WHERE lease IS NOT NULL;
    CREATE INDEX slots_task ON slots (task_id);
",
};

//! agent 自己的待辦 (`todos`)：每個 agent 最多 200 筆 (含 done，由 core 檢查)，只能動自己的。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026120302,
    name: "todos",
    sql: "
    CREATE TABLE todos (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        agent TEXT NOT NULL,
        text TEXT NOT NULL,
        status TEXT NOT NULL CHECK (status IN ('open','doing','done')),
        task_id INTEGER,
        created_ms INTEGER NOT NULL,
        updated_ms INTEGER NOT NULL
    );
    CREATE INDEX todos_agent ON todos (agent);
",
};

//! Task List 與事件紀錄 (舊版 v1)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026110401,
    name: "create_tasks",
    sql: "
    CREATE TABLE tasks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    source TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('queued','claimed','done','failed','cancelled')),
    claimed_by TEXT,
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL,
    result TEXT
    );
    CREATE INDEX tasks_status ON tasks (status);
    CREATE TABLE events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id INTEGER NOT NULL,
    ts_ms INTEGER NOT NULL,
    actor TEXT NOT NULL,
    event TEXT NOT NULL
    );
",
};

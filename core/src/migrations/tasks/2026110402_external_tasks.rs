//! 外部來源的欄位：`untrusted`、`dedup_key`、`ext` (舊版 v2)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026110402,
    name: "external_tasks",
    sql: "
    ALTER TABLE tasks ADD COLUMN untrusted INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE tasks ADD COLUMN dedup_key TEXT;
    ALTER TABLE tasks ADD COLUMN ext TEXT;
    CREATE UNIQUE INDEX tasks_dedup ON tasks (dedup_key) WHERE dedup_key IS NOT NULL;
",
};

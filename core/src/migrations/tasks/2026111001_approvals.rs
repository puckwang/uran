//! 核准 (`approvals`，舊版 v3)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026111001,
    name: "approvals",
    sql: "
    CREATE TABLE approvals (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id INTEGER NOT NULL,
    agent TEXT NOT NULL,
    action TEXT NOT NULL,
    payload_hash TEXT NOT NULL,
    summary TEXT NOT NULL,
    detail TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL CHECK (status IN ('pending','approved','denied','expired','used')),
    created_ms INTEGER NOT NULL,
    decided_ms INTEGER,
    expires_ms INTEGER NOT NULL
    );
",
};

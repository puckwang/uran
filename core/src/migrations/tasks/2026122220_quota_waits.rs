//! 等待配額重置的對話 (`tasks::quota_waits`)：每個對話最多一筆。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122220,
    name: "quota_waits",
    sql: "
    CREATE TABLE quota_waits (
    chat TEXT PRIMARY KEY,
    agent TEXT NOT NULL,
    window TEXT NOT NULL CHECK (window IN ('5h', '7d')),
    reset_at INTEGER NOT NULL,
    resume_ms INTEGER NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 1,
    source TEXT NOT NULL CHECK (source IN ('limit', 'agent')),
    note TEXT,
    task_id INTEGER,
    resumed INTEGER NOT NULL DEFAULT 0,
    created_ms INTEGER NOT NULL
    );
    CREATE INDEX quota_waits_due ON quota_waits (resumed, resume_ms);
",
};

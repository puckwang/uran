//! agent 之間的任務交接 (`handovers`)：`to_agent` 請求接手 `from_agent` claim 中的任務；24 小時未回覆為 expired。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026120303,
    name: "handovers",
    sql: "
    CREATE TABLE handovers (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        task_id INTEGER NOT NULL,
        from_agent TEXT NOT NULL,
        to_agent TEXT NOT NULL,
        reason TEXT NOT NULL,
        reply TEXT NOT NULL DEFAULT '',
        status TEXT NOT NULL CHECK (status IN ('pending','accepted','declined','expired','cancelled')),
        created_ms INTEGER NOT NULL,
        expires_ms INTEGER NOT NULL,
        decided_ms INTEGER
    );
    CREATE INDEX handovers_task ON handovers (task_id);
",
};

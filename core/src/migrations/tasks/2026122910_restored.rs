//! 從備份還原後先暫停的事 (`docs/backup.md`「還原之後」)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122910,
    name: "restored",
    // ref：排程、流程、任務的編號 (留在原本的表)；tbl、row：移出原本的表的一列 (JSON)
    sql: "
    CREATE TABLE restored (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        kind TEXT NOT NULL,
        ref INTEGER,
        chat TEXT,
        agent TEXT,
        label TEXT NOT NULL,
        tbl TEXT,
        row TEXT,
        created_ms INTEGER NOT NULL
    );
",
};

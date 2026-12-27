//! 其他主機的流程交給這台的步驟 (`docs/hosts.md`「流程」)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122712,
    name: "flow_far",
    // n：那台給的編號；run：在那台的執行；open：還沒有結論；body：`tasks::flows::FarState` (JSON)
    sql: "
    CREATE TABLE flow_far (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        n TEXT NOT NULL UNIQUE,
        peer TEXT NOT NULL,
        run INTEGER NOT NULL,
        agent TEXT NOT NULL,
        chat TEXT,
        open INTEGER NOT NULL,
        body TEXT NOT NULL
    );
    CREATE INDEX flow_far_chat ON flow_far (chat);
    CREATE INDEX flow_far_open ON flow_far (open);
",
};

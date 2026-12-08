//! review checklist (`checklists`、`checklist_items`)：agent 以 `checklist_gen` 由 diff 產生，
//! 一個 hunk 一項；tag 以逗號分隔存在 `tags` (格式由 core 檢查)。只能動自己的，30 天後刪除。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026120701,
    name: "checklists",
    sql: "
    CREATE TABLE checklists (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        agent TEXT NOT NULL,
        name TEXT NOT NULL,
        repo TEXT NOT NULL,
        base TEXT NOT NULL,
        created_ms INTEGER NOT NULL
    );
    CREATE INDEX checklists_agent ON checklists (agent);
    CREATE TABLE checklist_items (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        checklist_id INTEGER NOT NULL,
        file TEXT NOT NULL,
        start_line INTEGER NOT NULL,
        end_line INTEGER NOT NULL,
        tags TEXT NOT NULL DEFAULT ''
    );
    CREATE INDEX checklist_items_list ON checklist_items (checklist_id);
",
};

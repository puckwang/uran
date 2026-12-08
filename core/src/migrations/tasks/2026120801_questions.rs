//! agent 對使用者的提問 (`ask_human`)：任務在回答前保留 (held)，回答後放行，下一次 claim 時附上問答。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026120801,
    name: "questions",
    sql: "
    CREATE TABLE questions (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        task_id INTEGER NOT NULL,
        agent TEXT NOT NULL,
        question TEXT NOT NULL,
        answer TEXT,
        asked_ms INTEGER NOT NULL,
        answered_ms INTEGER,
        answered_by TEXT
    );
    CREATE INDEX questions_task ON questions (task_id);
",
};

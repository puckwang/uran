//! 自我改善 (`docs/improve.md`)：回合中的狀況 (`incidents`) 與使用者核准的檢討 (`lessons`)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122620,
    name: "improve",
    sql: "
    CREATE TABLE incidents (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        fingerprint TEXT NOT NULL,
        agent TEXT NOT NULL,
        at_ms INTEGER NOT NULL
    );
    CREATE INDEX incidents_at ON incidents (at_ms);
    CREATE TABLE lessons (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        agent TEXT NOT NULL,
        lesson TEXT NOT NULL,
        reason TEXT NOT NULL,
        created_ms INTEGER NOT NULL,
        UNIQUE (agent, lesson)
    );
",
};

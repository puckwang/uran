//! WebUI 的對話 (`docs/web/chats.md`)：每段對話一列，事件在 `state/chats/<id>.jsonl`。Auto 的執行記下它的對話。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026121001,
    name: "chats",
    sql: "
    CREATE TABLE chats (
        id TEXT PRIMARY KEY,
        agent TEXT NOT NULL,
        environment TEXT NOT NULL,
        origin TEXT NOT NULL,
        state TEXT NOT NULL,
        task_id INTEGER,
        title TEXT NOT NULL,
        turn INTEGER NOT NULL DEFAULT 0,
        session_started INTEGER NOT NULL DEFAULT 0,
        seq INTEGER NOT NULL DEFAULT 0,
        bytes INTEGER NOT NULL DEFAULT 0,
        created_ms INTEGER NOT NULL,
        updated_ms INTEGER NOT NULL
    );
    CREATE INDEX chats_state ON chats (state, updated_ms);
    CREATE INDEX chats_task ON chats (task_id);
    ALTER TABLE auto_runs ADD COLUMN chat_id TEXT;
",
};

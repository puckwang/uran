//! 排程 (`docs/web/schedules.md`)：定期排程 (`recurring`) 與對話的稍後喚醒 (`wake`)。
//! `chats.schedule` 為開這段對話的定期排程；`self_wakes`、`user_spoke` 記在最上層的對話。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122204,
    name: "schedules",
    sql: "
    CREATE TABLE schedules (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        kind TEXT NOT NULL CHECK (kind IN ('recurring', 'wake')),
        agent TEXT NOT NULL,
        chat TEXT,
        title TEXT NOT NULL,
        text TEXT NOT NULL,
        cron TEXT,
        next_wall INTEGER,
        due_ms INTEGER,
        state TEXT NOT NULL CHECK (state IN ('active', 'proposed', 'paused')),
        same_chat INTEGER NOT NULL DEFAULT 0,
        catch_up INTEGER NOT NULL DEFAULT 1,
        run_now INTEGER NOT NULL DEFAULT 0,
        by_agent INTEGER NOT NULL DEFAULT 0,
        created_ms INTEGER NOT NULL,
        last_ms INTEGER,
        last_result TEXT,
        last_chat TEXT,
        fails INTEGER NOT NULL DEFAULT 0,
        note TEXT,
        CHECK ((kind = 'recurring' AND cron IS NOT NULL) OR (kind = 'wake' AND chat IS NOT NULL AND due_ms IS NOT NULL))
    );
    CREATE INDEX schedules_chat ON schedules (chat) WHERE chat IS NOT NULL;
    ALTER TABLE chats ADD COLUMN schedule INTEGER;
    ALTER TABLE chats ADD COLUMN self_wakes INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE chats ADD COLUMN user_spoke INTEGER NOT NULL DEFAULT 0;
    CREATE INDEX chats_schedule ON chats (schedule) WHERE schedule IS NOT NULL;
",
};

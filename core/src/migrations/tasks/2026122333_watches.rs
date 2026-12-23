//! 盯 MR (`docs/web/schedules.md`「盯 MR」)：`schedules` 加一種 `watch`。`watch` 為對象 (reviewer 或指定的 MR)，
//! `seen` 為上次查到的狀態 (NULL：還沒查過)，`news` 為還沒送達的變動。SQLite 不能修改 CHECK，所以重建資料表。
//! `pushed_heads`：uran 自己推上 GitLab 的 commit，不算別人的變動。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122333,
    name: "watches",
    sql: "
    CREATE TABLE schedules_new (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        kind TEXT NOT NULL CHECK (kind IN ('recurring', 'wake', 'watch')),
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
        watch TEXT,
        seen TEXT,
        news TEXT,
        CHECK ((kind = 'recurring' AND cron IS NOT NULL) OR (kind = 'wake' AND chat IS NOT NULL AND due_ms IS NOT NULL)
            OR (kind = 'watch' AND chat IS NOT NULL AND watch IS NOT NULL))
    );
    INSERT INTO schedules_new (id, kind, agent, chat, title, text, cron, next_wall, due_ms, state, same_chat, catch_up,
            run_now, by_agent, created_ms, last_ms, last_result, last_chat, fails, note)
        SELECT id, kind, agent, chat, title, text, cron, next_wall, due_ms, state, same_chat, catch_up,
            run_now, by_agent, created_ms, last_ms, last_result, last_chat, fails, note FROM schedules;
    DELETE FROM sqlite_sequence WHERE name = 'schedules_new';
    INSERT INTO sqlite_sequence (name, seq) SELECT 'schedules_new', seq FROM sqlite_sequence WHERE name = 'schedules';
    DROP TABLE schedules;
    ALTER TABLE schedules_new RENAME TO schedules;
    CREATE INDEX schedules_chat ON schedules (chat) WHERE chat IS NOT NULL;
    CREATE TABLE pushed_heads (
        project_id INTEGER NOT NULL,
        sha TEXT NOT NULL,
        ms INTEGER NOT NULL,
        PRIMARY KEY (project_id, sha)
    );
",
};

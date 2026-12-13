//! WebUI 的 GitLab 頁：追蹤的項目 (`gitlab_watch`) 與開啟紀錄 (`gitlab_seen`)，每個 WebUI 使用者各自一份。
//! `state_json` 為最後一次看到的狀態 (`updated_at`、留言數、HEAD、pipeline 狀態、MR 或 Issue 的狀態)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026121102,
    name: "gitlab_watch",
    sql: "
    CREATE TABLE gitlab_watch (
        user TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('mr', 'issue')),
        project_id INTEGER NOT NULL,
        iid INTEGER NOT NULL,
        added_ms INTEGER NOT NULL,
        state_json TEXT,
        news TEXT,
        news_ms INTEGER,
        PRIMARY KEY (user, kind, project_id, iid)
    );
    CREATE TABLE gitlab_seen (
        user TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('mr', 'issue')),
        project_id INTEGER NOT NULL,
        iid INTEGER NOT NULL,
        seen_ms INTEGER NOT NULL,
        state_json TEXT,
        PRIMARY KEY (user, kind, project_id, iid)
    );
    CREATE INDEX gitlab_seen_ms ON gitlab_seen (seen_ms);
",
};

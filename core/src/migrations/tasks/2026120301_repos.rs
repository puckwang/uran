//! agent 資料夾內登記的 repo (`repos`) 取代 slot 與權杖：system 建立的 (checkout、clone) 與 `link_repo` 的都登記，
//! 屬於 agent、不綁任務；同一 (agent, path) 只有一筆 (路徑不分大小寫，APFS)。
//! 舊 slot 的 repo (`gitlab/<path>/<n>/repo`) 與 link 的資料夾登記進來 (重複的保留先建立的)，再刪除 `slots`。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026120301,
    name: "repos",
    sql: "
    CREATE TABLE repos (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        agent TEXT NOT NULL,
        path TEXT NOT NULL,
        project_id INTEGER NOT NULL,
        project_path TEXT NOT NULL DEFAULT '',
        created_ms INTEGER NOT NULL
    );
    CREATE UNIQUE INDEX repos_agent_path ON repos (agent, path COLLATE NOCASE);
    INSERT OR IGNORE INTO repos (agent, path, project_id, project_path, created_ms)
        SELECT agent, COALESCE(repo, 'gitlab/' || path || '/' || n || '/repo'), project_id, path, COALESCE(leased_ms, 0)
        FROM slots ORDER BY id;
    DROP TABLE slots;
",
};

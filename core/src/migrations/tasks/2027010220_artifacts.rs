//! Agent 交給使用者看的 Artifact (`docs/web/artifacts.md`)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2027010220,
    name: "artifacts",
    // path：在 Agent 資料夾內的路徑，同一段對話再交一次就是新的一版；name：檔名；
    // options：要使用者選的 (JSON)，waiting：還沒選，answer：選了哪一個
    sql: "
    CREATE TABLE artifacts (
        id TEXT PRIMARY KEY,
        chat TEXT NOT NULL,
        path TEXT NOT NULL,
        name TEXT NOT NULL,
        title TEXT NOT NULL,
        updated_ms INTEGER NOT NULL,
        options TEXT NOT NULL DEFAULT '[]',
        recommended TEXT,
        waiting INTEGER NOT NULL DEFAULT 0,
        answer TEXT,
        UNIQUE (chat, path)
    );
    CREATE TABLE artifact_versions (
        artifact TEXT NOT NULL,
        version INTEGER NOT NULL,
        bytes INTEGER NOT NULL,
        sha256 TEXT NOT NULL,
        created_ms INTEGER NOT NULL,
        PRIMARY KEY (artifact, version)
    ) WITHOUT ROWID;
",
};

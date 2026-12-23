//! Agent 之間交接的檔案 (`docs/mcp-tools.md`「交接檔案」)：內容在 `~/.uran/handoff/<id>/`，這裡只有說明與期限。
//! `expires_ms` 為 0 的是還沒寫完的。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122330,
    name: "handoffs",
    sql: "
    CREATE TABLE handoffs (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        from_agent TEXT NOT NULL,
        to_agent TEXT NOT NULL,
        note TEXT NOT NULL,
        files TEXT NOT NULL,
        bytes INTEGER NOT NULL,
        created_ms INTEGER NOT NULL,
        expires_ms INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX handoffs_to ON handoffs (to_agent);
",
};

//! 讀到疑似指示之後，對外的動作要使用者核准 (`docs/security.md`「工具結果的掃描」)，直到使用者解除。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026123120,
    name: "scan_holds",
    // owner：對話的 id；不是對話的回合時為 `session:<id>`
    sql: "
    CREATE TABLE scan_holds (
        owner      TEXT PRIMARY KEY,
        agent      TEXT NOT NULL,
        why        TEXT NOT NULL,
        created_ms INTEGER NOT NULL
    );
",
};

//! 另一台主機的 uran 送來的寫入 (`docs/hosts.md`「斷線」)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122710,
    name: "host_requests",
    // hash：op 與參數的 SHA-256；reply：執行的結果 (JSON)，NULL 為還沒完成或中斷了
    sql: "
    CREATE TABLE host_requests (
        id TEXT PRIMARY KEY,
        hash TEXT NOT NULL,
        reply TEXT,
        created_ms INTEGER NOT NULL
    );
    CREATE INDEX host_requests_created ON host_requests (created_ms);
",
};

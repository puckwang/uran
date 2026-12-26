//! 流程的舊版與每一版由誰存的 (`docs/web/flows.md`「版本」)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122630,
    name: "flow_versions",
    sql: "
    ALTER TABLE flows ADD COLUMN agent TEXT;
    CREATE TABLE flow_versions (
    flow INTEGER NOT NULL,
    rev INTEGER NOT NULL,
    name TEXT NOT NULL,
    def TEXT NOT NULL,
    updated_ms INTEGER NOT NULL,
    agent TEXT,
    PRIMARY KEY (flow, rev)
    );
",
};

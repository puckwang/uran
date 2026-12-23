//! 流程 (`docs/web/flows.md`)：存起來的流程、每次執行的狀態、執行用到的對話。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122401,
    name: "flows",
    sql: "
    CREATE TABLE flows (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    rev INTEGER NOT NULL DEFAULT 1,
    name TEXT NOT NULL,
    def TEXT NOT NULL,
    updated_ms INTEGER NOT NULL
    );
    CREATE TABLE flow_runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    flow INTEGER NOT NULL,
    name TEXT NOT NULL,
    text TEXT NOT NULL,
    status TEXT NOT NULL,
    state TEXT NOT NULL,
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL
    );
    CREATE INDEX flow_runs_status ON flow_runs (status);
    CREATE TABLE flow_chats (
    chat TEXT PRIMARY KEY,
    run INTEGER NOT NULL
    );
    CREATE INDEX flow_chats_run ON flow_chats (run);
",
};

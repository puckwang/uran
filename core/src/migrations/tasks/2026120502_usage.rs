//! Claude Code 的 hook 回報的用量 (`usage`)：tool、skill 的呼叫與每回合的 token。用於統計與工作中不休眠的判斷 (agent 可以偽造)，
//! 保留 30 天 (寫入時刪除過期的)

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026120502,
    name: "usage",
    sql: "
    CREATE TABLE usage (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        ts_ms INTEGER NOT NULL,
        agent TEXT NOT NULL,
        session TEXT NOT NULL,
        kind TEXT NOT NULL,
        tool TEXT,
        skill TEXT,
        model TEXT,
        input_tokens INTEGER NOT NULL DEFAULT 0,
        output_tokens INTEGER NOT NULL DEFAULT 0,
        cache_read_tokens INTEGER NOT NULL DEFAULT 0,
        cache_creation_tokens INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX usage_agent_ts ON usage (agent, ts_ms);
    CREATE INDEX usage_ts ON usage (ts_ms);
",
};

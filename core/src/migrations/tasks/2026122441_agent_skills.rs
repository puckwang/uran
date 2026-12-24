//! Agent 上一個回合回報的 Skill 名稱 (JSON 陣列)：對話的 `/` 選單 (`docs/web/chats.md`)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122441,
    name: "agent_skills",
    sql: "
    CREATE TABLE agent_skills (
        agent TEXT PRIMARY KEY,
        skills TEXT NOT NULL
    );
",
};

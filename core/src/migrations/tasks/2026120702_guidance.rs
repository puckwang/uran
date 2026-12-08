//! supervisor 給被監督 Agent 的建議 (`guidance`)：hook 取走後標記 `delivered_ms`，7 天後刪除。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026120702,
    name: "guidance",
    sql: "
    CREATE TABLE guidance (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        from_agent TEXT NOT NULL,
        to_agent TEXT NOT NULL,
        text TEXT NOT NULL,
        created_ms INTEGER NOT NULL,
        delivered_ms INTEGER
    );
    CREATE INDEX guidance_to ON guidance (to_agent, delivered_ms);
",
};

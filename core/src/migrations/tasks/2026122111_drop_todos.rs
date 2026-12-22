//! 移除 Agent 的待辦 (改用 Claude Code 內建的 Task 工具)：刪除 `todos`。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122111,
    name: "drop_todos",
    sql: "
    DROP INDEX IF EXISTS todos_agent;
    DROP TABLE IF EXISTS todos;
",
};

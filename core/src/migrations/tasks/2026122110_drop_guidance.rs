//! 移除 Supervisor：刪除 supervisor 的建議 (`guidance`)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122110,
    name: "drop_guidance",
    sql: "
    DROP INDEX IF EXISTS guidance_to;
    DROP TABLE IF EXISTS guidance;
",
};

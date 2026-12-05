//! 一份核准中已處理的項目 (`approval_items`)：相關 MR 的核准在全部處理成功後才標為 used，
//! 中途失敗時以同一個核准重試，只處理還沒成功的 MR (已成功的回傳記下的結果)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026120304,
    name: "approval_items",
    sql: "
    CREATE TABLE approval_items (
        approval_id INTEGER NOT NULL,
        item TEXT NOT NULL,
        result TEXT NOT NULL,
        created_ms INTEGER NOT NULL,
        PRIMARY KEY (approval_id, item)
    );
",
};

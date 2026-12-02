//! bot 觸發的任務鏈：`chain` 為這個任務在鏈中的深度 (人觸發的為 0；bot 自己觸發的為上一個的深度 + 1)，
//! 超過上限時需要使用者核准 (避免 agent 一直觸發自己)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026120201,
    name: "task_chain",
    sql: "
    ALTER TABLE tasks ADD COLUMN chain INTEGER NOT NULL DEFAULT 0;
",
};

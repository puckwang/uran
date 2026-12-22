//! 核准記下要送出的全文 (留言、MR 描述)：摘要放不下時，使用者仍能看完再核准。舊的核准為空字串 (只有摘要)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122210,
    name: "approval_body",
    sql: "
    ALTER TABLE approvals ADD COLUMN body TEXT NOT NULL DEFAULT '';
",
};

//! 追認 (`docs/web/confirmations.md`) 與送出前審核 (`docs/web/reviews.md`) 的理由、相關的檔案、commit、MR；
//! 追認另有其他作法。之前記下的沒有。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026123030,
    name: "reasons",
    // others：`[{name, note}]` 的 JSON；refs：字串陣列的 JSON
    sql: "
    ALTER TABLE confirmations ADD COLUMN why TEXT;
    ALTER TABLE confirmations ADD COLUMN others TEXT;
    ALTER TABLE confirmations ADD COLUMN refs TEXT;
    ALTER TABLE comment_reviews ADD COLUMN why TEXT;
    ALTER TABLE comment_reviews ADD COLUMN refs TEXT;
",
};

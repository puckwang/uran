//! 登記的資料夾 (`link_repo`)：slot 的 `repo` 為 agent 資料夾內的 repo 路徑 (不是 `gitlab/<path>/<n>/repo`)；
//! 編號為負數 (不與 clone 的 slot 衝突)，任務結束時刪除。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026120202,
    name: "linked_slots",
    sql: "
    ALTER TABLE slots ADD COLUMN repo TEXT;
",
};

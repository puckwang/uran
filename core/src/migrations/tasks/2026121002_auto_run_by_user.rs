//! 使用者從 WebUI 任務面板「立即開始」的執行：不佔 Auto 的並行名額 (`auto.concurrency` 只限制 Auto 自己開始的)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026121002,
    name: "auto_run_by_user",
    sql: "
    ALTER TABLE auto_runs ADD COLUMN by_user INTEGER NOT NULL DEFAULT 0;
    UPDATE auto_runs SET by_user = 1
        WHERE ended_ms IS NULL AND chat_id IN (SELECT id FROM chats WHERE origin = 'web');
",
};

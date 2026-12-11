//! 核准記下請求時的 session (`approvals.session`，miranda 的 `X-Uran-Session`)：
//! WebUI 對話的回合結束後，核准或拒絕時找出那個回合的對話，自動接續。既有的核准沒有 session。
//! 對話另記最後一個回合的 session (`chats.last_session`) 與已接續過的最大核准編號 (`chats.notified_approval`)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026121101,
    name: "approval_session",
    sql: "
    ALTER TABLE approvals ADD COLUMN session TEXT;
    ALTER TABLE chats ADD COLUMN last_session TEXT;
    ALTER TABLE chats ADD COLUMN notified_approval INTEGER NOT NULL DEFAULT 0;
",
};

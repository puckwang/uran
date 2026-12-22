//! 0.5.0 以前撤銷核准只改狀態，期限留在未來：`approvals_settled` 會每次都當成還沒通知，重送 GitLab 的 label
//! 直到原本的期限。改為升級當下的時間 (之後撤銷的一併改期限)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122203,
    name: "revoked_approval_expiry",
    sql: "
    UPDATE approvals SET expires_ms = CAST(strftime('%s', 'now') AS INTEGER) * 1000
    WHERE status = 'expired' AND expires_ms > CAST(strftime('%s', 'now') AS INTEGER) * 1000;
",
};

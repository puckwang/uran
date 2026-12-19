//! 核准建立時的 tool 與參數 (`approvals.op`、`approvals.args`)：agent 核准後只帶 `approval_id` 重試，
//! miranda 以 `approval_args` 取回參數再照常檢查與送出。舊的核准沒有參數，仍要帶完整參數。
//! `approvals.reasons`：push 要核准的原因 (`ci`、`initial`、`large` 等，以空白分隔)，主對話只能代核准只因 CI 檔的 push。
//! 另記核准者 (`approvals.decided_by`：`user`、`auto` (權限模式)、`agent:<名稱>` (主對話))，
//! 與 WebUI 的通知 (`notices`：權限模式 notify 的動作與規則、主對話的核准)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026121701,
    name: "approval_args",
    sql: "ALTER TABLE approvals ADD COLUMN op TEXT;
          ALTER TABLE approvals ADD COLUMN args TEXT;
          ALTER TABLE approvals ADD COLUMN decided_by TEXT;
          ALTER TABLE approvals ADD COLUMN reasons TEXT;
          CREATE TABLE notices (
              id INTEGER PRIMARY KEY AUTOINCREMENT,
              created_ms INTEGER NOT NULL,
              agent TEXT NOT NULL,
              kind TEXT NOT NULL,
              text TEXT NOT NULL,
              approval_id INTEGER,
              seen INTEGER NOT NULL DEFAULT 0
          );
          CREATE INDEX notices_created ON notices (created_ms);",
};

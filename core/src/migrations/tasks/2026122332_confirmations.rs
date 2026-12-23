//! 待確認 (`docs/web/confirmations.md`)：agent 先做、之後請使用者追認的決定。
//! 對話刪除後仍保留沒處理的，所以另存標題與最上層的對話，不以外鍵連到 `chats`。
//! `task`：記下時對話在做的任務 (對話之後可能換任務)。`origin`：帶進新對話的，原本記下它的 Agent；`from_chat`：原本的對話。
//! `turn`：把修改或同意告訴 agent 的回合，它失敗時退回。`approvals.chat`：請求核准的對話，核准卡列出它還沒回答的待確認。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122332,
    name: "confirmations",
    sql: "
    CREATE TABLE confirmations (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        state TEXT NOT NULL DEFAULT 'open'
            CHECK (state IN ('open', 'sending', 'later', 'agreed', 'changed', 'withdrawn')),
        chat TEXT NOT NULL,
        root TEXT NOT NULL,
        schedule INTEGER,
        task INTEGER,
        agent TEXT NOT NULL,
        origin TEXT,
        from_chat TEXT,
        title TEXT NOT NULL,
        question TEXT NOT NULL,
        chose TEXT NOT NULL,
        undo TEXT NOT NULL,
        answer TEXT,
        note TEXT,
        untrusted INTEGER NOT NULL DEFAULT 0,
        times INTEGER NOT NULL DEFAULT 1,
        told INTEGER NOT NULL DEFAULT 0,
        turn INTEGER,
        created_ms INTEGER NOT NULL,
        updated_ms INTEGER NOT NULL
    );
    CREATE INDEX confirmations_chat ON confirmations (chat, state);
    CREATE INDEX confirmations_state ON confirmations (state, updated_ms);
    ALTER TABLE approvals ADD COLUMN chat TEXT;
",
};

//! Thread (`docs/web/threads.md`)：對話記下主對話 (`parent`) 與最後一次 `report`；`review_pending` 是這個回合回報了
//! `review_ready` (回合正常結束時進入 `review`)。喚醒主對話的通知在 `chat_wakes`：`delivered_ms` 為送達的喚醒回合
//! (同一個回合的通知同一個值，用來算每小時的喚醒數)，還沒送達的為 NULL。`chat_queue` 是排入還沒開始的
//! Thread 回合 (開始後才刪除，daemon 重啟後仍在；`turn` 為排入時的回合數，用來認出已開始的)。`orphaned` 是 Agent 被刪除或改名後的對話，
//! 不能取消封存；遷移前已封存的對話也標上 (當時封存不能重開，無從分辨原因，fail closed)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026121201,
    name: "chat_threads",
    sql: "
    ALTER TABLE chats ADD COLUMN parent TEXT;
    ALTER TABLE chats ADD COLUMN report_status TEXT;
    ALTER TABLE chats ADD COLUMN report_summary TEXT;
    ALTER TABLE chats ADD COLUMN report_ms INTEGER;
    ALTER TABLE chats ADD COLUMN review_pending INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE chats ADD COLUMN orphaned INTEGER NOT NULL DEFAULT 0;
    UPDATE chats SET orphaned = 1 WHERE state = 'closed';
    CREATE INDEX chats_parent ON chats (parent);
    CREATE TABLE chat_wakes (
        id INTEGER PRIMARY KEY,
        chat TEXT NOT NULL,
        text TEXT NOT NULL,
        created_ms INTEGER NOT NULL,
        delivered_ms INTEGER
    );
    CREATE INDEX chat_wakes_chat ON chat_wakes (chat, delivered_ms);
    CREATE TABLE chat_queue (
        id INTEGER PRIMARY KEY,
        thread TEXT NOT NULL,
        parent TEXT NOT NULL,
        text TEXT NOT NULL,
        from_agent TEXT NOT NULL,
        turn INTEGER NOT NULL,
        created_ms INTEGER NOT NULL
    );
    CREATE INDEX chat_queue_parent ON chat_queue (parent);
",
};

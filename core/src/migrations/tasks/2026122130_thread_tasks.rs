//! 每段 Thread 都有一個任務 (`docs/web/threads.md`「任務」)：
//! - `tasks.chat_id`：執行它的對話 (Thread 的任務，由那段 Thread claim)；`tasks.parent_task`：開這段 Thread 的對話的任務
//!   (多層 Thread 時)。來源 `thread`
//! - `chats.turn_model`、`chats.turn_effort`：`spawn_thread` 指定的 model 與 effort，之後的每個回合都沿用；
//!   `chats.depth`：Thread 的層數 (主對話與一般對話為 0)。遷移前的 Thread 都是第 1 層
//! - `chats.closed_from`：封存前的狀態 (trigger 寫入)：封存的 Thread 依它結束任務 (`idle`、`review` 為 done，`failed` 為 failed)

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122130,
    name: "thread_tasks",
    sql: "
    ALTER TABLE tasks ADD COLUMN chat_id TEXT;
    ALTER TABLE tasks ADD COLUMN parent_task INTEGER;
    CREATE INDEX tasks_chat ON tasks (chat_id);
    ALTER TABLE chats ADD COLUMN turn_model TEXT;
    ALTER TABLE chats ADD COLUMN turn_effort TEXT;
    ALTER TABLE chats ADD COLUMN depth INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE chats ADD COLUMN closed_from TEXT;
    UPDATE chats SET depth = 1 WHERE parent IS NOT NULL;
    CREATE TRIGGER chats_closed_from AFTER UPDATE OF state ON chats
        WHEN NEW.state = 'closed' AND OLD.state != 'closed'
    BEGIN
        UPDATE chats SET closed_from = OLD.state WHERE id = NEW.id;
    END;
",
};

//! 對話的「曾經不受信任」旗標：跑過不受信任任務的對話 (上下文含外部人寫的內容)，之後接續的回合與任務都當不受信任，
//! 一旦設定就不清除。既有的對話以目前的任務與 Auto 執行紀錄回填 (任務已不存在的視為不受信任)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026121003,
    name: "chat_untrusted",
    sql: "
    ALTER TABLE chats ADD COLUMN untrusted INTEGER NOT NULL DEFAULT 0;
    UPDATE chats SET untrusted = 1
        WHERE (task_id IS NOT NULL AND NOT EXISTS (SELECT 1 FROM tasks t WHERE t.id = chats.task_id AND t.untrusted = 0))
           OR EXISTS (SELECT 1 FROM auto_runs r WHERE r.chat_id = chats.id
                      AND NOT EXISTS (SELECT 1 FROM tasks t WHERE t.id = r.task_id AND t.untrusted = 0));
",
};

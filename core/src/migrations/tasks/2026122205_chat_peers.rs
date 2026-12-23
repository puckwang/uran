//! 同一棵樹的 Thread 互傳的訊息 (`docs/web/threads.md`「互傳訊息」)。`delivered_ms`：送達的時間，為了訊息開的回合記正值
//! (計入每小時的喚醒上限)，附在其他回合或以 tool 讀走的記負值。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122205,
    name: "chat_peers",
    sql: "CREATE TABLE chat_peers (
              id INTEGER PRIMARY KEY AUTOINCREMENT,
              chat TEXT NOT NULL,
              from_chat TEXT NOT NULL,
              text TEXT NOT NULL,
              created_ms INTEGER NOT NULL,
              delivered_ms INTEGER
          );
          CREATE INDEX chat_peers_chat ON chat_peers (chat, delivered_ms);
          CREATE INDEX chat_peers_unread ON chat_peers (chat) WHERE delivered_ms IS NULL;
          CREATE INDEX chat_peers_from ON chat_peers (from_chat, created_ms);",
};

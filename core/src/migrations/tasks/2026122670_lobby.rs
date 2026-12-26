//! 對話大廳 (`docs/web/lobby.md`)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122670,
    name: "lobby",
    // agent 為空：使用者寫的；root：起頭的使用者訊息 (接力次數依它計算)；untrusted：寫的對話處理過不受信任的任務
    // grants：使用者按了幾次「繼續」 (記在 root)；held：接力次數用完、還沒送達
    // inbox：排入的訊息 (`chat_inbox`)；state：0 還沒做完、1 做完、2 回合失敗或被停止 (「再試一次」送出 0 與 2)
    sql: "
    CREATE TABLE lobby_topics (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        closed INTEGER NOT NULL DEFAULT 0,
        created_ms INTEGER NOT NULL,
        updated_ms INTEGER NOT NULL
    );
    CREATE TABLE lobby_messages (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        topic INTEGER NOT NULL,
        root INTEGER NOT NULL DEFAULT 0,
        agent TEXT NOT NULL DEFAULT '',
        chat TEXT,
        text TEXT NOT NULL,
        untrusted INTEGER NOT NULL DEFAULT 0,
        grants INTEGER NOT NULL DEFAULT 0,
        created_ms INTEGER NOT NULL
    );
    CREATE INDEX lobby_messages_topic ON lobby_messages (topic, id);
    CREATE INDEX lobby_messages_root ON lobby_messages (root);
    CREATE TABLE lobby_mentions (
        message INTEGER NOT NULL,
        agent TEXT NOT NULL,
        chat TEXT,
        held INTEGER NOT NULL DEFAULT 0,
        inbox INTEGER,
        state INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (message, agent)
    );
    CREATE INDEX lobby_mentions_chat ON lobby_mentions (chat, message);
    CREATE TABLE lobby_chats (
        chat TEXT PRIMARY KEY,
        topic INTEGER NOT NULL,
        agent TEXT NOT NULL,
        error TEXT
    );
    CREATE INDEX lobby_chats_topic ON lobby_chats (topic, agent);
",
};

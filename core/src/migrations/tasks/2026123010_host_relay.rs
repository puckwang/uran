//! 沒連上時先留著的工作，與經中間的主機轉送 (`docs/hosts.md`「指揮」)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026123010,
    name: "host_relay",
    // host_mail.sent：放進過要送的一包 (對方可能已收到)
    // host_chats.via：那段主對話在哪一台 (連進來的電腦轉送的)；空的為直接相連的那一台
    // host_directs.via：Thread 在哪一台 (經 peer 轉送)；空的為 peer 自己
    // host_work：收到、還沒執行的工作；host_relays：這台轉送過的主對話 (在 source，Thread 在 target)
    // chat_peers.far：其他主機的 Thread 寫的 (JSON)；peer_talks：主對話的兩段跨主機的 Thread 連續互傳幾則
    sql: "
    ALTER TABLE host_mail ADD COLUMN sent INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE host_chats ADD COLUMN via TEXT NOT NULL DEFAULT '';
    CREATE TABLE host_directs_new (
        chat TEXT NOT NULL,
        peer TEXT NOT NULL,
        via TEXT NOT NULL,
        PRIMARY KEY (chat, peer, via)
    );
    INSERT INTO host_directs_new (chat, peer, via) SELECT chat, peer, '' FROM host_directs;
    DROP TABLE host_directs;
    ALTER TABLE host_directs_new RENAME TO host_directs;
    CREATE TABLE host_work (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        peer TEXT NOT NULL,
        body TEXT NOT NULL,
        created_ms INTEGER NOT NULL
    );
    CREATE TABLE host_relays (
        chat TEXT NOT NULL,
        source TEXT NOT NULL,
        target TEXT NOT NULL,
        PRIMARY KEY (chat, source, target)
    );
    ALTER TABLE chat_peers ADD COLUMN far TEXT;
    CREATE TABLE peer_talks (
        chat TEXT NOT NULL,
        ends TEXT NOT NULL,
        said INTEGER NOT NULL,
        PRIMARY KEY (chat, ends)
    );
",
};

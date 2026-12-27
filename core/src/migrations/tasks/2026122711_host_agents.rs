//! 與其他主機的 uran 之間：指揮對方的 Agent、把 Thread 的通知送回去 (`docs/hosts.md`「指揮」)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122711,
    name: "host_agents",
    // host_box：這個資料庫的信箱編號 (資料庫換過時對方才知道編號重新算起)
    // host_mail：要送給 peer、還沒收到確認的；host_seen：從 peer 收到第幾封
    // host_chats：其他主機的主對話 (在 chats 為 origin = 'host' 的一列)；directs：那段主對話帶來的設定 (JSON)
    // host_directs：這台的主對話在哪些主機開過 Thread
    sql: "
    CREATE TABLE host_box (id TEXT NOT NULL);
    CREATE TABLE host_mail (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        peer TEXT NOT NULL,
        kind TEXT NOT NULL,
        body TEXT NOT NULL,
        created_ms INTEGER NOT NULL
    );
    CREATE INDEX host_mail_peer ON host_mail (peer, id);
    CREATE TABLE host_seen (peer TEXT PRIMARY KEY, box TEXT NOT NULL, last INTEGER NOT NULL);
    CREATE TABLE host_chats (chat TEXT PRIMARY KEY, peer TEXT NOT NULL, directs TEXT NOT NULL);
    CREATE TABLE host_directs (chat TEXT NOT NULL, peer TEXT NOT NULL, PRIMARY KEY (chat, peer));
",
};

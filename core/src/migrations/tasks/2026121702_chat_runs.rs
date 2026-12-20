//! 對話回合的執行時間 (`chat_runs`)：回合開始到結束 (含等待權限詢問)。總覽的「執行時間」合併
//! `auto_runs` 與這裡的區間 (重疊的只算一次)；之前只算 Auto，對話的回合顯示 0 秒。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026121702,
    name: "chat_runs",
    sql: "
    CREATE TABLE chat_runs (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        chat TEXT NOT NULL,
        agent TEXT NOT NULL,
        started_ms INTEGER NOT NULL,
        ended_ms INTEGER
    );
    CREATE INDEX chat_runs_ended ON chat_runs (ended_ms);
    CREATE INDEX chat_runs_chat ON chat_runs (chat, ended_ms);
    ",
};

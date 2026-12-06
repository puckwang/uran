//! Agent 與 Session (Auto 大改)：
//!
//! - `tasks.assignee`：指定的 Agent (`uran task add --agent`)；只有它能 claim，Auto 只交給它
//! - `auto_runs`：Auto 的每一次執行 (Agent、任務、Session、開始與結束時間、結果)
//! - 交接 (`handovers`) 拿掉：等待中的交接寫一筆任務事件後刪除資料表 (改用 `transfer_task`)

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026120501,
    name: "agents",
    sql: "
    ALTER TABLE tasks ADD COLUMN assignee TEXT;
    CREATE TABLE auto_runs (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        agent TEXT NOT NULL,
        task_id INTEGER NOT NULL,
        session TEXT NOT NULL,
        started_ms INTEGER NOT NULL,
        ended_ms INTEGER,
        result TEXT
    );
    CREATE INDEX auto_runs_started ON auto_runs (started_ms);
    INSERT INTO events (task_id, ts_ms, actor, event)
        SELECT task_id, CAST(strftime('%s','now') AS INTEGER) * 1000, 'uran',
               'handover ' || id || ' cancelled (handovers were removed)'
        FROM handovers WHERE status = 'pending';
    DROP TABLE handovers;
",
};

//! 待送到 GitLab 的狀態通知另存一張小表：`events` 不刪除，每 30 秒重查所有送過的通知會愈來愈慢。
//! 由 trigger 維護：寫入 `notice <state>` 時加入，寫入 `notified <state>` 時刪除這個任務同狀態的。
//! 另加依時間查詢事件、依狀態與期限查詢核准的 index。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122202,
    name: "pending_notices",
    sql: "
    CREATE TABLE pending_notices (
    event_id INTEGER PRIMARY KEY,
    task_id INTEGER NOT NULL,
    state TEXT NOT NULL
    );
    INSERT INTO pending_notices (event_id, task_id, state)
    SELECT e.id, e.task_id, substr(e.event, 8) FROM events e
    WHERE e.actor = 'uran' AND e.event >= 'notice ' AND e.event < 'notice!'
    AND NOT EXISTS (SELECT 1 FROM events n WHERE n.task_id = e.task_id AND n.id > e.id
    AND n.actor = 'uran' AND n.event = 'notified ' || substr(e.event, 8));
    CREATE TRIGGER notice_queued AFTER INSERT ON events
    WHEN NEW.actor = 'uran' AND NEW.event >= 'notice ' AND NEW.event < 'notice!'
    BEGIN
    INSERT INTO pending_notices (event_id, task_id, state) VALUES (NEW.id, NEW.task_id, substr(NEW.event, 8));
    END;
    CREATE TRIGGER notice_sent AFTER INSERT ON events
    WHEN NEW.actor = 'uran' AND NEW.event >= 'notified ' AND NEW.event < 'notified!'
    BEGIN
    DELETE FROM pending_notices WHERE task_id = NEW.task_id AND state = substr(NEW.event, 10);
    END;
    CREATE INDEX events_ts ON events (ts_ms, id);
    CREATE INDEX approvals_status ON approvals (status, expires_ms);
",
};

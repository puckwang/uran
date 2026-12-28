//! 送出前先給使用者審核的 GitLab 留言與變更 (`docs/web/reviews.md`)；對話有沒有還沒回答的選擇題。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026122810,
    name: "comment_reviews",
    // task_id：0 為 comment_on、label_on (沒有任務)；call：送給 oberon 的位置與討論串 (JSON，不含內文)；
    // body：agent 的原文 (label、reviewer 為 {add, remove} 的 JSON)；edited：使用者改過的 (或留下的)；choice：`send`、`drop`，NULL 為還沒決定；told：已在第 `turn` 個回合告訴 agent 沒送出
    sql: "
    CREATE TABLE comment_reviews (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        agent TEXT NOT NULL,
        chat TEXT,
        task_id INTEGER NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('mr', 'issue')),
        project_id INTEGER NOT NULL,
        path TEXT NOT NULL,
        iid INTEGER NOT NULL,
        source TEXT NOT NULL CHECK (source IN ('comment', 'request_changes', 'reviewed', 'labels', 'reviewers')),
        call TEXT NOT NULL,
        body TEXT NOT NULL,
        hash TEXT NOT NULL,
        edited TEXT,
        choice TEXT CHECK (choice IN ('send', 'drop')),
        state TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'queued', 'sending', 'sent', 'dropped')),
        note TEXT,
        told INTEGER NOT NULL DEFAULT 0,
        turn INTEGER,
        created_ms INTEGER NOT NULL,
        updated_ms INTEGER NOT NULL
    );
    CREATE INDEX comment_reviews_state ON comment_reviews (state, updated_ms);
    CREATE INDEX comment_reviews_hash ON comment_reviews (agent, hash);
    ALTER TABLE chats ADD COLUMN asked INTEGER NOT NULL DEFAULT 0;
",
};

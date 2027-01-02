//! 從對話學流程 (`docs/web/flows.md`「從對話學流程」)：每次回顧一列。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2027010210,
    name: "flow_reviews",
    // chat：回顧的對話；沒有可讀的就沒有開始時為空字串。approval：它提出的流程。open：還沒封存
    sql: "
    CREATE TABLE flow_reviews (
        id       INTEGER PRIMARY KEY AUTOINCREMENT,
        agent    TEXT NOT NULL,
        chat     TEXT NOT NULL,
        at_ms    INTEGER NOT NULL,
        approval INTEGER,
        open     INTEGER NOT NULL
    );
    CREATE INDEX flow_reviews_agent ON flow_reviews (agent, id);
    CREATE INDEX flow_reviews_chat ON flow_reviews (chat);
",
};

//! 大廳 @ 其他主機的 Agent (`docs/web/lobby.md`)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026123011,
    name: "host_lobby",
    // lobby_mentions.far：其他主機的 Agent：1 還沒放進信箱、2 已放進；這台的為 0
    // lobby_fars：話題中開在其他主機的對話。gone：不能再接著說；seat：那台最近回報的狀態 (JSON)
    // lobby_asks：這台替 peer 的大廳開的對話。body：先前的訊息、還沒做完的 @ (JSON)；seat：最近回報的狀態
    sql: "
    ALTER TABLE lobby_mentions ADD COLUMN far INTEGER NOT NULL DEFAULT 0;
    CREATE INDEX lobby_mentions_far ON lobby_mentions (far) WHERE far = 1;
    CREATE TABLE lobby_fars (
        chat TEXT PRIMARY KEY,
        untrusted INTEGER NOT NULL DEFAULT 0,
        gone INTEGER NOT NULL DEFAULT 0,
        seat TEXT NOT NULL DEFAULT ''
    );
    CREATE TABLE lobby_asks (
        chat TEXT PRIMARY KEY,
        peer TEXT NOT NULL,
        body TEXT NOT NULL,
        seat TEXT NOT NULL DEFAULT ''
    );
",
};

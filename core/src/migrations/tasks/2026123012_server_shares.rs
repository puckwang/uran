//! Agent 分享給其他主機連的 server (`docs/hosts.md`「連 server」)。

use super::Migration;

pub const MIGRATION: Migration = Migration {
    id: 2026123012,
    name: "server_shares",
    // source：server 在哪一台 (信箱的代號)；target：從哪一台連。空的為這台，兩個都有的由這台轉送
    // port：server 在它的容器內的 port；local：連的那台的容器內開的 port，還沒開時為 NULL
    sql: "
    CREATE TABLE server_shares (
        id TEXT PRIMARY KEY,
        source TEXT NOT NULL,
        target TEXT NOT NULL,
        from_agent TEXT NOT NULL,
        to_agent TEXT NOT NULL,
        from_env TEXT NOT NULL,
        to_env TEXT NOT NULL,
        port INTEGER NOT NULL,
        local INTEGER,
        created_ms INTEGER NOT NULL,
        expires_ms INTEGER NOT NULL
    );
",
};

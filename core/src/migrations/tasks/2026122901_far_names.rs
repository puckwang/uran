//! 其他主機的 Agent 由 `<主機>/<Agent>` 改寫成 `<主機>:<Agent>`：交接的檔案、其他主機的主對話、流程與它的執行。
//! 對話裡已經送出的文字不改。等待核准的流程修改綁定原本的內容，也不改：核准時會說明要重新提出。

use super::Migration;

/// JSON 欄位 `$col` 中 `$at` (json_tree 的列) 指到的名稱逐個換掉；沒有要換的列不動
macro_rules! json_names {
    ($table:literal, $col:literal, $at:literal) => {
        concat!(
            "UPDATE ", $table, " SET ", $col, " = (WITH RECURSIVE
        hits AS (SELECT row_number() OVER () AS n, fullkey, atom FROM json_tree(", $table, ".", $col, ")
                 WHERE type = 'text' AND ", $at, " AND atom GLOB '[a-z]*/[a-z]*' AND atom NOT GLOB '*[^a-z0-9/-]*'),
        done(n, doc) AS (SELECT 0, ", $table, ".", $col, " UNION ALL
                 SELECT hits.n, json_set(doc, hits.fullkey, replace(hits.atom, '/', ':')) FROM done JOIN hits ON hits.n = done.n + 1)
        SELECT doc FROM done ORDER BY n DESC LIMIT 1)
    WHERE json_valid(", $col, ") AND instr(", $col, ", '/') > 0;\n"
        )
    };
}

pub const MIGRATION: Migration = Migration {
    id: 2026122901,
    name: "far_names",
    sql: concat!(
        "UPDATE handoffs SET from_agent = replace(from_agent, '/', ':'), to_agent = replace(to_agent, '/', ':');
    UPDATE chats SET agent = replace(agent, '/', ':') WHERE origin = 'host';\n",
        json_names!("flows", "def", "path GLOB '$.nodes[[]*].agents'"),
        json_names!("flow_versions", "def", "path GLOB '$.nodes[[]*].agents'"),
        json_names!(
            "flow_runs",
            "state",
            "(path GLOB '$.def.nodes[[]*].agents' OR (key = 'agent' AND path GLOB '$.steps[[]*].seats[[]*]'))"
        ),
    ),
};

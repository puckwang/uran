//! Miranda：agent 與 uran core 之間的訊息轉送 (只負責傳輸，不做決定)。
//!
//! - agent 端：MCP over HTTP (`POST /mcp`，JSON-RPC 2.0)，只在 internal 的 agent network 上
//! - core 端：容器內的 unix socket；core 以 `exec -i uran-miranda /miranda control` 接上 (stdio)，
//!   每筆請求一行 JSON，等 core 回覆後再回給 agent
//!
//! 不持有任何秘密、不連外；所有驗證與狀態都在 core。這裡的 schema 檢查只是入口過濾。
#![recursion_limit = "256"] // `mcp::tools()` 的 json! 超過預設的巨集展開深度

pub mod compact;
pub mod conn;
pub mod hook;
pub mod mcp;
pub mod relay;
pub mod server;

/// agent 送來的 HTTP body 上限
pub const MAX_BODY: usize = 256 * 1024;
/// 控制通道一行的上限 (兩個方向)
pub const MAX_LINE: usize = 1024 * 1024;
/// 任務結果的上限 (與 core 相同)
pub const MAX_RESULT: usize = 64 * 1024;
/// 留言的上限 (與 core 相同；core 清洗後再交給 oberon)
pub const MAX_COMMENT: usize = 64 * 1024;

/// agent 名稱：小寫英數與 `-`，英文字母開頭，最長 32 字元 (與 core 的規則相同)。
pub fn valid_agent(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_names() {
        for ok in ["main", "a", "reviewer-2"] {
            assert!(valid_agent(ok), "{ok}");
        }
        for bad in [
            "",
            "Main",
            "1a",
            "-a",
            "a_b",
            "a/b",
            "../x",
            "a\n",
            "é",
            &"a".repeat(33),
        ] {
            assert!(!valid_agent(bad), "{bad:?}");
        }
    }
}

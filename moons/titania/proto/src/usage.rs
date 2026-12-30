//! 用量分析頁 (`usage.get`、`usage.session`)：token、金額 (core 依單價計算)、session 的時間軸。
//! 資料來自 hook 與 agent 的 session 紀錄，agent 可以偽造，只供分析；不含 prompt、tool 參數與結果的內容。

use crate::admin::AgentFilter;
use crate::agents::Name;
use crate::wire::Query;
use serde::{Deserialize, Deserializer, Serialize};

/// 期間：1 小時、5 小時 (訂閱配額的區段)、24 小時、7 天、30 天
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UsageRange {
    #[serde(rename = "1h")]
    Hour,
    #[serde(rename = "5h")]
    FiveHours,
    #[serde(rename = "24h")]
    Day,
    #[serde(rename = "7d")]
    Week,
    #[serde(rename = "30d")]
    Month,
}

impl UsageRange {
    /// 範圍與每格的長度 (毫秒)：1 小時每 1 分、5 小時每 5 分、24 小時每 1 小時、7 天每 6 小時、30 天每 1 天
    pub fn span_ms(self) -> (i64, i64) {
        const MIN: i64 = 60_000;
        const HOUR: i64 = 60 * MIN;
        match self {
            UsageRange::Hour => (HOUR, MIN),
            UsageRange::FiveHours => (5 * HOUR, 5 * MIN),
            UsageRange::Day => (24 * HOUR, HOUR),
            UsageRange::Week => (7 * 24 * HOUR, 6 * HOUR),
            UsageRange::Month => (30 * 24 * HOUR, 24 * HOUR),
        }
    }
}

/// `usage.get`
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UsageArgs {
    pub range: UsageRange,
    /// 只算這個 Agent；空字串為全部
    pub agent: AgentFilter,
    /// 只算期間內用過這個 tool 的 session；空字串為全部
    pub tool: Query,
}

/// session id：小寫十六進位與 `-`，8 到 64 字元 (Claude Code 的 UUID)
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct SessionId(String);

impl SessionId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub fn valid_session_id(s: &str) -> bool {
    (8..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b) || b == b'-')
}

impl<'de> Deserialize<'de> for SessionId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if valid_session_id(&s) {
            Ok(Self(s))
        } else {
            Err(serde::de::Error::custom("invalid session id"))
        }
    }
}

/// `usage.session`
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UsageSessionArgs {
    pub agent: Name,
    pub session: SessionId,
}

/// token 的四類與 1 小時的 cache write (含在 `cache_creation` 內)
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TokenCounts {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_creation: u64,
    pub cache_creation_1h: u64,
}

/// 一個 session 在範圍內的用量
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UsageSession {
    pub agent: String,
    pub session: String,
    /// 對話或 Thread 的標題 (沒有對應的對話時為 null)
    pub title: Option<String>,
    /// 最後一次回報的 model
    pub model: Option<String>,
    pub first_ms: u64,
    pub last_ms: u64,
    pub tokens: TokenCounts,
    /// 金額 (百萬分之一美元；model 不認得時不計)
    pub cost_micro_usd: u64,
    /// hook 回報的回合數 (含 subagent)
    pub turns: u32,
    pub tools: u32,
    pub tool_failures: u32,
}

/// 一個 model 在範圍內的用量
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UsageModel {
    pub model: String,
    pub tokens: TokenCounts,
    pub cost_micro_usd: u64,
}

/// 一個 tool 在範圍內的次數
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UsageTool {
    pub tool: String,
    pub count: u32,
    pub failures: u32,
}

/// 一個 Agent 在範圍內用一個 skill 的次數
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UsageSkill {
    pub agent: String,
    pub skill: String,
    /// 全部的次數 (含 `typed` 與 `failures`)
    pub count: u32,
    /// 其中使用者輸入 `/名稱` 用的
    pub typed: u32,
    pub failures: u32,
    pub last_ms: u64,
}

/// 怎麼找對方
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TalkKind {
    /// 你在對話中說話
    Say,
    /// 開 Thread
    Spawn,
    /// 傳訊息給 Thread
    Message,
    /// 大廳的 @
    Lobby,
    /// 交接檔案
    Handoff,
    /// 流程的步驟
    Flow,
}

/// 一方主動找另一方。節點為 `you`、`agent:<名稱>`、`thread:<對話 id>`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Talk {
    pub from: String,
    pub to: String,
    pub count: u32,
    pub last_ms: u64,
    pub kinds: std::collections::BTreeMap<TalkKind, u32>,
}

/// 關係圖中的 Thread
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TalkThread {
    pub id: String,
    /// 其他主機的為 `<主機>:<名稱>`
    pub agent: String,
    /// null：已刪除，或在其他主機
    pub title: Option<String>,
    /// 最上層的主 Agent
    pub root: String,
    /// 在哪一台 (這台的省略)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// 用量分析的關係圖
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TalkView {
    /// 由另一台主機來看時，那一台在這裡的名稱：合成一張圖時才知道 `<主機>:<名稱>` 是它的 Agent
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asker: Option<String>,
    /// `list` 中出現的 Thread
    pub threads: Vec<TalkThread>,
    /// 最近的在前，最多 500 筆
    pub list: Vec<Talk>,
}

/// `usage.get`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UsageView {
    pub from_ms: u64,
    pub bucket_ms: u64,
    /// 每格的 token (格數同範圍)
    pub trend: Vec<TokenCounts>,
    /// token 多的在前，最多 200 個
    pub sessions: Vec<UsageSession>,
    /// 期間內有用量的 Agent (不受 Agent 篩選影響，給下拉選單)
    pub agents: Vec<String>,
    /// 期間內用過的 tool (受 Agent 篩選、不受 tool 篩選影響，給下拉選單)，依名稱，最多 200 個
    pub tool_names: Vec<String>,
    /// 期間內所有 session 的數量 (`trend`、`models`、`tools` 含沒有列在 `sessions` 的)
    pub session_count: u32,
    pub models: Vec<UsageModel>,
    /// 次數多的在前，最多 50 個
    pub tools: Vec<UsageTool>,
    /// 每個 Agent 的每個 skill 一筆，次數多的在前，最多 200 筆
    pub skills: Vec<UsageSkill>,
    /// 誰找誰；`agent` 指定時只含它與它的 Thread 的
    pub talks: TalkView,
}

/// 時間軸的一次 API 呼叫
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TraceCall {
    pub ts_ms: u64,
    pub model: String,
    pub tokens: TokenCounts,
    /// 這次送出的 context (input + cache read + cache write)
    pub context: u64,
    /// 這次呼叫的 tool 名稱 (最多 20 個)
    pub tools: Vec<String>,
}

/// 大的 tool 結果 (> 1 萬字元)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TraceResult {
    pub ts_ms: u64,
    pub tool: String,
    pub chars: u64,
}

/// 依 tool 加總的結果大小
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TraceTool {
    pub tool: String,
    pub count: u32,
    pub chars: u64,
    pub max_chars: u64,
}

/// 一個 session 或 subagent 的時間軸
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TraceView {
    pub id: String,
    /// 依時間，最多 5000 次 (超過時平均取樣，`sampled`)
    pub calls: Vec<TraceCall>,
    pub sampled: bool,
    pub total: TokenCounts,
    pub cost_micro_usd: u64,
    pub peak_context: u64,
    pub compactions: Vec<u64>,
    /// 最多 200 筆
    pub large_results: Vec<TraceResult>,
    /// 結果字元多的在前，最多 50 個
    pub tools: Vec<TraceTool>,
    pub truncated: bool,
}

/// `usage.session`：沒有紀錄檔時 `found` 為 false
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UsageSessionView {
    pub found: bool,
    pub main: Option<TraceView>,
    /// 最多 200 個
    pub subagents: Vec<TraceView>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_are_strict() {
        let ok = |s: &str| serde_json::from_str::<UsageSessionArgs>(s).is_ok();
        assert!(ok(
            r#"{"agent":"dev","session":"2926dd8c-1234-4abc-9def-0123456789ab"}"#
        ));
        for bad in [
            r#"{"agent":"dev","session":"../../etc/passwd"}"#,
            r#"{"agent":"dev","session":"2926DD8C-1234"}"#,
            r#"{"agent":"dev","session":"2926dd8c/1234"}"#,
            r#"{"agent":"dev","session":"2926dd8c%2f1234"}"#,
            r#"{"agent":"dev","session":"2926dd8c\u0000aaaa"}"#,
            r#"{"agent":"dev","session":"abc"}"#,
            r#"{"agent":"dev","session":1}"#,
            r#"{"agent":"../x","session":"2926dd8c-1234"}"#,
            r#"{"agent":"dev","session":"2926dd8c-1234","x":1}"#,
            r#"{"agent":"dev"}"#,
        ] {
            assert!(!ok(bad), "{bad}");
        }
        let range = |s: &str| serde_json::from_str::<UsageArgs>(s).is_ok();
        for good in ["1h", "5h", "24h", "7d", "30d"] {
            assert!(
                range(&format!(r#"{{"range":"{good}","agent":"","tool":""}}"#)),
                "{good}"
            );
        }
        for bad in ["1H", "90d", "", "5h ", "1h\\u0000"] {
            assert!(!range(&format!(r#"{{"range":"{bad}","agent":"","tool":""}}"#)), "{bad}");
        }
        assert!(range(r#"{"range":"5h","agent":"dev","tool":"mcp__uran__push"}"#));
        assert!(!range(r#"{"range":"5h"}"#));
        assert!(!range(r#"{"range":"5h","agent":"dev"}"#));
        for bad in ["a\\u0000", "a\\n", "a\\u202e", &"a".repeat(101)] {
            assert!(
                !range(&format!(r#"{{"range":"5h","agent":"","tool":"{bad}"}}"#)),
                "{bad}"
            );
        }
        for bad in ["Dev", "../x", "dev ", "' OR 1=1", "dev\\u0000"] {
            assert!(
                !range(&format!(r#"{{"range":"5h","agent":"{bad}","tool":""}}"#)),
                "{bad}"
            );
        }
    }

    #[test]
    fn spans_are_exact() {
        let n = |r: UsageRange| {
            let (span, bucket) = r.span_ms();
            span / bucket
        };
        assert_eq!(
            [
                UsageRange::Hour,
                UsageRange::FiveHours,
                UsageRange::Day,
                UsageRange::Week,
                UsageRange::Month
            ]
            .map(n),
            [60, 60, 24, 28, 30]
        );
    }
}

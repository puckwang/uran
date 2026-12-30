//! 對話大廳 (`docs/web/lobby.md`)：`lobby.*` 的參數與結果。

use serde::{Deserialize, Deserializer, Serialize};

use crate::admin::agent_name_ok;
use crate::agents::host_agent;
use crate::chats::{ChatId, ChatText, PermitView};
use crate::text::Invalid;
use crate::wire::Id;

/// 一則訊息最多 @ 幾個 Agent
pub const MAX_AGENTS: usize = 50;

/// 被 @ 的 Agent：1 到 [`MAX_AGENTS`] 個，不重複。其他主機的為 `<主機>:<Agent>`
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Mentions(Vec<String>);

impl Mentions {
    pub fn new(list: Vec<String>) -> Result<Self, Invalid> {
        let bad = |reason| {
            Err(Invalid {
                field: "agents",
                reason,
            })
        };
        if !(1..=MAX_AGENTS).contains(&list.len()) {
            return bad("must be 1 to 50 agents");
        }
        if !list.iter().all(|n| agent_name_ok(n) || host_agent(n).is_some()) {
            return bad("must be agent names");
        }
        if (1..list.len()).any(|i| list[..i].contains(&list[i])) {
            return bad("must not repeat an agent");
        }
        Ok(Self(list))
    }

    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }
}

impl<'de> Deserialize<'de> for Mentions {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Mentions::new(Vec::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LobbyList {
    /// 已封存的
    pub closed: bool,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LobbySend {
    /// 省略時開新話題
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<Id>,
    pub agents: Mentions,
    pub text: ChatText,
    /// 這次送出的編號 (UUID)：重試時相同，core 只送一次
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<ChatId>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub enum LobbyDo {
    /// 失敗的再試一次
    Retry { chat: ChatId },
    /// 接力次數用完：再給一份 (`message`：起頭的使用者訊息)
    Continue { message: Id },
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LobbyAct {
    pub topic: Id,
    #[serde(rename = "do")]
    pub act: LobbyDo,
}

/// `lobby.send` 的結果
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LobbySent {
    pub topic: u64,
}

/// 話題中的一則訊息
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LobbyMessage {
    pub id: u64,
    /// 寫的 Agent；使用者寫的省略
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    pub text: String,
    /// @ 了誰
    pub to: Vec<String>,
    /// 其中接力次數用完、還沒送達的
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<String>,
    /// 寫的對話處理過不受信任的任務：其他 Agent 讀不到
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untrusted: bool,
    pub created_ms: i64,
}

/// 一個 Agent 在話題中的對話
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LobbySeat {
    pub agent: String,
    pub chat: String,
    /// `queued` (等著開始)，其他同 [`crate::chats::ChatView::state`]；`gone`：不能再接著說
    pub state: String,
    /// 計畫的進度
    pub done: u32,
    pub total: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    /// 等你回答的權限詢問
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permits: Vec<PermitView>,
    /// 有等你決定的核准
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub approval: bool,
    /// 最近一個回合失敗的原因
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 等配額重置，自動續跑的時間
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_ms: Option<i64>,
    /// 在其他主機，而那台現在沒連上
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub offline: bool,
}

/// 接力次數用完、等你按「繼續」
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LobbyHeld {
    /// 起頭的使用者訊息
    pub message: u64,
    pub count: u32,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LobbyTopic {
    pub id: u64,
    pub updated_ms: i64,
    /// 舊到新
    pub messages: Vec<LobbyMessage>,
    /// 沒有帶上的較舊訊息數 (第一則一定帶上)
    pub skipped: u32,
    pub seats: Vec<LobbySeat>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<LobbyHeld>,
}

/// `lobby.list`：最近有動靜的在前
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LobbyTopics {
    pub topics: Vec<LobbyTopic>,
    pub truncated: bool,
    /// 每則訊息可以接力幾次
    pub mentions: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 名稱的變形、重複、數量與多的欄位
    #[test]
    fn hostile_values_are_rejected() {
        let send = |v: serde_json::Value| serde_json::from_value::<LobbySend>(v).is_ok();
        assert!(send(json!({"agents": ["dev", "reviewer"], "text": "hi"})));
        assert!(send(json!({"topic": 1, "agents": ["dev"], "text": "@other hi"})));
        assert!(send(json!({"agents": ["dev", "vm:dev"], "text": "hi"})));
        let many: Vec<String> = (0..51).map(|i| format!("a{i}")).collect();
        for agents in [
            json!([]),
            json!(["dev", "dev"]),
            json!(["Dev"]),
            json!(["../dev"]),
            json!(["dev\n"]),
            json!(["ｄev"]),
            json!(["vm:"]),
            json!(["/dev"]),
            json!(["vm:dev/x"]),
            json!(["VM:dev"]),
            json!(["vm:*"]),
            json!(["vm:dev", "vm:dev"]),
            json!([""]),
            json!(many),
            json!("dev"),
            json!(null),
        ] {
            assert!(!send(json!({"agents": agents, "text": "hi"})), "{agents}");
        }
        for v in [
            json!({"agents": ["dev"], "text": " \n"}),
            json!({"agents": ["dev"], "text": "a\u{202e}b"}),
            json!({"agents": ["dev"], "text": "hi", "from": "dev"}),
            json!({"agents": ["dev"], "text": "hi", "topic": 0}),
            json!({"agents": ["dev"], "text": "hi", "topic": "1"}),
        ] {
            assert!(!send(v.clone()), "{v}");
        }
        let act = |v| serde_json::from_value::<LobbyAct>(v).is_ok();
        let chat = "0f8fad5b-d9cb-469f-a165-70867728950e";
        assert!(act(json!({"topic": 1, "do": {"action": "retry", "chat": chat}})));
        assert!(act(json!({"topic": 1, "do": {"action": "continue", "message": 2}})));
        for v in [
            json!({"topic": 1, "do": {"action": "retry", "chat": "../x"}}),
            json!({"topic": 1, "do": {"action": "retry", "chat": chat.to_uppercase()}}),
            json!({"topic": 1, "do": {"action": "continue", "message": 2, "times": 99}}),
            json!({"topic": 1, "do": {"action": "approve", "chat": chat}}),
        ] {
            assert!(!act(v.clone()), "{v}");
        }
    }
}

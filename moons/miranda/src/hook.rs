//! Claude Code 的 hook 回報的用量 (`POST /hook`)：入口過濾，儲存與彙整在 core。

use serde::{Deserialize, Serialize};

/// 一筆用量：`tool` (PostToolUse)、`tool_failure` (PostToolUseFailure)、`turn` (Stop、SubagentStop 時從
/// transcript 加總的 token)。agent 可以偽造 (同一個容器)，只用於統計，不作為任何決定的依據
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HookEvent {
    pub kind: String,
    /// tool 名稱 (MCP tool 為 `mcp__<server>__<tool>`)
    #[serde(default)]
    pub tool: Option<String>,
    /// `Skill` tool 的技能名稱
    #[serde(default)]
    pub skill: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub cache_creation_tokens: u64,
}

/// tool、skill、model 名稱：1 到 128 個 `[A-Za-z0-9_.:@/-]`
pub fn valid_name(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'@' | b'/' | b'-'))
}

/// 一次回報的 token 上限 (超過視為格式錯誤)
pub const MAX_TOKENS: u64 = 1_000_000_000;

impl HookEvent {
    pub fn valid(&self) -> bool {
        let names = [&self.tool, &self.skill, &self.model]
            .iter()
            .all(|n| n.as_deref().is_none_or(valid_name));
        let tokens = [
            self.input_tokens,
            self.output_tokens,
            self.cache_read_tokens,
            self.cache_creation_tokens,
        ]
        .iter()
        .all(|t| *t <= MAX_TOKENS);
        let shape = match self.kind.as_str() {
            "tool" | "tool_failure" => self.tool.is_some() && self.model.is_none(),
            "turn" => self.tool.is_none() && self.skill.is_none(),
            _ => false,
        };
        names && tokens && shape
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Option<HookEvent> {
        serde_json::from_str::<HookEvent>(s).ok().filter(HookEvent::valid)
    }

    #[test]
    fn events_are_strict() {
        assert!(parse(r#"{"kind":"tool","tool":"Bash"}"#).is_some());
        assert!(parse(r#"{"kind":"tool","tool":"Skill","skill":"pdf"}"#).is_some());
        assert!(parse(r#"{"kind":"tool_failure","tool":"mcp__uran__push"}"#).is_some());
        assert!(parse(r#"{"kind":"turn","model":"claude-x","input_tokens":10,"output_tokens":5}"#).is_some());
        for bad in [
            r#"{"kind":"tool"}"#,
            r#"{"kind":"other","tool":"Bash"}"#,
            r#"{"kind":"tool","tool":"Bash","extra":1}"#,
            r#"{"kind":"tool","tool":"Ba sh"}"#,
            r#"{"kind":"tool","tool":"Bash\u001b[2J"}"#,
            r#"{"kind":"tool","tool":""}"#,
            r#"{"kind":"turn","tool":"Bash"}"#,
            r#"{"kind":"turn","input_tokens":-1}"#,
            r#"{"kind":"turn","input_tokens":1000000001}"#,
            r#"{"kind":"turn","input_tokens":"1"}"#,
            r#"{"kind":"tool","tool":"Bash","kind":"turn"}"#,
        ] {
            assert!(parse(bad).is_none(), "{bad}");
        }
        assert!(parse(&format!(r#"{{"kind":"tool","tool":"{}"}}"#, "a".repeat(129))).is_none());
    }
}

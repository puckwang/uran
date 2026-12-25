//! Claude Code 的 hook 回報的用量 (`POST /hook`)：入口過濾，儲存與彙整在 core。

use serde::{Deserialize, Serialize};

/// 一筆用量：`redefine` (Bash 的 PreToolUse：定義 alias、hash 表或 git include，只用於通知)、`notify` (同上：符合權限模式 notify 的規則)、`tool` (PostToolUse)、`tool_failure` (PostToolUseFailure)、`skill` (UserPromptExpansion：使用者輸入 `/名稱`)、`turn` (Stop、SubagentStop 時從
/// transcript 加總的 token)。agent 可以偽造 (同一個容器)，只用於統計與工作中不休眠的判斷，不作為權限或安全決定的依據
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HookEvent {
    pub kind: String,
    /// tool 名稱 (MCP tool 為 `mcp__<server>__<tool>`)
    #[serde(default)]
    pub tool: Option<String>,
    /// `Skill` tool 或使用者輸入的 `/名稱` (`skill`) 的技能名稱
    #[serde(default)]
    pub skill: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// Bash 的指令或檔案路徑 (只有 `tool`、`redefine`、`notify`)：core 比對權限模式 notify 的規則後發通知，不儲存
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// 比對到的規則 (只有 `notify`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub cache_creation_tokens: u64,
    /// 其中 1 小時 TTL 的 cache write (不可大於 `cache_creation_tokens`)
    #[serde(default)]
    pub cache_creation_1h_tokens: u64,
    /// Claude Code 的 session id (hook 輸入的 `session_id`；[`valid_claude_session`])
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_session: Option<String>,
}

/// Claude 訂閱的用量配額 (statusLine 的 `rate_limits`，`/opt/uran/hooks/statusline` 回報)：5 小時與每週的
/// 使用百分比與重置時間 (epoch 秒)。agent 可以偽造，只用於顯示
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct QuotaReport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub five_hour: Option<QuotaWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seven_day: Option<QuotaWindow>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct QuotaWindow {
    pub used_percentage: f64,
    pub resets_at: u64,
}

impl QuotaReport {
    /// 至少一個區間；百分比 0..=100，重置時間在 2020..2100 年之間 (core 再以目前時間檢查)
    pub fn valid(&self) -> bool {
        let ok = |w: &QuotaWindow| {
            w.used_percentage.is_finite()
                && (0.0..=100.0).contains(&w.used_percentage)
                && (1_577_836_800..4_102_444_800).contains(&w.resets_at)
        };
        (self.five_hour.is_some() || self.seven_day.is_some())
            && [&self.five_hour, &self.seven_day]
                .iter()
                .all(|w| w.as_ref().is_none_or(ok))
    }
}

/// tool、skill、model 名稱：1 到 128 個 `[A-Za-z0-9_.:@/-]`
pub fn valid_name(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'@' | b'/' | b'-'))
}

/// Claude Code 的 session id：8 到 64 個小寫十六進位與 `-` (UUID)
pub fn valid_claude_session(s: &str) -> bool {
    (8..=64).contains(&s.len()) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f' | b'-'))
}

/// `target` 的上限 (位元組)
pub const MAX_TARGET: usize = 1024;
/// 規則 (`rule`) 的位元組上限
pub const MAX_RULE: usize = 128;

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
            self.cache_creation_1h_tokens,
        ]
        .iter()
        .all(|t| *t <= MAX_TOKENS);
        let target = self
            .target
            .as_deref()
            .is_none_or(|t| (1..=MAX_TARGET).contains(&t.len()) && !t.chars().any(char::is_control));
        let shape = match self.kind.as_str() {
            "tool" => self.tool.is_some() && self.model.is_none(),
            "redefine" | "notify" => self.tool.is_some() && self.model.is_none() && self.target.is_some(),
            "tool_failure" => self.tool.is_some() && self.model.is_none() && self.target.is_none(),
            "turn" => self.tool.is_none() && self.skill.is_none() && self.target.is_none(),
            "skill" => self.skill.is_some() && self.tool.is_none() && self.model.is_none() && self.target.is_none(),
            _ => false,
        };
        let session = self.claude_session.as_deref().is_none_or(valid_claude_session);
        let rule = self.rule.is_some() == (self.kind == "notify")
            && self
                .rule
                .as_deref()
                .is_none_or(|r| (1..=MAX_RULE).contains(&r.len()) && !r.chars().any(char::is_control));
        names
            && rule
            && tokens
            && session
            && target
            && self.cache_creation_1h_tokens <= self.cache_creation_tokens
            && shape
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Option<HookEvent> {
        serde_json::from_str::<HookEvent>(s).ok().filter(HookEvent::valid)
    }

    #[test]
    fn quota_reports_are_strict() {
        let q = |s: &str| serde_json::from_str::<QuotaReport>(s).ok().filter(QuotaReport::valid);
        assert!(q(r#"{"five_hour":{"used_percentage":42.5,"resets_at":1796700000}}"#).is_some());
        assert!(
            q(r#"{"five_hour":{"used_percentage":0,"resets_at":1796700000},"seven_day":{"used_percentage":100,"resets_at":1797000000}}"#)
                .is_some()
        );
        for bad in [
            r#"{}"#,
            r#"{"five_hour":{"used_percentage":-1,"resets_at":1796700000}}"#,
            r#"{"five_hour":{"used_percentage":100.1,"resets_at":1796700000}}"#,
            r#"{"five_hour":{"used_percentage":"42","resets_at":1796700000}}"#,
            r#"{"five_hour":{"used_percentage":42,"resets_at":1796700000000}}"#,
            r#"{"five_hour":{"used_percentage":42,"resets_at":5}}"#,
            r#"{"five_hour":{"used_percentage":42,"resets_at":-5}}"#,
            r#"{"five_hour":{"used_percentage":42}}"#,
            r#"{"five_hour":{"used_percentage":42,"resets_at":1796700000,"x":1}}"#,
            r#"{"one_hour":{"used_percentage":42,"resets_at":1796700000}}"#,
            r#"{"five_hour":{"used_percentage":1e999,"resets_at":1796700000}}"#,
        ] {
            assert!(q(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn events_are_strict() {
        assert!(parse(r#"{"kind":"tool","tool":"Bash"}"#).is_some());
        assert!(parse(r#"{"kind":"tool","tool":"Skill","skill":"pdf"}"#).is_some());
        assert!(parse(r#"{"kind":"tool","tool":"Bash","target":"tmux kill-server"}"#).is_some());
        assert!(parse(r#"{"kind":"skill","skill":"docs:write","claude_session":"0123456789abcdef"}"#).is_some());
        for bad in [
            r#"{"kind":"skill"}"#,
            r#"{"kind":"skill","skill":""}"#,
            r#"{"kind":"skill","skill":"a b"}"#,
            r#"{"kind":"skill","skill":"pdf","tool":"Skill"}"#,
            r#"{"kind":"skill","skill":"pdf","model":"opus"}"#,
            r#"{"kind":"skill","skill":"pdf","target":"secret args"}"#,
            r#"{"kind":"skill","skill":"pdf","rule":"x"}"#,
        ] {
            assert!(parse(bad).is_none(), "{bad}");
        }
        // target：控制字元、空字串、超過上限、tool_failure 與 turn 帶 target 都拒絕
        for bad in [
            r#"{"kind":"tool","tool":"Bash","target":"a\u001b[2Jb"}"#.to_string(),
            r#"{"kind":"tool","tool":"Bash","target":"a\nb"}"#.to_string(),
            r#"{"kind":"tool","tool":"Bash","target":""}"#.to_string(),
            format!(
                r#"{{"kind":"tool","tool":"Bash","target":"{}"}}"#,
                "x".repeat(MAX_TARGET + 1)
            ),
            r#"{"kind":"tool_failure","tool":"Bash","target":"x"}"#.to_string(),
            r#"{"kind":"turn","target":"x"}"#.to_string(),
            r#"{"kind":"tool","tool":"Bash","target":1}"#.to_string(),
        ] {
            assert!(parse(&bad).is_none(), "{bad}");
        }
        assert!(parse(r#"{"kind":"tool_failure","tool":"mcp__uran__push"}"#).is_some());
        assert!(parse(r#"{"kind":"redefine","tool":"Bash","target":"alias g=git push"}"#).is_some());
        assert!(parse(r#"{"kind":"redefine","tool":"Bash"}"#).is_none());
        assert!(parse(r#"{"kind":"redefine","target":"alias g=x"}"#).is_none());
        let notify = r#"{"kind":"notify","tool":"Bash","target":"tmux kill-server","rule":"Bash(tmux kill-*)"}"#;
        assert!(parse(notify).is_some());
        for bad in [
            r#"{"kind":"notify","tool":"Bash","target":"x"}"#.to_string(),
            r#"{"kind":"notify","tool":"Bash","rule":"Bash(x)"}"#.to_string(),
            r#"{"kind":"redefine","tool":"Bash","target":"x","rule":"Bash(x)"}"#.to_string(),
            r#"{"kind":"tool","tool":"Bash","target":"x","rule":"Bash(x)"}"#.to_string(),
            r#"{"kind":"notify","tool":"Bash","target":"x","rule":""}"#.to_string(),
            r#"{"kind":"notify","tool":"Bash","target":"x","rule":"a\u001b"}"#.to_string(),
            notify.replace("kill-*", &"k".repeat(MAX_RULE)),
        ] {
            assert!(parse(&bad).is_none(), "{bad}");
        }
        assert!(parse(r#"{"kind":"turn","model":"claude-x","input_tokens":10,"output_tokens":5}"#).is_some());
        assert!(parse(r#"{"kind":"turn","cache_creation_tokens":10,"cache_creation_1h_tokens":10}"#).is_some());
        assert!(parse(r#"{"kind":"turn","claude_session":"2926dd8c-1234-4abc-9def-0123456789ab"}"#).is_some());
        // claude_session：大寫、路徑、空白、太短、太長、型別混淆
        for bad in [
            r#"{"kind":"turn","claude_session":"2926DD8C-1234"}"#,
            r#"{"kind":"turn","claude_session":"../../etc/x"}"#,
            r#"{"kind":"turn","claude_session":"2926dd8c 1234"}"#,
            r#"{"kind":"turn","claude_session":"abc"}"#,
            r#"{"kind":"turn","claude_session":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#,
            r#"{"kind":"turn","claude_session":12345678}"#,
            r#"{"kind":"turn","claude_session":""}"#,
        ] {
            assert!(parse(bad).is_none(), "{bad}");
        }
        for bad in [
            // 1 小時的 cache write 不可多於總數、不可為負
            r#"{"kind":"turn","cache_creation_tokens":10,"cache_creation_1h_tokens":11}"#,
            r#"{"kind":"turn","cache_creation_tokens":10,"cache_creation_1h_tokens":-1}"#,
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

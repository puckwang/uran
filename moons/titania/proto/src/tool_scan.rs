//! 呼叫工具前掃描指定內容 (`tool_scan.*`、`uran scan`)：規則的型別、長度與 WebUI 的參數。
//! regex 是否合法、Agent 是否存在由 core 檢查。

use serde::{Deserialize, Deserializer, Serialize, de};

use crate::text::is_hidden;

pub const MAX_RULES: usize = 50;
/// 規則名稱的字元數
pub const MAX_RULE_NAME: usize = 40;
/// 字串或 Pattern、一個例外的字元數
pub const MAX_PATTERN: usize = 500;
/// 字串太短會誤中一般文字
pub const MIN_LITERAL: usize = 4;
pub const MAX_EXCEPTIONS: usize = 20;
pub const MAX_SCOPE: usize = 64;
/// 「試一段文字」的 bytes
pub const MAX_TRY: usize = 4096;

/// 命中時怎麼辦 (由寬到嚴)
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ScanAction {
    /// 照常執行，通知使用者
    Notify,
    /// 使用者核准才執行
    Ask,
    #[default]
    Block,
}

/// 檢查哪些工具
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ScanTool {
    /// Bash、Monitor 的指令
    Commands,
    /// 指令執行的 script 與 curl 送出的檔案
    Scripts,
    /// WebFetch、WebSearch
    Web,
    /// 外部 MCP Server 的 tool
    Mcp,
    /// 寫到 GitLab、GitHub 的留言、MR 與 Issue
    Posts,
    /// Write、Edit 寫入的內容
    Files,
}

impl ScanTool {
    pub const ALL: [Self; 6] = [
        Self::Commands,
        Self::Scripts,
        Self::Web,
        Self::Mcp,
        Self::Posts,
        Self::Files,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Commands => "commands",
            Self::Scripts => "scripts",
            Self::Web => "web",
            Self::Mcp => "mcp",
            Self::Posts => "posts",
            Self::Files => "files",
        }
    }
}

/// 內建規則 (`tool_scan.results.<組>`) 命中時怎麼辦 (由寬到嚴)
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GroupAction {
    Off,
    #[default]
    Notify,
    Ask,
    Block,
}

impl GroupAction {
    pub fn action(self) -> Option<ScanAction> {
        match self {
            Self::Off => None,
            Self::Notify => Some(ScanAction::Notify),
            Self::Ask => Some(ScanAction::Ask),
            Self::Block => Some(ScanAction::Block),
        }
    }
}

/// 工具的結果從哪裡來
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ScanSource {
    /// WebFetch、WebSearch
    Web,
    /// 外部 MCP Server 的 tool
    Mcp,
    /// GitLab 與 GitHub
    Hosts,
    /// 檔案與指令的輸出
    Output,
    /// 其他 Agent 的訊息與回報
    Agents,
}

impl ScanSource {
    pub const ALL: [Self; 5] = [Self::Web, Self::Mcp, Self::Hosts, Self::Output, Self::Agents];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Mcp => "mcp",
            Self::Hosts => "hosts",
            Self::Output => "output",
            Self::Agents => "agents",
        }
    }
}

/// 一行看得見的文字，頭尾沒有空白
pub fn valid_line(s: &str, max: usize) -> bool {
    !s.is_empty() && s.trim() == s && s.chars().count() <= max && !s.chars().any(is_hidden)
}

fn line<'de, D: Deserializer<'de>>(d: D, max: usize, what: &str) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if valid_line(&s, max) {
        Ok(s)
    } else {
        Err(de::Error::custom(format!("invalid {what}")))
    }
}

fn name<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    line(d, MAX_RULE_NAME, "rule name")
}

fn old_name<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    match Option::<String>::deserialize(d)? {
        Some(s) if !valid_line(&s, MAX_RULE_NAME) => Err(de::Error::custom("invalid rule name")),
        s => Ok(s),
    }
}

fn pattern<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    line(d, MAX_PATTERN, "pattern")
}

fn list<'de, D: Deserializer<'de>>(d: D, max: usize, chars: usize, what: &str) -> Result<Vec<String>, D::Error> {
    let v = Vec::<String>::deserialize(d)?;
    let mut seen = std::collections::HashSet::new();
    if v.len() > max || !v.iter().all(|s| valid_line(s, chars) && seen.insert(s.as_str())) {
        return Err(de::Error::custom(format!("invalid {what}")));
    }
    Ok(v)
}

fn agents<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    list(d, MAX_SCOPE, 64, "agents")
}

fn exceptions<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    list(d, MAX_EXCEPTIONS, MAX_PATTERN, "exceptions")
}

/// 一條規則：`tool_scan.list` 的一項，也是 `tool_scan.save` 的內容
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScanRule {
    #[serde(deserialize_with = "name")]
    pub name: String,
    #[serde(deserialize_with = "pattern")]
    pub pattern: String,
    pub regex: bool,
    pub action: ScanAction,
    /// 空的為全部的 Agent
    #[serde(deserialize_with = "agents")]
    pub agents: Vec<String>,
    /// 不算命中的寫法
    #[serde(deserialize_with = "exceptions")]
    pub except: Vec<String>,
    /// 檢查哪些工具；`null` 為跟著共用的設定
    #[serde(deserialize_with = "tools")]
    pub tools: Option<Vec<ScanTool>>,
    /// 檢查工具的結果，不是送出的內容。`tools` 不適用
    pub results: bool,
    pub paused: bool,
}

fn tools<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<ScanTool>>, D::Error> {
    let v = Option::<Vec<ScanTool>>::deserialize(d)?;
    let mut seen = std::collections::HashSet::new();
    if v.as_ref()
        .is_some_and(|l| l.is_empty() || !l.iter().all(|t| seen.insert(*t)))
    {
        return Err(de::Error::custom("list each tool once"));
    }
    Ok(v)
}

/// `tool_scan.save`：`old` 是要修改的規則的名稱；`null` 為新增
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScanSave {
    #[serde(deserialize_with = "old_name")]
    pub old: Option<String>,
    pub rule: ScanRule,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScanRemove {
    #[serde(deserialize_with = "name")]
    pub name: String,
}

/// `tool_scan.try`：還沒存的規則會不會命中這段文字
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScanTry {
    #[serde(deserialize_with = "pattern")]
    pub pattern: String,
    pub regex: bool,
    #[serde(deserialize_with = "exceptions")]
    pub except: Vec<String>,
    #[serde(deserialize_with = "try_text")]
    pub text: String,
}

fn try_text<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if s.len() > MAX_TRY {
        return Err(de::Error::custom("the text is too long"));
    }
    Ok(s)
}

/// [`ScanTry`] 的結果：命中的位置 (以字元計)，依序、不重疊
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScanTried {
    pub hits: Vec<(usize, usize)>,
}

/// `tool_scan.release`：解除一段對話「之後對外的動作要你核准」
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScanRelease {
    pub chat: crate::chats::ChatId,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(k: &str, v: serde_json::Value) -> Result<ScanRule, serde_json::Error> {
        let mut r = serde_json::json!({"name": "我的 Email", "pattern": "me@example.com", "regex": false,
            "action": "block", "agents": [], "except": [], "tools": null, "results": false, "paused": false});
        r[k] = v;
        serde_json::from_value(r)
    }

    #[test]
    fn rules_are_checked_before_they_reach_core() {
        use serde_json::json;
        assert_eq!(rule("paused", json!(false)).unwrap().tools, None);
        assert_eq!(
            rule("tools", json!(["web", "files"])).unwrap().tools,
            Some(vec![ScanTool::Web, ScanTool::Files])
        );
        for (k, v) in [
            ("name", json!("")),
            ("name", json!(" a")),
            ("name", json!("a\nb")),
            ("name", json!("a\u{202e}b")),
            ("name", json!("x".repeat(41))),
            ("pattern", json!("")),
            ("pattern", json!("a\tb")),
            ("pattern", json!("x".repeat(501))),
            ("action", json!("allow")),
            ("action", json!("Block")),
            ("agents", json!(["a", "a"])),
            ("except", json!([""])),
            ("except", json!(vec!["x"; 2])),
            ("tools", json!([])),
            ("tools", json!(["web", "web"])),
            ("tools", json!(["read"])),
            ("results", json!(null)),
            ("extra", json!(1)),
        ] {
            assert!(rule(k, v.clone()).is_err(), "{k} {v}");
        }
    }

    #[test]
    fn stricter_actions_sort_last() {
        assert!(ScanAction::Notify < ScanAction::Ask && ScanAction::Ask < ScanAction::Block);
    }
}

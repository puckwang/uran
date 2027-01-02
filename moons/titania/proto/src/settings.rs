//! 設定頁：設定鍵與值的型別、Secret 的名稱與值 (docs/web/README.md「設定」)。
//!
//! 這裡只決定「鍵是否存在、值的型別與字元」；每個鍵能不能從網頁改 (級別) 由 core 的級別表決定，
//! 範圍與格式 (例如 `agent.memory` 的單位) 由 core 以 `uran config set` 的規則再檢查。

use std::fmt;

use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::text::{Invalid, check_text};

/// 值的型別
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `true`、`false`
    Bool,
    /// 0..=[`MAX_INT`] 的整數
    Int,
    /// 0..=[`MAX_TEXT`] 個字元
    Text,
    /// 只能是列出的值
    Choice(&'static [&'static str]),
    /// 0..=[`MAX_ITEMS`] 項，每項 1..=[`MAX_TEXT`] 個字元、不含 `,` 與空白
    List,
    /// 列出的值的子集合：每項都是列出的值之一、不重複
    Subset(&'static [&'static str]),
}

pub const MAX_INT: u64 = 1_000_000_000;
pub const MAX_TEXT: usize = 255;
pub const MAX_ITEMS: usize = 100;
/// 一次儲存最多的鍵數
pub const MAX_CHANGES: usize = 64;

const ENGINES: &[&str] = &["auto", "podman", "docker"];
const ASK_AUTO: &[&str] = &["ask", "auto"];
const LICENSE_MODES: &[&str] = &["off", "warn", "ask"];
const POLICY: &[&str] = &["deny", "ask", "allow"];
/// 權限規則的模式 (`mixed`：一組規則各自不同，只由 core 顯示，不能設定)
const RULE_MODES: &[&str] = &["deny", "ask", "notify", "silent"];
const SCAN_GROUP: &[&str] = &["off", "notify", "ask", "block"];
const LSP: &[&str] = &["typescript", "python", "csharp"];
const DECOY_LOCATIONS: &[&str] = &["system", "home", "root"];

/// 設定頁顯示的所有鍵 (順序即顯示順序)。core 的級別表必須涵蓋每一個 (core 有測試)。
pub const SETTINGS: &[(&str, Kind)] = &[
    ("engine", Kind::Choice(ENGINES)),
    ("auto_restart", Kind::Bool),
    ("workspace", Kind::Text),
    ("agent.memory", Kind::Text),
    ("agent.cpus", Kind::Text),
    ("agent.git_user_name", Kind::Text),
    ("agent.git_user_email", Kind::Text),
    ("agent.image_max_age_days", Kind::Int),
    ("agent.apt_packages", Kind::List),
    ("agent.lsp", Kind::Subset(LSP)),
    ("agent.npm_min_age_days", Kind::Int),
    ("agent.telemetry", Kind::Bool),
    ("agent.git_discard", Kind::Choice(POLICY)),
    ("agent.audit_source", Kind::Choice(&["otel", "hook"])),
    ("agent.decoys", Kind::Bool),
    ("agent.decoy_locations", Kind::Subset(DECOY_LOCATIONS)),
    ("updates.check", Kind::Bool),
    ("backup.enabled", Kind::Bool),
    ("backup.agent_files", Kind::Bool),
    ("cleanup.package_cache_days", Kind::Int),
    ("cleanup.package_cache_min_gb", Kind::Int),
    ("cleanup.build_cache_days", Kind::Int),
    ("cleanup.tmp_days", Kind::Int),
    ("cleanup.trim_days", Kind::Int),
    ("agent.vm_cache", Kind::Bool),
    ("sca.enabled", Kind::Bool),
    ("sca.lookup", Kind::Bool),
    ("sca.min_age_days", Kind::Int),
    ("sca.license_agpl", Kind::Choice(LICENSE_MODES)),
    ("sca.license_gpl", Kind::Choice(LICENSE_MODES)),
    ("sca.license_unknown", Kind::Choice(LICENSE_MODES)),
    ("sca.private", Kind::List),
    ("tool_scan.enabled", Kind::Bool),
    ("tool_scan.commands", Kind::Bool),
    ("tool_scan.scripts", Kind::Bool),
    ("tool_scan.web", Kind::Bool),
    ("tool_scan.mcp", Kind::Bool),
    ("tool_scan.posts", Kind::Bool),
    ("tool_scan.files", Kind::Bool),
    ("tool_scan.results.enabled", Kind::Bool),
    ("tool_scan.results.web", Kind::Bool),
    ("tool_scan.results.mcp", Kind::Bool),
    ("tool_scan.results.hosts", Kind::Bool),
    ("tool_scan.results.output", Kind::Bool),
    ("tool_scan.results.agents", Kind::Bool),
    ("tool_scan.results.except", Kind::List),
    ("tool_scan.results.hold_after_read", Kind::Bool),
    ("tool_scan.results.overrides", Kind::Choice(SCAN_GROUP)),
    ("tool_scan.results.identity", Kind::Choice(SCAN_GROUP)),
    ("tool_scan.results.conceal", Kind::Choice(SCAN_GROUP)),
    ("tool_scan.results.exfil", Kind::Choice(SCAN_GROUP)),
    ("tool_scan.results.commands", Kind::Choice(SCAN_GROUP)),
    ("tool_scan.results.verdict", Kind::Choice(SCAN_GROUP)),
    ("tool_scan.results.hidden", Kind::Choice(SCAN_GROUP)),
    ("agent.prevent_sleep", Kind::Bool),
    ("agent.remote_control", Kind::Bool),
    ("agent.browser_view", Kind::Bool),
    ("agent.project_maps", Kind::Bool),
    ("flows.enabled", Kind::Bool),
    ("schedules.enabled", Kind::Bool),
    ("gitlab.enabled", Kind::Bool),
    ("gitlab.url", Kind::Text),
    ("gitlab.trigger_users", Kind::List),
    ("gitlab.trusted_users", Kind::List),
    ("gitlab.bot_username", Kind::Text),
    ("gitlab.branch_prefix", Kind::Text),
    ("gitlab.extra_branch_prefixes", Kind::List),
    ("gitlab.poll_interval", Kind::Int),
    ("gitlab.mirror_retention_days", Kind::Int),
    ("gitlab.comment_visibility", Kind::Choice(&["internal", "public"])),
    ("gitlab.comment_prefix", Kind::Text),
    ("gitlab.comment_suffix", Kind::Text),
    ("gitlab.projects", Kind::List),
    ("gitlab.groups", Kind::List),
    ("gitlab.allow.review_mr", Kind::Bool),
    ("gitlab.allow.process_issue", Kind::Bool),
    ("gitlab.allow.comment", Kind::Bool),
    ("gitlab.allow.issue_update", Kind::Bool),
    ("gitlab.allow.clone", Kind::Bool),
    ("gitlab.allow.push", Kind::Bool),
    ("gitlab.allow.create_mr", Kind::Bool),
    ("gitlab.allow.approve", Kind::Bool),
    ("gitlab.allow.mr_update", Kind::Bool),
    ("gitlab.allow.claim", Kind::Bool),
    ("gitlab.allow.pipeline", Kind::Bool),
    ("gitlab.read.job_logs", Kind::Choice(&["off", "failed", "all"])),
    ("gitlab.read.exclude_jobs", Kind::List),
    ("gitlab.read.images", Kind::Choice(&["off", "trusted", "all"])),
    ("gitlab.allow.merge", Kind::Bool),
    ("gitlab.mr.label", Kind::Text),
    ("gitlab.mr.triggers", Kind::Subset(&["reviewer", "mention"])),
    ("gitlab.mr.allow_untrusted_creators", Kind::Bool),
    ("gitlab.mr.max_changed_files", Kind::Int),
    ("gitlab.mr.large_mr", Kind::Choice(&["skip", "ask", "review"])),
    ("gitlab.mr.max_related", Kind::Int),
    ("gitlab.mr.comment_draft", Kind::Bool),
    ("gitlab.mr.reviewed_note", Kind::Bool),
    ("gitlab.mr.comments", Kind::Choice(POLICY)),
    ("gitlab.mr.trigger_users", Kind::List),
    ("gitlab.mr.trusted_users", Kind::List),
    ("gitlab.issue.label", Kind::Text),
    ("gitlab.issue.triggers", Kind::Subset(&["assignee", "mention"])),
    ("gitlab.issue.allow_untrusted_creators", Kind::Bool),
    ("gitlab.issue.trigger_users", Kind::List),
    ("gitlab.issue.trusted_users", Kind::List),
    ("gitlab.issue.comments", Kind::Choice(POLICY)),
    ("gitlab.approval.push_ci", Kind::Choice(ASK_AUTO)),
    ("gitlab.approval.approve", Kind::Choice(ASK_AUTO)),
    ("gitlab.approval.clone", Kind::Choice(ASK_AUTO)),
    ("gitlab.approval.push", Kind::Choice(ASK_AUTO)),
    ("gitlab.approval.create_mr", Kind::Choice(ASK_AUTO)),
    ("gitlab.approval.comment", Kind::Choice(ASK_AUTO)),
    ("gitlab.approval.issue_update", Kind::Choice(ASK_AUTO)),
    ("gitlab.approval.mr_update", Kind::Choice(ASK_AUTO)),
    ("gitlab.approval.claim", Kind::Choice(ASK_AUTO)),
    ("gitlab.approval.pipeline", Kind::Choice(ASK_AUTO)),
    ("gitlab.approval.merge", Kind::Choice(ASK_AUTO)),
    ("gitlab.push_foreign", Kind::Choice(POLICY)),
    ("gitlab.push_key_shapes", Kind::Choice(&["block", "notify"])),
    ("gitlab.push_secrets", Kind::Choice(&["block", "ask", "notify"])),
    ("gitlab.static_scan", Kind::Bool),
    ("gitlab.push_ci_merge_base", Kind::List),
    ("gitlab.push_merge_own_only", Kind::List),
    ("gitlab.comment_filters.refs", Kind::Bool),
    ("gitlab.comment_filters.links", Kind::Bool),
    (
        "gitlab.comment_filters.mentions",
        Kind::Choice(&["trusted", "users", "any"]),
    ),
    ("gitlab.comment_filters.embeds", Kind::Bool),
    ("gitlab.force_push", Kind::Choice(POLICY)),
    ("gitlab.force_push_branches", Kind::List),
    ("gitlab.exclude.projects", Kind::List),
    ("gitlab.exclude.groups", Kind::List),
    ("gitlab.read_mr_out_of_scope", Kind::Choice(&["ask", "deny"])),
    ("gitlab.comment_any", Kind::Choice(POLICY)),
    ("gitlab.label_any", Kind::Choice(POLICY)),
    ("gitlab.repo_claude.keep", Kind::List),
    ("gitlab.state_labels", Kind::Bool),
    ("github.enabled", Kind::Bool),
    ("github.app_id", Kind::Int),
    ("github.repos", Kind::List),
    ("github.owners", Kind::List),
    ("github.exclude", Kind::List),
    ("github.public_repos", Kind::Choice(&["ask", "allow"])),
    ("github.branch_prefix", Kind::Text),
    ("github.extra_branch_prefixes", Kind::List),
    ("github.force_push", Kind::Choice(POLICY)),
    ("github.force_push_branches", Kind::List),
    ("github.push_foreign", Kind::Choice(POLICY)),
    ("github.push_key_shapes", Kind::Choice(&["block", "notify"])),
    ("github.push_secrets", Kind::Choice(&["block", "ask", "notify"])),
    ("github.static_scan", Kind::Bool),
    ("github.allow.clone", Kind::Bool),
    ("github.allow.push", Kind::Bool),
    ("github.allow.create_pr", Kind::Bool),
    ("github.approval.clone", Kind::Choice(ASK_AUTO)),
    ("github.approval.push", Kind::Choice(ASK_AUTO)),
    ("github.approval.push_ci", Kind::Choice(ASK_AUTO)),
    ("github.approval.create_pr", Kind::Choice(ASK_AUTO)),
    ("github.repo_claude.keep", Kind::List),
    ("db.enabled", Kind::Bool),
    ("db.create_databases", Kind::Bool),
    ("web.enabled", Kind::Bool),
    ("web.port", Kind::Int),
    ("web.dev_port", Kind::Int),
    ("web.hostname", Kind::Text),
    ("web.user", Kind::Text),
    ("web.idle_minutes", Kind::Int),
    ("web.max_hours", Kind::Int),
    ("web.chat_minutes", Kind::Int),
    ("web.background_minutes", Kind::Int),
    ("permissions.redefine", Kind::Choice(RULE_MODES)),
    ("permissions.package_source", Kind::Choice(RULE_MODES)),
    ("web.self_wakes", Kind::Int),
    ("web.watch_wakes_per_day", Kind::Int),
    (
        "web.watch_pipelines",
        Kind::Choice(&["off", "failed", "success", "all"]),
    ),
    ("web.chat_images", Kind::Bool),
    ("web.suggest_replies", Kind::Bool),
    ("web.reply", Kind::Bool),
    ("web.agent_reply", Kind::Bool),
    ("web.artifacts", Kind::Bool),
    ("web.artifact_comments", Kind::Bool),
    ("web.relay_words", Kind::Bool),
    ("web.step_reminder", Kind::Bool),
    ("web.search", Kind::Bool),
    ("web.new_chat_agent", Kind::Text),
    ("web.text_app", Kind::Choice(&TEXT_APPS)),
    ("lobby.enabled", Kind::Bool),
    ("lobby.mentions", Kind::Int),
];

/// `web.text_app`：用哪個 App 開文字檔。只能選這幾個：可以填任意的 App 時，選 Terminal 就會執行 Agent 寫的腳本
pub const TEXT_APPS: [&str; 5] = ["default", "zed", "vscode", "cursor", "sublime"];

fn bad(field: &'static str, reason: &'static str) -> Invalid {
    Invalid { field, reason }
}

/// 表內的設定鍵 (位元組完全相等，不做大小寫或空白的正規化)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct SettingKey(&'static str);

impl SettingKey {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        SETTINGS
            .iter()
            .find(|(k, _)| *k == s)
            .map(|(k, _)| Self(k))
            .ok_or(bad("key", "unknown setting"))
    }

    pub fn as_str(self) -> &'static str {
        self.0
    }

    pub fn kind(self) -> Kind {
        SETTINGS
            .iter()
            .find(|(k, _)| *k == self.0)
            .map_or(Kind::Text, |(_, kind)| *kind)
    }
}

impl<'de> Deserialize<'de> for SettingKey {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        SettingKey::parse(&String::deserialize(d)?).map_err(de::Error::custom)
    }
}

/// 設定值 (JSON 的型別即值的型別：`"1"` 與 `1` 不同)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SettingValue {
    Bool(bool),
    Int(u64),
    Text(String),
    List(Vec<String>),
}

fn check_item(s: &str) -> Result<(), Invalid> {
    let n = s.chars().count();
    if n == 0 || n > MAX_TEXT || s.chars().any(|c| c == ',' || c.is_whitespace()) {
        return Err(bad(
            "value",
            "list items must be 1-255 characters without ',' or spaces",
        ));
    }
    check_text("value", s, false)
}

impl SettingValue {
    /// 值符合鍵的型別
    pub fn check(&self, kind: Kind) -> Result<(), Invalid> {
        match (kind, self) {
            (Kind::Bool, SettingValue::Bool(_)) => Ok(()),
            (Kind::Int, SettingValue::Int(n)) if *n <= MAX_INT => Ok(()),
            (Kind::Int, SettingValue::Int(_)) => Err(bad("value", "number is too large")),
            (Kind::Text, SettingValue::Text(s)) => {
                if s.chars().count() > MAX_TEXT {
                    return Err(bad("value", "must be at most 255 characters"));
                }
                check_text("value", s, false)
            }
            (Kind::Choice(opts), SettingValue::Text(s)) if opts.contains(&s.as_str()) => Ok(()),
            (Kind::Choice(_), SettingValue::Text(_)) => Err(bad("value", "not one of the options")),
            (Kind::List, SettingValue::List(items)) => {
                if items.len() > MAX_ITEMS {
                    return Err(bad("value", "too many items"));
                }
                items.iter().try_for_each(|i| check_item(i))
            }
            (Kind::Subset(opts), SettingValue::List(items)) => {
                for (i, item) in items.iter().enumerate() {
                    if !opts.contains(&item.as_str()) {
                        return Err(bad("value", "not one of the options"));
                    }
                    if items[..i].contains(item) {
                        return Err(bad("value", "duplicate item"));
                    }
                }
                Ok(())
            }
            _ => Err(bad("value", "wrong type for this setting")),
        }
    }
}

/// 一個鍵的變更：`value` 為 `null` 時恢復預設值。只接受物件 `{"key","value"}` (兩個欄位都必填)。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    pub key: SettingKey,
    pub value: Option<SettingValue>,
}

impl Change {
    pub fn new(key: SettingKey, value: Option<SettingValue>) -> Result<Self, Invalid> {
        if let Some(v) = &value {
            v.check(key.kind())?;
        }
        Ok(Self { key, value })
    }
}

impl<'de> Deserialize<'de> for Change {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Change;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object with key and value")
            }
            // 只實作 visit_map：陣列 (`["k", 1]`) 不會被當成 struct 依序填入
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Change, A::Error> {
                let mut key: Option<SettingKey> = None;
                let mut value: Option<Option<SettingValue>> = None;
                while let Some(name) = m.next_key::<String>()? {
                    match name.as_str() {
                        "key" if key.is_none() => key = Some(m.next_value()?),
                        "value" if value.is_none() => value = Some(m.next_value()?),
                        "key" | "value" => return Err(de::Error::custom("duplicate field")),
                        _ => return Err(de::Error::custom("unknown field")),
                    }
                }
                let (Some(key), Some(value)) = (key, value) else {
                    return Err(de::Error::custom("key and value are required"));
                };
                Change::new(key, value).map_err(de::Error::custom)
            }
        }
        d.deserialize_map(V)
    }
}

/// `config.set`：1..=[`MAX_CHANGES`] 個，鍵不可重複
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigSet {
    pub changes: Vec<Change>,
}

impl ConfigSet {
    pub fn new(changes: Vec<Change>) -> Result<Self, Invalid> {
        if changes.is_empty() || changes.len() > MAX_CHANGES {
            return Err(bad("changes", "must have 1-64 changes"));
        }
        if changes
            .iter()
            .enumerate()
            .any(|(i, c)| changes[..i].iter().any(|p| p.key == c.key))
        {
            return Err(bad("key", "each setting may appear only once"));
        }
        Ok(Self { changes })
    }
}

impl<'de> Deserialize<'de> for ConfigSet {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            changes: Vec<Change>,
        }
        ConfigSet::new(Raw::deserialize(d)?.changes).map_err(de::Error::custom)
    }
}

/// `config.cancel`：取消某個鍵的提案
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigCancel {
    pub key: SettingKey,
}

/// 網頁可寫入的 Secret (`db-*`、`web-password` 不在其中)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SecretName {
    AnthropicApiKey,
    ClaudeOauthToken,
    GitlabBotToken,
    GithubAppKey,
}

impl SecretName {
    pub const ALL: [SecretName; 4] = [
        SecretName::AnthropicApiKey,
        SecretName::ClaudeOauthToken,
        SecretName::GitlabBotToken,
        SecretName::GithubAppKey,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            SecretName::AnthropicApiKey => "anthropic-api-key",
            SecretName::ClaudeOauthToken => "claude-oauth-token",
            SecretName::GitlabBotToken => "gitlab-bot-token",
            SecretName::GithubAppKey => "github-app-key",
        }
    }
}

/// Secret 的值：1..=4095 個可見 ASCII 字元 (同 `uran secret set`，但不去掉頭尾空白：有空白就拒絕)。
/// Debug 不顯示內容；錯誤訊息不含值。
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct SecretValue(String);

impl SecretValue {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        if s.is_empty() || s.len() > 4095 || !s.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(bad("value", "must be 1-4095 visible ASCII characters without spaces"));
        }
        Ok(Self(s.to_string()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretValue(..)")
    }
}

impl<'de> Deserialize<'de> for SecretValue {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // serde 的錯誤訊息不含輸入值
        SecretValue::parse(&String::deserialize(d)?).map_err(de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretSet {
    pub name: SecretName,
    pub value: SecretValue,
}

/// `secrets.copy`：把這台已存的值送到設定跟著這台的主機。沒有值的欄位，也不回傳值
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretCopy {
    pub name: SecretName,
    pub host: crate::agents::Name,
}

/// 自動清理的一項
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupItem {
    PackageCache,
    BuildCache,
    Tmp,
    Trim,
}

impl CleanupItem {
    pub fn as_str(self) -> &'static str {
        match self {
            CleanupItem::PackageCache => "package_cache",
            CleanupItem::BuildCache => "build_cache",
            CleanupItem::Tmp => "tmp",
            CleanupItem::Trim => "trim",
        }
    }
}

/// `cleanup.run`：立即清理一項
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CleanupRun {
    pub item: CleanupItem,
}

/// `cleanup.status` 的一項
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CleanupView {
    pub item: CleanupItem,
    /// 這台電腦有沒有這一項 (套件快取不在虛擬機、不是 Podman machine 時沒有)
    pub usable: bool,
    pub running: bool,
    pub last_ms: Option<i64>,
    /// 上次釋放多少 bytes；引擎沒有回報時為 `None`
    pub freed: Option<u64>,
    /// 上次沒有超過設定的大小而沒清時，當時的大小
    pub left: Option<u64>,
    /// 沒有開啟時為 `None`
    pub next_ms: Option<i64>,
    /// 到時間了但現在不能清的原因
    pub waiting: Option<String>,
    pub problem: Option<String>,
}

/// `migrations.apply`：等待確認的遷移的名稱 (core 只套用名稱相符的那一個)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MigrationApply {
    #[serde(deserialize_with = "migration_name")]
    pub name: String,
}

fn migration_name<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    let ok = (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if ok {
        Ok(s)
    } else {
        Err(de::Error::custom("invalid migration name"))
    }
}

// ---- 結果 ----

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigEntry {
    pub key: String,
    /// 目前值；未設定 (例如沿用全域名單的 `gitlab.mr.trigger_users`) 為 `null`
    pub value: Option<SettingValue>,
    /// 網頁可以改 (直接改或待確認)
    pub writable: bool,
    /// 有未過期、未作廢的提案
    pub pending: bool,
    /// 提案的值 (`uran config set` 的原始值，遮蔽秘密)；沒有提案或提案為恢復預設時為 `None`
    #[serde(default)]
    pub proposed: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigView {
    pub entries: Vec<ConfigEntry>,
}

/// `config.check`：儲存前的檢查 (不寫入)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigCheck {
    /// 儲存後會停止處理 GitLab 任務 (OAuth 多人)，現在沒有
    pub would_block: bool,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigSaved {
    /// 直接寫入的鍵數
    pub saved: u32,
    /// 存成提案的鍵數
    pub proposed: u32,
}

/// 等待確認的設定遷移 (`reason` 由 core 產生，經遮蔽與隱藏字元處理)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MigrationView {
    pub id: u64,
    pub name: String,
    pub reason: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(json: &str) -> Result<ConfigSet, serde_json::Error> {
        serde_json::from_str(json)
    }

    #[test]
    fn keys_match_exactly() {
        assert_eq!(SettingKey::parse("gitlab.url").unwrap().as_str(), "gitlab.url");
        for bad in [
            "gitlab.URL",
            "GITLAB.url",
            " gitlab.url",
            "gitlab.url ",
            "gitlab..url",
            "gitlab.url.",
            ".gitlab.url",
            "gitlab .url",
            "gitlab.ｕrl",
            "gitlab.url\u{200b}",
            "gitlab.since",
            "gitlab.token",
            "network",
            "secret",
            "",
        ] {
            assert!(SettingKey::parse(bad).is_err(), "{bad:?}");
        }
        // 表內的鍵不重複
        for (i, (k, _)) in SETTINGS.iter().enumerate() {
            assert!(!SETTINGS[..i].iter().any(|(p, _)| p == k), "{k}");
        }
    }

    #[test]
    fn values_follow_the_kind() {
        let ok = [
            r#"{"changes":[{"key":"agent.telemetry","value":true}]}"#,
            r#"{"changes":[{"key":"gitlab.poll_interval","value":3}]}"#,
            r#"{"changes":[{"key":"agent.memory","value":"16g"}]}"#,
            r#"{"changes":[{"key":"gitlab.mr.label","value":""}]}"#,
            r#"{"changes":[{"key":"engine","value":"docker"}]}"#,
            r#"{"changes":[{"key":"gitlab.trusted_users","value":["alice","bob"]}]}"#,
            r#"{"changes":[{"key":"gitlab.trusted_users","value":[]}]}"#,
            r#"{"changes":[{"key":"gitlab.trigger_users","value":["alice"]}]}"#,
            r#"{"changes":[{"key":"gitlab.mr.trigger_users","value":[]}]}"#,
            r#"{"changes":[{"key":"gitlab.issue.trigger_users","value":null}]}"#,
            r#"{"changes":[{"key":"agent.memory","value":null}]}"#,
            r#"{"changes":[{"key":"workspace","value":"/Volumes/Work/中文"}]}"#,
            r#"{"changes":[{"key":"agent.lsp","value":["typescript","python","csharp"]}]}"#,
            r#"{"changes":[{"key":"agent.lsp","value":["csharp"]}]}"#,
            r#"{"changes":[{"key":"agent.lsp","value":[]}]}"#,
        ];
        for j in ok {
            set(j).unwrap_or_else(|e| panic!("{j}: {e}"));
        }
        let bad = [
            // 型別混淆
            r#"{"changes":[{"key":"agent.telemetry","value":"true"}]}"#,
            r#"{"changes":[{"key":"agent.telemetry","value":1}]}"#,
            r#"{"changes":[{"key":"gitlab.poll_interval","value":"3"}]}"#,
            r#"{"changes":[{"key":"gitlab.poll_interval","value":3.0}]}"#,
            r#"{"changes":[{"key":"gitlab.poll_interval","value":-1}]}"#,
            r#"{"changes":[{"key":"gitlab.poll_interval","value":1000000001}]}"#,
            r#"{"changes":[{"key":"auto.duration_minutes","value":3}]}"#,
            r#"{"changes":[{"key":"gitlab.approval.push","value":"allow"}]}"#,
            r#"{"changes":[{"key":"gitlab.push_foreign","value":"auto"}]}"#,
            r#"{"changes":[{"key":"agent.memory","value":16}]}"#,
            r#"{"changes":[{"key":"agent.memory","value":["16g"]}]}"#,
            r#"{"changes":[{"key":"agent.memory","value":{"a":1}}]}"#,
            r#"{"changes":[{"key":"gitlab.trusted_users","value":"alice,bob"}]}"#,
            // 選項
            r#"{"changes":[{"key":"engine","value":"Docker"}]}"#,
            r#"{"changes":[{"key":"engine","value":"nerdctl"}]}"#,
            r#"{"changes":[{"key":"engine","value":"docker "}]}"#,
            // 子集合：大小寫、空白、重複、不在選項、型別、跳脫與 NUL
            r#"{"changes":[{"key":"agent.lsp","value":["CSharp"]}]}"#,
            r#"{"changes":[{"key":"agent.lsp","value":["csharp "]}]}"#,
            r#"{"changes":[{"key":"agent.lsp","value":["python","python"]}]}"#,
            r#"{"changes":[{"key":"agent.lsp","value":["rust"]}]}"#,
            r#"{"changes":[{"key":"agent.lsp","value":["c#"]}]}"#,
            r#"{"changes":[{"key":"agent.lsp","value":["\u0063sharp","csharp"]}]}"#,
            r#"{"changes":[{"key":"agent.lsp","value":["csharp\u0000"]}]}"#,
            r#"{"changes":[{"key":"agent.lsp","value":"csharp"}]}"#,
            r#"{"changes":[{"key":"agent.lsp","value":"typescript,python"}]}"#,
            r#"{"changes":[{"key":"agent.lsp","value":true}]}"#,
            r#"{"changes":[{"key":"agent.lsp","value":[1]}]}"#,
            // 文字與清單的字元
            r#"{"changes":[{"key":"agent.git_user_name","value":"a\nb"}]}"#,
            r#"{"changes":[{"key":"agent.git_user_name","value":"a\u202eb"}]}"#,
            r#"{"changes":[{"key":"agent.git_user_name","value":"a\u200bb"}]}"#,
            r#"{"changes":[{"key":"gitlab.trusted_users","value":["a,b"]}]}"#,
            r#"{"changes":[{"key":"gitlab.trusted_users","value":["a b"]}]}"#,
            r#"{"changes":[{"key":"gitlab.trusted_users","value":[""]}]}"#,
            r#"{"changes":[{"key":"gitlab.trusted_users","value":[1]}]}"#,
            r#"{"changes":[{"key":"gitlab.trigger_users","value":"alice"}]}"#,
            r#"{"changes":[{"key":"gitlab.trigger_users","value":["a,b"]}]}"#,
            r#"{"changes":[{"key":"gitlab.mr.trigger_users","value":["a\u200bb"]}]}"#,
            r#"{"changes":[{"key":"gitlab.issue.trigger_users","value":[""]}]}"#,
            r#"{"changes":[{"key":"gitlab.triggers","value":["alice"]}]}"#,
            r#"{"changes":[{"key":"gitlab.Trigger_users","value":["alice"]}]}"#,
            // 結構
            r#"{"changes":[{"key":"agent.memory"}]}"#,
            r#"{"changes":[{"value":"8g"}]}"#,
            r#"{"changes":[{"key":"agent.memory","value":"8g","x":1}]}"#,
            r#"{"changes":[{"key":"agent.memory","key":"agent.cpus","value":"8g"}]}"#,
            r#"{"changes":[{"key":"agent.memory","value":"8g","value":"4g"}]}"#,
            r#"{"changes":[["agent.memory","8g"]]}"#,
            r#"{"changes":[]}"#,
            r#"{"changes":[{"key":"agent.memory","value":"8g"},{"key":"agent.memory","value":"4g"}]}"#,
            r#"{"changes":[{"key":"agent.memory","value":"8g"}],"x":1}"#,
            r#"{"changes":{"key":"agent.memory","value":"8g"}}"#,
            // 鍵名變形
            r#"{"changes":[{"key":"gitlab.URL","value":"https://a.example"}]}"#,
            r#"{"changes":[{"key":"Agent.memory","value":"8g"}]}"#,
        ];
        for j in bad {
            assert!(set(j).is_err(), "{j}");
        }
        let long = format!(
            r#"{{"changes":[{{"key":"agent.memory","value":"{}"}}]}}"#,
            "a".repeat(256)
        );
        assert!(set(&long).is_err());
        let items: Vec<String> = (0..101).map(|i| format!("u{i}")).collect();
        let many = serde_json::json!({"changes":[{"key":"gitlab.groups","value":items}]}).to_string();
        assert!(set(&many).is_err());
        let changes: Vec<_> = SETTINGS
            .iter()
            .take(MAX_CHANGES)
            .map(|(k, _)| serde_json::json!({"key": k, "value": null}))
            .collect();
        assert!(set(&serde_json::json!({ "changes": changes }).to_string()).is_ok());
    }

    #[test]
    fn migration_names_are_plain() {
        let a: MigrationApply = serde_json::from_str(r#"{"name":"web_hostname"}"#).unwrap();
        assert_eq!(a.name, "web_hostname");
        for bad in [
            r#"{"name":""}"#,
            r#"{"name":"Web"}"#,
            r#"{"name":"../x"}"#,
            r#"{"name":"a b"}"#,
            r#"{"name":1}"#,
            r#"{"name":"a","id":1}"#,
        ] {
            assert!(serde_json::from_str::<MigrationApply>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn secrets_are_named_and_never_echoed() {
        let s: SecretSet = serde_json::from_str(r#"{"name":"claude-oauth-token","value":"sk-abc"}"#).unwrap();
        assert_eq!((s.name.as_str(), s.value.expose()), ("claude-oauth-token", "sk-abc"));
        assert!(!format!("{s:?}").contains("sk-abc"));
        for name in [
            "db-password",
            "db-agent-password",
            "db-replica-password",
            "web-password",
            "github",
            "GitLab-Bot-Token",
            "gitlab-bot-token ",
            "unknown",
        ] {
            let j = serde_json::json!({"name": name, "value": "x"}).to_string();
            assert!(serde_json::from_str::<SecretSet>(&j).is_err(), "{name}");
        }
        for value in [
            "",
            " sk-secret",
            "sk-secret ",
            "sk secret",
            "sk\nsecret",
            "é-secret",
            &"a".repeat(4096),
        ] {
            let j = serde_json::json!({"name": "claude-oauth-token", "value": value}).to_string();
            let e = serde_json::from_str::<SecretSet>(&j).unwrap_err().to_string();
            assert!(value.len() < 3 || !e.contains(value.trim()), "{e}");
        }
        assert!(SecretValue::parse(&"a".repeat(4095)).is_ok());
        for n in SecretName::ALL {
            let j = serde_json::to_string(&n).unwrap();
            assert_eq!(j, format!("\"{}\"", n.as_str()));
        }
    }
}

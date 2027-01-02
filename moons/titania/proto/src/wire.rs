//! 控制通道 (core ⇄ titania) 的訊息：一行一個 JSON。
//!
//! | 方向 | 內容 |
//! |---|---|
//! | core → titania (第一行) | [`Init`] |
//! | titania → core | `{"id":N,"op":"<op>","actor":"<帳號>","args":{…}}`，在加入的主機執行時另有 `"host":"<名稱>"` ([`Request`]) |
//! | core → titania | `{"id":N,"ok":true,"result":…}` 或 `{"id":N,"ok":false,"error":"…"}` ([`Reply`]) |
//!
//! core 只接受 [`Op`] 列出的 op；每個 op 的參數都是 `deny_unknown_fields` 的型別。

use std::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;

use crate::admin::{
    DashboardArgs, Days, HostQuery, LearnApply, LearnStart, LogQuery, RecordQuery, RestartAct, SessionLogout,
    WebSuppressed, WebView,
};
use crate::agents::{
    AgentFile, AgentSave, ByName, ClaudeAdd, ClaudeAddConfirm, ClaudeRemove, ClaudeSet, ComponentVersions,
    DbForwardStart, EnvClaudeEdit, EnvClaudeReview, EnvClaudeSet, EnvComponentsSet, EnvironmentSave, ForwardStart,
    ForwardStop, HostEgressSet, HostPort, MarketAdd, MarketName, Name, RemoteChatRead, Rename, ServerStop, TaskAnswer,
    TaskDispatch, TaskMr, TaskTransfer,
};
use crate::chats::{
    BrowserRead, ChatById, ChatDiff, ChatEvents, ChatFile, ChatFileOpen, ChatFileRead, ChatFiles, ChatImageRead,
    ChatModel, ChatPermit, ChatRename, ChatSend, ChatStart, ChatUnsend,
};
use crate::domain::Ecosystem;
use crate::settings::{ConfigCancel, ConfigSet, SecretSet};
use crate::text::{Invalid, TaskBody, TaskTitle, Username, check_text};

/// 每行上限
pub const MAX_LINE: usize = 1024 * 1024;
/// core 同時處理的請求上限：core 超過時拒絕，titania 依此排隊 (送出、還沒收到回覆的不超過這個數)
pub const MAX_INFLIGHT: usize = 8;
/// 最多加入幾台主機 (`hosts.<名稱>`)。每台有自己的 [`MAX_INFLIGHT`]，一台慢不會占用其他台的名額
pub const MAX_HOSTS: usize = 16;
/// JavaScript 能精確表示的最大整數 (前端以 number 處理 ID)
pub const MAX_ID: u64 = (1 << 53) - 1;

/// 登入 session 的閒置上限 (分鐘) 與登入後的有效時間 (小時) 的範圍 (`web.idle_minutes`、`web.max_hours`)
pub const IDLE_MINUTES: std::ops::RangeInclusive<u32> = 5..=480;
pub const MAX_HOURS: std::ops::RangeInclusive<u32> = 1..=72;

fn default_idle_minutes() -> u32 {
    30
}

fn default_max_hours() -> u32 {
    12
}

/// core 在控制通道的第一行送出：登入資料與 TLS。只在 titania 記憶體中。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Init {
    pub user: Username,
    /// argon2id 的 PHC 字串
    pub password_hash: String,
    pub cert_pem: String,
    pub key_pem: String,
    /// [`ARTIFACT_HOST`](crate::artifacts::ARTIFACT_HOST) 的憑證與私鑰 (本機 CA)
    pub artifact_cert_pem: String,
    pub artifact_key_pem: String,
    pub port: u16,
    /// Host 與 Origin 比對的網域 (`web.hostname`)；仍只監聽 loopback
    #[serde(default = "default_hostname")]
    pub hostname: crate::WebHost,
    /// 範圍見 [`IDLE_MINUTES`]、[`MAX_HOURS`] (titania 再檢查一次)
    #[serde(default = "default_idle_minutes")]
    pub idle_minutes: u32,
    #[serde(default = "default_max_hours")]
    pub max_hours: u32,
}

impl fmt::Debug for Init {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Init")
            .field("user", &self.user)
            .field("port", &self.port)
            .field("hostname", &self.hostname)
            .finish_non_exhaustive()
    }
}

/// `web.hostname` 的預設值
pub const DEFAULT_HOSTNAME: &str = "uran.localhost";

fn default_hostname() -> crate::WebHost {
    crate::WebHost::parse(DEFAULT_HOSTNAME).expect("valid default")
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InitLine {
    pub init: Init,
}

/// 正整數 ID (1..=2^53-1)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Id(u64);

impl Id {
    pub fn new(v: u64) -> Result<Self, Invalid> {
        if (1..=MAX_ID).contains(&v) {
            Ok(Self(v))
        } else {
            Err(Invalid {
                field: "id",
                reason: "must be a positive integer",
            })
        }
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

impl<'de> Deserialize<'de> for Id {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Id::new(u64::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuditSource {
    /// 主機端操作 (`state/audit/`)
    Host,
    /// Task List 的狀態轉換
    Tasks,
}

/// 稽核查詢的關鍵字：0 到 100 個字元，規則同任務標題 (可為空)
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Query(String);

impl Query {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        if s.chars().count() > 100 {
            return Err(Invalid {
                field: "q",
                reason: "must be at most 100 characters",
            });
        }
        check_text("q", s, false)?;
        Ok(Self(s.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for Query {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Query::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

pub(crate) fn bounded<'de, D: Deserializer<'de>, const LO: u16, const HI: u16>(d: D) -> Result<u16, D::Error> {
    let v = u16::deserialize(d)?;
    if (LO..=HI).contains(&v) {
        Ok(v)
    } else {
        Err(serde::de::Error::custom("out of range"))
    }
}

/// 同 [`bounded`]，可為 null
pub(crate) fn bounded_opt<'de, D: Deserializer<'de>, const LO: u16, const HI: u16>(
    d: D,
) -> Result<Option<u16>, D::Error> {
    match Option::<u16>::deserialize(d)? {
        Some(v) if !(LO..=HI).contains(&v) => Err(serde::de::Error::custom("out of range")),
        v => Ok(v),
    }
}

/// 稽核查詢的每頁筆數 (前端的選項)
pub const AUDIT_PAGE_SIZES: [u16; 3] = [20, 50, 100];

pub(crate) fn page_size<'de, D: Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    let v = u16::deserialize(d)?;
    if AUDIT_PAGE_SIZES.contains(&v) {
        Ok(v)
    } else {
        Err(serde::de::Error::custom("must be 20, 50 or 100"))
    }
}

/// 網域、套件名稱：這裡只限制長度與字元集，完整規則 (`parse_web_domain`、`parse_package`) 由使用端套用。
/// 上限 254：清單上含子網域的項目是 `.` 加上最長 253 的網域
pub(crate) fn short_ascii<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if s.is_empty() || s.len() > 254 || !s.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(serde::de::Error::custom("invalid name"));
    }
    Ok(s)
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Empty {}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ListArgs {
    pub all: bool,
}

/// `tasks.list`：最新的 200 筆 (沒有關鍵字時 core 以 SQL 限制筆數；有關鍵字時在 core 篩選後取 200 筆)
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TaskListArgs {
    pub all: bool,
    /// 標題含有的文字：core 去掉前後空白後，不分大小寫比對遮蔽後的標題；空字串為不篩選
    pub q: Query,
    /// 處理它或指派給它的 Agent；空字串為不篩選
    pub agent: crate::admin::AgentFilter,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AddTask {
    pub title: TaskTitle,
    pub body: TaskBody,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ById {
    pub id: Id,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Decide {
    pub id: Id,
    pub approve: bool,
    /// 回覆的核准 (`propose_reply`)：使用者編輯後的內容；省略時發出 agent 提出的原文。只能與 `approve: true` 一起
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<crate::review::ReplyText>,
    /// 編輯後的內容含 key 形狀時的確認 ([`crate::review::KeyWarning`] 的 `confirm`)；只能與 `text` 一起
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<crate::agents::Sha256Hex>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AuditQuery {
    pub source: AuditSource,
    #[serde(deserialize_with = "bounded::<_, 1, 90>")]
    pub days: u16,
    pub q: Query,
    #[serde(deserialize_with = "bounded::<_, 1, 1000>")]
    pub page: u16,
    /// 每頁筆數：只接受 [`AUDIT_PAGE_SIZES`]
    #[serde(deserialize_with = "page_size")]
    pub size: u16,
    /// 排除查看類事件 (`web_view`、`web_view_suppressed`)，在篩選與分頁之前。只有總覽使用；省略為 `false`
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exclude_views: bool,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NetworkAllow {
    #[serde(deserialize_with = "short_ascii")]
    pub domain: String,
    pub include_subdomains: bool,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NetworkRemove {
    /// 清單上的原樣 (含子網域時以 `.` 開頭)
    #[serde(deserialize_with = "short_ascii")]
    pub domain: String,
}

/// `network.remove` 的結果
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct NetworkRemoved {
    /// 仍允許這個網域的萬用項目 (例：移除 `api.example.com` 後的 `.example.com`) 、SSH 金鑰 (`ssh.<名稱>`)
    /// 或 MCP Server (`mcp.<Environment>.<名稱>`)；沒有時省略
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub covered_by: Option<String>,
}

/// 批次操作的清單：1..=`max` 筆、不重複，每筆都通過 `check`
pub(crate) fn batch<E: serde::de::Error>(
    list: Vec<String>,
    max: usize,
    check: impl Fn(&str) -> bool,
) -> Result<Vec<String>, E> {
    if list.is_empty() || list.len() > max {
        return Err(E::custom("the list is empty or too long"));
    }
    if list.iter().any(|v| !check(v)) {
        return Err(E::custom("invalid name"));
    }
    if list.iter().enumerate().any(|(i, v)| list[..i].contains(v)) {
        return Err(E::custom("duplicate item"));
    }
    Ok(list)
}

fn domains<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    batch(Vec::deserialize(d)?, BATCH_MAX, |s| {
        !s.is_empty() && s.len() <= 254 && s.bytes().all(|b| b.is_ascii_graphic())
    })
}

/// `network.pause`：暫停 (`paused: true`) 或恢復白名單上的網域。有一個不能改就整批不改
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NetworkPause {
    /// 清單上的原樣 (含子網域時以 `.` 開頭)；1..=[`BATCH_MAX`] 筆、不重複
    #[serde(deserialize_with = "domains")]
    pub domains: Vec<String>,
    pub paused: bool,
}

/// `network.pause` 的結果
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NetworkPaused {
    /// 暫停後 Agent 仍連得到的
    pub still: Vec<StillAllowed>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StillAllowed {
    pub domain: String,
    /// 同 [`NetworkRemoved::covered_by`]
    pub covered_by: String,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub ecosystem: Ecosystem,
    #[serde(deserialize_with = "short_ascii")]
    pub name: String,
}

/// `packages.info`：審查套件時顯示的資料。內容由套件作者自己填，只當參考
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PackageInfo {
    /// 看的是哪個版本 (最新的正式版)
    pub version: Option<String>,
    /// registry 上找不到
    pub missing: bool,
    pub license: Option<String>,
    /// `ok`、`weak`、`gpl`、`agpl`、`unknown`
    pub license_class: String,
    pub downloads: Option<u64>,
    /// `downloads` 是最近一個月的；否則是全部的
    pub downloads_monthly: bool,
    pub stars: Option<u64>,
    /// `github.com/<owner>/<repo>` 等 (core 檢查過形狀)
    pub repo: Option<String>,
    /// 有證據證明套件由這個 repo 建置
    pub repo_verified: bool,
    /// 第一個版本是幾天前發佈的
    pub first_days: Option<u64>,
    pub version_days: Option<u64>,
    /// 發佈不到 `sca.min_age_days`
    pub fresh: bool,
    pub scripts: Vec<String>,
    /// 惡意套件的公告編號
    pub malware: Option<String>,
    pub vulns: u64,
    /// 有部分沒查到的原因
    pub unchecked: Option<String>,
}

/// 網域、套件的批次操作一次最多幾筆
pub const BATCH_MAX: usize = 500;

/// `packages.remove`：一次移除的套件 (WebUI 的批次移除只重建一次 portia)。1..=[`BATCH_MAX`] 筆、不重複；
/// 名稱照 [`crate::domain::parse_package`] 檢查 (含 `*` 的也能移除)
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PackagesRemove {
    #[serde(deserialize_with = "packages")]
    pub packages: Vec<Package>,
}

/// `packages.pause`：暫停或恢復白名單上的套件。清單同 [`PackagesRemove`]，有一個不能改就整批不改
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PackagesPause {
    #[serde(deserialize_with = "packages")]
    pub packages: Vec<Package>,
    pub paused: bool,
}

fn packages<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Package>, D::Error> {
    let list = Vec::<Package>::deserialize(d)?;
    if list.is_empty() || list.len() > BATCH_MAX {
        return Err(serde::de::Error::custom("packages must have 1 to 500 items"));
    }
    for (i, p) in list.iter().enumerate() {
        if crate::domain::parse_package(p.ecosystem, &p.name).is_err() {
            return Err(serde::de::Error::custom("invalid package name"));
        }
        if list[..i].contains(p) {
            return Err(serde::de::Error::custom("duplicate package"));
        }
    }
    Ok(list)
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CspReport {
    /// 被違反的指令 (例如 `script-src-elem`)
    #[serde(deserialize_with = "short_ascii")]
    pub directive: String,
}

/// 登入失敗 (titania 驗證失敗後通知 core 寫稽核)：輸入的帳號 (已通過帳號規則) 與連續失敗次數
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LoginFailed {
    pub user: Username,
    #[serde(deserialize_with = "bounded::<_, 1, 10000>")]
    pub failures: u16,
}

/// core 接受的 op (白名單)。
#[derive(Debug, PartialEq, Eq)]
pub enum Op {
    Status(Empty),
    AgentsList(Empty),
    /// 加入的主機與連線狀態 (`docs/hosts.md`)
    HostsList(Empty),
    HostsPort(HostPort),
    /// Agent 分享給其他主機的 server (`docs/hosts.md`「連 server」)
    HostsServers(Empty),
    HostsServerStop(ServerStop),
    /// 對外網路經這台的主機另外能連的 (`docs/hosts.md`「對外網路」)
    HostsEgress(HostEgressSet),
    /// 移除這台在跟著的設定之外另外允許的一項 (`docs/hosts.md`「設定跟著」)
    FollowDrop(FollowExtra),
    TasksList(TaskListArgs),
    TasksAdd(AddTask),
    TasksCancel(ById),
    TasksRequeue(ById),
    /// 重新開啟結束的任務 (`done`、`failed`、`cancelled`)
    TasksReopen(ById),
    ApprovalsList(ListArgs),
    /// 最近的通知 (權限模式 notify、主對話的核准、暫時允許)
    NoticesList(Empty),
    ApprovalsDecide(Decide),
    AuditQuery(AuditQuery),
    NetworkList(Empty),
    NetworkAllow(NetworkAllow),
    NetworkRemove(NetworkRemove),
    NetworkPause(NetworkPause),
    PackagesList(Empty),
    PackagesAllow(Package),
    /// 一次移除多個 (只重建一次 portia；有一筆不在清單就整批拒絕)
    PackagesRemove(PackagesRemove),
    PackagesPause(PackagesPause),
    PackagesInfo(Package),
    SecretsStatus(Empty),
    /// 只能在終端機改的設定要顯示的值：主機連線、WebUI 的憑證、資料目錄 ([`AccessView`])
    AccessGet(Empty),
    /// 版本：uran 與 agent image 內的 Claude Code，agent image 的建置時間
    Version(Empty),
    /// 設定頁：所有鍵的目前值、是否可改、是否有提案 (不含 Secret)
    ConfigGet(Empty),
    /// 直接改的鍵寫入、待確認的鍵存成提案 (級別由 core 決定)；沒有套用提案的 op
    ConfigSet(ConfigSet),
    /// 儲存前的檢查 (不寫入；條款風險的警告)
    ConfigCheck(ConfigSet),
    /// 條款風險的狀態 (警告 A、C、D)
    TermsGet(Empty),
    ConfigCancel(ConfigCancel),
    /// 寫入 4 個 Secret 之一 (不能讀出、不能刪除)
    SecretsSet(SecretSet),
    /// 把這台已存的值送到加入的主機；值不經過 WebUI
    SecretsCopy(crate::settings::SecretCopy),
    CspReport(CspReport),
    LoginFailed(LoginFailed),
    /// 系統頁：每個 uran 容器的資源用量
    SystemStats(Empty),
    /// 每個 agent 的 CPU、RAM 與程序 (agent 容器內的 `/proc`)
    AgentsUsage(Empty),
    /// 任務的事件時間軸與 GitLab 連結
    TasksDetail(ById),
    /// 執行中與最近的任務回合、等待中的任務、完成序列 (總覽的看板)
    AutoStatus(Empty),
    /// Agent 的設定 (Environment、CLAUDE.md、Tool 權限)
    AgentsGet(ByName),
    AgentsRemoteChat(RemoteChatRead),
    AgentsSave(AgentSave),
    AgentsFile(AgentFile),
    /// Environment (網域與套件白名單、生命週期、CLAUDE.md)
    EnvironmentsList(Empty),
    EnvironmentsSave(EnvironmentSave),
    EnvironmentsDelete(ByName),
    AgentsDelete(ByName),
    /// 移除一則核准的檢討
    AgentsLessonRemove(crate::agents::LessonRemove),
    AgentsMemories(crate::memory::MemoryList),
    AgentsMemory(crate::memory::MemoryGet),
    AgentsMemorySave(crate::memory::MemorySave),
    AgentsMemoryDelete(crate::memory::MemoryDelete),
    /// 請 Agent 整理記憶之前先備份
    AgentsMemoryBackup(ByName),
    EnvironmentsRename(Rename),
    AgentsRename(Rename),
    /// 把 MR 指定給 Agent (amend 任務)、把 claim 中的任務轉給另一個 Agent
    TasksMr(TaskMr),
    /// 一次把多個 MR、Issue 分派給一個 Agent
    TasksDispatch(TaskDispatch),
    TasksTransfer(TaskTransfer),
    /// 回答 agent 的提問 (`ask_human`)
    TasksAnswer(TaskAnswer),
    /// GitLab 專案的 bare mirror (唯讀)
    MirrorsList(Empty),
    /// 使用者層級的 CLAUDE.md 與 settings.json (`~/.uran/claude/`)
    ClaudeGet(Empty),
    ClaudeSet(ClaudeSet),
    /// 從 GitHub 或範圍內的 GitLab 取得 skill、plugin 等並預覽 (放寬：加入 agent 讀得到的內容)
    ClaudeAdd(ClaudeAdd),
    ClaudeAddConfirm(ClaudeAddConfirm),
    ClaudeRemove(ClaudeRemove),
    ClaudeUpdate(ClaudeRemove),
    MarketAdd(MarketAdd),
    MarketRemove(MarketName),
    MarketBrowse(MarketName),
    /// SSH 登入 (`docs/cli/ssh.md`)：由主機抓取 host key (要連到使用者填的主機)、產生並加入一把 key (放寬)、移除
    SshScan(crate::ssh::SshScan),
    SshAdd(crate::ssh::SshAdd),
    SshEdit(crate::ssh::SshEdit),
    SshRemove(crate::ssh::SshRemove),
    SshPause(crate::ssh::SshPause),
    EnvSecretsSet(crate::env_secrets::EnvSecretSet),
    EnvSecretsUnset(crate::env_secrets::EnvSecretUnset),
    EnvSecretsPause(crate::env_secrets::EnvSecretsPause),
    EnvSecretFilesSet(crate::env_secret_files::SecretFileSet),
    EnvSecretFilesUnset(crate::env_secret_files::SecretFileUnset),
    EnvSecretFilesPause(crate::env_secret_files::SecretFilesPause),
    EnvSecretFilesInspect(crate::env_secret_files::SecretFileInspect),
    McpAdd(crate::mcp_servers::McpAdd),
    McpRemove(crate::mcp_servers::McpRemove),
    EnvClaudeSet(EnvClaudeSet),
    EnvClaudeEdit(EnvClaudeEdit),
    EnvClaudeEditStop(ByName),
    EnvClaudeReview(EnvClaudeReview),
    EnvComponentsSet(EnvComponentsSet),
    EnvComponentVersions(ComponentVersions),
    EnvComponentsCheck(ByName),
    SystemApply(Empty),
    SystemUpdateClaude(Empty),
    /// 重啟 core daemon 來套用設定，或取消等待中的重啟
    SystemRestart(RestartAct),
    SystemRestartStatus(Empty),
    /// 轉送 Environment 容器內的 port 到主機 (放寬)
    ForwardList(Empty),
    ForwardPorts(Empty),
    ForwardStart(ForwardStart),
    /// 轉送內建 PostgreSQL 到主機 (放寬)
    ForwardDb(DbForwardStart),
    ForwardStop(ForwardStop),
    /// Prospero 報表的摘要 (不含 prompt)
    AuditSummary(Days),
    /// Prospero 的逐筆紀錄 (tool、拒絕、網站、套件；不含 prompt)
    AuditRecords(RecordQuery),
    /// 主機稽核 (類別、來源、事件、關鍵字)
    AuditHost(HostQuery),
    /// 待辦的提醒 (image 過舊、秘密未設定等)
    PendingList(Empty),
    /// 服務、auto、daemon 的 log (遮蔽、截斷)
    LogsGet(LogQuery),
    LearnStatus(Empty),
    /// 開始套件學習模式 (放寬)
    LearnStart(LearnStart),
    LearnStop(Empty),
    /// 學習到、不在白名單的套件
    LearnReview(Empty),
    /// 加入勾選的套件並結束審查 (空清單 = 全部捨棄)
    LearnApply(LearnApply),
    /// (titania 自動送出) 登入成功、登出、查看
    SessionLogin(Empty),
    SessionLogout(SessionLogout),
    WebView(WebView),
    /// (titania 自動送出) 沒有送到 core 的登入、登出、查看的數量 (之後補一筆)
    WebSuppressed(WebSuppressed),
    /// 訂閱配額 (agent 的 statusLine 回報的最新一筆；agent 可以偽造，僅供參考)
    QuotaGet(Empty),
    /// 總覽的彙總：時間範圍內的任務趨勢、Agent 活動、review checklist、誘餌檔的鎖
    DashboardGet(DashboardArgs),
    /// 用量分析：範圍內各 session、model、tool 的 token 與金額
    UsageGet(crate::usage::UsageArgs),
    /// 用量分析：一個 session 的時間軸 (agent 的 session 紀錄，只取 metadata)
    UsageSession(crate::usage::UsageSessionArgs),
    /// 解除誘餌檔觸發後的 Environment 鎖 (放寬：允許再次啟動)；與 `uran decoy ack` 相同
    DecoyAck(ByName),
    /// MR 任務：bot 在 MR 上的 draft note (`gitlab.mr.comment_draft`；經 oberon 讀 GitLab)
    TasksDrafts(ById),
    /// 送出 bot 在任務 MR 上、使用者看過的 draft note (逐則送出；id 由 oberon 確認屬於這個 MR)
    TasksDraftPublish(crate::review::DraftPublish),
    /// 刪除 bot 在任務 MR 上的一則 draft note (id 由 oberon 確認屬於這個 MR)
    TasksDraftDelete(crate::review::DraftDelete),
    /// agent 提出、等待核准的回覆 (`propose_reply`) 的內容
    ApprovalsReply(ById),
    ApprovalsText(ById),
    /// 對話 (`docs/web/chats.md`)：清單、事件、repo 的變更
    ChatsList(ListArgs),
    ChatsEvents(ChatEvents),
    ChatsDiff(ChatDiff),
    ChatsImage(ChatImageRead),
    /// 檢視對話提到的檔案 (遮蔽過的文字)
    ChatsFile(ChatFile),
    ChatsFiles(ChatFiles),
    ChatsFileOpen(ChatFileOpen),
    /// 給另一台電腦抓副本 (WebUI 沒有這個 API)
    ChatsFileRead(ChatFileRead),
    /// 背景執行的指令：清單、`uran-bg` 的輸出、停止
    ChatsJobs(ChatById),
    ChatsJobLog(crate::chats::ChatJobRead),
    ChatsJobStop(crate::chats::ChatJobStop),
    /// 瀏覽器畫面：最新的一張
    ChatsBrowser(BrowserRead),
    /// 接手瀏覽器 (放寬：以使用者的操作代替 Agent) 或交還
    ChatsBrowserHold(crate::chats::BrowserHold),
    /// 專案網站換網址、重新載入、換寬度
    ChatsBrowserGo(crate::artifacts::BrowserGo),
    /// 畫面上的元素 (標註用)
    ChatsBrowserElements(crate::artifacts::BrowserElements),
    /// 這段對話的 Artifact
    ChatsArtifacts(crate::artifacts::ArtifactQuery),
    ChatsArtifact(crate::artifacts::ArtifactRead),
    /// 存下檔案現在的內容
    ChatsArtifactOpen(crate::artifacts::ArtifactOpen),
    /// 接手時的滑鼠與鍵盤：內容可能是密碼，不寫稽核與 log
    ChatsBrowserInput(crate::chats::BrowserInput),
    /// 主對話的所有 Thread (`docs/web/threads.md`)
    ChatsThreads(ChatById),
    /// 開始對話、送出下一句 (放寬：在 Tool 權限內指揮 Agent)
    ChatsStart(ChatStart),
    ChatsSend(ChatSend),
    ChatsStop(ChatById),
    /// 等配額重置的對話：現在續跑、取消續跑 (`docs/tasks.md`「配額用完後續跑」)
    ChatsResumeNow(ChatById),
    ChatsResumeCancel(ChatById),
    ChatsUnsend(ChatUnsend),
    ChatsClose(ChatById),
    /// 取消封存
    ChatsReopen(ChatById),
    /// 改標題
    ChatsRename(ChatRename),
    /// 改之後的回合用的模型、effort
    ChatsModel(ChatModel),
    /// 回答 Agent 的權限詢問 (允許是放寬)
    ChatsPermit(ChatPermit),
    ChatsUnqueue(crate::chats::ChatUnqueue),
    ChatsSendNow(crate::chats::ChatUnqueue),
    ChatsCommands(crate::chats::ChatCommands),
    ChatsUpload(crate::chats::ChatUpload),
    ChatsUploadRead(crate::chats::ChatUploadRead),
    /// 排程 (`docs/web/schedules.md`)
    SchedulesList(Empty),
    SchedulesSave(crate::schedules::ScheduleSave),
    SchedulesAct(crate::schedules::ScheduleAct),
    /// 流程 (`docs/web/flows.md`)
    FlowsList(Empty),
    FlowsGet(crate::flows::FlowById),
    FlowsRun(crate::flows::FlowById),
    FlowsSave(crate::flows::FlowSave),
    FlowsRemove(crate::flows::FlowById),
    FlowsVersions(crate::flows::FlowById),
    FlowsRestore(crate::flows::FlowRestore),
    FlowsStart(crate::flows::FlowStart),
    FlowsAct(crate::flows::FlowAct),
    /// 對話大廳 (`docs/web/lobby.md`)
    LobbyList(crate::lobby::LobbyList),
    LobbySend(crate::lobby::LobbySend),
    LobbyAct(crate::lobby::LobbyAct),
    /// 追認 (`docs/web/confirmations.md`)
    RestoredDecide(crate::backup::RestoredDecide),
    RestoredList(Empty),
    MemoriesList(Empty),
    MemoriesDecide(crate::backup::MemoryDecide),
    DbPair(Empty),
    DbPairAct(crate::db::DbAct),
    ConfirmationsList(Empty),
    /// 記下時的對話與改了什麼
    ConfirmationsContext(crate::confirmations::ConfirmById),
    ConfirmationsAct(crate::confirmations::ConfirmAct),
    ConfirmationsChange(crate::confirmations::ConfirmChange),
    /// 留言送出前的審查 (`docs/web/reviews.md`)
    ReviewsList(Empty),
    /// 寫這一則時的對話
    ReviewsContext(crate::confirmations::ConfirmById),
    ReviewsDecide(crate::reviews::ReviewDecide),
    ReviewsSubmit(crate::reviews::ReviewSubmit),
    /// 私有套件 registry：清單、新增 (放寬；憑證存成秘密)、移除、順序 (`public` 排到私有之前是放寬)
    UpstreamsList(Empty),
    UpstreamsAdd(crate::registry::UpstreamAdd),
    UpstreamsRemove(crate::registry::UpstreamRemove),
    UpstreamsOrder(crate::registry::UpstreamOrder),
    UpstreamsRedirect(crate::registry::UpstreamRedirect),
    UpstreamsCredential(crate::registry::UpstreamCredential),
    PermissionsList(Empty),
    PermissionsSet(crate::permissions::PermissionsSet),
    ToolScanList(Empty),
    ToolScanSave(crate::tool_scan::ScanSave),
    ToolScanRemove(crate::tool_scan::ScanRemove),
    ToolScanRelease(crate::tool_scan::ScanRelease),
    ToolScanTry(crate::tool_scan::ScanTry),
    /// 刪除 Agent 登記的 repo (不刪檔案)
    ReposRemove(crate::agents::RepoRemove),
    /// 刪除沒有 repo 使用的 mirror
    MirrorsDelete(crate::agents::MirrorDelete),
    /// 自動清理的狀態、立即清理一項 (`docs/configuration.md`「cleanup」)
    CleanupStatus(Empty),
    CleanupRun(crate::settings::CleanupRun),
    /// 等待確認的設定遷移、套用 (放寬)
    MigrationsList(Empty),
    MigrationsApply(crate::settings::MigrationApply),
    /// GitLab 頁 (`docs/web/gitlab.md`)：清單、詳細、我的 GitLab、追蹤的項目 (經 oberon 讀 GitLab)
    GitLabList(crate::gitlab::GitLabList),
    GitLabItem(crate::gitlab::GitLabItem),
    GitLabMilestones(crate::gitlab::GitLabMilestones),
    GitLabMine(crate::gitlab::GitLabMine),
    GitLabWatchList(Empty),
    /// 以 bot 身分更新 MR、Issue (approve、merge、設為機密是放寬)
    GitLabUpdate(crate::gitlab::GitLabUpdate),
    /// 追蹤、取消追蹤；記下已開啟
    GitLabWatch(crate::gitlab::GitLabWatch),
    GitLabSeen(crate::gitlab::GitLabRef),
}

impl Op {
    pub fn name(&self) -> &'static str {
        match self {
            Op::Status(_) => "status",
            Op::AgentsList(_) => "agents.list",
            Op::HostsList(_) => "hosts.list",
            Op::HostsPort(_) => "hosts.port",
            Op::HostsServers(_) => "hosts.servers",
            Op::HostsServerStop(_) => "hosts.server_stop",
            Op::HostsEgress(_) => "hosts.egress",
            Op::FollowDrop(_) => "follow.drop",
            Op::TasksList(_) => "tasks.list",
            Op::TasksAdd(_) => "tasks.add",
            Op::TasksCancel(_) => "tasks.cancel",
            Op::TasksRequeue(_) => "tasks.requeue",
            Op::TasksReopen(_) => "tasks.reopen",
            Op::ApprovalsList(_) => "approvals.list",
            Op::NoticesList(_) => "notices.list",
            Op::ApprovalsDecide(_) => "approvals.decide",
            Op::AuditQuery(_) => "audit.query",
            Op::NetworkList(_) => "network.list",
            Op::NetworkAllow(_) => "network.allow",
            Op::NetworkRemove(_) => "network.remove",
            Op::NetworkPause(_) => "network.pause",
            Op::PackagesList(_) => "packages.list",
            Op::PackagesAllow(_) => "packages.allow",
            Op::PackagesRemove(_) => "packages.remove",
            Op::PackagesPause(_) => "packages.pause",
            Op::PackagesInfo(_) => "packages.info",
            Op::SecretsStatus(_) => "secrets.status",
            Op::AccessGet(_) => "access.get",
            Op::Version(_) => "version",
            Op::ConfigGet(_) => "config.get",
            Op::ConfigSet(_) => "config.set",
            Op::ConfigCheck(_) => "config.check",
            Op::TermsGet(_) => "terms.get",
            Op::ConfigCancel(_) => "config.cancel",
            Op::SecretsSet(_) => "secrets.set",
            Op::SecretsCopy(_) => "secrets.copy",
            Op::CspReport(_) => "csp.report",
            Op::LoginFailed(_) => "login.failed",
            Op::SystemStats(_) => "system.stats",
            Op::AgentsUsage(_) => "agents.usage",
            Op::TasksDetail(_) => "tasks.detail",
            Op::AutoStatus(_) => "auto.status",
            Op::AgentsGet(_) => "agents.get",
            Op::AgentsRemoteChat(_) => "agents.remote_chat",
            Op::AgentsSave(_) => "agents.save",
            Op::AgentsFile(_) => "agents.file",
            Op::EnvironmentsList(_) => "environments.list",
            Op::EnvironmentsSave(_) => "environments.save",
            Op::EnvironmentsDelete(_) => "environments.delete",
            Op::AgentsDelete(_) => "agents.delete",
            Op::AgentsLessonRemove(_) => "agents.lesson_remove",
            Op::AgentsMemories(_) => "agents.memories",
            Op::AgentsMemory(_) => "agents.memory",
            Op::AgentsMemorySave(_) => "agents.memory_save",
            Op::AgentsMemoryDelete(_) => "agents.memory_delete",
            Op::AgentsMemoryBackup(_) => "agents.memory_backup",
            Op::EnvironmentsRename(_) => "environments.rename",
            Op::AgentsRename(_) => "agents.rename",
            Op::TasksMr(_) => "tasks.mr",
            Op::TasksDispatch(_) => "tasks.dispatch",
            Op::TasksTransfer(_) => "tasks.transfer",
            Op::TasksAnswer(_) => "tasks.answer",
            Op::MirrorsList(_) => "mirrors.list",
            Op::ClaudeGet(_) => "claude.get",
            Op::ClaudeSet(_) => "claude.set",
            Op::ClaudeAdd(_) => "claude.add",
            Op::ClaudeAddConfirm(_) => "claude.add_confirm",
            Op::ClaudeRemove(_) => "claude.remove",
            Op::ClaudeUpdate(_) => "claude.update",
            Op::MarketAdd(_) => "claude.market_add",
            Op::MarketRemove(_) => "claude.market_remove",
            Op::MarketBrowse(_) => "claude.market_browse",
            Op::SshScan(_) => "ssh.scan",
            Op::SshAdd(_) => "ssh.add",
            Op::SshEdit(_) => "ssh.edit",
            Op::SshRemove(_) => "ssh.remove",
            Op::SshPause(_) => "ssh.pause",
            Op::EnvSecretsSet(_) => "env_secrets.set",
            Op::EnvSecretsUnset(_) => "env_secrets.unset",
            Op::EnvSecretsPause(_) => "env_secrets.pause",
            Op::EnvSecretFilesSet(_) => "env_secret_files.set",
            Op::EnvSecretFilesUnset(_) => "env_secret_files.unset",
            Op::EnvSecretFilesPause(_) => "env_secret_files.pause",
            Op::EnvSecretFilesInspect(_) => "env_secret_files.inspect",
            Op::McpAdd(_) => "mcp.add",
            Op::McpRemove(_) => "mcp.remove",
            Op::EnvClaudeSet(_) => "environments.claude_set",
            Op::EnvClaudeEdit(_) => "environments.claude_edit",
            Op::EnvClaudeEditStop(_) => "environments.claude_edit_stop",
            Op::EnvClaudeReview(_) => "environments.claude_review",
            Op::EnvComponentsSet(_) => "environments.components_set",
            Op::EnvComponentVersions(_) => "environments.component_versions",
            Op::EnvComponentsCheck(_) => "environments.components_check",
            Op::SystemApply(_) => "system.apply",
            Op::SystemUpdateClaude(_) => "system.update_claude",
            Op::SystemRestart(_) => "system.restart",
            Op::SystemRestartStatus(_) => "system.restart_status",
            Op::ForwardList(_) => "forward.list",
            Op::ForwardPorts(_) => "forward.ports",
            Op::ForwardStart(_) => "forward.start",
            Op::ForwardDb(_) => "forward.db",
            Op::ForwardStop(_) => "forward.stop",
            Op::AuditSummary(_) => "audit.summary",
            Op::AuditRecords(_) => "audit.records",
            Op::AuditHost(_) => "audit.host",
            Op::PendingList(_) => "pending.list",
            Op::LogsGet(_) => "logs.get",
            Op::LearnStatus(_) => "learn.status",
            Op::LearnStart(_) => "learn.start",
            Op::LearnStop(_) => "learn.stop",
            Op::LearnReview(_) => "learn.review",
            Op::LearnApply(_) => "learn.apply",
            Op::SessionLogin(_) => "session.login",
            Op::SessionLogout(_) => "session.logout",
            Op::WebView(_) => "web.view",
            Op::WebSuppressed(_) => "web.suppressed",
            Op::QuotaGet(_) => "quota.get",
            Op::DashboardGet(_) => "dashboard.get",
            Op::UsageGet(_) => "usage.get",
            Op::UsageSession(_) => "usage.session",
            Op::DecoyAck(_) => "decoy.ack",
            Op::TasksDrafts(_) => "tasks.drafts",
            Op::TasksDraftPublish(_) => "tasks.draft_publish",
            Op::TasksDraftDelete(_) => "tasks.draft_delete",
            Op::ApprovalsReply(_) => "approvals.reply",
            Op::ApprovalsText(_) => "approvals.text",
            Op::ChatsList(_) => "chats.list",
            Op::ChatsEvents(_) => "chats.events",
            Op::ChatsDiff(_) => "chats.diff",
            Op::ChatsImage(_) => "chats.image",
            Op::ChatsFile(_) => "chats.file",
            Op::ChatsFiles(_) => "chats.files",
            Op::ChatsFileOpen(_) => "chats.file_open",
            Op::ChatsFileRead(_) => "chats.file_read",
            Op::ChatsJobs(_) => "chats.jobs",
            Op::ChatsJobLog(_) => "chats.job_log",
            Op::ChatsJobStop(_) => "chats.job_stop",
            Op::ChatsBrowser(_) => "chats.browser",
            Op::ChatsBrowserHold(_) => "chats.browser_hold",
            Op::ChatsBrowserGo(_) => "chats.browser_go",
            Op::ChatsBrowserElements(_) => "chats.browser_elements",
            Op::ChatsArtifacts(_) => "chats.artifacts",
            Op::ChatsArtifact(_) => "chats.artifact",
            Op::ChatsArtifactOpen(_) => "chats.artifact_open",
            Op::ChatsBrowserInput(_) => "chats.browser_input",
            Op::ChatsThreads(_) => "chats.threads",
            Op::ChatsStart(_) => "chats.start",
            Op::ChatsSend(_) => "chats.send",
            Op::ChatsStop(_) => "chats.stop",
            Op::ChatsResumeNow(_) => "chats.resume_now",
            Op::ChatsResumeCancel(_) => "chats.resume_cancel",
            Op::ChatsUnsend(_) => "chats.unsend",
            Op::ChatsClose(_) => "chats.close",
            Op::ChatsReopen(_) => "chats.reopen",
            Op::ChatsRename(_) => "chats.rename",
            Op::ChatsModel(_) => "chats.model",
            Op::ChatsPermit(_) => "chats.permit",
            Op::ChatsUnqueue(_) => "chats.unqueue",
            Op::ChatsSendNow(_) => "chats.send_now",
            Op::ChatsCommands(_) => "chats.commands",
            Op::ChatsUpload(_) => "chats.upload",
            Op::ChatsUploadRead(_) => "chats.upload_read",
            Op::SchedulesList(_) => "schedules.list",
            Op::SchedulesSave(_) => "schedules.save",
            Op::SchedulesAct(_) => "schedules.act",
            Op::FlowsList(_) => "flows.list",
            Op::FlowsGet(_) => "flows.get",
            Op::FlowsRun(_) => "flows.run",
            Op::FlowsSave(_) => "flows.save",
            Op::FlowsRemove(_) => "flows.remove",
            Op::FlowsVersions(_) => "flows.versions",
            Op::FlowsRestore(_) => "flows.restore",
            Op::FlowsStart(_) => "flows.start",
            Op::FlowsAct(_) => "flows.act",
            Op::LobbyList(_) => "lobby.list",
            Op::LobbySend(_) => "lobby.send",
            Op::LobbyAct(_) => "lobby.act",
            Op::RestoredDecide(_) => "restored.decide",
            Op::RestoredList(_) => "restored.list",
            Op::MemoriesList(_) => "memories.list",
            Op::MemoriesDecide(_) => "memories.decide",
            Op::DbPair(_) => "db.pair",
            Op::DbPairAct(_) => "db.pair_act",
            Op::ConfirmationsList(_) => "confirmations.list",
            Op::ConfirmationsContext(_) => "confirmations.context",
            Op::ConfirmationsAct(_) => "confirmations.act",
            Op::ConfirmationsChange(_) => "confirmations.change",
            Op::ReviewsList(_) => "reviews.list",
            Op::ReviewsContext(_) => "reviews.context",
            Op::ReviewsDecide(_) => "reviews.decide",
            Op::ReviewsSubmit(_) => "reviews.submit",
            Op::UpstreamsList(_) => "upstreams.list",
            Op::UpstreamsAdd(_) => "upstreams.add",
            Op::UpstreamsRemove(_) => "upstreams.remove",
            Op::UpstreamsOrder(_) => "upstreams.order",
            Op::UpstreamsRedirect(_) => "upstreams.redirect",
            Op::UpstreamsCredential(_) => "upstreams.credential",
            Op::PermissionsList(_) => "permissions.list",
            Op::PermissionsSet(_) => "permissions.set",
            Op::ToolScanList(_) => "tool_scan.list",
            Op::ToolScanSave(_) => "tool_scan.save",
            Op::ToolScanRemove(_) => "tool_scan.remove",
            Op::ToolScanRelease(_) => "tool_scan.release",
            Op::ToolScanTry(_) => "tool_scan.try",
            Op::ReposRemove(_) => "repos.remove",
            Op::MirrorsDelete(_) => "mirrors.delete",
            Op::CleanupStatus(_) => "cleanup.status",
            Op::CleanupRun(_) => "cleanup.run",
            Op::MigrationsList(_) => "migrations.list",
            Op::MigrationsApply(_) => "migrations.apply",
            Op::GitLabList(_) => "gitlab.list",
            Op::GitLabItem(_) => "gitlab.item",
            Op::GitLabMilestones(_) => "gitlab.milestones",
            Op::GitLabMine(_) => "gitlab.mine",
            Op::GitLabWatchList(_) => "gitlab.watch_list",
            Op::GitLabUpdate(_) => "gitlab.update",
            Op::GitLabWatch(_) => "gitlab.watch",
            Op::GitLabSeen(_) => "gitlab.seen",
        }
    }

    /// 改的是跟著另一台電腦的設定：跟著別台的 uran 不接受 (`docs/hosts.md`「設定跟著」)。
    /// 只有各台自己的設定 ([`own_key`]) 與不算設定的操作可以
    pub fn followed(&self) -> bool {
        match self {
            Op::ConfigSet(a) => !a.changes.iter().all(|c| own_key(c.key.as_str())),
            Op::ConfigCancel(_)
            | Op::EnvComponentsCheck(_)
            | Op::EnvClaudeEditStop(_)
            | Op::FollowDrop(_)
            | Op::MarketBrowse(_)
            | Op::MigrationsApply(_)
            | Op::CleanupRun(_)
            | Op::MirrorsDelete(_)
            | Op::ReposRemove(_)
            | Op::SystemApply(_)
            | Op::SystemRestart(_)
            | Op::SystemUpdateClaude(_) => false,
            Op::UpstreamsAdd(_)
            | Op::EnvSecretsUnset(_)
            | Op::EnvSecretsPause(_)
            | Op::EnvSecretFilesUnset(_)
            | Op::EnvSecretFilesPause(_) => true,
            // 已列出的可以換值；新的名稱是設定
            Op::EnvSecretsSet(s) => s.create,
            Op::EnvSecretFilesSet(s) => s.create || s.data.is_none(),
            Op::ForwardStart(f) => f.permanent,
            // 沒有 Environment 的是資料庫：`db.forward` 是各台自己的
            Op::ForwardDb(_) => false,
            Op::ForwardStop(f) => f.permanent && f.environment.is_some(),
            // 永久允許會改 `permissions.rules`
            Op::ChatsPermit(p) => p.grant == Some(crate::chats::PermitGrant::Always),
            _ => self.from_host() == FromHost::Settings,
        }
    }

    /// 另一台主機的 uran 經 SSH 送來時的分類 (`docs/hosts.md`)。沒有萬用的分支：新增 op 時必須決定
    pub fn from_host(&self) -> FromHost {
        match self {
            Op::Status(_)
            | Op::AgentsList(_)
            | Op::TasksList(_)
            | Op::TasksAdd(_)
            | Op::TasksCancel(_)
            | Op::TasksRequeue(_)
            | Op::TasksReopen(_)
            | Op::ApprovalsList(_)
            | Op::NoticesList(_)
            | Op::ApprovalsDecide(_)
            | Op::AuditQuery(_)
            | Op::NetworkList(_)
            | Op::PackagesList(_)
            | Op::SecretsStatus(_)
            | Op::AccessGet(_)
            | Op::Version(_)
            | Op::ConfigGet(_)
            | Op::ConfigCheck(_)
            | Op::TermsGet(_)
            | Op::SystemStats(_)
            | Op::AgentsUsage(_)
            | Op::AgentsRemoteChat(_)
            | Op::TasksDetail(_)
            | Op::AutoStatus(_)
            | Op::AgentsGet(_)
            | Op::EnvironmentsList(_)
            | Op::TasksMr(_)
            | Op::TasksDispatch(_)
            | Op::TasksTransfer(_)
            | Op::TasksAnswer(_)
            | Op::MirrorsList(_)
            | Op::CleanupStatus(_)
            | Op::ClaudeGet(_)
            | Op::EnvComponentVersions(_)
            | Op::SystemRestartStatus(_)
            | Op::ForwardList(_)
            | Op::ForwardPorts(_)
            | Op::ForwardStart(_)
            | Op::ForwardDb(_)
            | Op::ForwardStop(_)
            | Op::AuditSummary(_)
            | Op::AuditRecords(_)
            | Op::AuditHost(_)
            | Op::PendingList(_)
            | Op::LogsGet(_)
            | Op::LearnStatus(_)
            | Op::LearnReview(_)
            | Op::QuotaGet(_)
            | Op::DashboardGet(_)
            | Op::UsageGet(_)
            | Op::UsageSession(_)
            | Op::DecoyAck(_)
            | Op::TasksDrafts(_)
            | Op::TasksDraftPublish(_)
            | Op::TasksDraftDelete(_)
            | Op::ApprovalsReply(_)
            | Op::ApprovalsText(_)
            | Op::ChatsList(_)
            | Op::ChatsEvents(_)
            | Op::ChatsDiff(_)
            | Op::ChatsImage(_)
            | Op::ChatsFile(_)
            | Op::ChatsFiles(_)
            | Op::ChatsFileRead(_)
            | Op::ChatsBrowser(_)
            | Op::ChatsBrowserHold(_)
            | Op::ChatsBrowserInput(_)
            | Op::ChatsBrowserGo(_)
            | Op::ChatsBrowserElements(_)
            | Op::ChatsArtifacts(_)
            | Op::ChatsArtifact(_)
            | Op::ChatsArtifactOpen(_)
            | Op::ChatsThreads(_)
            | Op::ChatsStart(_)
            | Op::ChatsSend(_)
            | Op::ChatsStop(_)
            | Op::ChatsResumeNow(_)
            | Op::ChatsResumeCancel(_)
            | Op::ChatsUnsend(_)
            | Op::ChatsClose(_)
            | Op::ChatsReopen(_)
            | Op::ChatsRename(_)
            | Op::ChatsModel(_)
            | Op::ChatsPermit(_)
            | Op::ChatsUnqueue(_)
            | Op::ChatsSendNow(_)
            | Op::ChatsCommands(_)
            | Op::ChatsUpload(_)
            | Op::ChatsUploadRead(_)
            | Op::SchedulesList(_)
            | Op::SchedulesSave(_)
            | Op::SchedulesAct(_)
            | Op::FlowsList(_)
            | Op::FlowsGet(_)
            | Op::FlowsRun(_)
            | Op::FlowsSave(_)
            | Op::FlowsRemove(_)
            | Op::FlowsStart(_)
            | Op::FlowsAct(_)
            | Op::RestoredList(_)
            | Op::ConfirmationsList(_)
            | Op::RestoredDecide(_)
            | Op::ConfirmationsContext(_)
            | Op::ConfirmationsAct(_)
            | Op::ConfirmationsChange(_)
            | Op::ReviewsList(_)
            | Op::ReviewsContext(_)
            | Op::ReviewsDecide(_)
            | Op::ReviewsSubmit(_)
            | Op::UpstreamsList(_)
            | Op::PermissionsList(_)
            | Op::ToolScanList(_)
            | Op::ToolScanTry(_)
            | Op::MigrationsList(_)
            | Op::GitLabList(_)
            | Op::GitLabItem(_)
            | Op::GitLabMilestones(_)
            | Op::GitLabMine(_)
            | Op::GitLabWatchList(_)
            | Op::GitLabUpdate(_)
            | Op::GitLabWatch(_)
            | Op::GitLabSeen(_)
            | Op::PackagesInfo(_)
            | Op::AgentsLessonRemove(_)
            | Op::AgentsMemories(_)
            | Op::AgentsMemory(_)
            | Op::AgentsMemorySave(_)
            | Op::AgentsMemoryDelete(_)
            | Op::AgentsMemoryBackup(_)
            | Op::ChatsJobs(_)
            | Op::ChatsJobLog(_)
            | Op::ChatsJobStop(_)
            | Op::FlowsVersions(_)
            | Op::FlowsRestore(_)
            | Op::LobbyList(_)
            | Op::LobbySend(_)
            | Op::LobbyAct(_)
            | Op::ToolScanRelease(_) => FromHost::Allowed,
            Op::EnvSecretsSet(_)
            | Op::EnvSecretsUnset(_)
            | Op::EnvSecretsPause(_)
            | Op::EnvSecretFilesSet(_)
            | Op::EnvSecretFilesUnset(_)
            | Op::EnvSecretFilesPause(_)
            | Op::EnvSecretFilesInspect(_)
            | Op::SecretsSet(_)
            | Op::SshAdd(_)
            | Op::SshEdit(_)
            | Op::SshRemove(_)
            | Op::SshPause(_)
            | Op::SshScan(_)
            | Op::UpstreamsCredential(_) => FromHost::Keys,
            Op::UpstreamsAdd(u) if u.credential.is_some() => FromHost::Keys,
            Op::AgentsDelete(_)
            | Op::AgentsFile(_)
            | Op::AgentsRename(_)
            | Op::AgentsSave(_)
            | Op::ClaudeAdd(_)
            | Op::ClaudeAddConfirm(_)
            | Op::MarketAdd(_)
            | Op::MarketBrowse(_)
            | Op::MarketRemove(_)
            | Op::McpAdd(_)
            | Op::McpRemove(_)
            | Op::ClaudeRemove(_)
            | Op::ClaudeSet(_)
            | Op::ClaudeUpdate(_)
            | Op::ConfigCancel(_)
            | Op::ConfigSet(_)
            | Op::EnvClaudeEdit(_)
            | Op::EnvClaudeEditStop(_)
            | Op::EnvClaudeReview(_)
            | Op::EnvClaudeSet(_)
            | Op::EnvComponentsCheck(_)
            | Op::EnvComponentsSet(_)
            | Op::EnvironmentsDelete(_)
            | Op::EnvironmentsRename(_)
            | Op::EnvironmentsSave(_)
            | Op::LearnApply(_)
            | Op::LearnStart(_)
            | Op::LearnStop(_)
            | Op::MigrationsApply(_)
            | Op::CleanupRun(_)
            | Op::MirrorsDelete(_)
            | Op::NetworkAllow(_)
            | Op::NetworkPause(_)
            | Op::NetworkRemove(_)
            | Op::PackagesAllow(_)
            | Op::PackagesRemove(_)
            | Op::PackagesPause(_)
            | Op::PermissionsSet(_)
            | Op::ToolScanSave(_)
            | Op::ToolScanRemove(_)
            | Op::ReposRemove(_)
            | Op::FollowDrop(_)
            | Op::SystemApply(_)
            | Op::SystemRestart(_)
            | Op::SystemUpdateClaude(_)
            | Op::UpstreamsAdd(_)
            | Op::UpstreamsOrder(_)
            | Op::UpstreamsRedirect(_)
            | Op::UpstreamsRemove(_) => FromHost::Settings,
            // 只列直接加入的，不經過另一台再連到第三台
            Op::HostsList(_)
            | Op::DbPair(_)
            | Op::DbPairAct(_)
            | Op::MemoriesList(_)
            | Op::MemoriesDecide(_)
            | Op::HostsPort(_)
            | Op::HostsServers(_)
            | Op::HostsServerStop(_)
            | Op::HostsEgress(_)
            // 只由使用者在這台決定送出，別台不能要
            | Op::SecretsCopy(_)
            | Op::LoginFailed(_)
            | Op::CspReport(_)
            | Op::SessionLogin(_)
            | Op::SessionLogout(_)
            | Op::WebView(_)
            // 開的是這台電腦的 App
            | Op::ChatsFileOpen(_)
            | Op::WebSuppressed(_) => FromHost::WebOnly,
        }
    }

    /// 要連到外部取得內容：等得比寫入更久
    pub fn fetches(&self) -> bool {
        matches!(
            self,
            Op::ClaudeAdd(_)
                | Op::ClaudeUpdate(_)
                | Op::MarketAdd(_)
                | Op::MarketBrowse(_)
                | Op::EnvComponentVersions(_)
                | Op::PackagesInfo(_)
                | Op::EnvComponentsCheck(_)
        )
    }

    /// 寫入類 (要寫稽核)
    pub fn writes(&self) -> bool {
        matches!(
            self,
            Op::TasksAdd(_)
                | Op::TasksCancel(_)
                | Op::TasksRequeue(_)
                | Op::TasksReopen(_)
                | Op::ApprovalsDecide(_)
                | Op::NetworkAllow(_)
                | Op::NetworkRemove(_)
                | Op::NetworkPause(_)
                | Op::PackagesAllow(_)
                | Op::PackagesRemove(_)
                | Op::PackagesPause(_)
                | Op::ConfigSet(_)
                | Op::ConfigCancel(_)
                | Op::SecretsSet(_)
                | Op::SecretsCopy(_)
                | Op::AgentsSave(_)
                | Op::AgentsFile(_)
                | Op::EnvironmentsSave(_)
                | Op::EnvironmentsDelete(_)
                | Op::AgentsDelete(_)
                | Op::AgentsLessonRemove(_)
                | Op::AgentsMemorySave(_)
                | Op::AgentsMemoryDelete(_)
                | Op::AgentsMemoryBackup(_)
                | Op::EnvironmentsRename(_)
                | Op::AgentsRename(_)
                | Op::TasksMr(_)
                | Op::TasksDispatch(_)
                | Op::TasksTransfer(_)
                | Op::TasksAnswer(_)
                | Op::ClaudeSet(_)
                | Op::ClaudeAdd(_)
                | Op::ClaudeAddConfirm(_)
                | Op::ClaudeRemove(_)
                | Op::ClaudeUpdate(_)
                | Op::MarketAdd(_)
                | Op::MarketRemove(_)
                | Op::EnvClaudeSet(_)
                | Op::EnvClaudeEdit(_)
                | Op::EnvClaudeEditStop(_)
                | Op::EnvClaudeReview(_)
                | Op::EnvComponentsSet(_)
                | Op::SystemApply(_)
                | Op::SystemUpdateClaude(_)
                | Op::SystemRestart(_)
                | Op::ForwardStart(_)
                | Op::ForwardDb(_)
                | Op::ForwardStop(_)
                | Op::HostsPort(_)
                | Op::HostsServerStop(_)
                | Op::HostsEgress(_)
                | Op::FollowDrop(_)
                | Op::LearnStart(_)
                | Op::LearnStop(_)
                | Op::LearnApply(_)
                | Op::DecoyAck(_)
                | Op::TasksDraftPublish(_)
                | Op::TasksDraftDelete(_)
                | Op::ChatsStart(_)
                | Op::ChatsSend(_)
                | Op::ChatsBrowserHold(_)
                | Op::ChatsStop(_)
                | Op::ChatsJobStop(_)
                | Op::ChatsFileOpen(_)
                | Op::ChatsArtifactOpen(_)
                | Op::ChatsResumeNow(_)
                | Op::ChatsResumeCancel(_)
                | Op::ChatsUnsend(_)
                | Op::ChatsClose(_)
                | Op::ChatsReopen(_)
                | Op::ChatsRename(_)
                | Op::ChatsModel(_)
                | Op::ChatsPermit(_)
                | Op::ChatsUnqueue(_)
                | Op::ChatsSendNow(_)
                | Op::ChatsUpload(_)
                | Op::SchedulesSave(_)
                | Op::SchedulesAct(_)
                | Op::FlowsSave(_)
                | Op::FlowsRemove(_)
                | Op::FlowsRestore(_)
                | Op::FlowsStart(_)
                | Op::FlowsAct(_)
                | Op::LobbySend(_)
                | Op::LobbyAct(_)
                | Op::SshAdd(_)
                | Op::SshEdit(_)
                | Op::SshRemove(_)
                | Op::SshPause(_)
                | Op::EnvSecretsSet(_)
                | Op::EnvSecretsUnset(_)
                | Op::EnvSecretsPause(_)
                | Op::EnvSecretFilesSet(_)
                | Op::EnvSecretFilesUnset(_)
                | Op::EnvSecretFilesPause(_)
                | Op::McpAdd(_)
                | Op::McpRemove(_)
                | Op::RestoredDecide(_)
                | Op::MemoriesDecide(_)
                | Op::DbPairAct(_)
                | Op::ConfirmationsAct(_)
                | Op::ConfirmationsChange(_)
                | Op::ReviewsDecide(_)
                | Op::ReviewsSubmit(_)
                | Op::UpstreamsAdd(_)
                | Op::UpstreamsRemove(_)
                | Op::UpstreamsOrder(_)
                | Op::UpstreamsRedirect(_)
                | Op::UpstreamsCredential(_)
                | Op::PermissionsSet(_)
                | Op::ToolScanSave(_)
                | Op::ToolScanRemove(_)
                | Op::ToolScanRelease(_)
                | Op::ReposRemove(_)
                | Op::CleanupRun(_)
                | Op::MirrorsDelete(_)
                | Op::MigrationsApply(_)
                | Op::GitLabUpdate(_)
                | Op::GitLabWatch(_)
                | Op::GitLabSeen(_)
        )
    }

    /// 開始對話、送出下一句：每一次都啟動 claude (core 另以較低的上限限流)
    pub fn starts_turn(&self) -> bool {
        matches!(self, Op::ChatsStart(_) | Op::ChatsSend(_) | Op::ConfirmationsChange(_))
    }

    /// WebUI 本身的事件 (登入、登出、查看、未送出的數量)：titania 自動送出，core 寫主機稽核
    pub fn web_event(&self) -> bool {
        matches!(
            self,
            Op::SessionLogin(_) | Op::SessionLogout(_) | Op::WebView(_) | Op::WebSuppressed(_)
        )
    }

    /// 要啟動容器 (報表、oberon-github) 、讀 GitLab 或重建 Portia 的讀取 (core 另以較低的上限限流)
    pub fn heavy_read(&self) -> bool {
        matches!(
            self,
            Op::AuditSummary(_)
                | Op::AuditRecords(_)
                | Op::LearnReview(_)
                | Op::MarketBrowse(_)
                | Op::SshScan(_)
                | Op::EnvComponentVersions(_)
                | Op::PackagesInfo(_)
                | Op::EnvComponentsCheck(_)
                | Op::TasksDrafts(_)
                | Op::ChatsDiff(_)
                | Op::AgentsRemoteChat(_)
                | Op::GitLabList(_)
                | Op::GitLabItem(_)
                | Op::GitLabMilestones(_)
                | Op::GitLabMine(_)
                | Op::GitLabWatchList(_)
        )
    }

    /// 需要較長時間的 op (titania 以寫入類的等待時間)：寫入類，以及 [`Op::heavy_read`]
    pub fn slow(&self) -> bool {
        self.writes() || self.heavy_read()
    }

    pub fn args_json(&self) -> serde_json::Value {
        let v = match self {
            Op::Status(a)
            | Op::AgentsList(a)
            | Op::NoticesList(a)
            | Op::NetworkList(a)
            | Op::PackagesList(a)
            | Op::SecretsStatus(a)
            | Op::AccessGet(a)
            | Op::Version(a)
            | Op::HostsList(a)
            | Op::HostsServers(a)
            | Op::ConfigGet(a)
            | Op::SystemStats(a)
            | Op::SystemRestartStatus(a)
            | Op::AgentsUsage(a)
            | Op::AutoStatus(a)
            | Op::EnvironmentsList(a)
            | Op::MirrorsList(a)
            | Op::CleanupStatus(a)
            | Op::ClaudeGet(a)
            | Op::ForwardList(a)
            | Op::ForwardPorts(a)
            | Op::PendingList(a)
            | Op::TermsGet(a)
            | Op::LearnStatus(a)
            | Op::LearnStop(a)
            | Op::LearnReview(a)
            | Op::SessionLogin(a)
            | Op::QuotaGet(a)
            | Op::UpstreamsList(a)
            | Op::PermissionsList(a)
            | Op::ToolScanList(a)
            | Op::SchedulesList(a)
            | Op::FlowsList(a)
            | Op::RestoredList(a)
            | Op::MemoriesList(a)
            | Op::DbPair(a)
            | Op::ConfirmationsList(a)
            | Op::ReviewsList(a)
            | Op::MigrationsList(a) => serde_json::to_value(a),
            Op::DashboardGet(a) => serde_json::to_value(a),
            Op::UsageGet(a) => serde_json::to_value(a),
            Op::UsageSession(a) => serde_json::to_value(a),
            Op::DecoyAck(a) => serde_json::to_value(a),
            Op::TasksDetail(a) | Op::TasksDrafts(a) | Op::ApprovalsReply(a) | Op::ApprovalsText(a) => {
                serde_json::to_value(a)
            }
            Op::TasksDraftPublish(a) => serde_json::to_value(a),
            Op::TasksDraftDelete(a) => serde_json::to_value(a),
            Op::AgentsGet(a) | Op::EnvironmentsDelete(a) | Op::AgentsDelete(a) | Op::AgentsMemoryBackup(a) => {
                serde_json::to_value(a)
            }
            Op::AgentsLessonRemove(a) => serde_json::to_value(a),
            Op::AgentsMemories(a) => serde_json::to_value(a),
            Op::AgentsMemory(a) => serde_json::to_value(a),
            Op::AgentsMemorySave(a) => serde_json::to_value(a),
            Op::AgentsMemoryDelete(a) => serde_json::to_value(a),
            Op::EnvironmentsRename(a) | Op::AgentsRename(a) => serde_json::to_value(a),
            Op::AgentsSave(a) => serde_json::to_value(a),
            Op::AgentsFile(a) => serde_json::to_value(a),
            Op::EnvironmentsSave(a) => serde_json::to_value(a),
            Op::TasksMr(a) => serde_json::to_value(a),
            Op::TasksDispatch(a) => serde_json::to_value(a),
            Op::TasksTransfer(a) => serde_json::to_value(a),
            Op::TasksAnswer(a) => serde_json::to_value(a),
            Op::ClaudeSet(a) => serde_json::to_value(a),
            Op::ClaudeAdd(a) => serde_json::to_value(a),
            Op::ClaudeAddConfirm(a) => serde_json::to_value(a),
            Op::ClaudeRemove(a) | Op::ClaudeUpdate(a) => serde_json::to_value(a),
            Op::MarketAdd(a) => serde_json::to_value(a),
            Op::MarketRemove(a) | Op::MarketBrowse(a) => serde_json::to_value(a),
            Op::SshScan(a) => serde_json::to_value(a),
            Op::SshAdd(a) => serde_json::to_value(a),
            Op::SshEdit(a) => serde_json::to_value(a),
            Op::SshRemove(a) => serde_json::to_value(a),
            Op::SshPause(a) => serde_json::to_value(a),
            Op::EnvSecretsSet(a) => serde_json::to_value(a),
            Op::EnvSecretsUnset(a) => serde_json::to_value(a),
            Op::EnvSecretsPause(a) => serde_json::to_value(a),
            Op::EnvSecretFilesSet(a) => serde_json::to_value(a),
            Op::EnvSecretFilesUnset(a) => serde_json::to_value(a),
            Op::EnvSecretFilesPause(a) => serde_json::to_value(a),
            Op::EnvSecretFilesInspect(a) => serde_json::to_value(a),
            Op::McpAdd(a) => serde_json::to_value(a),
            Op::McpRemove(a) => serde_json::to_value(a),
            Op::EnvClaudeSet(a) => serde_json::to_value(a),
            Op::EnvClaudeEdit(a) => serde_json::to_value(a),
            Op::EnvClaudeEditStop(a) => serde_json::to_value(a),
            Op::EnvClaudeReview(a) => serde_json::to_value(a),
            Op::EnvComponentsSet(a) => serde_json::to_value(a),
            Op::EnvComponentVersions(a) => serde_json::to_value(a),
            Op::EnvComponentsCheck(a) => serde_json::to_value(a),
            Op::SystemApply(a) => serde_json::to_value(a),
            Op::SystemUpdateClaude(a) => serde_json::to_value(a),
            Op::SystemRestart(a) => serde_json::to_value(a),
            Op::ForwardStart(a) => serde_json::to_value(a),
            Op::ForwardDb(a) => serde_json::to_value(a),
            Op::ForwardStop(a) => serde_json::to_value(a),
            Op::HostsPort(a) => serde_json::to_value(a),
            Op::HostsServerStop(a) => serde_json::to_value(a),
            Op::HostsEgress(a) => serde_json::to_value(a),
            Op::ChatsUnsend(a) => serde_json::to_value(a),
            Op::FollowDrop(a) => serde_json::to_value(a),
            Op::AuditSummary(a) => serde_json::to_value(a),
            Op::AuditRecords(a) => serde_json::to_value(a),
            Op::AuditHost(a) => serde_json::to_value(a),
            Op::LogsGet(a) => serde_json::to_value(a),
            Op::LearnStart(a) => serde_json::to_value(a),
            Op::LearnApply(a) => serde_json::to_value(a),
            Op::SessionLogout(a) => serde_json::to_value(a),
            Op::WebView(a) => serde_json::to_value(a),
            Op::WebSuppressed(a) => serde_json::to_value(a),
            Op::TasksList(a) => serde_json::to_value(a),
            Op::ApprovalsList(a) => serde_json::to_value(a),
            Op::TasksAdd(a) => serde_json::to_value(a),
            Op::TasksCancel(a) | Op::TasksRequeue(a) | Op::TasksReopen(a) => serde_json::to_value(a),
            Op::ApprovalsDecide(a) => serde_json::to_value(a),
            Op::AuditQuery(a) => serde_json::to_value(a),
            Op::NetworkAllow(a) => serde_json::to_value(a),
            Op::NetworkRemove(a) => serde_json::to_value(a),
            Op::NetworkPause(a) => serde_json::to_value(a),
            Op::PackagesAllow(a) | Op::PackagesInfo(a) => serde_json::to_value(a),
            Op::PackagesRemove(a) => serde_json::to_value(a),
            Op::PackagesPause(a) => serde_json::to_value(a),
            Op::ConfigSet(a) | Op::ConfigCheck(a) => serde_json::to_value(a),
            Op::ConfigCancel(a) => serde_json::to_value(a),
            Op::SecretsSet(a) => serde_json::to_value(a),
            Op::SecretsCopy(a) => serde_json::to_value(a),
            Op::CspReport(a) => serde_json::to_value(a),
            Op::LoginFailed(a) => serde_json::to_value(a),
            Op::ChatsList(a) => serde_json::to_value(a),
            Op::ChatsEvents(a) => serde_json::to_value(a),
            Op::AgentsRemoteChat(a) => serde_json::to_value(a),
            Op::ChatsDiff(a) => serde_json::to_value(a),
            Op::ChatsImage(a) => serde_json::to_value(a),
            Op::ChatsFile(a) => serde_json::to_value(a),
            Op::ChatsFiles(a) => serde_json::to_value(a),
            Op::ChatsFileOpen(a) => serde_json::to_value(a),
            Op::ChatsFileRead(a) => serde_json::to_value(a),
            Op::ChatsJobLog(a) => serde_json::to_value(a),
            Op::ChatsJobStop(a) => serde_json::to_value(a),
            Op::ChatsBrowser(a) => serde_json::to_value(a),
            Op::ChatsBrowserHold(a) => serde_json::to_value(a),
            Op::ChatsBrowserGo(a) => serde_json::to_value(a),
            Op::ChatsBrowserElements(a) => serde_json::to_value(a),
            Op::ChatsArtifacts(a) => serde_json::to_value(a),
            Op::ChatsArtifact(a) => serde_json::to_value(a),
            Op::ChatsArtifactOpen(a) => serde_json::to_value(a),
            Op::ChatsBrowserInput(a) => serde_json::to_value(a),
            Op::ChatsStart(a) => serde_json::to_value(a),
            Op::ChatsSend(a) => serde_json::to_value(a),
            Op::ChatsStop(a)
            | Op::ChatsJobs(a)
            | Op::ChatsResumeNow(a)
            | Op::ChatsResumeCancel(a)
            | Op::ChatsClose(a)
            | Op::ChatsReopen(a)
            | Op::ChatsThreads(a) => serde_json::to_value(a),
            Op::ChatsRename(a) => serde_json::to_value(a),
            Op::ChatsModel(a) => serde_json::to_value(a),
            Op::ChatsPermit(a) => serde_json::to_value(a),
            Op::ChatsUnqueue(a) | Op::ChatsSendNow(a) => serde_json::to_value(a),
            Op::ChatsCommands(a) => serde_json::to_value(a),
            Op::ChatsUpload(a) => serde_json::to_value(a),
            Op::ChatsUploadRead(a) => serde_json::to_value(a),
            Op::SchedulesSave(a) => serde_json::to_value(a),
            Op::SchedulesAct(a) => serde_json::to_value(a),
            Op::FlowsGet(a) => serde_json::to_value(a),
            Op::FlowsRun(a) => serde_json::to_value(a),
            Op::FlowsSave(a) => serde_json::to_value(a),
            Op::FlowsRemove(a) => serde_json::to_value(a),
            Op::FlowsVersions(a) => serde_json::to_value(a),
            Op::FlowsRestore(a) => serde_json::to_value(a),
            Op::FlowsStart(a) => serde_json::to_value(a),
            Op::FlowsAct(a) => serde_json::to_value(a),
            Op::LobbyList(a) => serde_json::to_value(a),
            Op::LobbySend(a) => serde_json::to_value(a),
            Op::LobbyAct(a) => serde_json::to_value(a),
            Op::RestoredDecide(a) => serde_json::to_value(a),
            Op::MemoriesDecide(a) => serde_json::to_value(a),
            Op::DbPairAct(a) => serde_json::to_value(a),
            Op::ConfirmationsContext(a) | Op::ReviewsContext(a) => serde_json::to_value(a),
            Op::ConfirmationsAct(a) => serde_json::to_value(a),
            Op::ConfirmationsChange(a) => serde_json::to_value(a),
            Op::ReviewsDecide(a) => serde_json::to_value(a),
            Op::ReviewsSubmit(a) => serde_json::to_value(a),
            Op::UpstreamsAdd(a) => serde_json::to_value(a),
            Op::UpstreamsRemove(a) => serde_json::to_value(a),
            Op::UpstreamsOrder(a) => serde_json::to_value(a),
            Op::UpstreamsRedirect(a) => serde_json::to_value(a),
            Op::UpstreamsCredential(a) => serde_json::to_value(a),
            Op::PermissionsSet(a) => serde_json::to_value(a),
            Op::ToolScanSave(a) => serde_json::to_value(a),
            Op::ToolScanRemove(a) => serde_json::to_value(a),
            Op::ToolScanRelease(a) => serde_json::to_value(a),
            Op::ToolScanTry(a) => serde_json::to_value(a),
            Op::ReposRemove(a) => serde_json::to_value(a),
            Op::MirrorsDelete(a) => serde_json::to_value(a),
            Op::CleanupRun(a) => serde_json::to_value(a),
            Op::MigrationsApply(a) => serde_json::to_value(a),
            Op::GitLabList(a) => serde_json::to_value(a),
            Op::GitLabItem(a) => serde_json::to_value(a),
            Op::GitLabMilestones(a) => serde_json::to_value(a),
            Op::GitLabMine(a) => serde_json::to_value(a),
            Op::GitLabWatchList(a) => serde_json::to_value(a),
            Op::GitLabUpdate(a) => serde_json::to_value(a),
            Op::GitLabWatch(a) => serde_json::to_value(a),
            Op::GitLabSeen(a) => serde_json::to_value(a),
        };
        v.unwrap_or(serde_json::Value::Null)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Request {
    pub id: u64,
    pub actor: Username,
    /// 在哪一台執行 (`hosts.<名稱>`)；`None` 為這一台
    pub host: Option<Name>,
    pub op: Op,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRequest<'a> {
    id: u64,
    op: &'a str,
    actor: Username,
    #[serde(default)]
    host: Option<Name>,
    #[serde(borrow)]
    args: &'a RawValue,
}

fn args<T: DeserializeOwned>(raw: &RawValue) -> Result<T, Invalid> {
    // 參數一律是物件：serde 的 struct 也接受陣列 (依序填入)，這裡先排除
    if !raw.get().starts_with('{') {
        return Err(Invalid {
            field: "args",
            reason: "must be an object",
        });
    }
    serde_json::from_str(raw.get()).map_err(|_| Invalid {
        field: "args",
        reason: "fields or types do not match",
    })
}

impl Request {
    /// 解析一行請求：`id` 可解析時，錯誤也回傳 `id` (讓對方知道是哪個請求被拒)。
    pub fn parse(line: &[u8]) -> Result<Request, (Option<u64>, Invalid)> {
        let id_of = || {
            serde_json::from_slice::<serde_json::Value>(line)
                .ok()
                .and_then(|v| v.get("id")?.as_u64())
        };
        if line.len() > MAX_LINE || crate::json::depth_exceeds(line, crate::json::MAX_DEPTH) {
            return Err((
                id_of(),
                Invalid {
                    field: "request",
                    reason: "too large or nested too deeply",
                },
            ));
        }
        let raw: RawRequest = serde_json::from_slice(line).map_err(|_| {
            (
                id_of(),
                Invalid {
                    field: "request",
                    reason: "fields or types do not match",
                },
            )
        })?;
        let id = raw.id;
        let op = match raw.op {
            "status" => Op::Status(args(raw.args).map_err(|e| (Some(id), e))?),
            "hosts.port" => Op::HostsPort(args(raw.args).map_err(|e| (Some(id), e))?),
            "hosts.servers" => Op::HostsServers(args(raw.args).map_err(|e| (Some(id), e))?),
            "hosts.server_stop" => Op::HostsServerStop(args(raw.args).map_err(|e| (Some(id), e))?),
            "hosts.egress" => Op::HostsEgress(args(raw.args).map_err(|e| (Some(id), e))?),
            "follow.drop" => Op::FollowDrop(args(raw.args).map_err(|e| (Some(id), e))?),
            "hosts.list" => Op::HostsList(args(raw.args).map_err(|e| (Some(id), e))?),
            "agents.list" => Op::AgentsList(args(raw.args).map_err(|e| (Some(id), e))?),
            "tasks.list" => Op::TasksList(args(raw.args).map_err(|e| (Some(id), e))?),
            "tasks.add" => Op::TasksAdd(args(raw.args).map_err(|e| (Some(id), e))?),
            "tasks.cancel" => Op::TasksCancel(args(raw.args).map_err(|e| (Some(id), e))?),
            "tasks.requeue" => Op::TasksRequeue(args(raw.args).map_err(|e| (Some(id), e))?),
            "tasks.reopen" => Op::TasksReopen(args(raw.args).map_err(|e| (Some(id), e))?),
            "approvals.list" => Op::ApprovalsList(args(raw.args).map_err(|e| (Some(id), e))?),
            "notices.list" => Op::NoticesList(args(raw.args).map_err(|e| (Some(id), e))?),
            "approvals.decide" => Op::ApprovalsDecide(args(raw.args).map_err(|e| (Some(id), e))?),
            "audit.query" => Op::AuditQuery(args(raw.args).map_err(|e| (Some(id), e))?),
            "network.list" => Op::NetworkList(args(raw.args).map_err(|e| (Some(id), e))?),
            "network.allow" => Op::NetworkAllow(args(raw.args).map_err(|e| (Some(id), e))?),
            "network.remove" => Op::NetworkRemove(args(raw.args).map_err(|e| (Some(id), e))?),
            "network.pause" => Op::NetworkPause(args(raw.args).map_err(|e| (Some(id), e))?),
            "packages.list" => Op::PackagesList(args(raw.args).map_err(|e| (Some(id), e))?),
            "packages.allow" => Op::PackagesAllow(args(raw.args).map_err(|e| (Some(id), e))?),
            "packages.info" => Op::PackagesInfo(args(raw.args).map_err(|e| (Some(id), e))?),
            "packages.remove" => Op::PackagesRemove(args(raw.args).map_err(|e| (Some(id), e))?),
            "packages.pause" => Op::PackagesPause(args(raw.args).map_err(|e| (Some(id), e))?),
            "secrets.status" => Op::SecretsStatus(args(raw.args).map_err(|e| (Some(id), e))?),
            "access.get" => Op::AccessGet(args(raw.args).map_err(|e| (Some(id), e))?),
            "version" => Op::Version(args(raw.args).map_err(|e| (Some(id), e))?),
            "config.get" => Op::ConfigGet(args(raw.args).map_err(|e| (Some(id), e))?),
            "config.set" => Op::ConfigSet(args(raw.args).map_err(|e| (Some(id), e))?),
            "config.check" => Op::ConfigCheck(args(raw.args).map_err(|e| (Some(id), e))?),
            "terms.get" => Op::TermsGet(args(raw.args).map_err(|e| (Some(id), e))?),
            "config.cancel" => Op::ConfigCancel(args(raw.args).map_err(|e| (Some(id), e))?),
            "secrets.set" => Op::SecretsSet(args(raw.args).map_err(|e| (Some(id), e))?),
            "secrets.copy" => Op::SecretsCopy(args(raw.args).map_err(|e| (Some(id), e))?),
            "csp.report" => Op::CspReport(args(raw.args).map_err(|e| (Some(id), e))?),
            "login.failed" => Op::LoginFailed(args(raw.args).map_err(|e| (Some(id), e))?),
            "system.stats" => Op::SystemStats(args(raw.args).map_err(|e| (Some(id), e))?),
            "agents.usage" => Op::AgentsUsage(args(raw.args).map_err(|e| (Some(id), e))?),
            "tasks.detail" => Op::TasksDetail(args(raw.args).map_err(|e| (Some(id), e))?),
            "auto.status" => Op::AutoStatus(args(raw.args).map_err(|e| (Some(id), e))?),
            "agents.get" => Op::AgentsGet(args(raw.args).map_err(|e| (Some(id), e))?),
            "agents.remote_chat" => Op::AgentsRemoteChat(args(raw.args).map_err(|e| (Some(id), e))?),
            "agents.save" => Op::AgentsSave(args(raw.args).map_err(|e| (Some(id), e))?),
            "agents.file" => Op::AgentsFile(args(raw.args).map_err(|e| (Some(id), e))?),
            "environments.list" => Op::EnvironmentsList(args(raw.args).map_err(|e| (Some(id), e))?),
            "environments.save" => Op::EnvironmentsSave(args(raw.args).map_err(|e| (Some(id), e))?),
            "environments.delete" => Op::EnvironmentsDelete(args(raw.args).map_err(|e| (Some(id), e))?),
            "agents.delete" => Op::AgentsDelete(args(raw.args).map_err(|e| (Some(id), e))?),
            "agents.lesson_remove" => Op::AgentsLessonRemove(args(raw.args).map_err(|e| (Some(id), e))?),
            "agents.memories" => Op::AgentsMemories(args(raw.args).map_err(|e| (Some(id), e))?),
            "agents.memory" => Op::AgentsMemory(args(raw.args).map_err(|e| (Some(id), e))?),
            "agents.memory_save" => Op::AgentsMemorySave(args(raw.args).map_err(|e| (Some(id), e))?),
            "agents.memory_delete" => Op::AgentsMemoryDelete(args(raw.args).map_err(|e| (Some(id), e))?),
            "agents.memory_backup" => Op::AgentsMemoryBackup(args(raw.args).map_err(|e| (Some(id), e))?),
            "environments.rename" => Op::EnvironmentsRename(args(raw.args).map_err(|e| (Some(id), e))?),
            "agents.rename" => Op::AgentsRename(args(raw.args).map_err(|e| (Some(id), e))?),
            "tasks.mr" => Op::TasksMr(args(raw.args).map_err(|e| (Some(id), e))?),
            "tasks.dispatch" => Op::TasksDispatch(args(raw.args).map_err(|e| (Some(id), e))?),
            "tasks.transfer" => Op::TasksTransfer(args(raw.args).map_err(|e| (Some(id), e))?),
            "tasks.answer" => Op::TasksAnswer(args(raw.args).map_err(|e| (Some(id), e))?),
            "mirrors.list" => Op::MirrorsList(args(raw.args).map_err(|e| (Some(id), e))?),
            "claude.get" => Op::ClaudeGet(args(raw.args).map_err(|e| (Some(id), e))?),
            "claude.set" => Op::ClaudeSet(args(raw.args).map_err(|e| (Some(id), e))?),
            "claude.add" => Op::ClaudeAdd(args(raw.args).map_err(|e| (Some(id), e))?),
            "claude.add_confirm" => Op::ClaudeAddConfirm(args(raw.args).map_err(|e| (Some(id), e))?),
            "claude.remove" => Op::ClaudeRemove(args(raw.args).map_err(|e| (Some(id), e))?),
            "claude.update" => Op::ClaudeUpdate(args(raw.args).map_err(|e| (Some(id), e))?),
            "claude.market_add" => Op::MarketAdd(args(raw.args).map_err(|e| (Some(id), e))?),
            "claude.market_remove" => Op::MarketRemove(args(raw.args).map_err(|e| (Some(id), e))?),
            "claude.market_browse" => Op::MarketBrowse(args(raw.args).map_err(|e| (Some(id), e))?),
            "ssh.scan" => Op::SshScan(args(raw.args).map_err(|e| (Some(id), e))?),
            "ssh.add" => Op::SshAdd(args(raw.args).map_err(|e| (Some(id), e))?),
            "ssh.edit" => Op::SshEdit(args(raw.args).map_err(|e| (Some(id), e))?),
            "ssh.remove" => Op::SshRemove(args(raw.args).map_err(|e| (Some(id), e))?),
            "ssh.pause" => Op::SshPause(args(raw.args).map_err(|e| (Some(id), e))?),
            "env_secrets.set" => Op::EnvSecretsSet(args(raw.args).map_err(|e| (Some(id), e))?),
            "env_secrets.unset" => Op::EnvSecretsUnset(args(raw.args).map_err(|e| (Some(id), e))?),
            "env_secrets.pause" => Op::EnvSecretsPause(args(raw.args).map_err(|e| (Some(id), e))?),
            "env_secret_files.set" => Op::EnvSecretFilesSet(args(raw.args).map_err(|e| (Some(id), e))?),
            "env_secret_files.unset" => Op::EnvSecretFilesUnset(args(raw.args).map_err(|e| (Some(id), e))?),
            "env_secret_files.pause" => Op::EnvSecretFilesPause(args(raw.args).map_err(|e| (Some(id), e))?),
            "env_secret_files.inspect" => Op::EnvSecretFilesInspect(args(raw.args).map_err(|e| (Some(id), e))?),
            "mcp.add" => Op::McpAdd(args(raw.args).map_err(|e| (Some(id), e))?),
            "mcp.remove" => Op::McpRemove(args(raw.args).map_err(|e| (Some(id), e))?),
            "environments.claude_set" => Op::EnvClaudeSet(args(raw.args).map_err(|e| (Some(id), e))?),
            "environments.claude_edit" => Op::EnvClaudeEdit(args(raw.args).map_err(|e| (Some(id), e))?),
            "environments.claude_edit_stop" => Op::EnvClaudeEditStop(args(raw.args).map_err(|e| (Some(id), e))?),
            "environments.claude_review" => Op::EnvClaudeReview(args(raw.args).map_err(|e| (Some(id), e))?),
            "environments.components_set" => Op::EnvComponentsSet(args(raw.args).map_err(|e| (Some(id), e))?),
            "environments.component_versions" => Op::EnvComponentVersions(args(raw.args).map_err(|e| (Some(id), e))?),
            "environments.components_check" => Op::EnvComponentsCheck(args(raw.args).map_err(|e| (Some(id), e))?),
            "system.apply" => Op::SystemApply(args(raw.args).map_err(|e| (Some(id), e))?),
            "system.update_claude" => Op::SystemUpdateClaude(args(raw.args).map_err(|e| (Some(id), e))?),
            "system.restart" => Op::SystemRestart(args(raw.args).map_err(|e| (Some(id), e))?),
            "system.restart_status" => Op::SystemRestartStatus(args(raw.args).map_err(|e| (Some(id), e))?),
            "forward.list" => Op::ForwardList(args(raw.args).map_err(|e| (Some(id), e))?),
            "forward.ports" => Op::ForwardPorts(args(raw.args).map_err(|e| (Some(id), e))?),
            "forward.start" => Op::ForwardStart(args(raw.args).map_err(|e| (Some(id), e))?),
            "forward.db" => Op::ForwardDb(args(raw.args).map_err(|e| (Some(id), e))?),
            "forward.stop" => Op::ForwardStop(args(raw.args).map_err(|e| (Some(id), e))?),
            "audit.summary" => Op::AuditSummary(args(raw.args).map_err(|e| (Some(id), e))?),
            "audit.records" => Op::AuditRecords(args(raw.args).map_err(|e| (Some(id), e))?),
            "audit.host" => Op::AuditHost(args(raw.args).map_err(|e| (Some(id), e))?),
            "pending.list" => Op::PendingList(args(raw.args).map_err(|e| (Some(id), e))?),
            "logs.get" => Op::LogsGet(args(raw.args).map_err(|e| (Some(id), e))?),
            "learn.status" => Op::LearnStatus(args(raw.args).map_err(|e| (Some(id), e))?),
            "learn.start" => Op::LearnStart(args(raw.args).map_err(|e| (Some(id), e))?),
            "learn.stop" => Op::LearnStop(args(raw.args).map_err(|e| (Some(id), e))?),
            "learn.review" => Op::LearnReview(args(raw.args).map_err(|e| (Some(id), e))?),
            "learn.apply" => Op::LearnApply(args(raw.args).map_err(|e| (Some(id), e))?),
            "session.login" => Op::SessionLogin(args(raw.args).map_err(|e| (Some(id), e))?),
            "session.logout" => Op::SessionLogout(args(raw.args).map_err(|e| (Some(id), e))?),
            "web.view" => Op::WebView(args(raw.args).map_err(|e| (Some(id), e))?),
            "web.suppressed" => Op::WebSuppressed(args(raw.args).map_err(|e| (Some(id), e))?),
            "quota.get" => Op::QuotaGet(args(raw.args).map_err(|e| (Some(id), e))?),
            "dashboard.get" => Op::DashboardGet(args(raw.args).map_err(|e| (Some(id), e))?),
            "usage.get" => Op::UsageGet(args(raw.args).map_err(|e| (Some(id), e))?),
            "usage.session" => Op::UsageSession(args(raw.args).map_err(|e| (Some(id), e))?),
            "decoy.ack" => Op::DecoyAck(args(raw.args).map_err(|e| (Some(id), e))?),
            "tasks.drafts" => Op::TasksDrafts(args(raw.args).map_err(|e| (Some(id), e))?),
            "tasks.draft_publish" => Op::TasksDraftPublish(args(raw.args).map_err(|e| (Some(id), e))?),
            "tasks.draft_delete" => Op::TasksDraftDelete(args(raw.args).map_err(|e| (Some(id), e))?),
            "approvals.reply" => Op::ApprovalsReply(args(raw.args).map_err(|e| (Some(id), e))?),
            "approvals.text" => Op::ApprovalsText(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.list" => Op::ChatsList(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.events" => Op::ChatsEvents(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.diff" => Op::ChatsDiff(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.image" => Op::ChatsImage(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.file" => Op::ChatsFile(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.files" => Op::ChatsFiles(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.file_read" => Op::ChatsFileRead(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.file_open" => Op::ChatsFileOpen(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.jobs" => Op::ChatsJobs(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.job_log" => Op::ChatsJobLog(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.job_stop" => Op::ChatsJobStop(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.browser" => Op::ChatsBrowser(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.browser_hold" => Op::ChatsBrowserHold(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.browser_go" => Op::ChatsBrowserGo(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.browser_elements" => Op::ChatsBrowserElements(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.artifacts" => Op::ChatsArtifacts(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.artifact" => Op::ChatsArtifact(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.artifact_open" => Op::ChatsArtifactOpen(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.browser_input" => Op::ChatsBrowserInput(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.threads" => Op::ChatsThreads(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.start" => Op::ChatsStart(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.send" => Op::ChatsSend(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.stop" => Op::ChatsStop(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.resume_now" => Op::ChatsResumeNow(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.resume_cancel" => Op::ChatsResumeCancel(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.unsend" => Op::ChatsUnsend(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.close" => Op::ChatsClose(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.reopen" => Op::ChatsReopen(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.rename" => Op::ChatsRename(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.model" => Op::ChatsModel(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.permit" => Op::ChatsPermit(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.unqueue" => Op::ChatsUnqueue(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.send_now" => Op::ChatsSendNow(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.commands" => Op::ChatsCommands(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.upload" => Op::ChatsUpload(args(raw.args).map_err(|e| (Some(id), e))?),
            "chats.upload_read" => Op::ChatsUploadRead(args(raw.args).map_err(|e| (Some(id), e))?),
            "schedules.list" => Op::SchedulesList(args(raw.args).map_err(|e| (Some(id), e))?),
            "schedules.save" => Op::SchedulesSave(args(raw.args).map_err(|e| (Some(id), e))?),
            "schedules.act" => Op::SchedulesAct(args(raw.args).map_err(|e| (Some(id), e))?),
            "flows.list" => Op::FlowsList(args(raw.args).map_err(|e| (Some(id), e))?),
            "flows.get" => Op::FlowsGet(args(raw.args).map_err(|e| (Some(id), e))?),
            "flows.run" => Op::FlowsRun(args(raw.args).map_err(|e| (Some(id), e))?),
            "flows.save" => Op::FlowsSave(args(raw.args).map_err(|e| (Some(id), e))?),
            "flows.remove" => Op::FlowsRemove(args(raw.args).map_err(|e| (Some(id), e))?),
            "flows.versions" => Op::FlowsVersions(args(raw.args).map_err(|e| (Some(id), e))?),
            "flows.restore" => Op::FlowsRestore(args(raw.args).map_err(|e| (Some(id), e))?),
            "flows.start" => Op::FlowsStart(args(raw.args).map_err(|e| (Some(id), e))?),
            "flows.act" => Op::FlowsAct(args(raw.args).map_err(|e| (Some(id), e))?),
            "lobby.list" => Op::LobbyList(args(raw.args).map_err(|e| (Some(id), e))?),
            "lobby.send" => Op::LobbySend(args(raw.args).map_err(|e| (Some(id), e))?),
            "lobby.act" => Op::LobbyAct(args(raw.args).map_err(|e| (Some(id), e))?),
            "restored.decide" => Op::RestoredDecide(args(raw.args).map_err(|e| (Some(id), e))?),
            "restored.list" => Op::RestoredList(args(raw.args).map_err(|e| (Some(id), e))?),
            "memories.list" => Op::MemoriesList(args(raw.args).map_err(|e| (Some(id), e))?),
            "memories.decide" => Op::MemoriesDecide(args(raw.args).map_err(|e| (Some(id), e))?),
            "db.pair" => Op::DbPair(args(raw.args).map_err(|e| (Some(id), e))?),
            "db.pair_act" => Op::DbPairAct(args(raw.args).map_err(|e| (Some(id), e))?),
            "confirmations.list" => Op::ConfirmationsList(args(raw.args).map_err(|e| (Some(id), e))?),
            "confirmations.context" => Op::ConfirmationsContext(args(raw.args).map_err(|e| (Some(id), e))?),
            "confirmations.act" => Op::ConfirmationsAct(args(raw.args).map_err(|e| (Some(id), e))?),
            "confirmations.change" => Op::ConfirmationsChange(args(raw.args).map_err(|e| (Some(id), e))?),
            "reviews.list" => Op::ReviewsList(args(raw.args).map_err(|e| (Some(id), e))?),
            "reviews.context" => Op::ReviewsContext(args(raw.args).map_err(|e| (Some(id), e))?),
            "reviews.decide" => Op::ReviewsDecide(args(raw.args).map_err(|e| (Some(id), e))?),
            "reviews.submit" => Op::ReviewsSubmit(args(raw.args).map_err(|e| (Some(id), e))?),
            "upstreams.list" => Op::UpstreamsList(args(raw.args).map_err(|e| (Some(id), e))?),
            "upstreams.add" => Op::UpstreamsAdd(args(raw.args).map_err(|e| (Some(id), e))?),
            "upstreams.remove" => Op::UpstreamsRemove(args(raw.args).map_err(|e| (Some(id), e))?),
            "upstreams.order" => Op::UpstreamsOrder(args(raw.args).map_err(|e| (Some(id), e))?),
            "upstreams.redirect" => Op::UpstreamsRedirect(args(raw.args).map_err(|e| (Some(id), e))?),
            "upstreams.credential" => Op::UpstreamsCredential(args(raw.args).map_err(|e| (Some(id), e))?),
            "permissions.list" => Op::PermissionsList(args(raw.args).map_err(|e| (Some(id), e))?),
            "permissions.set" => Op::PermissionsSet(args(raw.args).map_err(|e| (Some(id), e))?),
            "tool_scan.list" => Op::ToolScanList(args(raw.args).map_err(|e| (Some(id), e))?),
            "tool_scan.save" => Op::ToolScanSave(args(raw.args).map_err(|e| (Some(id), e))?),
            "tool_scan.remove" => Op::ToolScanRemove(args(raw.args).map_err(|e| (Some(id), e))?),
            "tool_scan.release" => Op::ToolScanRelease(args(raw.args).map_err(|e| (Some(id), e))?),
            "tool_scan.try" => Op::ToolScanTry(args(raw.args).map_err(|e| (Some(id), e))?),
            "repos.remove" => Op::ReposRemove(args(raw.args).map_err(|e| (Some(id), e))?),
            "mirrors.delete" => Op::MirrorsDelete(args(raw.args).map_err(|e| (Some(id), e))?),
            "cleanup.status" => Op::CleanupStatus(args(raw.args).map_err(|e| (Some(id), e))?),
            "cleanup.run" => Op::CleanupRun(args(raw.args).map_err(|e| (Some(id), e))?),
            "migrations.list" => Op::MigrationsList(args(raw.args).map_err(|e| (Some(id), e))?),
            "migrations.apply" => Op::MigrationsApply(args(raw.args).map_err(|e| (Some(id), e))?),
            "gitlab.list" => {
                let a: crate::gitlab::GitLabList = args(raw.args).map_err(|e| (Some(id), e))?;
                a.check().map_err(|e| (Some(id), e))?;
                Op::GitLabList(a)
            }
            "gitlab.item" => {
                let a: crate::gitlab::GitLabItem = args(raw.args).map_err(|e| (Some(id), e))?;
                a.check().map_err(|e| (Some(id), e))?;
                Op::GitLabItem(a)
            }
            "gitlab.milestones" => Op::GitLabMilestones(args(raw.args).map_err(|e| (Some(id), e))?),
            "gitlab.mine" => Op::GitLabMine(args(raw.args).map_err(|e| (Some(id), e))?),
            "gitlab.watch_list" => Op::GitLabWatchList(args(raw.args).map_err(|e| (Some(id), e))?),
            "gitlab.update" => Op::GitLabUpdate(args(raw.args).map_err(|e| (Some(id), e))?),
            "gitlab.watch" => Op::GitLabWatch(args(raw.args).map_err(|e| (Some(id), e))?),
            "gitlab.seen" => Op::GitLabSeen(args(raw.args).map_err(|e| (Some(id), e))?),
            _ => {
                return Err((
                    Some(id),
                    Invalid {
                        field: "op",
                        reason: "not allowed",
                    },
                ));
            }
        };
        Ok(Request {
            id,
            actor: raw.actor,
            host: raw.host,
            op,
        })
    }

    pub fn to_line(&self) -> String {
        let mut v = serde_json::json!({
            "id": self.id,
            "op": self.op.name(),
            "actor": self.actor.as_str(),
            "args": self.op.args_json(),
        });
        if let Some(h) = &self.host {
            v["host"] = h.as_str().into();
        }
        v.to_string()
    }
}

/// 一個 op 能不能由另一台主機的 uran 送來 ([`Op::from_host`])
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FromHost {
    Allowed,
    /// 改設定、白名單、Agent 或 Environment 的內容：那台的設定跟著這一台時才行，而且只有各台自己的 ([`Op::followed`])
    Settings,
    /// 秘密與金鑰：那台的設定跟著這一台時才行；只能寫入，沒有讀出值的 op
    Keys,
    /// WebUI 自己的事件 (登入、查看)：每台只記自己的；在這台電腦開啟檔案
    WebOnly,
}

/// core 的回覆
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

// ---- 結果 (core 產生，titania 嚴格解析) ----

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ServiceView {
    pub name: String,
    /// `running`、`stopped`、`missing`
    pub state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct TaskCounts {
    pub queued: u64,
    pub claimed: u64,
    pub done_today: u64,
    pub failed_today: u64,
}

/// 各台自己的設定，不跟著別台：依機器而定的，與連到外部服務的身分
pub const OWN_KEYS: [&str; 30] = [
    "engine",
    "auto_restart",
    "workspace",
    "updates.check",
    "backup.enabled",
    "backup.agent_files",
    "cleanup.package_cache_days",
    "cleanup.package_cache_min_gb",
    "cleanup.build_cache_days",
    "cleanup.tmp_days",
    "cleanup.trim_days",
    "agent.memory",
    "agent.cpus",
    "agent.prevent_sleep",
    "agent.vm_cache",
    "db.forward",
    "gitlab.enabled",
    "gitlab.url",
    "github.enabled",
    "github.app_id",
    "web.enabled",
    "web.port",
    "web.hostname",
    "web.dev_port",
    "web.user",
    "web.new_chat_agent",
    "web.search",
    "web.idle_minutes",
    "web.max_hours",
    "web.text_app",
];

pub fn own_key(key: &str) -> bool {
    OWN_KEYS.contains(&key)
}

/// 加入的一台主機 (`hosts.list`)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HostView {
    pub name: String,
    /// `帳號@主機:port`
    pub destination: String,
    /// `connecting`、`connected`、`failed`、`version` (兩邊的協定不同)
    pub state: String,
    /// 那一台的 uran 版本 (`connected`、`version`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uran: Option<String>,
    /// 連不上的原因 (`failed`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// 它的設定跟著這一台 (那一台以 `uran host allow --follow` 允許；`connected`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow: Option<FollowView>,
    /// 它的備份存一份到這一台的情況
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<crate::backup::BackupView>,
    /// `connected`：連上的時間；其他：斷線的時間 (沒有連上過時為開始連線的時間)
    #[serde(default)]
    pub since_ms: i64,
    /// 下次重試的時間；正在連線或已連上時沒有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_ms: Option<i64>,
    /// 最近一次來回的時間 (`connected`；每 20 秒量一次)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u32>,
    /// 最近確認設定已跟上的時間 (`follow`)，每分鐘最多更新一次
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synced_ms: Option<i64>,
    /// 等它連上才送出的訊息：Agent 之間的通知與交接
    #[serde(default)]
    pub unsent: u32,
    /// 和這一台同步記憶的情況 (設定跟著這一台的)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<crate::backup::MemorySync>,
    /// 它的對外網路由這台提供 (`uran host egress`)：另外只給它的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub egress: Option<Vec<String>>,
}

/// `hosts.servers`：Agent 分享給其他主機的一個 server
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ServerView {
    pub id: String,
    /// 其他主機的為 `<主機>:<Agent>`
    pub from: String,
    pub to: String,
    pub environment: String,
    pub port: u16,
    /// 對方的容器內以 `localhost` 的這個 port 連
    pub local: u16,
    pub expires_ms: i64,
}

/// 設定跟著這一台的主機目前的狀況
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FollowView {
    /// 目前的設定已經寫進那一台；`false` 為正在送，或 `problem`
    pub done: bool,
    /// 寫不進去的原因 (會再試)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// 還要等重啟才生效
    #[serde(default)]
    pub restart: bool,
    /// 這裡已刪除，但那一台還不能刪的 (原因)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<String>,
    /// 那一台以加密存放 Secret 與金鑰 (`uran encrypt on`)；還不知道時沒有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypted: Option<bool>,
    /// 設定用到、但那一台還沒有值的 Secret 與金鑰
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<FollowMissing>,
    /// 那一台另外允許的 (核准它的 Agent 請求時加入)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extras: Vec<FollowExtra>,
    /// 只在那一台的 Agent、Environment (開始跟著之前就有的)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<String>,
    /// 對外網路經這台時，那一台允許、但這裡不會放行的 (網域或 `host:port`)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outside: Vec<String>,
    /// 對外網路經這台時：有 Agent 在工作 (這台休眠它就斷網)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub working: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FollowMissing {
    pub kind: MissingKind,
    /// Environment 的 Secret、檔案與 SSH key 所屬的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
    pub name: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MissingKind {
    EnvSecret,
    EnvSecretFile,
    Registry,
    Ssh,
}

/// 一項另外允許的；`environment` 省略為全域的清單
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FollowExtra {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<Name>,
    pub kind: ExtraKind,
    pub value: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum ExtraKind {
    Domain,
    Npm,
    Nuget,
    Pypi,
    Forward,
    Component,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StatusView {
    pub services: Vec<ServiceView>,
    pub tasks: TaskCounts,
    pub approvals_pending: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TaskView {
    pub id: u64,
    pub title: String,
    pub body: String,
    /// `queued`、`claimed`、`done`、`failed`、`cancelled`
    pub status: String,
    pub source: String,
    pub agent: Option<String>,
    pub untrusted: bool,
    pub created: String,
    pub updated: String,
    /// agent 寫的結果或失敗原因 (遮蔽秘密、截斷)；沒有時為 `None`
    #[serde(default)]
    pub result: Option<String>,
    /// 等待回答的提問 (`ask_human`)
    #[serde(default)]
    pub question: Option<QuestionView>,
    /// 執行它的對話 (Thread 的任務)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    /// 開這段 Thread 的對話 (主對話) 的標題 (已遮蔽)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_title: Option<String>,
    /// 父任務 (開這段 Thread 的對話也是 Thread 時，它的任務)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<u64>,
    /// `queued` 的任務指定給哪個 Agent (只有它能開始)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    /// 保留中 (不能開始) 的任務在等什麼：`checking` (向 GitLab 確認項目)、`answer` (使用者的回答)、`approval` (核准)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct QuestionView {
    pub id: u64,
    pub agent: String,
    pub text: String,
    pub asked: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ApprovalView {
    pub id: u64,
    pub action: String,
    pub agent: String,
    pub task_id: u64,
    pub summary: String,
    /// `pending`、`approved`、`denied`、`used`、`expired`
    pub status: String,
    pub created: String,
    pub expires: String,
    /// 核准者：`user`、`auto` (權限模式)、`agent:<名稱>` (主對話)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_by: Option<String>,
    /// 摘要沒有列出全部：核准前以 `approvals.text` 看全文
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
    /// 請求它的對話 (找得到時)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    /// 主對話正在決定：只在請求它的對話顯示，不計數、不通知
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub with_parent: bool,
}

/// 通知 (`notices.list`)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NoticeView {
    pub id: u64,
    pub created: String,
    pub agent: String,
    /// `action`、`rule`、`parent`、`grant`、`agent` (Agent 以 `notify_user` 發的) 等
    pub kind: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<u64>,
    /// 相關核准目前的狀態 (主對話的核准在 `pending` 時可取消)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_status: Option<String>,
    /// 主對話的核准生效的時間 (epoch ms)；不會自動生效的通知為 `null`
    #[serde(default)]
    pub due_ms: Option<i64>,
    /// Agent 發的通知所屬的對話 (終端機的 session 沒有) 與標題
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_title: Option<String>,
    /// 發的時候處理過不受信任的內容：瀏覽器通知不顯示內容
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untrusted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AgentView {
    pub name: String,
    /// `waiting` (有待核准)、`working` (有 claim 的任務且有執行中的 session)、`session` (開著 `uran agent` session)、
    /// `off` (沒有 session；claim 中的任務沒有執行中的 session 時 `stuck_task` 為那個任務)
    pub state: String,
    pub task_id: Option<u64>,
    pub task_title: Option<String>,
    #[serde(default)]
    pub environment: String,
    #[serde(default)]
    pub sessions: u32,
    #[serde(default)]
    pub stuck_task: Option<u64>,
    /// 設定內的 Agent；`false` 是已從設定移除、但還有 session 或 claim 中任務的名稱 (不可進入詳情)
    #[serde(default)]
    pub configured: bool,
    /// 頭像的圖示 (`agents::AGENT_ICONS`)；`None` 為名稱的第一個字
    #[serde(default)]
    pub icon: Option<String>,
    /// 頭像的顏色 (`agents::AGENT_COLORS`)；`None` 為由名稱決定
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// 頭像只有圖示、沒有底色
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub icon_only: bool,
    /// 工作模式 (`agents::MODES`)；空為只有對話 (`configured: false` 時一律空)。工作模式總覽與「有沒有 Agent 開任務佇列」都看這個
    #[serde(default)]
    pub modes: Vec<String>,
    /// 開了 `coordinate` 時可指揮的其他 Agent：空為只有自己，`["*"]` 為全部
    #[serde(default)]
    pub coordinates: Vec<String>,
    /// Thread 最多幾層 (1..=3)
    #[serde(default = "one_u8")]
    pub thread_depth: u8,
    /// effort (`agents::EFFORTS`)；`None` 為 Claude Code 的預設
    #[serde(default)]
    pub effort: Option<String>,
    /// 開了遠端控制 (`agents.<名稱>.remote`) 時的狀態
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<crate::agents::RemoteView>,
}

fn one_u8() -> u8 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AuditEntry {
    pub ts: String,
    pub event: String,
    /// 其他欄位 (`key=value`，已遮蔽秘密)
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AuditPage {
    pub entries: Vec<AuditEntry>,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NetworkEntry {
    /// 清單上的原樣 (含子網域時以 `.` 開頭)
    pub domain: String,
    pub include_subdomains: bool,
    /// 暫停中 (留在清單上，egress 不允許)
    #[serde(default)]
    pub paused: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PackageEntry {
    pub ecosystem: Ecosystem,
    pub name: String,
    /// 暫停中 (留在清單上，Portia 不允許)
    #[serde(default)]
    pub paused: bool,
}

/// 學習模式學到的套件 (`learn.review`)：Portia 稽核的彙整
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LearnCandidate {
    pub ecosystem: Ecosystem,
    pub name: String,
    /// 下載過的版本 (最多 20 個)
    pub versions: Vec<String>,
    /// 下載次數 (所有版本)
    pub count: u64,
    pub first_ms: Option<i64>,
    pub last_ms: Option<i64>,
    /// 請求的來源 (Environment)
    pub clients: Vec<String>,
    /// 名稱與常見套件或白名單內的套件只差一點 (疑似 typosquat)：相似的那個名稱
    pub similar_to: Option<String>,
}

/// `learn.review` 的結果
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LearnReview {
    pub items: Vec<LearnCandidate>,
    /// 下載紀錄達到報表的上限：可能有套件沒有列出
    pub truncated: bool,
    /// 名稱不合法而略過的 (`<ecosystem> "<名稱>"`，最多 50 個)
    pub skipped: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VersionView {
    pub uran: String,
    /// 以下取自執行中的 agent 容器；容器沒在執行或格式不符時為 `None`
    pub claude_code: Option<String>,
    /// agent image 的建置時間 (epoch 毫秒)；image 不存在時為 `None`
    pub agent_image_built_ms: Option<i64>,
    /// 超過 `agent.image_max_age_days` 時為系統套件或 Playwright 元件 (較早的) 已安裝的天數 (與 `uran start` 的提醒同一規則)
    pub agent_image_stale_days: Option<i64>,
    /// 有新版時的版本 (`updates.check` 關閉、還沒查到或已是最新時為 `None`)。Claude Code 與 agent image 內的比，
    /// 並受 `agent.npm_min_age_days` 限制
    pub claude_code_update: Option<String>,
    /// agent image 已有的 Claude Code 比執行中的容器新：session 結束後換上
    pub claude_code_pending: Option<String>,
    pub uran_update: Option<String>,
    /// 以 Homebrew 安裝 (更新指令不同)
    pub uran_homebrew: bool,
    /// 最後一次查到版本的時間 (epoch 毫秒)
    pub updates_checked_ms: Option<i64>,
    /// 正在執行由版本頁開始的更新
    pub claude_code_updating: bool,
    /// 上次由版本頁開始的更新失敗的原因
    pub claude_code_update_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SecretView {
    pub name: String,
    pub set: bool,
    pub updated: Option<String>,
}

/// 只能在終端機改、又不在 `config.get` 的設定 (`access.get`)：畫面用來顯示值與組出指令。不含私鑰與密碼
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AccessView {
    /// 資料目錄；預設的 `~/.uran` 為 `None`
    pub home: Option<String>,
    /// WebUI 使用自備的憑證 (`uran web cert`)
    pub web_cert_custom: bool,
    /// 自備憑證的到期時間；讀不出來時為 `None`
    pub web_cert_until_ms: Option<i64>,
    /// 這台連到的主機 (`uran host add`)
    pub hosts: Vec<AccessHost>,
    /// 其他電腦可以連進來 (`uran host allow`)
    pub incoming: bool,
    /// 連進來而且取了名稱的電腦
    pub computers: Vec<AccessComputer>,
    /// 這台的設定跟著哪一把 key (fingerprint)
    pub follows: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AccessHost {
    pub name: String,
    pub destination: String,
    /// 那台的 host key；讀不出來時為 `None`
    pub fingerprint: Option<String>,
    /// 這台連過去用的公鑰，含註解；沒有 key 時為 `None`
    pub public_key: Option<String>,
    /// 那台的主對話可以指揮的這台的 Agent；`*` 為全部
    pub directs: Vec<String>,
    /// 它的對外網路由這台提供
    pub egress: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AccessComputer {
    pub name: String,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Created {
    pub id: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_can_name_a_host() {
        let line = r#"{"id":1,"op":"tasks.list","actor":"uran","args":{"all":true,"q":"","agent":""},"host":"gpu-1"}"#;
        let r = ok(line);
        assert_eq!(r.host.as_ref().map(Name::as_str), Some("gpu-1"));
        assert_eq!(Request::parse(r.to_line().as_bytes()).unwrap(), r);
        let here = ok(&line.replace(r#","host":"gpu-1""#, ""));
        assert_eq!(here.host, None);
        assert!(!here.to_line().contains("host"));
        for bad in [
            r#""GPU""#,
            r#""""#,
            r#""a/b""#,
            r#""../a""#,
            r#""a b""#,
            "1",
            "[]",
            r#"{"name":"a"}"#,
        ] {
            assert!(
                Request::parse(line.replace(r#""gpu-1""#, bad).as_bytes()).is_err(),
                "{bad}"
            );
        }
        // 參數內不能指定
        let inner = r#"{"id":1,"op":"status","actor":"uran","args":{"host":"gpu"}}"#;
        assert!(Request::parse(inner.as_bytes()).is_err());
        assert_eq!(Op::HostsList(Empty {}).from_host(), FromHost::WebOnly);
        assert_eq!(Op::HostsServers(Empty {}).from_host(), FromHost::WebOnly);
        let stop = ServerStop { id: "0".repeat(32) };
        assert_eq!(Op::HostsServerStop(stop).from_host(), FromHost::WebOnly);
        // worker 不能替自己放行
        let line =
            r#"{"id":1,"op":"hosts.egress","actor":"uran","args":{"host":"vm","value":"a.example.com","allow":true}}"#;
        assert_eq!(
            Request::parse(line.as_bytes()).unwrap().op.from_host(),
            FromHost::WebOnly
        );
        // 已存的 Secret：只有這台的 WebUI 能送出，名稱與主機照各自的規則
        let copy = |args: &str| {
            let line = format!(r#"{{"id":1,"op":"secrets.copy","actor":"uran","args":{args}}}"#);
            Request::parse(line.as_bytes())
        };
        let r = copy(r#"{"name":"github-app-key","host":"vm"}"#).unwrap();
        assert!(r.op.writes());
        assert_eq!(r.op.from_host(), FromHost::WebOnly);
        assert_eq!(Request::parse(r.to_line().as_bytes()).unwrap(), r);
        for bad in [
            r#"{"name":"db-password","host":"vm"}"#,
            r#"{"name":"web-password","host":"vm"}"#,
            r#"{"name":"host-vm","host":"vm"}"#,
            r#"{"name":"GitHub-App-Key","host":"vm"}"#,
            r#"{"name":"../github-app-key","host":"vm"}"#,
            r#"{"name":"github-app-key","host":"../vm"}"#,
            r#"{"name":"github-app-key","host":"VM"}"#,
            r#"{"name":"github-app-key","host":""}"#,
            r#"{"name":"github-app-key"}"#,
            r#"{"name":"github-app-key","host":"vm","value":"x"}"#,
        ] {
            assert!(copy(bad).is_err(), "{bad}");
        }
        let port = HostPort {
            host: Name::parse("a").unwrap(),
            port: 3000,
            local_port: None,
        };
        assert_eq!(Op::HostsPort(port).from_host(), FromHost::WebOnly);
        // 改的是對話，不是設定
        let chat = crate::chats::ChatId::parse("00000000-0000-4000-8000-000000000001").unwrap();
        let release = Op::ToolScanRelease(crate::tool_scan::ScanRelease { chat });
        assert_eq!(release.from_host(), FromHost::Allowed);
        assert!(release.writes());
    }

    fn ok(line: &str) -> Request {
        Request::parse(line.as_bytes()).unwrap_or_else(|e| panic!("{line}: {e:?}"))
    }

    fn rejected(line: &str) {
        assert!(Request::parse(line.as_bytes()).is_err(), "{line}");
    }

    /// 批次移除套件：1..=500 筆；舊格式 (單筆)、空的、重複、名稱不合規則、型別混淆、未知欄位、重複 key 都拒絕
    #[test]
    fn packages_remove_is_a_strict_batch() {
        let line = |args: &str| format!(r#"{{"id":1,"op":"packages.remove","actor":"uran","args":{args}}}"#);
        match ok(&line(
            r#"{"packages":[{"ecosystem":"npm","name":"@scope/*"},{"ecosystem":"npm","name":"react"}]}"#,
        ))
        .op
        {
            Op::PackagesRemove(a) => assert_eq!(a.packages.len(), 2),
            other => panic!("{other:?}"),
        }
        let many = |n: usize| {
            let items: Vec<String> = (0..n)
                .map(|i| format!(r#"{{"ecosystem":"npm","name":"p{i}"}}"#))
                .collect();
            format!(r#"{{"packages":[{}]}}"#, items.join(","))
        };
        ok(&line(&many(BATCH_MAX)));
        for bad in [
            many(BATCH_MAX + 1),
            r#"{"ecosystem":"npm","name":"react"}"#.into(),
            r#"{"packages":[]}"#.into(),
            r#"{"packages":[{"ecosystem":"npm","name":"react"},{"ecosystem":"npm","name":"react"}]}"#.into(),
            r#"{"packages":[{"ecosystem":"npm","name":"a b"}]}"#.into(),
            r#"{"packages":[{"ecosystem":"npm","name":"Re%61ct"}]}"#.into(),
            r#"{"packages":[{"ecosystem":"cargo","name":"serde"}]}"#.into(),
            r#"{"packages":[{"ecosystem":"npm","name":1}]}"#.into(),
            r#"{"packages":{"ecosystem":"npm","name":"react"}}"#.into(),
            r#"{"packages":[{"ecosystem":"npm","name":"react","environment":"web"}]}"#.into(),
            r#"{"packages":[{"ecosystem":"npm","name":"react"}],"all":true}"#.into(),
            r#"{"packages":[{"ecosystem":"npm","name":"react"}],"packages":[{"ecosystem":"npm","name":"vue"}]}"#.into(),
        ] {
            rejected(&line(&bad));
        }
    }

    #[test]
    fn task_list_query_is_at_most_100_characters() {
        let line = |q: &str| {
            format!(r#"{{"id":1,"op":"tasks.list","actor":"uran","args":{{"all":true,"q":"{q}","agent":""}}}}"#)
        };
        match Request::parse(line(&"字".repeat(100)).as_bytes()).unwrap().op {
            Op::TasksList(a) => assert_eq!(a.q.as_str().chars().count(), 100),
            other => panic!("{other:?}"),
        }
        rejected(&line(&"字".repeat(101)));
    }

    #[test]
    fn requests_round_trip() {
        let lines = [
            r#"{"id":1,"op":"status","actor":"uran","args":{}}"#,
            r#"{"id":2,"op":"tasks.list","actor":"uran","args":{"all":true,"q":"","agent":""}}"#,
            r#"{"id":2,"op":"tasks.list","actor":"uran","args":{"all":false,"q":"MR !34","agent":""}}"#,
            r#"{"id":3,"op":"tasks.add","actor":"uran","args":{"title":"修 bug","body":"a\nb"}}"#,
            r#"{"id":4,"op":"tasks.cancel","actor":"uran","args":{"id":12}}"#,
            r#"{"id":4,"op":"tasks.requeue","actor":"uran","args":{"id":12}}"#,
            r#"{"id":4,"op":"tasks.reopen","actor":"uran","args":{"id":12}}"#,
            r#"{"id":5,"op":"approvals.decide","actor":"uran","args":{"id":3,"approve":false}}"#,
            r#"{"id":6,"op":"audit.query","actor":"uran","args":{"source":"host","days":7,"q":"","page":1,"size":20}}"#,
            r#"{"id":7,"op":"network.allow","actor":"uran","args":{"domain":"pypi.org","include_subdomains":false}}"#,
            r#"{"id":8,"op":"packages.remove","actor":"uran","args":{"packages":[{"ecosystem":"npm","name":"react"},{"ecosystem":"pypi","name":"requests"}]}}"#,
            r#"{"id":9,"op":"csp.report","actor":"uran","args":{"directive":"script-src-elem"}}"#,
            r#"{"id":10,"op":"config.get","actor":"uran","args":{}}"#,
            r#"{"id":11,"op":"config.set","actor":"uran","args":{"changes":[{"key":"agent.memory","value":"16g"},{"key":"workspace","value":null},{"key":"gitlab.groups","value":["a/b"]},{"key":"agent.telemetry","value":false}]}}"#,
            r#"{"id":12,"op":"config.cancel","actor":"uran","args":{"key":"gitlab.url"}}"#,
            r#"{"id":13,"op":"secrets.set","actor":"uran","args":{"name":"gitlab-bot-token","value":"glpat-x"}}"#,
            r#"{"id":14,"op":"version","actor":"uran","args":{}}"#,
            r#"{"id":15,"op":"system.stats","actor":"uran","args":{}}"#,
            r#"{"id":16,"op":"agents.usage","actor":"uran","args":{}}"#,
            r#"{"id":17,"op":"tasks.detail","actor":"uran","args":{"id":3}}"#,
            r#"{"id":21,"op":"agents.get","actor":"uran","args":{"name":"main"}}"#,
            r#"{"id":21,"op":"agents.remote_chat","actor":"uran","args":{"name":"main","id":"01234567-89ab-cdef-0123-456789abcdef"}}"#,
            r#"{"id":22,"op":"environments.list","actor":"uran","args":{}}"#,
            r#"{"id":20,"op":"agents.lesson_remove","actor":"uran","args":{"name":"main","id":7}}"#,
            r#"{"id":20,"op":"agents.memories","actor":"uran","args":{"name":"main","q":"pnpm"}}"#,
            r#"{"id":20,"op":"agents.memory","actor":"uran","args":{"name":"main","file":"MEMORY.md"}}"#,
            r#"{"id":23,"op":"environments.delete","actor":"uran","args":{"name":"web"}}"#,
            r#"{"id":23,"op":"agents.delete","actor":"uran","args":{"name":"web"}}"#,
            r#"{"id":23,"op":"agents.rename","actor":"uran","args":{"name":"web","to":"dev"}}"#,
            r#"{"id":23,"op":"environments.rename","actor":"uran","args":{"name":"web","to":"dev"}}"#,
            r#"{"id":24,"op":"environments.claude_set","actor":"uran","args":{"name":"web","file":"settings","text":"{}","confirmed":false}}"#,
            r#"{"id":25,"op":"environments.claude_edit","actor":"uran","args":{"name":"web","minutes":30}}"#,
            r#"{"id":26,"op":"environments.claude_edit_stop","actor":"uran","args":{"name":"web"}}"#,
            r#"{"id":27,"op":"environments.claude_review","actor":"uran","args":{"name":"web","apply":true}}"#,
            r#"{"id":28,"op":"environments.components_set","actor":"uran","args":{"name":"web","from":[],"components":["node@26"],"update":false,"crates_io":false,"allow_recent":false}}"#,
            r#"{"id":28,"op":"environments.component_versions","actor":"uran","args":{"kind":"node"}}"#,
            r#"{"id":28,"op":"environments.components_check","actor":"uran","args":{"name":"web"}}"#,
            r#"{"id":28,"op":"system.apply","actor":"uran","args":{}}"#,
            r#"{"id":28,"op":"system.update_claude","actor":"uran","args":{}}"#,
            r#"{"id":28,"op":"system.restart","actor":"uran","args":{"action":"wait"}}"#,
            r#"{"id":28,"op":"system.restart_status","actor":"uran","args":{}}"#,
            r#"{"id":31,"op":"flows.list","actor":"uran","args":{}}"#,
            r#"{"id":31,"op":"flows.get","actor":"uran","args":{"id":1}}"#,
            r#"{"id":31,"op":"flows.run","actor":"uran","args":{"id":1}}"#,
            r#"{"id":31,"op":"flows.save","actor":"uran","args":{"name":"x","def":{"start":"a","max_runs":3,"nodes":[{"id":"a","name":"x","agents":[],"text":"","outcomes":[],"need":null,"all":false,"fresh":false,"x":0,"y":0}],"edges":[{"from":"a","to":"end","when":"yes"}]}}}"#,
            r#"{"id":31,"op":"flows.remove","actor":"uran","args":{"id":1}}"#,
            r#"{"id":31,"op":"lobby.list","actor":"uran","args":{"closed":false}}"#,
            r#"{"id":31,"op":"lobby.send","actor":"uran","args":{"agents":["main"],"text":"x"}}"#,
            r#"{"id":31,"op":"lobby.act","actor":"uran","args":{"topic":1,"do":{"action":"continue","message":1}}}"#,
            r#"{"id":31,"op":"flows.versions","actor":"uran","args":{"id":1}}"#,
            r#"{"id":31,"op":"flows.restore","actor":"uran","args":{"id":1,"rev":3,"to":2}}"#,
            r#"{"id":31,"op":"flows.start","actor":"uran","args":{"id":1,"text":"x"}}"#,
            r#"{"id":31,"op":"flows.act","actor":"uran","args":{"id":1,"do":{"action":"edit","def":{"start":"a","max_runs":3,"nodes":[{"id":"a","name":"x","agents":[],"text":"","outcomes":[],"need":null,"all":false,"fresh":false,"x":0,"y":0}],"edges":[{"from":"a","to":"end","when":"yes"}]},"rev":"0123456789abcdef"}}}"#,
            r#"{"id":29,"op":"chats.resume_now","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef"}}"#,
            r#"{"id":30,"op":"chats.resume_cancel","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef"}}"#,
            r#"{"id":30,"op":"chats.unsend","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","work":7}}"#,
            r#"{"id":30,"op":"hosts.servers","actor":"uran","args":{}}"#,
            r#"{"id":30,"op":"hosts.server_stop","actor":"uran","args":{"id":"0123456789abcdef0123456789abcdef"}}"#,
            r#"{"id":30,"op":"hosts.egress","actor":"uran","args":{"host":"vm","value":"git.corp.example:22","allow":true}}"#,
            r#"{"id":24,"op":"tasks.transfer","actor":"uran","args":{"id":3,"to":"main"}}"#,
            r#"{"id":24,"op":"tasks.answer","actor":"uran","args":{"question_id":3,"text":"use postgres"}}"#,
            r#"{"id":25,"op":"mirrors.list","actor":"uran","args":{}}"#,
            r#"{"id":25,"op":"cleanup.status","actor":"uran","args":{}}"#,
            r#"{"id":26,"op":"claude.get","actor":"uran","args":{}}"#,
            r#"{"id":27,"op":"forward.stop","actor":"uran","args":{"port":3000}}"#,
            r#"{"id":27,"op":"mirrors.delete","actor":"uran","args":{"project_id":7}}"#,
            r#"{"id":27,"op":"cleanup.run","actor":"uran","args":{"item":"package_cache"}}"#,
            r#"{"id":28,"op":"chats.unqueue","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","queue_id":3}}"#,
            r#"{"id":281,"op":"chats.send_now","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","queue_id":3}}"#,
            r#"{"id":288,"op":"chats.jobs","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef"}}"#,
            r#"{"id":289,"op":"chats.job_log","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","name":"dev-server","lines":500}}"#,
            r#"{"id":290,"op":"chats.job_stop","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","name":"web","pid":42,"start":9007199254740991}}"#,
            r#"{"id":291,"op":"chats.job_stop","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","pid":42,"start":1}}"#,
            r#"{"id":282,"op":"chats.commands","actor":"uran","args":{"agent":"main"}}"#,
            r#"{"id":284,"op":"chats.upload","actor":"uran","args":{"agent":"main","name":"a.png","bytes":3,"offset":0,"data":"QUJD"}}"#,
            r#"{"id":285,"op":"chats.upload","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","offset":3,"data":"QUJD"}}"#,
            r#"{"id":290,"op":"chats.browser_go","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","site":"5173/a","phone":true}}"#,
            r#"{"id":291,"op":"chats.browser_elements","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef"}}"#,
            r#"{"id":292,"op":"chats.artifacts","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef"}}"#,
            r#"{"id":293,"op":"chats.artifact","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","version":1,"part":0}}"#,
            r#"{"id":286,"op":"chats.upload_read","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","part":0}}"#,
            r#"{"id":287,"op":"chats.send","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","files":["01234567-89ab-cdef-0123-456789abcdef"]}}"#,
            r#"{"id":287,"op":"chats.send","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","text":"x","reply":12}}"#,
            r#"{"id":283,"op":"chats.send","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","text":"hi","now":true,"request":"11234567-89ab-cdef-0123-456789abcdef"}}"#,
            r#"{"id":20,"op":"audit.summary","actor":"uran","args":{"days":7}}"#,
            r#"{"id":21,"op":"audit.records","actor":"uran","args":{"kind":"hosts","days":7,"q":"","agent":"","outcome":"all","page":1,"size":20}}"#,
            r#"{"id":22,"op":"audit.host","actor":"uran","args":{"days":7,"q":"","category":"main","origin":"all","event":"","page":1,"size":20}}"#,
            r#"{"id":23,"op":"pending.list","actor":"uran","args":{}}"#,
            r#"{"id":24,"op":"logs.get","actor":"uran","args":{"service":"tasks","lines":100}}"#,
            r#"{"id":25,"op":"learn.start","actor":"uran","args":{"minutes":10}}"#,
            r#"{"id":26,"op":"learn.apply","actor":"uran","args":{"packages":[{"ecosystem":"pypi","name":"requests"}]}}"#,
            r#"{"id":27,"op":"session.logout","actor":"uran","args":{"reason":"idle","count":1}}"#,
            r#"{"id":28,"op":"web.view","actor":"uran","args":{"path":"/api/tasks","query":"status=all"}}"#,
            r#"{"id":29,"op":"session.login","actor":"uran","args":{}}"#,
            r#"{"id":30,"op":"learn.review","actor":"uran","args":{}}"#,
            r#"{"id":32,"op":"web.suppressed","actor":"uran","args":{"logins":1,"logouts":2,"views":3}}"#,
            r#"{"id":33,"op":"session.logout","actor":"uran","args":{"reason":"evicted","count":2}}"#,
            r#"{"id":34,"op":"quota.get","actor":"uran","args":{}}"#,
            r#"{"id":35,"op":"dashboard.get","actor":"uran","args":{"range":"1h"}}"#,
            r#"{"id":36,"op":"dashboard.get","actor":"uran","args":{"range":"7d"}}"#,
            r#"{"id":36,"op":"usage.get","actor":"uran","args":{"range":"5h","agent":"","tool":""}}"#,
            r#"{"id":36,"op":"usage.session","actor":"uran","args":{"agent":"dev","session":"2926dd8c-1234"}}"#,
            r#"{"id":37,"op":"decoy.ack","actor":"uran","args":{"name":"default"}}"#,
            r#"{"id":38,"op":"tasks.drafts","actor":"uran","args":{"id":3}}"#,
            r#"{"id":39,"op":"tasks.draft_publish","actor":"uran","args":{"id":3,"draft_ids":[501,502]}}"#,
            r#"{"id":40,"op":"tasks.draft_delete","actor":"uran","args":{"id":3,"draft_id":501}}"#,
            r#"{"id":41,"op":"approvals.reply","actor":"uran","args":{"id":3}}"#,
            r#"{"id":43,"op":"approvals.text","actor":"uran","args":{"id":3}}"#,
            r#"{"id":44,"op":"gitlab.milestones","actor":"uran","args":{"project":7,"q":"v1"}}"#,
            r#"{"id":42,"op":"approvals.decide","actor":"uran","args":{"id":3,"approve":true,"text":"ok\n\tx"}}"#,
        ];
        for l in lines {
            let r = ok(l);
            assert_eq!(Request::parse(r.to_line().as_bytes()).unwrap(), r);
        }
    }

    #[test]
    fn requests_are_strict() {
        for l in [
            // 不在白名單的 op
            r#"{"id":1,"op":"secrets.set","actor":"uran","args":{"name":"github","value":"x"}}"#,
            r#"{"id":1,"op":"secrets.set","actor":"uran","args":{"name":"web-password","value":"x"}}"#,
            r#"{"id":1,"op":"secrets.set","actor":"uran","args":{"name":"claude-oauth-token","value":"a b"}}"#,
            r#"{"id":1,"op":"secrets.set","actor":"uran","args":{"name":"claude-oauth-token"}}"#,
            r#"{"id":1,"op":"secrets.unset","actor":"uran","args":{"name":"claude-oauth-token"}}"#,
            r#"{"id":1,"op":"secrets.get","actor":"uran","args":{"name":"claude-oauth-token"}}"#,
            r#"{"id":1,"op":"config.confirm","actor":"uran","args":{"key":"workspace"}}"#,
            r#"{"id":1,"op":"config.apply","actor":"uran","args":{"key":"workspace"}}"#,
            r#"{"id":1,"op":"config.set","actor":"uran","args":{"changes":[{"key":"gitlab.URL","value":"https://x.example"}]}}"#,
            r#"{"id":1,"op":"config.set","actor":"uran","args":{"changes":[["agent.memory","8g"]]}}"#,
            r#"{"id":1,"op":"config.cancel","actor":"uran","args":{"key":"workspace","id":"x"}}"#,
            // 總覽與誘餌檔：範圍只有三種 (大小寫、空白、數字都不收)，名稱照 Agent / Environment 的規則
            r#"{"id":1,"op":"dashboard.get","actor":"uran","args":{"range":"1H"}}"#,
            r#"{"id":1,"op":"usage.get","actor":"uran","args":{"range":"90d","agent":"","tool":""}}"#,
            r#"{"id":1,"op":"usage.get","actor":"uran","args":{}}"#,
            r#"{"id":1,"op":"usage.session","actor":"uran","args":{"agent":"dev","session":"../x"}}"#,
            r#"{"id":1,"op":"usage.session","actor":"uran","args":{"agent":"dev","session":"2926dd8c-1234","path":"/etc"}}"#,
            r#"{"id":1,"op":"dashboard.get","actor":"uran","args":{"range":" 1h"}}"#,
            r#"{"id":1,"op":"dashboard.get","actor":"uran","args":{"range":"30d"}}"#,
            r#"{"id":1,"op":"dashboard.get","actor":"uran","args":{"range":1}}"#,
            r#"{"id":1,"op":"dashboard.get","actor":"uran","args":{}}"#,
            r#"{"id":1,"op":"dashboard.get","actor":"uran","args":{"range":"1h","agent":"x"}}"#,
            r#"{"id":1,"op":"quota.get","actor":"uran","args":{"agent":"main"}}"#,
            r#"{"id":1,"op":"decoy.ack","actor":"uran","args":{}}"#,
            r#"{"id":1,"op":"decoy.ack","actor":"uran","args":{"name":"../default"}}"#,
            r#"{"id":1,"op":"decoy.ack","actor":"uran","args":{"name":"Default"}}"#,
            r#"{"id":1,"op":"decoy.ack","actor":"uran","args":{"name":"default","name":"x"}}"#,
            r#"{"id":1,"op":"decoy.ack","actor":"uran","args":{"name":"default","all":true}}"#,
            r#"{"id":1,"op":"decoy.ack","actor":"uran","args":["default"]}"#,
            r#"{"id":1,"op":"start","actor":"uran","args":{}}"#,
            // draft note：id 都是正整數，未知欄位、型別混淆、缺少都拒絕；沒有 project_id、iid (core 由任務決定)
            r#"{"id":1,"op":"tasks.drafts","actor":"uran","args":{"id":0}}"#,
            r#"{"id":1,"op":"tasks.drafts","actor":"uran","args":{"id":3,"project_id":7}}"#,
            r#"{"id":1,"op":"tasks.draft_publish","actor":"uran","args":{"id":3,"draft_id":5}}"#,
            r#"{"id":1,"op":"tasks.draft_publish","actor":"uran","args":{"id":"3"}}"#,
            r#"{"id":1,"op":"tasks.draft_publish","actor":"uran","args":{"id":3}}"#,
            r#"{"id":1,"op":"tasks.draft_publish","actor":"uran","args":{"id":3,"draft_ids":[]}}"#,
            r#"{"id":1,"op":"tasks.draft_publish","actor":"uran","args":{"id":3,"draft_ids":[5,5]}}"#,
            r#"{"id":1,"op":"tasks.draft_publish","actor":"uran","args":{"id":3,"draft_ids":[5],"all":true}}"#,
            r#"{"id":1,"op":"tasks.draft_delete","actor":"uran","args":{"id":3}}"#,
            r#"{"id":1,"op":"tasks.draft_delete","actor":"uran","args":{"id":3,"draft_id":0}}"#,
            r#"{"id":1,"op":"tasks.draft_delete","actor":"uran","args":{"id":3,"draft_id":-1}}"#,
            r#"{"id":1,"op":"tasks.draft_delete","actor":"uran","args":{"id":3,"draft_id":9007199254740992}}"#,
            r#"{"id":1,"op":"tasks.draft_delete","actor":"uran","args":{"id":3,"draft_id":5,"draft_id":6}}"#,
            r#"{"id":1,"op":"tasks.draft_delete","actor":"uran","args":{"id":3,"draft_id":5,"iid":4}}"#,
            r#"{"id":1,"op":"tasks.draft_publish_all","actor":"uran","args":{"id":3}}"#,
            r#"{"id":1,"op":"tasks.draft_create","actor":"uran","args":{"id":3}}"#,
            // 回覆的核准：內容的規則 (空白、bidi、零寬、型別)、未知欄位
            r#"{"id":1,"op":"approvals.reply","actor":"uran","args":{"id":3,"text":"x"}}"#,
            r#"{"id":1,"op":"approvals.text","actor":"uran","args":{"id":0}}"#,
            r#"{"id":1,"op":"approvals.text","actor":"uran","args":{"id":3,"part":1}}"#,
            r#"{"id":1,"op":"approvals.decide","actor":"uran","args":{"id":3,"approve":true,"text":""}}"#,
            r#"{"id":1,"op":"approvals.decide","actor":"uran","args":{"id":3,"approve":true,"text":" \n "}}"#,
            r#"{"id":1,"op":"approvals.decide","actor":"uran","args":{"id":3,"approve":true,"text":"a\u202eb"}}"#,
            r#"{"id":1,"op":"approvals.decide","actor":"uran","args":{"id":3,"approve":true,"text":"a\u200bb"}}"#,
            r#"{"id":1,"op":"approvals.decide","actor":"uran","args":{"id":3,"approve":true,"text":1}}"#,
            r#"{"id":1,"op":"approvals.decide","actor":"uran","args":{"id":3,"approve":true,"text":"x","sha256":"y"}}"#,
            // auto、學習模式：期間有上限；沒有「指定任務」「類型」的參數
            // Auto 已移除
            r#"{"id":1,"op":"auto.start","actor":"uran","args":{"agent":"a","minutes":30}}"#,
            r#"{"id":1,"op":"auto.stop","actor":"uran","args":{}}"#,
            r#"{"id":1,"op":"auto.order","actor":"uran","args":{"agents":["a"]}}"#,
            r#"{"id":1,"op":"agents.get","actor":"uran","args":{"name":"../x"}}"#,
            // 遠端對話的內容：id 的路徑穿越、大寫、多餘的欄位
            r#"{"id":1,"op":"agents.remote_chat","actor":"uran","args":{"name":"main"}}"#,
            r#"{"id":1,"op":"agents.remote_chat","actor":"uran","args":{"name":"../x","id":"01234567-89ab-cdef-0123-456789abcdef"}}"#,
            r#"{"id":1,"op":"agents.remote_chat","actor":"uran","args":{"name":"main","id":"../01234567-89ab-cdef-0123-456789ab"}}"#,
            r#"{"id":1,"op":"agents.remote_chat","actor":"uran","args":{"name":"main","id":"01234567-89AB-cdef-0123-456789abcdef"}}"#,
            r#"{"id":1,"op":"agents.remote_chat","actor":"uran","args":{"name":"main","id":"01234567-89ab-cdef-0123-456789abcdef","path":"/etc/passwd"}}"#,
            // 配額續跑：id 的路徑穿越、大寫、多餘的欄位
            r#"{"id":1,"op":"chats.resume_now","actor":"uran","args":{"id":"../x"}}"#,
            r#"{"id":1,"op":"chats.resume_now","actor":"uran","args":{"id":"01234567-89AB-cdef-0123-456789abcdef"}}"#,
            r#"{"id":1,"op":"chats.resume_cancel","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","when":0}}"#,
            r#"{"id":1,"op":"chats.unsend","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef"}}"#,
            r#"{"id":1,"op":"chats.unsend","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","work":-1}}"#,
            r#"{"id":1,"op":"chats.unsend","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","work":"7 or 1=1"}}"#,
            r#"{"id":1,"op":"hosts.servers","actor":"uran","args":{"host":"vm"}}"#,
            r#"{"id":1,"op":"hosts.server_stop","actor":"uran","args":{"id":"0123456789ABCDEF0123456789abcdef"}}"#,
            r#"{"id":1,"op":"hosts.server_stop","actor":"uran","args":{"id":"0123456789abcdef0123456789abcde%"}}"#,
            r#"{"id":1,"op":"hosts.server_stop","actor":"uran","args":{"id":""}}"#,
            r#"{"id":1,"op":"hosts.egress","actor":"uran","args":{"host":"vm","value":"a.example.com"}}"#,
            r#"{"id":1,"op":"hosts.egress","actor":"uran","args":{"host":"vm","value":"A.example.com","allow":true}}"#,
            r#"{"id":1,"op":"hosts.egress","actor":"uran","args":{"host":"vm","value":"a.example.com\nhttp_access allow all","allow":true}}"#,
            r#"{"id":1,"op":"hosts.egress","actor":"uran","args":{"host":"vm","value":".com","allow":true}}"#,
            r#"{"id":1,"op":"hosts.egress","actor":"uran","args":{"host":"../vm","value":"a.example.com","allow":true}}"#,
            r#"{"id":1,"op":"tasks.transfer","actor":"uran","args":{"id":0,"to":"main"}}"#,
            r#"{"id":1,"op":"tasks.answer","actor":"uran","args":{"question_id":0,"text":"x"}}"#,
            r#"{"id":1,"op":"tasks.answer","actor":"uran","args":{"question_id":3,"text":""}}"#,
            r#"{"id":1,"op":"tasks.answer","actor":"uran","args":{"question_id":3,"text":"a\u202eb"}}"#,
            r#"{"id":1,"op":"tasks.answer","actor":"uran","args":{"question_id":3,"text":"x","agent":"a"}}"#,
            r#"{"id":1,"op":"forward.stop","actor":"uran","args":{"port":0}}"#,
            r#"{"id":1,"op":"mirrors.delete","actor":"uran","args":{}}"#,
            r#"{"id":1,"op":"mirrors.delete","actor":"uran","args":{"project_id":0}}"#,
            r#"{"id":1,"op":"chats.unqueue","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","queue_id":0}}"#,
            r#"{"id":1,"op":"chats.unqueue","actor":"uran","args":{"id":"../x","queue_id":1}}"#,
            r#"{"id":1,"op":"chats.send_now","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","queue_id":"1"}}"#,
            r#"{"id":1,"op":"chats.send","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","text":"hi","now":"true"}}"#,
            r#"{"id":1,"op":"chats.send","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","text":"hi","request":"x"}}"#,
            r#"{"id":1,"op":"chats.start","actor":"uran","args":{"agent":"main","text":"hi","request":""}}"#,
            r#"{"id":1,"op":"lobby.send","actor":"uran","args":{"agents":["main"],"text":"hi","request":1}}"#,
            r#"{"id":1,"op":"chats.job_log","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","name":"../web","lines":10}}"#,
            r#"{"id":1,"op":"chats.job_log","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","name":"-n","lines":10}}"#,
            r#"{"id":1,"op":"chats.job_log","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","name":"web","lines":501}}"#,
            r#"{"id":1,"op":"chats.job_stop","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","pid":0,"start":1}}"#,
            r#"{"id":1,"op":"chats.job_stop","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","pid":-1,"start":1}}"#,
            r#"{"id":1,"op":"chats.job_stop","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","pid":"4","start":1}}"#,
            r#"{"id":1,"op":"chats.job_stop","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","name":"Web","pid":4,"start":1}}"#,
            r#"{"id":1,"op":"chats.job_stop","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","pid":4}}"#,
            r#"{"id":1,"op":"chats.commands","actor":"uran","args":{"agent":"../main"}}"#,
            r#"{"id":1,"op":"chats.upload","actor":"uran","args":{"agent":"main","name":"../a","bytes":3,"offset":0,"data":""}}"#,
            r#"{"id":1,"op":"chats.upload","actor":"uran","args":{"id":"../../x","offset":0,"data":""}}"#,
            r#"{"id":1,"op":"chats.upload","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","offset":-1,"data":""}}"#,
            r#"{"id":1,"op":"chats.upload_read","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","part":100}}"#,
            r#"{"id":1,"op":"chats.artifact","actor":"uran","args":{"id":"../../secrets","version":1,"part":0}}"#,
            r#"{"id":1,"op":"chats.artifact","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","version":"../1","part":0}}"#,
            r#"{"id":1,"op":"chats.browser_go","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef","site":"80@evil.example"}}"#,
            r#"{"id":1,"op":"chats.unqueue","actor":"uran","args":{"id":"01234567-89ab-cdef-0123-456789abcdef"}}"#,
            r#"{"id":1,"op":"mirrors.delete","actor":"uran","args":{"project_id":-1}}"#,
            r#"{"id":1,"op":"mirrors.delete","actor":"uran","args":{"project_id":"7"}}"#,
            r#"{"id":1,"op":"mirrors.delete","actor":"uran","args":{"project_id":7.5}}"#,
            r#"{"id":1,"op":"mirrors.delete","actor":"uran","args":{"project_id":7,"force":true}}"#,
            r#"{"id":1,"op":"cleanup.run","actor":"uran","args":{}}"#,
            r#"{"id":1,"op":"cleanup.run","actor":"uran","args":{"item":"/"}}"#,
            r#"{"id":1,"op":"cleanup.run","actor":"uran","args":{"item":"tmp","days":1}}"#,
            r#"{"id":1,"op":"learn.start","actor":"uran","args":{"minutes":61}}"#,
            r#"{"id":1,"op":"audit.records","actor":"uran","args":{"kind":"prompts","days":7,"q":"","agent":"","outcome":"all","page":1,"size":20}}"#,
            r#"{"id":1,"op":"logs.get","actor":"uran","args":{"service":"agent-edit","lines":100}}"#,
            r#"{"id":1,"op":"logs.exec","actor":"uran","args":{}}"#,
            r#"{"id":1,"op":"auto.apply","actor":"uran","args":{}}"#,
            r#"{"id":1,"op":"session.logout","actor":"uran","args":{"reason":"user"}}"#,
            r#"{"id":1,"op":"STATUS","actor":"uran","args":{}}"#,
            // 舊名稱 (改為 pending.list)；Agent 的待辦 (agents.todos) 已移除；沒有寫入 todo、交接的 op
            r#"{"id":1,"op":"todo.list","actor":"uran","args":{}}"#,
            r#"{"id":1,"op":"agents.todos","actor":"uran","args":{}}"#,
            r#"{"id":1,"op":"todos.add","actor":"uran","args":{"text":"x"}}"#,
            r#"{"id":1,"op":"handovers.answer","actor":"uran","args":{"id":1,"accept":true}}"#,
            r#"{"id":1,"op":"status ","actor":"uran","args":{}}"#,
            // 多欄位、缺欄位、重複的 key
            r#"{"id":1,"op":"status","actor":"uran","args":{},"x":1}"#,
            r#"{"id":1,"op":"status","actor":"uran","args":{"x":1}}"#,
            r#"{"id":1,"op":"status","actor":"uran"}"#,
            r#"{"id":1,"op":"status","op":"status","actor":"uran","args":{}}"#,
            r#"{"id":1,"op":"tasks.list","actor":"uran","args":{"all":true,"all":false,"q":"","agent":""}}"#,
            r#"{"id":1,"op":"tasks.list","actor":"uran","args":{"all":true,"q":"","q":"a","agent":""}}"#,
            // tasks.list 的 q 必填、規則同稽核的關鍵字 (長度、看不見的字元、換行)
            r#"{"id":1,"op":"tasks.list","actor":"uran","args":{"all":true}}"#,
            r#"{"id":1,"op":"tasks.list","actor":"uran","args":{"all":true,"q":null,"agent":""}}"#,
            r#"{"id":1,"op":"tasks.list","actor":"uran","args":{"all":true,"q":1,"agent":""}}"#,
            r#"{"id":1,"op":"tasks.list","actor":"uran","args":{"all":true,"q":"a\u202eb","agent":""}}"#,
            r#"{"id":1,"op":"tasks.list","actor":"uran","args":{"all":true,"q":"a\nb","agent":""}}"#,
            r#"{"id":1,"op":"tasks.list","actor":"uran","args":{"all":true,"q":"","agent":"","x":1}}"#,
            // 型別
            r#"{"id":"1","op":"status","actor":"uran","args":{}}"#,
            r#"{"id":1,"op":"tasks.list","actor":"uran","args":{"all":"true"}}"#,
            r#"{"id":1,"op":"tasks.list","actor":"uran","args":{"all":1}}"#,
            r#"{"id":1,"op":"tasks.cancel","actor":"uran","args":{"id":0}}"#,
            r#"{"id":1,"op":"tasks.cancel","actor":"uran","args":{"id":-1}}"#,
            r#"{"id":1,"op":"tasks.cancel","actor":"uran","args":{"id":9007199254740992}}"#,
            r#"{"id":1,"op":"tasks.cancel","actor":"uran","args":{"id":1.5}}"#,
            r#"{"id":1,"op":"status","actor":"uran","args":[]}"#,
            r#"{"id":1,"op":"status","actor":"uran","args":null}"#,
            r#"{"id":1,"op":"tasks.list","actor":"uran","args":[true]}"#,
            // 帳號
            r#"{"id":1,"op":"status","actor":"Uran","args":{}}"#,
            r#"{"id":1,"op":"status","actor":"","args":{}}"#,
            // 文字
            r#"{"id":1,"op":"tasks.add","actor":"uran","args":{"title":"a\u202eb","body":""}}"#,
            r#"{"id":1,"op":"tasks.add","actor":"uran","args":{"title":"","body":""}}"#,
            r#"{"id":1,"op":"tasks.add","actor":"uran","args":{"title":"a","body":"x\r\ny"}}"#,
            // 範圍
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"host","days":0,"q":"","page":1,"size":50}}"#,
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"host","days":91,"q":"","page":1,"size":50}}"#,
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"egress","days":1,"q":"","page":1,"size":50}}"#,
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"host","days":1,"q":"","page":1001,"size":50}}"#,
            r#"{"id":1,"op":"network.allow","actor":"uran","args":{"domain":"a b.com","include_subdomains":false}}"#,
            r#"{"id":1,"op":"network.allow","actor":"uran","args":{"domain":"","include_subdomains":false}}"#,
            r#"{"id":1,"op":"packages.allow","actor":"uran","args":{"ecosystem":"maven","name":"x"}}"#,
            // 巢狀過深、不是 JSON
            r#"{"id":1,"op":"status","actor":"uran","args":{"a":[[[[[[[[[1]]]]]]]]]}}"#,
            "not json",
            "",
        ] {
            rejected(l);
        }
    }

    #[test]
    fn audit_page_size_is_one_of_the_options() {
        let line = |size: &str| {
            format!(
                r#"{{"id":1,"op":"audit.query","actor":"uran","args":{{"source":"host","days":1,"q":"","page":1{size}}}}}"#
            )
        };
        for size in AUDIT_PAGE_SIZES {
            let r = ok(&line(&format!(r#","size":{size}"#)));
            match r.op {
                Op::AuditQuery(q) => assert_eq!(q.size, size),
                other => panic!("{other:?}"),
            }
        }
        // 繞過：範圍外、鄰近值、型別混淆、重複的 key、缺少
        for bad in [
            r#","size":0"#,
            r#","size":19"#,
            r#","size":21"#,
            r#","size":49"#,
            r#","size":51"#,
            r#","size":99"#,
            r#","size":101"#,
            r#","size":1000"#,
            r#","size":65556"#,
            r#","size":-50"#,
            r#","size":50.0"#,
            r#","size":5e1"#,
            r#","size":"50""#,
            r#","size":null"#,
            r#","size":[50]"#,
            r#","size":50,"size":50"#,
            r#","size":20,"size":50"#,
            r#","Size":50"#,
            "",
        ] {
            rejected(&line(bad));
        }
    }

    #[test]
    fn audit_exclude_views_is_an_optional_bool() {
        let line = |extra: &str| {
            format!(
                r#"{{"id":1,"op":"audit.query","actor":"uran","args":{{"source":"host","days":1,"q":"","page":1,"size":20{extra}}}}}"#
            )
        };
        let flag = |extra: &str| match ok(&line(extra)).op {
            Op::AuditQuery(q) => q.exclude_views,
            other => panic!("{other:?}"),
        };
        // 省略為 false (稽核頁)；明確指定
        assert!(!flag(""));
        assert!(!flag(r#","exclude_views":false"#));
        assert!(flag(r#","exclude_views":true"#));
        // 序列化：false 省略，true 帶上 (與解析對稱)
        let args = |exclude_views| {
            Op::AuditQuery(AuditQuery {
                source: AuditSource::Host,
                days: 1,
                q: Query::parse("").unwrap(),
                page: 1,
                size: 20,
                exclude_views,
            })
            .args_json()
        };
        assert!(args(false).get("exclude_views").is_none());
        assert_eq!(args(true)["exclude_views"], true);
        // 繞過：型別混淆、重複的 key、大小寫與近似的名稱、未知欄位
        for bad in [
            r#","exclude_views":"true""#,
            r#","exclude_views":1"#,
            r#","exclude_views":0"#,
            r#","exclude_views":null"#,
            r#","exclude_views":[true]"#,
            r#","exclude_views":{}"#,
            r#","exclude_views":"""#,
            r#","exclude_views":true,"exclude_views":true"#,
            r#","exclude_views":false,"exclude_views":true"#,
            r#","Exclude_views":true"#,
            r#","exclude_view":true"#,
            r#","excludeViews":true"#,
            r#","exclude_views ":true"#,
            r#","include_views":false"#,
        ] {
            rejected(&line(bad));
        }
    }

    #[test]
    fn rejected_requests_keep_their_id() {
        let e = Request::parse(br#"{"id":7,"op":"nope","actor":"uran","args":{}}"#).unwrap_err();
        assert_eq!(e.0, Some(7));
        let e = Request::parse(b"garbage").unwrap_err();
        assert_eq!(e.0, None);
    }

    /// 另一台主機送來時：讀取、任務、對話放行；設定、白名單、金鑰、Agent 的內容與 WebUI 的事件不放行
    #[test]
    fn host_ops_are_classified() {
        let of = |op: &str, args: &str| {
            ok(&format!(r#"{{"id":1,"op":"{op}","actor":"uran","args":{args}}}"#))
                .op
                .from_host()
        };
        for (op, args) in [
            ("status", "{}"),
            ("tasks.add", r#"{"title":"a","body":""}"#),
            ("approvals.decide", r#"{"id":3,"approve":true}"#),
            ("network.list", "{}"),
            ("secrets.status", "{}"),
            ("access.get", "{}"),
        ] {
            assert_eq!(of(op, args), FromHost::Allowed, "{op}");
        }
        for (op, args) in [
            (
                "network.allow",
                r#"{"domain":"example.com","include_subdomains":false}"#,
            ),
            ("agents.delete", r#"{"name":"dev"}"#),
            ("environments.delete", r#"{"name":"dev"}"#),
            ("system.apply", "{}"),
            ("config.set", r#"{"changes":[{"key":"gitlab.enabled","value":true}]}"#),
            (
                "upstreams.add",
                r#"{"ecosystem":"npm","name":"corp","url":"https://npm.example.com/","auth":"none"}"#,
            ),
        ] {
            assert_eq!(of(op, args), FromHost::Settings, "{op}");
        }
        for (op, args) in [
            ("ssh.remove", r#"{"name":"dev"}"#),
            ("ssh.pause", r#"{"names":["dev"],"paused":false}"#),
            (
                "upstreams.credential",
                r#"{"name":"corp","url":"https://npm.example.com/","credential":"x"}"#,
            ),
            (
                "env_secrets.pause",
                r#"{"environment":"dev","names":["T"],"paused":false}"#,
            ),
            (
                "env_secret_files.pause",
                r#"{"environment":"dev","names":["a"],"paused":false}"#,
            ),
            (
                "ssh.edit",
                r#"{"name":"dev","new_name":"x","login":null,"new_key":null}"#,
            ),
            (
                "upstreams.add",
                r#"{"ecosystem":"npm","name":"corp","url":"https://npm.example.com/","auth":"bearer","credential":"x"}"#,
            ),
        ] {
            assert_eq!(of(op, args), FromHost::Keys, "{op}");
        }
        assert_eq!(of("session.login", "{}"), FromHost::WebOnly);
        let file = r#"{"id":"20000000-0000-4000-8000-000000000003","path":"a.md","reveal":false}"#;
        assert_eq!(of("chats.file_open", file), FromHost::WebOnly);
    }

    /// 跟著別台的設定不能在這裡改；依機器而定的、不算設定的可以
    #[test]
    fn followed_ops_are_classified() {
        let of = |op: &str, args: &str| {
            ok(&format!(r#"{{"id":1,"op":"{op}","actor":"uran","args":{args}}}"#))
                .op
                .followed()
        };
        let secret = |create: bool| {
            format!(r#"{{"environment":"dev","name":"TOKEN","about":"x","value":"v-1234567","create":{create}}}"#)
        };
        let file = |data: &str, create: bool| {
            format!(
                r#"{{"environment":"dev","name":"app.env","about":"","data":{data},"mask":[],"plain":[],"create":{create}}}"#
            )
        };
        for (op, args) in [
            (
                "network.allow",
                r#"{"domain":"example.com","include_subdomains":false}"#,
            ),
            ("agents.delete", r#"{"name":"dev"}"#),
            (
                "config.set",
                r#"{"changes":[{"key":"agent.memory","value":"4g"},{"key":"agent.lsp","value":[]}]}"#,
            ),
            (
                "forward.start",
                r#"{"environment":"dev","port":3000,"minutes":1,"permanent":true}"#,
            ),
            ("forward.stop", r#"{"environment":"dev","port":3000,"permanent":true}"#),
            ("env_secrets.unset", r#"{"environment":"dev","name":"TOKEN"}"#),
            ("env_secrets.set", &secret(true)),
            ("network.pause", r#"{"domains":["a.com"],"paused":true}"#),
            (
                "packages.pause",
                r#"{"packages":[{"ecosystem":"npm","name":"a"}],"paused":false}"#,
            ),
            (
                "env_secrets.pause",
                r#"{"environment":"dev","names":["TOKEN"],"paused":true}"#,
            ),
            (
                "env_secret_files.pause",
                r#"{"environment":"dev","names":["app.env"],"paused":true}"#,
            ),
            ("env_secret_files.unset", r#"{"environment":"dev","name":"app.env"}"#),
            ("env_secret_files.set", &file("\"QQ==\"", true)),
            ("env_secret_files.set", &file("null", false)),
        ] {
            assert!(of(op, args), "{op}");
        }
        for (op, args) in [
            ("config.set", r#"{"changes":[{"key":"agent.memory","value":"4g"}]}"#),
            (
                "forward.start",
                r#"{"environment":"dev","port":3000,"minutes":1,"permanent":false}"#,
            ),
            // 資料庫的轉送是各台自己的
            ("forward.db", r#"{"port":15432,"minutes":1,"permanent":true}"#),
            ("forward.stop", r#"{"port":15432,"permanent":true}"#),
            ("env_secrets.set", &secret(false)),
            ("env_secret_files.set", &file("\"QQ==\"", false)),
            (
                "env_secret_files.inspect",
                r#"{"environment":"dev","name":null,"data":"QQ=="}"#,
            ),
            ("ssh.remove", r#"{"name":"dev"}"#),
            ("system.apply", "{}"),
            ("follow.drop", r#"{"kind":"domain","value":"example.com"}"#),
            ("tasks.add", r#"{"title":"a","body":""}"#),
        ] {
            assert!(!of(op, args), "{op}");
        }
    }

    #[test]
    fn writes_are_classified() {
        assert!(
            ok(r#"{"id":1,"op":"tasks.add","actor":"uran","args":{"title":"a","body":""}}"#)
                .op
                .writes()
        );
        assert!(!ok(r#"{"id":1,"op":"status","actor":"uran","args":{}}"#).op.writes());
        assert!(
            ok(r#"{"id":1,"op":"decoy.ack","actor":"uran","args":{"name":"default"}}"#)
                .op
                .writes()
        );
        assert!(
            !ok(r#"{"id":1,"op":"dashboard.get","actor":"uran","args":{"range":"24h"}}"#)
                .op
                .writes()
        );
        assert!(!ok(r#"{"id":1,"op":"quota.get","actor":"uran","args":{}}"#).op.writes());
        for w in [
            r#"{"id":1,"op":"tasks.dispatch","actor":"uran","args":{"agent":"dev","items":[{"kind":"mr","project":"g/p","iid":1}],"body":"","start":true}}"#,
            r#"{"id":1,"op":"tasks.draft_publish","actor":"uran","args":{"id":3,"draft_ids":[501,502]}}"#,
            r#"{"id":1,"op":"tasks.draft_delete","actor":"uran","args":{"id":3,"draft_id":5}}"#,
        ] {
            assert!(ok(w).op.writes(), "{w}");
        }
        let read = ok(r#"{"id":1,"op":"tasks.drafts","actor":"uran","args":{"id":3}}"#).op;
        assert!(!read.writes() && read.heavy_read());
        let read = ok(r#"{"id":1,"op":"gitlab.milestones","actor":"uran","args":{"project":7}}"#).op;
        assert!(!read.writes() && read.heavy_read());
        assert!(
            !ok(r#"{"id":1,"op":"approvals.reply","actor":"uran","args":{"id":3}}"#)
                .op
                .writes()
        );
    }

    #[test]
    fn init_debug_hides_secrets() {
        let init = Init {
            user: Username::parse("uran").unwrap(),
            password_hash: "$argon2id$secret".into(),
            cert_pem: "CERT".into(),
            key_pem: "PRIVATE KEY".into(),
            artifact_cert_pem: "CERT".into(),
            artifact_key_pem: "PRIVATE KEY".into(),
            port: 1781,
            hostname: crate::WebHost::parse("localhost").unwrap(),
            idle_minutes: 30,
            max_hours: 12,
        };
        let s = format!("{init:?}");
        assert!(!s.contains("argon2") && !s.contains("PRIVATE"), "{s}");
    }

    /// init 的 hostname：沒有時為 uran.localhost；不合法 (IP、大寫、尾點、型別混淆) 時整行拒絕
    #[test]
    fn init_hostname_defaults_and_is_validated() {
        let line = |extra: &str| {
            format!(
                r#"{{"init":{{"user":"uran","password_hash":"h","cert_pem":"c","key_pem":"k","artifact_cert_pem":"c","artifact_key_pem":"k","port":1781{extra}}}}}"#
            )
        };
        let v: InitLine = serde_json::from_str(&line("")).unwrap();
        assert_eq!(v.init.hostname.as_str(), "uran.localhost");
        let v: InitLine = serde_json::from_str(&line(r#","hostname":"uran.home.test""#)).unwrap();
        assert_eq!(v.init.hostname.as_str(), "uran.home.test");
        for bad in [
            r#","hostname":"127.0.0.1""#,
            r#","hostname":"Uran.home.test""#,
            r#","hostname":"uran.home.test.""#,
            r#","hostname":"uran.home.test:1781""#,
            r#","hostname":"""#,
            r#","hostname":null"#,
            r#","hostname":["localhost"]"#,
            r#","hostname":"localhost","hostname":"evil.example""#,
        ] {
            assert!(serde_json::from_str::<InitLine>(&line(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn views_reject_unknown_fields() {
        assert!(
            serde_json::from_str::<TaskCounts>(r#"{"queued":1,"claimed":0,"done_today":0,"failed_today":0}"#).is_ok()
        );
        assert!(
            serde_json::from_str::<TaskCounts>(r#"{"queued":1,"claimed":0,"done_today":0,"failed_today":0,"x":1}"#)
                .is_err()
        );
    }

    #[test]
    fn network_remove_accepts_the_longest_subdomain_entry() {
        let body = format!(
            "{}.{}.{}.{}",
            "a".repeat(63),
            "b".repeat(63),
            "c".repeat(63),
            "d".repeat(61)
        );
        assert_eq!(body.len(), 253);
        let line = |d: &str| format!(r#"{{"id":1,"op":"network.remove","actor":"uran","args":{{"domain":"{d}"}}}}"#);
        ok(&line(&format!(".{body}")));
        rejected(&line(&format!("..{body}")));
    }
}

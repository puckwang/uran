//! 系統資源、Agent 程序、auto、稽核 (Prospero 逐筆、主機稽核篩選)、log、套件學習模式、任務詳情、
//! WebUI 自身的稽核事件：op 的參數與結果。規則同 [`crate::wire`]：參數 `deny_unknown_fields`、型別精確、
//! 範圍外一律拒絕；結果由 core 產生、titania 嚴格解析。

use serde::{Deserialize, Deserializer, Serialize};

use crate::text::Invalid;
use crate::wire::{Package, Query, bounded, page_size};

// ---------------------------------------------------------------- 參數

/// `learn.start`：期間 1 到 60 分鐘 (同 `uran package learn start --minutes`)
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LearnStart {
    #[serde(deserialize_with = "bounded::<_, 1, 60>")]
    pub minutes: u16,
}

/// `learn.apply`：要加入白名單的套件 (只接受這次學習到的；其餘捨棄)。最多 [`LEARN_APPLY_MAX`] 筆
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LearnApply {
    pub packages: Vec<Package>,
}

pub const LEARN_APPLY_MAX: usize = 500;

impl<'de> Deserialize<'de> for LearnApply {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            packages: Vec<Package>,
        }
        let r = Raw::deserialize(d)?;
        if r.packages.len() > LEARN_APPLY_MAX {
            return Err(serde::de::Error::custom("too many packages"));
        }
        for (i, p) in r.packages.iter().enumerate() {
            if crate::domain::parse_package(p.ecosystem, &p.name) != Ok(false) {
                return Err(serde::de::Error::custom(
                    "invalid package name (wildcards are not allowed)",
                ));
            }
            if r.packages[..i].contains(p) {
                return Err(serde::de::Error::custom("duplicate package"));
            }
        }
        Ok(LearnApply { packages: r.packages })
    }
}

/// 總覽的時間範圍 (只有這三種)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Range {
    #[serde(rename = "1h")]
    Hour,
    #[serde(rename = "24h")]
    Day,
    #[serde(rename = "7d")]
    Week,
}

impl Range {
    /// 範圍的長度與每格的長度 (毫秒)：約 60 根的密集長條；1 小時每格 1 分 (60 格)、24 小時每格 20 分 (72 格)、
    /// 7 天每格 2 小時 (84 格)
    pub fn span_ms(self) -> (i64, i64) {
        const MIN: i64 = 60_000;
        match self {
            Range::Hour => (60 * MIN, MIN),
            Range::Day => (24 * 60 * MIN, 20 * MIN),
            Range::Week => (7 * 24 * 60 * MIN, 120 * MIN),
        }
    }
}

/// `dashboard.get`
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DashboardArgs {
    pub range: Range,
}

/// `audit.summary`：最近 1 到 90 天
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Days {
    #[serde(deserialize_with = "bounded::<_, 1, 90>")]
    pub days: u16,
}

/// Prospero 的逐筆紀錄 (`prospero records --kind`)；不含 prompt
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordKind {
    /// Claude Code 的 tool 呼叫
    Tools,
    /// 被拒絕的 tool (權限決策)
    Rejected,
    /// 網站 (egress 的 Squid log)
    Hosts,
    /// 套件 (Portia)
    Packages,
}

impl RecordKind {
    pub const ALL: [RecordKind; 4] = [
        RecordKind::Tools,
        RecordKind::Rejected,
        RecordKind::Hosts,
        RecordKind::Packages,
    ];

    pub fn name(self) -> &'static str {
        match self {
            RecordKind::Tools => "tools",
            RecordKind::Rejected => "rejected",
            RecordKind::Hosts => "hosts",
            RecordKind::Packages => "packages",
        }
    }

    /// 紀錄帶 agent 名稱 (網站只有來源 IP，套件沒有來源)
    pub fn has_agent(self) -> bool {
        matches!(self, RecordKind::Tools | RecordKind::Rejected)
    }
}

/// Agent 篩選：空字串為全部，否則同 agent 名稱規則 (`[a-z][a-z0-9-]{0,31}`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct AgentFilter(String);

impl AgentFilter {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        if s.is_empty() || agent_name_ok(s) {
            Ok(Self(s.to_string()))
        } else {
            Err(Invalid {
                field: "agent",
                reason: "must be empty or an agent name",
            })
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// agent 名稱：小寫英文字母開頭，a-z、0-9、`-`，最長 32 (同 core 的 `agent::parse_name`)
pub fn agent_name_ok(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// claude 的模型名稱或別名 (例：`opus`、`claude-opus-5-5`、`opus[1m]`)：小寫英數開頭，之後為小寫英數與 `.-_[]`，
/// 1..=64 bytes (當成 `--model` 的值，不會被當成選項；core 的 `agents::valid_model` 用同一個規則)
pub fn model_ok(m: &str) -> bool {
    (1..=64).contains(&m.len())
        && m.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && m.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'_' | b'[' | b']'))
}

/// Agent 可選的 permission mode (claude 的 `permissions.defaultMode`)。不含 `bypassPermissions`：managed 設定一律禁用
/// (core 的 `agents::valid_permission_mode` 用同一份清單；位元組完全相等)
pub const PERMISSION_MODES: &[&str] = &["default", "acceptEdits", "plan", "auto", "dontAsk"];

pub fn permission_mode_ok(m: &str) -> bool {
    PERMISSION_MODES.contains(&m)
}

impl<'de> Deserialize<'de> for AgentFilter {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        AgentFilter::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// 結果篩選：失敗 (Tool、套件)、封鎖 (網站)、拒絕 (套件)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutcomeFilter {
    All,
    Failed,
    Blocked,
    Denied,
}

impl OutcomeFilter {
    /// `prospero records --outcome` 的值；全部時不帶
    pub fn flag(self) -> Option<&'static str> {
        match self {
            OutcomeFilter::All => None,
            OutcomeFilter::Failed => Some("failed"),
            OutcomeFilter::Blocked => Some("blocked"),
            OutcomeFilter::Denied => Some("denied"),
        }
    }

    /// 這種紀錄有沒有這種結果
    pub fn of(self, kind: RecordKind) -> bool {
        matches!(
            (kind, self),
            (_, OutcomeFilter::All)
                | (RecordKind::Tools | RecordKind::Packages, OutcomeFilter::Failed)
                | (RecordKind::Hosts, OutcomeFilter::Blocked)
                | (RecordKind::Packages, OutcomeFilter::Denied)
        )
    }
}

/// `audit.records`
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RecordQuery {
    pub kind: RecordKind,
    #[serde(deserialize_with = "bounded::<_, 1, 90>")]
    pub days: u16,
    pub q: Query,
    /// 網站與套件沒有 agent：只能是空字串 (core 再檢查一次)
    pub agent: AgentFilter,
    /// 只能是這種紀錄有的結果 (core 再檢查一次)
    pub outcome: OutcomeFilter,
    #[serde(deserialize_with = "bounded::<_, 1, 1000>")]
    pub page: u16,
    #[serde(deserialize_with = "page_size")]
    pub size: u16,
}

/// 主機稽核的類別
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    /// 變更與登入 (預設)
    Main,
    Changes,
    Logins,
    Views,
    /// GitLab 操作 (agent 的 GitLab tool：結果與被拒的原因) 與 oberon 的 GitLab API 呼叫
    Gitlab,
    All,
}

/// 主機稽核的來源
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    All,
    Cli,
    Web,
    Daemon,
}

/// 事件名稱篩選：空字串為全部，否則 1 到 64 個 `[a-z_]`
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct EventFilter(String);

impl EventFilter {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        if s.len() <= 64 && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
            Ok(Self(s.to_string()))
        } else {
            Err(Invalid {
                field: "event",
                reason: "must be empty or 1 to 64 of a-z and _",
            })
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for EventFilter {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        EventFilter::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// `audit.host`
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HostQuery {
    #[serde(deserialize_with = "bounded::<_, 1, 90>")]
    pub days: u16,
    pub q: Query,
    pub category: Category,
    pub origin: Origin,
    pub event: EventFilter,
    #[serde(deserialize_with = "bounded::<_, 1, 1000>")]
    pub page: u16,
    #[serde(deserialize_with = "page_size")]
    pub size: u16,
}

/// log 的來源：服務 (compose logs)、任務執行的開始與結束、core daemon
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LogSource {
    Egress,
    Portia,
    Db,
    Audit,
    Telemetry,
    Miranda,
    Oberon,
    EgressOberon,
    Agent,
    Titania,
    Tasks,
    Daemon,
}

impl LogSource {
    pub fn name(self) -> &'static str {
        match self {
            LogSource::Egress => "egress",
            LogSource::Portia => "portia",
            LogSource::Db => "db",
            LogSource::Audit => "audit",
            LogSource::Telemetry => "telemetry",
            LogSource::Miranda => "miranda",
            LogSource::Oberon => "oberon",
            LogSource::EgressOberon => "egress-oberon",
            LogSource::Agent => "agent",
            LogSource::Titania => "titania",
            LogSource::Tasks => "tasks",
            LogSource::Daemon => "daemon",
        }
    }
}

/// log 的行數選項
pub const LOG_LINES: [u16; 3] = [100, 500, 1000];

fn log_lines<'de, D: Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    let v = u16::deserialize(d)?;
    if LOG_LINES.contains(&v) {
        Ok(v)
    } else {
        Err(serde::de::Error::custom("must be 100, 500 or 1000"))
    }
}

/// `logs.get`
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LogQuery {
    pub service: LogSource,
    #[serde(deserialize_with = "log_lines")]
    pub lines: u16,
}

/// `session.logout` 的原因
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogoutReason {
    /// 使用者登出
    User,
    /// 閒置逾時
    Idle,
    /// 登入超過上限 (12 小時)
    Expired,
    /// 使用者登出其他 session
    Others,
    /// session 數達到上限，最舊的被新登入淘汰
    Evicted,
    /// 同一個瀏覽器重新登入，換掉原本仍有效的 session
    Replaced,
}

/// `web.suppressed`：titania 沒有送到 core 的 WebUI 事件數 (core 斷線、送出的佇列已滿、查看超過上限)。
/// 之後補一筆，讓「有事件沒有記錄」本身留下證據；每項 0 到 1,000,000，至少一項大於 0
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WebSuppressed {
    pub logins: u32,
    pub logouts: u32,
    pub views: u32,
}

/// [`WebSuppressed`] 每項的上限
pub const SUPPRESSED_MAX: u32 = 1_000_000;

impl WebSuppressed {
    pub fn new(logins: u32, logouts: u32, views: u32) -> Result<Self, Invalid> {
        let all = [logins, logouts, views];
        if all.iter().any(|n| *n > SUPPRESSED_MAX) || all.iter().all(|n| *n == 0) {
            return Err(Invalid {
                field: "count",
                reason: "out of range",
            });
        }
        Ok(Self { logins, logouts, views })
    }
}

impl<'de> Deserialize<'de> for WebSuppressed {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            logins: u32,
            logouts: u32,
            views: u32,
        }
        let r = Raw::deserialize(d)?;
        WebSuppressed::new(r.logins, r.logouts, r.views).map_err(serde::de::Error::custom)
    }
}

/// `session.logout`
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SessionLogout {
    pub reason: LogoutReason,
    /// 結束的 session 數 (`others` 時可大於 1)
    #[serde(deserialize_with = "bounded::<_, 1, 64>")]
    pub count: u16,
}

/// `web.view`：查看的 API 路徑與查詢字串 (titania 已驗證過的原樣)
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WebView {
    pub path: String,
    pub query: String,
}

impl<'de> Deserialize<'de> for WebView {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            path: String,
            query: String,
        }
        let r = Raw::deserialize(d)?;
        WebView::new(r.path, r.query).map_err(serde::de::Error::custom)
    }
}

impl WebView {
    /// 路徑：`/api/` 開頭、2 到 100 bytes 的 `[a-z0-9/_-]`，不含 `//` 與 `..`；
    /// 查詢字串：0 到 512 bytes 的可見 ASCII (百分比編碼的原樣)
    pub fn new(path: String, query: String) -> Result<Self, Invalid> {
        let path_ok = path.starts_with("/api/")
            && path.len() <= 100
            && !path.contains("//")
            && path
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"/_-".contains(&b));
        if !path_ok {
            return Err(Invalid {
                field: "path",
                reason: "invalid API path",
            });
        }
        if query.len() > 512 || !query.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Invalid {
                field: "query",
                reason: "invalid query string",
            });
        }
        Ok(Self { path, query })
    }
}

// ---------------------------------------------------------------- 結果

/// 一個 uran 容器的資源用量 (容器引擎的 `stats --no-stream` 與 `ps`)；取不到的為 `None`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ContainerStat {
    /// compose 的服務名稱
    pub name: String,
    /// `running`、`exited` 等 (容器引擎的原樣)
    pub state: String,
    /// CPU% × 10 (單核 100%，多核可超過 100%)
    pub cpu_x10: Option<u64>,
    pub mem_used: Option<u64>,
    pub mem_limit: Option<u64>,
    /// 只有 agent (容器內 `/proc/meminfo`)
    pub swap_used: Option<u64>,
    pub swap_total: Option<u64>,
    pub net_rx: Option<u64>,
    pub net_tx: Option<u64>,
    pub pids: Option<u64>,
    pub ports: String,
}

/// `system.stats`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SystemView {
    pub containers: Vec<ContainerStat>,
    /// 容器引擎可用的 CPU 數
    pub cpus: Option<u32>,
    /// agent 容器內 `/proc/meminfo` 的 MemTotal、SwapTotal、SwapTotal − SwapFree (bytes)
    pub mem_total: Option<u64>,
    pub swap_total: Option<u64>,
    pub swap_used: Option<u64>,
    /// 主機上資料目錄 (`~/.uran`) 所在磁碟的大小與已用 (bytes)；讀不到時為 null
    #[serde(default)]
    pub disk_total: Option<u64>,
    #[serde(default)]
    pub disk_used: Option<u64>,
    /// workspace 在另一個磁碟時，該磁碟的大小與已用 (bytes)；同一個磁碟或讀不到時為 null
    #[serde(default)]
    pub ws_disk_total: Option<u64>,
    #[serde(default)]
    pub ws_disk_used: Option<u64>,
    /// agent 容器內 `/proc/meminfo` 的 MemAvailable：MemTotal − MemAvailable 為整台已用的 RAM
    #[serde(default)]
    pub mem_available: Option<u64>,
    /// 整台的 CPU 用量 (CPU% × 10，單核 100%)：隔 1 秒取兩次 `/proc/stat`；容器以外的用量 = 這個值 − 各容器的合計
    #[serde(default)]
    pub host_cpu_x10: Option<u64>,
    /// 執行中、但設定已改變需要重建的 Environment 容器 (WebUI 的「套用」；有 session 時等它們結束)
    #[serde(default)]
    pub outdated: Vec<OutdatedEnv>,
}

/// `approvals.decide` 的結果：核准時直接套用的變更 (套件、轉移、轉送) 的說明；其他為 `None`
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DecideResult {
    #[serde(default)]
    pub applied: Option<String>,
    /// 還沒核准：編輯過的回覆含 key 形狀，要使用者確認
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_warning: Option<crate::review::KeyWarning>,
}

/// `system.apply` 的結果：立即重建的、等 session 結束後重建的、重建失敗的 Environment
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ApplyResult {
    pub applied: Vec<String>,
    pub waiting: Vec<String>,
    #[serde(default)]
    pub failed: Vec<ApplyFailure>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ApplyFailure {
    pub environment: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OutdatedEnv {
    pub environment: String,
    /// 執行中的 session 數 (> 0 時重建會等它們結束)
    pub sessions: u32,
}

/// `system.restart` 的動作
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RestartDo {
    /// 等執行中的回合結束
    Wait,
    /// 立即，中斷執行中的回合
    Now,
    /// 取消等待中的重啟
    Cancel,
}

/// `system.restart`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RestartAct {
    pub action: RestartDo,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RestartPhase {
    Idle,
    /// 等執行中的回合結束，不開始新的回合
    Waiting,
    Running,
}

/// 最近一次重啟；成功時 `error` 為 `None`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RestartLast {
    pub at_ms: u64,
    pub auto: bool,
    pub error: Option<String>,
}

/// `system.restart_status` 的結果
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RestartView {
    /// 有設定或新版的 uran 還沒套用
    pub needed: bool,
    /// uran 已換成新版，執行中的還是舊版 (舊版 core 沒有)
    #[serde(default)]
    pub updated: bool,
    /// 要重啟 core daemon 才能套用 (中斷執行中的回合)；`false` 為直接換上
    pub restart: bool,
    pub phase: RestartPhase,
    /// 執行中的回合數 (立即重啟會中斷)
    pub turns: u32,
    /// 會重建所有服務 (WebUI 登出、session 的對外連線中斷)
    pub services: bool,
    /// WebUI 的登入方式改變 (開關、網址、帳號或密碼)：要重新登入
    pub web: bool,
    pub last: Option<RestartLast>,
    /// 這台的設定跟著哪一台 (名稱；沒有取名時為空字串)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follows: Option<String>,
}

/// agent 的一個程序 (指令已遮蔽秘密、清除控制字元、截斷)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProcView {
    pub pid: u64,
    pub command: String,
    pub cpu_x10: u64,
    pub mem: u64,
    /// 執行時間 (秒)
    pub seconds: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AgentUsage {
    pub name: String,
    pub cpu_x10: u64,
    pub mem: u64,
    /// 程序的 swap 合計 (`/proc/<pid>/status` 的 VmSwap，bytes)
    #[serde(default)]
    pub swap: u64,
    /// exec 根程序以外的程序數
    pub background: u64,
    pub procs: Vec<ProcView>,
}

/// `agents.usage`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UsageView {
    pub agents: Vec<AgentUsage>,
}

/// `audit.summary`：Prospero 報表的摘要 (不含 prompt)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AuditSummary {
    pub tool_calls: u64,
    pub tool_failures: u64,
    pub rejected_tools: u64,
    pub egress: u64,
    pub egress_blocked: u64,
    pub package_requests: u64,
    pub package_denied: u64,
    pub unparsed: u64,
    /// 不存在或不完整的來源
    pub missing: Vec<String>,
}

/// Prospero 的一筆紀錄
///
/// | kind | agent | name | group | detail | outcome |
/// |---|---|---|---|---|---|
/// | tools | agent | tool | — | 參數摘要 | `ok`、`failed`、空 |
/// | rejected | agent | tool | — | 參數摘要 | 拒絕的來源 |
/// | hosts | 來源 IP | host[:port] | method | bytes | `allowed`、`blocked` |
/// | packages | Environment | 套件 | 生態系 | 類型與版本 | `allow`、`failed:<原因>`、`deny:<原因>` |
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub ts: String,
    pub agent: String,
    pub name: String,
    pub group: String,
    pub detail: String,
    pub outcome: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RecordPage {
    pub entries: Vec<Record>,
    pub total: u64,
}

/// 以 Claude 訂閱 (OAuth) 執行他人請求的條款風險 (`terms.get`；判斷在 core)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TermsView {
    /// `oauth` 或 `api_key`
    pub auth: String,
    /// `none`、`single` (OAuth 一人：說明)、`blocked` (OAuth 多人：停止)、`key_missing` (API key 多人，容器沒有 key：停止)
    pub level: String,
    /// 可觸發的人 (不含 bot)
    pub people: Vec<String>,
    /// `key_missing`：沒有載入 API key 的 Environment
    pub environments: Vec<String>,
    /// 給使用者看的文字 (`none` 時為 null)
    #[serde(default)]
    pub message: Option<String>,
}

/// 待辦的提醒 (`pending.list`；`kind`：`image_stale`、`claude_code_update`、`uran_update` (有新版)、`uran_restart` (已換成新版，還沒重啟)、`network_disallowed`、`migration`、`secret_missing`、`proposals`、`learn_review`、`start_needed`、`web_cert_expiring` (自備憑證剩下的天數)、`web_cert_expired`、`not_encrypted` (有 token，還沒開啟加密)、`decoy` (鎖住的 Environment 數)、`questions` (agent 等待回答的提問數)、`drafts` (MR 上等待送出的 bot draft note 數))
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PendingItem {
    pub kind: String,
    pub count: u64,
    /// 發生的時間 (epoch 毫秒；系統套件或 Playwright 元件的安裝時間、第一次看到新版的時間、最新提案的建立時間、學習模式結束的時間、最新的鎖住時間、最早的提問時間)；沒有時為 null
    #[serde(default)]
    pub at_ms: Option<u64>,
    /// `questions`：最早的提問所屬的任務；`drafts`：最早的 draft 所屬的任務 (其他種類省略)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<u64>,
}

/// `logs.get`：新到舊排列前的原順序 (舊到新)，每行已遮蔽與截斷
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LogView {
    /// 舊到新
    pub entries: Vec<LogEntry>,
}

/// log 的一行：時間 (讀不出來時為 `None`)、來源 (compose 的服務名稱或 daemon 的 `[標籤]`)、訊息
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LogEntry {
    pub ts_ms: Option<i64>,
    pub source: String,
    pub message: String,
}

/// `learn.status`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LearnView {
    /// `off`、`active`、`review` (已結束、待勾選)
    pub state: String,
    pub started_ms: Option<i64>,
    pub until_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TaskEvent {
    pub ts: String,
    pub actor: String,
    pub event: String,
}

/// `tasks.detail`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TaskDetail {
    /// 舊到新
    pub events: Vec<TaskEvent>,
    /// GitLab 的 MR／Issue 網址 (只在 `gitlab.url` 之下時提供)
    pub url: Option<String>,
    /// 來源：`mr`、`issue`、`repo`、`manual` (舊版 core 沒有)
    #[serde(default)]
    pub kind: Option<String>,
    /// iid (MR、Issue；舊版 core 沒有)
    #[serde(default)]
    pub iid: Option<u64>,
    /// 專案的 GitLab 網址 (只在 `gitlab.url` 之下時提供；舊版 core 沒有)
    #[serde(default)]
    pub repo_url: Option<String>,
    /// 任務本身 (同 `tasks.list` 的一筆)：不在清單 (最新 200 筆) 內的舊任務也能顯示 (舊版 core 沒有)
    #[serde(default)]
    pub task: Option<crate::wire::TaskView>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn de<T: serde::de::DeserializeOwned>(s: &str) -> Result<T, serde_json::Error> {
        serde_json::from_str(s)
    }

    #[test]
    fn pending_items_take_an_optional_task_and_nothing_else() {
        let p: PendingItem = de(r#"{"kind":"questions","count":2,"at_ms":5,"task_id":41}"#).unwrap();
        assert_eq!(p.task_id, Some(41));
        let p: PendingItem = de(r#"{"kind":"migration","count":1,"at_ms":null}"#).unwrap();
        assert_eq!(p.task_id, None);
        assert_eq!(
            serde_json::to_string(&p).unwrap(),
            r#"{"kind":"migration","count":1,"at_ms":null}"#
        );
        // 未知欄位、大小寫不同、型別不符、重複的 key 一律拒絕
        for bad in [
            r#"{"kind":"q","count":1,"at_ms":null,"task":1}"#,
            r#"{"kind":"q","count":1,"at_ms":null,"Task_id":1}"#,
            r#"{"kind":"q","count":1,"at_ms":null,"task_id":"1"}"#,
            r#"{"kind":"q","count":1,"at_ms":null,"task_id":-1}"#,
            r#"{"kind":"q","count":1,"at_ms":null,"task_id":1,"task_id":2}"#,
        ] {
            assert!(de::<PendingItem>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn minutes_are_bounded() {
        assert_eq!(de::<LearnStart>(r#"{"minutes":60}"#).unwrap().minutes, 60);
        for bad in [
            r#"{"minutes":0}"#,
            r#"{"minutes":1441}"#,
            r#"{"minutes":-1}"#,
            r#"{"minutes":"30"}"#,
            r#"{"minutes":30.0}"#,
            r#"{"minutes":30,"minutes":31}"#,
            r#"{"minutes":30,"yes":true}"#,
            r#"{}"#,
        ] {
            assert!(de::<LearnStart>(bad).is_err(), "{bad}");
        }
        assert!(de::<LearnStart>(r#"{"minutes":61}"#).is_err());
    }

    #[test]
    fn record_queries_are_strict() {
        let ok = r#"{"kind":"tools","days":7,"q":"git","agent":"main","outcome":"all","page":1,"size":50}"#;
        let q = de::<RecordQuery>(ok).unwrap();
        assert_eq!((q.kind, q.agent.as_str()), (RecordKind::Tools, "main"));
        assert!(
            de::<RecordQuery>(r#"{"kind":"hosts","days":1,"q":"","agent":"","outcome":"all","page":1000,"size":20}"#)
                .is_ok()
        );
        for bad in [
            // prompt 不在白名單
            r#"{"kind":"prompts","days":7,"q":"","agent":"","outcome":"all","page":1,"size":50}"#,
            r#"{"kind":"Tools","days":7,"q":"","agent":"","outcome":"all","page":1,"size":50}"#,
            r#"{"kind":"tools","days":0,"q":"","agent":"","outcome":"all","page":1,"size":50}"#,
            r#"{"kind":"tools","days":91,"q":"","agent":"","outcome":"all","page":1,"size":50}"#,
            r#"{"kind":"tools","days":7,"q":"a\u202eb","agent":"","outcome":"all","page":1,"size":50}"#,
            r#"{"kind":"tools","days":7,"q":"a\nb","agent":"","outcome":"all","page":1,"size":50}"#,
            r#"{"kind":"tools","days":7,"q":"","agent":"Main","outcome":"all","page":1,"size":50}"#,
            r#"{"kind":"tools","days":7,"q":"","agent":"../x","outcome":"all","page":1,"size":50}"#,
            r#"{"kind":"tools","days":7,"q":"","agent":"main ","outcome":"all","page":1,"size":50}"#,
            r#"{"kind":"tools","days":7,"q":"","agent":"1main","outcome":"all","page":1,"size":50}"#,
            r#"{"kind":"tools","days":7,"q":"","agent":"--json","outcome":"all","page":1,"size":50}"#,
            r#"{"kind":"tools","days":7,"q":"","agent":"","outcome":"all","page":0,"size":50}"#,
            r#"{"kind":"tools","days":7,"q":"","agent":"","outcome":"all","page":1001,"size":50}"#,
            r#"{"kind":"tools","days":7,"q":"","agent":"","outcome":"all","page":1,"size":51}"#,
            r#"{"kind":"tools","days":7,"q":"","agent":"","outcome":"all","page":1,"size":"50"}"#,
            r#"{"kind":"tools","days":7,"q":"","agent":"","outcome":"all","page":1}"#,
            r#"{"kind":"tools","kind":"hosts","days":7,"q":"","agent":"","outcome":"all","page":1,"size":50}"#,
            r#"{"kind":"tools","days":7,"q":"","agent":"","outcome":"all","page":1,"size":50,"limit":10000}"#,
        ] {
            assert!(de::<RecordQuery>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn host_queries_are_strict() {
        let ok = r#"{"days":7,"q":"","category":"main","origin":"web","event":"web_login","page":1,"size":50}"#;
        assert_eq!(de::<HostQuery>(ok).unwrap().origin, Origin::Web);
        for bad in [
            r#"{"days":7,"q":"","category":"prompts","origin":"web","event":"","page":1,"size":50}"#,
            r#"{"days":7,"q":"","category":"main","origin":"agent","event":"","page":1,"size":50}"#,
            r#"{"days":7,"q":"","category":"main","origin":"all","event":"Web_Login","page":1,"size":50}"#,
            r#"{"days":7,"q":"","category":"main","origin":"all","event":"web login","page":1,"size":50}"#,
            r#"{"days":7,"q":"","category":"main","origin":"all","event":"web-login","page":1,"size":50}"#,
            r#"{"days":7,"q":"","category":"main","origin":"all","event":"web_login\u0000","page":1,"size":50}"#,
        ] {
            assert!(de::<HostQuery>(bad).is_err(), "{bad}");
        }
        assert!(EventFilter::parse(&"a".repeat(64)).is_ok());
        assert!(EventFilter::parse(&"a".repeat(65)).is_err());
    }

    #[test]
    fn log_queries_use_fixed_sources_and_sizes() {
        assert_eq!(
            de::<LogQuery>(r#"{"service":"egress-oberon","lines":500}"#)
                .unwrap()
                .service,
            LogSource::EgressOberon
        );
        for bad in [
            r#"{"service":"egress_oberon","lines":100}"#,
            r#"{"service":"agent-edit","lines":100}"#,
            r#"{"service":"../daemon","lines":100}"#,
            r#"{"service":"-f","lines":100}"#,
            r#"{"service":"auto","lines":100}"#,
            r#"{"service":"tasks","lines":99}"#,
            r#"{"service":"tasks","lines":100000}"#,
            r#"{"service":"tasks","lines":"100"}"#,
        ] {
            assert!(de::<LogQuery>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn learn_apply_rejects_wildcards_duplicates_and_too_many() {
        assert!(de::<LearnApply>(r#"{"packages":[{"ecosystem":"npm","name":"react"}]}"#).is_ok());
        assert!(de::<LearnApply>(r#"{"packages":[]}"#).is_ok());
        for bad in [
            r#"{"packages":[{"ecosystem":"npm","name":"*"}]}"#,
            r#"{"packages":[{"ecosystem":"npm","name":"@types/*"}]}"#,
            r#"{"packages":[{"ecosystem":"npm","name":"Re%61ct"}]}"#,
            r#"{"packages":[{"ecosystem":"maven","name":"x"}]}"#,
            r#"{"packages":[{"ecosystem":"npm","name":"a"},{"ecosystem":"npm","name":"a"}]}"#,
            r#"{"packages":[{"ecosystem":"npm","name":"a","version":"1"}]}"#,
            r#"{"packages":{"ecosystem":"npm","name":"a"}}"#,
        ] {
            assert!(de::<LearnApply>(bad).is_err(), "{bad}");
        }
        let many: Vec<String> = (0..=LEARN_APPLY_MAX)
            .map(|i| format!(r#"{{"ecosystem":"npm","name":"p{i}"}}"#))
            .collect();
        assert!(de::<LearnApply>(&format!(r#"{{"packages":[{}]}}"#, many.join(","))).is_err());
        assert!(de::<LearnApply>(&format!(r#"{{"packages":[{}]}}"#, many[1..].join(","))).is_ok());
    }

    #[test]
    fn web_views_are_paths_and_raw_queries() {
        assert!(de::<WebView>(r#"{"path":"/api/tasks","query":"status=open"}"#).is_ok());
        assert!(de::<WebView>(r#"{"path":"/api/tasks/12/events","query":""}"#).is_ok());
        for bad in [
            r#"{"path":"/api/../x","query":""}"#,
            r#"{"path":"/api//x","query":""}"#,
            r#"{"path":"/API/tasks","query":""}"#,
            r#"{"path":"/tasks","query":""}"#,
            r#"{"path":"/api/tasks","query":"q=a b"}"#,
            r#"{"path":"/api/tasks","query":"q=é"}"#,
            r#"{"path":"/api/tasks","query":"q=\n"}"#,
        ] {
            assert!(de::<WebView>(bad).is_err(), "{bad}");
        }
        assert!(WebView::new("/api/x".into(), "a".repeat(513)).is_err());
        assert!(WebView::new(format!("/api/{}", "a".repeat(96)), String::new()).is_err());
    }

    #[test]
    fn logout_reasons() {
        assert!(de::<SessionLogout>(r#"{"reason":"idle","count":1}"#).is_ok());
        assert!(de::<SessionLogout>(r#"{"reason":"others","count":31}"#).is_ok());
        assert!(de::<SessionLogout>(r#"{"reason":"hacked","count":1}"#).is_err());
        assert!(de::<SessionLogout>(r#"{"reason":"user","count":0}"#).is_err());
        assert!(de::<SessionLogout>(r#"{"reason":"user","count":65}"#).is_err());
        assert!(de::<SessionLogout>(r#"{"reason":"evicted","count":1}"#).is_ok());
        assert!(de::<SessionLogout>(r#"{"reason":"replaced","count":1}"#).is_ok());
        assert!(de::<SessionLogout>(r#"{"reason":"Evicted","count":1}"#).is_err());
    }

    #[test]
    fn suppressed_counts_are_bounded() {
        assert!(de::<WebSuppressed>(r#"{"logins":1,"logouts":0,"views":0}"#).is_ok());
        assert!(de::<WebSuppressed>(r#"{"logins":0,"logouts":0,"views":1000000}"#).is_ok());
        for bad in [
            r#"{"logins":0,"logouts":0,"views":0}"#,
            r#"{"logins":0,"logouts":0,"views":1000001}"#,
            r#"{"logins":-1,"logouts":0,"views":1}"#,
            r#"{"logins":1,"logouts":0}"#,
            r#"{"logins":1,"logouts":0,"views":0,"extra":1}"#,
            r#"{"logins":"1","logouts":0,"views":0}"#,
            r#"{"logins":1.5,"logouts":0,"views":0}"#,
        ] {
            assert!(de::<WebSuppressed>(bad).is_err(), "{bad}");
        }
    }
}

//! Agent、Environment、Auto、mirror、使用者層級的 Claude 設定、轉送的 op 參數與結果。
//! 規則同 [`crate::wire`]：參數 `deny_unknown_fields`、型別精確、範圍外一律拒絕 (core 再以設定的規則檢查一次)；
//! 結果由 core 產生、titania 嚴格解析。

use serde::{Deserialize, Deserializer, Serialize};

use crate::admin::{agent_name_ok, model_ok, permission_mode_ok};
use crate::chats::{ChatEvent, ChatId};
use crate::text::{Invalid, check_text};
use crate::wire::{Id, bounded};

/// Agent 或 Environment 的名稱 (`[a-z][a-z0-9-]{0,31}`)
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct Name(String);

impl Name {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        if agent_name_ok(s) {
            Ok(Self(s.to_string()))
        } else {
            Err(Invalid {
                field: "name",
                reason: "must be [a-z][a-z0-9-]{0,31}",
            })
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for Name {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Name::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// HTTPS 轉送的名稱 (`https://<名稱>.localhost:<web.dev_port>`)：DNS 的一層，1 到 63 個小寫英數與 `-`，頭尾不是 `-`；
/// 不收 punycode (`xn--`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct HttpsName(String);

impl HttpsName {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        let ok = (1..=63).contains(&s.len())
            && s.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
            && !s.starts_with('-')
            && !s.ends_with('-')
            && !s.starts_with("xn--")
            // Artifact 的網域：轉送的 server 不能有它的憑證
            && crate::artifacts::ARTIFACT_HOST.strip_suffix(".localhost") != Some(s);
        if ok {
            Ok(Self(s.to_string()))
        } else {
            Err(Invalid {
                field: "https name",
                reason: "must be 1 to 63 of a-z, 0-9 and -, without - at either end, and not uran-artifact",
            })
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for HttpsName {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        HttpsName::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// `hosts.server_stop`
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ServerStop {
    /// 32 個小寫 hex
    #[serde(deserialize_with = "share_id")]
    pub id: String,
}

fn share_id<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    match s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        true => Ok(s),
        false => Err(serde::de::Error::custom("not a shared server")),
    }
}

/// 有給就要是名稱 (`null` 不等於省略：拒絕)
fn some_https<'de, D: Deserializer<'de>>(d: D) -> Result<Option<HttpsName>, D::Error> {
    HttpsName::deserialize(d).map(Some)
}

/// claude 的模型名稱或別名 ([`model_ok`])
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Model(String);

impl Model {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for Model {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if model_ok(&s) {
            Ok(Self(s))
        } else {
            Err(serde::de::Error::custom("invalid model"))
        }
    }
}

/// Agent 的 permission mode ([`permission_mode_ok`]；不含 `bypassPermissions`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct PermissionMode(String);

impl PermissionMode {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for PermissionMode {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if permission_mode_ok(&s) {
            Ok(Self(s))
        } else {
            Err(serde::de::Error::custom("invalid permission mode"))
        }
    }
}

/// `agents.<名稱>.parallel` (同時執行的任務回合) 的上限
pub const MAX_PARALLEL: u8 = 8;

/// 同時執行的任務回合數 (1 到 [`MAX_PARALLEL`])
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Parallel(u8);

impl Parallel {
    pub fn get(self) -> u8 {
        self.0
    }
}

impl Default for Parallel {
    fn default() -> Self {
        Self(1)
    }
}

impl<'de> Deserialize<'de> for Parallel {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let n = u8::deserialize(d)?;
        if (1..=MAX_PARALLEL).contains(&n) {
            Ok(Self(n))
        } else {
            Err(serde::de::Error::custom("parallel must be between 1 and 8"))
        }
    }
}

/// `agents.<名稱>.compact_tokens` 的範圍 (自動壓縮的 context 容量，token；Claude Code 的下限是 100k)
pub const COMPACT_TOKENS: std::ops::RangeInclusive<u32> = 100_000..=1_000_000;
/// `agents.<名稱>.compact_tokens` 省略時的容量 (Claude Code 在 1M 模型的 `auto`)
pub const DEFAULT_COMPACT_TOKENS: u32 = 400_000;

/// 自動壓縮：只有 0 (關閉；`agents.<名稱>.compact`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Compact(u8);

impl Compact {
    pub fn get(self) -> u8 {
        self.0
    }
}

impl<'de> Deserialize<'de> for Compact {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let n = u8::deserialize(d)?;
        if n == 0 {
            Ok(Self(n))
        } else {
            Err(serde::de::Error::custom("compact must be 0 (off)"))
        }
    }
}

/// 自動壓縮的 context 容量 (token，[`COMPACT_TOKENS`] 範圍內；`agents.<名稱>.compact_tokens`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct CompactTokens(u32);

impl CompactTokens {
    pub fn get(self) -> u32 {
        self.0
    }
}

impl<'de> Deserialize<'de> for CompactTokens {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let n = u32::deserialize(d)?;
        if COMPACT_TOKENS.contains(&n) {
            Ok(Self(n))
        } else {
            Err(serde::de::Error::custom("compact_tokens is out of range"))
        }
    }
}

/// `agents.<名稱>.read_gate` 的範圍 (bytes)；0 為關閉
pub const READ_GATE: std::ops::RangeInclusive<u32> = 10_000..=1_000_000;

/// 不帶 offset/limit 讀整份大檔前擋下的大小 (bytes，0 或 [`READ_GATE`] 範圍內；`agents.<名稱>.read_gate`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ReadGate(u32);

impl ReadGate {
    pub fn get(self) -> u32 {
        self.0
    }
}

impl<'de> Deserialize<'de> for ReadGate {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let n = u32::deserialize(d)?;
        if n == 0 || READ_GATE.contains(&n) {
            Ok(Self(n))
        } else {
            Err(serde::de::Error::custom("read_gate is out of range"))
        }
    }
}

/// 等待中的核准上限的預設值與範圍：全部 (`agents.<名稱>.pending_approvals`)、同一種操作 (`pending_per_action`)
pub const DEFAULT_PENDING_APPROVALS: u8 = 20;
pub const PENDING_APPROVALS: std::ops::RangeInclusive<u8> = 1..=100;
pub const DEFAULT_PENDING_PER_ACTION: u8 = 3;

/// 配額用完而中斷的回合怎麼處理 (第一個是省略時的值)：重置後自動續跑、只通知、不處理
pub const QUOTA_RESUME: [&str; 3] = ["auto", "notify", "off"];
pub const PENDING_PER_ACTION: std::ops::RangeInclusive<u8> = 1..=20;

/// 等待中的核准上限：`1..=MAX`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct PendingLimit<const MAX: u8>(u8);

impl<const MAX: u8> PendingLimit<MAX> {
    pub fn get(self) -> u8 {
        self.0
    }
}

impl<'de, const MAX: u8> Deserialize<'de> for PendingLimit<MAX> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let n = u8::deserialize(d)?;
        if (1..=MAX).contains(&n) {
            Ok(Self(n))
        } else {
            Err(serde::de::Error::custom("the pending approval limit is out of range"))
        }
    }
}

pub type PendingApprovals = PendingLimit<{ *PENDING_APPROVALS.end() }>;
pub type PendingPerAction = PendingLimit<{ *PENDING_PER_ACTION.end() }>;

fn yes() -> bool {
    true
}

fn one() -> u8 {
    1
}

/// 可以在 Agent 關掉的 Claude Code 內建 tool (`agents.<名稱>.disabled_tools`；寫進 session.json 的 `permissions.deny`，
/// 只寫名稱的 deny 會把 tool 從 context 拿掉)
pub const BUILTIN_TOOLS: &[&str] = &[
    "Agent",
    "AskUserQuestion",
    "Bash",
    "CronCreate",
    "CronDelete",
    "CronList",
    "Edit",
    "EnterPlanMode",
    "EnterWorktree",
    "ExitPlanMode",
    "ExitWorktree",
    "Glob",
    "Grep",
    "LSP",
    "Monitor",
    "NotebookEdit",
    "PushNotification",
    "Read",
    "Skill",
    "TaskCreate",
    "TaskGet",
    "TaskList",
    "TaskStop",
    "TaskUpdate",
    "TodoWrite",
    "ToolSearch",
    "WebFetch",
    "WebSearch",
    "Workflow",
    "Write",
];

/// 關掉的內建 tool：都在 [`BUILTIN_TOOLS`] (大小寫、空白不同都拒絕)，不重複
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct DisabledTools(Vec<String>);

impl DisabledTools {
    pub fn into_inner(self) -> Vec<String> {
        self.0
    }
}

impl<'de> Deserialize<'de> for DisabledTools {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Vec::<String>::deserialize(d)?;
        if v.len() > BUILTIN_TOOLS.len() {
            return Err(serde::de::Error::custom("too many disabled_tools"));
        }
        for (i, t) in v.iter().enumerate() {
            if !BUILTIN_TOOLS.contains(&t.as_str()) {
                return Err(serde::de::Error::custom("disabled_tools has an unknown tool"));
            }
            if v[..i].contains(t) {
                return Err(serde::de::Error::custom("disabled_tools has a duplicate"));
            }
        }
        Ok(Self(v))
    }
}

/// 工作模式 (`agents.<名稱>.modes`)：`coordinate` (指揮)、`tasks` (任務佇列)。對話一律開，不列 (`docs/web/modes.md`)
pub const MODES: &[&str] = &["coordinate", "tasks"];
/// `agents.<名稱>.thread_depth` 的上限 (Thread 最多幾層；預設 1)
pub const MAX_THREAD_DEPTH: u8 = 3;
/// `agents.<名稱>.effort` 可用的值 (`CLAUDE_CODE_EFFORT_LEVEL`)
pub const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
/// `agents.<名稱>.coordinates` 的「全部 Agent」(單獨一項時才有效)
pub const COORDINATE_ALL: &str = "*";
/// `coordinates` 列出的 Agent 上限
pub const MAX_COORDINATES: usize = 16;

/// 工作模式的清單：每項都在 [`MODES`] (位元組完全相等；大小寫、空白不同都拒絕)，不重複
pub fn modes_ok(v: &[String]) -> bool {
    v.len() <= MODES.len()
        && v.iter()
            .enumerate()
            .all(|(i, m)| MODES.contains(&m.as_str()) && !v[..i].contains(m))
}

/// effort 的值 ([`EFFORTS`] 之一，位元組完全相等)
pub fn effort_ok(s: &str) -> bool {
    EFFORTS.contains(&s)
}

/// 可指揮的 Agent：最多 [`MAX_COORDINATES`] 個，不重複。這台電腦的列名稱，或以 `*` 代表全部 (不可與名稱混用)；
/// 其他主機的一律逐個列 `<主機>:<Agent>` ([`host_agent`])，`*` 不含它們
pub fn coordinates_ok(v: &[String]) -> bool {
    let here = v.iter().filter(|n| host_agent(n).is_none());
    let all = v.iter().any(|n| n == COORDINATE_ALL);
    v.len() <= MAX_COORDINATES
        && v.iter().enumerate().all(|(i, n)| !v[..i].contains(n))
        && here.clone().all(|n| n == COORDINATE_ALL || agent_name_ok(n))
        && (!all || here.count() == 1)
}

/// 其他主機的 Agent、Thread、請求與任務：`<主機>:<名稱或編號>`。兩邊的名稱都不含 `:`
pub fn far_name(host: &str, name: &str) -> String {
    format!("{host}:{name}")
}

/// [`far_name`] 的主機與其餘 (不檢查其餘的格式)
pub fn split_far(s: &str) -> Option<(&str, &str)> {
    s.split_once(':').filter(|(host, _)| agent_name_ok(host))
}

/// `<主機>:<Agent>`：其他主機的 Agent
pub fn host_agent(s: &str) -> Option<(&str, &str)> {
    split_far(s).filter(|(_, agent)| agent_name_ok(agent))
}

/// 工作模式 ([`modes_ok`])
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Modes(Vec<String>);

impl Modes {
    pub fn items(&self) -> &[String] {
        &self.0
    }
}

impl<'de> Deserialize<'de> for Modes {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Vec::<String>::deserialize(d)?;
        if modes_ok(&v) {
            Ok(Self(v))
        } else {
            Err(serde::de::Error::custom(
                "modes must list coordinate or tasks, each once",
            ))
        }
    }
}

/// Thread 最多幾層 (1 到 [`MAX_THREAD_DEPTH`]；省略為 1)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ThreadDepth(u8);

impl ThreadDepth {
    pub fn get(self) -> u8 {
        self.0
    }
}

impl Default for ThreadDepth {
    fn default() -> Self {
        Self(1)
    }
}

impl<'de> Deserialize<'de> for ThreadDepth {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let n = u8::deserialize(d)?;
        if (1..=MAX_THREAD_DEPTH).contains(&n) {
            Ok(Self(n))
        } else {
            Err(serde::de::Error::custom("thread_depth must be between 1 and 3"))
        }
    }
}

/// effort ([`effort_ok`])
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Effort(String);

impl Effort {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for Effort {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if effort_ok(&s) {
            Ok(Self(s))
        } else {
            Err(serde::de::Error::custom(
                "effort must be low, medium, high, xhigh or max",
            ))
        }
    }
}

/// 主對話可以代你核准的 Thread 請求 (`agents.<名稱>.approves`；core 的 `permits::APPROVABLE`)。`push_*` 依 push 要核准的
/// 原因各自勾選；`bash` 以後的是 Claude Code 的權限詢問 (`tool` 為其他 tool)
pub const APPROVABLE: [&str; 29] = [
    "comment",
    "push",
    "create_mr",
    "issue_update",
    "mr_update",
    "clone",
    "claim",
    "transfer",
    "forward",
    "push_ask",
    "push_initial",
    "push_large",
    "push_foreign",
    "push_force",
    "mr_approve",
    "mr_merge",
    "comment_any",
    "label_any",
    "read_mr",
    "related_mrs",
    "reply",
    "package",
    "ask",
    "bash",
    "edit",
    "web",
    "mcp",
    "tool",
    "claude_files",
];

/// [`APPROVABLE`] 中預設不勾選的：改 Claude Code 的設定、覆蓋遠端的 commit、放寬套件白名單、改 label (觸發 label 會建立任務)、合併 MR (收不回)。`approves` 省略時其他的都開
pub const APPROVES_OFF: [&str; 5] = ["push_force", "mr_merge", "label_any", "package", "claude_files"];

/// 指揮的細項 (`agents.<名稱>.conduct`)：數量與代核准的條件。整棵樹以最上層主對話的 Agent 為準；省略的欄位為預設值
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Conduct {
    /// 一段對話未封存的 Thread
    pub max_threads: u16,
    /// 一段對話同時進行的 Thread
    pub max_active: u16,
    /// 整棵樹同時進行的 Thread
    pub max_tree: u16,
    /// 一段對話每小時的喚醒回合
    pub wakes_per_hour: u16,
    /// 可以代核准的模型：`opus` (Opus 與 Fable)、`any`
    pub approve_model: String,
    /// 代核准後等幾秒才生效 (期間可以取消)；0 為立即生效
    pub approve_delay: u16,
    /// 一個回合最多代核准幾筆；0 為不限 ([`Conduct::approvals_per_turn`])
    pub approve_per_turn: u16,
    /// Thread 也能代核准它直接開的 Thread
    pub approve_nested: bool,
    /// 同一棵樹的 Thread 可以互傳訊息
    pub peers: bool,
}

/// `approve_model` 的值
pub const APPROVE_MODELS: [&str; 2] = ["opus", "any"];

impl Default for Conduct {
    fn default() -> Self {
        Self {
            max_threads: 20,
            max_active: 4,
            max_tree: 8,
            wakes_per_hour: 60,
            approve_model: "opus".into(),
            approve_delay: 0,
            approve_per_turn: 0,
            approve_nested: false,
            peers: false,
        }
    }
}

impl Conduct {
    /// 不合規則時為原因 (core 存檔、titania 收到 op 時都檢查)
    pub fn check(&self) -> Result<(), &'static str> {
        let rules = [
            (
                (1..=100).contains(&self.max_threads),
                "max_threads must be between 1 and 100",
            ),
            (
                (1..=16).contains(&self.max_active),
                "max_active must be between 1 and 16",
            ),
            ((1..=32).contains(&self.max_tree), "max_tree must be between 1 and 32"),
            (self.max_active <= self.max_tree, "max_active must not exceed max_tree"),
            (
                (1..=120).contains(&self.wakes_per_hour),
                "wakes_per_hour must be between 1 and 120",
            ),
            (
                APPROVE_MODELS.contains(&self.approve_model.as_str()),
                "approve_model must be opus or any",
            ),
            (
                self.approve_delay <= 300,
                "approve_delay must be between 0 and 300 seconds",
            ),
            (
                self.approve_per_turn <= 50,
                "approve_per_turn must be between 0 and 50 (0: no limit)",
            ),
        ];
        rules.iter().find(|(ok, _)| !ok).map_or(Ok(()), |(_, why)| Err(why))
    }

    /// 一個回合最多代核准幾筆，不限時為 `usize::MAX`
    pub fn approvals_per_turn(&self) -> usize {
        match self.approve_per_turn {
            0 => usize::MAX,
            n => n.into(),
        }
    }

    /// 改成 `next` 是否放寬：上限變大、任何模型都能代核准、等待變短、開了中間層核准或互傳訊息
    pub fn loosens(&self, next: &Conduct) -> bool {
        next.max_threads > self.max_threads
            || next.max_active > self.max_active
            || next.max_tree > self.max_tree
            || next.wakes_per_hour > self.wakes_per_hour
            || (next.approve_model != "opus" && self.approve_model == "opus")
            || next.approve_delay < self.approve_delay
            || next.approvals_per_turn() > self.approvals_per_turn()
            || (next.approve_nested && !self.approve_nested)
            || (next.peers && !self.peers)
    }
}

/// 檢查過的 [`Conduct`] ([`Conduct::check`])
fn conduct<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Conduct>, D::Error> {
    let c = Conduct::deserialize(d)?;
    c.check().map_err(serde::de::Error::custom)?;
    Ok(Some(c))
}

/// 代你核准的清單：每項都在 [`APPROVABLE`] (位元組完全相等；大小寫、空白不同都拒絕)，不重複；空為關閉
pub fn approves_ok(v: &[String]) -> bool {
    v.len() <= APPROVABLE.len()
        && v.iter()
            .enumerate()
            .all(|(i, a)| APPROVABLE.contains(&a.as_str()) && !v[..i].contains(a))
}

/// 代你核准的請求 ([`approves_ok`])
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Approves(Vec<String>);

impl Approves {
    pub fn items(&self) -> &[String] {
        &self.0
    }
}

impl<'de> Deserialize<'de> for Approves {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Vec::<String>::deserialize(d)?;
        if approves_ok(&v) {
            Ok(Self(v))
        } else {
            Err(serde::de::Error::custom(format!(
                "approves must list {}, each once",
                APPROVABLE.join(", ")
            )))
        }
    }
}

/// 選填的欄位：省略為 `None` (保留原值)；有送時必須是值 (`null` 拒絕)
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// 選填、可清除的欄位：省略為 `None` (保留原值)，`null` 為 `Some(None)` (清除)
pub(crate) fn nullable<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

/// 可指揮的 Agent ([`coordinates_ok`])
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Coordinates(Vec<String>);

impl Coordinates {
    pub fn items(&self) -> &[String] {
        &self.0
    }
}

impl<'de> Deserialize<'de> for Coordinates {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Vec::<String>::deserialize(d)?;
        if coordinates_ok(&v) {
            Ok(Self(v))
        } else {
            Err(serde::de::Error::custom(
                "must be at most 16 agent names, each once; \"*\" stands for all agents here",
            ))
        }
    }
}

/// Agent 頭像可選的圖示 (WebUI 的 Icon 名稱；沒有設定時顯示名稱的第一個字)
pub const AGENT_ICONS: &[&str] = &[
    "bot",
    "term",
    "branch",
    "shield",
    "doc",
    "globe",
    "wand",
    "chart",
    "server",
    "key",
    "star",
    "bolt",
    "bug",
    "rocket",
    "book",
    "eye",
    "chat",
    "home",
    "box",
    "sun",
    "moon",
    "tool",
    "flow",
    "diamond",
    "heart",
    "flame",
    "leaf",
    "tree",
    "mountain",
    "cloud",
    "umbrella",
    "planet",
    "cat",
    "paw",
    "fish",
    "feather",
    "ghost",
    "smile",
    "crown",
    "gift",
    "cup",
    "music",
    "headphones",
    "gamepad",
    "puzzle",
    "palette",
    "camera",
    "bulb",
    "flask",
    "target",
    "compass",
    "map",
    "anchor",
    "flag",
    "mail",
    "plane",
];

/// Agent 頭像可選的表情符號 (和 [`AGENT_ICONS`] 一樣存在 `icon`)：都是單一字元，不含變體與組合
#[rustfmt::skip]
pub const AGENT_EMOJI: &[&str] = &[
    "😀", "😄", "😂", "😊", "😎", "🤓", "🧐", "🤔", "😴", "🥳", "🤩", "😇", "🤠", "🥷", "🧙", "🦸",
    "🤖", "👾", "👽", "💀", "🎃", "🐶", "🐱", "🐭", "🐹", "🐰", "🦊", "🐻", "🐼", "🐨", "🐯", "🦁",
    "🐮", "🐷", "🐸", "🐵", "🐔", "🐧", "🦉", "🦄", "🐝", "🐙", "🐢", "🐳", "🦖", "🐉", "🌵", "🌻",
    "🍀", "🍄", "🌈", "🍎", "🍋", "🥑", "🍕", "🍣", "🧋", "🍩", "🎨", "🎲", "🏆", "🚀", "🔥", "💎",
];

/// 頭像的圖示：[`AGENT_ICONS`] 或 [`AGENT_EMOJI`] 之一
pub fn agent_icon_ok(s: &str) -> bool {
    AGENT_ICONS.contains(&s) || AGENT_EMOJI.contains(&s)
}

/// Agent 頭像可選的顏色 (沒有設定時由名稱決定)
pub const AGENT_COLORS: &[&str] = &[
    "blue", "violet", "fuchsia", "rose", "orange", "amber", "green", "teal", "indigo", "sky", "cyan", "lime", "pink",
    "red", "brown", "gray",
];

/// Agent 頭像的圖示 ([`agent_icon_ok`]；大小寫、空白不同都拒絕)
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct AgentIcon(String);

impl AgentIcon {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for AgentIcon {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if agent_icon_ok(&s) {
            Ok(Self(s))
        } else {
            Err(serde::de::Error::custom("invalid icon"))
        }
    }
}

/// Agent 頭像的顏色 ([`AGENT_COLORS`] 之一；大小寫、空白不同都拒絕)
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct AgentColor(String);

impl AgentColor {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for AgentColor {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if AGENT_COLORS.contains(&s.as_str()) {
            Ok(Self(s))
        } else {
            Err(serde::de::Error::custom("invalid color"))
        }
    }
}

/// 必填、可為 `null` 的 permission mode (省略時拒絕，不當成 `null`)
fn required_permission_mode<'de, D: Deserializer<'de>>(d: D) -> Result<Option<PermissionMode>, D::Error> {
    Option::<PermissionMode>::deserialize(d)
}

/// 必填、可為 `null` 的模型 (省略時拒絕，不當成 `null`)
fn required_model<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Model>, D::Error> {
    Option::<Model>::deserialize(d)
}

/// Agent 名稱的清單：最多 `MAX` 個、不重複
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
#[serde(transparent)]
pub struct Names<const MAX: usize>(Vec<Name>);

impl<const MAX: usize> Names<MAX> {
    pub fn items(&self) -> &[Name] {
        &self.0
    }
}

impl<'de, const MAX: usize> Deserialize<'de> for Names<MAX> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Vec::<Name>::deserialize(d)?;
        if v.len() > MAX {
            return Err(serde::de::Error::custom("too many agents"));
        }
        if v.iter().enumerate().any(|(i, n)| v[..i].contains(n)) {
            return Err(serde::de::Error::custom("duplicate agent"));
        }
        Ok(Self(v))
    }
}

/// 單行文字的清單：每項 1..=`ITEM` bytes、最多 `MAX` 項，不含控制、bidi、零寬字元與換行
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
#[serde(transparent)]
pub struct Words<const MAX: usize, const ITEM: usize>(Vec<String>);

impl<const MAX: usize, const ITEM: usize> Words<MAX, ITEM> {
    pub fn items(&self) -> &[String] {
        &self.0
    }
}

impl<'de, const MAX: usize, const ITEM: usize> Deserialize<'de> for Words<MAX, ITEM> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Vec::<String>::deserialize(d)?;
        if v.len() > MAX {
            return Err(serde::de::Error::custom("too many items"));
        }
        for s in &v {
            if s.is_empty() || s.len() > ITEM || s.chars().any(char::is_whitespace) {
                return Err(serde::de::Error::custom("invalid item"));
            }
            check_text("item", s, false).map_err(serde::de::Error::custom)?;
        }
        Ok(Self(v))
    }
}

/// 長文字 (CLAUDE.md、settings.json)：最多 `MAX` bytes，可換行，不含其他控制、bidi、零寬字元
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Document<const MAX: usize>(String);

impl<const MAX: usize> Document<MAX> {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de, const MAX: usize> Deserialize<'de> for Document<MAX> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if s.len() > MAX {
            return Err(serde::de::Error::custom("too long"));
        }
        // tab 也接受 (程式碼區塊)
        check_text("text", &s.replace('\t', " "), true).map_err(serde::de::Error::custom)?;
        Ok(Self(s))
    }
}

/// CLAUDE.md、settings.json 的上限 (core 另有自己的檢查)
pub const MAX_DOCUMENT: usize = 64 * 1024;

// ---------------------------------------------------------------- 參數

/// `agents.get`、`environments.delete` 等：一個名稱
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ByName {
    pub name: Name,
}

/// `repos.remove`：Agent 登記的 repo 路徑 (1..=1024 bytes，不含控制與隱藏字元；不要求 NFC，
/// core 以位元組完全相等比對登記的路徑)
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(transparent)]
pub struct RepoPath(String);

impl RepoPath {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        let bad = |reason| Invalid { field: "path", reason };
        if s.is_empty() || s.len() > 1024 {
            return Err(bad("must be 1-1024 bytes"));
        }
        if s.chars().any(crate::text::is_hidden) {
            return Err(bad("control or hidden characters are not allowed"));
        }
        Ok(Self(s.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for RepoPath {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        RepoPath::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RepoRemove {
    pub agent: Name,
    pub path: RepoPath,
}

/// 改名：Agent 或 Environment 的舊名與新名
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Rename {
    pub name: Name,
    pub to: Name,
}

/// `agents.save`：新增或更新 Agent (Environment、模型、權限模式、指揮)
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AgentSave {
    pub name: Name,
    pub environment: Name,
    /// claude 的 `--model`；`null` 為 Claude Code 的預設
    #[serde(deserialize_with = "required_model")]
    pub model: Option<Model>,
    /// `permissions.defaultMode`；`null` 為 settings.json 的值
    #[serde(deserialize_with = "required_permission_mode")]
    pub permission_mode: Option<PermissionMode>,
    /// 開了 `coordinate` 時可指揮的其他 Agent：空為只有自己，`["*"]` 為全部 (`docs/web/threads.md`)
    pub coordinates: Coordinates,
    /// 可以把檔案交給哪些 Agent；省略為保留原值 (新建時為不能交接)，`["*"]` 為全部
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub handoff_to: Option<Coordinates>,
    /// 可以使用的 MCP Server (所在 Environment 的)；省略為保留原值 (新建、換 Environment 時為不能使用)
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub mcp: Option<crate::mcp_servers::McpNames>,
    /// 工作模式 ([`MODES`])；省略為保留原值 (新建時為只有對話)
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub modes: Option<Modes>,
    /// Thread 最多幾層；省略為保留原值 (新建時為 1)
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub thread_depth: Option<ThreadDepth>,
    /// effort ([`EFFORTS`])：省略為保留原值，`null` 為 Claude Code 的預設
    #[serde(default, deserialize_with = "nullable", skip_serializing_if = "Option::is_none")]
    pub effort: Option<Option<Effort>>,
    /// 主對話可以代你核准的 Thread 請求 ([`APPROVABLE`])；省略為保留原值 (新建時為 core 的預設)，空為關閉
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub approves: Option<Approves>,
    /// 指揮的細項；省略為保留原值 (新建時為預設)
    #[serde(default, deserialize_with = "conduct", skip_serializing_if = "Option::is_none")]
    pub conduct: Option<Conduct>,
    /// 頭像的圖示；`null` 或省略為名稱的第一個字
    #[serde(default)]
    pub icon: Option<AgentIcon>,
    /// 頭像的顏色；省略為保留原值，`null` 為由名稱決定
    #[serde(default, deserialize_with = "nullable", skip_serializing_if = "Option::is_none")]
    pub color: Option<Option<AgentColor>>,
    /// 頭像只有圖示、沒有底色；省略為保留原值 (新建時為圓框)
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub icon_only: Option<bool>,
    /// 同時執行的任務回合上限；省略為 1
    #[serde(default)]
    pub parallel: Parallel,
    /// 自動壓縮：0 關閉；`null` 或省略為開啟
    #[serde(default)]
    pub compact: Option<Compact>,
    /// 關掉的內建 tool；省略為不關
    #[serde(default)]
    pub disabled_tools: DisabledTools,
    /// 自動壓縮的 context 容量 (token)；`null` 或省略為 [`DEFAULT_COMPACT_TOKENS`]
    #[serde(default)]
    pub compact_tokens: Option<CompactTokens>,
    /// `false` 關閉 1M context；`null` 或省略為 Claude Code 的預設
    #[serde(default)]
    pub context_1m: Option<bool>,
    /// subagent 的模型；`null` 或省略為 Claude Code 的預設
    #[serde(default)]
    pub subagent_model: Option<Model>,
    /// 擋下整份讀取的大小 (bytes，0 關閉)；`null` 或省略為 uran 的預設
    #[serde(default)]
    pub read_gate: Option<ReadGate>,
    /// 等待中的核准上限；省略為保留原值，`null` 為 [`DEFAULT_PENDING_APPROVALS`]
    #[serde(default, deserialize_with = "nullable", skip_serializing_if = "Option::is_none")]
    pub pending_approvals: Option<Option<PendingApprovals>>,
    /// 其中同一種操作的上限；省略為保留原值，`null` 為 [`DEFAULT_PENDING_PER_ACTION`]
    #[serde(default, deserialize_with = "nullable", skip_serializing_if = "Option::is_none")]
    pub pending_per_action: Option<Option<PendingPerAction>>,
    /// `false` 不能發瀏覽器通知 (`notify_user`)；省略為保留原值，`null` 為可以
    #[serde(default, deserialize_with = "nullable", skip_serializing_if = "Option::is_none")]
    pub notify: Option<Option<bool>>,
    /// 可以記下追認 (`docs/web/confirmations.md`)；省略為保留原值 (新建時為開)
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub confirm_later: Option<bool>,
    /// 回合不順時請它檢討 (`docs/improve.md`)；省略為保留原值 (新建時為開)
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub retro: Option<bool>,
    /// 從使用者重複的指示提出流程 (`docs/web/flows.md`)；省略為保留原值 (新建時為開)
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub learn_flows: Option<bool>,
    /// 可以自己調整設定 (`tune_self`)；省略為保留原值 (新建時為開)，下面四個相同
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub tune_self: Option<bool>,
    /// 可以提出改設定的請求 (`propose_setting`)
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub propose_setting: Option<bool>,
    /// 可以起草 uran 的 Issue (`draft_issue`)
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub draft_issue: Option<bool>,
    /// 可以申請開始套件學習模式 (`request_learn_mode`)
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub request_learn_mode: Option<bool>,
    /// 載入內建的 `uran` Skill
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub uran_skill: Option<bool>,
    /// 可以用 `uran-browser` 操作瀏覽器
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub browse: Option<bool>,
    /// 配額用完而中斷的回合；省略為保留原值，`null` 為 `auto` ([`QUOTA_RESUME`])
    #[serde(default, deserialize_with = "nullable", skip_serializing_if = "Option::is_none")]
    pub quota_resume: Option<Option<QuotaResume>>,
    /// 檔案放在哪裡；省略為保留原值 (新建時為 `mac`)。下次 `uran start` 才搬移
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub files: Option<FilesAt>,
    /// 遠端控制：daemon 常駐 Remote Control 的 server；省略為保留原值 (新建時為關)
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub remote: Option<bool>,
}

/// 遠端控制的狀態 ([`RemoteView::state`])：啟動中、可以連線、要先 `/login`、要先在終端機確認一次、
/// 由終端機的 `uran agent --remote` 開著、開始不了或斷線 (稍後自動再試)、設定的總開關關著
pub const REMOTE_STATES: [&str; 7] = ["starting", "on", "login", "setup", "terminal", "retry", "disabled"];

/// 遠端控制的狀態與最近的遠端對話 (唯讀)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteView {
    /// [`REMOTE_STATES`] 之一
    #[serde(deserialize_with = "remote_state")]
    pub state: String,
    /// `retry` 的原因 (已遮蔽)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// 在 Claude 開啟的網址 ([`remote_url_ok`])
    #[serde(default, deserialize_with = "remote_url", skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// 最近的遠端對話，新的在前
    #[serde(default)]
    pub chats: Vec<RemoteChat>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteChat {
    /// `agents.remote_chat` 的 id；不是 UUID (不能查看內容) 時省略
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<ChatId>,
    /// 第一則訊息 (已遮蔽、截短)；讀不到時為空
    pub title: String,
    pub last_ms: i64,
}

/// `agents.remote_chat`：Agent 的一段遠端對話 (只能是 [`RemoteView::chats`] 列出的)
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RemoteChatRead {
    pub name: Name,
    pub id: ChatId,
}

/// `agents.remote_chat` 的結果：最後的內容 (已遮蔽)，唯讀
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteLog {
    /// 第一則訊息；讀不到時為空
    pub title: String,
    pub last_ms: i64,
    pub events: Vec<ChatEvent>,
    /// 前面還有沒列出的
    pub truncated: bool,
}

/// `https://claude.ai/code` 開頭，之後只有網址常見的 ASCII 字元 (內容來自容器，不可信)
pub fn remote_url_ok(s: &str) -> bool {
    s.len() <= 300
        && s.strip_prefix("https://claude.ai/code")
            .is_some_and(|rest| (rest.is_empty() || rest.starts_with(['/', '?'])) && rest.bytes().all(remote_url_byte))
}

/// [`remote_url_ok`] 的網址在 `https://claude.ai/code` 之後可用的字元
pub fn remote_url_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'/' | b'?' | b'=' | b'&' | b'_' | b'-')
}

fn remote_state<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if REMOTE_STATES.contains(&s.as_str()) {
        Ok(s)
    } else {
        Err(serde::de::Error::custom("invalid remote state"))
    }
}

fn remote_url<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    match Option::<String>::deserialize(d)? {
        Some(s) if !remote_url_ok(&s) => Err(serde::de::Error::custom("invalid remote url")),
        v => Ok(v),
    }
}

/// Agent 的檔案放在這台電腦的 workspace (`mac`)，或容器引擎的虛擬機 (`vm`)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FilesAt {
    #[default]
    Mac,
    Vm,
}

/// Agent 的檔案的位置
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FilesView {
    /// 設定的位置
    pub want: FilesAt,
    /// 實際的位置；與 `want` 不同時，下次 `uran start` 搬移
    pub now: FilesAt,
    /// 上一次沒搬成的原因
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// [`QUOTA_RESUME`] 之一 (只收小寫的這三個字)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuotaResume {
    Auto,
    Notify,
    Off,
}

impl QuotaResume {
    pub fn as_str(self) -> &'static str {
        match self {
            QuotaResume::Auto => QUOTA_RESUME[0],
            QuotaResume::Notify => QUOTA_RESUME[1],
            QuotaResume::Off => QUOTA_RESUME[2],
        }
    }
}

/// `agents.file`：Agent 的 CLAUDE.md (`memory`，workspace 內) 或 Tool 權限 (`settings`)
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AgentFile {
    pub name: Name,
    pub file: AgentFileKind,
    pub text: Document<MAX_DOCUMENT>,
    /// 開頁時讀到的內容的 SHA-256 (`agents.get` 的 `memory_sha256`、`settings_sha256`)：
    /// 檔案之後被改過 (例如 Agent 自己改了 CLAUDE.md) 時 core 拒絕，不蓋掉別人的修改
    pub base: Sha256Hex,
}

/// `agents.file` 的結果：存好的內容在頁面上的樣子 (遮蔽秘密與隱藏字元) 與它的 SHA-256，
/// 頁面以它當作下一次儲存的 `base`，不必等重新讀取
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AgentFileSaved {
    pub text: String,
    pub sha256: Sha256Hex,
}

/// SHA-256：64 個小寫 hex (位元組完全相等比對，不接受大寫或其他長度)
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Sha256Hex(String);

impl Sha256Hex {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        if s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            Ok(Self(s.to_string()))
        } else {
            Err(Invalid {
                field: "base",
                reason: "must be 64 lowercase hex digits",
            })
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for Sha256Hex {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Sha256Hex::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AgentFileKind {
    Memory,
    Settings,
}

/// `environments.save`：新增或更新 Environment
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentSave {
    pub name: Name,
    /// `inherit`、`append`、`ignore`
    pub domains_mode: String,
    pub domains: Words<500, 254>,
    pub packages_mode: String,
    pub npm: Words<500, 214>,
    pub nuget: Words<500, 214>,
    pub pypi: Words<500, 214>,
    /// `approve`、`deny`
    pub package_requests: String,
    /// `idle`、`always`
    pub lifecycle: String,
    #[serde(deserialize_with = "bounded::<_, 5, 1440>")]
    pub idle_minutes: u16,
    /// Environment 的 CLAUDE.md；省略時不變
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<Document<MAX_DOCUMENT>>,
    /// 新增：同名的已存在時拒絕，不覆寫
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub create: bool,
}

/// `tasks.mr`：由既有的 MR 或 Issue 建立任務 (amend 任務；review 的結論可放在內文)
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TaskMr {
    /// 省略為 `mr`
    #[serde(default)]
    pub kind: ItemKind,
    /// 專案 id 或 `group/project`
    pub project: String,
    pub iid: Id,
    /// 省略時不指定 (由 Agent 在 session 中 claim)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<Name>,
    pub body: Document<{ 64 * 1024 }>,
    /// 建立後立即開始：排入分派佇列 (同 `tasks.dispatch` 的 `start`)，daemon 向 GitLab 確認後開始；需要 `agent`
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub start: bool,
}

/// `tasks.dispatch` 一次最多的項目數
pub const MAX_DISPATCH: usize = 50;

/// `tasks.dispatch` 的一項：MR 或 Issue (專案 id 或 `group/project` 由 core 檢查，同 `tasks.mr`)
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DispatchItem {
    pub kind: ItemKind,
    pub project: String,
    pub iid: Id,
}

/// `tasks.dispatch` 的項目：1 到 [`MAX_DISPATCH`] 項、不重複
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct DispatchItems(Vec<DispatchItem>);

impl DispatchItems {
    pub fn items(&self) -> &[DispatchItem] {
        &self.0
    }
}

impl<'de> Deserialize<'de> for DispatchItems {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Vec::<DispatchItem>::deserialize(d)?;
        if v.is_empty() || v.len() > MAX_DISPATCH {
            return Err(serde::de::Error::custom("items must have 1 to 50 entries"));
        }
        if v.iter().enumerate().any(|(i, x)| v[..i].contains(x)) {
            return Err(serde::de::Error::custom("items are listed twice"));
        }
        Ok(Self(v))
    }
}

/// `tasks.dispatch`：一次把多個 MR、Issue 分派給一個 Agent (各建立一個指定給它的任務)。
/// `start` 時依 `agents.<名稱>.parallel` 開始，超過的排隊 (不受信任的不排隊，要個別確認後開始)
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TaskDispatch {
    pub agent: Name,
    pub items: DispatchItems,
    /// 每個任務共用的內文 (給 Agent 的說明)
    pub body: Document<{ 16 * 1024 }>,
    pub start: bool,
}

/// `tasks.dispatch` 的結果：建立的任務 (失敗的附原因)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Dispatched {
    pub results: Vec<DispatchResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DispatchResult {
    pub kind: String,
    pub project: String,
    pub iid: u64,
    /// 建立的任務；失敗時為 `None`
    pub task_id: Option<u64>,
    /// `queued` (排隊等開始)、`assigned` (只指定，不開始)、`failed`
    pub state: String,
    /// 失敗或不排隊的原因
    pub note: Option<String>,
}

/// `tasks.answer`：回答 agent 的提問 (core 另檢查 4000 字元)
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TaskAnswer {
    pub question_id: Id,
    pub text: Answer,
}

/// 回答：1..=16 KiB，可換行，不含其他控制、bidi、零寬字元
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Answer(Document<{ 16 * 1024 }>);

impl Answer {
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl<'de> Deserialize<'de> for Answer {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let doc = Document::deserialize(d)?;
        if doc.as_str().trim().is_empty() {
            return Err(serde::de::Error::custom("empty"));
        }
        Ok(Self(doc))
    }
}

/// GitLab 項目的類型
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    #[default]
    Mr,
    Issue,
}

impl ItemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mr => "mr",
            Self::Issue => "issue",
        }
    }
}

/// `tasks.transfer`：使用者把 claim 中的任務轉給另一個 Agent
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TaskTransfer {
    pub id: Id,
    pub to: Name,
}

/// 使用者層級 (`~/.uran/claude/`) 可在 WebUI 編輯的檔案：CLAUDE.md、settings.json 與 status line 腳本
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ClaudeUserFile {
    Memory,
    Settings,
    /// `hooks/statusline.sh`：managed 的 statusLine 在 settings.json 沒有自己的 `statusLine` 時執行它
    Statusline,
}

/// `claude.set`：使用者層級的 CLAUDE.md、settings.json 或 status line 腳本 (空白為停用)
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ClaudeSet {
    pub file: ClaudeUserFile,
    pub text: Document<{ 256 * 1024 }>,
    /// 已確認高風險的變更 (hooks、permissions、env、apiKeyHelper 等)
    #[serde(default)]
    pub confirmed: bool,
}

/// `environments.claude_set`：Environment 的 CLAUDE.md 或 settings.json (容器內的 `~/.claude/`)
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EnvClaudeSet {
    pub name: Name,
    pub file: AgentFileKind,
    pub text: Document<{ 256 * 1024 }>,
    #[serde(default)]
    pub confirmed: bool,
}

/// `environments.claude_edit`：讓 Agent 修改 Environment 的 Claude 設定 `minutes` 分鐘 (等沒有 session 才生效)
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EnvClaudeEdit {
    pub name: Name,
    #[serde(deserialize_with = "bounded::<_, 1, 480>")]
    pub minutes: u16,
}

/// `environments.claude_review`：Agent 修改後的提案，套用或捨棄
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EnvClaudeReview {
    pub name: Name,
    pub apply: bool,
}

/// `environments.components_set`：環境元件改成 `components` (在背景安裝；進度在 [`EnvironmentView::components_job`])
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EnvComponentsSet {
    pub name: Name,
    /// 畫面載入時的清單：與目前的不同時拒絕 (不蓋掉 Agent 申請或其他分頁剛加入的)
    pub from: Words<{ crate::MAX_COMPONENTS }, 32>,
    /// 新的清單 (`<種類>@<版本>`；同一種的第一個是預設版本)
    pub components: Words<{ crate::MAX_COMPONENTS }, 32>,
    /// 已安裝的也更新到官方 image 目前的內容
    #[serde(default)]
    pub update: bool,
    /// 開放 crates.io 的網域
    #[serde(default)]
    pub crates_io: bool,
    /// 放行建立未滿 3 天的 image
    #[serde(default)]
    pub allow_recent: bool,
}

/// `environments.component_versions`：官方 image 有的版本
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ComponentVersions {
    pub kind: crate::ComponentKind,
}

/// `environments.component_versions` 的結果 (新到舊)；`environments.components_check` 的結果 (有更新的元件)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ComponentList {
    pub items: Vec<String>,
}

/// `forward.start`：轉送 Environment 容器內的 port 到主機 127.0.0.1 (分鐘數有上限)
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ForwardStart {
    pub environment: Name,
    /// 容器內的 port
    #[serde(deserialize_with = "port")]
    pub port: u16,
    /// 主機的 port ([`MIN_HOST_PORT`] 以上；省略時同容器的 port)。兩個 Environment 的服務用同一個容器 port 時，
    /// 以不同的主機 port 轉送。永久轉送只能與容器的 port 相同 (設定只記一個 port)
    #[serde(default, deserialize_with = "host_port", skip_serializing_if = "Option::is_none")]
    pub host_port: Option<u16>,
    #[serde(deserialize_with = "bounded::<_, 1, 480>")]
    pub minutes: u16,
    /// 永久轉送 (寫入 Environment 的 `forwards`，重啟後恢復；`minutes` 不用)
    #[serde(default)]
    pub permanent: bool,
    /// 改以 `https://<名稱>.localhost:<web.dev_port>` 開啟：不佔用主機的其他 port，不可同時給 `host_port`
    #[serde(default, deserialize_with = "some_https", skip_serializing_if = "Option::is_none")]
    pub https: Option<HttpsName>,
}

impl ForwardStart {
    /// 主機的 port (省略時同容器的 port)
    pub fn host(&self) -> u16 {
        self.host_port.unwrap_or(self.port)
    }
}

/// 主機的 port 下限：特權 port 不轉送 (與 `uran forward` 相同)
pub const MIN_HOST_PORT: u16 = 1024;

/// `forward.db`：轉送內建 PostgreSQL 到主機的 127.0.0.1:<port> (分鐘數有上限)；停止用 `forward.stop`
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DbForwardStart {
    #[serde(deserialize_with = "port")]
    pub port: u16,
    #[serde(deserialize_with = "bounded::<_, 1, 480>")]
    pub minutes: u16,
    /// 永久轉送 (寫入 `db.forward`，重啟後恢復；`minutes` 不用)
    #[serde(default)]
    pub permanent: bool,
}

/// `forward.stop`：主機的 port 與它轉送的對象 (Environment；省略時為內建 PostgreSQL)。
/// 對象與 port 都要相符才停止 (不會停掉別的 Environment 的轉送)；`permanent` 分開永久與暫時的轉送
/// (同一個主機 port 可能有等待中的永久轉送與執行中的暫時轉送)
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ForwardStop {
    #[serde(deserialize_with = "port")]
    pub port: u16,
    #[serde(default, deserialize_with = "some_name", skip_serializing_if = "Option::is_none")]
    pub environment: Option<Name>,
    /// 停止永久轉送 (從設定移除)；省略時只停止暫時轉送
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub permanent: bool,
    /// HTTPS 轉送以名稱辨識 (都在同一個主機 port)；省略時是以主機 port 開啟的轉送
    #[serde(default, deserialize_with = "some_https", skip_serializing_if = "Option::is_none")]
    pub https: Option<HttpsName>,
}

/// `hosts.egress`：對外網路經這台的主機，另外只給它的一個網域或 `host:port`
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HostEgressSet {
    pub host: Name,
    #[serde(deserialize_with = "entry")]
    pub value: String,
    /// `false` 為收回
    pub allow: bool,
}

/// 只收正規的寫法
fn entry<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    match crate::parse_domain(&s) {
        Ok((canon, _)) if canon == s => Ok(s),
        _ => Err(serde::de::Error::custom("not a domain")),
    }
}

/// `hosts.port`：其他主機的轉送在這台電腦用哪個 port
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HostPort {
    pub host: Name,
    /// 那一台的主機 port
    #[serde(deserialize_with = "port")]
    pub port: u16,
    /// 這台電腦的 port；省略時自動選
    #[serde(default, deserialize_with = "host_port", skip_serializing_if = "Option::is_none")]
    pub local_port: Option<u16>,
}

/// 有給就要是名稱 (`null` 不等於省略：拒絕)
fn some_name<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Name>, D::Error> {
    Name::deserialize(d).map(Some)
}

/// 執行編號的上限 (並行數最多 4，留餘裕)
pub const MAX_RUN_SLOT: u16 = 999;

/// session id：16 個小寫 hex (core 的 `uran agent` session 也用這個規則)
pub fn session_ok(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// 結果中的 session id：空字串或 [`session_ok`]，其他一律拒絕
fn session_id<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if s.is_empty() || session_ok(&s) {
        Ok(s)
    } else {
        Err(serde::de::Error::custom("invalid session id"))
    }
}

fn host_port<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u16>, D::Error> {
    let v = u16::deserialize(d)?;
    if v >= MIN_HOST_PORT {
        Ok(Some(v))
    } else {
        Err(serde::de::Error::custom("host_port must be 1024 to 65535"))
    }
}

fn port<'de, D: Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    let v = u16::deserialize(d)?;
    if v >= 1 {
        Ok(v)
    } else {
        Err(serde::de::Error::custom("invalid port"))
    }
}

// ---------------------------------------------------------------- 結果

/// 一則核准的檢討
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LessonView {
    pub id: u64,
    pub lesson: String,
    pub reason: String,
}

/// `agents.lesson_remove`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LessonRemove {
    pub name: Name,
    pub id: Id,
}

/// `agents.get`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AgentDetail {
    pub name: String,
    pub environment: String,
    /// claude 的 `--model`；`None` 為 Claude Code 的預設
    pub model: Option<String>,
    /// `permissions.defaultMode`；`None` 為 settings.json 的值
    pub permission_mode: Option<String>,
    /// 開了 `coordinate` 時可指揮的其他 Agent：空為只有自己，`["*"]` 為全部
    pub coordinates: Vec<String>,
    /// 可以把檔案交給哪些 Agent：空為不能交接，`["*"]` 為全部
    #[serde(default)]
    pub handoff_to: Vec<String>,
    /// 可以使用的 MCP Server：空為不能使用
    #[serde(default)]
    pub mcp: Vec<String>,
    /// 工作模式 ([`MODES`])；空為只有對話
    #[serde(default)]
    pub modes: Vec<String>,
    /// Thread 最多幾層 (1..=[`MAX_THREAD_DEPTH`])
    #[serde(default = "one")]
    pub thread_depth: u8,
    /// effort ([`EFFORTS`])；`None` 為 Claude Code 的預設
    #[serde(default)]
    pub effort: Option<String>,
    /// 主對話可以代你核准的 Thread 請求 ([`APPROVABLE`]；省略設定時為 core 的預設)
    #[serde(default)]
    pub approves: Vec<String>,
    /// 指揮的細項 (省略設定時為預設)
    #[serde(default)]
    pub conduct: Conduct,
    /// 頭像的圖示 ([`AGENT_ICONS`])；`None` 為名稱的第一個字
    #[serde(default)]
    pub icon: Option<String>,
    /// 頭像的顏色 ([`AGENT_COLORS`])；`None` 為由名稱決定
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// 頭像只有圖示、沒有底色
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub icon_only: bool,
    /// 同時執行的任務回合上限
    #[serde(default = "one")]
    pub parallel: u8,
    /// 自動壓縮：`Some(0)` 關閉；`None` 為開啟
    #[serde(default)]
    pub compact: Option<u8>,
    /// 關掉的內建 tool ([`BUILTIN_TOOLS`])
    #[serde(default)]
    pub disabled_tools: Vec<String>,
    /// 自動壓縮的 context 容量 (token)；`None` 為 [`DEFAULT_COMPACT_TOKENS`]
    #[serde(default)]
    pub compact_tokens: Option<u32>,
    /// `Some(false)` 關閉 1M context
    #[serde(default)]
    pub context_1m: Option<bool>,
    /// subagent 的模型；`None` 為 Claude Code 的預設
    #[serde(default)]
    pub subagent_model: Option<String>,
    /// 擋下整份讀取的大小 (bytes，0 關閉)；`None` 為 uran 的預設
    #[serde(default)]
    pub read_gate: Option<u32>,
    /// 等待中的核准上限；`None` 為 [`DEFAULT_PENDING_APPROVALS`]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_approvals: Option<u8>,
    /// 其中同一種操作的上限；`None` 為 [`DEFAULT_PENDING_PER_ACTION`]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_per_action: Option<u8>,
    /// `Some(false)` 不能發瀏覽器通知；`None` 為可以
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify: Option<bool>,
    /// 可以記下追認
    #[serde(default = "yes")]
    pub confirm_later: bool,
    /// 回合不順時請它檢討
    #[serde(default = "yes")]
    pub retro: bool,
    /// 從使用者重複的指示提出流程
    #[serde(default = "yes")]
    pub learn_flows: bool,
    /// 可以自己調整設定
    #[serde(default = "yes")]
    pub tune_self: bool,
    /// 可以提出改設定的請求
    #[serde(default = "yes")]
    pub propose_setting: bool,
    /// 可以起草 uran 的 Issue
    #[serde(default = "yes")]
    pub draft_issue: bool,
    /// 可以申請開始套件學習模式
    #[serde(default = "yes")]
    pub request_learn_mode: bool,
    /// 載入內建的 `uran` Skill
    #[serde(default = "yes")]
    pub uran_skill: bool,
    /// 可以用 `uran-browser` 操作瀏覽器
    #[serde(default = "yes")]
    pub browse: bool,
    /// 核准的檢討 (`lessons.md`)
    #[serde(default)]
    pub lessons: Vec<LessonView>,
    /// 配額用完而中斷的回合 ([`QUOTA_RESUME`])；`None` 為 `auto`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_resume: Option<String>,
    /// 檔案的位置；`None` 為不能選 (容器引擎沒有虛擬機的 Linux，且檔案都在 workspace)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<FilesView>,
    /// 遠端控制
    #[serde(default)]
    pub remote: bool,
    /// `/workspace/<name>/CLAUDE.md` (沒有時為空字串)
    pub memory: String,
    /// `~/.uran/agents/<name>/settings.json`
    pub settings: String,
    /// `memory`、`settings` (上面顯示的文字) 的 SHA-256：儲存時當作 `agents.file` 的 `base`
    pub memory_sha256: String,
    pub settings_sha256: String,
    /// 近 7 天的用量 (Claude Code 的 hook 回報)
    pub usage: UsageView,
}

/// hook 回報的用量 (agent 可以偽造，只用於統計與工作中不休眠的判斷)
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UsageView {
    pub tools: Vec<ToolCount>,
    pub skills: Vec<SkillCount>,
    pub tokens: Vec<TokenView>,
    /// 最後一筆回報的時間 (epoch 毫秒)
    pub last_ms: Option<i64>,
    /// 近 24 小時有超過 2 分鐘的 Auto 執行，期間卻沒有任何回報：hook 可能沒有作用 (組織設定停用 hook 等)
    pub hook_warning: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ToolCount {
    pub name: String,
    pub count: u64,
    pub failures: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SkillCount {
    pub name: String,
    pub count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TokenView {
    pub model: String,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_creation: u64,
    pub turns: u64,
    /// 金額 (百萬分之一 USD)：`claude -p` 回合的 `result`，互動 session 沒有
    #[serde(default)]
    pub cost_micro_usd: u64,
}

/// 「讓 Agent 修改 Claude 設定」的狀態與 (檢視中時的) 提案
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ClaudeEditView {
    pub phase: String,
    pub minutes: u64,
    /// 生效中時的到期時間
    pub until_ms: Option<i64>,
    /// 檢視中：Environment 層的新內容與無法表達的變更
    pub proposal: Option<ClaudeProposalView>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ClaudeProposalView {
    pub settings: String,
    pub memory: String,
    pub lost: Vec<String>,
    /// 高風險的變更 (hooks、permissions、env 等)
    pub risky: Vec<String>,
}

/// `environments.list` 的一項
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentView {
    pub name: String,
    pub domains_mode: String,
    pub domains: Vec<String>,
    pub packages_mode: String,
    pub npm: Vec<String>,
    pub nuget: Vec<String>,
    pub pypi: Vec<String>,
    pub package_requests: String,
    pub lifecycle: String,
    pub idle_minutes: u32,
    pub memory: String,
    /// 實際的網域與套件數 (含繼承的)
    pub effective_domains: u32,
    pub effective_packages: u32,
    pub agents: Vec<String>,
    /// 永久轉送的 port (HTTPS 的見 `forward.list`)
    pub forwards: Vec<u16>,
    /// SSH 金鑰 (以 `ssh.add`、`ssh.remove` 或 `uran ssh` 變更)
    pub ssh: Vec<crate::ssh::SshKeyView>,
    /// 給 agent 的 secret，不含值 (以 `env_secrets.set`、`env_secrets.unset` 或 `uran env secret` 變更)
    pub secrets: Vec<crate::env_secrets::EnvSecretView>,
    /// 給 agent 的機密檔案，不含內容 (以 `env_secret_files.*` 或 `uran env secret-file` 變更)
    pub secret_files: Vec<crate::env_secret_files::SecretFileView>,
    /// 可接的 MCP Server (以 `mcp.add`、`mcp.remove` 或 `uran env mcp` 變更)
    pub mcp: Vec<crate::mcp_servers::McpServerView>,
    /// Environment 的 settings.json (與全域合併後成為容器內的 `~/.claude/settings.json`)
    pub settings: String,
    /// 「讓 Agent 修改 Claude 設定」：`pending_on`、`on`、`pending_off`、`review`；沒有時為 null
    pub claude_edit: Option<ClaudeEditView>,
    /// 容器的狀態：`running`、`stopped`、`unknown`
    pub container: String,
    /// 環境元件 (依設定的順序)
    pub components: Vec<ComponentView>,
    /// 進行中或失敗的安裝；沒有時為 null
    pub components_job: Option<ComponentsJobView>,
    /// 已可連 crates.io 的網域
    pub crates_io: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ComponentView {
    /// `<種類>@<版本>`
    pub component: String,
    /// 完整的版本與 image 的 digest；還沒安裝時為 null
    pub version: Option<String>,
    pub digest: Option<String>,
    pub installed_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ComponentsJobView {
    pub components: Vec<String>,
    /// 失敗的原因；進行中為 null
    pub error: Option<String>,
}

/// `auto.status` 的一個 Agent (有執行中的任務回合的)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AutoAgentView {
    pub name: String,
    pub environment: String,
    /// 執行中的任務
    pub running: Vec<AutoRunView>,
}

/// 任務回合的一次執行 (使用者開始的；舊版 Auto 的紀錄也在)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AutoRunView {
    pub run_id: u64,
    pub agent: String,
    /// 執行的 headless session id (16 個小寫 hex；格式不符的舊紀錄為空字串)
    #[serde(deserialize_with = "session_id")]
    pub session: String,
    /// 同一個 Agent 的第幾個執行 (1..=[`MAX_RUN_SLOT`]；舊紀錄為 0)
    #[serde(deserialize_with = "bounded::<_, 0, MAX_RUN_SLOT>")]
    pub slot: u16,
    pub task_id: u64,
    pub task_title: Option<String>,
    pub started_ms: i64,
    pub ended_ms: Option<i64>,
    /// `done: …`、`failed: …` (agent 寫的結果或失敗原因)
    pub result: Option<String>,
    /// 任務的來源 (看板的卡片)
    #[serde(default)]
    pub origin: Option<TaskOrigin>,
    /// 這個 session 的用量 (hook 回報；沒有 session id 或沒有回報時為 null)
    #[serde(default)]
    pub usage: Option<RunUsage>,
}

/// 任務的來源：`kind` 為 `mr`、`issue`、`repo` (agent 以 clone 建立) 或 `manual` (CLI、WebUI 手動新增)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TaskOrigin {
    pub kind: String,
    /// GitLab 的 `group/project`
    pub project: Option<String>,
    pub iid: Option<u64>,
    /// 只在 `gitlab.url` 之下的 https 網址
    pub url: Option<String>,
}

/// 一次執行的用量：hook 回報，agent 可以偽造或不送，僅供參考
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RunUsage {
    /// tool 的次數 (含失敗)
    pub tools: u64,
    pub failures: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub cache_creation_tokens: u64,
    /// 金額 (百萬分之一 USD)
    #[serde(default)]
    pub cost_micro_usd: u64,
    pub last_tool: Option<String>,
    pub last_ms: Option<i64>,
}

/// 等待中 (queued) 的任務與它在等什麼
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AutoWaiting {
    pub task_id: u64,
    pub title: String,
    pub agent: Option<String>,
    pub reason: String,
    #[serde(default)]
    pub origin: Option<TaskOrigin>,
}

/// 處理中 (claimed) 但沒有任務回合的任務：Thread 的任務、在對話或 `uran agent` 的 session 中接手的任務
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AutoActive {
    pub task_id: u64,
    pub title: String,
    pub agent: String,
    /// 在對話 (含 Thread) 中處理的為對話的狀態 (`running`、`waiting`、`idle`、`review`、`failed`) 或 `queued` (回合已排入)；
    /// 其他為 `session` (接手的 session 還在執行) 或 `stuck` (沒有)
    #[serde(deserialize_with = "active_state")]
    pub state: String,
    /// 處理它的對話 (Thread，或接手它的對話)
    pub chat_id: Option<String>,
    pub origin: Option<TaskOrigin>,
}

pub const ACTIVE_STATES: [&str; 9] = [
    "queued", "running", "waiting", "idle", "review", "failed", "session", "stuck", "quota",
];

fn active_state<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if ACTIVE_STATES.contains(&s.as_str()) {
        Ok(s)
    } else {
        Err(serde::de::Error::custom("unknown active state"))
    }
}

/// `auto.status` 列出的處理中任務的上限
pub const MAX_AUTO_ACTIVE: usize = 100;

/// `auto.status` 列出的等待中任務的上限
pub const MAX_AUTO_WAITING: usize = 100;

/// `auto.status`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AutoStatusView {
    pub agents: Vec<AutoAgentView>,
    /// 任務回合的時限 (`web.chat_minutes`)
    pub turn_minutes: u32,
    /// GitLab 已啟用且 bot token 已設定 (MR、Issue 才會交給 Auto)
    pub gitlab_ready: bool,
    /// 等待中的任務 (最多 [`MAX_AUTO_WAITING`] 筆)
    pub waiting: Vec<AutoWaiting>,
    /// 等待中的任務總數 (大於 `waiting` 的筆數時為截斷)
    pub waiting_total: u64,
    /// 處理中但沒有任務回合的任務 (最多 [`MAX_AUTO_ACTIVE`] 筆)
    #[serde(default)]
    pub active: Vec<AutoActive>,
    /// 上一項的總數 (大於 `active` 的筆數時為截斷)
    #[serde(default)]
    pub active_total: u64,
    /// 最近的執行 (新的在前)
    pub history: Vec<AutoRunView>,
    /// 最近結束的任務 (完成序列；新的在前，最多 [`MAX_FINISHED`] 筆)：不論由 Auto、對話或 session 完成
    pub finished: Vec<FinishedView>,
    /// 今天 (core 的顯示時區) 以 `done`、`failed` 結束的任務數
    pub today_done: u64,
    pub today_failed: u64,
}

/// 完成序列最多的筆數
pub const MAX_FINISHED: usize = 100;

/// 完成序列的一項：結束的任務，或沒有結束任務的 Auto 執行 (重新排入、daemon 停止)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FinishedView {
    pub task_id: u64,
    pub title: Option<String>,
    /// 處理的 Agent (不知道時為 null)
    pub agent: Option<String>,
    /// 任務的狀態：`done`、`failed`、`cancelled`；執行沒有結束任務時為任務當時的狀態 (例如 `queued`)
    pub status: String,
    /// 任務的結果或失敗原因
    pub result: Option<String>,
    pub ended_ms: i64,
    /// `auto`、`chat`、`session`
    #[serde(deserialize_with = "finish_source")]
    pub source: String,
    #[serde(default)]
    pub origin: Option<TaskOrigin>,
    /// Auto 執行的時間與用量 (只有 `auto`)
    #[serde(default)]
    pub run: Option<AutoRunView>,
}

pub const FINISH_SOURCES: [&str; 3] = ["auto", "chat", "session"];

fn finish_source<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if FINISH_SOURCES.contains(&s.as_str()) {
        Ok(s)
    } else {
        Err(serde::de::Error::custom("unknown finish source"))
    }
}

/// `mirrors.delete`：刪除沒有登記 repo 使用的 mirror (「設定 → 維護」)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MirrorDelete {
    /// 專案 id (0 拒絕)
    pub project_id: std::num::NonZeroU64,
}

/// `mirrors.list` 的一項
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MirrorView {
    pub project_id: u64,
    /// 登記的 repo 中看到的路徑 (沒有時為空字串)
    pub project: String,
    pub bytes: u64,
    /// 最後一次 fetch (FETCH_HEAD 或 refs 的修改時間，epoch 毫秒)
    pub fetched_ms: Option<i64>,
    /// 以它為 alternates 的登記 repo 數
    pub repos: u32,
}

/// `claude.get`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ClaudeView {
    pub memory: String,
    pub settings: String,
    /// status line 腳本 (`hooks/statusline.sh`；沒有時為空)
    #[serde(default)]
    pub statusline: String,
    /// 加入的項目 (`uran claude add` 或 WebUI 的 `claude.add`)
    #[serde(default)]
    pub items: Vec<ClaudeItem>,
    /// 登錄的 plugin marketplace
    #[serde(default)]
    pub marketplaces: Vec<MarketItem>,
}

/// 登錄的 marketplace
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MarketItem {
    pub name: String,
    /// 來源 (`github:<o>/<r>:<branch>` 等)
    pub source: String,
}

/// `claude.market_browse` 的結果
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MarketView {
    pub name: String,
    pub description: String,
    /// marketplace 固定 commit 的來源
    pub root: String,
    pub plugins: Vec<MarketPlugin>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MarketPlugin {
    pub name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// `not_installed`、`installed`、`update`、`unsupported`
    pub status: String,
    /// 已安裝時的項目 (`plugins/<名稱>`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    /// 不能安裝的原因
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// 一個已加入的項目：`<種類>/<名稱>` (例 `skills/pdf`、`plugins/review-kit`)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ClaudeItem {
    pub key: String,
    pub files: u64,
    pub bytes: u64,
    /// 加入時的來源 (固定 commit 的 `github:`、`gitlab:`；本機路徑加入的沒有)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// 以分支、tag 或 marketplace 加入的：「更新」 (`claude.update`) 重新解析的來源
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<String>,
}

/// 以字串規則檢查的參數 (`parse` 與 Deserialize 共用)
macro_rules! checked_string {
    ($(#[$m:meta])* $name:ident, $field:literal, $reason:literal, $ok:expr) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn parse(s: &str) -> Result<Self, Invalid> {
                let ok: fn(&str) -> bool = $ok;
                if ok(s) {
                    Ok(Self(s.to_string()))
                } else {
                    Err(Invalid { field: $field, reason: $reason })
                }
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                $name::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
            }
        }
    };
}

/// 使用者層級 Claude 設定的種類 (`~/.uran/claude/` 底下的資料夾)
pub const CLAUDE_TREES: [&str; 7] = [
    "rules",
    "output-styles",
    "skills",
    "commands",
    "agents",
    "hooks",
    "plugins",
];

/// 項目名稱：英數與 `._-`，不以 `.` 或 `-` 開頭，1..=64 bytes
pub fn claude_name_ok(n: &str) -> bool {
    (1..=64).contains(&n.len())
        && !n.starts_with(['.', '-'])
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

checked_string!(
    /// `claude.add` 的來源：GitHub 或 GitLab 的 https 網址、`github:<owner>/<repo>@<SHA>[/<路徑>]`、
    /// `github:<owner>/<repo>:<分支或 tag>[/<路徑>]` (gitlab: 同)，或 `<plugin>@<marketplace>`
    /// (只檢查前綴與字元；完整的格式由 core 檢查)。不接受本機路徑
    ClaudeSource,
    "source",
    "must be a GitHub or GitLab URL, github:<owner>/<repo>@<commit SHA>[/<path>], gitlab:<project>@<commit SHA>[/<path>] or <plugin>@<marketplace>",
    claude_source_ok
);

/// [`ClaudeSource`] 的規則
pub fn claude_source_ok(s: &str) -> bool {
    if let Some(u) = s.strip_prefix("https://") {
        // 網址：可見的 ASCII (不含空白、引號、`\`、`<>`)；host 與路徑由 core 檢查
        return (1..=2040).contains(&u.len())
            && u.bytes()
                .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\'' | b'\\' | b'<' | b'>' | b'`'));
    }
    if let Some((p, m)) = s.split_once('@')
        && claude_name_ok(p)
        && claude_name_ok(m)
    {
        return true;
    }
    let rest = s.strip_prefix("github:").or_else(|| s.strip_prefix("gitlab:"));
    rest.is_some_and(|r| {
        (1..=1200).contains(&r.len())
            && !r.starts_with('-')
            && r.matches(['@', ':']).count() == 1
            && r.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/' | b'@' | b':'))
    })
}

checked_string!(
    /// 項目名稱 (`--name`)
    ClaudeName,
    "name",
    "letters, digits, . _ - (not starting with . or -), at most 64",
    claude_name_ok
);

checked_string!(
    /// 已加入的項目 `<種類>/<名稱>` (例 `skills/review`)
    ClaudeKey,
    "item",
    "must be <kind>/<name>, e.g. skills/review",
    |s| s
        .split_once('/')
        .is_some_and(|(k, n)| CLAUDE_TREES.contains(&k) && claude_name_ok(n))
);

checked_string!(
    /// `claude.add` 預覽的代號 (32 個小寫 hex)
    AddToken,
    "token",
    "must be 32 lowercase hex characters",
    |s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
);

/// 加入的種類 (省略時依內容判斷：有 `SKILL.md` 是 skill，有 `.claude-plugin/plugin.json` 是 plugin)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClaudeAddKind {
    Skill,
    Rule,
    Command,
    Agent,
    OutputStyle,
    Hook,
    Plugin,
}

/// `claude.add`：取得來源並預覽 (不寫入)；`claude.add_confirm` 才寫入
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ClaudeAdd {
    pub source: ClaudeSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ClaudeAddKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<ClaudeName>,
}

/// `claude.add_confirm`：寫入預覽的內容。預覽有 `confirm` (會執行程式或有二進位檔) 時要 `typed` 與預覽的 `confirm` (來源的 repo) 完全相同
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ClaudeAddConfirm {
    pub token: AddToken,
    #[serde(default, deserialize_with = "short_text")]
    pub typed: String,
}

fn short_text<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if s.len() > 256 {
        return Err(serde::de::Error::custom("typed is too long"));
    }
    Ok(s)
}

/// `claude.remove`、`claude.update` (以分支、tag 或 marketplace 重新取得並預覽)
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ClaudeRemove {
    pub item: ClaudeKey,
}

/// `claude.market_add`：登錄 marketplace (GitHub 或 GitLab 的 repo)
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MarketAdd {
    pub source: ClaudeSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<ClaudeName>,
}

/// `claude.market_remove`、`claude.market_browse`
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MarketName {
    pub name: ClaudeName,
}

/// `claude.add` 的預覽
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ClaudeAddPreview {
    pub token: String,
    /// 要加入的項目 (來源是放了多個 skill 的資料夾時有多個，確認時一起寫入)
    pub items: Vec<ClaudeAddItem>,
    /// 固定 commit 的來源 (分支、tag 與 marketplace 解析後的結果；寫入與記錄的就是它)
    #[serde(default)]
    pub source: String,
    /// 檔案清單 (會執行程式的、二進位的在前)：太長時只有一部分，總數見 `files_total`
    pub files: Vec<ClaudeFile>,
    pub files_total: u64,
    pub bytes_total: u64,
    /// uran 無法顯示內容的檔案數 (不是 UTF-8 或含 NUL)
    pub binaries: u64,
    /// 來源中不屬於任何 skill、沒有加入的檔案數
    pub ignored: u64,
    /// 會執行程式的原因
    pub runs_code: Vec<String>,
    /// 給使用者的提醒 (GitHub 的 fork、hook)
    #[serde(default)]
    pub note: Option<String>,
    /// 預覽的有效時間 (秒)
    pub expires_in: u32,
    /// 會執行程式或有二進位檔時要輸入的字 (來源的 repo，例 `acme/kit`)；`None` 時不必輸入
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ClaudeAddItem {
    /// `<種類>/<名稱>`
    pub item: String,
    /// 取代同名的項目
    pub replacing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ClaudeFile {
    pub path: String,
    pub bytes: u64,
    /// 不是 UTF-8 或含 NUL：無法顯示內容
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub binary: bool,
    /// 會執行程式的檔案的內容 (確認前給使用者看；超過 [`CLAUDE_CODE_TEXT`] bytes 時截斷，秘密遮蔽)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// 預覽中每個會執行程式的檔案顯示的內容上限 (bytes)
pub const CLAUDE_CODE_TEXT: usize = 16 * 1024;
/// 預覽中會執行程式的檔案內容合計上限 (bytes)：JSON 跳脫後最多約 6 倍，整個回覆仍在 [`crate::wire::MAX_LINE`] 以內
pub const CLAUDE_CODE_TOTAL: usize = 128 * 1024;

/// 預覽的檔案清單 (不含內容) 序列化後的上限 (bytes)
pub const CLAUDE_FILES_TOTAL: usize = 128 * 1024;

/// `claude.add_confirm`、`claude.remove` 的結果 (多個項目以 `, ` 分隔)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ClaudeChanged {
    pub item: String,
}

/// `claude.set` 的結果：`needs_confirm` 為高風險的欄位 (未確認時不寫入)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ClaudeSaved {
    pub saved: bool,
    pub needs_confirm: Vec<String>,
}

/// `forward.list` 的一項 (執行中的轉送)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ForwardView {
    pub environment: String,
    /// 主機的 port
    pub port: u16,
    /// 容器內的 port (內建 PostgreSQL 為 5432)
    pub container_port: u16,
    /// 到期時間；永久轉送為 `None`
    pub until_ms: Option<i64>,
    pub permanent: bool,
    /// 永久轉送已設定但還沒開始 (容器沒在執行、port 被占用)：`false`
    pub active: bool,
    /// 轉送內建 PostgreSQL (`environment` 為空字串)
    #[serde(default)]
    pub db: bool,
    /// 永久轉送還沒開始時，最近一次失敗的原因；HTTPS 轉送為還不能連線的原因
    #[serde(default)]
    pub error: Option<String>,
    /// HTTPS 轉送的名稱：網址為 `https://<名稱>.localhost:<port>`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub https: Option<String>,
    /// 其他主機的轉送：在這台電腦的 port (由這台的 core 填；還沒開時省略)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_port: Option<u16>,
    /// 其他主機的轉送：在這台電腦開不了的原因
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_error: Option<String>,
}

/// `forward.ports`：Environment 容器內正在 listen 的 TCP port
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ListeningPort {
    pub environment: String,
    pub port: u16,
    /// 程序名稱 (可能是空字串)
    pub process: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_resume_is_one_of_three_lowercase_words() {
        for (v, want) in [
            ("auto", QuotaResume::Auto),
            ("notify", QuotaResume::Notify),
            ("off", QuotaResume::Off),
        ] {
            let q: QuotaResume = serde_json::from_str(&format!("\"{v}\"")).unwrap();
            assert_eq!((q, q.as_str()), (want, v));
        }
        assert_eq!(QUOTA_RESUME[0], "auto", "the default comes first");
    }

    fn de<T: serde::de::DeserializeOwned>(s: &str) -> Result<T, serde_json::Error> {
        serde_json::from_str(s)
    }

    /// 遠端控制的狀態與網址由 core 依容器的輸出組成：不認得的狀態、claude.ai/code 以外的網址都拒絕
    #[test]
    fn remote_view_is_strict() {
        let view = |state: &str, url: &str| {
            de::<RemoteView>(&serde_json::json!({"state": state, "url": url, "chats": []}).to_string())
        };
        for s in REMOTE_STATES {
            assert!(view(s, "https://claude.ai/code").is_ok(), "{s}");
        }
        for s in ["", "On", "on ", "off", "on\u{200b}"] {
            assert!(view(s, "https://claude.ai/code").is_err(), "{s:?}");
        }
        for url in [
            "https://claude.ai/code/session_1",
            "https://claude.ai/code?environment=env_1&x=2",
        ] {
            assert!(view("on", url).is_ok(), "{url}");
        }
        for url in [
            "",
            "https://claude.ai/",
            "https://claude.ai/codex",
            "https://claude.ai/code@evil.com",
            "https://claude.ai/code.evil.com",
            "https://claude.ai/code/../chat",
            "https://claude.ai/code/%2e%2e/chat",
            "https://claude.ai/code\\@evil.com",
            "https://claude.ai/code#x",
            "https://claude.ai/code\n",
            " https://claude.ai/code",
            "https://CLAUDE.ai/code",
            "HTTPS://claude.ai/code",
            "http://claude.ai/code",
            "https://claude.ai:444/code",
            "https://cl\u{0430}ude.ai/code",
            "javascript:https://claude.ai/code",
        ] {
            assert!(view("on", url).is_err(), "{url}");
        }
        assert!(view("on", &format!("https://claude.ai/code?{}", "a".repeat(300))).is_err());
        assert!(de::<RemoteView>(r#"{"state":"on","chats":[],"token":"x"}"#).is_err());
    }

    #[test]
    fn finished_view_is_strict() {
        let ok =
            r#"{"task_id":3,"title":"t","agent":"dev","status":"done","result":null,"ended_ms":5,"source":"chat"}"#;
        assert_eq!(de::<FinishedView>(ok).unwrap().source, "chat");
        for bad in [
            ok.replace("\"chat\"", "\"Chat\""),
            ok.replace("\"chat\"", "\"web\""),
            ok.replace("\"ended_ms\":5", "\"ended_ms\":\"5\""),
            ok.replace("}", ",\"extra\":1}"),
        ] {
            assert!(de::<FinishedView>(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn repo_paths_reject_hidden_characters() {
        let r: RepoRemove = de(r#"{"agent":"main","path":"gitlab/g/p/1/repo"}"#).unwrap();
        assert_eq!(r.path.as_str(), "gitlab/g/p/1/repo");
        // NFD 不轉換 (以位元組比對登記的路徑)
        assert!(de::<RepoRemove>(r#"{"agent":"main","path":"cafe\u0301"}"#).is_ok());
        let long = format!(r#"{{"agent":"main","path":"{}"}}"#, "a".repeat(1025));
        for bad in [
            r#"{"agent":"main","path":""}"#,
            r#"{"agent":"main","path":"a\nb"}"#,
            r#"{"agent":"main","path":"a\u0000"}"#,
            r#"{"agent":"main","path":"a\u202eb"}"#,
            r#"{"agent":"main","path":"a\u200bb"}"#,
            r#"{"agent":"Main","path":"a"}"#,
            r#"{"agent":"main","path":"a","force":true}"#,
            r#"{"agent":"main","path":["a"]}"#,
            long.as_str(),
        ] {
            assert!(de::<RepoRemove>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn task_mr_kind_and_agent() {
        let t: TaskMr = de(r#"{"project":"g/p","iid":3,"agent":"dev","body":""}"#).unwrap();
        assert_eq!(
            (t.kind, t.agent.as_ref().map(|a| a.as_str())),
            (ItemKind::Mr, Some("dev"))
        );
        let t: TaskMr = de(r#"{"kind":"issue","project":"g/p","iid":3,"body":""}"#).unwrap();
        assert_eq!((t.kind, t.agent, t.start), (ItemKind::Issue, None, false));
        let t: TaskMr = de(r#"{"project":"g/p","iid":3,"agent":"dev","body":"","start":true}"#).unwrap();
        assert!(t.start);
        for bad in [
            r#"{"kind":"Issue","project":"g/p","iid":3,"body":""}"#, // 大小寫
            r#"{"kind":"repo","project":"g/p","iid":3,"body":""}"#,  // 其他類型
            r#"{"kind":1,"project":"g/p","iid":3,"body":""}"#,       // 型別
            r#"{"kind":"mr","kind":"issue","project":"g/p","iid":3,"body":""}"#, // 重複的 key
            r#"{"project":"g/p","iid":3,"agent":null,"x":1,"body":""}"#, // 未知欄位
            r#"{"project":"g/p","iid":3,"agent":"../a","body":""}"#, // agent 名稱
            r#"{"project":"g/p","iid":3,"body":"","start":1}"#,      // start 的型別
            r#"{"project":"g/p","iid":3,"body":"","start":"true"}"#,
        ] {
            assert!(de::<TaskMr>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn auto_run_session_is_strict() {
        let ok = r#"{"run_id":1,"agent":"dev","session":"3f9a2c71d04be58e","slot":2,"task_id":2,"task_title":null,
            "started_ms":1,"ended_ms":null,"result":null}"#;
        assert_eq!(de::<AutoRunView>(ok).unwrap().session, "3f9a2c71d04be58e");
        assert_eq!(
            de::<AutoRunView>(&ok.replace("3f9a2c71d04be58e", "")).unwrap().session,
            ""
        );
        for bad in [
            "3F9A2C71D04BE58E",       // 大寫
            "3f9a2c71d04be58",        // 15 碼
            "3f9a2c71d04be58e0",      // 17 碼
            "3f9a2c71d04be58g",       // 非 hex
            "3f9a2c71 04be58e",       // 空白
            r"3f9a2c71d04be5\u00e9",  // 非 ASCII (位元組數相同的變形)
            r"3f9a2c71d04be58\u202e", // 隱藏字元
            "../../../etc/pa",        // 路徑
            "<img src=x>12345",       // HTML
        ] {
            assert!(
                de::<AutoRunView>(&ok.replace("3f9a2c71d04be58e", bad)).is_err(),
                "{bad}"
            );
        }
        for bad in [
            ok.replace("\"3f9a2c71d04be58e\"", "null"),
            ok.replace("\"3f9a2c71d04be58e\"", "123"),
            ok.replace("\"session\":\"3f9a2c71d04be58e\",", ""),
            ok.replace("\"session\"", "\"Session\""),
            ok.replace(
                "\"session\":\"3f9a2c71d04be58e\",",
                "\"session\":\"\",\"session\":\"3f9a2c71d04be58e\",",
            ),
        ] {
            assert!(de::<AutoRunView>(&bad).is_err(), "{bad}");
        }
        // 編號：0 (舊紀錄) ..= MAX_RUN_SLOT 的整數
        assert_eq!(
            de::<AutoRunView>(&ok.replace("\"slot\":2", "\"slot\":0")).unwrap().slot,
            0
        );
        assert_eq!(
            de::<AutoRunView>(&ok.replace("\"slot\":2", "\"slot\":999"))
                .unwrap()
                .slot,
            999
        );
        for bad in ["-1", "1000", "65536", "2.5", "\"2\"", "null", "true"] {
            let v = ok.replace("\"slot\":2", &format!("\"slot\":{bad}"));
            assert!(de::<AutoRunView>(&v).is_err(), "{v}");
        }
        assert!(de::<AutoRunView>(&ok.replace("\"slot\":2,", "")).is_err());
        assert!(session_ok("0123456789abcdef"));
        assert!(!session_ok(""));
    }

    /// 指揮的細項：上下限可用、省略的欄位為預設；放寬的方向逐項判斷 (存檔時寫進稽核)
    #[test]
    fn conduct_ranges_and_loosening() {
        let d = Conduct::default();
        assert_eq!(
            serde_json::to_value(&d).unwrap(),
            serde_json::json!({"max_threads": 20, "max_active": 4, "max_tree": 8, "wakes_per_hour": 60,
                "approve_model": "opus", "approve_delay": 0, "approve_per_turn": 0, "approve_nested": false, "peers": false})
        );
        assert!(!d.loosens(&d));
        let with = |v: serde_json::Value| serde_json::from_value::<Conduct>(v).unwrap();
        assert_eq!(with(serde_json::json!({})), d);
        for loose in [
            serde_json::json!({"max_threads": 100}),
            serde_json::json!({"max_active": 5}),
            serde_json::json!({"max_tree": 32}),
            serde_json::json!({"wakes_per_hour": 120}),
            serde_json::json!({"approve_model": "any"}),
            serde_json::json!({"approve_nested": true}),
            serde_json::json!({"peers": true}),
        ] {
            let c = with(loose.clone());
            assert_eq!(c.check(), Ok(()), "{loose}");
            assert!(d.loosens(&c) && !c.loosens(&d), "{loose}");
        }
        // 等待變短是放寬
        let waits = with(serde_json::json!({"approve_delay": 30}));
        assert!(waits.loosens(&d) && !d.loosens(&waits));
        // 0 為不限：由筆數改成 0 是放寬，反過來不是
        let few = with(serde_json::json!({"approve_per_turn": 5}));
        let more = with(serde_json::json!({"approve_per_turn": 50}));
        assert_eq!((few.approvals_per_turn(), d.approvals_per_turn()), (5, usize::MAX));
        for (a, b) in [(&few, &more), (&few, &d), (&more, &d)] {
            assert!(a.loosens(b) && !b.loosens(a) && b.check().is_ok());
        }
        assert_eq!(
            with(
                serde_json::json!({"max_threads": 1, "max_active": 1, "max_tree": 1, "wakes_per_hour": 1,
                "approve_delay": 300, "approve_per_turn": 1})
            )
            .check(),
            Ok(())
        );
    }

    #[test]
    fn names_and_lists_are_strict() {
        assert!(de::<ByName>(r#"{"name":"main"}"#).is_ok());
        assert!(de::<Rename>(r#"{"name":"main","to":"dev"}"#).is_ok());
        for bad in [
            r#"{"name":"main"}"#,
            r#"{"name":"main","to":"../x"}"#,
            r#"{"name":"main","to":"Dev"}"#,
            r#"{"name":"main","to":"dev","x":1}"#,
            r#"{"name":"main","to":"dev","to":"web"}"#,
            r#"{"name":"main","to":["dev"]}"#,
            r#"{"name":"main","to":"dev\u202e"}"#,
        ] {
            assert!(de::<Rename>(bad).is_err(), "{bad}");
        }
        for bad in [
            r#"{"name":"Main"}"#,
            r#"{"name":""}"#,
            r#"{"name":"a b"}"#,
            r#"{"name":"main","x":1}"#,
            r#"{"name":1}"#,
        ] {
            assert!(de::<ByName>(bad).is_err(), "{bad}");
        }
        let ok = r#"{"name":"rev","environment":"default",
            "model":"opus","permission_mode":"acceptEdits","coordinates":["c"]}"#;
        let a = de::<AgentSave>(ok).unwrap();
        assert_eq!(
            a.permission_mode.as_ref().map(PermissionMode::as_str),
            Some("acceptEdits")
        );
        assert_eq!(a.model.as_ref().map(Model::as_str), Some("opus"));
        assert_eq!(a.coordinates.items(), ["c"]);
        assert_eq!(a.parallel.get(), 1, "omitted parallel is 1");
        for good in [
            ok.replace("\"opus\"", "null"),
            ok.replace("\"opus\"", "\"claude-opus-5-5\""),
            ok.replace("\"opus\"", "\"opus[1m]\""),
            ok.replace("\"acceptEdits\"", "null"),
            ok.replace("\"acceptEdits\"", "\"default\""),
            ok.replace("\"acceptEdits\"", "\"plan\""),
            ok.replace("\"acceptEdits\"", "\"auto\""),
            ok.replace("\"acceptEdits\"", "\"dontAsk\""),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"icon\":\"rocket\""),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"icon\":null"),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"color\":\"sky\""),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"color\":null"),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"icon_only\":true"),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"parallel\":1"),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"parallel\":8"),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"compact\":0"),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"disabled_tools\":[]",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"disabled_tools\":[\"WebFetch\",\"NotebookEdit\"]",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"compact_tokens\":100000,\"context_1m\":false,\"subagent_model\":\"sonnet\",\"read_gate\":0",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"compact_tokens\":1000000,\"context_1m\":null,\"subagent_model\":null,\"read_gate\":10000",
            ),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"compact\":null"),
            // 工作模式、層數、effort、全部 Agent
            ok.replace("[\"c\"]", "[\"*\"]"),
            ok.replace("[\"c\"]", "[]"),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"modes\":[\"coordinate\",\"tasks\"],\"thread_depth\":3,\"effort\":\"max\"",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"modes\":[],\"thread_depth\":1,\"effort\":null",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"notify\":false",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"notify\":null",
            ),
        ] {
            assert!(de::<AgentSave>(&good).is_ok(), "{good}");
        }
        let full = de::<AgentSave>(&ok.replace(
            "\"coordinates\":[\"c\"]",
            "\"coordinates\":[\"*\"],\"modes\":[\"tasks\"],\"thread_depth\":2,\"effort\":\"xhigh\"",
        ))
        .unwrap();
        assert_eq!(
            (
                full.coordinates.items(),
                full.modes.as_ref().map(Modes::items),
                full.thread_depth.map(ThreadDepth::get),
                full.effort.as_ref().map(|e| e.as_ref().map(Effort::as_str))
            ),
            (
                &["*".to_string()][..],
                Some(&["tasks".to_string()][..]),
                Some(2),
                Some(Some("xhigh"))
            )
        );
        // 省略為保留原值 (None)；effort 的 null 為清除 (Some(None))，與省略不同
        let omitted = de::<AgentSave>(ok).unwrap();
        assert_eq!(
            (
                &omitted.modes,
                &omitted.thread_depth,
                &omitted.effort,
                &omitted.approves
            ),
            (&None, &None, &None, &None)
        );
        let cleared = de::<AgentSave>(&ok.replace(
            "\"coordinates\":[\"c\"]",
            "\"coordinates\":[\"c\"],\"effort\":null,\"modes\":[],\"approves\":[]",
        ))
        .unwrap();
        assert_eq!(cleared.effort, Some(None));
        assert_eq!(cleared.modes.as_ref().map(|m| m.items().len()), Some(0));
        assert_eq!(cleared.approves.as_ref().map(|a| a.items().len()), Some(0));
        // 轉送 core 時省略的欄位仍是省略、null 仍是 null (titania 重新序列化)
        let wire = serde_json::to_value(&omitted).unwrap();
        for k in ["modes", "thread_depth", "effort", "approves"] {
            assert!(wire.get(k).is_none(), "{k} must stay omitted");
        }
        let wire = serde_json::to_string(&cleared).unwrap();
        assert_eq!(de::<AgentSave>(&wire).unwrap(), cleared);
        let approves = de::<AgentSave>(&ok.replace(
            "\"coordinates\":[\"c\"]",
            &format!("\"coordinates\":[\"c\"],\"approves\":{}", serde_json::json!(APPROVABLE)),
        ))
        .unwrap();
        assert_eq!(approves.approves.unwrap().items(), APPROVABLE);
        // 工作模式、層數、effort、全部 Agent 的繞過：大小寫、空白、重複、未知、`*` 混在清單、範圍外、型別混淆
        for extra in [
            "\"modes\":[\"Coordinate\"]",
            "\"modes\":[\"coordinate \"]",
            "\"modes\":[\" tasks\"]",
            "\"modes\":[\"chat\"]",
            "\"modes\":[\"tasks\",\"tasks\"]",
            "\"modes\":[\"tasks\\u200b\"]",
            "\"modes\":[\"*\"]",
            "\"modes\":\"tasks\"",
            "\"modes\":null",
            "\"thread_depth\":0",
            "\"thread_depth\":4",
            "\"thread_depth\":-1",
            "\"thread_depth\":1.5",
            "\"thread_depth\":\"2\"",
            "\"effort\":\"High\"",
            "\"effort\":\"high \"",
            "\"effort\":\"ultra\"",
            "\"effort\":\"\"",
            "\"effort\":[\"high\"]",
            "\"thread_depth\":null",
            // 代你核准：大小寫、空白、未知、重複、不可代核准的動作、型別混淆、null
            "\"approves\":[\"Comment\"]",
            "\"approves\":[\"PUSH\"]",
            "\"approves\":[\"comment \"]",
            "\"approves\":[\"comment\\u200b\"]",
            "\"approves\":[\"packages\"]",
            "\"approves\":[\"push_FORCE\"]",
            "\"approves\":[\"approve\"]",
            "\"approves\":[\"force_push\"]",
            "\"approves\":[\"*\"]",
            "\"approves\":[\"push\",\"push\"]",
            "\"approves\":\"push\"",
            "\"approves\":null",
            "\"approves\":[1]",
            // 指揮的細項：範圍外、型別混淆、大小寫、未知欄位、null
            "\"conduct\":null",
            "\"conduct\":\"any\"",
            "\"conduct\":{\"max_threads\":0}",
            "\"conduct\":{\"max_threads\":101}",
            "\"conduct\":{\"max_active\":0}",
            "\"conduct\":{\"max_active\":17,\"max_tree\":32}",
            "\"conduct\":{\"max_active\":9}",
            "\"conduct\":{\"max_tree\":33}",
            "\"conduct\":{\"max_tree\":3}",
            "\"conduct\":{\"wakes_per_hour\":0}",
            "\"conduct\":{\"wakes_per_hour\":121}",
            "\"conduct\":{\"approve_delay\":301}",
            "\"conduct\":{\"approve_delay\":-1}",
            "\"conduct\":{\"approve_delay\":65537}",
            "\"conduct\":{\"approve_delay\":0.5}",
            "\"conduct\":{\"approve_delay\":\"0\"}",
            "\"conduct\":{\"approve_per_turn\":-1}",
            "\"conduct\":{\"approve_per_turn\":51}",
            "\"conduct\":{\"approve_model\":\"Any\"}",
            "\"conduct\":{\"approve_model\":\"any \"}",
            "\"conduct\":{\"approve_model\":\"\"}",
            "\"conduct\":{\"approve_nested\":1}",
            "\"conduct\":{\"peers\":\"true\"}",
            "\"conduct\":{\"Peers\":true}",
        ] {
            let bad = ok.replace("\"coordinates\":[\"c\"]", &format!("\"coordinates\":[\"c\"],{extra}"));
            assert!(de::<AgentSave>(&bad).is_err(), "{bad}");
        }
        for list in [
            "[\"*\",\"c\"]",
            "[\"c\",\"*\"]",
            "[\"*\",\"*\"]",
            "[\"**\"]",
            "[\" *\"]",
            "[\"*\\u200b\"]",
            "\"*\"",
        ] {
            let bad = ok.replace("[\"c\"]", list);
            assert!(de::<AgentSave>(&bad).is_err(), "{bad}");
        }
        let sixteen: Vec<String> = (0..16).map(|i| format!("\"a{i}\"")).collect();
        let seventeen = format!("{},\"a16\"", sixteen.join(","));
        assert!(de::<AgentSave>(&ok.replace("[\"c\"]", &format!("[{}]", sixteen.join(",")))).is_ok());
        for (v, want) in [("true", Some(true)), ("false", Some(false))] {
            let a = de::<AgentSave>(&ok.replacen('{', &format!("{{\"remote\":{v},"), 1)).unwrap();
            assert_eq!(a.remote, want);
        }
        for v in ["null", "\"true\"", "1", "\"on\"", "{}"] {
            let bad = ok.replacen('{', &format!("{{\"remote\":{v},"), 1);
            assert!(de::<AgentSave>(&bad).is_err(), "{bad}");
        }
        for bad in [
            // Auto、Supervisor 已移除：舊的欄位拒絕
            ok.replace("\"coordinates\"", "\"supervises\":[],\"coordinates\""),
            ok.replace("\"coordinates\"", "\"supervisors\":[],\"coordinates\""),
            ok.replace(
                "\"environment\":\"default\",",
                "\"environment\":\"default\",\"concurrency\":2,",
            ),
            ok.replace(
                "\"environment\":\"default\",",
                "\"environment\":\"default\",\"rules\":[],",
            ),
            // 模型：選項、大小寫、空白、控制與 bidi 字元、全形、過長、型別混淆、省略
            ok.replace("\"opus\"", "\"--dangerously-skip-permissions\""),
            ok.replace("\"opus\"", "\"-p\""),
            ok.replace("\"opus\"", "\"Opus\""),
            ok.replace("\"opus\"", "\"op us\""),
            ok.replace("\"opus\"", "\"opus\\n\""),
            ok.replace("\"opus\"", "\"opus\\u202e\""),
            ok.replace("\"opus\"", "\"ｏｐｕｓ\""),
            ok.replace("\"opus\"", "\"\""),
            ok.replace("\"opus\"", &format!("\"{}\"", "a".repeat(65))),
            ok.replace("\"opus\"", "[\"opus\"]"),
            ok.replace("\"opus\"", "1"),
            ok.replace("\"model\":\"opus\",", ""),
            ok.replace("\"model\":\"opus\"", "\"model\":\"opus\",\"model\":\"haiku\""),
            // permission mode：bypass (各種大小寫與變形)、未知值、型別混淆、省略、重複的 key
            ok.replace("\"acceptEdits\"", "\"bypassPermissions\""),
            ok.replace("\"acceptEdits\"", "\"BypassPermissions\""),
            ok.replace("\"acceptEdits\"", "\"bypasspermissions\""),
            ok.replace("\"acceptEdits\"", "\"bypassPermissions \""),
            ok.replace("\"acceptEdits\"", "\"acceptedits\""),
            ok.replace("\"acceptEdits\"", "\"acceptEdits\\u0000\""),
            ok.replace("\"acceptEdits\"", "\"\""),
            ok.replace("\"acceptEdits\"", "[\"plan\"]"),
            ok.replace("\"acceptEdits\"", "true"),
            ok.replace("\"permission_mode\":\"acceptEdits\",", ""),
            ok.replace(
                "\"permission_mode\":\"acceptEdits\"",
                "\"permission_mode\":\"plan\",\"permission_mode\":\"bypassPermissions\"",
            ),
            // 指揮：名稱規則、路徑穿越、大小寫、bidi、重複、超過上限、型別混淆、省略、重複的 key
            ok.replace("[\"c\"]", "[\"../c\"]"),
            ok.replace("[\"c\"]", "[\"C\"]"),
            ok.replace("[\"c\"]", "[\"c\\u202e\"]"),
            ok.replace("[\"c\"]", "[\"c\",\"c\"]"),
            ok.replace("[\"c\"]", &format!("[{seventeen}]")),
            ok.replace("[\"c\"]", "\"c\""),
            ok.replace(",\"coordinates\":[\"c\"]", ""),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[],\"coordinates\":[\"c\"]"),
            // 圖示：清單外、大小寫、空白、bidi、路徑、HTML、型別混淆
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"icon\":\"Rocket\""),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"icon\":\"rocket \"",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"icon\":\"rocket\\u202e\"",
            ),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"icon\":\"../bot\""),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"icon\":\"<svg onload=x>\"",
            ),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"icon\":\"gear\""),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"icon\":\"\""),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"icon\":[\"bot\"]"),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"icon\":1"),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"color\":\"Sky\""),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"color\":\"sky \""),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"color\":\"\""),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"color\":\"#fff\""),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"color\":\"red;background:url(x)\"",
            ),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"color\":[\"sky\"]"),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"color\":1"),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"icon_only\":null"),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"icon_only\":\"true\"",
            ),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"icon_only\":1"),
            // 平行數：0、超過上限、負數、小數、字串、null
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"parallel\":0"),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"parallel\":9"),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"parallel\":-1"),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"parallel\":2.5"),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"parallel\":\"2\""),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"parallel\":null"),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"parallel\":256"),
            // quota_resume：大小寫、空白、不認得的值、非字串
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"quota_resume\":\"Auto\"",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"quota_resume\":\" off\"",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"quota_resume\":\"always\"",
            ),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"quota_resume\":1"),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"quota_resume\":true",
            ),
            // compact：百分比已移除，只接受 0 (關閉)
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"compact\":1"),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"compact\":70"),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"compact\":100"),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"compact\":101"),
            // 關掉的 tool：不認得的名稱、大小寫與空白變形、萬用字元、帶規則、MCP、重複、null 都拒絕
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"disabled_tools\":[\"webfetch\"]",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"disabled_tools\":[\" Bash\"]",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"disabled_tools\":[\"*\"]",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"disabled_tools\":[\"Bash(rm *)\"]",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"disabled_tools\":[\"mcp__uran\"]",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"disabled_tools\":[\"Read\",\"Read\"]",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"disabled_tools\":null",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"disabled_tools\":\"Read\"",
            ),
            // read_gate：1–9999、超過上限、負數、字串、小數
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"read_gate\":1"),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"read_gate\":9999"),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"read_gate\":1000001",
            ),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"read_gate\":-1"),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"read_gate\":\"40000\"",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"read_gate\":40000.5",
            ),
            // compact_tokens：範圍外、負數、字串、小數；context_1m：非布林；subagent_model：選項注入、大小寫、空白、bidi
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"compact_tokens\":99999",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"compact_tokens\":1000001",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"compact_tokens\":-1",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"compact_tokens\":\"150000\"",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"compact_tokens\":150000.5",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"context_1m\":\"false\"",
            ),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"context_1m\":0"),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"notify\":0"),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"notify\":\"false\"",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"subagent_model\":\"--help\"",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"subagent_model\":\"Sonnet\"",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"subagent_model\":\"son net\"",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"subagent_model\":\"sonnet\\u202e\"",
            ),
            ok.replace(
                "\"coordinates\":[\"c\"]",
                "\"coordinates\":[\"c\"],\"subagent_model\":\"\"",
            ),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"compact\":-1"),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"compact\":\"70\""),
            ok.replace("\"coordinates\":[\"c\"]", "\"coordinates\":[\"c\"],\"compact\":7.5"),
        ] {
            assert!(de::<AgentSave>(&bad).is_err(), "{bad}");
        }
    }

    /// 批次分派：1 到 50 項、不重複；未知欄位、型別混淆、kind 大小寫、iid 0、缺 start 都拒絕
    #[test]
    fn dispatch_is_bounded() {
        let ok = r#"{"agent":"dev","items":[{"kind":"mr","project":"g/p","iid":1},{"kind":"issue","project":"7","iid":1}],"body":"","start":true}"#;
        let d = de::<TaskDispatch>(ok).unwrap();
        assert_eq!(d.items.items().len(), 2);
        assert!(d.start);
        let item = |i: usize| format!(r#"{{"kind":"mr","project":"g/p","iid":{}}}"#, i + 1);
        let many = |n: usize| (0..n).map(item).collect::<Vec<_>>().join(",");
        let with = |items: &str| format!(r#"{{"agent":"dev","items":[{items}],"body":"","start":false}}"#);
        assert!(de::<TaskDispatch>(&with(&many(MAX_DISPATCH))).is_ok());
        for bad in [
            with(""),
            with(&many(MAX_DISPATCH + 1)),
            with(&format!("{},{}", item(0), item(0))),
            with(r#"{"kind":"MR","project":"g/p","iid":1}"#),
            with(r#"{"kind":"repo","project":"g/p","iid":1}"#),
            with(r#"{"kind":"mr","project":"g/p","iid":0}"#),
            with(r#"{"kind":"mr","project":"g/p","iid":"1"}"#),
            with(r#"{"kind":"mr","project":"g/p","iid":1,"x":1}"#),
            with(r#"{"project":"g/p","iid":1}"#),
            ok.replace(r#""agent":"dev""#, r#""agent":"../dev""#),
            ok.replace(r#""agent":"dev""#, r#""agent":"Dev""#),
            ok.replace(r#","start":true"#, ""),
            ok.replace(r#""start":true"#, r#""start":"true""#),
            ok.replace(r#""body":"""#, r#""body":"\u202e""#),
            ok.replace(r#""start":true"#, r#""start":true,"untrusted_ok":true"#),
            ok.replace(r#""start":true"#, r#""start":true,"start":false"#),
        ] {
            assert!(de::<TaskDispatch>(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn documents_allow_newlines_but_not_hidden_characters() {
        let base = "0123456789abcdef".repeat(4);
        let ok =
            &format!(r##"{{"name":"main","file":"memory","text":"# rules\n\n- be careful\n\tcode","base":"{base}"}}"##);
        assert!(de::<AgentFile>(ok).is_ok());
        for bad in [
            ok.replace("be careful", "be\u{202e}careful"),
            ok.replace("be careful", "be\u{200b}careful"),
            ok.replace("be careful", "be\\u0000careful"),
            ok.replace("\"memory\"", "\"hooks\""),
            // 基準版本：必填、64 個小寫 hex (大寫、長度、非 hex、型別、重複的 key 都拒絕)
            ok.replace(&format!(",\"base\":\"{base}\""), ""),
            ok.replace(&base, &base.to_uppercase()),
            ok.replace(&base, &base[1..]),
            ok.replace(&base, &format!("{base}0")),
            ok.replace(&base, &format!("{}g", &base[1..])),
            ok.replace(&base, &format!(" {}", &base[1..])),
            ok.replace(&format!("\"{base}\""), "null"),
            ok.replace(&format!("\"{base}\""), "1"),
            ok.replace(
                &format!("\"base\":\"{base}\""),
                &format!("\"base\":\"{base}\",\"base\":\"{base}\""),
            ),
        ] {
            assert!(de::<AgentFile>(&bad).is_err(), "{bad}");
        }
        let big = format!(
            r#"{{"name":"main","file":"settings","text":"{}","base":"{base}"}}"#,
            "a".repeat(MAX_DOCUMENT + 1)
        );
        assert!(de::<AgentFile>(&big).is_err());
    }

    /// `claude.set` 的檔案只有三種，名稱完全相等 (大小寫、路徑、其他 hooks 檔名都拒絕)
    #[test]
    fn claude_set_files_are_a_closed_set() {
        for f in ["memory", "settings", "statusline"] {
            let ok = format!(r#"{{"file":"{f}","text":"echo hi","confirmed":true}}"#);
            assert!(de::<ClaudeSet>(&ok).is_ok(), "{f}");
        }
        for f in [
            "Statusline",
            "statusLine",
            "STATUSLINE",
            "statusline.sh",
            "hooks/statusline.sh",
            "../statusline",
            "status line",
            "statusline ",
            "hooks",
            "",
        ] {
            let bad = format!(r#"{{"file":"{f}","text":"x"}}"#);
            assert!(de::<ClaudeSet>(&bad).is_err(), "{f}");
        }
        // 隱藏字元、未知欄位、重複的 key
        assert!(de::<ClaudeSet>(r#"{"file":"statusline","text":"echo\u202eok"}"#).is_err());
        assert!(de::<ClaudeSet>(r#"{"file":"statusline","text":"x","path":"/etc/passwd"}"#).is_err());
        assert!(de::<ClaudeSet>(r#"{"file":"statusline","file":"settings","text":"x"}"#).is_err());
    }

    #[test]
    fn auto_and_forward_bounds() {
        assert!(de::<ForwardStart>(r#"{"environment":"default","port":3000,"minutes":30}"#).is_ok());
        // 主機的 port：省略時同容器的 port；1024 以上
        let a = de::<ForwardStart>(r#"{"environment":"web","port":5173,"host_port":15173,"minutes":30}"#).unwrap();
        assert_eq!((a.port, a.host()), (5173, 15173));
        assert_eq!(
            de::<ForwardStart>(r#"{"environment":"web","port":5173,"minutes":30}"#)
                .unwrap()
                .host(),
            5173
        );
        assert!(de::<ForwardStart>(r#"{"environment":"web","port":80,"host_port":1024,"minutes":1}"#).is_ok());
        // 繞過：0、特權 port、超出範圍、型別混淆、null、負數、小數、重複 key、未知欄位
        for bad in [
            r#"{"environment":"web","port":5173,"host_port":0,"minutes":30}"#,
            r#"{"environment":"web","port":5173,"host_port":80,"minutes":30}"#,
            r#"{"environment":"web","port":5173,"host_port":1023,"minutes":30}"#,
            r#"{"environment":"web","port":5173,"host_port":65536,"minutes":30}"#,
            r#"{"environment":"web","port":5173,"host_port":"8080","minutes":30}"#,
            r#"{"environment":"web","port":5173,"host_port":null,"minutes":30}"#,
            r#"{"environment":"web","port":5173,"host_port":-8080,"minutes":30}"#,
            r#"{"environment":"web","port":5173,"host_port":8080.5,"minutes":30}"#,
            r#"{"environment":"web","port":5173,"host_port":[8080],"minutes":30}"#,
            r#"{"environment":"web","port":5173,"host_port":8080,"host_port":8081,"minutes":30}"#,
            r#"{"environment":"web","port":5173,"host":"0.0.0.0","minutes":30}"#,
            r#"{"environment":"web","port":5173,"https":null,"minutes":30}"#,
            r#"{"environment":"web","port":5173,"https":"","minutes":30}"#,
            r#"{"environment":"web","port":5173,"https":"App","minutes":30}"#,
            r#"{"environment":"web","port":5173,"https":"a.b","minutes":30}"#,
            r#"{"environment":"web","port":5173,"https":"-a","minutes":30}"#,
            r#"{"environment":"web","port":5173,"https":"xn--a","minutes":30}"#,
            r#"{"environment":"web","port":5173,"https":"a:80","minutes":30}"#,
            r#"{"environment":"web","port":5173,"https":true,"minutes":30}"#,
            r#"{"environment":"web","port":5173,"https":"a","https":"b","minutes":30}"#,
            r#"{"environment":"web","port":5173,"host_port":8080,"container":"uran-agent","minutes":30}"#,
        ] {
            assert!(crate::json::parse::<ForwardStart>(bad.as_bytes()).is_err(), "{bad}");
        }
        let a = de::<ForwardStart>(r#"{"environment":"web","port":5173,"https":"my-app2","minutes":30}"#).unwrap();
        assert_eq!(a.https.as_ref().map(HttpsName::as_str), Some("my-app2"));
        assert!(HttpsName::parse(&"a".repeat(63)).is_ok() && HttpsName::parse(&"a".repeat(64)).is_err());
        // 停止：主機 port 與對象 (Environment；省略時為資料庫)
        let s = de::<ForwardStop>(r#"{"port":15173,"environment":"web"}"#).unwrap();
        assert_eq!((s.port, s.environment.as_ref().map(Name::as_str)), (15173, Some("web")));
        assert!(de::<ForwardStop>(r#"{"port":15432}"#).unwrap().environment.is_none());
        assert!(!de::<ForwardStop>(r#"{"port":15432}"#).unwrap().permanent);
        assert!(
            de::<ForwardStop>(r#"{"port":15432,"permanent":true}"#)
                .unwrap()
                .permanent
        );
        for bad in [
            r#"{"port":15173,"permanent":"true"}"#,
            r#"{"port":15173,"permanent":1}"#,
            r#"{"port":15173,"permanent":null}"#,
            r#"{"port":0,"environment":"web"}"#,
            r#"{"port":"15173","environment":"web"}"#,
            r#"{"port":15173,"environment":"../web"}"#,
            r#"{"port":15173,"environment":"Web"}"#,
            r#"{"port":15173,"environment":null}"#,
            r#"{"port":1782,"environment":"web","https":null}"#,
            r#"{"port":1782,"environment":"web","https":"../app"}"#,
            r#"{"port":15173,"environment":"web","container_port":5173}"#,
            r#"{"port":15173,"environment":"web","environment":"api"}"#,
        ] {
            assert!(crate::json::parse::<ForwardStop>(bad.as_bytes()).is_err(), "{bad}");
        }
        for bad in [
            r#"{"environment":"default","port":0,"minutes":30}"#,
            r#"{"environment":"default","port":70000,"minutes":30}"#,
            r#"{"environment":"default","port":3000,"minutes":481}"#,
            r#"{"environment":"../x","port":3000,"minutes":30}"#,
        ] {
            assert!(de::<ForwardStart>(bad).is_err(), "{bad}");
        }
        assert!(de::<DbForwardStart>(r#"{"port":15432,"minutes":30}"#).is_ok());
        assert!(
            de::<DbForwardStart>(r#"{"port":15432,"minutes":1,"permanent":true}"#)
                .unwrap()
                .permanent
        );
        // 型別混淆、超出範圍、未知欄位 (不能指定容器或容器內的 port)、重複的 key
        for bad in [
            r#"{"port":"15432","minutes":30}"#,
            r#"{"port":0,"minutes":30}"#,
            r#"{"port":65536,"minutes":30}"#,
            r#"{"port":15432,"minutes":0}"#,
            r#"{"port":15432,"minutes":481}"#,
            r#"{"port":15432,"minutes":30,"container_port":22}"#,
            r#"{"port":15432,"minutes":30,"environment":"default"}"#,
            r#"{"port":15432,"port":15433,"minutes":30}"#,
            r#"{"port":15432,"minutes":30,"permanent":"true"}"#,
        ] {
            assert!(de::<DbForwardStart>(bad).is_err(), "{bad}");
        }
    }
}

#[cfg(test)]
mod claude_add_tests {
    use super::*;

    /// 來源只接受 github: 與 gitlab: (不接受本機路徑)、名稱與項目不能穿越、代號固定格式、未知欄位拒絕
    #[test]
    fn claude_add_arguments_are_strict() {
        let sha = "a".repeat(40);
        for ok in [
            format!("github:o/r@{sha}/skills/x"),
            format!("gitlab:g/p@{sha}"),
            format!("gitlab:7@{sha}/a"),
        ] {
            assert!(ClaudeSource::parse(&ok).is_ok(), "{ok}");
        }
        for bad in [
            "/etc/passwd".to_string(),
            "./skill".into(),
            format!("file:o/r@{sha}"),
            format!("GitHub:o/r@{sha}"),
            format!("github:-o/r@{sha}"),
            "github:o/r".into(),
            format!("github:o/r@{sha}/a b"),
            format!("gitlab:g/p@{sha}/a%2F.."),
            format!("gitlab:g/p@{sha}/a\\b"),
            format!("gitlab:g/p@{sha}/\u{202e}x"),
            format!("github:{}@{sha}", "a".repeat(1200)),
            // 網址：https 以外、空白、引號、控制字元、過長
            "http://github.com/o/r".into(),
            "https://github.com/o/r tree".into(),
            "https://github.com/o/\"r".into(),
            "https://github.com/o/r\n".into(),
            "https://github.com/\u{202e}r".into(),
            format!("https://github.com/{}", "a".repeat(2040)),
            // 分支與固定 commit 混用、兩個 `:`
            format!("github:o/r:main@{sha}"),
            "github:o/r:a:b".into(),
            // marketplace：名稱規則
            "../x@kit".into(),
            "x@../kit".into(),
            "x@k@y".into(),
            "@kit".into(),
        ] {
            assert!(ClaudeSource::parse(&bad).is_err(), "{bad}");
        }
        for ok in [
            "https://github.com/o/r/tree/main/skills/pdf",
            "https://git.example.com/g/p/-/tree/feature/x/a?ref_type=heads",
            "github:o/r:main/skills/a",
            "github:o/r:",
            "gitlab:g/p:v1.0",
            "review@puck-orbit",
        ] {
            assert!(ClaudeSource::parse(ok).is_ok(), "{ok}");
        }
        assert!(serde_json::from_value::<MarketAdd>(serde_json::json!({"source": "https://github.com/o/r"})).is_ok());
        for bad in [
            serde_json::json!({"source": "https://github.com/o/r", "url": "x"}),
            serde_json::json!({"source": "https://github.com/o/r", "name": "../x"}),
            serde_json::json!({"source": "/etc"}),
        ] {
            assert!(serde_json::from_value::<MarketAdd>(bad.clone()).is_err(), "{bad}");
        }
        for bad in [
            serde_json::json!({"name": "a/b"}),
            serde_json::json!({"name": "k", "x": 1}),
            serde_json::json!({}),
        ] {
            assert!(serde_json::from_value::<MarketName>(bad.clone()).is_err(), "{bad}");
        }
        for bad in ["", ".x", "-x", "a/b", "..", "a b", &"a".repeat(65)] {
            assert!(ClaudeName::parse(bad).is_err(), "{bad}");
        }
        assert!(ClaudeKey::parse("skills/review").is_ok());
        for bad in [
            "skills",
            "skills/",
            "skills/../x",
            "etc/passwd",
            "Skills/x",
            "skills/a/b",
            "settings.json",
        ] {
            assert!(ClaudeKey::parse(bad).is_err(), "{bad}");
        }
        assert!(AddToken::parse(&"0a".repeat(16)).is_ok());
        for bad in ["", "0A".repeat(16).as_str(), "0".repeat(31).as_str()] {
            assert!(AddToken::parse(bad).is_err(), "{bad}");
        }
        let add: Result<ClaudeAdd, _> =
            serde_json::from_value(serde_json::json!({"source": format!("gitlab:g/p@{sha}"), "kind": "output-style"}));
        assert_eq!(add.unwrap().kind, Some(ClaudeAddKind::OutputStyle));
        for bad in [
            serde_json::json!({"source": format!("gitlab:g/p@{sha}"), "path": "/etc"}),
            serde_json::json!({"source": format!("gitlab:g/p@{sha}"), "kind": "Skill"}),
            serde_json::json!({"source": 1}),
        ] {
            assert!(serde_json::from_value::<ClaudeAdd>(bad.clone()).is_err(), "{bad}");
        }
        assert!(
            serde_json::from_value::<ClaudeAddConfirm>(
                serde_json::json!({"token": "0".repeat(32), "typed": "y".repeat(257)})
            )
            .is_err()
        );
        assert!(serde_json::from_value::<ClaudeAddConfirm>(serde_json::json!({"token": "0".repeat(32)})).is_ok());
    }
}

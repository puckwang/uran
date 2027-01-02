//! Agent 與 Environment 的設定 (`settings.toml` 的 `[environments.<名稱>]`、`[agents.<名稱>]`)。
//!
//! - Environment：一個 agent 容器 (同一個 Environment 的 agent 共用)、對外網域與套件白名單 (各自選擇繼承全域、
//!   Append 或 Ignore)、套件請求的審核方式、容器的生命週期。`default` 一定存在 (沒有設定時全部繼承)。
//! - Agent：身分與設定 (名稱、所屬 Environment、Auto 規則與上限)。Tool 權限在 `~/.uran/agents/<名稱>/settings.json`
//!   ([`crate::claude::agent_settings`])；CLAUDE.md 就是 `/workspace/<名稱>/CLAUDE.md`。
//!
//! 容器的固定 IP：egress 與 portia 以來源 IP 對應 Environment ([`env_ip`])。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uran_web_proto::env_secret_files::{self, SecretFile};
use uran_web_proto::mcp_servers::{self, MAX_MCP_SERVERS, McpServer};

use crate::error::{Error, Result};

pub const DEFAULT_ENV: &str = "default";
/// Environment 的上限 (固定 IP 的數量：`.10` 起)
pub const MAX_ENVIRONMENTS: usize = 32;
/// Agent 的上限
pub const MAX_AGENTS: usize = 64;
/// 每個 Environment 的網域、每個生態系的套件上限
pub const MAX_ENV_LIST: usize = 500;
/// Environment 閒置停止的分鐘數範圍
pub const IDLE_MINUTES: std::ops::RangeInclusive<u32> = 5..=1440;
/// 一律保留的網域 (Claude Code 本身)
pub const REQUIRED_DOMAINS: [&str; 2] = ["api.anthropic.com", "platform.claude.com"];

/// `*` 萬用字元比對 (套件白名單，與 portia 相同)
pub fn glob(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == b'*')
}

/// 不可作為 Environment 名稱 (容器名稱會與其他容器相撞)
pub const RESERVED_ENVIRONMENTS: &[&str] = &["edit"];

/// 名稱：`[a-z][a-z0-9-]{0,31}` (與 agent 名稱相同的規則)
pub fn valid_name(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// 清單的繼承方式
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Inherit {
    /// 只用全域清單
    #[default]
    Inherit,
    /// 全域清單加上 Environment 的清單
    Append,
    /// 只用 Environment 的清單
    Ignore,
}

impl Inherit {
    pub fn name(self) -> &'static str {
        match self {
            Inherit::Inherit => "inherit",
            Inherit::Append => "append",
            Inherit::Ignore => "ignore",
        }
    }

    /// 合併：`global` 與 `own` 依方式取用，去掉重複 (保留順序)
    pub fn merge(self, global: &[String], own: &[String]) -> Vec<String> {
        let parts: [&[String]; 2] = match self {
            Inherit::Inherit => [global, &[]],
            Inherit::Append => [global, own],
            Inherit::Ignore => [&[], own],
        };
        let mut out: Vec<String> = Vec::new();
        for d in parts.into_iter().flatten() {
            if !out.contains(d) {
                out.push(d.clone());
            }
        }
        out
    }
}

/// `environments.<名稱>.forwards` 的一筆：`5173`，或 `{ port = 5173, host = "app" }` (以 HTTPS 的名稱開啟)
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum PermanentForward {
    Port(u16),
    Https(HttpsForward),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HttpsForward {
    pub port: u16,
    pub host: String,
}

impl PermanentForward {
    pub fn new(port: u16, host: Option<&str>) -> Self {
        match host {
            None => Self::Port(port),
            Some(h) => Self::Https(HttpsForward {
                port,
                host: h.to_string(),
            }),
        }
    }

    /// 容器內的 port
    pub fn port(&self) -> u16 {
        match self {
            Self::Port(p) => *p,
            Self::Https(f) => f.port,
        }
    }

    pub fn host(&self) -> Option<&str> {
        match self {
            Self::Port(_) => None,
            Self::Https(f) => Some(&f.host),
        }
    }

    /// CLI 的寫法：`5173` 或 `app=5173`
    pub fn parse(s: &str) -> Result<Self> {
        let (host, port) = match s.split_once('=') {
            Some((h, p)) => (Some(h), p),
            None => (None, s),
        };
        let port = port
            .parse()
            .map_err(|_| Error::new(format!("invalid port {port:?} (use 5173, or app=5173 for HTTPS)")))?;
        Ok(Self::new(port, host))
    }
}

/// [`PermanentForward::parse`] 的寫法
impl std::fmt::Display for PermanentForward {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Port(p) => write!(f, "{p}"),
            Self::Https(h) => write!(f, "{}={}", h.host, h.port),
        }
    }
}

#[cfg(test)]
impl PartialEq<u16> for PermanentForward {
    fn eq(&self, port: &u16) -> bool {
        *self == Self::Port(*port)
    }
}

impl From<u16> for PermanentForward {
    fn from(port: u16) -> Self {
        Self::Port(port)
    }
}

/// `[environments.<名稱>]`
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct EnvironmentConfig {
    /// 對外網域 (egress)
    pub domains_mode: Inherit,
    pub domains: Vec<String>,
    /// 套件白名單 (portia)
    pub packages_mode: Inherit,
    pub npm: Vec<String>,
    pub nuget: Vec<String>,
    pub pypi: Vec<String>,
    /// agent 以 `request_package` 請求白名單外的套件：`approve` 建立核准 (核准後加入白名單)、`deny` 直接拒絕
    pub package_requests: String,
    /// 容器的生命週期：`idle` 閒置 `idle_minutes` 分鐘後停止 (有 session 或 auto 任務時不停)、`always` 常駐
    pub lifecycle: String,
    pub idle_minutes: u32,
    /// 固定 IP 的編號 (`10.231.0.(10 + slot)`)：新增時由 uran 分配，之後不變 (`default` 為 0)。
    /// 依名稱排序分配的話，新增或刪除 Environment 會讓執行中的容器對應到別的 Environment 的白名單
    pub slot: u32,
    /// 永久轉送：容器內的這些 port 一直轉送到主機的 `127.0.0.1:<port>`，或 `https://<host>.localhost:<web.dev_port>`
    /// (core daemon；重啟後恢復)。放寬
    pub forwards: Vec<PermanentForward>,
    /// 環境元件 (`<種類>@<版本>`；`uran env components`、WebUI)：同一種的第一個是預設版本。從官方 image 取出，
    /// 唯讀掛載 (docs/architecture.md「環境元件」)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<String>,
    /// 給 agent 的 secret：環境變數的名稱 → 說明。值不在這裡 (`uran env secret`、WebUI)
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub secrets: std::collections::BTreeMap<String, String>,
    /// 暫停的 secret (`secrets` 中的名稱)：不交給 agent，值留著
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub secrets_paused: std::collections::BTreeSet<String>,
    /// 給 agent 的機密檔案：檔名 → 說明與遮蔽的選擇。內容不在這裡 (`uran env secret-file`、WebUI)
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub secret_files: std::collections::BTreeMap<String, SecretFile>,
    /// agent 可接的 MCP Server：名稱 → 網址與登入用的 secret (`uran env mcp`、WebUI)。網址的主機一併開放
    /// ([`EnvironmentConfig::effective_domains`])；各 Agent 能不能用由 `agents.<名稱>.mcp` 決定
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub mcp: std::collections::BTreeMap<String, McpServer>,
}

/// 每個 Environment 的永久轉送上限；只轉送 1024 以上的 port
pub const MAX_ENV_FORWARDS: usize = 16;
pub const MIN_FORWARD_PORT: u16 = 1024;

impl Default for EnvironmentConfig {
    fn default() -> Self {
        Self {
            domains_mode: Inherit::Inherit,
            domains: Vec::new(),
            packages_mode: Inherit::Inherit,
            npm: Vec::new(),
            nuget: Vec::new(),
            pypi: Vec::new(),
            package_requests: "approve".into(),
            lifecycle: "idle".into(),
            idle_minutes: 30,
            slot: 0,
            forwards: Vec::new(),
            components: Vec::new(),
            secrets: Default::default(),
            secrets_paused: Default::default(),
            secret_files: Default::default(),
            mcp: Default::default(),
        }
    }
}

impl EnvironmentConfig {
    pub fn check(&self, name: &str) -> Result<()> {
        use uran_web_proto::env_secrets::{MAX_ENV_SECRETS, check_about, check_name};
        let bad = |why: String| Err(Error::new(format!("environments.{name}: {why}")));
        if self.domains.len() > MAX_ENV_LIST {
            return bad(format!("at most {MAX_ENV_LIST} domains"));
        }
        for d in &self.domains {
            match uran_web_proto::parse_domain(d) {
                Ok((canon, _)) if canon == *d => {}
                _ => return bad(format!("invalid domain {d:?}")),
            }
        }
        for (eco, list) in self.packages() {
            if list.len() > MAX_ENV_LIST {
                return bad(format!("at most {MAX_ENV_LIST} {} packages", eco.name()));
            }
            if let Some(p) = list.iter().find(|p| uran_web_proto::parse_package(eco, p).is_err()) {
                return bad(format!("invalid {} package {p:?}", eco.name()));
            }
        }
        if !matches!(self.package_requests.as_str(), "approve" | "deny") {
            return bad("package_requests must be approve or deny".into());
        }
        if !matches!(self.lifecycle.as_str(), "idle" | "always") {
            return bad("lifecycle must be idle or always".into());
        }
        if self.forwards.len() > MAX_ENV_FORWARDS {
            return bad(format!("at most {MAX_ENV_FORWARDS} forwards"));
        }
        for (i, p) in self.forwards.iter().enumerate() {
            if p.port() < MIN_FORWARD_PORT || self.forwards[..i].contains(p) {
                return bad(format!(
                    "forward port {} must be {MIN_FORWARD_PORT}..=65535 and listed once",
                    p.port()
                ));
            }
        }
        if let Err(why) = uran_web_proto::parse_components(&self.components) {
            return bad(format!("components: {why}"));
        }
        if self.secrets.len() > MAX_ENV_SECRETS {
            return bad(format!("at most {MAX_ENV_SECRETS} secrets"));
        }
        for (secret, about) in &self.secrets {
            if let Err(why) = check_name(secret).and_then(|()| check_about(about)) {
                return bad(format!("secrets.{secret:?}: {why}"));
            }
        }
        // 打錯字時會以為已經暫停：不接受不在清單上的
        if let Some(n) = self.secrets_paused.iter().find(|n| !self.secrets.contains_key(*n)) {
            return bad(format!("secrets_paused: no secret {n:?} in this environment"));
        }
        if self.secret_files.len() > env_secret_files::MAX_FILES {
            return bad(format!("at most {} secret files", env_secret_files::MAX_FILES));
        }
        let mut names = std::collections::HashSet::new();
        for (file, f) in &self.secret_files {
            if let Err(why) = env_secret_files::check_name(file).and_then(|()| f.check()) {
                return bad(format!("secret_files.{file:?}: {why}"));
            }
            // macOS 的檔案系統不分大小寫
            if !names.insert(file.to_ascii_lowercase()) {
                return bad(format!("secret_files.{file:?}: another file differs only in case"));
            }
        }
        if self.mcp.len() > MAX_MCP_SERVERS {
            return bad(format!("at most {MAX_MCP_SERVERS} MCP servers"));
        }
        for (server, s) in &self.mcp {
            if let Err(why) = mcp_servers::check_name(server).and_then(|()| mcp_servers::parse_url(&s.url)) {
                return bad(format!("mcp.{server:?}: {why}"));
            }
            if let Some(secret) = s.secret.as_ref().filter(|n| !self.secrets.contains_key(*n)) {
                return bad(format!("mcp.{server:?}: no secret {secret:?} in this environment"));
            }
            if let Some(secret) = s.secret.as_ref().filter(|n| self.secrets_paused.contains(*n)) {
                return bad(format!("mcp.{server:?}: the secret {secret:?} is paused"));
            }
        }
        if !IDLE_MINUTES.contains(&self.idle_minutes) {
            return bad(format!(
                "idle_minutes must be {}..={}",
                IDLE_MINUTES.start(),
                IDLE_MINUTES.end()
            ));
        }
        Ok(())
    }

    /// 還能不能再加一個永久轉送：已滿時的錯誤列出佔用的 port 與處理方式 (WebUI 的 `coreText.ts` 依此翻譯，titania 只留 300 字元)
    pub fn forward_room(&self, name: &str) -> Result<()> {
        if self.forwards.len() < MAX_ENV_FORWARDS {
            return Ok(());
        }
        let mut ports: Vec<u16> = self.forwards.iter().map(PermanentForward::port).collect();
        ports.sort_unstable();
        let ports: Vec<String> = ports.iter().map(u16::to_string).collect();
        Err(Error::new(format!(
            "environment {name} already has {} permanent forwards, the maximum ({}); the user has to stop one first",
            self.forwards.len(),
            ports.join(", ")
        )))
    }

    /// 以主機的 `127.0.0.1:<port>` 開啟的永久轉送
    pub fn plain_forwards(&self) -> impl Iterator<Item = u16> {
        self.forwards
            .iter()
            .filter(|f| f.host().is_none())
            .map(PermanentForward::port)
    }

    /// 以 HTTPS 名稱開啟的永久轉送：(容器 port, 名稱)
    pub fn https_forwards(&self) -> impl Iterator<Item = (u16, &str)> {
        self.forwards.iter().filter_map(|f| Some((f.port(), f.host()?)))
    }

    /// 主機的 `port` 由這個 Environment 的永久轉送使用 (不含 HTTPS 的)
    pub fn forwards_port(&self, port: u16) -> bool {
        self.plain_forwards().any(|p| p == port)
    }

    pub fn packages(&self) -> [(uran_web_proto::Ecosystem, &Vec<String>); 3] {
        use uran_web_proto::Ecosystem;
        [
            (Ecosystem::Npm, &self.npm),
            (Ecosystem::Nuget, &self.nuget),
            (Ecosystem::Pypi, &self.pypi),
        ]
    }

    pub fn packages_mut(&mut self, eco: uran_web_proto::Ecosystem) -> &mut Vec<String> {
        use uran_web_proto::Ecosystem;
        match eco {
            Ecosystem::Npm => &mut self.npm,
            Ecosystem::Nuget => &mut self.nuget,
            Ecosystem::Pypi => &mut self.pypi,
        }
    }

    /// 實際的網域白名單 (一律含 [`REQUIRED_DOMAINS`] 與 MCP Server 的主機；移除 Server 時一併收回)
    pub fn effective_domains(&self, global: &[String]) -> Vec<String> {
        let mut out = self.domains_mode.merge(global, &self.domains);
        for s in self.mcp.values() {
            // 不合規則的不放行 ([`EnvironmentConfig::check`] 已拒絕)
            if let Ok(host) = mcp_servers::parse_url(&s.url)
                && !out.iter().any(|d| covers(d, &host))
            {
                out.push(host);
            }
        }
        for d in REQUIRED_DOMAINS {
            if !out.iter().any(|x| x == d) {
                out.push(d.to_string());
            }
        }
        out
    }
}

/// 白名單項目 `entry` 已放行 `host` (相同，或 `.example.com` 含本身與子網域)
pub(crate) fn covers(entry: &str, host: &str) -> bool {
    entry == host || (entry.starts_with('.') && (host.ends_with(entry) || host == &entry[1..]))
}

/// Agent 的資料夾放在哪裡 (`agents.<名稱>.files`)。這是使用者要的位置，實際的位置見 [`crate::vm_files`]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Files {
    /// workspace 的資料夾
    #[default]
    Mac,
    /// 容器引擎的 volume
    Vm,
}

impl Files {
    fn is_mac(&self) -> bool {
        *self == Files::Mac
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Files::Mac => "mac",
            Files::Vm => "vm",
        }
    }
}

impl From<Files> for uran_web_proto::agents::FilesAt {
    fn from(f: Files) -> Self {
        match f {
            Files::Mac => Self::Mac,
            Files::Vm => Self::Vm,
        }
    }
}

impl From<uran_web_proto::agents::FilesAt> for Files {
    fn from(f: uran_web_proto::agents::FilesAt) -> Self {
        match f {
            uran_web_proto::agents::FilesAt::Mac => Self::Mac,
            uran_web_proto::agents::FilesAt::Vm => Self::Vm,
        }
    }
}

/// `[agents.<名稱>]`
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct AgentEntry {
    pub environment: String,
    /// 資料夾放在哪裡；省略為 workspace。每台電腦各自設定
    #[serde(skip_serializing_if = "Files::is_mac")]
    pub files: Files,
    /// claude 的 `--model` (session 與 Auto)；省略時用 Claude Code 的預設
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// session 與 Auto 的 `permissions.defaultMode` (寫進 `--settings` 的 session.json)；省略時用 settings.json 的值。
    /// 不可為 `bypassPermissions` ([`valid_permission_mode`])
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    /// 工作模式 ([`MODES`]：`coordinate` 指揮、`tasks` 任務佇列)；對話一律開，不列。省略或空為只有對話 (docs/web/modes.md)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<String>,
    /// 開了 `coordinate` 時可指揮的其他 Agent：空為只有自己，`["*"]` 為全部 Agent。自己一律可以，不列 (docs/web/threads.md)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub coordinates: Vec<String>,
    /// 可以把檔案交給哪些 Agent (`share_files`)：空為不能交接，`["*"]` 為全部。同 `coordinates` 的規則
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub handoff_to: Vec<String>,
    /// 可以使用的 MCP Server (所在 Environment 的 `mcp` 的名稱)：空為不能使用，不連線也看不到它的 tool
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mcp: Vec<String>,
    /// Thread 最多幾層 (1 到 [`MAX_THREAD_DEPTH`]；預設 1：Thread 不再開 Thread)
    #[serde(skip_serializing_if = "is_one")]
    pub thread_depth: u8,
    /// effort ([`EFFORTS`])：以 `CLAUDE_CODE_EFFORT_LEVEL` 帶進 session 與回合 (session.json 的 `env`)；
    /// 省略時用 Claude Code 的預設
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// 這個 Agent 的主對話可以代你核准 Thread 的哪些請求 (`crate::permits::APPROVABLE`)；省略為
    /// [`crate::permits::default_approves`]，空清單為關閉
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approves: Option<Vec<String>>,
    /// 指揮的細項：Thread 的數量、代核准的條件、互傳訊息 ([`Conduct`])；省略為預設
    #[serde(skip_serializing_if = "is_default")]
    pub conduct: Conduct,
    /// WebUI 頭像的圖示 (`uran_web_proto::agents::AGENT_ICONS`)；省略時顯示名稱的第一個字
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// WebUI 頭像的顏色 (`uran_web_proto::agents::AGENT_COLORS`)；省略時由名稱決定
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// WebUI 頭像只有圖示、沒有底色；省略時為圓框
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub icon_only: bool,
    /// 同時執行的任務回合上限 (1 到 [`MAX_PARALLEL`]；批次分派超過的排隊，`docs/web/screens.md`「GitLab」)
    #[serde(skip_serializing_if = "is_one")]
    pub parallel: u8,
    /// 自動壓縮：只有 0 (關閉，`DISABLE_AUTO_COMPACT`)；省略時開啟，以 `compact_tokens` 為容量。
    /// 寫進 session.json 的 `env`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compact: Option<u8>,
    /// 關掉的 Claude Code 內建 tool (`uran_web_proto::agents::BUILTIN_TOOLS`)：寫進 session.json 的 `permissions.deny`
    /// (只寫名稱，tool 從 context 拿掉)，session 與任務回合都套用
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disabled_tools: Vec<String>,
    /// 自動壓縮的 context 容量 (`CLAUDE_CODE_AUTO_COMPACT_WINDOW`，[`COMPACT_TOKENS`] 範圍內)；
    /// 省略時為 [`DEFAULT_COMPACT_TOKENS`]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compact_tokens: Option<u32>,
    /// `false` 時關閉 1M context (`CLAUDE_CODE_DISABLE_1M_CONTEXT`)；省略為 Claude Code 的預設
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_1m: Option<bool>,
    /// subagent 的模型 (`CLAUDE_CODE_SUBAGENT_MODEL`，同 `model` 的規則)；省略時用 Claude Code 的預設
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagent_model: Option<String>,
    /// 不帶 offset/limit 讀超過這個大小 (bytes) 的檔案時，Read 的 hook 擋下並要求分段 (`URAN_READ_GATE`)；
    /// 0 關閉，省略時為 [`READ_GATE_DEFAULT`]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_gate: Option<u32>,
    /// 等待中的核准上限 ([`PENDING_APPROVALS`])；省略時為 [`uran_web_proto::agents::DEFAULT_PENDING_APPROVALS`]。
    /// 只有使用者能改 (不在 `tune_self` 的範圍)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_approvals: Option<u8>,
    /// 其中同一種操作的上限 ([`PENDING_PER_ACTION`])；省略時為 [`uran_web_proto::agents::DEFAULT_PENDING_PER_ACTION`]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_per_action: Option<u8>,
    /// `false` 時不能以 `notify_user` 發瀏覽器通知 (tool 也不列)；省略為可以
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notify: Option<bool>,
    /// 可以記下追認 (MCP tool `confirm_later`，`docs/web/confirmations.md`)；`false` 時不列出這個 tool
    #[serde(skip_serializing_if = "is_true")]
    pub confirm_later: bool,
    /// 回合不順時請它檢討，可以提出 `propose_lesson` (`docs/improve.md`)；`false` 時不列出這個 tool
    #[serde(skip_serializing_if = "is_true")]
    pub retro: bool,
    /// 從使用者重複的指示提出流程 (`docs/web/flows.md`「從對話學流程」)；只在流程開啟、而且它開了指揮時有作用
    #[serde(skip_serializing_if = "is_true")]
    pub learn_flows: bool,
    /// 可以自己調整設定 (MCP tool `tune_self`)；`false` 時不列出這個 tool
    #[serde(skip_serializing_if = "is_true")]
    pub tune_self: bool,
    /// 可以提出改設定的請求 (MCP tool `propose_setting`)；`false` 時不列出這個 tool
    #[serde(skip_serializing_if = "is_true")]
    pub propose_setting: bool,
    /// 可以起草 uran 的 Issue (MCP tool `draft_issue`)；`false` 時不列出這個 tool
    #[serde(skip_serializing_if = "is_true")]
    pub draft_issue: bool,
    /// 可以申請開始套件學習模式 (MCP tool `request_learn_mode`)；`false` 時不列出這個 tool
    #[serde(skip_serializing_if = "is_true")]
    pub request_learn_mode: bool,
    /// 載入內建的 `uran` Skill；`false` 時不列出，也不能以 `/uran` 使用
    #[serde(skip_serializing_if = "is_true")]
    pub uran_skill: bool,
    /// 可以用 `uran-browser` 直接操作瀏覽器 (`docs/web/chats.md`「瀏覽器畫面」)；`false` 時 session 帶 `URAN_BROWSE=0`，指令拒絕執行
    #[serde(skip_serializing_if = "is_true")]
    pub browse: bool,
    /// 配額用完而中斷的回合 (`docs/tasks.md`「配額用完後續跑」)：`auto` 重置後自動續跑、`notify` 只通知、`off`；
    /// 省略為 `auto`。只有使用者能改 (不在 `tune_self` 的範圍)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quota_resume: Option<String>,
    /// 遠端控制：daemon 常駐這個 Agent 的 Remote Control server (`crate::commands` 的 `remote`)，可從 Claude app 連線。
    /// 只有使用者能改 (不在 `tune_self` 的範圍)
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub remote: bool,
}

/// `quota_resume` 的值 (第一個是省略時的值)
pub const QUOTA_RESUME: [&str; 3] = uran_web_proto::agents::QUOTA_RESUME;

impl AgentEntry {
    /// 關掉的 uran tool (`mcp__uran__<名稱>`)：session 不列出它們；core 也拒絕 ([`require_tool`])
    pub fn tools_off(&self) -> impl Iterator<Item = &'static str> {
        self.tool_switches().into_iter().filter(|(_, on)| !on).map(|(t, _)| t)
    }

    fn tool_switches(&self) -> [(&'static str, bool); 4] {
        [
            ("tune_self", self.tune_self),
            ("propose_setting", self.propose_setting),
            ("draft_issue", self.draft_issue),
            ("request_learn_mode", self.request_learn_mode),
        ]
    }

    /// 改成配額重置後自動續跑 (core 會自己開回合)：放寬
    pub fn quota_resume_loosens(&self, next: &AgentEntry) -> bool {
        self.quota_resume() != "auto" && next.quota_resume() == "auto"
    }

    /// 開啟遠端控制 (claude.ai 帳號可從別的裝置操作這個 Agent)：放寬
    pub fn remote_loosens(&self, next: &AgentEntry) -> bool {
        next.remote && !self.remote
    }

    /// 配額用完時的做法 ([`QUOTA_RESUME`] 之一；不合規則的值當 `notify`：不自動開始回合)
    pub fn quota_resume(&self) -> &str {
        match self.quota_resume.as_deref() {
            None => QUOTA_RESUME[0],
            Some(v) if QUOTA_RESUME.contains(&v) => v,
            Some(_) => "notify",
        }
    }
}

/// 使用者替這個 Agent 關掉的 uran tool：拒絕。設定中沒有的 Agent 也拒絕
pub fn require_tool(cfg: &crate::config::Config, agent: &str, tool: &str) -> Result<()> {
    if cfg.agents.get(agent).is_some_and(|a| !a.tools_off().any(|t| t == tool)) {
        return Ok(());
    }
    Err(Error::new(format!(
        "{tool} is turned off for {agent} (agents.{agent}.{tool}); tell the user in your reply instead"
    )))
}

/// 等待中的核准上限的範圍
pub const PENDING_APPROVALS: std::ops::RangeInclusive<u8> = uran_web_proto::agents::PENDING_APPROVALS;
pub const PENDING_PER_ACTION: std::ops::RangeInclusive<u8> = uran_web_proto::agents::PENDING_PER_ACTION;

/// `compact_tokens` 的範圍
pub const COMPACT_TOKENS: std::ops::RangeInclusive<u32> = uran_web_proto::agents::COMPACT_TOKENS;
/// `compact_tokens` 省略時的容量
pub const DEFAULT_COMPACT_TOKENS: u32 = uran_web_proto::agents::DEFAULT_COMPACT_TOKENS;
/// `read_gate` 的範圍 (0 另外允許)
pub const READ_GATE: std::ops::RangeInclusive<u32> = uran_web_proto::agents::READ_GATE;
/// `read_gate` 省略時的值 (bytes，約 1 萬 token)
pub const READ_GATE_DEFAULT: u32 = 40_000;

impl AgentEntry {
    /// session 的環境變數 (寫進 session.json 的 `env`)：自動壓縮、1M context、subagent 的模型、effort。
    /// 值已由 [`check`] 檢查過；不合規則的略過 (fail closed：不帶不合規則的值)
    pub fn session_env(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut env = serde_json::Map::new();
        let mut set = |k: &str, v: String| {
            env.insert(k.into(), serde_json::Value::String(v));
        };
        // 一律明確帶容量：Claude Code 的 `auto` 在 resume 已超過 400k 的對話時會放大到 1M
        if self.compact == Some(0) {
            set("DISABLE_AUTO_COMPACT", "1".into());
        } else {
            let t = self.compact_tokens.filter(|t| COMPACT_TOKENS.contains(t));
            set(
                "CLAUDE_CODE_AUTO_COMPACT_WINDOW",
                t.unwrap_or(DEFAULT_COMPACT_TOKENS).to_string(),
            );
        }
        if self.context_1m == Some(false) {
            set("CLAUDE_CODE_DISABLE_1M_CONTEXT", "1".into());
        }
        if let Some(m) = self.subagent_model.as_deref().filter(|m| valid_model(m)) {
            set("CLAUDE_CODE_SUBAGENT_MODEL", m.into());
        }
        if let Some(e) = self.effort.as_deref().filter(|e| EFFORTS.contains(e)) {
            set("CLAUDE_CODE_EFFORT_LEVEL", e.into());
        }
        if !self.browse {
            set("URAN_BROWSE", "0".into());
        }
        // 省略或範圍外時不設 (hook 用預設的 READ_GATE_DEFAULT)
        if let Some(g) = self.read_gate.filter(|g| *g == 0 || READ_GATE.contains(g)) {
            set("URAN_READ_GATE", g.to_string());
        }
        env
    }
}

pub use uran_web_proto::agents::Conduct;

fn is_default(c: &Conduct) -> bool {
    *c == Conduct::default()
}

fn is_true(b: &bool) -> bool {
    *b
}

fn is_one(n: &u8) -> bool {
    *n == 1
}

/// 工作模式 (`coordinate`、`tasks`)
pub const MODES: &[&str] = uran_web_proto::agents::MODES;
pub const MODE_COORDINATE: &str = "coordinate";
pub const MODE_TASKS: &str = "tasks";
/// `thread_depth` 的上限
pub const MAX_THREAD_DEPTH: u8 = uran_web_proto::agents::MAX_THREAD_DEPTH;
/// `effort` 可用的值
pub const EFFORTS: &[&str] = uran_web_proto::agents::EFFORTS;
/// `coordinates` 的「全部 Agent」
pub const COORDINATE_ALL: &str = uran_web_proto::agents::COORDINATE_ALL;
pub use uran_web_proto::agents::{far_name, host_agent, split_far};

/// `hosts.<名稱>.directs`：同 `coordinates`。其他主機的 Agent 由這台轉送，`*` 不含它們
pub fn directs_ok(v: &[String]) -> bool {
    uran_web_proto::agents::coordinates_ok(v)
}

impl AgentEntry {
    /// 開了這個工作模式 (位元組完全相等)
    pub fn has_mode(&self, mode: &str) -> bool {
        self.modes.iter().any(|m| m == mode)
    }

    /// 開了指揮
    pub fn coordinates_on(&self) -> bool {
        self.has_mode(MODE_COORDINATE)
    }

    /// 開了任務佇列
    pub fn tasks_on(&self) -> bool {
        self.has_mode(MODE_TASKS)
    }

    /// 名為 `me` 的這個 Agent 的主對話可以指揮 `to`：開了指揮，且 `to` 是自己、在 `coordinates` 內，或 `coordinates` 含 `*` (只代表這台電腦的)。
    /// `to` 是否存在由呼叫端確認
    pub fn may_coordinate(&self, me: &str, to: &str) -> bool {
        self.coordinates_on()
            && (to == me
                || self.coordinates.iter().any(|c| c == to)
                || (names_all(&self.coordinates) && host_agent(to).is_none()))
    }

    /// 名為 `me` 的這個 Agent 可以把檔案交給 `to`：可以指揮的，或在 `handoff_to` 內 (`to` 是否存在由呼叫端確認)
    pub fn may_hand_to(&self, me: &str, to: &str) -> bool {
        to != me
            && (self.may_coordinate(me, to)
                || self.handoff_to.iter().any(|n| n == to)
                || (names_all(&self.handoff_to) && host_agent(to).is_none()))
    }

    /// 有可以交接檔案的對象
    pub fn hands_files(&self) -> bool {
        !self.handoff_to.is_empty() || (self.coordinates_on() && !self.coordinates.is_empty())
    }

    /// 改成 `next` 是否多了可以交接的對象 (放寬)
    pub fn handoff_loosens(&self, next: &AgentEntry) -> bool {
        names_added(&self.handoff_to, &next.handoff_to)
    }

    /// 改成 `next` 是否多了可以使用的 MCP Server (放寬)
    pub fn mcp_loosens(&self, next: &AgentEntry) -> bool {
        next.mcp.iter().any(|n| !self.mcp.contains(n))
    }

    /// 移到 Environment `to`。MCP Server 是 Environment 的，換了就全部取消 (同名的可能是別的 Server)；回傳取消的
    pub fn move_to(&mut self, to: &str) -> Vec<String> {
        if self.environment == to {
            return Vec::new();
        }
        self.environment = to.to_string();
        std::mem::take(&mut self.mcp)
    }

    /// 可以發瀏覽器通知 (`notify_user`)
    pub fn notifies(&self) -> bool {
        self.notify != Some(false)
    }

    /// 等待中的核准上限 (全部, 同一種操作)
    pub fn pending_limits(&self) -> (u8, u8) {
        use uran_web_proto::agents::{DEFAULT_PENDING_APPROVALS, DEFAULT_PENDING_PER_ACTION};
        (
            self.pending_approvals.unwrap_or(DEFAULT_PENDING_APPROVALS),
            self.pending_per_action.unwrap_or(DEFAULT_PENDING_PER_ACTION),
        )
    }

    /// 改成 `next` 時等待中的核准上限是否提高 (放寬)
    pub fn pending_loosens(&self, next: &AgentEntry) -> bool {
        let (old, new) = (self.pending_limits(), next.pending_limits());
        new.0 > old.0 || new.1 > old.1
    }

    /// 改成 `next` 是否放寬 (稽核的 `loosening`)：開了新的模式、多了可指揮的 Agent 或改成 `*`、Thread 層數變大、
    /// 指揮的細項變寬 ([`Conduct::loosens`])
    pub fn modes_loosen(&self, next: &AgentEntry) -> bool {
        next.modes.iter().any(|m| !self.modes.contains(m))
            || names_added(&self.coordinates, &next.coordinates)
            || next.thread_depth > self.thread_depth
            || self.conduct.loosens(&next.conduct)
    }
}

/// 有任何 Agent 開了任務佇列 (oberon 的 To-Do 與 label 輪詢只在這時進行)
pub fn any_tasks(agents: &BTreeMap<String, AgentEntry>) -> bool {
    agents.values().any(AgentEntry::tasks_on)
}

/// `parallel` 的上限
pub const MAX_PARALLEL: u8 = uran_web_proto::agents::MAX_PARALLEL;

impl Default for AgentEntry {
    fn default() -> Self {
        Self {
            environment: DEFAULT_ENV.into(),
            files: Files::Mac,
            model: None,
            permission_mode: None,
            modes: Vec::new(),
            coordinates: Vec::new(),
            handoff_to: Vec::new(),
            mcp: Vec::new(),
            thread_depth: 1,
            effort: None,
            approves: None,
            conduct: Conduct::default(),
            icon: None,
            color: None,
            icon_only: false,
            parallel: 1,
            compact: None,
            disabled_tools: Vec::new(),
            compact_tokens: None,
            context_1m: None,
            subagent_model: None,
            read_gate: None,
            pending_approvals: None,
            pending_per_action: None,
            notify: None,
            confirm_later: true,
            retro: true,
            learn_flows: true,
            tune_self: true,
            propose_setting: true,
            draft_issue: true,
            request_learn_mode: true,
            uran_skill: true,
            browse: true,
            quota_resume: None,
            remote: false,
        }
    }
}

/// `coordinates` 的上限
pub const MAX_COORDINATES: usize = uran_web_proto::agents::MAX_COORDINATES;

/// claude 的模型名稱或別名 (例：`opus`、`sonnet`、`claude-opus-5-5`、`opus[1m]`)：
/// 小寫英數開頭，之後為小寫英數與 `.-_[]`，1..=64 bytes (當成 `--model` 的值，不會被當成選項)
pub fn valid_model(m: &str) -> bool {
    uran_web_proto::admin::model_ok(m)
}

/// Agent 可選的 permission mode (`default`、`acceptEdits`、`plan`、`auto`、`dontAsk`；位元組完全相等)。
/// `bypassPermissions` 不在其中：會略過 managed 的 ask 規則，managed 設定也一律禁用
pub fn valid_permission_mode(m: &str) -> bool {
    uran_web_proto::admin::permission_mode_ok(m)
}

/// permission mode 的寬鬆程度 (稽核的 `loosening`)：plan、dontAsk < default < acceptEdits < auto。
/// 未設定 (沿用 settings.json) 以 default 計，改成 acceptEdits、auto 都算放寬
pub fn permission_mode_rank(m: Option<&str>) -> u8 {
    match m {
        Some("plan" | "dontAsk") => 0,
        Some("acceptEdits") => 2,
        Some("auto") => 3,
        _ => 1,
    }
}

/// 全部的 Environment 與 Agent 設定的檢查 (由 [`crate::config::Config::check`] 呼叫)。
pub fn check(environments: &BTreeMap<String, EnvironmentConfig>, agents: &BTreeMap<String, AgentEntry>) -> Result<()> {
    if environments.len() > MAX_ENVIRONMENTS {
        return Err(Error::new(format!("at most {MAX_ENVIRONMENTS} environments")));
    }
    if agents.len() > MAX_AGENTS {
        return Err(Error::new(format!("at most {MAX_AGENTS} agents")));
    }
    for (name, env) in environments {
        if !valid_name(name) {
            return Err(Error::new(format!("invalid environment name {name:?}")));
        }
        // 容器名稱 `uran-agent-<名稱>`：`edit` 會與編輯容器 `uran-agent-edit` 相撞
        if RESERVED_ENVIRONMENTS.contains(&name.as_str()) {
            return Err(Error::new(format!("environment name {name:?} is reserved")));
        }
        env.check(name)?;
        let slot_ok = if name == DEFAULT_ENV {
            env.slot == 0
        } else {
            (1..=MAX_ENVIRONMENTS as u32).contains(&env.slot)
        };
        if !slot_ok {
            return Err(Error::new(format!(
                "environments.{name}.slot must be 1..={MAX_ENVIRONMENTS} (0 for default)"
            )));
        }
        for (i, (_, host)) in env.https_forwards().enumerate() {
            let twice = env.https_forwards().skip(i + 1).any(|(_, h)| h == host);
            let other = environments
                .iter()
                .find(|(n, e)| *n < name && e.https_forwards().any(|(_, h)| h == host));
            if let Some(owner) = other.map(|(n, _)| n).or(twice.then_some(name)) {
                return Err(Error::new(format!(
                    "environments.{name}.forwards: {host}.localhost is already used by environment {owner}"
                )));
            }
        }
        if let Some(p) = env
            .plain_forwards()
            .find(|p| environments.iter().any(|(n, e)| n < name && e.forwards_port(*p)))
        {
            return Err(Error::new(format!(
                "environments.{name}.forwards: port {p} is forwarded by another environment"
            )));
        }
        if let Some((other, _)) = environments.iter().find(|(n, e)| *n < name && e.slot == env.slot) {
            return Err(Error::new(format!("environments.{name}.slot is also used by {other}")));
        }
    }
    for (name, a) in agents {
        if !valid_name(name) {
            return Err(Error::new(format!("invalid agent name {name:?}")));
        }
        if a.environment != DEFAULT_ENV && !environments.contains_key(&a.environment) {
            return Err(Error::new(format!(
                "agents.{name}.environment: no environment {:?}",
                a.environment
            )));
        }
        if a.model.as_deref().is_some_and(|m| !valid_model(m)) {
            return Err(Error::new(format!(
                "agents.{name}.model must be a model name or alias (a-z, 0-9 and .-_[], at most 64)"
            )));
        }
        if a.permission_mode.as_deref().is_some_and(|m| !valid_permission_mode(m)) {
            return Err(Error::new(format!(
                "agents.{name}.permission_mode must be one of {}",
                uran_web_proto::admin::PERMISSION_MODES.join(", ")
            )));
        }
        if let Some(i) = &a.icon
            && !uran_web_proto::agents::agent_icon_ok(i)
        {
            return Err(Error::new(format!(
                "agents.{name}.icon must be one of {} or an emoji listed on the agent page",
                uran_web_proto::agents::AGENT_ICONS.join(", ")
            )));
        }
        if let Some(c) = &a.color
            && !uran_web_proto::agents::AGENT_COLORS.contains(&c.as_str())
        {
            return Err(Error::new(format!(
                "agents.{name}.color must be one of {}",
                uran_web_proto::agents::AGENT_COLORS.join(", ")
            )));
        }
        if a.disabled_tools.len() > uran_web_proto::agents::BUILTIN_TOOLS.len()
            || a.disabled_tools.iter().enumerate().any(|(i, t)| {
                !uran_web_proto::agents::BUILTIN_TOOLS.contains(&t.as_str()) || a.disabled_tools[..i].contains(t)
            })
        {
            return Err(Error::new(format!(
                "agents.{name}.disabled_tools must list built-in tools ({}), each once",
                uran_web_proto::agents::BUILTIN_TOOLS.join(", ")
            )));
        }
        if a.compact.is_some_and(|c| c != 0) {
            return Err(Error::new(format!("agents.{name}.compact must be 0 (off)")));
        }
        if a.compact_tokens.is_some_and(|t| !COMPACT_TOKENS.contains(&t)) {
            return Err(Error::new(format!(
                "agents.{name}.compact_tokens must be between {} and {}",
                COMPACT_TOKENS.start(),
                COMPACT_TOKENS.end()
            )));
        }
        if a.quota_resume.as_deref().is_some_and(|v| !QUOTA_RESUME.contains(&v)) {
            return Err(Error::new(format!(
                "agents.{name}.quota_resume must be one of {}",
                QUOTA_RESUME.join(", ")
            )));
        }
        if a.read_gate.is_some_and(|g| g != 0 && !READ_GATE.contains(&g)) {
            return Err(Error::new(format!(
                "agents.{name}.read_gate must be 0 (off) or between {} and {}",
                READ_GATE.start(),
                READ_GATE.end()
            )));
        }
        for (key, v, range) in [
            ("pending_approvals", a.pending_approvals, PENDING_APPROVALS),
            ("pending_per_action", a.pending_per_action, PENDING_PER_ACTION),
        ] {
            if v.is_some_and(|n| !range.contains(&n)) {
                return Err(Error::new(format!(
                    "agents.{name}.{key} must be between {} and {}",
                    range.start(),
                    range.end()
                )));
            }
        }
        if a.subagent_model.as_deref().is_some_and(|m| !valid_model(m)) {
            return Err(Error::new(format!(
                "agents.{name}.subagent_model must be a model name or alias (a-z, 0-9 and .-_[], at most 64)"
            )));
        }
        if !(1..=MAX_PARALLEL).contains(&a.parallel) {
            return Err(Error::new(format!(
                "agents.{name}.parallel must be between 1 and {MAX_PARALLEL}"
            )));
        }
        if !uran_web_proto::agents::modes_ok(&a.modes) {
            return Err(Error::new(format!(
                "agents.{name}.modes must list {}, each once (chat is always on)",
                MODES.join(", ")
            )));
        }
        if !(1..=MAX_THREAD_DEPTH).contains(&a.thread_depth) {
            return Err(Error::new(format!(
                "agents.{name}.thread_depth must be between 1 and {MAX_THREAD_DEPTH}"
            )));
        }
        if a.effort.as_deref().is_some_and(|e| !EFFORTS.contains(&e)) {
            return Err(Error::new(format!(
                "agents.{name}.effort must be one of {}",
                EFFORTS.join(", ")
            )));
        }
        check_names(agents, name, "coordinates", &a.coordinates)?;
        check_names(agents, name, "handoff_to", &a.handoff_to)?;
        let servers = environment(environments, &a.environment).map(|e| &e.mcp);
        for (i, n) in a.mcp.iter().enumerate() {
            if a.mcp[..i].contains(n) || !servers.is_some_and(|s| s.contains_key(n)) {
                return Err(Error::new(format!(
                    "agents.{name}.mcp: {n:?} is listed twice or is not an MCP server of environment {}",
                    a.environment
                )));
            }
        }
        if let Err(why) = a.conduct.check() {
            return Err(Error::new(format!("agents.{name}.conduct: {why}")));
        }
        for (i, n) in a.approves.iter().flatten().enumerate() {
            if !crate::permits::APPROVABLE.contains(&n.as_str())
                || a.approves.as_ref().is_some_and(|l| l[..i].contains(n))
            {
                return Err(Error::new(format!(
                    "agents.{name}.approves: {n:?} is unknown or listed twice (expected {})",
                    crate::permits::APPROVABLE.join(", ")
                )));
            }
        }
    }
    Ok(())
}

/// 名稱清單含這台電腦的全部 Agent
fn names_all(v: &[String]) -> bool {
    v.iter().any(|n| n == COORDINATE_ALL)
}

/// `next` 比 `old` 多了 Agent (放寬)
fn names_added(old: &[String], next: &[String]) -> bool {
    next.iter()
        .any(|n| !old.contains(n) && (host_agent(n).is_some() || !names_all(old)))
}

/// `coordinates`、`handoff_to`：最多 [`MAX_COORDINATES`] 個，不重複。這台電腦的是 `*` 或設定內的其他 Agent；
/// 其他主機的是 `<主機>:<Agent>` (主機在不在設定內由 [`crate::hosts::check`] 檢查)
fn check_names(agents: &BTreeMap<String, AgentEntry>, name: &str, field: &str, list: &[String]) -> Result<()> {
    let bad = |why: String| Err(Error::new(format!("agents.{name}.{field}: {why}")));
    if list.len() > MAX_COORDINATES {
        return bad(format!("at most {MAX_COORDINATES} agents"));
    }
    for (i, n) in list.iter().enumerate() {
        let there = host_agent(n).is_some();
        if !there && n != COORDINATE_ALL && names_all(list) {
            return bad("\"*\" already stands for every agent here".into());
        }
        if !there && n != COORDINATE_ALL && !agents.contains_key(n) {
            return bad(format!("no agent {n:?}"));
        }
        if n == name || list[..i].contains(n) {
            return bad(format!("{n} is itself or listed twice"));
        }
    }
    Ok(())
}

/// Environment 的設定 (`default` 沒有設定時為預設值)
pub fn environment<'a>(
    environments: &'a BTreeMap<String, EnvironmentConfig>,
    name: &str,
) -> Option<&'a EnvironmentConfig> {
    static DEFAULT: std::sync::OnceLock<EnvironmentConfig> = std::sync::OnceLock::new();
    environments
        .get(name)
        .or_else(|| (name == DEFAULT_ENV).then(|| DEFAULT.get_or_init(EnvironmentConfig::default)))
}

/// 所有 Environment 的名稱 (`default` 在前，其餘依名稱)
pub fn environment_names(environments: &BTreeMap<String, EnvironmentConfig>) -> Vec<String> {
    let mut out = vec![DEFAULT_ENV.to_string()];
    out.extend(environments.keys().filter(|k| *k != DEFAULT_ENV).cloned());
    out
}

/// agent 網路 (`agents`) 的網段與固定 IP：`10.231.0.0/24`，Environment 依 [`environment_names`] 的順序
/// 為 `.10 + slot` ([`EnvironmentConfig::slot`])；動態分配 (其他服務、編輯容器) 只用 `.128/25`，不會與固定 IP 重疊
/// (`runtime/compose.yml` 的 `agents` 網路寫死同樣的值：由測試確認一致)
pub const AGENT_SUBNET: &str = "10.231.0.0/24";
/// 動態分配的範圍 (squid、portia 的 ACL：編輯容器等用全域白名單)
pub const AGENT_DYNAMIC: &str = "10.231.0.128/25";

/// Portia 的固定 IP：agent 容器的 `extra_hosts` 把 registry 的主機指到這裡 ([`crate::registry::hosts`])
pub const PORTIA_IP: &str = "10.231.0.9";

pub fn env_ip(slot: u32) -> String {
    format!("10.231.0.{}", 10 + slot)
}

/// Environment 的固定 IP (沒有這個 Environment 時為 `None`)
pub fn ip_of(environments: &BTreeMap<String, EnvironmentConfig>, name: &str) -> Option<String> {
    environment(environments, name).map(|e| env_ip(e.slot))
}

/// 新 Environment 的 slot：最小的未使用編號
pub fn next_slot(environments: &BTreeMap<String, EnvironmentConfig>) -> Result<u32> {
    (1..=MAX_ENVIRONMENTS as u32)
        .find(|s| !environments.values().any(|e| e.slot == *s))
        .ok_or_else(|| Error::new(format!("at most {MAX_ENVIRONMENTS} environments")))
}

/// Environment 的容器名稱：`default` 為 `uran-agent`，其他為 `uran-agent-<名稱>`
pub fn container(env: &str) -> String {
    if env == DEFAULT_ENV {
        "uran-agent".into()
    } else {
        format!("uran-agent-{env}")
    }
}

/// compose 的服務名稱：`default` 為 `agent`，其他為 `agent-env-<名稱>`
pub fn service(env: &str) -> String {
    if env == DEFAULT_ENV {
        "agent".into()
    } else {
        format!("agent-env-{env}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(env: &str) -> AgentEntry {
        AgentEntry {
            environment: env.into(),
            ..Default::default()
        }
    }

    /// coordinates：自己、重複、不存在、超過 16 個都拒絕；互相指揮可以 (層數由執行時擋)
    #[test]
    fn coordinates_are_checked() {
        let envs = BTreeMap::new();
        let with = |list: &[(&str, Vec<String>)]| {
            let agents: BTreeMap<String, AgentEntry> = list
                .iter()
                .map(|(n, c)| {
                    let a = AgentEntry {
                        coordinates: c.clone(),
                        ..Default::default()
                    };
                    (n.to_string(), a)
                })
                .collect();
            check(&envs, &agents)
        };
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(with(&[("lead", v(&["a", "b"])), ("a", v(&[])), ("b", v(&[]))]).is_ok());
        assert!(with(&[("lead", v(&["a"])), ("a", v(&["lead"]))]).is_ok());
        assert!(with(&[("lead", v(&["lead"]))]).is_err(), "itself");
        assert!(with(&[("lead", v(&["a", "a"])), ("a", v(&[]))]).is_err(), "twice");
        assert!(with(&[("lead", v(&["ghost"]))]).is_err(), "no such agent");
        assert!(with(&[("lead", v(&["A"])), ("a", v(&[]))]).is_err(), "case");
        let many: Vec<(String, Vec<String>)> = (0..17).map(|i| (format!("a{i}"), Vec::new())).collect();
        let mut list: Vec<(&str, Vec<String>)> = many.iter().map(|(n, c)| (n.as_str(), c.clone())).collect();
        list.push(("lead", many.iter().map(|(n, _)| n.clone()).collect()));
        assert!(with(&list).is_err(), "17 agents");
        list.last_mut().unwrap().1.pop();
        assert!(with(&list).is_ok(), "16 agents");
    }

    /// 工作模式、Thread 層數、effort、`coordinates` 的 `*`：大小寫、空白、重複、`*` 混在清單、不存在的 Agent 都拒絕
    #[test]
    fn modes_are_checked() {
        let envs = BTreeMap::new();
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let with = |a: AgentEntry| {
            let agents = BTreeMap::from([("lead".to_string(), a), ("dev".to_string(), AgentEntry::default())]);
            check(&envs, &agents)
        };
        let modes = |m: &[&str]| AgentEntry {
            modes: v(m),
            ..Default::default()
        };
        for ok in [
            &[][..],
            &["coordinate"],
            &["tasks"],
            &["coordinate", "tasks"],
            &["tasks", "coordinate"],
        ] {
            assert!(with(modes(ok)).is_ok(), "{ok:?}");
        }
        for bad in [
            &["Coordinate"][..],
            &["coordinate "],
            &[" tasks"],
            &["TASKS"],
            &["chat"],
            &["coordinate", "coordinate"],
            &[""],
            &["*"],
            &["coordinate\u{200b}"],
        ] {
            assert!(with(modes(bad)).is_err(), "{bad:?}");
        }
        let coord = |c: &[&str]| AgentEntry {
            modes: v(&["coordinate"]),
            coordinates: v(c),
            ..Default::default()
        };
        assert!(with(coord(&["*"])).is_ok());
        assert!(with(coord(&["dev"])).is_ok());
        for bad in [
            &["*", "dev"][..],
            &["dev", "*"],
            &["*", "*"],
            &["**"],
            &[" *"],
            &["ghost"],
            &["lead"],
            &["Dev"],
        ] {
            assert!(with(coord(bad)).is_err(), "{bad:?}");
        }
        for d in [1, 2, 3] {
            let a = AgentEntry {
                thread_depth: d,
                ..Default::default()
            };
            assert!(with(a).is_ok(), "{d}");
        }
        for d in [0, 4, 255] {
            let a = AgentEntry {
                thread_depth: d,
                ..Default::default()
            };
            assert!(with(a).is_err(), "{d}");
        }
        for e in EFFORTS {
            let a = AgentEntry {
                effort: Some(e.to_string()),
                ..Default::default()
            };
            assert!(with(a).is_ok(), "{e}");
        }
        for e in ["High", "high ", "", "ultra", "--max", "max\n"] {
            let a = AgentEntry {
                effort: Some(e.into()),
                ..Default::default()
            };
            assert!(with(a).is_err(), "{e:?}");
        }
        // 預設值不寫進設定檔
        let toml = toml::to_string(&AgentEntry::default()).unwrap();
        for k in ["modes", "thread_depth", "effort", "coordinates"] {
            assert!(!toml.contains(k), "{toml}");
        }
        let parsed: AgentEntry = toml::from_str(
            "modes = [\"coordinate\", \"tasks\"]\nthread_depth = 2\neffort = \"high\"\ncoordinates = [\"*\"]",
        )
        .unwrap();
        assert_eq!(
            (parsed.modes.len(), parsed.thread_depth, parsed.effort.as_deref()),
            (2, 2, Some("high"))
        );
    }

    /// 誰能被指揮：開了 coordinate 才有；自己一律可以；清單內的；`*` 為全部
    #[test]
    fn coordinate_scope() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let a = |modes: &[&str], c: &[&str]| AgentEntry {
            modes: v(modes),
            coordinates: v(c),
            ..Default::default()
        };
        assert!(!a(&[], &["dev"]).may_coordinate("lead", "lead"), "coordinate off");
        assert!(!a(&["tasks"], &["*"]).may_coordinate("lead", "dev"), "coordinate off");
        assert!(a(&["coordinate"], &[]).may_coordinate("lead", "lead"), "itself");
        assert!(!a(&["coordinate"], &[]).may_coordinate("lead", "dev"));
        assert!(a(&["coordinate"], &["dev"]).may_coordinate("lead", "dev"));
        assert!(!a(&["coordinate"], &["dev"]).may_coordinate("lead", "ops"));
        assert!(!a(&["coordinate"], &["dev"]).may_coordinate("lead", "Dev"));
        assert!(a(&["coordinate"], &["*"]).may_coordinate("lead", "ops"));
        // 放寬：開模式、加人、改成 *、層數變大；反向不算
        let base = a(&["coordinate"], &["dev"]);
        assert!(base.modes_loosen(&a(&["coordinate", "tasks"], &["dev"])));
        assert!(base.modes_loosen(&a(&["coordinate"], &["dev", "ops"])));
        assert!(base.modes_loosen(&a(&["coordinate"], &["*"])));
        assert!(base.modes_loosen(&AgentEntry {
            thread_depth: 2,
            ..base.clone()
        }));
        assert!(!base.modes_loosen(&a(&[], &[])));
        assert!(!a(&["coordinate"], &["*"]).modes_loosen(&base));
        assert!(!base.modes_loosen(&base));
        let fresh = AgentEntry::default();
        assert!(fresh.modes_loosen(&a(&["coordinate"], &[])));
        assert!(!fresh.modes_loosen(&AgentEntry::default()));
    }

    /// effort 以 `CLAUDE_CODE_EFFORT_LEVEL` 帶進 session.json 的 env；不合規則的值不帶
    #[test]
    fn effort_goes_to_the_session_env() {
        let with = |e: Option<&str>| {
            AgentEntry {
                effort: e.map(str::to_string),
                ..Default::default()
            }
            .session_env()
        };
        assert_eq!(with(Some("xhigh"))["CLAUDE_CODE_EFFORT_LEVEL"], "xhigh");
        assert_eq!(with(Some("max"))["CLAUDE_CODE_EFFORT_LEVEL"], "max");
        assert!(!with(None).contains_key("CLAUDE_CODE_EFFORT_LEVEL"));
        assert!(!with(Some("High")).contains_key("CLAUDE_CODE_EFFORT_LEVEL"));
        assert!(!with(Some("high\nX=1")).contains_key("CLAUDE_CODE_EFFORT_LEVEL"));
    }

    /// 頭像的圖示：只接受清單內的名稱 (大小寫、空白、路徑、HTML 都拒絕)
    #[test]
    fn icons_are_checked() {
        let envs = BTreeMap::new();
        let with = |icon: Option<&str>| {
            let a = AgentEntry {
                icon: icon.map(str::to_string),
                ..Default::default()
            };
            check(&envs, &BTreeMap::from([("main".to_string(), a)]))
        };
        assert!(with(None).is_ok());
        assert!(with(Some("rocket")).is_ok());
        for bad in ["Rocket", "rocket ", "../bot", "<svg>", "", "gear"] {
            assert!(with(Some(bad)).is_err(), "{bad:?}");
        }
    }

    /// 頭像的顏色：只接受清單內的名稱；顏色與樣式沒設定時不寫進設定檔
    #[test]
    fn colors_are_checked() {
        let envs = BTreeMap::new();
        let with = |toml: &str| {
            check(
                &envs,
                &BTreeMap::from([("main".to_string(), toml::from_str(toml).unwrap())]),
            )
        };
        assert!(with("color = \"sky\"\nicon_only = true").is_ok());
        for bad in ["Sky", "sky ", "", "#fff", "red;background:url(x)"] {
            assert!(with(&format!("color = {bad:?}")).is_err(), "{bad:?}");
        }
        let text = toml::to_string(&AgentEntry::default()).unwrap();
        assert!(!text.contains("color") && !text.contains("icon_only"), "{text}");
    }

    /// 自動壓縮：0 到 100；超過範圍拒絕；沒設定時不寫進設定檔
    #[test]
    fn disabled_tools_are_checked() {
        let parsed: AgentEntry = toml::from_str("disabled_tools = [\"WebFetch\", \"Agent\"]").unwrap();
        assert_eq!(parsed.disabled_tools, ["WebFetch", "Agent"]);
        assert!(
            !toml::to_string(&AgentEntry::default())
                .unwrap()
                .contains("disabled_tools")
        );
        let envs = BTreeMap::new();
        let with = |tools: &[&str]| {
            let a = AgentEntry {
                disabled_tools: tools.iter().map(|t| t.to_string()).collect(),
                ..Default::default()
            };
            check(&envs, &BTreeMap::from([("main".to_string(), a)]))
        };
        assert!(with(&["WebFetch", "Agent"]).is_ok());
        for bad in [
            &["webfetch"][..],
            &["*"],
            &["Bash(rm *)"],
            &["mcp__uran__push"],
            &["Read", "Read"],
            &["Read "],
        ] {
            assert!(with(bad).is_err(), "{bad:?}");
        }
    }

    /// 等待中的核准上限：省略為 20、3；範圍外拒絕；任一項提高 (含清除後變高) 是放寬
    #[test]
    fn pending_limits_are_checked() {
        let with = |all: Option<u8>, per_action: Option<u8>| AgentEntry {
            pending_approvals: all,
            pending_per_action: per_action,
            ..Default::default()
        };
        let ok = |e: AgentEntry| check(&BTreeMap::new(), &BTreeMap::from([("a".to_string(), e)])).is_ok();
        assert_eq!(with(None, None).pending_limits(), (20, 3));
        assert_eq!(with(Some(1), Some(20)).pending_limits(), (1, 20));
        assert!(!toml::to_string(&with(None, None)).unwrap().contains("pending"));
        for good in [(Some(1), Some(1)), (Some(100), Some(20)), (Some(2), None)] {
            assert!(ok(with(good.0, good.1)), "{good:?}");
        }
        for bad in [
            (Some(0), None),
            (Some(101), None),
            (Some(255), None),
            (None, Some(0)),
            (None, Some(21)),
        ] {
            assert!(!ok(with(bad.0, bad.1)), "{bad:?}");
        }
        for bad in ["256", "-1", "2.5", "\"20\"", "true"] {
            assert!(
                toml::from_str::<AgentEntry>(&format!("pending_approvals = {bad}")).is_err(),
                "{bad}"
            );
        }
        for (from, to, looser) in [
            ((None, None), (Some(20), Some(3)), false),
            ((None, None), (Some(21), None), true),
            ((None, None), (Some(5), Some(4)), true),
            ((Some(5), Some(1)), (None, Some(1)), true),
            ((Some(50), Some(9)), (None, None), false),
        ] {
            let (from, to) = (with(from.0, from.1), with(to.0, to.1));
            assert_eq!(from.pending_loosens(&to), looser, "{from:?} {to:?}");
        }
    }

    #[test]
    fn compact_is_checked() {
        let parsed: AgentEntry = toml::from_str("environment = \"default\"\ncompact = 0").unwrap();
        assert_eq!(parsed.compact, Some(0));
        assert!(!toml::to_string(&AgentEntry::default()).unwrap().contains("compact"));
        assert!(toml::from_str::<AgentEntry>("compact = 300").is_err());
        assert!(toml::from_str::<AgentEntry>("compact = -1").is_err());
        let parsed: AgentEntry = toml::from_str(
            "environment = \"default\"\ncompact_tokens = 150000\ncontext_1m = false\nsubagent_model = \"sonnet\"",
        )
        .unwrap();
        assert_eq!(
            (
                parsed.compact_tokens,
                parsed.context_1m,
                parsed.subagent_model.as_deref()
            ),
            (Some(150_000), Some(false), Some("sonnet"))
        );
        let one = |e: AgentEntry| check(&BTreeMap::new(), &BTreeMap::from([("a".to_string(), e)]));
        assert!(one(parsed).is_ok());
        // 百分比已移除：0 以外的 compact 拒絕
        for c in [1, 70, 100] {
            assert!(
                one(AgentEntry {
                    compact: Some(c),
                    ..AgentEntry::default()
                })
                .is_err(),
                "{c}"
            );
        }
        for t in [0, 20_000, 99_999, 1_000_001, u32::MAX] {
            assert!(
                one(AgentEntry {
                    compact_tokens: Some(t),
                    ..AgentEntry::default()
                })
                .is_err(),
                "{t}"
            );
        }
        for g in [1, 9_999, 1_000_001, u32::MAX] {
            assert!(
                one(AgentEntry {
                    read_gate: Some(g),
                    ..AgentEntry::default()
                })
                .is_err(),
                "{g}"
            );
        }
        for g in [0, 10_000, 40_000, 1_000_000] {
            assert!(
                one(AgentEntry {
                    read_gate: Some(g),
                    ..AgentEntry::default()
                })
                .is_ok(),
                "{g}"
            );
        }
        for m in ["--help", "Sonnet", "a b", "sonnet\n", ""] {
            assert!(
                one(AgentEntry {
                    subagent_model: Some(m.into()),
                    ..AgentEntry::default()
                })
                .is_err(),
                "{m:?}"
            );
        }
    }

    /// 平行數：1 到 8；0 與超過上限拒絕；預設 1 不寫進設定檔
    #[test]
    fn parallel_is_checked() {
        let envs = BTreeMap::new();
        let with = |n: u8| {
            let a = AgentEntry {
                parallel: n,
                ..Default::default()
            };
            check(&envs, &BTreeMap::from([("main".to_string(), a)]))
        };
        assert!(with(1).is_ok() && with(MAX_PARALLEL).is_ok());
        assert!(with(0).is_err() && with(MAX_PARALLEL + 1).is_err());
        let toml = toml::to_string(&AgentEntry::default()).unwrap();
        assert!(!toml.contains("parallel"), "{toml}");
        let parsed: AgentEntry = toml::from_str("environment = \"default\"\nparallel = 3").unwrap();
        assert_eq!(parsed.parallel, 3);
        assert_eq!(
            toml::from_str::<AgentEntry>("environment = \"default\"")
                .unwrap()
                .parallel,
            1
        );
    }

    /// 模型名稱：別名與完整名稱可以；選項、大寫、空白、控制字元、太長都拒絕
    #[test]
    fn models_are_checked() {
        for ok in ["opus", "sonnet", "claude-opus-5-5", "opus[1m]", "claude-haiku-5-5"] {
            assert!(valid_model(ok), "{ok}");
        }
        for bad in [
            "",
            "-p",
            "--dangerously-skip-permissions",
            "Opus",
            "a b",
            "a;b",
            "a\nb",
            &"a".repeat(65),
        ] {
            assert!(!valid_model(bad), "{bad}");
        }
        let envs = BTreeMap::new();
        let mut bad_model = BTreeMap::new();
        bad_model.insert(
            "a".to_string(),
            AgentEntry {
                model: Some("--help".into()),
                ..Default::default()
            },
        );
        assert!(check(&envs, &bad_model).is_err());
    }

    #[test]
    fn permission_mode_ranks() {
        let r = permission_mode_rank;
        assert!(r(Some("plan")) < r(None) && r(Some("dontAsk")) < r(Some("default")));
        assert_eq!(r(None), r(Some("default")));
        assert!(r(Some("default")) < r(Some("acceptEdits")) && r(Some("acceptEdits")) < r(Some("auto")));
    }

    /// permission mode：五個值可用；bypassPermissions 與其變形、未知值拒絕
    #[test]
    fn permission_modes_exclude_bypass() {
        let envs = BTreeMap::new();
        let with = |m: &str| {
            let mut agents = BTreeMap::new();
            agents.insert(
                "a".to_string(),
                AgentEntry {
                    permission_mode: Some(m.into()),
                    ..Default::default()
                },
            );
            check(&envs, &agents)
        };
        for ok in ["default", "acceptEdits", "plan", "auto", "dontAsk"] {
            assert!(with(ok).is_ok(), "{ok}");
        }
        for bad in [
            "bypassPermissions",
            "BypassPermissions",
            "bypasspermissions",
            " bypassPermissions",
            "acceptedits",
            "ACCEPTEDITS",
            "plan\n",
            "",
            "--dangerously-skip-permissions",
        ] {
            assert!(with(bad).is_err(), "{bad:?}");
        }
        // TOML 讀入時同樣檢查
        let toml = "environment = \"default\"\npermission_mode = \"bypassPermissions\"\n";
        let entry: AgentEntry = toml::from_str(toml).unwrap();
        let mut agents = BTreeMap::new();
        agents.insert("a".to_string(), entry);
        assert!(check(&envs, &agents).is_err());
    }

    /// runtime/compose.yml 的 agents 網路與這裡的常數一致 (default 的固定 IP 為 slot 0)
    #[test]
    fn compose_network_matches_the_constants() {
        let compose = include_str!("../../runtime/compose.yml");
        assert!(compose.contains(&format!(
            "- subnet: {AGENT_SUBNET}\n          ip_range: {AGENT_DYNAMIC}\n"
        )));
        assert!(compose.contains(&format!("ipv4_address: {}\n", env_ip(0))));
        assert!(compose.contains(&format!("ipv4_address: {PORTIA_IP}\n")));
        assert!((0..=MAX_ENVIRONMENTS as u32).all(|s| env_ip(s) != PORTIA_IP));
    }

    #[test]
    fn glob_matches_like_portia() {
        assert!(glob("*", "x") && glob("@types/*", "@types/node") && glob("a*c", "abbc"));
        assert!(!glob("a*c", "abd") && !glob("react", "react-dom") && !glob("@types/*", "types/x"));
        assert!(glob("a**b", "ab") && glob("", ""));
    }

    #[test]
    fn names_follow_the_agent_rule() {
        for ok in ["a", "default", "web-1", &"a".repeat(32)] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in ["", "A", "1a", "-a", "a_b", "a.b", &"a".repeat(33), "é"] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn inheritance_merges_lists() {
        let g = vec!["a.com".to_string(), "b.com".to_string()];
        let own = vec!["b.com".to_string(), "c.com".to_string()];
        assert_eq!(Inherit::Inherit.merge(&g, &own), ["a.com", "b.com"]);
        assert_eq!(Inherit::Append.merge(&g, &own), ["a.com", "b.com", "c.com"]);
        assert_eq!(Inherit::Ignore.merge(&g, &own), ["b.com", "c.com"]);
        // Claude Code 的網域一律保留 (Ignore 且清單為空也一樣)
        let env = EnvironmentConfig {
            domains_mode: Inherit::Ignore,
            ..Default::default()
        };
        assert_eq!(env.effective_domains(&g), REQUIRED_DOMAINS);
    }

    #[test]
    fn environment_values_are_checked() {
        assert!(EnvironmentConfig::default().check("x").is_ok());
        let bad = [
            EnvironmentConfig {
                domains: vec!["Example.com".into()],
                ..Default::default()
            },
            EnvironmentConfig {
                domains: vec!["exa mple.com".into()],
                ..Default::default()
            },
            EnvironmentConfig {
                npm: vec!["Bad Name".into()],
                ..Default::default()
            },
            EnvironmentConfig {
                package_requests: "ask".into(),
                ..Default::default()
            },
            EnvironmentConfig {
                lifecycle: "never".into(),
                ..Default::default()
            },
            EnvironmentConfig {
                idle_minutes: 4,
                ..Default::default()
            },
            EnvironmentConfig {
                idle_minutes: 1441,
                ..Default::default()
            },
        ];
        for e in bad {
            assert!(e.check("x").is_err(), "{e:?}");
        }
        let ok = EnvironmentConfig {
            domains: vec![".github.com".into(), "crates.io".into()],
            npm: vec!["@types/*".into()],
            ..Default::default()
        };
        assert!(ok.check("x").is_ok());
    }

    #[test]
    fn everything_is_checked_together() {
        let mut envs = BTreeMap::new();
        let mut agents = BTreeMap::new();
        agents.insert("main".to_string(), agent(DEFAULT_ENV));
        assert!(check(&envs, &agents).is_ok(), "default exists without a section");
        agents.insert("web".to_string(), agent("dev"));
        assert!(check(&envs, &agents).unwrap_err().0.contains("no environment"));
        envs.insert("dev".to_string(), EnvironmentConfig::default());
        assert!(
            check(&envs, &agents).unwrap_err().0.contains("slot"),
            "slot 0 is default's"
        );
        envs.get_mut("dev").unwrap().slot = 1;
        assert!(check(&envs, &agents).is_ok());
        // `edit` 的容器名稱會與編輯容器相撞
        let mut reserved = envs.clone();
        reserved.insert(
            "edit".into(),
            EnvironmentConfig {
                slot: 2,
                ..Default::default()
            },
        );
        assert!(check(&reserved, &agents).unwrap_err().0.contains("reserved"));
        // slot：default 固定 0、其他 1..=MAX 且不重複
        let mut more = envs.clone();
        more.insert(
            "ops".into(),
            EnvironmentConfig {
                slot: 1,
                ..Default::default()
            },
        );
        assert!(check(&more, &agents).unwrap_err().0.contains("also used by"));
        more.get_mut("ops").unwrap().slot = MAX_ENVIRONMENTS as u32 + 1;
        assert!(check(&more, &agents).is_err());
        assert_eq!(next_slot(&envs).unwrap(), 2);
        more.remove("ops");
        more.insert(
            DEFAULT_ENV.into(),
            EnvironmentConfig {
                slot: 3,
                ..Default::default()
            },
        );
        assert!(check(&more, &agents).is_err(), "default must stay on slot 0");
        // 永久轉送：1024 以上、同一個 Environment 不重複、不同 Environment 不共用同一個 port、最多 16 個
        let mut fw = envs.clone();
        fw.get_mut("dev").unwrap().forwards = vec![5173.into(), 3000.into()];
        assert!(check(&fw, &agents).is_ok());
        for bad in [
            vec![80],
            vec![1023],
            vec![5173, 5173],
            (2000..2017).collect::<Vec<u16>>(),
        ] {
            fw.get_mut("dev").unwrap().forwards = bad.iter().map(|p| (*p).into()).collect();
            assert!(check(&fw, &agents).is_err(), "{bad:?}");
        }
        // HTTPS：同一個 port 可同時有兩種；名稱在所有 Environment 中唯一
        let https = |port, host| PermanentForward::new(port, Some(host));
        fw.get_mut("dev").unwrap().forwards = vec![5173.into(), https(5173, "app"), https(5173, "app2")];
        check(&fw, &agents).unwrap();
        for bad in [vec![https(80, "app")], vec![https(3000, "app"), https(5173, "app")]] {
            fw.get_mut("dev").unwrap().forwards = bad;
            assert!(check(&fw, &agents).is_err());
        }
        fw.get_mut("dev").unwrap().forwards = (2000..2016).map(PermanentForward::Port).collect();
        assert!(check(&fw, &agents).is_ok());
        let full = fw["dev"].forward_room("dev").unwrap_err().0;
        assert!(
            full.contains("dev already has 16") && full.contains("(2000, 2001, ") && full.contains(", 2015)"),
            "{full}"
        );
        fw.get_mut("dev").unwrap().forwards.pop();
        assert!(fw["dev"].forward_room("dev").is_ok());
        fw.get_mut("dev").unwrap().forwards = vec![5173.into()];
        fw.insert(
            DEFAULT_ENV.into(),
            EnvironmentConfig {
                forwards: vec![5173.into()],
                ..Default::default()
            },
        );
        assert!(check(&fw, &agents).unwrap_err().0.contains("another environment"));
        agents.insert("Bad".to_string(), AgentEntry::default());
        assert!(check(&envs, &agents).is_err());
        agents.remove("Bad");
    }

    #[test]
    fn environment_addresses() {
        let envs: BTreeMap<String, EnvironmentConfig> = [
            ("web", EnvironmentConfig::default()),
            ("api", EnvironmentConfig::default()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        assert_eq!(environment_names(&envs), ["default", "api", "web"]);
        assert_eq!(
            (env_ip(0), env_ip(32)),
            ("10.231.0.10".to_string(), "10.231.0.42".to_string())
        );
        assert!(environment(&envs, "default").is_some() && environment(&envs, "nope").is_none());
        assert_eq!(
            (container("default"), container("web")),
            ("uran-agent".into(), "uran-agent-web".into())
        );
        assert_eq!(
            (service("default"), service("web")),
            ("agent".into(), "agent-env-web".into())
        );
    }

    fn server(url: &str, secret: Option<&str>) -> McpServer {
        McpServer {
            url: url.into(),
            secret: secret.map(Into::into),
        }
    }

    /// MCP Server 的主機一併開放，已涵蓋的不重複；移除就收回，手動加入的保留。`own`、`ignore` 等模式都一樣
    #[test]
    fn mcp_hosts_follow_their_servers() {
        let global = vec![".wide.example".to_string()];
        for mode in [Inherit::Inherit, Inherit::Append, Inherit::Ignore] {
            let mut env = EnvironmentConfig {
                domains_mode: mode,
                domains: vec!["kept.example.com".into()],
                ..Default::default()
            };
            let before = env.effective_domains(&global);
            env.mcp.insert("a".into(), server("https://mcp.example.com/mcp", None));
            env.mcp
                .insert("b".into(), server("https://mcp.example.com:8443/x", None));
            env.mcp
                .insert("c".into(), server("https://mcp.example.com/other", None));
            env.mcp.insert("d".into(), server("https://a.wide.example/", None));
            env.check("web").unwrap();
            let after = env.effective_domains(&global);
            let count = |d: &str| after.iter().filter(|x| *x == d).count();
            assert_eq!(
                (count("mcp.example.com"), count("mcp.example.com:8443")),
                (1, 1),
                "{after:?}"
            );
            assert_eq!(
                count("a.wide.example"),
                usize::from(matches!(mode, Inherit::Ignore)),
                "{after:?}"
            );
            env.mcp.clear();
            assert_eq!(env.effective_domains(&global), before);
        }
        assert!(covers(".example.com", "example.com") && covers(".example.com", "a.example.com"));
        assert!(!covers(".example.com", "notexample.com") && !covers("example.com", "a.example.com"));
        assert!(!covers(".example.com", "a.example.com:8443"), "a port is one host");
    }

    #[test]
    fn mcp_settings_are_checked() {
        let mut env = EnvironmentConfig {
            slot: 1,
            ..Default::default()
        };
        env.mcp.insert(
            "sentry".into(),
            server("https://mcp.example.com/", Some("SENTRY_TOKEN")),
        );
        assert!(env.check("web").is_err(), "the secret must exist in this environment");
        env.secrets.insert("SENTRY_TOKEN".into(), String::new());
        env.check("web").unwrap();
        for i in 0..MAX_MCP_SERVERS {
            env.mcp
                .insert(format!("s{i}"), server("https://mcp.example.com/", None));
        }
        assert!(env.check("web").is_err(), "too many");
        env.mcp.retain(|n, _| n == "sentry");
        let envs: BTreeMap<_, _> = [("web".to_string(), env)].into();
        let agent = |env: &str, mcp: &[&str]| {
            let a = AgentEntry {
                environment: env.into(),
                mcp: mcp.iter().map(|s| s.to_string()).collect(),
                ..Default::default()
            };
            check(&envs, &[("main".to_string(), a)].into())
        };
        agent("web", &["sentry"]).unwrap();
        for (env, mcp) in [
            ("default", &["sentry"][..]),
            ("web", &["sentry", "sentry"]),
            ("web", &["ghost"]),
            ("web", &["*"]),
            ("web", &["uran"]),
        ] {
            assert!(agent(env, mcp).is_err(), "{env} {mcp:?}");
        }
    }
}

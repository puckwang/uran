//! 設定檔 `~/.uran/settings.toml`：只經子指令修改，取代 `.env` 與 `uran.toml`。

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::home::{self, Home};

pub const COMPOSE_FILE: &str = "compose.yml";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EnginePref {
    #[default]
    Auto,
    Podman,
    Docker,
}

#[derive(Debug, Default, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub engine: EnginePref,
    /// 設定改變後，沒有回合在執行時 core daemon 自動重啟來套用 (`commands::restart`)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_restart: bool,
    /// agent 的 workspace (主機上的絕對路徑)；`None` 為 `~/uran-workspace`。
    /// 讀取時不檢查 (設定錯了也能 `uran config unset workspace`)，使用前由 `agent::workspace_path`、`agent::prepare` 檢查
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// egress 白名單；`None` 為內建預設
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<Vec<String>>,
    /// 暫停的網域：仍在 `network` 清單上，但不寫進 egress 的白名單 (`uran network pause`)。只比對清單上的原樣
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub network_paused: Vec<String>,
    #[serde(default)]
    pub package: Packages,
    #[serde(default)]
    pub agent: AgentConfig,
    #[serde(default)]
    pub db: DbConfig,
    /// 流程 (`crate::features`)
    #[serde(default)]
    pub flows: FeatureConfig,
    /// 定期排程與盯 MR (`crate::features`)
    #[serde(default)]
    pub schedules: FeatureConfig,
    /// GitLab connector (oberon)
    #[serde(default)]
    pub gitlab: GitlabConfig,
    /// GitHub connector (oberon-github)
    #[serde(default)]
    pub github: crate::github::GithubConfig,
    /// WebUI (titania)
    #[serde(default)]
    pub web: WebConfig,
    /// 對話大廳 (`docs/web/lobby.md`)
    #[serde(default)]
    pub lobby: LobbyConfig,
    /// 新版本的檢查
    #[serde(default)]
    pub updates: UpdatesConfig,
    /// 自動備份 (`docs/backup.md`)
    #[serde(default)]
    pub backup: BackupConfig,
    /// 自動清理
    #[serde(default)]
    pub cleanup: CleanupConfig,
    /// 套件檢查 (cressida)
    #[serde(default)]
    pub sca: ScaConfig,
    /// 呼叫工具前掃描指定的內容 ([`crate::tool_scan`])
    #[serde(default)]
    pub tool_scan: crate::tool_scan::ToolScanConfig,
    /// Environment (agent 容器、網域與套件白名單)：`default` 沒有設定時為預設值
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub environments: std::collections::BTreeMap<String, crate::agents::EnvironmentConfig>,
    /// Agent (身分、所屬 Environment、Auto 規則)
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub agents: std::collections::BTreeMap<String, crate::agents::AgentEntry>,
    /// SSH 金鑰 (`uran ssh`；`crate::ssh`)，私鑰在 `secrets/ssh-<名稱>`
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub ssh: std::collections::BTreeMap<String, crate::ssh::Key>,
    /// 加入的遠端 uran (`uran host add`；[`crate::hosts`])，私鑰在 `secrets/host-<名稱>`
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub hosts: std::collections::BTreeMap<String, crate::hosts::Host>,
    /// 讓其他電腦的 uran 連到這台 (`uran host allow`)
    #[serde(default, skip_serializing_if = "crate::hosts::HostAccess::is_off")]
    pub host_access: crate::hosts::HostAccess,
    /// 權限模式 (`crate::permits`)
    #[serde(default, skip_serializing_if = "Permissions::is_empty")]
    pub permissions: Permissions,
    /// 等待使用者確認的遷移 (`uran config migrate --yes`)：這次讀取已套用 fail closed 的設定，不可存檔
    #[serde(skip)]
    pub pending_migration: Option<crate::migrations::Pending>,
}

/// `[permissions]`：核准動作 (`package`、`forward`、`transfer`) 與 managed-settings 規則的模式，只存與預設不同的
/// (flatten 不能與 `deny_unknown_fields` 併用：未知的鍵由 [`crate::permits::check`] 拒絕)
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Permissions {
    #[serde(default, flatten)]
    pub actions: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub rules: std::collections::BTreeMap<String, String>,
}

impl Permissions {
    pub fn is_empty(&self) -> bool {
        self.actions.is_empty() && self.rules.is_empty()
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Packages {
    #[serde(default)]
    pub npm: Vec<String>,
    #[serde(default)]
    pub nuget: Vec<String>,
    #[serde(default)]
    pub pypi: Vec<String>,
    /// 暫停的套件：仍在上面的清單上，但不寫進 Portia 的白名單 (`uran package pause`)。只比對清單上的原樣
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub npm_paused: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nuget_paused: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pypi_paused: Vec<String>,
    /// 上游 registry 與順序 (npm、NuGet)；空的時候只用公有 registry
    #[serde(default, skip_serializing_if = "crate::registry::Upstreams::is_empty")]
    pub upstreams: crate::registry::Upstreams,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct AgentConfig {
    pub memory: String,
    pub cpus: String,
    pub git_user_name: String,
    pub git_user_email: String,
    /// agent image 建置超過這麼多天時，`uran start`、`uran agent` 提醒重建；0 為不提醒
    pub image_max_age_days: u32,
    /// agent image 建置時額外安裝的 Ubuntu 套件 (`apt-get install`)；名稱見 [`check_apt_packages`]。
    /// 讀取時不檢查 (設定錯了也能 `uran config unset agent.apt_packages`)；存檔、`uran start`、`uran agent`、
    /// 建置前由 [`AgentConfig::apt_packages_arg`] 檢查
    pub apt_packages: Vec<String>,
    /// 開 session 時載入的 LSP 語言 ([`LSP_LANGUAGES`] 的子集合，docs/code-analysis.md)：建置 agent image 時只安裝這些
    /// language server。讀取時不檢查 (同 `apt_packages`)；存檔、建置前由 [`AgentConfig::lsp_arg`] 檢查
    pub lsp: Vec<String>,
    /// agent image 建置時，Claude Code (含 npm 相依) 只用發佈超過這麼多天的版本 (`npm install --before`)；
    /// 0 為不冷卻
    pub npm_min_age_days: u32,
    /// Claude Code 的使用統計 (送到 Anthropic)：預設關閉 (容器的 `DISABLE_TELEMETRY=1`)。開啟時 `uran agent`
    /// 啟動 session 前移除這個變數 (依 feature gate 開放的功能，例如 Advisor，才能使用)；錯誤回報與自動更新仍關閉
    pub telemetry: bool,
    /// 容器內丟棄未提交變更的 git 指令 (`git reset --hard`、`git clean -fd`)：`deny`、`ask` (預設)、`allow`
    /// (寫進 managed-settings 的 deny 或 ask；headless 的 auto 遇到 ask 等於拒絕)
    pub git_discard: String,
    /// 稽核 (Prospero 的 Tool、Prompt、拒絕的操作) 的來源：`otel` (預設，Claude Code 的 OpenTelemetry) 或 `hook`
    /// (`/opt/uran/hooks/audit` 送出同樣格式的紀錄)。組織的 server-managed settings 以自己的 OTel 變數蓋掉 uran 的時候用 `hook`
    pub audit_source: String,
    /// 誘餌檔 (docs/tasks.md)：執行中的 agent 容器內建立看起來像秘密的檔案並監看，被碰到時停止並鎖住
    /// 整個 Environment。預設開啟
    pub decoys: bool,
    /// 誘餌的位置 ([`DECOY_LOCATIONS`] 的子集合)。讀取時不檢查；不合法時用全部 (偵測多放，fail closed)
    pub decoy_locations: Vec<String>,
    /// Agent 工作時阻止 macOS 閒置休眠 (`commands/keep_awake.rs`)；其他系統沒有作用
    pub prevent_sleep: bool,
    /// 遠端控制的總開關：關閉時所有 Agent 都不能用，各自的 `agents.<名稱>.remote` 保留
    pub remote_control: bool,
    /// 在 WebUI 看、標註與接手 Agent 的瀏覽器 (`commands/browser_view.rs`)。關閉時 Chromium 也不另開 DevTools 連線
    pub browser_view: bool,
    /// 請 Agent 為 repo 寫專案地圖 (`maps/`)，之後先讀它。關閉時共用規則不提 ([`crate::assets::managed_memory`])
    pub project_maps: bool,
    /// 套件快取與 Rust 的中間檔放在 volume (`/cache`)，不經過 macOS 的檔案分享。macOS 預設開啟；
    /// 其他系統的 agent home 本來就在本機磁碟，預設關閉
    pub vm_cache: bool,
}

/// `agent.audit_source` 的值 (第一個為預設)
pub const AUDIT_SOURCES: [&str; 2] = ["otel", "hook"];

/// `agent.image_max_age_days` 的上限 (天)
pub const MAX_IMAGE_AGE_DAYS: u32 = 365;
/// `agent.npm_min_age_days` 的預設與上限 (天)
pub const DEFAULT_NPM_MIN_AGE_DAYS: u32 = 3;
pub const MAX_NPM_MIN_AGE_DAYS: u32 = 365;

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            memory: "8g".into(),
            cpus: "4".into(),
            git_user_name: "Claude Agent".into(),
            git_user_email: "claude-agent@localhost".into(),
            image_max_age_days: 7,
            apt_packages: Vec::new(),
            lsp: Vec::new(),
            npm_min_age_days: DEFAULT_NPM_MIN_AGE_DAYS,
            telemetry: false,
            git_discard: "ask".into(),
            audit_source: AUDIT_SOURCES[0].into(),
            decoys: true,
            decoy_locations: DECOY_LOCATIONS.iter().map(|s| s.to_string()).collect(),
            prevent_sleep: true,
            remote_control: false,
            browser_view: true,
            project_maps: true,
            vm_cache: cfg!(target_os = "macos"),
        }
    }
}

/// `[lobby]`：對話大廳 (`docs/web/lobby.md`)
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct LobbyConfig {
    pub enabled: bool,
    /// 使用者的每則訊息之後，Agent 合計可以 @ 別的 Agent 幾次；0 為不能互相 @
    pub mentions: u32,
}

/// `lobby.mentions` 的預設與上限 (次)
pub const DEFAULT_LOBBY_MENTIONS: u32 = 6;
pub const MAX_LOBBY_MENTIONS: u32 = 20;

impl Default for LobbyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mentions: DEFAULT_LOBBY_MENTIONS,
        }
    }
}

impl LobbyConfig {
    /// Agent 實際能互相 @ 的次數
    pub fn relay(&self) -> u32 {
        if self.enabled { self.mentions } else { 0 }
    }

    fn check(&self) -> Result<()> {
        if self.mentions > MAX_LOBBY_MENTIONS {
            return Err(Error::new(format!(
                "lobby.mentions: expected 0..={MAX_LOBBY_MENTIONS}: {}",
                self.mentions
            )));
        }
        Ok(())
    }
}

/// `[updates]`：每天查 Claude Code (npm registry) 與 uran (GitHub Release) 有沒有新版，只通知
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct UpdatesConfig {
    pub check: bool,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self { check: true }
    }
}

/// `[backup]`：定時備份對話、任務、記憶、設定與 PostgreSQL
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct BackupConfig {
    /// 關閉時不再產生新的；舊的留著，還原前與換主庫前的那一份照做
    pub enabled: bool,
    /// 檔案放在虛擬機的 Agent：每天備份 push 救不回來的部分 (`commands/vm_files.rs`)
    pub agent_files: bool,
}

impl Default for BackupConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            agent_files: true,
        }
    }
}

/// `[cleanup]`：自動清理快取與暫存檔 (`commands/cleanup.rs`)。`*_days` 為多久一次，0 為不清
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct CleanupConfig {
    /// 虛擬機裡的套件快取 (`agent.vm_cache`)
    pub package_cache_days: u32,
    /// 套件快取沒有超過這個大小 (GB) 時不清；0 為一律清
    pub package_cache_min_gb: u32,
    /// 建置 uran 的 image 留下的快取
    pub build_cache_days: u32,
    /// agent 容器的 `/tmp` 中，同樣天數沒有使用的
    pub tmp_days: u32,
    /// 把 Podman machine 清出的空間還給主機 (`fstrim`)
    pub trim_days: u32,
}

/// `cleanup.*_days` 與 `cleanup.package_cache_min_gb` 的上限
pub const MAX_CLEANUP_DAYS: u32 = 365;
pub const MAX_CLEANUP_GB: u32 = 10_000;

impl Default for CleanupConfig {
    fn default() -> Self {
        Self {
            package_cache_days: 30,
            package_cache_min_gb: 10,
            build_cache_days: 30,
            tmp_days: 7,
            trim_days: 7,
        }
    }
}

impl CleanupConfig {
    fn check(&self) -> Result<()> {
        for (key, v) in [
            ("package_cache_days", self.package_cache_days),
            ("build_cache_days", self.build_cache_days),
            ("tmp_days", self.tmp_days),
            ("trim_days", self.trim_days),
        ] {
            if v > MAX_CLEANUP_DAYS {
                return Err(Error::new(format!(
                    "cleanup.{key}: expected 0..={MAX_CLEANUP_DAYS} days (0 disables): {v}"
                )));
            }
        }
        if self.package_cache_min_gb > MAX_CLEANUP_GB {
            return Err(Error::new(format!(
                "cleanup.package_cache_min_gb: expected 0..={MAX_CLEANUP_GB} GB (0 always cleans): {}",
                self.package_cache_min_gb
            )));
        }
        Ok(())
    }
}

/// `[sca]`：checkout、push 與審查套件時檢查相依套件 (cressida)
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct ScaConfig {
    pub enabled: bool,
    /// 把公開套件的名稱與版本送到 `api.deps.dev` 查授權與下載數
    pub lookup: bool,
    /// 發佈不到幾天的版本要提醒 (0 為不提醒)
    pub min_age_days: u32,
    /// 授權的處理：`off`、`warn`、`ask` (push 前要核准)
    pub license_agpl: String,
    pub license_gpl: String,
    /// 沒寫、查不到或不認得的授權
    pub license_unknown: String,
    /// 不對外查詢的套件名稱，可用 `*`
    pub private: Vec<String>,
}

/// `sca.license_*` 可用的值 (由寬到嚴)
pub const LICENSE_MODES: [&str; 3] = ["off", "warn", "ask"];
const MAX_SCA_AGE_DAYS: u32 = 365;

impl Default for ScaConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            lookup: true,
            min_age_days: 7,
            license_agpl: "warn".into(),
            license_gpl: "warn".into(),
            license_unknown: "warn".into(),
            private: Vec::new(),
        }
    }
}

impl ScaConfig {
    /// (設定鍵, 值)
    pub fn licenses(&self) -> [(&'static str, &str); 3] {
        [
            ("sca.license_agpl", &self.license_agpl),
            ("sca.license_gpl", &self.license_gpl),
            ("sca.license_unknown", &self.license_unknown),
        ]
    }

    /// 有任何授權要先核准才能 push
    pub fn asks(&self) -> bool {
        self.licenses().iter().any(|(_, m)| *m == "ask")
    }

    fn check(&self) -> Result<()> {
        for (key, mode) in self.licenses() {
            if !LICENSE_MODES.contains(&mode) {
                return Err(Error::new(format!("{key} must be off, warn or ask")));
            }
        }
        if self.min_age_days > MAX_SCA_AGE_DAYS {
            return Err(Error::new(format!(
                "sca.min_age_days: expected 0..={MAX_SCA_AGE_DAYS} (0 disables the reminder): {}",
                self.min_age_days
            )));
        }
        let valid = |p: &String| {
            (1..=214).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"@/_.-*".contains(&b))
        };
        if self.private.len() > 100 {
            return Err(Error::new("sca.private: at most 100 names"));
        }
        if let Some(p) = self.private.iter().find(|p| !valid(p)) {
            return Err(Error::new(format!(
                "sca.private: expected a package name, with * for any characters: {p:?}"
            )));
        }
        Ok(())
    }
}

/// WebUI 的預設 port (天王星在 1781 年被發現)
pub const DEFAULT_WEB_PORT: u16 = 1781;

/// HTTPS 轉送的預設 port
pub const DEFAULT_DEV_PORT: u16 = 1782;

/// `[web]`：WebUI (titania)。只監聽 `127.0.0.1`、`[::1]`，HTTPS。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct WebConfig {
    pub enabled: bool,
    pub port: u16,
    /// HTTPS 轉送 (`https://<名稱>.localhost:<dev_port>`) 的 port：有 HTTPS 轉送時才監聽，與 WebUI 有沒有啟用無關
    pub dev_port: u16,
    /// 瀏覽器網址的網域 (Host 與 Origin 以它比對；仍只監聽 loopback)。`localhost`、`*.localhost` 由本機 CA 簽發；
    /// 其他名稱需要 `uran web cert` 的自備憑證，並由使用者讓它解析到 `127.0.0.1` (例如 `/etc/hosts`)
    pub hostname: String,
    /// 登入帳號
    pub user: String,
    /// 閒置多久登出 (分鐘)
    pub idle_minutes: u32,
    /// 登入後最多多久要重新登入 (小時)
    pub max_hours: u32,
    /// WebUI 對話每個回合的時限 (分鐘)；等使用者回答權限詢問的時間不計入 (最多不計入同樣的長度)
    pub chat_minutes: u32,
    /// 回合結束後，還沒結束的背景工作閒置多久就停止 (分鐘；0 不停止)
    pub background_minutes: u32,
    /// Agent 在使用者下次開口前，最多可以連續設定幾次稍後喚醒 (整棵 Thread 樹合計)；0 為不能設定
    pub self_wakes: u32,
    /// 每段對話 24 小時內最多因為盯的 MR 有變動而喚醒幾次
    pub watch_wakes_per_day: u32,
    /// 盯的 MR 的 pipeline 結束時，可以因為哪些結果喚醒 (Agent 盯的時候在這個範圍內選)
    pub watch_pipelines: crate::tasks::schedules::Pipelines,
    /// 保存 agent 讀到的圖片 (截圖)，在 WebUI 對話中顯示
    pub chat_images: bool,
    /// 請 Agent 在回覆最後附上幾個建議的回答
    pub suggest_replies: bool,
    /// 使用者可以回覆對話中的某一則
    pub reply: bool,
    /// 請 Agent 標出它在回覆哪一則 (`reply` 關閉時無效)
    pub agent_reply: bool,
    /// Agent 可以給使用者看 Artifact (卡片、對話中的連結)
    pub artifacts: bool,
    /// 使用者可以在 Artifact 上留言、選方案 (`artifacts` 關閉時無效)
    pub artifact_comments: bool,
    /// 請主對話盡量轉傳原文：使用者的話以 `quote` 給 Thread，沒有要補充時不重述 Thread 的回覆
    pub relay_words: bool,
    /// 上一回合有步驟沒標完成時，在下一則訊息附一句請 Agent 更新
    pub step_reminder: bool,
    /// WebUI 頂列的搜尋；只影響畫面
    pub search: bool,
    /// WebUI 新增對話時先選的 Agent：`<agent>`，其他主機的為 `<主機>:<agent>`；空字串為清單的第一個。
    /// 只影響畫面，不檢查是否存在 (Agent 刪除、主機移除後回到第一個)
    pub new_chat_agent: String,
    /// 用哪個 App 開文字檔 ([`uran_web_proto::settings::TEXT_APPS`])
    pub text_app: String,
}

/// `web.chat_minutes` 的預設與範圍 (分鐘)
pub const DEFAULT_CHAT_MINUTES: u32 = 300;
pub const CHAT_MINUTES: std::ops::RangeInclusive<u32> = 1..=1440;
/// `web.background_minutes` 的預設與範圍 (分鐘)
pub const DEFAULT_BACKGROUND_MINUTES: u32 = 10;
pub const BACKGROUND_MINUTES: std::ops::RangeInclusive<u32> = 0..=1440;
/// `web.self_wakes` 的預設與範圍 (次)
pub const DEFAULT_SELF_WAKES: u32 = 20;
pub const SELF_WAKES: std::ops::RangeInclusive<u32> = 0..=1000;
/// `web.watch_wakes_per_day` 的預設與範圍 (次)
pub const DEFAULT_WATCH_WAKES: u32 = 40;
pub const WATCH_WAKES: std::ops::RangeInclusive<u32> = 1..=1000;

/// `web.idle_minutes`、`web.max_hours` 的範圍 (與 titania 共用)
use uran_web_proto::wire::{IDLE_MINUTES as WEB_IDLE_MINUTES, MAX_HOURS as WEB_MAX_HOURS};

impl WebConfig {
    /// Agent 要標出它在回覆哪一則
    pub fn marks_replies(&self) -> bool {
        self.reply && self.agent_reply
    }
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_WEB_PORT,
            dev_port: DEFAULT_DEV_PORT,
            hostname: uran_web_proto::wire::DEFAULT_HOSTNAME.into(),
            user: "uran".into(),
            idle_minutes: 30,
            max_hours: 12,
            chat_minutes: DEFAULT_CHAT_MINUTES,
            background_minutes: DEFAULT_BACKGROUND_MINUTES,
            self_wakes: DEFAULT_SELF_WAKES,
            watch_wakes_per_day: DEFAULT_WATCH_WAKES,
            watch_pipelines: crate::tasks::schedules::Pipelines::All,
            chat_images: true,
            suggest_replies: true,
            reply: true,
            agent_reply: true,
            artifacts: true,
            artifact_comments: true,
            relay_words: true,
            step_reminder: true,
            search: true,
            new_chat_agent: String::new(),
            text_app: "default".into(),
        }
    }
}

impl Config {
    /// HTTPS 轉送的名稱不可與 WebUI 的網域重疊：`web.hostname` 相同，或在它的子網域之下 (瀏覽器會視為同一個網站)。
    fn check_https_forwards(&self) -> Result<()> {
        let names: Vec<(&String, &str)> = self
            .environments
            .iter()
            .flat_map(|(env, e)| e.https_forwards().map(move |(_, host)| (env, host)))
            .collect();
        for (env, host) in &names {
            self.check_https_name(host)
                .map_err(|e| Error::new(format!("environments.{env}.forwards: {}", e.0)))?;
        }
        if names.is_empty() {
            Ok(())
        } else {
            self.check_dev_port()
        }
    }

    /// `web.dev_port` 沒有別的用途。有 HTTPS 轉送時才檢查：升級前就用了這個 port 的設定照常可用
    pub fn check_dev_port(&self) -> Result<()> {
        let p = self.web.dev_port;
        let used = if self.web.port == p {
            "is the WebUI's (web.port)"
        } else if self.db.forward == Some(p) || self.environments.values().any(|e| e.forwards_port(p)) {
            "is already forwarded"
        } else {
            return Ok(());
        };
        Err(Error::new(format!(
            "port {p} {used}, but HTTPS forwards need it; change web.dev_port"
        )))
    }

    /// 名稱能不能用於 HTTPS 轉送 (格式與 WebUI 的網域)；不含是否已被使用
    pub fn check_https_name(&self, name: &str) -> Result<()> {
        uran_web_proto::agents::HttpsName::parse(name)
            .map_err(|e| Error::new(format!("HTTPS name {name:?} {}", e.reason)))?;
        let host = format!("{name}.localhost");
        if self.web.hostname == host || self.web.hostname.ends_with(&format!(".{host}")) {
            return Err(Error::new(format!(
                "{host} is used by the WebUI (web.hostname); pick another name"
            )));
        }
        Ok(())
    }
}

impl WebConfig {
    fn check(&self) -> Result<()> {
        if self.port < 1024 {
            return Err(Error::new(format!("web.port: expected 1024..=65535: {}", self.port)));
        }
        if self.dev_port < 1024 {
            return Err(Error::new(format!(
                "web.dev_port: expected 1024..=65535: {}",
                self.dev_port
            )));
        }
        uran_web_proto::WebHost::parse(&self.hostname)
            .map_err(|e| Error::new(format!("web.hostname: {}", e.reason)))?;
        uran_web_proto::Username::parse(&self.user).map_err(|e| Error::new(format!("web.user: {}", e.reason)))?;
        let agent = self.new_chat_agent.as_str();
        if !agent.is_empty() && !agent.splitn(2, ':').all(crate::agents::valid_name) {
            return Err(Error::new(format!(
                "web.new_chat_agent: expected an agent name, or <host>:<agent> for an agent of another host: {agent:?}"
            )));
        }
        if !uran_web_proto::settings::TEXT_APPS.contains(&self.text_app.as_str()) {
            return Err(Error::new(format!(
                "web.text_app must be one of: {}",
                uran_web_proto::settings::TEXT_APPS.join(", ")
            )));
        }
        for (key, v, range) in [
            ("idle_minutes", self.idle_minutes, WEB_IDLE_MINUTES),
            ("max_hours", self.max_hours, WEB_MAX_HOURS),
            ("chat_minutes", self.chat_minutes, CHAT_MINUTES),
            ("background_minutes", self.background_minutes, BACKGROUND_MINUTES),
            ("self_wakes", self.self_wakes, SELF_WAKES),
            ("watch_wakes_per_day", self.watch_wakes_per_day, WATCH_WAKES),
        ] {
            if !range.contains(&v) {
                return Err(Error::new(format!(
                    "web.{key}: expected {}..={}: {v}",
                    range.start(),
                    range.end()
                )));
            }
        }
        Ok(())
    }
}

/// `agent.apt_packages` 的上限 (個數、名稱長度)
pub const MAX_APT_PACKAGES: usize = 32;
pub const MAX_APT_NAME: usize = 64;

/// Debian 套件名稱 (`[a-z0-9][a-z0-9+.-]+`，2..=64 字元，不以 `-` 結尾)。不接受版本 (`=`)、架構 (`:`)、
/// 選項 (`-` 開頭)、`-` 結尾 (apt-get 視為移除)、路徑或 shell 字元：名稱會成為 `apt-get install --` 的參數
pub fn valid_apt_package(s: &str) -> bool {
    (2..=MAX_APT_NAME).contains(&s.len())
        && matches!(s.as_bytes()[0], b'a'..=b'z' | b'0'..=b'9')
        && !s.ends_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'+' | b'.' | b'-'))
}

/// 套件清單：每個名稱合法、不重複、最多 32 個 (Containerfile 的 check-apt-packages.sh 再檢查一次)。
pub fn check_apt_packages(list: &[String]) -> Result<()> {
    if list.len() > MAX_APT_PACKAGES {
        return Err(Error::new(format!(
            "agent.apt_packages: at most {MAX_APT_PACKAGES} packages"
        )));
    }
    for (i, p) in list.iter().enumerate() {
        if !valid_apt_package(p) {
            return Err(Error::new(format!(
                "agent.apt_packages: invalid package name {p:?} (lowercase Debian package names only; no versions, architectures or options)"
            )));
        }
        if list[..i].contains(p) {
            return Err(Error::new(format!("agent.apt_packages: duplicate package {p:?}")));
        }
    }
    Ok(())
}

/// `agent.decoy_locations` 可用的位置：`system` (`/opt`、`/srv`、`/var/backups`)、`home` (agent home，所有
/// Environment 共用)、`root` (`/root`，只有提權後讀得到)
pub const DECOY_LOCATIONS: [&str; 3] = ["system", "home", "root"];

/// 誘餌位置清單：每個都是 [`DECOY_LOCATIONS`] 之一、不重複。
pub fn check_decoy_locations(list: &[String]) -> Result<()> {
    for (i, l) in list.iter().enumerate() {
        if !DECOY_LOCATIONS.contains(&l.as_str()) {
            return Err(Error::new(format!(
                "agent.decoy_locations: unknown location {l:?} (expected {})",
                DECOY_LOCATIONS.join(", ")
            )));
        }
        if list[..i].contains(l) {
            return Err(Error::new(format!("agent.decoy_locations: duplicate location {l:?}")));
        }
    }
    Ok(())
}

/// `agent.lsp` 可用的語言 (順序即 build arg 與 session 參數的順序)
pub const LSP_LANGUAGES: [&str; 3] = ["typescript", "python", "csharp"];
/// 會執行 repo 程式的 LSP 語言 (載入專案時跑 MSBuild)：加入時需 `--yes`，Auto 處理 untrusted 任務時不載入
pub const LSP_RUNS_REPO_CODE: &str = "csharp";

/// LSP 語言清單：每個都是 [`LSP_LANGUAGES`] 之一 (位元組完全相等)、不重複 (Containerfile 的 check-lsp.sh 再檢查一次)。
pub fn check_lsp(list: &[String]) -> Result<()> {
    for (i, l) in list.iter().enumerate() {
        if !LSP_LANGUAGES.contains(&l.as_str()) {
            return Err(Error::new(format!(
                "agent.lsp: unknown language {l:?} (expected {})",
                LSP_LANGUAGES.join(", ")
            )));
        }
        if list[..i].contains(l) {
            return Err(Error::new(format!("agent.lsp: duplicate language {l:?}")));
        }
    }
    Ok(())
}

impl AgentConfig {
    /// 要放誘餌的位置 (依 [`DECOY_LOCATIONS`] 的順序)；`decoys = false` 時為空；清單不合法時為全部 (fail closed)
    pub fn decoy_location_list(&self) -> Vec<&'static str> {
        if !self.decoys {
            return Vec::new();
        }
        let ok = check_decoy_locations(&self.decoy_locations).is_ok();
        DECOY_LOCATIONS
            .into_iter()
            .filter(|l| !ok || self.decoy_locations.iter().any(|x| x == l))
            .collect()
    }

    /// agent image 的 build arg `URAN_LSP` (依 [`LSP_LANGUAGES`] 的順序，以單一空白分隔)；清單不合法時失敗 (fail closed)。
    pub fn lsp_arg(&self) -> Result<String> {
        check_lsp(&self.lsp).map_err(|e| {
            Error::new(format!(
                "{} in settings.toml; fix it with `uran config set agent.lsp \"<languages>\"` (add --yes for csharp) or `uran config unset agent.lsp`",
                e.0
            ))
        })?;
        Ok(self.lsp_languages(true).join(" "))
    }

    /// session 要載入的 LSP 語言 (依 [`LSP_LANGUAGES`] 的順序)；`repo_code = false` 時不含會執行 repo 程式的語言。
    /// 清單不合法時為空 (fail closed：建置前已拒絕)。
    pub fn lsp_languages(&self, repo_code: bool) -> Vec<&'static str> {
        if check_lsp(&self.lsp).is_err() {
            return Vec::new();
        }
        LSP_LANGUAGES
            .into_iter()
            .filter(|l| self.lsp.iter().any(|x| x == l))
            .filter(|l| repo_code || *l != LSP_RUNS_REPO_CODE)
            .collect()
    }

    /// agent image 的 build arg `URAN_APT_PACKAGES` (以單一空白分隔)；清單不合法時失敗 (fail closed)。
    pub fn apt_packages_arg(&self) -> Result<String> {
        check_apt_packages(&self.apt_packages).map_err(|e| {
            Error::new(format!(
                "{} in settings.toml; fix it with `uran config set agent.apt_packages \"<names>\" --yes` or `uran config unset agent.apt_packages`",
                e.0
            ))
        })?;
        Ok(self.apt_packages.join(" "))
    }
}

/// 只有開關的功能 (`[flows]`、`[schedules]`)
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct FeatureConfig {
    pub enabled: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DbConfig {
    #[serde(default)]
    pub enabled: bool,
    /// 永久轉送到主機 `127.0.0.1` 的 port (WebUI 設定；預設無 = 不轉送)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward: Option<u16>,
    /// Agent 可以建立自己的 database。所有 Agent 共用一個帳號，所以也能刪除彼此的
    #[serde(default)]
    pub create_databases: bool,
}

/// GitLab connector 的設定 (`uran config set gitlab.*`)。啟用時才檢查是否完整。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct GitlabConfig {
    pub enabled: bool,
    /// `https://host[:port]`
    pub url: String,
    /// 觸發者：他們的 @bot、label、指定 reviewer、指派會建任務，@bot 的留言是對 agent 說的話 (指示)。
    /// 預設空 (沒有人能觸發)；觸發者寫的內容也視為可信
    pub trigger_users: Vec<String>,
    /// 信任的使用者：寫的內容可信 (建立者信任、`CONTEXT.md`)，但只當參考，不是指示；不能觸發
    pub trusted_users: Vec<String>,
    pub bot_username: String,
    /// bot 可以 push 的分支前綴
    pub branch_prefix: String,
    /// 另外可以 push 的分支前綴 (規則同 `branch_prefix`，最多 [`MAX_BRANCH_PREFIXES`] 個)
    pub extra_branch_prefixes: Vec<String>,
    /// 輪詢間隔 (秒)
    pub poll_interval: u64,
    /// 沒有登記的 repo 使用、最後一次 fetch 超過這麼多天的 mirror，daemon 自動刪除；0 為不自動刪除
    pub mirror_retention_days: u32,
    /// `internal` (預設) 或 `public`
    pub comment_visibility: String,
    /// agent 的留言與回覆、送出審查的總結、MR 描述的前綴與後綴 (一行，[`MAX_COMMENT_AFFIX`] 個字元內；
    /// `{agent}` 換成 Agent 名稱)。在清洗之後才加上，所以以 [`valid_comment_affix`] 檢查 (不可有 mention、`&`、
    /// 圖片與排版以外的 HTML，例：`<sub>…</sub>` 可以)
    pub comment_prefix: String,
    pub comment_suffix: String,
    /// 第一次啟用的時間 (RFC 3339)：之前建立的 To-Do 不處理
    #[serde(skip_serializing_if = "String::is_empty")]
    pub since: String,
    /// bot 管的專案 (id 或 `group/project`)
    pub projects: Vec<ProjectRef>,
    /// bot 管的群組 (含子群組)
    pub groups: Vec<String>,
    /// 排除的專案與群組：優先於 `projects`、`groups`，所有能力 (輪詢、checkout、clone、push、read_mr 等) 都適用
    pub exclude: ExcludeConfig,
    /// 各項能力的開關
    pub allow: AllowConfig,
    pub mr: MrConfig,
    pub issue: IssueConfig,
    /// repo 內的 Claude 設定：保留哪些層 (其餘以 sparse-checkout 排除)
    pub repo_claude: RepoClaudeConfig,
    /// Agent 讀得到的內容 (job log)
    pub read: ReadConfig,
    /// 以 `agent::*` label 在 GitLab 上顯示處理狀態
    pub state_labels: bool,
    /// 需要使用者核准的操作 (`ask` 或 `auto`)
    pub approval: ApprovalConfig,
    /// force push (不是 fast-forward 的 push)：`deny`、`ask` (預設，每次經 uran 核准)、`allow`。
    /// agent 容器內的 `git push --force` 也依這個值 (managed 的 deny、ask 或不限制)
    pub force_push: String,
    /// 可以 force push 的分支 pattern (`*` 萬用字元)；空清單為 `<branch_prefix>*` (只有 bot 的分支)
    pub force_push_branches: Vec<String>,
    /// `read_mr` 讀範圍外 (bot 看得到) 的 MR：`ask` (預設，每個 MR 每個任務核准一次) 或 `deny`
    pub read_mr_out_of_scope: String,
    /// `comment_on`：agent 對範圍內任一 MR、Issue 留言 (不需要 claim 任務)：`deny`、`ask` (預設，每則經 uran 核准)、`allow`
    pub comment_any: String,
    /// `label_on`：agent 加或移除範圍內任一 MR、Issue 的 label (不需要 claim 任務)：`deny`、`ask` (預設，每次經 uran 核准)、`allow`
    pub label_any: String,
    /// push 到已存在、不是 bot 前綴的分支 (別人開的 MR 的來源分支、別人的分支)：`deny`、`ask` (預設，每次經 uran 核准)、`allow`
    pub push_foreign: String,
    /// 代 agent 發出的留言的清洗規則 (關閉是放寬)；quick action 與秘密一律處理
    pub comment_filters: CommentFiltersConfig,
    /// push 的秘密掃描找到 key 形狀 (`glpat-`、`PRIVATE KEY` 等)：`block` (預設，擋下) 或 `notify` (照常 push，
    /// 通知管理者並寫稽核)。已設定的秘密由 `push_secrets` 決定
    pub push_key_shapes: String,
    /// push 的內容含 uran 已設定的秘密：`block` (擋下)、`ask` (預設；不推，你看過位置後可以核准這一次)、
    /// `notify` (照常 push，通知管理者並寫稽核)
    pub push_secrets: String,
    /// checkout MR 與 push 時以 `uran-sinks` 掃描新增與修改的行，結果給 agent 與核准頁看；只通知，不擋
    pub static_scan: bool,
    /// push 是否改到 CI 以 merge base 比對的專案 (id、`group/project`，或 `*` 全部)：只看 agent 自己的修改。
    /// 其他專案與預設分支最新的 commit 比對
    pub push_ci_merge_base: Vec<ProjectRef>,
    /// push 的秘密與 LFS 掃描略過 merge 進來、已在 GitLab 上的內容的專案 (同上)。其他專案全部掃
    pub push_merge_own_only: Vec<ProjectRef>,
    /// 這份設定由 `[github]` 轉成 ([`crate::github::GithubConfig::view`])：只含 GitHub 的專案。`[gitlab]` 為 `None`
    #[serde(skip)]
    pub github: Option<crate::github::App>,
}

/// `[gitlab.exclude]`：排除的專案 (id 或 `group/project`) 與群組 (含子群組)。core 與 oberon 都檢查
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct ExcludeConfig {
    pub projects: Vec<ProjectRef>,
    pub groups: Vec<String>,
}

/// `path` 在群組 `g` (含子群組) 底下 (不分大小寫)
fn under_group(path: &str, g: &str) -> bool {
    path.len() > g.len()
        && path.is_char_boundary(g.len())
        && path[..g.len()].eq_ignore_ascii_case(g)
        && path.as_bytes()[g.len()] == b'/'
}

/// `[gitlab.allow]`：各項能力的開關 (core 先檢查，oberon 再檢查一次)。開啟需 `--yes`。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct AllowConfig {
    /// 處理 MR 任務 (審查)
    pub review_mr: bool,
    /// 處理 Issue 任務
    pub process_issue: bool,
    /// 留言 (含回覆、要求修改)
    pub comment: bool,
    /// Issue 的 label 增減、close／reopen
    pub issue_update: bool,
    /// clone 範圍內的專案
    pub clone: bool,
    /// push 到 `branch_prefix` 開頭的分支
    pub push: bool,
    /// 開 MR (需要 `push`)
    pub create_mr: bool,
    /// approve／unapprove MR (每次仍需 `uran approval approve`)
    pub approve: bool,
    /// 設定或移除 MR 的 reviewer (只限信任名單內的人與 bot 自己)
    pub mr_update: bool,
    /// 接手不是指定給自己的任務 (`claim_task`)
    pub claim: bool,
    /// 重跑 MR 的 pipeline、為 MR 觸發新的 pipeline (`run_pipeline`)
    pub pipeline: bool,
    /// 合併範圍內的 MR (`merge_mr`)
    pub merge: bool,
}

impl Default for AllowConfig {
    fn default() -> Self {
        Self {
            review_mr: true,
            process_issue: true,
            comment: true,
            issue_update: true,
            clone: true,
            push: true,
            create_mr: true,
            approve: true,
            mr_update: true,
            claim: true,
            pipeline: true,
            merge: true,
        }
    }
}

impl AllowConfig {
    /// (名稱, 值)：設定鍵 `gitlab.allow.<名稱>`
    pub fn entries(&self) -> [(&'static str, bool); 12] {
        [
            ("review_mr", self.review_mr),
            ("process_issue", self.process_issue),
            ("comment", self.comment),
            ("issue_update", self.issue_update),
            ("clone", self.clone),
            ("push", self.push),
            ("create_mr", self.create_mr),
            ("approve", self.approve),
            ("mr_update", self.mr_update),
            ("claim", self.claim),
            ("pipeline", self.pipeline),
            ("merge", self.merge),
        ]
    }
}

/// `gitlab.mirror_retention_days` 的預設與上限 (天)
pub const DEFAULT_MIRROR_RETENTION_DAYS: u32 = 30;
pub const MAX_MIRROR_RETENTION_DAYS: u32 = 3650;

/// `[gitlab.comment_filters]`：留言的清洗規則 (預設都開)。quick action (`/merge` 等) 與秘密不受這裡影響
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct CommentFiltersConfig {
    /// 跳脫跨專案引用 (`proj#1`、`group/proj!1`)：避免在其他專案留下系統紀錄
    pub refs: bool,
    /// GitLab 網址去連結化 (`gitlab[.]example[.]com`)
    pub links: bool,
    /// @mention：`trusted` (預設，只有信任名單，最多 3 個)、`users` (任何名稱，`@all`、`@here` 與子群組除外，最多 3 個)、
    /// `any` (不限)
    pub mentions: String,
    /// 圖片與影音嵌入、HTML、由伺服器渲染的區塊 (PlantUML、Kroki 等)：會向外部發出請求
    pub embeds: bool,
}

impl Default for CommentFiltersConfig {
    fn default() -> Self {
        Self {
            refs: true,
            links: true,
            mentions: "trusted".into(),
            embeds: true,
        }
    }
}

/// `comment_filters.mentions` 由嚴到寬
pub const MENTION_MODES: [&str; 3] = ["trusted", "users", "any"];

/// repo 內 Claude 設定的四層
pub const REPO_CLAUDE_LAYERS: [&str; 4] = ["claude_md", "claude_rules", "claude_dir", "mcp"];

/// `[gitlab.repo_claude]`：clone 下來的 repo 保留哪些 Claude 設定 (`claude_md`：`CLAUDE.md`；`claude_rules`：
/// `.claude/rules/`；`claude_dir`：整個 `.claude/` (skills、commands、agents、rules、settings 與 hooks)；`mcp`：
/// `.mcp.json`)。其餘以 sparse-checkout 排除，不進工作目錄。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct RepoClaudeConfig {
    pub keep: Vec<String>,
}

impl Default for RepoClaudeConfig {
    fn default() -> Self {
        Self {
            keep: vec!["claude_md".into(), "claude_rules".into()],
        }
    }
}

impl RepoClaudeConfig {
    pub fn check(&self) -> Result<()> {
        let keep = &self.keep;
        if !keep.iter().all(|l| REPO_CLAUDE_LAYERS.contains(&l.as_str()))
            || keep.iter().enumerate().any(|(i, l)| keep[..i].contains(l))
        {
            return Err(Error::new(
                "repo_claude.keep must list claude_md, claude_rules, claude_dir or mcp (each once)",
            ));
        }
        Ok(())
    }
}

/// `read.job_logs` 由嚴到寬
pub const JOB_LOG_MODES: [&str; 3] = ["off", "failed", "all"];

/// `read.images` 由嚴到寬
pub const IMAGE_MODES: [&str; 3] = ["off", "trusted", "all"];

/// `read.exclude_jobs` 每一項的上限 (字元；GitLab 的 job 名稱最多 255)
const MAX_JOB_PATTERN: usize = 255;

/// `[gitlab.read]`：Agent 讀得到的內容。core 每次呼叫時帶給 oberon，存檔後立即生效。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct ReadConfig {
    /// MR pipeline 的 job log：`off` (不給讀)、`failed` (只有失敗的 job)、`all`
    pub job_logs: String,
    /// 不給讀 log 的 job 名稱或 stage (`*` 是任意字元，不分大小寫)
    pub exclude_jobs: Vec<String>,
    /// MR、Issue 描述與留言中的圖片：`off` (不給讀)、`trusted` (信任的使用者貼的)、`all`
    pub images: String,
}

impl Default for ReadConfig {
    fn default() -> Self {
        Self {
            job_logs: "all".into(),
            exclude_jobs: Vec::new(),
            images: "trusted".into(),
        }
    }
}

impl ReadConfig {
    pub fn check(&self) -> Result<()> {
        if !JOB_LOG_MODES.contains(&self.job_logs.as_str()) {
            return Err(Error::new("read.job_logs must be off, failed or all"));
        }
        if !IMAGE_MODES.contains(&self.images.as_str()) {
            return Err(Error::new("read.images must be off, trusted or all"));
        }
        let ok = |p: &String| {
            (1..=MAX_JOB_PATTERN).contains(&p.chars().count())
                && p.trim() == p
                && !p.chars().any(|c| c.is_control() || crate::sanitize::is_unsafe(c))
        };
        if self.exclude_jobs.len() > MAX_GITLAB_LIST || !self.exclude_jobs.iter().all(ok) {
            return Err(Error::new(
                "read.exclude_jobs must be at most 100 job or stage names (1..=255 characters, * is a wildcard)",
            ));
        }
        Ok(())
    }
}

/// `[gitlab.mr]`：MR 自己的設定。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct MrConfig {
    /// 觸發 label：範圍內開啟中、帶有這個 label 的 MR 成為任務；空字串為不用
    pub label: String,
    /// 建立者不在 `trusted_users` 也處理 (任務標為 untrusted)
    pub allow_untrusted_creators: bool,
    /// 變更的檔案數上限 (1..=1000；GitLab 超過 1000 只回 `1000+`)
    pub max_changed_files: u32,
    /// 超過上限時：`skip` (略過)、`ask` (`uran approval` 確認)、`review` (照常審查)
    pub large_mr: String,
    /// `request_related_mrs` 一次最多的 MR 數 (1..=20)
    pub max_related: u32,
    /// MR 專用的觸發者：有設定時取代 `gitlab.trigger_users`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trigger_users: Option<Vec<String>>,
    /// MR 專用的信任的使用者：有設定時取代 `gitlab.trusted_users` (建立者、`CONTEXT.md` 用它)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trusted_users: Option<Vec<String>>,
    /// 開啟的 To-Do 觸發：[`MR_TRIGGERS`] 的子集合 (label 觸發另以 `label` 開關)
    pub triggers: Vec<String>,
    /// agent 對 MR 的留言 (`comment`、`comment_on`、`review` 的 `request_changes`) 改為 bot 的 draft note
    /// (未發佈，使用者在 WebUI 送出或刪除)
    pub comment_draft: bool,
    /// `review` 的 `reviewed` 沒有可送的說明時，留下固定的「審查完成」；關閉時只設定 reviewer 狀態
    pub reviewed_note: bool,
    /// agent 的留言：`ask` 先存在 uran，使用者在 WebUI 審核後才送出 (`docs/web/reviews.md`)；`allow` 依留言的權限
    /// 直接送出；`deny` 不能留言
    pub comments: String,
}

/// MR 的 To-Do 觸發：`reviewer` (指定 bot 為 reviewer)、`mention` (@bot)
pub const MR_TRIGGERS: [&str; 2] = ["reviewer", "mention"];
/// Issue 的 To-Do 觸發：`assignee` (指派給 bot)、`mention` (@bot)
pub const ISSUE_TRIGGERS: [&str; 2] = ["assignee", "mention"];

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// 觸發清單：每個都是 `allowed` 之一、不重複
pub fn check_triggers(kind: &str, list: &[String], allowed: &[&str]) -> Result<()> {
    for (i, t) in list.iter().enumerate() {
        if !allowed.contains(&t.as_str()) || list[..i].contains(t) {
            return Err(Error::new(format!(
                "gitlab.{kind}.triggers: {t:?} is not one of {} (or is repeated)",
                allowed.join(", ")
            )));
        }
    }
    Ok(())
}

impl Default for MrConfig {
    fn default() -> Self {
        Self {
            label: "ai-review".into(),
            allow_untrusted_creators: false,
            max_changed_files: 200,
            large_mr: "ask".into(),
            max_related: 5,
            trigger_users: None,
            trusted_users: None,
            triggers: strings(&MR_TRIGGERS),
            comment_draft: false,
            reviewed_note: true,
            comments: "ask".into(),
        }
    }
}

impl MrConfig {
    /// MR 變更的檔案數超過上限 (GitLab 的 `changes_count`：`"1000+"` 或讀不懂時視為超過，fail closed；
    /// 沒有值 (GitLab 尚未計算) 時不算)。
    pub fn too_large(&self, changes: Option<&str>) -> bool {
        match changes {
            None => false,
            Some(c) => c.parse::<u32>().map_or(true, |n| n > self.max_changed_files),
        }
    }
}

/// `[gitlab.issue]`：Issue 自己的設定。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct IssueConfig {
    /// 觸發 label：範圍內開啟中、帶有這個 label 的 Issue 成為任務；空字串為不用
    pub label: String,
    pub allow_untrusted_creators: bool,
    /// Issue 專用的觸發者：有設定時取代 `gitlab.trigger_users`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trigger_users: Option<Vec<String>>,
    /// Issue 專用的信任的使用者：有設定時取代 `gitlab.trusted_users`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trusted_users: Option<Vec<String>>,
    /// 開啟的 To-Do 觸發：[`ISSUE_TRIGGERS`] 的子集合
    pub triggers: Vec<String>,
    /// 同 [`MrConfig::comments`]
    pub comments: String,
}

impl Default for IssueConfig {
    fn default() -> Self {
        Self {
            label: "ai-task".into(),
            allow_untrusted_creators: false,
            trigger_users: None,
            trusted_users: None,
            triggers: strings(&ISSUE_TRIGGERS),
            comments: "ask".into(),
        }
    }
}

/// `[gitlab.approval]`：操作是否每次經使用者核准。`ask` 以 `uran approval` 核准；`auto` 不經核准 (仍寫進稽核)。
/// 與 `gitlab.allow.<名稱>` 合起來是 WebUI「設定 → 權限」的三態：關閉為拒絕、`ask` 為詢問、`auto` 為允許
/// ([`GitlabConfig::permission`])
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct ApprovalConfig {
    /// push 改到 CI 設定
    pub push_ci: String,
    /// bot approve／unapprove MR (另需 `allow.approve`)
    pub approve: String,
    /// clone 範圍內的專案
    pub clone: String,
    /// push (CI 設定、別人的 MR、force push 另有關卡)
    pub push: String,
    /// 開 MR
    pub create_mr: String,
    /// 任務內的留言 (含行內、回覆、`review` 的要求修改與 Reviewed、解決 thread)
    pub comment: String,
    /// Issue 的 label、關閉與重新開啟
    pub issue_update: String,
    /// 設定 MR 的 reviewer
    pub mr_update: String,
    /// 接手不是指定給自己的任務
    pub claim: String,
    /// 重跑或觸發 MR 的 pipeline
    pub pipeline: String,
    /// 合併 MR
    pub merge: String,
}

impl Default for ApprovalConfig {
    fn default() -> Self {
        Self {
            push_ci: "ask".into(),
            approve: "ask".into(),
            clone: "auto".into(),
            push: "auto".into(),
            create_mr: "auto".into(),
            comment: "auto".into(),
            issue_update: "auto".into(),
            mr_update: "ask".into(),
            claim: "auto".into(),
            pipeline: "ask".into(),
            merge: "ask".into(),
        }
    }
}

impl ApprovalConfig {
    /// (名稱, 值)：設定鍵 `gitlab.approval.<名稱>`
    pub fn entries(&self) -> [(&'static str, &str); 11] {
        [
            ("push_ci", &self.push_ci),
            ("approve", &self.approve),
            ("clone", &self.clone),
            ("push", &self.push),
            ("create_mr", &self.create_mr),
            ("comment", &self.comment),
            ("issue_update", &self.issue_update),
            ("mr_update", &self.mr_update),
            ("claim", &self.claim),
            ("pipeline", &self.pipeline),
            ("merge", &self.merge),
        ]
    }

    fn entries_mut(&mut self) -> [&mut String; 11] {
        [
            &mut self.push_ci,
            &mut self.approve,
            &mut self.clone,
            &mut self.push,
            &mut self.create_mr,
            &mut self.comment,
            &mut self.issue_update,
            &mut self.mr_update,
            &mut self.claim,
            &mut self.pipeline,
            &mut self.merge,
        ]
    }
}

/// 操作的權限 (WebUI「設定 → 權限」的三態)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    /// 直接執行
    Allow,
    /// 每次經使用者核准
    Ask,
    /// 拒絕
    Deny,
}

/// 專案：數字 id 或路徑
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum ProjectRef {
    Id(u64),
    Path(String),
}

impl Default for GitlabConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            url: String::new(),
            trigger_users: Vec::new(),
            trusted_users: Vec::new(),
            bot_username: String::new(),
            branch_prefix: "uran/".into(),
            extra_branch_prefixes: Vec::new(),
            poll_interval: 60,
            mirror_retention_days: DEFAULT_MIRROR_RETENTION_DAYS,
            comment_visibility: "internal".into(),
            comment_prefix: String::new(),
            comment_suffix: String::new(),
            since: String::new(),
            projects: Vec::new(),
            groups: Vec::new(),
            exclude: ExcludeConfig::default(),
            allow: AllowConfig::default(),
            mr: MrConfig::default(),
            issue: IssueConfig::default(),
            repo_claude: RepoClaudeConfig::default(),
            read: ReadConfig::default(),
            state_labels: true,
            approval: ApprovalConfig::default(),
            force_push: "ask".into(),
            force_push_branches: Vec::new(),
            read_mr_out_of_scope: "ask".into(),
            comment_any: "ask".into(),
            label_any: "ask".into(),
            push_foreign: "ask".into(),
            push_key_shapes: "block".into(),
            push_secrets: "ask".into(),
            static_scan: true,
            push_ci_merge_base: Vec::new(),
            push_merge_own_only: Vec::new(),
            comment_filters: CommentFiltersConfig::default(),
            github: None,
        }
    }
}

/// `deny`、`ask`、`allow`
pub fn valid_policy(s: &str) -> bool {
    matches!(s, "deny" | "ask" | "allow")
}

/// 分支 pattern：把 `*` 換成字母後是合法的分支名稱 (與 oberon 相同的規則)
pub fn valid_branch_pattern(s: &str) -> bool {
    (1..=255).contains(&s.len()) && crate::commands::daemon::valid_branch(&s.replace('*', "x"))
}

impl GitlabConfig {
    /// 在清洗後的內容前後加上 `comment_prefix`、`comment_suffix` (`{agent}` 換成 Agent 名稱，空行分隔)。
    /// 沒有設定後綴時用 `fallback` (空字串為不加)
    pub fn decorate_comment(&self, agent: &str, body: &str, fallback: &str) -> String {
        let fill = |s: &str| s.replace("{agent}", agent);
        let mut out = String::new();
        if !self.comment_prefix.trim().is_empty() {
            out.push_str(&fill(&self.comment_prefix));
            out.push_str("\n\n");
        }
        out.push_str(body);
        let suffix = if self.comment_suffix.trim().is_empty() {
            fallback.to_string()
        } else {
            fill(&self.comment_suffix)
        };
        if !suffix.is_empty() {
            out.truncate(out.trim_end().len());
            out.push_str("\n\n");
            out.push_str(&suffix);
        }
        out
    }

    /// bot 可以 push 的所有分支前綴 (`branch_prefix` 在前)
    pub fn branch_prefixes(&self) -> Vec<String> {
        std::iter::once(self.branch_prefix.clone())
            .chain(self.extra_branch_prefixes.iter().cloned())
            .collect()
    }

    /// 交給 oberon 的 force push 分支：`deny` 時為空 (一律不可)，沒設定時為每個分支前綴加 `*`
    pub fn force_push_patterns(&self) -> Vec<String> {
        match self.force_push.as_str() {
            "deny" => Vec::new(),
            _ if self.force_push_branches.is_empty() => {
                self.branch_prefixes().iter().map(|p| format!("{p}*")).collect()
            }
            _ => self.force_push_branches.clone(),
        }
    }
}

/// `agent.memory` 的下限 (512m)：`0` 在容器引擎代表不限制，太小的值要等容器啟動才失敗。
pub const MIN_AGENT_MEMORY: u64 = 512 << 20;

/// 「數字＋單位 (k、m、g，必填)」換算成 bytes；格式不合或溢位時為 `None`。
fn size_bytes(v: &str) -> Option<u64> {
    let (digits, shift) = match v.as_bytes().last()? {
        b'k' => (&v[..v.len() - 1], 10),
        b'm' => (&v[..v.len() - 1], 20),
        b'g' => (&v[..v.len() - 1], 30),
        _ => return None,
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u64>().ok()?.checked_mul(1 << shift)
}

/// `extra_branch_prefixes` 的上限 (與 oberon 相同)
pub const MAX_BRANCH_PREFIXES: usize = 10;

/// `gitlab.comment_prefix`、`comment_suffix` 的上限 (字元；同 WebUI 設定頁的文字欄位)
pub const MAX_COMMENT_AFFIX: usize = 255;

/// 前綴與後綴可用的 HTML 標籤 (只有排版，不帶屬性)；其他標籤 (`<img>`、`<a>`、`<video>` 等) 一律拒絕
const AFFIX_TAGS: &[&str] = &["sub", "sup", "b", "i", "em", "strong", "small", "br"];

/// 留言的前綴或後綴：空字串，或一行 (無控制字元與隱藏字元)、最多 [`MAX_COMMENT_AFFIX`] 個字元，
/// 與 agent 留言相同的清洗規則以檢查代替 (加在清洗之後、每則留言都有，不合規則時拒絕而非改寫)：
/// - 開頭 (略過空白) 不是 `/`：GitLab 會把行首的 `/` 當成 quick action (例：`/merge`) 執行
/// - 沒有 @mention (`@all`、`@group` 等；前一個字元是英數的 `a@b` 不是 mention)
/// - 沒有圖片與影音嵌入 (`![`)，HTML 只限 [`AFFIX_TAGS`] 的無屬性標籤
///
/// `{agent}` 以英數代入後再檢查 (`@{agent}` 會變成 mention)
pub fn valid_comment_affix(s: &str) -> bool {
    if s.chars().count() > MAX_COMMENT_AFFIX
        || s.chars().any(|c| c.is_control() || crate::sanitize::is_unsafe(c))
        || s.trim_start().starts_with('/')
    {
        return false;
    }
    // `{agent}` 以非 word 字元代入：Agent 名稱可以 `-` 結尾，`{agent}@x` 實際可能成為 mention。
    // 字邊界與 GitLab 相同只看 ASCII (`字@all` 是 mention)；`&` 一律拒絕 (`&#64;all` 解碼後是 mention)
    let filled: Vec<char> = s.replace("{agent}", "-").chars().collect();
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut i = 0;
    while i < filled.len() {
        match filled[i] {
            '&' => return false,
            '@' if !i.checked_sub(1).is_some_and(|p| word(filled[p])) => return false,
            '!' if filled.get(i + 1) == Some(&'[') => return false,
            '<' => {
                let Some(len) = filled[i..].iter().position(|c| *c == '>') else {
                    return false;
                };
                let tag: String = filled[i + 1..i + len].iter().collect();
                let name = tag.strip_prefix('/').unwrap_or(&tag);
                let name = name.strip_suffix('/').unwrap_or(name);
                if !AFFIX_TAGS.contains(&name) {
                    return false;
                }
                i += len;
            }
            _ => {}
        }
        i += 1;
    }
    true
}

/// 白名單上限 (與 oberon 相同)
pub const MAX_GITLAB_LIST: usize = 100;

/// GitLab username：英數與 `._-`。
pub fn valid_gitlab_username(s: &str) -> bool {
    (1..=255).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// GitLab 的 namespace 路徑 (與 oberon 相同的規則)：專案至少 2 段、群組至少 1 段。
pub fn valid_gitlab_path(s: &str, min_segments: usize) -> bool {
    let parts: Vec<&str> = s.split('/').collect();
    (1..=255).contains(&s.len())
        && parts.len() >= min_segments
        && parts.iter().all(|p| {
            // `.github` 可以；只有 `.` 的 (`.`、`..`) 與 `.git` (GitLab 也不接受 `.git` 結尾的名稱) 不行
            p.bytes().any(|b| b != b'.')
                && !p.starts_with('-')
                && !(p.starts_with('.') && p.to_ascii_lowercase().ends_with(".git"))
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
}

/// 專案路徑對應的本機資料夾 (與 oberon 相同的規則)：`.` 開頭的區段前面加 `-` (`g/.claude` → `g/-.claude`)，
/// workspace 內不會因此出現 `.git`、`.claude` 等有特殊意義的名稱。GitLab 的名稱不以 `-` 開頭，不會與其他專案撞名
pub fn local_project_path(path: &str) -> String {
    path.split('/')
        .map(|p| {
            if p.starts_with('.') {
                format!("-{p}")
            } else {
                p.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// 分支前綴 (與 oberon 相同)：`[a-z0-9._-/]`，以 `/` 或 `-` 結尾，1..=64 字元，不含 `..`、`//`、`/.`、`/-`。
pub fn valid_branch_prefix(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.ends_with(['/', '-'])
        && !s.starts_with(['-', '/', '.'])
        && !s.contains("..")
        && !s.contains("//")
        && !s.contains("/.")
        && !s.contains("/-")
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-' | b'/'))
}

/// `https://host[:port]` 的 host；不含路徑、帳密、query，host 為小寫 (與 oberon 相同的規則)。
pub fn gitlab_host(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    if rest.is_empty() || rest.len() > 255 {
        return None;
    }
    let (host, port) = match rest.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (rest, None),
    };
    let host_ok = host.contains('.')
        && host
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
        && !host.starts_with(['.', '-'])
        && !host.ends_with(['.', '-'])
        && !host.contains("..");
    let port_ok = port.is_none_or(|p| {
        (1..=5).contains(&p.len()) && p.parse::<u16>().is_ok_and(|n| n > 0) && p.bytes().all(|b| b.is_ascii_digit())
    });
    (host_ok && port_ok).then_some(host)
}

/// 觸發 label：一般的 label (同 oberon 的規則)，不可是狀態 label (`agent::`) 或排除 label (`skip-ai`)。
pub fn valid_trigger_label(l: &str) -> bool {
    (1..=255).contains(&l.chars().count())
        && !l.contains(',')
        && !l.chars().any(|c| crate::sanitize::is_unsafe(c) || c == '\n')
        && !l.to_ascii_lowercase().starts_with("agent::")
        && !l.eq_ignore_ascii_case("skip-ai")
}

/// `deny`、`ask`、`allow`；其他的值為拒絕 (fail closed)
fn three_way(v: &str) -> Permission {
    match v {
        "allow" => Permission::Allow,
        "ask" => Permission::Ask,
        _ => Permission::Deny,
    }
}

/// 兩個政策值中較嚴格的一個：`order` 由嚴到寬；不在 `order` 內的值視為最嚴格的 (fail closed)
fn stricter_of(a: &str, b: &str, order: &[&str]) -> String {
    let rank = |v: &str| order.iter().position(|x| *x == v).unwrap_or(0);
    if rank(a) <= rank(b) { a } else { b }.to_string()
}

/// 兩份清單都有的項目 (保留 `a` 的順序)
fn both<T: Clone>(a: &[T], b: &[T], eq: impl Fn(&T, &T) -> bool) -> Vec<T> {
    a.iter().filter(|x| b.iter().any(|y| eq(x, y))).cloned().collect()
}

/// 兩邊都允許的範圍：兩邊都有的項目，以及一邊有、另一邊的群組涵蓋的較窄項目 (`a` 縮成 `a/b` 或 `a/p` 時立即以較窄的生效)。
/// 專案 id 看不出在哪個群組，只在兩邊都有時保留 (fail closed)
fn both_scopes(a: &GitlabConfig, b: &GitlabConfig) -> (Vec<ProjectRef>, Vec<String>) {
    let under = |path: &str, groups: &[String]| groups.iter().any(|g| under_group(path, g));
    let project = |p: &ProjectRef, groups: &[String]| matches!(p, ProjectRef::Path(p) if under(p, groups));
    let mut projects = both(&a.projects, &b.projects, same_project);
    let mut groups = both(&a.groups, &b.groups, |x, y| x.eq_ignore_ascii_case(y));
    for (x, y) in [(a, b), (b, a)] {
        projects.extend(x.projects.iter().filter(|p| project(p, &y.groups)).cloned());
        groups.extend(x.groups.iter().filter(|g| under(g, &y.groups)).cloned());
    }
    (
        either(&projects, &[], same_project),
        either(&groups, &[], |x, y| x.eq_ignore_ascii_case(y)),
    )
}

/// 兩份清單合併 (去掉重複)
fn either<T: Clone>(a: &[T], b: &[T], eq: impl Fn(&T, &T) -> bool) -> Vec<T> {
    let mut out: Vec<T> = Vec::new();
    for y in a.iter().chain(b) {
        if !out.iter().any(|x| eq(x, y)) {
            out.push(y.clone());
        }
    }
    out
}

/// [`GitlabConfig::push_ci_merge_base`] 等專案清單中代表全部專案的項目
pub const ALL_PROJECTS: &str = "*";

/// 清單含 `*` (全部專案)
fn lists_all(list: &[ProjectRef]) -> bool {
    list.iter()
        .any(|p| matches!(p, ProjectRef::Path(s) if s == ALL_PROJECTS))
}

/// 專案在清單內：id 或路徑相同 (不分大小寫)，或清單含 `*`。只看完全相同的，不含群組
pub fn lists_project(list: &[ProjectRef], id: u64, path: &str) -> bool {
    lists_all(list)
        || list.iter().any(|p| match p {
            ProjectRef::Id(n) => *n == id,
            ProjectRef::Path(s) => s.eq_ignore_ascii_case(path),
        })
}

/// 兩份清單都有的 (`*` 含全部)。同一個專案以 id 與路徑各寫一次時不當作相同 (較嚴)
fn both_lists(a: &[ProjectRef], b: &[ProjectRef]) -> Vec<ProjectRef> {
    match (lists_all(a), lists_all(b)) {
        (true, _) => b.to_vec(),
        (_, true) => a.to_vec(),
        _ => both(a, b, same_project),
    }
}

/// `new` 有 `old` 沒有的專案
pub fn projects_added(old: &[ProjectRef], new: &[ProjectRef]) -> bool {
    !lists_all(old) && new.iter().any(|n| !old.iter().any(|o| same_project(o, n)))
}

fn same_project(a: &ProjectRef, b: &ProjectRef) -> bool {
    match (a, b) {
        (ProjectRef::Id(x), ProjectRef::Id(y)) => x == y,
        (ProjectRef::Path(x), ProjectRef::Path(y)) => x.eq_ignore_ascii_case(y),
        _ => false,
    }
}

impl GitlabConfig {
    /// 處理請求用的設定：啟動時的設定 (`self`) 與資料目錄目前存檔的設定中較嚴格的一方 ([`Self::stricter`])；讀不到時不處理 GitLab (fail closed)。
    pub fn current(&self, home: &crate::home::Home) -> GitlabConfig {
        match Config::load_readonly(home) {
            Ok(now) => self.stricter(&now.gitlab),
            Err(_) => GitlabConfig {
                enabled: false,
                ..self.clone()
            },
        }
    }

    /// 執行中的 daemon 用的設定：啟動時讀入的 `self` 與目前存檔的 `now` 中，權限較嚴格的一方。
    /// 收緊 (關閉能力、加入排除、移除信任的人、縮小範圍、改回需要核准) 存檔後立即生效；放寬要重啟 daemon 才生效
    /// (oberon 也以啟動時的設定運作)。`url` 不同時不處理 GitLab (`enabled = false`)，直到重啟。
    /// 其他欄位 (觸發 label、分支前綴、force push 的分支、輪詢間隔等) 沿用啟動時的值 (分支由 oberon 以啟動時的設定檢查)。
    pub fn stricter(&self, now: &GitlabConfig) -> GitlabConfig {
        let mut g = self.clone();
        if self == now {
            return g;
        }
        let names = |a: &String, b: &String| a.eq_ignore_ascii_case(b);
        let same = |a: &String, b: &String| a == b;
        g.enabled = self.enabled
            && now.enabled
            && self.url == now.url
            && self.github.as_ref().map(|a| a.id) == now.github.as_ref().map(|a| a.id);
        if let (Some(a), Some(b)) = (&mut g.github, &now.github) {
            a.public_allow &= b.public_allow;
        }
        g.trigger_users = both(&self.trigger_users, &now.trigger_users, names);
        g.mr.trigger_users = Some(both(self.trigger_list("mr"), now.trigger_list("mr"), names));
        g.issue.trigger_users = Some(both(self.trigger_list("issue"), now.trigger_list("issue"), names));
        g.trusted_users = both(&self.trusted_users, &now.trusted_users, names);
        g.mr.trusted_users = Some(both(self.trusted_list("mr"), now.trusted_list("mr"), names));
        g.issue.trusted_users = Some(both(self.trusted_list("issue"), now.trusted_list("issue"), names));
        (g.projects, g.groups) = both_scopes(self, now);
        g.exclude.projects = either(&self.exclude.projects, &now.exclude.projects, same_project);
        g.exclude.groups = either(&self.exclude.groups, &now.exclude.groups, names);
        let (a, b) = (&self.allow, &now.allow);
        g.allow = AllowConfig {
            review_mr: a.review_mr && b.review_mr,
            process_issue: a.process_issue && b.process_issue,
            comment: a.comment && b.comment,
            issue_update: a.issue_update && b.issue_update,
            clone: a.clone && b.clone,
            push: a.push && b.push,
            create_mr: a.create_mr && b.create_mr,
            approve: a.approve && b.approve,
            mr_update: a.mr_update && b.mr_update,
            claim: a.claim && b.claim,
            pipeline: a.pipeline && b.pipeline,
            merge: a.merge && b.merge,
        };
        g.mr.allow_untrusted_creators = self.mr.allow_untrusted_creators && now.mr.allow_untrusted_creators;
        g.issue.allow_untrusted_creators = self.issue.allow_untrusted_creators && now.issue.allow_untrusted_creators;
        g.mr.large_mr = stricter_of(&self.mr.large_mr, &now.mr.large_mr, &["skip", "ask", "review"]);
        g.mr.max_changed_files = self.mr.max_changed_files.min(now.mr.max_changed_files);
        g.mr.comment_draft = self.mr.comment_draft || now.mr.comment_draft;
        g.mr.comments = stricter_of(&self.mr.comments, &now.mr.comments, &["deny", "ask", "allow"]);
        g.issue.comments = stricter_of(&self.issue.comments, &now.issue.comments, &["deny", "ask", "allow"]);
        // 不涉及權限：存檔後立即生效
        g.mr.reviewed_note = now.mr.reviewed_note;
        g.repo_claude.keep = both(&self.repo_claude.keep, &now.repo_claude.keep, same);
        g.comment_visibility = stricter_of(
            &self.comment_visibility,
            &now.comment_visibility,
            &["internal", "public"],
        );
        let theirs = now.approval.entries();
        for (mine, (_, other)) in g.approval.entries_mut().into_iter().zip(theirs) {
            *mine = stricter_of(mine, other, &["ask", "auto"]);
        }
        g.push_foreign = stricter_of(&self.push_foreign, &now.push_foreign, &["deny", "ask", "allow"]);
        g.push_key_shapes = stricter_of(&self.push_key_shapes, &now.push_key_shapes, &["block", "notify"]);
        g.push_secrets = stricter_of(&self.push_secrets, &now.push_secrets, &["block", "ask", "notify"]);
        g.static_scan = self.static_scan || now.static_scan;
        g.read = ReadConfig {
            job_logs: stricter_of(&self.read.job_logs, &now.read.job_logs, &JOB_LOG_MODES),
            exclude_jobs: either(&self.read.exclude_jobs, &now.read.exclude_jobs, same),
            images: stricter_of(&self.read.images, &now.read.images, &IMAGE_MODES),
        };
        g.push_ci_merge_base = both_lists(&self.push_ci_merge_base, &now.push_ci_merge_base);
        g.push_merge_own_only = both_lists(&self.push_merge_own_only, &now.push_merge_own_only);
        let (a, b) = (&self.comment_filters, &now.comment_filters);
        g.comment_filters = CommentFiltersConfig {
            refs: a.refs || b.refs,
            links: a.links || b.links,
            mentions: stricter_of(&a.mentions, &b.mentions, &MENTION_MODES),
            embeds: a.embeds || b.embeds,
        };
        g.read_mr_out_of_scope = stricter_of(&self.read_mr_out_of_scope, &now.read_mr_out_of_scope, &["deny", "ask"]);
        g.comment_any = stricter_of(&self.comment_any, &now.comment_any, &["deny", "ask", "allow"]);
        g.label_any = stricter_of(&self.label_any, &now.label_any, &["deny", "ask", "allow"]);
        g.force_push = stricter_of(&self.force_push, &now.force_push, &["deny", "ask", "allow"]);
        g
    }

    /// 對這個類型留言的規則 (`gitlab.<類型>.comments`)：不認得的值為拒絕
    pub fn comments(&self, kind: &str) -> Permission {
        three_way(if kind == "mr" {
            &self.mr.comments
        } else {
            &self.issue.comments
        })
    }

    /// 改 label 的規則 (`gitlab.label_any`)：同上
    pub fn labels(&self) -> Permission {
        three_way(&self.label_any)
    }

    /// 這個類型 (`mr`、`issue`) 實際使用的觸發者：類型自己的有設定時取代全域的 (空清單為沒有人)。
    pub fn trigger_list(&self, kind: &str) -> &[String] {
        let own = match kind {
            "mr" => self.mr.trigger_users.as_deref(),
            "issue" => self.issue.trigger_users.as_deref(),
            _ => return &[],
        };
        own.unwrap_or(&self.trigger_users)
    }

    /// 這個人的觸發 (@bot、label、指定 reviewer、指派) 會建任務，@bot 的留言是指示 (只差 ASCII 大小寫視為同一人)。
    pub fn can_trigger(&self, kind: &str, user: &str) -> bool {
        self.trigger_list(kind).iter().any(|a| a.eq_ignore_ascii_case(user))
    }

    /// 這個類型實際使用的信任的使用者 (不含觸發者)：類型自己的有設定時取代全域的。
    pub fn trusted_list(&self, kind: &str) -> &[String] {
        let own = match kind {
            "mr" => self.mr.trusted_users.as_deref(),
            "issue" => self.issue.trusted_users.as_deref(),
            _ => return &[],
        };
        own.unwrap_or(&self.trusted_users)
    }

    /// 這個人寫的內容可信 (觸發者或信任的使用者)：建立者信任、不標為不受信任。
    pub fn trusted_for(&self, kind: &str, user: &str) -> bool {
        self.can_trigger(kind, user) || self.trusted_list(kind).iter().any(|a| a.eq_ignore_ascii_case(user))
    }

    /// 內容可信的人 (觸發者 ∪ 信任的使用者，只差 ASCII 大小寫的只留一個)
    pub fn content_trusted(&self, kind: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for a in self.trigger_list(kind).iter().chain(self.trusted_list(kind)) {
            if !out.iter().any(|b| b.eq_ignore_ascii_case(a)) {
                out.push(a.clone());
            }
        }
        out
    }

    /// 操作的權限：`gitlab.allow.<名稱>` 關閉為拒絕，否則依 `gitlab.approval.<名稱>` (`auto` 允許、其他詢問)。
    /// `create_mr` 另需 `allow.push`；不認得的名稱為拒絕 (fail closed)
    pub fn permission(&self, name: &str) -> Permission {
        // push_ci 是 push 的一種 (改 CI 設定檔)：跟著 push 的開關
        let switch = if name == "push_ci" { "push" } else { name };
        let on =
            self.allow.entries().iter().any(|(k, v)| *k == switch && *v) && (name != "create_mr" || self.allow.push);
        let asked = self.approval.entries().iter().any(|(k, _)| *k == name);
        match (on, asked) {
            (true, true) if self.auto_approves(name) => Permission::Allow,
            (true, true) => Permission::Ask,
            _ => Permission::Deny,
        }
    }

    /// 操作不經核准 (`gitlab.approval.<名稱> = "auto"`)
    pub fn auto_approves(&self, name: &str) -> bool {
        self.approval.entries().iter().any(|(k, v)| *k == name && *v == "auto")
    }

    /// 這個類型的任務是否處理 (`allow.review_mr`、`allow.process_issue`)。
    pub fn handles(&self, kind: &str) -> bool {
        match kind {
            "mr" => self.allow.review_mr,
            "issue" => self.allow.process_issue,
            _ => false,
        }
    }

    /// 這個類型的設定：(觸發 label, 允許不受信任的建立者)
    pub fn kind(&self, kind: &str) -> Option<(&str, bool)> {
        match kind {
            "mr" => Some((&self.mr.label, self.mr.allow_untrusted_creators)),
            "issue" => Some((&self.issue.label, self.issue.allow_untrusted_creators)),
            _ => None,
        }
    }

    /// 能力關閉時的錯誤。
    pub fn require(&self, on: bool, name: &str) -> Result<()> {
        if on {
            Ok(())
        } else {
            let key = self.key("allow", name);
            Err(Error::new(format!("{key} is off (uran config set {key} true --yes)")))
        }
    }

    /// 設定鍵所屬的區段
    pub fn section(&self) -> &'static str {
        if self.github.is_some() { "github" } else { "gitlab" }
    }

    /// 操作的設定鍵 (`gitlab.allow.create_mr`、`github.allow.create_pr`)
    pub fn key(&self, group: &str, name: &str) -> String {
        let name = match (&self.github, name) {
            (Some(_), "create_mr") => "create_pr",
            _ => name,
        };
        format!("{}.{group}.{name}", self.section())
    }

    /// 這份設定管的專案路徑 (`[github]` 為去掉 `github:` 的路徑)；id 或路徑屬於另一邊時為 `None`
    fn own_path<'a>(&self, id: u64, path: &'a str) -> Option<&'a str> {
        match (&self.github, crate::github::is_id(id)) {
            (Some(_), true) => crate::github::repo_of(path),
            (None, false) => Some(path),
            _ => None,
        }
    }

    fn has_scope(&self) -> bool {
        !self.projects.is_empty() || !self.groups.is_empty()
    }

    /// 專案在範圍內：id 或路徑相同，或路徑在設定的群組底下 (不分大小寫)。core 沒有 token，路徑以 oberon 回報的為準。
    pub fn contains(&self, id: u64, path: &str) -> bool {
        let Some(path) = self.own_path(id, path) else {
            return false;
        };
        if !valid_gitlab_path(path, 2) || self.excluded(id, path) {
            return false;
        }
        self.projects.iter().any(|p| match p {
            ProjectRef::Id(n) => *n == id,
            ProjectRef::Path(s) => s.eq_ignore_ascii_case(path),
        }) || self.groups.iter().any(|g| under_group(path, g))
    }

    /// 排除的專案 (`gitlab.exclude`)：id 相同、路徑相同，或路徑在排除的群組底下 (不分大小寫)
    pub fn excluded(&self, id: u64, path: &str) -> bool {
        let path = match &self.github {
            Some(_) => path.strip_prefix(crate::github::PREFIX).unwrap_or(path),
            None => path,
        };
        self.exclude.projects.iter().any(|p| match p {
            ProjectRef::Id(n) => *n == id,
            ProjectRef::Path(s) => s.eq_ignore_ascii_case(path),
        }) || self.exclude.groups.iter().any(|g| under_group(path, g))
    }

    /// oberon `init` 的範圍、開關與類型設定 (id 與路徑分開)。
    pub fn to_init(&self) -> serde_json::Value {
        let ids: Vec<u64> = self
            .projects
            .iter()
            .filter_map(|p| match p {
                ProjectRef::Id(n) => Some(*n),
                ProjectRef::Path(_) => None,
            })
            .collect();
        let paths: Vec<&str> = self
            .projects
            .iter()
            .filter_map(|p| match p {
                ProjectRef::Path(s) => Some(s.as_str()),
                ProjectRef::Id(_) => None,
            })
            .collect();
        let allow: serde_json::Map<String, serde_json::Value> = self
            .allow
            .entries()
            .iter()
            // claim 只在 core 判斷 (接手任務)，oberon 的 Allow 不收
            .filter(|(k, _)| *k != "claim")
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect();
        let ex_ids: Vec<u64> = self
            .exclude
            .projects
            .iter()
            .filter_map(|p| match p {
                ProjectRef::Id(n) => Some(*n),
                ProjectRef::Path(_) => None,
            })
            .collect();
        let ex_paths: Vec<&str> = self
            .exclude
            .projects
            .iter()
            .filter_map(|p| match p {
                ProjectRef::Path(s) => Some(s.as_str()),
                ProjectRef::Id(_) => None,
            })
            .collect();
        serde_json::json!({
            "scope": {"project_ids": ids, "project_paths": paths, "groups": self.groups,
                      "exclude_project_ids": ex_ids, "exclude_project_paths": ex_paths,
                      "exclude_groups": self.exclude.groups},
            "allow": allow,
            "mr": {"label": self.mr.label, "allow_untrusted_creators": self.mr.allow_untrusted_creators,
                   "trigger_users": self.mr.trigger_users, "trusted_users": self.mr.trusted_users,
                   "triggers": self.mr.triggers},
            "issue": {"label": self.issue.label, "allow_untrusted_creators": self.issue.allow_untrusted_creators,
                      "trigger_users": self.issue.trigger_users, "trusted_users": self.issue.trusted_users,
                      "triggers": self.issue.triggers},
            "keep_repo_claude": self.repo_claude.keep,
            "force_push_branches": self.force_push_patterns(),
        })
    }

    pub fn check(&self) -> Result<()> {
        let bad = |why: &str| Err(Error::new(format!("gitlab: {why}")));
        if !self.url.is_empty() && gitlab_host(&self.url).is_none() {
            return bad("url must be https://host[:port] (lowercase host; no path, credentials or query)");
        }
        let names_ok = |l: &[String]| l.len() <= MAX_GITLAB_LIST && l.iter().all(|a| valid_gitlab_username(a));
        for (name, list) in [
            ("trigger_users", Some(&self.trigger_users)),
            ("trusted_users", Some(&self.trusted_users)),
            ("mr.trigger_users", self.mr.trigger_users.as_ref()),
            ("mr.trusted_users", self.mr.trusted_users.as_ref()),
            ("issue.trigger_users", self.issue.trigger_users.as_ref()),
            ("issue.trusted_users", self.issue.trusted_users.as_ref()),
        ] {
            if list.is_some_and(|l| !names_ok(l)) {
                return bad(&format!("{name} must be GitLab usernames (at most 100)"));
            }
        }
        for (name, v) in self.approval.entries() {
            if !matches!(v, "ask" | "auto") {
                return bad(&format!("approval.{name} must be ask or auto"));
            }
        }
        if !matches!(self.comment_any.as_str(), "deny" | "ask" | "allow") {
            return bad("comment_any must be deny, ask or allow");
        }
        for (name, v) in [("mr", &self.mr.comments), ("issue", &self.issue.comments)] {
            if !valid_policy(v) {
                return bad(&format!("{name}.comments must be deny, ask or allow"));
            }
        }
        if !valid_policy(&self.label_any) {
            return bad("label_any must be deny, ask or allow");
        }
        if !valid_policy(&self.push_foreign) {
            return bad("push_foreign must be deny, ask or allow");
        }
        if !MENTION_MODES.contains(&self.comment_filters.mentions.as_str()) {
            return bad("comment_filters.mentions must be trusted, users or any");
        }
        if !matches!(self.push_key_shapes.as_str(), "block" | "notify") {
            return bad("push_key_shapes must be block or notify");
        }
        if !matches!(self.push_secrets.as_str(), "block" | "ask" | "notify") {
            return bad("push_secrets must be block, ask or notify");
        }
        if !matches!(self.read_mr_out_of_scope.as_str(), "ask" | "deny") {
            return bad("read_mr_out_of_scope must be ask or deny");
        }
        if !valid_policy(&self.force_push) {
            return bad("force_push must be deny, ask or allow");
        }
        if self.force_push_branches.len() > MAX_GITLAB_LIST {
            return bad("force_push_branches: at most 100 branch patterns");
        }
        if let Some(p) = self.force_push_branches.iter().find(|p| !valid_branch_pattern(p)) {
            return bad(&format!(
                "force_push_branches must be branch patterns (* is a wildcard): {p:?}"
            ));
        }
        if !self.bot_username.is_empty() && !valid_gitlab_username(&self.bot_username) {
            return bad(&format!(
                "bot_username must be 1..=255 letters, digits, '.', '_' or '-' (without @): {:?}",
                self.bot_username
            ));
        }
        if !valid_branch_prefix(&self.branch_prefix) {
            return bad("branch_prefix must be lowercase like uran/ (ending with / or -)");
        }
        if let Some(p) = self.extra_branch_prefixes.iter().find(|p| !valid_branch_prefix(p)) {
            return bad(&format!(
                "extra_branch_prefixes must be prefixes like fix/ (lowercase, ending with / or -): {p:?}"
            ));
        }
        let prefixes = self.branch_prefixes();
        if self.extra_branch_prefixes.len() > MAX_BRANCH_PREFIXES
            || prefixes.iter().enumerate().any(|(i, p)| prefixes[..i].contains(p))
        {
            return bad(&format!(
                "extra_branch_prefixes must be at most {MAX_BRANCH_PREFIXES} distinct prefixes, different from branch_prefix"
            ));
        }
        if !(60..=3600).contains(&self.poll_interval) {
            return bad("poll_interval must be 60..=3600 seconds");
        }
        if self.mirror_retention_days > MAX_MIRROR_RETENTION_DAYS {
            return bad("mirror_retention_days must be 0..=3650 days");
        }
        if !matches!(self.comment_visibility.as_str(), "internal" | "public") {
            return bad("comment_visibility must be internal or public");
        }
        if !valid_comment_affix(&self.comment_prefix) || !valid_comment_affix(&self.comment_suffix) {
            return bad(&format!(
                "comment_prefix and comment_suffix must be one line of at most {MAX_COMMENT_AFFIX} characters, not starting with / (quick action), without @mentions, images (![) or HTML other than <sub>, <sup>, <b>, <i>, <em>, <strong>, <small> and <br>"
            ));
        }
        if !self.since.is_empty() && crate::time::parse_rfc3339(&self.since).is_none() {
            return bad("since must be RFC 3339");
        }
        if self.projects.len() > MAX_GITLAB_LIST || self.groups.len() > MAX_GITLAB_LIST {
            return bad("at most 100 projects and 100 groups");
        }
        let project_ok = |p: &ProjectRef| match p {
            ProjectRef::Id(n) => *n > 0,
            ProjectRef::Path(s) => valid_gitlab_path(s, 2),
        };
        if self.exclude.projects.len() > MAX_GITLAB_LIST || self.exclude.groups.len() > MAX_GITLAB_LIST {
            return bad("exclude: at most 100 projects and 100 groups");
        }
        for (name, list) in [
            ("push_ci_merge_base", &self.push_ci_merge_base),
            ("push_merge_own_only", &self.push_merge_own_only),
        ] {
            let ok = |p: &ProjectRef| project_ok(p) || matches!(p, ProjectRef::Path(s) if s == ALL_PROJECTS);
            if list.len() > MAX_GITLAB_LIST || !list.iter().all(ok) {
                return bad(&format!(
                    "{name} must be at most 100 positive project ids, group/project paths or * (all projects)"
                ));
            }
        }
        for (at, projects, groups) in [
            ("", &self.projects, &self.groups),
            ("exclude.", &self.exclude.projects, &self.exclude.groups),
        ] {
            if let Some(p) = projects.iter().find(|p| !project_ok(p)) {
                let shown = match p {
                    ProjectRef::Id(n) => n.to_string(),
                    ProjectRef::Path(s) => format!("{s:?}"),
                };
                return bad(&format!(
                    "{at}projects must be positive ids or group/project paths: {shown}"
                ));
            }
            if let Some(g) = groups.iter().find(|g| !valid_gitlab_path(g, 1)) {
                return bad(&format!("{at}groups must be group paths like group/subgroup: {g:?}"));
            }
        }
        for (name, label) in [("mr", &self.mr.label), ("issue", &self.issue.label)] {
            if !label.is_empty() && !valid_trigger_label(label) {
                return bad(&format!(
                    "{name}.label must be 1..=255 characters without ',' or control characters, and not agent::* or skip-ai"
                ));
            }
        }
        check_triggers("mr", &self.mr.triggers, &MR_TRIGGERS)?;
        check_triggers("issue", &self.issue.triggers, &ISSUE_TRIGGERS)?;
        if !(1..=1000).contains(&self.mr.max_changed_files) {
            return bad("mr.max_changed_files must be 1..=1000");
        }
        if !matches!(self.mr.large_mr.as_str(), "skip" | "ask" | "review") {
            return bad("mr.large_mr must be skip, ask or review");
        }
        if !(1..=20).contains(&self.mr.max_related) {
            return bad("mr.max_related must be 1..=20");
        }
        if let Err(e) = self.read.check() {
            return bad(&e.0);
        }
        if let Err(e) = self.repo_claude.check() {
            return bad(&e.0);
        }
        if self.allow.create_mr && !self.allow.push {
            return bad("allow.create_mr needs allow.push");
        }
        if self.enabled {
            if self.url.is_empty() || self.bot_username.is_empty() {
                return bad("url and bot_username are required when enabled");
            }
            if !self.has_scope() {
                return bad("set gitlab.projects or gitlab.groups");
            }
        }
        Ok(())
    }
}

/// 遷移參考的資料目錄狀態
fn migrate_env<'a>(home: &Home, confirmed: bool, tasks_db: &'a std::path::Path) -> crate::migrations::Env<'a> {
    crate::migrations::Env {
        confirmed,
        web_custom_cert: crate::tls::has_custom_web_files(home),
        tasks_db: Some(tasks_db),
    }
}

impl Config {
    /// 測試用：只設定 workspace。
    #[cfg(test)]
    pub fn with_workspace(ws: Option<&str>) -> Self {
        Self {
            workspace: ws.map(Into::into),
            ..Default::default()
        }
    }

    /// 讀取並遷移 (未確認的放寬遷移以 fail closed 的狀態讀取，見 [`Config::pending_migration`])。
    pub fn parse(text: &str) -> Result<Self> {
        Ok(Self::parse_migrated(text, &crate::migrations::Env::new(false))?.0)
    }

    /// 已是目前格式的設定 (例如 `uran config set` 改過的)：不遷移，只檢查。
    pub fn from_current(mut table: toml::Table) -> Result<Self> {
        table.remove(crate::migrations::VERSION_KEY);
        let cfg: Self = table
            .try_into()
            .map_err(|e: toml::de::Error| Error::new(format!("{}: {e}", home::SETTINGS)))?;
        cfg.check()?;
        Ok(cfg)
    }

    /// 回傳設定與遷移後的 TOML (有遷移套用時為 `Some`，需寫回)。
    fn parse_migrated(text: &str, env: &crate::migrations::Env) -> Result<(Self, Option<String>)> {
        let err = |e: &dyn std::fmt::Display| Error::new(format!("{}: {e}", home::SETTINGS));
        let table: toml::Table = toml::from_str(text).map_err(|e| err(&e))?;
        let m = crate::migrations::migrate_settings(table, env)?;
        let rewrite = if m.changed && m.pending.is_none() {
            Some(toml::to_string(&m.table).map_err(|e| err(&e))?)
        } else {
            None
        };
        // 版本只在檔案裡 (存檔時寫最新的)，不進設定本身
        let mut table = m.table;
        table.remove(crate::migrations::VERSION_KEY);
        let mut cfg: Self = table.try_into().map_err(|e: toml::de::Error| err(&e))?;
        cfg.check()?;
        cfg.pending_migration = m.pending;
        Ok((cfg, rewrite))
    }

    /// 檔案不存在時使用預設值；存在時必須是信任的檔案 (擁有者、0600、非 symlink)。
    pub fn load(home: &Home) -> Result<Self> {
        let Some(text) = read_settings(home)? else {
            return Ok(Self::default());
        };
        let (cfg, rewrite) = Self::parse_migrated(&text, &migrate_env(home, false, &home.path(crate::tasks::FILE)))?;
        if let Some(new) = rewrite {
            write_migrated(home, &text, &new)?;
        }
        Ok(cfg)
    }

    /// 只讀取、不寫回遷移結果 (daemon 每輪重讀用；寫回交給 CLI，避免同時寫入)。
    pub fn load_readonly(home: &Home) -> Result<Self> {
        match read_settings(home)? {
            Some(text) => Self::parse_migrated(&text, &migrate_env(home, false, &home.path(crate::tasks::FILE)))
                .map(|(cfg, _)| cfg),
            None => Ok(Self::default()),
        }
    }

    /// `uran config migrate --yes`：套用所有遷移 (含放寬權限的)，備份後寫回。回傳是否有變更。
    pub fn migrate_confirmed(home: &Home) -> Result<bool> {
        let path = home.path(home::SETTINGS);
        if std::fs::symlink_metadata(&path).is_err() {
            return Ok(false);
        }
        home::check_private(&path, false)?;
        let text = std::fs::read_to_string(&path).map_err(|e| Error::io(path.display(), e))?;
        let (_, rewrite) = Self::parse_migrated(&text, &migrate_env(home, true, &home.path(crate::tasks::FILE)))?;
        match rewrite {
            Some(new) => write_migrated(home, &text, &new).map(|()| true),
            None => Ok(false),
        }
    }

    /// [`Config::save`] 存檔前的檢查 (不含待確認的遷移)。
    pub fn check_savable(&self) -> Result<()> {
        self.check()?;
        check_apt_packages(&self.agent.apt_packages)?;
        check_lsp(&self.agent.lsp)?;
        crate::ssh::check(self)?;
        crate::hosts::check(self)?;
        check_decoy_locations(&self.agent.decoy_locations)
    }

    /// 存檔會不會被拒絕：先改動秘密、容器的指令在動手前呼叫
    pub fn check_saving(&self) -> Result<()> {
        if let Some(p) = &self.pending_migration {
            return Err(Error::new(format!(
                "settings.toml needs a confirmed migration first ({} {}): {}\nrun: uran config migrate --yes",
                p.id, p.name, p.reason
            )));
        }
        self.check_savable()
    }

    pub fn save(&self, home: &Home) -> Result<()> {
        self.check_saving()?;
        let err = |e: &dyn std::fmt::Display| Error::new(format!("{}: {e}", home::SETTINGS));
        let mut table = toml::Table::try_from(self).map_err(|e| err(&e))?;
        table.insert(
            crate::migrations::VERSION_KEY.into(),
            toml::Value::Integer(crate::migrations::latest() as i64),
        );
        let text = toml::to_string(&table).map_err(|e| err(&e))?;
        home::write_atomic(&home.path(home::SETTINGS), text.as_bytes())
    }

    /// 欄位格式：值會成為 compose 的環境變數或設定檔內容。
    pub fn check(&self) -> Result<()> {
        let text = |field: &str, v: &str| -> Result<()> {
            if v.is_empty() || v.len() > 128 || v.chars().any(|c| c.is_control() || c == '$') {
                return Err(Error::new(format!(
                    "{field}: expected 1..=128 bytes without $ or control characters: {v:?}"
                )));
            }
            Ok(())
        };
        let size = |field: &str, v: &str| -> Result<()> {
            if size_bytes(v).is_none_or(|n| n < MIN_AGENT_MEMORY) {
                return Err(Error::new(format!(
                    "{field}: expected a size with a unit (k, m or g), at least 512m, like 8g: {v:?}"
                )));
            }
            Ok(())
        };
        let cpus = |field: &str, v: &str| -> Result<()> {
            match v.parse::<f64>() {
                Ok(n) if n > 0.0 && n <= 1024.0 && v.bytes().all(|b| b.is_ascii_digit() || b == b'.') => Ok(()),
                _ => Err(Error::new(format!(
                    "{field}: expected a number above 0 and at most 1024, like 4 or 1.5: {v:?}"
                ))),
            }
        };
        size("agent.memory", &self.agent.memory)?;
        cpus("agent.cpus", &self.agent.cpus)?;
        text("agent.git_user_name", &self.agent.git_user_name)?;
        text("agent.git_user_email", &self.agent.git_user_email)?;
        if self.agent.image_max_age_days > MAX_IMAGE_AGE_DAYS {
            return Err(Error::new(format!(
                "agent.image_max_age_days: expected 0..={MAX_IMAGE_AGE_DAYS} (0 disables the reminder): {}",
                self.agent.image_max_age_days
            )));
        }
        if self.agent.npm_min_age_days > MAX_NPM_MIN_AGE_DAYS {
            return Err(Error::new(format!(
                "agent.npm_min_age_days: expected 0..={MAX_NPM_MIN_AGE_DAYS} (0 disables the cooldown): {}",
                self.agent.npm_min_age_days
            )));
        }
        if !valid_policy(&self.agent.git_discard) {
            return Err(Error::new("agent.git_discard must be deny, ask or allow"));
        }
        self.sca.check()?;
        self.cleanup.check()?;
        self.tool_scan.check()?;
        crate::permits::check(self)?;
        if !AUDIT_SOURCES.contains(&self.agent.audit_source.as_str()) {
            return Err(Error::new("agent.audit_source must be otel or hook"));
        }
        crate::agents::check(&self.environments, &self.agents)?;
        self.web.check()?;
        self.lobby.check()?;
        // WebUI 的 port 不可被轉送佔用 (轉送先綁定時，瀏覽器會連到 agent 容器提供的假登入頁)
        if let Some(env) = self.environments.iter().find(|(_, e)| e.forwards_port(self.web.port)) {
            return Err(Error::new(format!(
                "environments.{}.forwards: port {} is the WebUI's (web.port)",
                env.0, self.web.port
            )));
        }
        self.check_https_forwards()?;
        // db 的永久轉送：1024 以上、不佔用 WebUI 與 Environment 的轉送
        if let Some(p) = self.db.forward {
            if p < crate::agents::MIN_FORWARD_PORT {
                return Err(Error::new(format!(
                    "db.forward must be {}..=65535",
                    crate::agents::MIN_FORWARD_PORT
                )));
            }
            if p == self.web.port {
                return Err(Error::new(format!("db.forward: port {p} is the WebUI's (web.port)")));
            }
            if let Some((env, _)) = self.environments.iter().find(|(_, e)| e.forwards_port(p)) {
                return Err(Error::new(format!(
                    "db.forward: port {p} is already forwarded to environment {env}"
                )));
            }
        }
        self.package.upstreams.check()?;
        self.gitlab.check()?;
        self.github.check()
    }
}

/// `settings.toml` 的內容 (擁有者與權限檢查後)；不存在時為 `None`。
fn read_settings(home: &Home) -> Result<Option<String>> {
    let path = home.path(home::SETTINGS);
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::io(path.display(), e)),
        Ok(_) => home::check_private(&path, false)?,
    }
    std::fs::read_to_string(&path)
        .map(Some)
        .map_err(|e| Error::io(path.display(), e))
}

/// 遷移後寫回：原檔先備份成 `settings.toml.bak-<毫秒>` (0600、create_new)；舊的備份只留最新的幾個。
fn write_migrated(home: &Home, old: &str, new: &str) -> Result<()> {
    let backup = home.path(format!("{}.bak-{}", home::SETTINGS, crate::time::now_ms()));
    home::write_new_private(&backup, old.as_bytes())?;
    home::write_atomic(&home.path(home::SETTINGS), new.as_bytes())?;
    crate::migrations::prune_backups(
        &home.root,
        &format!("{}.bak-", home::SETTINGS),
        crate::migrations::KEEP_BACKUPS,
    );
    Ok(())
}

#[cfg(test)]
mod tests {

    /// 執行中的 daemon：收緊立即生效，放寬不生效；大小寫、路徑與 id 的變形、未知的政策值都不能繞過
    #[test]
    fn stricter_gitlab_takes_tightening_only() {
        let start = GitlabConfig {
            enabled: true,
            url: "https://gitlab.example.com".into(),
            trusted_users: vec!["alice".into(), "Bob".into()],
            bot_username: "uran-bot".into(),
            projects: vec![ProjectRef::Id(7), ProjectRef::Path("g/p".into())],
            groups: vec!["team".into()],
            force_push: "ask".into(),
            allow: AllowConfig {
                approve: false,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(start.stricter(&start), start, "unchanged");

        // 收緊：每一項都立即生效
        let mut now = start.clone();
        now.allow.push = false;
        now.allow.comment = false;
        now.trusted_users = vec!["ALICE".into()]; // 只差大小寫：仍是 alice
        now.exclude.projects = vec![ProjectRef::Path("G/P".into())];
        now.exclude.groups = vec!["TEAM/secret".into()];
        now.approval.push_ci = "ask".into();
        now.comment_any = "deny".into();
        now.label_any = "deny".into();
        now.force_push = "deny".into();
        now.mr.allow_untrusted_creators = false;
        now.mr.comment_draft = true;
        let g = start.stricter(&now);
        // 專案清單：兩邊都有的才算；`*` 是全部
        let lists = |l: &[ProjectRef]| GitlabConfig {
            push_ci_merge_base: l.to_vec(),
            push_merge_own_only: l.to_vec(),
            ..start.clone()
        };
        let path = |p: &str| ProjectRef::Path(p.into());
        let (all, some, other) = (
            lists(&[path("*")]),
            lists(&[ProjectRef::Id(7), path("g/p")]),
            lists(&[path("G/P"), ProjectRef::Id(8)]),
        );
        for (a, b, want) in [
            (&all, &some, vec![ProjectRef::Id(7), path("g/p")]),
            (&some, &all, vec![ProjectRef::Id(7), path("g/p")]),
            (&all, &start, vec![]),
            (&start, &all, vec![]),
        ] {
            let g = a.stricter(b);
            assert_eq!((&g.push_ci_merge_base, &g.push_merge_own_only), (&want, &want));
        }
        for g in [some.stricter(&other), other.stricter(&some)] {
            for l in [&g.push_ci_merge_base, &g.push_merge_own_only] {
                assert!(lists_project(l, 99, "g/P") && !lists_project(l, 7, "x/y") && !lists_project(l, 8, "x/y"));
            }
        }
        // 只有完全相同的專案：群組、前綴、空的路徑 (舊的登記) 不算
        for (id, p) in [(1, "g/p/sub"), (1, "g/pp"), (1, "g"), (1, ""), (0, "")] {
            assert!(!lists_project(&some.push_ci_merge_base, id, p), "{id} {p}");
        }
        assert!(lists_project(&all.push_ci_merge_base, 1, "") && !lists_project(&[], 7, "g/p"));
        assert!(g.mr.comment_draft);
        assert!(now.stricter(&start).mr.comment_draft, "turning it off is a loosening");
        assert!(!g.allow.push && !g.allow.comment && g.allow.clone);
        assert!(g.trusted_for("mr", "alice") && g.trusted_for("issue", "ALICE"));
        assert!(!g.trusted_for("mr", "bob") && !g.trusted_for("issue", "Bob"));
        assert!(g.excluded(0, "g/p") && !g.contains(99, "g/p"));
        assert!(g.excluded(0, "team/secret/x") && !g.contains(1, "team/secret/x"));
        assert!(g.contains(1, "team/ok"));
        assert_eq!((g.comment_any.as_str(), g.force_push.as_str()), ("deny", "deny"));
        assert_eq!(g.label_any, "deny");
        assert!(g.force_push_patterns().is_empty());

        // 類型自己的信任名單：移除後也立即生效
        let mut own = start.clone();
        own.mr.trusted_users = Some(vec!["carol".into()]);
        assert!(!start.stricter(&own).trusted_for("mr", "alice"));
        assert!(!start.stricter(&own).trusted_for("mr", "carol"), "carol is a loosening");
        assert!(start.stricter(&own).trusted_for("issue", "alice"));

        // 範圍縮小：移除的專案與群組立即不在範圍內
        let mut narrow = start.clone();
        narrow.projects = vec![ProjectRef::Id(7)];
        narrow.groups.clear();
        let g = start.stricter(&narrow);
        assert!(g.contains(7, "x/y") && !g.contains(8, "g/p") && !g.contains(1, "team/a"));

        // 群組縮成子群組或其中的專案：較窄的立即生效，其他的立即不在範圍內；反過來 (放寬) 仍是較窄的
        let mut narrow = start.clone();
        narrow.projects = vec![ProjectRef::Path("Team/x/p".into()), ProjectRef::Id(9)];
        narrow.groups = vec!["TEAM/a".into(), "teams".into(), "te".into()];
        for g in [start.stricter(&narrow), narrow.stricter(&start)] {
            assert!(g.contains(1, "team/a/p") && g.contains(2, "team/a/b/p") && g.contains(3, "team/x/p"));
            for (id, out) in [
                (4, "team/b"),
                (4, "team/x/q"),
                (4, "team/ab/p"),
                (4, "teams/p"),
                (4, "g/p"),
            ] {
                assert!(!g.contains(id, out), "{out}");
            }
            assert!(
                !g.contains(7, "x/y") && !g.contains(9, "x/z"),
                "ids are kept only when both have them"
            );
            assert_eq!((g.projects.len(), g.groups.len()), (1, 1));
        }

        // 關閉、改 url、未知的政策值 (手動修改)：視為最嚴格
        let off = GitlabConfig {
            enabled: false,
            ..start.clone()
        };
        assert!(!start.stricter(&off).enabled);
        let moved = GitlabConfig {
            url: "https://other.example.com".into(),
            ..start.clone()
        };
        assert!(!start.stricter(&moved).enabled);
        let mut odd = start.clone();
        odd.comment_any = "ALLOW".into();
        odd.approval.approve = "Auto".into();
        let g = GitlabConfig {
            comment_any: "allow".into(),
            ..start.clone()
        }
        .stricter(&odd);
        assert_eq!(g.comment_any, "ALLOW", "an unknown value ranks as the strictest");

        // 放寬：不生效 (要重啟 daemon)
        let mut wide = start.clone();
        wide.allow.approve = true;
        wide.trusted_users.push("mallory".into());
        wide.groups.push("other".into());
        wide.approval.push_ci = "auto".into();
        wide.comment_any = "allow".into();
        wide.label_any = "allow".into();
        wide.force_push = "allow".into();
        wide.force_push_branches = vec!["*".into()];
        wide.mr.allow_untrusted_creators = true;
        wide.comment_visibility = "public".into();
        wide.read_mr_out_of_scope = "ask".into();
        wide.push_foreign = "allow".into();
        wide.approval.claim = "auto".into();
        let mut start = start;
        start.approval.claim = "ask".into();
        let g = start.stricter(&wide);
        assert!(!g.allow.approve && !g.trusted_for("mr", "mallory") && !g.contains(1, "other/p"));
        assert_eq!(g.approval.push_ci, "ask");
        assert_eq!((g.approval.claim.as_str(), g.push_foreign.as_str()), ("ask", "ask"));
        assert_eq!(g.comment_any, start.comment_any);
        assert_eq!(g.label_any, "ask");
        assert_eq!(g.force_push, "ask");
        assert_eq!(g.force_push_patterns(), start.force_push_patterns());
        assert!(!g.mr.allow_untrusted_creators);
        assert_eq!(g.comment_visibility, "internal");
        // 反過來 (啟動時較寬、現在較嚴) 結果相同
        let g2 = wide.stricter(&start);
        assert!(!g2.allow.approve && !g2.trusted_for("mr", "mallory") && g2.force_push == "ask");
        assert_eq!(g2.approval.push_ci, "ask");
    }

    /// 留言前綴與後綴：一行、255 字內、不以 / (quick action) 開頭；{agent} 換成名稱；後綴空白時用 fallback
    #[test]
    fn comment_affixes() {
        for ok in [
            "",
            "<sub>此內容由 {agent} 產生。</sub>",
            "a/b",
            "🤖 {agent}",
            &"字".repeat(255),
            "**{agent}** <b>x</b><br><br/><sup>1</sup>",
            "bot@example.com",
            "[docs](https://example.com)",
            "!important",
        ] {
            assert!(valid_comment_affix(ok), "{ok}");
        }
        for bad in [
            "/merge",
            "  /approve",
            "\t/close",
            "a\nb",
            "a\r/merge",
            "\u{200B}/merge",
            "x\u{202E}y",
            &"字".repeat(256),
            // 與留言清洗相同：mention、圖片、HTML (大小寫、屬性、未關閉的標籤都拒絕)
            "@all",
            "cc @alice",
            "(@here)",
            "@{agent}",
            "@\\_x",
            // 繞過：Unicode 字元後的 @ (GitLab 只認 ASCII 的字邊界)、entity、以 `-` 結尾的 Agent 名稱
            "字@all",
            "é@all",
            "&#64;all",
            "&#x40;all",
            "&commat;all",
            "{agent}@all",
            "{agent}@corp",
            "![x](https://evil.example/p.png)",
            "![x][1]",
            "<img src=https://evil.example/p.png>",
            "<IMG src=x>",
            "<sub onclick=x>",
            "<SUB>x</SUB>",
            "<a href=https://evil.example>x</a>",
            "<video src=x>",
            "<https://evil.example>",
            "<sub",
            "a < b",
            "<!-- x -->",
        ] {
            assert!(!valid_comment_affix(bad), "{bad:?}");
        }
        let mut g = GitlabConfig::default();
        assert_eq!(g.decorate_comment("main", "body", ""), "body");
        assert_eq!(
            g.decorate_comment("main", "body\n", "---\nfooter"),
            "body\n\n---\nfooter"
        );
        g.comment_prefix = "[{agent}]".into();
        g.comment_suffix = "<sub>{agent} {agent}</sub>".into();
        assert_eq!(
            g.decorate_comment("web", "body", "---\nfooter"),
            "[web]\n\nbody\n\n<sub>web web</sub>"
        );
        // 設定檔讀入時同樣檢查
        assert!(g.check().is_ok());
        g.comment_suffix = "/merge".into();
        assert!(g.check().is_err());
    }

    use super::*;

    /// oberon 的 `Allow` 不收未知欄位：init 的 allow 只送 oberon 認得的 (claim 只在 core)
    #[test]
    fn oberon_init_allow_keys() {
        let init = GitlabConfig::default().to_init();
        let mut keys: Vec<&str> = init["allow"].as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "approve",
                "clone",
                "comment",
                "create_mr",
                "issue_update",
                "merge",
                "mr_update",
                "pipeline",
                "process_issue",
                "push",
                "review_mr"
            ]
        );
    }

    /// gitlab.read：預設全部可讀；執行中只取較嚴格的一方；不認得的值、空白或看不見的字元拒絕
    #[test]
    fn job_logs_setting() {
        let g = |mode: &str, exclude: &[&str]| GitlabConfig {
            read: ReadConfig {
                job_logs: mode.into(),
                exclude_jobs: exclude.iter().map(|s| s.to_string()).collect(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(GitlabConfig::default().read, g("all", &[]).read);
        for (a, b, want) in [
            (
                g("all", &["x"]),
                g("failed", &["deploy*"]),
                g("failed", &["x", "deploy*"]),
            ),
            (g("off", &[]), g("all", &[]), g("off", &[])),
            // 檔案被改成不認得的值：當成關閉
            (g("all", &[]), g("ALL", &[]), g("ALL", &[])),
        ] {
            assert_eq!(a.stricter(&b).read, want.read);
        }
        let long = "長".repeat(256);
        for bad in [
            g("", &[]),
            g("All", &[]),
            g("all", &[""]),
            g("all", &[" a"]),
            g("all", &["a\nb"]),
            g("all", &["a\u{202e}b"]),
            g("all", &[&long]),
            g("all", &["x"; 101]),
        ] {
            assert!(bad.check().is_err(), "{:?}", bad.read);
        }
        assert!(g("failed", &["部署 正式*", "deploy: [prod]"]).check().is_ok());
        assert!(Config::parse("[gitlab.read]\njobs = 1\n").is_err());
    }

    /// gitlab.read.images：預設只有信任的人貼的；執行中只取較嚴格的一方
    #[test]
    fn images_setting() {
        let g = |mode: &str| GitlabConfig {
            read: ReadConfig {
                images: mode.into(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(GitlabConfig::default().read, g("trusted").read);
        for (i, a) in IMAGE_MODES.iter().enumerate() {
            assert!(g(a).check().is_ok());
            for (j, b) in IMAGE_MODES.iter().enumerate() {
                assert_eq!(g(a).stricter(&g(b)).read.images, IMAGE_MODES[i.min(j)]);
            }
        }
        for bad in ["", "All", "true", "everyone"] {
            assert!(g(bad).check().is_err(), "{bad:?}");
            // 檔案被改成不認得的值：不會變成放行
            assert_eq!(g("all").stricter(&g(bad)).read.images, bad);
        }
    }

    #[test]
    fn defaults_and_engine_values() {
        let cfg = Config::parse("").unwrap();
        assert_eq!(cfg.engine, EnginePref::Auto);
        assert_eq!(cfg.agent.memory, "8g");
        assert_eq!(cfg.agent.image_max_age_days, 7);
        assert!(!cfg.db.enabled);
        assert_eq!(cfg.web.hostname, "uran.localhost");
        assert_eq!(Config::parse("engine = \"podman\"").unwrap().engine, EnginePref::Podman);
        assert_eq!(Config::parse("engine = \"docker\"").unwrap().engine, EnginePref::Docker);
    }

    /// `agent.memory` 需要單位且至少 512m (精確的換算值以手算驗證)
    #[test]
    fn agent_memory_needs_a_unit_and_a_minimum() {
        assert_eq!(size_bytes("512m"), Some(536_870_912));
        assert_eq!(size_bytes("524288k"), Some(536_870_912));
        assert_eq!(size_bytes("8g"), Some(8_589_934_592));
        assert_eq!(size_bytes("512"), None);
        assert_eq!(size_bytes("0"), None);
        assert_eq!(size_bytes("17179869184g"), None, "overflow");
        for good in ["512m", "524288k", "1g", "8g", "64g"] {
            let cfg = Config::parse(&format!("[agent]\nmemory = \"{good}\"")).unwrap();
            assert_eq!(cfg.agent.memory, good);
        }
    }

    #[test]
    fn rejects_unknown_fields_and_bad_values() {
        for bad in [
            "engine = \"Docker\"",
            "engin = \"docker\"",
            "[db]\nenable = true",
            "[agent]\nmemory = \"8x\"",
            "[agent]\nmemory = \"g\"",
            "[agent]\nmemory = \"0\"",
            "[agent]\nmemory = \"0g\"",
            "[agent]\nmemory = \"512\"",
            "[agent]\nmemory = \"8\"",
            "[agent]\nmemory = \"1m\"",
            "[agent]\nmemory = \"511m\"",
            "[agent]\nmemory = \"524287k\"",
            "[agent]\nmemory = \"8G\"",
            "[agent]\nmemory = \"8gg\"",
            "[agent]\nmemory = \"+8g\"",
            "[agent]\nmemory = \" 8g\"",
            "[agent]\nmemory = \"99999999999999999999g\"",
            "[agent]\nmemory = \"18014398509481984g\"",
            "[agent]\ncpus = \"-1\"",
            "[agent]\ncpus = \"1e3\"",
            "[agent]\ngit_user_name = \"a\\nb\"",
            "[agent]\ngit_user_name = \"${X}\"",
            "[agent]\nimage_max_age_days = 366",
            "[agent]\nimage_max_age_days = -1",
            "[agent]\nimage_max_age_days = 1.5",
            "[agent]\nimage_max_age_days = \"7\"",
            "[agent]\nimage_max_age_days = 4294967296",
            "[webhook]\nenabled = true",
            "[package]\ncargo = []",
            "[gitlab]\nurl = \"http://gitlab.example.com\"",
            "[gitlab]\nurl = \"https://gitlab.example.com/path\"",
            "[gitlab]\nurl = \"https://user@gitlab.example.com\"",
            "[gitlab]\nprojects = [0]",
            "[gitlab]\nauthors = [\"a b\"]",
            "[gitlab]\ntrusted_users = [\"a b\"]",
            "[gitlab]\nbranch_prefix = \"main\"",
            "[gitlab]\nbranch_prefix = \"Uran/\"",
            "[gitlab.mr]\nprojects = [\"noslash\"]",
            "[gitlab.mr]\nprojects = [\"a/../b\"]",
            "[gitlab.mr]\ngroups = [\"\"]",
            "[gitlab.mr]\nmode = \"all\"",
            "[gitlab.issue]\nallow_approve = true",
            "[gitlab]\npoll_interval = 5",
            "[gitlab]\ncomment_visibility = \"everyone\"",
            "[gitlab]\nenabled = true",
            "[gitlab]\ntoken = \"x\"",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn auto_was_removed() {
        // Auto 的設定由遷移 (2026121401_remove_auto) 刪除；目前格式的設定仍留著的視為錯誤
        let current = |t: &str| Config::from_current(t.parse().unwrap());
        assert!(current("[auto]\nduration_minutes = 30").is_err());
        assert!(current("[agents.main.auto]\nconcurrency = 1").is_err());
        assert!(Config::parse("[auto]\nduration_minutes = 30\n[agents.main.auto]\nconcurrency = 1").is_ok());
    }

    #[test]
    fn web_defaults_and_checks() {
        let cfg = Config::parse("").unwrap();
        assert_eq!(cfg.web, WebConfig::default());
        assert_eq!(
            (cfg.web.enabled, cfg.web.port, cfg.web.user.as_str()),
            (false, 1781, "uran")
        );
        assert_eq!(
            Config::parse("[web]\nenabled = true\nport = 8443\nuser = \"puck\"")
                .unwrap()
                .web
                .port,
            8443
        );
        for bad in [
            "[web]\nport = 443",
            "[web]\nport = 0",
            "[web]\nport = 70000",
            "[web]\nport = \"1781\"",
            "[web]\nuser = \"Puck\"",
            "[web]\nuser = \"ab\"",
            "[web]\nenabled = \"true\"",
            "[web]\nhost = \"0.0.0.0\"",
            "[web]\nidle_minutes = 4",
            "[web]\nidle_minutes = 481",
            "[web]\nmax_hours = 0",
            "[web]\nmax_hours = 73",
            "[web]\nmax_hours = -1",
            "[web]\nchat_minutes = 0",
            "[web]\ntext_app = \"Terminal\"",
            "[web]\ntext_app = \"\"",
            "[web]\nchat_minutes = 1441",
            "[web]\nchat_minutes = -300",
            "[web]\nchat_minutes = 300.5",
            "[web]\nchat_minutes = \"300\"",
            "[web]\nbackground_minutes = 1441",
            "[web]\nbackground_minutes = -1",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
        assert_eq!((cfg.web.idle_minutes, cfg.web.max_hours), (30, 12));
        let w = Config::parse("[web]\nidle_minutes = 480\nmax_hours = 72").unwrap().web;
        assert_eq!((w.idle_minutes, w.max_hours), (480, 72));
        let w = Config::parse("[web]\nidle_minutes = 5\nmax_hours = 1").unwrap().web;
        assert_eq!((w.idle_minutes, w.max_hours), (5, 1));
        // 背景工作：預設 10 分鐘，0 為不停止
        assert_eq!(cfg.web.background_minutes, 10);
        for v in [0, 1440] {
            let w = Config::parse(&format!("[web]\nbackground_minutes = {v}")).unwrap().web;
            assert_eq!(w.background_minutes, v);
        }
        // 對話的時限：預設 300 分鐘，1..=1440
        assert_eq!(cfg.web.chat_minutes, 300);
        for v in [1, 1440] {
            assert_eq!(
                Config::parse(&format!("[web]\nchat_minutes = {v}"))
                    .unwrap()
                    .web
                    .chat_minutes,
                v
            );
        }
    }

    #[test]
    fn image_max_age_days_bounds() {
        for (v, ok) in [
            (0, true),
            (1, true),
            (7, true),
            (365, true),
            (366, false),
            (u32::MAX, false),
        ] {
            let r = Config::parse(&format!("[agent]\nimage_max_age_days = {v}"));
            assert_eq!(r.is_ok(), ok, "{v}");
            if let Ok(cfg) = r {
                assert_eq!(cfg.agent.image_max_age_days, v);
            }
        }
        // 舊的 settings.toml (沒有這個欄位) 使用預設值
        assert_eq!(
            Config::parse("[agent]\nmemory = \"4g\"")
                .unwrap()
                .agent
                .image_max_age_days,
            7
        );
    }

    #[test]
    fn npm_min_age_days_bounds() {
        for (v, ok) in [
            (0, true),
            (1, true),
            (3, true),
            (365, true),
            (366, false),
            (u32::MAX, false),
        ] {
            let r = Config::parse(&format!("[agent]\nnpm_min_age_days = {v}"));
            assert_eq!(r.is_ok(), ok, "{v}");
            if let Ok(cfg) = r {
                assert_eq!(cfg.agent.npm_min_age_days, v);
            }
        }
        for bad in ["-1", "1.5", "\"3\"", "4294967296", "true"] {
            assert!(
                Config::parse(&format!("[agent]\nnpm_min_age_days = {bad}")).is_err(),
                "{bad}"
            );
        }
        // 舊的 settings.toml (沒有這個欄位) 使用預設的 3 天
        assert_eq!(
            Config::parse("[agent]\nmemory = \"4g\"")
                .unwrap()
                .agent
                .npm_min_age_days,
            3
        );
    }

    /// agent.decoy_locations：預設全部；只接受固定名稱；手動改壞時用全部 (偵測不減少)；decoys 關閉時為空
    #[test]
    fn decoy_locations_fail_closed() {
        let d = AgentConfig::default();
        assert_eq!(d.decoy_location_list(), DECOY_LOCATIONS);
        let mut a = d.clone();
        a.decoy_locations = vec!["root".into(), "system".into()];
        assert_eq!(a.decoy_location_list(), ["system", "root"]);
        a.decoy_locations = vec![];
        assert!(a.decoy_location_list().is_empty());
        for bad in [
            vec!["HOME".to_string()],
            vec!["home".into(), "home".into()],
            vec![" home".into()],
            vec!["/home".into()],
        ] {
            assert!(check_decoy_locations(&bad).is_err(), "{bad:?}");
            a.decoy_locations = bad;
            assert_eq!(a.decoy_location_list(), DECOY_LOCATIONS);
        }
        a.decoys = false;
        assert!(a.decoy_location_list().is_empty());
    }

    /// agent.lsp：只接受三個固定名稱 (位元組完全相等)；build arg 依固定順序；大小寫、空白、shell 字元、
    /// 路徑、重複一律拒絕；手動修改的錯誤值在使用前 (`lsp_arg`) 拒絕，session 參數為空 (fail closed)
    #[test]
    fn lsp_reject_bypasses() {
        let one = |items: &[&str]| {
            let list: Vec<String> = items.iter().map(|s| format!("{s:?}")).collect();
            Config::parse(&format!("[agent]\nlsp = [{}]", list.join(", ")))
                .and_then(|c| c.agent.lsp_arg().map(|a| (c, a)))
        };
        let (cfg, arg) = one(&["csharp", "typescript"]).unwrap();
        assert_eq!(arg, "typescript csharp");
        assert_eq!(cfg.agent.lsp_languages(true), ["typescript", "csharp"]);
        assert_eq!(cfg.agent.lsp_languages(false), ["typescript"]);
        assert_eq!(one(&["python"]).unwrap().1, "python");
        assert_eq!(one(&[]).unwrap().1, "");
        for bad in [
            &["TypeScript"][..],
            &["CSHARP"],
            &["c#"],
            &["csharp "],
            &[" python"],
            &["python;id"],
            &["python typescript"],
            &["../csharp"],
            &["/opt/uran/lsp/csharp"],
            &["ｃsharp"],
            &["csharp\u{0}"],
            &["rust"],
            &[""],
            &["python", "python"],
        ] {
            assert!(one(bad).is_err(), "{bad:?}");
        }
        let mut cfg = Config::default();
        cfg.agent.lsp = vec!["python".into(), "--evil".into()];
        assert!(cfg.agent.lsp_arg().is_err());
        assert!(cfg.agent.lsp_languages(true).is_empty());
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        assert!(cfg.save(&home).is_err(), "never saved");
        assert!(Config::parse("[agent]\nlsp = \"python\"").is_err());
        assert_eq!(AgentConfig::default().lsp_arg().unwrap(), "");
    }

    /// agent.apt_packages：名稱會成為 `apt-get install --` 的參數 (以 root 執行)，選項、版本、架構、
    /// shell 字元、大小寫變形一律拒絕；手動修改的 settings.toml 在使用前 (`apt_packages_arg`) 檢查
    #[test]
    fn apt_packages_reject_bypasses() {
        let parse = |list: &[String]| {
            let items: Vec<String> = list.iter().map(|p| format!("{p:?}")).collect();
            Config::parse(&format!("[agent]\napt_packages = [{}]", items.join(", ")))
                .and_then(|c| c.agent.apt_packages_arg().map(|_| c))
        };
        let one = |p: &str| parse(&[p.to_string()]);
        for good in [
            "ffmpeg",
            "imagemagick",
            "g++",
            "libc6-dev",
            "python3.12",
            "7zip",
            "xz-utils",
            "ab",
        ] {
            assert_eq!(one(good).unwrap().agent.apt_packages, [good], "{good}");
        }
        let max_name = "a".repeat(64);
        assert!(one(&max_name).is_ok());
        for bad in [
            "-oDpkg::Pre-Invoke::=id",
            "-o",
            "--allow-unauthenticated",
            "--force-yes",
            "-y",
            "foo;rm",
            "foo bar",
            "foo\tbar",
            "foo\n",
            "foo\nbar",
            "$(id)",
            "`id`",
            "${HOME}",
            "pkg=1.0",
            "pkg:amd64",
            "pkg/noble",
            "./local.deb",
            "../x",
            "/tmp/x.deb",
            "Ffmpeg",
            "FFMPEG",
            ".hidden",
            "+plus",
            "ca-certificates-",
            "a",
            "",
            "pkg'",
            "pkg\"",
            "pkg*",
            "pkg?",
            "ｆｆｍｐｅｇ",
            "pkg\u{0}",
            &"a".repeat(65),
        ] {
            assert!(one(bad).is_err(), "{bad:?}");
        }
        // 個數：0..=32；重複拒絕
        let n = |k: usize| (0..k).map(|i| format!("pkg{i}")).collect::<Vec<_>>();
        assert!(parse(&n(0)).is_ok());
        assert_eq!(parse(&n(32)).unwrap().agent.apt_packages.len(), 32);
        assert!(parse(&n(33)).is_err());
        assert!(parse(&["ffmpeg".into(), "jq".into(), "ffmpeg".into()]).is_err());
        // 型別錯誤 (字串而非清單) 也拒絕
        assert!(Config::parse("[agent]\napt_packages = \"ffmpeg\"").is_err());
        // 預設為空清單，build arg 為空字串
        assert_eq!(AgentConfig::default().apt_packages_arg().unwrap(), "");
        let mut cfg = Config::default();
        cfg.agent.apt_packages = vec!["ffmpeg".into(), "-oAPT::Get::AllowUnauthenticated=1".into()];
        assert!(cfg.agent.apt_packages_arg().is_err());
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        assert!(cfg.save(&home).is_err(), "never saved");
    }

    #[test]
    fn legacy_settings_are_accepted_and_dropped() {
        let old = "project_roots = [\"/Volumes/x\"]\n[job]\nmemory = \"4g\"\ncpus = \"2\"\n[worker]\ngitlab_url = \"https://gl.example\"\n[oberon]\nenabled = true\n[agent]\nmemory = \"4g\"\n";
        let cfg = Config::parse(old).unwrap();
        assert_eq!(cfg.agent.memory, "4g");
        let text = toml::to_string(&cfg).unwrap();
        for gone in ["project_roots", "[job]", "[worker]", "[oberon]", "gl.example"] {
            assert!(!text.contains(gone), "{gone} written back: {text}");
        }
    }

    #[test]
    fn gitlab_scopes_and_legacy_fields() {
        let cfg = Config::parse(
            "[gitlab]\nurl = \"https://gitlab.example.com\"\nprojects = [7]\nauthors = [\"alice\"]\nbot_username = \"bot\"\nenabled = true\nsince = \"2026-11-01T00:00:00Z\"",
        )
        .unwrap();
        assert_eq!(cfg.gitlab.trusted_users, ["alice"]);
        // 舊版 projects (數字) → mr／issue → 合併成一組範圍
        assert_eq!(cfg.gitlab.projects, [ProjectRef::Id(7)]);
        assert!(cfg.gitlab.allow.review_mr && cfg.gitlab.allow.process_issue);
        // 舊版沒有 label：維持關閉
        assert_eq!(
            (cfg.gitlab.mr.label.as_str(), cfg.gitlab.issue.label.as_str()),
            ("", "")
        );
        let text = toml::to_string(&cfg).unwrap();
        assert!(!text.contains("authors") && text.contains("trusted_users"), "{text}");
        assert_eq!(
            Config::from_current(toml::from_str(&text).unwrap()).unwrap(),
            cfg,
            "round trip"
        );
        let g = GitlabConfig {
            projects: vec![ProjectRef::Id(7), ProjectRef::Path("team/app".into())],
            groups: vec!["grp".into()],
            ..Default::default()
        };
        assert!(g.contains(7, "x/y"));
        assert!(g.contains(1, "Team/App"));
        assert!(g.contains(1, "grp/sub/p"));
        for (id, path) in [(1, "grpx/p"), (1, "grp"), (1, "team/app/x"), (7, "bad")] {
            assert!(!g.contains(id, path), "{id} {path}");
        }
        // 新設定的預設：label 開啟、能力都開；三態為 clone 等允許，approve、mr_update、push_ci、pipeline 詢問
        let d = GitlabConfig::default();
        assert_eq!((d.mr.label.as_str(), d.issue.label.as_str()), ("ai-review", "ai-task"));
        assert!(d.allow.entries().iter().all(|(_, on)| *on));
        let perm = |n: &str| d.permission(n);
        for allow in ["clone", "push", "create_mr", "comment", "issue_update", "claim"] {
            assert_eq!(perm(allow), Permission::Allow, "{allow}");
        }
        for ask in ["approve", "mr_update", "push_ci", "pipeline"] {
            assert_eq!(perm(ask), Permission::Ask, "{ask}");
        }
        for deny in ["", "Clone", "push ", "unknown"] {
            assert_eq!(perm(deny), Permission::Deny, "{deny:?}");
        }
        let mut off = d.clone();
        off.allow.push = false;
        assert_eq!(
            (off.permission("push"), off.permission("create_mr")),
            (Permission::Deny, Permission::Deny)
        );
        // create_mr 需要 push
        let mut g = GitlabConfig::default();
        g.allow.push = false;
        assert!(g.check().unwrap_err().0.contains("create_mr needs allow.push"));
        g.allow.create_mr = false;
        assert!(g.check().is_ok());
        // 只設 [gitlab.mr] 的其他欄位時，label 仍是 MR 的預設
        let c = Config::parse(
            "[gitlab.mr]
allow_untrusted_creators = true
",
        )
        .unwrap();
        assert_eq!(c.gitlab.mr.label, "ai-review");
        // 啟用時必須有範圍
        assert!(Config::parse("[gitlab]\nurl = \"https://gitlab.example.com\"\ntrusted_users = [\"a\"]\nbot_username = \"b\"\nenabled = true").is_err());
    }

    /// 觸發者與信任的使用者分開：觸發只看觸發者；內容可信 = 觸發者 ∪ 信任的使用者。
    /// 只差 ASCII 大小寫視為同一人，外觀相近的字元是不同的人；類型的名單設為空時這一類沒有人能觸發
    #[test]
    fn triggers_are_separate_from_trusted_users() {
        let mut g = GitlabConfig {
            trusted_users: vec!["carol".into()],
            ..Default::default()
        };
        // 預設沒有人能觸發 (fail closed)
        assert!(g.trigger_list("mr").is_empty() && !g.can_trigger("mr", "carol"));
        assert!(g.trusted_for("mr", "carol"), "trusted content, not a trigger");
        g.trigger_users = vec!["alice".into()];
        assert!(g.can_trigger("mr", "ALICE") && g.can_trigger("issue", "Alice"));
        assert!(g.trusted_for("issue", "alice"), "a trigger's text is trusted too");
        for other in ["carol", "a1ice", "\u{0430}lice", "alice ", "alice\u{200b}", ""] {
            assert!(!g.can_trigger("mr", other), "{other:?}");
        }
        assert!(!g.can_trigger("unknown", "alice") && !g.trusted_for("unknown", "carol"));
        // 類型自己的名單：取代全域；空清單為這一類沒有人
        g.mr.trigger_users = Some(vec![]);
        assert!(!g.can_trigger("mr", "alice") && g.can_trigger("issue", "alice"));
        assert!(!g.trusted_for("mr", "alice"), "no longer a trigger for MRs");
        g.issue.trigger_users = Some(vec!["Dave".into(), "ALICE".into()]);
        assert!(g.can_trigger("issue", "dave") && g.can_trigger("issue", "alice"));
        assert_eq!(g.content_trusted("issue"), ["Dave", "ALICE", "carol"]);
        g.issue.trusted_users = Some(vec!["dave".into(), "erin".into()]);
        assert_eq!(g.content_trusted("issue"), ["Dave", "ALICE", "erin"]);
        // 執行中的 daemon：觸發者的增加要重啟才生效，移除立即生效
        let start = GitlabConfig {
            trigger_users: vec!["alice".into()],
            ..Default::default()
        };
        let mut wide = start.clone();
        wide.trigger_users.push("mallory".into());
        wide.mr.trigger_users = Some(vec!["alice".into(), "mallory".into()]);
        let s = start.stricter(&wide);
        assert!(!s.can_trigger("mr", "mallory") && !s.can_trigger("issue", "mallory") && s.can_trigger("mr", "alice"));
        let mut none = start.clone();
        none.issue.trigger_users = Some(vec![]);
        let s = start.stricter(&none);
        assert!(!s.can_trigger("issue", "alice") && s.can_trigger("mr", "alice"));
        // 啟用時不需要觸發者或信任的使用者 (沒有人能觸發，只能從主機或 WebUI 建任務)
        let on = GitlabConfig {
            enabled: true,
            url: "https://gitlab.example.com".into(),
            bot_username: "bot".into(),
            groups: vec!["team".into()],
            ..Default::default()
        };
        assert!(on.check().is_ok());
    }

    #[test]
    fn gitlab_list_and_interval_bounds() {
        let base = || GitlabConfig {
            url: "https://gitlab.example.com".into(),
            trusted_users: vec!["a".into()],
            bot_username: "bot".into(),
            ..Default::default()
        };
        let names = |n: usize| (0..n).map(|i| format!("u{i}")).collect::<Vec<_>>();
        // trusted_users、trigger_users 與類型自己的名單：各 0..=100
        for (n, ok) in [(0, true), (100, true), (101, false)] {
            let mut g = base();
            g.trusted_users = names(n);
            assert_eq!(g.check().is_ok(), ok, "trusted_users {n}");
            let mut g = base();
            g.trigger_users = names(n);
            assert_eq!(g.check().is_ok(), ok, "trigger_users {n}");
            let mut g = base();
            g.mr.trigger_users = Some(names(n));
            assert_eq!(g.check().is_ok(), ok, "mr.trigger_users {n}");
            let mut g = base();
            g.issue.trigger_users = Some(names(n));
            assert_eq!(g.check().is_ok(), ok, "issue.trigger_users {n}");
        }
        for bad in ["a b", "a<b", "", "@alice"] {
            let mut g = base();
            g.trigger_users = vec![bad.into()];
            assert!(g.check().is_err(), "{bad:?}");
            let mut g = base();
            g.mr.trigger_users = Some(vec![bad.into()]);
            assert!(g.check().is_err(), "{bad:?}");
        }
        // projects、groups：各 0..=100
        for (n, ok) in [(0, true), (100, true), (101, false)] {
            let mut g = base();
            g.projects = (1..=n as u64).map(ProjectRef::Id).collect();
            assert_eq!(g.check().is_ok(), ok, "projects {n}");
            let mut g = base();
            g.groups = names(n);
            assert_eq!(g.check().is_ok(), ok, "groups {n}");
        }
        // 專案 id 必須是正數
        let mut g = base();
        g.projects = vec![ProjectRef::Id(0)];
        assert!(g.check().is_err());
        // mirror_retention_days：0..=3650 天 (0 為不自動刪除)
        for (days, ok) in [(0, true), (30, true), (3650, true), (3651, false)] {
            let mut g = base();
            g.mirror_retention_days = days;
            assert_eq!(g.check().is_ok(), ok, "mirror_retention_days {days}");
        }
        // poll_interval：60..=3600 秒
        for (secs, ok) in [(0, false), (59, false), (60, true), (3600, true), (3601, false)] {
            let mut g = base();
            g.poll_interval = secs;
            assert_eq!(g.check().is_ok(), ok, "poll_interval {secs}");
        }
        // username 與路徑：1..=255 bytes
        assert!(!valid_gitlab_username(""));
        assert!(valid_gitlab_username(&"a".repeat(255)));
        assert!(!valid_gitlab_username(&"a".repeat(256)));
        assert!(!valid_gitlab_username("名"));
        let path = |n: usize| format!("g/{}", "p".repeat(n - 2));
        assert!(valid_gitlab_path(&path(255), 2));
        assert!(!valid_gitlab_path(&path(256), 2));
        assert!(!valid_gitlab_path("only", 2), "project needs 2 segments");
        for ok in ["g/.github", ".g/.claude", "g/..x", "g/x.git"] {
            assert!(valid_gitlab_path(ok, 2), "{ok}");
        }
        for bad in [
            "g/.", "g/..", "../g/p", "g/../p", "g/...", "g/.git", "g/.GIT", ".Git/p", "g/.x.git", "g/-p", "g/.p/",
            "g/%2e%2e", "g\\.p/x",
        ] {
            assert!(!valid_gitlab_path(bad, 2), "{bad}");
        }
        // 本機的資料夾：與 oberon 的 `local_project_path` 相同
        assert_eq!(local_project_path("g/sub/app.x"), "g/sub/app.x");
        assert_eq!(local_project_path(".g/.Claude/..x"), "-.g/-.Claude/-..x");
        assert!(valid_gitlab_path("only", 1), "group needs 1");
        // branch_prefix：1..=64，必須以 / 或 - 結尾
        assert!(!valid_branch_prefix(""));
        assert!(valid_branch_prefix(&format!("{}/", "a".repeat(63))));
        assert!(!valid_branch_prefix(&format!("{}/", "a".repeat(64))));
        assert!(!valid_branch_prefix("uran"));
    }

    /// 轉送不可佔用 WebUI 的 port (兩個方向：轉送設成 web.port、web.port 改成已轉送的 port)
    #[test]
    fn forwards_cannot_take_the_webui_port() {
        let mut cfg = Config::default();
        let web = cfg.web.port;
        cfg.environments.entry("default".into()).or_default().forwards = vec![3000.into()];
        assert!(cfg.check().is_ok());
        cfg.environments.get_mut("default").unwrap().forwards.push(web.into());
        assert!(cfg.check().unwrap_err().0.contains("web.port"));
        cfg.environments.get_mut("default").unwrap().forwards = vec![3000.into()];
        cfg.web.port = 3000;
        assert!(cfg.check().unwrap_err().0.contains("web.port"));
    }

    /// HTTPS 轉送：名稱是單一層的小寫標籤、不與 WebUI 的網域重疊；`web.dev_port` 有 HTTPS 轉送時才不可另有用途
    #[test]
    fn https_forwards_are_checked() {
        use crate::agents;
        let with = |host: &str| {
            let mut cfg = Config::default();
            cfg.environments.entry("default".into()).or_default().forwards =
                vec![agents::PermanentForward::new(5173, Some(host))];
            cfg
        };
        assert_eq!(Config::default().web.dev_port, 1782);
        for ok in ["app", "my-api-2", "a"] {
            with(ok).check().unwrap();
        }
        for bad in [
            "",
            "App",
            "a.b",
            "-a",
            "a-",
            "a_b",
            "xn--a",
            "a b",
            "a:80",
            "a/b",
            "é",
            "*",
            "a\n",
            "app.localhost",
            &"a".repeat(64),
        ] {
            assert!(with(bad).check().is_err(), "{bad:?}");
        }
        // WebUI 的網域與它的上層：瀏覽器會視為同一個網站
        for (hostname, name, ok) in [
            ("uran.localhost", "uran", false),
            ("a.uran.localhost", "uran", false),
            ("a.uran.localhost", "a", true),
            ("localhost", "localhost", true),
            ("uran.localhost", "uran2", true),
        ] {
            let mut cfg = with(name);
            cfg.web.hostname = hostname.into();
            assert_eq!(cfg.check().is_ok(), ok, "{hostname} {name}");
        }
        // port：沒有 HTTPS 轉送時不檢查 (升級前的設定)
        let set: [fn(&mut Config); 3] = [
            |c| c.web.port = 1782,
            |c| c.db.forward = Some(1782),
            |c| {
                c.environments
                    .entry("default".into())
                    .or_default()
                    .forwards
                    .push(1782.into())
            },
        ];
        for f in set {
            let mut cfg = Config::default();
            f(&mut cfg);
            cfg.check().unwrap();
            let mut cfg = with("app");
            f(&mut cfg);
            assert!(cfg.check().unwrap_err().0.contains("web.dev_port"));
            cfg.web.dev_port = 1790;
            cfg.check().unwrap();
        }
        let mut cfg = Config::default();
        cfg.web.dev_port = 443;
        assert!(cfg.check().is_err());
        // settings.toml：兩種寫法原樣保留；型別混淆與未知欄位拒絕
        let text = "forwards = [3000, { port = 5173, host = \"app\" }]";
        let e: agents::EnvironmentConfig = toml::from_str(text).unwrap();
        assert_eq!(
            e.forwards,
            [3000.into(), agents::PermanentForward::new(5173, Some("app"))]
        );
        assert_eq!(
            toml::from_str::<agents::EnvironmentConfig>(&toml::to_string(&e).unwrap()).unwrap(),
            e
        );
        for bad in [
            "forwards = [{ port = 5173 }]",
            "forwards = [{ host = \"app\" }]",
            "forwards = [{ port = 70000, host = \"app\" }]",
            "forwards = [{ port = 5173, host = \"app\", target = \"10.0.0.1\" }]",
            "forwards = [\"app\"]",
        ] {
            assert!(toml::from_str::<agents::EnvironmentConfig>(bad).is_err(), "{bad}");
        }
    }

    /// db 的永久轉送：預設無 (不寫進 settings.toml)；1024 以上、不佔用 WebUI 與 Environment 的轉送
    #[test]
    fn db_forward_is_off_by_default_and_checked() {
        let mut cfg = Config::default();
        assert_eq!(cfg.db.forward, None);
        assert!(!toml::to_string(&cfg).unwrap().contains("forward"));
        cfg.db.forward = Some(15432);
        assert!(cfg.check().is_ok());
        for bad in [0, 22, 1023, cfg.web.port] {
            cfg.db.forward = Some(bad);
            assert!(cfg.check().is_err(), "{bad}");
        }
        cfg.environments.entry("default".into()).or_default().forwards = vec![15432.into()];
        cfg.db.forward = Some(15432);
        assert!(cfg.check().unwrap_err().0.contains("environment default"));
        // 型別混淆：字串、負數、超出範圍、未知欄位
        for bad in [
            "forward = \"15432\"",
            "forward = -1",
            "forward = 70000",
            "forwards = [15432]",
        ] {
            assert!(toml::from_str::<DbConfig>(bad).is_err(), "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn save_and_load_round_trip_with_private_file() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        assert_eq!(Config::load(&home).unwrap(), Config::default());
        let mut cfg = Config {
            network: Some(vec!["example.com".into()]),
            ..Default::default()
        };
        cfg.package.npm.push("react".into());
        cfg.db.enabled = true;
        cfg.save(&home).unwrap();
        assert_eq!(Config::load(&home).unwrap(), cfg);
        let p = home.path(home::SETTINGS);
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Config::load(&home).is_err(), "world-readable settings refused");
    }

    /// 舊版設定：讀取時遷移、備份原檔 (0600) 後寫回；寫回後不再遷移；比 binary 新的版本拒絕
    /// 遷移寫回時舊的 `settings.toml.bak-*` 只留最新的 3 個
    #[test]
    fn old_settings_backups_are_capped() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        for ms in [1, 2, 3, 4] {
            home::write_new_private(&home.path(format!("settings.toml.bak-{ms}")), b"x").unwrap();
        }
        home::write_atomic(&home.path(home::SETTINGS), b"project_roots = [\"/x\"]\n").unwrap();
        Config::load(&home).unwrap();
        let mut names: Vec<String> = std::fs::read_dir(&home.root)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("settings.toml.bak-"))
            .collect();
        names.sort();
        assert_eq!(names.len(), 3, "{names:?}");
        assert!(
            names.contains(&"settings.toml.bak-4".to_string()) && names.contains(&"settings.toml.bak-3".to_string())
        );
        assert!(!names.contains(&"settings.toml.bak-1".to_string()));
    }

    #[test]
    fn old_settings_are_migrated_with_a_backup() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        let p = home.path(home::SETTINGS);
        let old = "project_roots = [\"/x\"]\n[agent]\nmemory = \"4g\"\n";
        home::write_atomic(&p, old.as_bytes()).unwrap();
        let cfg = Config::load(&home).unwrap();
        assert_eq!(cfg.agent.memory, "4g");
        let text = std::fs::read_to_string(&p).unwrap();
        let version = format!("{} = {}", crate::migrations::VERSION_KEY, crate::migrations::latest());
        assert!(text.contains(&version) && !text.contains("project_roots"), "{text}");
        let backups: Vec<_> = std::fs::read_dir(&home.root)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("settings.toml.bak-"))
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(std::fs::read_to_string(backups[0].path()).unwrap(), old);
        assert_eq!(backups[0].metadata().unwrap().permissions().mode() & 0o777, 0o600);
        // 已是最新：不再寫回、不再備份
        assert_eq!(Config::load(&home).unwrap(), cfg);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), text);
        // 存檔一律寫最新版本
        cfg.save(&home).unwrap();
        assert!(std::fs::read_to_string(&p).unwrap().contains(&version));
        // 比 binary 新：拒絕 (不猜格式)
        let newer = format!(
            "{} = {}\n",
            crate::migrations::VERSION_KEY,
            crate::migrations::latest() + 1
        );
        home::write_atomic(&p, newer.as_bytes()).unwrap();
        assert!(Config::load(&home).unwrap_err().0.contains("newer than this uran"));
    }

    /// `web.hostname` 的遷移看資料目錄的自備憑證檔：有任一個檔 (含 symlink) 時維持 `localhost`
    #[test]
    fn web_hostname_migration_sees_the_custom_certificate() {
        let old = "config_version = 2026120501\n[web]\nhostname = \"localhost\"\n";
        for (files, want) in [
            (&[][..], "uran.localhost"),
            (&["web-custom.crt"][..], "localhost"),
            (&["web-custom.key"][..], "localhost"),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let home = Home::open_at(&tmp.path().join("u")).unwrap();
            let dir = home.path(crate::tls::DIR);
            std::fs::create_dir_all(&dir).unwrap();
            for f in files {
                std::os::unix::fs::symlink("/nonexistent", dir.join(f)).unwrap();
            }
            home::write_atomic(&home.path(home::SETTINGS), old.as_bytes()).unwrap();
            assert_eq!(Config::load(&home).unwrap().web.hostname, want, "{files:?}");
        }
    }

    /// 等待確認的遷移：這次讀取的設定不可存檔 (存了會把 fail closed 的狀態寫回、丟掉原本的設定)
    #[test]
    fn pending_migration_blocks_saving() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        let cfg = Config {
            pending_migration: Some(crate::migrations::Pending {
                id: 1,
                name: "x",
                reason: "widens".into(),
            }),
            ..Default::default()
        };
        assert!(cfg.save(&home).unwrap_err().0.contains("uran config migrate --yes"));
        assert!(!home.path(home::SETTINGS).exists());
    }

    /// 錯誤訊息說明規則並指出不合格的那一項
    #[test]
    fn errors_name_the_rule_and_the_bad_entry() {
        let agent = |f: fn(&mut Config)| {
            let mut c = Config::default();
            f(&mut c);
            c.check().unwrap_err().0
        };
        assert!(agent(|c| c.agent.cpus = "2000".into()).contains("at most 1024"));
        let e = agent(|c| c.agent.git_user_name = "a$b".into());
        assert!(e.contains("without $") && e.contains("\"a$b\""), "{e}");
        let gitlab = |f: fn(&mut GitlabConfig)| {
            let mut c = GitlabConfig::default();
            f(&mut c);
            c.check().unwrap_err().0
        };
        for (e, rule, item) in [
            (
                gitlab(|c| c.bot_username = "my bot".into()),
                "letters, digits",
                "\"my bot\"",
            ),
            (
                gitlab(|c| c.projects = vec![ProjectRef::Path("g/p".into()), ProjectRef::Path("solo".into())]),
                "group/project paths",
                "\"solo\"",
            ),
            (
                gitlab(|c| c.groups = vec!["g".into(), "a//b".into()]),
                "group paths",
                "\"a//b\"",
            ),
            (
                gitlab(|c| c.exclude.groups = vec!["-x".into()]),
                "exclude.groups",
                "\"-x\"",
            ),
            (
                gitlab(|c| c.exclude.projects = vec![ProjectRef::Id(0)]),
                "exclude.projects",
                ": 0",
            ),
            (
                gitlab(|c| c.force_push_branches = vec!["ok/*".into(), "a b".into()]),
                "branch patterns",
                "\"a b\"",
            ),
            (
                gitlab(|c| c.extra_branch_prefixes = vec!["fix/".into(), "Feat/".into()]),
                "lowercase",
                "\"Feat/\"",
            ),
        ] {
            assert!(e.contains(rule) && e.contains(item), "{e}");
        }
    }
}

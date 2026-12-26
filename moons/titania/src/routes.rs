//! 路徑與 method 的白名單 (docs/web/api.md「前端 API」)。路徑以未解碼的原樣比對。

use axum::http::Method;
use std::borrow::Cow;

use uran_web_proto::agents::Name;
use uran_web_proto::wire::Id;

use crate::checks::decimal;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Login,
    Logout,
    Session,
    Overview,
    Agents,
    /// 加入的主機與連線狀態 (`docs/hosts.md`)
    Hosts,
    HostPort,
    HostServers,
    HostServerStop,
    HostEgress,
    FollowDrop,
    Tasks,
    AddTask,
    CancelTask(Id),
    RequeueTask(Id),
    ReopenTask(Id),
    Approvals,
    Notices,
    Decide(Id, bool),
    Audit,
    Network,
    NetworkAllow,
    NetworkRemove,
    NetworkPause,
    Packages,
    PackagesAllow,
    PackagesRemove,
    PackagesPause,
    PackagesInfo,
    Secrets,
    Access,
    SecretsSet,
    /// 把這台已存的 Secret 送到加入的主機
    SecretsCopy,
    Config,
    ConfigSave,
    ConfigCheck,
    Terms,
    ConfigCancel,
    Version,
    CspReport,
    System,
    AgentsUsage,
    TaskEvents(Id),
    /// MR 任務：bot 的 draft note (列出、全部送出、刪除一則)
    TaskDrafts(Id),
    TaskDraftPublish(Id),
    TaskDraftDelete(Id),
    /// agent 提出的回覆 (`propose_reply`) 的內容
    ApprovalReply(Id),
    /// 核准的完整摘要與要送出的全文
    ApprovalText(Id),
    Auto,
    AgentDetail,
    AgentSave,
    AgentFile,
    Environments,
    EnvironmentSave,
    EnvironmentDelete,
    AgentDelete,
    /// 移除一則核准的檢討
    AgentLessonRemove,
    AgentMemories,
    AgentMemory,
    AgentMemorySave,
    AgentMemoryDelete,
    AgentMemoryBackup,
    EnvironmentRename,
    AgentRename,
    TaskMr,
    TaskDispatch,
    TaskTransfer,
    TaskAnswer,
    Mirrors,
    Claude,
    ClaudeSave,
    ClaudeAdd,
    ClaudeAddConfirm,
    ClaudeRemove,
    ClaudeUpdate,
    MarketAdd,
    MarketRemove,
    MarketBrowse,
    /// SSH 登入：抓取 host key、產生並加入 key、移除
    SshScan,
    SshAdd,
    SshEdit,
    SshRemove,
    SshPause,
    EnvSecretsSet,
    EnvSecretsUnset,
    EnvSecretsPause,
    EnvSecretFileSet,
    EnvSecretFileUnset,
    EnvSecretFilesPause,
    EnvSecretFileInspect,
    McpAdd,
    McpRemove,
    EnvClaudeSave,
    EnvClaudeEdit,
    EnvClaudeEditStop,
    EnvClaudeReview,
    EnvComponentsSave,
    EnvComponentVersions,
    EnvComponentsCheck,
    SystemApply,
    SystemUpdateClaude,
    SystemRestart,
    SystemRestartStatus,
    Forwards,
    ForwardPorts,
    ForwardStart,
    ForwardDb,
    ForwardStop,
    AuditSummary,
    AuditRecords,
    AuditHost,
    Pending,
    Logs,
    Learn,
    LearnStart,
    LearnStop,
    LearnReview,
    LearnApply,
    /// 總覽：訂閱配額、彙總、解除誘餌檔的鎖
    Quota,
    Dashboard,
    Usage,
    UsageSession,
    DecoyAck,
    /// 對話 (`docs/web/chats.md`)：清單、事件、變更、開始、送出、停止、結束、回答權限詢問
    Chats,
    ChatsEvents,
    ChatsDiff,
    AgentRemoteChat,
    ChatsImage,
    ChatsFile,
    ChatsFiles,
    ChatsFileOpen,
    ChatsBrowser,
    ChatsJobs,
    ChatsJobLog,
    ChatsJobStop,
    ChatsBrowserHold,
    ChatsBrowserGo,
    ChatsBrowserElements,
    ChatsArtifacts,
    ChatsArtifact,
    ChatsArtifactOpen,
    ChatsBrowserInput,
    ChatsThreads,
    ChatsStart,
    ChatsSend,
    ChatsStop,
    ChatsResumeNow,
    ChatsResumeCancel,
    ChatsUnsend,
    ChatsClose,
    ChatsReopen,
    ChatsRename,
    ChatsModel,
    ChatsUnqueue,
    ChatsSendNow,
    ChatsCommands,
    ChatsUpload,
    ChatsUploadRead,
    ChatsPermit,
    /// 流程 (`docs/web/flows.md`)：清單、一個流程、一次執行、儲存、刪除、開始、執行的動作
    Flows,
    FlowsGet,
    FlowsRun,
    FlowsSave,
    FlowsRemove,
    FlowsVersions,
    FlowsRestore,
    FlowsStart,
    FlowsAct,
    Lobby,
    LobbySend,
    LobbyAct,
    /// 排程 (`docs/web/schedules.md`)：清單、新增與修改、暫停等動作
    Schedules,
    SchedulesSave,
    SchedulesAct,
    /// 追認 (`docs/web/confirmations.md`)：清單、同意等動作、修改
    Confirmations,
    RestoredDecide,
    Restored,
    Memories,
    MemoriesDecide,
    /// PostgreSQL 的一主一備 (`docs/hosts.md`「資料庫」)
    DbPair,
    DbPairAct,
    ConfirmationsAct,
    ConfirmationsContext,
    ConfirmationsChange,
    /// 送出前的審核 (`docs/web/reviews.md`)：清單、決定、送出
    Reviews,
    ReviewsContext,
    ReviewsDecide,
    ReviewsSubmit,
    /// 私有套件 registry：清單 (GET)、新增 (同一路徑的 POST)、移除、順序
    Upstreams,
    UpstreamsAdd,
    UpstreamsRemove,
    UpstreamsOrder,
    /// redirect 到公有 registry 時的處理
    UpstreamsRedirect,
    UpstreamsCredential,
    Permissions,
    PermissionsSet,
    ToolScan,
    ToolScanSave,
    ToolScanRemove,
    ToolScanRelease,
    ToolScanTry,
    /// 刪除 Agent 登記的 repo
    ReposRemove,
    MirrorsDelete,
    Cleanup,
    CleanupRun,
    /// 等待確認的設定遷移、套用
    Migrations,
    MigrationsApply,
    /// 這個帳號的 session (titania 自己處理，不經 core)
    Sessions,
    SessionsRevoke,
    /// GitLab 頁 (`docs/web/gitlab.md`)：清單、詳細、我的 GitLab、追蹤的項目 (GET) 與追蹤、取消 (同一路徑的 POST)、更新、記下開啟
    GitLabList,
    GitLabItem,
    /// 專案可用的 milestone
    GitLabMilestones,
    GitLabMine,
    GitLabWatchList,
    GitLabWatch,
    GitLabUpdate,
    GitLabSeen,
    /// 即時更新 (SSE)：訂閱 [`Route::streamable`] 的 GET API
    Stream,
    /// `/assets/*` 與根目錄的固定檔案 (`page::ROOT_FILES`)
    Asset,
    /// 其他 GET 路徑：前端路由，回 index.html
    Index,
}

/// `/api` 與 `/api/*`
pub fn is_api(path: &str) -> bool {
    path == "/api" || path.starts_with("/api/")
}

/// API body 上限
pub const SMALL_BODY: usize = 4 * 1024;
/// 新增任務：標題 200 字元 + 內文 65536 bytes (換行跳脫成 `\n` 時最多兩倍)
pub const TASK_BODY: usize = 192 * 1024;
pub const CSP_BODY: usize = 8 * 1024;
/// Secret：值 4095 bytes + 名稱與 JSON (跳脫後最多約兩倍)
pub const SECRET_BODY: usize = 8 * 1024;
/// 給 agent 的 secret：值與說明
pub const ENV_SECRET_BODY: usize = 12 * 1024;
/// 給 agent 的機密檔案：64 KiB (base64 約 86 KiB) 與最多 400 個 key
pub const ENV_SECRET_FILE_BODY: usize = 192 * 1024;
/// 儲存設定：最多 64 個鍵，清單最多 100 項
pub const CONFIG_BODY: usize = 64 * 1024;
/// 學習模式的勾選：最多 500 個套件 (名稱最長 254 bytes)
pub const LEARN_BODY: usize = 160 * 1024;
/// Agent 的 CLAUDE.md、Tool 權限 (64 KB，跳脫後最多約兩倍)、MR 指定的內文
pub const DOCUMENT_BODY: usize = 192 * 1024;
/// 批次分派：50 項 (專案最長 255 bytes) 與內文 16 KiB (跳脫後最多約兩倍)
pub const DISPATCH_BODY: usize = 64 * 1024;
/// 流程：30 個步驟，每個 4 KiB 的文字 (跳脫後最多約兩倍) 加上名稱、Agent、結果與連線
pub const FLOW_BODY: usize = 320 * 1024;
/// Environment：4 個清單各最多 500 項 (每項 ≤ 254 bytes) 與 CLAUDE.md
pub const ENVIRONMENT_BODY: usize = 1024 * 1024;
/// 上傳檔案的一段
pub const UPLOAD_BODY: usize = 704 * 1024;
/// 使用者層級的 CLAUDE.md、settings.json (256 KB)
pub const CLAUDE_BODY: usize = 640 * 1024;
/// Agent 的設定：最多 20 條規則 (每條 200 個專案或群組)
pub const AGENT_BODY: usize = 256 * 1024;

impl Route {
    pub fn method(self) -> Method {
        use Route::*;
        match self {
            Login | Logout | AddTask | CancelTask(_) | RequeueTask(_) | ReopenTask(_) | Decide(..) | NetworkAllow
            | NetworkRemove | NetworkPause | PackagesAllow | PackagesRemove | PackagesPause | CspReport
            | SecretsSet | SecretsCopy | ConfigSave | ConfigCheck | ConfigCancel | AgentSave | AgentFile
            | EnvironmentSave | EnvironmentDelete | AgentDelete | AgentLessonRemove | AgentMemorySave
            | AgentMemoryDelete | AgentMemoryBackup | EnvironmentRename | AgentRename | TaskMr | TaskDispatch
            | TaskTransfer | TaskAnswer | ClaudeSave | ClaudeAdd | ClaudeAddConfirm | ClaudeRemove | ClaudeUpdate
            | MarketAdd | MarketRemove | MarketBrowse | EnvClaudeSave | EnvClaudeEdit | EnvClaudeEditStop
            | EnvClaudeReview | SystemApply | ForwardStart | ForwardDb | ForwardStop | HostPort | FollowDrop
            | LearnStart | LearnStop | LearnApply | DecoyAck | SessionsRevoke | Stream | TaskDraftPublish(_)
            | TaskDraftDelete(_) | ChatsStart | ChatsSend | ChatsBrowserHold | ChatsBrowserInput | ChatsBrowserGo
            | ChatsBrowserElements | ChatsJobStop | ChatsStop | ChatsClose | ChatsReopen | ChatsRename | ChatsModel
            | ChatsUnqueue | ChatsSendNow | ChatsUpload | ChatsPermit | UpstreamsAdd | UpstreamsRemove
            | UpstreamsOrder | UpstreamsRedirect | UpstreamsCredential | PermissionsSet | ToolScanSave
            | ToolScanRemove | ToolScanRelease | ToolScanTry | ReposRemove | MirrorsDelete | CleanupRun
            | MigrationsApply | GitLabWatch | GitLabUpdate | GitLabSeen | SchedulesSave | SchedulesAct | SshScan
            | FlowsSave | FlowsRemove | FlowsRestore | FlowsStart | FlowsAct | LobbySend | LobbyAct | SshAdd
            | SshEdit | SshRemove | SshPause | EnvSecretsSet | EnvSecretsUnset | EnvSecretFileSet
            | EnvSecretFileUnset | EnvSecretsPause | EnvSecretFilesPause | EnvSecretFileInspect | McpAdd
            | McpRemove | SystemRestart | EnvComponentsSave | EnvComponentVersions | PackagesInfo
            | EnvComponentsCheck | RestoredDecide | ConfirmationsAct | ConfirmationsChange | ReviewsDecide
            | ReviewsSubmit | ChatsResumeNow | ChatsResumeCancel | SystemUpdateClaude | HostServerStop | HostEgress
            | ChatsFiles | ChatsFileOpen | ChatsArtifactOpen | ChatsUnsend | MemoriesDecide | DbPairAct => Method::POST,
            _ => Method::GET,
        }
    }

    /// 需要 session cookie 與 `X-Uran-CSRF` 兩者 (GET 也一樣)：登入本身、瀏覽器送的 CSP 報告、頁面與靜態檔以外的全部。
    /// cookie 不分 port，會被送到 localhost 的其他伺服器；只有 cookie 時一律拒絕。
    pub fn needs_session(self) -> bool {
        !matches!(self, Route::Login | Route::CspReport | Route::Asset | Route::Index)
    }

    pub fn body_limit(self) -> usize {
        match self {
            Route::AddTask => TASK_BODY,
            Route::CspReport => CSP_BODY,
            Route::SecretsSet => SECRET_BODY,
            // 值 4095 bytes 與說明 200 字元 (跳脫後)
            Route::EnvSecretsSet => ENV_SECRET_BODY,
            Route::EnvSecretFileSet | Route::EnvSecretFileInspect => ENV_SECRET_FILE_BODY,
            // 貼上的私鑰 5 KiB (換行跳脫後)
            Route::SshEdit => SECRET_BODY,
            Route::ConfigSave | Route::ConfigCheck | Route::ChatsFiles => CONFIG_BODY,
            // 批次移除套件：同學習模式的勾選，最多 500 筆
            Route::LearnApply
            | Route::PackagesRemove
            | Route::PackagesPause
            | Route::NetworkPause
            | Route::PermissionsSet
            | Route::ToolScanSave
            | Route::ToolScanTry => LEARN_BODY,
            Route::AgentFile | Route::AgentMemorySave | Route::TaskMr | Route::TaskAnswer => DOCUMENT_BODY,
            // 批次分派：50 項 (專案最長 255) 與 16 KiB 的內文
            Route::TaskDispatch => DISPATCH_BODY,
            // 對話的文字 64 KiB (跳脫後最多約兩倍)
            Route::ChatsStart | Route::ChatsSend | Route::LobbySend => DOCUMENT_BODY,
            // 64 個操作，文字 2000 字
            Route::ChatsBrowserInput => CONFIG_BODY,
            // 排程的文字 8 KiB
            Route::SchedulesSave => DISPATCH_BODY,
            Route::FlowsSave | Route::FlowsAct => FLOW_BODY,
            Route::FlowsStart => DISPATCH_BODY,
            // 20 筆 × 2000 bytes (跳脫後最多約兩倍)
            Route::ConfirmationsChange => DOCUMENT_BODY,
            // 修改後的留言 64 KiB (跳脫後最多約兩倍)；送出為 200 則的 id
            Route::ReviewsDecide | Route::ReviewsSubmit => DOCUMENT_BODY,
            // 私有 registry：CA 64 KiB (換行跳脫後最多約兩倍) 與憑證
            Route::UpstreamsAdd => DOCUMENT_BODY,
            Route::UpstreamsCredential => SECRET_BODY,
            // 回覆的核准：使用者編輯後的內容 (64 KiB，跳脫後最多約兩倍)；拒絕不帶 body
            Route::Decide(_, true) => DOCUMENT_BODY,
            // GitLab 的留言與描述 64 KiB (跳脫後最多約兩倍)
            Route::GitLabUpdate => DOCUMENT_BODY,
            Route::EnvironmentSave => ENVIRONMENT_BODY,
            // 每台主機 32 個 topic
            Route::Stream => CONFIG_BODY,
            // 一段 512 KiB，base64 後約 683 KiB
            Route::ChatsUpload => UPLOAD_BODY,
            Route::ClaudeSave | Route::EnvClaudeSave => CLAUDE_BODY,
            Route::AgentSave => AGENT_BODY,
            r if r.method() == Method::POST => SMALL_BODY,
            _ => 0,
        }
    }

    /// 成功後會改變畫面資料的 POST：即時更新的 topic 立即重取。
    /// 不含登出類、接手瀏覽器 (不影響資料) 與只讀取的 POST (加入與更新的預覽、列出 marketplace)
    pub fn changes_data(self) -> bool {
        use Route::*;
        self.method() == Method::POST
            && !matches!(
                self,
                Login
                    | Logout
                    | SessionsRevoke
                    | CspReport
                    | Stream
                    | ClaudeAdd
                    | ClaudeUpdate
                    | MarketBrowse
                    | ChatsBrowserHold
                    | ChatsBrowserGo
                    | ChatsBrowserElements
                    | ChatsBrowserInput
                    | SshScan
                    | EnvComponentVersions
                    | PackagesInfo
                    | EnvComponentsCheck
                    | EnvSecretFileInspect
                    | ToolScanTry
                    | ConfigCheck
                    | ChatsFiles
                    | ChatsArtifactOpen
            )
    }

    /// 可以在加入的主機執行 (`/api/h/<主機>/…`)。登入、session、即時更新與主機清單只屬於這一台；
    /// 改設定的 op 另由 [`Op::from_host`] 擋下
    ///
    /// [`Op::from_host`]: uran_web_proto::wire::Op::from_host
    pub fn on_host(self) -> bool {
        use Route::*;
        !matches!(
            self,
            Login
                | Logout
                | Session
                | Sessions
                | SessionsRevoke
                | Stream
                | CspReport
                | Hosts
                | HostPort
                | HostServers
                | HostServerStop
                | HostEgress
                | Asset
                | Index
        )
    }

    /// 可以經即時更新 (`/api/stream`) 訂閱的 GET API：畫面會自動更新的資料。
    /// 結果不依 session 而不同 (共用的抓取以 `web.user` 呼叫，不帶 session)；`/api/sessions` 等不可加入
    pub fn streamable(self) -> bool {
        use Route::*;
        matches!(
            self,
            Overview
                | Agents
                | Hosts
                | HostPort
                | HostServers
                | AgentsUsage
                | System
                | SystemRestartStatus
                | Version
                | Auto
                | Environments
                | Forwards
                | ForwardPorts
                | Mirrors
                | Cleanup
                | Pending
                | Terms
                | Quota
                | Learn
                | Tasks
                | Approvals
                | Notices
                | Dashboard
                | Usage
                | UsageSession
                | Logs
                | AuditHost
                | Chats
                | ChatsEvents
                | ChatsJobs
                | ChatsJobLog
                | GitLabMine
                | GitLabWatchList
                | ChatsThreads
                | ChatsArtifacts
                | Schedules
                | Flows
                | FlowsRun
                | Lobby
                | Memories
                | Restored
                | Confirmations
                | Reviews
                | DbPair
                | Migrations
                | AgentRemoteChat
        )
    }

    /// GET API 允許的查詢參數 (全部必填)；`None` 表示不檢查 (頁面與靜態檔)
    pub fn query_keys(self) -> Option<&'static [&'static str]> {
        match self {
            Route::Tasks => Some(&["status", "q", "agent"]),
            Route::Approvals => Some(&["status"]),
            Route::Audit => Some(&["source", "days", "q", "page", "size"]),
            Route::AuditSummary => Some(&["days"]),
            Route::AuditRecords => Some(&["kind", "days", "q", "agent", "outcome", "page", "size"]),
            Route::AuditHost => Some(&["days", "q", "category", "origin", "event", "page", "size"]),
            Route::Logs => Some(&["service", "lines"]),
            Route::FlowsGet
            | Route::FlowsRun
            | Route::FlowsVersions
            | Route::ConfirmationsContext
            | Route::ReviewsContext => Some(&["id"]),
            Route::AgentDetail => Some(&["name"]),
            Route::AgentMemories => Some(&["name", "q"]),
            Route::AgentMemory => Some(&["name", "file"]),
            Route::Dashboard => Some(&["range"]),
            Route::Usage => Some(&["range", "agent", "tool"]),
            Route::UsageSession => Some(&["agent", "session"]),
            Route::Chats | Route::Lobby => Some(&["status"]),
            Route::ChatsEvents => Some(&["id", "after", "before"]),
            Route::ChatsDiff => Some(&["id", "repo"]),
            Route::AgentRemoteChat => Some(&["name", "id"]),
            Route::ChatsImage => Some(&["id", "seq", "n", "part"]),
            Route::ChatsFile => Some(&["id", "path"]),
            Route::ChatsCommands => Some(&["agent"]),
            Route::ChatsUploadRead => Some(&["id", "part"]),
            Route::ChatsJobs => Some(&["id"]),
            Route::ChatsJobLog => Some(&["id", "name", "lines"]),
            Route::ChatsBrowser => Some(&["id", "after", "tab", "site"]),
            Route::ChatsArtifacts => Some(&["id", "artifact"]),
            Route::ChatsArtifact => Some(&["id", "version", "part"]),
            Route::GitLabList => Some(&[
                "kind",
                "state",
                "project",
                "q",
                "labels",
                "author",
                "assignee",
                "reviewer",
                "milestone",
                "draft",
                "target",
                "updated",
                "sort",
                "page",
            ]),
            Route::GitLabItem => Some(&["kind", "project", "iid", "section", "page", "q"]),
            Route::GitLabMilestones => Some(&["project", "q"]),
            Route::GitLabMine => Some(&["tab"]),
            Route::ChatsThreads => Some(&["id"]),
            Route::Asset | Route::Index => None,
            _ => Some(&[]),
        }
    }
}

fn id(s: &str) -> Option<Id> {
    Id::new(decimal(s)?).ok()
}

/// 固定路徑的 API (GET 與 POST 共用路徑時為 GET 的路由，見 [`for_method`])
pub const FIXED: [(&str, Route); 200] = [
    ("/api/login", Route::Login),
    ("/api/logout", Route::Logout),
    ("/api/session", Route::Session),
    ("/api/overview", Route::Overview),
    ("/api/agents", Route::Agents),
    ("/api/hosts", Route::Hosts),
    ("/api/hosts/port", Route::HostPort),
    ("/api/hosts/servers", Route::HostServers),
    ("/api/hosts/servers/stop", Route::HostServerStop),
    ("/api/hosts/egress", Route::HostEgress),
    ("/api/follow/drop", Route::FollowDrop),
    ("/api/tasks", Route::Tasks),
    ("/api/approvals", Route::Approvals),
    ("/api/notices", Route::Notices),
    ("/api/audit", Route::Audit),
    ("/api/settings/network", Route::Network),
    ("/api/settings/network/remove", Route::NetworkRemove),
    ("/api/settings/network/pause", Route::NetworkPause),
    ("/api/settings/packages", Route::Packages),
    ("/api/settings/packages/remove", Route::PackagesRemove),
    ("/api/settings/packages/pause", Route::PackagesPause),
    ("/api/packages/info", Route::PackagesInfo),
    ("/api/settings/secrets", Route::Secrets),
    ("/api/settings/secrets/copy", Route::SecretsCopy),
    ("/api/settings/access", Route::Access),
    ("/api/settings/config", Route::Config),
    ("/api/settings/config/cancel", Route::ConfigCancel),
    ("/api/settings/config/check", Route::ConfigCheck),
    ("/api/terms", Route::Terms),
    ("/api/settings/version", Route::Version),
    ("/api/csp-report", Route::CspReport),
    ("/api/system", Route::System),
    ("/api/agents/usage", Route::AgentsUsage),
    ("/api/auto", Route::Auto),
    ("/api/agents/detail", Route::AgentDetail),
    ("/api/agents/save", Route::AgentSave),
    ("/api/agents/file", Route::AgentFile),
    ("/api/environments", Route::Environments),
    ("/api/environments/save", Route::EnvironmentSave),
    ("/api/environments/delete", Route::EnvironmentDelete),
    ("/api/agents/remote-chat", Route::AgentRemoteChat),
    ("/api/agents/delete", Route::AgentDelete),
    ("/api/agents/lesson-remove", Route::AgentLessonRemove),
    ("/api/agents/memories", Route::AgentMemories),
    ("/api/agents/memory", Route::AgentMemory),
    ("/api/agents/memory/save", Route::AgentMemorySave),
    ("/api/agents/memory/delete", Route::AgentMemoryDelete),
    ("/api/agents/memory/backup", Route::AgentMemoryBackup),
    ("/api/environments/rename", Route::EnvironmentRename),
    ("/api/environments/ssh/scan", Route::SshScan),
    ("/api/environments/ssh/add", Route::SshAdd),
    ("/api/environments/ssh/edit", Route::SshEdit),
    ("/api/environments/ssh/remove", Route::SshRemove),
    ("/api/environments/ssh/pause", Route::SshPause),
    ("/api/environments/secrets/set", Route::EnvSecretsSet),
    ("/api/environments/secrets/unset", Route::EnvSecretsUnset),
    ("/api/environments/secrets/pause", Route::EnvSecretsPause),
    ("/api/environments/secret-files/set", Route::EnvSecretFileSet),
    ("/api/environments/secret-files/unset", Route::EnvSecretFileUnset),
    ("/api/environments/secret-files/pause", Route::EnvSecretFilesPause),
    ("/api/environments/secret-files/inspect", Route::EnvSecretFileInspect),
    ("/api/environments/mcp/add", Route::McpAdd),
    ("/api/environments/mcp/remove", Route::McpRemove),
    ("/api/agents/rename", Route::AgentRename),
    ("/api/tasks/mr", Route::TaskMr),
    ("/api/tasks/dispatch", Route::TaskDispatch),
    ("/api/tasks/transfer", Route::TaskTransfer),
    ("/api/tasks/answer", Route::TaskAnswer),
    ("/api/mirrors", Route::Mirrors),
    ("/api/settings/claude", Route::Claude),
    ("/api/settings/claude/save", Route::ClaudeSave),
    ("/api/settings/claude/add", Route::ClaudeAdd),
    ("/api/settings/claude/add/confirm", Route::ClaudeAddConfirm),
    ("/api/settings/claude/remove", Route::ClaudeRemove),
    ("/api/settings/claude/update", Route::ClaudeUpdate),
    ("/api/settings/claude/marketplaces/add", Route::MarketAdd),
    ("/api/settings/claude/marketplaces/remove", Route::MarketRemove),
    ("/api/settings/claude/marketplaces/browse", Route::MarketBrowse),
    ("/api/environments/claude/save", Route::EnvClaudeSave),
    ("/api/environments/claude/edit", Route::EnvClaudeEdit),
    ("/api/environments/claude/edit/stop", Route::EnvClaudeEditStop),
    ("/api/environments/claude/review", Route::EnvClaudeReview),
    ("/api/environments/components/save", Route::EnvComponentsSave),
    ("/api/environments/components/versions", Route::EnvComponentVersions),
    ("/api/environments/components/check", Route::EnvComponentsCheck),
    ("/api/system/apply", Route::SystemApply),
    ("/api/system/update-claude", Route::SystemUpdateClaude),
    ("/api/system/restart", Route::SystemRestart),
    ("/api/system/restart/status", Route::SystemRestartStatus),
    ("/api/forwards", Route::Forwards),
    ("/api/forwards/ports", Route::ForwardPorts),
    ("/api/forwards/start", Route::ForwardStart),
    ("/api/forwards/db", Route::ForwardDb),
    ("/api/forwards/stop", Route::ForwardStop),
    ("/api/audit/summary", Route::AuditSummary),
    ("/api/audit/records", Route::AuditRecords),
    ("/api/audit/host", Route::AuditHost),
    ("/api/pending", Route::Pending),
    ("/api/logs", Route::Logs),
    ("/api/quota", Route::Quota),
    ("/api/dashboard", Route::Dashboard),
    ("/api/usage", Route::Usage),
    ("/api/usage/session", Route::UsageSession),
    ("/api/decoy/ack", Route::DecoyAck),
    ("/api/learn", Route::Learn),
    ("/api/learn/start", Route::LearnStart),
    ("/api/learn/stop", Route::LearnStop),
    ("/api/learn/review", Route::LearnReview),
    ("/api/learn/apply", Route::LearnApply),
    ("/api/sessions", Route::Sessions),
    ("/api/sessions/revoke-others", Route::SessionsRevoke),
    ("/api/stream", Route::Stream),
    ("/api/chats", Route::Chats),
    ("/api/chats/events", Route::ChatsEvents),
    ("/api/chats/diff", Route::ChatsDiff),
    ("/api/chats/image", Route::ChatsImage),
    ("/api/chats/file", Route::ChatsFile),
    ("/api/chats/files", Route::ChatsFiles),
    ("/api/chats/file-open", Route::ChatsFileOpen),
    ("/api/chats/browser", Route::ChatsBrowser),
    ("/api/chats/jobs", Route::ChatsJobs),
    ("/api/chats/job-log", Route::ChatsJobLog),
    ("/api/chats/job-stop", Route::ChatsJobStop),
    ("/api/chats/browser/hold", Route::ChatsBrowserHold),
    ("/api/chats/browser/go", Route::ChatsBrowserGo),
    ("/api/chats/browser/elements", Route::ChatsBrowserElements),
    ("/api/chats/artifacts", Route::ChatsArtifacts),
    ("/api/chats/artifact", Route::ChatsArtifact),
    ("/api/chats/artifact/open", Route::ChatsArtifactOpen),
    ("/api/chats/browser/input", Route::ChatsBrowserInput),
    ("/api/chats/threads", Route::ChatsThreads),
    ("/api/chats/start", Route::ChatsStart),
    ("/api/chats/send", Route::ChatsSend),
    ("/api/chats/stop", Route::ChatsStop),
    ("/api/chats/resume_now", Route::ChatsResumeNow),
    ("/api/chats/resume_cancel", Route::ChatsResumeCancel),
    ("/api/chats/unsend", Route::ChatsUnsend),
    ("/api/chats/close", Route::ChatsClose),
    ("/api/chats/reopen", Route::ChatsReopen),
    ("/api/chats/rename", Route::ChatsRename),
    ("/api/chats/model", Route::ChatsModel),
    ("/api/chats/unqueue", Route::ChatsUnqueue),
    ("/api/chats/send-now", Route::ChatsSendNow),
    ("/api/chats/commands", Route::ChatsCommands),
    ("/api/chats/upload", Route::ChatsUpload),
    ("/api/chats/upload-part", Route::ChatsUploadRead),
    ("/api/chats/permit", Route::ChatsPermit),
    ("/api/flows", Route::Flows),
    ("/api/flows/flow", Route::FlowsGet),
    ("/api/flows/run", Route::FlowsRun),
    ("/api/flows/save", Route::FlowsSave),
    ("/api/flows/remove", Route::FlowsRemove),
    ("/api/flows/versions", Route::FlowsVersions),
    ("/api/flows/restore", Route::FlowsRestore),
    ("/api/flows/start", Route::FlowsStart),
    ("/api/flows/act", Route::FlowsAct),
    ("/api/lobby", Route::Lobby),
    ("/api/lobby/send", Route::LobbySend),
    ("/api/lobby/act", Route::LobbyAct),
    ("/api/schedules", Route::Schedules),
    ("/api/schedules/save", Route::SchedulesSave),
    ("/api/schedules/act", Route::SchedulesAct),
    ("/api/confirmations", Route::Confirmations),
    ("/api/restored/decide", Route::RestoredDecide),
    ("/api/restored", Route::Restored),
    ("/api/memories", Route::Memories),
    ("/api/memories/decide", Route::MemoriesDecide),
    ("/api/db/pair", Route::DbPair),
    ("/api/db/pair/act", Route::DbPairAct),
    ("/api/confirmations/context", Route::ConfirmationsContext),
    ("/api/confirmations/act", Route::ConfirmationsAct),
    ("/api/confirmations/change", Route::ConfirmationsChange),
    ("/api/reviews", Route::Reviews),
    ("/api/reviews/context", Route::ReviewsContext),
    ("/api/reviews/decide", Route::ReviewsDecide),
    ("/api/reviews/submit", Route::ReviewsSubmit),
    ("/api/settings/upstreams", Route::Upstreams),
    ("/api/settings/upstreams/remove", Route::UpstreamsRemove),
    ("/api/settings/upstreams/order", Route::UpstreamsOrder),
    ("/api/settings/upstreams/redirect", Route::UpstreamsRedirect),
    ("/api/settings/upstreams/credential", Route::UpstreamsCredential),
    ("/api/settings/permissions", Route::Permissions),
    ("/api/settings/tool-scan", Route::ToolScan),
    ("/api/settings/tool-scan/save", Route::ToolScanSave),
    ("/api/settings/tool-scan/remove", Route::ToolScanRemove),
    ("/api/settings/tool-scan/release", Route::ToolScanRelease),
    ("/api/settings/tool-scan/try", Route::ToolScanTry),
    ("/api/repos/remove", Route::ReposRemove),
    ("/api/mirrors/delete", Route::MirrorsDelete),
    ("/api/cleanup", Route::Cleanup),
    ("/api/cleanup/run", Route::CleanupRun),
    ("/api/settings/migrations", Route::Migrations),
    ("/api/settings/migrations/apply", Route::MigrationsApply),
    ("/api/gitlab/list", Route::GitLabList),
    ("/api/gitlab/item", Route::GitLabItem),
    ("/api/gitlab/milestones", Route::GitLabMilestones),
    ("/api/gitlab/mine", Route::GitLabMine),
    ("/api/gitlab/watch", Route::GitLabWatchList),
    ("/api/gitlab/update", Route::GitLabUpdate),
    ("/api/gitlab/seen", Route::GitLabSeen),
];

/// 帶 ID 的 API 路徑 (`{id}` 為正整數)；與 [`FIXED`] 合起來是全部的 API
pub const WITH_ID: [&str; 11] = [
    "/api/tasks/{id}/cancel",
    "/api/tasks/{id}/requeue",
    "/api/tasks/{id}/reopen",
    "/api/tasks/{id}/events",
    "/api/tasks/{id}/drafts",
    "/api/tasks/{id}/drafts/publish",
    "/api/tasks/{id}/drafts/delete",
    "/api/approvals/{id}/approve",
    "/api/approvals/{id}/deny",
    "/api/approvals/{id}/reply",
    "/api/approvals/{id}/text",
];

/// 路徑 → 路由；API 以外的路徑一律是頁面或靜態檔。未知的 API 路徑為 `None` (404)。
///
/// 加入的主機先以 [`split_host`] 取下主機名稱
pub fn route(path: &str) -> Option<Route> {
    use Route::*;
    if !is_api(path) {
        let root = path
            .strip_prefix('/')
            .is_some_and(|p| crate::page::ROOT_FILES.contains(&p));
        return Some(if path.starts_with("/assets/") || root {
            Asset
        } else {
            Index
        });
    }
    if let Some((_, r)) = FIXED.iter().find(|(p, _)| *p == path) {
        return Some(*r);
    }
    let seg: Vec<&str> = path.split('/').collect();
    match seg.as_slice() {
        ["", "api", "tasks", n, "cancel"] => Some(CancelTask(id(n)?)),
        ["", "api", "tasks", n, "requeue"] => Some(RequeueTask(id(n)?)),
        ["", "api", "tasks", n, "reopen"] => Some(ReopenTask(id(n)?)),
        ["", "api", "tasks", n, "events"] => Some(TaskEvents(id(n)?)),
        ["", "api", "tasks", n, "drafts"] => Some(TaskDrafts(id(n)?)),
        ["", "api", "tasks", n, "drafts", "publish"] => Some(TaskDraftPublish(id(n)?)),
        ["", "api", "tasks", n, "drafts", "delete"] => Some(TaskDraftDelete(id(n)?)),
        ["", "api", "approvals", n, "reply"] => Some(ApprovalReply(id(n)?)),
        ["", "api", "approvals", n, "text"] => Some(ApprovalText(id(n)?)),
        ["", "api", "approvals", n, "approve"] => Some(Decide(id(n)?, true)),
        ["", "api", "approvals", n, "deny"] => Some(Decide(id(n)?, false)),
        _ => None,
    }
}

/// 加入的主機的 API：`/api/h/<主機>/…` 對應這一台的 `/api/…`。
///
/// 以 `/api/h/` 開頭而名稱不合格，或那個 API 不能在別台執行 ([`Route::on_host`]) 時為 `None`
pub fn split_host(path: &str) -> Option<(Option<Name>, Cow<'_, str>)> {
    let Some(rest) = path.strip_prefix("/api/h/") else {
        return Some((None, Cow::Borrowed(path)));
    };
    let (host, api) = rest.split_once('/')?;
    let host = Name::parse(host).ok()?;
    let inner = format!("/api/{api}");
    // 不能再指定另一台 (`/api/h/a/h/b/…`)：FIXED 沒有 `/api/h/…`
    route(&inner)?.on_host().then_some((Some(host), Cow::Owned(inner)))
}

/// 同一路徑的 GET 與 POST (`/api/tasks`、`/api/settings/network`、`/api/settings/packages`、`/api/settings/config`、`/api/settings/secrets`、`/api/settings/upstreams`、`/api/settings/permissions`)
pub fn for_method(route: Route, method: &Method) -> Route {
    match (route, *method == Method::POST) {
        (Route::Tasks, true) => Route::AddTask,
        (Route::Network, true) => Route::NetworkAllow,
        (Route::Packages, true) => Route::PackagesAllow,
        (Route::Config, true) => Route::ConfigSave,
        (Route::Secrets, true) => Route::SecretsSet,
        (Route::Upstreams, true) => Route::UpstreamsAdd,
        (Route::Permissions, true) => Route::PermissionsSet,
        (Route::GitLabWatchList, true) => Route::GitLabWatch,
        (r, _) => r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_paths() {
        let split = |p: &str| split_host(p).map(|(h, i)| (h.map(|h| h.as_str().to_string()), i.into_owned()));
        assert_eq!(split("/api/chats"), Some((None, "/api/chats".into())));
        assert_eq!(split("/"), Some((None, "/".into())));
        assert_eq!(
            split("/api/h/gpu-1/chats/events"),
            Some((Some("gpu-1".into()), "/api/chats/events".into()))
        );
        assert_eq!(
            split("/api/h/gpu/tasks/7/cancel"),
            Some((Some("gpu".into()), "/api/tasks/7/cancel".into()))
        );
        for bad in [
            "/api/h/gpu/login",
            "/api/h/gpu/logout",
            "/api/h/gpu/session",
            "/api/h/gpu/sessions",
            "/api/h/gpu/sessions/revoke-others",
            "/api/h/gpu/stream",
            "/api/h/gpu/csp-report",
            // 不經過另一台再連到第三台
            "/api/h/gpu/hosts",
            "/api/h/gpu/h/nas/chats",
            "/api/h/gpu/api/chats",
            "/api/h/gpu/",
            "/api/h/gpu",
            "/api/h/",
            "/api/h//chats",
            "/api/h/GPU/chats",
            "/api/h/%67pu/chats",
            "/api/h/gpu%2fchats",
            "/api/h/../chats",
            "/api/h/gpu/../chats",
            "/api/h/gpu/./chats",
            "/api/h/gpu//chats",
            "/api/h/gpu/chats/",
            "/api/h/1gpu/chats",
            "/api/h/gpu_1/chats",
            "/api/h/gpu.example/chats",
            "/api/h/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/chats",
            "/api/h/gpu/nope",
        ] {
            assert_eq!(split(bad), None, "{bad}");
        }
        // 沒有取下主機名稱時不是任何 API
        assert_eq!(route("/api/h/gpu/chats"), None);
    }

    #[test]
    fn api_paths() {
        assert_eq!(route("/api/login"), Some(Route::Login));
        assert_eq!(
            route("/api/tasks/12/cancel"),
            Some(Route::CancelTask(Id::new(12).unwrap()))
        );
        assert_eq!(
            route("/api/tasks/12/requeue"),
            Some(Route::RequeueTask(Id::new(12).unwrap()))
        );
        assert_eq!(
            route("/api/tasks/12/reopen"),
            Some(Route::ReopenTask(Id::new(12).unwrap()))
        );
        assert_eq!(Route::ReopenTask(Id::new(1).unwrap()).method(), Method::POST);
        assert_eq!(
            route("/api/approvals/9007199254740991/approve"),
            Some(Route::Decide(Id::new(9007199254740991).unwrap(), true))
        );
        assert_eq!(
            route("/api/approvals/3/deny"),
            Some(Route::Decide(Id::new(3).unwrap(), false))
        );
        for unknown in [
            "/api",
            "/api/",
            "/api/login/",
            "/api//login",
            "/api/LOGIN",
            "/api/tasks/0/cancel",
            "/api/tasks/01/cancel",
            "/api/tasks/-1/cancel",
            "/api/tasks/1.0/cancel",
            "/api/tasks/9007199254740992/cancel",
            "/api/tasks/%31/cancel",
            "/api/tasks/1/cancel/",
            "/api/tasks/0/requeue",
            "/api/tasks/1/requeue/",
            "/api/tasks/1/Requeue",
            "/api/tasks/0/reopen",
            "/api/tasks/1/reopen/",
            "/api/tasks/1/REOPEN",
            "/api/tasks/%31/reopen",
            "/api/tasks/1/reopen%2F",
            "/api/tasks/1",
            "/api/approvals/1/APPROVE",
            "/api/settings/secrets/set",
            "/api/settings/secrets/github",
            "/api/settings/config/",
            "/api/settings/config/apply",
            "/api/settings/config/confirm",
            "/api/settings/CONFIG",
            "/api/settings/config/cancel/",
            "/api/settings/config%2Fcancel",
            "/api/settings/version/",
            "/api/settings/VERSION",
            "/api/version",
            "/api/%6cogin",
            "/api/tasks/0/events",
            "/api/tasks/1/EVENTS",
            "/api/tasks/1/events/",
            "/api/system/",
            "/api/SYSTEM",
            "/api/auto/apply",
            "/api/auto/start/",
            "/api/auto/start",
            "/api/auto/stop",
            "/api/auto/order",
            "/api/audit/prompts",
            "/api/audit/records/",
            "/api/logs/egress",
            "/api/learn/apply/x",
            "/api/sessions/revoke",
            "/api/sessions/1",
            "/api/agents/usage/",
            "/api/agents/todos",
            "/api/agents/todos/",
            "/api/agents/TODOS",
            "/api/agents/todo",
            "/api/agents/todos/main",
            "/api/agents/%74odos",
            "/api/agents//todos",
            "/api/todo",
            "/api/todos",
            "/api/../index.html",
            "/api/tasks/0/drafts",
            "/api/tasks/-1/drafts",
            "/api/tasks/01/drafts",
            "/api/tasks/9007199254740992/drafts",
            "/api/tasks/1/drafts/",
            "/api/tasks/1/DRAFTS",
            "/api/tasks/1/drafts/Publish",
            "/api/tasks/1/drafts/publish/",
            "/api/tasks/1/drafts/1",
            "/api/tasks/1/drafts/1/delete",
            "/api/tasks/1/drafts%2Fdelete",
            "/api/tasks/1/drafts/create",
            "/api/tasks/1/drafts/../cancel",
            "/api/approvals/1/Reply",
            "/api/approvals/0/reply",
            "/api/approvals/1/reply/",
        ] {
            assert_eq!(route(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn route_table_is_complete() {
        for (p, r) in FIXED {
            assert_eq!(route(p), Some(r), "{p}");
        }
        for t in WITH_ID {
            assert!(route(&t.replace("{id}", "1")).is_some(), "{t}");
            assert_eq!(route(t), None, "{t}");
        }
        // 例外只有登入與 CSP 報告
        let open: Vec<&str> = FIXED
            .iter()
            .filter(|(_, r)| !r.needs_session())
            .map(|(p, _)| *p)
            .collect();
        assert_eq!(open, ["/api/login", "/api/csp-report"]);
    }

    #[test]
    fn pages_and_assets() {
        assert_eq!(route("/"), Some(Route::Index));
        assert_eq!(route("/tasks"), Some(Route::Index));
        assert_eq!(route("/API/login"), Some(Route::Index));
        assert_eq!(route("/apis"), Some(Route::Index));
        assert_eq!(route("/assets/x.js"), Some(Route::Asset));
        assert_eq!(
            route("/assets/../index.html"),
            Some(Route::Asset),
            "looked up verbatim, then 404"
        );
        assert_eq!(route("/uran-logo.svg"), Some(Route::Asset));
        assert_eq!(route("/manifest.webmanifest"), Some(Route::Asset));
        assert_eq!(route("/icon-512.png"), Some(Route::Asset));
        // 大小寫、多一層、編碼都不是固定檔案
        for p in [
            "/Manifest.webmanifest",
            "/x/manifest.webmanifest",
            "/manifest%2ewebmanifest",
            "//icon-192.png",
        ] {
            assert_eq!(route(p), Some(Route::Index), "{p}");
        }
    }

    #[test]
    fn only_writes_refresh_the_live_data() {
        for r in [
            Route::AddTask,
            Route::CancelTask(id("1").unwrap()),
            Route::AgentSave,
            Route::ClaudeAddConfirm,
            Route::MarketAdd,
            Route::ToolScanSave,
            Route::ToolScanRemove,
            Route::ToolScanRelease,
        ] {
            assert!(r.changes_data(), "{r:?}");
        }
        for r in [
            Route::Logout,
            Route::SessionsRevoke,
            Route::Login,
            Route::CspReport,
            Route::Stream,
            Route::ClaudeAdd,
            Route::ClaudeUpdate,
            Route::MarketBrowse,
            Route::EnvComponentVersions,
            Route::PackagesInfo,
            Route::EnvComponentsCheck,
            Route::EnvSecretFileInspect,
            Route::ToolScanTry,
            Route::Agents,
            Route::Claude,
        ] {
            assert!(!r.changes_data(), "{r:?}");
        }
    }

    #[test]
    fn methods_and_requirements() {
        assert_eq!(for_method(Route::Tasks, &Method::POST), Route::AddTask);
        assert_eq!(for_method(Route::Tasks, &Method::GET), Route::Tasks);
        assert_eq!(for_method(Route::Login, &Method::GET), Route::Login);
        assert_eq!(Route::Login.method(), Method::POST);
        assert!(!Route::Login.needs_session() && !Route::CspReport.needs_session());
        assert!(Route::Logout.needs_session() && Route::Session.needs_session() && Route::Overview.needs_session());
        assert!(!Route::Index.needs_session() && !Route::Asset.needs_session());
        assert_eq!(Route::Overview.body_limit(), 0);
        assert_eq!(Route::Login.body_limit(), 4096);
        assert_eq!(Route::AddTask.body_limit(), 196_608);
        assert_eq!(Route::CspReport.body_limit(), 8192);
        assert_eq!(for_method(Route::Config, &Method::POST), Route::ConfigSave);
        assert_eq!(for_method(Route::Secrets, &Method::POST), Route::SecretsSet);
        assert_eq!(for_method(Route::Secrets, &Method::GET), Route::Secrets);
        assert_eq!(Route::SecretsSet.body_limit(), 8192);
        assert_eq!(Route::ConfigSave.body_limit(), 65_536);
        assert_eq!(Route::ConfigCancel.body_limit(), 4096);
        assert_eq!(Route::Config.body_limit(), 0);
        assert_eq!(Route::LearnApply.body_limit(), 163_840);
        assert_eq!(Route::System.body_limit(), 0);
        let one = id("1").unwrap();
        assert_eq!(Route::Decide(one, true).body_limit(), DOCUMENT_BODY);
        assert_eq!(Route::Decide(one, false).body_limit(), SMALL_BODY);
        assert_eq!(Route::TaskDrafts(one).method(), Method::GET);
        assert_eq!(Route::TaskDrafts(one).body_limit(), 0);
        assert_eq!(Route::ApprovalReply(one).method(), Method::GET);
        assert_eq!(Route::ApprovalText(one).method(), Method::GET);
        for r in [Route::TaskDraftPublish(one), Route::TaskDraftDelete(one)] {
            assert_eq!(r.method(), Method::POST, "{r:?}");
            assert_eq!(r.body_limit(), SMALL_BODY, "{r:?}");
            assert!(r.needs_session() && r.changes_data(), "{r:?}");
        }
        for r in [
            Route::LearnStart,
            Route::LearnStop,
            Route::LearnApply,
            Route::SessionsRevoke,
        ] {
            assert_eq!(r.method(), Method::POST, "{r:?}");
            assert!(r.needs_session(), "{r:?}");
        }
        for r in [Route::SecretsSet, Route::ConfigSave, Route::ConfigCancel, Route::Config] {
            assert!(r.needs_session(), "{r:?}");
        }
    }
}

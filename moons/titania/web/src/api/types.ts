// 前端 API (titania) 的 JSON 結構。欄位名稱與 moons/titania/proto/src/wire.rs 的 view 相同。
// 所有字串都來自伺服器，畫面上一律經 clean() 以純文字顯示。

// ---- core 的 view (wire.rs) ----

/** `running`、`stopped`、`missing` */
export type ServiceState = "running" | "stopped" | "missing";

export interface ServiceView {
  name: string;
  state: ServiceState | string;
}

export interface TaskCounts {
  queued: number;
  claimed: number;
  done_today: number;
  failed_today: number;
}

export interface StatusView {
  services: ServiceView[];
  tasks: TaskCounts;
  approvals_pending: number;
}

/** `queued`、`claimed`、`done`、`failed`、`cancelled` */
export type TaskStatus = "queued" | "claimed" | "done" | "failed" | "cancelled";

export interface TaskView {
  id: number;
  title: string;
  body: string;
  status: TaskStatus | string;
  source: string;
  agent: string | null;
  untrusted: boolean;
  created: string;
  updated: string;
  /** agent 寫的結果或失敗原因 */
  result?: string | null;
  /** 等待回答的提問 (`ask_human`) */
  question?: QuestionView | null;
  /** 執行它的對話 (Thread 的任務；之後的 core 才有) */
  chat_id?: string | null;
  /** 開這段 Thread 的對話標題 (來源為主對話時) */
  chat_title?: string | null;
  /** 父任務 (多層 Thread 時) */
  parent?: number | null;
  /** `queued` 的任務指定給哪個 Agent (只有它能開始) */
  assignee?: string | null;
  /** 保留中 (不能開始) 在等什麼：向 GitLab 確認、你的回答、核准 */
  waiting?: "checking" | "answer" | "approval" | string | null;
}

export interface QuestionView {
  id: number;
  agent: string;
  text: string;
  asked: string;
}

/** `pending`、`approved`、`denied`、`used`、`expired` */
export type ApprovalStatus = "pending" | "approved" | "denied" | "used" | "expired";

export interface ApprovalView {
  id: number;
  action: string;
  agent: string;
  task_id: number;
  summary: string;
  status: ApprovalStatus | string;
  created: string;
  expires: string;
  /** 核准者：`user`、`auto` (權限模式)、`agent:<名稱>` (主對話) */
  decided_by?: string;
  /** 摘要沒有列出全部：核准前先看全文 (`/api/approvals/<id>/text`) */
  partial?: boolean;
  /** 請求它的 WebUI 對話；`uran agent` 的 session 沒有 */
  chat?: string | null;
  /** 主對話正在決定：只在請求它的對話顯示 (你仍可決定) */
  with_parent?: boolean;
}

/** 核准的完整摘要，與核准後要送出的全文 (留言、MR 描述；其他為 null) */
export interface ApprovalFull {
  id: number;
  status: string;
  summary: string;
  text: string | null;
}

/** 通知：權限模式 notify 的動作 (`action`) 與規則 (`rule`)、主對話的核准 (`parent`)、暫時允許 (`grant`) */
export interface NoticeView {
  id: number;
  created: string;
  agent: string;
  kind: "action" | "rule" | "parent" | "grant" | "secret" | "secret_allowed" | "secret_pushed" | "key_shape" | "static_scan" | "packages" | "draft" | "dispatch" | "dispatch_dropped" | "schedule" | "flow" | "wake" | "held" | "background" | string;
  text: string;
  approval_id?: number;
  /** 相關核准的狀態 (主對話的核准在 `pending` 時可取消) */
  approval_status?: string;
  /** 主對話的核准生效的時間 (epoch ms)；不會自動生效時為 null。舊資料沒有這個欄位 */
  due_ms?: number | null;
  /** Agent 以 `notify_user` 發的 (`kind` 為 `agent`)：所屬的對話 (終端機的 session 沒有) 與標題 */
  chat?: string;
  chat_title?: string;
  /** 發的時候處理過不受信任的內容 */
  untrusted?: boolean;
}

/**
 * `waiting` (有待核准)、`working` (有 claim 的任務且有執行中的 session)、`session` (開著 `uran agent` session)、
 * `idle` (Auto 開啟中、沒有任務)、`off` (沒有 session、Auto 關閉)
 */
export type AgentState = "waiting" | "working" | "session" | "idle" | "off";

export interface AgentView {
  name: string;
  state: AgentState | string;
  task_id: number | null;
  task_title: string | null;
  environment: string;
  sessions: number;
  /** claim 中但沒有執行中的 session 的任務 */
  stuck_task: number | null;
  /** false：已從設定移除，但還有 session、claim 中的任務或待核准 (不可進入詳情) */
  configured: boolean;
  /** 頭像的圖示 (lib/agentColor 的 AGENT_ICONS)；null 為名稱的第一個字 */
  icon?: string | null;
  /** 頭像的顏色 (lib/agentColor 的 AGENT_COLORS)；null 或省略為由名稱決定 */
  color?: string | null;
  /** 頭像只有圖示、沒有底色；省略為圓框 */
  icon_only?: boolean;
  /** 開著的工作模式 (`coordinate`、`tasks`；對話一律開著)；舊版 core 沒有這個欄位 */
  modes?: string[];
  /** 開著遠端控制時才有；舊版 core 沒有這個欄位 */
  remote?: RemoteView | null;
}

/** 遠端控制的狀態與最近的遠端對話 (唯讀) */
export interface RemoteView {
  /** `starting`、`on`、`login`、`setup`、`terminal`、`retry`、`disabled` (lib/remote) */
  state: string;
  /** `retry` 的原因 */
  message?: string | null;
  /** 在 Claude 開啟的網址 (伺服器只給 https://claude.ai/code 開頭的) */
  url?: string | null;
  /** id：可以查看內容的 (`GET /api/agents/remote-chat`) */
  chats: { id?: string; title: string; last_ms: number }[];
}

/** 一段遠端對話最後的內容 (唯讀) */
export interface RemoteLog {
  /** 第一則訊息；讀不到時為空 */
  title: string;
  last_ms: number;
  events: ChatEvent[];
  /** 前面還有沒列出的 */
  truncated: boolean;
}

export interface AuditEntry {
  ts: string;
  event: string;
  /** 其他欄位 (`key=value`，已遮蔽秘密) */
  summary: string;
  /** 主機稽核的來源 (`cli`、`web`、`daemon`)；伺服器沒給時由前端以 summary 判斷 */
  origin?: string;
}

export interface AuditPage {
  entries: AuditEntry[];
  total: number;
}

export interface NetworkEntry {
  /** 清單上的原樣 (含子網域時以 `.` 開頭) */
  domain: string;
  include_subdomains: boolean;
  /** 暫停中 (留在清單上，egress 不允許) */
  paused?: boolean;
}

/** POST /api/settings/network/pause：一次暫停或恢復 1 到 500 個 (有一個不行就整批不改) */
export interface NetworkPaused {
  /** 暫停後仍被其他項目允許的 */
  still: { domain: string; covered_by: string }[];
}

/** POST /api/settings/network/remove */
export interface NetworkRemoved {
  /** 移除後仍允許這個網域的項目 (`.example.com`)；沒有時省略 */
  covered_by?: string;
}

export type Ecosystem = "npm" | "nuget" | "pypi";
export const ECOSYSTEMS: readonly Ecosystem[] = ["npm", "nuget", "pypi"];

export interface PackageEntry {
  ecosystem: Ecosystem;
  name: string;
  /** 暫停中 (留在清單上，不能下載) */
  paused?: boolean;
}

/** GET /api/settings/version：取不到的為 null */
export interface VersionView {
  uran: string;
  claude_code: string | null;
  agent_image_built_ms: number | null;
  /** 超過 agent.image_max_age_days 時為系統套件或 Playwright 元件 (較早的) 已安裝的天數 */
  agent_image_stale_days: number | null;
  /** 有新版時的版本 (updates.check 關閉、還沒查到或已是最新時為 null) */
  claude_code_update: string | null;
  /** agent image 已有、執行中的容器還沒換上的版本 */
  claude_code_pending: string | null;
  uran_update: string | null;
  uran_homebrew: boolean;
  updates_checked_ms: number | null;
  /** 由版本頁開始的更新：進行中，與上次失敗的原因 */
  claude_code_updating: boolean;
  claude_code_update_error: string | null;
}

export interface SecretView {
  name: string;
  set: boolean;
  updated: string | null;
}

/** 設定值：開關、整數、文字 (含選項)、清單 */
export type SettingValue = boolean | number | string | string[];

export interface ConfigEntry {
  key: string;
  /** 未設定 (沿用其他設定) 時為 null */
  value: SettingValue | null;
  /** 網頁可以改 (直接改或待確認) */
  writable: boolean;
  /** 有等待 `uran confirm` 的提案 */
  pending: boolean;
  /** 提案的值 (原始值)；沒有提案或提案為恢復預設時為 null (舊版 core 沒有) */
  proposed?: string | null;
}

export interface ConfigView {
  entries: ConfigEntry[];
}

export interface ConfigSaved {
  saved: number;
  proposed: number;
}

export interface Created {
  id: number;
}

// ---- titania 的前端 API ----

/** GET /api/session (200；未登入 401、token 不符 403)。不含 token */
export interface SessionInfo {
  user: string;
}

/** POST /api/login 的 body */
export interface LoginRequest {
  user: string;
  password: string;
}

/** POST /api/login 成功 (200)：token 只在這裡出現 */
export interface LoginResponse {
  csrf: string;
}

/** GET /api/overview */
export interface Overview {
  status: StatusView;
  approvals: ApprovalView[];
  agents: AgentView[];
  events: AuditEntry[];
}

/** POST /api/tasks 的 body；回 Created */
export interface NewTask {
  title: string;
  body: string;
}

/** POST /api/settings/network */
export interface NetworkAllowRequest {
  domain: string;
  include_subdomains: boolean;
}

/** POST /api/settings/network/remove (domain 為清單上的原樣) */
export interface NetworkRemoveRequest {
  domain: string;
}

/** POST /api/settings/packages 的套件 (也是批次移除的一筆) */
export interface PackageRequest {
  ecosystem: Ecosystem;
  name: string;
}

/** POST /api/packages/info：審查套件時顯示的資料 (proto 的 PackageInfo) */
export interface PackageInfo {
  version: string | null;
  missing: boolean;
  license: string | null;
  license_class: string;
  downloads: number | null;
  /** `downloads` 是最近一個月的；否則是全部的 */
  downloads_monthly: boolean;
  stars: number | null;
  repo: string | null;
  repo_verified: boolean;
  first_days: number | null;
  version_days: number | null;
  fresh: boolean;
  scripts: string[];
  malware: string | null;
  vulns: number;
  unchecked: string | null;
}

/** POST /api/settings/packages/remove：一次移除 1 到 500 筆 (有一筆不在清單就整批拒絕) */
export interface PackagesRemoveRequest {
  packages: PackageRequest[];
}

/** GET /api/settings/access：只能在終端機改、又不在 config 的設定。不含私鑰與密碼 */
export interface AccessView {
  /** 資料目錄；預設的 `~/.uran` 為 null */
  home: string | null;
  /** WebUI 使用自備的憑證 */
  web_cert_custom: boolean;
  /** 自備憑證的到期時間 */
  web_cert_until_ms: number | null;
  /** 這台連到的主機；`public_key` 為這台連過去用的公鑰，`directs` 為那台可以指揮的這台的 Agent (`*` 為全部)，`egress`：它的對外網路由這台提供 */
  hosts: { name: string; destination: string; fingerprint: string | null; public_key: string | null; directs: string[]; egress: boolean }[];
  /** 其他電腦可以連進來 */
  incoming: boolean;
  /** 連進來而且取了名稱的電腦 */
  computers: { name: string; fingerprint: string }[];
  /** 這台的設定跟著哪一把 key (fingerprint) */
  follows: string | null;
}

/** POST /api/settings/config 的一筆變更；value 為 null 時恢復預設值 */
export interface ConfigChange {
  key: string;
  value: SettingValue | null;
}

/** POST /api/settings/secrets：只寫，不回傳值 */
export interface SecretSetRequest {
  name: string;
  value: string;
}

export type AuditSource = "host" | "tasks";

/** GET /api/audit 的 query string */
export interface AuditQuery {
  source: AuditSource;
  days: number;
  q: string;
  page: number;
  /** 每頁筆數：20、50、100 (lib/paging.ts 的 PAGE_SIZES) */
  size: number;
}

/** 所有錯誤 (4xx/5xx) 的 body；field 為不合格的欄位名稱 */
export interface ApiErrorBody {
  error: string;
  field?: string;
  /** 409：內容含 key 形狀，還沒送出 */
  key_warning?: KeyWarning;
}

/** 送出的文字中一處像 key 的內容：欄位、第幾行 (1 起算)、類別 (`glpat-`、`PRIVATE KEY` 等)；不含內容 */
export interface KeyHit {
  field: string;
  line: number;
  kind: string;
}

/** 確認後以同一份內容加上 `confirm` 重送 (改過內容就要重新確認)；`hits` 最多 20 處 */
export interface KeyWarning {
  confirm: string;
  hits: KeyHit[];
  total: number;
}

/**
 * 各路徑的回應型別。
 * 其他寫入類 (logout、cancel、approve、deny、settings 的新增與移除) 成功時回 `{}`。
 */
export interface Responses {
  "GET /api/session": SessionInfo;
  "POST /api/login": LoginResponse;
  "POST /api/logout": Record<string, never>;
  "GET /api/overview": Overview;
  "GET /api/agents": AgentView[];
  "GET /api/tasks": TaskView[];
  "POST /api/tasks": Created;
  "POST /api/tasks/{id}/cancel": Record<string, never>;
  "GET /api/approvals": ApprovalView[];
  "GET /api/notices": NoticeView[];
  "POST /api/approvals/{id}/approve": ApproveResult;
  "POST /api/approvals/{id}/deny": Record<string, never>;
  "GET /api/audit": AuditPage;
  "GET /api/settings/network": NetworkEntry[];
  "POST /api/settings/network": Record<string, never>;
  "POST /api/settings/network/remove": NetworkRemoved;
  "GET /api/settings/packages": PackageEntry[];
  "POST /api/settings/packages": Record<string, never>;
  "POST /api/settings/packages/remove": Record<string, never>;
  "POST /api/packages/info": PackageInfo;
  "GET /api/settings/secrets": SecretView[];
  "GET /api/settings/access": AccessView;
  "GET /api/settings/version": VersionView;
  "POST /api/settings/secrets": Record<string, never>;
  /** 把這台已存的值送到設定跟著這台的主機；值不經過網頁 */
  "POST /api/settings/secrets/copy": Record<string, never>;
  "GET /api/lobby": LobbyTopics;
  "POST /api/lobby/send": { topic: number };
  "POST /api/lobby/act": Record<string, never>;
  "GET /api/settings/config": ConfigView;
  "POST /api/settings/config": ConfigSaved;
  "POST /api/settings/config/cancel": Record<string, never>;
  "POST /api/settings/config/check": ConfigCheck;
  "GET /api/terms": TermsView;
  "GET /api/system": SystemView;
  "GET /api/agents/usage": UsageView;
  "GET /api/tasks/{id}/events": TaskDetail;
  "GET /api/tasks/{id}/drafts": DraftList;
  "POST /api/tasks/{id}/drafts/publish": Published;
  "POST /api/tasks/{id}/drafts/delete": Record<string, never>;
  "GET /api/approvals/{id}/reply": ReplyView;
  "GET /api/auto": AutoStatusView;
  "GET /api/agents/detail": AgentDetail;
  "GET /api/agents/remote-chat": RemoteLog;
  "POST /api/agents/save": Record<string, never>;
  "POST /api/agents/file": AgentFileSaved;
  "GET /api/agents/memories": MemoryNotes;
  "GET /api/agents/memory": MemoryText;
  "POST /api/agents/memory/save": MemoryText;
  "POST /api/agents/memory/delete": Record<string, never>;
  "POST /api/agents/delete": Record<string, never>;
  "GET /api/environments": EnvironmentView[];
  "POST /api/environments/save": Record<string, never>;
  "POST /api/environments/delete": Record<string, never>;
  "POST /api/environments/claude/save": ClaudeSaved;
  "POST /api/environments/claude/edit": Record<string, never>;
  "POST /api/environments/claude/edit/stop": Record<string, never>;
  "POST /api/environments/claude/review": Record<string, never>;
  "POST /api/environments/components/save": Record<string, never>;
  "POST /api/environments/components/versions": ComponentList;
  "POST /api/environments/components/check": ComponentList;
  "POST /api/system/apply": SystemApplied;
  "POST /api/system/update-claude": Record<string, never>;
  "POST /api/system/restart": Record<string, never>;
  "GET /api/system/restart/status": RestartView;
  "POST /api/follow/drop": Record<string, never>;
  "POST /api/tasks/mr": Created;
  "POST /api/tasks/transfer": Record<string, never>;
  "POST /api/tasks/answer": { task: number };
  "GET /api/mirrors": MirrorView[];
  "GET /api/cleanup": CleanupView[];
  "GET /api/settings/claude": ClaudeView;
  "POST /api/settings/claude/save": ClaudeSaved;
  "POST /api/settings/claude/add": ClaudeAddPreview;
  "POST /api/settings/claude/add/confirm": ClaudeChanged;
  "POST /api/settings/claude/remove": ClaudeChanged;
  "POST /api/settings/claude/update": ClaudeAddPreview;
  "POST /api/settings/claude/marketplaces/add": ClaudeChanged;
  "POST /api/settings/claude/marketplaces/remove": ClaudeChanged;
  "POST /api/settings/claude/marketplaces/browse": MarketView;
  "GET /api/forwards": ForwardView[];
  "GET /api/forwards/ports": ListeningPort[];
  "POST /api/forwards/start": Record<string, never>;
  "POST /api/forwards/db": Record<string, never>;
  "POST /api/forwards/stop": Record<string, never>;
  "POST /api/hosts/port": null;
  "POST /api/hosts/servers/stop": Record<string, never>;
  "POST /api/hosts/egress": { applied: boolean };
  "GET /api/audit/summary": AuditSummary;
  "GET /api/audit/records": RecordPage;
  "GET /api/audit/host": AuditPage;
  "GET /api/pending": PendingItem[];
  "GET /api/quota": QuotaView;
  "GET /api/dashboard": DashboardView;
  "POST /api/decoy/ack": Record<string, never>;
  "GET /api/logs": LogView;
  "GET /api/learn": LearnView;
  "POST /api/learn/start": Record<string, never>;
  "POST /api/learn/stop": Record<string, never>;
  "GET /api/learn/review": LearnReviewView;
  "POST /api/learn/apply": Record<string, never>;
  "GET /api/sessions": SessionItem[];
  "POST /api/sessions/revoke-others": { revoked: number };
  "GET /api/chats": ChatList;
  "POST /api/tasks/dispatch": Dispatched;
  "GET /api/chats/events": ChatEventsPage;
  "GET /api/chats/diff": DiffView;
  "GET /api/confirmations/context": MomentView;
  "GET /api/reviews/context": MomentView;
  "GET /api/chats/image": ImagePart;
  "GET /api/chats/file": FileView;
  "POST /api/chats/files": FilesThere;
  "POST /api/chats/file-open": FileOpened;
  "GET /api/chats/upload-part": ImagePart;
  "POST /api/chats/upload": ChatUploaded;
  "GET /api/chats/commands": SlashCommands;
  "POST /api/chats/send-now": Record<string, never>;
  "GET /api/chats/jobs": ChatJobs;
  "GET /api/chats/job-log": ChatJobLog;
  "POST /api/chats/job-stop": Record<string, never>;
  "GET /api/chats/browser": BrowserView;
  "POST /api/chats/browser/go": Record<string, never>;
  "POST /api/chats/browser/elements": ElementList;
  "GET /api/chats/artifacts": ArtifactList;
  "GET /api/chats/artifact": ArtifactPart;
  "POST /api/chats/browser/hold": Record<string, never>;
  "POST /api/chats/browser/input": Record<string, never>;
  "POST /api/chats/start": ChatStarted;
  "POST /api/chats/send": Record<string, never>;
  "POST /api/chats/stop": Record<string, never>;
  "POST /api/chats/close": Record<string, never>;
  "POST /api/chats/permit": Record<string, never>;
}

// ---- 系統、Agent 資源、稽核頁、log、學習模式、session (proto 的 admin 模組) ----

/** 一個 uran 容器；取不到的為 null。cpu_x10 為 CPU% × 10 */
export interface ContainerStat {
  name: string;
  state: string;
  cpu_x10: number | null;
  mem_used: number | null;
  mem_limit: number | null;
  swap_used: number | null;
  swap_total: number | null;
  net_rx: number | null;
  net_tx: number | null;
  pids: number | null;
  ports: string;
}

export interface SystemView {
  containers: ContainerStat[];
  cpus: number | null;
  mem_total: number | null;
  swap_total: number | null;
  swap_used: number | null;
  /** 主機上資料目錄所在磁碟的大小與已用 (bytes；讀不到或伺服器沒給時沒有) */
  disk_total?: number | null;
  disk_used?: number | null;
  /** workspace 在另一個磁碟時的大小與已用 */
  ws_disk_total?: number | null;
  ws_disk_used?: number | null;
  /** 整台 (容器引擎的 VM 或主機) 的可用 RAM 與 CPU 用量 (CPU% × 10)；容器以外的用量 = 整台 − 各容器 */
  mem_available?: number | null;
  host_cpu_x10?: number | null;
  /** 執行中、但設定已改變需要重建的 Environment 容器 (伺服器沒給時視為空) */
  outdated?: OutdatedEnv[];
}

export interface OutdatedEnv {
  environment: string;
  /** 執行中的 session 數 (> 0 時重建會等它們結束) */
  sessions: number;
}

/** POST /api/system/apply：立即重建的、等 session 結束的與重建失敗的 Environment (伺服器沒給時視為空) */
export interface SystemApplied {
  applied?: string[];
  waiting?: string[];
  failed?: { environment: string; reason: string }[];
}

/** GET /api/hosts：加入的主機 (docs/hosts.md) */
export interface HostView {
  name: string;
  /** `帳號@主機:port` */
  destination: string;
  /** version：兩邊的 uran 版本不同，不能連 */
  state: "connecting" | "connected" | "failed" | "version";
  /** 那一台的 uran 版本 */
  uran?: string;
  /** 連不上的原因 */
  why?: string;
  /** 它的設定跟著這台電腦 (那一台以 `uran host allow --follow` 允許) */
  follow?: FollowView;
  /** 它的備份存一份到這台電腦的情況：最新一份的時間 (epoch ms)、拿不到新的一份的原因；`shown`：連不上已久，對話由備份讀出 */
  backup?: { at?: number; problem?: string; shown: boolean };
  /** 已連上：連上的時間；其他：斷線的時間 */
  since_ms: number;
  /** 下次重試的時間；正在連線或已連上時沒有 */
  retry_ms?: number;
  /** 最近一次來回的時間 */
  latency_ms?: number;
  /** 最近確認設定已跟上的時間 */
  synced_ms?: number;
  /** 等它連上才送出的訊息 (Agent 之間的通知與交接) */
  unsent: number;
  /** 和這台電腦同步 Agent 的記憶：怎麼收、上次成功的時間 (epoch ms)、原因、沒有同步的檔案 */
  memory?: { mode: "ask" | "auto" | "off"; at?: number; problem?: string; held?: string[] };
  /** 它的對外網路由這台提供：另外只給它的網域或 `host:port` */
  egress?: string[];
}

/** 設定跟著這台電腦的主機目前的狀況 */
export interface FollowView {
  /** 目前的設定已經寫進那一台 */
  done: boolean;
  /** 寫不進去的原因 (會再試) */
  problem?: string;
  /** 還要等重啟才生效 */
  restart: boolean;
  /** 還沒做完的 (原因) */
  waiting?: string[];
  /** 那一台以加密存放 Secret 與金鑰；還不知道時沒有 */
  encrypted?: boolean;
  /** 那一台還沒有值的 Secret 與金鑰 */
  missing?: { kind: "env_secret" | "env_secret_file" | "registry" | "ssh"; environment?: string; name: string }[];
  /** 那一台另外允許的 */
  extras?: FollowExtra[];
  /** 只在那一台的 Agent、Environment */
  kept?: string[];
  /** 對外網路經這台時，那一台允許、但這台不會放行的 */
  outside?: string[];
  /** 對外網路經這台時：有 Agent 在工作 */
  working?: boolean;
}

/** POST /api/follow/drop (在那一台執行)；沒有 environment 為全域的清單 */
export interface FollowExtra {
  environment?: string;
  kind: "domain" | "npm" | "nuget" | "pypi" | "forward" | "component";
  value: string;
}

/** GET /api/system/restart/status：套用設定，必要時重啟 core daemon */
export interface RestartView {
  /** 這台的設定跟著哪一台電腦 (沒有取名為空字串) */
  follows?: string;
  /** 有設定或新版的 uran 還沒套用 */
  needed: boolean;
  /** uran 已換成新版，執行中的還是舊版 */
  updated: boolean;
  /** 要重啟 core daemon 才能套用 (中斷執行中的回合)；false 為直接換上 */
  restart: boolean;
  phase: "idle" | "waiting" | "running";
  /** 執行中的回合數 (立即重啟會中斷) */
  turns: number;
  /** 會重建共用的服務 (WebUI 登出、session 的對外連線中斷) */
  services: boolean;
  /** WebUI 的登入方式改變 (開關、網址、帳號或密碼)：要重新登入 */
  web: boolean;
  /** 最近一次套用；成功時 error 為 null */
  last: { at_ms: number; auto: boolean; error: string | null } | null;
}

export interface ProcView {
  pid: number;
  command: string;
  cpu_x10: number;
  mem: number;
  seconds: number;
}

export interface AgentUsage {
  name: string;
  cpu_x10: number;
  mem: number;
  /** 程序的 VmSwap 合計 (bytes；舊的 core 沒有) */
  swap?: number;
  background: number;
  procs: ProcView[];
}

export interface UsageView {
  agents: AgentUsage[];
}

// ---- Agent、Environment、Auto、mirror、使用者層級的 Claude 設定、轉送 (proto 的 agents 模組) ----

/** 任務類型 */
export type TaskKind = "mr" | "issue" | "task";

/** 指揮的細項 (`agents.<名稱>.conduct`；預設值在 lib/modes 的 `DEFAULT_CONDUCT`) */
export interface Conduct {
  /** 一段對話未封存的 Thread (1 到 100) */
  max_threads: number;
  /** 一段對話同時進行的 Thread (1 到 16，不超過 max_tree) */
  max_active: number;
  /** 整棵樹同時進行的 Thread (1 到 32) */
  max_tree: number;
  /** 一段對話每小時的喚醒 (1 到 120) */
  wakes_per_hour: number;
  /** 可以代核准的模型：`opus`、`any` */
  approve_model: string;
  /** 代核准後等幾秒生效 (0 到 300) */
  approve_delay: number;
  /** 一個回合最多代核准幾筆 (1 到 50) */
  approve_per_turn: number;
  /** Thread 也能代核准它開的 Thread */
  approve_nested: boolean;
  /** 同一棵樹的 Thread 可以互傳訊息 */
  peers: boolean;
}

/** GET /api/agents/detail?name= */
/** Agent 的檔案放在 workspace (`mac`) 或容器引擎的虛擬機 (`vm`)：設定的、實際的，與上一次沒搬成的原因 */
export interface FilesView {
  want: "mac" | "vm";
  now: "mac" | "vm";
  problem?: string;
}

export interface AgentDetail {
  name: string;
  /** 核准過的檢討；舊版 core 省略 */
  lessons?: LessonView[];
  environment: string;
  /** claude 的 `--model`；null 為 Claude Code 的預設 */
  model: string | null;
  /** permissions.defaultMode；null 為沿用 settings.json */
  permission_mode: string | null;
  /** 這個 Agent 的對話能開 Thread 指揮的其他 Agent；`["*"]` 為全部 */
  coordinates: string[];
  /** 可以把檔案交給哪些 Agent；`["*"]` 為全部；舊版 core 省略 */
  handoff_to?: string[];
  /** 可以使用的 MCP Server (所在環境的)；舊版 core 省略 */
  mcp?: string[];
  /** 開著的工作模式 (`coordinate`、`tasks`；對話一律開著)；省略時由前端依 coordinates 推定 (lib/modes) */
  modes?: string[];
  /** Thread 最多幾層 (1 到 3)；省略為 1 */
  thread_depth?: number;
  /** 主對話可以代你核准的 Thread 請求 (core 依設定回傳，沒設時為 lib/modes 的 DEFAULT_APPROVES)；舊版 core 省略 */
  approves?: string[];
  /** 指揮的細項：Thread 數量、代核准的條件、互傳訊息；舊版 core 省略 */
  conduct?: Conduct;
  /** Claude Code 的 effort (low、medium、high、xhigh、max)；null 或省略為 Claude Code 的預設 */
  effort?: string | null;
  /** 頭像的圖示；null 為名稱的第一個字 */
  icon?: string | null;
  /** 頭像的顏色 (lib/agentColor 的 AGENT_COLORS)；null 或省略為由名稱決定 */
  color?: string | null;
  /** 頭像只有圖示、沒有底色；省略為圓框 */
  icon_only?: boolean;
  /** 同時執行的任務回合上限 (1 到 8) */
  parallel?: number;
  /** 自動壓縮：0 關閉；null 為開啟 */
  compact?: number | null;
  /** 關掉的內建 tool */
  disabled_tools?: string[];
  /** 自動壓縮的 context 容量 (token，100000 以上)；null 為 400000 */
  compact_tokens?: number | null;
  /** false 關閉 1M context；null 為預設 */
  context_1m?: boolean | null;
  /** subagent 的模型；null 為預設 */
  subagent_model?: string | null;
  /** 不帶 limit 讀整份時擋下的檔案大小 (bytes，0 關閉)；null 為預設 (40000) */
  read_gate?: number | null;
  /** 等待中的核准上限；沒有時為預設 (全部 20、同一種操作 3) */
  pending_approvals?: number | null;
  pending_per_action?: number | null;
  /** false 不能發瀏覽器通知 (`notify_user`) */
  notify?: boolean | null;
  /** 可以記下追認；舊版 core 沒有這個欄位 (視為開) */
  confirm_later?: boolean;
  /** 不順的回合後提出檢討；舊版 core 沒有這個欄位 (視為開) */
  retro?: boolean;
  /** 可以用 `tune_self`、`propose_setting`、`draft_issue`、`request_learn_mode`，載入內建的 `uran` Skill；舊版 core 沒有這些欄位 (視為開) */
  tune_self?: boolean;
  propose_setting?: boolean;
  draft_issue?: boolean;
  request_learn_mode?: boolean;
  uran_skill?: boolean;
  /** 可以用 `uran-browser`；舊版 core 沒有這個欄位 (視為開) */
  browse?: boolean;
  /** 從你的對話找出可以建成流程的做法；舊版 core 沒有這個欄位 (視為開) */
  learn_flows?: boolean;
  /** 配額用完而中斷的回合：`auto` 重置後續跑 (預設)、`notify` 只通知、`off` */
  quota_resume?: string | null;
  /** 檔案的位置；沒有時不能選 (容器引擎沒有虛擬機的 Linux、舊版 core) */
  files?: FilesView;
  /** 遠端控制：用 Claude app 開對話；舊版 core 沒有這個欄位 (視為關) */
  remote?: boolean;
  /** `/workspace/<name>/CLAUDE.md` (沒有時為空字串) */
  memory: string;
  /** Tool 權限 (settings.json) */
  settings: string;
  /** `memory`、`settings` 的 SHA-256：儲存時當作 `base` (之後被改過時伺服器拒絕) */
  memory_sha256: string;
  settings_sha256: string;
  /** 近 7 天的用量 (Claude Code 的 hook 回報) */
  usage: HookUsage;
}

/** hook 回報的用量 (agent 可以偽造，只用於統計與工作中不休眠的判斷) */
export interface HookUsage {
  tools: { name: string; count: number; failures: number }[];
  skills: { name: string; count: number }[];
  /** cost_micro_usd：金額 (百萬分之一 USD，claude -p 回合才有) */
  tokens: { model: string; input: number; output: number; cache_read: number; cache_creation: number; turns: number; cost_micro_usd?: number }[];
  last_ms: number | null;
  /** 近 24 小時有超過 2 分鐘的任務執行，卻沒有任何回報 */
  hook_warning: boolean;
}

/** POST /api/agents/save (也用來新增) */
export interface AgentSave {
  name: string;
  environment: string;
}

export type AgentFileKind = "memory" | "settings";

/** 使用者層級 (~/.uran/claude/) 可在 WebUI 編輯的檔案：statusline 為 hooks/statusline.sh (只有全域) */
export type ClaudeUserFile = AgentFileKind | "statusline";

/** 網域、套件清單與全域的關係：繼承全域、全域加上自己的、只用自己的 */
export type ListMode = "inherit" | "append" | "ignore";

export interface EnvironmentView {
  name: string;
  domains_mode: ListMode | string;
  domains: string[];
  packages_mode: ListMode | string;
  npm: string[];
  nuget: string[];
  pypi: string[];
  /** `approve` (建立核准)、`deny` (拒絕) */
  package_requests: "approve" | "deny" | string;
  /** `idle` (閒置時停止)、`always` (一直執行) */
  lifecycle: "idle" | "always" | string;
  idle_minutes: number;
  /** Environment 的 CLAUDE.md */
  memory: string;
  effective_domains: number;
  effective_packages: number;
  agents: string[];
  /** `running`、`stopped`、`unknown` */
  container: string;
  /** 永久轉送的 port (寫在設定；以 /api/forwards/start、stop 變更) */
  forwards: number[];
  /** SSH 登入的 key (以 /api/environments/ssh/add、edit、remove 變更) */
  ssh: SshKeyView[];
  /** 給 Agent 的 secret，不含值 (以 /api/environments/secrets/set、unset 變更) */
  secrets: EnvSecretView[];
  /** 給 Agent 的機密檔案，不含內容 (以 /api/environments/secret-files/set、unset 變更) */
  secret_files: SecretFileView[];
  /** MCP Server (以 /api/environments/mcp/add、remove 變更) */
  mcp: McpServerView[];
  /** Environment 層的 settings.json (與全域合併後成為容器內的 ~/.claude/settings.json) */
  settings?: string;
  /** 「讓 Agent 修改」的狀態；沒有時為 null */
  claude_edit?: ClaudeEditView | null;
  /** 環境元件 (依設定的順序；以 /api/environments/components/save 變更) */
  components: ComponentView[];
  /** 進行中或失敗的安裝；沒有時為 null */
  components_job: { components: string[]; error: string | null } | null;
  /** 已可連 crates.io */
  crates_io: boolean;
}

export interface ComponentView {
  /** `<種類>@<版本>` */
  component: string;
  /** 完整的版本與 image 的 digest；還沒安裝時為 null */
  version: string | null;
  digest: string | null;
  installed_ms: number | null;
}

export interface ComponentList {
  items: string[];
}

export interface EnvComponentsSet {
  name: string;
  /** 畫面上的原清單 (與伺服器不同時拒絕) */
  from: string[];
  components: string[];
  update: boolean;
  crates_io: boolean;
  allow_recent: boolean;
}

export interface EnvSecretView {
  /** 環境變數的名稱 */
  name: string;
  about: string;
  /** 值讀得到；false 時這個環境的回合不會開始 */
  ready: boolean;
  /** 暫停中：留在清單上，下一個回合起不給 Agent */
  paused?: boolean;
}

/** 機密檔案裡的一個 key；不含值 */
export interface FileKey {
  key: string;
  /** 沒有另外選擇時遮不遮蔽 */
  default: boolean;
  /** 現在遮不遮蔽 */
  masked: boolean;
  /** 看起來是秘密，但太短而不能遮蔽 */
  short: boolean;
}

/** POST /api/environments/secret-files/inspect：`name` 為既有的檔案，`data` 為 null 時看它目前的內容 */
export interface FileKeys {
  keys: FileKey[];
  /** 一定遮蔽的：私鑰的每一行、沒有 key 的 token */
  always: number;
  /** 不是文字：只在 push 與交接時比對 */
  binary: boolean;
  ssh_key: boolean;
  /** 有 GitLab、GitHub 的 token */
  connector: boolean;
}

export interface SecretFileView {
  /** Agent 在 /secrets/<name> 讀 */
  name: string;
  about: string;
  bytes: number;
  /** 讀得到；false 時這個環境的回合不會開始 */
  ready: boolean;
  /** 暫停中：檔案不在 /secrets */
  paused?: boolean;
}

export interface McpServerView {
  name: string;
  url: string;
  /** 登入用的 secret 名稱；null 為 OAuth 或不用登入 */
  secret: string | null;
  /** 可以使用它的 Agent */
  agents: string[];
}

export interface SshKeyView {
  name: string;
  /** `帳號@主機:port` */
  destinations: string[];
  /** 暫停中：key 沒有載入，也不允許連線 */
  paused?: boolean;
  /** 公鑰的指紋；私鑰讀不到時為 null */
  fingerprint: string | null;
  /** 要加進主機 authorized_keys 的一行；私鑰讀不到時為 null */
  authorized_key: string | null;
  /** 固定的主機指紋 */
  host_fingerprints: string[];
}

/** POST /api/environments/ssh/scan */
export interface SshScanned {
  host_key: string;
  fingerprint: string;
  /** 設定的 GitLab 主機 */
  gitlab: boolean;
}

/** POST /api/environments/ssh/add */
export interface SshAdded {
  key: SshKeyView;
  /** 簽章容器沒有在執行 (例如環境的第一把 key)：要執行 `uran start` 才能使用 */
  start: boolean;
}

/** 已存檔但沒有完全套用的部分 */
export type SshProblem = "egress" | "load" | "old_file";

/** POST /api/environments/ssh/edit */
export interface SshEdited extends SshAdded {
  problems: SshProblem[];
}

/** `pending_on` (等 session 結束後開始)、`on` (修改中)、`pending_off` (等 session 結束後收回)、`review` (待檢視) */
export type ClaudeEditPhase = "pending_on" | "on" | "pending_off" | "review";

export interface ClaudeEditView {
  phase: ClaudeEditPhase | string;
  minutes: number;
  /** 修改中時的到期時間 (epoch 毫秒) */
  until_ms: number | null;
  /** 待檢視：Environment 層的新內容、無法套用的變更與高風險的欄位 */
  proposal: ClaudeProposal | null;
}

export interface ClaudeProposal {
  settings: string;
  memory: string;
  lost: string[];
  risky: string[];
}

/** POST /api/environments/save (不含永久轉送：由轉送的 API 變更) */
export type EnvironmentSave = Omit<EnvironmentView, "components" | "components_job" | "crates_io" | "effective_domains" | "effective_packages" | "agents" | "container" | "forwards" | "ssh" | "secrets" | "secret_files" | "mcp" | "settings" | "claude_edit">;

export interface AutoRunView {
  run_id: number;
  agent: string;
  /** headless session id (16 個小寫 hex；舊紀錄為空字串) */
  session: string;
  /** 同一個 Agent 的第幾個執行 (core 在開始時取執行中沒用到的最小編號；舊紀錄為 0) */
  slot: number;
  task_id: number;
  task_title: string | null;
  started_ms: number;
  ended_ms: number | null;
  /** `done: …`、`failed: …` */
  result: string | null;
  /** 任務的來源 (舊版 core 沒有) */
  origin?: TaskOrigin | null;
  /** 這個 session 的用量 (hook 回報，僅供參考) */
  usage?: RunUsage | null;
}

/** 任務的來源：`mr`、`issue`、`repo` 或 `manual` */
export interface TaskOrigin {
  kind: string;
  project: string | null;
  iid: number | null;
  /** 只在 gitlab.url 之下的 https 網址 */
  url: string | null;
}

export interface RunUsage {
  tools: number;
  failures: number;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens?: number;
  cache_creation_tokens?: number;
  /** 金額 (百萬分之一 USD，claude -p 回合才有) */
  cost_micro_usd?: number;
  last_tool: string | null;
  last_ms: number | null;
}

export interface AutoAgentView {
  name: string;
  environment: string;
  running: AutoRunView[];
}

export interface AutoWaiting {
  task_id: number;
  title: string;
  agent: string | null;
  reason: string;
  origin?: TaskOrigin | null;
}

/** 處理中但沒有任務回合的任務；`state`：對話 (含 Thread) 的狀態或 `queued` (回合已排入)，其他為 `session` (接手的 session 還在執行)、`stuck` */
export interface AutoActive {
  task_id: number;
  title: string;
  agent: string;
  state: "queued" | "running" | "waiting" | "idle" | "review" | "failed" | "session" | "stuck" | "quota";
  chat_id: string | null;
  origin?: TaskOrigin | null;
}

/** GET /api/auto */
export interface AutoStatusView {
  agents: AutoAgentView[];
  /** 任務回合的時限 (分鐘，web.chat_minutes) */
  turn_minutes: number;
  gitlab_ready: boolean;
  /** 最多 100 筆 */
  waiting: AutoWaiting[];
  /** 等待中的總數 (大於 waiting 的筆數時為截斷) */
  waiting_total: number;
  /** 處理中但沒有任務回合的任務 (最多 100 筆，新的在前)：Thread 的任務、在對話或 session 中接手的；舊版 core 沒有 */
  active?: AutoActive[];
  active_total?: number;
  /** 新的在前 */
  history: AutoRunView[];
  /** 最近結束的任務 (完成序列，新的在前，最多 100 筆)：不論由 Auto、對話或 session 完成 */
  finished: FinishedView[];
  /** 今天 (core 的顯示時區) 以 `done`、`failed` 結束的任務數 */
  today_done: number;
  today_failed: number;
}

/** 完成序列的一項：結束的任務，或沒有結束任務的 Auto 執行 (重新排入、daemon 停止) */
export interface FinishedView {
  task_id: number;
  title: string | null;
  agent: string | null;
  /** `done`、`failed`、`cancelled`；執行沒有結束任務時為 `queued`、`stopped` */
  status: string;
  result: string | null;
  ended_ms: number;
  source: "auto" | "chat" | "session";
  origin?: TaskOrigin | null;
  /** Auto 執行的時間與用量 (只有 `auto`) */
  run?: AutoRunView | null;
}

export type CleanupItem = "package_cache" | "build_cache" | "tmp" | "trim";

/** GET /api/cleanup 的一項 */
export interface CleanupView {
  item: CleanupItem;
  /** 這台電腦有沒有這一項 */
  usable: boolean;
  running: boolean;
  last_ms: number | null;
  /** 上次釋放多少；引擎沒有回報時為 null */
  freed: number | null;
  /** 上次沒有超過設定的大小而沒清時，當時的大小 */
  left: number | null;
  /** 不自動清時為 null */
  next_ms: number | null;
  /** 到時間了但現在不能清的原因 */
  waiting: string | null;
  problem: string | null;
}

export interface MirrorView {
  project_id: number;
  project: string;
  bytes: number;
  fetched_ms: number | null;
  repos: number;
}

/** GET /api/settings/claude */
export interface ClaudeView {
  memory: string;
  settings: string;
  /** hooks/statusline.sh (空字串 = 沒有，用預設的狀態列) */
  statusline?: string;
  /** 加入的項目 (uran claude add 或 WebUI 的新增) */
  items?: ClaudeItem[];
  /** 登錄的 marketplace (uran claude marketplace add 或 WebUI) */
  marketplaces?: MarketItem[];
}

export interface MarketItem {
  name: string;
  /** 登錄時的來源 (github:、gitlab: 的分支或固定 commit) */
  source: string;
}

/** POST /api/settings/claude/marketplaces/browse：取得 marketplace.json 列出 plugin 與狀態 */
export interface MarketView {
  name: string;
  description: string;
  /** 取得的 marketplace (固定到 commit SHA) */
  root: string;
  plugins: MarketPlugin[];
}

export interface MarketPlugin {
  name: string;
  description: string;
  version?: string;
  /** not_installed、installed、update、unsupported */
  status: string;
  /** 已加入的項目 (`plugins/<名稱>`) */
  item?: string;
  /** 不支援的原因 */
  reason?: string;
}

/** 已加入的項目：key 為 `<種類>/<名稱>` (skills/pdf、plugins/review-kit) */
export interface ClaudeItem {
  key: string;
  files: number;
  bytes: number;
  /** 加入時的來源 (github:、gitlab:；本機路徑加入的沒有)，「更新」以它為預設值 */
  source?: string;
  /** 以分支、tag 或 marketplace 加入時的追蹤來源：「更新」以它重新取得 */
  track?: string;
}

export type ClaudeAddKind = "skill" | "rule" | "command" | "agent" | "output-style" | "hook" | "plugin";

/** POST /api/settings/claude/add：取得來源並預覽 (不寫入)；token 10 分鐘內以 /add/confirm 寫入 */
export interface ClaudeAddPreview {
  token: string;
  /** 要加入的項目 (`item` 為 `<種類>/<名稱>`)；來源是放了多個 skill 的資料夾時有多個，確認時一起寫入 */
  items: { item: string; replacing: boolean }[];
  /** 解析後的來源 (分支與 tag 已換成 commit SHA；記錄的就是它) */
  source?: string;
  /** `text`：會執行程式的檔案的內容 (最多 16 KiB，秘密遮蔽)；`binary`：無法顯示內容。太長時只有一部分，總數見 files_total */
  files: { path: string; bytes: number; binary?: boolean; text?: string | null }[];
  files_total: number;
  bytes_total: number;
  binaries: number;
  /** 來源中不屬於任何 skill、沒有加入的檔案數 */
  ignored: number;
  /** 會執行程式的原因 */
  runs_code: string[];
  note?: string | null;
  expires_in: number;
  /** 會執行程式或有二進位檔時要輸入的字 (來源的 repo，例 `acme/kit`)；沒有時不必輸入 */
  confirm?: string | null;
}

export interface ClaudeChanged {
  item: string;
}

/** `POST /api/agents/file` 的結果：存好的內容在頁面上的樣子 (遮蔽秘密與隱藏字元) 與它的 SHA-256 (下一次儲存的 `base`) */
export interface AgentFileSaved {
  text: string;
  sha256: string;
}

/** POST /api/settings/claude/save：needs_confirm 不為空且 saved 為 false 時，確認後帶 confirmed 再送 */
export interface ClaudeSaved {
  saved: boolean;
  needs_confirm: string[];
}

export interface ForwardView {
  environment: string;
  /** 主機的 port (網址用這個) */
  port: number;
  /** 容器內的 port (db 為 5432) */
  container_port: number;
  /** 暫時轉送的結束時間；永久轉送為 null */
  until_ms: number | null;
  /** 永久轉送 (寫在設定，重啟後仍會轉送) */
  permanent: boolean;
  /** 正在轉送；false 時容器沒在執行或 port 被占用 (每 30 秒重試) */
  active: boolean;
  /** 轉送內建 PostgreSQL (`environment` 為空字串)；舊版 core 沒有這個欄位 */
  db?: boolean;
  /** 還沒開始時，最近一次失敗的原因 */
  error?: string | null;
  /** 其他主機的轉送：在這台電腦的 port */
  local_port?: number;
  /** 其他主機的轉送：在這台電腦開不了的原因 */
  local_error?: string;
  /** HTTPS 名稱：網址是 `https://<名稱>.localhost:<port>` (`port` 為 `web.dev_port`) */
  https?: string | null;
}

/** POST /api/forwards/start */
export interface ForwardStart {
  environment: string;
  /** 容器內的 port */
  port: number;
  /** 主機的 port (1024 以上；省略時同容器的 port；永久轉送與 HTTPS 不可指定) */
  host_port?: number;
  /** HTTPS 名稱 */
  https?: string;
  minutes: number;
  permanent: boolean;
}

/** POST /api/forwards/stop：主機的 port 與對象 (Environment；省略時為內建 PostgreSQL) */
export interface ForwardStop {
  port: number;
  environment?: string;
  /** 停止 HTTPS 轉送：它的名稱 */
  https?: string;
  /** 停止永久轉送 (從設定移除)；省略時只停止暫時轉送 */
  permanent?: true;
}

export interface ListeningPort {
  environment: string;
  port: number;
  process: string;
}

/** POST /api/approvals/{id}/approve：套件請求、轉移等核准後立即套用的結果 */
export interface ApproveResult {
  applied?: string;
}

/** bot 在 MR 上的 draft note (`gitlab.mr.comment_draft`)；`drafts` 最多 20 則 (也是一次送出的上限) */
export interface DraftList {
  total: number;
  drafts: DraftView[];
}

export interface DraftView {
  id: number;
  /** 內容 (純文字顯示) */
  note: string;
  truncated: boolean;
  path: string | null;
  line: number | null;
  reply: boolean;
  /** 建立這則 draft 的任務 (null：不知道，例如舊版、comment_on 或在 GitLab 上建立的) */
  task_id: number | null;
  /** 建立它的任務已結束而沒有完成 (失敗、取消、被新的 commit 取代) */
  task_ended: boolean;
}

/** 確定送出的數量 (中途失敗時 `failed` 為原因，其餘未送出) */
export interface Published {
  published: number;
  total: number;
  failed?: string;
}

/** agent 提出的回覆 (`propose_reply`)：markdown 原文 */
export interface ReplyView {
  id: number;
  task_id: number;
  agent: string;
  kind: "mr" | "issue" | string;
  project: string;
  iid: number;
  body: string;
  sha256: string;
  status: ApprovalStatus | string;
  edited: boolean;
}

export interface AuditSummary {
  tool_calls: number;
  tool_failures: number;
  rejected_tools: number;
  egress: number;
  egress_blocked: number;
  package_requests: number;
  package_denied: number;
  unparsed: number;
  missing: string[];
}

/** 稽核紀錄可以篩選的結果 (與伺服器的 OutcomeFilter 相同；全部為 `all`) */
export type RecordOutcome = "failed" | "blocked" | "denied";
export type RecordKind = "tools" | "rejected" | "hosts" | "packages";

/** Prospero 的一筆紀錄 (欄位意義依 kind，見 docs/protocol.md) */
export interface AuditRecord {
  ts: string;
  agent: string;
  name: string;
  group: string;
  detail: string;
  outcome: string;
}

export interface RecordPage {
  entries: AuditRecord[];
  total: number;
}

export type HostCategory = "main" | "changes" | "logins" | "views" | "gitlab" | "all";
export type HostOrigin = "all" | "cli" | "web" | "daemon";

/** GET /api/terms：以 Claude 訂閱 (OAuth) 執行他人請求的條款風險 (判斷在 core) */
export interface TermsView {
  auth: "oauth" | "api_key";
  /** single：OAuth 一人 (說明)；blocked：OAuth 多人 (停止)；key_missing：API key 多人、容器沒有 key (停止) */
  level: "none" | "single" | "blocked" | "key_missing";
  /** 可觸發的人 (不含 bot) */
  people: string[];
  environments: string[];
  message?: string | null;
}

/** POST /api/settings/config/check：儲存前的檢查 (不寫入) */
export interface ConfigCheck {
  would_block: boolean;
  message?: string | null;
}

export interface PendingItem {
  kind: string;
  count: number;
  /** 發生的時間 (epoch 毫秒)；沒有時為 null (伺服器沒給時也沒有) */
  at_ms?: number | null;
  /** `questions`：最早的提問所屬的任務 (其他種類沒有) */
  task_id?: number;
}

export type LogSource = "egress" | "portia" | "db" | "audit" | "telemetry" | "miranda" | "oberon" | "egress-oberon" | "agent" | "titania" | "tasks" | "daemon";

export interface LogEntry {
  /** epoch 毫秒；讀不出時間的行為 null */
  ts_ms: number | null;
  source: string;
  message: string;
}

export interface LogView {
  /** 舊到新 */
  entries: LogEntry[];
}

/** GET /api/learn/review */
export interface LearnReviewView {
  items: LearnCandidate[];
  /** 下載紀錄達到報表的上限：可能有套件沒有列出 */
  truncated: boolean;
  /** 名稱不合法而略過的 (最多 50 個) */
  skipped: string[];
}

/** 學習期間 Portia 看到的一個套件 */
export interface LearnCandidate {
  ecosystem: Ecosystem;
  name: string;
  /** 下載過的版本 (最多 20 個) */
  versions: string[];
  /** 下載次數 (所有版本) */
  count: number;
  first_ms: number | null;
  last_ms: number | null;
  /** 發出請求的 Environment */
  clients: string[];
  /** 名稱像這個熱門或已允許套件的 typosquat；沒有為 null */
  similar_to: string | null;
}

export interface LearnView {
  /** `off`、`active`、`review` */
  state: string;
  started_ms: number | null;
  until_ms: number | null;
}

export interface TaskEvent {
  ts: string;
  actor: string;
  event: string;
}

export interface TaskDetail {
  events: TaskEvent[];
  /** MR、Issue 的 GitLab 網址 (只在 gitlab.url 之下時提供) */
  url: string | null;
  /** `mr`、`issue`、`repo`、`manual` (舊版 core 沒有) */
  kind?: string | null;
  iid?: number | null;
  /** 專案的 GitLab 網址 (只在 gitlab.url 之下時提供) */
  repo_url?: string | null;
  /** 任務本身 (清單外的舊任務也能顯示；舊版 core 沒有) */
  task?: TaskView | null;
}

/** GET /api/sessions：不含 session id 與 token */
export interface SessionItem {
  current: boolean;
  created_ms: number;
  last_ms: number;
}

// ---- 總覽 (proto 的 dashboard 模組) ----

/** 配額窗口：已用 0..100 (整數)、重置時間 (epoch 秒) */
export interface QuotaWindow {
  used: number;
  resets_at: number;
}

/** GET /api/quota：agent 的 statusLine 回報的最新一筆 (agent 可以偽造，僅供參考) */
export interface QuotaView {
  agent: string | null;
  /** epoch 秒 */
  updated: number | null;
  five_hour: QuotaWindow | null;
  seven_day: QuotaWindow | null;
}

export type DashboardRange = "1h" | "24h" | "7d";

export interface TrendBucket {
  done: number;
  failed: number;
  approvals: number;
}

export interface DashboardAgent {
  name: string;
  run_ms: number;
  done: number;
  failed: number;
  tools: number;
  tool_failures: number;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens?: number;
  cache_creation_tokens?: number;
  /** 金額 (百萬分之一 USD，claude -p 回合才有) */
  cost_micro_usd?: number;
  /** 每格：0 無、1 有活動、2 送出核准請求、3 tool 失敗 */
  strip: number[];
}

export interface ReviewView {
  agent: string;
  name: string;
  repo: string;
  items: number;
  tagged: number;
  tags: Record<string, number>;
}

export interface DecoyLock {
  environment: string;
  path: string;
  events: string[];
  at: string;
}

/** GET /api/dashboard?range= */
export interface DashboardView {
  from_ms: number;
  bucket_ms: number;
  trend: TrendBucket[];
  approvals: { requested: number; decided: number; avg_response_s: number | null; expired: number };
  agents: DashboardAgent[];
  reviews: ReviewView[];
  /** 鎖檔讀不到時為 null */
  decoys: DecoyLock[] | null;
  /** 設定中的 Agent */
  agent_meta: AgentMeta[];
  /** Environment 的固定 IP (egress 紀錄的來源 IP → Environment) */
  env_ips: { environment: string; ip: string }[];
  /** 主機稽核讀不到：security、gitlab 為空不代表沒有事件 */
  audit_error?: boolean;
  /** 安全事件 (最近 7 天，新到舊)：kind 為 decoy、watch_failed、login_failed、secret */
  security: SecurityEvent[];
  /** GitLab 操作 (範圍內，新到舊)：kind 為 issue、mr、push、pull、other；result 為 ok、pending、error */
  gitlab: GitlabEvent[];
  /** 範圍內各類型的數量 (清單截斷前；舊的 core 沒有) */
  gitlab_counts?: { issue: number; mr: number; push: number; pull: number; other: number };
  gitlab_polled_ms: number | null;
  /** agent 登記的 repo */
  /** state：synced、diverged (與 origin 不同)、no_remote、detached、unknown */
  repos: { agent: string; path: string; project: string; created_ms: number; state: string; ahead?: number | null; dirty?: boolean | null; index_only?: boolean; updated_ms?: number | null; bytes: number | null }[];
  /** 系統用量的趨勢 (千分比，與 trend 同格數；沒有取樣的格為 null) */
  system: (SystemPoint | null)[];
}

export interface SystemPoint {
  cpu: number | null;
  ram: number | null;
  swap: number | null;
  disk: number | null;
}

export interface AgentMeta {
  name: string;
  environment: string;
  model: string | null;
  concurrency: number;
  repos: number;
}

/** 安全事件：action 為 stopped、stop_failed、unwatched、refused、blocked、notified、pushed */
export interface SecurityEvent {
  ts_ms: number;
  kind: string;
  target: string;
  action: string;
  /** 相關的 Environment (誘餌) */
  environment?: string;
  /** 原因 (監看失敗) 或次數 (登入失敗) */
  detail?: string;
}

export interface GitlabEvent {
  ts_ms: number;
  kind: string;
  op: string;
  project: string;
  agent: string;
  result: string;
  iid?: number | null;
  detail?: string;
  reason?: string;
  /** 任務的來源：mr、issue、repo */
  source?: string;
}

// ---- 對話 (proto 的 chats 模組；docs/web/chats.md) ----

/** 等待回答的權限詢問 */
export interface PermitView {
  request_id: string;
  tool: string;
  /** tool 的輸入 (JSON 文字；遮蔽秘密、截到 16 KiB) */
  input: string;
  truncated: boolean;
  /** 完整輸入的 SHA-256 (小寫 hex) */
  sha256: string;
  /** 自動拒絕的時間 (epoch 毫秒) */
  expires_ms: number;
  /** 可以暫時或永久允許的規則 (編輯 `CLAUDE.md`、`.claude/`) */
  grantable?: string;
  /** 同一批之後的呼叫，Agent 還沒問到，可以先允許；還沒開始計時 */
  queued?: boolean;
  /** 主對話正在決定 (你仍可回答) */
  with_parent?: boolean;
  /** 內容命中的掃描規則與位置，或掃描要詢問的原因：只由你回答 */
  scan?: string;
}

/** 允許並延長：1 小時、這段對話、永久 (改為通知) */
export type PermitGrant = "hour" | "chat" | "always";

/** `running`、`waiting`、`idle`、`failed`、`closed` */
export type ChatState = "running" | "waiting" | "review" | "idle" | "failed" | "closed";

export interface ChatView {
  id: string;
  agent: string;
  environment: string;
  /** `web`、`auto`、`flow`、`lobby` */
  origin: string;
  state: ChatState | string;
  task_id: number | null;
  title: string;
  turn: number;
  created_ms: number;
  updated_ms: number;
  /** 等待回答的權限詢問 (`waiting` 時) */
  /** 還沒回答的權限詢問 (可以同時好幾個，`queued` 的在後)；清單為空，只在事件頁帶上 */
  permits: PermitView[];
  /** Thread 所屬的主對話；主對話與一般對話為 null */
  parent?: string | null;
  /** Thread 最後一次 `report` */
  report?: ChatReport | null;
  /** 這段對話開過的 Thread 數 (含已封存的) */
  threads?: number;
  /** 流程的步驟：哪次執行、從哪段對話開始，與執行在哪台主機 (`.` 為連進來的電腦，同一台時沒有)；只有事件頁帶上 */
  flow?: { run: number; chat?: string | null; host?: string } | null;
  /** 這段主對話在哪些主機開過 Thread：加入的主機的名稱，`.` 為連進來的電腦 (只有事件頁帶上) */
  thread_hosts?: string[];
  /** 主對話在另一台主機的 Thread：主對話的 Agent (`<主機>:<Agent>`) 與加入的主機的名稱 (連進來的電腦為 null)；只有事件頁帶上 */
  main?: { agent: string; host?: string | null } | null;
  /** 回合進行中排入的訊息 (Agent 做完目前這一步就收到，來不及的成為下一個回合；只有事件頁帶上) */
  queued?: QueuedView[];
  /** agent 以 Task 工具列出的計畫 (文字是 agent 寫的，core 已遮蔽、截斷，只以純文字顯示) */
  plan?: PlanView | null;
  /** 最近一個回合實際使用的模型 (claude 的 init 回報)；還沒有回合或剛改過時為 `turn_model` */
  model?: string | null;
  /** 這段對話指定的模型 (在對話中選的，或開 Thread 時指定的)；沒指定為 null (Agent 的設定) */
  turn_model?: string | null;
  /** 這段對話指定的 effort (同上) */
  effort?: string | null;
  /** 有還沒回答的選擇題 (舊版 core 沒有這個欄位) */
  asked?: boolean;
  /** 等配額重置後續跑；沒有等待時省略 */
  quota_wait?: QuotaWaitView | null;
  /** 讀到疑似指示，對外的動作要你核准，直到解除：原因 (`lib/scan.ts` 的 heldText) */
  scan_hold?: string | null;
  /** 等其他主機連上才送的工作 (只有事件頁帶上，以下同) */
  unsent?: FarWork[];
  /** 替哪一台主機的大廳開的 */
  lobby_host?: string;
}

/** 還沒送出的一件；`agent`：要開的 Thread 的 Agent，傳給已有的 Thread 時省略 */
export interface FarWork {
  id: number;
  host: string;
  agent?: string;
  text: string;
}

/** Agent 分享給其他主機的 server (`/api/hosts/servers`)；其他主機的 Agent 為 `<主機>:<Agent>` */
export interface ServerView {
  id: string;
  from: string;
  to: string;
  environment: string;
  /** 在它的容器內的 port */
  port: number;
  /** 對方的容器內以 localhost 的這個 port 連 */
  local: number;
  expires_ms: number;
}

/** 對話大廳 (`/api/lobby`，docs/web/lobby.md) */
export interface LobbyTopics {
  /** 最近有動靜的在前 */
  topics: LobbyTopic[];
  truncated: boolean;
  /** 每則訊息可以接力幾次 */
  mentions: number;
}

export interface LobbyTopic {
  id: number;
  updated_ms: number;
  /** 舊到新 */
  messages: LobbyMessage[];
  /** 沒有帶上的較舊訊息數 (第一則一定帶上) */
  skipped: number;
  seats: LobbySeat[];
  /** 接力次數用完、等你按「繼續」；message 是起頭的訊息 */
  held?: { message: number; count: number }[];
}

export interface LobbyMessage {
  id: number;
  /** 寫的 Agent；使用者寫的省略 */
  agent?: string;
  chat?: string;
  text: string;
  /** @ 了誰 */
  to: string[];
  /** 其中還沒送達的 */
  held?: string[];
  /** 寫的對話處理過不受信任的任務：其他 Agent 讀不到 */
  untrusted?: boolean;
  created_ms: number;
}

/** 一個 Agent 在話題中的對話 */
export interface LobbySeat {
  agent: string;
  chat: string;
  /** `queued` (等著開始)、`gone` (不能再接著說)，其他同 ChatView.state */
  state: string;
  done: number;
  total: number;
  current?: string;
  permits?: PermitView[];
  approval?: boolean;
  error?: string;
  resume_ms?: number;
  /** 在其他主機，而那台現在沒連上 */
  offline?: boolean;
}

/** 對話在等配額重置 (`docs/tasks.md`「配額用完後續跑」) */
export interface QuotaWaitView {
  /** `5h`、`7d` */
  window: string;
  /** 續跑的時間 (ms) */
  resume_ms: number;
  /** 第幾次因配額中斷 */
  attempts: number;
  /** `limit` 回合被擋下、`agent` Agent 預約 */
  source: string;
  /** Agent 預約時留下的交接 (不可信的文字，只以純文字顯示) */
  note?: string | null;
}

/** 對話清單 (`/api/chats`) 與已封存的 Thread (`/api/chats/threads`) 只帶進度，`steps` 為空；事件頁與未封存的 Thread 帶完整的項目 */
export interface PlanView {
  done: number;
  total: number;
  /** 進行中的第一項 */
  current: string | null;
  steps: PlanStep[];
}

export interface PlanStep {
  text: string;
  /** `pending`、`in_progress`、`completed` */
  status: "pending" | "in_progress" | "completed" | string;
}

export interface QueuedView {
  id: number;
  text: string;
  created_ms: number;
  /** 主對話送給這個 Thread 的：主對話的 Agent；你自己的省略 */
  from?: string;
}

/** `POST /api/chats/upload`：一段的結果；`done`：檔案完整了 */
export interface ChatUploaded {
  id: string;
  done: boolean;
}

/** `GET /api/chats/jobs`：這段對話的背景工作，先開始的在前 */
export interface ChatJobs {
  jobs: ChatJob[];
}
export interface ChatJob {
  /** `uran-bg` 啟動的 (Agent 共用)；沒有時為這個回合留在背景的指令 */
  name?: string;
  pid: number;
  start: number;
  command: string;
  seconds: number;
}
/** `GET /api/chats/job-log`：`uran-bg` 的最後幾行輸出 */
export interface ChatJobLog {
  text: string;
  more: boolean;
}

/** `GET /api/chats/commands`：這個 Agent 的對話可以用的 `/名稱` */
export interface SlashCommands {
  commands: SlashCommand[];
}
export interface SlashCommand {
  name: string;
  description?: string;
  /** 參數的說明 */
  hint?: string;
  /** 只有寫在訊息開頭才有效 */
  start_only?: boolean;
}

/** `/api/chats/threads` */
export interface ThreadList {
  threads: ChatView[];
  truncated: boolean;
}

/** Thread 以 `report` 回報：`review_ready`、`blocked`、`note` */
export interface ChatReport {
  status: string;
  summary: string;
  ts_ms: number;
}

/** kind：`user`、`text`、`tool_use`、`tool_result`、`permit` (allow 為 null：詢問；true/false：回答)、`turn_end` */
export interface ChatEvent {
  seq: number;
  ts_ms: number;
  turn: number;
  kind: string;
  /** `user` 的文字來自主對話，或 `permit` 由主對話代答 (主對話的 Agent 名稱) */
  from?: string;
  text?: string;
  tool?: string;
  /** tool 的輸入 (JSON 文字) */
  input?: string;
  /** tool 呼叫的 id：結果依它接到呼叫 (之前記錄的事件沒有) */
  tool_use_id?: string;
  /** `permit`：詢問的 id，回答依它接到詢問 (之前記錄的事件沒有) */
  request_id?: string;
  /** tool 的結果是錯誤、回合失敗、權限詢問被拒絕 */
  error?: boolean;
  allow?: boolean | null;
  duration_ms?: number | null;
  /** 回合的用量 (claude 回報的 token 數) */
  input_tokens?: number | null;
  output_tokens?: number | null;
  /** 內容超過上限被截斷 */
  truncated?: boolean;
  /** `tool_result`：結果裡的圖片 */
  images?: ChatImage[];
  /** `text`：Agent 建議你的回答 */
  replies?: string[];
  /** `text`：Agent 在回覆哪一則 (事件的 seq 與內容的開頭) */
  reply?: { seq: number; text: string };
}

/** tool 結果裡的一張圖片 (Agent 提供的，類型與寬高由 core 依檔頭判斷) */
export interface ChatImage {
  mime: string;
  width: number;
  height: number;
  bytes: number;
  offset: number;
  sha256: string;
  /** 沒有保存的原因：off、type、size、pixels、count、full、error */
  skipped?: string;
}

/** `GET /api/chats/image`：一段內容 (各自編碼的 base64)；`parts` 為 0 時圖片已清除 */
export interface ImagePart {
  mime: string;
  data: string;
  parts: number;
}

/** `GET /api/chats/file`：檢視對話提到的檔案；`path`、`bytes` 只在找到一個可以檢視的檔案時有值 */
export interface FileView {
  state: "text" | "other" | "folder" | "many" | "missing" | "refused" | "stopped";
  path: string;
  /** 在 Agent 那台主機上的路徑 (只有 workspace 的) */
  host_path: string | null;
  bytes: number;
  text: string;
  truncated: boolean;
  /** 同名的檔案 */
  matches: string[];
  /** 執行 WebUI 的這台用哪個 App 開文字檔；`folder` 為只能打開所在的資料夾 */
  app: string;
}

/** `POST /api/chats/files`：依序對應要問的路徑；null 為不知道 (容器沒有在執行、不在看得到的位置) */
export interface FilesThere {
  there: (boolean | null)[];
}

/** `POST /api/chats/file-open`：在電腦上開啟對話提到的檔案 */
export interface FileOpened {
  state: "opened" | "revealed" | "many" | "missing" | "refused" | "folder" | "large" | "stopped" | "noapp";
  /** 開的是唯讀的副本 */
  copy: boolean;
  /** 同名的檔案 */
  matches: string[];
}

export interface BrowserTab {
  id: string;
  url: string;
  title: string;
}

/** `GET /api/chats/browser`：Agent 正在用的瀏覽器最新的畫面；`data` (JPEG 的 base64) 只在有新的畫面時才有 */
export interface BrowserView {
  seq: number;
  open: boolean;
  /** 開著的分頁，新的在前 */
  tabs: BrowserTab[];
  /** 畫面是哪一個分頁 */
  shown: string;
  /** 你選了這個分頁；否則是最後開的 */
  picked: boolean;
  /** 你接手中，Agent 的瀏覽器操作停住 */
  held: boolean;
  /** 可以接手 */
  holdable: boolean;
  width: number;
  height: number;
  data: string | null;
  /** 開不了的原因：`chromium` 為沒有安裝 Chromium */
  problem?: string;
}

/** 畫面上的元素；位置是頁面的 CSS 像素，`width`、`height` 是畫面的大小。`label` 由頁面提供 */
export interface PageElement {
  x: number;
  y: number;
  w: number;
  h: number;
  label: string;
}
export interface ElementList {
  width: number;
  height: number;
  elements: PageElement[];
}

export type ArtifactKind = "html" | "svg" | "markdown" | "mermaid" | "image";
export interface ArtifactView {
  id: string;
  title: string;
  /** 檔名 */
  name: string;
  kind: ArtifactKind;
  /** 做出它的對話與 Agent；是 Thread 時 `main` 為主對話 */
  chat: string;
  chat_title: string;
  agent: string;
  main: string | null;
  updated_ms: number;
  /** 要你選的；`waiting` 為還沒選，`answer` 為選了哪一個 */
  options: string[];
  recommended: string | null;
  waiting: boolean;
  answer: string | null;
  /** 由新到舊；查全部時只有最新的一版 */
  versions: { version: number; bytes: number; created_ms: number }[];
}
export interface ArtifactList {
  artifacts: ArtifactView[];
  /** 還有更早的沒列出 */
  truncated: boolean;
}
/** 存下對話中寫到的檔案：打不開時沒有編號，`problem` 為原因 */
export interface ArtifactOpened {
  id: string;
  version: number;
  problem: string | null;
}
/** 一段內容 (base64)；`parts` 為 0 時已刪除 */
export interface ArtifactPart {
  data: string;
  parts: number;
}

export interface ChatEventsPage {
  chat: ChatView;
  events: ChatEvent[];
  /** 還有更多事件 (以最後一筆的 seq 再讀) */
  more: boolean;
}

export interface DiffView {
  /** Agent 登記的 repo */
  repos: string[];
  diff: string;
  /** 超過約 768 KiB，diff 只有前面的完整行 */
  truncated: boolean;
  /** Environment 的容器在執行；沒在執行時不讀取，diff 為空字串 */
  running: boolean;
}

/** `GET /api/chats`：最近有活動的在前，最多 200 段 */
export interface ChatList {
  /** `host`：合在一起時所在的主機 (lib/hosts) */
  chats: (ChatView & { host?: string })[];
  /** 還有更舊的對話沒有列出 */
  truncated: boolean;
  /** 還沒結束的流程 */
  runs?: (FlowRun & { host?: string })[];
}

export interface ChatStarted {
  id: string;
}

/** 支援私有 registry 的生態系 (PyPI 不支援) */
export type UpstreamEcosystem = "npm" | "nuget";
export const UPSTREAM_ECOSYSTEMS: readonly UpstreamEcosystem[] = ["npm", "nuget"];
/** 上游把套件 redirect 到公有 registry 時：拒絕，或視為沒有這個套件而改查下一個上游 */
export type PublicRedirect = "deny" | "next";

/** 流程的一個步驟 (proto 的 flows.rs)；agents 空的是使用者做 */
export interface FlowNode {
  id: string;
  name: string;
  /** 這台的 `<Agent>`，或其他主機的 `<主機>:<Agent>` */
  agents: string[];
  text: string;
  outcomes: string[];
  /** 多個 Agent：選第一個結果的人數達到這個數字時為第一個結果 */
  need: number | null;
  /** 等每個連進來的步驟都做完 */
  all: boolean;
  /** 再做一次時用新的對話 */
  fresh: boolean;
  /** 做這一步的 Agent 可以改流程 */
  edits?: boolean;
  /** 文字是哪個 Agent 寫的；沒有時是使用者寫的 (由 core 記錄，不採用送出的) */
  by?: string;
  x: number;
  y: number;
}
export interface FlowEdge {
  from: string;
  /** 步驟的 id 或 `end` */
  to: string;
  /** 只在選了這個結果時走；null 為每次都走 */
  when: string | null;
}
export interface FlowDef {
  start: string;
  max_runs: number;
  nodes: FlowNode[];
  edges: FlowEdge[];
}
export interface FlowBrief {
  id: number;
  rev: number;
  name: string;
  steps: number;
  updated_ms: number;
  /** 較舊的主機沒有 */
  shape?: FlowShape;
}
/** 流程的樣子，只夠畫縮圖 */
export interface FlowShape {
  /** 每個步驟的位置 */
  nodes: [number, number][];
  /** 從第幾個步驟到第幾個；null 為結束 */
  edges: [number, number | null][];
  agents: string[];
}
/** GET /api/flows/versions：新的在前，第一個是目前的 */
export interface FlowVersion {
  rev: number;
  name: string;
  saved_ms: number;
  /** 哪個 Agent 改的；沒有時是使用者 */
  agent?: string;
  /** 和前一版差在哪裡 (lib/flowChange.ts) */
  changes: string[];
}
/** GET /api/flows/flow */
export interface FlowView {
  id: number;
  rev: number;
  name: string;
  def: FlowDef;
  updated_ms: number;
}
export type RunStatus = "running" | "waiting" | "limit" | "failed" | "stuck" | "done" | "stopped";
export interface FlowRun {
  id: number;
  flow: number;
  name: string;
  text: string;
  status: RunStatus | string;
  created_ms: number;
  updated_ms: number;
  /** 從哪段對話開始的 */
  chat?: string | null;
  /** 由哪個 Agent 提出；你自己開始的沒有 */
  agent?: string | null;
  /** 在等你回答權限詢問的步驟對話 */
  asks?: string | null;
}
/** GET /api/flows */
export interface FlowList {
  flows: FlowBrief[];
  runs: FlowRun[];
}
export interface FlowSeat {
  agent: string;
  chat: string | null;
  chat_state: string | null;
  done: boolean;
  outcome: string | null;
  text: string;
  /** 結果太多，較舊的不帶內容 */
  cut: boolean;
  error: string | null;
  /** 對話在哪台主機 (同 `ChatView.flow`)；同一台時沒有 */
  host?: string;
  /** 在其他主機，現在連不上 */
  off?: boolean;
}
export interface FlowStep {
  node: string;
  name: string;
  nth: number;
  /** `run`、`wait` (等你)、`limit`、`failed`、`done`、`left` (跳過) */
  state: string;
  outcome: string | null;
  note: string;
  from: string[];
  seats: FlowSeat[];
  started_ms: number;
  ended_ms: number | null;
}
/** GET /api/flows/run */
export interface FlowRunDetail {
  /** 流程內容的指紋：修改這次的流程時送回 */
  rev: string;
  run: FlowRun;
  def: FlowDef;
  steps: FlowStep[];
  ended: string[];
}

/** GET /api/schedules：一個定期排程 (`recurring`)、對話的稍後喚醒 (`wake`) 或盯的 MR (`watch`) */
export interface ScheduleView {
  id: number;
  kind: string;
  /** 盯 MR 的對象：`reviewer <名稱>` 或以逗號分隔的 `group/project!iid` */
  on: string | null;
  /** 盯的 MR 的 pipeline 結束時也喚醒：`failed`、`success`、`all`；不喚醒時沒有 */
  pipelines?: string;
  agent: string;
  /** 稍後喚醒、盯 MR 的對話 */
  chat: string | null;
  title: string;
  text: string;
  cron: string | null;
  /** `active`、`proposed` (Agent 提出，等你啟用)、`paused` */
  state: string;
  same_chat: boolean;
  catch_up: boolean;
  by_agent: boolean;
  created_ms: number;
  next_ms: number | null;
  last_ms: number | null;
  /** `started`、`done`、`failed`、`missed`、`skipped` */
  last_result: string | null;
  note: string | null;
  /** 上一次的對話；這一次開始不了時為 null */
  last_chat: string | null;
  last_chat_state: string | null;
}

/** 內建規則與動作的模式，由嚴到寬 */
export const PERMISSION_MODES = ["deny", "ask", "notify", "silent"] as const;
export type PermissionMode = (typeof PERMISSION_MODES)[number];

/** GET /api/settings/permissions：一條內建規則或一個要核准的動作 */
export interface PermissionView {
  /** 規則 (`Bash(git config *)`) 或動作 (`package`) */
  name: string;
  /** 分類：`action`，或規則的風險分類 */
  kind: string;
  mode: PermissionMode;
  default: PermissionMode;
}

/** GET /api/reviews：等你審查的一則留言，與最近處理完的 (docs/web/reviews.md) */
export interface CommentReviewView {
  id: number;
  agent: string;
  /** 寫這則留言的對話 */
  chat: string | null;
  /** 那段對話的標題；已刪除時為 null */
  title: string | null;
  kind: GitLabKind;
  project_id: number;
  path: string;
  iid: number;
  /** `comment`、`request_changes`、`reviewed` (審查的總結)、`labels`、`reviewers` */
  source: string;
  file: string | null;
  line: number | null;
  /** 行號是修改前的 */
  old_side: boolean;
  discussion: string | null;
  reply_to: number | null;
  /** label、reviewer 的變更；留言為 null */
  change: ReviewChange | null;
  /** markdown；改過時為改過的 */
  body: string;
  edited: boolean;
  choice: "send" | "drop" | null;
  /** `open`、`sending`、`sent`、`dropped` */
  state: string;
  /** 沒送出的原因 */
  note: string | null;
  /** 為什麼提出；Agent 沒寫時為 null */
  why: string | null;
  /** 相關的檔案、commit、MR、Issue */
  refs: string[];
  created_ms: number;
  updated_ms: number;
}

/** label 或 reviewer 的變更；`keep`：你留下的，`starts`：加上後 bot 會開始工作 */
export interface ReviewItem {
  name: string;
  keep: boolean;
  starts: boolean;
}
export interface ReviewChange {
  add: ReviewItem[];
  remove: ReviewItem[];
}

/** GET /api/restored：從備份還原後先暫停的一件事 (docs/backup.md) */
export interface RestoredView {
  id: number;
  /** `message`、`thread`、`notice`、`agent`、`quota`、`schedule`、`wake`、`watch`、`flow`、`task` */
  kind: string;
  agent: string | null;
  chat: string | null;
  /** 對話的標題 */
  title: string | null;
  text: string;
}

/** GET /api/memories：另一台的 Agent 改了記憶，等你決定 (docs/hosts.md「記憶」) */
export interface MemoryView {
  from: string;
  agent: string;
  /** 看到的內容：之後又改過時要重看 */
  digest: string;
  files: MemoryFile[];
  /** 已收下，等這台的 Agent 做完回合 */
  waiting: boolean;
  /** 太長，沒有全部列出 */
  cut: boolean;
}

export interface MemoryFile {
  /** `memory/<檔名>.md`、`CLAUDE.md`、`lessons` */
  name: string;
  kind: "add" | "edit" | "delete";
  hunks: { line: number; old: string[]; new: string[]; clash: boolean }[];
  /** 看不見的字元有幾個 */
  hidden: number;
  /** 記憶索引超過會載入的長度 */
  long: boolean;
}

/** GET /api/db/pair：PostgreSQL 的一主一備 (docs/hosts.md「資料庫」) */
export interface DbPairView {
  enabled: boolean;
  state: "single" | "ok" | "offline" | "copying" | "working" | "choose";
  /** 另一台；沒有取名時為空字串，沒有備庫時為 null */
  peer: string | null;
  /** 由這台決定 (加入主機的那台) */
  decides: boolean;
  here: DbNodeView;
  there: DbNodeView | null;
  /** 備庫落後的位元組數；沒有接上時為 null */
  lag: number | null;
  problem: string | null;
  /** 可以當備庫的主機 */
  hosts: { name: string; size: number | null; problem: string | null }[];
}

export interface DbNodeView {
  primary: boolean;
  copying: boolean;
  /** 沒有在執行時為 null */
  size: number | null;
  last_write: number | null;
}

export type DbAction = "standby" | "stop" | "promote" | "keep_here" | "keep_there" | "switch_here" | "switch_there";

/** GET /api/confirmations/context、GET /api/reviews/context：那個回合說的話與改的檔案；找不到時 moment 為 null */
export interface MomentView {
  moment: Moment | null;
}
export interface Moment {
  chat: string;
  seq: number;
  said: { user: boolean; text: string; truncated: boolean }[];
  edits: EditView[];
  related: boolean;
  more: boolean;
}
/** 一處修改；整個檔案寫入時 `old` 為 null */
export interface EditView {
  path: string;
  old: string | null;
  new: string;
  truncated: boolean;
}

/** GET /api/confirmations：Agent 先做的一個決定 (docs/web/confirmations.md) */
export interface ConfirmationView {
  id: number;
  /** `open`、`sending`、`later`、`agreed`、`changed`、`withdrawn` */
  state: string;
  agent: string;
  question: string;
  chose: string;
  undo: string;
  /** 為什麼這樣決定；之前記下的為 null */
  why: string | null;
  others: { name: string; note: string }[];
  /** 相關的檔案、commit、MR、Issue、網址 */
  refs: string[];
  /** 由哪段對話讀相關的檔案；都刪除時沒有 */
  files: string | null;
  /** 對話是 Thread 時，最上層主對話的標題 */
  lead: string | null;
  /** 你寫的「修改」 */
  answer: string | null;
  /** 撤回的原因，或沒有送出的原因 */
  note: string | null;
  untrusted: boolean;
  /** 相同的問題提出過幾次 */
  times: number;
  created_ms: number;
  updated_ms: number;
  chat: string;
  title: string;
  /** 對話已刪除時為 null */
  chat_state: string | null;
  /** 對話與它上層的主對話 (自己在前) */
  path: string[];
  /** 帶進新對話的：原本的對話與它上層的主對話；沒帶過的為空 */
  from: string[];
  /** `path` 上各對話目前的任務，加上記下時的任務 */
  tasks: number[];
  /** 「修改」怎麼送：`send`、`reopen` (先取消封存)、`new` (只能帶進新對話)、`none` (不能送) */
  route: string;
  /** 取消封存時一併重新開啟的任務 */
  reopens_task: number | null;
}

export type UpstreamAuth = "none" | "basic" | "bearer" | "apikey";

/** GET /api/settings/upstreams：一個上游 (不含憑證與 CA 的內容)；沒有設定時該生態系只有一列 default 的 public */
export interface UpstreamView {
  ecosystem: UpstreamEcosystem;
  /** 1 起算的順序 */
  position: number;
  name: string;
  url: string;
  auth: UpstreamAuth;
  /** 憑證的秘密名稱 (auth 不是 none 時) */
  secret: string | null;
  credential_set: boolean;
  ca: boolean;
  allow_http: boolean;
  public_redirect: PublicRedirect;
  default: boolean;
}

/** GET /api/settings/migrations：等待確認的設定遷移 (最多一個) */
export interface MigrationView {
  id: number;
  name: string;
  /** core 產生的文字 (放寬的項目) */
  reason: string;
}

/** Agent 登記的 repo (DashboardView 的 repos) */
export type RepoEntry = DashboardView["repos"][number];

// ---------------------------------------------------------------- GitLab 頁 (docs/web/gitlab.md)

export type GitLabKind = "mr" | "issue";

/** uran 任務的狀態 (這個項目最新的 GitLab 任務) */
export interface GitLabTaskRef {
  id: number;
  status: string;
  /** 處理中或指定的 Agent */
  agent?: string | null;
}

/** 新動態：新留言數、新的 push、pipeline 結果、狀態 (沒有的欄位為沒變) */
export interface GitLabNews {
  notes?: number;
  push?: boolean;
  pipeline?: string;
  state?: string;
}

/** 清單、我的 GitLab 的一列 */
export interface GitLabRow {
  kind: GitLabKind;
  project_id: number;
  path: string;
  iid: number;
  title: string;
  state: string;
  author: string;
  untrusted: boolean;
  created_at: string;
  updated_at: string;
  labels: string[];
  user_notes_count: number;
  web_url: string;
  draft?: boolean;
  sha?: string;
  task: GitLabTaskRef | null;
  watched: boolean;
  /** 我的 GitLab：上次開啟後的新動態 (沒開過的為 null) */
  news?: GitLabNews | null;
  /** 提到我 */
  action?: string;
  mentioned_at?: string;
  mentioned_by?: string;
}

/** `POST /api/gitlab/update` 的結果：留言的 id、由 Issue 建立的 MR */
export interface GitLabUpdated {
  ok: boolean;
  note_id?: number;
  iid?: number;
  web_url?: string;
}

export interface GitLabListView {
  items: GitLabRow[];
  page: number;
  next_page: number | null;
}

export interface GitLabNote {
  note_id: number;
  author: string;
  untrusted: boolean;
  body: string;
  body_truncated?: boolean;
  created_at: string;
  system?: boolean;
  internal?: boolean;
  file?: string | null;
  line?: number | null;
}

export interface GitLabDiscussion {
  discussion_id?: string;
  resolvable?: boolean;
  resolved?: boolean;
  notes?: GitLabNote[];
  /** 超過上限：之後的討論沒有列出 */
  truncated?: boolean;
}

export interface GitLabMilestone {
  id: number | null;
  title: string;
}

/** `GET /api/gitlab/milestones`：專案可用的 milestone；`group`：上層群組的 */
export interface GitLabMilestonesView {
  items: { id: number; title: string; group: boolean }[];
  /** 超過上限 (以搜尋縮小) */
  more: boolean;
  project_id: number;
  path: string;
}

/** 詳細的概要 */
export interface GitLabOverview {
  kind: GitLabKind;
  project_id: number;
  path: string;
  iid: number;
  title: string;
  state: string;
  author: string;
  untrusted: boolean;
  created_at: string;
  updated_at: string;
  description: string;
  description_truncated: boolean;
  /** 移除過不可見的字元 (例如組合 emoji 的 ZWJ)：儲存描述後 GitLab 上也會消失 */
  description_stripped: boolean;
  labels: string[];
  assignees: string[];
  milestone: GitLabMilestone | null;
  user_notes_count: number;
  web_url: string;
  due_date?: string;
  draft?: boolean;
  source_branch?: string;
  target_branch?: string;
  sha?: string;
  detailed_merge_status?: string;
  has_conflicts?: boolean;
  blocking_discussions_resolved?: boolean;
  head_pipeline?: { id: number | null; status: string; sha: string; web_url: string } | null;
  reviewers?: string[];
  squash_on_merge?: boolean;
  force_remove_source_branch?: boolean;
  approved_by?: string[];
  approvals_required?: number;
  approvals_left?: number;
  discussions: GitLabDiscussion[];
  page: number;
  next_page: number | null;
}

export interface GitLabCommit {
  sha: string;
  title: string;
  author: string;
  created_at: string;
  web_url?: string;
}

export interface GitLabJob {
  id: number;
  name: string;
  stage: string;
  status: string;
  web_url?: string;
}

export interface GitLabPipeline {
  id: number;
  status: string;
  sha: string;
  ref?: string;
  created_at: string;
  web_url?: string;
  /** 在 fork (來源專案) 執行：沒有 job，也不能重新執行 */
  fork?: boolean;
}

export interface GitLabChange {
  old_path: string;
  new_path: string;
  new_file?: boolean;
  deleted_file?: boolean;
  renamed_file?: boolean;
  diff: string;
  truncated?: boolean;
  collapsed?: boolean;
}

export interface GitLabLabel {
  name: string;
  color: string;
  description: string;
}

export interface GitLabUranView {
  /** 開這個 MR，或接手它的任務的對話 */
  chats: string[];
  tasks: TaskView[];
  approvals: ApprovalView[];
}

/** 追蹤的一項 */
export interface GitLabWatchItem {
  kind: GitLabKind;
  project_id: number;
  iid: number;
  added_ms: number;
  state: { path?: string; title?: string; state?: string; updated_at?: string; user_notes_count?: number; sha?: string; pipeline?: string | null; web_url?: string };
  news: GitLabNews | null;
  news_ms: number | null;
  task: GitLabTaskRef | null;
}

/** `POST /api/tasks/dispatch` 的結果 */
export interface Dispatched {
  results: {
    kind: string;
    project: string;
    iid: number;
    task_id: number | null;
    /** `queued` 排隊等開始、`assigned` 只指定、`failed` */
    state: string;
    note: string | null;
  }[];
}

/** 用量分析 (`/api/usage`、`/api/usage/session`)：token 的四類與 1 小時的 cache write (含在 cache_creation 內) */
export interface TokenCounts {
  input: number;
  output: number;
  cache_read: number;
  cache_creation: number;
  cache_creation_1h: number;
}

export interface UsageSession {
  agent: string;
  session: string;
  title: string | null;
  model: string | null;
  first_ms: number;
  last_ms: number;
  tokens: TokenCounts;
  cost_micro_usd: number;
  turns: number;
  tools: number;
  tool_failures: number;
}

/** 怎麼找對方：對話、開 Thread、傳訊息、大廳 @、交檔案、流程 */
export type TalkKind = "say" | "spawn" | "message" | "lobby" | "handoff" | "flow";

/** 一方主動找另一方的次數。節點為 `you`、`agent:<名稱>`、`thread:<對話 id>` */
export interface Talk {
  from: string;
  to: string;
  count: number;
  last_ms: number;
  kinds: Partial<Record<TalkKind, number>>;
}

export interface TalkThread {
  id: string;
  agent: string;
  /** null：已刪除 */
  title: string | null;
  /** 最上層的主 Agent */
  root: string;
  host?: string;
}

export interface TalkView {
  /** 由這台看其他主機時，這台在那裡的名稱 */
  asker?: string;
  threads: TalkThread[];
  list: Talk[];
}

export interface UsageStatsView {
  talks: TalkView;
  from_ms: number;
  bucket_ms: number;
  trend: TokenCounts[];
  /** token 多的在前，最多 200 個 */
  sessions: UsageSession[];
  /** 期間內用過的 tool (受 Agent 篩選、不受 tool 篩選影響，給下拉選) */
  tool_names: string[];
  /** 期間內所有 session 的數量；trend、models、tools 含沒有列在 sessions 的 */
  session_count: number;
  models: { model: string; tokens: TokenCounts; cost_micro_usd: number }[];
  tools: { tool: string; count: number; failures: number }[];
  /** 每個 Agent 的每個 skill 一筆 (最多 200)；count 含 typed (使用者輸入 /名稱) 與 failures */
  skills: { agent: string; skill: string; count: number; typed: number; failures: number; last_ms: number }[];
  /** 期間內有用量的 Agent (不受 Agent 篩選影響，給下拉選) */
  agents: string[];
}

export interface TraceView {
  id: string;
  calls: { ts_ms: number; model: string; tokens: TokenCounts; context: number; tools: string[] }[];
  sampled: boolean;
  total: TokenCounts;
  cost_micro_usd: number;
  peak_context: number;
  compactions: number[];
  large_results: { ts_ms: number; tool: string; chars: number }[];
  tools: { tool: string; count: number; chars: number; max_chars: number }[];
  truncated: boolean;
}

export interface UsageSessionView {
  found: boolean;
  main: TraceView | null;
  subagents: TraceView[];
}

/** GET /api/agents/memories：Claude Code 自己記的檔案 */
export interface MemoryNotes {
  files: MemoryNote[];
  /** 檔案太多，沒有全部列出 */
  more: boolean;
}

export interface MemoryNote {
  file: string;
  /** 在記什麼 (front matter 的 description 或第一行) */
  about: string;
  bytes: number;
  lines: number;
  modified_ms: number;
  sha256: string;
  /** false：讀不到內容，只能刪除 */
  readable: boolean;
  /** 找到關鍵字的前幾行 */
  hits: { line: number; text: string }[];
}

/** GET /api/agents/memory 與儲存的結果；`sha256` 是下一次儲存的 `base` */
export interface MemoryText {
  text: string;
  sha256: string;
}

/** 你核准過的檢討：這個 Agent 之後的 session 都會讀到 (docs/improve.md) */
export interface LessonView {
  id: number;
  lesson: string;
  reason: string;
}

/** 命中掃描規則時怎麼辦，由嚴到寬 */
export type ScanAction = "block" | "ask" | "notify";
export type ScanTool = "commands" | "scripts" | "web" | "mcp" | "posts" | "files";

/** GET /api/settings/tool-scan：一條掃描規則 (設定 → 內容掃描) */
export interface ScanRule {
  name: string;
  pattern: string;
  regex: boolean;
  action: ScanAction;
  /** 空的：所有 Agent */
  agents: string[];
  except: string[];
  /** null：跟著共用的設定 */
  tools: ScanTool[] | null;
  /** 檢查工具的結果，不是送出的內容 (`tools` 不適用) */
  results: boolean;
  paused: boolean;
}

/** POST /api/settings/tool-scan/try：命中的字元位置 [開始, 結束) */
export interface ScanTried {
  hits: [number, number][];
}

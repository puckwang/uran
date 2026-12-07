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
  /** Auto 開啟時的到期時間 (epoch 毫秒) */
  auto_until_ms: number | null;
  sessions: number;
  /** claim 中但沒有執行中的 session 的任務 */
  stuck_task: number | null;
  /** false：已從設定移除，但還有 session、claim 中的任務或待核准 (不可進入詳情) */
  configured: boolean;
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
}

export type Ecosystem = "npm" | "nuget" | "pypi";
export const ECOSYSTEMS: readonly Ecosystem[] = ["npm", "nuget", "pypi"];

export interface PackageEntry {
  ecosystem: Ecosystem;
  name: string;
}

/** GET /api/settings/version：取不到的為 null */
export interface VersionView {
  uran: string;
  claude_code: string | null;
  playwright: string | null;
  chromium: string | null;
  agent_image_built_ms: number | null;
  /** 超過 agent.image_max_age_days 時為已建置的天數 */
  agent_image_stale_days: number | null;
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

/** POST /api/settings/packages 與 /api/settings/packages/remove */
export interface PackageRequest {
  ecosystem: Ecosystem;
  name: string;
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
  "POST /api/approvals/{id}/approve": ApproveResult;
  "POST /api/approvals/{id}/deny": Record<string, never>;
  "GET /api/audit": AuditPage;
  "GET /api/settings/network": NetworkEntry[];
  "POST /api/settings/network": Record<string, never>;
  "POST /api/settings/network/remove": Record<string, never>;
  "GET /api/settings/packages": PackageEntry[];
  "POST /api/settings/packages": Record<string, never>;
  "POST /api/settings/packages/remove": Record<string, never>;
  "GET /api/settings/secrets": SecretView[];
  "GET /api/settings/version": VersionView;
  "POST /api/settings/secrets": Record<string, never>;
  "GET /api/settings/config": ConfigView;
  "POST /api/settings/config": ConfigSaved;
  "POST /api/settings/config/cancel": Record<string, never>;
  "GET /api/system": SystemView;
  "GET /api/agents/usage": UsageView;
  "GET /api/agents/todos": AgentTodos;
  "GET /api/tasks/{id}/events": TaskDetail;
  "GET /api/auto": AutoStatusView;
  "POST /api/auto/start": Record<string, never>;
  "POST /api/auto/stop": Record<string, never>;
  "POST /api/auto/order": Record<string, never>;
  "GET /api/agents/detail": AgentDetail;
  "POST /api/agents/save": Record<string, never>;
  "POST /api/agents/file": Record<string, never>;
  "POST /api/agents/delete": Record<string, never>;
  "GET /api/environments": EnvironmentView[];
  "POST /api/environments/save": Record<string, never>;
  "POST /api/environments/delete": Record<string, never>;
  "POST /api/environments/claude/save": ClaudeSaved;
  "POST /api/environments/claude/edit": Record<string, never>;
  "POST /api/environments/claude/edit/stop": Record<string, never>;
  "POST /api/environments/claude/review": Record<string, never>;
  "POST /api/system/apply": SystemApplied;
  "POST /api/tasks/mr": Created;
  "POST /api/tasks/transfer": Record<string, never>;
  "GET /api/mirrors": MirrorView[];
  "GET /api/settings/claude": ClaudeView;
  "POST /api/settings/claude/save": ClaudeSaved;
  "POST /api/settings/claude/add": ClaudeAddPreview;
  "POST /api/settings/claude/add/confirm": ClaudeChanged;
  "POST /api/settings/claude/remove": ClaudeChanged;
  "GET /api/forwards": ForwardView[];
  "GET /api/forwards/ports": ListeningPort[];
  "POST /api/forwards/start": Record<string, never>;
  "POST /api/forwards/stop": Record<string, never>;
  "GET /api/audit/summary": AuditSummary;
  "GET /api/audit/records": RecordPage;
  "GET /api/audit/host": AuditPage;
  "GET /api/pending": PendingItem[];
  "GET /api/logs": LogView;
  "GET /api/learn": LearnView;
  "POST /api/learn/start": Record<string, never>;
  "POST /api/learn/stop": Record<string, never>;
  "GET /api/learn/review": LearnCandidate[];
  "POST /api/learn/apply": Record<string, never>;
  "GET /api/sessions": SessionItem[];
  "POST /api/sessions/revoke-others": { revoked: number };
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
  /** 執行中、但設定已改變需要重建的 Environment 容器 (伺服器沒給時視為空) */
  outdated?: OutdatedEnv[];
}

export interface OutdatedEnv {
  environment: string;
  /** 執行中的 session 數 (> 0 時重建會等它們結束) */
  sessions: number;
}

/** POST /api/system/apply：立即重建的與等 session 結束的 Environment (伺服器沒給時視為空) */
export interface SystemApplied {
  applied?: string[];
  waiting?: string[];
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
  background: number;
  procs: ProcView[];
}

export interface UsageView {
  agents: AgentUsage[];
}

/** agent 的 todo：`text` 是 agent 寫的 (core 已遮蔽、截斷)，只以純文字顯示 */
export interface AgentTodo {
  agent: string;
  todo_id: number;
  text: string;
  status: "open" | "doing" | string;
  task_id: number | null;
  updated: string;
}

export interface AgentTodos {
  todos: AgentTodo[];
}

// ---- Agent、Environment、Auto、mirror、使用者層級的 Claude 設定、轉送 (proto 的 agents 模組) ----

/** Auto 規則的任務類型 */
export type TaskKind = "mr" | "issue" | "task";
export const TASK_KINDS: readonly TaskKind[] = ["mr", "issue", "task"];

export interface RuleView {
  kinds: string[];
  /** 專案 id 或 `group/project` */
  projects: string[];
  groups: string[];
}

/** GET /api/agents/detail?name= */
export interface AgentDetail {
  name: string;
  environment: string;
  concurrency: number;
  task_minutes: number;
  rules: RuleView[];
  /** `/workspace/<name>/CLAUDE.md` (沒有時為空字串) */
  memory: string;
  /** Tool 權限 (settings.json) */
  settings: string;
  auto_until_ms: number | null;
  /** 近 7 天的用量 (Claude Code 的 hook 回報) */
  usage: HookUsage;
}

/** hook 回報的用量 (agent 可以偽造，只用於統計) */
export interface HookUsage {
  tools: { name: string; count: number; failures: number }[];
  skills: { name: string; count: number }[];
  tokens: { model: string; input: number; output: number; cache_read: number; cache_creation: number; turns: number }[];
  last_ms: number | null;
  /** 近 24 小時有超過 2 分鐘的 Auto 執行，卻沒有任何回報 */
  hook_warning: boolean;
}

/** POST /api/agents/save (也用來新增) */
export interface AgentSave {
  name: string;
  environment: string;
  concurrency: number;
  task_minutes: number;
  rules: RuleView[];
}

export type AgentFileKind = "memory" | "settings";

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
  /** Environment 層的 settings.json (與全域合併後成為容器內的 ~/.claude/settings.json) */
  settings?: string;
  /** 「讓 Agent 修改」的狀態；沒有時為 null */
  claude_edit?: ClaudeEditView | null;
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
export type EnvironmentSave = Omit<EnvironmentView, "effective_domains" | "effective_packages" | "agents" | "container" | "forwards" | "settings" | "claude_edit">;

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
  last_tool: string | null;
  last_ms: number | null;
}

export interface AutoAgentView {
  name: string;
  environment: string;
  until_ms: number | null;
  concurrency: number;
  task_minutes: number;
  /** 規則數 */
  rules: number;
  running: AutoRunView[];
}

export interface AutoWaiting {
  task_id: number;
  title: string;
  agent: string | null;
  reason: string;
  origin?: TaskOrigin | null;
}

export interface AutoToggle {
  ts: string;
  agent: string;
  op: "start" | "stop" | string;
  minutes: number | null;
  via: "cli" | "web" | string;
  actor: string;
}

/** GET /api/auto */
export interface AutoStatusView {
  agents: AutoAgentView[];
  order: string[];
  duration_minutes: number;
  gitlab_ready: boolean;
  waiting: AutoWaiting[];
  /** 新的在前 */
  history: AutoRunView[];
  toggles: AutoToggle[];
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
  /** 加入的項目 (uran claude add 或 WebUI 的新增) */
  items?: ClaudeItem[];
}

/** 已加入的項目：key 為 `<種類>/<名稱>` (skills/pdf、plugins/review-kit) */
export interface ClaudeItem {
  key: string;
  files: number;
  bytes: number;
  /** 加入時的來源 (github:、gitlab:；本機路徑加入的沒有)，「更新」以它為預設值 */
  source?: string;
}

export type ClaudeAddKind = "skill" | "rule" | "command" | "agent" | "output-style" | "hook" | "plugin";

/** POST /api/settings/claude/add：取得來源並預覽 (不寫入)；token 10 分鐘內以 /add/confirm 寫入 */
export interface ClaudeAddPreview {
  token: string;
  /** `<種類>/<名稱>` */
  item: string;
  replacing: boolean;
  /** `text`：會執行程式的檔案的內容 (最多 16 KiB，秘密遮蔽) */
  files: { path: string; bytes: number; text?: string | null }[];
  /** 會執行程式的原因 (非空時確認要輸入 yes) */
  runs_code: string[];
  note?: string | null;
  expires_in: number;
  /** runs_code 非空時要輸入的字 (來源的 repo，例 `acme/kit`) */
  confirm?: string | null;
}

export interface ClaudeChanged {
  item: string;
}

/** POST /api/settings/claude/save：needs_confirm 不為空且 saved 為 false 時，確認後帶 confirmed 再送 */
export interface ClaudeSaved {
  saved: boolean;
  needs_confirm: string[];
}

export interface ForwardView {
  environment: string;
  port: number;
  /** 暫時轉送的結束時間；永久轉送為 null */
  until_ms: number | null;
  /** 永久轉送 (寫在設定，重啟後仍會轉送) */
  permanent: boolean;
  /** 正在轉送；false 時容器沒在執行或 port 被占用 (每 30 秒重試) */
  active: boolean;
}

/** POST /api/forwards/start */
export interface ForwardStart {
  environment: string;
  port: number;
  minutes: number;
  permanent: boolean;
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

export interface PendingItem {
  kind: string;
  count: number;
}

export type LogSource = "egress" | "portia" | "db" | "audit" | "telemetry" | "miranda" | "oberon" | "egress-oberon" | "agent" | "titania" | "auto" | "daemon";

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

/** GET /api/learn/review：學習期間 Portia 看到的一個套件 */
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
}

/** GET /api/sessions：不含 session id 與 token */
export interface SessionItem {
  current: boolean;
  created_ms: number;
  last_ms: number;
}

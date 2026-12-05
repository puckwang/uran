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

/** `working` (有 claim 的任務)、`waiting` (有待核准)、`idle` */
export type AgentState = "working" | "waiting" | "session" | "idle";

export interface AgentView {
  name: string;
  state: AgentState | string;
  task_id: number | null;
  task_title: string | null;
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
  "POST /api/approvals/{id}/approve": Record<string, never>;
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
  "GET /api/auto": AutoView;
  "POST /api/auto/start": Record<string, never>;
  "POST /api/auto/stop": Record<string, never>;
  "GET /api/audit/summary": AuditSummary;
  "GET /api/audit/records": RecordPage;
  "GET /api/audit/host": AuditPage;
  "GET /api/pending": PendingItem[];
  "GET /api/logs": LogView;
  "GET /api/learn": LearnView;
  "POST /api/learn/start": Record<string, never>;
  "POST /api/learn/stop": Record<string, never>;
  "GET /api/learn/review": PackageEntry[];
  "POST /api/learn/apply": Record<string, never>;
  "GET /api/sessions": SessionItem[];
  "POST /api/sessions/revoke-others": { revoked: number };
}

// ---- 系統、Agent 資源、auto、稽核頁、log、學習模式、session (proto 的 admin 模組) ----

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

/** 等待中的交接：`to` 請求接手 `from` claim 中的任務 */
export interface HandoverView {
  handover_id: number;
  task_id: number;
  from: string;
  to: string;
  reason: string;
  created: string;
}

export interface AgentTodos {
  todos: AgentTodo[];
  handovers: HandoverView[];
}

export interface AutoRun {
  agent: string;
  task_id: number;
  remaining_s: number | null;
}

export interface AutoView {
  active: boolean;
  until_ms: number | null;
  started_24h: number;
  daily_limit: number;
  max_agents: number;
  task_minutes: number;
  duration_minutes: number;
  ready: boolean;
  runs: AutoRun[];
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

export type HostCategory = "main" | "changes" | "logins" | "views" | "all";
export type HostOrigin = "all" | "cli" | "web" | "daemon";

export interface PendingItem {
  kind: string;
  count: number;
}

export type LogSource = "egress" | "portia" | "db" | "audit" | "telemetry" | "miranda" | "oberon" | "egress-oberon" | "agent" | "titania" | "auto" | "daemon";

export interface LogView {
  lines: string[];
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
  url: string | null;
}

/** GET /api/sessions：不含 session id 與 token */
export interface SessionItem {
  current: boolean;
  created_ms: number;
  last_ms: number;
}

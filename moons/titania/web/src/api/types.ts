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
}

// hash 路由：#/lobby[/archived][?side=<對話 id> (右分割的過程)]、#/[?task=<id> (右側的任務面板)] (總覽；舊的 #/board 也導到這裡)、#/system[?view=map]、#/usage[?range=&agent=&model=&tool=&q=]、#/flows[/<id>[?section=<區塊>]|/new|/run-<id>][?status=]、#/agents[/<名稱>[?section=<區塊>[&<用量、對話的篩選>]|/remote/<遠端對話 id>]]、#/chats (全部對話)[?agent=&q=][/<對話 id>[?side=<Thread id>|approvals (右分割)|?at=<事件的序號>]|/new[?agent=<名稱>]]、#/tasks[?id=<id> (右側面板)&status=&agent=&q=]、#/schedules、#/approvals、#/environments[/<名稱>[?section=<區塊>]|/_new]、
// #/approvals[?status=&show=&kind=&agent=&by=&q=]、#/gitlab[?kind=&state=&project=&q=&item=&tab=]、#/audit/<分頁>[?q=關鍵字&all=1&<這個分頁的篩選>]、#/settings/<分頁>[?key=<設定的鍵>] (預設 general)、#/settings/claude/<memory|settings|statusline> (整頁編輯)
//
// 加入的主機 (docs/hosts.md)：#/h/<主機>/<上面的路徑>。合在一起顯示的清單 (總覽、全部對話、任務、核准) 沒有主機

import { useEffect, useState } from "react";
import type { ClaudeUserFile, HostCategory, HostOrigin, RecordOutcome } from "../api/types";
import { CHAT_ID_RE } from "./chat";
import { HERE_REF, HOST_RE } from "./hostScope";
import type { LogLevel } from "./dashboard";
import { DEFAULT_SHOW, parseShow } from "./inbox";
import { holdLeave, takeDiscarded } from "./unsaved";
import { gitlabQuery, gitlabSearch, type GitLabQuery } from "./gitlab";

export type SettingsSection = "general" | "features" | "modes" | "queue" | "agent" | "gitlab" | "gitlab-mr" | "gitlab-push" | "github" | "permissions" | "rules" | "scan" | "db" | "webui" | "hosts" | "network" | "packages" | "registries" | "secrets" | "claude" | "mirror" | "cleanup" | "version";

export type AuditTab = "summary" | "host" | "tasks" | "tools" | "rejected" | "hosts" | "packages" | "runs" | "daemon";

/** 右分割的 Thread：`<小寫 UUID>` 在同一台，`<主機>/<UUID>` 在那一台 (`host` 同 lib/hostScope 的 hostOf)；格式不合時為 null */
export function sideAt(side: string): { id: string; host?: string } | null {
  const i = side.lastIndexOf("/");
  const [host, id] = i < 0 ? [undefined, side] : [side.slice(0, i), side.slice(i + 1)];
  if (!CHAT_ID_RE.test(id!) || (host !== undefined && host !== HERE_REF && !HOST_RE.test(host))) return null;
  return host === undefined ? { id: id! } : { id: id!, host };
}

/** 一段對話的整頁；`host` 同 lib/hostScope 的 hostOf */
export const chatRoute = (c: { id: string; host?: string }): Route => ({ page: "chats", id: c.id, ...(c.host === undefined ? {} : { host: c.host === HERE_REF ? null : c.host }) });

/** 對話頁的右分割顯示核准 (`#/chats/<id>?side=approvals`) */
export const SIDE_APPROVALS = "approvals";

/** host：在哪一台主機。省略：與這一段畫面相同 (lib/hosts 的 useHref)；null：這台電腦 */
export type Route = { host?: string | null } & RouteBase;

type RouteBase =
  /** task：右側面板顯示的任務 (省略或 null：不開) */
  | { page: "overview"; task?: number | null }
  /** map：以拓樸圖顯示 (`?view=map`) */
  | { page: "system"; map?: boolean }
  /** 用量分析 (#/usage)；filter：篩選 (`?range=&agent=&model=&tool=&q=`，省略為預設) */
  | { page: "usage"; filter?: UsageQuery }
  /** 流程 (#/flows[/<id>|/new|/run-<執行 id>])：open 為 null 時只有清單；status：只列這個狀態的執行；section：流程的區塊，省略時為流程圖 */
  | { page: "flows"; open: FlowOpen | null; status?: FlowStatus; section?: FlowSection }
  /** 對話大廳 (#/lobby[/archived])；side：右分割看哪段對話的過程 */
  | { page: "lobby"; closed?: boolean; side?: string | null }
  /** 排程 (#/schedules) */
  | { page: "schedules" }
  | { page: "artifacts" }
  | { page: "agents" }
  /** section：左側選單的區塊 (省略為基本資料)；usage、q：「用量」與「對話」的篩選 (省略為預設) */
  | { page: "agent"; name: string; section?: AgentSection; usage?: UsageQuery; q?: string }
  /** 一段遠端控制的對話，唯讀 (#/agents/<名稱>/remote/<對話 id>) */
  | { page: "remoteChat"; name: string; id: string }
  /** id：開啟的對話 (小寫的 UUID)；null：全部對話；side：右分割開啟的 Thread (`?side=<id>`) 或核准 ([`SIDE_APPROVALS`])；at：捲到這個序號的事件；filter：全部對話的篩選 (`?agent=&q=`) */
  | { page: "chats"; id: string | null; side?: string | null; at?: number | null; filter?: ChatsQuery }
  /** 新對話的畫面 (輸入第一句)；agent：預先選的 Agent */
  | { page: "newChat"; agent: string | null }
  /** id：右側面板顯示的任務；filter：篩選 (`?status=&agent=&q=`，省略為預設) */
  | { page: "tasks"; id: number | null; filter?: TaskQuery }
  /** filter：篩選 (`?status=&kind=&agent=&by=&q=`，省略的為預設) */
  | { page: "approvals"; filter?: ApprovalQuery }
  | { page: "environments" }
  /** name 為 null：新增 */
  /** section：左側選單的區塊 (省略為網域) */
  | { page: "environment"; name: string | null; section?: EnvSection }
  /** q：關鍵字；all：帶著關鍵字也看全部主機 (在頁面上輸入的)，沒有時只看連過來的那一台；filter：其他篩選 (省略的為預設) */
  | { page: "audit"; tab: AuditTab; q: string; all?: true; filter?: AuditFilter }
  /** key：捲到這個設定 (`?key=`) */
  | { page: "settings"; section: SettingsSection; key?: string }
  /** 設定 → Claude 的 CLAUDE.md 或 settings.json (整頁編輯) */
  | { page: "claudeFile"; file: ClaudeFile }
  /** GitLab 頁 (`?kind=&state=&project=&q=&item=`) */
  | { page: "gitlab"; query: GitLabQuery };

export type FlowOpen = { kind: "flow"; id: number } | { kind: "new" } | { kind: "run"; id: number };

export type ClaudeFile = ClaudeUserFile;

/** Agent 頁左側選單的區塊 (`?section=`)：procs 只在有程序時出現 */
export type AgentSection = "basic" | "modes" | "run" | "context" | "tools" | "permissions" | "claude" | "memory" | "usage" | "chats" | "repos" | "procs";
export const AGENT_SECTIONS: readonly AgentSection[] = ["basic", "modes", "run", "context", "tools", "permissions", "claude", "memory", "usage", "chats", "repos", "procs"];

/** 環境頁左側選單的區塊 (`?section=`) */
export type EnvSection = "domains" | "packages" | "container" | "secrets" | "mcp" | "ssh" | "components" | "claude";
export const ENV_SECTIONS: readonly EnvSection[] = ["domains", "packages", "container", "secrets", "mcp", "ssh", "components", "claude"];

/** 待辦頁顯示的類別與核准的篩選 (寫進網址，重新整理或分享連結後還在) */
export interface ApprovalQuery {
  /** 還沒處理的，或已處理的核准 */
  status: "pending" | "done";
  /** 顯示哪幾類 (lib/inbox 的 parseShow；空字串為全部) */
  show: string;
  /** 動作名稱 (空字串為全部) */
  kind: string;
  /** Agent (空字串為全部) */
  agent: string;
  /** 由誰決定的 (空字串為全部)：你、權限模式、主對話；只用在已處理 */
  by: "" | Decider;
  q: string;
}
export const DECIDERS = ["user", "auto", "agent"] as const;
export type Decider = (typeof DECIDERS)[number];
export const APPROVAL_QUERY: ApprovalQuery = { status: "pending", show: DEFAULT_SHOW, kind: "", agent: "", by: "", q: "" };
/** 動作名稱：可見的 ASCII 與空白 (core 的固定名稱，例如 `push ci`) */
const KIND_RE = /^[\x20-\x7e]{1,64}$/;

/** 網址的 `?a=&b=`：只認 `checks` 列的鍵、各一次、不收空值；任何一個不合格就整個忽略 (null) */
function strictQuery(search: string, checks: Readonly<Record<string, (v: string, raw: string) => boolean>>): Map<string, string> | null {
  const out = new Map<string, string>();
  if (search === "") return out;
  for (const part of search.split("&")) {
    const m = /^([a-z]+)=([^&=]+)$/.exec(part);
    if (!m || out.has(m[1]!) || !Object.hasOwn(checks, m[1]!)) return null;
    try {
      const v = decodeURIComponent(m[2]!);
      if (!checks[m[1]!]!(v, m[2]!)) return null;
      out.set(m[1]!, v);
    } catch {
      return null;
    }
  }
  return out;
}

/** 與預設不同的篩選 → `?a=&b=` */
function toSearch(pairs: readonly (readonly [string, string | number | undefined, (string | number)?])[]): string {
  const parts = pairs.flatMap(([k, v, none = ""]) => (v === undefined || v === none ? [] : [`${k}=${encodeURIComponent(v)}`]));
  return parts.length === 0 ? "" : `?${parts.join("&")}`;
}

const oneOf =
  (list: readonly string[]) =>
  (v: string): boolean =>
    list.includes(v);
const isText = (v: string): boolean => Array.from(v).length <= MAX_Q;
const isName = (v: string): boolean => NAME_RE.test(v);

/** `?status=&show=&kind=&agent=&by=&q=`；任何一個不合格就整個忽略 (用預設值) */
export function approvalQuery(search: string): ApprovalQuery {
  const got = strictQuery(search, {
    status: oneOf(["pending", "done"]),
    show: (v) => v === "all" || parseShow(v) === v,
    kind: (v) => KIND_RE.test(v),
    agent: isName,
    by: oneOf(DECIDERS),
    q: isText,
  });
  if (got === null || (got.has("by") && got.get("status") !== "done")) return { ...APPROVAL_QUERY };
  if (got.get("show") === "all") got.set("show", "");
  return { ...APPROVAL_QUERY, ...Object.fromEntries(got) };
}

const approvalSearch = (f: ApprovalQuery = APPROVAL_QUERY): string =>
  toSearch([["status", f.status, "pending"], ["show", f.show === "" ? "all" : f.show, DEFAULT_SHOW], ["kind", f.kind], ["agent", f.agent], ["by", f.by], ["q", f.q]]);

/** 任務頁的篩選 (寫進網址，重新整理或分享連結後還在) */
export const TASK_SCOPES = ["open", "human", "running", "failed", "all"] as const;
export type TaskScope = (typeof TASK_SCOPES)[number];

export interface TaskQuery {
  /** open：未結束；human：要你處理 (提問、需要人接手)；running：處理中；failed：失敗 */
  status: TaskScope;
  /** 執行它的 Agent，或排隊中指定給它的 (空字串為全部) */
  agent: string;
  q: string;
}
export const TASK_QUERY: TaskQuery = { status: "open", agent: "", q: "" };

/**
 * 任務頁的 `?id=&status=&agent=&q=`；任何一個不合格就整個忽略 (清單、預設的篩選)。
 * filter 每次都是新的物件 (沒有 status、q 時也是：預設的篩選)：頁面以物件是否換了判斷網址是否換了
 */
export function taskQuery(search: string): { id: number | null; filter: TaskQuery } {
  const got = strictQuery(search, { id: (_, raw) => ID_RE.test(raw), status: oneOf(TASK_SCOPES), agent: isName, q: isText });
  if (got === null) return { id: null, filter: { ...TASK_QUERY } };
  const id = got.has("id") ? Number(got.get("id")) : null;
  got.delete("id");
  return { id, filter: { ...TASK_QUERY, ...Object.fromEntries(got) } };
}

const taskSearch = (id: number | null, f: TaskQuery = TASK_QUERY): string => toSearch([["id", id ?? ""], ["status", f.status, "open"], ["agent", f.agent], ["q", f.q.trim() === "" ? "" : f.q]]);

/** 用量分析的篩選 */
export const USAGE_RANGES = ["1h", "5h", "24h", "7d", "30d"] as const;
export type UsageRange = (typeof USAGE_RANGES)[number];
export interface UsageQuery {
  range: UsageRange;
  agent: string;
  model: string;
  /** 只算用過它的 session (空字串為全部) */
  tool: string;
  q: string;
}
export const USAGE_QUERY: UsageQuery = { range: "5h", agent: "", model: "", tool: "", q: "" };
/** Agent 頁「用量」的預設：一個 Agent 的量少，看 7 天 */
export const AGENT_USAGE_QUERY: UsageQuery = { ...USAGE_QUERY, range: "7d" };
const USAGE_CHECKS = { range: oneOf(USAGE_RANGES), model: isText, tool: isText, q: isText };
const usagePairs = (f: UsageQuery, none: UsageQuery) => [["range", f.range, none.range], ["agent", f.agent], ["model", f.model], ["tool", f.tool], ["q", f.q.trim() === "" ? "" : f.q]] as const;

/** 全部對話的篩選 */
export interface ChatsQuery {
  agent: string;
  q: string;
}
export const CHATS_QUERY: ChatsQuery = { agent: "", q: "" };

/** 流程執行的狀態 (core 的代碼；文字見 lib/flows 的 runState) */
export const FLOW_STATUSES = ["running", "waiting", "limit", "failed", "stuck", "done", "stopped"] as const;
export type FlowStatus = (typeof FLOW_STATUSES)[number];
/** 流程頁的區塊；沒有寫時為流程圖 */
export const FLOW_SECTIONS = ["runs", "versions"] as const;
export type FlowSection = (typeof FLOW_SECTIONS)[number];

/** 稽核各分頁的篩選；省略的為那個分頁的預設 */
export interface AuditFilter {
  days?: number;
  agent?: string;
  outcome?: RecordOutcome;
  category?: HostCategory;
  origin?: HostOrigin;
  event?: string;
  level?: LogLevel;
}
export const AUDIT_DAYS = [1, 7, 30, 90] as const;
/** 有失敗、封鎖或拒絕的紀錄 (與伺服器相同；其他種類不能用) */
export const RECORD_OUTCOMES: Readonly<Partial<Record<AuditTab, readonly RecordOutcome[]>>> = { tools: ["failed"], hosts: ["blocked"], packages: ["denied", "failed"] };
const AUDIT_KEYS: Readonly<Record<AuditTab, readonly (keyof AuditFilter | "q")[]>> = {
  summary: ["days"],
  host: ["q", "days", "category", "origin", "event"],
  tasks: ["q", "days"],
  tools: ["q", "days", "agent", "outcome"],
  rejected: ["q", "days", "agent"],
  hosts: ["q", "days", "outcome"],
  packages: ["q", "days", "outcome"],
  runs: ["q", "level"],
  daemon: ["q", "level"],
};

/** 稽核的 `?q=&all=1&…`：只認這個分頁有的篩選；任何一個不合格就整個忽略 */
function auditQuery(tab: AuditTab, search: string): Pick<Extract<Route, { page: "audit" }>, "q" | "all" | "filter"> {
  const checks: Record<keyof AuditFilter | "q", (v: string) => boolean> = {
    q: isText,
    days: oneOf(AUDIT_DAYS.map(String)),
    agent: isName,
    outcome: oneOf(RECORD_OUTCOMES[tab] ?? []),
    category: oneOf(["changes", "logins", "views", "gitlab", "all"] satisfies HostCategory[]),
    origin: oneOf(["cli", "web", "daemon"] satisfies HostOrigin[]),
    event: (v) => /^[a-z_]{1,64}$/.test(v),
    level: oneOf(["error", "warn", "info"] satisfies LogLevel[]),
  };
  const got = strictQuery(search, { ...Object.fromEntries(AUDIT_KEYS[tab].map((k) => [k, checks[k]])), ...(mergedAudit(tab) ? { all: (v: string) => v === "1" } : {}) });
  if (got === null || (got.has("all") && !got.has("q"))) return { q: "" };
  const q = got.get("q") ?? "";
  const all = got.delete("all");
  const days = got.get("days");
  got.delete("q");
  const filter = { ...Object.fromEntries(got), ...(days === undefined ? {} : { days: Number(days) }) } as AuditFilter;
  return { q, ...(all ? { all: true as const } : {}), ...(Object.keys(filter).length > 0 ? { filter } : {}) };
}

export type Page = Route["page"];

export const SECTIONS: readonly SettingsSection[] = ["general", "features", "modes", "queue", "agent", "gitlab", "gitlab-mr", "gitlab-push", "github", "permissions", "rules", "scan", "db", "webui", "hosts", "network", "packages", "registries", "secrets", "claude", "mirror", "cleanup", "version"];
export const AUDIT_TABS: readonly AuditTab[] = ["summary", "host", "tasks", "tools", "rejected", "hosts", "packages", "runs", "daemon"];
/** 帶入的關鍵字上限 (與稽核查詢相同) */
const MAX_Q = 100;
/** Agent 與環境的名稱 (與 core 相同)；新增環境的路徑 `_new` 不會和名稱衝突 */
const NAME_RE = /^[a-z][a-z0-9-]{0,31}$/;
const NEW_ENV = "_new";
/** 新對話的路徑 (不是 UUID，不會與對話 id 重複) */
const NEW_CHAT = "new";
/** 設定的鍵 (`web.search`) */
const SETTING_RE = /^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*){0,3}$/;
/** 任務 id：正整數 (不收前導 0) */
const ID_RE = /^[1-9][0-9]{0,9}$/;

/** 各台合在一起的頁；開著的任務可以在任何一台 */
export const mergedPage = (r: Route): boolean => r.page === "overview" || r.page === "tasks" || isMerged(r);
/** 稽核可以看全部主機的分頁：log 一次看一台 */
export const mergedAudit = (tab: AuditTab): boolean => tab !== "runs" && tab !== "daemon";
/** 各台合在一起的清單：網址不屬於哪一台。稽核帶著關鍵字而沒有 `all` 時是由某一台的項目連過來的，只看那一台 */
const isMerged = (r: Route): boolean =>
  r.page === "approvals" || r.page === "system" || r.page === "usage" || r.page === "schedules" || r.page === "artifacts" || (r.page === "audit" && mergedAudit(r.tab) && (r.q === "" || r.all === true)) || (r.page === "overview" && (r.task ?? null) === null) || ((r.page === "chats" || r.page === "tasks") && r.id === null);

/** 不認得的路徑一律回到總覽 */
export function parseRoute(hash: string): Route {
  const m = /^#?\/h\/([^/?]*)(\/.*)?$/.exec(hash);
  if (!m) return parseLocal(hash);
  // 名稱不合格時不當成這台電腦的
  if (!HOST_RE.test(m[1]!)) return { page: "overview" };
  const route = parseLocal(m[2] ?? "");
  return isMerged(route) ? route : { ...route, host: m[1]! };
}

function parseLocal(hash: string): RouteBase {
  const raw = hash.replace(/^#/, "");
  const qi = raw.indexOf("?");
  const path = (qi < 0 ? raw : raw.slice(0, qi)).replace(/\/+$/, "");
  const search = qi < 0 ? "" : raw.slice(qi + 1);
  const [, page = "", sub = "", ...rest] = path.split("/");
  if (page === "settings" && sub === "claude" && rest.length === 1 && search === "") {
    const file = rest[0];
    return file === "memory" || file === "settings" || file === "statusline" ? { page: "claudeFile", file } : { page: "overview" };
  }
  if (page === "agents" && rest.length === 2 && rest[0] === "remote" && search === "") {
    return NAME_RE.test(sub) && CHAT_ID_RE.test(rest[1]!) ? { page: "remoteChat", name: sub, id: rest[1]! } : { page: "overview" };
  }
  if (rest.length > 0) return { page: "overview" };
  if (page === "chats" && sub === NEW_CHAT) {
    if (search === "") return { page: "newChat", agent: null };
    const agent = /^agent=([^&=]*)$/.exec(search)?.[1] ?? "";
    return NAME_RE.test(agent) ? { page: "newChat", agent } : { page: "overview" };
  }
  if (search !== "" && page !== "audit" && page !== "tasks" && page !== "approvals" && page !== "board" && page !== "gitlab" && page !== "chats" && page !== "agents" && page !== "environments" && page !== "system" && page !== "usage" && page !== "flows" && page !== "lobby" && page !== "settings" && page !== "") return { page: "overview" };
  switch (page) {
    // 總覽 (看板已併入；舊的 #/board 也接受)：格式不對時只開總覽
    case "":
    case "board": {
      if (sub !== "" || search === "") return { page: "overview" };
      const id = /^task=([^&=]*)$/.exec(search)?.[1] ?? "";
      return ID_RE.test(id) ? { page: "overview", task: Number(id) } : { page: "overview" };
    }
    case "system":
      if (sub !== "") return { page: "overview" };
      return search === "view=map" ? { page, map: true } : { page };
    case "usage": {
      if (sub !== "") return { page: "overview" };
      const got = strictQuery(search, { ...USAGE_CHECKS, agent: isName });
      return got === null || got.size === 0 ? { page } : { page, filter: { ...USAGE_QUERY, ...Object.fromEntries(got) } };
    }
    case "schedules":
    case "artifacts":
      return sub === "" ? { page } : { page: "overview" };
    case "lobby": {
      if (sub !== "" && sub !== "archived") return { page: "overview" };
      const route: Route = sub === "" ? { page } : { page, closed: true };
      const side = /^side=([^&=]*)$/.exec(search)?.[1] ?? "";
      return sideAt(side) === null ? route : { ...route, side };
    }
    case "flows": {
      const query = strictQuery(search, { status: oneOf(FLOW_STATUSES), section: oneOf(FLOW_SECTIONS) });
      const status = query?.get("status") as FlowStatus | undefined;
      const section = query?.get("section") as FlowSection | undefined;
      const only = status === undefined ? {} : { status };
      if (sub === "") return { page, open: null, ...only };
      if (sub === "new") return { page, open: { kind: "new" }, ...only };
      const m = /^(run-)?(.+)$/.exec(sub);
      if (!m || !ID_RE.test(m[2]!)) return { page: "overview" };
      if (m[1]) return { page, open: { kind: "run", id: Number(m[2]) }, ...only };
      return { page, open: { kind: "flow", id: Number(m[2]) }, ...only, ...(section === undefined ? {} : { section }) };
    }
    // 舊的 Auto 頁 (已移除)：任務頁
    case "auto":
      return sub === "" ? { page: "tasks", id: null, filter: { ...TASK_QUERY } } : { page: "overview" };
    case "approvals": {
      if (sub !== "") return { page: "overview" };
      // 每次都是新的物件：頁面以物件是否換了判斷網址是否換了
      return { page, filter: approvalQuery(search) };
    }
    case "gitlab":
      return sub === "" ? { page, query: gitlabQuery(search) } : { page: "overview" };
    case "agents": {
      if (sub === "") return search === "" ? { page } : { page: "overview" };
      if (!NAME_RE.test(sub)) return { page: "overview" };
      if (search === "") return { page: "agent", name: sub };
      // 區塊：`section=<區塊>`，「用量」與「對話」之後可以接篩選；其他一律回到總覽
      const [first, more] = [search.split("&", 1)[0]!, search.slice(search.indexOf("&") + 1)];
      const section = AGENT_SECTIONS.find((x) => first === `section=${x}`);
      if (!section) return { page: "overview" };
      const route: RouteBase = { page: "agent", name: sub, section };
      if (first === search) return route;
      const got = section === "usage" ? strictQuery(more, USAGE_CHECKS) : section === "chats" ? strictQuery(more, { q: isText }) : null;
      if (got === null || got.size === 0) return { page: "overview" };
      return section === "usage" ? { ...route, usage: { ...AGENT_USAGE_QUERY, ...Object.fromEntries(got) } } : { ...route, q: got.get("q")! };
    }
    case "chats": {
      if (sub === "") {
        const got = strictQuery(search, { agent: isName, q: isText });
        return got === null || got.size === 0 ? { page, id: null } : { page, id: null, filter: { ...CHATS_QUERY, ...Object.fromEntries(got) } };
      }
      if (!CHAT_ID_RE.test(sub)) return { page: "overview" };
      if (search === "") return { page, id: sub };
      const at = /^at=([1-9][0-9]{0,14})$/.exec(search)?.[1];
      if (at !== undefined) return { page, id: sub, at: Number(at) };
      // 右分割的 Thread：只認 [`sideAt`] 的格式，與開啟的對話相同時不開；`side=approvals` 為核准
      const side = /^side=([^&=]*)$/.exec(search)?.[1] ?? "";
      if (side === SIDE_APPROVALS) return { page, id: sub, side };
      if (sideAt(side) === null) return { page, id: sub };
      return side === sub ? { page, id: sub } : { page, id: sub, side };
    }
    case "tasks": {
      // 選取的任務：?id=<id> (舊的 #/tasks/<id> 也接受) 與篩選；格式不對時只開清單
      if (sub !== "" && search !== "") return { page: "overview" };
      if (sub !== "") return ID_RE.test(sub) ? { page, id: Number(sub), filter: { ...TASK_QUERY } } : { page: "overview" };
      return { page, ...taskQuery(search) };
    }
    case "environments":
      if (sub === "" || sub === NEW_ENV) return search !== "" ? { page: "overview" } : sub === "" ? { page } : { page: "environment", name: null };
      if (!NAME_RE.test(sub)) return { page: "overview" };
      if (search !== "") {
        // 區塊：同 Agent 頁，只認 `section=<區塊>` 一個參數
        const section = ENV_SECTIONS.find((x) => search === `section=${x}`);
        return section ? { page: "environment", name: sub, section } : { page: "overview" };
      }
      return { page: "environment", name: sub };
    case "audit": {
      // 舊的 Auto log 分頁：任務執行
      const tab = sub === "" ? "summary" : sub === "auto" ? "runs" : AUDIT_TABS.find((t) => t === sub);
      return tab ? { page: "audit", tab, ...auditQuery(tab, search) } : { page: "overview" };
    }
    case "settings": {
      const key = search === "" ? undefined : strictQuery(search, { key: (v) => SETTING_RE.test(v) })?.get("key");
      if (search !== "" && key === undefined) return { page: "overview" };
      if (sub === "") return { page: "settings", section: "general" };
      // 舊的連結：環境已移到自己的頁面
      if (sub === "environment") return { page: "environments" };
      const section = SECTIONS.find((s) => s === sub);
      return section ? { page: "settings", section, ...(key === undefined ? {} : { key }) } : { page: "overview" };
    }
    default:
      return { page: "overview" };
  }
}

export function href(route: Route): string {
  const local = localHref(route);
  return route.host && !isMerged(route) ? `#/h/${route.host}${local.slice(1)}` : local;
}

function localHref(route: Route): string {
  switch (route.page) {
    case "overview":
      return route.task === undefined || route.task === null ? "#/" : `#/?task=${route.task}`;
    case "settings":
      return `#/settings/${route.section}${toSearch([["key", route.key]])}`;
    case "claudeFile":
      return `#/settings/claude/${route.file}`;
    case "agents":
      return "#/agents";
    case "system":
      return route.map ? "#/system?view=map" : "#/system";
    case "audit":
      return `#/audit/${route.tab}${toSearch([["q", route.q], ["all", route.all && route.q !== "" ? 1 : ""], ...AUDIT_KEYS[route.tab].filter((k) => k !== "q").map((k) => [k, route.filter?.[k]] as const)])}`;
    case "agent":
      return `#/agents/${encodeURIComponent(route.name)}${toSearch([["section", route.section], ...(route.section === "usage" && route.usage ? usagePairs({ ...route.usage, agent: "" }, AGENT_USAGE_QUERY) : []), ...(route.section === "chats" ? [["q", route.q?.trim() ? route.q : ""] as const] : [])])}`;
    case "remoteChat":
      return `#/agents/${encodeURIComponent(route.name)}/remote/${route.id}`;
    case "approvals":
      return `#/approvals${approvalSearch(route.filter)}`;
    case "tasks":
      return `#/tasks${taskSearch(route.id, route.filter)}`;
    case "lobby":
      return `#/lobby${route.closed ? "/archived" : ""}${route.side ? `?side=${route.side}` : ""}`;
    case "flows":
      return `#/flows${route.open === null ? "" : `/${route.open.kind === "new" ? "new" : route.open.kind === "run" ? `run-${route.open.id}` : route.open.id}`}${toSearch([["status", route.status], ["section", route.section]])}`;
    case "usage": {
      const f = route.filter ?? USAGE_QUERY;
      return `#/usage${toSearch(usagePairs(f, USAGE_QUERY))}`;
    }
    case "chats":
      return route.id === null ? `#/chats${toSearch([["agent", route.filter?.agent], ["q", route.filter?.q.trim() === "" ? "" : route.filter?.q]])}` : `#/chats/${route.id}${route.side ? `?side=${route.side}` : route.at ? `?at=${route.at}` : ""}`;
    case "newChat":
      return route.agent === null ? `#/chats/${NEW_CHAT}` : `#/chats/${NEW_CHAT}?agent=${encodeURIComponent(route.agent)}`;
    case "environment":
      return `#/environments/${route.name === null ? NEW_ENV : encodeURIComponent(route.name)}${route.name !== null && route.section ? `?section=${route.section}` : ""}`;
    case "gitlab": {
      const q = gitlabSearch(route.query);
      return q === "" ? "#/gitlab" : `#/gitlab?${q}`;
    }
    default:
      return `#/${route.page}`;
  }
}

/** 寫成網址的連結改成在 `host` 的 (合在一起的清單不變) */
export const hashOn = (host: string | null, hash: string): string => (host === null ? hash : href({ ...parseRoute(hash), host }));

/** 詳細頁屬於哪個導覽項目 (Agent 與環境在設定裡) */
export function navPage(route: Route): Page {
  switch (route.page) {
    case "agent":
    case "remoteChat":
    case "agents":
    case "environment":
    case "environments":
    case "claudeFile":
      return "settings";
    default:
      return route.page;
  }
}

/** 換頁 (加入瀏覽器的上一頁)；replace 時取代目前的紀錄 */
export function go(route: Route, replace = false) {
  const h = href(route);
  if (replace) window.location.replace(h);
  else window.location.hash = h;
}

/** 換了網址而頁面不變 (Agent 頁、環境頁、流程頁的區塊，同一頁的設定)：修改中的內容不會不見 */
export function samePage(a: Route, b: Route): boolean {
  if (href(a) === href(b)) return true;
  if ((a.host ?? null) !== (b.host ?? null)) return false;
  return (a.page === "lobby" && b.page === "lobby") || (a.page === "agent" && b.page === "agent" && a.name === b.name) || (a.page === "flows" && b.page === "flows" && a.open?.kind === "flow" && b.open?.kind === "flow" && a.open.id === b.open.id) || (a.page === "environment" && b.page === "environment" && a.name === b.name) || (a.page === "settings" && b.page === "settings" && a.section === b.section);
}

/** 瀏覽紀錄的位置 (Navigation API)；瀏覽器不支援時為 null */
function entryIndex(): number | null {
  const nav = (window as { navigation?: { currentEntry: { index: number } | null } }).navigation;
  return nav?.currentEntry?.index ?? null;
}

/**
 * 換頁時在瀏覽紀錄移動了幾筆 (上一頁為負)；0 為新的紀錄 (連結) 或瀏覽器不支援。
 * `traverse`：這次是瀏覽器的上一頁、下一頁 (新的紀錄也會讓位置加 1，只看位置分不出來)
 */
export function historyMoves(from: number | null, to: number | null, traverse: boolean): number {
  return traverse && from !== null && to !== null ? to - from : 0;
}

/** 目前的路由；`gen`：放棄未儲存的修改而換頁的次數 (當頁面的 key，放棄的草稿不留下) */
export function useRoute(): { route: Route; gen: number } {
  const [state, setState] = useState(() => ({ route: parseRoute(window.location.hash), gen: 0 }));
  useEffect(() => {
    /** 目前這一頁的紀錄位置；returning：留在原頁，正在移回這一筆 */
    let at = entryIndex();
    let returning = false;
    let traverse = false;
    const nav = (window as { navigation?: EventTarget }).navigation;
    const onEntry = (e: Event) => {
      traverse = (e as Event & { navigationType?: string | null }).navigationType === "traverse";
    };
    const onChange = (e: HashChangeEvent) => {
      const index = entryIndex();
      if (returning) {
        returning = false;
        if (index === at) return;
      }
      const to = window.location.hash || "#/";
      const next = parseRoute(to);
      // 有未儲存的修改：網址先換回來，等你確認 (components/LeaveGuard)
      const old = new URL(e.oldURL || window.location.href).hash || "#/";
      const moves = historyMoves(at, index, traverse);
      const move = moves === 0 ? () => window.location.replace(to) : () => window.history.go(moves);
      if (!samePage(parseRoute(old), next) && holdLeave(to, move)) {
        if (moves === 0) {
          // 新的紀錄：改成原頁，放棄時再換成要去的頁
          window.history.replaceState(window.history.state, "", old);
          at = index;
        } else {
          // 上一頁、下一頁：移回原本那一筆 (改寫網址會蓋掉那一頁的紀錄)
          returning = true;
          window.history.go(-moves);
        }
        return;
      }
      at = index;
      const bump = takeDiscarded() ? 1 : 0;
      setState((s) => ({ route: next, gen: s.gen + bump }));
    };
    nav?.addEventListener("currententrychange", onEntry);
    window.addEventListener("hashchange", onChange);
    return () => {
      nav?.removeEventListener("currententrychange", onEntry);
      window.removeEventListener("hashchange", onChange);
    };
  }, []);
  return state;
}

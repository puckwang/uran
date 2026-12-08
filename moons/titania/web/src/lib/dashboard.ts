// 總覽 (#/) 的 widget 版面：順序、大小、隱藏、時間範圍、略過的待處理項目與各 widget 的設定 (齒輪)，
// 存在這個瀏覽器 (localStorage)。讀入時逐項驗證：不認得的 widget 丟掉、少的補上 (預設位置在最後)，
// 其他欄位不對時用預設值。另有各 widget 用的純函式 (堆疊長條、彙整、格式)。

import type { DashboardRange } from "../api/types";
import { loadPref, savePref } from "./prefs";

export type WidgetId =
  | "alerts"
  | "queue"
  | "recent"
  | "system"
  | "trend"
  | "security"
  | "agents"
  | "repos"
  | "review"
  | "supervisor"
  | "gitlab"
  | "network"
  | "logs"
  | "quota"
  | "envs"
  | "portia"
  | "forward"
  | "audit";

/** 寬度：4 欄格線中的 1、2、4 欄 */
export type WidgetSize = 1 | 2 | 4;

export interface WidgetItem {
  id: WidgetId;
  size: WidgetSize;
  hide: boolean;
}

/** widget 的設定 (標題列的齒輪) */
export interface Options {
  /** 系統：用量的警示門檻 (%)，warn < bad */
  warn: number;
  bad: number;
  /** 任務：待核准等超過幾分鐘標示逾期 */
  overdueMin: number;
  /** Agent：最多顯示幾列 (其餘在側邊欄) */
  agentRows: number;
  /** Agent：排序的欄與方向 (widget 與側邊欄共用) */
  agentSort: AgentSort;
  agentDir: 1 | -1;
  /** 處理序列：等待中的任務 (縮小版、完整卡片、不顯示) */
  waitMode: "mini" | "card" | "hide";
  /** 完成序列：第一列以外 (一行一筆的清單、縮小版、卡片) */
  recentMode: "list" | "mini" | "card";
}

export const AGENT_SORTS = ["name", "environment", "model", "auto", "run", "tasks", "tools", "tokens", "usage", "repos"] as const;
export type AgentSort = (typeof AGENT_SORTS)[number];

export const DEFAULT_OPTIONS: Options = { warn: 70, bad: 85, overdueMin: 30, agentRows: 8, agentSort: "run", agentDir: -1, waitMode: "mini", recentMode: "list" };

export interface Layout {
  items: WidgetItem[];
  range: DashboardRange;
  /** 略過的待處理項目：key → 略過的時間 (epoch 毫秒)；24 小時後再出現 */
  dismissed: Record<string, number>;
  opts: Options;
}

/** 跨兩列的 widget (中或小時)：右側疊兩個元件，不留空格 */
export const TALL: ReadonlySet<WidgetId> = new Set<WidgetId>(["system", "repos"]);

/** 預設的順序、大小與是否隱藏 */
export const DEFAULTS: readonly WidgetItem[] = [
  { id: "alerts", size: 4, hide: false },
  { id: "queue", size: 4, hide: false },
  { id: "recent", size: 4, hide: false },
  { id: "system", size: 2, hide: false },
  { id: "trend", size: 2, hide: false },
  { id: "security", size: 2, hide: false },
  { id: "agents", size: 4, hide: false },
  { id: "repos", size: 2, hide: false },
  { id: "review", size: 2, hide: false },
  { id: "supervisor", size: 2, hide: false },
  { id: "gitlab", size: 2, hide: false },
  { id: "network", size: 2, hide: false },
  { id: "logs", size: 4, hide: false },
  { id: "quota", size: 2, hide: true },
  { id: "envs", size: 2, hide: true },
  { id: "portia", size: 1, hide: true },
  { id: "forward", size: 1, hide: true },
  { id: "audit", size: 4, hide: true },
];

export const RANGES: readonly DashboardRange[] = ["1h", "24h", "7d"];
export const DISMISS_MS = 24 * 60 * 60 * 1000;
/** 略過的項目最多記幾筆 (舊的先丟) */
const MAX_DISMISSED = 100;
const KEY = "uran.dashboard";

const IDS = new Set<string>(DEFAULTS.map((d) => d.id));

export function defaultLayout(): Layout {
  return { items: DEFAULTS.map((d) => ({ ...d })), range: "1h", dismissed: {}, opts: { ...DEFAULT_OPTIONS } };
}

function isSize(v: unknown): v is WidgetSize {
  return v === 1 || v === 2 || v === 4;
}

/** 存的 JSON → 版面；格式不對的部分用預設值 */
export function parseLayout(raw: string | null, now: number = Date.now()): Layout {
  const out = defaultLayout();
  if (raw === null || raw.length > 20_000) return out;
  let v: unknown;
  try {
    v = JSON.parse(raw);
  } catch {
    return out;
  }
  if (typeof v !== "object" || v === null || Array.isArray(v)) return out;
  const o = v as Record<string, unknown>;
  if (Array.isArray(o.items)) {
    const seen = new Set<string>();
    const items: WidgetItem[] = [];
    for (const x of o.items) {
      if (typeof x !== "object" || x === null) continue;
      const it = x as Record<string, unknown>;
      if (typeof it.id !== "string" || !IDS.has(it.id) || seen.has(it.id)) continue;
      seen.add(it.id);
      const def = DEFAULTS.find((d) => d.id === it.id)!;
      items.push({ id: def.id, size: isSize(it.size) ? it.size : def.size, hide: typeof it.hide === "boolean" ? it.hide : def.hide });
    }
    for (const d of DEFAULTS) if (!seen.has(d.id)) items.push({ ...d });
    out.items = items;
  }
  if (typeof o.range === "string" && (RANGES as readonly string[]).includes(o.range)) out.range = o.range as DashboardRange;
  if (typeof o.dismissed === "object" && o.dismissed !== null && !Array.isArray(o.dismissed)) {
    const entries = Object.entries(o.dismissed as Record<string, unknown>)
      .filter((e): e is [string, number] => e[0].length <= 200 && typeof e[1] === "number" && Number.isFinite(e[1]) && now - e[1] < DISMISS_MS && e[1] <= now)
      .sort((a, b) => b[1] - a[1])
      .slice(0, MAX_DISMISSED);
    out.dismissed = Object.fromEntries(entries);
  }
  if (typeof o.opts === "object" && o.opts !== null && !Array.isArray(o.opts)) {
    const p = o.opts as Record<string, unknown>;
    const int = (v: unknown, lo: number, hi: number, def: number) => (typeof v === "number" && Number.isInteger(v) && v >= lo && v <= hi ? v : def);
    const warn = int(p.warn, 1, 99, DEFAULT_OPTIONS.warn);
    const bad = int(p.bad, 2, 100, DEFAULT_OPTIONS.bad);
    // 門檻必須 warn < bad，否則兩個都用預設值
    const ok = warn < bad;
    out.opts = {
      warn: ok ? warn : DEFAULT_OPTIONS.warn,
      bad: ok ? bad : DEFAULT_OPTIONS.bad,
      overdueMin: int(p.overdueMin, 1, 1440, DEFAULT_OPTIONS.overdueMin),
      agentRows: int(p.agentRows, 3, 30, DEFAULT_OPTIONS.agentRows),
      agentSort: (AGENT_SORTS as readonly unknown[]).includes(p.agentSort) ? (p.agentSort as AgentSort) : DEFAULT_OPTIONS.agentSort,
      agentDir: p.agentDir === 1 ? 1 : -1,
      waitMode: p.waitMode === "card" || p.waitMode === "hide" ? p.waitMode : "mini",
      recentMode: p.recentMode === "mini" || p.recentMode === "card" ? p.recentMode : "list",
    };
  }
  return out;
}

/** 百分比的色調 (系統 widget 的門檻可調) */
export function toneAt(percent: number | null, o: Pick<Options, "warn" | "bad">): "ok" | "warn" | "bad" {
  if (percent === null) return "ok";
  const p = Math.round(percent);
  return p >= o.bad ? "bad" : p >= o.warn ? "warn" : "ok";
}

export function loadLayout(): Layout {
  return parseLayout(loadPref(KEY));
}

export function saveLayout(l: Layout): void {
  savePref(KEY, JSON.stringify(l));
}

/** 在顯示中的 widget 之間移動 (dir：-1 往前、1 往後)；隱藏的位置不變 */
export function moveItem(l: Layout, id: WidgetId, dir: -1 | 1): Layout {
  const visible = l.items.filter((x) => !x.hide);
  const vi = visible.findIndex((x) => x.id === id);
  const other = visible[vi + dir];
  if (vi < 0 || !other) return l;
  const items = [...l.items];
  const a = items.findIndex((x) => x.id === id);
  const b = items.findIndex((x) => x.id === other.id);
  [items[a], items[b]] = [items[b]!, items[a]!];
  return { ...l, items };
}

/** 拖拉：把 `id` 放到 `target` 的位置 (往後拖時放在後面) */
export function dropItem(l: Layout, id: WidgetId, target: WidgetId): Layout {
  if (id === target) return l;
  const items = [...l.items];
  const from = items.findIndex((x) => x.id === id);
  const to = items.findIndex((x) => x.id === target);
  if (from < 0 || to < 0) return l;
  const [it] = items.splice(from, 1);
  // 移除後目標往前一格：插在原索引即為往後拖時在目標之後、往前拖時在目標之前
  items.splice(to, 0, it!);
  return { ...l, items };
}

export function setItem(l: Layout, id: WidgetId, patch: Partial<Omit<WidgetItem, "id">>): Layout {
  return { ...l, items: l.items.map((x) => (x.id === id ? { ...x, ...patch } : x)) };
}

export function dismiss(l: Layout, key: string, now: number = Date.now()): Layout {
  return { ...l, dismissed: { ...l.dismissed, [key]: now } };
}

export function isDismissed(l: Layout, key: string, now: number = Date.now()): boolean {
  const at = l.dismissed[key];
  return at !== undefined && now - at < DISMISS_MS;
}

/** 配額的重置時間 → `12 分後重置`；沒有窗口時為 null */
export function quotaLabel(w: { used: number; resets_at: number } | null, nowS: number): string | null {
  if (!w) return null;
  const left = w.resets_at - nowS;
  if (left <= 0) return "已重置";
  const m = Math.ceil(left / 60);
  if (m < 60) return `${m} 分後重置`;
  const h = Math.floor(m / 60);
  if (h < 24) return `${h} 小時 ${m % 60} 分後重置`;
  return `${Math.floor(h / 24)} 天 ${h % 24} 小時後重置`;
}

/** 失敗率 (%)，沒有結束的任務時為 null */
export function failureRate(done: number, failed: number): number | null {
  const n = done + failed;
  return n === 0 ? null : Math.round((failed / n) * 100);
}

/** 失敗率達這個百分比時標示 */
export const FAILURE_WARN = 20;

/**
 * 系統 widget 右上角的狀態：已停止的服務 (未建立的不算) 優先，其次為所有用量中最嚴重的色調 (門檻可調)。
 */
export function systemHealth(down: number, percents: readonly (number | null)[], o: Pick<Options, "warn" | "bad"> = DEFAULT_OPTIONS): { tone: "ok" | "warn" | "bad"; text: string } {
  if (down > 0) return { tone: "bad", text: `${down} 個服務停止` };
  const tones = percents.map((p) => toneAt(p, o));
  return tones.includes("bad") ? { tone: "bad", text: "用量過高" } : tones.includes("warn") ? { tone: "warn", text: "用量偏高" } : { tone: "ok", text: "正常" };
}

// ---------------------------------------------------------------- 系統：堆疊長條

/** 堆疊長條的一段：`cls` 為顏色的 class (`k-e0-a1`、`k-uran` 等)，`value` 與 `total` 同單位 */
export interface Part {
  cls: string;
  label: string;
  value: number;
}

/** agent repo 的狀態：未提交的變更 > 未推送的 commit 數 > 推送狀態 (core 的 `state`)；黃色為要注意 */
export function repoState(r: { state: string; ahead?: number | null; dirty?: boolean | null; index_only?: boolean }): { text: string; warn: boolean; tip?: string } {
  if (r.dirty === true && r.index_only) return { text: "index 可能有未提交的變更", warn: true, tip: "index 改過還沒 commit (git add 之後)；加進 index 後又還原也會這樣，到下次 commit 為止" };
  if (r.dirty === true) return { text: "有未提交的變更", warn: true };
  if (r.ahead != null && r.ahead > 0) return { text: `${r.ahead} 個未推送 commit`, warn: true };
  switch (r.state) {
    case "synced":
      return { text: "已推送", warn: false };
    case "diverged":
      return { text: "與 origin 不同", warn: true };
    case "no_remote":
      return { text: "未推送過", warn: true };
    case "detached":
      return { text: "不在分支上", warn: false };
    default:
      return { text: "不明", warn: false };
  }
}

/** 系統的用量百分比 (總覽的長條與標題列的狀態共用)：CPU、RAM 取整台 (讀不到時為容器合計，兩者取大)，
 *  磁碟含 workspace 在另一個磁碟時的那一個 */
export function systemPercents(sys: {
  containers: readonly { state: string; cpu_x10: number | null; mem_used: number | null }[];
  cpus: number | null;
  mem_total: number | null;
  swap_total: number | null;
  swap_used: number | null;
  disk_total?: number | null;
  disk_used?: number | null;
  ws_disk_total?: number | null;
  ws_disk_used?: number | null;
  mem_available?: number | null;
  host_cpu_x10?: number | null;
}): { cpu: number | null; ram: number | null; swap: number | null; disk: number | null; wsDisk: number | null } {
  const running = sys.containers.filter((c) => c.state === "running");
  const cpuX10 = Math.max(
    running.reduce((a, c) => a + (c.cpu_x10 ?? 0), 0),
    sys.host_cpu_x10 ?? 0,
  );
  const hostMem = sys.mem_total && sys.mem_available != null ? sys.mem_total - sys.mem_available : 0;
  const mem = Math.max(
    running.reduce((a, c) => a + (c.mem_used ?? 0), 0),
    hostMem,
  );
  const pct = (part: number | null | undefined, whole: number | null | undefined) => (part == null || !whole ? null : Math.min(100, (part / whole) * 100));
  return {
    cpu: sys.cpus ? Math.min(100, cpuX10 / (sys.cpus * 10)) : null,
    ram: pct(mem, sys.mem_total),
    swap: pct(sys.swap_used, sys.swap_total),
    disk: pct(sys.disk_used, sys.disk_total),
    wsDisk: pct(sys.ws_disk_used, sys.ws_disk_total),
  };
}

/** Environment 第 `env` 個、其中第 `agent` 個 Agent 的顏色 (同一個 Environment 同色系；`agent` 為 null 時是容器本身) */
export function shade(env: number, agent: number | null): string {
  const e = ((env % 4) + 4) % 4;
  return agent === null ? `k-e${e}-self` : `k-e${e}-a${((agent % 6) + 6) % 6}`;
}

/** 各段 → 長條上的位置 (0–100)；超過 total 時等比例縮到 100，負值當 0 */
export function stack(parts: readonly Part[], total: number): { cls: string; label: string; x: number; w: number; value: number }[] {
  const vals = parts.map((p) => Math.max(0, p.value));
  const sum = vals.reduce((a, b) => a + b, 0);
  const scale = total > 0 ? 100 / Math.max(total, sum) : 0;
  let x = 0;
  return parts.map((p, i) => {
    const w = vals[i]! * scale;
    const seg = { cls: p.cls, label: p.label, x, w, value: vals[i]! };
    x += w;
    return seg;
  });
}

export interface EnvUsage {
  environment: string;
  /** Environment 容器的用量 (CPU% × 10、bytes)；沒在執行時為 null */
  cpu_x10: number | null;
  mem: number | null;
  swap: number | null;
  /** swap 為程序的 VmSwap 合計 (bytes) */
  agents: { name: string; cpu_x10: number; mem: number; swap: number }[];
  /** 容器本身 = 容器的用量 − 各 Agent 的合計 (不小於 0)；容器的 swap 讀不到時 swap 為 null */
  self: { cpu_x10: number; mem: number; swap: number | null };
}

/** Environment 的容器名稱 (system.stats 的 compose 服務名) */
export function envService(env: string): string {
  return env === "default" ? "agent" : `agent-env-${env}`;
}

/**
 * 系統用量依 Environment 分組：每個 Environment 的容器、其中各 Agent 的程序 (agents.usage)、容器本身；
 * 其他 uran 容器合計；系統 = 容器引擎的總量 − 所有容器。
 */
export function groupUsage(
  containers: readonly { name: string; state: string; cpu_x10: number | null; mem_used: number | null; swap_used: number | null }[],
  agents: readonly { name: string; cpu_x10: number; mem: number; swap?: number }[],
  meta: readonly { name: string; environment: string }[],
  environments: readonly string[],
): { envs: EnvUsage[]; others: { cpu_x10: number; mem: number } } {
  const running = containers.filter((c) => c.state === "running");
  const envOf = new Map(meta.map((m) => [m.name, m.environment]));
  const services = new Map(environments.map((e) => [envService(e), e]));
  const envs: EnvUsage[] = environments.map((e) => {
    const c = running.find((x) => x.name === envService(e));
    const raw = agents.filter((a) => (envOf.get(a.name) ?? "default") === e).map((a) => ({ name: a.name, cpu_x10: a.cpu_x10, mem: a.mem, swap: a.swap ?? 0 }));
    const rawSum = raw.reduce((acc, a) => ({ cpu: acc.cpu + a.cpu_x10, mem: acc.mem + a.mem }), { cpu: 0, mem: 0 });
    // Agent 的合計超過容器 (共享頁重複計算、兩次取樣的時間差) 時等比例縮到容器的量，長條與表格才一致
    const fit = (v: number, total: number, cap: number | null | undefined) => (cap != null && total > cap && total > 0 ? Math.round((v * cap) / total) : v);
    const mine = raw.map((a) => ({ ...a, cpu_x10: fit(a.cpu_x10, rawSum.cpu, c?.cpu_x10), mem: fit(a.mem, rawSum.mem, c?.mem_used) }));
    const sum = mine.reduce((acc, a) => ({ cpu: acc.cpu + a.cpu_x10, mem: acc.mem + a.mem, swap: acc.swap + a.swap }), { cpu: 0, mem: 0, swap: 0 });
    return {
      environment: e,
      cpu_x10: c ? (c.cpu_x10 ?? 0) : null,
      mem: c ? (c.mem_used ?? 0) : null,
      swap: c ? c.swap_used : null,
      agents: c ? mine : [],
      self: { cpu_x10: Math.max(0, (c?.cpu_x10 ?? 0) - sum.cpu), mem: Math.max(0, (c?.mem_used ?? 0) - sum.mem), swap: c?.swap_used == null ? null : Math.max(0, c.swap_used - sum.swap) },
    };
  });
  const others = running.filter((c) => !services.has(c.name)).reduce((acc, c) => ({ cpu_x10: acc.cpu_x10 + (c.cpu_x10 ?? 0), mem: acc.mem + (c.mem_used ?? 0) }), { cpu_x10: 0, mem: 0 });
  return { envs, others };
}

// ---------------------------------------------------------------- 網路：依網域彙整

export interface HostRow {
  name: string;
  environment: string;
  count: number;
  blocked: boolean;
  /** 最新一筆 (一鍵允許用它的欄位) */
  last: number;
}

/** egress 的網站紀錄 (新到舊) → 依「網域、Environment、結果」彙整，被拒的在前，再依次數 */
/** 網域的顯示：小寫，80、443 的 port 不寫 (其他 port 保留) */
export function hostName(name: string): string {
  return name.toLowerCase().replace(/:(?:80|443)$/, "");
}

export function hostRows(records: readonly { agent: string; name: string; outcome: string }[], ips: readonly { environment: string; ip: string }[]): HostRow[] {
  const envOf = new Map(ips.map((x) => [x.ip, x.environment]));
  const rows = new Map<string, HostRow>();
  records.forEach((r, i) => {
    const environment = envOf.get(r.agent) ?? "";
    const blocked = r.outcome === "blocked";
    const name = hostName(r.name);
    const key = `${name}\n${environment}\n${blocked}`;
    const row = rows.get(key);
    if (row) row.count += 1;
    else rows.set(key, { name, environment, count: 1, blocked, last: i });
  });
  return [...rows.values()].sort((a, b) => Number(b.blocked) - Number(a.blocked) || b.count - a.count || a.name.localeCompare(b.name));
}

/** 時間戳 (ISO) → `n` 格的直方圖 (`[from, to]`，右端算最後一格)；讀不出時間的略過 */
export function histogram(times: readonly string[], fromMs: number, toMs: number, n: number): number[] {
  const out = new Array<number>(n).fill(0);
  const span = toMs - fromMs;
  if (n <= 0 || span <= 0) return out;
  for (const t of times) {
    const ms = Date.parse(t);
    if (!Number.isFinite(ms) || ms < fromMs || ms > toMs) continue;
    out[Math.min(n - 1, Math.floor(((ms - fromMs) / span) * n))]! += 1;
  }
  return out;
}

/** 核准請求等了幾分鐘 (建立時間讀不出時為 null) */
export function waitedMinutes(created: string, nowMs: number): number | null {
  const ms = Date.parse(created);
  return Number.isFinite(ms) ? Math.max(0, Math.floor((nowMs - ms) / 60_000)) : null;
}

/** 數量的精簡寫法：1234 → 1.2k、12345 → 12k、1234567 → 1.2M (進位後不出現 10.0k、1000k) */
export function compact(n: number): string {
  if (n >= 999_500) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 9950) return `${Math.round(n / 1000)}k`;
  if (n >= 1000) return `${(n / 1000).toFixed(1)}k`;
  return String(n);
}

// ---------------------------------------------------------------- Logs

export type LogLevel = "error" | "warn" | "info";

/** 字樣前後不是英數 (底線、空白、符號都算分隔；`/` 開頭的路徑段不算) */
const word = (w: string) => new RegExp(`(?<![A-Za-z0-9/])(?:${w})(?![A-Za-z0-9])`, "i");
const ERROR_WORDS = word("errors?|exception|panic(?:ked)?|fatal|fail(?:ed|ure|s)?");
const WARN_WORDS = word("warn(?:ing)?|denied|blocked|refused|timeout|timed out");

/** log 的等級 (只是顯示的分類)：先看結構化的等級 (`level=warn`、`"level":"error"`、`[WARN]`、` ERROR `)，
 *  沒有時看字樣；「0 failed」「no error」「errors=0」這類不算 */
export function logLevel(message: string): LogLevel {
  const lv =
    /(?:\blevel\s*[=:]\s*"?|"level"\s*:\s*"|\[)(error|err|fatal|panic|crit|critical|warn|warning|info|debug|trace|notice)\b/i.exec(message) ??
    /(?:^|\s)(ERROR|ERR|FATAL|PANIC|WARN|WARNING|INFO|DEBUG|TRACE)(?=[\s:\]]|$)/.exec(message);
  if (lv) {
    const v = lv[1]!.toLowerCase();
    return /^(error|err|fatal|panic|crit|critical)$/.test(v) ? "error" : v.startsWith("warn") ? "warn" : "info";
  }
  const m = message.replace(/\b(?:no|0)\s+(?:errors?|failed|failures?)\b/gi, "").replace(/\b(?:errors?|failures?|failed)\s*[=:]\s*0\b/gi, "");
  if (ERROR_WORDS.test(m)) return "error";
  if (WARN_WORDS.test(m)) return "warn";
  return "info";
}

/** 各服務的 log (舊到新) 合併成新的在前：讀不出時間的行 (多行訊息的後續行) 沿用同一服務前一行的時間，跟著它 */
export function mergeLogs<T extends { ts_ms: number | null }, S>(parts: readonly { svc: S; entries: readonly T[] }[]): { svc: S; e: T }[] {
  const keyed = parts.flatMap(({ svc, entries }, p) => {
    let last = -1;
    return entries.map((e, i) => {
      if (e.ts_ms !== null) last = e.ts_ms;
      return { svc, e, key: last, p, i };
    });
  });
  // 新的在前；同一時間依服務的順序、服務內後面的在前
  return keyed.sort((a, b) => b.key - a.key || a.p - b.p || b.i - a.i).map(({ svc, e }) => ({ svc, e }));
}

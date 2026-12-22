// 狀態值 → 顯示文字與色調；不認得的值以清洗後的原文顯示

import type { Tone } from "../components/ui";
import { clean } from "./text";

type Label = { text: string; tone: Tone };

const TASK: Record<string, Label> = {
  queued: { text: "佇列中", tone: "off" },
  claimed: { text: "處理中", tone: "run" },
  done: { text: "完成", tone: "ok" },
  failed: { text: "失敗", tone: "bad" },
  cancelled: { text: "已取消", tone: "off" },
};

const APPROVAL: Record<string, Label> = {
  pending: { text: "待核准", tone: "warn" },
  approved: { text: "已核准", tone: "ok" },
  denied: { text: "已拒絕", tone: "bad" },
  used: { text: "已使用", tone: "off" },
  expired: { text: "已過期", tone: "off" },
};

const AGENT: Record<string, Label> = {
  working: { text: "執行中", tone: "run" },
  waiting: { text: "等待核准", tone: "warn" },
  session: { text: "使用中", tone: "run" },
  idle: { text: "閒置", tone: "ok" },
  off: { text: "關閉", tone: "off" },
};

const SERVICE: Record<string, Label> = {
  running: { text: "執行中", tone: "ok" },
  stopped: { text: "已停止", tone: "bad" },
  missing: { text: "未建立", tone: "off" },
};

const CHAT: Record<string, Label> = {
  running: { text: "執行中", tone: "run" },
  waiting: { text: "等你回答", tone: "warn" },
  review: { text: "待審查", tone: "ok" },
  idle: { text: "閒置", tone: "off" },
  failed: { text: "失敗", tone: "bad" },
  closed: { text: "已封存", tone: "off" },
};

const lookup = (table: Record<string, Label>, v: string): Label =>
  Object.hasOwn(table, v) ? table[v]! : { text: clean(v), tone: "off" };

export const taskLabel = (s: string) => lookup(TASK, s);
export const approvalLabel = (s: string) => lookup(APPROVAL, s);
export const agentLabel = (s: string) => lookup(AGENT, s);
export const serviceLabel = (s: string) => lookup(SERVICE, s);
export const chatLabel = (s: string) => lookup(CHAT, s);

const ENV_CONTAINER: Record<string, Label> = {
  running: { text: "執行中", tone: "ok" },
  stopped: { text: "已停止", tone: "off" },
  unknown: { text: "不明", tone: "off" },
};

/** 環境容器的狀態 */
export const envContainerLabel = (s: string) => lookup(ENV_CONTAINER, s);

/** 可以取消的任務狀態 */
export const isOpenTask = (s: string) => s === "queued" || s === "claimed";

const CONTAINER: Record<string, Label> = {
  running: { text: "執行中", tone: "ok" },
  restarting: { text: "重新啟動中", tone: "warn" },
  exited: { text: "已停止", tone: "bad" },
  dead: { text: "異常結束", tone: "bad" },
  created: { text: "已建立", tone: "off" },
  paused: { text: "已暫停", tone: "off" },
  removing: { text: "移除中", tone: "off" },
};

/** 容器引擎回報的容器狀態 */
export const containerLabel = (s: string) => lookup(CONTAINER, s);

// ---- 稽核 ----

/**
 * 主機稽核的 summary (`key=value` 以空白分隔，core 已遮蔽) → 欄位；同名取第一個。
 * 值含空白時會被切開，所以只用來顯示格式固定的欄位 (帳號、原因、數量)。
 */
export function summaryFields(summary: string): Map<string, string> {
  const out = new Map<string, string>();
  for (const tok of summary.split(" ")) {
    const i = tok.indexOf("=");
    if (i > 0 && !out.has(tok.slice(0, i))) out.set(tok.slice(0, i), tok.slice(i + 1));
  }
  return out;
}

/** 欄位名稱 (`key=` 的 key)：小寫英數、底線、點、連字號 */
const KV_KEY = /^([a-z_][a-z0-9_.-]{0,40})=(.*)$/;

/**
 * 稽核內容 `k=v k=v ...` → 依序的欄位 (同名的都保留)；值含空白時，接到前一個欄位。
 * 第一段不是 `key=` 時回 null (照原文顯示)。
 */
export function kvPairs(summary: string): [string, string][] | null {
  const out: [string, string][] = [];
  for (const tok of summary.split(" ")) {
    const m = KV_KEY.exec(tok);
    if (m) out.push([m[1]!, m[2]!]);
    else if (out.length === 0) return null;
    else out[out.length - 1]![1] += ` ${tok}`;
  }
  return out.length > 0 ? out : null;
}

/** 主機稽核的欄位名稱 → 中文 (不認得的照原文) */
const KV_LABEL: Record<string, string> = {
  actor: "操作者",
  user: "使用者",
  agent: "Agent",
  environment: "環境",
  task: "任務",
  task_id: "任務",
  todo_id: "待辦",
  chat: "對話",
  project: "專案",
  key: "設定鍵",
  value: "值",
  old: "原本",
  new: "改為",
  from: "從",
  to: "到",
  name: "名稱",
  path: "路徑",
  op: "操作",
  kind: "類型",
  ok: "成功",
  result: "結果",
  reason: "原因",
  count: "數量",
  minutes: "分鐘",
  port: "Port",
  domain: "網域",
  ecosystem: "生態系",
  scope: "範圍",
  loosening: "放寬",
  note: "備註",
  failures: "失敗次數",
};

/** 欄位名稱的中文；不認得的為 null */
export function kvLabel(key: string): string | null {
  return Object.hasOwn(KV_LABEL, key) ? KV_LABEL[key]! : null;
}

/** 主機稽核要顯示的欄位：來源 (`via`、`source`) 已在來源欄，不重複；格式不符時 null */
export function hostFields(summary: string): [string, string][] | null {
  const pairs = kvPairs(summary);
  return pairs === null ? null : pairs.filter(([k]) => k !== "via" && k !== "source");
}

const LOGOUT_REASON: Record<string, string> = { user: "登出", idle: "閒置登出", expired: "到期登出", evicted: "被新的 session 取代", others: "登出其他 session" };

/** WebUI 的登入、登出事件 → 中文 (登出依 reason；登出其他 session 帶數量) */
export function loginEventText(event: string, f: Map<string, string>): string {
  switch (event) {
    case "web_login":
      return "登入";
    case "web_login_failed":
      return "登入失敗";
    case "web_login_failed_suppressed":
      return "登入失敗 (超過上限，未逐筆記錄)";
    case "web_logout": {
      const reason = f.get("reason") ?? "user";
      const text = Object.hasOwn(LOGOUT_REASON, reason) ? LOGOUT_REASON[reason]! : `登出 (${clean(reason)})`;
      const n = f.get("count");
      return reason === "others" && n && /^[0-9]+$/.test(n) ? `${text} ×${n}` : text;
    }
    default:
      return clean(event);
  }
}

/** 主機稽核的來源：伺服器有給 `origin` 時用它；否則同 core 的判斷 (`via=web` 或 `web_*` 為 WebUI；actor 不是 user 的任務轉換為 daemon；其他為 CLI) */
export function originText(event: string, f: Map<string, string>, origin?: string): string {
  if (origin !== undefined) return ORIGIN[origin] ?? clean(origin);
  if (f.get("via") === "web" || event.startsWith("web_")) return "WebUI";
  if (event === "task" && f.get("actor") !== "user") return "daemon";
  return "CLI";
}

const ORIGIN: Record<string, string> = { cli: "CLI", web: "WebUI", daemon: "daemon" };

const DENY_REASON: Record<string, string> = {
  "not-allowlisted": "不在白名單",
  "unattributed-request": "無法辨識的請求",
  "no-upstream-route": "沒有對應的上游",
  "index-not-allowed": "不允許的索引",
  "method-not-allowed": "不允許的方法",
  "audit-unavailable": "稽核無法寫入",
};

const FAIL_REASON: Record<string, string> = {
  "upstream-unreachable": "連不上上游",
  "upstream-auth-failed": "上游拒絕憑證",
  "upstream-error": "上游錯誤",
  "upstream-probe-failed": "上游查詢失敗",
  "upstream-index-failed": "讀不到上游的 service index",
  "redirect-outside-proxy": "上游轉址到其他主機",
  "upstream-status": "上游回錯誤狀態",
  "stream-interrupted": "傳送中斷",
  "package-not-found": "找不到套件",
};

const OUTCOME: Record<string, string> = { ok: "成功", failed: "失敗", allowed: "放行", blocked: "封鎖", allow: "放行" };

/** Prospero 紀錄的結果 → 中文；`deny:<原因>`、`failed:<原因>` 翻成「拒絕：原因」、「失敗：原因」，不認得的原因照原文 (清洗後) */
export function outcomeText(o: string): string {
  if (Object.hasOwn(OUTCOME, o)) return OUTCOME[o]!;
  if (o.startsWith("deny:")) {
    const r = o.slice(5);
    return `拒絕：${Object.hasOwn(DENY_REASON, r) ? DENY_REASON[r]! : clean(r)}`;
  }
  if (o.startsWith("failed:")) {
    const r = o.slice(7);
    return `失敗：${Object.hasOwn(FAIL_REASON, r) ? FAIL_REASON[r]! : clean(r)}`;
  }
  return clean(o);
}

/** 失敗、封鎖、拒絕 */
export const isBadOutcome = (o: string) => o === "failed" || o.startsWith("failed:") || o === "blocked" || o.startsWith("deny");

// ---- 主機稽核的 GitLab 操作 (gitlab、gitlab_api、gitlab_api_dropped) ----

const GITLAB_KEYS = ["agent", "op", "task_id", "project", "iid", "kind", "detail", "session", "result", "reason", "at", "method", "path", "status", "ms", "count", "source", "via", "actor"];

/**
 * summary (`key=value` 以空白分隔) → 欄位；值可含空白 (到下一個已知的 `key=` 為止)。
 * 只認 GITLAB_KEYS 的鍵；同名取第一個。core 對沒有值的欄位寫 `null`，當成沒有這個欄位。
 */
export function gitlabFields(summary: string): Map<string, string> {
  const out = new Map<string, string>();
  const re = new RegExp(`(?:^| )(${GITLAB_KEYS.join("|")})=`, "g");
  const hits = [...summary.matchAll(re)];
  hits.forEach((m, i) => {
    const start = m.index! + m[0].length;
    const end = i + 1 < hits.length ? hits[i + 1]!.index! : summary.length;
    if (!out.has(m[1]!)) out.set(m[1]!, summary.slice(start, end));
  });
  for (const [k, v] of out) if (v === "null") out.delete(k);
  return out;
}

export const isGitlabEvent = (e: string) => e === "gitlab" || e === "gitlab_api" || e === "gitlab_api_dropped";

const GITLAB_EVENT: Record<string, string> = { gitlab: "GitLab 操作", gitlab_api: "GitLab API", gitlab_api_dropped: "GitLab API (略過)" };
export const gitlabEventText = (e: string) => (Object.hasOwn(GITLAB_EVENT, e) ? GITLAB_EVENT[e]! : clean(e));

const GITLAB_RESULT: Record<string, Label> = {
  ok: { text: "成功", tone: "ok" },
  pending: { text: "待核准", tone: "warn" },
  error: { text: "錯誤", tone: "bad" },
};
export const gitlabResultLabel = (s: string) => lookup(GITLAB_RESULT, s);

/** HTTP 狀態碼 ≥ 400 (或讀不出數字) 為失敗 */
export const isBadStatus = (s: string | undefined) => s !== undefined && !(/^[0-9]{3}$/.test(s) && Number(s) < 400);

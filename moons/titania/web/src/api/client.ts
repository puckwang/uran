// 唯一呼叫 fetch 的地方：同源、帶 cookie 與 X-Uran-CSRF (GET 也帶)、寫入類帶 JSON Content-Type。
// cookie 不分 port (localhost 的其他伺服器也收得到)，所以伺服器的每個 API 都要 cookie 與 token 兩者。
// token 只在 POST /api/login 的回應出現一次：存在這個模組的記憶體與 localStorage (本 origin 的所有分頁共用，
// 關閉瀏覽器後仍在，直到登出或 401、403)。每個請求送出前從 localStorage 讀最新的 (別的分頁重新登入後跟著換)；
// 重新整理或新分頁時讀回再以 GET /api/session 確認；讀不到就視為未登入。
// token 只放在 header，不放進 URL。

import { noteBuild } from "../lib/build";
import type { ApiErrorBody, KeyWarning, LoginResponse, SessionInfo } from "./types";

export class ApiError extends Error {
  readonly status: number;
  readonly field: string | undefined;
  /** 429 的 Retry-After (秒)；沒有或讀不出時 undefined */
  readonly retryAfter: number | undefined;
  /** 內容含 key 形狀，還沒送出 (lib/keyWarning) */
  readonly keyWarning: KeyWarning | undefined;
  constructor(status: number, message: string, field?: string, retryAfter?: number, keyWarning?: KeyWarning) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.field = field;
    this.retryAfter = retryAfter;
    this.keyWarning = keyWarning;
  }
}

/** Retry-After 的秒數 (只收 1–86400 的整數；日期格式不收) */
export function parseRetryAfter(v: string | null): number | undefined {
  if (v === null || !/^[0-9]{1,5}$/.test(v)) return undefined;
  const n = Number(v);
  return n >= 1 && n <= 86_400 ? n : undefined;
}

/** localStorage 的 key */
export const CSRF_KEY = "uran.csrf";
/** 伺服器產生的 token、確認用的 SHA-256：64 個小寫 hex */
const TOKEN_RE = /^[0-9a-f]{64}$/;

let csrf: string | null = null;
let onUnauthorized: () => void = () => {};

// 進行中的請求數 (不含背景輪詢)：頂列的細進度條
let inflight = 0;
// 其中的寫入 (POST)：這時重新載入可能中斷，或看不到結果
let writing = 0;
const activityListeners = new Set<() => void>();

function setInflight(delta: number): void {
  inflight += delta;
  for (const l of activityListeners) l();
}

/** 進行中的請求數 (背景輪詢不算) */
export function activeRequests(): number {
  return inflight;
}

/** 進行中的寫入 (POST) 數 */
export const activeWrites = (): number => writing;

export function subscribeActivity(fn: () => void): () => void {
  activityListeners.add(fn);
  return () => {
    activityListeners.delete(fn);
  };
}

/** 設定或清除 token (記憶體與 localStorage)；storage 無法使用時只留在記憶體 */
export function setCsrf(token: string | null): void {
  csrf = token;
  try {
    if (token === null) globalThis.localStorage.removeItem(CSRF_KEY);
    else globalThis.localStorage.setItem(CSRF_KEY, token);
  } catch {
    // 私密模式、被封鎖的 storage：只有本分頁，重新整理後就要重新登入
  }
}

/** localStorage 的 token；沒有、格式不符或 storage 例外時為 null */
function storedCsrf(): string | null {
  let t: string | null = null;
  try {
    t = globalThis.localStorage.getItem(CSRF_KEY);
  } catch {
    t = null;
  }
  return t !== null && TOKEN_RE.test(t) ? t : null;
}

/** 從 localStorage 讀回 token；讀不到、格式不符或 storage 例外時為未登入 */
export function restoreCsrf(): boolean {
  csrf = storedCsrf();
  return csrf !== null;
}

/** 這個請求要帶的 token：別的分頁換過 token 時用新的 (storage 無法使用時用記憶體的) */
function currentCsrf(): string | null {
  const stored = storedCsrf();
  if (stored !== null) csrf = stored;
  return csrf;
}

/** token 已不能用：只清掉這個請求用的那一個 (別的分頁可能已換成新的) */
function dropCsrf(used: string | null): void {
  if (used !== null && storedCsrf() !== null && storedCsrf() !== used) {
    csrf = storedCsrf();
    return;
  }
  setCsrf(null);
}

/** 串流用得到 token：本分頁有，或別的分頁登入後存在 localStorage (共用串流的 leader 可能停在登入頁) */
export function canStream(): boolean {
  return csrf !== null || storedCsrf() !== null;
}

/** 收到 401 或 403 時呼叫 (清掉 token 後回登入頁) */
export function setUnauthorizedHandler(fn: () => void): void {
  onUnauthorized = fn;
}

export interface ApiOptions {
  method?: "GET" | "POST";
  body?: unknown;
  /** false：401、403 不觸發回登入頁 (登入、確認 session 本身) */
  authRedirect?: boolean;
  signal?: AbortSignal;
  /** 背景輪詢：帶 `X-Uran-Poll: 1`，伺服器不延長 session 的閒置時間 */
  poll?: boolean;
}

/** 只接受本站的 API 路徑，避免組出跨站或 protocol-relative 的 URL */
export function isApiPath(path: string): boolean {
  const m = /^(\/api\/[A-Za-z0-9/_.-]*)(\?[A-Za-z0-9_.\-=&%~*'()!]*)?$/.exec(path);
  return m !== null && !m[1]!.includes("..") && !m[1]!.includes("//");
}

const STATUS_TEXT: Record<number, string> = {
  401: "請重新登入",
  403: "請求被拒絕",
  404: "找不到資料",
  413: "資料太大",
  429: "嘗試太多次，請稍後再試",
};

function errorText(status: number): string {
  return STATUS_TEXT[status] ?? (status >= 500 ? "伺服器錯誤" : "請求失敗");
}

async function readJson(res: Response): Promise<unknown> {
  const type = res.headers.get("content-type") ?? "";
  if (!type.toLowerCase().startsWith("application/json")) return null;
  try {
    return await res.json();
  } catch {
    return null;
  }
}

function asErrorBody(v: unknown): ApiErrorBody | null {
  if (typeof v !== "object" || v === null) return null;
  const o = v as Record<string, unknown>;
  if (typeof o.error !== "string") return null;
  return { error: o.error, field: typeof o.field === "string" ? o.field : undefined, key_warning: asKeyWarning(o.key_warning) };
}

/** 格式不符時當作沒有 (照一般錯誤顯示，不能確認) */
export function asKeyWarning(v: unknown): KeyWarning | undefined {
  if (typeof v !== "object" || v === null) return undefined;
  const { confirm, hits, total } = v as Record<string, unknown>;
  if (typeof confirm !== "string" || !TOKEN_RE.test(confirm) || typeof total !== "number" || !Array.isArray(hits) || hits.length === 0) return undefined;
  const ok = hits.every((h: unknown) => {
    const o = (h ?? {}) as Record<string, unknown>;
    return typeof o.field === "string" && typeof o.line === "number" && typeof o.kind === "string";
  });
  return ok ? { confirm, hits: hits as KeyWarning["hits"], total } : undefined;
}

export async function api<T>(path: string, opts: ApiOptions = {}): Promise<T> {
  if (!isApiPath(path)) throw new ApiError(0, "invalid API path");
  const method = opts.method ?? "GET";
  const headers: Record<string, string> = { Accept: "application/json" };
  const token = currentCsrf();
  if (token !== null) headers["X-Uran-CSRF"] = token;
  if (opts.poll === true) headers["X-Uran-Poll"] = "1";
  let body: string | undefined;
  if (method === "POST") {
    headers["Content-Type"] = "application/json";
    body = JSON.stringify(opts.body ?? {});
  }
  const tracked = opts.poll !== true;
  if (tracked) setInflight(1);
  if (method === "POST") writing += 1;
  try {
    return await send<T>(path, method, headers, body, opts, token);
  } finally {
    if (method === "POST") writing -= 1;
    if (tracked) setInflight(-1);
  }
}

async function send<T>(
  path: string,
  method: string,
  headers: Record<string, string>,
  body: string | undefined,
  opts: ApiOptions,
  token: string | null,
): Promise<T> {
  let res: Response;
  try {
    res = await fetch(path, {
      method,
      headers,
      body,
      credentials: "same-origin",
      mode: "same-origin",
      cache: "no-store",
      redirect: "error",
      // 不可用 no-referrer：Fetch 規範下非 GET/HEAD 的請求會因此送 `Origin: null` (Firefox、Safari)，
      // 伺服器的 Origin 檢查會拒絕登入與寫入。same-origin 只對本站送 Referer；頁面的 Referrer-Policy 仍為 no-referrer。
      referrerPolicy: "same-origin",
      signal: opts.signal,
    });
  } catch (e) {
    if (e instanceof DOMException && e.name === "AbortError") throw e;
    throw new ApiError(0, "無法連線");
  }
  noteBuild(res.headers.get("x-uran-build"));
  const data = await readJson(res);
  // 401 (session 失效) 與 403 (token 不符)：token 已不能用
  if ((res.status === 401 || res.status === 403) && opts.authRedirect !== false) {
    dropCsrf(token);
    // 別的分頁已重新登入：這個分頁沿用新的 token，不回登入頁
    if (csrf === null) onUnauthorized();
  }
  if (!res.ok) {
    const err = asErrorBody(data);
    throw new ApiError(res.status, err?.error ?? errorText(res.status), err?.field, res.status === 429 ? parseRetryAfter(res.headers.get("retry-after")) : undefined, err?.key_warning);
  }
  return data as T;
}

/** 即時更新的一個事件：與同一時間 `GET <topic>` 的狀態碼與回應相同；`age` 為伺服器開始抓這份資料至今的毫秒數 */
export interface StreamEvent {
  topic: string;
  status: number;
  age: number;
  body: unknown;
}

/** 一個 SSE 事件區塊 (以空行分隔) 中的 `data` 事件；其他 (註解行 `: ping`、未知事件、格式不符) 為 null */
export function parseStreamBlock(block: string): StreamEvent | null {
  let event = "message";
  const data: string[] = [];
  for (const line of block.split("\n")) {
    if (line.startsWith(":")) continue;
    const i = line.indexOf(":");
    const field = i < 0 ? line : line.slice(0, i);
    const value = i < 0 ? "" : line.slice(i + 1).replace(/^ /, "");
    if (field === "event") event = value;
    else if (field === "data") data.push(value);
  }
  if (event !== "data" || data.length === 0) return null;
  let v: unknown;
  try {
    v = JSON.parse(data.join("\n"));
  } catch {
    return null;
  }
  if (typeof v !== "object" || v === null) return null;
  const o = v as Record<string, unknown>;
  const int = (x: unknown): x is number => typeof x === "number" && Number.isInteger(x) && x >= 0;
  if (typeof o.topic !== "string" || !int(o.status) || !int(o.age) || !("body" in o)) return null;
  return { topic: o.topic, status: o.status, age: o.age, body: o.body };
}

/**
 * 開啟即時更新的串流 (`POST /api/stream`)，每個事件呼叫 `onEvent`，串流結束時 resolve。
 * 檢查與一般 API 相同 (cookie、token、Origin、JSON)；帶 `X-Uran-Poll: 1` (不算使用者操作)。
 * 收到任何資料 (含每秒的 `: ping`) 時呼叫 `onAlive`。
 * 401、403 同一般 API：token 已不能用時回登入頁。其他錯誤以 ApiError 丟出；`signal` 中止時丟 AbortError。
 */
export async function openStream(topics: string[], onEvent: (e: StreamEvent) => void, signal: AbortSignal, onAlive: () => void = () => {}): Promise<void> {
  if (topics.length === 0 || !topics.every(isApiPath)) throw new ApiError(0, "invalid API path");
  const token = currentCsrf();
  const headers: Record<string, string> = { Accept: "text/event-stream", "Content-Type": "application/json", "X-Uran-Poll": "1" };
  if (token !== null) headers["X-Uran-CSRF"] = token;
  let res: Response;
  try {
    res = await fetch("/api/stream", {
      method: "POST",
      headers,
      body: JSON.stringify({ topics }),
      credentials: "same-origin",
      mode: "same-origin",
      cache: "no-store",
      redirect: "error",
      referrerPolicy: "same-origin",
      signal,
    });
  } catch (e) {
    if (e instanceof DOMException && e.name === "AbortError") throw e;
    throw new ApiError(0, "無法連線");
  }
  noteBuild(res.headers.get("x-uran-build"));
  if (res.status === 401 || res.status === 403) {
    dropCsrf(token);
    if (csrf === null) onUnauthorized();
  }
  const type = (res.headers.get("content-type") ?? "").toLowerCase();
  if (!res.ok || !type.startsWith("text/event-stream") || res.body === null) {
    const err = asErrorBody(await readJson(res));
    throw new ApiError(res.status, err?.error ?? errorText(res.status), err?.field);
  }
  const reader = res.body.getReader();
  const decoder = new TextDecoder();
  let buf = "";
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return;
    onAlive();
    buf += decoder.decode(value, { stream: true });
    let i: number;
    while ((i = buf.indexOf("\n\n")) >= 0) {
      const e = parseStreamBlock(buf.slice(0, i));
      buf = buf.slice(i + 2);
      if (e !== null) onEvent(e);
    }
  }
}

/** 確認 session (token 從記憶體或 localStorage 取得)；沒有 token 或伺服器拒絕 (401、403) 時回 null */
export async function loadSession(): Promise<SessionInfo | null> {
  if (csrf === null && !restoreCsrf()) return null;
  try {
    return await api<SessionInfo>("/api/session", { authRedirect: false });
  } catch (e) {
    if (e instanceof ApiError && (e.status === 401 || e.status === 403)) {
      setCsrf(null);
      return null;
    }
    throw e;
  }
}

/** 等 uran 回應的上限 */
const REACH_MS = 10_000;

/** uran 有沒有回應 (登入與否都算；連不上、逾時、5xx 不算) */
export async function reachable(): Promise<boolean> {
  try {
    await api("/api/session", { authRedirect: false, poll: true, signal: AbortSignal.timeout(REACH_MS) });
    return true;
  } catch (e) {
    return e instanceof ApiError && e.status > 0 && e.status < 500;
  }
}

export async function login(user: string, password: string): Promise<void> {
  setCsrf(null);
  const r = await api<LoginResponse>("/api/login", {
    method: "POST",
    body: { user, password },
    authRedirect: false,
  });
  if (typeof r?.csrf !== "string" || !TOKEN_RE.test(r.csrf)) throw new ApiError(0, "unexpected login response");
  setCsrf(r.csrf);
}

export async function logout(): Promise<void> {
  try {
    await api("/api/logout", { method: "POST", authRedirect: false });
  } finally {
    setCsrf(null);
  }
}

// 時間與數字的顯示

import { clean } from "./text";

const ISO = /^\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}/;
const pad = (n: number) => String(n).padStart(2, "0");

function parse(s: string): Date | null {
  if (!ISO.test(s)) return null;
  const d = new Date(s);
  return Number.isNaN(d.getTime()) ? null : d;
}

/** ISO 8601 時間 → epoch 毫秒；其他格式為 null */
export const parseIso = (s: string): number | null => parse(s)?.getTime() ?? null;

/** ISO 8601 時間 → 本地 `YYYY-MM-DD HH:mm:ss`；其他格式原樣 (清洗後) 顯示 */
export function formatTime(s: string | null | undefined, withSeconds = true): string {
  if (!s) return "—";
  const d = parse(s);
  if (!d) return clean(s);
  const date = `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  const time = `${pad(d.getHours())}:${pad(d.getMinutes())}` + (withSeconds ? `:${pad(d.getSeconds())}` : "");
  return `${date} ${time}`;
}

/** 依日期分組 (稽核的表格)：每列的時間 (`HH:mm:ss`)；日期與前一列不同時 `day` 為日期 (日期標題列)，否則為 null。
 *  讀不出的時間照原文、不產生標題列 */
export function withDays<T>(rows: readonly T[], ts: (r: T) => string | null | undefined): { row: T; day: string | null; time: string }[] {
  let last: string | null = null;
  return rows.map((row) => {
    const full = formatTime(ts(row));
    const m = /^(\d{4}-\d{2}-\d{2}) (\d{2}:\d{2}(?::\d{2})?)$/.exec(full);
    if (!m) return { row, day: null, time: full };
    const day = m[1]! === last ? null : m[1]!;
    last = m[1]!;
    return { row, day, time: m[2]! };
  });
}

/** epoch 毫秒 → 本地 `YYYY-MM-DD HH:mm:ss`；null 為「—」 */
export function formatMs(ms: number | null | undefined): string {
  if (ms === null || ms === undefined || !Number.isFinite(ms)) return "—";
  return formatTime(new Date(ms).toISOString());
}

/** 多久以前：`剛剛` (< 60 秒)、`n 分前`、`n 小時前`、`n 天前` */
export function ago(s: number): string {
  if (s < 60) return "剛剛";
  if (s < 3600) return `${Math.floor(s / 60)} 分前`;
  if (s < 86400) return `${Math.floor(s / 3600)} 小時前`;
  return `${Math.floor(s / 86400)} 天前`;
}

/** 執行多久：`n 秒`、`n 分`、`n 小時`、`n 天` */
export function lasted(s: number): string {
  if (s < 60) return `${Math.floor(s)} 秒`;
  if (s < 3600) return `${Math.floor(s / 60)} 分`;
  if (s < 86400) return `${Math.floor(s / 3600)} 小時`;
  return `${Math.floor(s / 86400)} 天`;
}

/** 相對時間只用在 24 小時內 */
export const RECENT_S = 86400;

/**
 * 清單的時間 (全站統一)：24 小時內為相對時間 (`3 分前`)，其他為日期 (`YYYY-MM-DD`)；`full` 為完整時間 (hover 顯示)。
 * 未來的時間 (時鐘誤差) 在 1 分鐘內算「剛剛」，更久的顯示日期。讀不出的時間 `text` 與 `full` 都照原文。
 */
export function relTime(ts: string | number | null | undefined, now: number = Date.now()): { text: string; full: string } {
  if (ts === null || ts === undefined || ts === "") return { text: "—", full: "" };
  const ms = typeof ts === "number" ? ts : parseIso(ts);
  if (ms === null || !Number.isFinite(ms)) return { text: clean(String(ts)), full: clean(String(ts)) };
  const full = formatMs(ms);
  const s = Math.floor((now - ms) / 1000);
  if (s >= -60 && s < RECENT_S) return { text: ago(Math.max(0, s)), full };
  return { text: full.slice(0, 10), full };
}

/** 本地時間的時:分 */
export function formatHm(d: Date): string {
  return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

/** epoch 毫秒 → 同一天 `HH:mm` (`seconds` 時 `HH:mm:ss`)，其他天前面加 `MM/DD` */
export function shortTime(ms: number, now: number = Date.now(), seconds = false): string {
  const d = new Date(ms);
  const n = new Date(now);
  const sameDay = d.getFullYear() === n.getFullYear() && d.getMonth() === n.getMonth() && d.getDate() === n.getDate();
  const t = formatHm(d) + (seconds ? `:${pad(d.getSeconds())}` : "");
  return sameDay ? t : `${pad(d.getMonth() + 1)}/${pad(d.getDate())} ${t}`;
}

/** 從 now 起 minutes 分鐘後的本地時間：同一天 `HH:mm`，跨日 `MM/DD HH:mm` */
export function endAt(minutes: number, now: number = Date.now()): string {
  const start = new Date(now);
  const end = new Date(now + minutes * 60_000);
  const sameDay = start.getFullYear() === end.getFullYear() && start.getMonth() === end.getMonth() && start.getDate() === end.getDate();
  return sameDay ? formatHm(end) : `${pad(end.getMonth() + 1)}/${pad(end.getDate())} ${formatHm(end)}`;
}

/** 只顯示時:分 (總覽的最近事件) */
export function formatClock(s: string): string {
  const d = parse(s);
  return d ? formatHm(d) : clean(s);
}

/** 距離到期還有多久：`23 小時`、`15 分鐘`、`已到期` */
export function formatRemaining(expires: string, now: number = Date.now()): string {
  const d = parse(expires);
  if (!d) return clean(expires);
  const ms = d.getTime() - now;
  if (ms <= 0) return "已到期";
  const min = Math.floor(ms / 60_000);
  if (min < 60) return `${Math.max(min, 1)} 分鐘`;
  const h = Math.floor(min / 60);
  return h < 48 ? `${h} 小時` : `${Math.floor(h / 24)} 天`;
}

/** 由參數組 query string (只用 encodeURIComponent) */
export function query(params: Record<string, string | number>): string {
  const parts = Object.entries(params).map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(String(v))}`);
  return parts.length ? `?${parts.join("&")}` : "";
}

const NUM = new Intl.NumberFormat("en-US");

/** 數字加千分位；非有限數為「—」 */
export function formatNumber(n: number | null | undefined): string {
  return typeof n === "number" && Number.isFinite(n) ? NUM.format(n) : "—";
}

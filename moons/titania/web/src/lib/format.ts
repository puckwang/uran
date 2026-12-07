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

/** epoch 毫秒 → 本地 `YYYY-MM-DD HH:mm:ss`；null 為「—」 */
export function formatMs(ms: number | null | undefined): string {
  if (ms === null || ms === undefined || !Number.isFinite(ms)) return "—";
  return formatTime(new Date(ms).toISOString());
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

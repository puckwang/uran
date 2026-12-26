// 資源用量的換算與顯示 (純函式)：比例、色調門檻、bytes、CPU、時間長度

import type { SystemView } from "../api/types";
import { envService } from "./dashboard";

/** 用量的色調：≥ 90% 紅、≥ 80% 黃 */
export type UsageTone = "ok" | "warn" | "bad";

export const WARN_AT = 80;
export const BAD_AT = 90;

/** 先四捨五入到整數 (與圓餅顯示的值相同) 再判斷：89.6% 顯示為 90%，也是紅色 */
export function usageTone(percent: number | null): UsageTone {
  if (percent === null || !Number.isFinite(percent)) return "ok";
  const p = Math.round(percent);
  if (p >= BAD_AT) return "bad";
  if (p >= WARN_AT) return "warn";
  return "ok";
}

/** Agent 所在環境的容器的 RAM 上限 (Agent 的 RAM 以此為 100%)；取不到時為 null */
export function agentMemLimit(sys: SystemView | null | undefined, environment: string): number | null {
  return sys?.containers.find((c) => c.name === envService(environment))?.mem_limit ?? null;
}

/** 任務剩餘時間 ≤ 2 分鐘時轉黃 */
export const TASK_LEFT_WARN_S = 120;

/** used / total 的百分比 (0..100)；任一個沒有值或 total ≤ 0 時為 null */
export function percentOf(used: number | null | undefined, total: number | null | undefined): number | null {
  if (used === null || used === undefined || total === null || total === undefined || total <= 0) return null;
  return Math.min(100, Math.max(0, (used / total) * 100));
}

/** CPU% × 10 (單核 100%) 占全部 CPU 的百分比 */
export function cpuShare(cpuX10: number | null | undefined, cpus: number | null | undefined): number | null {
  if (cpuX10 === null || cpuX10 === undefined) return null;
  return percentOf(cpuX10 / 10, (cpus && cpus > 0 ? cpus : 1) * 100);
}

/** CPU% × 10 (單核 100%) → 占全部 CPU 的 `12.5%` (長條、圓餅、數字同一個基準) */
export function formatCpu(x10: number | null | undefined, cpus: number | null | undefined): string {
  const p = cpuShare(x10, cpus);
  return p === null ? "—" : `${p.toFixed(1)}%`;
}

const UNITS = ["B", "KiB", "MiB", "GiB", "TiB"];

/** bytes → `512 B`、`1.5 GiB` (1024 進位，小數一位) */
export function formatBytes(n: number | null | undefined): string {
  if (n === null || n === undefined || !Number.isFinite(n) || n < 0) return "—";
  let v = n;
  let i = 0;
  while (v >= 1024 && i < UNITS.length - 1) {
    v /= 1024;
    i++;
  }
  // 100 以上不顯示小數 (`310 MiB`)
  return i === 0 ? `${v} B` : `${v >= 99.95 ? Math.round(v) : v.toFixed(1)} ${UNITS[i]}`;
}

/** 秒 → `45 秒`、`12 分`、`3 小時 5 分`、`2 天 4 小時` */
export function formatDuration(s: number | null | undefined): string {
  if (s === null || s === undefined || !Number.isFinite(s) || s < 0) return "—";
  const sec = Math.floor(s);
  if (sec < 60) return `${sec} 秒`;
  const min = Math.floor(sec / 60);
  if (min < 60) return `${min} 分`;
  const h = Math.floor(min / 60);
  // 整點不寫「0 分」、整天不寫「0 小時」
  if (h < 24) return min % 60 === 0 ? `${h} 小時` : `${h} 小時 ${min % 60} 分`;
  return h % 24 === 0 ? `${Math.floor(h / 24)} 天` : `${Math.floor(h / 24)} 天 ${h % 24} 小時`;
}

/** 到 `untilMs` 還剩多少秒 (已過為 0) */
export function secondsLeft(untilMs: number | null | undefined, now: number = Date.now()): number | null {
  if (untilMs === null || untilMs === undefined) return null;
  return Math.max(0, Math.floor((untilMs - now) / 1000));
}

/** 毫秒 → `0.4 秒`、`12 秒`、`1 分 5 秒`；1 小時以上同 formatDuration */
export function formatTook(ms: number): string {
  if (ms < 9950) return `${Math.max(0.1, Math.round(ms / 100) / 10).toFixed(1)} 秒`;
  const sec = Math.round(ms / 1000);
  if (sec < 60 || sec >= 3600) return formatDuration(sec);
  return `${Math.floor(sec / 60)} 分${sec % 60 === 0 ? "" : ` ${sec % 60} 秒`}`;
}

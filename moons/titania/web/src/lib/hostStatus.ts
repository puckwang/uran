// 主機的連線狀態 (docs/hosts.md#連線狀態)：頂列的燈號、點開後的內容，與系統頁「其他主機」是否打開

import { useSyncExternalStore } from "react";
import type { HostView } from "../api/types";
import { errorText } from "./coreText";
import { formatHm, formatMs } from "./format";
import { TICK_MS, useTick } from "./stamp";
import { clean } from "./text";

/** `on` 已連上、`try` 重新連線中、`off` 連不上 */
export type Lamp = "on" | "try" | "off";

/** 斷線多久才算連不上：網路不穩時常短暫斷線，先閃黃燈。重試的間隔是 1、2、4、8、16、30 秒，這時約第 5 次失敗 */
export const GRACE_MS = 30_000;

export function lampOf(h: HostView, now: number): Lamp {
  if (h.state === "connected") return "on";
  // 版本不同：更新前連不上，不是短暫的
  return h.state === "version" || now - h.since_ms >= GRACE_MS ? "off" : "try";
}

const WORD: Record<Lamp, string> = { on: "已連上", try: "重新連線中", off: "連不上" };
export const lampText = (h: HostView, now: number): string => (h.state === "version" ? "版本不同" : WORD[lampOf(h, now)]);

/** `!` 的原因：連不上或版本不同；連上時沒有 */
export function downTip(h: HostView, now: number): string | undefined {
  if (h.state === "connected") return undefined;
  const why = h.why ? `：${clean(errorText(h.why) ?? h.why)}` : "";
  return `${lampText(h, now)}${why}${h.state === "version" ? "\n兩台要裝相同的版本" : ""}`;
}

/** 有主機斷線時每秒更新 (一段時間後才算連不上) */
export const useHostTick = (hosts: readonly HostView[]): number => useTick(hosts.some((h) => h.state !== "connected") ? 1000 : TICK_MS);

export interface HostSummary {
  lamp: Lamp;
  /** 燈號旁的字：連不上的一台寫名稱，兩台以上 (或 `short`) 寫幾台；其他情況沒有 */
  text: string;
  /** 每一台的狀態 (按鈕的名稱與提示) */
  label: string;
}

/** 全部主機合成一個燈號：有連不上的為紅燈，只有重新連線中的為黃燈 */
export function summarize(hosts: readonly HostView[], now: number, short: boolean): HostSummary {
  const down = hosts.filter((h) => lampOf(h, now) === "off");
  const lamp: Lamp = down.length > 0 ? "off" : hosts.some((h) => h.state !== "connected") ? "try" : "on";
  const text = down.length === 0 ? "" : short ? String(down.length) : down.length === 1 ? down[0]!.name : `${down.length} 台`;
  return { lamp, text, label: hosts.map((h) => `${h.name} ${lampText(h, now)}`).join("、") };
}

/** 過了多久 */
export function lasted(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  if (s < 60) return `${s} 秒`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m} 分鐘`;
  const h = Math.floor(m / 60);
  return h < 24 ? `${h} 小時 ${m % 60} 分` : `${Math.floor(h / 24)} 天 ${h % 24} 小時`;
}

/** 點開後一台的內容。`seen`：最後收到它的資料的時間 */
export function hostRows(h: HostView, now: number, seen: number | null): readonly [string, string][] {
  const rows: [string, string][] = [];
  if (h.state === "connected") {
    rows.push(["已連上", lasted(now - h.since_ms)]);
    if (h.latency_ms) rows.push(["延遲", `${h.latency_ms} ms`]);
    const f = h.follow;
    const synced = h.synced_ms ? `，${formatHm(new Date(h.synced_ms))} 確認` : "";
    rows.push(["設定", !f ? "各自設定" : f.problem ? "沒有套用，會再試" : !f.done ? "正在套用" : `已跟上${synced}`]);
    if (f?.missing?.length) rows.push(["還缺", `${f.missing.length} 個 Secret 或金鑰`]);
  } else {
    if (h.why) rows.push(["原因", clean(errorText(h.why) ?? h.why)]);
    if (h.state === "version") rows.push(["做法", `在兩台各執行 uran update${h.uran ? `，${h.name} 是 ${clean(h.uran)}` : ""}`]);
    rows.push(["已斷線", lasted(now - h.since_ms)]);
    const left = Math.ceil(((h.retry_ms ?? 0) - now) / 1000);
    rows.push(["下次重試", left > 0 ? `${left} 秒後` : "正在重試"]);
    if (seen !== null) rows.push(["資料停在", formatHm(new Date(seen))]);
    if (h.backup?.shown && h.backup.at) rows.push(["對話", `${formatMs(h.backup.at)} 的備份`]);
  }
  if (h.unsent > 0) rows.push(["等待送出", `${h.unsent} 則 Agent 之間的訊息`]);
  return rows;
}

// 系統頁「其他主機」的面板：從頂列也能打開
let open = false;
const listeners = new Set<() => void>();

export function setHostsPanel(on: boolean): void {
  if (open === on) return;
  open = on;
  for (const f of listeners) f();
}

const subscribe = (f: () => void) => (listeners.add(f), () => void listeners.delete(f));
export const useHostsPanel = (): boolean => useSyncExternalStore(subscribe, () => open);

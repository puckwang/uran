// 待核准的提醒：分頁標題 `(N) uran`；可選的瀏覽器通知 (只寫筆數，不含任何內容)

import { useEffect, useRef } from "react";
import { prefStore } from "./prefs";

export const BASE_TITLE = "uran";

/** 分頁標題 */
export function titleFor(pending: number): string {
  return pending > 0 ? `(${pending > 99 ? "99+" : pending}) ${BASE_TITLE}` : BASE_TITLE;
}

/** 通知的文字：只有筆數 */
export function notifyText(pending: number): string {
  return `${pending} 筆待核准`;
}

const notifyPref = prefStore<"on" | "off">("uran.notify", (raw) => (raw === "on" ? "on" : "off"));

export function useNotifyPref() {
  return notifyPref.use();
}

/** 瀏覽器支援且已允許 */
export function canNotify(): boolean {
  return typeof Notification !== "undefined" && Notification.permission === "granted";
}

/** 開啟通知：要求權限 (使用者在瀏覽器拒絕時維持關閉) */
export async function enableNotify(): Promise<boolean> {
  if (typeof Notification === "undefined") return false;
  const p = Notification.permission === "default" ? await Notification.requestPermission() : Notification.permission;
  notifyPref.set(p === "granted" ? "on" : "off");
  return p === "granted";
}

export function disableNotify(): void {
  notifyPref.set("off");
}

/** 標題與通知 (筆數增加時才通知) */
export function usePendingAlerts(pending: number | null) {
  const [pref] = useNotifyPref();
  const last = useRef<number | null>(null);
  useEffect(() => {
    if (pending === null) return;
    document.title = titleFor(pending);
    const before = last.current;
    last.current = pending;
    if (before !== null && pending > before && pref === "on" && canNotify()) {
      try {
        new Notification(BASE_TITLE, { body: notifyText(pending), tag: "uran-approvals" });
      } catch {
        // 不支援時略過
      }
    }
  }, [pending, pref]);
  useEffect(() => () => void (document.title = BASE_TITLE), []);
}

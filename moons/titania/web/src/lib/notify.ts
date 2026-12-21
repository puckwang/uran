// 待核准的提醒：分頁標題 `(N) uran`；可選的瀏覽器通知 (只寫筆數，不含任何內容)

import { useEffect, useRef } from "react";
import { api } from "../api/client";
import type { Overview } from "../api/types";
import { prefStore } from "./prefs";

export const BASE_TITLE = "uran";

/** 分頁隱藏 (串流關閉) 且開著通知時，以背景請求讀待核准數的間隔 */
export const HIDDEN_POLL_MS = 60_000;

/** 分頁標題：待核准數、目前頁名 */
export function titleFor(pending: number, page = ""): string {
  const base = page === "" ? BASE_TITLE : `${page} · ${BASE_TITLE}`;
  return pending > 0 ? `(${pending > 99 ? "99+" : pending}) ${base}` : base;
}

/** 要不要發通知：筆數增加 (第一次讀到的不算) */
export function shouldNotify(before: number | null, now: number): boolean {
  return before !== null && now > before;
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

function notify(pending: number): void {
  try {
    new Notification(BASE_TITLE, { body: notifyText(pending), tag: "uran-approvals" });
  } catch {
    // 不支援時略過
  }
}

/**
 * 標題與通知 (筆數增加時才通知)。
 * 分頁隱藏時即時更新的串流關閉：開著通知時改以背景請求 (`X-Uran-Poll`，不延長 session) 每分鐘讀一次待核准數。
 */
/** `waiting`：等你回答的權限詢問數，只加進分頁標題的數字 (通知只看待核准) */
export function usePendingAlerts(pending: number | null, page = "", waiting = 0) {
  const [pref] = useNotifyPref();
  const last = useRef<number | null>(null);
  const shown = useRef<number | null>(null);
  const observe = useRef((n: number, on: boolean) => {
    const before = last.current;
    last.current = n;
    if (on && shouldNotify(before, n) && canNotify()) notify(n);
  });
  useEffect(() => {
    if (pending !== null) shown.current = pending;
    if (shown.current !== null) document.title = titleFor(shown.current + waiting, page);
  }, [pending, page, waiting]);
  useEffect(() => {
    if (pending !== null) observe.current(pending, pref === "on");
  }, [pending, pref]);
  useEffect(() => {
    if (pref !== "on" || typeof document === "undefined") return;
    let timer: number | null = null;
    const stop = () => {
      if (timer !== null) window.clearInterval(timer);
      timer = null;
    };
    const tick = () => {
      api<Overview>("/api/overview", { poll: true })
        .then((o) => observe.current(o.status.approvals_pending, true))
        .catch(() => {});
    };
    const onVis = () => {
      stop();
      if (document.visibilityState === "hidden") timer = window.setInterval(tick, HIDDEN_POLL_MS);
    };
    document.addEventListener("visibilitychange", onVis);
    onVis();
    return () => {
      document.removeEventListener("visibilitychange", onVis);
      stop();
    };
  }, [pref]);
  useEffect(() => () => void (document.title = BASE_TITLE), []);
}

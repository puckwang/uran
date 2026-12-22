// 不屬於目前畫面的通知：請求完成時送出它的頁面或對話框已經離開 (由 App 的 Announcer 顯示)

import { useSyncExternalStore } from "react";

export interface Announcement {
  notice?: string;
  error?: string;
  link?: { href: string; label: string };
}

let current: Announcement | null = null;
const listeners = new Set<() => void>();
const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
};

/** 顯示一則 (取代前一則)；null 為收起 */
export function announce(a: Announcement | null): void {
  current = a;
  for (const l of listeners) l();
}

export const useAnnouncement = (): Announcement | null => useSyncExternalStore(subscribe, () => current);

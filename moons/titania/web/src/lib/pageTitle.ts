// 瀏覽器分頁標題裡目前開的是哪一個 (設定的區、Agent、環境、對話的標題)：頁面登記，Shell 接在頁名前

import { useEffect, useSyncExternalStore } from "react";

let detail = "";
const listeners = new Set<() => void>();
const set = (v: string) => {
  detail = v;
  for (const l of listeners) l();
};
const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
};

/** 登記這一頁的名稱 (先 clean)；離開時清除 */
export function usePageDetail(name: string): void {
  useEffect(() => {
    set(name);
    return () => set("");
  }, [name]);
}

export const useDetail = (): string => useSyncExternalStore(subscribe, () => detail);

/** `名稱 · 頁名`；沒有名稱時只有頁名 */
export const pageTitle = (name: string, page: string): string => (name === "" || name === page ? page : `${name} · ${page}`);

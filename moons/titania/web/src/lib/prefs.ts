// 瀏覽器只存畫面偏好 (導覽收合、主題、每頁筆數)；讀寫失敗 (隱私模式、被封鎖) 時用預設值。
// 偏好以小型 store 保存：同一分頁內的元件 (例如所有清單的每頁筆數) 一起更新。

import { useSyncExternalStore } from "react";

/** localStorage 讀取；例外時回 null */
export function loadPref(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

/** localStorage 寫入；例外時忽略 (只是偏好) */
export function savePref(key: string, value: string): void {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // 忽略
  }
}

/** 一個偏好：讀入時以 parse 驗證 (不認得的值用預設值)，寫入時存回 localStorage 並通知訂閱者 */
export function prefStore<T extends string | number>(key: string, parse: (raw: string | null) => T) {
  let value: T | null = null;
  const listeners = new Set<() => void>();
  const get = (): T => {
    if (value === null) value = parse(loadPref(key));
    return value;
  };
  const set = (v: T) => {
    value = v;
    savePref(key, String(v));
    for (const l of listeners) l();
  };
  const subscribe = (l: () => void) => {
    listeners.add(l);
    return () => {
      listeners.delete(l);
    };
  };
  const use = (): [T, (v: T) => void] => [useSyncExternalStore(subscribe, get, get), set];
  return { get, set, use };
}

const NAV_KEY = "uran.nav";

export function loadNavCollapsed(): boolean {
  return loadPref(NAV_KEY) === "collapsed";
}

export function saveNavCollapsed(collapsed: boolean): void {
  savePref(NAV_KEY, collapsed ? "collapsed" : "open");
}

/** 背景輪詢的間隔 (秒)：0 為關閉；這個瀏覽器的偏好 */
export const REFRESH_KEY = "uran.refreshSeconds";
export const DEFAULT_REFRESH_S = 10;
export const REFRESH_MIN_S = 5;
export const REFRESH_MAX_S = 300;
export const REFRESH_PRESETS = [5, 10, 30, 60, 120, 300, 0] as const;

/** 存的值：「0」(關閉) 或 5..=300 的十進位整數；其他 (含竄改、空白、小數) 用預設值 */
export function parseRefreshSeconds(raw: string | null): number {
  if (raw === "0") return 0;
  if (raw === null || !/^[1-9][0-9]{0,2}$/.test(raw)) return DEFAULT_REFRESH_S;
  const n = Number(raw);
  return n >= REFRESH_MIN_S && n <= REFRESH_MAX_S ? n : DEFAULT_REFRESH_S;
}

const refreshStore = prefStore<number>(REFRESH_KEY, parseRefreshSeconds);

/** 背景輪詢的間隔 (秒，0 為關閉)；所有輪詢共用，改變時立即套用 */
export function useRefreshSeconds(): [number, (s: number) => void] {
  return refreshStore.use();
}

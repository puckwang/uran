// 這個分頁的前端是不是舊版：頁面的 <meta name="uran-build"> 與回應的 X-Uran-Build 不同時為舊版
// (更新 uran 後，還開著的分頁與安裝成 app 的視窗仍在執行記憶體裡的舊前端，不會自己重新整理)。

import { useSyncExternalStore } from "react";

const BUILD_RE = /^[0-9a-f]{16}$/;

/** 頁面的 build id；開發伺服器沒有換掉字樣時為 null (不比對) */
const mine = ((): string | null => {
  const v = globalThis.document?.querySelector<HTMLMetaElement>('meta[name="uran-build"]')?.content ?? "";
  return BUILD_RE.test(v) ? v : null;
})();

let stale = false;
/** 上次收到 build id，或為此發出請求的時間 */
let checked = Date.now();
/** 這段時間內收到過就不必再問 */
const FRESH_MS = 10_000;
/** 該不該為了 build id 發一個請求；回傳 true 時記為已問 */
export function checkDue(now: number): boolean {
  // 時鐘倒退時也問
  if (now >= checked && now - checked < FRESH_MS) return false;
  checked = now;
  return true;
}
/** 伺服器最後回報的 build id：改變時告訴其他分頁 (共用串流時，只有一個分頁會收到串流的回應) */
let latest = mine;
const listeners = new Set<() => void>();

/** 兩個都是合法的 build id 而且不同 */
export const differs = (page: string | null, server: string | null): boolean => page !== null && server !== null && BUILD_RE.test(server) && page !== server;

const channel = typeof window === "undefined" || typeof BroadcastChannel === "undefined" ? null : new BroadcastChannel("uran-build");
channel?.addEventListener("message", (ev: MessageEvent) => {
  if (typeof ev.data === "string" && BUILD_RE.test(ev.data)) apply(ev.data);
});

/** 每個 API 回應的 `X-Uran-Build` (沒有或格式不符時不改變判斷) */
export function noteBuild(server: string | null): void {
  if (server === null || !BUILD_RE.test(server)) return;
  checked = Date.now();
  if (server !== latest) channel?.postMessage(server);
  apply(server);
}

function apply(server: string): void {
  latest = server;
  const next = differs(mine, server);
  if (next === stale) return;
  stale = next;
  for (const l of listeners) l();
}

const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
};

export const useStale = (): boolean => useSyncExternalStore(subscribe, () => stale);

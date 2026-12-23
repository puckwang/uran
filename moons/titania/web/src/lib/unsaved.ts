// 未儲存的修改：各編輯元件以 useUnsaved 登記項數；換頁 (lib/router 的 useRoute，含上一頁) 前先確認，關閉或重新整理時由瀏覽器提醒。

import { useEffect, useRef, useState, useSyncExternalStore } from "react";

const counts = new Map<symbol, number>();
/** 等你確認要不要離開的網址 (hash)；null：沒有 */
let leaving: string | null = null;
/** 確認放棄後怎麼過去 (由瀏覽紀錄移動，或取代目前的紀錄) */
let proceed: () => void = () => {};
/** 確認放棄後還沒換頁：換頁時一定重新掛載頁面 (見 [`takeDiscarded`]) */
let discarded = false;
/** 秘密類欄位 (Secret、憑證) 的清除函式：session 到期時立即清掉，不等重新登入 */
const secrets = new Map<symbol, () => void>();
const listeners = new Set<() => void>();
const notify = () => {
  for (const l of listeners) l();
};
const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
};

/** 登記未儲存的項數 (0 為沒有)；回傳取消登記 */
export function setUnsaved(key: symbol, count: number): () => void {
  if (count > 0) counts.set(key, count);
  else counts.delete(key);
  notify();
  return () => {
    if (counts.delete(key)) notify();
  };
}

export const unsavedCount = (): number => [...counts.values()].reduce((a, b) => a + b, 0);

/** 不再保留未儲存的修改 (你確認放棄，或對象已刪除、改名)：之後換頁不再詢問 */
export function discardUnsaved(): void {
  counts.clear();
  leaving = null;
  notify();
}

/** 換頁前：有未儲存的修改時記下要去的網址並回傳 true (呼叫端留在原頁)；`move` 在確認放棄後換頁 */
export function holdLeave(to: string, move: () => void): boolean {
  if (unsavedCount() === 0) return false;
  leaving = to;
  proceed = move;
  notify();
  return true;
}

/** 確認放棄未儲存的修改：換到原本要去的頁 */
export function confirmLeave(): void {
  const move = proceed;
  discardUnsaved();
  discarded = true;
  move();
}

/**
 * 這次換頁是否在放棄修改之後 (讀一次就清除)。馬上又按上一頁時，兩次換頁可能在同一次 render，
 * 頁面沒有卸載而留著放棄的草稿：換頁時改變頁面的 key
 */
export function takeDiscarded(): boolean {
  const d = discarded;
  discarded = false;
  return d;
}

export function cancelLeave(): void {
  leaving = null;
  notify();
}

/** 這個元件目前未儲存的項數 (卸載時清除) */
export function useUnsaved(count: number): void {
  useEffect(() => setUnsaved(Symbol(), count), [count]);
}

/** 已確認要重新載入：下一次 beforeunload 不再問 (登記的項數不動，之後照常提醒) */
let reloading = false;
export function allowReload(): void {
  reloading = true;
}
export function takeReload(): boolean {
  const r = reloading;
  reloading = false;
  return r;
}

/** 只有重新載入才會失去的內容 (換頁不問)：元件登記的數量 */
const volatile = new Set<symbol>();
export const volatileCount = (): number => volatile.size;

/** `on`：這個元件有重新載入就會失去的內容，換頁時不詢問 (例如選到一半的回答) */
export function useVolatile(on: boolean): void {
  useEffect(() => {
    if (!on) return;
    const key = Symbol();
    volatile.add(key);
    return () => {
      volatile.delete(key);
    };
  }, [on]);
}

/** 登記有內容的秘密類欄位；`clear` 清掉 state (受控的輸入框跟著清空)。回傳取消登記 */
export function setSecret(key: symbol, clear: () => void): () => void {
  secrets.set(key, clear);
  return () => {
    secrets.delete(key);
  };
}

/** session 到期：清掉所有秘密類欄位，也不再算未儲存 (頁面不因為它們而留在記憶體)；回傳是否清掉了內容 */
export function dropSecrets(): boolean {
  const all = [...secrets];
  secrets.clear();
  for (const [key, clear] of all) {
    counts.delete(key);
    clear();
  }
  if (all.length > 0) notify();
  return all.length > 0;
}

/**
 * 秘密類欄位 (Secret、密碼、憑證)：`count` 為有內容的欄位數，session 到期時呼叫 `clear`。
 * `unsaved`：算進未儲存的修改 (對話框裡的欄位不算)
 */
export function useSecret(count: number, clear: () => void, unsaved = true): void {
  const latest = useRef(clear);
  latest.current = clear;
  useEffect(() => {
    if (count === 0) return;
    const key = Symbol();
    const forget = setSecret(key, () => latest.current());
    const undo = unsaved ? setUnsaved(key, count) : null;
    return () => {
      forget();
      undo?.();
    };
  }, [count, unsaved]);
}

/** 同 useUnsaved；儲存成功時呼叫回傳的函式：送出的草稿在重新讀取完成前就不算未儲存 */
export function useUnsavedDraft(count: number, draft: unknown): () => void {
  const key = JSON.stringify(draft);
  const [saved, setSaved] = useState<string | null>(null);
  useUnsaved(key === saved ? 0 : count);
  return () => setSaved(key);
}

/** 確認對話框用：要去的網址與未儲存的項數 */
export function useLeaving(): { to: string | null; count: number } {
  const to = useSyncExternalStore(subscribe, () => leaving);
  const count = useSyncExternalStore(subscribe, unsavedCount);
  return { to, count };
}

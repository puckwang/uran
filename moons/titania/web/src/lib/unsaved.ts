// 未儲存的修改：各編輯元件以 useUnsaved 登記項數；換頁 (lib/router 的 useRoute，含上一頁) 前先確認，關閉或重新整理時由瀏覽器提醒。

import { useEffect, useState, useSyncExternalStore } from "react";

const counts = new Map<symbol, number>();
/** 等你確認要不要離開的網址 (hash)；null：沒有 */
let leaving: string | null = null;
/** 確認放棄後怎麼過去 (由瀏覽紀錄移動，或取代目前的紀錄) */
let proceed: () => void = () => {};
/** 確認放棄後還沒換頁：換頁時一定重新掛載頁面 (見 [`takeDiscarded`]) */
let discarded = false;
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

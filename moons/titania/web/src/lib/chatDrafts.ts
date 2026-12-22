// 還沒送出的文字：對話輸入框依對話 id (新對話為 NEW)，GitLab 的留言與回覆、任務的回答依各自的 key，留在記憶體，換頁再回來還在；session 到期後同一個帳號重新登入也還在，登出或換帳號時清除，不寫入瀏覽器。

import { useSyncExternalStore } from "react";

/** 新對話的第一句 */
export const NEW = "new";

const drafts = new Map<string, string>();
/** 清除過幾次 */
let cleared = 0;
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

export const chatDraft = (key: string): string => drafts.get(key) ?? "";

export function setChatDraft(key: string, text: string): void {
  if (text === "") drafts.delete(key);
  else drafts.set(key, text);
  notify();
}

/** 送出時取走草稿；回傳送出失敗時的還原：送出期間又打的字接在後面，期間登出 (已清除) 時不還原 */
export function takeChatDraft(key: string): () => void {
  const sent = chatDraft(key);
  const at = cleared;
  setChatDraft(key, "");
  return () => {
    if (at !== cleared) return;
    const now = chatDraft(key);
    setChatDraft(key, now === "" ? sent : `${sent}\n${now}`);
  };
}

export function clearChatDrafts(): void {
  drafts.clear();
  cleared += 1;
  notify();
}

export function useChatDraft(key: string): [string, (text: string) => void] {
  return [useSyncExternalStore(subscribe, () => chatDraft(key)), (text) => setChatDraft(key, text)];
}

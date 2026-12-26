// 還沒送出的文字：對話輸入框依對話 id (新對話為 NEW)，GitLab 的留言與回覆、任務的回答依各自的 key，留在記憶體，換頁再回來還在；session 到期後同一個帳號重新登入也還在，登出或換帳號時清除。
// 不寫入瀏覽器；唯一的例外是「重新整理」(components/StaleBar)：stashDrafts 暫存到這個分頁的 sessionStorage，新的頁面一載入就讀回並刪除。

import { useSyncExternalStore } from "react";
import { clearArtifactDrafts } from "./artifactDraft";
import { clearAttachments, hasAttachments } from "./attachments";
import { clearReplying, isReplyTo, replying, setReplying } from "./replying";
import { clearOutgoing, outgoingBoxes, outgoingOnLeave, unsentReply, unsentText } from "./outbox";

/** 新對話的第一句 */
export const NEW = "new";
/** 新對話第一句要給的 Agent (與文字一起保留；網址有指定時以網址為準) */
export const NEW_AGENT = "new agent";

/** GitLab 留言的「internal note」勾選：key 為文字的 key 加上這段 */
export const INTERNAL = " internal";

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

/** 草稿屬於哪個帳號 (登出後為 null) */
let owner: string | null = null;
export const draftOwner = (): string | null => owner;
export function setDraftOwner(user: string | null): void {
  owner = user;
}

/** 正在送出、成功後才清除的草稿：不暫存 (伺服器可能已收到，讀回來會讓人再送一次) */
const sending = new Set<string>();
/** 已按下「重新整理」，正在等瀏覽器離開 */
let leaving = false;
/** 離開時被中斷的送出 (同樣可能已送到)：還原前的文字。使用者再改這份草稿時移除 */
const aborted = new Map<string, string>();

/** 送出期間標記這份草稿；回傳取消標記 */
export function markSending(key: string): () => void {
  sending.add(key);
  return () => {
    sending.delete(key);
    if (leaving) aborted.set(key, "");
  };
}

/** sessionStorage 的 key */
export const STASH_KEY = "uran.drafts";

/** 現在留得住的草稿：不含正在送出與離開時被中斷的；留言的勾選在有新打的文字時留著 */
function keptDrafts(): [string, string][] {
  const kept = (k: string): string => (sending.has(k) ? "" : (aborted.get(k) ?? chatDraft(k)));
  const out: [string, string][] = [];
  // 沒送出的訊息放回草稿 (在新打的前面)
  for (const [k, text] of new Map([...outgoingBoxes().map((b) => [b, ""] as const), ...drafts])) {
    const unsent = unsentText(k);
    if (unsent !== "") {
      out.push([k, [unsent, kept(k)].filter((t) => t !== "").join("\n")]);
      continue;
    }
    const v = kept(k) || (k.endsWith(INTERNAL) && kept(k.slice(0, -INTERNAL.length)) !== "" ? text : "");
    if (v !== "") out.push([k, v]);
  }
  return out;
}

/** 重新載入前暫存草稿與帳號；沒有草稿時不寫。回傳草稿是否留得住 (storage 不能用、放不下時為 false) */
export function stashDrafts(): boolean {
  // 先刪掉上一次的 (那次重新載入沒有完成)：不把已送出或清掉的讀回來
  dropStash();
  const list = keptDrafts();
  // 附加的檔案放不進 sessionStorage，重新載入後要再選一次
  if (list.length === 0) return !hasAttachments();
  const replies = list.map(([k]) => [k, replying(k) ?? unsentReply(k)]).filter(([, to]) => to !== null);
  try {
    globalThis.sessionStorage.setItem(STASH_KEY, JSON.stringify({ owner, drafts: list, ...(replies.length === 0 ? {} : { replies }) }));
    return !hasAttachments();
  } catch {
    return false;
  }
}

const stashOnLeave = () => void stashDrafts();

/** 即將重新載入：離開頁面的當下才暫存，等待期間打的字也留著 */
export function stashOnReload(): void {
  leaving = true;
  outgoingOnLeave();
  aborted.clear();
  // 同一個函式只會登記一次：上一次的重新載入被取消時不會重複
  window.addEventListener("pagehide", stashOnLeave, { once: true });
}

/** 刪除暫存 (決定不重新載入、登出) */
export function dropStash(): void {
  try {
    globalThis.sessionStorage.removeItem(STASH_KEY);
  } catch {
    // storage 不能用：本來就沒有暫存
  }
}

/** 頁面載入時讀回暫存並立即刪除；沒有帳號或格式不符時整份丟掉。登入的帳號不同時由 App 清除 */
export function restoreDrafts(): void {
  let raw: string | null = null;
  try {
    raw = globalThis.sessionStorage.getItem(STASH_KEY);
  } catch {
    return;
  }
  if (raw === null) return;
  dropStash();
  let v: unknown;
  try {
    v = JSON.parse(raw);
  } catch {
    return;
  }
  const o = (v ?? {}) as { owner?: unknown; drafts?: unknown; replies?: unknown };
  const pair = (x: unknown): x is [string, string] => Array.isArray(x) && x.length === 2 && x.every((s) => typeof s === "string");
  if (typeof o.owner !== "string" || !Array.isArray(o.drafts) || !o.drafts.every(pair)) return;
  owner = o.owner;
  for (const [k, text] of o.drafts) drafts.set(k, text);
  // 正在回覆哪一則跟著文字回來
  if (Array.isArray(o.replies)) for (const x of o.replies) if (Array.isArray(x) && drafts.has(x[0]) && isReplyTo(x[1])) setReplying(x[0], x[1]);
  notify();
}

export const chatDraft = (key: string): string => drafts.get(key) ?? "";

export function setChatDraft(key: string, text: string): void {
  aborted.delete(key);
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
    if (leaving) aborted.set(key, now);
  };
}

export function clearChatDrafts(): void {
  drafts.clear();
  aborted.clear();
  clearOutgoing();
  clearReplying();
  clearArtifactDrafts();
  clearAttachments();
  cleared += 1;
  notify();
}

export function useChatDraft(key: string): [string, (text: string) => void] {
  return [useSyncExternalStore(subscribe, () => chatDraft(key)), (text) => setChatDraft(key, text)];
}

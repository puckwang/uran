// 正在回覆哪一則 (docs/web/chats.md「回覆某一則」)：依對話留在記憶體，換頁再回來還在，登出時清除 (lib/chatDrafts 的 clearChatDrafts)

import { useSyncExternalStore } from "react";
import type { ReplyTo } from "./chat";

const targets = new Map<string, ReplyTo>();
const listeners = new Set<() => void>();
const notify = () => listeners.forEach((l) => l());
const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => void listeners.delete(l);
};

export const replying = (chat: string): ReplyTo | null => targets.get(chat) ?? null;
export const useReplying = (chat: string): ReplyTo | null => useSyncExternalStore(subscribe, () => replying(chat));

export function setReplying(chat: string, to: ReplyTo | null): void {
  if (to === null) targets.delete(chat);
  else targets.set(chat, to);
  notify();
}

export function clearReplying(): void {
  targets.clear();
  notify();
}

/** 由 sessionStorage 讀回的格式 */
export function isReplyTo(x: unknown): x is ReplyTo {
  const o = (x ?? {}) as Partial<ReplyTo>;
  return Number.isSafeInteger(o.seq) && (o.who === "you" || o.who === "agent" || o.who === "main") && typeof o.text === "string";
}

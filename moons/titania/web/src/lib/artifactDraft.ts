// 看 Artifact 時還沒送出的留言與選擇 (docs/web/artifacts.md「留言」)：關掉再開還在，登出時清除。

import { useSyncExternalStore } from "react";
import type { ArtifactView } from "../api/types";
import type { Place } from "./artifact";
import { clean } from "./text";

export interface Note extends Place {
  key: number;
  /** 寫的時候看的是哪一版的哪一頁 */
  version: number;
  page: string;
  text: string;
}
export interface ArtifactDraft {
  notes: readonly Note[];
  /** 選了哪一個；null 為「都要再改」，還沒選時沒有 */
  choice?: string | null;
}

export const AGAIN = "都要再改";
/** 一次最多幾則 */
export const MAX_NOTES = 30;
const NONE: ArtifactDraft = { notes: [] };

const drafts = new Map<string, ArtifactDraft>();
const listeners = new Set<() => void>();
const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => void listeners.delete(l);
};
let last = 0;

export const artifactDraft = (key: string): ArtifactDraft => drafts.get(key) ?? NONE;
/** `key`：哪一台的哪一份 */
export const useArtifactDraft = (key: string): ArtifactDraft => useSyncExternalStore(subscribe, () => artifactDraft(key));
export function setArtifactDraft(key: string, d: ArtifactDraft | null): void {
  if (d === null || isEmpty(d)) drafts.delete(key);
  else drafts.set(key, d);
  for (const l of listeners) l();
}
export const isEmpty = (d: ArtifactDraft): boolean => d.notes.length === 0 && d.choice === undefined;
export function addNote(key: string, n: Omit<Note, "key">): void {
  const d = artifactDraft(key);
  setArtifactDraft(key, { ...d, notes: [...d.notes, { ...n, key: ++last }] });
}
export function clearArtifactDrafts(): void {
  drafts.clear();
  for (const l of listeners) l();
}

/** 還沒送出的留言與選擇有幾項：重新整理會失去 */
export const artifactDraftCount = (): number => [...drafts.values()].reduce((n, d) => n + d.notes.length + (d.choice === undefined ? 0 : 1), 0);

/** 送出按鈕寫的；沒有留言與選擇時為 null */
export function sendLabel(d: ArtifactDraft): string | null {
  const notes = d.notes.length > 0 ? `${d.notes.length} 則留言` : "";
  return d.choice === undefined ? (notes === "" ? null : `送出 ${notes}`) : `送出選擇${notes && `和 ${notes}`}`;
}

/** 送給 Agent 的訊息：選了哪一個、每一則的位置與內容，最後是輸入框的文字 */
export function draftText(a: Pick<ArtifactView, "title" | "chat" | "chat_title" | "versions">, chat: string, version: number, main: string, d: ArtifactDraft, typed: string): string {
  if (isEmpty(d)) return typed;
  const many = a.versions.length > 1;
  // 送給別段對話時 (主對話)，寫明是誰做的
  const name = `「${clean(a.title)}」${many ? ` 第 ${version} 版` : ""}${a.chat === chat ? "" : ` (Thread「${clean(a.chat_title)}」做的)`}`;
  const head = d.choice === undefined ? `${name} 的留言：` : `${name}：${d.choice === null ? AGAIN : `選「${clean(d.choice)}」`}`;
  const notes = d.notes.map((n, i) => {
    const where = [n.label, n.page === main ? "" : n.page, n.version === version ? "" : `第 ${n.version} 版`].filter((t) => t !== "");
    return `${i + 1}. ${where.join("，")}：${n.text}`;
  });
  return [head, ...notes, ...(typed.trim() === "" ? [] : ["", typed])].join("\n");
}

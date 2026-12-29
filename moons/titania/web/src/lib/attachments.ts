// 對話輸入框附加的檔案 (docs/web/chats.md「附加檔案」)：加入時就讀進瀏覽器的記憶體 (之後檔案被修改、搬走也能送)，按下送出才分段上傳，拿到 id 後附在訊息。
// 依對話 id 留在記憶體 (同 chatDrafts)：換頁再回來還在，登出時清除，重新載入後不在。

import { hostPath, type HostName } from "./hostScope";
import { useSyncExternalStore } from "react";
import { api } from "../api/client";
import type { ChatUploaded } from "../api/types";
import { base64 } from "./base64";
import { unsafeToUnderscore } from "./text";

export const MAX_FILES = 10;
export const MAX_FILE_BYTES = 20 * 1024 * 1024;
/** 一段 (同 proto 的 UPLOAD_PART) */
export const PART = 512 * 1024;
const MAX_NAME_BYTES = 200;
/** 有預覽的圖片 (同 core 認得的)；其他類型只顯示檔名 */
const IMAGES = new Set(["image/png", "image/jpeg", "image/webp", "image/gif"]);

export interface Attachment {
  key: number;
  file: File;
  /** 讀進來的內容；讀不到時 reject (FileReadError)，並從清單移除 */
  data: Promise<Blob>;
  name: string;
  /** 圖片的預覽 (data: 網址；CSP 只允許 data: 的圖片) */
  preview: string | null;
  /** 上傳完成的 id，與傳給哪個 Agent (換 Agent 時重傳) */
  sent: { id: string; agent: string } | null;
  /** 上傳中：0 到 1 */
  progress: number | null;
}

const NONE: readonly Attachment[] = [];
const lists = new Map<string, readonly Attachment[]>();
const listeners = new Set<() => void>();
let nextKey = 1;

function set(chat: string, list: readonly Attachment[]): void {
  if (list.length === 0) lists.delete(chat);
  else lists.set(chat, list);
  for (const l of listeners) l();
}

/** 讀預覽、上傳的期間可能已移到別處 ([`moveAttachments`])：依檔案的 key 找 */
function patch(key: number, change: Partial<Attachment>): void {
  for (const [chat, list] of lists) if (list.some((a) => a.key === key)) return set(chat, list.map((a) => (a.key === key ? { ...a, ...change } : a)));
}

export const attachments = (chat: string): readonly Attachment[] => lists.get(chat) ?? NONE;
export const hasAttachments = (): boolean => lists.size > 0;

export function clearAttachments(chat?: string): void {
  if (chat !== undefined) return set(chat, NONE);
  lists.clear();
  for (const ctl of sending.values()) ctl.abort();
  sending.clear();
  for (const l of listeners) l();
}

/** 正在送出的對話：離開再回來時仍在送，不能再按一次；移除檔案時中止上傳 */
const sending = new Map<string, AbortController>();

/** 開始送出；已經在送時為 null */
export function beginSend(chat: string): { signal: AbortSignal; end: () => void } | null {
  if (sending.has(chat)) return null;
  const ctl = new AbortController();
  sending.set(chat, ctl);
  for (const l of listeners) l();
  return {
    signal: ctl.signal,
    end: () => {
      if (sending.get(chat) === ctl) sending.delete(chat);
      for (const l of listeners) l();
    },
  };
}

/** 按下送出時跟著那則訊息走，取回時回到輸入框 (接在已有的前面) */
export function moveAttachments(from: string, to: string): void {
  const moved = attachments(from);
  if (moved.length === 0) return;
  set(from, NONE);
  set(to, [...moved, ...attachments(to)]);
}

export function removeAttachment(chat: string, key: number): void {
  sending.get(chat)?.abort();
  set(chat, attachments(chat).filter((a) => a.key !== key));
}

/** core 接受的檔名：NFC，路徑分隔與看不見的字元換成 `_`，太長時留住副檔名 */
export function fileName(raw: string): string {
  const name = unsafeToUnderscore(raw.normalize("NFC")).replace(/[/\\]/g, "_").trim();
  if (name === "" || name === "." || name === "..") return "file";
  const bytes = (s: string) => new TextEncoder().encode(s).length;
  if (bytes(name) <= MAX_NAME_BYTES) return name;
  const dot = name.lastIndexOf(".");
  const ext = dot > 0 && bytes(name.slice(dot)) <= 20 ? name.slice(dot) : "";
  const stem = [...name.slice(0, name.length - ext.length)];
  while (bytes(stem.join("")) + bytes(ext) > MAX_NAME_BYTES) stem.pop();
  return stem.join("").trimEnd() + ext;
}

/** 瀏覽器讀不到檔案，請求沒有送出；`message` 可以直接顯示 */
export class FileReadError extends Error {
  constructor(name: string, cause: unknown) {
    const kind = cause instanceof Error ? cause.name : "";
    const why = kind === "NotFoundError" ? "檔案已搬走、刪除，或是資料夾" : `檔案剛被修改、是資料夾，或瀏覽器沒有權限${kind === "" ? "" : ` (${kind})`}`;
    super(`讀不到 ${name}：${why}`);
    this.name = "FileReadError";
  }
}

async function read(file: File, name: string): Promise<Blob> {
  try {
    return new Blob([await file.arrayBuffer()], { type: file.type });
  } catch (e) {
    throw new FileReadError(name, e);
  }
}

const refused = (why: readonly string[]): string => `${why.join("；")}，沒有加入`;

/** 加入檔案；不收的說明原因 (其他的照常加入)。之後才發現讀不到的移除，以 `onUnread` 說明全部的原因 */
export function addAttachments(chat: string, files: readonly File[], onUnread: (why: string) => void = () => {}): string | null {
  const have = attachments(chat);
  const added: Attachment[] = [];
  const why: string[] = [];
  for (const file of files) {
    const name = fileName(file.name);
    if (have.length + added.length >= MAX_FILES) {
      why.push(`一次最多 ${MAX_FILES} 個檔案`);
      break;
    }
    if (file.size > MAX_FILE_BYTES) why.push(`${name} 超過 20 MB`);
    // 拖進來的資料夾也是 0
    else if (file.size === 0) why.push(`${name} 是空的檔案或資料夾`);
    else added.push({ key: nextKey++, file, data: read(file, name), name, preview: null, sent: null, progress: null });
  }
  if (added.length > 0) set(chat, [...have, ...added]);
  void settle(chat, added).then((unread) => unread.length > 0 && onUnread(refused([...why, ...unread])));
  return why.length > 0 ? refused(why) : null;
}

/** 等全部讀完：讀到的圖片做預覽，讀不到的移除並回傳原因 (使用者已移除的不說) */
async function settle(chat: string, added: readonly Attachment[]): Promise<string[]> {
  const unread: string[] = [];
  await Promise.all(
    added.map(async (a) => {
      try {
        const data = await a.data;
        if (IMAGES.has(a.file.type)) void readPreview(a.key, data);
      } catch (e) {
        const left = attachments(chat).filter((x) => x.key !== a.key);
        if (left.length === attachments(chat).length) return;
        set(chat, left);
        unread.push(e instanceof Error ? e.message : `讀不到 ${a.name}`);
      }
    }),
  );
  return unread;
}

async function readPreview(key: number, data: Blob): Promise<void> {
  const preview = await new Promise<string | null>((done) => {
    const r = new FileReader();
    r.onload = () => done(typeof r.result === "string" ? r.result : null);
    r.onerror = () => done(null);
    r.readAsDataURL(data);
  });
  patch(key, { preview });
}

/** 上傳還沒傳的，回傳全部的 id (依顯示的順序)；失敗時丟出，已傳完的下次不重傳 */
export async function uploadAll(chat: string, agent: string, signal: AbortSignal, host: HostName = null): Promise<string[]> {
  // 傳到哪一台的哪個 Agent：換了就重傳
  const to = host === null ? agent : `${host}/${agent}`;
  const ids: string[] = [];
  for (const a of attachments(chat)) {
    if (a.sent?.agent === to) {
      ids.push(a.sent.id);
      continue;
    }
    patch(a.key, { progress: 0 });
    try {
      const id = await upload(a, agent, host, signal, (progress) => patch(a.key, { progress }));
      patch(a.key, { sent: { id, agent: to } });
      ids.push(id);
    } finally {
      patch(a.key, { progress: null });
    }
  }
  return ids;
}

async function upload(a: Attachment, agent: string, host: HostName, signal: AbortSignal, onProgress: (p: number) => void): Promise<string> {
  const file = await a.data;
  let id: string | null = null;
  for (let offset = 0; offset < file.size; offset += PART) {
    const data = base64(new Uint8Array(await file.slice(offset, offset + PART).arrayBuffer()));
    const body = id === null ? { agent, name: a.name, bytes: file.size, offset, data } : { id, offset, data };
    const r: ChatUploaded = await api<ChatUploaded>(hostPath(host, "/api/chats/upload"), { method: "POST", body, signal });
    id = r.id;
    onProgress(Math.min(1, (offset + PART) / file.size));
  }
  return id!;
}

/** 送出失敗：core 說檔案已不在 (放太久) 時下次重傳；其他原因時用已上傳的 */
export function sendFailed(chat: string, error: unknown): void {
  if (error instanceof Error && error.message.includes("attach it again")) set(chat, attachments(chat).map((a) => ({ ...a, sent: null })));
}

const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => void listeners.delete(l);
};
export const isSending = (chat: string): boolean => sending.has(chat);
export const useSending = (chat: string): boolean => useSyncExternalStore(subscribe, () => isSending(chat));
export const useAttachments = (chat: string): readonly Attachment[] => useSyncExternalStore(subscribe, () => attachments(chat));

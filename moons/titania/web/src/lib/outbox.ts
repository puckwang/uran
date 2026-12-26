// 送出中的訊息：按下送出就先顯示，core 收下後由伺服器的內容取代；失敗時留著，可以重試或取回輸入框。
// 每則有自己的編號 (UUID)，重試時相同，core 只送一次。同一處的一次送一則，順序不變。
// 依對話 (其他主機的前面加上主機) 留在記憶體：換頁再回來還在，登出時清除 (lib/chatDrafts 的 clearChatDrafts)。

import { useSyncExternalStore } from "react";
import type { ChatEvent, QueuedView } from "../api/types";
import { clearAttachments, moveAttachments } from "./attachments";
import { splitFiles, splitReplies, type ReplyTo } from "./chat";
import { clean } from "./text";

export interface Outgoing {
  /** 這次送出的編號 (body 的 `request`) */
  id: string;
  text: string;
  /** `waiting`：排在前一則後面或上傳檔案，可以取回；`sending`：已交給伺服器；`sent`：core 收下了，等畫面讀到它 */
  state: "waiting" | "sending" | "sent" | "failed";
  error: string | null;
  /** 會排入 (Agent 還在做)：顯示在輸入框上方那一排，不在對話裡 */
  queue: boolean;
  /** 送出時畫面上最後一筆事件，與已經排入的：之後才出現的才可能是這一則 */
  after: number;
  known: readonly number[];
  /** 之前有幾則相同的文字已經送到：伺服器內容裡先出現的那幾則是它們的 */
  skip: number;
  /** 送出時的其他選擇，取回時一起還原 (例：新對話的 Agent) */
  note: string;
  /** 回覆的那一則 */
  reply?: ReplyTo;
  /** 看著哪一份 Artifact 寫的，與選了哪一個 */
  artifact?: { id: string; choice?: string };
  /** 重新整理中斷了送出：伺服器可能已收到，不放回草稿 */
  cut?: boolean;
}

/** 實際送出，畫面讀到伺服器的內容後才結束。`stage`：開始交給伺服器 (`sending`)、core 收下了 (`sent`) */
export type Deliver = (item: Outgoing, tools: { signal: AbortSignal; stage: (s: "sending" | "sent") => void }) => Promise<void>;

interface Job {
  deliver: Deliver;
  abort: AbortController;
}

const NONE: readonly Outgoing[] = [];
const boxes = new Map<string, readonly Outgoing[]>();
const jobs = new Map<string, Job>();
const active = new Set<string>();
/** 已按下「重新整理」，正在等瀏覽器離開：瀏覽器會中斷送出中的請求 */
let leaving = false;
export const outgoingOnLeave = (): void => void (leaving = true);
const listeners = new Set<() => void>();
const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => void listeners.delete(l);
};

/** 附加的檔案跟著這一則時的 key (lib/attachments) */
export const filesOf = (id: string): string => `out ${id}`;

export const outgoing = (box: string): readonly Outgoing[] => boxes.get(box) ?? NONE;
export const useOutgoing = (box: string): readonly Outgoing[] => useSyncExternalStore(subscribe, () => outgoing(box));
/** 還有沒送到的 (重新載入會失去) */
export const hasOutgoing = (): boolean => boxes.size > 0;
export const useHasOutgoing = (): boolean => useSyncExternalStore(subscribe, hasOutgoing);

function set(box: string, list: readonly Outgoing[]): void {
  if (list.length === 0) boxes.delete(box);
  else boxes.set(box, list);
  for (const l of listeners) l();
}
const patch = (box: string, id: string, change: Partial<Outgoing>) => set(box, outgoing(box).map((x) => (x.id === id ? { ...x, ...change } : x)));

function drop(box: string, ids: readonly string[]): void {
  for (const id of ids) jobs.delete(id);
  set(box, outgoing(box).filter((x) => !ids.includes(x.id)));
}

/** UUID v4 (crypto.randomUUID 只在 secure context 有) */
function newId(): string {
  const b = crypto.getRandomValues(new Uint8Array(16));
  b[6] = (b[6]! & 0x0f) | 0x40;
  b[8] = (b[8]! & 0x3f) | 0x80;
  return [...b].map((x, i) => (i === 4 || i === 6 || i === 8 || i === 10 ? "-" : "") + x.toString(16).padStart(2, "0")).join("");
}

/** 加入一則並開始送。`files`：輸入框的檔案 (key) 移到這一則 */
export function send(box: string, item: Pick<Outgoing, "text"> & Partial<Pick<Outgoing, "queue" | "after" | "known" | "note" | "reply" | "artifact">>, files: string | null, deliver: Deliver): void {
  const id = newId();
  if (files !== null) moveAttachments(files, filesOf(id));
  jobs.set(id, { deliver, abort: new AbortController() });
  set(box, [...outgoing(box), { queue: false, after: 0, known: [], skip: 0, note: "", ...item, id, state: "waiting", error: null }]);
  void work(box);
}

/** 同一處一次送一則；前一則失敗時，後面等著的一起停下來 (順序不變)，各自重試 */
async function work(box: string): Promise<void> {
  if (active.has(box)) return;
  active.add(box);
  try {
    for (let item = next(box); item !== undefined; item = next(box)) {
      const { id } = item;
      const job = jobs.get(id)!;
      try {
        await job.deliver(item, { signal: job.abort.signal, stage: (state) => patch(box, id, { state }) });
        // 送到了：前面內容相同而失敗的，之後出現的不是它
        const at = outgoing(box).findIndex((x) => x.id === id);
        set(box, outgoing(box).map((x, i) => (x.text !== item!.text || i === at ? x : i < at ? { ...x, after: Infinity } : { ...x, skip: x.skip + 1 })));
        clearAttachments(filesOf(id));
        drop(box, [id]);
      } catch (e) {
        if (job.abort.signal.aborted) continue;
        const why = e instanceof Error && e.message !== "" ? e.message : "請求失敗";
        set(box, outgoing(box).map((x) => (x.id === id ? { ...x, state: "failed", error: why, cut: leaving && (x.state === "sending" || x.state === "sent") } : x.state === "waiting" ? { ...x, state: "failed", error: "前一則沒有送出" } : x)));
      }
    }
  } finally {
    active.delete(box);
  }
}
const next = (box: string) => outgoing(box).find((x) => x.state === "waiting");

export function retry(box: string, id: string): void {
  patch(box, id, { state: "waiting", error: null, cut: false });
  void work(box);
}

/** 取回：從清單移除並回傳它，檔案移回 `files`。已交給伺服器的不能取回 */
export function takeBack(box: string, id: string, files: string): Outgoing | null {
  const item = outgoing(box).find((x) => x.id === id);
  if (item === undefined || item.state === "sending" || item.state === "sent") return null;
  jobs.get(id)?.abort.abort();
  moveAttachments(filesOf(id), files);
  drop(box, [id]);
  return item;
}

const said = (text: string): string => clean(splitFiles(splitReplies(text).text).text).trim();

/** `file://` 網址換成解碼後的路徑 (同 core 的 chat_files::to_container) */
const plainPaths = (text: string): string =>
  text.replace(/file:\/\/(?:localhost)?(\/[^\s"'`<>()、。，；「」]*)/g, (url, path: string) => {
    try {
      return decodeURIComponent(path);
    } catch {
      return url;
    }
  });

/**
 * 你打的 (`typed`) 是不是伺服器記下的 (`kept`)。core 把主機上 workspace 的路徑換成容器內的 `/workspace`，
 * 所以那幾處可以是別的路徑，其餘要相同
 */
export function sameSaid(typed: string, kept: string): boolean {
  if (typed === kept) return true;
  const [first = "", ...rest] = kept.split("/workspace");
  if (rest.length === 0) return false;
  const text = plainPaths(typed);
  if (!text.startsWith(first)) return false;
  let at = first.length;
  for (const [i, part] of rest.entries()) {
    if (!/[/~]/.test(text.charAt(at))) return false;
    const to = i === rest.length - 1 ? text.length - part.length : text.indexOf(part, at + 1);
    if (to <= at || !text.startsWith(part, to) || text.slice(at, to).includes("\n")) return false;
    at = to + part.length;
  }
  return true;
}

/**
 * 哪幾則已經在伺服器的內容裡 (連線中斷而以為失敗的也算)：送出後才出現、文字相同的使用者訊息或排入的訊息，一則對一則。
 * 先對送出中的，再對失敗的
 */
export function arrived(items: readonly Outgoing[], events: readonly Pick<ChatEvent, "kind" | "seq" | "text" | "from">[], queued: readonly Pick<QueuedView, "id" | "text" | "from">[]): Set<string> {
  const out = new Set<string>();
  if (items.length === 0) return out;
  const min = Math.min(...items.map((x) => x.after));
  const got = [
    ...events.filter((e) => e.kind === "user" && e.seq > min && (e.from ?? "") === "").map((e) => ({ seq: e.seq, queue: null as number | null, text: said(e.text ?? "") })),
    ...queued.filter((q) => (q.from ?? null) === null).map((q) => ({ seq: Infinity, queue: q.id as number | null, text: said(q.text) })),
  ];
  for (const x of [...items].sort((a, b) => Number(a.state === "failed") - Number(b.state === "failed"))) {
    const fits = got.filter((g) => sameSaid(clean(x.text).trim(), g.text) && (g.queue === null ? g.seq > x.after : x.after !== Infinity && !x.known.includes(g.queue)));
    const g = fits[x.skip];
    if (g === undefined) continue;
    got.splice(got.indexOf(g), 1);
    out.add(x.id);
  }
  return out;
}

/** 以為失敗的其實送到了：移除 (送出中的等它自己的回覆) */
export function settle(box: string, ids: ReadonlySet<string>): void {
  const gone = outgoing(box).filter((x) => ids.has(x.id) && x.state === "failed").map((x) => x.id);
  if (gone.length === 0) return;
  for (const id of gone) clearAttachments(filesOf(id));
  drop(box, gone);
}

/** 還沒交給伺服器的文字 (重新整理前併進草稿)：送出中的可能已經收到，不算 */
const unsent = (box: string) => outgoing(box).filter((x) => (x.state === "failed" && x.cut !== true) || x.state === "waiting");
/** 沒送出的訊息回覆的那一則 */
export const unsentReply = (box: string): ReplyTo | null => unsent(box).find((x) => x.reply)?.reply ?? null;
export const unsentText = (box: string): string => unsent(box).map((x) => x.text).filter((t) => t !== "").join("\n");
export const outgoingBoxes = (): string[] => [...boxes.keys()];

export function clearOutgoing(): void {
  for (const j of jobs.values()) j.abort.abort();
  jobs.clear();
  boxes.clear();
  for (const l of listeners) l();
}

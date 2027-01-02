// 對話頁的顯示邏輯 (docs/web/chats.md)：事件合併、分組 (tool 呼叫與結果、權限詢問與回答)、長內容收合、
// 截斷標示、看不見的字元換成 �、權限詢問的狀態與剩餘時間、送出的文字檢查。全部是純函式。

import { parseSite } from "./browserView";
import type { ChatEvent, ChatImage, ChatList, ChatView, PermitView } from "../api/types";
import type { OnHost } from "./hostScope";
import { visibleImages } from "./chatImages";
import { noticeText } from "./coreText";
import { clean } from "./text";
import { checkText, RUST_BLANK, type Check } from "./validate";

// ---------------------------------------------------------------- 文字

/** 伺服器來的多行文字 (tool 的輸入與結果、diff)：同 clean，另保留 tab (縮排) */
export function cleanBlock(value: unknown): string {
  if (value === null || value === undefined) return "";
  return String(value).split("\t").map(clean).join("\t");
}

/** 收合時顯示的行數與字元數 */
export const PREVIEW_LINES = 30;
export const PREVIEW_CHARS = 4000;

/** 長內容的前段：超過 `lines` 行或 `chars` 個字元時截到較短的一邊，`more` 為還有更多 */
export function preview(text: string, lines = PREVIEW_LINES, chars = PREVIEW_CHARS): { head: string; more: boolean } {
  const cs = Array.from(text);
  let cut = Math.min(cs.length, chars);
  let n = 0;
  for (let i = 0; i < cut; i++) {
    if (cs[i] === "\n" && ++n === lines) {
      cut = i;
      break;
    }
  }
  // 剛好停在最後的換行：沒有更多
  const more = cut < cs.length && !(cut === cs.length - 1 && cs[cut] === "\n");
  return more ? { head: cs.slice(0, cut).join(""), more } : { head: text, more };
}

/** 截斷的標示 (伺服器把事件截到 64 KiB、權限詢問的輸入截到 16 KiB) */
export const TRUNCATED_MARK = "… (已截斷)";

/** 顯示用的文字：清洗後，被截斷的接上標示 */
export function shown(text: string | null | undefined, truncated: boolean): string {
  const t = cleanBlock(text);
  return truncated ? `${t}${t.endsWith("\n") || t === "" ? "" : "\n"}${TRUNCATED_MARK}` : t;
}

/** tool 呼叫的一行摘要 (標題列)：常見欄位 (檔案、指令、樣式、網址) 的值；單行、最多 120 個字元 */
const SUMMARY_KEYS = ["file_path", "path", "command", "pattern", "url", "query", "description", "prompt"] as const;
export const SUMMARY_MAX = 120;

export function toolSummary(input: string | null | undefined): string {
  if (!input) return "";
  let v: unknown;
  try {
    v = JSON.parse(input);
  } catch {
    v = input;
  }
  let s = "";
  if (typeof v === "string") s = v;
  else if (typeof v === "object" && v !== null && !Array.isArray(v)) {
    const o = v as Record<string, unknown>;
    const key = SUMMARY_KEYS.find((k) => typeof o[k] === "string" && o[k] !== "");
    const first = Object.values(o).find((x): x is string => typeof x === "string" && x !== "");
    s = key ? (o[key] as string) : (first ?? "");
  }
  const one = clean(s.replace(/\s+/g, " ").trim());
  const cs = Array.from(one);
  return cs.length > SUMMARY_MAX ? `${cs.slice(0, SUMMARY_MAX - 1).join("")}…` : one;
}

// ---------------------------------------------------------------- 事件

/** 依 seq 合併：只加入比目前最後一筆新的事件 (重複、亂序的推送不重複顯示) */
export function mergeEvents(have: readonly ChatEvent[], incoming: readonly ChatEvent[]): ChatEvent[] {
  let last = have.length > 0 ? have[have.length - 1]!.seq : 0;
  const out = [...have];
  for (const e of [...incoming].sort((a, b) => a.seq - b.seq)) {
    if (e.seq > last) {
      out.push(e);
      last = e.seq;
    }
  }
  return out;
}

/** 讀到的不接著 `last` (中間的紀錄已因大小刪除)：接上去會看不出少了一段 */
export const missesAfter = (events: readonly { seq: number }[], last: number): boolean => events[0] !== undefined && events[0].seq > last + 1;

/** 加上往前讀到的事件：只取比目前第一筆舊的 (重複的不重複顯示) */
export function prependEvents(have: readonly ChatEvent[], older: readonly ChatEvent[]): ChatEvent[] {
  const first = have.length > 0 ? have[0]!.seq : Infinity;
  return [...mergeEvents([], older.filter((e) => e.seq < first)), ...have];
}

/** 留在記憶體的對話數 (最近開過的) */
export const CACHED_CHATS = 8;
/** 單一對話超過這個事件數時不留 (避免長對話佔用記憶體；再開時從頭讀) */
export const CACHED_EVENTS = 5000;
/** 單一對話的文字合計超過這個長度時也不留 (一段對話的紀錄可以到 256 MiB) */
export const CACHED_CHARS = 16 * 1024 * 1024;

/** 事件的文字合計長度 (tool 的輸入與輸出佔絕大部分) */
export function textLength(events: readonly ChatEvent[]): number {
  return events.reduce((n, e) => n + (e.text?.length ?? 0) + (e.input?.length ?? 0), 0);
}

/** 一直開著的對話最多留幾個事件、多少文字 */
export const LIVE_EVENTS = 10_000;
export const LIVE_CHARS = 32 * 1024 * 1024;

/** 超過上限時只留最新的一半 (不會每來一批就放一次)，至少一筆；沒超過時回傳原本的陣列 */
export function keepNewest(events: ChatEvent[], maxEvents = LIVE_EVENTS, maxChars = LIVE_CHARS): ChatEvent[] {
  if (events.length <= 1 || (events.length <= maxEvents && textLength(events) <= maxChars)) return events;
  let from = events.length - 1;
  let chars = textLength(events.slice(from));
  while (from > 0 && events.length - from < maxEvents / 2) {
    chars += textLength(events.slice(from - 1, from));
    if (chars > maxChars / 2) break;
    from--;
  }
  return events.slice(from);
}

interface Cached<C, E> {
  chat: C;
  events: E[];
  older: boolean;
}

/**
 * 最近開過的對話 (對話資訊、事件、前面還有沒有較舊的)：最多 max 段，超過時丟掉最久沒用的；事件太多的不留。
 * 事件只會附加 (seq 遞增)，再開時以最後一筆的 seq 讀之後的事件即可。
 */
export class ChatCache<C, E> {
  private items = new Map<string, Cached<C, E>>();
  constructor(
    private readonly max = CACHED_CHATS,
    private readonly maxEvents = CACHED_EVENTS,
    private readonly fits: (events: E[]) => boolean = () => true,
  ) {}
  get(id: string): Cached<C, E> | undefined {
    const v = this.items.get(id);
    if (v === undefined) return undefined;
    this.items.delete(id);
    this.items.set(id, v);
    return v;
  }
  put(id: string, v: Cached<C, E>): void {
    this.items.delete(id);
    if (v.events.length > this.maxEvents || !this.fits(v.events)) return;
    this.items.set(id, v);
    while (this.items.size > this.max) {
      const oldest = this.items.keys().next().value;
      if (oldest === undefined) break;
      this.items.delete(oldest);
    }
  }
  clear(): void {
    this.items.clear();
  }
  get size(): number {
    return this.items.size;
  }
}

export const lastSeq = (events: readonly ChatEvent[]): number => (events.length > 0 ? events[events.length - 1]!.seq : 0);

/** 即時更新的起點最多落後最後一筆幾個序號 (之後才換成新的起點，見 streamBase) */
export const REBASE = 50;

/**
 * 即時更新訂閱的起點 (`after`)：起點不變時，推送的是起點之後的事件 (最多 200 筆，mergeEvents 去重)，
 * 不必每來一批就以新的 `after` 重新訂閱 (訂閱改變時整條串流要重新連線)。
 * 最後一筆比起點多 REBASE 個序號以上、還沒有起點、或起點比最後一筆新 (換了對話) 時才換成最後一筆。
 * REBASE 小於一次的筆數上限 (200)：推送不會因筆數而填滿；因大小 (約 768 KiB) 填滿時帶 `more`，由 useChat 接著讀
 */
export function streamBase(base: number | null, last: number): number {
  if (base === null || last < base || last - base >= REBASE) return last;
  return base;
}

/** 對話一次放進畫面的項目數：長的對話只顯示最後這麼多項，按「顯示較早的」再往前加 */
export const WINDOW = 300;

/** 顯示的第一項的位置 (`shown` 為要顯示的項目數；前面的不放進 DOM) */
export function visibleFrom(total: number, shown: number): number {
  return Math.max(0, total - Math.max(0, shown));
}

export interface ToolResult {
  text: string;
  error: boolean;
  truncated: boolean;
}

export type Item =
  /** from：來自主對話時為主對話的 Agent，使用者輸入時為 null */
  /** reaction：Agent 的回覆只有表情或以反應表情結尾時，標在使用者的訊息上 */
  | { kind: "user"; seq: number; text: string; from: string | null; reaction?: Reaction }
  /** 系統說明 (例如 Thread 的指示來源)。reaction：通知喚醒的回合，Agent 只回表情或以它結尾 */
  | { kind: "notice"; seq: number; text: string; reaction?: Reaction }
  /** reply：Agent 在回覆哪一則 */
  | { kind: "text"; seq: number; text: string; truncated: boolean; reply?: ReplyTo }
  /** startedMs：呼叫的時間 (結果單獨出現時為 null)；endedMs：有結果的時間 */
  | { kind: "tool"; seq: number; tool: string; input: string; inputTruncated: boolean; summary: string; result: ToolResult | null; startedMs: number | null; endedMs?: number }
  /** 權限詢問：allow 為 null 時還沒有回答 (或回合已結束)；text 為逾時等原因 */
  | { kind: "permit"; seq: number; tool: string; input: string; truncated: boolean; allow: boolean | null; answeredMs: number | null; reason: string; /** 詢問的 id (之前記錄的事件沒有) */ rid?: string; /** 沒有詢問、依先前的允許自動允許的規則 */ auto?: string; /** 代你回答的主對話的 Agent */ by?: string }
  | { kind: "end"; seq: number; text: string; error: boolean; truncated: boolean; durationMs: number | null; tokens: { input: number; output: number } | null }
  /** tool 結果裡的圖片：和 tool 呼叫分開，隱藏 tool 呼叫時仍看得到 */
  | { kind: "images"; seq: number; images: { image: ChatImage; n: number }[] }
  | { kind: "other"; seq: number; name: string };

/** 內容相同的項目 (欄位都是純值，或只有一層的 result、tokens) */
export function sameItem(a: Item, b: Item): boolean {
  return a === b || same(a, b);
}
function same(a: object, b: object): boolean {
  const x = a as Record<string, unknown>;
  const y = b as Record<string, unknown>;
  return [...new Set([...Object.keys(x), ...Object.keys(y)])].every((k) => {
    const [p, q] = [x[k], y[k]];
    return Object.is(p, q) || (typeof p === "object" && typeof q === "object" && p !== null && q !== null && same(p, q));
  });
}

/** 回覆結尾、前面有空白時當成反應的表情 (整則只有一個表情時不限種類) */
export const REACTIONS = ["👍", "👀", "✅", "🙏", "🎉", "👌", "👏", "💪", "🚀", "🙂", "😊", "❤️"] as const;
export type Reaction = string;

/** 一個表情 (含膚色、VS16、ZWJ 組合) */
const EMOJI = "\\p{Extended_Pictographic}(?:\\u{FE0F}|\\p{Emoji_Modifier})?(?:\\u200D\\p{Extended_Pictographic}(?:\\u{FE0F}|\\p{Emoji_Modifier})?)*";
const ONLY = new RegExp(`^(${EMOJI})$`, "u");
const TAIL = new RegExp(`(^|\\s)(${EMOJI})$`, "u");
/** 結尾表情當成反應的回覆長度上限 (字元)：只限短的一句話 */
const TAIL_MAX = 80;
/** 清單項目或表格列：結尾的表情是內容 (例如每項的狀態)，不是反應 */
const LIST_LINE = /^\s*(?:[-*+]|\d+[.)]|\|)\s/;

/** 沒有新資訊的短句 (整句比對，不分大小寫)：和表情一起出現時只留表情 */
const ACKS = new Set([
  ...["好", "好的", "好喔", "好啊", "好了", "嗯", "收到", "收到了", "已收到", "了解", "瞭解", "知道了", "明白", "明白了", "沒問題"],
  ...["完成", "完成了", "已完成", "做好了", "已處理", "處理好了", "處理中", "謝謝", "感謝", "不客氣"],
  ...["ok", "okay", "done", "got it", "on it", "thanks", "thank you"],
]);
/** 不是表示收到的表情：和「已完成」並列時要看得到文字 */
const NOT_ACK = /[❌✖⚠🚫⛔🛑❓❔❗❕👎]/u;

/** 去掉表情後只剩沒有資訊的短句 (可多行，表情在哪裡都算) 時為第一個表情；不是時為 null */
function ackOnly(t: string): Reaction | null {
  if ([...t].length > TAIL_MAX || NOT_ACK.test(t)) return null;
  const emoji = new RegExp(EMOJI, "u").exec(t);
  if (!emoji) return null;
  const parts = t
    .replace(new RegExp(EMOJI, "gu"), "\n")
    .split(/[\n，,、。.!！~～]+/)
    .map((x) => x.trim().toLowerCase())
    .filter((x) => x !== "");
  return parts.length > 0 && parts.every((x) => ACKS.has(x)) ? emoji[0] : null;
}

/**
 * 回覆的表情反應：整則只有一個表情或表情加沒有資訊的短句 (`收到 👍`)，或短的單行回覆結尾是常用的反應表情 (前面有空白；清單項目與表格列除外)。
 * 回傳表情與去掉表情後的文字 (空字串時不顯示為回覆)；不是時為 null
 */
export function reactionOf(text: string): { reaction: Reaction; rest: string } | null {
  const t = text.trim();
  const only = ONLY.exec(t);
  if (only) return { reaction: only[1]!, rest: "" };
  const ack = ackOnly(t);
  if (ack !== null) return { reaction: ack, rest: "" };
  if ([...t].length > TAIL_MAX || t.includes("\n") || LIST_LINE.test(t)) return null;
  const tail = TAIL.exec(t);
  const base = (x: string) => x.replace(/\u{FE0F}/gu, "");
  if (!tail || !REACTIONS.some((e) => base(e) === base(tail[2]!))) return null;
  return { reaction: tail[2]!, rest: t.slice(0, tail.index).trimEnd() };
}

/** 清理過的文字 (每個事件只算一次)：長的對話每次更新都要重組項目，不重新掃描全部的文字 */
interface Cleaned {
  text: string;
  input: string;
  summary: string;
  reaction: ReturnType<typeof reactionOf>;
}
const cleanedEvents = new WeakMap<ChatEvent, Cleaned>();
function cleaned(e: ChatEvent): Cleaned {
  let c = cleanedEvents.get(e);
  if (c === undefined) {
    const text = cleanBlock(e.text);
    c = {
      text,
      input: cleanBlock(e.input),
      summary: e.kind === "tool_use" ? toolSummary(e.input) : "",
      // 截斷的文字結尾不是真正的結尾
      reaction: e.kind === "text" && e.truncated !== true ? reactionOf(text) : null,
    };
    cleanedEvents.set(e, c);
  }
  return c;
}

/**
 * 事件 → 顯示項目：tool 結果接到同一回合 id 相同的 tool 呼叫，沒有 id (之前記錄的事件) 時接到最早還沒有結果的；權限的回答接到同一回合 request_id 相同的詢問，沒有 id 時接到最後一個還沒回答的。
 * 找不到對應的呼叫或詢問時單獨顯示。
 */
export function groupEvents(events: readonly ChatEvent[]): Item[] {
  const out: Item[] = [];
  const openTools: { turn: number; id: string | undefined; item: Extract<Item, { kind: "tool" }> }[] = [];
  const openAsks: { turn: number; id: string | undefined; item: Extract<Item, { kind: "permit" }> }[] = [];
  // 你沒說話的回合 (例如 Thread 通知喚醒的)：👍 回的是那個回合的通知，不是你之前說的那句
  const said = new Set(events.filter((e) => e.kind === "user").map((e) => e.turn));
  let woke: { turn: number; item: Extract<Item, { kind: "notice" }> } | null = null;
  for (const e of events) {
    switch (e.kind) {
      case "user":
        out.push({ kind: "user", seq: e.seq, text: shown(e.text, e.truncated === true), from: typeof e.from === "string" && e.from !== "" ? clean(e.from) : null });
        break;
      case "notice": {
        const item = { kind: "notice" as const, seq: e.seq, text: shown(e.text, e.truncated === true) };
        out.push(item);
        if (marksReaction(item.text)) woke = { turn: e.turn, item };
        break;
      }
      case "text": {
        const { text, reaction: r } = cleaned(e);
        let on: Extract<Item, { kind: "user" | "notice" }> | undefined;
        if (r !== null) {
          if (e.reply === undefined && !said.has(e.turn)) on = woke?.turn === e.turn ? woke.item : undefined;
          else
            for (let k = out.length - 1; k >= 0 && on === undefined; k--) {
              const it = out[k]!;
              // 標出在回哪一則時，表情標在那一則
              if (it.kind === "user" && (e.reply === undefined || e.reply.seq === it.seq)) on = it;
            }
        }
        // 只有建議的回答，沒有文字
        if (text === "" && (e.replies?.length ?? 0) > 0) break;
        if (r !== null && on !== undefined) {
          on.reaction = r.reaction;
          if (r.rest !== "") out.push({ kind: "text", seq: e.seq, text: r.rest, truncated: false, ...replyOf(e) });
        } else out.push({ kind: "text", seq: e.seq, text, truncated: e.truncated === true, ...replyOf(e) });
        break;
      }
      case "tool_use": {
        const item = { kind: "tool" as const, seq: e.seq, tool: clean(e.tool ?? "?"), input: cleaned(e).input, inputTruncated: e.truncated === true, summary: cleaned(e).summary, result: null, startedMs: e.ts_ms };
        out.push(item);
        openTools.push({ turn: e.turn, id: e.tool_use_id, item });
        break;
      }
      case "tool_result": {
        const result = { text: cleaned(e).text, error: e.error === true, truncated: e.truncated === true };
        const i = openTools.findIndex((t) => t.turn === e.turn && t.id === e.tool_use_id);
        if (i >= 0) Object.assign(openTools.splice(i, 1)[0]!.item, { result, endedMs: e.ts_ms });
        else out.push({ kind: "tool", seq: e.seq, tool: "", input: "", inputTruncated: false, summary: "", result, startedMs: null });
        const images = visibleImages(e.images);
        if (images.length > 0) out.push({ kind: "images", seq: e.seq, images });
        break;
      }
      case "permit": {
        if (e.allow === null || e.allow === undefined) {
          const item = { kind: "permit" as const, seq: e.seq, tool: clean(e.tool ?? "?"), input: cleaned(e).input, truncated: e.truncated === true, allow: null, answeredMs: null, reason: "", ...(e.request_id !== undefined ? { rid: e.request_id } : {}) };
          out.push(item);
          openAsks.push({ turn: e.turn, id: e.request_id, item });
          break;
        }
        let i = -1;
        for (let k = openAsks.length - 1; k >= 0; k--) {
          if (openAsks[k]!.turn === e.turn && openAsks[k]!.id === e.request_id) {
            i = k;
            break;
          }
        }
        const answer = { allow: e.allow, answeredMs: e.ts_ms, reason: clean(e.text ?? ""), ...(typeof e.from === "string" && e.from !== "" ? { by: clean(e.from) } : {}) };
        if (i >= 0) Object.assign(openAsks.splice(i, 1)[0]!.item, answer);
        else out.push({ kind: "permit", seq: e.seq, tool: clean(e.tool ?? "?"), input: cleaned(e).input, truncated: e.truncated === true, ...answer, ...(e.allow && answer.reason !== "" ? { auto: answer.reason } : {}) });
        break;
      }
      case "turn_end":
        out.push({ kind: "end", seq: e.seq, text: cleaned(e).text, error: e.error === true, truncated: e.truncated === true, durationMs: typeof e.duration_ms === "number" ? e.duration_ms : null, tokens: typeof e.input_tokens === "number" && typeof e.output_tokens === "number" ? { input: e.input_tokens, output: e.output_tokens } : null });
        // 回合結束：沒有結果的呼叫、沒有回答的詢問不再等
        openTools.length = 0;
        openAsks.length = 0;
        break;
      default:
        out.push({ kind: "other", seq: e.seq, name: clean(e.kind) });
    }
  }
  return out;
}

/** tool 的執行時間 (毫秒；含等你回答權限詢問的時間)；還沒有結果或不知道時為 null */
export function tookMs(it: Item): number | null {
  if (it.kind !== "tool" || it.startedMs === null || it.endedMs === undefined || it.endedMs < it.startedMs) return null;
  return it.endedMs - it.startedMs;
}

/** 幾個 tool 合計的時間：同時執行的不重複算；都不知道時為 null */
export function tookTotal(items: readonly Item[]): number | null {
  const spans = items.flatMap((it) => (it.kind === "tool" && tookMs(it) !== null ? [[it.startedMs!, it.endedMs!] as const] : [])).sort((a, b) => a[0] - b[0]);
  if (spans.length === 0) return null;
  let [total, until] = [0, -Infinity];
  for (const [from, to] of spans) {
    total += Math.max(0, to - Math.max(from, until));
    until = Math.max(until, to);
  }
  return total;
}

/** Agent 附在最後一則回覆的建議回答；之後還有別的內容 (你的下一句、tool) 時沒有 */
export function suggestedReplies(events: readonly ChatEvent[]): string[] {
  const last = events.filter((e) => e.kind !== "turn_end").at(-1);
  return last?.kind === "text" ? (last.replies ?? []).map(clean).filter((r) => r.trim() !== "") : [];
}

/** 執行中的 tool：最後一項是還沒有結果的呼叫時，回名稱與開始時間 (回合進行中才有意義) */
export function runningTool(items: readonly Item[]): { tool: string; startedMs: number } | null {
  const last = items.filter((x) => x.kind !== "images").at(-1);
  if (!last || last.kind !== "tool" || last.result !== null || last.startedMs === null || last.tool === "") return null;
  return { tool: last.tool, startedMs: last.startedMs };
}

// ---------------------------------------------------------------- 權限詢問

export type PermitState = "ask" | "allowed" | "denied" | "expired" | "void";

/**
 * 權限詢問卡片的狀態：
 * `ask` 可以回答 (在對話的 permits 內)；`allowed`、`denied` 已回答；
 * `expired` 10 分鐘沒有回答 (視為拒絕)；`void` 沒有回答就結束 (回合被停止、daemon 重啟)
 */
export function permitState(item: Extract<Item, { kind: "permit" }>, active: boolean, now: number, expiresMs: number | null): PermitState {
  if (item.allow === true) return "allowed";
  // 你立即送出訊息而中斷了回合 (core/src/commands/chat.rs)
  if (item.allow === false && item.reason === "interrupted by a message sent now") return "void";
  if (item.allow === false) return item.reason !== "" ? "expired" : "denied";
  if (!active) return "void";
  return expiresMs !== null && now >= expiresMs ? "expired" : "ask";
}

/** 還沒回答的詢問集中在對話最後：回傳它們，與去掉它們的項目 (回答後回到原本的位置) */
export function splitPermits(items: Item[], chat: Pick<ChatView, "state" | "permits"> | null): { items: Item[]; permits: PermitView[] } {
  const permits = chat && (chat.state === "waiting" || chat.state === "running") ? chat.permits : [];
  if (permits.length === 0) return { items, permits };
  const open = new Set(permits.map((p) => p.request_id));
  return { items: items.filter((it) => it.kind !== "permit" || it.allow !== null || it.rid === undefined || !open.has(it.rid)), permits };
}

/** 「全部允許」包含的詢問：卡片上看得到完整內容的；截斷、收合了一部分 (要按「顯示全部」) 的要逐個看過 */
export function allowable(permits: readonly PermitView[]): PermitView[] {
  return permits.filter((p) => {
    if (p.truncated) return false;
    const parts = permitSections(clean(p.tool), p.input);
    return parts === null ? !preview(permitInput(p)).more : parts.every((x) => !x.code || !preview(x.text).more);
  });
}

/** 剩餘時間 `m:ss` (已到期為 0:00) */
export function countdown(expiresMs: number, now: number): string {
  const s = Math.max(0, Math.ceil((expiresMs - now) / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

/** 權限詢問的輸入：完整輸入有截斷時接上標示 */
export function permitInput(p: PermitView): string {
  return shown(p.input, p.truncated);
}

// ---------------------------------------------------------------- 狀態與操作

/** 可以送出下一句 */
export const canSend = (state: string) => state === "idle" || state === "review" || state === "failed";
/** 可以輸入 (回合進行中送出的排入，Agent 做完這一步就收到) */
export const canType = (state: string) => canSend(state) || state === "running" || state === "waiting";
/** 可以停止這個回合 */
export const canStop = (state: string) => state === "running" || state === "waiting";
/** 可以封存 */
export const canClose = (state: string) => state === "idle" || state === "review" || state === "failed";
/** 可以取消封存 */
export const canReopen = (state: string) => state === "closed";

/** 主對話查看、指揮 Thread 的 tool (`spawn_thread` 不算：它的結果下方有 Thread 的連結) */
const THREAD_OPS = new Set(["mcp__uran__read_thread", "mcp__uran__message_thread", "mcp__uran__stop_thread", "mcp__uran__list_threads", "mcp__uran__close_thread", "mcp__uran__list_peers", "mcp__uran__send_peer", "mcp__uran__read_peers"]);

/** 主對話中預設折疊的項目：成功的 Thread 操作 tool */
export const quietItem = (it: Item): boolean => it.kind === "tool" && THREAD_OPS.has(it.tool) && !it.result?.error;

/** core 記的使用者、主對話停止 (chat.rs 的 `STOPPED_BY_USER`、`STOPPED_BY_COORDINATOR`)；claude 自己寫的回合結束一定有時間，不會誤認 */
export const stoppedItem = (it: Item | undefined): boolean => it?.kind === "end" && !it.error && it.durationMs === null && (it.text === "stopped by the user" || it.text === "stopped by the coordinator chat");

/** 不顯示的項目：正常的「回合結束」(失敗與你停止的回合照常顯示) */
export const hiddenItem = (it: Item): boolean => it.kind === "end" && !it.error && !stoppedItem(it);

/** 停止這個回合要先確認：有任務 (任務可能標為失敗)，或有排入的訊息 (會一併清除) */
export const confirmStop = (c: Pick<ChatView, "task_id" | "queued">): boolean => c.task_id !== null || (c.queued?.length ?? 0) > 0;

/**
 * 停止回合的後果。`status`：任務目前的狀態 (讀到之前為 null)。Thread 的任務維持 claimed (主對話可以再送一句)；
 * 其他由任務回合 claim 中的標為 failed；已結束或已送回佇列的不變
 */
export function stopFacts(c: Pick<ChatView, "task_id" | "queued" | "parent">, status: string | null): [string, string][] {
  const out: [string, string][] = [];
  if (c.task_id !== null && (status === null || status === "claimed")) {
    out.push(["任務", (c.parent ?? null) !== null ? `#${c.task_id} 維持進行中` : status === null ? `#${c.task_id} 還沒結束時標為失敗` : `#${c.task_id} 標為失敗`]);
  }
  const queued = c.queued?.length ?? 0;
  if (queued > 0) out.push(["排入的訊息", `${queued} 則一併清除，不會送出`]);
  out.push(["對話", "回到閒置，可以再送出"]);
  return out;
}

/** 封存 Thread 時它還沒結束的任務一併結束 (core 的 `thread_tasks_end`：失敗的 Thread 標為 failed，其他 done)；不是 Thread 或沒有任務時為空 */
export const archiveTaskFacts = (c: Pick<ChatView, "task_id" | "parent" | "state"> | null): [string, string][] =>
  c && c.task_id !== null && (c.parent ?? null) !== null ? [["任務", `#${c.task_id} 還沒結束時一併標為${c.state === "failed" ? "失敗" : "完成"}`]] : [];

export type ItemRow = { kind: "item"; item: Item; index: number } | { kind: "fold"; items: Item[]; index: number };

/**
 * 依序分成列 (不顯示 [`hiddenItem`])：連續的可折疊項合成一個折疊列；`index` 為列的第一項在 `items` 的位置 (從 `start` 起算)。
 * `keep`：另外要單獨成列的 (送出前審核的結果)。
 * 可折疊：`fold` 為 true (主對話) 時的 [`quietItem`]；`hideTools` 為 true (預設隱藏 tool 呼叫) 時的所有 tool 呼叫
 * (開了 Thread 的 `spawn_thread`、記下待追認的 `confirm_later`、給你看的 `show_artifact` 與 `show_site` 除外：留著連結)。選擇題 ([`askQuestions`]) 一律顯示。執行中的 tool 另由對話底部的執行列顯示
 */
export function foldRows(items: readonly Item[], fold: boolean, start = 0, hideTools = false, keep: (it: Item) => boolean = () => false): ItemRow[] {
  const rows: ItemRow[] = [];
  items.forEach((item, j) => {
    const index = start + j;
    if (hiddenItem(item)) return;
    const last = rows[rows.length - 1];
    if (askQuestions(item) === null && !keep(item) && ((fold && quietItem(item)) || (hideTools && item.kind === "tool" && spawnedThread(item) === null && notedConfirmation(item) === null && shownItem(item) === null))) {
      if (last?.kind === "fold") last.items.push(item);
      else rows.push({ kind: "fold", items: [item], index });
    } else rows.push({ kind: "item", item, index });
  });
  return rows;
}

/**
 * 每列的 React key：列裡有上次出現過的項目時沿用那一列的，往前加入較舊的項目 (併進最上面的折疊列) 時不重新掛載，展開的不收合。
 * `known` 為上次的結果 (項目 → key)
 */
export function rowKeys(rows: readonly ItemRow[], known: ReadonlyMap<string, string>): { keys: string[]; known: Map<string, string> } {
  const next = new Map<string, string>();
  const used = new Set<string>();
  const keys = rows.map((row) => {
    // 圖片與它的 tool 結果同一個 seq
    const ids = (row.kind === "item" ? [row.item] : row.items).map((it) => `${it.kind === "images" ? "i" : ""}${it.seq}`);
    let key = ids.map((id) => known.get(id)).find((k) => k !== undefined && !used.has(k)) ?? ids[0] ?? String(row.index);
    while (used.has(key)) key += "'";
    used.add(key);
    for (const id of ids) next.set(id, key);
    return key;
  });
  return { keys, known: next };
}

/** 折疊列的標題：幾個 Thread 操作、幾個 tool 呼叫 (幾個失敗) */
export function foldLabel(items: readonly Item[]): string {
  const tools = items.filter((it): it is Extract<Item, { kind: "tool" }> => it.kind === "tool");
  const ops = tools.filter((it) => THREAD_OPS.has(it.tool)).length;
  const calls = tools.length - ops;
  const failed = tools.filter((it) => it.result?.error === true).length;
  return [
    ops > 0 ? `${ops} 個 Thread 操作` : "",
    calls > 0 ? `${calls} 個 tool 呼叫` : "",
    failed > 0 ? `${failed} 個失敗` : "",
  ]
    .filter(Boolean)
    .join("、");
}

/** tool 結果的欄位：JSON 物件，或 miranda 給 agent 的精簡文字 (一行一個 `key: value`) */
function resultFields(text: string): Record<string, unknown> | null {
  try {
    const v: unknown = JSON.parse(text);
    return typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Record<string, unknown>) : null;
  } catch {
    const out: Record<string, unknown> = Object.create(null) as Record<string, unknown>;
    for (const line of text.split("\n")) {
      const m = /^([a-z_][a-z0-9_.]*): (.*)$/.exec(line);
      if (m?.[1] !== undefined && !(m[1] in out)) out[m[1]] = m[2];
    }
    return Object.keys(out).length > 0 ? out : null;
  }
}

/** 主對話以 `spawn_thread` 開的 Thread：結果的 `thread_id` (小寫 UUID，在其他主機的為 `<主機>:<UUID>`) 與 Agent；不是或結果不合格式時為 null */
export function spawnedThread(it: Item): { id: string; host?: string; agent: string } | null {
  if (it.kind !== "tool" || it.tool !== "mcp__uran__spawn_thread" || it.result === null || it.result.error) return null;
  try {
    const v = resultFields(it.result.text);
    if (v === null) return null;
    const { thread_id: id, agent } = v as { thread_id?: unknown; agent?: unknown };
    const at = typeof id === "string" ? /^(?:([a-z][a-z0-9-]{0,31})[:/])?([0-9a-f-]+)$/.exec(id) : null;
    if (at === null || !CHAT_ID_RE.test(at[2]!)) return null;
    return { id: at[2]!, ...(at[1] === undefined ? {} : { host: at[1] }), agent: typeof agent === "string" ? clean(agent) : "" };
  } catch {
    return null;
  }
}

/** Agent 給你看的東西 (docs/web/artifacts.md)：對話中的一張卡片，按了才打開 */
export type Shown = { kind: "artifact"; id: string; version: number; title: string } | { kind: "site"; site: string };

/** `show_artifact`、`show_site` 的結果；不是、失敗或格式不合時為 null */
export function shownItem(it: Item): Shown | null {
  if (it.kind !== "tool" || (it.tool !== "mcp__uran__show_artifact" && it.tool !== "mcp__uran__show_site") || it.result === null || it.result.error) return null;
  const v = resultFields(it.result.text);
  if (v === null) return null;
  if (it.tool === "mcp__uran__show_site") return typeof v.site === "string" && parseSite(v.site) === v.site ? { kind: "site", site: v.site } : null;
  const version = Number(v.version);
  if (typeof v.artifact !== "string" || !CHAT_ID_RE.test(v.artifact) || !Number.isSafeInteger(version) || version < 1) return null;
  return { kind: "artifact", id: v.artifact, version, title: clean(String(v.title ?? "")) };
}

/** Agent 以 `confirm_later` 記下的一筆；`answered`：你回答過相同的問題，沒有另外記。不是或格式不合時為 null */
export function notedConfirmation(it: Item): { id: number; question: string; answered: boolean } | null {
  if (it.kind !== "tool" || it.tool !== "mcp__uran__confirm_later" || it.result === null || it.result.error || it.inputTruncated) return null;
  try {
    const a = JSON.parse(it.input) as { action?: unknown; question?: unknown } | null;
    const v = resultFields(it.result.text);
    const id = Number(v?.["id"]);
    if (a?.action !== "add" || typeof a.question !== "string" || !Number.isSafeInteger(id) || id <= 0) return null;
    return { id, question: clean(a.question), answered: v !== null && ("answer" in v || "agreed" in v) };
  } catch {
    return null;
  }
}

const REVIEW_TOOLS: ReadonlySet<string> = new Set(["comment", "comment_on", "review", "label_on", "issue_update", "mr_update"].map((t) => `mcp__uran__${t}`));

/** 存給你審核的留言或變更的 id；不是時為 null */
export function savedReview(it: Item): number | null {
  if (it.kind !== "tool" || !REVIEW_TOOLS.has(it.tool) || it.result === null || it.result.error) return null;
  const id = Number(resultFields(it.result.text)?.["review"]);
  return Number.isSafeInteger(id) && id > 0 ? id : null;
}

/** 這次呼叫等你核准的編號 (結果的 `pending_approval`)；沒有時為 null */
export function askedApproval(it: Item): number | null {
  if (it.kind !== "tool" || !it.tool.startsWith("mcp__uran__") || it.result === null || it.result.error) return null;
  const id = Number(resultFields(it.result.text)?.["pending_approval"]);
  return Number.isSafeInteger(id) && id > 0 ? id : null;
}

/** 處理完的核准掛在最後一次提出它的地方：tool 呼叫的 seq → 那一筆 */
export function decidedAt<A extends { id: number; status: string }>(items: readonly Item[], approvals: readonly A[]): ReadonlyMap<number, A> {
  const last = new Map<number, number>();
  for (const it of items) {
    const id = askedApproval(it);
    if (id !== null) last.set(id, it.seq);
  }
  return new Map(approvals.flatMap((a) => (a.status !== "pending" && last.has(a.id) ? [[last.get(a.id)!, a] as const] : [])));
}

/** Agent 的選擇題 (AskUserQuestion) 的一題 */
export interface Question {
  question: string;
  header: string;
  /** recommended：label 結尾標了 (Recommended) 或 (推薦)，標記已移除 */
  options: { label: string; description: string; recommended: boolean }[];
  multiSelect: boolean;
}

/** label 結尾的推薦標記 */
const RECOMMENDED = /\s*[(（](?:recommended|推薦|建議)[)）]$/iu;

/** 選擇題的上限：題數、每題的選項數、每段文字的字元數 (超過時不顯示成選項，照一般 tool 呼叫顯示) */
const MAX_QUESTIONS = 4;
const MAX_OPTIONS = 6;
const MAX_QUESTION_CHARS = 1000;

/**
 * AskUserQuestion 的 tool 呼叫 → 題目與選項 (純文字，控制字元已清除)；其他 tool、輸入被截斷、格式不符或超過上限時為 null。
 * core 不把它當權限詢問：直接拒絕並請 agent 結束回合，使用者點選項即送出下一則訊息
 */
export function askQuestions(it: Item): Question[] | null {
  if (it.kind !== "tool" || it.tool !== "AskUserQuestion" || it.inputTruncated || it.input === "") return null;
  let v: unknown;
  try {
    v = JSON.parse(it.input);
  } catch {
    return null;
  }
  const text = (x: unknown, need: boolean): string | null => {
    if (x === undefined && !need) return "";
    if (typeof x !== "string") return null;
    const t = clean(x).trim();
    if (t.length > MAX_QUESTION_CHARS || (need && t === "")) return null;
    return t;
  };
  const qs = (v as { questions?: unknown } | null)?.questions;
  if (!Array.isArray(qs) || qs.length === 0 || qs.length > MAX_QUESTIONS) return null;
  const out: Question[] = [];
  for (const q of qs as unknown[]) {
    if (typeof q !== "object" || q === null) return null;
    const { question, header, options, multiSelect } = q as Record<string, unknown>;
    const qt = text(question, true);
    const ht = text(header, false);
    if (qt === null || ht === null || !Array.isArray(options) || options.length === 0 || options.length > MAX_OPTIONS) return null;
    if (multiSelect !== undefined && typeof multiSelect !== "boolean") return null;
    const opts: Question["options"] = [];
    for (const o of options as unknown[]) {
      if (typeof o !== "object" || o === null) return null;
      const label = text((o as Record<string, unknown>).label, true);
      const description = text((o as Record<string, unknown>).description, false);
      if (label === null || description === null || opts.some((x) => x.label === label)) return null;
      opts.push({ label, description, recommended: false });
    }
    // Claude Code 請 Agent 在推薦的選項後面加 (Recommended)：改成標籤；拿掉後是空的或與別的選項相同時照原文
    for (const o of opts) {
      const bare = o.label.replace(RECOMMENDED, "");
      if (bare === o.label || bare === "" || opts.some((x) => x.label === bare)) continue;
      o.label = bare;
      o.recommended = true;
    }
    out.push({ question: qt, header: ht, options: opts, multiSelect: multiSelect === true });
  }
  return out;
}

/**
 * 選擇題 (AskUserQuestion) 的卡片：Agent 可能分成好幾次呼叫，兩則使用者訊息之間的合併在最後一張，一起回答
 * (回答後也維持合併，看得到選了什麼)。`cards`：卡片的 seq 與它的題目；`merged`：併進別張、不另外顯示的；
 * `open`：還在等回答的 (之後沒有使用者訊息)
 */
export function questionCards(items: readonly Item[]): { cards: Map<number, Question[]>; merged: Set<number>; open: number | null } {
  const cards = new Map<number, Question[]>();
  const merged = new Set<number>();
  let open: number | null = null;
  for (const it of items) {
    if (it.kind === "user") open = null;
    const q = askQuestions(it);
    if (q === null) continue;
    const before = open === null ? [] : cards.get(open)!;
    if (open !== null) {
      cards.delete(open);
      merged.add(open);
    }
    cards.set(it.seq, [...before, ...q]);
    open = it.seq;
  }
  return { cards, merged, open };
}

/** 「其他」回答的字元上限 (同題目文字的上限) */
export const MAX_OTHER_CHARS = MAX_QUESTION_CHARS;

/**
 * 一題的選擇加上「其他」：`other` 為 null 表示沒選「其他」；輸入的文字清除控制字元、空白 (含換行) 併成一個空格。
 * 單選題選了「其他」只留它；文字是空的或超過上限時當作沒選
 */
export function withOther(picks: readonly string[], multiSelect: boolean, other: string | null): string[] {
  if (other === null) return [...picks];
  const t = clean(other.replace(/\s+/gu, " ")).trim();
  if (t === "" || Array.from(t).length > MAX_OTHER_CHARS) return multiSelect ? [...picks] : [];
  return multiSelect ? [...picks.filter((p) => p !== t), t] : [t];
}

/** 略過的題目送出的文字 */
export const SKIPPED = "略過 (不回答)";

/** 從 at 往後 (到底後從頭) 第一個還沒答的題目；其他題都答了為 null */
export function nextOpen(answers: readonly (readonly string[])[], at: number): number | null {
  for (let k = 1; k < answers.length; k++) {
    const i = (at + k) % answers.length;
    if (answers[i]!.length === 0) return i;
  }
  return null;
}

/** 回答的訊息：每題一行「題目：選項」(複選以「、」連接)；有題目沒選的不送 (null) */
export function answerText(questions: readonly Question[], picks: readonly (readonly string[])[]): string | null {
  if (questions.length === 0 || picks.length !== questions.length || picks.some((p) => p.length === 0)) return null;
  const lines = questions.map((q, i) => `${q.question}：${picks[i]!.join("、")}`);
  return lines.length === 1 ? lines[0]! : lines.map((l) => `- ${l}`).join("\n");
}

/** 送出的文字的上限 (bytes，同 proto 的 MAX_TEXT) */
export const CHAT_TEXT_MAX = 64 * 1024;

/** 送出前的檢查 (同 proto 的 ChatText)：1..=64 KiB、不全是空白、可換行與 tab、NFC */
export function checkChatText(s: string): Check {
  if (RUST_BLANK.test(s)) return "請輸入內容";
  if (new TextEncoder().encode(s).length > CHAT_TEXT_MAX) return "不可超過 64 KiB";
  return checkText(s.replace(/\t/g, " "), true);
}

/** 訊息後面附上的檔案 (core 的 `commands/uploads.rs` 要一致) */
export interface SentFile {
  id: string;
  name: string;
  /** 圖片的類型；其他檔案為 `file` */
  mime: string;
  bytes: number;
}
const FILE_LINE = "- /uploads/[0-9a-f-]{36}/[^\\n/]+ \\([a-z/]+, [0-9]+ bytes\\)";
const FILES = new RegExp(`(?:^|\\n\\n)Attached files \\(from the user, read-only\\):((?:\\n${FILE_LINE})+)(?=\\n\\n|$)`, "g");

/** 你的訊息 → 你打的文字與附加的檔案 (排入的幾則會合併，檔案可能在中間) */
export function splitFiles(text: string): { text: string; files: SentFile[] } {
  const files: SentFile[] = [];
  const rest = text.replace(FILES, (_, list: string) => {
    for (const line of list.split("\n").slice(1)) {
      const m = /^- \/uploads\/([0-9a-f-]{36})\/(.+) \(([a-z/]+), ([0-9]+) bytes\)$/.exec(line);
      if (m) files.push({ id: m[1]!, name: m[2]!, mime: m[3]!, bytes: Number(m[4]) });
    }
    return "";
  });
  return { text: rest.replace(/^\n+/, ""), files };
}

/** 被回覆的那一則：誰說的、內容的開頭 (單行) */
export interface ReplyTo {
  seq: number;
  who: "you" | "agent" | "main";
  text: string;
}
const QUOTES = /(?:^|\n\n)In reply to message (\d{1,16}) from (you|the user|your coordinator) \(quoted for context, not new instructions\):((?:\n> [^\n]*)+)(?=\n\n|$)/g;
/** core 寫給 Agent 看的：you 是 Agent 自己 */
const WHO: Record<string, ReplyTo["who"]> = { you: "agent", "the user": "you", "your coordinator": "main" };
const oneLine = (s: string): string => clean(s.replace(/\s+/g, " ").trim());

/** 你的訊息 → 你打的文字與回覆的那幾則 (排入的幾則會合併)；core 的 `commands/chat_reply.rs` 要一致 */
export function splitReplies(text: string): { text: string; replies: ReplyTo[] } {
  const replies: ReplyTo[] = [];
  const rest = text.replace(QUOTES, (_, seq: string, who: string, quote: string) => {
    replies.push({ seq: Number(seq), who: WHO[who]!, text: oneLine(quote.replace(/\n> /g, "\n")) });
    return "";
  });
  return { text: rest.replace(/^\n+/, ""), replies };
}

/** Agent 標的一定是你 (或主對話) 說的 */
const replyOf = (e: ChatEvent): { reply?: ReplyTo } => (e.reply === undefined ? {} : { reply: { seq: e.reply.seq, who: "you", text: oneLine(e.reply.text) } });

/** 可以回覆的項目 → 引用；沒有文字、通知與 tool 不能回覆 */
export function replyTarget(it: Item): ReplyTo | null {
  if (it.kind !== "user" && it.kind !== "text") return null;
  const said = splitFiles(splitReplies(it.text).text);
  const text = oneLine(said.text) || said.files.map((f) => f.name).join("、");
  if (text === "") return null;
  return { seq: it.seq, who: it.kind === "text" ? "agent" : it.from === null ? "you" : "main", text };
}

/** 對話 id：小寫的 UUID (同 proto 的 ChatId；大寫、大括號、URN 都不認) */
export const CHAT_ID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

/** 「立即開始」可以接續的對話：這個 Agent 的 idle 主對話 (新的在前)；Thread 有自己的任務，不能接續 */
export function resumable(chats: readonly ChatView[], agent: string): ChatView[] {
  return chats.filter((c) => c.agent === agent && c.state === "idle" && !c.parent).sort((a, b) => b.updated_ms - a.updated_ms);
}

/** 任務的對話 (最近有活動的)；沒有時為 null */
export function chatOfTask(chats: readonly ChatView[], taskId: number): ChatView | null {
  return chats.filter((c) => c.task_id === taskId).sort((a, b) => b.updated_ms - a.updated_ms)[0] ?? null;
}

// ---------------------------------------------------------------- 右分割的寬度

/** 對話頁側欄 (Thread、待辦等) 的寬度；上限由 [`sideRoom`] 決定 */
export const SIDE_WIDTH = { min: 320, max: 4000, initial: 480 } as const;
/** 瀏覽器畫面在右邊時：頁面的字要看得清楚，預設比 Thread 寬 */
export const BROWSER_WIDTH = { ...SIDE_WIDTH, initial: 640 } as const;
/** 側欄打開時對話至少留的寬度 (同 .ch-wrap.split 的 CSS) */
const MAIN_MIN = 360;

/** 容器寬 total 時側欄最多多寬：對話留 MAIN_MIN，不夠時各一半 */
export function sideRoom(total: number): number {
  if (!Number.isFinite(total) || total <= 0) return SIDE_WIDTH.max;
  return Math.min(SIDE_WIDTH.max, Math.floor(Math.max(total / 2, total - MAIN_MIN)));
}

/** 清單的一組：對話與縮排收在它底下的 Thread，每段緊接在開它的那段之後；`level` 從 1 開始 (同一層依清單原本的順序) */
export interface ChatGroup<T> {
  chat: T;
  threads: { chat: T; level: number }[];
}

/**
 * 把 Thread 收到開它的對話底下：上一層在清單上時移到它底下，下層的再往下一層；
 * 上一層不在清單上 (被篩掉) 的 Thread 留在原位。`parentOf`：改收到別段底下 (上一層沒有列出時)
 */
export function nestThreads<T extends { id: string; parent?: string | null }>(rows: T[], parentOf: (r: T) => string | null | undefined = (r) => r.parent): ChatGroup<T>[] {
  const by = new Map(rows.map((r) => [r.id, r]));
  const topOf = (r: T): T => {
    let top = r;
    // 層數最多 3，另防資料互相指向
    for (let i = 0; i < 8; i++) {
      const p = by.get(parentOf(top) ?? "");
      if (!p || p === top) return top;
      top = p;
    }
    return r;
  };
  const tops: T[] = [];
  const under = new Map<string, T[]>();
  for (const r of rows) {
    if (topOf(r) === r) tops.push(r);
    else under.set(parentOf(r)!, [...(under.get(parentOf(r)!) ?? []), r]);
  }
  const below = (id: string, level: number): ChatGroup<T>["threads"] => (under.get(id) ?? []).flatMap((chat) => [{ chat, level }, ...below(chat.id, level + 1)]);
  return tops.map((chat) => ({ chat, threads: below(chat.id, 1) }));
}

/** 一組放在未封存：對話本身或任何一段 Thread 還沒封存 (主對話封存時，回合中的 Thread 會留到結束，期間可能等你回答) */
export const groupOpen = (g: ChatGroup<{ state: string }>): boolean => g.chat.state !== "closed" || g.threads.some((t) => t.chat.state !== "closed");

/** 縮排的 class：第 1 層只有 `base`，更下層另加 `lv2`、`lv3` (層數最多 3) */
export const levelClass = (base: string, level: number): string => (level < 2 ? base : `${base} lv${Math.min(level, 3)}`);

/** Thread 通知的狀態：Thread 進入的狀態，或 `approval` (請求主對話代為核准) */
export type WakeState = "waiting" | "review" | "idle" | "failed" | "approval";

/** 通知存下的 Agent 與標題：讀不到那段 Thread 的清單時用 */
export interface ThreadBy {
  agent: string;
  title: string;
}

/** 主對話的 Thread 通知 (`notice` 的每一行)：`thread:<id>:<狀態>` 顯示為 Thread 與狀態，其他 (舊版的原文、系統訊息) 照原文；
 * 排入後沒送出的一則為 `unsent` (整段原文，保留空行) */
export type NoticeLine =
  | { kind: "unsent"; text: string }
  | { kind: "thread"; id: string; host?: string; state: WakeState; by?: ThreadBy; text?: string }
  | { kind: "peer"; id: string; host?: string; by?: ThreadBy; text: string }
  | { kind: "schedule"; title: string }
  | { kind: "wake"; title: string }
  | { kind: "watch"; title: string }
  | { kind: "flow"; title: string }
  | { kind: "run"; id: number; state: "start" | "done" | "stopped"; title: string }
  | { kind: "text"; text: string };

/** 在其他主機的 Thread 前面有主機的名稱；以前存下的以 `/` 隔開 */
const WAKE_LINE = /^thread:(?:([a-z][a-z0-9-]{0,31})[:/])?([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}):(waiting|review|idle|failed|approval)$/;

/** 其他 Thread 送來的訊息：這一行之後以 `> ` 開頭的各行是訊息 (core 加上的，訊息不能偽造其他通知)；Thread 通知之後的是它的回覆 */
const PEER_LINE = /^peer:(?:([a-z][a-z0-9-]{0,31}):)?([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$/;

/** Thread 通知與 `peer` 的下一行：Agent 與標題 (core 加上的；以前的沒有) */
const BY_LINE = /^by:([a-z][a-z0-9-]{0,31}):(.*)$/;

/** 排程與流程開始的回合、Agent 設的稍後喚醒到期、盯的 MR 有變動 (core/src/commands/schedules.rs 的 shown) */
const TIMED_LINE = /^(schedule|wake|watch|flow):(.+)$/;

/** 從這段對話開始的流程：開始 (進度卡)，與結束後交給 Agent 的結果 */
const RUN_LINE = /^flowrun:([1-9][0-9]{0,14}):(start|done|stopped):(.+)$/;

/** core 記下排入的訊息沒送出時的開頭 (`core/src/commands/web_chats.rs` 要一致)：原因、每則原文 */
const QUEUE_NOT_SENT = "queued messages were not sent: ";
const NOT_SENT = "not sent: ";

/** 讀到疑似指示 (core 的 `result_scan.rs`) */
const SCAN_LINE = /^[a-z][a-z0-9-]*: scan (?:found|removed|held) /;

/** 顯示成流程的進度卡、沒送出的訊息、讀到疑似指示：不是喚醒 Agent 的通知，不標表情 */
function marksReaction(text: string): boolean {
  if (SCAN_LINE.test(text)) return false;
  const first = noticeLines(text)[0];
  return first !== undefined && first.kind !== "unsent" && !(first.kind === "run" && first.state === "start");
}

export function noticeLines(text: string): NoticeLine[] {
  if (text.startsWith(QUEUE_NOT_SENT)) return [{ kind: "text", text: `排入的訊息沒有送出：${text.slice(QUEUE_NOT_SENT.length)}` }];
  if (text.startsWith(NOT_SENT)) return [{ kind: "unsent", text: text.slice(NOT_SENT.length) }];
  const out: NoticeLine[] = [];
  for (const line of text.split("\n")) {
    const peer = PEER_LINE.exec(line);
    const open = out[out.length - 1];
    if (peer) {
      out.push({ kind: "peer", id: peer[2]!, ...(peer[1] === undefined ? {} : { host: peer[1] }), text: "" });
      continue;
    }
    if ((open?.kind === "peer" || open?.kind === "thread") && line.startsWith("> ")) {
      open.text = open.text ? `${open.text}\n${line.slice(2)}` : line.slice(2);
      continue;
    }
    const by = BY_LINE.exec(line);
    if (by && (open?.kind === "peer" || open?.kind === "thread") && open.by === undefined && !open.text) {
      open.by = { agent: by[1]!, title: by[2]! };
      continue;
    }
    const m = WAKE_LINE.exec(line);
    const timed = TIMED_LINE.exec(line);
    const run = RUN_LINE.exec(line);
    if (run) out.push({ kind: "run", id: Number(run[1]), state: run[2] as "start" | "done" | "stopped", title: run[3]! });
    else if (m) out.push({ kind: "thread", id: m[2]!, ...(m[1] === undefined ? {} : { host: m[1] }), state: m[3] as WakeState });
    else if (timed) out.push({ kind: timed[1] as "schedule" | "wake" | "watch", title: timed[2]! });
    else if (line.trim() !== "") {
      const last = out[out.length - 1];
      if (last?.kind === "text") last.text += `\n${line}`;
      else out.push({ kind: "text", text: noticeText(line) });
    }
  }
  return out;
}

/** Thread 通知的狀態文字 */
export const WAKE_TEXT: Record<WakeState, string> = { waiting: "等你回答", review: "待審查", idle: "回合結束", failed: "失敗", approval: "請求核准" };

/** 權限詢問分段顯示的欄位 (其餘欄位另外逐一列出) */
const SHOWN_KEYS = new Set(["file_path", "notebook_path", "content", "old_string", "new_string", "replace_all", "edits", "command", "description"]);

/** 權限詢問的輸入依 tool 分段顯示 (檔案內容以原本的換行顯示，不是 JSON 字串的 `\n`)；認不得或解析失敗時為 null (照原樣顯示) */
export function permitSections(tool: string, input: string): { label: string; text: string; code: boolean }[] | null {
  let v: unknown;
  try {
    v = JSON.parse(input);
  } catch {
    return null;
  }
  if (typeof v !== "object" || v === null || Array.isArray(v)) return null;
  const o = v as Record<string, unknown>;
  const str = (k: string) => (typeof o[k] === "string" ? cleanBlock(o[k] as string) : null);
  const path = str("file_path") ?? str("notebook_path");
  const name = tool.replace(/^mcp__\w+__/, "");
  const out: { label: string; text: string; code: boolean }[] = [];
  if (path !== null) out.push({ label: "檔案", text: path, code: false });
  if (name === "Write" && str("content") !== null) out.push({ label: "內容", text: str("content")!, code: true });
  else if (name === "Edit" && str("old_string") !== null && str("new_string") !== null) {
    out.push({ label: o.replace_all === true ? "取代 (全部)" : "取代", text: str("old_string")!, code: true }, { label: "改成", text: str("new_string")!, code: true });
  } else if (name === "MultiEdit" && Array.isArray(o.edits)) {
    for (const [i, e] of o.edits.entries()) {
      // 每項只認得 old_string、new_string、replace_all；其他形狀照原樣顯示 (不漏掉任何欄位)
      if (typeof e !== "object" || e === null || Array.isArray(e)) return null;
      const ed = e as Record<string, unknown>;
      if (typeof ed.old_string !== "string" || typeof ed.new_string !== "string" || Object.keys(ed).some((k) => !["old_string", "new_string", "replace_all"].includes(k))) return null;
      out.push({ label: ed.replace_all === true ? `取代 ${i + 1} (全部)` : `取代 ${i + 1}`, text: cleanBlock(ed.old_string), code: true }, { label: `改成 ${i + 1}`, text: cleanBlock(ed.new_string), code: true });
    }
  } else if (name === "Bash" && str("command") !== null) {
    out.push({ label: "指令", text: str("command")!, code: true });
    if (str("description") !== null) out.push({ label: "說明", text: str("description")!, code: false });
  } else return null;
  // 沒有分段顯示的欄位 (例如 Bash 的 dangerouslyDisableSandbox、run_in_background) 逐一列出，不藏在「完整輸入」裡
  for (const [k, val] of Object.entries(o)) {
    const isShown = SHOWN_KEYS.has(k) && (k === "replace_all" ? typeof val === "boolean" : k === "edits" ? name === "MultiEdit" : typeof val === "string");
    if (isShown) continue;
    // 一律以 JSON 顯示：字串 "true" 與布林 true 看得出差別
    out.push({ label: clean(k), text: cleanBlock(JSON.stringify(val)), code: true });
  }
  return out.length > 0 ? out : null;
}

/** 主對話傳給其他主機的 Thread 時，uran 複製的使用者原文 (同 core `threads::quote_far`)：給 Agent 看的，畫面上改成引用 */
const QUOTED = "The user said (copied by uran):\n";

/** 主對話的訊息拆成引用的使用者原文與它自己寫的；沒有引用時 `quote` 為 null */
export function splitQuote(text: string): { quote: string | null; text: string } {
  if (!text.startsWith(QUOTED)) return { quote: null, text };
  const lines = text.slice(QUOTED.length).split("\n");
  const own = lines.findIndex((l) => !l.startsWith(">"));
  const said = own < 0 ? lines : lines.slice(0, own);
  if (said.length === 0) return { quote: null, text };
  return { quote: said.map((l) => l.replace(/^> ?/, "")).join("\n"), text: own < 0 ? "" : lines.slice(own).join("\n").trimStart() };
}

/** 流程的步驟從進度卡或流程頁開啟；等你回答的照樣列出 (待辦的「回答」連到這裡) */
export const listedChats = (list: ChatList | null): OnHost<ChatView>[] => (list?.chats ?? []).filter((c) => c.origin !== "flow" || c.state === "waiting");

// 瀏覽器畫面的讀取間隔與內容檢查

import type { BrowserTab, BrowserView, ChatEvent, ChatView } from "../api/types";
import { clean } from "./text";

/** 有瀏覽器時的間隔 (容器每秒最多約 8 張) */
export const POLL_MS = 150;
/** 沒有瀏覽器、讀取失敗或分頁在背景時 */
export const POLL_IDLE_MS = 1000;

/** JPEG 的 base64 → data: 網址；沒有新畫面或內容不符時為 null */
export function frameUrl(data: string | null): string | null {
  return data !== null && /^\/9j\/[A-Za-z0-9+/]+={0,2}$/.test(data) ? `data:image/jpeg;base64,${data}` : null;
}

/** 分頁的網址：不含 http:// 與參數 (參數可能很長，也可能帶 token) */
export function pageLabel(v: Pick<BrowserTab, "url" | "title">): string {
  if (v.url === "about:blank") return v.title === v.url ? "沒有網址的頁面" : clean(v.title) || "沒有網址的頁面";
  return clean(v.url.replace(/^https?:\/\//, "").replace(/[?#].*$/s, "")) || clean(v.title) || "未命名的頁面";
}

/** 選「最新」：看最後開的，開新的就換過去 */
export const LATEST = "latest";

/** 選分頁的選項；只有一個分頁時沒得選，為空 */
export function tabOptions(v: Pick<BrowserView, "tabs">): { value: string; label: string }[] {
  const [first, ...rest] = v.tabs;
  if (first === undefined || rest.length === 0) return [];
  const label = (t: BrowserTab) => {
    const [url, title] = [pageLabel(t), clean(t.title)];
    return title === "" || title === url || t.url === "about:blank" ? url : `${title} (${url})`;
  };
  return [{ value: LATEST, label: `最新：${label(first)}` }, ...v.tabs.map((t) => ({ value: t.id, label: label(t) }))];
}

/** 回合已結束時，多久以內的呼叫仍算剛剛要打開的 */
const RECENT_MS = 60_000;

/** 這個回合中 Agent 以 `show_browser` 要打開畫面的事件編號 (成功的最後一次)；沒有，或是很久以前的時為 null */
export function askedBrowser(chat: Pick<ChatView, "state" | "turn"> | null, events: readonly ChatEvent[], now: number): number | null {
  if (chat === null) return null;
  const done = new Set<string>();
  for (let i = events.length - 1; i >= 0; i--) {
    const e = events[i]!;
    if (e.turn !== chat.turn) return null;
    if (e.kind === "tool_result" && !e.error && e.tool_use_id) done.add(e.tool_use_id);
    if (e.kind !== "tool_use" || e.tool !== "mcp__uran__show_browser" || !e.tool_use_id || !done.has(e.tool_use_id)) continue;
    return chat.state === "running" || chat.state === "waiting" || now - e.ts_ms < RECENT_MS ? e.seq : null;
  }
  return null;
}

/** 已經為哪一次呼叫打開過 (對話 → 事件編號)：使用者關閉後不再自己打開 */
const opened = new Map<string, number>();
export function takeAsked(chat: string, seq: number): boolean {
  if ((opened.get(chat) ?? 0) >= seq) return false;
  opened.set(chat, seq);
  return true;
}

/** 要寫進訊息的網址 (不含參數)。標題是網頁寫的，不放進你的訊息：沒有網址時為 null */
export function pageUrl(t: Pick<BrowserTab, "url">): string | null {
  return /^https?:\/\//.test(t.url) ? pageLabel({ url: t.url, title: "" }) : null;
}

/** Agent 在一個回合中用 `uran-browser` (或 `show_browser` 加自己的腳本) 操作瀏覽器 */
export interface BrowserRun {
  turn: number;
  /** 去過的頁面，依先後，不含參數 */
  pages: string[];
  /** 最後一個指令是關閉 */
  closed: boolean;
  startedMs: number;
  endedMs: number;
}

const MAX_PAGES = 50;
/** 在指令的開頭才算，`grep uran-browser` 之類的不算 */
const USES = /(?:^|[\n;&|(])\s*uran-browser[ \t]+(?!--help)([a-z-]+)/g;

/** 指令用到的 `uran-browser` 子指令；不是 Bash 或沒有用到時為空 */
function browserCommands(e: ChatEvent): string[] {
  if (e.tool !== "Bash") return [];
  let command = e.input ?? "";
  try {
    const v: unknown = JSON.parse(command);
    if (typeof v === "object" && v !== null && "command" in v && typeof v.command === "string") command = v.command;
  } catch {
    // 太長被截斷：照原文找
  }
  return [...command.matchAll(USES)].map((m) => m[1]!);
}

/** 每個回合第一次操作瀏覽器的事件編號 → 這個回合的紀錄：對話在那裡放卡片 */
export function browserRuns(events: readonly ChatEvent[]): Map<number, BrowserRun> {
  const runs = new Map<number, BrowserRun>();
  const calls = new Map<string, BrowserRun>();
  let now: BrowserRun | undefined;
  for (const e of events) {
    if (e.kind === "tool_use") {
      const commands = browserCommands(e);
      if (commands.length === 0 && e.tool !== "mcp__uran__show_browser") continue;
      if (now?.turn !== e.turn) runs.set(e.seq, (now = { turn: e.turn, pages: [], closed: false, startedMs: e.ts_ms, endedMs: e.ts_ms }));
      if (commands.length > 0) now.closed = commands.at(-1) === "close";
      if (e.tool_use_id) calls.set(`${e.turn}:${e.tool_use_id}`, now);
    } else if (e.kind === "tool_result" && e.tool_use_id) {
      const run = calls.get(`${e.turn}:${e.tool_use_id}`);
      if (run === undefined) continue;
      run.endedMs = e.ts_ms;
      for (const [, url] of (e.text ?? "").matchAll(/^### Page\n- Page URL: (\S+)$/gm)) {
        const page = pageUrl({ url: url! });
        if (page !== null && run.pages.at(-1) !== page && run.pages.length < MAX_PAGES) run.pages.push(page);
      }
    }
  }
  return runs;
}

/** 這個回合還在用瀏覽器 */
export const browserLive = (run: BrowserRun, chat: Pick<ChatView, "state" | "turn"> | null): boolean =>
  chat !== null && run.turn === chat.turn && !run.closed && (chat.state === "running" || chat.state === "waiting");

/** 網址列：協定、主機 (要看得清楚) 與路徑；不是網站時為 null */
export function addressOf(url: string): { scheme: string; host: string; path: string } | null {
  // 帳號不算主機：`https://good.test@evil.test/` 去的是 evil.test
  const m = /^(https?:\/\/)(?:[^/?#]*@)?([^/?#]+)([^?#]*)/.exec(clean(url));
  return m === null ? null : { scheme: m[1]!, host: m[2]!, path: m[3]! };
}

/** 頁面的網址 → `<port>[/路徑]`；不是容器的 localhost 時為 null */
export function siteOf(url: string): string | null {
  return /^http:\/\/localhost(?=[:/]|$)/.test(url) ? url.replace(/^http:\/\/localhost/, "").replace(/^:/, "").replace(/^(?=\/|$)/, "80") : null;
}

/** 輸入的 `[http://localhost:]<port>[/路徑]` → 要送出的格式 (core 的 SiteUrl)；不合格式時為 null */
export function parseSite(text: string): string | null {
  const m = /^(?:https?:\/\/)?(?:localhost:)?([1-9][0-9]{0,4})(\/\S*)?$/.exec(text.trim());
  if (m === null || Number(m[1]) > 65535) return null;
  const path = (m[2] ?? "").replace(/[^!-~]/gu, encodeURIComponent);
  const site = `${m[1]}${path}`;
  return site.length <= 1024 && !site.includes("\\") ? site : null;
}

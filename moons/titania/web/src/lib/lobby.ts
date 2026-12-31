// 對話大廳 (docs/web/lobby.md)：要給哪些 Agent、話題的排列與狀態。純函式。

import type { LobbyMessage, LobbySeat, LobbyTopic } from "../api/types";
import { chatLabel } from "./labels";
import type { Tone } from "../components/ui";
import { farName, splitFar, type HostName } from "./hostScope";
import { clean } from "./text";

/** 「所有 Agent」在文字中的寫法 (Agent 名稱只有小寫英數與 `-`，不會相同) */
export const ALL = "所有 Agent";
/** 回覆超過幾行先收合 */
export const FOLD_LINES = 10;
const FOLD_CHARS = 900;
/** 引用帶上的字數 */
export const QUOTE_MAX = 2000;
/** 最近幾個話題一律展開 */
export const RECENT = 5;

/** 那一台的「所有 Agent」；這台電腦的沒有主機 */
export const allOf = (host: HostName): string => (host === null ? ALL : farName(host, ALL));

/** 文字中寫到的 `names`：前面不接英數與 `@.-_/` (email、路徑)，後面不接名稱的字元。長的先比，`@vm:dev` 不會認成 `@vm` */
function found(text: string, names: readonly string[]): RegExpExecArray[] {
  if (names.length === 0) return [];
  const all = [...new Set(names)].sort((a, b) => b.length - a.length).join("|");
  return [...text.matchAll(new RegExp(`(?<![\\w@./-])@(${all})(?![\\w-])`, "gu"))];
}

/** 這些 Agent 的「所有 Agent」：這台電腦與各台 */
const everyone = (agents: readonly string[]): string[] => [...new Set(agents.map((a) => allOf(splitFar(a)[0])))];

/** 文字中有沒有寫到其中一個 */
export const mentions = (text: string, agents: readonly string[]): boolean => found(text, [...agents, ...everyone(agents)]).length > 0;

/**
 * 要給的 Agent：從選單選過、而且還留在文字裡的。貼上或自己打的 `@dev` 沒選過就不算；
 * 一個都沒有時為 `fallback` (話題中唯一的 Agent)
 */
export function recipients(text: string, picks: readonly string[], agents: readonly string[], fallback: string | null = null): string[] {
  const at = new Set(found(text, [...agents, ...everyone(agents)]).map((m) => m[1]!));
  const on = (name: string) => picks.includes(name) && at.has(name);
  const out = agents.filter((a) => on(a) || on(allOf(splitFar(a)[0])));
  return out.length === 0 && fallback !== null && agents.includes(fallback) ? [fallback] : out;
}

/** 選了哪一台的「所有 Agent」(要先確認) */
export const toEveryone = (text: string, picks: readonly string[], agents: readonly string[]): boolean => found(text, [...agents, ...everyone(agents)]).some((m) => picks.includes(m[1]!) && everyone(agents).includes(m[1]!));

/** 話題中只有一個 Agent 時，回覆沒有 @ 就是給它 */
export function onlyAgent(t: Pick<LobbyTopic, "seats">): string | null {
  const names = new Set(t.seats.map((s) => s.agent));
  return names.size === 1 ? [...names][0]! : null;
}

/** 游標前正在打的 `@…`，主機後的冒號可以是全形；不是在打時為 null */
export function typingMention(text: string, caret: number): { from: number; query: string } | null {
  const m = /(?<![\w@./-])@([\w-]*(?:[:：][\w-]*)?)$/u.exec(text.slice(0, caret));
  return m ? { from: m.index, query: m[1]!.toLowerCase().replace("：", ":") } : null;
}

/** 選了之後的文字與游標：游標一律在名稱後的空格之後，選單才會關閉、Enter 才會送出 */
export function insertMention(text: string, from: number, caret: number, name: string): { text: string; caret: number } {
  const rest = text.slice(caret);
  const head = `${text.slice(0, from)}@${name} `;
  return { text: head + (rest.startsWith(" ") ? rest.slice(1) : rest), caret: head.length };
}

export type SaidPart = string | { agent: string };

/** 使用者的訊息：@ 到的 Agent 切成標籤；沒寫在文字裡的 (只有一個 Agent 時省略) 不另外補 */
export function saidParts(text: string, to: readonly string[]): SaidPart[] {
  const names = to.filter((n) => /^(?:[a-z0-9-]+:)?[a-z0-9-]+$/.test(n));
  const out: SaidPart[] = [];
  let last = 0;
  for (const m of found(text, [ALL, ...names, ...everyone(names)])) {
    if (m.index > last) out.push(text.slice(last, m.index));
    out.push({ agent: m[1]! });
    last = m.index + m[0].length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

export const isLong = (text: string): boolean => text.length > FOLD_CHARS || text.trimEnd().split("\n").length > FOLD_LINES;

/** 引用：放進新話題的輸入框 (別的話題讀不到這則，所以帶上內容) */
export function quote(m: Pick<LobbyMessage, "agent" | "text">, draft: string): string {
  const chars = Array.from(clean(m.text).trim());
  const text = chars.length > QUOTE_MAX ? `${chars.slice(0, QUOTE_MAX).join("")}…` : chars.join("");
  const lines = `${m.agent ?? "我"}：${text}`.split("\n").map((l) => `> ${l}`.trimEnd());
  return `${lines.join("\n")}\n\n${draft}`;
}

/** 在等你：權限詢問、核准，或接力次數用完 */
export const topicWaits = (t: Pick<LobbyTopic, "seats" | "held">): boolean => (t.held ?? []).length > 0 || t.seats.some(seatWaits);
const seatWaits = (s: LobbySeat): boolean => (s.permits ?? []).length > 0 || s.approval === true;

/** 除了回覆之外，還要另外列出的 Agent (執行中、等你、失敗、排隊) */
export const seatShown = (s: LobbySeat): boolean => seatWaits(s) || (s.error ?? null) !== null || (s.resume_ms ?? null) !== null || s.state === "running" || s.state === "waiting" || s.state === "queued";
export const topicBusy = (t: Pick<LobbyTopic, "seats" | "held">): boolean => topicWaits(t) || t.seats.some(seatShown);

export function seatLabel(s: LobbySeat): { text: string; tone: Tone } {
  if (s.approval && s.state !== "waiting") return { text: "等你核准", tone: "warn" };
  if ((s.resume_ms ?? null) !== null) return { text: "等配額重置", tone: "off" };
  if (s.offline) return { text: "等主機連上", tone: "off" };
  if (s.state === "gone") return { text: "不能再接著說", tone: "off" };
  if (s.state === "queued") return { text: "排隊中", tone: "off" };
  return chatLabel(s.state);
}

/** 計畫的進度：`2/3 檢查斷線的處理`；沒有計畫時為空字串 */
export const seatPlan = (s: LobbySeat): string => (s.total === 0 ? "" : [`${s.done}/${s.total}`, clean(s.current ?? "")].filter(Boolean).join(" "));

/** 依你最後一次說話排，新的在下面：Agent 回覆時話題不換位置，正要按的按鈕不會移開 */
export function topicOrder<T extends LobbyTopic>(topics: readonly T[]): T[] {
  // 各台的編號互不相關：先比時間
  const said = (t: LobbyTopic) => t.messages.reduce((n, m) => ((m.agent ?? null) === null && m.id > n.id ? m : n), { id: 0, created_ms: 0 });
  return [...topics].sort((a, b) => said(a).created_ms - said(b).created_ms || said(a).id - said(b).id || a.id - b.id);
}

/** 話題的第一句 (收合時顯示) */
export const topicTitle = (t: LobbyTopic): string => clean(t.messages[0]?.text ?? "").replace(/\s+/g, " ").trim();
export const replies = (t: LobbyTopic): number => t.skipped + t.messages.filter((m) => (m.agent ?? null) !== null).length;

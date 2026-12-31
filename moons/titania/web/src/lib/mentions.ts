// 對話文字中提到的 Thread (docs/web/threads.md「對話頁」)：以已知的 Thread 比對標題與 id，不猜沒有把握的。純函式。

import type { ChatView } from "../api/types";
import { farName, HOST_RE, hostKey, type OnHost } from "./hostScope";
import { chatRoute, href as localLink, type Route } from "./router";
import { clean } from "./text";

export interface MentionTarget {
  title: string;
  href: string;
}

/** 可以被提到的 Thread：比對用的規則與每個 Thread 的連結 */
export interface Mentions {
  /** 沒有可比對的 Thread 時為 null */
  re: RegExp | null;
  /** null：看不出是哪一段 (標題重複) 或是這段對話自己。仍要比對，否則會認成標題包含在其中的另一段 */
  byTitle: ReadonlyMap<string, MentionTarget | null>;
  ids: readonly { id: string; target: MentionTarget }[];
}

export type MentionPart = string | { text: string; target: MentionTarget };

export const NO_MENTIONS: Mentions = { re: null, byTitle: new Map(), ids: [] };

/** 沒有加引號也認得的標題至少這麼寬 (全形字算 2、其他算 1)：短的標題 (「登入」「測試」) 容易和一般文字相同 */
const MIN_WIDTH = 10;
const PAIRS: Readonly<Record<string, string>> = { "「": "」", "『": "』", "“": "”", '"': '"' };
/** 完整的 id，或開頭 8 碼 (像 git 的短 SHA)；前後不接英數、`-`、`/` (網址、路徑、較長的 SHA)。`hosts`：可以寫在 id 前面的主機 */
const idRe = (hosts: readonly string[]) => `(?<![\\w/-])${hosts.length > 0 ? `(?:(?:${hosts.join("|")})[:/])?` : ""}[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}(?![\\w/-])|(?<![\\w/-])[0-9a-f]{8}(?![\\w/-])`;

const width = (s: string) => [...s].reduce((n, c) => n + (c.codePointAt(0)! >= 0x1100 ? 2 : 1), 0);
/** 夠明確，不必加引號：夠長，而且不是單一個英文字 (`refactoring`、`feature-x`) */
const distinct = (title: string) => width(title) >= MIN_WIDTH && !/^[\w.-]+$/.test(title);
const escape = (s: string) => s.replace(/[\\^$.*+?()[\]{}|/]/g, "\\$&");

/** main：在這段主對話的右分割開啟；null 時開成整頁。self：這段對話自己，不算提到 */
export function mentionsOf(threads: readonly OnHost<Pick<ChatView, "id" | "title">>[], main: string | null, self: string, href: (route: Route) => string = localLink): Mentions {
  const ids: { id: string; target: MentionTarget }[] = [];
  const byTitle = new Map<string, MentionTarget | null>();
  const hosts = new Set<string>();
  for (const t of threads) {
    const title = clean(t.title).trim();
    if (t.id === self) {
      if (title !== "") byTitle.set(title, null);
      continue;
    }
    const target = { title, href: href(main === null ? chatRoute(t) : { page: "chats", id: main, side: hostKey(t.host, t.id) }) };
    ids.push({ id: t.id.toLowerCase(), target });
    // 其他主機的也寫成 `<主機>:<id>` (以前為 `/`)
    if (t.host !== undefined) {
      if (HOST_RE.test(t.host)) hosts.add(t.host);
      ids.push({ id: farName(t.host, t.id).toLowerCase(), target }, { id: hostKey(t.host, t.id).toLowerCase(), target });
    }
    // 標題相同的看不出是哪一段：只認 id
    if (title !== "") byTitle.set(title, byTitle.has(title) ? null : target);
  }
  if (ids.length === 0) return NO_MENTIONS;
  // 長的在前：標題包含另一個標題時取完整的那個。頭尾是英數時，前後不能再接英數
  const titles = [...byTitle.keys()].sort((a, b) => b.length - a.length).map((t) => `${/^\w/.test(t) ? "(?<!\\w)" : ""}${escape(t)}${/\w$/.test(t) ? "(?!\\w)" : ""}`);
  return { re: new RegExp([...titles, idRe([...hosts].sort((a, b) => b.length - a.length))].join("|"), "gu"), byTitle, ids };
}

function byId(m: Mentions, text: string): MentionTarget | null {
  const hits = m.ids.filter((t) => t.id.startsWith(text));
  return hits.length === 1 ? hits[0]!.target : null;
}

/** 文字切成一般文字與提到的 Thread；依序接起來等於原文 */
export function splitMentions(text: string, m: Mentions): MentionPart[] {
  if (m.re === null) return [text];
  const out: MentionPart[] = [];
  let last = 0;
  for (const hit of text.matchAll(m.re)) {
    const s = hit[0];
    const end = hit.index + s.length;
    const titled = m.byTitle.get(s);
    const quoted = hit.index > 0 && PAIRS[text[hit.index - 1]!] === text[end] && end < text.length;
    const target = titled === undefined ? byId(m, s) : distinct(s) || quoted ? titled : null;
    if (target === null) continue;
    if (hit.index > last) out.push(text.slice(last, hit.index));
    out.push({ text: s, target });
    last = end;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

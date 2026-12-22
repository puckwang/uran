// 核准頁的「通知」：關閉的記在這個瀏覽器 (core 照樣保留最近的，稽核也查得到)。

import type { NoticeView } from "../api/types";
import { prefStore } from "./prefs";

/** 關閉的通知 (JSON 陣列)；編號與時間一起記：資料庫由備份還原後編號會重複 */
export const closedNotices = prefStore<string>("uran.notices.closed", (raw) => raw ?? "[]");

const keyOf = (n: Pick<NoticeView, "id" | "created">) => `${n.id}@${n.created}`;

function parse(raw: string): Set<string> {
  try {
    const v: unknown = JSON.parse(raw);
    return new Set(Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []);
  } catch {
    return new Set();
  }
}

/** 還沒關閉的；不能關的 (`canClose` 為 false) 一律列出 */
export function openNotices<T extends NoticeView>(list: readonly T[], closed: string, canClose: (n: T) => boolean): T[] {
  const set = parse(closed);
  return list.filter((n) => !canClose(n) || !set.has(keyOf(n)));
}

/** 再關閉 `rows`；只留 `list` 裡還有的 (core 只保留最近的，不會愈記愈多) */
export function closeNotices(closed: string, list: readonly NoticeView[], rows: readonly NoticeView[]): string {
  const set = parse(closed);
  for (const n of rows) set.add(keyOf(n));
  return JSON.stringify(list.map(keyOf).filter((k) => set.has(k)));
}

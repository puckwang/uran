// 待辦頁的「通知」：關閉的記在這個瀏覽器 (core 照樣保留最近的，稽核也查得到)。

import { hostKey, type OnHost } from "./hostScope";
import { useSyncExternalStore } from "react";
import type { NoticeView } from "../api/types";
import { prefStore } from "./prefs";

/** 關閉的通知 (JSON 陣列)；編號與時間一起記：資料庫由備份還原後編號會重複 */
export const closedNotices = prefStore<string>("uran.notices.closed", (raw) => raw ?? "[]");

/** 在待辦頁顯示過的 (同上)：收合後仍算看過 */
export const seenNotices = prefStore<string>("uran.notices.seen", (raw) => raw ?? "[]", true);

const onVisibility = (l: () => void) => {
  document.addEventListener("visibilitychange", l);
  return () => document.removeEventListener("visibilitychange", l);
};
/** 分頁在前景：背景的分頁也會收到新資料，但沒有人看到 */
export const usePageVisible = () => useSyncExternalStore(onVisibility, () => document.visibilityState === "visible");

const keyOf = (n: OnHost<Pick<NoticeView, "id" | "created">>) => `${hostKey(n.host, n.id)}@${n.created}`;

/** key 屬於哪一台 (這台電腦為空字串) */
const hostOfKey = (k: string) => (k.includes("/") ? k.slice(0, k.indexOf("/")) : "");

function parse(raw: string): Set<string> {
  try {
    const v: unknown = JSON.parse(raw);
    return new Set(Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []);
  } catch {
    return new Set();
  }
}

/** 記在 `raw` 裡 */
export function hasNotice(raw: string): (n: OnHost<Pick<NoticeView, "id" | "created">>) => boolean {
  const set = parse(raw);
  return (n) => set.has(keyOf(n));
}

/** 還沒關閉的；不能關的 (`canClose` 為 false) 一律列出 */
export function openNotices<T extends NoticeView>(list: readonly T[], closed: string, canClose: (n: T) => boolean): T[] {
  const set = parse(closed);
  return list.filter((n) => !canClose(n) || !set.has(keyOf(n)));
}

/** 記的上限：比清單長得多，舊的先去掉 */
const SEEN_MAX = 500;

/** 記下顯示過的 `rows`，都記過時原樣回傳。只加不減：各分頁的清單可能一時不同，不能互相刪掉 */
export function addSeen(raw: string, rows: readonly NoticeView[]): string {
  const set = parse(raw);
  const fresh = rows.map(keyOf).filter((k) => !set.has(k));
  return fresh.length === 0 ? raw : JSON.stringify([...set, ...fresh].slice(-SEEN_MAX));
}

/** 再關閉 `rows`；只留 `list` 裡還有的 (core 只保留最近的，不會愈記愈多) */
export function closeNotices(closed: string, list: readonly NoticeView[], rows: readonly NoticeView[]): string {
  const set = parse(closed);
  for (const n of rows) set.add(keyOf(n));
  const listed = new Set(list.map(keyOf));
  // 沒有列出的主機 (連不上、只看其中一台) 的先留著
  const hosts = new Set([...listed].map(hostOfKey));
  return JSON.stringify([...list.map(keyOf).filter((k) => set.has(k)), ...[...set].filter((k) => !listed.has(k) && !hosts.has(hostOfKey(k)) && hostOfKey(k) !== "")].slice(0, SEEN_MAX));
}

const NOTICES_SHOWN = 8;
const AGENT_NOTICES_SHOWN = 3;
/** Agent 自己就能觸發的種類：`notify_user`、`tune_self` 與 `edit_flow` */
const byAgent = (n: Pick<NoticeView, "kind">) => n.kind === "agent" || n.kind === "tuned" || n.kind === "flow_edit";

/** 收合時顯示的通知：Agent 能觸發的另計，不會把警告擠到「全部」裡 */
export const topNotices = <T extends Pick<NoticeView, "kind">>(list: readonly T[]): ReadonlySet<T> =>
  new Set([...list.filter((n) => !byAgent(n)).slice(0, NOTICES_SHOWN), ...list.filter(byAgent).slice(0, AGENT_NOTICES_SHOWN)]);

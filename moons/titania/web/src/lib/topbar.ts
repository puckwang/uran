// 頂列右側 (docs/web/screens.md#版面)：任務的狀態 (等待中、處理中、今天完成、今天失敗) 與待辦。
// 待辦在寬螢幕的對話頁開在右分割；狀態到任務頁的篩選 (任務頁只有未結束與全部：等待、處理中為未結束，完成、失敗為全部)

import type { Counts } from "./board";
import { href, SIDE_APPROVALS, TASK_QUERY, type Route } from "./router";

export type StateKey = Exclude<keyof Counts, "approvals">;

export interface TopState {
  key: StateKey;
  /** 頂列上的短名稱 */
  short: string;
  /** 完整名稱 (aria-label、選單) */
  label: string;
  /** 圓點的顏色 (`.bd-dot.<tone>`) */
  tone: "wait" | "run" | "ok" | "bad";
}

export const TOP_STATES: readonly TopState[] = [
  { key: "waiting", short: "等待", label: "等待中", tone: "wait" },
  { key: "running", short: "處理中", label: "處理中", tone: "run" },
  { key: "done", short: "完成", label: "今天完成", tone: "ok" },
  { key: "failed", short: "失敗", label: "今天失敗", tone: "bad" },
];

/** 在單一對話中 (寬螢幕) 待辦開在右分割：該對話的 id；其他頁為 null */
export function sideChat(route: Route, narrow: boolean): string | null {
  return route.page === "chats" && !narrow ? route.id : null;
}

/** 待辦的右分割開著 */
export function sideApprovalsOpen(route: Route, narrow: boolean): boolean {
  return sideChat(route, narrow) !== null && route.page === "chats" && route.side === SIDE_APPROVALS;
}

/** 待辦的目的地：在對話頁開右分割 (開著時再按一次關閉)，其他頁開待辦頁 */
export function inboxLink(route: Route, narrow: boolean): string {
  const chat = sideChat(route, narrow);
  if (chat === null) return href({ page: "approvals" });
  return sideApprovalsOpen(route, narrow) ? href({ page: "chats", id: chat }) : href({ page: "chats", id: chat, side: SIDE_APPROVALS });
}

/** 一個狀態的目的地：任務頁的篩選 */
export function stateLink(key: StateKey): string {
  return href({ page: "tasks", id: null, filter: { ...TASK_QUERY, status: key === "waiting" || key === "running" ? "open" : "all" } });
}

/** 一個狀態的 aria-label：`處理中 2`；完成、失敗為今天的 */
export const stateLabel = (s: TopState, n: number): string => `${s.label} ${n}`;

/** 窄螢幕合併的按鈕：處理中的數量 */
export function compactLabel(c: Counts): string {
  return `狀態：處理中 ${c.running}`;
}

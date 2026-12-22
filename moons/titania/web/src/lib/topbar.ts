// 頂列右側的狀態 (docs/web/screens.md#版面)：等待中、處理中、待核准、今天完成、今天失敗。
// 待核准開核准 (寬螢幕的對話頁開在右分割)；其他到任務頁的篩選 (任務頁只有未結束與全部：等待、處理中為未結束，完成、失敗為全部)

import type { Counts } from "./board";
import { href, SIDE_APPROVALS, type Route } from "./router";

export type StateKey = keyof Counts;

export interface TopState {
  key: StateKey;
  /** 頂列上的短名稱 */
  short: string;
  /** 完整名稱 (aria-label、選單) */
  label: string;
  /** 圓點的顏色 (`.bd-dot.<tone>`) */
  tone: "wait" | "run" | "ask" | "ok" | "bad";
}

export const TOP_STATES: readonly TopState[] = [
  { key: "waiting", short: "等待", label: "等待中", tone: "wait" },
  { key: "running", short: "處理中", label: "處理中", tone: "run" },
  { key: "approvals", short: "待核准", label: "待核准", tone: "ask" },
  { key: "done", short: "完成", label: "今天完成", tone: "ok" },
  { key: "failed", short: "失敗", label: "今天失敗", tone: "bad" },
];

/** 在單一對話中 (寬螢幕) 核准開在右分割：該對話的 id；其他頁為 null */
export function sideChat(route: Route, narrow: boolean): string | null {
  return route.page === "chats" && !narrow ? route.id : null;
}

/** 核准的右分割開著 */
export function sideApprovalsOpen(route: Route, narrow: boolean): boolean {
  return sideChat(route, narrow) !== null && route.page === "chats" && route.side === SIDE_APPROVALS;
}

/** 一個狀態的目的地：待核准在對話頁開右分割 (開著時再按一次關閉)，其他頁開核准頁；其他到任務頁的篩選 */
export function stateLink(key: StateKey, route: Route, narrow: boolean): string {
  if (key === "approvals") {
    const chat = sideChat(route, narrow);
    if (chat === null) return href({ page: "approvals" });
    return sideApprovalsOpen(route, narrow) ? href({ page: "chats", id: chat }) : href({ page: "chats", id: chat, side: SIDE_APPROVALS });
  }
  return href({ page: "tasks", id: null, filter: { status: key === "waiting" || key === "running" ? "open" : "all", q: "" } });
}

/** 一個狀態的 aria-label：`待核准 2`；完成、失敗為今天的 */
export const stateLabel = (s: TopState, n: number): string => `${s.label} ${n}`;

/** 窄螢幕合併的按鈕：處理中與待核准數 */
export function compactLabel(c: Counts): string {
  return `狀態：處理中 ${c.running}，待核准 ${c.approvals}`;
}

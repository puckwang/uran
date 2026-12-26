// 待辦 (docs/web/inbox.md)：等你的事分四類。類別的名稱與「等你處理」等共用的詞只寫在這裡。

import type { ChatView } from "../api/types";
import type { Alert } from "./alerts";
import { hostKey, type OnHost } from "./hostScope";

export type Kind = "ask" | "notice" | "review" | "confirm";

export const KINDS: Record<Kind, { name: string; help: string }> = {
  ask: { name: "提問", help: "Agent 問你的問題，在對話或任務中回答" },
  notice: { name: "通知", help: "知道就好，不用回答" },
  review: { name: "審核", help: "你同意後才會做：核准操作、審核要送出的留言與變更" },
  confirm: { name: "追認", help: "Agent 已先採用的作法，你可以同意或修改" },
};
const ORDER = Object.keys(KINDS) as Kind[];

/** Agent 停下來等的 */
export const WAITS = "等你處理";
/** Agent 沒有停下來 */
export const WORKING = "進行中";
export const ADOPTED = "已先採用";

/** 還沒選過時顯示的 */
export const DEFAULT_SHOW = "review,confirm";

/** 顯示哪幾類 (逗號分隔，依固定順序；空字串為全部)；不認得或重複的為 null */
export function parseShow(v: string): string | null {
  const list = v === "" ? [] : v.split(",");
  return list.every((k) => (ORDER as string[]).includes(k)) && new Set(list).size === list.length ? joinShow(list) : null;
}
const joinShow = (list: readonly string[]): string => ORDER.filter((k) => list.includes(k)).join(",");
export const picks = (show: string): Kind[] => ORDER.filter((k) => show.split(",").includes(k));
export const toggleShow = (show: string, k: Kind): string => {
  const now = picks(show);
  return joinShow(now.includes(k) ? now.filter((x) => x !== k) : [...now, k]);
};

/** 嚴重的 (誘餌檔、條款風險) 停住了工作：一律在審核，預設就看得到 */
export const kindOf = (a: Pick<Alert, "tone" | "kind">): Kind => (a.tone === "bad" ? "review" : (a.kind ?? "notice"));

export type KindCounts = Record<Kind, number>;

/** 頂列的數字：要你決定的 */
export const todo = (c: KindCounts): number => c.review + c.confirm;

/** 頂列按鈕的名稱，也是數字改變時讀出的內容：`待辦：審核 4，追認 2` */
export function inboxLabel(c: KindCounts): string {
  const order: Kind[] = ["review", "confirm", "ask", "notice"];
  const parts = order.filter((k) => c[k] > 0).map((k) => `${KINDS[k].name} ${c[k]}`);
  return parts.length > 0 ? `待辦：${parts.join("，")}` : "待辦";
}

/** 各類的筆數：核准一筆算一筆，留言與變更同一個 MR、Issue 算一筆，還原後暫停的一台算一筆，記憶一台的一個 Agent 算一筆，提問一段對話、等你選的 Artifact 一份算一筆 */
export function inboxCounts(n: { approvals: number; reviews: number; restored: number; memories: number; databases: number; confirms: number; asking: number; artifacts: number }, alerts: readonly Alert[]): KindCounts {
  const of = (k: Kind) => alerts.filter((a) => kindOf(a) === k).length;
  return { ask: n.asking + n.artifacts + of("ask"), notice: of("notice"), review: n.approvals + n.reviews + n.restored + n.memories + n.databases + of("review"), confirm: n.confirms };
}

/** 有提問沒回答的對話：停下來等的在前，其他新的在前 */
export const askingChats = (list: readonly OnHost<ChatView>[]): OnHost<ChatView>[] =>
  list.filter((c) => c.asked === true && c.state !== "closed").sort((a, b) => Number(isWorking(a)) - Number(isWorking(b)) || b.updated_ms - a.updated_ms);

const isWorking = (c: Pick<ChatView, "state">): boolean => c.state === "running";

/** 對話的 Agent 還在做，還是停下來了；不知道 (終端機的 session、已刪除) 為 null */
export function workOf(chats: ReadonlyMap<string, Pick<ChatView, "state">>, host: string | null | undefined, chat: string | null | undefined): typeof WAITS | typeof WORKING | null {
  const c = chat ? chats.get(hostKey(host ?? undefined, chat)) : undefined;
  return c === undefined ? null : isWorking(c) ? WORKING : WAITS;
}

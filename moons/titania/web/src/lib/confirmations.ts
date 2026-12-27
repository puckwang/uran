// 待確認 (docs/web/confirmations.md)：側欄的開關、分組、筆數與「改成…」的草稿。

import { createContext, useContext, useMemo, useSyncExternalStore } from "react";
import type { ApprovalView, ConfirmationView } from "../api/types";
import { chatDraft } from "./chatDrafts";
import { hostKey, useHost, type HostName, type OnHost } from "./hostScope";
import { clean } from "./text";
import { checkText, nfc, RUST_BLANK, utf8Bytes, type Check } from "./validate";

// ---------------------------------------------------------------- 側欄的開關 (全域：任何頁面都能打開)

interface Panel {
  open: boolean;
  /** 要顯示的那一筆 (從對話中的一行、核准卡打開)；每次打開都是新的物件 */
  focus: { id: number; host: HostName } | null;
}

let panel: Panel = { open: false, focus: null };
const listeners = new Set<() => void>();
const set = (next: Panel) => {
  panel = next;
  for (const l of listeners) l();
};

export const openConfirmations = (id?: number, host: HostName = null): void => set({ open: true, focus: id === undefined ? null : { id, host } });
export const closeConfirmations = (): void => set({ open: false, focus: null });

export function useConfirmPanel(): Panel {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => {
        listeners.delete(l);
      };
    },
    () => panel,
  );
}

// ---------------------------------------------------------------- 資料 (Shell 讀一次，各處共用)

export interface ConfirmData {
  list: readonly OnHost<ConfirmationView>[] | null;
  error: string | null;
  reload: () => void;
  /** 只含這一台的 (畫面屬於某一台時) */
  host?: HostName;
  /** 還沒讀到的主機 */
  unread?: ReadonlySet<string>;
}
export const Confirmations = createContext<ConfirmData>({ list: null, error: null, reload: () => {} });
/** 畫面屬於加入的主機時只含那一台的，其他時候為全部 */
export function useConfirmations(): ConfirmData {
  const all = useContext(Confirmations);
  const host = useHost();
  return useMemo(() => (host === null ? all : { ...all, host, error: null, list: all.unread?.has(host) ? null : (all.list?.filter((c) => c.host === host) ?? null) }), [all, host]);
}

/** 只含這一台的 */
export const onHost = (list: readonly OnHost<ConfirmationView>[] | null, host: HostName): readonly OnHost<ConfirmationView>[] | null => list?.filter((c) => (c.host ?? null) === host) ?? null;

export type ConfirmTab = "open" | "later" | "done";

/** 送出中的留在「未回答」(可以取消)，但不列入筆數 */
export const tabOf = (c: Pick<ConfirmationView, "state">): ConfirmTab => (c.state === "open" || c.state === "sending" ? "open" : c.state === "later" ? "later" : "done");

export const countOpen = (list: readonly ConfirmationView[] | null): number => (list ?? []).filter((c) => c.state === "open").length;

/** 對話 → 未回答的筆數。`threads`：Thread 自己列在清單中 (不加到主對話) */
export function openByChat(list: readonly ConfirmationView[] | null, threads: boolean): ReadonlyMap<string, number> {
  const out = new Map<string, number>();
  for (const c of list ?? []) {
    if (c.state !== "open") continue;
    for (const id of threads ? [c.chat] : c.path) out.set(id, (out.get(id) ?? 0) + 1);
  }
  return out;
}

export interface ConfirmGroup {
  chat: string;
  items: OnHost<ConfirmationView>[];
}

/** 一個分頁的內容：目前對話 (含它的 Thread) 的在前，其他的在後；同一段對話一組，舊的在前 (已處理的新的在前) */
export function groupConfirmations(list: readonly OnHost<ConfirmationView>[], tab: ConfirmTab, current: string | null): { here: ConfirmGroup[]; others: ConfirmGroup[] } {
  const items = list.filter((c) => tabOf(c) === tab).sort((a, b) => (tab === "done" ? b.updated_ms - a.updated_ms || b.id - a.id : a.created_ms - b.created_ms || a.id - b.id));
  const groups = new Map<string, ConfirmGroup>();
  for (const c of items) {
    const g = groups.get(c.chat);
    if (g) g.items.push(c);
    else groups.set(c.chat, { chat: c.chat, items: [c] });
  }
  const all = [...groups.values()];
  const isHere = (g: ConfirmGroup) => current !== null && g.items[0]!.path.includes(current);
  // 目前對話自己的排在它的 Thread 前面
  const here = all.filter(isHere).sort((a, b) => Number(b.chat === current) - Number(a.chat === current));
  return { here, others: all.filter((g) => !isHere(g)) };
}

/** 還能「改成…」：沒處理的與已同意的；不受信任又不能送回原對話的除外 */
export const canChange = (c: Pick<ConfirmationView, "state" | "route">): boolean => (c.state === "open" || c.state === "later" || c.state === "agreed") && c.route !== "none";

export const draftOf = (id: number, host?: HostName): string => `confirm:${hostKey(host, id)}`;

/** 一組裡寫好修改的 (草稿不為空) */
export const drafted = (items: readonly OnHost<ConfirmationView>[]): OnHost<ConfirmationView>[] => items.filter((c) => canChange(c) && !RUST_BLANK.test(chatDraft(draftOf(c.id, c.host))));

/** 一次最多送出幾筆修改 (proto 的 confirmations::MAX_CHANGE) */
export const CHANGE_MAX = 20;

/** proto 的 confirmations::MAX_ANSWER */
export const ANSWER_MAX = 2000;

/** 送出時才轉成 NFC，這裡以轉換後的檢查 */
export function checkAnswer(raw: string): Check {
  const s = nfc(raw);
  if (RUST_BLANK.test(s)) return "請輸入內容";
  if (utf8Bytes(s) > ANSWER_MAX) return `不可超過 ${ANSWER_MAX} bytes`;
  return checkText(s.replace(/\t/g, " "), true);
}

// ---------------------------------------------------------------- 核准與 merge 的提醒

/** 會把目前的作法送出去的操作：核准時列出還沒回答的 */
const SHIPS: ReadonlySet<string> = new Set(["push ci", "gitlab create_mr", "github create_mr"]);

/** 送出中的也算：你要改的作法 Agent 還沒收到，現在送出去的仍是原本的作法 */
const pending = (c: ConfirmationView) => c.state === "open" || c.state === "later" || c.state === "sending";

export const unansweredCount = (list: readonly ConfirmationView[] | null): number => (list ?? []).filter(pending).length;

/** 這些任務、對話 (含它們的 Thread) 還沒回答的，含之後再說、還沒送到的修改與帶進別段對話的 */
export function unansweredOf(list: readonly OnHost<ConfirmationView>[], tasks: readonly number[], chats: readonly string[]): OnHost<ConfirmationView>[] {
  return list.filter((c) => pending(c) && ([...c.path, ...c.from].some((p) => chats.includes(p)) || c.tasks.some((t) => tasks.includes(t))));
}

/** 核准的提醒；清單讀不到時為 null (還在讀時先不列) */
export function unansweredFor({ list: all, error, host = null, unread }: Pick<ConfirmData, "list" | "error" | "host" | "unread">, a: OnHost<Pick<ApprovalView, "action" | "task_id" | "chat">>): OnHost<ConfirmationView>[] | null {
  if (!SHIPS.has(a.action)) return [];
  // 只看它自己那一台的：兩台的任務編號會相同
  const on = a.host ?? host;
  if (on !== null && unread?.has(on)) return null;
  const list = onHost(all, on);
  if (list === null) return error === null ? [] : null;
  return unansweredOf(list, a.task_id > 0 ? [a.task_id] : [], a.chat ? [a.chat] : []);
}

const waitingText = (items: readonly ConfirmationView[]): string => `${items.length} 筆還沒回答或修改還沒送到：${items.map((c) => clean(c.question)).join("；")}`;

export const WAITING_UNKNOWN = "還沒讀到待確認，不知道有沒有還沒回答的";

/** 確認對話框的一列；沒有時不列，還沒讀到 (null) 時說明 */
export const waitingFacts = (items: readonly ConfirmationView[] | null): [string, string][] => (items === null ? [["待確認", WAITING_UNKNOWN]] : items.length > 0 ? [["待確認", waitingText(items)]] : []);

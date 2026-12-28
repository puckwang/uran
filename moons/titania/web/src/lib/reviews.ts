// 送出前的審核 (docs/web/reviews.md)：Agent 的留言一則一則、label 與 reviewer 的變更一起，決定採用或略過。

import { createContext, useContext, useSyncExternalStore } from "react";
import type { GitLabChange, GitLabDiscussion, CommentReviewView } from "../api/types";
import type { OnHost } from "./hostScope";
import { clean } from "./text";

export type Review = OnHost<CommentReviewView>;

// ---------------------------------------------------------------- 資料 (Shell 讀一次，各處共用)

export interface ReviewData {
  list: readonly Review[] | null;
  reload: () => void;
}
export const Reviews = createContext<ReviewData>({ list: null, reload: () => {} });
export const useReviews = (): ReviewData => useContext(Reviews);

/** 同一段對話在同一個 MR、Issue 的一起審核 */
export const groupKey = (c: Review): string => [c.host ?? "", c.agent, c.chat ?? "", c.kind, c.project_id, c.iid].join("/");

/** `group/app!128`、`group/app#57` */
export const itemName = (c: Pick<CommentReviewView, "path" | "kind" | "iid">): string => `${clean(c.path)}${c.kind === "mr" ? "!" : "#"}${c.iid}`;

export interface ReviewGroup {
  key: string;
  items: Review[];
}

/** 還沒決定送出的，依 MR、Issue 分組 (舊的在前)；`chat`：只含這段對話寫的 */
export function openGroups(list: readonly Review[] | null, chat?: string): ReviewGroup[] {
  const out = new Map<string, Review[]>();
  for (const c of list ?? []) {
    if (c.state !== "open" || (chat !== undefined && c.chat !== chat)) continue;
    const key = groupKey(c);
    out.set(key, [...(out.get(key) ?? []), c]);
  }
  return [...out].map(([key, items]) => ({ key, items: items.sort((a, b) => a.id - b.id) }));
}

/** 這段對話處理完的結果，掛在該 MR、Issue 最後一則留言的位置：留言 id → 同一個 MR、Issue 已按送出的 */
export function doneAt(list: readonly Review[] | null, chat: string): ReadonlyMap<number, Review[]> {
  const groups = new Map<string, Review[]>();
  for (const c of list ?? []) {
    if (c.chat !== chat || c.state === "open") continue;
    const key = groupKey(c);
    groups.set(key, [...(groups.get(key) ?? []), c]);
  }
  return new Map([...groups.values()].map((g) => [Math.max(...g.map((c) => c.id)), g.sort((a, b) => a.id - b.id)]));
}

export const isChange = (c: Pick<CommentReviewView, "change">): boolean => c.change !== null;

/** 變更的一項：在哪一筆、加或移除、第幾個 */
export interface ChangeRow {
  id: number;
  what: "labels" | "reviewers";
  op: "add" | "remove";
  at: number;
  name: string;
  keep: boolean;
  starts: boolean;
}
export const rowKey = (r: Pick<ChangeRow, "id" | "op" | "at">): string => `${r.id}/${r.op}/${r.at}`;

/** 這幾筆變更的每一項；略過的整筆都不留 */
export const changeRows = (items: readonly Review[]): ChangeRow[] =>
  items.flatMap((c) =>
    (["add", "remove"] as const).flatMap((op) =>
      (c.change?.[op] ?? []).map((x, at) => ({ id: c.id, what: c.source === "reviewers" ? ("reviewers" as const) : ("labels" as const), op, at, name: clean(x.name), keep: x.keep && c.choice !== "drop", starts: x.starts })),
    ),
  );

/** `4 則留言、3 個 label、1 位 reviewer` */
export function amount(items: readonly Review[], rows: readonly ChangeRow[] = changeRows(items)): string {
  const notes = items.filter((c) => !isChange(c)).length;
  const n = (w: ChangeRow["what"]) => rows.filter((r) => r.what === w).length;
  return [notes > 0 ? `${notes} 則留言` : "", n("labels") > 0 ? `${n("labels")} 個 label` : "", n("reviewers") > 0 ? `${n("reviewers")} 位 reviewer` : ""].filter(Boolean).join("、");
}

/** 處理完的一行：`已送出 4 則留言、2 個 label，略過 1 項` */
export function doneText(items: readonly Review[]): string {
  const of = (s: string) => {
    const list = items.filter((c) => c.state === s);
    return amount(list, changeRows(list).filter((r) => r.keep));
  };
  const [sending, sent] = [of("sending"), of("sent")];
  const dropped = items.filter((c) => c.state === "dropped" && !isChange(c)).length + changeRows(items).filter((r) => !r.keep || items.some((c) => c.id === r.id && c.state === "dropped")).length;
  return [sending !== "" ? `${sending}送出中` : "", sent !== "" ? `已送出 ${sent}` : "", dropped > 0 ? `略過 ${dropped} 項` : ""].filter(Boolean).join("，");
}

/** 變更的一行：`加上 security、uran；移除 needs-review` */
export function changeText(c: Pick<CommentReviewView, "change">): string {
  const names = (l: readonly { name: string }[] | undefined) => (l ?? []).map((x) => clean(x.name)).join("、");
  const [add, remove] = [names(c.change?.add), names(c.change?.remove)];
  return [add && `加上 ${add}`, remove && `移除 ${remove}`].filter(Boolean).join("；");
}

/** 清單上的一行 */
export const line = (c: Review): string => (isChange(c) ? changeText(c) : brief(c.body));

/** 留言第一個有字的行，去掉 markdown 的標記 */
export function brief(body: string): string {
  const line = body.split("\n").find((l) => !/^\s*(```.*|~~~.*|[-*_=\s]*)$/.test(l)) ?? body;
  return clean(line.replace(/^\s*(#{1,6}|[-*+>]|\d+[.)])\s+/, "").replace(/(\*\*|__|`)/g, "")).trim();
}

/** 位置：`session.py:42`、`審查的總結`、`回覆` */
export function place(c: Pick<CommentReviewView, "file" | "line" | "source" | "discussion" | "reply_to">): string {
  if (c.file !== null) return `${clean(c.file.slice(c.file.lastIndexOf("/") + 1))}${c.line === null ? "" : `:${c.line}`}`;
  if (c.source === "labels") return "Label";
  if (c.source === "reviewers") return "Reviewer";
  if (c.source === "reviewed") return "審查的總結";
  if (c.source === "request_changes") return "要求修改";
  return c.discussion !== null || c.reply_to !== null ? "回覆" : "";
}

// ---------------------------------------------------------------- 前後文

export interface CodeLine {
  /** 行號；刪除的行為修改前的 */
  n: number;
  sign: "+" | "-" | " ";
  text: string;
  at: boolean;
}

const BEFORE = 4;
const AFTER = 2;

/** 留言的那一行與前後幾行 (同一段 diff 內)；找不到時為 null */
export function codeAround(changes: readonly GitLabChange[], c: Pick<CommentReviewView, "file" | "line" | "old_side">): CodeLine[] | null {
  const f = changes.find((x) => x.new_path === c.file || x.old_path === c.file);
  if (!f || c.line === null) return null;
  let [old, now] = [0, 0];
  let hunk: CodeLine[] = [];
  let hit = -1;
  for (const l of f.diff.split("\n")) {
    const h = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(l);
    if (h) {
      if (hit >= 0) break;
      [old, now] = [Number(h[1]), Number(h[2])];
      hunk = [];
      continue;
    }
    const sign = l[0];
    if (sign !== "+" && sign !== "-" && sign !== " ") continue;
    const at = hit < 0 && (c.old_side ? sign !== "+" && old === c.line : sign !== "-" && now === c.line);
    if (at) hit = hunk.length;
    hunk.push({ n: sign === "-" || (c.old_side && sign === " ") ? old : now, sign, text: l.slice(1), at });
    if (sign !== "+") old += 1;
    if (sign !== "-") now += 1;
    if (hit >= 0 && hunk.length > hit + AFTER) break;
  }
  return hit < 0 ? null : hunk.slice(Math.max(0, hit - BEFORE), hit + AFTER + 1);
}

/** 回覆的那一串討論；找不到時為 null */
export const discussionOf = (list: readonly GitLabDiscussion[], c: Pick<CommentReviewView, "discussion" | "reply_to">): GitLabDiscussion | null =>
  list.find((d) => (c.discussion !== null ? d.discussion_id === c.discussion : c.reply_to !== null && d.notes?.some((n) => n.note_id === c.reply_to))) ?? null;

// ---------------------------------------------------------------- 審核視窗的開關 (全域：任何頁面都能打開)

/** `done`：只看處理完的這幾則 */
export type Opened = { key: string; done?: undefined } | { key: string; done: readonly number[] };
let opened: Opened | null = null;
const listeners = new Set<() => void>();
export function openReview(next: Opened | null): void {
  opened = next;
  for (const l of listeners) l();
}
export const useOpened = (): Opened | null =>
  useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => {
        listeners.delete(l);
      };
    },
    () => opened,
  );

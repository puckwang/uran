// MR 任務上 bot 的 draft note：「全部送出」只送出使用者在清單上看過的 id (core 與 oberon 再確認屬於這個 MR)

import type { DraftList, DraftView, Published } from "../api/types";

/** 清單的顯示上限，也是一次送出的上限 (與 core 相同) */
export const MAX_DRAFTS_SHOWN = 20;

/** 「全部送出」送出的 id：清單上看得到的全部；GitLab 上還有沒列出的 (超過上限) 時不送 (null) */
export function publishableIds(list: DraftList): number[] | null {
  if (list.drafts.length === 0 || list.total > list.drafts.length || list.drafts.length > MAX_DRAFTS_SHOWN) return null;
  const ids = list.drafts.map((d) => d.id);
  return new Set(ids).size === ids.length ? ids : null;
}

/** 送出的結果：全部送出為通知；中途失敗為錯誤 (已送出 n／N、原因，提示重新載入確認) */
export function publishMessage(p: Published): { notice?: string; error?: string } {
  if (p.failed === undefined) return p.published > 0 ? { notice: `已送出 ${p.published} 則 draft note` } : {};
  return { error: `已送出 ${p.published}／${p.total} 則，其餘未送出：${p.failed}。請重新載入清單確認 (失敗的那一則可能已送出)` };
}

/**
 * draft 的來源 (相對於目前的任務)：本任務 (進行中或已完成)、本任務已結束而沒有完成、別的任務、不知道。
 * 本任務以外的都可能是過時的審查意見
 */
export type DraftOrigin = "this" | "ended" | "other" | "unknown";

export function draftOrigin(d: Pick<DraftView, "task_id" | "task_ended">, taskId: number): DraftOrigin {
  if (d.task_id === null || d.task_id === undefined) return "unknown";
  if (d.task_id !== taskId) return "other";
  return d.task_ended ? "ended" : "this";
}

/** 過時的可能 (本任務進行中或已完成的以外) */
export const staleDraft = (d: Pick<DraftView, "task_id" | "task_ended">, taskId: number) => draftOrigin(d, taskId) !== "this";

/** 確認對話框列出過時 draft 的標籤：來源相同的可能有好幾則，加上 draft id 讓每筆唯一 (也是 React 的 key) */
export function staleFactLabel(d: Pick<DraftView, "id" | "task_id" | "task_ended">, taskId: number): string {
  const origin = originLabel(d, taskId);
  return origin ? `${origin} · draft ${d.id}` : `draft ${d.id}`;
}

/** 來源的標籤 (本任務的不標) */
export function originLabel(d: Pick<DraftView, "task_id" | "task_ended">, taskId: number): string | null {
  switch (draftOrigin(d, taskId)) {
    case "this":
      return null;
    case "ended":
      return "本任務已結束";
    case "other":
      return d.task_ended ? `任務 #${d.task_id} (已結束)` : `任務 #${d.task_id}`;
    case "unknown":
      return "來源不明";
  }
}

/** 只送出本任務的 draft：清單完整時本任務 (進行中或已完成) 的 id；沒有或清單不完整時 null */
export function currentIds(list: DraftList, taskId: number): number[] | null {
  const all = publishableIds(list);
  if (all === null) return null;
  const ids = list.drafts.filter((d) => !staleDraft(d, taskId)).map((d) => d.id);
  return ids.length > 0 ? ids : null;
}

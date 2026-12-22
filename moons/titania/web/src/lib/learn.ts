// 套件學習模式的審查表格：篩選、勾選 (全選略過疑似 typosquat)、已選統計；純函式 (可單元測試)

import type { Ecosystem, LearnCandidate, LearnReviewView } from "../api/types";
import { matchText } from "./paging";

export type LearnEco = Ecosystem | "all";

export interface LearnFilter {
  eco: LearnEco;
  q: string;
}

export const LEARN_ECO_LABEL: Record<Ecosystem, string> = { npm: "npm", nuget: "NuGet", pypi: "PyPI" };

export const LEARN_ECO_OPTIONS: readonly { value: LearnEco; label: string }[] = [
  { value: "all", label: "全部" },
  { value: "npm", label: "npm" },
  { value: "nuget", label: "NuGet" },
  { value: "pypi", label: "PyPI" },
];

/** 生態系的顯示名稱；未知的值原樣 (由呼叫端清洗) */
export function ecoLabel(eco: string): string {
  return Object.prototype.hasOwnProperty.call(LEARN_ECO_LABEL, eco) ? LEARN_ECO_LABEL[eco as Ecosystem] : eco;
}

/** 清單不完整的提醒：報表截斷 (可能遺漏)、名稱不合法而略過的；都沒有時為 null */
export function learnNotice(r: Pick<LearnReviewView, "truncated" | "skipped">): string | null {
  const parts = [];
  if (r.truncated) parts.push("下載紀錄太多，可能有套件沒有列出；結束審查後仍被擋下的請手動加入");
  if (r.skipped.length > 0) parts.push(`略過名稱不合法的：${r.skipped.join("、")}`);
  return parts.length > 0 ? parts.join("。") : null;
}

/** 勾選用的 key：生態系 + NUL + 名稱 */
export const learnKey = (c: Pick<LearnCandidate, "ecosystem" | "name">) => `${c.ecosystem}\u0000${c.name}`;

/** 疑似 typosquat (全選不會勾) */
export const isRisky = (c: LearnCandidate) => c.similar_to !== null && c.similar_to !== "";

/** 生態系完全相等、名稱不分大小寫的部分比對 */
export function filterCandidates(list: readonly LearnCandidate[], f: LearnFilter): LearnCandidate[] {
  return list.filter((c) => (f.eco === "all" || c.ecosystem === f.eco) && matchText(c.name, f.q));
}

export interface HeaderState {
  checked: boolean;
  indeterminate: boolean;
  /** 畫面上沒有可由全選勾選的列 */
  disabled: boolean;
}

/**
 * 表頭「全選」的狀態 (只看畫面上的列)：
 * 可全選的列 (非 typosquat) 都已勾選且至少勾了一列為 checked；有勾但未達到為 indeterminate。
 */
export function headerState(visible: readonly LearnCandidate[], selected: ReadonlySet<string>): HeaderState {
  const safe = visible.filter((c) => !isRisky(c));
  const picked = visible.filter((c) => selected.has(learnKey(c))).length;
  const checked = picked > 0 && safe.every((c) => selected.has(learnKey(c)));
  return { checked, indeterminate: picked > 0 && !checked, disabled: safe.length === 0 };
}

/** 按「全選」：已全選時取消畫面上的列；否則加入畫面上的非 typosquat 列 (畫面外的勾選保留) */
export function toggleVisible(visible: readonly LearnCandidate[], selected: ReadonlySet<string>): Set<string> {
  const next = new Set(selected);
  if (headerState(visible, selected).checked) {
    for (const c of visible) next.delete(learnKey(c));
  } else {
    for (const c of visible) if (!isRisky(c)) next.add(learnKey(c));
  }
  return next;
}

/** 勾選的套件 (依清單順序)，只送生態系與名稱 */
export function pickedPackages(list: readonly LearnCandidate[], selected: ReadonlySet<string>): { ecosystem: Ecosystem; name: string }[] {
  return list.filter((c) => selected.has(learnKey(c))).map((c) => ({ ecosystem: c.ecosystem, name: c.name }));
}

/** 已勾選但被篩選隱藏的數量 */
export function hiddenPicked(list: readonly LearnCandidate[], visible: readonly LearnCandidate[], selected: ReadonlySet<string>): number {
  const shown = new Set(visible.map(learnKey));
  return list.filter((c) => selected.has(learnKey(c)) && !shown.has(learnKey(c))).length;
}

/** 一次最多加入幾個 (proto 的 LEARN_APPLY_MAX)；沒勾的會被捨棄，所以不能分批，超過時改用 CLI */
export const LEARN_APPLY_MAX = 500;

/** 勾選的數量超過上限 */
export const overApplyLimit = (picked: number) => picked > LEARN_APPLY_MAX;

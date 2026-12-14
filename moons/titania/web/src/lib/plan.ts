// 對話的計畫 (docs/web/chats.md#計畫)：agent 以 Task 工具列出的步驟，顯示完成數與進行中的項目
import type { PlanView } from "../api/types";

export interface PlanProgress {
  done: number;
  total: number;
  /** 進行中的第一項 (沒有時為 null) */
  current: string | null;
}

/** 計畫的進度 (core 算好的)；沒有計畫或沒有項目時為 null。完成數不超過總數 */
export function planProgress(plan: PlanView | null | undefined): PlanProgress | null {
  if (!plan || !(plan.total > 0)) return null;
  return { done: Math.min(Math.max(plan.done, 0), plan.total), total: plan.total, current: plan.current ?? null };
}

/** 一項的狀態文字 (螢幕閱讀器與 title) */
export const STEP_LABEL: Record<string, string> = { completed: "已完成", in_progress: "進行中", pending: "未開始" };
export const stepLabel = (status: string): string => STEP_LABEL[status] ?? "未開始";

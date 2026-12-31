// 對話的計畫 (docs/web/chats.md#計畫)：agent 以 Task 工具列出的步驟，顯示完成數與進行中的項目
import type { PlanStep, PlanView } from "../api/types";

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
export const STEP_LABEL: Record<string, string> = { completed: "已完成", in_progress: "進行中", unmarked: "未標完成", pending: "未開始" };
export const stepLabel = (status: string): string => STEP_LABEL[status] ?? "未開始";

/** 計畫的完成比例 (0–1，頭像的進度外框)；沒有計畫時為 null */
export function planFraction(plan: PlanView | null | undefined): number | null {
  const p = planProgress(plan);
  return p ? p.done / p.total : null;
}

/** 計畫進度的文字 (`計畫 2/4`，給 title 與螢幕閱讀器)；沒有計畫時為空字串 */
export function planText(plan: PlanView | null | undefined): string {
  const p = planProgress(plan);
  return p ? `計畫 ${p.done}/${p.total}` : "";
}

/** 回合還在進行 (含等你回答)：步驟的「進行中」只在這時成立 */
export const planLive = (chat: string): boolean => chat === "running" || chat === "waiting";

/** 一項的狀態 (勾選清單的圖示)：回合結束後仍是進行中的為 `unmarked` (Agent 沒標完成，不知道做完沒)；不認得的為未開始 */
export type StepState = "completed" | "in_progress" | "unmarked" | "pending";
export const stepState = (status: string, live = true): StepState => (status === "in_progress" ? (live ? status : "unmarked") : status === "completed" ? status : "pending");

/** 主對話裡 Thread 的卡片預設展開計畫：只有執行中的 Thread；其他收起，只顯示完成數 */
export const cardOpen = (state: string): boolean => state === "running";

/** Thread 面板的卡片：進行中的那一項 (沒有時為 null) 與其餘沒完成的項目數；可以展開時 `more` 之外另有完成的項目 */
export interface PanelStep {
  current: PlanStep | null;
  /** 進行中以外沒完成的項目數 (「還有 n 項」) */
  more: number;
  /** 收起時有沒有顯示的項目 (可以展開) */
  expandable: boolean;
}

/** 面板卡片的計畫摘要；沒有項目 (清單只帶進度、沒有計畫) 時為 null */
export function panelStep(plan: PlanView | null | undefined): PanelStep | null {
  const steps = plan?.steps ?? [];
  if (steps.length === 0) return null;
  const current = steps.find((s) => stepState(s.status) === "in_progress") ?? null;
  const open = steps.filter((s) => stepState(s.status) !== "completed").length;
  const more = open - (current ? 1 : 0);
  return { current, more, expandable: steps.length > (current ? 1 : 0) };
}

/** 面板卡片的展開按鈕文字 */
export const moreText = (p: PanelStep): string => (p.more > 0 ? `還有 ${p.more} 項 · 展開` : "展開");

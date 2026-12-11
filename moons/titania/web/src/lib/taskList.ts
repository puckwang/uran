// 任務清單的排序與失敗任務的下一步 (docs/web/screens.md「任務」)

import type { TaskView } from "../api/types";
import type { SortValue } from "./sort";

export type TaskSort = "id" | "status" | "agent" | "created";

/** 狀態的排序：要處理的在前 (處理中、佇列中、失敗)，結束的在後；不認得的排最後 */
const STATUS_RANK: Record<string, number> = { claimed: 0, queued: 1, failed: 2, done: 3, cancelled: 4 };

/** 排序的值：建立時間為毫秒 (解析失敗為 null，排最後)；沒有 Agent 為 null */
export function taskValue(t: TaskView, k: TaskSort): SortValue {
  switch (k) {
    case "id":
      return t.id;
    case "status":
      return Object.hasOwn(STATUS_RANK, t.status) ? STATUS_RANK[t.status]! : 9;
    case "agent":
      return t.agent;
    case "created": {
      const ms = Date.parse(t.created);
      return Number.isNaN(ms) ? null : ms;
    }
  }
}

/** 失敗任務的下一步：重新排入、交給其他 Agent、看 log (對話或稽核) */
export type NextStep = "requeue" | "handoff" | "log";

/**
 * 依失敗原因排的下一步 (第一個為主要動作)。
 * - 需要人接手 (`needs a human: `)：先看 log，再交給其他 Agent 或重新排入
 * - 逾時：先交給其他 Agent (同一個 Agent 可能再逾時)，再重新排入
 * - 其他 (agent 程序不見、daemon 重啟、無法啟動等暫時性的)：先重新排入
 * 沒有其他 Agent 時不提供交給其他 Agent；`failed` 與 `cancelled` 以外沒有下一步。
 */
export function nextSteps(t: Pick<TaskView, "status" | "result">, otherAgents: number): NextStep[] {
  if (t.status !== "failed" && t.status !== "cancelled") return [];
  const result = t.result ?? "";
  const order: NextStep[] = result.startsWith("needs a human: ")
    ? ["log", "handoff", "requeue"]
    : /timed out after [0-9]+ minutes/.test(result)
      ? ["handoff", "requeue", "log"]
      : ["requeue", "handoff", "log"];
  return order.filter((s) => s !== "handoff" || otherAgents > 0);
}

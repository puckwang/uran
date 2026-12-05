// 「讓 Agent 修改」Environment 的 Claude 設定：狀態的文字

import type { ClaudeEditView } from "../api/types";

/** 期間上限 (分鐘；與 proto 的 EnvClaudeEdit 相同) */
export const CLAUDE_EDIT_MAX = 480;

/** 修改中剩餘的分鐘 (無條件進位，至少 0)；沒有到期時間時為設定的分鐘數 */
export function editMinutesLeft(e: ClaudeEditView, nowMs: number): number {
  if (e.until_ms === null) return e.minutes;
  return Math.max(0, Math.ceil((e.until_ms - nowMs) / 60_000));
}

/** 狀態的一句話；不認得的狀態為 null (呼叫端顯示原文) */
export function editPhaseText(e: ClaudeEditView, nowMs: number): string | null {
  switch (e.phase) {
    case "pending_on":
      return `等待 session 結束後開始 (${e.minutes} 分鐘)`;
    case "on":
      return `修改中，剩餘 ${editMinutesLeft(e, nowMs)} 分`;
    case "pending_off":
      return "等待 session 結束後收回";
    case "review":
      return "待檢視";
    default:
      return null;
  }
}

/** 可以結束 (等待開始或修改中) */
export const canStopEdit = (e: ClaudeEditView | null | undefined) => e?.phase === "pending_on" || e?.phase === "on";

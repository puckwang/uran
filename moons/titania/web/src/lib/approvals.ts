// 核准的風險分級 (依 core 的動作名稱) 與摘要的折疊

import type { IconName } from "../components/Icon";

export type Risk = "high" | "medium" | "low";

export interface RiskInfo {
  risk: Risk;
  /** 風險的原因 (固定的中文，不含伺服器的文字) */
  reason: string;
  icon: IconName;
  /** 不可信的內容 (agent 要讀不可信使用者寫的內容) */
  untrusted: boolean;
}

const ICON: Record<Risk, IconName> = { high: "alert", medium: "info", low: "shield" };
export const RISK_TEXT: Record<Risk, string> = { high: "高風險", medium: "中風險", low: "低風險" };

/** 動作 (core 的固定名稱) → 風險；摘要含 FORCE PUSH 時為高風險 */
export function approvalRisk(action: string, summary = ""): RiskInfo {
  const a = action.toLowerCase();
  const info = (risk: Risk, reason: string, untrusted = false): RiskInfo => ({ risk, reason, icon: ICON[risk], untrusted });
  if (a.includes("untrusted")) return info("high", "處理不可信使用者的內容", true);
  if (a.includes("force") || summary.startsWith("FORCE PUSH")) return info("high", "強制 push：覆寫分支的歷史");
  if (a === "push ci" || (a.includes("ci") && a.includes("push"))) return info("high", "push 會觸發 CI (可執行任意程式)");
  if (a.includes("approve") || a.includes("merge")) return info("high", "在 GitLab 核准或合併 MR");
  if (a.includes("forward")) return info("high", "永久轉送 port：重啟後仍會轉送，網頁不受 egress 白名單限制");
  if (a === "package") return info("medium", "新增套件 (供應鏈風險)");
  if (a === "related mrs") return info("medium", "讀取其他相關 MR");
  if (a === "read mr") return info("medium", "讀取規則範圍外的 MR");
  if (a === "claim") return info("medium", "接手不符合 Auto 規則的任務");
  if (a === "transfer") return info("medium", "把任務轉給另一個 Agent");
  if (a.includes("large mr")) return info("medium", "審查變更檔案很多的 MR");
  if (a === "reply") return info("medium", "以 GitLab bot 的身分發出 Agent 寫的回覆");
  if (a === "ask") return info("low", "Agent 請你決定：核准代表同意，不會執行任何操作");
  return info("low", "一般操作");
}

/** 動作 (core 的固定名稱) → 畫面上的名稱、類型 icon 與較長的說明；不認得的照原樣 (呼叫端經 clean 顯示) */
const ACTIONS: Record<string, { label: string; icon: IconName; hint?: string }> = {
  "push ci": { label: "推送", icon: "push", hint: "改 CI、首次推送、大量變更、force push 或推送到別人的 MR" },
  approve: { label: "核准 MR", icon: "check" },
  "related mrs": { label: "相關 MR", icon: "mr" },
  claim: { label: "接手任務", icon: "hand" },
  transfer: { label: "轉移任務", icon: "next" },
  "read mr": { label: "讀取範圍外的 MR", icon: "mr" },
  "review large MR": { label: "審查大 MR", icon: "mr", hint: "變更的檔案很多：確認後才審查這個 commit" },
  package: { label: "套件申請", icon: "box" },
  forward: { label: "轉送申請", icon: "link" },
  "auto untrusted": { label: "不可信任務交給 Auto", icon: "bot" },
  "continue agent chain": { label: "繼續任務鏈", icon: "branch", hint: "bot 自己觸發的任務鏈超過 3 層 (例：Issue → agent 開的 MR → 審查)" },
  comment: { label: "GitLab 留言", icon: "chat" },
  reply: { label: "回覆審查", icon: "edit", hint: "Agent 寫的 GitLab 回覆：先預覽、可編輯，核准後由 bot 發出" },
  ask: { label: "Agent 的提問", icon: "chat", hint: "核准代表同意、拒絕代表不同意；Agent 依你的回答決定下一步" },
};

/** 動作的名稱 (中文)；不認得的回原字串 */
export function actionLabel(action: string): string {
  return Object.hasOwn(ACTIONS, action) ? ACTIONS[action]!.label : action;
}

/** 動作的類型 icon；不認得的用風險的 icon */
export function actionIcon(action: string, summary = ""): IconName {
  return Object.hasOwn(ACTIONS, action) ? ACTIONS[action]!.icon : approvalRisk(action, summary).icon;
}

/** 動作的較長說明；沒有時為 undefined */
export function actionHint(action: string): string | undefined {
  return Object.hasOwn(ACTIONS, action) ? ACTIONS[action]!.hint : undefined;
}

/** 關聯的任務：0 (沒有任務) 時為 null */
export function approvalTask(taskId: number): number | null {
  return Number.isInteger(taskId) && taskId > 0 ? taskId : null;
}

/** 前 n 行與是否還有更多 */
export function firstLines(text: string, n: number): { head: string; more: boolean } {
  const lines = text.split("\n");
  return { head: lines.slice(0, n).join("\n"), more: lines.length > n };
}

/** 同一個任務的核准分組：依第一次出現的順序；沒有任務的各自一組 */
export function groupByTask<T extends { id: number; task_id: number }>(rows: readonly T[]): { task: number | null; items: T[] }[] {
  const out: { task: number | null; items: T[] }[] = [];
  const byTask = new Map<number, { task: number | null; items: T[] }>();
  for (const r of rows) {
    const t = approvalTask(r.task_id);
    if (t === null) {
      out.push({ task: null, items: [r] });
      continue;
    }
    const g = byTask.get(t);
    if (g) g.items.push(r);
    else {
      const n = { task: t, items: [r] };
      byTask.set(t, n);
      out.push(n);
    }
  }
  return out;
}

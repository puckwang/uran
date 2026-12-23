// 核准、拒絕待核准的共用流程 (核准頁與看板)：送出、成功訊息 (含套用結果)、高風險核准的確認事實

import { useState } from "react";
import type { ApprovalView, ApproveResult } from "../api/types";
import { Txt, type Fact, type ToastLink } from "../components/ui";
import { approvalFacts } from "../components/ApprovalSummary";
import { actionLabel, approvalRisk } from "./approvals";
import { unansweredFor, waitingFacts, type ConfirmData } from "./confirmations";
import { sendText } from "./keyWarning";
import { href } from "./router";
import { clean } from "./text";
import type { useAction } from "./useApi";

export type Verb = "approve" | "deny";

/** 處理過的核准在稽核的任務事件 (`approval_approved <id>`、`approval_denied <id>`)：toast 的連結 */
export function decidedLink(d: { id: number; verb: Verb }): ToastLink {
  return { href: href({ page: "audit", tab: "tasks", q: `approval_${d.verb === "approve" ? "approved" : "denied"} ${d.id}` }), label: "在稽核查看" };
}

/** 送出核准或拒絕；完成後 (不論成敗) 呼叫 refresh */
export function useDecide(action: ReturnType<typeof useAction>, refresh: () => void) {
  const [deciding, setDeciding] = useState<{ id: number; verb: Verb } | null>(null);
  /** 最後一次成功處理的 (toast 的稽核連結) */
  const [decided, setDecided] = useState<{ id: number; verb: Verb } | null>(null);
  /** text：回覆 (propose_reply) 的核准時，使用者編輯後的內容 */
  const decide = async (a: ApprovalView, verb: Verb, text?: string) => {
    // 送出中再按會被 action.run 忽略 (不重複送出)
    let applied: string | undefined;
    const ok = await action.run(async () => {
      setDeciding({ id: a.id, verb });
      try {
        const r = await sendText<ApproveResult | null>(`/api/approvals/${a.id}/${verb}`, text === undefined ? {} : { text });
        applied = typeof r?.applied === "string" && r.applied !== "" ? r.applied : undefined;
      } finally {
        setDeciding(null);
      }
    });
    // 哪一張：編號、動作、Agent (誤按時可以到稽核查)
    const name = `#${a.id} ${clean(actionLabel(a.action))} (${clean(a.agent)})`;
    if (ok) setDecided({ id: a.id, verb });
    if (ok) action.setNotice(verb === "deny" ? `已拒絕 ${name}` : applied ? `已核准 ${name}：${clean(applied)}` : `已核准 ${name}`);
    refresh();
    return ok;
  };
  return { deciding, decide, link: decided && action.notice ? decidedLink(decided) : null };
}

/** 高風險核准的確認：訊息與事實 */
export const highRiskMessage = (a: ApprovalView) => `確定核准「${clean(actionLabel(a.action))}」？這是高風險的操作。`;

export const highRiskFacts = (a: ApprovalView, confirmations: ConfirmData): Fact[] => [
  ["Agent", <Txt value={a.agent} />],
  ["風險", approvalRisk(a.action, a.summary).reason],
  ...approvalFacts(a),
  ...waitingFacts(unansweredFor(confirmations, a)),
];

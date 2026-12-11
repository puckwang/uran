// 核准、拒絕待核准的共用流程 (核准頁與看板)：送出、成功訊息 (含套用結果)、高風險核准的確認事實

import { useState } from "react";
import { api } from "../api/client";
import type { ApprovalView, ApproveResult } from "../api/types";
import { Txt, type Fact } from "../components/ui";
import { actionLabel, approvalRisk, firstLines } from "./approvals";
import { clean } from "./text";
import type { useAction } from "./useApi";

export type Verb = "approve" | "deny";

/** 送出核准或拒絕；完成後 (不論成敗) 呼叫 refresh */
export function useDecide(action: ReturnType<typeof useAction>, refresh: () => void) {
  const [deciding, setDeciding] = useState<{ id: number; verb: Verb } | null>(null);
  /** text：回覆 (propose_reply) 的核准時，使用者編輯後的內容 */
  const decide = async (a: ApprovalView, verb: Verb, text?: string) => {
    // 送出中再按會被 action.run 忽略 (不重複送出)
    let applied: string | undefined;
    const ok = await action.run(async () => {
      setDeciding({ id: a.id, verb });
      try {
        const r = await api<ApproveResult | null>(`/api/approvals/${a.id}/${verb}`, { method: "POST", body: text === undefined ? {} : { text } });
        applied = typeof r?.applied === "string" && r.applied !== "" ? r.applied : undefined;
      } finally {
        setDeciding(null);
      }
    });
    const name = clean(actionLabel(a.action));
    if (ok) action.setNotice(verb === "deny" ? `已拒絕 ${name}` : applied ? `已核准：${clean(applied)}` : `已核准 ${name}`);
    refresh();
    return ok;
  };
  return { deciding, decide };
}

/** 高風險核准的確認：訊息與事實 */
export const highRiskMessage = (a: ApprovalView) => `確定核准「${clean(actionLabel(a.action))}」？這是高風險的操作。`;

export const highRiskFacts = (a: ApprovalView): Fact[] => [
  ["Agent", <Txt value={a.agent} />],
  ["風險", approvalRisk(a.action, a.summary).reason],
  ["摘要", <Txt value={firstLines(a.summary, 3).head} />],
];

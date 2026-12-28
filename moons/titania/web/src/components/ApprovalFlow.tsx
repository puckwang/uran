// 核准、拒絕一筆待核准的流程 (待辦頁與對話共用)：拒絕直接送出；核准前該先看的 (回覆、全文、高風險) 先開對話框。

import { useState, type ReactNode } from "react";
import type { ApprovalView } from "../api/types";
import { approveStep } from "../lib/approvalText";
import { useConfirmations } from "../lib/confirmations";
import { ItemScope, type OnHost } from "../lib/hosts";
import type { useAction } from "../lib/useApi";
import { highRiskFacts, highRiskMessage, useDecide, type Verb } from "../lib/useDecide";
import { FullReview } from "./FullReview";
import { ReplyReview } from "./ReplyReview";
import { Confirm } from "./ui";

export function useApprovalFlow(action: ReturnType<typeof useAction>, refresh: () => void): Pick<ReturnType<typeof useDecide>, "deciding" | "link"> & { onDecide: (a: OnHost<ApprovalView>, v: Verb) => void; dialogs: ReactNode } {
  // 防呆：高風險的核准先確認 (拒絕與中低風險直接送出)
  const [confirming, setConfirming] = useState<OnHost<ApprovalView> | null>(null);
  // 回覆 (propose_reply)：核准前一定先看過內容 (預覽、可編輯)
  const [reviewing, setReviewing] = useState<OnHost<ApprovalView> | null>(null);
  // 摘要沒有列出全部的：核准前先看全文
  const [reading, setReading] = useState<OnHost<ApprovalView> | null>(null);
  const confirmations = useConfirmations();
  const { deciding, decide, link } = useDecide(action, refresh);
  const onDecide = (a: OnHost<ApprovalView>, v: Verb) => {
    const step = v === "deny" ? "send" : approveStep(a, false);
    if (step === "reply") setReviewing(a);
    else if (step === "read") setReading(a);
    else if (step === "confirm") setConfirming(a);
    else void decide(a, v);
  };
  const dialogs = (
    <>
      <ItemScope of={reading}>
        <FullReview
          a={reading}
          busy={action.busy}
          onClose={() => setReading(null)}
          onDecide={(a, v) => void decide(a, v).then((ok) => ok && setReading(null))}
        />
      </ItemScope>
      <ItemScope of={reviewing}>
        <ReplyReview
          a={reviewing}
          busy={action.busy}
          onClose={() => setReviewing(null)}
          onApprove={(a, text) => void decide(a, "approve", text).then((ok) => ok && setReviewing(null))}
          onDeny={(a) => void decide(a, "deny").then((ok) => ok && setReviewing(null))}
        />
      </ItemScope>
      <Confirm
        message={confirming ? highRiskMessage(confirming) : null}
        title="核准高風險的操作"
        confirmLabel="確認核准"
        danger
        facts={confirming ? highRiskFacts(confirming, confirmations) : undefined}
        onCancel={() => setConfirming(null)}
        onConfirm={() => {
          const a = confirming;
          setConfirming(null);
          if (a) void decide(a, "approve");
        }}
      />
    </>
  );
  return { deciding, link, onDecide, dialogs };
}

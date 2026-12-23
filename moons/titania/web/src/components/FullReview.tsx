// 摘要沒有列出全部的核准 (`partial`)：核准前先看過全文；沒有讀到全文時不能核准

import { useState } from "react";
import type { ApprovalFull, ApprovalView } from "../api/types";
import { actionLabel, approvalRisk } from "../lib/approvals";
import { parseApproval } from "../lib/approvalText";
import { cleanBlock } from "../lib/chat";
import { unansweredFor, useConfirmations, waitingFacts } from "../lib/confirmations";
import { clean } from "../lib/text";
import { useApi } from "../lib/useApi";
import { ApprovalSummary, approvalFacts } from "./ApprovalSummary";
import { Btn, Dialog, FormSkeleton, InlineError, RiskNote, Txt } from "./ui";

/** 要送出的全文 (純文字，不渲染 markdown)；沒有另外的全文，或拆不出欄位 (上方沒有列出) 時為完整的摘要 */
function FullText({ a, full }: { a: ApprovalView; full: ApprovalFull }) {
  const whole = { ...a, summary: full.summary };
  return (
    <>
      {(full.text === null || parseApproval(whole) === null) && <ApprovalSummary a={whole} full />}
      {full.text !== null && (
        <pre className="pre ap-full" aria-label="全文" tabIndex={0}>
          {cleanBlock(full.text)}
        </pre>
      )}
    </>
  );
}

/** 已處理的核准展開後的全文 */
export function FullTextView({ a }: { a: ApprovalView }) {
  const { data, error, initial, reload } = useApi<ApprovalFull>(`/api/approvals/${a.id}/text`);
  return (
    <>
      <InlineError error={error} onRetry={reload} />
      {initial && <FormSkeleton rows={2} />}
      {data && <FullText a={a} full={data} />}
    </>
  );
}

export function FullReview({ a, busy, onClose, onDecide }: { a: ApprovalView | null; busy: boolean; onClose: () => void; onDecide: (a: ApprovalView, verb: "approve" | "deny") => void }) {
  const { data, error, initial, reload } = useApi<ApprovalFull>(a ? `/api/approvals/${a.id}/text` : null);
  const confirmations = useConfirmations();
  /** 按下的是拒絕 (轉圈只在按下的那顆) */
  const [denying, setDenying] = useState(false);
  // 換成另一筆時，前一筆的內容不算讀過
  const full = a !== null && data?.id === a.id ? data : null;
  const decide = (verb: "approve" | "deny") => {
    setDenying(verb === "deny");
    if (a) onDecide(a, verb);
  };
  return (
    <Dialog open={a !== null} title="看全文後核准" onClose={onClose} wide>
      <div className="dialog-b reply-b">
        {a && (
          <RiskNote
            tone="plain"
            headline={clean(actionLabel(a.action))}
            facts={[
              ["Agent", <Txt value={a.agent} />],
              ["風險", approvalRisk(a.action, a.summary).reason],
              // 全文就在下面：不重複「只顯示前 N 個字元」與縮短的摘要
              ...(full ? approvalFacts({ ...a, summary: full.summary }).filter(([k]) => k !== "注意" || full.text === null) : []),
              ...waitingFacts(unansweredFor(confirmations, a)),
            ]}
          />
        )}
        <InlineError error={error} onRetry={reload} />
        {initial && (
          <div aria-busy="true">
            <span className="sr-only">載入中</span>
            <FormSkeleton rows={3} />
          </div>
        )}
        {a && full && <FullText a={a} full={full} />}
      </div>
      <div className="dialog-f">
        <Btn className="danger" busy={busy && denying} disabled={busy || !a} onClick={() => decide("deny")}>
          拒絕
        </Btn>
        <Btn success busy={busy && !denying} disabled={busy || !full} onClick={() => decide("approve")}>
          核准
        </Btn>
      </div>
    </Dialog>
  );
}

// 摘要沒有列出全部的核准 (`partial`)：核准前先看過全文；沒有讀到全文時不能核准

import { useState } from "react";
import type { ApprovalFull, ApprovalView } from "../api/types";
import { actionLabel, approvalRisk } from "../lib/approvals";
import { parseApproval } from "../lib/approvalText";
import { cleanBlock } from "../lib/chat";
import { unansweredFor, useConfirmations, waitingFacts } from "../lib/confirmations";
import { clean } from "../lib/text";
import { parseTidy, type TidyChange } from "../lib/tidyLessons";
import { useApi } from "../lib/useApi";
import { ApprovalSummary, approvalFacts } from "./ApprovalSummary";
import { DecideButtons } from "./DecideButtons";
import { Waiting } from "./Orbit";
import { Dialog, InlineError, RiskNote, Txt } from "./ui";
import { Refd, RefText } from "./RefText";

/** 整理到 CLAUDE.md：差異與核准後移除的檢討 */
function TidyText({ change }: { change: TidyChange }) {
  return (
    <div className="ap-tidy">
      <h3>CLAUDE.md 的差異</h3>
      {change.hunks.length === 0 ? (
        <p className="dim">沒有變動：內容已經在 CLAUDE.md</p>
      ) : (
        <pre className="pre gl-diff" aria-label="CLAUDE.md 的差異" tabIndex={0}>
          {change.hunks.map((h) => (
            <span key={h.line}>
              <span className="d-hunk">
                第 {h.line} 行{"\n"}
              </span>
              {h.old.map((l, i) => (
                <span key={`o${i}`} className="d-del">
                  - {clean(l)}
                  {"\n"}
                </span>
              ))}
              {h.new.map((l, i) => (
                <span key={`n${i}`} className="d-add">
                  + {clean(l)}
                  {"\n"}
                </span>
              ))}
            </span>
          ))}
        </pre>
      )}
      <h3>核准後移除這 {change.lessons.length} 則檢討</h3>
      <ul>
        {change.lessons.map((l) => (
          <li key={l}>
            <RefText value={l} />
          </li>
        ))}
      </ul>
    </div>
  );
}

/** 要送出的全文 (純文字，不渲染 markdown)；沒有另外的全文，或拆不出欄位 (上方沒有列出) 時為完整的摘要 */
function FullText({ a, full }: { a: ApprovalView; full: ApprovalFull }) {
  const whole = { ...a, summary: full.summary };
  const tidy = a.action === "tidy lessons" && full.text !== null ? parseTidy(full.text) : null;
  return (
    <>
      {(full.text === null || parseApproval(whole) === null) && <ApprovalSummary a={whole} full />}
      {tidy !== null && <TidyText change={tidy} />}
      {full.text !== null && tidy === null && (
        <pre className="pre ap-full" aria-label="全文" tabIndex={0}>
          <Refd text={cleanBlock(full.text)} />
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
      {initial && <Waiting text="讀取全文中" small />}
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
          <Waiting text="讀取全文中" />
        )}
        {a && full && <FullText a={a} full={full} />}
      </div>
      <div className="dialog-f">
        <DecideButtons high={a !== null && approvalRisk(a.action, a.summary).risk === "high"} deciding={busy ? (denying ? "deny" : "approve") : null} disabled={busy || !a} unread={!full} onDecide={decide} />
      </div>
    </Dialog>
  );
}

// agent 提出的回覆 (propose_reply) 的審查：預覽 (markdown) 與編輯，核准時送出最後的內容 (有改才送)

import { useEffect, useState } from "react";
import type { ApprovalView, ReplyView } from "../api/types";
import { Markdown } from "../lib/markdown";
import { replyDraft } from "../lib/reply";
import { useApi } from "../lib/useApi";
import { useDirtyClose } from "./DirtyClose";
import { Btn, Dialog, FormSkeleton, InfoTip, InlineError, Txt } from "./ui";

const HELP =
  "核准後，bot 會把內容回在原本的討論串。\n發出前會檢查秘密、清掉不安全的語法，再加上你設定的前後綴。\n開了 gitlab.mr.comment_draft 也會直接發出，不會存成 draft。\n預覽不顯示圖片與 HTML，只有 https 的連結能點。";

/** 回覆的目標 (`group/project!3`、`group/project#4`) */
export const replyTarget = (r: ReplyView) => `${r.project}${r.kind === "mr" ? "!" : "#"}${r.iid}`;

export function ReplyReview({
  a,
  busy,
  onClose,
  onApprove,
  onDeny,
}: {
  a: ApprovalView | null;
  busy: boolean;
  onClose: () => void;
  /** text：使用者編輯後的內容 (沒有編輯時 undefined) */
  onApprove: (a: ApprovalView, text: string | undefined) => void;
  onDeny: (a: ApprovalView) => void;
}) {
  const { data, error, initial, reload } = useApi<ReplyView>(a ? `/api/approvals/${a.id}/reply` : null);
  const [text, setText] = useState("");
  const [editing, setEditing] = useState(false);
  /** 按下的是拒絕 (轉圈只在按下的那顆) */
  const [denying, setDenying] = useState(false);
  useEffect(() => {
    if (data) setText(data.body);
    setEditing(false);
  }, [data]);
  const draft = data ? replyDraft(data.body, text) : null;
  const leave = useDirtyClose({ dirty: draft?.edited === true, title: "關閉審查", onClose });
  return (
    <>
    <Dialog open={a !== null} title="審查回覆" onClose={leave.close} wide>
      <div className="dialog-b reply-b">
        <InlineError error={error} onRetry={reload} />
        {initial && (
          <div aria-busy="true">
            <span className="sr-only">載入中</span>
            <FormSkeleton rows={3} />
          </div>
        )}
        {data && (
          <>
            <div className="reply-meta">
              <Txt value={data.agent} /> → <Txt value={replyTarget(data)} />
              <InfoTip id={`reply-help-${data.id}`} text={HELP} />
            </div>
            <div className="reply-tabs" role="group" aria-label="檢視">
              <button type="button" className={editing ? "btn" : "btn pri"} aria-pressed={!editing} onClick={() => setEditing(false)}>
                預覽
              </button>
              <button type="button" className={editing ? "btn pri" : "btn"} aria-pressed={editing} onClick={() => setEditing(true)}>
                編輯
              </button>
            </div>
            {editing && (
              <textarea className="mono reply-edit" aria-label="回覆內容" rows={12} value={text} spellCheck={false} onChange={(e) => setText(e.target.value)} />
            )}
            <Markdown className="reply-preview" source={draft?.text ?? data.body} />
            {draft?.error && <InlineError error={draft.error} />}
          </>
        )}
      </div>
      <div className="dialog-f">
        <Btn className="danger" busy={busy && denying} disabled={busy || !a} onClick={() => {
          setDenying(true);
          if (a) onDeny(a);
        }}>
          拒絕
        </Btn>
        <Btn success busy={busy && !denying} disabled={busy || !a || !data || draft?.error !== null} onClick={() => {
          setDenying(false);
          if (a && draft) onApprove(a, draft.edited ? draft.text : undefined);
        }}>
          {draft?.edited ? "核准編輯後的回覆" : "核准並發出"}
        </Btn>
      </div>
    </Dialog>
    {leave.ask}
    </>
  );
}

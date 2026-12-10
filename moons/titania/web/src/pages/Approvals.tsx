import { useMemo, useState } from "react";
import type { ApprovalView } from "../api/types";
import { Icon } from "../components/Icon";
import { ReplyReview } from "../components/ReplyReview";
import { POLL, useOverview } from "../components/OverviewContext";
import { Btn, Cmd, CmdBar, Confirm, Dot, Dropdown, Filters, LoadBar, MessageBar, PageTitle, Pager, SearchBox, Txt } from "../components/ui";
import { actionHint, actionLabel, approvalRisk, approvalTask, firstLines, RISK_TEXT } from "../lib/approvals";
import { formatRemaining, formatTime, query } from "../lib/format";
import { approvalLabel } from "../lib/labels";
import { matchText, useFilteredPage } from "../lib/paging";
import { clean } from "../lib/text";
import { useAction, useApi } from "../lib/useApi";
import { highRiskFacts, highRiskMessage, useDecide, type Verb } from "../lib/useDecide";

export type Scope = "pending" | "done";
const SCOPES = [
  { value: "pending" as Scope, label: "待核准" },
  { value: "done" as Scope, label: "已處理" },
];
const ALL = "";
/** 摘要預設顯示的行數 */
const SUMMARY_LINES = 5;

interface ApprovalFilter {
  scope: Scope;
  action: string;
  agent: string;
  q: string;
}

const matches = (a: ApprovalView, f: ApprovalFilter) =>
  (f.scope === "pending" ? a.status === "pending" : a.status !== "pending") &&
  (f.action === ALL || a.action === f.action) &&
  (f.agent === ALL || a.agent === f.agent) &&
  (matchText(a.action, f.q) || matchText(actionLabel(a.action), f.q) || matchText(a.summary, f.q) || matchText(a.agent, f.q) || (approvalTask(a.task_id) !== null && matchText(String(a.task_id), f.q)));

const expiresAt = (a: ApprovalView) => {
  const t = Date.parse(a.expires);
  return Number.isNaN(t) ? Number.MAX_SAFE_INTEGER : t;
};

/** 先到期的在前 */
export const byExpiry = (a: ApprovalView, b: ApprovalView) => expiresAt(a) - expiresAt(b) || a.id - b.id;

/** 新建立的在前 (id 遞增) */
export const byNewest = (a: ApprovalView, b: ApprovalView) => b.id - a.id;

/** 待核准：先到期的在前 (要先處理)；已處理：新的在前 */
export const approvalOrder = (scope: Scope) => (scope === "pending" ? byExpiry : byNewest);

const optionsOf = (values: string[], label: (v: string) => string = (v) => v) => [
  { value: ALL, label: "全部" },
  ...[...new Set(values)].sort().map((v) => ({ value: v, label: clean(label(v)) })),
];

/** 動作的名稱 (中文；不認得的照原樣) */
function ActionName({ action, className }: { action: string; className?: string }) {
  const hint = actionHint(action);
  return (
    <span className={className} title={hint}>
      {clean(actionLabel(action))}
    </span>
  );
}

/** Agent 與任務 (沒有任務時只有 Agent) */
function AgentTask({ a, link }: { a: ApprovalView; link: boolean }) {
  const task = approvalTask(a.task_id);
  return (
    <>
      <Txt value={a.agent} />
      {task !== null && (
        <>
          {" · "}
          {link ? <a href={`#/tasks?id=${task}`}>任務 #{task}</a> : <>任務 #{task}</>}
        </>
      )}
    </>
  );
}

/** 待核准的卡片：風險 (圖示與色調)、剩餘時間、Agent 與任務、摘要 (前 5 行，可展開)、拒絕與核准 */
function PendingCard({ a, busy, deciding, onDecide }: { a: ApprovalView; busy: boolean; deciding: Verb | null; onDecide: (v: Verb) => void }) {
  const [open, setOpen] = useState(false);
  const r = approvalRisk(a.action, a.summary);
  const { head, more } = firstLines(clean(a.summary), SUMMARY_LINES);
  return (
    <article className={`ap-card ap-${r.risk}`} aria-label={clean(actionLabel(a.action))}>
      <div className="ap-h">
        <span className="ap-ic" aria-hidden="true">
          <Icon name={r.icon} />
        </span>
        <h2>
          <ActionName action={a.action} />
        </h2>
        <span className={`ap-risk ap-risk-${r.risk}`}>{RISK_TEXT[r.risk]}</span>
        <span className="sp" />
        <span className="ap-left" title={formatTime(a.expires)}>
          剩餘 {formatRemaining(a.expires)}
        </span>
      </div>
      <div className="ap-meta">
        <AgentTask a={a} link /> · {r.reason}
        {r.untrusted && (
          <span className="tag warn ap-untrusted" title="內容來自不可信的使用者，請逐字檢查">
            ⚠ 不可信的內容
          </span>
        )}
      </div>
      <pre className={r.untrusted ? "pre ap-sum ap-sum-u" : "pre ap-sum"}>
        {r.untrusted && <span className="ap-u-mark">⚠ </span>}
        {open ? clean(a.summary) : head}
      </pre>
      {more && (
        <button type="button" className="linkbtn ap-more" aria-expanded={open} onClick={() => setOpen((v) => !v)}>
          {open ? "收合" : "展開"}
        </button>
      )}
      <div className="ap-f">
        <Btn className="danger" busy={deciding === "deny"} disabled={busy} onClick={() => onDecide("deny")}>
          拒絕
        </Btn>
        <Btn success busy={deciding === "approve"} disabled={busy} onClick={() => onDecide("approve")}>
          {a.action === "reply" ? "審查並核准" : "核准"}
        </Btn>
      </div>
    </article>
  );
}

/** 已處理：一行 */
function DoneLine({ a }: { a: ApprovalView }) {
  const l = approvalLabel(a.status);
  const r = approvalRisk(a.action, a.summary);
  return (
    <article className={`ap-line ap-${r.risk}`} aria-label={clean(actionLabel(a.action))}>
      <span className="ap-ic" aria-hidden="true">
        <Icon name={r.icon} size={14} />
      </span>
      <ActionName className="ap-line-a" action={a.action} />
      <Dot tone={l.tone}>{l.text}</Dot>
      <span className="dim">
        <AgentTask a={a} link={false} />
      </span>
      <span className="sp" />
      <span className="dim" title={`建立時間 ${formatTime(a.created)}`}>
        {formatTime(a.created, false)}
      </span>
    </article>
  );
}

export function Approvals() {
  const [scope, setScope] = useState<Scope>("pending");
  const [type, setType] = useState(ALL);
  const [agent, setAgent] = useState(ALL);
  const [q, setQ] = useState("");
  // 即時更新：CLI、其他分頁處理或到期的核准自動從清單消失
  const { data, error, initial, refreshing, reload } = useApi<ApprovalView[]>(`/api/approvals${query({ status: scope === "pending" ? "pending" : "all" })}`, { ...POLL, keep: true, keepKey: scope });
  const overview = useOverview();
  const action = useAction();
  const sorted = useMemo(() => (data ? [...data].sort(approvalOrder(scope)) : null), [data, scope]);
  const view = useFilteredPage(sorted, { scope, action: type, agent, q }, matches);
  const typeOptions = useMemo(() => optionsOf((data ?? []).map((a) => a.action), actionLabel), [data]);
  const agentOptions = useMemo(() => optionsOf((data ?? []).map((a) => a.agent)), [data]);
  // 防呆：高風險的核准先確認 (拒絕與中低風險直接送出)
  const [confirming, setConfirming] = useState<ApprovalView | null>(null);
  // 回覆 (propose_reply)：核准前一定先看過內容 (預覽、可編輯)
  const [reviewing, setReviewing] = useState<ApprovalView | null>(null);

  const refresh = () => {
    reload();
    overview.reload();
  };
  const { deciding, decide } = useDecide(action, refresh);

  return (
    <div className="page">
      <PageTitle icon="shield" title="核准" />
      <CmdBar>
        <Cmd icon="refresh" label="重新整理" onClick={refresh} busy={refreshing} />
      </CmdBar>
      <MessageBar error={action.error ?? error} notice={action.notice} onClose={action.error ? () => action.setError(null) : undefined} />
      <Filters>
        <Dropdown label="狀態" value={scope} options={SCOPES} onChange={setScope} />
        <Dropdown label="類型" value={type} options={typeOptions} onChange={setType} />
        <Dropdown label="Agent" value={agent} options={agentOptions} onChange={setAgent} />
        <SearchBox value={q} onChange={setQ} placeholder="關鍵字" />
      </Filters>
      <LoadBar on={refreshing && !initial} />
      <div className="page-body">
        <div className="ap-list" aria-busy={initial || undefined}>
          {initial && <span className="skel skel-line" aria-hidden="true" />}
          {!initial && view.rows.length === 0 && <div className="empty">沒有資料</div>}
          {view.rows.map((a) =>
            a.status === "pending" ? (
              <PendingCard
                key={a.id}
                a={a}
                busy={action.busy}
                deciding={deciding?.id === a.id ? deciding.verb : null}
                onDecide={(v) =>
                  v === "approve" && a.action === "reply" ? setReviewing(a) : v === "approve" && approvalRisk(a.action, a.summary).risk === "high" ? setConfirming(a) : void decide(a, v)
                }
              />
            ) : (
              <DoneLine key={a.id} a={a} />
            ),
          )}
        </div>
      </div>
      <Pager page={view.page} pages={view.pages} total={view.total} onPage={view.setPage} />
      <ReplyReview
        a={reviewing}
        busy={action.busy}
        onClose={() => setReviewing(null)}
        onApprove={(a, text) => void decide(a, "approve", text).then((ok) => ok && setReviewing(null))}
        onDeny={(a) => void decide(a, "deny").then((ok) => ok && setReviewing(null))}
      />
      <Confirm
        message={confirming ? highRiskMessage(confirming) : null}
        title="核准高風險的操作"
        confirmLabel="確認核准"
        danger
        facts={confirming ? highRiskFacts(confirming) : undefined}
        onCancel={() => setConfirming(null)}
        onConfirm={() => {
          const a = confirming;
          setConfirming(null);
          if (a) void decide(a, "approve");
        }}
      />
    </div>
  );
}

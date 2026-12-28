import { useHref, apiOn, type HostName, type OnHost, hostKey, HostTag, ItemScope, joinByTime, useHost, useMerged } from "../lib/hosts";
import { useEffect, useId, useMemo, useState } from "react";
import { ApiError } from "../api/client";
import type { ApprovalView, NoticeView, PendingItem } from "../api/types";
import { ApprovalLead, ApprovalLine, ApprovalSummary, approvalWarnings, Warnings } from "../components/ApprovalSummary";
import { ConfirmReminder } from "../components/ConfirmPanel";
import { unansweredFor, useConfirmations } from "../lib/confirmations";
import { DecideButtons } from "../components/DecideButtons";
import { Icon } from "../components/Icon";
import { FullReview, FullTextView } from "../components/FullReview";
import { ReplyReview } from "../components/ReplyReview";
import { POLL, useOverview } from "../components/OverviewContext";
import { Btn, Cmd, CmdBar, Confirm, Dot, activeCount, Dropdown, Filters, InfoTip, LoadBar, LoadFailed, MessageBar, PageTitle, Pager, SearchBox, Txt, When, type Fact } from "../components/ui";
import { actionHint, actionIcon, actionLabel, approvalRisk, approvalTask, groupByTask, listedApprovals, noticeStale, parentDueMs, RISK_TEXT, WITH_PARENT } from "../lib/approvals";
import { PackageInfo } from "../components/PackageInfo";
import { approvalLine, approveStep, batchable, needsReading, parseApproval } from "../lib/approvalText";
import { isDismissed, noticesShown, setDismissed, useDismissed } from "../lib/alerts";
import { noticeTo } from "../lib/notify";
import { addSeen, closedNotices, closeNotices, hasNotice, openNotices, seenNotices, topNotices, usePageVisible } from "../lib/notices";
import { noticeText } from "../lib/coreText";
import { APPROVAL_QUERY, type ApprovalQuery } from "../lib/router";
import { APPROVAL_WARN_S, secondsUntil } from "../lib/board";
import { formatRemaining, formatTime, parseIso, query } from "../lib/format";
import { approvalLabel } from "../lib/labels";
import { matchText, PAGE_SIZES, useFilteredPage } from "../lib/paging";
import { useTick } from "../lib/stamp";
import { clean } from "../lib/text";
import { useAction } from "../lib/useApi";
import { useRowGuard } from "../lib/useRowGuard";
import { decidingOf, highRiskFacts, highRiskMessage, useDecide, type Verb } from "../lib/useDecide";

export type Scope = "pending" | "done";
const SCOPES = [
  { value: "pending" as Scope, label: "待核准" },
  { value: "done" as Scope, label: "已處理" },
];
const ALL = "";

interface ApprovalFilter {
  scope: Scope;
  action: string;
  agent: string;
  q: string;
}

/** 關鍵字另認 `#<編號>` (其他頁連到某一筆) */
const matches = (a: ApprovalView, f: ApprovalFilter) =>
  (f.scope === "pending" ? a.status === "pending" : a.status !== "pending") &&
  (f.action === ALL || a.action === f.action) &&
  (f.agent === ALL || a.agent === f.agent) &&
  (f.q.trim() === `#${a.id}` || matchText(a.action, f.q) || matchText(actionLabel(a.action), f.q) || matchText(a.summary, f.q) || matchText(approvalLine(a), f.q) || matchText(a.agent, f.q) || (approvalTask(a.task_id) !== null && matchText(String(a.task_id), f.q)));

const expiresAt = (a: ApprovalView) => {
  const t = Date.parse(a.expires);
  return Number.isNaN(t) ? Number.MAX_SAFE_INTEGER : t;
};

/** 先到期的在前 */
export const byExpiry = (a: ApprovalView, b: ApprovalView) => expiresAt(a) - expiresAt(b) || a.id - b.id;

/** 新建立的在前 (同一台的 id 遞增) */
export const byNewest = (a: OnHost<ApprovalView>, b: OnHost<ApprovalView>) => (a.host === b.host ? b.id - a.id : Date.parse(b.created) - Date.parse(a.created));

/** 排序：到期 (待核准的預設)、建立時間 (新的在前；已處理的預設)、狀態、Agent；相同時新的在前 */
export type ApprovalSort = "expiry" | "created" | "status" | "agent";
const STATUS_RANK: Record<string, number> = { approved: 0, denied: 1, used: 2, expired: 3 };
const statusRank = (a: ApprovalView) => (Object.hasOwn(STATUS_RANK, a.status) ? STATUS_RANK[a.status]! : 9);
export function approvalSorter(k: ApprovalSort): (a: ApprovalView, b: ApprovalView) => number {
  switch (k) {
    case "expiry":
      return byExpiry;
    case "created":
      return byNewest;
    case "status":
      return (a, b) => statusRank(a) - statusRank(b) || byNewest(a, b);
    case "agent":
      return (a, b) => a.agent.localeCompare(b.agent, "en", { numeric: true }) || byNewest(a, b);
  }
}
const SORTS: Record<Scope, { value: ApprovalSort; label: string }[]> = {
  pending: [
    { value: "expiry", label: "先到期" },
    { value: "created", label: "建立時間" },
    { value: "agent", label: "Agent" },
  ],
  done: [
    { value: "created", label: "建立時間" },
    { value: "status", label: "狀態" },
    { value: "agent", label: "Agent" },
  ],
};
/** 這個範圍可用的排序 (換範圍時不可用的回到預設) */
export const sortFor = (scope: Scope, k: ApprovalSort | null): ApprovalSort => (k !== null && SORTS[scope].some((o) => o.value === k) ? k : SORTS[scope][0]!.value);

/** 過了生效時間還沒處理：再等這麼久後不再顯示倒數 (Thread 的回合已結束等，留給你決定) */
const PARENT_GRACE_MS = 5_000;

/** 主對話已核准、還沒生效的核准：id → 剩餘秒數 (0：即將生效) */
export function scheduledApprovals(notices: readonly NoticeView[], now: number): Map<number, number> {
  const out = new Map<number, number>();
  const seen = new Set<number>();
  for (const n of notices) {
    // 同一筆的「拒絕」通知不會是 pending
    if (n.kind !== "parent" || n.approval_status !== "pending" || n.approval_id === undefined || seen.has(n.approval_id)) continue;
    // 同一筆依最新的一則 (新的在前；等待時間調長時 core 會再發一則)
    seen.add(n.approval_id);
    const due = parentDueMs(n, now);
    if (due === null || due - now <= -PARENT_GRACE_MS) continue;
    // 瀏覽器的時鐘較慢時不超過整段等待的時間
    const left = Math.min(due - now, due - (parseIso(n.created) ?? now));
    out.set(n.approval_id, Math.max(0, Math.ceil(left / 1000)));
  }
  return out;
}

/** 各台分開算 (編號會相同)，以 hostKey 為 key */
function scheduledByHost(notices: readonly OnHost<NoticeView>[], now: number): Map<string, number> {
  const hosts = new Set(notices.map((n) => n.host));
  return new Map([...hosts].flatMap((h) => [...scheduledApprovals(notices.filter((n) => n.host === h), now)].map(([id, left]) => [hostKey(h, id), left] as const)));
}

const effectText = (left: number) => (left > 0 ? `${left} 秒後生效` : "即將生效");

/** 決定者 (core 的 `decided_by`)；逾期等沒有人決定的為 null */
export function decidedText(by: string | null | undefined): string | null {
  if (by === "user") return "由你決定";
  if (by === "auto") return "自動 (權限模式)";
  return by?.startsWith("agent:") ? `主對話 ${clean(by.slice(6))}` : null;
}

/** 剩餘時間重算的間隔 (同總覽的卡片) */
const TICK_MS = 15_000;

/** 篩選的選項：資料中有的值，加上目前選的 (它的最後一筆處理完後，篩選框仍看得出選了什麼) */
export const optionsOf = (values: readonly string[], current: string, label: (v: string) => string = (v) => v) => [
  { value: ALL, label: "全部" },
  ...[...new Set(current === ALL ? values : [...values, current])].sort().map((v) => ({ value: v, label: clean(label(v)) })),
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
function AgentTask({ a, link }: { a: OnHost<ApprovalView>; link: boolean }) {
  const href = useHref();
  const task = approvalTask(a.task_id);
  return (
    <>
      <Txt value={a.agent} />
      {task !== null && (
        <>
          {" · "}
          {link ? <a href={href({ page: "tasks", id: task })}>任務 #{task}</a> : <>任務 #{task}</>}
        </>
      )}{" "}
      <HostTag host={a.host} />
    </>
  );
}

/** 待核准的卡片：標題列 (風險、要做什麼與 ⓘ、Agent 與任務、剩餘時間)、內容與警告、拒絕與核准 */
/** paused：剛補到這個位置，按鈕先停用 (連按兩下不會處理到它) */
function PendingCard({ a, now, scheduled, busy, paused, deciding, onDecide }: { a: OnHost<ApprovalView>; now: number; scheduled?: number; busy: boolean; paused: boolean; deciding: Verb | null; onDecide: (v: Verb) => void }) {
  const r = approvalRisk(a.action, a.summary);
  const left = secondsUntil(a.expires, now);
  const waiting = unansweredFor(useConfirmations(), a);
  const p = parseApproval(a);
  // 推送：標題與警告已寫出 force push 與這一筆的原因，這裡只說明推送的後果
  const push = a.action === "push ci" && p !== null;
  const help = [push ? approvalRisk(a.action).reason : r.reason, push ? undefined : actionHint(a.action), p?.help, `${formatTime(a.expires).slice(5, 16)} 前沒處理就失效。`]
    .filter((x) => x !== undefined)
    .map(clean)
    .join("\n");
  const warnings = [...(r.untrusted ? ["內容是不受信任的人寫的，請逐字看過"] : []), ...approvalWarnings(a)];
  return (
    <article className={`ap-card ap-${r.risk}`} aria-label={clean(actionLabel(a.action))} data-row={hostKey(a.host, a.id)}>
      <div className="ap-h">
        <span className={`ap-risk ap-risk-${r.risk}`}>{RISK_TEXT[r.risk]}</span>
        <div className="ap-t">
          <h2 tabIndex={-1} data-row-focus="">
            {p === null ? clean(actionLabel(a.action)) : <ApprovalLead p={p} />}
          </h2>
          <InfoTip id={`ap-help-${a.host ?? ""}-${a.id}`} text={help} />
        </div>
        <span className="sp" />
        <span className="ap-meta">
          <AgentTask a={a} link />
        </span>
        <span className={left !== null && left < APPROVAL_WARN_S ? "ap-left warn" : "ap-left"} title={formatTime(a.expires)}>
          剩餘 {formatRemaining(a.expires, now)}
        </span>
      </div>
      {a.with_parent && (
        <div className="ap-sched">
          <Icon name="clock" size={14} />
          <span>{WITH_PARENT}</span>
        </div>
      )}
      {scheduled !== undefined && (
        <div className="ap-sched">
          <Icon name="clock" size={14} />
          <span>主對話已核准，{effectText(scheduled)}</span>
          <Btn className="danger sm" disabled={busy} onClick={() => onDecide("deny")}>
            取消
          </Btn>
        </div>
      )}
      <div className="ap-c">
        <ApprovalSummary a={a} card />
        {p?.pkg !== undefined && <PackageInfo eco={p.pkg.eco} name={p.pkg.name} />}
        <ConfirmReminder items={waiting} />
        <Warnings list={warnings} />
      </div>
      <div className="ap-f">
        <DecideButtons label={a.action === "reply" ? "審查並核准" : needsReading(a) ? "看全文後核准" : r.risk === "high" ? "核准…" : "核准"} high={r.risk === "high"} deciding={deciding} paused={paused} disabled={busy} onDecide={onDecide} />
      </div>
    </article>
  );
}

/** 已處理：一行，附一行的說明，可展開全文 */
function DoneLine({ a }: { a: OnHost<ApprovalView> }) {
  const l = approvalLabel(a.status);
  const r = approvalRisk(a.action, a.summary);
  const line = clean(approvalLine(a));
  const [open, setOpen] = useState(false);
  const body = useId();
  return (
    <article className={`ap-line ap-${r.risk}`} aria-label={clean(actionLabel(a.action))}>
      <span className="ap-ic" aria-hidden="true">
        <Icon name={actionIcon(a.action, a.summary)} size={14} />
      </span>
      <ActionName className="ap-line-a" action={a.action} />
      <Dot tone={l.tone}>{l.text}</Dot>
      <span className="dim">
        <AgentTask a={a} link={false} />
        {decidedText(a.decided_by) !== null && <> · {decidedText(a.decided_by)}</>}
      </span>
      {line.trim() === "" ? (
        <span className="sp" />
      ) : (
        <button type="button" className="ap-line-s" aria-expanded={open} aria-controls={open ? body : undefined} onClick={() => setOpen(!open)} title={open ? "收合" : "展開全文"}>
          <span className="ellipsis">{open ? "摘要" : line}</span>
          <Icon name={open ? "up" : "down"} size={12} />
        </button>
      )}
      <When className="dim" ts={a.created} />
      {open && (
        <div className="ap-line-b" id={body}>
          <ApprovalSummary a={a} full />
          {a.partial && <FullTextView a={a} />}
        </div>
      )}
    </article>
  );
}

const NOTICE_KIND: Record<string, string> = {
  action: "通知",
  rule: "通知",
  parent: "主對話核准",
  grant: "已允許",
  secret: "擋下秘密",
  key_shape: "Push 含 key 形狀",
  static_scan: "自動掃描",
  packages: "套件檢查",
  draft: "Draft 留言",
  dispatch: "批次分派暫停",
  dispatch_dropped: "批次分派未開始",
  schedule: "排程",
  wake: "喚醒",
  secret_allowed: "Push 含已設定的秘密",
  held: "等容器",
  background: "停止背景工作",
  secret_pushed: "秘密已推送 (要換掉)",
  agent: "Agent 通知",
  claude_review: "設定待檢視",
  tuned: "Agent 改設定",
  flow_edit: "Agent 改流程",
};

/** 最近的通知：權限模式 notify 的動作與規則、主對話代核准 (等待期間可取消)、暫時允許 */
function Notices({ data, scheduled, action, onChange }: { data: OnHost<NoticeView>[] | null; scheduled: ReadonlyMap<string, number>; action: ReturnType<typeof useAction>; onChange: () => void }) {
  const pageHost = useHost();
  const href = useHref();
  // 看過了：待處理 (鈴鐺) 的通知項目不再列
  const pending = useMerged<PendingItem>("/api/pending", { ...POLL, keep: true }).data;
  const [dismissed, saveDismissed] = useDismissed();
  const [all, setAll] = useState(false);
  const now = useTick(5_000);
  const [closed, setClosed] = closedNotices.use();
  // 還能取消的主對話核准不能關 (倒數結束前要看得到)
  const due = (n: OnHost<NoticeView>) => (n.approval_id === undefined ? undefined : scheduled.get(hostKey(n.host, n.approval_id)));
  const canClose = (n: OnHost<NoticeView>) => due(n) === undefined;
  const list = openNotices(data ?? [], closed, canClose);
  const top = topNotices(list);
  const rows = all ? list : list.filter((n) => top.has(n));
  // 顯示過的記下來：收合的與分頁在背景時的還沒看到，不算
  const visible = usePageVisible();
  const [seenRaw, setSeen] = seenNotices.use();
  const seenNow = data && visible ? addSeen(seenRaw, [...rows, ...data.filter((n) => !list.includes(n))]) : seenRaw;
  useEffect(() => {
    if (seenNow !== seenRaw) setSeen(seenNow);
  }, [seenNow, seenRaw]);
  const seen = hasNotice(seenNow);
  // 鈴鐺的項目依主機分開
  const shownKeys = [...new Set((pending ?? []).map((p) => p.host))]
    .flatMap((h) => {
      const [p, d] = [pending!.filter((x) => x.host === h), data?.filter((x) => x.host === h) ?? null];
      return [noticesShown(p, d, seen), noticesShown(p, d, seen, "agent_notices")].flatMap((k) => (k === null ? [] : [hostKey(h ?? pageHost, k)]));
    })
    .join("\n");
  useEffect(() => {
    const fresh = shownKeys.split("\n").filter((k) => k !== "" && !isDismissed(dismissed, k));
    if (fresh.length > 0) saveDismissed(fresh.reduce((d, k) => setDismissed(d, k, Date.now()), dismissed));
  }, [shownKeys]);
  if (!data || list.length === 0) return null;
  const close = (rows: readonly OnHost<NoticeView>[]) => setClosed(closeNotices(closed, data, rows));
  const closable = list.filter(canClose);
  const cancel = (id: number, host: HostName) =>
    void action
      .run(() => apiOn(host)(`/api/approvals/${id}/deny`, { method: "POST", body: {} }), `已取消核准 #${id}`)
      .then(onChange);
  return (
    <section className="ap-notices" aria-label="通知">
      <div className="ap-notices-h">
        <h2 className="ap-group-h">通知</h2>
        {closable.length > 0 && (
          <button type="button" className="linkbtn" onClick={() => close(closable)}>
            全部清除
          </button>
        )}
      </div>
      {rows.map((n) => (
        <article key={hostKey(n.host, n.id)} className="ap-line">
          <span className="tag">{NOTICE_KIND[n.kind] ?? n.kind}</span>
          <span className="ap-line-a">{clean(n.kind === "agent" ? `${n.agent}：${n.text}` : noticeText(n.text, n.kind))}</span>
          {n.untrusted && <span className="tag warn">不受信任</span>}
          <HostTag host={n.host} />
          <span className="sp" />
          {n.kind === "agent" && n.chat && <a href={noticeTo(n, href)}>開啟對話</a>}
          {n.kind === "lobby" && <a href={noticeTo(n, href)}>開啟大廳</a>}
          {n.kind === "claude_review" && <a href={noticeTo(n, href)}>檢視</a>}
          {n.kind === "flow_edit" && <a href={href({ page: "flows", open: null, ...(n.host === undefined ? {} : { host: n.host }) })}>開啟流程</a>}
          {n.kind === "tuned" && <a href={noticeTo(n, href)}>開啟 Agent</a>}
          {due(n) === undefined && noticeStale(n, now) && <span className="dim">沒有自動核准，請自行決定</span>}
          {n.kind === "parent" && due(n) !== undefined && (
            <>
              <span className="ap-left warn">{effectText(due(n)!)}</span>
              <Btn className="danger" disabled={action.busy} onClick={() => cancel(n.approval_id!, n.host ?? pageHost)}>
                取消
              </Btn>
            </>
          )}
          <When className="dim" ts={n.created} />
          {canClose(n) && (
            <button type="button" className="ap-close" aria-label="關閉這則通知" title="關閉" onClick={() => close([n])}>
              <Icon name="x" size={14} />
            </button>
          )}
        </article>
      ))}
      {list.length > top.size && (
        <button type="button" className="linkbtn" onClick={() => setAll((v) => !v)}>
          {all ? "收合" : `全部 ${list.length} 則`}
        </button>
      )}
    </section>
  );
}

/** side：在對話頁的右分割 (不顯示頁首，篩選不寫進網址) */
export function Approvals({ filter = APPROVAL_QUERY, side = false }: { filter?: ApprovalQuery; side?: boolean }) {
  const pageHost = useHost();
  const href = useHref();
  const [scope, setScope] = useState<Scope>(filter.status);
  const [type, setType] = useState(filter.kind);
  const [agent, setAgent] = useState(filter.agent);
  const [q, setQ] = useState(filter.q);
  // 網址換了 (導覽、上一頁：每次 hashchange 都是新的 filter 物件) 時以網址的篩選為準
  const [lastFilter, setLastFilter] = useState(filter);
  if (filter !== lastFilter) {
    setLastFilter(filter);
    setScope(filter.status);
    setType(filter.kind);
    setAgent(filter.agent);
    setQ(filter.q);
  }
  // 篩選寫進網址 (不加入上一頁的紀錄、不觸發換頁)：重新整理或分享連結後還在。
  // 只在使用者改篩選時寫：effect 寫的話，可能蓋掉剛換掉、還沒觸發 hashchange 的網址
  const set = (patch: Partial<ApprovalQuery>) => {
    const f = { status: scope, kind: type, agent, q, ...patch };
    if (patch.status !== undefined) setScope(patch.status);
    if (patch.kind !== undefined) setType(patch.kind);
    if (patch.agent !== undefined) setAgent(patch.agent);
    if (patch.q !== undefined) setQ(patch.q);
    const h = href({ page: "approvals", filter: { ...f, q: f.q.trim() === "" ? "" : f.q } });
    if (!side && window.location.hash !== h) window.history.replaceState(window.history.state, "", h);
  };
  // 即時更新：CLI、其他分頁處理或到期的核准自動從清單消失
  const { data: all, error, initial, refreshing, reload } = useMerged<ApprovalView>(`/api/approvals${query({ status: scope === "pending" ? "pending" : "all" })}`, { ...POLL, keep: true, keepKey: scope });
  const data = useMemo(() => all && listedApprovals(all, q), [all, q]);
  const overview = useOverview();
  const action = useAction();
  const [sortPick, setSort] = useState<ApprovalSort | null>(null);
  const sortKey = sortFor(scope, sortPick);
  const sorted = useMemo(() => (data ? [...data].sort(approvalSorter(sortKey)) : null), [data, sortKey]);
  const view = useFilteredPage(sorted, { scope, action: type, agent, q }, matches);
  const typeOptions = useMemo(() => optionsOf((data ?? []).map((a) => a.action), type, actionLabel), [data, type]);
  const agentOptions = useMemo(() => optionsOf((data ?? []).map((a) => a.agent), agent), [data, agent]);
  const notices = useMerged<NoticeView>(scope === "pending" ? "/api/notices" : null, { ...POLL, keep: true }, joinByTime((n) => Date.parse(n.created)));
  // 有主對話剛核准的：每秒倒數
  const [counting, setCounting] = useState(false);
  const now = useTick(counting ? 1000 : TICK_MS);
  const scheduled = scheduledByHost(notices.data ?? [], Math.max(now, Date.now()));
  if (counting !== scheduled.size > 0) setCounting(scheduled.size > 0);
  const filtered = type !== ALL || agent !== ALL || q.trim() !== "";
  // 防呆：高風險的核准先確認 (拒絕與中低風險直接送出)
  const [confirming, setConfirming] = useState<OnHost<ApprovalView> | null>(null);
  // 回覆 (propose_reply)：核准前一定先看過內容 (預覽、可編輯)
  const [reviewing, setReviewing] = useState<OnHost<ApprovalView> | null>(null);
  // 摘要沒有列出全部的：核准前先看全文
  const [reading, setReading] = useState<OnHost<ApprovalView> | null>(null);

  const refresh = () => {
    reload();
    overview.reload();
  };
  const confirmations = useConfirmations();
  const { deciding, decide, link } = useDecide(action, refresh);
  // 一次核准：這一頁列出的，按下當時的那幾筆 (之後才出現的不算)，確認時再列一次
  const batch = scope === "pending" ? batchable(view.rows, (a) => scheduled.has(hostKey(a.host, a.id))) : [];
  const [approving, setApproving] = useState<OnHost<ApprovalView>[] | null>(null);
  const approveAll = async (list: OnHost<ApprovalView>[]) => {
    let done = 0;
    const failed: string[] = [];
    await action.run(async () => {
      for (const a of list) {
        try {
          await apiOn(a.host ?? pageHost)(`/api/approvals/${a.id}/approve`, { method: "POST", body: {} });
          done++;
        } catch (e) {
          failed.push(`#${hostKey(a.host, a.id)} ${e instanceof ApiError ? e.message : "請求失敗"}`);
        }
      }
    });
    if (failed.length > 0) action.setError(`已核准 ${done} 筆，${failed.length} 筆失敗：${failed.join("；")}`);
    else action.setNotice(`已核准 ${done} 筆`);
    refresh();
  };
  // 待核准：同一個任務的多個核准放在一組
  const groups = scope === "pending" ? groupByTask(view.rows) : [];
  const { paused, box } = useRowGuard(groups.flatMap((g) => g.items.map((a) => hostKey(a.host, a.id))));

  return (
    <div className={side ? "ap-side" : "page"}>
      {!side && <PageTitle title="核准" />}
      {!side && (
        <CmdBar>
          <Cmd icon="refresh" label="重新整理" onClick={refresh} busy={refreshing} />
        </CmdBar>
      )}
      <MessageBar error={action.error ?? error} notice={action.notice} link={link} onClose={action.error ? () => action.setError(null) : undefined} />
      <Filters active={activeCount([[scope, "pending"], [type, ALL], [agent, ALL], [q, ""]])}>
        <Dropdown label="狀態" value={scope} options={SCOPES} onChange={(v) => set({ status: v })} />
        <Dropdown label="類型" value={type} options={typeOptions} onChange={(v) => set({ kind: v })} />
        <Dropdown label="Agent" value={agent} options={agentOptions} onChange={(v) => set({ agent: v })} />
        <SearchBox value={q} onChange={(v) => set({ q: v })} placeholder="關鍵字" />
        <Dropdown label="排序" value={sortKey} options={SORTS[scope]} onChange={setSort} />
      </Filters>
      <LoadBar on={refreshing && !initial} />
      <div className="page-body">
        {scope === "pending" && <Notices data={notices.data} scheduled={scheduled} action={action} onChange={refresh} />}
        <div className="ap-list" aria-busy={initial || undefined} aria-label={scope === "pending" ? "待核准" : "已處理"} role="group" tabIndex={-1} {...box}>
          {initial && <span className="skel skel-line" aria-hidden="true" />}
          {!initial && view.rows.length === 0 && (
            <div className="empty">
              {data === null && error !== null ? (
                <LoadFailed error={error} onRetry={reload} />
              ) : filtered ? (
                <>
                  沒有符合的項目
                  <span className="empty-act">
                    <Btn onClick={() => set({ kind: ALL, agent: ALL, q: "" })}>清除篩選</Btn>
                  </span>
                </>
              ) : (
                "沒有資料"
              )}
            </div>
          )}
          {batch.length > 1 && (
            <div className="ap-batch">
              <Btn disabled={action.busy} onClick={() => setApproving(batch)}>
                核准這 {batch.length} 筆…
              </Btn>
              {batch.length < view.rows.length && <InfoTip id="ap-batch-help" text="不含高風險、回覆、要先看全文的，以及主對話正在代你核准的。" />}
            </div>
          )}
          {scope === "done" && view.rows.map((a) => (
            <ItemScope key={hostKey(a.host, a.id)} of={a}>
              <DoneLine a={a} />
            </ItemScope>
          ))}
          {groups.map((g) => {
            const cards = g.items.map((a) => (
              <ItemScope key={hostKey(a.host, a.id)} of={a}>
                <PendingCard
                  a={a}
                  now={now}
                  scheduled={scheduled.get(hostKey(a.host, a.id))}
                  busy={action.busy}
                  paused={paused}
                  deciding={decidingOf(deciding, a)}
                  onDecide={(v) => {
                    const step = v === "deny" ? "send" : approveStep(a, false);
                    if (step === "reply") setReviewing(a);
                    else if (step === "read") setReading(a);
                    else if (step === "confirm") setConfirming(a);
                    else void decide(a, v);
                  }}
                />
              </ItemScope>
            ));
            if (g.items.length === 1) return cards[0];
            return (
              <section key={`t${hostKey(g.items[0]!.host, g.task ?? 0)}`} className="ap-group" aria-label={`任務 #${g.task} 的核准`}>
                <h2 className="ap-group-h">
                  <a href={href({ page: "tasks", id: g.task, host: g.items[0]!.host })}>任務 #{g.task}</a>
                  <span className="dim">
                    <Txt value={[...new Set(g.items.map((a) => a.agent))].join("、")} />
                  </span>
                  <HostTag host={g.items[0]!.host} />
                  <span className="ag-h-n">{g.items.length}</span>
                </h2>
                {cards}
              </section>
            );
          })}
        </div>
        {/* 分頁列跟在卡片後面 (不貼在視窗底部)；只有一頁時不顯示 */}
        {(scope === "done" || view.pages > 1 || view.total > PAGE_SIZES[0]) && <Pager page={view.page} pages={view.pages} total={view.total} onPage={view.setPage} />}
      </div>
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
        message={approving ? `要核准下面 ${approving.length} 筆嗎？` : null}
        title="一次核准多筆"
        confirmLabel={`核准 ${approving?.length ?? 0} 筆`}
        facts={approving?.map((a): Fact => [`#${hostKey(a.host, a.id)} ${clean(actionLabel(a.action))}`, <ApprovalLine a={a} />])}
        onCancel={() => setApproving(null)}
        onConfirm={() => {
          const list = approving;
          setApproving(null);
          if (list) void approveAll(list);
        }}
      />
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
    </div>
  );
}

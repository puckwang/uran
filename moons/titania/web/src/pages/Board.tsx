// 看板 (#/board)：上方的狀態列 (等待中、處理中、待核准、已完成、已失敗) 與卡片的最小寬度；處理序列 (執行中一個 session 一張，接著等待中的任務)；下方的最近完成。
// 只在需要處理的卡片上就地核准、拒絕、取消；點任務在看板右側開任務面板 (#/board?task=<id>)，其他操作在那裡

import { useEffect, useMemo, useRef, useState } from "react";
import { api } from "../api/client";
import type { AgentView, ApprovalView, AutoStatusView, RunUsage, TaskOrigin } from "../api/types";
import { POLL, useOverview } from "../components/OverviewContext";
import { Btn, Confirm, LoadBar, MessageBar, PageTitle, Txt } from "../components/ui";
import { actionLabel, approvalRisk, firstLines } from "../lib/approvals";
import { ago, APPROVAL_WARN_S, buildBoard, compactCount, earliest, keepOrder, originText, secondsUntil, workerName, type Counts, type DoneItem, type Ticket } from "../lib/board";
import { applyCardMin, CARD_MAX, CARD_MIN, CARD_STEP, useCardMin } from "../lib/cardWidth";
import { go, href } from "../lib/router";
import { safeLink, TaskPanel } from "./Tasks";
import { formatHm, formatTime } from "../lib/format";
import { formatDuration } from "../lib/usage";
import { clean } from "../lib/text";
import { useAction, useApi } from "../lib/useApi";
import { highRiskFacts, highRiskMessage, useDecide, type Verb } from "../lib/useDecide";

/** 計時的更新間隔 */
const TICK_MS = 15_000;

type Pending = { kind: "approve"; a: ApprovalView } | { kind: "cancel"; id: number; title: string | null };

/** 任務連結：#id 標題 (在看板右側開任務面板：取消、轉移、重新排入都在那裡) */
function TaskRef({ id, title }: { id: number; title: string | null }) {
  return (
    <a className="bd-task" href={href({ page: "board", task: id })} title={title ? clean(title) : undefined}>
      <b>#{id}</b> {title ? <Txt value={title} /> : null}
    </a>
  );
}

/** 上方的狀態列：依流程排列 (等待 → 處理 → 待核准 → 完成 / 失敗)；0 的項目淡化 */
const STATES: { key: keyof Counts; label: string; tone: string; href?: string; title?: string }[] = [
  { key: "waiting", label: "等待中", tone: "wait", href: "#/auto", title: "Auto 等待中的任務 (處理序列最後；完整清單在 Auto 頁)" },
  { key: "running", label: "處理中", tone: "run" },
  { key: "approvals", label: "待核准", tone: "ask", href: "#/approvals" },
  { key: "done", label: "已完成", tone: "ok", title: "今天成功結束的執行" },
  { key: "failed", label: "已失敗", tone: "bad", title: "今天沒有成功結束的執行 (失敗、取消、重新排入、daemon 停止)" },
];

function StateBar({ counts }: { counts: Counts }) {
  return (
    <ul className="bd-states" aria-label="狀態">
      {STATES.map((s) => {
        const n = counts[s.key];
        const body = (
          <>
            <i className={`bd-dot ${s.tone}`} aria-hidden="true" />
            {s.label} <b>{n}</b>
          </>
        );
        return (
          <li key={s.key} className={n === 0 ? "bd-state zero" : "bd-state"} title={s.title}>
            {s.href ? <a href={s.href}>{body}</a> : body}
          </li>
        );
      })}
    </ul>
  );
}

interface TicketActions {
  busy: boolean;
  deciding: { id: number; verb: Verb } | null;
  onDecide: (a: ApprovalView, v: Verb) => void;
  onCancel: (id: number, title: string | null) => void;
}

/** 卡片頭的狀態：● 執行中 (藍)、○ 等待中；需要處理的卡片看底部的標籤 */
function TicketState({ t }: { t: Ticket }) {
  if (t.wait) {
    return (
      <span className="bd-tk-t">
        <i className="bd-dot wait" aria-hidden="true" /> 等待中
      </span>
    );
  }
  if (!t.timer) return null;
  return (
    <span className={t.timer.warn ? "bd-tk-t warn" : "bd-tk-t"}>
      <i className="bd-dot run" aria-hidden="true" /> 執行中 {formatDuration(t.timer.elapsed)}
      {t.timer.overtime ? " · 超時" : ""}
      {!t.timer.overtime && <span className="sr-only">，剩餘 {formatDuration(t.timer.left)}</span>}
    </span>
  );
}

/** 來源：類型與 GitLab 的 project!iid (只開 https 的 GitLab 網址) */
function OriginLine({ o }: { o: TaskOrigin | null }) {
  if (!o) return null;
  const { kind, ref } = originText(o);
  const link = safeLink(o.url);
  return (
    <div className="bd-meta">
      <span className="bd-kind">{kind}</span>
      {ref !== null &&
        (link ? (
          <a className="bd-ref" href={link} target="_blank" rel="noopener noreferrer" title="在 GitLab 開啟">
            <Txt value={ref} />
          </a>
        ) : (
          <Txt className="bd-ref" value={ref} />
        ))}
    </div>
  );
}

/** 用量：tool 次數 (失敗)、token 輸入 / 輸出 (hook 回報，僅供參考) */
function UsageLine({ u }: { u: RunUsage | null }) {
  if (!u) return null;
  return (
    <div className="bd-meta dim" title="hook 回報的用量，agent 可以偽造或不送，僅供參考">
      <span>
        tool {u.tools}
        {u.failures > 0 && <span className="c-bad">（失敗 {u.failures}）</span>}
      </span>
      <span>
        token {compactCount(u.input_tokens)} / {compactCount(u.output_tokens)}
      </span>
    </div>
  );
}

/** 最新動作：最後使用的 tool 與多久以前 */
function LastAction({ u, now }: { u: RunUsage | null; now: number }) {
  if (!u?.last_tool) return null;
  return (
    <div className="bd-meta">
      <span className="dim">最後</span>
      <span className="mono bd-last" title={clean(u.last_tool)}>
        <Txt value={u.last_tool} />
      </span>
      {u.last_ms !== null && <span className="dim">{ago(Math.max(0, Math.floor((now - u.last_ms) / 1000)))}</span>}
    </div>
  );
}

function TicketCard({ t, act, now, known }: { t: Ticket; act: TicketActions; now: number; known: ReadonlySet<string> }) {
  const cls = t.stuck ? "bd-tk bad" : t.approvals.length > 0 ? "bd-tk wait" : t.wait ? "bd-tk queued" : "bd-tk";
  // 一張卡片只處理最先到期的一筆待核准，其他的到核准頁 (卡片不因多筆而變高)
  const a = earliest(t.approvals);
  const more = t.approvals.length - 1;
  const summary = a ? firstLines(clean(a.summary), 1).head : "";
  const name = t.agent === null ? "未分派" : workerName(t.agent, t.slot);
  return (
    <article className={cls} aria-label={`${name}${t.taskId !== null ? ` 任務 #${t.taskId}` : ""}`}>
      <header>
        {t.agent === null ? (
          <span className="bd-tk-a none">未分派</span>
        ) : known.has(t.agent) ? (
          <a className="bd-tk-a" href={`#/agents/${encodeURIComponent(t.agent)}`} title={t.session ? `${clean(t.agent)} · session ${t.session}` : clean(t.agent)}>
            <Txt value={name} />
          </a>
        ) : (
          <span className="bd-tk-a" title={`${clean(t.agent)} (已移除)`}>
            <Txt value={name} />
          </span>
        )}
        <TicketState t={t} />
      </header>
      <svg className="bd-tk-bar" viewBox="0 0 100 3" preserveAspectRatio="none" aria-hidden="true">
        {t.timer && <rect className={t.timer.warn ? "warn" : undefined} x={0} y={0} width={Math.round(t.timer.ratio * 100)} height={3} />}
      </svg>
      <div className="bd-tk-b">{t.taskId !== null ? <TaskRef id={t.taskId} title={t.title ?? (t.timer ? null : summary)} /> : <Txt value={summary} />}</div>
      <OriginLine o={t.origin} />
      {t.timer && t.startedMs !== null && (
        <div className="bd-meta dim">
          <span>開始 {formatHm(new Date(t.startedMs))}</span>
          <span className={t.timer.warn ? "c-warn" : undefined}>{t.timer.overtime ? "已超時" : `剩 ${formatDuration(t.timer.left)}`}</span>
        </div>
      )}
      <LastAction u={t.usage} now={now} />
      <UsageLine u={t.usage} />
      {t.wait?.text && (
        <footer>
          <Txt className={t.wait.attention ? "bd-tk-why warn" : "bd-tk-why"} value={t.wait.text} />
        </footer>
      )}
      {t.stuck && (
        <footer>
          <span className="bd-lbl bad">卡住</span>
          <span className="bd-tk-n">沒有 session</span>
          <span className="sp" />
          <Btn disabled={act.busy} onClick={() => act.onCancel(t.taskId!, t.title)}>
            取消任務
          </Btn>
        </footer>
      )}
      {a && <ApprovalFooter a={a} more={more} showSummary={t.timer !== null} act={act} now={now} />}
    </article>
  );
}

function ApprovalFooter({ a, more, showSummary, act, now }: { a: ApprovalView; more: number; showSummary: boolean; act: TicketActions; now: number }) {
  const high = approvalRisk(a.action, a.summary).risk === "high";
  const deciding = act.deciding?.id === a.id ? act.deciding.verb : null;
  const left = secondsUntil(a.expires, now);
  return (
    <footer>
      <div className="bd-tk-ap">
        <span className="bd-lbl wait">待核准</span>
        <a className="bd-tk-n" href="#/approvals" title="到核准頁看完整內容">
          {clean(actionLabel(a.action))}
        </a>
        {high && <span className="bd-lbl">高風險</span>}
        <span className="sp" />
        <span className={left !== null && left < APPROVAL_WARN_S ? "bd-tk-left warn" : "bd-tk-left"} title={`核准的期限：${formatTime(a.expires)}`}>
          {left === null ? "期限不明" : left > 0 ? `剩 ${formatDuration(left)}` : "已逾期"}
        </span>
      </div>
      {showSummary && <Txt className="bd-tk-sum" value={firstLines(clean(a.summary), 1).head} />}
      <div className="bd-tk-btns">
        {more > 0 && (
          <a className="bd-tk-more" href="#/approvals">
            另有 {more} 筆
          </a>
        )}
        <span className="sp" />
        <Btn className="danger" busy={deciding === "deny"} disabled={act.busy || left === 0} onClick={() => act.onDecide(a, "deny")}>
          拒絕
        </Btn>
        <Btn success busy={deciding === "approve"} disabled={act.busy || left === 0} onClick={() => act.onDecide(a, "approve")}>
          核准
        </Btn>
      </div>
    </footer>
  );
}

function DoneCard({ d, known }: { d: DoneItem; known: boolean }) {
  const name = workerName(d.run.agent, d.slot);
  const title = d.run.session ? `${clean(d.run.agent)} · session ${d.run.session}` : clean(d.run.agent);
  return (
    <article className={d.failed ? "bd-tk bd-done bad" : "bd-tk bd-done"} aria-label={`${name} 任務 #${d.run.task_id}`}>
      <header>
        {/* 已改名或移除的 Agent (歷史紀錄不改) 沒有頁面：不給連結 */}
        {known ? (
          <a className="bd-tk-a" href={`#/agents/${encodeURIComponent(d.run.agent)}`} title={title}>
            <Txt value={name} />
          </a>
        ) : (
          <span className="bd-tk-a" title={title}>
            <Txt value={name} />
          </span>
        )}
        <span className={d.failed ? "bd-d-s bad" : "bd-d-s"}>{d.failed ? "失敗" : "完成"}</span>
      </header>
      <div className="bd-tk-b">
        <TaskRef id={d.run.task_id} title={d.run.task_title} />
      </div>
      <OriginLine o={d.run.origin ?? null} />
      <div className="bd-meta dim">
        <span title={formatTime(new Date(d.run.started_ms).toISOString())}>開始 {formatHm(new Date(d.run.started_ms))}</span>
        <span>用時 {formatDuration(d.seconds)}</span>
        <span>{ago(d.ago)}</span>
      </div>
      {d.text && <Txt className={d.failed ? "bd-d-t bad" : "bd-d-t"} value={d.text} />}
      <UsageLine u={d.run.usage ?? null} />
    </article>
  );
}

/** 卡片的最小寬度 (欄數依視窗寬度自動計算) */
function CardWidth() {
  const [px, setPx] = useCardMin();
  useEffect(() => applyCardMin(px), [px]);
  return (
    <label className="bd-width">
      <span>卡片最小寬度</span>
      <input type="range" aria-label="卡片最小寬度" min={CARD_MIN} max={CARD_MAX} step={CARD_STEP} value={px} onChange={(e) => setPx(Number(e.currentTarget.value))} />
      <span className="mono">{px} px</span>
    </label>
  );
}

export function Board({ task = null }: { task?: number | null }) {
  const auto = useApi<AutoStatusView>("/api/auto", POLL);
  const agents = useApi<AgentView[]>("/api/agents", POLL);
  const approvals = useApi<ApprovalView[]>("/api/approvals?status=pending", POLL);
  const overview = useOverview();
  const action = useAction();
  const [confirming, setConfirming] = useState<Pending | null>(null);
  // 時間以同一個 now 計算：資料更新時與每 TICK_MS 更新 (自動重新整理關閉時計時仍會走)
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => setNow(Date.now()), [auto.data, agents.data, approvals.data]);
  useEffect(() => {
    const id = window.setInterval(() => setNow(Date.now()), TICK_MS);
    return () => window.clearInterval(id);
  }, []);
  const known = useMemo(() => new Set((agents.data ?? []).filter((a) => a.configured).map((a) => a.name)), [agents.data]);
  const board = useMemo(() => (auto.data && agents.data && approvals.data ? buildBoard(auto.data, agents.data, approvals.data, now) : null), [auto.data, agents.data, approvals.data, now]);
  // 滑鼠停在卡片區或焦點在卡片內時固定順序 (自動重新整理不讓要按的卡片移位)
  const [pointer, setPointer] = useState(false);
  const [focus, setFocus] = useState(false);
  const area = useRef<HTMLDivElement>(null);
  const shown = useRef<string[]>([]);
  const hold = pointer || focus;
  const tickets = useMemo(() => (board ? (hold ? keepOrder(board.tickets, shown.current) : board.tickets) : []), [board, hold]);
  shown.current = tickets.map((t) => t.key);
  // 焦點所在的卡片消失 (核准、取消後) 時不會觸發 blur：每次畫面更新後確認焦點是否還在卡片區
  useEffect(() => {
    if (focus && !area.current?.contains(document.activeElement)) setFocus(false);
  });
  const initial = auto.initial || agents.initial || approvals.initial;
  const refreshing = auto.refreshing || agents.refreshing || approvals.refreshing;

  const refresh = () => {
    auto.reload();
    agents.reload();
    approvals.reload();
    overview.reload();
  };

  const { deciding, decide } = useDecide(action, refresh);
  const cancel = async (id: number) => {
    await action.run(() => api(`/api/tasks/${id}/cancel`, { method: "POST" }), `已取消任務 #${id}`);
    refresh();
  };
  const act: TicketActions = {
    busy: action.busy,
    deciding,
    onDecide: (a, v) => (v === "approve" && approvalRisk(a.action, a.summary).risk === "high" ? setConfirming({ kind: "approve", a }) : void decide(a, v)),
    onCancel: (id, title) => setConfirming({ kind: "cancel", id, title }),
  };

  const error = action.error ?? auto.error ?? agents.error ?? approvals.error;
  return (
    <div className={task !== null ? "has-blade" : "no-blade"}>
      <div className="page">
        <PageTitle icon="grid" title="看板" />
        <MessageBar error={error} notice={action.notice} onClose={action.error ? () => action.setError(null) : undefined} />
        <LoadBar on={refreshing && !initial} />
        <div className="page-body bd" aria-busy={initial || undefined}>
          {initial && <span className="skel skel-line" aria-hidden="true" />}
          {board && (
            <>
              <div className="bd-top">
                <StateBar counts={board.counts} />
                <CardWidth />
              </div>
              <div className="bd-main">
                <section aria-label="處理序列">
                  <h2>處理序列</h2>
                  {tickets.length === 0 && <p className="bd-empty">沒有執行中或等待中的任務</p>}
                  <div
                    ref={area}
                    className="bd-tks"
                    onPointerEnter={() => setPointer(true)}
                    onPointerLeave={() => setPointer(false)}
                    onFocus={() => setFocus(true)}
                    onBlur={(e) => !e.currentTarget.contains(e.relatedTarget as Node | null) && setFocus(false)}
                  >
                    {tickets.map((t) => (
                      <TicketCard key={t.key} t={t} act={act} now={now} known={known} />
                    ))}
                  </div>
                  {board.waitingMore > 0 && (
                    <p className="bd-more">
                      <a href="#/auto">另有 {board.waitingMore} 筆等待中</a>
                    </p>
                  )}
                </section>
                <section aria-label="最近完成">
                  <h2>最近完成</h2>
                  {board.done.length === 0 && <p className="bd-empty">還沒有完成的任務</p>}
                  <div className="bd-tks">
                    {board.done.map((d) => (
                      <DoneCard key={d.run.run_id} d={d} known={known.has(d.run.agent)} />
                    ))}
                  </div>
                </section>
              </div>
            </>
          )}
        </div>
      </div>
      {task !== null && (
        <TaskPanel
          id={task}
          onClose={() => go({ page: "board" })}
          onChanged={(msg) => {
            action.setNotice(msg);
            refresh();
          }}
        />
      )}
      <Confirm
        message={confirming === null ? null : confirming.kind === "approve" ? highRiskMessage(confirming.a) : `確定取消任務 #${confirming.id}？`}
        title={confirming?.kind === "approve" ? "核准高風險的操作" : "取消任務"}
        confirmLabel={confirming?.kind === "approve" ? "確認核准" : "取消任務"}
        danger
        facts={
          confirming?.kind === "approve"
            ? highRiskFacts(confirming.a)
            : confirming?.kind === "cancel" && confirming.title
              ? [["任務", <Txt value={confirming.title} />]]
              : undefined
        }
        onCancel={() => setConfirming(null)}
        onConfirm={() => {
          const c = confirming;
          setConfirming(null);
          if (c?.kind === "approve") void decide(c.a, "approve");
          else if (c?.kind === "cancel") void cancel(c.id);
        }}
      />
    </div>
  );
}

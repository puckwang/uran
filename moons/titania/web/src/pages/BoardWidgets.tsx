// 處理序列與完成序列 (總覽的 widget)：
// 處理序列為需要處理的與執行中的卡片 (最多兩列，其餘在側邊欄「展開全部」)，等待中的任務用縮小版列在下方；
// 完成序列第一列為卡片，其餘用縮小版。只在需要處理的卡片上就地核准、拒絕、取消；
// 點任務在總覽右側開任務面板 (#/?task=<id>)；點 Agent 名稱在側邊欄看 Agent。
// 狀態 (等待中、處理中、待核准、今天完成、今天失敗) 在頂列 (components/Shell)

import { TASK_QUERY } from "../lib/router";
import { useHref, apiOn, type HostName, type OnHost, hostKey, HostTag, ItemScope, tagged, useGo, useHost, useRemotes } from "../lib/hosts";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { setRootVar } from "../lib/rootVars";

import type { AgentView, ApprovalView, AutoStatusView, RunUsage, TaskOrigin } from "../api/types";
import { POLL, useOverview } from "../components/OverviewContext";
import { ApprovalLine } from "../components/ApprovalSummary";
import { ConfirmReminder } from "../components/ConfirmPanel";
import { unansweredFor, useConfirmations } from "../lib/confirmations";
import { DecideButtons } from "../components/DecideButtons";
import { Icon } from "../components/Icon";
import { FullReview } from "../components/FullReview";
import { ReplyReview } from "../components/ReplyReview";
import { Btn, Confirm, Ii, Tip, Txt } from "../components/ui";
import type { IconName } from "../components/Icon";
import { actionIcon, actionLabel, approvalRisk, yours } from "../lib/approvals";
import { approvalLine, approveStep } from "../lib/approvalText";
import { ago, APPROVAL_WARN_S, buildBoard, compactCount, earliest, formatUsd, usageTip, joinBoards, keepOrder, originLabel, originText, secondsUntil, workerName, type DoneItem, type Ticket, SOURCE_TEXT, ticketState } from "../lib/board";
import { applyCardMin, CARD_MAX, CARD_MIN, CARD_STEP, useCardMin, DONE_MAX, DONE_MIN, useDoneMin } from "../lib/cardWidth";

import { safeLink } from "../lib/taskList";
import { formatHm, formatTime } from "../lib/format";
import { formatDuration } from "../lib/usage";
import { clean } from "../lib/text";
import { useAction, useApi } from "../lib/useApi";
import { useRowGuard } from "../lib/useRowGuard";
import { decidingOf, highRiskFacts, highRiskMessage, useDecide, type Deciding, type Verb } from "../lib/useDecide";
import { Refd, RefText } from "../components/RefText";

/** 計時的更新間隔 */
const TICK_MS = 15_000;

type Pending = { kind: "approve"; a: OnHost<ApprovalView> } | { kind: "cancel"; id: number; title: string | null; host: HostName };

/** 任務連結：#id 標題 (在看板右側開任務面板：取消、轉移、重新排入都在那裡) */
function TaskRef({ id, title }: { id: number; title: string | null }) {
  const href = useHref();
  return (
    <a className="bd-task" href={href({ page: "overview", task: id })} title={title ? clean(title) : undefined}>
      <b>#{id}</b> {title ? <Txt value={title} /> : null}
    </a>
  );
}

interface TicketActions {
  busy: boolean;
  /** 卡片剛移位：核准、拒絕先停用 */
  paused: boolean;
  deciding: Deciding | null;
  onDecide: (a: OnHost<ApprovalView>, v: Verb) => void;
  onCancel: (t: OnHost<Ticket>) => void;
}

/** 卡片頭右側的狀態 (所有卡片同一個位置；圓點與上方狀態列同色)：待核准、卡住、處理中、等待中、完成、失敗 */
function CardState({ tone, label, warn, children }: { tone: string; label: string; warn?: boolean; children?: ReactNode }) {
  return (
    <span className={`bd-tk-t ${tone}${warn ? " warn" : ""}`}>
      <i className={`bd-dot ${tone}`} aria-hidden="true" />
      {label}
      {children}
    </span>
  );
}

function TicketState({ t }: { t: Ticket }) {
  if (t.stuck) {
    return (
      <CardState tone="bad" label="卡住">
        <Tip tone="bad" text="任務在這個 Agent 手上，但它沒有執行中的 session，程序可能已結束。取消，或在任務面板重新排入" />
      </CardState>
    );
  }
  if (!t.timer || t.approvals.length > 0) {
    const s = ticketState(t);
    return <CardState tone={s.tone} label={s.text} />;
  }
  return (
    <CardState tone="run" label="處理中" warn={t.timer.warn}>
      {" "}
      {formatDuration(t.timer.elapsed)}
      {t.timer.overtime ? " · 超時" : ""}
    </CardState>
  );
}

const ORIGIN_ICON: Record<string, IconName> = { mr: "mr", issue: "issue", repo: "repo", manual: "hand" };

/** 來源：類型的圖示 (滑過看類型) 與 GitLab 的 project!iid (只開 https 的 GitLab 網址) */
function Origin({ o }: { o: TaskOrigin | null }) {
  if (!o) return null;
  const { kind, ref } = originText(o);
  const link = safeLink(o.url);
  return (
    <span className="bd-origin">
      <Ii name={ORIGIN_ICON[o.kind] ?? "doc"} label={kind} />
      {ref === null && <span className="dim">{kind}</span>}
      {ref !== null &&
        (link ? (
          <a className="bd-ref" href={link} target="_blank" rel="noopener noreferrer" title="在 GitLab 開啟">
            <Txt value={ref} />
          </a>
        ) : (
          <RefText className="bd-ref" value={ref} />
        ))}
    </span>
  );
}

/** 用量：tool 次數 (失敗以 ! 提示)、token 輸入 / 輸出 (hook 回報，僅供參考) */
function UsageLine({ u }: { u: RunUsage | null }) {
  if (!u) return null;
  return (
    <div className="bd-meta bd-usage dim">
      <span>
        <Ii name="tool" label="tool 次數 (hook 回報，僅供參考)" /> {u.tools}
        {u.failures > 0 && (
          <>
            {" "}
            <Tip tone="bad" text={`${u.failures} 次失敗`} />
          </>
        )}
      </span>
      <span>
        <Ii name="token" label={usageTip(u)} /> {compactCount(u.input_tokens)} / {compactCount(u.output_tokens)}
        {formatUsd(u.cost_micro_usd) && <span className="dim"> · {formatUsd(u.cost_micro_usd)}</span>}
      </span>
    </div>
  );
}

/** 最新動作：最後使用的 tool 與多久以前 */
function LastAction({ u, now }: { u: RunUsage | null; now: number }) {
  if (!u?.last_tool) return null;
  return (
    <div className="bd-meta">
      <Ii name="term" label="最新動作" />
      <span className="mono bd-last" title={clean(u.last_tool)}>
        <Txt value={u.last_tool} />
      </span>
      {u.last_ms !== null && <span className="dim bd-ago">{ago(Math.max(0, Math.floor((now - u.last_ms) / 1000)))}</span>}
    </div>
  );
}

/** Agent 名稱：在側邊欄開啟 (已移除的 Agent 沒有資料：只顯示名稱) */
function AgentName({ agent, label, title, known, onAgent }: { agent: string; label: string; title: string; known: boolean; onAgent: (name: string, from?: EventTarget | null) => void }) {
  return known ? (
    <button type="button" className="bd-tk-a linkish" title={title} onClick={(e) => onAgent(agent, e.currentTarget)}>
      <Txt value={label} />
    </button>
  ) : (
    <span className="bd-tk-a" title={`${title} (已移除)`}>
      <Txt value={label} />
    </span>
  );
}

/** 等待中的任務 (縮小版)：編號、標題、目標 Agent；要你處理才會動的原因以 ! 標示 (滑過看原因) */
function WaitChip({ t }: { t: OnHost<Ticket> }) {
  const href = useHref();
  return (
    <li className="bd-chip">
      {t.taskId !== null && (
        <a href={href({ page: "overview", task: t.taskId })} title={t.title ? clean(t.title) : undefined}>
          <b>#{t.taskId}</b> <Txt value={t.title ?? ""} />
        </a>
      )}
      <span className="dim">{t.agent === null ? "未分派" : <Txt value={t.agent} />}</span>
      <HostTag host={t.host} />
      {t.wait?.attention && <Tip text={t.wait.text} />}
      {/* 認不得的等待原因：照原樣放在 i 裡 */}
      {t.wait && !t.wait.attention && t.wait.text !== "" && <Tip tone="info" text={t.wait.text} />}
    </li>
  );
}

const TONE: Record<DoneItem["outcome"], string> = { done: "ok", failed: "bad", other: "wait" };

/** 結束的結果：完成 ✓、失敗 ✗ (紅)、取消、重新排入、停止 ■ (灰) */
function EndIcon({ d, size }: { d: DoneItem; size: number }) {
  return (
    <span className={d.outcome === "failed" ? "c-bad" : "dim"} role="img" aria-label={d.label}>
      <Icon name={d.outcome === "done" ? "check" : d.outcome === "failed" ? "x" : "stop"} size={size} />
    </span>
  );
}

/** 結束的執行 (縮小版)：結果、編號、標題、Agent、多久以前 */
function DoneChip({ d }: { d: OnHost<DoneItem> }) {
  const href = useHref();
  return (
    <li className={d.outcome === "failed" ? "bd-chip bad" : "bd-chip"} title={d.text ? clean(d.text) : undefined}>
      <EndIcon d={d} size={14} />
      <a href={href({ page: "overview", task: d.taskId })}>
        <b>#{d.taskId}</b>
      </a>
      <RefText value={d.title ?? ""} />
      <span className="dim">
        <Txt value={d.agent ?? "—"} /> · {SOURCE_TEXT[d.source] ?? d.source} · {ago(d.ago)}
      </span>
      <HostTag host={d.host} />
    </li>
  );
}

/** 卡片區一列放得下幾張 (依寬度與卡片最小寬度；與 CSS 的 auto-fill 相同的算法) */
function useColumns(min: number): [(el: HTMLDivElement | null) => void, number] {
  const [cols, setCols] = useState(4);
  const ro = useRef<ResizeObserver | null>(null);
  // 固定的 ref callback (每次 render 不重建 ResizeObserver)；卡片寬度改變時才重新量
  const attach = useCallback(
    (el: HTMLDivElement | null) => {
      ro.current?.disconnect();
      ro.current = null;
      if (!el) return;
      const measure = () => setCols(Math.max(1, Math.floor((el.clientWidth + CARD_GAP) / (min + CARD_GAP))));
      measure();
      if (typeof ResizeObserver === "undefined") return;
      ro.current = new ResizeObserver(measure);
      ro.current.observe(el);
    },
    [min],
  );
  return [attach, cols];
}

/** 卡片之間的間距 (pages.css 的 .bd-tks) */
const CARD_GAP = 12;
/** 處理序列在 widget 中最多幾列 (其餘在側邊欄) */
const QUEUE_ROWS = 2;

function TicketCard({ t, act, now, known, onAgent }: { t: OnHost<Ticket>; act: TicketActions; now: number; known: ReadonlySet<string>; onAgent: (name: string, from?: EventTarget | null) => void }) {
  const href = useHref();
  const cls = t.stuck || (t.active?.state === "failed" && t.approvals.length === 0) ? "bd-tk bad" : t.approvals.length > 0 || t.active?.state === "waiting" ? "bd-tk wait" : t.wait ? "bd-tk queued" : "bd-tk";
  // 一張卡片只處理最先到期的一筆待核准，其他的到待辦頁 (卡片不因多筆而變高)
  const a = earliest(t.approvals);
  const more = t.approvals.length - 1;
  const name = t.agent === null ? "未分派" : workerName(t.agent, t.slot);
  return (
    <article className={cls} aria-label={`${name}${t.taskId !== null ? ` 任務 #${t.taskId}` : ""}`} data-row={t.key}>
      <header>
        {t.agent === null ? (
          <span className="bd-tk-a none">未分派</span>
        ) : (
          <AgentName agent={t.agent} label={name} title={t.session ? `${clean(t.agent)} · session ${t.session}` : clean(t.agent)} known={known.has(hostKey(t.host, t.agent))} onAgent={onAgent} />
        )}
        <HostTag host={t.host} />
        <TicketState t={t} />
      </header>
      {/* 執行時間相對每個任務的分鐘上限：原生 progress (報讀百分比)；沒有計時的卡片只留空軌 */}
      {t.timer ? (
        <progress className={t.timer.warn ? "bd-tk-bar warn" : "bd-tk-bar"} max={100} value={Math.round(t.timer.ratio * 100)} aria-label="已用的執行時間 (相對上限)" />
      ) : (
        <span className="bd-tk-bar" aria-hidden="true" />
      )}
      {/* 第一行固定為任務 (沒有標題時只有編號)；核准的摘要在下方的核准區 */}
      <h3 className="bd-tk-b" tabIndex={-1} data-row-focus="">{t.taskId !== null ? <TaskRef id={t.taskId} title={t.title ?? null} /> : a && <ApprovalLine a={a} />}</h3>
      {(t.origin || t.active?.chatId || (t.timer && t.startedMs !== null)) && (
        <div className="bd-meta dim">
          <Origin o={t.origin} />
          {t.active?.chatId && <a href={href({ page: "chats", id: t.active.chatId })}>{t.active.state === "waiting" ? "回答" : "看對話"}</a>}
          {t.timer && t.startedMs !== null && (
            <>
              <span>
                <Ii name="clock" label="開始" /> {formatHm(new Date(t.startedMs))}
              </span>
              <span className={t.timer.warn ? "c-warn" : undefined}>
                <Ii name="hour" label="剩餘" /> {t.timer.overtime ? "已超時" : `剩 ${formatDuration(t.timer.left)}`}
              </span>
              {t.timer.warn && <Tip text={t.timer.overtime ? "已到達每個任務的分鐘上限，daemon 會停止這個執行" : "即將到達每個任務的分鐘上限，到時 daemon 會停止這個執行"} />}
            </>
          )}
        </div>
      )}
      <LastAction u={t.usage} now={now} />
      <UsageLine u={t.usage} />
      {t.wait?.text && (
        <footer>
          <RefText className={t.wait.attention ? "bd-tk-why warn" : "bd-tk-why"} value={t.wait.text} />
        </footer>
      )}
      {t.stuck && (
        <footer>
          <span className="sp" />
          <Btn className="sm" disabled={act.busy} onClick={() => act.onCancel(t)}>
            取消任務
          </Btn>
        </footer>
      )}
      {a && <ApprovalFooter a={a} more={more} showSummary={t.taskId !== null} act={act} now={now} />}
    </article>
  );
}

function ApprovalFooter({ a, more, showSummary, act, now }: { a: OnHost<ApprovalView>; more: number; showSummary: boolean; act: TicketActions; now: number }) {
  const high = approvalRisk(a.action, a.summary).risk === "high";
  const deciding = decidingOf(act.deciding, a);
  const left = secondsUntil(a.expires, now);
  const waiting = unansweredFor(useConfirmations(), a);
  return (
    <footer>
      <div className="bd-tk-ap">
        <a className="bd-tk-n" href="#/approvals" title="到待辦頁看完整內容">
          <Icon name={actionIcon(a.action, a.summary)} size={14} />
          {clean(actionLabel(a.action))}
        </a>
        {high && <Tip tone="bad" text={`高風險：${clean(approvalLine(a))}`} />}
        <span className="sp" />
        <span className={left !== null && left < APPROVAL_WARN_S ? "bd-tk-left warn" : "bd-tk-left"} title={`核准的期限：${formatTime(a.expires)}`}>
          {left === null ? "期限不明" : left > 0 ? `剩 ${formatDuration(left)}` : "已逾期"}
        </span>
      </div>
      {/* 高風險時摘要已在 ! 的 tooltip */}
      {showSummary && !high && <span className="bd-tk-sum"><ApprovalLine a={a} /></span>}
      <ConfirmReminder items={waiting} />
      <div className="bd-tk-btns">
        {more > 0 && (
          <a className="bd-tk-more" href="#/approvals">
            另有 {more} 筆
          </a>
        )}
        <span className="sp" />
        <DecideButtons small high={high} deciding={deciding} paused={act.paused} disabled={act.busy || left === 0} onDecide={(v) => act.onDecide(a, v)} />
      </div>
    </footer>
  );
}

function DoneCard({ d, known, onAgent }: { d: OnHost<DoneItem>; known: boolean; onAgent: (name: string, from?: EventTarget | null) => void }) {
  const agent = d.agent ?? "";
  const name = d.agent === null ? "—" : workerName(agent, d.slot);
  const title = d.run?.session ? `${clean(agent)} · session ${d.run.session}` : clean(agent);
  const source = SOURCE_TEXT[d.source] ?? d.source;
  return (
    <article className="bd-tk bd-done" aria-label={`${name} 任務 #${d.taskId}`}>
      <header>
        {/* 已改名或移除的 Agent (歷史紀錄不改) 沒有資料：不給連結 */}
        {d.agent === null ? <span className="dim">—</span> : <AgentName agent={agent} label={name} title={title} known={known} onAgent={onAgent} />}
        <HostTag host={d.host} />
        <CardState tone={TONE[d.outcome]} label={d.label}>
          <span className="bd-ago" title={`結束：${formatTime(new Date(d.endedMs).toISOString())}`}>
            {" · "}
            {ago(d.ago)}
          </span>
        </CardState>
      </header>
      <h3 className="bd-tk-b">
        <TaskRef id={d.taskId} title={d.title} />
      </h3>
      <div className="bd-meta dim">
        <Origin o={d.origin} />
        <span title="由誰完成">
          <Ii name="bot" label="完成於" /> {source}
        </span>
        {d.run && (
          <span title={formatTime(new Date(d.run.started_ms).toISOString())}>
            <Ii name="clock" label="開始" /> {formatHm(new Date(d.run.started_ms))}
          </span>
        )}
        {d.seconds !== null && (
          <span>
            <Ii name="hour" label="用時" /> {formatDuration(d.seconds)}
          </span>
        )}
      </div>
      {d.text && (
        <span className={d.outcome === "failed" ? "bd-d-t bad" : "bd-d-t"} title={clean(d.raw)}>
          {d.outcome === "failed" && <Icon name="alert" size={14} />}
          <Refd text={clean(d.text)} />
        </span>
      )}
      <UsageLine u={d.usage} />
    </article>
  );
}

/** 卡片的最小寬度 (欄數依視窗寬度自動計算) */
function CardWidth() {
  const [px, setPx] = useCardMin();
  return (
    <label className="bd-width">
      <span>卡片最小寬度</span>
      <input type="range" aria-label="卡片最小寬度" min={CARD_MIN} max={CARD_MAX} step={CARD_STEP} value={px} onChange={(e) => setPx(Number(e.currentTarget.value))} />
      <span className="mono">{px} px</span>
    </label>
  );
}

/** 完成序列的卡片最小寬度 (與處理序列分開) */
function DoneWidth() {
  const [px, setPx] = useDoneMin();
  return (
    <label className="bd-width">
      <span>卡片最小寬度</span>
      <input type="range" aria-label="完成序列的卡片最小寬度" min={DONE_MIN} max={DONE_MAX} step={CARD_STEP} value={px} onChange={(e) => setPx(Number(e.currentTarget.value))} />
      <span className="mono">{px} px</span>
    </label>
  );
}

/** 完成序列的一行 (清單模式)：結果、任務、Agent、來源、用時、結束、tool、token */
function DoneRow({ d }: { d: OnHost<DoneItem> }) {
  const href = useHref();
  const u = d.usage;
  return (
    <tr title={d.text ? clean(d.text) : undefined}>
      <td>
        <EndIcon d={d} size={12} />
      </td>
      <td className="ellipsis ov-grow">
        <a href={href({ page: "overview", task: d.taskId })}>#{d.taskId}</a> <RefText value={d.title ?? ""} />
      </td>
      <td>
        <Txt className="t-name" value={d.agent ?? "—"} /> <span className="dim t-opt-s">· {SOURCE_TEXT[d.source] ?? d.source}</span> <HostTag host={d.host} />
      </td>
      <td className="dim t-opt-s">{d.origin ? <RefText value={originLabel(d.origin)} /> : "—"}</td>
      <td className="num dim">{d.seconds === null ? "—" : formatDuration(d.seconds)}</td>
      <td className="num dim">{ago(d.ago)}</td>
      <td className="num t-opt">{u ? compactCount(u.tools) : "—"}</td>
      <td className="num t-opt" title={u ? usageTip(u) : undefined}>
        {u ? `${compactCount(u.input_tokens)} / ${compactCount(u.output_tokens)}${formatUsd(u.cost_micro_usd) ? ` · ${formatUsd(u.cost_micro_usd)}` : ""}` : "—"}
      </td>
    </tr>
  );
}

/** 處理序列與完成序列 (總覽的 widget)：資料、計時、就地核准與取消；任務面板在總覽右側 (#/?task=<id>) */
/** `on` 為 false 時 (用到它的 widget 都隱藏) 不讀取；`onAgent`：點 Agent 名稱 (在側邊欄開啟) */
export function useBoard(on: boolean = true, openAgent: (name: string, from?: EventTarget | null) => void = () => {}, mode: { wait: "mini" | "card" | "hide"; recent: "list" | "mini" | "card"; agent?: string } = { wait: "mini", recent: "list" }) {
  const pageHost = useHost();
  const href = useHref();
  const go = useGo();
  /** 其他主機的 Agent 沒有側邊欄的資料：開它的頁面 */
  const agentOf = (x: { host?: string }) => (x.host === undefined ? openAgent : (name: string) => go({ page: "agent", name, host: x.host }));
  const auto = useApi<AutoStatusView>(on ? "/api/auto" : null, POLL);
  const agents = useApi<AgentView[]>(on ? "/api/agents" : null, POLL);
  const approvals = useApi<ApprovalView[]>(on ? "/api/approvals?status=pending" : null, POLL);
  const autos = useRemotes<AutoStatusView>(on ? "/api/auto" : null);
  const agentsBy = useRemotes<AgentView[]>(on ? "/api/agents" : null);
  const approvalsBy = useRemotes<ApprovalView[]>(on ? "/api/approvals?status=pending" : null);
  const overview = useOverview();
  const action = useAction();
  const [confirming, setConfirming] = useState<Pending | null>(null);
  // 回覆 (propose_reply)：核准前一定先看過內容
  const [reviewing, setReviewing] = useState<OnHost<ApprovalView> | null>(null);
  // 摘要沒有列出全部的：核准前先看全文
  const [reading, setReading] = useState<OnHost<ApprovalView> | null>(null);
  // 時間以同一個 now 計算：資料更新時與每 TICK_MS 更新 (資料沒有改變時計時仍會走)
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => setNow(Date.now()), [auto.data, agents.data, approvals.data, autos, agentsBy, approvalsBy]);
  useEffect(() => {
    const id = window.setInterval(() => setNow(Date.now()), TICK_MS);
    return () => window.clearInterval(id);
  }, []);
  const names = useMemo((): OnHost<AgentView>[] => [...(agents.data ?? []), ...agentsBy.flatMap((r) => tagged(r.host, r.data ?? []))].filter((a) => a.configured), [agents.data, agentsBy]);
  const known = useMemo(() => new Set(names.map((a) => hostKey(a.host, a.name))), [names]);
  const board = useMemo(() => {
    if (!auto.data || !agents.data || !approvals.data) return null;
    // 各台分開整理 (編號與 Agent 名稱會相同)，再合在一起
    const remotes = autos.flatMap((r, i) => {
      const [list, waits] = [agentsBy[i]?.data, approvalsBy[i]?.data];
      return r.host !== null && r.data && list && waits ? [{ host: r.host, board: buildBoard(r.data, list, yours(waits), now) }] : [];
    });
    return joinBoards(buildBoard(auto.data, agents.data, yours(approvals.data), now), remotes);
  }, [auto.data, agents.data, approvals.data, autos, agentsBy, approvalsBy, now]);
  // 滑鼠停在卡片區或焦點在卡片內時固定順序 (自動更新不讓要按的卡片移位)
  const [pointer, setPointer] = useState(false);
  const [focus, setFocus] = useState(false);
  const area = useRef<HTMLDivElement | null>(null);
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

  const confirmations = useConfirmations();
  const { deciding, decide } = useDecide(action, refresh);
  const cancel = async (id: number, host: HostName) => {
    await action.run(() => apiOn(host)(`/api/tasks/${id}/cancel`, { method: "POST" }), `已取消任務 #${id}`);
    refresh();
  };
  // 等待中 (只是排隊) 的任務：齒輪選縮小版 (預設)、完整卡片或不顯示；需要處理的與執行中的才是卡片
  const isWaiting = (t: Ticket) => t.wait !== null && t.approvals.length === 0 && !t.stuck;
  // 齒輪選了 Agent 時只顯示它的卡片 (處理序列與完成序列)
  const pick = mode.agent ?? "";
  const mine = pick === "" ? tickets : tickets.filter((t) => t.agent === pick);
  const cards = mine.filter((t) => !isWaiting(t) || mode.wait === "card");
  const { paused, box } = useRowGuard(
    cards.map((t) => t.key),
    cards.map((t) => `${t.key} ${earliest(t.approvals)?.id ?? ""}`),
  );
  const act: TicketActions = {
    busy: action.busy,
    paused,
    deciding,
    // 看板與總覽的摘要只有一行：核准前都先看得到全部
    onDecide: (a, v) => {
      const step = v === "deny" ? "send" : approveStep(a, true);
      if (step === "reply") setReviewing(a);
      else if (step === "read") setReading(a);
      else if (step === "confirm") setConfirming({ kind: "approve", a });
      else void decide(a, v);
    },
    onCancel: (t) => setConfirming({ kind: "cancel", id: t.taskId!, title: t.title, host: t.host ?? pageHost }),
  };

  const skeleton = initial ? <span className="skel skel-line" aria-hidden="true" /> : null;
  const [cardMin] = useCardMin();
  const [doneMin] = useDoneMin();
  // 存過的寬度在載入時就套用 (齒輪浮窗只在開啟時掛載)
  useEffect(() => applyCardMin(cardMin), [cardMin]);
  useEffect(() => setRootVar("--bd-done-min", doneMin), [doneMin]);
  const [queueRef, queueCols] = useColumns(cardMin);
  const [recentRef, recentCols] = useColumns(doneMin);
  const doneAll = board?.done ?? [];
  const doneShown = pick === "" ? doneAll : doneAll.filter((d) => d.agent === pick);
  const waiting = mode.wait === "mini" ? mine.filter(isWaiting) : [];
  // widget 中最多兩列
  const queueLimit = queueCols * QUEUE_ROWS;
  /** `full`：側邊欄的完整清單 (不限列數) */
  const queue = (full: boolean) => {
    if (!board) return skeleton;
    const limit = full ? cards.length : queueLimit;
    return (
      <>
        {mine.length === 0 && <p className="bd-empty">{pick === "" ? "沒有處理中或等待中的任務" : `${pick} 沒有處理中或等待中的任務`}</p>}
        <div
          ref={full ? undefined : (el) => {
            area.current = el;
            queueRef(el);
          }}
          className={full ? "bd-tks one" : "bd-tks"}
          onPointerEnter={() => setPointer(true)}
          onPointerLeave={() => setPointer(false)}
          tabIndex={-1}
          onFocus={(e) => {
            box.onFocus(e);
            setFocus(true);
          }}
          onBlur={(e) => {
            box.onBlur();
            if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setFocus(false);
          }}
        >
          {cards.slice(0, limit).map((t) => (
            <ItemScope key={t.key} of={t}>
              <TicketCard t={t} act={act} now={now} known={known} onAgent={agentOf(t)} />
            </ItemScope>
          ))}
        </div>
        {pick === "" && board.activeMore > 0 && (
          <p className="bd-empty">
            <a href={href({ page: "tasks", id: null, filter: { ...TASK_QUERY, status: "running" } })}>另有 {board.activeMore} 筆處理中</a>
          </p>
        )}
        {waiting.length > 0 && (
          <ul className="bd-chips" aria-label="等待中的任務">
            {waiting.map((t) => (
              <ItemScope key={t.key} of={t}>
                <WaitChip t={t} />
              </ItemScope>
            ))}
            {mode.wait === "mini" && pick === "" && board.waitingMore > 0 && (
              <li className="bd-chip more">
                <a href="#/auto">另有 {board.waitingMore} 筆</a>
              </li>
            )}
          </ul>
        )}
      </>
    );
  };
  /** 卡片比兩列多時為超出的張數 (widget 顯示「展開全部」) */
  const queueHidden = Math.max(0, cards.length - queueLimit);
  const recent = (full: boolean) => {
    if (!board) return skeleton;
    // 第一列為卡片；其餘依齒輪：一行一筆的清單 (預設)、縮小版或卡片
    const first = full || mode.recent === "card" ? doneShown.length : recentCols;
    const rest = doneShown.slice(first);
    return (
      <>
        {doneShown.length === 0 && <p className="bd-empty">還沒有完成的任務</p>}
        <div ref={full ? undefined : recentRef} className={full ? "bd-tks done one" : "bd-tks done"}>
          {doneShown.slice(0, first).map((d) => (
            <ItemScope key={d.key} of={d}>
              <DoneCard d={d} known={d.agent !== null && known.has(hostKey(d.host, d.agent))} onAgent={agentOf(d)} />
            </ItemScope>
          ))}
        </div>
        {rest.length > 0 && mode.recent === "mini" && (
          <ul className="bd-chips" aria-label="更早完成的任務">
            {rest.map((d) => (
              <ItemScope key={d.key} of={d}>
                <DoneChip d={d} />
              </ItemScope>
            ))}
          </ul>
        )}
        {rest.length > 0 && mode.recent === "list" && (
          <div className="tw bd-donelist">
          <table className="mini ov-fit" aria-label="更早完成的任務">
            <thead>
              <tr>
                <th aria-label="結果" />
                <th>任務</th>
                <th>Agent</th>
                <th className="t-opt-s">來源</th>
                <th className="num">用時</th>
                <th className="num">結束</th>
                <th className="num t-opt">tool</th>
                <th className="num t-opt">token (入 / 出)</th>
              </tr>
            </thead>
            <tbody>
              {rest.map((d) => (
                <ItemScope key={d.key} of={d}>
                  <DoneRow d={d} />
                </ItemScope>
              ))}
            </tbody>
          </table>
          </div>
        )}
      </>
    );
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
      message={confirming === null ? null : confirming.kind === "approve" ? highRiskMessage(confirming.a) : `確定取消任務 #${confirming.id}？`}
      title={confirming?.kind === "approve" ? "核准高風險的操作" : "取消任務"}
      confirmLabel={confirming?.kind === "approve" ? "確認核准" : "取消任務"}
      danger
      facts={
        confirming?.kind === "approve"
          ? highRiskFacts(confirming.a, confirmations)
          : confirming?.kind === "cancel" && confirming.title
            ? [["任務", <Txt value={confirming.title} />]]
            : undefined
      }
      onCancel={() => setConfirming(null)}
      onConfirm={() => {
        const c = confirming;
        setConfirming(null);
        if (c?.kind === "approve") void decide(c.a, "approve");
        else if (c?.kind === "cancel") void cancel(c.id, c.host);
      }}
    />
    </>
  );
  return {
    action,
    error: action.error ?? auto.error ?? agents.error ?? approvals.error,
    refreshing: refreshing && !initial,
    refresh,
    counts: board?.counts ?? null,
    approvals: approvals.data && yours(approvals.data),
    /** 處理中、待核准、卡住、等待中的任務 (Agent 的側邊欄用；不含其他主機的) */
    tickets: tickets.filter((t) => t.host === undefined),
    /** 最近結束的執行 (新的在前；同上) */
    done: (board?.done ?? []).filter((d) => d.host === undefined),
    act,
    queue,
    queueHidden,
    recent,
    dialogs,
    /** 設定中的 Agent (齒輪的篩選選項) */
    agentNames: [...new Set(names.map((a) => a.name))].sort(),
    /** 卡片最小寬度的設定 (widget 的齒輪) */
    cardWidth: <CardWidth />,
    doneWidth: <DoneWidth />,
  };
}

export type BoardState = ReturnType<typeof useBoard>;

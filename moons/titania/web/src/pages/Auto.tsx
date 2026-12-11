import { useEffect, useState } from "react";
import { api, ApiError } from "../api/client";
import type { AutoRunView, AutoStatusView, TermsView } from "../api/types";
import { TermsCallout } from "../components/Terms";
import { Icon } from "../components/Icon";
import { POLL, useOverview } from "../components/OverviewContext";
import { BadText, Cmd, CmdBar, Empty, InfoTip, LoadBar, MessageBar, PageTitle, Spinner, Switch, Tip, Txt, When } from "../components/ui";
import { isFailedResult, moveItem, runSeconds, taskLeftSeconds, waitingReason } from "../lib/auto";
import { runResultText } from "../lib/coreText";
import { clean } from "../lib/text";
import { formatDuration, secondsLeft, TASK_LEFT_WARN_S } from "../lib/usage";
import { useAction, useApi, useBusy } from "../lib/useApi";
import { AutoStartDialog } from "./Agents";

/** core 回傳的執行紀錄筆數上限 (core/src/commands/web_agents.rs) */
const HISTORY_LIMIT = 100;

const VIA: Record<string, string> = { cli: "CLI", web: "WebUI" };
const OP: Record<string, string> = { start: "開啟", stop: "停止" };

/** 任務欄：#id 標題 */
function TaskCell({ id, title }: { id: number; title: string | null }) {
  return (
    <td className="ellipsis wide" title={title ? clean(title) : undefined}>
      <a href={`#/tasks?id=${id}`}>#{id}</a> {title ? <Txt value={title} /> : null}
    </td>
  );
}

/** 執行中的任務：任務與剩餘時間 (每個任務的分鐘數 − 已執行) */
function RunningList({ runs, taskMinutes }: { runs: AutoRunView[]; taskMinutes: number }) {
  if (runs.length === 0) return <span className="mute">—</span>;
  return (
    <ul className="ato-runs">
      {runs.map((r) => {
        const left = taskLeftSeconds(r.started_ms, taskMinutes);
        return (
          <li key={r.run_id}>
            <a href={`#/tasks?id=${r.task_id}`}>#{r.task_id}</a> <Txt className="ato-run-t" value={r.task_title ?? ""} />
            <span className={left <= TASK_LEFT_WARN_S ? "ag-left warn" : "ag-left"}>剩餘 {formatDuration(left)}</span>
          </li>
        );
      })}
    </ul>
  );
}

/**
 * 分派順序：每次上移、下移立即儲存 (POST /api/auto/order)。
 * 儲存中停用所有移動按鈕 (不重疊送出)；失敗時顯示錯誤並回到伺服器的順序。
 */
function OrderEditor({ order, onSaved, onError }: { order: string[]; onSaved: (msg: string) => void; onError: (msg: string | null) => void }) {
  const [draft, setDraft] = useState(order);
  const [moving, setMoving] = useState<string | null>(null);
  const { busy, run } = useBusy();
  const key = order.join("\n");
  // 伺服器的順序改變 (儲存、輪詢) 且沒有在儲存時：以伺服器為準
  useEffect(() => {
    if (!busy) setDraft(key === "" ? [] : key.split("\n"));
  }, [key, busy]);
  const move = (i: number, d: -1 | 1) => {
    if (busy) return;
    const next = moveItem(draft, i, d);
    const name = draft[i]!;
    setDraft(next);
    setMoving(name);
    onError(null);
    void run(async () => {
      try {
        await api("/api/auto/order", { method: "POST", body: { agents: next } });
        onSaved("已更新分派順序");
      } catch (e) {
        setDraft(key === "" ? [] : key.split("\n"));
        onError(e instanceof ApiError ? e.message : "請求失敗");
        onSaved("");
      } finally {
        setMoving(null);
      }
    });
  };
  return (
    <section className="fcard" aria-label="分派順序">
      <h3>
        分派順序 <InfoTip id="ato-order-help" text="由上而下，第一個規則符合的 Agent 取得任務；它忙碌時任務等待，不會改交給下一個 Agent。調整後立即儲存。" label="分派順序的說明" />
      </h3>
      <LoadBar on={busy} />
      <ol className="ato-order" aria-busy={busy || undefined}>
        {draft.map((name, i) => (
          <li key={name}>
            <span className="ato-n">{i + 1}</span>
            <Txt className="ato-name" value={name} />
            {moving === name && (
              <span className="ato-saving" role="status" aria-label="儲存中">
                <Spinner size={14} />
              </span>
            )}
            <button type="button" className="icon-btn" aria-label={`${name} 上移`} disabled={i === 0 || busy} onClick={() => move(i, -1)}>
              <Icon name="up" />
            </button>
            <button type="button" className="icon-btn" aria-label={`${name} 下移`} disabled={i === draft.length - 1 || busy} onClick={() => move(i, 1)}>
              <Icon name="down" />
            </button>
          </li>
        ))}
        {draft.length === 0 && <li className="dim">沒有 Agent</li>}
      </ol>
    </section>
  );
}

export function Auto() {
  const terms = useApi<TermsView>("/api/terms", POLL);
  const { data, error, initial, refreshing, reload } = useApi<AutoStatusView>("/api/auto", POLL);
  const overview = useOverview();
  const action = useAction();
  const [starting, setStarting] = useState<string | null>(null);
  const [stopping, setStopping] = useState<string | null>(null);
  const refresh = () => {
    reload();
    overview.reload();
  };
  const stop = async (agent: string) => {
    setStopping(agent);
    try {
      await action.run(() => api("/api/auto/stop", { method: "POST", body: { agent } }), `已停止 ${agent} 的 Auto`);
    } finally {
      setStopping(null);
    }
    refresh();
  };
  const now = Date.now();
  return (
    <div className="page">
      <PageTitle icon="play" title="Auto" />
      <CmdBar>
        <Cmd icon="refresh" label="重新整理" onClick={refresh} busy={refreshing} />
      </CmdBar>
      <MessageBar error={action.error ?? error} notice={action.notice} onClose={action.error ? () => action.setError(null) : undefined} />
      <LoadBar on={refreshing && !initial} />
      <TermsCallout view={terms.data} />
      <div className="form ato" aria-busy={initial || undefined}>
        <section className="fcard" aria-label="Agent 狀態">
          <h3>Agent</h3>
          <table className="grid ato-grid">
            <thead>
              <tr>
                <th>Agent</th>
                <th>Environment</th>
                <th>Auto</th>
                <th className="num">並行</th>
                <th className="num">每個任務</th>
                <th className="num">規則</th>
                <th>執行中</th>
              </tr>
            </thead>
            <tbody>
              {(data?.agents ?? []).length === 0 && <Empty cols={7} loading={initial} />}
              {data?.agents.map((a) => {
                const on = a.until_ms !== null && a.until_ms > now;
                return (
                  <tr key={a.name}>
                    <td>
                      <Txt value={a.name} />
                    </td>
                    <td>
                      <Txt value={a.environment} />
                    </td>
                    <td>
                      <span className="ato-auto">
                        <Switch label={`${a.name} 的 Auto`} checked={on} disabled={stopping !== null || action.busy} onChange={(v) => (v ? setStarting(a.name) : void stop(a.name))} />
                        {stopping === a.name ? <Spinner size={14} /> : null}
                        <span className={on ? "ato-on" : "mute"}>{on ? `開啟 · 剩餘 ${formatDuration(secondsLeft(a.until_ms))}` : "關閉"}</span>
                      </span>
                    </td>
                    <td className="num">{a.concurrency}</td>
                    <td className="num">{a.task_minutes} 分</td>
                    <td className="num">{a.rules}</td>
                    <td className="wrap-cell">
                      <RunningList runs={a.running} taskMinutes={a.task_minutes} />
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </section>
        {data && (
          <OrderEditor
            order={data.order}
            onSaved={(msg) => {
              if (msg) action.setNotice(msg);
              reload();
            }}
            onError={action.setError}
          />
        )}
        <section className="fcard" aria-label="等待中">
          <h3>
            等待中
            {data && data.waiting_total > data.waiting.length && <Tip text={`共 ${data.waiting_total} 筆，只列出前 ${data.waiting.length} 筆`} />}
          </h3>
          <table className="grid">
            <thead>
              <tr>
                <th>任務</th>
                <th>目標 Agent</th>
                <th>原因</th>
              </tr>
            </thead>
            <tbody>
              {(data?.waiting ?? []).length === 0 && <Empty cols={3} loading={initial} />}
              {data?.waiting.map((w) => (
                <tr key={w.task_id}>
                  <TaskCell id={w.task_id} title={w.title} />
                  <td>{w.agent ? <Txt value={w.agent} /> : <span className="mute">—</span>}</td>
                  <td className="ellipsis wide dim" title={clean(w.reason)}>
                    <Txt value={waitingReason(w.reason)} />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </section>
        <section className="fcard" aria-label="執行紀錄">
          <h3>
            執行紀錄
            {data && <span className="dim num ato-count">{data.history.length >= HISTORY_LIMIT ? `最近 ${HISTORY_LIMIT} 筆` : `${data.history.length} 筆`}</span>}
            {data && data.history.length >= HISTORY_LIMIT && <InfoTip id="ato-hist" text={`只列最近 ${HISTORY_LIMIT} 筆；更早的在稽核紀錄的「任務事件」`} />}
          </h3>
          <table className="grid">
            <thead>
              <tr>
                <th>任務</th>
                <th>Agent</th>
                <th>開始</th>
                <th>結束</th>
                <th className="num">時間</th>
                <th>結果</th>
              </tr>
            </thead>
            <tbody>
              {(data?.history ?? []).length === 0 && <Empty cols={6} loading={initial} />}
              {data?.history.map((r) => {
                const failed = isFailedResult(r.result);
                return (
                  <tr key={r.run_id} className={failed ? "ato-failed" : undefined}>
                    <TaskCell id={r.task_id} title={r.task_title} />
                    <td>
                      <Txt value={r.agent} />
                    </td>
                    <td className="dim"><When ts={r.started_ms} now={now} /></td>
                    <td className="dim">{r.ended_ms === null ? "執行中" : <When ts={r.ended_ms} now={now} />}</td>
                    <td className="num">{formatDuration(runSeconds(r.started_ms, r.ended_ms, now))}</td>
                    <td className={failed ? "ellipsis wide c-bad" : "ellipsis wide dim"} title={r.result ? clean(r.result) : undefined}>
                      {r.result === null ? <span className="mute">—</span> : failed ? <BadText>{clean(runResultText(r.result))}</BadText> : <Txt value={runResultText(r.result)} />}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </section>
        <section className="fcard" aria-label="開關紀錄">
          <h3>開關紀錄</h3>
          <table className="grid">
            <thead>
              <tr>
                <th>時間</th>
                <th>Agent</th>
                <th>動作</th>
                <th className="num">分鐘</th>
                <th>來源</th>
                <th>操作者</th>
              </tr>
            </thead>
            <tbody>
              {(data?.toggles ?? []).length === 0 && <Empty cols={6} loading={initial} />}
              {data?.toggles.map((t, i) => (
                <tr key={i}>
                  <td className="dim"><When ts={t.ts} now={now} /></td>
                  <td>
                    <Txt value={t.agent} />
                  </td>
                  <td>{OP[t.op] ?? clean(t.op)}</td>
                  <td className="num">{t.minutes ?? "—"}</td>
                  <td>{VIA[t.via] ?? clean(t.via)}</td>
                  <td>
                    <Txt value={t.actor} />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </section>
      </div>
      <AutoStartDialog
        agent={starting}
        auto={data}
        onClose={() => setStarting(null)}
        onStarted={(name) => {
          action.setNotice(`已開啟 ${name} 的 Auto`);
          refresh();
        }}
      />
    </div>
  );
}

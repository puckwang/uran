// 一個 session 的用量：總覽、時間軸、診斷、依 tool 與 subagent。用量分析頁的「Session 詳細」與對話的「對話用量」共用。

import { useMemo } from "react";
import type { TraceView, UsageSessionView } from "../api/types";
import { formatUsd } from "../lib/board";
import { query } from "../lib/format";
import { clean } from "../lib/text";
import { momentText, nearest, timeTicks } from "../lib/timeAxis";
import { addTokens, cacheHit, diagnose, percent, shortTokens, totalTokens } from "../lib/usageStats";
import { useApi } from "../lib/useApi";
import { Waiting } from "./Orbit";
import { ChartProbe, TickText, useWidth, type ChartTip } from "./TimeChart";
import { Dialog, InfoTip, InlineError } from "./ui";

export const usd = (m: number) => formatUsd(m) ?? "$0";

/** 一次呼叫之後 (到下一次呼叫前) 發生的事：壓縮、subagent 啟動、大的 tool 結果 */
export function callEvents(trace: TraceView, subs: readonly TraceView[]): Map<number, ChartTip["rows"][number][]> {
  const ts = trace.calls.map((c) => c.ts_ms);
  const out = new Map<number, ChartTip["rows"][number][]>();
  const add = (at: number | undefined, label: string, value: string) => {
    if (at === undefined || ts.length === 0 || at < ts[0]! || at > ts[ts.length - 1]!) return;
    let i = nearest(ts, at)!;
    if (ts[i]! > at) i--;
    out.set(i, [...(out.get(i) ?? []), { label, value }]);
  };
  for (const c of trace.compactions) add(c, "◆ 壓縮", "");
  for (const s of subs) add(s.calls[0]?.ts_ms, "▲ subagent 啟動", clean(s.id));
  for (const r of trace.large_results) add(r.ts_ms, `● ${clean(r.tool)} 的結果`, `${shortTokens(r.chars)} 字元`);
  return out;
}

/** 提示最多列幾件事 */
const MAX_EVENTS = 5;

/** session 的時間軸：context 折線、output 柱、壓縮點、大的 tool 結果 */
function Timeline({ trace, subs }: { trace: TraceView; subs: readonly TraceView[] }) {
  const [svg, W] = useWidth();
  const events = useMemo(() => callEvents(trace, subs), [trace, subs]);
  const H = 200;
  const calls = trace.calls;
  const first = calls[0];
  const last = calls[calls.length - 1];
  if (!first || !last) return <p className="dim">沒有 API 呼叫</p>;
  const t0 = first.ts_ms;
  const t1 = Math.max(last.ts_ms, t0 + 1);
  const xOf = (ts: number, w: number) => 40 + ((ts - t0) / (t1 - t0)) * (w - 50);
  const x = (ts: number) => xOf(ts, W);
  const maxCtx = Math.max(1, trace.peak_context);
  const maxOut = Math.max(1, ...calls.map((c) => c.tokens.output));
  const y = (v: number) => H - 20 - (v / maxCtx) * (H - 30);
  const starts = subs.map((s) => s.calls[0]?.ts_ms).filter((v): v is number => typeof v === "number" && v >= t0 && v <= t1);
  const tip = (i: number): ChartTip => {
    const c = calls[i]!;
    const more = events.get(i) ?? [];
    return {
      title: momentText(c.ts_ms),
      rows: [
        { label: "context", value: shortTokens(c.context), cls: "us-cr" },
        { label: "output", value: shortTokens(c.tokens.output), cls: "us-out" },
        { label: "Cache hit", value: percent(cacheHit(c.tokens)) },
        { label: "模型", value: clean(c.model) },
        ...(c.tools.length > 0 ? [{ label: "tool", value: [...new Set(c.tools.map(clean))].slice(0, 3).join("、") + (new Set(c.tools).size > 3 ? "…" : "") }] : []),
        ...more.slice(0, MAX_EVENTS),
        ...(more.length > MAX_EVENTS ? [{ label: `還有 ${more.length - MAX_EVENTS} 件`, value: "" }] : []),
      ],
    };
  };
  return (
    <ChartProbe label={`context 的時間軸，${calls.length} 次呼叫，最大 ${shortTokens(trace.peak_context)}，壓縮 ${trace.compactions.length} 次`} n={calls.length} at={(i, w) => xOf(calls[i]!.ts_ms, w)} tip={tip}>
      <svg ref={svg} className="us-trend" height={H} viewBox={`0 0 ${W} ${H}`} role="img" aria-label="context 的時間軸">
        {timeTicks(t0, t1, W - 50).map((t) => (
          <g key={t.ms}>
            <line className="ct-grid" x1={x(t.ms)} x2={x(t.ms)} y1={10} y2={H - 16} />
            <TickText x={x(t.ms)} y={H - 4} min={40} max={W} label={t.label} />
          </g>
        ))}
        {[maxCtx, maxCtx / 2].map((v) => (
          <g key={v}>
            <line className="ct-grid" x1={40} x2={W - 10} y1={y(v)} y2={y(v)} />
            <text x={0} y={y(v) + 4}>{shortTokens(Math.round(v))}</text>
          </g>
        ))}
        {calls.map((c, i) => (
          <rect key={i} className="us-out" opacity={0.5} x={x(c.ts_ms) - 2} y={H - 20 - (c.tokens.output / maxOut) * 40} width={4} height={(c.tokens.output / maxOut) * 40} />
        ))}
        <polyline className="us-ctxline" points={calls.map((c) => `${x(c.ts_ms)},${y(c.context)}`).join(" ")} />
        {trace.compactions.filter((ts) => ts >= t0 && ts <= t1).map((ts, i) => (
          <text key={`c${i}`} className="us-mark-c" x={x(ts) - 4} y={14}>◆</text>
        ))}
        {starts.map((ts, i) => (
          <text key={`s${i}`} className="us-mark-s" x={x(ts) - 4} y={28}>▲</text>
        ))}
        {trace.large_results.filter((r) => r.ts_ms >= t0 && r.ts_ms <= t1).map((r, i) => (
          <circle key={`r${i}`} className="us-mark-r" cx={x(r.ts_ms)} cy={H - 24} r={4} />
        ))}
      </svg>
    </ChartProbe>
  );
}

/** 一個 session 的用量，由紀錄檔讀出 (含 subagent)。none：沒有紀錄時的說明 */
export function SessionDetail({ agent, session, none = "找不到這個 session 的紀錄檔" }: { agent: string; session: string; none?: string }) {
  const { data, loading, error, reload } = useApi<UsageSessionView>(`/api/usage/session${query({ agent, session })}`);
  if (loading && !data) return <Waiting text="讀取用量中" />;
  if (error) return <InlineError error={error} onRetry={reload} />;
  if (!data?.found || !data.main) return <p className="dim">{none}</p>;
  const main = data.main;
  const findings = diagnose(main, data.subagents);
  const all = data.subagents.reduce((t, s) => addTokens(t, s.total), main.total);
  return (
    <div className="us-detail">
      <div className="us-tiles">
        <Tile label="tokens (含 subagent)" value={shortTokens(totalTokens(all))} />
        <Tile label="金額 (估)" value={usd(data.subagents.reduce((n, s) => n + s.cost_micro_usd, main.cost_micro_usd))} />
        <Tile label="Cache hit" value={percent(cacheHit(all))} />
        <Tile label="最大 context" value={shortTokens(main.peak_context)} />
        <Tile label="壓縮次數" value={String(main.compactions.length)} />
        <Tile label="Subagents" value={String(data.subagents.length)} />
      </div>
      <Timeline trace={main} subs={data.subagents} />
      <p className="dim us-legend-line">
        藍線 context、綠柱 output、◆ 壓縮、▲ subagent 啟動、● tool 結果超過 1 萬字元{main.sampled ? "；呼叫太多，已平均取樣" : ""}
        {main.truncated ? "；紀錄太大，只讀了前面" : ""}
      </p>
      {findings.length > 0 && (
        <ul className="us-findings">
          {findings.map((f) => (
            <li key={f.code}>
              <b>{f.text}</b> <span className="dim">→ {f.hint}</span>
            </li>
          ))}
        </ul>
      )}
      <div className="us-grid2">
        {main.tools.length > 0 && (
          <table className="us-table">
            <thead>
              <tr>
                <th>tool</th>
                <th className="num">次數</th>
                <th className="num">結果字元</th>
                <th className="num">最大單筆</th>
              </tr>
            </thead>
            <tbody>
              {main.tools.map((t) => (
                <tr key={t.tool}>
                  <td className="mono">{clean(t.tool)}</td>
                  <td className="num">{t.count}</td>
                  <td className="num">{shortTokens(t.chars)}</td>
                  <td className={t.max_chars > 10_000 ? "num bad" : "num"}>{shortTokens(t.max_chars)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
        {data.subagents.length > 0 && (
          <table className="us-table">
            <thead>
              <tr>
                <th>subagent</th>
                <th>model</th>
                <th className="num">tokens</th>
                <th className="num">金額</th>
              </tr>
            </thead>
            <tbody>
              {data.subagents.map((s) => (
                <tr key={s.id}>
                  <td className="mono">{clean(s.id)}</td>
                  <td className="mono">{clean(s.calls[s.calls.length - 1]?.model ?? "")}</td>
                  <td className="num">{shortTokens(totalTokens(s.total))}</td>
                  <td className="num">{usd(s.cost_micro_usd)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
    </div>
  );
}

export function Tile({ label, value }: { label: string; value: string }) {
  return (
    <div className="us-tile">
      <div className="us-v">{value}</div>
      <div className="us-l">{label}</div>
    </div>
  );
}

/** 對話用量：對話的 id 就是 Claude Code 的 session id。threads：這段對話開過 Thread。打開時才讀 */
export function ChatUsageDialog({ open, agent, id, threads, onClose }: { open: boolean; agent: string; id: string; threads: boolean; onClose: () => void }) {
  return (
    <Dialog open={open} title="對話用量" onClose={onClose} wide>
      <div className="dialog-b us-body">
        {threads && (
          <p className="dim us-legend-line">
            不含 Thread <InfoTip id="chat-usage-threads" text="Thread 是各自的對話，在它的「⋯ → 對話用量」看" label="不含 Thread 的說明" />
          </p>
        )}
        <SessionDetail agent={agent} session={id} none="沒有用量紀錄：剛開始的還沒有，30 天前的已刪除" />
      </div>
    </Dialog>
  );
}

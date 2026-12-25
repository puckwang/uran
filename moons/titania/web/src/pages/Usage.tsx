import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { TokenCounts, TraceView, UsageSessionView, UsageStatsView } from "../api/types";
import { activeCount, Btn, Cmd, CmdBar, Dropdown, Filters, InfoTip, InlineError, LoadBar, PageTitle, SearchBox, Spinner, Tip } from "../components/ui";
import { formatUsd } from "../lib/board";
import { query, shortTime } from "../lib/format";
import { clean } from "../lib/text";
import { addTokens, cacheHit, diagnose, filterSessions, modelTotals, percent, sessionKey, shortTokens, skillTotals, sortSessions, totalTokens, usageTotals, ZERO, type SessionSort } from "../lib/usageStats";
import { useApi } from "../lib/useApi";

type Range = "1h" | "5h" | "24h" | "7d" | "30d";
const RANGES: { value: Range; label: string }[] = [
  { value: "1h", label: "1 小時" },
  { value: "5h", label: "5 小時" },
  { value: "24h", label: "24 小時" },
  { value: "7d", label: "7 天" },
  { value: "30d", label: "30 天" },
];
const PARTS: { key: keyof TokenCounts; label: string; cls: string }[] = [
  { key: "cache_read", label: "cache read", cls: "us-cr" },
  { key: "cache_creation", label: "cache write", cls: "us-cw" },
  { key: "output", label: "output", cls: "us-out" },
  { key: "input", label: "input", cls: "us-in" },
];
const usd = (m: number) => formatUsd(m) ?? "$0";

function Seg<V extends string>({ value, options, onChange, label }: { value: V; options: { value: V; label: string }[]; onChange: (v: V) => void; label: string }) {
  return (
    <div className="us-seg" role="group" aria-label={label}>
      {options.map((o) => (
        <button key={o.value} type="button" aria-pressed={o.value === value} onClick={() => onChange(o.value)}>
          {o.label}
        </button>
      ))}
    </div>
  );
}

function StackBar({ t }: { t: TokenCounts }) {
  const all = totalTokens(t);
  return (
    <div className="us-bar" role="img" aria-label={PARTS.map((p) => `${p.label} ${shortTokens(t[p.key])}`).join("、")}>
      {all > 0 && PARTS.map((p) => <span key={p.key} className={p.cls} style={{ width: `${(t[p.key] / all) * 100}%` }} />)}
    </div>
  );
}

/** 圖的寬度跟著容器 (viewBox 的 1 單位就是 1px)：窄螢幕的文字不會跟著縮小 */
function useWidth(): [(el: SVGSVGElement | null) => (() => void) | undefined, number] {
  const [w, setW] = useState(960);
  const attach = useCallback((el: SVGSVGElement | null) => {
    if (!el) return;
    const measure = () => setW(Math.max(240, Math.round(el.getBoundingClientRect().width)));
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  return [attach, w];
}

/** 每格的堆疊柱與 Cache hit 折線；period：期間的名稱 */
function Trend({ view, period }: { view: UsageStatsView; period: string }) {
  const [svg, W] = useWidth();
  const H = 160;
  const n = view.trend.length;
  const bw = (W - 40) / Math.max(n, 1);
  const max = Math.max(1, ...view.trend.map(totalTokens));
  const hits = view.trend.map((t, i) => ({ i, h: cacheHit(t) })).filter((x): x is { i: number; h: number } => x.h !== null);
  const y = (v: number) => H - 20 - (v / max) * (H - 30);
  const all = view.trend.reduce(addTokens, ZERO);
  const ticks = [...new Set([0, Math.floor(n / 2), n - 1])].filter((i) => i >= 0);
  return (
    <>
    <svg ref={svg} className="us-trend" height={H} viewBox={`0 0 ${W} ${H}`} role="img" aria-label={`過去 ${period}共 ${shortTokens(totalTokens(all))} token：${PARTS.map((p) => `${p.label} ${shortTokens(all[p.key])}`).join("、")}；Cache hit ${percent(cacheHit(all))}`}>
      {view.trend.map((t, i) => {
        let top = H - 20;
        return PARTS.map((p) => {
          const h = (t[p.key] / max) * (H - 30);
          top -= h;
          return <rect key={`${i}-${p.key}`} className={p.cls} x={36 + i * bw + 1} y={top} width={Math.max(bw - 2, bw / 2)} height={h} />;
        });
      })}
      {hits.length > 1 && <polyline className="us-hitline" points={hits.map(({ i, h }) => `${36 + i * bw + bw / 2},${10 + (1 - h) * (H - 30)}`).join(" ")} />}
      <text x={0} y={12}>{shortTokens(max)}</text>
      <text x={0} y={y(0)}>0</text>
      {/* 最後一格靠右對齊：往右畫會超出圖 */}
      {ticks.map((i) => (
        <text key={i} x={i > 0 && i === n - 1 ? W : 36 + i * bw} y={H - 4} textAnchor={i > 0 && i === n - 1 ? "end" : "start"}>
          {shortTime(view.from_ms + i * view.bucket_ms)}
        </text>
      ))}
    </svg>
    <ul className="us-key" aria-hidden="true">
      {PARTS.map((p) => (
        <li key={p.key}>
          <span className={`us-dot ${p.cls}`} />
          {p.label}
        </li>
      ))}
      <li>
        <span className="us-dash" />
        Cache hit (上緣為 100%)
      </li>
    </ul>
    </>
  );
}

/** session 的時間軸：context 折線、output 柱、壓縮點、大的 tool 結果 */
function Timeline({ trace, subs }: { trace: TraceView; subs: readonly TraceView[] }) {
  const [svg, W] = useWidth();
  const H = 200;
  const calls = trace.calls;
  const first = calls[0];
  const last = calls[calls.length - 1];
  if (!first || !last) return <p className="dim">沒有 API 呼叫</p>;
  const t0 = first.ts_ms;
  const t1 = Math.max(last.ts_ms, t0 + 1);
  const x = (ts: number) => 40 + ((ts - t0) / (t1 - t0)) * (W - 50);
  const maxCtx = Math.max(1, trace.peak_context);
  const maxOut = Math.max(1, ...calls.map((c) => c.tokens.output));
  const y = (v: number) => H - 20 - (v / maxCtx) * (H - 30);
  const starts = subs.map((s) => s.calls[0]?.ts_ms).filter((v): v is number => typeof v === "number" && v >= t0 && v <= t1);
  return (
    <svg ref={svg} className="us-trend" height={H} viewBox={`0 0 ${W} ${H}`} role="img" aria-label="context 的時間軸">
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
        <circle key={`r${i}`} className="us-mark-r" cx={x(r.ts_ms)} cy={H - 12} r={4}>
          <title>{`${clean(r.tool)} ${shortTokens(r.chars)} 字元`}</title>
        </circle>
      ))}
      <text x={0} y={12}>{shortTokens(maxCtx)}</text>
      <text x={40} y={H - 2}>{shortTime(t0)}</text>
      <text x={W} y={H - 2} textAnchor="end">{shortTime(t1)}</text>
    </svg>
  );
}

function SessionDetail({ agent, session }: { agent: string; session: string }) {
  const { data, loading, error, reload } = useApi<UsageSessionView>(`/api/usage/session${query({ agent, session })}`);
  if (loading && !data) return <Spinner />;
  if (error) return <InlineError error={error} onRetry={reload} />;
  if (!data?.found || !data.main) return <p className="dim">找不到這個 session 的紀錄檔</p>;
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
      </div>
    </div>
  );
}

function Tile({ label, value }: { label: string; value: string }) {
  return (
    <div className="us-tile">
      <div className="us-v">{value}</div>
      <div className="us-l">{label}</div>
    </div>
  );
}

/** 表格沒有資料的一列 */
function UsEmpty({ cols, children }: { cols: number; children: ReactNode }) {
  return (
    <tr>
      <td colSpan={cols} className="dim">
        {children}
      </td>
    </tr>
  );
}

const NONE: ReadonlySet<string> = new Set();

export function Usage() {
  const [range, setRange] = useState<Range>("5h");
  const [pickedAgent, setAgent] = useState("");
  const [pickedModel, setModel] = useState("");
  const [q, setQ] = useState("");
  const [sort, setSort] = useState<SessionSort>("tokens");
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const [open, setOpen] = useState<{ agent: string; session: string } | null>(null);
  const { data, loading, refreshing, error, reload } = useApi<UsageStatsView>(`/api/usage${query({ range })}`, { poll: true });
  const agents = [...new Set(data?.sessions.map((s) => s.agent) ?? [])].sort();
  const models = [...new Set(data?.sessions.map((s) => s.model ?? "").filter(Boolean) ?? [])].sort();
  // 換期間後選的不在新資料：當成全部 (同下拉顯示的)
  const agent = agents.includes(pickedAgent) ? pickedAgent : "";
  const model = models.includes(pickedModel) ? pickedModel : "";
  // 勾選的同樣只算在新資料中的；換回原本的期間時還在
  const selected = useMemo(() => new Set((data?.sessions ?? []).map(sessionKey).filter((k) => picked.has(k))), [data, picked]);
  // 清單列出符合篩選的全部 (勾了一個還能再勾其他)；合計與圖表只算勾選的
  const listed = useMemo(() => (data ? sortSessions(filterSessions(data.sessions, { agent, model, q, selected: NONE }), sort) : []), [data, agent, model, q, sort]);
  const sessions = useMemo(() => filterSessions(listed, { agent: "", model: "", q: "", selected }), [listed, selected]);
  const clear = () => {
    setAgent("");
    setModel("");
    setQ("");
  };
  const none = data === null || listed.length > 0 ? null : data.sessions.length === 0 ? (
    "這段期間沒有 session"
  ) : (
    <>
      沒有符合的 session <Btn onClick={clear}>清除篩選</Btn>
    </>
  );
  // 伺服器的趨勢與 tool 沒有依 session 分：有篩選時標示是全部的，不匯出
  const filtered = agent !== "" || model !== "" || q.trim() !== "" || selected.size > 0;
  const { count, tokens: sum, cost } = data ? usageTotals(data, sessions, filtered) : { count: 0, tokens: ZERO, cost: 0 };
  const listedMax = data && data.session_count > data.sessions.length ? data.sessions.length : null;
  const byModel = filtered ? modelTotals(sessions) : (data?.models ?? []);
  // skill 依 Agent 分，但沒有依 session 分：其他篩選不影響它
  const skills = data ? skillTotals(data.skills, agent) : [];
  const skillsFiltered = model !== "" || q.trim() !== "" || selected.size > 0;
  const wide = filtered && <span className="tag us-all">全部 session (不受篩選影響)</span>;
  // 詳細在頁尾：開啟後捲過去並移動焦點，關閉後回到那一列
  const detail = useRef<HTMLElement>(null);
  const opener = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (!open) return;
    detail.current?.scrollIntoView({ block: "start" });
    detail.current?.focus({ preventScroll: true });
  }, [open]);
  const closeDetail = () => {
    setOpen(null);
    opener.current?.focus();
  };
  const toggle = (key: string) => {
    const next = new Set(picked);
    if (next.has(key)) next.delete(key);
    else next.add(key);
    setPicked(next);
  };
  const exportJson = () => {
    const blob = new Blob([JSON.stringify({ range, sessions, models: byModel, ...(filtered ? {} : { tools: data?.tools ?? [] }), ...(skillsFiltered ? {} : { skills }) }, null, 2)], { type: "application/json" });
    const a = document.createElement("a");
    a.href = URL.createObjectURL(blob);
    a.download = `uran-usage-${range}.json`;
    // Safari 與 Firefox：連結要在 DOM 中，且下載開始前不可撤銷 blob URL，否則按了沒反應
    document.body.append(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(a.href), 60_000);
  };
  return (
    <div className="page">
      <PageTitle title="用量分析" />
      <CmdBar>
        <Cmd icon="refresh" label="重新整理" onClick={reload} busy={refreshing} />
        <Cmd icon="download" label="匯出 JSON" onClick={exportJson} disabled={!data} />
        <InfoTip id="us-help" text={"token 由 Agent 回報，可能不準；金額依公開單價估計。\n匯出不含對話內容；有篩選時不含 tool，只篩選 Agent 時仍含 Skill。"} label="用量分析的說明" />
      </CmdBar>
      <Filters active={activeCount([[range, "5h"], [agent, ""], [model, ""], [q.trim(), ""]])}>
        <Seg label="期間" value={range} options={RANGES} onChange={setRange} />
        <Dropdown label="Agent" value={agent} options={[{ value: "", label: "全部" }, ...agents.map((a) => ({ value: a, label: clean(a) }))]} onChange={setAgent} />
        <Dropdown label="模型" value={model} options={[{ value: "", label: "全部" }, ...models.map((m) => ({ value: m, label: clean(m) }))]} onChange={setModel} />
        <SearchBox value={q} onChange={setQ} placeholder="搜尋 session / 標題" label="搜尋 session 或標題" />
      </Filters>
      <LoadBar on={refreshing && data !== null} />
      <div className="page-body us-body">
      {selected.size > 0 && (
        <div className="us-chips">
          只看：
          {(data?.sessions ?? []).filter((s) => selected.has(sessionKey(s))).map((s) => (
            <button key={sessionKey(s)} type="button" className="us-chip" onClick={() => toggle(sessionKey(s))} aria-label={`移除 ${clean(s.session)} (${clean(s.agent)})`}>
              {clean(s.title ?? s.session.slice(0, 8))} ✕
            </button>
          ))}
          <button type="button" className="us-chip" onClick={() => setPicked(new Set())}>
            清除
          </button>
        </div>
      )}
      <InlineError error={error} onRetry={reload} />
      {loading && !data ? (
        <Spinner />
      ) : data ? (
        <>
          {filtered && listedMax !== null && <p className="dim us-legend-line">篩選只含 token 最多的 {listedMax} 個 session (共 {data.session_count} 個)</p>}
          <div className="us-tiles">
            <Tile label="Sessions" value={String(count)} />
            <Tile label="Total tokens" value={shortTokens(totalTokens(sum))} />
            <Tile label="Cache hit" value={percent(cacheHit(sum))} />
            <Tile label="金額 (估)" value={usd(cost)} />
            <Tile label="output" value={shortTokens(sum.output)} />
          </div>
          <section className="us-card">
            <h2>趨勢 {wide}</h2>
            <Trend view={data} period={RANGES.find((r) => r.value === range)!.label} />
          </section>
          <div className="us-grid2">
            <section className="us-card">
              <h2>Breakdown</h2>
              <StackBar t={sum} />
              <ul className="us-legend">
                {PARTS.map((p) => (
                  <li key={p.key}>
                    <span className={`us-dot ${p.cls}`} />
                    {p.label} <b>{shortTokens(sum[p.key])}</b> <span className="dim">{percent(totalTokens(sum) > 0 ? sum[p.key] / totalTokens(sum) : null)}</span>
                    {p.key === "cache_creation" && <span className="dim"> · 1h {shortTokens(sum.cache_creation_1h)} / 5m {shortTokens(sum.cache_creation - sum.cache_creation_1h)}</span>}
                  </li>
                ))}
              </ul>
            </section>
            <section className="us-card">
              <h2>
                依模型 {filtered && <Tip tone="info" text="篩選後以 session 彙總：用過多個模型的 session 整段算在最後用的模型" />}
              </h2>
              <table className="us-table">
                <thead>
                  <tr>
                    <th>模型</th>
                    <th className="num">tokens</th>
                    <th className="num">Cache hit</th>
                    <th className="num">金額</th>
                  </tr>
                </thead>
                <tbody>
                  {byModel.length === 0 && <UsEmpty cols={4}>{listed.length === 0 ? none : "沒有資料"}</UsEmpty>}
                  {byModel.map((m) => (
                    <tr key={m.model}>
                      <td className="mono">{clean(m.model) || "—"}</td>
                      <td className="num">{shortTokens(totalTokens(m.tokens))}</td>
                      <td className="num">{percent(cacheHit(m.tokens))}</td>
                      <td className="num">{usd(m.cost_micro_usd)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </section>
          </div>
          <section className="us-card">
            <h2>
              Sessions {listedMax !== null && <span className="tag">前 {listedMax} 個，共 {data.session_count} 個</span>} <Seg label="排序" value={sort} onChange={setSort} options={[{ value: "tokens", label: "依 token" }, { value: "cost", label: "依金額" }, { value: "hit", label: "Cache hit 低的在前" }]} />
            </h2>
            <div className="us-scroll">
              <table className="us-table">
                <thead>
                  <tr>
                    <th aria-label="選取" />
                    <th>Session</th>
                    <th>Agent</th>
                    <th>模型</th>
                    <th className="num">最後</th>
                    <th className="num">tokens</th>
                    <th className="num">Cache hit</th>
                    <th className="num">金額</th>
                    <th className="num">回合</th>
                    <th className="num">tool</th>
                  </tr>
                </thead>
                <tbody>
                  {none && <UsEmpty cols={10}>{none}</UsEmpty>}
                  {listed.map((s) => {
                    const hit = cacheHit(s.tokens);
                    return (
                      <tr key={sessionKey(s)} className={selected.has(sessionKey(s)) ? "picked" : ""}>
                        <td>
                          <input type="checkbox" checked={selected.has(sessionKey(s))} onChange={() => toggle(sessionKey(s))} aria-label={`只看 ${clean(s.session)} (${clean(s.agent)})`} />
                        </td>
                        <td>
                          <button type="button" className="us-link" aria-expanded={open?.agent === s.agent && open.session === s.session} onClick={(e) => {
                            opener.current = e.currentTarget;
                            setOpen({ agent: s.agent, session: s.session });
                          }}>
                            {clean(s.title ?? s.session.slice(0, 8))}
                          </button>{" "}
                          <span className="dim mono">{s.session.slice(0, 8)}</span>
                        </td>
                        <td>{clean(s.agent)}</td>
                        <td className="mono">{clean(s.model ?? "")}</td>
                        <td className="num">{shortTime(s.last_ms)}</td>
                        <td className="num">{shortTokens(totalTokens(s.tokens))}</td>
                        <td className={hit !== null && hit < 0.9 ? "num bad" : "num"}>{percent(hit)}</td>
                        <td className="num">{usd(s.cost_micro_usd)}</td>
                        <td className="num">{s.turns}</td>
                        <td className="num">
                          {s.tools}
                          {s.tool_failures > 0 && <span className="bad"> ({s.tool_failures})</span>}
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          </section>
          <section className="us-card">
            <h2>
              依 Skill <Tip tone="info" text="Agent 自己用的，加上你輸入 /名稱 用的" />
              {skillsFiltered && <span className="tag us-all">只受 Agent 篩選影響</span>}
            </h2>
            <div className="us-scroll">
              <table className="us-table">
                <thead>
                  <tr>
                    <th>Skill</th>
                    <th className="num">次數</th>
                    <th className="num">你輸入的</th>
                    <th className="num">失敗</th>
                    <th className="num">最後使用</th>
                    <th>Agent</th>
                  </tr>
                </thead>
                <tbody>
                  {skills.length === 0 && <UsEmpty cols={6}>這段期間沒有用過 Skill</UsEmpty>}
                  {skills.map((s) => (
                    <tr key={s.skill}>
                      <td className="mono">{clean(s.skill)}</td>
                      <td className="num">{s.count}</td>
                      <td className="num">{s.typed}</td>
                      <td className={s.failures > 0 ? "num bad" : "num"}>{s.failures}</td>
                      <td className="num">{shortTime(s.last_ms)}</td>
                      <td>{s.agents.map(clean).join("、")}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </section>
          <section className="us-card">
            <h2>依 tool {wide}</h2>
            <table className="us-table">
              <thead>
                <tr>
                  <th>tool</th>
                  <th className="num">次數</th>
                  <th className="num">失敗</th>
                </tr>
              </thead>
              <tbody>
                {data.tools.map((t) => (
                  <tr key={t.tool}>
                    <td className="mono">{clean(t.tool)}</td>
                    <td className="num">{t.count}</td>
                    <td className={t.failures > 0 ? "num bad" : "num"}>{t.failures}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </section>
          {open && (
            <section ref={detail} tabIndex={-1} className="us-card" aria-label="Session 詳細">
              <h2>
                Session 詳細：{clean(data.sessions.find((s) => sessionKey(s) === sessionKey(open))?.title ?? open.session)}
                <Btn onClick={closeDetail}>關閉</Btn>
              </h2>
              <SessionDetail key={`${open.agent}/${open.session}`} agent={open.agent} session={open.session} />
            </section>
          )}
        </>
      ) : null}
      </div>
    </div>
  );
}

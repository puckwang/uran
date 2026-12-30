import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { TokenCounts, UsageStatsView } from "../api/types";
import { HostLate } from "../components/HostLate";
import { TalkCard } from "../components/TalkMap";
import { Waiting } from "../components/Orbit";
import { SessionDetail, Tile, usd } from "../components/SessionUsage";
import { ChartProbe, TickText, useWidth, type ChartTip } from "../components/TimeChart";
import { activeCount, Btn, Cmd, CmdBar, Dropdown, Filters, InfoTip, InlineError, LoadBar, PageTitle, SearchBox, Tip } from "../components/ui";
import { query, shortTime } from "../lib/format";
import { AGENT_USAGE_QUERY, USAGE_QUERY, type UsageQuery, type UsageRange } from "../lib/router";
import { useUrlFilter } from "../lib/urlFilter";
import { HERE, hostOf, HostScope, HostTag, useHost, useHref, useJoined, type HostName } from "../lib/hosts";
import { clean } from "../lib/text";
import { addTokens, cacheHit, filterSessions, joinUsage, modelTotals, percent, sessionKey, shortTokens, skillTotals, sortSessions, totalTokens, usageTotals, ZERO, type JoinedUsage, type SessionSort } from "../lib/usageStats";
import { spanText, timeTicks } from "../lib/timeAxis";

const RANGES: { value: UsageRange; label: string }[] = [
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

/** 每格的堆疊柱與 Cache hit 折線；period：期間的名稱 */
function Trend({ view, period }: { view: Pick<UsageStatsView, "trend" | "from_ms" | "bucket_ms">; period: string }) {
  const [svg, W] = useWidth();
  const H = 160;
  const n = view.trend.length;
  const bw = (W - 40) / Math.max(n, 1);
  const max = Math.max(1, ...view.trend.map(totalTokens));
  const hits = view.trend.map((t, i) => ({ i, h: cacheHit(t) })).filter((x): x is { i: number; h: number } => x.h !== null);
  const y = (v: number) => H - 20 - (v / max) * (H - 30);
  const all = view.trend.reduce(addTokens, ZERO);
  const end = view.from_ms + n * view.bucket_ms;
  const x = (ms: number) => 36 + ((ms - view.from_ms) / (end - view.from_ms)) * (W - 40);
  const summary = `過去 ${period}共 ${shortTokens(totalTokens(all))} token：${PARTS.map((p) => `${p.label} ${shortTokens(all[p.key])}`).join("、")}；Cache hit ${percent(cacheHit(all))}`;
  const tip = (i: number): ChartTip => {
    const t = view.trend[i]!;
    const from = view.from_ms + i * view.bucket_ms;
    return {
      title: spanText(from, from + view.bucket_ms),
      rows: [...PARTS.map((p) => ({ label: p.label, value: shortTokens(t[p.key]), cls: p.cls })), { label: "Cache hit", value: percent(cacheHit(t)) }],
    };
  };
  return (
    <>
    <ChartProbe label={`趨勢，${summary}`} n={n} at={(i, w) => 36 + ((i + 0.5) * (w - 40)) / n} band={(w) => (w - 40) / n} tip={tip}>
    <svg ref={svg} className="us-trend" height={H} viewBox={`0 0 ${W} ${H}`} role="img" aria-label={summary}>
      {timeTicks(view.from_ms, end, W - 40).map((t) => (
        <g key={t.ms}>
          <line className="ct-grid" x1={x(t.ms)} x2={x(t.ms)} y1={10} y2={H - 16} />
          <TickText x={x(t.ms)} y={H - 4} min={36} max={W} label={t.label} />
        </g>
      ))}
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
      <text x={0} y={y(max / 2) + 4}>{shortTokens(Math.round(max / 2))}</text>
      <line className="ct-grid" x1={36} x2={W - 4} y1={y(max / 2)} y2={y(max / 2)} />
      <text x={0} y={y(0)}>0</text>
    </svg>
    </ChartProbe>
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

/** `from`：這次的網址 (lib/urlFilter) */
export function Usage({ filter = USAGE_QUERY, from }: { filter?: UsageQuery; from?: object }) {
  const href = useHref();
  const [f, set] = useUrlFilter(from, filter, (f) => href({ page: "usage", filter: f }));
  return (
    <div className="page">
      <PageTitle title="用量分析" />
      <UsageView f={f} set={set} />
    </div>
  );
}

/** 用量的篩選與內容。`only`：只看這個 Agent (Agent 頁的「用量」)，沒有 Agent 的篩選與欄位；它的 `note` 在標題旁，`refresh` 換了就重新讀取 */
export function UsageView({ f, set, only }: { f: UsageQuery; set: (patch: Partial<UsageQuery>) => void; only?: { agent: string; note: ReactNode; refresh: number } }) {
  const scope = useHost();
  const { range, model: pickedModel, tool, q } = f;
  const agent = only?.agent ?? f.agent;
  const [sort, setSort] = useState<SessionSort>("tokens");
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const [open, setOpen] = useState<{ host: HostName; agent: string; session: string } | null>(null);
  const { data, loading, refreshing, error, reload } = useJoined<JoinedUsage>(`/api/usage${query({ range, agent, tool })}`, joinUsage, { poll: true });
  const refresh = only?.refresh ?? 0;
  useEffect(() => {
    if (refresh > 0) reload();
  }, [refresh, reload]);
  // Agent 與 tool 由伺服器篩選；選的在這段期間沒有用量時仍列出來
  const agents = [...new Set([...(data?.agents ?? []), ...(agent === "" ? [] : [agent])])].sort();
  const tools = [...new Set([...(data?.tool_names ?? []), ...(tool === "" ? [] : [tool])])].sort();
  const models = [...new Set(data?.sessions.map((s) => s.model ?? "").filter(Boolean) ?? [])].sort();
  // 換期間後選的不在新資料：當成全部 (同下拉顯示的)
  const model = models.includes(pickedModel) ? pickedModel : "";
  // 勾選的同樣只算在新資料中的；換回原本的期間時還在
  const selected = useMemo(() => new Set((data?.sessions ?? []).map(sessionKey).filter((k) => picked.has(k))), [data, picked]);
  // 清單列出符合篩選的全部 (勾了一個還能再勾其他)；合計與圖表只算勾選的
  const listed = useMemo(() => (data ? sortSessions(filterSessions(data.sessions, { model, q, selected: NONE }), sort) : []), [data, model, q, sort]);
  const sessions = useMemo(() => filterSessions(listed, { model: "", q: "", selected }), [listed, selected]);
  const clear = () => set({ agent: "", model: "", tool: "", q: "" });
  const none = data === null || listed.length > 0 ? null : data.sessions.length === 0 && tool === "" && (only !== undefined || agent === "") ? (
    "這段期間沒有 session"
  ) : (
    <>
      沒有符合的 session <Btn onClick={clear}>清除篩選</Btn>
    </>
  );
  // 伺服器的趨勢、tool 與 skill 沒有依 session 分：模型、關鍵字、勾選不影響它們，標示出來且不匯出
  const filtered = model !== "" || q.trim() !== "" || selected.size > 0;
  const { count, tokens: sum, cost } = data ? usageTotals(data, sessions, filtered) : { count: 0, tokens: ZERO, cost: 0 };
  const listedMax = data && data.session_count > data.sessions.length ? data.sessions.length : null;
  const byModel = filtered ? modelTotals(sessions) : (data?.models ?? []);
  const skills = data ? skillTotals(data.skills) : [];
  const wide = filtered && <span className="tag us-all">{only ? "只受期間與 tool 篩選影響" : "只受期間、Agent 與 tool 篩選影響"}</span>;
  // 誰找誰沒有記 tool
  const talksWide = (filtered || tool !== "") && <span className="tag us-all">{only ? "只受期間篩選影響" : "只受期間與 Agent 篩選影響"}</span>;
  const talks = data && <TalkCard view={data.talks} note={talksWide} />;
  // 詳細在頁尾：開啟後捲過去並移動焦點，關閉後回到那一列
  const detail = useRef<HTMLElement>(null);
  const opener = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (!open) return;
    detail.current?.scrollIntoView({ block: "start" });
    detail.current?.focus({ preventScroll: true });
  }, [open]);
  const isOpen = (s: { host?: string; agent: string; session: string }) => open !== null && open.host === hostOf(scope, s) && open.agent === s.agent && open.session === s.session;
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
    const blob = new Blob([JSON.stringify({ range, ...(agent === "" ? {} : { agent }), ...(tool === "" ? {} : { tool }), sessions, models: byModel, ...(filtered ? {} : { tools: data?.tools ?? [], skills }) }, null, 2)], { type: "application/json" });
    const a = document.createElement("a");
    a.href = URL.createObjectURL(blob);
    a.download = `uran-usage-${agent === "" ? "" : `${agent}-`}${range}.json`;
    // Safari 與 Firefox：連結要在 DOM 中，且下載開始前不可撤銷 blob URL，否則按了沒反應
    document.body.append(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(a.href), 60_000);
  };
  const help = <InfoTip id="us-help" text={"token 由 Agent 回報，可能不準；金額依公開單價估計。\n選 tool 時，只算用過它的 session。\n匯出不含對話內容；篩選模型、關鍵字或勾選 session 時不含 tool 與 Skill。"} label="用量分析的說明" />;
  return (
    <>
      {only ? (
        <h2 className="ag-h">
          用量 {help} {only.note}
          <span className="sp" />
          <Btn onClick={exportJson} disabled={!data}>
            匯出 JSON
          </Btn>
        </h2>
      ) : (
        <CmdBar>
          <Cmd icon="refresh" label="重新整理" onClick={reload} busy={refreshing} />
          <Cmd icon="download" label="匯出 JSON" onClick={exportJson} disabled={!data} />
          {help}
        </CmdBar>
      )}
      <Filters active={activeCount([[range, only ? AGENT_USAGE_QUERY.range : USAGE_QUERY.range], [only ? "" : agent, ""], [model, ""], [tool, ""], [q.trim(), ""]])}>
        <Seg label="期間" value={range} options={RANGES} onChange={(v) => set({ range: v })} />
        {!only && <Dropdown label="Agent" value={agent} options={[{ value: "", label: "全部" }, ...agents.map((a) => ({ value: a, label: clean(a) }))]} onChange={(v) => set({ agent: v })} />}
        <Dropdown label="模型" value={model} options={[{ value: "", label: "全部" }, ...models.map((m) => ({ value: m, label: clean(m) }))]} onChange={(v) => set({ model: v })} />
        <Dropdown label="tool" value={tool} options={[{ value: "", label: "全部" }, ...tools.map((t) => ({ value: t, label: clean(t) }))]} onChange={(v) => set({ tool: v })} />
        <SearchBox value={q} onChange={(v) => set({ q: v })} placeholder="搜尋 session / 標題" label="搜尋 session 或標題" />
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
        <Waiting text="統計用量中" />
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
          <HostLate what="sum" />
          {data.by_host && (
            <section className="us-card">
              <h2>依主機 {wide}</h2>
              <div className="us-scroll">
              <table className="us-table">
                <thead>
                  <tr>
                    <th>主機</th>
                    <th className="num">Sessions</th>
                    <th className="num">tokens</th>
                    <th className="num">Cache hit</th>
                    <th className="num">金額</th>
                  </tr>
                </thead>
                <tbody>
                  {data.by_host.map((h) => (
                    <tr key={h.host ?? HERE}>
                      <td>
                        <HostTag host={h.host} here />
                      </td>
                      <td className="num">{h.count}</td>
                      <td className="num">{shortTokens(totalTokens(h.tokens))}</td>
                      <td className="num">{percent(cacheHit(h.tokens))}</td>
                      <td className="num">{usd(h.cost)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
              </div>
            </section>
          )}
          <section className="us-card">
            <h2>趨勢 {wide}</h2>
            <Trend view={data} period={RANGES.find((r) => r.value === range)!.label} />
          </section>
          {!only && talks}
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
              <div className="us-scroll">
              <table className="us-table">
                <thead>
                  <tr>
                    <th>模型</th>
                    <th className="num">tokens</th>
                    {PARTS.map((p) => (
                      <th key={p.key} className="num">{p.label}</th>
                    ))}
                    <th className="num">Cache hit</th>
                    <th className="num">金額</th>
                  </tr>
                </thead>
                <tbody>
                  {byModel.length === 0 && <UsEmpty cols={8}>{listed.length === 0 ? none : "沒有資料"}</UsEmpty>}
                  {byModel.map((m) => (
                    <tr key={m.model}>
                      <td className="mono">{clean(m.model) || "—"}</td>
                      <td className="num">{shortTokens(totalTokens(m.tokens))}</td>
                      {PARTS.map((p) => (
                        <td key={p.key} className="num">{shortTokens(m.tokens[p.key])}</td>
                      ))}
                      <td className="num">{percent(cacheHit(m.tokens))}</td>
                      <td className="num">{usd(m.cost_micro_usd)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
              </div>
            </section>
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
                    {!only && <th>Agent</th>}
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
                  {none && <UsEmpty cols={only ? 9 : 10}>{none}</UsEmpty>}
                  {listed.map((s) => {
                    const hit = cacheHit(s.tokens);
                    return (
                      <tr key={sessionKey(s)} className={selected.has(sessionKey(s)) ? "picked" : ""}>
                        <td>
                          <input type="checkbox" checked={selected.has(sessionKey(s))} onChange={() => toggle(sessionKey(s))} aria-label={`只看 ${clean(s.session)} (${clean(s.agent)})`} />
                        </td>
                        <td>
                          <button type="button" className="us-link" aria-expanded={isOpen(s)} onClick={(e) => {
                            opener.current = e.currentTarget;
                            setOpen({ host: hostOf(scope, s), agent: s.agent, session: s.session });
                          }}>
                            {clean(s.title ?? s.session.slice(0, 8))}
                          </button>{" "}
                          <span className="dim mono">{s.session.slice(0, 8)}</span>
                        </td>
                        {!only && (
                          <td>
                            {clean(s.agent)} <HostTag host={s.host} />
                          </td>
                        )}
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
              {wide}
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
                    {!only && <th>Agent</th>}
                  </tr>
                </thead>
                <tbody>
                  {skills.length === 0 && <UsEmpty cols={only ? 5 : 6}>這段期間沒有用過 Skill</UsEmpty>}
                  {skills.map((s) => (
                    <tr key={s.skill}>
                      <td className="mono">{clean(s.skill)}</td>
                      <td className="num">{s.count}</td>
                      <td className="num">{s.typed}</td>
                      <td className={s.failures > 0 ? "num bad" : "num"}>{s.failures}</td>
                      <td className="num">{shortTime(s.last_ms)}</td>
                      {!only && <td>{s.agents.map(clean).join("、")}</td>}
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
                {data.tools.length === 0 && <UsEmpty cols={3}>這段期間沒有用過 tool</UsEmpty>}
                {data.tools.map((t) => (
                  <tr key={t.tool}>
                    <td className="mono">
                      <button type="button" className="us-link" aria-pressed={t.tool === tool} onClick={() => set({ tool: t.tool === tool ? "" : t.tool })} title={t.tool === tool ? "看全部 tool" : "只算用過它的 session"}>
                        {clean(t.tool)}
                      </button>
                    </td>
                    <td className="num">{t.count}</td>
                    <td className={t.failures > 0 ? "num bad" : "num"}>{t.failures}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </section>
          {/* 一個 Agent 的先看模型與 tool */}
          {only && talks}
          {open && (
            <section ref={detail} tabIndex={-1} className="us-card" aria-label="Session 詳細">
              <h2>
                Session 詳細：{clean(data.sessions.find(isOpen)?.title ?? open.session)}
                <Btn onClick={closeDetail}>關閉</Btn>
              </h2>
              <HostScope host={open.host}>
                <SessionDetail key={`${open.host ?? ""}/${open.agent}/${open.session}`} agent={open.agent} session={open.session} />
              </HostScope>
            </section>
          )}
        </>
      ) : null}
      </div>
    </>
  );
}

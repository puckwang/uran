import { HostLate } from "../components/HostLate";
import { joinSummary, useAt, useEach, useMergedLog } from "../lib/auditLog";
import { apiOn, HERE, HostTag, ItemScope, useHost, useHosts, useHref, useMerging, type Href, type HostApi, type HostName, type OnHost } from "../lib/hosts";
import { Fragment, useEffect, useState, type ReactNode } from "react";
import { api as localApi } from "../api/client";
import type { AgentView, AuditPage, AuditRecord, AuditSummary, DashboardView, EnvironmentView, HostCategory, HostOrigin, NetworkEntry, PackageEntry, RecordKind, RecordOutcome } from "../api/types";
import { BadText, Btn, Cmd, CmdBar, Confirm, Dot, activeCount, Dropdown, Empty, Filters, LoadBar, MessageBar, PageTitle, Pager, SearchBox, SubNav, Txt } from "../components/ui";
import { HOST_EVENTS, hostEventLabel, toolLabel } from "../lib/coreText";
import { domainCovered, envHasDomain, envHasPackage, packageCovered } from "../lib/environments";
import { formatNumber, formatTime, query, withDays } from "../lib/format";
import { gitlabEventText, gitlabFields, gitlabResultLabel, isBadOutcome, isBadStatus, isGitlabEvent, hostFields, kvLabel, loginEventText, originText, outcomeText, summaryFields } from "../lib/labels";
import { clampPage, MAX_PAGE, pageCount, usePageSize } from "../lib/paging";
import { AUDIT_DAYS, AUDIT_TABS, href as localLink, mergedPage, RECORD_OUTCOMES, type AuditFilter, type AuditTab, type EnvSection, type Route } from "../lib/router";
import { useUrlFilter } from "../lib/urlFilter";
import { LogViewer } from "./System";
import { eventText } from "../lib/taskList";
import { clean } from "../lib/text";
import { useAction, useApi } from "../lib/useApi";
import { PackageName } from "../components/PackageName";
import { checkAuditQuery, checkDomain, checkPackage, exactPorts, isEcosystem } from "../lib/validate";
import { RefText } from "../components/RefText";

const TAB_LABEL: Record<AuditTab, string> = {
  summary: "摘要",
  host: "管理操作",
  tasks: "任務事件",
  tools: "Tool",
  rejected: "拒絕的操作",
  hosts: "網站",
  packages: "套件",
  runs: "任務執行 log",
  daemon: "Daemon log",
};
const DAYS = AUDIT_DAYS.map((value) => ({ value: value as number, label: `過去 ${value} 天` }));
/** 各分頁預設的時間 (摘要為 1 天) */
const RECENT = 7;
const OUTCOMES: Record<RecordOutcome, string> = { failed: "失敗", blocked: "封鎖", denied: "拒絕" };
const CATEGORIES: { value: HostCategory; label: string }[] = [
  { value: "main", label: "變更與登入" },
  { value: "changes", label: "變更" },
  { value: "logins", label: "登入" },
  { value: "views", label: "查看" },
  { value: "gitlab", label: "GitLab 操作" },
  { value: "all", label: "全部" },
];
const ORIGINS: { value: HostOrigin; label: string }[] = [
  { value: "all", label: "全部" },
  { value: "cli", label: "CLI" },
  { value: "web", label: "WebUI" },
  { value: "daemon", label: "daemon" },
];

/** 事件名稱篩選：空白或 1 到 64 個 a-z、_ */
export function checkEventName(s: string): string | null {
  return /^[a-z_]{0,64}$/.test(s) ? null : "沒有這個事件：從清單選，或輸入代碼 (只能用 a-z 與 _)";
}

/** 事件篩選的選項：畫面上的中文名稱與代碼 */
const EVENT_OPTIONS = [...HOST_EVENTS, "web_login", "web_login_failed", "web_login_failed_suppressed", "web_logout", "gitlab", "gitlab_api", "gitlab_api_dropped", "github_api", "github_api_dropped"].map((code) => ({ value: hostEventText(code), note: code }));

/** 輸入的中文名稱 → 事件代碼；不是清單上的名稱照原文 (代碼) */
export function eventCode(s: string): string {
  const t = s.trim();
  return EVENT_OPTIONS.find((o) => o.value === t)?.note ?? t;
}

/** agent 名稱篩選：空白或 agent 名稱規則 */
export function checkAgentName(s: string): string | null {
  return s === "" || /^[a-z][a-z0-9-]{0,31}$/.test(s) ? null : "小寫英文字母開頭，只能用 a-z、0-9、-";
}

/** 網站紀錄的 host[:port] → 加入白名單的網域 (只去掉 port) */
export function domainOfHost(host: string): string {
  return host.replace(/:[0-9]{1,5}$/, "");
}

/**
 * 被封鎖的連線可以加入白名單的項目。egress 只放行網域的 80 (GET 等)、443；其他 port、CONNECT 80、IP 與內網名稱加 `host:port`
 * (IP 只加用到的 port)。回傳項目，或不能允許的原因。
 */
export function blockedByAllowlist(host: string, method: string): { domain: string } | { why: string } {
  const m = /:([0-9]{1,5})$/.exec(host);
  const port = m ? Number(m[1]) : method === "CONNECT" ? null : 80;
  if (port === null) return { why: "沒有 port，無法判斷" };
  const plain = domainOfHost(host);
  const web = port === 443 || (port === 80 && method !== "CONNECT");
  const entry = web && exactPorts(plain) === null && checkDomain(plain) === null ? plain : `${plain}:${port}`;
  const err = checkDomain(entry);
  return err ? { why: err } : { domain: entry };
}

/** 套件紀錄的 detail (`<動作> <版本>`) → 版本；沒有版本 (`-`) 時為 — */
export function versionOf(detail: string): string {
  const v = detail.slice(detail.lastIndexOf(" ") + 1);
  return v === "" || v === "-" ? "—" : v;
}

/** 一份紀錄。單一台為伺服器分頁：換篩選或每頁筆數時回到第 1 頁，資料變少時回到最後一頁；看全部時往下接著讀 */
function useLog<T extends { ts: string }>(path: string, params: Record<string, string | number>, filterKey: string) {
  const [page, setPage] = useState(1);
  const [size] = usePageSize();
  const merging = useMerging();
  const reset = `${filterKey}|${size}`;
  const [last, setLast] = useState(reset);
  if (reset !== last) {
    setLast(reset);
    setPage(1);
  }
  const url = (n: number) => `${path}${query({ ...params, page: n, size })}`;
  const one = useApi<{ entries: T[]; total: number }>(merging ? null : url(page), { keep: true, keepKey: reset });
  const all = useMergedLog<T>(merging ? url : null, size);
  const total = one.data?.total ?? 0;
  const pages = Math.min(MAX_PAGE, pageCount(total, size));
  useEffect(() => {
    if (one.data && page > pages) setPage(Math.max(1, pages));
  }, [one.data, page, pages]);
  if (merging)
    return {
      entries: all.entries,
      state: { data: all.read ? all.entries : null, initial: all.loading && !all.read, error: all.error, reload: all.reload },
      refreshing: all.loading,
      page: 0,
      late: <HostLate what="log" seen={(h) => all.seen.get(h) ?? null} />,
      pager: all.more && (
        <div className="au-next">
          <Btn className="sm" busy={all.busy} onClick={all.older}>
            顯示更早的
          </Btn>
        </div>
      ),
    };
  return {
    entries: (one.data?.entries ?? []) as OnHost<T>[],
    state: one,
    refreshing: one.refreshing,
    page,
    late: null,
    pager: <Pager page={page} pages={pages} total={total} onPage={(n) => setPage(clampPage(n, pages))} />,
  };
}

type AuditRoute = Extract<Route, { page: "audit" }>;
type Filter = AuditFilter & { q: string };

/** 這個分頁的篩選，寫進網址。連過來看某一台的項目時留在那一台；其他情況輸入關鍵字仍看選的主機 */
function useAuditFilter(route: AuditRoute): [Filter, (patch: Partial<Filter>) => void] {
  const href = useHref();
  const wide = useHosts().length > 0 && mergedPage(route);
  return useUrlFilter<Filter>(route, { ...route.filter, q: route.q }, ({ q, ...filter }) => href({ page: "audit", tab: route.tab, q, ...(wide ? { all: true } : {}), filter }));
}
/** 選了預設值時不記 */
const unless = <T,>(v: T, none: T): T | undefined => (v === none ? undefined : v);

/** 關鍵字：送出時檢查 (與伺服器相同的規則) */
function useKeyword(q: string, setQ: (q: string) => void) {
  const [draft, setDraft] = useState(q);
  const [err, setErr] = useState<string | null>(null);
  const submit = () => {
    const e = checkAuditQuery(draft);
    setErr(e);
    if (!e) setQ(draft);
  };
  // 清空 (含搜尋框的 ×) 時立即取消篩選，不必再按 Enter
  const change = (v: string) => {
    setDraft(v);
    if (v !== "") return;
    setErr(null);
    setQ("");
  };
  return { draft, setDraft: change, q, err, submit };
}

/** 日期標題列 (同一天的列只顯示時間) */
function DayRow({ day, cols }: { day: string; cols: number }) {
  return (
    <tr className="au-day">
      <th colSpan={cols + (useMerging() ? 1 : 0)} scope="colgroup">
        {day}
      </th>
    </tr>
  );
}

/** 時間欄：只有時間，完整時間在 title */
function TimeCell({ ts, time, host }: { ts: string; time: string; host?: string }) {
  const merging = useMerging();
  return (
    <>
      <td className="dim au-time" title={formatTime(ts)}>
        {time}
      </td>
      {merging && <td className="au-hostc"><HostTag host={host} here /></td>}
    </>
  );
}

/** 主機稽核的事件代碼 → 中文；不認得的照原文 */
export function hostEventText(event: string): string {
  if (isGitlabEvent(event)) return clean(gitlabEventText(event));
  return hostEventLabel(event) ?? clean(event.startsWith("web_log") ? loginEventText(event, new Map()) : event);
}

/** 事件：認得的代碼以中文顯示，代碼在 title */
function EventName({ event }: { event: string }) {
  const text = hostEventText(event);
  return <span title={text === clean(event) || isGitlabEvent(event) ? undefined : clean(event)}>{text}</span>;
}

/** Tool：uran 的 MCP tool 以中文短名顯示，MCP 名稱在 title */
function ToolName({ name }: { name: string }) {
  const zh = toolLabel(name);
  if (zh === null) return <Txt value={name} />;
  return <span title={clean(name)}>{zh}</span>;
}

/** 看全部時多一欄主機 */
const HostTh = () => (useMerging() ? <th>主機</th> : null);

/** `cols`：不含主機欄 */
function Table({ head, cols: own, state, empty, children }: { head: ReactNode; cols: number; state: { data: unknown; initial: boolean; error: string | null; reload: () => void }; empty: boolean; children: ReactNode }) {
  const loading = state.initial;
  const cols = own + (useMerging() ? 1 : 0);
  return (
    <>
    <LoadBar on={loading && !empty} />
    <div className="tablewrap">
      <table className="grid mono au-table t-cards">
        <thead>
          <tr>{head}</tr>
        </thead>
        <tbody>
          {empty && <Empty cols={cols} loading={loading} error={state.data === null ? state.error : null} onRetry={state.reload} />}
          {children}
        </tbody>
      </table>
    </div>
    </>
  );
}

function Summary({ route }: { route: AuditRoute }) {
  const href = useHref();
  const [{ days = 1 }, set] = useAuditFilter(route);
  const merging = useMerging();
  const path = `/api/audit/summary${query({ days })}`;
  const one = useApi<AuditSummary>(merging ? null : path);
  const each = useEach<AuditSummary>(path);
  const data = !merging ? one.data : each.parts.length > 0 ? joinSummary(each.parts) : null;
  const { error, reload } = merging ? each : one;
  // 點了到對應的分頁，時間相同 (無法解析的沒有分頁)；數字到篩選好的清單
  const items: [string, number | undefined, number | undefined, RecordOutcome | null, AuditTab | null][] = [
    ["Tool 呼叫", data?.tool_calls, data?.tool_failures, "failed", "tools"],
    ["拒絕的操作", data?.rejected_tools, undefined, null, "rejected"],
    ["對外連線", data?.egress, data?.egress_blocked, "blocked", "hosts"],
    ["套件請求", data?.package_requests, data?.package_denied, "denied", "packages"],
    ["無法解析", data?.unparsed, undefined, null, null],
  ];
  const to = (tab: AuditTab, outcome?: RecordOutcome) => href({ page: "audit", tab, q: "", filter: { days: unless(days, RECENT), outcome } });
  return (
    <>
      <CmdBar>
        <Cmd icon="refresh" label="重新整理" onClick={reload} busy={merging ? each.loading : one.refreshing} />
      </CmdBar>
      <MessageBar error={error} />
      <Filters>
        <Dropdown label="時間" value={days} options={DAYS} onChange={(v) => set({ days: unless(v, 1) })} />
      </Filters>
      <HostLate what="log" seen={(h) => each.seen.get(h) ?? null} />
      <div className="page-body">
        <div className="au-sum">
          {items.map(([label, n, bad, outcome, tab]) => (
            <section key={label} className={tab ? "w au-card au-card-link" : "w au-card"} aria-label={label}>
              <div className="cap">{tab ? <a href={to(tab)}>{label}</a> : label}</div>
              <div className="big">{n !== undefined ? formatNumber(n) : data ? 0 : <span className="skel skel-big" aria-hidden="true" />}</div>
              {bad !== undefined && outcome && tab && (
                <div className={bad > 0 ? "cap c-bad" : "cap"}>
                  {bad > 0 ? (
                    <a className="au-bad" href={to(tab, outcome)}>
                      <BadText>{`${OUTCOMES[outcome]} ${formatNumber(bad)}`}</BadText>
                    </a>
                  ) : (
                    `${OUTCOMES[outcome]} ${formatNumber(bad)}`
                  )}
                </div>
              )}
            </section>
          ))}
        </div>
        {data && data.missing.length > 0 && (
          <p className="au-missing">
            來源不存在或不完整：<Txt value={data.missing.join("、")} />
          </p>
        )}
      </div>
    </>
  );
}

function Host({ route }: { route: AuditRoute }) {
  const [{ q, days = RECENT, category = "main", origin = "all", event = "" }, set] = useAuditFilter(route);
  const kw = useKeyword(q, (v) => set({ q: v }));
  const setEvent = (v: string) => set({ event: unless(v, "") });
  const [eventDraft, setEventDraft] = useState(() => EVENT_OPTIONS.find((o) => o.note === event)?.value ?? event);
  const [eventErr, setEventErr] = useState<string | null>(null);
  const p = useLog<AuditPage["entries"][number]>("/api/audit/host", { days, q: kw.q, category, origin, event }, `${days}|${kw.q}|${category}|${origin}|${event}`);
  const { entries } = p;
  const merging = useMerging();
  // 展開原文的列 (`頁-列`)；換篩選時清空
  const [raw, setRaw] = useState<ReadonlySet<string>>(new Set());
  const toggleRaw = (k: string) =>
    setRaw((prev) => {
      const next = new Set(prev);
      if (!next.delete(k)) next.add(k);
      return next;
    });
  const filterKey = `${days}|${kw.q}|${category}|${origin}|${event}`;
  const [rawKey, setRawKey] = useState(filterKey);
  if (rawKey !== filterKey) {
    setRawKey(filterKey);
    setRaw(new Set());
  }
  return (
    <>
      <CmdBar>
        <Cmd icon="refresh" label="重新整理" onClick={p.state.reload} busy={p.refreshing} />
      </CmdBar>
      <MessageBar error={kw.err ?? eventErr ?? p.state.error} />
      <Filters active={activeCount([[kw.q, ""], [days, RECENT], [category, "main"], [origin, "all"], [event, ""]])}>
        <SearchBox value={kw.draft} onChange={kw.setDraft} placeholder="關鍵字" onSubmit={kw.submit} />
        <Dropdown label="時間" value={days} options={DAYS} onChange={(v) => set({ days: unless(v, RECENT) })} />
        <Dropdown label="類別" value={category} options={CATEGORIES} onChange={(v) => set({ category: unless(v, "main") })} />
        <Dropdown label="來源" value={origin} options={ORIGINS} onChange={(v) => set({ origin: unless(v, "all") })} />
        <SearchBox
          className="au-event"
          value={eventDraft}
          onChange={(v) => {
            setEventDraft(v);
            // 清空，或從清單選了一個：立即套用
            if (v !== "" && eventCode(v) === v.trim()) return;
            setEventErr(null);
            setEvent(eventCode(v));
          }}
          placeholder="事件名稱"
          label="事件"
          submitOnBlur
          onSubmit={() => {
            const code = eventCode(eventDraft);
            const err = checkEventName(code);
            setEventErr(err);
            if (!err) setEvent(code);
          }}
          options={EVENT_OPTIONS}
        />
      </Filters>
      {p.late}
      <Table head={<><th>時間</th><HostTh /><th>來源</th><th>事件</th><th>內容</th></>} cols={4} state={p.state} empty={entries.length === 0}>
        {withDays(entries, (e) => e.ts).map(({ row: e, day, time }, i) => (
          <Fragment key={`${p.page}-${i}`}>
            {day && <DayRow day={day} cols={4} />}
            <tr>
              <TimeCell ts={e.ts} time={time} host={e.host} />
              <td className="au-origin">{originText(e.event, summaryFields(e.summary), e.origin)}</td>
              <td className="au-ev">
                <EventName event={e.event} />
              </td>
              <td className="wrap-cell au-host-c">
                <ItemScope of={e}>{isGitlabEvent(e.event) ? <GitlabSummary event={e.event} summary={e.summary} /> : <KvSummary summary={e.summary} />}</ItemScope>
                <button type="button" className="linkbtn au-raw-btn" aria-expanded={raw.has(`${p.page}-${i}`)} onClick={() => toggleRaw(`${p.page}-${i}`)}>
                  原文
                </button>
              </td>
            </tr>
            {raw.has(`${p.page}-${i}`) && (
              <tr className="au-raw">
                <td colSpan={merging ? 5 : 4} className="wrap-cell">
                  <RefText value={e.summary} of={e} />
                </td>
              </tr>
            )}
          </Fragment>
        ))}
      </Table>
      {p.pager}
    </>
  );
}

/** 主機稽核的內容：`key=value` 一個欄位一組 (認得的名稱以中文顯示，原名在 title；換行時不拆開)；不是這個格式時照原文 */
function KvSummary({ summary }: { summary: string }) {
  const pairs = hostFields(summary);
  if (pairs === null) return <RefText value={summary} />;
  if (pairs.length === 0) return <span className="mute">—</span>;
  return (
    <span className="au-kv">
      {pairs.map(([k, v], i) => (
        <Fragment key={i}>
          {i > 0 && " "}
          <span className="au-kv-p">
            <span className="au-kv-k" title={k}>
              {kvLabel(k) ?? k}
            </span>{" "}
            <RefText value={v} />
          </span>
        </Fragment>
      ))}
    </span>
  );
}

/** GitLab 操作的內容：agent 的 tool (結果、原因) 或 oberon 的 API 呼叫 (狀態碼、耗時)；失敗以圖示與紅色標示 */
function GitlabSummary({ event, summary }: { event: string; summary: string }) {
  const f = gitlabFields(summary);
  const v = (k: string) => f.get(k) ?? "";
  if (event === "gitlab_api_dropped" || event === "github_api_dropped") return <span className="dim">超過上限，略過 {clean(v("count")) || "?"} 筆 API 紀錄</span>;
  if (event === "gitlab_api" || event === "github_api") {
    const bad = isBadStatus(f.get("status"));
    const line = `${v("method")} ${v("path")}`;
    return (
      <span className="au-gl">
        <span className="mono">
          <Txt value={line} />
        </span>
        {bad ? (
          <span className="c-bad">
            <BadText>{clean(v("status")) || "—"}</BadText>
          </span>
        ) : (
          <span className="au-gl-st">{clean(v("status"))}</span>
        )}
        {f.has("ms") && <span className="dim">{clean(v("ms"))} ms</span>}
        {f.has("at") && <span className="dim">{clean(v("at"))}</span>}
      </span>
    );
  }
  const r = gitlabResultLabel(v("result"));
  const item = v("project") !== "" ? `${v("project")}${v("iid") !== "" ? `${v("kind") === "issue" ? "#" : "!"}${v("iid")}` : ""}` : "";
  return (
    <span className="au-gl">
      {r.tone === "bad" ? (
        <span className="c-bad">
          <BadText>{r.text}</BadText>
        </span>
      ) : (
        <Dot tone={r.tone}>{r.text}</Dot>
      )}
      <span>
        <Txt value={v("agent")} /> · <span className="mono">{clean(v("op"))}</span>
        {v("task_id") !== "" && <> · 任務 #{clean(v("task_id"))}</>}
        {item !== "" && (
          <>
            {" "}
            · <RefText className="mono" value={item} />
          </>
        )}
      </span>
      {v("detail") !== "" && <RefText className="dim" value={v("detail")} />}
      {v("redacted") !== "" && <Txt className="dim au-gl-why" value={`已遮蔽憑證：${v("redacted")}`} />}
      {v("reason") !== "" && <RefText className={r.tone === "bad" ? "c-bad au-gl-why" : "dim au-gl-why"} value={`原因：${v("reason")}`} />}
    </span>
  );
}

function TaskEvents({ route }: { route: AuditRoute }) {
  // 由任務連過來 (`task=<id>`) 的可能是舊任務：預設最長的期間
  const usual = route.q.startsWith("task=") ? 90 : RECENT;
  const [{ q, days = usual }, set] = useAuditFilter(route);
  const kw = useKeyword(q, (v) => set({ q: v }));
  const p = useLog<AuditPage["entries"][number]>("/api/audit", { source: "tasks", days, q: kw.q }, `${days}|${kw.q}`);
  const entries = p.entries;
  return (
    <>
      <CmdBar>
        <Cmd icon="refresh" label="重新整理" onClick={p.state.reload} busy={p.refreshing} />
      </CmdBar>
      <MessageBar error={kw.err ?? p.state.error} />
      <Filters active={activeCount([[kw.q, ""], [days, usual]])}>
        <SearchBox value={kw.draft} onChange={kw.setDraft} placeholder="關鍵字" onSubmit={kw.submit} />
        <Dropdown label="時間" value={days} options={DAYS} onChange={(v) => set({ days: unless(v, usual) })} />
      </Filters>
      {p.late}
      <Table head={<><th>時間</th><HostTh /><th>事件</th><th>內容</th></>} cols={3} state={p.state} empty={entries.length === 0}>
        {withDays(entries, (e) => e.ts).map(({ row: e, day, time }, i) => (
          <Fragment key={`${p.page}-${i}`}>
            {day && <DayRow day={day} cols={3} />}
            <tr>
              <TimeCell ts={e.ts} time={time} host={e.host} />
              <td className="au-ev" title={clean(e.event)}>
                <Txt value={eventText(clean(e.event))} />
              </td>
              <td className="wrap-cell">
                <RefText value={e.summary} of={e} />
              </td>
            </tr>
          </Fragment>
        ))}
      </Table>
      {p.pager}
    </>
  );
}

export type Allow = { what: string; send: () => Promise<unknown>; warn?: boolean };
/** 加入全域白名單沒有用：到別的地方處理 (`why`：原因) */
export type Elsewhere = { label: string; href: string; why: string };

/** 確認對話框的影響範圍 */
export const ALLOW_SCOPE = "加入全域白名單：只用自己清單的環境不受影響，其他環境都能使用。寫一筆稽核。";
const elsewhere = (href: Href, env: string, what: string, section: EnvSection): Elsewhere => ({ label: "到環境加入", href: href({ page: "environment", name: env, section }), why: `環境 ${env} 的${what}只用自己的清單：加入全域白名單後仍會被擋` });

/** 到別的地方處理的連結 (原因在 title 與 aria-label) */
export const ElsewhereLink = ({ to, className = "btn sm" }: { to: Elsewhere; className?: string }) => (
  <a className={className} href={to.href} title={clean(to.why)} aria-label={clean(`${to.label}：${to.why}`)}>
    {to.label}
  </a>
);

/** 確認對話框的提醒：網域與套件名稱來自 agent 的請求，可能是仿冒或外洩用的名稱 */
export const FROM_AGENT = "名稱來自 agent 的請求，請確認確實需要。";
export const IDN_WARNING = "注意：此網域含 xn-- 或非 ASCII 字元 (國際化網域)，可能是仿冒的網域。";

/** 網域含 `xn--` (punycode，不分大小寫) 或非 ASCII 字元 */
export function lookalikeDomain(domain: string): boolean {
  return /xn--/i.test(domain) || /[^\x00-\x7f]/.test(domain);
}

/**
 * 網站與套件的「允許」：只對加入白名單就能解決的列 (網站：只因不在白名單而封鎖；套件：`deny:not-allowlisted`)。
 * 先在前端以白名單的規則檢查，確認後才送出 (與設定頁相同的 API 與規則)；已在白名單的顯示「已允許」，只有暫停中的項目涵蓋時到設定恢復。
 * `env`：發出請求的環境；它只用自己的清單時，改到那個環境加入。
 * 名稱來自 agent 的請求：確認對話框提醒使用者確認，網域含 `xn--` 或非 ASCII 字元時另外標示。
 */
export function allowFor(kind: RecordKind, r: AuditRecord, lists: { network: NetworkEntry[] | null; packages: PackageEntry[] | null; env?: EnvironmentView | undefined }, href: Href = localLink, api: HostApi = localApi): Allow | Elsewhere | "done" | string | null {
  const { env } = lists;
  if (kind === "hosts" && r.outcome === "blocked") {
    const b = blockedByAllowlist(r.name, r.group);
    if ("why" in b) return b.why;
    const domain = b.domain;
    if (env && envHasDomain(env, domain)) return "done";
    if (env?.domains_mode === "ignore") return elsewhere(href, env.name, "網域", "domains");
    const covered = domainCovered(domain, lists.network);
    if (covered === "paused") return { label: "已暫停", href: href({ page: "settings", section: "network" }), why: "白名單上有這個網域，但暫停中：到設定恢復" };
    if (covered) return "done";
    const warn = lookalikeDomain(domain) ? IDN_WARNING : "";
    const tcp = exactPorts(domain) === null ? "" : "這會允許任何 TCP 連線，稽核看不到內容。";
    return { what: `允許 agent 連線到 ${domain}？${tcp}${FROM_AGENT}${warn}`, warn: warn !== "" || tcp !== "", send: () => api("/api/settings/network", { method: "POST", body: { domain, include_subdomains: false } }) };
  }
  if (kind === "packages" && r.outcome === "deny:not-allowlisted") {
    if (!isEcosystem(r.group)) return "不認得的生態系";
    const err = checkPackage(r.group, r.name);
    if (err) return err;
    const ecosystem = r.group;
    if (env && envHasPackage(env, ecosystem, r.name)) return "done";
    if (env?.packages_mode === "ignore") return elsewhere(href, env.name, "套件", "packages");
    const covered = packageCovered(ecosystem, r.name, lists.packages);
    if (covered === "paused") return { label: "已暫停", href: href({ page: "settings", section: "packages" }), why: "白名單上有這個套件，但暫停中：到設定恢復" };
    if (covered) return "done";
    return { what: `允許 ${ecosystem} 套件 ${r.name}？${FROM_AGENT}`, send: () => api("/api/settings/packages", { method: "POST", body: { ecosystem, name: r.name } }) };
  }
  return null;
}

/** 結果欄：失敗、封鎖、拒絕加圖示 (不只靠顏色) */
function OutcomeCell({ outcome }: { outcome: string }) {
  const text = outcomeText(outcome);
  return (
    <td className="au-font">
      {isBadOutcome(outcome) ? (
        <span className="c-bad">
          <BadText>{text}</BadText>
        </span>
      ) : (
        text
      )}
    </td>
  );
}

const ALL_AGENTS = "";

function Records({ kind, route }: { kind: RecordKind; route: AuditRoute }) {
  const scope = useHost();
  const merging = useMerging();
  const [{ q, days = RECENT, agent = ALL_AGENTS, outcome }, set] = useAuditFilter(route);
  const kw = useKeyword(q, (v) => set({ q: v }));
  const [ask, setAsk] = useState<(Allow & { host: HostName }) | null>(null);
  const action = useAction();
  const [done, setDone] = useState<string | null>(null);
  const outcomes = RECORD_OUTCOMES[kind];
  const byAgent = kind === "tools" || kind === "rejected";
  const p = useLog<AuditRecord>("/api/audit/records", { kind, days, q: kw.q, agent, outcome: outcome ?? "all" }, `${kind}|${days}|${kw.q}|${agent}|${outcome}`);
  const entries = p.entries;
  const allowCol = kind === "hosts" || kind === "packages";
  // agent 清單 (篩選用)、白名單 (判斷是否已允許)：只在需要的頁面讀取
  // 看全部時每一列依它那一台的判斷
  const agents = useAt<AgentView[]>(byAgent ? "/api/agents" : null);
  const network = useAt<NetworkEntry[]>(kind === "hosts" ? "/api/settings/network" : null);
  const packages = useAt<PackageEntry[]>(kind === "packages" ? "/api/settings/packages" : null);
  // 只用自己清單的環境：加入全域白名單沒有用。網站紀錄只有來源 IP，由總覽資料對到環境 (有這種環境時才讀)
  const envs = useAt<EnvironmentView[]>(allowCol ? "/api/environments" : null);
  const dash = useAt<DashboardView>(kind === "hosts" && envs.all.some((l) => l.some((e) => e.domains_mode === "ignore")) ? "/api/dashboard?range=1h" : null);
  const envOf = (r: AuditRecord, host: HostName) => {
    const name = kind === "hosts" ? dash.at(host)?.env_ips.find((x) => x.ip === r.agent)?.environment : r.agent;
    return envs.at(host)?.find((e) => e.name === name);
  };
  const names = [...new Set([...agents.all.flat().map((a) => a.name), agent])].filter((n) => n !== ALL_AGENTS && checkAgentName(n) === null);
  const agentOptions = [{ value: ALL_AGENTS, label: "全部" }, ...names.map((n) => ({ value: n, label: n }))];
  const head =
    kind === "hosts" ? (
      <>
        <th>時間</th>
        <HostTh />
        <th>來源 IP</th>
        <th>Host</th>
        <th>Method</th>
        <th className="num">Bytes</th>
        <th>結果</th>
        <th className="au-act">
          <span className="sr-only">操作</span>
        </th>
      </>
    ) : kind === "packages" ? (
      <>
        <th>時間</th>
        <HostTh />
        <th>環境</th>
        <th>生態系</th>
        <th>套件</th>
        <th>版本</th>
        <th>結果</th>
        <th className="au-act">
          <span className="sr-only">操作</span>
        </th>
      </>
    ) : (
      <>
        <th>時間</th>
        <HostTh />
        <th>Agent</th>
        <th>Tool</th>
        <th>參數</th>
        <th>{kind === "rejected" ? "來源" : "結果"}</th>
      </>
    );
  const cols = kind === "hosts" ? 7 : kind === "packages" ? 7 : 5;
  const allowCell = (r: OnHost<AuditRecord>) => {
    const host = r.host ?? scope;
    const a = allowFor(kind, r, { network: network.at(host), packages: packages.at(host), env: envOf(r, host) }, (to) => localLink({ ...to, host }), apiOn(host));
    if (a === null) return <td className="au-act" />;
    if (a === "done") return <td className="au-act au-font dim">已允許</td>;
    if (typeof a === "string")
      return (
        <td className="dim au-act au-na" title={a}>
          —
        </td>
      );
    if ("href" in a)
      return (
        <td className="au-act">
          <ElsewhereLink to={a} />
        </td>
      );
    return (
      <td className="au-act">
        <Btn className="au-allow" onClick={() => setAsk({ ...a, host })}>
          允許
        </Btn>
      </td>
    );
  };
  return (
    <>
      <CmdBar>
        <Cmd icon="refresh" label="重新整理" onClick={p.state.reload} busy={p.refreshing} />
      </CmdBar>
      <MessageBar error={kw.err ?? action.error ?? p.state.error} onClose={action.error ? () => action.setError(null) : undefined} />
      {done && (
        <div className="msgbar au-done" role="status">
          <Txt value={done} />
        </div>
      )}
      <Filters active={activeCount([[kw.q, ""], [days, RECENT], [agent, ALL_AGENTS]])} pinned={outcomes && <Dropdown label="結果" value={outcome ?? ""} options={[{ value: "" as const, label: "全部" }, ...outcomes.map((o) => ({ value: o, label: OUTCOMES[o] }))]} onChange={(v) => set({ outcome: v === "" ? undefined : v })} />}>
        <SearchBox value={kw.draft} onChange={kw.setDraft} placeholder="關鍵字" onSubmit={kw.submit} />
        <Dropdown label="時間" value={days} options={DAYS} onChange={(v) => set({ days: unless(v, RECENT) })} />
        {byAgent && <Dropdown label="Agent" value={agent} options={agentOptions} onChange={(v) => set({ agent: unless(v, ALL_AGENTS) })} />}
      </Filters>
      {p.late}
      <Table head={head} cols={cols} state={p.state} empty={entries.length === 0}>
        {withDays(entries, (r) => r.ts).map(({ row: r, day, time }, i) => (
          <Fragment key={`${p.page}-${i}`}>
          {day && <DayRow day={day} cols={cols} />}
          <tr>
            <TimeCell ts={r.ts} time={time} host={r.host} />
            {kind === "hosts" ? (
              <>
                <td className="dim">
                  <Txt value={r.agent} />
                </td>
                <td>
                  <Txt value={r.name} />
                </td>
                <td>
                  <Txt value={r.group} />
                </td>
                <td className="num">
                  <Txt value={r.detail} />
                </td>
                <OutcomeCell outcome={r.outcome} />
              </>
            ) : kind === "packages" ? (
              <>
                <td className="dim">
                  <Txt value={r.agent} />
                </td>
                <td>
                  <Txt value={r.group} />
                </td>
                <td>
                  <PackageName eco={r.group} name={r.name} />
                </td>
                <td className="dim">
                  <Txt value={versionOf(r.detail)} />
                </td>
                <OutcomeCell outcome={r.outcome} />
              </>
            ) : (
              <>
                <td>
                  <Txt value={r.agent} />
                </td>
                <td>
                  <ToolName name={r.name} />
                </td>
                <td className="wrap-cell">
                  <Txt value={r.detail} />
                </td>
                {kind === "rejected" ? (
                  <td>
                    <Txt value={r.outcome} />
                  </td>
                ) : (
                  <OutcomeCell outcome={r.outcome} />
                )}
              </>
            )}
            {allowCol && allowCell(r)}
          </tr>
          </Fragment>
        ))}
      </Table>
      {p.pager}
      <Confirm
        message={ask?.what ?? null}
        facts={ask && merging ? [["主機", ask.host ?? HERE]] : undefined}
        notes={[ALLOW_SCOPE]}
        title="確認允許"
        confirmLabel="允許"
        onCancel={() => setAsk(null)}
        onConfirm={() => {
          const a = ask;
          setAsk(null);
          if (!a) return;
          setDone(null);
          void action.run(a.send).then((ok) => {
            if (ok) setDone("已加入白名單");
            // 同網域、同套件的其他列改顯示「已允許」
            network.reload();
            packages.reload();
          });
        }}
      />
    </>
  );
}

/** 任務執行與 daemon 的 log */
function Logs({ route }: { route: AuditRoute }) {
  const [{ q, level = "" }, set] = useAuditFilter(route);
  return (
    <div className="au-log" role="region" aria-label={TAB_LABEL[route.tab]}>
      <LogViewer source={route.tab === "runs" ? "tasks" : "daemon"} scroll filter={[{ q, level }, ({ level: lv, ...rest }) => set({ ...rest, ...(lv === undefined ? {} : { level: lv === "" ? undefined : lv }) })]} />
    </div>
  );
}

/** 稽核：頁首的子分頁 (窄螢幕為下拉)；伺服器分頁 (page、size 參數) */
export function Audit({ route }: { route: AuditRoute }) {
  const { tab } = route;
  const href = useHref();
  // 換了網址 (含點目前的分頁)：以網址的篩選重新開始
  const [at, setAt] = useState({ route, n: 0 });
  if (at.route !== route) setAt({ route, n: at.n + 1 });
  let body: ReactNode;
  switch (tab) {
    case "summary":
      body = <Summary route={route} />;
      break;
    case "host":
      body = <Host route={route} />;
      break;
    case "tasks":
      body = <TaskEvents route={route} />;
      break;
    case "runs":
    case "daemon":
      body = (
        <Logs route={route} />
      );
      break;
    default:
      body = <Records kind={tab} route={route} />;
  }
  return (
    <div className="page">
      <PageTitle title="稽核紀錄" />
      <div className="side-tabs">
        <SubNav tabs label="稽核" current={tab} items={AUDIT_TABS.map((t) => ({ key: t, label: TAB_LABEL[t], href: href({ page: "audit", tab: t, q: "" }) }))} />
        <div className="side-main" key={at.n}>
          {body}
        </div>
      </div>
    </div>
  );
}

import { apiOn, HERE, hostLook, HostScope, HostTag, tagged, useHost, useHref, useHosts, useMerging, useRemotes, unreadOf, type HostName, type OnHost, type Unread } from "../lib/hosts";
import { Fragment, useEffect, useState } from "react";
import { setHostsPanel, useHostsPanel, useHostTick } from "../lib/hostStatus";
import { useTopologyAll } from "../components/TopologyAll";

import type { ContainerStat, LogEntry, LogSource, LogView, OutdatedEnv, SystemApplied, SystemView } from "../api/types";
import { BarCell } from "../components/Charts";
import { HostsPanel } from "../components/HostsPanel";
import { Icon } from "../components/Icon";
import { POLL } from "../components/OverviewContext";
import { RestartBanner } from "../components/RestartBanner";
import { TopologyMap, TopologyPanel } from "../components/TopologyMap";
import { Blade, Btn, Cmd, CmdBar, Dot, InfoTip, Dropdown, Empty, GridCount, LoadBar, LoadFailed, MessageBar, PageTitle, SearchBox, Spinner, Tip, Txt } from "../components/ui";
import { LOG_LEVELS, logLevel, type LogLevel } from "../lib/dashboard";
import { matchText } from "../lib/paging";
import { formatMs, query } from "../lib/format";
import { containerLabel } from "../lib/labels";

import { isLogSource, serviceInfo } from "../lib/services";
import { clean } from "../lib/text";
import { cpuShare, formatBytes, formatCpu, percentOf } from "../lib/usage";
import { useAction, useApi } from "../lib/useApi";

/** 套用的結果 (一句話)：立即重建的、等 session 結束的 */
export function appliedText(r: SystemApplied | null | undefined): string {
  const names = (v: unknown) => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string").map(clean) : []);
  const applied = names(r?.applied);
  const waiting = names(r?.waiting);
  const parts = [applied.length > 0 ? `已重建 ${applied.join("、")}` : "", waiting.length > 0 ? `等 session 結束後重建 ${waiting.join("、")}` : ""].filter(Boolean);
  return parts.length > 0 ? parts.join("；") : failedText(r) === null ? "已送出套用" : "";
}

/** 套用時重建失敗的環境與原因；沒有時為 null */
export function failedText(r: SystemApplied | null | undefined): string | null {
  const list = Array.isArray(r?.failed) ? r.failed : [];
  return list.length > 0 ? `重建失敗：${list.map((f) => `${clean(f.environment)} (${clean(f.reason)})`).join("、")}` : null;
}

/** 設定已改變、需要重建的環境容器；看全部主機時寫出是哪一台 (`host`) */
function OutdatedBanner({ list, host, busy, onApply }: { list: OutdatedEnv[]; host: HostName | undefined; busy: boolean; onApply: () => void }) {
  const href = useHref();
  return (
    <div className="sys-outdated" role="region" aria-label="待重建的環境">
      <Icon name="alert" />
      <div className="sys-outdated-b">
        <p className="sys-outdated-h">{host !== undefined && (
            <>
              <HostTag host={host} always here />{" "}
            </>
          )}
          {list.length} 個環境容器的設定已變更，重建後才生效</p>
        <ul>
          {list.map((o) => (
            <li key={o.environment}>
              <a className="mono" href={href({ page: "environment", name: o.environment })}>
                {clean(o.environment)}
              </a>
              {o.sessions > 0 && <span className="dim"> · 有 {o.sessions} 個 session，結束後套用</span>}
            </li>
          ))}
        </ul>
      </div>
      <Btn success busy={busy} onClick={onApply}>
        套用
      </Btn>
    </div>
  );
}

const LINES = [
  { value: 100, label: "100 行" },
  { value: 500, label: "500 行" },
  { value: 1000, label: "1000 行" },
];


/** log 的篩選 */
export interface LogFilter {
  level: LogLevel | "";
  q: string;
}
const NO_FILTER: LogFilter = { level: "", q: "" };

/** log 檢視：行數、等級、關鍵字、表格 (本地時間、來源、訊息；伺服器已遮蔽秘密、清除控制字元、截斷；新的在上)。
 *  等級與關鍵字只找已讀到的行。`filter`：由上層保存篩選 (稽核頁寫進網址) */
export function LogViewer({ source, scroll = false, filter }: { source: LogSource; scroll?: boolean; filter?: [LogFilter, (patch: Partial<LogFilter>) => void] }) {
  const [lines, setLines] = useState(100);
  const [own, setOwn] = useState(NO_FILTER);
  const [{ level, q }, set] = filter ?? [own, (patch: Partial<LogFilter>) => setOwn((f) => ({ ...f, ...patch }))];
  const { data, error, initial, refreshing, reload } = useApi<LogView>(`/api/logs${query({ service: source, lines })}`, { keep: true, keepKey: source });
  const read = data?.entries ?? [];
  const rows = read.filter((e) => (level === "" || logLevel(e.message) === level) && (matchText(e.message, q) || matchText(e.source, q))).reverse();
  const none = read.length > 0 && rows.length === 0;
  const table = none ? (
    <div className="empty">
      沒有符合的行，只找已載入的 {read.length} 行
      <span className="empty-act">
        <Btn onClick={() => set(NO_FILTER)}>清除篩選</Btn>
      </span>
    </div>
  ) : (
    <LogTable rows={rows} loading={initial} error={data === null ? error : null} onRetry={reload} />
  );
  return (
    <>
      <div className="sys-logbar">
        <SearchBox value={q} onChange={(v) => set({ q: v })} placeholder="關鍵字" />
        <Dropdown label="等級" value={level} options={LOG_LEVELS} onChange={(v) => set({ level: v })} />
        <Dropdown label="行數" value={lines} options={LINES} onChange={setLines} />
        <button type="button" className="icon-btn" aria-label="重新整理" title="重新整理" onClick={reload} disabled={refreshing} aria-busy={refreshing || undefined}>
          {refreshing ? <Spinner /> : <Icon name="refresh" />}
        </button>
      </div>
      <MessageBar error={error} />
      <LoadBar on={refreshing && !initial} />
      {scroll && !none ? <div className="tablewrap">{table}</div> : table}
    </>
  );
}

/** 容器的 log (右側寬面板) */
export function LogPanel({ source, host, onClose }: { source: LogSource; host?: HostName; onClose: () => void }) {
  return (
    <Blade title={<>Log · {source}</>} sub={host !== undefined ? <HostTag host={host} always here /> : undefined} onClose={onClose}>
      <LogViewer source={source} />
    </Blade>
  );
}

/** log 的表格 (新的在上)；Agent、Auto 的執行紀錄共用 */
export function LogTable({ rows, loading, error, onRetry }: { rows: readonly LogEntry[]; loading: boolean; error?: string | null; onRetry?: () => void }) {
  return (
    // 自己是寬度的容器：放在面板或整頁都依實際寬度改成卡片
    <div className="tw">
    <table className="grid sys-log t-cards">
      <thead>
        <tr>
          <th className="col-time">時間</th>
          <th className="col-src">來源</th>
          <th>訊息</th>
        </tr>
      </thead>
      <tbody>
        {rows.length === 0 && <Empty cols={3} loading={loading} error={error} onRetry={onRetry} />}
        {rows.map((e, i) => (
          <tr key={i}>
            <td className="mono nowrap">{formatMs(e.ts_ms)}</td>
            <td className="mono nowrap" title={clean(e.source)}>
              <Txt value={e.source} />
            </td>
            <td className="mono sys-msg t-full">
              <Txt value={e.message} />
            </td>
          </tr>
        ))}
      </tbody>
    </table>
    </div>
  );
}

/** 容器的 port：只寫第一個，其他為 `+N` (滑過或聚焦看全部) */
function Ports({ list }: { list: readonly string[] }) {
  const all = list.join("、");
  return (
    <>
      {list[0]}
      {list.length > 1 && (
        <span className="tip sys-ports-n" tabIndex={0} role="img" aria-label={`全部的 port：${all}`} data-tip={all}>
          {" "}
          +{list.length - 1}
        </span>
      )}
    </>
  );
}

/** 一台沒有容器可列時的原因；讀取失敗的會自動再讀 */
function NoSystem({ u }: { u: Unread | null }) {
  if (u === null) return <>沒有容器</>;
  if (u.why === "loading") return <Spinner />;
  return (
    <span className="loadf-t">
      {u.why === "down" ? "連不上" : "讀取失敗，會自動再試"}
      {u.tip !== undefined && <Tip tone="bad" text={u.tip} />}
    </span>
  );
}

export function System({ map = false }: { map?: boolean }) {
  const href = useHref();
  const { data, error, initial, refreshing, reload } = useApi<SystemView>("/api/system", POLL);
  const [log, setLog] = useState<{ host: HostName; source: LogSource } | null>(null);
  const [picked, setPicked] = useState<string | null>(null);
  const hostsOpen = useHostsPanel();
  // 離開這頁就關閉
  useEffect(() => () => setHostsPanel(false), []);
  const scope = useHost();
  // 主機清單只屬於這台
  const local = scope === null;
  const merging = useMerging();
  const remotes = useRemotes<SystemView>("/api/system");
  const hosts = hostsOpen && local;
  const act = useAction();
  const systems = [{ host: scope, data }, ...remotes].flatMap((r) => (r.data === null ? [] : [{ host: r.host, data: r.data }]));
  const joined = useHosts();
  const now = useHostTick(joined);
  // 每台一組：讀不到的也列出來並說明，不會以為只有一台
  const groups = merging
    ? [{ host: null as HostName, note: null as Unread | null }, ...joined.map((h) => ({ host: h.name as HostName, note: unreadOf(remotes.find((r) => r.host === h.name), h, now) }))]
    : [{ host: scope, note: null }];
  const rows = systems.flatMap((s) => tagged(s.host, s.data.containers));
  const cpus = new Map(systems.map((s) => [s.host, s.data.cpus]));
  const apply = async (host: HostName) => {
    let r: SystemApplied | null = null;
    const ok = await act.run(async () => {
      r = await apiOn(host)<SystemApplied | null>("/api/system/apply", { method: "POST", body: {} });
    });
    if (ok) {
      const failed = failedText(r);
      const done = appliedText(r);
      if (failed === null) act.setNotice(done);
      else act.setError([failed, done].filter(Boolean).join("；"));
    }
    reload();
  };
  const showLog = (host: HostName, source: LogSource) => {
    setHostsPanel(false);
    setLog({ host, source });
  };
  const all = useTopologyAll(map, data, showLog);
  const open = (c: OnHost<ContainerStat>) => {
    if (isLogSource(c.name)) showLog(c.host ?? scope, c.name);
  };
  // 換到清單時不留著拓樸的說明
  const node = map && all === null ? picked : null;
  return (
    <div className={log || node || hosts || all?.panel ? "has-blade wide" : "no-blade"}>
      <div className="page">
        <PageTitle title="系統" />
        <CmdBar>
          <Cmd icon="refresh" label="重新整理" busy={refreshing} onClick={reload} />
          {local && (
            <Cmd
              icon="server"
              label="其他主機"
              onClick={() => {
                setLog(null);
                setPicked(null);
                setHostsPanel(true);
              }}
            />
          )}
          <div className="seg sys-view" role="group" aria-label="顯示方式">
            {[false, true].map((v) => (
              <button key={String(v)} type="button" className={v === map ? "on" : undefined} aria-pressed={v === map} onClick={() => (location.hash = href({ page: "system", map: v }))}>
                {v ? "拓樸" : "清單"}
              </button>
            ))}
          </div>
        </CmdBar>
        <MessageBar error={act.error ?? error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
        <RestartBanner />
        {systems.map(
          ({ host, data: { outdated } }) =>
            outdated &&
            outdated.length > 0 && (
              <HostScope key={host ?? ""} host={host}>
                <OutdatedBanner list={outdated} host={merging ? host : undefined} busy={act.busy} onApply={() => void apply(host)} />
              </HostScope>
            ),
        )}
        <LoadBar on={refreshing && !initial} />
        {all ? (
          all.map
        ) : map ? (
          <TopologyMap rows={rows} loading={initial} error={data === null ? error : null} onRetry={reload} picked={node} onPick={(id) => {
            setLog(null);
            setHostsPanel(false);
            setPicked(id);
          }} />
        ) : (
        <>
        <div className="tablewrap">
          <table className="grid sys-grid">
            <thead>
              <tr>
                <th>服務</th>
                <th>狀態</th>
                <th className="sys-col-bar sys-cpu t-opt-s">CPU</th>
                <th className="sys-col-bar sys-ram t-opt-s">RAM</th>
                <th className="sys-opt">Swap</th>
                <th className="sys-opt">網路 收 / 送</th>
                <th className="num sys-opt">PIDs</th>
                <th className="sys-opt">Port</th>
              </tr>
            </thead>
            <tbody>
              {!merging && rows.length === 0 && <Empty cols={8} loading={initial} error={data === null ? error : null} onRetry={reload} />}
              {groups.map((g) => {
                const own = rows.filter((c) => (c.host ?? scope) === g.host);
                return (
                <Fragment key={g.host ?? ""}>
                  {merging && (
                    <tr className="sys-group">
                      <th colSpan={8} scope="colgroup">
                        <Icon name={hostLook(g.host).icon} size={14} />
                        {g.host ?? HERE}
                        {g.note?.stale && <Tip tone="bad" text={`${g.note.tip}\n下面是最後收到的`} />}
                      </th>
                    </tr>
                  )}
                  {merging && own.length === 0 && (
                    <tr>
                      <td colSpan={8} className="empty">
                        {g.host === null ? (data !== null ? "沒有容器" : error !== null ? <LoadFailed error={error} onRetry={reload} /> : <Spinner />) : <NoSystem u={g.note} />}
                      </td>
                    </tr>
                  )}
              {own.map((c, i) => {
                const host = c.host ?? scope;
                const st = containerLabel(c.state);
                const info = serviceInfo(c.name);
                const ports = c.ports.split(",").map((p) => clean(p).trim()).filter(Boolean);
                const swap = c.swap_total === null ? "—" : `${formatBytes(c.swap_used)} / ${formatBytes(c.swap_total)}`;
                const ram = c.mem_used === null ? "—" : `${formatBytes(c.mem_used)} / ${formatBytes(c.mem_limit)}`;
                const net = c.net_rx === null ? "—" : `${formatBytes(c.net_rx)} / ${formatBytes(c.net_tx)}`;
                return (
                  <tr key={c.name} className={log?.host === host && log.source === c.name ? "picked" : undefined}>
                    <td>
                      <span className="sys-name">
                        <button type="button" className="lnk" onClick={() => open(c)} disabled={!isLogSource(c.name)}>
                          {c.name}
                        </button>
                        {info && <span className="dim sys-role">{info.role}</span>}
                        {info && <InfoTip id={`sys-about-${g.host ?? ""}-${i}`} text={`${info.about}\n${info.why}\n${info.net}`} label={`${clean(c.name)} 的說明`} />}
                      </span>
                      {/* 放不下右側的次要欄位時 (CSS 依寬度切換) */}
                      <span className="sys-more dim">
                        <span className="t-more-s">
                          CPU {formatCpu(c.cpu_x10, cpus.get(host))} · RAM {ram} ·{" "}
                        </span>
                        Swap {swap} · 網路 {net} · PIDs {c.pids ?? "—"}
                        {ports.length > 0 && <> · Port <Ports list={ports} /></>}
                      </span>
                    </td>
                    <td>
                      <Dot tone={st.tone}>{st.text}</Dot>
                    </td>
                    <td className="sys-col-bar sys-cpu t-opt-s">
                      <BarCell compact percent={cpuShare(c.cpu_x10, cpus.get(host))} text={formatCpu(c.cpu_x10, cpus.get(host))} label={`${c.name} CPU`} />
                    </td>
                    <td className="sys-col-bar sys-ram t-opt-s">
                      <BarCell
                        compact
                        percent={percentOf(c.mem_used, c.mem_limit)}
                        text={ram}
                        label={`${c.name} RAM`}
                      />
                    </td>
                    <td className="dim sys-opt">{swap}</td>
                    <td className="dim sys-opt">{net}</td>
                    <td className="num sys-opt">{c.pids ?? "—"}</td>
                    <td className="mono dim sys-opt sys-ports" title={ports.join(", ") || undefined}>{ports.length > 0 ? <Ports list={ports} /> : "—"}</td>
                  </tr>
                );
              })}
                </Fragment>
                );
              })}
            </tbody>
          </table>
        </div>
        <GridCount n={rows.length} />
        </>
        )}
      </div>
      {!log && !hosts && all?.panel}
      {node && !log && <TopologyPanel key={node} rows={rows} id={node} onPick={setPicked} onLog={isLogSource(node) ? () => showLog(scope, node) : undefined} onClose={() => setPicked(null)} />}
      {hosts && <HostsPanel onClose={() => setHostsPanel(false)} />}
      {log && (
        <HostScope host={log.host}>
          <LogPanel key={`${log.host ?? ""}/${log.source}`} source={log.source} host={merging ? log.host : undefined} onClose={() => setLog(null)} />
        </HostScope>
      )}
    </div>
  );
}

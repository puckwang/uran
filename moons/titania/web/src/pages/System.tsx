import { useHost, useHostApi, useHref } from "../lib/hosts";
import { useState } from "react";

import type { ContainerStat, LogEntry, LogSource, LogView, OutdatedEnv, SystemApplied, SystemView } from "../api/types";
import { BarCell } from "../components/Charts";
import { HostsPanel } from "../components/HostsPanel";
import { Icon } from "../components/Icon";
import { POLL } from "../components/OverviewContext";
import { RestartBanner } from "../components/RestartBanner";
import { TopologyMap, TopologyPanel } from "../components/TopologyMap";
import { Blade, Btn, Cmd, CmdBar, Dot, InfoTip, Dropdown, Empty, GridCount, LoadBar, MessageBar, PageTitle, Spinner, Txt } from "../components/ui";
import { formatMs, query } from "../lib/format";
import { containerLabel } from "../lib/labels";

import { serviceInfo } from "../lib/services";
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

/** 設定已改變、需要重建的環境容器 */
function OutdatedBanner({ list, busy, onApply }: { list: OutdatedEnv[]; busy: boolean; onApply: () => void }) {
  const href = useHref();
  return (
    <div className="sys-outdated" role="region" aria-label="待重建的環境">
      <Icon name="alert" />
      <div className="sys-outdated-b">
        <p className="sys-outdated-h">{list.length} 個環境容器的設定已變更，重建後才生效</p>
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

const LOG_SOURCES: readonly LogSource[] = ["egress", "portia", "db", "audit", "telemetry", "miranda", "oberon", "egress-oberon", "agent", "titania", "tasks", "daemon"];
const LINES = [
  { value: 100, label: "100 行" },
  { value: 500, label: "500 行" },
  { value: 1000, label: "1000 行" },
];

export const isLogSource = (s: string): s is LogSource => (LOG_SOURCES as readonly string[]).includes(s);

/** log 檢視：行數、重新整理、表格 (本地時間、來源、訊息；伺服器已遮蔽秘密、清除控制字元、截斷；新的在上) */
export function LogViewer({ source, scroll = false }: { source: LogSource; scroll?: boolean }) {
  const [lines, setLines] = useState(100);
  const { data, error, initial, refreshing, reload } = useApi<LogView>(`/api/logs${query({ service: source, lines })}`, { keep: true, keepKey: source });
  const rows = [...(data?.entries ?? [])].reverse();
  const table = <LogTable rows={rows} loading={initial} error={data === null ? error : null} onRetry={reload} />;
  return (
    <>
      <div className="sys-logbar">
        <Dropdown label="行數" value={lines} options={LINES} onChange={setLines} />
        <button type="button" className="icon-btn" aria-label="重新整理" title="重新整理" onClick={reload} disabled={refreshing} aria-busy={refreshing || undefined}>
          {refreshing ? <Spinner /> : <Icon name="refresh" />}
        </button>
      </div>
      <MessageBar error={error} />
      <LoadBar on={refreshing && !initial} />
      {scroll ? (
        <div className="tablewrap">
          {table}
        </div>
      ) : (
        table
      )}
    </>
  );
}

/** 容器的 log (右側寬面板) */
export function LogPanel({ source, onClose }: { source: LogSource; onClose: () => void }) {
  return (
    <Blade title={<>Log · {source}</>} onClose={onClose}>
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

export function System({ map = false }: { map?: boolean }) {
  const api = useHostApi();
  const href = useHref();
  const { data, error, initial, refreshing, reload } = useApi<SystemView>("/api/system", POLL);
  const [log, setLog] = useState<LogSource | null>(null);
  const [picked, setPicked] = useState<string | null>(null);
  const [hostsOpen, setHosts] = useState(false);
  // 主機清單只屬於這台
  const local = useHost() === null;
  const hosts = hostsOpen && local;
  const act = useAction();
  const rows = data?.containers ?? [];
  const outdated = data?.outdated ?? [];
  const apply = async () => {
    let r: SystemApplied | null = null;
    const ok = await act.run(async () => {
      r = await api<SystemApplied | null>("/api/system/apply", { method: "POST", body: {} });
    });
    if (ok) {
      const failed = failedText(r);
      const done = appliedText(r);
      if (failed === null) act.setNotice(done);
      else act.setError([failed, done].filter(Boolean).join("；"));
    }
    reload();
  };
  const open = (c: ContainerStat) => {
    if (!isLogSource(c.name)) return;
    setHosts(false);
    setLog(c.name);
  };
  // 換到清單時不留著拓樸的說明
  const node = map ? picked : null;
  return (
    <div className={log || node || hosts ? "has-blade wide" : "no-blade"}>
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
                setHosts(true);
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
        {outdated.length > 0 && <OutdatedBanner list={outdated} busy={act.busy} onApply={() => void apply()} />}
        <LoadBar on={refreshing && !initial} />
        {map ? (
          <TopologyMap rows={rows} loading={initial} error={data === null ? error : null} onRetry={reload} picked={node} onPick={(id) => {
            setLog(null);
            setHosts(false);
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
              {rows.length === 0 && <Empty cols={8} loading={initial} error={data === null ? error : null} onRetry={reload} />}
              {rows.map((c, i) => {
                const st = containerLabel(c.state);
                const info = serviceInfo(c.name);
                const ports = c.ports.split(",").map((p) => clean(p).trim()).filter(Boolean);
                const swap = c.swap_total === null ? "—" : `${formatBytes(c.swap_used)} / ${formatBytes(c.swap_total)}`;
                const ram = c.mem_used === null ? "—" : `${formatBytes(c.mem_used)} / ${formatBytes(c.mem_limit)}`;
                const net = c.net_rx === null ? "—" : `${formatBytes(c.net_rx)} / ${formatBytes(c.net_tx)}`;
                return (
                  <tr key={c.name} className={log === c.name ? "picked" : undefined}>
                    <td>
                      <span className="sys-name">
                        <button type="button" className="lnk" onClick={() => open(c)} disabled={!isLogSource(c.name)}>
                          {c.name}
                        </button>
                        {info && <span className="dim sys-role">{info.role}</span>}
                        {info && <InfoTip id={`sys-about-${i}`} text={`${info.about}\n${info.why}\n${info.net}`} label={`${clean(c.name)} 的說明`} />}
                      </span>
                      {/* 放不下右側的次要欄位時 (CSS 依寬度切換) */}
                      <span className="sys-more dim">
                        <span className="t-more-s">
                          CPU {formatCpu(c.cpu_x10, data?.cpus)} · RAM {ram} ·{" "}
                        </span>
                        Swap {swap} · 網路 {net} · PIDs {c.pids ?? "—"}
                        {ports.length > 0 && <> · Port <Ports list={ports} /></>}
                      </span>
                    </td>
                    <td>
                      <Dot tone={st.tone}>{st.text}</Dot>
                    </td>
                    <td className="sys-col-bar sys-cpu t-opt-s">
                      <BarCell compact percent={cpuShare(c.cpu_x10, data?.cpus)} text={formatCpu(c.cpu_x10, data?.cpus)} label={`${c.name} CPU`} />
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
            </tbody>
          </table>
        </div>
        <GridCount n={rows.length} />
        </>
        )}
      </div>
      {node && !log && <TopologyPanel key={node} rows={rows} id={node} onPick={setPicked} onLog={isLogSource(node) ? () => setLog(node) : undefined} onClose={() => setPicked(null)} />}
      {hosts && <HostsPanel onClose={() => setHosts(false)} />}
      {log && <LogPanel key={log} source={log} onClose={() => setLog(null)} />}
    </div>
  );
}

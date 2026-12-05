import { useState } from "react";
import type { ContainerStat, LogSource, LogView, SystemView } from "../api/types";
import { BarCell } from "../components/Charts";
import { Icon } from "../components/Icon";
import { OVERVIEW_INTERVAL_MS } from "../components/OverviewContext";
import { Blade, Cmd, CmdBar, CmdSep, Dot, Dropdown, Empty, MessageBar, PageTitle } from "../components/ui";
import { query } from "../lib/format";
import { containerLabel } from "../lib/labels";
import { clean } from "../lib/text";
import { cpuShare, formatBytes, formatCpu, percentOf } from "../lib/usage";
import { useApi } from "../lib/useApi";

const LOG_SOURCES: readonly LogSource[] = ["egress", "portia", "db", "audit", "telemetry", "miranda", "oberon", "egress-oberon", "agent", "titania", "auto", "daemon"];
const LINES = [
  { value: 100, label: "100 行" },
  { value: 500, label: "500 行" },
  { value: 1000, label: "1000 行" },
];

export const isLogSource = (s: string): s is LogSource => (LOG_SOURCES as readonly string[]).includes(s);

/** log 檢視 (伺服器已遮蔽秘密、清除控制字元、截斷；新的在下) */
export function LogPanel({ source, onClose }: { source: LogSource; onClose: () => void }) {
  const [lines, setLines] = useState(100);
  const { data, error, initial, reload } = useApi<LogView>(`/api/logs${query({ service: source, lines })}`);
  const title = source === "auto" ? "Auto" : source === "daemon" ? "Core daemon" : source;
  return (
    <Blade title={<>Log · {title}</>} onClose={onClose}>
      <div className="sys-logbar">
        <Dropdown label="行數" value={lines} options={LINES} onChange={setLines} />
        <button type="button" className="icon-btn" aria-label="重新整理" title="重新整理" onClick={reload}>
          <Icon name="refresh" />
        </button>
      </div>
      <MessageBar error={error} />
      {initial && <span className="skel skel-line" aria-hidden="true" />}
      {data && (data.lines.length === 0 ? <div className="empty">沒有資料</div> : <pre className="pre sys-log">{data.lines.map((l) => `${l}\n`).join("")}</pre>)}
    </Blade>
  );
}

export function System() {
  const { data, error, initial, reload } = useApi<SystemView>("/api/system", OVERVIEW_INTERVAL_MS);
  const [log, setLog] = useState<LogSource | null>(null);
  const rows = data?.containers ?? [];
  const open = (c: ContainerStat) => {
    if (isLogSource(c.name)) setLog(c.name);
  };
  return (
    <div className={log ? "has-blade" : "no-blade"}>
      <div className="page">
        <PageTitle icon="server" title="系統" />
        <CmdBar>
          <Cmd icon="refresh" label="重新整理" onClick={reload} />
          <CmdSep />
          <Cmd icon="log" label="Auto log" onClick={() => setLog("auto")} />
          <Cmd icon="log" label="Daemon log" onClick={() => setLog("daemon")} />
        </CmdBar>
        <MessageBar error={error} />
        <div className="tablewrap">
          <table className="grid sys-grid">
            <thead>
              <tr>
                <th>服務</th>
                <th>狀態</th>
                <th className="sys-col-bar">CPU</th>
                <th className="sys-col-bar">RAM</th>
                <th className="sys-opt">Swap</th>
                <th className="sys-opt">網路 收 / 送</th>
                <th className="num sys-opt">PIDs</th>
                <th className="sys-opt">Port</th>
              </tr>
            </thead>
            <tbody>
              {rows.length === 0 && <Empty cols={8} loading={initial} />}
              {rows.map((c) => {
                const st = containerLabel(c.state);
                const ports = clean(c.ports);
                return (
                  <tr key={c.name} className={log === c.name ? "picked" : undefined}>
                    <td>
                      <button type="button" className="lnk" onClick={() => open(c)} disabled={!isLogSource(c.name)}>
                        {c.name}
                      </button>
                    </td>
                    <td>
                      <Dot tone={st.tone}>{st.text}</Dot>
                    </td>
                    <td className="sys-col-bar">
                      <BarCell percent={cpuShare(c.cpu_x10, data?.cpus)} text={formatCpu(c.cpu_x10, data?.cpus)} label={`${c.name} CPU`} />
                    </td>
                    <td className="sys-col-bar">
                      <BarCell
                        percent={percentOf(c.mem_used, c.mem_limit)}
                        text={c.mem_used === null ? "—" : `${formatBytes(c.mem_used)} / ${formatBytes(c.mem_limit)}`}
                        label={`${c.name} RAM`}
                      />
                    </td>
                    <td className="dim sys-opt">{c.swap_total === null ? "—" : `${formatBytes(c.swap_used)} / ${formatBytes(c.swap_total)}`}</td>
                    <td className="dim sys-opt">{c.net_rx === null ? "—" : `${formatBytes(c.net_rx)} / ${formatBytes(c.net_tx)}`}</td>
                    <td className="num sys-opt">{c.pids ?? "—"}</td>
                    <td className="mono dim ellipsis sys-opt" title={ports || undefined}>
                      {ports || "—"}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      </div>
      {log && <LogPanel key={log} source={log} onClose={() => setLog(null)} />}
    </div>
  );
}

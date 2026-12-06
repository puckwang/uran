import { useEffect, useState, type ReactNode } from "react";
import type { SystemView, TaskCounts, PendingItem, UsageView } from "../api/types";
import { BarCell, UsagePie } from "../components/Charts";
import { Icon, type IconName } from "../components/Icon";
import { POLL, useOverview } from "../components/OverviewContext";
import { Dot, MessageBar, Txt, type Tone } from "../components/ui";
import { formatClock, formatHm } from "../lib/format";
import { actionLabel } from "../lib/approvals";
import { agentLabel } from "../lib/labels";
import { clean } from "../lib/text";
import { agentMemLimit, cpuShare, formatBytes, formatCpu, percentOf, worstTone } from "../lib/usage";
import { useApi } from "../lib/useApi";

/** widget：標題可點，跳到對應的頁面 */
function Widget({ icon, title, to, span = 1, aside, className, children }: { icon: IconName; title: string; to?: string; span?: 1 | 2 | 4; aside?: ReactNode; className?: string; children: ReactNode }) {
  return (
    <section className={[span === 4 ? "w w4" : span === 2 ? "w w2" : "w", className ?? ""].filter(Boolean).join(" ")} aria-label={title}>
      <div className="wh">
        <Icon name={icon} />
        <h2>
          {to ? (
            <a className="ov-title" href={to}>
              {title}
            </a>
          ) : (
            title
          )}
        </h2>
        <span className="sp" />
        {aside}
      </div>
      {children}
    </section>
  );
}

/** 第一次載入 (資料到達前) 的骨架：與實際 widget 相同的格線 */
function OverviewSkeleton() {
  const lines = (n: number) =>
    Array.from({ length: n }, (_, i) => (
      <span key={i} className="skel skel-line" aria-hidden="true" />
    ));
  return (
    <div className="wg" aria-busy="true">
      <span className="sr-only">載入中</span>
      {[2, 2, 2, 2, 4].map((span, i) => (
        <section key={i} className={span === 4 ? "w w4 w-skel" : "w w2 w-skel"} aria-hidden="true">
          <div className="wh">
            <span className="skel skel-title" />
          </div>
          {i < 2 && <span className="skel skel-big" />}
          {lines(3)}
        </section>
      ))}
    </div>
  );
}

const TASK_PARTS: { key: keyof TaskCounts; label: string; cls: string }[] = [
  { key: "queued", label: "佇列中", cls: "c-off" },
  { key: "claimed", label: "處理中", cls: "c-run" },
  { key: "done_today", label: "今日完成", cls: "c-ok" },
  { key: "failed_today", label: "今日失敗", cls: "c-bad" },
];

/** 以 SVG 畫比例條 (屬性設定寬度，不用 style) */
export function TaskBar({ counts }: { counts: TaskCounts }) {
  const total = TASK_PARTS.reduce((s, p) => s + counts[p.key], 0);
  let x = 0;
  const tip = TASK_PARTS.map((p) => `${p.label} ${counts[p.key]}`).join("、");
  return (
    <svg className="taskbar tip-svg" viewBox="0 0 100 6" preserveAspectRatio="none" role="img" aria-label={`任務比例：${tip}`}>
      <title>{tip}</title>
      <rect className="track" x={0} y={0} width={100} height={6} rx={1} />
      {total > 0 &&
        TASK_PARTS.map((p) => {
          const w = (counts[p.key] / total) * 100;
          const r = (
            <rect key={p.key} className={p.cls} x={x} y={0} width={w} height={6}>
              <title>{`${p.label} ${counts[p.key]} (${Math.round((counts[p.key] / total) * 1000) / 10}%)`}</title>
            </rect>
          );
          x += w;
          return r;
        })}
    </svg>
  );
}

/** 待處理項目 → 文字與連結 (不認得的種類以清洗後的原文顯示) */
export function pendingText(t: PendingItem): { text: string; to: string } {
  switch (t.kind) {
    case "image_stale":
      return { text: `Agent image 已建置 ${t.count} 天`, to: "#/settings/version" };
    case "network_disallowed":
      return { text: `網路白名單有 ${t.count} 個現在不允許的網域`, to: "#/settings/network" };
    case "migration":
      return { text: "設定遷移待確認", to: "#/settings/general" };
    case "secret_missing":
      return { text: "GitLab bot token 未設定", to: "#/settings/secrets" };
    case "proposals":
      return { text: `${t.count} 個設定變更待確認`, to: "#/settings/general" };
    case "learn_review":
      return { text: "套件學習已結束，待勾選加入", to: "#/settings/packages" };
    default:
      return { text: clean(t.kind), to: "#/" };
  }
}

/**
 * 系統 widget 右上角的狀態：已停止的服務 (未建立的不算) 優先，其次為所有用量 (圓餅與每個容器的 CPU、RAM) 中最嚴重的色調。
 */
export function systemHealth(down: number, percents: readonly (number | null)[]): { tone: Tone; text: string } {
  if (down > 0) return { tone: "bad", text: `${down} 個服務停止` };
  const t = worstTone(percents);
  return t === "bad" ? { tone: "bad", text: "用量過高" } : t === "warn" ? { tone: "warn", text: "用量偏高" } : { tone: "ok", text: "正常" };
}

/** 用量表的欄頭 (CPU、RAM) */
function UsageHead() {
  return (
    <thead>
      <tr>
        <th className="ov-col-name">
          <span className="sr-only">名稱</span>
        </th>
        <th>CPU</th>
        <th>RAM</th>
      </tr>
    </thead>
  );
}

function SystemWidget({ sys }: { sys: SystemView | null }) {
  const { data } = useOverview();
  const services = data?.status.services ?? [];
  // missing (未建立，例如選用的 db) 不算異常
  const down = services.filter((s) => s.state === "stopped").length;
  const rows = sys?.containers.filter((c) => c.state === "running") ?? [];
  const cpu = sys ? cpuShare(rows.reduce((s, c) => s + (c.cpu_x10 ?? 0), 0), sys.cpus) : null;
  const ram = sys ? percentOf(rows.reduce((s, c) => s + (c.mem_used ?? 0), 0), sys.mem_total) : null;
  const swap = sys ? percentOf(sys.swap_used, sys.swap_total) : null;
  const health = systemHealth(down, [cpu, ram, swap, ...rows.flatMap((c) => [cpuShare(c.cpu_x10, sys?.cpus), percentOf(c.mem_used, c.mem_limit)])]);
  return (
    <Widget icon="server" title="系統" to="#/system" span={2} aside={services.length > 0 && <Dot tone={health.tone}>{health.text}</Dot>}>
      <div className="ov-pies">
        <UsagePie percent={cpu} title="CPU" sub={sys?.cpus ? `${sys.cpus} 核` : undefined} />
        <UsagePie percent={ram} title="RAM" sub={sys?.mem_total ? formatBytes(sys.mem_total) : undefined} />
        <UsagePie percent={swap} title="Swap" sub={sys?.swap_total ? formatBytes(sys.swap_total) : undefined} />
      </div>
      {(sys?.outdated?.length ?? 0) > 0 && (
        <a className="ov-outdated" href="#/system">
          <Icon name="alert" size={14} />
          {sys!.outdated!.length} 個 Environment 容器待重建
        </a>
      )}
      <table className="mini ov-usage">
        <UsageHead />
        <tbody>
          {rows.map((c) => (
            <tr key={c.name}>
              <td className="ov-col-name">{c.name}</td>
              <td>
                <BarCell percent={cpuShare(c.cpu_x10, sys?.cpus)} text={formatCpu(c.cpu_x10, sys?.cpus)} label={`${c.name} CPU`} />
              </td>
              <td>
                <BarCell percent={percentOf(c.mem_used, c.mem_limit)} text={formatBytes(c.mem_used)} label={`${c.name} RAM`} />
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </Widget>
  );
}

export function Overview() {
  const { data, error } = useOverview();
  const sys = useApi<SystemView>("/api/system", POLL);
  const usage = useApi<UsageView>("/api/agents/usage", POLL);
  const pending = useApi<PendingItem[]>("/api/pending", POLL);
  // 最後一次成功取得資料的時間 (含背景輪詢)
  const [updated, setUpdated] = useState<Date | null>(null);
  useEffect(() => {
    if (data) setUpdated(new Date());
  }, [data]);
  const usageOf = (name: string) => usage.data?.agents.find((a) => a.name === name);
  const pendingItems = pending.data ?? [];

  return (
    <div className="page page-body">
      {/* 總覽不放標題列；標題只給螢幕閱讀器 */}
      <h1 className="sr-only">總覽</h1>
      <div className="ovtop">
        {/* 背景輪詢自動更新：不放重新整理按鈕 */}
        {updated && <span>更新於 {formatHm(updated)}</span>}
      </div>
      <MessageBar error={error} />
      {!data && !error && <OverviewSkeleton />}
      {data && (
        <div className="wg">
          {pendingItems.length > 0 && (
            <Widget icon="bell" title="待處理" span={4}>
              <ul className="ov-pending">
                {pendingItems.map((t) => {
                  const x = pendingText(t);
                  return (
                    <li key={t.kind}>
                      <Dot tone="warn" />
                      <a href={x.to}>{x.text}</a>
                    </li>
                  );
                })}
              </ul>
            </Widget>
          )}

          <SystemWidget sys={sys.data} />

          <Widget icon="bot" title="Agent" to="#/agents" span={2} className="ov-agents">
            <table className="mini ov-usage">
              <UsageHead />
              <tbody>
                {data.agents.map((a) => {
                  const u = usageOf(a.name);
                  return (
                    <tr key={a.name}>
                      <td className="ov-col-name">
                        <Dot tone={agentLabel(a.state).tone}>
                          <Txt value={a.name} />
                        </Dot>
                      </td>
                      {u ? (
                        <>
                          <td>
                            <BarCell percent={cpuShare(u.cpu_x10, sys.data?.cpus)} text={formatCpu(u.cpu_x10, sys.data?.cpus)} label={`${a.name} CPU`} />
                          </td>
                          <td>
                            <BarCell percent={percentOf(u.mem, agentMemLimit(sys.data))} text={formatBytes(u.mem)} label={`${a.name} RAM`} />
                          </td>
                        </>
                      ) : (
                        <td colSpan={2} className="dim">
                          —
                        </td>
                      )}
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </Widget>

          <Widget icon="list" title="任務" to="#/tasks" span={2}>
            <div className="pair">
              {TASK_PARTS.map((p) => (
                <div key={p.key}>
                  <div className={`big ${p.key === "queued" ? "" : p.cls}`}>{data.status.tasks[p.key]}</div>
                  <div className="cap">{p.label}</div>
                </div>
              ))}
            </div>
            <TaskBar counts={data.status.tasks} />
          </Widget>

          <Widget icon="shield" title="待核准" to="#/approvals" span={2}>
            <div className={data.status.approvals_pending > 0 ? "big c-warn" : "big"}>{data.status.approvals_pending}</div>
            <table className="mini">
              <tbody>
                {data.approvals.slice(0, 4).map((a) => (
                  <tr key={a.id}>
                    <td className="ellipsis">
                      <Txt value={actionLabel(a.action)} />
                      <Txt className="tag" value={a.agent} />
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </Widget>

          <Widget icon="doc" title="最近的主機稽核" to="#/audit/host" span={4}>
            <table className="mini mono">
              <tbody>
                {data.events.slice(0, 8).map((e, i) => (
                  <tr key={`${e.ts}-${i}`}>
                    <td className="dim col-time">{formatClock(e.ts)}</td>
                    <td className="col-event">
                      <Txt value={e.event} />
                    </td>
                    <td className="ellipsis dim">
                      <Txt value={e.summary} />
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </Widget>
        </div>
      )}
    </div>
  );
}

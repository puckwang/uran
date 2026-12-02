import { useEffect, useState, type ReactNode } from "react";
import type { TaskCounts } from "../api/types";
import { Icon, type IconName } from "../components/Icon";
import { useOverview } from "../components/OverviewContext";
import { Dot, MessageBar, Txt } from "../components/ui";
import { formatClock, formatHm } from "../lib/format";
import { agentLabel, serviceLabel } from "../lib/labels";

function Widget({ icon, title, wide, aside, children }: { icon: IconName; title: string; wide?: boolean; aside?: ReactNode; children: ReactNode }) {
  return (
    <section className={wide ? "w w2" : "w"} aria-label={title}>
      <div className="wh">
        <Icon name={icon} />
        <h2>{title}</h2>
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
      {[false, false, true, true, true].map((wide, i) => (
        <section key={i} className={wide ? "w w2 w-skel" : "w w-skel"} aria-hidden="true">
          <div className="wh">
            <span className="skel skel-title" />
          </div>
          {i < 3 && <span className="skel skel-big" />}
          {lines(i < 3 ? 2 : 4)}
        </section>
      ))}
    </div>
  );
}

const More = ({ to }: { to: string }) => (
  <a className="more" href={to}>
    全部
  </a>
);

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
  return (
    <svg className="taskbar" viewBox="0 0 100 6" preserveAspectRatio="none" role="img" aria-label="任務比例">
      <rect className="track" x={0} y={0} width={100} height={6} rx={1} />
      {total > 0 &&
        TASK_PARTS.map((p) => {
          const w = (counts[p.key] / total) * 100;
          const r = <rect key={p.key} className={p.cls} x={x} y={0} width={w} height={6} />;
          x += w;
          return r;
        })}
    </svg>
  );
}

export function Overview() {
  const { data, error, reload } = useOverview();
  const services = data?.status.services ?? [];
  // missing (未建立，例如選用的 db) 不算異常
  const down = services.filter((s) => s.state === "stopped").length;
  // 最後一次成功取得資料的時間 (含背景輪詢)
  const [updated, setUpdated] = useState<Date | null>(null);
  useEffect(() => {
    if (data) setUpdated(new Date());
  }, [data]);

  return (
    <div className="page page-body">
      {/* 總覽不放標題列；標題只給螢幕閱讀器 */}
      <h1 className="sr-only">總覽</h1>
      <div className="ovtop">
        {updated && <span>更新於 {formatHm(updated)}</span>}
        <button type="button" className="icon-btn" aria-label="重新整理" title="重新整理" onClick={reload}>
          <Icon name="refresh" />
        </button>
      </div>
      <MessageBar error={error} />
      {!data && !error && <OverviewSkeleton />}
      {data && (
        <div className="wg">
          <Widget icon="gear" title="系統" aside={services.length > 0 && <Dot tone={down === 0 ? "ok" : "bad"}>{down === 0 ? "正常" : `${down} 個異常`}</Dot>}>
            <div className="svc">
              {services.map((s) => (
                <Dot key={s.name} tone={serviceLabel(s.state).tone}>
                  <Txt value={s.name} />
                </Dot>
              ))}
            </div>
          </Widget>

          <Widget icon="shield" title="待核准" aside={<More to="#/approvals" />}>
            <div className={data.status.approvals_pending > 0 ? "big c-warn" : "big"}>{data.status.approvals_pending}</div>
            <table className="mini">
              <tbody>
                {data.approvals.slice(0, 4).map((a) => (
                  <tr key={a.id}>
                    <td className="ellipsis">
                      <Txt value={a.action} />
                    </td>
                    <td className="dim">
                      <Txt value={a.agent} />
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </Widget>

          <Widget icon="list" title="任務" wide aside={<More to="#/tasks" />}>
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

          <Widget icon="bot" title="Agent" wide aside={<More to="#/agents" />}>
            <table className="mini">
              <tbody>
                {data.agents.map((a) => (
                  <tr key={a.name}>
                    <td className="col-name">
                      <Dot tone={agentLabel(a.state).tone}>
                        <Txt value={a.name} />
                      </Dot>
                    </td>
                    <td className="ellipsis">
                      {a.task_id !== null ? (
                        <>
                          #{a.task_id} <Txt value={a.task_title} />
                        </>
                      ) : (
                        <span className="dim">{agentLabel(a.state).text}</span>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </Widget>

          <Widget icon="doc" title="最近的主機稽核" wide aside={<a className="more" href="#/audit">稽核</a>}>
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

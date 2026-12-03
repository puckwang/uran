import type { AgentView } from "../api/types";
import { Cmd, CmdBar, Dot, MessageBar, PageTitle, Txt } from "../components/ui";
import { agentLabel } from "../lib/labels";
import { useApi } from "../lib/useApi";
import { OVERVIEW_INTERVAL_MS } from "../components/OverviewContext";

const CHIP: Record<string, string> = { run: "chip run", warn: "chip warn" };

export function Agents() {
  const { data, error, loading, initial, reload } = useApi<AgentView[]>("/api/agents", OVERVIEW_INTERVAL_MS);
  return (
    <div className="page">
      <PageTitle icon="bot" title="Agent" />
      <CmdBar>
        <Cmd icon="refresh" label="重新整理" onClick={reload} />
      </CmdBar>
      <MessageBar error={error} />
      <div className="page-body">
        {data && data.length === 0 && !loading && <div className="empty">沒有資料</div>}
        <div className="cards" aria-busy={initial || undefined}>
          {initial &&
            [0, 1, 2].map((i) => (
              <article key={i} className="acard a-skel" aria-hidden="true">
                <span className="skel skel-title" />
                <span className="skel skel-line" />
              </article>
            ))}
          {data?.map((a) => {
            const l = agentLabel(a.state);
            return (
              <article key={a.name} className={a.state === "idle" ? "acard idle" : "acard"}>
                <div className="ah">
                  <Dot tone={l.tone} />
                  <h2>
                    <Txt value={a.name} />
                  </h2>
                  <span className="sp" />
                  <span className={CHIP[l.tone] ?? "chip"}>{l.text}</span>
                </div>
                {a.task_id !== null ? (
                  <div className="at">
                    <a href="#/tasks">#{a.task_id}</a> <Txt value={a.task_title} />
                  </div>
                ) : (
                  <div className="at dim">—</div>
                )}
              </article>
            );
          })}
        </div>
      </div>
    </div>
  );
}

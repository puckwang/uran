import { useState } from "react";
import { api } from "../api/client";
import type { AgentTodo, AgentTodos, AgentUsage, AgentView, AutoView, HandoverView, PendingItem, SystemView, UsageView } from "../api/types";
import { BarCell, UsagePie } from "../components/Charts";
import { Icon } from "../components/Icon";
import { OVERVIEW_INTERVAL_MS, useOverview } from "../components/OverviewContext";
import { Blade, Btn, Cmd, CmdBar, Dot, MessageBar, MinutesDialog, PageTitle, StatusBar, Txt } from "../components/ui";
import { agentLabel, todoLabel } from "../lib/labels";
import { agentMemLimit, cpuShare, formatBytes, formatCpu, formatDuration, percentOf, secondsLeft, TASK_LEFT_WARN_S } from "../lib/usage";
import { useAction, useApi } from "../lib/useApi";
import { clean } from "../lib/text";
import { checkMinutes } from "../lib/validate";

const CHIP: Record<string, string> = { run: "chip run", warn: "chip warn" };
const MAX_AUTO_MINUTES = 1440;

/** 分鐘數：1..=1440 的整數 */
export function checkAutoMinutes(s: string): string | null {
  return checkMinutes(s, MAX_AUTO_MINUTES);
}

/** 這個 agent 未完成的 todo：進行中在前、待辦在後 (同狀態依 id) */
export function todosOf(data: AgentTodos | null | undefined, agent: string): AgentTodo[] {
  const rank = (s: string) => (s === "doing" ? 0 : 1);
  return (data?.todos ?? []).filter((t) => t.agent === agent).sort((a, b) => rank(a.status) - rank(b.status) || a.todo_id - b.todo_id);
}

/** 與這個 agent 有關 (持有者或請求者) 的等待中交接 */
export function handoversOf(data: AgentTodos | null | undefined, agent: string): HandoverView[] {
  return (data?.handovers ?? []).filter((h) => h.from === agent || h.to === agent);
}

/**
 * auto 不能啟動的原因 (條件同 `auto.start`：GitLab 啟用、bot token 已設定)。
 * `secret_missing` 只在 GitLab 啟用且 token 未設定時出現，所以沒有它就是 GitLab 未啟用。
 */
export function autoBlocker(ready: boolean, pending: PendingItem[] | null | undefined): { text: string; to: string } | null {
  if (ready) return null;
  return pending?.some((p) => p.kind === "secret_missing" && p.count > 0)
    ? { text: "需要設定 GitLab bot token", to: "#/settings/secrets" }
    : { text: "需要啟用 GitLab", to: "#/settings/gitlab" };
}

function AutoBar({ auto, reload }: { auto: AutoView | null; reload: () => void }) {
  const [starting, setStarting] = useState(false);
  const stop = useAction();
  const pending = useApi<PendingItem[]>("/api/pending", OVERVIEW_INTERVAL_MS);
  if (!auto) return null;
  const left = secondsLeft(auto.until_ms);
  const blocker = autoBlocker(auto.ready, pending.data);
  return (
    <StatusBar
      label="Auto"
      className="ag-auto"
      error={stop.error}
      actions={
        auto.active ? (
          <Btn busy={stop.busy} onClick={() => void stop.run(() => api("/api/auto/stop", { method: "POST" })).then(reload)}>
            停止
          </Btn>
        ) : (
          <Btn disabled={!auto.ready} onClick={() => setStarting(true)}>
            啟動
          </Btn>
        )
      }
    >
      <Dot tone={auto.active ? "run" : "off"}>Auto {auto.active ? "開啟" : "關閉"}</Dot>
      {auto.active && <span className="stbar-i">剩餘 {formatDuration(left)}</span>}
      {!auto.active && auto.runs.length > 0 && <span className="stbar-i">進行中的任務 {auto.runs.length}</span>}
      <span className="stbar-i">
        24 小時任務 {auto.started_24h} / {auto.daily_limit}
      </span>
      {blocker && (
        <a className="stbar-why" href={blocker.to}>
          <Icon name="info" size={14} />
          {blocker.text}
        </a>
      )}
      {starting && (
        <MinutesDialog
          open={starting}
          title="啟動 Auto"
          max={MAX_AUTO_MINUTES}
          initial={auto.duration_minutes}
          confirmLabel="確認啟動"
          message={`期間內最多 ${auto.max_agents} 個無人值守的 agent 處理可信使用者的 GitLab MR 與 Issue (每個任務 ${auto.task_minutes} 分鐘、24 小時 ${auto.daily_limit} 個)。需要核准的操作仍要核准。`}
          onClose={() => setStarting(false)}
          onSubmit={async (minutes) => {
            await api("/api/auto/start", { method: "POST", body: { minutes } });
            reload();
          }}
        />
      )}
    </StatusBar>
  );
}

/** 交接一行：誰向誰請求哪個任務 (原因是 agent 寫的，只以純文字顯示) */
function HandoverLine({ h }: { h: HandoverView }) {
  return (
    <li>
      <span className="ag-ho-who">
        <Txt value={h.to} /> 請求接手 <Txt value={h.from} /> 的任務 <a href="#/tasks">#{h.task_id}</a>
      </span>
      {h.reason && <Txt className="ag-ho-why" value={h.reason} />}
    </li>
  );
}

function TodoList({ todos }: { todos: AgentTodo[] }) {
  return (
    <ul className="ag-todo">
      {todos.map((t) => {
        const l = todoLabel(t.status);
        return (
          <li key={t.todo_id}>
            <span className={CHIP[l.tone] ?? "chip"}>{l.text}</span>
            <Txt className="ag-todo-t" value={t.text} />
            {t.task_id !== null && (
              <a href="#/tasks" className="ag-todo-task">
                #{t.task_id}
              </a>
            )}
          </li>
        );
      })}
    </ul>
  );
}

/** 點卡片開的右側面板：交接、待辦、CPU 與 RAM、程序 (各自有資料時才顯示) */
function AgentBlade({ name, agent, sys, todos, handovers, onClose }: { name: string; agent: AgentUsage | undefined; sys: SystemView | null; todos: AgentTodo[]; handovers: HandoverView[]; onClose: () => void }) {
  return (
    <Blade title={<Txt value={name} />} sub={agent && <>背景程序 {agent.background}</>} onClose={onClose}>
      {handovers.length > 0 && (
        <section aria-label="交接">
          <ul className="ag-ho">
            {handovers.map((h) => (
              <HandoverLine key={h.handover_id} h={h} />
            ))}
          </ul>
        </section>
      )}
      {todos.length > 0 && (
        <section aria-label="待辦">
          <h3 className="ag-h">
            待辦 <span className="ag-h-n">{todos.length}</span>
          </h3>
          <TodoList todos={todos} />
        </section>
      )}
      {agent && <ProcSection agent={agent} sys={sys} titled={todos.length > 0 || handovers.length > 0} />}
    </Blade>
  );
}

/** 程序的指令：預設截斷；按下 (滑鼠或鍵盤) 展開完整內容 (伺服器已遮蔽、截到 200 字元) */
function CmdCell({ command }: { command: string }) {
  const [open, setOpen] = useState(false);
  return (
    <td className="mono ellipsis ag-cmd">
      <button type="button" className="ag-cmd-b" aria-expanded={open} title={clean(command)} onClick={() => setOpen((v) => !v)}>
        <Txt value={command} />
      </button>
    </td>
  );
}

function ProcSection({ agent, sys, titled }: { agent: AgentUsage; sys: SystemView | null; titled: boolean }) {
  const limit = agentMemLimit(sys);
  return (
    <section aria-label="程序">
      {titled && <h3 className="ag-h">資源與程序</h3>}
      <div className="ov-pies ag-pies">
        <UsagePie percent={cpuShare(agent.cpu_x10, sys?.cpus)} title="CPU" sub={sys?.cpus ? `${sys.cpus} 核` : undefined} />
        <UsagePie percent={percentOf(agent.mem, limit)} title="RAM" sub={limit === null ? formatBytes(agent.mem) : `${formatBytes(agent.mem)} / ${formatBytes(limit)}`} />
      </div>
      <table className="grid ag-procs">
        <thead>
          <tr>
            <th className="num">PID</th>
            <th>指令</th>
            <th className="num">CPU</th>
            <th className="num">RAM</th>
            <th className="num">時間</th>
          </tr>
        </thead>
        <tbody>
          {agent.procs.map((p) => (
            <tr key={p.pid}>
              <td className="num">{p.pid}</td>
              <CmdCell command={p.command} />
              <td className="num">{formatCpu(p.cpu_x10, sys?.cpus)}</td>
              <td className="num">{formatBytes(p.mem)}</td>
              <td className="num">{formatDuration(p.seconds)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}

export function Agents() {
  const { data, error, loading, initial, reload } = useApi<AgentView[]>("/api/agents", OVERVIEW_INTERVAL_MS);
  const usage = useApi<UsageView>("/api/agents/usage", OVERVIEW_INTERVAL_MS);
  const sys = useApi<SystemView>("/api/system", OVERVIEW_INTERVAL_MS);
  const auto = useApi<AutoView>("/api/auto", OVERVIEW_INTERVAL_MS);
  const todos = useApi<AgentTodos>("/api/agents/todos", OVERVIEW_INTERVAL_MS);
  const overview = useOverview();
  const [shown, setShown] = useState<string | null>(null);
  const usageOf = (name: string) => usage.data?.agents.find((a) => a.name === name);
  const runOf = (name: string) => auto.data?.runs.find((r) => r.agent === name);
  const hasDetail = (name: string) => usageOf(name) !== undefined || todosOf(todos.data, name).length > 0 || handoversOf(todos.data, name).length > 0;
  const detail = shown !== null && hasDetail(shown) ? shown : null;
  const refresh = () => {
    reload();
    usage.reload();
    sys.reload();
    auto.reload();
    todos.reload();
    overview.reload();
  };
  return (
    <div className={detail ? "has-blade" : "no-blade"}>
      <div className="page">
        <PageTitle icon="bot" title="Agent" />
        <CmdBar>
          <Cmd icon="refresh" label="重新整理" onClick={refresh} />
        </CmdBar>
        <MessageBar error={error ?? auto.error ?? todos.error} />
        <div className="page-body">
          <AutoBar auto={auto.data} reload={refresh} />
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
              const u = usageOf(a.name);
              const run = runOf(a.name);
              const isAuto = a.name.startsWith("auto-");
              const todoCount = todos.data ? todosOf(todos.data, a.name).length : null;
              return (
                <article key={a.name} className={["acard", a.state === "idle" ? "idle" : "", shown === a.name ? "on" : ""].filter(Boolean).join(" ")}>
                  <button type="button" className="ag-open" aria-label={`${a.name} 的詳細`} disabled={!hasDetail(a.name)} onClick={() => setShown(a.name)} />
                  <div className="ah">
                    <Dot tone={l.tone} />
                    <h2>
                      <Txt value={a.name} />
                    </h2>
                    {isAuto && <span className="tag">auto</span>}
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
                  <div className="ag-usage">
                    <span className="ag-k">CPU</span>
                    {u ? <BarCell percent={cpuShare(u.cpu_x10, sys.data?.cpus)} text={formatCpu(u.cpu_x10, sys.data?.cpus)} label={`${a.name} CPU`} /> : <span className="ag-na">—</span>}
                    <span className="ag-k">RAM</span>
                    {u ? <BarCell percent={percentOf(u.mem, agentMemLimit(sys.data))} text={formatBytes(u.mem)} label={`${a.name} RAM`} /> : <span className="ag-na">—</span>}
                    <span className="ag-k">背景程序</span>
                    <span className="ag-bg">{u ? u.background : "—"}</span>
                    <span className="ag-k">待辦</span>
                    <span className="ag-todo-n">{todoCount ?? "—"}</span>
                    {run?.remaining_s != null && (
                      <>
                        <span className="ag-k">任務剩餘</span>
                        <span className={run.remaining_s <= TASK_LEFT_WARN_S ? "ag-left warn" : "ag-left"}>{formatDuration(run.remaining_s)}</span>
                      </>
                    )}
                  </div>
                </article>
              );
            })}
          </div>
        </div>
      </div>
      {detail && <AgentBlade name={detail} agent={usageOf(detail)} sys={sys.data} todos={todosOf(todos.data, detail)} handovers={handoversOf(todos.data, detail)} onClose={() => setShown(null)} />}
    </div>
  );
}

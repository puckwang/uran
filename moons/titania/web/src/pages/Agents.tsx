import { useEffect, useState, type FormEvent } from "react";
import { api, ApiError } from "../api/client";
import { TASK_KINDS, type AgentDetail, type AgentFileKind, type AgentTodo, type AgentTodos, type AgentUsage, type AgentView, type AutoStatusView, type HookUsage, type EnvironmentView, type PendingItem, type SystemView, type UsageView } from "../api/types";
import { BarCell, UsagePie } from "../components/Charts";
import { ClaudeLayers } from "../components/ClaudeLayers";
import { RenameDialog } from "../components/RenameDialog";
import { POLL, useOverview } from "../components/OverviewContext";
import { Btn, Cmd, CmdBar, CmdSep, Confirm, DetailTitle, Dialog, Dot, Field, MessageBar, type Fact, MinutesDialog, PageTitle, SelectField, Txt } from "../components/ui";
import { setFlash, useFlash } from "../lib/flash";
import { go, href } from "../lib/router";
import { checkName, checkRange, checkSettingsJson, kindText, ruleDraft, rulesFromDrafts, taskLeftSeconds, type RuleDraft } from "../lib/auto";
import { formatMs, formatTime, query } from "../lib/format";
import { agentLabel, todoLabel } from "../lib/labels";
import { agentMemLimit, cpuShare, formatBytes, formatCpu, formatDuration, percentOf, secondsLeft, TASK_LEFT_WARN_S } from "../lib/usage";
import { useAction, useApi, useBusy } from "../lib/useApi";
import { clean } from "../lib/text";
import { checkMinutes } from "../lib/validate";

const CHIP: Record<string, string> = { run: "chip run", warn: "chip warn", ok: "chip ok" };
export const MAX_AUTO_MINUTES = 1440;

/** 分鐘數：1..=1440 的整數 */
export function checkAutoMinutes(s: string): string | null {
  return checkMinutes(s, MAX_AUTO_MINUTES);
}

/** 這個 agent 未完成的 todo：進行中在前、待辦在後 (同狀態依 id) */
export function todosOf(data: AgentTodos | null | undefined, agent: string): AgentTodo[] {
  const rank = (s: string) => (s === "doing" ? 0 : 1);
  return (data?.todos ?? []).filter((t) => t.agent === agent).sort((a, b) => rank(a.status) - rank(b.status) || a.todo_id - b.todo_id);
}

/**
 * MR、Issue 不能交給 Auto 的原因 (GitLab 啟用、bot token 已設定)。
 * `secret_missing` 只在 GitLab 啟用且 token 未設定時出現，所以沒有它就是 GitLab 未啟用。
 */
export function autoBlocker(ready: boolean, pending: PendingItem[] | null | undefined): { text: string; to: string } | null {
  if (ready) return null;
  return pending?.some((p) => p.kind === "secret_missing" && p.count > 0)
    ? { text: "需要設定 GitLab bot token", to: "#/settings/secrets" }
    : { text: "需要啟用 GitLab", to: "#/settings/gitlab" };
}

/** Auto 開啟中 */
export const autoOn = (a: Pick<AgentView, "auto_until_ms">, now: number = Date.now()) => a.auto_until_ms !== null && a.auto_until_ms > now;

/** 開啟 Auto 的確認 (警示、分鐘數、結束時間) */
export function AutoStartDialog({ agent, auto, onClose, onStarted }: { agent: string | null; auto: AutoStatusView | null; onClose: () => void; onStarted: (agent: string) => void }) {
  if (agent === null) return null;
  const a = auto?.agents.find((x) => x.name === agent);
  const name = clean(agent);
  const facts: Fact[] = [
    ["處理的任務", a === undefined ? `指定給 ${name} 或符合它的規則` : a.rules > 0 ? `指定給 ${name} 或符合它的 ${a.rules} 條規則` : `只處理指定給 ${name} 的任務，目前沒有規則`],
    ...(a ? [["同時執行", `最多 ${a.concurrency} 個任務，每個 ${a.task_minutes} 分鐘`] as const] : []),
    ["Tool 權限", "「ask」視為拒絕，因為無人可詢問"],
    ["核准", "需要核准的操作仍要你核准"],
  ];
  const gitlab = auto && !auto.gitlab_ready ? "GitLab 尚未就緒：MR、Issue 不會交給 Auto，只處理一般任務。" : null;
  return (
    <MinutesDialog
      open
      title={`開啟 ${clean(agent)} 的 Auto`}
      max={MAX_AUTO_MINUTES}
      initial={auto?.duration_minutes ?? 30}
      confirmLabel="確認開啟"
      risk={{ headline: `期間內 ${name} 會無人看管地執行任務。`, facts, notes: [gitlab] }}
      onClose={onClose}
      onSubmit={async (minutes) => {
        await api("/api/auto/start", { method: "POST", body: { agent, minutes } });
        onStarted(agent);
      }}
    />
  );
}

/** 所有 Agent 的待辦，依 Agent 分組 (Agent 依名稱；每組內進行中在前) */
export function todoGroups(data: AgentTodos | null | undefined): { agent: string; todos: AgentTodo[] }[] {
  const names = [...new Set((data?.todos ?? []).map((t) => t.agent))].sort();
  return names.map((agent) => ({ agent, todos: todosOf(data, agent) }));
}

/** 狀態的數量 (進行中、待辦、其他) */
export function todoCounts(todos: readonly AgentTodo[]): { doing: number; open: number; other: number } {
  const doing = todos.filter((t) => t.status === "doing").length;
  const open = todos.filter((t) => t.status === "open").length;
  return { doing, open, other: todos.length - doing - open };
}

/** 待辦 (所有 Agent)：依 Agent 分組的清單 */
function TodosView({ data, loading }: { data: AgentTodos | null; loading: boolean }) {
  const groups = todoGroups(data);
  const all = data?.todos ?? [];
  const c = todoCounts(all);
  return (
    <section className="dsec ag-todos" aria-label="所有待辦">
      <p className="ag-todos-sum">
        共 {all.length} 項 · 進行中 {c.doing} · 待辦 {c.open}
        {c.other > 0 && ` · 其他 ${c.other}`}
        <span className="dim"> · Agent 以 MCP tool 寫入；完成的不列出</span>
      </p>
      {loading && <span className="skel skel-line" aria-hidden="true" />}
      {!loading && groups.length === 0 && <div className="empty">沒有待辦</div>}
      {groups.map((g) => (
        <div key={g.agent} className="ag-todo-g" role="group" aria-label={`${clean(g.agent)} 的待辦`}>
          <h3 className="ag-todo-gh">
            <a href={href({ page: "agent", name: g.agent })}>{clean(g.agent)}</a>
            <span className="ag-h-n">{g.todos.length}</span>
          </h3>
          <TodoList todos={g.todos} />
        </div>
      ))}
    </section>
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
              <a href={href({ page: "tasks", id: t.task_id })} className="ag-todo-task">
                #{t.task_id}
              </a>
            )}
            <span className="ag-todo-at dim">{formatTime(t.updated, false)}</span>
          </li>
        );
      })}
    </ul>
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

function ProcSection({ agent, sys }: { agent: AgentUsage; sys: SystemView | null }) {
  const limit = agentMemLimit(sys);
  return (
    <section className="dsec" aria-label="程序">
      <h2 className="ag-h">
        資源與程序 <span className="ag-h-n">背景 {agent.background}</span>
      </h2>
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

/** 一條 Auto 規則：任務類型 (勾選)、專案、群組 (多行) */
function RuleEditor({ index, rule, onChange, onRemove }: { index: number; rule: RuleDraft; onChange: (r: RuleDraft) => void; onRemove: () => void }) {
  const n = index + 1;
  return (
    <fieldset className="ag-rule" aria-label={`規則 ${n}`}>
      <div className="ag-rule-h">
        <legend>規則 {n}</legend>
        <button type="button" className="linkbtn" onClick={onRemove}>
          移除
        </button>
      </div>
      <div className="ag-kinds" role="group" aria-label="任務類型">
        {TASK_KINDS.map((k) => (
          <label key={k} className="check">
            <input
              type="checkbox"
              checked={rule.kinds.includes(k)}
              onChange={(e) => onChange({ ...rule, kinds: e.target.checked ? TASK_KINDS.filter((x) => x === k || rule.kinds.includes(x)) : rule.kinds.filter((x) => x !== k) })}
            />
            {kindText(k)}
          </label>
        ))}
      </div>
      <Field label="專案 (id 或 group/project，一行一項)">
        <textarea className="mono" rows={2} value={rule.projects} spellCheck={false} autoCapitalize="none" onChange={(e) => onChange({ ...rule, projects: e.target.value })} />
      </Field>
      <Field label="群組 (一行一項)">
        <textarea className="mono" rows={2} value={rule.groups} spellCheck={false} autoCapitalize="none" onChange={(e) => onChange({ ...rule, groups: e.target.value })} />
      </Field>
    </fieldset>
  );
}

/** Agent 設定表單的編輯中的值 */
export interface AgentDraft {
  environment: string;
  concurrency: string;
  task_minutes: string;
  rules: RuleDraft[];
}

/** 表單是否與伺服器的值不同 (沒有修改時停用「儲存 Agent 設定」) */
export function agentDirty(detail: AgentDetail, x: AgentDraft): boolean {
  const rulesKey = (rs: readonly RuleDraft[]) => JSON.stringify(rs.map((r) => [r.kinds, r.projects, r.groups]));
  return x.environment !== detail.environment || x.concurrency !== String(detail.concurrency) || x.task_minutes !== String(detail.task_minutes) || rulesKey(x.rules) !== rulesKey(detail.rules.map(ruleDraft));
}

/** Agent 的設定：Environment、並行數、每個任務的分鐘數、Auto 規則；由表單底部的「儲存 Agent 設定」送出 */
function AgentSettings({ detail, envs, onSaved }: { detail: AgentDetail; envs: EnvironmentView[]; onSaved: () => void }) {
  const act = useAction();
  const [env, setEnv] = useState(detail.environment);
  const [concurrency, setConcurrency] = useState(String(detail.concurrency));
  const [minutes, setMinutes] = useState(String(detail.task_minutes));
  const [rules, setRules] = useState<RuleDraft[]>(() => detail.rules.map(ruleDraft));
  const [errors, setErrors] = useState<Record<string, string | null>>({});
  // 儲存後重新讀取：以伺服器的值為準
  const sig = JSON.stringify([detail.environment, detail.concurrency, detail.task_minutes, detail.rules]);
  useEffect(() => {
    setEnv(detail.environment);
    setConcurrency(String(detail.concurrency));
    setMinutes(String(detail.task_minutes));
    setRules(detail.rules.map(ruleDraft));
  }, [sig]);
  const dirty = agentDirty(detail, { environment: env, concurrency, task_minutes: minutes, rules });
  const envOptions = envs.some((e) => e.name === env) ? envs.map((e) => ({ value: e.name, label: e.name })) : [...envs.map((e) => ({ value: e.name, label: e.name })), { value: env, label: env }];
  const save = async (e: FormEvent) => {
    e.preventDefault();
    const built = rulesFromDrafts(rules);
    const local = { concurrency: checkRange(concurrency, 1, 4), minutes: checkRange(minutes, 1, 120), rules: "error" in built ? built.error : null };
    setErrors(local);
    if (Object.values(local).some(Boolean) || "error" in built) return;
    const ok = await act.run(
      () => api("/api/agents/save", { method: "POST", body: { name: detail.name, environment: env, concurrency: Number(concurrency), task_minutes: Number(minutes), rules: built.rules } }),
      "已儲存 Agent 設定",
    );
    if (ok) onSaved();
  };
  return (
    <form className="ag-form" aria-label="Agent 設定" onSubmit={(e) => void save(e)} noValidate>
      <section className="dsec" aria-label="設定">
        <h2 className="ag-h">設定</h2>
        <div className="ag-nums3">
          <SelectField name="environment" label="Environment" value={env} options={envOptions} onChange={setEnv} />
          <Field label="並行數 (1–4)" error={errors.concurrency}>
            <input name="concurrency" inputMode="numeric" value={concurrency} onChange={(e) => setConcurrency(e.target.value)} />
          </Field>
          <Field label="每個任務 (分鐘，1–120)" error={errors.minutes}>
            <input name="task_minutes" inputMode="numeric" value={minutes} onChange={(e) => setMinutes(e.target.value)} />
          </Field>
        </div>
      </section>
      <section className="dsec" aria-label="Auto 規則">
        <h2 className="ag-h">
          Auto 規則 <span className="ag-h-n">{rules.length}</span>
        </h2>
        <p className="ag-note">符合任一條規則的 MR、Issue、任務才會交給這個 Agent；沒有規則時只處理指定給它的任務。專案與群組都空白時為所有專案。</p>
        <div className="ag-rules">
          {rules.map((r, i) => (
            <RuleEditor key={i} index={i} rule={r} onChange={(n) => setRules((rs) => rs.map((x, j) => (j === i ? n : x)))} onRemove={() => setRules((rs) => rs.filter((_, j) => j !== i))} />
          ))}
        </div>
        {errors.rules && (
          <span className="field-e" role="alert">
            <Txt value={errors.rules} />
          </span>
        )}
        <div className="ag-actions">
          <Btn onClick={() => setRules((rs) => [...rs, { kinds: ["mr"], projects: "", groups: "" }])}>新增規則</Btn>
        </div>
      </section>
      <div className="ag-actions">
        <span className="sp" />
        <Btn type="submit" primary busy={act.busy} disabled={!dirty}>
          儲存 Agent 設定
        </Btn>
      </div>
      <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
    </form>
  );
}

const FILE_TEXT: Record<AgentFileKind, { title: string; note: string; button: string }> = {
  memory: { title: "CLAUDE.md", note: "Agent 的 workspace 內的 CLAUDE.md；Agent 自己也可能修改這個檔案。", button: "儲存 CLAUDE.md" },
  settings: { title: "Tool 權限", note: "settings.json：只接受 permissions 的 allow、ask、deny。Auto (headless) 執行時「ask」視為拒絕。", button: "儲存 Tool 權限" },
};

/** Agent 的 CLAUDE.md 或 Tool 權限 (整個檔案) */
function AgentFile({ name, file, text, onSaved }: { name: string; file: AgentFileKind; text: string; onSaved: () => void }) {
  const [draft, setDraft] = useState(text);
  useEffect(() => setDraft(text), [text]);
  const [err, setErr] = useState<string | null>(null);
  const act = useAction();
  const t = FILE_TEXT[file];
  return (
    <section className="dsec ag-file" aria-label={t.title}>
      <h2 className="ag-h">{t.title}</h2>
      <p className="ag-note">{t.note}</p>
      <ClaudeLayers file={file} scope="agent" agent={name} />
      <div className="field">
        <textarea className="mono" name={file} aria-label={t.title} rows={file === "memory" ? 12 : 8} value={draft} spellCheck={false} autoCapitalize="none" onChange={(e) => setDraft(e.target.value)} />
        {err && (
          <span className="field-e" role="alert">
            <Txt value={err} />
          </span>
        )}
      </div>
      <div className="ag-actions">
        <span className="sp" />
        <Btn
          primary
          busy={act.busy}
          disabled={draft === text}
          onClick={() => {
            const local = file === "settings" ? checkSettingsJson(draft) : null;
            setErr(local);
            if (local === null) void act.run(() => api("/api/agents/file", { method: "POST", body: { name, file, text: draft } }), `已儲存 ${t.title}`).then((ok) => ok && onSaved());
          }}
        >
          {t.button}
        </Btn>
      </div>
      <MessageBar error={act.error} notice={act.notice} />
    </section>
  );
}

/** 數字加上千分位 */
function n(v: number): string {
  return v.toLocaleString("en-US");
}

/** 近 7 天的用量：tool (含失敗)、skill、各 model 的 token；hook 沒有回報時警示 */
function HookUsageSection({ usage }: { usage: HookUsage }) {
  const empty = usage.tools.length === 0 && usage.skills.length === 0 && usage.tokens.length === 0;
  return (
    <section className="dsec" aria-label="用量">
      <h2 className="ag-h">
        用量 <span className="ag-h-n">近 7 天{usage.last_ms !== null && ` · 最後回報 ${formatMs(usage.last_ms)}`}</span>
      </h2>
      {usage.hook_warning && (
        <p className="ag-warn" role="alert">
          近 24 小時的 Auto 執行沒有任何用量回報：hook 可能沒有作用 (例如組織設定停用了 hook)。
        </p>
      )}
      {empty && !usage.hook_warning && <p className="ag-note">沒有回報。</p>}
      {usage.tokens.length > 0 && (
        <table className="grid ag-utab" aria-label="Token">
          <thead>
            <tr>
              <th>Model</th>
              <th className="num">輸入</th>
              <th className="num">輸出</th>
              <th className="num">快取讀取</th>
              <th className="num">快取寫入</th>
              <th className="num">回合</th>
            </tr>
          </thead>
          <tbody>
            {usage.tokens.map((t) => (
              <tr key={t.model}>
                <td className="mono">{t.model ? <Txt value={t.model} /> : "—"}</td>
                <td className="num">{n(t.input)}</td>
                <td className="num">{n(t.output)}</td>
                <td className="num">{n(t.cache_read)}</td>
                <td className="num">{n(t.cache_creation)}</td>
                <td className="num">{n(t.turns)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {usage.tools.length > 0 && (
        <table className="grid ag-utab" aria-label="Tool">
          <thead>
            <tr>
              <th>Tool</th>
              <th className="num">次數</th>
              <th className="num">失敗</th>
            </tr>
          </thead>
          <tbody>
            {usage.tools.map((t) => (
              <tr key={t.name}>
                <td className="mono">
                  <Txt value={t.name} />
                </td>
                <td className="num">{n(t.count)}</td>
                <td className={t.failures > 0 ? "num ag-fail" : "num"}>{n(t.failures)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {usage.skills.length > 0 && (
        <table className="grid ag-utab" aria-label="Skill">
          <thead>
            <tr>
              <th>Skill</th>
              <th className="num">次數</th>
            </tr>
          </thead>
          <tbody>
            {usage.skills.map((t) => (
              <tr key={t.name}>
                <td className="mono">
                  <Txt value={t.name} />
                </td>
                <td className="num">{n(t.count)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
}

/** Agent 的詳細頁 (#/agents/<名稱>)：設定、Auto 規則、CLAUDE.md、Tool 權限、用量、待辦、資源與程序 */
export function AgentPage({ name }: { name: string }) {
  const detail = useApi<AgentDetail>(`/api/agents/detail${query({ name })}`);
  const list = useApi<AgentView[]>("/api/agents", POLL);
  const usage = useApi<UsageView>("/api/agents/usage", POLL);
  const sys = useApi<SystemView>("/api/system", POLL);
  const auto = useApi<AutoStatusView>("/api/auto", POLL);
  const todos = useApi<AgentTodos>("/api/agents/todos", POLL);
  const envs = useApi<EnvironmentView[]>("/api/environments");
  const overview = useOverview();
  const act = useAction();
  useFlash(act.setNotice);
  const [asking, setAsking] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const [starting, setStarting] = useState(false);
  const d = detail.data;
  const view = list.data?.find((a) => a.name === name);
  const on = view ? autoOn(view) : false;
  const agentUsage = usage.data?.agents.find((a) => a.name === name);
  const myTodos = todosOf(todos.data, name);
  const refreshing = detail.refreshing || list.refreshing || usage.refreshing;
  const refresh = () => {
    detail.reload();
    list.reload();
    usage.reload();
    sys.reload();
    auto.reload();
    todos.reload();
    envs.reload();
    overview.reload();
  };
  const remove = () =>
    void act.run(async () => {
      await api("/api/agents/delete", { method: "POST", body: { name } });
      setFlash(`已刪除 ${name}`);
      overview.reload();
      go({ page: "agents" });
    });
  const stopAuto = () => void act.run(() => api("/api/auto/stop", { method: "POST", body: { agent: name } }), `已停止 ${name} 的 Auto`).then(refresh);
  return (
    <div className="page">
      <DetailTitle icon="bot" parent="Agent" parentHref={href({ page: "agents" })} title={<Txt value={name} />} />
      <CmdBar>
        {on ? <Cmd icon="stop" label="停止 Auto" onClick={stopAuto} disabled={act.busy} /> : <Cmd icon="play" label="開啟 Auto" onClick={() => setStarting(true)} disabled={!view?.configured} />}
        <Cmd icon="edit" label="改名" onClick={() => setRenaming(true)} disabled={!d || act.busy} />
        <Cmd icon="x" label="刪除 Agent" danger onClick={() => setAsking(true)} disabled={!d || act.busy} />
        <CmdSep />
        <Cmd icon="refresh" label="重新整理" onClick={refresh} busy={refreshing} />
      </CmdBar>
      <MessageBar error={act.error ?? detail.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <div className="detail">
        {d && (
          <p className="ag-meta">
            {view && (
              <>
                <Dot tone={agentLabel(view.state).tone}>{agentLabel(view.state).text}</Dot>
                <span>Auto {on ? `開啟 · 剩餘 ${formatDuration(secondsLeft(view.auto_until_ms))}` : "關閉"}</span>
                {view.sessions > 0 && <span className="tag">session {view.sessions}</span>}
              </>
            )}
            <span>
              Environment{" "}
              <a href={href({ page: "environment", name: d.environment })} className="mono">
                {clean(d.environment)}
              </a>
            </span>
          </p>
        )}
        {detail.initial && <span className="skel skel-line" aria-hidden="true" />}
        {d && (
          <>
            <AgentSettings
              detail={d}
              envs={envs.data ?? []}
              onSaved={() => {
                detail.reload();
                list.reload();
                overview.reload();
              }}
            />
            <div className="ag-files">
              <AgentFile name={name} file="memory" text={d.memory} onSaved={detail.reload} />
              <AgentFile name={name} file="settings" text={d.settings} onSaved={detail.reload} />
            </div>
            <HookUsageSection usage={d.usage} />
          </>
        )}
        <section className="dsec" aria-label="待辦">
          <h2 className="ag-h">
            待辦 <span className="ag-h-n">{todos.data ? myTodos.length : "—"}</span>
          </h2>
          {todos.data && myTodos.length === 0 && <div className="empty ag-todo-empty">沒有待辦</div>}
          {!todos.data && todos.loading && <span className="skel skel-line" aria-hidden="true" />}
          {myTodos.length > 0 && <TodoList todos={myTodos} />}
          <p className="ag-todo-more">
            <a href={href({ page: "agents", todos: true })}>所有 Agent 的待辦</a>
          </p>
        </section>
        {agentUsage && <ProcSection agent={agentUsage} sys={sys.data} />}
      </div>
      <RenameDialog
        open={renaming}
        kind="Agent"
        name={name}
        path="/api/agents/rename"
        facts={AGENT_RENAME_FACTS}
        onClose={() => setRenaming(false)}
        onRenamed={(to) => {
          setFlash(`已把 ${name} 改名為 ${to}`);
          overview.reload();
          go({ page: "agent", name: to });
        }}
      />
      <Confirm
        message={asking ? `刪除 Agent ${name}？` : null}
        facts={[
          ["刪除", "設定與 Tool 權限"],
          ["保留", "workspace 的資料夾與其中的 CLAUDE.md"],
          ["無法刪除", "有 session、Auto 開啟、持有或被指定任務時"],
        ]}
        title="刪除 Agent"
        confirmLabel="刪除"
        danger
        onCancel={() => setAsking(false)}
        onConfirm={() => {
          setAsking(false);
          remove();
        }}
      />
      <AutoStartDialog
        agent={starting ? name : null}
        auto={auto.data}
        onClose={() => setStarting(false)}
        onStarted={(n) => {
          act.setNotice(`已開啟 ${n} 的 Auto`);
          refresh();
        }}
      />
    </div>
  );
}

/** 新增 Agent：名稱與 Environment (其他設定在面板) */
/** Agent 改名的說明 */
const AGENT_RENAME_FACTS = [
  ["跟著改", "workspace 的資料夾 (含 CLAUDE.md、repo)、Tool 權限、Auto 設定與分派順序、todo、指定給它的任務"],
  ["維持舊名", "已結束的任務、執行紀錄、稽核與 Claude 的對話紀錄 (--resume)"],
  ["無法改名", "有 session、Auto 開啟、持有任務或有待核准時"],
] as const;

function NewAgentDialog({ open, envs, onClose, onCreated }: { open: boolean; envs: EnvironmentView[]; onClose: () => void; onCreated: (name: string) => void }) {
  const [name, setName] = useState("");
  const [env, setEnv] = useState("default");
  const [errors, setErrors] = useState<{ name?: string | null; form?: string | null }>({});
  const { busy, run } = useBusy();
  const options = envs.length > 0 ? envs.map((e) => ({ value: e.name, label: e.name })) : [{ value: "default", label: "default" }];
  useEffect(() => {
    if (open && envs.length > 0 && !envs.some((e) => e.name === env)) setEnv(envs[0]!.name);
  }, [open, envs, env]);
  const close = () => {
    setName("");
    setErrors({});
    onClose();
  };
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const local = { name: checkName(name) };
    setErrors(local);
    if (local.name) return;
    await run(async () => {
      try {
        await api("/api/agents/save", { method: "POST", body: { name, environment: env, concurrency: 1, task_minutes: 15, rules: [] } });
        onCreated(name);
        close();
      } catch (err) {
        const msg = err instanceof ApiError ? err.message : "請求失敗";
        setErrors(err instanceof ApiError && err.field === "name" ? { name: msg } : { form: msg });
      }
    });
  };
  return (
    <Dialog open={open} title="新增 Agent" onClose={close}>
      <form onSubmit={(e) => void submit(e)} noValidate>
        <div className="dialog-b">
        <Field label="名稱" error={errors.name}>
          <input name="name" className="mono" value={name} onChange={(e) => setName(e.target.value)} spellCheck={false} autoCapitalize="none" autoFocus />
        </Field>
        <SelectField name="environment" label="Environment" value={env} options={options} onChange={setEnv} />
        <p className="ag-note">並行數 1、每個任務 15 分鐘、沒有規則；建立後在 Agent 的頁面修改。</p>
        <MessageBar error={errors.form ?? null} />
        </div>
        <div className="dialog-f">
          <Btn type="submit" primary busy={busy}>
            新增
          </Btn>
          <Btn onClick={close}>取消</Btn>
        </div>
      </form>
    </Dialog>
  );
}

export function Agents({ todos: showTodos = false }: { todos?: boolean }) {
  const { data, error, loading, initial, refreshing, reload } = useApi<AgentView[]>("/api/agents", POLL);
  const usage = useApi<UsageView>("/api/agents/usage", POLL);
  const sys = useApi<SystemView>("/api/system", POLL);
  const auto = useApi<AutoStatusView>("/api/auto", POLL);
  const todos = useApi<AgentTodos>("/api/agents/todos", POLL);
  const envs = useApi<EnvironmentView[]>("/api/environments");
  const overview = useOverview();
  const action = useAction();
  useFlash(action.setNotice);
  const [adding, setAdding] = useState(false);
  const [starting, setStarting] = useState<string | null>(null);
  const [stopAll, setStopAll] = useState(false);
  const [stopping, setStopping] = useState<string | null>(null);
  const usageOf = (name: string) => usage.data?.agents.find((a) => a.name === name);
  const runsOf = (name: string) => auto.data?.agents.find((a) => a.name === name);
  const anyAuto = (data ?? []).some((a) => autoOn(a));
  const refresh = () => {
    reload();
    usage.reload();
    sys.reload();
    auto.reload();
    todos.reload();
    envs.reload();
    overview.reload();
  };
  const stop = async (agent: string | null) => {
    setStopping(agent ?? "*");
    try {
      await action.run(() => api("/api/auto/stop", { method: "POST", body: agent === null ? {} : { agent } }), agent === null ? "已停止所有 Agent 的 Auto" : `已停止 ${agent} 的 Auto`);
    } finally {
      setStopping(null);
    }
    refresh();
  };
  return (
    <div className="no-blade">
      <div className="page">
        <PageTitle icon="bot" title="Agent" />
        <CmdBar>
          <Cmd icon="add" label="新增 Agent" onClick={() => setAdding(true)} />
          <Cmd icon="stop" label="全部停止" onClick={() => setStopAll(true)} disabled={!anyAuto || action.busy} busy={stopping === "*"} />
          <CmdSep />
          <Cmd icon="refresh" label="重新整理" onClick={refresh} busy={refreshing} />
        </CmdBar>
        <MessageBar error={action.error ?? error ?? auto.error ?? todos.error} notice={action.notice} onClose={action.error ? () => action.setError(null) : undefined} />
        <nav className="tabs" aria-label="檢視">
          <a href={href({ page: "agents" })} className={showTodos ? undefined : "on"} aria-current={showTodos ? undefined : "page"}>
            Agent <span className="tabs-n">{data ? data.length : "—"}</span>
          </a>
          <a href={href({ page: "agents", todos: true })} className={showTodos ? "on" : undefined} aria-current={showTodos ? "page" : undefined}>
            待辦 <span className="tabs-n">{todos.data ? todos.data.todos.length : "—"}</span>
          </a>
        </nav>
        {showTodos && (
          <div className="page-body">
            <TodosView data={todos.data} loading={todos.initial} />
          </div>
        )}
        {!showTodos && (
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
                const u = usageOf(a.name);
                const on = autoOn(a);
                const runs = runsOf(a.name);
                const lefts = (runs?.running ?? []).map((r) => taskLeftSeconds(r.started_ms, runs!.task_minutes));
                const left = lefts.length > 0 ? Math.min(...lefts) : null;
                const todoCount = todos.data ? todosOf(todos.data, a.name).length : null;
                return (
                  <article key={a.name} className={["acard", a.state === "off" ? "idle" : ""].filter(Boolean).join(" ")}>
                    {a.configured && <a className="ag-open" href={href({ page: "agent", name: a.name })} aria-label={`${a.name} 的詳細`} />}
                    <div className="ah">
                      <Dot tone={l.tone} />
                      <h2 title={clean(a.name)}>
                        <Txt value={a.name} />
                      </h2>
                      {a.sessions > 0 && <span className="tag">session {a.sessions}</span>}
                      {!a.configured && (
                        <span className="tag warn">已移除</span>
                      )}
                      <span className="sp" />
                      <span className={CHIP[l.tone] ?? "chip"}>{l.text}</span>
                    </div>
                    {a.task_id !== null ? (
                      <div className="at">
                        <a href={href({ page: "tasks", id: a.task_id })}>#{a.task_id}</a> <Txt value={a.task_title} />
                      </div>
                    ) : a.stuck_task !== null ? (
                      <div className="at">
                        <span className="tag warn ag-stuck">
                          卡住的任務 <a href={href({ page: "tasks", id: a.stuck_task })}>#{a.stuck_task}</a>
                        </span>
                      </div>
                    ) : (
                      <div className="at dim">—</div>
                    )}
                    {!a.configured && (
                      <p className="dim ag-removed">已從設定移除：結束它的 session，並在任務面板「釋放任務」後就不再列出</p>
                    )}
                    {a.configured && <div className="ag-autorow">
                      <Dot tone={on ? "run" : "off"}>Auto {on ? "開啟" : "關閉"}</Dot>
                      {on && <span className="ag-left">剩餘 {formatDuration(secondsLeft(a.auto_until_ms))}</span>}
                      <span className="sp" />
                      {on ? (
                        <Btn className="ag-toggle" busy={stopping === a.name} disabled={action.busy} onClick={() => void stop(a.name)} aria-label={`停止 ${a.name} 的 Auto`}>
                          停止
                        </Btn>
                      ) : (
                        <Btn className="ag-toggle" onClick={() => setStarting(a.name)} aria-label={`開啟 ${a.name} 的 Auto`}>
                          開啟
                        </Btn>
                      )}
                    </div>}
                    <div className="ag-usage">
                      <span className="ag-k">Environment</span>
                      <Txt className="ag-env" value={a.environment || "—"} />
                      <span className="ag-k">CPU</span>
                      {u ? <BarCell percent={cpuShare(u.cpu_x10, sys.data?.cpus)} text={formatCpu(u.cpu_x10, sys.data?.cpus)} label={`${a.name} CPU`} /> : <span className="ag-na">—</span>}
                      <span className="ag-k">RAM</span>
                      {u ? <BarCell percent={percentOf(u.mem, agentMemLimit(sys.data))} text={formatBytes(u.mem)} label={`${a.name} RAM`} /> : <span className="ag-na">—</span>}
                      <span className="ag-k">背景程序</span>
                      <span className="ag-bg">{u ? u.background : "—"}</span>
                      <span className="ag-k">待辦</span>
                      {todoCount ? (
                        <a className="ag-todo-n" href={href({ page: "agents", todos: true })} aria-label={`${a.name} 的待辦 ${todoCount} 項`}>
                          {todoCount}
                        </a>
                      ) : (
                        <span className="ag-todo-n">{todoCount ?? "—"}</span>
                      )}
                      {left !== null && (
                        <>
                          <span className="ag-k">任務剩餘</span>
                          <span className={left <= TASK_LEFT_WARN_S ? "ag-left warn" : "ag-left"}>{formatDuration(left)}</span>
                        </>
                      )}
                    </div>
                  </article>
                );
              })}
            </div>
          </div>
        )}
      </div>
      <NewAgentDialog
        open={adding}
        envs={envs.data ?? []}
        onClose={() => setAdding(false)}
        onCreated={(name) => {
          setFlash(`已新增 ${name}`);
          overview.reload();
          go({ page: "agent", name });
        }}
      />
      <AutoStartDialog
        agent={starting}
        auto={auto.data}
        onClose={() => setStarting(null)}
        onStarted={(name) => {
          action.setNotice(`已開啟 ${name} 的 Auto`);
          refresh();
        }}
      />
      <Confirm
        message={stopAll ? "停止所有 Agent 的 Auto？" : null}
        facts={[
          ["之後", "不再分派新的任務"],
          ["再開啟", "可以逐一再開啟"],
        ]}
        title="全部停止"
        confirmLabel="全部停止"
        danger
        onCancel={() => setStopAll(false)}
        onConfirm={() => {
          setStopAll(false);
          void stop(null);
        }}
      />
    </div>
  );
}

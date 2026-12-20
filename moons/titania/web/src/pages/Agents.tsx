import { BUILTIN_TOOLS, DISABLED_TOOLS_HELP } from "../lib/builtinTools";
import { editorKind, FileEditor } from "../components/FileEditor";
import { AgentRepos } from "./AgentRepos";
import { AgentAvatar } from "../components/AgentAvatar";
import { AGENT_ICONS } from "../lib/agentColor";
import { formatUsd } from "../lib/board";
import { useEffect, useState, type FormEvent } from "react";
import { api, ApiError } from "../api/client";
import { type AgentDetail, type ChatList, type AgentFileKind, type AgentTodo, type AgentTodos, type AgentUsage, type AgentView, type AutoStatusView, type HookUsage, type EnvironmentView, type SystemView, type UsageView } from "../api/types";
import { BarCell, UsagePie } from "../components/Charts";
import { ClaudeLayers } from "../components/ClaudeLayers";
import { RenameDialog } from "../components/RenameDialog";
import { POLL, useOverview } from "../components/OverviewContext";
import { SettingsSide } from "./Settings";
import { activeCount, Btn, Cmd, CmdBar, CmdSep, Confirm, DetailTitle, Dialog, Dot, Dropdown, Field, Filters, InfoTip, InlineError, MessageBar, SectionNav, SelectField, Tip, Txt, When } from "../components/ui";
import { setFlash, useFlash } from "../lib/flash";
import { go, href } from "../lib/router";
import { checkName, checkSettingsJson, liveName, NAME_MAX, NAME_RULE, runSeconds } from "../lib/fields";
import { formatMs, formatNumber, query } from "../lib/format";
import { agentLabel, chatLabel, todoLabel } from "../lib/labels";
import { agentMemLimit, cpuShare, formatBytes, formatCpu, formatDuration, percentOf } from "../lib/usage";
import { useAction, useApi, useBusy } from "../lib/useApi";
import { clean } from "../lib/text";
import { addedCoordinates, COORDINATE_FACTS, COORDINATE_HELP, coordinateOptions, MAX_COORDINATES } from "../lib/coordinate";
import { addedPairs, checkSupervision, isCustomModel, MODEL_CUSTOM, modelOptions, parseModel, parsePermissionMode, PERMISSION_MODE_HELP, PERMISSION_MODE_OPTIONS, SUPERVISE_FACTS, superviseOptions, supervisorOptions, toggle, usedModels } from "../lib/supervise";

const CHIP: Record<string, string> = { run: "chip run", warn: "chip warn", ok: "chip ok" };
/** 這個 agent 未完成的 todo：進行中在前、待辦在後 (同狀態依 id) */
export function todosOf(data: AgentTodos | null | undefined, agent: string): AgentTodo[] {
  const rank = (s: string) => (s === "doing" ? 0 : 1);
  return (data?.todos ?? []).filter((t) => t.agent === agent).sort((a, b) => rank(a.status) - rank(b.status) || a.todo_id - b.todo_id);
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

export interface TodoFilter {
  agent: string;
  status: "all" | "doing" | "open";
  task: "all" | "with" | "without";
}
export const TODO_ALL: TodoFilter = { agent: "", status: "all", task: "all" };
const TODO_STATUS = [
  { value: "all" as const, label: "全部" },
  { value: "doing" as const, label: "進行中" },
  { value: "open" as const, label: "待辦" },
];
const TODO_TASK = [
  { value: "all" as const, label: "全部" },
  { value: "with" as const, label: "有任務" },
  { value: "without" as const, label: "沒有任務" },
];

/** 待辦的篩選：Agent (空字串為全部)、狀態、有沒有任務 */
export function filterTodos(data: AgentTodos | null | undefined, f: TodoFilter): AgentTodos | null {
  if (!data) return null;
  return {
    ...data,
    todos: data.todos.filter((t) => (f.agent === "" || t.agent === f.agent) && (f.status === "all" || t.status === f.status) && (f.task === "all" || (t.task_id !== null) === (f.task === "with"))),
  };
}

/** 待辦 (所有 Agent)：依 Agent 分組的清單 */
function TodosView({ data, loading }: { data: AgentTodos | null; loading: boolean }) {
  const [f, setF] = useState<TodoFilter>(TODO_ALL);
  const shown = filterTodos(data, f);
  const groups = todoGroups(shown);
  const all = shown?.todos ?? [];
  const c = todoCounts(all);
  const agentOptions = [{ value: "", label: "全部" }, ...[...new Set((data?.todos ?? []).map((t) => t.agent))].sort().map((a) => ({ value: a, label: clean(a) }))];
  return (
    <section className="dsec ag-todos" aria-label="所有待辦">
      <Filters active={activeCount([[f.agent, ""], [f.status, "all"], [f.task, "all"]])}>
        <Dropdown label="Agent" value={f.agent} options={agentOptions} onChange={(agent) => setF((x) => ({ ...x, agent }))} />
        <Dropdown label="狀態" value={f.status} options={TODO_STATUS} onChange={(status) => setF((x) => ({ ...x, status }))} />
        <Dropdown label="任務" value={f.task} options={TODO_TASK} onChange={(task) => setF((x) => ({ ...x, task }))} />
      </Filters>
      <p className="ag-todos-sum">
        共 {all.length} 項 · 進行中 {c.doing} · 待辦 {c.open}
        {c.other > 0 && ` · 其他 ${c.other}`}
        <Tip tone="info" text="Agent 以 MCP tool 寫入；完成的不列出" />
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
            <When className="ag-todo-at dim" ts={t.updated} />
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

function ProcSection({ agent, environment, sys }: { agent: AgentUsage; environment: string; sys: SystemView | null }) {
  const limit = agentMemLimit(sys, environment);
  return (
    <section id="ag-sec-procs" tabIndex={-1} className="dsec" aria-label="程序">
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

/** Agent 名稱的勾選清單 (監督的 Agent、Supervisor)；已勾選但不在選項內的也列出 */
function AgentChecks({ label, options, picked, onChange, empty }: { label: string; options: readonly string[]; picked: readonly string[]; onChange: (v: string[]) => void; empty: string }) {
  const all = [...options, ...picked.filter((n) => !options.includes(n))];
  return (
    <fieldset className="ag-checks" aria-label={label}>
      <legend className="ag-checks-l">{label}</legend>
      {all.length === 0 ? (
        <span className="dim">{empty}</span>
      ) : (
        all.map((n) => (
          <label key={n} className="check">
            <input type="checkbox" checked={picked.includes(n)} onChange={(e) => onChange(toggle(all, picked, n, e.target.checked))} />
            <Txt value={n} />
          </label>
        ))
      )}
    </fieldset>
  );
}

/** 自動壓縮：空字串為 Claude Code 的預設，0 關閉，其他為開始壓縮的 context 百分比 */
const COMPACT_OPTIONS = [
  { value: "", label: "預設" },
  { value: "0", label: "關閉" },
  ...[10, 20, 30, 40, 50, 60, 70, 80, 90].map((n) => ({ value: String(n), label: `${n}% 時` })),
];
/** 自動壓縮的 context 容量 (token)：空字串為模型的 context */
const COMPACT_TOKENS_OPTIONS = [
  { value: "", label: "模型的 context" },
  ...[100, 150, 200, 300, 500].map((k) => ({ value: String(k * 1000), label: `${k}k` })),
];
/** 1M context：空字串為預設 */
const CONTEXT_1M_OPTIONS = [
  { value: "", label: "預設" },
  { value: "false", label: "關閉 (200k)" },
];
/** 大檔 Read 的關卡 (bytes)：空字串為預設 (40000) */
const READ_GATE_OPTIONS = [
  { value: "", label: "預設 (40k)" },
  { value: "0", label: "關閉" },
  ...[10, 20, 40, 100].map((k) => ({ value: String(k * 1000), label: `${k}k bytes` })),
];
/** subagent 的模型：空字串為預設 */
const SUBAGENT_MODELS = ["haiku", "sonnet", "opus"];

/** 目前的值不在清單時補上 (settings.toml 手動設定的值) */
function withCurrent(options: { value: string; label: string }[], current: string) {
  return options.some((o) => o.value === current) ? options : [...options, { value: current, label: current }];
}
/** 同時執行的任務回合：1 到 8 */
const PARALLEL_OPTIONS = Array.from({ length: 8 }, (_, i) => ({ value: String(i + 1), label: `${i + 1} 個` }));

/** 頭像的圖示：名稱的第一個字或 AGENT_ICONS 之一 (radio group) */
function IconPicker({ name, value, onChange }: { name: string; value: string; onChange: (v: string) => void }) {
  return (
    <div className="ag-icons" role="radiogroup" aria-label="頭像的圖示">
      {["", ...AGENT_ICONS].map((i) => (
        <button key={i || "initial"} type="button" role="radio" aria-checked={value === i} aria-label={i === "" ? "名稱的第一個字" : i} title={i === "" ? "名稱的第一個字" : i} className={value === i ? "ag-icon on" : "ag-icon"} onClick={() => onChange(i)}>
          <AgentAvatar name={name} icon={i || null} />
        </button>
      ))}
    </div>
  );
}

/** Agent 設定表單的編輯中的值 */
export interface AgentDraft {
  environment: string;
  model: string;
  permission_mode: string;
  supervises: string[];
  supervisors: string[];
  coordinates: string[];
  /** 頭像的圖示；空字串為名稱的第一個字 */
  icon: string;
  /** 同時執行的任務回合上限 (字串：選單的值) */
  parallel: string;
  /** 自動壓縮 (字串：選單的值；空字串為預設) */
  compact: string;
  /** 關掉的內建 tool */
  disabled_tools: string[];
  /** 自動壓縮的 context 容量 (字串；空字串為模型的 context) */
  compact_tokens: string;
  /** "false" 關閉 1M context；空字串為預設 */
  context_1m: string;
  /** subagent 的模型；空字串為預設 */
  subagent_model: string;
  read_gate: string;
}

const str = (v: number | boolean | string | null | undefined) => (v == null ? "" : String(v));

/** 表單是否與伺服器的值不同 (沒有修改時停用「儲存 Agent 設定」) */
export function agentDirty(detail: AgentDetail, x: AgentDraft): boolean {
  const set = (v: readonly string[]) => [...v].sort().join(",");
  return (
    x.environment !== detail.environment ||
    x.model.trim() !== (detail.model ?? "") ||
    parsePermissionMode(x.permission_mode) !== detail.permission_mode ||
    set(x.supervises) !== set(detail.supervises) ||
    set(x.supervisors) !== set(detail.supervisors) ||
    set(x.coordinates) !== set(detail.coordinates) ||
    x.icon !== (detail.icon ?? "") ||
    x.parallel !== String(detail.parallel ?? 1) ||
    x.compact !== str(detail.compact) ||
    x.compact_tokens !== str(detail.compact_tokens) ||
    x.context_1m !== str(detail.context_1m) ||
    x.subagent_model !== str(detail.subagent_model) ||
    x.read_gate !== str(detail.read_gate) ||
    set(x.disabled_tools) !== set(detail.disabled_tools ?? [])
  );
}

/** Agent 的設定：環境、模型、監督、指揮；由表單底部的「儲存 Agent 設定」送出。
 * 新增監督關係時先確認 */
function AgentSettings({ detail, envs, agents, onSaved }: { detail: AgentDetail; envs: EnvironmentView[]; agents: readonly AgentView[]; onSaved: () => void }) {
  const act = useAction();
  const [env, setEnv] = useState(detail.environment);
  const [model, setModel] = useState(detail.model ?? "");
  const [customModel, setCustomModel] = useState(() => isCustomModel(detail.model));
  const [mode, setMode] = useState<string>(detail.permission_mode ?? "");
  const [supervises, setSupervises] = useState<string[]>(detail.supervises);
  const [supervisors, setSupervisors] = useState<string[]>(detail.supervisors);
  const [coordinates, setCoordinates] = useState<string[]>(detail.coordinates);
  const [icon, setIcon] = useState(detail.icon ?? "");
  const [parallel, setParallel] = useState(String(detail.parallel ?? 1));
  const [compact, setCompact] = useState(detail.compact == null ? "" : String(detail.compact));
  const [compactTokens, setCompactTokens] = useState(str(detail.compact_tokens));
  const [context1m, setContext1m] = useState(str(detail.context_1m));
  const [subagentModel, setSubagentModel] = useState(str(detail.subagent_model));
  const [readGate, setReadGate] = useState(str(detail.read_gate));
  const [disabledTools, setDisabledTools] = useState<string[]>(detail.disabled_tools ?? []);
  const [errors, setErrors] = useState<Record<string, string | null>>({});
  const [confirm, setConfirm] = useState<{ pairs: string[]; directs: string[]; body: unknown } | null>(null);
  // 儲存後重新讀取：以伺服器的值為準
  const sig = JSON.stringify([detail.environment, detail.model, detail.permission_mode, detail.supervises, detail.supervisors, detail.coordinates, detail.icon, detail.parallel, detail.compact, detail.compact_tokens, detail.context_1m, detail.subagent_model, detail.read_gate, detail.disabled_tools]);
  useEffect(() => {
    setEnv(detail.environment);
    setModel(detail.model ?? "");
    setCustomModel(isCustomModel(detail.model));
    setMode(detail.permission_mode ?? "");
    setSupervises(detail.supervises);
    setSupervisors(detail.supervisors);
    setCoordinates(detail.coordinates);
    setIcon(detail.icon ?? "");
    setParallel(String(detail.parallel ?? 1));
    setCompact(detail.compact == null ? "" : String(detail.compact));
    setCompactTokens(str(detail.compact_tokens));
    setContext1m(str(detail.context_1m));
    setSubagentModel(str(detail.subagent_model));
    setReadGate(str(detail.read_gate));
    setDisabledTools(detail.disabled_tools ?? []);
  }, [sig]);
  const dirty = agentDirty(detail, { environment: env, model, permission_mode: mode, supervises, supervisors, coordinates, icon, parallel, compact, compact_tokens: compactTokens, context_1m: context1m, subagent_model: subagentModel, read_gate: readGate, disabled_tools: disabledTools });
  const envOptions = envs.some((e) => e.name === env) ? envs.map((e) => ({ value: e.name, label: e.name })) : [...envs.map((e) => ({ value: e.name, label: e.name })), { value: env, label: env }];
  const send = async (body: unknown) => {
    const ok = await act.run(() => api("/api/agents/save", { method: "POST", body }), "已儲存 Agent 設定");
    if (ok) onSaved();
  };
  const save = async (e: FormEvent) => {
    e.preventDefault();
    const m = parseModel(model);
    const local = {
      model: "error" in m ? m.error : null,
      supervise: checkSupervision(supervises, supervisors),
      coordinate: coordinates.length > MAX_COORDINATES ? `最多 ${MAX_COORDINATES} 個 Agent` : null,
    };
    setErrors(local);
    if (Object.values(local).some(Boolean) || "error" in m) return;
    const body = { name: detail.name, environment: env, model: m.model, permission_mode: parsePermissionMode(mode), supervises, supervisors, coordinates, icon: icon || null, parallel: Number(parallel), compact: compact === "" ? null : Number(compact), compact_tokens: compactTokens === "" ? null : Number(compactTokens), context_1m: context1m === "" ? null : context1m === "true", subagent_model: subagentModel || null, read_gate: readGate === "" ? null : Number(readGate), disabled_tools: BUILTIN_TOOLS.filter((t) => disabledTools.includes(t)) };
    const pairs = addedPairs(detail.name, detail, { supervises, supervisors });
    const directs = addedCoordinates(detail.coordinates, coordinates);
    if (pairs.length > 0 || directs.length > 0) setConfirm({ pairs, directs, body });
    else await send(body);
  };
  return (
    <form className="ag-form" aria-label="Agent 設定" onSubmit={(e) => void save(e)} noValidate>
      <section id="ag-sec-settings" tabIndex={-1} className="dsec" aria-label="設定">
        <h2 className="ag-h">設定</h2>
        <div className="ag-nums3">
          <SelectField name="environment" label="環境" value={env} options={envOptions} onChange={setEnv} />
          <SelectField
            name="model_choice"
            label="模型"
            value={customModel ? MODEL_CUSTOM : model.trim()}
            options={modelOptions(usedModels(detail.usage.tokens).map(clean))}
            onChange={(v) => {
              setCustomModel(v === MODEL_CUSTOM);
              // 選「其他」時保留原本的值，方便從別名改成完整的 model ID
              if (v !== MODEL_CUSTOM) setModel(v);
            }}
          />
          {customModel && (
            <Field label="Model ID" error={errors.model}>
              <input name="model" className="mono" value={model} placeholder="claude-opus-5-5" onChange={(e) => setModel(e.target.value)} spellCheck={false} autoCapitalize="none" />
            </Field>
          )}
          <div className="ag-mode">
            <SelectField name="parallel" label="同時執行的任務" value={parallel} options={PARALLEL_OPTIONS} onChange={setParallel} />
            <InfoTip id="ag-par-help" text="同一時間最多幾個任務回合 (開始任務、GitLab 批次分派)。批次分派超過的會排隊，前面的結束後依序開始；互動的對話不算" label="同時執行的任務的說明" />
          </div>
          <div className="ag-mode">
            <SelectField name="compact" label="自動壓縮" value={compact} options={COMPACT_OPTIONS} onChange={setCompact} />
            <InfoTip id="ag-compact-help" text="context 用到多少時自動壓縮對話 (Claude Code 的 CLAUDE_AUTOCOMPACT_PCT_OVERRIDE；只能比預設早)。關閉時只能手動 /compact" label="自動壓縮的說明" />
          </div>
          <div className="ag-mode">
            <SelectField name="compact_tokens" label="壓縮的 context 容量" value={compactTokens} options={withCurrent(COMPACT_TOKENS_OPTIONS, compactTokens)} onChange={setCompactTokens} />
            <InfoTip id="ag-ctok-help" text="以 token 數計算自動壓縮的門檻 (Claude Code 的 CLAUDE_CODE_AUTO_COMPACT_WINDOW)：設 150k 時，context 接近 150k 就壓縮，不必等到 1M 的百分比。context 越大，每一輪重讀的 cache 越多" label="壓縮的 context 容量的說明" />
          </div>
          <div className="ag-mode">
            <SelectField name="context_1m" label="1M context" value={context1m} options={withCurrent(CONTEXT_1M_OPTIONS, context1m)} onChange={setContext1m} />
            <InfoTip id="ag-1m-help" text="關閉時模型的 context 為 200k (Claude Code 的 CLAUDE_CODE_DISABLE_1M_CONTEXT)" label="1M context 的說明" />
          </div>
          <div className="ag-mode">
            <SelectField name="subagent_model" label="Subagent 模型" value={subagentModel} options={withCurrent([{ value: "", label: "預設" }, ...SUBAGENT_MODELS.map((m) => ({ value: m, label: m }))], subagentModel)} onChange={setSubagentModel} />
            <InfoTip id="ag-sub-help" text="Agent 自己開的 subagent (Task/Agent tool) 用的模型 (Claude Code 的 CLAUDE_CODE_SUBAGENT_MODEL)。分析專案、讀大量程式的 subagent 用 sonnet 或 haiku 可省大半用量" label="Subagent 模型的說明" />
          </div>
          <div className="ag-mode">
            <SelectField name="read_gate" label="大檔分段讀" value={readGate} options={withCurrent(READ_GATE_OPTIONS, readGate)} onChange={setReadGate} />
            <InfoTip id="ag-rg-help" text="Read 不帶 limit 讀超過這個大小的檔案時擋下，請 Agent 先 grep 再以 offset/limit 讀需要的部分 (帶 limit 仍可讀整份)。整份讀大檔會塞滿 context，之後每一輪都要重讀" label="大檔分段讀的說明" />
          </div>
          <div className="ag-mode">
            <SelectField name="permission_mode" label="Permission mode" value={mode} options={PERMISSION_MODE_OPTIONS} onChange={setMode} />
            <InfoTip id="ag-mode-help" text={PERMISSION_MODE_HELP} label="Permission mode 的說明" />
            {mode === "plan" && <Tip text="plan 只能提出計畫、不能改檔：開始任務前請改成其他模式" />}
          </div>
        </div>
      </section>
      <section className="dsec" aria-label="頭像">
        <h2 className="ag-h">頭像</h2>
        <IconPicker name={detail.name} value={icon} onChange={setIcon} />
      </section>
      <section className="dsec" aria-label="監督">
        <h2 className="ag-h">
          監督 <InfoTip id="ag-sup-help" text={SUPERVISE_HELP} label="監督的說明" />
        </h2>
        <div className="ag-nums3">
          <AgentChecks label="監督的 Agent" options={superviseOptions(agents, detail.name)} picked={supervises} onChange={setSupervises} empty="沒有可監督的 Agent" />
          <AgentChecks label="Supervisor" options={supervisorOptions(agents, detail.name)} picked={supervisors} onChange={setSupervisors} empty="沒有可擔任 Supervisor 的 Agent" />
        </div>
        {errors.supervise && (
          <span className="field-e" role="alert">
            <Txt value={errors.supervise} />
          </span>
        )}
      </section>
      <section className="dsec" aria-label="指揮">
        <h2 className="ag-h">
          指揮 <InfoTip id="ag-co-help" text={COORDINATE_HELP} label="指揮的說明" />
        </h2>
        <div className="ag-nums3">
          <AgentChecks label="可指揮的 Agent" options={coordinateOptions(agents, detail.name)} picked={coordinates} onChange={setCoordinates} empty="沒有其他 Agent" />
        </div>
        {errors.coordinate && (
          <span className="field-e" role="alert">
            <Txt value={errors.coordinate} />
          </span>
        )}
      </section>
      <section className="dsec" aria-label="內建 tool">
        <h2 className="ag-h">
          關掉的內建 tool <InfoTip id="ag-tools-help" text={DISABLED_TOOLS_HELP} label="關掉的內建 tool 的說明" />
        </h2>
        <AgentChecks label="關掉的內建 tool" options={BUILTIN_TOOLS} picked={disabledTools} onChange={setDisabledTools} empty="" />
      </section>
      {/* 有未儲存的變更時固定在畫面底部 (設定、監督、指揮都由這裡儲存) */}
      <div className={dirty ? "ag-actions ag-save dirty" : "ag-actions ag-save"}>
        {dirty && <span className="c-warn ag-dirty">有未儲存的變更</span>}
        <span className="sp" />
        <Btn type="submit" primary busy={act.busy} disabled={!dirty}>
          儲存 Agent 設定
        </Btn>
      </div>
      <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <Confirm
        message={confirm ? [confirm.pairs.length > 0 ? `新增監督關係：${confirm.pairs.join("、")}` : "", confirm.directs.length > 0 ? `新增可指揮的 Agent：${confirm.directs.join("、")}` : ""].filter(Boolean).join("；") : null}
        facts={confirm && confirm.pairs.length === 0 ? COORDINATE_FACTS : confirm && confirm.directs.length > 0 ? [...SUPERVISE_FACTS, ...COORDINATE_FACTS] : SUPERVISE_FACTS}
        title={confirm && confirm.pairs.length === 0 ? "新增指揮" : "新增監督"}
        confirmLabel="儲存"
        onCancel={() => setConfirm(null)}
        onConfirm={() => {
          const body = confirm?.body;
          setConfirm(null);
          if (body) void send(body);
        }}
      />
    </form>
  );
}

const FILE_TEXT: Record<AgentFileKind, { title: string; note: string; button: string }> = {
  memory: { title: "CLAUDE.md", note: "Agent 的 workspace 內的 CLAUDE.md；Agent 自己也可能修改這個檔案。", button: "儲存 CLAUDE.md" },
  settings: { title: "Tool 權限", note: "settings.json：只接受 permissions 的 allow、ask、deny。任務回合 (headless) 執行時「ask」改為在對話中詢問你。", button: "儲存 Tool 權限" },
};

/** Agent 的 CLAUDE.md 或 Tool 權限 (整個檔案) */
function AgentFile({ name, file, text, base, onSaved }: { name: string; file: AgentFileKind; text: string; base: string; onSaved: () => void }) {
  const [draft, setDraft] = useState(text);
  useEffect(() => setDraft(text), [text]);
  const [err, setErr] = useState<string | null>(null);
  const act = useAction();
  const t = FILE_TEXT[file];
  return (
    <section className="dsec ag-file" aria-label={t.title}>
      <h2 className="ag-h">
        {t.title} <InfoTip id={`ag-file-help-${file}`} text={t.note} label={`${t.title} 的說明`} />
      </h2>
      <ClaudeLayers file={file} scope="agent" agent={name} />
      <div className="field">
        <FileEditor kind={editorKind(file)} name={file} label={t.title} rows={file === "memory" ? 12 : 8} value={draft} onChange={setDraft} />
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
            if (local === null) void act.run(() => api("/api/agents/file", { method: "POST", body: { name, file, text: draft, base } }), `已儲存 ${t.title}`).then((ok) => ok && onSaved());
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
const n = formatNumber;

/** 近 7 天的用量：tool (含失敗)、skill、各 model 的 token；hook 沒有回報時警示 */
function HookUsageSection({ usage }: { usage: HookUsage }) {
  const empty = usage.tools.length === 0 && usage.skills.length === 0 && usage.tokens.length === 0;
  return (
    <section id="ag-sec-usage" tabIndex={-1} className="dsec" aria-label="用量">
      <h2 className="ag-h">
        用量 <span className="ag-h-n">近 7 天{usage.last_ms !== null && ` · 最後回報 ${formatMs(usage.last_ms)}`}</span>
      </h2>
      {usage.hook_warning && (
        <p className="ag-warn" role="alert">
          近 24 小時的任務執行沒有任何用量回報：hook 可能沒有作用 (例如組織設定停用了 hook)。
        </p>
      )}
      {empty && !usage.hook_warning && <div className="empty">沒有回報</div>}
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
              <th className="num">金額</th>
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
                <td className="num">{formatUsd(t.cost_micro_usd) ?? "—"}</td>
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

/** Agent 的詳細頁 (#/agents/<名稱>)：設定、CLAUDE.md、Tool 權限、用量、待辦、資源與程序 */
export function AgentPage({ name }: { name: string }) {
  const detail = useApi<AgentDetail>(`/api/agents/detail${query({ name })}`);
  const list = useApi<AgentView[]>("/api/agents", POLL);
  const usage = useApi<UsageView>("/api/agents/usage", POLL);
  const sys = useApi<SystemView>("/api/system", POLL);
  const todos = useApi<AgentTodos>("/api/agents/todos", POLL);
  const envs = useApi<EnvironmentView[]>("/api/environments");
  const overview = useOverview();
  const act = useAction();
  useFlash(act.setNotice);
  const [asking, setAsking] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const chats = useApi<ChatList>(`/api/chats${query({ status: "open" })}`, POLL);
  const myChats = (chats.data?.chats ?? []).filter((c) => c.agent === name);
  const d = detail.data;
  const view = list.data?.find((a) => a.name === name);
  const agentUsage = usage.data?.agents.find((a) => a.name === name);
  const myTodos = todosOf(todos.data, name);
  const refreshing = detail.refreshing || list.refreshing || usage.refreshing;
  const refresh = () => {
    detail.reload();
    list.reload();
    usage.reload();
    sys.reload();
    todos.reload();
    chats.reload();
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
  return (
    <div className="page">
      <DetailTitle icon="bot" parent="設定" parentHref={href({ page: "settings", section: "general" })} more={[{ label: "Agent", href: href({ page: "agents" }) }]} title={<Txt value={name} />} />
      <CmdBar>
        <Cmd icon="chat" label="新對話" onClick={() => go({ page: "newChat", agent: name })} disabled={!view?.configured} />
        <Cmd icon="edit" label="改名" onClick={() => setRenaming(true)} disabled={!d || act.busy} />
        <Cmd icon="x" label="刪除 Agent" danger onClick={() => setAsking(true)} disabled={!d || act.busy} />
        <CmdSep />
        <Cmd icon="refresh" label="重新整理" onClick={refresh} busy={refreshing} />
      </CmdBar>
      <MessageBar error={act.error ?? detail.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <div className="detail">
        {d && <SectionNav label="區段" items={AGENT_SECTIONS.filter((x) => x.id !== "ag-sec-procs" || agentUsage !== undefined)} />}
        {d && (
          <p className="ag-meta">
            {view && (
              <>
                <Dot tone={agentLabel(view.state).tone}>{agentLabel(view.state).text}</Dot>
                {view.sessions > 0 && <span className="tag">session {view.sessions}</span>}
              </>
            )}
            <span>
              環境{" "}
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
              agents={list.data ?? []}
              onSaved={() => {
                detail.reload();
                list.reload();
                overview.reload();
              }}
            />
            <div id="ag-sec-files" tabIndex={-1} className="ag-files">
              <AgentFile name={name} file="memory" text={d.memory} base={d.memory_sha256} onSaved={detail.reload} />
              <AgentFile name={name} file="settings" text={d.settings} base={d.settings_sha256} onSaved={detail.reload} />
            </div>
            <HookUsageSection usage={d.usage} />
          </>
        )}
        <section id="ag-sec-chats" tabIndex={-1} className="dsec" aria-label="對話">
          <h2 className="ag-h">
            對話 <span className="ag-h-n">{chats.data ? myChats.length : "—"}</span>
          </h2>
          {chats.data && myChats.length === 0 && <div className="empty ag-todo-empty">沒有未結束的對話</div>}
          {!chats.data && chats.loading && <span className="skel skel-line" aria-hidden="true" />}
          {chats.error && <InlineError error={chats.error} />}
          {myChats.length > 0 && (
            <ul className="ag-chats">
              {myChats.map((c) => (
                <li key={c.id}>
                  <a href={href({ page: "chats", id: c.id })}>
                    <Txt value={c.title} />
                  </a>
                  <Dot tone={chatLabel(c.state).tone}>{chatLabel(c.state).text}</Dot>
                  <When className="dim" ts={c.updated_ms} />
                </li>
              ))}
            </ul>
          )}
        </section>
        <section id="ag-sec-todos" tabIndex={-1} className="dsec" aria-label="待辦">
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
        <AgentRepos agent={name} />
        {agentUsage && <ProcSection agent={agentUsage} environment={d?.environment ?? view?.environment ?? "default"} sys={sys.data} />}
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
          ["無法刪除", "有 session、持有或被指定任務時"],
        ]}
        title="刪除 Agent"
        confirmLabel="刪除"
        typeName={name}
        danger
        onCancel={() => setAsking(false)}
        onConfirm={() => {
          setAsking(false);
          remove();
        }}
      />
    </div>
  );
}

/** Agent 頁的區段 (頁首的區段導覽) */
const AGENT_SECTIONS = [
  { id: "ag-sec-settings", label: "設定" },
  { id: "ag-sec-files", label: "CLAUDE.md 與 Tool 權限" },
  { id: "ag-sec-usage", label: "用量" },
  { id: "ag-sec-chats", label: "對話" },
  { id: "ag-sec-todos", label: "待辦" },
  { id: "ag-sec-repos", label: "Repository" },
  { id: "ag-sec-procs", label: "程序" },
] as const;

/** 新增 Agent：名稱與環境 (其他設定在面板) */
/** Agent 改名的說明 */
const AGENT_RENAME_FACTS = [
  ["跟著改", "workspace 的資料夾 (含 CLAUDE.md、repo)、Tool 權限、todo、指定給它的任務"],
  ["維持舊名", "已結束的任務、執行紀錄、稽核與 Claude 的對話紀錄 (--resume)"],
  ["無法改名", "有 session、持有任務或有待核准時"],
] as const;

/** 新增時的預設值 (說明 icon) */
const NEW_AGENT_HELP = "預設模型、沿用 settings.json 的 permission mode；建立後在 Agent 的頁面修改。";
/** 監督的規則 (說明 icon) */
const SUPERVISE_HELP = "supervisor 只能觀察與給建議。只有兩層：監督別人的 Agent 不能被監督；選項只列出設定中、符合兩層的 Agent。";

/** 新增 Agent 或 Supervisor：名稱、環境；Supervisor 另勾選監督的 Agent (至少一個，建立前確認)。其他設定在 Agent 頁 */
function NewAgentDialog({ open, supervisor, envs, agents, onClose, onCreated }: { open: boolean; supervisor: boolean; envs: EnvironmentView[]; agents: readonly AgentView[]; onClose: () => void; onCreated: (name: string) => void }) {
  const [name, setName] = useState("");
  const [env, setEnv] = useState("default");
  const [picked, setPicked] = useState<string[]>([]);
  const [confirming, setConfirming] = useState(false);
  const [errors, setErrors] = useState<{ name?: string | null; supervise?: string | null; form?: string | null }>({});
  const choices = superviseOptions(agents, name);
  const { busy, run } = useBusy();
  const options = envs.length > 0 ? envs.map((e) => ({ value: e.name, label: e.name })) : [{ value: "default", label: "default" }];
  useEffect(() => {
    if (open && envs.length > 0 && !envs.some((e) => e.name === env)) setEnv(envs[0]!.name);
  }, [open, envs, env]);
  const close = () => {
    setName("");
    setPicked([]);
    setConfirming(false);
    setErrors({});
    onClose();
  };
  const create = async () => {
    setConfirming(false);
    const supervises = supervisor ? picked.filter((n) => n !== name) : [];
    await run(async () => {
      try {
        await api("/api/agents/save", { method: "POST", body: { name, environment: env, model: null, permission_mode: null, supervises, supervisors: [], coordinates: [] } });
        onCreated(name);
        close();
      } catch (err) {
        const msg = err instanceof ApiError ? err.message : "請求失敗";
        setErrors(err instanceof ApiError && err.field === "name" ? { name: msg } : { form: msg });
      }
    });
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const supervises = picked.filter((n) => n !== name);
    const local = {
      // 已有同名的 Agent：儲存會覆蓋它的設定 (含模型與監督關係)，改到它的 Agent 頁修改
      name: checkName(name) ?? (agents.some((a) => a.configured && a.name === name) ? "已有同名的 Agent，請到它的頁面修改" : null),
      supervise: !supervisor ? null : supervises.length === 0 ? "至少勾選一個 Agent" : checkSupervision(supervises, []),
    };
    setErrors(local);
    if (local.name || local.supervise) return;
    if (supervisor) setConfirming(true);
    else void create();
  };
  const title = supervisor ? "新增 Supervisor" : "新增 Agent";
  return (
    <Dialog open={open} title={title} onClose={close}>
      <form onSubmit={submit} noValidate>
        <div className="dialog-b">
        <Field label="名稱" error={errors.name ?? liveName(name)} help={NAME_RULE} htmlFor="ag-new-name">
          <input id="ag-new-name" name="name" className="mono" value={name} maxLength={NAME_MAX} onChange={(e) => setName(e.target.value)} spellCheck={false} autoCapitalize="none" autoFocus />
        </Field>
        <SelectField name="environment" label="環境" value={env} options={options} onChange={setEnv} />
        {supervisor && (
          <>
            <AgentChecks label="監督的 Agent" options={choices} picked={picked.filter((n) => choices.includes(n))} onChange={setPicked} empty="沒有可監督的 Agent" />
            {errors.supervise && (
              <span className="field-e" role="alert">
                <Txt value={errors.supervise} />
              </span>
            )}
          </>
        )}
        <InlineError error={errors.form ?? null} />
        </div>
        <div className="dialog-f">
          <InfoTip id="ag-new-help" text={supervisor ? `${NEW_AGENT_HELP} ${SUPERVISE_HELP}` : NEW_AGENT_HELP} label="預設值的說明" />
          <Btn type="submit" primary busy={busy} disabled={supervisor && choices.length === 0}>
            新增
          </Btn>
          <Btn onClick={close}>取消</Btn>
        </div>
      </form>
      <Confirm
        message={confirming ? `新增監督關係：${picked.filter((n) => n !== name).map((n) => `${name} → ${n}`).join("、")}` : null}
        facts={SUPERVISE_FACTS}
        title={title}
        confirmLabel="新增"
        onCancel={() => setConfirming(false)}
        onConfirm={() => void create()}
      />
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
  const [adding, setAdding] = useState<"agent" | "supervisor" | null>(null);
  const usageOf = (name: string) => usage.data?.agents.find((a) => a.name === name);
  const runsOf = (name: string) => auto.data?.agents.find((a) => a.name === name);
  const refresh = () => {
    reload();
    usage.reload();
    sys.reload();
    auto.reload();
    todos.reload();
    envs.reload();
    overview.reload();
  };
  /** 一個 Agent 的卡片 */
  const card = (a: AgentView) => {
                const l = agentLabel(a.state);
                const u = usageOf(a.name);
                const runs = runsOf(a.name);
                const started = (runs?.running ?? []).map((r) => r.started_ms);
                const ran = started.length > 0 ? runSeconds(Math.min(...started), null) : null;
                const todoCount = todos.data ? todosOf(todos.data, a.name).length : null;
                return (
                  <article key={a.name} className={["acard", a.state === "off" ? "idle" : ""].filter(Boolean).join(" ")}>
                    {a.configured && <a className="ag-open" href={href({ page: "agent", name: a.name })} aria-label={`${a.name} 的詳細`} />}
                    <div className="ah">
                      <Dot tone={l.tone} />
                      <h2 title={clean(a.name)}>
                        <Txt value={a.name} />
                      </h2>
                      {a.supervises.length > 0 && (
                        <span className="tag" title={`監督：${a.supervises.map(clean).join("、")}`}>
                          Supervisor
                        </span>
                      )}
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
                      <p className="ag-removed">
                        <span className="dim">已從設定移除</span>
                        <Tip tone="info" text="結束它的 session，並在任務面板「釋放任務」後就不再列出" />
                      </p>
                    )}
                    <div className="ag-usage">
                      <span className="ag-k">環境</span>
                      <Txt className="ag-env" value={a.environment || "—"} />
                      <span className="ag-k">CPU</span>
                      {u ? <BarCell percent={cpuShare(u.cpu_x10, sys.data?.cpus)} text={formatCpu(u.cpu_x10, sys.data?.cpus)} label={`${a.name} CPU`} /> : <span className="ag-na">—</span>}
                      <span className="ag-k">RAM</span>
                      {u ? <BarCell percent={percentOf(u.mem, agentMemLimit(sys.data, a.environment))} text={formatBytes(u.mem)} label={`${a.name} RAM`} /> : <span className="ag-na">—</span>}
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
                      {ran !== null && (
                        <>
                          <span className="ag-k">任務執行</span>
                          <span className="ag-left">{formatDuration(ran)}</span>
                        </>
                      )}
                    </div>
                  </article>
                );
  };
  const removed = (data ?? []).filter((a) => !a.configured);

  return (
    <div className="no-blade">
      <div className="page">
        <DetailTitle icon="bot" parent="設定" parentHref={href({ page: "settings", section: "general" })} title="Agent" />
        <SettingsSide current="agents">
        <CmdBar>
          <Cmd icon="add" label="新增 Agent" onClick={() => setAdding("agent")} />
          <Cmd icon="org" label="新增 Supervisor" onClick={() => setAdding("supervisor")} />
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
              {data?.filter((a) => a.configured).map(card)}
            </div>
            {/* 已從設定移除、仍有 session 或任務的 Agent：收在下方 */}
            {removed.length > 0 && (
              <details className="ag-removed-sec">
                <summary>
                  已移除 (有殘留的 session 或任務) {removed.length}
                  <Tip tone="info" text="結束它的 session，並在任務面板「釋放任務」後就不再列出" />
                </summary>
                <div className="cards">{removed.map(card)}</div>
              </details>
            )}
          </div>
        )}
        </SettingsSide>
      </div>
      <NewAgentDialog
        open={adding !== null}
        supervisor={adding === "supervisor"}
        envs={envs.data ?? []}
        agents={data ?? []}
        onClose={() => setAdding(null)}
        onCreated={(name) => {
          setFlash(`已新增 ${name}`);
          overview.reload();
          go({ page: "agent", name });
        }}
      />
    </div>
  );
}

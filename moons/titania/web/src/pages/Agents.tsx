import { BUILTIN_TOOLS, DISABLED_TOOLS_HELP } from "../lib/builtinTools";
import { editorKind, FileEditor } from "../components/FileEditor";
import { AgentRepos } from "./AgentRepos";
import { AgentAvatar } from "../components/AgentAvatar";
import { AGENT_ICONS } from "../lib/agentColor";
import { formatUsd } from "../lib/board";
import { useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { api, ApiError } from "../api/client";
import { type AgentDetail, type Conduct, type AgentFileSaved, type ChatList, type AgentFileKind, type AgentUsage, type AgentView, type AutoStatusView, type HookUsage, type EnvironmentView, type SystemView, type UsageView } from "../api/types";
import { BarCell, UsagePie } from "../components/Charts";
import { ClaudeLayers } from "../components/ClaudeLayers";
import { ClashConfirm, StaleNote, type Clash } from "../components/Conflict";
import { RenameDialog } from "../components/RenameDialog";
import { POLL, useOverview } from "../components/OverviewContext";
import { SettingsSide } from "./Settings";
import { Btn, Cmd, CmdBar, CmdSep, Confirm, DetailTitle, Dialog, Dot, Field, InfoTip, InlineError, MessageBar, SelectField, SubNav, Switch, Tip, Txt, When } from "../components/ui";
import { Icon, type IconName } from "../components/Icon";
import { IntField } from "../components/IntField";
import { Select } from "../components/Select";
import { errorText } from "../lib/coreText";
import { setFlash, useFlash } from "../lib/flash";
import { AGENT_SECTIONS, go, href, type AgentSection } from "../lib/router";
import { checkName, checkSettingsJson, liveName, NAME_MAX, NAME_RULE, runSeconds } from "../lib/fields";
import { formatMs, formatNumber, query } from "../lib/format";
import { agentLabel, chatLabel } from "../lib/labels";
import { agentMemLimit, cpuShare, formatBytes, formatCpu, formatDuration, percentOf } from "../lib/usage";
import { agentBody, agentFieldLabel, agentFieldText, agentForm, formModes, handoffLoosening, joinList, mergeAgent, modesForm, PENDING_DEFAULTS, pendingLoosening, QUOTA_RESUME_LABEL, quotaResumeLoosens, splitNames, type AgentForm } from "../lib/agentForm";
import { useServerDraft } from "../lib/serverDraft";
import { discardUnsaved, useUnsaved } from "../lib/unsaved";
import { usePageDetail } from "../lib/pageTitle";
import { useAction, useApi, useBusy, useLeft } from "../lib/useApi";
import { nfc } from "../lib/validate";
import { moveWidens } from "../lib/environments";
import { clean } from "../lib/text";
import { COORDINATE_HELP, coordinateOptions, MAX_COORDINATES } from "../lib/coordinate";
import { ALL_AGENTS, APPROVABLE, APPROVE_GROUPS, APPROVE_MODEL_LABEL, approveRisks, CONDUCT_RANGE, conductError, depthHint, EFFORTS, instantApproval, loosening, LOOSEN_FACTS, MAX_DEPTH, MODE_LABEL, modeState, toggleGroup, TREE_MEMORY_HINT, type CoordScope, type ModeState } from "../lib/modes";
import { isCustomModel, MODEL_CUSTOM, modelOptions, parseModel, PERMISSION_MODE_HELP, PERMISSION_MODE_OPTIONS, toggle, usedModels } from "../lib/agentModel";

const CHIP: Record<string, string> = { run: "chip run", warn: "chip warn", ok: "chip ok" };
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

/** 名稱的勾選清單 (可指揮的 Agent、關掉的內建 tool)；已勾選但不在選項內的也列出 */
function AgentChecks({ label, options, picked, onChange, empty }: { label: string; options: readonly string[]; picked: readonly string[]; onChange: (v: string[]) => void; empty: string }) {
  const all = [...options, ...picked.filter((n) => !options.includes(n))];
  return (
    <fieldset className="ag-checks" aria-label={label}>
      <legend className="sr-only">{label}</legend>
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

/** 自動壓縮：空字串為開啟，0 關閉 */
const COMPACT_OPTIONS = [
  { value: "", label: "開啟" },
  { value: "0", label: "關閉" },
];
/** 自動壓縮的 context 容量 (token)：空字串為預設 (400k) */
const COMPACT_TOKENS_OPTIONS = [
  { value: "", label: "預設 (400k)" },
  ...[100, 150, 200, 300, 500].map((k) => ({ value: String(k * 1000), label: `${k}k` })),
  { value: "1000000", label: "1M" },
];
/** 1M context：空字串為預設 */
const CONTEXT_1M_OPTIONS = [
  { value: "", label: "預設" },
  { value: "false", label: "關閉 (200k)" },
];
/** 大檔 Read 的關卡 (bytes)：空字串為預設 (40000) */
const pendingOptions = (def: number, values: readonly number[]) => [{ value: "", label: `預設 (${def} 筆)` }, ...values.map((n) => ({ value: String(n), label: `${n} 筆` }))];
const PENDING_APPROVALS_OPTIONS = pendingOptions(PENDING_DEFAULTS.pending_approvals, [5, 10, 30, 50, 100]);
const PENDING_PER_ACTION_OPTIONS = pendingOptions(PENDING_DEFAULTS.pending_per_action, [1, 5, 10, 20]);
/** 能不能以 notify_user 發瀏覽器通知：空字串為預設 (可以) */
const NOTIFY_OPTIONS = [
  { value: "", label: "預設 (可以)" },
  { value: "false", label: "關閉" },
];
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

/** 表單上的區塊 (其他區塊各自儲存) */
const FORM_SECTIONS: readonly AgentSection[] = ["modes", "run", "context", "tools"];

/** 分段切換 (三選一、層數)：aria-pressed 的按鈕組 */
function Seg<V extends string | number>({ label, value, options, onChange, disabled }: { label: string; value: V; options: readonly { value: V; label: string }[]; onChange: (v: V) => void; disabled?: boolean }) {
  return (
    <div className="seg" role="group" aria-label={label}>
      {options.map((o) => (
        <button key={String(o.value)} type="button" className={o.value === value ? "on" : undefined} aria-pressed={o.value === value} disabled={disabled} onClick={() => onChange(o.value)}>
          {o.label}
        </button>
      ))}
    </div>
  );
}

const SCOPE_OPTIONS: readonly { value: CoordScope; label: string }[] = [
  { value: "none", label: "不行" },
  { value: "picked", label: "勾選的" },
  { value: "all", label: "全部" },
];
const DEPTH_OPTIONS = Array.from({ length: MAX_DEPTH }, (_, i) => ({ value: i + 1, label: String(i + 1) }));

/** 模式卡片的一列：名稱與內容 */
function ModeRow({ label, children }: { label: ReactNode; children: ReactNode }) {
  return (
    <div className="mode-row">
      <span className="mode-k">{label}</span>
      <div className="mode-v">{children}</div>
    </div>
  );
}

/** 一張模式卡片：標題、開關、一句說明、設定列、出現在哪裡 */
function ModeCard({ icon, title, on, onToggle, fixed, desc, where, children }: { icon: IconName; title: string; on: boolean; onToggle?: (v: boolean) => void; fixed?: boolean; desc: string; where: string; children?: ReactNode }) {
  return (
    <section className={on ? "mode-card on" : "mode-card"} aria-label={title}>
      <header className="mode-h">
        <span className="mode-ic">
          <Icon name={icon} />
        </span>
        <h3>{title}</h3>
        <span className="sp" />
        <Switch label={title} checked={on} disabled={fixed} onChange={(v) => onToggle?.(v)} />
      </header>
      <p className="mode-d">{desc}</p>
      {children && <div className={on ? "mode-rows" : "mode-rows off"}>{children}</div>}
      <p className="mode-where">{where}</p>
    </section>
  );
}

/** 「模式」區塊：對話 (固定開)、指揮、任務佇列 */
function ModeCards({ name, modes, onChange, agents, chats, errors }: { name: string; modes: ModeState; onChange: (m: ModeState) => void; agents: readonly AgentView[]; chats: number | null; errors: Record<string, string | null> }) {
  const set = (patch: Partial<ModeState>) => onChange({ ...modes, ...patch });
  const conduct = (patch: Partial<Conduct>) => set({ conduct: { ...modes.conduct, ...patch } });
  const int = (k: keyof typeof CONDUCT_RANGE, label: string) => (
    <span className="mode-int" data-field={k}>
      <IntField label={label} value={modes.conduct[k]} min={CONDUCT_RANGE[k][0]} max={CONDUCT_RANGE[k][1]} onChange={(v) => conduct({ [k]: v })} disabled={!modes.coordinate} live />
    </span>
  );
  const options = coordinateOptions(agents, name);
  const all = [...options, ...modes.picked.filter((n) => !options.includes(n))];
  return (
    <div className="mode-cards">
      <ModeCard icon="chat" title={MODE_LABEL.chat} on fixed desc="在 WebUI 直接對這個 Agent 下指令。每個 Agent 都有，不能關。" where="出現在：新增對話、全部對話、左側的對話清單">
        <ModeRow label="未封存的對話">{chats === null ? "—" : `${chats} 段`}</ModeRow>
      </ModeCard>
      <ModeCard icon="org" title={MODE_LABEL.coordinate} on={modes.coordinate} onToggle={(v) => set({ coordinate: v })} desc="它的對話可以把工作拆成 Thread，Thread 結束時自動叫醒它看結果。" where="出現在：對話頁右側的 Thread 面板">
        <ModeRow label="Thread 的 Agent">
          自己 <span className="dim">(一律可以)</span>
        </ModeRow>
        <ModeRow label="其他 Agent">
          <Seg label="其他 Agent" value={modes.scope} options={SCOPE_OPTIONS} onChange={(v) => set({ scope: v })} disabled={!modes.coordinate} />
        </ModeRow>
        {modes.scope === "picked" && (
          <ModeRow label="">
            <div className="mode-chips" role="group" aria-label="可指揮的 Agent">
              {all.length === 0 && <span className="dim">沒有其他 Agent</span>}
              {all.map((n) => (
                <label key={n} className={modes.picked.includes(n) ? "mode-chip on" : "mode-chip"}>
                  <input type="checkbox" checked={modes.picked.includes(n)} disabled={!modes.coordinate} onChange={(e) => set({ picked: toggle(all, modes.picked, n, e.target.checked) })} />
                  <AgentAvatar name={n} icon={agents.find((a) => a.name === n)?.icon ?? null} />
                  <Txt value={n} />
                </label>
              ))}
            </div>
            {errors.coordinate && (
              <span className="field-e" role="alert">
                <Txt value={errors.coordinate} />
              </span>
            )}
          </ModeRow>
        )}
        <ModeRow label="最多幾層">
          <Seg label="最多幾層" value={modes.depth} options={DEPTH_OPTIONS} onChange={(v) => set({ depth: v })} disabled={!modes.coordinate} />
          <span className="dim">{depthHint(modes.depth)}</span>
        </ModeRow>
        <ModeRow
          label={
            <>
              代你核准 <InfoTip id="ag-approves-help" text={APPROVES_HELP} label="代你核准的說明" />
            </>
          }
        >
          <div className="mode-chips" role="group" aria-label="代你核准">
            {APPROVE_GROUPS.map((g) => (
              <div key={g.value} className="mode-group" role="group" aria-label={g.label}>
                <label className="mode-g">
                  <GroupCheck label={`${g.label}：全選`} on={APPROVABLE.filter((a) => a.group === g.value && modes.approves.includes(a.value)).length} of={APPROVABLE.filter((a) => a.group === g.value).length} disabled={!modes.coordinate} onChange={(on) => set({ approves: toggleGroup(modes.approves, g.value, on) })} />
                  {g.label}
                </label>
                {APPROVABLE.filter((a) => a.group === g.value).map((a) => (
                  <label key={a.value} className={modes.approves.includes(a.value) ? "mode-chip on" : "mode-chip"}>
                    <input type="checkbox" checked={modes.approves.includes(a.value)} disabled={!modes.coordinate} onChange={(e) => set({ approves: toggle(APPROVABLE.map((x) => x.value), modes.approves, a.value, e.target.checked) })} />
                    {a.label}
                  </label>
                ))}
              </div>
            ))}
          </div>
        </ModeRow>
        <ModeRow
          label={
            <>
              代核准的條件 <InfoTip id="ag-conduct-help" text={CONDITION_HELP} label="代核准條件的說明" />
            </>
          }
        >
          <Select name="approve_model" label="可代核准的模型" value={modes.conduct.approve_model} options={Object.entries(APPROVE_MODEL_LABEL).map(([value, label]) => ({ value, label }))} onChange={(v) => conduct({ approve_model: v })} disabled={!modes.coordinate} />
          {int("approve_delay", "等幾秒生效")}
          {int("approve_per_turn", "每回合幾筆")}
          <label className={modes.conduct.approve_nested ? "mode-chip on" : "mode-chip"}>
            <input type="checkbox" checked={modes.conduct.approve_nested} disabled={!modes.coordinate} onChange={(e) => conduct({ approve_nested: e.target.checked })} />
            Thread 也能代核准
          </label>
        </ModeRow>
        <ModeRow
          label={
            <>
              Thread 數量 <InfoTip id="ag-limits-help" text={LIMITS_HELP} label="Thread 數量的說明" />
            </>
          }
        >
          {int("max_threads", "未封存")}
          {int("max_active", "同時進行")}
          {int("max_tree", "整棵樹同時進行")}
          {int("wakes_per_hour", "每小時喚醒")}
          {modes.conduct.max_tree > TREE_MEMORY_HINT && <span className="c-warn">同時進行的越多越吃記憶體，先確認環境的 RAM 上限</span>}
          {errors.conduct && (
            <span className="field-e" role="alert">
              <Txt value={errors.conduct} />
            </span>
          )}
        </ModeRow>
        <ModeRow
          label={
            <>
              Thread 互傳訊息 <InfoTip id="ag-peers-help" text={PEERS_HELP} label="Thread 互傳訊息的說明" />
            </>
          }
        >
          <Switch label="Thread 互傳訊息" checked={modes.conduct.peers} disabled={!modes.coordinate} onChange={(v) => conduct({ peers: v })} />
        </ModeRow>
      </ModeCard>
      <ModeCard icon="list" title={MODE_LABEL.tasks} on={modes.tasks} onToggle={(v) => set({ tasks: v })} desc="自動接單：GitLab 上 @bot、label、指定 reviewer 時自動建立任務，等你開始或由 Agent 接手；沒開也能被主對話派任務。" where="出現在：任務頁；開著才會輪詢 GitLab To-Do">
        <ModeRow
          label={
            <>
              同時執行 <InfoTip id="ag-par-help" text="同一時間最多幾個任務回合 (開始任務、GitLab 批次分派)。超過的會排隊，前面的結束後依序開始；互動的對話不算" label="同時執行的任務的說明" />
            </>
          }
        >
          <Select name="parallel" label="同時執行的任務" value={String(modes.parallel)} options={PARALLEL_OPTIONS} onChange={(v) => set({ parallel: Number(v) })} disabled={!modes.tasks} />
        </ModeRow>
        <ModeRow label="接未指派的">
          <a href={href({ page: "settings", section: "queue" })}>依「設定 → 任務佇列」的接手權限</a>
        </ModeRow>
      </ModeCard>
    </div>
  );
}

/** 整組的核取方塊：部分勾選時為 indeterminate */
function GroupCheck({ label, on, of, disabled, onChange }: { label: string; on: number; of: number; disabled: boolean; onChange: (on: boolean) => void }) {
  return (
    <input
      type="checkbox"
      aria-label={label}
      checked={on === of}
      disabled={disabled}
      ref={(el) => {
        if (el) el.indeterminate = on > 0 && on < of;
      }}
      onChange={() => onChange(on < of)}
    />
  );
}

const APPROVES_HELP = "主對話可以代你決定 Thread 的哪些請求，沒勾的由你決定。一個 push 有好幾個原因時，每個原因都要勾。內容被截斷或遮蔽、Thread 處理過不受信任的任務時一律由你決定。權限詢問每次只允許那一次；Bash 也能改到 Claude 設定。預設不含 Force push、套件、改 Claude 設定。Thread 常停下來問時，把「每小時喚醒」調高，主對話才來得及代答。";
const CONDITION_HELP = "生效前你可以在核准頁取消；0 秒立即生效，不能取消。「Thread 也能代核准」：中間層的 Thread 可以決定它自己開的 Thread，範圍取每一層都有勾的，條件取最嚴的。以最上層主對話的 Agent 的設定為準。";
const LIMITS_HELP = "未封存、同時進行、每小時喚醒：每段對話各自計算；整棵樹：主對話之下所有層合計。以最上層主對話的 Agent 的設定為準。調低不影響進行中的 Thread，只擋新的。";
const HANDOFF_HELP = "這個 Agent 可以把自己資料夾內的檔案複製給勾選的 Agent，對方唯讀，7 天後刪除，每次不再問你。含秘密或 Claude 設定的檔案不能交接，處理過不受信任任務的對話也不能。檔案內容可能帶提示注入，只勾需要的對象。下一個 session 生效。";
const PEERS_HELP = "同一棵樹的 Thread 可以直接傳訊息給彼此，不必經過主對話；閒置的會被叫醒。訊息會出現在收到的 Thread 的對話中。處理過不受信任任務的 Thread 不能傳也不能收。";

/** Agent 的設定：模式、執行、Context、Tool 四個區塊共用一張表單，由底部的「儲存 Agent 設定」送出 (換區塊不會丟掉修改)。
 * 開指揮、開任務佇列、擴大指揮範圍等放寬先確認 */
function AgentSettings({ detail, at, envs, agents, chats, section, onSaved }: { detail: AgentDetail; at: number; envs: EnvironmentView[]; agents: readonly AgentView[]; chats: number | null; section: AgentSection; onSaved: () => void }) {
  const act = useAction();
  // 沒改過的欄位跟著伺服器 (重新整理、儲存後)，改過的保留
  const draft = useServerDraft(agentForm(detail), at);
  const f = draft.draft;
  const set = <K extends keyof AgentForm>(k: K) => (v: AgentForm[K]) => draft.edit({ [k]: v } as Partial<AgentForm>);
  const { environment: env, model, permission_mode: mode, compact, compact_tokens: compactTokens, context_1m: context1m, subagent_model: subagentModel, read_gate: readGate, effort, icon } = f;
  const disabledTools = splitNames(f.disabled_tools);
  // 選了「其他」：值還是別名 (或空白) 時也顯示輸入框
  const [otherModel, setOtherModel] = useState(false);
  const customModel = otherModel || isCustomModel(model);
  // 選了「勾選的」而還沒勾，或改成不行、全部之後：記住勾選過的 (不是要存的值)
  const [picks, setPicks] = useState<{ open: boolean; names: string[] }>(() => ({ open: false, names: formModes(f).picked }));
  const stored = formModes(f);
  const modes: ModeState = stored.scope === "picked" ? stored : { ...stored, scope: stored.scope === "none" && picks.open ? "picked" : stored.scope, picked: stored.scope === "none" && picks.open ? [] : picks.names };
  const setModes = (m: ModeState) => {
    setPicks({ open: m.scope === "picked", names: m.picked });
    draft.edit(modesForm(m));
  };
  // 選了「勾選的」而還沒勾
  const [handoffOpen, setHandoffOpen] = useState(false);
  const handoffPicked = splitNames(f.handoff_to).filter((n) => n !== ALL_AGENTS);
  const handoffScope: CoordScope = f.handoff_to === ALL_AGENTS ? "all" : handoffPicked.length > 0 || handoffOpen ? "picked" : "none";
  const setHandoffScope = (v: CoordScope) => {
    setHandoffOpen(v === "picked");
    set("handoff_to")(v === "all" ? ALL_AGENTS : v === "none" ? "" : joinList(handoffPicked));
  };
  const [errors, setErrors] = useState<Record<string, string | null>>({});
  /** 儲存前的確認：先是會蓋掉的別處修改，再來是放寬的項目 */
  const [ask, setAsk] = useState<{ clash: Clash[]; loosen: string[]; risks: [string, string][]; instant: boolean; wider: string[]; pending: string[]; handoff: string[]; quota: boolean; body: Record<string, unknown>; sent: AgentForm; form: AgentForm } | null>(null);
  // 儲存時有錯：切到出錯的區塊並移到那個欄位
  const form = useRef<HTMLFormElement>(null);
  const [wrong, setWrong] = useState<{ section: AgentSection; field: string } | null>(null);
  useEffect(() => {
    if (wrong === null || wrong.section !== section) return;
    form.current?.querySelector<HTMLElement>(wrong.field)?.focus();
    setWrong(null);
  }, [wrong, section]);
  const dirty = draft.dirty;
  const envOptions = envs.some((e) => e.name === env) ? envs.map((e) => ({ value: e.name, label: e.name })) : [...envs.map((e) => ({ value: e.name, label: e.name })), { value: env, label: env }];
  const send = async (x: NonNullable<typeof ask>) => {
    await api("/api/agents/save", { method: "POST", body: x.body });
    draft.saved(x.sent, x.form);
    setOtherModel(false);
    setPicks({ open: false, names: formModes(x.form).picked });
    act.setNotice("已儲存 Agent 設定");
    onSaved();
  };
  /** 切到出錯的區塊並移到那個欄位 */
  const jump = (to: AgentSection, field: string) => {
    setWrong({ section: to, field });
    if (to !== section) go({ page: "agent", name: detail.name, section: to });
  };
  const save = async (e: FormEvent) => {
    e.preventDefault();
    // 數字超出範圍而還原了：先讓使用者看到，不默默存成原本的值
    const reverted = form.current?.querySelector<HTMLInputElement>(".mode-int [aria-invalid=true]:not(:disabled)");
    if (reverted) {
      act.setError(`沒有儲存：「${reverted.getAttribute("aria-label")}」要 ${reverted.min}–${reverted.max} 的整數，已還原為 ${reverted.value}`);
      return jump("modes", `[data-field=${reverted.closest<HTMLElement>("[data-field]")?.dataset.field}] input`);
    }
    act.setError(null);
    const m = parseModel(model);
    const local = {
      model: "error" in m ? m.error : null,
      coordinate: modes.scope === "picked" && modes.picked.length > MAX_COORDINATES ? `最多 ${MAX_COORDINATES} 個 Agent` : null,
      conduct: conductError(modes.conduct),
      handoff: handoffPicked.length > MAX_COORDINATES ? `最多 ${MAX_COORDINATES} 個 Agent` : null,
    };
    setErrors(local);
    const bad = local.model ? ({ section: "run", field: "[name=model]" } as const) : local.coordinate ? ({ section: "modes", field: ".mode-chips input" } as const) : local.conduct ? ({ section: "modes", field: "[data-field=max_active] input" } as const) : local.handoff ? ({ section: "tools", field: "[data-field=handoff_to] input" } as const) : null;
    if (bad) return jump(bad.section, bad.field);
    // 存檔會寫入每個欄位：先重讀，開頁之後在別處 (CLI、Agent 自己) 改過的不用開頁時的值蓋回去
    await act.run(async () => {
      const fresh = await api<AgentDetail>(`/api/agents/detail${query({ name: detail.name })}`);
      const merged = mergeAgent({ base: draft.base, draft: f }, fresh);
      const server = agentForm(fresh);
      const x = {
        clash: merged.clash.map((k) => ({ label: agentFieldLabel(k), theirs: agentFieldText(k, server), mine: agentFieldText(k, f) })),
        loosen: loosening(modeState(fresh), formModes(merged.form)),
        pending: pendingLoosening(server, merged.form),
        handoff: handoffLoosening(server, merged.form),
        risks: approveRisks(modeState(fresh), formModes(merged.form)),
        instant: instantApproval(modeState(fresh), formModes(merged.form)),
        quota: quotaResumeLoosens(server, merged.form),
        // 換到較寬的環境 (同 uran env assign 的 --yes)
        wider: merged.form.environment === fresh.environment ? [] : moveWidens(envs.find((e) => e.name === fresh.environment), envs.find((e) => e.name === merged.form.environment)),
        body: agentBody(fresh, merged.form),
        sent: f,
        form: merged.form,
      };
      if (x.clash.length > 0) onSaved();
      if (x.clash.length > 0 || loosens(x)) setAsk(x);
      else await send(x);
    });
  };
  const show = (s: AgentSection) => (section === s ? undefined : true);
  return (
    <form ref={form} className="ag-form" aria-label="Agent 設定" onSubmit={(e) => void save(e)} noValidate>
      <section id="ag-sec-modes" tabIndex={-1} className="ag-sec" aria-label="模式" hidden={show("modes")}>
        <h2 className="ag-h">
          模式 <InfoTip id="ag-co-help" text={COORDINATE_HELP} label="模式的說明" />
        </h2>
        <ModeCards name={detail.name} modes={modes} onChange={setModes} agents={agents} chats={chats} errors={errors} />
      </section>
      <section id="ag-sec-run" tabIndex={-1} className="dsec" aria-label="執行" hidden={show("run")}>
        <h2 className="ag-h">執行</h2>
        <div className="ag-nums3">
          <SelectField name="environment" label="環境" value={env} options={envOptions} onChange={set("environment")} />
          <SelectField
            name="model_choice"
            label="模型"
            value={customModel ? MODEL_CUSTOM : model}
            options={modelOptions(usedModels(detail.usage.tokens).map(clean))}
            onChange={(v) => {
              setOtherModel(v === MODEL_CUSTOM);
              // 選「其他」時保留原本的值，方便從別名改成完整的 model ID
              if (v !== MODEL_CUSTOM) set("model")(v);
            }}
          />
          {customModel && (
            <Field label="Model ID" error={errors.model}>
              <input name="model" className="mono" value={model} placeholder="claude-opus-5-5" onChange={(e) => set("model")(e.target.value.trim())} spellCheck={false} autoCapitalize="none" />
            </Field>
          )}
          <div className="ag-mode">
            <SelectField name="permission_mode" label="Permission mode" value={mode} options={PERMISSION_MODE_OPTIONS} onChange={set("permission_mode")} />
            <InfoTip id="ag-mode-help" text={PERMISSION_MODE_HELP} label="Permission mode 的說明" />
            {mode === "plan" && <Tip text="plan 只能提出計畫、不能改檔：開始任務前請改成其他模式" />}
          </div>
          <div className="ag-mode">
            <SelectField name="effort" label="Effort" value={effort} options={withCurrent(EFFORT_OPTIONS, effort)} onChange={set("effort")} />
            <InfoTip id="ag-effort-help" text="模型思考的程度 (Claude Code 的 CLAUDE_CODE_EFFORT_LEVEL)。越高越仔細，也越耗用量；可用的值依 Claude Code 的版本。主對話開 Thread 時可以另外指定" label="Effort 的說明" />
          </div>
          <div className="ag-mode">
            <SelectField name="subagent_model" label="Subagent 模型" value={subagentModel} options={withCurrent([{ value: "", label: "預設" }, ...SUBAGENT_MODELS.map((m) => ({ value: m, label: m }))], subagentModel)} onChange={set("subagent_model")} />
            <InfoTip id="ag-sub-help" text="Agent 自己開的 subagent (Task/Agent tool) 用的模型 (Claude Code 的 CLAUDE_CODE_SUBAGENT_MODEL)。分析專案、讀大量程式的 subagent 用 sonnet 或 haiku 可省大半用量" label="Subagent 模型的說明" />
          </div>
          <div className="ag-mode">
            <SelectField name="pending_approvals" label={agentFieldLabel("pending_approvals")} value={f.pending_approvals} options={withCurrent(PENDING_APPROVALS_OPTIONS, f.pending_approvals)} onChange={set("pending_approvals")} />
            <InfoTip id="ag-pend-help" text="這個 Agent 同時最多幾筆請求等你核准 (所有對話與 Thread 合計)。到上限時新的請求被拒絕，等你決定或過期後才能再送。同時開很多 Thread 時可以調高；調高算放寬。Agent 不能自己改" label="等待核准上限的說明" />
          </div>
          <div className="ag-mode">
            <SelectField name="pending_per_action" label={agentFieldLabel("pending_per_action")} value={f.pending_per_action} options={withCurrent(PENDING_PER_ACTION_OPTIONS, f.pending_per_action)} onChange={set("pending_per_action")} />
            <InfoTip id="ag-pact-help" text="上面的總數中，同一種操作 (留言、回覆、提問、每種 GitLab 操作) 最多幾筆。push、接任務與套件等只算總數。調高算放寬" label="同一種操作上限的說明" />
          </div>
          <div className="ag-mode">
            <SelectField name="notify" label={agentFieldLabel("notify")} value={f.notify} options={NOTIFY_OPTIONS} onChange={set("notify")} />
            <InfoTip id="ag-notify-help" text="Agent 可以用 notify_user 發瀏覽器通知 (每小時最多 10 則)。要在「設定 → 一般」開啟 Agent 通知才會跳出來；沒開時只列在鈴鐺與核准頁" label="瀏覽器通知的說明" />
          </div>
          <div className="ag-mode">
            <Switch label={agentFieldLabel("confirm_later")} checked={f.confirm_later} onChange={set("confirm_later")} />
            <InfoTip id="ag-cf-help" text="Agent 先做、之後改得回來的決定，記成一筆待確認後繼續工作，你之後在頂列的「待確認」逐筆回答。關閉時 Agent 沒有這個 tool" label="記下待確認的說明" />
          </div>
          <div className="ag-mode">
            <SelectField name="quota_resume" label={agentFieldLabel("quota_resume")} value={f.quota_resume} options={withCurrent(Object.entries(QUOTA_RESUME_LABEL).map(([value, label]) => ({ value, label })), f.quota_resume)} onChange={set("quota_resume")} />
            <InfoTip id="ag-quota-help" text="WebUI 對話、Thread 與任務的回合因訂閱配額用完而中斷時：在重置後 1 分鐘以同一個 session 續跑 (同一段對話最多 3 次)，或只在對話中通知。Agent 也可以在快用完時自己預約。互動 session 不受影響。Agent 不能自己改" label="配額用完後的說明" />
          </div>
        </div>
        <h3 className="ag-h3">頭像</h3>
        <IconPicker name={detail.name} value={icon} onChange={set("icon")} />
      </section>
      <section id="ag-sec-context" tabIndex={-1} className="dsec" aria-label="Context" hidden={show("context")}>
        <h2 className="ag-h">Context</h2>
        <div className="ag-nums3">
          <div className="ag-mode">
            <SelectField name="compact" label="自動壓縮" value={compact} options={COMPACT_OPTIONS} onChange={set("compact")} />
            <InfoTip id="ag-compact-help" text="context 接近容量時自動壓縮對話。關閉時只能手動 /compact，context 會一直長大" label="自動壓縮的說明" />
          </div>
          <div className="ag-mode">
            <SelectField name="compact_tokens" label="壓縮的 context 容量" value={compactTokens} options={withCurrent(COMPACT_TOKENS_OPTIONS, compactTokens)} onChange={set("compact_tokens")} />
            <InfoTip id="ag-ctok-help" text="context 接近這個 token 數就壓縮 (Claude Code 的 CLAUDE_CODE_AUTO_COMPACT_WINDOW)。預設 400k 同 Claude Code 對 1M 模型調的值；context 越大，每一輪重讀的 cache 越多。關閉 1M context 時最多 200k" label="壓縮的 context 容量的說明" />
          </div>
          <div className="ag-mode">
            <SelectField name="context_1m" label="1M context" value={context1m} options={withCurrent(CONTEXT_1M_OPTIONS, context1m)} onChange={set("context_1m")} />
            <InfoTip id="ag-1m-help" text="關閉時模型的 context 為 200k (Claude Code 的 CLAUDE_CODE_DISABLE_1M_CONTEXT)" label="1M context 的說明" />
          </div>
          <div className="ag-mode">
            <SelectField name="read_gate" label="大檔分段讀" value={readGate} options={withCurrent(READ_GATE_OPTIONS, readGate)} onChange={set("read_gate")} />
            <InfoTip id="ag-rg-help" text="Read 不帶 limit 讀超過這個大小的檔案時擋下，請 Agent 先 grep 再以 offset/limit 讀需要的部分 (帶 limit 仍可讀整份)。整份讀大檔會塞滿 context，之後每一輪都要重讀" label="大檔分段讀的說明" />
          </div>
        </div>
      </section>
      <section id="ag-sec-tools" tabIndex={-1} className="dsec" aria-label="Tool" hidden={show("tools")}>
        <h2 className="ag-h">
          關掉的內建 tool <InfoTip id="ag-tools-help" text={DISABLED_TOOLS_HELP} label="關掉的內建 tool 的說明" />
        </h2>
        <AgentChecks label="關掉的內建 tool" options={BUILTIN_TOOLS} picked={disabledTools} onChange={(v) => set("disabled_tools")(joinList(v))} empty="" />
        <h2 className="ag-h">
          交接檔案 <InfoTip id="ag-handoff-help" text={HANDOFF_HELP} label="交接檔案的說明" />
        </h2>
        <Seg label="可以交接檔案給" value={handoffScope} options={SCOPE_OPTIONS} onChange={setHandoffScope} />
        {handoffScope === "picked" && (
          <div data-field="handoff_to">
            <AgentChecks label="可以交接檔案給的 Agent" options={coordinateOptions(agents, detail.name)} picked={handoffPicked} onChange={(v) => (setHandoffOpen(true), set("handoff_to")(joinList(v)))} empty="沒有其他 Agent" />
          </div>
        )}
        {errors.handoff && (
          <span className="field-e" role="alert">
            <Txt value={errors.handoff} />
          </span>
        )}
      </section>
      {draft.conflicts.length > 0 && <StaleNote what={draft.conflicts.map(agentFieldLabel).join("、")} onReset={() => (setOtherModel(false), draft.reset())} />}
      {/* 有未儲存的變更時固定在畫面底部 (模式、執行、Context、Tool 都由這裡儲存) */}
      {/* 其他區塊 (CLAUDE.md、用量等) 只在有未儲存的變更時顯示 */}
      {(dirty || FORM_SECTIONS.includes(section)) && (
        <div className={dirty ? "ag-actions ag-save dirty" : "ag-actions ag-save"}>
          {dirty && <span className="c-warn ag-dirty">有未儲存的變更</span>}
          <span className="sp" />
          <Btn type="submit" primary busy={act.busy} disabled={!dirty}>
            儲存 Agent 設定
          </Btn>
        </div>
      )}
      <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <ClashConfirm
        rows={ask?.clash ?? []}
        onCancel={() => setAsk(null)}
        onConfirm={() => {
          if (!ask) return;
          if (loosens(ask)) return setAsk({ ...ask, clash: [] });
          setAsk(null);
          void act.run(() => send(ask));
        }}
      />
      <Confirm
        message={ask && ask.clash.length === 0 && loosens(ask) ? [ask.loosen.length > 0 && `放寬 ${detail.name} 的工作模式：${ask.loosen.join("、")}`, ask.wider.length > 0 && `把 ${detail.name} 換到較寬的環境 ${ask.form.environment}`, ask.pending.length > 0 && `提高 ${detail.name} 等待中的核准上限`, ask.handoff.length > 0 && `讓 ${detail.name} 把檔案交給 ${ask.handoff.join("、")}`, ask.quota && `讓 ${detail.name} 在配額重置後自動續跑`].filter(Boolean).join("；") : null}
        facts={[
          ...(ask && ask.wider.length > 0 ? [["多了", <Txt className="mono" value={ask.wider.join("；")} />] as const] : []),
          ...(ask && ask.pending.length > 0 ? [["上限", ask.pending.join("；")] as const, ["影響", "這個 Agent 可以同時送出更多請求，重要的可能較難看到"] as const] : []),
          ...(ask && ask.handoff.length > 0 ? [["交接檔案", "對方可能讀到帶提示注入的內容；對方的環境白名單較寬時，資料可能從那邊送出"] as const] : []),
          ...(ask ? ask.risks : []),
          ...(ask && ask.quota ? [["影響", "配額重置後，uran 會自己替這個 Agent 開回合，接著做被中斷的工作"] as const] : []),
          ...(ask && ask.loosen.length > 0 ? LOOSEN_FACTS : [["稽核", "記為放寬 (loosening)"] as const]),
        ]}
        title={!ask || ask.loosen.length > 0 ? "放寬工作模式" : ask.wider.length > 0 ? "換到較寬的環境" : ask.pending.length > 0 ? "提高等待中的核准上限" : ask.handoff.length > 0 ? "允許交接檔案" : "配額重置後自動續跑"}
        confirmLabel="儲存"
        onCancel={() => setAsk(null)}
        onConfirm={() => {
          // 立即生效不能取消：再確認一次
          if (ask?.instant) return setAsk({ ...ask, loosen: [], wider: [], pending: [], handoff: [], quota: false });
          setAsk(null);
          if (ask) void act.run(() => send(ask));
        }}
      />
      <Confirm
        message={ask?.instant && ask.clash.length === 0 && !loosens(ask) ? `${detail.name} 代核准後立即生效，你沒有時間取消` : null}
        facts={[
          ["通知", "每一筆仍會通知你並寫入稽核"],
          ["範圍", "只有勾選的「代你核准」項目"],
        ]}
        title="代核准立即生效"
        confirmLabel="儲存"
        danger
        onCancel={() => setAsk(null)}
        onConfirm={() => {
          setAsk(null);
          if (ask) void act.run(() => send(ask));
        }}
      />
    </form>
  );
}

/** 有要先確認的放寬 (工作模式、較寬的環境、等待中的核准上限、交接檔案) */
const loosens = (x: { loosen: string[]; wider: string[]; pending: string[]; handoff: string[]; quota: boolean }) => x.loosen.length + x.wider.length + x.pending.length + x.handoff.length > 0 || x.quota;

/** effort 的選項：空字串為 Claude Code 的預設 */
const EFFORT_OPTIONS = [{ value: "", label: "預設 (Claude Code)" }, ...EFFORTS.map((e) => ({ value: e, label: e }))];

const FILE_TEXT: Record<AgentFileKind, { title: string; note: string; button: string }> = {
  memory: { title: "CLAUDE.md", note: "Agent 的 workspace 內的 CLAUDE.md；Agent 自己也可能修改這個檔案。", button: "儲存 CLAUDE.md" },
  settings: { title: "Tool 權限", note: "settings.json：只接受 permissions 的 allow、ask、deny。任務回合 (headless) 執行時「ask」改為在對話中詢問你。", button: "儲存 Tool 權限" },
};

/** core 沒有讀入 CLAUDE.md 時回傳的說明 (core 的 `MEMORY_NOT_LOADED`；以它開頭的內容不能存檔) → 原因；是檔案內容時為 null */
export function notLoaded(text: string): string | null {
  if (!text.startsWith("\uFFFD uran: CLAUDE.md is not loaded")) return null;
  if (text.includes(" is locked by a decoy file ")) return "環境因誘餌檔被碰到而鎖住";
  return text.includes(" is not running.") ? "環境的容器沒在執行" : "無法確認環境的容器是否在執行";
}

/** Agent 的 CLAUDE.md 或 Tool 權限 (整個檔案)；`loaded` 是讀到這份內容的那次讀取 (每次重新讀取都是新的物件)，`loadedAt` 是它開始讀取的時間 */
function AgentFile({ name, file, text, base, loaded, loadedAt, onSaved }: { name: string; file: AgentFileKind; text: string; base: string; loaded: object; loadedAt: number; onSaved: () => void }) {
  const [draft, setDraft] = useState(text);
  // 草稿的起點 (內容與 SHA-256)：沒有未儲存的修改時跟著重新讀到的檔案；有草稿時保留草稿與原本的基準，
  // 存檔時以原本的基準送出，檔案已被改過 (例如 Agent 自己改了) 時由伺服器拒絕，不蓋掉別人的修改
  const [from, setFrom] = useState({ text, base });
  // 每次重新讀取都比對一次 (內容相同也算：可能是 Agent 把檔案改回存檔前的樣子)
  const [seen, setSeen] = useState(loaded);
  const [stale, setStale] = useState(false);
  // 最近一次存檔完成的時間：比它早開始的讀取可能是存檔前的內容，不比對
  const [savedAt, setSavedAt] = useState(-Infinity);
  if (seen !== loaded) {
    setSeen(loaded);
    if (loadedAt < savedAt) {
      // 存檔完成前就開始的讀取 (晚到)：不動草稿與基準
    } else if (draft !== from.text && notLoaded(text) !== null) {
      // 編輯時容器停了：讀到的是說明而不是檔案，草稿與基準照留 (存檔時 core 會啟動容器再比對)
    } else if (draft === from.text) {
      setDraft(text);
      setFrom({ text, base });
      setStale(false);
    } else if (from.text === text) {
      // 內容沒變、只有基準換了：基準就是這份內容的 SHA-256，直接接上，草稿照留 (之前較舊的讀取造成的提示也收起)
      setFrom({ text, base });
      setStale(false);
    } else {
      setStale(true);
    }
  }
  useUnsaved(draft === from.text ? 0 : 1);
  const [err, setErr] = useState<string | null>(null);
  const act = useAction();
  const t = FILE_TEXT[file];
  const missing = notLoaded(from.text);
  return (
    <section className="dsec ag-file" aria-label={t.title}>
      <h2 className="ag-h">
        {t.title} <InfoTip id={`ag-file-help-${file}`} text={t.note} label={`${t.title} 的說明`} />
      </h2>
      <ClaudeLayers file={file} scope="agent" agent={name} />
      <div className="field">
        <FileEditor kind={editorKind(file)} name={file} label={t.title} rows={file === "memory" ? 12 : 8} value={missing === null ? draft : ""} onChange={setDraft} disabled={missing !== null} />
        {missing !== null && (
          <span className="field-e" role="status">
            沒有讀入 CLAUDE.md：{missing} <InfoTip id="ag-file-missing" text="打開頁面不會啟動環境的容器。這個 Agent 開始 session 後按「重新整理」，就能看到與編輯內容。" label="沒有讀入的說明" />
          </span>
        )}
        {err && (
          <span className="field-e" role="alert">
            <Txt value={err} />
          </span>
        )}
        {stale && (
          <span className="field-e">
            檔案在你編輯時被改過 (Agent 自己也可能修改)；草稿保留，但儲存會被拒絕。先複製草稿，再{" "}
            <Btn
              onClick={() => {
                setDraft(text);
                setFrom({ text, base });
                setStale(false);
              }}
            >
              讀入最新內容
            </Btn>
          </span>
        )}
      </div>
      <div className="ag-actions">
        <span className="sp" />
        <Btn
          primary
          busy={act.busy}
          disabled={draft === from.text}
          onClick={() => {
            const local = file === "settings" ? checkSettingsJson(draft) : null;
            setErr(local);
            if (local === null) {
              const sent = nfc(draft);
              void act
                .run(async () => {
                  const saved = await api<AgentFileSaved>("/api/agents/file", { method: "POST", body: { name, file, text: sent, base: from.base } });
                  // 存好的內容 (伺服器遮蔽後的樣子) 與它的 SHA-256 成為新的起點：不等重新讀取就能接著存；
                  // 存檔時沒再打字才換成遮蔽後的內容
                  setFrom({ text: saved.text, base: saved.sha256 });
                  // 存檔完成之前開始的讀取都可能是存檔前的內容：不比對，等存檔後的重新讀取
                  setSavedAt(performance.now());
                  setDraft((d) => (d === draft ? saved.text : d));
                  setStale(false);
                }, `已儲存 ${t.title}`)
                .then((ok) => {
                  if (ok) onSaved();
                });
            }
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

/** Agent 的詳細頁 (#/agents/<名稱>[?section=<區塊>])：左側選單切換區塊 (模式、執行、Context、Tool、Tool 權限、CLAUDE.md、用量、對話、Repository、程序) */
export function AgentPage({ name, section: asked }: { name: string; section?: AgentSection }) {
  usePageDetail(clean(name));
  const detail = useApi<AgentDetail>(`/api/agents/detail${query({ name })}`);
  const list = useApi<AgentView[]>("/api/agents", POLL);
  const usage = useApi<UsageView>("/api/agents/usage", POLL);
  const sys = useApi<SystemView>("/api/system", POLL);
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
  const refreshing = detail.refreshing || list.refreshing || usage.refreshing;
  // 程序：有資料時才出現在選單；沒有時回到模式
  const items = agentMenu(name, agentUsage !== undefined);
  const section: AgentSection = items.some((i) => i.key === asked) ? asked! : "modes";
  const refresh = () => {
    detail.reload();
    list.reload();
    usage.reload();
    sys.reload();
    chats.reload();
    envs.reload();
    overview.reload();
  };
  const remove = () =>
    void act.run(async () => {
      await api("/api/agents/delete", { method: "POST", body: { name } });
      setFlash(`已刪除 ${name}`);
      overview.reload();
      discardUnsaved();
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
      <div className="side">
        <SubNav label="Agent 的區塊" current={section} items={items} />
        <div className="side-main">
          <div className="detail">
            {d && (
              <p className="ag-meta">
                <AgentAvatar name={name} icon={d.icon ?? null} />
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
                  {d.model && <span className="dim"> · {clean(d.model)}</span>}
                </span>
              </p>
            )}
            {detail.initial && <span className="skel skel-line" aria-hidden="true" />}
            {d && (
              <AgentSettings
                detail={d}
                at={detail.at}
                envs={envs.data ?? []}
                agents={list.data ?? []}
                chats={chats.data ? myChats.length : null}
                section={section}
                onSaved={() => {
                  detail.reload();
                  list.reload();
                  overview.reload();
                }}
              />
            )}
            {/* 兩個編輯器一直掛著、只隱藏另一個：切換區塊不丟掉未儲存的草稿 */}
            {d && (
              <div id="ag-sec-permissions" tabIndex={-1} className="ag-files" hidden={section !== "permissions"}>
                <AgentFile name={name} file="settings" text={d.settings} base={d.settings_sha256} loaded={d} loadedAt={detail.at} onSaved={detail.reload} />
              </div>
            )}
            {d && (
              <div id="ag-sec-claude" tabIndex={-1} className="ag-files" hidden={section !== "claude"}>
                <AgentFile name={name} file="memory" text={d.memory} base={d.memory_sha256} loaded={d} loadedAt={detail.at} onSaved={detail.reload} />
              </div>
            )}
            {d && section === "usage" && <HookUsageSection usage={d.usage} />}
            {section === "chats" && (
              <section id="ag-sec-chats" tabIndex={-1} className="dsec" aria-label="對話">
                <h2 className="ag-h">
                  對話 <span className="ag-h-n">{chats.data ? myChats.length : "—"}</span>
                </h2>
                {chats.data && myChats.length === 0 && <div className="empty ag-sec-empty">沒有未結束的對話</div>}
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
            )}
            {section === "repos" && <AgentRepos agent={name} />}
            {section === "procs" && agentUsage && <ProcSection agent={agentUsage} environment={d?.environment ?? view?.environment ?? "default"} sys={sys.data} />}
          </div>
        </div>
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
          discardUnsaved();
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

/** Agent 頁左側選單的名稱 */
export const AGENT_SECTION_LABEL: Record<AgentSection, string> = {
  modes: "模式",
  run: "執行",
  context: "Context",
  tools: "Tool",
  permissions: "Tool 權限",
  claude: "CLAUDE.md",
  usage: "用量",
  chats: "對話",
  repos: "Repository",
  procs: "程序",
};

/** Agent 頁左側選單的項目：程序只在有資料時出現 */
export function agentMenu(name: string, procs: boolean): { key: AgentSection; label: string; href: string }[] {
  return AGENT_SECTIONS.filter((s) => s !== "procs" || procs).map((s) => ({ key: s, label: AGENT_SECTION_LABEL[s], href: href({ page: "agent", name, section: s }) }));
}

/** 新增 Agent：名稱與環境 (其他設定在面板) */
/** Agent 改名的說明 */
const AGENT_RENAME_FACTS = [
  ["跟著改", "workspace 的資料夾 (含 CLAUDE.md、repo)、Tool 權限、指定給它的任務"],
  ["維持舊名", "已結束的任務、執行紀錄、稽核與 Claude 的對話紀錄 (--resume)"],
  ["無法改名", "有 session、持有任務或有待核准時"],
] as const;

/** 新增時的預設值 (說明 icon) */
const NEW_AGENT_HELP = "預設模型、沿用 settings.json 的 permission mode；建立後在 Agent 的頁面修改。";
/** 新增 Agent：名稱、環境。其他設定在 Agent 頁 */
function NewAgentDialog({ open, envs, agents, onClose, onCreated }: { open: boolean; envs: EnvironmentView[]; agents: readonly AgentView[]; onClose: () => void; /** closed：送出中已關閉對話框 (不換頁) */ onCreated: (name: string, closed: boolean) => void }) {
  const [name, setName] = useState("");
  const [env, setEnv] = useState("default");
  const [errors, setErrors] = useState<{ name?: string | null; form?: string | null }>({});
  const { busy, run } = useBusy();
  const options = envs.length > 0 ? envs.map((e) => ({ value: e.name, label: e.name })) : [{ value: "default", label: "default" }];
  useEffect(() => {
    if (open && envs.length > 0 && !envs.some((e) => e.name === env)) setEnv(envs[0]!.name);
  }, [open, envs, env]);
  // 送出中關閉對話框後才失敗：顯示在頁面的訊息列
  const [late, setLate] = useState<string | null>(null);
  const { leave, mark } = useLeft();
  const close = () => {
    leave();
    setName("");
    setErrors({});
    onClose();
  };
  const create = async () => {
    setLate(null);
    const gone = mark();
    await run(async () => {
      try {
        await api("/api/agents/save", { method: "POST", body: { name, environment: env, model: null, permission_mode: null, coordinates: [] } });
        onCreated(name, gone());
        if (!gone()) close();
      } catch (err) {
        const msg = err instanceof ApiError ? err.message : "請求失敗";
        if (gone()) return setLate(msg);
        setErrors(err instanceof ApiError && err.field === "name" ? { name: msg } : { form: msg });
      }
    });
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    // 已有同名的 Agent：儲存會覆蓋它的設定 (含模型)，改到它的 Agent 頁修改
    const local = { name: checkName(name) ?? (agents.some((a) => a.configured && a.name === name) ? "已有同名的 Agent，請到它的頁面修改" : null) };
    setErrors(local);
    if (local.name) return;
    void create();
  };
  return (
    <>
    <MessageBar error={late && `新增 Agent：${errorText(late) ?? late}`} onClose={() => setLate(null)} />
    <Dialog open={open} title="新增 Agent" onClose={close}>
      <form onSubmit={submit} noValidate>
        <div className="dialog-b">
        <Field label="名稱" error={errors.name ?? liveName(name)} help={NAME_RULE} htmlFor="ag-new-name">
          <input id="ag-new-name" name="name" className="mono" value={name} maxLength={NAME_MAX} onChange={(e) => setName(e.target.value)} spellCheck={false} autoCapitalize="none" autoFocus />
        </Field>
        <SelectField name="environment" label="環境" value={env} options={options} onChange={setEnv} />
        <InlineError error={errors.form ?? null} />
        </div>
        <div className="dialog-f">
          <InfoTip id="ag-new-help" text={NEW_AGENT_HELP} label="預設值的說明" />
          <Btn type="submit" primary busy={busy}>
            新增
          </Btn>
          <Btn onClick={close}>取消</Btn>
        </div>
      </form>
    </Dialog>
    </>
  );
}

export function Agents() {
  const { data, error, loading, initial, refreshing, reload } = useApi<AgentView[]>("/api/agents", POLL);
  const usage = useApi<UsageView>("/api/agents/usage", POLL);
  const sys = useApi<SystemView>("/api/system", POLL);
  const auto = useApi<AutoStatusView>("/api/auto", POLL);
  const envs = useApi<EnvironmentView[]>("/api/environments");
  const overview = useOverview();
  const action = useAction();
  useFlash(action.setNotice);
  const [adding, setAdding] = useState(false);
  const usageOf = (name: string) => usage.data?.agents.find((a) => a.name === name);
  const runsOf = (name: string) => auto.data?.agents.find((a) => a.name === name);
  const refresh = () => {
    reload();
    usage.reload();
    sys.reload();
    auto.reload();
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
          <Cmd icon="add" label="新增 Agent" onClick={() => setAdding(true)} />
          <CmdSep />
          <Cmd icon="refresh" label="重新整理" onClick={refresh} busy={refreshing} />
        </CmdBar>
        <MessageBar error={action.error ?? error ?? auto.error} notice={action.notice} onClose={action.error ? () => action.setError(null) : undefined} />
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
        </SettingsSide>
      </div>
      <NewAgentDialog
        open={adding}
        envs={envs.data ?? []}
        agents={data ?? []}
        onClose={() => setAdding(false)}
        onCreated={(name, closed) => {
          overview.reload();
          if (closed) {
            action.setNotice(`已新增 ${name}`);
            reload();
            return;
          }
          setFlash(`已新增 ${name}`);
          go({ page: "agent", name });
        }}
      />
    </div>
  );
}

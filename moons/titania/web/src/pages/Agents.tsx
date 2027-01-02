import { splitFar } from "../lib/hostScope";
import { HostTag, useGo, useHostApi, HostScope, useHost, useHref, type Href, useReadOnly, useRemotes } from "../lib/hosts";
import { BUILTIN_TOOLS, TOOLS_HELP } from "../lib/builtinTools";
import { editorKind, FileEditor } from "../components/FileEditor";
import { AgentMemory } from "./AgentMemory";
import { AgentRepos } from "./AgentRepos";
import { AgentChats } from "./Chats";
import { UsageView as UsageStats } from "./Usage";
import { useUrlFilter } from "../lib/urlFilter";
import { AgentAvatar } from "../components/AgentAvatar";
import { AGENT_COLOR_LABEL, AGENT_COLORS, AGENT_EMOJI, AGENT_EMOJI_LABEL, AGENT_ICON_LABEL, AGENT_ICONS, type AgentIconName, type AgentLook } from "../lib/agentColor";
import { useEffect, useId, useRef, useState, type FormEvent, type ReactNode } from "react";
import { ApiError } from "../api/client";
import { type AgentDetail, type Conduct, type AgentFileSaved, type ChatList, type ChatStarted, type AgentFileKind, type AgentUsage, type AgentView, type LessonView, type AutoStatusView, type HookUsage, type EnvironmentView, type RemoteView, type SystemView, type UsageView } from "../api/types";
import { BarCell, UsagePie } from "../components/Charts";
import { ClaudeLayers } from "../components/ClaudeLayers";
import { Icon } from "../components/Icon";
import { ClashConfirm, StaleNote, type Clash } from "../components/Conflict";
import { Waiting } from "../components/Orbit";
import { RenameDialog } from "../components/RenameDialog";
import { POLL, useOverview } from "../components/OverviewContext";
import { SettingsSide } from "./Settings";
import { Btn, Cmd, CmdBar, CmdSep, Confirm, CopyButton, DetailTitle, Dialog, Dot, Field, InfoTip, InlineError, LoadFailed, MessageBar, SelectField, SubNav, Switch, Tip, Txt, When } from "../components/ui";
import { IntField } from "../components/IntField";
import { Select } from "../components/Select";
import { errorText } from "../lib/coreText";
import { setFlash, useFlash } from "../lib/flash";
import { useFeatures } from "../lib/features";
import { AGENT_SECTIONS, href as localLink, type AgentSection, AGENT_USAGE_QUERY, type UsageQuery } from "../lib/router";
import { checkName, checkSettingsJson, liveName, NAME_MAX, NAME_RULE, runSeconds } from "../lib/fields";
import { formatMs, query } from "../lib/format";
import { agentLabel } from "../lib/labels";
import { agentMemLimit, cpuShare, formatBytes, formatCpu, formatDuration, percentOf } from "../lib/usage";
import { agentBody, agentFieldLabel, agentFieldText, agentForm, AUTO_COLOR_LABEL, disabledFrom, FILES_LABEL, filesNote, formModes, handoffLoosening, mcpLoosening, INITIAL_LABEL, joinList, mergeAgent, modesForm, PENDING_DEFAULTS, pendingLoosening, QUOTA_RESUME_LABEL, quotaResumeLoosens, splitNames, usable, type AgentForm } from "../lib/agentForm";
import { RemoteMenu } from "../components/RemoteMenu";
import { REMOTE_HELP, REMOTE_RISK, remoteHref, remoteStep } from "../lib/remote";
import { useServerDraft } from "../lib/serverDraft";
import { discardUnsaved, useUnsaved } from "../lib/unsaved";
import { usePageDetail } from "../lib/pageTitle";
import { useAction, useApi, useBusy, useLeft } from "../lib/useApi";
import { nfc } from "../lib/validate";
import { moveWidens } from "../lib/environments";
import { clean } from "../lib/text";
import { COORDINATE_HELP, coordinateOptions, farOptions, isFar, MAX_COORDINATES, readTargets, writeTargets } from "../lib/coordinate";
import { APPROVABLE, approveGroups, APPROVE_MODEL_LABEL, approveRisks, CONDUCT_RANGE, conductError, coordinatesOf, depthHint, EFFORTS, instantApproval, loosening, LOOSEN_FACTS, MAX_DEPTH, MODE_HELP, MODE_LABEL, modeState, PER_TURN_OPTIONS, perTurnLabel, toggleGroup, TREE_MEMORY_HINT, type CoordScope, type ModeState } from "../lib/modes";
import { isCustomModel, MODEL_CUSTOM, modelOptions, parseModel, PERMISSION_MODE_HELP, PERMISSION_MODE_OPTIONS, toggle, usedModels } from "../lib/agentModel";
import { RefText } from "../components/RefText";
import { useMounted, useOpenStarted } from "../components/ChatDialogs";
import { TIDY_PROMPT } from "../lib/tidyLessons";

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

/** 加入的主機的 Agent，加上已勾選但讀不到的 (連不上、已移除) */
function useFarAgents(picked: readonly string[]): string[] {
  const hosts = useRemotes<AgentView[]>("/api/agents");
  return [...new Set([...farOptions(hosts), ...picked.filter(isFar)])];
}

/** 指揮、交接檔案的對象；其他主機的標出主機 */
function TargetName({ name }: { name: string }) {
  const [host, own] = splitFar(name);
  if (host === null) return <Txt value={name} />;
  return (
    <>
      <Txt value={own} />
      <HostTag host={host} />
    </>
  );
}

/** 名稱的勾選清單 (可指揮的 Agent、可用的內建 tool)；已勾選但不在選項內的也列出 */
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
            <TargetName name={n} />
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
function withCurrent(options: { value: string; label: string }[], current: string, label = current) {
  return options.some((o) => o.value === current) ? options : [...options, { value: current, label }];
}
/** 同時執行的任務回合：1 到 8 */
const PARALLEL_OPTIONS = Array.from({ length: 8 }, (_, i) => ({ value: String(i + 1), label: `${i + 1} 個` }));

/** 單選的格子 (頭像的圖示、顏色)：原生 radio，方向鍵切換 */
function PickGroup({ label, options, value, onChange }: { label: string; options: readonly { value: string; label: string; show: ReactNode }[]; value: string; onChange: (v: string) => void }) {
  const group = useId();
  return (
    <div className="ag-picks" role="radiogroup" aria-label={label}>
      {options.map((o) => (
        <label key={o.value} className="ag-pick" title={o.label}>
          <input type="radio" name={group} aria-label={o.label} checked={value === o.value} onChange={() => onChange(o.value)} />
          {o.show}
        </label>
      ))}
    </div>
  );
}

const LOOK_OPTIONS = [
  { value: "circle", label: "圓框" },
  { value: "plain", label: "只有圖示" },
] as const;

/** 頭像：預覽、樣式、顏色、圖示 */
function LookPicker({ name, look, onChange }: { name: string; look: AgentLook; onChange: (v: Partial<AgentLook>) => void }) {
  return (
    <div className={look.plain ? "ag-look plain" : "ag-look"}>
      <div className="ag-look-v">
        <AgentAvatar name={name} size="lg" look={look} />
        <Seg label="頭像的樣式" value={look.plain ? "plain" : "circle"} options={LOOK_OPTIONS} onChange={(v) => onChange({ plain: v === "plain" })} />
      </div>
      <h3 className="ag-h3">顏色</h3>
      <PickGroup
        label="頭像的顏色"
        value={look.color ?? ""}
        onChange={(v) => onChange({ color: v || null })}
        options={[{ value: "", label: AUTO_COLOR_LABEL, show: <span className="ag-auto">自動</span> }, ...AGENT_COLORS.map((c, i) => ({ value: c, label: AGENT_COLOR_LABEL[c], show: <span className={`av av-sm av-${i}`} aria-hidden="true" /> }))]}
      />
      <h3 className="ag-h3">圖示</h3>
      <PickGroup label="頭像的圖示" value={look.icon ?? ""} onChange={(v) => onChange({ icon: v || null })} options={["", ...AGENT_ICONS].map((i) => ({ value: i, label: i === "" ? INITIAL_LABEL : AGENT_ICON_LABEL[i as AgentIconName], show: <AgentAvatar name={name} look={{ ...look, icon: i || null }} /> }))} />
      <h3 className="ag-h3">表情符號</h3>
      <PickGroup label="頭像的表情符號" value={look.icon ?? ""} onChange={(v) => onChange({ icon: v })} options={AGENT_EMOJI.map((i) => ({ value: i, label: AGENT_EMOJI_LABEL[i]!, show: <AgentAvatar name={name} look={{ ...look, icon: i }} /> }))} />
    </div>
  );
}

/** 表單上的區塊 (其他區塊各自儲存) */
const FORM_SECTIONS: readonly AgentSection[] = ["basic", "modes", "run", "context", "tools"];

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

/** 一張模式卡片：標題 (說明在 ⓘ)、開關、設定列 */
function ModeCard({ title, on, onToggle, fixed, help, children }: { title: string; on: boolean; onToggle?: (v: boolean) => void; fixed?: boolean; help: string; children?: ReactNode }) {
  const helpId = useId();
  return (
    <section className={on ? "mode-card on" : "mode-card"} aria-label={title}>
      <header className="mode-h">
        <h3>{title}</h3>
        <InfoTip id={helpId} text={help} label={`${title}的說明`} />
        <span className="sp" />
        <Switch label={title} checked={on} disabled={fixed} onChange={(v) => onToggle?.(v)} />
      </header>
      {children && <div className={on ? "mode-rows" : "mode-rows off"}>{children}</div>}
    </section>
  );
}

/** 「遠端控制」卡片：開著時才有設定列。saved 為已儲存開啟時的狀態 (core 回報) */
function RemoteCard({ name, on, onToggle, saved }: { name: string; on: boolean; onToggle: (v: boolean) => void; saved: RemoteView | null }) {
  const label = agentFieldLabel("remote");
  const step = saved && remoteStep(name, saved.state);
  return (
    <ModeCard title={label} on={on} onToggle={onToggle} help={REMOTE_HELP}>
      {on && (
        <>
          <p className="mode-risk">{REMOTE_RISK}</p>
          {saved && step && (
            <>
              <ModeRow label="狀態">
                <span role="status">
                  <Dot tone={step.tone}>{step.text}</Dot>
                </span>
                {saved.state === "on" && (
                  <a href={remoteHref(saved.url)} target="_blank" rel="noopener noreferrer">
                    在 Claude 開啟
                  </a>
                )}
                {step.command && (
                  <span className="mode-do">
                    在終端機執行 <code>{step.command}</code>
                    <CopyButton text={step.command} label="指令" />，{step.then}
                  </span>
                )}
                {saved.message && (
                  <span className="mode-do dim">
                    <Txt value={saved.message} />
                  </span>
                )}
              </ModeRow>
              {saved.chats.length > 0 && (
                <ModeRow label="最近的對話">
                  <ul className="mode-list">
                    {saved.chats.map((c, i) => (
                      <li key={i}>
                        <span className="ellipsis" title={clean(c.title) || undefined}>
                          <RemoteTitle name={name} chat={c} />
                        </span>
                        <When ts={c.last_ms} className="dim" />
                      </li>
                    ))}
                  </ul>
                </ModeRow>
              )}
            </>
          )}
        </>
      )}
    </ModeCard>
  );
}

/** 遠端對話的標題：能看內容的為連結 */
function RemoteTitle({ name, chat: c }: { name: string; chat: RemoteView["chats"][number] }) {
  const href = useHref();
  const title = c.title ? <Txt value={c.title} /> : "(沒有標題)";
  return c.id ? <a href={href({ page: "remoteChat", name, id: c.id })}>{title}</a> : <span className={c.title ? undefined : "dim"}>{title}</span>;
}

/** 「模式」區塊：對話 (固定開)、指揮、任務佇列，最後是遠端控制 (children) */
function ModeCards({ name, modes, onChange, agents, chats, errors, children }: { children: ReactNode; name: string; modes: ModeState; onChange: (m: ModeState) => void; agents: readonly AgentView[]; chats: number | null; errors: Record<string, string | null> }) {
  const href = useHref();
  const set = (patch: Partial<ModeState>) => onChange({ ...modes, ...patch });
  const conduct = (patch: Partial<Conduct>) => set({ conduct: { ...modes.conduct, ...patch } });
  const int = (k: keyof typeof CONDUCT_RANGE, label: string, unit: string) => (
    <span className="mode-int" data-field={k}>
      <IntField label={label} unit={unit} value={modes.conduct[k]} min={CONDUCT_RANGE[k][0]} max={CONDUCT_RANGE[k][1]} onChange={(v) => conduct({ [k]: v })} disabled={!modes.coordinate} live />
    </span>
  );
  const perTurn = String(modes.conduct.approve_per_turn);
  const features = useFeatures();
  const options = coordinateOptions(agents, name);
  // 「全部」只包含這台的 Agent：其他主機的另外勾選
  const far = useFarAgents(modes.picked);
  const all = [...(modes.scope === "all" ? [] : [...options, ...modes.picked.filter((n) => !isFar(n) && !options.includes(n))]), ...far];
  return (
    <div className="mode-cards">
      <ModeCard title={MODE_LABEL.chat} on fixed help={MODE_HELP.chat}>
        <ModeRow label="未封存的對話">{chats === null ? "—" : `${chats} 段`}</ModeRow>
      </ModeCard>
      <ModeCard title={MODE_LABEL.coordinate} on={modes.coordinate} onToggle={(v) => set({ coordinate: v })} help={`${MODE_HELP.coordinate}\n${COORDINATE_HELP}`}>
        <ModeRow label="Thread 的 Agent">
          自己 <span className="dim">(一律可以)</span>
        </ModeRow>
        <ModeRow label="其他 Agent">
          <Seg label="其他 Agent" value={modes.scope} options={SCOPE_OPTIONS} onChange={(v) => set({ scope: v })} disabled={!modes.coordinate} />
        </ModeRow>
        {(modes.scope === "picked" || (modes.scope === "all" && far.length > 0)) && (
          <ModeRow label={modes.scope === "all" ? "其他主機的 Agent" : ""}>
            <div className="mode-chips" role="group" aria-label={modes.scope === "all" ? "可指揮的其他主機的 Agent" : "可指揮的 Agent"}>
              {all.length === 0 && <span className="dim">沒有其他 Agent</span>}
              {all.map((n) => (
                <label key={n} className={modes.picked.includes(n) ? "mode-chip on" : "mode-chip"}>
                  <input type="checkbox" checked={modes.picked.includes(n)} disabled={!modes.coordinate} onChange={(e) => set({ picked: toggle(all, modes.picked, n, e.target.checked) })} />
                  <AgentAvatar name={n} />
                  <TargetName name={n} />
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
            {approveGroups(features.on).map((g) => (
              <div key={g.value} className="mode-group" role="group" aria-label={g.label}>
                <label className="mode-g">
                  <GroupCheck label={`${g.label}：全選`} on={g.items.filter((a) => modes.approves.includes(a.value)).length} of={g.items.length} disabled={!modes.coordinate} onChange={(on) => set({ approves: toggleGroup(modes.approves, g.items, on) })} />
                  {g.label}
                </label>
                {g.items.map((a) => (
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
          {int("approve_delay", "代核准後等", "秒才生效")}
          <div className="mode-int mode-pick" data-field="approve_per_turn">
            <span aria-hidden="true">主對話每回合最多代核准</span>
            <Select name="approve_per_turn" label="主對話每回合最多代核准" value={perTurn} options={withCurrent(PER_TURN_OPTIONS.map((n) => ({ value: String(n), label: perTurnLabel(n) })), perTurn, perTurnLabel(Number(perTurn)))} onChange={(v) => conduct({ approve_per_turn: Number(v) })} disabled={!modes.coordinate} />
          </div>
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
          {int("max_threads", "每段對話最多", "段未封存")}
          {int("max_active", "每段對話同時進行最多", "段")}
          {int("max_tree", "所有層合計同時進行最多", "段")}
          {int("wakes_per_hour", "每小時最多喚醒主對話", "次")}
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
      <ModeCard title={MODE_LABEL.tasks} on={modes.tasks} onToggle={(v) => set({ tasks: v })} help={MODE_HELP.tasks}>
        <ModeRow
          label={
            <>
              同時執行 <InfoTip id="ag-par-help" text="同時最多跑幾個任務，超過的排隊。對話不算。" label="同時執行的任務的說明" />
            </>
          }
        >
          <Select name="parallel" label="同時執行的任務" value={String(modes.parallel)} options={PARALLEL_OPTIONS} onChange={(v) => set({ parallel: Number(v) })} disabled={!modes.tasks} />
        </ModeRow>
        {features.on("gitlab") && (
          <ModeRow label="接未指派的">
            <a href={href({ page: "settings", section: "queue" })}>設定 → 任務佇列</a>
          </ModeRow>
        )}
      </ModeCard>
      {children}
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

const APPROVES_HELP = "勾選的請求由主對話代你決定，沒勾的由你決定。\n一個 push 有好幾個原因時，每個都要勾。內容不完整，或 Thread 處理過不受信任的任務時，一律由你決定。\n權限詢問每次只允許那一次；勾 Bash 也能改到 Claude 設定。\nThread 常停下來問時，把「每小時最多喚醒主對話」調高。";
const CONDITION_HELP = "一個回合：從你送出訊息 (或 Thread 有通知) 到主對話回覆完。設了筆數時，用完後其他的由你決定，或等主對話的下一個回合。\n0 秒為立即生效，不能取消；其他在生效前可以到待辦頁取消。\n主對話決定中的請求先不列給你，2 分鐘內沒有決定才列出。\nThread 也能代核准：Thread 可以決定它自己開的 Thread，範圍與條件取每一層最嚴的。\n以最上層主對話的 Agent 的設定為準。";
const LIMITS_HELP = "所有層合計：主對話開的 Thread，加上 Thread 再開的。\n喚醒：Thread 做完或停下來問時，叫主對話接著處理。每段對話各自計算。\n調低只擋新的 Thread，不影響進行中的。以最上層主對話的 Agent 的設定為準。";
const HANDOFF_HELP = "能指揮的 Agent 一定可以交，這裡只加不能指揮的。這個 Agent 會把自己資料夾的檔案複製給對方，不再問你；對方只能讀，7 天後刪除。\n檔案可能夾帶誘導 Agent 的文字，只勾需要的對象。\n含秘密或 Claude 設定的檔案不能交接；處理過不受信任任務的對話也不能。下一個 session 生效。";
const MCP_HELP = "勾選的 Agent 才能用這個 Server 的 tool，下一個回合生效。詢問與否依 Permission mode。\n勾選不是隔離：沒勾的 Agent 仍連得到它的網域。";
const PEERS_HELP = "同一段主對話下的 Thread 可以直接傳訊息，閒置的會被叫醒。\n處理過不受信任任務的 Thread 不能傳也不能收。";

const RETRO_HELP = "回合中失敗多次、被拒絕或用了很多 token 時，請 Agent 寫下之後怎麼避免，在對話中請你核准。預設開啟。\n每回合最多問一次，會多用一點 token。關閉後，已核准的仍會讀到。";
const LEARN_FLOWS_HELP = "你常用同樣的步驟交代工作時，Agent 會提議存成流程，你核准才會存。預設開啟。\n它每週最多回顧一次你最近 30 天對它說的話，累積 10 段新對話才會做，會多用一點 token。你拒絕過的不再提。";
/** 預設開啟的 tool 與 Skill：關閉後 Agent 看不到，從下一個 session 開始 */
const SWITCHES = [
  ["tune_self", "Agent 看過自己的用量後，可以改自己的模型、思考深度與壓縮，改了會通知你。預設開啟。\n關閉後仍看得到用量，只是不能改。下一個回合生效。"],
  ["propose_setting", "Agent 做事缺權限時，可以提議改設定，你核准才會改。預設開啟。\n關閉後，它只能在回覆中告訴你。下一個回合生效。"],
  ["draft_issue", "發現 uran 的問題時，Agent 可以寫好 Issue 的草稿，由你送出。預設開啟。下一個回合生效。"],
  ["request_learn_mode", "要裝的套件太多、不適合逐一申請時，Agent 可以申請暫時不擋套件，你核准才開始。預設開啟。\n關閉後，它只能逐一申請。下一個回合生效。"],
  ["uran_skill", "內建的 uran Skill：你問 uran 怎麼用或怎麼設定時，Agent 照這個版本的文件回答。預設開啟。\n關閉後不佔 context，/uran 也不能用。下一個回合生效。"],
  ["browse", "Agent 可以直接開網站、點選、輸入與讀內容，你在對話中看得到畫面。預設開啟。\n要先安裝 Playwright 元件；只連得到允許的網域。下一個回合生效。"],
] as const;
const FILES_OPTIONS = (["mac", "vm"] as const).map((value) => ({ value: value as string, label: FILES_LABEL[value] }));
const FILES_HELP = "Agent 的整個資料夾。放在虛擬機時，安裝套件、build、git 等讀寫大量小檔案的工作較快。\nFinder 看不到虛擬機的檔案，要從對話開啟；Agent 要先搬回 Mac 才能改名。\n儲存後，在下次重新啟動 uran 時搬移。";
const CONFIRM_LATER_HELP = "Agent 遇到之後改得回來的決定，先做並記一筆，你再到頂列的「待追認」回答。";

/** Agent 的設定：基本資料、模式、執行、Context、Tool 五個區塊共用一張表單，由底部的「儲存 Agent 設定」送出 (換區塊不會丟掉修改)。
 * 開指揮、開任務佇列、擴大指揮範圍等放寬先確認 */
function AgentSettings({ detail, at, envs, agents, chats, section, onSaved, onRename }: { detail: AgentDetail; at: number; envs: EnvironmentView[]; agents: readonly AgentView[]; chats: number | null; section: AgentSection; onSaved: () => void; onRename: () => void }) {
  const href = useHref();
  const api = useHostApi();
  const go = useGo();
  const act = useAction();
  // 沒改過的欄位跟著伺服器 (重新整理、儲存後)，改過的保留
  const draft = useServerDraft(agentForm(detail), at);
  const f = draft.draft;
  const set = <K extends keyof AgentForm>(k: K) => (v: AgentForm[K]) => draft.edit({ [k]: v } as Partial<AgentForm>);
  const { environment: env, model, permission_mode: mode, compact, compact_tokens: compactTokens, context_1m: context1m, subagent_model: subagentModel, read_gate: readGate, effort } = f;
  // 畫面勾選的是可用的；存的是關掉的 (之後新增的 tool 才會預設可用)
  const usableTools = usable(f.disabled_tools);
  // 選了「其他」：值還是別名 (或空白) 時也顯示輸入框
  const [otherModel, setOtherModel] = useState(false);
  const features = useFeatures();
  const customModel = otherModel || isCustomModel(model);
  // 選了「勾選的」而還沒勾，或改成不行、全部之後：記住勾選過的 (不是要存的值)
  const [picks, setPicks] = useState<{ open: boolean; names: string[] }>(() => ({ open: false, names: formModes(f).picked }));
  const stored = formModes(f);
  const modes: ModeState = stored.scope === "picked" ? stored : { ...stored, scope: stored.scope === "none" && picks.open ? "picked" : stored.scope, picked: stored.scope === "none" && picks.open ? [] : [...picks.names.filter((n) => stored.scope === "none" || !isFar(n)), ...stored.picked] };
  const setModes = (m: ModeState) => {
    setPicks({ open: m.scope === "picked", names: m.picked });
    draft.edit(modesForm(m));
  };
  // 選了「勾選的」而還沒勾
  const [handoffOpen, setHandoffOpen] = useState(false);
  const { scope: handoffStored, picked: handoffPicked } = readTargets(splitNames(f.handoff_to));
  const handoffScope: CoordScope = handoffStored === "none" && handoffOpen ? "picked" : handoffStored;
  const handoffFar = useFarAgents(handoffPicked);
  const setHandoffScope = (v: CoordScope) => {
    setHandoffOpen(v === "picked");
    set("handoff_to")(joinList(writeTargets(v, handoffPicked)));
  };
  // 讀不到環境時為 null：不當成沒有
  const servers = envs.find((e) => e.name === env)?.mcp.map((m) => m.name) ?? null;
  const [errors, setErrors] = useState<Record<string, string | null>>({});
  /** 儲存前的確認：先是會蓋掉的別處修改，再來是放寬的項目 */
  const [ask, setAsk] = useState<{ clash: Clash[]; loosen: string[]; risks: [string, string][]; instant: boolean; wider: string[]; pending: string[]; handoff: string[]; mcp: string[]; quota: boolean; body: Record<string, unknown>; sent: AgentForm; form: AgentForm } | null>(null);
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
      act.setError(`沒有儲存：「${(reverted.getAttribute("aria-label") ?? "").replace(/ \(.*\)$/, "")}」要 ${reverted.min}–${reverted.max} 的整數，已還原為 ${reverted.value}`);
      return jump("modes", `[data-field=${reverted.closest<HTMLElement>("[data-field]")?.dataset.field}] input`);
    }
    act.setError(null);
    const m = parseModel(model);
    const local = {
      model: "error" in m ? m.error : null,
      coordinate: coordinatesOf(modes).length > MAX_COORDINATES ? `最多 ${MAX_COORDINATES} 個 Agent` : null,
      conduct: conductError(modes.conduct),
      handoff: splitNames(f.handoff_to).length > MAX_COORDINATES ? `最多 ${MAX_COORDINATES} 個 Agent` : null,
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
        mcp: mcpLoosening(server, merged.form),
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
  const note = filesNote(detail.files);
  const show = (s: AgentSection) => (section === s ? undefined : true);
  return (
    <form ref={form} className="ag-form" aria-label="Agent 設定" onSubmit={(e) => void save(e)} noValidate>
      <section id="ag-sec-basic" tabIndex={-1} className="dsec" aria-label="基本資料" hidden={show("basic")}>
        <h2 className="ag-h">基本資料</h2>
        <h3 className="ag-h3">名稱</h3>
        <div className="ag-name">
          <Txt className="mono" value={detail.name} />
          <Btn className="sm" onClick={onRename}>
            改名
          </Btn>
        </div>
        {detail.files !== undefined && (
          <>
            <h3 className="ag-h3">
              檔案放在 <InfoTip id="ag-files-help" text={FILES_HELP} label="檔案放在的說明" />
            </h3>
            <Seg label="檔案放在" value={f.files} options={FILES_OPTIONS} onChange={set("files")} />
            {f.files === "vm" && (
              <p className="frow-w ag-files-n" role="status">
                刪除或重建虛擬機時，檔案會一起刪除
              </p>
            )}
            {note !== null && (
              <p className={note.warn ? "frow-w ag-files-n" : "env-note ag-files-n"} role="status">
                <Txt value={note.text} />
              </p>
            )}
          </>
        )}
        <h3 className="ag-h3">頭像</h3>
        <LookPicker
          name={detail.name}
          look={{ icon: f.icon || null, color: f.color || null, plain: f.icon_only }}
          onChange={(v) => draft.edit({ ...("icon" in v ? { icon: v.icon ?? "" } : {}), ...("color" in v ? { color: v.color ?? "" } : {}), ...("plain" in v ? { icon_only: v.plain } : {}) })}
        />
      </section>
      <section id="ag-sec-modes" tabIndex={-1} className="ag-sec" aria-label="模式" hidden={show("modes")}>
        <h2 className="ag-h">
          模式
        </h2>
        <ModeCards name={detail.name} modes={modes} onChange={setModes} agents={agents} chats={chats} errors={errors}>
          {features.on("remote") && <RemoteCard name={detail.name} on={f.remote} onToggle={set("remote")} saved={agents.find((a) => a.name === detail.name)?.remote ?? null} />}
        </ModeCards>
      </section>
      <section id="ag-sec-run" tabIndex={-1} className="dsec" aria-label="執行" hidden={show("run")}>
        <h2 className="ag-h">執行</h2>
        <div className="ag-nums3">
          <SelectField name="environment" label="環境" value={env} options={envOptions} onChange={(v) => draft.edit({ environment: v, mcp: v === detail.environment ? joinList(detail.mcp ?? []) : "" })} />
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
          <SelectField name="permission_mode" label="Permission mode" value={mode} options={PERMISSION_MODE_OPTIONS} onChange={set("permission_mode")} help={PERMISSION_MODE_HELP} />
          {mode === "plan" && <Tip text="plan 只能提出計畫，不能改檔。開始任務前請改成其他模式" />}
          <SelectField name="effort" label="思考深度" value={effort} options={withCurrent(EFFORT_OPTIONS, effort)} onChange={set("effort")} help="越高想得越仔細，也越耗用量。主對話開 Thread 時可以另外指定。" />
          <SelectField name="subagent_model" label="Subagent 模型" value={subagentModel} options={withCurrent([{ value: "", label: "預設" }, ...SUBAGENT_MODELS.map((m) => ({ value: m, label: m }))], subagentModel)} onChange={set("subagent_model")} help="Agent 開的 subagent 用的模型。讀大量程式時，用 sonnet 或 haiku 可省大半用量。" />
          <SelectField name="pending_approvals" label={agentFieldLabel("pending_approvals")} value={f.pending_approvals} options={withCurrent(PENDING_APPROVALS_OPTIONS, f.pending_approvals)} onChange={set("pending_approvals")} help="這個 Agent 的所有對話與 Thread 合計，最多幾筆等你核准。到上限時，新的請求會被拒絕。" />
          <SelectField name="pending_per_action" label={agentFieldLabel("pending_per_action")} value={f.pending_per_action} options={withCurrent(PENDING_PER_ACTION_OPTIONS, f.pending_per_action)} onChange={set("pending_per_action")} help={"同一種操作最多幾筆等你核准，例如留言、回覆、提問。\npush、接任務與套件只算在「等待核准上限」。"} />
          <SelectField name="notify" label={agentFieldLabel("notify")} value={f.notify} options={NOTIFY_OPTIONS} onChange={set("notify")} help={"Agent 每小時最多發 10 則。\n要在「設定 → 一般」開啟 Agent 通知才會跳出來；沒開時只列在待辦。"} />
          <Field label={agentFieldLabel("confirm_later")} help={CONFIRM_LATER_HELP} htmlFor="ag-confirm-later">
            <Switch label={agentFieldLabel("confirm_later")} checked={f.confirm_later} onChange={set("confirm_later")} />
          </Field>
          <Field label={agentFieldLabel("retro")} help={RETRO_HELP} htmlFor="ag-retro">
            <Switch label={agentFieldLabel("retro")} checked={f.retro} onChange={set("retro")} />
          </Field>
          {SWITCHES.map(([k, help]) => (
            <Field key={k} label={agentFieldLabel(k)} help={help} htmlFor={`ag-${k}`}>
              <Switch label={agentFieldLabel(k)} checked={f[k]} onChange={set(k)} />
            </Field>
          ))}
          {features.on("flows") && f.coordinate && (
            <Field label={agentFieldLabel("learn_flows")} help={LEARN_FLOWS_HELP} htmlFor="ag-learn_flows">
              <Switch label={agentFieldLabel("learn_flows")} checked={f.learn_flows} onChange={set("learn_flows")} />
            </Field>
          )}
          <SelectField name="quota_resume" label={agentFieldLabel("quota_resume")} value={f.quota_resume} options={withCurrent(Object.entries(QUOTA_RESUME_LABEL).map(([value, label]) => ({ value, label })), f.quota_resume)} onChange={set("quota_resume")} help={"訂閱配額用完而中斷時，在重置後 1 分鐘接著做，同一段對話最多 3 次；或只在對話中通知。\nAgent 也可以在快用完時自己預約。在終端機開的 session 不受影響。"} />
        </div>
      </section>
      <section id="ag-sec-context" tabIndex={-1} className="dsec" aria-label="Context" hidden={show("context")}>
        <h2 className="ag-h">Context</h2>
        <div className="ag-nums3">
          <SelectField name="compact" label="自動壓縮" value={compact} options={COMPACT_OPTIONS} onChange={set("compact")} help="context 快滿時，自動壓縮對話。關閉時只能手動 /compact。" />
          <SelectField name="compact_tokens" label="壓縮的 context 容量" value={compactTokens} options={withCurrent(COMPACT_TOKENS_OPTIONS, compactTokens)} onChange={set("compact_tokens")} help={"到這個 token 數就壓縮，預設 400k。設得越大，每一輪重讀的越多，用量越高。\n關閉 1M context 時最多 200k。"} />
          <SelectField name="context_1m" label="1M context" value={context1m} options={withCurrent(CONTEXT_1M_OPTIONS, context1m)} onChange={set("context_1m")} help="關閉時，context 最多 200k。" />
          <SelectField name="read_gate" label="大檔分段讀" value={readGate} options={withCurrent(READ_GATE_OPTIONS, readGate)} onChange={set("read_gate")} help={"Agent 要整份讀超過這個大小的檔案時擋下，請它先搜尋，再讀需要的部分。\n整份讀會塞滿 context，之後每一輪都要重讀。指定行數時仍可讀整份。"} />
        </div>
      </section>
      <section id="ag-sec-tools" tabIndex={-1} className="dsec" aria-label="Tool" hidden={show("tools")}>
        <h2 className="ag-h">
          可用的內建 tool <InfoTip id="ag-tools-help" text={TOOLS_HELP} label="可用的內建 tool 的說明" />
        </h2>
        <AgentChecks label="可用的內建 tool" options={BUILTIN_TOOLS} picked={usableTools} onChange={(v) => set("disabled_tools")(disabledFrom(v))} empty="" />
        <h2 className="ag-h">
          可用的 MCP Server <InfoTip id="ag-mcp-help" text={MCP_HELP} label="可用的 MCP Server 的說明" />
        </h2>
        {servers === null && f.mcp === "" ? (
          <p className="env-note">讀不到環境的設定</p>
        ) : servers?.length === 0 && f.mcp === "" ? (
          <p className="env-note">
            環境 <Txt value={env} /> 沒有 MCP Server，<a href={href({ page: "environment", name: env, section: "mcp" })}>到環境頁新增</a>
          </p>
        ) : (
          <AgentChecks label="可用的 MCP Server" options={servers ?? []} picked={splitNames(f.mcp)} onChange={(v) => set("mcp")(joinList(v))} empty="" />
        )}
        <h2 className="ag-h">
          交接檔案 <InfoTip id="ag-handoff-help" text={HANDOFF_HELP} label="交接檔案的說明" />
        </h2>
        <Seg label="另外可以交接檔案給" value={handoffScope} options={SCOPE_OPTIONS} onChange={setHandoffScope} />
        {(handoffScope === "picked" || (handoffScope === "all" && handoffFar.length > 0)) && (
          <div data-field="handoff_to">
            <AgentChecks label={handoffScope === "all" ? "另外可以交接檔案給的其他主機的 Agent" : "另外可以交接檔案給的 Agent"} options={[...(handoffScope === "all" ? [] : coordinateOptions(agents, detail.name)), ...handoffFar]} picked={handoffPicked} onChange={(v) => (setHandoffOpen(handoffScope === "picked"), set("handoff_to")(joinList(writeTargets(handoffScope, v))))} empty="沒有其他 Agent" />
          </div>
        )}
        {errors.handoff && (
          <span className="field-e" role="alert">
            <Txt value={errors.handoff} />
          </span>
        )}
      </section>
      {draft.conflicts.length > 0 && <StaleNote what={draft.conflicts.map(agentFieldLabel).join("、")} onReset={() => (setOtherModel(false), draft.reset())} />}
      {/* 有未儲存的變更時固定在畫面底部 (基本資料、模式、執行、Context、Tool 都由這裡儲存) */}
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
        message={ask && ask.clash.length === 0 && loosens(ask) ? [ask.loosen.length > 0 && `放寬 ${detail.name} 的工作模式：${ask.loosen.join("、")}`, ask.wider.length > 0 && `把 ${detail.name} 換到較寬的環境 ${ask.form.environment}`, ask.pending.length > 0 && `提高 ${detail.name} 等待中的核准上限`, ask.handoff.length > 0 && `讓 ${detail.name} 把檔案交給 ${ask.handoff.join("、")}`, ask.mcp.length > 0 && `讓 ${detail.name} 使用 MCP Server ${ask.mcp.join("、")}`, ask.quota && `讓 ${detail.name} 在配額重置後自動續跑`].filter(Boolean).join("；") : null}
        facts={[
          ...(ask && ask.wider.length > 0 ? [["多了", <Txt className="mono" value={ask.wider.join("；")} />] as const] : []),
          ...(ask && ask.pending.length > 0 ? [["上限", ask.pending.join("；")] as const, ["影響", "這個 Agent 可以同時送出更多請求，重要的可能較難看到"] as const] : []),
          ...(ask && ask.handoff.length > 0 ? [["交接檔案", "對方可能讀到帶提示注入的內容；對方的環境白名單較寬時，資料可能從那邊送出"] as const] : []),
          ...(ask && ask.mcp.length > 0 ? [["MCP Server", "Agent 會把工作內容送到這個服務；它回傳的內容可能誘導 Agent"] as const] : []),
          ...(ask ? ask.risks : []),
          ...(ask && ask.quota ? [["影響", "配額重置後，uran 會自己替這個 Agent 開回合，接著做被中斷的工作"] as const] : []),
          ...(ask && ask.loosen.length > 0 ? LOOSEN_FACTS : []),
        ]}
        title={!ask || ask.loosen.length > 0 ? "放寬工作模式" : ask.wider.length > 0 ? "換到較寬的環境" : ask.pending.length > 0 ? "提高等待中的核准上限" : ask.handoff.length > 0 ? "允許交接檔案" : ask.mcp.length > 0 ? "允許使用 MCP Server" : "配額重置後自動續跑"}
        confirmLabel="儲存"
        onCancel={() => setAsk(null)}
        onConfirm={() => {
          // 立即生效不能取消：再確認一次
          if (ask?.instant) return setAsk({ ...ask, loosen: [], wider: [], pending: [], handoff: [], mcp: [], quota: false });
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

/** 有要先確認的放寬 (工作模式、較寬的環境、等待中的核准上限、交接檔案、MCP Server) */
const loosens = (x: { loosen: string[]; wider: string[]; pending: string[]; handoff: string[]; mcp: string[]; quota: boolean }) => x.loosen.length + x.wider.length + x.pending.length + x.handoff.length + x.mcp.length > 0 || x.quota;

/** effort 的選項：空字串為 Claude Code 的預設 */
const EFFORT_OPTIONS = [{ value: "", label: "預設 (Claude Code)" }, ...EFFORTS.map((e) => ({ value: e, label: e }))];

const FILE_TEXT: Record<AgentFileKind, { title: string; note: string; button: string }> = {
  memory: { title: "CLAUDE.md", note: "在這個 Agent 的 workspace 內，Agent 自己也可能修改。", button: "儲存 CLAUDE.md" },
  settings: { title: "Tool 權限", note: "只接受 permissions 的 allow、ask、deny。\n任務執行時，ask 會在對話中詢問你。", button: "儲存 Tool 權限" },
};

/** core 沒有讀入 CLAUDE.md 時回傳的說明 (core 的 `MEMORY_NOT_LOADED`；以它開頭的內容不能存檔) → 原因；是檔案內容時為 null */
export function notLoaded(text: string): string | null {
  if (!text.startsWith("\uFFFD uran: CLAUDE.md is not loaded")) return null;
  if (text.includes(" is locked by a decoy file ")) return "環境因誘餌檔被碰到而鎖住";
  return text.includes(" is not running.") ? "環境的容器沒在執行" : "無法確認環境的容器是否在執行";
}

/** Agent 的 CLAUDE.md 或 Tool 權限 (整個檔案)；`loaded` 是讀到這份內容的那次讀取 (每次重新讀取都是新的物件)，`loadedAt` 是它開始讀取的時間 */
/** 超過這麼多字時提醒整理：每個 session 都會讀全部 (同 core 的 LONG_LESSONS) */
const LONG_LESSONS = 4000;
const LESSONS_HELP = "Agent 從不順的回合學到、你核准過的作法。這個 Agent 的每個新 session 都會讀到。";

/** 接在說明的第二行 */
const TIDY_HELP = "整理到 CLAUDE.md：開一段新對話，請 Agent 合併重複的檢討並寫進 CLAUDE.md。你看過差異、核准後才會改。";

/** 核准過的檢討：檢視、移除與整理到 CLAUDE.md (`tidy`：自我檢討開著才可以)；一則都沒有時不顯示 */
function AgentLessons({ name, lessons, tidy, onRemoved }: { name: string; lessons: readonly LessonView[]; tidy: boolean; onRemoved: () => void }) {
  const api = useHostApi();
  const act = useAction();
  const [asking, setAsking] = useState<LessonView | null>(null);
  const openStarted = useOpenStarted();
  const mounted = useMounted();
  const [starting, setStarting] = useState(false);
  if (lessons.length === 0) return null;
  const startTidy = () => {
    setStarting(true);
    void act
      .run(async () => {
        const r = await api<ChatStarted>("/api/chats/start", { method: "POST", body: { agent: name, text: TIDY_PROMPT } });
        openStarted(r.id, mounted());
      })
      .then(() => setStarting(false));
  };
  const size = lessons.reduce((n, l) => n + [...l.lesson].length, 0);
  return (
    <section className="dsec" aria-label="自我檢討">
      <h2 className="ag-h">
        自我檢討 <span className="ag-h-n">{lessons.length}</span> <InfoTip id="ag-lessons-help" text={tidy ? `${LESSONS_HELP}\n${TIDY_HELP}` : LESSONS_HELP} label="自我檢討的說明" />
        {tidy && (
          <>
            <span className="sp" />
            <Btn className="sm" busy={starting} disabled={act.busy} onClick={startTidy}>
              整理到 CLAUDE.md
            </Btn>
          </>
        )}
      </h2>
      {size > LONG_LESSONS && (
        <p className="ag-lessons-long" role="note">
          共 {size.toLocaleString("en-US")} 個字，每個 session 都會讀：建議移除用不到的{tidy && "，或整理到 CLAUDE.md"}
        </p>
      )}
      {act.error && <InlineError error={act.error} />}
      <ul className="ag-lessons">
        {lessons.map((l) => (
          <li key={l.id}>
            <div>
              <RefText value={l.lesson} />
              <span className="dim">
                原因：<RefText value={l.reason} />
              </span>
            </div>
            <button type="button" className="icon-btn" aria-label={`移除 ${clean(l.lesson)}`} title="移除" disabled={act.busy} onClick={() => setAsking(l)}>
              <Icon name="x" />
            </button>
          </li>
        ))}
      </ul>
      <Confirm
        message={asking && clean(asking.lesson)}
        facts={[["移除後", "新的 session 不會再讀到，無法復原"]]}
        title="移除這則檢討"
        confirmLabel="移除"
        danger
        onCancel={() => setAsking(null)}
        onConfirm={() => {
          const id = asking!.id;
          setAsking(null);
          void act.run(async () => {
            await api("/api/agents/lesson-remove", { method: "POST", body: { name, id } });
            onRemoved();
          });
        }}
      />
    </section>
  );
}

function AgentFile({ name, file, text, base, loaded, loadedAt, onSaved }: { name: string; file: AgentFileKind; text: string; base: string; loaded: object; loadedAt: number; onSaved: () => void }) {
  const api = useHostApi();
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
            沒有讀入 CLAUDE.md：{missing} <InfoTip id="ag-file-missing" text="這個 Agent 開始 session 後，按「重新整理」就能編輯。" label="沒有讀入的說明" />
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

/** 用量：與用量分析頁相同的畫面，只看這個 Agent；hook 沒有回報時警示 */
function AgentUsageSection({ agent, usage, init = AGENT_USAGE_QUERY, from, refresh }: { agent: string; usage: HookUsage; init?: UsageQuery; from?: object; refresh: number }) {
  const host = useHost();
  const href = useHref();
  const [f, set] = useUrlFilter(from, init, (f) => href({ page: "agent", name: agent, section: "usage", usage: f }));
  return (
    <section id="ag-sec-usage" tabIndex={-1} className="ag-use" aria-label="用量">
      {usage.hook_warning && (
        <p className="ag-warn" role="alert">
          近 24 小時的任務沒有回報用量：hook 可能被公司的設定停用。
        </p>
      )}
      {/* 只看這一台的：同名的 Agent 在其他主機是另一個 */}
      <HostScope host={host} solo>
        <UsageStats f={f} set={set} only={{ agent, refresh, note: usage.last_ms !== null && <span className="ag-h-n">最後回報 {formatMs(usage.last_ms)}</span> }} />
      </HostScope>
    </section>
  );
}

/** Agent 的詳細頁 (#/agents/<名稱>[?section=<區塊>[&<篩選>]])：左側選單切換區塊 (模式、執行、Context、Tool、Tool 權限、CLAUDE.md、記憶、用量、對話、Repository、程序) */
export function AgentPage({ name, section: asked, usage: usageInit, q = "", from }: { name: string; section?: AgentSection; usage?: UsageQuery; q?: string; from?: object }) {
  const api = useHostApi();
  const href = useHref();
  const go = useGo();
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
  // 程序：有資料時才出現在選單；沒有時回到基本資料
  const items = agentMenu(name, agentUsage !== undefined, href);
  const section: AgentSection = items.some((i) => i.key === asked) ? asked! : "basic";
  const [refreshed, setRefreshed] = useState(0);
  const refresh = () => {
    setRefreshed((n) => n + 1);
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
      <DetailTitle parent="設定" parentHref={href({ page: "settings", section: "general" })} more={[{ label: "管理 Agent", href: href({ page: "agents" }) }]} title={<Txt value={name} />} />
      <CmdBar>
        <Cmd icon="chat" label="新對話" onClick={() => go({ page: "newChat", agent: name })} disabled={!view?.configured} />
        <RemoteMenu agent={name} word onChanged={detail.reload} />
        <Cmd icon="x" label="刪除 Agent" danger onClick={() => setAsking(true)} disabled={!d || act.busy} />
        <CmdSep />
        <Cmd icon="refresh" label="重新整理" onClick={refresh} busy={refreshing} />
      </CmdBar>
      <MessageBar error={act.error ?? (d && detail.error)} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <div className="side">
        <SubNav label="Agent 的區塊" current={section} items={items} />
        <div className="side-main">
          <div className="detail">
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
                  {d.model && <span className="dim"> · {clean(d.model)}</span>}
                </span>
              </p>
            )}
            {detail.initial && <Waiting text="讀取 Agent 中" />}
            {!d && !detail.initial && detail.error !== null && <LoadFailed error={detail.error} onRetry={detail.reload} />}
            {d && (
              <AgentSettings
                detail={d}
                at={detail.at}
                envs={envs.data ?? []}
                agents={list.data ?? []}
                chats={chats.data ? myChats.length : null}
                section={section}
                onRename={() => setRenaming(true)}
                onSaved={() => {
                  detail.reload();
                  list.reload();
                  overview.reload();
                }}
              />
            )}
            {/* 編輯器一直掛著、只隱藏沒在看的：切換區塊不丟掉未儲存的草稿 */}
            {d && (
              <div id="ag-sec-permissions" tabIndex={-1} className="ag-files" hidden={section !== "permissions"}>
                <AgentFile name={name} file="settings" text={d.settings} base={d.settings_sha256} loaded={d} loadedAt={detail.at} onSaved={detail.reload} />
              </div>
            )}
            {d && (
              <div id="ag-sec-claude" tabIndex={-1} className="ag-files" hidden={section !== "claude"}>
                <AgentFile name={name} file="memory" text={d.memory} base={d.memory_sha256} loaded={d} loadedAt={detail.at} onSaved={detail.reload} />
                <AgentLessons name={name} lessons={d.lessons ?? []} tidy={d.retro ?? true} onRemoved={detail.reload} />
              </div>
            )}
            {d && (
              <div id="ag-sec-memory" tabIndex={-1} className="ag-files" hidden={section !== "memory"}>
                <AgentMemory agent={name} active={section === "memory"} refresh={refreshed} />
              </div>
            )}
            {d && section === "usage" && <AgentUsageSection agent={name} usage={d.usage} init={usageInit} from={from} refresh={refreshed} />}
            {section === "chats" && <AgentChats agent={name} init={q} from={from} count={<span className="ag-h-n">{chats.data ? myChats.length : "—"}</span>} />}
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
          ["保留", d?.files?.now === "vm" ? "虛擬機裡的檔案；搬回 Mac：uran agent " + name + " --files mac" : "workspace 的資料夾與其中的 CLAUDE.md"],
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
  basic: "基本資料",
  modes: "模式",
  run: "執行",
  context: "Context",
  tools: "Tool",
  permissions: "Tool 權限",
  claude: "CLAUDE.md",
  memory: "記憶",
  usage: "用量",
  chats: "對話",
  repos: "Repository",
  procs: "程序",
};

/** Agent 頁左側選單的項目：程序只在有資料時出現 */
export function agentMenu(name: string, procs: boolean, href: Href = localLink): { key: AgentSection; label: string; href: string }[] {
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
const NEW_AGENT_HELP = "模型與權限先用預設值，建立後在 Agent 頁修改。";
/** 新增 Agent：名稱、環境。其他設定在 Agent 頁 */
function NewAgentDialog({ open, envs, agents, onClose, onCreated }: { open: boolean; envs: EnvironmentView[]; agents: readonly AgentView[]; onClose: () => void; /** closed：送出中已關閉對話框 (不換頁) */ onCreated: (name: string, closed: boolean) => void }) {
  const api = useHostApi();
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
  const href = useHref();
  const go = useGo();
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
                      <AgentAvatar name={a.name} size="sm" />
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
                        <Tip tone="info" text="結束它的 session，並在任務面板按「釋放任務」後，就不再列出" />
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
        <DetailTitle parent="設定" parentHref={href({ page: "settings", section: "general" })} title="管理 Agent" />
        <SettingsSide current="agents">
        <CmdBar>
          <Cmd icon="add" label="新增 Agent" disabled={useReadOnly()} onClick={() => setAdding(true)} />
          <CmdSep />
          <Cmd icon="refresh" label="重新整理" onClick={refresh} busy={refreshing} />
        </CmdBar>
        <MessageBar error={action.error ?? (data && (error ?? auto.error))} notice={action.notice} onClose={action.error ? () => action.setError(null) : undefined} />
        <div className="page-body">
            {!data && error !== null && <LoadFailed error={error} onRetry={refresh} />}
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
                  <Tip tone="info" text="結束它的 session，並在任務面板按「釋放任務」後，就不再列出" />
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

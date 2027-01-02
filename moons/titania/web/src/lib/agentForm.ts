// Agent 設定表單的值 (Agent 頁)：每個欄位都是字串、數字或布林，可以逐欄與伺服器比對 (lib/serverDraft)；清單排序後以逗號相接。

import type { AgentDetail, Conduct, FilesView } from "../api/types";
import { AGENT_COLOR_LABEL, AGENT_ICON_LABEL } from "./agentColor";
import { parsePermissionMode } from "./agentModel";
import { BUILTIN_TOOLS } from "./builtinTools";
import { addedTargets, readTargets } from "./coordinate";
import { ALL_AGENTS, APPROVE_MODEL_LABEL, approveLabel, CONDUCT_KEYS, coordinatesOf, modeFields, modeState, perTurnLabel, type ModeState } from "./modes";
import { conflicts, rebase, type ServerDraft } from "./serverDraft";

/** 空字串一律為預設 */
export interface AgentForm extends Conduct {
  environment: string;
  model: string;
  permission_mode: string;
  /** 頭像的圖示；空字串為名稱的第一個字 */
  icon: string;
  /** 頭像的顏色；空字串為由名稱決定 */
  color: string;
  /** 頭像只有圖示、沒有底色 */
  icon_only: boolean;
  /** 自動壓縮 (選單的值) */
  compact: string;
  /** 自動壓縮的 context 容量 */
  compact_tokens: string;
  /** "false" 關閉 1M context */
  context_1m: string;
  subagent_model: string;
  read_gate: string;
  /** 等待中的核准上限 (全部、同一種操作) */
  pending_approvals: string;
  pending_per_action: string;
  /** "false" 不能發瀏覽器通知 */
  notify: string;
  /** 可以記下待追認 */
  confirm_later: boolean;
  /** 不順的回合後提出檢討 */
  retro: boolean;
  /** 自己調設定、提議改設定、起草 uran 的 Issue、內建的 uran Skill */
  tune_self: boolean;
  propose_setting: boolean;
  draft_issue: boolean;
  request_learn_mode: boolean;
  uran_skill: boolean;
  browse: boolean;
  learn_flows: boolean;
  /** 配額用完後：空字串為預設 (auto) */
  quota_resume: string;
  /** 檔案放在 `mac` 或 `vm`；空字串為不能選 */
  files: string;
  /** 遠端控制 */
  remote: boolean;
  effort: string;
  /** 關掉的內建 tool */
  disabled_tools: string;
  /** 可以把檔案交給的 Agent：`*` 為全部，空字串為不行 */
  handoff_to: string;
  /** 可以使用的 MCP Server (所在環境的) */
  mcp: string;
  coordinate: boolean;
  tasks: boolean;
  /** 可指揮的 Agent：`*` 為全部，空字串為不行 */
  coordinates: string;
  depth: number;
  parallel: number;
  approves: string;
}

const str = (v: number | boolean | string | null | undefined) => (v == null ? "" : String(v));
export const joinList = (v: readonly string[]) => [...v].sort().join(",");
export const splitNames = (v: string) => (v === "" ? [] : v.split(","));

/** 模式的狀態 → 表單的欄位 */
export function modesForm(m: ModeState): Pick<AgentForm, "coordinate" | "tasks" | "coordinates" | "depth" | "parallel" | "approves" | keyof Conduct> {
  return { coordinate: m.coordinate, tasks: m.tasks, coordinates: joinList(coordinatesOf(m)), depth: m.depth, parallel: m.parallel, approves: joinList(m.approves), ...m.conduct };
}

/** 表單的欄位 → 模式的狀態 */
export function formModes(f: AgentForm): ModeState {
  return { coordinate: f.coordinate, tasks: f.tasks, ...readTargets(splitNames(f.coordinates)), depth: f.depth, parallel: f.parallel, approves: splitNames(f.approves), conduct: Object.fromEntries(CONDUCT_KEYS.map((k) => [k, f[k]])) as unknown as Conduct };
}

export function agentForm(d: AgentDetail): AgentForm {
  return {
    environment: d.environment,
    model: d.model ?? "",
    permission_mode: d.permission_mode ?? "",
    icon: d.icon ?? "",
    color: d.color ?? "",
    icon_only: d.icon_only ?? false,
    compact: str(d.compact),
    compact_tokens: str(d.compact_tokens),
    context_1m: str(d.context_1m),
    subagent_model: str(d.subagent_model),
    read_gate: str(d.read_gate),
    pending_approvals: str(d.pending_approvals),
    pending_per_action: str(d.pending_per_action),
    notify: d.notify === false ? "false" : "",
    confirm_later: d.confirm_later ?? true,
    retro: d.retro ?? true,
    tune_self: d.tune_self ?? true,
    propose_setting: d.propose_setting ?? true,
    draft_issue: d.draft_issue ?? true,
    request_learn_mode: d.request_learn_mode ?? true,
    uran_skill: d.uran_skill ?? true,
    browse: d.browse ?? true,
    learn_flows: d.learn_flows ?? true,
    quota_resume: str(d.quota_resume),
    files: str(d.files?.want),
    remote: d.remote ?? false,
    effort: str(d.effort),
    disabled_tools: joinList(d.disabled_tools ?? []),
    handoff_to: joinList(d.handoff_to ?? []),
    mcp: joinList(d.mcp ?? []),
    ...modesForm(modeState(d)),
  };
}

/** 等待中的核准上限的預設值 (core 的 `DEFAULT_PENDING_*`) */
export const PENDING_DEFAULTS = { pending_approvals: 20, pending_per_action: 3 } as const;

/** 等待中的核准上限中提高的項目 (放寬，存檔前確認) */
export function pendingLoosening(before: AgentForm, after: AgentForm): string[] {
  const keys = ["pending_approvals", "pending_per_action"] as const;
  const of = (f: AgentForm, k: (typeof keys)[number]) => num(f[k]) ?? PENDING_DEFAULTS[k];
  return keys.filter((k) => of(after, k) > of(before, k)).map((k) => `${agentFieldLabel(k)} ${of(before, k)} → ${of(after, k)} 筆`);
}

/** 多了可以交接檔案的對象 (放寬，存檔前確認) */
export function handoffLoosening(before: AgentForm, after: AgentForm): string[] {
  return addedTargets(splitNames(before.handoff_to), splitNames(after.handoff_to)).map((n) => (n === ALL_AGENTS ? "全部 Agent" : n));
}

/** 多了可以使用的 MCP Server (放寬，存檔前確認)；換了環境時，同名的是另一個 */
export function mcpLoosening(before: AgentForm, after: AgentForm): string[] {
  const had = before.environment === after.environment ? splitNames(before.mcp) : [];
  return splitNames(after.mcp).filter((n) => !had.includes(n));
}

/** 改成配額重置後自動續跑 (core 會自己開回合) 是放寬；空字串 (省略) 為 auto，其他不認得的值 core 當 notify */
export function quotaResumeLoosens(before: AgentForm, after: AgentForm): boolean {
  const auto = (v: string) => v === "" || v === "auto";
  return !auto(before.quota_resume) && auto(after.quota_resume);
}

const num = (v: string) => (v === "" ? null : Number(v));

/** 關掉的內建 tool → 可用的 (畫面勾選的)；`disabledFrom` 反過來 */
export function usable(disabled: string): string[] {
  const off = splitNames(disabled);
  return BUILTIN_TOOLS.filter((t) => !off.includes(t));
}

export const disabledFrom = (picked: readonly string[]): string => joinList(BUILTIN_TOOLS.filter((t) => !picked.includes(t)));

/** 存檔的 body：每個欄位都送 (core 會寫入每一個)；modes、thread_depth、approves、conduct、effort、交接的對象、MCP Server、等待中的核准上限、confirm_later、頭像的顏色與樣式、remote 改過才送 (舊版 core 不認得) */
export function agentBody(fresh: AgentDetail, f: AgentForm): Record<string, unknown> {
  const off = splitNames(f.disabled_tools);
  return {
    name: fresh.name,
    environment: f.environment,
    model: f.model || null,
    permission_mode: parsePermissionMode(f.permission_mode),
    icon: f.icon || null,
    compact: num(f.compact),
    compact_tokens: num(f.compact_tokens),
    context_1m: f.context_1m === "" ? null : f.context_1m === "true",
    subagent_model: f.subagent_model || null,
    read_gate: num(f.read_gate),
    disabled_tools: BUILTIN_TOOLS.filter((t) => off.includes(t)),
    ...modeFields(modeState(fresh), formModes(f)),
    ...(f.handoff_to === joinList(fresh.handoff_to ?? []) ? {} : { handoff_to: splitNames(f.handoff_to) }),
    // 換環境時 core 會清掉勾選：有勾的一定要送
    ...(f.mcp === joinList(fresh.mcp ?? []) && (f.environment === fresh.environment || f.mcp === "") ? {} : { mcp: splitNames(f.mcp) }),
    ...(f.effort === str(fresh.effort) ? {} : { effort: f.effort || null }),
    ...(f.pending_approvals === str(fresh.pending_approvals) ? {} : { pending_approvals: num(f.pending_approvals) }),
    ...(f.pending_per_action === str(fresh.pending_per_action) ? {} : { pending_per_action: num(f.pending_per_action) }),
    ...(f.notify === agentForm(fresh).notify ? {} : { notify: f.notify === "false" ? false : null }),
    ...(f.confirm_later === (fresh.confirm_later ?? true) ? {} : { confirm_later: f.confirm_later }),
    ...(f.retro === (fresh.retro ?? true) ? {} : { retro: f.retro }),
    ...(f.tune_self === (fresh.tune_self ?? true) ? {} : { tune_self: f.tune_self }),
    ...(f.propose_setting === (fresh.propose_setting ?? true) ? {} : { propose_setting: f.propose_setting }),
    ...(f.draft_issue === (fresh.draft_issue ?? true) ? {} : { draft_issue: f.draft_issue }),
    ...(f.request_learn_mode === (fresh.request_learn_mode ?? true) ? {} : { request_learn_mode: f.request_learn_mode }),
    ...(f.uran_skill === (fresh.uran_skill ?? true) ? {} : { uran_skill: f.uran_skill }),
    ...(f.browse === (fresh.browse ?? true) ? {} : { browse: f.browse }),
    ...(f.learn_flows === (fresh.learn_flows ?? true) ? {} : { learn_flows: f.learn_flows }),
    ...(f.color === str(fresh.color) ? {} : { color: f.color || null }),
    ...(f.icon_only === (fresh.icon_only ?? false) ? {} : { icon_only: f.icon_only }),
    ...(f.quota_resume === str(fresh.quota_resume) ? {} : { quota_resume: f.quota_resume || null }),
    ...(f.files === str(fresh.files?.want) ? {} : { files: f.files }),
    ...(f.remote === (fresh.remote ?? false) ? {} : { remote: f.remote }),
  };
}

/** 存檔前以重讀的內容比對：沒改過的欄位用伺服器的值，兩邊都改過的列為衝突 (值為你的) */
export function mergeAgent(s: ServerDraft<AgentForm>, fresh: AgentDetail): { form: AgentForm; clash: (keyof AgentForm)[] } {
  const server = agentForm(fresh);
  return { form: rebase(s, server).draft, clash: conflicts(s, server) };
}

const FIELD_LABEL: Record<keyof AgentForm, string> = {
  environment: "環境",
  model: "模型",
  permission_mode: "Permission mode",
  icon: "頭像的圖示",
  color: "頭像的顏色",
  icon_only: "頭像的樣式",
  compact: "自動壓縮",
  compact_tokens: "壓縮的 context 容量",
  context_1m: "1M context",
  subagent_model: "Subagent 模型",
  read_gate: "大檔分段讀",
  pending_approvals: "等待核准上限",
  pending_per_action: "同一種操作上限",
  notify: "瀏覽器通知",
  confirm_later: "記下待追認",
  retro: "自我檢討",
  tune_self: "自己調設定",
  propose_setting: "提議改設定",
  draft_issue: "起草 uran 的 Issue",
  request_learn_mode: "申請學習模式",
  uran_skill: "uran 使用說明",
  browse: "用瀏覽器查資料",
  learn_flows: "從對話學流程",
  quota_resume: "配額用完後",
  files: "檔案放在",
  remote: "遠端控制",
  effort: "思考深度",
  disabled_tools: "可用的內建 tool",
  handoff_to: "另外可以交接檔案給",
  mcp: "可用的 MCP Server",
  coordinate: "指揮",
  tasks: "任務佇列",
  coordinates: "可指揮的 Agent",
  depth: "最多幾層",
  parallel: "同時執行",
  approves: "代你核准",
  max_threads: "每段對話未封存的 Thread",
  max_active: "每段對話同時進行",
  max_tree: "所有層合計同時進行",
  wakes_per_hour: "每小時喚醒主對話",
  approve_model: "可代核准的模型",
  approve_delay: "代核准的等待",
  approve_per_turn: "主對話每回合代核准",
  approve_nested: "Thread 也能代核准",
  peers: "Thread 互傳訊息",
};
export const agentFieldLabel = (k: keyof AgentForm): string => FIELD_LABEL[k];

/** 配額用完後的選項 (空字串為預設 auto) */
export const QUOTA_RESUME_LABEL: Record<string, string> = { "": "預設 (重置後自動續跑)", auto: "重置後自動續跑", notify: "只通知", off: "不處理" };

/** 檔案放在哪裡 */
export const FILES_LABEL = { mac: "Mac", vm: "虛擬機" } as const;

/** 存檔後還沒搬，或沒搬成 */
export function filesNote(v: FilesView | undefined): { text: string; warn: boolean } | null {
  if (v === undefined || v.want === v.now) return null;
  const here = `檔案還在${v.now === "vm" ? "虛擬機" : " Mac"}`;
  return v.problem ? { text: `${here}，上次沒搬成：${v.problem}`, warn: true } : { text: `${here}，下次重新啟動 uran 時搬移`, warn: false };
}

/** 沒選圖示、沒選顏色 */
export const INITIAL_LABEL = "名稱的第一個字";
export const AUTO_COLOR_LABEL = "自動 (依名稱)";

/** 衝突時列出的值 */
export function agentFieldText(k: keyof AgentForm, f: AgentForm): string {
  const v = f[k];
  if (k === "icon_only") return v ? "只有圖示" : "圓框";
  if (k === "icon") return v === "" ? INITIAL_LABEL : ((AGENT_ICON_LABEL as Record<string, string>)[String(v)] ?? String(v));
  if (k === "color") return v === "" ? AUTO_COLOR_LABEL : ((AGENT_COLOR_LABEL as Record<string, string>)[String(v)] ?? String(v));
  if (typeof v === "boolean") return v ? "開" : "關";
  if (k === "coordinates" || k === "handoff_to") return v === "" ? "不行" : splitNames(String(v)).map((n) => (n === ALL_AGENTS ? "全部" : n)).join("、");
  if (k === "mcp") return v === "" ? "沒有" : splitNames(String(v)).join("、");
  if (k === "approves") return v === "" ? "沒有" : splitNames(String(v)).map(approveLabel).join("、");
  if (k === "approve_model") return APPROVE_MODEL_LABEL[String(v)] ?? String(v);
  if (k === "approve_delay") return `${v} 秒`;
  if (k === "approve_per_turn") return perTurnLabel(Number(v));
  if (k === "disabled_tools") return v === "" ? "全部" : `除了 ${splitNames(String(v)).join("、")} 都可用`;
  if (k === "compact") return v === "0" ? "關閉" : v === "" ? "開啟" : String(v);
  if ((k === "context_1m" || k === "notify") && v === "false") return "關閉";
  if (k === "files") return FILES_LABEL[v as keyof typeof FILES_LABEL] ?? "預設";
  if (k === "quota_resume") return QUOTA_RESUME_LABEL[String(v)] ?? String(v);
  return v === "" ? "預設" : String(v);
}

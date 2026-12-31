// Agent 的工作模式 (docs/web/screens.md#agent-的頁面)：對話 (固定開)、指揮、任務佇列。
// Agent 頁的模式卡片與「設定 → 工作模式」的表共用：讀出目前的狀態、算出要送的欄位與放寬的項目。
// modes、thread_depth、approves、effort 只在使用者改過時才送 (省略時 core 保留原值)。

import type { AgentDetail, AgentView, Conduct } from "../api/types";
import { addedTargets, readTargets, type Scope, writeTargets } from "./coordinate";
import type { Feature } from "./features";

/** 指揮其他 Agent 的範圍：不行、勾選的、全部 */
export type CoordScope = Scope;

/** Thread 最多幾層 (core 的上限) */
export const MAX_DEPTH = 3;

/** `coordinates` 的「全部」 */
export const ALL_AGENTS = "*";

/** 主對話可以代你核准的請求 (core 的 `APPROVABLE`) 與顯示名稱 */
export const APPROVABLE: readonly { value: string; label: string; group: ApproveGroup }[] = [
  { value: "comment", label: "留言", group: "gitlab" },
  { value: "push", label: "改 CI 檔", group: "push" },
  { value: "create_mr", label: "開 MR", group: "gitlab" },
  { value: "issue_update", label: "更新 Issue", group: "gitlab" },
  { value: "mr_update", label: "更新 MR", group: "gitlab" },
  { value: "clone", label: "Clone", group: "gitlab" },
  { value: "claim", label: "接手任務", group: "other" },
  { value: "transfer", label: "轉移任務", group: "other" },
  { value: "forward", label: "轉送 port", group: "other" },
  { value: "push_ask", label: "設定為每次詢問", group: "push" },
  { value: "push_initial", label: "空專案第一次", group: "push" },
  { value: "push_large", label: "大量變更", group: "push" },
  { value: "push_foreign", label: "別人的分支", group: "push" },
  { value: "push_force", label: "Force push", group: "push" },
  { value: "mr_approve", label: "MR 的 approve", group: "gitlab" },
  { value: "mr_merge", label: "合併 MR", group: "gitlab" },
  { value: "comment_any", label: "任意 MR／Issue 留言", group: "gitlab" },
  { value: "label_any", label: "改 MR／Issue 的 label", group: "gitlab" },
  { value: "read_mr", label: "讀範圍外的 MR", group: "gitlab" },
  { value: "related_mrs", label: "一併處理 MR", group: "gitlab" },
  { value: "reply", label: "以 bot 回覆", group: "gitlab" },
  { value: "package", label: "套件", group: "other" },
  { value: "ask", label: "請求同意", group: "other" },
  { value: "bash", label: "Bash", group: "prompt" },
  { value: "edit", label: "Edit 與 Write", group: "prompt" },
  { value: "web", label: "網頁", group: "prompt" },
  { value: "mcp", label: "MCP tool", group: "prompt" },
  { value: "tool", label: "其他 tool", group: "prompt" },
  { value: "claude_files", label: "改 Claude 設定", group: "prompt" },
];
export type ApproveGroup = "gitlab" | "push" | "other" | "prompt";
export const APPROVE_GROUPS: readonly { value: ApproveGroup; label: string }[] = [
  { value: "gitlab", label: "GitLab" },
  { value: "push", label: "Push" },
  { value: "other", label: "其他" },
  { value: "prompt", label: "權限詢問" },
];
/** GitHub 也用同一個名稱請求核准的 */
const SHARED = ["create_mr", "clone"];
/** 代你核准的分組與其中的請求；沒開 GitLab、GitHub 時用不到的不列 (勾選過的仍保留) */
export function approveGroups(on: (f: Feature) => boolean): { value: ApproveGroup; label: string; items: typeof APPROVABLE }[] {
  const lab = on("gitlab");
  const hub = on("github");
  return APPROVE_GROUPS.flatMap((g) => {
    const items = APPROVABLE.filter((a) => a.group === g.value);
    if (lab || (g.value !== "gitlab" && g.value !== "push")) return [{ ...g, items }];
    if (!hub) return [];
    return [g.value === "push" ? { ...g, items } : { ...g, label: "GitHub", items: items.filter((a) => SHARED.includes(a.value)) }];
  });
}
/** 勾選後要特別說明的後果 (放寬確認時列出) */
const APPROVE_RISK: Record<string, string> = {
  push_foreign: "會改到別人的分支",
  push_force: "遠端的 commit 會被覆蓋；也能以 Bash 刪除遠端分支",
  mr_approve: "MR 可能因此達到合併條件",
  mr_merge: "合併後收不回，只能另外 revert",
  comment_any: "其他人看得到，發出後收不回通知",
  label_any: "加上觸發 label 可能讓 bot 開始新任務",
  reply: "以 bot 的身份發給其他人",
  package: "套件的程式會在沙箱內執行；也能以 Bash 臨時換套件來源，不經過 uran 的套件代理",
  bash: "Thread 的指令不再等你看過，Bash 也能改到 Claude 設定",
  claude_files: "Thread 可能改掉自己之後要遵守的規則",
};
/** 整數設定的範圍 (core 的 `Conduct::check`) */
export const CONDUCT_RANGE = {
  max_threads: [1, 100],
  max_active: [1, 16],
  max_tree: [1, 32],
  wakes_per_hour: [1, 120],
  approve_delay: [0, 300],
} as const;
export const DEFAULT_CONDUCT: Conduct = { max_threads: 20, max_active: 4, max_tree: 8, wakes_per_hour: 60, approve_model: "opus", approve_delay: 0, approve_per_turn: 0, approve_nested: false, peers: false };
/** 一個回合最多代核准幾筆 (`approve_per_turn`)；0 為不限 */
export const perTurnLabel = (n: number): string => (n === 0 ? "不限" : `${n} 筆`);
export const PER_TURN_OPTIONS = [0, 1, 5, 10, 20, 50] as const;
/** 整棵樹超過這個數量時提醒記憶體 */
export const TREE_MEMORY_HINT = 8;
export const APPROVE_MODEL_LABEL: Record<string, string> = { opus: "Opus 與 Fable", any: "任何模型" };
/** 預設不勾選的 (proto 的 `APPROVES_OFF`)；`approves` 省略時其他的都開 */
const APPROVES_OFF = ["push_force", "mr_merge", "label_any", "package", "claude_files"];
export const DEFAULT_APPROVES = APPROVABLE.map((a) => a.value).filter((v) => !APPROVES_OFF.includes(v));

/** Claude Code 的 effort (空字串為 Claude Code 的預設) */
export const EFFORTS = ["low", "medium", "high", "xhigh", "max"] as const;

/** 三種模式各做什麼 (設定 → 工作模式的 ⓘ 與 Agent 頁的模式卡共用) */
export const MODE_HELP = {
  chat: "你直接對 Agent 下指令。一律開著。",
  coordinate: "Agent 可以把工作拆成 Thread，Thread 結束時自動回來看結果。",
  tasks: "GitLab 上 @bot、加 label 或指定 reviewer 時自動建立任務，由你開始或由 Agent 接手。\n關著時，主對話仍能派任務給它。",
} as const;

export const MODE_LABEL = { chat: "對話", coordinate: "指揮", tasks: "任務佇列" } as const;

export interface ModeState {
  coordinate: boolean;
  tasks: boolean;
  scope: CoordScope;
  /** 勾選的其他 Agent (scope 為 picked 時才有作用) */
  picked: string[];
  /** Thread 最多幾層 (1..=MAX_DEPTH) */
  depth: number;
  /** 同時執行的任務回合 */
  parallel: number;
  approves: string[];
  conduct: Conduct;
}

type Source = Pick<AgentDetail, "coordinates" | "modes" | "thread_depth" | "approves" | "parallel" | "conduct">;

/** 伺服器的值 → 模式的狀態。沒有 `modes` 的舊版 core：coordinates 有值就是開著指揮，任務佇列關閉 (同遷移的規則) */
export function modeState(d: Source): ModeState {
  return {
    coordinate: d.modes ? d.modes.includes("coordinate") : d.coordinates.length > 0,
    tasks: d.modes ? d.modes.includes("tasks") : false,
    ...readTargets(d.coordinates),
    depth: Math.min(MAX_DEPTH, Math.max(1, d.thread_depth ?? 1)),
    parallel: d.parallel ?? 1,
    approves: d.approves ?? DEFAULT_APPROVES,
    conduct: d.conduct ?? DEFAULT_CONDUCT,
  };
}

/** 要存的 `coordinates`：全部為 `*` (加上勾選的其他主機的)，勾選的為清單，不行為空 */
export function coordinatesOf(s: ModeState): string[] {
  return writeTargets(s.scope, s.picked);
}

export function modesOf(s: ModeState): string[] {
  return [s.coordinate ? "coordinate" : "", s.tasks ? "tasks" : ""].filter(Boolean);
}

export const CONDUCT_KEYS = Object.keys(DEFAULT_CONDUCT) as (keyof Conduct)[];

const sameSet = (a: readonly string[], b: readonly string[]) => a.length === b.length && [...a].sort().join(",") === [...b].sort().join(",");

/**
 * 存檔 body 的模式欄位：`coordinates`、`parallel` 一律送 (既有的欄位)；`modes`、`thread_depth`、`approves`、`conduct` 只在改過時送
 * (舊版 core 不認得這些欄位)
 */
export function modeFields(before: ModeState, after: ModeState): Record<string, unknown> {
  const out: Record<string, unknown> = { coordinates: coordinatesOf(after), parallel: after.parallel };
  if (!sameSet(modesOf(before), modesOf(after))) out.modes = modesOf(after);
  if (before.depth !== after.depth) out.thread_depth = after.depth;
  if (!sameSet(before.approves, after.approves)) out.approves = APPROVABLE.map((a) => a.value).filter((v) => after.approves.includes(v));
  if (CONDUCT_KEYS.some((k) => before.conduct[k] !== after.conduct[k])) out.conduct = after.conduct;
  return out;
}

/** 可以指定任務的 Agent：設定好且開著任務佇列 (core 的 `require_task_queue`；舊版 core 沒有 modes 時列出全部) */
export const queueNames = (agents: readonly Pick<AgentView, "name" | "configured" | "modes">[]): string[] => agents.filter((a) => a.configured && (a.modes === undefined || a.modes.includes("tasks"))).map((a) => a.name);

/** 放寬的項目 (存檔前確認)：開指揮、開任務佇列、多了可指揮的 Agent 或改成全部、加深層數 (指揮開著時)、多了代你核准的請求 */
export function loosening(before: ModeState, after: ModeState): string[] {
  const out: string[] = [];
  if (after.coordinate && !before.coordinate) out.push("開啟指揮");
  if (after.tasks && !before.tasks) out.push("開啟任務佇列");
  if (after.coordinate) {
    const added = addedTargets(before.coordinate ? coordinatesOf(before) : [], coordinatesOf(after));
    if (added.includes(ALL_AGENTS)) out.push("指揮全部 Agent");
    const names = added.filter((n) => n !== ALL_AGENTS);
    if (names.length > 0) out.push(`可指揮 ${names.join("、")}`);
    const oldDepth = before.coordinate ? before.depth : 1;
    if (after.depth > oldDepth) out.push(`Thread 最多 ${after.depth} 層`);
  }
  // 代你核准：多了就是放寬 (core 不看指揮開關，一律記 loosening)
  const more = after.approves.filter((a) => !before.approves.includes(a));
  if (more.length > 0) out.push(`代你核准 ${more.map(approveLabel).join("、")}`);
  return [...out, ...conductLoosening(before.conduct, after.conduct)];
}

/** 指揮的細項放寬的項目 (同 core 的 `Conduct::loosens`) */
function conductLoosening(a: Conduct, b: Conduct): string[] {
  const more = (k: "max_threads" | "max_active" | "max_tree" | "wakes_per_hour", text: string) => (b[k] > a[k] ? [text] : []);
  return [
    ...more("max_threads", `一段對話最多 ${b.max_threads} 個 Thread`),
    ...more("max_active", `同時進行 ${b.max_active} 個`),
    ...more("max_tree", `所有層合計同時進行 ${b.max_tree} 個`),
    ...more("wakes_per_hour", `每小時喚醒主對話 ${b.wakes_per_hour} 次`),
    ...(b.approve_model !== a.approve_model && a.approve_model === "opus" ? ["任何模型都能代核准"] : []),
    ...(b.approve_delay < a.approve_delay ? [b.approve_delay === 0 ? "代核准立即生效" : `代核准 ${b.approve_delay} 秒後生效`] : []),
    ...((b.approve_per_turn || Infinity) > (a.approve_per_turn || Infinity) ? [b.approve_per_turn === 0 ? "主對話每回合代核准不限筆數" : `主對話每回合代核准 ${b.approve_per_turn} 筆`] : []),
    ...(b.approve_nested && !a.approve_nested ? ["Thread 也能代核准"] : []),
    ...(b.peers && !a.peers ? ["Thread 互傳訊息"] : []),
  ];
}

/** 改成代核准立即生效 (不能取消)：要另外確認 */
export const instantApproval = (before: ModeState, after: ModeState): boolean => after.conduct.approve_delay === 0 && before.conduct.approve_delay > 0;

/** 新生效的代核准 (含剛開指揮時已勾選的) 中要特別說明的後果 */
export const approveRisks = (before: ModeState, after: ModeState): [string, string][] => after.approves.filter((v) => after.coordinate && !(before.coordinate && before.approves.includes(v)) && v in APPROVE_RISK).map((v) => [approveLabel(v), APPROVE_RISK[v]!]);

/** 數量的規則：同時進行的不能超過整棵樹的；合規時為 null */
export const conductError = (c: Conduct): string | null => (c.max_active > c.max_tree ? `「每段對話同時進行」(${c.max_active}) 不能超過「所有層合計」(${c.max_tree})` : null);

/** 整組勾選或清除；依 core 的順序 */
export const toggleGroup = (approves: readonly string[], items: typeof APPROVABLE, on: boolean): string[] => APPROVABLE.filter((a) => (items.includes(a) ? on : approves.includes(a.value))).map((a) => a.value);

export const approveLabel = (v: string) => APPROVABLE.find((a) => a.value === v)?.label ?? v;

/** 放寬時確認對話框列出的後果 */
export const LOOSEN_FACTS = [
  ["指揮", "主對話可以開與結束 Thread，Thread 用自己 Agent 的權限；也可以把檔案交給這些 Agent，不再問你"],
  ["代你核准", "主對話可以代你核准 Thread 的請求，預設立即生效；沒設定過時，含 Bash、Edit 等權限詢問"],
  ["任務佇列", "GitLab 上 @bot、加 label 或指定 reviewer 時自動建立任務"],
  ["用量", "Thread 與任務回合都耗用訂閱用量"],
] as const;

/** 表上「指揮」欄的摘要：`reviewer／2 層`、`只有自己／1 層`、`全部／1 層` */
export function coordinateSummary(s: ModeState): string {
  const names = coordinatesOf(s).map((n) => (n === ALL_AGENTS ? "全部" : n));
  const who = names.length > 0 ? names.join("、") : "只有自己";
  return `${who}／${s.depth} 層`;
}

/** Thread 還能再開幾層 (層數的說明) */
export const depthHint = (depth: number) => (depth <= 1 ? "Thread 不再開 Thread" : `Thread 可再開 ${depth - 1} 層`);

/** 開著的模式的名稱 (新增對話的 Agent 選單旁)：對話一律開著，不列 */
export function modeTags(s: Pick<ModeState, "coordinate" | "tasks">): string[] {
  return [s.coordinate ? MODE_LABEL.coordinate : "", s.tasks ? MODE_LABEL.tasks : ""].filter(Boolean);
}

/** 由 Agent 的詳細資料組出完整的存檔 body (設定頁的表直接切換模式時用；其他欄位維持原值) */
export function baseBody(d: AgentDetail): Record<string, unknown> {
  return {
    name: d.name,
    environment: d.environment,
    model: d.model,
    permission_mode: d.permission_mode,
    coordinates: d.coordinates,
    icon: d.icon ?? null,
    parallel: d.parallel ?? 1,
    compact: d.compact ?? null,
    compact_tokens: d.compact_tokens ?? null,
    context_1m: d.context_1m ?? null,
    subagent_model: d.subagent_model ?? null,
    read_gate: d.read_gate ?? null,
    disabled_tools: d.disabled_tools ?? [],
  };
}

// Agent 的工作模式 (docs/web/screens.md#agent-的頁面)：對話 (固定開)、指揮、任務佇列。
// Agent 頁的模式卡片與「設定 → 工作模式」的表共用：讀出目前的狀態、算出要送的欄位與放寬的項目。
// modes、thread_depth、approves、effort 只在使用者改過時才送 (省略時 core 保留原值)。

import type { AgentDetail, AgentView } from "../api/types";

/** 指揮其他 Agent 的範圍：不行、勾選的、全部 */
export type CoordScope = "none" | "picked" | "all";

/** Thread 最多幾層 (core 的上限) */
export const MAX_DEPTH = 3;

/** `coordinates` 的「全部」 */
export const ALL_AGENTS = "*";

/** 主對話可以代你核准的請求 (core 的 `APPROVABLE`) 與顯示名稱 */
export const APPROVABLE: readonly { value: string; label: string }[] = [
  { value: "comment", label: "留言" },
  { value: "push", label: "push (CI)" },
  { value: "create_mr", label: "開 MR" },
  { value: "issue_update", label: "更新 Issue" },
  { value: "mr_update", label: "更新 MR" },
  { value: "clone", label: "Clone" },
  { value: "claim", label: "接手任務" },
  { value: "transfer", label: "傳送檔案" },
  { value: "forward", label: "轉送 port" },
];
/** `approves` 省略時的預設 (core 的 `DEFAULT_APPROVES`) */
export const DEFAULT_APPROVES = ["comment", "push", "create_mr"];

/** Claude Code 的 effort (空字串為 Claude Code 的預設) */
export const EFFORTS = ["low", "medium", "high", "xhigh", "max"] as const;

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
}

type Source = Pick<AgentDetail, "coordinates" | "modes" | "thread_depth" | "approves" | "parallel">;

/** 伺服器的值 → 模式的狀態。沒有 `modes` 的舊版 core：coordinates 有值就是開著指揮，任務佇列關閉 (同遷移的規則) */
export function modeState(d: Source): ModeState {
  const all = d.coordinates.includes(ALL_AGENTS);
  const picked = d.coordinates.filter((n) => n !== ALL_AGENTS);
  return {
    coordinate: d.modes ? d.modes.includes("coordinate") : d.coordinates.length > 0,
    tasks: d.modes ? d.modes.includes("tasks") : false,
    scope: all ? "all" : picked.length > 0 ? "picked" : "none",
    picked,
    depth: Math.min(MAX_DEPTH, Math.max(1, d.thread_depth ?? 1)),
    parallel: d.parallel ?? 1,
    approves: d.approves ?? DEFAULT_APPROVES,
  };
}

/** 要存的 `coordinates`：全部為 `["*"]`，勾選的為清單，不行為空 */
export function coordinatesOf(s: ModeState): string[] {
  if (s.scope === "all") return [ALL_AGENTS];
  return s.scope === "picked" ? [...s.picked].sort() : [];
}

export function modesOf(s: ModeState): string[] {
  return [s.coordinate ? "coordinate" : "", s.tasks ? "tasks" : ""].filter(Boolean);
}

const sameSet = (a: readonly string[], b: readonly string[]) => a.length === b.length && [...a].sort().join(",") === [...b].sort().join(",");

/**
 * 存檔 body 的模式欄位：`coordinates`、`parallel` 一律送 (既有的欄位)；`modes`、`thread_depth`、`approves` 只在改過時送
 * (舊版 core 不認得這些欄位)
 */
export function modeFields(before: ModeState, after: ModeState): Record<string, unknown> {
  const out: Record<string, unknown> = { coordinates: coordinatesOf(after), parallel: after.parallel };
  if (!sameSet(modesOf(before), modesOf(after))) out.modes = modesOf(after);
  if (before.depth !== after.depth) out.thread_depth = after.depth;
  if (!sameSet(before.approves, after.approves)) out.approves = APPROVABLE.map((a) => a.value).filter((v) => after.approves.includes(v));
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
    const had = before.coordinate ? before.scope : "none";
    if (after.scope === "all" && had !== "all") out.push("指揮全部 Agent");
    if (after.scope === "picked") {
      const old = had === "all" ? null : had === "picked" ? before.picked : [];
      const added = old === null ? [] : after.picked.filter((n) => !old.includes(n));
      if (added.length > 0) out.push(`可指揮 ${added.join("、")}`);
    }
    const oldDepth = before.coordinate ? before.depth : 1;
    if (after.depth > oldDepth) out.push(`Thread 最多 ${after.depth} 層`);
  }
  // 代你核准：多了就是放寬 (core 不看指揮開關，一律記 loosening)
  const more = after.approves.filter((a) => !before.approves.includes(a));
  if (more.length > 0) out.push(`代你核准 ${more.map(approveLabel).join("、")}`);
  return out;
}

export const approveLabel = (v: string) => APPROVABLE.find((a) => a.value === v)?.label ?? v;

/** 放寬時確認對話框列出的後果 */
export const LOOSEN_FACTS = [
  ["指揮", "主對話可以開 Thread、送下一句、讀回報、結束 Thread；Thread 用自己 Agent 的權限"],
  ["任務佇列", "GitLab 上 @bot、label、指定 reviewer 時自動建立任務，等你開始或由 Agent 接手；開著時輪詢 GitLab To-Do"],
  ["用量", "Thread 與任務回合都耗用訂閱用量"],
  ["稽核", "記為放寬 (loosening)"],
] as const;

/** 表上「指揮」欄的摘要：`reviewer／2 層`、`只有自己／1 層`、`全部／1 層` */
export function coordinateSummary(s: ModeState): string {
  const who = s.scope === "all" ? "全部" : s.scope === "picked" && s.picked.length > 0 ? [...s.picked].sort().join("、") : "只有自己";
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

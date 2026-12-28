// 任務清單的排序與失敗任務的下一步 (docs/web/screens.md「任務」)

import { hostKey, type OnHost } from "./hostScope";
import type { ChatView, TaskDetail, TaskView } from "../api/types";
import { isOpenTask } from "./labels";
import type { SortValue } from "./sort";

export type TaskSort = "id" | "status" | "agent" | "created";

/** 狀態的排序：要處理的在前 (處理中、佇列中、失敗)，結束的在後；不認得的排最後 */
const STATUS_RANK: Record<string, number> = { claimed: 0, queued: 1, failed: 2, done: 3, cancelled: 4 };

/** 排序的值：建立時間為毫秒 (解析失敗為 null，排最後)；沒有 Agent 為 null */
export function taskValue(t: TaskView, k: TaskSort): SortValue {
  switch (k) {
    case "id":
      return t.id;
    case "status":
      return Object.hasOwn(STATUS_RANK, t.status) ? STATUS_RANK[t.status]! : 9;
    case "agent":
      return t.agent ?? t.assignee ?? null;
    case "created": {
      const ms = Date.parse(t.created);
      return Number.isNaN(ms) ? null : ms;
    }
  }
}

/** 保留中的任務在等什麼 (core 的 `waiting`)：狀態旁的標籤與不能立即開始的原因；可以開始時為 null */
export function waitingText(t: Pick<TaskView, "status" | "waiting">): { tag: string; reason: string } | null {
  if (t.status !== "queued" || !t.waiting) return null;
  switch (t.waiting) {
    case "checking":
      return { tag: "確認中", reason: "正在向 GitLab 確認這個項目，確認後才能開始" };
    case "answer":
      return { tag: "等待回答", reason: "回答提問後才能開始" };
    case "approval":
      return { tag: "等待核准", reason: "核准後才能開始" };
    default:
      return { tag: "保留中", reason: "任務保留中，還不能開始" };
  }
}

/** 結束的任務的下一步：重新排入、重新開啟、交給其他 Agent、看 log (對話或稽核) */
export type NextStep = "requeue" | "reopen" | "handoff" | "log";

/**
 * 依狀態與失敗原因排的下一步 (第一個為主要動作)。
 * - Thread 的任務 (`chat_id`)：只能重新開啟 (跟著 Thread)，失敗或取消時另可看 log
 * - 其他 `done` 的任務：重新開啟 (回到佇列)
 * - 其他失敗或取消的任務，依原因：
 *   - 需要人接手 (`needs a human: `)：先看 log，再交給其他 Agent 或重新排入
 *   - 逾時：先交給其他 Agent (同一個 Agent 可能再逾時)，再重新排入
 *   - 其他 (agent 程序不見、daemon 重啟、無法啟動等暫時性的)：先重新排入
 * 沒有其他 Agent 時不提供交給其他 Agent；`done`、`failed`、`cancelled` 以外沒有下一步。
 */
export function nextSteps(t: Pick<TaskView, "status" | "result" | "chat_id">, otherAgents: number): NextStep[] {
  if (t.status === "done") return ["reopen"];
  if (t.status !== "failed" && t.status !== "cancelled") return [];
  if (t.chat_id) return ["reopen", "log"];
  const result = t.result ?? "";
  const order: NextStep[] = result.startsWith("needs a human: ")
    ? ["log", "handoff", "requeue"]
    : /timed out after [0-9]+ minutes/.test(result)
      ? ["handoff", "requeue", "log"]
      : ["requeue", "handoff", "log"];
  return order.filter((s) => s !== "handoff" || otherAgents > 0);
}

/** 可以重新排入 (批次動作)：失敗或取消、不是 Thread 的任務 (Thread 的任務只能重新開啟) */
export const canRequeueTask = (t: Pick<TaskView, "status" | "chat_id">): boolean => (t.status === "failed" || t.status === "cancelled") && !t.chat_id;

// ---------------------------------------------------------------- 任務頁的總覽 (類型、來源、對話)

/** clone、push 自動建立的 repo 任務 (core 的 ext.kind `repo`)：只是持有 repo，不列在任務頁 */
export const isRepoTask = (t: Pick<TaskView, "source">): boolean => t.source === "repo";

/** 類型：MR、Issue 或自訂 (core 以 ext.kind 為 source) */
export function taskKind(t: Pick<TaskView, "source">): "MR" | "Issue" | "自訂" {
  return t.source === "mr" ? "MR" : t.source === "issue" ? "Issue" : "自訂";
}

/** 執行任務的對話：任務帶的 chat_id 優先，否則為 claim 它的對話 (最近有活動的)；Thread 另帶開它的主對話 */
export interface TaskChat {
  id: string;
  thread: boolean;
  /** 開這段 Thread 的主對話的標題 (不在清單時為 null) */
  parentTitle: string | null;
}

/** 各台的任務編號會相同：只看同一台的對話 */
export function taskChat(t: OnHost<Pick<TaskView, "id" | "chat_id" | "chat_title">>, all: readonly OnHost<ChatView>[]): TaskChat | null {
  const chats = all.filter((c) => c.host === t.host);
  const byTask = chats.filter((c) => c.task_id === t.id).sort((a, b) => b.updated_ms - a.updated_ms)[0];
  const c = (t.chat_id ? chats.find((x) => x.id === t.chat_id) : null) ?? byTask ?? null;
  if (!c) return t.chat_id ? { id: t.chat_id, thread: true, parentTitle: t.chat_title ?? null } : null;
  const parent = c.parent ? chats.find((x) => x.id === c.parent) : undefined;
  return { id: c.id, thread: !!c.parent, parentTitle: t.chat_title ?? parent?.title ?? null };
}

/** 來源的分類 (流程列的計數)：主對話開的 Thread、GitLab 自動接單、手動新增、其他 (Agent 自己建的等) */
export type SourceGroup = "chat" | "gitlab" | "user" | "other";

export function sourceGroup(t: Pick<TaskView, "source" | "parent" | "chat_title">, chat: TaskChat | null): SourceGroup {
  if (t.parent != null || chat?.thread || t.chat_title) return "chat";
  if (t.source === "gitlab" || t.source === "mr" || t.source === "issue") return "gitlab";
  return t.source === "user" ? "user" : "other";
}

/** 來源欄的文字：`Thread #<父任務>`、`主對話 · <標題>`、GitLab、手動、Agent */
export function sourceLabel(t: Pick<TaskView, "source" | "parent" | "chat_title">, chat: TaskChat | null): string {
  if (t.parent != null) return `Thread #${t.parent}`;
  switch (sourceGroup(t, chat)) {
    case "chat":
      return chat?.parentTitle ? `主對話 · ${chat.parentTitle}` : "主對話";
    case "gitlab":
      return "GitLab";
    case "user":
      return "手動";
    default:
      return t.source === "agent" ? "Agent" : t.source;
  }
}

/** Thread 的任務接在父任務下方並縮排 (父任務在清單內時)；其他照原順序 */
export function threadOrder<T extends OnHost<Pick<TaskView, "id" | "parent">>>(rows: readonly T[]): { task: T; depth: number }[] {
  const self = (t: T) => hostKey(t.host, t.id);
  const ids = new Set(rows.map(self));
  /** 清單中的父任務 (同一台的)；沒有時為 null */
  const up = (t: T) => (t.parent != null && t.parent !== t.id && ids.has(hostKey(t.host, t.parent)) ? hostKey(t.host, t.parent) : null);
  const children = new Map<string, T[]>();
  for (const t of rows) {
    const p = up(t);
    if (p !== null) children.set(p, [...(children.get(p) ?? []), t]);
  }
  const out: { task: T; depth: number }[] = [];
  const seen = new Set<string>();
  const walk = (t: T, depth: number) => {
    if (seen.has(self(t))) return;
    seen.add(self(t));
    out.push({ task: t, depth });
    for (const c of children.get(self(t)) ?? []) walk(c, Math.min(depth + 1, 3));
  };
  for (const t of rows) if (up(t) === null) walk(t, 0);
  // 父子成環 (不應發生)：照原順序補上
  for (const t of rows) if (!seen.has(self(t))) walk(t, 0);
  return out;
}

/** 近 24 小時建立的任務依來源計數 (流程列) */
export function sourceCounts(tasks: readonly OnHost<TaskView>[], chats: readonly OnHost<ChatView>[], now: number): Record<SourceGroup, number> {
  const out: Record<SourceGroup, number> = { chat: 0, gitlab: 0, user: 0, other: 0 };
  for (const t of tasks) {
    const ms = Date.parse(t.created);
    if (isRepoTask(t) || Number.isNaN(ms) || now - ms > 86_400_000) continue;
    out[sourceGroup(t, taskChat(t, chats))] += 1;
  }
  return out;
}

/** agent 以 request_human_takeover 交給人的任務 (core 的結果前綴，見 docs/web/screens.md) */
export function needsHuman(t: { status: string; result?: string | null }): boolean {
  return t.status === "failed" && typeof t.result === "string" && t.result.startsWith("needs a human: ");
}

/** 流程列：失敗而要你處理的只算最近幾天 (更早的在「要我處理」篩選中；重新排入以外沒有辦法清掉) */
const HUMAN_DAYS = 7;

/** 要你處理的任務 (流程列)：未結束而在等你回答的、最近 7 天失敗而交給人處理的 */
export function humanCounts(tasks: readonly TaskView[], now: number): { asking: number; failed: number } {
  let asking = 0;
  let failed = 0;
  for (const t of tasks) {
    if (isRepoTask(t)) continue;
    if (isOpenTask(t.status) && t.question != null) asking += 1;
    else if (needsHuman(t) && now - Date.parse(t.updated) <= HUMAN_DAYS * 86_400_000) failed += 1;
  }
  return { asking, failed };
}

/** 任務事件 (core 的固定寫法 `<動作> <對象>`) 的動作 → 中文；較長的在前 */
const EVENT_TEXT: readonly (readonly [string, string])[] = [
  ["add thread", "開 Thread 任務"],
  ["add", "建立"],
  ["added", "建立"],
  ["claimed in run", "同一回合再接手"],
  ["claimed in chat", "在對話中接手"],
  ["claimed in session", "在 session 中接手"],
  ["claim", "接手"],
  ["claimed", "接手"],
  ["assignee renamed", "Agent 改名"],
  ["assign -", "取消指派"],
  ["assign", "指派給"],
  ["transfer", "轉移"],
  ["requeue", "重新排入"],
  ["reopen", "重新開啟"],
  ["auto start", "自動開始"],
  ["done", "完成"],
  ["failed", "失敗"],
  ["cancel", "取消"],
  ["cancelled", "取消"],
  ["close", "取消"],
  ["ask_human", "提問"],
  ["answer", "回答提問"],
  ["approval_requested", "要求核准"],
  ["approval_approved", "已核准"],
  ["approval_denied", "已拒絕核准"],
  ["approval_expired", "核准逾期"],
  ["approval_revoked", "核准已撤銷"],
  ["approval_used", "核准已使用"],
  ["approval_failed", "核准後執行失敗"],
  ["approval_reopened", "核准放回等待中"],
  ["clone", "clone"],
  ["push", "push"],
  ["created mr", "開 MR"],
  ["mr_update", "修改 MR"],
  ["comment", "留言"],
  ["reply_sending", "發出回覆"],
  ["reply_sent", "回覆已發出"],
  ["reply_failed", "回覆失敗"],
  ["notice", "待更新 GitLab 狀態"],
  ["notified", "已更新 GitLab 狀態"],
  ["notify failed", "更新 GitLab 狀態失敗"],
  ["notify gave up", "放棄更新 GitLab 狀態"],
  ["comment saved for review", "留言等你審核"],
  ["request_changes saved for review", "要求修改等你審核"],
  ["reviewed saved for review", "審查的總結等你審核"],
  ["labels saved for review", "Label 等你審核"],
  ["reviewers saved for review", "Reviewer 等你審核"],
  ["review sends", "你採用"],
  ["review drops", "你略過"],
  ["review sent", "已送到 GitLab"],
  ["review failed", "沒有送到 GitLab"],
  ["review", "Review"],
  ["auto-approved review", "自動核准 Review"],
  ["auto-approved push ci", "自動核准改 CI 的 push"],
  ["unapprove failed", "撤回 approve 失敗"],
  ["resolve_thread", "解決討論串"],
  ["reopen_thread", "重新開啟討論串"],
  ["issue_update", "更新 Issue"],
  ["create_mr", "開 MR"],
  ["drafts published", "送出 draft"],
  ["draft deleted", "刪除 draft"],
  ["draft gone", "GitLab 上已沒有 draft"],
  ["dispatch: not started", "分派後沒有開始"],
  ["dispatch: waiting", "分派等待中"],
  ["dispatch", "分派"],
  ["mr request resolved", "已向 GitLab 確認 MR"],
  ["issue request resolved", "已向 GitLab 確認 Issue"],
  ["merge", "併入新的觸發"],
  ["link_repo", "登記 repo"],
  ["bind project", "綁定專案"],
  ["checkout started", "開始取得 MR／Issue"],
  ["checkout", "取得 MR／Issue"],
  ["fetch_discussion started", "開始讀取討論"],
  ["fetch_discussion", "讀取討論"],
];

/** 長的先比對：`comment saved for review` 不當成 `comment` */
const EVENT_BY_LENGTH = [...EVENT_TEXT].sort((a, b) => b[0].length - a[0].length);

/** 固定的狀態、動作名稱 (上面這些事件的對象) → 中文 */
const EVENT_ARG: Record<string, Record<string, string>> = {
  state: { queued: "佇列中", working: "處理中", reviewing: "審查中", "awaiting-approval": "等待核准", "needs-human": "需要人處理", done: "完成", failed: "失敗", cancelled: "已取消", declined: "已拒絕", expired: "核准逾期" },
  review: { approve: "核准", unapprove: "撤回核准", request_changes: "要求修改", reviewed: "已審查" },
};
const ARG_OF: Record<string, keyof typeof EVENT_ARG> = { notice: "state", notified: "state", "notify failed": "state", "notify gave up": "state", review: "review", "auto-approved review": "review" };

/** 時間軸不列的事件：core 的內部紀錄 (push 後的分支與 commit、開 MR 的對話，另有 `push`、`created mr` 事件) */
export const isInternalEvent = (event: string): boolean => event.startsWith("branch_head ") || /^mr \d+!\d+ from chat /.test(event);

/** 事件的文字：動作換成中文，對象照原文；不認得的整句照原文 */
export function eventText(event: string): string {
  for (const [key, text] of EVENT_BY_LENGTH) {
    if (!event.startsWith(key)) continue;
    const rest = event.slice(key.length);
    const args = Object.hasOwn(ARG_OF, key) ? EVENT_ARG[ARG_OF[key]!]! : null;
    // 第一個字是固定的狀態或動作：`review approve abc…`
    const m = args && /^ ([a-z_-]+)(?= |$)/.exec(rest);
    if (m && Object.hasOwn(args, m[1]!)) return `${text}：${args[m[1]!]}${rest.slice(m[0].length)}`;
    if (rest === "" || rest[0] === " " || rest[0] === ":") return text + rest;
  }
  return event;
}

// ---------------------------------------------------------------- 來源的連結

/** 只開 https 的 GitLab 網址 (伺服器只在 gitlab.url 之下時提供) */
export function safeLink(url: string | null | undefined): string | null {
  return typeof url === "string" && /^https:\/\/[^\s/?#@\\]+\/[^\s\\]*$/.test(url) ? url : null;
}

/** 來源的外部連結：MR、Issue 與專案 (新分頁)；只用伺服器檢查過的網址 */
export function originLinks(d: TaskDetail | null | undefined): { label: string; href: string }[] {
  if (!d) return [];
  const out: { label: string; href: string }[] = [];
  const url = safeLink(d.url);
  const iid = typeof d.iid === "number" ? d.iid : null;
  if (url && d.kind === "mr") out.push({ label: iid !== null ? `MR !${iid}` : "MR", href: url });
  else if (url && d.kind === "issue") out.push({ label: iid !== null ? `Issue #${iid}` : "Issue", href: url });
  // 舊版 core 沒有 kind：只有一個 GitLab 連結
  else if (url && d.kind !== "repo") out.push({ label: "GitLab", href: url });
  const repo = safeLink(d.repo_url) ?? (d.kind === "repo" ? url : null);
  if (repo) out.push({ label: "Repo", href: repo });
  return out;
}

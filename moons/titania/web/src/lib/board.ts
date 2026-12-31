// 看板 (#/board) 的純函式：由 Auto 狀態、Agent、待核准組出上方的狀態列、任務卡、最近完成

import { hostKey, type OnHost } from "./hostScope";
import { reasonText } from "./coreText";
import type { AgentView, ApprovalView, AutoActive, AutoRunView, AutoStatusView, FinishedView, RunUsage, TaskOrigin } from "../api/types";
import { approvalTask } from "./approvals";
import { runSeconds } from "./fields";
import { parseIso } from "./format";

export { ago } from "./format";
import { TASK_LEFT_WARN_S } from "./usage";
import { isRested } from "./taskPhase";

/** 核准的期限剩餘不到這麼多秒時轉為琥珀 (要留時間讀內容，比執行的時限早) */
export const APPROVAL_WARN_S = 600;

/** 處理序列中最多顯示的等待中任務 (其餘寫「另有 n 筆」連到 Auto 頁) */
export const WAIT_LIMIT = 12;

/** 最近完成顯示的筆數 */
export const DONE_LIMIT = 12;

/** 狀態的計數 (頂列) */
export interface Counts {
  /** Auto 等待中的任務 */
  waiting: number;
  /** 處理中的任務：任務回合，加上 Thread 的任務與在對話、session 中接手的；停下的 (閒置、待審查、失敗、卡住) 不算 */
  running: number;
  /** 待核准 */
  approvals: number;
  /** 今天成功 (`done`) 結束的任務 (core 計算) */
  done: number;
  /** 今天失敗 (`failed`) 結束的任務 (core 計算；取消、重新排入、停止不算) */
  failed: number;
}

export interface Timer {
  elapsed: number;
  /** 已執行 / 每個任務的分鐘數，0..=1 */
  ratio: number;
  /** 剩餘秒數 */
  left: number;
  /** 剩餘不到 TASK_LEFT_WARN_S 秒 (含超時) */
  warn: boolean;
  overtime: boolean;
}

/** 等待中的原因：core 的英文原因 → 畫面的文字 ；`attention` 為要你處理才會動的 (未指派、不受信任、等你確認) */
export interface WaitReason {
  text: string;
  attention: boolean;
}

/** 一張任務卡：Auto 的一個執行；其他處理中的任務 (Thread、對話或 session 中接手的)；沒有對應任務的待核准；卡住的任務；等待中的任務 */
export interface Ticket {
  key: string;
  /** 等待中且沒有目標 Agent 時為 null (未分派) */
  agent: string | null;
  /** 處理的 session id (只有 Auto 執行有；舊紀錄為空字串) */
  session: string | null;
  /** 同一個 Agent 的第幾個執行 (core 在開始時記錄；只有 Auto 執行有，舊紀錄沒有) */
  slot: number | null;
  taskId: number | null;
  title: string | null;
  /** 只有 Auto 執行有 */
  timer: Timer | null;
  /** 這張卡片的待核准 */
  approvals: OnHost<ApprovalView>[];
  /** claim 中卻沒有 session */
  stuck: boolean;
  /** 處理中但沒有任務回合的任務：狀態與處理它的對話 (Thread，或接手它的對話) */
  active: { state: AutoActive["state"]; chatId: string | null } | null;
  /** 只有等待中的任務有 */
  wait: WaitReason | null;
  /** 任務的來源 (core 有回報時) */
  origin: TaskOrigin | null;
  /** 這個 session 的用量 (只有 Auto 執行有) */
  usage: RunUsage | null;
  /** 開始時間 (epoch 毫秒；只有 Auto 執行有) */
  startedMs: number | null;
}

/** 完成序列的一項 (core 的 `finished`)：結束的任務，或沒有結束任務的 Auto 執行 */
export interface DoneItem {
  key: string;
  taskId: number;
  title: string | null;
  agent: string | null;
  /** 誰完成的：`auto`、`chat`、`session` */
  source: FinishedView["source"];
  /** Auto 執行 (只有 `auto`) */
  run: AutoRunView | null;
  slot: number | null;
  /** `done`、`failed`，其他 (取消、重新排入、停止) 為 `other` */
  outcome: "done" | "failed" | "other";
  /** 狀態的文字 (完成、失敗、已取消、重新排入、已停止) */
  label: string;
  /** 結果的第一行 (去掉 `done: `、`failed: `) */
  text: string;
  /** 結果的原文第一行 (title) */
  raw: string;
  /** 執行的秒數 (只有 Auto 執行有) */
  seconds: number | null;
  endedMs: number;
  /** 結束到現在的秒數 */
  ago: number;
  origin: TaskOrigin | null;
  usage: RunUsage | null;
}

/** 完成序列的來源 → 畫面的文字 */
export const SOURCE_TEXT: Record<string, string> = { auto: "任務執行", chat: "對話", session: "session" };

const END_LABEL: Record<string, string> = { done: "完成", failed: "失敗", cancelled: "已取消", queued: "重新排入", stopped: "已停止" };

/** core 的一項 → 卡片：任務的結果沒有前綴 (取消的補上 `cancelled`)；執行的結果照 core 的 */
export function doneItem(f: FinishedView, now: number): DoneItem {
  const run = f.run ?? null;
  const ended = ["done", "failed", "cancelled"].includes(f.status);
  const raw = !ended ? (f.result ?? "") : f.status === "cancelled" ? `cancelled${f.result ? `: ${f.result}` : ""}` : `${f.status}${f.result ? `: ${f.result}` : ""}`;
  return {
    key: run ? `r${run.run_id}` : `t${f.task_id}`,
    taskId: f.task_id,
    title: f.title,
    agent: f.agent,
    source: f.source,
    run,
    slot: run && run.slot > 0 ? run.slot : null,
    outcome: f.status === "done" || f.status === "failed" ? f.status : "other",
    label: END_LABEL[f.status] ?? "未完成",
    text: resultText(raw),
    raw: raw.split("\n", 1)[0]!,
    seconds: run ? runSeconds(run.started_ms, run.ended_ms ?? f.ended_ms, now) : null,
    endedMs: f.ended_ms,
    ago: Math.max(0, Math.floor((now - f.ended_ms) / 1000)),
    origin: f.origin ?? run?.origin ?? null,
    usage: run?.usage ?? null,
  };
}

export interface Board {
  counts: Counts;
  /** 需要處理的 (待核准、卡住) 在前，其餘跑最久的在前 */
  tickets: OnHost<Ticket>[];
  /** 超過 WAIT_LIMIT 沒有顯示的等待中任務數 */
  waitingMore: number;
  /** core 沒有列出的處理中任務數 (超過 100 筆時) */
  activeMore: number;
  done: OnHost<DoneItem>[];
}

/** `done: …`、`failed: …` → 第一行的說明 (core 的停止原因轉成中文) */
export function resultText(result: string | null): string {
  if (!result) return "";
  const line = result.split("\n", 1)[0]!;
  if (/^(done|failed)\s*$/.test(line)) return "";
  const c = /^cancelled\s*(?::\s*(.*))?$/.exec(line);
  if (c) return c[1] ? `已取消：${reasonText(c[1])}` : "已取消";
  // 執行期間任務又開始了另一次執行 (core 的 task_run.rs)
  const s = /^superseded: (.*)$/.exec(line);
  if (s) {
    const again = reasonText("task: the task was started again");
    const why = reasonText(s[1]!);
    return why === again ? again : `${again} (${why})`;
  }
  return reasonText(line.replace(/^(done|failed|queued|claimed)\s*:\s*/, ""));
}

/** 來源的類型 → 畫面的文字 */
const ORIGIN_KIND: Record<string, string> = { mr: "MR", issue: "Issue", repo: "Repo", manual: "手動" };

/** 來源的顯示：類型與 `group/project!iid` (MR)、`group/project#iid` (Issue)；沒有專案時只有類型 */
export function originText(o: TaskOrigin): { kind: string; ref: string | null } {
  const kind = ORIGIN_KIND[o.kind] ?? o.kind;
  if (o.project === null) return { kind, ref: o.iid === null ? null : `${o.kind === "mr" ? "!" : "#"}${o.iid}` };
  return { kind, ref: o.iid === null ? o.project : `${o.project}${o.kind === "mr" ? "!" : "#"}${o.iid}` };
}

/** 來源的一格文字：有 ref 顯示 ref，否則顯示類型 */
export function originLabel(o: TaskOrigin): string {
  const { kind, ref } = originText(o);
  return ref ?? kind;
}

/** 金額 (百萬分之一 USD) → `$1.23`、`$0.0123`；0 或沒有時為 null */
export function formatUsd(micro: number | null | undefined): string | null {
  if (typeof micro !== "number" || !Number.isFinite(micro) || micro <= 0) return null;
  const usd = micro / 1_000_000;
  return `$${usd >= 1 ? usd.toFixed(2) : usd.toFixed(4)}`;
}

/** 用量的完整數字 (提示)：四種 token 與金額 */
export function usageTip(u: { input_tokens: number; output_tokens: number; cache_read_tokens?: number; cache_creation_tokens?: number; cost_micro_usd?: number }): string {
  const n = (v: number | undefined) => (v ?? 0).toLocaleString("en-US");
  const cost = formatUsd(u.cost_micro_usd);
  return `輸入 ${n(u.input_tokens)}、輸出 ${n(u.output_tokens)}、快取讀取 ${n(u.cache_read_tokens)}、快取寫入 ${n(u.cache_creation_tokens)}${cost ? `、金額 ${cost}` : ""} (hook 回報，僅供參考)`;
}

/** 數量的簡寫：999、1.2k、12k、1.2M (小數一位，無條件捨去，不顯示 .0) */
export function compactCount(n: number): string {
  if (!Number.isFinite(n) || n < 0) return "—";
  const unit = (v: number, suffix: string) => {
    const x = Math.floor(v * 10) / 10;
    return `${x >= 100 ? Math.floor(x) : x}${suffix}`;
  };
  if (n < 1000) return String(Math.floor(n));
  if (n < 1_000_000) return unit(n / 1000, "k");
  return unit(n / 1_000_000, "M");
}

const AGENT = "[a-z][a-z0-9-]{0,31}";
/** core 的 `task_run::waiting_reason` → 畫面的文字 (整句比對；tests/board.test.ts 直接比對 core 的原始碼) */
const WAITING: readonly [RegExp, string, boolean][] = [
  [/^held \(checking the item on GitLab; it starts after the check\)$/, "正在向 GitLab 確認，之後開始", false],
  [/^held \(waiting for the user's approval\)$/, "保留中，等你確認", true],
  [/^held \(waiting for the user's answer: uran task questions\)$/, "保留中，等你回答", true],
  [/^the GitLab connector \(oberon\) is not connected$/, "GitLab connector 未連線", true],
  [new RegExp(`^assigned to ${AGENT}: start it, or tell ${AGENT} to take it in a chat$`), "已指派，還沒開始", false],
  [new RegExp(`^untrusted; assigned to ${AGENT}: start it, or tell ${AGENT} to take it in a chat$`), "不受信任，等你確認後開始", true],
  [/^not assigned: assign it to an agent, or tell an agent to take it in a chat$/, "未指派，等你指派給 Agent", true],
  [/^untrusted; not assigned: assign it to an agent, or tell an agent to take it in a chat$/, "不受信任且未指派，等你處理", true],
];

/** 等待中任務的原因 (`auto.status` 的 reason)；認不得的照原樣顯示 */
export function waitReason(reason: string): WaitReason {
  const w = WAITING.find(([re]) => re.test(reason));
  return w ? { text: w[1], attention: w[2] } : { text: reason, attention: false };
}

/** 到 ISO 時間的剩餘秒數 (已過為 0；讀不出為 null，期限不明) */
export function secondsUntil(iso: string, now: number = Date.now()): number | null {
  const t = parseIso(iso);
  // 到期的那一刻仍有效 (core：嚴格大於才過期)：無條件進位，不足 1 秒算 1 秒
  return t === null ? null : Math.max(0, Math.ceil((t - now) / 1000));
}

/** 排序用的期限：讀不出的排最後 (與 secondsUntil 同一個解析) */
const expiry = (a: ApprovalView) => parseIso(a.expires) ?? Number.MAX_SAFE_INTEGER;

/** 最先到期的待核准 (同時到期取 id 小的) */
export function earliest(list: readonly ApprovalView[]): ApprovalView | null {
  return list.reduce<ApprovalView | null>((best, a) => (best === null || expiry(a) < expiry(best) || (expiry(a) === expiry(best) && a.id < best.id) ? a : best), null);
}

/** 卡片上的名稱：`dev-2` (沒有編號時只有 Agent) */
export const workerName = (agent: string, slot: number | null) => (slot === null ? agent : `${agent}-${slot}`);

/** 對話等你回答或失敗 (同 Thread 面板) */
const chatNeedsYou = (t: Ticket) => t.active?.state === "waiting" || t.active?.state === "failed";

export const needsYou = (t: Ticket) => t.stuck || t.approvals.length > 0 || chatNeedsYou(t);

/** 卡片的狀態：文字與圓點的顏色 (`.bd-dot.<tone>`)；卡住、待核准優先 */
export function ticketState(t: Ticket): { text: string; tone: "bad" | "ask" | "wait" | "run" | "ok" } {
  if (t.stuck) return { text: "卡住", tone: "bad" };
  if (t.approvals.length > 0) return { text: "待核准", tone: "ask" };
  if (t.wait) return { text: "等待中", tone: "wait" };
  switch (t.active?.state) {
    case "queued":
      return { text: "已排入", tone: "wait" };
    case "waiting":
      return { text: "等你回答", tone: "ask" };
    case "quota":
      return { text: "等配額重置", tone: "wait" };
    case "review":
      return { text: "待審查", tone: "ok" };
    case "idle":
      return { text: "閒置", tone: "wait" };
    case "failed":
      return { text: "失敗", tone: "bad" };
    default:
      return { text: "處理中", tone: "run" };
  }
}

/** 不需要你的卡片：進行中的在前，回合已結束的 (待審查、閒置) 在後 */
const restRank = (t: Ticket) => (t.active?.state === "review" ? 1 : t.active?.state === "idle" ? 2 : 0);

/** 需要處理的在前 (其中先到期的在前)；其餘跑最久的在前 */
function byUrgency(x: Ticket, y: Ticket): number {
  const nx = needsYou(x);
  const ny = needsYou(y);
  if (nx !== ny) return nx ? -1 : 1;
  const ex = Math.min(...x.approvals.map(expiry), Number.MAX_SAFE_INTEGER);
  const ey = Math.min(...y.approvals.map(expiry), Number.MAX_SAFE_INTEGER);
  if (ex !== ey) return ex - ey;
  return restRank(x) - restRank(y) || (y.timer?.elapsed ?? -1) - (x.timer?.elapsed ?? -1) || x.key.localeCompare(y.key);
}

/** 狀態的計數 (頂列與總覽共用)：等待中、處理中、今天完成與失敗由 Auto 狀態，待核准數另外給 */
export function autoCounts(auto: AutoStatusView, approvals: number): Counts {
  return {
    waiting: Math.max(auto.waiting.length, auto.waiting_total),
    running: auto.agents.reduce((n, a) => n + a.running.length, 0) + (auto.active ?? []).filter((t) => !isRested(t.state)).length,
    approvals,
    done: auto.today_done,
    failed: auto.today_failed,
  };
}

/** 各台主機的合計 */
export const sumCounts = (all: readonly Counts[], approvals: number): Counts =>
  all.reduce((a, c) => ({ waiting: a.waiting + c.waiting, running: a.running + c.running, approvals, done: a.done + c.done, failed: a.failed + c.failed }), { waiting: 0, running: 0, approvals, done: 0, failed: 0 });

/** 執行中的 Agent 與它執行中的任務數：任務回合、進行中的 Thread (含等你回答)、在對話或 session 中接手的 */
export function busyAgents(auto: AutoStatusView): { name: string; count: number }[] {
  const n = new Map(auto.agents.map((a) => [a.name, a.running.length]));
  for (const t of auto.active ?? []) if (["running", "waiting", "session"].includes(t.state)) n.set(t.agent, (n.get(t.agent) ?? 0) + 1);
  return [...n].filter(([, count]) => count > 0).map(([name, count]) => ({ name, count }));
}

export function buildBoard(auto: AutoStatusView, agents: readonly AgentView[], approvals: readonly ApprovalView[], now: number = Date.now()): Board {
  const pending = approvals.filter((a) => a.status === "pending");
  const finished = auto.finished ?? [];

  const slotOf = (r: AutoRunView) => (r.slot > 0 ? r.slot : null);
  const counts = autoCounts(auto, pending.length);

  // 任務卡：每個 Auto 執行一張
  const used = new Set<number>();
  const tickets: Ticket[] = auto.agents.flatMap((a) =>
    a.running.map((run) => {
      const elapsed = runSeconds(run.started_ms, null, now);
      const limit = auto.turn_minutes * 60;
      const left = Math.max(0, Math.floor((run.started_ms + limit * 1000 - now) / 1000));
      const overtime = now >= run.started_ms + limit * 1000;
      const mine = pending.filter((p) => p.agent === run.agent && approvalTask(p.task_id) === run.task_id);
      for (const p of mine) used.add(p.id);
      return {
        key: `r${run.run_id}`,
        agent: run.agent,
        session: run.session,
        slot: slotOf(run),
        taskId: run.task_id,
        title: run.task_title,
        timer: { elapsed, ratio: limit > 0 ? Math.min(1, elapsed / limit) : 1, left, warn: overtime || left < TASK_LEFT_WARN_S, overtime },
        approvals: mine,
        stuck: false,
        active: null,
        wait: null,
        origin: run.origin ?? null,
        usage: run.usage ?? null,
        startedMs: run.started_ms,
      };
    }),
  );
  // 處理中但沒有任務回合的任務 (Thread、在對話或 session 中接手的)：各一張，它的待核准在同一張
  for (const w of auto.active ?? []) {
    const mine = pending.filter((p) => !used.has(p.id) && p.agent === w.agent && approvalTask(p.task_id) === w.task_id);
    for (const p of mine) used.add(p.id);
    tickets.push({
      key: `t${w.task_id}`,
      agent: w.agent,
      session: null,
      slot: null,
      taskId: w.task_id,
      title: w.title,
      timer: null,
      approvals: mine,
      stuck: w.state === "stuck" && mine.length === 0,
      active: { state: w.state, chatId: w.chat_id },
      wait: null,
      origin: w.origin ?? null,
      usage: null,
      startedMs: null,
    });
  }
  // 沒有對應任務卡的待核准 (沒有任務)：各自一張
  for (const p of pending) {
    if (used.has(p.id)) continue;
    const taskId = approvalTask(p.task_id);
    // 標題：Agent 目前的任務就是這個時由 Agent 清單取得 (核准本身沒有任務標題)
    const owner = taskId === null ? undefined : agents.find((a) => a.name === p.agent && a.task_id === taskId);
    tickets.push({ key: `a${p.id}`, agent: p.agent, session: null, slot: null, taskId, title: owner?.task_title ?? null, timer: null, approvals: [p], stuck: false, active: null, wait: null, origin: null, usage: null, startedMs: null });
  }
  // 卡住的任務 (兩個 API 分開輪詢：已有執行或卡片的任務不重複)
  for (const a of agents) {
    if (a.stuck_task === null || tickets.some((t) => (t.timer !== null || t.active !== null) && t.agent === a.name && t.taskId === a.stuck_task)) continue;
    tickets.push({ key: `s${a.name}`, agent: a.name, session: null, slot: null, taskId: a.stuck_task, title: a.task_id === a.stuck_task ? a.task_title : null, timer: null, approvals: [], stuck: true, active: null, wait: null, origin: null, usage: null, startedMs: null });
  }
  tickets.sort(byUrgency);
  // 等待中的任務接在最後，依分派順序 (core 給的順序)；已有卡片的任務 (例如等你核准) 不重複
  const shown = new Set(tickets.map((t) => t.taskId));
  const queue = auto.waiting.filter((w) => !shown.has(w.task_id));
  const waits = queue.slice(0, WAIT_LIMIT).map(
    (w): Ticket => ({ key: `w${w.task_id}`, agent: w.agent, session: null, slot: null, taskId: w.task_id, title: w.title, timer: null, approvals: [], stuck: false, active: null, wait: waitReason(w.reason), origin: w.origin ?? null, usage: null, startedMs: null }),
  );
  tickets.push(...waits);

  // 最近完成：新的在前
  const done: DoneItem[] = [...finished]
    .sort((x, y) => y.ended_ms - x.ended_ms || y.task_id - x.task_id)
    .slice(0, DONE_LIMIT)
    .map((f) => doneItem(f, now));

  // core 只列前 100 筆：其餘也算在「另有 n 筆」
  const unlisted = Math.max(0, auto.waiting_total - auto.waiting.length);
  return { counts, tickets, waitingMore: Math.max(0, queue.length - WAIT_LIMIT) + unlisted, activeMore: Math.max(0, (auto.active_total ?? 0) - (auto.active?.length ?? 0)), done };
}

/** 各台主機的合在一起：卡片與它的待核准帶 `host`，順序同單一台 */
export function joinBoards(here: Board, remotes: readonly { host: string; board: Board }[]): Board {
  if (remotes.length === 0) return here;
  const on = <T extends { key: string }>(host: string, x: T): OnHost<T> => ({ ...x, host, key: hostKey(host, x.key) });
  const tickets: Board["tickets"] = [...here.tickets, ...remotes.flatMap(({ host, board }) => board.tickets.map((t) => ({ ...on(host, t), approvals: t.approvals.map((a) => ({ ...a, host })) })))];
  const boards = [here, ...remotes.map((r) => r.board)];
  return {
    counts: sumCounts(boards.map((b) => b.counts), boards.reduce((n, b) => n + b.counts.approvals, 0)),
    tickets: [...tickets.filter((t) => t.wait === null).sort(byUrgency), ...tickets.filter((t) => t.wait !== null)],
    waitingMore: boards.reduce((n, b) => n + b.waitingMore, 0),
    activeMore: boards.reduce((n, b) => n + b.activeMore, 0),
    done: [...here.done, ...remotes.flatMap(({ host, board }) => board.done.map((d) => on(host, d)))].sort((x, y) => y.endedMs - x.endedMs).slice(0, DONE_LIMIT),
  };
}

/**
 * 滑鼠停在卡片區時固定順序 (避免自動更新讓要按的卡片移位)：
 * 照上一次畫面的順序排，新出現的卡片接在後面 (維持自身順序)，消失的卡片移除。
 */
export function keepOrder<T extends Ticket>(tickets: readonly T[], prev: readonly string[]): T[] {
  const at = new Map(prev.map((k, i) => [k, i]));
  return tickets
    .map((t, i) => ({ t, i }))
    .sort((x, y) => (at.get(x.t.key) ?? prev.length + x.i) - (at.get(y.t.key) ?? prev.length + y.i))
    .map((x) => x.t);
}

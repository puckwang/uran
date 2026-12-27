import taskRunRs from "../../../../core/src/commands/task_run.rs?raw";
import { describe, expect, it } from "vitest";
import type { AgentView, ApprovalView, AutoActive, AutoRunView, AutoStatusView, FinishedView } from "../src/api/types";
import { ago, buildBoard, busyAgents, ticketState, DONE_LIMIT, earliest, joinBoards, keepOrder, secondsUntil, needsYou, resultText, workerName, waitReason, WAIT_LIMIT, type Ticket, compactCount, formatUsd, usageTip, originText, originLabel } from "../src/lib/board";

// 本地時間 2026-12-06 15:00:00 (與時區無關)
const NOW = new Date(2026, 11, 6, 15, 0, 0).getTime();
const MIN = 60_000;

const run = (run_id: number, agent: string, task_id: number, startedAgo: number, endedAgo: number | null, result: string | null = null): AutoRunView => ({
  run_id,
  agent,
  session: run_id.toString(16).padStart(16, "0"),
  // 4 的倍數為 0 (舊紀錄，沒有編號)
  slot: run_id % 4,
  task_id,
  task_title: `T${task_id}`,
  started_ms: NOW - startedAgo * MIN,
  ended_ms: endedAgo === null ? null : NOW - endedAgo * MIN,
  result,
});

/** core 的 finished：Auto 執行結束的任務 (結果去掉前綴，任務沒有結束的照執行的結果) */
const fin = (r: AutoRunView): FinishedView => {
  const m = /^(done|failed|cancelled)\s*(?::\s*([\s\S]*))?$/.exec(r.result ?? "");
  return { task_id: r.task_id, title: r.task_title, agent: r.agent, status: m ? m[1]! : "stopped", result: m ? (m[2] ?? null) : r.result, ended_ms: r.ended_ms!, source: "auto", origin: null, run: r };
};
const finished = (runs: AutoRunView[]) => runs.filter((r) => r.ended_ms !== null).map(fin);

const agentView = (name: string, sessions: number, stuck: number | null = null): AgentView => ({
  name,
  state: "working",
  task_id: stuck,
  task_title: stuck === null ? null : `T${stuck}`,
  environment: "default",
  sessions,
  stuck_task: stuck,
  configured: true,
});

const approval = (id: number, agent: string, task_id: number, expiresInMin: number, status = "pending", action = "push ci"): ApprovalView => ({
  id,
  action,
  agent,
  task_id,
  summary: `第一行 ${id}\n第二行`,
  status,
  created: new Date(NOW - MIN).toISOString(),
  expires: new Date(NOW + expiresInMin * MIN).toISOString(),
});

function status(): AutoStatusView {
  const s = base();
  s.finished = finished(s.history);
  return s;
}

function base(): AutoStatusView {
  return {
    agents: [
      { name: "dev", environment: "default", running: [run(10, "dev", 101, 5, null), run(11, "dev", 102, 14, null)] },
      { name: "rev", environment: "default", running: [run(12, "rev", 103, 11, null)] },
      { name: "iss", environment: "default", running: [run(13, "iss", 104, 1, null)] },
    ],
    turn_minutes: 15,
    gitlab_ready: true,
    waiting_total: 5,
    waiting: [
      { task_id: 201, title: "W1", agent: "dev", reason: "忙碌 4/4" },
      { task_id: 202, title: "W2", agent: null, reason: "沒有 Agent 的規則符合" },
      { task_id: 203, title: "W3", agent: "rev", reason: "Auto 沒開" },
      { task_id: 204, title: "W4", agent: "dev", reason: "保留中" },
      { task_id: 205, title: "W5", agent: "ghost", reason: "Auto 沒開" },
    ],
    history: [
      run(13, "iss", 104, 1, null),
      run(9, "dev", 90, 30, 20, "done: 開 MR !7\n細節"),
      run(8, "dev", 80, 40, 25, "failed: 測試失敗"),
      run(7, "rev", 70, 50, 2, "done: approve"),
      // 昨天結束：不算今日
      run(6, "dev", 60, 24 * 60, 16 * 60, "done: 昨天"),
    ],
    finished: [],
    today_done: 2,
    today_failed: 1,
  };
}

describe("buildBoard", () => {
  const b = buildBoard(status(), [agentView("dev", 3), agentView("rev", 1, 150), agentView("iss", 0)], [approval(1, "dev", 102, 5), approval(2, "rev", 0, 2), approval(3, "dev", 101, 1, "approved")], NOW);

  it("狀態列：等待中、處理中、待核准 (只算 pending)、今天已完成與已失敗 (core 計算)", () => {
    expect(b.counts).toEqual({ waiting: 5, running: 4, approvals: 2, done: 2, failed: 1 });
  });

  it("任務卡：需要處理的在前 (先到期的在前，卡住最後)，其餘跑最久的在前；沒有對應執行的待核准另成一張", () => {
    expect(b.tickets.map((t) => [t.key, t.taskId, t.approvals.map((a) => a.id), t.stuck, needsYou(t)])).toEqual([
      ["a2", null, [2], false, true],
      ["r11", 102, [1], false, true],
      ["srev", 150, [], true, true],
      ["r12", 103, [], false, false],
      ["r10", 101, [], false, false],
      ["r13", 104, [], false, false],
      // 等待中的任務接在最後，照 core 給的順序
      ["w201", 201, [], false, false],
      ["w202", 202, [], false, false],
      ["w203", 203, [], false, false],
      ["w204", 204, [], false, false],
      ["w205", 205, [], false, false],
    ]);
    // 處理的 session 與編號只有 Auto 執行有
    expect(b.tickets.slice(0, 6).map((t) => workerName(t.agent!, t.slot))).toEqual(["rev", "dev-3", "rev", "rev", "dev-2", "iss-1"]);
    expect(b.tickets.slice(0, 6).map((t) => t.session)).toEqual([null, "000000000000000b", null, "000000000000000c", "000000000000000a", "000000000000000d"]);
    expect(b.tickets.slice(6).map((t) => t.agent)).toEqual(["dev", null, "rev", "dev", "ghost"]);
    expect(b.tickets.slice(6).every((t) => t.wait !== null && t.timer === null && t.session === null)).toBe(true);
    expect(b.waitingMore).toBe(0);
    expect(b.tickets.find((t) => t.key === "srev")!.title).toBe("T150");
  });

  it("計時：已執行、比例、剩餘、琥珀與超時 (回合時限 turn_minutes)；0 分鐘時比例 1、超時", () => {
    const timer = (k: string) => b.tickets.find((t) => t.key === k)!.timer;
    expect(timer("r11")).toEqual({ elapsed: 840, ratio: 840 / 900, left: 60, warn: true, overtime: false });
    expect(timer("r12")).toEqual({ elapsed: 660, ratio: 660 / 900, left: 240, warn: false, overtime: false });
    expect(timer("r10")).toEqual({ elapsed: 300, ratio: 300 / 900, left: 600, warn: false, overtime: false });
    expect(timer("r13")).toEqual({ elapsed: 60, ratio: 60 / 900, left: 840, warn: false, overtime: false });
    expect(timer("a2")).toBeNull();
    const zero = buildBoard({ ...status(), turn_minutes: 0 }, [], [], NOW).tickets.find((t) => t.key === "r13")!.timer;
    expect(zero).toEqual({ elapsed: 60, ratio: 1, left: 0, warn: true, overtime: true });
  });

  it("卡住：同一個 Agent 已有這個任務的執行時不算卡住 (兩個 API 分開輪詢)", () => {
    const s = status();
    const x = buildBoard(s, [agentView("dev", 2, 101)], [], NOW);
    expect(x.tickets.filter((t) => t.stuck)).toEqual([]);
  });

  it("琥珀：剩餘少於 120 秒；超時：到達上限的那一刻", () => {
    const s = status();
    s.agents = [{ name: "dev", environment: "default", running: [run(1, "dev", 1, 13, null)] }];
    const at = (ms: number) => buildBoard(s, [], [], NOW + ms).tickets[0]!.timer!;
    expect(at(0)).toMatchObject({ left: 120, warn: false, overtime: false });
    expect(at(1)).toMatchObject({ left: 119, warn: true, overtime: false });
    expect(at(2 * MIN - 500)).toMatchObject({ left: 0, warn: true, overtime: false });
    expect(at(2 * MIN)).toMatchObject({ left: 0, warn: true, overtime: true });
  });

  it("最近完成：只取已結束的，新的在前，結果去掉前綴只留第一行", () => {
    expect(b.done.map((d) => [d.run!.run_id, d.outcome, d.text, d.seconds, d.ago])).toEqual([
      [7, "done", "approve", 48 * 60, 120],
      [9, "done", "開 MR !7", 600, 1200],
      [8, "failed", "測試失敗", 900, 1500],
      [6, "done", "昨天", 8 * 3600, 16 * 3600],
    ]);
  });

  it(`最近完成最多 ${DONE_LIMIT} 筆`, () => {
    const s = status();
    s.history = Array.from({ length: 15 }, (_, i) => run(100 + i, "dev", 300 + i, 60, 59 - i, "done: ok"));
    s.finished = finished(s.history);
    const d = buildBoard(s, [], [], NOW).done;
    expect(d.length).toBe(12);
    expect(d[0]!.run!.run_id).toBe(114);
    expect(d[11]!.run!.run_id).toBe(103);
  });

  it("沒有資料", () => {
    expect(buildBoard({ agents: [], turn_minutes: 300, gitlab_ready: false, waiting: [], waiting_total: 0, history: [], finished: [], today_done: 0, today_failed: 0 }, [], [], NOW)).toEqual({ counts: { waiting: 0, running: 0, approvals: 0, done: 0, failed: 0 }, tickets: [], waitingMore: 0, activeMore: 0, done: [] });
  });
});

describe("處理中但沒有任務回合的任務 (Thread、在對話中接手的)", () => {
  const act = (task_id: number, state: AutoActive["state"], agent = "dev"): AutoActive => ({ task_id, title: `A${task_id}`, agent, state, chat_id: state === "session" || state === "stuck" ? null : `c${task_id}` });
  const empty = (active: AutoActive[], patch: Partial<AutoStatusView> = {}): AutoStatusView => ({ ...status(), agents: [], waiting: [], waiting_total: 0, history: [], finished: [], active, active_total: active.length, ...patch });

  it("各一張卡：要你處理的在前，回合已結束的 (待審查、閒置) 在後；狀態與數量", () => {
    const x = buildBoard(empty([act(8, "idle"), act(7, "review"), act(6, "running"), act(5, "queued"), act(4, "waiting"), act(3, "failed"), act(2, "stuck"), act(1, "session")]), [], [], NOW);
    expect(x.tickets.map((t) => [t.taskId, ticketState(t).text, ticketState(t).tone, needsYou(t)])).toEqual([
      [2, "卡住", "bad", true],
      [3, "失敗", "bad", true],
      [4, "等你回答", "ask", true],
      [1, "處理中", "run", false],
      [5, "已排入", "wait", false],
      [6, "處理中", "run", false],
      [7, "待審查", "ok", false],
      [8, "閒置", "wait", false],
    ]);
    expect(x.counts).toMatchObject({ running: 8, waiting: 0 });
    expect(x.tickets.find((t) => t.taskId === 6)!.active).toEqual({ state: "running", chatId: "c6" });
  });

  it("等配額重置的任務：顯示為等待，不算要你處理、不算 Agent 忙碌", () => {
    const auto = empty([act(9, "quota")]);
    const t = buildBoard(auto, [], [], NOW).tickets[0]!;
    expect([ticketState(t).text, ticketState(t).tone, needsYou(t)]).toEqual(["等配額重置", "wait", false]);
    expect(t.active).toEqual({ state: "quota", chatId: "c9" });
    expect(busyAgents(auto)).toEqual([]);
  });

  it("待核准併在同一張 (不另開一張)，有待核准時不算卡住；別的 Agent 的不併", () => {
    const x = buildBoard(empty([act(4, "running"), act(2, "stuck")]), [], [approval(1, "dev", 4, 30), approval(2, "dev", 2, 40), approval(3, "rev", 4, 50)], NOW);
    expect(x.tickets.map((t) => [t.key, t.approvals.map((a) => a.id), t.stuck, ticketState(t).text])).toEqual([
      ["t4", [1], false, "待核准"],
      ["t2", [2], false, "待核准"],
      ["a3", [3], false, "待核准"],
    ]);
  });

  it("agents.list 的卡住任務不重複列；總數以 core 的為準；舊版 core 沒有 active", () => {
    const x = buildBoard(empty([act(2, "stuck")], { active_total: 130 }), [agentView("dev", 2, 2)], [], NOW);
    expect(x.tickets.map((t) => t.key)).toEqual(["t2"]);
    expect(x.counts.running).toBe(130);
    expect(x.activeMore).toBe(129);
    expect(buildBoard(empty([], { active: undefined, active_total: undefined }), [], [], NOW).counts.running).toBe(0);
  });

  it("執行中的 Agent：任務回合與進行中的合計，排入、待審查、閒置、失敗、卡住不算", () => {
    const s = empty([act(1, "running"), act(2, "waiting", "rev"), act(3, "session"), act(4, "idle", "x"), act(5, "queued", "x"), act(6, "stuck", "x"), act(7, "review", "x"), act(8, "failed", "x")]);
    s.agents = [{ name: "dev", environment: "default", running: [run(1, "dev", 9, 1, null)] }, { name: "z", environment: "default", running: [] }];
    expect(busyAgents(s)).toEqual([{ name: "dev", count: 3 }, { name: "rev", count: 1 }]);
  });
});

describe("earliest", () => {
  it("最先到期的一筆；同時到期取 id 小的；讀不出期限的排最後；空的為 null", () => {
    const x = approval(5, "dev", 1, 30);
    const y = approval(3, "dev", 1, 10);
    const z = approval(4, "dev", 1, 10);
    const bad = { ...approval(1, "dev", 1, 0), expires: "?" };
    expect(earliest([x, z, bad, y])?.id).toBe(3);
    expect(earliest([bad, x])?.id).toBe(5);
    expect(earliest([])).toBeNull();
  });
});

describe("等待中", () => {
  it("原因：core 的 waiting_reason 送的每一句都有畫面文字，要你處理的標 attention", () => {
    const start = taskRunRs.indexOf("pub const CHECKING_ITEM");
    const body = taskRunRs.slice(start, taskRunRs.indexOf("\n}\n", taskRunRs.indexOf("pub fn waiting_reason")));
    const sent = [...body.matchAll(/"([^"\n]{12,})"/g)].map((m) => m[1]!.replace(/\{a\}/g, "held-bot")).flatMap((x) => (x.startsWith("{untrusted}") ? [x.slice(11), `untrusted; ${x.slice(11)}`] : [x]));
    expect(body).toContain('"untrusted; "');
    expect(Object.fromEntries(sent.map((x) => [x, waitReason(x)]))).toEqual({
      "held (checking the item on GitLab; it starts after the check)": { text: "正在向 GitLab 確認，之後開始", attention: false },
      "held (waiting for the user's answer: uran task questions)": { text: "保留中，等你回答", attention: true },
      "held (waiting for the user's approval)": { text: "保留中，等你確認", attention: true },
      "the GitLab connector (oberon) is not connected": { text: "GitLab connector 未連線", attention: true },
      "assigned to held-bot: start it, or tell held-bot to take it in a chat": { text: "已指派，還沒開始", attention: false },
      "untrusted; assigned to held-bot: start it, or tell held-bot to take it in a chat": { text: "不受信任，等你確認後開始", attention: true },
      "not assigned: assign it to an agent, or tell an agent to take it in a chat": { text: "未指派，等你指派給 Agent", attention: true },
      "untrusted; not assigned: assign it to an agent, or tell an agent to take it in a chat": { text: "不受信任且未指派，等你處理", attention: true },
    });
  });
  it("認不得的照原樣 (部分符合、大小寫不同、前後多字)", () => {
    for (const r of ["", "something new", "Not assigned: assign it to an agent, or tell an agent to take it in a chat", "assigned to Dev: start it, or tell Dev to take it in a chat", "x held (waiting for the user's approval)"]) expect(waitReason(r)).toEqual({ text: r, attention: false });
  });

  it(`最多 ${WAIT_LIMIT} 張，其餘算在 waitingMore；已有卡片的任務 (例如等你核准) 不重複`, () => {
    const s = status();
    s.waiting = Array.from({ length: 15 }, (_, i) => ({ task_id: 400 + i, title: `W${i}`, agent: "dev", reason: "assigned to dev: start it, or tell dev to take it in a chat" }));
    s.waiting.unshift({ task_id: 102, title: "已在執行", agent: "dev", reason: "held (waiting for the user's approval)" });
    const x = buildBoard(s, [], [], NOW);
    const w = x.tickets.filter((t) => t.wait);
    expect(w.length).toBe(WAIT_LIMIT);
    expect(w[0]!.taskId).toBe(400);
    expect(x.waitingMore).toBe(15 - WAIT_LIMIT);
    expect(x.counts.waiting).toBe(16);
  });

  it("core 只列前 100 筆：沒列出的也算在 waitingMore 與等待數", () => {
    const s = status();
    s.waiting = Array.from({ length: 100 }, (_, i) => ({ task_id: 400 + i, title: `W${i}`, agent: "dev", reason: "assigned to dev: start it, or tell dev to take it in a chat" }));
    s.waiting_total = 135;
    const x = buildBoard(s, [], [], NOW);
    // 100 筆中 12 張卡、88 筆沒顯示，另有 35 筆 core 沒列出
    expect(x.waitingMore).toBe(88 + 35);
    expect(x.counts.waiting).toBe(135);
  });
});

describe("結果", () => {
  it("最近完成：只有 failed 算失敗，daemon 停止、取消為其他 (灰色)；編號由 core 給 (0 為沒有編號)", () => {
    const s = status();
    s.history = [run(21, "dev", 1, 10, 1, "auto: the core daemon restarted"), run(22, "dev", 2, 10, 2, "cancelled: auto: stopped"), run(23, "dev", 3, 10, 3, "done")];
    s.finished = finished(s.history);
    const x = buildBoard(s, [], [], NOW);
    expect(x.done.map((d) => [d.run!.run_id, d.outcome, d.label, d.text, d.slot])).toEqual([
      [21, "other", "已停止", "core daemon 重新啟動", 1],
      [22, "other", "已取消", "已取消：Auto 已停止", 2],
      [23, "done", "完成", "", 3],
    ]);
    expect(buildBoard(status(), [], [], NOW).done.map((d) => d.slot)).toEqual([3, 1, null, 2]);
  });
});

describe("完成序列以任務結束為準", () => {
  it("對話、session 完成的任務也列出；沒有執行就沒有用時", () => {
    const s = base();
    s.finished = [
      { task_id: 31, title: "對話完成", agent: "dev", status: "done", result: "開 MR !9", ended_ms: NOW - 2 * MIN, source: "chat" },
      { task_id: 32, title: "session 失敗", agent: "rev", status: "failed", result: "測試失敗\n細節", ended_ms: NOW - 3 * MIN, source: "session" },
      { task_id: 33, title: "取消", agent: null, status: "cancelled", result: null, ended_ms: NOW - 4 * MIN, source: "session" },
    ];
    const x = buildBoard(s, [], [], NOW);
    expect(x.done.map((d) => [d.taskId, d.source, d.outcome, d.text, d.seconds, d.key])).toEqual([
      [31, "chat", "done", "開 MR !9", null, "t31"],
      [32, "session", "failed", "測試失敗", null, "t32"],
      [33, "session", "other", "已取消", null, "t33"],
    ]);
  });
});

describe("joinBoards", () => {
  it("各台的同編號各一張，待核准帶主機，數量相加；沒有其他主機時是同一個物件", () => {
    const one = () => buildBoard(status(), [agentView("reviewer", 1)], [approval(9, "reviewer", 2, 30)], NOW);
    const here = one();
    expect(joinBoards(here, [])).toBe(here);
    const all = joinBoards(here, [{ host: "a", board: one() }]);
    expect(all.tickets).toHaveLength(here.tickets.length * 2);
    expect(new Set(all.tickets.map((t) => t.key)).size).toBe(all.tickets.length);
    for (const t of all.tickets) for (const x of t.approvals) expect(x.host).toBe(t.host);
    expect(all.counts).toEqual(Object.fromEntries(Object.entries(here.counts).map(([k, n]) => [k, n * 2])));
    // 等待中的都在後面
    const waits = all.tickets.map((t) => t.wait !== null);
    expect(waits).toEqual([...waits].sort((x, y) => Number(x) - Number(y)));
    expect(all.done.map((d) => d.endedMs)).toEqual([...all.done.map((d) => d.endedMs)].sort((x, y) => y - x));
    expect(all.done.length).toBeLessThanOrEqual(DONE_LIMIT);
  });
});

describe("keepOrder", () => {
  const tk = (key: string): Ticket => ({ key, agent: "a", session: null, slot: null, taskId: null, title: null, timer: null, approvals: [], stuck: false, active: null, wait: null, origin: null, usage: null, startedMs: null });
  const keys = (ts: Ticket[]) => ts.map((t) => t.key);

  it("照上次的順序，新的接在後面 (維持自身順序)，消失的移除", () => {
    expect(keys(keepOrder([tk("c"), tk("a"), tk("x"), tk("b"), tk("y")], ["a", "b", "c", "d"]))).toEqual(["a", "b", "c", "x", "y"]);
  });

  it("沒有上次的順序時不變", () => {
    expect(keys(keepOrder([tk("b"), tk("a")], []))).toEqual(["b", "a"]);
  });
});

describe("格式", () => {
  it("ago", () => {
    expect(ago(0)).toBe("剛剛");
    expect(ago(59)).toBe("剛剛");
    expect(ago(60)).toBe("1 分前");
    expect(ago(3599)).toBe("59 分前");
    expect(ago(3600)).toBe("1 小時前");
    expect(ago(86399)).toBe("23 小時前");
    expect(ago(86400)).toBe("1 天前");
  });

  it("resultText", () => {
    expect(resultText(null)).toBe("");
    expect(resultText("done: 開 MR\n第二行")).toBe("開 MR");
    expect(resultText("failed:逾時")).toBe("逾時");
    expect(resultText("done")).toBe("");
    expect(resultText("其他")).toBe("其他");
    expect(resultText("doneness check")).toBe("doneness check");
    expect(resultText("failed_over")).toBe("failed_over");
    // 任務沒有結束的執行：狀態已在標籤，任務被重新開始時附上這次執行怎麼結束的 (core 的 task_run.rs)
    expect(resultText("queued: task: the agent finished")).toBe("agent 結束但沒有完成任務");
    expect(resultText("claimed: task: the task is no longer claimed by auto-1")).toBe("任務已不由 auto-1 處理");
    expect(resultText("superseded: task: the task was started again")).toBe("任務已重新開始");
    expect(resultText("superseded: task: the agent finished")).toBe("任務已重新開始 (agent 結束但沒有完成任務)");
    expect(resultText("done: superseded: x")).toBe("superseded: x");
  });

  it("secondsUntil", () => {
    expect(secondsUntil(new Date(NOW + 49 * MIN + 30_000).toISOString(), NOW)).toBe(49 * 60 + 30);
    expect(secondsUntil(new Date(NOW - MIN).toISOString(), NOW)).toBe(0);
    // 不足 1 秒算 1 秒 (到期那一刻前都還能決定)；到期當下為 0
    expect(secondsUntil(new Date(NOW + 400).toISOString(), NOW)).toBe(1);
    expect(secondsUntil(new Date(NOW).toISOString(), NOW)).toBe(0);
    // 讀不出的期限為 null (期限不明)，與排序一致 (排最後)
    expect(secondsUntil("不是時間", NOW)).toBeNull();
    expect(secondsUntil("", NOW)).toBeNull();
    expect(secondsUntil("1700000000", NOW)).toBeNull();
  });
});

describe("originText", () => {
  const o = (kind: string, project: string | null, iid: number | null) => ({ kind, project, iid, url: null });
  it("MR 用 !、Issue 用 #；沒有專案只顯示 iid；手動只有類型", () => {
    expect(originText(o("mr", "g/p", 12))).toEqual({ kind: "MR", ref: "g/p!12" });
    expect(originText(o("issue", "g/p", 3))).toEqual({ kind: "Issue", ref: "g/p#3" });
    expect(originText(o("repo", "g/p", null))).toEqual({ kind: "Repo", ref: "g/p" });
    expect(originText(o("mr", null, 5))).toEqual({ kind: "MR", ref: "!5" });
    expect(originText(o("manual", null, null))).toEqual({ kind: "手動", ref: null });
    expect(originText(o("other", null, null))).toEqual({ kind: "other", ref: null });
  });
});

describe("compactCount", () => {
  it("小數一位無條件捨去，100 以上不顯示小數", () => {
    expect(compactCount(0)).toBe("0");
    expect(compactCount(999)).toBe("999");
    expect(compactCount(1000)).toBe("1k");
    expect(compactCount(1099)).toBe("1k");
    expect(compactCount(1250)).toBe("1.2k");
    expect(compactCount(99_999)).toBe("99.9k");
    expect(compactCount(123_456)).toBe("123k");
    expect(compactCount(999_999)).toBe("999k");
    expect(compactCount(1_000_000)).toBe("1M");
    expect(compactCount(12_345_678)).toBe("12.3M");
    expect(compactCount(-1)).toBe("—");
    expect(compactCount(Number.NaN)).toBe("—");
  });
});

describe("originLabel", () => {
  const o = (kind: string, project: string | null, iid: number | null) => ({ kind, project, iid, url: null });
  it("有 ref 顯示 ref，否則顯示類型 (不會是 [object Object])", () => {
    expect(originLabel(o("mr", "g/p", 12))).toBe("g/p!12");
    expect(originLabel(o("repo", "g/p", null))).toBe("g/p");
    expect(originLabel(o("manual", null, null))).toBe("手動");
  });
});

describe("formatUsd、usageTip", () => {
  it("百萬分之一 USD 換成金額：1 以上兩位小數，以下四位；0 與沒有時為 null", () => {
    expect(formatUsd(1_234_567)).toBe("$1.23");
    expect(formatUsd(12_345)).toBe("$0.0123");
    expect(formatUsd(0)).toBeNull();
    expect(formatUsd(undefined)).toBeNull();
    expect(formatUsd(Number.NaN)).toBeNull();
  });
  it("提示列出四種 token 與金額", () => {
    expect(usageTip({ input_tokens: 1200, output_tokens: 34, cache_read_tokens: 56789, cache_creation_tokens: 10, cost_micro_usd: 375_000 })).toBe(
      "輸入 1,200、輸出 34、快取讀取 56,789、快取寫入 10、金額 $0.3750 (hook 回報，僅供參考)",
    );
    expect(usageTip({ input_tokens: 1, output_tokens: 2 })).toBe("輸入 1、輸出 2、快取讀取 0、快取寫入 0 (hook 回報，僅供參考)");
  });
});

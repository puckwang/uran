import { describe, expect, it } from "vitest";
import type { AutoStatusView } from "../src/api/types";
import { autoCounts } from "../src/lib/board";
import { compactLabel, sideApprovalsOpen, stateLabel, stateLink, TOP_STATES } from "../src/lib/topbar";
import { parseRoute } from "../src/lib/router";

const CHAT = "00000000-0000-4000-8000-000000000001";

describe("頂列的狀態", () => {
  it("順序與名稱：等待中、處理中、待核准、今天完成、今天失敗", () => {
    expect(TOP_STATES.map((s) => s.label)).toEqual(["等待中", "處理中", "待核准", "今天完成", "今天失敗"]);
    expect(TOP_STATES.map((s) => s.short)).toEqual(["等待", "處理中", "待核准", "完成", "失敗"]);
    expect(stateLabel(TOP_STATES[3]!, 6)).toBe("今天完成 6");
  });

  it("等待中、處理中到任務頁的未結束；完成、失敗到全部", () => {
    const route = { page: "overview" } as const;
    expect(stateLink("waiting", route, false)).toBe("#/tasks");
    expect(stateLink("running", route, false)).toBe("#/tasks");
    expect(stateLink("done", route, false)).toBe("#/tasks?status=all");
    expect(stateLink("failed", route, true)).toBe("#/tasks?status=all");
    // 帶的篩選是任務頁認得的
    expect(parseRoute("#/tasks?status=all")).toMatchObject({ page: "tasks", filter: { status: "all", q: "" } });
  });

  it("待核准：其他頁開核准頁；寬螢幕的單一對話開右分割，開著時再按一次關閉", () => {
    expect(stateLink("approvals", { page: "tasks", id: null }, false)).toBe("#/approvals");
    expect(stateLink("approvals", { page: "chats", id: null }, false)).toBe("#/approvals");
    expect(stateLink("approvals", { page: "chats", id: CHAT }, false)).toBe(`#/chats/${CHAT}?side=approvals`);
    const open = { page: "chats", id: CHAT, side: "approvals" } as const;
    expect(sideApprovalsOpen(open, false)).toBe(true);
    expect(stateLink("approvals", open, false)).toBe(`#/chats/${CHAT}`);
    // Thread 開在右分割時：換成核准
    expect(stateLink("approvals", { page: "chats", id: CHAT, side: "00000000-0000-4000-8000-000000000002" }, false)).toBe(`#/chats/${CHAT}?side=approvals`);
    // 窄螢幕不分割：一律核准頁
    expect(stateLink("approvals", { page: "chats", id: CHAT }, true)).toBe("#/approvals");
    expect(sideApprovalsOpen(open, true)).toBe(false);
  });

  it("窄螢幕合併的按鈕：處理中與待核准數", () => {
    expect(compactLabel({ waiting: 3, running: 2, approvals: 1, done: 6, failed: 1 })).toBe("狀態：處理中 2，待核准 1");
  });
});

describe("autoCounts", () => {
  const auto = (over: Partial<AutoStatusView>): AutoStatusView => ({
    agents: [],
    turn_minutes: 15,
    gitlab_ready: true,
    waiting: [],
    waiting_total: 0,
    history: [],
    finished: [],
    today_done: 0,
    today_failed: 0,
    ...over,
  });
  it("處理中為所有 Agent 的執行數；等待中取列出的與總數較大的；完成、失敗為今天的", () => {
    const run = { run_id: 1, agent: "a", session: "", slot: 1, task_id: 1, task_title: null, started_ms: 0, ended_ms: null, result: null };
    const a = auto({
      agents: [
        { name: "a", running: [run, { ...run, run_id: 2 }] },
        { name: "b", running: [{ ...run, run_id: 3 }] },
      ] as unknown as AutoStatusView["agents"],
      waiting: [{ task_id: 7, title: null, agent: null, reason: "" }] as unknown as AutoStatusView["waiting"],
      waiting_total: 120,
      today_done: 6,
      today_failed: 1,
    });
    expect(autoCounts(a, 2)).toEqual({ waiting: 120, running: 3, approvals: 2, done: 6, failed: 1 });
    expect(autoCounts(auto({ waiting: a.waiting, waiting_total: 0 }), 0)).toEqual({ waiting: 1, running: 0, approvals: 0, done: 0, failed: 0 });
  });
});

import { describe, expect, it } from "vitest";
import type { ChatView, TaskView } from "../src/api/types";
import { eventText, isInternalEvent, isRepoTask, sourceCounts, sourceGroup, sourceLabel, taskChat, taskKind, threadOrder, waitingText } from "../src/lib/taskList";

const task = (id: number, patch: Partial<TaskView> = {}): TaskView => ({ id, title: `t${id}`, body: "", status: "queued", source: "user", agent: null, untrusted: false, created: "2026-12-21T10:00:00Z", updated: "2026-12-21T10:00:00Z", ...patch });
const chat = (id: string, patch: Partial<ChatView> = {}): ChatView => ({ id, agent: "main", environment: "default", origin: "web", state: "idle", task_id: null, title: `c-${id}`, turn: 1, created_ms: 0, updated_ms: 0, permits: [], ...patch });

describe("任務頁：repo 任務不列", () => {
  it("clone、push 自動建的 repo 任務 (source 為 repo) 篩掉；其他來源保留 (大小寫不同不算)", () => {
    expect(isRepoTask(task(1, { source: "repo" }))).toBe(true);
    for (const s of ["user", "gitlab", "mr", "issue", "agent", "Repo", "repo "]) expect(isRepoTask(task(1, { source: s })), s).toBe(false);
  });
});

describe("任務頁：類型、來源、對話", () => {
  it("類型：MR、Issue，其他為自訂", () => {
    expect(taskKind(task(1, { source: "mr" }))).toBe("MR");
    expect(taskKind(task(1, { source: "issue" }))).toBe("Issue");
    expect(taskKind(task(1, { source: "gitlab" }))).toBe("自訂");
    expect(taskKind(task(1, { source: "user" }))).toBe("自訂");
  });

  it("對話：任務帶的 chat_id 優先，否則為 claim 它的對話 (最近有活動的)；Thread 帶主對話的標題", () => {
    const chats = [chat("p", { title: "修登入逾時" }), chat("a", { task_id: 5, updated_ms: 1 }), chat("b", { task_id: 5, updated_ms: 2, parent: "p" })];
    expect(taskChat(task(5), chats)).toEqual({ id: "b", thread: true, parentTitle: "修登入逾時" });
    expect(taskChat(task(5, { chat_id: "a" }), chats)).toEqual({ id: "a", thread: false, parentTitle: null });
    expect(taskChat(task(6), chats)).toBeNull();
    // chat_id 不在清單 (已封存很久等)：仍連過去
    expect(taskChat(task(6, { chat_id: "zz", chat_title: "主" }), chats)).toEqual({ id: "zz", thread: true, parentTitle: "主" });
  });

  it("來源：Thread #父任務、主對話 · 標題、GitLab (含 MR、Issue)、手動、Agent", () => {
    const thread = { id: "b", thread: true, parentTitle: "修登入逾時" };
    expect(sourceLabel(task(1, { parent: 12 }), thread)).toBe("Thread #12");
    expect(sourceLabel(task(1), thread)).toBe("主對話 · 修登入逾時");
    expect(sourceLabel(task(1, { chat_title: "X" }), null)).toBe("主對話");
    expect(sourceLabel(task(1, { source: "gitlab" }), null)).toBe("GitLab");
    expect(sourceLabel(task(1, { source: "mr" }), null)).toBe("GitLab");
    expect(sourceLabel(task(1, { source: "user" }), null)).toBe("手動");
    expect(sourceLabel(task(1, { source: "user" }), { id: "a", thread: false, parentTitle: null })).toBe("手動");
    expect(sourceLabel(task(1, { source: "agent" }), null)).toBe("Agent");
    expect(sourceGroup(task(1, { source: "agent" }), null)).toBe("other");
  });

  it("Thread 的任務接在父任務下方並縮排；父任務不在清單時照原位置；成環時不漏列", () => {
    const rows = [task(10), task(20), task(11, { parent: 10 }), task(12, { parent: 11 }), task(30, { parent: 99 })];
    expect(threadOrder(rows).map((r) => [r.task.id, r.depth])).toEqual([
      [10, 0],
      [11, 1],
      [12, 2],
      [20, 0],
      [30, 0],
    ]);
    const loop = [task(1, { parent: 2 }), task(2, { parent: 1 }), task(3, { parent: 3 })];
    expect(threadOrder(loop).map((r) => r.task.id).sort()).toEqual([1, 2, 3]);
  });

  it("流程列的來源：近 24 小時建立的，repo 任務與建立時間無法解析的不算", () => {
    const now = Date.parse("2026-12-21T12:00:00Z");
    const tasks = [
      task(1, { source: "gitlab" }),
      task(2, { source: "mr" }),
      task(3, { source: "user" }),
      task(4, { parent: 1 }),
      task(5, { source: "repo" }),
      task(6, { source: "user", created: "2026-12-20T11:59:59Z" }),
      task(7, { source: "user", created: "bad" }),
      task(8, { source: "agent" }),
    ];
    expect(sourceCounts(tasks, [], now)).toEqual({ chat: 1, gitlab: 2, user: 1, other: 1 });
  });
});

it("任務事件：動作換成中文，對象照原文，不認得的不變", () => {
  expect(eventText("add")).toBe("建立");
  expect(eventText("added")).toBe("建立");
  expect(eventText("add thread 12")).toBe("開 Thread 任務 12");
  expect(eventText("add mr request for main")).toBe("建立 mr request for main");
  expect(eventText("claim")).toBe("接手");
  expect(eventText("claimed in chat cccccccc")).toBe("在對話中接手 cccccccc");
  expect(eventText("claimed in session 0123")).toBe("在 session 中接手 0123");
  expect(eventText("assign -")).toBe("取消指派");
  expect(eventText("assign main")).toBe("指派給 main");
  expect(eventText("requeue (was failed: x)")).toBe("重新排入 (was failed: x)");
  expect(eventText("approval_failed 3: why")).toBe("核准後執行失敗 3: why");
  expect(eventText("approval_reopened 3: why")).toBe("核准放回等待中 3: why");
  expect(eventText("closed")).toBe("closed");
  expect(eventText("branch_head x")).toBe("branch_head x");
});

it("任務事件：GitLab 狀態通知、Review、draft、分派", () => {
  expect(eventText("notice needs-human")).toBe("待更新 GitLab 狀態：需要人處理");
  expect(eventText("notified done")).toBe("已更新 GitLab 狀態：完成");
  expect(eventText("notify failed working: HTTP 500")).toBe("更新 GitLab 狀態失敗 working: HTTP 500");
  expect(eventText("notify gave up done")).toBe("放棄更新 GitLab 狀態：完成");
  expect(eventText("review request_changes abc")).toBe("Review：要求修改 abc");
  expect(eventText("auto-approved review approve")).toBe("自動核准 Review：核准");
  expect(eventText("comment saved for review 12")).toBe("留言等你審核 12");
  expect(eventText("reviewers saved for review 12")).toBe("Reviewer 等你審核 12");
  expect(eventText("review sends 12")).toBe("你採用 12");
  expect(eventText("review sent 12")).toBe("已送到 GitLab 12");
  expect(eventText("notice constructor")).toBe("待更新 GitLab 狀態 constructor");
  expect(eventText("drafts published 1 of 3 (stopped: x)")).toBe("送出 draft 1 of 3 (stopped: x)");
  expect(eventText("dispatch: waiting: oberon is not connected")).toBe("分派等待中: oberon is not connected");
  expect(isInternalEvent("branch_head uran/x abc")).toBe(true);
  expect(isInternalEvent("mr 7!5 from chat 0f8fad5b-d9cb-469f-a165-70867728950e")).toBe(true);
  expect(isInternalEvent("push uran/x")).toBe(false);
});

it("保留中的任務：說明在等什麼；其他狀態與可以開始的為 null", () => {
  expect(waitingText({ status: "queued", waiting: "checking" })?.tag).toBe("確認中");
  expect(waitingText({ status: "queued", waiting: "answer" })?.tag).toBe("等待回答");
  expect(waitingText({ status: "queued", waiting: "approval" })?.tag).toBe("等待核准");
  expect(waitingText({ status: "queued" })).toBeNull();
  expect(waitingText({ status: "claimed", waiting: "checking" })).toBeNull();
});

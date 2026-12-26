import { describe, expect, it } from "vitest";
import type { ChatView } from "../src/api/types";
import { allAlerts } from "../src/lib/alerts";
import { askingChats, DEFAULT_SHOW, inboxCounts, inboxLabel, kindOf, parseShow, picks, todo, toggleShow, WAITS, WORKING, workOf } from "../src/lib/inbox";
import { APPROVAL_QUERY, approvalQuery, href, parseRoute } from "../src/lib/router";

const alerts = (...kinds: string[]) => allAlerts({ pending: kinds.map((kind) => ({ kind, count: 3 })), outdated: 0, quota: null }, 0);
const chat = (x: Partial<ChatView>) => ({ id: "a", state: "idle", updated_ms: 1, ...x }) as ChatView;

describe("待辦的類別", () => {
  it("提醒分到提問、審核，其他為通知", () => {
    const by = (k: string) => ["decoy", "chat_permit", "questions", "drafts", "claude_review", "learn_review", "proposals", "migration", "start_needed", "uran_update", "notices", "不認得的"].filter((x) => alerts(x).every((a) => kindOf(a) === k));
    expect(by("ask")).toEqual(["questions"]);
    expect(by("review")).toEqual(["decoy", "chat_permit", "drafts", "claude_review", "learn_review", "proposals", "migration"]);
    expect(by("notice")).toEqual(["start_needed", "uran_update", "notices", "不認得的"]);
    // 種類由 core 給：與物件的內建名稱相同時不會變成別的類別
    expect(kindOf(alerts("constructor")[0]!)).toBe("notice");
  });

  it("嚴重的一律在審核：預設的篩選不會藏起來", () => {
    expect(kindOf({ tone: "bad", kind: "notice" })).toBe("review");
    expect(picks(DEFAULT_SHOW)).toContain("review");
  });

  it("筆數：頂列的數字不含提問與通知", () => {
    const c = inboxCounts({ approvals: 1, reviews: 1, restored: 1, memories: 1, databases: 1, confirms: 4, asking: 1, artifacts: 0 }, alerts("chat_permit", "drafts", "uran_update", "questions"));
    expect(c).toEqual({ ask: 2, notice: 1, review: 7, confirm: 4 });
    expect(todo(c)).toBe(11);
    expect(inboxLabel(c)).toBe("待辦：審核 7，追認 4，提問 2，通知 1");
    expect(inboxLabel({ ask: 0, notice: 0, review: 0, confirm: 0 })).toBe("待辦");
  });

  it("顯示哪幾類：開關、全部、固定順序", () => {
    expect(toggleShow(DEFAULT_SHOW, "ask")).toBe("ask,review,confirm");
    expect(toggleShow(toggleShow(DEFAULT_SHOW, "review"), "confirm")).toBe("");
    for (const bad of ["Review", "review,review", "review,", "length"]) expect(parseShow(bad), bad).toBeNull();
  });

  it("寫在網址；不認得的回到預設", () => {
    for (const patch of [{ show: "" }, { show: "ask,notice" }, { status: "done" as const }]) {
      const filter = { ...APPROVAL_QUERY, ...patch };
      expect(parseRoute(href({ page: "approvals", filter }))).toMatchObject({ page: "approvals", filter });
    }
    expect(href({ page: "approvals", filter: APPROVAL_QUERY })).not.toContain("show");
    for (const bad of ["show=", "show=confirm,review", "show=decide", "status=Done", "status=length"]) expect(approvalQuery(bad), bad).toEqual(APPROVAL_QUERY);
  });
});

describe("Agent 還在不在做", () => {
  it("執行中為進行中，其他為等你處理；不知道的不寫", () => {
    const chats = new Map([
      ["a", chat({ state: "running" })],
      ["nas/a", chat({ state: "idle" })],
    ]);
    expect(workOf(chats, undefined, "a")).toBe(WORKING);
    expect(workOf(chats, "nas", "a")).toBe(WAITS);
    expect(workOf(chats, undefined, "b")).toBeNull();
    expect(workOf(chats, undefined, null)).toBeNull();
  });

  it("有提問的對話：停下來等的在前；封存與舊版 core 的不列", () => {
    const list = [chat({ id: "1", asked: true, state: "running", updated_ms: 9 }), chat({ id: "2", asked: true, updated_ms: 1 }), chat({ id: "3", asked: true, state: "closed" }), chat({ id: "4" }), chat({ id: "5", asked: true, updated_ms: 5 })];
    expect(askingChats(list).map((c) => c.id)).toEqual(["5", "2", "1"]);
  });
});

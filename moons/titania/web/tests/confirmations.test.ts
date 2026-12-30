import { afterEach, describe, expect, it } from "vitest";
import protoRs from "../../proto/src/confirmations.rs?raw";
import cmdRs from "../../../../core/src/commands/confirmations.rs?raw";
import storeRs from "../../../../core/src/confirmations.rs?raw";
import webGitlabRs from "../../../../core/src/commands/daemon.rs?raw";
import type { ConfirmationView } from "../src/api/types";
import { foldRows, notedConfirmation, type Item } from "../src/lib/chat";
import { clearChatDrafts, setChatDraft } from "../src/lib/chatDrafts";
import { ANSWER_MAX, canChange, CHANGE_MAX, checkAnswer, countOpen, drafted, draftOf, groupConfirmations, openByChat, tabOf, unansweredFor, unansweredOf, waitingFacts } from "../src/lib/confirmations";
import { errorText } from "../src/lib/coreText";

const view = (x: Partial<ConfirmationView>): ConfirmationView => ({ id: 1, state: "open", agent: "main", question: "q", chose: "c", undo: "u", why: null, others: [], refs: [], files: "a", lead: null, answer: null, note: null, untrusted: false, times: 1, created_ms: 1, updated_ms: 1, chat: "a", title: "t", chat_state: "idle", path: ["a"], from: [], tasks: [], route: "send", reopens_task: null, ...x });
const ids = (gs: { items: ConfirmationView[] }[]) => gs.map((g) => g.items.map((c) => c.id));

const LIST = [
  view({ id: 5, chat: "x", path: ["x"] }),
  view({ id: 4, chat: "a" }),
  view({ id: 3, chat: "a", state: "sending" }),
  view({ id: 2, chat: "a1", path: ["a1", "a"], tasks: [7] }),
  view({ id: 6, chat: "a", state: "later" }),
  view({ id: 7, chat: "a", state: "agreed", updated_ms: 5 }),
  view({ id: 8, chat: "a", state: "withdrawn", updated_ms: 9 }),
];

afterEach(() => clearChatDrafts());

const DATA = { list: LIST, error: null };

describe("側欄的分組與筆數", () => {
  it("目前對話在前，它的 Thread 其次，其他對話在後；同組舊的在前", () => {
    const { here, others } = groupConfirmations(LIST, "open", "a");
    expect([ids(here), ids(others)]).toEqual([[[3, 4], [2]], [[5]]]);
    // 不在對話頁：都依對話分組
    expect(ids(groupConfirmations(LIST, "open", null).others)).toEqual([[2], [3, 4], [5]]);
    // 在 Thread 頁：只有自己的
    expect(ids(groupConfirmations(LIST, "open", "a1").here)).toEqual([[2]]);
    expect(ids(groupConfirmations(LIST, "done", "a").here)).toEqual([[8, 7]]);
    expect(ids(groupConfirmations(LIST, "later", "a").here)).toEqual([[6]]);
  });
  it("筆數只算未回答的；Thread 隱藏時加到主對話", () => {
    expect(countOpen(LIST)).toBe(3);
    expect(countOpen(null)).toBe(0);
    expect(Object.fromEntries(openByChat(LIST, false))).toEqual({ x: 1, a: 2, a1: 1 });
    expect(Object.fromEntries(openByChat(LIST, true))).toEqual({ x: 1, a: 1, a1: 1 });
    expect(["open", "sending", "later", "agreed", "changed", "withdrawn"].map((state) => tabOf({ state }))).toEqual(["open", "open", "later", "done", "done", "done"]);
  });
});

describe("改成…", () => {
  it("只送寫好的；不能送的與已處理的不算", () => {
    for (const c of LIST) setChatDraft(draftOf(c.id), "x");
    setChatDraft(draftOf(4), " \n");
    expect(drafted(LIST).map((c) => c.id)).toEqual([5, 2, 6, 7]);
    expect(canChange({ state: "open", route: "none" })).toBe(false);
  });
  it("長度與字元規則同伺服器", () => {
    expect(protoRs).toContain(`MAX_ANSWER: usize = ${ANSWER_MAX};`);
    expect(checkAnswer("a".repeat(ANSWER_MAX))).toBeNull();
    expect(checkAnswer("問".repeat(667))).not.toBeNull();
    for (const bad of ["", " \n", "a\u202eb", "a\u0000"]) expect(checkAnswer(bad), JSON.stringify(bad)).not.toBeNull();
    expect(checkAnswer("a\n\tb")).toBeNull();
    // macOS 貼上的分解字元：送出前會轉成 NFC
    expect(checkAnswer("cafe\u0301")).toBeNull();
    expect(CHANGE_MAX).toBe(Number(/MAX_CHANGE: usize = (\d+)/.exec(protoRs)?.[1]));
  });
});

describe("核准與 merge 的提醒", () => {
  it("push 與開 MR 才列，依對話 (含 Thread) 或任務對應，含之後再說", () => {
    const a = { action: "gitlab create_mr", task_id: 0, chat: "a" };
    expect(unansweredFor(DATA, a)?.map((c) => c.id)).toEqual([4, 3, 2, 6]);
    expect(unansweredFor(DATA, { ...a, action: "push ci", chat: null, task_id: 7 })?.map((c) => c.id)).toEqual([2]);
    for (const x of [{ ...a, action: "comment" }, { ...a, chat: null }, { ...a, chat: "zz" }]) expect(unansweredFor(DATA, x)).toEqual([]);
    expect(unansweredOf(LIST, [], [])).toEqual([]);
    // 帶進新對話、還沒送到的：原本的對話與它的主對話仍要提醒；送到之後不再列
    const moved = view({ id: 9, chat: "new", path: ["new"], from: ["old", "lead"], state: "sending" });
    expect(["old", "lead", "new", "other"].map((c) => unansweredOf([moved], [], [c]).length)).toEqual([1, 1, 1, 0]);
    expect(unansweredOf([{ ...moved, state: "changed" }], [], ["old"])).toEqual([]);
    // 還在讀的先不列；讀不到的要說明
    expect(unansweredFor({ list: null, error: null }, a)).toEqual([]);
    expect(unansweredFor({ list: null, error: "x" }, a)).toBeNull();
    expect(waitingFacts(null)).toHaveLength(1);
    expect(waitingFacts([])).toEqual([]);
    // 動作名稱與 core 的一致
    for (const n of ['"push ci"', '"gitlab create_mr"']) expect(webGitlabRs).toContain(n);
  });
});

describe("對話中的一行", () => {
  const tool = (x: Partial<Extract<Item, { kind: "tool" }>>): Item => ({ kind: "tool", seq: 1, tool: "mcp__uran__confirm_later", summary: "", input: JSON.stringify({ action: "add", question: "多久？", chose: "c", undo: "u" }), inputTruncated: false, result: { text: "id: 31\nopen: []", error: false, truncated: false }, ...x }) as unknown as Item;
  it("記下的一筆", () => {
    expect(notedConfirmation(tool({}))).toEqual({ id: 31, question: "多久？", answered: false });
    expect(notedConfirmation(tool({ result: { text: '{"id":31,"agreed":"c"}', error: false, truncated: false } }))).toMatchObject({ answered: true });
    // 隱藏 tool 呼叫時仍顯示
    expect(foldRows([tool({})], false, 0, true).map((r) => r.kind)).toEqual(["item"]);
  });
  it("其他動作、失敗、格式不合的照一般 tool 呼叫顯示", () => {
    for (const bad of [
      tool({ tool: "mcp__other__confirm_later" }),
      tool({ result: null }),
      tool({ result: { text: "id: 31", error: true, truncated: false } }),
      tool({ result: { text: "id: x", error: false, truncated: false } }),
      tool({ result: { text: "id: -3", error: false, truncated: false } }),
      tool({ input: '{"action":"list"}' }),
      tool({ input: "null" }),
      tool({ input: "{" }),
      tool({ input: '{"action":"add","question":3}' }),
    ])
      expect(notedConfirmation(bad)).toBeNull();
    expect(foldRows([tool({ input: '{"action":"list"}' })], false, 0, true).map((r) => r.kind)).toEqual(["fold"]);
  });
});

it("core 的錯誤都有中文", () => {
  const src = (cmdRs.split("#[cfg(test)]")[0]! + storeRs).replace(/\\\n\s*/g, "");
  for (const [text, shown] of [
    ["the items belong to different chats; send them separately", null],
    ["the original chat can still take the change; send it there (without an agent)", "原對話又可以送了"],
    ["the chat is archived or its task has ended; confirm that both may be reopened", "確認重新開啟"],
    ["the chat was stopped before this was sent", "由你停止"],
    ["you stopped the turn that carried this; the agent may not have applied it", "你停止了"],
    ["the core daemon restarted before this was sent", "重新啟動"],
    ["the turn that carried this failed; the agent may not have applied it", "回合失敗"],
    ["you answered the same question in another item", "另一筆回答過"],
    ["the approach changed; see the other item for this question", "換了作法"],
    ["the original chat cannot take the change; choose an agent for a new chat", "選 Agent"],
    ["the original chat cannot take the change, and an untrusted item cannot move to a new chat", "不受信任"],
    ["the chat was archived before this was sent", "送出前對話已封存"],
    ["the chat was deleted before this was sent", "送出前對話已刪除"],
  ] as const) {
    expect(src, text).toContain(text);
    if (shown !== null) expect(errorText(text), text).toContain(shown);
  }
  expect(errorText("the previous answer of confirmation 3 has a uran secret, shown as [secret]; replace that mark and send it again")).toContain("換掉");
  expect(errorText("confirmation 3 is agreed")).toContain("已同意");
  expect(errorText("confirmation 3 does not exist")).toContain("已不存在");
  expect(errorText("confirmation 3 changed meanwhile; try again")).toContain("再試一次");
});

import threadsRs from "../../../../core/src/commands/threads.rs?raw";
import { withoutTests } from "./rust";
import { describe, expect, it } from "vitest";
import type { ChatEvent, ChatView } from "../src/api/types";
import {
  splitQuote,
  noticeLines,
  WAKE_TEXT,
  archiveTaskFacts,
  confirmStop,
  stopFacts,
  ChatCache,
  sideRoom,
  levelClass,
  nestThreads,
  allowable,
  canClose,
  canSend,
  canStop,
  chatOfTask,
  checkChatText,
  cleanBlock,
  countdown,
  groupEvents,
  mergeEvents,
  keepNewest, missesAfter, rowKeys, type ItemRow, prependEvents,
  REBASE,
  streamBase,
  textLength,
  visibleFrom,
  WINDOW,
  permitState,
  splitPermits,
  permitSections,
  preview,
  reactionOf,
  sameItem,
  resumable,
  shown,
  toolSummary,
  TRUNCATED_MARK,
  type Item,
} from "../src/lib/chat";
import { REPLACEMENT as R } from "../src/lib/text";

const ev = (seq: number, kind: string, extra: Partial<ChatEvent> = {}): ChatEvent => ({ seq, ts_ms: 1000 * seq, turn: 1, kind, ...extra });
const chat = (extra: Partial<ChatView> = {}): ChatView => ({
  id: "0f8fad5b-d9cb-469f-a165-70867728950e",
  agent: "main",
  environment: "default",
  origin: "web",
  state: "idle",
  task_id: null,
  title: "t",
  turn: 1,
  created_ms: 0,
  updated_ms: 0,
  permits: [],
  ...extra,
});
const ch = (n: number) => String.fromCodePoint(n);

describe("看不見的字元", () => {
  it("控制、bidi、零寬字元換成 �；保留換行與 tab", () => {
    expect(cleanBlock(`a${ch(0x202e)}b${ch(0x200b)}c${ch(0x1b)}[0m`)).toBe(`a${R}b${R}c${R}[0m`);
    expect(cleanBlock("x\n\ty")).toBe("x\n\ty");
    expect(cleanBlock("a\rb")).toBe(`a${R}b`);
    expect(cleanBlock(null)).toBe("");
  });

  it("事件的文字、tool 名稱與輸入都經過清洗", () => {
    const items = groupEvents([ev(1, "user", { text: `hi${ch(0x2066)}` }), ev(2, "tool_use", { tool: `Ba${ch(0x200d)}sh`, input: `{"command":"ls${ch(0x202e)}"}` })]);
    expect(items[0]).toMatchObject({ kind: "user", text: `hi${R}` });
    expect(items[1]).toMatchObject({ kind: "tool", tool: `Ba${R}sh`, summary: `ls${R}` });
  });

  it("Agent 只回一個表情時標在使用者最後一則訊息上，不顯示為回覆", () => {
    const items = groupEvents([
      ev(1, "user", { text: "先等等" }),
      ev(2, "text", { text: " 👀\n" }),
      ev(3, "text", { text: "👍" }),
      ev(4, "user", { text: "好" }),
      ev(5, "text", { text: "👍 改好 a.ts" }),
      ev(6, "text", { text: "🎉" }),
    ]);
    expect(items.map((i) => i.kind)).toEqual(["user", "user", "text"]);
    expect(items[0]).toMatchObject({ kind: "user", reaction: "👍" });
    expect(items[1]).toMatchObject({ kind: "user", reaction: "🎉" });
    // 前面沒有使用者訊息時照常顯示
    expect(groupEvents([ev(1, "text", { text: "👀" })])).toMatchObject([{ kind: "text", text: "👀" }]);
  });

  it("通知喚醒的回合只回一個表情時，不標在使用者之前的訊息上", () => {
    const items = groupEvents([ev(1, "user", { text: "修登入" }), ev(2, "notice", { text: "x", turn: 2 }), ev(3, "text", { text: "👍", turn: 2 })]);
    expect(items[0]).not.toHaveProperty("reaction");
    expect(items[1]).toMatchObject({ kind: "notice", reaction: "👍" });
  });

  it("回覆以常用的反應表情結尾時：表情標在使用者的訊息上，其餘文字照常顯示", () => {
    const items = groupEvents([ev(1, "user", { text: "改好了嗎" }), ev(2, "text", { text: "已改好，測試通過 👍️" })]);
    expect(items).toMatchObject([{ kind: "user", reaction: "👍️" }, { kind: "text", text: "已改好，測試通過" }]);
  });

  it.each([
    ["表情前沒有空白", "部署完成👍"],
    ["不是常用的反應表情", "部署完成 🐛"],
    ["表情不在結尾", "👍 改好 3 個檔案"],
  ])("%s時照常顯示為回覆", (_, text) => {
    const items = groupEvents([ev(1, "user", { text: "x" }), ev(2, "text", { text })]);
    expect(items[0]).not.toHaveProperty("reaction");
    expect(items[1]).toMatchObject({ kind: "text", text });
  });

  it("通知喚醒的回合：標在那個回合的最後一張通知上，不標到更早的訊息", () => {
    const at = (seq: number, turn: number, kind: string, text: string) => ({ ...ev(seq, kind, { text }), turn });
    const id = "11111111-1111-4111-8111-111111111111";
    const items = groupEvents([at(1, 1, "user", "開工"), at(2, 1, "text", "好"), at(3, 2, "notice", "wake:甲"), at(4, 2, "notice", "wake:乙"), at(5, 2, "text", "👀"), at(6, 3, "notice", `peer:${id}\n> 完成`), at(7, 3, "text", "看過了，沒問題 👍")]);
    expect(items.map((i) => ("reaction" in i ? i.reaction : null))).toEqual([null, null, null, "👀", "👍", null]);
    expect(items.at(-1)).toMatchObject({ kind: "text", text: "看過了，沒問題" });
    // 這個回合沒有通知，或只有流程的進度卡、沒送出的訊息：照常顯示
    for (const n of ["flowrun:12:start:檢查", "not sent: 你好"]) expect(groupEvents([at(1, 1, "notice", "wake:甲"), at(2, 2, "notice", n), at(3, 2, "text", "👍")]).at(-1), n).toMatchObject({ kind: "text", text: "👍" });
    expect(groupEvents([at(1, 1, "notice", "wake:甲"), at(2, 2, "text", "👍")])).toMatchObject([{ kind: "notice" }, { kind: "text" }]);
    // 你在同一回合說了話：標在你的訊息上
    expect(groupEvents([at(1, 1, "user", "開工"), at(2, 1, "notice", "wake:甲"), at(3, 1, "text", "👍")])[0]).toMatchObject({ kind: "user", reaction: "👍" });
  });

  it("截斷的文字不當成反應", () => {
    const items = groupEvents([ev(1, "user", { text: "x" }), ev(2, "text", { text: "👍", truncated: true })]);
    expect(items[0]).not.toHaveProperty("reaction");
  });

  it("膚色與 ZWJ 組合的表情算一個", () => {
    expect(reactionOf("👍🏽")).toEqual({ reaction: "👍🏽", rest: "" });
    expect(reactionOf("👨‍💻")).toEqual({ reaction: "👨‍💻", rest: "" });
    expect(reactionOf("👍👍")).toBeNull();
  });

  it("去掉表情後只剩沒有資訊的短句時只留表情；有內容的文字照常顯示", () => {
    for (const [text, reaction] of [
      ["收到 👍", "👍"],
      ["收到👍", "👍"],
      ["👍 好", "👍"],
      ["👌 好的，了解！", "👌"],
      ["🫡 收到", "🫡"],
      ["好的。\n\n已完成 ✅", "✅"],
      ["OK 👍", "👍"],
      ["Got it! 🚀", "🚀"],
    ] as const)
      expect(reactionOf(text), text).toEqual({ reaction, rest: "" });
    for (const text of ["收到", "已完成 ❌", "完成 ⚠️", "👍 收到，但測試失敗", "收到嗎？🤔", "已完成\n- 改 a.ts 👍", "👍 3"]) expect(reactionOf(text), text).toBeNull();
    // 有內容、以常用表情結尾：標表情，文字照常顯示
    expect(reactionOf("收到，PR 已開 👍")).toEqual({ reaction: "👍", rest: "收到，PR 已開" });
  });

  it("結尾表情只在短的單行回覆算反應：清單、表格、多行、長文的結尾表情是內容", () => {
    expect(reactionOf("好，測試已完成 ✅")).toEqual({ reaction: "✅", rest: "好，測試已完成" });
    expect(reactionOf("- build ✅\n- lint ✅\n- test ✅")).toBeNull();
    expect(reactionOf("- test ✅")).toBeNull();
    expect(reactionOf("* test ✅")).toBeNull();
    expect(reactionOf("3. test ✅")).toBeNull();
    expect(reactionOf("| test | ✅")).toBeNull();
    expect(reactionOf("第一行\n好 👍")).toBeNull();
    expect(reactionOf(`${"字".repeat(80)} 👍`)).toBeNull();
    expect(reactionOf(`${"字".repeat(77)} 👍`)).toEqual({ reaction: "👍", rest: "字".repeat(77) });
    // 整則只有一個表情：不受長度與行數限制
    expect(reactionOf("  🎉\n")).toEqual({ reaction: "🎉", rest: "" });
  });

  it("主對話的指示標出來源，notice 單獨顯示，來源經過清洗", () => {
    const items = groupEvents([ev(1, "notice", { text: "由主對話開啟" }), ev(2, "user", { text: "做 A", from: `lead${ch(0x202e)}` }), ev(3, "user", { text: "我的", from: "" })]);
    expect(items[0]).toEqual({ kind: "notice", seq: 1, text: "由主對話開啟" });
    expect(items[1]).toMatchObject({ kind: "user", from: `lead${R}` });
    expect(items[2]).toMatchObject({ kind: "user", from: null });
  });
});

describe("長內容收合", () => {
  it("超過行數時截到第 N 行", () => {
    const text = Array.from({ length: 50 }, (_, i) => `L${i + 1}`).join("\n");
    const p = preview(text, 30, 100_000);
    expect(p.more).toBe(true);
    expect(p.head.split("\n")).toHaveLength(30);
    expect(p.head.endsWith("L30")).toBe(true);
  });

  it("超過字元數時截到上限 (以字元計，不切開代理對)", () => {
    const p = preview("😀".repeat(10), 30, 4);
    expect(p).toEqual({ head: "😀😀😀😀", more: true });
  });

  it("剛好在上限內、或只多最後的換行：不收合", () => {
    const text = Array.from({ length: 30 }, (_, i) => `L${i}`).join("\n");
    expect(preview(text, 30, 100_000)).toEqual({ head: text, more: false });
    expect(preview(`${text}\n`, 30, 100_000).more).toBe(false);
    expect(preview("abcd", 30, 4)).toEqual({ head: "abcd", more: false });
  });
});

describe("截斷標示", () => {
  it("被截斷的內容接上標示 (另起一行)", () => {
    expect(shown("abc", true)).toBe(`abc\n${TRUNCATED_MARK}`);
    expect(shown("abc\n", true)).toBe(`abc\n${TRUNCATED_MARK}`);
    expect(shown("abc", false)).toBe("abc");
  });

  it("tool 結果與回合結束保留 truncated 旗標", () => {
    const items = groupEvents([ev(1, "tool_use", { tool: "Read", input: "{}" }), ev(2, "tool_result", { text: "x", truncated: true }), ev(3, "turn_end", { text: "done", truncated: true, duration_ms: 1500 })]);
    expect(items).toHaveLength(2);
    expect(items[0]).toMatchObject({ kind: "tool", result: { text: "x", error: false, truncated: true } });
    expect(items[1]).toMatchObject({ kind: "end", truncated: true, durationMs: 1500, error: false });
    expect(items[1]).toMatchObject({ tokens: null });
    const used = groupEvents([ev(1, "turn_end", { text: "ok", duration_ms: 10, input_tokens: 1200, output_tokens: 340 })]);
    expect(used[0]).toMatchObject({ kind: "end", tokens: { input: 1200, output: 340 } });
  });
});

describe("tool 呼叫與結果", () => {
  it("結果接到同一回合最早還沒有結果的呼叫 (並行呼叫依序)", () => {
    const items = groupEvents([
      ev(1, "tool_use", { tool: "Read", input: '{"file_path":"a.ts"}' }),
      ev(2, "tool_use", { tool: "Grep", input: '{"pattern":"foo"}' }),
      ev(3, "tool_result", { text: "A" }),
      ev(4, "tool_result", { text: "B", error: true }),
    ]);
    expect(items.map((i) => i.kind)).toEqual(["tool", "tool"]);
    expect(items[0]).toMatchObject({ tool: "Read", summary: "a.ts", result: { text: "A", error: false } });
    expect(items[1]).toMatchObject({ tool: "Grep", summary: "foo", result: { text: "B", error: true } });
  });

  it("有 id 時依 id 接到呼叫：subagent 的結果先到、並行的順序不同都不錯位", () => {
    const items = groupEvents([
      ev(1, "tool_use", { tool: "Task", input: "{}", tool_use_id: "t1" }),
      ev(2, "tool_use", { tool: "Bash", input: "{}", tool_use_id: "t2" }),
      ev(3, "tool_result", { text: "bash", error: true, tool_use_id: "t2" }),
      ev(4, "tool_result", { text: "other", tool_use_id: "t9" }),
      ev(5, "tool_result", { text: "task", tool_use_id: "t1" }),
    ]);
    expect(items).toHaveLength(3);
    expect(items[0]).toMatchObject({ tool: "Task", result: { text: "task", error: false } });
    expect(items[1]).toMatchObject({ tool: "Bash", result: { text: "bash", error: true } });
    expect(items[2]).toMatchObject({ tool: "", result: { text: "other" } });
  });

  it("找不到呼叫的結果 (別的回合) 單獨顯示", () => {
    const items = groupEvents([ev(1, "tool_use", { tool: "Read", input: "{}" }), ev(2, "turn_end", { text: "" }), ev(3, "tool_result", { text: "orphan", turn: 2 })]);
    expect(items.map((i) => i.kind)).toEqual(["tool", "end", "tool"]);
    expect(items[0]).toMatchObject({ result: null });
    expect(items[2]).toMatchObject({ tool: "", result: { text: "orphan" } });
  });

  it("摘要：常見欄位優先，單行、最多 120 字元；不是 JSON 時用原文", () => {
    expect(toolSummary('{"description":"d","command":"npm test\\n  -- csv"}')).toBe("npm test -- csv");
    expect(toolSummary('{"x":1,"y":"first"}')).toBe("first");
    expect(toolSummary("not json")).toBe("not json");
    expect(toolSummary('{"a":1}')).toBe("");
    expect(toolSummary(undefined)).toBe("");
    const long = toolSummary(JSON.stringify({ path: "p".repeat(500) }));
    expect(Array.from(long)).toHaveLength(120);
    expect(long.endsWith("…")).toBe(true);
  });
});

describe("合併事件", () => {
  it("只加入比最後一筆新的；重複與亂序的推送不重複", () => {
    const a = [ev(1, "user"), ev(2, "text")];
    expect(mergeEvents(a, [ev(2, "text"), ev(4, "text"), ev(3, "text")]).map((e) => e.seq)).toEqual([1, 2, 3, 4]);
    expect(mergeEvents(a, [ev(1, "user")])).toEqual(a);
    expect(mergeEvents([], [ev(5, "text")]).map((e) => e.seq)).toEqual([5]);
  });
});

describe("權限詢問", () => {
  const ask = ev(1, "permit", { tool: "Bash", input: '{"command":"npm test"}', allow: null });
  const permit = { request_id: "0f8fad5b-d9cb-469f-a165-70867728950f", tool: "Bash", input: "{}", truncated: false, sha256: "0".repeat(64), expires_ms: 600_000 };

  it("詢問與回答合成一張卡片 (回答接到同一回合最後一個還沒回答的詢問)", () => {
    const items = groupEvents([ask, ev(2, "permit", { tool: "Bash", allow: true, ts_ms: 4242 })]);
    expect(items).toHaveLength(1);
    expect(items[0]).toMatchObject({ kind: "permit", tool: "Bash", allow: true, answeredMs: 4242, reason: "" });
  });

  it("自動允許的 (沒有詢問過)：帶目標路徑與規則", () => {
    const [it0] = groupEvents([ev(1, "permit", { tool: "Edit", allow: true, input: "/workspace/a/CLAUDE.md", text: "Edit(//workspace/**/CLAUDE.md)" })]);
    expect(it0).toMatchObject({ kind: "permit", allow: true, input: "/workspace/a/CLAUDE.md", auto: "Edit(//workspace/**/CLAUDE.md)" });
  });

  it("截斷的通知標示已截斷", () => {
    const [n] = groupEvents([ev(1, "notice", { text: "a", truncated: true })]);
    expect(n).toMatchObject({ kind: "notice", text: shown("a", true) });
  });

  it("狀態：可回答、已允許、已拒絕、逾時、回合已結束", () => {
    const [open] = groupEvents([ask]) as [Extract<Item, { kind: "permit" }>];
    expect(permitState(open, true, 0, 600_000)).toBe("ask");
    expect(permitState(open, true, 600_000, 600_000)).toBe("expired");
    expect(permitState(open, false, 0, null)).toBe("void");
    const [yes] = groupEvents([ask, ev(2, "permit", { allow: true })]) as [Extract<Item, { kind: "permit" }>];
    expect(permitState(yes, false, 0, null)).toBe("allowed");
    const [no] = groupEvents([ask, ev(2, "permit", { allow: false })]) as [Extract<Item, { kind: "permit" }>];
    expect(permitState(no, false, 0, null)).toBe("denied");
    const [late] = groupEvents([ask, ev(2, "permit", { allow: false, text: "no answer in 10 minutes" })]) as [Extract<Item, { kind: "permit" }>];
    expect(permitState(late, false, 0, null)).toBe("expired");
  });

  it("平行的詢問：回答依 request_id 接到各自的詢問，先後不同也不錯接；之前記錄的事件照舊接到最後一個", () => {
    const asked = (seq: number, rid: string) => ev(seq, "permit", { tool: "Bash", input: rid, allow: null, request_id: rid });
    const items = groupEvents([asked(1, "a"), asked(2, "b"), asked(3, "c"), ev(4, "permit", { allow: true, request_id: "a" }), ev(5, "permit", { allow: false, request_id: "c" })]);
    expect(items.map((x) => x.kind === "permit" && [x.rid, x.allow])).toEqual([["a", true], ["b", null], ["c", false]]);
    // id 不同的回答不接到別的詢問 (單獨顯示)
    expect(groupEvents([asked(1, "a"), ev(2, "permit", { allow: true, request_id: "x" })]).map((x) => x.kind === "permit" && x.allow)).toEqual([null, true]);
  });

  it("splitPermits：還沒回答的集中到最後，其他項目的順序不變；回合結束後不再是等待中", () => {
    const items = groupEvents([ev(1, "permit", { tool: "Bash", allow: null, request_id: "a" }), ev(2, "text", { text: "hi" }), ev(3, "permit", { tool: "Bash", allow: null, request_id: "b" }), ev(4, "permit", { allow: true, request_id: "b" })]);
    const a = { ...permit, request_id: "a" };
    const queued = { ...permit, request_id: "q", queued: true };
    for (const state of ["waiting", "running"]) {
      const r = splitPermits(items, chat({ state, permits: [a, queued] }));
      expect(r.items.map((x) => x.seq)).toEqual([2, 3]);
      expect(r.permits).toEqual([a, queued]);
    }
    expect(splitPermits(items, chat({ state: "idle", permits: [a] }))).toEqual({ items, permits: [] });
    expect(splitPermits(items, null)).toEqual({ items, permits: [] });
  });

  it("allowable：「全部允許」不含內容沒有完整顯示的", () => {
    expect(allowable([permit, { ...permit, request_id: "cut", truncated: true }]).map((p) => p.request_id)).toEqual([permit.request_id]);
    // 收合了一部分：第 31 行以後、4000 字以後要按「顯示全部」才看得到
    const bash = (command: string) => ({ ...permit, tool: "Bash", input: JSON.stringify({ command }) });
    const lines = (n: number) => Array.from({ length: n }, (_, i) => `echo ${i}`).join("\n");
    expect(allowable([bash(lines(30))])).toHaveLength(1);
    expect(allowable([bash(`${lines(30)}\nrm -rf /`), bash(`echo ${"x".repeat(4000)}; rm -rf /`)])).toEqual([]);
    expect(allowable([{ ...permit, tool: "mcp__x__y", input: JSON.stringify({ a: lines(3), b: "x".repeat(5000) }) }])).toEqual([]);
  });

  it("剩餘時間 m:ss (無條件進位到秒；到期為 0:00)", () => {
    expect(countdown(600_000, 0)).toBe("10:00");
    expect(countdown(582_001, 0)).toBe("9:43");
    expect(countdown(1, 0)).toBe("0:01");
    expect(countdown(0, 5)).toBe("0:00");
  });
});

describe("操作與輸入", () => {
  it("狀態決定可以做的事", () => {
    expect(["running", "waiting", "idle", "failed", "closed"].map((s) => [canSend(s), canStop(s), canClose(s)])).toEqual([
      [false, true, false],
      [false, true, false],
      [true, false, true],
      [true, false, true],
      [false, false, false],
    ]);
  });

  it("送出的文字：不可空白、可換行與 tab、不可有看不見的字元、NFC、64 KiB", () => {
    expect(checkChatText("檔名加上日期\n\tok")).toBeNull();
    expect(checkChatText("")).not.toBeNull();
    expect(checkChatText(" \n\t")).not.toBeNull();
    expect(checkChatText(`a${ch(0x200b)}b`)).not.toBeNull();
    expect(checkChatText(`a${ch(0x202e)}b`)).not.toBeNull();
    expect(checkChatText("a\rb")).not.toBeNull();
    expect(checkChatText(`e${ch(0x301)}`)).not.toBeNull();
    expect(checkChatText("a".repeat(65536))).toBeNull();
    expect(checkChatText("a".repeat(65537))).not.toBeNull();
    // 中文 3 bytes：21845 字 = 65535 bytes
    expect(checkChatText("字".repeat(21845))).toBeNull();
    expect(checkChatText("字".repeat(21846))).not.toBeNull();
  });

  it("接續的對話：同一個 Agent 的 idle 主對話 (不含 Thread)，新的在前；任務的對話取最近的", () => {
    const list = [chat({ id: "1", updated_ms: 1 }), chat({ id: "2", updated_ms: 3 }), chat({ id: "3", state: "running" }), chat({ id: "4", agent: "other" }), chat({ id: "5", updated_ms: 9, parent: "1" })];
    expect(resumable(list, "main").map((c) => c.id)).toEqual(["2", "1"]);
    const tasks = [chat({ id: "x", task_id: 7, updated_ms: 1 }), chat({ id: "y", task_id: 7, updated_ms: 2 }), chat({ id: "z", task_id: 8 })];
    expect(chatOfTask(tasks, 7)?.id).toBe("y");
    expect(chatOfTask(tasks, 9)).toBeNull();
  });
});

describe("右分割的寬度", () => {
  it("對話至少留 360px，容器不夠寬時各一半；其餘都能給側欄", () => {
    expect(sideRoom(2560)).toBe(2200);
    expect(sideRoom(1440)).toBe(1080);
    expect(sideRoom(1160)).toBe(800);
    expect(sideRoom(720)).toBe(360);
    expect(sideRoom(701)).toBe(350);
    expect(sideRoom(9000)).toBe(4000);
    for (const bad of [0, -1, Number.NaN]) expect(sideRoom(bad)).toBe(4000);
  });
});

describe("streamBase (即時更新的起點)", () => {
  it("只在落後 REBASE 個以上、第一次或換了對話時前進", () => {
    expect(streamBase(null, 120)).toBe(120);
    expect(streamBase(120, 120)).toBe(120);
    expect(streamBase(120, 120 + REBASE - 1)).toBe(120);
    expect(streamBase(120, 120 + REBASE)).toBe(120 + REBASE);
    expect(streamBase(120, 0)).toBe(0);
    expect(streamBase(null, 0)).toBe(0);
    // 一次推送最多 200 筆：REBASE 小於它，起點在推送填滿之前前進
    expect(REBASE).toBeLessThan(200);
  });
});

describe("visibleFrom (長對話只顯示最後幾項)", () => {
  it("超過顯示數時從後面算起，不超過時從頭", () => {
    expect(visibleFrom(10, WINDOW)).toBe(0);
    expect(visibleFrom(WINDOW, WINDOW)).toBe(0);
    expect(visibleFrom(WINDOW + 1, WINDOW)).toBe(1);
    expect(visibleFrom(1000, WINDOW)).toBe(700);
    expect(visibleFrom(1000, WINDOW * 2)).toBe(400);
    expect(visibleFrom(1000, 5000)).toBe(0);
    expect(visibleFrom(0, WINDOW)).toBe(0);
    expect(visibleFrom(5, -3)).toBe(5);
  });
});

describe("nestThreads", () => {
  const r = (id: string, parent: string | null = null) => ({ id, parent });
  const list = (rows: ReturnType<typeof r>[]) => nestThreads(rows).map((x) => [x.chat.id, x.threads.map((t) => `${t.level}:${t.chat.id}`)]);
  it("Thread 移到主對話底下，保留相對順序", () => {
    expect(list([r("t1", "m"), r("a"), r("m"), r("t2", "m")])).toEqual([
      ["a", []],
      ["m", ["1:t1", "1:t2"]],
    ]);
  });
  it("下層的 Thread 緊接在開它的 Thread 之後，並標出層級", () => {
    expect(list([r("c1", "b1"), r("a1", "m"), r("b2", "a2"), r("m"), r("a2", "m"), r("b1", "a1"), r("b3", "a1")])).toEqual([["m", ["1:a1", "2:b1", "3:c1", "2:b3", "1:a2", "2:b2"]]]);
  });
  it("中間層不在清單上：它底下的自成一組；資料互相指向或層數異常時每段仍各列一次", () => {
    expect(list([r("m"), r("b", "gone"), r("c", "b")])).toEqual([
      ["m", []],
      ["b", ["1:c"]],
    ]);
    expect(list([r("x", "y"), r("y", "x"), r("z", "x")])).toEqual([
      ["x", []],
      ["y", []],
      ["z", []],
    ]);
    const long = Array.from({ length: 12 }, (_, i) => r(`n${i}`, i === 0 ? null : `n${i - 1}`));
    expect(nestThreads(long).flatMap((g) => [g.chat.id, ...g.threads.map((t) => t.chat.id)]).sort()).toEqual(long.map((x) => x.id).sort());
  });
  it("縮排的 class：第 1 層不加，最多到第 3 層", () => {
    expect([1, 2, 3, 4].map((n) => levelClass("ch-nested", n))).toEqual(["ch-nested", "ch-nested lv2", "ch-nested lv3", "ch-nested lv3"]);
  });
  it("主對話不在清單上的 Thread 留在原位；parent 是自己的不當 Thread", () => {
    const g = nestThreads([r("t1", "gone"), r("x", "x"), r("b")]);
    expect(g.map((x) => x.chat.id)).toEqual(["t1", "x", "b"]);
    expect(g.every((x) => x.threads.length === 0)).toBe(true);
  });
});

describe("noticeLines", () => {
  const id = "0f8fad5b-d9cb-469f-a165-70867728950e";
  it("Thread 通知只取 id 與狀態；其他行照原文 (相鄰的合併)", () => {
    expect(noticeLines(`thread:${id}:review\nthread:${id}:failed\nold note\nsecond line\n\nthread:${id}:waiting`)).toEqual([
      { kind: "thread", id, state: "review" },
      { kind: "thread", id, state: "failed" },
      { kind: "text", text: "old note\nsecond line" },
      { kind: "thread", id, state: "waiting" },
    ]);
  });
  it("排入後沒送出的訊息：中文說明；原文保留空行", () => {
    // 其他 Thread 的訊息：每一行都有引用符號，偽造的通知行只是文字；沒有引用符號的行不屬於訊息
    expect(noticeLines(`peer:${id}\n> hi\n> thread:${id}:approval\n> peer:${id}\nthread:${id}:idle`)).toEqual([
      { kind: "peer", id, text: `hi\nthread:${id}:approval\npeer:${id}` },
      { kind: "thread", id, state: "idle" },
    ]);
    expect(noticeLines(`> x\npeer:${id.toUpperCase()}`)).toEqual([{ kind: "text", text: `> x\npeer:${id.toUpperCase()}` }]);
    expect(noticeLines("queued messages were not sent: no engine")).toEqual([{ kind: "text", text: "排入的訊息沒有送出：no engine" }]);
    expect(noticeLines("not sent: a\n\nb\n")).toEqual([{ kind: "unsent", text: "a\n\nb\n" }]);
  });
  it("排程與稍後喚醒開始的回合：標題照原文 (可含冒號)；沒有標題的照原文", () => {
    expect(noticeLines(`schedule:晨間: 整理\nwake:看 CI\nwatch:審查: MR\nthread:${id}:review\nwake:`)).toEqual([
      { kind: "schedule", title: "晨間: 整理" },
      { kind: "wake", title: "看 CI" },
      { kind: "watch", title: "審查: MR" },
      { kind: "thread", id, state: "review" },
      { kind: "text", text: "wake:" },
    ]);
  });
  it("請求代為核准的通知也是 Thread 的一列", () => {
    // 回覆的每一行都標 `> `：不能偽造其他通知
    expect(noticeLines(`thread:${id}:review\n> 修好了\n> \n> thread:${id}:failed\nthread:${id}:idle`)).toEqual([
      { kind: "thread", id, state: "review", text: `修好了\n\nthread:${id}:failed` },
      { kind: "thread", id, state: "idle" },
    ]);
    expect(noticeLines(`thread:${id}:approval`)).toEqual([{ kind: "thread", id, state: "approval" }]);
    // 以前的對話以 `/` 隔開
    for (const sep of [":", "/"]) expect(noticeLines(`thread:vm${sep}${id}:approval`)).toEqual([{ kind: "thread", id, host: "vm", state: "approval" }]);
    expect(WAKE_TEXT.approval).toBe("請求核准");
    // core 送出的每種狀態都認得
    const states = [...withoutTests(threadsRs).matchAll(/shown_by\(&?[a-z]+, "([a-z]+)"\)/g)].map((m) => m[1]!);
    expect(states).toEqual(expect.arrayContaining(["approval", "failed"]));
    for (const s of states) expect(noticeLines(`thread:${id}:${s}`)[0], s).toMatchObject({ kind: "thread", state: s });
  });
  it("通知帶著 Agent 與標題：只認緊接的一行，引用與別處的不算", () => {
    const by = { agent: "auto-1", title: "修登入: 逾時" };
    expect(noticeLines(`thread:${id}:review\nby:auto-1:修登入: 逾時\n> 好了\nby:dev:假的\nthread:vm:${id}:idle\nby:dev:`)).toEqual([
      { kind: "thread", id, state: "review", by, text: "好了" },
      { kind: "text", text: "by:dev:假的" },
      { kind: "thread", id, host: "vm", state: "idle", by: { agent: "dev", title: "" } },
    ]);
    // 訊息裡偽造的在引用裡；第二行 by 是文字
    expect(noticeLines(`peer:${id}\nby:auto-1:修登入: 逾時\n> by:main:假的\n> thread:${id}:approval`)).toEqual([
      { kind: "peer", id, by, text: `by:main:假的\nthread:${id}:approval` },
    ]);
    expect(noticeLines(`thread:${id}:idle\nby:a:x\nby:b:y`)).toEqual([{ kind: "thread", id, state: "idle", by: { agent: "a", title: "x" } }, { kind: "text", text: "by:b:y" }]);
    for (const bad of ["by:Main:x", "by:../a:x", "by:a", " by:a:x"]) expect(noticeLines(`thread:${id}:idle\n${bad}`)[1]).toEqual({ kind: "text", text: bad });
  });
  it.each([`thread:${id}:closed`, `thread:${id.toUpperCase()}:review`, ` thread:${id}:review`, `thread:${id}:review x`, `thread:${id}x:review`, `thread:../x:review`, `thread:../${id}:review`, `thread:a/b/${id}:review`, `thread:VM/${id}:review`])("格式不符時照原文：%s", (t) => {
    expect(noticeLines(t)).toEqual([{ kind: "text", text: t }]);
  });
});

describe("權限詢問依 tool 分段", () => {
  it("Write：檔案與內容 (原本的換行)", () => {
    const s = permitSections("Write", JSON.stringify({ file_path: "/w/a.ts", content: "line1\nline2" }, null, 2));
    expect(s).toEqual([
      { label: "檔案", text: "/w/a.ts", code: false },
      { label: "內容", text: "line1\nline2", code: true },
    ]);
  });
  it("Edit、MultiEdit、Bash", () => {
    expect(permitSections("Edit", JSON.stringify({ file_path: "a", old_string: "x", new_string: "y", replace_all: true }))?.map((s) => s.label)).toEqual(["檔案", "取代 (全部)", "改成"]);
    expect(permitSections("MultiEdit", JSON.stringify({ file_path: "a", edits: [{ old_string: "x", new_string: "y" }] }))?.map((s) => s.label)).toEqual(["檔案", "取代 1", "改成 1"]);
    expect(permitSections("Bash", JSON.stringify({ command: "ls\n-la", description: "list" }))).toEqual([
      { label: "指令", text: "ls\n-la", code: true },
      { label: "說明", text: "list", code: false },
    ]);
  });
  it("內容經過清洗 (bidi 等換成 �)", () => {
    expect(permitSections("Write", JSON.stringify({ file_path: "a\u202eb", content: "x\u2066y" }))).toEqual([
      { label: "檔案", text: `a${R}b`, code: false },
      { label: "內容", text: `x${R}y`, code: true },
    ]);
  });
  it("認不得的 tool、不是 JSON 物件、缺欄位時照原樣", () => {
    expect(permitSections("WebFetch", JSON.stringify({ url: "https://x" }))).toBeNull();
    expect(permitSections("Write", "{not json")).toBeNull();
    expect(permitSections("Write", "[]")).toBeNull();
    expect(permitSections("Bash", JSON.stringify({ cmd: "ls" }))).toBeNull();
  });

  it("沒有分段的欄位逐一列出，不藏在完整輸入裡 (Bash 的 dangerouslyDisableSandbox、型別不對的欄位、清洗)", () => {
    expect(permitSections("Bash", JSON.stringify({ command: "ls", description: "list", dangerouslyDisableSandbox: true, timeout: 600000 }))).toEqual([
      { label: "指令", text: "ls", code: true },
      { label: "說明", text: "list", code: false },
      { label: "dangerouslyDisableSandbox", text: "true", code: true },
      { label: "timeout", text: "600000", code: true },
    ]);
    // replace_all 不是布林 (字串以 JSON 顯示，看得出不是布林)
    expect(permitSections("Edit", JSON.stringify({ file_path: "a", old_string: "x", new_string: "y", replace_all: "yes" }))?.map((s) => [s.label, s.text])).toEqual([
      ["檔案", "a"],
      ["取代", "x"],
      ["改成", "y"],
      ["replace_all", '"yes"'],
    ]);
    // 多出的欄位、名稱含 bidi
    expect(permitSections("Write", JSON.stringify({ file_path: "a", content: "x", ["mode\u202e"]: { a: 1 } }))?.at(-1)).toEqual({ label: `mode${R}`, text: '{"a":1}', code: true });
    // Bash 的 edits 不是 MultiEdit 的欄位：照樣列出
    expect(permitSections("Bash", JSON.stringify({ command: "ls", edits: [] }))?.map((s) => s.label)).toEqual(["指令", "edits"]);
    // MultiEdit 的項目有不認得的欄位或形狀：整段照原樣顯示
    expect(permitSections("MultiEdit", JSON.stringify({ file_path: "a", edits: [{ old_string: "x", new_string: "y", extra: 1 }] }))).toBeNull();
    expect(permitSections("MultiEdit", JSON.stringify({ file_path: "a", edits: ["x"] }))).toBeNull();
    expect(permitSections("MultiEdit", JSON.stringify({ file_path: "a", edits: [{ old_string: "x", new_string: "y", replace_all: true }] }))?.map((s) => s.label)).toEqual(["檔案", "取代 1 (全部)", "改成 1"]);
  });
});

describe("prependEvents", () => {
  it("只加入比目前第一筆舊的，依 seq 排序，重複的不重複", () => {
    const e = (seq: number) => ev(seq, "text", { text: String(seq) });
    const seqs = (have: number[], older: number[]) => prependEvents(have.map(e), older.map(e)).map((x) => x.seq);
    expect(seqs([5, 6], [3, 4])).toEqual([3, 4, 5, 6]);
    expect(seqs([5, 6], [4, 3, 4, 5, 9])).toEqual([3, 4, 5, 6]);
    expect(seqs([], [1, 2])).toEqual([1, 2]);
    expect(seqs([1], [])).toEqual([1]);
  });
});

describe("ChatCache", () => {
  it("最近開過的對話：LRU、事件太多的不留、清除", () => {
    const c = new ChatCache<string, number>(2, 3);
    c.put("a", { chat: "A", events: [1], older: false });
    c.put("b", { chat: "B", events: [1, 2], older: false });
    expect(c.get("a")?.chat).toBe("A"); // a 變成最近用的
    c.put("c", { chat: "C", events: [], older: false });
    expect([c.get("a")?.chat, c.get("b"), c.get("c")?.chat]).toEqual(["A", undefined, "C"]);
    // 更新既有的不增加數量；超過事件上限時移除舊的那份 (再開時從頭讀)
    c.put("a", { chat: "A2", events: [1, 2, 3], older: false });
    expect([c.size, c.get("a")?.chat]).toEqual([2, "A2"]);
    c.put("a", { chat: "A3", events: [1, 2, 3, 4], older: false });
    expect([c.size, c.get("a")]).toEqual([1, undefined]);
    c.clear();
    expect(c.size).toBe(0);
    // 文字太長的也不留
    const big = new ChatCache<string, ChatEvent>(2, 100, (events) => textLength(events) <= 10);
    big.put("a", { chat: "A", events: [ev(1, "text", { text: "12345" }), ev(2, "tool_use", { input: "12345" })], older: false });
    expect(big.get("a")?.chat).toBe("A");
    big.put("a", { chat: "A", events: [ev(1, "text", { text: "12345" }), ev(2, "tool_use", { input: "123456" })], older: false });
    expect(big.get("a")).toBeUndefined();
  });
});

describe("sameItem (內容沒變的項目不重畫)", () => {
  const items = (result?: string) =>
    groupEvents([ev(1, "user", { text: "改" }), ev(2, "tool_use", { tool: "Bash", input: "{}" }), ...(result === undefined ? [] : [ev(3, "tool_result", { text: result })]), ev(4, "turn_end", { text: "好", input_tokens: 1, output_tokens: 2 })]);
  it("重新分組後內容相同的視為相同 (含 result、tokens)", () => {
    const [a, b] = [items("ok"), items("ok")];
    expect(a[1]).not.toBe(b[1]);
    expect(a.map((x, i) => sameItem(x, b[i]!))).toEqual([true, true, true]);
  });
  it("結果到達或改變、使用者的訊息多了反應時不同", () => {
    expect(sameItem(items()[1]!, items("ok")[1]!)).toBe(false);
    expect(sameItem(items("a")[1]!, items("b")[1]!)).toBe(false);
    const user = groupEvents([ev(1, "user", { text: "改" }), ev(2, "text", { text: "👍" })])[0]!;
    expect(sameItem(items()[0]!, user)).toBe(false);
  });
});

describe("停止與封存的後果", () => {
  const c = (x: Partial<ChatView>) => ({ task_id: null, parent: null, state: "running", queued: [], ...x }) as ChatView;
  const q = [{ id: 1, text: "a", created_ms: 0 }, { id: 2, text: "b", created_ms: 0 }];
  it("有任務或排入的訊息時先確認", () => {
    expect([c({}), c({ task_id: 3 }), c({ queued: q }), c({ queued: undefined })].map(confirmStop)).toEqual([false, true, true, false]);
  });
  it("停止：任務回合標為失敗，Thread 維持進行中，已結束或送回佇列的任務不提", () => {
    const task = (x: Partial<ChatView>, status: string | null) => Object.fromEntries(stopFacts(c({ task_id: 3, ...x }), status))["任務"];
    expect(task({}, "claimed")).toBe("#3 標為失敗");
    expect(task({}, null)).toBe("#3 還沒結束時標為失敗");
    expect(task({ parent: "p" }, "claimed")).toBe("#3 維持進行中");
    for (const s of ["done", "failed", "cancelled", "queued"]) expect(task({}, s), s).toBeUndefined();
  });
  it("停止：列出會清除的排入訊息", () => {
    expect(stopFacts(c({ queued: q }), null)).toEqual([["排入的訊息", "2 則一併清除，不會送出"], ["對話", "回到閒置，可以再送出"]]);
  });
  it("封存 Thread：還沒結束的任務依 Thread 的狀態結束；主對話與沒有任務的不提", () => {
    expect(archiveTaskFacts(c({ task_id: 3, parent: "p", state: "idle" }))).toEqual([["任務", "#3 還沒結束時一併標為完成"]]);
    expect(archiveTaskFacts(c({ task_id: 3, parent: "p", state: "failed" }))).toEqual([["任務", "#3 還沒結束時一併標為失敗"]]);
    for (const x of [null, c({ task_id: 3 }), c({ parent: "p" })]) expect(archiveTaskFacts(x)).toEqual([]);
  });
});

it("missesAfter：接著的、重複的、空的都不算少；跳過的才算", () => {
  const at = (...seqs: number[]) => seqs.map((seq) => ({ seq }));
  expect(missesAfter([], 5)).toBe(false);
  expect(missesAfter(at(6, 7), 5)).toBe(false);
  expect(missesAfter(at(3, 4), 5)).toBe(false);
  expect(missesAfter(at(7), 5)).toBe(true);
  expect(missesAfter(at(1), 0)).toBe(false);
  expect(missesAfter(at(2), 0)).toBe(true);
});

it("keepNewest：超過時留最新的一半，至少一筆；沒超過時不變", () => {
  const list = (n: number, chars: number) => Array.from({ length: n }, (_, i) => ({ seq: i + 1, ts_ms: 0, turn: 1, kind: "text", text: "x".repeat(chars) }) as ChatEvent);
  const seqs = (e: ChatEvent[]) => [e[0]!.seq, e[e.length - 1]!.seq];
  const ten = list(10, 10);
  expect(keepNewest(ten, 10, 100)).toBe(ten);
  // 筆數：10 的一半
  expect(seqs(keepNewest(list(11, 1), 10, 1000))).toEqual([7, 11]);
  // 文字：100 的一半是 50，每筆 10
  expect(seqs(keepNewest(list(11, 10), 100, 100))).toEqual([7, 11]);
  // 一筆就超過
  expect(seqs(keepNewest(list(3, 500), 100, 100))).toEqual([3, 3]);
  expect(keepNewest([], 10, 100)).toEqual([]);
});

it("rowKeys：往前併進折疊列、往後加長時 key 不變；分開或重複時各列不同", () => {
  const it2 = (seq: number, kind = "tool") => ({ seq, kind }) as unknown as Item;
  const fold = (...seqs: number[]): ItemRow => ({ kind: "fold", items: seqs.map((n) => it2(n)), index: 0 });
  const one = (seq: number, kind = "text"): ItemRow => ({ kind: "item", item: it2(seq, kind), index: 0 });
  const a = rowKeys([fold(5, 6), one(7), one(7, "images")], new Map());
  expect(a.keys).toEqual(["5", "7", "i7"]);
  // 較舊的 3、4 併進最上面的折疊列，前面再多一列
  const b = rowKeys([one(2), fold(3, 4, 5, 6), one(7), one(7, "images"), one(8)], a.known);
  expect(b.keys).toEqual(["2", "5", "7", "i7", "8"]);
  // 之後再往前，仍沿用
  expect(rowKeys([fold(1, 3, 4, 5, 6)], b.known).keys).toEqual(["5"]);
  // 折疊列分開：先出現的沿用，其他用自己的，不重複
  const c = rowKeys([one(3), one(4), one(5), one(6)], b.known).keys;
  expect(new Set(c).size).toBe(4);
  expect(c[0]).toBe("5");
});

it("主對話的訊息：拆出 uran 複製的使用者原文 (開頭與 core 相同)", () => {
  expect(withoutTests(threadsRs)).toContain('format!("The user said (copied by uran):\\n{said}")');
  const head = "The user said (copied by uran):\n";
  expect(splitQuote(`${head}> 一\n>\n> > 二\n\n**做**這個\n> 自己的引用`)).toEqual({ quote: "一\n\n> 二", text: "**做**這個\n> 自己的引用" });
  expect(splitQuote(`${head}> 一`)).toEqual({ quote: "一", text: "" });
  for (const t of ["一般", `${head}沒有引用`, ` ${head}> 一`, `先說\n${head}> 一`]) expect(splitQuote(t)).toEqual({ quote: null, text: t });
});

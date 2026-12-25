import { describe, expect, it } from "vitest";
import { answerText, askQuestions, foldRows, MAX_OTHER_CHARS, nextOpen, questionCards, withOther, type Item } from "../src/lib/chat";

const tool = (input: unknown, extra: Partial<Extract<Item, { kind: "tool" }>> = {}): Item => ({
  kind: "tool",
  seq: 5,
  tool: "AskUserQuestion",
  input: typeof input === "string" ? input : JSON.stringify(input),
  inputTruncated: false,
  summary: "",
  result: null,
  startedMs: null,
  ...extra,
});
const one = { questions: [{ question: "用哪個？", header: "選擇", options: [{ label: "A", description: "第一個" }, { label: "B" }], multiSelect: false }] };

describe("選擇題 (AskUserQuestion)", () => {
  it("解析題目與選項", () => {
    expect(askQuestions(tool(one))).toEqual([
      { question: "用哪個？", header: "選擇", options: [{ label: "A", description: "第一個", recommended: false }, { label: "B", description: "", recommended: false }], multiSelect: false },
    ]);
  });
  it("結尾的推薦標記改成標籤；拿掉後是空的或與別的選項相同時照原文", () => {
    const labels = (...l: string[]) => askQuestions(tool({ questions: [{ question: "Q", options: l.map((label) => ({ label })) }] }))?.[0]?.options.map((o) => [o.label, o.recommended]);
    expect(labels("A (Recommended)", "B（推薦）", "C (recommended) x")).toEqual([["A", true], ["B", true], ["C (recommended) x", false]]);
    expect(labels("(Recommended)", "B")).toEqual([["(Recommended)", false], ["B", false]]);
    expect(labels("A (Recommended)", "A")).toEqual([["A (Recommended)", false], ["A", false]]);
    expect(labels("A (Recommended)", "A (推薦)")).toEqual([["A", true], ["A (推薦)", false]]);
  });
  it("下一個還沒答的題目：往後找，到底後從頭", () => {
    expect(nextOpen([[], ["x"], []], 0)).toBe(2);
    expect(nextOpen([[], ["x"], []], 2)).toBe(0);
    expect(nextOpen([["x"], [], ["x"]], 1)).toBeNull();
    expect(nextOpen([[]], 0)).toBeNull();
  });
  it("其他 tool、截斷、格式不符、超過上限：不當成選擇題", () => {
    expect(askQuestions(tool(one, { tool: "askuserquestion" }))).toBeNull();
    expect(askQuestions(tool(one, { tool: "mcp__x__AskUserQuestion" }))).toBeNull();
    expect(askQuestions(tool(one, { inputTruncated: true }))).toBeNull();
    for (const bad of [
      "not json",
      {},
      { questions: [] },
      { questions: "x" },
      { questions: [{ question: "", options: [{ label: "A" }] }] },
      { questions: [{ question: "Q", options: [] }] },
      { questions: [{ question: "Q", options: [{ label: "" }] }] },
      { questions: [{ question: "Q", options: [{ label: 1 }] }] },
      { questions: [{ question: "Q", options: [{ label: "A" }, { label: "A" }] }] },
      { questions: [{ question: "Q", options: [{ label: "A" }], multiSelect: "yes" }] },
      { questions: [{ question: "Q".repeat(1001), options: [{ label: "A" }] }] },
      { questions: [{ question: "Q", options: Array.from({ length: 7 }, (_, i) => ({ label: `o${i}` })) }] },
      { questions: Array.from({ length: 5 }, () => ({ question: "Q", options: [{ label: "A" }] })) },
    ]) {
      expect(askQuestions(tool(bad)), JSON.stringify(bad)).toBeNull();
    }
  });
  it("控制字元與雙向控制字元被清除 (只當純文字)", () => {
    const q = askQuestions(tool({ questions: [{ question: "a\u202eb", options: [{ label: "x\u0007" }] }] }));
    expect(q?.[0]?.question).not.toContain("\u202e");
    expect(q?.[0]?.options[0]?.label).not.toContain("\u0007");
  });
  it("等回答的選擇題：之後沒有使用者訊息才算", () => {
    const user: Item = { kind: "user", seq: 9, text: "A", from: null };
    const text: Item = { kind: "text", seq: 7, text: "請選", truncated: false };
    expect(questionCards([tool(one), text]).open).toBe(5);
    expect(questionCards([tool(one), text, user]).open).toBeNull();
    expect(questionCards([text]).open).toBeNull();
  });
  it("分成好幾次呼叫的選擇題依先後合併；上一句之前的、其他 tool 不算", () => {
    const q = (seq: number, question: string) => tool({ questions: [{ question, options: [{ label: "A" }] }] }, { seq });
    const user: Item = { kind: "user", seq: 2, text: "A", from: null };
    const { cards, merged, open } = questionCards([q(1, "舊的"), user, q(3, "一"), tool(one, { seq: 4, tool: "Bash" }), q(5, "二")]);
    expect(open).toBe(5);
    expect([...merged]).toEqual([3]);
    expect([...cards].map(([seq, qs]) => [seq, qs.map((x) => x.question)])).toEqual([[1, ["舊的"]], [5, ["一", "二"]]]);
    expect(answerText(cards.get(5)!, [["A"], ["A"]])).toBe("- 一：A\n- 二：A");
  });
  it("回答的訊息", () => {
    const qs = askQuestions(tool(one))!;
    expect(answerText(qs, [["B"]])).toBe("用哪個？：B");
    expect(answerText(qs, [[]])).toBeNull();
    expect(answerText([...qs, { ...qs[0]!, question: "還有？", multiSelect: true }], [["A"], ["A", "B"]])).toBe("- 用哪個？：A\n- 還有？：A、B");
  });
  it("其他：自行輸入的回答", () => {
    expect(withOther(["A"], false, null)).toEqual(["A"]);
    expect(withOther(["A"], false, "  自己\n寫\t的  ")).toEqual(["自己 寫 的"]);
    expect(withOther(["A"], true, "C")).toEqual(["A", "C"]);
    expect(withOther(["A"], true, "A")).toEqual(["A"]);
    expect(withOther(["A"], false, "   ")).toEqual([]);
    expect(withOther([], false, "x".repeat(MAX_OTHER_CHARS))).toEqual(["x".repeat(MAX_OTHER_CHARS)]);
    expect(withOther([], false, "x".repeat(MAX_OTHER_CHARS + 1))).toEqual([]);
    const qs = askQuestions(tool(one))!;
    expect(answerText(qs, [withOther([], false, "都不要")])).toBe("用哪個？：都不要");
    expect(answerText(qs, [withOther([], false, "")])).toBeNull();
  });
  it("隱藏 tool 呼叫時選擇題仍顯示", () => {
    const rows = foldRows([tool(one), tool({}, { tool: "Bash", seq: 6 })], true, 0, true);
    expect(rows.map((r) => r.kind)).toEqual(["item", "fold"]);
  });
});

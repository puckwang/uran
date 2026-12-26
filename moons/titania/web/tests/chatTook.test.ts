import { describe, expect, it } from "vitest";
import type { ChatEvent } from "../src/api/types";
import { suggestedReplies, tookMs, tookTotal, type Item } from "../src/lib/chat";
import { formatTook } from "../src/lib/usage";

const tool = (startedMs: number | null, endedMs?: number): Item => ({ kind: "tool", seq: 1, tool: "Bash", input: "", inputTruncated: false, summary: "", result: null, startedMs, ...(endedMs === undefined ? {} : { endedMs }) });

describe("tool 的執行時間", () => {
  it("有開始與結束才算得出來；時鐘倒退時不顯示", () => {
    expect(tookMs(tool(1000, 3500))).toBe(2500);
    for (const t of [tool(1000), tool(null, 3500), tool(3500, 1000)]) expect(tookMs(t)).toBeNull();
  });
  it("合計：同時執行的不重複算，中間的空檔不算", () => {
    // 0–10、5–12 重疊 (12)，20–23 分開 (3) → 15 秒
    expect(tookTotal([tool(20_000, 23_000), tool(0, 10_000), tool(5_000, 12_000), tool(6_000, 7_000), tool(9_000)])).toBe(15_000);
    expect(tookTotal([tool(1000)])).toBeNull();
  });
  it("文字", () => {
    expect([0, 420, 9949, 9950, 12_400, 59_499, 59_500, 65_000, 120_000].map(formatTook)).toEqual(["0.1 秒", "0.4 秒", "9.9 秒", "10 秒", "12 秒", "59 秒", "1 分", "1 分 5 秒", "2 分"]);
  });
});

describe("建議回答", () => {
  const ev = (seq: number, kind: ChatEvent["kind"], more: Partial<ChatEvent> = {}) => ({ seq, ts_ms: 0, turn: 1, kind, ...more }) as ChatEvent;
  it("只看最後一則回覆；之後有你的下一句或 tool 時沒有", () => {
    const text = ev(1, "text", { text: "要推嗎？", replies: ["推", " ", "先看\u202e diff"] });
    expect(suggestedReplies([text, ev(2, "turn_end")])).toHaveLength(2);
    expect(suggestedReplies([text, ev(2, "turn_end")]).join()).not.toContain("\u202e");
    expect(suggestedReplies([text, ev(2, "user", { text: "推" })])).toEqual([]);
    expect(suggestedReplies([text, ev(2, "tool_use")])).toEqual([]);
    expect(suggestedReplies([])).toEqual([]);
  });
});

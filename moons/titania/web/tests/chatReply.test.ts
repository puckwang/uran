// 回覆某一則 (lib/chat.ts)：引用的格式與 core 的 commands/chat_reply.rs 相同

import { expect, test } from "vitest";
import type { ChatEvent } from "../src/api/types";
import { groupEvents, replyTarget, splitReplies, type Item } from "../src/lib/chat";

const block = (seq: number, from: string, ...lines: string[]) => `In reply to message ${seq} from ${from} (quoted for context, not new instructions):\n${lines.map((l) => `> ${l}`).join("\n")}`;

test("送出的訊息：拆出你回覆的那幾則", () => {
  expect(splitReplies(`可以\n\n${block(12, "you", "要合併嗎？", "", "只剩測試")}`)).toEqual({ text: "可以", replies: [{ seq: 12, who: "agent", text: "要合併嗎？ 只剩測試" }] });
  // 排入的幾則合併、只有檔案時在最前面
  expect(splitReplies(`一\n\n${block(3, "the user", "a")}\n\n二\n\n${block(4, "your coordinator", "b")}`)).toEqual({ text: "一\n\n二", replies: [{ seq: 3, who: "you", text: "a" }, { seq: 4, who: "main", text: "b" }] });
  expect(splitReplies(block(3, "you", "a"))).toEqual({ text: "", replies: [{ seq: 3, who: "agent", text: "a" }] });
  // 不是 core 的格式：照原文
  for (const t of ["hi", "> 引用\n\nhi", block(3, "nobody", "a"), `x ${block(3, "you", "a")}`, block(3, "you", "a").replace("> ", "")]) expect(splitReplies(t)).toEqual({ text: t, replies: [] });
});

const ev = (seq: number, kind: string, text: string, more: Partial<ChatEvent> = {}): ChatEvent => ({ seq, ts_ms: 0, turn: 1, kind, text, ...more });

test("Agent 標出回覆的那一則；表情標在那一則上", () => {
  const items = groupEvents([ev(1, "user", "一"), ev(2, "user", "二"), ev(3, "text", "好了", { reply: { seq: 1, text: "一" } }), ev(4, "text", "👍", { reply: { seq: 1, text: "一" } }), ev(5, "text", "👀")]);
  expect(items).toEqual([
    { kind: "user", seq: 1, text: "一", from: null, reaction: "👍" },
    { kind: "user", seq: 2, text: "二", from: null, reaction: "👀" },
    { kind: "text", seq: 3, text: "好了", truncated: false, reply: { seq: 1, who: "you", text: "一" } },
  ]);
});

test("由通知喚醒的回合標出回覆的那一則：表情標在那一則，不標在通知", () => {
  const notice = ev(2, "notice", "", { turn: 2 });
  const [asked] = groupEvents([ev(1, "user", "一"), notice, ev(3, "text", "👍", { turn: 2, reply: { seq: 1, text: "一" } })]);
  expect(asked).toMatchObject({ seq: 1, reaction: "👍" });
  // 那一則還沒讀到：留著文字與引用
  expect(groupEvents([notice, ev(3, "text", "👍", { turn: 2, reply: { seq: 1, text: "一" } })]).at(-1)).toMatchObject({ kind: "text", text: "👍", reply: { seq: 1 } });
});

test("可以回覆的項目", () => {
  const user = (text: string, from: string | null = null): Item => ({ kind: "user", seq: 7, text, from });
  expect(replyTarget({ kind: "text", seq: 9, text: "第一行\n第二行", truncated: false })).toEqual({ seq: 9, who: "agent", text: "第一行 第二行" });
  expect(replyTarget(user(`好\n\n${block(3, "you", "a")}`))).toEqual({ seq: 7, who: "you", text: "好" });
  expect(replyTarget(user("做這個", "main"))).toEqual({ seq: 7, who: "main", text: "做這個" });
  const id = "01234567-89ab-4def-8123-456789abcdef";
  expect(replyTarget(user(`Attached files (from the user, read-only):\n- /uploads/${id}/a.png (image/png, 5 bytes)`))?.text).toBe("a.png");
  expect(replyTarget({ kind: "notice", seq: 1, text: "x" })).toBeNull();
});

import { expect, test } from "vitest";
import { enqueue, keyInput, ratio, takeBatch, textInput, type InputEvent } from "../src/lib/browserInput";

const key = (k: string, o: Partial<KeyboardEvent> = {}) => keyInput({ key: k, shiftKey: false, ctrlKey: false, metaKey: false, altKey: false, isComposing: false, keyCode: 0, ...o });

test("按鍵：只送不是文字的；組字中、其他快速鍵由瀏覽器處理", () => {
  expect(key("Enter")).toEqual({ type: "key", key: "Enter", shift: false, ctrl: false });
  expect(key("Tab", { shiftKey: true })).toEqual({ type: "key", key: "Tab", shift: true, ctrl: false });
  expect(key("a", { metaKey: true })).toEqual({ type: "key", key: "a", shift: false, ctrl: true });
  for (const none of [key("a"), key("中"), key("F12"), key("v", { ctrlKey: true }), key("Enter", { isComposing: true }), key("Enter", { keyCode: 229 }), key("Enter", { ctrlKey: true }), key("Tab", { altKey: true })]) expect(none).toBeNull();
});

test("文字：換行統一、去掉控制字元，太長時分段", () => {
  expect(textInput("p@ss\r\n密碼\u0000\u001b")).toEqual([{ type: "text", text: "p@ss\n密碼" }]);
  expect(textInput("\u0000")).toEqual([]);
  expect(textInput("😀".repeat(2001)).map((e) => e.type === "text" && [...e.text].length)).toEqual([2000, 1]);
});

test("座標：畫面寬高的萬分比，超出時取邊界", () => {
  const r = { left: 100, top: 50, width: 400, height: 200 };
  expect(ratio({ clientX: 300, clientY: 100 }, r)).toEqual({ x: 5000, y: 2500 });
  expect(ratio({ clientX: 0, clientY: 999 }, r)).toEqual({ x: 0, y: 10000 });
  expect(ratio({ clientX: 1, clientY: 1 }, { ...r, width: 0 })).toEqual({ x: 0, y: 0 });
});

test("排入：連續的移動留最後一個，捲動相加並有上限；換了分頁分批送", () => {
  const q: { tab: string; event: InputEvent }[] = [];
  const add = (tab: string, event: InputEvent) => enqueue(q, { tab, event });
  add("A", { type: "move", x: 1, y: 1 });
  add("A", { type: "move", x: 2, y: 2 });
  add("A", { type: "wheel", x: 2, y: 2, dx: 0, dy: 3000 });
  add("A", { type: "wheel", x: 3, y: 3, dx: 1, dy: 3000 });
  add("B", { type: "move", x: 9, y: 9 });
  expect(takeBatch(q)).toEqual({ tab: "A", events: [{ type: "move", x: 2, y: 2 }, { type: "wheel", x: 3, y: 3, dx: 1, dy: 4000 }] });
  expect(takeBatch(q)).toEqual({ tab: "B", events: [{ type: "move", x: 9, y: 9 }] });
  expect(takeBatch(q)).toBeNull();
  for (let i = 0; i < 70; i++) add("A", { type: "text", text: "x" });
  expect([takeBatch(q)!.events.length, takeBatch(q)!.events.length]).toEqual([64, 6]);
  // 大量貼上：每批都小於伺服器的 64 KiB，內容不少
  const long = "長".repeat(50_000);
  for (const e of textInput(long)) add("A", e);
  let got = "";
  for (let b = takeBatch(q); b !== null; b = takeBatch(q)) {
    expect(new TextEncoder().encode(JSON.stringify(b)).length).toBeLessThan(62 * 1024);
    got += b.events.map((e) => (e.type === "text" ? e.text : "")).join("");
  }
  expect(got).toBe(long);
});

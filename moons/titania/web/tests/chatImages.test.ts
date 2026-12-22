import { expect, it } from "vitest";
import type { ChatEvent, ChatImage } from "../src/api/types";
import { groupEvents, runningTool } from "../src/lib/chat";
import { dataUrl, imageSize, skippedText, visibleImages } from "../src/lib/chatImages";

const image = (over: Partial<ChatImage> = {}): ChatImage => ({ mime: "image/png", width: 2, height: 1, bytes: 9, offset: 0, sha256: "", ...over });
const ev = (seq: number, kind: string, over: Partial<ChatEvent> = {}): ChatEvent => ({ seq, ts_ms: seq, turn: 1, kind, ...over });

it("data: 網址：只收四種類型；每段各自編碼時解碼後合併", () => {
  // "abcd" + "ef" → "abcdef"
  expect(dataUrl("image/png", ["YWJjZA==", "ZWY="])).toBe("data:image/png;base64,YWJjZGVm");
  expect(dataUrl("image/webp", ["YWJj"])).toBe("data:image/webp;base64,YWJj");
  for (const mime of ["image/svg+xml", "text/html", "IMAGE/PNG", "image/png;x", ""]) expect(dataUrl(mime, ["YWJj"])).toBeNull();
  for (const bad of ["", "YW Jj", "YWJj\"onerror=1", "a=b="]) expect(dataUrl("image/png", [bad])).toBeNull();
});

it("圖片自成一項：接在 tool 之後，保留在事件中的編號；設定關閉的不顯示", () => {
  const items = groupEvents([
    ev(1, "tool_use", { tool: "Read", input: "{}", tool_use_id: "a" }),
    ev(2, "tool_use", { tool: "Bash", input: "{}", tool_use_id: "b" }),
    ev(3, "tool_result", { text: "[image]", tool_use_id: "a", images: [image({ skipped: "off" }), image()] }),
  ]);
  expect(items.map((i) => i.kind)).toEqual(["tool", "tool", "images"]);
  expect(items[2]).toMatchObject({ seq: 3, images: [{ n: 1 }] });
  // 另一個還在執行的 tool 仍是執行中
  expect(runningTool(items)?.tool).toBe("Bash");
  expect(groupEvents([ev(1, "tool_result", { images: [image({ skipped: "off" })] })]).map((i) => i.kind)).toEqual(["tool"]);
  expect(visibleImages(undefined)).toEqual([]);
});

it("大小與原因", () => {
  expect([imageSize(1), imageSize(2048), imageSize(1024 * 1024 * 1.5)]).toEqual(["1 KB", "2 KB", "1.5 MB"]);
  expect(skippedText("size")).toBe("圖片超過 4 MiB，沒有保存");
  expect(skippedText("新的原因")).toBe("圖片沒有保存");
});

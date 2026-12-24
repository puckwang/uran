import { afterEach, expect, test, vi } from "vitest";
import { trackVisualViewport } from "../src/lib/viewport";

let css = "";
class Sheet {
  replaceSync(text: string) {
    css = text;
  }
}

afterEach(() => vi.unstubAllGlobals());

test("版面高度：跟著鍵盤變矮，網頁放大時不變", () => {
  const vv = Object.assign(new EventTarget(), { height: 800, scale: 1 });
  vi.stubGlobal("window", { visualViewport: vv });
  vi.stubGlobal("document", { adoptedStyleSheets: [] });
  vi.stubGlobal("CSSStyleSheet", Sheet);
  const to = (height: number, scale: number) => {
    Object.assign(vv, { height, scale });
    vv.dispatchEvent(new Event("resize"));
    return css;
  };
  const stop = trackVisualViewport();
  expect(css).toBe(":root { --vvh: 800px; }");
  // 放大 2 倍、2.5 倍：可見區域變小，版面仍是 800
  expect(to(400, 2)).toBe(":root { --vvh: 800px; }");
  expect(to(320, 2.5)).toBe(":root { --vvh: 800px; }");
  // 鍵盤佔 300：沒有放大與放大 2 倍都是 500
  expect(to(500, 1)).toBe(":root { --vvh: 500px; }");
  expect(to(250, 2)).toBe(":root { --vvh: 500px; }");
  stop();
  expect(css).toBe("");
  expect(to(400, 1)).toBe("");
});

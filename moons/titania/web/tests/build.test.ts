import { describe, expect, it } from "vitest";
import indexHtml from "../index.html?raw";
import { lossText } from "../src/components/StaleBar";
import { checkDue, differs } from "../src/lib/build";

const A = "0123456789abcdef";
const B = "fedcba9876543210";

describe("前端是不是舊版", () => {
  it("兩個 build id 都合法而且不同才算", () => {
    expect(differs(A, B)).toBe(true);
    expect(differs(A, A)).toBe(false);
  });

  it.each([null, "", "__URAN_BUILD__", B.toUpperCase(), `${B}0`, `${B}, ${B}`])("回應沒有或格式不符：不提示 (%s)", (v) => {
    expect(differs(A, v)).toBe(false);
  });

  it("頁面沒有 build id (開發伺服器)：不提示", () => {
    expect(differs(null, B)).toBe(false);
  });

  it("index.html 帶著 titania 要換掉的字樣", () => {
    expect(indexHtml).toContain('<meta name="uran-build" content="__URAN_BUILD__" />');
  });

  it("剛收到或剛問過時不再問；時鐘倒退時照問", () => {
    const t = Date.now() + 60_000;
    expect(checkDue(t)).toBe(true);
    expect(checkDue(t + 9_999)).toBe(false);
    expect(checkDue(t + 10_000)).toBe(true);
    expect(checkDue(t)).toBe(true);
  });

  it("重新載入會失去的內容", () => {
    expect(lossText(0, true, 0)).toBeNull();
    expect(lossText(2, true, 0)).toBe("放棄 2 項未儲存的變更？");
    expect(lossText(0, false, 0)).toBe("放棄留言與對話的草稿？");
    expect(lossText(0, true, 1)).toBe("還有 1 個操作在進行，現在重新整理可能中斷，正在送出的內容不會保留。仍要重新整理？");
    expect(lossText(1, true, 2)).toBe("還有 2 個操作在進行，現在重新整理可能中斷，正在送出的內容與未儲存的變更不會保留。仍要重新整理？");
    expect(lossText(1, false, 0)).toBe("放棄 1 項未儲存的變更與留言與對話的草稿？");
  });
});

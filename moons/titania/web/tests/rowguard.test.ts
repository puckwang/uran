import { describe, expect, it } from "vitest";
import { nextRow, shifted } from "../src/lib/useRowGuard";

describe("就地處理的清單", () => {
  it("位移：同一個位置換成別的項目才算", () => {
    expect(shifted(["1", "2", "3"], ["2", "3"])).toBe(true);
    expect(shifted(["1", "2"], ["9", "1", "2"])).toBe(true);
    // 第一次載入、接在最後、拿掉最後一筆：已在畫面上的沒有移動
    expect(shifted([], ["1", "2"])).toBe(false);
    expect(shifted(["1"], ["1", "2"])).toBe(false);
    expect(shifted(["1", "2"], ["1"])).toBe(false);
  });

  it("項目消失後焦點的位置：下一筆，沒有時為最後一筆，清單空了為 -1", () => {
    expect(nextRow(["1", "2", "3"], "2", ["1", "3"])).toBe(1);
    expect(nextRow(["1", "2", "3"], "3", ["1", "2"])).toBe(1);
    expect(nextRow(["1"], "1", [])).toBe(-1);
    // 項目還在、按下的按鈕不見 (例如同一張卡片換成下一筆核准)
    expect(nextRow(["1", "2"], "2", ["2", "1"])).toBe(0);
  });
});

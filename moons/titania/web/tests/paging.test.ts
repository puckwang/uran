import { describe, expect, it } from "vitest";
import { accPage, accRows, clampPage, DEFAULT_PAGE_SIZE, matchText, MAX_PAGE_ITEMS, pageCount, pageItems, PAGE_SIZES, parsePageSize, rangeText, serverKeyword, slicePage } from "../src/lib/paging";

const range = (n: number) => Array.from({ length: n }, (_, i) => i + 1);

describe("paging", () => {
  it("每頁筆數：20、50、100，預設 50", () => {
    expect(PAGE_SIZES).toEqual([20, 50, 100]);
    expect(DEFAULT_PAGE_SIZE).toBe(50);
    expect(MAX_PAGE_ITEMS).toBe(7);
  });

  it("parsePageSize：只接受選項的原樣，其他用預設值", () => {
    expect(parsePageSize("20")).toBe(20);
    expect(parsePageSize("50")).toBe(50);
    expect(parsePageSize("100")).toBe(100);
    for (const bad of [null, "", "0", "19", "21", "101", "050", " 20", "20 ", "2e1", "20.0", "+20", "-20", "１００", "Infinity", "NaN"]) {
      expect(parsePageSize(bad), String(bad)).toBe(50);
    }
  });

  it("rangeText：目前範圍與總筆數的精確值", () => {
    expect(rangeText(1, 20, 99)).toBe("1 - 20 / 99");
    expect(rangeText(2, 20, 99)).toBe("21 - 40 / 99");
    expect(rangeText(5, 20, 99)).toBe("81 - 99 / 99");
    expect(rangeText(1, 50, 73)).toBe("1 - 50 / 73");
    expect(rangeText(2, 50, 73)).toBe("51 - 73 / 73");
    expect(rangeText(1, 100, 73)).toBe("1 - 73 / 73");
    expect(rangeText(1, 50, 50)).toBe("1 - 50 / 50");
    expect(rangeText(1, 20, 1)).toBe("1 - 1 / 1");
    expect(rangeText(1, 50, 0)).toBe("0 - 0 / 0");
    // 頁碼超出範圍：以最後一頁計算
    expect(rangeText(9, 20, 99)).toBe("81 - 99 / 99");
  });

  it("pageCount 的精確值與邊界", () => {
    expect(pageCount(0)).toBe(1);
    expect(pageCount(1)).toBe(1);
    expect(pageCount(49)).toBe(1);
    expect(pageCount(50)).toBe(1);
    expect(pageCount(51)).toBe(2);
    expect(pageCount(100)).toBe(2);
    expect(pageCount(101)).toBe(3);
    expect(pageCount(73)).toBe(2);
    expect(pageCount(7, 3)).toBe(3);
    expect(pageCount(-5)).toBe(1);
  });

  it("clampPage：限制在 1..pages", () => {
    expect(clampPage(0, 3)).toBe(1);
    expect(clampPage(-2, 3)).toBe(1);
    expect(clampPage(1, 3)).toBe(1);
    expect(clampPage(3, 3)).toBe(3);
    expect(clampPage(4, 3)).toBe(3);
    expect(clampPage(2.7, 3)).toBe(2);
    expect(clampPage(Number.NaN, 3)).toBe(1);
    expect(clampPage(Number.POSITIVE_INFINITY, 3)).toBe(1);
    expect(clampPage(5, 0)).toBe(1);
  });

  it("slicePage：每頁的內容與最後一頁", () => {
    const rows = range(123);
    const p1 = slicePage(rows, 1);
    expect(p1).toMatchObject({ page: 1, pages: 3, total: 123 });
    expect(p1.rows).toHaveLength(50);
    expect(p1.rows[0]).toBe(1);
    expect(p1.rows[49]).toBe(50);
    const p2 = slicePage(rows, 2);
    expect(p2.rows[0]).toBe(51);
    expect(p2.rows[49]).toBe(100);
    const p3 = slicePage(rows, 3);
    expect(p3.rows).toEqual(range(23).map((i) => i + 100));
    // 超出範圍 (例如篩選或刪除後變少)：改為最後一頁
    expect(slicePage(rows, 9)).toMatchObject({ page: 3, pages: 3 });
    expect(slicePage(rows, 9).rows).toHaveLength(23);
    // 剛好 50 筆：只有 1 頁
    expect(slicePage(range(50), 2)).toMatchObject({ page: 1, pages: 1, total: 50 });
    expect(slicePage(range(51), 2).rows).toEqual([51]);
    // 空清單
    expect(slicePage([], 1)).toEqual({ rows: [], page: 1, pages: 1, total: 0 });
  });

  it("matchText：去頭尾空白、不分大小寫的部分比對", () => {
    expect(matchText("@types/React", "react")).toBe(true);
    expect(matchText("left-pad", "  PAD ")).toBe(true);
    expect(matchText("left-pad", "")).toBe(true);
    expect(matchText("left-pad", "   ")).toBe(true);
    expect(matchText("left-pad", "right")).toBe(false);
    // 不做萬用字元或正規表示式解讀
    expect(matchText("left-pad", "l.*d")).toBe(false);
    expect(matchText("@types/*", "*")).toBe(true);
  });

  it("pageItems：最多 7 個位置，保留首尾與目前頁前後 1 頁", () => {
    // 總頁數 1
    expect(pageItems(1, 1)).toEqual([1]);
    // 總頁數 7：全部列出 (首、中、尾都一樣)
    for (const p of [1, 4, 7]) expect(pageItems(p, 7)).toEqual([1, 2, 3, 4, 5, 6, 7]);
    // 總頁數 8
    expect(pageItems(1, 8)).toEqual([1, 2, 3, 4, 5, "gap", 8]);
    expect(pageItems(4, 8)).toEqual([1, 2, 3, 4, 5, "gap", 8]);
    expect(pageItems(5, 8)).toEqual([1, "gap", 4, 5, 6, 7, 8]);
    expect(pageItems(8, 8)).toEqual([1, "gap", 4, 5, 6, 7, 8]);
    // 總頁數 20：首、靠近首、中、靠近尾、尾
    expect(pageItems(1, 20)).toEqual([1, 2, 3, 4, 5, "gap", 20]);
    expect(pageItems(4, 20)).toEqual([1, 2, 3, 4, 5, "gap", 20]);
    expect(pageItems(5, 20)).toEqual([1, "gap", 4, 5, 6, "gap", 20]);
    expect(pageItems(10, 20)).toEqual([1, "gap", 9, 10, 11, "gap", 20]);
    expect(pageItems(16, 20)).toEqual([1, "gap", 15, 16, 17, "gap", 20]);
    expect(pageItems(17, 20)).toEqual([1, "gap", 16, 17, 18, 19, 20]);
    expect(pageItems(20, 20)).toEqual([1, "gap", 16, 17, 18, 19, 20]);
    // 總頁數 2、3
    expect(pageItems(1, 2)).toEqual([1, 2]);
    expect(pageItems(2, 3)).toEqual([1, 2, 3]);
    // 總頁數 1000 (稽核的上限)
    expect(pageItems(500, 1000)).toEqual([1, "gap", 499, 500, 501, "gap", 1000]);
    expect(pageItems(999, 1000)).toEqual([1, "gap", 996, 997, 998, 999, 1000]);
    // 超出範圍時以最近的一頁為準
    expect(pageItems(30, 20)).toEqual([1, "gap", 16, 17, 18, 19, 20]);
    expect(pageItems(0, 20)).toEqual([1, 2, 3, 4, 5, "gap", 20]);
    expect(pageItems(1, 0)).toEqual([1]);
  });

  it("pageItems：每種組合都不超過 7 個位置、含首尾與目前頁、gap 至少省略 2 頁", () => {
    for (let n = 1; n <= 40; n++) {
      for (let p = 1; p <= n; p++) {
        const items = pageItems(p, n);
        expect(items.length).toBeLessThanOrEqual(7);
        expect(items[0]).toBe(1);
        expect(items[items.length - 1]).toBe(n);
        expect(items).toContain(p);
        if (p > 1) expect(items).toContain(p - 1);
        if (p < n) expect(items).toContain(p + 1);
        // 數字遞增；gap 前後至少差 3 (省略 2 頁以上，不會只藏 1 頁)
        for (let i = 1; i < items.length; i++) {
          const prev = items[i - 1];
          const cur = items[i];
          if (cur === "gap") {
            const next = items[i + 1];
            expect(typeof prev === "number" && typeof next === "number" && next - prev >= 3).toBe(true);
          } else if (typeof prev === "number") {
            expect(cur).toBe(prev + 1);
          }
        }
      }
    }
  });
});

describe("任務的關鍵字 (伺服器篩選)", () => {
  it("去掉前後空白；不合規則 (超過 100 字元、看不見的字元) 時不送 (只在畫面上篩選)", () => {
    expect(serverKeyword("  MR !34 ")).toBe("MR !34");
    expect(serverKeyword("")).toBe("");
    expect(serverKeyword("字".repeat(100))).toBe("字".repeat(100));
    expect(serverKeyword("字".repeat(101))).toBe("");
    expect(serverKeyword("a\u202eb")).toBe("");
    expect(serverKeyword("a\u200bb")).toBe("");
  });
});

describe("無限捲動累積的頁", () => {
  const empty = { key: "", pages: new Map<number, readonly string[]>() };
  it("依頁碼接起連續的頁，重讀同一頁時取代", () => {
    let a = accPage(empty, "k", 1, ["a", "b"]);
    a = accPage(a, "k", 2, ["c"]);
    expect(accRows(a, "k")).toEqual(["a", "b", "c"]);
    a = accPage(a, "k", 2, ["c2"]);
    expect(accRows(a, "k")).toEqual(["a", "b", "c2"]);
  });
  it("第 1 頁或換篩選時重來", () => {
    let a = accPage(accPage(empty, "k", 1, ["a"]), "k", 2, ["b"]);
    expect(accRows(accPage(a, "k", 1, ["x"]), "k")).toEqual(["x"]);
    a = accPage(a, "k2", 3, ["z"]);
    expect(accRows(a, "k2")).toEqual([]);
    expect(accRows(a, "k")).toEqual([]);
  });
  it("缺頁時只到缺頁之前", () => {
    const a = accPage(accPage(empty, "k", 1, ["a"]), "k", 3, ["c"]);
    expect(accRows(a, "k")).toEqual(["a"]);
  });
});

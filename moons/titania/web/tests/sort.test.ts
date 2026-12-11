import { describe, expect, it } from "vitest";
import { nextSort, sortRows } from "../src/lib/sort";

type R = { n: string; size: number | null };
const rows: R[] = [
  { n: "b", size: 3 },
  { n: "a10", size: null },
  { n: "a2", size: 3 },
  { n: "c", size: 1 },
];
const value = (r: R, k: "n" | "size") => (k === "n" ? r.n : r.size);

describe("sort", () => {
  it("nextSort：同一欄反向，換欄或還沒排序時用預設方向", () => {
    expect(nextSort(null, "n")).toEqual({ key: "n", dir: 1 });
    expect(nextSort({ key: "n", dir: 1 }, "n")).toEqual({ key: "n", dir: -1 });
    expect(nextSort({ key: "n", dir: -1 }, "n")).toEqual({ key: "n", dir: 1 });
    expect(nextSort({ key: "n", dir: -1 }, "size")).toEqual({ key: "size", dir: 1 });
    expect(nextSort({ key: "n", dir: 1 }, "size", -1)).toEqual({ key: "size", dir: -1 });
  });

  it("字串：數字感知 (a2 在 a10 前)", () => {
    expect(sortRows(rows, { key: "n", dir: 1 }, value).map((r) => r.n)).toEqual(["a2", "a10", "b", "c"]);
    expect(sortRows(rows, { key: "n", dir: -1 }, value).map((r) => r.n)).toEqual(["c", "b", "a10", "a2"]);
  });

  it("數字：相同時維持原順序，null 一律在最後", () => {
    expect(sortRows(rows, { key: "size", dir: 1 }, value).map((r) => r.n)).toEqual(["c", "b", "a2", "a10"]);
    expect(sortRows(rows, { key: "size", dir: -1 }, value).map((r) => r.n)).toEqual(["b", "a2", "c", "a10"]);
  });

  it("不改原陣列", () => {
    const copy = rows.map((r) => r.n);
    sortRows(rows, { key: "n", dir: -1 }, value);
    expect(rows.map((r) => r.n)).toEqual(copy);
  });
});

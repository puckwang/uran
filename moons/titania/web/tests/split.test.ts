import { describe, expect, it } from "vitest";
import { clampSize, parseSize, stepSize } from "../src/lib/split";

const R = { min: 320, max: 960, initial: 480 };

describe("可拖曳的分割", () => {
  it("限制在範圍內並取整數", () => {
    const cases: [number, number][] = [[100, 320], [320, 320], [480.4, 480], [480.5, 481], [960, 960], [961, 960], [Number.NaN, 480], [Number.POSITIVE_INFINITY, 480]];
    for (const [n, want] of cases) expect(clampSize(n, R), String(n)).toBe(want);
  });
  it("存的值只認十進位整數", () => {
    expect(parseSize(null, R)).toBe(480);
    expect(parseSize("600", R)).toBe(600);
    expect(parseSize("9999", R)).toBe(960);
    expect(parseSize("12", R)).toBe(320);
    for (const bad of ["", "-1", "1e3", "0x200", " 300", "300px", "300.5", "12345", "３００"]) expect(parseSize(bad, R), bad).toBe(480);
  });
  it("方向鍵移動分隔線：右邊與上方的區塊方向相反，其他鍵不處理", () => {
    expect(stepSize(480, "ArrowRight", "x", 1, R)).toBe(496);
    expect(stepSize(480, "ArrowRight", "x", -1, R)).toBe(464);
    expect(stepSize(480, "ArrowLeft", "x", -1, R)).toBe(496);
    expect(stepSize(480, "ArrowDown", "y", 1, R)).toBe(496);
    expect(stepSize(480, "ArrowUp", "y", 1, R)).toBe(464);
    expect(stepSize(330, "ArrowLeft", "x", 1, R)).toBe(320);
    expect(stepSize(480, "Home", "x", -1, R)).toBe(320);
    expect(stepSize(480, "End", "y", 1, R)).toBe(960);
    expect(stepSize(480, "ArrowUp", "x", 1, R)).toBeNull();
    expect(stepSize(480, "ArrowLeft", "y", 1, R)).toBeNull();
    expect(stepSize(480, "Enter", "x", 1, R)).toBeNull();
  });
});

import { describe, expect, it } from "vitest";
import { planProgress, stepLabel } from "../src/lib/plan";

describe("planProgress", () => {
  it("沒有計畫或沒有項目時為 null", () => {
    expect(planProgress(null)).toBeNull();
    expect(planProgress(undefined)).toBeNull();
    expect(planProgress({ done: 0, total: 0, current: null, steps: [] })).toBeNull();
  });
  it("完成數、總數與進行中的項目 (清單沒有 steps 也可以)", () => {
    expect(planProgress({ done: 1, total: 5, current: "b", steps: [] })).toEqual({ done: 1, total: 5, current: "b" });
    expect(planProgress({ done: 1, total: 1, current: null, steps: [{ text: "a", status: "completed" }] })).toEqual({ done: 1, total: 1, current: null });
  });
  it("完成數限制在 0 到總數", () => {
    expect(planProgress({ done: 9, total: 4, current: null, steps: [] })?.done).toBe(4);
    expect(planProgress({ done: -1, total: 4, current: null, steps: [] })?.done).toBe(0);
  });
  it("狀態文字：不認得的為未開始", () => {
    expect(["completed", "in_progress", "pending", "x"].map(stepLabel)).toEqual(["已完成", "進行中", "未開始", "未開始"]);
  });
});

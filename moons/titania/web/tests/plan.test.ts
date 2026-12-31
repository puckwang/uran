import { describe, expect, it } from "vitest";
import { cardOpen, moreText, panelStep, planFraction, planLive, planProgress, planText, stepLabel, stepState } from "../src/lib/plan";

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

describe("planFraction、planText (頭像的進度環)", () => {
  const plan = (done: number, total: number) => ({ done, total, current: null, steps: [] });
  it("完成比例與文字", () => {
    expect(planFraction(plan(2, 4))).toBe(0.5);
    expect(planFraction(plan(1, 3))).toBe(1 / 3);
    expect(planText(plan(2, 4))).toBe("計畫 2/4");
  });
  it("完成數超過總數時視為全部完成；負數為 0", () => {
    expect(planFraction(plan(5, 4))).toBe(1);
    expect(planText(plan(5, 4))).toBe("計畫 4/4");
    expect(planFraction(plan(-1, 4))).toBe(0);
  });
  it("沒有計畫或總數為 0 時沒有進度", () => {
    expect(planFraction(null)).toBeNull();
    expect(planFraction(plan(0, 0))).toBeNull();
    expect(planText(undefined)).toBe("");
    expect(planText(plan(0, 0))).toBe("");
  });
});

describe("勾選清單 (Thread 卡片、Thread 面板)", () => {
  const step = (text: string, status: string) => ({ text, status });
  const plan = (steps: { text: string; status: string }[]) => ({ done: steps.filter((s) => s.status === "completed").length, total: steps.length, current: null, steps });
  it("一項的狀態：完成、進行中，其他 (含不認得的) 為未開始", () => {
    expect(["completed", "in_progress", "pending", "deleted", ""].map((s) => stepState(s))).toEqual(["completed", "in_progress", "pending", "pending", "pending"]);
  });
  it("回合結束後仍是進行中的為未標完成，其他不變；等你回答時回合還在進行", () => {
    expect(["completed", "in_progress", "pending"].map((s) => stepState(s, false))).toEqual(["completed", "unmarked", "pending"]);
    expect(stepLabel("unmarked")).toBe("未標完成");
    expect(["running", "waiting", "review", "idle", "failed", "closed", ""].map(planLive)).toEqual([true, true, false, false, false, false, false]);
  });
  it("主對話的卡片只有執行中的 Thread 預設展開", () => {
    expect(["running", "waiting", "review", "idle", "failed", "closed"].map(cardOpen)).toEqual([true, false, false, false, false, false]);
  });
  it("面板：進行中的那一項與還有幾項沒完成", () => {
    const p = panelStep(plan([step("a", "completed"), step("b", "completed"), step("c", "in_progress"), step("d", "pending")]))!;
    expect(p).toEqual({ current: step("c", "in_progress"), more: 1, expandable: true });
    expect(moreText(p)).toBe("還有 1 項 · 展開");
  });
  it("面板：沒有進行中的項目時 more 為所有沒完成的；全部完成時只能展開看", () => {
    expect(panelStep(plan([step("a", "pending"), step("b", "x")]))).toEqual({ current: null, more: 2, expandable: true });
    const done = panelStep(plan([step("a", "completed")]))!;
    expect(done).toEqual({ current: null, more: 0, expandable: true });
    expect(moreText(done)).toBe("展開");
    // 只有一項且進行中：沒有其他可展開的
    expect(panelStep(plan([step("a", "in_progress")]))).toEqual({ current: step("a", "in_progress"), more: 0, expandable: false });
  });
  it("面板：沒有項目 (已封存的 Thread 只帶進度、沒有計畫) 時為 null", () => {
    expect(panelStep(null)).toBeNull();
    expect(panelStep({ done: 1, total: 3, current: null, steps: [] })).toBeNull();
  });
});

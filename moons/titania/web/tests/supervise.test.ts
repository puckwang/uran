import { describe, expect, it } from "vitest";
import type { AgentView } from "../src/api/types";
import { addedPairs, checkSupervision, isCustomModel, MAX_SUPERVISES, MODEL_CUSTOM, MODEL_OPTIONS, modelOptions, parseModel, parsePermissionMode, superviseOptions, supervisorOptions, toggle, usedModels } from "../src/lib/supervise";

const view = (name: string, supervises: string[] = [], configured = true): AgentView => ({
  name,
  state: "off",
  task_id: null,
  task_title: null,
  environment: "default",
  sessions: 0,
  stuck_task: null,
  configured,
  supervises,
});

describe("模型欄位", () => {
  it("空白為預設，合法的名稱與別名照原樣 (去掉前後空白)", () => {
    expect(parseModel("")).toEqual({ model: null });
    expect(parseModel("   ")).toEqual({ model: null });
    expect(parseModel(" opus ")).toEqual({ model: "opus" });
    for (const ok of ["sonnet", "claude-opus-5-5", "opus[1m]", "a.b_c", "4o", "a".repeat(64)]) expect(parseModel(ok)).toEqual({ model: ok });
  });
  it("選項、大小寫、中間空白、全形、隱藏字元、過長都拒絕", () => {
    for (const bad of ["-p", "--dangerously-skip-permissions", "Opus", "op us", "ｏｐｕｓ", "opus\u202e", "opus\u200b", "a;b", "a/b", "_x", "a".repeat(65)]) {
      expect(parseModel(bad)).toHaveProperty("error");
    }
  });
});

describe("監督的選項", () => {
  // lead 監督 a；b、c 沒有關係；gone 已從設定移除
  const agents = [view("lead", ["a"]), view("a"), view("b"), view("c"), view("gone", [], false)];
  it("可以被監督：設定中、不是自己、沒有監督別人", () => {
    expect(superviseOptions(agents, "b")).toEqual(["a", "c"]);
    expect(superviseOptions(agents, "lead")).toEqual(["a", "b", "c"]);
    expect(superviseOptions(agents, "new")).toEqual(["a", "b", "c"]);
  });
  it("可以當 Supervisor：設定中、不是自己、沒有被別人監督", () => {
    expect(supervisorOptions(agents, "b")).toEqual(["lead", "c"]);
    // 自己監督的對象也不能監督自己
    expect(supervisorOptions(agents, "lead")).toEqual(["b", "c"]);
    expect(supervisorOptions(agents, "a")).toEqual(["lead", "b", "c"]);
  });
  it("兩層：同時監督別人又被監督時拒絕；上限 16", () => {
    expect(checkSupervision(["a"], [])).toBeNull();
    expect(checkSupervision([], ["lead"])).toBeNull();
    expect(checkSupervision(["a"], ["lead"])).not.toBeNull();
    const many = Array.from({ length: MAX_SUPERVISES + 1 }, (_, i) => `w${i}`);
    expect(checkSupervision(many.slice(0, MAX_SUPERVISES), [])).toBeNull();
    expect(checkSupervision(many, [])).not.toBeNull();
  });
  it("只有新增的監督關係需要確認", () => {
    const before = { supervises: ["a"], supervisors: [] };
    expect(addedPairs("lead", before, before)).toEqual([]);
    expect(addedPairs("lead", before, { supervises: [], supervisors: [] })).toEqual([]);
    expect(addedPairs("lead", before, { supervises: ["a", "b"], supervisors: [] })).toEqual(["lead → b"]);
    expect(addedPairs("b", { supervises: [], supervisors: [] }, { supervises: [], supervisors: ["lead"] })).toEqual(["lead → b"]);
  });
  it("勾選保持選項的順序", () => {
    expect(toggle(["a", "b", "c"], ["c"], "a", true)).toEqual(["a", "c"]);
    expect(toggle(["a", "b", "c"], ["a", "c"], "a", false)).toEqual(["c"]);
  });
});

describe("permission mode", () => {
  it("選單的值：空白與清單外 (含 bypassPermissions) 為 null", () => {
    expect(parsePermissionMode("")).toBeNull();
    expect(parsePermissionMode("bypassPermissions")).toBeNull();
    expect(parsePermissionMode("acceptedits")).toBeNull();
    for (const m of ["default", "acceptEdits", "plan", "auto", "dontAsk"]) expect(parsePermissionMode(m)).toBe(m);
  });
});

describe("模型選單", () => {
  it("別名與預設在選單內，其他值顯示為「其他」", () => {
    expect(MODEL_OPTIONS.map((o) => o.value)).toEqual(["", "opus", "sonnet", "haiku", MODEL_CUSTOM]);
    expect(isCustomModel(null)).toBe(false);
    expect(isCustomModel("  ")).toBe(false);
    expect(isCustomModel("sonnet")).toBe(false);
    expect(isCustomModel(" opus ")).toBe(false);
    expect(isCustomModel("claude-opus-5-5")).toBe(true);
    expect(isCustomModel("opus[1m]")).toBe(true);
    expect(isCustomModel("Opus")).toBe(true);
  });
});

describe("預設模型標出實際用到的", () => {
  it("依回合數多到少；沒有名稱或沒有回合的不算", () => {
    expect(usedModels([{ model: "claude-sonnet-5-5", turns: 3 }, { model: "claude-opus-5-5", turns: 9 }, { model: "", turns: 5 }, { model: "claude-haiku-5-5", turns: 0 }])).toEqual(["claude-opus-5-5", "claude-sonnet-5-5"]);
  });
  it("選單的「預設」", () => {
    expect(modelOptions([])[0]).toEqual({ value: "", label: "預設" });
    expect(modelOptions(["claude-opus-5-5"])[0]).toEqual({ value: "", label: "預設 (實際：claude-opus-5-5)" });
    expect(modelOptions(["claude-opus-5-5", "claude-haiku-5-5"])[0]!.label).toBe("預設 (實際：claude-opus-5-5 等)");
    expect(modelOptions(["x"]).map((o) => o.value)).toEqual(MODEL_OPTIONS.map((o) => o.value));
  });
});

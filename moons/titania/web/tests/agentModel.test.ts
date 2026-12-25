import { describe, expect, it } from "vitest";
import { isCustomModel, MODEL_CUSTOM, MODEL_OPTIONS, modelOptions, parseModel, parsePermissionMode, toggle, turnLabel, turnOptions, usedModels } from "../src/lib/agentModel";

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

describe("勾選清單", () => {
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
    expect(MODEL_OPTIONS.map((o) => o.value)).toEqual(["", "opus", "sonnet", "haiku", "fable", MODEL_CUSTOM]);
    expect(isCustomModel(null)).toBe(false);
    expect(isCustomModel("  ")).toBe(false);
    expect(isCustomModel("sonnet")).toBe(false);
    expect(isCustomModel(" opus ")).toBe(false);
    expect(isCustomModel("claude-opus-5-5")).toBe(true);
    expect(isCustomModel("opus[1m]")).toBe(true);
    expect(isCustomModel("Opus")).toBe(true);
  });
});

describe("一段對話的模型與思考深度", () => {
  const none = { model: null, effort: null };
  it("按鈕：實際使用的優先，其次是對話指定的、Agent 的設定", () => {
    expect(turnLabel(none, none, null)).toBe("預設模型");
    expect(turnLabel(none, { model: "opus", effort: "high" }, null)).toBe("opus · high");
    expect(turnLabel({ model: "sonnet", effort: "low" }, { model: "opus", effort: "high" }, null)).toBe("sonnet · low");
    expect(turnLabel({ model: "sonnet", effort: null }, none, "claude-sonnet-5-5")).toBe("claude-sonnet-5-5");
  });
  it("選單：第一項是 Agent 的設定；目前的值不在選項中時也列出", () => {
    expect(turnOptions(["a", "b"], null, null).map((o) => [o.value, o.label])).toEqual([[null, "Agent 的設定"], ["a", "a"], ["b", "b"]]);
    expect(turnOptions(["a"], "x-1", "a").map((o) => [o.value, o.label])).toEqual([[null, "Agent 的設定 (a)"], ["x-1", "x-1"], ["a", "a"]]);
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

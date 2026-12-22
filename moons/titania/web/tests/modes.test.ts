import { describe, expect, it } from "vitest";
import type { AgentDetail } from "../src/api/types";
import { agentMenu } from "../src/pages/Agents";
import { baseBody, coordinatesOf, coordinateSummary, DEFAULT_APPROVES, depthHint, loosening, modeFields, modeState, modeTags, queueNames, type ModeState } from "../src/lib/modes";
import { modesForm } from "../src/lib/agentForm";

const detail = (patch: Partial<AgentDetail> = {}): AgentDetail =>
  ({
    name: "main",
    environment: "default",
    model: null,
    permission_mode: null,
    coordinates: [],
    icon: null,
    parallel: 1,
    compact: null,
    disabled_tools: [],
    memory: "",
    settings: "{}",
    memory_sha256: "",
    settings_sha256: "",
    usage: { tools: [], skills: [], tokens: [], last_ms: null, hook_warning: false },
    ...patch,
  }) as AgentDetail;

/** Agent 頁的表單是否算改過 */
const modesDirty = (a: ModeState, b: ModeState) => JSON.stringify(modesForm(a)) !== JSON.stringify(modesForm(b));

describe("模式的狀態", () => {
  it("新版 core：依 modes、coordinates (`*` 為全部)、thread_depth、approves", () => {
    expect(modeState(detail({ modes: ["coordinate", "tasks"], coordinates: ["*"], thread_depth: 2, parallel: 3, approves: ["comment"] }))).toEqual({ coordinate: true, tasks: true, scope: "all", picked: [], depth: 2, parallel: 3, approves: ["comment"] });
    expect(modeState(detail({ modes: ["coordinate"], coordinates: ["reviewer", "web"] }))).toMatchObject({ coordinate: true, tasks: false, scope: "picked", picked: ["reviewer", "web"], depth: 1 });
    // 開著指揮、沒有其他 Agent：只有自己
    expect(modeState(detail({ modes: ["coordinate"] }))).toMatchObject({ coordinate: true, scope: "none" });
    // 沒開指揮：coordinates 仍保留 (範圍照實顯示)
    expect(modeState(detail({ modes: [], coordinates: ["reviewer"] }))).toMatchObject({ coordinate: false, scope: "picked" });
  });

  it("舊版 core (沒有 modes)：coordinates 有值才是開著指揮，任務佇列關著 (同遷移)；省略的欄位用預設", () => {
    expect(modeState(detail({ coordinates: ["reviewer"] }))).toMatchObject({ coordinate: true, tasks: false, depth: 1, approves: DEFAULT_APPROVES });
    expect(modeState(detail())).toMatchObject({ coordinate: false, tasks: false, scope: "none" });
  });

  it("層數限制在 1..=3", () => {
    expect(modeState(detail({ thread_depth: 0 })).depth).toBe(1);
    expect(modeState(detail({ thread_depth: 9 })).depth).toBe(3);
  });
});

const base: ModeState = { coordinate: true, tasks: false, scope: "none", picked: [], depth: 1, parallel: 1, approves: DEFAULT_APPROVES };

describe("送出的欄位", () => {
  it("coordinates 依範圍：不行為空、勾選的為清單 (排序)、全部為 `*`", () => {
    expect(coordinatesOf({ ...base, scope: "none", picked: ["x"] })).toEqual([]);
    expect(coordinatesOf({ ...base, scope: "picked", picked: ["web", "reviewer"] })).toEqual(["reviewer", "web"]);
    expect(coordinatesOf({ ...base, scope: "all", picked: ["x"] })).toEqual(["*"]);
  });

  it("modes、thread_depth、approves 只在改過時送；coordinates、parallel 一律送", () => {
    expect(modeFields(base, base)).toEqual({ coordinates: [], parallel: 1 });
    expect(modeFields(base, { ...base, tasks: true, parallel: 2 })).toEqual({ coordinates: [], parallel: 2, modes: ["coordinate", "tasks"] });
    expect(modeFields(base, { ...base, coordinate: false })).toEqual({ coordinates: [], parallel: 1, modes: [] });
    expect(modeFields(base, { ...base, depth: 3 })).toEqual({ coordinates: [], parallel: 1, thread_depth: 3 });
    // approves：順序依 core 的清單；只換順序不算改
    expect(modeFields(base, { ...base, approves: ["create_mr", "clone", "comment", "push"] })).toEqual({ coordinates: [], parallel: 1, approves: ["comment", "push", "create_mr", "clone"] });
    expect(modeFields(base, { ...base, approves: ["create_mr", "push", "comment"] })).toEqual({ coordinates: [], parallel: 1 });
  });

  it("表單是否修改：勾選的 Agent 只在範圍為勾選時才算", () => {
    expect(modesDirty(base, { ...base, picked: ["x"] })).toBe(false);
    expect(modesDirty(base, { ...base, scope: "picked", picked: ["x"] })).toBe(true);
    expect(modesDirty(base, { ...base, scope: "picked", picked: [] })).toBe(false);
    expect(modesDirty(base, { ...base, approves: [...DEFAULT_APPROVES].reverse() })).toBe(false);
  });

  it("設定頁的表：其他欄位維持伺服器的值", () => {
    const d = detail({ model: "opus", compact: 70, disabled_tools: ["WebFetch"], parallel: 2, coordinates: ["reviewer"] });
    expect(baseBody(d)).toEqual({ name: "main", environment: "default", model: "opus", permission_mode: null, coordinates: ["reviewer"], icon: null, parallel: 2, compact: 70, compact_tokens: null, context_1m: null, subagent_model: null, read_gate: null, disabled_tools: ["WebFetch"] });
  });
});

describe("放寬 (先確認)", () => {
  const off: ModeState = { ...base, coordinate: false };
  it("開指揮、開任務佇列", () => {
    expect(loosening(off, base)).toEqual(["開啟指揮"]);
    expect(loosening(base, { ...base, tasks: true })).toEqual(["開啟任務佇列"]);
  });
  it("擴大指揮範圍：多了勾選的 Agent、改成全部；從全部改成勾選的不算", () => {
    expect(loosening(base, { ...base, scope: "picked", picked: ["reviewer"] })).toEqual(["可指揮 reviewer"]);
    const picked: ModeState = { ...base, scope: "picked", picked: ["reviewer"] };
    expect(loosening(picked, { ...picked, picked: ["reviewer", "web"] })).toEqual(["可指揮 web"]);
    expect(loosening(picked, { ...picked, picked: [] })).toEqual([]);
    expect(loosening(picked, { ...picked, scope: "all" })).toEqual(["指揮全部 Agent"]);
    expect(loosening({ ...base, scope: "all" }, { ...base, scope: "picked", picked: ["web"] })).toEqual([]);
    // 原本沒開指揮：原有的範圍不算 (重新開啟時整個都是放寬)
    expect(loosening({ ...off, scope: "picked", picked: ["web"] }, { ...base, scope: "picked", picked: ["web"] })).toEqual(["開啟指揮", "可指揮 web"]);
  });
  it("加深層數、多了代你核准的請求；收窄不算；沒開指揮時層數與範圍不算", () => {
    expect(loosening(base, { ...base, depth: 3 })).toEqual(["Thread 最多 3 層"]);
    expect(loosening({ ...base, depth: 3 }, { ...base, depth: 2 })).toEqual([]);
    expect(loosening(base, { ...base, approves: [...DEFAULT_APPROVES, "clone"] })).toEqual(["代你核准 Clone"]);
    expect(loosening(base, { ...base, approves: ["comment"] })).toEqual([]);
    expect(loosening(off, { ...off, depth: 3, scope: "all" })).toEqual([]);
    // 代你核准多了：不論指揮開關都要確認 (core 記 loosening)
    expect(loosening(base, { ...off, approves: [...DEFAULT_APPROVES, "clone"] })).toEqual(["代你核准 Clone"]);
    expect(loosening(base, { ...base, coordinate: false, tasks: false })).toEqual([]);
  });
});

describe("顯示", () => {
  it("表的摘要、層數的說明、新增對話的模式標示", () => {
    expect(coordinateSummary(base)).toBe("只有自己／1 層");
    expect(coordinateSummary({ ...base, scope: "picked", picked: ["web", "reviewer"], depth: 2 })).toBe("reviewer、web／2 層");
    expect(coordinateSummary({ ...base, scope: "all", depth: 3 })).toBe("全部／3 層");
    expect(depthHint(1)).toBe("Thread 不再開 Thread");
    expect(depthHint(3)).toBe("Thread 可再開 2 層");
    expect(modeTags({ coordinate: true, tasks: true })).toEqual(["指揮", "任務佇列"]);
    expect(modeTags({ coordinate: false, tasks: false })).toEqual([]);
  });

  it("Agent 頁的左側選單：網址帶區塊，程序只在有資料時出現", () => {
    const menu = agentMenu("main", false);
    expect(menu.map((m) => m.label)).toEqual(["模式", "執行", "Context", "Tool", "Tool 權限", "CLAUDE.md", "用量", "對話", "Repository"]);
    expect(menu[0]!.href).toBe("#/agents/main?section=modes");
    expect(agentMenu("main", true).at(-1)).toEqual({ key: "procs", label: "程序", href: "#/agents/main?section=procs" });
  });
});

describe("設定 → 工作模式的表", () => {
  it("切換一個模式：其他欄位維持原值，只送改過的 modes；開啟為放寬，關閉不是", async () => {
    const { toggleMode } = await import("../src/pages/WorkModes");
    const d = detail({ modes: ["coordinate"], coordinates: ["reviewer"], thread_depth: 2, model: "opus", parallel: 2 });
    const on = toggleMode(d, "tasks", true);
    expect(on.loosen).toEqual(["開啟任務佇列"]);
    expect(on.body).toEqual({ ...baseBody(d), coordinates: ["reviewer"], parallel: 2, modes: ["coordinate", "tasks"] });
    expect(on.body).not.toHaveProperty("thread_depth");
    const off = toggleMode(d, "coordinate", false);
    expect(off.loosen).toEqual([]);
    expect(off.body).toMatchObject({ modes: [], coordinates: ["reviewer"], model: "opus" });
    // 重新開啟指揮：原本勾選的 Agent 與層數都算放寬
    const again = toggleMode(detail({ modes: [], coordinates: ["reviewer"], thread_depth: 2 }), "coordinate", true);
    expect(again.loosen).toEqual(["開啟指揮", "可指揮 reviewer", "Thread 最多 2 層"]);
    // 舊版 core (沒有 modes)：coordinates 有值即開著指揮
    expect(toggleMode(detail({ coordinates: ["reviewer"] }), "tasks", true).body).toMatchObject({ modes: ["coordinate", "tasks"] });
  });
});

describe("可以指定任務的 Agent", () => {
  it("設定好且開著任務佇列；舊版 core 沒有 modes 時列出全部", () => {
    const a = (name: string, modes: string[] | undefined, configured = true) => ({ name, configured, ...(modes ? { modes } : {}) });
    expect(queueNames([a("chat", []), a("lead", ["coordinate"]), a("dev", ["coordinate", "tasks"]), a("gone", ["tasks"], false), a("old", undefined)])).toEqual(["dev", "old"]);
  });
});

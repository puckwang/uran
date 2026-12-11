import { describe, expect, it } from "vitest";
import type { ClaudeEditView } from "../src/api/types";
import { canStopEdit, editMinutesLeft, editPhaseText } from "../src/lib/claudeEdit";
import { claudeLayers, layerSummary } from "../src/lib/claudeLayers";
import { DIFF_MAX_LINES, lineDiff, mentionsField } from "../src/lib/diff";
import { href, navPage, parseRoute } from "../src/lib/router";
import { FORMS, rowsOf, START_KEYS, startNeeded } from "../src/lib/settings";
import { appliedText } from "../src/pages/System";
import { todoCounts, todoGroups } from "../src/pages/Agents";

describe("設定的層級", () => {
  it("CLAUDE.md：5 層，目前的位置依編輯的地方", () => {
    const g = claudeLayers("memory", "global");
    expect(g.layers.map((l) => l.name)).toEqual(["Managed", "全域", "Environment", "Agent", "repo 內的"]);
    expect(g.rule).toBe("全部載入，後面的補充前面的");
    expect(g.current).toBe("global");
    expect(layerSummary(g, "global")).toBe("第 2 層 (共 5 層)：全域");
    const e = claudeLayers("memory", "environment", { env: "web" });
    expect(e.layers[2]!.detail).toBe("~/.uran/environments/web/CLAUDE.md = 容器內 ~/.claude/CLAUDE.md");
    expect(layerSummary(e, "environment")).toBe("第 3 層 (共 5 層)：Environment");
    const a = claudeLayers("memory", "agent", { agent: "main" });
    expect(a.layers[3]!.detail).toBe("/workspace/main/CLAUDE.md，agent 也可修改");
    expect(layerSummary(a, "agent")).toBe("第 4 層 (共 5 層)：Agent");
    // 沒有名稱時用預留字
    expect(claudeLayers("memory", "global").layers[2]!.detail).toContain("<名稱>");
  });

  it("settings.json：3 層；全域與 Environment 都在第 3 層 (合併)，Agent 的 Tool 權限在第 2 層", () => {
    const g = claudeLayers("settings", "global");
    expect(g.layers.map((l) => l.name)).toEqual(["Managed", "Agent 的 Tool 權限", "全域 + Environment 合併"]);
    expect(g.rule).toBe("值：上面的優先；權限：任何一層 deny > ask > allow");
    expect(layerSummary(g, "global")).toBe("第 3 層 (共 3 層)：全域 + Environment 合併 · 全域的部分");
    expect(layerSummary(claudeLayers("settings", "environment"), "environment")).toBe("第 3 層 (共 3 層)：全域 + Environment 合併 · Environment 的部分");
    expect(layerSummary(claudeLayers("settings", "agent"), "agent")).toBe("第 2 層 (共 3 層)：Agent 的 Tool 權限");
  });
});

describe("前後的差異", () => {
  it("逐行標示刪除與新增 (LCS)", () => {
    const d = lineDiff("a\nb\nc\n", "a\nx\nc\nd\n");
    expect(d.before).toEqual([
      { text: "a", changed: false },
      { text: "b", changed: true },
      { text: "c", changed: false },
    ]);
    expect(d.after).toEqual([
      { text: "a", changed: false },
      { text: "x", changed: true },
      { text: "c", changed: false },
      { text: "d", changed: true },
    ]);
    expect(d.same).toBe(false);
  });

  it("相同、空白、全部不同", () => {
    expect(lineDiff("a\nb", "a\nb\n").same).toBe(true);
    expect(lineDiff("", "")).toEqual({ before: [], after: [], same: true });
    const d = lineDiff("", "x");
    expect(d.after).toEqual([{ text: "x", changed: true }]);
    expect(d.same).toBe(false);
    // 重複的行：只配對一次
    const r = lineDiff("a\na", "a");
    expect(r.before.map((l) => l.changed)).toEqual([false, true]);
  });

  it("太長時不做 LCS：整段標為不同 (相同時都不標)", () => {
    const big = Array.from({ length: DIFF_MAX_LINES + 1 }, (_, i) => `l${i}`).join("\n");
    const d = lineDiff(big, `${big}\nmore`);
    expect(d.same).toBe(false);
    expect(d.before.every((l) => l.changed)).toBe(true);
    expect(lineDiff(big, big).before.some((l) => l.changed)).toBe(false);
  });

  it("提到高風險欄位的行：只認帶引號的鍵", () => {
    expect(mentionsField('  "hooks": {', ["hooks"])).toBe(true);
    expect(mentionsField("  hooks: {", ["hooks"])).toBe(false);
    expect(mentionsField('  "env": {}', ["hooks", "permissions"])).toBe(false);
    expect(mentionsField('""', [""])).toBe(false);
  });
});

describe("讓 Agent 修改的狀態", () => {
  const v = (phase: string, extra: Partial<ClaudeEditView> = {}): ClaudeEditView => ({ phase, minutes: 30, until_ms: null, proposal: null, ...extra });
  it("狀態的文字與剩餘分鐘 (無條件進位)", () => {
    const now = 1_000_000;
    expect(editPhaseText(v("pending_on"), now)).toBe("等待 session 結束後開始 (30 分鐘)");
    expect(editPhaseText(v("on", { until_ms: now + 41 * 60_000 + 1 }), now)).toBe("修改中，剩餘 42 分");
    expect(editPhaseText(v("on", { until_ms: now + 60_000 }), now)).toBe("修改中，剩餘 1 分");
    expect(editPhaseText(v("on", { until_ms: now - 5_000 }), now)).toBe("修改中，剩餘 0 分");
    expect(editPhaseText(v("pending_off"), now)).toBe("等待 session 結束後收回");
    expect(editPhaseText(v("review"), now)).toBe("待檢視");
    expect(editPhaseText(v("weird"), now)).toBeNull();
    expect(editMinutesLeft(v("on"), now)).toBe(30);
  });
  it("可以結束：等待開始、修改中", () => {
    expect(canStopEdit(v("pending_on"))).toBe(true);
    expect(canStopEdit(v("on"))).toBe(true);
    expect(canStopEdit(v("pending_off"))).toBe(false);
    expect(canStopEdit(v("review"))).toBe(false);
    expect(canStopEdit(null)).toBe(false);
  });
});

describe("路由：Claude 的整頁編輯、Agent 的待辦", () => {
  it("解析與產生", () => {
    expect(parseRoute("#/settings/claude/memory")).toEqual({ page: "claudeFile", file: "memory" });
    expect(parseRoute("#/settings/claude/settings/")).toEqual({ page: "claudeFile", file: "settings" });
    expect(parseRoute("#/settings/claude")).toEqual({ page: "settings", section: "claude" });
    expect(parseRoute("#/settings/claude/statusline")).toEqual({ page: "claudeFile", file: "statusline" });
    expect(href({ page: "claudeFile", file: "statusline" })).toBe("#/settings/claude/statusline");
    for (const bad of ["#/settings/claude/Statusline", "#/settings/claude/statusline.sh", "#/settings/claude/hooks/statusline.sh", "#/settings/claude/hooks", "#/settings/claude/Memory", "#/settings/claude/x", "#/settings/claude/memory?x=1", "#/settings/claude/memory/x", "#/settings/claude/%6demory", "#/settings/general/memory"]) expect(parseRoute(bad), bad).toEqual({ page: "overview" });
    expect(href({ page: "claudeFile", file: "memory" })).toBe("#/settings/claude/memory");
    expect(navPage({ page: "claudeFile", file: "settings" })).toBe("settings");
    expect(parseRoute("#/agents?view=todos")).toEqual({ page: "agents", todos: true });
    expect(href({ page: "agents", todos: true })).toBe("#/agents?view=todos");
    expect(href({ page: "agents" })).toBe("#/agents");
    for (const bad of ["#/agents?view=Todos", "#/agents?view=todos&x=1", "#/agents/main?view=todos", "#/agents?view=todos%20"]) expect(parseRoute(bad), bad).toEqual({ page: "overview" });
  });
});

describe("需要 uran start 的設定", () => {
  it("每個鍵都在表單中；只回這次變更中的", () => {
    const rows = Object.values(FORMS).flatMap(rowsOf);
    for (const k of START_KEYS) expect(rows.some((r) => r.key === k), k).toBe(true);
    const pick = (keys: string[]) => rows.filter((r) => keys.includes(r.key));
    // commit 作者也是 agent 容器的 compose 變數 (core daemon 也以它建立容器)
    expect(startNeeded(pick(["agent.memory", "agent.cpus", "agent.git_user_name"]))).toEqual(["記憶體", "CPU", "名稱"]);
    expect(startNeeded(pick(["agent.telemetry", "auto.duration_minutes"]))).toEqual([]);
    // GitLab 的設定都由 core daemon 啟動時讀入
    expect(startNeeded(pick(["gitlab.enabled", "gitlab.comment_prefix", "gitlab.allow.comment"])).length).toBe(3);
    expect(startNeeded(pick(["gitlab.enabled"]))[0]).toMatch(/^GitLab /);
    expect(startNeeded(pick(["agent.apt_packages"]))).toEqual(["額外 Ubuntu 套件"]);
  });
});

describe("系統：套用的結果", () => {
  it("立即重建、等 session、都沒有、欄位缺漏或型別不對", () => {
    expect(appliedText({ applied: ["web"], waiting: ["default"] })).toBe("已重建 web；等 session 結束後重建 default");
    expect(appliedText({ applied: ["a", "b"], waiting: [] })).toBe("已重建 a、b");
    expect(appliedText({ waiting: ["x"] })).toBe("等 session 結束後重建 x");
    expect(appliedText({})).toBe("已送出套用");
    expect(appliedText(null)).toBe("已送出套用");
    expect(appliedText({ applied: "web" as unknown as string[], waiting: [1 as unknown as string] })).toBe("已送出套用");
    // 伺服器的文字經 clean (隱藏字元換掉)
    expect(appliedText({ applied: ["a‮b"] })).toBe("已重建 a�b");
  });
});

describe("所有 Agent 的待辦", () => {
  const t = (agent: string, todo_id: number, status: string) => ({ agent, todo_id, text: `t${todo_id}`, status, task_id: null, updated: "" });
  it("依 Agent 名稱分組，組內進行中在前", () => {
    const data = { todos: [t("reviewer", 9, "open"), t("main", 3, "open"), t("main", 4, "doing"), t("main", 1, "open")] };
    const g = todoGroups(data);
    expect(g.map((x) => x.agent)).toEqual(["main", "reviewer"]);
    expect(g[0]!.todos.map((x) => x.todo_id)).toEqual([4, 1, 3]);
    expect(todoGroups(null)).toEqual([]);
    expect(todoCounts(data.todos)).toEqual({ doing: 1, open: 3, other: 0 });
    expect(todoCounts([t("a", 1, "done")])).toEqual({ doing: 0, open: 0, other: 1 });
  });
});

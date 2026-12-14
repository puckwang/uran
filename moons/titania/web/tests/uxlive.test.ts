import { describe, expect, it } from "vitest";
import { groupByTask } from "../src/lib/approvals";
import { liveName, NAME_RULE } from "../src/lib/fields";
import { groupEvents, runningTool } from "../src/lib/chat";
import { kvPairs } from "../src/lib/labels";
import { APPROVAL_QUERY, approvalQuery, href, parseRoute } from "../src/lib/router";
import { buildChanges, checkCpus, checkMemory, FORMS } from "../src/lib/settings";
import { jsonError } from "../src/lib/tidy";
import { domainMatchText } from "../src/pages/Settings";
import { filterTodos, TODO_ALL } from "../src/pages/Agents";
import type { ChatEvent } from "../src/api/types";

describe("輸入中的檢查", () => {
  it("agent.memory：數字加小寫單位、至少 512m (同 core 的 size_bytes)", () => {
    for (const ok of ["512m", "524288k", "1g", "8g", "64g", "17179869183g"]) expect(checkMemory(ok), ok).toBeNull();
    // 17179869184g = 2^34 × 2^30 = 2^64：溢位
    for (const bad of ["", "8", "512", "0", "0g", "1m", "511m", "524287k", "8G", "8gg", "+8g", " 8g", "8 g", "1.5g", "17179869184g", "99999999999999999999g"]) {
      expect(checkMemory(bad), bad).not.toBeNull();
    }
  });

  it("agent.cpus：大於 0、最多 1024，只有數字與小數點", () => {
    for (const ok of ["1", "4", "0.5", "1.5", "1024", ".5", "2."]) expect(checkCpus(ok), ok).toBeNull();
    for (const bad of ["", "0", "0.0", "-1", "1e3", "1025", "1024.5", ".", "1.2.3", " 4", "4 ", "Infinity", "NaN", "0x10"]) expect(checkCpus(bad), bad).not.toBeNull();
  });

  it("設定表單：記憶體、CPU 的錯誤在 buildChanges 回報", () => {
    const rows = FORMS.agent.flatMap((g) => g.rows).filter((r) => r.key === "agent.memory" || r.key === "agent.cpus");
    expect(rows).toHaveLength(2);
    expect(buildChanges(rows, { "agent.memory": "8", "agent.cpus": "4" })).toEqual({ errors: { "agent.memory": "數字加單位 (k、m、g)，至少 512m，例如 8g" } });
    expect(buildChanges(rows, { "agent.memory": "8g", "agent.cpus": "4" })).toEqual({ changes: [{ key: "agent.memory", value: "8g" }, { key: "agent.cpus", value: "4" }] });
    // 清空 = 恢復預設值，不檢查格式
    expect(buildChanges(rows, { "agent.memory": "", "agent.cpus": "" })).toEqual({ changes: [{ key: "agent.memory", value: null }, { key: "agent.cpus", value: null }] });
  });

  it("名稱：空白時不提示，其他同 checkName", () => {
    expect(liveName("")).toBeNull();
    expect(liveName("web-2")).toBeNull();
    for (const bad of ["Web", "2web", "a_b", "a".repeat(33), "-a"]) expect(liveName(bad), bad).toBe(NAME_RULE);
    expect(liveName("a".repeat(32))).toBeNull();
  });

  it("JSON：空白不算錯，錯誤回行號", () => {
    expect(jsonError("")).toBeNull();
    expect(jsonError("  \n")).toBeNull();
    expect(jsonError('{"a": 1}')).toBeNull();
    // 第 3 行的 } 前多了逗號 (position 11 在第 3 行)
    expect(jsonError('{\n "a": 1,\n}')).toBe("JSON 格式錯誤 (第 3 行)");
    expect(jsonError("{")).toMatch(/^JSON 格式錯誤/);
  });

  it("網域的符合範例", () => {
    expect(domainMatchText("example.com", true)).toBe("符合 example.com 本身與所有子網域 (例如 api.example.com、a.b.example.com)");
    expect(domainMatchText(" gitlab.local ", false)).toBe("只符合 gitlab.local，不含子網域 (api.gitlab.local 不符合)");
    expect(domainMatchText("", false)).toBe("只符合 example.com，不含子網域 (api.example.com 不符合)");
  });
});

describe("清單", () => {
  it("稽核內容 key=value：依序、值含空白接到前一個欄位；不是這個格式時為 null", () => {
    expect(kvPairs("via=cli seq=1")).toEqual([["via", "cli"], ["seq", "1"]]);
    expect(kvPairs("via=web note=a b c user=uran")).toEqual([["via", "web"], ["note", "a b c"], ["user", "uran"]]);
    expect(kvPairs("via=web via=cli")).toEqual([["via", "web"], ["via", "cli"]]);
    expect(kvPairs("a.b=1 x-y=")).toEqual([["a.b", "1"], ["x-y", ""]]);
    for (const raw of ["", "hello", "hello via=web", "=x", "Via=web", "1a=x"]) expect(kvPairs(raw), raw).toBeNull();
  });

  it("核准依任務分組：第一次出現的順序，沒有任務的各自一組", () => {
    const a = (id: number, task_id: number) => ({ id, task_id });
    const g = groupByTask([a(1, 12), a(2, 0), a(3, 15), a(4, 12), a(5, 0)]);
    expect(g.map((x) => [x.task, x.items.map((i) => i.id)])).toEqual([
      [12, [1, 4]],
      [null, [2]],
      [15, [3]],
      [null, [5]],
    ]);
    expect(groupByTask([])).toEqual([]);
  });

  it("待辦的篩選：Agent、狀態、有沒有任務", () => {
    const t = (agent: string, todo_id: number, status: string, task_id: number | null) => ({ agent, todo_id, text: "", status, task_id, updated: "" });
    const data = { todos: [t("main", 1, "doing", 12), t("main", 2, "open", null), t("rev", 3, "open", 16)] };
    const ids = (f: Partial<typeof TODO_ALL>) => filterTodos(data, { ...TODO_ALL, ...f })!.todos.map((x) => x.todo_id);
    expect(ids({})).toEqual([1, 2, 3]);
    expect(ids({ agent: "main" })).toEqual([1, 2]);
    expect(ids({ status: "open" })).toEqual([2, 3]);
    expect(ids({ task: "with" })).toEqual([1, 3]);
    expect(ids({ task: "without" })).toEqual([2]);
    expect(ids({ agent: "rev", status: "doing" })).toEqual([]);
    expect(filterTodos(null, TODO_ALL)).toBeNull();
  });
});

describe("核准的篩選寫進網址", () => {
  it("來回一致：只寫與預設不同的鍵", () => {
    expect(href({ page: "approvals" })).toBe("#/approvals");
    expect(href({ page: "approvals", filter: APPROVAL_QUERY })).toBe("#/approvals");
    const f = { status: "done" as const, kind: "push ci", agent: "main", q: "修正 & 測試" };
    const h = href({ page: "approvals", filter: f });
    expect(h).toBe("#/approvals?status=done&kind=push%20ci&agent=main&q=%E4%BF%AE%E6%AD%A3%20%26%20%E6%B8%AC%E8%A9%A6");
    expect(parseRoute(h)).toEqual({ page: "approvals", filter: f });
  });

  it("不合格的查詢整個忽略 (重複鍵、未知鍵、壞的編碼、名稱不合格、過長)", () => {
    for (const bad of ["status=all", "status=done&status=pending", "x=1", "agent=Main", "agent=..%2Fx", "q=%E4", "q=", "kind=" + "a".repeat(65), "kind=%0A", "status=done&", "q=" + "a".repeat(101), "Status=done"]) {
      expect(approvalQuery(bad), bad).toEqual(APPROVAL_QUERY);
    }
    expect(parseRoute("#/approvals?x=1")).toEqual({ page: "approvals", filter: APPROVAL_QUERY });
    expect(parseRoute("#/approvals/x")).toEqual({ page: "overview" });
  });
});

describe("對話：執行中的 tool", () => {
  const ev = (e: Partial<ChatEvent> & { kind: string; seq: number }): ChatEvent => ({ turn: 1, ts_ms: 1000 * e.seq, ...e }) as ChatEvent;
  it("最後一項是還沒有結果的呼叫時回名稱與開始時間", () => {
    expect(runningTool(groupEvents([ev({ kind: "user", seq: 1, text: "hi" }), ev({ kind: "tool_use", seq: 2, tool: "Bash", input: "{}" })]))).toEqual({ tool: "Bash", startedMs: 2000 });
    expect(runningTool(groupEvents([ev({ kind: "tool_use", seq: 2, tool: "Bash", input: "{}" }), ev({ kind: "tool_result", seq: 3, text: "ok" })]))).toBeNull();
    expect(runningTool(groupEvents([ev({ kind: "tool_use", seq: 2, tool: "Bash", input: "{}" }), ev({ kind: "text", seq: 3, text: "x" })]))).toBeNull();
    expect(runningTool([])).toBeNull();
  });
});

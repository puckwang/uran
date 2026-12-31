import { describe, expect, it } from "vitest";
import type { TraceView, UsageSession, UsageStatsView } from "../src/api/types";
import { addTokens, cacheHit, diagnose, filterSessions, joinUsage, modelTotals, sessionKey, shortTokens, skillTotals, sortSessions, totalTokens, usageTotals, ZERO } from "../src/lib/usageStats";

const tok = (input: number, output: number, cache_read: number, cache_creation: number, cache_creation_1h = 0) => ({ input, output, cache_read, cache_creation, cache_creation_1h });

describe("用量分析的計算", () => {
  it("總數不重複算 1 小時的 cache write；Cache hit = read ÷ (input + read + write)", () => {
    // session 2926dd8c：input 458、output 301k、read 39.85M、write 1.35M
    const t = tok(458, 301_000, 39_850_000, 1_350_000, 330_000);
    expect(totalTokens(t)).toBe(41_501_458);
    expect(cacheHit(t)).toBeCloseTo(39_850_000 / 41_200_458, 12);
    expect(cacheHit(ZERO)).toBeNull();
    expect(addTokens(t, t).cache_creation_1h).toBe(660_000);
  });
  it("短格式", () => {
    expect([shortTokens(999), shortTokens(1_499), shortTokens(1_500_000), shortTokens(39_850_000)]).toEqual(["999", "1k", "1.50M", "39.9M"]);
  });
  const s = (session: string, agent: string, model: string, t: ReturnType<typeof tok>, cost: number, title: string | null = null): UsageSession => ({
    agent, session, title, model, first_ms: 0, last_ms: 0, tokens: t, cost_micro_usd: cost, turns: 1, tools: 0, tool_failures: 0,
  });
  const list = [s("aaaa1111", "fps", "claude-opus-5-5", tok(0, 10, 100, 0), 5, "分析 repo"), s("bbbb2222", "dev", "claude-sonnet-5-5", tok(0, 1, 10, 90), 9)];
  it("篩選與排序", () => {
    const all = { model: "", q: "", selected: new Set<string>() };
    expect(filterSessions(list, { ...all, model: "claude-sonnet-5-5" }).map((x) => x.session)).toEqual(["bbbb2222"]);
    expect(filterSessions(list, { ...all, q: "repo" }).map((x) => x.session)).toEqual(["aaaa1111"]);
    expect(filterSessions(list, { ...all, q: "BBBB" }).map((x) => x.session)).toEqual(["bbbb2222"]);
    expect(filterSessions(list, { ...all, selected: new Set([sessionKey(list[0]!)]) }).length).toBe(1);
    // 不同 Agent 的同一個 session id 分開選
    const twin = [...list, { ...list[0]!, agent: "dev" }];
    expect(filterSessions(twin, { ...all, selected: new Set([sessionKey(list[0]!)]) }).map((x) => x.agent)).toEqual(["fps"]);
    expect(sortSessions(list, "tokens").map((x) => x.session)).toEqual(["aaaa1111", "bbbb2222"]);
    expect(sortSessions(list, "cost").map((x) => x.session)).toEqual(["bbbb2222", "aaaa1111"]);
    // Cache hit 低的在前：b 為 10%，a 為 100%
    expect(sortSessions(list, "hit").map((x) => x.session)).toEqual(["bbbb2222", "aaaa1111"]);
  });
  it("依模型彙總篩選後的 session：同模型相加、依金額排序、沒有模型的歸在空字串", () => {
    const more = [...list, s("cccc3333", "dev", "claude-sonnet-5-5", tok(1, 2, 3, 4), 2), { ...s("dddd4444", "dev", "", tok(0, 0, 0, 7), 0), model: null }];
    expect(modelTotals(more)).toEqual([
      { model: "claude-sonnet-5-5", tokens: tok(1, 3, 13, 94), cost_micro_usd: 11 },
      { model: "claude-opus-5-5", tokens: tok(0, 10, 100, 0), cost_micro_usd: 5 },
      { model: "", tokens: tok(0, 0, 0, 7), cost_micro_usd: 0 },
    ]);
    expect(modelTotals([])).toEqual([]);
  });
  it("合計：沒有篩選時含沒有列出的 session，篩選後只算列出的", () => {
    const view = { from_ms: 0, bucket_ms: 1, trend: [], sessions: list, session_count: 203, tools: [], skills: [], models: [
      { model: "claude-opus-5-5", tokens: tok(0, 20, 200, 0), cost_micro_usd: 50 },
      { model: "claude-sonnet-5-5", tokens: tok(1, 1, 10, 90), cost_micro_usd: 9 },
    ] };
    expect(usageTotals(view, list, false)).toEqual({ count: 203, tokens: tok(1, 21, 210, 90), cost: 59 });
    expect(usageTotals(view, list, true)).toEqual({ count: 2, tokens: tok(0, 11, 110, 90), cost: 14 });
  });
  it("依 skill 合計各 Agent：次數多的在前，同次數時最近用的在前；指定 Agent 時只算它的", () => {
    const k = (agent: string, skill: string, count: number, typed: number, failures: number, last_ms: number) => ({ agent, skill, count, typed, failures, last_ms });
    const rows = [k("ops", "pdf", 3, 1, 0, 50), k("dev", "pdf", 2, 0, 1, 90), k("dev", "a", 2, 2, 0, 10), k("ops", "b", 2, 0, 0, 20)];
    expect(skillTotals(rows)).toEqual([
      { skill: "pdf", count: 5, typed: 1, failures: 1, last_ms: 90, agents: ["dev", "ops"] },
      { skill: "b", count: 2, typed: 0, failures: 0, last_ms: 20, agents: ["ops"] },
      { skill: "a", count: 2, typed: 2, failures: 0, last_ms: 10, agents: ["dev"] },
    ]);
    expect(skillTotals([])).toEqual([]);
  });
  it("診斷", () => {
    const call = (ts: number, context: number, cw = 0, model = "claude-opus-5-5") => ({ ts_ms: ts, model, tokens: tok(0, 1, context - cw, cw), context, tools: [] });
    const trace = (calls: TraceView["calls"], extra: Partial<TraceView> = {}): TraceView => ({
      id: "x", calls, sampled: false, total: calls.reduce((t, c) => addTokens(t, c.tokens), ZERO), cost_micro_usd: 0,
      peak_context: Math.max(0, ...calls.map((c) => c.context)), compactions: [], large_results: [], tools: [], truncated: false, ...extra,
    });
    const main = trace([call(1, 35_000), call(2, 125_000), call(3, 330_000, 320_000)], { large_results: [{ ts_ms: 2, tool: "Read", chars: 38_000 }] });
    const subs = [trace([call(2, 10_000)]), trace([call(2, 10_000, 0, "claude-haiku-5-5")])];
    expect(diagnose(main, subs).map((f) => f.code)).toEqual(["context_jump", "no_compact", "subagent_opus", "large_result", "cache_rewrite"]);
    expect(diagnose(trace([call(1, 1000), call(2, 2000)]), [])).toEqual([]);
    expect(diagnose(null, [])).toEqual([]);
  });
});

describe("看全部主機的合計", () => {
  const t = (input: number, output = 0, cache_read = 0) => ({ input, output, cache_read, cache_creation: 0, cache_creation_1h: 0 });
  const session = (agent: string, tokens: number) => ({ agent, session: "s1", title: null, model: "opus", first_ms: 0, last_ms: 0, turns: 1, tools: 0, tool_failures: 0, tokens: t(tokens), cost_micro_usd: 1 }) as unknown as UsageSession;
  const view = (from_ms: number, trend: number[], x: Partial<UsageStatsView>): UsageStatsView => ({ from_ms, bucket_ms: 100, trend: trend.map((n) => t(n)), sessions: [], session_count: 0, models: [], tools: [], skills: [], talks: { threads: [], list: [] }, agents: [], tool_names: [], ...x });
  const here = view(1_000, [1, 2, 3], {
    sessions: [session("main", 5)],
    session_count: 3,
    models: [{ model: "opus", tokens: t(4, 2, 6), cost_micro_usd: 700 }],
    tools: [{ tool: "Bash", count: 4, failures: 1 }, { tool: "Read", count: 5, failures: 0 }],
    skills: [{ agent: "main", skill: "x", count: 2, typed: 1, failures: 0, last_ms: 5 }],
    agents: ["main", "web"],
    tool_names: ["Bash", "Read"],
  });
  // 這一台早一格收到 (連不上之前的)：對齊時間後相加，不是照位置
  const vm = view(900, [10, 20, 30], {
    sessions: [session("main", 7)],
    session_count: 2,
    models: [{ model: "sonnet", tokens: t(1), cost_micro_usd: 900 }, { model: "opus", tokens: t(1, 1, 1), cost_micro_usd: 300 }],
    tools: [{ tool: "Bash", count: 6, failures: 2 }],
    skills: [{ agent: "main", skill: "x", count: 3, typed: 0, failures: 1, last_ms: 9 }],
    agents: ["dev", "main"],
  });
  const all = joinUsage([{ host: null, data: here }, { host: "vm", data: vm }]);

  it("逐格、逐模型、逐 tool 相加，並列出各台的", () => {
    expect(all.from_ms).toBe(1_000);
    expect(all.trend.map((x) => x.input)).toEqual([21, 32, 3]);
    expect(all.session_count).toBe(5);
    expect(all.models).toEqual([
      { model: "opus", tokens: t(5, 3, 7), cost_micro_usd: 1_000 },
      { model: "sonnet", tokens: t(1), cost_micro_usd: 900 },
    ]);
    expect(all.tools).toEqual([{ tool: "Bash", count: 10, failures: 3 }, { tool: "Read", count: 5, failures: 0 }]);
    expect(all.agents).toEqual(["dev", "main", "web"]);
    expect(all.tool_names).toEqual(["Bash", "Read"]);
    expect(all.by_host).toEqual([
      { host: null, count: 3, tokens: t(4, 2, 6), cost: 700 },
      { host: "vm", count: 2, tokens: t(2, 1, 1), cost: 1_200 },
    ]);
    // 合計與各台的相加相同
    expect(usageTotals(all, [], false)).toEqual({ count: 5, tokens: t(6, 3, 7), cost: 1_900 });
    expect(skillTotals(all.skills)).toEqual([{ skill: "x", count: 5, typed: 1, failures: 1, last_ms: 9, agents: ["main"] }]);
  });

  it("兩台同名 Agent 的同一個 session id 是兩列；只有一台時原樣", () => {
    expect(all.sessions.map(sessionKey)).toEqual(["/main/s1", "vm/main/s1"]);
    expect(filterSessions(all.sessions, { model: "", q: "", selected: new Set(["vm/main/s1"]) })).toHaveLength(1);
    expect(joinUsage([{ host: null, data: here }])).toBe(here);
  });
});

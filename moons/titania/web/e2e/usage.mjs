// 用量分析的假資料 (GET /api/usage、/api/usage/session；結構同 moons/titania/proto)

export const SID = "2926dd8c-1234-4abc-9def-0123456789ab";
const SID2 = "7b1e04aa-0000-4000-8000-000000000000";
const MIN = 60_000;
/** 期間 → [格數, 每格毫秒] */
const RANGES = { "1h": [60, MIN], "5h": [60, 5 * MIN], "24h": [96, 15 * MIN], "7d": [84, 120 * MIN], "30d": [30, 1440 * MIN] };
const tok = (input, output, cache_read, cache_creation, cache_creation_1h = 0) => ({ input, output, cache_read, cache_creation, cache_creation_1h });

/** null：不認得的期間 (400)。fps 的 session 在 1 小時前結束，1h 只有 dev 的 */
export function usageView(range, agent) {
  if (agent === null) return null;
  const v = allUsage(range);
  if (v === null) return null;
  const agents = [...new Set(v.sessions.map((s) => s.agent))].sort();
  if (agent === "") return { ...v, agents };
  const sessions = v.sessions.filter((s) => s.agent === agent);
  const models = v.models.filter((m) => sessions.some((s) => s.model === m.model));
  return { ...v, agents, sessions, models, session_count: sessions.length, trend: sessions.length === 0 ? v.trend.map(() => tok(0, 0, 0, 0)) : v.trend, tools: agent === "dev" ? [{ tool: "Bash", count: 22, failures: 0 }] : v.tools.slice(0, 2), skills: v.skills.filter((s) => s.agent === agent) };
}

function allUsage(range) {
  if (!Object.hasOwn(RANGES, range ?? "")) return null;
  const [n, bucket_ms] = RANGES[range];
  const now = Date.now();
  const fps = tok(458, 301_000, 39_850_000, 1_350_000, 330_000);
  const dev = tok(40, 21_000, 620_000, 90_000);
  const old = range === "1h";
  // 30d 有沒列出的 session (超過上限)：只算在總數、模型與趨勢
  const rest = range === "30d" ? { count: 201, output: 1_000_000, cost: 20_000_000 } : { count: 0, output: 0, cost: 0 };
  return {
    session_count: (old ? 1 : 2) + rest.count,
    from_ms: now - n * bucket_ms,
    bucket_ms,
    trend: Array.from({ length: n }, (_, i) => (i > n / 2 && i < n - 5 ? tok(5, 4000 + i * 50, 600_000 + i * 9000, 20_000 + (i % 7) * 15_000, 5000) : tok(0, 0, 0, 0))),
    sessions: [
      ...(old ? [] : [{ agent: "fps", session: SID, title: "分析 repo", model: "claude-opus-5-5", first_ms: now - 180 * MIN, last_ms: now - 61 * MIN, tokens: fps, cost_micro_usd: 21_731_832, turns: 14, tools: 180, tool_failures: 3 }]),
      // 7d：dev 回報與 fps 相同的 session id (hook 的內容可以是任意值)
      { agent: "dev", session: range === "7d" ? SID : SID2, title: "修 CI 失敗", model: "claude-sonnet-5-5", first_ms: now - 50 * MIN, last_ms: now - 30 * MIN, tokens: dev, cost_micro_usd: 707_000, turns: 4, tools: 22, tool_failures: 0 },
    ],
    models: [
      ...(old ? [] : [{ model: "claude-opus-5-5", tokens: { ...fps, output: fps.output + rest.output }, cost_micro_usd: 21_731_832 + rest.cost }]),
      { model: "claude-sonnet-5-5", tokens: dev, cost_micro_usd: 707_000 },
    ],
    tools: [
      { tool: "Read", count: 120, failures: 1 },
      { tool: "Bash", count: 60, failures: 2 },
      { tool: "Agent", count: 4, failures: 0 },
    ],
    skills: [
      ...(old ? [] : [{ agent: "fps", skill: "code-review", count: 9, typed: 2, failures: 1, last_ms: now - 70 * MIN }]),
      { agent: "dev", skill: "code-review", count: 3, typed: 3, failures: 0, last_ms: now - 40 * MIN },
      { agent: "dev", skill: "docs:write", count: 1, typed: 0, failures: 0, last_ms: now - 35 * MIN },
    ],
  };
}

function trace(id, n, cost_micro_usd) {
  const start = Date.now() - 180 * MIN;
  const calls = Array.from({ length: n }, (_, i) => {
    const context = Math.min(330_000, 35_000 + i * 2500 + (i >= 40 ? 90_000 : 0));
    const cw = i === 40 ? 67_000 : 3000;
    return { ts_ms: start + i * MIN, model: "claude-opus-5-5", tokens: tok(1, 2000, context - cw, cw), context, tools: ["Read"] };
  });
  return {
    id,
    calls,
    sampled: false,
    total: tok(300, 124_000, 16_750_000, 330_000, 330_000),
    cost_micro_usd,
    peak_context: Math.max(...calls.map((c) => c.context)),
    compactions: [],
    large_results: [{ ts_ms: start + 40 * MIN, tool: "Read", chars: 38_000 }],
    tools: [
      { tool: "Read", count: 120, chars: 1_920_000, max_chars: 41_000 },
      { tool: "Bash", count: 60, chars: 610_000, max_chars: 28_000 },
    ],
    truncated: false,
  };
}

/** 只有 fps 的 session 有紀錄檔 */
export function usageSession(agent, session) {
  if (agent !== "fps" || session !== SID) return { found: false, main: null, subagents: [] };
  return usageRecord(SID);
}

export const usageRecord = (id) => ({ found: true, main: trace(id, 90, 8_471_200), subagents: [1, 2, 3, 4].map((k) => trace(`agent-a${k}`, 30, 3_315_000)) });

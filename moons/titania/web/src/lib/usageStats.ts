// 用量分析頁的計算 (純函式，方便測試)

import type { TokenCounts, TraceView, UsageSession, UsageStatsView } from "../api/types";

export const ZERO: TokenCounts = { input: 0, output: 0, cache_read: 0, cache_creation: 0, cache_creation_1h: 0 };

/** 四類 token 的總數 (1 小時的 cache write 含在 cache_creation 內，不重複算) */
export function totalTokens(t: TokenCounts): number {
  return t.input + t.output + t.cache_read + t.cache_creation;
}

export function addTokens(a: TokenCounts, b: TokenCounts): TokenCounts {
  return {
    input: a.input + b.input,
    output: a.output + b.output,
    cache_read: a.cache_read + b.cache_read,
    cache_creation: a.cache_creation + b.cache_creation,
    cache_creation_1h: a.cache_creation_1h + b.cache_creation_1h,
  };
}

/** Cache hit = cache read ÷ (input + cache read + cache write)；沒有輸入時為 null */
export function cacheHit(t: TokenCounts): number | null {
  const all = t.input + t.cache_read + t.cache_creation;
  return all > 0 ? t.cache_read / all : null;
}

/** 1.2k、3.4M 這類短格式 */
export function shortTokens(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(n >= 10_000_000 ? 1 : 2)}M`;
  if (n >= 1_000) return `${Math.round(n / 1_000)}k`;
  return String(n);
}

export function percent(r: number | null): string {
  return r === null ? "—" : `${(r * 100).toFixed(1)}%`;
}

/** Session 表的排序 */
export type SessionSort = "tokens" | "cost" | "hit";

export function sortSessions(list: readonly UsageSession[], by: SessionSort): UsageSession[] {
  const key = (s: UsageSession) => (by === "cost" ? s.cost_micro_usd : by === "hit" ? -(cacheHit(s.tokens) ?? 1) : totalTokens(s.tokens));
  return [...list].sort((a, b) => key(b) - key(a));
}

/** 一列 session 的鍵 (不同 Agent 可以回報同一個 session id) */
export const sessionKey = (s: Pick<UsageSession, "agent" | "session">): string => `${s.agent}/${s.session}`;

/** 篩選：Agent、model、關鍵字 (session id 或標題)；selected (sessionKey) 不為空時只留選取的 */
export function filterSessions(list: readonly UsageSession[], f: { agent: string; model: string; q: string; selected: ReadonlySet<string> }): UsageSession[] {
  const q = f.q.trim().toLowerCase();
  return list.filter(
    (s) =>
      (f.agent === "" || s.agent === f.agent) &&
      (f.model === "" || s.model === f.model) &&
      (q === "" || s.session.includes(q) || (s.title ?? "").toLowerCase().includes(q)) &&
      (f.selected.size === 0 || f.selected.has(sessionKey(s))),
  );
}

/** 依模型彙總篩選後的 session (依金額由高到低)；session 只記最後用的模型，用過多個模型的整段算在它 */
export function modelTotals(list: readonly UsageSession[]): UsageStatsView["models"] {
  const by = new Map<string, UsageStatsView["models"][number]>();
  for (const s of list) {
    const model = s.model ?? "";
    const m = by.get(model) ?? { model, tokens: ZERO, cost_micro_usd: 0 };
    by.set(model, { model, tokens: addTokens(m.tokens, s.tokens), cost_micro_usd: m.cost_micro_usd + s.cost_micro_usd });
  }
  return [...by.values()].sort((a, b) => b.cost_micro_usd - a.cost_micro_usd || totalTokens(b.tokens) - totalTokens(a.tokens));
}

/** 一個 skill 的合計與用過它的 Agent */
export interface SkillTotal {
  skill: string;
  count: number;
  typed: number;
  failures: number;
  last_ms: number;
  agents: string[];
}

/** 依 skill 彙總 (次數多的在前，同次數時最近用的在前)；agent 不為空時只算它的 */
export function skillTotals(list: UsageStatsView["skills"], agent: string): SkillTotal[] {
  const by = new Map<string, SkillTotal>();
  for (const s of list) {
    if (agent !== "" && s.agent !== agent) continue;
    const t = by.get(s.skill) ?? { skill: s.skill, count: 0, typed: 0, failures: 0, last_ms: 0, agents: [] };
    by.set(s.skill, {
      skill: s.skill,
      count: t.count + s.count,
      typed: t.typed + s.typed,
      failures: t.failures + s.failures,
      last_ms: Math.max(t.last_ms, s.last_ms),
      agents: [...t.agents, s.agent].sort(),
    });
  }
  return [...by.values()].sort((a, b) => b.count - a.count || b.last_ms - a.last_ms);
}

/** 合計：沒有篩選時由各模型加總 (含超過列出上限的 session，與趨勢一致)，篩選後由列出的 session 加總 */
export function usageTotals(view: UsageStatsView, sessions: readonly UsageSession[], filtered: boolean): { count: number; tokens: TokenCounts; cost: number } {
  const from: readonly { tokens: TokenCounts; cost_micro_usd: number }[] = filtered ? sessions : view.models;
  return {
    count: filtered ? sessions.length : view.session_count,
    tokens: from.reduce((t, x) => addTokens(t, x.tokens), ZERO),
    cost: from.reduce((n, x) => n + x.cost_micro_usd, 0),
  };
}

/** 一個診斷：代碼、說明、建議 */
export interface Finding {
  code: string;
  text: string;
  hint: string;
}

/** 時間軸的診斷 (門檻為估計值)：context 單步暴增、超過 200k 未壓縮、subagent 用 Opus、大的 tool 結果、cache 重寫 */
export function diagnose(main: TraceView | null, subagents: readonly TraceView[]): Finding[] {
  const out: Finding[] = [];
  if (main === null) return out;
  const calls = main.calls;
  for (let i = 1; i < calls.length; i++) {
    const jump = (calls[i]?.context ?? 0) - (calls[i - 1]?.context ?? 0);
    if (jump >= 50_000) {
      out.push({ code: "context_jump", text: `context 一步增加 ${shortTokens(jump)}`, hint: "大的 tool 結果改分段讀 (offset/limit)，筆記拆小檔" });
      break;
    }
  }
  if (main.peak_context > 200_000) {
    out.push({ code: "no_compact", text: `最大 context ${shortTokens(main.peak_context)}`, hint: "Agent 設定的「壓縮的 context 容量」設 150k，或換任務時開新 session" });
  }
  const opus = subagents.filter((s) => s.calls.some((c) => c.model.includes("opus")));
  if (opus.length > 0) {
    const sub = opus.reduce((n, s) => n + totalTokens(s.total), 0);
    const all = sub + totalTokens(main.total);
    out.push({ code: "subagent_opus", text: `${opus.length} 個 subagent 用 Opus (${percent(all > 0 ? sub / all : null)} token)`, hint: "Agent 設定的「Subagent 模型」選 sonnet 或 haiku" });
  }
  if (main.large_results.length > 0) {
    const max = Math.max(...main.large_results.map((r) => r.chars));
    out.push({ code: "large_result", text: `${main.large_results.length} 個 tool 結果超過 1 萬字元 (最大 ${shortTokens(max)} 字元)`, hint: "先 grep 或用符號查詢，再讀需要的片段" });
  }
  const rewrite = calls.find((c) => c.context > 50_000 && c.tokens.cache_creation >= 0.9 * c.context);
  if (rewrite) {
    out.push({ code: "cache_rewrite", text: `有一次 cache 幾乎全部重寫 (${shortTokens(rewrite.tokens.cache_creation)})`, hint: "閒置超過 cache TTL 後回來；長的閒置後換任務開新 session" });
  }
  return out;
}

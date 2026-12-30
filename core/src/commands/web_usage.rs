//! 用量分析頁的 op：`usage.get` (hook 的用量彙總)、`usage.session` (agent 的 session 紀錄，只取 metadata)。

use uran_web_proto::usage::{
    TalkThread, TalkView, TokenCounts, TraceCall, TraceResult, TraceTool, TraceView, UsageArgs, UsageModel,
    UsageSession, UsageSessionArgs, UsageSessionView, UsageSkill, UsageTool, UsageView,
};

use super::Context;
use super::web::{Masker, OpResult, internal, to_value};
use crate::pricing::Tokens;
use crate::tasks::{Store, micro_usd};
use crate::{time, transcript};

const NAME_CHARS: usize = 100;
/// 時間軸最多幾個點 (超過時平均取樣)
pub const MAX_POINTS: usize = 5000;
/// `usage.session` 回覆的 JSON 上限 (控制通道一行 1 MiB，留空間給外框)：超過時減少點數，最後只留 subagent 的總計
const MAX_REPLY: usize = 768 * 1024;
/// 只留總計時列出的 subagent 數
const MAX_SUMMARY_SUBAGENTS: usize = 50;
const MAX_LARGE: usize = 200;
const MAX_TRACE_TOOLS: usize = 50;
const MAX_CALL_TOOLS: usize = 20;

fn counts(t: &Tokens) -> TokenCounts {
    TokenCounts {
        input: t.input,
        output: t.output,
        cache_read: t.cache_read,
        cache_creation: t.cache_creation,
        cache_creation_1h: t.cache_creation_1h,
    }
}

pub(super) fn usage_get(ctx: &Context, store: &Store, mask: &Masker, a: &UsageArgs) -> OpResult {
    let (span, bucket) = a.range.span_ms();
    let now = time::now_ms();
    // 範圍的結尾對齊到下一格，最後一格包含現在
    let end = (now / bucket + 1) * bucket;
    let from = end - span;
    let agent = Some(a.agent.as_str()).filter(|a| !a.is_empty());
    let tool = Some(a.tool.as_str()).filter(|t| !t.is_empty());
    let st = store.usage_stats(from, span, bucket, agent, tool).map_err(internal)?;
    let tool_names = store.usage_tools(from, span, agent).map_err(internal)?;
    let agents = store.usage_agents(from, span).map_err(internal)?;
    let name = |s: &str| mask.text(s, NAME_CHARS);
    // 讀不到稽核時其他用量照樣顯示
    if let Err(e) = store.talks_read(&ctx.home.root.join(crate::audit::HOST_DIR)) {
        dlog!("relationship map: {}", crate::sanitize::terminal_safe(&e.0));
    }
    let talks = store.talks(from, from + span, agent).map_err(internal)?;
    to_value(UsageView {
        talks: TalkView {
            asker: super::web::asker(ctx),
            threads: talks
                .threads
                .into_iter()
                .map(|t| TalkThread {
                    title: t.title.as_deref().map(name),
                    ..t
                })
                .collect(),
            list: talks.list,
        },
        from_ms: from.max(0) as u64,
        bucket_ms: bucket as u64,
        trend: st.trend.iter().map(counts).collect(),
        sessions: st
            .sessions
            .iter()
            .map(|s| UsageSession {
                agent: name(&s.agent),
                session: name(&s.session),
                title: s.title.as_deref().map(name),
                model: s.model.as_deref().map(name),
                first_ms: s.first_ms.max(0) as u64,
                last_ms: s.last_ms.max(0) as u64,
                tokens: counts(&s.tokens),
                cost_micro_usd: micro_usd(s.cost_usd),
                turns: s.turns.min(u32::MAX as u64) as u32,
                tools: s.tools.min(u32::MAX as u64) as u32,
                tool_failures: s.tool_failures.min(u32::MAX as u64) as u32,
            })
            .collect(),
        agents: agents.iter().map(|a| name(a)).collect(),
        tool_names: tool_names.iter().map(|t| name(t)).collect(),
        session_count: st.session_count.min(u32::MAX as usize) as u32,
        models: st
            .models
            .iter()
            .map(|(m, t, c)| UsageModel {
                model: name(m),
                tokens: counts(t),
                cost_micro_usd: micro_usd(*c),
            })
            .collect(),
        tools: st
            .tools
            .iter()
            .map(|(t, c, f)| UsageTool {
                tool: name(t),
                count: (*c).min(u32::MAX as u64) as u32,
                failures: (*f).min(u32::MAX as u64) as u32,
            })
            .collect(),
        skills: st
            .skills
            .iter()
            .map(|s| UsageSkill {
                agent: name(&s.agent),
                skill: name(&s.skill),
                count: s.count.min(u32::MAX as u64) as u32,
                typed: s.typed.min(u32::MAX as u64) as u32,
                failures: s.failures.min(u32::MAX as u64) as u32,
                last_ms: s.last_ms.max(0) as u64,
            })
            .collect(),
    })
}

/// 平均取樣到最多 `max` 個 (保留第一個與最後一個)
pub fn sample<T: Clone>(list: &[T], max: usize) -> (Vec<T>, bool) {
    if list.len() <= max || max < 2 {
        return (
            list.iter().take(max.max(list.len().min(max))).cloned().collect(),
            list.len() > max,
        );
    }
    let step = (list.len() - 1) as f64 / (max - 1) as f64;
    (
        (0..max)
            .map(|i| list[(i as f64 * step).round() as usize].clone())
            .collect(),
        true,
    )
}

/// `points`：時間軸最多幾個點；`detail` 為 false 時不列時間軸、大的結果與 tool (只留總計)
pub fn trace_view(t: &transcript::Trace, mask: &Masker, points: usize, detail: bool) -> TraceView {
    let name = |s: &str| mask.text(s, NAME_CHARS);
    let mut total = Tokens::default();
    let mut cost = 0.0;
    for c in &t.calls {
        let x = Tokens {
            input: c.input,
            output: c.output,
            cache_read: c.cache_read,
            cache_creation: c.cache_creation,
            cache_creation_1h: c.cache_creation_1h,
        };
        cost += crate::pricing::cost(&c.model, &x).unwrap_or(0.0);
        total.input += x.input;
        total.output += x.output;
        total.cache_read += x.cache_read;
        total.cache_creation += x.cache_creation;
        total.cache_creation_1h += x.cache_creation_1h;
    }
    let (calls, sampled) = if detail {
        sample(&t.calls, points.max(1))
    } else {
        (Vec::new(), !t.calls.is_empty())
    };
    let mut tools: std::collections::BTreeMap<&str, (u32, u64, u64)> = std::collections::BTreeMap::new();
    for r in &t.results {
        let e = tools.entry(r.tool.as_str()).or_default();
        e.0 = e.0.saturating_add(1);
        e.1 += r.chars;
        e.2 = e.2.max(r.chars);
    }
    let mut tools: Vec<TraceTool> = tools
        .into_iter()
        .map(|(tool, (count, chars, max_chars))| TraceTool {
            tool: name(tool),
            count,
            chars,
            max_chars,
        })
        .collect();
    tools.sort_by_key(|t| std::cmp::Reverse(t.chars));
    tools.truncate(if detail { MAX_TRACE_TOOLS } else { 0 });
    TraceView {
        id: name(&t.id),
        calls: calls
            .iter()
            .map(|c| TraceCall {
                ts_ms: c.ts_ms.max(0) as u64,
                model: name(&c.model),
                tokens: TokenCounts {
                    input: c.input,
                    output: c.output,
                    cache_read: c.cache_read,
                    cache_creation: c.cache_creation,
                    cache_creation_1h: c.cache_creation_1h,
                },
                context: c.context,
                tools: c.tools.iter().take(MAX_CALL_TOOLS).map(|s| name(s)).collect(),
            })
            .collect(),
        sampled,
        total: counts(&total),
        cost_micro_usd: micro_usd(cost),
        peak_context: t.calls.iter().map(|c| c.context).max().unwrap_or(0),
        compactions: t.compactions.iter().map(|&c| c.max(0) as u64).collect(),
        large_results: t
            .results
            .iter()
            .filter(|r| detail && r.chars > transcript::LARGE_RESULT)
            .take(MAX_LARGE)
            .map(|r| TraceResult {
                ts_ms: r.ts_ms.max(0) as u64,
                tool: name(&r.tool),
                chars: r.chars,
            })
            .collect(),
        tools,
        truncated: t.truncated,
    }
}

/// `usage.session`：只讀已知 Agent 的 session (usage 表有紀錄的)，再到 agent 的 Claude 狀態目錄找紀錄檔
pub(super) fn usage_session(ctx: &Context, store: &Store, mask: &Masker, a: &UsageSessionArgs) -> OpResult {
    let agent = a.agent.as_str();
    let session = a.session.as_str();
    let empty = || {
        to_value(UsageSessionView {
            found: false,
            main: None,
            subagents: Vec::new(),
        })
    };
    if !store.usage_has_session(agent, session).map_err(internal)? {
        return empty();
    }
    let state = super::agent::agent_claude_path(&ctx.home);
    let Some(path) = transcript::find_session(&state, session).map_err(internal)? else {
        return empty();
    };
    let t = transcript::read_session(&path).map_err(internal)?;
    to_value(session_view(&t, mask))
}

/// 主 session 與 subagent 的檢視，JSON 不超過 [`MAX_REPLY`]：先依超出的比例減少點數 (subagent 共用與主 session 相同的點數)，
/// 到 50 點仍太大時 subagent 只留總計 (最多 [`MAX_SUMMARY_SUBAGENTS`] 個)，主 session 也只留總計為最後手段
pub fn session_view(t: &transcript::Trace, mask: &Masker) -> UsageSessionView {
    let size = |v: &UsageSessionView| serde_json::to_vec(v).map_or(usize::MAX, |b| b.len());
    let n = t.subagents.len().max(1);
    let mut points = MAX_POINTS;
    loop {
        let v = UsageSessionView {
            found: true,
            main: Some(trace_view(t, mask, points, true)),
            subagents: t
                .subagents
                .iter()
                .map(|s| trace_view(s, mask, points / n, true))
                .collect(),
        };
        let len = size(&v);
        if len <= MAX_REPLY {
            return v;
        }
        if points <= 50 {
            break;
        }
        // 依超出的比例減少 (至少減半)
        points = (points as u128 * MAX_REPLY as u128 * 9 / 10 / len as u128).min(points as u128 / 2) as usize;
        points = points.max(50);
    }
    let summary: Vec<TraceView> = t
        .subagents
        .iter()
        .take(MAX_SUMMARY_SUBAGENTS)
        .map(|s| trace_view(s, mask, 0, false))
        .collect();
    let v = UsageSessionView {
        found: true,
        main: Some(trace_view(t, mask, 50, true)),
        subagents: summary.clone(),
    };
    if size(&v) <= MAX_REPLY {
        return v;
    }
    UsageSessionView {
        found: true,
        main: Some(trace_view(t, mask, 0, false)),
        subagents: summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 很長的 session 與很多 subagent (名稱都用到上限)：回覆一律在 MAX_REPLY 內，仍保留總計
    #[test]
    fn session_view_fits_in_one_reply() {
        let long = "m".repeat(128);
        let call = |i: usize| transcript::Call {
            ts_ms: i as i64,
            model: long.clone(),
            output: 1,
            context: 100,
            tools: (0..30).map(|k| format!("{long}{k}")).collect(),
            ..transcript::Call::default()
        };
        let trace = |id: &str, n: usize| transcript::Trace {
            id: id.into(),
            calls: (0..n).map(call).collect(),
            results: (0..n)
                .map(|i| transcript::ToolResult {
                    ts_ms: i as i64,
                    tool: format!("{long}{i}"),
                    chars: 20_000,
                })
                .collect(),
            ..transcript::Trace::default()
        };
        let mask = Masker::new(&[]);
        for (main, subs, each) in [(20_000, 0, 0), (5_000, 4, 5_000), (20_000, 200, 2_000)] {
            let mut t = trace("main", main);
            t.subagents = (0..subs).map(|k| trace(&format!("agent-a{k}"), each)).collect();
            let v = session_view(&t, &mask);
            let len = serde_json::to_vec(&v).unwrap().len();
            assert!(len <= MAX_REPLY, "{main} {subs}: {len}");
            assert_eq!(v.main.as_ref().unwrap().total.output, main as u64);
            assert_eq!(
                v.subagents.len(),
                subs.min(if subs > MAX_SUMMARY_SUBAGENTS {
                    MAX_SUMMARY_SUBAGENTS
                } else {
                    subs
                })
            );
        }
        // 小的 session 不取樣
        let t = trace("main", 100);
        let v = session_view(&t, &mask);
        assert_eq!(
            (v.main.as_ref().unwrap().calls.len(), v.main.unwrap().sampled),
            (100, false)
        );
    }

    #[test]
    fn sampling_keeps_the_ends() {
        let v: Vec<u32> = (0..10).collect();
        assert_eq!(sample(&v, 20), (v.clone(), false));
        assert_eq!(sample(&v, 4), (vec![0, 3, 6, 9], true));
        assert_eq!(sample(&v, 2), (vec![0, 9], true));
        assert_eq!(sample(&v, 1), (vec![0], true));
        assert_eq!(sample::<u32>(&[], 3), (vec![], false));
    }
}

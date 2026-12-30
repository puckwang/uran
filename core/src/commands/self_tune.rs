//! Agent 的用量回顧與自我調整 (MCP 的 `usage_report`、`tune_self`、`draft_issue`，docs/mcp-tools.md)。
//!
//! - `usage_report`：自己最近的 session 用量、一個 session 的診斷 (只有 metadata)、目前的設定與可調範圍
//! - `tune_self`：只能調自己、只有低風險的欄位與範圍 ([`TUNABLE`])，每 24 小時 [`TUNES_PER_DAY`] 次；
//!   請求要來自這個 Agent 的 Environment。寫稽核 (`via: mcp`) 與 `self_tunings`，下一個 session 生效
//! - `draft_issue`：起草 uran 的 GitHub Issue，只回預填的網址 (uran 不連 GitHub、不持有 token，由使用者送出)；
//!   含秘密、主機路徑、GitLab 主機與專案、私有 registry、自己加的網域、Agent 與 Environment 名稱時拒絕

use serde::Deserialize;
use serde_json::{Value, json};

use super::Context;
use crate::agents::{self, AgentEntry};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::Home;
use crate::tasks::Store;
use crate::{sanitize, time, transcript};

/// 每個 Agent 24 小時內可以調整的次數
pub const TUNES_PER_DAY: i64 = 10;
/// `draft_issue` 的對象 (uran 的維護者)
pub const ISSUE_REPO: &str = "puckwang/uran";
pub const MAX_REASON: usize = 500;
pub const MAX_ISSUE_TITLE: usize = 200;
pub const MAX_ISSUE_BODY: usize = 6000;
/// 預填網址的上限 (瀏覽器與 GitHub 可接受的長度)
const MAX_ISSUE_URL: usize = 8000;
const DAY_MS: i64 = 86_400_000;
/// 報告列出的 session 數
const REPORT_SESSIONS: usize = 10;

/// Agent 可以自己調整的設定與範圍 (低風險：只影響自己的用量與速度)。權限、網路、秘密、Environment、
/// 監督與指揮關係不在其中
pub const TUNABLE: [(&str, &str); 7] = [
    (
        "model",
        "model name or alias (e.g. opus, sonnet, haiku), or null for the default",
    ),
    (
        "subagent_model",
        "model name or alias for subagents, or null for the default",
    ),
    (
        "effort",
        "low, medium or high (thinking depth), or null for the default; xhigh and max are for the user to set",
    ),
    ("parallel", "1 to 8 task turns at once"),
    (
        "compact_tokens",
        "100000 to 400000 (context size used for auto-compact), or null for 400000",
    ),
    ("context_1m", "true, false (no 1M context), or null"),
    (
        "read_gate",
        "10000 to 100000 bytes (Read without limit is refused above it), or null for 40000",
    ),
];
/// `xhigh`、`max` 會大幅增加用量：只由使用者設定
const TUNABLE_EFFORTS: [&str; 3] = ["low", "medium", "high"];
const COMPACT_TOKENS: std::ops::RangeInclusive<u64> = 100_000..=400_000;
const READ_GATE: std::ops::RangeInclusive<u64> = 10_000..=100_000;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportArgs {
    #[serde(default)]
    pub range: Option<String>,
    #[serde(default)]
    pub session: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TuneArgs {
    pub setting: String,
    pub value: Value,
    pub reason: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IssueArgs {
    pub title: String,
    pub body: String,
}

fn range_ms(r: Option<&str>) -> Result<i64> {
    Ok(match r.unwrap_or("24h") {
        "5h" => 5 * 3_600_000,
        "24h" => DAY_MS,
        "7d" => 7 * DAY_MS,
        _ => return Err(Error::new("range must be 5h, 24h or 7d")),
    })
}

/// 設定目前的值 (JSON；省略為 null)
pub fn current(e: &AgentEntry, setting: &str) -> Value {
    match setting {
        "model" => json!(e.model),
        "subagent_model" => json!(e.subagent_model),
        "effort" => json!(e.effort),
        "parallel" => json!(e.parallel),
        "compact_tokens" => json!(e.compact_tokens),
        "context_1m" => json!(e.context_1m),
        "read_gate" => json!(e.read_gate),
        _ => Value::Null,
    }
}

/// 範圍內的整數 (JSON 的整數，不接受小數、字串與布林)
fn int_in(v: &Value, r: &std::ops::RangeInclusive<u64>) -> Option<u64> {
    v.as_u64().filter(|n| r.contains(n))
}

/// 把 `value` 套到 `setting`；不在 [`TUNABLE`] 或範圍外時拒絕 (不改任何欄位)
pub fn apply(e: &mut AgentEntry, setting: &str, v: &Value) -> Result<()> {
    let bad = || {
        let hint = TUNABLE.iter().find(|(k, _)| *k == setting).map_or("", |(_, h)| *h);
        Error::new(format!("invalid value for {setting}: {hint}"))
    };
    match setting {
        "model" | "subagent_model" => {
            let m = match v {
                Value::Null => None,
                Value::String(s) if agents::valid_model(s) => Some(s.clone()),
                _ => return Err(bad()),
            };
            if setting == "model" {
                e.model = m;
            } else {
                e.subagent_model = m;
            }
        }
        "effort" => {
            e.effort = match v {
                Value::Null => None,
                Value::String(s) if TUNABLE_EFFORTS.contains(&s.as_str()) => Some(s.clone()),
                _ => return Err(bad()),
            };
        }
        "parallel" => {
            let n = int_in(v, &(1..=u64::from(agents::MAX_PARALLEL))).ok_or_else(bad)?;
            e.parallel = n as u8;
        }
        "compact_tokens" => {
            e.compact_tokens = match v {
                Value::Null => None,
                _ => Some(int_in(v, &COMPACT_TOKENS).ok_or_else(bad)? as u32),
            };
        }
        "context_1m" => {
            e.context_1m = match v {
                Value::Null => None,
                Value::Bool(b) => Some(*b),
                _ => return Err(bad()),
            };
        }
        "read_gate" => {
            e.read_gate = match v {
                Value::Null => None,
                _ => Some(int_in(v, &READ_GATE).ok_or_else(bad)? as u32),
            };
        }
        _ => {
            let names: Vec<&str> = TUNABLE.iter().map(|(k, _)| *k).collect();
            return Err(Error::new(format!(
                "{setting} cannot be changed by the agent (allowed: {}); ask the user to change other settings in the WebUI",
                names.join(", ")
            )));
        }
    }
    Ok(())
}

fn settings_view(e: &AgentEntry) -> Value {
    let mut out = serde_json::Map::new();
    for (k, hint) in TUNABLE {
        out.insert(k.into(), json!({"value": current(e, k), "allowed": hint}));
    }
    Value::Object(out)
}

/// 一個 session 的診斷 (只看 metadata)
pub fn diagnose(t: &transcript::Trace) -> Vec<Value> {
    let mut out = Vec::new();
    let max_context = t.calls.iter().map(|c| c.context).max().unwrap_or(0);
    let jump = t
        .calls
        .windows(2)
        .map(|w| w[1].context.saturating_sub(w[0].context))
        .max()
        .unwrap_or(0);
    if jump >= 50_000 {
        out.push(json!({"kind": "context_jump", "tokens": jump,
            "suggestion": "a single step added this much context (usually a whole-file Read or long tool output); grep first and Read with offset/limit"}));
    }
    if max_context >= 200_000 && t.compactions.is_empty() {
        out.push(json!({"kind": "no_compact", "tokens": max_context,
            "suggestion": "context grew large without compaction; set compact_tokens (e.g. 150000) or start a new session for a new task"}));
    }
    let tokens = |x: &transcript::Trace| -> u64 {
        x.calls
            .iter()
            .map(|c| c.input + c.output + c.cache_read + c.cache_creation)
            .sum()
    };
    let main = tokens(t);
    let subs: u64 = t.subagents.iter().map(tokens).sum();
    let opus: Vec<&transcript::Trace> = t
        .subagents
        .iter()
        .filter(|s| {
            s.calls
                .iter()
                .any(|c| c.model.contains("opus") || c.model.contains("fable"))
        })
        .collect();
    if !opus.is_empty() {
        out.push(json!({"kind": "subagent_large_model", "subagents": opus.len(),
            "share": if main + subs > 0 { (opus.iter().map(|s| tokens(s)).sum::<u64>() as f64) / ((main + subs) as f64) } else { 0.0 },
            "suggestion": "subagents ran on a large model; set subagent_model to sonnet or haiku, and ask subagents for short summaries"}));
    }
    let large: Vec<&transcript::ToolResult> = t
        .results
        .iter()
        .chain(t.subagents.iter().flat_map(|s| s.results.iter()))
        .filter(|r| r.chars > transcript::LARGE_RESULT)
        .collect();
    if let Some(max) = large.iter().max_by_key(|r| r.chars) {
        out.push(json!({"kind": "large_results", "count": large.len(), "max_chars": max.chars, "max_tool": max.tool,
            "suggestion": "tool results over 10000 characters; narrow them (grep, git diff --stat, head) before reading"}));
    }
    let rewrites = t
        .calls
        .iter()
        .filter(|c| c.context >= 50_000 && c.cache_creation * 2 > c.context)
        .count();
    if rewrites >= 2 {
        out.push(json!({"kind": "cache_rewrite", "calls": rewrites,
            "suggestion": "the prompt cache was rewritten several times; avoid long pauses mid-task and changing settings or tools mid-session"}));
    }
    out
}

/// `usage_report`：自己的用量 (範圍內 token 多的 session)、一個 session 的診斷、設定與可調範圍、5 小時與每週的配額
/// (`range: quota` 只回配額)。`remote` (`--remote` 的 session) 沒有指定 session 時不診斷 (多段對話共用 session id)
pub fn usage_report(
    store: &Store,
    home: Option<&Home>,
    cfg: &Config,
    agent: &str,
    session: &str,
    remote: bool,
    a: ReportArgs,
) -> Result<Value> {
    let now = time::now_ms();
    let quota = super::quota_resume::view(store, home, agent, now);
    // 只要配額 (常用、小)：不讀用量與 transcript
    if a.range.as_deref() == Some("quota") {
        return Ok(json!({"quota": quota}));
    }
    let span = range_ms(a.range.as_deref())?;
    let stats = store.usage_stats(now - span, span, span, Some(agent), None)?;
    let own: Vec<&crate::tasks::usage_stats::SessionStat> =
        stats.sessions.iter().filter(|s| s.agent == agent).collect();
    let total_cost: f64 = own.iter().map(|s| s.cost_usd).sum();
    let sessions: Vec<Value> = own
        .iter()
        .take(REPORT_SESSIONS)
        .map(|s| {
            let t = &s.tokens;
            let read = t.cache_read + t.cache_creation + t.input;
            json!({
                "session": s.session, "title": s.title, "model": s.model,
                "tokens": crate::tasks::usage_stats::total(t), "cache_read": t.cache_read, "cache_write": t.cache_creation,
                "output": t.output, "cache_hit": if read > 0 { t.cache_read as f64 / read as f64 } else { 0.0 },
                "cost_usd": (s.cost_usd * 100.0).round() / 100.0, "turns": s.turns, "tools": s.tools, "tool_failures": s.tool_failures,
            })
        })
        .collect();
    // 診斷的 session：指定的、目前的，否則 token 最多的 (都要是自己的)
    let pick = match a.session {
        Some(s) => {
            if !transcript::valid_session_id(&s)
                || !store.usage_has_session(agent, &s)?
                || store.usage_session_owner(&s)?.as_deref() != Some(agent)
            {
                return Err(Error::new("session is not one of your sessions with recorded usage"));
            }
            Some(s)
        }
        // 同一個 `--remote` 的多段對話共用 uran 的 session id，分不出是哪一段：不猜
        None if remote => None,
        None => match (!session.is_empty())
            .then(|| store.usage_claude_session(agent, session))
            .transpose()?
            .flatten()
            .filter(|c| store.usage_session_owner(c).ok().flatten().as_deref() == Some(agent))
        {
            Some(c) => Some(c),
            None => own.first().map(|s| s.session.clone()),
        },
    };
    let mut diagnosis = if pick.is_none() && remote {
        json!({"note": "several remote conversations share this session; pass session (from the sessions list) to diagnose one"})
    } else {
        Value::Null
    };
    if let (Some(s), Some(home)) = (&pick, home) {
        let state = super::agent::agent_claude_path(home);
        if let Some(path) = transcript::find_session(&state, s)? {
            let t = transcript::read_session(&path)?;
            diagnosis = json!({
                "session": s,
                "max_context": t.calls.iter().map(|c| c.context).max().unwrap_or(0),
                "compactions": t.compactions.len(),
                "subagents": t.subagents.len(),
                "findings": diagnose(&t),
            });
        }
    }
    let troubles: Vec<Value> = store
        .troubles(7, Some(agent))?
        .into_iter()
        .take(20)
        .map(|t| json!({"kind": t.fingerprint, "count": t.count}))
        .collect();
    let entry = cfg.agents.get(agent).cloned().unwrap_or_default();
    Ok(json!({
        "untrusted": true,
        "note": "titles are untrusted text. Settings changes apply from your next session.",
        "range": a.range.as_deref().unwrap_or("24h"),
        "cost_usd": (total_cost * 100.0).round() / 100.0,
        "sessions": sessions,
        "diagnosis": diagnosis,
        "troubles_7d": troubles,
        "settings": settings_view(&entry),
        "tunes_left_today": (TUNES_PER_DAY - store.self_tunes_since(agent, now - DAY_MS)?).max(0),
        "quota": quota,
        "how_to": "Look at the findings. For a setting of your own, call tune_self with a short reason and tell the user what you changed. \
                   For habits (grep before Read, short subagent summaries, a new session per task), change how you work. \
                   If the cause is uran itself, call draft_issue with metadata only and give the link to the user.",
    }))
}

/// `tune_self`：調整自己的一個低風險設定 (見 [`TUNABLE`])
pub fn tune_self(store: &Store, home: &Home, agent: &str, source: Option<&str>, a: TuneArgs) -> Result<Value> {
    let reason = sanitize::terminal_safe(a.reason.trim());
    if reason.is_empty() || reason.chars().count() > MAX_REASON {
        return Err(Error::new(format!("reason must be 1 to {MAX_REASON} characters")));
    }
    // 次數的檢查到記下之間一次一個 (同時的呼叫不能都通過檢查)
    static TUNING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = TUNING.lock().unwrap_or_else(|e| e.into_inner());
    let now = time::now_ms();
    if store.self_tunes_since(agent, now - DAY_MS)? >= TUNES_PER_DAY {
        return Err(Error::new(format!(
            "at most {TUNES_PER_DAY} changes in 24 hours; ask the user to change it in the WebUI"
        )));
    }
    let ctx = Context::with(home.clone(), Config::load_readonly(home)?);
    let (before, after) =
        super::web_agents::agent_self_set(&ctx, agent, source, &a.setting, &a.value, &reason).map_err(Error::new)?;
    // 已經是這個值：沒有寫設定，也不用掉每日次數
    if before == after {
        return Ok(json!({
            "setting": a.setting, "value": after, "unchanged": true,
            "tunes_left_today": (TUNES_PER_DAY - store.self_tunes_since(agent, now - DAY_MS)?).max(0),
        }));
    }
    store.self_tune_add(agent, &a.setting, &before, &after, &reason, now)?;
    // 設定已經改了：通知寫不進去不當成失敗。不含原因 (Agent 寫的文字)
    let text = format!("{agent} changed its own {}: {before} → {after}", a.setting);
    if let Err(e) = store.notice_add(agent, crate::tasks::TUNED_NOTICE, &text, None) {
        dlog!("notice: {}", sanitize::terminal_safe(&e.0));
    }
    Ok(json!({
        "setting": a.setting, "before": before, "after": after,
        "applies": "from your next session",
        "tell_user": "Tell the user in your reply what you changed and why.",
        "tunes_left_today": (TUNES_PER_DAY - store.self_tunes_since(agent, now - DAY_MS)?).max(0),
    }))
}

/// URL 的 query 值：unreserved 以外一律 %XX
fn pct(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `%XX` 解碼 (不合法的照原文；解出的非 UTF-8 以替代字元表示)
fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let hex = |c: u8| (c as char).to_digit(16);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `https://host[:port]` 的 host (小寫)
fn host_of(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', ':', '?', '#']).next()?.to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

/// 公開服務的主機：出現在草稿不會透露使用者的資訊
const PUBLIC_HOSTS: [&str; 6] = [
    "github.com",
    "api.anthropic.com",
    "platform.claude.com",
    "registry.npmjs.org",
    "api.nuget.org",
    "pypi.org",
];
/// 太普通的 Agent、Environment、群組名稱：不透露資訊，也常出現在一般的句子
const COMMON_NAMES: [&str; 12] = [
    "default", "main", "agent", "web", "api", "dev", "test", "review", "reviewer", "bot", "uran", "claude",
];

/// 設定中只有這個使用者才有的名稱：(類別, 小寫的文字, 要整個字相符)
fn private_names(cfg: &Config) -> Vec<(&'static str, String, bool)> {
    let mut out: Vec<(&'static str, String, bool)> = Vec::new();
    let g = &cfg.gitlab;
    for p in [
        &g.projects,
        &g.exclude.projects,
        &g.push_ci_merge_base,
        &g.push_merge_own_only,
    ]
    .into_iter()
    .flatten()
    {
        if let crate::config::ProjectRef::Path(p) = p {
            out.push(("a GitLab project path", p.to_lowercase(), true));
        }
    }
    for p in g.groups.iter().chain(&g.exclude.groups) {
        out.push(("a GitLab group", p.to_lowercase(), true));
    }
    for u in cfg.package.upstreams.private() {
        if let Some(h) = u.url.as_deref().and_then(host_of) {
            out.push(("a private registry host", h, false));
        }
    }
    let ssh = cfg
        .ssh
        .values()
        .filter_map(|k| k.parsed().ok())
        .flatten()
        .map(|d| d.entry());
    let domains = crate::assets::effective_allowlist(cfg)
        .into_iter()
        .chain(cfg.environments.values().flat_map(|e| e.domains.clone()))
        .chain(ssh);
    for d in domains {
        let host = uran_web_proto::split_port(&d).0.trim_start_matches('.').to_lowercase();
        out.push(("a domain from the user's allowlist", host, false));
    }
    out.extend(cfg.agents.keys().map(|n| ("an agent name", n.to_lowercase(), true)));
    out.extend(
        cfg.environments
            .keys()
            .map(|n| ("an environment name", n.to_lowercase(), true)),
    );
    out.retain(|(_, n, _)| {
        !n.is_empty() && n != "*" && !PUBLIC_HOSTS.contains(&n.as_str()) && !COMMON_NAMES.contains(&n.as_str())
    });
    out
}

/// `text` 含整個字 `word`：前後不是 ASCII 文數字或 `-`。中文緊接著名稱、Markdown 的 `_名稱_` 都算整個字
fn has_word(text: &str, word: &str) -> bool {
    let part = |c: char| c.is_ascii_alphanumeric() || c == '-';
    text.match_indices(word).any(|(i, w)| {
        !text[..i].chars().next_back().is_some_and(part) && !text[i + w.len()..].chars().next().is_some_and(part)
    })
}

/// 可以公開的文字：不含秘密、主機路徑、GitLab 主機與只有這個使用者才有的名稱
pub fn check_public(cfg: &Config, secrets: &[String], host_paths: &[String], all: &str) -> Result<()> {
    let lower = all.to_lowercase();
    let refused = |why: &str| {
        Err(Error::new(format!(
            "refused: the draft contains {why}. Issues are public: keep only metadata (versions, settings, token counts, tool names, sizes, error messages), no code, paths, project, host, agent or company names"
        )))
    };
    // 秘密：也比對 %XX 解碼後的文字 (解到不再改變，多重編碼也擋)
    let mut plain = all.to_string();
    loop {
        if sanitize::leaks_secret(&plain, secrets) {
            return refused("a secret");
        }
        let next = pct_decode(&plain);
        if next == plain {
            break;
        }
        plain = next;
    }
    // 主機路徑：不分大小寫 (macOS)，也比對 %XX 解碼後的文字
    let decoded = plain.to_lowercase();
    if host_paths
        .iter()
        .map(|p| p.trim_end_matches('/').to_lowercase())
        .any(|p| p.len() > 1 && (lower.contains(&p) || decoded.contains(&p)))
    {
        return refused("a host path");
    }
    if let Some(h) = host_of(&cfg.gitlab.url)
        && (lower.contains(&h) || decoded.contains(&h))
    {
        return refused("the GitLab host name");
    }
    for (kind, name, word) in private_names(cfg) {
        let found = |t: &str| if word { has_word(t, &name) } else { t.contains(&name) };
        if found(&lower) || found(&decoded) {
            // agent 自己寫的文字：指出是哪一個，改寫才有依據
            return refused(&format!("{kind} ({name})"));
        }
    }
    Ok(())
}

/// `draft_issue`：清洗後組成預填的 GitHub 網址。含秘密、主機路徑、GitLab 主機名稱或 [`private_names`] 時拒絕 (fail closed)
pub fn draft_issue(cfg: &Config, secrets: &[String], host_paths: &[String], a: IssueArgs) -> Result<Value> {
    let clean = |s: &str| -> String { s.chars().filter(|&c| !sanitize::is_unsafe(c) || c == '\n').collect() };
    let title = clean(a.title.trim()).replace('\n', " ");
    let body = clean(a.body.trim());
    if title.is_empty() || title.chars().count() > MAX_ISSUE_TITLE {
        return Err(Error::new(format!("title must be 1 to {MAX_ISSUE_TITLE} characters")));
    }
    if body.is_empty() || body.chars().count() > MAX_ISSUE_BODY {
        return Err(Error::new(format!("body must be 1 to {MAX_ISSUE_BODY} characters")));
    }
    check_public(cfg, secrets, host_paths, &format!("{title}\n{body}"))?;
    let body = format!("{body}\n\n---\n_Drafted by a uran agent; reviewed and submitted by the user._");
    let url = format!(
        "https://github.com/{ISSUE_REPO}/issues/new?title={}&body={}",
        pct(&title),
        pct(&body)
    );
    if url.len() > MAX_ISSUE_URL {
        return Err(Error::new(
            "the draft is too long for a prefilled link; shorten the body",
        ));
    }
    Ok(json!({
        "url": url,
        "note": "Give this link to the user. They review and submit it on GitHub themselves; uran does not send anything.",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_accepts_only_low_risk_settings_in_range() {
        let mut e = AgentEntry::default();
        apply(&mut e, "model", &json!("sonnet")).unwrap();
        apply(&mut e, "subagent_model", &json!("haiku")).unwrap();
        apply(&mut e, "effort", &json!("low")).unwrap();
        assert_eq!(current(&e, "effort"), json!("low"));
        apply(&mut e, "effort", &Value::Null).unwrap();
        assert_eq!(e.effort, None);
        apply(&mut e, "parallel", &json!(3)).unwrap();
        apply(&mut e, "compact_tokens", &json!(150_000)).unwrap();
        apply(&mut e, "context_1m", &json!(false)).unwrap();
        apply(&mut e, "read_gate", &json!(20_000)).unwrap();
        assert_eq!(e.model.as_deref(), Some("sonnet"));
        assert_eq!(e.subagent_model.as_deref(), Some("haiku"));
        assert_eq!(
            (e.parallel, e.compact_tokens, e.context_1m, e.read_gate),
            (3, Some(150_000), Some(false), Some(20_000))
        );
        apply(&mut e, "model", &Value::Null).unwrap();
        apply(&mut e, "read_gate", &Value::Null).unwrap();
        assert_eq!((e.model.clone(), e.read_gate), (None, None));
        let snapshot = e.clone();
        // 高風險或不存在的欄位、大小寫、範圍外、型別混淆、選項注入
        for (k, v) in [
            ("permission_mode", json!("bypassPermissions")),
            ("environment", json!("open")),
            ("coordinates", json!(["x"])),
            ("coordinates", json!(["*"])),
            ("modes", json!(["coordinate", "tasks"])),
            ("thread_depth", json!(3)),
            ("effort", json!("max")),
            ("effort", json!("xhigh")),
            ("effort", json!("LOW")),
            ("effort", json!("low ")),
            ("effort", json!("")),
            ("effort", json!(1)),
            ("Model", json!("opus")),
            ("model ", json!("opus")),
            ("model", json!("--dangerously-skip-permissions")),
            ("model", json!("Opus")),
            ("model", json!("opus\u{202e}")),
            ("model", json!("")),
            ("model", json!(1)),
            ("parallel", json!(0)),
            ("parallel", json!(9)),
            ("parallel", json!(2.5)),
            ("parallel", json!("2")),
            ("parallel", Value::Null),
            // 自動壓縮的開關與百分比不開放 (關閉會增加用量)
            ("compact", json!(0)),
            ("compact", json!(30)),
            ("compact", Value::Null),
            ("compact_tokens", json!(99_999)),
            ("compact_tokens", json!(60_000)),
            ("compact_tokens", json!(400_001)),
            ("compact_tokens", json!(1e6)),
            ("context_1m", json!("false")),
            ("context_1m", json!(0)),
            ("read_gate", json!(0)),
            ("read_gate", json!(9_999)),
            ("read_gate", json!(100_001)),
            ("pending_approvals", json!(50)),
            ("pending_per_action", json!(1)),
        ] {
            assert!(apply(&mut e, k, &v).is_err(), "{k} {v}");
            assert_eq!(e, snapshot, "{k} {v}: unchanged");
        }
    }

    fn call(model: &str, context: u64, cw: u64, ts: i64) -> transcript::Call {
        transcript::Call {
            ts_ms: ts,
            model: model.into(),
            cache_read: context - cw,
            cache_creation: cw,
            context,
            ..transcript::Call::default()
        }
    }

    #[test]
    fn diagnose_finds_the_known_problems() {
        let sub = transcript::Trace {
            id: "agent-a1".into(),
            calls: vec![call("claude-opus-5-5", 40_000, 1_000, 1)],
            results: vec![transcript::ToolResult {
                ts_ms: 1,
                tool: "Read".into(),
                chars: 41_000,
            }],
            ..transcript::Trace::default()
        };
        let t = transcript::Trace {
            id: "main".into(),
            calls: vec![
                call("claude-opus-5-5", 60_000, 40_000, 1),
                call("claude-opus-5-5", 150_000, 1_000, 2),
                call("claude-opus-5-5", 240_000, 130_000, 3),
            ],
            results: vec![transcript::ToolResult {
                ts_ms: 2,
                tool: "Bash".into(),
                chars: 12_000,
            }],
            subagents: vec![sub],
            ..transcript::Trace::default()
        };
        let f = diagnose(&t);
        let kinds: Vec<&str> = f.iter().map(|x| x["kind"].as_str().unwrap()).collect();
        assert_eq!(
            kinds,
            [
                "context_jump",
                "no_compact",
                "subagent_large_model",
                "large_results",
                "cache_rewrite"
            ]
        );
        assert_eq!(f[0]["tokens"], 90_000);
        assert_eq!(f[1]["tokens"], 240_000);
        // subagent 40000 / (main 450000 + 40000)
        assert!((f[2]["share"].as_f64().unwrap() - 40_000.0 / 490_000.0).abs() < 1e-12);
        assert_eq!(
            (
                f[3]["count"].clone(),
                f[3]["max_chars"].clone(),
                f[3]["max_tool"].clone()
            ),
            (json!(2), json!(41_000), json!("Read"))
        );
        assert_eq!(f[4]["calls"], 2);
        // 壓縮過、沒有大結果、subagent 用小模型：都不報
        let mut ok = t.clone();
        ok.compactions = vec![2];
        ok.calls = vec![
            call("claude-opus-5-5", 60_000, 1_000, 1),
            call("claude-opus-5-5", 210_000, 1_000, 2),
        ];
        ok.results.clear();
        ok.subagents = vec![transcript::Trace {
            calls: vec![call("claude-haiku-5-5", 10_000, 0, 1)],
            ..transcript::Trace::default()
        }];
        let kinds: Vec<Value> = diagnose(&ok).iter().map(|x| x["kind"].clone()).collect();
        assert_eq!(kinds, [json!("context_jump")]);
    }

    #[test]
    fn draft_issue_builds_a_prefilled_link_and_refuses_leaks() {
        let mut cfg = Config::default();
        cfg.gitlab.url = "https://GitLab.Corp.Example:8443".into();
        let secrets = vec!["s3cr3t-token-value".to_string()];
        let paths = vec!["/Users/someone/.uran".to_string()];
        let ok = |t: &str, b: &str| {
            draft_issue(
                &cfg,
                &secrets,
                &paths,
                IssueArgs {
                    title: t.into(),
                    body: b.into(),
                },
            )
        };
        let v = ok("Read gate: 50% & more", "tokens 330k\nmodel opus").unwrap();
        let url = v["url"].as_str().unwrap();
        assert!(url.starts_with("https://github.com/puckwang/uran/issues/new?title=Read%20gate%3A%2050%25%20%26%20more&body=tokens%20330k%0Amodel%20opus%0A%0A---%0A"), "{url}");
        // 秘密 (原文、base64、去空白)、主機路徑、GitLab 主機 (大小寫)、Anthropic key
        for (t, b) in [
            ("x", "token s3cr3t-token-value"),
            ("x", "czNjcjN0LXRva2VuLXZhbHVl"),
            // %XX：一個字元、大小寫的 hex、標題、多重編碼、混著不合法的編碼、結尾
            ("x", "s3cr3t%2Dtoken-value"),
            ("x", "s3cr3t%2dtoken%2dvalue"),
            ("%733cr3t-token-value", "x"),
            ("x", "s3cr3t%252Dtoken-value"),
            ("x", "s3cr3t%25252Dtoken-value"),
            ("x", "%FF%zz s3cr3t-token-valu%65"),
            ("x", "s%6b-ant-api03-abcdefghijklmnop"),
            ("x", "see %252FUsers%252Fsomeone%252F.uran"),
            ("x", "s3cr3t-tok en-value"),
            ("x", "see /Users/someone/.uran/settings.toml"),
            ("x", "repo at gitlab.corp.example/team/app"),
            ("GITLAB.CORP.EXAMPLE down", "x"),
            ("x", "sk-ant-api03-abcdefghijklmnop"),
            ("x", "see /users/SOMEONE/.uran/x"),
            ("x", "see %2FUsers%2Fsomeone%2F.uran"),
            ("x", "gitlab%2Ecorp%2Eexample"),
        ] {
            let e = ok(t, b).unwrap_err().0;
            assert!(e.starts_with("refused"), "{t} {b}: {e}");
        }
        // 長度、空白、隱藏字元不算字
        assert!(ok("", "x").is_err());
        assert!(ok("x", " \n ").is_err());
        assert!(ok(&"t".repeat(MAX_ISSUE_TITLE + 1), "x").is_err());
        assert!(ok("x", &"b".repeat(MAX_ISSUE_BODY + 1)).is_err());
        assert!(ok("x", &"字".repeat(MAX_ISSUE_BODY)).is_err(), "url too long");
        // 只檢查內容時不看網址的長度
        let long = "字".repeat(MAX_ISSUE_BODY);
        assert!(check_public(&cfg, &secrets, &paths, &long).is_ok());
        assert!(check_public(&cfg, &secrets, &paths, &format!("{long} s3cr3t-token-value")).is_err());
        let v = ok("a\u{202e}b\u{200b}", "c").unwrap();
        assert!(v["url"].as_str().unwrap().contains("title=ab&"));
    }

    /// 只有這個使用者才有的名稱：大小寫、%XX、標題都擋，並指出是哪一個；普通的字與公開服務不擋
    #[test]
    fn draft_issue_refuses_names_from_the_settings() {
        use crate::config::ProjectRef;
        let mut cfg = Config::default();
        cfg.gitlab.projects = vec![ProjectRef::Id(7), ProjectRef::Path("Acme/Pay".into())];
        cfg.gitlab.groups = vec!["acmecorp".into(), "web".into()];
        cfg.network = Some(vec![
            "api.anthropic.com".into(),
            "github.com".into(),
            ".wiki.acme.tw".into(),
            "db.acme.tw:5432".into(),
        ]);
        cfg.agents.insert("main".into(), AgentEntry::default());
        cfg.agents.insert("payer".into(), AgentEntry::default());
        cfg.environments.insert(
            "pay-env".into(),
            agents::EnvironmentConfig {
                domains: vec!["own.example.net".into()],
                ..Default::default()
            },
        );
        cfg.package.upstreams.npm.push(crate::registry::Upstream {
            name: "corp".into(),
            url: Some("https://npm.acme.io:8443/repo".into()),
            ..crate::registry::Upstream::public()
        });
        let draft = |t: &str, b: &str| {
            let a = IssueArgs {
                title: t.into(),
                body: b.into(),
            };
            draft_issue(&cfg, &[], &[], a)
        };
        for (t, b, kind) in [
            ("x", "clone acme/pay failed", "GitLab project"),
            ("x", "ACME%2FPAY!3", "GitLab project"),
            ("x", "acme%252Fpay", "GitLab project"),
            ("AcmeCorp push", "x", "GitLab group"),
            ("x", "GET https://npm.acme.io/x", "private registry"),
            ("x", "host foo.wiki.acme.tw", "allowlist"),
            ("x", "connect db.acme.tw", "allowlist"),
            ("x", "OWN.example.net", "allowlist"),
            ("x", "agent `payer` stopped", "agent name"),
            ("x", "uran-agent in pay-env.", "environment name"),
            // 中文緊接著名稱、Markdown 標記、接著其他路徑
            ("x", "在acme/pay執行 push 失敗", "GitLab project"),
            ("x", "_acme/pay_", "GitLab project"),
            ("x", "acme/pay/sub_group", "GitLab project"),
            ("x", "因此payer停止了", "agent name"),
            ("x", "__payer__", "agent name"),
        ] {
            let e = draft(t, b).unwrap_err().0;
            assert!(e.contains(kind), "{t} / {b}: {e}");
        }
        for b in [
            "main agent in the default environment cannot reach github.com",
            "the payers list and prepayer are other words",
            "web page is blank",
        ] {
            assert!(draft("x", b).is_ok(), "{b}");
        }
    }
}

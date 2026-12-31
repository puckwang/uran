//! 用量分析頁的彙總 (`usage.get`)：範圍內各 session、model、tool、skill 的 token 與金額 (hook 回報的 `usage`)。
//! 金額由 token × 單價計算 ([`crate::pricing`])；`kind = cost` 的列 (result 的累計值) 不算。

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};

use super::Store;
use crate::error::Result;
use crate::pricing::Tokens;

/// 一個 session 在範圍內的用量
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionStat {
    pub agent: String,
    pub session: String,
    pub title: Option<String>,
    pub model: Option<String>,
    pub first_ms: i64,
    pub last_ms: i64,
    pub tokens: Tokens,
    pub cost_usd: f64,
    pub turns: u64,
    pub tools: u64,
    pub tool_failures: u64,
}

/// 一個 Agent 在範圍內用一個 skill 的次數
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SkillStat {
    pub agent: String,
    pub skill: String,
    /// 全部的次數 (含 `typed` 與 `failures`)
    pub count: u64,
    /// 其中使用者輸入 `/名稱` 用的
    pub typed: u64,
    pub failures: u64,
    pub last_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageStats {
    /// 每格的 token
    pub trend: Vec<Tokens>,
    /// token 多的在前，最多 [`MAX_SESSIONS`] 個
    pub sessions: Vec<SessionStat>,
    /// 截斷前的 session 數 (`trend`、`models`、`tools` 含所有 session)
    pub session_count: usize,
    /// (model, token, 金額)，金額多的在前
    pub models: Vec<(String, Tokens, f64)>,
    /// (tool, 次數, 失敗)，次數多的在前
    pub tools: Vec<(String, u64, u64)>,
    /// 每個 Agent 的每個 skill 一筆，次數多的在前，最多 [`MAX_SKILLS`] 筆
    pub skills: Vec<SkillStat>,
}

pub const MAX_SESSIONS: usize = 200;
pub const MAX_TOOLS: usize = 50;
pub const MAX_SKILLS: usize = 200;
pub const MAX_TOOL_NAMES: usize = 200;

fn add(t: &mut Tokens, x: &Tokens) {
    t.input += x.input;
    t.output += x.output;
    t.cache_read += x.cache_read;
    t.cache_creation += x.cache_creation;
    t.cache_creation_1h += x.cache_creation_1h;
}

pub fn total(t: &Tokens) -> u64 {
    t.input + t.output + t.cache_read + t.cache_creation
}

impl Store {
    /// uran 的 session (`URAN_SESSION`) 最近回報的 Claude Code session id
    pub fn usage_claude_session(&self, agent: &str, session: &str) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT claude_session FROM usage WHERE agent = ?1 AND session = ?2 AND claude_session IS NOT NULL
                 ORDER BY ts_ms DESC LIMIT 1",
                params![agent, session],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| self.db(e))
    }

    /// 這個 Claude Code session 的擁有者：同 id 的 WebUI 對話的 Agent，沒有時為最早回報它的 Agent
    /// (session id 可由其他 Agent 偽造回報，只認第一個)
    pub fn usage_session_owner(&self, session: &str) -> Result<Option<String>> {
        if let Some(c) = self.chat(session)? {
            return Ok(Some(c.agent));
        }
        self.conn
            .query_row(
                "SELECT agent FROM usage WHERE COALESCE(claude_session, session) = ?1 ORDER BY ts_ms, id LIMIT 1",
                params![session],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| self.db(e))
    }

    /// 這個 uran session 在 `since` (epoch 毫秒) 之後有 hook 回報 (tool 或回合結束)
    pub fn usage_reported_since(&self, session: &str, since: i64) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM usage WHERE ts_ms >= ?2 AND session = ?1)",
                params![session, since],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    /// 這個 Claude Code session 曾經以別的 uran session 回報過 (例如終端機的 `uran agent`)
    pub fn usage_from_other(&self, agent: &str, claude_session: &str, session: &str) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM usage WHERE agent = ?1 AND claude_session = ?2 AND session <> ?3)",
                params![agent, claude_session, session],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    /// `agent` 的這些 uran session (Remote Control 的 server) 之下的 Claude Code session 與最後回報的時間，新的在前
    pub fn claude_sessions_of(&self, agent: &str, sessions: &[String], limit: usize) -> Result<Vec<(String, i64)>> {
        let ids = serde_json::to_string(sessions).unwrap_or_else(|_| "[]".into());
        let mut q = self
            .conn
            .prepare(
                "SELECT claude_session, MAX(ts_ms) AS last FROM usage
                 WHERE agent = ?1 AND session IN (SELECT value FROM json_each(?2)) AND claude_session IS NOT NULL
                 GROUP BY claude_session ORDER BY last DESC LIMIT ?3",
            )
            .map_err(|e| self.db(e))?;
        let rows = q
            .query_map(params![agent, ids, limit as i64], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// `agent` 有這個 session (Claude Code 的 session id，沒有時為 uran 的) 的用量紀錄 (`usage.session` 只讀這些 session 的紀錄檔)
    pub fn usage_has_session(&self, agent: &str, session: &str) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM usage WHERE agent = ?1 AND COALESCE(claude_session, session) = ?2)",
                params![agent, session],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    /// `since` 之後 Agent 以 `tune_self` 調整的次數
    pub fn self_tunes_since(&self, agent: &str, since: i64) -> Result<i64> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM self_tunings WHERE agent = ?1 AND at_ms >= ?2",
                params![agent, since],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    /// 記下一次 `tune_self` (值為 JSON)；同時刪掉 30 天前的紀錄
    pub fn self_tune_add(
        &self,
        agent: &str,
        setting: &str,
        before: &serde_json::Value,
        after: &serde_json::Value,
        reason: &str,
        at: i64,
    ) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO self_tunings (agent, setting, before, after, reason, at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![agent, setting, before.to_string(), after.to_string(), reason, at],
            )
            .map_err(|e| self.db(e))?;
        self.conn
            .execute(
                "DELETE FROM self_tunings WHERE at_ms < ?1",
                params![at - 30 * 86_400_000],
            )
            .map_err(|e| self.db(e))?;
        Ok(())
    }

    /// `[from, from + span)` 內有用量的 Agent
    pub fn usage_agents(&self, from: i64, span: i64) -> Result<Vec<String>> {
        let mut q = self
            .conn
            .prepare(
                "SELECT DISTINCT agent FROM usage WHERE ts_ms >= ?1 AND ts_ms < ?2 AND kind != 'cost' ORDER BY agent",
            )
            .map_err(|e| self.db(e))?;
        q.query_map(params![from, from + span], |r| r.get(0))
            .map_err(|e| self.db(e))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| self.db(e))
    }

    /// `[from, from + span)` 內用過的 tool，依名稱，最多 [`MAX_TOOL_NAMES`] 個；`agent` 指定時只列它用過的
    pub fn usage_tools(&self, from: i64, span: i64, agent: Option<&str>) -> Result<Vec<String>> {
        let mut q = self
            .conn
            .prepare(
                "SELECT DISTINCT tool FROM usage WHERE ts_ms >= ?1 AND ts_ms < ?2 AND kind IN ('tool', 'tool_failure')
                   AND tool IS NOT NULL AND (?3 IS NULL OR agent = ?3)
                 ORDER BY tool LIMIT ?4",
            )
            .map_err(|e| self.db(e))?;
        q.query_map(params![from, from + span, agent, MAX_TOOL_NAMES as i64], |r| r.get(0))
            .map_err(|e| self.db(e))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| self.db(e))
    }

    /// `[from, from + span)` 的用量，每 `bucket` 毫秒一格。session 以 Claude Code 的 session id 合併
    /// (沒有時為 uran 的 session)；標題為同 id 的對話 (WebUI 對話的 id 即 Claude 的 session id)
    /// `agent` 指定時只算這個 Agent (在取前 [`MAX_SESSIONS`] 個之前篩選)；`tool` 指定時只算這段期間用過它的 session (整段的用量)。
    pub fn usage_stats(
        &self,
        from: i64,
        span: i64,
        bucket: i64,
        agent: Option<&str>,
        tool: Option<&str>,
    ) -> Result<UsageStats> {
        let n = (span / bucket.max(1)).max(1) as usize;
        let mut out = UsageStats {
            trend: vec![Tokens::default(); n],
            ..UsageStats::default()
        };
        let titles: BTreeMap<String, String> = {
            let mut q = self
                .conn
                .prepare(
                    "SELECT last_session, title FROM chats WHERE last_session IS NOT NULL AND last_session != ''
                     UNION ALL SELECT id, title FROM chats",
                )
                .map_err(|e| self.db(e))?;
            q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| self.db(e))?
                .collect::<rusqlite::Result<_>>()
                .map_err(|e| self.db(e))?
        };
        let mut sessions: BTreeMap<(String, String), SessionStat> = BTreeMap::new();
        let mut models: BTreeMap<String, (Tokens, f64)> = BTreeMap::new();
        let mut tools: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        let mut skills: BTreeMap<(String, String), SkillStat> = BTreeMap::new();
        let mut q = self
            .conn
            .prepare(
                "SELECT ts_ms, agent, COALESCE(claude_session, session), kind, tool, model, input_tokens, output_tokens, cache_read_tokens,
                        cache_creation_tokens, cache_creation_1h_tokens, skill
                 FROM usage WHERE ts_ms >= ?1 AND ts_ms < ?2 AND kind != 'cost' AND (?3 IS NULL OR agent = ?3)
                   AND (?4 IS NULL OR (agent, COALESCE(claude_session, session)) IN (
                        SELECT agent, COALESCE(claude_session, session) FROM usage
                        WHERE ts_ms >= ?1 AND ts_ms < ?2 AND kind IN ('tool', 'tool_failure') AND tool = ?4))
                 ORDER BY ts_ms",
            )
            .map_err(|e| self.db(e))?;
        let rows = q
            .query_map(params![from, from + span, agent, tool], |r| {
                let n = |i: usize| r.get::<_, i64>(i).map(|v| v.max(0) as u64);
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    Tokens {
                        input: n(6)?,
                        output: n(7)?,
                        cache_read: n(8)?,
                        cache_creation: n(9)?,
                        cache_creation_1h: n(10)?,
                    },
                    r.get::<_, Option<String>>(11)?,
                ))
            })
            .map_err(|e| self.db(e))?;
        for row in rows {
            let (ts, agent, session, kind, tool, model, t, skill) = row.map_err(|e| self.db(e))?;
            if let Some(skill) = skill {
                let k = skills
                    .entry((agent.clone(), skill.clone()))
                    .or_insert_with(|| SkillStat {
                        agent: agent.clone(),
                        skill,
                        ..SkillStat::default()
                    });
                k.count += 1;
                k.typed += u64::from(kind == "skill");
                k.failures += u64::from(kind == "tool_failure");
                k.last_ms = ts;
            }
            let s = sessions
                .entry((agent.clone(), session.clone()))
                .or_insert_with(|| SessionStat {
                    title: titles.get(&session).cloned(),
                    agent,
                    session,
                    first_ms: ts,
                    ..SessionStat::default()
                });
            s.last_ms = ts;
            match kind.as_str() {
                "turn" => {
                    let cost = model
                        .as_deref()
                        .and_then(|m| crate::pricing::cost(m, &t))
                        .unwrap_or(0.0);
                    add(&mut s.tokens, &t);
                    s.cost_usd += cost;
                    s.turns += 1;
                    if model.is_some() {
                        s.model = model.clone();
                    }
                    let m = models.entry(model.unwrap_or_default()).or_default();
                    add(&mut m.0, &t);
                    m.1 += cost;
                    let i = ((ts - from) / bucket.max(1)) as usize;
                    if let Some(b) = out.trend.get_mut(i) {
                        add(b, &t);
                    }
                }
                "tool" | "tool_failure" => {
                    let failed = kind == "tool_failure";
                    s.tools += 1;
                    s.tool_failures += u64::from(failed);
                    if let Some(tool) = tool {
                        let e = tools.entry(tool).or_default();
                        e.0 += 1;
                        e.1 += u64::from(failed);
                    }
                }
                _ => {}
            }
        }
        out.session_count = sessions.len();
        out.sessions = sessions.into_values().collect();
        out.sessions
            .sort_by(|a, b| total(&b.tokens).cmp(&total(&a.tokens)).then(b.last_ms.cmp(&a.last_ms)));
        out.sessions.truncate(MAX_SESSIONS);
        out.models = models.into_iter().map(|(m, (t, c))| (m, t, c)).collect();
        out.models
            .sort_by(|a, b| b.2.total_cmp(&a.2).then(total(&b.1).cmp(&total(&a.1))));
        out.tools = tools.into_iter().map(|(t, (c, f))| (t, c, f)).collect();
        out.tools.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        out.tools.truncate(MAX_TOOLS);
        out.skills = skills.into_values().collect();
        // 同次數時維持名稱的順序
        out.skills.sort_by_key(|s| std::cmp::Reverse(s.count));
        out.skills.truncate(MAX_SKILLS);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_are_found_by_session_and_time() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open_at(&dir.path().join("tasks.db"), None).unwrap();
        for (ts, session) in [(1000, "0123456789abcdef"), (5000, "fedcba9876543210")] {
            s.conn
                .execute(
                    "INSERT INTO usage (ts_ms, agent, session, kind) VALUES (?1, 'main', ?2, 'tool')",
                    params![ts, session],
                )
                .unwrap();
        }
        let since = |id: &str, t| s.usage_reported_since(id, t).unwrap();
        assert!(since("0123456789abcdef", 1000));
        assert!(!since("0123456789abcdef", 1001), "another session reported later");
        assert!(since("fedcba9876543210", 1001));
        assert!(!since("", 0));
    }

    #[test]
    fn stats_are_exact() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open_at(&d.path().join("t.db"), None).unwrap();
        let row = |ts: i64, session: &str, kind: &str, tool: Option<&str>, model: Option<&str>, t: [i64; 5]| {
            s.conn
                .execute(
                    "INSERT INTO usage (ts_ms, agent, session, kind, tool, model, input_tokens, output_tokens,
                        cache_read_tokens, cache_creation_tokens, cache_creation_1h_tokens)
                     VALUES (?1, 'dev', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![ts, session, kind, tool, model, t[0], t[1], t[2], t[3], t[4]],
                )
                .unwrap();
        };
        let opus = Some("claude-opus-5-5");
        // 1,000,000 ms 起 10 分鐘，每 5 分鐘一格
        row(1_000_000, "a", "turn", None, opus, [0, 1_000_000, 0, 0, 0]); // $20
        row(1_100_000, "a", "tool", Some("Read"), None, [0; 5]);
        row(1_200_000, "a", "tool_failure", Some("Read"), None, [0; 5]);
        row(
            1_400_000,
            "b",
            "turn",
            None,
            Some("claude-sonnet-5-5"),
            [0, 0, 1_000_000, 1_000_000, 1_000_000],
        ); // 0.1 + 4
        row(1_400_000, "b", "turn", None, Some("mystery"), [5, 0, 0, 0, 0]); // 不認得：不計金額
        row(1_500_000, "a", "cost", None, opus, [0; 5]); // result 的累計值不算
        row(999_999, "a", "turn", None, opus, [9; 5]); // 範圍外
        row(1_600_000, "a", "turn", None, opus, [9; 5]); // 範圍外 (結尾不含)
        let st = s.usage_stats(1_000_000, 600_000, 300_000, None, None).unwrap();
        assert!(
            s.usage_stats(1_000_000, 600_000, 300_000, Some("other"), None)
                .unwrap()
                .sessions
                .is_empty()
        );
        assert_eq!(
            s.usage_stats(1_000_000, 600_000, 300_000, Some("dev"), None).unwrap(),
            st
        );
        // 下拉選單的 Agent：不受篩選影響，範圍外的不列
        assert_eq!(s.usage_agents(1_000_000, 600_000).unwrap(), ["dev"]);
        assert!(s.usage_agents(0, 10).unwrap().is_empty());
        assert_eq!(st.trend.len(), 2);
        assert_eq!(st.trend[0].output, 1_000_000);
        assert_eq!((st.trend[1].cache_read, st.trend[1].input), (1_000_000, 5));
        let names: Vec<_> = st.sessions.iter().map(|x| x.session.as_str()).collect();
        assert_eq!(names, ["b", "a"]);
        let a = &st.sessions[1];
        assert_eq!((a.turns, a.tools, a.tool_failures), (1, 2, 1));
        assert!((a.cost_usd - 20.0).abs() < 1e-9);
        assert!((st.sessions[0].cost_usd - 4.1).abs() < 1e-9);
        assert_eq!(st.sessions[0].model.as_deref(), Some("mystery"));
        let m: Vec<_> = st
            .models
            .iter()
            .map(|(m, _, c)| (m.as_str(), (c * 100.0).round() as i64))
            .collect();
        assert_eq!(
            m,
            [("claude-opus-5-5", 2000), ("claude-sonnet-5-5", 410), ("mystery", 0)]
        );
        assert_eq!(st.tools, [("Read".to_string(), 2, 1)]);
    }

    /// skill：Agent 以 Skill tool 用的 (含失敗) 與使用者輸入 `/名稱` 的，依 Agent 分開；只算範圍內的
    #[test]
    fn skills_are_counted_per_agent() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open_at(&d.path().join("t.db"), None).unwrap();
        for (ts, agent, kind, tool, skill) in [
            (99, "dev", "skill", None, "pdf"), // 範圍外
            (100, "dev", "tool", Some("Skill"), "pdf"),
            (110, "dev", "skill", None, "pdf"),
            (120, "dev", "tool_failure", Some("Skill"), "pdf"),
            (130, "ops", "skill", None, "pdf"),
            (140, "ops", "tool", Some("Skill"), "docs:write"),
            (200, "dev", "skill", None, "pdf"), // 範圍外 (結尾不含)
        ] {
            s.conn
                .execute(
                    "INSERT INTO usage (ts_ms, agent, session, kind, tool, skill) VALUES (?1, ?2, 'a', ?3, ?4, ?5)",
                    params![ts, agent, kind, tool, skill],
                )
                .unwrap();
        }
        let got = |agent| -> Vec<(String, String, u64, u64, u64, i64)> {
            s.usage_stats(100, 100, 100, agent, None)
                .unwrap()
                .skills
                .into_iter()
                .map(|k| (k.agent, k.skill, k.count, k.typed, k.failures, k.last_ms))
                .collect()
        };
        let row = |a: &str, k: &str, c, t, f, l| (a.to_string(), k.to_string(), c, t, f, l);
        assert_eq!(
            got(None),
            [
                row("dev", "pdf", 3, 1, 1, 120),
                row("ops", "docs:write", 1, 0, 0, 140),
                row("ops", "pdf", 1, 1, 0, 130)
            ]
        );
        assert_eq!(got(Some("dev")), [row("dev", "pdf", 3, 1, 1, 120)]);
        // 使用者輸入的不是 tool 呼叫
        let st = s.usage_stats(100, 100, 100, None, None).unwrap();
        assert_eq!(st.tools, [("Skill".to_string(), 3, 1)]);
        assert_eq!(st.sessions.iter().map(|x| x.tools).sum::<u64>(), 3);
    }

    /// tool：只算用過它的 session，整段的 token 都算；同 id 的其他 Agent、範圍外用過的不算
    #[test]
    fn a_tool_picks_the_sessions_that_used_it() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open_at(&d.path().join("t.db"), None).unwrap();
        for (ts, agent, session, kind, tool, output) in [
            (99, "dev", "b", "tool", Some("Read"), 0), // 範圍外
            (100, "dev", "a", "turn", None, 1),
            (110, "dev", "a", "tool", Some("Read"), 0),
            (120, "dev", "a", "tool", Some("Bash"), 0),
            (130, "dev", "a", "turn", None, 2),
            (140, "dev", "b", "turn", None, 4),
            (150, "dev", "b", "tool_failure", Some("Bash"), 0),
            (160, "ops", "a", "turn", None, 8),
            (170, "ops", "a", "tool", Some("Grep"), 0),
            (200, "ops", "a", "tool", Some("Read"), 0), // 範圍外 (結尾不含)
        ] {
            s.conn
                .execute(
                    "INSERT INTO usage (ts_ms, agent, session, kind, tool, model, output_tokens) VALUES (?1, ?2, ?3, ?4, ?5, 'm', ?6)",
                    params![ts, agent, session, kind, tool, output],
                )
                .unwrap();
        }
        let got = |agent, tool| {
            let u = s.usage_stats(100, 100, 50, agent, tool).unwrap();
            let tools: Vec<_> = u.tools.iter().map(|(t, c, f)| format!("{t} {c} {f}")).collect();
            let model = u.models.first().map_or(0, |m| m.1.output);
            (
                u.session_count,
                model,
                u.trend.iter().map(|t| t.output).collect::<Vec<_>>(),
                tools.join(", "),
            )
        };
        assert_eq!(
            got(None, None),
            (3, 15, vec![7, 8], "Bash 2 1, Grep 1 0, Read 1 0".into())
        );
        assert_eq!(got(None, Some("Read")), (1, 3, vec![3, 0], "Bash 1 0, Read 1 0".into()));
        assert_eq!(got(None, Some("Bash")), (2, 7, vec![7, 0], "Bash 2 1, Read 1 0".into()));
        assert_eq!(got(Some("ops"), Some("Grep")), (1, 8, vec![0, 8], "Grep 1 0".into()));
        for none in ["read", "Rea", "%", "' OR 1=1 --"] {
            assert_eq!(got(None, Some(none)), (0, 0, vec![0, 0], String::new()), "{none}");
        }
        assert_eq!(s.usage_tools(100, 100, None).unwrap(), ["Bash", "Grep", "Read"]);
        assert_eq!(s.usage_tools(100, 100, Some("ops")).unwrap(), ["Grep"]);
        assert!(s.usage_tools(0, 10, None).unwrap().is_empty());
    }

    /// 超過上限時只列 token 最多的，總數與各 model 的合計仍含全部
    #[test]
    fn totals_include_the_sessions_beyond_the_limit() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open_at(&d.path().join("t.db"), None).unwrap();
        for i in 0..MAX_SESSIONS + 3 {
            s.conn
                .execute(
                    "INSERT INTO usage (ts_ms, agent, session, kind, model, input_tokens, output_tokens)
                     VALUES (1, 'dev', ?1, 'turn', 'claude-opus-5-5', 0, ?2)",
                    params![format!("{i:016x}"), i as i64 + 1],
                )
                .unwrap();
        }
        let st = s.usage_stats(0, 10, 10, None, None).unwrap();
        assert_eq!((st.sessions.len(), st.session_count), (200, 203));
        // 1 + 2 + … + 203
        assert_eq!(st.models[0].1.output, 20_706);
        // 不含最小的三個 (1、2、3)
        assert_eq!(st.sessions.iter().map(|x| x.tokens.output).sum::<u64>(), 20_700);
    }

    /// 同一段 Claude 對話的多個回合 (每回合一個 uran session) 合併成一個 session，標題為同 id 的對話；
    /// 沒有 claude_session 的舊列以 uran session 為準
    #[test]
    fn turns_of_one_claude_session_are_merged() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open_at(&d.path().join("t.db"), None).unwrap();
        let cs = "2926dd8c-1234-4abc-9def-0123456789ab";
        s.chat_create(cs, "dev", "default", "web", None, "分析 repo").unwrap();
        let mut times = Vec::new();
        for (ts, uran, claude) in [
            (1_000, "aaaaaaaaaaaaaaaa", Some(cs)),
            (2_000, "bbbbbbbbbbbbbbbb", Some(cs)),
            (3_000, "cccccccccccccccc", None),
        ] {
            let ev = crate::tasks::UsageEvent {
                kind: "turn".into(),
                tool: None,
                skill: None,
                target: None,
                rule: None,
                model: Some("claude-opus-5-5".into()),
                input_tokens: 0,
                output_tokens: 1_000,
                cache_read_tokens: 0,
                cache_creation_tokens: 0,
                cache_creation_1h_tokens: 0,
                claude_session: claude.map(str::to_string),
            };
            s.usage_add("dev", uran, &ev).unwrap();
            times.push((ts, uran));
        }
        // usage_add 會刪掉保存期限外的列：都加完才改時間
        for (ts, uran) in times {
            s.conn
                .execute("UPDATE usage SET ts_ms = ?1 WHERE session = ?2", params![ts, uran])
                .unwrap();
        }
        let st = s.usage_stats(0, 10_000, 10_000, None, None).unwrap();
        let got: Vec<_> = st
            .sessions
            .iter()
            .map(|x| (x.session.as_str(), x.title.as_deref(), x.turns, x.tokens.output))
            .collect();
        assert_eq!(
            got,
            [(cs, Some("分析 repo"), 2, 2_000), ("cccccccccccccccc", None, 1, 1_000)]
        );
        assert!(s.usage_has_session("dev", cs).unwrap());
        assert!(s.usage_has_session("dev", "cccccccccccccccc").unwrap());
        assert!(!s.usage_has_session("other", cs).unwrap());
        assert_eq!(
            s.usage_claude_session("dev", "bbbbbbbbbbbbbbbb").unwrap().as_deref(),
            Some(cs)
        );
        assert_eq!(s.usage_claude_session("dev", "cccccccccccccccc").unwrap(), None);
        // 擁有者：對話的 Agent；其他 Agent 之後冒用同一個 id 回報也不變
        assert_eq!(s.usage_session_owner(cs).unwrap().as_deref(), Some("dev"));
        assert_eq!(
            s.usage_session_owner("cccccccccccccccc").unwrap().as_deref(),
            Some("dev")
        );
        assert_eq!(s.usage_session_owner("dddddddddddddddd").unwrap(), None);
        // 格式不符的 claude_session 整筆拒絕
        let bad = crate::tasks::UsageEvent {
            kind: "turn".into(),
            tool: None,
            skill: None,
            target: None,
            rule: None,
            model: None,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_creation_tokens: 0,
            cache_creation_1h_tokens: 0,
            claude_session: Some("../X".into()),
        };
        assert!(s.usage_add("dev", "aaaaaaaaaaaaaaaa", &bad).is_err());
    }
}

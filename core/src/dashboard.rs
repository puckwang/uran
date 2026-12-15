//! WebUI 總覽的彙總 (`dashboard.get`)：時間範圍內的任務趨勢、核准、每個 Agent 的活動、review checklist、
//! supervisor 的指導。只讀。tool 次數與 token 由 hook 回報 (agent 可以偽造)，僅供參考。
//!
//! 是 [`Store`] 的子模組 (共用連線)。

use std::collections::BTreeMap;

use rusqlite::params;
use serde::Serialize;

use super::Store;
use crate::error::Result;

/// 每個 Agent 的活動條：每格一個數字
pub const STRIP_NONE: u8 = 0;
pub const STRIP_ACTIVE: u8 = 1;
pub const STRIP_APPROVAL: u8 = 2;
pub const STRIP_FAILURE: u8 = 3;
/// 回傳的 checklist 與指導的筆數上限
const MAX_REVIEWS: usize = 20;
const MAX_GUIDANCE: usize = 20;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Bucket {
    pub done: i64,
    pub failed: i64,
    pub approvals: i64,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct ApprovalStats {
    /// 範圍內送出的請求
    pub requested: i64,
    /// 範圍內已處理 (核准或拒絕)
    pub decided: i64,
    /// 已處理的平均回應時間 (秒)
    pub avg_response_s: Option<i64>,
    /// 範圍內逾期
    pub expired: i64,
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct AgentActivity {
    pub name: String,
    /// Auto 執行的時間 (範圍內的部分，毫秒)
    pub run_ms: i64,
    pub done: i64,
    pub failed: i64,
    pub tools: i64,
    pub tool_failures: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_creation_tokens: i64,
    /// `claude -p` 回合的金額 (USD)
    pub cost_usd: f64,
    /// 每格：0 無、1 有活動、2 送出核准請求、3 tool 失敗 (同一格取最嚴重的)
    pub strip: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Review {
    pub agent: String,
    pub name: String,
    pub repo: String,
    pub items: i64,
    /// 至少有一個 tag 的項目
    pub tagged: i64,
    pub tags: BTreeMap<String, i64>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct GuidanceRow {
    pub from: String,
    pub to: String,
    pub text: String,
    pub created_ms: i64,
    pub delivered: bool,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Dashboard {
    pub from_ms: i64,
    pub bucket_ms: i64,
    pub trend: Vec<Bucket>,
    pub approvals: ApprovalStats,
    pub agents: Vec<AgentActivity>,
    pub reviews: Vec<Review>,
    pub guidance: Vec<GuidanceRow>,
}

fn entry<'a>(agents: &'a mut BTreeMap<String, AgentActivity>, name: &str, n: usize) -> &'a mut AgentActivity {
    agents.entry(name.to_string()).or_insert_with(|| AgentActivity {
        name: name.to_string(),
        strip: vec![STRIP_NONE; n],
        ..Default::default()
    })
}

/// `ts` 落在第幾格 (`[from, from + n * bucket]`，最後一格含右端，即查詢的 `now`；範圍外為 None)
fn bucket_of(ts: i64, from: i64, bucket: i64, n: usize) -> Option<usize> {
    if ts < from || bucket <= 0 {
        return None;
    }
    let i = ((ts - from) / bucket) as usize;
    if i < n {
        Some(i)
    } else if ts - from == bucket * n as i64 {
        Some(n - 1)
    } else {
        None
    }
}

impl Store {
    /// `now` 往前 `span` 毫秒，每格 `bucket` 毫秒
    pub fn dashboard(&self, now: i64, span: i64, bucket: i64) -> Result<Dashboard> {
        let from = now - span;
        let n = (span / bucket.max(1)).max(1) as usize;
        let mut trend = vec![Bucket::default(); n];
        let mut agents: BTreeMap<String, AgentActivity> = BTreeMap::new();
        let mark = |strip: &mut [u8], i: usize, v: u8| strip[i] = strip[i].max(v);
        // `start`..`end` 涵蓋的每一格 (範圍外的部分略過)
        let mark_span = |strip: &mut [u8], start: i64, end: i64, v: u8| {
            let (a, b) = (start.max(from), end.min(now));
            if let (Some(i0), Some(i1)) = (bucket_of(a, from, bucket, n), bucket_of(b, from, bucket, n))
                && a <= b
            {
                for x in &mut strip[i0..=i1] {
                    *x = (*x).max(v);
                }
            }
        };

        // 任務：完成、失敗 (取消不算失敗；與 Task 頁相同)
        let mut stmt = self
            .conn
            .prepare("SELECT status, claimed_by, updated_ms FROM tasks WHERE status IN ('done','failed') AND updated_ms >= ?1")
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map([from], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
            .map_err(|e| self.db(e))?;
        for row in rows {
            let (status, by, ts) = row.map_err(|e| self.db(e))?;
            let Some(i) = bucket_of(ts, from, bucket, n) else {
                continue;
            };
            let done = status == "done";
            if done {
                trend[i].done += 1;
            } else {
                trend[i].failed += 1;
            }
            if let Some(by) = by {
                let a = entry(&mut agents, &by, n);
                if done {
                    a.done += 1;
                } else {
                    a.failed += 1;
                }
            }
        }

        // 核准
        let mut approvals = ApprovalStats::default();
        let mut response_ms = 0i64;
        let mut stmt = self
            .conn
            .prepare(
                "SELECT agent, status, created_ms, decided_ms, expires_ms FROM approvals
                 WHERE created_ms >= ?1 OR decided_ms >= ?1 OR (status = 'expired' AND expires_ms >= ?1)
                    OR status = 'pending'",
            )
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map([from], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })
            .map_err(|e| self.db(e))?;
        for row in rows {
            let (name, status, created, decided, expires) = row.map_err(|e| self.db(e))?;
            if let Some(i) = bucket_of(created, from, bucket, n) {
                approvals.requested += 1;
                trend[i].approvals += 1;
            }
            // 活動條：從送出到決定 (還在等的到現在、逾期的到期限) 都是「等待核准」
            let until = match (status.as_str(), decided) {
                (_, Some(d)) => d,
                ("pending", None) => now,
                _ => expires,
            };
            if until >= from && created <= now {
                let a = entry(&mut agents, &name, n);
                mark_span(&mut a.strip, created, until, STRIP_APPROVAL);
            }
            match (status.as_str(), decided) {
                ("expired", _) if expires >= from && expires <= now => approvals.expired += 1,
                (_, Some(d)) if d >= from => {
                    approvals.decided += 1;
                    response_ms += (d - created).max(0);
                }
                _ => {}
            }
        }
        if approvals.decided > 0 {
            approvals.avg_response_s = Some(response_ms / approvals.decided / 1000);
        }

        // hook 回報的用量
        let mut stmt = self
            .conn
            .prepare(
                "SELECT agent, ts_ms, kind, input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, cost_usd
                 FROM usage WHERE ts_ms >= ?1",
            )
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map([from], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, f64>(7)?,
                ))
            })
            .map_err(|e| self.db(e))?;
        for row in rows {
            let (name, ts, kind, input, output, cache_read, cache_creation, cost) = row.map_err(|e| self.db(e))?;
            let Some(i) = bucket_of(ts, from, bucket, n) else {
                continue;
            };
            let a = entry(&mut agents, &name, n);
            a.input_tokens += input;
            a.output_tokens += output;
            a.cache_read_tokens += cache_read;
            a.cache_creation_tokens += cache_creation;
            a.cost_usd += cost.max(0.0);
            if kind == "cost" {
                // 金額不算活動 (回合本身已由 hook 記錄)
                continue;
            }
            if kind != "turn" {
                a.tools += 1;
            }
            let failed = kind == "tool_failure";
            if failed {
                a.tool_failures += 1;
            }
            mark(&mut a.strip, i, if failed { STRIP_FAILURE } else { STRIP_ACTIVE });
        }

        // Auto 的執行時間 (範圍內的部分)
        let mut stmt = self
            .conn
            .prepare("SELECT agent, started_ms, ended_ms FROM auto_runs WHERE ended_ms IS NULL OR ended_ms >= ?1")
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map([from], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, Option<i64>>(2)?))
            })
            .map_err(|e| self.db(e))?;
        for row in rows {
            let (name, started, ended) = row.map_err(|e| self.db(e))?;
            let ms = ended.unwrap_or(now).min(now) - started.max(from);
            if ms <= 0 {
                continue;
            }
            let a = entry(&mut agents, &name, n);
            a.run_ms += ms;
            // 執行中的時間也是「有活動」(hook 沒有回報時活動條才不會是空的)
            mark_span(&mut a.strip, started, ended.unwrap_or(now), STRIP_ACTIVE);
        }

        Ok(Dashboard {
            from_ms: from,
            bucket_ms: bucket,
            trend,
            approvals,
            agents: agents.into_values().collect(),
            reviews: self.recent_reviews()?,
            guidance: self.recent_guidance(from)?,
        })
    }

    fn recent_reviews(&self) -> Result<Vec<Review>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT c.agent, c.name, c.repo,
                        (SELECT COUNT(*) FROM checklist_items i WHERE i.checklist_id = c.id),
                        (SELECT COUNT(*) FROM checklist_items i WHERE i.checklist_id = c.id AND i.tags != ''),
                        (SELECT group_concat(i.tags, ';') FROM checklist_items i WHERE i.checklist_id = c.id)
                 FROM checklists c ORDER BY c.id DESC LIMIT ?1",
            )
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map([MAX_REVIEWS as i64], |r| {
                let mut tags = BTreeMap::new();
                for t in r.get::<_, Option<String>>(5)?.unwrap_or_default().split([';', ',']) {
                    if !t.is_empty() {
                        *tags.entry(t.to_string()).or_insert(0) += 1;
                    }
                }
                Ok(Review {
                    agent: r.get(0)?,
                    name: r.get(1)?,
                    repo: r.get(2)?,
                    items: r.get(3)?,
                    tagged: r.get(4)?,
                    tags,
                })
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    fn recent_guidance(&self, from: i64) -> Result<Vec<GuidanceRow>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT from_agent, to_agent, text, created_ms, delivered_ms IS NOT NULL FROM guidance
                 WHERE created_ms >= ?1 ORDER BY id DESC LIMIT ?2",
            )
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map(params![from, MAX_GUIDANCE as i64], |r| {
                Ok(GuidanceRow {
                    from: r.get(0)?,
                    to: r.get(1)?,
                    text: r.get(2)?,
                    created_ms: r.get(3)?,
                    delivered: r.get(4)?,
                })
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 10_000_000;
    const SPAN: i64 = 3_600_000;
    const BUCKET: i64 = 300_000;
    const FROM: i64 = NOW - SPAN;

    #[test]
    fn buckets_cover_the_range_including_now() {
        assert_eq!(bucket_of(FROM - 1, FROM, BUCKET, 12), None);
        assert_eq!(bucket_of(FROM, FROM, BUCKET, 12), Some(0));
        assert_eq!(bucket_of(FROM + 299_999, FROM, BUCKET, 12), Some(0));
        assert_eq!(bucket_of(FROM + 300_000, FROM, BUCKET, 12), Some(1));
        assert_eq!(bucket_of(NOW - 1, FROM, BUCKET, 12), Some(11));
        // 查詢當下 (now) 的事件算在最後一格；之後的不算
        assert_eq!(bucket_of(NOW, FROM, BUCKET, 12), Some(11));
        assert_eq!(bucket_of(NOW + 1, FROM, BUCKET, 12), None);
    }

    #[test]
    fn dashboard_counts_exact_values() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::open_at(&t.path().join("tasks.db"), None).unwrap();
        let task = |status: &str, by: &str, ts: i64| {
            s.conn
                .execute(
                    "INSERT INTO tasks (title, body, source, status, claimed_by, created_ms, updated_ms)
                     VALUES ('t', '', 'cli', ?1, ?2, 0, ?3)",
                    params![status, by, ts],
                )
                .unwrap();
        };
        task("done", "a", FROM);
        task("failed", "a", FROM + 299_999);
        task("done", "b", NOW - 1);
        task("done", "a", FROM - 1); // 範圍外
        task("cancelled", "a", FROM + 10); // 取消不算
        let approval = |agent: &str, status: &str, created: i64, decided: Option<i64>, expires: i64| {
            s.conn
                .execute(
                    "INSERT INTO approvals (task_id, agent, action, payload_hash, summary, status, created_ms, decided_ms, expires_ms)
                     VALUES (1, ?1, 'push', 'h', 's', ?2, ?3, ?4, ?5)",
                    params![agent, status, created, decided, expires],
                )
                .unwrap();
        };
        approval("a", "approved", FROM + 600_000, Some(FROM + 660_000), NOW + 1);
        approval("b", "denied", FROM + 900_000, Some(FROM + 1_020_000), NOW + 1);
        approval("c", "expired", FROM - 1_000, None, FROM + 10);
        // 範圍前送出、還在等：整段都是等待核准，但不算範圍內的請求
        approval("d", "pending", FROM - 500_000, None, NOW + 1);
        let usage = |agent: &str, ts: i64, kind: &str, input: i64, output: i64| {
            s.conn
                .execute(
                    "INSERT INTO usage (ts_ms, agent, session, kind, input_tokens, output_tokens) VALUES (?1, ?2, 's', ?3, ?4, ?5)",
                    params![ts, agent, kind, input, output],
                )
                .unwrap();
        };
        usage("a", FROM + 650_000, "tool", 10, 5);
        usage("a", FROM + 950_000, "tool_failure", 0, 0);
        usage("a", FROM + 960_000, "turn", 100, 20);
        usage("a", FROM - 5, "tool", 1000, 1000); // 範圍外
        let run = |agent: &str, started: i64, ended: Option<i64>| {
            s.conn
                .execute(
                    "INSERT INTO auto_runs (agent, task_id, session, started_ms, ended_ms, slot) VALUES (?1, 1, 's', ?2, ?3, 1)",
                    params![agent, started, ended],
                )
                .unwrap();
        };
        run("a", FROM - 100_000, Some(FROM + 200_000));
        run("b", NOW - 50_000, None);
        run("a", FROM - 9_000, Some(FROM - 1)); // 範圍外

        let d = s.dashboard(NOW, SPAN, BUCKET).unwrap();
        assert_eq!(d.from_ms, FROM);
        assert_eq!(d.trend.len(), 12);
        let b = |done, failed, approvals| Bucket {
            done,
            failed,
            approvals,
        };
        let mut want = vec![b(0, 0, 0); 12];
        want[0] = b(1, 1, 0);
        want[2] = b(0, 0, 1);
        want[3] = b(0, 0, 1);
        want[11] = b(1, 0, 0);
        assert_eq!(d.trend, want);
        assert_eq!(
            d.approvals,
            ApprovalStats {
                requested: 2,
                decided: 2,
                avg_response_s: Some(90),
                expired: 1,
            }
        );
        let names: Vec<_> = d.agents.iter().map(|a| a.name.as_str()).collect();
        // c、d 只有範圍前送出的核准：不算請求，但等待的期間標在活動條
        assert_eq!(names, ["a", "b", "c", "d"]);
        let mut strip_a = vec![0; 12];
        strip_a[0] = STRIP_ACTIVE; // Auto 執行 (FROM − 100 秒 .. FROM + 200 秒)
        strip_a[2] = STRIP_APPROVAL;
        strip_a[3] = STRIP_FAILURE;
        assert_eq!(
            d.agents[0],
            AgentActivity {
                name: "a".into(),
                run_ms: 200_000,
                done: 1,
                failed: 1,
                tools: 2,
                tool_failures: 1,
                input_tokens: 110,
                output_tokens: 25,
                cache_read_tokens: 0,
                cache_creation_tokens: 0,
                cost_usd: 0.0,
                strip: strip_a,
            }
        );
        let mut strip_b = vec![0; 12];
        strip_b[3] = STRIP_APPROVAL;
        strip_b[11] = STRIP_ACTIVE; // 執行中的 Auto
        assert_eq!(d.agents[1].run_ms, 50_000);
        assert_eq!(d.agents[1].done, 1);
        assert_eq!(d.agents[1].strip, strip_b);
        let mut strip_c = vec![0; 12];
        strip_c[0] = STRIP_APPROVAL; // 等到 FROM + 10 毫秒逾期
        assert_eq!((d.agents[2].strip.clone(), d.agents[2].run_ms), (strip_c, 0));
        assert_eq!(d.agents[3].strip, vec![STRIP_APPROVAL; 12]);
    }
}

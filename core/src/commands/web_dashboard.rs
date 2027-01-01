//! WebUI 總覽：`quota.get`、`dashboard.get`、`decoy.ack`

use serde_json::Value;
use serde_json::json;
use uran_web_proto::Username;
use uran_web_proto::admin::Range;
use uran_web_proto::agents::ByName;
use uran_web_proto::dashboard::{
    AgentActivity, AgentMeta, AgentRepoView, ApprovalStats, DashboardView, DecoyLockView, EnvIp, GitlabCounts,
    GitlabEvent, QuotaView, QuotaWindowView, ReviewView, SecurityEvent, TrendBucket,
};

use super::web::{Masker, OpResult, audit_first, internal, to_value};
use super::{Context, decoy};
use crate::tasks::Store;
use crate::{quota, time};

/// Agent 寫的文字 (指導) 的顯示上限
const TEXT_CHARS: usize = 300;
/// 名稱類欄位的上限
const NAME_CHARS: usize = 100;
/// 安全事件與 GitLab 操作回傳的筆數上限、安全事件往回看的天數
const MAX_SECURITY: usize = 100;
const MAX_GITLAB: usize = 200;
const SECURITY_DAYS: u16 = 7;
/// agent repo 的比對內容與大小，整個清單最多等多久
const REPO_BUDGET: std::time::Duration = std::time::Duration::from_secs(3);

/// GitLab tool → 總覽的類型；留言、回覆與連結 repo 依對象或任務的來源 (`kind`：mr、issue) 歸類
fn gitlab_kind(op: &str, kind: &str) -> &'static str {
    match op {
        "push" => "push",
        "clone" | "checkout" | "fetch_repo" | "fetch_discussion" => "pull",
        "read_issue" | "list_issues" | "issue_update" => "issue",
        "create_mr"
        | "review"
        | "mr_update"
        | "read_mr"
        | "list_mrs"
        | "read_threads"
        | "resolve_thread"
        | "mr_versions"
        | "merge_mr"
        | "read_reports"
        | "run_pipeline"
        | "request_related_mrs" => "mr",
        "comment" | "comment_on" | "read_images" | "label_on" | "propose_reply" | "link_repo" => match kind {
            "mr" => "mr",
            "issue" => "issue",
            _ => "other",
        },
        _ => "other",
    }
}

/// 主機稽核整理出的總覽資料
#[derive(Debug, Default)]
pub(super) struct AuditEvents {
    pub security: Vec<SecurityEvent>,
    pub gitlab: Vec<GitlabEvent>,
    pub counts: GitlabCounts,
    pub polled: Option<u64>,
}

/// 主機稽核的行 (新到舊) → 安全事件 (最近 7 天)、GitLab 操作 (`from_ms` 之後；數量在截斷前計)、
/// 最後一次 GitLab API 呼叫的時間。稽核中 agent 寫的欄位 (名稱、專案、原因) 經遮蔽並截斷；格式不對的行略過
pub(super) fn audit_events(lines: &[String], mask: &Masker, now_ms: i64, from_ms: i64) -> AuditEvents {
    let since = now_ms - i64::from(SECURITY_DAYS) * time::DAY_MS;
    let mut out = AuditEvents::default();
    for line in lines {
        let Ok(Value::Object(o)) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let s = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or_default();
        let Some(ts) = time::parse_rfc3339(s("ts")).filter(|t| *t >= since && *t <= now_ms) else {
            continue;
        };
        let name = |v: &str| mask.text(v, NAME_CHARS);
        let security = &mut out.security;
        let mut push = |kind: &str, target: String, action: &str, environment: String, detail: String| {
            if security.len() < MAX_SECURITY {
                security.push(SecurityEvent {
                    ts_ms: u64_of(ts),
                    kind: kind.to_string(),
                    target,
                    action: action.to_string(),
                    environment,
                    detail,
                });
            }
        };
        match s("event") {
            "decoy" => match s("action") {
                // 停止失敗 (stopped: false) 時不顯示成已停止
                "stopped" => push(
                    "decoy",
                    name(&format!("{}: {}", s("environment"), s("path"))),
                    if o.get("stopped") == Some(&Value::Bool(false)) {
                        "stop_failed"
                    } else {
                        "stopped"
                    },
                    name(s("environment")),
                    String::new(),
                ),
                "watch_failed" => push(
                    "watch_failed",
                    name(s("environment")),
                    "unwatched",
                    name(s("environment")),
                    mask.text(s("reason"), TEXT_CHARS),
                ),
                _ => {}
            },
            // 秘密已推上 GitLab (oberon 的結果異常)：要換掉
            "push_secret_pushed" => push(
                "secret",
                name(&format!("{} push {}", s("agent"), s("project"))),
                "pushed",
                String::new(),
                String::new(),
            ),
            // key 形狀照常 push (gitlab.push_key_shapes = notify)；已設定的秘密經核准或 gitlab.push_secrets = notify 照推：列為通知
            "push_key_shape" | "push_secret_allowed" => push(
                "secret",
                name(&format!("{} push {}", s("agent"), s("project"))),
                "notified",
                String::new(),
                String::new(),
            ),
            "web_login_failed" => push(
                "login_failed",
                name(s("user")),
                "refused",
                String::new(),
                o.get("failures")
                    .and_then(Value::as_u64)
                    .map(|n| n.to_string())
                    .unwrap_or_default(),
            ),
            // 超過每分鐘上限後的失敗不再逐筆記，每分鐘一筆
            "web_login_failed_suppressed" => push(
                "login_failed",
                name(s("user")),
                "suppressed",
                String::new(),
                String::new(),
            ),
            "gitlab" => {
                let (op, result) = (s("op"), s("result"));
                let project = match o.get("project") {
                    Some(Value::String(p)) => name(p),
                    Some(Value::Number(n)) => n.to_string(),
                    _ => String::new(),
                };
                if result == "error"
                    && (s("reason") == super::daemon::SECRET_REFUSAL
                        || s("reason").starts_with(super::daemon::PUSH_SECRET_REFUSAL))
                {
                    push(
                        "secret",
                        name(&format!("{} {op} {project}", s("agent"))),
                        "blocked",
                        String::new(),
                        String::new(),
                    );
                }
                if ts >= from_ms {
                    let kind = gitlab_kind(op, s("kind"));
                    let c = &mut out.counts;
                    *match kind {
                        "issue" => &mut c.issue,
                        "mr" => &mut c.mr,
                        "push" => &mut c.push,
                        "pull" => &mut c.pull,
                        _ => &mut c.other,
                    } += 1;
                    if out.gitlab.len() < MAX_GITLAB {
                        let result = match result {
                            "ok" | "pending" | "error" => result,
                            _ => "error",
                        };
                        out.gitlab.push(GitlabEvent {
                            ts_ms: u64_of(ts),
                            kind: kind.to_string(),
                            op: name(op),
                            project,
                            agent: name(s("agent")),
                            result: result.to_string(),
                            iid: o.get("iid").and_then(Value::as_u64),
                            detail: name(s("detail")),
                            reason: if result == "error" {
                                mask.text(s("reason"), TEXT_CHARS)
                            } else {
                                String::new()
                            },
                            source: match s("kind") {
                                k @ ("mr" | "issue" | "repo") => k.to_string(),
                                _ => String::new(),
                            },
                        });
                    }
                }
            }
            "gitlab_api" if out.polled.is_none() => out.polled = Some(u64_of(ts)),
            _ => {}
        }
    }
    out
}

fn u32_of(n: i64) -> u32 {
    u32::try_from(n.max(0)).unwrap_or(u32::MAX)
}

fn u64_of(n: i64) -> u64 {
    n.max(0) as u64
}

fn window(w: &quota::Window) -> QuotaWindowView {
    QuotaWindowView {
        used: w.used_percentage.clamp(0.0, 100.0).round() as u16,
        resets_at: w.resets_at,
    }
}

pub(super) fn quota_get(ctx: &Context, mask: &Masker) -> OpResult {
    let v = quota::load(&ctx.home).map_or_else(QuotaView::default, |s| QuotaView {
        agent: Some(mask.text(&s.agent, NAME_CHARS)),
        updated: Some(s.updated),
        five_hour: s.report.five_hour.as_ref().map(window),
        seven_day: s.report.seven_day.as_ref().map(window),
    });
    to_value(v)
}

pub(super) fn dashboard_get(ctx: &Context, store: &Store, mask: &Masker, range: Range) -> OpResult {
    let (span, bucket) = range.span_ms();
    // 過期的核准先標記 (過期數不必等其他 op 觸發)
    let _ = store.expire();
    let d = store.dashboard(time::now_ms(), span, bucket).map_err(internal)?;
    let name = |s: &str| mask.text(s, NAME_CHARS);
    let decoys = decoy::locks(&ctx.home).ok().map(|l| {
        l.into_iter()
            .map(|(env, x)| DecoyLockView {
                environment: name(&env),
                path: name(&x.path),
                events: x.events.iter().map(|e| name(e)).collect(),
                at: name(&x.at),
            })
            .collect()
    });
    let cfg = crate::config::Config::load_readonly(&ctx.home).unwrap_or_else(|_| ctx.cfg.clone());
    let registered = store.repos(None).map_err(internal)?;
    let agent_meta = cfg
        .agents
        .iter()
        .map(|(n, a)| AgentMeta {
            name: name(n),
            environment: name(&a.environment),
            model: a.model.as_deref().map(name),
            repos: registered.iter().filter(|r| &r.agent == n).count() as u32,
        })
        .collect();
    let env_ips = crate::agents::environment_names(&cfg.environments)
        .into_iter()
        .filter_map(|e| {
            crate::agents::ip_of(&cfg.environments, &e).map(|ip| EnvIp {
                environment: name(&e),
                ip,
            })
        })
        .collect();
    // 狀態：只在主機上讀 .git 的 ref、reflog、index (不執行 git)；workspace 讀不到時為 unknown。
    // 比對內容與大小在背景計算：整個清單最多等 REPO_BUDGET，之後用上一次的結果 (repo 多時總覽不逾時)
    let workspace = super::agent::workspace_path(&cfg).ok();
    let until = std::time::Instant::now() + REPO_BUDGET;
    let left = || until.saturating_duration_since(std::time::Instant::now());
    // 檔案在虛擬機的 Agent：主機讀不到，由容器回報 (第一次為不明，之後用上一次的結果)
    let placed = crate::vm_files::placement(&ctx.home).unwrap_or_default();
    let in_vm: std::collections::BTreeMap<&str, _> = placed
        .keys()
        .filter_map(|a| {
            let paths: Vec<String> = registered
                .iter()
                .filter(|r| &r.agent == a)
                .map(|r| r.path.clone())
                .collect();
            (!paths.is_empty()).then(|| (a.as_str(), super::vm_files::repo_states(ctx, a, paths)))
        })
        .collect();
    let repos = registered
        .iter()
        .map(|r| {
            if let Some(there) = in_vm.get(r.agent.as_str()) {
                let s = there.get(&r.path).cloned().unwrap_or_default();
                return AgentRepoView {
                    agent: name(&r.agent),
                    path: mask.text(&r.path, 300),
                    project: name(&r.project_path),
                    created_ms: time::parse_rfc3339(&r.created).map_or(0, u64_of),
                    state: match s.push.as_str() {
                        p @ ("synced" | "diverged" | "no_remote" | "detached") => p.to_string(),
                        _ => "unknown".into(),
                    },
                    ahead: s.ahead,
                    dirty: s.dirty,
                    index_only: false,
                    updated_ms: s.updated_ms,
                    bytes: s.bytes,
                };
            }
            let st = workspace
                .as_deref()
                .map(|w| crate::repo_state::status(w, &r.agent, &r.path, left()));
            AgentRepoView {
                agent: name(&r.agent),
                path: mask.text(&r.path, 300),
                project: name(&r.project_path),
                created_ms: time::parse_rfc3339(&r.created).map_or(0, u64_of),
                state: st
                    .map_or(crate::repo_state::PushState::Unknown, |s| s.push)
                    .as_str()
                    .to_string(),
                ahead: st.and_then(|s| s.ahead),
                dirty: st.and_then(|s| s.dirty).map(|d| d != crate::repo_state::Dirty::Clean),
                index_only: st.and_then(|s| s.dirty) == Some(crate::repo_state::Dirty::IndexOnly),
                updated_ms: st.and_then(|s| s.updated_ms),
                bytes: workspace
                    .as_deref()
                    .and_then(|w| crate::repo_state::repo_size(w, &r.agent, &r.path, left())),
            }
        })
        .collect();
    let now = time::now_ms();
    // 稽核讀不到時不擋整個總覽：這兩個清單為空，並標示讀不到 (不看起來像沒有事件)
    let lines = super::web::host_lines(ctx, SECURITY_DAYS);
    let audit_error = lines.is_err();
    let lines = lines.unwrap_or_default();
    let ev = audit_events(&lines, mask, now, d.from_ms);
    let system = crate::trend::load(&ctx.home, d.from_ms, d.bucket_ms, d.trend.len());
    to_value(DashboardView {
        agent_meta,
        env_ips,
        audit_error,
        security: ev.security,
        gitlab: ev.gitlab,
        gitlab_counts: ev.counts,
        gitlab_polled_ms: ev.polled,
        repos,
        system,
        from_ms: u64_of(d.from_ms),
        bucket_ms: u64_of(d.bucket_ms),
        trend: d
            .trend
            .iter()
            .map(|b| TrendBucket {
                done: u32_of(b.done),
                failed: u32_of(b.failed),
                approvals: u32_of(b.approvals),
            })
            .collect(),
        approvals: ApprovalStats {
            requested: u32_of(d.approvals.requested),
            decided: u32_of(d.approvals.decided),
            avg_response_s: d.approvals.avg_response_s.map(u64_of),
            expired: u32_of(d.approvals.expired),
        },
        agents: d
            .agents
            .into_iter()
            .map(|a| AgentActivity {
                name: name(&a.name),
                run_ms: u64_of(a.run_ms),
                done: u32_of(a.done),
                failed: u32_of(a.failed),
                tools: u64_of(a.tools),
                tool_failures: u64_of(a.tool_failures),
                input_tokens: u64_of(a.input_tokens),
                output_tokens: u64_of(a.output_tokens),
                cache_read_tokens: u64_of(a.cache_read_tokens),
                cache_creation_tokens: u64_of(a.cache_creation_tokens),
                cost_micro_usd: crate::tasks::micro_usd(a.cost_usd),
                strip: a.strip,
            })
            .collect(),
        reviews: d
            .reviews
            .into_iter()
            .map(|r| ReviewView {
                agent: name(&r.agent),
                name: name(&r.name),
                repo: name(&r.repo),
                items: u32_of(r.items),
                tagged: u32_of(r.tagged),
                tags: r.tags.into_iter().map(|(k, v)| (name(&k), u32_of(v))).collect(),
            })
            .collect(),
        decoys,
    })
}

/// 解除鎖 (放寬)：先寫稽核，寫不進去就不解除 (fail closed)
pub(super) fn decoy_ack(ctx: &Context, actor: &Username, a: &ByName) -> OpResult {
    let env = a.name.as_str();
    let locks = decoy::locks(&ctx.home).map_err(internal)?;
    let Some(x) = locks.get(env) else {
        return Err(format!("environment {env} is not locked"));
    };
    audit_first(
        ctx,
        "decoy",
        Some(actor),
        json!({"environment": env, "action": "ack", "path": x.path}),
    )?;
    decoy::ack(&ctx.home, env).map_err(internal)?;
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// push 被秘密掃描擋下 (錯誤以 PUSH_SECRET_REFUSAL 開頭，後面是位置) 也是安全事件；只是相似的錯誤不算
    #[test]
    fn push_secret_refusals_are_security_events() {
        let now = time::parse_rfc3339("2026-12-07T12:00:00Z").unwrap();
        let mask = Masker::new(&[]);
        let line = |reason: &str| {
            json!({"ts": time::rfc3339(now - 1_000), "event": "gitlab", "agent": "main", "op": "push",
                "project": "g/p", "result": "error", "reason": reason})
            .to_string()
        };
        let refused = format!(
            "{}. Nothing was pushed. ... - a.rs:3 (final changes): a configured secret",
            super::super::daemon::PUSH_SECRET_REFUSAL
        );
        let ev = audit_events(&[line(&refused)], &mask, now, now - 3_600_000);
        assert_eq!(ev.security.len(), 1);
        assert_eq!(
            (ev.security[0].kind.as_str(), ev.security[0].action.as_str()),
            ("secret", "blocked")
        );
        // key 形狀只通知、秘密已推送 (主機稽核)
        let host = |event: &str| {
            json!({"ts": time::rfc3339(now - 1_000), "event": event, "agent": "main", "project": "g/p",
                "branch": "b", "hits": []})
            .to_string()
        };
        let ev = audit_events(
            &[host("push_key_shape"), host("push_secret_pushed")],
            &mask,
            now,
            now - 3_600_000,
        );
        let got: Vec<_> = ev
            .security
            .iter()
            .map(|e| (e.kind.as_str(), e.action.as_str()))
            .collect();
        assert!(
            got.contains(&("secret", "notified")) && got.contains(&("secret", "pushed")),
            "{got:?}"
        );
        let ev = audit_events(
            &[line("not a fast-forward of the existing branch")],
            &mask,
            now,
            now - 3_600_000,
        );
        assert!(ev.security.is_empty());
    }

    /// 登入失敗超過每分鐘上限：之後只有「已抑制」的紀錄，總覽仍看得到
    #[test]
    fn suppressed_login_failures_are_security_events() {
        let now = time::parse_rfc3339("2026-12-07T12:00:00Z").unwrap();
        let line = json!({"ts": time::rfc3339(now - 1_000), "event": "web_login_failed_suppressed",
            "per_minute": 20, "user": "uran"});
        let ev = audit_events(&[line.to_string()], &Masker::new(&[]), now, now);
        let got: Vec<_> = ev.security.iter().map(|e| (&*e.kind, &*e.target, &*e.action)).collect();
        assert_eq!(got, [("login_failed", "uran", "suppressed")]);
    }

    /// 主機稽核 → 安全事件與 GitLab 操作：類型對應、時間範圍、遮蔽、筆數上限；格式不對與不認得的行略過
    #[test]
    fn audit_lines_become_security_and_gitlab_events() {
        let now = time::parse_rfc3339("2026-12-07T12:00:00Z").unwrap();
        let hour = now - 3_600_000;
        let at = |ms: i64| time::rfc3339(ms);
        let mask = Masker::new(&["topsecretvalue".to_string()]);
        let lines: Vec<String> = [
            // 新到舊
            json!({"ts": at(now - 1_000), "event": "gitlab_api", "method": "GET", "path": "/api/v4/x"}),
            json!({"ts": at(now - 2_000), "event": "gitlab", "agent": "main", "op": "push", "project": "team/app",
                   "result": "error", "reason": super::super::daemon::SECRET_REFUSAL}),
            json!({"ts": at(now - 3_000), "event": "gitlab", "agent": "rev", "op": "read_issue", "project": 7, "result": "ok", "iid": 88}),
            json!({"ts": at(now - 3_500), "event": "gitlab", "agent": "rev", "op": "comment", "project": "g/p", "result": "ok", "kind": "mr", "iid": 34, "detail": "approve"}),
            json!({"ts": at(now - 4_000), "event": "gitlab", "agent": "rev", "op": "checkout", "project": "topsecretvalue/x", "result": "pending"}),
            json!({"ts": at(now - 5_000), "event": "gitlab", "agent": "rev", "op": "something_new", "project": null, "result": "weird"}),
            json!({"ts": at(now - 6_000), "event": "decoy", "environment": "web", "path": "/opt/backup/.env", "action": "stopped", "stopped": true}),
            json!({"ts": at(now - 6_500), "event": "decoy", "environment": "db", "path": "/srv/.aws/credentials", "action": "stopped", "stopped": false}),
            json!({"ts": at(now - 7_000), "event": "decoy", "environment": "web", "action": "ack", "path": "/opt/backup/.env"}),
            json!({"ts": at(now - 8_000), "event": "decoy", "environment": "api", "action": "watch_failed", "reason": "no \u{202e}python"}),
            json!({"ts": at(now - 9_000), "event": "web_login_failed", "user": "mallory", "failures": 3}),
            json!({"ts": at(now - 10_000), "event": "web_view", "path": "/"}),
            // 範圍 (1 小時) 之前的 GitLab 操作不列；7 天內的安全事件仍列
            json!({"ts": at(hour - 1), "event": "gitlab", "agent": "old", "op": "push", "project": "g/p", "result": "ok"}),
            json!({"ts": at(now - 6 * time::DAY_MS), "event": "web_login_failed", "user": "eve"}),
            // 7 天以前、未來的時間、沒有時間：都不列
            json!({"ts": at(now - 8 * time::DAY_MS), "event": "web_login_failed", "user": "ancient"}),
            json!({"ts": at(now + 60_000), "event": "web_login_failed", "user": "future"}),
            json!({"event": "web_login_failed", "user": "no-ts"}),
            json!({"ts": at(now - 20_000), "event": "gitlab_api", "method": "GET", "path": "/older"}),
        ]
        .iter()
        .map(Value::to_string)
        .chain(["not json".to_string(), "[]".to_string()])
        .collect();
        let ev = audit_events(&lines, &mask, now, hour);
        let (security, gitlab, polled) = (&ev.security, &ev.gitlab, ev.polled);
        let sec: Vec<(&str, &str, &str, &str, &str)> = security
            .iter()
            .map(|e| {
                (
                    e.kind.as_str(),
                    e.target.as_str(),
                    e.action.as_str(),
                    e.environment.as_str(),
                    e.detail.as_str(),
                )
            })
            .collect();
        assert_eq!(
            sec,
            [
                ("secret", "main push team/app", "blocked", "", ""),
                ("decoy", "web: /opt/backup/.env", "stopped", "web", ""),
                // 停止失敗：不顯示成已停止
                ("decoy", "db: /srv/.aws/credentials", "stop_failed", "db", ""),
                // 原因放 detail (畫面以 tooltip 顯示)
                ("watch_failed", "api", "unwatched", "api", "no \u{fffd}python"),
                ("login_failed", "mallory", "refused", "", "3"),
                ("login_failed", "eve", "refused", "", ""),
            ]
        );
        assert_eq!(security[0].ts_ms, (now - 2_000) as u64);
        let gl: Vec<(&str, &str, &str, &str, &str)> = gitlab
            .iter()
            .map(|e| {
                (
                    e.kind.as_str(),
                    e.op.as_str(),
                    e.project.as_str(),
                    e.agent.as_str(),
                    e.result.as_str(),
                )
            })
            .collect();
        assert_eq!(gl.len(), 5, "{gl:?}");
        assert_eq!(gl[0], ("push", "push", "team/app", "main", "error"));
        assert_eq!(gitlab[0].reason, "refused: it looks like it contains a secret");
        assert_eq!(gl[1], ("issue", "read_issue", "7", "rev", "ok"));
        assert_eq!((gitlab[1].iid, gitlab[1].reason.as_str()), (Some(88), ""));
        // 留言依任務的來源歸 MR，帶編號與動作
        assert_eq!(gl[2], ("mr", "comment", "g/p", "rev", "ok"));
        assert_eq!((gitlab[2].iid, gitlab[2].detail.as_str()), (Some(34), "approve"));
        // 任務的來源 (前端依它選 ! 或 #)；沒有任務時為空字串
        assert_eq!((gitlab[2].source.as_str(), gitlab[1].source.as_str()), ("mr", ""));
        assert_eq!((gl[3].0, gl[3].4), ("pull", "pending"));
        assert!(!gl[3].2.contains("topsecretvalue"), "{:?}", gl[3]);
        assert_eq!(gl[4], ("other", "something_new", "", "rev", "error"));
        assert_eq!(
            ev.counts,
            GitlabCounts {
                issue: 1,
                mr: 1,
                push: 1,
                pull: 1,
                other: 1
            }
        );
        assert_eq!(polled, Some((now - 1_000) as u64), "the latest API call");
        // 上限
        let many: Vec<String> = (0..300)
            .map(|i| {
                json!({"ts": at(now - i), "event": "gitlab", "agent": "a", "op": "push", "project": "p",
                "result": "error", "reason": "refused: it looks like it contains a secret"})
                .to_string()
            })
            .collect();
        let ev = audit_events(&many, &mask, now, hour);
        assert_eq!((ev.security.len(), ev.gitlab.len()), (MAX_SECURITY, MAX_GITLAB));
        // 數量在截斷前計
        assert_eq!(ev.counts.push, 300);
    }

    #[test]
    fn gitlab_ops_map_to_dashboard_kinds() {
        for (op, kind) in [
            ("push", "push"),
            ("clone", "pull"),
            ("checkout", "pull"),
            ("read_issue", "issue"),
            ("issue_update", "issue"),
            ("create_mr", "mr"),
            ("review", "mr"),
            ("fetch_repo", "pull"),
            ("list_mrs", "mr"),
            ("list_issues", "issue"),
            ("PUSH", "other"),
            ("", "other"),
        ] {
            assert_eq!(gitlab_kind(op, ""), kind, "{op}");
        }
        // 留言、連結 repo：依任務的來源
        assert_eq!(gitlab_kind("comment", "mr"), "mr");
        assert_eq!(gitlab_kind("comment", "issue"), "issue");
        assert_eq!(gitlab_kind("link_repo", "issue"), "issue");
        assert_eq!(gitlab_kind("comment_on", "mr"), "mr");
        assert_eq!(gitlab_kind("comment_on", "issue"), "issue");
        assert_eq!(gitlab_kind("label_on", "mr"), "mr");
        assert_eq!(gitlab_kind("label_on", "issue"), "issue");
        assert_eq!(gitlab_kind("propose_reply", "mr"), "mr");
        assert_eq!(gitlab_kind("propose_reply", "issue"), "issue");
        assert_eq!(gitlab_kind("comment", "repo"), "other");
        assert_eq!(gitlab_kind("comment", ""), "other");
        assert_eq!(gitlab_kind("search_code", "mr"), "other");
    }
}

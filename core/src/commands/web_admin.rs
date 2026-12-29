//! WebUI 的稽核頁 (主機稽核篩選、Prospero 逐筆與摘要)、待辦的提醒、任務詳情、auto、套件學習模式、
//! WebUI 自身的稽核事件 (docs/web/README.md)。op 已由 `uran-web-proto` 驗證過型別；這裡再套用 core 的規則，
//! 寫入類一律先寫主機稽核 (寫不進去就拒絕)；回給 titania 的文字一律經 [`Masker`]。

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use uran_web_proto::Username;
use uran_web_proto::admin::{
    AuditSummary, Category, HostQuery, LearnApply, LearnView, LogoutReason, Origin, PendingItem, Record, RecordPage,
    RecordQuery, SessionLogout, TaskDetail, TaskEvent, WebSuppressed, WebView,
};
use uran_web_proto::wire::{self, PackageEntry};

use super::web::{
    Masker, OpResult, apply_settings, audit_first, fresh, host_entry, host_lines, id_i64, internal, load_cfg, paginate,
    task_view_in, to_value, write_lock,
};
use super::{Context, learn, policy, services};
use crate::cli::Service;
use crate::error::Error;
use crate::tasks::Store;
use crate::{process, proposals, secrets, time};

/// Prospero 報表容器的時間上限 (titania 等待寫入類與報表 90 秒)
const REPORT_TIMEOUT: Duration = Duration::from_secs(60);
/// 任務詳情的事件上限
const MAX_TASK_EVENTS: usize = 500;

fn safe(e: Error) -> String {
    crate::sanitize::terminal_safe(&e.0)
}

// ---------------------------------------------------------------- 主機稽核

/// 事件的類別：登入 (`web_login*`、`web_logout`、登入登出的「已抑制」)、查看 (`web_view*`)、其他都是變更
pub fn category_of(event: &str) -> Category {
    match event {
        "web_login"
        | "web_logout"
        | "web_login_failed"
        | "web_login_failed_suppressed"
        | "web_session_suppressed"
        | "web_events_suppressed" => Category::Logins,
        "web_view" | "web_view_suppressed" => Category::Views,
        "gitlab" | "gitlab_api" | "gitlab_api_dropped" | "github_api" | "github_api_dropped" => Category::Gitlab,
        _ => Category::Changes,
    }
}

/// 來源：`via` 為 `web`、`host` (另一台主機的 WebUI)、`console` (手機遙控台) 或 `web_*` 事件為 WebUI；`via` 為 `agent`、`mcp` (agent 自己做的)、`daemon`，或 actor 不是 `user` 的任務轉換 (agent、auto、GitLab) 為 daemon；其他為 CLI
pub fn origin_of(obj: &serde_json::Map<String, Value>) -> Origin {
    let s = |k: &str| obj.get(k).and_then(Value::as_str).unwrap_or_default();
    if matches!(s("via"), "web" | "host" | "console") || s("event").starts_with("web_") {
        Origin::Web
    } else if matches!(s("via"), "agent" | "mcp" | "daemon")
        || (s("event") == "task" && s("actor") != "user")
        || category_of(s("event")) == Category::Gitlab
    {
        Origin::Daemon
    } else {
        Origin::Cli
    }
}

pub fn host_matches(obj: &serde_json::Map<String, Value>, q: &HostQuery) -> bool {
    let event = obj.get("event").and_then(Value::as_str).unwrap_or_default();
    let cat = category_of(event);
    let cat_ok = match q.category {
        Category::All => true,
        Category::Main => matches!(cat, Category::Changes | Category::Logins),
        c => c == cat,
    };
    let origin_ok = q.origin == Origin::All || origin_of(obj) == q.origin;
    let event_ok = q.event.as_str().is_empty() || event == q.event.as_str();
    cat_ok && origin_ok && event_ok
}

pub(super) fn audit_host(ctx: &Context, mask: &Masker, q: &HostQuery) -> OpResult {
    let since = time::now_ms() - i64::from(q.days) * time::DAY_MS;
    let lines = host_lines(ctx, q.days)?;
    let entries = lines
        .iter()
        .filter(|l| match serde_json::from_str::<Value>(l) {
            Ok(Value::Object(m)) => host_matches(&m, q),
            _ => false,
        })
        .filter_map(|l| host_entry(l, mask))
        .filter(|e| time::parse_rfc3339(&e.ts).is_some_and(|ts| ts >= since));
    to_value(paginate(entries, q.q.as_str(), q.page, q.size))
}

// ---------------------------------------------------------------- Prospero

/// `audit-report` 容器執行 `prospero records` (唯讀、無網路)。參數全部來自已驗證的型別。
/// Masker 的秘密經 stdin 交給 prospero：關鍵字、agent 的比對與 `total` 都在遮蔽後的資料上計算
/// (不能以關鍵字逐字探測秘密)；回來的欄位這裡再遮蔽一次。
fn prospero(ctx: &Context, mask: &Masker, args: &[String]) -> std::result::Result<Value, String> {
    if ctx.engine.get().is_none() {
        return Err("the container engine is not available yet".into());
    }
    let mut all = vec!["records".to_string()];
    all.extend_from_slice(args);
    all.push("--secrets-stdin".into());
    let out = super::audit::capture_report(
        ctx,
        Some("/prospero"),
        &all,
        Some(mask.secrets_line().as_bytes()),
        REPORT_TIMEOUT,
        process::MAX_OUTPUT,
    )
    .ok_or("the audit report failed")?;
    serde_json::from_slice(&out).map_err(|_| "the audit report returned an unexpected result".to_string())
}

/// `prospero records` 的參數 (固定的旗標 + 已驗證的值)
pub fn record_args(q: &RecordQuery) -> std::result::Result<Vec<String>, String> {
    if !q.agent.as_str().is_empty() && !q.kind.has_agent() {
        return Err("hosts and packages cannot be filtered by agent".into());
    }
    if !q.outcome.of(q.kind) {
        return Err("these records do not have this outcome".into());
    }
    let mut a: Vec<String> = [
        "--kind",
        q.kind.name(),
        "--days",
        &q.days.to_string(),
        "--page",
        &q.page.to_string(),
        "--size",
        &q.size.to_string(),
        "--q",
        q.q.as_str(),
    ]
    .map(String::from)
    .to_vec();
    if !q.agent.as_str().is_empty() {
        a.extend(["--agent".to_string(), q.agent.as_str().to_string()]);
    }
    if let Some(o) = q.outcome.flag() {
        a.extend(["--outcome".to_string(), o.to_string()]);
    }
    Ok(a)
}

/// Prospero 的一頁 → 固定結構 (遮蔽、清除控制字元、截斷)；格式不符的項目略過
pub fn record_page(v: &Value, mask: &Masker) -> RecordPage {
    let s = |e: &Value, k: &str, max: usize| mask.text(e.get(k).and_then(Value::as_str).unwrap_or_default(), max);
    let entries = v
        .get("entries")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .take(100)
        .filter_map(|e| {
            Some(Record {
                ts: time::rfc3339(e.get("ms")?.as_i64()?),
                agent: s(e, "agent", 64),
                name: s(e, "name", 300),
                group: s(e, "group", 32),
                detail: s(e, "detail", 1000),
                outcome: s(e, "outcome", 120),
            })
        })
        .collect();
    RecordPage {
        entries,
        total: v.get("total").and_then(Value::as_u64).unwrap_or(0),
    }
}

pub(super) fn audit_records(ctx: &Context, mask: &Masker, q: &RecordQuery) -> OpResult {
    let v = prospero(ctx, mask, &record_args(q)?)?;
    to_value(record_page(&v, mask))
}

pub fn summary_of(v: &Value, mask: &Masker) -> AuditSummary {
    let s = v.get("summary").cloned().unwrap_or(Value::Null);
    let n = |k: &str| s.get(k).and_then(Value::as_u64).unwrap_or(0);
    AuditSummary {
        tool_calls: n("tool_calls"),
        tool_failures: n("tool_failures"),
        rejected_tools: n("rejected_tools"),
        egress: n("egress"),
        egress_blocked: n("egress_blocked"),
        package_requests: n("package_requests"),
        package_denied: n("package_denied"),
        unparsed: n("unparsed"),
        missing: s
            .get("missing_sources")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .take(10)
            .filter_map(|m| Some(mask.text(m.as_str()?, 100)))
            .collect(),
    }
}

pub(super) fn audit_summary(ctx: &Context, mask: &Masker, days: u16) -> OpResult {
    let args = ["--kind", "summary", "--days", &days.to_string()].map(String::from);
    to_value(summary_of(&prospero(ctx, mask, &args)?, mask))
}

// ---------------------------------------------------------------- 待處理

/// agent image 的建置時間與內容；讀不到時為 `None`
type AgentImage = (Option<i64>, Option<super::update::Image>);

/// 結果沿用 1 分鐘，讀不到也是 (不在每次輪詢都起一個容器)
static IMAGE: Mutex<Option<(Instant, AgentImage)>> = Mutex::new(None);

/// image 換過了：下次重讀
pub(super) fn forget_image() {
    *IMAGE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn agent_image(ctx: &Context) -> AgentImage {
    if ctx.engine.get().is_none() {
        return (None, None);
    }
    let mut g = IMAGE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, v)) = &*g
        && at.elapsed() < Duration::from_secs(60)
    {
        return v.clone();
    }
    let created = services::agent_image_created_within(ctx, Duration::from_secs(6));
    let v = (created, super::update::image(ctx, created, Duration::from_secs(6)));
    *g = Some((Instant::now(), v.clone()));
    v
}

/// 通知列入待處理多久
const NOTICE_ALERT_MS: i64 = 86_400_000;

pub(super) fn pending(ctx: &Context) -> OpResult {
    // uran 已換成新版，daemon 與 WebUI 還是舊的：重啟會一併套用設定，不另列 `start_needed`；
    // daemon 自己的版本是舊的，這時的 `uran_update` 不準
    let replaced = super::daemon::binary_replaced();
    let cfg = match load_cfg(ctx) {
        Ok(c) => c,
        // 新版已遷移設定，這個 daemon 讀不了：只列要重啟
        Err(_) if replaced => {
            return to_value([PendingItem {
                kind: "uran_restart".into(),
                count: 1,
                at_ms: None,
                task_id: None,
            }]);
        }
        Err(e) => return Err(e),
    };
    let now = time::now_ms();
    let mut out = Vec::new();
    // `at`：發生的時間 (有的才給；待辦顯示)
    let mut push = |kind: &str, count: u64, at: Option<i64>| {
        if count > 0 {
            out.push(PendingItem {
                kind: kind.into(),
                count,
                at_ms: at.filter(|t| *t > 0).map(|t| t as u64),
                task_id: None,
            });
        }
    };
    let (created, image) = agent_image(ctx);
    let tools = services::tools_ms(ctx, &cfg, image.as_ref().map(|i| i.tools_ms).or(created));
    let stale = tools
        .and_then(|c| services::stale_days(c, now, cfg.agent.image_max_age_days))
        .unwrap_or(0);
    push("image_stale", stale.max(0) as u64, tools);
    // `at`：第一次看到這個版本的時間 (略過之後，更新的版本會再通知)
    let new = super::update::status(ctx, &cfg, image.as_ref());
    push("uran_restart", u64::from(replaced), None);
    let uran = new.uran.filter(|_| !replaced);
    for (kind, found) in [("claude_code_update", new.claude_code), ("uran_update", uran)] {
        if let Some((_, at)) = found {
            push(kind, 1, Some(at));
        }
    }
    push(
        "network_disallowed",
        policy::disallowed_entries(&cfg).len() as u64,
        None,
    );
    push("migration", u64::from(cfg.pending_migration.is_some()), None);
    // WebUI 對話的權限詢問 (daemon 的記憶體)
    push("chat_permit", super::chat::pending_permits() as u64, None);
    // WebUI 或 CLI 改了 GitLab、WebUI 設定或秘密，daemon 還用舊的
    push(
        "start_needed",
        u64::from(!replaced && super::daemon::start_needed(&ctx.home, &cfg)),
        None,
    );
    // 自備的 WebUI 憑證 (uran web cert)：快到期或已過期 (本機 CA 的憑證由 daemon 自動重新簽發)
    if let Some(until) = crate::tls::custom_web_not_after(&ctx.home) {
        const DAY_MS: i64 = 86_400_000;
        let left = until - now;
        if left <= 0 {
            push("web_cert_expired", 1, Some(until));
        } else if left < crate::tls::CUSTOM_WARN_DAYS * DAY_MS {
            // 剩下的天數 (不足一天算一天)
            push("web_cert_expiring", ((left + DAY_MS - 1) / DAY_MS) as u64, None);
        }
    }
    // 有 token 或私鑰，還沒開啟加密 (uran encrypt on)
    push("not_encrypted", u64::from(crate::vault::advised(&ctx.home)), None);
    let token = secrets::is_set(&ctx.home, "gitlab-bot-token").map_err(internal)?;
    let github = cfg.github.enabled && !crate::github::ready(&ctx.home, &cfg);
    push(
        "secret_missing",
        u64::from(cfg.gitlab.enabled && !token) + u64::from(github),
        None,
    );
    let proposed = proposals::valid(&ctx.home, now).map_err(internal)?;
    push(
        "proposals",
        proposed.len() as u64,
        proposed.iter().map(|p| p.created_ms).max(),
    );
    // 「讓 Agent 修改」結束、等使用者檢視的 Environment：套用或捨棄後消失
    let review = crate::env_claude::reviews(&ctx.home);
    push(
        "claude_review",
        review.len() as u64,
        review.iter().filter_map(|(_, at)| *at).max(),
    );
    let (learn_state, learn) = learn::web_state(&ctx.home);
    push(
        "learn_review",
        u64::from(learn_state == "review"),
        learn.map(|s| (s.until_unix as i64).saturating_mul(1000)),
    );
    // 誘餌檔被碰到而鎖住的 Environment (鎖檔讀不到時也算一筆：要使用者處理)
    let locks = super::decoy::locks(&ctx.home);
    push(
        "decoy",
        locks.as_ref().map_or(1, |l| l.len() as u64),
        locks
            .ok()
            .and_then(|l| l.values().filter_map(|x| time::parse_rfc3339(&x.at)).max()),
    );
    // 要管理者注意的通知 (秘密已推送、批次分派暫停等)：最近 24 小時內的 (同待辦略過的期間)
    let notices = Store::open(&ctx.home)
        .and_then(|s| s.notices_alert(now - NOTICE_ALERT_MS))
        .map_err(internal)?;
    if let Some((n, at)) = notices {
        push("notices", n, Some(at));
    }
    // Agent 以 notify_user 發的通知：頁面沒開著時沒跳出來的，在這裡看得到
    let agents = Store::open(&ctx.home)
        .and_then(|s| s.notices_unread(&[crate::tasks::AGENT_NOTICE], now - NOTICE_ALERT_MS))
        .map_err(internal)?;
    if let Some((n, at)) = agents {
        push("agent_notices", n, Some(at));
    }
    // agent 的提問 (`ask_human`)：問題沒有期限，任務保留到有人回答
    let questions = Store::open(&ctx.home)
        .and_then(|s| s.open_questions())
        .map_err(internal)?;
    out.extend(questions_item(&questions));
    // bot 在 MR 上的 draft note 等使用者送出 (`gitlab.mr.comment_draft`)：任務取消或失敗也保留，不會自動送出或刪除
    let drafts = Store::open(&ctx.home).and_then(|s| s.open_drafts()).map_err(internal)?;
    out.extend(drafts_item(&drafts));
    to_value(out)
}

/// 等待送出的 draft note：數量、最早的建立時間與它的任務 (面板可檢視、送出或刪除)
fn drafts_item(open: &[crate::tasks::TrackedDraft]) -> Option<PendingItem> {
    let first = open.iter().min_by_key(|d| (d.created_ms, d.draft_id))?;
    Some(PendingItem {
        kind: "drafts".into(),
        count: open.len() as u64,
        at_ms: u64::try_from(first.created_ms).ok().filter(|t| *t > 0),
        task_id: u64::try_from(first.task_id).ok(),
    })
}

/// 等待回答的提問：數量、最早的提問時間與它的任務 (沒有提問時為 `None`)
fn questions_item(open: &[crate::tasks::Question]) -> Option<PendingItem> {
    let first = open
        .iter()
        .min_by_key(|q| (time::parse_rfc3339(&q.asked).unwrap_or(i64::MAX), q.id))?;
    Some(PendingItem {
        kind: "questions".into(),
        count: open.len() as u64,
        at_ms: time::parse_rfc3339(&first.asked).filter(|t| *t > 0).map(|t| t as u64),
        task_id: u64::try_from(first.task_id).ok(),
    })
}

// ---------------------------------------------------------------- 任務詳情

/// GitLab 的網址：只在 `gitlab.url` 之下、https、沒有空白與控制字元時提供
pub fn gitlab_link(web_url: &str, gitlab_url: &str) -> Option<String> {
    let base = gitlab_url.trim_end_matches('/');
    let ok = base.starts_with("https://")
        && web_url.len() <= 2000
        && web_url.starts_with(&format!("{base}/"))
        && web_url.bytes().all(|b| b.is_ascii_graphic())
        && !web_url.contains("..");
    ok.then(|| web_url.to_string())
}

/// 專案頁的網址：`<gitlab.url>/<group>/<project>` (path 只允許英數、`.`、`_`、`-`、`/`，不可有空段或 `..`)
pub fn project_link(path: &str, gitlab_url: &str) -> Option<String> {
    let ok = !path.is_empty()
        && path.len() <= 255
        && path.split('/').all(|s| {
            !s.is_empty() && !s.starts_with('.') && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        });
    ok.then(|| gitlab_link(&format!("{}/{path}", gitlab_url.trim_end_matches('/')), gitlab_url))
        .flatten()
}

pub(super) fn task_detail(ctx: &Context, store: &Store, mask: &Masker, id: wire::Id) -> OpResult {
    let Some(t) = store.get(id_i64(id)).map_err(internal)? else {
        return Err(format!("task {} does not exist", id.get()));
    };
    let cfg = load_cfg(ctx)?;
    let raw = store.task_events(t.id, MAX_TASK_EVENTS).map_err(internal)?;
    let omitted = store
        .task_event_count(t.id)
        .map_err(internal)?
        .saturating_sub(raw.len() as u64);
    let mut events: Vec<TaskEvent> = Vec::with_capacity(raw.len() + 1);
    // 截掉的是最舊的事件：在最前面標示 (時間為留下的第一筆)
    if omitted > 0
        && let Some((ts, _, _)) = raw.first()
    {
        events.push(TaskEvent {
            ts: time::rfc3339(*ts),
            actor: "uran".into(),
            event: format!("({omitted} older events not shown)"),
        });
    }
    events.extend(raw.into_iter().map(|(ts, actor, event)| TaskEvent {
        ts: time::rfc3339(ts),
        actor: mask.text(&actor, 100),
        event: mask.text(&event, 300),
    }));
    let safe = |u: String| (mask.text(&u, 2000) == u).then_some(u);
    let ext = t.ext.as_ref();
    let url = ext
        .and_then(|e| gitlab_link(&e.web_url, &cfg.gitlab.url))
        .and_then(safe);
    let repo_url = ext.and_then(|e| project_link(&e.path, &cfg.gitlab.url)).and_then(safe);
    let kind = Some(match ext.map(|e| e.kind.as_str()) {
        Some(k @ ("mr" | "issue" | "repo")) => k.to_string(),
        _ => "manual".to_string(),
    });
    let iid = ext.filter(|e| e.kind != "repo" && e.iid > 0).map(|e| e.iid);
    let open = store.open_questions().map_err(internal)?;
    let question = open.iter().rev().find(|q| q.task_id == t.id);
    to_value(TaskDetail {
        events,
        url,
        kind,
        iid,
        repo_url,
        task: Some(task_view_in(store, &t, question, mask)),
    })
}

// ---------------------------------------------------------------- 套件學習模式

pub(super) fn learn_status(ctx: &Context) -> OpResult {
    let (state, s) = learn::web_state(&ctx.home);
    to_value(LearnView {
        state: state.into(),
        started_ms: s.map(|s| s.started_unix as i64 * 1000),
        until_ms: s.map(|s| s.until_unix as i64 * 1000),
    })
}

pub(super) fn learn_start(ctx: &Context, actor: &Username, minutes: u16) -> OpResult {
    let (_g, _lock, cfg) = write_lock(ctx)?;
    let m = u64::from(minutes);
    learn::web_check_start(&ctx.home, m).map_err(safe)?;
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "package.learn", "op": "start", "minutes": m, "loosening": true}),
    )?;
    learn::web_begin(&fresh(ctx, cfg), m).map_err(|e| {
        dlog!("learn start: {}", safe(e));
        "learn mode is on, but restarting portia failed; see the daemon log".to_string()
    })?;
    Ok(json!({}))
}

pub(super) fn learn_stop(ctx: &Context, actor: &Username) -> OpResult {
    let (_g, _lock, cfg) = write_lock(ctx)?;
    if learn::web_state(&ctx.home).0 != "active" {
        return Err("package learn mode is not active".into());
    }
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "package.learn", "op": "stop"}),
    )?;
    learn::web_stop(&fresh(ctx, cfg)).map_err(|e| {
        dlog!("learn stop: {}", safe(e));
        "restarting portia failed; unlisted packages may still be allowed until the window ends".to_string()
    })?;
    Ok(json!({}))
}

/// 學到的套件 (呼叫端持有 [`write_lock`])。學習期到期、Portia 還沒恢復阻擋時，這裡會結束學習模式：先寫稽核
fn candidates(
    ctx: &Context,
    cfg: &crate::config::Config,
    actor: &Username,
) -> std::result::Result<Vec<PackageEntry>, String> {
    if learn::web_needs_end(&ctx.home) {
        audit_first(
            ctx,
            "settings_changed",
            Some(actor),
            json!({"key": "package.learn", "op": "end", "reason": "expired"}),
        )?;
    }
    let found = learn::web_candidates(&fresh(ctx, cfg.clone())).map_err(safe)?;
    Ok(found
        .into_iter()
        .map(|(e, name)| PackageEntry {
            ecosystem: policy::proto_ecosystem(e),
            name,
            paused: false,
        })
        .collect())
}

/// 審查時最多列出幾個略過的名稱
const MAX_SKIPPED: usize = 50;

/// 學到的套件與它們的彙整 (版本、次數、時間、來源 Environment、疑似 typosquat)
pub(super) fn learn_review(ctx: &Context, mask: &Masker, actor: &Username) -> OpResult {
    let (_g, _lock, cfg) = write_lock(ctx)?;
    if learn::web_needs_end(&ctx.home) {
        audit_first(
            ctx,
            "settings_changed",
            Some(actor),
            json!({"key": "package.learn", "op": "end", "reason": "expired"}),
        )?;
    }
    let review = learn::web_candidate_details(&fresh(ctx, cfg.clone())).map_err(safe)?;
    to_value(uran_web_proto::wire::LearnReview {
        truncated: review.truncated,
        skipped: review
            .skipped
            .iter()
            .take(MAX_SKIPPED)
            .map(|s| mask.field(s).chars().take(300).collect())
            .collect(),
        items: review
            .items
            .into_iter()
            .map(|c| uran_web_proto::wire::LearnCandidate {
                ecosystem: policy::proto_ecosystem(c.ecosystem),
                name: c.name,
                versions: c.versions.iter().map(|v| mask.field(v)).collect(),
                count: c.count,
                first_ms: c.first_ms,
                last_ms: c.last_ms,
                clients: c.clients,
                similar_to: c.similar_to,
            })
            .collect(),
    })
}

/// 勾選的套件必須都在這次學習到的清單中 (不能藉此加入其他套件)；全部加入後結束審查。
/// 狀態檢查、學到的清單、寫入設定與結束審查都在同一把 [`write_lock`] 內 (中間不會插入其他 apply 或 stop)
pub(super) fn learn_apply(ctx: &Context, actor: &Username, a: &LearnApply) -> OpResult {
    let (_g, _lock, cfg) = write_lock(ctx)?;
    if learn::web_state(&ctx.home).0 != "review" {
        return Err("nothing to review".into());
    }
    let found = candidates(ctx, &cfg, actor)?;
    for p in &a.packages {
        if !found.iter().any(|f| f.ecosystem == p.ecosystem && f.name == p.name) {
            return Err(format!(
                "{} {} was not learned in this window",
                p.ecosystem.name(),
                p.name
            ));
        }
    }
    if a.packages.is_empty() {
        audit_first(
            ctx,
            "settings_changed",
            Some(actor),
            json!({"key": "package.learn", "op": "discard"}),
        )?;
    } else {
        let added: Vec<String> = a
            .packages
            .iter()
            .map(|p| format!("{} {}", p.ecosystem.name(), p.name))
            .collect();
        let picked: Vec<_> = a
            .packages
            .iter()
            .map(|p| (super::web::eco(p.ecosystem), p.name.clone()))
            .collect();
        apply_settings(
            ctx,
            cfg,
            actor,
            Service::Portia,
            json!({"key": "package.learn", "op": "review", "added": added, "loosening": !added.is_empty()}),
            |cfg| {
                for (e, n) in &picked {
                    policy::allow_package(cfg, *e, n)?;
                }
                Ok(())
            },
        )?;
    }
    learn::web_finish(&ctx.home).map_err(internal)?;
    Ok(json!({}))
}

// ---------------------------------------------------------------- WebUI 自身的事件

pub(super) fn session_login(ctx: &Context, actor: &Username) -> OpResult {
    audit_first(ctx, "web_login", Some(actor), json!({}))?;
    Ok(json!({}))
}

pub(super) fn session_logout(ctx: &Context, actor: &Username, s: &SessionLogout) -> OpResult {
    let reason = match s.reason {
        LogoutReason::User => "user",
        LogoutReason::Idle => "idle",
        LogoutReason::Expired => "expired",
        LogoutReason::Others => "others",
        LogoutReason::Evicted => "evicted",
        LogoutReason::Replaced => "replaced",
    };
    audit_first(
        ctx,
        "web_logout",
        Some(actor),
        json!({"reason": reason, "count": s.count}),
    )?;
    Ok(json!({}))
}

/// 查詢字串可能含使用者搜尋時輸入的秘密片段：先遮蔽再寫入主機稽核
pub(super) fn web_view(ctx: &Context, mask: &Masker, actor: &Username, v: &WebView) -> OpResult {
    audit_first(
        ctx,
        "web_view",
        Some(actor),
        json!({"path": v.path, "query": mask.text(&percent_decode(&v.query), 512)}),
    )?;
    Ok(json!({}))
}

/// titania 送來的查詢字串是百分比編碼的正規形式：先解碼再遮蔽，
/// 否則含 `+`、`/`、`=` 等字元的秘密 (例如 `%2B`) 比對不到而以編碼形式寫進稽核。
/// 不合法的 `%` 序列原樣保留；解碼後不是 UTF-8 的位元組以 U+FFFD 取代。
fn percent_decode(q: &str) -> String {
    let b = q.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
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

/// titania 沒有送到 core 的登入、登出、查看的數量 (之後補的一筆)
pub(super) fn web_suppressed(ctx: &Context, actor: &Username, s: &WebSuppressed) -> OpResult {
    audit_first(
        ctx,
        "web_events_suppressed",
        Some(actor),
        json!({"logins": s.logins, "logouts": s.logouts, "views": s.views}),
    )?;
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use uran_web_proto::admin::RecordKind;

    #[test]
    fn pending_lists_open_questions_with_the_oldest_task() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("uran")).unwrap();
        let ctx = Context::for_test(home, crate::config::Config::default());
        let kinds = |v: &Value| -> Vec<Value> {
            v.as_array()
                .unwrap()
                .iter()
                .filter(|p| p["kind"] == "questions")
                .cloned()
                .collect()
        };
        assert!(kinds(&pending(&ctx).unwrap()).is_empty());
        let s = Store::open(&ctx.home).unwrap();
        let a = s.add("a", "", "user").unwrap();
        let b = s.add("b", "", "user").unwrap();
        for id in [a, b] {
            s.claim(id, "x").unwrap();
        }
        let before = time::now_ms();
        let qb = s.ask(b, "x", "which db?").unwrap();
        s.ask(a, "x", "which branch?").unwrap();
        let got = kinds(&pending(&ctx).unwrap());
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0]["count"], 2);
        // 最早的提問 (b) 的任務與時間
        assert_eq!(got[0]["task_id"], json!(b));
        let at = got[0]["at_ms"].as_i64().unwrap();
        assert!(at >= before - 1000 && at <= time::now_ms(), "{at}");
        // 回答後不再列出；取消的任務的提問也不算
        s.answer(qb, "postgres", "user").unwrap();
        let got = kinds(&pending(&ctx).unwrap());
        assert_eq!(
            (got[0]["count"].clone(), got[0]["task_id"].clone()),
            (json!(1), json!(a))
        );
        s.cancel(a).unwrap();
        assert!(kinds(&pending(&ctx).unwrap()).is_empty());
        // 其他種類不帶 task_id (省略欄位，與原本的格式相同)
        let raw = serde_json::to_value(PendingItem {
            kind: "migration".into(),
            count: 1,
            at_ms: None,
            task_id: None,
        })
        .unwrap();
        assert_eq!(raw, json!({"kind": "migration", "count": 1, "at_ms": null}));
    }

    /// 要管理者注意的通知列入待處理 (數量與最新的時間)；其他通知、已讀的與 24 小時前的不列
    #[test]
    fn pending_lists_recent_notices_that_need_attention() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("uran")).unwrap();
        let ctx = Context::for_test(home, crate::config::Config::default());
        let item = || -> Option<Value> {
            let v = pending(&ctx).unwrap();
            v.as_array().unwrap().iter().find(|p| p["kind"] == "notices").cloned()
        };
        let s = Store::open(&ctx.home).unwrap();
        for kind in ["action", "rule", "parent", "grant", "draft"] {
            s.notice_add("dev", kind, "x", None).unwrap();
        }
        assert!(item().is_none());
        let before = time::now_ms();
        for kind in crate::tasks::ALERT_NOTICES {
            s.notice_add("dev", kind, "x", None).unwrap();
        }
        let got = item().unwrap();
        assert_eq!(got["count"], crate::tasks::ALERT_NOTICES.len());
        assert!(got["at_ms"].as_i64().unwrap() >= before);
        assert!(
            s.notices_alert(time::now_ms()).unwrap().is_none(),
            "older than the window"
        );
        s.notices_seen(i64::MAX).unwrap();
        assert!(item().is_none(), "read");
    }

    /// 「讓 Agent 修改」：等檢視時才列出，修改中不列
    #[test]
    fn pending_lists_claude_edits_waiting_for_review() {
        use crate::env_claude::{EnvEdit, Phase, State, save};
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("uran")).unwrap();
        let ctx = Context::for_test(home, crate::config::Config::default());
        for (phase, want) in [
            (Phase::PendingOn, None),
            (Phase::On, None),
            (Phase::PendingOff, None),
            (Phase::Review, Some(1)),
        ] {
            let edit = EnvEdit {
                phase,
                minutes: 10,
                until_unix: 0,
                actor: "uran".into(),
            };
            let envs = [("web".to_string(), edit)].into();
            save(&ctx.home, &State { envs }).unwrap();
            let v = pending(&ctx).unwrap();
            let got = v.as_array().unwrap().iter().find(|p| p["kind"] == "claude_review");
            assert_eq!(got.and_then(|p| p["count"].as_i64()), want, "{phase:?}");
            assert!(got.is_none_or(|p| p["at_ms"].is_null()), "no proposal: no time");
        }
    }

    /// 有 bot 的 draft note 待送出：任務取消後也列出 (不自動刪除)；處理後 (刪除、GitLab 上已不存在) 消失
    #[test]
    fn pending_lists_drafts_waiting_to_be_published() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("uran")).unwrap();
        let ctx = Context::for_test(home, crate::config::Config::default());
        let drafts = |ctx: &Context| -> Option<Value> {
            pending(ctx)
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["kind"] == "drafts")
                .cloned()
        };
        assert!(drafts(&ctx).is_none());
        let s = Store::open(&ctx.home).unwrap();
        let a = s.add("a", "", "user").unwrap();
        let b = s.add("b", "", "user").unwrap();
        s.event(a, "main", &crate::tasks::draft_created("comment", 31)).unwrap();
        s.event(b, "main", &crate::tasks::draft_created("comment", 32)).unwrap();
        s.cancel(a).unwrap();
        let d = drafts(&ctx).unwrap();
        assert_eq!((d["count"].clone(), d["task_id"].clone()), (json!(2), json!(a)));
        assert!(d["at_ms"].as_u64().unwrap() > 0);
        s.event(a, "web:admin", "draft deleted 31").unwrap();
        let d = drafts(&ctx).unwrap();
        assert_eq!((d["count"].clone(), d["task_id"].clone()), (json!(1), json!(b)));
        s.event(b, "uran", "draft gone 32").unwrap();
        assert!(drafts(&ctx).is_none());
    }

    /// 自備的 WebUI 憑證：30 天內到期列出剩下的天數 (不足一天算一天)，過期另列；本機 CA 的不列
    #[cfg(unix)]
    #[test]
    fn pending_warns_before_the_custom_certificate_expires() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("uran")).unwrap();
        let ctx = Context::for_test(home, crate::config::Config::default());
        let cert_kinds = |ctx: &Context| -> Vec<(String, Value)> {
            pending(ctx)
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .filter(|p| p["kind"].as_str().is_some_and(|k| k.starts_with("web_cert")))
                .map(|p| (p["kind"].as_str().unwrap().to_string(), p["count"].clone()))
                .collect()
        };
        assert!(cert_kinds(&ctx).is_empty());
        let dir = ctx.home.path(crate::tls::DIR);
        crate::home::ensure_private_dir(&dir).unwrap();
        let key = dir.join(crate::tls::CUSTOM_KEY);
        std::fs::write(&key, "-----BEGIN PRIVATE KEY-----\nMIGH\n-----END PRIVATE KEY-----\n").unwrap();
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        let today = time::now_ms().div_euclid(86_400_000);
        let until = |days: i64| {
            let (y, m, d) = time::civil_from_days(today + days);
            crate::tls::test_cert_until(y as i32, m as u8, d as u8)
        };
        let crt = dir.join(crate::tls::CUSTOM_CRT);
        // 10 天後的午夜：剩 9 天多，算 10 天
        std::fs::write(&crt, until(10)).unwrap();
        assert_eq!(cert_kinds(&ctx), [("web_cert_expiring".to_string(), json!(10))]);
        std::fs::write(&crt, until(40)).unwrap();
        assert!(cert_kinds(&ctx).is_empty());
        std::fs::write(&crt, until(0)).unwrap();
        assert_eq!(cert_kinds(&ctx), [("web_cert_expired".to_string(), json!(1))]);
    }

    /// 有 token 才提醒加密；開啟後消失
    #[test]
    fn pending_suggests_encryption_once_there_are_tokens() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("uran")).unwrap();
        let ctx = Context::for_test(home, crate::config::Config::default());
        let suggested = || pending(&ctx).unwrap().to_string().contains("not_encrypted");
        crate::secrets::set(&ctx.home, "db-password", "generated-value").unwrap();
        assert!(!suggested());
        crate::secrets::set(&ctx.home, "claude-oauth-token", "sk-ant-oat-1").unwrap();
        assert!(suggested());
        crate::vault::enable(&ctx.home, &crate::vault::Code::generate().unwrap(), None).unwrap();
        assert!(!suggested());
    }

    #[test]
    fn view_queries_are_decoded_before_masking() {
        assert_eq!(percent_decode("q=a%2Bb%2Fc%3D&days=1"), "q=a+b/c=&days=1");
        // 不合法或截斷的序列原樣保留 (不會吃掉後面的字元)
        assert_eq!(percent_decode("q=%zz%4"), "q=%zz%4");
        assert_eq!(percent_decode("q=%"), "q=%");
        assert_eq!(percent_decode("q=%E4%B8%AD"), "q=中");
        assert_eq!(percent_decode("q=%FF"), "q=\u{fffd}");
    }

    fn obj(v: Value) -> serde_json::Map<String, Value> {
        match v {
            Value::Object(m) => m,
            _ => unreachable!(),
        }
    }

    #[test]
    fn categories_and_origins() {
        assert_eq!(category_of("web_login"), Category::Logins);
        assert_eq!(category_of("web_logout"), Category::Logins);
        assert_eq!(category_of("web_view"), Category::Views);
        assert_eq!(category_of("settings_changed"), Category::Changes);
        assert_eq!(category_of("gitlab"), Category::Gitlab);
        assert_eq!(category_of("gitlab_api"), Category::Gitlab);
        assert_eq!(category_of("GITLAB_API"), Category::Changes);
        // 大小寫與前後空白不等於登入事件
        assert_eq!(category_of("WEB_LOGIN"), Category::Changes);
        assert_eq!(category_of("web_login "), Category::Changes);
        assert_eq!(
            origin_of(&obj(json!({"event":"settings_changed","via":"web"}))),
            Origin::Web
        );
        assert_eq!(origin_of(&obj(json!({"event":"web_csp_violation"}))), Origin::Web);
        assert_eq!(
            origin_of(&obj(json!({"event":"task","actor":"auto-1"}))),
            Origin::Daemon
        );
        assert_eq!(origin_of(&obj(json!({"event":"task","actor":"user"}))), Origin::Cli);
        // agent 與 daemon 自己做的變更不算使用者在 CLI 做的
        for (event, via) in [("settings_changed", "mcp"), ("mirror", "daemon"), ("chat", "agent")] {
            assert_eq!(
                origin_of(&obj(json!({"event": event, "via": via}))),
                Origin::Daemon,
                "{via}"
            );
        }
        assert_eq!(
            origin_of(&obj(json!({"event":"settings_changed","via":"cli"}))),
            Origin::Cli
        );
        assert_eq!(
            origin_of(&obj(json!({"event":"settings_changed","via":"WEB"}))),
            Origin::Cli
        );
        assert_eq!(
            origin_of(&obj(json!({"event":"settings_changed","via":1}))),
            Origin::Cli
        );
    }

    #[test]
    fn record_arguments_are_fixed_flags_with_validated_values() {
        let q: RecordQuery = serde_json::from_str(
            r#"{"kind":"tools","days":7,"q":"--json --section prompts","agent":"main","outcome":"failed","page":2,"size":20}"#,
        )
        .unwrap();
        assert_eq!(
            record_args(&q).unwrap(),
            [
                "--kind",
                "tools",
                "--days",
                "7",
                "--page",
                "2",
                "--size",
                "20",
                "--q",
                "--json --section prompts",
                "--agent",
                "main",
                "--outcome",
                "failed"
            ]
        );
        let q: RecordQuery = serde_json::from_str(
            r#"{"kind":"hosts","days":7,"q":"","agent":"main","outcome":"all","page":1,"size":20}"#,
        )
        .unwrap();
        assert!(record_args(&q).is_err(), "hosts have only source IPs");
        // 每種紀錄只收它有的結果
        for (kind, good) in [
            ("tools", &["failed"][..]),
            ("rejected", &[]),
            ("hosts", &["blocked"]),
            ("packages", &["failed", "denied"]),
        ] {
            for o in ["failed", "blocked", "denied"] {
                let q: RecordQuery = serde_json::from_value(
                    json!({"kind": kind, "days": 7, "q": "", "agent": "", "outcome": o, "page": 1, "size": 20}),
                )
                .unwrap();
                assert_eq!(record_args(&q).is_ok(), good.contains(&o), "{kind} {o}");
            }
        }
        assert_eq!(RecordKind::ALL.len(), 4);
    }

    #[test]
    fn prospero_pages_are_masked_and_fixed() {
        let m = Masker::new(&["topsecretvalue".into()]);
        let v = json!({"total": 3, "entries": [
            {"ms": 1_793_671_200_000_i64, "agent": "main", "name": "Bash", "group": "", "detail": "curl -H topsecretvalue \u{1b}[2J", "outcome": "ok", "extra": 1},
            {"ms": "bad", "agent": "x"},
        ]});
        let p = record_page(&v, &m);
        assert_eq!(p.total, 3);
        assert_eq!(p.entries.len(), 1);
        assert_eq!(p.entries[0].ts, "2026-11-03T02:00:00.000Z");
        assert_eq!(p.entries[0].detail, "curl -H [secret] \u{FFFD}[2J");
        let s = summary_of(
            &json!({"summary": {"tool_calls": 4, "missing_sources": ["claude", 5]}}),
            &m,
        );
        assert_eq!(
            (s.tool_calls, s.egress, s.missing.clone()),
            (4, 0, vec!["claude".to_string()])
        );
    }

    #[test]
    fn project_links_are_built_from_safe_paths() {
        let base = "https://gitlab.example.com/";
        assert_eq!(
            project_link("g/sub/p", base).as_deref(),
            Some("https://gitlab.example.com/g/sub/p")
        );
        for bad in [
            "", "g//p", "/g/p", "g/p/", "../x", "g/../x", "g/.git", "g/p?x=1", "g/p#a", "g p", "g/p@evil", "g\\p",
            "g/%2e%2e",
        ] {
            assert_eq!(project_link(bad, base), None, "{bad}");
        }
        assert_eq!(project_link("g/p", "http://gitlab.example.com"), None);
        assert_eq!(project_link(&"a/".repeat(200), base), None);
    }

    #[test]
    fn gitlab_links_stay_under_the_configured_url() {
        let base = "https://gitlab.example.com";
        let ok = "https://gitlab.example.com/g/p/-/merge_requests/3";
        assert_eq!(gitlab_link(ok, base).as_deref(), Some(ok));
        assert_eq!(gitlab_link(ok, "https://gitlab.example.com/").as_deref(), Some(ok));
        for bad in [
            "https://gitlab.example.com.evil.test/g/p",
            "https://gitlab.example.com@evil.test/x",
            "http://gitlab.example.com/g/p",
            "javascript:alert(1)//https://gitlab.example.com/",
            "https://gitlab.example.com/g/../../x",
            "https://gitlab.example.com/g p",
            "https://GITLAB.example.com/g/p",
            "https://gitlab.example.com",
        ] {
            assert_eq!(gitlab_link(bad, base), None, "{bad}");
        }
        assert_eq!(gitlab_link(ok, ""), None);
        assert_eq!(gitlab_link(ok, "http://gitlab.example.com"), None);
    }
}

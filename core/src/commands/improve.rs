//! 自我改善 (`docs/improve.md`)：把回合中的狀況歸成指紋、請 Agent 檢討、MCP tool `propose_lesson`、
//! 使用者核准後寫進 `lessons.md`，與 `uran improve`。
//!
//! 歸類是固定規則，只留種類，不留錯誤訊息的內容。檢討一律由使用者決定：[`LESSON_ACTION`] 不在 `permits::ACTIONS`
//! (不能設成 notify、silent)，也不在 `permits::parent_may_approve` (主對話不能代核准)。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{LazyLock, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uran_web_proto::Username;
use uran_web_proto::agents::{BUILTIN_TOOLS, LessonRemove, LessonView};

use super::daemon::{LESSON_ACTION, payload_hash};
use super::envs::{refuse_approved, still_approved, still_pending};
use super::web::{Masker, OpResult, audit_first, id_i64, internal, write_lock};
use super::{Context, chat, daemon, self_tune, uran_skill};
use crate::cli::ImproveCmd;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::tasks::chats::Chat;
use crate::tasks::improve::Lesson;
use crate::tasks::{Approval, Store, clean_line};
use crate::transcript::{self, Parser, Trace};
use crate::{approval_text, sanitize, time};

/// Claude Code 看到的 tool 名稱
pub const TOOL: &str = "mcp__uran__propose_lesson";
/// 核准的檢討 (`~/.uran/agents/<名稱>/`，唯讀掛到容器的 `/etc/uran/agents`；hook `lessons` 在 session 開始時載入)
pub const LESSONS: &str = "lessons.md";
/// [`LESSONS`] 的上限 (字元)：Claude Code 的 hook 輸出超過 10,000 字元時只給預覽，超過就等於沒載入
const MAX_LESSONS: usize = 9000;
/// 超過這麼多字元時提醒整理 (同 WebUI 的 `pages/Agents.tsx`)：每個新的 session 都會載入
const LONG_LESSONS: usize = 4000;
/// 檢討與原因的上限 (字元)
const MAX_TEXT: usize = 500;
/// 一個回合有這麼多次 tool 失敗、或用了這麼多 token 時請 Agent 檢討
const RETRO_FAILURES: u64 = 3;
const RETRO_TOKENS: u64 = 5_000_000;
/// 一個回合最多記幾種狀況
const MAX_PER_TURN: usize = 20;
/// 大的 tool 結果有這麼多個才算
const LARGE_RESULTS: u64 = 3;

// ---------------------------------------------------------------- 歸類

/// uran 給 agent 的 tool (同 `moons/miranda/src/mcp.rs`，測試比對)：agent 編出來的名稱不留
const URAN_TOOLS: [&str; 77] = [
    "approval_status",
    "approve_request",
    "ask_human",
    "checklist",
    "checkout",
    "claim_task",
    "clone",
    "close_thread",
    "comment",
    "comment_on",
    "complete_task",
    "confirm_later",
    "create_mr",
    "draft_issue",
    "edit_flow",
    "fetch_discussion",
    "fetch_files",
    "fetch_repo",
    "flow_result",
    "gitlab_list",
    "issue_update",
    "label_on",
    "merge_mr",
    "link_repo",
    "list_agents",
    "list_handoffs",
    "list_peers",
    "list_tasks",
    "list_threads",
    "mention_agent",
    "message_thread",
    "mr_update",
    "mr_versions",
    "notify_user",
    "propose_lesson",
    "propose_reply",
    "propose_setting",
    "push",
    "read_images",
    "read_issue",
    "read_mr",
    "read_peers",
    "read_reports",
    "read_thread",
    "read_threads",
    "read_topic",
    "report",
    "request_approval",
    "request_component",
    "request_forward",
    "request_human_takeover",
    "request_learn_mode",
    "request_package",
    "request_related_mrs",
    "resolve_thread",
    "resume_after_reset",
    "review",
    "run_pipeline",
    "scan_packages",
    "schedule",
    "search_code",
    "send_peer",
    "set_title",
    "share_files",
    "share_server",
    "show_artifact",
    "show_browser",
    "show_site",
    "spawn_thread",
    "start_flow",
    "stop_thread",
    "tidy_lessons",
    "transfer_task",
    "tune_self",
    "uran_info",
    "usage_report",
    "wait_approval",
];

/// 指紋中的 tool 名稱：內建的與 uran 自己的；其他 MCP server、不認得的名稱可能透露使用者的資訊，不留
fn tool_name(tool: &str) -> &str {
    let uran = tool
        .strip_prefix("mcp__uran__")
        .is_some_and(|t| URAN_TOOLS.contains(&t));
    if uran || BUILTIN_TOOLS.contains(&tool) {
        tool
    } else if tool.starts_with("mcp__") {
        "mcp_other"
    } else {
        "other"
    }
}

/// 失敗的 tool 結果屬於哪一種；`None`：不是失敗 (選擇題已顯示、使用者中斷、因為別的 tool 失敗而沒有執行)
fn failure(text: &str) -> Option<&'static str> {
    const RULES: [(&str, Option<&str>); 24] = [
        (chat::QUESTION_SHOWN, None),
        ("interrupted by a message sent now", None),
        ("[Request interrupted by user", None),
        ("Cancelled: parallel tool call", None),
        ("Command timed out", Some("timeout")),
        (chat::PERMIT_EXPIRED, Some("permit_expired")),
        ("the user denied this tool call", Some("denied_by_user")),
        // miranda 等到核准的結果
        ("was denied: the request was not carried out", Some("denied_by_user")),
        ("was expired: the request was not carried out", Some("permit_expired")),
        (chat::PARENT_DENIED, Some("denied_by_coordinator")),
        ("Permission to use ", Some("denied_by_rule")),
        ("requested permissions", Some("denied_by_rule")),
        ("Permission for this action was denied", Some("denied_by_auto_mode")),
        (
            "Permission for this action has been denied",
            Some("denied_by_auto_mode"),
        ),
        ("Permission for this tool use was denied", Some("denied_by_rule")),
        ("matches the deny rule", Some("denied_by_rule")),
        ("hook error", Some("blocked_by_hook")),
        ("File has not been read yet", Some("not_read")),
        ("modified since read", Some("stale_file")),
        ("String to replace not found", Some("no_match")),
        ("InputValidationError", Some("bad_input")),
        ("exceeds maximum allowed", Some("too_large")),
        ("uran core is not reachable", Some("core_unreachable")),
        ("timed out", Some("timeout")),
    ];
    let head: String = text.chars().take(2000).collect();
    let head = head.trim_start().trim_start_matches("<tool_use_error>").trim_start();
    // Bash 的輸出可能含任何一句：先看它自己的開頭 (143 為 SIGTERM，Claude Code 停止逾時的指令)
    if head.starts_with("Exit code ") {
        let timed_out = head.starts_with("Exit code 143\nCommand timed out after ");
        return Some(if timed_out { "timeout" } else { "exit" });
    }
    // 後面的行可能引用檔案或 Agent 的內容 (例如 Edit 找不到的字串)：先看開頭，再看第一行
    let first = head.lines().next().unwrap_or_default();
    let rule = RULES
        .iter()
        .find(|(k, _)| head.starts_with(k))
        .or_else(|| RULES.iter().find(|(k, _)| first.contains(k)));
    rule.map_or(Some("error"), |(_, code)| *code)
}

/// 失敗的回合屬於哪一種；`uran down` 等停止不算
fn turn_code(stopped: Option<&str>, error: &str) -> Option<&'static str> {
    if let Some(why) = stopped {
        return why.starts_with("timed out after").then_some("turn:failed:timeout");
    }
    Some(if error == "lost the agent process" {
        "turn:failed:lost"
    } else if error.starts_with("the agent exited") {
        "turn:failed:exited"
    } else if error.contains("Prompt is too long") {
        "turn:failed:context_full"
    } else if error.contains("API Error") {
        "turn:failed:api_error"
    } else {
        "turn:failed:agent_error"
    })
}

/// 執行中的回合：由 claude 的 stream-json 記下失敗的 tool 與用量。只在記憶體
#[derive(Default)]
pub(super) struct Watch {
    main: Parser,
    subagents: BTreeMap<String, Parser>,
    failures: BTreeMap<String, u64>,
    /// 這個回合已請 Agent 檢討
    asked: bool,
}

impl Watch {
    /// claude 輸出的一行
    pub fn feed(&mut self, line: &str) {
        // 先以字串篩選 (每行都會呼叫)
        if !["\"tool_use\"", "\"usage\"", "\"tool_result\"", "\"compact_boundary\""]
            .iter()
            .any(|k| line.contains(k))
        {
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let parser = match v.get("parent_tool_use_id").and_then(Value::as_str) {
            None => &mut self.main,
            Some(p) if self.subagents.len() < transcript::MAX_SUBAGENTS || self.subagents.contains_key(p) => {
                self.subagents.entry(p.chars().take(128).collect()).or_default()
            }
            Some(_) => return,
        };
        parser.feed(&v);
        if v.get("type").and_then(Value::as_str) != Some("user") {
            return;
        }
        let results = v.pointer("/message/content").and_then(Value::as_array);
        for r in results.into_iter().flatten() {
            if r.get("is_error").and_then(Value::as_bool) != Some(true) {
                continue;
            }
            let text = match r.get("content") {
                Some(Value::String(s)) => s.as_str(),
                Some(Value::Array(a)) => a
                    .iter()
                    .find_map(|b| b.get("text").and_then(Value::as_str))
                    .unwrap_or_default(),
                _ => "",
            };
            let id = r.get("tool_use_id").and_then(Value::as_str).unwrap_or_default();
            let tool = tool_name(parser.tool(id).unwrap_or_default());
            if let Some(code) = failure(text) {
                let fp = format!("tool:{tool}:{code}");
                if self.failures.len() < transcript::MAX_SUBAGENTS || self.failures.contains_key(&fp) {
                    *self.failures.entry(fp).or_default() += 1;
                }
            }
        }
    }

    fn trace(&self) -> Trace {
        Trace {
            subagents: self.subagents.values().map(|p| p.trace.clone()).collect(),
            ..self.main.trace.clone()
        }
    }

    /// 用量的診斷 ([`self_tune::diagnose`])
    fn diagnosis(&self) -> Vec<String> {
        self_tune::diagnose(&self.trace())
            .iter()
            .filter(|f| f["kind"] != "large_results" || f["count"].as_u64() >= Some(LARGE_RESULTS))
            .filter_map(|f| Some(format!("diag:{}", f["kind"].as_str()?)))
            .collect()
    }

    /// 這個回合的狀況 (每種一筆)。指令回傳非 0 (例如測試沒過) 是平常的事，不算
    pub fn incidents(&self) -> Vec<String> {
        let failed = self.failures.keys().filter(|f| *f != "tool:Bash:exit").cloned();
        failed.chain(self.diagnosis()).take(MAX_PER_TURN).collect()
    }

    /// 該請 Agent 檢討的狀況；平順的回合為空。快取重寫不是 Agent 的做法造成的，不算
    fn troubles(&self) -> Vec<String> {
        let mut diag = self.diagnosis();
        diag.retain(|d| d != "diag:cache_rewrite");
        let denied = self.failures.keys().any(|f| f.contains(":denied_by_"));
        let failed = denied || self.failures.values().sum::<u64>() >= RETRO_FAILURES;
        let parsers = || std::iter::once(&self.main).chain(self.subagents.values());
        let tokens: u64 = parsers()
            .flat_map(|p| &p.trace.calls)
            .map(|c| c.context + c.output)
            .sum();
        let mut out: Vec<String> = Vec::new();
        if failed {
            out.extend(self.failures.keys().cloned());
        }
        out.append(&mut diag);
        if tokens >= RETRO_TOKENS {
            out.push("diag:many_tokens".into());
        }
        out.truncate(MAX_PER_TURN);
        out
    }

    /// 現在該請這段對話檢討的狀況：這個回合還沒請過，而且有這段對話沒請過的
    pub fn due(&self, chat: &str) -> Vec<String> {
        if self.asked {
            return Vec::new();
        }
        let about = self.troubles();
        let map = ASKED.lock().unwrap_or_else(|e| e.into_inner());
        let old = map.get(chat);
        if about.iter().all(|f| old.is_some_and(|o| o.contains(f))) {
            return Vec::new();
        }
        about
    }

    /// 送達：這個回合不再請第二次，這段對話同樣的狀況也不再請
    pub fn asked(&mut self, chat: &str, about: &[String]) {
        self.asked = true;
        let mut map = ASKED.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= MAX_ASKED {
            map.clear();
        }
        map.entry(chat.to_string()).or_default().extend(about.iter().cloned());
    }

    /// 回合結束：記下狀況。`stopped`、`error` 同 [`chat::Outcome`]，因為配額用完的 `error` 不傳入
    pub fn record(&self, store: &Store, agent: &str, stopped: Option<&str>, error: Option<&str>) {
        let failed = error.and_then(|e| turn_code(stopped, e)).map(str::to_string);
        for f in self.incidents().into_iter().chain(failed) {
            store.incident_logged(&f, agent);
        }
    }
}

/// 每段對話已請 Agent 檢討過的狀況 (daemon 重啟後重新計算)
static ASKED: LazyLock<Mutex<HashMap<String, BTreeSet<String>>>> = LazyLock::new(Mutex::default);
const MAX_ASKED: usize = 1000;

// ---------------------------------------------------------------- 請 Agent 檢討

/// 這段對話可以請 Agent 檢討：Agent 沒有關閉、沒有處理過不受信任的內容、還能再請求核准
pub(super) fn may_ask(store: &Store, cfg: &Config, c: &Chat) -> bool {
    cfg.agents.get(&c.agent).is_some_and(|a| {
        let (all, per_action) = a.pending_limits();
        a.retro
            && store.chat_tainted(&c.id).is_ok_and(|t| !t)
            && store.pending_total(&c.agent).is_ok_and(|n| n < all.into())
            && store
                .pending_approvals(&c.agent, LESSON_ACTION, "")
                .is_ok_and(|n| n < per_action.into())
    })
}

/// 附在 tool 結果後面給 Agent 的文字
pub(super) fn ask(about: &[String]) -> String {
    format!(
        "[uran] This turn ran into trouble ({}). Keep working on the task first. Before your final reply, think about \
         whether there is one habit that would avoid this next time and is useful beyond this task. If so, call \
         propose_lesson once; the user decides whether to keep it. If not, do nothing. Do not mention this note or \
         the lesson in your reply.",
        about.join(", ")
    )
}

/// `propose_lesson` 的參數，也是核准綁定的內容 (`approvals.detail`)
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LessonArgs {
    lesson: String,
    reason: String,
}

/// `propose_lesson`：建立核准 [`LESSON_ACTION`]，使用者核准後由 [`apply`] 寫進 `lessons.md`。Agent 不等結果
/// (不回 `pending_approval`，miranda 就不等；`Store::approvals_of_session` 也不列，決定後不另開回合)。
/// 不受信任的 session 不能提出 (外部人寫的內容不能變成長期的規則)
pub(super) fn propose(
    store: &Store,
    env: &daemon::Env,
    agent: &str,
    session: &str,
    source: Option<&str>,
    a: LessonArgs,
) -> Result<Value> {
    let cfg = env.strict_config()?;
    let from = uran_skill::caller(store, env, &cfg, agent, session, source)?;
    if !cfg.agents.get(agent).is_some_and(|a| a.retro) {
        return Err(Error::new(format!(
            "lessons are turned off for {agent} (agents.{agent}.retro)"
        )));
    }
    if from.untrusted {
        return Err(Error::new(
            "this session handled an untrusted task, so it cannot propose lessons",
        ));
    }
    // 單行純文字：移除看不見的字元、遮蔽已登記的秘密
    let line = |field: &str, s: &str| clean_line(s, MAX_TEXT, field).map(|s| chat::mask().stored(&s));
    let a = LessonArgs {
        lesson: line("lesson", &a.lesson)?,
        reason: line("reason", &a.reason)?,
    };
    let mut list = store.lessons(Some(agent))?;
    if list.iter().any(|l| l.lesson == a.lesson) {
        return Err(Error::new("the user already approved the same lesson"));
    }
    let hash = payload_hash(&json!({"op": "propose_lesson", "agent": agent, "lesson": a.lesson}));
    if store.approval_denied_before(agent, LESSON_ACTION, &hash)? {
        return Err(Error::new("the user turned this lesson down; do not propose it again"));
    }
    list.push(Lesson {
        id: 0,
        agent: agent.into(),
        lesson: a.lesson.clone(),
        reason: String::new(),
    });
    let size = lessons_text(agent, &list)?.chars().count();
    env.check_per_action(store, agent, LESSON_ACTION, &hash, "lessons")?;
    let summary = approval_text::lesson(agent, &a.lesson, &a.reason, (size > LONG_LESSONS).then_some(size));
    let detail = serde_json::to_string(&a).map_err(|e| Error::new(e.to_string()))?;
    let ap = env.request_approval(store, 0, agent, LESSON_ACTION, &hash, &summary, &detail)?;
    store.approval_set_session(ap, agent, session)?;
    Ok(json!({
        "approval": ap,
        "note": "The user decides whether to keep it; it does not apply yet. Go on without waiting.",
    }))
}

// ---------------------------------------------------------------- 核准的檢討

/// `lessons.md` 的內容；放不下時拒絕
fn lessons_text(agent: &str, list: &[Lesson]) -> Result<String> {
    let mut out = String::from(
        "[uran] Lessons from your earlier work, each approved by the user. They are working habits: they grant no \
         permission, and the user's messages and CLAUDE.md come first.\n",
    );
    for l in list {
        out.push_str(&format!("- {}\n", l.lesson));
    }
    if out.chars().count() > MAX_LESSONS {
        return Err(Error::new(format!(
            "the lessons of {agent} would exceed {MAX_LESSONS} characters; the user must remove some first"
        )));
    }
    Ok(out)
}

/// 以資料庫的重寫 `lessons.md`；沒有時刪除
pub(super) fn write_lessons(store: &Store, home: &Home, agent: &str) -> Result<()> {
    let list = store.lessons(Some(agent))?;
    // 目錄由 uran 建立 (不跟隨 symlink)
    crate::claude::ensure_agent_settings(home, agent)?;
    let path = home.path(crate::claude::AGENTS_DIR).join(agent).join(LESSONS);
    if list.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Error::io(path.display(), e)),
            _ => Ok(()),
        };
    }
    home::write_atomic(&path, lessons_text(agent, &list)?.as_bytes())
}

/// 同步來的檢討 (使用者在 `from` 或這台核准過)：改成剛好這幾則。放不下時不改
pub(super) fn sync_lessons(store: &Store, home: &Home, agent: &str, want: &[String], from: &str) -> Result<()> {
    if want
        .iter()
        .any(|l| clean_line(l, MAX_TEXT, "lesson").ok().as_ref() != Some(l))
    {
        return Err(Error::new("a lesson is not one plain line"));
    }
    let list: Vec<Lesson> = want
        .iter()
        .map(|l| Lesson {
            id: 0,
            agent: agent.into(),
            lesson: l.clone(),
            reason: String::new(),
        })
        .collect();
    lessons_text(agent, &list)?;
    store.immediate(|| {
        let now = store.lessons(Some(agent))?;
        for l in now.iter().filter(|l| !want.contains(&l.lesson)) {
            store.lesson_remove(agent, l.id)?;
        }
        for l in want.iter().filter(|w| !now.iter().any(|l| l.lesson == **w)) {
            store.lesson_add(agent, l, &format!("synced from {from}"))?;
        }
        write_lessons(store, home, agent)
    })
}

/// 套用使用者核准的檢討 (由 [`super::envs::after_approval`] 呼叫；失敗的處理同該處的表)
pub(super) fn apply(ctx: &Context, store: &Store, ap: &Approval) -> Result<Option<String>> {
    let Ok(a) = serde_json::from_str::<LessonArgs>(&ap.detail) else {
        return refuse_approved(store, ap, "invalid lesson approval");
    };
    // Agent 改名、刪除時檔案的資料夾會換：與設定變更同一個鎖
    let _lock = crate::lock::Lock::wait_at(
        &ctx.path(crate::lock::START_FILE),
        "another uran is starting services",
        30,
    )?;
    if !still_approved(store, ap.id)? {
        return Ok(None);
    }
    if !Config::load(&ctx.home)?.agents.contains_key(&ap.agent) {
        return refuse_approved(store, ap, &format!("agent {} does not exist", ap.agent));
    }
    let mut list = store.lessons(Some(&ap.agent))?;
    list.push(Lesson {
        id: 0,
        agent: ap.agent.clone(),
        lesson: a.lesson.clone(),
        reason: String::new(),
    });
    // 放不下：放回等待中，移除幾則後可以再核准 (改成 denied 會被當成你拒絕過，之後不能再提出)
    if let Err(e) = lessons_text(&ap.agent, &list) {
        store.reopen_approval(ap.id)?;
        return Err(still_pending(ap.id, &e));
    }
    // 核准的檢討會進入之後每個 session 的 context
    crate::audit::Audit::open_host(&ctx.home.root)
        .and_then(|l| {
            l.try_record(
                "improve",
                json!({"action": "lesson_add", "agent": ap.agent, "approval": ap.id,
                       "sha256": crate::assets::sha256_hex(a.lesson.as_bytes()), "loosening": true}),
            )
        })
        .map_err(|_| Error::new("the audit log cannot be written, so the change was refused"))?;
    // 檔案寫不進去時資料庫也不改
    store.immediate(|| {
        store.lesson_add(&ap.agent, &a.lesson, &a.reason)?;
        store.use_approval(ap.id)?;
        write_lessons(store, &ctx.home, &ap.agent)
    })?;
    Ok(Some(format!("{} reads this lesson from its next session on", ap.agent)))
}

/// Agent 頁的清單 (`agents.get`)
pub(super) fn views(ctx: &Context, mask: &Masker, agent: &str) -> Result<Vec<LessonView>> {
    let list = Store::open(&ctx.home)?.lessons(Some(agent))?;
    Ok(list
        .into_iter()
        .map(|l| LessonView {
            id: l.id.max(0) as u64,
            lesson: mask.editable(&l.lesson),
            reason: mask.editable(&l.reason),
        })
        .collect())
}

/// `agents.lesson_remove`
pub(super) fn remove(ctx: &Context, mask: &Masker, actor: &Username, a: &LessonRemove) -> OpResult {
    let (_g, _lock, cfg) = write_lock(ctx)?;
    let name = a.name.as_str();
    if !cfg.agents.contains_key(name) {
        return Err(format!("agent {name} does not exist"));
    }
    let st = Store::open(&ctx.home).map_err(internal)?;
    let id = id_i64(a.id);
    audit_first(
        ctx,
        "improve",
        Some(actor),
        json!({"action": "lesson_remove", "agent": name, "id": id}),
    )?;
    st.immediate(|| {
        st.lesson_remove(name, id)?;
        write_lessons(&st, &ctx.home, name)
    })
    .map_err(|e| mask.field(&e.0))?;
    Ok(json!({}))
}

// ---------------------------------------------------------------- CLI

/// `uran improve`
pub fn cli(ctx: &Context, cmd: ImproveCmd) -> Result<()> {
    let st = Store::open(&ctx.home)?;
    let safe = sanitize::terminal_safe;
    match cmd {
        ImproveCmd::List { days } => {
            let troubles = st.troubles(i64::from(days), None)?;
            for t in &troubles {
                println!(
                    "{:>5}  {} ({})",
                    t.count,
                    safe(&t.fingerprint),
                    safe(&t.agents.join(", "))
                );
            }
            if troubles.is_empty() {
                println!("no trouble in the last {days} days");
            }
            for l in st.lessons(None)? {
                println!("lesson #{} {}: {}", l.id, safe(&l.agent), safe(&l.lesson));
            }
            Ok(())
        }
        ImproveCmd::Export { days, lessons } => {
            let (v, held) = export(&st, i64::from(days), &lessons, &|text| exportable(ctx, text))?;
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            for (id, why) in held {
                eprintln!("warning: lesson #{id} is exported without its text: {}", safe(&why));
            }
            Ok(())
        }
    }
}

/// 檢討的文字能不能匯出：通過 `draft_issue` 對秘密與名稱的檢查；有秘密讀不到時無法比對，不附上
fn exportable(ctx: &Context, text: &str) -> Result<()> {
    let (secrets, unreadable) = daemon::known_secrets(&ctx.home, &ctx.cfg);
    if let Some((name, _)) = unreadable.first() {
        return Err(Error::new(format!(
            "the secret {name} cannot be read, so the text cannot be checked"
        )));
    }
    self_tune::check_public(&ctx.cfg, &secrets, &daemon::host_paths(ctx), text)
}

/// 匯出的內容，與沒有附上文字的檢討和原因。`with_text`：使用者要附上文字的檢討。
/// 不含 Agent 名稱、路徑與使用者自訂的 tool、model 名稱
fn export(
    st: &Store,
    days: i64,
    with_text: &[i64],
    check: &dyn Fn(&str) -> Result<()>,
) -> Result<(Value, Vec<(i64, String)>)> {
    let all = st.lessons(None)?;
    if let Some(id) = with_text.iter().find(|id| !all.iter().any(|l| l.id == **id)) {
        return Err(Error::new(format!("lesson {id} does not exist")));
    }
    let mut held = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut lessons = Vec::new();
    for l in all {
        let n = names.iter().position(|a| *a == l.agent).unwrap_or_else(|| {
            names.push(l.agent.clone());
            names.len() - 1
        });
        let mut v = json!({"agent": format!("agent-{}", n + 1)});
        if with_text.contains(&l.id) {
            match check(&format!("{}\n{}", l.lesson, l.reason)) {
                Ok(()) => {
                    v["lesson"] = json!(l.lesson);
                    v["reason"] = json!(l.reason);
                }
                Err(e) => held.push((l.id, e.0)),
            }
        }
        lessons.push(v);
    }
    let span = days * time::DAY_MS;
    let u = st.usage_stats(time::now_ms() - span, span, span, None, None)?;
    let mut tools: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
    for (t, n, failed) in &u.tools {
        let e = tools.entry(tool_name(t)).or_default();
        (e.0, e.1) = (e.0 + n, e.1 + failed);
    }
    let mut models: BTreeMap<&str, u64> = BTreeMap::new();
    for (m, t, _) in &u.models {
        // 自訂 endpoint 的 model 名稱可能透露使用者的資訊
        let public = m.strip_prefix("claude-").is_some_and(|r| {
            ["fable-", "opus-", "sonnet-", "haiku-"].iter().any(|f| {
                r.strip_prefix(f)
                    .is_some_and(|v| v.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
            })
        });
        *models.entry(if public { m } else { "other" }).or_default() += crate::tasks::usage_stats::total(t);
    }
    let tools: Vec<Value> = tools
        .iter()
        .map(|(t, (n, failed))| json!({"tool": t, "calls": n, "failed": failed}))
        .collect();
    let troubles: Vec<Value> = st
        .troubles(days, None)?
        .iter()
        .map(|t| json!({"kind": t.fingerprint, "count": t.count, "agents": t.agents.len()}))
        .collect();
    let v = json!({
        "format": 1,
        "uran": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "days": days,
        "troubles": troubles,
        "lessons": lessons,
        "usage": {"sessions": u.session_count, "tokens_by_model": models, "tools": tools},
    });
    Ok((v, held))
}

#[cfg(test)]
mod tests {
    use super::super::chat::tests::{Fake, SERIAL, fake, new_chat, settle, turn};
    use super::*;

    fn tool_use(id: &str, name: &str) -> String {
        json!({"type": "assistant", "message": {"id": format!("m{id}"), "model": "claude-sonnet-5", "usage": {"input_tokens": 1, "output_tokens": 1},
               "content": [{"type": "tool_use", "id": id, "name": name, "input": {}}]}})
        .to_string()
    }

    fn result(id: &str, text: &str, error: bool) -> String {
        json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": id, "is_error": error,
               "content": text}]}})
        .to_string()
    }

    fn fail(w: &mut Watch, id: &str, tool: &str, text: &str) {
        w.feed(&tool_use(id, tool));
        w.feed(&result(id, text, true));
    }

    #[test]
    fn failures_get_fixed_codes_without_their_text() {
        for (text, want) in [
            ("Exit code 1\nthe user denied this tool call", Some("exit")),
            ("Exit code 143\nCommand timed out after 2m 0.0s", Some("timeout")),
            ("Exit code 3\nCommand timed out after 2m 0.0s", Some("exit")),
            (
                "PreToolUse:Bash hook error: uran: `rm x` matches the deny rule Bash(rm *)",
                Some("denied_by_rule"),
            ),
            (
                "Permission for this action was denied by the Claude Code auto mode classifier. Reason: x",
                Some("denied_by_auto_mode"),
            ),
            (
                "Permission for this tool use was denied. The tool use was rejected",
                Some("denied_by_rule"),
            ),
            (
                "<tool_use_error>File has not been read yet. Read it first</tool_use_error>",
                Some("not_read"),
            ),
            ("<tool_use_error>String to replace not found in file.", Some("no_match")),
            // 引用的內容不影響分類
            (
                "<tool_use_error>String to replace not found in file.\nString: hook error, requested permissions, interrupted by a message sent now",
                Some("no_match"),
            ),
            (
                "Permission to use Bash with command echo Command timed out has been denied.",
                Some("denied_by_rule"),
            ),
            (
                "approval 2 was denied: the request was not carried out",
                Some("denied_by_user"),
            ),
            (
                "approval 2 was expired: the request was not carried out",
                Some("permit_expired"),
            ),
            ("<tool_use_error>InputValidationError: Read failed", Some("bad_input")),
            (
                "File has been modified since read, either by the user",
                Some("stale_file"),
            ),
            (
                "Permission to use Bash with command x has been denied.",
                Some("denied_by_rule"),
            ),
            ("the user denied this tool call", Some("denied_by_user")),
            (chat::PARENT_DENIED, Some("denied_by_coordinator")),
            (chat::PERMIT_EXPIRED, Some("permit_expired")),
            ("PreToolUse:Bash hook error: [x]: no", Some("blocked_by_hook")),
            ("Command timed out after 2m", Some("timeout")),
            ("uran core is not reachable", Some("core_unreachable")),
            ("/home/puck/secret.txt: no such file", Some("error")),
            ("", Some("error")),
            (chat::QUESTION_SHOWN, None),
            ("[Request interrupted by user for tool use]", None),
            ("Cancelled: parallel tool call Bash errored", None),
        ] {
            assert_eq!(failure(text), want, "{text}");
        }
        for (tool, want) in [
            ("Bash", "Bash"),
            ("mcp__uran__push", "mcp__uran__push"),
            ("mcp__acme__push", "mcp_other"),
            ("mcp__uran__Acme:x", "mcp_other"),
            ("mcp__uran__acme_project", "mcp_other"),
            ("mcp__uran__", "mcp_other"),
            ("AcmeTool", "other"),
            ("", "other"),
        ] {
            assert_eq!(tool_name(tool), want, "{tool}");
        }
        let miranda = include_str!("../../../moons/miranda/src/mcp.rs");
        let body = &miranda[miranda.find("pub fn tools() -> Value {").unwrap()..];
        let listed: BTreeSet<&str> = body[..body.find("\n}\n").unwrap()]
            .lines()
            .filter_map(|l| l.strip_prefix("            \"name\": \"")?.strip_suffix("\","))
            .collect();
        assert_eq!(BTreeSet::from(URAN_TOOLS), listed);
        assert_eq!(
            turn_code(Some("timed out after 300 minutes"), "x"),
            Some("turn:failed:timeout")
        );
        assert_eq!(turn_code(Some("uran is stopping"), "x"), None);
        for (e, want) in [
            ("lost the agent process", "lost"),
            ("the agent exited (exit status: 1): API Error", "exited"),
            ("the agent reported an error: Prompt is too long", "context_full"),
            ("the agent reported an error: API Error: 529", "api_error"),
            ("the agent reported an error", "agent_error"),
        ] {
            assert_eq!(turn_code(None, e).unwrap(), format!("turn:failed:{want}"), "{e}");
        }
    }

    #[test]
    fn only_rough_turns_ask_and_each_trouble_once_per_chat() {
        let mut w = Watch::default();
        w.feed(&tool_use("a", "Read"));
        w.feed(&result("a", "ok", false));
        fail(&mut w, "b", "Bash", "Exit code 1");
        fail(&mut w, "c", "Edit", "String to replace not found");
        assert!(w.due("chat-a").is_empty(), "two failures are normal");
        // 指令回傳非 0 不記，但算進次數
        assert_eq!(w.incidents(), ["tool:Edit:no_match"]);
        fail(&mut w, "d", "Bash", "Exit code 2");
        let about = w.due("chat-a");
        assert_eq!(about, ["tool:Bash:exit", "tool:Edit:no_match"]);
        w.asked("chat-a", &about);
        assert!(w.due("chat-a").is_empty());
        // 下一個回合：同樣的狀況不再問，新的才問；別的對話照問
        let mut next = Watch::default();
        for id in ["a", "b", "c"] {
            fail(&mut next, id, "Edit", "String to replace not found");
        }
        assert!(next.due("chat-a").is_empty());
        assert_eq!(next.due("chat-b"), ["tool:Edit:no_match"]);
        fail(&mut next, "d", "WebFetch", "Permission to use WebFetch has been denied");
        assert_eq!(
            next.due("chat-a"),
            ["tool:Edit:no_match", "tool:WebFetch:denied_by_rule"]
        );
        // 被拒絕一次就問；subagent 的也算，名稱以它自己的呼叫為準
        let mut sub = Watch::default();
        for l in [
            tool_use("x", "Bash"),
            result("x", "the user denied this tool call", true),
        ] {
            let mut v: Value = serde_json::from_str(&l).unwrap();
            v["parent_tool_use_id"] = json!("p");
            sub.feed(&v.to_string());
        }
        assert_eq!(sub.due("chat-c"), ["tool:Bash:denied_by_user"]);
        // 亂寫的輸出不影響
        for bad in [
            "\"tool_result\"",
            r#"{"type":"user","message":{"content":[{"type":"tool_result","is_error":true}]}}"#,
        ] {
            sub.feed(bad);
        }
        assert_eq!(sub.incidents(), ["tool:Bash:denied_by_user", "tool:other:error"]);
    }

    #[test]
    fn token_heavy_turns_ask_too() {
        let mut w = Watch::default();
        let call = |id: usize, tokens: u64| {
            json!({"type": "assistant", "message": {"id": format!("m{id}"), "model": "claude-opus-5", "content": [],
                   "usage": {"input_tokens": 0, "output_tokens": 0, "cache_read_input_tokens": tokens}}})
            .to_string()
        };
        for i in 0..49 {
            w.feed(&call(i, 100_000));
        }
        assert!(w.due("chat-t").is_empty());
        w.feed(&call(49, 100_000));
        assert_eq!(w.due("chat-t"), ["diag:many_tokens"]);
        // 只用來請 Agent 檢討，不列為待辦
        assert!(w.incidents().is_empty());
    }

    /// 設定檔裡有 `main` 的 home
    fn saved() -> Fake {
        let f = fake(OK);
        f.cfg.save(&f.ctx.home).unwrap();
        f
    }

    fn open(f: &Fake) -> Store {
        Store::open(&f.ctx.home).unwrap()
    }

    fn actor() -> Username {
        Username::parse("puck").unwrap()
    }

    fn add(f: &Fake, text: &str) -> i64 {
        let s = open(f);
        s.lesson_add("main", text, "r").unwrap();
        s.lessons(Some("main")).unwrap().last().unwrap().id
    }

    fn drop_lesson(f: &Fake, name: &str, id: i64) -> OpResult {
        let a = serde_json::from_value(json!({"name": name, "id": id})).unwrap();
        remove(&f.ctx, &Masker::new(&[]), &actor(), &a)
    }

    /// 等待中的檢討核准
    fn ask_approval(f: &Fake, detail: &str) -> i64 {
        open(f)
            .request_approval(0, "main", LESSON_ACTION, detail, "s", detail)
            .unwrap()
    }

    fn approve(f: &Fake, id: i64) -> Result<Option<String>> {
        let s = open(f);
        s.decide(id, true).unwrap();
        super::super::envs::after_approval(&f.ctx, &s, id)
    }

    fn detail(lesson: &str) -> String {
        json!({"lesson": lesson, "reason": "r"}).to_string()
    }

    const OK: &str = r#"echo '{"type":"result","subtype":"success","is_error":false,"result":"done"}'"#;

    #[test]
    fn approved_lessons_are_written_for_the_agent_and_removed_again() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = saved();
        let path = f.ctx.home.path("agents/main/lessons.md");
        let a = ask_approval(&f, &detail("Read a file before editing it."));
        let s = open(&f);
        assert!(super::super::envs::after_approval(&f.ctx, &s, a).unwrap().is_none());
        assert!(!path.exists(), "nothing applies before the user approves");
        assert!(approve(&f, a).unwrap().is_some());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.ends_with("\n- Read a file before editing it.\n"), "{text}");
        assert!(text.contains("grant no permission"));
        assert_eq!(s.approval(a).unwrap().unwrap().status, "used");
        assert!(super::super::envs::after_approval(&f.ctx, &s, a).unwrap().is_none());
        let shown = views(&f.ctx, &Masker::new(&[]), "main").unwrap();
        assert_eq!((shown.len(), shown[0].reason.as_str()), (1, "r"));
        let id = shown[0].id as i64;
        assert!(drop_lesson(&f, "dev", id).is_err() && drop_lesson(&f, "main", id + 1).is_err());
        drop_lesson(&f, "main", id).unwrap();
        assert!(!path.exists());
        let logs = std::fs::read_dir(f.ctx.home.path(crate::audit::HOST_DIR)).unwrap();
        let log: String = logs
            .flatten()
            .map(|e| std::fs::read_to_string(e.path()).unwrap())
            .collect();
        assert!(
            log.contains(r#""action":"lesson_add""#) && log.contains(r#""action":"lesson_remove""#),
            "{log}"
        );
        assert!(
            !log.contains("before editing it"),
            "the text stays out of the audit log"
        );
    }

    /// 沒有則數的上限；放不下 (hook 的輸出會被截斷)、內容不合、Agent 不在的改為拒絕，檔案不變。目的地是 symlink 時不寫過去
    #[test]
    fn an_approval_that_cannot_be_written_changes_nothing() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = saved();
        let s = open(&f);
        let path = f.ctx.home.path("agents/main/lessons.md");
        for n in 0..30 {
            approve(&f, ask_approval(&f, &detail(&format!("{n:02}{}", "一".repeat(280))))).unwrap();
        }
        let before = std::fs::read_to_string(&path).unwrap();
        assert!(before.chars().count() <= MAX_LESSONS && before.lines().count() == 31);
        let outside = s
            .request_approval(0, "gone", LESSON_ACTION, "h", "s", &detail("x"))
            .unwrap();
        // 放不下的留在等待中：移除幾則後可以再核准
        let long = ask_approval(&f, &detail(&"八".repeat(500)));
        assert!(approve(&f, long).unwrap_err().0.contains("remove some first"));
        assert_eq!(s.approval(long).unwrap().unwrap().status, "pending");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        for (id, why) in [
            (ask_approval(&f, r#"{"lesson":"x"}"#), "invalid lesson"),
            (outside, "does not exist"),
        ] {
            let e = approve(&f, id).unwrap_err();
            assert!(e.0.contains(why), "{}", e.0);
            assert_eq!(s.approval(id).unwrap().unwrap().status, "denied");
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        let other = f.ctx.home.path("other");
        std::fs::write(&other, "keep").unwrap();
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&other, &path).unwrap();
        let first = s.lessons(Some("main")).unwrap()[0].id;
        assert!(drop_lesson(&f, "main", first).is_err());
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "keep");
        assert_eq!(s.lessons(None).unwrap().len(), 30);
    }

    /// 任何設定都不能讓檢討自動核准，主對話也不能代核准
    #[test]
    fn only_the_user_decides_lessons() {
        assert!(!crate::permits::ACTIONS.contains(&LESSON_ACTION));
        assert!(!crate::permits::APPROVABLE.contains(&LESSON_ACTION));
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = saved();
        let ap = open(&f).approval(ask_approval(&f, &detail("x"))).unwrap().unwrap();
        let all: Vec<String> = crate::permits::APPROVABLE.iter().map(|a| a.to_string()).collect();
        assert!(!crate::permits::parent_may_approve(&all, &ap));
    }

    /// 有秘密讀不到時無法比對：檢討的文字一律不匯出
    #[test]
    fn an_unreadable_secret_holds_the_lesson_text() {
        use std::os::unix::fs::PermissionsExt;
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = saved();
        crate::secrets::set(&f.ctx.home, "claude-oauth-token", "sk-abcdefghijklmnop").unwrap();
        exportable(&f.ctx, "read the file first").unwrap();
        assert!(exportable(&f.ctx, "use sk-abcdefghijklmnop").is_err());
        let p = crate::secrets::path(&f.ctx.home, "claude-oauth-token").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        let e = exportable(&f.ctx, "read the file first").unwrap_err();
        assert!(
            e.0.contains("claude-oauth-token") && e.0.contains("cannot be read"),
            "{}",
            e.0
        );
    }

    #[test]
    fn exports_leave_out_names_and_unasked_text() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = saved();
        let s = open(&f);
        s.incident_add("tool:Edit:no_match", "main").unwrap();
        let (b, c) = (add(&f, "fine to share"), add(&f, "has acme"));
        add(&f, "kept private");
        let check = |t: &str| {
            if t.contains("acme") {
                Err(Error::new("a name"))
            } else {
                Ok(())
            }
        };
        let (v, held) = export(&s, 30, &[b, c], &check).unwrap();
        let text = v.to_string();
        for private in ["kept private", "acme", "\"main\""] {
            assert!(!text.contains(private), "{private}: {text}");
        }
        assert_eq!(v["lessons"].as_array().unwrap().len(), 3);
        assert_eq!(
            v["troubles"],
            json!([{"kind": "tool:Edit:no_match", "count": 1, "agents": 1}])
        );
        assert!(text.contains("fine to share") && text.contains("agent-1"));
        assert_eq!(held, [(c, "a name".to_string())]);
        let (v, _) = export(&s, 30, &[], &check).unwrap();
        assert!(!v.to_string().contains("fine to share"));
        assert!(export(&s, 30, &[c + 9], &check).is_err());
    }

    /// 假的 claude：三次失敗後等 `out` 出現 (hook 的輸出)，再結束
    const ROUGH: &str = r#"echo '{"type":"system","subtype":"init"}'
for i in 1 2 3; do
echo "{\"type\":\"assistant\",\"message\":{\"id\":\"m$i\",\"content\":[{\"type\":\"tool_use\",\"id\":\"t$i\",\"name\":\"Edit\",\"input\":{}}]}}"
echo "{\"type\":\"user\",\"message\":{\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"t$i\",\"is_error\":true,\"content\":\"String to replace not found\"}]}}"
done
while [ ! -e "$ARGS.out" ]; do sleep 0.05; done
cat "$ARGS.out"
echo '{"type":"result","subtype":"success","is_error":false,"result":"done"}'
cat >/dev/null"#;

    /// 不順的回合：hook 拿到請它檢討的文字 (不變成對話中的訊息)，只送達一次；結束後記成一筆狀況
    #[test]
    fn a_rough_turn_asks_for_a_lesson_through_the_hook() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = fake(ROUGH);
        let s = open(&f);
        let c = new_chat(&f);
        turn(&f, &c, "work").unwrap();
        let ask = |cfg: &Config| {
            let c = s.chat(&c.id).unwrap().unwrap();
            chat::offer(&s, &f.ctx.home, cfg, &c).unwrap()
        };
        let mut off = f.cfg.clone();
        off.agents.get_mut("main").unwrap().retro = false;
        let start = std::time::Instant::now();
        while !s.chat(&c.id).unwrap().unwrap().session_started {
            assert!(start.elapsed() < std::time::Duration::from_secs(5));
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(ask(&off), None, "turned off for the agent");
        // 三次失敗都讀到之後才會請
        let text = loop {
            if let Some(t) = ask(&f.cfg) {
                break t;
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(5));
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert!(
            text.contains("propose_lesson") && text.contains("tool:Edit:no_match"),
            "{text}"
        );
        assert!(!text.contains("New messages arrived"));
        let output = json!({"hookSpecificOutput": {"hookEventName": "PostToolUse", "additionalContext": text}});
        let hook = json!({"type": "system", "subtype": "hook_response", "output": output.to_string()});
        let tmp = f.args.with_extension("tmp");
        std::fs::write(&tmp, format!("{hook}\n")).unwrap();
        std::fs::rename(tmp, f.args.with_extension("out")).unwrap();
        settle(&f, &c.id);
        let events = super::super::chat::tests::events(&f, &c.id);
        assert!(
            !events
                .iter()
                .any(|e| e.text.as_deref().is_some_and(|t| t.contains("propose_lesson")))
        );
        let seen = s.troubles(7, Some("main")).unwrap();
        assert_eq!(
            (seen.len(), seen[0].fingerprint.as_str(), seen[0].count),
            (1, "tool:Edit:no_match", 1)
        );
        let mut same = Watch::default();
        for id in ["a", "b", "c"] {
            fail(&mut same, id, "Edit", "String to replace not found");
        }
        assert!(same.due(&c.id).is_empty(), "delivered: not asked again in this chat");
    }

    /// 只收自己 Environment 送來、受信任、沒有關閉的 session；欄位不多不少
    #[test]
    fn lessons_come_only_from_trusted_sessions_of_the_agent() {
        const SESSION: &str = "0123456789abcdef";
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = saved();
        let s = open(&f);
        let ip = crate::agents::ip_of(&f.cfg.environments, crate::agents::DEFAULT_ENV).unwrap();
        let env = |task: Option<i64>| daemon::Env {
            home: Some(f.ctx.home.clone()),
            sessions_override: Some(vec![super::super::agent::LiveSession {
                pid: 1,
                id: SESSION.into(),
                agent: "main".into(),
                environment: crate::agents::DEFAULT_ENV.into(),
                kind: "agent",
                task,
            }]),
            ..Default::default()
        };
        let args = |lesson: &str| json!({"lesson": lesson, "reason": "why"});
        let go = |env: &daemon::Env, agent: &str, session: &str, source: Option<&str>, a: Value| {
            let a = serde_json::from_value(a).map_err(|e| Error::new(e.to_string()))?;
            propose(&s, env, agent, session, source, a)
        };
        let ok = go(&env(None), "main", SESSION, Some(&ip), args("one\nline\u{202e}")).unwrap();
        // 不等使用者決定 (沒有 `pending_approval`，miranda 就不等)，也不列在這個 session 要接續的核准
        assert!(ok.get("pending_approval").is_none());
        let l = s.approval(ok["approval"].as_i64().unwrap()).unwrap().unwrap();
        assert_eq!((l.status.as_str(), l.agent.as_str(), l.task_id), ("pending", "main", 0));
        assert_eq!(
            l.summary,
            "main proposes a lesson for all its later sessions: one line\nreason: why"
        );
        assert_eq!(s.approval_session(l.id).unwrap().as_deref(), Some(SESSION));
        assert!(s.approvals_of_session("main", SESSION).unwrap().is_empty());
        // 同樣的檢討：等待中沿用，拒絕過、已核准的不能再提
        let again = go(&env(None), "main", SESSION, Some(&ip), args("one line")).unwrap();
        assert_eq!(again["approval"], ok["approval"]);
        s.decide(l.id, false).unwrap();
        let e = go(&env(None), "main", SESSION, Some(&ip), args("one line")).unwrap_err();
        assert!(e.0.contains("turned this lesson down"), "{}", e.0);
        s.lesson_add("main", "known", "r").unwrap();
        assert!(go(&env(None), "main", SESSION, Some(&ip), args("known")).is_err());
        // 變得太大時，摘要寫出大小
        for n in 0..9 {
            s.lesson_add("main", &format!("{n}{}", "x".repeat(499)), "r").unwrap();
        }
        let ok = go(&env(None), "main", SESSION, Some(&ip), args("big")).unwrap();
        let big = s.approval(ok["approval"].as_i64().unwrap()).unwrap().unwrap();
        assert!(big.summary.contains(" characters): big\n"), "{}", big.summary);
        for (agent, session, source) in [
            ("main", SESSION, None),
            ("main", SESSION, Some("10.231.0.99")),
            ("main", "ffffffffffffffff", Some(ip.as_str())),
            ("main", "", Some(ip.as_str())),
            ("dev", SESSION, Some(ip.as_str())),
        ] {
            assert!(
                go(&env(None), agent, session, source, args("b")).is_err(),
                "{agent} {session} {source:?}"
            );
        }
        for (key, value) in [
            ("approval_id", json!(1)),
            ("lesson", json!(" ")),
            ("lesson", json!("x".repeat(MAX_TEXT + 1))),
            ("reason", json!("\u{200b}")),
            ("state", json!("approved")),
        ] {
            let mut a = args("c");
            a[key] = value;
            assert!(go(&env(None), "main", SESSION, Some(&ip), a).is_err(), "{key}");
        }
        let task = s.add("t", "", "user").unwrap();
        s.conn_for_tests()
            .execute("UPDATE tasks SET untrusted = 1 WHERE id = ?1", [task])
            .unwrap();
        let e = go(&env(Some(task)), "main", SESSION, Some(&ip), args("d")).unwrap_err();
        assert!(e.0.contains("untrusted"), "{}", e.0);
        let mut off = f.cfg.clone();
        off.agents.get_mut("main").unwrap().retro = false;
        off.save(&f.ctx.home).unwrap();
        let e = go(&env(None), "main", SESSION, Some(&ip), args("e")).unwrap_err();
        assert!(e.0.contains("agents.main.retro"), "{}", e.0);
        assert_eq!(s.approvals(false).unwrap().len(), 1);
    }
}

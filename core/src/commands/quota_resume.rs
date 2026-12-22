//! 配額用完後續跑 (`docs/tasks.md`「配額用完後續跑」)：headless 回合 (對話、Thread、任務) 因訂閱配額用完而中斷，
//! 或 agent 以 `resume_after_reset` 預約時，記下等待 ([`crate::tasks::quota_waits`])；到重置時刻加
//! [`AFTER_RESET_MS`] 以 `--resume` 續跑同一個 session，送固定的訊息 (期間排入的訊息接在後面)。
//!
//! 配額的資料來自 agent 容器 (stream-json、statusLine)，可以偽造：只決定「什麼時候」續跑一個 core 開過的回合，
//! 重置時間限制在合理範圍內，同一筆最多 [`MAX_ATTEMPTS`] 次；不作為核准或權限的依據。

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::Context;
use super::chat;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::tasks::Status;
use crate::tasks::Store;
use crate::tasks::chats::State;
use crate::tasks::quota_waits::{SOURCE_AGENT, SOURCE_LIMIT, Wait, Window};
use crate::time;

/// 同一筆 (同一個對話) 最多因配額中斷幾次 (第一次加續跑後又被擋的)；超過就不再續跑
pub const MAX_ATTEMPTS: i64 = 3;
/// 重置之後多久續跑 (ms)：重置的時間有幾秒誤差
pub const AFTER_RESET_MS: i64 = 60_000;
/// 同一個 Agent 兩次續跑之間至少隔多久 (避免一次全開把新的配額燒完)
const SPACING: Duration = Duration::from_secs(10);
/// 續跑前的檢查失敗 (容器還沒起來) 時多久後再試
const RETRY_MS: i64 = 60_000;
/// 重置後超過這麼久還沒續跑成的放棄；續跑後一直沒有結果的刪除
const GIVE_UP_MS: i64 = 24 * 3_600_000;
/// agent 預約時該區間至少用到多少 (%)
pub const AGENT_MIN_USED: f64 = 80.0;
/// agent 預約時留下的交接的上限 (字元)
pub const MAX_NOTE: usize = 500;

/// 回合怎麼結束 ([`on_turn_end`])
pub enum End<'a> {
    /// 使用者停止
    UserStop,
    /// 正常結束
    Done,
    /// 失敗：`rejected` 為回合中被配額擋下的事件，`said` 為 claude 回報的錯誤 (都只在 claude 自己回報錯誤時)
    Failed {
        rejected: Option<(Window, u64)>,
        said: &'a str,
    },
}

/// 重置時間是否合理 (同 `quota::Report::check`)：不早於 1 小時前，不晚於區間的長度
fn plausible(window: Window, reset_at: u64, now: u64) -> bool {
    reset_at.saturating_add(3600) >= now && reset_at <= now.saturating_add(window.max_ahead())
}

/// 續跑的時間 (ms)：重置後 [`AFTER_RESET_MS`]
pub fn resume_at(reset_at: u64, now_ms: i64) -> i64 {
    i64::try_from(reset_at)
        .unwrap_or(i64::MAX / 2)
        .saturating_mul(1000)
        .max(now_ms)
        .saturating_add(AFTER_RESET_MS)
}

/// 通知裡的區間名稱
fn label(w: Window) -> &'static str {
    match w {
        Window::FiveHour => "5 小時",
        Window::SevenDay => "每週",
    }
}

/// 續跑時送的固定訊息 (agent 預約時附上它的交接)
pub fn resume_text(w: &Wait) -> String {
    let mut t = format!(
        "[uran] The {} usage limit has reset. Continue from where you stopped; check what is already done before repeating any step (push, comment, task changes).",
        w.window.as_str()
    );
    if let Some(n) = w.note.as_deref().filter(|n| !n.is_empty()) {
        t.push_str("\nYour handoff note: ");
        t.push_str(n);
    }
    t
}

fn audit(ctx: &Context, fields: Value) {
    match crate::audit::Audit::open_host(&ctx.home.root) {
        Ok(a) => a.record("chat", fields),
        Err(e) => dlog!("quota: {}", crate::sanitize::terminal_safe(&e.0)),
    }
}

fn notice(ctx: &Context, chat_id: &str, turn: i64, text: &str) {
    let _ = chat::push(&ctx.home, chat_id, turn, vec![chat::cleaned_event("notice", text)]);
}

/// Agent 的 `quota_resume` (讀不到設定或 Agent 時當 `notify`：不自動開始回合)
fn mode(cfg: Option<&Config>, agent: &str) -> &'static str {
    match cfg.and_then(|c| c.agents.get(agent)).map(|a| a.quota_resume()) {
        Some("auto") => "auto",
        Some("off") => "off",
        _ => "notify",
    }
}

/// 對話正在等配額重置 (還沒續跑)：使用者送出的下一句排入、Thread 的下一句與通知、核准後的接續都等續跑
pub fn holds(s: &Store, chat_id: &str) -> bool {
    // 讀不到時當作在等 (下一輪再看，不在配額用完時開回合)
    s.quota_wait(chat_id).map_or(true, |w| w.is_some_and(|w| !w.resumed))
}

/// 回合結束時 (`chat::finish`，改狀態與交給任務收尾之前)
pub(super) fn on_turn_end(ctx: &Context, chat_id: &str, agent: &str, turn: i64, end: End<'_>) {
    let Ok(s) = Store::open(&ctx.home) else { return };
    let now_ms = time::now_ms();
    let now = u64::try_from(now_ms / 1000).unwrap_or(0);
    let existing = s.quota_wait(chat_id).ok().flatten();
    let (rejected, said) = match end {
        End::UserStop => {
            if existing.is_some() {
                let _ = s.quota_wait_remove(chat_id);
                audit(
                    ctx,
                    json!({"action": "quota_wait_end", "chat": chat_id, "why": "stopped"}),
                );
            }
            return;
        }
        // 續跑的回合完成了；agent 在這個回合預約的 (還沒續跑) 留著
        End::Done => {
            if existing.as_ref().is_some_and(|w| w.resumed) {
                let _ = s.quota_wait_remove(chat_id);
            }
            return;
        }
        End::Failed { rejected, said } => (rejected, said),
    };
    let hit = rejected
        .or_else(|| {
            crate::quota::limit_message(said)
                .then(|| crate::quota::load(&ctx.home).and_then(|q| crate::quota::exhausted(&q, now)))
                .flatten()
        })
        .filter(|(w, r)| plausible(*w, *r, now));
    let Some((window, reset_at)) = hit else {
        // 不是配額：續跑的回合因別的原因失敗，不再續跑 (不重複失敗)
        if existing.as_ref().is_some_and(|w| w.resumed) {
            let _ = s.quota_wait_remove(chat_id);
        }
        return;
    };
    let cfg = Config::load_readonly(&ctx.home).ok();
    let at = resume_at(reset_at, now_ms);
    let when = time::Clock::now().at(at);
    match mode(cfg.as_ref(), agent) {
        "off" => {
            let _ = s.quota_wait_remove(chat_id);
            return;
        }
        "notify" => {
            let _ = s.quota_wait_remove(chat_id);
            notice(
                ctx,
                chat_id,
                turn,
                &format!(
                    "[uran] {} 配額用完，{when} 重置。這個 Agent 設為只通知 (quota_resume = notify)：重置後請自己送出下一句。",
                    label(window)
                ),
            );
            return;
        }
        _ => {}
    }
    let (attempts, source, note, created) = match &existing {
        Some(w) if w.resumed => (w.attempts + 1, SOURCE_LIMIT.to_string(), None, now_ms),
        Some(w) => (w.attempts, w.source.clone(), w.note.clone(), w.created_ms),
        None => (1, SOURCE_LIMIT.to_string(), None, now_ms),
    };
    if attempts > MAX_ATTEMPTS {
        let _ = s.quota_wait_remove(chat_id);
        // 任務照常收尾 (沒有等待：標為 failed)
        notice(
            ctx,
            chat_id,
            turn,
            &format!("[uran] 已因配額中斷 {MAX_ATTEMPTS} 次，不再自動續跑；請自己送出下一句。"),
        );
        audit(
            ctx,
            json!({"action": "quota_wait_end", "chat": chat_id, "why": "attempts"}),
        );
        return;
    }
    let task_id = claimed_task(&s, chat_id, agent);
    let w = Wait {
        chat: chat_id.to_string(),
        agent: agent.to_string(),
        window,
        reset_at,
        resume_ms: at,
        attempts,
        source,
        note,
        task_id,
        resumed: false,
        created_ms: created,
    };
    if let Err(e) = s.quota_wait_put(&w) {
        dlog!("quota: chat {chat_id}: {}", crate::sanitize::terminal_safe(&e.0));
        return;
    }
    notice(
        ctx,
        chat_id,
        turn,
        &format!(
            "[uran] {} 配額用完，{when} 自動續跑 ({attempts}/{MAX_ATTEMPTS})；可在下方取消或立即續跑。",
            label(window)
        ),
    );
    audit(
        ctx,
        json!({"action": "quota_wait", "chat": chat_id, "agent": agent, "window": window.as_str(),
               "reset_at": reset_at, "resume_ms": at, "attempts": attempts, "task": task_id}),
    );
}

/// 對話的任務還是這個 Agent claim 中的：續跑時接著做這個任務 (任務收尾不把它標為 failed)
fn claimed_task(s: &Store, chat_id: &str, agent: &str) -> Option<i64> {
    let c = s.chat(chat_id).ok().flatten()?;
    let t = s.get(c.task_id?).ok().flatten()?;
    (t.status == Status::Claimed && t.claimed_by.as_deref() == Some(agent)).then_some(t.id)
}

/// agent 的 `resume_after_reset`：只在 core 開的回合 (`chat`) 內、該區間用到 [`AGENT_MIN_USED`]% 以上、
/// 這個對話還沒有等待時接受。重置時間取 `quota.json`
#[allow(clippy::too_many_arguments)]
pub fn schedule(
    s: &Store,
    home: &crate::home::Home,
    cfg: &Config,
    agent: &str,
    chat_id: &str,
    window: Window,
    note: Option<String>,
    now_ms: i64,
) -> Result<Value> {
    if mode(Some(cfg), agent) != "auto" {
        return Err(Error::new(
            "resuming after the reset is turned off for you (quota_resume); tell the user instead",
        ));
    }
    let now = u64::try_from(now_ms / 1000).unwrap_or(0);
    let q =
        crate::quota::load(home).ok_or_else(|| Error::new("no quota report yet; uran cannot tell when it resets"))?;
    let w = match window {
        Window::FiveHour => q.report.five_hour.as_ref(),
        Window::SevenDay => q.report.seven_day.as_ref(),
    }
    .filter(|w| w.resets_at > now && plausible(window, w.resets_at, now))
    .ok_or_else(|| Error::new("no current quota report for this window"))?;
    if w.used_percentage < AGENT_MIN_USED {
        return Err(Error::new(format!(
            "the {} window is at {:.0}%: schedule a resume only from {AGENT_MIN_USED:.0}%; keep working",
            window.as_str(),
            w.used_percentage
        )));
    }
    // 續跑的回合中再預約：接著算次數 (不能一直預約下去)
    let attempts = match s.quota_wait(chat_id)? {
        Some(x) if !x.resumed => return Err(Error::new("a resume is already scheduled for this chat")),
        Some(x) => x.attempts + 1,
        None => 1,
    };
    if attempts > MAX_ATTEMPTS {
        return Err(Error::new(format!(
            "this chat was already resumed {MAX_ATTEMPTS} times; finish with a handoff and let the user continue"
        )));
    }
    let at = resume_at(w.resets_at, now_ms);
    let note = note
        .map(|n| chat::mask().field(&chat::cleaned(&n)))
        .map(|n| n.chars().take(MAX_NOTE).collect::<String>());
    s.quota_wait_put(&Wait {
        chat: chat_id.to_string(),
        agent: agent.to_string(),
        window,
        reset_at: w.resets_at,
        resume_ms: at,
        source: SOURCE_AGENT.to_string(),
        note,
        task_id: claimed_task(s, chat_id, agent),
        resumed: false,
        created_ms: now_ms,
        attempts,
    })?;
    Ok(json!({
        "scheduled": true, "window": window.as_str(), "resumes_at_ms": at,
        "next": "Write a short handoff in your reply, then end this turn without further tool calls. uran resumes this session after the reset; the user can cancel it."
    }))
}

/// `usage_report` 的配額：最新一筆的兩個區間、目前被擋的區間 (這個 Agent 有等待中的對話時)、等待中的數量
pub fn view(s: &Store, home: Option<&crate::home::Home>, agent: &str, now_ms: i64) -> Value {
    let now = u64::try_from(now_ms / 1000).unwrap_or(0);
    let q = home.and_then(crate::quota::load);
    let win = |w: Option<&crate::quota::Window>| {
        w.filter(|w| w.resets_at > now)
            .map(|w| json!({"used_pct": w.used_percentage, "resets_at": w.resets_at}))
    };
    let waits: Vec<Wait> = s
        .quota_waits_pending()
        .unwrap_or_default()
        .into_iter()
        .filter(|w| w.agent == agent)
        .collect();
    let limited = waits
        .iter()
        .filter(|w| w.source == SOURCE_LIMIT)
        .map(|w| w.window.as_str())
        .next();
    json!({
        "five_hour": win(q.as_ref().and_then(|q| q.report.five_hour.as_ref())),
        "seven_day": win(q.as_ref().and_then(|q| q.report.seven_day.as_ref())),
        "limited": limited,
        "waiting_chats": waits.len(),
        "updated": q.as_ref().map(|q| q.updated),
        "note": "reported by Claude Code; resume_after_reset schedules this chat to continue after the reset",
    })
}

/// 每個 Agent 上次續跑的時間 ([`SPACING`])
static LAST: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);

/// daemon 的分派迴圈：到期的續跑
pub(super) fn tick(ctx: &Context, s: &Store) {
    let now = time::now_ms();
    if let Err(e) = s.quota_waits_prune(now - GIVE_UP_MS) {
        dlog!("quota: {}", crate::sanitize::terminal_safe(&e.0));
    }
    let Ok(due) = s.quota_waits_due(now) else { return };
    if due.is_empty() {
        return;
    }
    let Ok(cfg) = Config::load_readonly(&ctx.home) else {
        return;
    };
    for w in due {
        resume_one(ctx, &cfg, s, &w, now);
    }
}

fn resume_one(ctx: &Context, cfg: &Config, s: &Store, w: &Wait, now: i64) {
    let drop_with = |turn: i64, why: &str| {
        end(s, w, why);
        notice(ctx, &w.chat, turn, &format!("[uran] 沒有續跑：{why}"));
        audit(ctx, json!({"action": "quota_wait_end", "chat": w.chat, "why": why}));
    };
    let c = match s.chat(&w.chat) {
        Ok(Some(c)) => c,
        Ok(None) => return end(s, w, "the chat no longer exists"),
        Err(_) => return,
    };
    let Some(a) = cfg.agents.get(&w.agent).filter(|_| c.agent == w.agent) else {
        return drop_with(c.turn, "the agent no longer exists");
    };
    if a.quota_resume() != "auto" {
        return drop_with(c.turn, "quota_resume is no longer auto");
    }
    if c.state == State::Closed {
        return drop_with(c.turn, "the chat is archived");
    }
    // 回合進行中 (使用者自己開了回合)、主對話排入 Thread 的一句還沒開始：等它們
    if c.state.active() || chat::running(&c.id) || !c.state.resting() || s.thread_is_queued(&c.id).unwrap_or(true) {
        return;
    }
    let reset_ms = i64::try_from(w.reset_at).unwrap_or(i64::MAX / 2).saturating_mul(1000);
    if now > reset_ms.saturating_add(GIVE_UP_MS) {
        return drop_with(c.turn, "could not resume within a day after the reset");
    }
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let map = last.get_or_insert_with(HashMap::new);
        if map.get(&w.agent).is_some_and(|t| t.elapsed() < SPACING) {
            return;
        }
        map.insert(w.agent.clone(), Instant::now());
    }
    let task = match w.task_id.map(|id| s.get(id)) {
        None => None,
        Some(Ok(Some(t))) if t.status == Status::Claimed && t.claimed_by.as_deref() == Some(w.agent.as_str()) => {
            Some(t)
        }
        Some(Ok(_)) => return drop_with(c.turn, "the task is no longer claimed by this agent"),
        Some(Err(_)) => return,
    };
    if task.is_some() && s.runs_open(&w.agent).is_ok_and(|n| n >= usize::from(a.parallel)) {
        return;
    }
    // 容器、Environment、Thread 的任務、GitLab 的連線與條款：還不能開始時稍後再試
    let checked = super::web_chats::ready(ctx, cfg, &c).and_then(|()| match &task {
        Some(t) => super::web_chats::run_checks(ctx, cfg, t, &w.agent),
        None => Ok(()),
    });
    if let Err(e) = checked {
        dlog!("quota: chat {}: {}", c.id, crate::sanitize::terminal_safe(&e));
        let _ = s.quota_wait_postpone(&w.chat, w.resume_ms, now + RETRY_MS);
        return;
    }
    // 先記為已續跑 (之後的檢查不再擋下這個對話)：被取消或改過時間的不續跑
    if !s.quota_wait_resumed(&w.chat, w.resume_ms).unwrap_or(false) {
        return;
    }
    let text = resume_text(w);
    audit(
        ctx,
        json!({"action": "quota_resume", "chat": w.chat, "agent": w.agent, "window": w.window.as_str(),
               "attempts": w.attempts, "task": w.task_id, "loosening": true}),
    );
    let handled = match task {
        Some(t) => {
            super::web_chats::resume_task(ctx, cfg, s, &w.agent, &t, &c, &text);
            true
        }
        None => super::web_chats::send_queued_with(ctx, cfg, s, &c.id, Some(&text)),
    };
    // 沒有開始回合：之後再試 (別的回合先開始了)，或不再續跑 (開始前就失敗，原因已記在對話)
    let started = chat::running(&c.id) || s.chat(&c.id).ok().flatten().is_some_and(|n| n.turn > c.turn);
    if !started {
        if handled {
            end(s, w, "could not start the turn");
        } else {
            let _ = s.quota_wait_unresume(&w.chat, now + RETRY_MS);
        }
    }
}

/// 不再續跑：刪除等待；等著接著做的任務還是這個 Agent claim 中的標為 failed (不留下沒人做的 claim)
pub fn end(s: &Store, w: &Wait, why: &str) {
    let _ = s.quota_wait_remove(&w.chat);
    if let Some(id) = w.task_id
        && let Ok(Some(t)) = s.get(id)
        && t.status == Status::Claimed
        && t.claimed_by.as_deref() == Some(w.agent.as_str())
        && s.complete(id, &w.agent, Status::Failed, &format!("quota: {why}"))
            .is_ok()
        && t.ext.is_some()
    {
        let _ = s.event(id, "uran", "notice needs-human");
    }
}

/// WebUI 的「立即續跑」：等待中的改成現在 (下一輪分派開始)
pub fn resume_now(s: &Store, chat_id: &str, now_ms: i64) -> Result<bool> {
    match s.quota_wait(chat_id)? {
        Some(w) if !w.resumed => s.quota_wait_postpone(chat_id, w.resume_ms, now_ms),
        _ => Ok(false),
    }
}

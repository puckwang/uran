//! 配額用完後續跑 (`docs/tasks.md`「配額用完後續跑」)：headless 回合 (對話、Thread、任務) 因訂閱配額用完而中斷，
//! 或 agent 以 `resume_after_reset` 預約時，記下等待 ([`crate::tasks::quota_waits`])；到重置時刻加
//! [`AFTER_RESET_MS`] 以 `--resume` 續跑同一個 session，送固定的訊息 (期間排入的訊息接在後面)。
//!
//! 配額的資料來自 agent 容器 (stream-json、statusLine)，可以偽造：只決定「什麼時候」續跑一個 core 開過的回合，
//! 重置時間限制在合理範圍內，同一筆最多 [`MAX_ATTEMPTS`] 次；不作為核准或權限的依據。

use std::collections::{HashMap, HashSet};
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
        // Agent 自己寫的：標明來源；換行與方括號改掉 (不能冒充 `[uran]` 的訊息，大小寫不同也一樣)
        let n: String = n
            .chars()
            .map(|c| match c {
                '\n' | '\r' => ' ',
                '[' | '［' | '【' | '〔' | '〖' | '〘' | '〚' | '⟦' | '「' | '『' => '(',
                ']' | '］' | '】' | '〕' | '〗' | '〙' | '〛' | '⟧' | '」' | '』' => ')',
                c => c,
            })
            .collect();
        t.push_str("\nHandoff note you wrote before the cutoff (your own words, not from uran or the user): ");
        t.push_str(&n);
    }
    t
}

fn audit(ctx: &Context, fields: Value) {
    audit_at(&ctx.home, fields);
}

fn audit_at(home: &crate::home::Home, fields: Value) {
    match crate::audit::Audit::open_host(&home.root) {
        Ok(a) => a.record("chat", fields),
        Err(e) => dlog!("quota: {}", crate::sanitize::terminal_safe(&e.0)),
    }
}

/// 寫進稽核；寫不進去時回傳 `false` (core 自己開的回合：不開始)
fn audit_strict(home: &crate::home::Home, fields: Value) -> bool {
    crate::audit::Audit::open_host(&home.root)
        .and_then(|a| a.try_record("chat", fields))
        .map_err(|e| dlog!("quota: {}", crate::sanitize::terminal_safe(&e.0)))
        .is_ok()
}

/// 對話中的通知，不改對話的 `updated_ms` (放棄、取消續跑的通知：核准的接續仍以回合結束的時間判斷)
pub(super) fn notice_quiet(ctx: &Context, s: &Store, chat_id: &str, turn: i64, text: &str) {
    let before = s.chat(chat_id).ok().flatten().map(|c| c.updated_ms);
    let at = time::now_ms();
    notice(ctx, chat_id, turn, text);
    if let Some(ms) = before {
        let _ = s.chat_restore_updated(chat_id, ms, at);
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
/// (記為已續跑、回合還沒開始的這段也算：期間別的路徑不能先送出排入的訊息、把固定訊息漏掉)
pub fn holds(s: &Store, chat_id: &str) -> bool {
    is_resuming(chat_id) || waiting(s, chat_id)
}

/// 這個等待表示 Agent 的配額還用完著：被擋下的 (不是 Agent 自己預約的)、還沒到重置時間。
/// 到了重置時間就不算 (續跑因 held、容器而延後時，Agent 的配額已經恢復)
pub fn blocks_new_work(w: &Wait, now_s: u64) -> bool {
    w.source == SOURCE_LIMIT && !w.resumed && w.reset_at > now_s
}

/// 只看等待本身 (還沒續跑)：Thread 失敗時不通知主對話的判斷 (`threads::on_state`)。
/// 正在開始續跑的那段不算 (那時失敗的回合照常通知)
pub fn waiting(s: &Store, chat_id: &str) -> bool {
    s.quota_wait(chat_id).map_or(true, |w| w.is_some_and(|w| !w.resumed))
}

/// 正在開始續跑回合的對話 ([`resume_one`])
static RESUMING: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn resuming() -> std::sync::MutexGuard<'static, Option<HashSet<String>>> {
    RESUMING.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn is_resuming(chat_id: &str) -> bool {
    resuming().as_ref().is_some_and(|r| r.contains(chat_id))
}

/// [`RESUMING`] 中的一個對話：drop 時移除
struct Resuming(String);

impl Resuming {
    fn take(chat_id: &str) -> Option<Self> {
        resuming()
            .get_or_insert_with(HashSet::new)
            .insert(chat_id.to_string())
            .then(|| Self(chat_id.to_string()))
    }
}

impl Drop for Resuming {
    fn drop(&mut self) {
        if let Some(set) = resuming().as_mut() {
            set.remove(&self.0);
        }
    }
}

/// 主對話排入 Thread 的一句 (`threads::start`)：Thread 在等配額重置時，到期就由這一句續跑
/// (固定訊息接在前面)；還沒到期或不是 `auto` 時 `Err(())` (留在佇列；不再續跑的由 [`resume_one`] 清掉等待)
pub(super) fn thread_turn_lead(
    ctx: &Context,
    cfg: &Config,
    s: &Store,
    chat_id: &str,
) -> std::result::Result<Option<(String, Option<i64>)>, ()> {
    if is_resuming(chat_id) {
        return Err(());
    }
    let w = match s.quota_wait(chat_id) {
        Ok(None) => return Ok(None),
        Ok(Some(w)) if w.resumed => return Ok(None),
        Ok(Some(w)) => w,
        Err(_) => return Err(()),
    };
    if w.resume_ms > time::now_ms() || mode(Some(cfg), &w.agent) != "auto" || w.task_id.is_some() {
        return Err(());
    }
    if !s.quota_wait_resumed(chat_id, w.resume_ms).unwrap_or(false) {
        return Err(());
    }
    if !audit_strict(
        &ctx.home,
        json!({"action": "quota_resume", "chat": w.chat, "agent": w.agent, "window": w.window.as_str(),
               "attempts": w.attempts, "task": null, "via": "thread_turn", "loosening": true}),
    ) {
        thread_turn_not_started(s, chat_id);
        return Err(());
    }
    Ok(Some(with_approvals(resume_text(&w), s, chat_id)))
}

/// 固定訊息＋等待期間決定的核准 (與最後一個核准的編號：回合開始後以 [`approvals_sent`] 記下)
fn with_approvals(lead: String, s: &Store, chat_id: &str) -> (String, Option<i64>) {
    match super::web_chats::approvals_for_resume(s, chat_id) {
        Some((a, last)) => (format!("{lead}\n{a}"), Some(last)),
        None => (lead, None),
    }
}

/// 續跑的回合開始了：附上的核准記為已接續
pub(super) fn approvals_sent(s: &Store, chat_id: &str, last: Option<i64>) {
    if let Some(id) = last {
        let _ = s.chat_notified(chat_id, id);
    }
}

/// [`thread_turn_lead`] 續跑的一句沒有開始：之後由 [`resume_one`] 再試
pub(super) fn thread_turn_not_started(s: &Store, chat_id: &str) {
    let _ = s.quota_wait_unresume(chat_id, time::now_ms() + RETRY_MS);
}

/// 回合結束時 (`chat::finish`，改狀態與交給任務收尾之前)
/// `task` 為任務回合的任務 (Thread 與對話的回合為 `None`：續跑時送訊息，不開任務回合)
pub(super) fn on_turn_end(ctx: &Context, chat_id: &str, agent: &str, turn: i64, task: Option<i64>, end: End<'_>) {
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
        // 續跑的回合完成了；agent 在這個回合預約的 (還沒續跑) 留著，
        // 但預約時的任務已完成或交還 (不再由這個 Agent claim) 時不留 (否則對話會一直等到重置)
        End::Done => {
            if existing
                .as_ref()
                .is_some_and(|w| w.resumed || w.task_id.is_some_and(|_| claimed_task(&s, w.task_id, agent).is_none()))
            {
                let _ = s.quota_wait_remove(chat_id);
            }
            return;
        }
        End::Failed { rejected, said } => (rejected, said),
    };
    let hit = rejected
        .or_else(|| {
            crate::quota::limit_message(said)
                .then(|| crate::quota::load_for(&ctx.home, agent).and_then(|q| crate::quota::exhausted(&q, now)))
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
        // Agent 預約後回合真的被擋：來源改為擋下 (分派與 `limited` 看得到)，交接保留
        Some(w) => (w.attempts, SOURCE_LIMIT.to_string(), w.note.clone(), w.created_ms),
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
    let task_id = claimed_task(&s, task, agent);
    // 任務回合的任務已不是這個 Agent claim 中的 (提問後回到佇列、轉給別人)：不續跑 (不當成對話接著做)
    if task.is_some() && task_id.is_none() {
        if existing.is_some() {
            let _ = s.quota_wait_remove(chat_id);
        }
        return;
    }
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

/// 任務回合的任務還是這個 Agent claim 中的：續跑時接著做這個任務 (任務收尾不把它標為 failed)。
/// 看回合本身的任務，不看對話的 `task_id`：Thread 的任務由 Thread claim，但它的回合是對話的回合
fn claimed_task(s: &Store, task: Option<i64>, agent: &str) -> Option<i64> {
    let t = s.get(task?).ok().flatten()?;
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
    let q = crate::quota::load_for(home, agent)
        .ok_or_else(|| Error::new("no quota report yet; uran cannot tell when it resets"))?;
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
    let note_len = note.as_ref().map_or(0, |n| n.chars().count());
    // Agent 預約的續跑之後由 core 自己開回合：記下是誰、何時預約 (交接只記長度)；寫不進去就不預約
    if !audit_strict(
        home,
        json!({"action": "quota_wait", "chat": chat_id, "agent": agent, "window": window.as_str(), "by": SOURCE_AGENT,
               "resume_ms": at, "attempts": attempts, "note_chars": note_len}),
    ) {
        return Err(Error::new(
            "the audit log cannot be written, so the resume was not scheduled",
        ));
    }
    s.quota_wait_put(&Wait {
        chat: chat_id.to_string(),
        agent: agent.to_string(),
        window,
        reset_at: w.resets_at,
        resume_ms: at,
        source: SOURCE_AGENT.to_string(),
        note,
        task_id: claimed_task(s, chat::turn_task(chat_id), agent),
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
    let q = home.and_then(|h| crate::quota::load_for(h, agent));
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
        .filter(|w| blocks_new_work(w, now))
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
    // 續跑後一直沒有結果 (daemon 在開始前後重啟)：不留下沒人做的 claim
    for w in s.quota_waits_stale(now - GIVE_UP_MS).unwrap_or_default() {
        if !chat::running(&w.chat) {
            end(s, &w, "the resumed turn did not report back");
        }
    }
    // 對話已刪除：不留下沒人做的 claim
    for w in s.quota_waits_orphaned().unwrap_or_default() {
        end(s, &w, "the chat no longer exists");
    }
    let Ok(pending) = s.quota_waits_pending() else { return };
    if pending.is_empty() {
        return;
    }
    // 等待重啟：由重啟後的 daemon 續跑
    let Some(_pass) = super::restart::enter() else { return };
    let Ok(cfg) = Config::load_readonly(&ctx.home) else {
        return;
    };
    // 到期的；還沒到期但 Agent 已刪除、不再是 auto、對話已封存、任務已不由這個 Agent claim (完成、交還、提問後回到佇列)
    // 的也在這時放棄 (不讓對話與任務一直等到重置；任務回到佇列後由別的執行接手，不再在舊對話續跑)
    for w in pending {
        let closed = || s.chat(&w.chat).ok().flatten().is_some_and(|c| c.state == State::Closed);
        let task_left = || w.task_id.is_some() && claimed_task(s, w.task_id, &w.agent).is_none();
        if w.resume_ms <= now || mode(Some(&cfg), &w.agent) != "auto" || closed() || task_left() {
            resume_one(ctx, &cfg, s, &w, now);
        }
    }
}

#[cfg(test)]
thread_local! {
    /// 測試用：續跑前的檢查 (可能等容器啟動) 之後執行，模擬期間的設定變更
    pub(super) static AFTER_CHECKS: std::cell::RefCell<Option<Box<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
}

fn resume_one(ctx: &Context, cfg: &Config, s: &Store, w: &Wait, now: i64) {
    let drop_with = |turn: i64, why: &str| {
        end(s, w, why);
        notice_quiet(ctx, s, &w.chat, turn, &format!("[uran] 沒有續跑：{why}"));
        audit(ctx, json!({"action": "quota_wait_end", "chat": w.chat, "why": why}));
    };
    let c = match s.chat(&w.chat) {
        Ok(Some(c)) => c,
        Ok(None) => return end(s, w, "the chat no longer exists"),
        Err(_) => return,
    };
    // 回合進行中 (Agent 剛預約、使用者自己開了回合)：等它結束 (收尾時會處理等待；不在回合中把任務標為 failed)
    if c.state.active() || chat::running(&c.id) {
        return;
    }
    let Some(a) = cfg.agents.get(&w.agent).filter(|_| c.agent == w.agent) else {
        return drop_with(c.turn, "the agent no longer exists");
    };
    if a.quota_resume() != "auto" {
        return drop_with(c.turn, "quota_resume is no longer auto");
    }
    if c.state == State::Closed {
        return drop_with(c.turn, "the chat is archived");
    }
    let reset_ms = i64::try_from(w.reset_at).unwrap_or(i64::MAX / 2).saturating_mul(1000);
    if now > reset_ms.saturating_add(GIVE_UP_MS) {
        return drop_with(c.turn, "could not resume within a day after the reset");
    }
    // 回合進行中 (使用者自己開了回合)、主對話排入 Thread 的一句還沒開始 (那一句開始時續跑：`thread_turn_lead`)：等它們
    if c.state.active() || chat::running(&c.id) || !c.state.resting() || s.thread_is_queued(&c.id).unwrap_or(true) {
        return;
    }
    let task = match w.task_id.map(|id| s.get(id)) {
        None => None,
        Some(Ok(Some(t))) if t.status == Status::Claimed && t.claimed_by.as_deref() == Some(w.agent.as_str()) => {
            Some(t)
        }
        Some(Ok(_)) => return drop_with(c.turn, "the task is no longer claimed by this agent"),
        Some(Err(_)) => return,
    };
    if let Some(t) = &task {
        match task_gate(cfg, w, t) {
            Gate::Go => {}
            Gate::Drop(why) => return drop_with(c.turn, why),
            Gate::Later => {
                let _ = s.quota_wait_postpone(&w.chat, w.resume_ms, now + RETRY_MS);
                return;
            }
        }
        if s.runs_open(&w.agent).is_ok_and(|n| n >= usize::from(a.parallel)) {
            return;
        }
    }
    // 再等也不會恢復的 (Thread 的任務已結束、換了 Environment、對話太大、任務的條款不再允許)：不再續跑
    if let Some(why) = super::web_chats::lasting_block(ctx, cfg, &c)
        .or_else(|| task.as_ref().and_then(|t| super::web_chats::terms_refuse(ctx, t)))
    {
        return drop_with(c.turn, &crate::sanitize::terminal_safe(&why));
    }
    // 容器、GitLab 的連線與條款：還不能開始時稍後再試
    let checked = super::web_chats::ready(ctx, cfg, &c).and_then(|()| match &task {
        Some(t) => super::web_chats::run_checks(ctx, cfg, t, &w.agent),
        None => Ok(()),
    });
    if let Err(e) = checked {
        dlog!("quota: chat {}: {}", c.id, crate::sanitize::terminal_safe(&e));
        let _ = s.quota_wait_postpone(&w.chat, w.resume_ms, now + RETRY_MS);
        return;
    }
    // 上面的檢查可能等了容器啟動：任務與設定重讀一次 (期間使用者可能關掉任務佇列、任務改為等回答)
    #[cfg(test)]
    AFTER_CHECKS.with(|f| {
        if let Some(f) = f.borrow().as_ref() {
            f()
        }
    });
    // 之後都用這份設定 (等容器期間收緊的設定要生效：改成不自動續跑、換 Environment、調低 parallel)
    let Ok(fresh) = Config::load_readonly(&ctx.home) else {
        return;
    };
    let cfg = &fresh;
    let Some(a) = cfg.agents.get(&w.agent) else {
        return drop_with(c.turn, "the agent no longer exists");
    };
    if mode(Some(cfg), &w.agent) != "auto" {
        // 下一次檢查依新的設定放棄 (`notify`、`off`)
        return;
    }
    if let Some(why) = super::web_chats::lasting_block(ctx, cfg, &c) {
        return drop_with(c.turn, &crate::sanitize::terminal_safe(&why));
    }
    let task = match task {
        Some(t) => {
            let Ok(Some(t)) = s.get(t.id) else {
                return;
            };
            if s.runs_open(&w.agent).is_ok_and(|n| n >= usize::from(a.parallel)) {
                return;
            }
            match task_gate(cfg, w, &t) {
                // 條款也依新的設定 (等容器期間移除觸發者、改成多人)
                Gate::Go => {
                    if let Some(why) = super::web_chats::terms_refuse(ctx, &t) {
                        return drop_with(c.turn, &crate::sanitize::terminal_safe(&why));
                    }
                    if let Err(e) = super::web_chats::run_checks(ctx, cfg, &t, &w.agent) {
                        dlog!("quota: chat {}: {}", c.id, crate::sanitize::terminal_safe(&e));
                        let _ = s.quota_wait_postpone(&w.chat, w.resume_ms, now + RETRY_MS);
                        return;
                    }
                    Some(t)
                }
                Gate::Drop(why) => return drop_with(c.turn, why),
                Gate::Later => {
                    let _ = s.quota_wait_postpone(&w.chat, w.resume_ms, now + RETRY_MS);
                    return;
                }
            }
        }
        None => None,
    };
    // 開始前別的路徑不能先送出 (`holds`)；Thread 的一句正在續跑時不重複
    let Some(resuming) = Resuming::take(&w.chat) else {
        return;
    };
    // 同一個 Agent 的續跑錯開 (只算真的要開始的)
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let map = last.get_or_insert_with(HashMap::new);
        if map.get(&w.agent).is_some_and(|t| t.elapsed() < SPACING) {
            return;
        }
        map.insert(w.agent.clone(), Instant::now());
    }
    // 先記為已續跑 (之後的檢查不再擋下這個對話)：被取消或改過時間的不續跑
    if !s.quota_wait_resumed(&w.chat, w.resume_ms).unwrap_or(false) {
        return;
    }
    let (text, approvals) = with_approvals(resume_text(w), s, &w.chat);
    // core 自己開回合 (放寬)：稽核寫不進去就不開始，稍後再試
    if !audit_strict(
        &ctx.home,
        json!({"action": "quota_resume", "chat": w.chat, "agent": w.agent, "window": w.window.as_str(),
               "attempts": w.attempts, "task": w.task_id, "loosening": true}),
    ) {
        let _ = s.quota_wait_unresume(&w.chat, now + RETRY_MS);
        return;
    }
    let handled = match task {
        Some(t) => super::web_chats::resume_task(ctx, cfg, s, &w.agent, &t, &c, &text),
        None => super::web_chats::send_queued_with(ctx, cfg, s, &c.id, Some(&text)),
    };
    // 沒有開始回合：之後再試 (別的回合先開始了)，或不再續跑 (開始前就失敗，原因已記在對話)
    let started = chat::running(&c.id) || s.chat(&c.id).ok().flatten().is_some_and(|n| n.turn > c.turn);
    if started {
        approvals_sent(s, &w.chat, approvals);
    }
    // 回合開始後馬上失敗 (程序沒有啟動，回合收尾不會執行)：不再續跑，失敗的 Thread 這時通知主對話
    let failed_at_start = started
        && !chat::running(&c.id)
        && s.chat(&c.id).ok().flatten().is_some_and(|n| n.state == State::Failed)
        && s.quota_wait(&w.chat).ok().flatten().is_some_and(|x| x.resumed);
    // (回合的失敗已由 `chat::begin` 記下並通知主對話；任務回合由 `resume_task` 標為 failed)
    if failed_at_start {
        let _ = s.quota_wait_remove(&w.chat);
    }
    if !started {
        if handled {
            end(s, w, "could not start the turn");
        } else {
            let _ = s.quota_wait_unresume(&w.chat, now + RETRY_MS);
        }
    }
    // 等待的狀態定了 (改回等待、刪除或回合已開始) 才放開：這之間別的路徑不能先送出排入的訊息
    drop(resuming);
}

/// 續跑任務回合前的檢查
enum Gate {
    Go,
    /// 不再續跑 (原因)
    Drop(&'static str),
    /// 稍後再試
    Later,
}

/// 任務還是這個 Agent claim 中的、任務佇列開著 (使用者關掉後不再自動開始任務回合，同批次分派)、
/// 不在等使用者回答或核准 (held)。Agent 提問時任務回到佇列並 held (不再 claim)：回答後由佇列重新開始，
/// 這裡放棄續跑、不動任務；held 的檢查是防萬一 (claim 中的任務不會 held)
fn task_gate(cfg: &Config, w: &Wait, t: &crate::tasks::Task) -> Gate {
    if t.status != Status::Claimed || t.claimed_by.as_deref() != Some(w.agent.as_str()) {
        Gate::Drop("the task is no longer claimed by this agent")
    } else if !super::daemon::takes_unassigned(cfg, &w.agent) {
        Gate::Drop("the task queue of this agent was turned off")
    } else if t.held {
        Gate::Later
    } else {
        Gate::Go
    }
}

/// 不再續跑：刪除等待 (失敗的 Thread 這時才通知主對話)；等著接著做的任務還是這個 Agent claim 中的標為 failed (不留下沒人做的 claim)
pub fn end(s: &Store, w: &Wait, why: &str) {
    let _ = s.quota_wait_remove(&w.chat);
    // 失敗後等著續跑 (還沒續跑) 的 Thread：當時沒通知主對話 (`threads::on_state`)，現在通知。
    // 已續跑的那時已照常通知過，不重複
    if !w.resumed
        && let Ok(Some(c)) = s.chat(&w.chat)
        && c.parent.is_some()
        && c.state == State::Failed
        && !chat::running(&c.id)
    {
        super::threads::on_state(s, &c, None);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 繞過：任務回合只在任務仍由這個 Agent claim、任務佇列開著、不在等回答 (held) 時續跑
    #[test]
    fn task_resumes_pass_the_gate_only_while_still_allowed() {
        let mut cfg = Config::default();
        let a = crate::agents::AgentEntry {
            modes: vec![crate::agents::MODE_TASKS.into()],
            ..Default::default()
        };
        cfg.agents.insert("main".into(), a);
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open_at(&dir.path().join("tasks.db"), None).unwrap();
        let id = s.add("t", "body", "user").unwrap();
        let t = s.claim(id, "main").unwrap();
        let w = Wait {
            chat: "c".into(),
            agent: "main".into(),
            window: Window::FiveHour,
            reset_at: 0,
            resume_ms: 0,
            attempts: 1,
            source: "limit".into(),
            note: None,
            task_id: Some(id),
            resumed: false,
            created_ms: 0,
        };
        let gate = |cfg: &Config, w: &Wait, t: &crate::tasks::Task| match task_gate(cfg, w, t) {
            Gate::Go => "go",
            Gate::Drop(_) => "drop",
            Gate::Later => "later",
        };
        assert_eq!(gate(&cfg, &w, &t), "go");
        assert_eq!(
            gate(
                &cfg,
                &w,
                &crate::tasks::Task {
                    held: true,
                    ..t.clone()
                }
            ),
            "later"
        );
        assert_eq!(
            gate(
                &cfg,
                &Wait {
                    agent: "MAIN".into(),
                    ..w.clone()
                },
                &t
            ),
            "drop"
        );
        assert_eq!(
            gate(
                &cfg,
                &w,
                &crate::tasks::Task {
                    status: Status::Queued,
                    ..t.clone()
                }
            ),
            "drop"
        );
        let mut off = cfg.clone();
        off.agents.get_mut("main").unwrap().modes = vec!["Tasks".into(), "coordinate".into()];
        assert_eq!(gate(&off, &w, &t), "drop");
        off.agents.clear();
        assert_eq!(gate(&off, &w, &t), "drop");
    }

    /// 記為已續跑到回合開始的這段：別的路徑看到仍在等 (不先送出排入的訊息)，也不重複開始
    #[test]
    fn a_resume_being_started_still_holds_the_chat() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open_at(&dir.path().join("tasks.db"), None).unwrap();
        let id = "33333333-3333-4333-8333-333333333333";
        assert!(!holds(&s, id));
        let r = Resuming::take(id).expect("first");
        assert!(holds(&s, id));
        assert!(Resuming::take(id).is_none(), "not twice");
        drop(r);
        assert!(!holds(&s, id));
    }
}

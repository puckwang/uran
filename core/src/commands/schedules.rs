//! 排程 (`docs/web/schedules.md`)：定期排程的執行、agent 的 tool `schedule`、WebUI 的 `schedules.*` 與 `uran schedule`。
//! 稍後喚醒的送達和 Thread 的通知一起，在 [`super::threads`]。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use serde::Deserialize;
use serde_json::{Value, json};
use uran_web_proto::Username;
use uran_web_proto::schedules::{Cron, ScheduleAct, ScheduleDo, ScheduleSave, ScheduleText, ScheduleView};
use uran_web_proto::text::TaskTitle;

use super::chat::{self, Spec};
use super::threads::{self, Origin};
use super::watches;
use super::web::{Masker, OpResult, audit_first, fit, id_i64, internal, load_cfg, to_value};
use super::{Context, agent, hold, web_chats};
use crate::cli::ScheduleCmd;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::features::Feature;
use crate::home::Home;
use crate::permits::{self, Mode};
use crate::tasks::Store;
use crate::tasks::chats::{self, Chat, Transition};
use crate::tasks::schedules::{
    self as store_schedules, Kind, MAX_WAKE_MINUTES, MIN_AGENT_GAP, Pipelines, Recurring, Schedule,
};
use crate::time;

/// Agent 建立定期排程的權限模式 (`permissions.schedule`)：`ask` 時等你啟用
pub const ACTION: &str = "schedule";
/// WebUI 通知的種類
const NOTICE: &str = "schedule";
/// 同時執行的排程回合
pub const MAX_RUNS: usize = 4;
/// 每個排程留在清單上的對話 (更舊的自動封存)
const KEEP_CHATS: usize = 3;
/// 晚了這麼久才算錯過 (分鐘)
const LATE: i64 = 10;

const NO_TIME_ZONE: &str = "the host time zone cannot be read (date +%z), so schedules cannot be timed";

fn wall_now() -> Option<i64> {
    time::host_offset().map(|off| time::wall_minutes(time::now_ms(), off))
}

fn next_wall(cron: &Cron) -> Result<i64> {
    let now = wall_now().ok_or_else(|| Error::new(NO_TIME_ZONE))?;
    cron.next(now).ok_or_else(|| Error::new("cron never matches a date"))
}

/// 當地時間的分鐘 → 時刻 (以現在的時區位移)
fn wall_ms(wall: i64) -> Option<i64> {
    time::host_offset().map(|off| (wall * 60 - off) * 1000)
}

/// 下一次的時刻；沒有啟用時為 None
fn next_ms(s: &Schedule) -> Option<i64> {
    match s.kind {
        Kind::Wake => s.due_ms,
        Kind::Recurring => s.next_wall.filter(|_| s.active()).and_then(wall_ms),
        Kind::Watch => None,
    }
}

fn sha(text: &str) -> String {
    crate::assets::sha256_hex(text.as_bytes())
}

// ---------------------------------------------------------------- 執行定期排程

/// 到時間、還沒開始的排程：daemon 第一次看到時已晚了幾分鐘 (之後等空位、等容器的時間不算錯過)，
/// 以及連續幾次在設定裡找不到它的 Agent
struct Seen {
    next_wall: Option<i64>,
    late: i64,
    missing: u8,
}

static SEEN: Mutex<BTreeMap<i64, Seen>> = Mutex::new(BTreeMap::new());

/// 連續幾秒找不到 Agent 才暫停：改名時設定檔與資料表不是同時寫入
const MISSING_TICKS: u8 = 5;

fn seen() -> std::sync::MutexGuard<'static, BTreeMap<i64, Seen>> {
    SEEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// 記下到時間的排程；回傳是否該因為找不到 Agent 而暫停
fn see(s: &Schedule, wall: Option<i64>, found: bool) -> bool {
    let mut all = seen();
    let e = all.entry(s.id).or_insert(Seen {
        next_wall: None,
        late: 0,
        missing: 0,
    });
    if e.next_wall != s.next_wall {
        e.next_wall = s.next_wall;
        e.late = wall.zip(s.next_wall).map_or(0, |(now, at)| now - at);
    }
    e.missing = if found { 0 } else { e.missing.saturating_add(1) };
    e.missing >= MISSING_TICKS
}

/// 有定期排程到時間的 Environment (每秒)。也結算已結束的執行，並丟棄已封存對話的稍後喚醒。功能關閉時只做後兩件
pub(super) fn due_environments(store: &Store, cfg: &Config) -> BTreeSet<String> {
    let log = |e: Error| dlog!("schedules: {}", crate::sanitize::terminal_safe(&e.0));
    if let Err(e) = store.wakes_sweep() {
        log(e);
    }
    for s in store.schedules_settle().unwrap_or_default() {
        failed(store, &s, "the turn failed; open the chat to see why");
    }
    if !Feature::Schedules.on(cfg) {
        return BTreeSet::new();
    }
    let wall = wall_now();
    if let Some(w) = wall
        && let Err(e) = store.schedules_fix_clock(w)
    {
        log(e);
    }
    let mut envs = BTreeSet::new();
    let due = store.schedules_due(wall).unwrap_or_default();
    seen().retain(|id, _| due.iter().any(|s| s.id == *id));
    for s in due {
        let agent = cfg.agents.get(&s.agent);
        let gone = see(&s, wall, agent.is_some());
        if let Some(a) = agent {
            envs.insert(a.environment.clone());
        } else if gone {
            let why = "its agent does not exist";
            if store.schedule_stop(s.id, why).unwrap_or(false) {
                let text = format!("schedule {} \"{}\" was paused: {why}", s.id, s.title);
                let _ = store.notice_add(&s.agent, NOTICE, &text, None);
            }
        }
    }
    envs
}

/// 記下失敗；連續失敗而暫停時通知
fn failed(store: &Store, s: &Schedule, why: &str) {
    match store.schedule_failed(s.id, why) {
        Ok(true) => {
            let _ = store.notice_add(
                &s.agent,
                NOTICE,
                &format!(
                    "schedule {} \"{}\" was paused after {} failures in a row: {why}",
                    s.id,
                    s.title,
                    store_schedules::MAX_FAILS
                ),
                None,
            );
        }
        Ok(false) => {}
        Err(e) => dlog!("schedule {}: {}", s.id, crate::sanitize::terminal_safe(&e.0)),
    }
}

/// 正在開始、還沒算進 `chats` 狀態的排程回合
static STARTING: Mutex<usize> = Mutex::new(0);

/// 佔住一個名額 (`starting`：正在開始的數量)；滿了為 None
pub(super) struct Slot(&'static Mutex<usize>);

impl Slot {
    pub(super) fn take(
        starting: &'static Mutex<usize>,
        active: impl FnOnce() -> Result<usize>,
        max: usize,
    ) -> Option<Slot> {
        let mut n = starting.lock().unwrap_or_else(|e| e.into_inner());
        let active = active().ok()?;
        (*n + active < max).then(|| {
            *n += 1;
            Slot(starting)
        })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
    }
}

/// 到時間的排程晚了幾分鐘 (daemon 看過的以第一次看到時計)；還沒到時間時為 `None`
fn lateness(s: &Schedule, wall: Option<i64>) -> Option<i64> {
    let (at, now) = (s.next_wall?, wall?);
    (s.active() && at <= now).then(|| {
        seen()
            .get(&s.id)
            .filter(|e| e.next_wall == s.next_wall)
            .map_or(now - at, |e| e.late)
    })
}

/// 等待重啟：到時間的定期排程標為要執行，重啟後補上 (不因為等太久算成錯過)
pub(super) fn hold_due(ctx: &Context, env: &str) {
    let (Ok(store), Ok(cfg)) = (Store::open(&ctx.home), Config::load_readonly(&ctx.home)) else {
        return;
    };
    if !Feature::Schedules.on(&cfg) {
        return;
    }
    let wall = wall_now();
    for s in store.schedules_due(wall).unwrap_or_default() {
        // 已經錯過的 (例如睡眠期間到時間) 照常記為錯過，不補上
        let missed = !s.catch_up && lateness(&s, wall).is_some_and(|late| late > LATE);
        if !s.run_now && !missed && cfg.agents.get(&s.agent).is_some_and(|a| a.environment == env) {
            let _ = store.schedule_hold_restart(s.id);
        }
    }
}

/// 執行一個 Environment 到時間的定期排程
pub(super) fn run_due(ctx: &Context, cfg: &Config, store: &Store, env: &str) {
    if !Feature::Schedules.on(cfg) {
        return;
    }
    let wall = wall_now();
    for s in store.schedules_due(wall).unwrap_or_default() {
        if cfg.agents.get(&s.agent).is_none_or(|a| a.environment != env) {
            continue;
        }
        // 等容器可以用；使用者剛按「立即執行」(WebUI 或 CLI) 的不等
        if hold::waiting(&hold_key(&s)) && (s.held || !s.run_now) {
            continue;
        }
        // 名額滿了：留在表裡，下一秒再看
        let Some(_slot) = Slot::take(&STARTING, || store.schedule_runs_active(), MAX_RUNS) else {
            return;
        };
        run(ctx, cfg, store, &s, wall);
    }
}

fn run(ctx: &Context, cfg: &Config, store: &Store, s: &Schedule, wall: Option<i64>) {
    let due = lateness(s, wall);
    let next = match (due, wall) {
        (Some(_), Some(now)) => match s.cron.as_deref().map(Cron::parse) {
            Some(Ok(c)) => c.next(now),
            _ => {
                let _ = store.schedule_pause(s.id, Some("its cron expression is not valid"));
                return;
            }
        },
        // 立即執行：不影響下一次的時間
        _ => s.next_wall,
    };
    // 先推進再執行：中途當機時這一次不補，也不會重複執行
    match store.schedule_claim(s, next) {
        Ok(true) => {}
        Ok(false) => return,
        Err(e) => {
            dlog!("schedule {}: {}", s.id, crate::sanitize::terminal_safe(&e.0));
            return;
        }
    }
    if let Some(late) = due.filter(|late| *late > LATE && !s.catch_up && !s.run_now) {
        let _ = store.schedule_not_run(s.id, "missed", &format!("{late} minutes late"));
        return;
    }
    let running = s.same_chat || s.last_result.as_deref() == Some("started");
    if running && last_chat(store, s).is_some_and(|c| c.state.active()) {
        let _ = store.schedule_not_run(
            s.id,
            "skipped",
            "a run was skipped because the previous one was still going",
        );
        return;
    }
    // 要接續的對話還在等核准 (或它的接續)：先開回合就接續不到
    if last_chat(store, s)
        .is_some_and(|c| reusable(cfg, store, s, &c) && threads::awaits_approval(store, &c).unwrap_or(true))
    {
        let _ = store.schedule_not_run(
            s.id,
            "skipped",
            "a run was skipped because the previous one still waits for an approval",
        );
        return;
    }
    // 要接續的對話在等配額重置後續跑：先開回合會搶在續跑前面 (同一份配額也還不能用)
    if last_chat(store, s).is_some_and(|c| reusable(cfg, store, s, &c) && super::quota_resume::holds(store, &c.id)) {
        let _ = store.schedule_not_run(
            s.id,
            "skipped",
            "a run was skipped because the previous one waits for the quota to reset",
        );
        return;
    }
    let started = start(ctx, cfg, store, s);
    // 容器暫時不能用：這一次留著，之後再試 (下一次的時間已經往後推，不影響)；期間暫停、刪除了就不再執行。
    // 暫停中的排程被要求立即執行時不留：沒有地方能取消，直接回報失敗
    if s.active()
        && started
            .as_ref()
            .is_err_and(|why| hold::keep(store, &hold_key(s), &s.agent, why))
    {
        if !store.schedule_hold(s).unwrap_or(false) {
            hold::done(&hold_key(s));
        }
        return;
    }
    hold::done(&hold_key(s));
    if let Err(why) = started {
        failed(store, s, &crate::sanitize::terminal_safe(&why));
    }
}

/// 編號可能重複使用，加上建立的時間
fn hold_key(s: &Schedule) -> String {
    format!("schedule:{}:{}", s.id, s.created_ms)
}

fn last_chat(store: &Store, s: &Schedule) -> Option<Chat> {
    s.last_chat.as_deref().and_then(|c| store.chat(c).ok().flatten())
}

/// 接續上一次的對話：還開著、回合已結束、沒有處理過不受信任的任務、Agent 與 Environment 都沒變
fn reusable(cfg: &Config, store: &Store, s: &Schedule, c: &Chat) -> bool {
    s.same_chat
        && c.state.resting()
        && c.agent == s.agent
        && cfg.agents.get(&c.agent).is_some_and(|a| a.environment == c.environment)
        && !store.chat_tainted(&c.id).unwrap_or(true)
}

/// 開始這一次的回合：新對話，或接續上一次的
fn start(ctx: &Context, cfg: &Config, store: &Store, s: &Schedule) -> std::result::Result<(), String> {
    let text = |e: Error| e.0;
    web_chats::check_agent(ctx, cfg, &s.agent)?;
    // 等容器啟動的期間可能刪除、暫停或換了 Agent (不執行)，或改了內容 (用新的)
    let now = store.schedule(s.id).map_err(text)?;
    let Some(s) = now.filter(|n| n.state == s.state && n.agent == s.agent) else {
        return Ok(());
    };
    let s = &s;
    let again = last_chat(store, s).filter(|c| reusable(cfg, store, s, c));
    let id = match &again {
        Some(c) => c.id.clone(),
        None => chat::new_uuid().map_err(text)?,
    };
    record(
        &ctx.home,
        json!({"action": "run", "via": "daemon", "id": s.id, "agent": s.agent, "chat": id, "by_agent": s.by_agent,
               "sha256": sha(&s.text), "bytes": s.text.len(), "loosening": true}),
    )
    .map_err(text)?;
    let c = match again {
        Some(c) => c,
        None => store
            .chat_create(&id, &s.agent, &cfg.agents[&s.agent].environment, "web", None, &s.title)
            .map_err(text)?,
    };
    store.chat_set_schedule(&c.id, s.id).map_err(text)?;
    let notice = shown("schedule", &s.title);
    let started = chat::begin(
        ctx,
        cfg,
        Spec {
            chat: &c,
            session: agent::new_session_id(),
            kind: agent::SessionKind::Chat,
            web: true,
            user_text: Some(&s.text),
            // Agent 自己寫的不顯示成使用者說的
            from: s.by_agent.then_some(s.agent.as_str()),
            notice: Some(&notice),
            command: false,
            prompt: run_prompt(s),
            task: None,
            untrusted: false,
            light: false,
        },
    );
    match started {
        Err(e) if !chat::started(&e.0) => {
            // 新對話還沒有任何回合：不留在清單上
            if c.turn == 0 {
                let _ = store.chat_transition(&c.id, Transition::Close);
            }
            Err(e.0)
        }
        // 開始後才失敗的由對話的狀態結算
        _ => {
            store.schedule_started(s.id, &c.id).map_err(text)?;
            archive_old(ctx, store, s.id);
            Ok(())
        }
    }
}

/// 封存這個排程較舊的對話
fn archive_old(ctx: &Context, store: &Store, id: i64) {
    for old in store.schedule_old_chats(id, KEEP_CHATS).unwrap_or_default() {
        let done = record(
            &ctx.home,
            json!({"action": "archive", "via": "daemon", "id": id, "chat": old}),
        )
        .and_then(|()| store.chat_transition(&old, Transition::Close))
        .and_then(|_| threads::on_close(store, &old));
        if let Err(e) = done {
            dlog!("chat {old}: {}", crate::sanitize::terminal_safe(&e.0));
        }
    }
}

fn run_prompt(s: &Schedule) -> String {
    let who = if s.by_agent {
        "The text below was written by you (this agent) in an earlier chat, not by the user."
    } else {
        "The user wrote the text below when they set up the schedule."
    };
    format!(
        "You are in a uran WebUI chat started by the schedule \"{}\" ({}, host local time), not by a message sent just \
         now. {who} The user may be away: permission prompts nobody answers are denied after 10 minutes, so do what you \
         can without them. End with a short summary of the result for the user to read later.\n\n{}",
        s.title,
        s.cron.as_deref().unwrap_or("run once"),
        s.text
    )
}

/// 對話內顯示的通知：`schedule:<標題>`、`flow:<步驟>`、`wake:<標題>`、`watch:<標題>` (WebUI 顯示為圖示與標題)
pub(super) fn shown(kind: &str, title: &str) -> String {
    format!("{kind}:{title}")
}

fn record(home: &Home, fields: Value) -> Result<()> {
    crate::audit::Audit::open_host(&home.root)
        .and_then(|a| a.try_record("schedule", fields))
        .map_err(|_| Error::new("the audit log cannot be written, so the operation was refused"))
}

// ---------------------------------------------------------------- agent 的 tool

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum ToolArgs {
    Wake {
        minutes: i64,
        text: ScheduleText,
    },
    Recurring {
        title: TaskTitle,
        text: ScheduleText,
        cron: Cron,
        #[serde(default)]
        same_chat: bool,
    },
    /// `reviewer`、`mrs` 恰好一個；`pipelines` 只用於 `mrs`
    Watch {
        #[serde(default)]
        reviewer: Option<String>,
        #[serde(default)]
        mrs: Option<Vec<String>>,
        #[serde(default)]
        pipelines: Pipelines,
        text: ScheduleText,
    },
    List {},
    Cancel {
        id: i64,
    },
}

/// `schedule`：稍後喚醒這段對話、建立定期排程、盯 MR、列出與取消。只給 WebUI 對話的回合；處理過不受信任任務的對話不能用
/// (外部人寫的內容不能藉排程在之後的回合執行)
pub(super) fn tool(
    store: &Store,
    home: &Home,
    cfg: &Config,
    from: &Origin,
    resolve: watches::Resolve,
    a: Value,
) -> Result<Value> {
    let c = threads::calling_chat(store, cfg, from)?;
    if c.origin != "web" {
        return Err(Error::new("schedule only works in a chat started in the WebUI"));
    }
    if store.chat_tainted(&c.id)? {
        return Err(Error::new(
            "this chat handled an untrusted task, so it cannot schedule work",
        ));
    }
    // 任務回合結束時任務就要有結果：不能約之後再繼續
    if store.auto_runs(true, 1000)?.iter().any(|r| r.session == from.session) {
        return Err(Error::new(
            "schedule does not work in a task turn; finish the task with complete_task",
        ));
    }
    let a: ToolArgs = serde_json::from_value(a).map_err(|e| Error::new(format!("invalid arguments: {e}")))?;
    let agent = from.agent;
    let audit = |mut v: Value| {
        v["via"] = json!("agent");
        v["agent"] = json!(agent);
        v["chat"] = json!(c.id);
        record(home, v)
    };
    // 稍後喚醒屬於對話；列出與取消一律可用
    if matches!(a, ToolArgs::Recurring { .. } | ToolArgs::Watch { .. }) {
        Feature::Schedules.require(cfg)?;
    }
    match a {
        ToolArgs::Wake { minutes, text } => {
            if !(1..=MAX_WAKE_MINUTES).contains(&minutes) {
                return Err(Error::new(format!("minutes must be 1 to {MAX_WAKE_MINUTES}")));
            }
            let text = chat::mask().stored(text.as_str());
            audit(json!({"action": "wake", "minutes": minutes, "sha256": sha(&text), "bytes": text.len()}))?;
            let due = time::now_ms() + minutes * 60_000;
            let id = store.wake_set(&c.id, agent, &text, due, cfg.web.self_wakes)?;
            Ok(json!({"id": id, "at": local(Some(due)),
                "note": "End your turn now; uran starts a turn in this chat at that time with your text."}))
        }
        ToolArgs::Recurring {
            title,
            text,
            cron,
            same_chat,
        } => {
            let next = next_wall(&cron)?;
            if cron.min_gap(next - 1) < MIN_AGENT_GAP {
                return Err(Error::new(format!(
                    "a schedule you create must be at least {MIN_AGENT_GAP} minutes apart; ask the user to add a more \
                     frequent one"
                )));
            }
            let (state, mode) = initial_state(store, cfg, &c)?;
            let title = chats::title_of(&chat::masked_title(title.as_str()));
            let text = chat::mask().stored(text.as_str());
            audit(
                json!({"action": "add", "title_sha256": sha(&title), "cron": cron.as_str(), "state": state,
                         "sha256": sha(&text), "bytes": text.len(), "loosening": true}),
            )?;
            let r = Recurring {
                agent,
                title: &title,
                text: &text,
                cron: &cron,
                same_chat,
                catch_up: true,
            };
            let id = store.schedule_add(&r, next, state, true)?;
            if state == "proposed" || mode == Mode::Notify {
                let what = if state == "proposed" {
                    "proposed schedule"
                } else {
                    "added schedule"
                };
                store.notice_add(
                    agent,
                    NOTICE,
                    &format!("{agent} {what} {id} \"{title}\" ({})", cron.as_str()),
                    None,
                )?;
            }
            Ok(if state == "proposed" {
                json!({"id": id, "state": state,
                    "note": "It does not run until the user enables it on the WebUI's Schedules page. Tell the user."})
            } else {
                json!({"id": id, "state": state, "next": local(wall_ms(next))})
            })
        }
        ToolArgs::Watch {
            reviewer,
            mrs,
            pipelines,
            text,
        } => {
            // Thread 等變動時不算做完，會卡住主對話的收尾
            if c.parent.is_some() {
                return Err(Error::new(
                    "watch only works in the coordinator chat, not in a thread; report what to watch instead",
                ));
            }
            if pipelines != Pipelines::Off {
                // 等人審查的清單沒有 pipeline，要逐一查
                if mrs.is_none() {
                    return Err(Error::new("pipelines works with mrs only: name the merge requests"));
                }
                let allowed = cfg.web.watch_pipelines;
                if pipelines.and(allowed) != pipelines {
                    return Err(Error::new(format!(
                        "the user allows wakes for pipelines: {} (web.watch_pipelines); leave pipelines out or stay \
                         within that",
                        allowed.as_str()
                    )));
                }
            }
            let on = match (reviewer, mrs) {
                (Some(r), None) => watches::On::Reviewer(r),
                (None, Some(m)) if m.len() <= store_schedules::MAX_WATCH_MRS => {
                    watches::On::Mrs(m.iter().map(|t| threads::parse_target(t)).collect::<Result<_>>()?)
                }
                (None, Some(_)) => {
                    return Err(Error::new(format!(
                        "mrs must list 1 to {} merge requests",
                        store_schedules::MAX_WATCH_MRS
                    )));
                }
                _ => return Err(Error::new("give reviewer or mrs, not both")),
            };
            let on = resolve(on)?;
            let (state, mode) = initial_state(store, cfg, &c)?;
            let text = chat::mask().stored(text.as_str());
            let what = watches::describe(&on);
            audit(
                json!({"action": "watch", "on": what, "pipelines": pipelines.as_str(), "state": state, "sha256": sha(&text), "bytes": text.len(),
                         "loosening": true}),
            )?;
            let id = store.watch_new(&c.id, agent, &on, pipelines, &text, state)?;
            if state == "proposed" || mode == Mode::Notify {
                let verb = if state == "proposed" { "proposed" } else { "added" };
                let title: String = what.chars().take(120).collect();
                store.notice_add(agent, NOTICE, &format!("{agent} {verb} watch {id}: {title}"), None)?;
            }
            let note = if state == "proposed" {
                "It does nothing until the user enables it on the WebUI's Schedules page. Tell the user. After that, \
                 uran checks every 2 minutes and starts a turn in this chat only when something changed."
            } else {
                "uran checks every 2 minutes and starts a turn in this chat only when something changed. What is open \
                 now is the baseline: handle it yourself in this turn if needed. Do not poll or set wakes for it."
            };
            Ok(json!({"id": id, "state": state, "on": what, "pipelines": pipelines.as_str(), "note": note}))
        }
        ToolArgs::List {} => {
            let list: Vec<Value> = store
                .schedules()?
                .iter()
                .filter(|s| visible(s, agent, &c.id))
                .map(|s| {
                    json!({"id": s.id, "kind": s.kind.as_str(), "on": s.watch.as_ref().map(watches::describe),
                        "pipelines": s.watch.as_ref().map(|_| s.pipelines.and(cfg.web.watch_pipelines).as_str()), "title": s.title, "text": chat::mask().editable(&s.text),
                        "cron": s.cron, "state": s.state, "next": local(next_ms(s)), "last_result": s.last_shown().0,
                        "note": s.note, "can_cancel": s.by_agent})
                })
                .collect();
            Ok(json!({"schedules": list}))
        }
        ToolArgs::Cancel { id } => {
            // 不是自己的與不存在的同一句 (不透露其他 Agent 的排程)
            let s = store
                .schedule(id)?
                .filter(|s| visible(s, agent, &c.id))
                .ok_or_else(|| Error::new(format!("you have no schedule {id}")))?;
            if !s.by_agent {
                return Err(Error::new(format!(
                    "schedule {id} belongs to the user; only they can remove it"
                )));
            }
            audit(json!({"action": "remove", "id": id}))?;
            store.schedule_remove(id)?;
            Ok(json!({"id": id, "canceled": true}))
        }
    }
}

/// Agent 建立的定期排程、盯 MR 的狀態，與權限模式。排程開的對話 (含它的 Thread) 再建立會自己繁殖：一律等使用者啟用
fn initial_state(store: &Store, cfg: &Config, c: &Chat) -> Result<(&'static str, Mode)> {
    let root = store.chat_root(&c.id)?;
    let nested = store.chat_schedule(&root.id)?.is_some();
    let mode = permits::action_mode(cfg, ACTION);
    Ok((if mode.runs() && !nested { "active" } else { "proposed" }, mode))
}

/// agent 看得到的：這段對話的稍後喚醒與盯的 MR、自己的定期排程
fn visible(s: &Schedule, agent: &str, chat: &str) -> bool {
    match s.kind {
        Kind::Wake | Kind::Watch => s.chat.as_deref() == Some(chat),
        Kind::Recurring => s.agent == agent,
    }
}

/// 給 agent 與 CLI 看的當地時間
pub(super) fn local(ms: Option<i64>) -> Option<String> {
    Some(time::local(ms?, time::host_offset()?))
}

// ---------------------------------------------------------------- WebUI

fn store(ctx: &Context) -> std::result::Result<Store, String> {
    Store::open(&ctx.home).map_err(internal)
}

pub(super) fn list(ctx: &Context, mask: &Masker) -> OpResult {
    let st = store(ctx)?;
    let allowed = load_cfg(ctx)?.web.watch_pipelines;
    let mut out = Vec::new();
    for s in st.schedules().map_err(internal)? {
        let (result, chat) = s.last_shown();
        let last_result = result.map(String::from);
        let last = match chat {
            Some(c) => st.chat(c).map_err(internal)?,
            None => None,
        };
        out.push(ScheduleView {
            id: s.id.max(0) as u64,
            kind: s.kind.as_str().into(),
            on: s.watch.as_ref().map(|w| mask.field(&watches::describe(w))),
            pipelines: Some(s.pipelines.and(allowed))
                .filter(|p| *p != Pipelines::Off)
                .map(|p| p.as_str().into()),
            next_ms: next_ms(&s),
            title: mask.field(&s.title),
            text: mask.editable(&s.text),
            note: s.note.as_deref().map(|n| mask.field(n)),
            last_chat_state: last.as_ref().map(|c| c.state.as_str().to_string()),
            last_chat: last.map(|c| c.id),
            agent: s.agent,
            chat: s.chat,
            cron: s.cron,
            state: s.state,
            same_chat: s.same_chat,
            catch_up: s.catch_up,
            by_agent: s.by_agent,
            created_ms: s.created_ms,
            last_ms: s.last_ms,
            last_result,
        });
    }
    to_value(fit(out.into_iter()))
}

/// 新增或修改 (修改不改變啟用與否)
pub(super) fn save(ctx: &Context, mask: &Masker, actor: &Username, a: &ScheduleSave) -> OpResult {
    let cfg = load_cfg(ctx)?;
    Feature::Schedules.require(&cfg).map_err(|e| e.0)?;
    let st = store(ctx)?;
    let old = match a.id {
        Some(id) => Some(find(&st, id_i64(id))?),
        None => None,
    };
    if let Some(s) = old.as_ref().filter(|s| s.kind != Kind::Recurring) {
        return Err(format!("a {} cannot be edited", s.kind.as_str()));
    }
    let text = a.text.as_str();
    if let Some(o) = &old {
        mask.check_edit(&o.text, text)?;
    }
    if !cfg.agents.contains_key(a.agent.as_str()) {
        return Err(format!("agent {} does not exist", a.agent.as_str()));
    }
    let next = next_wall(&a.cron).map_err(|e| e.0)?;
    let title = chats::title_of(&chat::masked_title(a.title.as_str()));
    let r = Recurring {
        agent: a.agent.as_str(),
        title: &title,
        text,
        cron: &a.cron,
        same_chat: a.same_chat,
        catch_up: a.catch_up,
    };
    audit_first(
        ctx,
        "schedule",
        Some(actor),
        json!({"action": if old.is_some() { "edit" } else { "add" }, "id": old.as_ref().map(|s| s.id), "agent": r.agent,
               "cron": a.cron.as_str(), "sha256": sha(text), "bytes": text.len(), "loosening": true}),
    )?;
    let id = match old {
        Some(s) => {
            if !st.schedule_update(s.id, &r, next).map_err(internal)? {
                return Err(format!("schedule {} does not exist", s.id));
            }
            s.id
        }
        None => st.schedule_add(&r, next, "active", false).map_err(|e| e.0)?,
    };
    Ok(json!({"id": id}))
}

fn find(st: &Store, id: i64) -> std::result::Result<Schedule, String> {
    st.schedule(id)
        .map_err(internal)?
        .ok_or_else(|| format!("schedule {id} does not exist"))
}

pub(super) fn act(ctx: &Context, mask: &Masker, actor: &Username, a: &ScheduleAct) -> OpResult {
    let st = store(ctx)?;
    let s = find(&st, id_i64(a.id))?;
    check(ctx, &st, &s, a.action).map_err(|e| mask.field(&e.0))?;
    audit_first(ctx, "schedule", Some(actor), fields(&s, a.action))?;
    apply(&st, &s, a.action).map_err(|e| mask.field(&e.0))?;
    Ok(json!({}))
}

// ---------------------------------------------------------------- 動作 (WebUI 與 CLI 共用)

fn fields(s: &Schedule, act: ScheduleDo) -> Value {
    json!({"action": act, "id": s.id, "agent": s.agent, "chat": s.chat,
           "loosening": matches!(act, ScheduleDo::Resume | ScheduleDo::Run)})
}

/// 還原後暫停的排程與 MR 監看：使用者選擇繼續。已經從排程頁啟用或移除的不用再做
pub(super) fn resume(ctx: &Context, st: &Store, id: i64) -> Result<()> {
    let Some(s) = st.schedule(id)?.filter(|s| !s.active()) else {
        return Ok(());
    };
    check(ctx, st, &s, ScheduleDo::Resume)?;
    apply(st, &s, ScheduleDo::Resume)
}

/// 能不能做 (寫稽核之前)
fn check(ctx: &Context, st: &Store, s: &Schedule, act: ScheduleDo) -> Result<()> {
    let refused = |why: &str| Err(Error::new(format!("schedule {}: {why}", s.id)));
    match act {
        ScheduleDo::Remove => Ok(()),
        // 核准還沒決定時喚醒開始不了 (`threads::due_wakes`)：說明原因，時間不變。決定了而還沒接續的照常接受，
        // 接續之後就喚醒 (有沒有接續只有 daemon 知道，CLI 也會執行這裡)
        ScheduleDo::Run if s.kind == Kind::Wake => {
            let c = s.chat.as_deref().map(|c| st.chat(c)).transpose()?.flatten();
            match c {
                Some(c) if threads::awaits_decision(st, &c)? => {
                    refused("its chat waits for an approval; the wake starts after it is decided")
                }
                _ => Ok(()),
            }
        }
        _ if s.kind == Kind::Wake => refused("a wake can only be started now or canceled"),
        ScheduleDo::Run if s.kind == Kind::Watch => refused("a watch only starts when a merge request changes"),
        ScheduleDo::Pause if !s.active() => refused("it is not active"),
        ScheduleDo::Resume if s.active() => refused("it is already active"),
        ScheduleDo::Run if s.state == "proposed" => refused("enable it first"),
        ScheduleDo::Pause => Ok(()),
        ScheduleDo::Resume | ScheduleDo::Run => {
            let cfg = Config::load_readonly(&ctx.home)?;
            Feature::Schedules.require(&cfg)?;
            if cfg.agents.contains_key(&s.agent) {
                Ok(())
            } else {
                refused(&format!("agent {} does not exist; edit it first", s.agent))
            }
        }
    }
}

fn apply(st: &Store, s: &Schedule, act: ScheduleDo) -> Result<()> {
    let done = match act {
        ScheduleDo::Pause => st.schedule_pause(s.id, None)?,
        ScheduleDo::Resume if s.kind == Kind::Watch => st.watch_resume(s.id)?,
        ScheduleDo::Resume => {
            let cron = Cron::parse(s.cron.as_deref().unwrap_or("")).map_err(|e| Error::new(e.reason))?;
            st.schedule_resume(s.id, next_wall(&cron)?)?
        }
        ScheduleDo::Run if s.kind == Kind::Wake => st.wake_now(s.id)?,
        ScheduleDo::Run => st.schedule_run_now(s.id)?,
        ScheduleDo::Remove => {
            let gone = st.schedule_remove(s.id)?;
            if let Some(c) = s.chat.as_ref().filter(|_| s.kind == Kind::Wake) {
                threads::wake_gone(st, c);
            }
            gone
        }
    };
    if done {
        Ok(())
    } else {
        Err(Error::new(format!("schedule {} changed meanwhile; try again", s.id)))
    }
}

// ---------------------------------------------------------------- CLI

/// `uran schedule`
pub fn cli(ctx: &Context, cmd: ScheduleCmd) -> Result<()> {
    let st = Store::open(&ctx.home)?;
    let safe = crate::sanitize::terminal_safe;
    let (id, act) = match cmd {
        ScheduleCmd::List => {
            println!(
                "{:<5}  {:<9}  {:<8}  {:<12}  {:<17}  {:<16}  {:<8}  title",
                "id", "kind", "state", "agent", "cron", "next", "last"
            );
            for s in st.schedules()? {
                println!(
                    "{:<5}  {:<9}  {:<8}  {:<12}  {:<17}  {:<16}  {:<8}  {}",
                    s.id,
                    s.kind.as_str(),
                    s.state,
                    safe(&s.agent),
                    s.cron.as_deref().unwrap_or("-"),
                    local(next_ms(&s)).as_deref().unwrap_or("-"),
                    s.last_shown().0.unwrap_or("-"),
                    safe(&s.title)
                );
                if let Some(w) = &s.watch {
                    let p = match s.pipelines.and(ctx.cfg.web.watch_pipelines) {
                        Pipelines::Off => String::new(),
                        p => format!(" (finished pipelines: {})", p.as_str()),
                    };
                    println!("       watches {}{p}", safe(&watches::describe(w)));
                }
                if let Some(n) = &s.note {
                    println!("       {}", safe(n));
                }
                // 等使用者啟用的：看得到會執行什麼
                if s.state == "proposed" {
                    let how = if s.kind == Kind::Watch {
                        "in the chat that proposed it"
                    } else if s.same_chat {
                        "continues the last chat"
                    } else {
                        "new chat"
                    };
                    println!("       waits for you to enable it ({how}): {}", safe(&s.text));
                }
            }
            return Ok(());
        }
        ScheduleCmd::Add {
            agent,
            title,
            cron,
            text,
            same_chat,
            no_catch_up,
        } => {
            // 同 WebUI 的檢查
            Feature::Schedules.require(&ctx.cfg)?;
            let a: ScheduleSave = serde_json::from_value(json!({"agent": agent, "title": title, "text": text,
                "cron": cron, "same_chat": same_chat, "catch_up": !no_catch_up}))
            .map_err(|e| Error::new(e.to_string()))?;
            if !ctx.cfg.agents.contains_key(a.agent.as_str()) {
                return Err(Error::new(format!("agent {} does not exist", a.agent.as_str())));
            }
            let next = next_wall(&a.cron)?;
            let title = chats::title_of(a.title.as_str());
            let text = a.text.as_str();
            record(
                &ctx.home,
                json!({"action": "add", "via": "cli", "agent": a.agent.as_str(), "cron": a.cron.as_str(),
                       "sha256": sha(text), "bytes": text.len(), "loosening": true}),
            )?;
            let r = Recurring {
                agent: a.agent.as_str(),
                title: &title,
                text,
                cron: &a.cron,
                same_chat,
                catch_up: a.catch_up,
            };
            let id = st.schedule_add(&r, next, "active", false)?;
            println!(
                "added schedule {id}; next: {}",
                local(wall_ms(next)).unwrap_or_default()
            );
            return Ok(());
        }
        ScheduleCmd::Pause { id } => (id, ScheduleDo::Pause),
        ScheduleCmd::Resume { id } => (id, ScheduleDo::Resume),
        ScheduleCmd::Run { id } => (id, ScheduleDo::Run),
        ScheduleCmd::Remove { id } => (id, ScheduleDo::Remove),
    };
    let s = st
        .schedule(id)?
        .ok_or_else(|| Error::new(format!("schedule {id} does not exist")))?;
    check(ctx, &st, &s, act)?;
    let mut f = fields(&s, act);
    f["via"] = json!("cli");
    record(&ctx.home, f)?;
    apply(&st, &s, act)?;
    println!(
        "{}",
        match act {
            ScheduleDo::Pause => "paused",
            ScheduleDo::Resume => "enabled",
            ScheduleDo::Run => "the core daemon starts it within a few seconds",
            ScheduleDo::Remove => "removed",
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::chat::tests::{Fake, OK, SERIAL, events, fake, new_chat, session_of, settle, turn};
    use super::super::services::{TEST_FAIL, TEST_READY};
    use super::*;
    use crate::tasks::chats::State;

    fn open(f: &Fake) -> Store {
        Store::open(&f.ctx.home).unwrap()
    }

    fn actor() -> Username {
        Username::parse("puck").unwrap()
    }

    fn save_args(id: Option<i64>, cron: &str) -> ScheduleSave {
        let mut v = json!({"agent": "main", "title": "晨間", "text": "check the MRs", "cron": cron,
                           "same_chat": false, "catch_up": true});
        if let Some(id) = id {
            v["id"] = json!(id);
        }
        serde_json::from_value(v).unwrap()
    }

    fn act_on(f: &Fake, id: i64, action: &str) -> OpResult {
        let a = serde_json::from_value(json!({"id": id, "action": action})).unwrap();
        act(&f.ctx, &Masker::new(&[]), &actor(), &a)
    }

    fn add(f: &Fake) -> i64 {
        f.ctx.cfg.save(&f.ctx.home).unwrap();
        let v = save(&f.ctx, &Masker::new(&[]), &actor(), &save_args(None, "0 9 * * *")).unwrap();
        v["id"].as_i64().unwrap()
    }

    fn run_once(f: &Fake, id: i64) -> Schedule {
        TEST_READY.set(true);
        act_on(f, id, "run").unwrap();
        threads::tick(&f.ctx);
        let s = open(f).schedule(id).unwrap().unwrap();
        assert!(!s.run_now);
        s
    }

    /// 立即執行：開新對話、顯示來源、提示說明不是剛送出的訊息；結束後結算；不動下一次的時間
    #[test]
    fn a_run_opens_a_chat_and_settles() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = fake(OK);
        let id = add(&f);
        let next = open(&f).schedule(id).unwrap().unwrap().next_wall;
        let s = run_once(&f, id);
        assert_eq!((s.last_result.as_deref(), s.next_wall), (Some("started"), next));
        let chat = s.last_chat.unwrap();
        let c = settle(&f, &chat);
        assert_eq!(
            (c.title.as_str(), c.origin.as_str(), c.state),
            ("晨間", "web", State::Idle)
        );
        let ev = events(&f, &chat);
        assert_eq!(ev[0].text.as_deref(), Some("schedule:晨間"));
        assert_eq!((ev[1].kind.as_str(), ev[1].from.as_deref()), ("user", None));
        let args = std::fs::read_to_string(&f.args).unwrap();
        assert!(args.contains("started by the schedule \"晨間\"") && args.contains("The user wrote the text"));
        threads::tick(&f.ctx);
        let s = open(&f).schedule(id).unwrap().unwrap();
        assert_eq!(s.last_result.as_deref(), Some("done"));
        // 預設每次一段新對話；same_chat 接續
        let second = run_once(&f, id).last_chat.unwrap();
        assert_ne!(second, chat);
        settle(&f, &second);
        let mut a = save_args(Some(id), "0 9 * * *");
        a.same_chat = true;
        save(&f.ctx, &Masker::new(&[]), &actor(), &a).unwrap();
        assert_eq!(run_once(&f, id).last_chat.unwrap(), second);
        settle(&f, &second);
        // 開始不了：畫面不連到更早那次的對話，下一次仍接續它
        TEST_READY.set(false);
        TEST_FAIL.set(Some("locked"));
        act_on(&f, id, "run").unwrap();
        threads::tick(&f.ctx);
        let v = list(&f.ctx, &Masker::new(&[])).unwrap();
        let v = v.as_array().unwrap().iter().find(|v| v["id"] == id).unwrap();
        assert_eq!(
            (&v["last_result"], &v["last_chat"], &v["last_chat_state"]),
            (&json!("failed"), &Value::Null, &Value::Null)
        );
        assert_eq!(run_once(&f, id).last_chat.unwrap(), second);
        settle(&f, &second);
    }

    /// 上一次還在執行：略過；錯過而不補跑：記下並等下一次；時間推進後同一次不再執行
    #[test]
    fn busy_and_late_runs_are_recorded() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = fake("exec sleep 30");
        let id = add(&f);
        let chat = run_once(&f, id).last_chat.unwrap();
        let s = run_once(&f, id);
        assert_eq!(
            (s.last_result.as_deref(), s.last_chat.as_deref()),
            (Some("started"), Some(chat.as_str()))
        );
        assert!(s.note.as_deref().unwrap().contains("skipped"));
        chat::stop(&chat, None);
        settle(&f, &chat);
        let st = open(&f);
        // 略過不蓋掉還沒結算的執行：它的結果照常結算
        threads::tick(&f.ctx);
        assert_ne!(
            st.schedule(id).unwrap().unwrap().last_result.as_deref(),
            Some("started")
        );
        let cron = Cron::parse("* * * * *").unwrap();
        let mut r = Recurring {
            agent: "main",
            title: "晨間",
            text: "x",
            cron: &cron,
            same_chat: false,
            catch_up: false,
        };
        let now = wall_now().unwrap();
        st.schedule_update(id, &r, now - LATE - 1).unwrap();
        threads::tick(&f.ctx);
        let s = st.schedule(id).unwrap().unwrap();
        assert_eq!(s.last_result.as_deref(), Some("missed"));
        assert!(s.next_wall.unwrap() > now);
        // 等待重啟時到時間：不開始，標為要執行 (重啟後補上，不算錯過)
        let held = |at: i64| {
            st.schedule_update(id, &r, at).unwrap();
            super::super::restart::wait_for_test(true);
            threads::tick(&f.ctx);
            super::super::restart::wait_for_test(false);
            let s = st.schedule(id).unwrap().unwrap();
            assert_eq!(s.next_wall, Some(at));
            s.run_now
        };
        assert!(!held(now - LATE - 30), "already missed (the host was asleep)");
        assert!(held(now - 2));
        // 等待期間只改標題或內容 (同樣的時間)：仍補上；改了時間：不補上，照新的時間
        st.schedule_update(id, &r, now + 600).unwrap();
        assert!(st.schedule(id).unwrap().unwrap().run_now);
        let other = Cron::parse("0 0 * * *").unwrap();
        st.schedule_update(id, &Recurring { cron: &other, ..r }, now + 600)
            .unwrap();
        assert!(!st.schedule(id).unwrap().unwrap().run_now);
        // 你按的立即執行不受影響
        assert!(st.schedule_run_now(id).unwrap());
        st.schedule_update(id, &r, now + 1200).unwrap();
        assert!(st.schedule_run_now(id).unwrap() && !st.schedule_hold_restart(id).unwrap());
        st.schedule_update(id, &r, now - LATE - 3).unwrap();
        assert!(st.schedule(id).unwrap().unwrap().run_now);
        threads::tick(&f.ctx);
        let s = st.schedule(id).unwrap().unwrap();
        assert_ne!(s.last_result.as_deref(), Some("missed"));
        assert!(!s.run_now && s.next_wall.unwrap() > now, "only once");
        // 第一次看到時準時、之後等空位而晚了：不算錯過
        let late = now - LATE - 7;
        st.schedule_update(id, &r, late).unwrap();
        seen().insert(
            id,
            Seen {
                next_wall: Some(late),
                late: 0,
                missing: 0,
            },
        );
        run_due(&f.ctx, &f.cfg, &st, "default");
        let s = st.schedule(id).unwrap().unwrap();
        assert_eq!(s.last_result.as_deref(), Some("started"));
        let chat = s.last_chat.unwrap();
        chat::stop(&chat, None);
        settle(&f, &chat);
        // 補跑：晚了很多也只跑一次
        r.catch_up = true;
        st.schedule_update(id, &r, now - 5000).unwrap();
        threads::tick(&f.ctx);
        let s = st.schedule(id).unwrap().unwrap();
        assert_eq!(s.last_result.as_deref(), Some("started"));
        assert!(s.next_wall.unwrap() > now);
        let chat = s.last_chat.unwrap();
        chat::stop(&chat, None);
        settle(&f, &chat);
    }

    /// 開始不了 (這裡是 Agent 不存在、容器不可用) 不留下空的對話；第三次暫停並通知
    #[test]
    fn failing_schedules_are_paused() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = fake(OK);
        let id = add(&f);
        TEST_READY.set(false);
        TEST_FAIL.set(Some("locked"));
        for n in 1..=3 {
            act_on(&f, id, "run").unwrap();
            threads::tick(&f.ctx);
            let s = open(&f).schedule(id).unwrap().unwrap();
            assert_eq!((s.last_shown().0, s.fails), (Some("failed"), n));
        }
        let st = open(&f);
        assert_eq!(st.schedule(id).unwrap().unwrap().state, "paused");
        assert!(st.chats(true, 10).unwrap().is_empty());
        assert!(
            st.notices(10)
                .unwrap()
                .iter()
                .any(|n| n.kind == NOTICE && n.text.contains("paused"))
        );
        // Agent 不在設定裡：不執行、暫停
        let cron = Cron::parse("* * * * *").unwrap();
        let r = Recurring {
            agent: "gone",
            title: "t",
            text: "x",
            cron: &cron,
            same_chat: false,
            catch_up: true,
        };
        let id = st.schedule_add(&r, 0, "active", false).unwrap();
        // 改名途中可能短暫找不到：連續幾次才暫停
        threads::tick(&f.ctx);
        assert_eq!(st.schedule(id).unwrap().unwrap().state, "active");
        for _ in 1..MISSING_TICKS {
            threads::tick(&f.ctx);
        }
        assert_eq!(st.schedule(id).unwrap().unwrap().state, "paused");
        assert!(st.notices(10).unwrap()[0].text.contains("its agent does not exist"));
        assert!(act_on(&f, id, "resume").unwrap_err().contains("does not exist"));
    }

    /// 容器暫時不能用：這一次留著、不算失敗，通知一次；可以用時執行，下一次的時間不變
    #[test]
    fn runs_wait_for_the_container() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = fake(OK);
        let id = add(&f);
        let st = open(&f);
        let next = st.schedule(id).unwrap().unwrap().next_wall;
        TEST_FAIL.set(Some("the environment is waiting to be rebuilt: x"));
        act_on(&f, id, "run").unwrap();
        for _ in 0..3 {
            threads::tick(&f.ctx);
            let s = st.schedule(id).unwrap().unwrap();
            assert_eq!((s.run_now, s.fails, s.last_result), (true, 0, None));
        }
        assert_eq!(
            st.notices(10)
                .unwrap()
                .iter()
                .filter(|n| n.kind == hold::NOTICE)
                .count(),
            1
        );
        // 還沒到再試的時間；使用者按「立即執行」就不等
        TEST_READY.set(true);
        threads::tick(&f.ctx);
        assert!(st.chats(true, 10).unwrap().is_empty());
        let s = run_once(&f, id);
        assert_eq!((s.last_result.as_deref(), s.next_wall), (Some("started"), next));
        settle(&f, &s.last_chat.unwrap());
        // 等待中暫停：不再執行
        TEST_READY.set(false);
        act_on(&f, id, "run").unwrap();
        threads::tick(&f.ctx);
        assert!(st.schedule(id).unwrap().unwrap().held);
        act_on(&f, id, "pause").unwrap();
        assert!(!st.schedule(id).unwrap().unwrap().run_now);
        // 等容器啟動的期間暫停：不會又被留下來執行
        let paused = st.schedule(id).unwrap().unwrap();
        let active = Schedule {
            state: "active".into(),
            ..paused
        };
        assert!(!st.schedule_hold(&active).unwrap());
        // 暫停中的排程立即執行：不留，直接回報失敗 (沒有地方能取消)
        act_on(&f, id, "run").unwrap();
        threads::tick(&f.ctx);
        let s = st.schedule(id).unwrap().unwrap();
        assert_eq!((s.run_now, s.last_shown().0), (false, Some("failed")));
    }

    /// 等容器啟動的期間刪除、暫停、換了 Agent：不執行也不算失敗；改了內容用新的
    #[test]
    fn changes_while_the_container_starts_are_honored() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = fake(OK);
        let id = add(&f);
        TEST_READY.set(true);
        let st = open(&f);
        let old = st.schedule(id).unwrap().unwrap();
        let begin = |s: &Schedule| start(&f.ctx, &f.cfg, &st, s);
        st.schedule_pause(id, None).unwrap();
        begin(&old).unwrap();
        st.schedule_resume(id, 0).unwrap();
        begin(&Schedule {
            agent: "other".into(),
            ..old.clone()
        })
        .unwrap_err();
        assert!(st.chats(true, 10).unwrap().is_empty());
        let mut a = save_args(Some(id), "0 9 * * *");
        a.title = serde_json::from_value(json!("改過的")).unwrap();
        save(&f.ctx, &Masker::new(&[]), &actor(), &a).unwrap();
        begin(&old).unwrap();
        let chats = st.chats(true, 10).unwrap();
        assert_eq!(chats[0].title, "改過的");
        settle(&f, &chats[0].id);
        st.schedule_remove(id).unwrap();
        begin(&old).unwrap();
        assert_eq!(st.chats(true, 10).unwrap().len(), 1);
    }

    /// 紀錄很大的對話：喚醒照樣開始
    #[test]
    fn wakes_of_a_long_chat_still_start() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        TEST_READY.set(true);
        let f = fake(OK);
        f.ctx.cfg.save(&f.ctx.home).unwrap();
        let c = new_chat(&f);
        let st = open(&f);
        st.wake_set(&c.id, "main", "x", 0, 9).unwrap();
        st.chat_appended(&c.id, 1, chats::MAX_CHAT_BYTES as i64).unwrap();
        threads::tick(&f.ctx);
        assert_eq!(settle(&f, &c.id).turn, 1);
        assert!(st.wakes_set(&c.id).unwrap().is_empty());
    }

    struct Turn {
        f: Fake,
        chat: Chat,
        session: String,
        ip: String,
        gitlab: crate::config::GitlabConfig,
        link: Option<std::sync::Arc<super::super::oberon::Oberon>>,
    }

    impl Turn {
        fn new() -> Turn {
            let f = fake("exec sleep 30");
            f.ctx.cfg.save(&f.ctx.home).unwrap();
            let chat = new_chat(&f);
            turn(&f, &chat, "go").unwrap();
            let session = session_of(&chat.id);
            let ip = crate::agents::ip_of(&f.cfg.environments, "default").unwrap();
            Turn {
                f,
                chat,
                session,
                ip,
                gitlab: Default::default(),
                link: None,
            }
        }

        fn call_as(&self, agent: &str, session: &str, source: Option<&str>, a: Value) -> Result<Value> {
            let from = Origin {
                agent,
                session,
                source,
                host: None,
            };
            let resolve = |on: watches::On| watches::resolve(&self.gitlab, self.link.as_deref(), on);
            tool(&open(&self.f), &self.f.ctx.home, &self.f.cfg, &from, &resolve, a)
        }

        fn call(&self, a: Value) -> Result<Value> {
            self.call_as("main", &self.session, Some(&self.ip), a)
        }

        fn end(&self) {
            chat::stop(&self.chat.id, None);
            settle(&self.f, &self.chat.id);
        }
    }

    fn recurring(cron: &str) -> Value {
        json!({"action": "recurring", "title": "t", "text": "x", "cron": cron})
    }

    /// Agent 建立的定期排程依 permissions.schedule：預設等使用者啟用。
    /// 繞過：太密的 cron (含跨日的)、排程開的對話與它的 Thread、從 Agent 自己啟用、立即執行還沒啟用的
    #[test]
    fn agent_schedules_wait_for_the_user() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut t = Turn::new();
        let v = t.call(recurring("0 9 * * *")).unwrap();
        assert_eq!(v["state"], "proposed");
        let id = v["id"].as_i64().unwrap();
        let st = open(&t.f);
        assert!(st.schedules_due(Some(i64::MAX)).unwrap().is_empty(), "does not run");
        assert!(act_on(&t.f, id, "run").unwrap_err().contains("enable it first"));
        assert!(!st.schedule_run_now(id).unwrap());
        for a in ["enable", "resume", "run", "pause"] {
            assert!(t.call(json!({"action": a, "id": id})).is_err(), "{a}");
        }
        for (cron, why) in [
            ("*/14 * * * *", "15 minutes"),
            ("0,1 9 * * *", "15 minutes"),
            ("0,50 0,23 * * *", "15 minutes"),
            ("0 0 30 2 *", "invalid"),
        ] {
            assert!(t.call(recurring(cron)).unwrap_err().0.contains(why), "{cron}");
        }
        assert_eq!(st.notices(10).unwrap().iter().filter(|n| n.kind == NOTICE).count(), 1);
        // 使用者啟用
        act_on(&t.f, id, "resume").unwrap();
        assert!(st.schedule(id).unwrap().unwrap().active());
        // 直接啟用的模式
        for (mode, notices) in [("notify", 2), ("silent", 2)] {
            t.f.cfg.permissions.actions.insert(ACTION.into(), mode.into());
            assert_eq!(t.call(recurring("*/15 * * * *")).unwrap()["state"], "active", "{mode}");
            assert_eq!(
                st.notices(10).unwrap().iter().filter(|n| n.kind == NOTICE).count(),
                notices
            );
        }
        // 排程開的對話：不管模式，一律等使用者啟用
        st.chat_set_schedule(&t.chat.id, id).unwrap();
        assert_eq!(t.call(recurring("0 9 * * *")).unwrap()["state"], "proposed");
        t.end();
    }

    /// 功能關閉：定期排程與盯 MR 不能新增、啟用、執行，稍後喚醒、列出與刪除照常；開啟後到時間的才執行
    #[test]
    fn turning_schedules_off_leaves_wakes_working() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut t = Turn::new();
        let st = open(&t.f);
        let id = t.call(recurring("0 9 * * *")).unwrap()["id"].as_i64().unwrap();
        act_on(&t.f, id, "resume").unwrap();
        st.schedule_run_now(id).unwrap();
        let due = |t: &Turn| due_environments(&st, &t.f.cfg);
        assert_eq!(due(&t).len(), 1);
        (t.f.cfg.schedules.enabled, t.f.ctx.cfg.schedules.enabled) = (false, false);
        t.f.ctx.cfg.save(&t.f.ctx.home).unwrap();
        assert!(due(&t).is_empty());
        run_due(&t.f.ctx, &t.f.cfg, &st, "default");
        let kept = st.schedule(id).unwrap().unwrap();
        assert!(kept.run_now && kept.last_ms.is_none(), "kept, not run");
        for a in [
            recurring("0 9 * * *"),
            json!({"action": "watch", "reviewer": "alice", "text": "x"}),
        ] {
            assert!(t.call(a).unwrap_err().0.contains("schedules.enabled"));
        }
        assert!(act_on(&t.f, id, "run").unwrap_err().contains("schedules.enabled"));
        let wake = t
            .call(json!({"action": "wake", "minutes": 5, "text": "check CI"}))
            .unwrap();
        act_on(&t.f, wake["id"].as_i64().unwrap(), "run").unwrap();
        act_on(&t.f, id, "pause").unwrap();
        act_on(&t.f, id, "remove").unwrap();
        t.end();
    }

    /// 繞過：別的來源 IP、別的 Agent 的 session、結束的回合、不受信任的對話、別人與使用者的排程
    #[test]
    fn the_tool_is_bound_to_the_turn_and_its_own_schedules() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let t = Turn::new();
        let wake = json!({"action": "wake", "minutes": 5, "text": "check CI"});
        for (agent, session, source) in [
            ("main", t.session.as_str(), None),
            ("main", t.session.as_str(), Some("10.0.0.9")),
            ("main", "ffffffffffffffff", Some(t.ip.as_str())),
            ("dev", t.session.as_str(), Some(t.ip.as_str())),
        ] {
            assert!(
                t.call_as(agent, session, source, wake.clone()).is_err(),
                "{agent} {session} {source:?}"
            );
        }
        for bad in [
            json!({"action": "wake", "minutes": 0, "text": "x"}),
            json!({"action": "wake", "minutes": -5, "text": "x"}),
            json!({"action": "wake", "minutes": 10_081, "text": "x"}),
            json!({"action": "wake", "minutes": i64::MAX, "text": "x"}),
            json!({"action": "wake", "minutes": 5, "text": " "}),
            json!({"action": "wake", "minutes": 5, "text": "x", "chat": "other"}),
            json!({"action": "Wake", "minutes": 5, "text": "x"}),
            json!({"action": "recurring", "title": "t", "text": "x", "cron": "0 9 * * *", "agent": "dev"}),
            json!({"action": "list", "all": true}),
            json!({}),
        ] {
            assert!(t.call(bad.clone()).is_err(), "{bad}");
        }
        let id = t.call(wake.clone()).unwrap()["id"].as_i64().unwrap();
        let st = open(&t.f);
        // 使用者的、別的 Agent 的、別段對話的喚醒
        let cron = Cron::parse("0 9 * * *").unwrap();
        let mut r = Recurring {
            agent: "main",
            title: "user's",
            text: "x",
            cron: &cron,
            same_chat: false,
            catch_up: true,
        };
        let users = st.schedule_add(&r, 0, "active", false).unwrap();
        r.agent = "dev";
        let devs = st.schedule_add(&r, 0, "active", true).unwrap();
        let other = new_chat(&t.f);
        let theirs = st.wake_set(&other.id, "main", "x", 0, 9).unwrap();
        for x in [users, devs, theirs, 0, -1, 999] {
            assert!(t.call(json!({"action": "cancel", "id": x})).is_err(), "{x}");
        }
        let list = t.call(json!({"action": "list"})).unwrap();
        let ids: Vec<i64> = list["schedules"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_i64().unwrap())
            .collect();
        assert_eq!(ids, [users, id]);
        t.call(json!({"action": "cancel", "id": id})).unwrap();
        assert!(st.schedule(id).unwrap().is_none());
        // 處理過不受信任的任務
        let task = st.add("t", "b", "cli").unwrap();
        st.chat_set_task(&t.chat.id, task).unwrap();
        t.call(wake.clone()).unwrap();
        // 任務回合：任務要在這個回合結束
        let run = st.auto_run_start_by("main", task, &t.session, true).unwrap();
        for a in [wake.clone(), recurring("0 9 * * *")] {
            assert!(t.call(a).unwrap_err().0.contains("task turn"));
        }
        st.auto_run_end(run, "done").unwrap();
        st.chat_set_task(&t.chat.id, 9999).unwrap();
        for a in [wake.clone(), recurring("0 9 * * *"), json!({"action": "list"})] {
            assert!(t.call(a).unwrap_err().0.contains("untrusted"));
        }
        t.end();
        assert!(t.call(wake).is_err(), "the turn ended");
    }

    /// 稍後喚醒：到期且回合結束後開一個回合，提示是自己寫的、不是使用者的話；送達後刪除並計入每小時的上限
    #[test]
    fn a_due_wake_starts_a_turn() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        TEST_READY.set(true);
        let f = fake(OK);
        f.ctx.cfg.save(&f.ctx.home).unwrap();
        let c = new_chat(&f);
        let st = open(&f);
        let now = time::now_ms();
        let later = st.wake_set(&c.id, "main", "later", now + 600_000, 9).unwrap();
        threads::tick(&f.ctx);
        assert_eq!(st.chat(&c.id).unwrap().unwrap().turn, 0, "not due");
        st.wake_set(&c.id, "main", "check CI\nof !12", now, 9).unwrap();
        st.wake_add(&c.id, "Thread x finished its turn.").unwrap();
        threads::tick(&f.ctx);
        settle(&f, &c.id);
        assert_eq!(
            events(&f, &c.id)[0].text.as_deref(),
            Some("wake:check CI\nThread x finished its turn.")
        );
        let args = std::fs::read_to_string(&f.args).unwrap();
        assert!(args.contains("A wake you set") && args.contains("check CI") && args.contains("Thread updates"));
        let left: Vec<i64> = st.wakes_set(&c.id).unwrap().iter().map(|w| w.id).collect();
        assert_eq!(left, [later]);
        assert_eq!(st.wakes_last_hour(&c.id, time::now_ms()).unwrap(), 1);
        threads::tick(&f.ctx);
        assert_eq!(st.chat(&c.id).unwrap().unwrap().turn, 1, "delivered once");
        // 立即喚醒
        act_on(&f, later, "run").unwrap();
        threads::tick(&f.ctx);
        settle(&f, &c.id);
        assert_eq!(st.chat(&c.id).unwrap().unwrap().turn, 2);
        assert_eq!(st.wakes_last_hour(&c.id, time::now_ms()).unwrap(), 2);
    }

    /// 盯 MR：預設等使用者啟用。繞過：Thread、不受信任的對話、任務回合、兩個對象都給、別的 Agent、立即執行、改成定期排程
    #[test]
    fn a_watch_waits_for_the_user_and_belongs_to_its_chat() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut t = Turn::new();
        t.link = Some(super::super::oberon::Oberon::fake(|_, _| Err("not needed".into())));
        let watch = json!({"action": "watch", "reviewer": "alice", "text": "review them"});
        assert!(t.call(watch.clone()).unwrap_err().0.contains("not enabled"));
        t.gitlab.enabled = true;
        t.gitlab.allow.review_mr = true;
        let v = t.call(watch.clone()).unwrap();
        assert_eq!((&v["state"], &v["on"]), (&json!("proposed"), &json!("reviewer alice")));
        let id = v["id"].as_i64().unwrap();
        let st = open(&t.f);
        assert!(st.watches_active().unwrap().is_empty());
        assert!(st.notices(5).unwrap()[0].text.contains("proposed watch"));
        for bad in [
            json!({"action": "watch", "text": "x"}),
            json!({"action": "watch", "reviewer": "alice", "mrs": ["g/p!1"], "text": "x"}),
            json!({"action": "watch", "reviewer": "a&b", "text": "x"}),
            json!({"action": "watch", "mrs": [], "text": "x"}),
            json!({"action": "watch", "mrs": ["g/../p!1"], "text": "x"}),
            json!({"action": "watch", "reviewer": "alice", "text": " "}),
            json!({"action": "watch", "reviewer": "alice", "text": "x", "state": "active"}),
            json!({"action": "watch", "reviewer": "alice", "text": "x", "chat": "other"}),
            json!({"action": "watch", "reviewer": "alice", "text": "x", "pipelines": "all"}),
            json!({"action": "watch", "mrs": ["g/p!1"], "text": "x", "pipelines": "ALL"}),
        ] {
            assert!(t.call(bad.clone()).is_err(), "{bad}");
        }
        assert!(
            t.call_as("dev", &t.session, Some(&t.ip), watch.clone()).is_err(),
            "another agent"
        );
        assert!(act_on(&t.f, id, "run").unwrap_err().contains("only starts when"));
        let mut a = save_args(Some(id), "* * * * *");
        a.same_chat = true;
        assert!(save(&t.f.ctx, &Masker::new(&[]), &actor(), &a).is_err());
        act_on(&t.f, id, "resume").unwrap();
        assert_eq!(st.watches_active().unwrap().len(), 1);
        let list = t.call(json!({"action": "list"})).unwrap();
        assert_eq!(
            (&list["schedules"][0]["kind"], &list["schedules"][0]["on"]),
            (&json!("watch"), &json!("reviewer alice"))
        );
        // pipeline：不能超過使用者允許的
        t.gitlab.projects = vec![crate::config::ProjectRef::Path("g/p".into())];
        t.link = Some(super::super::oberon::Oberon::fake(|_, _| {
            Ok(json!({"project_id": 7, "path": "g/p", "iid": 1, "state": "opened"}))
        }));
        let piped = |p: &str| json!({"action": "watch", "mrs": ["g/p!1"], "text": "fix", "pipelines": p});
        t.f.cfg.web.watch_pipelines = Pipelines::Failed;
        for p in ["success", "all"] {
            assert!(t.call(piped(p)).unwrap_err().0.contains("web.watch_pipelines"), "{p}");
        }
        let v = t.call(piped("failed")).unwrap();
        assert_eq!((&v["pipelines"], &v["on"]), (&json!("failed"), &json!("g/p!1")));
        let s = st.schedule(v["id"].as_i64().unwrap()).unwrap().unwrap();
        assert_eq!(s.pipelines, Pipelines::Failed);
        assert_eq!(watches::describe(s.watch.as_ref().unwrap()), "g/p!1");
        t.f.cfg.web.watch_pipelines = Pipelines::Off;
        assert!(t.call(piped("failed")).is_err());
        let list = t.call(json!({"action": "list"})).unwrap();
        let shown = list["schedules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["id"] == v["id"])
            .unwrap();
        assert_eq!(shown["pipelines"], "off", "what is in effect");
        t.call(json!({"action": "cancel", "id": v["id"]})).unwrap();
        // 直接啟用的模式；排程開的對話仍要等
        t.f.cfg.permissions.actions.insert(ACTION.into(), "silent".into());
        assert_eq!(t.call(watch.clone()).unwrap()["state"], "active");
        st.chat_set_schedule(&t.chat.id, 7).unwrap();
        assert_eq!(t.call(watch.clone()).unwrap()["state"], "proposed");
        t.call(json!({"action": "cancel", "id": id})).unwrap();
        // Thread
        let lead = new_chat(&t.f);
        let db = rusqlite::Connection::open(t.f.ctx.home.root.join("state/tasks.db")).unwrap();
        let sql = "UPDATE chats SET parent = ?2 WHERE id = ?1";
        db.execute(sql, [Some(&t.chat.id), Some(&lead.id)]).unwrap();
        assert!(t.call(watch.clone()).unwrap_err().0.contains("not in a thread"));
        db.execute(sql, [Some(&t.chat.id), None]).unwrap();
        // 任務回合、不受信任的對話
        let task = st.add("t", "b", "cli").unwrap();
        st.chat_set_task(&t.chat.id, task).unwrap();
        let run = st.auto_run_start_by("main", task, &t.session, true).unwrap();
        assert!(t.call(watch.clone()).unwrap_err().0.contains("task turn"));
        st.auto_run_end(run, "done").unwrap();
        st.chat_set_task(&t.chat.id, 9999).unwrap();
        assert!(t.call(watch).unwrap_err().0.contains("untrusted"));
        t.end();
    }

    /// 盯的 MR 有變動：開一個喚醒回合，內容不含 GitLab 的文字；同一回合合併其他喚醒、只計一次；
    /// 到達每日上限時留著，提高後一起送
    #[test]
    fn a_changed_mr_wakes_the_chat_up_to_the_daily_limit() {
        use crate::tasks::schedules::{MrNews, News, Seen, WatchOn};
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        TEST_READY.set(true);
        let mut f = fake(OK);
        f.ctx.cfg.web.watch_wakes_per_day = 2;
        f.ctx.cfg.save(&f.ctx.home).unwrap();
        let c = new_chat(&f);
        let st = open(&f);
        let on = WatchOn::Reviewer("alice".into());
        let id = st
            .watch_new(&c.id, "main", &on, Pipelines::Off, "review them", "active")
            .unwrap();
        let change = |iid: u64| {
            let s = st.schedule(id).unwrap().unwrap();
            let n = MrNews {
                mr: format!("g/p!{iid}"),
                assigned: true,
                ..Default::default()
            };
            st.watch_polled(&s, &Seen::new(), &News::from([(format!("7:{iid}"), n)]))
                .unwrap();
        };
        let turns = || {
            threads::tick(&f.ctx);
            settle(&f, &c.id).turn
        };
        assert_eq!(st.chat(&c.id).unwrap().unwrap().turn, 0);
        change(1);
        st.wake_set(&c.id, "main", "check CI", 0, 9).unwrap();
        st.wake_add(&c.id, "Thread x finished its turn.").unwrap();
        assert_eq!(turns(), 1);
        assert_eq!(
            events(&f, &c.id)[0].text.as_deref(),
            Some("wake:check CI\nwatch:review them\nThread x finished its turn.")
        );
        let args = std::fs::read_to_string(&f.args).unwrap();
        assert!(args.contains("g/p!1: newly assigned") && args.contains("check CI") && args.contains("Thread updates"));
        assert_eq!(st.wakes_last_hour(&c.id, time::now_ms()).unwrap(), 1, "one turn");
        // 沒有變動：不開回合
        threads::tick(&f.ctx);
        assert_eq!(st.chat(&c.id).unwrap().unwrap().turn, 1);
        change(2);
        assert_eq!(turns(), 2);
        change(3);
        change(4);
        threads::tick(&f.ctx);
        assert_eq!(st.chat(&c.id).unwrap().unwrap().turn, 2, "daily limit");
        let s = st.schedule(id).unwrap().unwrap();
        assert!(s.note.unwrap().contains("web.watch_wakes_per_day") && s.news.len() == 2);
        // 上限只管盯 MR，其他喚醒照常，也不夾帶
        st.wake_set(&c.id, "main", "other", 0, 9).unwrap();
        assert_eq!(turns(), 3);
        assert_eq!(st.schedule(id).unwrap().unwrap().news.len(), 2);
        f.ctx.cfg.web.watch_wakes_per_day = 3;
        // 排程關閉：已查到的變動也不送；稍後喚醒照常，不夾帶
        f.ctx.cfg.schedules.enabled = false;
        f.ctx.cfg.save(&f.ctx.home).unwrap();
        threads::tick(&f.ctx);
        assert_eq!(st.chat(&c.id).unwrap().unwrap().turn, 3, "schedules are off");
        st.wake_set(&c.id, "main", "still works", 0, 9).unwrap();
        threads::tick(&f.ctx);
        assert_eq!(settle(&f, &c.id).turn, 4);
        assert_eq!(st.schedule(id).unwrap().unwrap().news.len(), 2);
        f.ctx.cfg.schedules.enabled = true;
        f.ctx.cfg.save(&f.ctx.home).unwrap();
        threads::tick(&f.ctx);
        assert_eq!(settle(&f, &c.id).turn, 5);
        let s = st.schedule(id).unwrap().unwrap();
        assert!(s.news.is_empty() && s.note.is_none());
        // 暫停後不送
        change(5);
        act_on(&f, id, "pause").unwrap();
        threads::tick(&f.ctx);
        assert_eq!(st.chat(&c.id).unwrap().unwrap().turn, 5);
    }

    /// 對話在等配額重置後續跑：稍後喚醒先等，接續同一段對話的排程略過 (不搶在續跑前面)
    #[test]
    fn wakes_and_schedules_wait_for_the_quota_resume() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        TEST_READY.set(true);
        let f = fake(OK);
        let id = add(&f);
        let mut a = save_args(Some(id), "0 9 * * *");
        a.same_chat = true;
        save(&f.ctx, &Masker::new(&[]), &actor(), &a).unwrap();
        let chat = run_once(&f, id).last_chat.unwrap();
        settle(&f, &chat);
        let st = open(&f);
        st.quota_wait_put(&crate::tasks::quota_waits::Wait {
            chat: chat.clone(),
            agent: "main".into(),
            window: crate::tasks::quota_waits::Window::FiveHour,
            reset_at: 0,
            resume_ms: i64::MAX / 2,
            attempts: 1,
            source: "limit".into(),
            note: None,
            task_id: None,
            resumed: false,
            created_ms: 0,
        })
        .unwrap();
        st.wake_set(&chat, "main", "check CI", 0, 9).unwrap();
        threads::tick(&f.ctx);
        assert_eq!(st.wakes_set(&chat).unwrap().len(), 1, "the wake waits");
        let s = run_once(&f, id);
        assert_eq!(s.last_result.as_deref(), Some("skipped"));
        assert!(s.note.unwrap().contains("quota"));
        assert_eq!(st.chat(&chat).unwrap().unwrap().turn, 1);
        // 等待結束 (取消或續跑完)：照常
        st.quota_wait_remove(&chat).unwrap();
        threads::tick(&f.ctx);
        settle(&f, &chat);
        assert_eq!(st.chat(&chat).unwrap().unwrap().turn, 2, "woken");
    }

    /// 上一個回合請求的核准還沒決定，或決定了還沒接續：稍後喚醒先等，接續同一段對話的排程略過；
    /// 過期、已接續、你停止的回合不等
    #[test]
    fn wakes_and_schedules_wait_for_the_approval_continuation() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        TEST_READY.set(true);
        let f = fake(OK);
        let id = add(&f);
        let mut a = save_args(Some(id), "0 9 * * *");
        a.same_chat = true;
        save(&f.ctx, &Masker::new(&[]), &actor(), &a).unwrap();
        let chat = run_once(&f, id).last_chat.unwrap();
        settle(&f, &chat);
        let st = open(&f);
        let session = st.chat_last_session(&chat).unwrap().unwrap().0;
        let ask = || {
            let ap = st
                .request_approval(0, "main", "create_mr", &chat::new_uuid().unwrap(), "x", "")
                .unwrap();
            st.approval_set_session(ap, "main", &session).unwrap();
            ap
        };
        let ap = ask();
        st.wake_set(&chat, "main", "check CI", 0, 9).unwrap();
        let held = |why: &str| {
            threads::tick(&f.ctx);
            // 立即喚醒也要等：還沒決定時說明原因，決定了就接受，接續之後才開始
            let wake = st.wakes_set(&chat).unwrap()[0].id;
            match act_on(&f, wake, "run") {
                Err(e) => assert!(why == "pending" && e.contains("waits for an approval"), "{why}: {e}"),
                Ok(_) => assert_ne!(why, "pending"),
            }
            threads::tick(&f.ctx);
            assert_eq!(st.wakes_set(&chat).unwrap().len(), 1, "{why}");
            let s = run_once(&f, id);
            assert_eq!(s.last_result.as_deref(), Some("skipped"), "{why}");
            assert!(s.note.unwrap().contains("waits for an approval"), "{why}");
            assert_eq!(st.chat(&chat).unwrap().unwrap().turn, 1, "{why}");
        };
        held("pending");
        st.decide_as(ap, true, None, "user").unwrap();
        held("approved, not continued yet");
        // 接續的回合照常開始 (附上累積的通知)，之後才喚醒
        st.wake_add(&chat, "Thread y finished its turn.").unwrap();
        web_chats::continue_after_approvals(&f.ctx);
        assert!(st.wakes_pending(&chat).unwrap().is_empty());
        assert_eq!(settle(&f, &chat).turn, 2);
        assert!(std::fs::read_to_string(&f.args).unwrap().contains("已核准"));
        threads::tick(&f.ctx);
        assert_eq!(settle(&f, &chat).turn, 3);
        assert!(st.wakes_set(&chat).unwrap().is_empty());
        // 你停止的回合不會接續
        let session = st.chat_last_session(&chat).unwrap().unwrap().0;
        let ap = ask();
        st.approval_set_session(ap, "main", &session).unwrap();
        st.chat_clear_session(&chat).unwrap();
        st.wake_set(&chat, "main", "again", 0, 9).unwrap();
        threads::tick(&f.ctx);
        assert_eq!(settle(&f, &chat).turn, 4);
    }

    /// 設了喚醒的 Thread 閒置時不通知主對話；取消後補通知。Thread 的名額滿了時先等
    #[test]
    fn waiting_threads_stay_quiet() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        TEST_READY.set(true);
        let f = fake(OK);
        f.ctx.cfg.save(&f.ctx.home).unwrap();
        let lead = new_chat(&f);
        let st = open(&f);
        let thread = |n: u32| {
            let id = format!("{n:08x}-d9cb-469f-a165-70867728950e");
            st.thread_create(&id, "main", "default", &lead.id, "t", 0).unwrap()
        };
        let t = thread(1);
        let w = st.wake_set(&t.id, "main", "x", time::now_ms(), 9).unwrap();
        threads::on_state(&st, &t, None);
        assert!(st.wakes_pending(&lead.id).unwrap().is_empty());
        // 4 段進行中：不開始，也不算失敗
        let busy: Vec<Chat> = (2..=5).map(thread).collect();
        for b in &busy {
            st.chat_transition(&b.id, Transition::StartTurn).unwrap();
        }
        threads::tick(&f.ctx);
        assert_eq!(st.wakes_set(&t.id).unwrap()[0].fails, 0);
        assert_eq!(st.chat(&t.id).unwrap().unwrap().turn, 0);
        act_on(&f, w, "remove").unwrap();
        assert_eq!(st.wakes_pending(&lead.id).unwrap().len(), 1);
    }

    /// 設了喚醒但有核准等你決定的 Thread：喚醒等著，回合結束就通知主對話是哪個核准；之後取消喚醒不重複通知
    #[test]
    fn a_wake_held_by_an_approval_tells_the_coordinator_once() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        TEST_READY.set(true);
        let f = fake(OK);
        f.ctx.cfg.save(&f.ctx.home).unwrap();
        let lead = new_chat(&f);
        let st = open(&f);
        let notes = || st.wakes_pending(&lead.id).unwrap();
        for (i, decided) in [false, true].into_iter().enumerate() {
            let before = notes().len();
            let id = format!("{i:08x}-d9cb-469f-a165-70867728950e");
            st.thread_create(&id, "main", "default", &lead.id, "t", 0).unwrap();
            st.chat_transition(&id, Transition::StartTurn).unwrap();
            let session = format!("{i:08x}-0000-4000-8000-000000000001");
            st.chat_set_session(&id, &session).unwrap();
            let ap = st.request_approval(0, "main", "package", "h", "x", "").unwrap();
            st.approval_set_session(ap, "main", &session).unwrap();
            if decided {
                st.decide_as(ap, true, None, "user").unwrap();
            }
            let w = st.wake_set(&id, "main", "x", 0, 9).unwrap();
            let t = st.chat_transition(&id, Transition::TurnDone).unwrap();
            threads::on_state(&st, &t, None);
            if decided {
                // 會自動接續：照舊不通知
                assert_eq!(notes().len(), before);
                continue;
            }
            assert_eq!(notes().len(), before + 1);
            let text = notes().pop().unwrap().1;
            let want = format!("finished its turn and waits for a decision on approval {ap} (package):");
            assert!(text.contains(&want), "{text}");
            // 送達後 (喚醒仍等著) 與取消喚醒都不再通知
            threads::tick(&f.ctx);
            settle(&f, &lead.id);
            threads::tick(&f.ctx);
            assert_eq!(st.wakes_set(&id).unwrap().len(), 1);
            act_on(&f, w, "remove").unwrap();
            assert!(notes().is_empty(), "told already");
        }
    }

    /// WebUI：遮蔽過的內容不能存回；喚醒不能改成定期；不存在的 Agent、id
    #[test]
    fn web_edits_are_checked() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = fake(OK);
        let id = add(&f);
        let st = open(&f);
        let cron = Cron::parse("0 9 * * *").unwrap();
        let r = Recurring {
            agent: "main",
            title: "t",
            text: "use topsecretvalue",
            cron: &cron,
            same_chat: false,
            catch_up: true,
        };
        st.schedule_update(id, &r, 0).unwrap();
        let mask = Masker::new(&["topsecretvalue".into()]);
        let shown = list(&f.ctx, &mask).unwrap();
        assert_eq!(shown[0]["text"], "use [secret]");
        let with = |text: &str| {
            let v = json!({"id": id, "agent": "main", "title": "t", "text": text, "cron": "0 9 * * *",
                           "same_chat": false, "catch_up": true});
            save(&f.ctx, &mask, &actor(), &serde_json::from_value(v).unwrap())
        };
        assert!(with("use [secret]").is_err());
        with("new text").unwrap();
        assert!(save(&f.ctx, &mask, &actor(), &save_args(Some(999), "0 9 * * *")).is_err());
        let c = new_chat(&f);
        let w = st.wake_set(&c.id, "main", "x", time::now_ms() + 99_999, 9).unwrap();
        assert!(save(&f.ctx, &mask, &actor(), &save_args(Some(w), "0 9 * * *")).is_err());
        for a in ["pause", "resume"] {
            assert!(act_on(&f, w, a).is_err(), "{a}");
        }
        assert!(act_on(&f, id, "resume").is_err(), "already active");
        act_on(&f, id, "pause").unwrap();
        // 修改不改變啟用與否；Agent 提出的改過後算使用者的
        with("again").unwrap();
        assert_eq!(st.schedule(id).unwrap().unwrap().state, "paused");
        act_on(&f, id, "remove").unwrap();
        assert!(act_on(&f, id, "remove").is_err());
    }
}

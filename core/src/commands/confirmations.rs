//! 待追認 (`docs/web/confirmations.md`)：MCP tool `confirm_later`、WebUI 的 op、`uran confirmations`，
//! 與把「改成…」送進對話的下一個回合。

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use serde::Deserialize;
use serde_json::{Value, json};
use uran_web_proto::Username;
use uran_web_proto::confirmations::{
    ConfirmAct, ConfirmById, ConfirmChange, ConfirmDo, ConfirmationView, MomentView, OtherView,
};

use super::decided;
use super::threads::{self, Origin};
use super::web::{Masker, OpResult, audit_first, fit, id_i64, internal, load_cfg, to_value};
use super::{Context, chat, web_chats};
use crate::approval_text::one_line;
use crate::cli::ConfirmCmd;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::Home;
use crate::tasks::Store;
use crate::tasks::chats::{self, Chat, State, Transition};
use crate::tasks::confirmations::{
    Added, Confirmation, MAX_OTHER_NAME, MAX_OTHER_NOTE, MAX_OTHERS, MAX_REF, MAX_REFS, MAX_TEXT, NewConfirmation,
    Other,
};
use crate::time;

/// Claude Code 看到的 tool 名稱
pub const TOOL: &str = "mcp__uran__confirm_later";
/// 附給 agent 的清單中，每個問題最多幾個字元
const BRIEF: usize = 80;
/// `list` 的上限 (bytes)
const LIST_BYTES: usize = 64 * 1024;
/// 附在回合提示後面的「已同意」最多列幾筆
const AGREED_LISTED: usize = 20;

fn sha(text: &str) -> String {
    crate::assets::sha256_hex(text.as_bytes())
}

/// agent 與 CLI 的稽核：先寫入，寫不進去就不執行
fn record(home: &Home, fields: Value) -> Result<()> {
    crate::audit::Audit::open_host(&home.root)
        .and_then(|a| a.try_record("confirmation", fields))
        .map_err(|_| Error::new("the audit log cannot be written, so the operation was refused"))
}

// ---------------------------------------------------------------- agent 的 tool

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum ToolArgs {
    Add {
        question: String,
        chose: String,
        undo: String,
        why: String,
        #[serde(default)]
        others: Vec<OtherArg>,
        #[serde(default)]
        refs: Vec<String>,
    },
    List {},
    Withdraw {
        id: i64,
        reason: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OtherArg {
    name: String,
    note: String,
}

pub(super) fn line(field: &str, s: &str) -> Result<String> {
    line_in(field, s, MAX_TEXT)
}

/// 單行純文字：移除看不見的字元、遮蔽已登記的秘密
fn line_in(field: &str, s: &str, max: usize) -> Result<String> {
    if s.chars().count() > max {
        return Err(Error::new(format!("{field} must be at most {max} characters")));
    }
    let s = one_line(s, max);
    if s.is_empty() {
        return Err(Error::new(format!("{field} must not be blank")));
    }
    Ok(chat::mask().stored(&s))
}

/// 其他作法與相關：筆數與每一項的上限
fn extras(others: &[OtherArg], refs: &[String]) -> Result<(Vec<Other>, Vec<String>)> {
    if others.len() > MAX_OTHERS {
        return Err(Error::new(format!("at most {MAX_OTHERS} others")));
    }
    let others = others
        .iter()
        .map(|o| {
            Ok(Other {
                name: line_in("others.name", &o.name, MAX_OTHER_NAME)?,
                note: line_in("others.note", &o.note, MAX_OTHER_NOTE)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((others, related(refs)?))
}

/// 相關的檔案、commit、MR、Issue：重複的只留一個
pub(super) fn related(refs: &[String]) -> Result<Vec<String>> {
    if refs.len() > MAX_REFS {
        return Err(Error::new(format!("at most {MAX_REFS} refs")));
    }
    let mut out: Vec<String> = Vec::new();
    for r in refs {
        let r = line_in("refs", r, MAX_REF)?;
        if !out.contains(&r) {
            out.push(r);
        }
    }
    Ok(out)
}

/// `confirm_later`：記下、列出、撤回。只給 WebUI 對話的回合
pub(super) fn tool(store: &Store, home: &Home, cfg: &Config, from: &Origin, a: Value) -> Result<Value> {
    let c = threads::calling_chat(store, cfg, from)?;
    let agent = from.agent;
    if !cfg.agents.get(agent).is_some_and(|a| a.confirm_later) {
        return Err(Error::new(format!(
            "confirm_later is turned off for {agent} (agents.{agent}.confirm_later); tell the user in your reply instead"
        )));
    }
    let a: ToolArgs = serde_json::from_value(a).map_err(|e| Error::new(format!("invalid arguments: {e}")))?;
    let audit = |mut v: Value| {
        v["via"] = json!("agent");
        v["agent"] = json!(agent);
        v["chat"] = json!(c.id);
        record(home, v)
    };
    match a {
        ToolArgs::Add {
            question,
            chose,
            undo,
            why,
            others,
            refs,
        } => {
            let (question, chose, undo, why) = (
                line("question", &question)?,
                line("chose", &chose)?,
                line("undo", &undo)?,
                line("why", &why)?,
            );
            let (others, refs) = extras(&others, &refs)?;
            // 主對話已刪除的 Thread：以自己為準
            let root = store.chat_root(&c.id).map_or_else(|_| c.id.clone(), |r| r.id);
            let all = json!([question, chose, undo, why, others, refs]).to_string();
            audit(json!({"action": "add", "sha256": sha(&all), "bytes": all.len()}))?;
            let added = store.confirm_add(&NewConfirmation {
                chat: &c.id,
                root: &root,
                schedule: store.chat_schedule(&root)?,
                task: c.task_id,
                agent,
                title: &c.title,
                question: &question,
                chose: &chose,
                undo: &undo,
                why: &why,
                others: &others,
                refs: &refs,
                untrusted: store.chat_tainted(&c.id)?,
            })?;
            let (id, merged) = match added {
                Added::New(id) => (id, false),
                Added::Merged(id) => (id, true),
                Added::Answered(d) => return Ok(answered(&d, &c.id)),
            };
            let open: Vec<Value> = store
                .confirmations_unanswered(&c.id)?
                .iter()
                .filter(|o| o.id != id)
                .map(|o| json!({"id": o.id, "question": one_line(&o.question, BRIEF)}))
                .collect();
            let mut out = json!({"id": id, "open": open});
            if merged {
                out["note"] = json!("The same question was already recorded; this one was counted with it.");
            }
            Ok(out)
        }
        ToolArgs::List {} => {
            let (mut items, mut hidden, mut size, mut cut) = (Vec::new(), Vec::new(), 0, false);
            let mut push = |o: &Confirmation, thread: Option<&str>| {
                let mut v =
                    json!({"id": o.id, "state": o.state, "question": o.question, "chose": o.chose, "undo": o.undo});
                if let Some(w) = &o.why {
                    v["why"] = json!(w);
                }
                if let Some(t) = thread {
                    v["thread_id"] = json!(t);
                }
                size += v.to_string().len();
                if size > LIST_BYTES {
                    cut = true;
                } else {
                    items.push(v);
                }
            };
            for o in store.confirmations_unanswered(&c.id)? {
                push(&o, None);
            }
            // 自己 Thread 的：不受信任的只給筆數 (內容可能是外部人寫的)
            for (t, trusted) in threads::directed(store, cfg, from)? {
                let list = store.confirmations_unanswered(&t.id)?;
                let (show, hide): (Vec<_>, Vec<_>) = list.into_iter().partition(|o| trusted && !o.untrusted);
                show.iter().for_each(|o| push(o, Some(&t.id)));
                if !hide.is_empty() {
                    hidden.push(json!({"thread_id": t.id, "count": hide.len()}));
                }
            }
            Ok(json!({"items": items, "untrusted_threads": hidden, "truncated": cut}))
        }
        ToolArgs::Withdraw { id, reason } => {
            let reason = line("reason", &reason)?;
            // 不是自己的、看不到內容的與不存在的同一句
            let no = || Error::new(format!("you have no open confirmation {id}"));
            let o = store.confirmation(id)?.ok_or_else(no)?;
            let by_lead = o.chat != c.id;
            if by_lead
                && (o.untrusted
                    || !threads::directed(store, cfg, from)?
                        .iter()
                        .any(|(t, trusted)| *trusted && t.id == o.chat))
            {
                return Err(no());
            }
            if !o.unanswered() {
                return Err(Error::new(format!(
                    "confirmation {id} is {}; it cannot be withdrawn",
                    o.state
                )));
            }
            audit(json!({"action": "withdraw", "id": id, "sha256": sha(&reason), "bytes": reason.len()}))?;
            let why = if by_lead { format!("{agent}: {reason}") } else { reason };
            store.confirm_withdraw(id, &why)?;
            Ok(json!({"id": id, "withdrawn": true}))
        }
    }
}

/// 使用者回答過相同的問題：把答案直接給 agent
fn answered(d: &Confirmation, chat: &str) -> Value {
    let mut v = json!({"id": d.id, "question": d.question});
    match &d.answer {
        Some(a) => {
            v["answer"] = json!(chat::mask().stored(a));
            v["note"] = json!("The user already answered this question. Follow the answer; nothing new was recorded.");
            // 等著送到這段對話的修改就在這裡送達：附上與開新回合時相同的內容
            if d.state == "sending" && d.chat == chat {
                v["change"] = json!(chat::mask().stored(&format!("{}\n\n{CHANGE_RULE}", change_text(d))));
            }
        }
        None => {
            v["agreed"] = json!(d.chose);
            v["note"] = json!("The user already agreed to this approach. Use it; nothing new was recorded.");
        }
    }
    v
}

// ---------------------------------------------------------------- 送回 agent

/// 使用者同意、還沒告訴 agent 的：(id, 接在提示後面的一行)；回合開始後以 `confirm_told` 記下
pub(super) fn agreed(store: &Store, chat: &str) -> (Vec<i64>, String) {
    let mut list = store.confirm_untold(chat).unwrap_or_default();
    list.truncate(AGREED_LISTED);
    if list.is_empty() {
        return (Vec::new(), String::new());
    }
    let names: Vec<String> = list
        .iter()
        .map(|c| {
            let (q, chose) = (one_line(&c.question, BRIEF), one_line(&c.chose, BRIEF));
            format!("#{}「{q}」採用「{chose}」", c.id)
        })
        .collect();
    let text = format!(
        "\n\n[uran] 使用者同意了這些待追認的作法：{}。這只接受作法，不是核准。",
        names.join("、")
    );
    (list.iter().map(|c| c.id).collect(), text)
}

/// 一筆修改的文字
fn change_text(c: &Confirmation) -> String {
    let when = local(c.created_ms).map(|t| format!(" ({t})")).unwrap_or_default();
    // 帶進新對話的：不是這個 agent 做的決定，它也沒有原對話的內容
    if let Some(origin) = &c.origin {
        let task = c.task.map(|t| format!("、任務 #{t}")).unwrap_or_default();
        let refs = if c.refs.is_empty() {
            String::new()
        } else {
            format!("\n相關 (當時寫的)：{}", c.refs.join("、"))
        };
        return format!(
            "[uran] 待追認 #{}「{}」來自別段對話「{}」(Agent {origin}{task})，那裡先採用「{}」{when}。使用者改成：{}\n\
             改回來的方式 (當時寫的)：{}{refs}\n你沒有那段對話的內容：不確定是哪個 repo、分支或 MR 時，先問使用者。",
            c.id,
            c.question,
            c.title,
            c.chose,
            c.answer.as_deref().unwrap_or_default(),
            c.undo
        );
    }
    format!(
        "[uran] 待追認 #{}「{}」你先採用「{}」{when}。使用者改成：{}\n改回來的方式 (你當時寫的)：{}",
        c.id,
        c.question,
        c.chose,
        c.answer.as_deref().unwrap_or_default(),
        c.undo
    )
}

const CHANGE_RULE: &str = "先看現況再改；已經合併，或要動到的範圍比當時大很多時，先回報。這只決定作法，不是核准。";

/// 當地時間的月、日與時刻
fn local(ms: i64) -> Option<String> {
    let t = time::local(ms, time::host_offset()?);
    t.get(5..).map(str::to_string)
}

/// 回合進行中，或排入的一句還沒開始
fn busy(store: &Store, c: &Chat) -> bool {
    c.state.active() || chat::running(&c.id) || store.thread_is_queued(&c.id).unwrap_or(true)
}

/// 把等著送出的修改合成一句，開始新回合；對話進行中 (含排入的一句還沒開始) 時等它結束。
/// 送不出去時回到未回答並附原因，不重試
pub(super) fn send_due(ctx: &Context, cfg: &Config, store: &Store, here: &dyn Fn(&str) -> bool) {
    let Ok(list) = store.confirm_sending_chats() else {
        return;
    };
    // 等核准的也先不送：先開別的回合，核准後就接續不到。等配額重置的等續跑完
    let free = |c: &Chat| {
        !busy(store, c)
            && !super::quota_resume::holds(store, &c.id)
            && !threads::awaits_approval(store, c).unwrap_or(true)
    };
    for id in list.into_iter().filter(|c| here(c)) {
        let fail = |ids: &[i64], why: &str| {
            let why = chat::mask().stored(&one_line(&crate::sanitize::terminal_safe(why), MAX_TEXT));
            if let Err(e) = store.confirm_failed(ids, &why) {
                dlog!("confirmation: {}", crate::sanitize::terminal_safe(&e.0));
            }
        };
        let all = || -> Vec<i64> {
            let list = store.confirm_sending(&id).unwrap_or_default();
            list.iter().map(|c| c.id).collect()
        };
        match store.chat(&id) {
            Ok(Some(c)) if c.state == State::Closed => {
                fail(&all(), "the chat was archived before this was sent");
                continue;
            }
            Ok(None) => {
                fail(&all(), "the chat was deleted before this was sent");
                continue;
            }
            // 大廳關著：再開啟時才送
            Ok(Some(c)) if free(&c) && !super::lobby::paused(cfg, &c) => {
                // 大廳同時進行的回合滿了：之後再試
                let Ok(_slot) = super::lobby::slot(store, &c) else {
                    continue;
                };
                // 可能要等容器啟動：之後重讀 (期間可能開始別的回合，或取消了送出)
                let ready = web_chats::prepare_send(ctx, cfg, store, &c);
                let c = match store.chat(&id) {
                    Ok(Some(c)) if c.state.resting() && free(&c) => c,
                    _ => continue,
                };
                let untrusted = match ready {
                    Ok(u) => u,
                    Err(why) => {
                        fail(&all(), &why);
                        continue;
                    }
                };
                send(ctx, cfg, store, &c, untrusted, &fail);
            }
            _ => {}
        }
    }
}

fn send(ctx: &Context, cfg: &Config, store: &Store, c: &Chat, untrusted: bool, fail: &dyn Fn(&[i64], &str)) {
    let room = threads::MAX_PROMPT - 4096;
    let Ok(list) = store.confirm_take(&c.id, room, |c| change_text(c).len() + 2) else {
        return;
    };
    if list.is_empty() {
        return;
    }
    let ids: Vec<i64> = list.iter().map(|c| c.id).collect();
    let mut parts: Vec<String> = list.iter().map(change_text).collect();
    parts.push(CHANGE_RULE.into());
    let text = parts.join("\n\n");
    let sent = record(
        &ctx.home,
        json!({"via": "daemon", "action": "send", "ids": ids, "chat": c.id, "agent": c.agent, "sha256": sha(&text),
               "bytes": text.len(), "loosening": true}),
    )
    .map_err(|e| e.0)
    .and_then(|()| web_chats::begin_send(ctx, cfg, store, c, &text, None, untrusted));
    if let Err(why) = sent {
        // 檢查之後別的回合先開始不算失敗：等它結束再送。回合開始後才失敗的 agent 也沒看到
        let other = !chat::started(&why) && store.chat(&c.id).is_ok_and(|c| c.is_some_and(|c| busy(store, &c)));
        if other && store.confirm_requeue(&ids).is_ok() {
            return;
        }
        fail(&ids, &why);
    }
}

// ---------------------------------------------------------------- 怎麼送回去

/// 「改成…」怎麼送
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    Send,
    /// 先取消封存 (一併重新開啟這個任務)；還沒封存、任務已取消的只重新開啟任務
    Reopen(Option<i64>),
    /// 只能帶進新對話
    New,
    /// 不受信任，又不能送回原對話：只留紀錄
    None,
}

impl Route {
    fn name(self) -> &'static str {
        match self {
            Route::Send => "send",
            Route::Reopen(_) => "reopen",
            Route::New => "new",
            Route::None => "none",
        }
    }
}

/// 帶進的新對話從沒開始過 (例如容器啟動失敗)：沒有要接續的內容，可以改選別的 Agent
fn never_began(o: &Confirmation, c: &Chat) -> bool {
    o.origin.is_some() && !c.session_started && !c.state.active()
}

fn route(store: &Store, cfg: &Config, o: &Confirmation, c: Option<&Chat>) -> Result<Route> {
    let away = if o.untrusted { Route::None } else { Route::New };
    let Some(c) = c else { return Ok(away) };
    if never_began(o, c) {
        return Ok(away);
    }
    if web_chats::same_environment(cfg, c).is_err() || c.bytes.max(0) as u64 >= chats::MAX_CHAT_BYTES {
        return Ok(away);
    }
    let ended = web_chats::ended_thread_task(store, c).map_err(Error::new)?;
    if c.state != State::Closed {
        // 任務已取消的 Thread：先重新開啟任務才能開始回合
        if threads::check_task(store, c).is_ok() {
            return Ok(Route::Send);
        }
        if ended.is_none() {
            return Ok(away);
        }
    } else if store.chat_reopen_check(&cfg.agents, &c.id).is_err() {
        // 對話數已滿：新對話也開不了，送出時說明要先封存一些
        let full = c.origin == "web" && store.chats_open_web()? >= chats::MAX_OPEN;
        return Ok(if full { Route::Reopen(ended) } else { away });
    }
    if let Some(t) = ended.and_then(|t| store.get(t).transpose()).transpose()?
        && store.reopen_conflict(&t)?.is_some()
    {
        return Ok(away);
    }
    Ok(Route::Reopen(ended))
}

/// 「改成…」(WebUI 與 CLI 共用)：檢查、寫稽核 (`audit`)、需要時取消封存或開新對話，再交給 daemon 送出 ([`send_due`])
fn change_items(
    store: &Store,
    cfg: &Config,
    a: &ConfirmChange,
    by: &str,
    audit: &dyn Fn(Value) -> Result<()>,
) -> Result<String> {
    let mut items: Vec<(i64, &str)> = Vec::new();
    let mut first: Option<Confirmation> = None;
    let mut away = false;
    for i in &a.items {
        let id = id_i64(i.id);
        let o = find(store, id)?;
        if !matches!(o.state.as_str(), "open" | "later" | "agreed" | "sending") {
            return Err(Error::new(format!("confirmation {id} is {}", o.state)));
        }
        if first.as_ref().is_some_and(|f| f.chat != o.chat) {
            return Err(Error::new("the items belong to different chats; send them separately"));
        }
        // 上次寫的在 WebUI 遮蔽過，原樣送回會把記號當成內容
        if let Some(old) = &o.answer
            && chat::mask().check_edit(old, i.text.as_str()).is_err()
        {
            return Err(Error::new(format!(
                "the previous answer of confirmation {id} has a uran secret, shown as [secret]; replace that mark and send it again"
            )));
        }
        // 不受信任的混在裡面時整批不能帶進新對話
        away |= o.untrusted;
        items.push((id, i.text.as_str()));
        first.get_or_insert(o);
    }
    let mut first = first.ok_or_else(|| Error::new("no items"))?;
    first.untrusted = away;
    let c = store.chat(&first.chat)?;
    let how = route(store, cfg, &first, c.as_ref())?;
    let ids: Vec<i64> = items.iter().map(|(i, _)| *i).collect();
    let texts: Vec<&str> = items.iter().map(|(_, t)| *t).collect();
    let all = texts.join("\n");
    let mut fields = json!({"action": "change", "ids": ids, "chat": first.chat, "to": a.agent.as_ref().map(|n| n.as_str()),
                        "reopen": matches!(how, Route::Reopen(_)), "sha256": sha(&all), "bytes": all.len(), "loosening": true});
    if let Route::Reopen(Some(t)) = how {
        fields["task_id"] = json!(t);
    }
    // 同送出下一句：排程開的對話之後不自動封存，稍後喚醒的次數歸零
    let spoke = |chat: &str| {
        if let Err(e) = store.user_spoke(chat) {
            dlog!("chat {chat}: {}", crate::sanitize::terminal_safe(&e.0));
        }
    };
    match (how, &a.agent, c) {
        (Route::Send | Route::Reopen(_), Some(_), _) => Err(Error::new(
            "the original chat can still take the change; send it there (without an agent)",
        )),
        (Route::Send, None, _) => {
            audit(fields)?;
            spoke(&first.chat);
            store.confirm_change(&first.chat, &items, None)?;
            Ok(first.chat)
        }
        (Route::Reopen(_), None, _) if !a.reopen => Err(Error::new(
            "the chat is archived or its task has ended; confirm that both may be reopened",
        )),
        (Route::Reopen(task), None, Some(c)) => {
            audit(fields)?;
            // 一起成功或一起取消：修改存不進去時，對話與任務不會只被重新開啟
            store.immediate(|| {
                web_chats::unarchive(store, cfg, &c, task, by)?;
                spoke(&c.id);
                store.confirm_change(&c.id, &items, None)
            })?;
            Ok(c.id)
        }
        (Route::New, Some(name), old) => {
            let env = cfg
                .agents
                .get(name.as_str())
                .map(|a| a.environment.clone())
                .ok_or_else(|| Error::new(format!("agent {} does not exist", name.as_str())))?;
            if store.chats_open_web()? >= chats::MAX_OPEN {
                return Err(Error::new(format!(
                    "there are already {} open chats; archive some first",
                    chats::MAX_OPEN
                )));
            }
            audit(fields)?;
            let id = chat::new_uuid()?;
            store.chat_create(&id, name.as_str(), &env, "web", None, &chats::title_of(&first.question))?;
            if let Err(e) = store.confirm_change(&id, &items, Some(name.as_str())) {
                let _ = store.chat_transition(&id, Transition::Close);
                return Err(e);
            }
            // 上一段沒開始過的新對話不再用到：不留一段空的
            if let Some(c) = old.filter(|c| never_began(&first, c) && c.state != State::Closed)
                && store.confirm_sending(&c.id)?.is_empty()
            {
                let _ = store.chat_transition(&c.id, Transition::Close);
            }
            Ok(id)
        }
        (Route::New, None, _) => Err(Error::new(
            "the original chat cannot take the change; choose an agent for a new chat",
        )),
        _ => Err(Error::new(
            "the original chat cannot take the change, and an untrusted item cannot move to a new chat",
        )),
    }
}

fn find(store: &Store, id: i64) -> Result<Confirmation> {
    store
        .confirmation(id)?
        .ok_or_else(|| Error::new(format!("confirmation {id} does not exist")))
}

/// 同意、之後再說、移回未回答 (WebUI 與 CLI 共用)
fn move_items(store: &Store, ids: &[i64], to: ConfirmDo) -> Result<()> {
    match to {
        ConfirmDo::Agree => store.confirm_agree(ids),
        ConfirmDo::Later => store.confirm_later(ids),
        ConfirmDo::Reopen => store.confirm_reopen(ids),
    }
}

// ---------------------------------------------------------------- WebUI

pub(super) fn list(ctx: &Context, mask: &Masker) -> OpResult {
    let cfg = load_cfg(ctx)?;
    let st = Store::open(&ctx.home).map_err(internal)?;
    let mut out = Vec::new();
    // 每 3 秒讀一次：同一段對話只查一次
    let mut chats = HashMap::new();
    let mut routes = HashMap::new();
    for o in st.confirmations().map_err(internal)? {
        let place = match chats.entry(o.chat.clone()) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => e.insert(place(&st, &o.chat).map_err(internal)?),
        };
        let how = match routes.entry((o.chat.clone(), o.untrusted)) {
            Entry::Occupied(e) => *e.get(),
            Entry::Vacant(e) => *e.insert(route(&st, &cfg, &o, place.chat.as_ref()).map_err(internal)?),
        };
        let (from, there) = came_from(&st, &o).map_err(internal)?;
        out.push(view(mask, o, place, how, from, there));
    }
    to_value(fit(out.into_iter()))
}

/// [`answered`] 的結果：對話中是 miranda 的精簡格式 (一行一欄)，或 JSON
fn told(result: &str) -> bool {
    match serde_json::from_str::<Value>(result) {
        Ok(v) => v.get("answer").or(v.get("agreed")).is_some(),
        Err(_) => result
            .lines()
            .any(|l| l.starts_with("answer:") || l.starts_with("agreed:")),
    }
}

/// 記下時的對話與改了什麼 (展開時才讀)
pub(super) fn context(ctx: &Context, mask: &Masker, a: &ConfirmById) -> OpResult {
    let st = Store::open(&ctx.home).map_err(internal)?;
    let o = find(&st, id_i64(a.id)).map_err(|e| e.0)?;
    let is = |v: Option<&Value>, result: Option<&str>| {
        // 已回答過、只拿到答案的不是記下它的那一次
        let Some(v) = v.filter(|_| !result.is_some_and(told)) else {
            return false;
        };
        let same = |k: &str, want: &str| v[k].as_str().is_some_and(|t| decided::same_text(t, want));
        v["action"] == "add" && same("question", &o.question) && same("chose", &o.chose)
    };
    let call = decided::Call {
        tools: &[TOOL],
        is: &is,
        from_ms: o.created_ms,
        until_ms: o.updated_ms,
        refs: &o.refs,
    };
    let mut moment = None;
    // 帶進新對話的：記下它的是原本那段
    for id in [Some(&o.chat), o.from_chat.as_ref()].into_iter().flatten() {
        if st.chat(id).map_err(internal)?.is_some() {
            moment = decided::moment(&ctx.home, mask, id, &call).map_err(internal)?;
        }
        if moment.is_some() {
            break;
        }
    }
    to_value(MomentView { moment })
}

/// 答案送回的對話、它上面的主對話與各自目前的任務
struct Place {
    chat: Option<Chat>,
    path: Vec<String>,
    tasks: Vec<u64>,
    /// 最上層主對話的標題 (這段是 Thread 時)
    lead: Option<String>,
}

fn place(st: &Store, id: &str) -> Result<Place> {
    let chat = st.chat(id)?;
    let (mut path, mut tasks) = (vec![id.to_string()], Vec::new());
    let (mut at, mut lead) = (chat.clone(), None);
    while let Some(x) = at {
        tasks.extend(x.task_id.and_then(|t| u64::try_from(t).ok()));
        // 層數最多 3：更長是資料損壞
        at = match x.parent.filter(|_| path.len() < 8) {
            Some(p) => {
                path.push(p.clone());
                let up = st.chat(&p)?;
                lead = up.as_ref().map(|c| c.title.clone()).or(lead);
                up
            }
            None => None,
        };
    }
    Ok(Place {
        chat,
        path,
        tasks,
        lead,
    })
}

/// 帶進新對話的：原本的對話與它上面的主對話 (原本的對話已刪除時只剩它自己與最上層)
fn came_from(st: &Store, o: &Confirmation) -> Result<(Vec<String>, bool)> {
    let Some(id) = &o.from_chat else {
        return Ok((Vec::new(), false));
    };
    let Place { mut path, chat, .. } = place(st, id)?;
    if !path.contains(&o.root) {
        path.push(o.root.clone());
    }
    Ok((path, chat.is_some()))
}

fn view(mask: &Masker, o: Confirmation, at: &Place, how: Route, from: Vec<String>, there: bool) -> ConfirmationView {
    let c = at.chat.as_ref();
    // 對話之後換了任務時，記下時的那個也算
    let mut tasks = at.tasks.clone();
    if let Some(t) = o
        .task
        .and_then(|t| u64::try_from(t).ok())
        .filter(|t| !tasks.contains(t))
    {
        tasks.push(t);
    }
    // Thread 已刪除時找不到它上面的對話：以記下時最上層的主對話補上，它的核准與 merge 仍要提醒
    let mut path = at.path.clone();
    if o.from_chat.is_none() && !path.contains(&o.root) {
        path.push(o.root.clone());
    }
    ConfirmationView {
        id: o.id.max(0) as u64,
        agent: mask.field(&o.agent),
        question: mask.editable(&o.question),
        chose: mask.editable(&o.chose),
        undo: mask.editable(&o.undo),
        why: o.why.as_deref().map(|t| mask.editable(t)),
        others: o
            .others
            .iter()
            .map(|x| OtherView {
                name: mask.editable(&x.name),
                note: mask.editable(&x.note),
            })
            .collect(),
        refs: o.refs.iter().map(|t| mask.editable(t)).collect(),
        files: match &o.from_chat {
            Some(id) if there => Some(id.clone()),
            _ => c.map(|c| c.id.clone()),
        },
        lead: at.lead.as_deref().map(|t| mask.field(t)),
        answer: o.answer.as_deref().map(|t| mask.editable(t)),
        note: o.note.as_deref().map(|t| mask.editable(t)),
        untrusted: o.untrusted,
        times: o.times.clamp(1, i64::from(u32::MAX)) as u32,
        created_ms: o.created_ms,
        updated_ms: o.updated_ms,
        title: mask.field(c.map_or(&o.title, |c| &c.title)),
        chat_state: c.map(|c| super::chat::shown_state(c).to_string()),
        path,
        from,
        tasks,
        route: how.name().into(),
        reopens_task: match how {
            Route::Reopen(t) => t.and_then(|t| u64::try_from(t).ok()),
            _ => None,
        },
        state: o.state,
        chat: o.chat,
    }
}

pub(super) fn act(ctx: &Context, mask: &Masker, actor: &Username, a: &ConfirmAct) -> OpResult {
    let st = Store::open(&ctx.home).map_err(internal)?;
    let ids: Vec<i64> = a.ids.iter().map(|i| id_i64(*i)).collect();
    for id in &ids {
        find(&st, *id).map_err(|e| e.0)?;
    }
    audit_first(
        ctx,
        "confirmation",
        Some(actor),
        json!({"action": a.action, "ids": ids}),
    )?;
    move_items(&st, &ids, a.action).map_err(|e| mask.field(&e.0))?;
    Ok(json!({}))
}

pub(super) fn change(ctx: &Context, mask: &Masker, actor: &Username, a: &ConfirmChange) -> OpResult {
    let cfg = load_cfg(ctx)?;
    let st = Store::open(&ctx.home).map_err(internal)?;
    let audit = |v| audit_first(ctx, "confirmation", Some(actor), v).map_err(Error::new);
    let chat = change_items(&st, &cfg, a, &format!("web:{}", actor.as_str()), &audit).map_err(|e| mask.field(&e.0))?;
    Ok(json!({"chat": chat}))
}

// ---------------------------------------------------------------- CLI

/// `uran confirmations`
pub fn cli(ctx: &Context, cmd: ConfirmCmd) -> Result<()> {
    let st = Store::open(&ctx.home)?;
    let safe = crate::sanitize::terminal_safe;
    let audit = |mut v: Value| {
        v["via"] = json!("cli");
        record(&ctx.home, v)
    };
    let (ids, to) = match cmd {
        ConfirmCmd::List { all } => {
            for o in st.confirmations()? {
                if !all && !o.unanswered() && o.state != "sending" {
                    continue;
                }
                let mark = if o.untrusted { ", untrusted" } else { "" };
                let when = local(o.created_ms).unwrap_or_default();
                println!(
                    "#{} [{}{mark}] {} ({}, {when})",
                    o.id,
                    o.state,
                    safe(&o.question),
                    safe(&o.agent)
                );
                println!("    chose:  {}", safe(&o.chose));
                println!("    undo:   {}", safe(&o.undo));
                if let Some(w) = &o.why {
                    println!("    why:    {}", safe(w));
                }
                for x in &o.others {
                    println!("    other:  {} ({})", safe(&x.name), safe(&x.note));
                }
                if !o.refs.is_empty() {
                    println!("    refs:   {}", safe(&o.refs.join(", ")));
                }
                if let Some(a) = &o.answer {
                    println!("    change: {}", safe(a));
                }
                if let Some(n) = &o.note {
                    println!("    note:   {}", safe(n));
                }
                println!("    chat:   {} {}", o.chat, safe(&o.title));
            }
            return Ok(());
        }
        ConfirmCmd::Change {
            id,
            text,
            reopen,
            agent,
        } => {
            // 同 WebUI 的檢查
            let a: ConfirmChange =
                serde_json::from_value(json!({"items": [{"id": id, "text": text}], "reopen": reopen, "agent": agent}))
                    .map_err(|e| Error::new(e.to_string()))?;
            let chat = change_items(&st, &ctx.cfg, &a, "cli", &audit)?;
            println!("the core daemon sends it to chat {chat} when no turn is running there");
            return Ok(());
        }
        ConfirmCmd::Agree { ids } => (ids, ConfirmDo::Agree),
        ConfirmCmd::Later { ids } => (ids, ConfirmDo::Later),
    };
    // 同 WebUI 的檢查 (正整數、不重複)
    let a: ConfirmAct =
        serde_json::from_value(json!({"ids": ids, "action": to})).map_err(|e| Error::new(e.to_string()))?;
    let ids: Vec<i64> = a.ids.iter().map(|i| id_i64(*i)).collect();
    for id in &ids {
        find(&st, *id)?;
    }
    audit(json!({"action": a.action, "ids": ids}))?;
    move_items(&st, &ids, a.action)?;
    println!(
        "{}",
        match a.action {
            ConfirmDo::Agree => "agreed; the agent is told in its next turn",
            _ => "moved to later",
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::chat::tests::{Fake, OK, SERIAL, events, fake, new_chat, session_of, settle, turn};
    use super::super::services::TEST_READY;
    use super::*;

    fn open(f: &Fake) -> Store {
        Store::open(&f.ctx.home).unwrap()
    }

    fn actor() -> Username {
        Username::parse("puck").unwrap()
    }

    fn act_on(f: &Fake, ids: &[i64], action: &str) -> OpResult {
        let a = serde_json::from_value(json!({"ids": ids, "action": action})).unwrap();
        act(&f.ctx, &Masker::new(&[]), &actor(), &a)
    }

    fn change_to(f: &Fake, items: &[(i64, &str)], reopen: bool, agent: Option<&str>) -> OpResult {
        let items: Vec<Value> = items.iter().map(|(id, t)| json!({"id": id, "text": t})).collect();
        let mut v = json!({"items": items, "reopen": reopen});
        if let Some(a) = agent {
            v["agent"] = json!(a);
        }
        change(&f.ctx, &Masker::new(&[]), &actor(), &serde_json::from_value(v).unwrap())
    }

    fn note(f: &Fake, c: &Chat, question: &str) -> i64 {
        let st = open(f);
        let root = st.chat_root(&c.id).unwrap();
        let added = st
            .confirm_add(&NewConfirmation {
                chat: &c.id,
                root: &root.id,
                schedule: None,
                task: None,
                agent: &c.agent,
                title: &c.title,
                question,
                chose: "30 分鐘",
                undo: "改 auth/session.ts",
                why: "w",
                others: &[],
                refs: &[],
                untrusted: c.untrusted,
            })
            .unwrap();
        match added {
            Added::New(id) => id,
            other => panic!("{other:?}"),
        }
    }

    fn state(f: &Fake, id: i64) -> String {
        open(f).confirmation(id).unwrap().unwrap().state
    }

    fn row(f: &Fake, id: i64) -> Value {
        let v = list(&f.ctx, &Masker::new(&[])).unwrap();
        v.as_array().unwrap().iter().find(|v| v["id"] == id).unwrap().clone()
    }

    fn setup(script: &str) -> Fake {
        TEST_READY.set(true);
        let f = fake(script);
        f.ctx.cfg.save(&f.ctx.home).unwrap();
        f
    }

    fn sent(f: &Fake) -> String {
        std::fs::read_to_string(&f.args).unwrap_or_default()
    }

    fn audit_log(f: &Fake) -> String {
        std::fs::read_dir(f.ctx.home.path(crate::audit::HOST_DIR))
            .unwrap()
            .flatten()
            .map(|e| std::fs::read_to_string(e.path()).unwrap())
            .collect()
    }

    struct Turn {
        f: Fake,
        chat: Chat,
        session: String,
        ip: String,
    }

    impl Turn {
        fn new() -> Turn {
            let f = setup("exec sleep 30");
            let chat = new_chat(&f);
            Turn::of(f, chat)
        }

        fn of(f: Fake, chat: Chat) -> Turn {
            turn(&f, &chat, "go").unwrap();
            let session = session_of(&chat.id);
            let ip = crate::agents::ip_of(&f.cfg.environments, "default").unwrap();
            Turn { f, chat, session, ip }
        }

        fn call_as(&self, agent: &str, session: &str, source: Option<&str>, a: Value) -> Result<Value> {
            let from = Origin {
                agent,
                session,
                source,
                host: None,
            };
            tool(&open(&self.f), &self.f.ctx.home, &self.f.cfg, &from, a)
        }

        fn call(&self, a: Value) -> Result<Value> {
            self.call_as("main", &self.session, Some(&self.ip), a)
        }

        fn end(&self) {
            chat::stop(&self.chat.id, None);
            settle(&self.f, &self.chat.id);
        }
    }

    fn add(question: &str, chose: &str) -> Value {
        json!({"action": "add", "question": question, "chose": chose, "undo": "revert", "why": "safer"})
    }

    /// 記下 q、c，換掉一個欄位
    fn with(field: &str, v: Value) -> Value {
        let mut a = add("q", "c");
        a[field] = v;
        a
    }

    /// 記下、列出其他未回答的、撤回；秘密遮蔽、看不見的字元移除、稽核只有雜湊；回答過的直接給答案
    #[test]
    fn the_tool_records_lists_and_withdraws() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        chat::add_secret("sekrit-value-123");
        let t = Turn::new();
        let a = t.call(add("閒置\u{200b}多久\n登出 sekrit-value-123", "30")).unwrap();
        assert_eq!(a["open"], json!([]));
        let a = a["id"].as_i64().unwrap();
        let st = open(&t.f);
        let q = st.confirmation(a).unwrap().unwrap().question;
        assert!(
            !q.contains("sekrit") && !q.contains('\n') && !q.contains('\u{200b}'),
            "{q}"
        );
        let b = t.call(add("名稱", "foo")).unwrap();
        assert_eq!(b["open"][0]["id"], a);
        let b = b["id"].as_i64().unwrap();
        // 相同的併成一筆
        assert_eq!(t.call(add("名稱", "foo")).unwrap()["id"], b);
        let items = t.call(json!({"action": "list"})).unwrap();
        assert_eq!(items["items"].as_array().unwrap().len(), 2);
        t.call(json!({"action": "withdraw", "id": a, "reason": "moot"}))
            .unwrap();
        assert_eq!(state(&t.f, a), "withdrawn");
        act_on(&t.f, &[b], "agree").unwrap();
        assert!(
            t.call(json!({"action": "withdraw", "id": b, "reason": "x"}))
                .unwrap_err()
                .0
                .contains("agreed")
        );
        let v = t.call(add("名稱", "bar")).unwrap();
        assert_eq!((&v["id"], &v["agreed"]), (&json!(b), &json!("foo")));
        let log = audit_log(&t.f);
        assert!(log.contains("\"confirmation\"") && log.contains("sha256"));
        assert!(!log.contains("閒置") && !log.contains("sekrit-value"));
        t.end();
    }

    /// 繞過：別的來源 IP、別的 Agent、結束的回合、關閉的 Agent、別段對話的、太長、多的欄位；agent 不能同意或改
    #[test]
    fn the_tool_is_bound_to_the_turn() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut t = Turn::new();
        for (agent, session, source) in [
            ("main", t.session.as_str(), None),
            ("main", t.session.as_str(), Some("10.0.0.9")),
            ("main", "ffffffffffffffff", Some(t.ip.as_str())),
            ("dev", t.session.as_str(), Some(t.ip.as_str())),
        ] {
            assert!(
                t.call_as(agent, session, source, add("q", "c")).is_err(),
                "{agent} {source:?}"
            );
        }
        let id = t.call(add("q", "c")).unwrap()["id"].as_i64().unwrap();
        let theirs = note(&t.f, &new_chat(&t.f), "其他對話");
        for bad in [
            add(&"問".repeat(501), "c"),
            add(" \u{200b}", "c"),
            json!({"action": "add", "question": "q", "chose": "c"}),
            json!({"action": "add", "question": "q", "chose": "c", "undo": "u"}),
            json!({"action": "add", "question": "q", "chose": "c", "undo": "u", "why": "w", "chat": "x"}),
            with("why", json!(" ")),
            with("why", json!("w".repeat(501))),
            with("refs", json!(vec!["r"; 9])),
            with("refs", json!(["\u{200b}"])),
            with("refs", json!(["r".repeat(201)])),
            with("others", json!(vec![json!({"name": "n", "note": "n"}); 5])),
            with("others", json!([{"name": "n".repeat(81), "note": "n"}])),
            with("others", json!([{"name": "n"}])),
            with("others", json!([{"name": "n", "note": "n", "pick": true}])),
            json!({"action": "agree", "ids": [id]}),
            json!({"action": "change", "id": id, "text": "x"}),
            json!({"action": "Withdraw", "id": id, "reason": "x"}),
            json!({"action": "withdraw", "id": theirs, "reason": "x"}),
            json!({"action": "withdraw", "id": -1, "reason": "x"}),
            json!({}),
        ] {
            assert!(t.call(bad.clone()).is_err(), "{bad}");
        }
        assert_eq!((state(&t.f, id), state(&t.f, theirs)), ("open".into(), "open".into()));
        let items = t.call(json!({"action": "list"})).unwrap();
        assert_eq!(items["items"].as_array().unwrap().len(), 1);
        t.f.cfg.agents.get_mut("main").unwrap().confirm_later = false;
        assert!(t.call(add("q2", "c")).unwrap_err().0.contains("turned off"));
        t.f.cfg.agents.get_mut("main").unwrap().confirm_later = true;
        t.end();
        assert!(t.call(add("q3", "c")).is_err(), "the turn ended");
    }

    /// 理由、其他作法、相關：遮蔽、單行、去掉重複；再次記下時換成新的。那一刻由對話的事件找到
    #[test]
    fn reasons_are_stored_and_the_moment_is_found() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        chat::add_secret("sekrit-value-123");
        let t = Turn::new();
        let mut a = with("why", json!("較安全\nsekrit-value-123"));
        a["others"] = json!([{"name": "Redis", "note": "多一個\nsekrit-value-123"}]);
        a["refs"] = json!(["src/a.rs:1", "group/app!3", "src/a.rs:1", "sekrit-value-123"]);
        let id = t.call(a.clone()).unwrap()["id"].as_i64().unwrap();
        let v = row(&t.f, id);
        assert_eq!(v["why"], "較安全 [secret]");
        assert_eq!(v["others"], json!([{"name": "Redis", "note": "多一個 [secret]"}]));
        assert_eq!(v["refs"], json!(["src/a.rs:1", "group/app!3", "[secret]"]));
        assert!(!audit_log(&t.f).contains("較安全"));
        let ask = |id: i64| {
            let a = serde_json::from_value(json!({"id": id})).unwrap();
            context(&t.f.ctx, &Masker::new(&[]), &a)
        };
        assert_eq!(ask(id).unwrap(), json!({"moment": null}), "not in the events");
        assert!(ask(id + 1).is_err());
        // 事件由回合的串流寫入
        let path = chats::event_path(&t.f.ctx.home, &t.chat.id).unwrap();
        let last = events(&t.f, &t.chat.id).pop().unwrap();
        let used = uran_web_proto::chats::ChatEvent {
            seq: last.seq + 1,
            ts_ms: time::now_ms(),
            turn: last.turn,
            tool: Some(TOOL.into()),
            input: Some(a.to_string().replace("sekrit-value-123", "[secret]")),
            tool_use_id: Some("t".into()),
            ..chats::event("tool_use", None)
        };
        chats::append(&path, &[used], |_| Ok(())).unwrap();
        let m = ask(id).unwrap();
        assert_eq!(m["moment"]["seq"], last.seq + 1);
        assert_eq!(
            m["moment"]["said"][0],
            json!({"user": true, "text": "go", "truncated": false})
        );

        // 回答後再問到同一題、只拿到答案的那一次不是記下它的
        let again = |seq, e| uran_web_proto::chats::ChatEvent {
            seq,
            ts_ms: time::now_ms(),
            turn: last.turn,
            tool_use_id: Some("t2".into()),
            ..e
        };
        let (mut call, result) = (
            chats::event("tool_use", None),
            chats::event("tool_result", Some("id: 1\nanswer: 改".into())),
        );
        (call.tool, call.input) = (Some(TOOL.into()), Some(add("q", "c").to_string()));
        chats::append(&path, &[again(last.seq + 2, call), again(last.seq + 3, result)], |_| {
            Ok(())
        })
        .unwrap();
        assert_eq!(ask(id).unwrap()["moment"]["seq"], last.seq + 1);
        for (text, is) in [
            (r#"{"id":1,"agreed":"c"}"#, true),
            ("agreed: c\nid: 1", true),
            (r#"{"id":1,"open":[]}"#, false),
            ("id: 1\nopen:\n  question: answer: x", false),
        ] {
            assert_eq!(told(text), is, "{text}");
        }

        t.call(with("why", json!("換了理由"))).unwrap();
        let v = row(&t.f, id);
        assert_eq!(
            (&v["why"], &v["others"], &v["refs"]),
            (&json!("換了理由"), &json!([]), &json!([]))
        );
        t.end();
    }

    /// 主對話看得到、可以撤回自己 Thread 的；不受信任的只看得到筆數
    #[test]
    fn a_lead_manages_the_items_of_its_threads() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut f = setup("exec sleep 30");
        f.cfg.agents.get_mut("main").unwrap().modes = vec!["coordinate".into()];
        let lead = new_chat(&f);
        let st = open(&f);
        let thread = |untrusted: bool| {
            let id = chat::new_uuid().unwrap();
            st.thread_create(&id, "main", "default", &lead.id, "t", 0).unwrap();
            let task = st.add("t", "b", "thread").unwrap();
            st.chat_set_task(&id, if untrusted { 9999 } else { task }).unwrap();
            st.chat(&id).unwrap().unwrap()
        };
        let (good, bad) = (thread(false), thread(true));
        let (g, b) = (note(&f, &good, "好的"), note(&f, &bad, "外部寫的"));
        let t = Turn::of(f, lead);
        let v = t.call(json!({"action": "list"})).unwrap();
        assert_eq!(v["items"].as_array().unwrap().len(), 1, "{v}");
        assert_eq!(v["items"][0]["thread_id"], json!(good.id));
        assert_eq!(v["untrusted_threads"], json!([{"thread_id": bad.id, "count": 1}]));
        assert!(!v.to_string().contains("外部寫的"));
        let withdraw = |id| t.call(json!({"action": "withdraw", "id": id, "reason": "handled"}));
        assert!(withdraw(b).unwrap_err().0.contains("no open confirmation"));
        withdraw(g).unwrap();
        let note = open(&t.f).confirmation(g).unwrap().unwrap().note.unwrap();
        assert_eq!(note, "main: handled");
        // 關掉指揮：不再看得到
        let mut t = t;
        t.f.cfg.agents.get_mut("main").unwrap().modes.clear();
        let v = t.call(json!({"action": "list"})).unwrap();
        assert_eq!((&v["items"], &v["untrusted_threads"]), (&json!([]), &json!([])));
        t.end();
    }

    /// 同意不開始回合，附在下一個回合一次；「改成…」合成一句開新回合，只送一次
    #[test]
    fn changes_start_one_turn_and_agreements_wait() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = setup(OK);
        let c = new_chat(&f);
        let (a, b, d) = (note(&f, &c, "甲"), note(&f, &c, "乙"), note(&f, &c, "丙"));
        act_on(&f, &[a], "agree").unwrap();
        threads::tick(&f.ctx);
        let spoke = || -> i64 {
            let st = open(&f);
            st.conn_for_tests()
                .query_row("SELECT user_spoke FROM chats WHERE id = ?1", [&c.id], |r| r.get(0))
                .unwrap()
        };
        open(&f)
            .conn_for_tests()
            .execute("UPDATE chats SET user_spoke = 0", [])
            .unwrap();
        assert_eq!(
            open(&f).chat(&c.id).unwrap().unwrap().turn,
            0,
            "agreeing starts nothing"
        );
        assert_eq!(
            change_to(&f, &[(b, "60 分鐘"), (d, "不要")], false, None).unwrap()["chat"],
            json!(c.id)
        );
        assert_eq!(spoke(), 1, "same as sending a message");
        assert_eq!((state(&f, b), state(&f, d)), ("sending".into(), "sending".into()));
        threads::tick(&f.ctx);
        settle(&f, &c.id);
        let args = sent(&f);
        assert!(
            args.contains(&format!("待追認 #{b}「乙」你先採用「30 分鐘」")),
            "{args}"
        );
        assert!(args.contains("使用者改成：60 分鐘\n改回來的方式 (你當時寫的)：改 auth/session.ts"));
        assert!(args.contains("使用者改成：不要") && args.contains(CHANGE_RULE));
        assert!(
            args.contains(&format!("同意了這些待追認的作法：#{a}「甲」採用「30 分鐘」")) && args.contains("不是核准")
        );
        assert_eq!((state(&f, b), state(&f, d)), ("changed".into(), "changed".into()));
        threads::tick(&f.ctx);
        assert_eq!(open(&f).chat(&c.id).unwrap().unwrap().turn, 1, "sent once");
        // 說過的不再說
        turn(&f, &c, "next").unwrap();
        settle(&f, &c.id);
        assert_eq!(sent(&f).matches("同意了這些待追認").count(), 1);
        assert!(change_to(&f, &[(b, "x")], false, None).unwrap_err().contains("changed"));
        // 送出前取消
        let e = note(&f, &c, "丁");
        change_to(&f, &[(e, "x")], false, None).unwrap();
        act_on(&f, &[e], "reopen").unwrap();
        threads::tick(&f.ctx);
        assert_eq!(
            (state(&f, e).as_str(), open(&f).chat(&c.id).unwrap().unwrap().turn),
            ("open", 2)
        );
        let log = audit_log(&f);
        assert!(
            log.lines()
                .any(|l| l.contains("\"send\"") && l.contains("\"via\":\"daemon\""))
        );
        assert!(log.contains("\"send\"") && log.contains("\"loosening\":true") && !log.contains("60 分鐘"));
    }

    /// 封存的 Thread，同一個 MR 已有別的任務在做：原對話開不回來，改為帶進新對話 (不受信任的不行)
    #[test]
    fn threads_that_cannot_be_reopened_move_to_a_new_chat() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = setup(OK);
        let st = open(&f);
        let lead = new_chat(&f);
        let ext = |iid: u64| crate::tasks::External {
            kind: "mr".into(),
            project_id: 7,
            iid,
            note_id: None,
            author: "alice".into(),
            web_url: "-".into(),
            path: "g/p".into(),
            creator: "alice".into(),
        };
        let id = chat::new_uuid().unwrap();
        st.thread_spawn(
            &f.ctx.cfg.agents,
            &chats::NewThread {
                id: &id,
                agent: "main",
                environment: "default",
                parent: &lead.id,
                title: "review",
                depth: 1,
                task: Some(chats::ThreadTask {
                    title: "MR",
                    body: "b",
                    ext: Some(&ext(3)),
                    ..Default::default()
                }),
                ..Default::default()
            },
            "b",
            "main",
        )
        .unwrap();
        st.thread_dequeue(st.thread_queue().unwrap()[0].id).unwrap();
        let thread = st.chat(&id).unwrap().unwrap();
        let q = note(&f, &thread, "甲");
        // 任務取消、還沒封存：重新開啟任務就能送，不用新對話
        let task = thread.task_id.unwrap();
        let status = |to: &str| {
            st.conn_for_tests()
                .execute(
                    "UPDATE tasks SET status = ?2 WHERE id = ?1",
                    rusqlite::params![task, to],
                )
                .unwrap();
        };
        assert_eq!(row(&f, q)["route"], "send");
        status("cancelled");
        assert_eq!(row(&f, q)["route"], "reopen");
        assert!(
            change_to(&f, &[(q, "x")], false, None)
                .unwrap_err()
                .contains("its task has ended")
        );
        change_to(&f, &[(q, "x")], true, None).unwrap();
        assert_eq!(st.get(task).unwrap().unwrap().status, crate::tasks::Status::Claimed);
        act_on(&f, &[q], "reopen").unwrap();
        st.chat_transition(&id, Transition::Close).unwrap();
        st.thread_tasks_end().unwrap();
        let v = row(&f, q);
        assert_eq!(
            (&v["route"], &v["reopens_task"]),
            (&json!("reopen"), &json!(thread.task_id))
        );
        st.add_external("MR", "", "gitlab", "k", &ext(4), false).unwrap();
        assert_eq!(row(&f, q)["route"], "reopen", "another merge request");
        st.add_external("MR", "", "gitlab", "k2", &ext(3), false).unwrap();
        assert_eq!(row(&f, q)["route"], "new");
        assert!(
            change_to(&f, &[(q, "x")], true, None)
                .unwrap_err()
                .contains("choose an agent")
        );
        let to = change_to(&f, &[(q, "x")], false, Some("main")).unwrap();
        assert_ne!(to["chat"], json!(id));
        // 還沒送到前，原本那段對話 (與它的主對話) 開的 MR 仍要提醒
        assert_eq!(row(&f, q)["from"], json!([id, lead.id]));
        assert_eq!(row(&f, q)["files"], json!(id));
        assert_eq!(row(&f, q)["path"], json!([to["chat"]]));
        // 原本那棵樹與帶進去的新對話再問同一題：都找得到答案；在新對話問到時就算送達，不再另送一次
        let again = |chat: &str| {
            st.confirm_add(&NewConfirmation {
                chat,
                root: chat,
                schedule: None,
                task: None,
                agent: "main",
                title: "t",
                question: "甲",
                chose: "30 分鐘",
                undo: "u",
                why: "w",
                others: &[],
                refs: &[],
                untrusted: false,
            })
            .unwrap()
        };
        assert!(matches!(again(&lead.id), Added::Answered(c) if c.id == q));
        let d = st.confirmation(q).unwrap().unwrap();
        assert_eq!(d.state, "sending");
        assert!(answered(&d, &lead.id)["change"].is_null());
        let v = answered(&d, &d.chat);
        let text = v["change"].as_str().unwrap();
        assert!(text.contains("來自別段對話「") && text.contains("(Agent main") && !text.contains("你先採用"));
        assert!(text.contains("改回來的方式") && text.ends_with(CHANGE_RULE));
        assert!(matches!(again(to["chat"].as_str().unwrap()), Added::Answered(c) if c.id == q));
        assert_eq!(state(&f, q), "changed");
    }

    /// 未封存的對話已滿：取消封存與開新對話都拒絕並說明；主對話的紀錄不見了的 Thread 照樣能送
    #[test]
    fn full_chat_lists_and_lost_coordinators() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = setup(OK);
        let st = open(&f);
        let (c, gone, lead) = (new_chat(&f), new_chat(&f), new_chat(&f));
        let (a, b) = (note(&f, &c, "甲"), note(&f, &gone, "乙"));
        let id = chat::new_uuid().unwrap();
        st.thread_create(&id, "main", "default", &lead.id, "t", 0).unwrap();
        let t = note(&f, &st.chat(&id).unwrap().unwrap(), "丙");
        let sql = |q: &str, id: &str| st.conn_for_tests().execute(q, [id]).unwrap();
        sql("DELETE FROM chats WHERE id = ?1", &lead.id);
        change_to(&f, &[(t, "x")], false, None).unwrap();
        assert_eq!(state(&f, t), "sending");
        sql("DELETE FROM chats WHERE id = ?1", &gone.id);
        st.chat_transition(&c.id, Transition::Close).unwrap();
        while st.chats_open_web().unwrap() < chats::MAX_OPEN {
            new_chat(&f);
        }
        assert_eq!(
            (&row(&f, a)["route"], &row(&f, b)["route"]),
            (&json!("reopen"), &json!("new"))
        );
        for (id, reopen, agent) in [(a, true, None), (b, false, Some("main"))] {
            let e = change_to(&f, &[(id, "x")], reopen, agent).unwrap_err();
            assert!(e.contains("open chats; archive some first"), "{e}");
            assert_eq!(state(&f, id), "open");
        }
        // Thread 自己也刪除後，仍算在它的主對話之下
        sql("DELETE FROM chats WHERE id = ?1", &id);
        assert_eq!(row(&f, t)["path"], json!([id, lead.id]));
    }

    /// 回合進行中就等它結束；啟動失敗回到未回答並留下你寫的內容與原因，不重試
    #[test]
    fn sending_waits_for_the_turn_and_reports_failures() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = setup("exec sleep 30");
        let c = new_chat(&f);
        let id = note(&f, &c, "甲");
        turn(&f, &c, "go").unwrap();
        change_to(&f, &[(id, "60 分鐘")], false, None).unwrap();
        threads::tick(&f.ctx);
        assert_eq!(state(&f, id), "sending");
        // 檢查之後別的回合才開始：放回去等，不算失敗
        let st = open(&f);
        let cfg = Config::load(&f.ctx.home).unwrap();
        send(&f.ctx, &cfg, &st, &c, false, &|_, why| panic!("{why}"));
        let o = st.confirmation(id).unwrap().unwrap();
        assert_eq!(
            (o.state.as_str(), o.answer.as_deref(), o.note),
            ("sending", Some("60 分鐘"), None)
        );
        // 使用者停止：排著的一併取消，不接著開回合；再送一次才送
        chat::stop(&c.id, None);
        settle(&f, &c.id);
        threads::tick(&f.ctx);
        let o = open(&f).confirmation(id).unwrap().unwrap();
        assert_eq!((o.state.as_str(), o.answer.as_deref()), ("open", Some("60 分鐘")));
        assert!(o.note.is_some_and(|n| n.contains("stopped")));
        assert_eq!(open(&f).chat(&c.id).unwrap().unwrap().turn, 1);
        change_to(&f, &[(id, "60 分鐘")], false, None).unwrap();
        TEST_READY.set(false);
        threads::tick(&f.ctx);
        let o = open(&f).confirmation(id).unwrap().unwrap();
        assert_eq!((o.state.as_str(), o.answer.as_deref()), ("open", Some("60 分鐘")));
        assert!(o.note.is_some_and(|n| !n.is_empty()));
        TEST_READY.set(true);
        threads::tick(&f.ctx);
        assert_eq!(state(&f, id), "open", "not retried");
    }

    /// 送進的回合失敗：修改退回並說明，同意的下次再說；等核准時先不送；遮蔽過的答案不能原樣送回
    #[test]
    fn failed_turns_give_back_what_they_carried() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        chat::add_secret("sekrit-value-123");
        let f = setup("exit 1");
        let c = new_chat(&f);
        let (a, b) = (note(&f, &c, "甲"), note(&f, &c, "乙"));
        act_on(&f, &[b], "agree").unwrap();
        change_to(&f, &[(a, "用 sekrit-value-123")], false, None).unwrap();
        let st = open(&f);
        // 審核後不送的留言，這個回合告訴 agent
        st.conn_for_tests()
            .execute(
                "INSERT INTO comment_reviews (agent, chat, task_id, kind, project_id, path, iid, source, call, body, hash, state, created_ms, updated_ms)
                 VALUES ('main', ?1, 0, 'mr', 7, 'g/p', 3, 'comment', '{}', 'x', 'h', 'dropped', 1, 1)",
                [&c.id],
            )
            .unwrap();
        threads::tick(&f.ctx);
        assert_eq!(settle(&f, &c.id).state, State::Failed);
        assert_eq!(st.reviews_untold(&c.id).unwrap().len(), 1, "told again next turn");
        let told = "SELECT turn FROM comment_reviews";
        let turn: Option<i64> = st.conn_for_tests().query_row(told, [], |r| r.get(0)).unwrap();
        assert_eq!(turn, Some(st.chat(&c.id).unwrap().unwrap().turn));
        let o = st.confirmation(a).unwrap().unwrap();
        assert_eq!(
            (o.state.as_str(), o.answer.as_deref()),
            ("open", Some("用 sekrit-value-123"))
        );
        assert!(o.note.is_some_and(|n| n.contains("turn that carried this failed")));
        assert_eq!(st.confirm_untold(&c.id).unwrap()[0].id, b);
        let e = change_to(&f, &[(a, "用 [secret]")], false, None).unwrap_err();
        assert!(e.contains("replace that mark"), "{e}");

        let session = st.chat_last_session(&c.id).unwrap().unwrap().0;
        let ap = st.request_approval(0, "main", "push ci", "h", "x", "").unwrap();
        st.approval_set_session(ap, "main", &session).unwrap();
        change_to(&f, &[(a, "60 分鐘")], false, None).unwrap();
        threads::tick(&f.ctx);
        assert_eq!(state(&f, a), "sending");
        assert_eq!(st.chat(&c.id).unwrap().unwrap().turn, 1);
        // 過期後不必再等
        st.conn_for_tests()
            .execute("UPDATE approvals SET expires_ms = 1 WHERE id = ?1", [ap])
            .unwrap();
        threads::tick(&f.ctx);
        assert_eq!(settle(&f, &c.id).turn, 2);
        // 之後從終端機提出相同的請求：仍連到原本的對話
        st.approval_set_session(ap, "main", "terminal").unwrap();
        let chat: Option<String> = st
            .conn_for_tests()
            .query_row("SELECT chat FROM approvals WHERE id = ?1", [ap], |r| r.get(0))
            .unwrap();
        assert_eq!(chat, Some(c.id));
    }

    /// 你停止帶著修改的回合：一樣退回
    #[test]
    fn stopped_turns_give_back_what_they_carried() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = setup("exec sleep 30");
        let c = new_chat(&f);
        let (x, y) = (note(&f, &c, "甲"), note(&f, &c, "乙"));
        act_on(&f, &[y], "agree").unwrap();
        change_to(&f, &[(x, "60 分鐘")], false, None).unwrap();
        threads::tick(&f.ctx);
        assert_eq!(state(&f, x), "changed");
        assert!(open(&f).confirm_untold(&c.id).unwrap().is_empty());
        chat::stop(&c.id, None);
        settle(&f, &c.id);
        let o = open(&f).confirmation(x).unwrap().unwrap();
        assert_eq!((o.state.as_str(), o.answer.as_deref()), ("open", Some("60 分鐘")));
        assert!(o.note.is_some_and(|n| n.contains("you stopped the turn")));
        assert_eq!(open(&f).confirm_untold(&c.id).unwrap()[0].id, y);
    }

    /// daemon 在取走之後、回合開始之前結束：啟動時退回；你寫過的答案不因 agent 撤回或換作法而不見
    #[test]
    fn undelivered_answers_are_kept() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = setup(OK);
        let c = new_chat(&f);
        let id = note(&f, &c, "甲");
        change_to(&f, &[(id, "60 分鐘")], false, None).unwrap();
        let st = open(&f);
        assert_eq!(st.confirm_take(&c.id, 100, |_| 1).unwrap().len(), 1);
        st.chats_interrupted().unwrap();
        let o = st.confirmation(id).unwrap().unwrap();
        assert_eq!((o.state.as_str(), o.answer.as_deref()), ("open", Some("60 分鐘")));
        assert!(o.note.is_some_and(|n| n.contains("daemon restarted")));
        assert!(
            st.confirm_withdraw(id, "x")
                .unwrap_err()
                .0
                .contains("already wrote an answer")
        );
        let other = NewConfirmation {
            chat: &c.id,
            root: &c.id,
            schedule: None,
            task: Some(12),
            agent: "main",
            title: "t",
            question: "甲",
            chose: "45 分鐘",
            undo: "u",
            why: "w",
            others: &[],
            refs: &[],
            untrusted: false,
        };
        let Added::New(n) = st.confirm_add(&other).unwrap() else {
            panic!("not new")
        };
        // 記下時的任務：對話之後換了任務，merge 的提醒仍找得到
        assert_eq!(row(&f, n)["tasks"], json!([12]));
        assert_eq!(state(&f, id), "open");
    }

    /// 對話以 `claim_task` 接過不受信任的任務：之後記下的不受信任，之前記下的不受影響
    #[test]
    fn claiming_an_untrusted_task_taints_later_items() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let t = Turn::new();
        let st = open(&t.f);
        let id = |v: Value| v["id"].as_i64().unwrap();
        let untrusted = |id: i64| st.confirmation(id).unwrap().unwrap().untrusted;
        let before = id(t.call(add("甲", "30")).unwrap());
        for (flag, want) in [(0, false), (1, true)] {
            let task = st.add("from outside", "b", "test").unwrap();
            st.conn_for_tests()
                .execute(
                    "UPDATE tasks SET untrusted = ?2 WHERE id = ?1",
                    rusqlite::params![task, flag],
                )
                .unwrap();
            st.claim_in(task, "main", None, &t.session, Some(&t.chat.id)).unwrap();
            let after = id(t.call(add(&format!("乙{flag}"), "30")).unwrap());
            assert_eq!((untrusted(before), untrusted(after)), (false, want));
        }
        // 任務回合中另外接的：事件記的是 session
        let c = new_chat(&t.f);
        assert!(!st.chat_claimed_untrusted(&c.id).unwrap());
        let (own, task) = (
            st.add("own", "b", "test").unwrap(),
            st.add("extra", "b", "test").unwrap(),
        );
        st.conn_for_tests()
            .execute("UPDATE tasks SET untrusted = 1 WHERE id = ?1", [task])
            .unwrap();
        let run = st.auto_run_start("main", own, "run-session").unwrap();
        st.conn_for_tests()
            .execute(
                "UPDATE auto_runs SET chat_id = ?2 WHERE id = ?1",
                rusqlite::params![run, c.id],
            )
            .unwrap();
        st.claim_in(task, "main", None, "run-session", Some(&c.id)).unwrap();
        assert!(st.chat_claimed_untrusted(&c.id).unwrap());
        // 它開的 Thread 記下的也是：交代的內容由它寫
        let thread = chat::new_uuid().unwrap();
        st.thread_create(&thread, "main", "default", &c.id, "t", 0).unwrap();
        assert!(st.chat_tainted(&thread).unwrap());
        // 主對話已刪除：不知道它讀過什麼，視為不受信任
        let (lead, orphan) = (new_chat(&t.f), chat::new_uuid().unwrap());
        st.thread_create(&orphan, "main", "default", &lead.id, "t", 0).unwrap();
        assert!(!st.chat_tainted(&orphan).unwrap());
        st.conn_for_tests()
            .execute("DELETE FROM chats WHERE id = ?1", [&lead.id])
            .unwrap();
        assert!(st.chat_tainted(&orphan).unwrap());
        let mr = crate::tasks::gitlab_watch::Item {
            kind: "mr".into(),
            project_id: 7,
            iid: 1,
        };
        assert_eq!(st.mr_chats(&mr, &[task]).unwrap(), [c.id]);
        t.end();
    }

    /// 帶進的新對話開始不了：可以改選別的 Agent，不留下空的對話；開始過的照常接續
    #[test]
    fn a_new_chat_that_never_began_can_be_replaced() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = setup(OK);
        let st = open(&f);
        let c = new_chat(&f);
        let id = note(&f, &c, "甲");
        st.conn_for_tests()
            .execute("DELETE FROM chats WHERE id = ?1", [&c.id])
            .unwrap();
        let moved = |v: Value| v["chat"].as_str().unwrap().to_string();
        assert_eq!(row(&f, id)["files"], Value::Null);
        // 還沒開始就取消：回到原本的對話，空的那段封存
        let zero = moved(change_to(&f, &[(id, "x")], false, Some("main")).unwrap());
        act_on(&f, &[id], "reopen").unwrap();
        let o = st.confirmation(id).unwrap().unwrap();
        assert_eq!(
            (o.state.as_str(), &o.chat, o.from_chat, o.origin, o.answer.as_deref()),
            ("open", &c.id, None, None, Some("x"))
        );
        assert_eq!(st.chat(&zero).unwrap().unwrap().state, State::Closed);
        let one = moved(change_to(&f, &[(id, "x")], false, Some("main")).unwrap());
        // 原本的對話已刪除：由新的讀相關的檔案
        assert_eq!(row(&f, id)["files"], json!(one));
        st.confirm_failed(&[id], "the container did not start").unwrap();
        assert_eq!(row(&f, id)["route"], "new");
        let two = moved(change_to(&f, &[(id, "x")], false, Some("main")).unwrap());
        assert_ne!(one, two);
        assert_eq!(st.chat(&one).unwrap().unwrap().state, State::Closed);
        st.conn_for_tests()
            .execute("UPDATE chats SET session_started = 1 WHERE id = ?1", [&two])
            .unwrap();
        st.confirm_reopen(&[id]).unwrap();
        assert_eq!(row(&f, id)["route"], "send");
    }

    /// 封存的要明確同意取消封存；刪除的帶進新對話；不受信任的不能帶進新對話；不同對話不能一次送
    #[test]
    fn archived_and_deleted_chats() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = setup(OK);
        let st = open(&f);
        let c = new_chat(&f);
        let id = note(&f, &c, "甲");
        assert_eq!(row(&f, id)["route"], "send");
        assert!(
            change_to(&f, &[(id, "x")], false, Some("main")).is_err(),
            "agent only for a new chat"
        );
        let other = note(&f, &new_chat(&f), "乙");
        assert!(
            change_to(&f, &[(id, "x"), (other, "y")], false, None)
                .unwrap_err()
                .contains("different chats")
        );
        st.chat_transition(&c.id, Transition::Close).unwrap();
        assert_eq!(row(&f, id)["route"], "reopen");
        assert!(
            change_to(&f, &[(id, "x")], false, None)
                .unwrap_err()
                .contains("archived")
        );
        assert_eq!(state(&f, id), "open");
        change_to(&f, &[(id, "x")], true, None).unwrap();
        threads::tick(&f.ctx);
        settle(&f, &c.id);
        assert_eq!(state(&f, id), "changed");
        // 送出前被封存：回到未回答
        let late = note(&f, &c, "丙");
        change_to(&f, &[(late, "x")], false, None).unwrap();
        st.chat_transition(&c.id, Transition::Close).unwrap();
        threads::tick(&f.ctx);
        assert_eq!(state(&f, late), "open");
        // 刪除後：只能帶進新對話
        let gone = new_chat(&f);
        let (a, b) = (note(&f, &gone, "丁"), note(&f, &gone, "戊"));
        let bad = st
            .confirm_add(&NewConfirmation {
                chat: &gone.id,
                root: &gone.id,
                schedule: None,
                task: None,
                agent: "main",
                title: "hi",
                question: "外部",
                chose: "c",
                undo: "u",
                why: "w",
                others: &[],
                refs: &[],
                untrusted: true,
            })
            .unwrap();
        let Added::New(bad) = bad else { panic!() };
        st.chat_transition(&gone.id, Transition::Close).unwrap();
        let removed = st.chats_prune(time::now_ms() + 100 * time::DAY_MS, u64::MAX).unwrap();
        assert!(removed.contains(&gone.id));
        assert_eq!(
            (&row(&f, a)["route"], &row(&f, bad)["route"]),
            (&json!("new"), &json!("none"))
        );
        assert!(
            change_to(&f, &[(a, "x")], true, None)
                .unwrap_err()
                .contains("choose an agent")
        );
        assert!(
            change_to(&f, &[(a, "x")], false, Some("nobody"))
                .unwrap_err()
                .contains("does not exist")
        );
        for items in [vec![(bad, "x")], vec![(a, "x"), (bad, "y")]] {
            assert!(
                change_to(&f, &items, false, Some("main"))
                    .unwrap_err()
                    .contains("untrusted")
            );
        }
        let v = change_to(&f, &[(a, "x"), (b, "y")], false, Some("main")).unwrap();
        let new = v["chat"].as_str().unwrap().to_string();
        assert_ne!(new, gone.id);
        threads::tick(&f.ctx);
        settle(&f, &new);
        assert_eq!((state(&f, a), state(&f, b)), ("changed".into(), "changed".into()));
        assert!(events(&f, &new).iter().any(|e| e.kind == "user"));
    }

    /// 一次放不下的留到下一個回合，全部都會送到
    #[test]
    fn oversized_batches_are_split() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = setup(OK);
        let c = new_chat(&f);
        let st = open(&f);
        let long = "問".repeat(490);
        let ids: Vec<i64> = (0..20)
            .map(|n| {
                let q = format!("{n} {long}");
                let new = NewConfirmation {
                    chat: &c.id,
                    root: &c.id,
                    schedule: None,
                    task: None,
                    agent: "main",
                    title: "hi",
                    question: &q,
                    chose: &long,
                    undo: &long,
                    why: &long,
                    others: &[],
                    refs: &[],
                    untrusted: false,
                };
                match st.confirm_add(&new).unwrap() {
                    Added::New(id) => id,
                    other => panic!("{other:?}"),
                }
            })
            .collect();
        let text = "改".repeat(660);
        let items: Vec<(i64, &str)> = ids.iter().map(|i| (*i, text.as_str())).collect();
        change_to(&f, &items, false, None).unwrap();
        threads::tick(&f.ctx);
        settle(&f, &c.id);
        let left = st.confirm_sending(&c.id).unwrap().len();
        assert!(left > 0 && left < 20, "{left}");
        threads::tick(&f.ctx);
        settle(&f, &c.id);
        assert!(ids.iter().all(|i| state(&f, *i) == "changed"));
        let args = sent(&f);
        assert!(ids.iter().all(|i| args.matches(&format!("待追認 #{i}「")).count() == 1));
    }

    /// 稽核寫不進去就不執行
    #[test]
    fn nothing_changes_without_the_audit_log() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let t = Turn::new();
        let id = note(&t.f, &t.chat, "甲");
        let dir = t.f.ctx.home.path(crate::audit::HOST_DIR);
        // 檔名的位置是資料夾：寫不進去 (今天與明天都放，跨日時也一樣)
        let _ = std::fs::remove_dir_all(&dir);
        for day in [0, 1] {
            let name = format!("{}.jsonl", time::date(time::now_ms() + day * time::DAY_MS));
            std::fs::create_dir_all(dir.join(name)).unwrap();
        }
        assert!(t.call(add("q", "c")).unwrap_err().0.contains("audit"));
        assert!(t.call(json!({"action": "withdraw", "id": id, "reason": "x"})).is_err());
        assert!(act_on(&t.f, &[id], "agree").is_err());
        assert!(change_to(&t.f, &[(id, "x")], false, None).is_err());
        assert_eq!(state(&t.f, id), "open");
        assert_eq!(open(&t.f).confirmations().unwrap().len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
        t.end();
    }
}

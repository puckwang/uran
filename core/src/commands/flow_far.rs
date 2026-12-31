//! 流程的步驟交給其他主機的 Agent (`docs/hosts.md`「流程」)。執行與它的狀態留在開始的那台；要做的回合、停止、對話的狀態
//! 與結果都放進信箱 ([`super::host_agents`])：斷線時留著，連上後送達，一封只算一次。
//!
//! 做步驟的一台為每個回合留一列 (`flow_far`)，對話、Environment、同時的數量與結論的規則和這台自己的流程相同 ([`super::flows`])。

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uran_web_proto::agents::Document;
use uran_web_proto::chats::ChatId;
use uran_web_proto::flows::{Label, MAX_DO, MAX_OUTCOMES, MAX_TEXT};

use super::flows::{self, Open};
use super::{Context, chat, hold, host_agents, threads, web_chats};
use crate::agents::host_agent;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::features::Feature;
use crate::home::Home;
use crate::tasks::Store;
use crate::tasks::chats::State;
use crate::tasks::flows::{At, Brief, Far, FarState, FarTurn, RunRow, Todo, check_outcome};
use crate::tasks::host_mail::Mail;
use crate::{hosts, sanitize, time};

/// 信箱中的種類：要做的回合、停止、執行結束，與回報
const TURN: &str = "flow_turn";
const STOP: &str = "flow_stop";
const OVER: &str = "flow_over";
const STATE: &str = "flow_state";

/// 一台主機最多交來幾個還沒有結論的回合 (一次執行同時最多幾個，乘上執行的上限也遠小於它)
const MAX_OPEN: usize = 500;
/// 有結論的保留幾筆：對話依它找回流程
const KEEP: usize = 2000;
/// 對方寫的原因 (字元)
const MAX_WHY: usize = 600;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Turn {
    n: String,
    run: i64,
    /// 執行從哪段對話開始
    lead: Option<String>,
    agent: String,
    todo: Todo,
    /// 接續的對話 (在做步驟的那台)
    last: Option<String>,
    brief: Brief,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    n: String,
    run: i64,
    chat: Option<String>,
    state: Option<String>,
    /// 有結論
    end: Option<End>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
enum End {
    /// 回合正常結束，交出了結果
    Given {
        outcome: Option<String>,
        text: String,
    },
    /// 回合正常結束，沒有交出結果
    Nothing {},
    Failed {
        why: String,
    },
}

fn bad(e: impl std::fmt::Display) -> Error {
    Error::new(format!("malformed: {e}"))
}

/// 收下一封 (在信箱的 transaction 內)
pub(super) fn received(store: &Store, cfg: &Config, peer: &str, m: &Mail) -> Result<()> {
    match m.kind.as_str() {
        TURN => take_turn(store, cfg, peer, &m.body),
        STOP => {
            let n: String = serde_json::from_str(&m.body).map_err(bad)?;
            if store.far_turn(&n)?.is_some_and(|t| t.peer == peer) {
                store.far_update(&n, |t| {
                    t.state.stop = true;
                    Ok(())
                })?;
            }
            Ok(())
        }
        OVER => {
            let run: i64 = serde_json::from_str(&m.body).map_err(bad)?;
            flows::archive(store, store.far_chats(peer, run)?);
            Ok(())
        }
        STATE => take_report(store, cfg, peer, serde_json::from_str(&m.body).map_err(bad)?),
        k => Err(Error::new(format!("unknown kind {k}"))),
    }
}

// ---------------------------------------------------------------- 執行流程的一方

/// 把一個回合交給其他主機。連不上時留在信箱，連上後送達
pub(super) fn send(home: &Home, store: &Store, cfg: &Config, row: &RunRow, at: At) -> Result<()> {
    let Some((_, run)) = store.flow_run(row.id)? else {
        return Ok(());
    };
    let Some((_, seat)) = run.todo().find(|(a, _)| *a == at) else {
        return Ok(());
    };
    let (host, agent) = host_agent(&seat.agent).ok_or_else(|| Error::new("not an agent on another host"))?;
    let peer = hosts::peer_of(cfg, host).ok_or_else(|| Error::new(format!("host {host} does not exist")))?;
    let todo = seat.todo.unwrap_or(Todo::First);
    let turn = Turn {
        n: chat::new_uuid()?,
        run: row.id,
        lead: row.chat.clone(),
        agent: agent.into(),
        todo,
        last: match todo {
            Todo::First => flows::before_chat(&run, at, &seat.agent).map(String::from),
            _ => seat.chat.clone(),
        },
        brief: flows::brief(row, &run, at),
    };
    let step = &run.steps[at.0];
    flows::record(
        home,
        json!({"action": "turn", "via": "daemon", "id": row.id, "flow": row.flow, "step": step.node, "nth": step.nth,
               "agent": agent, "host": host, "loosening": true}),
    )?;
    store.immediate(|| {
        flows::update(store, row.id, |r| {
            r.peers.insert(peer.clone());
            // 讀到之後可能停止或改了流程
            if !r.todo().any(|(a, s)| a == at && s.agent == seat.agent) {
                return Err(Error::new("this step is already over"));
            }
            if let Some(s) = r.seat_mut(at) {
                s.todo = None;
                s.far = Some(Far {
                    n: turn.n.clone(),
                    peer: peer.clone(),
                    state: None,
                });
            }
            Ok(())
        })?;
        host_agents::post(store, &peer, TURN, &host_agents::json(&turn)?).map(drop)
    })
}

pub(super) fn send_stop(store: &Store, f: &Far) -> Result<()> {
    host_agents::post(store, &f.peer, STOP, &host_agents::json(&f.n)?).map(drop)
}

/// 執行結束：請 `peer` 封存這次執行的對話
pub(super) fn send_over(store: &Store, peer: &str, run: i64) -> Result<()> {
    host_agents::post(store, peer, OVER, &host_agents::json(&run)?).map(drop)
}

/// 收下回報。換過回合、停止或不是交給 `peer` 的不算
fn take_report(store: &Store, cfg: &Config, peer: &str, r: Report) -> Result<()> {
    let state = r.state.as_deref().map(|s| State::parse(s).ok_or_else(|| bad("state")));
    let state = state.transpose()?.map(|s| s.as_str().to_string());
    if r.chat.as_deref().is_some_and(|c| ChatId::parse(c).is_err()) {
        return Err(bad("chat"));
    }
    let Some((_, run)) = store.flow_run(r.run)? else {
        return Ok(());
    };
    let Some(at) = run.at_far(peer, &r.n) else {
        return Ok(());
    };
    flows::update(store, r.run, |x| {
        if let Some(s) = x.seat_mut(at) {
            if r.chat.is_some() {
                s.chat.clone_from(&r.chat);
            }
            if let Some(f) = &mut s.far {
                f.state = state;
            }
        }
        Ok(())
    })?;
    let host = hosts::name_of(cfg, peer).unwrap_or(host_agents::UNNAMED);
    let fail = |why: &str| {
        let why: String = why.chars().take(MAX_WHY).collect();
        flows::fail(store, r.run, at, &format!("{host}: {why}"));
    };
    match r.end {
        None => return Ok(()),
        Some(End::Failed { why }) => fail(&why),
        Some(End::Nothing {}) => flows::update(store, r.run, |x| {
            x.turn_ended(at, time::now_ms());
            Ok(())
        })?,
        Some(End::Given { outcome, text }) => {
            // 那台已經檢查過；這台不信任它，再看一次
            let text = chat::mask().stored(text.trim());
            let ok = if text.is_empty() || text.len() > MAX_TEXT {
                Err(Error::new("its result is empty or too long"))
            } else {
                flows::update(store, r.run, |x| {
                    x.give_at(at, outcome.as_deref(), &text)?;
                    x.turn_ended(at, time::now_ms());
                    Ok(())
                })
            };
            if let Err(e) = ok {
                fail(&e.0);
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- 做步驟的一方

fn report(store: &Store, t: &FarTurn, state: Option<String>, end: Option<End>) -> Result<()> {
    let r = Report {
        n: t.n.clone(),
        run: t.run,
        chat: t.chat.clone(),
        state,
        end,
    };
    host_agents::post(store, &t.peer, STATE, &host_agents::json(&r)?).map(drop)
}

/// 有結論：回報並結束這一列
fn end(store: &Store, n: &str, end: End) -> Result<()> {
    store
        .far_update(n, |t| {
            t.open = false;
            let state = t.chat.as_deref().and_then(|c| store.chat(c).ok().flatten());
            report(store, t, state.map(|c| c.state.as_str().into()), Some(end))
        })
        .map(drop)
}

fn end_failed(store: &Store, n: &str, why: &str) {
    let why = sanitize::terminal_safe(why);
    end(store, n, End::Failed { why }).unwrap_or_else(|e| flows::log(&e));
}

/// 收下要做的回合；不能做的立刻回報原因，不讓那台一直等
fn take_turn(store: &Store, cfg: &Config, peer: &str, body: &str) -> Result<()> {
    let v: Value = serde_json::from_str(body).map_err(bad)?;
    let (n, run) = (v["n"].as_str().unwrap_or_default().to_string(), v["run"].as_i64());
    let run = run.filter(|_| ChatId::parse(&n).is_ok()).ok_or_else(|| bad("n, run"))?;
    if store.far_turn(&n)?.is_some() {
        return Err(Error::new("this turn was already received"));
    }
    let mut row = FarTurn {
        n,
        peer: peer.into(),
        run,
        agent: String::new(),
        chat: None,
        open: true,
        state: FarState::default(),
    };
    match check_turn(store, cfg, peer, v) {
        Ok(t) => {
            row.agent = t.agent;
            row.state = FarState {
                brief: t.brief,
                lead: t.lead,
                todo: Some(t.todo),
                last: t.last,
                ..FarState::default()
            };
            store.far_add(&row, KEEP)
        }
        Err(e) => report(store, &row, None, Some(End::Failed { why: e.0 })),
    }
}

fn check_turn(store: &Store, cfg: &Config, peer: &str, v: Value) -> Result<Turn> {
    let t: Turn = serde_json::from_value(v).map_err(bad)?;
    may(cfg, peer, &t.agent)?;
    Feature::Flows.require(cfg)?;
    let b = &t.brief;
    let text = |s: &str, name: &str| -> Result<()> {
        serde_json::from_value::<Document<MAX_TEXT>>(json!(s)).map_err(|_| bad(name))?;
        Ok(())
    };
    let line = |s: &str| Label::parse(s).is_ok();
    text(&b.text, "text")?;
    text(&b.task, "task")?;
    if b.text.len() > MAX_DO
        || !line(&b.flow)
        || !line(&b.step)
        || b.outcomes.len() > MAX_OUTCOMES
        || t.lead.as_deref().is_some_and(|c| ChatId::parse(c).is_err())
        || flows::prompt(b, t.todo, Some(name(cfg, peer))).len() > threads::MAX_PROMPT
    {
        return Err(bad("step"));
    }
    // 只能接續同一次執行在這台的對話
    if let Some(c) = &t.last
        && !store.far_chats(peer, t.run)?.contains(c)
    {
        return Err(Error::new("the chat to continue is not from this run"));
    }
    if store.far_open()?.iter().filter(|x| x.peer == peer).count() >= MAX_OPEN {
        return Err(Error::new("too many steps are waiting there"));
    }
    Ok(t)
}

fn name<'a>(cfg: &'a Config, peer: &'a str) -> &'a str {
    hosts::name_of(cfg, peer).unwrap_or(host_agents::UNNAMED)
}

/// `peer` 的流程可以用這台的 Agent (同指揮：連過去的主機要逐台允許)
fn may(cfg: &Config, peer: &str, agent: &str) -> Result<()> {
    if host_agents::may_use(cfg, peer, agent) {
        return Ok(());
    }
    Err(Error::new(format!(
        "that computer has no agent {}, or does not let your flows use it; its user can allow it there: uran host direct {} --agent <agent>",
        sanitize::terminal_safe(agent),
        name(cfg, peer)
    )))
}

/// 結算其他主機交來的回合，回傳有回合要開始的 Environment
pub(super) fn due_environments(home: &Home, store: &Store, cfg: &Config) -> BTreeSet<String> {
    let mut envs = BTreeSet::new();
    for t in store.far_open().unwrap_or_default() {
        match settle(home, store, cfg, &t) {
            Ok(Some(env)) => {
                envs.insert(env);
            }
            Ok(None) => {}
            Err(e) => flows::log(&e),
        }
    }
    envs
}

fn settle(home: &Home, store: &Store, cfg: &Config, t: &FarTurn) -> Result<Option<String>> {
    let allowed = may(cfg, &t.peer, &t.agent);
    if t.state.stop || allowed.is_err() {
        // 還沒開始的不必停；`last` 是上一次的對話，不屬於這個回合
        if let Some(c) = t.chat.as_ref().filter(|_| t.state.todo.is_none()) {
            flows::record(
                home,
                json!({"action": "stop", "via": "host", "host": name(cfg, &t.peer), "id": t.run, "agent": t.agent, "chat": c}),
            )?;
            flows::halt_chats(store, std::slice::from_ref(c))?;
        }
        return match allowed {
            Err(e) if !t.state.stop => end(store, &t.n, End::Failed { why: e.0 }),
            _ => store
                .far_update(&t.n, |t| {
                    t.open = false;
                    Ok(())
                })
                .map(drop),
        }
        .map(|()| None);
    }
    if t.state.todo.is_some() {
        return Ok(cfg.agents.get(&t.agent).map(|a| a.environment.clone()));
    }
    let Some(chat) = t.chat.as_deref() else {
        return Ok(None);
    };
    match flows::verdict(store, chat)? {
        None => {
            let state = store.chat(chat)?.map(|c| c.state.as_str().to_string());
            if state != t.state.said {
                store.far_update(&t.n, |t| {
                    t.state.said.clone_from(&state);
                    report(store, t, state.clone(), None)
                })?;
            }
        }
        Some(Err(why)) => end(store, &t.n, End::Failed { why })?,
        Some(Ok(())) => {
            // 結束前可能又交了一次：在 transaction 內讀
            store.far_update(&t.n, |t| {
                t.open = false;
                let given = End::Given {
                    outcome: t.state.outcome.clone(),
                    text: t.state.text.clone(),
                };
                let end = if t.state.given { given } else { End::Nothing {} };
                report(store, t, Some(State::Idle.as_str().into()), Some(end))
            })?;
        }
    }
    Ok(None)
}

/// 開始一個 Environment 的回合；同時進行的滿了時為 `false`
pub(super) fn start_due(ctx: &Context, cfg: &Config, store: &Store, env: &str) -> bool {
    if !Feature::Flows.on(cfg) {
        return true;
    }
    for t in store.far_open().unwrap_or_default() {
        let key = format!("flow_far:{}", t.n);
        if t.state.todo.is_none()
            || t.state.stop
            || cfg.agents.get(&t.agent).is_none_or(|a| a.environment != env)
            || hold::waiting(&key)
        {
            continue;
        }
        let Some(_slot) = flows::slot(store) else {
            return false;
        };
        match start(ctx, cfg, store, &t.n) {
            Err(why) if hold::keep(store, &key, &t.agent, &why) => {}
            Err(why) => {
                hold::done(&key);
                end_failed(store, &t.n, &why);
            }
            Ok(()) => hold::done(&key),
        }
    }
    true
}

fn start(ctx: &Context, cfg: &Config, store: &Store, n: &str) -> std::result::Result<(), String> {
    let text = |e: Error| e.0;
    let read = || -> std::result::Result<Option<FarTurn>, String> {
        Ok(store.far_turn(n).map_err(text)?.filter(|t| t.open && !t.state.stop))
    };
    let Some(before) = read()? else {
        return Ok(());
    };
    web_chats::check_agent(ctx, cfg, &before.agent)?;
    // 等容器啟動的期間可能停止了，或這台收回了允許
    let Some(t) = read()? else {
        return Ok(());
    };
    let cfg = &Config::load_readonly(&ctx.home).map_err(text)?;
    may(cfg, &t.peer, &t.agent).map_err(text)?;
    let Some(todo) = t.state.todo else { return Ok(()) };
    let last = t.chat.as_ref().or(t.state.last.as_ref());
    let last = last.and_then(|c| store.chat(c).ok().flatten());
    if last.as_ref().is_some_and(|c| flows::busy(store, c)) {
        return Ok(());
    }
    let last = last.filter(|c| flows::usable(cfg, store, &t.agent, c));
    let (b, host) = (&t.state.brief, name(cfg, &t.peer));
    let claim = |id: &str| {
        flows::record(
            &ctx.home,
            json!({"action": "turn", "via": "host", "host": host, "id": t.run, "step": b.step, "nth": b.nth,
                   "agent": t.agent, "chat": id, "sha256": flows::sha(&host_agents::json(b)?), "loosening": true}),
        )?;
        let claimed = store.far_update(n, |t| {
            t.chat = Some(id.to_string());
            Ok(())
        })?;
        claimed.ok_or_else(|| Error::new("this step is already over"))
    };
    let id = flows::open_turn(
        ctx,
        cfg,
        store,
        Open {
            agent: &t.agent,
            last,
            title: format!("{host}: {} · {}", b.flow, b.step),
            step: &b.step,
            said: format!("{}\n\n{}", b.text, b.task),
            todo,
            brief: b.clone(),
            far: Some(host),
        },
        &claim,
    )?;
    let stopped = store
        .far_update(n, |t| {
            t.state.todo = None;
            Ok(t.state.stop)
        })
        .map_err(text)?;
    // 開始的同時收到停止 (或已經因此結束)
    if stopped != Some(false) {
        chat::stop(&id, Some(flows::STOPPED));
    }
    Ok(())
}

/// `flow_result`：交出結果；回合結束後才送回，之前可以再交
pub(super) fn give(store: &Store, n: &str, outcome: Option<&str>, text: &str) -> Result<()> {
    let over = || Error::new("this step is already over, so its result cannot change");
    store
        .far_update(n, |t| {
            if t.state.stop {
                return Err(over());
            }
            check_outcome(&t.state.brief.outcomes, outcome)?;
            t.state.given = true;
            t.state.outcome = outcome.map(String::from);
            t.state.text = text.into();
            Ok(())
        })?
        .ok_or_else(over)
}

/// daemon 重啟時中斷的回合：重做一次，再中斷就失敗 (同這台的流程)
pub(super) fn interrupted(store: &Store, chat: &str) -> Result<()> {
    let Some(t) = store.far_of_chat(chat)?.filter(|t| t.open && !t.state.stop) else {
        return Ok(());
    };
    if t.state.retried {
        let why = "the core daemon restarted twice during this step".into();
        return end(store, &t.n, End::Failed { why });
    }
    store
        .far_update(&t.n, |t| {
            t.state = FarState {
                brief: t.state.brief.clone(),
                lead: t.state.lead.clone(),
                last: t.state.last.clone(),
                todo: Some(Todo::Again),
                retried: true,
                ..FarState::default()
            };
            Ok(())
        })
        .map(drop)
}

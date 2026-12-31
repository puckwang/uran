//! 大廳 @ 其他主機的 Agent (`docs/web/lobby.md`「其他主機」)。話題與接力次數只在大廳所在的一台：它把 @ 與先前的訊息
//! 放進信箱，做的一台開自己的對話，回報狀態與最後的回覆。Agent 的 `mention_agent` 也送回大廳那一台決定。

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uran_web_proto::admin::agent_name_ok;
use uran_web_proto::chats::{ChatId, ChatText};
use uran_web_proto::lobby::LobbySeat;

use super::super::host_agents::{self, UNNAMED};
use super::super::web::Masker;
use super::*;
use crate::agents::{COORDINATE_ALL, far_name, host_agent};
use crate::hosts;
use crate::sanitize;
use crate::tasks::host_mail::Mail;
use crate::tasks::lobby::{Asked, Speaker};

/// 信箱中的種類：@、回合結束、狀態
const ASK: &str = "lobby_ask";
const END: &str = "lobby_end";
const LOOK: &str = "lobby_look";
/// 一段對話最近回報的狀態的上限 (bytes)
const MAX_LOOK: usize = 256 * 1024;

/// 先前的一則；不提供內容的 `text` 為空
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Earlier {
    id: i64,
    from: String,
    text: Option<String>,
}

/// 名稱都是大廳那一台的說法 (`you`：它怎麼稱呼收信的一台)，由 [`there`] 換成這台的
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    chat: String,
    message: i64,
    title: String,
    agent: String,
    you: String,
    /// @ 它的 Agent；使用者的為空
    from: String,
    text: String,
    /// 可以再 @ 別人
    relay: bool,
    earlier: Vec<Earlier>,
}

/// `lobby_asks.body`
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    you: String,
    relay: bool,
    earlier: Vec<Earlier>,
    /// 還沒做完的 @
    open: Vec<Open>,
}

/// `chat_inbox.id` 會重複使用，所以也記內容
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    message: i64,
    inbox: i64,
    sha: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct End {
    chat: String,
    done: Vec<i64>,
    reply: Option<String>,
    error: Option<String>,
    untrusted: bool,
    /// 不能再接著說
    gone: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Look {
    chat: String,
    seat: LobbySeat,
}

fn bad(e: impl std::fmt::Display) -> Error {
    Error::new(format!("malformed: {e}"))
}

/// 一台對名稱的說法換成另一台的：`you` (收的一台) 的不寫主機，沒寫主機的是 `me` 的。兩個方向相同
fn there(label: &str, me: &str, you: &str) -> String {
    match host_agent(label) {
        Some((h, a)) if h == you => a.into(),
        Some(_) => label.into(),
        None => far_name(me, label),
    }
}

/// `peer` 寫信給這台的大廳：一定是加入的主機，回傳它的名稱
fn joined<'a>(cfg: &Config, peer: &'a str) -> Result<&'a str> {
    peer.strip_prefix("host:")
        .filter(|h| cfg.hosts.contains_key(*h))
        .ok_or_else(|| Error::new("only hosts joined here take part in the lobby"))
}

/// 話題中的這段對話是 `peer` 的
fn seat_of(store: &Store, cfg: &Config, peer: &str, chat: &str) -> Result<(i64, Seat)> {
    let host = joined(cfg, peer)?;
    let none = || Error::new("no such lobby chat");
    let topic = store.lobby_of_chat(chat)?.ok_or_else(none)?;
    let mut seats = store.lobby_seats(topic)?.into_iter();
    let s = seats.find(|s| s.chat == chat && host_agent(&s.agent).is_some_and(|(h, _)| h == host));
    Ok((topic, s.ok_or_else(none)?))
}

/// 收下一封 (在信箱的 transaction 內)
pub(in crate::commands) fn received(store: &Store, home: &Home, cfg: &Config, peer: &str, m: &Mail) -> Result<()> {
    match m.kind.as_str() {
        ASK => take_ask(store, home, cfg, peer, serde_json::from_str(&m.body).map_err(bad)?),
        END => {
            let e: End = serde_json::from_str(&m.body).map_err(bad)?;
            seat_of(store, cfg, peer, &e.chat)?;
            let mask = chat::mask();
            let reply = e.reply.map(|r| cut(&mask.text(&r, usize::MAX)));
            let error = e.error.map(|r| mask.text(&r, 500));
            store.lobby_far_ended(
                &e.chat,
                &e.done,
                reply.as_deref().filter(|_| error.is_none()),
                error.as_deref(),
                e.untrusted,
                e.gone,
            )
        }
        LOOK => {
            let l: Look = serde_json::from_str(&m.body).map_err(bad)?;
            seat_of(store, cfg, peer, &l.chat)?;
            if m.body.len() > MAX_LOOK {
                return Err(bad("state"));
            }
            store.lobby_far_seat(&l.chat, &host_agents::json(&l.seat)?)
        }
        k => Err(Error::new(format!("unknown kind {k}"))),
    }
}

// ---------------------------------------------------------------- 大廳這一台

/// 可以被 @ 的其他主機的 Agent：主機加入了這台。有沒有這個 Agent 由那台回報
pub(super) fn known(cfg: &Config, label: &str) -> bool {
    host_agent(label).is_some_and(|(h, _)| cfg.hosts.contains_key(h))
}

/// Agent 可以 @ 其他主機的 Agent：依指揮的允許。同一台的不限
fn may(cfg: &Config, from: &str, to: &str) -> bool {
    let list = |l: Option<&Vec<String>>, n: &str| l.is_some_and(|l| l.iter().any(|a| a == n));
    match (host_agent(from), host_agent(to)) {
        (None, None) => true,
        (Some((a, _)), Some((b, _))) if a == b => true,
        (None, Some(_)) => list(cfg.agents.get(from).map(|a| &a.coordinates), to),
        (Some((h, _)), None) => {
            let l = cfg.hosts.get(h).map(|h| &h.directs);
            list(l, to) || list(l, COORDINATE_ALL)
        }
        (Some((h, _)), Some(_)) => list(cfg.hosts.get(h).map(|h| &h.directs), to),
    }
}

pub(super) fn may_all(cfg: &Config, from: &str, to: &[Target]) -> Result<()> {
    match to.iter().find(|t| !may(cfg, from, &t.agent)) {
        None => Ok(()),
        Some(t) => Err(Error::new(format!(
            "{from} may not mention {}, which is on another computer; the user can allow it: {}",
            t.agent,
            match host_agent(from) {
                Some((h, _)) => format!("uran host direct {h} --agent {}", t.agent),
                None => format!("add {} to agents.{from}.coordinates", t.agent),
            }
        ))),
    }
}

/// 還沒送出的 @ 放進信箱；放不下的留著，下次再試
pub(in crate::commands) fn post_due(store: &Store, cfg: &Config) -> Result<()> {
    if !enabled(cfg) {
        return Ok(());
    }
    for (message, chat, agent) in store.lobby_far_due()? {
        let Some((host, name)) = host_agent(&agent).filter(|(h, _)| cfg.hosts.contains_key(*h)) else {
            let why = "that host is no longer joined";
            store.immediate(|| {
                store.lobby_far_sent(message, &agent)?;
                store.lobby_far_ended(&chat, &[message], None, Some(why), false, true)
            })?;
            continue;
        };
        let Some(m) = store.lobby_message(message)? else {
            continue;
        };
        let mut ask = Ask {
            chat: chat.clone(),
            message,
            title: store.lobby_title(m.topic)?.unwrap_or_default(),
            agent: name.into(),
            you: host.into(),
            from: m.agent.clone(),
            text: m.text.clone(),
            relay: cfg.lobby.relay() > 0,
            earlier: earlier(store, m.topic, message)?,
        };
        let peer = format!("host:{host}");
        if store.mail_full(&peer)? {
            continue;
        }
        store.immediate(|| {
            store.lobby_far_sent(message, &agent)?;
            let sent = host_agents::post(store, &peer, ASK, &host_agents::json(&ask)?);
            if sent.is_ok() {
                return Ok(());
            }
            // 跳脫後放不下：先前的不帶
            ask.earlier.clear();
            host_agents::post(store, &peer, ASK, &host_agents::json(&ask)?).map(drop)
        })?;
    }
    Ok(())
}

/// `before` 之前的訊息，由新到舊
fn earlier(store: &Store, topic: i64, before: i64) -> Result<Vec<Earlier>> {
    let (mut out, mut used) = (Vec::new(), 0);
    let mask = chat::mask();
    for m in store.lobby_messages(topic, before, MAX_SHOWN)? {
        let text = (!withheld(store, &m)?).then(|| mask.text(&m.text, usize::MAX));
        used += text.as_ref().map_or(0, String::len);
        if used > SHOWN_BYTES {
            break;
        }
        out.push(Earlier {
            id: m.id,
            from: m.agent,
            text,
        });
    }
    Ok(out)
}

/// 話題中開在其他主機的對話的狀態
pub(super) fn seat(home: &Home, cfg: &Config, mask: &Masker, s: &Seat, f: &FarSeat) -> LobbySeat {
    let host = host_agent(&s.agent).map_or("", |(h, _)| h);
    let here = cfg.hosts.contains_key(host);
    let look = serde_json::from_str::<LobbySeat>(&f.seat).ok();
    let known = look.is_some();
    let mut out = look.unwrap_or_else(|| blank(s));
    out.agent.clone_from(&s.agent);
    out.chat.clone_from(&s.chat);
    out.error = s.error.as_deref().map(|e| mask.field(e));
    out.current = out.current.map(|t| mask.field(&t));
    for p in &mut out.permits {
        p.input = mask.text(&p.input, usize::MAX);
    }
    let active = matches!(out.state.as_str(), "running" | "waiting");
    if !here || f.gone {
        out.state = "gone".into();
    } else if f.open > 0 && !active {
        out.state = "queued".into();
    } else if !known {
        out.state = "idle".into();
    }
    out.offline = here && !host_agents::connected(home, &format!("host:{host}"));
    out
}

/// 其他主機的 Agent 在大廳的回合中 @ 別人
pub(in crate::commands) fn mentioned_from(
    store: &Store,
    home: &Home,
    cfg: &Config,
    peer: &str,
    chat: &str,
    args: Value,
) -> Result<Value> {
    let (_, s) = seat_of(store, cfg, peer, chat)?;
    require(cfg)?;
    if store.lobby_far(chat)?.is_none_or(|f| f.untrusted || f.gone) {
        return Err(Error::new("this chat cannot mention other agents"));
    }
    let who = Speaker {
        chat: chat.into(),
        agent: s.agent,
    };
    mention(store, home, cfg, &who, serde_json::from_value(args).map_err(bad)?)
}

// ---------------------------------------------------------------- 做的一台

fn kept(a: &Asked) -> Kept {
    serde_json::from_str(&a.body).unwrap_or_default()
}

/// 大廳那一台在這裡的名稱
fn hub<'a>(cfg: &'a Config, peer: &'a str) -> &'a str {
    hosts::name_of(cfg, peer).unwrap_or(UNNAMED)
}

/// 收下 @。不能做的立刻回報原因，不讓那台一直等
fn take_ask(store: &Store, home: &Home, cfg: &Config, peer: &str, a: Ask) -> Result<()> {
    if ChatId::parse(&a.chat).is_err() || !peer.starts_with("key:") {
        return Err(bad("chat"));
    }
    let (id, message) = (a.chat.clone(), a.message);
    if let Err((why, gone)) = accept(store, home, cfg, peer, a) {
        let end = End {
            chat: id,
            done: vec![message],
            error: Some(why.0),
            gone,
            ..End::default()
        };
        return host_agents::post(store, peer, END, &host_agents::json(&end)?).map(drop);
    }
    Ok(())
}

/// 錯誤附上「這段對話不能再接著說」
fn accept(store: &Store, home: &Home, cfg: &Config, peer: &str, a: Ask) -> std::result::Result<(), (Error, bool)> {
    let no = |e: Error| (e, false);
    let gone = |e: Error| (e, true);
    if !host_agents::may_use(cfg, peer, &a.agent) {
        return Err(gone(Error::new(format!(
            "there is no agent {}",
            sanitize::terminal_safe(&a.agent)
        ))));
    }
    require(cfg).map_err(no)?;
    let label = |s: &str| s.is_empty() || agent_name_ok(s) || host_agent(s).is_some();
    let size: usize = a.earlier.iter().filter_map(|e| e.text.as_ref()).map(String::len).sum();
    if !agent_name_ok(&a.you)
        || serde_json::from_value::<ChatText>(json!(a.text)).is_err()
        || !label(&a.from)
        || !a.earlier.iter().all(|e| label(&e.from))
        || a.earlier.len() > MAX_SHOWN
        || size > SHOWN_BYTES
    {
        return Err(no(bad("ask")));
    }
    let me = hub(cfg, peer);
    let env = cfg
        .agents
        .get(&a.agent)
        .map(|x| x.environment.clone())
        .unwrap_or_default();
    let old = store.lobby_ask(&a.chat).map_err(no)?;
    match store.chat(&a.chat).map_err(no)? {
        Some(c) => {
            if old.as_ref().is_none_or(|o| o.peer != peer) || c.agent != a.agent {
                return Err(gone(Error::new("that chat belongs to something else")));
            }
            if c.environment != env || c.bytes.max(0) as u64 >= crate::tasks::chats::MAX_CHAT_BYTES {
                return Err(gone(Error::new(
                    "this chat cannot continue; mention the agent again to start a new one",
                )));
            }
            if !a.from.is_empty() && tainted(store, &c) {
                return Err(no(Error::new(
                    "it handled an untrusted task, so other agents cannot mention it",
                )));
            }
            if c.state == State::Closed {
                store.chat_reopen(&cfg.agents, &c.id).map_err(gone)?;
            }
        }
        None if old.is_some() => return Err(gone(Error::new("the chat was deleted there"))),
        None => {}
    }
    let from = Some(a.from.as_str())
        .filter(|f| !f.is_empty())
        .map(|f| there(f, me, &a.you));
    let text = chat::mask().stored(&a.text);
    record(
        home,
        json!({"action": "ask", "via": "host", "host": me, "agent": a.agent, "chat": a.chat, "from": from,
               "sha256": sha(&text), "bytes": text.len(), "loosening": true}),
    )
    .map_err(no)?;
    let write = || -> Result<()> {
        if store.chat(&a.chat)?.is_none() {
            let title = crate::tasks::chats::title_of(&chat::masked_title(&a.title));
            store.chat_create(&a.chat, &a.agent, &env, ORIGIN, None, &title)?;
        }
        let inbox = store.inbox_add(&a.chat, text.as_str(), from.as_deref())?;
        let mut k = old.as_ref().map(kept).unwrap_or_default();
        k.open.push(Open {
            message: a.message,
            inbox,
            sha: sha(&text),
        });
        let k = Kept {
            earlier: a.earlier,
            you: a.you,
            relay: a.relay,
            open: k.open,
        };
        store.lobby_ask_set(&Asked {
            chat: a.chat.clone(),
            peer: peer.into(),
            body: host_agents::json(&k)?,
            seat: old.map(|o| o.seat).unwrap_or_default(),
        })
    };
    store.immediate(write).map_err(no)
}

/// 這台替其他主機的大廳開的對話：(先前有幾則, 可以再 @ 別人)
pub(super) fn asked(store: &Store, chat: &str) -> Option<(usize, bool)> {
    let a = store.lobby_ask(chat).ok()??;
    let k = kept(&a);
    Some((k.earlier.len(), k.relay))
}

/// 給畫面：這段對話來自哪一台的大廳
pub(in crate::commands) fn host_of(store: &Store, cfg: &Config, chat: &str) -> Option<String> {
    let a = store.lobby_ask(chat).ok()??;
    Some(hub(cfg, &a.peer).to_string())
}

/// 回合結束：做完的 @ 與最後的回覆 (失敗時為原因)。`false`：不是替其他主機開的
pub(super) fn ended(store: &Store, c: &Chat, reply: Option<&str>, error: Option<&str>) -> Result<bool> {
    let Some(a) = store.lobby_ask(&c.id)? else {
        return Ok(false);
    };
    store.immediate(|| {
        let mut k = kept(&a);
        let resumes = error.is_some() && store.quota_wait(&c.id)?.is_some_and(|w| !w.resumed);
        let waiting = store.inbox(&c.id)?;
        let left = |o: &Open| waiting.iter().any(|w| w.id == o.inbox && sha(&w.text) == o.sha);
        let (open, done): (Vec<_>, Vec<_>) = k.open.into_iter().partition(|o| resumes || left(o));
        k.open = open;
        let end = End {
            chat: c.id.clone(),
            done: done.iter().map(|o| o.message).collect(),
            reply: reply.map(str::to_string),
            error: error.map(str::to_string),
            untrusted: tainted(store, c),
            gone: false,
        };
        host_agents::post(store, &a.peer, END, &host_agents::json(&end)?)?;
        store.lobby_ask_set(&Asked {
            body: host_agents::json(&k)?,
            ..a
        })
    })?;
    Ok(true)
}

/// 狀態有變的回報給大廳那一台；還沒送出的舊狀態不送
pub(in crate::commands) fn report(store: &Store, home: &Home, cfg: &Config) -> Result<()> {
    for a in store.lobby_asks()? {
        let s = Seat {
            chat: a.chat.clone(),
            agent: store.chat(&a.chat)?.map(|c| c.agent).unwrap_or_default(),
            error: None,
        };
        let now = super::seat(home, cfg, store, chat::mask(), &s)?;
        let seat = host_agents::json(&now)?;
        if seat == a.seat {
            continue;
        }
        store.immediate(|| {
            for (id, _, body) in store.mail_unsent(LOOK)? {
                if serde_json::from_str::<Look>(&body).is_ok_and(|l| l.chat == a.chat) {
                    store.mail_drop(id)?;
                }
            }
            let look = Look {
                chat: a.chat.clone(),
                seat: now,
            };
            host_agents::post(store, &a.peer, LOOK, &host_agents::json(&look)?)?;
            store.lobby_ask_set(&Asked { seat, ..a.clone() })
        })?;
    }
    Ok(())
}

/// `read_topic`：@ 時一起送來的
pub(super) fn read(cfg: &Config, a: &Asked, before: i64) -> Vec<(i64, String, Option<String>)> {
    let (k, me) = (kept(a), hub(cfg, &a.peer));
    let name = |f: &str| {
        if f.is_empty() {
            String::new()
        } else {
            there(f, me, &k.you)
        }
    };
    k.earlier
        .iter()
        .filter(|e| e.id < before)
        .map(|e| (e.id, name(&e.from), e.text.clone()))
        .collect()
}

/// `mention_agent`：請大廳那一台決定與送出；沒連上時留著
pub(super) fn mention_there(
    store: &Store,
    home: &Home,
    cfg: &Config,
    c: &Chat,
    a: &Asked,
    args: MentionArgs,
) -> Result<Value> {
    let (k, me) = (kept(a), hub(cfg, &a.peer));
    if !k.relay {
        return Err(no_relay());
    }
    // 送出去是那台的說法，回來的換成這台的
    let agents: Vec<String> = args.agents.iter().map(|n| there(n, &k.you, me)).collect();
    record(
        home,
        json!({"action": "mention", "via": "agent", "agent": c.agent, "chat": c.id, "host": me, "you": k.you, "to": agents,
               "sha256": sha(&args.text), "bytes": args.text.len()}),
    )?;
    let mut out = host_agents::lobby_call(
        store,
        home,
        &a.peer,
        me,
        &c.id,
        &c.agent,
        json!({"agents": agents, "text": args.text}),
    )?;
    if out["state"] == "waiting" {
        return Ok(json!({"state": "waiting",
            "note": format!("{me} is not connected now. uran sends this once it is back: do not send it again.")}));
    }
    for f in ["delivered", "held"] {
        for n in out[f].as_array_mut().into_iter().flatten() {
            *n = json!(there(n.as_str().unwrap_or_default(), me, &k.you));
        }
    }
    Ok(out)
}

fn blank(s: &Seat) -> LobbySeat {
    LobbySeat {
        agent: s.agent.clone(),
        chat: s.chat.clone(),
        state: "gone".into(),
        done: 0,
        total: 0,
        current: None,
        permits: Vec::new(),
        approval: false,
        error: None,
        resume_ms: None,
        offline: false,
    }
}

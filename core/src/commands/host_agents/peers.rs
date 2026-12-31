//! 同一段主對話開在不同主機的 Thread 互傳訊息 (`docs/web/threads.md`「互傳訊息」)。都經主對話所在的那一台：只有它知道
//! 開了哪些 Thread，也由它標上來源與計數。送出的一台只能說是自己的哪一段 Thread，不能冒充別台。

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::*;
use crate::tasks::chats::Chat;
use crate::tasks::host_mail::FarPeer;

/// 問主對話那一台：還有哪些 Thread、轉給其中一段
const LIST: &str = "list_peers";
const SEND: &str = "send_peer";
/// 主對話那一台問其他台：這棵樹的 Thread、放進其中一段
const TREE: &str = "tree_peers";
const PUT: &str = "put_peer";
pub(super) const TOOLS: [&str; 4] = [LIST, SEND, TREE, PUT];
/// 兩段跨主機的 Thread 連續互傳到第幾則時通知一次 (不暫停)；使用者或主對話開口後重新計算
pub(super) const MAX_TALK: usize = 20;

/// 給其他主機的 Thread 的一則。主機的名稱都是主對話那一台的說法，空的為它自己
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    host: String,
    thread_id: String,
    text: String,
    from: FarPeer,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    host: String,
    thread_id: String,
    agent: String,
    title: String,
    state: String,
}

pub(super) fn keeps(tool: &str) -> bool {
    [SEND, PUT].contains(&tool)
}

pub(super) fn limit(tool: &str) -> Option<Duration> {
    match tool {
        // 主對話那一台還要問其他台
        LIST => Some(WAIT_LIST + Duration::from_secs(4)),
        TREE => Some(WAIT_LIST),
        PUT => Some(WAIT - RELAY_EARLIER),
        _ => None,
    }
}

fn call(tool: &str, args: Value, root: &str, agent: &str, at: &Route) -> Result<Call> {
    Ok(Call {
        n: chat::new_uuid()?,
        tool: tool.into(),
        args,
        chat: root.into(),
        title: String::new(),
        agent: agent.into(),
        model: String::new(),
        directs: Directs::default(),
        to: some(&at.via),
        from: None,
        thread: None,
    })
}

fn bad(e: serde_json::Error) -> Error {
    Error::new(format!("malformed call: {e}"))
}

/// 主對話在別台時，那一台在這裡的名稱
fn hub_name(cfg: &Config, at: &Route) -> String {
    match at.via.as_str() {
        "" => hosts::name_of(cfg, &at.peer).unwrap_or(UNNAMED).to_string(),
        via => via.to_string(),
    }
}

/// `root` 在別台時，到那一台的路
fn hub_of(store: &Store, root: &Chat) -> Result<Option<Route>> {
    Ok(store.host_chat(&root.id)?.map(|h| Route {
        peer: h.peer,
        via: h.via,
    }))
}

fn root_of(store: &Store, cfg: &Config, c: &Chat) -> Result<Chat> {
    let root = threads::peer_tree(store, cfg, c)?;
    store
        .chat(&root)?
        .ok_or_else(|| Error::new("the coordinator chat no longer exists"))
}

// ---------------------------------------------------------------- 送出的一方

/// `send_peer` 的對象在其他主機
pub(in crate::commands) fn send(
    store: &Store,
    home: &Home,
    cfg: &Config,
    from: &Origin,
    args: &Value,
) -> Option<Result<Value>> {
    let (host, id) = split_far(args["thread_id"].as_str()?)?;
    Some(send_far(store, home, cfg, from, host, id, &args["text"]))
}

fn send_far(
    store: &Store,
    home: &Home,
    cfg: &Config,
    from: &Origin,
    host: &str,
    id: &str,
    text: &Value,
) -> Result<Value> {
    let c = threads::caller(store, cfg, from)?;
    let root = root_of(store, cfg, &c.chat)?;
    let id = ChatId::parse(id).map_err(|_| Error::new("thread_id must be <host>:<lowercase UUID>"))?;
    let text = threads::clean_summary(text.as_str().unwrap_or_default())
        .map_err(|_| Error::new("text must be 1 to 4000 characters, not only spaces"))?;
    threads::audit_first(
        home,
        &c.agent,
        json!({"action": "peer", "chat": c.chat.id, "host": host, "thread": id.as_str(), "sha256": threads::sha(&text),
               "bytes": text.len(), "loosening": true}),
    )?;
    let hub = hub_of(store, &root)?;
    let name = hub.as_ref().map(|h| hub_name(cfg, h));
    let m = Message {
        host: if name.as_deref() == Some(host) {
            String::new()
        } else {
            host.into()
        },
        thread_id: id.as_str().into(),
        text: chat::masked_title(&text),
        from: FarPeer {
            host: String::new(),
            id: c.chat.id.clone(),
            agent: c.agent.clone(),
            title: c.chat.title.clone(),
        },
    };
    let mut out = match &hub {
        Some(at) => {
            let call = call(SEND, json!(m), &root.id, &c.agent, at)?;
            let limit = call.limit();
            deliver(store, home, &at.peer, &hub_name(cfg, at), call, limit).map_err(|f| f.why)?
        }
        None => pass_on(store, home, cfg, &root, m, false)?,
    };
    out["thread_id"] = args_id(host, id.as_str());
    if out["note"].is_null() {
        out["note"] = json!(
            "A working thread reads it when its current step is done; an idle one is woken. An answer arrives the same way: do not wait for it in this turn unless you need it."
        );
    }
    Ok(out)
}

fn args_id(host: &str, id: &str) -> Value {
    json!(far_name(host, id))
}

/// `list_peers`：加上其他主機的
pub(in crate::commands) fn add(store: &Store, home: &Home, cfg: &Config, from: &Origin, out: &mut Value) -> Result<()> {
    let c = threads::caller(store, cfg, from)?;
    let root = root_of(store, cfg, &c.chat)?;
    let (list, problems) = match hub_of(store, &root)? {
        None => gather(store, home, cfg, &root, None)?,
        Some(at) => {
            let name = hub_name(cfg, &at);
            let asked = call(LIST, json!({}), &root.id, &c.agent, &at)
                .and_then(|call| {
                    let limit = call.limit();
                    ask(store, home, &at.peer, &name, call, limit).map_err(|f| f.why)
                })
                .and_then(|v| serde_json::from_value::<(Vec<Entry>, Vec<Value>)>(v).map_err(bad));
            match asked {
                Ok((mut l, p)) => {
                    for e in l.iter_mut().filter(|e| e.host.is_empty()) {
                        e.host.clone_from(&name);
                    }
                    (l, p)
                }
                Err(e) => (Vec::new(), vec![json!({"host": name, "problem": e.0})]),
            }
        }
    };
    if let Some(all) = out["peers"].as_array_mut() {
        all.extend(list.iter().filter(|e| entry_ok(e)).map(|e| {
            json!({"thread_id": args_id(&e.host, &e.thread_id), "agent": far_name(&e.host, &e.agent),
                   "title": chats::title_of(&e.title), "state": e.state})
        }));
    }
    if !problems.is_empty() {
        out["hosts"] = json!(problems);
    }
    Ok(())
}

fn entry_ok(e: &Entry) -> bool {
    crate::ssh::valid_name(&e.host)
        && ChatId::parse(&e.thread_id).is_ok()
        && uran_web_proto::admin::agent_name_ok(&e.agent)
        && e.state.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}

// ---------------------------------------------------------------- 主對話那一台

/// 這棵樹在這台可以收訊息的 Thread
fn local(store: &Store, root: &Chat) -> Result<Vec<Entry>> {
    Ok(store
        .tree(&root.id)?
        .into_iter()
        .filter(|t| threads::peer_ok(store, t).is_ok())
        .map(|t| Entry {
            host: String::new(),
            thread_id: t.id,
            agent: t.agent,
            title: t.title,
            state: t.state.as_str().into(),
        })
        .collect())
}

/// `root` 開在其他主機的 (不含 `but`)，與問不到的主機
fn gather(
    store: &Store,
    home: &Home,
    cfg: &Config,
    root: &Chat,
    but: Option<&Route>,
) -> Result<(Vec<Entry>, Vec<Value>)> {
    let all: Vec<Route> = store.host_directs(&root.id)?;
    let all: Vec<Route> = all.into_iter().filter(|r| Some(r) != but).collect();
    let answers = at_once(&all, |at| {
        let call = call(TREE, json!({}), &root.id, &root.agent, at)?;
        ask(&Store::open(home)?, home, &at.peer, &hub_name(cfg, at), call, WAIT_LIST).map_err(|f| f.why)
    });
    let (mut list, mut problems) = (Vec::new(), Vec::new());
    for (at, a) in all.iter().zip(answers) {
        let host = hub_name(cfg, at);
        match a.and_then(|v| serde_json::from_value::<Vec<Entry>>(v).map_err(bad)) {
            // 只能說是自己的
            Ok(l) => list.extend(l.into_iter().map(|e| Entry {
                host: host.clone(),
                ..e
            })),
            Err(e) => problems.push(json!({"host": host, "problem": e.0})),
        }
    }
    Ok((list, problems))
}

/// 送到 `root` 的 Thread：這台的直接放進去，其他主機的請那一台放。`m.from.host` 已由這台決定
fn pass_on(store: &Store, home: &Home, cfg: &Config, root: &Chat, m: Message, later: bool) -> Result<Value> {
    if m.host == m.from.host {
        return Err(Error::new(
            "that thread is on your own computer: use its ID without the host",
        ));
    }
    let far = match m.host.as_str() {
        "" => None,
        h => Some(
            store
                .host_directs(&root.id)?
                .into_iter()
                .find(|at| hub_name(cfg, at) == h)
                .ok_or_else(|| Error::new("no such thread in your tree (list_peers)"))?,
        ),
    };
    let ends = [far_name(&m.from.host, &m.from.id), far_name(&m.host, &m.thread_id)];
    if store.talk_add(&root.id, &ends, MAX_TALK)? == MAX_TALK {
        store.notice_add(
            &root.agent,
            "peers",
            &format!(
                "threads on two hosts sent each other {MAX_TALK} messages in chat \"{}\"",
                root.title
            ),
            None,
        )?;
    }
    let Some(at) = far else {
        return put(store, root, &m);
    };
    let call = call(PUT, json!(m), &root.id, &root.agent, &at)?;
    if later {
        return post(store, &at.peer, WORK, &json(&call)?).map(|_| json!({}));
    }
    let limit = call.limit();
    deliver(store, home, &at.peer, &hub_name(cfg, &at), call, limit).map_err(|f| f.why)
}

fn put(store: &Store, root: &Chat, m: &Message) -> Result<Value> {
    let state = threads::peer_put(store, root, &m.thread_id, &m.from, &m.text)?;
    Ok(json!({"thread_id": m.thread_id, "state": state}))
}

// ---------------------------------------------------------------- 收到的一方

/// 這棵樹現在可以互傳：主對話的 Agent 開著 `conduct.peers`，沒有結束
fn open(store: &Store, cfg: &Config, root: &Chat) -> Result<()> {
    let on = store
        .agent_of(&cfg.agents, root)?
        .is_some_and(|a| a.coordinates_on() && a.conduct.peers);
    if !on || root.state == State::Closed || store.chat_tainted(&root.id)? {
        return Err(Error::new("threads of this coordinator may not message each other now"));
    }
    Ok(())
}

pub(super) fn serve(store: &Store, home: &Home, cfg: &Config, peer: &str, c: Call, later: bool) -> Result<Value> {
    let at = Route {
        peer: peer.into(),
        via: c.from.clone().unwrap_or_default(),
    };
    let none = || Error::new("no such coordinator chat");
    let root = store.chat(&c.chat)?.ok_or_else(none)?;
    let message = |v: Value| serde_json::from_value::<Message>(v).map_err(bad);
    match c.tool.as_str() {
        LIST | SEND => {
            if root.origin != "web" || !store.host_directs(&root.id)?.contains(&at) {
                return Err(none());
            }
            open(store, cfg, &root)?;
            if c.tool == LIST {
                let (mut l, p) = gather(store, home, cfg, &root, Some(&at))?;
                l.extend(local(store, &root)?);
                return Ok(json!((l, p)));
            }
            let mut m = message(c.args)?;
            m.from.host = hub_name(cfg, &at);
            pass_on(store, home, cfg, &root, m, later)
        }
        _ => {
            if hub_of(store, &root)?.as_ref() != Some(&at) {
                return Err(none());
            }
            open(store, cfg, &root)?;
            if c.tool == TREE {
                return Ok(json!(local(store, &root)?));
            }
            let mut m = message(c.args)?;
            if m.from.host.is_empty() {
                m.from.host = hub_name(cfg, &at);
            }
            put(store, &root, &m)
        }
    }
}

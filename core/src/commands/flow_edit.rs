//! agent 的 tool `edit_flow` (`docs/web/flows.md`「Agent 改流程」)：讀取與修改流程。沒有放寬就直接套用並通知，
//! 放寬的建立核准 [`FLOW_EDIT_ACTION`]，使用者核准後由 uran 套用。規則在 [`crate::flow_edit`]。

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uran_web_proto::agents::Name;
use uran_web_proto::flows::{FlowDef, Label, MAX_RUNS};

use super::daemon::{Env, FLOW_EDIT_ACTION, payload_hash};
use super::envs::{refuse_approved, still_approved};
use super::flows;
use super::threads::{self, Origin};
use super::{Context, chat, learn_flows};
use crate::approval_text::FlowTarget;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::features::Feature;
use crate::flow_edit::{self as rules, Live, Patch};
use crate::home::Home;
use crate::tasks::chats::Chat;
use crate::tasks::flows::Status;
use crate::tasks::{FLOW_EDIT_NOTICE, Store};
use crate::time;

/// 原因的上限 (字元)
const MAX_REASON: usize = 300;
/// 通知最多列幾項
const NOTICE_CHANGES: usize = 8;
/// 新增時沒有寫 `max_runs`：同 WebUI 的範本
const DEFAULT_RUNS: u8 = 3;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Args {
    Read {
        #[serde(default)]
        flow: Option<i64>,
        #[serde(default)]
        run: Option<i64>,
    },
    Change {
        #[serde(default)]
        flow: Option<i64>,
        #[serde(default)]
        run: Option<i64>,
        rev: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        change: Value,
        reason: String,
        /// 回顧：看到同樣做法的對話 ([`super::learn_flows`])
        #[serde(default)]
        seen: Vec<String>,
    },
    Add {
        name: String,
        change: Value,
        reason: String,
        #[serde(default)]
        seen: Vec<String>,
    },
}

/// 呼叫的對話可以改什麼
enum Scope {
    /// 標了「可以改流程」的步驟：這一次的，與它在存起來的流程裡也標了時的那個流程
    Step { run: i64, flow: i64, node: String },
    /// 開了指揮的主對話：存起來的流程，與從這段對話開始的執行
    Main,
}

/// 修改的對象與目前的內容
struct Target {
    at: FlowTarget,
    /// 存起來的流程的版本 (寫入時比對)
    saved: i64,
    name: String,
    def: FlowDef,
    /// 這次執行走到哪裡
    live: Live,
}

impl Target {
    /// 內容的指紋：讀到之後有人改過就不同
    fn rev(&self) -> String {
        rev_of(&self.name, &self.def)
    }
}

pub(super) fn rev_of(name: &str, def: &FlowDef) -> String {
    let all = json!([name, def]).to_string();
    crate::assets::sha256_hex(all.as_bytes())[..16].to_string()
}

fn scope(store: &Store, cfg: &Config, c: &Chat) -> Result<Scope> {
    Feature::Flows.require(cfg)?;
    let scope = place(store, cfg, c)?;
    if flows::tainted(store, c)? {
        return Err(Error::new(
            "this chat handled an untrusted task, so it cannot change flows",
        ));
    }
    Ok(scope)
}

fn place(store: &Store, cfg: &Config, c: &Chat) -> Result<Scope> {
    if let Some(id) = store.flow_of_chat(&c.id)? {
        let found = store.flow_run(id)?.and_then(|(row, run)| {
            let node = &run.steps[run.at(&c.id)?.0].node;
            may_edit(&run.def, node, &c.agent).then(|| (row.flow, node.clone()))
        });
        let (flow, node) =
            found.ok_or_else(|| Error::new("this step may not change the flow; the user can allow it in the step"))?;
        return Ok(Scope::Step { run: id, flow, node });
    }
    if c.origin != "web" || c.parent.is_some() {
        return Err(Error::new(
            "only a main chat, or a step that is allowed to, can change flows",
        ));
    }
    flows::host(store, c)?;
    if !cfg.agents.get(&c.agent).is_some_and(|a| a.coordinates_on()) {
        return Err(Error::new(format!(
            "{} does not coordinate (agents.{}.modes has no coordinate), so it cannot change flows",
            c.agent, c.agent
        )));
    }
    Ok(Scope::Main)
}

fn may_edit(def: &FlowDef, node: &str, agent: &str) -> bool {
    def.node(node)
        .is_some_and(|n| n.edits && n.agents.iter().any(|a| a.as_str() == agent))
}

/// 這個 session 可以用 `edit_flow`
pub(super) fn available(store: &Store, cfg: &Config, agent: &str, session: &str) -> bool {
    let chat = chat::live_turn(agent, session).and_then(|(c, _)| store.chat(&c).ok().flatten());
    chat.is_some_and(|c| scope(store, cfg, &c).is_ok())
}

fn target(store: &Store, scope: &Scope, c: &Chat, flow: Option<i64>, run: Option<i64>) -> Result<Target> {
    match (flow, run) {
        (Some(id), None) => {
            let f = store
                .flow(id)?
                .ok_or_else(|| Error::new(format!("flow {id} does not exist")))?;
            if let Scope::Step { flow, node, .. } = scope
                && (*flow != id || !may_edit(&f.def, node, &c.agent))
            {
                return Err(Error::new(
                    "this step may only change its own run, or the saved flow when it is allowed to there too",
                ));
            }
            Ok(Target {
                at: FlowTarget::Saved(id),
                saved: f.rev,
                name: f.name,
                def: f.def,
                live: Live::default(),
            })
        }
        (None, Some(id)) => {
            let (row, r) = store
                .flow_run(id)?
                .filter(|(row, _)| match scope {
                    Scope::Step { run, .. } => *run == id,
                    Scope::Main => row.chat.as_deref() == Some(c.id.as_str()),
                })
                .ok_or_else(|| Error::new(format!("run {id} is not one this chat can change")))?;
            Ok(Target {
                at: FlowTarget::Run(id),
                saved: 0,
                name: row.name,
                live: r.position(),
                def: r.def,
            })
        }
        _ => Err(Error::new("give either flow or run")),
    }
}

/// 給 Agent 看的內容：不含位置；預設值不列
fn view(t: &Target) -> Result<Value> {
    let mut def = serde_json::to_value(&t.def).map_err(|e| Error::new(e.to_string()))?;
    let mask = chat::mask();
    flows::mask_all(mask, &mut def);
    for n in def["nodes"].as_array_mut().into_iter().flatten() {
        if let Some(n) = n.as_object_mut() {
            n.retain(|k, v| !matches!(k.as_str(), "x" | "y") && *v != json!(false) && !v.is_null());
        }
    }
    let (kind, id) = match t.at {
        FlowTarget::Run(id) => ("run", id),
        FlowTarget::Saved(id) => ("flow", id),
        FlowTarget::New => ("flow", 0),
    };
    Ok(
        json!({kind: id, "rev": t.rev(), "name": mask.editable(&t.name), "max_runs": def["max_runs"],
              "start": def["start"], "steps": def["nodes"], "edges": def["edges"]}),
    )
}

/// 修改放寬了什麼
struct Judge<'a> {
    cfg: &'a Config,
    scope: &'a Scope,
    agent: &'a str,
}

impl Judge<'_> {
    fn loosens(&self, at: FlowTarget, old: &FlowDef, def: &FlowDef, live: &Live) -> Vec<String> {
        if at == FlowTarget::New {
            return vec!["adds a flow".into()];
        }
        rules::loosens(old, def, live, |to| match self.scope {
            // 你標了可以改的步驟：不看指揮的範圍
            Scope::Step { .. } => true,
            Scope::Main => self
                .cfg
                .agents
                .get(self.agent)
                .is_some_and(|a| a.may_coordinate(self.agent, to)),
        })
    }

    /// 寫入時再比一次：執行已經往下走時，同樣的修改可能多放寬了什麼。`asked`：你核准過的
    fn check(&self, old: &Target, def: &FlowDef, live: &Live, asked: &[String]) -> Result<()> {
        let all = self.loosens(old.at, &old.def, def, live);
        match all.iter().find(|l| !asked.contains(l)) {
            None => Ok(()),
            Some(l) => Err(Error::new(format!(
                "the flow moved on, and now this change also needs the user's approval ({l}); read it again and ask again"
            ))),
        }
    }
}

/// 核准綁定的內容 (`approvals.detail`)
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    flow: Option<i64>,
    run: Option<i64>,
    /// 修改前的指紋；新增時為空
    rev: String,
    name: Label,
    def: FlowDef,
    /// 你看到的放寬
    loosens: Vec<String>,
    chat: String,
    /// 回顧時提出的：根據哪幾段對話
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    seen: Vec<String>,
}

/// 不看名稱與文字的樣子：誰做、有幾種結果、怎麼連
fn shape(d: &FlowDef) -> Value {
    let at = |id: &str| d.nodes.iter().position(|n| n.id.as_str() == id);
    let nodes: Vec<Value> = d.nodes.iter().map(|n| json!([n.agents, n.outcomes.len()])).collect();
    let mut edges: Vec<String> = d
        .edges
        .iter()
        .map(|e| {
            let from = d.node(e.from.as_str());
            let when = e
                .when
                .as_ref()
                .and_then(|w| from?.results().iter().position(|r| *r == w.as_str()));
            format!("{:?} {:?} {when:?}", at(e.from.as_str()), at(e.to.as_str()))
        })
        .collect();
    edges.sort();
    json!([at(d.start.as_str()), nodes, edges])
}

/// 你最近拒絕新增、修改的流程，新的在前
pub(super) fn turned_down(store: &Store, agent: &str, limit: usize) -> Result<Vec<(String, FlowDef)>> {
    Ok(store
        .approvals_denied(agent, FLOW_EDIT_ACTION, 100)?
        .iter()
        .filter_map(|d| serde_json::from_str::<Ask>(d).ok())
        .filter(|a| a.run.is_none())
        .map(|a| (a.name.as_str().to_string(), a.def))
        .take(limit)
        .collect())
}

/// `edit_flow`
pub(super) fn tool(store: &Store, env: &Env, from: &Origin, a: Value) -> Result<Value> {
    let cfg = env.strict_config()?;
    let c = threads::calling_chat(store, &cfg, from)?;
    let scope = scope(store, &cfg, &c)?;
    let bad = |e: String| Error::new(format!("invalid arguments: {e}"));
    let a: Args = serde_json::from_value(a).map_err(|e| bad(e.to_string()))?;
    let mask = chat::mask();
    let patch = |mut v: Value| -> Result<Patch> {
        flows::mask_all(mask, &mut v);
        if v.is_null() {
            return Ok(Patch::default());
        }
        serde_json::from_value(v).map_err(|e| bad(format!("change: {e}")))
    };
    let label = |s: &str| Label::parse(&mask.editable(s)).map_err(|e| bad(e.to_string()));
    let by = Name::parse(&c.agent).map_err(|e| bad(e.to_string()))?;
    let (old, name, def, reason, seen) = match a {
        Args::Read { flow, run } => {
            let run = match (&scope, flow, run) {
                (Scope::Main, None, None) => return list(store, &c),
                (Scope::Step { run, .. }, None, None) => Some(*run),
                _ => run,
            };
            return view(&target(store, &scope, &c, flow, run)?);
        }
        Args::Change {
            flow,
            run,
            rev,
            name,
            change,
            reason,
            seen,
        } => {
            let old = target(store, &scope, &c, flow, run)?;
            if rev != old.rev() {
                return Err(Error::new(
                    "the flow changed after you read it; read it again and use its new rev",
                ));
            }
            if name.is_some() && run.is_some() {
                return Err(bad("a run keeps the name of its flow".into()));
            }
            let def = rules::patched(&old.def, patch(change)?, &by).map_err(Error::new)?;
            let name = name.map_or_else(
                || Label::parse(&old.name).map_err(|e| bad(e.to_string())),
                |n| label(&n),
            )?;
            (old, name, def, reason, seen)
        }
        Args::Add {
            name,
            change,
            reason,
            seen,
        } => {
            if !matches!(scope, Scope::Main) {
                return Err(Error::new("a step of a flow cannot add flows"));
            }
            let p = patch(change)?;
            let start = p.start.clone().ok_or_else(|| bad("change: start is required".into()))?;
            let runs = p.max_runs.unwrap_or(DEFAULT_RUNS).min(MAX_RUNS);
            let none = rules::empty(&start, runs);
            let def = rules::patched(&none, p, &by).map_err(Error::new)?;
            let name = label(&name)?;
            let old = Target {
                at: FlowTarget::New,
                saved: 0,
                name: name.as_str().into(),
                def: none,
                live: Live::default(),
            };
            (old, name, def, reason, seen)
        }
    };
    // 讀到的是遮蔽過的內容：照抄回來會把記號寫進流程
    if flows::check_masked(mask, &old.def, &def).is_err() || mask.check_edit(&old.name, name.as_str()).is_err() {
        return Err(Error::new(
            "what you read has a uran secret or hidden characters, shown as [secret] or \u{FFFD}; \
             sending those marks back would overwrite the original, so leave that text out of the change",
        ));
    }
    def.check().map_err(Error::new)?;
    flows::check_agents(&cfg, &def).map_err(Error::new)?;
    let reason = crate::tasks::clean_line(&mask.stored(&reason), MAX_REASON, "reason")?;
    if def == old.def && name.as_str() == old.name {
        return Err(Error::new("nothing would change"));
    }
    if let FlowTarget::Run(id) = old.at {
        // 進行中的步驟擋下的修改：提出前就說明，不等到核准之後
        let (_, mut r) = store.flow_run(id)?.ok_or_else(|| Error::new("the run is gone"))?;
        if r.stopped {
            return Err(Error::new("the user stopped this run"));
        }
        r.edit(def.clone(), time::now_ms())?;
    }
    let changed = |texts| {
        let mut all = Vec::new();
        if name.as_str() != old.name {
            all.push(format!("renamed the flow to {:?}", name.as_str()));
        }
        all.extend(rules::changes(&old.def, &def, texts));
        // 新的流程沒有可以比的：起點與次數也要看得到
        if old.at == FlowTarget::New {
            all.extend(rules::basics(&def));
        }
        all
    };
    let judge = Judge {
        cfg: &cfg,
        scope: &scope,
        agent: &c.agent,
    };
    let mut loosens = judge.loosens(old.at, &old.def, &def, &old.live);
    let home = env.home.as_ref().ok_or_else(|| Error::new("no uran home"))?;
    let review = learn_flows::review_of(home, store, &c)?;
    let seen = match &review {
        Some(r) => {
            if !learn_flows::on(&cfg, &cfg.agents[&c.agent]) {
                return Err(Error::new(format!(
                    "learning flows was turned off (agents.{}.learn_flows)",
                    c.agent
                )));
            }
            if r.approval.is_some() {
                return Err(Error::new(
                    "one proposal per look back; the user decides on the first one",
                ));
            }
            let same = shape(&def);
            if turned_down(store, &c.agent, usize::MAX)?
                .iter()
                .any(|(_, d)| shape(d) == same)
            {
                return Err(Error::new("the user turned this flow down; do not propose it again"));
            }
            loosens.push(crate::flow_edit::LOOK_BACK.into());
            learn_flows::evidence(home, store, r, &seen)?
        }
        None if !seen.is_empty() => return Err(bad("seen is only for a look back started by uran".into())),
        None => Vec::new(),
    };
    if loosens.is_empty() {
        note(home, &c, &old, &def, None)?;
        put(store, &c, &old, &name, &def, |live| judge.check(&old, &def, live, &[]))?;
        let list = changed(false);
        tell(store, &c, &old, &list);
        return Ok(json!({"ok": true, "rev": rev_of(name.as_str(), &def), "changes": list,
                         "note": "Applied; the user is told and can undo it."}));
    }
    let summary = crate::approval_text::edit_flow(from.agent, old.at, &old.name, &loosens, &reason, &changed(true))
        + &crate::approval_text::seen(seen.iter().map(|s| (s.id.as_str(), s.title.as_str())));
    // 摘要會被截短：放不下時使用者看不到全部，拒絕
    if summary.chars().count() > crate::tasks::MAX_SUMMARY || crate::permits::hides(&summary) {
        return Err(Error::new(format!(
            "this needs the user's approval ({}), and the change is too long to review or has invisible characters; \
             split it into smaller changes",
            loosens.join("; ")
        )));
    }
    let ask = Ask {
        flow: if let FlowTarget::Saved(id) = old.at {
            Some(id)
        } else {
            None
        },
        run: if let FlowTarget::Run(id) = old.at {
            Some(id)
        } else {
            None
        },
        rev: if old.at == FlowTarget::New {
            String::new()
        } else {
            old.rev()
        },
        name,
        def,
        loosens: loosens.clone(),
        chat: c.id.clone(),
        seen: seen.into_iter().map(|s| s.id).collect(),
    };
    let detail = serde_json::to_string(&ask).map_err(|e| Error::new(e.to_string()))?;
    let hash = payload_hash(&json!({"op": "edit_flow", "agent": from.agent, "detail": detail}));
    env.check_per_action(store, from.agent, FLOW_EDIT_ACTION, &hash, "flow changes")?;
    let ap = env.request_approval(store, 0, from.agent, FLOW_EDIT_ACTION, &hash, &summary, &detail)?;
    // 回顧的對話不等你決定，決定後也不接續 (同 `propose_lesson`)
    if let Some(r) = review {
        store.flow_review_proposed(r.id, ap)?;
        store.approval_set_session(ap, from.agent, from.session)?;
        return Ok(json!({
            "approval": ap,
            "note": "The user decides; uran makes the change after approval. Do not wait for it: end your turn now.",
        }));
    }
    Ok(json!({
        "pending_approval": ap,
        "needs_approval_for": loosens,
        "message": format!("asked the user to approve (uran approval approve {ap}); uran makes the change after approval, do not call this again. Until then the flow stays as it is"),
    }))
}

/// 存起來的流程，與從這段對話開始、還沒結束的執行
fn list(store: &Store, c: &Chat) -> Result<Value> {
    let mask = chat::mask();
    let over = [Status::Done, Status::Stopped].map(Status::as_str);
    let flows: Vec<Value> = store
        .flows()?
        .iter()
        .map(|f| json!({"flow": f.id, "name": mask.field(&f.name), "steps": f.def.nodes.len()}))
        .collect();
    let runs: Vec<Value> = store
        .flow_runs()?
        .iter()
        .filter(|r| r.chat.as_deref() == Some(c.id.as_str()) && !over.contains(&r.status.as_str()))
        .map(|r| json!({"run": r.id, "name": mask.field(&r.name), "status": r.status}))
        .collect();
    Ok(json!({"flows": flows, "runs": runs}))
}

/// 寫入前先記稽核
fn note(home: &Home, c: &Chat, old: &Target, def: &FlowDef, approval: Option<i64>) -> Result<()> {
    let (flow, run) = match old.at {
        FlowTarget::Saved(id) => (Some(id), None),
        FlowTarget::Run(id) => (None, Some(id)),
        FlowTarget::New => (None, None),
    };
    let text = serde_json::to_string(def).map_err(|e| Error::new(e.to_string()))?;
    flows::record(
        home,
        json!({"action": if old.at == FlowTarget::New { "add" } else { "edit" }, "via": "agent", "agent": c.agent,
               "chat": c.id, "flow": flow, "id": run, "approval": approval, "steps": def.nodes.len(),
               "sha256": crate::assets::sha256_hex(text.as_bytes()), "loosening": approval.is_some()}),
    )
}

/// 寫入；讀到之後有人改過、或 `check` 認為走到的位置讓它多放寬了什麼時拒絕
fn put(
    store: &Store,
    c: &Chat,
    old: &Target,
    name: &Label,
    def: &FlowDef,
    check: impl Fn(&Live) -> Result<()>,
) -> Result<()> {
    match old.at {
        FlowTarget::Run(id) => flows::update(store, id, |r| {
            if rev_of(&old.name, &r.def) != old.rev() {
                return Err(Error::new("the flow was changed in the meantime"));
            }
            check(&r.position())?;
            r.edit(def.clone(), time::now_ms())
        }),
        FlowTarget::Saved(id) => store
            .flow_save(Some((id, old.saved)), name.as_str(), def, Some(&c.agent))
            .map(|_| ()),
        FlowTarget::New => store.flow_save(None, name.as_str(), def, Some(&c.agent)).map(|_| ()),
    }
}

/// 沒有問使用者就改了：通知改了什麼
fn tell(store: &Store, c: &Chat, old: &Target, changes: &[String]) {
    let mut list = changes[..changes.len().min(NOTICE_CHANGES)].join("; ");
    if changes.len() > NOTICE_CHANGES {
        list.push_str(&format!("; and {} more", changes.len() - NOTICE_CHANGES));
    }
    let what = match old.at {
        FlowTarget::Run(id) => format!("run {id} of the flow"),
        _ => "the flow".into(),
    };
    let text = format!("{} changed {what} {:?}: {list}", c.agent, old.name);
    if let Err(e) = store.notice_add(&c.agent, FLOW_EDIT_NOTICE, &text, None) {
        flows::log(&e);
    }
}

/// 套用使用者核准的修改 (由 [`super::envs::after_approval`] 呼叫)。等待期間流程改過、Agent 不在了、
/// 這段對話不能再改流程時不套用，核准改為 denied
pub(super) fn apply_approved(ctx: &Context, store: &Store, ap: &crate::tasks::Approval) -> Result<Option<String>> {
    let Ok(ask) = serde_json::from_str::<Ask>(&ap.detail) else {
        return refuse_approved(store, ap, "invalid flow approval");
    };
    let cfg = Config::load_readonly(&ctx.home)?;
    let Some(c) = store.chat(&ask.chat)?.filter(|c| c.agent == ap.agent) else {
        return refuse_approved(store, ap, "the chat that asked no longer exists");
    };
    let new = ask.flow.is_none() && ask.run.is_none();
    let scope = match scope(store, &cfg, &c) {
        Ok(s) => s,
        Err(e) => return refuse_approved(store, ap, &e.0),
    };
    let old = match (new, &scope) {
        (true, Scope::Main) => Ok(Target {
            at: FlowTarget::New,
            saved: 0,
            name: ask.name.as_str().into(),
            def: rules::empty(&ask.def.start, ask.def.max_runs),
            live: Live::default(),
        }),
        (true, _) => Err(Error::new("a step of a flow cannot add flows")),
        (false, s) => target(store, s, &c, ask.flow, ask.run),
    };
    let old = match old {
        Ok(old) => old,
        Err(e) => return refuse_approved(store, ap, &e.0),
    };
    if !new && old.rev() != ask.rev {
        return refuse_approved(store, ap, "the flow was changed after the request; ask again");
    }
    if let Err(e) = ask.def.check().and_then(|()| flows::check_agents(&cfg, &ask.def)) {
        return refuse_approved(store, ap, &e);
    }
    let judge = Judge {
        cfg: &cfg,
        scope: &scope,
        agent: &c.agent,
    };
    let check = |live: &Live| judge.check(&old, &ask.def, live, &ask.loosens);
    if let Err(e) = check(&old.live) {
        return refuse_approved(store, ap, &e.0);
    }
    if !still_approved(store, ap.id)? {
        return Ok(None);
    }
    note(&ctx.home, &c, &old, &ask.def, Some(ap.id))?;
    // 先取用 (同時只有一個成功)，改不了時改為 denied
    if !store.take_approval(ap.id)? {
        return Ok(None);
    }
    match put(store, &c, &old, &ask.name, &ask.def, check) {
        Ok(()) => Ok(Some(match old.at {
            FlowTarget::Run(id) => format!("changed run {id} of the flow {:?}", old.name),
            FlowTarget::Saved(_) => format!("changed the flow {:?}", old.name),
            FlowTarget::New => format!("added the flow {:?}", old.name),
        })),
        // 資料庫暫時不能寫：放回，daemon 會再套用
        Err(e) if !new && can_still(store, &old, &ask.def, check) && store.untake_approval(ap.id)? => Err(e),
        Err(e) => {
            let _ = store.event(ap.task_id, "uran", &format!("approval_failed {}: {}", ap.id, e.0));
            store.refuse_taken(ap.id)?;
            Err(Error::new(format!(
                "approval {} cannot be applied: {}; it is now denied",
                ap.id, e.0
            )))
        }
    }
}

/// 內容沒有變、也沒有進行中的步驟擋下：剛才寫不進去不是因為衝突
fn can_still(store: &Store, old: &Target, def: &FlowDef, check: impl Fn(&Live) -> Result<()>) -> bool {
    match old.at {
        FlowTarget::Saved(id) => store.flow(id).is_ok_and(|f| f.is_some_and(|f| f.rev == old.saved)),
        FlowTarget::Run(id) => store.flow_run(id).is_ok_and(|r| {
            r.is_some_and(|(_, mut r)| {
                rev_of(&old.name, &r.def) == old.rev()
                    && check(&r.position()).is_ok()
                    && r.edit(def.clone(), time::now_ms()).is_ok()
            })
        }),
        FlowTarget::New => false,
    }
}

#[cfg(test)]
mod tests {
    use super::super::chat::tests::{Fake, SERIAL, fake, session_of};
    use super::super::flows::tests::{
        WAIT, actor, approve, ask_op, do_act, end, flow, give, host_chat, mask, next_chat, notices, one_step, open,
        save_def, start_run, state,
    };
    use super::super::{envs, web_chats};
    use super::*;
    use crate::tasks::chats::Transition;
    use uran_web_proto::flows::{FlowById, FlowRestore};

    fn ask(f: &Fake, session: &str, a: Value) -> Value {
        ask_op(f, "edit_flow", session, a)
    }

    /// 開了指揮、可以指揮 dev 不能指揮 ops 的 main
    fn lead() -> Fake {
        let mut f = fake(WAIT);
        for name in ["dev", "ops"] {
            let entry = f.cfg.agents["main"].clone();
            f.cfg.agents.insert(name.into(), entry);
        }
        let main = f.cfg.agents.get_mut("main").unwrap();
        main.modes = vec!["coordinate".into()];
        main.coordinates = vec!["dev".into()];
        f.ctx = Context::for_test(f.ctx.home.clone(), f.cfg.clone());
        f
    }

    /// 讀取，回傳 rev
    fn rev(f: &Fake, session: &str, at: (&str, i64)) -> String {
        let r = ask(f, session, json!({"action": "read", at.0: at.1}));
        r["result"]["rev"].as_str().unwrap_or_else(|| panic!("{r}")).into()
    }

    fn change(f: &Fake, session: &str, at: (&str, i64), change: Value) -> Value {
        let rev = rev(f, session, at);
        ask(
            f,
            session,
            json!({"action": "change", at.0: at.1, "rev": rev, "reason": "better", "change": change}),
        )
    }

    fn versions(f: &Fake, id: i64) -> Value {
        let a: FlowById = serde_json::from_value(json!({"id": id})).unwrap();
        flows::versions(&f.ctx, &mask(), &a).unwrap()
    }

    /// 功能關閉：tool 不列出也不能用，等核准的修改不套用，WebUI 不能還原
    #[test]
    fn turning_flows_off_stops_every_edit() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut f = lead();
        let (c, session, id) = host_chat(&f, flow());
        let st = open(&f);
        let old = rev(&f, &session, ("flow", id));
        let ap = pending(&change(&f, &session, ("flow", id), json!({"max_runs": 9})));
        (f.cfg.flows.enabled, f.ctx.cfg.flows.enabled) = (false, false);
        f.ctx.cfg.save(&f.ctx.home).unwrap();
        assert!(!available(&st, &f.cfg, "main", &session));
        for a in [
            json!({"action": "read"}),
            json!({"action": "change", "flow": id, "rev": old, "reason": "x", "change": {"max_runs": 1}}),
        ] {
            let r = ask(&f, &session, a);
            assert!(r["result"].is_null() && r.to_string().contains("flows.enabled"), "{r}");
        }
        assert!(approve(&f, ap).unwrap_err().0.contains("flows.enabled"));
        let a: FlowRestore = serde_json::from_value(json!({"id": id, "rev": 1, "to": 1})).unwrap();
        assert!(
            flows::restore(&f.ctx, &actor(), &a)
                .unwrap_err()
                .contains("flows.enabled")
        );
        assert_eq!(st.flow(id).unwrap().unwrap().rev, 1);
        end(&f, &c.id);
    }

    fn pending(r: &Value) -> i64 {
        r["result"]["pending_approval"]
            .as_i64()
            .unwrap_or_else(|| panic!("{r}"))
    }

    /// 主對話改存起來的流程：沒有放寬就直接存、通知，留下舊的一版，可以還原；提示不把 Agent 寫的說成你寫的
    #[test]
    fn the_main_chat_edits_a_saved_flow() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = lead();
        let (c, session, id) = host_chat(&f, flow());
        let st = open(&f);
        assert!(available(&st, &f.cfg, "main", &session) && !available(&st, &f.cfg, "main", "other"));
        let l = ask(&f, &session, json!({"action": "read"}));
        assert_eq!(l["result"]["flows"][0]["flow"], id, "{l}");
        let seen = ask(&f, &session, json!({"action": "read", "flow": id}));
        assert_eq!(
            seen["result"]["steps"][0],
            json!({"id": "dev", "name": "step dev", "agents": ["main"], "text": "do dev", "outcomes": []})
        );

        let old = rev(&f, &session, ("flow", id));
        let r = change(
            &f,
            &session,
            ("flow", id),
            json!({"steps": [{"id": "dev", "text": "do it well"}]}),
        );
        assert_eq!(
            r["result"]["changes"],
            json!(["step \"step dev\" does something else"]),
            "{r}"
        );
        assert_eq!(r["result"]["rev"], rev(&f, &session, ("flow", id)));
        assert!(st.approvals(false).unwrap().is_empty());
        assert_eq!(
            notices(&f),
            ["main changed the flow \"標準\": step \"step dev\" does something else"]
        );
        // 用舊的 rev：拒絕，不蓋掉別人的修改
        let stale = json!({"action": "change", "flow": id, "rev": old, "reason": "x", "change": {"max_runs": 1}});
        assert!(ask(&f, &session, stale).to_string().contains("read it again"));

        let v = versions(&f, id);
        assert_eq!(
            (v[0]["rev"].as_i64(), v[0]["agent"].as_str(), v[1]["agent"].as_str()),
            (Some(2), Some("main"), None)
        );
        assert_eq!(v[0]["changes"], json!(["step \"step dev\" does something else"]));
        let now = st.flow(id).unwrap().unwrap();
        assert_eq!(now.def.nodes[0].by.as_ref().unwrap().as_str(), "main");
        // 執行時說明是誰寫的
        end(&f, &c.id);
        let a = serde_json::from_value(json!({"id": id, "text": "go"})).unwrap();
        let run = flows::begin(&f.ctx, &actor(), &a).unwrap()["id"].as_i64().unwrap();
        let step = next_chat(&f, run);
        let sent = std::fs::read_to_string(&f.args).unwrap_or_default();
        give(&f, &session_of(&step), json!({"text": "ok"})).unwrap();
        end(&f, &step);
        let sent = sent + &std::fs::read_to_string(&f.args).unwrap();
        assert!(
            sent.contains("(written by the agent main, which may change this flow)"),
            "{sent}"
        );

        let restore = |rev: i64, to: i64| {
            let a: FlowRestore = serde_json::from_value(json!({"id": id, "rev": rev, "to": to})).unwrap();
            flows::restore(&f.ctx, &actor(), &a)
        };
        assert!(restore(1, 1).unwrap_err().contains("changed"), "a stale page");
        assert!(restore(2, 9).unwrap_err().contains("does not exist"));
        assert_eq!(restore(2, 1).unwrap()["rev"], 3);
        let now = st.flow(id).unwrap().unwrap();
        assert_eq!((now.def.nodes[0].text.as_str(), now.agent), ("do dev", None));
        assert_eq!(restore(3, 2).unwrap()["rev"], 4, "a restore can be undone too");
        flows::remove(&f.ctx, &actor(), &serde_json::from_value(json!({"id": id})).unwrap()).unwrap();
        assert!(st.flow_versions(id).unwrap().is_empty());
    }

    /// 進行中的步驟把自己排到你後面、再直接往下走：要你核准，核准前不變
    #[test]
    fn a_running_step_cannot_route_around_you() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = fake(WAIT);
        let step = |id: &str, agents: &[&str]| {
            json!({"id": id, "name": id, "agents": agents, "text": "x", "outcomes": [], "need": null,
                   "all": false, "fresh": false, "x": 0, "y": 0})
        };
        let mut plan = step("plan", &["main"]);
        plan["edits"] = json!(true);
        let id = start_run(
            &f,
            json!({"start": "plan", "max_runs": 3,
                "nodes": [plan, step("dev", &["main"]), step("me", &[]), step("ship", &["main"])],
                "edges": [{"from": "plan", "to": "dev"}, {"from": "dev", "to": "me"}, {"from": "me", "to": "ship", "when": "yes"},
                          {"from": "me", "to": "dev", "when": "no"}, {"from": "ship", "to": "end"}]}),
        );
        let chat = next_chat(&f, id);
        let r = change(
            &f,
            &session_of(&chat),
            ("run", id),
            json!({"start": "dev", "edges": [{"from": "plan", "to": "ship"}, {"from": "dev", "to": "me"},
                {"from": "me", "to": "ship", "when": "yes"}, {"from": "me", "to": "dev", "when": "no"},
                {"from": "ship", "to": "plan"}, {"from": "ship", "to": "end"}]}),
        );
        let ap = pending(&r);
        assert_eq!(
            r["result"]["needs_approval_for"],
            json!(["can go on without your step \"me\""]),
            "{r}"
        );
        assert_eq!(state(&f, id).def.start.as_str(), "plan");
        // 核准綁定你看到的放寬：少列了的不套用
        let st = open(&f);
        let sql = "UPDATE approvals SET detail = json_set(detail, '$.loosens', json('[]')) WHERE id = ?1";
        assert_eq!(st.conn_for_tests().execute(sql, [ap]).unwrap(), 1);
        assert!(approve(&f, ap).unwrap_err().0.contains("moved on"));
        assert_eq!(state(&f, id).def.start.as_str(), "plan");
        give(&f, &session_of(&chat), json!({"text": "ok"})).unwrap();
        end(&f, &chat);
        end(&f, &next_chat(&f, id));
    }

    /// 開著編輯時 Agent 改過同一次執行：你的儲存被拒絕，不蓋掉
    #[test]
    fn a_stale_editor_does_not_undo_the_agent() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = fake(WAIT);
        let mut d = flow();
        d["nodes"][0]["edits"] = json!(true);
        let id = start_run(&f, d);
        let chat = next_chat(&f, id);
        let a: FlowById = serde_json::from_value(json!({"id": id})).unwrap();
        let seen = || flows::run(&f.ctx, &mask(), &a).unwrap();
        let old = seen();
        change(
            &f,
            &session_of(&chat),
            ("run", id),
            json!({"steps": [{"id": "review", "text": "look twice"}]}),
        );
        let save = |v: &Value| {
            let mut def = v["def"].clone();
            def["max_runs"] = json!(7);
            do_act(&f, id, json!({"action": "edit", "def": def, "rev": v["rev"]}))
        };
        assert!(save(&old).unwrap_err().contains("changed"));
        assert_eq!(state(&f, id).def.max_runs, 3);
        save(&seen()).unwrap();
        let now = state(&f, id).def;
        assert_eq!((now.max_runs, now.nodes[1].text.as_str()), (7, "look twice"));
        give(&f, &session_of(&chat), json!({"text": "ok"})).unwrap();
        end(&f, &chat);
    }

    /// 讀到的是遮蔽過的內容：照抄回來時拒絕，沒有動到那一段的可以改
    #[test]
    fn masked_text_is_not_written_back() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = lead();
        let (c, session, id) = host_chat(&f, flow());
        let st = open(&f);
        chat::add_secret("flow-edit-hidden-value");
        let sql = "UPDATE flows SET def = replace(def, 'do review', 'use flow-edit-hidden-value') WHERE id = ?1";
        assert_eq!(st.conn_for_tests().execute(sql, [id]).unwrap(), 1);
        let seen = ask(&f, &session, json!({"action": "read", "flow": id}));
        let text = seen["result"]["steps"][1]["text"].as_str().unwrap();
        assert_eq!(text, "use [secret]");
        let back = json!({"steps": [{"id": "review", "text": format!("{text} twice")}]});
        let r = change(&f, &session, ("flow", id), back);
        assert!(r.to_string().contains("leave that text out"), "{r}");
        let r = change(&f, &session, ("flow", id), json!({"max_runs": 2}));
        assert_eq!(r["result"]["ok"], true, "{r}");
        let now = st.flow(id).unwrap().unwrap().def;
        assert_eq!(now.nodes[1].text.as_str(), "use flow-edit-hidden-value");
        end(&f, &c.id);
    }

    /// 核准後資料庫暫時不能寫：保持 approved，之後再套用；不變成拒絕
    #[test]
    fn a_failed_write_keeps_the_approval() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = lead();
        let (c, session, id) = host_chat(&f, flow());
        let st = open(&f);
        let ap = pending(&change(&f, &session, ("flow", id), json!({"max_runs": 9})));
        end(&f, &c.id);
        let sql = |s: &str| st.conn_for_tests().execute_batch(s).unwrap();
        sql("CREATE TRIGGER stop BEFORE UPDATE ON flows BEGIN SELECT RAISE(ABORT, 'disk'); END");
        assert!(approve(&f, ap).unwrap_err().0.contains("disk"));
        assert_eq!(st.approval(ap).unwrap().unwrap().status, "approved");
        sql("DROP TRIGGER stop");
        assert!(envs::after_approval(&f.ctx, &st, ap).unwrap().is_some());
        assert_eq!(st.flow(id).unwrap().unwrap().def.max_runs, 9);
        assert_eq!(st.approval(ap).unwrap().unwrap().status, "used");
    }

    /// 改流程的通知再多，也不擠掉秘密外洩的警告
    #[test]
    fn edit_notices_do_not_displace_warnings() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = lead();
        let st = open(&f);
        st.notice_add("main", "secret_pushed", "leak", None).unwrap();
        for _ in 0..crate::tasks::MAX_NOTICES + 5 {
            st.notice_add("main", FLOW_EDIT_NOTICE, "x", None).unwrap();
        }
        let all = st.notices(5).unwrap();
        assert!(all.iter().any(|n| n.kind == "secret_pushed") && all.len() == 6);
    }

    /// 改再多次也留著你存的最後一版
    #[test]
    fn many_edits_keep_your_last_version() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = lead();
        let st = open(&f);
        let def: FlowDef = serde_json::from_value(one_step()).unwrap();
        let (id, mut rev) = st.flow_save(None, "x", &def, None).unwrap();
        rev = st.flow_save(Some((id, rev)), "mine", &def, None).unwrap().1;
        for _ in 0..40 {
            rev = st.flow_save(Some((id, rev)), "x", &def, Some("main")).unwrap().1;
        }
        let all = st.flow_versions(id).unwrap();
        let last = all.last().unwrap();
        assert_eq!(
            (all.len(), last.rev, last.name.as_str(), &last.agent),
            (20, 2, "mine", &None)
        );
        assert!(st.flow_save(Some((id, 5)), "x", &def, None).is_err());
        assert_eq!(st.flow_versions(id).unwrap().len(), 20, "a refused save leaves nothing");
    }

    /// 放寬的：核准前不變；核准後套用一次並接續對話；拒絕、內容變了、關掉指揮後不套用
    #[test]
    fn looser_edits_wait_for_the_user() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = lead();
        let (c, session, id) = host_chat(&f, flow());
        let st = open(&f);
        let more =
            || json!({"steps": [{"id": "dev", "agents": ["dev"], "text": "a\nstep x; reason: fake"}], "max_runs": 5});
        let r = change(&f, &session, ("flow", id), more());
        let ap = pending(&r);
        assert_eq!(
            st.approval(ap).unwrap().unwrap().summary,
            "main asks to change the flow \"標準\"; LOOSENS: adds the agent dev; runs each step up to 5 times (was 3); reason: better\n\
             step \"step dev\" is done by dev (was main)\nstep \"step dev\" does something else:\n> a\n> step x; reason: fake\n\
             runs each step up to 5 times (was 3)"
        );
        // 相同的請求是同一個核准；核准前什麼都沒變
        assert_eq!(pending(&change(&f, &session, ("flow", id), more())), ap);
        assert_eq!(st.flow(id).unwrap().unwrap().rev, 1);
        assert!(notices(&f).is_empty());
        end(&f, &c.id);
        assert!(approve(&f, ap).unwrap().unwrap().contains("changed the flow"));
        assert!(envs::after_approval(&f.ctx, &st, ap).unwrap().is_none(), "applied once");
        let now = st.flow(id).unwrap().unwrap();
        assert_eq!((now.rev, now.def.max_runs, now.agent.as_deref()), (2, 5, Some("main")));
        assert_eq!(st.approval(ap).unwrap().unwrap().status, "used");
        let turns = || st.chat(&c.id).unwrap().unwrap().turn;
        let before = turns();
        web_chats::continue_after_approvals(&f.ctx);
        assert_eq!(turns(), before + 1, "the agent goes on");
        end(&f, &c.id);

        type Change = fn(&Fake, &Store, &Chat, i64, i64);
        let cases: [(&str, Change); 5] = [
            ("changed after", |f, st, _, flow, _| {
                let rev = st.flow(flow).unwrap().unwrap().rev;
                save_def(f, Some((flow, rev)), one_step()).unwrap();
            }),
            ("does not coordinate", |f, _, _, _, _| {
                let mut cfg = f.cfg.clone();
                cfg.agents.get_mut("main").unwrap().modes.clear();
                cfg.save(&f.ctx.home).unwrap();
            }),
            ("untrusted", |_, st, c, _, _| {
                let sql = "UPDATE chats SET untrusted = 1 WHERE id = ?1";
                st.conn_for_tests().execute(sql, [&c.id]).unwrap();
            }),
            ("no longer exists", |_, st, _, _, ap| {
                let sql = "UPDATE approvals SET agent = 'dev' WHERE id = ?1";
                st.conn_for_tests().execute(sql, [ap]).unwrap();
            }),
            ("archived", |_, st, c, _, _| {
                st.chat_transition(&c.id, Transition::Close).unwrap();
            }),
        ];
        for (why, spoil) in cases {
            let f = lead();
            let (c, session, id) = host_chat(&f, flow());
            let st = open(&f);
            let ap = pending(&change(&f, &session, ("flow", id), json!({"max_runs": 9})));
            end(&f, &c.id);
            spoil(&f, &st, &c, id, ap);
            let e = approve(&f, ap).unwrap_err().0;
            assert!(e.contains(why) && e.contains("now denied"), "{why}: {e}");
            assert_ne!(st.flow(id).unwrap().unwrap().def.max_runs, 9, "{why}");
        }
    }

    /// 新增流程一律要核准；不能指揮的 Agent 的步驟要核准；放不下的不送出
    #[test]
    fn new_flows_and_other_agents_need_approval() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = lead();
        let mut d = flow();
        d["nodes"][0]["agents"] = json!(["ops"]);
        let (c, session, id) = host_chat(&f, d);
        let st = open(&f);
        let r = change(
            &f,
            &session,
            ("flow", id),
            json!({"steps": [{"id": "dev", "text": "x"}]}),
        );
        assert_eq!(
            r["result"]["needs_approval_for"],
            json!(["changes a step of ops, which it does not direct"])
        );
        st.decide(pending(&r), false).unwrap();
        let new = json!({"action": "add", "name": "新的", "reason": "asked", "change": one_step_patch()});
        let ap = pending(&ask(&f, &session, new.clone()));
        let summary = st.approval(ap).unwrap().unwrap().summary;
        assert!(summary.starts_with("main asks to add the flow \"新的\"; LOOSENS: adds a flow; reason: asked\nadded step \"A\" by main:\n> do a"), "{summary}");
        assert!(
            summary.ends_with("\nstarts at \"A\"\nruns each step up to 3 times"),
            "{summary}"
        );
        assert_eq!(st.flows().unwrap().len(), 1);
        let mut long = new.clone();
        long["change"]["steps"][0]["text"] = json!("字".repeat(1300));
        let mut two = long["change"]["steps"][0].clone();
        (two["id"], two["name"]) = (json!("b"), json!("B"));
        long["change"]["steps"].as_array_mut().unwrap().push(two);
        long["change"]["edges"] = json!([{"from": "a", "to": "b"}, {"from": "b", "to": "end"}]);
        assert!(ask(&f, &session, long).to_string().contains("too long to review"));
        end(&f, &c.id);
        approve(&f, ap).unwrap();
        let all = st.flows().unwrap();
        assert_eq!(
            (all.len(), all[1].name.as_str(), all[1].agent.as_deref()),
            (2, "新的", Some("main"))
        );
    }

    fn one_step_patch() -> Value {
        json!({"start": "a", "steps": [{"id": "a", "name": "A", "agents": ["main"], "text": "do a"}],
               "edges": [{"from": "a", "to": "end"}]})
    }

    /// 步驟：你標了才可以改，只能改這一次的與自己的流程；放寬時這一步等你決定，之後才往下走
    #[test]
    fn a_step_edits_its_own_run() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = fake(WAIT);
        let st = open(&f);
        let plain = start_run(&f, flow());
        let chat = next_chat(&f, plain);
        let session = session_of(&chat);
        assert!(!available(&st, &f.cfg, "main", &session));
        let r = ask(&f, &session, json!({"action": "read"}));
        assert!(r.to_string().contains("may not change the flow"), "{r}");
        give(&f, &session_of(&chat), json!({"text": "ok"})).unwrap();
        end(&f, &chat);
        do_act(&f, plain, json!({"action": "stop"})).unwrap();

        let mut d = flow();
        d["nodes"][0]["edits"] = json!(true);
        let id = start_run(&f, d);
        let chat = next_chat(&f, id);
        let session = session_of(&chat);
        assert!(available(&st, &f.cfg, "main", &session));
        let flow_id = st.flow_run(id).unwrap().unwrap().0.flow;
        assert_eq!(ask(&f, &session, json!({"action": "read"}))["result"]["run"], id);
        for other in [
            json!({"run": plain}),
            json!({"flow": flow_id - 1}),
            json!({"flow": flow_id, "run": id}),
        ] {
            let mut a = other.clone();
            (a["action"], a["rev"], a["reason"], a["change"]) =
                (json!("change"), json!("x"), json!("x"), json!({"max_runs": 1}));
            assert!(ask(&f, &session, a)["result"].is_null(), "{other}");
        }
        let new = json!({"action": "add", "name": "x", "reason": "x", "change": one_step_patch()});
        assert!(ask(&f, &session, new).to_string().contains("cannot add flows"));

        // 自由改：這一次的立即生效，存起來的不變
        let r = change(
            &f,
            &session,
            ("run", id),
            json!({"steps": [{"id": "review", "text": "look twice"}]}),
        );
        assert_eq!(r["result"]["ok"], true, "{r}");
        assert_eq!(state(&f, id).def.nodes[1].text.as_str(), "look twice");
        assert_eq!(st.flow(flow_id).unwrap().unwrap().rev, 1);
        assert!(
            notices(&f)
                .iter()
                .any(|n| n.starts_with(&format!("main changed run {id} of the flow \"標準\": ")))
        );
        // 進行中的自己不能刪掉
        let gone = json!({"remove": ["dev"], "start": "review", "edges": [
            {"from": "review", "to": "me", "when": "ok"}, {"from": "review", "to": "review", "when": "back"}, {"from": "me", "to": "end"}]});
        assert!(
            change(&f, &session, ("run", id), gone)
                .to_string()
                .contains("still going")
        );
        // 存起來的也標了才可以改
        assert_eq!(
            change(&f, &session, ("flow", flow_id), json!({"max_runs": 2}))["result"]["ok"],
            true
        );
        save_def(&f, Some((flow_id, 2)), flow()).unwrap();
        assert!(
            ask(&f, &session, json!({"action": "read", "flow": flow_id}))
                .to_string()
                .contains("allowed to there")
        );

        // 拿掉由你做的步驟：等你決定，這一步不結束
        let skip = json!({"remove": ["me"], "edges": [{"from": "dev", "to": "review"}, {"from": "review", "to": "dev", "when": "back"},
                          {"from": "review", "to": "end", "when": "ok"}]});
        let ap = pending(&change(&f, &session, ("run", id), skip));
        give(&f, &session, json!({"text": "done"})).unwrap();
        end(&f, &chat);
        threads::tick(&f.ctx);
        assert_eq!(state(&f, id).steps.len(), 1, "it waits for the approval");
        st.decide(ap, false).unwrap();
        web_chats::continue_after_approvals(&f.ctx);
        end(&f, &chat);
        threads::tick(&f.ctx);
        let r = state(&f, id);
        assert_eq!(
            (r.steps.len(), r.def.nodes.len()),
            (2, 3),
            "it goes on with the old flow"
        );
        // 這一步結束後不能再改
        assert!(ask(&f, &session, json!({"action": "read"}))["result"].is_null());
        let review = next_chat(&f, id);
        assert!(!available(&st, &f.cfg, "main", &session_of(&review)));
        end(&f, &review);
    }

    /// 核准期間你停止了執行或那一步已經結束：不能再用那個核准改流程
    #[test]
    fn an_approval_does_not_outlive_its_step() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = fake(WAIT);
        let mut d = flow();
        d["nodes"][0]["edits"] = json!(true);
        let id = start_run(&f, d);
        let chat = next_chat(&f, id);
        let session = session_of(&chat);
        let ap = pending(&change(&f, &session, ("run", id), json!({"max_runs": 9})));
        give(&f, &session_of(&chat), json!({"text": "ok"})).unwrap();
        end(&f, &chat);
        open(&f)
            .flow_run_update(id, |r| {
                r.fail((0, 0), "x", 1);
                r.jump(Some("dev"), "review", 1)
            })
            .unwrap();
        assert!(approve(&f, ap).unwrap_err().0.contains("now denied"));
        assert_eq!(state(&f, id).def.max_runs, 3);
    }

    /// 沒開指揮、Thread、別的 session、處理過不受信任任務的對話都不能用；多出的參數拒絕
    #[test]
    fn who_can_edit() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = lead();
        let (c, session, id) = host_chat(&f, flow());
        let st = open(&f);
        let good = json!({"action": "change", "flow": id, "rev": rev(&f, &session, ("flow", id)), "reason": "x", "change": {"max_runs": 1}});
        let refused = |session: &str, a: Value| {
            let r = ask(&f, session, a.clone());
            assert!(r["result"].is_null(), "{a}: {r}");
            assert_eq!(st.flow(id).unwrap().unwrap().rev, 1, "{a}");
            r.to_string()
        };
        refused("", good.clone());
        refused("other", good.clone());
        for (key, v) in [
            ("agent", json!("dev")),
            ("approval_id", json!(1)),
            ("loosening", json!(false)),
            ("run", json!(1)),
            ("rev", json!("")),
            ("name", json!("a\nb")),
            ("reason", json!(" ")),
            ("change", json!({"by": "user", "max_runs": 1})),
            ("change", json!({"steps": [{"id": "dev", "agents": ["ghost"]}]})),
            ("change", json!({"steps": [{"id": "dev", "agents": ["../main"]}]})),
            ("change", json!({"edges": []})),
            ("change", json!({})),
            ("action", json!("Change")),
        ] {
            let mut a = good.clone();
            a[key] = v;
            refused(&session, a);
        }
        let set = |sql: &str| st.conn_for_tests().execute(sql, [&c.id]).unwrap();
        set("UPDATE chats SET parent = 'x' WHERE id = ?1");
        assert!(refused(&session, good.clone()).contains("main chat"));
        set("UPDATE chats SET parent = NULL, origin = 'schedule' WHERE id = ?1");
        refused(&session, good.clone());
        set("UPDATE chats SET origin = 'web', untrusted = 1 WHERE id = ?1");
        assert!(refused(&session, good.clone()).contains("untrusted"));
        assert!(!available(&st, &f.cfg, "main", &session));
        end(&f, &c.id);

        let f = fake(WAIT);
        let (c, session, _) = host_chat(&f, flow());
        assert!(
            ask(&f, &session, json!({"action": "read"}))
                .to_string()
                .contains("does not coordinate")
        );
        end(&f, &c.id);
    }

    /// 一律由使用者決定：設定不能改成通知或放行，主對話也不能代核准
    #[test]
    fn only_the_user_can_approve_a_flow_change() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = lead();
        for mode in ["notify", "silent", "allow", "ask"] {
            let mut cfg = f.cfg.clone();
            cfg.permissions.actions.insert(FLOW_EDIT_ACTION.into(), mode.into());
            assert!(cfg.check().is_err(), "{mode}");
        }
        let (c, session, id) = host_chat(&f, flow());
        let ap = pending(&change(&f, &session, ("flow", id), json!({"max_runs": 9})));
        let row = open(&f).approval(ap).unwrap().unwrap();
        let mut all: Vec<String> = crate::permits::APPROVABLE.iter().map(|s| s.to_string()).collect();
        all.push(FLOW_EDIT_ACTION.into());
        assert!(!crate::permits::parent_may_approve(&all, &row));
        end(&f, &c.id);
    }
}

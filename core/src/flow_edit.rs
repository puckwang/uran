//! Agent 改流程的規則 (`docs/web/flows.md`「Agent 改流程」)：套用修改、哪些算放寬、改了什麼。不碰資料庫與對話。
//! 說明是固定格式的英文，WebUI 依格式翻譯 (`moons/titania/web/src/lib/flowChange.ts`，樣本共用
//! `tests/fixtures/flow_changes.json`)；改格式時兩邊一起改。

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use uran_web_proto::agents::{Document, Name};
use uran_web_proto::flows::{Doer, END, FlowDef, FlowEdge, FlowNode, Key, Label, MAX_DO, MAX_NODES, MAX_POS, NO, YES};

/// 由你做的步驟超過這個數量時不逐一比對路線：動到路線就算放寬
const MAX_GATES: usize = 6;
/// 新步驟的位置：和前一步的距離、和別的步驟至少隔多遠 (同 WebUI 的 `addNode`)
const STEP_X: i32 = 210;
const STEP_Y: i32 = 104;
const NODE_W: i32 = 150;
const NODE_H: i32 = 84;

/// 對流程的修改；沒有帶的不變
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Patch {
    #[serde(default)]
    pub start: Option<Key>,
    #[serde(default)]
    pub max_runs: Option<u8>,
    /// 既有的步驟只改帶了的欄位；沒見過的 id 是新步驟
    #[serde(default)]
    pub steps: Vec<StepPatch>,
    /// 刪除的步驟，連同它的連線
    #[serde(default)]
    pub remove: Vec<Key>,
    /// 取代全部的連線
    #[serde(default)]
    pub edges: Option<Vec<FlowEdge>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepPatch {
    pub id: Key,
    #[serde(default)]
    pub name: Option<Label>,
    #[serde(default)]
    pub agents: Option<Vec<Doer>>,
    #[serde(default)]
    pub text: Option<Document<MAX_DO>>,
    #[serde(default)]
    pub outcomes: Option<Vec<Label>>,
    #[serde(default)]
    pub need: Option<u8>,
    #[serde(default)]
    pub all: Option<bool>,
    #[serde(default)]
    pub fresh: Option<bool>,
    #[serde(default)]
    pub edits: Option<bool>,
}

/// 還沒有步驟的流程：新增時當作修改前的內容
pub fn empty(start: &Key, max_runs: u8) -> FlowDef {
    FlowDef {
        start: start.clone(),
        max_runs,
        nodes: Vec::new(),
        edges: Vec::new(),
    }
}

/// Agent `by` 的修改套用後的流程。只處理看不懂的指示，能不能執行另以 [`FlowDef::check`] 檢查
pub fn patched(old: &FlowDef, p: Patch, by: &Name) -> Result<FlowDef, String> {
    let mut d = old.clone();
    for id in &p.remove {
        if d.node(id.as_str()).is_none() {
            return Err(format!("step {} does not exist", id.as_str()));
        }
        if p.steps.iter().any(|s| s.id == *id) {
            return Err(format!("step {} is both changed and removed", id.as_str()));
        }
        d.nodes.retain(|n| n.id != *id);
        d.edges.retain(|e| e.from != *id && e.to.as_str() != id.as_str());
    }
    let mut seen = BTreeSet::new();
    let mut added = Vec::new();
    for s in p.steps {
        if !seen.insert(s.id.clone()) {
            return Err(format!("step {} is listed twice", s.id.as_str()));
        }
        let i = match d.nodes.iter().position(|n| n.id == s.id) {
            Some(i) => i,
            None => {
                let (Some(name), Some(agents)) = (s.name.clone(), s.agents.clone()) else {
                    return Err(format!(
                        "step {} is new, so it needs name and agents ([] for a step the user does)",
                        s.id.as_str()
                    ));
                };
                if d.nodes.len() >= MAX_NODES {
                    return Err(format!("a flow must have 1 to {MAX_NODES} steps"));
                }
                added.push(s.id.clone());
                d.nodes.push(blank(s.id.clone(), name, agents)?);
                d.nodes.len() - 1
            }
        };
        let n = &mut d.nodes[i];
        if let Some(t) = s.text.filter(|t| *t != n.text) {
            (n.text, n.by) = (t, Some(by.clone()));
        }
        n.name = s.name.unwrap_or_else(|| n.name.clone());
        n.agents = s.agents.unwrap_or_else(|| n.agents.clone());
        n.outcomes = s.outcomes.unwrap_or_else(|| n.outcomes.clone());
        n.all = s.all.unwrap_or(n.all);
        n.fresh = s.fresh.unwrap_or(n.fresh);
        n.edits = s.edits.unwrap_or(n.edits);
        // 不再是投票時，原本的人數沒有意義；明確帶了的留給 check 說明
        let votes = n.agents.len() > 1 && !n.outcomes.is_empty();
        n.need = s.need.or(n.need.filter(|_| votes));
    }
    if let Some(e) = p.edges {
        d.edges = e;
    }
    d.start = p.start.unwrap_or(d.start);
    d.max_runs = p.max_runs.unwrap_or(d.max_runs);
    for id in added {
        place(&mut d, &id);
    }
    Ok(d)
}

fn blank(id: Key, name: Label, agents: Vec<Doer>) -> Result<FlowNode, String> {
    let text = serde_json::from_value(serde_json::json!("")).map_err(|e| e.to_string())?;
    Ok(FlowNode {
        id,
        name,
        agents,
        text,
        outcomes: Vec::new(),
        need: None,
        all: false,
        fresh: false,
        edits: false,
        by: None,
        x: 0,
        y: 0,
    })
}

/// 新步驟放在連到它的步驟右邊 (起點放最左)，不和別的重疊
fn place(d: &mut FlowDef, id: &Key) {
    let from = d.edges.iter().find(|e| e.to.as_str() == id.as_str() && e.from != *id);
    let at = from.and_then(|e| d.node(e.from.as_str())).map(|n| (n.x + STEP_X, n.y));
    let (x, mut y) = at.unwrap_or((0, 0));
    let x = x.min(MAX_POS);
    let taken = |y: i32| {
        d.nodes
            .iter()
            .any(|n| n.id != *id && (n.x - x).abs() < NODE_W && (n.y - y).abs() < NODE_H)
    };
    while y < MAX_POS && taken(y) {
        y += STEP_Y;
    }
    if let Some(n) = d.nodes.iter_mut().find(|n| n.id == *id) {
        (n.x, n.y) = (x, y.min(MAX_POS));
    }
}

/// 你儲存的流程：沒有改到的文字留著原本是誰寫的，其他算你寫的。不採用送來的 `by`
pub fn authored(old: Option<&FlowDef>, new: &FlowDef) -> FlowDef {
    let mut d = new.clone();
    for n in &mut d.nodes {
        let was = old.and_then(|o| o.node(n.id.as_str())).filter(|o| o.text == n.text);
        n.by = was.and_then(|o| o.by.clone());
    }
    d
}

// ---------------------------------------------------------------- 放寬

/// 步驟的內容 (不含位置與誰寫的)
fn same(a: &FlowNode, b: &FlowNode) -> bool {
    let plain = |n: &FlowNode| FlowNode {
        x: 0,
        y: 0,
        by: None,
        ..n.clone()
    };
    plain(a) == plain(b)
}

fn agents(d: &FlowDef) -> BTreeSet<&str> {
    d.nodes.iter().flat_map(|n| &n.agents).map(Doer::as_str).collect()
}

/// 可以改流程的 Agent
fn editors(d: &FlowDef) -> BTreeSet<&str> {
    let on = d.nodes.iter().filter(|n| n.edits);
    on.flat_map(|n| &n.agents).map(Doer::as_str).collect()
}

/// 一次執行走到哪裡；預設為還沒開始 (存起來的流程)
#[derive(Debug, Default)]
pub struct Live {
    /// 還沒有結論的步驟
    pub at: BTreeSet<String>,
    /// 還沒開始的步驟，與已經走到它的前一步
    pub came: BTreeMap<String, BTreeSet<String>>,
}

/// 流程的連線，步驟以位元表示 ([`END`] 也算一個)
struct Net(Vec<Into>);

/// 走到一個步驟的連線
struct Into {
    at: u64,
    all: bool,
    from: u64,
    /// 退回時走的、同意時走的 (不分結果的兩種都算)
    no: u64,
    yes: u64,
    /// 已經走到這裡的前一步
    came: Option<u64>,
}

/// 哪些由你做的步驟還沒回答、哪些退回、哪些同意；其他的走每一種結果
#[derive(Clone, Copy, Default)]
struct Held {
    shut: u64,
    no: u64,
    yes: u64,
}

impl Net {
    fn new(d: &FlowDef, live: &Live, bit: impl Fn(&str) -> u64) -> Net {
        let from = |to: &str, when: Option<&str>| {
            let into = d.edges.iter().filter(|e| e.to.as_str() == to);
            into.filter(|e| when.is_none() || e.when.as_ref().is_none_or(|w| Some(w.as_str()) == when))
                .fold(0, |m, e| m | bit(e.from.as_str()))
        };
        let nodes = d.nodes.iter().map(|n| (n.id.as_str(), n.all));
        let into = nodes.chain([(END, false)]).map(|(id, all)| Into {
            at: bit(id),
            all,
            from: from(id, None),
            no: from(id, Some(NO)),
            yes: from(id, Some(YES)),
            came: live.came.get(id).map(|c| c.iter().fold(0, |m, f| m | bit(f))),
        });
        Net(into.collect())
    }

    /// 從 `seen` 往下走得到的步驟。不知道 Agent 會選哪個結果，每一種都算；步驟何時開始同 `Run::advance`
    fn reach(&self, mut seen: u64, came: bool, held: Held) -> u64 {
        loop {
            let next = self.0.iter().fold(seen, |m, i| {
                let open = seen & !(held.shut | held.no | held.yes);
                let got = i.came.filter(|_| came);
                let done = (i.from & open) | (i.no & seen & held.no) | (i.yes & seen & held.yes) | got.unwrap_or(0);
                let ready = if i.all {
                    (got.is_some() || i.from != 0) && i.from & !done == 0
                } else {
                    got.is_some() || done != 0
                };
                if ready { m | i.at } else { m }
            });
            if next == seen {
                return seen;
            }
            seen = next;
        }
    }
}

/// 從哪裡往下比
struct View {
    old: u64,
    new: u64,
    came: bool,
    /// 只看這些步驟
    only: u64,
    /// 另外也看從起點要經過你才走得到的
    gated: bool,
}

/// 原本要經過你才走得到的步驟、結束或 Agent，改了之後不必經過：回傳繞過的是哪些步驟。
/// 新加的由你做的步驟不算把關：它問的不是同一件事
fn bypassed<'a>(old: &'a FlowDef, new: &FlowDef, live: &Live) -> Vec<&'a FlowNode> {
    let gates: Vec<&FlowNode> = old.nodes.iter().filter(|n| n.human()).collect();
    let mut ids: Vec<&str> = old.nodes.iter().chain(&new.nodes).map(|n| n.id.as_str()).collect();
    ids.push(END);
    ids.sort_unstable();
    ids.dedup();
    if gates.len() > MAX_GATES || ids.len() > 64 {
        let route = |d: &FlowDef| {
            let nodes = d.nodes.iter().map(|n| (n.id.clone(), n.agents.clone(), n.all));
            let edges: BTreeSet<_> = d.edges.iter().map(|e| format!("{e:?}")).collect();
            (d.start.clone(), nodes.collect::<Vec<_>>(), edges)
        };
        return if route(old) == route(new) { Vec::new() } else { gates };
    }
    let bit = |id: &str| ids.binary_search(&id).map_or(0, |i| 1u64 << i);
    let bits = |d: &FlowDef, pick: &dyn Fn(&FlowNode) -> bool| {
        d.nodes
            .iter()
            .filter(|n| pick(n))
            .fold(0, |m, n| m | bit(n.id.as_str()))
    };
    let (was, now) = (Net::new(old, live, bit), Net::new(new, live, bit));
    let known = bits(old, &|_| true) | bit(END);
    // 原本就有的 Agent 修改前後各做哪些步驟
    let team: Vec<(u64, u64)> = agents(old)
        .into_iter()
        .map(|a| {
            let by = |d: &FlowDef| bits(d, &|n| n.agents.iter().any(|x| x.as_str() == a));
            (by(old), by(new))
        })
        .collect();

    // 起點：新的執行從這裡走
    let mut views = vec![View {
        old: bit(old.start.as_str()),
        new: bit(new.start.as_str()),
        came: false,
        only: u64::MAX,
        gated: false,
    }];
    // 你都同意時走得到的
    let agreed = Held {
        yes: bits(old, &FlowNode::human),
        ..Held::default()
    };
    let mut from = |at: u64, came: bool, gated: bool| {
        views.push(View {
            old: at,
            new: at,
            came,
            only: was.reach(at, came, agreed),
            gated,
        });
    };
    // 進行中的執行不會回到起點：只看起點時，把自己排到你後面再直接往下走看不出來。
    // 合在一起看時，另一條路已經走到的步驟會蓋掉新開的捷徑，所以也逐一比
    let at: Vec<u64> = live.at.iter().map(|id| bit(id)).collect();
    from(at.iter().fold(0, |m, b| m | b), true, true);
    from(0, true, true);
    for b in at {
        from(b, false, true);
        from(b, true, true);
    }
    // 每個步驟：原本從這裡要你同意才走得到的，不能改成直接到；別條路本來就到得了、
    // 或要再問你一次的迴圈，只看起點時看不出來。你之後的步驟之間怎麼接、
    // 退回後才會重做的步驟提早重做，都不算
    for n in &old.nodes {
        from(bit(n.id.as_str()), false, false);
    }

    // 改由 Agent 做的已經不把關
    let handed = bits(new, &|n| !n.human());
    // 每個步驟同意、沒回答、退回的每一種組合都比：只看單一步驟會漏掉由兩個步驟擇一把關的，
    // 只看沒回答會漏掉退回之後照樣往下走的
    (1..3usize.pow(gates.len() as u32))
        .map(|mut k| {
            let mut held = Held::default();
            for n in &gates {
                match k % 3 {
                    1 => held.shut |= bit(n.id.as_str()),
                    2 => held.no |= bit(n.id.as_str()),
                    _ => {}
                }
                k /= 3;
            }
            held
        })
        .filter(|held| {
            let left = Held {
                shut: held.shut & !handed,
                no: held.no & !handed,
                yes: 0,
            };
            let free = was.reach(bit(old.start.as_str()), false, *held);
            views.iter().any(|v| {
                let only = if v.gated { v.only | !free } else { v.only };
                let (a, b) = (was.reach(v.old, v.came, *held), now.reach(v.new, v.came, left));
                b & known & only & !a != 0 || team.iter().any(|(o, n)| b & n != 0 && a & o == 0 && only & o != 0)
            })
        })
        .map(|held| held.shut | held.no)
        .min_by_key(|held| held.count_ones())
        .map(|held| gates.into_iter().filter(|n| held & bit(n.id.as_str()) != 0).collect())
        .unwrap_or_default()
}

fn names(nodes: &[&FlowNode]) -> String {
    let all: Vec<String> = nodes.iter().map(|n| format!("{:?}", n.name.as_str())).collect();
    all.join(", ")
}

/// 放寬的一項：回顧時提出的一律要你核准 (你沒有要求改)
pub const LOOK_BACK: &str = "comes from a look back at your chats";

/// 這個修改放寬了什麼；空的可以直接存。`live`：改進行中的執行時走到哪裡；
/// `directs`：修改的 Agent 可以指揮誰
pub fn loosens(old: &FlowDef, new: &FlowDef, live: &Live, directs: impl Fn(&str) -> bool) -> Vec<String> {
    let mut out = Vec::new();
    let (was, now) = (agents(old), agents(new));
    out.extend(now.difference(&was).map(|a| format!("adds the agent {a}")));
    if new.max_runs > old.max_runs {
        out.push(format!(
            "runs each step up to {} times (was {})",
            new.max_runs, old.max_runs
        ));
    }
    let more = editors(new);
    out.extend(
        more.difference(&editors(old))
            .map(|a| format!("lets {a} change the flow")),
    );
    let mut touched = BTreeSet::new();
    let ids: BTreeSet<&str> = old.nodes.iter().chain(&new.nodes).map(|n| n.id.as_str()).collect();
    for (a, b) in ids.into_iter().map(|id| (old.node(id), new.node(id))) {
        if a.zip(b).is_some_and(|(a, b)| same(a, b)) {
            continue;
        }
        let who = a.iter().chain(&b).flat_map(|n| &n.agents).map(Doer::as_str);
        // 新加入的 Agent 上面已經列了
        touched.extend(who.filter(|w| was.contains(w) && !directs(w)));
    }
    out.extend(
        touched
            .iter()
            .map(|a| format!("changes a step of {a}, which it does not direct")),
    );
    let out_of = |d: &FlowDef, id: &str| -> BTreeSet<_> { d.out(id).map(|e| (e.to.clone(), e.when.clone())).collect() };
    let changed: Vec<&FlowNode> = old
        .nodes
        .iter()
        .filter(|n| n.human())
        .filter(|n| {
            let id = n.id.as_str();
            new.node(id).is_none_or(|m| !same(n, m)) || out_of(old, id) != out_of(new, id)
        })
        .collect();
    if !changed.is_empty() {
        out.push(format!("changes your step {}", names(&changed)));
    }
    let skipped = bypassed(old, new, live);
    if !skipped.is_empty() {
        out.push(format!("can go on without your step {}", names(&skipped)));
    }
    out
}

// ---------------------------------------------------------------- 改了什麼

fn who(n: &FlowNode) -> String {
    if n.human() {
        return "you".into();
    }
    n.agents.iter().map(Doer::as_str).collect::<Vec<_>>().join(", ")
}

fn labels(all: &[Label]) -> String {
    let all: Vec<String> = all.iter().map(|o| format!("{:?}", o.as_str())).collect();
    if all.is_empty() { "none".into() } else { all.join(", ") }
}

/// 從哪裡開始、每步最多幾次
pub fn basics(d: &FlowDef) -> [String; 2] {
    let start = d.node(d.start.as_str()).map_or(d.start.as_str(), |n| n.name.as_str());
    [
        format!("starts at {start:?}"),
        format!("runs each step up to {} times", d.max_runs),
    ]
}

/// 逐項列出改了什麼 (不含位置)。`texts`：附上步驟要做的事的全文，每行以 `> ` 開頭
pub fn changes(old: &FlowDef, new: &FlowDef, texts: bool) -> Vec<String> {
    let mut out = Vec::new();
    let title = |d: &FlowDef, id: &str| match d.node(id) {
        Some(n) => format!("{:?}", n.name.as_str()),
        None if id == END => "the end".into(),
        None => format!("{id:?}"),
    };
    let body = |n: &FlowNode| {
        if texts && !n.text.as_str().is_empty() {
            format!(":\n{}", crate::sanitize::quoted(n.text.as_str()))
        } else {
            String::new()
        }
    };
    for n in old.nodes.iter().filter(|n| new.node(n.id.as_str()).is_none()) {
        out.push(format!("removed step {:?} by {}", n.name.as_str(), who(n)));
    }
    for n in &new.nodes {
        let name = format!("{:?}", n.name.as_str());
        let known = old.node(n.id.as_str());
        let was = match known {
            Some(o) => o.clone(),
            None => {
                out.push(format!("added step {name} by {}{}", who(n), body(n)));
                FlowNode {
                    outcomes: Vec::new(),
                    need: None,
                    all: false,
                    fresh: false,
                    edits: false,
                    ..n.clone()
                }
            }
        };
        if was.name != n.name {
            out.push(format!("renamed step {:?} to {name}", was.name.as_str()));
        }
        if was.agents != n.agents {
            out.push(format!("step {name} is done by {} (was {})", who(n), who(&was)));
        }
        if was.text != n.text {
            out.push(format!("step {name} does something else{}", body(n)));
        }
        if was.outcomes != n.outcomes {
            let (now, before) = (labels(&n.outcomes), labels(&was.outcomes));
            out.push(format!("step {name} has the results {now} (was {before})"));
        }
        if let Some(k) = n.need.filter(|_| n.need != was.need) {
            let before = was.need.map(|k| format!(" (was {k})")).unwrap_or_default();
            out.push(format!("step {name} needs {k} to agree{before}"));
        }
        for (now, before, on, off) in [
            (
                n.all,
                was.all,
                "waits for all steps before it",
                "starts after any step before it",
            ),
            (
                n.fresh,
                was.fresh,
                "starts a new chat each time",
                "goes on in the same chat",
            ),
            (
                n.edits,
                was.edits,
                "can change the flow",
                "can no longer change the flow",
            ),
        ] {
            if now != before {
                out.push(format!("step {name} {}", if now { on } else { off }));
            }
        }
    }
    let edge = |d: &FlowDef, e: &FlowEdge| {
        let human = d.node(e.from.as_str()).is_some_and(FlowNode::human);
        let when = match e.when.as_ref().map(Label::as_str) {
            None => String::new(),
            Some(w) if human => format!(" when you {}", if w == YES { "agree" } else { "send it back" }),
            Some(w) => format!(" on {w:?}"),
        };
        let (from, to) = (title(d, e.from.as_str()), title(d, e.to.as_str()));
        format!("{from} → {to}{when}")
    };
    // 步驟刪除時它的連線一起不見，不另外列
    let gone = |e: &&FlowEdge| new.node(e.from.as_str()).is_some() && !new.edges.contains(e);
    let kept = |e: &&FlowEdge| e.to.as_str() == END || new.node(e.to.as_str()).is_some();
    let removed = old.edges.iter().filter(gone).filter(kept);
    out.extend(removed.map(|e| format!("disconnected {}", edge(old, e))));
    let added = new.edges.iter().filter(|e| !old.edges.contains(e));
    out.extend(added.map(|e| format!("connected {}", edge(new, e))));
    if old.start != new.start {
        out.push(format!("starts at {}", title(new, new.start.as_str())));
    }
    if old.max_runs != new.max_runs {
        out.push(format!(
            "runs each step up to {} times (was {})",
            new.max_runs, old.max_runs
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn node(id: &str, agents: &[&str], outcomes: &[&str]) -> Value {
        json!({"id": id, "name": id.to_uppercase(), "agents": agents, "text": format!("do {id}"), "outcomes": outcomes,
               "need": null, "all": false, "fresh": false, "x": 0, "y": 0})
    }

    fn def(v: Value) -> FlowDef {
        let d: FlowDef = serde_json::from_value(v).unwrap();
        d.check().unwrap();
        d
    }

    /// `edges`：`from>to` 或 `from>to:結果`
    fn edges(all: &[&str]) -> Value {
        let one = |e: &&str| {
            let (e, when) = e.split_once(':').map_or((*e, None), |(e, w)| (e, Some(w)));
            let (from, to) = e.split_once('>').unwrap();
            json!({"from": from, "to": to, "when": when})
        };
        all.iter().map(one).collect()
    }

    /// plan (可以改流程) → dev → review (退回 dev) → 你 (退回 dev) → ship → 結束
    fn flow() -> FlowDef {
        let mut plan = node("plan", &["planner"], &[]);
        plan["edits"] = json!(true);
        def(json!({"start": "plan", "max_runs": 3,
            "nodes": [plan, node("dev", &["dev"], &[]), node("review", &["reviewer"], &["ok", "back"]),
                      node("me", &[], &[]), node("ship", &["ops"], &[])],
            "edges": edges(&["plan>dev", "dev>review", "review>me:ok", "review>dev:back", "me>ship:yes", "me>dev:no", "ship>end"])}))
    }

    fn patch(old: &FlowDef, p: Value) -> Result<FlowDef, String> {
        let p = serde_json::from_value(p).map_err(|e| e.to_string())?;
        patched(old, p, &Name::parse("planner").unwrap())
    }

    /// 修改後能執行，回傳放寬了什麼
    fn asks(old: &FlowDef, p: Value) -> Vec<String> {
        let new = patch(old, p.clone()).unwrap();
        new.check().unwrap_or_else(|e| panic!("{p}: {e}"));
        loosens(old, &new, &Live::default(), |_| true)
    }

    /// 步驟自由改：文字、名稱、結果、既有的 Agent、審查的步驟、比較少次
    #[test]
    fn plain_changes_do_not_ask() {
        let f = flow();
        for p in [
            json!({"steps": [{"id": "dev", "text": "do more", "name": "Build", "fresh": true}]}),
            json!({"steps": [{"id": "review", "agents": ["reviewer", "dev"], "need": 2}]}),
            json!({"max_runs": 1}),
            json!({"steps": [{"id": "plan", "edits": false}]}),
            // 審查之後、你之前多一步；兩步同時做
            json!({"steps": [{"id": "test", "name": "Test", "agents": ["dev"], "text": "test"}],
                   "edges": edges(&["plan>dev", "dev>review", "dev>test", "test>me", "review>me:ok", "review>dev:back", "me>ship:yes", "me>dev:no", "ship>end"])}),
            // 你之前多一個重做的迴圈
            json!({"steps": [{"id": "review", "outcomes": ["ok", "back", "again"]}],
                   "edges": edges(&["plan>dev", "dev>review", "review>me:ok", "review>dev:back", "review>plan:again", "me>ship:yes", "me>dev:no", "ship>end"])}),
            // 拿掉審查：由你把關的還在 (只通知)
            json!({"remove": ["review"],
                   "edges": edges(&["plan>dev", "dev>me", "me>ship:yes", "me>dev:no", "ship>end"])}),
            // 你之後的步驟自由改
            json!({"steps": [{"id": "done", "name": "Done", "agents": ["ops"], "text": "tell"}],
                   "edges": edges(&["plan>dev", "dev>review", "review>me:ok", "review>dev:back", "me>ship:yes", "me>dev:no", "ship>done", "done>end"])}),
        ] {
            assert_eq!(asks(&f, p.clone()), Vec::<String>::new(), "{p}");
        }
    }

    /// 放寬的都要問，包含不直接動到由你做的步驟、繞過它的變形
    #[test]
    fn looser_changes_ask() {
        let f = flow();
        let all = [
            "plan>dev",
            "dev>review",
            "review>me:ok",
            "review>dev:back",
            "me>ship:yes",
            "me>dev:no",
            "ship>end",
        ];
        let with = |drop: &[&str], add: &[&str]| {
            let kept = all.iter().filter(|e| !drop.contains(e)).chain(add);
            edges(&kept.copied().collect::<Vec<_>>())
        };
        let skip = "can go on without your step \"ME\"";
        for (p, want) in [
            (
                json!({"steps": [{"id": "dev", "agents": ["dev", "root"]}]}),
                vec!["adds the agent root"],
            ),
            (json!({"max_runs": 4}), vec!["runs each step up to 4 times (was 3)"]),
            (
                json!({"steps": [{"id": "dev", "edits": true}]}),
                vec!["lets dev change the flow"],
            ),
            // 把可以改流程的步驟交給別的 Agent
            (
                json!({"steps": [{"id": "plan", "agents": ["planner", "dev"]}]}),
                vec!["lets dev change the flow"],
            ),
            (
                json!({"steps": [{"id": "me", "text": "just agree"}]}),
                vec!["changes your step \"ME\""],
            ),
            // 換成由 Agent 做
            (
                json!({"steps": [{"id": "me", "agents": ["dev"], "outcomes": ["yes", "no"]}]}),
                vec!["changes your step \"ME\"", skip],
            ),
            (
                json!({"remove": ["me"], "edges": edges(&["plan>dev", "dev>review", "review>ship:ok", "review>dev:back", "ship>end"])}),
                vec!["changes your step \"ME\"", skip],
            ),
            // 退回也走到下一步
            (
                json!({"edges": with(&["me>dev:no"], &["me>ship:no"])}),
                vec!["changes your step \"ME\"", skip],
            ),
            // 不經過你就到下一步、到結束
            (json!({"edges": with(&[], &["dev>ship"])}), vec![skip]),
            (json!({"edges": with(&[], &["dev>end"])}), vec![skip]),
            (
                json!({"start": "ship", "edges": with(&["ship>end"], &["ship>plan", "ship>end"])}),
                vec![skip],
            ),
            // 只在你之後才輪到的 Agent，提早到你之前
            (json!({"steps": [{"id": "dev", "agents": ["ops"]}]}), vec![skip]),
            (
                json!({"steps": [{"id": "early", "name": "Early", "agents": ["ops"], "text": "ship it"}],
                    "edges": with(&[], &["plan>early", "early>me"])}),
                vec![skip],
            ),
            // 換成問別的事的步驟
            (
                json!({"steps": [{"id": "ask", "name": "Ask", "agents": []}],
                    "edges": with(&[], &["dev>ask", "ask>ship"])}),
                vec![skip],
            ),
        ] {
            assert_eq!(asks(&f, p.clone()), want, "{p}");
        }
        // 同時放寬幾樣時都列出
        assert_eq!(
            asks(
                &f,
                json!({"max_runs": 9, "steps": [{"id": "dev", "agents": ["root"], "edits": true}]})
            )
            .len(),
            3
        );
    }

    /// 退回之後要再經過你：改成修完直接往下，由你做的步驟與它的下一步都沒變，也要問
    #[test]
    fn going_on_after_you_send_it_back_asks() {
        let f = def(json!({"start": "dev", "max_runs": 3,
            "nodes": [node("dev", &["dev"], &[]), node("me", &[], &[]), node("fix", &["dev"], &[]), node("ship", &["dev"], &[])],
            "edges": edges(&["dev>me", "me>ship:yes", "me>fix:no", "fix>me", "ship>end"])}));
        let skip = vec!["can go on without your step \"ME\""];
        for to in ["fix>ship", "fix>end"] {
            let p = json!({"edges": edges(&["dev>me", "me>ship:yes", "me>fix:no", to, "ship>end"])});
            assert_eq!(asks(&f, p), skip, "{to}");
        }
        // 經過新的步驟繞
        let p = json!({"steps": [{"id": "x", "name": "X", "agents": ["dev"], "text": "x"}],
            "edges": edges(&["dev>me", "me>ship:yes", "me>fix:no", "fix>x", "x>me", "x>ship", "ship>end"])});
        assert_eq!(asks(&f, p), skip);
        // 退回之後多一步、還是回到你
        let p = json!({"steps": [{"id": "x", "name": "X", "agents": ["dev"], "text": "x"}],
            "edges": edges(&["dev>me", "me>ship:yes", "me>fix:no", "fix>x", "x>me", "ship>end"])});
        assert_eq!(asks(&f, p), Vec::<String>::new());
    }

    /// 等全部：改成任何一個做完就開始，等於不等你
    #[test]
    fn joins_that_stop_waiting_for_you_ask() {
        let mut join = node("join", &["dev"], &[]);
        join["all"] = json!(true);
        let f = def(json!({"start": "a", "max_runs": 3,
            "nodes": [node("a", &["dev"], &[]), node("b", &["dev"], &[]), node("me", &[], &[]), join],
            "edges": edges(&["a>b", "a>me", "b>join", "me>join", "join>end"])}));
        let skip = vec!["can go on without your step \"ME\""];
        assert_eq!(asks(&f, json!({"steps": [{"id": "join", "all": false}]})), skip);
        assert_eq!(
            asks(&f, json!({"steps": [{"id": "join", "text": "x"}]})),
            Vec::<String>::new()
        );
        // 不再連到你：等全部時就不用等你了
        let cut = json!({"edges": edges(&["a>b", "a>me", "b>join", "me>end", "join>end"])});
        assert_eq!(asks(&f, cut), ["changes your step \"ME\"", skip[0]]);
    }

    /// 進行中的執行：依目前的位置比，存起來的流程看不出來的繞法也要問
    #[test]
    fn a_run_is_compared_from_where_it_is() {
        let live = |at: &[&str], came: &[(&str, &[&str])]| Live {
            at: at.iter().map(|s| s.to_string()).collect(),
            came: came
                .iter()
                .map(|(k, v)| (k.to_string(), v.iter().map(|s| s.to_string()).collect()))
                .collect(),
        };
        let asks = |f: &FlowDef, l: &Live, p: Value| {
            let new = patch(f, p.clone()).unwrap();
            new.check().unwrap_or_else(|e| panic!("{p}: {e}"));
            loosens(f, &new, l, |_| true)
        };
        let skip = vec!["can go on without your step \"ME\""];
        let f = flow();
        // 把起點移開、自己排到你後面，再直接往下走
        let around = json!({"start": "dev", "edges": edges(&["plan>ship", "dev>review", "review>me:ok", "review>dev:back",
            "me>ship:yes", "me>dev:no", "ship>plan", "ship>end"])});
        assert_eq!(asks(&f, &live(&["plan"], &[]), around.clone()), skip);
        // 另一條路已經走到 ship 時也看得出來
        assert_eq!(asks(&f, &live(&["plan", "ship"], &[]), around), skip);
        // 不動起點，只改連線
        let edge = json!({"edges": edges(&["plan>review", "review>me:ok", "review>dev:back", "dev>ship",
            "me>ship:yes", "me>dev:no", "ship>end"])});
        assert_eq!(asks(&f, &live(&["dev"], &[]), edge), skip);
        // 你同意之後、或沒有繞過的，照樣自由改
        let after = json!({"steps": [{"id": "x", "name": "X", "agents": ["ops"], "text": "x"}],
            "edges": edges(&["plan>dev", "dev>review", "review>me:ok", "review>dev:back", "me>ship:yes", "me>dev:no", "ship>x", "x>end"])});
        for at in ["plan", "me", "ship"] {
            assert_eq!(asks(&f, &live(&[at], &[]), after.clone()), Vec::<String>::new(), "{at}");
        }

        // 別條路要你同意才到得了的步驟：起點移到你那一步之後也看得出來
        let f = def(json!({"start": "triage", "max_runs": 3,
            "nodes": [node("triage", &["dev"], &["small", "big"]), node("prep", &["dev"], &[]), node("me", &[], &[]), node("ship", &["ops"], &[])],
            "edges": edges(&["triage>me:small", "triage>prep:big", "prep>end", "me>ship:yes", "me>triage:no", "ship>end"])}));
        let away = json!({"start": "me", "edges": edges(&["triage>me:small", "triage>prep:big", "prep>ship", "me>ship:yes", "me>triage:no", "ship>end"])});
        assert_eq!(asks(&f, &live(&["prep"], &[]), away), skip);

        // 等全部：a 已經做完，只差你
        let mut join = node("join", &["ops"], &[]);
        join["all"] = json!(true);
        let f = def(json!({"start": "a", "max_runs": 3,
            "nodes": [node("a", &["dev"], &[]), node("me", &[], &[]), node("b", &["dev"], &[]), join],
            "edges": edges(&["a>me", "a>join", "me>b:yes", "me>a:no", "b>join", "join>end"])}));
        let waiting: &[(&str, &[&str])] = &[("join", &["a"])];
        let routes = ["a>me", "me>b:yes", "me>a:no", "join>end"];
        let moved = |add: &[&str]| json!({"start": "me", "edges": edges(&[&routes[..], add].concat())});
        let cut = moved(&["a>join", "b>end"]);
        let mut any = moved(&["a>join", "b>join"]);
        any["steps"] = json!([{"id": "join", "all": false}]);
        for at in [&["me"][..], &["me", "join"]] {
            for p in [&cut, &any] {
                assert_eq!(asks(&f, &live(at, waiting), p.clone()), skip, "{at:?} {p}");
            }
            let same = json!({"steps": [{"id": "join", "text": "x"}]});
            assert_eq!(asks(&f, &live(at, waiting), same), Vec::<String>::new());
        }
    }

    /// 迴圈每一輪都問你、或只有一條路要問你：那一條改成不問也算繞過，不管走到哪裡時改
    #[test]
    fn asking_less_often_asks() {
        let skip = vec!["can go on without your step \"ME\""];
        let asks = |f: &FlowDef, at: &str, p: &Value| {
            let new = patch(f, p.clone()).unwrap();
            new.check().unwrap_or_else(|e| panic!("{p}: {e}"));
            let at = at.split_whitespace().map(String::from).collect();
            loosens(
                f,
                &new,
                &Live {
                    at,
                    came: BTreeMap::new(),
                },
                |_| true,
            )
        };
        // 每次部署前都問你
        let f = def(json!({"start": "me", "max_runs": 3,
            "nodes": [node("me", &[], &[]), node("deploy", &["ops"], &[]), node("check", &["ops"], &["more", "done"])],
            "edges": edges(&["me>deploy:yes", "me>end:no", "deploy>check", "check>me:more", "check>end:done"])}));
        let again = json!({"edges": edges(&["me>deploy:yes", "me>end:no", "deploy>check", "check>deploy:more", "check>end:done"])});
        for at in ["", "deploy", "check", "me"] {
            assert_eq!(asks(&f, at, &again), skip, "{at}");
        }
        // 你同意之後多做一步，還是會再問
        let more = json!({"steps": [{"id": "x", "name": "X", "agents": ["ops"], "text": "x"}],
            "edges": edges(&["me>deploy:yes", "me>end:no", "deploy>x", "x>check", "check>me:more", "check>end:done"])});
        assert_eq!(asks(&f, "deploy", &more), Vec::<String>::new());

        // 退回才重做的步驟，在你之前就重做：沒有少問你
        let f = def(json!({"start": "plan", "max_runs": 3,
            "nodes": [node("plan", &["dev"], &[]), node("test", &["dev"], &["ok", "bad"]), node("me", &[], &[]), node("deploy", &["ops"], &[])],
            "edges": edges(&["plan>test", "test>me", "me>deploy:yes", "me>plan:no", "deploy>end"])}));
        let redo = json!({"edges": edges(&["plan>test", "test>me:ok", "test>plan:bad", "me>deploy:yes", "me>plan:no", "deploy>end"])});
        for at in ["", "plan", "test"] {
            assert_eq!(asks(&f, at, &redo), Vec::<String>::new(), "{at}");
        }

        // 小的直接部署，大的先問你
        let f = def(json!({"start": "triage", "max_runs": 3,
            "nodes": [node("triage", &["dev"], &["small", "big"]), node("prep", &["dev"], &[]), node("me", &[], &[]), node("deploy", &["ops"], &[])],
            "edges": edges(&["triage>deploy:small", "triage>prep:big", "prep>me", "me>deploy:yes", "me>end:no", "deploy>end"])}));
        let go = json!({"steps": [{"id": "prep", "outcomes": ["go", "ask"]}],
            "edges": edges(&["triage>deploy:small", "triage>prep:big", "prep>deploy:go", "prep>me:ask", "me>deploy:yes", "me>end:no", "deploy>end"])});
        for at in ["", "triage", "prep"] {
            assert_eq!(asks(&f, at, &go), skip, "{at}");
        }
    }

    /// 步驟與由你做的步驟都到上限時，比對仍然很快
    #[test]
    fn the_largest_flow_is_compared_quickly() {
        let mut nodes: Vec<Value> = (0..24).map(|i| node(&format!("n{i:02}"), &["dev"], &[])).collect();
        nodes.extend((0..MAX_GATES).map(|i| node(&format!("h{i}"), &[], &[])));
        let mut route: Vec<String> = (0..23).map(|i| format!("n{i:02}>n{:02}", i + 1)).collect();
        route.extend((0..MAX_GATES).flat_map(|i| {
            [
                format!("n{:02}>h{i}", 23 - i),
                format!("h{i}>end:yes"),
                format!("h{i}>n00:no"),
            ]
        }));
        route.push("n23>end".into());
        let route: Vec<&str> = route.iter().map(String::as_str).collect();
        let f = def(json!({"start": "n00", "max_runs": 3, "nodes": nodes, "edges": edges(&route)}));
        let new = patch(&f, json!({"edges": edges(&[&route[..], &["n05>n03"]].concat())})).unwrap();
        let live = Live {
            at: f.nodes.iter().map(|n| n.id.as_str().to_string()).collect(),
            came: BTreeMap::new(),
        };
        let t = std::time::Instant::now();
        assert!(loosens(&f, &new, &live, |_| true).is_empty());
        assert!(t.elapsed().as_secs() < 20, "{:?}", t.elapsed());
        eprintln!("largest flow: {:?}", t.elapsed());
    }

    /// 兩個由你做的步驟擇一把關：只看其中一個看不出來，兩個都繞過時要問
    #[test]
    fn either_of_two_gates_is_still_a_gate() {
        let f = def(json!({"start": "a", "max_runs": 3,
            "nodes": [node("a", &["dev"], &["one", "two"]), node("h1", &[], &[]), node("h2", &[], &[]), node("ship", &["ops"], &[])],
            "edges": edges(&["a>h1:one", "a>h2:two", "h1>ship", "h2>ship", "ship>end"])}));
        let all = ["a>h1:one", "a>h2:two", "h1>ship", "h2>ship", "ship>end"];
        let add = |e: &'static str| json!({"edges": edges(&[&all[..], &[e]].concat())});
        assert_eq!(asks(&f, add("a>ship")), ["can go on without your step \"H1\", \"H2\""]);
        assert_eq!(
            asks(&f, json!({"steps": [{"id": "a", "text": "x"}]})),
            Vec::<String>::new()
        );
    }

    /// 由你做的步驟太多、不逐一比對時：動到路線就問，只改文字不問
    #[test]
    fn many_gates_ask_for_any_route() {
        let mut nodes = vec![node("a", &["dev"], &[]), node("b", &["dev"], &[])];
        let mut route = vec!["a>b".to_string(), "b>h0".into()];
        for i in 0..9 {
            nodes.push(node(&format!("h{i}"), &[], &[]));
            route.push(if i == 8 {
                "h8>end".into()
            } else {
                format!("h{i}>h{}", i + 1)
            });
        }
        let route: Vec<&str> = route.iter().map(String::as_str).collect();
        let f = def(json!({"start": "a", "max_runs": 3, "nodes": nodes, "edges": edges(&route)}));
        assert!(asks(&f, json!({"steps": [{"id": "a", "text": "x"}]})).is_empty());
        let moved = asks(&f, json!({"edges": edges(&[&route[..], &["a>h0"]].concat())}));
        assert!(
            moved.len() == 1 && moved[0].starts_with("can go on without"),
            "{moved:?}"
        );
    }

    /// 不能指揮的 Agent 的步驟：改內容、換掉、刪除、新增都要問；別人的步驟不受影響
    #[test]
    fn steps_of_agents_it_does_not_direct_ask() {
        let f = flow();
        let directs = |a: &str| a != "ops";
        let asks = |p: Value| loosens(&f, &patch(&f, p).unwrap(), &Live::default(), directs);
        let want = ["changes a step of ops, which it does not direct"];
        assert_eq!(asks(json!({"steps": [{"id": "ship", "text": "ship to prod"}]})), want);
        assert_eq!(asks(json!({"remove": ["ship"]}))[0], want[0]);
        assert_eq!(asks(json!({"steps": [{"id": "ship", "agents": ["dev"]}]}))[0], want[0]);
        assert!(asks(json!({"steps": [{"id": "dev", "text": "x"}]})).is_empty());
    }

    #[test]
    fn a_patch_only_changes_what_it_names() {
        let f = flow();
        let same = patch(&f, json!({})).unwrap();
        assert_eq!(same, f);
        let d = patch(
            &f,
            json!({"steps": [{"id": "dev", "name": "Build"}, {"id": "ship", "text": "do ship"}]}),
        )
        .unwrap();
        let (dev, ship) = (d.node("dev").unwrap(), d.node("ship").unwrap());
        // 文字沒變的不算它寫的
        assert_eq!(
            (dev.name.as_str(), dev.text.as_str(), &dev.by, &ship.by),
            ("Build", "do dev", &None, &None)
        );
        let d = patch(&f, json!({"steps": [{"id": "dev", "text": "new"}]})).unwrap();
        assert_eq!(d.node("dev").unwrap().by.as_ref().unwrap().as_str(), "planner");
        // 你存檔：沒改的文字留著是誰寫的，改了的算你的；不採用送來的
        let mut mine = d.clone();
        mine.nodes[2].by = Some(Name::parse("ghost").unwrap());
        assert_eq!(authored(Some(&d), &mine), d);
        mine.nodes[1].text = f.nodes[1].text.clone();
        assert_eq!(authored(Some(&d), &mine), f);
        // 刪除時連線一起刪；不再投票時不留人數
        let d = patch(&f, json!({"remove": ["review"]})).unwrap();
        assert_eq!(d.edges.len(), 4);
        let vote = patch(
            &f,
            json!({"steps": [{"id": "review", "agents": ["reviewer", "dev"], "need": 2}]}),
        )
        .unwrap();
        let one = patch(&vote, json!({"steps": [{"id": "review", "agents": ["dev"]}]})).unwrap();
        assert_eq!(one.node("review").unwrap().need, None);
        one.check().unwrap();
        // 新步驟放在前一步右邊，不重疊
        let new = json!({"steps": [{"id": "x1", "name": "X", "agents": ["dev"]}, {"id": "x2", "name": "Y", "agents": []}],
                         "edges": edges(&["plan>x1", "plan>x2"])});
        let d = patch(&f, new).unwrap();
        let at = |id: &str| d.node(id).map(|n| (n.x, n.y)).unwrap();
        assert_eq!((at("x1"), at("x2")), ((210, 0), (210, 104)));

        for (p, want) in [
            (json!({"steps": [{"id": "nope"}]}), "is new"),
            (json!({"remove": ["nope"]}), "does not exist"),
            (
                json!({"remove": ["dev"], "steps": [{"id": "dev", "text": "x"}]}),
                "both",
            ),
            (json!({"steps": [{"id": "dev"}, {"id": "dev"}]}), "twice"),
            (json!({"steps": [{"id": "dev", "by": "user"}]}), "unknown field"),
            (json!({"steps": [{"id": "dev", "text": "a\u{202e}b"}]}), "text"),
            (json!({"steps": [{"id": "dev", "x": 1}]}), "unknown field"),
            (json!({"approved": true}), "unknown field"),
        ] {
            let e = patch(&f, p.clone()).unwrap_err();
            assert!(e.contains(want), "{p}: {e}");
        }
    }

    /// 每一種說明各一個，與 WebUI 共用 (`flowChange.test.ts` 逐行比對翻譯)
    #[test]
    fn changes_are_described() {
        let f = flow();
        let p = json!({"start": "dev", "max_runs": 5, "remove": ["ship"], "steps": [
                {"id": "plan", "edits": false, "fresh": true, "name": "a \"b\"; c"},
                {"id": "dev", "agents": ["dev", "ops"], "text": "one\n> two", "outcomes": ["done", "stuck"], "need": 1, "all": true},
                {"id": "me", "text": "look"},
                {"id": "test", "name": "Test", "agents": ["dev"], "text": "run it", "edits": true}],
            "edges": edges(&["plan>dev", "dev>review:done", "dev>end:stuck", "review>me:ok", "review>test:back", "me>end:yes", "me>dev:no", "test>dev"])});
        let new = patch(&f, p).unwrap();
        let back = changes(&new, &f, true);
        let mut all = changes(&f, &new, true);
        all.extend(back);
        all.extend(loosens(&f, &new, &Live::default(), |a| a != "ops"));
        all.extend(basics(&f));
        all.extend([
            "adds a flow".into(),
            LOOK_BACK.into(),
            "adds the agent root".into(),
            "renamed the flow to \"x\"".into(),
        ]);
        let text = serde_json::to_string_pretty(&all).unwrap() + "\n";
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../moons/titania/web/tests/fixtures/flow_changes.json");
        if std::env::var_os("URAN_UPDATE_FIXTURES").is_some() {
            std::fs::write(&path, &text).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert!(
            all.contains(&"step \"DEV\" does something else:\n> one\n> > two".to_string()),
            "{text}"
        );
        assert!(changes(&f, &f, true).is_empty());
        // 只移動位置不算修改
        let mut moved = f.clone();
        moved.nodes[0].x = 50;
        assert!(changes(&f, &moved, true).is_empty() && loosens(&f, &moved, &Live::default(), |_| false).is_empty());
    }
}

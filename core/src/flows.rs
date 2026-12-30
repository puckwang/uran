//! 流程的執行 (`docs/web/flows.md`)：狀態與規則 ([`Run`]，不碰資料庫與對話)，以及資料表 (是 [`Store`] 的子模組)。
//! 開始回合與結算在 `commands/flows.rs`。

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uran_web_proto::agents::Name;
use uran_web_proto::flows::{FlowDef, FlowNode, Label, NO, To, YES};

use super::Store;
use crate::error::{Error, Result};
use crate::time;

/// 存起來的流程上限
pub const MAX_FLOWS: usize = 100;
/// 每個流程保留最近幾版 (含目前的)；你存的最後一版另外保留
const KEEP_VERSIONS: i64 = 20;
/// 還沒結束的執行上限
pub const MAX_OPEN_RUNS: usize = 50;
/// 結束的執行保留幾次
const KEEP_RUNS: usize = 200;
/// 一次執行最多做幾步 (使用者放行的不限)
pub const MAX_STEPS: usize = 50;

// ---------------------------------------------------------------- 規則

/// 一次執行
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub def: FlowDef,
    pub steps: Vec<Step>,
    /// 走到、還沒開始的步驟：步驟 → (來源步驟 → 它做完的那一步)
    pub arrived: BTreeMap<String, BTreeMap<String, usize>>,
    /// 走到結束的步驟
    pub ended: Vec<String>,
    pub stopped: bool,
    /// 交給過哪些主機 (信箱的代號)：執行結束時請它們封存對話
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub peers: BTreeSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepState {
    Run,
    /// 等使用者
    Wait,
    /// 到次數上限，還沒開始
    Limit,
    Failed,
    Done,
    /// 使用者跳過
    Left,
}

impl StepState {
    pub fn as_str(self) -> &'static str {
        match self {
            StepState::Run => "run",
            StepState::Wait => "wait",
            StepState::Limit => "limit",
            StepState::Failed => "failed",
            StepState::Done => "done",
            StepState::Left => "left",
        }
    }

    /// 還沒有結論：同一個步驟不會再開始
    fn open(self) -> bool {
        !matches!(self, StepState::Done | StepState::Left)
    }
}

/// 走過的一步
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub node: String,
    pub nth: u32,
    pub state: StepState,
    /// 從哪幾步來 ([`Run::steps`] 的位置)
    pub from: Vec<usize>,
    pub seats: Vec<Seat>,
    pub outcome: Option<String>,
    pub note: String,
    pub started_ms: i64,
    pub ended_ms: Option<i64>,
}

/// 還沒開始的回合要說什麼
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Todo {
    First,
    /// 上一個回合沒有做完
    Again,
    /// 沒有交出結果：提醒
    Nudge,
}

/// 一個 Agent 在一步裡做的
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seat {
    pub agent: String,
    pub chat: Option<String>,
    /// 還沒開始的回合；開始後為 None
    pub todo: Option<Todo>,
    pub nudged: bool,
    /// daemon 重啟後重做過
    pub retried: bool,
    /// 交出的結果；回合結束後才算數 (`done`)
    pub given: bool,
    pub outcome: Option<String>,
    pub text: String,
    pub done: bool,
    pub error: Option<String>,
    /// 交給其他主機的這個回合；`chat` 是那台的對話
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub far: Option<Far>,
}

/// 交給其他主機的一個回合
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Far {
    /// 編號：那台的回報依它對上，換過回合的不算
    pub n: String,
    pub peer: String,
    /// 對話在那台的狀態
    pub state: Option<String>,
}

/// 按了停止：要停的對話、要停的其他主機的回合
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Halt {
    pub chats: Vec<String>,
    pub far: Vec<Far>,
}

impl Seat {
    fn new(agent: &str) -> Seat {
        Seat {
            agent: agent.into(),
            chat: None,
            todo: Some(Todo::First),
            nudged: false,
            retried: false,
            given: false,
            outcome: None,
            text: String::new(),
            done: false,
            error: None,
            far: None,
        }
    }

    /// 回合進行中 (或等核准、配額)
    pub fn going(&self) -> bool {
        self.todo.is_none() && !self.done && self.error.is_none()
    }

    fn settled(&self) -> bool {
        self.done || self.error.is_some()
    }

    /// 從頭再做
    fn again(&mut self) {
        let todo = if self.chat.is_some() { Todo::Again } else { Todo::First };
        *self = Seat {
            chat: self.chat.take(),
            todo: Some(todo),
            retried: self.retried,
            ..Seat::new(&self.agent)
        };
    }
}

/// 執行的狀態 (`flow_runs.status`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Running,
    Waiting,
    Limit,
    Failed,
    Stuck,
    Done,
    Stopped,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Running => "running",
            Status::Waiting => "waiting",
            Status::Limit => "limit",
            Status::Failed => "failed",
            Status::Stuck => "stuck",
            Status::Done => "done",
            Status::Stopped => "stopped",
        }
    }
}

/// 位置：第幾步、第幾個 Agent
pub type At = (usize, usize);

impl Run {
    pub fn new(def: FlowDef, now: i64) -> Run {
        let mut r = Run {
            def,
            steps: Vec::new(),
            arrived: BTreeMap::new(),
            ended: Vec::new(),
            stopped: false,
            peers: BTreeSet::new(),
        };
        let start = r.def.start.as_str().to_string();
        r.open(&start, Vec::new(), false, now);
        r
    }

    pub fn status(&self) -> Status {
        let any = |s| self.steps.iter().any(|x| x.state == s);
        if self.stopped {
            Status::Stopped
        } else if any(StepState::Wait) {
            Status::Waiting
        } else if any(StepState::Run) {
            Status::Running
        } else if any(StepState::Limit) {
            Status::Limit
        } else if any(StepState::Failed) {
            Status::Failed
        } else if self.ended.is_empty() {
            Status::Stuck
        } else {
            Status::Done
        }
    }

    pub fn node(&self, id: &str) -> Option<&FlowNode> {
        self.def.node(id)
    }

    /// 步驟目前還沒有結論的那一步
    fn open_step(&self, node: &str) -> Option<usize> {
        self.steps.iter().rposition(|s| s.node == node && s.state.open())
    }

    /// 真的做了 (不是停在上限) 的步驟
    fn ran(s: &Step) -> bool {
        s.state == StepState::Wait || !s.seats.is_empty() || s.outcome.is_some()
    }

    /// 開始一步；次數用完時停在上限 (`free`：使用者放行，不看上限)
    fn open(&mut self, node: &str, from: Vec<usize>, free: bool, now: i64) {
        let nth = 1 + self.steps.iter().filter(|s| s.node == node && Self::ran(s)).count();
        let total = self.steps.iter().filter(|s| Self::ran(s)).count();
        let over = !free && (nth > usize::from(self.def.max_runs) || total >= MAX_STEPS);
        self.steps.push(Step {
            node: node.into(),
            nth: nth as u32,
            state: StepState::Limit,
            from,
            seats: Vec::new(),
            outcome: None,
            note: String::new(),
            started_ms: now,
            ended_ms: None,
        });
        if !over {
            self.begin(self.steps.len() - 1, now);
        }
    }

    fn begin(&mut self, i: usize, now: i64) {
        let Some(n) = self.def.node(&self.steps[i].node) else {
            return;
        };
        let (human, seats) = (n.human(), n.agents.iter().map(|a| Seat::new(a.as_str())).collect());
        let s = &mut self.steps[i];
        s.state = if human { StepState::Wait } else { StepState::Run };
        s.seats = seats;
        s.started_ms = now;
    }

    /// 一步做完：依結果走到下一步
    fn finish(&mut self, i: usize, outcome: Option<String>, now: i64) {
        let s = &mut self.steps[i];
        s.state = StepState::Done;
        s.outcome = outcome;
        s.ended_ms = Some(now);
        let node = s.node.clone();
        let picked = s.outcome.as_deref();
        let to: Vec<To> = self
            .def
            .out(&node)
            .filter(|e| e.when.as_ref().is_none_or(|w| Some(w.as_str()) == picked))
            .map(|e| e.to.clone())
            .collect();
        for t in to {
            match t {
                To::End => self.ended.push(node.clone()),
                To::Node(k) => {
                    self.arrived
                        .entry(k.as_str().into())
                        .or_default()
                        .insert(node.clone(), i);
                }
            }
        }
        self.advance(now);
    }

    /// 開始所有等到了的步驟；同一個步驟還沒有結論時先等著
    fn advance(&mut self, now: i64) {
        let ready: Vec<String> = self
            .arrived
            .iter()
            .filter(|(node, got)| {
                self.open_step(node).is_none()
                    && self.def.node(node).is_some_and(|n| {
                        !n.all
                            || self
                                .def
                                .edges
                                .iter()
                                .filter(|e| e.to.as_str() == node.as_str())
                                .all(|e| got.contains_key(e.from.as_str()))
                    })
            })
            .map(|(node, _)| node.clone())
            .collect();
        for node in ready {
            let from = self.arrived.remove(&node).unwrap_or_default();
            let mut from: Vec<usize> = from.into_values().collect();
            from.sort_unstable();
            from.dedup();
            self.open(&node, from, false, now);
        }
    }

    /// 還沒開始的回合
    pub fn todo(&self) -> impl Iterator<Item = (At, &Seat)> {
        let on = !self.stopped;
        self.seats().filter(move |(_, s)| on && s.todo.is_some())
    }

    /// 進行中的回合
    pub fn going(&self) -> impl Iterator<Item = (At, &Seat)> {
        self.seats().filter(|(_, s)| s.going())
    }

    fn seats(&self) -> impl Iterator<Item = (At, &Seat)> {
        self.steps
            .iter()
            .enumerate()
            .filter(|(_, s)| s.state == StepState::Run)
            .flat_map(|(i, s)| s.seats.iter().enumerate().map(move |(j, x)| ((i, j), x)))
    }

    /// 還在進行的那個位置 (已經結束、換了對話時為 None)
    pub fn seat_mut(&mut self, (i, j): At) -> Option<&mut Seat> {
        self.steps
            .get_mut(i)
            .filter(|s| s.state == StepState::Run)?
            .seats
            .get_mut(j)
            .filter(|s| !s.settled())
    }

    /// 對話正在做的位置。其他主機的對話不算：編號由那台給，可能和這台的相同
    pub fn at(&self, chat: &str) -> Option<At> {
        self.seats()
            .find(|(_, s)| !s.settled() && s.far.is_none() && s.chat.as_deref() == Some(chat))
            .map(|(at, _)| at)
    }

    /// 交給 `peer` 的回合 `n` 的位置
    pub fn at_far(&self, peer: &str, n: &str) -> Option<At> {
        self.seats()
            .find(|(_, s)| s.going() && s.far.as_ref().is_some_and(|f| f.peer == peer && f.n == n))
            .map(|(at, _)| at)
    }

    /// Agent 交出結果；回合結束後才採用，之前可以再交
    pub fn give(&mut self, chat: &str, outcome: Option<&str>, text: &str) -> Result<()> {
        let at = self
            .at(chat)
            .filter(|_| !self.stopped)
            .ok_or_else(|| Error::new("this step is already over, so its result cannot change"))?;
        self.give_at(at, outcome, text)
    }

    pub fn give_at(&mut self, at: At, outcome: Option<&str>, text: &str) -> Result<()> {
        let allowed = self
            .node(&self.steps[at.0].node)
            .map(|n| n.outcomes.clone())
            .unwrap_or_default();
        check_outcome(&allowed, outcome)?;
        if let Some(s) = self.seat_mut(at) {
            s.given = true;
            s.outcome = outcome.map(String::from);
            s.text = text.into();
        }
        Ok(())
    }

    /// 回合正常結束：採用結果；沒有交出時提醒一次，再沒有就失敗
    pub fn turn_ended(&mut self, at: At, now: i64) {
        let Some(s) = self.seat_mut(at).filter(|s| s.going()) else {
            return;
        };
        if s.given {
            s.done = true;
        } else if s.nudged {
            s.error = Some("it ended without a result".into());
        } else {
            s.nudged = true;
            s.todo = Some(Todo::Nudge);
        }
        self.settle(at.0, now);
    }

    pub fn fail(&mut self, at: At, why: &str, now: i64) {
        if let Some(s) = self.seat_mut(at) {
            s.todo = None;
            s.error = Some(why.into());
            self.settle(at.0, now);
        }
    }

    /// daemon 重啟中斷了回合：重做一次，再中斷就失敗
    pub fn interrupted(&mut self, at: At, now: i64) {
        let Some(s) = self.seat_mut(at) else { return };
        if s.retried {
            self.fail(at, "the core daemon restarted twice during this step", now);
        } else {
            s.again();
            s.retried = true;
        }
    }

    /// 所有 Agent 都有結論時結束這一步
    fn settle(&mut self, i: usize, now: i64) {
        let s = &mut self.steps[i];
        if !s.seats.iter().all(Seat::settled) {
            return;
        }
        if s.seats.iter().any(|x| x.error.is_some()) {
            s.state = StepState::Failed;
            s.ended_ms = Some(now);
            return;
        }
        let outcome = match (s.seats.as_slice(), self.def.node(&s.node)) {
            ([one], _) => one.outcome.clone(),
            (all, Some(n)) => tally(n, all),
            _ => None,
        };
        self.finish(i, outcome, now);
    }

    // ------------------------------------------------------------ 使用者的動作

    fn live(&self) -> Result<()> {
        if self.stopped {
            return Err(Error::new("this run is stopped; resume it first"));
        }
        Ok(())
    }

    fn open_in(&self, node: &str, states: &[StepState], why: &str) -> Result<usize> {
        self.open_step(node)
            .filter(|i| states.contains(&self.steps[*i].state))
            .ok_or_else(|| Error::new(why))
    }

    pub fn decide(&mut self, node: &str, yes: bool, note: &str, now: i64) -> Result<()> {
        self.live()?;
        let i = self.open_in(node, &[StepState::Wait], "this step is not waiting for you")?;
        self.steps[i].note = note.into();
        self.finish(i, Some(if yes { YES } else { NO }.into()), now);
        Ok(())
    }

    /// 失敗的：沒有完成的 Agent 再做一次；到上限的：再給一次
    pub fn retry(&mut self, node: &str, now: i64) -> Result<()> {
        self.live()?;
        let i = self.open_in(
            node,
            &[StepState::Failed, StepState::Limit],
            "this step did not fail or reach its limit",
        )?;
        if self.steps[i].state == StepState::Limit {
            self.begin(i, now);
            return Ok(());
        }
        // 依目前的流程：換過的 Agent 從頭開始，拿掉的不再做
        let agents: Vec<String> = self
            .def
            .node(node)
            .map(|n| n.agents.iter().map(|a| a.as_str().to_string()).collect())
            .unwrap_or_default();
        let s = &mut self.steps[i];
        s.state = StepState::Run;
        s.ended_ms = None;
        let mut old = std::mem::take(&mut s.seats);
        for a in &agents {
            let mut x = match old.iter().position(|x| x.agent == *a) {
                Some(k) => old.swap_remove(k),
                None => Seat::new(a),
            };
            if !x.done {
                x.retried = false;
                x.again();
            }
            s.seats.push(x);
        }
        // 失敗的都拿掉了：剩下的已經做完
        self.settle(i, now);
        Ok(())
    }

    /// 改走 `to`：`node` 是失敗或到上限的步驟；停住時為 None
    pub fn jump(&mut self, node: Option<&str>, to: &str, now: i64) -> Result<()> {
        self.live()?;
        if self.def.node(to).is_none() {
            return Err(Error::new("the step to go to does not exist"));
        }
        let from = match node {
            Some(n) => Some(self.open_in(
                n,
                &[StepState::Failed, StepState::Limit],
                "this step did not fail or reach its limit",
            )?),
            None if self.status() == Status::Stuck => None,
            None => return Err(Error::new("this run is not stuck")),
        };
        if self.open_step(to).is_some_and(|i| Some(i) != from) {
            return Err(Error::new("the step to go to is still going"));
        }
        let before = match from {
            Some(i) => {
                self.steps[i].state = StepState::Left;
                self.steps[i].ended_ms = Some(now);
                self.steps[i].from.clone()
            }
            None => self.steps.len().checked_sub(1).into_iter().collect(),
        };
        self.arrived.remove(to);
        self.open(to, before, true, now);
        // 跳過的步驟可能擋著已經走到它的
        self.advance(now);
        Ok(())
    }

    /// 停止；回傳要停止的。進行中的之後從頭再做
    pub fn stop(&mut self) -> Result<Halt> {
        if matches!(self.status(), Status::Stopped | Status::Done) {
            return Err(Error::new("this run is already over"));
        }
        self.stopped = true;
        let mut halt = Halt::default();
        for s in self.steps.iter_mut().filter(|s| s.state == StepState::Run) {
            for x in s.seats.iter_mut().filter(|x| x.going()) {
                match x.far.take() {
                    Some(f) => halt.far.push(f),
                    // 其他主機的對話不是這台的，編號由那台回報
                    None if crate::agents::host_agent(&x.agent).is_none() => halt.chats.extend(x.chat.clone()),
                    None => {}
                }
                x.again();
            }
        }
        Ok(halt)
    }

    pub fn resume(&mut self, now: i64) -> Result<()> {
        if !self.stopped {
            return Err(Error::new("this run is not stopped"));
        }
        self.stopped = false;
        // 停止時改過流程：等著的步驟可能已經可以開始
        self.advance(now);
        Ok(())
    }

    /// 走到哪裡：判斷修改有沒有繞過由你做的步驟
    pub fn position(&self) -> crate::flow_edit::Live {
        let open = self.steps.iter().filter(|s| s.state.open());
        let came = |(k, v): (&String, &BTreeMap<String, usize>)| (k.clone(), v.keys().cloned().collect());
        crate::flow_edit::Live {
            at: open.map(|s| s.node.clone()).collect(),
            came: self.arrived.iter().map(came).collect(),
        }
    }

    /// 改這一次的流程；還沒有結論的步驟要留著，而且還是由你或由 Agent 做
    pub fn edit(&mut self, def: FlowDef, now: i64) -> Result<()> {
        if self.status() == Status::Done {
            return Err(Error::new("this run is already over"));
        }
        for s in self.steps.iter().filter(|s| s.state.open()) {
            let old = self.def.node(&s.node);
            let name = old.map_or(s.node.as_str(), |n| n.name.as_str());
            let kept = def
                .node(&s.node)
                .is_some_and(|n| old.is_none_or(|o| o.human() == n.human()));
            if !kept {
                return Err(Error::new(format!(
                    "step \"{name}\" is still going, so it cannot be removed or change hands between you and an agent"
                )));
            }
            // 交出的結果照原本的選項算
            let same = old.map(|o| &o.outcomes) == def.node(&s.node).map(|n| &n.outcomes);
            if !same && s.seats.iter().any(|x| x.given && x.error.is_none()) {
                return Err(Error::new(format!(
                    "step \"{name}\" already has a result, so its outcomes cannot change until it is over"
                )));
            }
        }
        self.arrived.retain(|n, _| def.node(n).is_some());
        self.def = def;
        if !self.stopped {
            self.advance(now);
        }
        Ok(())
    }
}

/// 交出的結果是步驟的選項之一
pub fn check_outcome(allowed: &[Label], outcome: Option<&str>) -> Result<()> {
    match outcome {
        None if !allowed.is_empty() => Err(Error::new(format!("outcome is required: {}", list(allowed)))),
        Some(_) if allowed.is_empty() => Err(Error::new("this step has no outcomes; leave outcome out")),
        Some(o) if !allowed.iter().any(|a| a.as_str() == o) => {
            Err(Error::new(format!("outcome must be one of: {}", list(allowed))))
        }
        _ => Ok(()),
    }
}

fn list(all: &[Label]) -> String {
    all.iter().map(Label::as_str).collect::<Vec<_>>().join(", ")
}

/// 數票：選第一個結果的人數達到 `need` 時為第一個，否則為第二個
fn tally(n: &FlowNode, seats: &[Seat]) -> Option<String> {
    let [first, second, ..] = n.outcomes.as_slice() else {
        return None;
    };
    let votes = seats
        .iter()
        .filter(|s| s.outcome.as_deref() == Some(first.as_str()))
        .count();
    let need = n.need.map_or(seats.len(), usize::from);
    Some(if votes >= need { first } else { second }.as_str().into())
}

/// 給步驟的提示的內容 (`commands/flows.rs` 組成文字)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Brief {
    pub flow: String,
    pub step: String,
    pub nth: u32,
    pub outcomes: Vec<Label>,
    /// 這一步要做的事
    pub text: String,
    /// `text` 是哪個 Agent 改的；使用者寫的為 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<Name>,
    /// 這一步可以改流程：(執行, 流程)。只在執行流程的那台
    #[serde(skip)]
    pub edits: Option<(i64, i64)>,
    /// 這次執行的任務
    pub task: String,
    /// 其他步驟的結果，已經標成引用
    pub results: String,
}

/// 其他主機的流程交給這台的回合
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FarTurn {
    pub n: String,
    pub peer: String,
    pub run: i64,
    pub agent: String,
    pub chat: Option<String>,
    pub open: bool,
    pub state: FarState,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FarState {
    pub brief: Brief,
    /// 執行從那台的哪段對話開始
    pub lead: Option<String>,
    /// 還沒開始的回合；開始後為 None
    pub todo: Option<Todo>,
    /// 接續的對話
    pub last: Option<String>,
    pub stop: bool,
    /// daemon 重啟後重做過
    pub retried: bool,
    pub given: bool,
    pub outcome: Option<String>,
    pub text: String,
    /// 上次回報的對話狀態
    pub said: Option<String>,
}

// ---------------------------------------------------------------- 資料表

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flow {
    pub id: i64,
    pub rev: i64,
    pub name: String,
    pub def: FlowDef,
    pub updated_ms: i64,
    /// 哪個 Agent 存的；你存的為 None
    pub agent: Option<String>,
}

const FLOW_COLS: &str = "rev, name, def, updated_ms, agent";

/// `id` 之後的欄位依 [`FLOW_COLS`]，從第 1 欄開始
fn flow_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Flow> {
    Ok(Flow {
        id: r.get(0)?,
        rev: r.get(1)?,
        name: r.get(2)?,
        def: parse(&r.get::<_, String>(3)?)?,
        updated_ms: r.get(4)?,
        agent: r.get(5)?,
    })
}

/// 一次執行的摘要
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRow {
    pub id: i64,
    pub flow: i64,
    pub name: String,
    pub text: String,
    pub status: String,
    pub created_ms: i64,
    pub updated_ms: i64,
    /// 從哪段對話開始的
    pub chat: Option<String>,
    /// 由哪個 Agent 提出 (使用者核准後開始)；使用者自己開始的為 None
    pub agent: Option<String>,
}

const RUN_COLS: &str = "id, flow, name, text, status, created_ms, updated_ms, chat, agent";

fn run_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RunRow> {
    Ok(RunRow {
        id: r.get(0)?,
        flow: r.get(1)?,
        name: r.get(2)?,
        text: r.get(3)?,
        status: r.get(4)?,
        created_ms: r.get(5)?,
        updated_ms: r.get(6)?,
        chat: r.get(7)?,
        agent: r.get(8)?,
    })
}

fn json<T: Serialize>(v: &T) -> Result<String> {
    serde_json::to_string(v).map_err(|e| Error::new(e.to_string()))
}

fn parse<T: serde::de::DeserializeOwned>(s: &str) -> rusqlite::Result<T> {
    serde_json::from_str(s)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))
}

impl Store {
    pub fn flows(&self) -> Result<Vec<Flow>> {
        self.flows_where("1 ORDER BY id", &[])
    }

    pub fn flow(&self, id: i64) -> Result<Option<Flow>> {
        Ok(self.flows_where("id = ?1", &[&id])?.pop())
    }

    fn flows_where(&self, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Flow>> {
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT id, {FLOW_COLS} FROM flows WHERE {cond}"))
            .map_err(|e| self.db(e))?;
        let rows = stmt.query_map(p, flow_row).map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 一個流程留著的舊版，新的在前 (不含目前的)
    pub fn flow_versions(&self, id: i64) -> Result<Vec<Flow>> {
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT flow, {FLOW_COLS} FROM flow_versions WHERE flow = ?1 ORDER BY rev DESC"
            ))
            .map_err(|e| self.db(e))?;
        let rows = stmt.query_map([id], flow_row).map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 新增 (`old` 為 None)，或修改讀到時是 `old` (id、rev) 的流程，並留下舊的一版；回傳 (id、rev)。
    /// `agent`：哪個 Agent 存的，你存的為 None
    pub fn flow_save(
        &self,
        old: Option<(i64, i64)>,
        name: &str,
        def: &FlowDef,
        agent: Option<&str>,
    ) -> Result<(i64, i64)> {
        let (def, now) = (json(def)?, time::now_ms());
        self.immediate(|| {
            let Some((id, rev)) = old else {
                let n: i64 = self
                    .conn
                    .query_row("SELECT COUNT(*) FROM flows", [], |r| r.get(0))
                    .map_err(|e| self.db(e))?;
                if n >= MAX_FLOWS as i64 {
                    return Err(Error::new(format!(
                        "there are already {MAX_FLOWS} flows; remove some first"
                    )));
                }
                self.conn
                    .execute(
                        "INSERT INTO flows (name, def, updated_ms, agent) VALUES (?1, ?2, ?3, ?4)",
                        params![name, def, now, agent],
                    )
                    .map_err(|e| self.db(e))?;
                return Ok((self.conn.last_insert_rowid(), 1));
            };
            self.conn
                .execute(
                    &format!(
                        "INSERT INTO flow_versions (flow, {FLOW_COLS})
                         SELECT id, {FLOW_COLS} FROM flows WHERE id = ?1 AND rev = ?2"
                    ),
                    params![id, rev],
                )
                .map_err(|e| self.db(e))?;
            let n = self
                .conn
                .execute(
                    "UPDATE flows SET name = ?3, def = ?4, updated_ms = ?5, agent = ?6, rev = rev + 1
                     WHERE id = ?1 AND rev = ?2",
                    params![id, rev, name, def, now, agent],
                )
                .map_err(|e| self.db(e))?;
            if n == 0 {
                return Err(Error::new(
                    "this flow was changed or removed in the meantime; reload it",
                ));
            }
            // 你存的最後一版不算在內：Agent 改再多次也換得回去
            self.conn
                .execute(
                    "DELETE FROM flow_versions WHERE flow = ?1 AND rev <= ?2
                     AND rev != (SELECT COALESCE(MAX(rev), 0) FROM flow_versions WHERE flow = ?1 AND agent IS NULL)",
                    params![id, rev + 1 - KEEP_VERSIONS],
                )
                .map_err(|e| self.db(e))?;
            Ok((id, rev + 1))
        })
    }

    /// 刪除流程與它的舊版
    pub fn flow_remove(&self, id: i64) -> Result<bool> {
        self.immediate(|| {
            self.conn
                .execute("DELETE FROM flow_versions WHERE flow = ?1", [id])
                .and_then(|_| self.conn.execute("DELETE FROM flows WHERE id = ?1", [id]))
                .map(|n| n > 0)
                .map_err(|e| self.db(e))
        })
    }

    // ------------------------------------------------------------ 執行

    /// 開始一次執行，並刪除較舊的已結束執行。`chat`：從哪段對話開始；`agent`：由哪個 Agent 提出
    pub fn flow_run_add(&self, f: &Flow, text: &str, chat: Option<&str>, agent: Option<&str>) -> Result<i64> {
        let now = time::now_ms();
        let run = Run::new(f.def.clone(), now);
        self.immediate(|| {
            let open: i64 = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM flow_runs WHERE status NOT IN ('done', 'stopped')",
                    [],
                    |r| r.get(0),
                )
                .map_err(|e| self.db(e))?;
            if open >= MAX_OPEN_RUNS as i64 {
                return Err(Error::new(format!(
                    "there are already {MAX_OPEN_RUNS} runs going; stop some first"
                )));
            }
            self.conn
                .execute(
                    "INSERT INTO flow_runs (flow, name, text, status, state, created_ms, updated_ms, chat, agent)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, ?8)",
                    params![f.id, f.name, text, run.status().as_str(), json(&run)?, now, chat, agent],
                )
                .map_err(|e| self.db(e))?;
            let id = self.conn.last_insert_rowid();
            self.conn
                .execute(
                    "DELETE FROM flow_runs WHERE id IN (SELECT id FROM flow_runs WHERE status IN ('done', 'stopped')
                     ORDER BY id DESC LIMIT -1 OFFSET ?1)",
                    [KEEP_RUNS as i64],
                )
                .and_then(|_| {
                    self.conn
                        .execute("DELETE FROM flow_chats WHERE run NOT IN (SELECT id FROM flow_runs)", [])
                })
                .map_err(|e| self.db(e))?;
            Ok(id)
        })
    }

    /// 摘要，新的在前
    pub fn flow_runs(&self) -> Result<Vec<RunRow>> {
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {RUN_COLS} FROM flow_runs ORDER BY id DESC"))
            .map_err(|e| self.db(e))?;
        let rows = stmt.query_map([], run_row).map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    pub fn flow_run(&self, id: i64) -> Result<Option<(RunRow, Run)>> {
        self.conn
            .query_row(
                &format!("SELECT {RUN_COLS}, state FROM flow_runs WHERE id = ?1"),
                [id],
                |r| Ok((run_row(r)?, parse(&r.get::<_, String>(9)?)?)),
            )
            .optional()
            .map_err(|e| self.db(e))
    }

    /// 可能有 Agent 在進行的執行
    pub fn flow_runs_going(&self) -> Result<Vec<i64>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id FROM flow_runs WHERE status IN ('running', 'waiting')
                   AND id NOT IN (SELECT ref FROM restored WHERE kind = 'flow') ORDER BY id",
            )
            .map_err(|e| self.db(e))?;
        let rows = stmt.query_map([], |r| r.get(0)).map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 在一個 transaction 內讀、改、寫；回傳 `f` 的結果與改之前、之後的狀態。`f` 失敗時不寫入
    pub fn flow_run_update<T>(&self, id: i64, f: impl FnOnce(&mut Run) -> Result<T>) -> Result<(T, Run, Run)> {
        self.immediate(|| {
            let (_, old) = self
                .flow_run(id)?
                .ok_or_else(|| Error::new(format!("run {id} does not exist")))?;
            let mut run = old.clone();
            let out = f(&mut run)?;
            if run != old {
                self.conn
                    .execute(
                        "UPDATE flow_runs SET status = ?2, state = ?3, updated_ms = ?4 WHERE id = ?1",
                        params![id, run.status().as_str(), json(&run)?, time::now_ms()],
                    )
                    .map_err(|e| self.db(e))?;
            }
            Ok((out, old, run))
        })
    }

    /// 對話屬於哪次執行
    pub fn flow_chat_set(&self, chat: &str, run: i64) -> Result<()> {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO flow_chats (chat, run) VALUES (?1, ?2)",
                params![chat, run],
            )
            .map(|_| ())
            .map_err(|e| self.db(e))
    }

    pub fn flow_of_chat(&self, chat: &str) -> Result<Option<i64>> {
        self.conn
            .query_row("SELECT run FROM flow_chats WHERE chat = ?1", [chat], |r| r.get(0))
            .optional()
            .map_err(|e| self.db(e))
    }

    pub fn flow_chats(&self, run: i64) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT chat FROM flow_chats WHERE run = ?1")
            .map_err(|e| self.db(e))?;
        let rows = stmt.query_map([run], |r| r.get(0)).map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    // ------------------------------------------------------------ 其他主機的流程交給這台的

    fn far_where(&self, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<FarTurn>> {
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT n, peer, run, agent, chat, open, body FROM flow_far WHERE {cond}"
            ))
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map(p, |r| {
                Ok(FarTurn {
                    n: r.get(0)?,
                    peer: r.get(1)?,
                    run: r.get(2)?,
                    agent: r.get(3)?,
                    chat: r.get(4)?,
                    open: r.get(5)?,
                    state: parse(&r.get::<_, String>(6)?)?,
                })
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    pub fn far_turn(&self, n: &str) -> Result<Option<FarTurn>> {
        Ok(self.far_where("n = ?1", &[&n])?.pop())
    }

    /// 還沒有結論的，先收到的在前
    pub fn far_open(&self) -> Result<Vec<FarTurn>> {
        self.far_where("open ORDER BY id", &[])
    }

    /// 對話最近做的
    pub fn far_of_chat(&self, chat: &str) -> Result<Option<FarTurn>> {
        Ok(self.far_where("chat = ?1 ORDER BY id DESC LIMIT 1", &[&chat])?.pop())
    }

    /// 一次執行在這台的對話
    pub fn far_chats(&self, peer: &str, run: i64) -> Result<BTreeSet<String>> {
        let all = self.far_where("peer = ?1 AND run = ?2 AND chat IS NOT NULL", &[&peer, &run])?;
        Ok(all.into_iter().filter_map(|t| t.chat).collect())
    }

    /// 新增；有結論的只留最近 `keep` 筆
    pub fn far_add(&self, t: &FarTurn, keep: usize) -> Result<()> {
        let body = json(&t.state)?;
        self.immediate(|| {
            self.conn
                .execute(
                    "INSERT INTO flow_far (n, peer, run, agent, chat, open, body) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![t.n, t.peer, t.run, t.agent, t.chat, t.open, body],
                )
                .and_then(|_| {
                    self.conn.execute(
                        "DELETE FROM flow_far WHERE NOT open AND id IN
                             (SELECT id FROM flow_far WHERE NOT open ORDER BY id DESC LIMIT -1 OFFSET ?1)",
                        [keep as i64],
                    )
                })
                .map(drop)
                .map_err(|e| self.db(e))
        })
    }

    /// 在一個 transaction 內讀、改、寫；已有結論的不改，回傳 None
    pub fn far_update<T>(&self, n: &str, f: impl FnOnce(&mut FarTurn) -> Result<T>) -> Result<Option<T>> {
        self.immediate(|| {
            let Some(mut t) = self.far_turn(n)?.filter(|t| t.open) else {
                return Ok(None);
            };
            let out = f(&mut t)?;
            self.conn
                .execute(
                    "UPDATE flow_far SET chat = ?2, open = ?3, body = ?4 WHERE n = ?1",
                    params![n, t.chat, t.open, json(&t.state)?],
                )
                .map_err(|e| self.db(e))?;
            Ok(Some(out))
        })
    }

    /// 流程的對話中，回合進行中的有幾段
    pub fn flow_turns_active(&self) -> Result<usize> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM chats WHERE state IN ('running', 'waiting') AND (id IN (SELECT chat FROM flow_chats)
                 OR id IN (SELECT chat FROM flow_far))",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n.max(0) as usize)
            .map_err(|e| self.db(e))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::{Value, json as j};

    fn node(id: &str, agents: &[&str], outcomes: &[&str], need: Option<u8>, all: bool) -> Value {
        j!({"id": id, "name": id, "agents": agents, "text": "do it", "outcomes": outcomes, "need": need,
            "all": all, "fresh": false, "x": 0, "y": 0})
    }

    pub fn def(max: u8, nodes: Vec<Value>, edges: &[(&str, &str, Option<&str>)]) -> FlowDef {
        let edges: Vec<Value> = edges
            .iter()
            .map(|(f, t, w)| j!({"from": f, "to": t, "when": w}))
            .collect();
        let d: FlowDef =
            serde_json::from_value(j!({"start": nodes[0]["id"], "max_runs": max, "nodes": nodes, "edges": edges}))
                .unwrap();
        d.check().unwrap();
        d
    }

    /// plan → dev → review (退回 dev) → 你 (退回 dev) → 結束
    pub fn standard() -> FlowDef {
        def(
            2,
            vec![
                node("plan", &["main"], &[], None, false),
                node("dev", &["main"], &[], None, false),
                node("review", &["main"], &["ok", "back"], None, false),
                node("me", &[], &[], None, false),
            ],
            &[
                ("plan", "dev", None),
                ("dev", "review", None),
                ("review", "me", Some("ok")),
                ("review", "dev", Some("back")),
                ("me", "end", Some("yes")),
                ("me", "dev", Some("no")),
            ],
        )
    }

    /// 假裝 daemon：開始並結束目前步驟的回合
    fn play(r: &mut Run, node: &str, outcomes: &[Option<&str>]) {
        let i = r.open_step(node).unwrap_or_else(|| panic!("{node} is not going"));
        for (k, o) in outcomes.iter().enumerate() {
            let chat = format!("{node}-{i}-{k}");
            let s = r.seat_mut((i, k)).unwrap();
            (s.chat, s.todo) = (Some(chat.clone()), None);
            r.give(&chat, *o, "text").unwrap();
            r.turn_ended((i, k), 1);
        }
    }

    fn path(r: &Run) -> Vec<(&str, u32, StepState)> {
        r.steps.iter().map(|s| (s.node.as_str(), s.nth, s.state)).collect()
    }

    #[test]
    fn a_rejected_step_loops_until_its_limit() {
        use StepState::{Left, Limit};
        let mut r = Run::new(standard(), 0);
        assert_eq!(r.status(), Status::Running);
        play(&mut r, "plan", &[None]);
        play(&mut r, "dev", &[None]);
        play(&mut r, "review", &[Some("back")]);
        assert_eq!(r.steps[3].from, [2]);
        play(&mut r, "dev", &[None]);
        play(&mut r, "review", &[Some("back")]);
        assert_eq!(r.status(), Status::Limit);
        assert_eq!(path(&r)[5], ("dev", 3, Limit));
        // 再給一次：只放行這一次
        r.retry("dev", 1).unwrap();
        play(&mut r, "dev", &[None]);
        assert_eq!(path(&r)[6], ("review", 3, Limit));
        // 跳到你那一步，退回後 dev 又到上限；跳過它改由你決定
        r.jump(Some("review"), "me", 1).unwrap();
        assert_eq!((r.status(), r.steps[6].state), (Status::Waiting, Left));
        r.decide("me", false, "not yet", 1).unwrap();
        assert_eq!(path(&r)[8], ("dev", 4, Limit));
        r.jump(Some("dev"), "me", 1).unwrap();
        r.decide("me", true, "", 1).unwrap();
        assert_eq!(
            (r.status(), r.ended.as_slice()),
            (Status::Done, &["me".to_string()][..])
        );
        assert!(r.decide("me", true, "", 1).is_err());
        assert!(r.stop().is_err() && r.edit(standard(), 1).is_err());
    }

    /// 委員會：第一個結果達到人數才算
    #[test]
    fn votes_are_counted() {
        for (votes, want) in [
            (["ok", "ok", "back"], "ok"),
            (["back", "ok", "back"], "back"),
            (["ok", "ok", "ok"], "ok"),
            (["back", "back", "back"], "back"),
        ] {
            let d = def(
                3,
                vec![
                    node("vote", &["a", "b", "c"], &["ok", "back"], Some(2), false),
                    node("fix", &["a"], &[], None, false),
                ],
                &[
                    ("vote", "end", Some("ok")),
                    ("vote", "fix", Some("back")),
                    ("fix", "vote", None),
                ],
            );
            let mut r = Run::new(d, 0);
            play(&mut r, "vote", &votes.map(Some));
            assert_eq!(r.steps[0].outcome.as_deref(), Some(want));
            assert_eq!(r.status() == Status::Done, want == "ok");
        }
    }

    fn fork(all: bool) -> FlowDef {
        def(
            2,
            vec![
                node("a", &["main"], &[], None, false),
                node("b", &["main"], &["go", "drop"], None, false),
                node("c", &["main"], &[], None, false),
                node("d", &["main"], &[], None, all),
            ],
            &[
                ("a", "b", None),
                ("a", "c", None),
                ("b", "d", Some("go")),
                ("b", "end", Some("drop")),
                ("c", "d", None),
                ("d", "end", None),
            ],
        )
    }

    #[test]
    fn branches_join() {
        let mut r = Run::new(fork(true), 0);
        play(&mut r, "a", &[None]);
        play(&mut r, "b", &[Some("go")]);
        assert!(r.open_step("d").is_none(), "waits for c");
        play(&mut r, "c", &[None]);
        assert_eq!(r.steps.last().unwrap().from, [1, 2]);
        play(&mut r, "d", &[None]);
        assert_eq!((r.status(), r.steps.len()), (Status::Done, 4));
        // 不等全部：先到的先開始，後到的等它做完再做一次
        let mut r = Run::new(fork(false), 0);
        play(&mut r, "a", &[None]);
        play(&mut r, "b", &[Some("go")]);
        play(&mut r, "c", &[None]);
        assert_eq!(r.steps.iter().filter(|s| s.node == "d").count(), 1);
        play(&mut r, "d", &[None]);
        assert_eq!(r.steps.last().unwrap().from, [2]);
        assert_eq!(r.status(), Status::Running);
        // 等不到 b：走過結束就算完成
        let mut r = Run::new(fork(true), 0);
        play(&mut r, "a", &[None]);
        play(&mut r, "b", &[Some("drop")]);
        play(&mut r, "c", &[None]);
        assert_eq!(r.status(), Status::Done);
    }

    #[test]
    fn a_join_that_never_completes_is_stuck() {
        let d = def(
            2,
            vec![
                node("a", &["main"], &["x", "y"], None, false),
                node("b", &["main"], &[], None, false),
                node("c", &["main"], &[], None, false),
                node("d", &["main"], &[], None, true),
            ],
            &[
                ("a", "b", Some("x")),
                ("a", "c", Some("y")),
                ("b", "d", None),
                ("c", "d", None),
                ("d", "end", None),
            ],
        );
        let mut r = Run::new(d, 0);
        assert!(r.jump(None, "d", 1).is_err(), "not stuck yet");
        play(&mut r, "a", &[Some("x")]);
        play(&mut r, "b", &[None]);
        assert_eq!(r.status(), Status::Stuck);
        r.jump(None, "d", 1).unwrap();
        assert_eq!(r.steps[2].from, [1]);
        play(&mut r, "d", &[None]);
        assert_eq!(r.status(), Status::Done);
    }

    /// 沒有交結果提醒一次；失敗只重做沒完成的；停止後從頭再做；重啟只自動重做一次
    #[test]
    fn missing_results_failures_and_stops() {
        let begin = |r: &mut Run, at: At, chat: &str| {
            let s = r.seat_mut(at).unwrap();
            (s.chat, s.todo) = (Some(chat.into()), None);
        };
        let d = def(1, vec![node("a", &["x", "y"], &[], None, false)], &[("a", "end", None)]);
        let mut r = Run::new(d, 0);
        begin(&mut r, (0, 0), "cx");
        r.give("cx", None, "done").unwrap();
        r.turn_ended((0, 0), 1);
        begin(&mut r, (0, 1), "cy");
        r.turn_ended((0, 1), 1);
        assert_eq!(r.steps[0].seats[1].todo, Some(Todo::Nudge));
        begin(&mut r, (0, 1), "cy");
        r.turn_ended((0, 1), 1);
        assert_eq!(r.status(), Status::Failed);
        assert!(r.give("cy", None, "late").is_err());
        r.retry("a", 1).unwrap();
        assert_eq!(r.todo().map(|(at, _)| at).collect::<Vec<_>>(), [(0, 1)]);
        assert_eq!(r.steps[0].seats[1].todo, Some(Todo::Again));
        begin(&mut r, (0, 1), "cy");
        // 交了結果但回合還沒結束就停止：不採用
        r.give("cy", None, "half").unwrap();
        assert_eq!(r.stop().unwrap().chats, ["cy"]);
        assert!(r.todo().next().is_none() && r.stop().is_err());
        assert!(r.give("cy", None, "x").is_err() && r.retry("a", 1).is_err());
        r.resume(1).unwrap();
        assert_eq!(r.todo().count(), 1);
        begin(&mut r, (0, 1), "cy");
        r.interrupted((0, 1), 1);
        assert_eq!(r.steps[0].seats[1].todo, Some(Todo::Again));
        begin(&mut r, (0, 1), "cy");
        r.interrupted((0, 1), 1);
        assert_eq!(r.status(), Status::Failed);

        // 還沒送出的其他主機步驟：那台回報的編號不會停到這台的對話
        let d = def(1, vec![node("a", &["vm:x"], &[], None, false)], &[("a", "end", None)]);
        let mut r = Run::new(d, 0);
        begin(&mut r, (0, 0), "local-chat");
        let halt = r.stop().unwrap();
        assert!(halt.chats.is_empty() && halt.far.is_empty());
    }

    #[test]
    fn outcomes_must_be_offered() {
        let mut r = Run::new(standard(), 0);
        play(&mut r, "plan", &[None]);
        let s = r.seat_mut((1, 0)).unwrap();
        (s.chat, s.todo) = (Some("d".into()), None);
        assert!(r.give("d", Some("ok"), "x").is_err(), "no outcomes here");
        assert!(r.give("other", None, "x").is_err());
        r.give("d", None, "x").unwrap();
        r.turn_ended((1, 0), 1);
        let s = r.seat_mut((2, 0)).unwrap();
        (s.chat, s.todo) = (Some("r".into()), None);
        for bad in [None, Some("yes"), Some("OK"), Some("ok ")] {
            assert!(r.give("r", bad, "x").is_err(), "{bad:?}");
        }
        r.give("r", Some("back"), "x").unwrap();
        r.give("r", Some("ok"), "y").unwrap();
        r.turn_ended((2, 0), 1);
        assert_eq!(r.status(), Status::Waiting, "the last one counts");
    }

    /// 改這一次的流程：不能拿掉進行中的，也不能把人審換成 Agent
    #[test]
    fn edits_keep_what_is_going() {
        let mut r = Run::new(standard(), 0);
        let without = def(
            2,
            vec![node("dev", &["main"], &[], None, false)],
            &[("dev", "end", None)],
        );
        assert!(r.edit(without.clone(), 1).is_err());
        play(&mut r, "plan", &[None]);
        r.edit(without, 1).unwrap();
        play(&mut r, "dev", &[None]);
        assert_eq!(r.status(), Status::Done);
        let mut r = Run::new(standard(), 0);
        play(&mut r, "plan", &[None]);
        play(&mut r, "dev", &[None]);
        play(&mut r, "review", &[Some("ok")]);
        let mut d = standard();
        d.nodes[3] = serde_json::from_value(node("me", &["main"], &["yes", "no"], None, false)).unwrap();
        d.check().unwrap();
        assert!(r.edit(d, 1).is_err(), "a human step stays human while it waits");
    }

    /// 整次的步數上限：迴圈以外的也算
    /// 失敗後換 Agent、拿掉失敗的 Agent 再試；停止時改的流程在繼續後生效；已有結果的步驟不能改選項
    #[test]
    fn edits_take_effect_on_retry_and_resume() {
        let one = |agents: &[&str], outs: &[&str]| {
            let edges: Vec<(&str, &str, Option<&str>)> = match outs {
                [] => vec![("dev", "end", None)],
                all => all.iter().map(|o| ("dev", "end", Some(*o))).collect(),
            };
            let need = (agents.len() > 1 && !outs.is_empty()).then_some(1);
            def(2, vec![node("dev", agents, outs, need, false)], &edges)
        };
        let agents = |r: &Run| -> Vec<String> { r.steps[0].seats.iter().map(|s| s.agent.clone()).collect() };
        let mut r = Run::new(one(&["dev"], &[]), 0);
        r.fail((0, 0), "agent dev does not exist", 1);
        r.edit(one(&["dev2"], &[]), 1).unwrap();
        r.retry("dev", 1).unwrap();
        assert_eq!(agents(&r), ["dev2"]);
        assert_eq!(r.steps[0].seats[0].todo, Some(Todo::First));

        let mut r = Run::new(one(&["a", "b"], &["ok", "back"]), 0);
        let s = r.seat_mut((0, 0)).unwrap();
        (s.chat, s.todo) = (Some("c".into()), None);
        r.give("c", Some("ok"), "x").unwrap();
        let e = r.edit(one(&["a", "b"], &["good", "back"]), 1).unwrap_err();
        assert!(e.0.contains("already has a result"), "{}", e.0);
        r.turn_ended((0, 0), 1);
        r.fail((0, 1), "gone", 1);
        assert!(r.edit(one(&["a", "b"], &["back", "ok"]), 1).is_err());
        r.edit(one(&["a"], &["ok", "back"]), 1).unwrap();
        r.retry("dev", 1).unwrap();
        assert_eq!((agents(&r), r.status()), (vec!["a".to_string()], Status::Done));

        // plan → a、b → join (等全部)；b 沒走到，停止時改成不用等全部
        let join = |all: bool| {
            def(
                2,
                vec![
                    node("plan", &["main"], &["x", "y"], None, false),
                    node("a", &["main"], &[], None, false),
                    node("b", &["main"], &[], None, false),
                    node("join", &["main"], &[], None, all),
                ],
                &[
                    ("plan", "a", Some("x")),
                    ("plan", "b", Some("y")),
                    ("a", "join", None),
                    ("b", "join", None),
                    ("join", "end", None),
                ],
            )
        };
        let mut r = Run::new(join(true), 0);
        play(&mut r, "plan", &[Some("x")]);
        play(&mut r, "a", &[None]);
        assert_eq!(r.status(), Status::Stuck);
        r.stop().unwrap();
        r.edit(join(false), 1).unwrap();
        assert!(r.open_step("join").is_none());
        r.resume(1).unwrap();
        assert_eq!(r.status(), Status::Running);
        assert!(r.open_step("join").is_some());
    }

    #[test]
    fn a_run_has_a_total_limit() {
        let ring: Vec<String> = (0..30).map(|i| format!("n{i}")).collect();
        let nodes = ring
            .iter()
            .map(|n| node(n, &["main"], if n == "n29" { &["on", "off"] } else { &[] }, None, false))
            .collect();
        let mut edges: Vec<(&str, &str, Option<&str>)> =
            ring.windows(2).map(|w| (w[0].as_str(), w[1].as_str(), None)).collect();
        edges.push(("n29", "n0", Some("on")));
        edges.push(("n29", "end", Some("off")));
        let mut r = Run::new(def(10, nodes, &edges), 0);
        while r.status() == Status::Running {
            let n = r.steps.last().unwrap().node.clone();
            play(&mut r, &n, &[(n == "n29").then_some("on")]);
        }
        assert_eq!((r.status(), r.steps.len()), (Status::Limit, MAX_STEPS + 1));
    }
}

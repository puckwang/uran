//! 流程 (`docs/web/flows.md`)：流程的內容與檢查，`flows.*` 的參數與結果。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::admin::agent_name_ok;
use crate::agents::{Document, host_agent};
use crate::chats::ChatId;
use crate::text::{Invalid, check_text};
use crate::wire::Id;

pub const MAX_NODES: usize = 30;
pub const MAX_EDGES: usize = 100;
/// 一個步驟最多幾個 Agent
pub const MAX_SEATS: usize = 5;
pub const MAX_OUTCOMES: usize = 5;
pub const MAX_RUNS: u8 = 10;
/// 步驟要做的事、人審的說明 (bytes)
pub const MAX_DO: usize = 4 * 1024;
/// 一次執行的任務、每一步的結果 (bytes)
pub const MAX_TEXT: usize = 8 * 1024;
/// 流程、步驟的名稱 (字元)
pub const MAX_LABEL: usize = 40;
/// 畫布的座標
pub const MAX_POS: i32 = 10_000;
/// 連到這裡表示結束
pub const END: &str = "end";
/// 人審的兩種結果
pub const YES: &str = "yes";
pub const NO: &str = "no";

/// 步驟的 id：`[a-z0-9]{1,16}`，不能是 [`END`]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct Key(String);

impl Key {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        let ok =
            (1..=16).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) && s != END;
        if !ok {
            return Err(Invalid {
                field: "id",
                reason: "must be [a-z0-9]{1,16} and not end",
            });
        }
        Ok(Self(s.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Key::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// 流程、步驟、結果的名稱：1..=40 個字元、一行、前後沒有空白
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct Label(String);

impl Label {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        check_text("name", s, false)?;
        if s.is_empty() || s.trim() != s || s.chars().count() > MAX_LABEL {
            return Err(Invalid {
                field: "name",
                reason: "must be 1 to 40 characters without spaces around it",
            });
        }
        Ok(Self(s.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for Label {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Label::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// 連線的目的：步驟，或結束
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum To {
    End,
    Node(Key),
}

impl To {
    pub fn as_str(&self) -> &str {
        match self {
            To::End => END,
            To::Node(k) => k.as_str(),
        }
    }
}

impl Serialize for To {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for To {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if s == END {
            return Ok(To::End);
        }
        Key::parse(&s).map(To::Node).map_err(serde::de::Error::custom)
    }
}

/// 做步驟的 Agent：這台的 `<Agent>`，或其他主機的 `<主機>:<Agent>`
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Doer(String);

impl Doer {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// 在哪台主機；這台為 None
    pub fn host(&self) -> Option<&str> {
        host_agent(&self.0).map(|(h, _)| h)
    }
}

impl<'de> Deserialize<'de> for Doer {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if agent_name_ok(&s) || host_agent(&s).is_some() {
            return Ok(Doer(s));
        }
        Err(serde::de::Error::custom("must be <agent> or <host>:<agent>"))
    }
}

/// 一個步驟
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlowNode {
    pub id: Key,
    pub name: Label,
    /// 誰做；空的是使用者 (人審)
    pub agents: Vec<Doer>,
    /// 要做的事
    pub text: Document<MAX_DO>,
    /// Agent 可以選的結果；人審固定是 [`YES`]、[`NO`]，這裡為空
    pub outcomes: Vec<Label>,
    /// 多個 Agent：選第一個結果的人數達到這個數字時為第一個結果
    pub need: Option<u8>,
    /// 等每個連進來的步驟都做完
    pub all: bool,
    /// 再做一次時用新的對話
    pub fresh: bool,
    /// 這一步的 Agent 可以改流程 (`edit_flow`)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edits: bool,
    /// `text` 是哪個 Agent 改的；你寫的為 None。由 core 設定，送來的不採用
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<crate::agents::Name>,
    pub x: i32,
    pub y: i32,
}

impl FlowNode {
    pub fn human(&self) -> bool {
        self.agents.is_empty()
    }

    /// 連線可以指定的結果
    pub fn results(&self) -> Vec<&str> {
        if self.human() {
            vec![YES, NO]
        } else {
            self.outcomes.iter().map(Label::as_str).collect()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlowEdge {
    pub from: Key,
    pub to: To,
    /// 只在選了這個結果時走；沒有時每次都走
    pub when: Option<Label>,
}

/// 流程的內容
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlowDef {
    pub start: Key,
    /// 每個步驟最多做幾次
    pub max_runs: u8,
    pub nodes: Vec<FlowNode>,
    pub edges: Vec<FlowEdge>,
}

impl FlowDef {
    pub fn node(&self, id: &str) -> Option<&FlowNode> {
        self.nodes.iter().find(|n| n.id.as_str() == id)
    }

    /// 清單的縮圖
    pub fn shape(&self) -> FlowShape {
        let at = |id: &str| self.nodes.iter().position(|n| n.id.as_str() == id).map(|i| i as u8);
        let mut edges: Vec<(u8, Option<u8>)> = Vec::with_capacity(self.edges.len());
        for e in &self.edges {
            // 同樣兩端、結果不同的連線畫成一條
            if let Some(from) = at(e.from.as_str()) {
                let edge = (from, at(e.to.as_str()));
                if !edges.contains(&edge) {
                    edges.push(edge);
                }
            }
        }
        let mut agents: Vec<String> = Vec::new();
        for a in self.nodes.iter().flat_map(|n| &n.agents) {
            if !agents.iter().any(|x| x == a.as_str()) {
                agents.push(a.as_str().to_string());
            }
        }
        FlowShape {
            nodes: self.nodes.iter().map(|n| (n.x, n.y)).collect(),
            edges,
            agents,
        }
    }

    pub fn out<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a FlowEdge> {
        self.edges.iter().filter(move |e| e.from.as_str() == id)
    }

    /// 流程能不能執行；不能時說明是哪個步驟
    pub fn check(&self) -> Result<(), String> {
        if self.nodes.is_empty() || self.nodes.len() > MAX_NODES {
            return Err(format!("a flow must have 1 to {MAX_NODES} steps"));
        }
        if self.edges.len() > MAX_EDGES {
            return Err(format!("a flow must have at most {MAX_EDGES} connections"));
        }
        if !(1..=MAX_RUNS).contains(&self.max_runs) {
            return Err(format!("max_runs must be 1 to {MAX_RUNS}"));
        }
        let by: BTreeMap<&str, &FlowNode> = self.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
        if by.len() != self.nodes.len() {
            return Err("two steps have the same id".into());
        }
        if !by.contains_key(self.start.as_str()) {
            return Err("the first step does not exist".into());
        }
        for n in &self.nodes {
            check_node(n)?;
        }
        let mut seen = BTreeSet::new();
        for e in &self.edges {
            let Some(from) = by.get(e.from.as_str()) else {
                return Err("a connection starts at a step that does not exist".into());
            };
            let name = from.name.as_str();
            if !matches!(e.to, To::End) && !by.contains_key(e.to.as_str()) {
                return Err(format!("step \"{name}\" connects to a step that does not exist"));
            }
            let when = e.when.as_ref().map(Label::as_str);
            if let Some(w) = when.filter(|w| !from.results().contains(w)) {
                return Err(format!("step \"{name}\" has no result \"{w}\""));
            }
            if !seen.insert((e.from.as_str(), e.to.as_str(), when)) {
                return Err(format!("step \"{name}\" has the same connection twice"));
            }
        }
        for n in &self.nodes {
            let (id, name) = (n.id.as_str(), n.name.as_str());
            if self.out(id).next().is_none() {
                return Err(format!("step \"{name}\" has no next step"));
            }
            for r in n.results() {
                if !self.out(id).any(|e| e.when.as_ref().is_none_or(|w| w.as_str() == r)) {
                    return Err(format!("step \"{name}\" has no next step for \"{r}\""));
                }
            }
        }
        let reach = self.reach();
        if let Some(n) = self.nodes.iter().find(|n| !reach.contains(n.id.as_str())) {
            return Err(format!("step \"{}\" is never reached", n.name.as_str()));
        }
        if !reach.contains(END) {
            return Err("the flow never reaches the end".into());
        }
        Ok(())
    }

    /// 從起點走得到的步驟 (含 [`END`])
    fn reach(&self) -> BTreeSet<&str> {
        let mut seen = BTreeSet::new();
        let mut queue = vec![self.start.as_str()];
        while let Some(id) = queue.pop() {
            if seen.insert(id) {
                queue.extend(self.out(id).map(|e| e.to.as_str()));
            }
        }
        seen
    }
}

fn check_node(n: &FlowNode) -> Result<(), String> {
    let name = n.name.as_str();
    let bad = |why: &str| Err(format!("step \"{name}\": {why}"));
    let agents: BTreeSet<&str> = n.agents.iter().map(Doer::as_str).collect();
    let outcomes: BTreeSet<&str> = n.outcomes.iter().map(Label::as_str).collect();
    if !n.human() && n.text.as_str().trim().is_empty() {
        return bad("say what to do");
    }
    if n.agents.len() > MAX_SEATS {
        return bad(&format!("at most {MAX_SEATS} agents"));
    }
    if agents.len() != n.agents.len() {
        return bad("the same agent twice");
    }
    if outcomes.len() != n.outcomes.len() {
        return bad("the same result twice");
    }
    if n.outcomes.len() == 1 || n.outcomes.len() > MAX_OUTCOMES {
        return bad(&format!("results must be none or 2 to {MAX_OUTCOMES}"));
    }
    if n.human() && !n.outcomes.is_empty() {
        return bad("your own step has fixed results");
    }
    if n.human() && n.edits {
        return bad("only a step done by agents can change the flow");
    }
    // 數票只分得出兩種結果
    let votes = n.agents.len() > 1 && !n.outcomes.is_empty();
    match n.need {
        _ if votes && n.outcomes.len() != 2 => bad("several agents choose between exactly 2 results"),
        None if votes => bad("say how many agents must agree"),
        Some(k) if votes && (1..=n.agents.len()).contains(&usize::from(k)) => pos(n),
        Some(_) if votes => bad("more agents must agree than there are"),
        Some(_) => bad("only a vote counts agreement"),
        None => pos(n),
    }
}

fn pos(n: &FlowNode) -> Result<(), String> {
    if n.x.abs() > MAX_POS || n.y.abs() > MAX_POS {
        return Err(format!("step \"{}\" is too far away", n.name.as_str()));
    }
    Ok(())
}

/// 不全是空白的文字
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct FlowText(Document<MAX_TEXT>);

impl FlowText {
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl<'de> Deserialize<'de> for FlowText {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let doc = Document::deserialize(d)?;
        if doc.as_str().trim().is_empty() {
            return Err(serde::de::Error::custom("empty"));
        }
        Ok(Self(doc))
    }
}

/// `flows.save`：新增 (沒有 `id`)，或修改 (`rev` 是讀到時的)
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FlowSave {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<Id>,
    pub name: Label,
    pub def: FlowDef,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FlowById {
    pub id: Id,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FlowStart {
    pub id: Id,
    pub text: FlowText,
    /// 從哪段對話開始：進度顯示在那段對話，結果交給它的 Agent
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<ChatId>,
}

/// 一次執行的動作
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub enum FlowDo {
    /// 人審：同意或退回
    Decide {
        node: Key,
        yes: bool,
        note: Document<MAX_DO>,
    },
    /// 失敗的再試一次、到上限的再給一次
    Retry {
        node: Key,
    },
    /// 不再等這一步，改走 `to`；停住時沒有 `node`
    Jump {
        node: Option<Key>,
        to: Key,
    },
    Stop {},
    Resume {},
    /// 改這一次的流程
    Edit {
        def: FlowDef,
        /// [`RunDetail::rev`]：讀到之後改過時拒絕
        rev: Key,
    },
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FlowAct {
    /// 執行的 id
    pub id: Id,
    #[serde(rename = "do")]
    pub act: FlowDo,
}

/// 存起來的流程 (清單；內容另外讀，一次全部帶會太大)
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FlowBrief {
    pub id: u64,
    pub rev: u64,
    pub name: String,
    pub steps: u32,
    pub updated_ms: i64,
    /// 縮圖；較舊的主機沒有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<FlowShape>,
}

/// 流程的樣子，只夠畫縮圖：不含步驟的名稱與要做的事
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FlowShape {
    /// 每個步驟的位置 (x, y)
    pub nodes: Vec<(i32, i32)>,
    /// 從第幾個步驟到第幾個；到「結束」為 None
    pub edges: Vec<(u8, Option<u8>)>,
    /// 做步驟的 Agent，依出現的順序，不重複
    pub agents: Vec<String>,
}

/// `flows.get`
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FlowView {
    pub id: u64,
    pub rev: u64,
    pub name: String,
    /// [`FlowDef`]；遮蔽秘密後可能超過它的長度，所以不再檢查
    pub def: Value,
    pub updated_ms: i64,
}

/// `flows.save` 的結果
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FlowSaved {
    pub id: u64,
    pub rev: u64,
}

/// `flows.restore`：把流程換回第 `to` 版；`rev` 是讀到時的
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FlowRestore {
    pub id: Id,
    pub rev: Id,
    pub to: Id,
}

/// 流程的一版
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FlowVersion {
    pub rev: u64,
    pub name: String,
    pub saved_ms: i64,
    /// 哪個 Agent 改的；你改的為 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// 和留著的前一版差在哪裡；最舊的一版為空
    pub changes: Vec<String>,
}

/// 一次執行的摘要
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RunView {
    pub id: u64,
    pub flow: u64,
    pub name: String,
    pub text: String,
    /// `running`、`waiting`、`limit`、`failed`、`stuck`、`done`、`stopped`
    pub status: String,
    pub created_ms: i64,
    pub updated_ms: i64,
    /// 從哪段對話開始的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    /// 由哪個 Agent 提出；你自己開始的為 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// 在等你回答權限詢問的步驟對話 (可能在其他主機)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks: Option<String>,
}

/// `flows.list`
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FlowList {
    pub flows: Vec<FlowBrief>,
    pub runs: Vec<RunView>,
}

/// 一個 Agent 在一步裡做的
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SeatView {
    pub agent: String,
    pub chat: Option<String>,
    /// 對話目前的狀態 (`waiting` 為等你回答權限詢問)
    pub chat_state: Option<String>,
    pub done: bool,
    pub outcome: Option<String>,
    pub text: String,
    /// 較舊的結果太多時不帶內容 (在對話裡看)
    pub cut: bool,
    pub error: Option<String>,
    /// 對話在哪台主機 (同 `ChatFlow::host`)；這台為 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// 在其他主機，現在連不上：連上後才會有進度
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
}

/// 走過的一步
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StepView {
    pub node: String,
    pub name: String,
    /// 第幾次
    pub nth: u32,
    /// `run`、`wait` (等你)、`limit`、`failed`、`done`、`left` (跳過)
    pub state: String,
    pub outcome: Option<String>,
    /// 你在人審寫的說明
    pub note: String,
    /// 這一步從哪些步驟來
    pub from: Vec<String>,
    pub seats: Vec<SeatView>,
    pub started_ms: i64,
    pub ended_ms: Option<i64>,
}

/// `flows.run`
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RunDetail {
    pub run: RunView,
    /// 這一次的流程 ([`FlowView::def`])
    pub def: Value,
    /// 流程內容的指紋
    pub rev: String,
    pub steps: Vec<StepView>,
    /// 走到結束的步驟
    pub ended: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(id: &str, agents: &[&str], outcomes: &[&str]) -> Value {
        json!({"id": id, "name": id, "agents": agents, "text": "x", "outcomes": outcomes,
               "need": (agents.len() > 1 && !outcomes.is_empty()).then_some(2),
               "all": false, "fresh": false, "x": 0, "y": 0})
    }
    fn edge(from: &str, to: &str, when: Option<&str>) -> Value {
        json!({"from": from, "to": to, "when": when})
    }
    fn looped() -> Value {
        json!({"start": "plan", "max_runs": 3,
            "nodes": [node("plan", &["a"], &[]), node("dev", &["b"], &[]), node("review", &["a", "b", "c"], &["ok", "back"]), node("me", &[], &[])],
            "edges": [edge("plan", "dev", None), edge("dev", "review", None), edge("review", "me", Some("ok")),
                      edge("review", "dev", Some("back")), edge("me", "end", Some("yes")), edge("me", "dev", Some("no"))]})
    }
    fn check(v: &Value) -> Result<(), String> {
        serde_json::from_value::<FlowDef>(v.clone())
            .map_err(|e| e.to_string())?
            .check()
    }

    #[test]
    fn valid_flows_round_trip() {
        let v = looped();
        check(&v).unwrap();
        let d: FlowDef = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(serde_json::to_value(&d).unwrap(), v);
        let mut v = looped();
        (v["nodes"][0]["edits"], v["nodes"][0]["by"]) = (json!(true), json!("a"));
        let d: FlowDef = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(serde_json::to_value(&d).unwrap(), v);
    }

    /// 縮圖：連線指到第幾個步驟、同樣兩端的只留一條、Agent 不重複，不帶文字
    #[test]
    fn the_shape_has_positions_and_agents_but_no_text() {
        let mut v = looped();
        v["nodes"][1]["x"] = json!(210);
        v["nodes"][1]["y"] = json!(-20);
        v["edges"].as_array_mut().unwrap().push(edge("me", "end", Some("no")));
        let d: FlowDef = serde_json::from_value(v).unwrap();
        let shape = serde_json::to_value(d.shape()).unwrap();
        assert_eq!(shape["nodes"][1], json!([210, -20]));
        assert_eq!(
            shape["edges"],
            json!([[0, 1], [1, 2], [2, 3], [2, 1], [3, null], [3, 1]])
        );
        assert_eq!(shape["agents"], json!(["a", "b", "c"]));
        assert_eq!(shape.as_object().unwrap().len(), 3);
        // 較舊的主機沒有這個欄位
        let old = json!({"id": 1, "rev": 1, "name": "x", "steps": 4, "updated_ms": 0});
        assert_eq!(serde_json::from_value::<FlowBrief>(old).unwrap().shape, None);
    }

    #[test]
    fn broken_flows_say_which_step() {
        type Change = fn(&mut Value);
        let cases: &[(Change, &str)] = &[
            (|v| v["start"] = json!("nope"), "first step"),
            (|v| v["max_runs"] = json!(0), "max_runs"),
            (|v| v["max_runs"] = json!(11), "max_runs"),
            (|v| v["nodes"][1]["id"] = json!("plan"), "same id"),
            (|v| v["edges"][0]["to"] = json!("nope"), "\"plan\" connects"),
            (|v| v["edges"][0]["from"] = json!("nope"), "starts at"),
            (|v| v["edges"][2]["when"] = json!("maybe"), "no result \"maybe\""),
            (|v| v["edges"][3]["when"] = json!("ok"), "no next step for \"back\""),
            (|v| v["edges"][4]["when"] = json!("no"), "\"me\""),
            (
                |v| v["edges"][1] = edge("dev", "end", None),
                "\"review\" is never reached",
            ),
            (|v| v["edges"][4]["to"] = json!("dev"), "never reaches the end"),
            (|v| v["nodes"][2]["need"] = json!(4), "more agents must agree"),
            (|v| v["nodes"][2]["need"] = Value::Null, "how many"),
            (|v| v["nodes"][0]["need"] = json!(1), "only a vote"),
            (|v| v["nodes"][2]["agents"] = json!(["a", "a"]), "same agent twice"),
            (|v| v["nodes"][0]["outcomes"] = json!(["one"]), "none or 2"),
            (|v| v["nodes"][3]["outcomes"] = json!(["a", "b"]), "fixed results"),
            (|v| v["nodes"][3]["edits"] = json!(true), "done by agents"),
            (|v| v["nodes"][0]["text"] = json!("  "), "say what to do"),
            (|v| v["nodes"][0]["x"] = json!(10_001), "too far"),
            (|v| v["nodes"][0]["x"] = json!(-10_001), "too far"),
            (
                |v| {
                    let e = v["edges"][0].clone();
                    v["edges"].as_array_mut().unwrap().push(e)
                },
                "twice",
            ),
            (|v| v["nodes"] = json!([]), "1 to 30"),
        ];
        for (change, want) in cases {
            let mut v = looped();
            change(&mut v);
            let e = check(&v).unwrap_err();
            assert!(e.contains(want), "{want}: {e}");
        }
    }

    /// 名稱、id、文字的變形：控制與隱藏字元、保留字、路徑、多的欄位
    #[test]
    fn hostile_values_are_rejected() {
        type Change = fn(&mut Value);
        let cases: &[Change] = &[
            |v| v["nodes"][0]["id"] = json!("end"),
            |v| v["nodes"][0]["id"] = json!("../x"),
            |v| v["nodes"][0]["id"] = json!("Plan"),
            |v| v["nodes"][0]["name"] = json!("a\nb"),
            |v| v["nodes"][0]["name"] = json!("a\u{202e}b"),
            |v| v["nodes"][0]["name"] = json!(" a"),
            |v| v["nodes"][0]["name"] = json!("x".repeat(41)),
            |v| v["nodes"][0]["agents"] = json!(["../main"]),
            |v| v["nodes"][0]["agents"] = json!(["vm/../main"]),
            |v| v["nodes"][0]["agents"] = json!(["vm/"]),
            |v| v["nodes"][0]["agents"] = json!(["/main"]),
            |v| v["nodes"][0]["agents"] = json!(["Vm/main"]),
            |v| v["nodes"][0]["agents"] = json!(["vm:*"]),
            |v| v["nodes"][0]["text"] = json!("x".repeat(4097)),
            |v| v["nodes"][0]["text"] = json!("a\u{200b}b"),
            |v| v["nodes"][0]["approve"] = json!(true),
            |v| v["nodes"][0]["edits"] = json!("true"),
            |v| v["nodes"][0]["by"] = json!("../a"),
            |v| v["human"] = json!(false),
            |v| v["max_runs"] = json!(256),
            |v| v["edges"][0]["to"] = json!("END"),
        ];
        for (i, change) in cases.iter().enumerate() {
            let mut v = looped();
            change(&mut v);
            assert!(serde_json::from_value::<FlowDef>(v).is_err(), "{i}");
        }
        for a in [
            json!({"id": 1, "do": {"action": "approve", "node": "me"}}),
            json!({"id": 1, "do": {"action": "decide", "node": "me", "yes": "true", "note": ""}}),
            json!({"id": 1, "do": {"action": "stop", "node": "me"}}),
            json!({"id": 0, "do": {"action": "stop"}}),
        ] {
            assert!(serde_json::from_value::<FlowAct>(a).is_err());
        }
        for t in ["", " \n", "a\u{202e}b"] {
            assert!(serde_json::from_value::<FlowStart>(json!({"id": 1, "text": t})).is_err());
        }
    }
}

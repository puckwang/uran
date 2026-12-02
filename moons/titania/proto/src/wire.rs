//! 控制通道 (core ⇄ titania) 的訊息：一行一個 JSON。
//!
//! | 方向 | 內容 |
//! |---|---|
//! | core → titania (第一行) | [`Init`] |
//! | titania → core | `{"id":N,"op":"<op>","actor":"<帳號>","args":{…}}` ([`Request`]) |
//! | core → titania | `{"id":N,"ok":true,"result":…}` 或 `{"id":N,"ok":false,"error":"…"}` ([`Reply`]) |
//!
//! core 只接受 [`Op`] 列出的 op；每個 op 的參數都是 `deny_unknown_fields` 的型別。

use std::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;

use crate::domain::Ecosystem;
use crate::settings::{ConfigCancel, ConfigSet, SecretSet};
use crate::text::{Invalid, TaskBody, TaskTitle, Username, check_text};

/// 每行上限
pub const MAX_LINE: usize = 1024 * 1024;
/// JavaScript 能精確表示的最大整數 (前端以 number 處理 ID)
pub const MAX_ID: u64 = (1 << 53) - 1;

/// core 在控制通道的第一行送出：登入資料與 TLS。只在 titania 記憶體中。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Init {
    pub user: Username,
    /// argon2id 的 PHC 字串
    pub password_hash: String,
    pub cert_pem: String,
    pub key_pem: String,
    pub port: u16,
}

impl fmt::Debug for Init {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Init")
            .field("user", &self.user)
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InitLine {
    pub init: Init,
}

/// 正整數 ID (1..=2^53-1)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Id(u64);

impl Id {
    pub fn new(v: u64) -> Result<Self, Invalid> {
        if (1..=MAX_ID).contains(&v) {
            Ok(Self(v))
        } else {
            Err(Invalid {
                field: "id",
                reason: "must be a positive integer",
            })
        }
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

impl<'de> Deserialize<'de> for Id {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Id::new(u64::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuditSource {
    /// 主機端操作 (`state/audit/`)
    Host,
    /// Task List 的狀態轉換
    Tasks,
}

/// 稽核查詢的關鍵字：0 到 100 個字元，規則同任務標題 (可為空)
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Query(String);

impl Query {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        if s.chars().count() > 100 {
            return Err(Invalid {
                field: "q",
                reason: "must be at most 100 characters",
            });
        }
        check_text("q", s, false)?;
        Ok(Self(s.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for Query {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Query::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

fn bounded<'de, D: Deserializer<'de>, const LO: u16, const HI: u16>(d: D) -> Result<u16, D::Error> {
    let v = u16::deserialize(d)?;
    if (LO..=HI).contains(&v) {
        Ok(v)
    } else {
        Err(serde::de::Error::custom("out of range"))
    }
}

/// 稽核查詢的每頁筆數 (前端的選項)
pub const AUDIT_PAGE_SIZES: [u16; 3] = [20, 50, 100];

fn page_size<'de, D: Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    let v = u16::deserialize(d)?;
    if AUDIT_PAGE_SIZES.contains(&v) {
        Ok(v)
    } else {
        Err(serde::de::Error::custom("must be 20, 50 or 100"))
    }
}

/// 網域、套件名稱：這裡只限制長度與字元集，完整規則 (`parse_web_domain`、`parse_package`) 由使用端套用。
/// 上限 254：清單上含子網域的項目是 `.` 加上最長 253 的網域
fn short_ascii<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if s.is_empty() || s.len() > 254 || !s.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(serde::de::Error::custom("invalid name"));
    }
    Ok(s)
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Empty {}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ListArgs {
    pub all: bool,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AddTask {
    pub title: TaskTitle,
    pub body: TaskBody,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ById {
    pub id: Id,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Decide {
    pub id: Id,
    pub approve: bool,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AuditQuery {
    pub source: AuditSource,
    #[serde(deserialize_with = "bounded::<_, 1, 90>")]
    pub days: u16,
    pub q: Query,
    #[serde(deserialize_with = "bounded::<_, 1, 1000>")]
    pub page: u16,
    /// 每頁筆數：只接受 [`AUDIT_PAGE_SIZES`]
    #[serde(deserialize_with = "page_size")]
    pub size: u16,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NetworkAllow {
    #[serde(deserialize_with = "short_ascii")]
    pub domain: String,
    pub include_subdomains: bool,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NetworkRemove {
    /// 清單上的原樣 (含子網域時以 `.` 開頭)
    #[serde(deserialize_with = "short_ascii")]
    pub domain: String,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub ecosystem: Ecosystem,
    #[serde(deserialize_with = "short_ascii")]
    pub name: String,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CspReport {
    /// 被違反的指令 (例如 `script-src-elem`)
    #[serde(deserialize_with = "short_ascii")]
    pub directive: String,
}

/// 登入失敗 (titania 驗證失敗後通知 core 寫稽核)：輸入的帳號 (已通過帳號規則) 與連續失敗次數
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LoginFailed {
    pub user: Username,
    #[serde(deserialize_with = "bounded::<_, 1, 10000>")]
    pub failures: u16,
}

/// core 接受的 op (白名單)。
#[derive(Debug, PartialEq, Eq)]
pub enum Op {
    Status(Empty),
    AgentsList(Empty),
    TasksList(ListArgs),
    TasksAdd(AddTask),
    TasksCancel(ById),
    ApprovalsList(ListArgs),
    ApprovalsDecide(Decide),
    AuditQuery(AuditQuery),
    NetworkList(Empty),
    NetworkAllow(NetworkAllow),
    NetworkRemove(NetworkRemove),
    PackagesList(Empty),
    PackagesAllow(Package),
    PackagesRemove(Package),
    SecretsStatus(Empty),
    /// 版本：uran 與 agent image 內的 Claude Code、Playwright、Chromium，agent image 的建置時間
    Version(Empty),
    /// 設定頁：所有鍵的目前值、是否可改、是否有提案 (不含 Secret)
    ConfigGet(Empty),
    /// 直接改的鍵寫入、待確認的鍵存成提案 (級別由 core 決定)；沒有套用提案的 op
    ConfigSet(ConfigSet),
    ConfigCancel(ConfigCancel),
    /// 寫入 4 個 Secret 之一 (不能讀出、不能刪除)
    SecretsSet(SecretSet),
    CspReport(CspReport),
    LoginFailed(LoginFailed),
}

impl Op {
    pub fn name(&self) -> &'static str {
        match self {
            Op::Status(_) => "status",
            Op::AgentsList(_) => "agents.list",
            Op::TasksList(_) => "tasks.list",
            Op::TasksAdd(_) => "tasks.add",
            Op::TasksCancel(_) => "tasks.cancel",
            Op::ApprovalsList(_) => "approvals.list",
            Op::ApprovalsDecide(_) => "approvals.decide",
            Op::AuditQuery(_) => "audit.query",
            Op::NetworkList(_) => "network.list",
            Op::NetworkAllow(_) => "network.allow",
            Op::NetworkRemove(_) => "network.remove",
            Op::PackagesList(_) => "packages.list",
            Op::PackagesAllow(_) => "packages.allow",
            Op::PackagesRemove(_) => "packages.remove",
            Op::SecretsStatus(_) => "secrets.status",
            Op::Version(_) => "version",
            Op::ConfigGet(_) => "config.get",
            Op::ConfigSet(_) => "config.set",
            Op::ConfigCancel(_) => "config.cancel",
            Op::SecretsSet(_) => "secrets.set",
            Op::CspReport(_) => "csp.report",
            Op::LoginFailed(_) => "login.failed",
        }
    }

    /// 寫入類 (要寫稽核)
    pub fn writes(&self) -> bool {
        matches!(
            self,
            Op::TasksAdd(_)
                | Op::TasksCancel(_)
                | Op::ApprovalsDecide(_)
                | Op::NetworkAllow(_)
                | Op::NetworkRemove(_)
                | Op::PackagesAllow(_)
                | Op::PackagesRemove(_)
                | Op::ConfigSet(_)
                | Op::ConfigCancel(_)
                | Op::SecretsSet(_)
        )
    }

    fn args_json(&self) -> serde_json::Value {
        let v = match self {
            Op::Status(a)
            | Op::AgentsList(a)
            | Op::NetworkList(a)
            | Op::PackagesList(a)
            | Op::SecretsStatus(a)
            | Op::Version(a)
            | Op::ConfigGet(a) => serde_json::to_value(a),
            Op::TasksList(a) | Op::ApprovalsList(a) => serde_json::to_value(a),
            Op::TasksAdd(a) => serde_json::to_value(a),
            Op::TasksCancel(a) => serde_json::to_value(a),
            Op::ApprovalsDecide(a) => serde_json::to_value(a),
            Op::AuditQuery(a) => serde_json::to_value(a),
            Op::NetworkAllow(a) => serde_json::to_value(a),
            Op::NetworkRemove(a) => serde_json::to_value(a),
            Op::PackagesAllow(a) | Op::PackagesRemove(a) => serde_json::to_value(a),
            Op::ConfigSet(a) => serde_json::to_value(a),
            Op::ConfigCancel(a) => serde_json::to_value(a),
            Op::SecretsSet(a) => serde_json::to_value(a),
            Op::CspReport(a) => serde_json::to_value(a),
            Op::LoginFailed(a) => serde_json::to_value(a),
        };
        v.unwrap_or(serde_json::Value::Null)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Request {
    pub id: u64,
    pub actor: Username,
    pub op: Op,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRequest<'a> {
    id: u64,
    op: &'a str,
    actor: Username,
    #[serde(borrow)]
    args: &'a RawValue,
}

fn args<T: DeserializeOwned>(raw: &RawValue) -> Result<T, Invalid> {
    // 參數一律是物件：serde 的 struct 也接受陣列 (依序填入)，這裡先排除
    if !raw.get().starts_with('{') {
        return Err(Invalid {
            field: "args",
            reason: "must be an object",
        });
    }
    serde_json::from_str(raw.get()).map_err(|_| Invalid {
        field: "args",
        reason: "fields or types do not match",
    })
}

impl Request {
    /// 解析一行請求：`id` 可解析時，錯誤也回傳 `id` (讓對方知道是哪個請求被拒)。
    pub fn parse(line: &[u8]) -> Result<Request, (Option<u64>, Invalid)> {
        let id_of = || {
            serde_json::from_slice::<serde_json::Value>(line)
                .ok()
                .and_then(|v| v.get("id")?.as_u64())
        };
        if line.len() > MAX_LINE || crate::json::depth_exceeds(line, crate::json::MAX_DEPTH) {
            return Err((
                id_of(),
                Invalid {
                    field: "request",
                    reason: "too large or nested too deeply",
                },
            ));
        }
        let raw: RawRequest = serde_json::from_slice(line).map_err(|_| {
            (
                id_of(),
                Invalid {
                    field: "request",
                    reason: "fields or types do not match",
                },
            )
        })?;
        let id = raw.id;
        let op = match raw.op {
            "status" => Op::Status(args(raw.args).map_err(|e| (Some(id), e))?),
            "agents.list" => Op::AgentsList(args(raw.args).map_err(|e| (Some(id), e))?),
            "tasks.list" => Op::TasksList(args(raw.args).map_err(|e| (Some(id), e))?),
            "tasks.add" => Op::TasksAdd(args(raw.args).map_err(|e| (Some(id), e))?),
            "tasks.cancel" => Op::TasksCancel(args(raw.args).map_err(|e| (Some(id), e))?),
            "approvals.list" => Op::ApprovalsList(args(raw.args).map_err(|e| (Some(id), e))?),
            "approvals.decide" => Op::ApprovalsDecide(args(raw.args).map_err(|e| (Some(id), e))?),
            "audit.query" => Op::AuditQuery(args(raw.args).map_err(|e| (Some(id), e))?),
            "network.list" => Op::NetworkList(args(raw.args).map_err(|e| (Some(id), e))?),
            "network.allow" => Op::NetworkAllow(args(raw.args).map_err(|e| (Some(id), e))?),
            "network.remove" => Op::NetworkRemove(args(raw.args).map_err(|e| (Some(id), e))?),
            "packages.list" => Op::PackagesList(args(raw.args).map_err(|e| (Some(id), e))?),
            "packages.allow" => Op::PackagesAllow(args(raw.args).map_err(|e| (Some(id), e))?),
            "packages.remove" => Op::PackagesRemove(args(raw.args).map_err(|e| (Some(id), e))?),
            "secrets.status" => Op::SecretsStatus(args(raw.args).map_err(|e| (Some(id), e))?),
            "version" => Op::Version(args(raw.args).map_err(|e| (Some(id), e))?),
            "config.get" => Op::ConfigGet(args(raw.args).map_err(|e| (Some(id), e))?),
            "config.set" => Op::ConfigSet(args(raw.args).map_err(|e| (Some(id), e))?),
            "config.cancel" => Op::ConfigCancel(args(raw.args).map_err(|e| (Some(id), e))?),
            "secrets.set" => Op::SecretsSet(args(raw.args).map_err(|e| (Some(id), e))?),
            "csp.report" => Op::CspReport(args(raw.args).map_err(|e| (Some(id), e))?),
            "login.failed" => Op::LoginFailed(args(raw.args).map_err(|e| (Some(id), e))?),
            _ => {
                return Err((
                    Some(id),
                    Invalid {
                        field: "op",
                        reason: "not allowed",
                    },
                ));
            }
        };
        Ok(Request {
            id,
            actor: raw.actor,
            op,
        })
    }

    pub fn to_line(&self) -> String {
        serde_json::json!({
            "id": self.id,
            "op": self.op.name(),
            "actor": self.actor.as_str(),
            "args": self.op.args_json(),
        })
        .to_string()
    }
}

/// core 的回覆
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

// ---- 結果 (core 產生，titania 嚴格解析) ----

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ServiceView {
    pub name: String,
    /// `running`、`stopped`、`missing`
    pub state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct TaskCounts {
    pub queued: u64,
    pub claimed: u64,
    pub done_today: u64,
    pub failed_today: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StatusView {
    pub services: Vec<ServiceView>,
    pub tasks: TaskCounts,
    pub approvals_pending: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TaskView {
    pub id: u64,
    pub title: String,
    pub body: String,
    /// `queued`、`claimed`、`done`、`failed`、`cancelled`
    pub status: String,
    pub source: String,
    pub agent: Option<String>,
    pub untrusted: bool,
    pub created: String,
    pub updated: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ApprovalView {
    pub id: u64,
    pub action: String,
    pub agent: String,
    pub task_id: u64,
    pub summary: String,
    /// `pending`、`approved`、`denied`、`used`、`expired`
    pub status: String,
    pub created: String,
    pub expires: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AgentView {
    pub name: String,
    /// `waiting` (有待核准)、`working` (有 claim 的任務)、`session` (開著 `uran agent` session)、`idle`
    pub state: String,
    pub task_id: Option<u64>,
    pub task_title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AuditEntry {
    pub ts: String,
    pub event: String,
    /// 其他欄位 (`key=value`，已遮蔽秘密)
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AuditPage {
    pub entries: Vec<AuditEntry>,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NetworkEntry {
    /// 清單上的原樣 (含子網域時以 `.` 開頭)
    pub domain: String,
    pub include_subdomains: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PackageEntry {
    pub ecosystem: Ecosystem,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VersionView {
    pub uran: String,
    /// 以下取自執行中的 agent 容器；容器沒在執行或格式不符時為 `None`
    pub claude_code: Option<String>,
    pub playwright: Option<String>,
    pub chromium: Option<String>,
    /// agent image 的建置時間 (epoch 毫秒)；image 不存在時為 `None`
    pub agent_image_built_ms: Option<i64>,
    /// 超過 `agent.image_max_age_days` 時為已建置的天數 (與 `uran start` 的提醒同一規則)
    pub agent_image_stale_days: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SecretView {
    pub name: String,
    pub set: bool,
    pub updated: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Created {
    pub id: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(line: &str) -> Request {
        Request::parse(line.as_bytes()).unwrap_or_else(|e| panic!("{line}: {e:?}"))
    }

    fn rejected(line: &str) {
        assert!(Request::parse(line.as_bytes()).is_err(), "{line}");
    }

    #[test]
    fn requests_round_trip() {
        let lines = [
            r#"{"id":1,"op":"status","actor":"uran","args":{}}"#,
            r#"{"id":2,"op":"tasks.list","actor":"uran","args":{"all":true}}"#,
            r#"{"id":3,"op":"tasks.add","actor":"uran","args":{"title":"修 bug","body":"a\nb"}}"#,
            r#"{"id":4,"op":"tasks.cancel","actor":"uran","args":{"id":12}}"#,
            r#"{"id":5,"op":"approvals.decide","actor":"uran","args":{"id":3,"approve":false}}"#,
            r#"{"id":6,"op":"audit.query","actor":"uran","args":{"source":"host","days":7,"q":"","page":1,"size":20}}"#,
            r#"{"id":7,"op":"network.allow","actor":"uran","args":{"domain":"pypi.org","include_subdomains":false}}"#,
            r#"{"id":8,"op":"packages.remove","actor":"uran","args":{"ecosystem":"npm","name":"react"}}"#,
            r#"{"id":9,"op":"csp.report","actor":"uran","args":{"directive":"script-src-elem"}}"#,
            r#"{"id":10,"op":"config.get","actor":"uran","args":{}}"#,
            r#"{"id":11,"op":"config.set","actor":"uran","args":{"changes":[{"key":"agent.memory","value":"16g"},{"key":"workspace","value":null},{"key":"gitlab.groups","value":["a/b"]},{"key":"auto.max_agents","value":2},{"key":"agent.telemetry","value":false}]}}"#,
            r#"{"id":12,"op":"config.cancel","actor":"uran","args":{"key":"gitlab.url"}}"#,
            r#"{"id":13,"op":"secrets.set","actor":"uran","args":{"name":"gitlab-bot-token","value":"glpat-x"}}"#,
            r#"{"id":14,"op":"version","actor":"uran","args":{}}"#,
        ];
        for l in lines {
            let r = ok(l);
            assert_eq!(Request::parse(r.to_line().as_bytes()).unwrap(), r);
        }
    }

    #[test]
    fn requests_are_strict() {
        for l in [
            // 不在白名單的 op
            r#"{"id":1,"op":"secrets.set","actor":"uran","args":{"name":"web-password","value":"x"}}"#,
            r#"{"id":1,"op":"secrets.set","actor":"uran","args":{"name":"github","value":"a b"}}"#,
            r#"{"id":1,"op":"secrets.set","actor":"uran","args":{"name":"github"}}"#,
            r#"{"id":1,"op":"secrets.unset","actor":"uran","args":{"name":"github"}}"#,
            r#"{"id":1,"op":"secrets.get","actor":"uran","args":{"name":"github"}}"#,
            r#"{"id":1,"op":"config.confirm","actor":"uran","args":{"key":"workspace"}}"#,
            r#"{"id":1,"op":"config.apply","actor":"uran","args":{"key":"workspace"}}"#,
            r#"{"id":1,"op":"config.set","actor":"uran","args":{"changes":[{"key":"gitlab.URL","value":"https://x.example"}]}}"#,
            r#"{"id":1,"op":"config.set","actor":"uran","args":{"changes":[["agent.memory","8g"]]}}"#,
            r#"{"id":1,"op":"config.cancel","actor":"uran","args":{"key":"workspace","id":"x"}}"#,
            r#"{"id":1,"op":"start","actor":"uran","args":{}}"#,
            r#"{"id":1,"op":"STATUS","actor":"uran","args":{}}"#,
            r#"{"id":1,"op":"status ","actor":"uran","args":{}}"#,
            // 多欄位、缺欄位、重複的 key
            r#"{"id":1,"op":"status","actor":"uran","args":{},"x":1}"#,
            r#"{"id":1,"op":"status","actor":"uran","args":{"x":1}}"#,
            r#"{"id":1,"op":"status","actor":"uran"}"#,
            r#"{"id":1,"op":"status","op":"status","actor":"uran","args":{}}"#,
            r#"{"id":1,"op":"tasks.list","actor":"uran","args":{"all":true,"all":false}}"#,
            // 型別
            r#"{"id":"1","op":"status","actor":"uran","args":{}}"#,
            r#"{"id":1,"op":"tasks.list","actor":"uran","args":{"all":"true"}}"#,
            r#"{"id":1,"op":"tasks.list","actor":"uran","args":{"all":1}}"#,
            r#"{"id":1,"op":"tasks.cancel","actor":"uran","args":{"id":0}}"#,
            r#"{"id":1,"op":"tasks.cancel","actor":"uran","args":{"id":-1}}"#,
            r#"{"id":1,"op":"tasks.cancel","actor":"uran","args":{"id":9007199254740992}}"#,
            r#"{"id":1,"op":"tasks.cancel","actor":"uran","args":{"id":1.5}}"#,
            r#"{"id":1,"op":"status","actor":"uran","args":[]}"#,
            r#"{"id":1,"op":"status","actor":"uran","args":null}"#,
            r#"{"id":1,"op":"tasks.list","actor":"uran","args":[true]}"#,
            // 帳號
            r#"{"id":1,"op":"status","actor":"Uran","args":{}}"#,
            r#"{"id":1,"op":"status","actor":"","args":{}}"#,
            // 文字
            r#"{"id":1,"op":"tasks.add","actor":"uran","args":{"title":"a\u202eb","body":""}}"#,
            r#"{"id":1,"op":"tasks.add","actor":"uran","args":{"title":"","body":""}}"#,
            r#"{"id":1,"op":"tasks.add","actor":"uran","args":{"title":"a","body":"x\r\ny"}}"#,
            // 範圍
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"host","days":0,"q":"","page":1,"size":50}}"#,
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"host","days":91,"q":"","page":1,"size":50}}"#,
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"egress","days":1,"q":"","page":1,"size":50}}"#,
            r#"{"id":1,"op":"audit.query","actor":"uran","args":{"source":"host","days":1,"q":"","page":1001,"size":50}}"#,
            r#"{"id":1,"op":"network.allow","actor":"uran","args":{"domain":"a b.com","include_subdomains":false}}"#,
            r#"{"id":1,"op":"network.allow","actor":"uran","args":{"domain":"","include_subdomains":false}}"#,
            r#"{"id":1,"op":"packages.allow","actor":"uran","args":{"ecosystem":"maven","name":"x"}}"#,
            // 巢狀過深、不是 JSON
            r#"{"id":1,"op":"status","actor":"uran","args":{"a":[[[[[[[[[1]]]]]]]]]}}"#,
            "not json",
            "",
        ] {
            rejected(l);
        }
    }

    #[test]
    fn audit_page_size_is_one_of_the_options() {
        let line = |size: &str| {
            format!(
                r#"{{"id":1,"op":"audit.query","actor":"uran","args":{{"source":"host","days":1,"q":"","page":1{size}}}}}"#
            )
        };
        for size in AUDIT_PAGE_SIZES {
            let r = ok(&line(&format!(r#","size":{size}"#)));
            match r.op {
                Op::AuditQuery(q) => assert_eq!(q.size, size),
                other => panic!("{other:?}"),
            }
        }
        // 繞過：範圍外、鄰近值、型別混淆、重複的 key、缺少
        for bad in [
            r#","size":0"#,
            r#","size":19"#,
            r#","size":21"#,
            r#","size":49"#,
            r#","size":51"#,
            r#","size":99"#,
            r#","size":101"#,
            r#","size":1000"#,
            r#","size":65556"#,
            r#","size":-50"#,
            r#","size":50.0"#,
            r#","size":5e1"#,
            r#","size":"50""#,
            r#","size":null"#,
            r#","size":[50]"#,
            r#","size":50,"size":50"#,
            r#","size":20,"size":50"#,
            r#","Size":50"#,
            "",
        ] {
            rejected(&line(bad));
        }
    }

    #[test]
    fn rejected_requests_keep_their_id() {
        let e = Request::parse(br#"{"id":7,"op":"nope","actor":"uran","args":{}}"#).unwrap_err();
        assert_eq!(e.0, Some(7));
        let e = Request::parse(b"garbage").unwrap_err();
        assert_eq!(e.0, None);
    }

    #[test]
    fn writes_are_classified() {
        assert!(
            ok(r#"{"id":1,"op":"tasks.add","actor":"uran","args":{"title":"a","body":""}}"#)
                .op
                .writes()
        );
        assert!(!ok(r#"{"id":1,"op":"status","actor":"uran","args":{}}"#).op.writes());
    }

    #[test]
    fn init_debug_hides_secrets() {
        let init = Init {
            user: Username::parse("uran").unwrap(),
            password_hash: "$argon2id$secret".into(),
            cert_pem: "CERT".into(),
            key_pem: "PRIVATE KEY".into(),
            port: 1781,
        };
        let s = format!("{init:?}");
        assert!(!s.contains("argon2") && !s.contains("PRIVATE"), "{s}");
    }

    #[test]
    fn views_reject_unknown_fields() {
        assert!(
            serde_json::from_str::<TaskCounts>(r#"{"queued":1,"claimed":0,"done_today":0,"failed_today":0}"#).is_ok()
        );
        assert!(
            serde_json::from_str::<TaskCounts>(r#"{"queued":1,"claimed":0,"done_today":0,"failed_today":0,"x":1}"#)
                .is_err()
        );
    }

    #[test]
    fn network_remove_accepts_the_longest_subdomain_entry() {
        let body = format!(
            "{}.{}.{}.{}",
            "a".repeat(63),
            "b".repeat(63),
            "c".repeat(63),
            "d".repeat(61)
        );
        assert_eq!(body.len(), 253);
        let line = |d: &str| format!(r#"{{"id":1,"op":"network.remove","actor":"uran","args":{{"domain":"{d}"}}}}"#);
        ok(&line(&format!(".{body}")));
        rejected(&line(&format!("..{body}")));
    }
}

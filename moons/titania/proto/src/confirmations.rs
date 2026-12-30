//! 追認 (`docs/web/confirmations.md`)：`confirmations.*` 的參數與結果。

use serde::{Deserialize, Deserializer, Serialize};

use crate::agents::{Document, Name};
use crate::wire::Id;

/// 「改成…」的上限 (bytes)
pub const MAX_ANSWER: usize = 2000;
/// 一次處理的上限：`act` 為全部未回答的上限，`change` 為一段對話的上限
pub const MAX_ACT: usize = 200;
pub const MAX_CHANGE: usize = 20;

/// 使用者要改成什麼：1..=2000 bytes，可換行，不全是空白
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct AnswerText(Document<MAX_ANSWER>);

impl AnswerText {
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl<'de> Deserialize<'de> for AnswerText {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let doc = Document::deserialize(d)?;
        if doc.as_str().trim().is_empty() {
            return Err(serde::de::Error::custom("empty"));
        }
        Ok(Self(doc))
    }
}

/// 1 到 `max` 個，id 不重複
fn unique(ids: impl ExactSizeIterator<Item = u64>, max: usize) -> Result<(), &'static str> {
    if ids.len() == 0 || ids.len() > max {
        return Err("wrong number of items");
    }
    let mut seen = std::collections::BTreeSet::new();
    for id in ids {
        if !seen.insert(id) {
            return Err("duplicate id");
        }
    }
    Ok(())
}

fn ids<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Id>, D::Error> {
    let v = Vec::<Id>::deserialize(d)?;
    unique(v.iter().map(|i| i.get()), MAX_ACT).map_err(serde::de::Error::custom)?;
    Ok(v)
}

fn items<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<ChangeItem>, D::Error> {
    let v = Vec::<ChangeItem>::deserialize(d)?;
    unique(v.iter().map(|i| i.id.get()), MAX_CHANGE).map_err(serde::de::Error::custom)?;
    Ok(v)
}

/// `reopen`：移回未回答、取消還沒送出的修改、找回已撤回的
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ConfirmDo {
    Agree,
    Later,
    Reopen,
}

/// `confirmations.act`
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ConfirmAct {
    #[serde(deserialize_with = "ids")]
    pub ids: Vec<Id>,
    pub action: ConfirmDo,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChangeItem {
    pub id: Id,
    pub text: AnswerText,
}

/// `confirmations.change`：同一段對話的修改一次送出
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ConfirmChange {
    #[serde(deserialize_with = "items")]
    pub items: Vec<ChangeItem>,
    /// 同意取消封存這段對話 (任務已結束時一併重新開啟)
    pub reopen: bool,
    /// 不能送回原對話時，帶進這個 Agent 的新對話
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<Name>,
}

/// `confirmations.change` 的結果：送到哪段對話
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ConfirmChanged {
    pub chat: String,
}

/// `confirmations.context`
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ConfirmById {
    pub id: Id,
}

/// `confirmations.context` 的結果；對話已刪除、找不到那一刻時沒有 `moment`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MomentView {
    pub moment: Option<Moment>,
}

/// Agent 做決定的那一刻
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Moment {
    /// 記下它的對話與事件的序號
    pub chat: String,
    pub seq: u64,
    /// 那個回合中，決定之前說的 (由舊到新)
    pub said: Vec<SaidView>,
    /// 同一個回合以 `Edit`、`Write` 改的檔案；用指令改的不在內
    pub edits: Vec<EditView>,
    /// `edits` 只有與相關檔案相符的；否則是整個回合的
    pub related: bool,
    /// 還有太多或太長、沒列出的修改
    pub more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SaidView {
    /// 使用者說的；否則是 Agent (Thread 收到的主對話訊息也算)
    pub user: bool,
    pub text: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EditView {
    pub path: String,
    /// 原本的內容；整個檔案寫入時沒有
    pub old: Option<String>,
    pub new: String,
    pub truncated: bool,
}

/// 沒有採用的作法
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OtherView {
    pub name: String,
    pub note: String,
}

/// 一筆追認
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ConfirmationView {
    pub id: u64,
    /// `open`、`sending`、`later`、`agreed`、`changed`、`withdrawn`
    pub state: String,
    pub agent: String,
    pub question: String,
    pub chose: String,
    pub undo: String,
    /// 為什麼這樣決定；之前記下的沒有
    pub why: Option<String>,
    pub others: Vec<OtherView>,
    /// 相關的檔案、commit、MR、Issue (Agent 寫的，前端只依格式做成連結)
    pub refs: Vec<String>,
    /// 由哪段對話讀相關的檔案：記下它的那段，已刪除時為答案送回的；都刪除時沒有
    pub files: Option<String>,
    /// 這段對話是 Thread 時：最上層主對話的標題
    pub lead: Option<String>,
    /// 你要改成的內容 (送出中、已改，或送不出去時保留的)
    pub answer: Option<String>,
    /// 撤回或送不出去的原因
    pub note: Option<String>,
    pub untrusted: bool,
    /// 相同的問題提出過幾次
    pub times: u32,
    pub created_ms: i64,
    pub updated_ms: i64,
    /// 答案送回的對話與它的標題
    pub chat: String,
    pub title: String,
    /// 對話的狀態；已刪除時沒有
    pub chat_state: Option<String>,
    /// 這段對話與它上面的主對話，由下往上 (已刪除時只有它自己與最上層的)
    pub path: Vec<String>,
    /// 帶進新對話的：原本的對話與它上面的主對話 (核准與 merge 的提醒仍比對它們)；沒帶過的為空
    pub from: Vec<String>,
    /// `path` 中各對話目前的任務，加上記下時的任務
    pub tasks: Vec<u64>,
    /// 「改成…」怎麼送：`send` 直接送、`reopen` 要先取消封存、`new` 只能開新對話、`none` 不能送
    pub route: String,
    /// 取消封存時會一併重新開啟的任務
    pub reopens_task: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn act_and_change_are_strict() {
        let act = |s: &str| serde_json::from_str::<ConfirmAct>(s);
        assert!(act(r#"{"ids":[1,2],"action":"agree"}"#).is_ok());
        for bad in [
            r#"{"ids":[],"action":"agree"}"#,
            r#"{"ids":[1,1],"action":"agree"}"#,
            r#"{"ids":[0],"action":"agree"}"#,
            r#"{"ids":[-1],"action":"agree"}"#,
            r#"{"ids":["1"],"action":"agree"}"#,
            r#"{"ids":[1],"action":"Agree"}"#,
            r#"{"ids":[1],"action":"withdraw"}"#,
            r#"{"ids":[1],"action":"agree","agent":"main"}"#,
        ] {
            assert!(act(bad).is_err(), "{bad}");
        }
        let all: Vec<u64> = (1..=MAX_ACT as u64 + 1).collect();
        assert!(act(&format!(r#"{{"ids":{:?},"action":"later"}}"#, &all[..MAX_ACT])).is_ok());
        assert!(act(&format!(r#"{{"ids":{all:?},"action":"later"}}"#)).is_err());

        let change = |s: &str| serde_json::from_str::<ConfirmChange>(s);
        let ok = r#"{"items":[{"id":1,"text":"60 分鐘\n管理者 30"}],"reopen":false}"#;
        assert!(change(ok).is_ok());
        assert!(change(&ok.replace("}],", r#"}],"agent":"main","#)).is_ok());
        for (from, to) in [
            (r#""reopen":false"#, r#""reopen":0"#),
            (r#","reopen":false"#, ""),
            ("60 分鐘", "a\u{202e}b"),
            ("60 分鐘", r"a\u0000b"),
            (r#""text":"60 分鐘\n管理者 30""#, r#""text":" \n ""#),
            (
                r#"{"id":1,"text":"60 分鐘\n管理者 30"}"#,
                r#"{"id":1,"text":"a"},{"id":1,"text":"b"}"#,
            ),
            (r#"{"id":1,"text":"60 分鐘\n管理者 30"}"#, ""),
            ("}],", r#"}],"agent":"../main","#),
        ] {
            assert!(change(&ok.replace(from, to)).is_err(), "{to}");
        }
        assert!(change(&ok.replace("60 分鐘", &"x".repeat(MAX_ANSWER))).is_err());
    }
}

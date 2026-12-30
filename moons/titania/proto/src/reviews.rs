//! 送出前的審核 (`docs/web/reviews.md`)：`reviews.*` 的參數與結果。

use serde::{Deserialize, Deserializer, Serialize};

use crate::review::ReplyText;
use crate::wire::Id;

/// 一次送出的上限
pub const MAX_SUBMIT: usize = 200;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    Send,
    Drop,
}

/// `reviews.decide`：記下決定；`text` 省略時不改內容
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReviewDecide {
    pub id: Id,
    /// 省略為還沒決定
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<Choice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<ReplyText>,
    /// label、reviewer 的變更要留下的項目；省略時不改
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep: Option<Keep>,
}

/// 一次變更最多幾項 (label 或 reviewer 的加與移除合計，寬於 core 的上限)
pub const MAX_KEEP: usize = 100;

/// 留下的項目：在 `ReviewChange` 的 `add`、`remove` 中的順序
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Keep {
    #[serde(deserialize_with = "places")]
    pub add: Vec<u8>,
    #[serde(deserialize_with = "places")]
    pub remove: Vec<u8>,
}

/// 遞增、不重複
fn places<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
    let v = Vec::<u8>::deserialize(d)?;
    if v.len() > MAX_KEEP || !v.windows(2).all(|w| w[0] < w[1]) {
        return Err(serde::de::Error::custom("wrong items"));
    }
    Ok(v)
}

/// `reviews.decide` 的結果：新的版本，送出時附上
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReviewDecided {
    pub updated_ms: i64,
}

/// 使用者看過的一則：`updated_ms` 不同表示之後改過，不送出
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Seen {
    pub id: Id,
    pub updated_ms: i64,
}

fn seen<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Seen>, D::Error> {
    let v = Vec::<Seen>::deserialize(d)?;
    if v.is_empty() || v.len() > MAX_SUBMIT {
        return Err(serde::de::Error::custom("wrong number of items"));
    }
    let mut ids = std::collections::BTreeSet::new();
    if !v.iter().all(|s| ids.insert(s.id.get())) {
        return Err(serde::de::Error::custom("duplicate id"));
    }
    Ok(v)
}

/// `reviews.submit`：決定好的一次處理，`send` 的送到 GitLab，`drop` 的不送
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReviewSubmit {
    #[serde(deserialize_with = "seen")]
    pub items: Vec<Seen>,
}

/// 變更中的一項
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChangeItem {
    pub name: String,
    /// 使用者留下的 (沒決定過的都留下)
    pub keep: bool,
    /// 加上後 bot 會開始工作
    pub starts: bool,
}

/// label 或 reviewer 的變更
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReviewChange {
    pub add: Vec<ChangeItem>,
    pub remove: Vec<ChangeItem>,
}

/// 一則等使用者審核的留言或變更
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReviewView {
    pub id: u64,
    pub agent: String,
    /// 寫這則留言的對話
    pub chat: Option<String>,
    /// 那段對話的標題；已刪除時沒有
    pub title: Option<String>,
    /// `mr`、`issue`
    pub kind: String,
    pub project_id: u64,
    pub path: String,
    pub iid: u64,
    /// `comment`、`request_changes`、`reviewed` (審查的總結)、`labels`、`reviewers`
    pub source: String,
    /// 程式碼行上的留言
    pub file: Option<String>,
    pub line: Option<u64>,
    /// 行號是修改前的
    pub old_side: bool,
    /// 回覆的討論串，或回覆的那則留言
    pub discussion: Option<String>,
    pub reply_to: Option<u64>,
    /// `labels`、`reviewers` 才有
    pub change: Option<ReviewChange>,
    /// markdown；使用者改過時為改過的 (遮蔽秘密)
    pub body: String,
    pub edited: bool,
    pub choice: Option<Choice>,
    /// `open`；`sending` (已按送出，等 daemon 送到 GitLab)；最近處理完的 `sent`、`dropped`
    pub state: String,
    /// 沒送出的原因
    pub note: Option<String>,
    /// 為什麼提出，只給使用者看；之前存下的、Agent 沒寫的沒有
    pub why: Option<String>,
    /// 相關的檔案、commit、MR、Issue (Agent 寫的，前端只依格式做成連結)
    pub refs: Vec<String>,
    pub created_ms: i64,
    pub updated_ms: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submit_is_strict() {
        let de = |s: &str| serde_json::from_str::<ReviewSubmit>(s).is_ok();
        assert!(de(r#"{"items":[{"id":1,"updated_ms":5},{"id":2,"updated_ms":5}]}"#));
        for bad in [
            r#"{"items":[]}"#,
            r#"{"items":[{"id":1,"updated_ms":5},{"id":1,"updated_ms":6}]}"#,
            r#"{"items":[{"id":0,"updated_ms":5}]}"#,
            r#"{"items":[{"id":-1,"updated_ms":5}]}"#,
            r#"{"items":[{"id":"1","updated_ms":5}]}"#,
            r#"{"items":[{"id":1}]}"#,
            r#"{"items":[{"id":1,"updated_ms":5,"force":true}]}"#,
            r#"{"items":[{"id":1,"updated_ms":5}],"all":true}"#,
            r#"{}"#,
        ] {
            assert!(!de(bad), "{bad}");
        }
        let many: Vec<_> = (1..=MAX_SUBMIT + 1)
            .map(|i| serde_json::json!({"id": i, "updated_ms": 1}))
            .collect();
        assert!(!de(&serde_json::json!({"items": many}).to_string()));
    }

    #[test]
    fn decide_is_strict() {
        let de = |s: &str| serde_json::from_str::<ReviewDecide>(s).is_ok();
        assert!(de(r#"{"id":1,"choice":"send"}"#) && de(r#"{"id":1}"#) && de(r#"{"id":1,"choice":"drop","text":"a"}"#));
        assert!(de(r#"{"id":1,"choice":"send","keep":{"add":[0,2],"remove":[]}}"#));
        for bad in [
            r#"{"choice":"send"}"#,
            r#"{"id":1,"choice":"SEND"}"#,
            r#"{"id":1,"choice":"sent"}"#,
            r#"{"id":1,"text":" "}"#,
            r#"{"id":1,"text":"a\u202eb"}"#,
            r#"{"id":1,"choice":"send","choice":"drop"}"#,
            r#"{"id":1,"state":"queued"}"#,
            r#"{"id":1,"keep":{"add":[0]}}"#,
            r#"{"id":1,"keep":{"add":[0,0],"remove":[]}}"#,
            r#"{"id":1,"keep":{"add":[1,0],"remove":[]}}"#,
            r#"{"id":1,"keep":{"add":[-1],"remove":[]}}"#,
            r#"{"id":1,"keep":{"add":[256],"remove":[]}}"#,
            r#"{"id":1,"keep":{"add":["security"],"remove":[]}}"#,
            r#"{"id":1,"keep":{"add":[],"remove":[],"also":["uran"]}}"#,
        ] {
            assert!(!de(bad), "{bad}");
        }
    }
}

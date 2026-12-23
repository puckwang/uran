//! GitLab 留言的事前審查：bot 的 draft note (`gitlab.mr.comment_draft`) 與 agent 提出的回覆 (`propose_reply`)。

use serde::{Deserialize, Deserializer, Serialize};

use crate::agents::Document;
use crate::wire::Id;

/// 回覆的上限 (bytes)：agent 提出的與使用者編輯後的相同
pub const MAX_REPLY: usize = 64 * 1024;

/// 使用者編輯後的回覆：1..=64 KiB，可換行與 tab，不含其他控制、bidi、零寬字元，NFC，不全是空白
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ReplyText(Document<MAX_REPLY>);

impl ReplyText {
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl<'de> Deserialize<'de> for ReplyText {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let doc = Document::deserialize(d)?;
        if doc.as_str().trim().is_empty() {
            return Err(serde::de::Error::custom("empty"));
        }
        Ok(Self(doc))
    }
}

/// 警告最多列出幾處
pub const MAX_KEY_HITS: usize = 20;

/// 使用者送出的文字中一處像 key 的內容 (不含內容本身)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct KeyHit {
    /// `body`、`title`、`description`
    pub field: String,
    /// 第幾行 (1 起算)
    pub line: u64,
    /// 類別：key 的前綴 (`glpat-` 等) 或 `PRIVATE KEY`
    pub kind: String,
}

/// 還沒送出：使用者送出的文字含 key 形狀，確認後以同一份內容加上 `confirm` 重送
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct KeyWarning {
    /// 內容與目標的 SHA-256：只對這一份有效，改過就要重新確認
    pub confirm: String,
    /// 最多 [`MAX_KEY_HITS`] 處
    pub hits: Vec<KeyHit>,
    pub total: u64,
}

/// WebUI 列出的 draft note 的上限，也是一次送出的上限 (使用者只能送出看過的 draft；與 oberon 相同)
pub const MAX_DRAFTS_SHOWN: usize = 20;

/// `tasks.draft_publish` 送出的 draft note id：使用者在清單上看過的 (1..=[`MAX_DRAFTS_SHOWN`] 個正整數，不可重複)。
/// core 經 oberon 確認每個都屬於這個 MR，否則整批拒絕
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct DraftIds(Vec<Id>);

impl DraftIds {
    pub fn new(ids: Vec<Id>) -> Result<Self, String> {
        if ids.is_empty() || ids.len() > MAX_DRAFTS_SHOWN {
            return Err(format!("draft_ids must have 1 to {MAX_DRAFTS_SHOWN} ids"));
        }
        let mut seen = std::collections::BTreeSet::new();
        if !ids.iter().all(|i| seen.insert(i.get())) {
            return Err("draft_ids must not repeat".into());
        }
        Ok(Self(ids))
    }

    pub fn get(&self) -> Vec<u64> {
        self.0.iter().map(|i| i.get()).collect()
    }
}

impl<'de> Deserialize<'de> for DraftIds {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        DraftIds::new(Vec::<Id>::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// `tasks.draft_publish`：MR 任務與要送出的 draft note
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DraftPublish {
    pub id: Id,
    pub draft_ids: DraftIds,
}

/// `tasks.draft_delete`：MR 任務與 bot 的 draft note id (core 再經 oberon 確認屬於這個 MR)
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DraftDelete {
    pub id: Id,
    pub draft_id: Id,
}

/// `tasks.drafts` 的結果：bot 在 MR 上的 draft note
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DraftList {
    /// GitLab 上的總數 (`drafts` 最多 [`MAX_DRAFTS_SHOWN`] 則)
    pub total: u64,
    pub drafts: Vec<DraftView>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DraftView {
    pub id: u64,
    /// 內容 (遮蔽秘密、隱藏字元換掉；前端只以純文字顯示)
    pub note: String,
    /// 內容超過顯示上限被截斷
    pub truncated: bool,
    /// 程式碼行上的 draft：檔案與行號
    pub path: Option<String>,
    pub line: Option<u64>,
    /// 回在既有的 thread
    pub reply: bool,
    /// 建立這則 draft 的任務 (core 依任務事件對應；`None`：不知道，例如舊版、`comment_on` 或在 GitLab 上建立的)。
    /// oberon 不給，由 core 填入
    #[serde(default)]
    pub task_id: Option<u64>,
    /// 建立它的任務已結束而沒有完成 (失敗、取消、被新的 commit 取代)：可能是過時的審查意見
    #[serde(default)]
    pub task_ended: bool,
}

/// `tasks.draft_publish` 的結果：確定送出的數量 (`published` 不大於 `total`)。中途失敗時 oberon 停止，
/// `failed` 為原因 (含 `may have been applied` 時下一則可能也已送出)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Published {
    pub published: u64,
    /// 要送出的數量
    pub total: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
}

/// `approvals.reply` 的結果：agent 提出的回覆 (核准前可編輯)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReplyView {
    pub id: u64,
    pub task_id: u64,
    pub agent: String,
    /// `mr`、`issue`
    pub kind: String,
    /// 專案路徑
    pub project: String,
    pub iid: u64,
    /// agent 提出的內容 (markdown；遮蔽秘密)
    pub body: String,
    /// 內容的 SHA-256 (小寫 hex)
    pub sha256: String,
    /// `pending`、`approved`、`denied`、`used`、`expired`
    pub status: String,
    /// 核准時使用者編輯過 (還沒核准時為 `false`)
    pub edited: bool,
}

/// `approvals.text` 的結果：完整的摘要，與核准後要送出的全文 (留言、MR 描述；其他核准為 `None`)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ApprovalFull {
    pub id: u64,
    pub status: String,
    pub summary: String,
    pub text: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_text_rules() {
        let ok = |s: &str| serde_json::from_value::<ReplyText>(serde_json::json!(s)).is_ok();
        assert!(ok("# 標題\n\n- a\n\tcode"));
        assert!(ok(&"a".repeat(MAX_REPLY)));
        for bad in ["", "  \n\t", "a\u{202e}b", "a\u{200b}b", "a\u{0}b", "a\rb", "e\u{301}"] {
            assert!(!ok(bad), "{bad:?}");
        }
        assert!(!ok(&"a".repeat(MAX_REPLY + 1)));
        assert!(serde_json::from_value::<ReplyText>(serde_json::json!(1)).is_err());
    }

    /// 繞過：空的、超過上限、重複、0、負數、超大、字串、小數、巢狀、未知欄位、重複的 key、缺少都拒絕
    #[test]
    fn draft_publish_is_strict() {
        let de = |s: &str| serde_json::from_str::<DraftPublish>(s);
        let ok = de(r#"{"id":1,"draft_ids":[5,3,9]}"#).unwrap();
        assert_eq!(ok.draft_ids.get(), vec![5, 3, 9]);
        let max: Vec<u64> = (1..=MAX_DRAFTS_SHOWN as u64).collect();
        assert!(de(&serde_json::json!({"id": 1, "draft_ids": max}).to_string()).is_ok());
        let over: Vec<u64> = (1..=MAX_DRAFTS_SHOWN as u64 + 1).collect();
        assert!(de(&serde_json::json!({"id": 1, "draft_ids": over}).to_string()).is_err());
        for bad in [
            r#"{"id":1,"draft_ids":[]}"#,
            r#"{"id":1,"draft_ids":[5,5]}"#,
            r#"{"id":1,"draft_ids":[5,6,5]}"#,
            r#"{"id":1,"draft_ids":[0]}"#,
            r#"{"id":1,"draft_ids":[-5]}"#,
            r#"{"id":1,"draft_ids":[9007199254740992]}"#,
            r#"{"id":1,"draft_ids":[18446744073709551616]}"#,
            r#"{"id":1,"draft_ids":["5"]}"#,
            r#"{"id":1,"draft_ids":[5.0]}"#,
            r#"{"id":1,"draft_ids":[[5]]}"#,
            r#"{"id":1,"draft_ids":5}"#,
            r#"{"id":1,"draft_ids":null}"#,
            r#"{"id":1}"#,
            r#"{"id":1,"draft_ids":[5],"all":true}"#,
            r#"{"id":1,"draft_ids":[5],"draft_ids":[6]}"#,
            r#"{"id":1,"draft_ids":[5],"project_id":7}"#,
        ] {
            assert!(de(bad).is_err(), "{bad}");
        }
    }

    /// 錯誤訊息以 [`MAX_DRAFTS_SHOWN`] 組成；oberon (`moons/oberon/src/control.rs`) 與前端
    /// (`web/src/lib/drafts.ts`) 的上限也相同
    #[test]
    fn draft_limits_match_everywhere() {
        let over = (1..=MAX_DRAFTS_SHOWN as u64 + 1).map(|i| serde_json::from_value(serde_json::json!(i)).unwrap());
        assert_eq!(
            DraftIds::new(over.collect()).unwrap_err(),
            format!("draft_ids must have 1 to {MAX_DRAFTS_SHOWN} ids")
        );
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let web = std::fs::read_to_string(root.join("web/src/lib/drafts.ts")).unwrap();
        assert!(
            web.contains(&format!("export const MAX_DRAFTS_SHOWN = {MAX_DRAFTS_SHOWN};")),
            "web/src/lib/drafts.ts"
        );
        let oberon = std::fs::read_to_string(root.join("../oberon/src/control.rs")).unwrap();
        assert!(
            oberon.contains(&format!("const MAX_DRAFTS_SHOWN: usize = {MAX_DRAFTS_SHOWN};")),
            "moons/oberon/src/control.rs"
        );
    }

    /// 結果：多的欄位、缺少 total、型別不對都拒絕
    #[test]
    fn published_is_strict() {
        let de = |s: &str| serde_json::from_str::<Published>(s);
        assert_eq!(
            de(r#"{"published":1,"total":2,"failed":"x"}"#)
                .unwrap()
                .failed
                .as_deref(),
            Some("x")
        );
        assert!(de(r#"{"published":2,"total":2}"#).unwrap().failed.is_none());
        for bad in [
            r#"{"published":2}"#,
            r#"{"published":2,"total":2,"extra":1}"#,
            r#"{"published":"2","total":2}"#,
            r#"{"published":2,"total":2,"failed":1}"#,
        ] {
            assert!(de(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn draft_delete_is_strict() {
        let de = |s: &str| serde_json::from_str::<DraftDelete>(s);
        assert!(de(r#"{"id":1,"draft_id":2}"#).is_ok());
        for bad in [
            r#"{"id":1,"draft_id":0}"#,
            r#"{"id":1,"draft_id":-2}"#,
            r#"{"id":1,"draft_id":9007199254740992}"#,
            r#"{"id":1,"draft_id":18446744073709551616}"#,
            r#"{"id":1,"draft_id":"2"}"#,
            r#"{"id":1,"draft_id":2.0}"#,
            r#"{"id":1}"#,
            r#"{"id":1,"draft_id":2,"project_id":7}"#,
        ] {
            assert!(de(bad).is_err(), "{bad}");
        }
    }
}

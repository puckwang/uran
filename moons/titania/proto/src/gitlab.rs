//! GitLab 頁 (`docs/web/gitlab.md`)：`gitlab.*` op 的參數。core 執行前再驗證一次，oberon 再檢查範圍與 GitLab 的狀態。

use serde::{Deserialize, Deserializer, Serialize};

use crate::agents::{Document, Sha256Hex};
use crate::text::{GitLabTitle, Invalid, check_text};
use crate::wire::Id;

/// 描述、留言的上限 (bytes)
pub const MAX_BODY: usize = 64 * 1024;
/// 清單、詳細的頁數上限
pub const MAX_PAGE: u32 = 50;
/// 搜尋字串 (字元)
pub const MAX_SEARCH: usize = 100;
/// 篩選的 label 數
pub const MAX_FILTER_LABELS: usize = 10;
/// 一次加或移除的 label 數、人數
pub const MAX_LABELS: usize = 20;
pub const MAX_PEOPLE: usize = 10;
/// 追蹤的上限 (每個 WebUI 使用者)
pub const MAX_WATCH: usize = 200;

fn invalid(field: &'static str, reason: &'static str) -> Invalid {
    Invalid { field, reason }
}

macro_rules! checked_string {
    ($(#[$m:meta])* $name:ident, $check:expr) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn parse(s: &str) -> Result<Self, Invalid> {
                let check: fn(&str) -> Result<(), Invalid> = $check;
                check(s)?;
                Ok(Self(s.to_string()))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                Self::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
            }
        }
    };
}

fn check_gitlab_user(s: &str) -> Result<(), Invalid> {
    if (1..=255).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        Ok(())
    } else {
        Err(invalid("username", "must be a GitLab username"))
    }
}

fn check_label(s: &str) -> Result<(), Invalid> {
    let n = s.chars().count();
    if !(1..=255).contains(&n) || s.contains(',') || s.trim() != s {
        return Err(invalid("label", "must be 1-255 characters without commas"));
    }
    check_text("label", s, false)
}

fn check_search(s: &str) -> Result<(), Invalid> {
    if !(1..=MAX_SEARCH).contains(&s.chars().count()) || s.trim().is_empty() {
        return Err(invalid("q", "must be 1-100 characters"));
    }
    check_text("q", s, false)
}

fn check_sha(s: &str) -> Result<(), Invalid> {
    if s.len() == 40 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        Ok(())
    } else {
        Err(invalid("sha", "must be 40 lowercase hex characters"))
    }
}

fn check_discussion(s: &str) -> Result<(), Invalid> {
    if (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        Ok(())
    } else {
        Err(invalid("discussion_id", "must be 1-64 lowercase hex characters"))
    }
}

/// `YYYY-MM-DD` (月與日在範圍內)
fn check_date(s: &str) -> Result<(), Invalid> {
    let bad = || invalid("due_date", "must be YYYY-MM-DD");
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return Err(bad());
    }
    let num = |r: std::ops::Range<usize>| {
        s.get(r)
            .filter(|x| x.bytes().all(|c| c.is_ascii_digit()))
            .and_then(|x| x.parse::<u32>().ok())
    };
    let (Some(y), Some(m), Some(d)) = (num(0..4), num(5..7), num(8..10)) else {
        return Err(bad());
    };
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let max = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return Err(bad()),
    };
    if (1..=max).contains(&d) { Ok(()) } else { Err(bad()) }
}

/// GitLab 回傳的時間 (`updated_at`)：原樣帶回比對，只允許 RFC 3339 的字元
fn check_time(s: &str) -> Result<(), Invalid> {
    if (20..=40).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b':' | b'.' | b'T' | b'Z' | b'+'))
    {
        Ok(())
    } else {
        Err(invalid("updated_at", "must be an RFC 3339 time"))
    }
}

/// 分支名稱的格式 (前綴由 core 與 oberon 依設定檢查)
fn check_branch(b: &str) -> Result<(), Invalid> {
    let ok = (1..=255).contains(&b.len())
        && b.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'/'))
        && !b.starts_with(['-', '/', '.'])
        && !b.ends_with(['/', '.'])
        && !b.ends_with(".lock")
        && !b.contains("..")
        && !b.contains("//")
        && !b.contains("/.")
        && !b.contains("/-");
    if ok {
        Ok(())
    } else {
        Err(invalid("branch", "must be a valid branch name"))
    }
}

checked_string!(
    /// GitLab username：英數與 `._-`，1..=255
    GitLabUser,
    check_gitlab_user
);
checked_string!(
    /// label 名稱：1..=255 字元，不含逗號、控制字元，前後沒有空白
    LabelName,
    check_label
);
checked_string!(
    /// 搜尋字：1..=100 字元，一行
    Search,
    check_search
);
checked_string!(
    /// commit SHA：40 個小寫 hex
    Sha,
    check_sha
);
checked_string!(
    /// 討論串 id：1..=64 個小寫 hex
    DiscussionId,
    check_discussion
);
checked_string!(DueDate, check_date);
checked_string!(GitLabTime, check_time);
checked_string!(BranchName, check_branch);

/// MR 或 Issue
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Mr,
    Issue,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Mr => "mr",
            Kind::Issue => "issue",
        }
    }
}

/// 頁碼 1..=[`MAX_PAGE`]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Page(u32);

impl Page {
    pub fn get(self) -> u32 {
        self.0
    }
}

impl<'de> Deserialize<'de> for Page {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let n = u32::deserialize(d)?;
        if (1..=MAX_PAGE).contains(&n) {
            Ok(Self(n))
        } else {
            Err(serde::de::Error::custom("page must be 1-50"))
        }
    }
}

/// 清單的狀態 (`merged` 只有 MR)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ListState {
    Opened,
    Merged,
    Closed,
    All,
}

/// 清單的排序：更新或建立時間，新的或舊的在前
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ListSort {
    UpdatedDesc,
    UpdatedAsc,
    CreatedDesc,
    CreatedAsc,
}

/// 清單只列最近更新的
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub enum UpdatedWithin {
    #[serde(rename = "1d")]
    Day,
    #[serde(rename = "7d")]
    Week,
    #[serde(rename = "30d")]
    Month,
    #[serde(rename = "90d")]
    Quarter,
}

/// `gitlab.list`
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GitLabList {
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<ListState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub q: Option<Search>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "filter_labels")]
    pub labels: Option<Vec<LabelName>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<GitLabUser>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<GitLabUser>,
    /// 只限 MR
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<GitLabUser>,
    /// milestone 的標題 (完全相同)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub milestone: Option<Search>,
    /// 只限 MR：只列 Draft (`true`) 或只列不是 Draft 的 (`false`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<bool>,
    /// 只限 MR：目標分支
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<BranchName>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated: Option<UpdatedWithin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<ListSort>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
}

impl GitLabList {
    /// Issue 沒有 `merged`、reviewer、Draft 與目標分支
    pub fn check(&self) -> Result<(), Invalid> {
        if self.kind == Kind::Issue && self.state == Some(ListState::Merged) {
            return Err(invalid("state", "issues are not merged"));
        }
        if self.kind == Kind::Issue {
            for (field, given) in [
                ("reviewer", self.reviewer.is_some()),
                ("draft", self.draft.is_some()),
                ("target", self.target.is_some()),
            ] {
                if given {
                    return Err(invalid(field, "only for merge requests"));
                }
            }
        }
        Ok(())
    }
}

fn filter_labels<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<LabelName>>, D::Error> {
    let v = Vec::<LabelName>::deserialize(d)?;
    if v.is_empty() || v.len() > MAX_FILTER_LABELS {
        return Err(serde::de::Error::custom("labels must be 1-10 names"));
    }
    Ok(Some(v))
}

/// 詳細的分頁
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Section {
    Overview,
    Commits,
    Pipelines,
    Changes,
    Uran,
    Labels,
}

/// `gitlab.item`
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GitLabItem {
    pub kind: Kind,
    pub project: Id,
    pub iid: Id,
    pub section: Section,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
    /// `labels` 的搜尋字
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub q: Option<Search>,
}

impl GitLabItem {
    /// Issue 只有概要、uran、labels；搜尋字只給 labels
    pub fn check(&self) -> Result<(), Invalid> {
        if self.kind == Kind::Issue && !matches!(self.section, Section::Overview | Section::Uran | Section::Labels) {
            return Err(invalid("section", "issues have only overview, uran and labels"));
        }
        if self.q.is_some() && self.section != Section::Labels {
            return Err(invalid("q", "only for section labels"));
        }
        Ok(())
    }
}

/// `gitlab.milestones`：專案可用的 milestone (篩選與設定的選單共用)
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GitLabMilestones {
    pub project: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub q: Option<Search>,
}

/// 我的 GitLab 的分頁
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MineTab {
    Review,
    Mine,
    Assigned,
    Mention,
}

/// `gitlab.mine`
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GitLabMine {
    pub tab: MineTab,
}

/// 一個 MR 或 Issue (`gitlab.seen`)
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GitLabRef {
    pub kind: Kind,
    pub project: Id,
    pub iid: Id,
}

/// `gitlab.watch`：追蹤或取消
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GitLabWatch {
    pub kind: Kind,
    pub project: Id,
    pub iid: Id,
    pub watch: bool,
}

/// 只接受 `true` (設為機密；不能從 uran 取消)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct OnlyTrue(bool);

impl<'de> Deserialize<'de> for OnlyTrue {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        if bool::deserialize(d)? {
            Ok(Self(true))
        } else {
            Err(serde::de::Error::custom("must be true"))
        }
    }
}

/// 關閉、重新開啟
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StateEvent {
    Close,
    Reopen,
}

/// 留言與描述：0..=64 KiB (留言另要求不全是空白)，NFC，可換行與 tab
pub type Body = Document<MAX_BODY>;

/// `gitlab.update` 的操作 (`action`) 與參數
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Comment {
        body: Body,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        discussion_id: Option<DiscussionId>,
        #[serde(default)]
        internal: bool,
    },
    Resolve {
        discussion_id: DiscussionId,
        resolved: bool,
    },
    Labels {
        #[serde(default)]
        add: Vec<LabelName>,
        #[serde(default)]
        remove: Vec<LabelName>,
    },
    Reviewers {
        #[serde(default)]
        add: Vec<GitLabUser>,
        #[serde(default)]
        remove: Vec<GitLabUser>,
    },
    Assignees {
        #[serde(default)]
        add: Vec<GitLabUser>,
        #[serde(default)]
        remove: Vec<GitLabUser>,
    },
    Milestone {
        milestone_id: Option<Id>,
    },
    Edit {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<GitLabTitle>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<Body>,
        updated_at: GitLabTime,
    },
    Draft {
        draft: bool,
    },
    Approve {
        sha: Sha,
    },
    Unapprove {
        sha: Sha,
    },
    Merge {
        sha: Sha,
        #[serde(default)]
        squash: bool,
    },
    RetryPipeline {
        pipeline_id: Id,
    },
    State {
        state: StateEvent,
    },
    DeleteNote {
        note_id: Id,
    },
    DueDate {
        due_date: Option<DueDate>,
    },
    Confidential {
        confidential: OnlyTrue,
    },
    CreateMr {
        branch: BranchName,
        title: GitLabTitle,
    },
}

impl Action {
    pub fn name(&self) -> &'static str {
        match self {
            Action::Comment { .. } => "comment",
            Action::Resolve { .. } => "resolve",
            Action::Labels { .. } => "labels",
            Action::Reviewers { .. } => "reviewers",
            Action::Assignees { .. } => "assignees",
            Action::Milestone { .. } => "milestone",
            Action::Edit { .. } => "edit",
            Action::Draft { .. } => "draft",
            Action::Approve { .. } => "approve",
            Action::Unapprove { .. } => "unapprove",
            Action::Merge { .. } => "merge",
            Action::RetryPipeline { .. } => "retry_pipeline",
            Action::State { .. } => "state",
            Action::DeleteNote { .. } => "delete_note",
            Action::DueDate { .. } => "due_date",
            Action::Confidential { .. } => "confidential",
            Action::CreateMr { .. } => "create_mr",
        }
    }

    /// 放寬的操作 (稽核記 `loosening: true`)
    pub fn loosening(&self) -> bool {
        matches!(
            self,
            Action::Approve { .. } | Action::Merge { .. } | Action::Confidential { .. }
        )
    }

    /// 類型與數量的規則
    fn check(&self, kind: Kind) -> Result<(), Invalid> {
        let mr_only = matches!(
            self,
            Action::Resolve { .. }
                | Action::Reviewers { .. }
                | Action::Draft { .. }
                | Action::Approve { .. }
                | Action::Unapprove { .. }
                | Action::Merge { .. }
                | Action::RetryPipeline { .. }
        );
        let issue_only = matches!(
            self,
            Action::DueDate { .. } | Action::Confidential { .. } | Action::CreateMr { .. }
        );
        if (kind == Kind::Issue && mr_only) || (kind == Kind::Mr && issue_only) {
            return Err(invalid("action", "not available for this kind"));
        }
        match self {
            Action::Comment { body, .. } if body.as_str().trim().is_empty() => {
                Err(invalid("body", "must not be blank"))
            }
            Action::Comment {
                discussion_id: Some(_),
                internal: true,
                ..
            } => Err(invalid("internal", "a reply keeps the thread's visibility")),
            Action::Labels { add, remove } if !(1..=MAX_LABELS).contains(&(add.len() + remove.len())) => {
                Err(invalid("labels", "add and remove: 1-20 labels in total"))
            }
            Action::Reviewers { add, remove } | Action::Assignees { add, remove }
                if !(1..=MAX_PEOPLE).contains(&(add.len() + remove.len())) =>
            {
                Err(invalid("people", "add and remove: 1-10 usernames in total"))
            }
            Action::Edit {
                title: None,
                description: None,
                ..
            } => Err(invalid("edit", "give title or description")),
            _ => Ok(()),
        }
    }
}

/// `gitlab.update`：`kind`、`project`、`iid` 與 [`Action`] 在同一層
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct GitLabUpdate {
    pub kind: Kind,
    pub project: Id,
    pub iid: Id,
    /// 內容含 key 形狀時的確認 ([`crate::review::KeyWarning`] 的 `confirm`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm: Option<Sha256Hex>,
    #[serde(flatten)]
    pub action: Action,
}

/// 先讀成 map 再分派的型別用：重複的 key 拒絕 (`serde_json::Map` 會留最後一個)
struct UniqueMap(serde_json::Map<String, serde_json::Value>);

impl<'de> Deserialize<'de> for UniqueMap {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = UniqueMap;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON object")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut a: A) -> Result<UniqueMap, A::Error> {
                let mut m = serde_json::Map::new();
                while let Some((k, v)) = a.next_entry::<String, serde_json::Value>()? {
                    if m.insert(k, v).is_some() {
                        return Err(serde::de::Error::custom("duplicate field"));
                    }
                }
                Ok(UniqueMap(m))
            }
        }
        d.deserialize_map(V)
    }
}

impl<'de> Deserialize<'de> for GitLabUpdate {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let UniqueMap(mut m) = UniqueMap::deserialize(d)?;
        let mut take = |k: &str| m.remove(k).ok_or_else(|| D::Error::custom(format!("missing {k}")));
        let kind: Kind = serde_json::from_value(take("kind")?).map_err(D::Error::custom)?;
        let project: Id = serde_json::from_value(take("project")?).map_err(D::Error::custom)?;
        let iid: Id = serde_json::from_value(take("iid")?).map_err(D::Error::custom)?;
        let confirm = match m.remove("confirm") {
            Some(v) => Some(serde_json::from_value::<Sha256Hex>(v).map_err(D::Error::custom)?),
            None => None,
        };
        let action: Action = serde_json::from_value(serde_json::Value::Object(m)).map_err(D::Error::custom)?;
        action.check(kind).map_err(D::Error::custom)?;
        Ok(Self {
            kind,
            project,
            iid,
            confirm,
            action,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn de<T: serde::de::DeserializeOwned>(s: &str) -> Result<T, Invalid> {
        crate::json::parse(s.as_bytes())
    }

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn milestones_are_strict() {
        let m: GitLabMilestones = de(r#"{"project":7,"q":"v1 & ../x"}"#).unwrap();
        assert_eq!(m.project.get(), 7);
        for bad in [
            r#"{}"#,
            r#"{"project":0}"#,
            r#"{"project":"7"}"#,
            r#"{"project":"7/../8"}"#,
            r#"{"project":9007199254740992}"#,
            r#"{"project":7,"q":""}"#,
            r#"{"project":7,"q":"a\nb"}"#,
            r#"{"project":7,"q":"a\u202eb"}"#,
            r#"{"project":7,"state":"closed"}"#,
        ] {
            assert!(de::<GitLabMilestones>(bad).is_err(), "{bad}");
        }
    }

    /// 清單：值的格式、數量、未知欄位
    #[test]
    fn lists_are_strict() {
        let l: GitLabList = de(r#"{"kind":"mr","state":"merged","project":7,"q":"a&b","labels":["bug","a b"],"author":"alice.b","page":2}"#).unwrap();
        assert!(l.check().is_ok());
        let i: GitLabList = de(r#"{"kind":"issue","state":"merged"}"#).unwrap();
        assert!(i.check().is_err());
        let l: GitLabList = de(r#"{"kind":"mr","assignee":"bob","reviewer":"carol","milestone":"v1.0 & more","draft":false,"target":"release/1.0","updated":"7d","sort":"created_asc"}"#).unwrap();
        assert!(l.check().is_ok());
        let i: GitLabList =
            de(r#"{"kind":"issue","assignee":"bob","milestone":"v1","updated":"90d","sort":"updated_desc"}"#).unwrap();
        assert!(i.check().is_ok());
        for mr_only in [r#""reviewer":"bob""#, r#""draft":true"#, r#""target":"main""#] {
            let i: GitLabList = de(&format!(r#"{{"kind":"issue",{mr_only}}}"#)).unwrap();
            assert!(i.check().is_err(), "{mr_only}");
        }
        for bad in [
            r#"{"kind":"mr","assignee":"a&scope=all"}"#,
            r#"{"kind":"mr","reviewer":"None "}"#,
            r#"{"kind":"mr","milestone":""}"#,
            r#"{"kind":"mr","milestone":"a\u202eb"}"#,
            r#"{"kind":"mr","draft":"yes"}"#,
            r#"{"kind":"mr","target":"../x"}"#,
            r#"{"kind":"mr","target":"-x"}"#,
            r#"{"kind":"mr","updated":"2d"}"#,
            r#"{"kind":"mr","updated":7}"#,
            r#"{"kind":"mr","sort":"title"}"#,
            r#"{"kind":"mr","sort":"UPDATED_DESC"}"#,
            r#"{"kind":"MR"}"#,
            r#"{"kind":"mr","state":"Opened"}"#,
            r#"{"kind":"mr","project":0}"#,
            r#"{"kind":"mr","project":"7"}"#,
            r#"{"kind":"mr","q":""}"#,
            r#"{"kind":"mr","q":"a\nb"}"#,
            r#"{"kind":"mr","q":"a\u202eb"}"#,
            r#"{"kind":"mr","labels":[]}"#,
            r#"{"kind":"mr","labels":["a,b"]}"#,
            r#"{"kind":"mr","labels":[" a"]}"#,
            r#"{"kind":"mr","author":"a&admin=true"}"#,
            r#"{"kind":"mr","author":"../x"}"#,
            r#"{"kind":"mr","page":0}"#,
            r#"{"kind":"mr","page":51}"#,
            r#"{"kind":"mr","per_page":100}"#,
            r#"{"kind":"mr","kind":"issue"}"#,
        ] {
            assert!(de::<GitLabList>(bad).is_err(), "{bad}");
        }
        assert!(
            de::<GitLabList>(&format!(
                r#"{{"kind":"mr","labels":{}}}"#,
                serde_json::json!(vec!["l"; 11])
            ))
            .is_err()
        );
        assert!(de::<GitLabList>(&format!(r#"{{"kind":"mr","q":"{}"}}"#, "x".repeat(101))).is_err());
    }

    #[test]
    fn items_are_strict() {
        let ok: GitLabItem = de(r#"{"kind":"mr","project":7,"iid":3,"section":"changes","page":2}"#).unwrap();
        assert!(ok.check().is_ok());
        let labels: GitLabItem = de(r#"{"kind":"issue","project":7,"iid":3,"section":"labels","q":"bug"}"#).unwrap();
        assert!(labels.check().is_ok());
        for bad in [
            r#"{"kind":"issue","project":7,"iid":3,"section":"changes"}"#,
            r#"{"kind":"mr","project":7,"iid":3,"section":"overview","q":"x"}"#,
        ] {
            assert!(de::<GitLabItem>(bad).unwrap().check().is_err(), "{bad}");
        }
        for bad in [
            r#"{"kind":"mr","project":7,"iid":3,"section":"raw"}"#,
            r#"{"kind":"mr","project":7,"iid":0,"section":"overview"}"#,
            r#"{"kind":"mr","project":7,"iid":9007199254740992,"section":"overview"}"#,
            r#"{"kind":"mr","project":7,"section":"overview"}"#,
        ] {
            assert!(de::<GitLabItem>(bad).is_err(), "{bad}");
        }
    }

    /// 更新：操作與類型、參數的格式與數量、未知欄位、重複 key
    #[test]
    fn updates_are_strict() {
        let ok = |s: &str| de::<GitLabUpdate>(s).unwrap_or_else(|e| panic!("{s}: {e:?}"));
        let m = ok(&format!(
            r#"{{"kind":"mr","project":7,"iid":3,"action":"merge","sha":"{SHA}","squash":true}}"#
        ));
        assert!(m.action.loosening());
        assert_eq!(m.action.name(), "merge");
        ok(r#"{"kind":"issue","project":7,"iid":3,"action":"comment","body":"hi\n\tthere","internal":true}"#);
        ok(r#"{"kind":"mr","project":7,"iid":3,"action":"comment","body":"hi","discussion_id":"0af3"}"#);
        ok(r#"{"kind":"issue","project":7,"iid":3,"action":"milestone","milestone_id":null}"#);
        ok(r#"{"kind":"issue","project":7,"iid":3,"action":"due_date","due_date":"2024-02-29"}"#);
        ok(
            r#"{"kind":"issue","project":7,"iid":3,"action":"edit","description":"","updated_at":"2026-12-01T00:00:00.000Z"}"#,
        );
        ok(r#"{"kind":"issue","project":7,"iid":3,"action":"create_mr","branch":"uran/fix-3","title":"Fix"}"#);
        ok(r#"{"kind":"mr","project":7,"iid":3,"action":"labels","add":["workflow::in review"]}"#);
        for bad in [
            format!(r#"{{"kind":"mr","project":7,"iid":3,"action":"merge","sha":"{}"}}"#, SHA.to_uppercase()),
            format!(r#"{{"kind":"mr","project":7,"iid":3,"action":"merge","sha":"{SHA}","should_remove_source_branch":true}}"#),
            format!(r#"{{"kind":"issue","project":7,"iid":3,"action":"approve","sha":"{SHA}"}}"#),
            r#"{"kind":"mr","project":7,"iid":3,"action":"confidential","confidential":true}"#.into(),
            r#"{"kind":"issue","project":7,"iid":3,"action":"confidential","confidential":false}"#.into(),
            r#"{"kind":"mr","project":7,"iid":3,"action":"push"}"#.into(),
            r#"{"kind":"mr","project":7,"iid":3,"action":"comment","body":"  "}"#.into(),
            r#"{"kind":"mr","project":7,"iid":3,"action":"comment","body":"a\u0007b"}"#.into(),
            r#"{"kind":"mr","project":7,"iid":3,"action":"comment","body":"a\u202eb"}"#.into(),
            r#"{"kind":"mr","project":7,"iid":3,"action":"comment","body":"e\u0301"}"#.into(),
            r#"{"kind":"mr","project":7,"iid":3,"action":"comment","body":"hi","discussion_id":"0af3","internal":true}"#.into(),
            r#"{"kind":"mr","project":7,"iid":3,"action":"comment","body":"hi","discussion_id":"../x"}"#.into(),
            r#"{"kind":"mr","project":7,"iid":3,"action":"labels"}"#.into(),
            r#"{"kind":"mr","project":7,"iid":3,"action":"labels","add":["a,b"]}"#.into(),
            r#"{"kind":"mr","project":7,"iid":3,"action":"reviewers","add":["a b"]}"#.into(),
            r#"{"kind":"issue","project":7,"iid":3,"action":"edit","updated_at":"2026-12-01T00:00:00Z"}"#.into(),
            r#"{"kind":"issue","project":7,"iid":3,"action":"edit","title":"x","updated_at":"yesterday"}"#.into(),
            r#"{"kind":"issue","project":7,"iid":3,"action":"edit","title":"a\nb","updated_at":"2026-12-01T00:00:00Z"}"#.into(),
            r#"{"kind":"issue","project":7,"iid":3,"action":"due_date","due_date":"2023-02-29"}"#.into(),
            r#"{"kind":"issue","project":7,"iid":3,"action":"due_date","due_date":"2026-12-11T00:00"}"#.into(),
            r#"{"kind":"issue","project":7,"iid":3,"action":"create_mr","branch":"uran/../main","title":"t"}"#.into(),
            r#"{"kind":"issue","project":7,"iid":3,"action":"create_mr","branch":"-x","title":"t"}"#.into(),
            r#"{"kind":"mr","project":7,"iid":3,"action":"state","state":"merge"}"#.into(),
            r#"{"kind":"mr","project":7,"iid":3,"action":"draft","draft":"true"}"#.into(),
            r#"{"kind":"mr","project":0,"iid":3,"action":"draft","draft":true}"#.into(),
            r#"{"kind":"mr","iid":3,"action":"draft","draft":true}"#.into(),
            r#"{"kind":"mr","project":7,"iid":3,"action":"draft","draft":true,"action":"merge"}"#.into(),
            r#"{"kind":"mr","project":7,"iid":3,"iid":4,"action":"draft","draft":true}"#.into(),
            r#"{"kind":"mr","project":7,"iid":3,"\u0069id":4,"action":"draft","draft":true}"#.into(),
            r#"{"kind":"mr","kind":"mr","project":7,"iid":3,"action":"draft","draft":true}"#.into(),
            r#"{"kind":"mr","project":7,"iid":3,"action":"draft","action":"draft","draft":true}"#.into(),
            r#"{"kind":"mr","project":7,"iid":3,"action":"draft","draft":false,"draft":true}"#.into(),
        ] {
            assert!(de::<GitLabUpdate>(&bad).is_err(), "{bad}");
        }
        let many: Vec<String> = (0..21).map(|i| format!("l{i}")).collect();
        assert!(
            de::<GitLabUpdate>(
                &serde_json::json!({"kind":"mr","project":7,"iid":3,"action":"labels","add":many}).to_string()
            )
            .is_err()
        );
        let people: Vec<String> = (0..11).map(|i| format!("u{i}")).collect();
        assert!(
            de::<GitLabUpdate>(
                &serde_json::json!({"kind":"mr","project":7,"iid":3,"action":"assignees","add":people}).to_string()
            )
            .is_err()
        );
        assert!(de::<GitLabUpdate>(&serde_json::json!({"kind":"mr","project":7,"iid":3,"action":"comment","body":"x".repeat(MAX_BODY + 1)}).to_string()).is_err());
    }

    /// `confirm`：64 個小寫 hex，來回不變；其他格式、`null`、重複的 key 拒絕
    #[test]
    fn confirm_is_a_digest() {
        let with = |c: &str| {
            de::<GitLabUpdate>(&format!(
                r#"{{"kind":"mr","project":7,"iid":3,"action":"comment","body":"x","confirm":{c}}}"#
            ))
        };
        let hex = "0a".repeat(32);
        let u = with(&format!("\"{hex}\"")).unwrap();
        assert_eq!(u.confirm.as_ref().unwrap().as_str(), hex);
        assert_eq!(de::<GitLabUpdate>(&serde_json::to_string(&u).unwrap()).unwrap(), u);
        let up = format!("\"{}\"", hex.to_ascii_uppercase());
        let long = format!("\"{hex}0\"");
        let twice = format!("\"{hex}\",\"confirm\":\"{hex}\"");
        for bad in ["true", "null", "\"\"", "1", up.as_str(), long.as_str(), twice.as_str()] {
            assert!(with(bad).is_err(), "{bad}");
        }
    }

    /// 標題的上限同 GitLab：255 個字元 (不是任務標題的 200)；其他規則不變
    #[test]
    fn titles_allow_255_characters() {
        let edit = |t: &str| {
            let u = r#"{"kind":"mr","project":7,"iid":3,"action":"edit","updated_at":"2026-12-01T00:00:00Z","title":"#;
            de::<GitLabUpdate>(&format!("{u}{}}}", serde_json::to_string(t).unwrap()))
        };
        let create = |t: &str| {
            let u = r#"{"kind":"issue","project":7,"iid":3,"action":"create_mr","branch":"uran/x","title":"#;
            de::<GitLabUpdate>(&format!("{u}{}}}", serde_json::to_string(t).unwrap()))
        };
        for n in [1, 200, 201, 255] {
            edit(&"字".repeat(n)).unwrap();
            create(&"字".repeat(n)).unwrap();
        }
        for bad in ["", "  ", &"a".repeat(256), "a\nb", "a\u{202e}b", "a\u{7}b", "e\u{301}"] {
            assert!(edit(bad).is_err() && create(bad).is_err(), "{bad:?}");
        }
    }

    /// 序列化後再解析得到同樣的值 (titania 轉給 core 的就是這個)
    #[test]
    fn updates_round_trip() {
        let s = format!(r#"{{"kind":"mr","project":7,"iid":3,"action":"approve","sha":"{SHA}"}}"#);
        let u: GitLabUpdate = de(&s).unwrap();
        let again: GitLabUpdate = de(&serde_json::to_string(&u).unwrap()).unwrap();
        assert_eq!(u, again);
    }
}

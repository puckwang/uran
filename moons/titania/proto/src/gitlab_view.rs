//! GitLab 頁 (`docs/web/gitlab.md`) 的回覆：core 組成 (oberon 的結果加上遮蔽、`untrusted`、任務與追蹤)，
//! titania 以這些型別嚴格解析 (多的欄位、型別不對都是錯誤) 後再序列化給前端 (固定結構)。

use serde::{Deserialize, Serialize};

use crate::wire::{ApprovalView, TaskView};

/// 這個項目最新的 GitLab 任務
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TaskRef {
    pub id: u64,
    pub status: String,
    /// 處理中 (claim) 或指定的 Agent
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

/// 新動態 (沒有的欄位為沒變)
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct News {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipeline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

/// 清單、我的 GitLab 的一列
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub kind: String,
    pub project_id: u64,
    pub path: String,
    pub iid: u64,
    pub title: String,
    pub state: String,
    pub author: String,
    pub untrusted: bool,
    pub created_at: String,
    pub updated_at: String,
    pub labels: Vec<String>,
    pub user_notes_count: u64,
    pub web_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<bool>,
    #[serde(default)]
    pub sha: Option<String>,
    pub task: Option<TaskRef>,
    pub watched: bool,
    /// 我的 GitLab：上次開啟後的新動態
    #[serde(default)]
    pub news: Option<News>,
    /// 提到我：To-Do 的動作、狀態、時間與提到的人
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mentioned_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mentioned_by: Option<String>,
}

/// `gitlab.list`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ListView {
    pub items: Vec<Row>,
    pub page: u64,
    pub next_page: Option<u64>,
}

/// `gitlab.mine`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MineView {
    pub items: Vec<Row>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Milestone {
    pub id: Option<u64>,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PipelineRef {
    pub id: Option<u64>,
    pub status: String,
    pub sha: Option<String>,
    pub web_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub note_id: u64,
    pub author: String,
    pub untrusted: bool,
    pub created_at: String,
    pub body: String,
    pub body_truncated: bool,
    pub system: bool,
    pub internal: bool,
    pub file: Option<String>,
    pub line: Option<u64>,
}

/// 討論串；超過上限時最後一個只有 `truncated: true`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Discussion {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discussion_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolvable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<Vec<Note>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
}

/// 詳細的概要 (MR 的欄位在 Issue 時沒有)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Overview {
    pub kind: String,
    pub project_id: u64,
    pub path: String,
    pub iid: u64,
    pub title: String,
    pub state: String,
    pub author: String,
    pub untrusted: bool,
    pub created_at: String,
    pub updated_at: String,
    pub description: String,
    pub description_truncated: bool,
    /// 描述移除過不可見的字元 (例如組合 emoji 的 ZWJ)：編輯後寫回 GitLab 時就會消失
    #[serde(default)]
    pub description_stripped: bool,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
    pub milestone: Option<Milestone>,
    pub user_notes_count: u64,
    pub web_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_branch: Option<String>,
    #[serde(default)]
    pub sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detailed_merge_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_conflicts: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocking_discussions_resolved: Option<bool>,
    #[serde(default)]
    pub head_pipeline: Option<PipelineRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewers: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force_remove_source_branch: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub squash_on_merge: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_by: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approvals_required: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approvals_left: Option<u64>,
    pub discussions: Vec<Discussion>,
    pub page: u64,
    pub next_page: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Commit {
    pub sha: String,
    pub title: String,
    pub author: String,
    pub untrusted: bool,
    pub created_at: String,
    pub web_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CommitsView {
    pub items: Vec<Commit>,
    pub page: u64,
    pub next_page: Option<u64>,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Pipeline {
    pub id: u64,
    pub status: String,
    #[serde(rename = "ref")]
    pub reference: String,
    pub sha: Option<String>,
    pub created_at: String,
    pub web_url: String,
    /// 在 fork (來源專案) 執行：不讀它的 job，也不能重新執行
    #[serde(default)]
    pub fork: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub id: u64,
    pub name: String,
    pub stage: String,
    pub status: String,
    pub duration: Option<f64>,
    pub web_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PipelinesView {
    pub items: Vec<Pipeline>,
    /// 最近的 pipeline 的 job
    pub jobs: Vec<Job>,
    /// job 可能還有更多 (只取前 100 個)
    #[serde(default)]
    pub jobs_more: bool,
    /// 讀不到 job 的原因 (pipeline 照列)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jobs_error: Option<String>,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub old_path: String,
    pub new_path: String,
    pub new_file: bool,
    pub deleted_file: bool,
    pub renamed_file: bool,
    pub diff: String,
    pub truncated: bool,
    pub collapsed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChangesView {
    pub items: Vec<Change>,
    pub page: u64,
    pub next_page: Option<u64>,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Label {
    pub name: String,
    pub color: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LabelsView {
    pub items: Vec<Label>,
    /// 超過上限 (以搜尋縮小)
    pub more: bool,
    pub path: String,
}

/// 選單的一個 milestone；`group`：上層群組的
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MilestoneOption {
    pub id: u64,
    pub title: String,
    pub group: bool,
}

/// `gitlab.milestones`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MilestonesView {
    pub items: Vec<MilestoneOption>,
    /// 超過上限 (以搜尋縮小)
    pub more: bool,
    pub project_id: u64,
    pub path: String,
}

/// `uran` 分頁：這個項目的任務與等待中的核准
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UranView {
    /// 開這個 MR，或接手它的任務的 WebUI 對話
    pub chats: Vec<String>,
    pub tasks: Vec<TaskView>,
    pub approvals: Vec<ApprovalView>,
}

/// 追蹤時保存的狀態
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WatchState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_notes_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipeline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WatchItem {
    pub kind: String,
    pub project_id: u64,
    pub iid: u64,
    pub added_ms: i64,
    pub state: WatchState,
    pub news: Option<News>,
    pub news_ms: Option<i64>,
    pub task: Option<TaskRef>,
}

/// `gitlab.watch_list`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WatchView {
    pub items: Vec<WatchItem>,
}

/// `gitlab.update` 的結果：留言的 note id、由 Issue 建立的 MR
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Updated {
    pub ok: bool,
    /// 還沒送出 (`ok` 為 false)：內容含 key 形狀，要使用者確認
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_warning: Option<crate::review::KeyWarning>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iid: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_url: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rows_are_strict_and_round_trip() {
        let row = json!({"kind": "mr", "project_id": 1, "path": "team/api", "iid": 2, "title": "t", "state": "opened",
            "author": "alice", "untrusted": false, "created_at": "", "updated_at": "", "labels": ["a::b"],
            "user_notes_count": 3, "web_url": "https://g/x", "draft": false, "sha": null, "task": {"id": 4, "status": "done"},
            "watched": true, "news": {"notes": 2}});
        let r: Row = serde_json::from_value(row.clone()).unwrap();
        assert_eq!(serde_json::to_value(&r).unwrap(), row);
        let mut extra = row.clone();
        extra["token"] = json!("x");
        assert!(serde_json::from_value::<Row>(extra).is_err(), "unknown fields");
        let mut wrong = row;
        wrong["untrusted"] = json!("false");
        assert!(serde_json::from_value::<Row>(wrong).is_err(), "type confusion");
    }

    #[test]
    fn discussions_allow_the_truncation_marker() {
        let d: Vec<Discussion> = serde_json::from_value(json!([
            {"discussion_id": "ab", "resolvable": true, "resolved": false, "notes": [{"note_id": 1, "author": "a", "untrusted": true,
              "created_at": "", "body": "x", "body_truncated": false, "system": false, "internal": false, "file": null, "line": null}]},
            {"truncated": true}
        ]))
        .unwrap();
        assert_eq!(d[1].truncated, Some(true));
        assert!(serde_json::from_value::<Discussion>(json!({"truncated": true, "html": "<b>"})).is_err());
    }
}

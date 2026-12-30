//! 備份與還原 (`docs/backup.md`)。

use serde::{Deserialize, Serialize};

use crate::wire::Id;

/// 主機 `name` 的備份存在這台的情況 (`HostView::backup`)
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BackupView {
    /// 最新一份的時間 (epoch ms)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    /// 拿不到新的一份的原因 (會再試)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// 連不上已有一段時間：它的對話改由備份讀出
    #[serde(default)]
    pub shown: bool,
}

/// 從備份還原後先暫停的一件事
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RestoredView {
    pub id: u64,
    /// `message`、`thread`、`notice`、`agent`、`quota`、`schedule`、`wake`、`watch`、`flow`、`task`
    pub kind: String,
    pub agent: Option<String>,
    /// 對話與它的標題
    pub chat: Option<String>,
    pub title: Option<String>,
    pub text: String,
}

/// `restored.decide`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RestoredDecide {
    pub id: Id,
    /// 繼續，或不做
    pub resume: bool,
}

/// 主機 `name` 的記憶同步 (`HostView::memory`，`docs/hosts.md`「記憶」)
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MemorySync {
    /// `ask`、`auto`、`off`
    pub mode: String,
    /// 上次同步成功 (epoch ms)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// 沒有同步的檔案 (`<Agent>/<檔案>`)：含已登記的秘密，或讀不到
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<String>,
}

/// 另一台的 Agent 改了記憶，等你決定要不要收進這台 (`memories.list`)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MemoryView {
    pub from: String,
    pub agent: String,
    /// 你看到的內容：之後又改過時不能用這一份決定
    pub digest: String,
    pub files: Vec<MemoryFile>,
    /// 已經收下，等這台的 Agent 做完回合才寫入
    pub waiting: bool,
    /// 太長，沒有全部列出
    pub cut: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MemoryFile {
    /// `memory/<檔名>.md`、`CLAUDE.md`，或 `lessons` (核准過的檢討)
    pub name: String,
    /// `add`、`edit`、`delete`
    pub kind: String,
    pub hunks: Vec<MemoryHunk>,
    /// 新的內容有幾個看不見的字元
    pub hidden: u32,
    /// 記憶索引收下後超過 Claude Code 會載入的長度
    pub long: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MemoryHunk {
    /// 在這台檔案的第幾行
    pub line: u32,
    pub old: Vec<String>,
    pub new: Vec<String>,
    /// 兩台都改了：要選一台的
    pub clash: bool,
}

/// `memories.decide`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MemoryDecide {
    pub from: crate::agents::Name,
    pub agent: crate::agents::Name,
    pub digest: String,
    pub accept: bool,
    /// 兩台都改過的檔案中，用那一台的
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub theirs: Vec<String>,
}

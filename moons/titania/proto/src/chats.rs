//! WebUI 的對話 (`docs/web/chats.md`)：op 參數與結果。
//! 參數 `deny_unknown_fields`、型別精確、範圍外一律拒絕；結果由 core 產生、titania 嚴格解析。

use serde::{Deserialize, Deserializer, Serialize};

use crate::agents::{Document, Effort, Model, Name, nullable};
use crate::artifacts::SiteUrl;
use crate::text::{Invalid, TaskTitle, check_text};
use crate::wire::{Id, MAX_ID};

/// 送出的文字的上限 (bytes)
pub const MAX_TEXT: usize = 64 * 1024;
/// `chats.events` 一次最多的事件數
pub const MAX_EVENTS: usize = 200;
/// repo 路徑的上限 (bytes)
pub const MAX_REPO: usize = 1024;

/// 對話 id、權限詢問的 id：小寫的 UUID (`8-4-4-4-12` 個 hex)。大寫、大括號、URN 都拒絕
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct ChatId(String);

impl ChatId {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        let ok = s.len() == 36
            && s.bytes().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
            });
        if ok {
            Ok(Self(s.to_string()))
        } else {
            Err(Invalid {
                field: "id",
                reason: "must be a lowercase UUID",
            })
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for ChatId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        ChatId::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// 送出的文字：1..=64 KiB，可換行與 tab，不含其他控制、bidi、零寬字元，NFC，不全是空白
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ChatText(Document<MAX_TEXT>);

impl ChatText {
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl<'de> Deserialize<'de> for ChatText {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let doc = Document::deserialize(d)?;
        if doc.as_str().trim().is_empty() {
            return Err(serde::de::Error::custom("empty"));
        }
        Ok(Self(doc))
    }
}

/// Agent 登記的 repo 路徑：1..=1024 bytes，單行，不含控制、bidi、零寬字元 (core 再比對登記的清單，位元組完全相等)
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct RepoPath(String);

impl RepoPath {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        if s.is_empty() || s.len() > MAX_REPO {
            return Err(Invalid {
                field: "repo",
                reason: "must be 1 to 1024 bytes",
            });
        }
        check_text("repo", s, false)?;
        Ok(Self(s.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for RepoPath {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        RepoPath::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

// ---------------------------------------------------------------- 參數

/// `chats.events`：`after` 之後的事件 (0..=2^53−1)；有 `before` 時是兩者之間最新的一頁 (往前翻)
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatEvents {
    pub id: ChatId,
    #[serde(deserialize_with = "after")]
    pub after: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Id>,
}

fn after<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    let v = u64::deserialize(d)?;
    if v <= MAX_ID {
        Ok(v)
    } else {
        Err(serde::de::Error::custom("out of range"))
    }
}

/// `chats.start`：以文字開始新對話，或「立即開始」一個任務 (可接續這個 Agent 的一段對話)
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ChatStart {
    pub agent: Name,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<ChatText>,
    #[serde(skip_serializing_if = "Files::is_empty")]
    pub files: Files,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// 使用者確認要開始不受信任的任務 (WebUI 的確認對話框)；只能與任務一起
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untrusted_ok: bool,
    /// 這段對話的模型、effort；省略為 Agent 的設定。只能與文字一起
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<Model>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
    /// 這次送出的編號 (UUID)：重試時相同，core 只送一次
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request: Option<ChatId>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStart {
    agent: Name,
    #[serde(default)]
    text: Option<ChatText>,
    #[serde(default)]
    files: Files,
    #[serde(default)]
    task_id: Option<Id>,
    #[serde(default)]
    chat_id: Option<ChatId>,
    #[serde(default)]
    untrusted_ok: bool,
    #[serde(default)]
    model: Option<Model>,
    #[serde(default)]
    effort: Option<Effort>,
    #[serde(default)]
    request: Option<ChatId>,
}

impl<'de> Deserialize<'de> for ChatStart {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let r = RawStart::deserialize(d)?;
        if r.task_id.is_some() && (r.model.is_some() || r.effort.is_some()) {
            return Err(serde::de::Error::custom("model and effort only go with text"));
        }
        // 訊息 (文字、檔案或兩者) 與任務恰好一個；接續的對話只能與任務一起
        let message = r.text.is_some() || !r.files.is_empty();
        match (message, &r.task_id, &r.chat_id) {
            (true, None, None) if !r.untrusted_ok => Ok(ChatStart {
                agent: r.agent,
                text: r.text,
                files: r.files,
                task_id: None,
                chat_id: None,
                untrusted_ok: false,
                model: r.model,
                effort: r.effort,
                request: r.request,
            }),
            (false, Some(_), _) => Ok(ChatStart {
                agent: r.agent,
                text: None,
                files: Files::default(),
                task_id: r.task_id,
                chat_id: r.chat_id,
                untrusted_ok: r.untrusted_ok,
                model: None,
                effort: None,
                request: r.request,
            }),
            _ => Err(serde::de::Error::custom(
                "give either text or files, or task_id with an optional chat_id",
            )),
        }
    }
}

/// 一則訊息最多附幾個檔案
pub const MAX_FILES: usize = 10;
/// 上傳的一個檔案的上限 (bytes)
pub const MAX_UPLOAD: u64 = 20 * 1024 * 1024;
/// 上傳一段的上限 (bytes)：base64 後仍在 [`crate::wire::MAX_LINE`] 以內
pub const UPLOAD_PART: usize = 512 * 1024;
/// 上傳的檔名的長度 (bytes)
pub const MAX_FILE_NAME: usize = 200;

/// 訊息附的檔案：上傳完成的 id，最多 [`MAX_FILES`] 個、不重複
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Files(Vec<ChatId>);

impl Files {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(ChatId::as_str)
    }
}

impl<'de> Deserialize<'de> for Files {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Vec::<ChatId>::deserialize(d)?;
        if v.len() > MAX_FILES {
            return Err(serde::de::Error::custom("too many files"));
        }
        if (1..v.len()).any(|i| v[..i].contains(&v[i])) {
            return Err(serde::de::Error::custom("a file is listed twice"));
        }
        Ok(Self(v))
    }
}

/// 上傳的檔名：單行，1..=200 bytes，沒有路徑、控制或看不見的字元
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct FileName(String);

impl FileName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for FileName {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        check_text("name", &s, false).map_err(serde::de::Error::custom)?;
        let bad = s.trim() != s || s.len() > MAX_FILE_NAME || s.contains(['/', '\\']);
        if bad || matches!(s.as_str(), "" | "." | "..") {
            return Err(serde::de::Error::custom("not a file name"));
        }
        Ok(Self(s))
    }
}

/// `chats.upload`：上傳檔案的一段。沒有 `id` 時是新的檔案，要有 `agent`、`name`、`bytes`；
/// `offset` 必須等於已收到的長度
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatUpload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<ChatId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<Name>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<FileName>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    pub offset: u64,
    /// 標準 base64，解碼後最多 [`UPLOAD_PART`]
    pub data: String,
}

/// `chats.upload` 的結果。`done`：檔案完整了，可以附在訊息
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatUploaded {
    pub id: String,
    pub done: bool,
}

/// `chats.upload_read`：上傳的圖片的第 `part` 段 (從 0)；結果為 [`ImagePart`]
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatUploadRead {
    pub id: ChatId,
    #[serde(deserialize_with = "small")]
    pub part: u64,
}

/// `chats.send`：下一句 (文字、檔案或兩者)。`now`：回合進行中時中斷它、立即送出 (預設排入)
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(try_from = "RawSend")]
pub struct ChatSend {
    pub id: ChatId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<ChatText>,
    #[serde(skip_serializing_if = "Files::is_empty")]
    pub files: Files,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub now: bool,
    /// 這次送出的編號 (UUID)：重試時相同，core 只送一次
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request: Option<ChatId>,
    /// 回覆這段對話中的哪一則 (事件的 `seq`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<Id>,
    /// 看著哪一份 Artifact 寫的
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact: Option<crate::artifacts::ArtifactPick>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSend {
    id: ChatId,
    #[serde(default)]
    text: Option<ChatText>,
    #[serde(default)]
    files: Files,
    #[serde(default)]
    now: bool,
    #[serde(default)]
    request: Option<ChatId>,
    #[serde(default)]
    reply: Option<Id>,
    #[serde(default)]
    artifact: Option<crate::artifacts::ArtifactPick>,
}

impl TryFrom<RawSend> for ChatSend {
    type Error = &'static str;

    fn try_from(r: RawSend) -> Result<Self, Self::Error> {
        if r.text.is_none() && r.files.is_empty() {
            return Err("give text, files or both");
        }
        let RawSend {
            id,
            text,
            files,
            now,
            request,
            reply,
            artifact,
        } = r;
        Ok(Self {
            id,
            text,
            files,
            now,
            request,
            reply,
            artifact,
        })
    }
}

/// `chats.commands`：這個 Agent 的對話可以用的 `/名稱`
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatCommands {
    pub agent: Name,
}

/// `chats.commands` 的結果 (依名稱排序)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SlashCommands {
    pub commands: Vec<SlashCommand>,
}

/// 一個 Skill 或指令；內建與專案的只有名稱
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SlashCommand {
    /// 不含 `/`
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// 參數的說明 (`argument-hint`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// 只有寫在訊息開頭才有效 (`/compact`，與 Agent 不能自己用的 Skill)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub start_only: bool,
}

/// `chats.stop`、`chats.close`
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatById {
    pub id: ChatId,
}

/// `chats.unsend`：等其他主機連上才送的工作 ([`FarWork`]) 不送了
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatUnsend {
    pub id: ChatId,
    pub work: Id,
}

/// `chats.rename`：改對話的標題 (之後 agent 的 `set_title` 不再覆蓋)
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatRename {
    pub id: ChatId,
    pub title: TaskTitle,
}

/// `chats.model`：這段對話之後的回合用的模型、effort。省略為不變，`null` 為 Agent 的設定；至少要有一個
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ChatModel {
    pub id: ChatId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<Option<Model>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<Option<Effort>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawModel {
    id: ChatId,
    #[serde(default, deserialize_with = "nullable")]
    model: Option<Option<Model>>,
    #[serde(default, deserialize_with = "nullable")]
    effort: Option<Option<Effort>>,
}

impl<'de> Deserialize<'de> for ChatModel {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let RawModel { id, model, effort } = RawModel::deserialize(d)?;
        if model.is_none() && effort.is_none() {
            return Err(serde::de::Error::custom("give model or effort"));
        }
        Ok(ChatModel { id, model, effort })
    }
}

/// `chats.unqueue`：取消回合進行中排入的訊息 (還沒送達的)；`chats.send_now`：中斷回合、立即送出它
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatUnqueue {
    pub id: ChatId,
    pub queue_id: Id,
}

/// `chats.permit`：回答權限詢問
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatPermit {
    pub id: ChatId,
    pub request_id: ChatId,
    pub allow: bool,
    /// 允許並在一段時間內不再詢問同一條規則 (只限 [`PermitView::grantable`] 有值的詢問)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<PermitGrant>,
}

/// 暫時或永久允許：`hour` 1 小時、`chat` 這段對話、`always` 改為通知 (`permissions.rules`，放寬)
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PermitGrant {
    Hour,
    Chat,
    Always,
}

/// `chats.diff`：Agent 登記的 repo 的變更
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatDiff {
    pub id: ChatId,
    pub repo: RepoPath,
}

/// `chats.image`：`tool_result` 事件 `seq` 的第 `n` 張圖片 (從 0)，分段讀取的第 `part` 段 (從 0)
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatImageRead {
    pub id: ChatId,
    pub seq: Id,
    #[serde(deserialize_with = "small")]
    pub n: u64,
    #[serde(deserialize_with = "small")]
    pub part: u64,
}

/// Agent 提到的檔案路徑：1..=1024 bytes，單行，不含控制、bidi、零寬字元 (能不能開啟由 core 依實際的檔案判斷)
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct FilePath(String);

impl FilePath {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        if s.is_empty() || s.len() > MAX_REPO {
            return Err(Invalid {
                field: "path",
                reason: "must be 1 to 1024 bytes",
            });
        }
        check_text("path", s, false)?;
        Ok(Self(s.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for FilePath {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        FilePath::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// `chats.file`：檢視這段對話提到的檔案 (文字)。`path` 為容器內的絕對路徑，或相對於 Agent 的資料夾、repo
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatFile {
    pub id: ChatId,
    pub path: FilePath,
}

/// 一次最多問幾個路徑在不在
pub const MAX_CHECK: usize = 50;

/// `chats.files`：這段對話提到的檔案還在不在，找法同 [`ChatFile`]，不讀內容
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatFiles {
    pub id: ChatId,
    #[serde(deserialize_with = "check_paths")]
    pub paths: Vec<FilePath>,
}

fn check_paths<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<FilePath>, D::Error> {
    let list = Vec::<FilePath>::deserialize(d)?;
    if list.is_empty() || list.len() > MAX_CHECK {
        return Err(serde::de::Error::custom(format!("paths: must have 1 to {MAX_CHECK}")));
    }
    Ok(list)
}

/// `chats.files` 的結果：依序對應 `paths`；`None` 為不知道 (容器沒有在執行、不在看得到的位置)
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FilesThere {
    pub there: Vec<Option<bool>>,
}

/// `chats.file_open`：在主機上以本機的 App 開啟；`reveal` 只標出位置
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatFileOpen {
    pub id: ChatId,
    pub path: FilePath,
    pub reveal: bool,
}

/// `uran-bg` 的名稱：`[a-z0-9][a-z0-9-]{0,31}` (同 `runtime/agent/uran-bg.sh`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct JobName(String);

impl JobName {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        let ok = (1..=32).contains(&s.len())
            && !s.starts_with('-')
            && s.bytes()
                .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase() || b == b'-');
        if ok {
            Ok(Self(s.to_string()))
        } else {
            Err(Invalid {
                field: "name",
                reason: "must be [a-z0-9-], up to 32 characters",
            })
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for JobName {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        JobName::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// `chats.jobs` 的結果：這段對話的背景工作，先開始的在前
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatJobs {
    pub jobs: Vec<ChatJob>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatJob {
    /// `uran-bg` 啟動的 (同一個 Agent 的對話共用)；省略為這個回合留在背景的指令
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<JobName>,
    pub pid: Id,
    /// 程序的開始時間 (容器開機後的 clock tick)：pid 重用時分得出來
    pub start: Id,
    /// 已遮蔽、截短
    pub command: String,
    /// 已執行多久
    pub seconds: u64,
}

/// `chats.job_stop`：停止 [`ChatJobs`] 列出的一個，三個欄位都要與現在的相同
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatJobStop {
    pub id: ChatId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<JobName>,
    pub pid: Id,
    pub start: Id,
}

/// `chats.job_log` 一次最多的行數 (同 `uran-bg logs`)
pub const MAX_JOB_LINES: u64 = 500;

/// `chats.job_log`：`uran-bg` 啟動的程式最後幾行輸出
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatJobRead {
    pub id: ChatId,
    pub name: JobName,
    #[serde(deserialize_with = "job_lines")]
    pub lines: u64,
}

fn job_lines<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    match u64::deserialize(d)? {
        n @ 1..=MAX_JOB_LINES => Ok(n),
        _ => Err(serde::de::Error::custom("lines must be 1-500")),
    }
}

/// `chats.job_log` 的結果 (已遮蔽)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatJobLog {
    pub text: String,
    /// 前面還有沒列出的行
    pub more: bool,
}

/// `chats.browser`：這段對話的 Agent 正在用的瀏覽器畫面。`after` 為手上畫面的 `seq` (沒有時為 1)
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BrowserRead {
    pub id: ChatId,
    pub after: Id,
    /// 換分頁：只在選的那一次帶
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab: Option<TabPick>,
    /// 專案網站：沒有開著就啟動。省略為 Agent 的瀏覽器
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<SiteUrl>,
}

/// 要看的分頁：`latest` (最後開的)，或分頁的 id (Chromium 的 target id：32 個大寫 hex)
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct TabPick(String);

impl TabPick {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        if s == "latest" || is_tab_id(s) {
            Ok(Self(s.to_string()))
        } else {
            Err(Invalid {
                field: "tab",
                reason: "must be latest or a tab id",
            })
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for TabPick {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        TabPick::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// 分頁的 id：32 個大寫 hex
pub fn is_tab_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
}

/// 圖片的編號與段數：0..=99
pub(crate) fn small<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    let v = u64::deserialize(d)?;
    if v > 99 {
        return Err(serde::de::Error::custom("must be 0..=99"));
    }
    Ok(v)
}

// ---------------------------------------------------------------- 結果

/// 等待回答的權限詢問
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PermitView {
    pub request_id: String,
    pub tool: String,
    /// tool 的輸入 (JSON 文字；遮蔽秘密、截到 16 KiB)
    pub input: String,
    pub truncated: bool,
    /// 完整輸入的 SHA-256 (小寫 hex)
    pub sha256: String,
    /// 自動拒絕的時間 (epoch 毫秒)
    pub expires_ms: i64,
    /// 可以暫時或永久允許的規則 (編輯 `CLAUDE.md`、`.claude/`)；其他詢問為 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grantable: Option<String>,
    /// 同一批之後的呼叫，claude 還沒問到，可以先允許：輪到時內容相同才套用；還沒開始計時 (`expires_ms` 不適用)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub queued: bool,
    /// 主對話正在決定 (你仍可回答)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub with_parent: bool,
    /// 內容命中的掃描規則與位置，或掃描要詢問的原因：只由你回答
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scan: Option<String>,
}

/// 一段對話
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatView {
    pub id: String,
    pub agent: String,
    pub environment: String,
    /// `web`、`auto`
    pub origin: String,
    /// `running`、`waiting`、`review`、`idle`、`failed`、`closed`
    pub state: String,
    pub task_id: Option<u64>,
    pub title: String,
    pub turn: u64,
    pub created_ms: i64,
    pub updated_ms: i64,
    /// 還沒回答的權限詢問 (可以同時好幾個；`queued` 的在後)。清單 (`chats.list`、`chats.threads`) 為空，只在事件頁帶上
    #[serde(default)]
    pub permits: Vec<PermitView>,
    /// Thread 的主對話 (`docs/web/threads.md`)
    #[serde(default)]
    pub parent: Option<String>,
    /// Thread 最後一次 `report`
    #[serde(default)]
    pub report: Option<ReportView>,
    /// 這段對話開過的 Thread 數 (含已結束的)
    #[serde(default)]
    pub threads: u32,
    /// 回合進行中排入的訊息 (回合結束後合併成下一個回合；只有事件頁帶上)
    #[serde(default)]
    pub queued: Vec<QueuedView>,
    /// agent 以 Task 工具 (TodoWrite、TaskCreate、TaskUpdate) 列出的計畫與進度
    #[serde(default)]
    pub plan: Option<PlanView>,
    /// 最近一個回合實際使用的模型 (claude 的 init 回報)；還沒有回合或剛改過時為 [`Self::turn_model`]
    #[serde(default)]
    pub model: Option<String>,
    /// 這段對話指定的模型 (`chats.model`、`chats.start`、`spawn_thread`)；None 為 Agent 的設定
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_model: Option<String>,
    /// 這段對話指定的 effort (同上)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// 有還沒回答的選擇題
    #[serde(default)]
    pub asked: bool,
    /// 等配額重置後續跑 (`docs/tasks.md`「配額用完後續跑」)；沒有等待時為 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_wait: Option<QuotaWaitView>,
    /// 流程的步驟：哪次執行 (只有事件頁帶上)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow: Option<ChatFlow>,
    /// 這段主對話在哪些主機開過 Thread：加入的主機的名稱，`.` 為連進來的電腦，經它轉送的為它對那台的稱呼
    /// (只有事件頁帶上)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub thread_hosts: Vec<String>,
    /// 主對話在另一台主機的 Thread (只有事件頁帶上)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main: Option<ChatMain>,
    /// 等其他主機連上才送的工作 (只有事件頁帶上，以下同)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unsent: Vec<FarWork>,
    /// 替哪一台主機的大廳開的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lobby_host: Option<String>,
    /// 讀到疑似指示，之後對外的動作要你核准，直到你解除 (core 的 `scan_holds`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scan_hold: Option<String>,
}

/// 還沒送出的一件
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FarWork {
    pub id: u64,
    pub host: String,
    /// 要開的 Thread 的 Agent；傳給已有的 Thread 時為 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub text: String,
}

/// Thread 的主對話所在的主機
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatMain {
    /// 主對話的 Agent (`<主機>:<Agent>`)
    pub agent: String,
    /// 加入的主機的名稱，或轉送的電腦對那台的稱呼；連進來的電腦為 None (從這台連不過去)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// 對話是哪次執行的步驟
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatFlow {
    pub run: u64,
    /// 執行在哪台主機：連過去的為名稱，連進來的電腦為 `.`；這台為 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// 從哪段對話開始的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
}

/// 對話在等配額重置
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct QuotaWaitView {
    /// `5h`、`7d`
    pub window: String,
    /// 續跑的時間 (ms)
    pub resume_ms: i64,
    /// 第幾次因配額中斷
    pub attempts: u32,
    /// `limit` (回合被擋下)、`agent` (agent 預約)
    pub source: String,
    /// agent 預約時留下的交接 (core 已遮蔽；不可信的文字，只以純文字顯示)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// 計畫最多顯示的項目數 (多的不記錄)
pub const MAX_PLAN_STEPS: usize = 50;
/// 計畫每一項的字元數上限
pub const MAX_PLAN_TEXT: usize = 200;

/// 對話的計畫：agent 寫的文字 (core 已遮蔽、換掉看不見的字元、截斷)，只以純文字顯示。
/// 對話清單 (`chats.list`) 與已封存的 Thread (`chats.threads`) 只帶進度，`steps` 為空；事件頁與未封存的 Thread 帶完整的項目
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PlanView {
    /// 已完成的項目數
    pub done: u32,
    /// 項目數
    pub total: u32,
    /// 進行中的第一項
    pub current: Option<String>,
    #[serde(default)]
    pub steps: Vec<PlanStep>,
}

/// 計畫的一項
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PlanStep {
    pub text: String,
    /// `pending`、`in_progress`、`completed`
    pub status: String,
}

/// 排入的訊息
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct QueuedView {
    pub id: u64,
    pub text: String,
    /// 主對話排入的 (`message_thread`)：它的 Agent；使用者的省略
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub created_ms: i64,
}

/// Thread 以 `report` 回報的內容
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReportView {
    /// `review_ready`、`blocked`、`note`
    pub status: String,
    pub summary: String,
    pub ts_ms: i64,
}

/// `chats.threads` 的結果：主對話的所有 Thread (含已結束的)，最近有活動的在前
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ThreadList {
    pub threads: Vec<ChatView>,
    /// 超過回應大小，沒有全部列出
    pub truncated: bool,
}

/// `chats.list` 的結果
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatList {
    /// 最近有活動的在前
    pub chats: Vec<ChatView>,
    /// 還有更舊的對話沒有列出 (超過清單的上限)
    pub truncated: bool,
    /// 還沒結束的流程 (步驟的對話不在清單上逐一顯示)
    #[serde(default)]
    pub runs: Vec<crate::flows::RunView>,
}

/// 對話中的一個事件
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatEvent {
    pub seq: u64,
    pub ts_ms: i64,
    pub turn: u64,
    /// `user`、`text`、`tool_use`、`tool_result`、`permit` (詢問與回答，`allow` 為 `null`、`true`、`false`)、`turn_end`、
    /// `notice` (uran 的系統通知：給主對話的 Thread 通知)
    pub kind: String,
    /// `user` 的文字來自主對話 (主對話的 Agent 名稱)，不是使用者
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// 文字、tool 的結果、回合的結果
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// tool 名稱
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// tool 的輸入 (JSON 文字)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    /// `tool_use`、`tool_result`：呼叫的 id，結果依它接到呼叫 (之前記錄的事件沒有)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_use_id: Option<String>,
    /// `permit`：詢問的 id，回答依它接到詢問 (之前記錄的事件、沒有詢問就允許的沒有)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// tool 的結果是錯誤、回合失敗、權限詢問被拒絕
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub error: bool,
    /// 權限詢問的回答
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow: Option<bool>,
    /// 回合的耗時 (毫秒)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// 回合的用量 (claude 回報的 input、output token 數；沒有回報時省略)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    /// 內容超過上限被截斷
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// `tool_result`：結果裡的圖片 (內容以 `chats.image` 讀)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ChatImage>,
    /// `text`：Agent 附在回覆最後、建議使用者的回答 (已從 `text` 移除)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replies: Vec<String>,
    /// `text`：Agent 標出它在回覆的那一則 (使用者或主對話說的)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<ReplyTo>,
}

/// 被回覆的那一則：事件的 `seq` 與內容的開頭
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReplyTo {
    pub seq: u64,
    pub text: String,
}

/// tool 結果裡的一張圖片 (agent 提供的，類型與寬高由檔頭判斷)
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, default)]
pub struct ChatImage {
    /// `image/png`、`image/jpeg`、`image/webp`、`image/gif`；沒有保存時為空字串
    pub mime: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    /// 在對話的圖片檔中的位置
    pub offset: u64,
    /// 內容的 SHA-256 (小寫 hex)
    pub sha256: String,
    /// 沒有保存的原因：`off` (設定關閉)、`type`、`size`、`pixels`、`count`、`full` (這段對話的圖片已滿)、`error`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
}

/// `chats.image` 的結果：一段內容。`parts` 為 0 時圖片已清除
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ImagePart {
    pub mime: String,
    /// 標準 base64 (每段各自編碼)
    pub data: String,
    pub parts: u32,
}

/// 檔案能不能檢視
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FileState {
    Text,
    /// 不是文字 (圖片、PDF、執行檔等)
    Other,
    Folder,
    /// 相對路徑對到好幾個 ([`FileView::matches`])
    Many,
    #[default]
    Missing,
    /// 不在可以檢視的位置，或是憑證
    Refused,
    /// 容器沒有在執行
    Stopped,
}

/// `chats.file` 的結果。`path`、`bytes` 只在找到一個可以檢視的檔案時有值
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FileView {
    pub state: FileState,
    /// 容器內實際的路徑
    pub path: String,
    /// 在 Agent 那台主機上的路徑 (只有 workspace 的)
    pub host_path: Option<String>,
    pub bytes: u64,
    /// 遮蔽秘密後的內容
    pub text: String,
    /// `text` 只有前面一段
    pub truncated: bool,
    pub matches: Vec<String>,
    /// 執行 WebUI 的這台用哪個 App 開文字檔 ([`crate::settings::TEXT_APPS`])；`folder` 為只能打開所在的資料夾
    pub app: String,
}

/// `chats.file_read`：檔案的第 `part` 段 (從 0，一段 512 KiB)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatFileRead {
    pub id: ChatId,
    pub path: FilePath,
    #[serde(deserialize_with = "small")]
    pub part: u64,
}

/// `chats.file_read` 的結果：`state` 有值時沒有讀 (原因)
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FileChunk {
    pub state: Option<FileOpen>,
    /// 容器內實際的路徑
    pub path: String,
    /// 整個檔案的大小
    pub bytes: u64,
    /// 各段相同才是同一份內容
    pub version: String,
    /// 標準 base64
    pub data: String,
    pub matches: Vec<String>,
}

/// 開啟檔案的結果
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FileOpen {
    /// 以文字編輯器或「預覽程式」開啟
    Opened,
    /// 只標出位置 (不能安全開啟的格式、資料夾)
    Revealed,
    /// 相對路徑對到好幾個 ([`FileOpened::matches`])
    Many,
    Missing,
    /// 在不能開的位置，或是憑證
    Refused,
    /// 要抓副本的：資料夾、超過 20 MiB、容器沒有在執行
    Folder,
    Large,
    Stopped,
    /// 選的文字編輯器沒有安裝
    NoApp,
}

/// `chats.file_open` 的結果
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FileOpened {
    pub state: FileOpen,
    /// 開的是唯讀的副本，改了不會寫回去
    pub copy: bool,
    /// 容器內的路徑
    pub matches: Vec<String>,
}

/// `chats.browser_hold`：接手 (`true`，Agent 的瀏覽器操作停住) 或交還
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BrowserHold {
    pub id: ChatId,
    pub hold: bool,
    /// 專案網站，否則是 Agent 的瀏覽器
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub site: bool,
}

/// `chats.browser_input`：接手時的操作。`tab` 是使用者看到的分頁：已換成別頁時整批不做
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BrowserInput {
    pub id: ChatId,
    pub tab: TabPick,
    #[serde(deserialize_with = "input_events")]
    pub events: Vec<InputEvent>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub site: bool,
}

/// 一次最多幾個操作
pub const MAX_INPUT_EVENTS: usize = 64;
/// 一次輸入的字數
pub const MAX_INPUT_TEXT: usize = 2000;

fn input_events<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<InputEvent>, D::Error> {
    let v = Vec::<InputEvent>::deserialize(d)?;
    if v.is_empty() || v.len() > MAX_INPUT_EVENTS {
        return Err(serde::de::Error::custom("1 to 64 events"));
    }
    Ok(v)
}

/// 一個操作。座標是畫面寬高的萬分比
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum InputEvent {
    Move { x: Ratio, y: Ratio },
    Down { x: Ratio, y: Ratio, count: Clicks },
    Up { x: Ratio, y: Ratio, count: Clicks },
    Wheel { x: Ratio, y: Ratio, dx: Scroll, dy: Scroll },
    Key { key: InputKey, shift: bool, ctrl: bool },
    Text { text: InputText },
}

macro_rules! ranged {
    ($(#[$doc:meta])* $name:ident, $t:ty, $range:expr) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
        #[serde(transparent)]
        pub struct $name($t);

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let v = <$t>::deserialize(d)?;
                if $range.contains(&v) {
                    Ok(Self(v))
                } else {
                    Err(serde::de::Error::custom("out of range"))
                }
            }
        }
    };
}
ranged! {
    /// 0..=10000
    Ratio, u16, 0..=10_000u16
}
ranged! {
    /// 第幾下連點
    Clicks, u8, 1..=3u8
}
ranged! {
    /// 捲動的像素
    Scroll, i16, -4000..=4000i16
}

/// 不是文字的按鍵 (文字以 `text` 送)
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum InputKey {
    Enter,
    Tab,
    Backspace,
    Delete,
    Escape,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Home,
    End,
    PageUp,
    PageDown,
    /// 只用於 Ctrl+A
    #[serde(rename = "a")]
    A,
}

impl std::fmt::Debug for InputKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InputKey(..)")
    }
}

/// 輸入的文字：可能是密碼，`Debug` 不顯示內容。控制字元只收換行與 tab
#[derive(Serialize, PartialEq, Eq)]
#[serde(transparent)]
pub struct InputText(String);

impl std::fmt::Debug for InputText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InputText(..)")
    }
}

impl<'de> Deserialize<'de> for InputText {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        let chars = s.chars().count();
        if chars == 0 || chars > MAX_INPUT_TEXT || s.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
            return Err(serde::de::Error::custom("invalid text"));
        }
        Ok(Self(s))
    }
}

/// 瀏覽器的一個分頁
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BrowserTab {
    pub id: String,
    pub url: String,
    pub title: String,
}

/// `chats.browser` 的結果。`data` 只在有比 `after` 新的畫面時才有
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BrowserView {
    pub seq: u64,
    /// 有開著的瀏覽器
    pub open: bool,
    /// 開著的分頁，新的在前 (最多 20 個)；網址不含參數
    pub tabs: Vec<BrowserTab>,
    /// 畫面是哪一個分頁
    pub shown: String,
    /// 使用者選了這個分頁；否則是最後開的
    pub picked: bool,
    /// 使用者接手中：Agent 的瀏覽器操作停住
    pub held: bool,
    /// 可以接手：找得到操作這個瀏覽器的程式，停得住它
    pub holdable: bool,
    pub width: u32,
    pub height: u32,
    /// JPEG 的標準 base64
    pub data: Option<String>,
    /// 開不了的原因：`chromium` 為沒有安裝 Chromium
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// `chats.events` 的結果
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatEventsPage {
    pub chat: ChatView,
    pub events: Vec<ChatEvent>,
    /// 還有更多事件 (再以最後一筆的 `seq` 讀)
    pub more: bool,
}

/// `chats.diff` 的結果
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DiffView {
    /// Agent 登記的 repo (選單)
    pub repos: Vec<String>,
    /// `git diff` 的輸出 (遮蔽秘密)
    pub diff: String,
    /// 輸出超過上限，`diff` 只有前面的部分 (在行尾截斷)
    pub truncated: bool,
    /// Environment 的容器在執行；沒在執行時不讀取，`diff` 為空字串
    pub running: bool,
}

/// `chats.start` 的結果
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatStarted {
    pub id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

    #[test]
    fn chat_id_is_a_lowercase_uuid() {
        assert!(ChatId::parse(ID).is_ok());
        for bad in [
            "0F8FAD5B-D9CB-469F-A165-70867728950E",
            "{0f8fad5b-d9cb-469f-a165-70867728950e}",
            "urn:uuid:0f8fad5b-d9cb-469f-a165-70867728950e",
            "0f8fad5bd9cb469fa16570867728950e",
            "0f8fad5b-d9cb-469f-a165-70867728950g",
            "0f8fad5b-d9cb-469f-a165-70867728950e ",
            "0f8fad5b-d9cb-469f-a165_70867728950e",
            "",
            "０f8fad5b-d9cb-469f-a165-7086772895",
        ] {
            assert!(ChatId::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn model_changes_only_what_is_given() {
        let get = |s: &str| serde_json::from_str::<ChatModel>(&format!(r#"{{"id":"{ID}"{s}}}"#));
        let a = get(r#","model":"claude-opus-5-5""#).unwrap();
        assert_eq!(a.model.as_ref().unwrap().as_ref().unwrap().as_str(), "claude-opus-5-5");
        assert_eq!(a.effort, None);
        let b = get(r#","model":null,"effort":"max""#).unwrap();
        assert_eq!(b.model, Some(None));
        // 轉送給 core 時，省略與 null 仍分得開
        for x in [a, b] {
            let text = serde_json::to_string(&x).unwrap();
            assert_eq!(serde_json::from_str::<ChatModel>(&text).unwrap(), x);
        }
        for bad in [
            "",
            r#","model":"-m""#,
            r#","model":"Opus""#,
            r#","effort":"none""#,
            r#","x":1"#,
        ] {
            assert!(get(bad).is_err(), "{bad}");
        }
        let start = |s: &str| serde_json::from_str::<ChatStart>(&format!(r#"{{"agent":"main",{s}}}"#));
        let s = start(r#""text":"hi","model":"opus","effort":"high""#).unwrap();
        assert_eq!(s.model.unwrap().as_str(), "opus");
        assert_eq!(s.effort.unwrap().as_str(), "high");
        assert!(start(r#""task_id":3,"effort":"high""#).is_err(), "task");
    }

    #[test]
    fn upload_names_and_file_lists_are_strict() {
        let name = |s: &str| serde_json::from_value::<FileName>(serde_json::json!(s)).is_ok();
        for good in ["a.png", "螢幕截圖 2026.png", ".gitignore", "a..b", &"x".repeat(200)] {
            assert!(name(good), "{good}");
        }
        for bad in [
            "",
            ".",
            "..",
            "../a",
            "a/b",
            "/a",
            "a\\b",
            "a\nb",
            "a\0",
            " a",
            "a ",
            "a\u{202e}gnp.exe",
            "a\u{200b}",
            "e\u{301}.txt",
            &"x".repeat(201),
        ] {
            assert!(!name(bad), "{bad:?}");
        }
        let files = |v: serde_json::Value| serde_json::from_value::<Files>(v).is_ok();
        let id = |n: usize| format!("0f8fad5b-d9cb-469f-a165-7086772895{n:02}");
        let many = |n: usize| serde_json::json!((0..n).map(id).collect::<Vec<_>>());
        assert!(files(many(0)) && files(many(MAX_FILES)));
        assert!(!files(many(MAX_FILES + 1)), "too many");
        assert!(!files(serde_json::json!([ID, ID])), "twice");
        assert!(!files(serde_json::json!(["../x"])));
        let start = |s: String| serde_json::from_str::<ChatStart>(&s).is_ok();
        assert!(start(format!(r#"{{"agent":"main","files":["{ID}"]}}"#)));
        assert!(!start(format!(r#"{{"agent":"main","task_id":3,"files":["{ID}"]}}"#)));
    }

    #[test]
    fn browser_input_is_strict_and_never_printed() {
        let id = "0f8fad5b-d9cb-469f-a165-70867728950e";
        let tab = "8D6F0A3C5E7B9124D0C1E2F3A4B5C6D7";
        let read = |events: String| {
            serde_json::from_str::<BrowserInput>(&format!(r#"{{"id":"{id}","tab":"{tab}","events":{events}}}"#))
        };
        let ok = r#"[{"type":"move","x":0,"y":10000},{"type":"down","x":1,"y":2,"count":2},{"type":"up","x":1,"y":2,"count":2},{"type":"wheel","x":1,"y":2,"dx":0,"dy":-120},{"type":"key","key":"Enter","shift":false,"ctrl":false},{"type":"text","text":"hunter2 密碼"}]"#;
        let v = read(ok.into()).unwrap();
        let shown = format!("{v:?}");
        assert!(!shown.contains("hunter2") && !shown.contains("Enter"), "{shown}");
        assert_eq!(
            serde_json::to_value(&v.events).unwrap(),
            serde_json::from_str::<serde_json::Value>(ok).unwrap()
        );
        let text = |s: &str| format!(r#"[{{"type":"text","text":{}}}]"#, serde_json::json!(s));
        assert!(read(text(&"長".repeat(MAX_INPUT_TEXT))).is_ok());
        let one = r#"{"type":"move","x":1,"y":1}"#;
        for bad in [
            "[]".to_string(),
            format!("[{}]", vec![one; MAX_INPUT_EVENTS + 1].join(",")),
            text(""),
            text("a\u{1b}[31m"),
            text("a\0"),
            text(&"a".repeat(MAX_INPUT_TEXT + 1)),
            r#"[{"type":"move","x":10001,"y":1}]"#.into(),
            r#"[{"type":"move","x":-1,"y":1}]"#.into(),
            r#"[{"type":"move","x":1,"y":1,"button":"right"}]"#.into(),
            r#"[{"type":"down","x":1,"y":1,"count":0}]"#.into(),
            r#"[{"type":"wheel","x":1,"y":1,"dx":0,"dy":4001}]"#.into(),
            r#"[{"type":"key","key":"F12","shift":false,"ctrl":false}]"#.into(),
            r#"[{"type":"key","key":"Enter","shift":false,"ctrl":false,"meta":true}]"#.into(),
            r#"[{"type":"Runtime.evaluate","expression":"1"}]"#.into(),
        ] {
            assert!(read(bad.clone()).is_err(), "{}", &bad[..bad.len().min(80)]);
        }
    }

    #[test]
    fn tab_is_latest_or_a_target_id() {
        let id = "8D6F0A3C5E7B9124D0C1E2F3A4B5C6D7";
        for ok in ["latest", id] {
            assert_eq!(TabPick::parse(ok).unwrap().as_str(), ok);
        }
        for bad in [
            "",
            "Latest",
            "latest\n",
            &id.to_lowercase(),
            &id[1..],
            &format!("{id}0"),
            &format!("{}\n", &id[1..]),
            "８D6F0A3C5E7B9124D0C1E2F3A4B5C6",
            "../../../../../../../../etc/passw",
        ] {
            assert!(TabPick::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn start_takes_text_or_task() {
        let ok = |s: &str| serde_json::from_str::<ChatStart>(s).is_ok();
        assert!(ok(r#"{"agent":"main","text":"hi"}"#));
        assert!(ok(r#"{"agent":"main","task_id":3}"#));
        assert!(ok(&format!(r#"{{"agent":"main","task_id":3,"chat_id":"{ID}"}}"#)));
        assert!(!ok(r#"{"agent":"main"}"#), "neither");
        assert!(!ok(r#"{"agent":"main","text":"hi","task_id":3}"#), "both");
        assert!(
            !ok(&format!(r#"{{"agent":"main","text":"hi","chat_id":"{ID}"}}"#)),
            "chat without task"
        );
        assert!(!ok(r#"{"agent":"main","text":"hi","x":1}"#), "unknown field");
        assert!(!ok(r#"{"agent":"Main","text":"hi"}"#), "bad agent");
        assert!(!ok(r#"{"agent":"main","task_id":"3"}"#), "string id");
        assert!(!ok(r#"{"agent":"main","task_id":0}"#), "zero id");
        assert!(ok(r#"{"agent":"main","task_id":3,"untrusted_ok":true}"#));
        assert!(
            !ok(r#"{"agent":"main","text":"hi","untrusted_ok":true}"#),
            "untrusted_ok without task"
        );
        assert!(
            !ok(r#"{"agent":"main","task_id":3,"untrusted_ok":"true"}"#),
            "string flag"
        );
        assert!(!ok(r#"{"agent":"main","task_id":3,"untrusted_ok":1}"#), "number flag");
    }

    #[test]
    fn text_rules() {
        let ok = |s: &str| serde_json::from_value::<ChatText>(serde_json::json!(s)).is_ok();
        assert!(ok("line 1\n\tline 2"));
        assert!(!ok(""));
        assert!(!ok(" \n\t"));
        assert!(!ok("a\u{200b}b"), "zero width");
        assert!(!ok("a\u{202e}b"), "bidi");
        assert!(!ok("a\rb"), "carriage return");
        assert!(!ok("e\u{301}"), "not NFC");
        assert!(ok(&"a".repeat(MAX_TEXT)));
        assert!(!ok(&"a".repeat(MAX_TEXT + 1)));
    }

    #[test]
    fn events_and_diff_args() {
        let ev = |s: String| serde_json::from_str::<ChatEvents>(&s).is_ok();
        assert!(ev(format!(r#"{{"id":"{ID}","after":0}}"#)));
        assert!(ev(format!(r#"{{"id":"{ID}","after":{MAX_ID}}}"#)));
        assert!(!ev(format!(r#"{{"id":"{ID}","after":{}}}"#, MAX_ID + 1)));
        assert!(!ev(format!(r#"{{"id":"{ID}","after":-1}}"#)));
        assert!(!ev(format!(r#"{{"id":"{ID}"}}"#)));
        let before = |b: String| ev(format!(r#"{{"id":"{ID}","after":0,"before":{b}}}"#));
        assert!(before("1".into()));
        assert!(before(MAX_ID.to_string()));
        for bad in ["0", "-1", "1.5", "\"1\""] {
            assert!(!before(bad.into()), "{bad}");
        }
        assert!(!before((MAX_ID + 1).to_string()));
        let diff = |r: &str| serde_json::from_value::<ChatDiff>(serde_json::json!({"id": ID, "repo": r})).is_ok();
        assert!(diff("gitlab/team/app/repo"));
        assert!(!diff(""));
        assert!(!diff("a\nb"));
        assert!(!diff("a\u{202e}b"));
        assert!(!diff(&"a".repeat(MAX_REPO + 1)));
    }

    #[test]
    fn permit_args() {
        let p = |s: String| serde_json::from_str::<ChatPermit>(&s).is_ok();
        assert!(p(format!(r#"{{"id":"{ID}","request_id":"{ID}","allow":true}}"#)));
        assert!(!p(format!(r#"{{"id":"{ID}","request_id":"{ID}","allow":"true"}}"#)));
        assert!(!p(format!(r#"{{"id":"{ID}","request_id":"{ID}","allow":1}}"#)));
        assert!(!p(format!(r#"{{"id":"{ID}","allow":true}}"#)));
    }
}

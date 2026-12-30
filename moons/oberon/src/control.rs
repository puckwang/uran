//! 與 core 的控制通道 (一行一個 JSON)。一次只有一條連線；已有連線時，新的連線直接關閉。
//!
//! | 方向 | 格式 |
//! |---|---|
//! | core → oberon 請求 | `{"id":N,"op":"init"\|"checkout"\|"fetch_discussion"\|"clone"\|"mr_info"\|"comment"\|"review"\|…,"args":{…}}` |
//! | oberon → core 回覆 | `{"id":N,"ok":true,"result":…}` 或 `{"id":N,"ok":false,"error":"…"}` |
//! | oberon → core 事件 | `{"event":"new_task","seq":S,"task":{…}}` |
//! | core → oberon 確認 | `{"ack":S,"ok":true\|false}` |
//!
//! 每行上限 [`MAX_LINE`]；超過、非 UTF-8 或格式錯誤即中斷連線 (fail closed)。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, RwLock, mpsc, oneshot};

use crate::checkout::{self, Env, Request as CheckoutRequest};
use crate::config::Init;
use crate::git::{self, Git};
use crate::gitlab::{DiffRefs, DraftAt, DraftGone, GitLab, Kind, LineRef, listing_complete};
use crate::host::RepoHost;
use crate::images;
use crate::mirror::Mirrors;
use crate::pipelines::{self, LogRules, RunAction};
use crate::poll::NewTask;
use crate::push::{self, SecretDigest};
use crate::redact;
use crate::{MAX_COMMENT, MAX_LINE, clean, valid_agent};

const ACK_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    /// 回覆用的 id 在 [`Link::attach`] 先取出；這裡只確保它存在且是數字
    #[serde(rename = "id")]
    _id: u64,
    op: String,
    #[serde(default)]
    args: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ack {
    ack: u64,
    ok: bool,
    /// 任務的狀態 label (省略為 `queued`)
    #[serde(default)]
    state: Option<String>,
    /// core 產生的固定通知 (例如大 MR 被略過)：回在觸發的 thread 或另發一則
    #[serde(default)]
    reply: Option<String>,
    /// 同一個觸發之前就送過 (例如 oberon 重建後重送)：不是新的任務
    #[serde(default)]
    existing: bool,
}

/// core 的確認：狀態與通知 (固定文字)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accepted {
    pub state: String,
    pub reply: Option<String>,
    pub existing: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckoutArgs {
    agent: String,
    kind: String,
    project_id: u64,
    iid: u64,
    /// MR 的 checkout：repo 的路徑 (agent 資料夾內的相對路徑)；Issue 與 fetch_discussion 不可
    #[serde(default)]
    repo: Option<String>,
    /// 觸發任務的留言
    #[serde(default)]
    note_id: Option<u64>,
    /// fetch_discussion：另寫 `CONTEXT-untrusted.md`
    #[serde(default)]
    include_untrusted: bool,
    /// MR 的 checkout：自動靜態掃描 (`gitlab.static_scan`)
    #[serde(default)]
    static_scan: bool,
    /// MR 的 checkout：取出改到的 lockfile (`sca.enabled`)
    #[serde(default)]
    lockfiles: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolveArgs {
    /// 數字 id 或 `group/project`
    project: String,
    /// `link` (link_repo：需要 allow.push)、`read_mr` (範圍外也可，需要 allow.review_mr)；省略為 clone (需要 allow.clone)
    #[serde(default)]
    purpose: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CloneArgs {
    agent: String,
    project_id: u64,
    /// agent 資料夾內的相對路徑
    repo: String,
}

/// `merge`：`sha`、`target_branch`、`squash` 為使用者核准 (或 core 剛查到) 的值
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeArgs {
    project_id: u64,
    iid: u64,
    sha: String,
    target_branch: String,
    squash: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MrInfoArgs {
    /// 數字 id 或 `group/project`
    project: String,
    iid: u64,
}

/// `pipeline_check`
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PipelineCheckArgs {
    /// 數字 id 或 `group/project`
    project: String,
    iid: u64,
    action: RunAction,
}

/// `run_pipeline`：`sha`、`pipeline` 為 `pipeline_check` 回報 (使用者看過) 的值，不同時不執行
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunPipelineArgs {
    project_id: u64,
    iid: u64,
    action: RunAction,
    sha: String,
    #[serde(default)]
    pipeline: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewNotesArgs {
    project_id: u64,
    iid: u64,
    count: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadMrArgs {
    /// 數字 id 或 `group/project`
    project: String,
    iid: u64,
    /// 範圍外的專案 (使用者已核准)：只要 bot 看得到 (仍限設定的 GitLab、扣掉排除的)
    #[serde(default)]
    out_of_scope: bool,
    #[serde(default)]
    section: MrSection,
    /// 只限 `diff`：只讀這個檔案 (`new_path` 或 `old_path`)
    #[serde(default)]
    path: Option<String>,
    /// `overview` 為檔案清單、`discussions` 為留言、`diff` 為檔案的起點 (從 0 起算)
    #[serde(default)]
    offset: usize,
    /// 只限 `diff`：第一個檔案從第幾行開始 (從 0 起算)
    #[serde(default)]
    line: usize,
}

/// `read_mr` 的區段：一次只回傳一頁 (約 [`READ_MR_PAGE`])，後面還有時回傳 `next` (下一次呼叫要帶的參數)
#[derive(Deserialize, serde::Serialize, Clone, Copy, PartialEq, Eq, Default, Debug)]
#[serde(rename_all = "lowercase")]
enum MrSection {
    /// 中繼資料、描述、留言數與檔案清單 (每個檔案的增減行數與大小)
    #[default]
    Overview,
    Discussions,
    Diff,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ThreadsArgs {
    kind: String,
    project_id: u64,
    iid: u64,
    /// 分頁的起點 (thread 的位置，從 0 起算；上一頁的 `next_offset`)
    #[serde(default)]
    offset: usize,
    /// 只讀第 `offset` 個 thread、從這則留言起 (上一頁該 thread 的 `next_note_offset`)
    #[serde(default)]
    note_offset: Option<usize>,
}

/// read_threads 的一個 thread：從第 `skip` 則留言起加到一頁 (至少一則)。放不下時 `omitted_notes` 為略過的則數、
/// `next_note_offset` 為下一次要帶的 `note_offset` (同一個 thread 的其餘留言；最新的回覆通常在最後)
fn thread_json(
    i: usize,
    d: &crate::gitlab::Discussion,
    notes: &[&crate::gitlab::Note],
    skip: usize,
    bot: &str,
) -> (Value, bool) {
    let first = notes[0];
    let resolvable = notes.iter().any(|n| n.resolvable);
    let (mut out, mut size, mut cut) = (Vec::new(), 0, false);
    for n in &notes[skip..] {
        let (v, c) = note_json(n);
        let len = v.to_string().len();
        if !out.is_empty() && size + len > READ_MR_PAGE {
            cut = true;
            break;
        }
        cut |= c;
        size += len;
        out.push(v);
    }
    let end = skip + out.len();
    let pos = first.position.as_ref();
    let v = json!({
        "index": i,
        "discussion_id": crate::gitlab::valid_discussion_id(&d.id).then(|| d.id.clone()),
        // 第一則留言是 bot 的：resolve_thread 只能處理這種
        "by_bot": first.author.username.eq_ignore_ascii_case(bot),
        "resolvable": resolvable,
        "resolved": resolvable && notes.iter().filter(|n| n.resolvable).all(|n| n.resolved),
        "file": pos.and_then(|p| p.new_path.as_deref().or(p.old_path.as_deref())).map(|f| clean(f, 1024, true)),
        "line": pos.and_then(|p| p.new_line.or(p.old_line)),
        "replies": notes.len() - 1,
        "note_offset": skip,
        "omitted_notes": notes.len() - out.len(),
        "next_note_offset": (end < notes.len()).then_some(end),
        "notes": out,
    });
    (v, cut)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolveThreadArgs {
    project_id: u64,
    iid: u64,
    discussion_id: String,
    resolved: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VersionsArgs {
    project_id: u64,
    iid: u64,
    /// 兩個版本 (`mr_versions` 列出的 id)：都有時回傳兩者 head 之間的差異
    #[serde(default)]
    from: Option<u64>,
    #[serde(default)]
    to: Option<u64>,
    /// 差異的分頁起點 (檔案，從 0 起算)
    #[serde(default)]
    offset: usize,
}

/// `read_reports`
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportsArgs {
    kind: String,
    /// `project_id` 與 `project` (數字 id 或 `group/project`) 剛好一個
    #[serde(default)]
    project_id: Option<u64>,
    #[serde(default)]
    project: Option<String>,
    iid: u64,
    /// 失敗測試 (或 `jobs` 的 job) 的分頁起點 (從 0 起算)
    #[serde(default)]
    offset: usize,
    /// 這個 MR 的哪個 pipeline；省略時為最新的
    #[serde(default)]
    pipeline: Option<u64>,
    /// 列出所有 job (含 child pipeline) 與 MR 的 pipeline，不讀報告
    #[serde(default)]
    jobs: bool,
    /// 只讀這個 job 的 log
    #[serde(default)]
    job: Option<u64>,
    /// `job` 的 log 從第幾行起；省略時為最後一段
    #[serde(default)]
    line: Option<u64>,
    /// 哪些 job 的 log 可以讀 (使用者的設定)
    logs: LogRules,
}

/// `read_issue`：留言分頁
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadIssueArgs {
    /// 數字 id 或 `group/project`
    project: String,
    iid: u64,
    /// 留言的分頁起點 (從 0 起算)
    #[serde(default)]
    offset: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    /// 數字 id 或 `group/project`
    project: String,
    query: String,
    /// 結果的分頁起點 (從 0 起算)
    #[serde(default)]
    offset: usize,
}

/// 從第 `offset` 項起，把 `f` 產生的項目加到 `budget` 位元組 (JSON 長度) 為止 (至少一項，避免停在原地)。
/// `f` 回傳 (項目, 是否有內容被截斷)；回傳 (項目, 是否截斷, 下一頁的 offset)。
/// Claude Code 的 MCP tool 結果太大時 agent 讀不到，所以讀取類的結果都以這個分頁
fn page_of<T>(
    items: &[T],
    offset: usize,
    budget: usize,
    mut f: impl FnMut(usize, &T) -> (Value, bool),
) -> (Vec<Value>, bool, Option<usize>) {
    let mut out = Vec::new();
    let mut size = 0;
    let mut truncated = false;
    for (i, x) in items.iter().enumerate().skip(offset) {
        let (v, cut) = f(i, x);
        // 整項 (含欄位名稱與 JSON 跳脫) 計入：空白的項目也佔頁面
        let n = v.to_string().len();
        if !out.is_empty() && size + n > budget {
            return (out, truncated, Some(i));
        }
        truncated |= cut;
        size += n;
        out.push(v);
    }
    (out, truncated, None)
}

/// 一個檔案的 diff：清除控制字元並遮蔽憑證 ([`redact::diff`]；行數不變)。先遮蔽才截斷或分頁，憑證不會被切開而漏掉
struct CleanDiff {
    text: String,
    marks: Vec<redact::Mark>,
    rows: Vec<Option<(u64, bool)>>,
}

impl CleanDiff {
    fn new(f: &crate::gitlab::FileDiff) -> Self {
        let all = clean(&f.diff, usize::MAX, false);
        let (text, marks) = redact::diff(&all);
        let rows = if marks.is_empty() {
            Vec::new()
        } else {
            redact::diff_rows(&all)
        };
        Self { text, marks, rows }
    }

    /// 把第 `rows` 行 (diff 的行) 之間的遮蔽加進 `report`：新版本的 `檔案:行`，刪除的行為舊版本
    fn report(&self, f: &crate::gitlab::FileDiff, rows: std::ops::Range<usize>, report: &mut redact::Report) {
        for m in self.marks.iter().filter(|m| rows.contains(&m.row)) {
            let at = match self.rows.get(m.row).copied().flatten() {
                Some((n, false)) => format!("{}:{n}", clean(&f.new_path, 1024, true)),
                Some((n, true)) => format!("{}:{n} (old version)", clean(&f.old_path, 1024, true)),
                None => clean(&f.new_path, 1024, true),
            };
            report.add(at, m.kind);
        }
    }
}

/// 檔案差異的一頁：每個檔案 [`READ_DIFF`] 位元組 (完整的差異用 `read_mr` 的 `diff`)
fn diffs_page(
    files: &[crate::gitlab::FileDiff],
    offset: usize,
    report: &mut redact::Report,
) -> (Vec<Value>, bool, Option<usize>) {
    let mut seen = Vec::new();
    let page = page_of(files, offset, READ_MR_PAGE, |i, f| {
        let d = CleanDiff::new(f);
        let (diff, cut) = clip_bytes(&d.text, READ_DIFF);
        let rows = 0..diff.split('\n').count();
        let v = json!({
            "old_path": clean(&f.old_path, 1024, true),
            "new_path": clean(&f.new_path, 1024, true),
            "new_file": f.new_file, "deleted_file": f.deleted_file, "renamed_file": f.renamed_file,
            "diff": diff,
        });
        seen.push((i, d, rows));
        (v, cut || f.too_large || f.collapsed)
    });
    // 最後一個可能放不下這一頁：只回報有回傳的
    for (i, d, rows) in seen.into_iter().take(page.0.len()) {
        d.report(&files[i], rows, report);
    }
    page
}

/// 同 [`clean`]，再截到 `max` 位元組以內 (字元邊界)；第二個值為是否截斷
fn clean_bytes(s: &str, max: usize) -> (String, bool) {
    let all = clean(s, usize::MAX, false);
    let (t, cut) = clip_bytes(&all, max);
    (t.to_string(), cut)
}

/// 同 [`clean_bytes`]，先遮蔽憑證 ([`redact::text`])：(文字, 顯示範圍內的遮蔽, 是否截斷)
fn redacted_bytes(s: &str, max: usize) -> (String, Vec<redact::Mark>, bool) {
    let (all, mut marks) = redact::text(&clean(s, usize::MAX, false));
    let (t, cut) = clip_bytes(&all, max);
    let rows = t.split('\n').count();
    marks.retain(|m| m.row < rows);
    (t.to_string(), marks, cut)
}

/// 留言與描述：先去掉標記 ([`crate::markup::compact`])，再同 [`clean_bytes`]
fn clean_text(s: &str, max: usize) -> (String, bool) {
    clean_bytes(&crate::markup::compact(s), max)
}

/// 截到 `max` 位元組以內 (字元邊界)；第二個值為是否截斷
pub(crate) fn clip_bytes(s: &str, max: usize) -> (&str, bool) {
    if s.len() <= max {
        return (s, false);
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    (&s[..end], true)
}

/// 檔案差異的共同欄位
fn diff_meta(f: &crate::gitlab::FileDiff) -> serde_json::Map<String, Value> {
    let v = json!({
        "old_path": clean(&f.old_path, 1024, true),
        "new_path": clean(&f.new_path, 1024, true),
        "new_file": f.new_file, "deleted_file": f.deleted_file, "renamed_file": f.renamed_file,
        // GitLab 沒有給完整的 diff (檔案太大或被收合)
        "incomplete": f.too_large || f.collapsed,
    });
    match v {
        Value::Object(m) => m,
        _ => unreachable!(),
    }
}

/// `read_mr` overview 的檔案清單：從 `offset` 起，每個檔案的增減行數與 diff 大小，加到 `budget` 為止。
/// 第二個值為下一頁的 offset
fn mr_file_list(files: &[crate::gitlab::FileDiff], offset: usize, budget: usize) -> (Vec<Value>, Option<usize>) {
    let (out, _, next) = page_of(files, offset, budget, |_, f| {
        let mut m = diff_meta(f);
        let (mut added, mut removed) = (0u64, 0u64);
        for l in f.diff.lines() {
            match l.as_bytes().first() {
                Some(b'+') => added += 1,
                Some(b'-') => removed += 1,
                _ => {}
            }
        }
        m.insert("added".into(), json!(added));
        m.insert("removed".into(), json!(removed));
        m.insert("lines".into(), json!(f.diff.lines().count()));
        (Value::Object(m), false)
    });
    (out, next)
}

/// `read_mr` 的留言：從第 `offset` 則起加到 [`READ_MR_PAGE`] 為止 (至少一則)，每則 [`READ_MR_NOTE`] 位元組。
/// 回傳 (留言, 是否有內容被截斷, 下一頁的 offset)
fn mr_notes_page(notes: &[(Option<String>, crate::gitlab::Note)], offset: usize) -> (Vec<Value>, bool, Option<usize>) {
    page_of(notes, offset, READ_MR_PAGE, |i, (thread, n)| {
        let (body, cut) = clean_text(&n.body, READ_MR_NOTE);
        let v = json!({
            "index": i,
            "discussion_id": thread,
            "author": clean(&n.author.username, 255, true),
            "created_at": clean(&n.created_at, 40, true),
            "file": n.position.as_ref().and_then(|p| p.new_path.as_deref().or(p.old_path.as_deref())).map(|f| clean(f, 1024, true)),
            "body": body,
        });
        (v, cut)
    })
}

/// 一則留言 (`read_threads`、`read_issue`)
fn note_json(n: &crate::gitlab::Note) -> (Value, bool) {
    let (body, cut) = clean_text(&n.body, READ_MR_NOTE);
    let v = json!({
        "author": clean(&n.author.username, 255, true),
        "created_at": clean(&n.created_at, 40, true),
        "body": body,
    });
    (v, cut)
}

/// `read_mr` 的 diff 片段除了 `diff_meta` 之外的欄位 (`lines`、`from_line`、`to_line`、`diff` 的鍵與數字) 的上限
const DIFF_FIELDS: usize = 96;

/// 字串放進 JSON 後的長度 (不含引號)
pub(crate) fn json_len(s: &str) -> usize {
    serde_json::to_string(s).map_or(s.len(), |j| j.len() - 2)
}

/// `read_mr` 的 diff：從第 `offset` 個檔案的第 `line` 行起，以行為單位加到 [`READ_MR_PAGE`] 為止 (至少一行)。
/// 每個檔案最多 [`READ_MR_DIFF_FILE`] 位元組、每行 [`READ_MR_LINE`] 位元組。
/// 回傳 (檔案片段, 是否有內容被截斷, 下一頁的 (offset, line))
fn mr_diff_page(
    files: &[crate::gitlab::FileDiff],
    offset: usize,
    mut line: usize,
    report: &mut redact::Report,
) -> (Vec<Value>, bool, Option<(usize, usize)>) {
    let mut out = Vec::new();
    let mut size = 0;
    let mut truncated = false;
    for (i, f) in files.iter().enumerate().skip(offset) {
        let clean_diff = CleanDiff::new(f);
        let (all, cut) = clip_bytes(&clean_diff.text, READ_MR_DIFF_FILE);
        truncated |= cut || f.too_large || f.collapsed;
        let lines: Vec<&str> = all.lines().collect();
        let start = line.min(lines.len());
        line = 0;
        // 檔案的其他欄位 (路徑等) 與行數欄位也計入頁面
        let meta = Value::Object(diff_meta(f)).to_string().len() + DIFF_FIELDS;
        let mut chunk = String::new();
        let mut chunk_len = 0;
        let mut end = start;
        for l in &lines[start..] {
            let (l, cut) = clip_bytes(l, READ_MR_LINE);
            // JSON 跳脫後的長度 (加上換行的 `\n`)
            let n = json_len(l) + 2;
            if (!out.is_empty() || end > start) && size + meta + chunk_len + n > READ_MR_PAGE {
                break;
            }
            truncated |= cut;
            chunk.push_str(l);
            chunk.push('\n');
            chunk_len += n;
            end += 1;
        }
        size += meta + chunk_len;
        clean_diff.report(f, start..end, report);
        let mut m = diff_meta(f);
        m.insert("lines".into(), json!(lines.len()));
        m.insert("from_line".into(), json!(start));
        m.insert("to_line".into(), json!(end));
        m.insert("diff".into(), json!(chunk));
        out.push(Value::Object(m));
        if end < lines.len() {
            return (out, truncated, Some((i, end)));
        }
        if size > READ_MR_PAGE && i + 1 < files.len() {
            return (out, truncated, Some((i + 1, 0)));
        }
    }
    (out, truncated, None)
}

/// 測試、job 等的名稱 (由 repo 決定，可能含參數化的值)：單行並遮蔽憑證，遮蔽時以 `what` 記入 `found`
fn label(s: &str, max: usize, what: &str, found: &mut redact::Report) -> String {
    let (t, marks) = redact::text(&clean(s, usize::MAX, true));
    for m in marks {
        found.add(what.to_string(), m.kind);
    }
    clean(&t, max, true)
}

fn job_json(j: &crate::gitlab::Job, found: &mut redact::Report) -> Value {
    json!({"id": j.id, "name": label(&j.name, 255, "job name", found), "stage": label(&j.stage, 255, "job stage", found),
        "reason": clean(&j.failure_reason, 64, true), "allow_failure": j.allow_failure})
}

/// `read_reports` 的 `jobs`：一個 pipeline 與它的 child pipeline 的所有 job；第一頁另有這個 MR 最近的 pipeline
async fn job_list(
    gl: &GitLab,
    project: u64,
    iid: u64,
    p: &crate::gitlab::PipelineRef,
    offset: usize,
    rules: &LogRules,
) -> Result<Value, String> {
    let mut notes = Vec::new();
    let kids = pipelines::children(gl, project, p.id, &p.sha)
        .await
        .unwrap_or_else(|e| {
            notes.push(format!("could not list the child pipelines: {e}"));
            Default::default()
        });
    let mut all = Vec::new();
    let mut truncated = kids.more;
    for id in std::iter::once(p.id).chain(kids.ids) {
        let jobs = gl.jobs(project, id).await?;
        truncated |= !listing_complete(jobs.len());
        all.extend(jobs.into_iter().map(|j| (id, j)));
    }
    if kids.others > 0 {
        notes.push(format!(
            "{} pipelines triggered in another project or commit are not listed",
            kids.others
        ));
    }
    let mut found = redact::Report::default();
    let mut out = json!({"pipeline": {"id": p.id, "status": clean(&p.status, 32, true)}, "job_count": all.len()});
    let mut budget = READ_MR_PAGE;
    if offset == 0 {
        let list = gl.mr_pipelines(project, iid).await?;
        out["pipeline_count"] = json!(list.len());
        out["pipelines"] = list
            .iter()
            .take(REPORT_PIPELINES)
            .map(|p| {
                json!({"id": p.id, "status": clean(&p.status, 32, true),
                    "sha": Some(&p.sha).filter(|s| git::valid_sha(s)),
                    "created_at": clean(&p.created_at, 40, true), "in_fork": p.elsewhere(project)})
            })
            .collect();
        budget = budget.saturating_sub(out.to_string().len());
    }
    let (rows, _, next) = page_of(&all, offset, budget, |_, (id, j)| {
        let mut v = job_json(j, &mut found);
        v["status"] = json!(clean(&j.status, 32, true));
        v["pipeline"] = json!(id);
        v["log"] = json!(rules.refuse(j).is_none());
        (v, false)
    });
    found.put(&mut out);
    out["jobs"] = json!(rows);
    out["next_offset"] = json!(next);
    out["truncated"] = json!(truncated);
    if !notes.is_empty() {
        out["jobs_note"] = json!(notes.join("; "));
    }
    Ok(out)
}

/// 一個 job 的 log 最後一段，或從第 `from` 行起的一段；遮蔽的位置為 `job <名稱> log:<行>`
async fn shown_log(
    gl: &GitLab,
    project: u64,
    j: &crate::gitlab::Job,
    from: Option<u64>,
    (lines, bytes, line): (usize, usize, usize),
    found: &mut redact::Report,
) -> Result<crate::joblog::Shown, String> {
    let log = gl.job_log(project, j.id, from).await?;
    let s = match from {
        Some(_) => log.first(lines, bytes, line),
        None => log.last(lines, bytes, line),
    };
    let name = label(&j.name, 255, "", &mut Default::default());
    for (n, kind) in &s.marks {
        found.add(format!("job {name} log:{n}"), kind);
    }
    Ok(s)
}

/// `read_reports` 第一頁：`failed_jobs` 與前 [`REPORT_LOGS`] 個 (不含允許失敗的) 的 `job_logs` (以 id 為鍵)。
/// bot 讀不到 job 或 log (權限、已刪除) 時寫在 `jobs_note`，其他報告照常回傳
async fn failed_jobs(
    gl: &GitLab,
    project: u64,
    pipeline: &crate::gitlab::PipelineRef,
    rules: &LogRules,
    out: &mut Value,
    found: &mut redact::Report,
) {
    let jobs = match gl.failed_jobs(project, pipeline.id).await {
        Ok(j) => j,
        Err(e) => {
            out["jobs_note"] = json!(format!("could not list the failed jobs: {e}"));
            return;
        }
    };
    if jobs.is_empty() {
        if pipeline.status == "failed" {
            out["jobs_note"] = json!(
                "no job of this pipeline itself failed; a child pipeline may have: list all jobs with jobs = true"
            );
        }
        return;
    }
    out["failed_job_count"] = json!(jobs.len());
    out["failed_jobs"] = jobs.iter().take(REPORT_JOBS).map(|j| job_json(j, found)).collect();
    let mut logs = serde_json::Map::new();
    let mut notes = Vec::new();
    let mut readable = Vec::new();
    for j in jobs.iter().filter(|j| !j.allow_failure) {
        match rules.refuse(j) {
            None => readable.push(j),
            Some(why) => notes.push(format!("the log of job {} is not shown: {why}", j.id)),
        }
    }
    // 原因相同的很多時只列前幾個
    notes.truncate(REPORT_LOGS);
    for j in readable.into_iter().take(REPORT_LOGS) {
        match shown_log(gl, project, j, None, LOG_BRIEF, found).await {
            Ok(log) => {
                logs.insert(j.id.to_string(), json!(log.text));
            }
            Err(e) => notes.push(format!("could not read the log of job {}: {e}", j.id)),
        }
    }
    out["job_logs"] = Value::Object(logs);
    if !notes.is_empty() {
        out["jobs_note"] = json!(notes.join("; "));
    }
}

/// `resolve_ref`：範圍內專案的分支或 tag (`<ref>[/<path>]`，見 [`crate::github::ref_query`]) 解析成 commit
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolveRefArgs {
    /// 數字 id 或 `group/project`
    project: String,
    #[serde(default)]
    rest: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RepoFilesArgs {
    /// 數字 id 或 `group/project`
    project: String,
    sha: String,
    /// repo 內的路徑 (空字串為整個 repo)
    #[serde(default)]
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RepoDataArgs {
    /// `repo_files` (`read_images`) 的結果中的 id
    id: String,
    /// 從第幾個 byte 開始 (一次最多 [`REPO_PART`])
    offset: usize,
}

/// `repo_data` 一次回傳的 bytes (hex 後加倍，仍在一行 [`MAX_LINE`] 以內)
const REPO_PART: usize = 256 * 1024;
/// 同時保留幾個取得的結果 (WebUI 與 CLI 可能同時加入)；超過時丟掉最舊的
const MAX_FETCHED: usize = 3;
/// 同時保留幾次 `read_images` 的圖片 (每次最多 [`images::MAX_CALL`])：不少於 core 同時處理的讀取
const MAX_PICTURES: usize = 8;

/// `repo_files`、`read_images` 取得、等 core 以 `repo_data`、`image_data` 分段讀完的內容 (依清單的順序接在一起)
struct FetchedFiles {
    id: String,
    project_id: u64,
    path: String,
    data: Arc<Vec<u8>>,
}

type Kept = std::collections::VecDeque<FetchedFiles>;

fn keep(kept: &mut Kept, max: usize, f: FetchedFiles) {
    while kept.len() >= max {
        kept.pop_front();
    }
    kept.push_back(f);
}

/// 從 `offset` 起的一段；讀完就清除
fn next_part(kept: &mut Kept, scope: &crate::config::Scope, a: &RepoDataArgs) -> Result<Value, String> {
    let i = kept
        .iter()
        .position(|f| f.id == a.id)
        .ok_or("the fetched files are gone (another request replaced them); try again")?;
    // 取得之後範圍可能收緊
    if !scope.contains(kept[i].project_id, &kept[i].path) {
        kept.remove(i);
        return Err("the project is not in the gitlab scope".into());
    }
    let data = kept[i].data.clone();
    if a.offset >= data.len() {
        return Err("the offset is past the end of the files".into());
    }
    let end = data.len().min(a.offset + REPO_PART);
    if end == data.len() {
        kept.remove(i);
    }
    Ok(json!({"hex": hex(&data[a.offset..end])}))
}

/// repo 內的路徑：`valid_file_path` 且沒有 `.` 段
fn valid_repo_path(p: &str) -> bool {
    valid_file_path(p) && !p.split('/').any(|s| s == ".")
}

/// bytes 轉小寫 hex (控制通道只傳 UTF-8)
fn hex(data: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(data.len() * 2);
    for b in data {
        s.push(D[(b >> 4) as usize] as char);
        s.push(D[(b & 15) as usize] as char);
    }
    s
}

/// `search_code` 的查詢字數
const SEARCH_QUERY: std::ops::RangeInclusive<usize> = 2..=200;
/// `read_reports` 每筆失敗測試的輸出與 `search_code` 每筆結果的位元組數
const REPORT_OUTPUT: usize = 2 * 1024;
/// `read_reports` 第一頁的 suite 清單上限 (位元組；其餘空間給失敗的測試)
const REPORT_SUITES: usize = 8 * 1024;
/// `read_reports` 第一頁：失敗的 job 列出幾個、前幾個附 log
const REPORT_JOBS: usize = 20;
const REPORT_LOGS: usize = 3;
/// `read_reports` 的 `jobs`：列出這個 MR 最近幾個 pipeline
const REPORT_PIPELINES: usize = 20;
/// log 的 (行數, 合計位元組, 每行位元組)：第一頁每個 job 與指定 `job` 時
const LOG_BRIEF: (usize, usize, usize) = (40, 4 * 1024, 512);
const LOG_FULL: (usize, usize, usize) = (300, 20 * 1024, READ_MR_LINE);
/// CI 設定錯誤的位元組數
const YAML_ERRORS: usize = 2 * 1024;

/// 每則留言、`mr_versions` 與一個 thread 中每個檔案差異的位元組數 (都小於一頁)
const READ_MR_NOTE: usize = 8 * 1024;
const READ_DIFF: usize = 16 * 1024;
/// 讀取類 tool (`read_mr`、`read_threads`、`read_issue`、`mr_versions`、`read_reports`、`search_code`)
/// 每次回傳的內容約略上限 (位元組)：Claude Code 的 MCP tool 結果太大時 agent 讀不到，所以分頁
const READ_MR_PAGE: usize = 24 * 1024;
/// `read_mr` overview 中描述的上限 (位元組；其餘空間給檔案清單)
const READ_MR_DESCRIPTION: usize = 12 * 1024;
// read_mr 與 read_issue 的第一頁以 `budget -= 描述長度` 計算剩餘空間
const _: () = assert!(READ_MR_DESCRIPTION < READ_MR_PAGE);
/// `read_mr` 的 diff：每個檔案與每行的上限 (位元組)
const READ_MR_DIFF_FILE: usize = 4 * 1024 * 1024;
const READ_MR_LINE: usize = 2 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommentArgs {
    kind: String,
    project_id: u64,
    iid: u64,
    body: String,
    /// 程式碼行上的留言 (只限 MR)
    #[serde(default)]
    position: Option<PositionArgs>,
    /// 回覆在這則留言所在的 thread
    #[serde(default)]
    reply_to: Option<u64>,
    /// 回覆在 agent 指定的 thread (discussion id)。會公開而設定為 internal 時拒絕，不改發新的留言
    #[serde(default)]
    discussion: Option<String>,
    /// 觸發任務的留言：新的 thread (或行上留言) 時，它所在的 thread 是 internal 就一律 internal
    #[serde(default)]
    context_note: Option<u64>,
    /// 建立 bot 的 draft note，不發出 (只限 MR；`gitlab.mr.comment_draft`)
    #[serde(default)]
    draft: bool,
    /// 一律 internal (core 在啟動後存檔改回 `comment_visibility = internal` 時帶)。只能收緊：只接受 `true`
    #[serde(default)]
    internal: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PositionArgs {
    path: String,
    line: u64,
    /// `new` (預設) 或 `old`
    side: String,
    /// agent 審查的 commit (MR 的某個版本的 HEAD)：行號依那個版本對應；MR 之後有新的 push 也不會留到別的行
    #[serde(default)]
    sha: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewArgs {
    project_id: u64,
    iid: u64,
    /// `approve`、`unapprove` 或 `reviewed`
    action: String,
    /// approve 時必須等於 MR 目前的 HEAD (使用者核准時看到的 commit)
    #[serde(default)]
    expect_sha: Option<String>,
    /// reviewed：審查完成的留言 (core 已清洗；internal 設定時為固定文字)
    #[serde(default)]
    body: Option<String>,
    /// reviewed：bot 已有的 draft note 是等使用者送出的留言 (`gitlab.mr.comment_draft`)：不刪除、有的話拒絕，
    /// 審查完成的留言只以單則 publish 送出 (不 bulk_publish：並行建立的 draft 不會一起公開)
    #[serde(default)]
    keep_drafts: bool,
}

/// WebUI：bot 在 MR 上的 draft note 的送出與刪除
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftArgs {
    project_id: u64,
    iid: u64,
    /// `draft_delete`：要刪除的 draft note
    #[serde(default)]
    draft_id: Option<u64>,
    /// `draft_publish`：使用者在 WebUI 看過、要送出的 draft note (1..=[`MAX_DRAFTS_SHOWN`] 個，不重複)
    #[serde(default)]
    draft_ids: Option<Vec<u64>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MrArgs {
    project_id: u64,
    iid: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IssueArgs {
    project_id: u64,
    iid: u64,
    add_labels: Vec<String>,
    remove_labels: Vec<String>,
    /// `close`、`reopen` 或省略
    #[serde(default)]
    state: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetLabelsArgs {
    /// `mr` 或 `issue`
    kind: String,
    project_id: u64,
    iid: u64,
    add_labels: Vec<String>,
    remove_labels: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MrUpdateArgs {
    project_id: u64,
    iid: u64,
    #[serde(default)]
    add_reviewers: Vec<String>,
    #[serde(default)]
    remove_reviewers: Vec<String>,
}

/// 一次最多增減的 reviewer 數
pub const MAX_REVIEWERS: usize = 10;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MirrorRemoveArgs {
    pub(crate) project_id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PushArgs {
    agent: String,
    project_id: u64,
    repo: String,
    branch: String,
    secret_digests: Vec<SecretDigest>,
    allow_ci: bool,
    /// 超過一般上限或空專案的第一次 push (使用者已核准)
    #[serde(default)]
    allow_large: bool,
    #[serde(default)]
    expect_head: Option<String>,
    /// 不是 fast-forward 也 push (分支仍須符合 `force_push_branches`)
    #[serde(default)]
    allow_force: bool,
    #[serde(default)]
    expect_replaces: Option<String>,
    /// 推到別人的分支 (使用者已核准或設定為允許)
    #[serde(default)]
    allow_foreign: bool,
    /// 推到公開的 repo (使用者已核准或 `github.public_repos = "allow"`)；GitLab 用不到
    #[serde(default)]
    allow_public: bool,
    /// uran 建立的分支最後一次由 uran 推上的 commit (core 的紀錄；格式不對時忽略)
    #[serde(default)]
    own_head: Option<String>,
    /// 每次 push 都要核准 (`gitlab.approval.push = "ask"`)
    #[serde(default)]
    confirm: bool,
    /// key 形狀只通知不擋下 (`gitlab.push_key_shapes = "notify"`)；已設定的秘密照樣擋下
    #[serde(default)]
    notify_shapes: bool,
    /// 內容含已設定的秘密時 (`gitlab.push_secrets`；沒有這個欄位時擋下)
    #[serde(default)]
    secrets: push::OnSecret,
    /// 使用者核准的命中清單 (`secret_id`)
    #[serde(default)]
    allow_secrets: Option<String>,
    /// 使用者核准的掃不到的 commit 清單 (`unscannable.id`)
    #[serde(default)]
    allow_unscannable: Option<String>,
    /// CI 檔以 merge base 比對 (`gitlab.push_ci_merge_base`；沒有這個欄位時與預設分支最新的 commit 比對)
    #[serde(default)]
    ci_merge_base: bool,
    /// merge 進來、已在 GitLab 上的內容不掃 (`gitlab.push_merge_own_only`；沒有這個欄位時全部掃)
    #[serde(default)]
    merge_own_only: bool,
    /// 自動靜態掃描 (`gitlab.static_scan`)
    #[serde(default)]
    static_scan: bool,
    /// 取出改到的 lockfile (`sca.enabled`)
    #[serde(default)]
    lockfiles: bool,
    /// 改到 lockfile 時先不 push (授權設為要核准)
    #[serde(default)]
    hold_lockfiles: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateMrArgs {
    project_id: u64,
    branch: String,
    #[serde(default)]
    target_branch: Option<String>,
    title: String,
    description: String,
}

/// `branch_commits`：開 MR 時省略描述，core 用這個分支的 commit 訊息組成
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BranchCommitsArgs {
    pub project_id: u64,
    pub branch: String,
    #[serde(default)]
    pub target_branch: Option<String>,
}

/// `branch_commits` 最多回傳幾個 commit、每則訊息多長 (bytes)
pub(crate) const MAX_BRANCH_COMMITS: usize = 50;
const MAX_COMMIT_MESSAGE: usize = 8 * 1024;
const MAX_COMMIT_TITLE: usize = 300;

/// `branch_commits` 的比對對象：指定的或預設分支
pub(crate) fn commit_range(a: &BranchCommitsArgs, default: Option<&str>) -> Result<String, String> {
    let target = a
        .target_branch
        .as_deref()
        .or(default)
        .ok_or("project has no default branch")?;
    if !git::valid_branch(target) || !git::valid_branch(&a.branch) {
        return Err("invalid branch".into());
    }
    Ok(target.to_string())
}

/// `branch_commits` 的回應：由舊到新，`more` 為還有沒列出的。只有一個時為整則訊息，多個時只有標題
pub(crate) fn commits_view(messages: Vec<String>, more: bool) -> Value {
    let one = messages.len() == 1;
    let messages: Vec<String> = messages
        .iter()
        .map(|m| match one {
            true => clean(m, MAX_COMMIT_MESSAGE, false),
            false => clean(m.trim().lines().next().unwrap_or(""), MAX_COMMIT_TITLE, true),
        })
        .collect();
    json!({"messages": messages, "more": more})
}

/// 一次最多加或移除的 label 數
pub const MAX_LABELS: usize = 20;
/// label 名稱的字元數上限
pub const MAX_LABEL_CHARS: usize = 255;
/// MR 會加上這個 label (專案有這個 label 時)
pub const AGENT_LABEL: &str = "uran-agent";

/// 檔案路徑 (程式碼行上的留言)：相對路徑、不含 `..`、控制字元，1..=1024 bytes。
pub fn valid_file_path(p: &str) -> bool {
    (1..=1024).contains(&p.len())
        && !p.starts_with('/')
        && !p.split('/').any(|s| s.is_empty() || s == "..")
        && !p.chars().any(|c| crate::is_unsafe(c) || c == '\n' || c == '\t')
}

/// label 名稱：1..=255 字元，不含 `,` (GitLab 以逗號分隔) 與控制字元。
pub fn valid_label(l: &str) -> bool {
    (1..=MAX_LABEL_CHARS).contains(&l.chars().count())
        && !l.contains(',')
        && !l.chars().any(|c| crate::is_unsafe(c) || c == '\n')
}

/// issue_update、set_labels 的 label：合計最多 [`MAX_LABELS`] 個。
pub fn check_labels(add: &[String], remove: &[String]) -> Result<(), String> {
    if add.len() + remove.len() > MAX_LABELS || !add.iter().chain(remove).all(|l| valid_label(l)) {
        return Err(format!("at most {MAX_LABELS} valid labels"));
    }
    Ok(())
}

/// 專案的這個 MR (回應的編號不同時視為不存在)
async fn mr_of(gl: &GitLab, project: u64, iid: u64) -> Result<crate::gitlab::MergeRequest, String> {
    if iid == 0 {
        return Err("invalid iid".into());
    }
    let mr = gl.merge_request(project, iid).await?;
    if mr.iid != iid {
        return Err("merge request was not found".into());
    }
    Ok(mr)
}

/// 要加的 label 都已在專案 (含上層群組)：GitLab 遇到不存在的會自動建立，所以先查
async fn require_labels(gl: &GitLab, project: u64, add: &[String]) -> Result<(), String> {
    for l in add {
        if !gl.label_exists(project, l).await? {
            return Err(format!("label {:?} does not exist in the project", clean(l, 255, true)));
        }
    }
    Ok(())
}

/// WebUI 列出的 draft note：最多幾則、每則最多幾個字元 (控制通道一行 1 MiB 以內)。
/// `draft_publish` 一次送出的上限也是這個數 (使用者只能送出看過的；與 `uran-web-proto` 的 `MAX_DRAFTS_SHOWN` 相同)
pub const MAX_DRAFTS_SHOWN: usize = 20;
const MAX_DRAFT_TEXT: usize = 10_000;

/// 未初始化 (core 尚未交付設定)：沒有呼叫 GitLab
pub(crate) const NOT_INITIALIZED: &str = "not initialized";

/// 寫入 GitLab 的 op：其中所有 API 呼叫共用一個總期限 [`crate::gitlab::SEND_BUDGET`] (core 以 `COMMENT_TIMEOUT` 等待，較長)
const SHARED_DEADLINE_OPS: [&str; 17] = [
    "web_update",
    "comment",
    "comment_check",
    "review",
    "resolve_thread",
    "drafts",
    "draft_publish",
    "draft_delete",
    "issue_update",
    "set_labels",
    "set_labels_check",
    "mr_update",
    "create_mr",
    "pipeline_check",
    "run_pipeline",
    "merge_check",
    "merge",
];

/// 只換狀態 label 的 `set_state` (沒有通知) 的總期限：core 只等 30 秒
const LABEL_BUDGET: Duration = Duration::from_secs(20);

/// 請求的總期限 (小於 core 的等待：core 逾時重送時，上一次已不再發出請求)；`None` 為每次呼叫各自計算
fn budget(op: &str, args: &Value) -> Option<Duration> {
    if op == "set_state" {
        let notice = args.get("reply").is_some_and(|r| !r.is_null());
        return Some(if notice {
            crate::gitlab::SEND_BUDGET
        } else {
            LABEL_BUDGET
        });
    }
    SHARED_DEADLINE_OPS.contains(&op).then_some(crate::gitlab::SEND_BUDGET)
}

/// 回覆的一行。`retry: true`：確定沒有改動 GitLab，core 可以重試 (只用於只有一次寫入、寫入在最後的 `comment`、`set_labels`、
/// `run_pipeline`、`merge`：
/// 未初始化，或 GitLab 的錯誤以 [`crate::gitlab::NOT_SENT`] 開頭)。
/// 結果超過一行的上限時改回錯誤：core 讀到太長的行會中斷整條連線，其他等待中的請求也一起失敗
fn reply_line(id: u64, op: &str, reply: Result<Value, String>) -> String {
    let line = match reply {
        Ok(result) => json!({"id": id, "ok": true, "result": result}),
        Err(e) => {
            let retry = matches!(op, "comment" | "set_labels" | "run_pipeline" | "merge")
                && (e == NOT_INITIALIZED || e.starts_with(crate::gitlab::NOT_SENT));
            let mut line = json!({"id": id, "ok": false, "error": e});
            if retry {
                line["retry"] = json!(true);
            }
            line
        }
    }
    .to_string();
    if line.len() > MAX_LINE {
        return json!({"id": id, "ok": false, "error": "the result is too large"}).to_string();
    }
    line
}

/// `draft_publish` 的 id：1..=[`MAX_DRAFTS_SHOWN`] 個正整數，不重複 (重複的視為格式錯誤，不自動去重)
pub fn check_draft_ids(ids: &[u64]) -> Result<&[u64], String> {
    let mut seen = std::collections::BTreeSet::new();
    if ids.is_empty() || ids.len() > MAX_DRAFTS_SHOWN || !ids.iter().all(|i| *i >= 1 && seen.insert(*i)) {
        return Err(format!(
            "draft_ids must be 1..={MAX_DRAFTS_SHOWN} distinct positive ids"
        ));
    }
    Ok(ids)
}

/// 留言內容 (core 清洗後)：1..=[`MAX_COMMENT`] bytes。
pub fn check_comment(body: &str) -> Result<(), String> {
    if body.is_empty() || body.len() > MAX_COMMENT {
        return Err(format!("comment must be 1..={MAX_COMMENT} bytes"));
    }
    Ok(())
}

/// 已初始化的設定與 GitLab client
/// 處理狀態 (`agent::<state>` label)
pub const STATES: [&str; 10] = [
    "queued",
    "awaiting-approval",
    "reviewing",
    "working",
    "done",
    "needs-human",
    "cancelled",
    "declined",
    "expired",
    "skipped",
];

/// 換成 `agent::<state>`：其他狀態 label 一併移除 (GitLab 免費版的 scoped label 不會自動互斥)。
pub async fn set_state(r: &Ready, kind: &str, project: u64, iid: u64, state: &str) -> Result<(), String> {
    if !r.cfg.state_labels {
        return Ok(());
    }
    let kind = Kind::parse(kind).ok_or("kind must be mr or issue")?;
    if !STATES.contains(&state) || iid == 0 {
        return Err("invalid state".into());
    }
    checkout::scoped_project(&r.gl, &r.cfg, project).await?;
    let add = vec![format!("{}{state}", crate::config::STATE_PREFIX)];
    let remove: Vec<String> = STATES
        .iter()
        .filter(|s| **s != state)
        .map(|s| format!("{}{s}", crate::config::STATE_PREFIX))
        .collect();
    r.gl.set_labels(kind, project, iid, &add, &remove).await
}

/// 留言可見度的依據：觸發任務的留言 (它的 thread 是 internal 時一律 internal) 與 core 要求的 internal
#[derive(Clone, Copy)]
struct Visibility {
    context_note: Option<u64>,
    force_internal: bool,
}

impl Visibility {
    fn context(context_note: Option<u64>) -> Self {
        Self {
            context_note,
            force_internal: false,
        }
    }
}

impl CommentArgs {
    fn visibility(&self) -> Visibility {
        Visibility {
            context_note: self.context_note,
            force_internal: self.internal == Some(true),
        }
    }
}

/// 新留言的可見度：設定為 internal，或觸發的留言所在的 thread 是 internal (內容可能來自 internal 的對話，
/// 不可因為改發新的 thread 而公開)。查不到觸發的 thread 時視為 internal (fail closed)。
async fn new_note_internal(r: &Ready, kind: Kind, project: u64, iid: u64, vis: Visibility) -> bool {
    if vis.force_internal || r.cfg.internal_notes {
        return true;
    }
    match vis.context_note {
        None => false,
        Some(note) => match checkout::discussion_of(&r.gl, kind, project, iid, note).await {
            Ok(d) => d.notes.first().is_none_or(|n| n.is_internal()),
            Err(_) => true,
        },
    }
}

/// 程式碼行上的留言位置：檢查檔案與行號，取 MR 的 diff refs (都要是合法的 SHA) 與改名、另一側的行號。
async fn line_ref(r: &Ready, project: u64, iid: u64, p: &PositionArgs) -> Result<(DiffRefs, LineRef), String> {
    if !valid_file_path(&p.path) || !(1..=10_000_000).contains(&p.line) {
        return Err("invalid file or line".into());
    }
    let old_side = match p.side.as_str() {
        "new" => false,
        "old" => true,
        _ => return Err("side must be new or old".into()),
    };
    if p.sha.as_deref().is_some_and(|s| !git::valid_sha(s)) {
        return Err("sha must be a full 40-character commit SHA".into());
    }
    let mr = r.gl.merge_request(project, iid).await?;
    let mut refs = mr.diff_refs.ok_or("merge request has no diff refs")?;
    // 審查的 commit 不是目前的 HEAD：改用那個版本的 diff refs 與差異；找不到時拒絕 (不留到新版本的別的行)
    let diffs = match p.sha.as_deref().filter(|s| *s != refs.head_sha) {
        None => None,
        Some(sha) => {
            let v = r
                .gl
                .mr_versions(project, iid)
                .await?
                .into_iter()
                .find(|v| v.head_commit_sha == sha)
                .ok_or_else(|| {
                    format!(
                        "{sha} is not a version of this merge request (it is now at {}); check the line against the new version and pass its sha",
                        clean(&refs.head_sha, 40, true)
                    )
                })?;
            let d = r.gl.mr_version(project, iid, v.id).await?;
            if d.head_commit_sha != sha {
                return Err("the merge request version does not match the sha".into());
            }
            refs = DiffRefs {
                base_sha: d.base_commit_sha,
                head_sha: d.head_commit_sha,
                start_sha: d.start_commit_sha,
            };
            Some(d.diffs)
        }
    };
    if ![&refs.base_sha, &refs.head_sha, &refs.start_sha]
        .iter()
        .all(|s| git::valid_sha(s))
    {
        if refs.base_sha.is_empty() {
            return Err(
                "the merge request has no common ancestor with its target branch, so GitLab cannot place a comment on a line; comment without file and line"
                    .into(),
            );
        }
        return Err("merge request has invalid diff refs".into());
    }
    // 改名的檔案的舊路徑、未變更的行的另一側行號 (查不到 diff 時只給指定的一側)
    let diffs = match diffs {
        Some(d) => d,
        None => r.gl.mr_diffs(project, iid).await.unwrap_or_default(),
    };
    let at = LineRef::resolve(&diffs, &p.path, p.line, old_side);
    Ok((refs, at))
}

/// 留言：`reply_to` 時回在那則留言的 thread。設定為 internal 但 thread 是公開的：GitLab 的回覆沿用 thread 的
/// 可見度，改發一則新的 internal note (不讓設定的可見度被繞過)。新的 thread 見 [`new_note_internal`]。
async fn post(
    r: &Ready,
    kind: Kind,
    project: u64,
    iid: u64,
    body: &str,
    reply_to: Option<u64>,
    vis: Visibility,
) -> Result<u64, String> {
    match reply_to {
        Some(note) => {
            let d = checkout::discussion_of(&r.gl, kind, project, iid, note).await?;
            let public_thread = d.notes.first().is_some_and(|n| !n.is_internal());
            if (vis.force_internal || r.cfg.internal_notes) && public_thread {
                r.gl.post_note(kind, project, iid, body, true).await
            } else {
                r.gl.reply_note(kind, project, iid, &d.id, body).await
            }
        }
        None => {
            let internal = new_note_internal(r, kind, project, iid, vis).await;
            r.gl.post_note(kind, project, iid, body, internal).await
        }
    }
}

/// agent 指定的 thread：要在這個 MR、Issue 中，且有人寫的留言 (不只系統留言)。GitLab 的回覆沿用 thread 的可見度：
/// thread 是公開的而這則留言要 internal (設定，或觸發的留言在 internal 的 thread) 時拒絕。
/// draft 由使用者送出，本來就會公開，不在這裡擋
async fn named_thread(r: &Ready, kind: Kind, a: &CommentArgs, id: &str) -> Result<String, String> {
    if !crate::gitlab::valid_discussion_id(id) {
        return Err("invalid discussion id".into());
    }
    let d =
        r.gl.find_discussion(kind, a.project_id, a.iid, |d| {
            d.id.eq_ignore_ascii_case(id) && d.notes.iter().any(|n| !n.system)
        })
        .await?
        .ok_or_else(|| format!("thread {id} was not found"))?;
    let public = d.notes.first().is_none_or(|n| !n.is_internal());
    if !a.draft && public && new_note_internal(r, kind, a.project_id, a.iid, a.visibility()).await {
        return Err(
            "the thread is public but this comment must be internal (gitlab.comment_visibility, or the task was \
             triggered in an internal thread), and a reply is as visible as its thread: nothing was posted. Comment \
             without discussion_id for a separate internal note, or tell the user"
                .into(),
        );
    }
    Ok(d.id)
}

/// push 要比對的秘密指紋：每個秘密整串的 5 筆，加上 token 的片段 (core 只在還有空間時加)。仍在一行以內
pub const MAX_DIGESTS: usize = 6000;
/// 重送的判斷範圍：最新的留言是 bot 在這段時間內發出的同樣內容
pub const RESEND_WINDOW_MS: i64 = 10 * 60 * 1000;

/// 這則通知是不是重送 (上次其實已發出)：最新的留言 (含系統留言) 就是 bot 在 [`RESEND_WINDOW_MS`] 內發的同樣內容。
/// 之後有任何新的留言或事件 (例如再次觸發、被拒絕後重新指定)，或已超過時間，同樣的內容也要再發
pub fn resent(notes: &[crate::gitlab::Note], bot: &str, body: &str, now_ms: i64) -> bool {
    notes.last().is_some_and(|n| {
        n.author.username.eq_ignore_ascii_case(bot)
            && n.body.trim() == body.trim()
            && crate::time::parse_rfc3339(&n.created_at).is_some_and(|t| (now_ms - t).abs() <= RESEND_WINDOW_MS)
    })
}

/// 狀態 label 與 core 的固定通知 (通知需要 `allow.comment`；回在觸發的 thread，確定沒有送出時另發一則)。
pub async fn notify(
    r: &Ready,
    kind: &str,
    project: u64,
    iid: u64,
    state: &str,
    reply: Option<&str>,
    reply_to: Option<u64>,
) -> Result<(), String> {
    let label = set_state(r, kind, project, iid, state).await;
    if let Some(body) = reply.filter(|_| r.cfg.allow.comment) {
        let k = Kind::parse(kind).ok_or("kind must be mr or issue")?;
        check_comment(body)?;
        checkout::scoped_project(&r.gl, &r.cfg, project).await?;
        // 重送 (core 沒收到上次的回覆時) 不重複留言：見 [`resent`]
        let already =
            r.gl.notes(k, project, iid)
                .await
                .is_ok_and(|ns| resent(&ns, &r.cfg.bot_username, body, crate::time::now_ms()));
        if already {
            return label;
        }
        if let Err(e) = post(r, k, project, iid, body, reply_to, Visibility::context(reply_to)).await {
            // 可能已送出 (5xx、逾時)：不另發一則，core 重送時由 [`resent`] 判斷
            if reply_to.is_none() || crate::gitlab::maybe_applied(&e) {
                return Err(e);
            }
            post(r, k, project, iid, body, None, Visibility::context(reply_to)).await?;
        }
    }
    label
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StateArgs {
    kind: String,
    project_id: u64,
    iid: u64,
    state: String,
    /// core 產生的固定通知
    #[serde(default)]
    reply: Option<String>,
    /// 回在這則留言的 thread
    #[serde(default)]
    reply_to: Option<u64>,
}

pub struct Ready {
    pub cfg: Init,
    pub gl: GitLab,
}

#[derive(Default)]
struct Conn {
    tx: Option<(u64, mpsc::Sender<String>)>,
    acks: HashMap<u64, oneshot::Sender<Option<Accepted>>>,
    generation: u64,
}

pub struct Link {
    conn: Mutex<Conn>,
    seq: AtomicU64,
    /// core 交付的設定；連線中斷時清除 (重新連線後 core 會再 init)
    pub ready: RwLock<Option<Arc<Ready>>>,
    /// GitHub 的 connector (`oberon serve-github`)：只處理 [`crate::github_control`] 的 op
    github: bool,
    pub(crate) github_ready: RwLock<Option<Arc<crate::github_control::Ready>>>,
    pub workspace: PathBuf,
    /// oberon 私有的暫存目錄 (git 在這裡執行；agent 碰不到)
    pub stage: PathBuf,
    /// 唯讀 mirror (`/mirrors`：oberon 可寫、agent 唯讀)
    pub mirrors: Mirrors,
    tools: crate::sinks::Tools,
    pub git: Git,
    /// 進行中的 checkout、clone、push (同一目的地同時只有一個)
    inflight: Mutex<std::collections::HashSet<String>>,
    /// 等 core 讀完的檔案內容 (最多 [`MAX_FETCHED`] 份)；讀完或斷線即清除
    fetched: Mutex<Kept>,
    /// 同上，`read_images` 的圖片 (最多 [`MAX_PICTURES`] 份)
    pictures: Mutex<Kept>,
    /// 測試以 http 的假 GitLab 執行
    pub insecure_for_tests: bool,
    /// 輪詢 To-Do 與觸發 label (`init` 的 `poll`、`set_poll`)；預設與連線中斷時為否
    polling: std::sync::atomic::AtomicBool,
}

/// 進行中的工作中 repo 的 key：路徑以小寫正規化 (workspace 可能在不分大小寫的 APFS 上，`App` 與 `app` 是同一個
/// 資料夾；core 的登記也不分大小寫)。
fn repo_key(agent: &str, rel: &str) -> String {
    format!("repo/{agent}/{}", rel.to_ascii_lowercase())
}

/// 讀一行 (不含換行)；EOF 為 `None`；超過 `limit` 或非 UTF-8 為錯誤。
pub async fn read_line<R: AsyncBufRead + Unpin>(reader: &mut R, limit: usize) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    let n = (&mut *reader)
        .take(limit as u64 + 1)
        .read_until(b'\n', &mut buf)
        .await?;
    if n == 0 {
        return Ok(None);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
    } else if buf.len() > limit {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "line too long"));
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid UTF-8"))
}

impl Link {
    pub fn new(workspace: PathBuf, stage: PathBuf, mirrors: PathBuf, git: Git, insecure_for_tests: bool) -> Arc<Self> {
        Arc::new(Self::build(workspace, stage, mirrors, git, insecure_for_tests, false))
    }

    /// 同 [`Link::new`]，但連 GitHub
    pub fn new_github(
        workspace: PathBuf,
        stage: PathBuf,
        mirrors: PathBuf,
        git: Git,
        insecure_for_tests: bool,
    ) -> Arc<Self> {
        Arc::new(Self::build(workspace, stage, mirrors, git, insecure_for_tests, true))
    }

    fn build(
        workspace: PathBuf,
        stage: PathBuf,
        mirrors: PathBuf,
        git: Git,
        insecure_for_tests: bool,
        github: bool,
    ) -> Self {
        Self {
            conn: Mutex::new(Conn::default()),
            seq: AtomicU64::new(1),
            ready: RwLock::new(None),
            github,
            github_ready: RwLock::new(None),
            workspace,
            stage,
            mirrors: Mirrors::new(mirrors),
            tools: Default::default(),
            git,
            inflight: Mutex::new(Default::default()),
            fetched: Mutex::new(Default::default()),
            pictures: Mutex::new(Default::default()),
            insecure_for_tests,
            polling: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// 啟動時清掉刪除到一半的 mirror ([`Mirrors::sweep`])
    pub async fn sweep_mirrors(&self) {
        self.mirrors.sweep().await;
    }

    fn env(&self) -> Env<'_> {
        Env {
            git: &self.git,
            root: &self.workspace,
            stage: &self.stage,
            mirrors: &self.mirrors,
            tools: &self.tools,
        }
    }

    /// 進行中的工作：`keys` 都沒有在進行中才登記 (一次登記全部)。repo 的 key 見 [`repo_key`]。
    async fn claim(&self, keys: &[String]) -> bool {
        let mut set = self.inflight.lock().await;
        if keys.iter().any(|k| set.contains(k)) {
            return false;
        }
        set.extend(keys.iter().cloned());
        true
    }

    async fn release(&self, keys: &[String]) {
        let mut set = self.inflight.lock().await;
        for k in keys {
            set.remove(k);
        }
    }

    pub async fn connected(&self) -> bool {
        self.conn.lock().await.tx.is_some()
    }

    pub async fn ready(&self) -> Option<Arc<Ready>> {
        self.ready.read().await.clone()
    }

    /// core 要求輪詢 To-Do 與觸發 label (有 Agent 開了任務佇列)
    pub fn polling(&self) -> bool {
        self.polling.load(Ordering::SeqCst)
    }

    /// 一次輪詢的結果交給 core (`uran status`、daemon.log)；不需確認，連線中斷時丟棄。
    pub async fn send_poll_report(&self, report: &Value) {
        let tx = self.conn.lock().await.tx.as_ref().map(|(_, tx)| tx.clone());
        if let Some(tx) = tx {
            let _ = tx.send(json!({"event": "poll", "report": report}).to_string()).await;
        }
    }

    /// GitLab API 呼叫的紀錄交給 core (稽核)；沒有連線時留著下次再送
    pub async fn send_api_calls(&self) {
        let (calls, dropped) = crate::gitlab::take_calls();
        if calls.is_empty() && dropped == 0 {
            return;
        }
        let Some(tx) = self.conn.lock().await.tx.as_ref().map(|(_, tx)| tx.clone()) else {
            crate::gitlab::restore_calls(calls, dropped);
            return;
        };
        // 一行不超過 MAX_LINE：每筆最多約 600 bytes (路徑 512 字元)，每次 500 筆
        let mut rest = calls;
        let mut dropped = dropped;
        while !rest.is_empty() || dropped > 0 {
            let tail = rest.split_off(rest.len().min(500));
            let line = json!({"event": "api", "calls": rest, "dropped": dropped}).to_string();
            if tx.send(line).await.is_err() {
                rest.extend(tail);
                crate::gitlab::restore_calls(rest, dropped);
                return;
            }
            rest = tail;
            dropped = 0;
        }
    }

    /// 新任務交給 core；core 確認 (寫入、已存在或依設定略過) 才回傳 `Some`。
    pub async fn send_task(&self, task: &NewTask) -> Option<Accepted> {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let line = json!({"event": "new_task", "seq": seq, "task": task}).to_string();
        let (otx, orx) = oneshot::channel();
        let tx = {
            let mut c = self.conn.lock().await;
            let (_, tx) = c.tx.as_ref()?;
            let tx = tx.clone();
            c.acks.insert(seq, otx);
            tx
        };
        if tx.send(line).await.is_err() {
            self.conn.lock().await.acks.remove(&seq);
            return None;
        }
        match tokio::time::timeout(ACK_TIMEOUT, orx).await {
            Ok(Ok(a)) => a,
            _ => {
                self.conn.lock().await.acks.remove(&seq);
                None
            }
        }
    }

    /// 交出任務後：狀態 label 與 core 的通知。失敗只記 log。
    pub async fn after_delivery(&self, r: &Ready, t: &NewTask, a: &Accepted) {
        if let Err(e) = notify(r, t.kind, t.project_id, t.iid, &a.state, a.reply.as_deref(), t.note_id).await {
            eprintln!("oberon: notice: {e}");
        }
    }

    /// `clone` (GitLab 與 GitHub 共用)
    pub(crate) async fn clone_repo<H: RepoHost>(&self, gl: &H, cfg: &Init, a: CloneArgs) -> Result<Value, String> {
        if !valid_agent(&a.agent) || !push::valid_rel(&a.repo) {
            return Err("invalid agent or repo path".into());
        }
        cfg.require(cfg.allow.clone, "clone")?;
        let keys = vec![repo_key(&a.agent, &a.repo)];
        if !self.claim(&keys).await {
            return Err("this clone is already running".into());
        }
        let out = checkout::clone_project(
            gl,
            cfg,
            &self.env(),
            &checkout::CloneRequest {
                agent: &a.agent,
                project: a.project_id,
                repo: &a.repo,
            },
        )
        .await
        .map(|c| json!(c));
        self.release(&keys).await;
        out
    }

    /// `push` (GitLab 與 GitHub 共用)
    pub(crate) async fn push_branch<H: RepoHost>(&self, gl: &H, cfg: &Init, a: PushArgs) -> Result<Value, String> {
        if !valid_agent(&a.agent) {
            return Err("invalid arguments".into());
        }
        if a.secret_digests.len() > MAX_DIGESTS {
            return Err(
                "too many secrets to scan the push for; remove unused ones, then run `uran down` and `uran start`"
                    .into(),
            );
        }
        if a.expect_head.as_deref().is_some_and(|h| !git::valid_sha(h)) {
            return Err("invalid expect_head".into());
        }
        if a.expect_replaces.as_deref().is_some_and(|h| !git::valid_sha(h)) {
            return Err("invalid expect_replaces".into());
        }
        cfg.require(cfg.allow.push, "push")?;
        // 同一個分支、同一個 repo (與 checkout、clone 共用) 同時只有一個
        let keys = vec![
            format!("push/{}/{}/{}", a.agent, a.project_id, a.branch),
            repo_key(&a.agent, &a.repo),
        ];
        if !self.claim(&keys).await {
            return Err("a push of this branch is already running".into());
        }
        let out = push::run(
            gl,
            cfg,
            &self.env(),
            &push::Request {
                agent: &a.agent,
                project: a.project_id,
                repo: &a.repo,
                branch: &a.branch,
                digests: &a.secret_digests,
                allow_ci: a.allow_ci,
                allow_large: a.allow_large,
                expect_head: a.expect_head.as_deref(),
                allow_force: a.allow_force,
                expect_replaces: a.expect_replaces.as_deref(),
                allow_foreign: a.allow_foreign,
                allow_public: a.allow_public,
                own_head: a.own_head.as_deref().filter(|h| crate::git::valid_sha(h)),
                confirm: a.confirm,
                notify_shapes: a.notify_shapes,
                secrets: a.secrets,
                allow_secrets: a.allow_secrets.as_deref(),
                allow_unscannable: a.allow_unscannable.as_deref(),
                ci_merge_base: a.ci_merge_base,
                merge_own_only: a.merge_own_only,
                static_scan: a.static_scan,
                lockfiles: a.lockfiles,
                hold_lockfiles: a.hold_lockfiles,
            },
        )
        .await;
        self.release(&keys).await;
        out
    }

    async fn handle(self: &Arc<Self>, req: Request) -> Result<Value, String> {
        if self.github {
            return self.handle_github(&req.op, req.args).await;
        }
        match req.op.as_str() {
            "init" => {
                let cfg: Init = serde_json::from_value(req.args).map_err(|_| "invalid init arguments".to_string())?;
                cfg.validate_with(self.insecure_for_tests)?;
                let gl = if self.insecure_for_tests {
                    GitLab::new_insecure_for_tests(&cfg.url, &cfg.token)?
                } else {
                    GitLab::new(&cfg.url, &cfg.token)?
                };
                // To-Do 屬於 token 的擁有者：與 bot_username 不同時，@bot 的 To-Do 讀不到，bot 自己的動作也認不出來
                let owner = gl.current_user().await?.username;
                if !owner.eq_ignore_ascii_case(&cfg.bot_username) {
                    return Err(format!(
                        "the token belongs to {:?}, but gitlab.bot_username is {:?}; use a token of the bot account (mentions and reviewer requests must target that account)",
                        clean(&owner, 64, true),
                        cfg.bot_username
                    ));
                }
                self.polling.store(cfg.poll, Ordering::SeqCst);
                *self.ready.write().await = Some(Arc::new(Ready { cfg, gl }));
                Ok(json!({}))
            }
            // 有沒有 Agent 開任務佇列 (core 在設定改變時送)：關閉時不輪詢 To-Do 與觸發 label
            "set_poll" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct SetPoll {
                    enabled: bool,
                }
                // object 以外 (serde 也接受的 `[false]` 等) 拒絕
                let a: SetPoll = Some(req.args)
                    .filter(Value::is_object)
                    .and_then(|v| serde_json::from_value(v).ok())
                    .ok_or_else(|| "invalid set_poll arguments".to_string())?;
                self.polling.store(a.enabled, Ordering::SeqCst);
                Ok(json!({"enabled": a.enabled}))
            }
            "checkout" | "fetch_discussion" => {
                let a: CheckoutArgs =
                    serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let kind = Kind::parse(&a.kind).ok_or("kind must be mr or issue")?;
                if !valid_agent(&a.agent) {
                    return Err("invalid agent".into());
                }
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(
                    r.cfg.handles(kind),
                    if kind == Kind::Mr { "review_mr" } else { "process_issue" },
                )?;
                if let Some(rel) = &a.repo {
                    if req.op != "checkout" || kind != Kind::Mr {
                        return Err("repo is only for a merge request checkout".into());
                    }
                    if !push::valid_rel(rel) {
                        return Err("invalid repo path".into());
                    }
                }
                let mut keys = vec![format!("ctx/{}/{}/{}-{}", a.agent, a.project_id, a.kind, a.iid)];
                if let Some(rel) = &a.repo {
                    keys.push(repo_key(&a.agent, rel));
                }
                if !self.claim(&keys).await {
                    return Err("a checkout of this task is already running".into());
                }
                let creq = CheckoutRequest {
                    agent: &a.agent,
                    kind,
                    project: a.project_id,
                    iid: a.iid,
                    repo: a.repo.as_deref(),
                    note: a.note_id,
                    static_scan: a.static_scan,
                    lockfiles: a.lockfiles,
                };
                let out = if req.op == "checkout" {
                    checkout::run(&r.gl, &r.cfg, &self.env(), &creq).await.map(|c| json!(c))
                } else {
                    checkout::fetch_discussion(&r.gl, &r.cfg, &self.workspace, &creq, a.include_untrusted).await
                };
                self.release(&keys).await;
                out
            }
            "mirror_remove" => {
                let a: MirrorRemoveArgs =
                    serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let removed = self.mirrors.remove(a.project_id, std::time::SystemTime::now()).await?;
                Ok(json!({"removed": removed}))
            }
            "resolve_project" => {
                let a: ResolveArgs = serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                let p = match a.purpose.as_deref() {
                    None => {
                        r.cfg.require(r.cfg.allow.clone, "clone")?;
                        checkout::resolve_project(&r.gl, &r.cfg, &a.project).await?
                    }
                    Some("link") => {
                        r.cfg.require(r.cfg.allow.push, "push")?;
                        checkout::resolve_project(&r.gl, &r.cfg, &a.project).await?
                    }
                    // read_mr 的範圍外核准：只查 bot 看得到的專案的 id 與路徑 (同 read_mr 的 out_of_scope；不讀 MR)，
                    // core 以 id 綁定核准 (同一個專案用 id 或路徑都是同一個核准)
                    Some("read_mr") => {
                        r.cfg.require(r.cfg.allow.review_mr, "review_mr")?;
                        checkout::visible_project(&r.gl, &r.cfg, &a.project).await?
                    }
                    Some(_) => return Err("invalid purpose".into()),
                };
                Ok(json!({"project_id": p.id, "path": clean(&p.path_with_namespace, 255, true)}))
            }
            "clone" => {
                let a = serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                self.clone_repo(&r.gl, &r.cfg, a).await
            }
            // WebUI 的 GitLab 頁 (使用者本人的操作；不檢查 gitlab.allow.*)
            "web_list" | "web_item" | "web_milestones" | "web_mine" | "web_watch" | "web_update" => {
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                crate::web::dispatch(&r.gl, &r.cfg, &req.op, req.args).await
            }
            "mr_info" => {
                let a: MrInfoArgs = serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(r.cfg.allow.review_mr, "review_mr")?;
                if a.iid == 0 {
                    return Err("invalid iid".into());
                }
                let p = checkout::resolve_project(&r.gl, &r.cfg, &a.project).await?;
                let mr = r.gl.merge_request(p.id, a.iid).await?;
                if mr.iid != a.iid {
                    return Err("merge request was not found".into());
                }
                let author = Some(mr.author.username.as_str()).filter(|u| crate::config::valid_username(u));
                Ok(json!({
                    "project_id": p.id,
                    "path": clean(&p.path_with_namespace, 255, true),
                    "iid": mr.iid,
                    "state": clean(&mr.state, 32, true),
                    "author": author.unwrap_or_default(),
                    "title": clean(&mr.title, 150, true),
                    "web_url": crate::poll::safe_url(&mr.web_url, &r.cfg),
                    "sha": mr.sha.filter(|s| git::valid_sha(s)),
                    // 變更的檔案數 (與輪詢事件的 `changes` 相同)；core 依 gitlab.mr.max_changed_files、large_mr 判斷
                    "changes": mr.changes_count.map(|c| clean(&c, 16, true)),
                }))
            }
            // 盯 MR (core 的輪詢)：留言數增加時，問其中幾則不是 bot 寫的。只回數量，不回內容
            "mr_new_notes" => {
                let a: NewNotesArgs =
                    serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(r.cfg.allow.review_mr, "review_mr")?;
                if a.iid == 0 || a.count == 0 {
                    return Err("invalid iid or count".into());
                }
                checkout::scoped_project(&r.gl, &r.cfg, a.project_id).await?;
                let n =
                    r.gl.new_notes_by_others(a.project_id, a.iid, a.count, &r.cfg.bot_username)
                        .await?;
                Ok(json!({"others": n}))
            }
            "read_mr" => {
                let a: ReadMrArgs = serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(r.cfg.allow.review_mr, "review_mr")?;
                if a.iid == 0 {
                    return Err("invalid iid".into());
                }
                let p = if a.out_of_scope {
                    checkout::visible_project(&r.gl, &r.cfg, &a.project).await?
                } else {
                    checkout::resolve_project(&r.gl, &r.cfg, &a.project).await?
                };
                let in_scope = r.cfg.scope.contains(p.id, &p.path_with_namespace);
                if a.section != MrSection::Diff && (a.path.is_some() || a.line != 0) {
                    return Err("path and line are only for section diff".into());
                }
                let mr = r.gl.merge_request(p.id, a.iid).await?;
                if mr.iid != a.iid {
                    return Err("merge request was not found".into());
                }
                let mut out = json!({
                    "project_id": p.id,
                    "path": clean(&p.path_with_namespace, 255, true),
                    "in_scope": in_scope,
                    "iid": mr.iid,
                    "sha": mr.sha.as_deref().filter(|s| git::valid_sha(s)),
                    "section": a.section,
                });
                let next = |section: &str, offset: usize, line: Option<usize>, path: Option<&str>| {
                    let mut n = json!({"project": a.project, "iid": a.iid, "section": section, "offset": offset});
                    if let Some(l) = line {
                        n["line"] = json!(l);
                    }
                    if let Some(p) = path {
                        n["path"] = json!(p);
                    }
                    n
                };
                // 任何內容因上限截斷或 GitLab 沒有給完整時為 true；分頁 (`next`) 不算截斷
                let truncated = match a.section {
                    MrSection::Overview => {
                        let notes = r.gl.discussions(Kind::Mr, p.id, a.iid).await?;
                        let mut t = !notes.complete;
                        let note_count = notes.items.iter().flat_map(|d| &d.notes).filter(|n| !n.system).count();
                        let files = r.gl.mr_diffs(p.id, a.iid).await?;
                        t |= !listing_complete(files.len());
                        let mut budget = READ_MR_PAGE;
                        if a.offset == 0 {
                            let author = Some(mr.author.username.as_str()).filter(|u| crate::config::valid_username(u));
                            let d = clean(
                                &crate::markup::compact(mr.description.as_deref().unwrap_or_default()),
                                usize::MAX,
                                false,
                            );
                            let (d, cut) = clip_bytes(&d, READ_MR_DESCRIPTION);
                            t |= cut;
                            budget -= d.len();
                            out["state"] = json!(clean(&mr.state, 32, true));
                            out["author"] = json!(author.unwrap_or_default());
                            out["title"] = json!(clean(&mr.title, 255, true));
                            out["description"] = json!(d);
                            out["source_branch"] = json!(clean(&mr.source_branch, 255, true));
                            out["target_branch"] = json!(clean(&mr.target_branch, 255, true));
                            out["web_url"] = json!(crate::poll::safe_url(&mr.web_url, &r.cfg));
                        }
                        let (list, more) = mr_file_list(&files, a.offset, budget);
                        out["discussion_notes"] = json!(note_count);
                        out["file_count"] = json!(files.len());
                        out["files_offset"] = json!(a.offset);
                        out["files"] = json!(list);
                        out["next"] = more.map_or(Value::Null, |o| next("overview", o, None, None));
                        t
                    }
                    MrSection::Discussions => {
                        let d = r.gl.discussions(Kind::Mr, p.id, a.iid).await?;
                        let complete = d.complete;
                        let notes: Vec<_> = d
                            .items
                            .into_iter()
                            .flat_map(|d| {
                                let id = crate::gitlab::valid_discussion_id(&d.id).then_some(d.id);
                                d.notes.into_iter().map(move |n| (id.clone(), n))
                            })
                            .filter(|(_, n)| !n.system)
                            .collect();
                        let (page, cut, more) = mr_notes_page(&notes, a.offset);
                        out["total"] = json!(notes.len());
                        out["discussions"] = json!(page);
                        out["next"] = more.map_or(Value::Null, |o| next("discussions", o, None, None));
                        cut || !complete
                    }
                    MrSection::Diff => {
                        let files = r.gl.mr_diffs(p.id, a.iid).await?;
                        let complete = listing_complete(files.len());
                        let files: Vec<_> = match &a.path {
                            Some(want) => {
                                let f: Vec<_> = files
                                    .into_iter()
                                    .filter(|f| &f.new_path == want || &f.old_path == want)
                                    .collect();
                                if f.is_empty() {
                                    return Err(
                                        "no such file in this merge request (see files in section overview)".into()
                                    );
                                }
                                f
                            }
                            None => files,
                        };
                        let mut found = redact::Report::default();
                        let (page, cut, more) = mr_diff_page(&files, a.offset, a.line, &mut found);
                        found.put(&mut out);
                        out["file_count"] = json!(files.len());
                        out["diffs"] = json!(page);
                        out["next"] = more.map_or(Value::Null, |(o, l)| next("diff", o, Some(l), a.path.as_deref()));
                        cut || !complete
                    }
                };
                out["truncated"] = json!(truncated);
                Ok(out)
            }
            "read_threads" => {
                let a: ThreadsArgs = serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let kind = Kind::parse(&a.kind).ok_or("kind must be mr or issue")?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(
                    if kind == Kind::Mr {
                        r.cfg.allow.review_mr
                    } else {
                        r.cfg.allow.process_issue
                    },
                    if kind == Kind::Mr { "review_mr" } else { "process_issue" },
                )?;
                if a.iid == 0 {
                    return Err("invalid iid".into());
                }
                checkout::scoped_project(&r.gl, &r.cfg, a.project_id).await?;
                // 同 read_issue：機密 Issue 與 internal note 不交給 agent (留言會公開)；任務建立後才改成機密的也一樣
                if kind == Kind::Issue && r.gl.issue(a.project_id, a.iid).await?.confidential {
                    return Err("confidential issues cannot be read".into());
                }
                let crate::gitlab::Discussions { items, complete } =
                    r.gl.discussions(kind, a.project_id, a.iid).await?;
                let shown = |n: &&crate::gitlab::Note| !n.system && !(kind == Kind::Issue && n.is_internal());
                let threads: Vec<(&crate::gitlab::Discussion, Vec<&crate::gitlab::Note>)> = items
                    .iter()
                    .map(|d| (d, d.notes.iter().filter(shown).collect::<Vec<_>>()))
                    .filter(|(_, notes)| !notes.is_empty())
                    .collect();
                let bot = r.cfg.bot_username.as_str();
                // 一個 thread 的其餘留言：offset 是 thread 的位置、note_offset 是留言的位置
                if let Some(skip) = a.note_offset {
                    let (d, notes) = threads.get(a.offset).ok_or("no such thread (offset)")?;
                    if skip >= notes.len() {
                        return Err(format!("note_offset must be below {}", notes.len()));
                    }
                    let (v, cut) = thread_json(a.offset, d, notes, skip, bot);
                    let more = a.offset + 1 < threads.len();
                    return Ok(json!({"total": threads.len(), "threads": [v],
                        "next_offset": more.then_some(a.offset + 1), "truncated": cut || !complete}));
                }
                let (page, cut, next) = page_of(&threads, a.offset, READ_MR_PAGE, |i, (d, notes)| {
                    thread_json(i, d, notes, 0, bot)
                });
                Ok(json!({"total": threads.len(), "threads": page, "next_offset": next, "truncated": cut || !complete}))
            }
            "resolve_thread" => {
                let a: ResolveThreadArgs =
                    serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(r.cfg.allow.comment, "comment")?;
                if a.iid == 0 || !crate::gitlab::valid_discussion_id(&a.discussion_id) {
                    return Err("invalid iid or discussion id".into());
                }
                checkout::scoped_project(&r.gl, &r.cfg, a.project_id).await?;
                let d =
                    r.gl.find_discussion(Kind::Mr, a.project_id, a.iid, |d| {
                        d.id.eq_ignore_ascii_case(&a.discussion_id)
                    })
                    .await?
                    .ok_or("no such thread on this merge request")?;
                let first = d
                    .notes
                    .iter()
                    .find(|n| !n.system)
                    .ok_or("no such thread on this merge request")?;
                // 只能處理 bot 自己開的 thread (別人的 thread 由開的人決定)
                if !first.author.username.eq_ignore_ascii_case(&r.cfg.bot_username) {
                    return Err("only threads started by the bot can be resolved".into());
                }
                if !d.notes.iter().any(|n| n.resolvable) {
                    return Err("this thread cannot be resolved".into());
                }
                r.gl.resolve_discussion(a.project_id, a.iid, &d.id, a.resolved).await?;
                Ok(json!({"discussion_id": d.id, "resolved": a.resolved}))
            }
            "mr_versions" => {
                let a: VersionsArgs =
                    serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(r.cfg.allow.review_mr, "review_mr")?;
                if a.iid == 0 || a.from.is_some() != a.to.is_some() {
                    return Err("invalid iid, or give both from and to".into());
                }
                checkout::scoped_project(&r.gl, &r.cfg, a.project_id).await?;
                let versions = r.gl.mr_versions(a.project_id, a.iid).await?;
                let list: Vec<Value> = versions
                    .iter()
                    .filter(|v| git::valid_sha(&v.head_commit_sha))
                    .map(|v| {
                        json!({
                            "id": v.id,
                            "head_sha": v.head_commit_sha,
                            "base_sha": Some(&v.base_commit_sha).filter(|s| git::valid_sha(s)),
                            "created_at": clean(&v.created_at, 40, true),
                        })
                    })
                    .collect();
                let (Some(from), Some(to)) = (a.from, a.to) else {
                    return Ok(json!({"versions": list, "truncated": !listing_complete(versions.len())}));
                };
                // 只比對這個 MR 自己的版本 (force push 前的版本 GitLab 仍保留)
                let head = |id: u64| {
                    versions
                        .iter()
                        .find(|v| v.id == id && git::valid_sha(&v.head_commit_sha))
                        .map(|v| v.head_commit_sha.clone())
                        .ok_or_else(|| format!("version {id} is not a version of this merge request"))
                };
                let (from_sha, to_sha) = (head(from)?, head(to)?);
                let cmp = r.gl.compare(a.project_id, &from_sha, &to_sha).await?;
                let mut found = redact::Report::default();
                let (diffs, truncated, next) = diffs_page(&cmp.diffs, a.offset, &mut found);
                let mut out = json!({"from": from_sha, "to": to_sha, "file_count": cmp.diffs.len(), "diffs": diffs,
                    "next_offset": next, "truncated": truncated || cmp.compare_timeout});
                found.put(&mut out);
                if cmp.compare_timeout {
                    out["note"] = json!(
                        "GitLab timed out comparing these versions: files are missing; compare the two commits in the checked out repo"
                    );
                }
                Ok(out)
            }
            "read_issue" => {
                let a: ReadIssueArgs =
                    serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(
                    r.cfg.allow.review_mr || r.cfg.allow.process_issue,
                    "review_mr or process_issue",
                )?;
                if a.iid == 0 {
                    return Err("invalid iid".into());
                }
                let p = checkout::resolve_project(&r.gl, &r.cfg, &a.project).await?;
                let issue = r.gl.issue(p.id, a.iid).await?;
                if issue.iid != a.iid {
                    return Err("issue was not found".into());
                }
                // 機密 Issue 與 internal note 不交給 agent (留言會公開)
                if issue.confidential {
                    return Err("confidential issues cannot be read".into());
                }
                // 描述只在第一頁 (同 read_mr 的 overview)，其餘空間給留言
                let mut budget = READ_MR_PAGE;
                let mut truncated = false;
                let description = if a.offset == 0 {
                    let (d, cut) = clean_text(issue.description.as_deref().unwrap_or_default(), READ_MR_DESCRIPTION);
                    truncated |= cut;
                    budget -= d.len();
                    Some(d)
                } else {
                    None
                };
                let all = r.gl.notes(Kind::Issue, p.id, a.iid).await?;
                truncated |= !listing_complete(all.len());
                let public: Vec<_> = all.iter().filter(|n| !n.system && !n.is_internal()).collect();
                let (notes, cut, next) = page_of(&public, a.offset, budget, |_, n| note_json(n));
                truncated |= cut;
                Ok(json!({
                    "project_id": p.id,
                    "path": clean(&p.path_with_namespace, 255, true),
                    "iid": issue.iid,
                    "state": clean(&issue.state, 32, true),
                    "author": clean(&issue.author.username, 255, true),
                    "title": clean(&issue.title, 255, true),
                    "labels": issue.labels.iter().take(50).map(|l| clean(l, 255, true)).collect::<Vec<_>>(),
                    "description": description,
                    "web_url": crate::poll::safe_url(&issue.web_url, &r.cfg),
                    "note_count": public.len(),
                    "notes": notes,
                    "next_offset": next,
                    "truncated": truncated,
                }))
            }
            "read_images" => {
                let a: images::Args =
                    serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                let kind = Kind::parse(&a.kind).ok_or("invalid kind")?;
                match kind {
                    Kind::Mr => r.cfg.require(r.cfg.allow.review_mr, "review_mr")?,
                    Kind::Issue => r.cfg.require(
                        r.cfg.allow.review_mr || r.cfg.allow.process_issue,
                        "review_mr or process_issue",
                    )?,
                }
                if a.iid == 0 {
                    return Err("invalid iid".into());
                }
                let p = checkout::resolve_project(&r.gl, &r.cfg, &a.project).await?;
                let found = images::read(&r.gl, &r.cfg, kind, (p.id, &p.path_with_namespace), &a).await?;
                let id = checkout::nonce();
                let mut data = Vec::new();
                let list: Vec<Value> = found
                    .into_iter()
                    .map(|f| match f.got {
                        Ok(i) => {
                            data.extend_from_slice(&i.data);
                            json!({"image": f.id, "name": i.name, "author": i.author, "size": i.data.len()})
                        }
                        Err(e) => json!({"image": f.id, "error": e}),
                    })
                    .collect();
                let out = json!({"project_id": p.id, "path": clean(&p.path_with_namespace, 255, true),
                                 "id": id, "images": list});
                if !data.is_empty() {
                    let f = FetchedFiles {
                        id,
                        project_id: p.id,
                        path: p.path_with_namespace,
                        data: Arc::new(data),
                    };
                    keep(&mut *self.pictures.lock().await, MAX_PICTURES, f);
                }
                Ok(out)
            }
            "read_reports" => {
                let a: ReportsArgs = serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                if a.job.is_some() && (a.offset != 0 || a.pipeline.is_some() || a.jobs) {
                    return Err("do not give offset, pipeline or jobs with job (page its log with line)".into());
                }
                if a.line.is_some() && a.job.is_none() {
                    return Err("line is only used with job".into());
                }
                if a.kind != "mr" {
                    return Err("reports are only for merge requests".into());
                }
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(r.cfg.allow.review_mr, "review_mr")?;
                if a.iid == 0 {
                    return Err("invalid iid".into());
                }
                let project = match (a.project_id, &a.project) {
                    (Some(id), None) => checkout::scoped_project(&r.gl, &r.cfg, id).await?,
                    (None, Some(p)) => checkout::resolve_project(&r.gl, &r.cfg, p).await?,
                    _ => return Err("give either project_id or project".into()),
                };
                let mr = r.gl.merge_request(project.id, a.iid).await?;
                if mr.iid != a.iid {
                    return Err("merge request was not found".into());
                }
                // core 以 `project_id`、`path` 再確認一次範圍
                let with_project = |mut out: Value| {
                    out["project_id"] = json!(project.id);
                    out["path"] = json!(clean(&project.path_with_namespace, 255, true));
                    out
                };
                let mut found = redact::Report::default();
                if let Some(id) = a.job {
                    let j = pipelines::job(&r.gl, project.id, &mr, id).await?;
                    if let Some(why) = a.logs.refuse(&j) {
                        return Err(format!("the log of job {id} is not readable: {why}"));
                    }
                    let shown = shown_log(&r.gl, project.id, &j, a.line, LOG_FULL, &mut found).await?;
                    let mut job = job_json(&j, &mut found);
                    job["status"] = json!(clean(&j.status, 32, true));
                    let mut out =
                        json!({"job": job, "log": shown.text, "from_line": shown.from, "truncated": shown.truncated});
                    if a.line.is_some() {
                        out["next_line"] = json!(shown.next);
                    }
                    found.put(&mut out);
                    return Ok(with_project(out));
                }
                let chosen = match a.pipeline {
                    None => mr.head_pipeline.clone().filter(|p| p.id > 0),
                    Some(id) => {
                        let p = r.gl.pipeline(project.id, id).await;
                        // 在 fork 執行的在這個專案查不到：由 MR 的清單說明原因
                        let sha = p.as_ref().map_or("", |p| p.sha.as_str());
                        pipelines::belongs(&r.gl, project.id, &mr, id, sha).await?;
                        Some(p.map_err(pipelines::not_found)?)
                    }
                };
                let Some(p) = chosen else {
                    return Ok(with_project(json!({"pipeline": null})));
                };
                if a.jobs {
                    if p.elsewhere(project.id) {
                        return Err(pipelines::IN_FORK.into());
                    }
                    return job_list(&r.gl, project.id, a.iid, &p, a.offset, &a.logs)
                        .await
                        .map(with_project);
                }
                let (yaml_errors, marks, yaml_cut) =
                    redacted_bytes(p.yaml_errors.as_deref().unwrap_or_default(), YAML_ERRORS);
                let pipeline = json!({
                    "id": p.id,
                    "status": clean(&p.status, 32, true),
                    "sha": Some(&p.sha).filter(|s| git::valid_sha(s)),
                    "coverage": p.coverage.as_deref().map(|c| clean(c, 16, true)),
                    "yaml_errors": (!yaml_errors.is_empty()).then_some(yaml_errors),
                });
                // 在 fork 執行的：test report 屬於來源專案 (不在範圍內)，不讀
                if p.elsewhere(project.id) {
                    let mut out = json!({"pipeline": pipeline, "note": pipelines::IN_FORK});
                    for m in marks {
                        found.add(format!("yaml_errors:{}", m.row + 1), m.kind);
                    }
                    found.put(&mut out);
                    return Ok(with_project(out));
                }
                // 讀不到 test report (GitLab 另需 Pipeline 權限)：第一頁照樣回傳 pipeline 與 job，不寫成 0 個失敗
                let report = match r.gl.test_report(project.id, p.id).await {
                    Ok(t) => t,
                    Err(e) if a.offset == 0 => {
                        let mut out = json!({"pipeline": pipeline,
                            "tests_note": format!("could not read the test report: {e}"), "truncated": yaml_cut});
                        for m in marks {
                            found.add(format!("yaml_errors:{}", m.row + 1), m.kind);
                        }
                        failed_jobs(&r.gl, project.id, &p, &a.logs, &mut out, &mut found).await;
                        found.put(&mut out);
                        return Ok(with_project(out));
                    }
                    Err(e) => return Err(e),
                };
                let failed: Vec<_> = report
                    .test_suites
                    .iter()
                    .flat_map(|s| &s.test_cases)
                    .filter(|c| c.status == "failed" || c.status == "error")
                    .collect();
                // pipeline、測試數與 suite 只在第一頁，其餘空間給失敗的測試
                let mut out = json!({"failure_count": failed.len()});
                let mut truncated = false;
                let mut budget = READ_MR_PAGE;
                if a.offset == 0 {
                    truncated |= yaml_cut;
                    for m in marks {
                        found.add(format!("yaml_errors:{}", m.row + 1), m.kind);
                    }
                    failed_jobs(&r.gl, project.id, &p, &a.logs, &mut out, &mut found).await;
                    // suite 最多 100 個、合計約 [`REPORT_SUITES`] 位元組，其餘空間給失敗的測試
                    let first = &report.test_suites[..report.test_suites.len().min(100)];
                    let (suites, cut, more) = page_of(first, 0, REPORT_SUITES, |_, s| {
                        let v = json!({"name": label(&s.name, 255, "suite name", &mut found), "total": s.total_count,
                            "failed": s.failed_count, "error": s.error_count});
                        (v, false)
                    });
                    truncated |= cut || more.is_some() || report.test_suites.len() > 100;
                    out["pipeline"] = pipeline;
                    out["tests"] = json!({"total": report.total_count, "success": report.success_count,
                        "failed": report.failed_count, "skipped": report.skipped_count, "error": report.error_count});
                    out["suites"] = json!(suites);
                    budget = budget.saturating_sub(out.to_string().len());
                }
                let mut seen = Vec::new();
                let (failures, cut, next) = page_of(&failed, a.offset, budget, |_, c| {
                    let (output, marks, cut) =
                        redacted_bytes(c.system_output.as_deref().unwrap_or_default(), REPORT_OUTPUT);
                    let mut own = redact::Report::default();
                    let name = label(&c.name, 512, "test name", &mut own);
                    for m in marks {
                        own.add(
                            format!("output of test {}:{}", clean(&name, 255, true), m.row + 1),
                            m.kind,
                        );
                    }
                    let v = json!({
                        "status": clean(&c.status, 16, true),
                        "name": name,
                        "classname": label(&c.classname, 512, "test classname", &mut own),
                        "file": c.file.as_deref().map(|f| label(f, 1024, "test file", &mut own)),
                        "output": output,
                    });
                    seen.push(own);
                    (v, cut)
                });
                for own in seen.into_iter().take(failures.len()) {
                    found.merge(own);
                }
                found.put(&mut out);
                out["failures"] = json!(failures);
                out["next_offset"] = json!(next);
                out["truncated"] = json!(truncated || cut);
                Ok(with_project(out))
            }
            "resolve_ref" => {
                let a: ResolveRefArgs =
                    serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(r.cfg.allow.clone, "clone")?;
                let q = crate::github::ref_query(&a.rest)?;
                let p = checkout::resolve_project(&r.gl, &r.cfg, &a.project).await?;
                // 分支優先於 tag：以完整的 ref 名稱查 (只給名稱時 GitLab 依 git rev-parse 先找 tag，也接受短 SHA)
                let cands: Vec<(String, String)> = match q {
                    crate::github::RefQuery::Sha(s, path) => vec![(s, path)],
                    crate::github::RefQuery::Head(path) => {
                        let b = p.default_branch.clone().filter(|b| git::valid_branch(b));
                        vec![(
                            format!("refs/heads/{}", b.ok_or("the project has no default branch")?),
                            path,
                        )]
                    }
                    crate::github::RefQuery::Names(c) => c
                        .into_iter()
                        .flat_map(|(name, path)| {
                            [
                                (format!("refs/heads/{name}"), path.clone()),
                                (format!("refs/tags/{name}"), path),
                            ]
                        })
                        .collect(),
                };
                // 名稱最長的在前；每個候選一次 API 呼叫 (最多 2 × MAX_DEPTH 個)
                for (name, path) in cands {
                    if let Some(sha) = r.gl.ref_commit_opt(p.id, &name).await?
                        && git::valid_sha(&sha)
                    {
                        return Ok(
                            json!({"project_id": p.id, "path": clean(&p.path_with_namespace, 255, true),
                                         "sha": sha, "file_path": path}),
                        );
                    }
                }
                // 網址中的短 SHA：GitLab 的 commits API 接受唯一的前綴；回傳的 commit 要以它開頭
                if let Some((prefix, path)) = crate::github::short_sha(&a.rest) {
                    return match r.gl.ref_commit_opt(p.id, &prefix).await? {
                        Some(sha) if git::valid_sha(&sha) && sha.starts_with(&prefix) => Ok(
                            json!({"project_id": p.id, "path": clean(&p.path_with_namespace, 255, true),
                                         "sha": sha, "file_path": path}),
                        ),
                        _ => Err(crate::github::short_sha_error(&prefix)),
                    };
                }
                Err("no such branch or tag (or use a full commit SHA)".into())
            }
            "repo_files" => {
                let a: RepoFilesArgs =
                    serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(r.cfg.allow.clone, "clone")?;
                if !git::valid_sha(&a.sha) {
                    return Err("the commit must be a full 40-character lowercase SHA".into());
                }
                let path = a.path.trim_end_matches('/');
                if !path.is_empty() && !valid_repo_path(path) {
                    return Err("invalid path".into());
                }
                let p = checkout::resolve_project(&r.gl, &r.cfg, &a.project).await?;
                let auth = git::auth_header(&r.cfg.token);
                let got = crate::files::fetch(&self.git, &p.http_url_to_repo, Some(&auth), &a.sha, path, &self.stage)
                    .await
                    .map_err(|e| clean(&e, 1024, true))?;
                let id = checkout::nonce();
                let list: Vec<Value> = got
                    .files
                    .iter()
                    .map(|(rel, d)| json!({"path": rel, "size": d.len()}))
                    .collect();
                let out = json!({"project_id": p.id, "path": clean(&p.path_with_namespace, 255, true),
                                 "single_file": got.single, "files": list, "id": id});
                // 清單要放得進控制通道的一行 (留 1 KiB 給外層)
                if out.to_string().len() > MAX_LINE - 1024 {
                    return Err("the file paths in this folder are too long to list together; add a subfolder".into());
                }
                let mut data = Vec::with_capacity(got.files.iter().map(|(_, d)| d.len()).sum());
                for (_, d) in got.files {
                    data.extend_from_slice(&d);
                }
                if !data.is_empty() {
                    let f = FetchedFiles {
                        id,
                        project_id: p.id,
                        path: p.path_with_namespace,
                        data: Arc::new(data),
                    };
                    keep(&mut *self.fetched.lock().await, MAX_FETCHED, f);
                }
                Ok(out)
            }
            "repo_data" => {
                let a: RepoDataArgs =
                    serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(r.cfg.allow.clone, "clone")?;
                next_part(&mut *self.fetched.lock().await, &r.cfg.scope, &a)
            }
            "image_data" => {
                let a: RepoDataArgs =
                    serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                next_part(&mut *self.pictures.lock().await, &r.cfg.scope, &a)
            }
            "issue_info" => {
                let a: MrInfoArgs = serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(r.cfg.allow.process_issue, "process_issue")?;
                crate::listing::issue_info(&r.gl, &r.cfg, &a.project, a.iid).await
            }
            op if crate::listing::List::parse(op).is_some() => {
                let kind = crate::listing::List::parse(op).ok_or("unknown op")?;
                let a: crate::listing::ListArgs =
                    serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                // MR、Issue 的清單需要對應的開關；其他需要任一個
                match kind {
                    crate::listing::List::Mrs => r.cfg.require(r.cfg.allow.review_mr, "review_mr")?,
                    crate::listing::List::Issues => r.cfg.require(r.cfg.allow.process_issue, "process_issue")?,
                    _ => r.cfg.require(
                        r.cfg.allow.review_mr || r.cfg.allow.process_issue,
                        "review_mr or process_issue",
                    )?,
                }
                crate::listing::run(&r.gl, &r.cfg, kind, &a).await
            }
            "search_code" => {
                let a: SearchArgs = serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(
                    r.cfg.allow.review_mr || r.cfg.allow.process_issue,
                    "review_mr or process_issue",
                )?;
                if !SEARCH_QUERY.contains(&a.query.chars().count()) || a.query.chars().any(char::is_control) {
                    return Err("query must be 2 to 200 characters on one line".into());
                }
                let p = checkout::resolve_project(&r.gl, &r.cfg, &a.project).await?;
                let blobs = r.gl.search_blobs(p.id, &a.query).await?;
                let blobs = &blobs[..blobs.len().min(crate::gitlab::SEARCH_RESULTS)];
                let mut seen = Vec::new();
                let (results, cut, next) = page_of(blobs, a.offset, READ_MR_PAGE, |_, b| {
                    let path = clean(&b.path, 1024, true);
                    let (data, marks, cut) = redacted_bytes(&b.data, REPORT_OUTPUT);
                    let v = json!({"path": path, "line": b.startline, "data": data});
                    let at = |m: redact::Mark| (format!("{path}:{}", b.startline + m.row as u64), m.kind);
                    seen.push(marks.into_iter().map(at).collect::<Vec<_>>());
                    (v, cut)
                });
                let mut found = redact::Report::default();
                for (at, kind) in seen.into_iter().take(results.len()).flatten() {
                    found.add(at, kind);
                }
                // GitLab 只給前 SEARCH_RESULTS 筆
                let truncated = cut || blobs.len() >= crate::gitlab::SEARCH_RESULTS;
                let mut out = json!({
                    "project_id": p.id,
                    "path": clean(&p.path_with_namespace, 255, true),
                    "results": results,
                    "next_offset": next,
                    "truncated": truncated,
                });
                found.put(&mut out);
                Ok(out)
            }
            // `comment_check` 同樣的參數與檢查，不寫入 (core 請求核准之前)。另一個 op：core 對 `comment` 有重送保護
            "comment" | "comment_check" => {
                let a: CommentArgs = serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                if a.internal == Some(false) {
                    return Err("internal can only be true (it only makes a note internal)".into());
                }
                let kind = Kind::parse(&a.kind).ok_or("kind must be mr or issue")?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(r.cfg.allow.comment, "comment")?;
                if a.iid == 0 {
                    return Err("invalid iid".into());
                }
                checkout::scoped_project(&r.gl, &r.cfg, a.project_id).await?;
                check_comment(&a.body)?;
                if a.position.is_some() && a.reply_to.is_some() {
                    return Err("position and reply_to cannot be combined".into());
                }
                let thread = match &a.discussion {
                    Some(_) if a.position.is_some() || a.reply_to.is_some() => {
                        return Err("discussion cannot be combined with position or reply_to".into());
                    }
                    Some(id) => Some(named_thread(&r, kind, &a, id).await?),
                    None => None,
                };
                if req.op == "comment_check" {
                    return Ok(json!({"checked": true}));
                }
                if a.draft {
                    // gitlab.mr.comment_draft：bot 的 draft note (使用者在 WebUI 送出或刪除)
                    if kind != Kind::Mr {
                        return Err("draft notes are only for merge requests".into());
                    }
                    let discussion = match a.reply_to {
                        None if thread.is_some() => thread,
                        Some(note) => Some(
                            checkout::discussion_of(&r.gl, kind, a.project_id, a.iid, note)
                                .await?
                                .id,
                        ),
                        None => None,
                    };
                    let line = match &a.position {
                        Some(p) => Some(line_ref(&r, a.project_id, a.iid, p).await?),
                        None => None,
                    };
                    let at = match (&discussion, &line) {
                        (Some(d), _) => DraftAt::Reply(d),
                        (None, Some((refs, at))) => DraftAt::Line(refs, at),
                        (None, None) => DraftAt::Mr,
                    };
                    let id = r.gl.draft_note_at(a.project_id, a.iid, &a.body, at).await?;
                    return Ok(json!({"draft_id": id, "draft": true}));
                }
                let vis = a.visibility();
                if let Some(d) = thread {
                    let id = r.gl.reply_note(kind, a.project_id, a.iid, &d, &a.body).await?;
                    return Ok(json!({"note_id": id}));
                }
                let id = match a.position {
                    None => post(&r, kind, a.project_id, a.iid, &a.body, a.reply_to, vis).await?,
                    Some(p) => {
                        if kind != Kind::Mr {
                            return Err("line comments are only for merge requests".into());
                        }
                        let (refs, at) = line_ref(&r, a.project_id, a.iid, &p).await?;
                        let internal = new_note_internal(&r, kind, a.project_id, a.iid, vis).await;
                        r.gl.post_diff_note(a.project_id, a.iid, &a.body, &refs, &at, internal)
                            .await?
                    }
                };
                Ok(json!({"note_id": id}))
            }
            "review" => {
                let a: ReviewArgs = serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                let approve = match a.action.as_str() {
                    "approve" => true,
                    "unapprove" => false,
                    "reviewed" => {
                        // 審查完成：建立這一則 draft 後送出；送出失敗時刪除這一則 (重試不會重複送出)
                        // - keep_drafts (`gitlab.mr.comment_draft`)：bot 的 draft 是等使用者送出的留言，有就拒絕、不刪除；
                        //   只以單則 publish 送出這一則 (agent 並行建立的 draft 留給使用者，不會一起公開)，
                        //   GitLab 的單則 publish 不改 reviewer 狀態
                        // - 否則：先刪除 bot 在這個 MR 殘留的 draft (先前失敗留下的；刪不掉就中止)，再 bulk_publish
                        //   (GitLab 把 bot 的 reviewer 狀態設為 Reviewed)。這時 core 不會建立 draft
                        r.cfg.require(r.cfg.allow.comment, "comment")?;
                        if a.iid == 0 || a.expect_sha.is_some() {
                            return Err("invalid arguments".into());
                        }
                        // 沒有 body (`gitlab.mr.reviewed_note` 關閉)：不留言，只以 bulk_publish 設定狀態
                        if a.body.is_none() && a.keep_drafts {
                            return Err("reviewed without a body cannot keep drafts".into());
                        }
                        if let Some(body) = a.body.as_deref() {
                            check_comment(body)?;
                        }
                        checkout::scoped_project(&r.gl, &r.cfg, a.project_id).await?;
                        let mr = r.gl.merge_request(a.project_id, a.iid).await?;
                        let leftover = r.gl.draft_notes(a.project_id, a.iid).await?;
                        if a.keep_drafts && !leftover.is_empty() {
                            return Err(format!(
                                "{} draft notes are waiting for the user's review (gitlab.mr.comment_draft); the user publishes or deletes them in the WebUI, then call reviewed again",
                                leftover.len()
                            ));
                        }
                        for old in leftover {
                            r.gl.delete_draft(a.project_id, a.iid, old)
                                .await
                                .map_err(|e| format!("removing a leftover draft note failed: {e}"))?;
                        }
                        let done = json!({"action": a.action, "sha": mr.sha.filter(|s| git::valid_sha(s))});
                        let Some(body) = a.body.as_deref() else {
                            r.gl.bulk_publish(a.project_id, a.iid).await?;
                            // 沒有留言可看：確認狀態真的改了 (bot 不是 reviewer，或 GitLab 不支援時會被忽略)
                            let state = r.gl.reviewer_state(a.project_id, a.iid, &r.cfg.bot_username).await;
                            let mut done = done;
                            if !matches!(&state, Ok(Some(s)) if s == "reviewed") {
                                done["warning"] = json!(
                                    "nothing was posted (gitlab.mr.reviewed_note is off) and the bot's reviewer state could not be confirmed as reviewed: it may not be a reviewer of this merge request, or this GitLab version ignores the request. Tell the user"
                                );
                            }
                            return Ok(done);
                        };
                        // 只建立了 draft (還沒公開)：不標示可能已處理，可以重試
                        let draft = r.gl.draft_note(a.project_id, a.iid, body).await.map_err(|e| {
                            format!(
                                "creating the draft note failed, nothing was published: {}",
                                crate::rest::unmarked(&e)
                            )
                        })?;
                        let sent = if a.keep_drafts {
                            r.gl.publish_draft(a.project_id, a.iid, draft).await
                        } else {
                            r.gl.bulk_publish(a.project_id, a.iid).await
                        };
                        if let Err(e) = sent {
                            let sent = crate::gitlab::maybe_applied(&e);
                            match r.gl.delete_draft(a.project_id, a.iid, draft).await {
                                // 送出的結果不明、draft 已不存在：其實已送出 (重試會重複留言)
                                Ok(DraftGone::Missing) if sent => {}
                                Ok(DraftGone::Unsure) if sent => {
                                    return Err(format!(
                                        "{e}; the review may have been published ({}): check the merge request before retrying",
                                        crate::gitlab::MAY_HAVE
                                    ));
                                }
                                Ok(_) => {
                                    return Err(format!(
                                        "{} (the draft note was removed; retry)",
                                        crate::rest::unmarked(&e)
                                    ));
                                }
                                Err(d) if sent => {
                                    return Err(format!(
                                        "{e}; removing the draft note also failed: {d}; the review may have been published ({}): check the merge request before retrying",
                                        crate::gitlab::MAY_HAVE
                                    ));
                                }
                                Err(d) => {
                                    return Err(format!(
                                        "{e}; removing the draft note also failed: {}",
                                        crate::rest::unmarked(&d)
                                    ));
                                }
                            }
                        }
                        return Ok(done);
                    }
                    _ => return Err("action must be approve, unapprove or reviewed".into()),
                };
                r.cfg.require(r.cfg.allow.approve, "approve")?;
                if a.iid == 0 || a.body.is_some() {
                    return Err("invalid arguments".into());
                }
                checkout::scoped_project(&r.gl, &r.cfg, a.project_id).await?;
                let mr = r.gl.merge_request(a.project_id, a.iid).await?;
                // approve 綁定使用者核准時的 HEAD：之後有人再 push，approve 不會套用到沒看過的 commit
                let sha = mr.sha.filter(|s| git::valid_sha(s));
                if approve && (sha.is_none() || a.expect_sha.is_none() || sha != a.expect_sha) {
                    return Err(
                        "the merge request changed since the approval (or has no valid sha); request a new approval"
                            .into(),
                    );
                }
                r.gl.approval(
                    a.project_id,
                    a.iid,
                    approve,
                    if approve { sha.as_deref() } else { None },
                )
                .await?;
                Ok(json!({"action": a.action, "sha": sha}))
            }
            "drafts" | "draft_publish" | "draft_delete" => {
                // WebUI 的 draft note：core 已確認是 MR 任務的 MR；這裡再確認範圍，draft id 以 GitLab 的清單確認
                let a: DraftArgs = serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                if a.iid == 0
                    || a.project_id == 0
                    || (req.op == "draft_delete") != a.draft_id.is_some()
                    || (req.op == "draft_publish") != a.draft_ids.is_some()
                {
                    return Err("invalid arguments".into());
                }
                checkout::scoped_project(&r.gl, &r.cfg, a.project_id).await?;
                let list = r.gl.draft_list(a.project_id, a.iid).await?;
                match req.op.as_str() {
                    "drafts" => Ok(json!({
                        "total": list.len(),
                        "drafts": list.iter().take(MAX_DRAFTS_SHOWN).map(|d| {
                            let (note, truncated) = crate::clean_clipped(&d.note, MAX_DRAFT_TEXT, false);
                            json!({
                                "id": d.id,
                                "note": note,
                                "truncated": truncated,
                                "path": d.path.as_deref().map(|p| clean(p, 1024, true)),
                                "line": d.line,
                                "reply": d.reply,
                            })
                        }).collect::<Vec<_>>()
                    })),
                    "draft_publish" => {
                        // 只送出使用者看過的 id：每個都要在這個 MR 重新列出的清單中，否則整批拒絕 (一則也不送)；
                        // 逐則以單則 publish 送出，列出之後才建立的 draft 不會一起公開 (不用 bulk_publish)
                        r.cfg.require(r.cfg.allow.comment, "comment")?;
                        let ids = check_draft_ids(a.draft_ids.as_deref().unwrap_or_default())?;
                        if let Some(bad) = ids.iter().find(|id| !list.iter().any(|d| d.id == **id)) {
                            return Err(format!(
                                "draft note {bad} is not on this merge request (nothing was published); reload the list"
                            ));
                        }
                        // 失敗時停止並回報已送出的數量與原因 (成功的不會回復；原因含 `may have been applied` 時那一則可能也已送出)
                        for (n, id) in ids.iter().enumerate() {
                            if let Err(e) = r.gl.publish_draft(a.project_id, a.iid, *id).await {
                                return Ok(json!({
                                    "published": n,
                                    "total": ids.len(),
                                    "failed": clean(&e, 500, true),
                                }));
                            }
                        }
                        Ok(json!({"published": ids.len(), "total": ids.len()}))
                    }
                    _ => {
                        let id = a.draft_id.unwrap_or(0);
                        if !list.iter().any(|d| d.id == id) {
                            return Err("no such draft note on this merge request".into());
                        }
                        r.gl.delete_draft(a.project_id, a.iid, id).await?;
                        Ok(json!({"deleted": id}))
                    }
                }
            }
            "mr_head" => {
                let a: MrArgs = serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(r.cfg.allow.approve, "approve")?;
                if a.iid == 0 {
                    return Err("invalid iid".into());
                }
                checkout::scoped_project(&r.gl, &r.cfg, a.project_id).await?;
                let sha =
                    r.gl.merge_request(a.project_id, a.iid)
                        .await?
                        .sha
                        .filter(|s| git::valid_sha(s))
                        .ok_or("merge request has no valid sha")?;
                Ok(json!({"sha": sha}))
            }
            // agent 的合併：core 先以 `merge_check` 取得現況 (給使用者看並綁定)，核准或允許後才送 `merge`
            "merge_check" => {
                let a: MrInfoArgs = serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(r.cfg.allow.review_mr, "review_mr")?;
                r.cfg.require(r.cfg.allow.merge, "merge")?;
                if a.iid == 0 {
                    return Err("invalid iid".into());
                }
                let p = checkout::resolve_project(&r.gl, &r.cfg, &a.project).await?;
                let mut out = crate::web::merge_facts(&r.gl, p.id, a.iid).await?;
                out["project_id"] = json!(p.id);
                out["path"] = json!(clean(&p.path_with_namespace, 255, true));
                Ok(out)
            }
            "merge" => {
                let a: MergeArgs = serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(r.cfg.allow.review_mr, "review_mr")?;
                r.cfg.require(r.cfg.allow.merge, "merge")?;
                if a.iid == 0 {
                    return Err("invalid iid".into());
                }
                checkout::scoped_project(&r.gl, &r.cfg, a.project_id).await?;
                crate::web::merge_for_agent(&r.gl, a.project_id, a.iid, &a.sha, &a.target_branch, a.squash).await?;
                Ok(json!({"merged": true, "sha": a.sha, "target_branch": a.target_branch}))
            }
            "set_state" => {
                let a: StateArgs = serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                notify(
                    &r,
                    &a.kind,
                    a.project_id,
                    a.iid,
                    &a.state,
                    a.reply.as_deref(),
                    a.reply_to,
                )
                .await?;
                Ok(json!({"state": a.state}))
            }
            "issue_update" => {
                let a: IssueArgs = serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(r.cfg.allow.issue_update, "issue_update")?;
                if a.iid == 0 {
                    return Err("invalid iid".into());
                }
                check_labels(&a.add_labels, &a.remove_labels)?;
                let state = match a.state.as_deref() {
                    None => None,
                    Some("close") => Some("close"),
                    Some("reopen") => Some("reopen"),
                    Some(_) => return Err("state must be close or reopen".into()),
                };
                if a.add_labels.is_empty() && a.remove_labels.is_empty() && state.is_none() {
                    return Err("nothing to update".into());
                }
                checkout::scoped_project(&r.gl, &r.cfg, a.project_id).await?;
                require_labels(&r.gl, a.project_id, &a.add_labels).await?;
                r.gl.update_issue(a.project_id, a.iid, &a.add_labels, &a.remove_labels, state)
                    .await?;
                Ok(json!({"updated": true}))
            }
            // `set_labels_check` 同樣的參數與檢查，不寫入 (core 請求核准之前)
            "set_labels" | "set_labels_check" => {
                let a: SetLabelsArgs =
                    serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                let kind = Kind::parse(&a.kind).ok_or("kind must be mr or issue")?;
                match kind {
                    Kind::Mr => r.cfg.require(r.cfg.allow.mr_update, "mr_update")?,
                    Kind::Issue => r.cfg.require(r.cfg.allow.issue_update, "issue_update")?,
                }
                if a.iid == 0 {
                    return Err("invalid iid".into());
                }
                check_labels(&a.add_labels, &a.remove_labels)?;
                if a.add_labels.is_empty() && a.remove_labels.is_empty() {
                    return Err("nothing to update".into());
                }
                checkout::scoped_project(&r.gl, &r.cfg, a.project_id).await?;
                require_labels(&r.gl, a.project_id, &a.add_labels).await?;
                if req.op == "set_labels_check" {
                    return Ok(json!({"checked": true}));
                }
                r.gl.change_labels(kind, a.project_id, a.iid, &a.add_labels, &a.remove_labels)
                    .await?;
                Ok(json!({"updated": true}))
            }
            // `run_pipeline` 之前的檢查，不寫入 (core 請求核准之前)
            "pipeline_check" => {
                let a: PipelineCheckArgs =
                    serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(r.cfg.allow.pipeline, "pipeline")?;
                let p = checkout::resolve_project(&r.gl, &r.cfg, &a.project).await?;
                let mr = mr_of(&r.gl, p.id, a.iid).await?;
                let run = pipelines::plan(&r.gl, p.id, &mr, a.action).await?;
                let author = Some(mr.author.username.as_str()).filter(|u| crate::config::valid_username(u));
                Ok(json!({
                    "project_id": p.id,
                    "path": clean(&p.path_with_namespace, 255, true),
                    "iid": mr.iid,
                    "author": author.unwrap_or_default(),
                    "sha": run.sha,
                    "pipeline": run.latest.as_ref().map(|l| l.id),
                    "pipeline_sha": run.latest.as_ref().map(|l| l.sha.as_str()).filter(|s| git::valid_sha(s)),
                }))
            }
            "run_pipeline" => {
                let a: RunPipelineArgs =
                    serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(r.cfg.allow.pipeline, "pipeline")?;
                checkout::scoped_project(&r.gl, &r.cfg, a.project_id).await?;
                let mr = mr_of(&r.gl, a.project_id, a.iid).await?;
                let run = pipelines::plan(&r.gl, a.project_id, &mr, a.action).await?;
                let latest = run.latest.map(|l| l.id);
                if run.sha != a.sha || latest != a.pipeline {
                    return Err("the merge request has new commits or a new pipeline; check it and ask again".into());
                }
                let done = match (a.action, latest) {
                    (RunAction::Retry, Some(id)) => r.gl.retry_pipeline(a.project_id, id).await?,
                    (RunAction::Retry, None) => return Err("the merge request has no pipeline yet".into()),
                    (RunAction::New, _) => r.gl.new_mr_pipeline(a.project_id, a.iid).await?,
                };
                Ok(json!({"pipeline": done.id, "status": clean(&done.status, 32, true)}))
            }
            "mr_update" => {
                let a: MrUpdateArgs =
                    serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(r.cfg.allow.mr_update, "mr_update")?;
                if a.iid == 0
                    || a.add_reviewers.len() + a.remove_reviewers.len() > MAX_REVIEWERS
                    || a.add_reviewers.is_empty() && a.remove_reviewers.is_empty()
                {
                    return Err("invalid arguments".into());
                }
                // 只能指定觸發者、信任的使用者或 bot 自己 (oberon 再檢查一次；不能 @ 或指派任意的人)
                // 移除是安全的方向：只檢查格式
                if !a.remove_reviewers.iter().all(|u| crate::config::valid_username(u)) {
                    return Err("invalid arguments".into());
                }
                for u in &a.add_reviewers {
                    let ok = crate::config::valid_username(u)
                        && (r.cfg.trusted(Kind::Mr, u) || u.eq_ignore_ascii_case(&r.cfg.bot_username));
                    if !ok {
                        return Err(format!("{} is not a trusted user or the bot", clean(u, 64, true)));
                    }
                }
                checkout::scoped_project(&r.gl, &r.cfg, a.project_id).await?;
                let mr = r.gl.merge_request(a.project_id, a.iid).await?;
                let mut ids: Vec<u64> = mr
                    .reviewers
                    .iter()
                    .filter(|u| !a.remove_reviewers.iter().any(|x| x.eq_ignore_ascii_case(&u.username)))
                    .map(|u| u.id)
                    .collect();
                for u in &a.add_reviewers {
                    let id = r.gl.user_id(u).await?;
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
                r.gl.set_reviewers(a.project_id, a.iid, &ids).await?;
                Ok(json!({"reviewers": ids.len()}))
            }
            "push" => {
                let a = serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                self.push_branch(&r.gl, &r.cfg, a).await
            }
            "branch_commits" => {
                let a: BranchCommitsArgs =
                    serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(r.cfg.allow.create_mr, "create_mr")?;
                let project = checkout::scoped_project(&r.gl, &r.cfg, a.project_id).await?;
                let target = commit_range(&a, project.default_branch.as_deref())?;
                // 多取一個：看得出還有沒有
                let mut commits =
                    r.gl.branch_commits(a.project_id, &target, &a.branch, MAX_BRANCH_COMMITS + 1)
                        .await?;
                let more = commits.len() > MAX_BRANCH_COMMITS;
                commits.truncate(MAX_BRANCH_COMMITS);
                Ok(commits_view(
                    commits.into_iter().rev().map(|c| c.message).collect(),
                    more,
                ))
            }
            "create_mr" => {
                let a: CreateMrArgs =
                    serde_json::from_value(req.args).map_err(|e| format!("invalid arguments: {e}"))?;
                let r = self.ready().await.ok_or(NOT_INITIALIZED)?;
                r.cfg.require(r.cfg.allow.create_mr, "create_mr")?;
                let project = checkout::scoped_project(&r.gl, &r.cfg, a.project_id).await?;
                let target = match a.target_branch {
                    Some(t) => t,
                    None => project.default_branch.clone().ok_or("project has no default branch")?,
                };
                if !git::valid_branch(&target) {
                    return Err("invalid target branch".into());
                }
                let default = project.default_branch.clone().unwrap_or_default();
                push::branch_allowed(&a.branch, &default)?;
                let open = r.gl.open_mrs_from(a.project_id, &a.branch).await?;
                // 來源分支明確在別的專案 (fork) 的 MR 只是同名，與這個分支無關；判斷不出來源的照樣算
                for mr in open.iter().filter(|m| !m.from_elsewhere(a.project_id)) {
                    if !mr.author.username.eq_ignore_ascii_case(&r.cfg.bot_username) {
                        return Err(format!(
                            "branch {} belongs to MR {}!{} not created by the bot",
                            a.branch, project.path_with_namespace, mr.iid
                        ));
                    }
                }
                // bot 已開過這個分支的 MR (重跑、requeue)：同一個目標回傳既有的，不再建立 (GitLab 會回 409)
                if let Some(mr) = open.iter().find(|m| !m.from_elsewhere(a.project_id)) {
                    if mr.target_branch != target {
                        return Err(format!(
                            "branch {} already has MR {}!{} into {}",
                            a.branch,
                            project.path_with_namespace,
                            mr.iid,
                            clean(&mr.target_branch, 255, true)
                        ));
                    }
                    return Ok(json!({
                        "iid": mr.iid,
                        "web_url": crate::poll::safe_url(&mr.web_url, &r.cfg),
                        "existing": true,
                    }));
                }
                if r.gl.branch_head_opt(a.project_id, &a.branch).await?.is_none()
                    || r.gl.branch_head_opt(a.project_id, &target).await?.is_none()
                {
                    return Err("source or target branch does not exist".into());
                }
                let title = clean(&a.title, 255, true);
                if title.trim().is_empty() || a.description.len() > MAX_COMMENT {
                    return Err("invalid title or description".into());
                }
                let labels: Vec<String> = if r.gl.label_exists(a.project_id, AGENT_LABEL).await? {
                    vec![AGENT_LABEL.into()]
                } else {
                    vec![]
                };
                let created =
                    r.gl.create_mr(a.project_id, &a.branch, &target, &title, &a.description, &labels)
                        .await?;
                Ok(json!(created))
            }
            other => Err(format!("unknown op {other:?}")),
        }
    }

    /// 服務一條控制連線直到它結束。已有連線時回傳 `false` 並立即關閉新的連線。
    pub async fn attach<R, W>(self: &Arc<Self>, reader: R, mut writer: W) -> bool
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (tx, mut rx) = mpsc::channel::<String>(64);
        let generation = {
            let mut c = self.conn.lock().await;
            if c.tx.is_some() {
                return false;
            }
            c.generation += 1;
            c.tx = Some((c.generation, tx.clone()));
            c.generation
        };
        let write = tokio::spawn(async move {
            while let Some(line) = rx.recv().await {
                if writer.write_all(line.as_bytes()).await.is_err()
                    || writer.write_all(b"\n").await.is_err()
                    || writer.flush().await.is_err()
                {
                    break;
                }
            }
        });
        let mut reader = BufReader::new(reader);
        while let Ok(Some(line)) = read_line(&mut reader, MAX_LINE).await {
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                break;
            };
            if value.get("ack").is_some() {
                let Ok(ack) = serde_json::from_value::<Ack>(value) else {
                    break;
                };
                if let Some(w) = self.conn.lock().await.acks.remove(&ack.ack) {
                    let _ = w.send(ack.ok.then(|| Accepted {
                        state: ack.state.clone().unwrap_or_else(|| "queued".into()),
                        reply: ack.reply.clone(),
                        existing: ack.existing,
                    }));
                }
                continue;
            }
            let Some(id) = value.get("id").and_then(Value::as_u64) else {
                break;
            };
            // init 依序處理：之後的請求一定看得到設定
            if value.get("op").and_then(Value::as_str) == Some("init") {
                let reply = match serde_json::from_value::<Request>(value) {
                    Err(_) => Err("invalid request".to_string()),
                    Ok(req) => self.handle(req).await,
                };
                let _ = tx.send(reply_line(id, "init", reply)).await;
                continue;
            }
            let me = self.clone();
            let tx = tx.clone();
            // checkout 可能很久：每個請求各自處理，不阻塞其他請求與 ack
            tokio::spawn(async move {
                let (op, reply) = match serde_json::from_value::<Request>(value) {
                    Err(_) => (String::new(), Err("invalid request".to_string())),
                    Ok(req) => {
                        let op = req.op.clone();
                        // 寫入 GitLab 的 op：其中所有 API 呼叫共用一個總期限 (小於 core 的等待)
                        let reply = match budget(&op, &req.args) {
                            Some(b) => crate::gitlab::with_deadline(b, me.handle(req)).await,
                            None => me.handle(req).await,
                        };
                        (op, reply)
                    }
                };
                let _ = tx.send(reply_line(id, &op, reply)).await;
            });
        }
        write.abort();
        let mut c = self.conn.lock().await;
        if c.tx.as_ref().is_some_and(|(n, _)| *n == generation) {
            c.tx = None;
            c.acks.clear();
            drop(c);
            // 設定與 token、輪詢與否只在連線期間有效
            self.polling.store(false, Ordering::SeqCst);
            *self.ready.write().await = None;
            *self.github_ready.write().await = None;
            self.fetched.lock().await.clear();
            self.pictures.lock().await.clear();
        }
        true
    }
}

#[cfg(test)]
mod bounds {
    use super::*;

    #[tokio::test]
    async fn the_same_repo_is_claimed_once_whatever_the_case() {
        assert_eq!(repo_key("main", "Work/App"), repo_key("main", "work/app"));
        assert_ne!(repo_key("main", "work/app"), repo_key("other", "work/app"));
        let link = Link::new("/w".into(), "/s".into(), "/m".into(), Git::FILE_FOR_TESTS, false);
        let checkout = vec!["ctx/main/7/mr-3".to_string(), repo_key("main", "gitlab/App")];
        assert!(link.claim(&checkout).await);
        // 大小寫不同的同一個路徑：clone 與 push 都要等
        assert!(!link.claim(&[repo_key("main", "GITLAB/app")]).await);
        assert!(
            !link
                .claim(&["push/main/7/uran/x".to_string(), repo_key("main", "gitlab/app")])
                .await
        );
        // 失敗的登記不留下任何 key
        assert!(link.claim(&["push/main/7/uran/x".to_string()]).await);
        link.release(&checkout).await;
        assert!(link.claim(&[repo_key("main", "gitlab/APP")]).await);
    }

    /// 輪詢只在 core 要求時進行：預設不輪詢；`set_poll` 切換，參數不合 (型別、未知欄位、缺少) 時拒絕且不變
    #[tokio::test]
    async fn polling_follows_set_poll() {
        let link = Link::new("/w".into(), "/s".into(), "/m".into(), Git::FILE_FOR_TESTS, false);
        assert!(!link.polling(), "off until core asks");
        let set = |args: Value| Request {
            _id: 1,
            op: "set_poll".into(),
            args,
        };
        assert_eq!(
            link.handle(set(json!({"enabled": true}))).await,
            Ok(json!({"enabled": true}))
        );
        assert!(link.polling());
        for bad in [
            json!({"enabled": "false"}),
            json!({"enabled": 0}),
            json!({"enabled": null}),
            json!({}),
            json!({"enabled": false, "x": 1}),
            json!([false]),
        ] {
            assert!(link.handle(set(bad.clone())).await.is_err(), "{bad}");
            assert!(link.polling(), "{bad}: unchanged");
        }
        link.handle(set(json!({"enabled": false}))).await.unwrap();
        assert!(!link.polling());
    }

    /// 回覆一行最多 1 MiB：超過時改回錯誤 (core 讀到太長的行會中斷整條連線)
    #[test]
    fn replies_never_exceed_the_line_limit() {
        let overhead = reply_line(7, "x", Ok(json!(""))).len();
        let at = reply_line(7, "x", Ok(json!("a".repeat(MAX_LINE - overhead))));
        assert_eq!(at.len(), MAX_LINE);
        for text in ["a".repeat(MAX_LINE - overhead + 1), "\n".repeat(MAX_LINE / 2)] {
            for reply in [Ok(json!(text)), Err(text)] {
                let v: Value = serde_json::from_str(&reply_line(7, "x", reply)).unwrap();
                assert_eq!(v, json!({"id": 7, "ok": false, "error": "the result is too large"}));
            }
        }
    }

    /// set_state 的總期限短於 core 的等待：只換 label 30 秒，附通知 60 秒
    #[test]
    fn state_changes_share_a_deadline() {
        let secs = |op: &str, args: Value| budget(op, &args).map(|d| d.as_secs());
        assert_eq!(secs("set_state", json!({"state": "done"})), Some(20));
        assert_eq!(secs("set_state", json!({"reply": null})), Some(20));
        assert_eq!(secs("set_state", json!({"reply": "x"})), Some(45));
        assert_eq!(secs("comment", json!({})), Some(45));
        assert_eq!(secs("clone", json!({})), None);
    }

    #[test]
    fn labels_comment_and_path_limits_are_exact() {
        let l = |n: usize| (0..n).map(|i| format!("l{i}")).collect::<Vec<_>>();
        assert!(check_labels(&[], &[]).is_ok());
        assert!(check_labels(&l(20), &[]).is_ok());
        assert!(check_labels(&l(10), &l(10)).is_ok());
        assert!(check_labels(&l(21), &[]).is_err());
        assert!(check_labels(&l(10), &l(11)).is_err());
        assert!(check_labels(&["界".repeat(255)], &[]).is_ok());
        assert!(check_labels(&["a".repeat(256)], &[]).is_err());
        for bad in ["", "a,b", "a\nb", "a\u{202E}b"] {
            assert!(check_labels(&[bad.into()], &[]).is_err(), "{bad:?}");
        }
        // 留言：1..=512 KiB bytes
        assert!(check_comment("").is_err());
        assert!(check_comment("x").is_ok());
        assert!(check_comment(&"a".repeat(MAX_COMMENT)).is_ok());
        assert!(check_comment(&"a".repeat(MAX_COMMENT + 1)).is_err());
        assert!(
            check_comment(&format!("{}界", "a".repeat(MAX_COMMENT - 2))).is_err(),
            "+1 byte via UTF-8"
        );
        assert_eq!((MAX_LABELS, MAX_COMMENT), (20, 524_288));
        // 程式碼行留言的檔案路徑：1..=1024 bytes
        assert!(!valid_file_path(""));
        assert!(valid_file_path(&"a".repeat(1024)));
        assert!(!valid_file_path(&"a".repeat(1025)));
        assert!(!valid_file_path(&format!("{}界", "a".repeat(1022))), "1025 bytes");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 讀取類結果的分頁：不超過預算 (至少一項)、從 offset 接續、最後一頁沒有 next，每項都有序號
    #[test]
    fn pages_cover_all_items_within_budget() {
        let items: Vec<usize> = (0..100).collect();
        let item = |_: usize, x: &usize| (json!({"i": x, "text": "字".repeat(300)}), false);
        let (mut seen, mut offset, mut pages) = (Vec::new(), 0, 0);
        loop {
            let (out, cut, next) = page_of(&items, offset, READ_MR_PAGE, item);
            assert!(!cut);
            assert!(!out.is_empty());
            assert!(
                Value::Array(out.clone()).to_string().len() <= READ_MR_PAGE + 2,
                "page {pages}"
            );
            seen.extend(out.iter().map(|v| v["i"].as_u64().unwrap() as usize));
            pages += 1;
            match next {
                Some(n) => {
                    assert!(n > offset, "always moves forward");
                    offset = n;
                }
                None => break,
            }
        }
        assert_eq!(seen, items, "every item exactly once, in order");
        assert!(pages > 1);
        // 單一項目超過預算時仍回傳那一項 (不卡住)，並接著下一項
        let (out, _, next) = page_of(&items, 0, 10, item);
        assert_eq!((out.len(), next), (1, Some(1)));
        // offset 超過結尾：空的一頁，沒有 next
        let (out, _, next) = page_of(&items, 1000, READ_MR_PAGE, item);
        assert!(out.is_empty() && next.is_none());
        // 截斷旗標只算放進這一頁的項目
        let (_, cut, _) = page_of(&items, 0, 1, |i, _| (json!(i), i == 1));
        assert!(!cut);
    }

    /// 留言、diff 以位元組截斷 (中日韓文字一個字 3 bytes，以字元計會超過一頁)
    #[test]
    fn notes_and_diffs_clip_by_bytes() {
        let note: crate::gitlab::Note = serde_json::from_value(json!({
            "id": 1, "body": "字".repeat(20_000), "author": {"id": 1, "username": "u"}, "created_at": "2026-12-09T00:00:00Z"
        }))
        .unwrap();
        let (v, cut) = note_json(&note);
        assert!(cut && v["body"].as_str().unwrap().len() <= READ_MR_NOTE);
        let f: crate::gitlab::FileDiff =
            serde_json::from_value(json!({"old_path": "a", "new_path": "a", "diff": "+字\n".repeat(20_000)})).unwrap();
        let (out, cut, next) = diffs_page(&[f], 0, &mut Default::default());
        assert!(cut && next.is_none());
        assert!(out[0]["diff"].as_str().unwrap().len() <= READ_DIFF);
        const { assert!(READ_DIFF < READ_MR_PAGE && READ_MR_NOTE < READ_MR_PAGE) };
    }

    /// 一頁的 JSON 不超過 [`READ_MR_PAGE`] (加上一則或一個檔案的餘裕)：空白留言、長路徑、要跳脫的字元都計入
    #[test]
    fn read_mr_pages_count_whole_entries() {
        let page = |v: &[Value]| Value::Array(v.to_vec()).to_string().len();
        // 空白內容、作者與檔案路徑很長的留言
        let notes: Vec<(Option<String>, crate::gitlab::Note)> = (0..2000)
            .map(|i| {
                let note = serde_json::from_value(json!({
                    "id": i, "body": "", "author": {"id": 1, "username": "u".repeat(255)}, "created_at": "2026-12-08T00:00:00Z",
                    "position": {"new_path": format!("{}/{i}", "d".repeat(1000))}
                }))
                .unwrap();
                (Some("a".repeat(40)), note)
            })
            .collect();
        let (out, _, next) = mr_notes_page(&notes, 0);
        assert!(next.is_some() && out.len() < notes.len());
        assert!(page(&out) <= READ_MR_PAGE + 2048, "{}", page(&out));
        // 空 diff 且路徑很長的檔案 (例如大量改名)
        let files: Vec<crate::gitlab::FileDiff> = (0..2000)
            .map(|i| {
                let p = format!("{}/{i}", "p".repeat(1000));
                serde_json::from_value(json!({"old_path": p, "new_path": p, "diff": "", "renamed_file": true})).unwrap()
            })
            .collect();
        let (out, _, next) = mr_diff_page(&files, 0, 0, &mut Default::default());
        assert_eq!(next.map(|(_, l)| l), Some(0));
        assert!(page(&out) <= READ_MR_PAGE + 4096, "{}", page(&out));
        // 每行都要跳脫 (引號與反斜線讓 JSON 長度變成約兩倍)
        let diff = "+\"\\\"\\\"\\\"\\\"\\\"\\\"\\\"\\\"\\\"\\\"\n".repeat(5000);
        let files: Vec<crate::gitlab::FileDiff> =
            vec![serde_json::from_value(json!({"old_path": "a", "new_path": "a", "diff": diff})).unwrap()];
        let (out, _, next) = mr_diff_page(&files, 0, 0, &mut Default::default());
        assert!(next.is_some());
        assert!(page(&out) <= READ_MR_PAGE + 512, "{}", page(&out));
        // 接續的頁面從下一行開始，行數加總等於全部
        let mut seen = 0;
        let mut at = Some((0, 0));
        while let Some((o, l)) = at {
            let (out, _, next) = mr_diff_page(&files, o, l, &mut Default::default());
            assert_eq!(out[0]["from_line"], json!(seen));
            seen = out[0]["to_line"].as_u64().unwrap() as usize;
            at = next;
        }
        assert_eq!(seen, 5000);
    }
}

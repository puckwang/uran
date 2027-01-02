//! 核准摘要的文字：使用者在 `uran approval list` 與 WebUI 看到的內容。
//!
//! WebUI 依這裡的格式把摘要拆成欄位 (`moons/titania/web/src/lib/approvalText.ts`；認不得就顯示原文)，
//! 改格式時兩邊一起改：共用的樣本在 `moons/titania/web/tests/fixtures/approvals.json`，兩邊的測試都比對它。
//! 摘要裡有 agent 寫的文字：放在固定的位置 (自由文字在最後)，單行的欄位以 [`one_line`] 清除換行。

use crate::tasks::{External, MAX_SUMMARY};

/// 單行顯示：控制、bidi、零寬字元移除，空白類改為空白，最多 `max` 個字元。
pub(crate) fn one_line(s: &str, max: usize) -> String {
    s.chars()
        .filter(|c| !crate::sanitize::is_unsafe(*c))
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

/// 核准摘要中的一段：同 [`one_line`]，少了任何內容 (截短、移除看不見的字元) 時結尾標 [`crate::permits::CUT`]，
/// 主對話不能代核准看不完整的請求
pub(crate) fn summary_line(s: &str, max: usize) -> String {
    let hidden = crate::permits::hides(&s.replace(char::is_whitespace, " "));
    if !hidden && s.chars().count() <= max {
        return one_line(s, max);
    }
    format!("{}{}", one_line(s, max), crate::permits::CUT)
}

/// 接在 `head` 後的全文 (留言、描述)：保留換行與空白，放得下時和送出的完全相同；放不下時寫明只顯示多少
/// (全文記在核准的 `body`)
fn with_body(head: &str, body: &str) -> String {
    let total = body.chars().count();
    // 80：下面的說明
    let room = MAX_SUMMARY.saturating_sub(head.chars().count() + 80);
    if total <= room {
        return format!("{head}: {body}");
    }
    let shown: String = body
        .chars()
        .filter(|c| !crate::sanitize::is_unsafe(*c))
        .take(room)
        .collect();
    format!("{head} (ONLY the first {room} of {total} characters): {shown}")
}

/// MR、Issue 的完整參照 (`group/project!3`、`group/project#4`)
pub(crate) fn item_ref(ext: &External) -> String {
    let sep = if ext.kind == "mr" { "!" } else { "#" };
    let path = if ext.path.is_empty() {
        format!("project {}", ext.project_id)
    } else {
        one_line(&ext.path, 255)
    };
    format!("{path}{sep}{}", ext.iid)
}

pub(crate) fn claim(agent: &str, id: i64, title: &str, why: &str) -> String {
    format!("{agent} wants to take task {id} ({}): {why}", summary_line(title, 200))
}

pub(crate) fn transfer(agent: &str, id: i64, title: &str, to: &str) -> String {
    format!(
        "{agent} wants to hand task {id} ({}) to {to}, which has no running session and may not claim it directly",
        summary_line(title, 200)
    )
}

pub(crate) fn clone_repo(agent: &str, path: &str, rel: &str) -> String {
    format!("{agent} wants to clone {} to {rel}", one_line(path, 255))
}

/// `item`：[`item_ref`] 或同格式的文字；`at`：程式碼行 (` at <檔案>:<行>`，不是行上留言時為空)
pub(crate) fn comment(agent: &str, item: &str, at: &str, body: &str) -> String {
    with_body(&format!("{agent} wants to comment on {item}{at}"), body)
}

/// 內容含有掃描規則的內容：`op` 是要用的 tool，`places` 是規則與位置
pub(crate) fn tool_scan(agent: &str, op: &str, places: &str, body: &str) -> String {
    with_body(
        &format!("{agent} wants to send text matching your scan rules with {op} ({places})"),
        body,
    )
}

/// 讀到疑似指示的對話要做對外的動作：`why` 是讀到什麼
pub(crate) fn held(agent: &str, op: &str, why: &str, body: &str) -> String {
    with_body(
        &format!("{agent} wants to use {op} after reading possible instructions ({why})"),
        body,
    )
}

pub(crate) fn request_changes(agent: &str, item: &str, body: &str) -> String {
    with_body(&format!("{agent} wants to request changes on {item}"), body)
}

pub(crate) fn reviewed(agent: &str, item: &str, body: &str) -> String {
    with_body(&format!("{agent} wants to mark {item} as reviewed"), body)
}

pub(crate) fn resolve_thread(agent: &str, resolved: bool, discussion: &str, item: &str) -> String {
    let verb = if resolved { "resolve" } else { "reopen" };
    format!("{agent} wants to {verb} the thread {discussion} on {item}")
}

/// 修改內容 (JSON) 在摘要中的字元數上限：加上 Agent 與 MR、Issue 的名稱仍在 [`MAX_SUMMARY`] 內
const MAX_CHANGE: usize = 1500;

/// `change`：送出的欄位 (JSON)；放不下時結尾標 [`crate::permits::CUT`]
pub(crate) fn update(agent: &str, item: &str, change: &serde_json::Value) -> String {
    format!(
        "{agent} wants to update {item}: {}",
        summary_line(&change.to_string(), MAX_CHANGE)
    )
}

pub(crate) fn reviewers(agent: &str, path: &str, iid: u64, add: &[String], remove: &[String]) -> String {
    format!(
        "{agent} wants to change the reviewers of {}!{iid}: add {}; remove {}",
        one_line(path, 255),
        summary_line(&add.join(", "), 300),
        summary_line(&remove.join(", "), 300)
    )
}

/// 專案、來源與目標分支、標題、描述；描述放不下時寫明只顯示多少。`public`：公開的 GitHub repo
pub(crate) fn create_mr(
    agent: &str,
    public: bool,
    path: &str,
    branch: &str,
    target: Option<&str>,
    title: &str,
    description: &str,
) -> String {
    let head = format!(
        "{agent} wants to open a {}merge request in {} from {branch} to {}: {title}",
        if public { "PUBLIC " } else { "" },
        one_line(path, 255),
        target.unwrap_or("the default branch"),
    );
    with_body(&format!("{head}; description"), description)
}

/// `action`：`approve`、`unapprove`
pub(crate) fn review(action: &str, path: &str, iid: u64, sha: &str) -> String {
    format!("{action} MR {path}!{iid} ({sha})")
}

/// `retry`：重跑這個 pipeline 失敗的 job；沒有時為觸發新的。`sha` 為執行的 commit
pub(crate) fn run_pipeline(agent: &str, item: &str, retry: Option<u64>, sha: &str, author: &str) -> String {
    let what = match retry {
        Some(id) => format!("rerun the failed jobs of pipeline {id}"),
        None => "start a new pipeline".into(),
    };
    let sha: String = sha.chars().take(12).collect();
    let author = if author.is_empty() { "unknown" } else { author };
    format!("{agent} wants to {what} for {item} at commit {sha}; author {author}")
}

/// `m`：oberon 的 `merge_check`。分支名稱不含空白；標題是別人寫的，放在最後
pub(crate) fn merge(agent: &str, path: &str, iid: u64, m: &serde_json::Value, squash: bool) -> String {
    let s = |k: &str| m.get(k).and_then(serde_json::Value::as_str).unwrap_or_default();
    let n = |k: &str| m.get(k).and_then(serde_json::Value::as_u64).unwrap_or(0);
    let is = |k: &str| m.get(k).and_then(serde_json::Value::as_bool) == Some(true);
    let yes = |b: bool| if b { "yes" } else { "no" };
    let more = if is("unresolved_more") { "+" } else { "" };
    let pipeline = match s("pipeline") {
        "" => "none".to_string(),
        p => one_line(p, 32),
    };
    format!(
        "{agent} wants to merge {}!{iid} from {} into {} ({}); pipeline: {pipeline}; unresolved threads: {}{more}; \
         approvals: {} ({} more required); squash: {}; delete source branch: {}; title: {}",
        one_line(path, 255),
        summary_line(s("source_branch"), 255),
        summary_line(s("target_branch"), 255),
        s("sha"),
        n("unresolved"),
        n("approved"),
        n("approvals_left"),
        yes(squash),
        yes(is("remove_source_branch")),
        summary_line(s("title"), 255),
    )
}

pub(crate) fn read_mr(agent: &str, path: &str, iid: u64, task: i64) -> String {
    format!(
        "{agent} wants to read merge request {}!{iid} outside the gitlab scope (for task {task}); its content is untrusted",
        one_line(path, 255)
    )
}

/// `at`：主機上開啟的位址 (`127.0.0.1:<port>` 或 `https://<名稱>.localhost:<port>`)
pub(crate) fn forward(agent: &str, port: u16, env: &str, at: &str, reason: &str) -> String {
    format!(
        "{agent} asks to forward port {port} of the {env} environment to the host's {at} PERMANENTLY \
         (pages served there run in your browser, outside the egress allowlist); reason: {reason}"
    )
}

/// `edit_flow` 改的是什麼
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FlowTarget {
    /// 存起來的流程
    Saved(i64),
    /// 一次執行
    Run(i64),
    New,
}

/// `loosens`、`changes`：見 [`crate::flow_edit`]；修改每項一行，接著的 `> ` 是步驟要做的事
pub(crate) fn edit_flow(
    agent: &str,
    at: FlowTarget,
    name: &str,
    loosens: &[String],
    reason: &str,
    changes: &[String],
) -> String {
    let what = match at {
        FlowTarget::Saved(_) => "change the flow".into(),
        FlowTarget::Run(id) => format!("change run {id} of the flow"),
        FlowTarget::New => "add the flow".to_string(),
    };
    format!(
        "{agent} asks to {what} {name:?}; LOOSENS: {}; reason: {reason}\n{}",
        loosens.join("; "),
        changes.join("\n")
    )
}

/// 接在 [`edit_flow`] 之後：根據哪幾段對話 (id、標題)，每段一行
pub(crate) fn seen<'a>(chats: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    chats
        .map(|(id, title)| format!("\nseen in chat {id} {:?}", one_line(title, 60)))
        .collect()
}

/// `global`：加到全域清單，不只這個環境
pub(crate) fn package(agent: &str, ecosystem: &str, name: &str, env: &str, global: bool, reason: &str) -> String {
    format!(
        "{agent} asks to allow the {ecosystem} package {} in {}; reason: {reason}",
        one_line(name, 214),
        scope(env, global)
    )
}

/// 設定的值 (JSON)；沒有值 (未設定) 時為 `the default`
pub(crate) fn setting_value(v: &serde_json::Value) -> String {
    if v.is_null() {
        "the default".into()
    } else {
        v.to_string()
    }
}

/// 設定變更的警告：變更後會停止處理 GitLab 任務
pub(crate) const STOPS_GITLAB: &str = "uran stops processing GitLab tasks after this change (with a Claude subscription only one person may trigger them)";

/// `old`、`new`：設定的值 (JSON；`null` 為未設定)。`loosens`：放寬的說明 (core 判斷，不是 agent 寫的)；`warning`：其他後果 (同樣由 core 判斷)
pub(crate) fn setting(
    agent: &str,
    key: &str,
    old: &serde_json::Value,
    new: &serde_json::Value,
    loosens: Option<&str>,
    warning: Option<&str>,
    reason: &str,
) -> String {
    let loosens = loosens.map(|w| format!("; LOOSENS: {w}")).unwrap_or_default();
    let warning = warning.map(|w| format!("; WARNING: {w}")).unwrap_or_default();
    format!(
        "{agent} asks to change the setting {key} from {} to {}{loosens}{warning}; reason: {reason}",
        setting_value(old),
        setting_value(new)
    )
}

/// 核准後寫進 Agent 的 `lessons.md`。`size`：檔案變得太大時的字元數
pub(crate) fn lesson(agent: &str, lesson: &str, reason: &str, size: Option<usize>) -> String {
    let long = size
        .map(|n| format!(" (they grow to {n} characters)"))
        .unwrap_or_default();
    format!("{agent} proposes a lesson for all its later sessions{long}: {lesson}\nreason: {reason}")
}

/// 把 `n` 則檢討 (共 `total` 則) 整理到 Agent 的 `CLAUDE.md`；`gone`：原有的內容少了幾行。差異在核准的全文
pub(crate) fn tidy_lessons(agent: &str, n: usize, total: usize, gone: usize, note: &str) -> String {
    let gone = if gone == 0 {
        String::new()
    } else {
        format!("; REMOVES or rewrites {gone} of its lines")
    };
    format!("{agent} wants to move {n} of its {total} lessons into its CLAUDE.md{gone}\nnote: {note}")
}

/// 任務在最後 (可以有好幾行)；`agents`：流程裡的 Agent
pub(crate) fn start_flow(agent: &str, name: &str, steps: usize, agents: &[&str], reason: &str, text: &str) -> String {
    format!(
        "{agent} asks to start the flow {name:?} ({steps} steps by {}); reason: {reason}\n{text}",
        agents.join(", ")
    )
}

/// `global`：加到全域清單，不只這個環境
pub(crate) fn allow_domain(agent: &str, domain: &str, env: &str, global: bool, reason: &str) -> String {
    format!(
        "{agent} asks to allow the domain {domain} in {}; LOOSENS: agents there can send data to it; reason: {reason}",
        scope(env, global)
    )
}

/// 白名單的範圍
fn scope(env: &str, global: bool) -> String {
    if global {
        format!("the GLOBAL list (every environment that inherits it, {env} included)")
    } else {
        format!("the {env} environment")
    }
}

/// 學習模式不分 Agent 與 Environment：Portia 的白名單在期間內都不擋
pub(crate) fn learn(agent: &str, minutes: u64, reason: &str) -> String {
    format!(
        "{agent} asks to turn on package learn mode for {minutes} minutes; LOOSENS: every agent in every environment can install ANY package, malicious ones included; reason: {reason}"
    )
}

pub(crate) fn component(agent: &str, component: &str, env: &str, reason: &str) -> String {
    format!(
        "{agent} asks to install {component} from the official image in the {env} environment (every agent there can use it); reason: {reason}"
    )
}

pub(crate) fn ask(agent: &str, question: &str) -> String {
    format!("{agent} asks: {question}")
}

/// 內容在 WebUI 審查：摘要只有第一行
pub(crate) fn reply(agent: &str, item: &str, body: &str) -> String {
    let first = body.lines().find(|l| !l.trim().is_empty()).unwrap_or_default();
    format!(
        "{agent} proposes a reply on {item} ({} bytes; review and edit it in the WebUI): {}",
        body.len(),
        one_line(first, 300)
    )
}

/// push 要核准的原因：依序放在摘要前面，每個以 `; ` 結尾
pub(crate) enum PushNote<'a> {
    /// 公開的 GitHub repo
    Public,
    Initial,
    Large {
        mb: u64,
    },
    OthersMr {
        path: &'a str,
        iid: u64,
        author: &'a str,
    },
    ExistingBranch {
        branch: &'a str,
    },
    Force {
        old: &'a str,
    },
    /// `list`：掃不到秘密的 commit 與原因
    NotScanned {
        count: u64,
        list: String,
    },
    /// `list`：含已設定秘密的位置 (不含秘密的名稱)
    Secrets {
        count: u64,
        list: String,
    },
}

impl PushNote<'_> {
    fn text(&self) -> String {
        match self {
            Self::Public => "PUBLIC REPOSITORY: anyone can read what is pushed".into(),
            Self::Initial => "FIRST PUSH to an empty project (the branch becomes the default branch)".into(),
            Self::Large { mb } => {
                format!("LARGE: more than 50 commits or 50 MB (about {mb} MB of new objects)")
            }
            Self::OthersMr { path, iid, author } => format!(
                "OTHER'S MR: pushes to the source branch of {}!{iid} opened by @{author}",
                one_line(path, 200)
            ),
            Self::ExistingBranch { branch } => {
                format!("EXISTING BRANCH: {branch} was not created by uran (fast-forward only)")
            }
            Self::Force { old } => {
                format!("FORCE PUSH: replaces {old} (commits after it on the branch are lost)")
            }
            Self::NotScanned { count, list } => {
                format!("NOT FULLY SCANNED: the text of {count} commit(s) cannot be checked for secrets: {list}")
            }
            Self::Secrets { count, list } => {
                format!("CONFIGURED SECRET: {count} place(s) match a secret set in uran: {list}")
            }
        }
    }
}

pub(crate) fn push_notes(notes: &[PushNote]) -> String {
    notes.iter().map(|n| format!("{}; ", n.text())).collect()
}

pub(crate) fn push(branch: &str, head: &str, project: &str, commits: Option<u64>) -> String {
    format!(
        "push {branch} ({head}) to {}: {} commits",
        one_line(project, 200),
        commits.map_or("?".into(), |n| n.to_string())
    )
}

/// bot 自己觸發的任務鏈超過上限
pub(crate) fn chain(item: &str, depth: i64, max: i64) -> String {
    format!("continue the agent chain on {item} (depth {depth} > {max}: triggered by the bot itself)")
}

/// 大 MR 的核准同時超過任務鏈的上限 (接在 [`crate::notices::large_mr_approval`] 後面)
pub(crate) fn also_chain(depth: i64, max: i64) -> String {
    format!("; also agent chain depth {depth} > {max} (triggered by the bot itself)")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 放得下時和送出的完全相同 (含連續的空行與行尾空白)；差一個字元就寫明只顯示多少
    #[test]
    fn bodies_are_shown_exactly_or_marked() {
        let head = "main wants to comment on g/p!3";
        let body = "a  \n\n\n    b\t\n";
        assert_eq!(comment("main", "g/p!3", "", body), format!("{head}: {body}"));
        let room = MAX_SUMMARY - head.len() - 80;
        let fits = "字".repeat(room);
        assert_eq!(comment("main", "g/p!3", "", &fits), format!("{head}: {fits}"));
        let long = comment("main", "g/p!3", "", &format!("{fits}尾"));
        assert_eq!(
            long,
            format!("{head} (ONLY the first {room} of {} characters): {fits}", room + 1)
        );
        assert!(long.chars().count() <= MAX_SUMMARY);
    }

    /// WebUI 解析的樣本就是這裡產生的文字；改了格式時以 `URAN_UPDATE_FIXTURES=1` 重新產生，再改前端的解析
    #[test]
    fn fixtures_match_the_web_parser() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let (mr, issue) = ("group/app!42", "group/sub/app#7");
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let ci = |n: usize| -> Vec<String> {
            let mut f = s(&[".gitlab-ci.yml", ".gitlab/build.yml", "other.gitlab-ci.yml"]);
            f.extend((0..n).map(|i| format!("ci/{i}-{}.gitlab-ci.yml", "x".repeat(40))));
            f
        };
        let scan_note = |scan: serde_json::Value| {
            crate::static_scan::StaticScan::take(&mut serde_json::json!({"static_scan": scan}), |_| None)
                .unwrap()
                .approval_note(MAX_SUMMARY)
        };
        let packages =
            |report: serde_json::Value, agpl: &str| crate::sca::sample(report, agpl).approval_note(MAX_SUMMARY);
        let related = |n: usize, untrusted: bool| crate::commands::daemon::related_sample(n, untrusted);
        let rows: Vec<(&str, &str, String)> = vec![
            (
                "tool scan",
                "main",
                held(
                    "main",
                    "push",
                    "it read text that looks like instructions (rule \"uran:overrides\": WebFetch, line 3, columns 1-30)",
                    "branch:\nfeature/x",
                ),
            ),
            (
                "tool scan",
                "main",
                held("main", "push", "in its main chat, it read content with WebFetch", "branch:\nfeature/x"),
            ),
            (
                "tool scan",
                "main",
                held("main", "comment", "it read content with mcp__docs__search", "body:\n第一行 (x): 二"),
            ),
            (
                "tool scan",
                "main",
                tool_scan("main", "comment", "rule \"我的 (公司) Email\": body, line 2, columns 5-18", "body:\n第一行 (x): 二\n第二行"),
            ),
            (
                "tool scan",
                "main",
                tool_scan(
                    "main",
                    "review",
                    "rule \"a\": comments.0.body, line 1, columns 1-4; rule \"b\\\"c\": body, line 1, columns 2-3; and 2 more",
                    &"字".repeat(4000),
                ),
            ),
            (
                "claim",
                "main",
                claim("main", 12, "修正登入 (急)", "it is not assigned to it"),
            ),
            (
                "claim",
                "main",
                claim("main", 12, "x): it is assigned", "the task is untrusted"),
            ),
            ("transfer", "main", transfer("main", 12, "修正登入", "reviewer")),
            (
                "gitlab clone",
                "main",
                clone_repo("main", "group/app", "gitlab/group/app"),
            ),
            (
                "gitlab comment",
                "main",
                comment("main", mr, "", "**結論**：可以合併\n\n- 測試通過\n- 沒有風險"),
            ),
            (
                "gitlab comment",
                "main",
                comment("main", mr, " at src/a.rs:12 (old)", "這行會溢位；reason: 沒有檢查"),
            ),
            (
                "gitlab comment",
                "main",
                comment("main", mr, " at \"src/a.rs:1: ok\":12", "真的留言\n\t縮排"),
            ),
            (
                "gitlab comment",
                "main",
                comment("main", mr, " in thread 6a9c1750b37d", "已修正 in thread ab: 看這裡"),
            ),
            ("comment", "main", comment("main", issue, "", "已修正")),
            ("comment", "main", comment("main", issue, "", &"長".repeat(3000))),
            (
                "gitlab comment",
                "main",
                request_changes("main", mr, "**要求修改**\n\n請補測試"),
            ),
            ("gitlab comment", "main", reviewed("main", mr, "看過了")),
            ("gitlab comment", "main", resolve_thread("main", true, "0af3", mr)),
            ("gitlab comment", "main", resolve_thread("main", false, "0af3", mr)),
            (
                "gitlab issue_update",
                "main",
                update(
                    "main",
                    issue,
                    &serde_json::json!({"project_id": 7, "iid": 7, "add_labels": ["bug"], "remove_labels": [], "state": "close"}),
                ),
            ),
            (
                "label",
                "main",
                update(
                    "main",
                    mr,
                    &serde_json::json!({"add_labels": ["type::bug", "後端"], "remove_labels": ["triage"]}),
                ),
            ),
            ("gitlab pipeline", "main", run_pipeline("main", mr, Some(50), sha, "alice")),
            ("gitlab pipeline", "main", run_pipeline("main", mr, None, sha, "")),
            (
                "gitlab mr_update",
                "main",
                reviewers("main", "group/app", 42, &s(&["alice", "bob"]), &[]),
            ),
            (
                "gitlab create_mr",
                "main",
                create_mr(
                    "main",
                    false,
                    "group/app",
                    "uran/fix",
                    Some("main"),
                    "修正登入",
                    "## 原因\n\n逾時沒有重試",
                ),
            ),
            (
                "gitlab create_mr",
                "main",
                create_mr(
                    "main",
                    false,
                    "group/app",
                    "uran/fix",
                    None,
                    "修正登入",
                    &"長".repeat(3000),
                ),
            ),
            (
                "github create_mr",
                "main",
                create_mr(
                    "main",
                    true,
                    "github:example-group/app",
                    "uran/fix",
                    None,
                    "修正登入",
                    "逾時沒有重試",
                ),
            ),
            (
                "github create_mr",
                "main",
                create_mr(
                    "main",
                    false,
                    "github:example-group/app",
                    "uran/fix",
                    Some("main"),
                    "修正登入",
                    "逾時沒有重試",
                ),
            ),
            (
                "gitlab create_mr",
                "main",
                create_mr(
                    "main",
                    false,
                    "group/app",
                    "uran/fix",
                    None,
                    "a; description: 假的",
                    "真的",
                ),
            ),
            ("review approve", "main", review("approve", "group/app", 42, sha)),
            (
                "gitlab merge",
                "main",
                merge(
                    "main",
                    "group/app",
                    42,
                    &serde_json::json!({"sha": sha, "source_branch": "fix/login", "target_branch": "main", "pipeline": "success",
                        "unresolved": 0, "unresolved_more": false, "approved": 2, "approvals_left": 0,
                        "remove_source_branch": true, "title": "修正登入逾時"}),
                    false,
                ),
            ),
            (
                "gitlab merge",
                "main",
                merge(
                    "main",
                    "group/app",
                    7,
                    &serde_json::json!({"sha": sha, "source_branch": "a;b(c)", "target_branch": "release/1.0", "pipeline": null,
                        "unresolved": 500, "unresolved_more": true, "approved": 0, "approvals_left": 1,
                        "remove_source_branch": false, "title": "x; pipeline: success; title: y"}),
                    true,
                ),
            ),
            ("review unapprove", "main", review("unapprove", "group/app", 42, sha)),
            ("read mr", "main", read_mr("main", "other/app", 9, 12)),
            (
                "forward",
                "main",
                forward("main", 5173, "web", "127.0.0.1:5173", "看畫面"),
            ),
            (
                "forward",
                "main",
                forward("main", 5173, "web", "https://app.localhost:1782", "看畫面"),
            ),
            (
                "package",
                "main",
                package("main", "npm", "@scope/pkg", "web", false, "需要; reason: 測試"),
            ),
            (
                "package",
                "main",
                package("main", "pypi", "requests", "web", true, "呼叫 API"),
            ),
            (
                "setting",
                "main",
                setting(
                    "main",
                    "gitlab.mr.max_changed_files",
                    &serde_json::json!(100),
                    &serde_json::json!(200),
                    Some("widens what the GitLab connector may read or post"),
                    None,
                    "有 150 個檔案; reason: 太多",
                ),
            ),
            (
                "setting",
                "main",
                setting(
                    "main",
                    "gitlab.comment_prefix",
                    &serde_json::json!("a\" to \"b; LOOSENS: x; reason: y"),
                    &serde_json::Value::Null,
                    None,
                    None,
                    "不需要前綴",
                ),
            ),
            (
                "setting",
                "main",
                setting(
                    "main",
                    "gitlab.projects",
                    &serde_json::json!([7, "group/app"]),
                    &serde_json::json!([]),
                    None,
                    None,
                    "整理",
                ),
            ),
            (
                "setting",
                "main",
                setting(
                    "main",
                    "gitlab.trigger_users",
                    &serde_json::json!(["alice"]),
                    &serde_json::json!(["alice", "bob"]),
                    Some("widens what the GitLab connector may read or post"),
                    Some(STOPS_GITLAB),
                    "bob 也要用",
                ),
            ),
            (
                "setting",
                "main",
                allow_domain("main", "docs.example.com", "web", false, "查文件"),
            ),
            (
                "setting",
                "main",
                allow_domain("main", "docs.example.com", "web", true, "查文件"),
            ),
            (
                "component",
                "main",
                component("main", "node@26", "web", "專案需要 Node 26"),
            ),
            ("learn", "main", learn("main", 15, "相依有 300 個套件; reason: 逐一申請太慢")),
            (
                "lesson",
                "main",
                lesson("main", "修改前先重讀檔案", "同一個檔案改了 4 次都失敗: 其他程式也在改", None),
            ),
            (
                "lesson",
                "main",
                lesson("main", "先用 Glob: 縮小範圍; reason: 假的", "一次搜尋回傳 80 KB", Some(4321)),
            ),
            (
                "tidy lessons",
                "main",
                tidy_lessons("main", 5, 6, 2, "合併重複的; 留下的 1 則只和目前的任務有關"),
            ),
            ("tidy lessons", "main", tidy_lessons("main", 1, 1, 0, "新增一條")),
            ("ask", "main", ask("main", "要刪掉舊的 API 嗎？\n1. 刪掉\n2. 保留")),
            ("reply", "main", reply("main", mr, "\n第一行\n第二行")),
            (
                "push ci",
                "main",
                crate::commands::daemon::ci_push_summary(
                    MAX_SUMMARY,
                    "uran/fix",
                    sha,
                    "group/app",
                    Some(3),
                    &ci(0),
                    &[],
                    Some("compared with the merge base with the default branch, 0123456789ab"),
                ),
            ),
            (
                "push ci",
                "main",
                crate::commands::daemon::ci_push_summary(
                    400,
                    "uran/fix",
                    sha,
                    "group/app",
                    Some(1),
                    &ci(30),
                    &[],
                    None,
                ),
            ),
            (
                "push ci",
                "main",
                push_notes(&[
                    PushNote::Large { mb: 120 },
                    PushNote::OthersMr {
                        path: "group/app",
                        iid: 42,
                        author: "alice",
                    },
                    PushNote::Force { old: sha },
                ]) + &push("fix", sha, "group/app", Some(3)),
            ),
            (
                "push ci",
                "main",
                push_notes(&[PushNote::Initial, PushNote::ExistingBranch { branch: "fix" }])
                    + &push("fix", sha, "group/app", None),
            ),
            (
                "push ci",
                "main",
                push_notes(&[
                    PushNote::Force { old: sha },
                    PushNote::NotScanned {
                        count: 3,
                        list: "0123456789ab (not UTF-8), ba9876543210 (unreadable header), … and 1 more".into(),
                    },
                ]) + &push("fix", sha, "group/app", Some(3)),
            ),
            (
                "push ci",
                "main",
                push_notes(&[PushNote::Secrets {
                    count: 5,
                    list: "\"src/a b.rs\":12 (final changes), \"x\\\"; y\":3 in commit 0123456789ab, message or author in commit \
                           0123456789ab, (a path that contains a secret) in merge commit ba9876543210, … and 1 more"
                        .into(),
                }]) + &push("fix", sha, "group/app", Some(3)),
            ),
            (
                "push ci",
                "main",
                scan_note(serde_json::json!({
                    "counts": {"exfil": 1, "supply": 1, "secret": 2, "eval": 1}, "tests": {"sql": 3}, "unscanned": 1,
                    "skipped": [{"file": "lib/lodash.js", "why": "x"}], "skipped_total": 2,
                    "hits": [{"cat": "exfil", "file": "src/a.ts", "line": 4, "test": false},
                             {"cat": "supply", "file": "package.json", "line": 7, "test": false},
                             {"cat": "secret", "file": "a\"; b (eval).ts", "line": 12, "test": false},
                             {"cat": "sql", "file": "tests/a.ts", "line": 3, "test": true}],
                })) + &push("fix", sha, "group/app", Some(3)),
            ),
            (
                "push ci",
                "main",
                push_notes(&[PushNote::Force { old: sha }])
                    + &scan_note(serde_json::json!({"counts": {}, "tests": {}, "unscanned": 0, "skipped": [], "skipped_total": 0, "hits": []}))
                    + &push("clean", sha, "group/app", Some(3)),
            ),
            (
                "push ci",
                "main",
                scan_note(serde_json::json!({"error": "timed out after 30 s"})) + &push("slow", sha, "group/app", Some(3)),
            ),
            (
                "push ci",
                "main",
                packages(
                    serde_json::json!({"data_hours": {"npm": 100}, "changed": 9, "omitted": 0, "existing_vulnerable": 2,
                        "files": [{"path": "web/yarn.lock", "error": "too large"},
                            {"path": "a, b.lock", "manifest_mismatch": ["x", "y"], "registries": ["https://evil.example/x"]}],
                        "packages": [
                            {"ecosystem": "npm", "name": "@a/b", "version": "1.0.0", "from": "0.9.0", "via": "app", "license": "AGPL-3.0-only",
                                "license_class": "agpl", "license_from": "MIT", "dev": true, "fresh": true, "age_days": 1, "scripts": ["install: x"]},
                            {"ecosystem": "npm", "name": "axios", "version": "1.14.1", "license_class": "unknown", "missing": true, "integrity": "changed",
                                "vulns": [{"id": "MAL-2026-1", "malware": true, "severity": "unknown"},
                                    {"id": "GHSA-1", "malware": false, "severity": "critical"}]},
                            {"ecosystem": "PyPI", "name": "z", "version": "2", "license": "Weird (x)", "license_class": "unknown", "integrity": "registry",
                                "source": "https://evil.example/z", "vulns": [{"id": "PYSEC-1", "malware": false, "severity": "low"}, {"id": "PYSEC-2", "malware": false, "severity": "?"}]},
                            {"ecosystem": "npm", "name": "p", "version": "1", "license_class": "unknown", "unchecked": "failed"},
                            {"ecosystem": "npm", "name": "@corp/q", "version": "1", "license_class": "unknown", "unchecked": "private",
                                "vulns": [{"id": "GHSA-2", "malware": false, "severity": "high"}]}
                        ]}),
                    "ask",
                ) + &push("deps", sha, "group/app", Some(2)),
            ),
            (
                "push ci",
                "main",
                packages(serde_json::json!({"error": "the service (cressida) timed out"}), "warn")
                    + &scan_note(serde_json::json!({"counts": {}, "tests": {}, "unscanned": 0, "skipped": [], "skipped_total": 0, "hits": []}))
                    + &push("deps", sha, "group/app", Some(1)),
            ),
            (
                "push ci",
                "main",
                packages(
                    serde_json::json!({"data_hours": {"npm": 1}, "changed": 12, "omitted": 0, "existing_vulnerable": 0, "files": [],
                        "packages": (0..12).map(|i| serde_json::json!({"ecosystem": "npm", "name": format!("p{i}"), "version": "1",
                            "license": "MIT", "license_class": "ok", "scripts": ["install: x"]})).collect::<Vec<_>>()}),
                    "warn",
                ) + &push("deps", sha, "group/app", Some(1)),
            ),
            (
                "flow",
                "main",
                start_flow("main", "標準開發", 3, &["planner", "dev", "reviewer"], "改動跨三個檔案", "登入逾時改成 30 分鐘"),
            ),
            (
                "flow",
                "main",
                start_flow(
                    "main",
                    "a \"b\" (1 steps by x); reason: y",
                    30,
                    &["dev"],
                    "x; reason: y",
                    "first\n\nmain asks to start the flow \"c\" (1 steps by d); reason: e\nlast",
                ),
            ),
            (
                "edit flow",
                "planner",
                edit_flow(
                    "planner",
                    FlowTarget::Run(5),
                    "標準開發",
                    &["adds the agent ops".into(), "changes your step \"a; reason: b\"".into()],
                    "要先部署到測試環境",
                    &["added step \"部署\" by ops:\n> 部署到測試環境\n> reason: x".into(), "connected \"實作\" → \"部署\"".into()],
                ),
            ),
            (
                "edit flow",
                "main",
                edit_flow("main", FlowTarget::New, "a \"b\"; LOOSENS: c", &["adds a flow".into()], "x; reason: y", &["added step \"A\" by you".into()]),
            ),
            (
                "edit flow",
                "main",
                edit_flow(
                    "main",
                    FlowTarget::New,
                    "計畫、實作、審查",
                    &["adds a flow".into(), "comes from a look back at your chats".into()],
                    "你常要求先計畫、再實作與審查",
                    &[
                        "added step \"寫計畫\" by planner:\n> 寫計畫\n> seen in chat x \"假的\"".into(),
                        "added step \"確認計畫\" by you".into(),
                        "added step \"實作\" by dev:\n> 照計畫實作".into(),
                        "connected \"寫計畫\" → \"確認計畫\"".into(),
                        "connected \"確認計畫\" → \"實作\" when you agree".into(),
                        "connected \"確認計畫\" → \"寫計畫\" when you send it back".into(),
                        "connected \"實作\" → the end".into(),
                        "starts at \"寫計畫\"".into(),
                        "runs each step up to 3 times".into(),
                    ],
                ) + &seen(
                    [
                        ("0f8fad5b-d9cb-469f-a165-70867728950e", "登入逾時"),
                        ("7c9e6679-7425-40de-944b-e07fc1f90ae7", "匯出 \"CSV\""),
                        ("16fd2706-8baf-433b-82eb-8c7fada847da", "通知設定"),
                    ]
                    .into_iter(),
                ),
            ),
            ("related mrs", "main", related(1, false)),
            ("related mrs", "main", related(3, true)),
            (
                "review large MR",
                "uran",
                crate::notices::large_mr_approval("group/app", 42, "350", 200, sha),
            ),
            (
                "review large MR",
                "uran",
                crate::notices::large_mr_approval("group/app", 42, "1000+", 200, sha) + &also_chain(4, 3),
            ),
            ("continue agent chain", "uran", chain(issue, 4, 3)),
        ];
        let rows: Vec<serde_json::Value> = rows
            .into_iter()
            .map(|(action, agent, summary)| serde_json::json!({"action": action, "agent": agent, "summary": summary}))
            .collect();
        let text = serde_json::to_string_pretty(&rows).unwrap() + "\n";
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../moons/titania/web/tests/fixtures/approvals.json");
        if std::env::var_os("URAN_UPDATE_FIXTURES").is_some() {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &text).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }
}

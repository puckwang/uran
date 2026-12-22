//! 使用者開始的任務回合 (WebUI 任務面板的「開始」、對話接手任務)：在 Agent 的 Environment 的容器內以 `claude -p`
//! 執行，收尾 (回合結束時任務還是這個 Agent claim 中的標為 failed)。
//!
//! 任務只由使用者指派或 Agent 在 session 中 claim；core 不自動開始任務 (GitLab 的觸發只建立任務)。
//! 每次執行記在 `auto_runs` (開始、結束、結果)；提示只含任務 id 與類型，agent 照常經 miranda 使用 tools

use std::io::BufReader;

use super::Context;
use super::daemon::{Env, LogWriter};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::sanitize;
use crate::tasks::{Status, Store, Task};
use crate::time;

/// 每次執行的開始與結束 (`uran logs tasks`)
pub const LOG_FILE: &str = "state/task-runs.log";
/// daemon 收尾的間隔
pub const TICK: std::time::Duration = std::time::Duration::from_secs(10);
/// agent 的一行輸出寫進 log 的上限
const MAX_LINE: usize = 64 * 1024;
/// 舊版 Auto 的不受信任任務核准 (已核准的仍可用來開始；新的由使用者在 WebUI 確認)
pub const UNTRUSTED_ACTION: &str = "auto untrusted";

/// 給 agent 的提示 (接在對話的標記之後)：只含 agent 名稱、任務 id、類型與時間 (不含任何外部文字)。
pub(super) fn prompt(agent: &str, id: i64, kind: &str, minutes: u64) -> String {
    let what = match kind {
        "mr" => "GitLab merge request",
        "issue" => "GitLab issue",
        _ => "task added by the user",
    };
    let how = if matches!(kind, "mr" | "issue") {
        "Use the uran MCP tools: checkout {\"id\": ID}, read CONTEXT.md and do what the trusted request asks, following \
         the managed rules. If list_tasks shows a `body` for the task, it is the user's own note: follow it too. Reply on GitLab with comment."
            .replace("ID", &id.to_string())
    } else {
        "Read the task body (list_tasks shows it in `body`) and do what it asks, following the managed rules."
            .to_string()
    };
    format!(
        "The user started task {id} ({what}) in the uran Task List for you ({agent}); it is already claimed by you. \
         Work only on this task; do not claim other tasks. If list_tasks shows `questions` for task {id}, they are \
         your earlier ask_human questions with the user's answers: use them. {how} \
         If an action needs the user's approval, request it and wait for it. \
         If you cannot go on without the user's answer, call ask_human {{\"id\": {id}, \"question\": …}} and end the \
         turn (the task is queued for you again with the answer); if only a person can do it, call \
         request_human_takeover {{\"id\": {id}, \"reason\": …}} instead of complete_task. Otherwise finish with complete_task {{\"id\": {id}, \"status\": \"done\" or \"failed\", \"result\": a short summary}}. \
         You have {minutes} minutes."
    )
}

/// 任務的類型 ：GitLab 的 `mr`、`issue`，手動新增的 `task`；其他 (repo) 為 `None`
pub fn task_kind(t: &Task) -> Option<&str> {
    match t.ext.as_ref() {
        None => Some("task"),
        Some(e) if matches!(e.kind.as_str(), "mr" | "issue") => Some(e.kind.as_str()),
        Some(_) => None,
    }
}

/// 使用者指定的 MR、Issue 還在向 GitLab 確認 (保留中，daemon 確認後自動放行)
pub const CHECKING_ITEM: &str = "held (checking the item on GitLab; it starts after the check)";

/// 等待中的任務在等什麼 (總覽的看板)。`gitlab`：oberon 已連線 (GitLab 任務要它才能 checkout、留言)
pub fn waiting_reason(store: &Store, t: &Task, gitlab: bool) -> String {
    if t.held && t.is_unresolved_item() {
        return CHECKING_ITEM.into();
    }
    if t.held {
        // ask_human 的任務也是保留中：等的是使用者的回答，不是核准
        let asked = store
            .questions(t.id)
            .is_ok_and(|qs| qs.iter().any(|q| q.answer.is_none()));
        return if asked {
            "held (waiting for the user's answer: uran task questions)".into()
        } else {
            "held (waiting for the user's approval)".into()
        };
    }
    if t.ext.is_some() && !gitlab {
        return "the GitLab connector (oberon) is not connected".into();
    }
    let untrusted = if t.untrusted { "untrusted; " } else { "" };
    match t.assignee.as_deref() {
        Some(a) => format!("{untrusted}assigned to {a}: start it, or tell {a} to take it in a chat"),
        None => format!("{untrusted}not assigned: assign it to an agent, or tell an agent to take it in a chat"),
    }
}

/// 不受信任的任務的核准：已核准且內容沒變的核准 id
pub(super) fn untrusted_approval(store: &Store, t: &Task) -> Option<i64> {
    let ap = store.latest_approval(t.id, UNTRUSTED_ACTION).ok().flatten()?;
    (ap.status == "approved").then_some(ap.id)
}

/// 執行中的任務回合 要不要因任務而停：任務已取消、被轉移或交給別人 (不再是這個 agent claim 中)。
/// 完成 (done、failed) 的讓 agent 自己結束；`ask_human` 後保留給自己的也讓它結束 (提示要它結束 session)
pub(super) fn task_reason(t: Option<&Task>, agent: &str) -> Option<String> {
    let Some(t) = t else {
        return Some("task: the task no longer exists".into());
    };
    match t.status {
        Status::Done | Status::Failed => None,
        Status::Claimed if t.claimed_by.as_deref() == Some(agent) => None,
        Status::Queued if t.held && t.assignee.as_deref() == Some(agent) => None,
        Status::Cancelled => Some("task: the task was cancelled".into()),
        _ => Some(format!("task: the task is no longer claimed by {agent}")),
    }
}

/// 執行中的任務回合：回合的程序在對話的執行環境 ([`super::chat`])，這裡只收尾任務
pub(super) struct Run {
    pub agent: String,
    pub task: i64,
    pub run_id: i64,
    pub chat: String,
    pub turn: i64,
    /// 已取走的回合結果：讀不到任務時留到下一輪
    pub outcome: Option<super::chat::Outcome>,
}

/// 開始的任務：交給 daemon 的收尾 thread (下一輪取走)
static ADOPT: std::sync::Mutex<Vec<Run>> = std::sync::Mutex::new(Vec::new());

pub(super) fn adopt(run: Run) {
    ADOPT.lock().unwrap_or_else(|e| e.into_inner()).push(run);
}

/// daemon 啟動時 (其他 thread 啟動前，見 `daemon::run`)：上一個 daemon 留下、未結束的執行結束紀錄，
/// 任務仍由那個 Agent claim 中的標為 failed (不在無人看著時重跑)。容器內的 session 由 [`super::chat::recover`] 停止
pub(super) fn recover(store: &Store, env: &Env) -> Result<()> {
    for r in store.auto_runs(true, 1000)? {
        let reason = "task: the core daemon restarted";
        store.auto_run_end(r.run_id, reason)?;
        fail_task(store, env, &r.agent, r.task_id, reason);
    }
    Ok(())
}

/// daemon 端：執行中的任務回合
#[derive(Default)]
pub struct Runner {
    runs: Vec<Run>,
}

impl Runner {
    /// daemon 的 thread：每 [`TICK`] 收尾一次
    pub fn serve(ctx: &Context, env: &Env) -> ! {
        let mut runner = Runner::default();
        if let Err(e) = super::daemon::auto_log_to(&ctx.path(LOG_FILE)) {
            dlog!("task: {}", sanitize::terminal_safe(&e.0));
        }
        loop {
            match Store::open(&ctx.home) {
                Ok(s) => runner.reap(&s, env),
                Err(e) => dlog!("task: {}", sanitize::terminal_safe(&e.0)),
            }
            std::thread::sleep(TICK);
        }
    }

    /// 結束的、被關掉的、任務被拿走的：收尾 (任務還是這個 agent claim 中的標為 failed)。逾時由對話的執行環境停止
    fn reap(&mut self, store: &Store, env: &Env) {
        let adopted: Vec<Run> = std::mem::take(&mut *ADOPT.lock().unwrap_or_else(|e| e.into_inner()));
        for r in &adopted {
            super::daemon::notify_claimed_state(store, env, r.task);
        }
        self.runs.extend(adopted);
        let mut keep = Vec::new();
        for mut run in std::mem::take(&mut self.runs) {
            run.outcome = run
                .outcome
                .take()
                .or_else(|| super::chat::take_outcome(&run.chat, run.turn));
            let reason = match run.outcome.clone() {
                Some(o) => match (o.stopped, o.error) {
                    (_, Some(e)) => format!("task: {e}"),
                    (Some(s), None) => format!("task: {s}"),
                    (None, None) => "task: the agent finished".to_string(),
                },
                None if super::chat::running(&run.chat) => {
                    // 讀不到任務時這輪不判斷 (資料庫暫時忙碌)
                    if let Ok(t) = store.get(run.task)
                        && let Some(why) = task_reason(t.as_ref(), &run.agent)
                    {
                        super::chat::stop(&run.chat, Some(why.trim_start_matches("task: ")));
                    }
                    keep.push(run);
                    continue;
                }
                None => "task: lost the agent process".to_string(),
            };
            // 結果：agent 完成的 (done、failed 與它寫的結果)，否則為上面的原因 (任務標為 failed)
            let result = match store.get(run.task) {
                Ok(Some(t)) if matches!(t.status, Status::Done | Status::Failed) => {
                    format!("{}: {}", t.status.as_str(), t.result.unwrap_or_default())
                }
                Ok(Some(t)) if t.status == Status::Claimed && t.claimed_by.as_deref() == Some(run.agent.as_str()) => {
                    fail_task(
                        store,
                        env,
                        &run.agent,
                        run.task,
                        &format!("{reason} without completing the task"),
                    );
                    format!("failed: {reason} without completing the task")
                }
                Ok(Some(t)) => format!("{}: {reason}", t.status.as_str()),
                Ok(None) => reason.clone(),
                // 資料庫暫時忙碌：下一輪再收尾 (不留下 claimed 的任務)
                Err(e) => {
                    dlog!("task {}: {}", run.task, sanitize::terminal_safe(&e.0));
                    keep.push(run);
                    continue;
                }
            };
            let _ = store.auto_run_end(run.run_id, &result);
            super::web_chats::notify_pause(store, &run.agent);
            log_line(&format!("[{} #{}] finished: {result}", run.agent, run.task));
            dlog!(
                "task: {} finished task {} ({})",
                run.agent,
                run.task,
                sanitize::terminal_safe(&result)
            );
        }
        self.runs = keep;
    }
}

/// 任務還是這個 agent claim 中的：標為 failed 並通知 GitLab
fn fail_task(store: &Store, env: &Env, agent: &str, id: i64, reason: &str) {
    if store.complete(id, agent, Status::Failed, reason).is_ok() {
        super::daemon::notify_failed_state(store, env, id);
    }
}

/// Agent 的 Environment 容器有載入 `ANTHROPIC_API_KEY` (`docs/tasks.md`「條款」：多人可觸發的 GitLab 任務只以 API key 執行)。
/// 無法確認 (容器沒在執行、引擎不可用) 時為否 (fail closed)
pub(super) fn key_loaded(ctx: &Context, cfg: &Config, agent: &str) -> bool {
    let (Some(a), Ok(e)) = (cfg.agents.get(agent), ctx.engine()) else {
        return false;
    };
    let mut cmd = e.cli();
    cmd.args(["exec", &crate::agents::container(&a.environment)])
        .args(crate::terms::KEY_PROBE);
    crate::terms::key_probe_ok(
        crate::process::capture(&mut cmd, None, std::time::Duration::from_secs(10), 16).as_deref(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn start_turn_in(
    ctx: &Context,
    cfg: &Config,
    store: &Store,
    agent: &str,
    task: &Task,
    kind: &str,
    sid: &str,
    run_id: i64,
    chat: Option<&str>,
) -> Result<Run> {
    let a = cfg
        .agents
        .get(agent)
        .ok_or_else(|| Error::new(format!("no agent {agent}")))?;
    let chat = match chat {
        Some(id) => {
            store.chat_set_task(id, task.id)?;
            store.chat(id)?.ok_or_else(|| Error::new("no such chat"))?
        }
        None => store.chat_create(
            &super::chat::new_uuid()?,
            agent,
            &a.environment,
            "web",
            Some(task.id),
            &super::chat::masked_title(&task.title),
        )?,
    };
    store.auto_run_chat(run_id, &chat.id)?;
    log_line(&format!("[{agent} #{}] started (chat {})", task.id, chat.id));
    super::chat::begin(
        ctx,
        cfg,
        super::chat::Spec {
            chat: &chat,
            session: sid.to_string(),
            kind: super::agent::SessionKind::Auto,
            web: true,
            user_text: None,
            prompt: prompt(agent, task.id, kind, u64::from(cfg.web.chat_minutes)),
            task: Some(task.id),
            // 接續的對話曾經處理過不受信任的任務時，受信任的任務也當不受信任 (上下文已被污染)
            untrusted: task.untrusted || chat.untrusted,
            from: None,
            notice: None,
        },
    )?;
    Ok(Run {
        agent: agent.to_string(),
        task: task.id,
        run_id,
        chat: chat.id.clone(),
        turn: chat.turn + 1,
        outcome: None,
    })
}

/// `uran logs tasks`：每次執行的開始與結束 (agent 的輸出在對話裡)
fn log_line(s: &str) {
    use std::io::Write;
    let line = format!("{} {}\n", time::rfc3339(time::now_ms()), sanitize::terminal_safe(s));
    let _ = LogWriter::auto().write_all(line.as_bytes());
}

/// agent 的輸出逐行加上時間與前綴、清除控制字元後寫入 (一行一次寫入，不與其他 agent 交錯)。
/// 超過 [`MAX_LINE`] 的行截斷並繼續讀 (不停止讀取：pipe 塞住或關閉會讓 agent 卡住或結束)。
pub(super) fn copy_lines<R: std::io::Read, W: std::io::Write>(r: R, tag: &str, mut w: W) {
    copy_lines_at(r, tag, &mut w, &|| time::rfc3339(time::now_ms()));
}

fn copy_lines_at<R: std::io::Read, W: std::io::Write>(r: R, tag: &str, w: &mut W, now: &dyn Fn() -> String) {
    use std::io::{BufRead, Read};
    let mut reader = BufReader::new(r);
    loop {
        let (mut line, mut cut, mut eof) = (Vec::new(), false, false);
        // 一次最多讀 MAX_LINE + 1；沒遇到換行就丟掉其餘部分直到換行 (讀取錯誤視同結束)
        loop {
            let mut part = Vec::new();
            let n = Read::take(&mut reader, (MAX_LINE + 1) as u64)
                .read_until(b'\n', &mut part)
                .unwrap_or(0);
            if n == 0 {
                eof = true;
                break;
            }
            let done = part.last() == Some(&b'\n');
            if done {
                part.pop();
            }
            let room = MAX_LINE.saturating_sub(line.len());
            cut |= part.len() > room;
            line.extend_from_slice(&part[..part.len().min(room)]);
            if done {
                break;
            }
        }
        if eof && line.is_empty() && !cut {
            return;
        }
        let text = sanitize::terminal_safe(&String::from_utf8_lossy(&line));
        let mark = if cut { " … (truncated)" } else { "" };
        if w.write_all(format!("{} {tag}{}{mark}\n", now(), text.trim_end()).as_bytes())
            .is_err()
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_sessions_stop_when_the_task_is_taken_away() {
        let mut t = task(1, Some("mr"), 7, "g/p");
        t.status = Status::Claimed;
        t.claimed_by = Some("main".into());
        assert_eq!(task_reason(Some(&t), "main"), None);
        // 大小寫變形、前綴相同的名稱都不是同一個 agent
        for other in ["Main", "main2", "mai"] {
            assert!(task_reason(Some(&t), other).is_some(), "{other}");
        }
        let mut cancelled = t.clone();
        cancelled.status = Status::Cancelled;
        assert_eq!(
            task_reason(Some(&cancelled), "main").as_deref(),
            Some("task: the task was cancelled")
        );
        let mut moved = t.clone();
        moved.claimed_by = Some("other".into());
        assert!(task_reason(Some(&moved), "main").is_some(), "claimed by another agent");
        // 轉移：回到 queued 並指定給對方
        let mut transferred = t.clone();
        (transferred.status, transferred.claimed_by, transferred.assignee) =
            (Status::Queued, None, Some("other".into()));
        assert!(task_reason(Some(&transferred), "main").is_some());
        // ask_human：保留並指定給自己 (提示要它結束 session)
        let mut asked = transferred.clone();
        (asked.held, asked.assignee) = (true, Some("main".into()));
        assert_eq!(task_reason(Some(&asked), "main"), None);
        asked.held = false;
        assert!(
            task_reason(Some(&asked), "main").is_some(),
            "queued again without a hold"
        );
        for done in [Status::Done, Status::Failed] {
            let mut d = t.clone();
            d.status = done;
            assert_eq!(task_reason(Some(&d), "main"), None);
        }
        assert!(task_reason(None, "main").is_some());
    }

    fn task(id: i64, kind: Option<&str>, project: u64, path: &str) -> Task {
        Task {
            id,
            title: "t".into(),
            body: String::new(),
            source: "gitlab".into(),
            status: Status::Queued,
            claimed_by: None,
            created: String::new(),
            updated: String::new(),
            result: None,
            untrusted: false,
            ext: kind.map(|k| crate::tasks::External {
                kind: k.into(),
                project_id: project,
                iid: 1,
                note_id: None,
                author: "alice".into(),
                web_url: String::new(),
                path: path.into(),
                creator: "alice".into(),
            }),
            held: false,
            assignee: None,
            chat_id: None,
            parent_task: None,
        }
    }

    /// 條款風險 (繞過)：OAuth 多人暫停、觸發者不在名單的取消、API key 多人時容器沒有 key 暫停
    fn chat_for(task: i64) -> crate::tasks::chats::Chat {
        crate::tasks::chats::Chat {
            id: "0f8fad5b-d9cb-469f-a165-70867728950e".into(),
            agent: "main".into(),
            environment: "default".into(),
            origin: "auto".into(),
            state: crate::tasks::chats::State::Running,
            task_id: Some(task),
            title: String::new(),
            turn: 1,
            session_started: false,
            seq: 0,
            bytes: 0,
            created_ms: 0,
            updated_ms: 0,
            untrusted: false,
            parent: None,
            report: None,
            review_pending: false,
            plan: None,
            model: None,
            turn_model: None,
            turn_effort: None,
            depth: 0,
        }
    }

    /// LSP plugin 接在 --settings 之後；untrusted 任務不載入 C#；設定不合法時都不載入；Auto 的回合沒有權限詢問
    #[test]
    fn auto_lsp_plugins_skip_repo_code_for_untrusted() {
        let mut cfg = Config::default();
        cfg.agent.lsp = vec!["csharp".into(), "python".into()];
        let args = |lsp: &[&str], plugins: &[String], model: Option<&str>| -> Vec<String> {
            super::super::chat::turn_args(&chat_for(1), "0123456789abcdef", 1, false, "p", lsp, plugins, model)
                .iter()
                .map(|a| a.to_str().unwrap().to_string())
                .collect()
        };
        let run = |untrusted: bool, cfg: &Config| args(&cfg.agent.lsp_languages(!untrusted), &[], None);
        let trusted = run(false, &cfg);
        assert_eq!(&trusted[5..7], ["--settings", "/etc/uran/agents/main/session.json"]);
        assert_eq!(
            &trusted[7..11],
            [
                "--plugin-dir",
                "/opt/uran/lsp/python",
                "--plugin-dir",
                "/opt/uran/lsp/csharp"
            ]
        );
        assert!(!trusted.iter().any(|a| a == "--permission-prompt-tool"));
        let untrusted = run(true, &cfg);
        assert_eq!(&untrusted[7..9], ["--plugin-dir", "/opt/uran/lsp/python"]);
        assert!(!untrusted.iter().any(|a| a.contains("csharp")));
        // 使用者加入的 plugin 接在 LSP 之後
        let with = args(&[], &["review".into()], None);
        assert_eq!(&with[7..9], ["--plugin-dir", "/etc/uran/plugins/review"]);
        // Agent 的模型：-p 之前帶 --model
        let m = args(&[], &[], Some("opus"));
        let i = m.iter().position(|a| a == "--model").unwrap();
        assert_eq!(m[i + 1], "opus");
        assert!(i < m.iter().position(|a| a == "-p").unwrap());
        for bad in [
            vec!["CSharp".to_string()],
            vec!["csharp".into(), "csharp".into()],
            vec!["../csharp".into()],
        ] {
            cfg.agent.lsp = bad;
            assert!(!run(false, &cfg).iter().any(|a| a == "--plugin-dir"));
        }
    }

    #[test]
    fn output_lines_are_prefixed_and_cleaned() {
        let mut out = Vec::new();
        copy_lines_at(&b"ok\n\x1b[2Jbad\r\npartial"[..], "P ", &mut out, &|| "T".into());
        assert_eq!(String::from_utf8(out).unwrap(), "T P ok\nT P ?[2Jbad?\nT P partial\n");
    }

    #[test]
    fn long_lines_are_truncated_and_reading_continues() {
        let mut input = vec![b'a'; MAX_LINE];
        input.extend_from_slice(b"\n");
        input.extend(vec![b'b'; MAX_LINE + 1]);
        input.extend(vec![b'c'; 3 * MAX_LINE]);
        input.extend_from_slice(b"\nnext\n");
        let mut out = Vec::new();
        copy_lines_at(&input[..], "", &mut out, &|| "T".into());
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{}", lines.iter().map(|l| l.len()).sum::<usize>());
        // 剛好 MAX_LINE：不截斷
        assert_eq!(lines[0], format!("T {}", "a".repeat(MAX_LINE)));
        // MAX_LINE + 1 以上：截斷到 MAX_LINE 並標示，之後的行照常
        assert_eq!(lines[1], format!("T {} … (truncated)", "b".repeat(MAX_LINE)));
        assert_eq!(lines[2], "T next");
    }

    /// 回合結束時讀不到任務 (資料庫忙碌)：留到下一輪收尾，結果不遺失，任務不會一直是 claimed
    #[test]
    fn ended_runs_wait_for_the_database() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Store::open_at(&tmp.path().join("tasks.db"), None).unwrap();
        let id = s.add("t", "", "user").unwrap();
        s.claim(id, "main").unwrap();
        let run_id = s.auto_run_start_by("main", id, "sid", true).unwrap();
        let mut runner = Runner {
            runs: vec![Run {
                agent: "main".into(),
                task: id,
                run_id,
                chat: "0f8fad5b-d9cb-469f-a165-70867728950f".into(),
                turn: 1,
                outcome: Some(super::super::chat::Outcome {
                    stopped: None,
                    error: Some("the agent reported an error: usage limit reached".into()),
                }),
            }],
        };
        let sql = |q: &str| s.conn_for_tests().execute_batch(q).unwrap();
        sql("PRAGMA legacy_alter_table = ON; ALTER TABLE tasks RENAME TO away;");
        runner.reap(&s, &Env::default());
        assert_eq!(runner.runs.len(), 1);
        sql("ALTER TABLE away RENAME TO tasks;");
        assert_eq!(s.auto_runs(true, 10).unwrap().len(), 1, "still open");
        runner.reap(&s, &Env::default());
        assert!(runner.runs.is_empty());
        let t = s.get(id).unwrap().unwrap();
        assert_eq!(t.status, Status::Failed);
        assert!(t.result.unwrap().contains("usage limit reached"));
        assert!(s.auto_runs(true, 10).unwrap().is_empty());
    }
}

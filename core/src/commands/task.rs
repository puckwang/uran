//! `uran task add|list|show|cancel|requeue`、`uran approval`、`uran repo list|remove`：使用者管理 Task List
//! (與 daemon 共用 [`Store`]，daemon 不必在執行)。

use std::io::{IsTerminal, Read};
use std::path::Path;

use super::Context;
use crate::cli::{ApprovalCmd, RepoCmd, TaskCmd};
use crate::error::{Error, Result};
use crate::sanitize;
use crate::tasks::{MAX_BODY, Store, Task};

use sanitize::terminal_safe;

fn read_body(file: Option<&Path>) -> Result<String> {
    let mut buf = Vec::new();
    let limit = MAX_BODY as u64 + 1;
    match file {
        Some(p) => {
            std::fs::File::open(p)
                .and_then(|f| f.take(limit).read_to_end(&mut buf))
                .map_err(|e| Error::io(p.display(), e))?;
        }
        None if !std::io::stdin().is_terminal() => {
            std::io::stdin()
                .lock()
                .take(limit)
                .read_to_end(&mut buf)
                .map_err(|e| Error::io("stdin", e))?;
        }
        None => {}
    }
    if buf.len() > MAX_BODY {
        return Err(Error::new(format!("body is larger than {MAX_BODY} bytes")));
    }
    String::from_utf8(buf).map_err(|_| Error::new("body must be UTF-8"))
}

/// 給人看的時間 (主機時區加相對時間)；讀不懂的原樣清除控制字元後輸出
fn when(clock: &crate::time::Clock, rfc3339: &str) -> String {
    crate::time::parse_rfc3339(rfc3339).map_or_else(|| terminal_safe(rfc3339), |ms| clock.at(ms))
}

/// 多行文字：每行清除後縮排
fn indent(s: &str) -> String {
    s.lines().map(terminal_safe).collect::<Vec<_>>().join("\n  ")
}

fn line(t: &Task, clock: &crate::time::Clock, asked: bool) -> String {
    format!(
        "{:>5}  {:<9}  {:<8}  {:<12}  {:<34}  {}",
        t.id,
        // 保留中：等待回答 (uran task questions) 或使用者確認 (例如大 MR：uran approval list)
        match (t.held, asked) {
            (true, true) => "question",
            (true, false) => "approval",
            _ => t.status.as_str(),
        },
        // 外部來源 (不可信) 的任務加上 `!`
        format!("{}{}", terminal_safe(&t.source), if t.untrusted { "!" } else { "" }),
        terminal_safe(t.claimed_by.as_deref().unwrap_or("-")),
        when(clock, &t.updated),
        terminal_safe(&t.title)
    )
}

/// `uran task show` 最多列出的事件
const SHOW_EVENTS: usize = 100;

/// `uran task show`：事件以外的部分 (內容可能來自外部：逐行清除控制字元)
fn details(t: &Task, clock: &crate::time::Clock) -> String {
    let mut out = format!(
        "task {}  {}{}\n  title    {}\n  source   {}{}\n",
        t.id,
        t.status.as_str(),
        if t.held { " (held)" } else { "" },
        terminal_safe(&t.title),
        terminal_safe(&t.source),
        if t.untrusted { " (untrusted)" } else { "" },
    );
    let mut row = |name: &str, v: &str| out.push_str(&format!("  {name:<8} {}\n", terminal_safe(v)));
    if let Some(e) = &t.ext {
        row("gitlab", if e.web_url.len() > 1 { &e.web_url } else { &e.path });
    }
    if let Some(a) = &t.assignee {
        row("assigned", a);
    }
    if let Some(a) = &t.claimed_by {
        row("claimed", a);
    }
    if let Some(c) = &t.chat_id {
        row("chat", c);
    }
    out.push_str(&format!(
        "  created  {}\n  updated  {}\n",
        when(clock, &t.created),
        when(clock, &t.updated)
    ));
    for (name, text) in [("body", Some(&t.body)), ("result", t.result.as_ref())] {
        if let Some(text) = text.filter(|s| !s.is_empty()) {
            out.push_str(&format!("{name}\n  {}\n", indent(text)));
        }
    }
    out
}

pub fn run(ctx: &Context, cmd: TaskCmd) -> Result<()> {
    let store = Store::open(&ctx.home)?;
    match cmd {
        TaskCmd::Add {
            title,
            body_file,
            mr,
            issue,
            agent,
        } => {
            let agent = agent.as_deref().map(super::agent::parse_name).transpose()?;
            if let Some(a) = agent
                && !ctx.cfg.agents.contains_key(a)
            {
                return Err(Error::new(format!("no agent {a} (it is created by `uran agent {a}`)")));
            }
            if let Some(a) = agent {
                super::daemon::require_task_queue(&ctx.cfg, a)?;
            }
            let body = read_body(body_file.as_deref())?;
            let item = match (mr, issue) {
                (Some(r), _) => Some(("mr", '!', r)),
                (None, Some(r)) => Some(("issue", '#', r)),
                (None, None) => None,
            };
            match (item, title) {
                (Some((kind, sep, r)), None) => {
                    let (project, iid) = r
                        .rsplit_once(sep)
                        .and_then(|(p, i)| Some((p, i.parse::<u64>().ok()?)))
                        .ok_or_else(|| {
                            Error::new(format!(
                                "--{kind} must be <project>{sep}<iid> (project as id or group/project)"
                            ))
                        })?;
                    crate::terms::Terms::load(&ctx.home).check_new()?;
                    let id = store.add_item_request(kind, project, iid, agent, &body)?;
                    println!(
                        "added task {id}{}; the core daemon checks it with GitLab and then queues it (uran task list)",
                        agent.map_or(
                            " (not assigned: start it in the WebUI, or an agent with the task queue may take it)"
                                .into(),
                            |a| format!(" for {a}")
                        )
                    );
                }
                (Some(_), Some(_)) => return Err(Error::new("give a title or --mr/--issue, not both")),
                (None, Some(title)) => {
                    let id = store.add_for(&title, &body, "user", agent)?;
                    println!("added task {id}");
                }
                (None, None) => return Err(Error::new("give a title (or --mr/--issue)")),
            }
        }
        TaskCmd::List { all } => {
            println!(
                "{:>5}  {:<9}  {:<8}  {:<12}  {:<34}  title",
                "id", "status", "source", "claimed by", "updated"
            );
            let clock = crate::time::Clock::now();
            let asked: std::collections::BTreeSet<i64> =
                store.open_questions()?.into_iter().map(|q| q.task_id).collect();
            for t in store.list(all)? {
                println!("{}", line(&t, &clock, asked.contains(&t.id)));
            }
        }
        TaskCmd::Show { id } => {
            let t = store
                .get(id)?
                .ok_or_else(|| Error::new(format!("task {id} does not exist")))?;
            let clock = crate::time::Clock::now();
            print!("{}", details(&t, &clock));
            let events = store.task_events(id, SHOW_EVENTS)?;
            let total = store.task_event_count(id)?;
            if total > events.len() as u64 {
                println!("events (last {} of {total})", events.len());
            } else {
                println!("events");
            }
            for (ms, actor, event) in events {
                println!(
                    "  {}  {}  {}",
                    clock.at(ms),
                    terminal_safe(&actor),
                    terminal_safe(&event)
                );
            }
        }
        TaskCmd::Cancel { id } => {
            store.cancel(id)?;
            println!("cancelled task {id}");
        }
        TaskCmd::Requeue { id } => {
            store.requeue(id, "user")?;
            println!("queued task {id} again");
        }
        TaskCmd::Questions { all } => {
            let list = if all {
                store.all_questions()?
            } else {
                store.open_questions()?
            };
            let clock = crate::time::Clock::now();
            for q in list {
                println!(
                    "question {} (task {}, {}, {})\n  {}",
                    q.id,
                    q.task_id,
                    terminal_safe(&q.agent),
                    when(&clock, &q.asked),
                    indent(&q.question)
                );
                if let Some(a) = &q.answer {
                    println!("  answer: {}", indent(a));
                }
            }
        }
        TaskCmd::Answer { id, text } => {
            let task = store.answer(id, &text, "user")?;
            println!("answered question {id}; task {task} is queued again for its agent");
        }
    }
    Ok(())
}

/// `uran approval list|approve|deny`：agent 請求的操作只有在這裡核准後才會執行 (每次核准只能用一次)。
pub fn approval(ctx: &Context, cmd: ApprovalCmd) -> Result<()> {
    let store = Store::open(&ctx.home)?;
    match cmd {
        ApprovalCmd::List { all } => {
            println!(
                "{:>5}  {:<9}  {:>5}  {:<12}  {:<16}  {:<34}  summary",
                "id", "status", "task", "agent", "action", "expires"
            );
            let clock = crate::time::Clock::now();
            for a in store.approvals(all)? {
                println!(
                    "{:>5}  {:<9}  {:>5}  {:<12}  {:<16}  {:<34}  {}",
                    a.id,
                    terminal_safe(&a.status),
                    a.task_id,
                    terminal_safe(&a.agent),
                    terminal_safe(&a.action),
                    when(&clock, &a.expires),
                    terminal_safe(&a.summary)
                );
            }
        }
        ApprovalCmd::Approve { id } => {
            // 已核准但套用失敗 (套件、轉送、轉移)：再核准一次即重試套用
            store.expire()?;
            if !store.approval(id)?.is_some_and(|a| super::envs::reapplicable(&a)) {
                store.decide(id, true)?;
            }
            match super::envs::apply_approval(ctx, &store, id)? {
                Some(done) => println!("approved {id}: {done}"),
                None if store
                    .approval(id)?
                    .is_some_and(|a| a.action == super::daemon::REPLY_ACTION) =>
                {
                    println!(
                        "approved {id}: the daemon posts the reply as proposed (review and edit it in the WebUI instead)"
                    )
                }
                None if store
                    .approval(id)?
                    .is_some_and(|a| a.action == super::daemon::ASK_ACTION) =>
                {
                    println!("approved {id}: the agent sees your answer (yes) with approval_status")
                }
                None => println!(
                    "approved {id}; the agent can now retry with approval_id = {id} (valid once, within 24 hours from now)"
                ),
            }
        }
        ApprovalCmd::Deny { id } => {
            store.decide(id, false)?;
            println!("denied {id}");
        }
    }
    Ok(())
}

/// `uran repo list|remove`：agent 登記的 repo (push 的依據)。刪除只刪登記，不碰 workspace 的檔案。
pub fn repo(ctx: &Context, cmd: RepoCmd) -> Result<()> {
    let store = Store::open(&ctx.home)?;
    match cmd {
        RepoCmd::List { agent } => {
            let agent = agent.as_deref().map(super::agent::parse_name).transpose()?;
            println!(
                "{:<12}  {:>8}  {:<24}  {:<34}  path",
                "agent", "id", "project", "created"
            );
            let clock = crate::time::Clock::now();
            for r in store.repos(agent)? {
                println!(
                    "{:<12}  {:>8}  {:<24}  {:<34}  {}",
                    terminal_safe(&r.agent),
                    r.project_id,
                    terminal_safe(&r.project_path),
                    when(&clock, &r.created),
                    terminal_safe(&r.path)
                );
            }
        }
        RepoCmd::Remove { agent, path } => {
            let agent = super::agent::parse_name(&agent)?;
            // `/workspace/<agent>/` 開頭 (agent 看到的路徑) 也接受
            let prefix = format!("/workspace/{agent}/");
            let rel = path.strip_prefix(&prefix).unwrap_or(&path).trim_end_matches('/');
            match store.remove_repo(agent, rel)? {
                Some(r) => println!(
                    "removed {} of {} (project {}); the files are kept",
                    terminal_safe(&r.path),
                    r.agent,
                    r.project_id
                ),
                None => {
                    return Err(Error::new(format!(
                        "{} is not a registered repository of {agent} (see uran repo list --agent {agent})",
                        terminal_safe(rel)
                    )));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_output_is_neutralized() {
        assert_eq!(terminal_safe("ok 中文"), "ok 中文");
        assert_eq!(terminal_safe("a\x1b[2Jb"), "a?[2Jb");
        assert_eq!(terminal_safe("x\u{202E}y\u{200B}z\u{9b}"), "x?y?z?");
        assert_eq!(terminal_safe("l1\nl2\tt\r"), "l1?l2?t?");
    }

    /// `uran task show`：內文與結果保留換行並縮排，控制字元、bidi 清除；沒有的欄位不列
    #[test]
    fn task_details_are_neutralized() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Store::open_at(&tmp.path().join("t.db"), None).unwrap();
        let id = s.add("fix\x1b[2J", "line 1\nline 2\u{202e}", "user").unwrap();
        s.claim(id, "main").unwrap();
        let out = details(&s.get(id).unwrap().unwrap(), &crate::time::Clock::now());
        assert!(out.starts_with(&format!("task {id}  claimed\n")), "{out}");
        assert!(out.contains("line 1\n") && out.contains("line 2?"), "{out}");
        assert!(out.contains("claimed  main"), "{out}");
        assert!(!out.contains('\x1b') && !out.contains('\u{202e}'), "{out}");
        assert!(!out.contains("result") && !out.contains("gitlab"), "{out}");
    }
}

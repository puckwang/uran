//! `uran task add|list|cancel`：使用者管理 Task List (與 daemon 共用 [`Store`]，daemon 不必在執行)。

use std::io::{IsTerminal, Read};
use std::path::Path;

use super::Context;
use crate::cli::{ApprovalCmd, TaskCmd};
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

fn line(t: &Task, clock: &crate::time::Clock) -> String {
    format!(
        "{:>5}  {:<9}  {:<8}  {:<12}  {:<34}  {}",
        t.id,
        // 等待使用者確認 (例如大 MR)：uran approval list
        if t.held { "approval" } else { t.status.as_str() },
        // 外部來源 (不可信) 的任務加上 `!`
        format!("{}{}", terminal_safe(&t.source), if t.untrusted { "!" } else { "" }),
        terminal_safe(t.claimed_by.as_deref().unwrap_or("-")),
        when(clock, &t.updated),
        terminal_safe(&t.title)
    )
}

pub fn run(ctx: &Context, cmd: TaskCmd) -> Result<()> {
    let store = Store::open(&ctx.home)?;
    match cmd {
        TaskCmd::Add { title, body_file } => {
            let body = read_body(body_file.as_deref())?;
            let id = store.add(&title, &body, "user")?;
            println!("added task {id}");
        }
        TaskCmd::List { all } => {
            println!(
                "{:>5}  {:<9}  {:<8}  {:<12}  {:<34}  title",
                "id", "status", "source", "claimed by", "updated"
            );
            let clock = crate::time::Clock::now();
            for t in store.list(all)? {
                println!("{}", line(&t, &clock));
            }
        }
        TaskCmd::Cancel { id } => {
            store.cancel(id)?;
            println!("cancelled task {id}");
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
            store.decide(id, true)?;
            println!("approved {id}; the agent can now retry with approval_id = {id} (valid once, within 24 hours)");
        }
        ApprovalCmd::Deny { id } => {
            store.decide(id, false)?;
            println!("denied {id}");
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
}

//! `uran flow` (`docs/cli/tasks.md`)：列出、查看、執行與停止流程。daemon 每秒讀 `tasks.db`，這裡只寫入狀態。

use serde_json::json;
use uran_web_proto::flows::{END, FlowDef, FlowText, YES};

use super::Context;
use super::flows::{check_agents, record, rest, sha, update};
use super::schedules::local;
use crate::cli::FlowCmd;
use crate::error::{Error, Result};
use crate::features::Feature;
use crate::sanitize::terminal_safe as safe;
use crate::tasks::Store;
use crate::tasks::flows::{Flow, Status};

/// `list` 列出幾次結束的執行
const RECENT: usize = 10;
/// `list` 的任務長度 (字元)
const BRIEF: usize = 60;

pub fn cli(ctx: &Context, cmd: FlowCmd) -> Result<()> {
    let st = Store::open(&ctx.home)?;
    match cmd {
        FlowCmd::List => list(&st),
        FlowCmd::Show { flow } => {
            print!("{}", show(&find(&st, &flow)?));
            Ok(())
        }
        FlowCmd::Run { flow, text } => {
            Feature::Flows.require(&ctx.cfg)?;
            let f = find(&st, &flow)?;
            // 同 WebUI 的檢查
            let text: FlowText =
                serde_json::from_value(json!(text)).map_err(|e| Error::new(format!("invalid text: {e}")))?;
            let text = text.as_str().trim();
            f.def.check().map_err(Error::new)?;
            check_agents(&ctx.cfg, &f.def).map_err(Error::new)?;
            record(
                &ctx.home,
                json!({"action": "start", "via": "cli", "flow": f.id, "rev": f.rev, "sha256": sha(text),
                       "bytes": text.len(), "loosening": true}),
            )?;
            let id = st.flow_run_add(&f, text, None, None)?;
            println!("run {id}: the core daemon starts it within a few seconds");
            Ok(())
        }
        FlowCmd::Stop { run } => stop(ctx, &st, run),
    }
}

fn list(st: &Store) -> Result<()> {
    println!("{:<5}  {:<5}  {:<16}  name", "id", "steps", "changed");
    for f in st.flows()? {
        println!(
            "{:<5}  {:<5}  {:<16}  {}",
            f.id,
            f.def.nodes.len(),
            local(Some(f.updated_ms)).as_deref().unwrap_or("-"),
            safe(&f.name)
        );
    }
    println!("\n{:<5}  {:<8}  {:<16}  flow: task", "run", "status", "updated");
    let over = [Status::Done, Status::Stopped].map(Status::as_str);
    let mut ended = 0;
    for r in st.flow_runs()? {
        if over.contains(&r.status.as_str()) {
            ended += 1;
            if ended > RECENT {
                continue;
            }
        }
        let text: String = r.text.chars().take(BRIEF).collect();
        println!(
            "{:<5}  {:<8}  {:<16}  {}: {}",
            r.id,
            r.status,
            local(Some(r.updated_ms)).as_deref().unwrap_or("-"),
            safe(&r.name),
            safe(&text)
        );
    }
    Ok(())
}

/// 以 id 或名稱找流程；同名時要用 id
fn find(st: &Store, key: &str) -> Result<Flow> {
    let all = st.flows()?;
    let id = key.parse::<i64>().ok();
    if let Some(f) = all.iter().find(|f| Some(f.id) == id) {
        return Ok(f.clone());
    }
    let mut same = all.into_iter().filter(|f| f.name == key);
    match (same.next(), same.next()) {
        (Some(f), None) => Ok(f),
        (Some(_), Some(_)) => Err(Error::new(format!(
            "several flows are named {}; use the id (uran flow list)",
            safe(key)
        ))),
        _ => Err(Error::new(format!("no flow {} (uran flow list)", safe(key)))),
    }
}

fn show(f: &Flow) -> String {
    let who = f.agent.as_deref().unwrap_or("you");
    let mut out = format!(
        "{} {}  (version {}, saved by {})\nstarts at {}; each step up to {} times\n",
        f.id,
        safe(&f.name),
        f.rev,
        safe(who),
        title(&f.def, f.def.start.as_str()),
        f.def.max_runs
    );
    for n in &f.def.nodes {
        let agents: Vec<&str> = n.agents.iter().map(|a| a.as_str()).collect();
        let by = if n.human() { "you".into() } else { agents.join(", ") };
        out.push_str(&format!("\n{}: {by}", safe(n.name.as_str())));
        if let Some(k) = n.need {
            out.push_str(&format!(" ({k} must agree)"));
        }
        for (on, what) in [
            (n.all, "waits for all steps before it"),
            (n.fresh, "new chat each time"),
            (n.edits, "can change the flow"),
        ] {
            if on {
                out.push_str(&format!("; {what}"));
            }
        }
        out.push('\n');
        for line in n.text.as_str().lines() {
            out.push_str(&format!("    {}\n", safe(line)));
        }
        for e in f.def.out(n.id.as_str()) {
            let when = match e.when.as_ref().map(|w| w.as_str()) {
                None => String::new(),
                Some(w) if n.human() => format!("{}: ", if w == YES { "agree" } else { "send back" }),
                Some(w) => format!("{}: ", safe(w)),
            };
            out.push_str(&format!("  → {when}{}\n", title(&f.def, e.to.as_str())));
        }
    }
    out
}

fn title(d: &FlowDef, id: &str) -> String {
    match d.node(id) {
        Some(n) => safe(n.name.as_str()),
        None if id == END => "(end)".into(),
        None => safe(id),
    }
}

/// 停止；回合由 daemon 停止 (同 `uran chat stop` 的停止要求)
fn stop(ctx: &Context, st: &Store, id: i64) -> Result<()> {
    let (_, mut run) = st
        .flow_run(id)?
        .ok_or_else(|| Error::new(format!("run {id} does not exist")))?;
    // 先試一次：做不到的不記成做了
    run.stop()?;
    record(&ctx.home, json!({"action": "stop", "via": "cli", "id": id}))?;
    let halt = update(st, id, |r| r.stop())?;
    for far in &halt.far {
        super::flow_far::send_stop(st, far)?;
    }
    for c in &halt.chats {
        if st.chat(c)?.is_some_and(|c| c.state.active()) {
            let req = crate::tasks::chats::stop_path(&ctx.home, c)?;
            if std::fs::symlink_metadata(&req).is_err() {
                crate::home::write_new_private(&req, b"")?;
            }
        }
    }
    rest(st, &halt.chats)?;
    println!("stopped run {id}; resume it in the WebUI");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::chat::tests::{SERIAL, fake, settle};
    use super::super::flows::tests::{WAIT, flow, next_chat, open, save_def, start_run, state};
    use super::*;
    use crate::tasks::chats::State;

    #[test]
    fn flows_run_and_stop_from_the_cli() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = fake(WAIT);
        // 進行中的一次：停止後 daemon 依停止要求結束回合，流程不往下走
        let id = start_run(&f, flow());
        let chat = next_chat(&f, id);
        cli(&f.ctx, FlowCmd::List).unwrap();
        cli(&f.ctx, FlowCmd::Stop { run: id }).unwrap();
        assert_eq!(settle(&f, &chat).state, State::Idle);
        super::super::threads::tick(&f.ctx);
        let r = state(&f, id);
        assert_eq!((r.status(), r.steps.len()), (Status::Stopped, 1));
        for bad in [id, id + 9] {
            assert!(cli(&f.ctx, FlowCmd::Stop { run: bad }).is_err());
        }

        let st = open(&f);
        let run = |flow: &str, text: &str| {
            cli(
                &f.ctx,
                FlowCmd::Run {
                    flow: flow.into(),
                    text: text.into(),
                },
            )
            .map_err(|e| e.0)
        };
        run("標準", "fix\nit").unwrap();
        let (row, r) = st.flow_run(st.flow_runs().unwrap()[0].id).unwrap().unwrap();
        assert_eq!(
            (row.text.as_str(), row.chat, row.agent, r.status()),
            ("fix\nit", None, None, Status::Running)
        );
        for (flow, text) in [
            ("標準", " "),
            ("標準", "a\u{202e}b"),
            ("nope", "x"),
            ("99", "x"),
            ("標準 ", "x"),
        ] {
            assert!(run(flow, text).is_err(), "{flow:?} {text:?}");
        }
        assert!(run("標準", &"x".repeat(8193)).is_err());
        let f1 = st.flows().unwrap().remove(0);
        let out = show(&f1);
        assert!(out.contains("starts at step dev; each step up to 3 times"), "{out}");
        assert!(
            out.contains(
                "\nstep review: main; new chat each time\n    do review\n  → back: step dev\n  → ok: step me\n"
            ),
            "{out}"
        );
        assert!(out.contains("\nstep me: you\n"), "{out}");
        // 同名時要用 id；id 與名稱相同時以 id 為準
        save_def(&f, None, flow()).unwrap();
        assert!(run("標準", "x").unwrap_err().contains("use the id"));
        run(&f1.id.to_string(), "x").unwrap();
        assert_eq!(st.flow_runs().unwrap().len(), 3);
        // 功能關閉：不能開始，仍可列出與停止
        let mut off = Context::for_test(f.ctx.home.clone(), f.cfg.clone());
        off.cfg.flows.enabled = false;
        let start = FlowCmd::Run {
            flow: f1.id.to_string(),
            text: "x".into(),
        };
        assert!(cli(&off, start).unwrap_err().0.contains("flows.enabled"));
        cli(&off, FlowCmd::List).unwrap();
        let last = st.flow_runs().unwrap()[0].id;
        cli(&off, FlowCmd::Stop { run: last }).unwrap();
        assert_eq!(st.flow_runs().unwrap().len(), 3);
    }
}

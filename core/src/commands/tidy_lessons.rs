//! 把核准過的檢討整理到 Agent 的 `CLAUDE.md` (`docs/improve.md`「整理到 CLAUDE.md」)：MCP tool `tidy_lessons`。
//!
//! Agent 讀 `CLAUDE.md` 與檢討，交出合併後的全文；使用者看過差異、核准後由 [`apply`] 寫入，並移除整理過的檢討。
//! 同檢討，一律由使用者決定：[`TIDY_ACTION`] 不在 `permits::ACTIONS`，也不在 `permits::APPROVABLE`。

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::daemon::{Env, TIDY_ACTION, payload_hash};
use super::envs::{refuse_approved, still_approved};
use super::improve::write_lessons;
use super::{Context, chat, memories, services, uran_skill, web, web_agents};
use crate::assets::sha256_hex;
use crate::claude::MAX_ENV_MEMORY;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::mask::{self, Finder};
use crate::memory::FOLDER;
use crate::memory_merge::{self, LESSONS};
use crate::tasks::improve::Lesson;
use crate::tasks::{Approval, Store, clean_line};
use crate::{approval_text, permits};

/// Claude Code 看到的 tool 名稱
pub const TOOL: &str = "mcp__uran__tidy_lessons";
/// 說明的上限 (字元)
const MAX_NOTE: usize = 500;
/// 讀取 `CLAUDE.md`：沒有時為空；多讀一個位元組，看得出太大
const READ: &str = "test -f \"$1/CLAUDE.md\" || exit 0; head -c 65537 \"$1/CLAUDE.md\"";

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub enum Args {
    Read {},
    Propose {
        rev: String,
        claude_md: String,
        lessons: Vec<i64>,
        note: String,
    },
}

/// 核准綁定的內容 (`approvals.detail`)
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Detail {
    /// 提出時 `CLAUDE.md` 的 SHA-256
    rev: String,
    claude_md: String,
    lessons: Vec<i64>,
}

/// `tidy_lessons`。不受信任的 session 不能用 (同 `propose_lesson`)
pub(super) fn tool(
    store: &Store,
    env: &Env,
    agent: &str,
    session: &str,
    source: Option<&str>,
    a: Args,
) -> Result<Value> {
    let cfg = env.strict_config()?;
    let from = uran_skill::caller(store, env, &cfg, agent, session, source)?;
    if !cfg.agents.get(agent).is_some_and(|a| a.retro) {
        return Err(Error::new(format!(
            "lessons are turned off for {agent} (agents.{agent}.retro)"
        )));
    }
    if from.untrusted {
        return Err(Error::new(
            "this session handled an untrusted task, so it cannot change CLAUDE.md through uran",
        ));
    }
    let list = store.lessons(Some(agent))?;
    if list.is_empty() {
        return Err(Error::new("there are no approved lessons to move"));
    }
    let now = current(env, &from.environment, agent)?;
    let rev_now = sha256_hex(now.as_bytes());
    let Args::Propose {
        rev,
        claude_md,
        lessons,
        note,
    } = a
    else {
        let lessons: Vec<_> = list
            .iter()
            .map(|l| json!({"id": l.id, "lesson": l.lesson, "reason": l.reason}))
            .collect();
        return Ok(json!({"rev": rev_now, "claude_md": now, "lessons": lessons}));
    };
    if rev != rev_now {
        return Err(Error::new(
            "CLAUDE.md changed since you read it; read again and merge into the new text",
        ));
    }
    let moved = pick(&list, &lessons)?;
    if claude_md.len() > MAX_ENV_MEMORY {
        return Err(Error::new(format!("claude_md is larger than {MAX_ENV_MEMORY} bytes")));
    }
    let change = memory_merge::merge(FOLDER, Some(&now), Some(&now), Some(&claude_md));
    let hunks = memories::hunks(&change);
    if hunks.iter().any(|h| h.2.iter().any(|l| permits::hides(l))) {
        return Err(Error::new(
            "claude_md has control or invisible characters in the lines you changed",
        ));
    }
    // 遮蔽過的內容寫回去會蓋掉原本的值，所以新舊都不能有已登記的秘密 (有秘密讀不到時無法比對，不收)
    let secrets = Finder::new(&env.secrets()?, mask::SHOWN);
    if [&now, &claude_md].iter().any(|t| !secrets.spans(t).is_empty()) {
        return Err(Error::new(
            "CLAUDE.md contains a registered secret; tell the user to move it out first",
        ));
    }
    let note = clean_line(&note, MAX_NOTE, "note").map(|s| chat::mask().stored(&s))?;
    let gone = hunks.iter().flat_map(|h| h.1).filter(|l| !l.trim().is_empty()).count();
    let summary = approval_text::tidy_lessons(agent, moved.len(), list.len(), gone, &note);
    // 給使用者看的全文：移除的檢討，再來是差異 (WebUI 的 `lib/tidyLessons.ts` 依這個格式分段)
    let mut body: String = moved.iter().map(|l| format!("* {}\n", l.lesson)).collect();
    for (line, old, new, _) in &hunks {
        body.push_str(&format!("@@ {line}\n"));
        body.extend(old.iter().map(|l| format!("-{l}\n")));
        body.extend(new.iter().map(|l| format!("+{l}\n")));
    }
    let detail = serde_json::to_string(&Detail {
        rev,
        claude_md,
        lessons: moved.iter().map(|l| l.id).collect(),
    })
    .map_err(|e| Error::new(e.to_string()))?;
    let hash = payload_hash(&json!({"op": "tidy_lessons", "agent": agent, "detail": detail}));
    env.check_per_action(store, agent, TIDY_ACTION, &hash, "CLAUDE.md changes")?;
    let ap = env.request_approval_of(store, 0, agent, TIDY_ACTION, &hash, &summary, &detail, &body)?;
    store.approval_set_session(ap, agent, session)?;
    Ok(json!({
        "pending_approval": ap,
        "message": format!(
            "asked the user to approve (uran approval approve {ap}); after approval uran writes CLAUDE.md and removes \
             those lessons, so do not edit the file yourself. If it ends as denied, read again and compare rev: when \
             CLAUDE.md changed in the meantime, propose once more; otherwise the user declined, so stop"
        ),
    }))
}

/// 要整理的檢討：都要還在，至少一則，不重複
fn pick<'a>(list: &'a [Lesson], ids: &[i64]) -> Result<Vec<&'a Lesson>> {
    let out: Vec<_> = list.iter().filter(|l| ids.contains(&l.id)).collect();
    if out.is_empty() || out.len() != ids.len() {
        return Err(Error::new(
            "lessons must be ids from action read, each once; the list may have changed, so read again",
        ));
    }
    Ok(out)
}

/// 在提出的那個 Environment 的容器內讀 (不在主機上跟隨 agent 可改的路徑)
fn current(env: &Env, environment: &str, agent: &str) -> Result<String> {
    let exec = env
        .exec
        .as_ref()
        .ok_or_else(|| Error::new("container engine is not available"))?;
    let argv = ["sh", "-c", READ, "sh", &format!("/workspace/{agent}")].map(String::from);
    let out =
        exec(&crate::agents::container(environment), &argv).ok_or_else(|| Error::new("could not read CLAUDE.md"))?;
    if out.len() > MAX_ENV_MEMORY {
        return Err(Error::new("CLAUDE.md is larger than 64 KB"));
    }
    String::from_utf8(out).map_err(|_| Error::new("CLAUDE.md is not UTF-8"))
}

/// 讀寫 Agent 的 `CLAUDE.md` (測試時換掉)
struct File<'a> {
    read: &'a dyn Fn() -> Result<String>,
    write: &'a dyn Fn(&str) -> Result<()>,
}

/// 套用使用者核准的整理 (由 [`super::envs::after_approval`] 呼叫；失敗的處理同該處的表)
pub(super) fn apply(ctx: &Context, store: &Store, ap: &Approval) -> Result<Option<String>> {
    let cfg = Config::load(&ctx.home)?;
    let Some(entry) = cfg.agents.get(&ap.agent) else {
        return refuse_approved(store, ap, &format!("agent {} does not exist", ap.agent));
    };
    let env = entry.environment.clone();
    // 容器可能要啟動數分鐘：先啟動，再拿鎖
    services::ensure_environment(&web::fresh(ctx, cfg), &env)?;
    write(
        ctx,
        store,
        ap,
        &File {
            read: &|| web_agents::read_agent_memory(ctx, &env, &ap.agent),
            write: &|t| web_agents::write_agent_memory(ctx, &env, &ap.agent, t),
        },
    )
}

fn write(ctx: &Context, store: &Store, ap: &Approval, file: &File) -> Result<Option<String>> {
    let Ok(d) = serde_json::from_str::<Detail>(&ap.detail) else {
        return refuse_approved(store, ap, "invalid lessons approval");
    };
    // Agent 改名、刪除時資料夾會換：與設定變更同一個鎖
    let _lock = crate::lock::Lock::wait_at(
        &ctx.path(crate::lock::START_FILE),
        "another uran is starting services",
        30,
    )?;
    if !still_approved(store, ap.id)? {
        return Ok(None);
    }
    let agent = ap.agent.as_str();
    if !Config::load(&ctx.home)?.agents.contains_key(agent) {
        return refuse_approved(store, ap, &format!("agent {agent} does not exist"));
    }
    let old = (file.read)()?;
    // 已經是新的內容：上次寫完檔案後中斷，接著移除檢討
    let written = old == d.claude_md;
    if !written && sha256_hex(old.as_bytes()) != d.rev {
        return refuse_approved(
            store,
            ap,
            &format!("CLAUDE.md of {agent} changed after the request; ask the agent to do it again"),
        );
    }
    let list = store.lessons(Some(agent))?;
    // 等待期間使用者移除的檢討：不能再經由 `CLAUDE.md` 留下來
    let Ok(moved) = pick(&list, &d.lessons) else {
        return refuse_approved(
            store,
            ap,
            &format!("the lessons of {agent} changed after the request; ask the agent to do it again"),
        );
    };
    crate::audit::Audit::open_host(&ctx.home.root)
        .and_then(|l| {
            l.try_record(
                "improve",
                json!({"action": "lessons_tidy", "agent": agent, "approval": ap.id, "lessons": d.lessons,
                       "sha256": sha256_hex(d.claude_md.as_bytes()), "loosening": true}),
            )
        })
        .map_err(|_| Error::new("the audit log cannot be written, so the change was refused"))?;
    if !written {
        let lessons: Vec<&str> = list.iter().map(|l| l.lesson.as_str()).collect();
        memories::keep(&ctx.home, agent, &[(FOLDER, &old), (LESSONS, &lessons.join("\n"))])?;
        (file.write)(&d.claude_md)?;
    }
    let removed = store.immediate(|| {
        for l in &moved {
            store.lesson_remove(agent, l.id)?;
        }
        store.use_approval(ap.id)?;
        write_lessons(store, &ctx.home, agent)
    });
    if let Err(e) = removed {
        // 檢討沒有移除：檔案改回來，兩邊都不變 (改不回來時，之後重試會接著移除)
        if !written {
            (file.write)(&old)?;
        }
        return Err(e);
    }
    Ok(Some(format!(
        "{agent} reads the new CLAUDE.md from its next session on; {} lessons moved",
        moved.len()
    )))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::Arc;

    use super::super::chat::tests::{Fake, OK, SERIAL, fake};
    use super::super::{agent, daemon};
    use super::*;

    const SESSION: &str = "0123456789abcdef";
    const OLD: &str = "# main\n\nrun the tests\nkeep this\n";
    const NEW: &str = "# main\n\nrun only the changed tests\nkeep this\nread before editing\n";

    fn saved() -> (Fake, Store, Vec<i64>) {
        let f = fake(OK);
        f.cfg.save(&f.ctx.home).unwrap();
        let s = Store::open(&f.ctx.home).unwrap();
        for t in ["read first", "only changed tests", "stay"] {
            s.lesson_add("main", t, "r").unwrap();
        }
        write_lessons(&s, &f.ctx.home, "main").unwrap();
        let ids = s.lessons(Some("main")).unwrap().iter().map(|l| l.id).collect();
        (f, s, ids)
    }

    fn env(f: &Fake, task: Option<i64>, file: &str) -> Env {
        let file = file.to_string();
        Env {
            home: Some(f.ctx.home.clone()),
            exec: Some(Arc::new(move |c: &str, argv: &[String]| {
                assert_eq!(c, crate::agents::container("default"));
                assert_eq!(argv.last().unwrap(), "/workspace/main");
                Some(file.clone().into_bytes())
            })),
            sessions_override: Some(vec![agent::LiveSession {
                pid: 1,
                id: SESSION.into(),
                agent: "main".into(),
                environment: "default".into(),
                kind: "agent",
                task,
            }]),
            ..Default::default()
        }
    }

    fn call(f: &Fake, s: &Store, env: &daemon::Env, a: Value) -> Result<Value> {
        let ip = crate::agents::ip_of(&f.cfg.environments, "default").unwrap();
        let a = serde_json::from_value(a).map_err(|e| Error::new(e.to_string()))?;
        tool(s, env, "main", SESSION, Some(&ip), a)
    }

    fn propose(old: &str, new: &str, ids: &[i64]) -> Value {
        json!({"action": "propose", "rev": sha256_hex(old.as_bytes()), "claude_md": new, "lessons": ids, "note": "merged"})
    }

    /// 提出並由使用者核准，還沒套用
    fn approved(f: &Fake, s: &Store, ids: &[i64]) -> Approval {
        let v = call(f, s, &env(f, None, OLD), propose(OLD, NEW, ids)).unwrap();
        let id = v["pending_approval"].as_i64().unwrap();
        s.decide(id, true).unwrap();
        s.approval(id).unwrap().unwrap()
    }

    fn lessons(s: &Store) -> Vec<String> {
        s.lessons(Some("main")).unwrap().into_iter().map(|l| l.lesson).collect()
    }

    #[test]
    fn the_user_sees_what_changes_before_approving() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (f, s, ids) = saved();
        let e = env(&f, None, OLD);
        let v = call(&f, &s, &e, json!({"action": "read"})).unwrap();
        assert_eq!(
            (&v["claude_md"], &v["rev"]),
            (&json!(OLD), &json!(sha256_hex(OLD.as_bytes())))
        );
        assert_eq!(
            v["lessons"][0],
            json!({"id": ids[0], "lesson": "read first", "reason": "r"})
        );
        let ap = approved(&f, &s, &ids[..2]);
        assert_eq!(
            ap.summary,
            "main wants to move 2 of its 3 lessons into its CLAUDE.md; REMOVES or rewrites 1 of its lines\nnote: merged"
        );
        assert!(ap.partial, "the WebUI asks to read the whole change first");
        assert_eq!(
            s.approval_body(ap.id).unwrap().unwrap(),
            "* read first\n* only changed tests\n@@ 3\n-run the tests\n+run only the changed tests\n@@ 5\n+read before editing\n"
        );
        // 決定後由這個 session 接續
        assert_eq!(s.approvals_of_session("main", SESSION).unwrap().len(), 1);
    }

    #[test]
    fn proposals_that_cannot_be_reviewed_are_refused() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (f, s, ids) = saved();
        let e = env(&f, None, OLD);
        for (a, why) in [
            (propose("other", NEW, &ids), "changed since"),
            (propose(OLD, NEW, &[]), "ids"),
            (propose(OLD, NEW, &[ids[0], ids[0]]), "ids"),
            (propose(OLD, NEW, &[ids[0], 999]), "ids"),
            (propose(OLD, "x\u{200b}y", &ids), "invisible"),
            (propose(OLD, &"x".repeat(MAX_ENV_MEMORY + 1), &ids), "larger"),
            (json!({"action": "read", "agent": "dev"}), "unknown field"),
            (json!({"action": "write"}), "unknown variant"),
        ] {
            let got = call(&f, &s, &e, a).unwrap_err();
            assert!(got.0.contains(why), "{why}: {}", got.0);
        }
        // 已登記的秘密在原本或新的內容裡
        let mut secret = env(&f, None, OLD);
        secret.secrets = vec!["sk-abcdefghijklmnop".into()];
        let got = call(&f, &s, &secret, propose(OLD, "key sk-abcdefghijklmnop", &ids)).unwrap_err();
        assert!(got.0.contains("registered secret"), "{}", got.0);
        secret.secrets_error = Some("unreadable".into());
        assert!(call(&f, &s, &secret, propose(OLD, NEW, &ids)).is_err());
        let big = env(&f, None, &"x".repeat(MAX_ENV_MEMORY + 1));
        assert!(call(&f, &s, &big, json!({"action": "read"})).is_err());
        // 別的 Environment、不受信任的任務、關閉檢討
        let a = || serde_json::from_value(json!({"action": "read"})).unwrap();
        assert!(tool(&s, &e, "main", SESSION, Some("10.231.0.99"), a()).is_err());
        assert!(tool(&s, &e, "dev", SESSION, Some("10.231.0.99"), a()).is_err());
        let task = s.add("t", "", "user").unwrap();
        s.conn_for_tests()
            .execute("UPDATE tasks SET untrusted = 1 WHERE id = ?1", [task])
            .unwrap();
        let got = call(&f, &s, &env(&f, Some(task), OLD), propose(OLD, NEW, &ids)).unwrap_err();
        assert!(got.0.contains("untrusted"), "{}", got.0);
        let mut off = f.cfg.clone();
        off.agents.get_mut("main").unwrap().retro = false;
        off.save(&f.ctx.home).unwrap();
        assert!(
            call(&f, &s, &e, propose(OLD, NEW, &ids))
                .unwrap_err()
                .0
                .contains("retro")
        );
        assert!(s.approvals(true).unwrap().is_empty());
    }

    /// 任何設定都不能自動核准，主對話也不能代核准
    #[test]
    fn only_the_user_decides() {
        assert!(!permits::ACTIONS.contains(&TIDY_ACTION) && !permits::APPROVABLE.contains(&TIDY_ACTION));
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (f, s, ids) = saved();
        let all: Vec<String> = permits::APPROVABLE.iter().map(|a| a.to_string()).collect();
        assert!(!permits::parent_may_approve(&all, &approved(&f, &s, &ids)));
    }

    #[test]
    fn approval_writes_the_file_and_removes_the_moved_lessons() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (f, s, ids) = saved();
        let ap = approved(&f, &s, &ids[..2]);
        let text = RefCell::new(OLD.to_string());
        let file = File {
            read: &|| Ok(text.borrow().clone()),
            write: &|t| {
                *text.borrow_mut() = t.into();
                Ok(())
            },
        };
        assert!(write(&f.ctx, &s, &ap, &file).unwrap().is_some());
        assert_eq!((text.borrow().as_str(), lessons(&s)), (NEW, vec!["stay".to_string()]));
        let left = std::fs::read_to_string(f.ctx.home.path("agents/main/lessons.md")).unwrap();
        assert!(left.ends_with("\n- stay\n") && !left.contains("read first"), "{left}");
        assert_eq!(s.approval(ap.id).unwrap().unwrap().status, "used");
        assert!(write(&f.ctx, &s, &ap, &file).unwrap().is_none(), "applied once");
        // 原本的內容都留著
        let dir = f.ctx.home.path("backups/memory/main");
        let at = std::fs::read_dir(dir).unwrap().next().unwrap().unwrap().path();
        assert_eq!(std::fs::read_to_string(at.join("CLAUDE.md")).unwrap(), OLD);
        assert_eq!(
            std::fs::read_to_string(at.join("lessons.md")).unwrap(),
            "read first\nonly changed tests\nstay"
        );
    }

    /// 檔案或檢討在等待期間變了：拒絕，什麼都不改。寫不進去：都不改，之後可以重試；寫完檔案才中斷的接著移除檢討
    #[test]
    fn a_change_that_cannot_be_applied_leaves_both_as_they_were() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (f, s, ids) = saved();
        let status = |id| s.approval(id).unwrap().unwrap().status;
        let never = |_: &str| -> Result<()> { panic!("must not write") };
        let at = |t: &str| {
            let t = t.to_string();
            move || Ok(t.clone())
        };
        let ap = approved(&f, &s, &ids);
        let file = File {
            read: &at("edited by someone"),
            write: &never,
        };
        assert!(write(&f.ctx, &s, &ap, &file).unwrap_err().0.contains("changed after"));
        assert_eq!((status(ap.id).as_str(), lessons(&s).len()), ("denied", 3));

        let ap = approved(&f, &s, &ids);
        let file = File {
            read: &at(OLD),
            write: &|_| Err(Error::new("disk full")),
        };
        assert!(write(&f.ctx, &s, &ap, &file).is_err());
        assert_eq!((status(ap.id).as_str(), lessons(&s).len()), ("approved", 3));

        // 檢討的檔案寫不進去 (被換成資料夾)：CLAUDE.md 改回來
        let path = f.ctx.home.path("agents/main/lessons.md");
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        let text = RefCell::new(OLD.to_string());
        let file = File {
            read: &|| Ok(text.borrow().clone()),
            write: &|t| {
                *text.borrow_mut() = t.into();
                Ok(())
            },
        };
        assert!(write(&f.ctx, &s, &ap, &file).is_err());
        assert_eq!((text.borrow().as_str(), lessons(&s).len()), (OLD, 3));
        assert_eq!(status(ap.id), "approved");
        std::fs::remove_dir(&path).unwrap();

        // 上次寫完 CLAUDE.md 就中斷：不再寫檔案，只移除檢討
        let file = File {
            read: &at(NEW),
            write: &never,
        };
        assert!(write(&f.ctx, &s, &ap, &file).unwrap().is_some());
        assert_eq!((status(ap.id).as_str(), lessons(&s).len()), ("used", 0));

        // 等待期間使用者移除了其中一則
        s.lesson_add("main", "a", "r").unwrap();
        s.lesson_add("main", "b", "r").unwrap();
        let ids: Vec<i64> = s.lessons(Some("main")).unwrap().iter().map(|l| l.id).collect();
        let ap = approved(&f, &s, &ids);
        s.lesson_remove("main", ids[0]).unwrap();
        let file = File {
            read: &at(OLD),
            write: &never,
        };
        assert!(
            write(&f.ctx, &s, &ap, &file)
                .unwrap_err()
                .0
                .contains("lessons of main changed")
        );
        assert_eq!(status(ap.id), "denied");
    }
}

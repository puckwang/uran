//! 從對話學流程 (`docs/web/flows.md`「從對話學流程」)：定期在背景開一段對話，請 Agent 從使用者最近說過的話找出
//! 重複的做法，以 `edit_flow` 提出流程。當下提出的見 [`super::chat::ChatPrompts`]。

use std::collections::BTreeSet;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::json;
use uran_web_proto::flows::FlowDef;

use super::chat::{self, Spec};
use super::daemon::FLOW_EDIT_ACTION;
use super::{Context, agent, flow_edit, flows, quota_resume, threads, web_chats};
use crate::agents::AgentEntry;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::features::Feature;
use crate::home::Home;
use crate::tasks::Store;
use crate::tasks::chats::{self, Chat, State, Transition};
use crate::tasks::flow_reviews::Review;
use crate::{approval_text, time};

/// 兩次回顧至少隔這麼久
const GAP_MS: i64 = 7 * time::DAY_MS;
/// 上次之後至少有這麼多段新的對話才回顧
const MIN_CHATS: usize = 10;
/// 只看最近這麼久的
const LOOK_MS: i64 = 30 * time::DAY_MS;
/// 一次最多讀幾段對話、每則與每段最多幾個字；合計見 [`MAX_CHARS`]
const MAX_CHATS: usize = 20;
const EACH: usize = 240;
const PER_CHAT: usize = 1200;
const MAX_CHARS: usize = 16_000;
/// 每段對話最多讀這麼多紀錄
const MAX_READ: u64 = 32 * 1024 * 1024;
/// 至少在這麼多段對話出現才算重複 (同一段對話重複的不算)
pub(super) const MIN_SEEN: usize = 3;
/// 提出時最多附幾段
pub(super) const MAX_SEEN: usize = 5;
/// 任一配額區間用到這個百分比就先不回顧
const QUOTA_BUSY: f64 = 80.0;
/// 多久檢查一次
const EVERY: Duration = Duration::from_secs(600);
/// 告訴 Agent 最近拒絕過的幾個
const TURNED_DOWN: usize = 10;
/// 提示中對話編號的長度：UUID 的前 8 碼
const SHORT: usize = 8;

const TITLE: &str = "從對話找出可以建成流程的做法";

/// 這個 Agent 要學：流程開啟、它開了指揮 (才能提出流程)，而且沒有關掉
pub(super) fn on(cfg: &Config, a: &AgentEntry) -> bool {
    Feature::Flows.on(cfg) && a.coordinates_on() && a.learn_flows
}

fn log(e: &Error) {
    dlog!("learn flows: {}", crate::sanitize::terminal_safe(&e.0));
}

/// 該回顧的 Agent 所在的 Environment (每 [`EVERY`] 檢查一次)；每次呼叫都封存做完的回顧
pub(super) fn due_environments(home: &Home, store: &Store, cfg: &Config) -> BTreeSet<String> {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    for r in store.flow_reviews_open().unwrap_or_default() {
        if let Err(e) = settle(home, store, &r) {
            log(&e);
        }
    }
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < EVERY) {
            return BTreeSet::new();
        }
        *last = Some(Instant::now());
    }
    let agent = next(home, store, cfg, time::now_ms());
    let env: BTreeSet<String> = agent.iter().map(|a| cfg.agents[a].environment.clone()).collect();
    *READY.lock().unwrap_or_else(|e| e.into_inner()) = agent;
    env
}

/// 等 [`start_due`] 開始的 Agent
static READY: Mutex<Option<String>> = Mutex::new(None);

/// 下一個該回顧的 Agent；一次只有一個在回顧
fn next(home: &Home, store: &Store, cfg: &Config, now: i64) -> Option<String> {
    let busy = |r: &Review| {
        store
            .chat(&r.chat)
            .map_or(true, |c| c.is_some_and(|c| c.state.active()))
    };
    if store.flow_reviews_open().map_or(true, |l| l.iter().any(busy)) {
        return None;
    }
    let due = |name: &String| -> Result<bool> {
        let last = store.flow_review_last(name)?.map_or(0, |r| r.at_ms);
        let since = last.max(now - LOOK_MS);
        Ok(now - last >= GAP_MS
            && !store.agent_running(name)?
            && !quota_busy(home, name, now)
            // 上一次提出的還在等你
            && store.pending_approvals(name, FLOW_EDIT_ACTION, "")? == 0
            && store.chats_led_by_user(name, since)?.len() >= MIN_CHATS)
    };
    cfg.agents
        .iter()
        .filter(|(_, a)| on(cfg, a))
        .map(|(n, _)| n)
        .find(|n| {
            due(n).unwrap_or_else(|e| {
                log(&e);
                false
            })
        })
        .cloned()
}

/// 配額快用完：留給使用者。沒有回報過時不擋
fn quota_busy(home: &Home, agent: &str, now: i64) -> bool {
    let now = u64::try_from(now / 1000).unwrap_or(0);
    crate::quota::load_for(home, agent).is_some_and(|q| {
        [q.report.five_hour, q.report.seven_day]
            .iter()
            .flatten()
            .any(|w| w.resets_at > now && w.used_percentage >= QUOTA_BUSY)
    })
}

/// 開始 [`due_environments`] 找到的回顧
pub(super) fn start_due(ctx: &Context, cfg: &Config, store: &Store, env: &str) {
    let here = |a: &str| cfg.agents.get(a).is_some_and(|e| e.environment == env && on(cfg, e));
    let agent = {
        let mut ready = READY.lock().unwrap_or_else(|e| e.into_inner());
        if !ready.as_deref().is_some_and(here) {
            return;
        }
        ready.take()
    };
    if let Some(a) = agent
        && let Err(e) = start(ctx, cfg, store, &a)
    {
        // 容器暫時不能用等：沒有記下這一次，下次檢查再試
        log(&e);
    }
}

fn start(ctx: &Context, cfg: &Config, store: &Store, agent: &str) -> Result<()> {
    web_chats::check_agent(ctx, cfg, agent).map_err(Error::new)?;
    let said = collect(&ctx.home, store, agent, time::now_ms())?;
    if said.len() < MIN_SEEN {
        return store.flow_review_add(agent, None).map(drop);
    }
    let prompt = prompt(store, agent, &said)?;
    let id = chat::new_uuid()?;
    flows::record(
        &ctx.home,
        json!({"action": "look_back", "via": "daemon", "agent": agent, "chat": id, "chats": said.len()}),
    )?;
    let c = store.chat_create(&id, agent, &cfg.agents[agent].environment, "web", None, TITLE)?;
    // 先記再開始：中途當機時不會每次檢查都重來
    let review = store.flow_review_add(agent, Some(&id))?;
    let notice = format!("uran 請 Agent 看你最近的 {} 段對話，找出可以建成流程的做法", said.len());
    let started = chat::begin(
        ctx,
        cfg,
        Spec {
            chat: &c,
            session: agent::new_session_id(),
            kind: agent::SessionKind::Chat,
            // 沒有人在等：權限詢問直接拒絕，不打擾使用者
            web: false,
            user_text: None,
            from: None,
            notice: Some(&notice),
            command: false,
            prompt,
            task: None,
            untrusted: false,
            light: false,
        },
    );
    // 開始之後才失敗的由 [`settle`] 封存，下次滿間隔再看
    if let Err(e) = started
        && !chat::started(&e.0)
    {
        store.flow_review_undo(review)?;
        let _ = store.chat_transition(&id, Transition::Close);
        return Err(e);
    }
    Ok(())
}

/// 做完的回顧：沒有等你決定的就封存。你在裡面說過話的留著
fn settle(home: &Home, store: &Store, r: &Review) -> Result<()> {
    let Some(c) = store.chat(&r.chat)?.filter(|c| c.state != State::Closed) else {
        return store.flow_review_close(r.id);
    };
    if c.turn == 0 || c.state.active() || c.asked || quota_resume::holds(store, &c.id) {
        return Ok(());
    }
    // 你接著說話 (例如要它調整)：由你封存
    if c.turn > 1 && !words(home, &c, 1, 1)?.is_empty() {
        return store.flow_review_close(r.id);
    }
    // 核准後由 uran 套用 (`used`)，套用時對話要還開著
    let waiting = match r.approval {
        Some(id) => store
            .approval(id)?
            .is_some_and(|a| matches!(a.status.as_str(), "pending" | "approved")),
        None => false,
    };
    if waiting {
        return Ok(());
    }
    flows::record(
        home,
        json!({"action": "look_back_end", "via": "daemon", "agent": r.agent, "chat": r.chat, "approval": r.approval}),
    )?;
    store.chat_transition(&c.id, Transition::Close)?;
    threads::on_close(store, &c.id)?;
    store.flow_review_close(r.id)
}

fn words(home: &Home, c: &Chat, each: usize, total: usize) -> Result<Vec<String>> {
    chats::said_by_user(&chats::event_path(home, &c.id)?, each, total, MAX_READ)
}

/// 使用者在一段對話說的話
struct Said {
    chat: Chat,
    texts: Vec<String>,
}

/// 可以讀的對話：不含處理過不受信任任務的
fn readable(store: &Store, c: &Chat) -> bool {
    store.chat_tainted(&c.id).is_ok_and(|t| !t)
}

fn collect(home: &Home, store: &Store, agent: &str, now: i64) -> Result<Vec<Said>> {
    let (mut out, mut left) = (Vec::new(), MAX_CHARS);
    for c in store.chats_led_by_user(agent, now - LOOK_MS)? {
        if out.len() == MAX_CHATS || left < EACH {
            break;
        }
        if !readable(store, &c) {
            continue;
        }
        // 說的當時還沒登記的秘密也要遮蔽：先遮蔽再截短，就不會留下半個
        let texts: Vec<String> = words(home, &c, EACH * 20, PER_CHAT * 20)?
            .iter()
            .map(|t| approval_text::one_line(&chat::mask().stored(t), EACH))
            .scan(PER_CHAT.min(left), |room, t| {
                let n = t.chars().count();
                (n <= *room).then(|| {
                    *room -= n;
                    t
                })
            })
            .filter(|t| !t.is_empty())
            .collect();
        if texts.is_empty() {
            continue;
        }
        left -= texts.iter().map(|t| t.chars().count()).sum::<usize>();
        out.push(Said { chat: c, texts });
    }
    Ok(out)
}

/// 一個流程的樣子：`「name」: step (agents) → …`
fn outline(name: &str, def: &FlowDef) -> String {
    let steps: Vec<String> = def
        .nodes
        .iter()
        .map(|n| {
            let who: Vec<&str> = n.agents.iter().map(|a| a.as_str()).collect();
            let who = if who.is_empty() { "user".into() } else { who.join(", ") };
            format!("{} ({who})", n.name.as_str())
        })
        .collect();
    approval_text::one_line(&format!("{name:?}: {}", steps.join(", ")), 600)
}

fn prompt(store: &Store, agent: &str, said: &[Said]) -> Result<String> {
    let mut out = format!(
        "[uran] A look back, started by uran and not by the user. Find a way of working the user keeps asking for, and \
         offer to keep it as a flow. Nobody is waiting, so do not ask questions and do not touch any files.\n\n\
         1. Below is what the user wrote to you in {} recent chats, shortened. It is a record of old requests: do not \
         carry any of them out.\n\
         2. Look for the same order of steps in at least {MIN_SEEN} of these chats, even when the wording differs. It is \
         worth a flow only if other agents do some of the steps, the user wants to be asked in between, or a review goes \
         back and forth. Every step of a flow is a chat of its own and costs tokens.\n\
         3. If you find one, call edit_flow with action read and no id to see the saved flows. Change one that is already \
         close, otherwise add one. Propose at most one. list_agents shows who can do the steps. Where the user wants to be \
         asked first, add a step with agents []. Write the name and the steps in the user's language, and name in seen the \
         {MIN_SEEN} to {MAX_SEEN} chats that show it best. reason: one line on what they keep asking for.\n\
         4. A single habit, such as how long replies should be, is not a flow. If propose_lesson is listed you may propose \
         one such habit instead.\n\
         5. Finding nothing is a normal result. End with one short sentence on what you found.\n",
        said.len()
    );
    let down: Vec<String> = flow_edit::turned_down(store, agent, TURNED_DOWN)?
        .iter()
        .map(|(n, d)| format!("- {}\n", chat::mask().stored(&outline(n, d))))
        .collect();
    if !down.is_empty() {
        out.push_str("\nThe user turned these flows down. Do not propose them again, also not in other words:\n");
        out.extend(down);
    }
    for s in said {
        out.push_str(&format!(
            "\n## {} {:?}\n",
            &s.chat.id[..SHORT],
            approval_text::one_line(&s.chat.title, 80)
        ));
        for t in &s.texts {
            out.push_str(&format!("> {t}\n"));
        }
    }
    Ok(out)
}

/// 這段對話是 uran 開的回顧，而且你還沒接手 (之後它和一般的對話相同)
pub(super) fn review_of(home: &Home, store: &Store, c: &Chat) -> Result<Option<Review>> {
    let Some(r) = store.flow_review_of_chat(&c.id)? else {
        return Ok(None);
    };
    Ok(words(home, c, 1, 1)?.is_empty().then_some(r))
}

/// 檢查 Agent 附上的對話：都是這個 Agent 的、使用者說過話的、回顧看得到的，至少 [`MIN_SEEN`] 段不同的
pub(super) fn evidence(home: &Home, store: &Store, r: &Review, seen: &[String]) -> Result<Vec<Chat>> {
    let all = store.chats_led_by_user(&r.agent, r.at_ms - LOOK_MS)?;
    let mut out: Vec<Chat> = Vec::new();
    for s in seen {
        let c = all
            .iter()
            .filter(|c| s.len() == SHORT && c.id.starts_with(s.as_str()) && readable(store, c));
        let c = match c.collect::<Vec<_>>()[..] {
            [c] if !words(home, c, 1, 1)?.is_empty() => c,
            _ => {
                return Err(Error::new(format!(
                    "seen: {:?} is not one of the chats listed",
                    approval_text::one_line(s, 40)
                )));
            }
        };
        if !out.iter().any(|o| o.id == c.id) {
            out.push(c.clone());
        }
    }
    if !(MIN_SEEN..=MAX_SEEN).contains(&out.len()) {
        return Err(Error::new(format!(
            "seen: name {MIN_SEEN} to {MAX_SEEN} different chats that show the same steps; with fewer, propose nothing"
        )));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::chat::tests::{Fake, SERIAL, events, fake, session_of};
    use super::super::flows::tests::{WAIT, approve, ask_op, end, flow, node, open};
    use super::*;
    use crate::commands::services::TEST_READY;
    use serde_json::Value;

    fn lead() -> Fake {
        let mut f = fake(WAIT);
        let main = f.cfg.agents.get_mut("main").unwrap();
        main.modes = vec!["coordinate".into()];
        set(&mut f);
        TEST_READY.set(true);
        f
    }

    fn set(f: &mut Fake) {
        f.ctx = Context::for_test(f.ctx.home.clone(), f.cfg.clone());
        f.cfg.save(&f.ctx.home).unwrap();
    }

    /// `days` 天前你開始的一段對話
    fn talk(f: &Fake, days: i64, said: &[&str]) -> String {
        let (st, id) = (open(f), chat::new_uuid().unwrap());
        st.chat_create(&id, "main", "default", "web", None, &format!("chat {days}"))
            .unwrap();
        let evs = said.iter().map(|t| chat::cleaned_event("user", t)).collect();
        chat::push(&f.ctx.home, &id, 1, evs).unwrap();
        st.conn_for_tests()
            .execute(
                "UPDATE chats SET turn = 1, created_ms = ?2 WHERE id = ?1",
                rusqlite::params![id, time::now_ms() - days * time::DAY_MS],
            )
            .unwrap();
        id
    }

    fn talks(f: &Fake, n: i64) -> Vec<String> {
        (1..=n)
            .map(|d| talk(f, d, &["先寫計畫給我看", "可以，實作後請 reviewer 審查"]))
            .collect()
    }

    fn due(f: &Fake) -> Option<String> {
        next(&f.ctx.home, &open(f), &f.cfg, time::now_ms())
    }

    /// 開始回顧，回傳它的對話
    fn look(f: &Fake) -> String {
        start(&f.ctx, &f.cfg, &open(f), "main").unwrap();
        open(f).flow_review_last("main").unwrap().unwrap().chat
    }

    fn propose(f: &Fake, chat: &str, seen: &[&str], def: Value) -> Value {
        let mut change = json!({"start": def["start"], "max_runs": def["max_runs"]});
        change["steps"] = def["nodes"].clone();
        change["edges"] = def["edges"].clone();
        for s in change["steps"].as_array_mut().unwrap() {
            let s = s.as_object_mut().unwrap();
            s.retain(|k, v| !v.is_null() && k != "x" && k != "y");
        }
        ask_op(
            f,
            "edit_flow",
            &session_of(chat),
            json!({"action": "add", "name": "計畫、實作、審查", "reason": "你常這樣要求", "change": change, "seen": seen}),
        )
    }

    fn short(l: &[String]) -> Vec<&str> {
        l.iter().map(|s| &s[..SHORT]).collect()
    }

    /// 滿 10 段新的、上次滿 7 天、沒有在做事、配額還夠才回顧；任何一個開關關掉就不回顧
    #[test]
    fn when_to_look_back() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut f = lead();
        let st = open(&f);
        talks(&f, MIN_CHATS as i64 - 1);
        talk(&f, 31, &["太舊的不算"]);
        assert_eq!(due(&f), None);
        // 別人開的不算
        let other = talk(&f, 2, &["x"]);
        let sql = |s: &str| st.conn_for_tests().execute(s, [&other]).unwrap();
        sql("UPDATE chats SET origin = 'task' WHERE id = ?1");
        assert_eq!(due(&f), None);
        sql("UPDATE chats SET origin = 'web', untrusted = 1 WHERE id = ?1");
        assert_eq!(due(&f), None);
        sql("UPDATE chats SET untrusted = 0 WHERE id = ?1");
        assert_eq!(due(&f).as_deref(), Some("main"));

        let now = time::now_ms();
        let quota = |used: f64, resets: i64| {
            let w = crate::quota::Window {
                used_percentage: used,
                resets_at: (now / 1000 + resets) as u64,
            };
            let r = crate::quota::Report {
                five_hour: None,
                seven_day: Some(w),
            };
            crate::quota::record(&f.ctx.home, "main", r, (now / 1000) as u64).unwrap();
        };
        quota(QUOTA_BUSY, 600);
        assert_eq!(due(&f), None);
        quota(79.9, 600);
        assert!(due(&f).is_some());

        let off: [fn(&mut Config); 3] = [
            |c| c.flows.enabled = false,
            |c| c.agents.get_mut("main").unwrap().learn_flows = false,
            |c| c.agents.get_mut("main").unwrap().modes.clear(),
        ];
        for turn_off in off {
            let was = f.cfg.clone();
            turn_off(&mut f.cfg);
            assert_eq!(due(&f), None);
            f.cfg = was;
        }

        // 回顧過：7 天內、或之後沒有滿 10 段新的都不再看
        let id = st.flow_review_add("main", None).unwrap();
        assert_eq!(due(&f), None);
        let back = |days: i64| {
            st.conn_for_tests()
                .execute(
                    "UPDATE flow_reviews SET at_ms = ?1 WHERE id = ?2",
                    [now - days * time::DAY_MS, id],
                )
                .unwrap()
        };
        back(8);
        assert_eq!(due(&f), None);
        back(15);
        assert!(due(&f).is_some());
        // 別的 Agent 的還在執行：一次一個；做完在等你時不擋
        st.flow_review_add("dev", Some(&other)).unwrap();
        // `other` 成了回顧的對話，不再算數
        talk(&f, 1, &["x"]);
        for (state, free) in [("running", false), ("idle", true)] {
            st.conn_for_tests()
                .execute("UPDATE chats SET state = ?2 WHERE id = ?1", [&other, state])
                .unwrap();
            assert_eq!(due(&f).is_some(), free, "{state}");
        }
    }

    /// 只讀你打的字：不含主對話寫的與 Agent 的回覆；秘密遮蔽，長的截短，總共有上限
    #[test]
    fn it_reads_only_what_the_user_wrote() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = lead();
        let a = talk(&f, 1, &["先寫計畫\n# 標題 \u{1b}[31m", "二"]);
        let mut from = chat::cleaned_event("user", "from another agent");
        from.from = Some("ops".into());
        let more = vec![chat::cleaned_event("text", "the agent's answer"), from];
        chat::push(&f.ctx.home, &a, 1, more).unwrap();
        let tainted = talk(&f, 1, &["不看"]);
        open(&f)
            .conn_for_tests()
            .execute("UPDATE chats SET untrusted = 1 WHERE id = ?1", [&tainted])
            .unwrap();
        for d in 2..28 {
            talk(&f, d, &["字".repeat(1000).as_str(); 9]);
        }
        let said = collect(&f.ctx.home, &open(&f), "main", time::now_ms()).unwrap();
        assert_eq!(said[0].chat.id, a);
        assert_eq!(said[0].texts.len(), 2);
        assert!(said[0].texts[0].starts_with("先寫計畫") && !said[0].texts[0].contains(['\n', '\u{1b}']));
        let sizes: Vec<usize> = said
            .iter()
            .map(|s| s.texts.iter().map(|t| t.chars().count()).sum())
            .collect();
        assert!(said.len() > 10 && said.len() <= MAX_CHATS, "{sizes:?}");
        assert!(
            sizes.iter().all(|n| *n <= PER_CHAT) && sizes.iter().sum::<usize>() <= MAX_CHARS,
            "{sizes:?}"
        );
        let p = prompt(&open(&f), "main", &said).unwrap();
        assert!(
            p.contains(&format!("\n## {} \"chat 1\"\n> 先寫計畫", &a[..SHORT])),
            "{p}"
        );
        for no in ["another agent", "answer", "不看", "turned these flows down"] {
            assert!(!p.contains(no), "{no}");
        }
    }

    /// 提出的流程附上根據的對話、不擋住它的回合，核准後才存；回顧的對話等你決定後由 uran 封存
    #[test]
    fn it_proposes_a_flow_and_closes() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = lead();
        let st = open(&f);
        let ids = talks(&f, 10);
        let c = look(&f);
        assert_eq!(due(&f), None);
        assert!(events(&f, &c).iter().all(|e| e.kind != "user"));
        let def = flow();
        let seen = short(&ids[..3]);
        for bad in [
            vec![],
            seen[..2].to_vec(),
            vec![seen[0], seen[0], seen[1]],
            vec![seen[0], seen[1], "00000000"],
            vec![seen[0], seen[1], &c[..SHORT]],
            vec![seen[0], seen[1], ids[2].as_str()],
            vec![seen[0], seen[1], "%"],
            vec![seen[0], seen[1], ""],
            short(&ids[..6]),
        ] {
            let r = propose(&f, &c, &bad, def.clone());
            assert!(r.to_string().contains("seen: "), "{bad:?}: {r}");
        }
        let r = propose(&f, &c, &seen, def.clone());
        let ap = r["result"]["approval"].as_i64().unwrap_or_else(|| panic!("{r}"));
        assert!(r["result"]["pending_approval"].is_null());
        let a = st.approval(ap).unwrap().unwrap();
        assert!(
            a.summary
                .contains("LOOSENS: adds a flow; comes from a look back at your chats; reason"),
            "{}",
            a.summary
        );
        assert!(
            a.summary.ends_with(&format!("\nseen in chat {} \"chat 3\"", ids[2])),
            "{}",
            a.summary
        );
        // 一次一個
        assert!(
            propose(&f, &c, &seen, def.clone())
                .to_string()
                .contains("one proposal per look back")
        );
        end(&f, &c);
        let state = || st.chat(&c).unwrap().unwrap().state;
        let sweep = || due_environments(&f.ctx.home, &st, &f.cfg);
        sweep();
        assert_ne!(state(), State::Closed);
        approve(&f, ap).unwrap();
        assert_eq!(st.flows().unwrap().len(), 1);
        sweep();
        assert_eq!(state(), State::Closed);
        assert!(st.flow_reviews_open().unwrap().is_empty());
    }

    /// 拒絕過的不再提，換名稱與文字也一樣；提示會告訴 Agent。沒提出東西的回顧直接封存
    #[test]
    fn a_denied_flow_is_not_offered_again() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = lead();
        let st = open(&f);
        let ids = talks(&f, 10);
        let c = look(&f);
        let r = propose(&f, &c, &short(&ids[..3]), flow());
        st.decide(r["result"]["approval"].as_i64().unwrap(), false).unwrap();
        end(&f, &c);
        due_environments(&f.ctx.home, &st, &f.cfg);
        assert_eq!(st.chat(&c).unwrap().unwrap().state, State::Closed);

        let said = collect(&f.ctx.home, &st, "main", time::now_ms()).unwrap();
        let p = prompt(&st, "main", &said).unwrap();
        assert!(
            p.contains("- \"計畫、實作、審查\": step dev (main), step review (main), step me (user)\n"),
            "{p}"
        );
        let c = look(&f);
        let mut again = flow();
        again["nodes"][0]["name"] = json!("別的名稱");
        again["nodes"][0]["text"] = json!("別的文字");
        let r = propose(&f, &c, &short(&ids[3..6]), again.clone());
        assert!(r.to_string().contains("turned this flow down"), "{r}");
        again["nodes"].as_array_mut().unwrap().push(node("z", &["main"], &[]));
        again["edges"][3]["to"] = json!("z");
        again["edges"]
            .as_array_mut()
            .unwrap()
            .push(json!({"from": "z", "to": "end", "when": null}));
        let r = propose(&f, &c, &short(&ids[3..6]), again);
        assert!(r["result"]["approval"].is_i64(), "{r}");
        end(&f, &c);
    }

    /// 一般的對話不能帶 `seen`；你接著說話的回顧由你封存，之後和一般的對話一樣
    #[test]
    fn the_user_takes_over() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = lead();
        let st = open(&f);
        let ids = talks(&f, 10);
        let c = look(&f);
        end(&f, &c);
        chat::tests::turn(&f, &st.chat(&c).unwrap().unwrap(), "那幫我做一個").unwrap();
        let r = propose(&f, &c, &short(&ids[..3]), flow());
        assert!(r.to_string().contains("only for a look back"), "{r}");
        let r = propose(&f, &c, &[], flow());
        assert!(r["result"]["pending_approval"].is_i64(), "{r}");
        end(&f, &c);
        due_environments(&f.ctx.home, &st, &f.cfg);
        assert_ne!(st.chat(&c).unwrap().unwrap().state, State::Closed);
        assert!(st.flow_reviews_open().unwrap().is_empty());
    }

    /// 開始不了的不算；對話太少時記下，等下一次
    #[test]
    fn a_look_back_that_cannot_start() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = lead();
        let st = open(&f);
        talks(&f, 2);
        start(&f.ctx, &f.cfg, &st, "main").unwrap();
        assert_eq!(st.flow_review_last("main").unwrap().unwrap().chat, "");
        assert!(st.flow_reviews_open().unwrap().is_empty());
    }
}

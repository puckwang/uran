//! Agent 發的通知 (MCP 的 `notify_user`，docs/mcp-tools.md)：存進 `notices`，由開著的 WebUI 讀取並跳出瀏覽器通知。
//! 不連外；瀏覽器有沒有顯示，core 不知道。

use serde::Deserialize;
use serde_json::{Value, json};

use super::threads::{Origin, calling_chat};
use super::{chat, web_chats};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::Home;
use crate::tasks::{AGENT_NOTICE, Store, clean_preview};
use crate::time;

/// 內容的上限 (字元，miranda 相同)
pub const MAX_MESSAGE: usize = 200;
/// 每個 Agent 每小時的上限
pub const PER_HOUR: i64 = 10;
/// 所有 Agent 合計每小時的上限：名稱沒有認證，換名稱不能多發
const TOTAL_PER_HOUR: i64 = 30;
const HOUR_MS: i64 = 3_600_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    message: String,
}

/// `notify_user`：請求要來自 Agent 所屬 (對話中為那個回合) 的 Environment。
/// `environment`：對話以外的請求所屬的 Environment (`Env::request_environment`)
pub fn notify_user(
    store: &Store,
    home: &Home,
    cfg: &Config,
    from: &Origin,
    environment: Result<String>,
    args: Value,
) -> Result<Value> {
    let a: Args = serde_json::from_value(args).map_err(|e| Error::new(format!("invalid arguments: {e}")))?;
    // 開 session 時就會登記：沒登記的名稱是冒用的，不套用預設值
    let Some(entry) = cfg.agents.get(from.agent) else {
        return Err(Error::new(format!("no agent named {} is registered", from.agent)));
    };
    if !entry.notifies() {
        return Err(Error::new(format!(
            "the user turned notifications off (agents.{}.notify); write it in your reply instead",
            from.agent
        )));
    }
    let (chat, untrusted) = if chat::live_turn(from.agent, from.session).is_some() {
        let c = calling_chat(store, cfg, from)?;
        // 對話開始的任務、在對話中自己接手的任務，或不知道在哪裡接手的任務
        let untrusted = web_chats::continues_untrusted(store, &c)?
            || store.took_untrusted(from.session, Some(&c.id))?
            || store.has_unplaced_untrusted(from.agent)?;
        (Some(c.id), untrusted)
    } else {
        let want = crate::agents::ip_of(&cfg.environments, &environment?);
        if want.is_none() || from.source != want.as_deref() {
            return Err(Error::new("notify_user only works from your own Environment"));
        }
        // 不是執行中的回合：session 由 agent 自己帶，可以亂填。這個 Agent 有不受信任的任務或對話就當作不受信任
        let untrusted = store.has_untrusted_work(from.agent)? || store.took_untrusted(from.session, None)?;
        (None, untrusted)
    };
    let raw = a.message.trim();
    if raw.chars().count() > MAX_MESSAGE {
        return Err(Error::new(format!("message must be at most {MAX_MESSAGE} characters")));
    }
    let text = one_line_masked(raw);
    if text.is_empty() {
        return Err(Error::new("message must not be blank"));
    }
    // 次數的檢查到記下之間一次一個 (同時的呼叫不能都通過檢查)
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let since = time::now_ms() - HOUR_MS;
    if store.notices_starting(from.agent, AGENT_NOTICE, "", since)? >= PER_HOUR {
        return Err(Error::new(format!(
            "at most {PER_HOUR} notifications per hour; write it in your reply instead"
        )));
    }
    if store.agent_notices_since(since)? >= TOTAL_PER_HOUR {
        return Err(Error::new(format!(
            "all agents together sent {TOTAL_PER_HOUR} notifications in the last hour (the limit); write it in your reply instead"
        )));
    }
    crate::audit::Audit::open_host(&home.root)
        .and_then(|log| {
            log.try_record(
                "notify",
                json!({"via": "agent", "agent": from.agent, "chat": chat, "untrusted": untrusted,
                       "sha256": crate::assets::sha256_hex(text.as_bytes())}),
            )
        })
        .map_err(|_| Error::new("the audit log cannot be written, so the notification was not sent"))?;
    store.notice_from_agent(from.agent, &text, chat.as_deref(), untrusted)?;
    Ok(json!({"notified": true}))
}

/// 遮蔽已知的秘密並合成一行。合併空白的前後各比對一次：秘密本身可能有連續空白，agent 也可能多打空白；
/// 控制、bidi、零寬字元先去掉，拆開的也比對得到
fn one_line_masked(raw: &str) -> String {
    let bare: String = raw
        .chars()
        .filter(|c| c.is_whitespace() || !crate::sanitize::is_unsafe(*c))
        .collect();
    let line = clean_preview(&chat::masked_title(&bare), MAX_MESSAGE);
    clean_preview(&chat::masked_title(&line), MAX_MESSAGE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::{AgentEntry, DEFAULT_ENV, ip_of};

    const SESSION: &str = "7777777777777777";
    const CHAT: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

    struct Fx {
        _t: tempfile::TempDir,
        home: Home,
        store: Store,
        cfg: Config,
        ip: String,
    }

    fn fx() -> Fx {
        let t = tempfile::tempdir().unwrap();
        let home = Home::open_at(&t.path().join("u")).unwrap();
        let store = Store::open(&home).unwrap();
        let mut cfg = Config::default();
        for n in ["dev", "other"] {
            cfg.agents.insert(n.into(), AgentEntry::default());
        }
        let ip = ip_of(&cfg.environments, DEFAULT_ENV).unwrap();
        Fx {
            _t: t,
            home,
            store,
            cfg,
            ip,
        }
    }

    impl Fx {
        fn from(&self, agent: &str, session: &str, source: Option<&str>, args: Value) -> Result<Value> {
            let from = Origin {
                agent,
                session,
                source,
                host: None,
            };
            notify_user(&self.store, &self.home, &self.cfg, &from, Ok(DEFAULT_ENV.into()), args)
        }

        fn send(&self, agent: &str, message: &str) -> Result<Value> {
            self.from(agent, "", Some(&self.ip), json!({"message": message}))
        }

        fn chat(&self, agent: &str) {
            self.store
                .chat_create(CHAT, agent, DEFAULT_ENV, "web", None, "修登入")
                .unwrap();
            chat::fake_turn_for_test(agent, SESSION, CHAT, DEFAULT_ENV);
        }

        fn untrusted_task(&self) -> i64 {
            let ext = crate::tasks::External {
                kind: "mr".into(),
                project_id: 1,
                iid: 1,
                note_id: None,
                author: "x".into(),
                web_url: "https://gitlab.example/g/p/-/merge_requests/1".into(),
                path: "g/p".into(),
                creator: "x".into(),
            };
            self.store.add_external("MR", "", "gitlab", "k", &ext, true).unwrap().0
        }

        fn audits(&self) -> usize {
            std::fs::read_dir(self.home.root.join(crate::audit::HOST_DIR))
                .map(|d| {
                    d.filter_map(|e| std::fs::read_to_string(e.ok()?.path()).ok())
                        .map(|s| s.matches("\"notify\"").count())
                        .sum()
                })
                .unwrap_or(0)
        }
    }

    #[test]
    fn a_notification_is_stored_with_its_chat() {
        let f = fx();
        f.chat("dev");
        let r = f.from("dev", SESSION, Some(&f.ip), json!({"message": " 測試全過 "}));
        assert_eq!(r.unwrap(), json!({"notified": true}));
        f.send("other", "terminal").unwrap();
        let n = f.store.notices(10).unwrap();
        assert_eq!((n[1].agent.as_str(), n[1].kind.as_str()), ("dev", AGENT_NOTICE));
        assert_eq!(n[1].text, "測試全過");
        assert_eq!(n[1].chat.as_deref(), Some(CHAT));
        assert_eq!(n[1].chat_title.as_deref(), Some("修登入"));
        assert!(!n[1].untrusted);
        assert_eq!((n[0].chat.as_deref(), n[0].chat_title.as_deref()), (None, None));
        // 一般的「要注意」不含它，另外計數
        assert!(f.store.notices_alert(0).unwrap().is_none());
        assert_eq!(f.store.notices_unread(&[AGENT_NOTICE], 0).unwrap().unwrap().0, 2);
        assert_eq!(f.audits(), 2);
    }

    /// 來源不是自己的 Environment、關閉、參數不對、內容不合規則：拒絕，不留通知與稽核
    #[test]
    fn refused_requests_leave_nothing_behind() {
        let mut f = fx();
        f.chat("dev");
        f.cfg.agents.get_mut("other").unwrap().notify = Some(false);
        let msg = json!({"message": "x"});
        for (agent, session, source) in [
            ("dev", "", None),
            ("dev", "", Some("10.0.0.1")),
            ("dev", SESSION, None),
            // 有執行中的回合但來源不符：不退回成終端機的 session
            ("dev", SESSION, Some("10.0.0.1")),
            ("other", "", Some(f.ip.as_str())),
        ] {
            assert!(
                f.from(agent, session, source, msg.clone()).is_err(),
                "{agent} {session} {source:?}"
            );
        }
        let off = f.send("other", "x").unwrap_err().to_string();
        assert!(off.contains("agents.other.notify"), "{off}");
        for bad in [
            json!({}),
            json!({"message": ""}),
            json!({"message": " \n "}),
            json!({"message": "\u{200b}\u{202e}"}),
            json!({"message": "字".repeat(MAX_MESSAGE + 1)}),
            json!({"message": "x", "url": "https://evil.example"}),
            json!({"message": "x", "agent": "other"}),
            json!({"message": ["x"]}),
        ] {
            assert!(f.from("dev", "", Some(&f.ip), bad.clone()).is_err(), "{bad}");
        }
        assert!(f.store.notices(10).unwrap().is_empty());
        assert_eq!(f.audits(), 0);
        f.send("dev", &"字".repeat(MAX_MESSAGE)).unwrap();
    }

    #[test]
    fn text_is_one_clean_line_without_known_secrets() {
        let f = fx();
        chat::add_secret("notify-secret-value-123");
        chat::add_secret("correct  horse\u{3000} battery");
        for m in [
            "key notify-secret-value-123 done",
            "key notify-secret\u{200b}-value-123 done",
            "key correct  horse\u{3000} battery done",
            "key correct \u{200b} horse\u{3000} battery done",
            "key notify-secret\u{202e}-value-\u{feff}123 done",
        ] {
            f.send("dev", m).unwrap();
            let t = f.store.notices(1).unwrap().remove(0).text;
            assert!(!t.contains("notify-secret-value-123") && !t.contains("horse"), "{t}");
            assert!(t.starts_with("key ") && t.ends_with(" done"), "{t}");
        }
        f.send("dev", "a\r\nb\u{1b}[31m\u{2066}c").unwrap();
        assert_eq!(f.store.notices(1).unwrap()[0].text, "a b[31mc");
    }

    #[test]
    fn untrusted_work_is_marked() {
        let f = fx();
        f.chat("dev");
        let send = |session: &str| {
            f.from("dev", session, Some(&f.ip), json!({"message": "x"})).unwrap();
            f.store.notices(1).unwrap()[0].untrusted
        };
        assert!(!send(SESSION) && !send(""));
        // 任務找不到的對話視為不受信任
        let (chat, session) = ("1f8fad5b-d9cb-469f-a165-70867728950e", "8888888888888888");
        f.store
            .chat_create(chat, "dev", DEFAULT_ENV, "task", Some(9999), "t")
            .unwrap();
        chat::fake_turn_for_test("dev", session, chat, DEFAULT_ENV);
        assert!(send(session));
        assert!(!send(SESSION), "other chats are not affected");
        // 同一個 Agent 不帶或亂填 session：不能躲過
        assert!(send("") && send("9999999999999999"));
    }

    /// 對話中自己接手不受信任的任務 (完成後仍算)；別的 Agent 不受影響
    #[test]
    fn claiming_an_untrusted_task_in_a_chat_marks_it() {
        let f = fx();
        f.chat("dev");
        let id = f.untrusted_task();
        f.store.note_claimant(id, SESSION, Some(CHAT)).unwrap();
        f.from("dev", SESSION, Some(&f.ip), json!({"message": "x"})).unwrap();
        assert!(f.store.notices(1).unwrap()[0].untrusted);
        // 任務沒有 claim 中 (已完成)，改以空白或亂填的 session 呼叫：不能躲過
        for session in ["", "9999999999999999"] {
            f.from("dev", session, Some(&f.ip), json!({"message": "x"})).unwrap();
            assert!(f.store.notices(1).unwrap()[0].untrusted, "{session:?}");
        }
        f.send("other", "x").unwrap();
        assert!(!f.store.notices(1).unwrap()[0].untrusted);
    }

    /// 終端機的 session 做完不受信任的任務：不帶或換 session 也仍標示
    #[test]
    fn a_finished_untrusted_task_still_counts_without_its_session() {
        let f = fx();
        let id = f.untrusted_task();
        f.store.claim(id, "dev").unwrap();
        let flagged = |agent: &str| {
            f.send(agent, "x").unwrap();
            f.store.notices(1).unwrap()[0].untrusted
        };
        // 提問與送回佇列會清掉 claimed_by
        f.store.ask(id, "dev", "Which one?").unwrap();
        assert_eq!(f.store.get(id).unwrap().unwrap().claimed_by, None);
        assert!(flagged("dev"));
        // 改名後仍算 (再改一次也是)
        f.store.rename_agent("dev", "tmp", "user").unwrap();
        f.store.rename_agent("tmp", "other", "user").unwrap();
        assert!(flagged("other"));
        // 超過 24 小時不算
        f.store
            .conn_for_tests()
            .execute("UPDATE tasks SET updated_ms = 1", [])
            .unwrap();
        assert!(!flagged("dev") && !flagged("other"));
    }

    /// 接手的對話沒記下來 (相關 MR 只盡力記)：對話中也視為不受信任；記在別的對話的不影響
    #[test]
    fn an_untrusted_task_claimed_somewhere_unknown_marks_every_chat() {
        let f = fx();
        f.chat("dev");
        let id = f.untrusted_task();
        f.store.claim(id, "dev").unwrap();
        let flagged = || {
            f.from("dev", SESSION, Some(&f.ip), json!({"message": "x"})).unwrap();
            f.store.notices(1).unwrap()[0].untrusted
        };
        assert!(flagged());
        f.store.note_claimant(id, "5555555555555555", None).unwrap();
        assert!(!flagged());
        // 提問會清掉 claimed_by；別人接手時的紀錄不算到它頭上
        let again = |agent: &str| {
            f.store
                .ask(id, if agent == "dev" { "other" } else { "dev" }, "Which one?")
                .unwrap();
            f.store
                .conn_for_tests()
                .execute("UPDATE tasks SET held = 0, assignee = NULL", [])
                .unwrap();
            f.store.claim(id, agent).unwrap();
        };
        again("other");
        assert!(!flagged());
        again("dev");
        assert!(flagged());
        again("other");
        f.store.note_claimant(id, "6666666666666666", None).unwrap();
        assert!(flagged());
        // 任務回合：知道在哪裡
        let sql = |q: &str| f.store.conn_for_tests().execute(q, []).unwrap();
        sql("DELETE FROM events WHERE event = 'claim' OR event LIKE 'claimed in %'");
        sql("UPDATE tasks SET status = 'queued', claimed_by = NULL, assignee = NULL");
        f.store.claim(id, "dev").unwrap();
        assert!(flagged());
        f.store.auto_run_start("dev", id, "4444444444444444").unwrap();
        assert!(!flagged());
        sql("DELETE FROM auto_runs");
        assert!(flagged());
        // Thread 的任務：知道在哪段對話，不影響別的對話
        sql("UPDATE tasks SET chat_id = '1f8fad5b-d9cb-469f-a165-70867728950e'");
        assert!(!flagged());
    }

    #[test]
    fn a_completed_untrusted_task_still_counts() {
        let f = fx();
        let id = f.untrusted_task();
        f.store.claim(id, "dev").unwrap();
        f.store.complete(id, "dev", crate::tasks::Status::Done, "ok").unwrap();
        f.send("dev", "x").unwrap();
        assert!(f.store.notices(1).unwrap()[0].untrusted);
        f.send("other", "x").unwrap();
        assert!(!f.store.notices(1).unwrap()[0].untrusted);
    }

    /// 任務回合中另外接手的任務只記 session：同一段對話之後的回合仍算
    #[test]
    fn claiming_an_untrusted_task_in_a_run_marks_later_turns() {
        let f = fx();
        f.chat("dev");
        let first = "7777777777777777";
        let own = f.store.add("t", "", "user").unwrap();
        let run = f.store.auto_run_start("dev", own, first).unwrap();
        f.store.auto_run_chat(run, CHAT).unwrap();
        let id = f.untrusted_task();
        f.store.note_claimant(id, first, Some(CHAT)).unwrap();
        assert!(!f.store.chat(CHAT).unwrap().unwrap().untrusted);
        for session in [SESSION, "", "9999999999999999"] {
            f.from("dev", session, Some(&f.ip), json!({"message": "x"})).unwrap();
            assert!(f.store.notices(1).unwrap()[0].untrusted, "{session:?}");
        }
    }

    /// Agent 發得再多，也不會擠掉其他通知 (保留與列出都分開算)
    #[test]
    fn agent_notices_never_push_out_warnings() {
        let f = fx();
        f.store.notice_add("dev", "secret_pushed", "leak", None).unwrap();
        for _ in 0..=crate::tasks::MAX_NOTICES {
            f.store.notice_from_agent("dev", "x", None, false).unwrap();
        }
        let list = f.store.notices(100).unwrap();
        assert_eq!(list.len(), 101);
        assert_eq!(list[100].kind, "secret_pushed");
        assert!(list.windows(2).all(|w| w[0].id > w[1].id));
        assert_eq!(
            f.store.notices(1000).unwrap().len() as i64,
            crate::tasks::MAX_NOTICES + 1
        );
        assert!(f.store.notices_alert(0).unwrap().is_some());
    }

    /// 每個 Agent 10 則、合計 30 則；換名稱不能超過合計
    #[test]
    fn notifications_are_limited_per_hour() {
        let mut f = fx();
        for i in 0..PER_HOUR {
            f.send("dev", &format!("m{i}")).unwrap();
        }
        let e = f.send("dev", "x").unwrap_err().to_string();
        assert!(e.contains("at most 10 notifications per hour"), "{e}");
        for i in 0..(TOTAL_PER_HOUR - PER_HOUR) {
            let name = format!("a{i}");
            let e = f.send(&name, "x").unwrap_err().to_string();
            assert!(e.contains("no agent named"), "unregistered: {e}");
            f.cfg.agents.insert(name.clone(), AgentEntry::default());
            f.send(&name, "x").unwrap();
        }
        let e = f.send("other", "x").unwrap_err().to_string();
        assert!(e.contains("all agents together"), "{e}");
        assert_eq!(f.store.notices(100).unwrap().len(), 30);
        assert_eq!(f.audits(), 30);
    }
}

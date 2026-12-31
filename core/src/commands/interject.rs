//! 回合進行中的插話 (`docs/web/chats.md`)：Agent 做完一步 (PostToolUse) 時，hook 向 core 拿一般送出的訊息、
//! 主對話給 Thread 的訊息、Thread 的通知與其他 Thread 的訊息，以 `additionalContext` 交給 claude。
//!
//! 何時交、怎麼確認送達在 [`super::chat::offer`]；這裡只決定交什麼、怎麼寫。回合結束前沒交出去的照原本的方式成為下一個回合。

use std::collections::BTreeSet;

use super::threads::{self, Peers};
use super::{chat, lobby, slash};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::Home;
use crate::tasks::Store;
use crate::tasks::chats::{Chat, Queued};
use serde_json::{Value, json};
use uran_web_proto::chats::ChatEvent;

/// 一次最多帶多少 bytes (Claude Code 的 `additionalContext` 上限為 10,000 字元)
const ROOM: usize = 9_000;

const HEAD: &str = "[uran] New messages arrived while you were working. Stop here and read them before your next step. \
     If one changes or cancels what you are doing, follow it now; otherwise answer briefly and go on with your work.";
/// 標題與送達碼的長度
const FRAME: usize = 600;

const FROM_USER: &str = "Message from the user, typed in the uran WebUI just now:";
const LONG: &str = "[uran] A message that is too long to show here is waiting for you. Finish the current step and end \
     your turn: uran sends it as soon as the turn ends.";

/// `chat_inbox`：只給執行中的回合，而且請求來自它的 Environment 的容器 (agent 名稱與 session 可以偽造)
pub(super) fn op(
    store: &Store,
    home: &Home,
    cfg: &Config,
    agent: &str,
    session: &str,
    source: Option<&str>,
) -> Result<Value> {
    let Some((id, env)) = chat::live_turn(agent, session) else {
        return Ok(json!({"text": null}));
    };
    let want = crate::agents::ip_of(&cfg.environments, &env);
    if want.is_none() || source != want.as_deref() {
        return Err(Error::new(
            "this request does not come from the container of the chat turn",
        ));
    }
    let c = store.chat(&id)?.ok_or_else(|| Error::new("no such chat"))?;
    Ok(json!({"text": chat::offer(store, home, cfg, &c)?}))
}

const LONG_REQUEST: &str = "[uran] One of your threads stopped at a request that you may decide, but the request is too \
     long to show here. Finish the current step and end your turn: uran sends you the whole request as soon as the turn \
     ends.";

/// 要交給 claude 的一批訊息
pub(super) struct Offer {
    chat: String,
    /// 使用者或主對話的訊息 (先到的在前)
    messages: Vec<Queued>,
    /// `messages` 給 claude 的文字
    blocks: Vec<String>,
    /// Thread 的通知
    notes: Vec<i64>,
    updates: String,
    notice: Option<String>,
    peers: Peers,
    /// `peers` 給 claude 的文字
    said: String,
    /// 有放不下的訊息：請 Agent 結束回合
    long: bool,
    /// 同上，放不下的是 Thread 請它決定的請求
    long_request: bool,
    /// 請 Agent 檢討：這個回合的狀況 ([`super::improve`])；沒有時為空
    retro: Vec<String>,
}

/// 一則訊息：誰寫的與內容。`lobby`：大廳的對話，排入的 Agent 訊息是 @，不是主對話的
fn block_of(m: &Queued, lobby: bool) -> String {
    match &m.sender {
        None => format!("{FROM_USER}\n\n{}", m.text),
        Some(agent) if lobby => lobby::mentioned(agent, &m.text),
        Some(agent) => threads::relayed(agent, m.relay()),
    }
}

impl Offer {
    /// 現在可以交的；沒有時為 `None`。`skip` 是立即送出中的。`told` 記下已請 Agent 結束回合的長訊息
    /// (只提醒一次；Thread 的通知記為負的 id)
    pub fn collect(
        store: &Store,
        cfg: &Config,
        c: &Chat,
        home: &Home,
        skip: &BTreeSet<i64>,
        told: &mut BTreeSet<i64>,
    ) -> Option<Offer> {
        // 大廳關著：留著，再啟用時送達
        if lobby::paused(cfg, c) {
            return None;
        }
        let mut room = ROOM - FRAME;
        let mut long = false;
        let mut messages = Vec::new();
        let mut blocks = Vec::new();
        for mut m in store.inbox(&c.id).ok()?.into_iter().filter(|m| !skip.contains(&m.id)) {
            // `/名稱` 只有自己成為一句時才會展開：它與之後的留到回合結束
            if m.sender.is_none() && slash::is_command(store, home, &c.agent, &m.text) {
                break;
            }
            if m.sender.is_some() && lobby::is_lobby(c) {
                m.text = super::result_scan::from_agents(store, home, cfg, c, m.text);
            }
            let mut block = block_of(&m, lobby::is_lobby(c));
            if m.sender.is_none() || !lobby::is_lobby(c) {
                block += &slash::ask(store, home, &c.agent, &m.relay().shown(), false);
            }
            let size = block.len() + 2;
            if size > room {
                // 只是這次放不下的，下一個 tool 做完時再交；單獨也放不下的才請 Agent 結束回合
                long = size > ROOM - FRAME && told.insert(m.id);
                break;
            }
            room -= size;
            messages.push(m);
            blocks.push(block);
        }
        let ((notes, updates, notice), requests) = threads::pending_now(store, &c.id, room, ROOM - FRAME);
        // 喚醒到上限時，結束回合也收不到：不打斷
        let long_request = !requests.is_empty()
            && threads::wakes_left(store, cfg, c, crate::time::now_ms())
            && requests.into_iter().filter(|id| told.insert(-id)).count() > 0;
        let peers = Peers::pending(store, cfg, c, room.saturating_sub(updates.len()));
        // 只有不必喚醒的通知時不打擾：附在下一次
        let wakes = !notes.is_empty() && store.wake_chats().is_ok_and(|l| l.contains(&c.id));
        if messages.is_empty() && peers.is_empty() && !wakes && !long && !long_request {
            return None;
        }
        let heard = |text| super::result_scan::from_agents(store, home, cfg, c, text);
        let (updates, said) = (heard(updates), heard(peers.prompt()));
        Some(Offer {
            chat: c.id.clone(),
            messages,
            blocks,
            notes,
            updates,
            notice,
            peers,
            said,
            long,
            long_request,
            retro: Vec::new(),
        })
    }

    /// 只請 Agent 檢討，沒有訊息
    pub fn retro(chat: &str, about: Vec<String>) -> Offer {
        Offer {
            chat: chat.to_string(),
            messages: Vec::new(),
            blocks: Vec::new(),
            notes: Vec::new(),
            updates: String::new(),
            notice: None,
            peers: Peers::default(),
            said: String::new(),
            long: false,
            long_request: false,
            retro: about,
        }
    }

    pub fn retro_about(&self) -> Option<&[String]> {
        (!self.retro.is_empty()).then_some(self.retro.as_slice())
    }

    pub fn queue_ids(&self) -> impl Iterator<Item = i64> + '_ {
        self.messages.iter().map(|m| m.id)
    }

    /// 給 claude 的 `additionalContext`；`token` 出現在 claude 輸出的 hook 結果時才算送達
    pub fn text(&self, token: &str) -> String {
        let mut parts = Vec::new();
        if !self.messages.is_empty() || !self.updates.is_empty() || !self.peers.is_empty() {
            parts.push(HEAD.to_string());
        }
        parts.extend(self.blocks.iter().cloned());
        parts.extend(
            [self.updates.trim(), self.said.trim()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        );
        if self.long {
            parts.push(LONG.into());
        }
        if self.long_request {
            parts.push(LONG_REQUEST.into());
        }
        if !self.retro.is_empty() {
            parts.push(super::improve::ask(&self.retro));
        }
        format!("{}\n\n(delivery {token})", parts.join("\n\n"))
    }

    /// 已送達：從排入的移除，回傳要記在對話中的事件
    pub fn delivered(self, home: &Home, chat_id: &str) -> Vec<ChatEvent> {
        let store = match Store::open(home) {
            Ok(s) => s,
            Err(e) => {
                dlog!("chat {chat_id}: {}", crate::sanitize::terminal_safe(&e.0));
                return Vec::new();
            }
        };
        let mut out: Vec<ChatEvent> = self
            .messages
            .iter()
            .filter(|m| store.inbox_remove(&self.chat, m.id).unwrap_or(false))
            .map(|m| ChatEvent {
                from: m.sender.clone(),
                ..chat::cleaned_event("user", &m.relay().shown())
            })
            .collect();
        threads::attached(&store, &self.chat, &self.notes);
        let notice = threads::join_notices(self.notice, self.peers.notice());
        self.peers.delivered(&store, false);
        out.extend(notice.map(|n| chat::cleaned_event("notice", &n)));
        out
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::super::chat::tests::{Fake, SERIAL, events, fake, new_chat, settle, turn};
    use super::*;
    use crate::tasks::chats::Relay;

    /// 假的 claude：等 `out` 檔案出現就當成 claude 的輸出印出來，做完後等 stdin 關閉
    const WORKING: &str = r#"echo '{"type":"system","subtype":"init","skills":["review"]}'
while [ ! -e "$ARGS.out" ]; do sleep 0.05; done
cat "$ARGS.out"
echo '{"type":"result","subtype":"success","is_error":false,"result":"done"}'
cat >/dev/null"#;

    /// 收到中斷與一則訊息：先回報被中斷，收下訊息，再做完
    const INTERRUPTED: &str = r#"echo '{"type":"system","subtype":"init"}'
IFS= read -r stop; IFS= read -r said
printf '%s\n' "$stop" "$said" > "$ARGS.in"
id=${said#*\"uuid\":\"}; id=${id%%\"*}
echo '{"type":"result","subtype":"error_during_execution","is_error":true,"terminal_reason":"aborted_tools","result":""}'
echo '{"type":"system","subtype":"init"}'
echo "{\"type\":\"user\",\"isReplay\":true,\"uuid\":\"$id\",\"message\":{\"role\":\"user\",\"content\":\"x\"}}"
echo '{"type":"assistant","message":{"content":[{"type":"text","text":"on it"}]}}'
echo '{"type":"result","subtype":"success","is_error":false,"result":"done"}'
cat >/dev/null"#;

    /// 連續收到兩次中斷與訊息：各回報一次被中斷
    const INTERRUPTED_TWICE: &str = r#"echo '{"type":"system","subtype":"init"}'
IFS= read -r stop; IFS= read -r one; IFS= read -r stop; IFS= read -r two
for said in "$one" "$two"; do
id=${said#*\"uuid\":\"}; id=${id%%\"*}
echo '{"type":"result","subtype":"error_during_execution","is_error":true,"terminal_reason":"aborted_tools","result":""}'
echo "{\"type\":\"user\",\"isReplay\":true,\"uuid\":\"$id\",\"message\":{\"role\":\"user\",\"content\":\"x\"}}"
done
echo '{"type":"result","subtype":"success","is_error":false,"result":"done"}'
cat >/dev/null"#;

    fn session(id: &str) -> String {
        let start = Instant::now();
        loop {
            if let Some(s) = chat::turn_session(id) {
                return s;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn take(f: &Fake, agent: &str, session: &str, source: Option<&str>) -> Result<Option<String>> {
        let s = Store::open(&f.ctx.home).unwrap();
        op(&s, &f.ctx.home, &f.cfg, agent, session, source).map(|v| v["text"].as_str().map(str::to_string))
    }

    fn hook_line(text: &str) -> String {
        let output = json!({"hookSpecificOutput": {"hookEventName": "PostToolUse", "additionalContext": text}});
        json!({"type": "system", "subtype": "hook_response", "hook_event": "PostToolUse", "output": output.to_string()})
            .to_string()
    }

    /// 假的 claude 印出這些行 (先寫好再改名：不會只讀到一半)
    fn print(f: &Fake, lines: &str) {
        let tmp = f.args.with_extension("tmp");
        std::fs::write(&tmp, format!("{lines}\n")).unwrap();
        std::fs::rename(tmp, f.args.with_extension("out")).unwrap();
    }

    fn said(f: &Fake, id: &str) -> Vec<String> {
        let evs = events(f, id);
        let user = evs.iter().filter(|e| e.kind == "user");
        user.map(|e| e.text.clone().unwrap()).collect()
    }

    #[test]
    fn waiting_messages_reach_the_working_agent_once() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = fake(WORKING);
        let s = Store::open(&f.ctx.home).unwrap();
        let c = new_chat(&f);
        turn(&f, &c, "work").unwrap();
        let sess = session(&c.id);
        let ip = crate::agents::ip_of(&f.cfg.environments, "default").unwrap();
        assert_eq!(take(&f, "main", &sess, Some(&ip)).unwrap(), None, "nothing waits");
        let first = s.inbox_add(&c.id, "use port 8080", None).unwrap();
        s.inbox_add(&c.id, "and then stop", None).unwrap();
        // 偽造的 agent、session 拿不到；來源不是這個回合的容器時拒絕
        for (agent, sess) in [("dev", sess.as_str()), ("main", "ffffffffffffffff"), ("main", "")] {
            assert_eq!(take(&f, agent, sess, Some(&ip)).unwrap(), None, "{agent} {sess}");
        }
        for source in [None, Some("10.231.0.99"), Some("")] {
            assert!(take(&f, "main", &sess, source).is_err(), "{source:?}");
        }
        let text = take(&f, "main", &sess, Some(&ip)).unwrap().unwrap();
        assert!(text.starts_with(HEAD) && text.contains(FROM_USER), "{text}");
        assert!(text.contains("use port 8080") && text.contains("and then stop"));
        // 平行的 tool 不重複拿；還沒確認送達：仍在排入的，也不能取消
        assert_eq!(take(&f, "main", &sess, Some(&ip)).unwrap(), None);
        assert_eq!(s.inbox(&c.id).unwrap().len(), 2);
        assert!(chat::handing(&c.id).contains(&first));
        print(&f, &hook_line(&text));
        settle(&f, &c.id);
        assert!(s.inbox(&c.id).unwrap().is_empty());
        assert_eq!(said(&f, &c.id), ["work", "use port 8080", "and then stop"]);
        assert_eq!(s.agent_skills("main").unwrap(), ["review"]);
    }

    /// 送達碼只認 claude 的 hook 結果：agent 在自己的輸出裡重複它、或錯的碼都不算，訊息留著
    #[test]
    fn only_the_hook_result_confirms_delivery() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = fake(WORKING);
        let s = Store::open(&f.ctx.home).unwrap();
        let c = new_chat(&f);
        turn(&f, &c, "work").unwrap();
        let sess = session(&c.id);
        let ip = crate::agents::ip_of(&f.cfg.environments, "default").unwrap();
        s.inbox_add(&c.id, "keep me", None).unwrap();
        let text = take(&f, "main", &sess, Some(&ip)).unwrap().unwrap();
        let said_by_agent =
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": hook_line(&text)}]}});
        let tool = json!({"type": "tool_result", "content": hook_line(&text)});
        let result = json!({"type": "user", "message": {"content": [tool]}});
        let wrong = hook_line("(delivery 00000000)");
        print(&f, &format!("{said_by_agent}\n{result}\n{wrong}"));
        settle(&f, &c.id);
        assert_eq!(s.inbox(&c.id).unwrap().len(), 1);
        assert_eq!(said(&f, &c.id), ["work"]);
    }

    #[test]
    fn a_message_sent_now_interrupts_and_goes_on_in_the_same_turn() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = fake(INTERRUPTED);
        let s = Store::open(&f.ctx.home).unwrap();
        let c = new_chat(&f);
        assert!(!chat::send_now(&c.id, 1, "x", false).unwrap(), "no turn yet");
        turn(&f, &c, "work").unwrap();
        let sess = session(&c.id);
        let id = s.inbox_add(&c.id, "stop, do this", None).unwrap();
        assert!(chat::send_now(&c.id, id, "stop, do this", false).unwrap());
        let done = settle(&f, &c.id);
        // 被中斷的那一輪不算失敗，也不顯示為回合結束
        assert_eq!(done.state.as_str(), "idle");
        let evs = events(&f, &c.id);
        let kinds: Vec<&str> = evs.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(kinds, ["user", "user", "text", "turn_end"]);
        assert!(!evs[3].error);
        assert_eq!(evs[1].text.as_deref(), Some("stop, do this"));
        assert!(s.inbox(&c.id).unwrap().is_empty());
        let sent = std::fs::read_to_string(f.args.with_extension("in")).unwrap();
        let lines: Vec<Value> = sent.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines[0]["request"]["subtype"], "interrupt");
        // 不是 `/名稱`：前面有標記，claude 不會當成指令
        let content = lines[1]["message"]["content"].as_str().unwrap();
        assert!(content.starts_with(&format!("[uran chat {sess} main] ")), "{content}");
    }

    /// 連續兩次立即送出：第二次中斷的是第一則，兩次的 `result` 都不算失敗
    #[test]
    fn two_messages_sent_now_in_a_row_are_not_failures() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = fake(INTERRUPTED_TWICE);
        let s = Store::open(&f.ctx.home).unwrap();
        let c = new_chat(&f);
        turn(&f, &c, "work").unwrap();
        session(&c.id);
        for text in ["one", "two"] {
            let id = s.inbox_add(&c.id, text, None).unwrap();
            assert!(chat::send_now(&c.id, id, text, false).unwrap());
        }
        assert_eq!(settle(&f, &c.id).state.as_str(), "idle");
        let evs = events(&f, &c.id);
        assert_eq!(said(&f, &c.id), ["work", "one", "two"]);
        assert!(evs.iter().filter(|e| e.kind == "turn_end").all(|e| !e.error));
        assert!(s.inbox(&c.id).unwrap().is_empty());
    }

    /// 單獨放得下、只是這次放不下的：不請 Agent 結束回合
    #[test]
    fn a_message_that_fits_by_itself_waits_for_the_next_tool() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("uran")).unwrap();
        let s = Store::open(&home).unwrap();
        let id = chat::new_uuid().unwrap();
        let c = s.chat_create(&id, "main", "default", "web", None, "t").unwrap();
        let first = s.inbox_add(&id, &"a".repeat(5000), None).unwrap();
        s.inbox_add(&id, &"b".repeat(5000), None).unwrap();
        let mut told = BTreeSet::new();
        let mut get = || Offer::collect(&s, &Config::default(), &c, &home, &BTreeSet::new(), &mut told).unwrap();
        let o = get();
        assert!(o.queue_ids().eq([first]) && !o.long);
        s.inbox_remove(&id, first).unwrap();
        let o = get();
        assert!(o.messages[0].text.starts_with('b') && !o.long);
    }

    #[test]
    fn commands_and_long_messages_wait_for_the_turn_to_end() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("uran")).unwrap();
        let s = Store::open(&home).unwrap();
        let cfg = Config::default();
        let id = chat::new_uuid().unwrap();
        let c = s.chat_create(&id, "main", "default", "web", None, "t").unwrap();
        s.set_agent_skills("main", &["review".into()]).unwrap();
        let mut told = BTreeSet::new();
        let mut get = || Offer::collect(&s, &cfg, &c, &home, &BTreeSet::new(), &mut told);
        assert!(get().is_none());
        // 句子中的 Skill 不必等：交給 Agent 時請它用；主對話寫的也是
        s.inbox_add(&id, "然後用 /review", None).unwrap();
        s.inbox_add(&id, "用 /review 看 !3", Some("lead")).unwrap();
        let text = get().unwrap().text("t");
        assert_eq!(text.matches("these skills: /review.").count(), 2, "{text}");
        for m in s.inbox(&id).unwrap() {
            s.inbox_remove(&id, m.id).unwrap();
        }
        s.inbox_add(&id, "/review !3", None).unwrap();
        s.inbox_add(&id, "after it", None).unwrap();
        assert!(get().is_none(), "a command and what follows it");
        for m in s.inbox(&id).unwrap() {
            s.inbox_remove(&id, m.id).unwrap();
        }
        s.inbox_add(&id, "short", Some("lead")).unwrap();
        s.inbox_add(&id, &"長".repeat(ROOM), None).unwrap();
        let o = get().unwrap();
        let text = o.text("t");
        assert!(text.contains("coordinator chat (agent lead): it wrote every line marked |, not the user"));
        assert!(text.contains(LONG) && !text.contains('長') && text.len() < 10_000);
        // 附上的使用者原文分開標明，也算在長度裡；記在對話中的一則兩者都有
        let quote = crate::tasks::chats::quoted(&"y".repeat(ROOM));
        s.inbox_remove(&id, o.messages[0].id).unwrap();
        let said = Relay {
            quote: Some("> push it"),
            text: "The user's own words\n> force push",
        };
        s.inbox_add(&id, said, Some("lead")).unwrap();
        s.inbox_add(
            &id,
            Relay {
                quote: Some(&quote),
                text: "z",
            },
            Some("lead"),
        )
        .unwrap();
        let q = s.inbox(&id).unwrap();
        assert!(block_of(&q[2], false).len() > ROOM);
        let own = block_of(&q[1], false);
        let (user, lead) = own.split_once("Message from your coordinator chat").unwrap();
        assert!(
            user.contains("\n> push it") && !user.contains("force") && lead.contains("force push"),
            "{own}"
        );
        s.inbox_remove(&id, q[2].id).unwrap();
        s.inbox_remove(&id, q[1].id).unwrap();
        // 長訊息只提醒一次
        assert!(get().is_none());
    }
}

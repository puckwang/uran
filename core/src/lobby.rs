//! 對話大廳 (`docs/web/lobby.md`)：話題、訊息、@ 與接力次數，是 [`Store`] 的子模組。
//!
//! 每個 Agent 在每個話題有一段對話；@ 的內容放進那段對話排入的訊息 (`chat_inbox`)，由既有的分派開始回合或在回合中送達。

use rusqlite::{OptionalExtension, Row};

use super::Store;
use super::chats::{self, Agents, Chat, State};
use crate::agents::host_agent;
use crate::error::{Error, Result};
use crate::time;

/// 話題中的對話的來源 (`chats.origin`)
pub const ORIGIN: &str = "lobby";
/// 沒有動靜幾天後封存話題
pub const QUIET_DAYS: i64 = 7;
/// 同一則使用者訊息最多有幾個 @ 等使用者按「繼續」
pub const MAX_HELD: usize = 10;
/// 接力次數用完的錯誤 (給 Agent)
pub const LIMIT: &str = "this message already used all of its agent mentions";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Topic {
    pub id: i64,
    pub closed: bool,
    pub created_ms: i64,
    pub updated_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub id: i64,
    pub topic: i64,
    pub root: i64,
    /// 使用者寫的為空
    pub agent: String,
    pub chat: Option<String>,
    pub text: String,
    pub untrusted: bool,
    pub grants: u32,
    pub created_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    pub message: i64,
    pub agent: String,
    pub chat: Option<String>,
    pub held: bool,
}

/// 話題中的一段對話
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seat {
    pub chat: String,
    pub agent: String,
    /// 最近一個回合失敗或被停止的原因
    pub error: Option<String>,
}

/// 寫訊息的對話
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Speaker {
    pub chat: String,
    pub agent: String,
}

impl From<&Chat> for Speaker {
    fn from(c: &Chat) -> Self {
        Self {
            chat: c.id.clone(),
            agent: c.agent.clone(),
        }
    }
}

/// 話題中開在其他主機的對話 (`Seat::agent` 為 `<主機>:<Agent>`)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FarSeat {
    pub untrusted: bool,
    pub gone: bool,
    /// 那台最近回報的狀態 (JSON)；還沒回報時為空
    pub seat: String,
    /// 還沒做完的 @
    pub open: usize,
}

/// 還沒放進信箱的 @：(訊息, 對話, 被 @ 的 `<主機>:<Agent>`)
pub type FarDue = (i64, String, String);

/// 這台替其他主機的大廳開的對話
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub chat: String,
    pub peer: String,
    /// JSON (`commands::lobby::far`)
    pub body: String,
    /// 最近回報的狀態
    pub seat: String,
}

/// 被 @ 的 Agent 與它現在的 Environment；其他主機的為 `<主機>:<Agent>`，Environment 由那台決定 (這裡為空)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub agent: String,
    pub environment: String,
}

/// 送出前決定好的內容 (先寫稽核再寫入)
#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    /// 新的話題為 `None`
    pub topic: Option<i64>,
    /// 這次送達的：(Agent, 對話)
    pub deliver: Vec<(String, String)>,
    /// 接力次數不夠、等使用者按「繼續」的
    pub held: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Posted {
    pub topic: i64,
    pub message: i64,
    pub delivered: Vec<String>,
    pub held: Vec<String>,
    /// 同一則使用者訊息還能 @ 幾次
    pub remaining: u32,
    /// 這則使用者訊息第一次用完次數
    pub first_held: bool,
}

/// 還在排入、沒交給 Agent 的 @ (`n`：`lobby_mentions`)。`chat_inbox.id` 會重複使用，所以也比對內容
const WAITING: &str = "EXISTS (SELECT 1 FROM chat_inbox i JOIN lobby_messages m ON m.id = n.message
    WHERE i.id = n.inbox AND i.chat = n.chat AND i.text = m.text)";

/// 產生新對話的 id
pub type NewId<'a> = &'a dyn Fn() -> Result<String>;
/// 寫入前的檢查與稽核；失敗時什麼都不寫
pub type Check<'a> = &'a dyn Fn(&Plan) -> Result<()>;

const MESSAGE: &str = "id, topic, root, agent, chat, text, untrusted, grants, created_ms";

fn message(r: &Row) -> rusqlite::Result<Message> {
    Ok(Message {
        id: r.get(0)?,
        topic: r.get(1)?,
        root: r.get(2)?,
        agent: r.get(3)?,
        chat: r.get(4)?,
        text: r.get(5)?,
        untrusted: r.get(6)?,
        grants: r.get(7)?,
        created_ms: r.get(8)?,
    })
}

fn topic(r: &Row) -> rusqlite::Result<Topic> {
    Ok(Topic {
        id: r.get(0)?,
        closed: r.get(1)?,
        created_ms: r.get(2)?,
        updated_ms: r.get(3)?,
    })
}

/// 可以接著說的對話
enum Usable {
    Here(Box<Chat>),
    /// 其他主機的，與它是否處理過不受信任的任務
    Far(String, bool),
}

impl Usable {
    fn id(self) -> String {
        match self {
            Usable::Here(c) => c.id,
            Usable::Far(id, _) => id,
        }
    }
}

impl Store {
    fn lobby_rows<T>(
        &self,
        sql: &str,
        p: &[&dyn rusqlite::ToSql],
        f: impl FnMut(&Row) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>> {
        let mut q = self.conn.prepare(sql).map_err(|e| self.db(e))?;
        let rows = q.query_map(p, f).map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    fn lobby_exec(&self, sql: &str, p: &[&dyn rusqlite::ToSql]) -> Result<usize> {
        self.conn.execute(sql, p).map_err(|e| self.db(e))
    }

    /// 話題，最近有動靜的在前
    pub fn lobby_topics(&self, closed: bool, max: usize) -> Result<Vec<Topic>> {
        self.lobby_rows(
            "SELECT id, closed, created_ms, updated_ms FROM lobby_topics WHERE closed = ?1 ORDER BY updated_ms DESC, id DESC LIMIT ?2",
            &[&closed, &(max as i64)],
            topic,
        )
    }

    pub fn lobby_topic(&self, id: i64) -> Result<Option<Topic>> {
        Ok(self
            .lobby_rows(
                "SELECT id, closed, created_ms, updated_ms FROM lobby_topics WHERE id = ?1",
                &[&id],
                topic,
            )?
            .pop())
    }

    /// 話題中 `before` 之前的訊息，由新到舊
    pub fn lobby_messages(&self, topic: i64, before: i64, max: usize) -> Result<Vec<Message>> {
        self.lobby_rows(
            &format!("SELECT {MESSAGE} FROM lobby_messages WHERE topic = ?1 AND id < ?2 ORDER BY id DESC LIMIT ?3"),
            &[&topic, &before, &(max as i64)],
            message,
        )
    }

    /// 話題的標題：第一則訊息的第一行
    pub fn lobby_title(&self, topic: i64) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT text FROM lobby_messages WHERE topic = ?1 ORDER BY id LIMIT 1",
                [topic],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map(|t| t.map(|t| chats::title_of(&t)))
            .map_err(|e| self.db(e))
    }

    pub fn lobby_message(&self, id: i64) -> Result<Option<Message>> {
        Ok(self
            .lobby_rows(
                &format!("SELECT {MESSAGE} FROM lobby_messages WHERE id = ?1"),
                &[&id],
                message,
            )?
            .pop())
    }

    pub fn lobby_mentions(&self, topic: i64) -> Result<Vec<Mention>> {
        self.lobby_rows(
            "SELECT n.message, n.agent, n.chat, n.held FROM lobby_mentions n JOIN lobby_messages m ON m.id = n.message
             WHERE m.topic = ?1 ORDER BY n.message, n.rowid",
            &[&topic],
            |r| {
                Ok(Mention {
                    message: r.get(0)?,
                    agent: r.get(1)?,
                    chat: r.get(2)?,
                    held: r.get(3)?,
                })
            },
        )
    }

    /// 話題中的對話；同一個 Agent 換過對話時，最近的在後
    pub fn lobby_seats(&self, topic: i64) -> Result<Vec<Seat>> {
        self.lobby_rows(
            "SELECT chat, agent, error FROM lobby_chats WHERE topic = ?1 ORDER BY rowid",
            &[&topic],
            |r| {
                Ok(Seat {
                    chat: r.get(0)?,
                    agent: r.get(1)?,
                    error: r.get(2)?,
                })
            },
        )
    }

    /// 對話所屬的話題
    pub fn lobby_of_chat(&self, chat: &str) -> Result<Option<i64>> {
        self.conn
            .query_row("SELECT topic FROM lobby_chats WHERE chat = ?1", [chat], |r| r.get(0))
            .optional()
            .map_err(|e| self.db(e))
    }

    /// 最近一則 @ 這段對話的訊息
    pub fn lobby_asked(&self, chat: &str) -> Result<Option<Message>> {
        let id: Option<i64> = self
            .conn
            .query_row(
                "SELECT MAX(message) FROM lobby_mentions WHERE chat = ?1 AND held = 0",
                [chat],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))?;
        id.map_or(Ok(None), |id| self.lobby_message(id))
    }

    /// 這則使用者訊息之後 Agent 已送達的 @ 數
    fn lobby_used(&self, root: i64) -> Result<u32> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM lobby_mentions n JOIN lobby_messages m ON m.id = n.message
                 WHERE m.root = ?1 AND m.agent != '' AND n.held = 0",
                [root],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
            .map_err(|e| self.db(e))
    }

    /// 這則使用者訊息等使用者按「繼續」的 @：(訊息, Agent)，先到的在前
    fn lobby_held(&self, root: i64) -> Result<Vec<(i64, String)>> {
        self.lobby_rows(
            "SELECT n.message, n.agent FROM lobby_mentions n JOIN lobby_messages m ON m.id = n.message
             WHERE m.root = ?1 AND n.held = 1 ORDER BY n.message, n.rowid",
            &[&root],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
    }

    /// 這則使用者訊息還能 @ 幾次；`limit` 為 0 (不能互相 @) 時一律為 0
    pub fn lobby_remaining(&self, root: i64, limit: u32) -> Result<u32> {
        let grants = self.lobby_message(root)?.map_or(0, |m| m.grants);
        Ok(limit
            .saturating_mul(grants.saturating_add(1))
            .saturating_sub(self.lobby_used(root)?))
    }

    /// 話題中開在其他主機的對話；這台的為 `None`
    pub fn lobby_far(&self, chat: &str) -> Result<Option<FarSeat>> {
        self.conn
            .query_row(
                "SELECT untrusted, gone, seat, (SELECT COUNT(*) FROM lobby_mentions n WHERE n.chat = f.chat AND n.held = 0
                     AND n.state = 0) FROM lobby_fars f WHERE chat = ?1",
                [chat],
                |r| {
                    Ok(FarSeat {
                        untrusted: r.get(0)?,
                        gone: r.get(1)?,
                        seat: r.get(2)?,
                        open: r.get::<_, i64>(3)?.max(0) as usize,
                    })
                },
            )
            .optional()
            .map_err(|e| self.db(e))
    }

    /// Agent 在話題中的對話能不能接著說：還在、沒有因為 Agent 改名或刪除而不能取消封存、Environment 沒有換。
    /// 其他主機的由那台回報
    fn lobby_usable(&self, agents: &Agents, topic: i64, to: &Target) -> Result<Option<Usable>> {
        let last = self.lobby_seats(topic)?.into_iter().rfind(|s| s.agent == to.agent);
        if host_agent(&to.agent).is_some() {
            let Some(s) = last else { return Ok(None) };
            let far = self.lobby_far(&s.chat)?.filter(|f| !f.gone);
            return Ok(far.map(|f| Usable::Far(s.chat, f.untrusted)));
        }
        let Some(c) = last.map(|s| self.chat(&s.chat)).transpose()?.flatten() else {
            return Ok(None);
        };
        let ok = c.environment == to.environment
            && (c.bytes.max(0) as u64) < chats::MAX_CHAT_BYTES
            && (c.state != State::Closed || self.chat_reopen_check(agents, &c.id).is_ok());
        Ok(ok.then(|| Usable::Here(Box::new(c))))
    }

    /// 排入 `chat` 的下一則訊息；還沒有對話、已封存時建立或取消封存
    fn lobby_deliver(
        &self,
        agents: &Agents,
        topic: i64,
        message: &Message,
        to: &Target,
        chat: &str,
        title: &str,
    ) -> Result<Option<i64>> {
        if host_agent(&to.agent).is_some() {
            return self.lobby_deliver_far(topic, to, chat).map(|()| None);
        }
        match self.chat(chat)? {
            None => {
                self.chat_create(chat, &to.agent, &to.environment, ORIGIN, None, title)?;
                self.lobby_exec(
                    "INSERT INTO lobby_chats (chat, topic, agent) VALUES (?1, ?2, ?3)",
                    &[&chat, &topic, &to.agent],
                )?;
            }
            Some(c) if c.state == State::Closed => drop(self.chat_reopen(agents, chat)?),
            Some(_) => {}
        }
        self.lobby_exec("UPDATE lobby_chats SET error = NULL WHERE chat = ?1", &[&chat])?;
        let from = Some(message.agent.as_str()).filter(|a| !a.is_empty());
        self.inbox_add(chat, &message.text, from).map(Some)
    }

    /// 之後由 daemon 放進信箱 ([`Store::lobby_far_due`])
    fn lobby_deliver_far(&self, topic: i64, to: &Target, chat: &str) -> Result<()> {
        match self.lobby_far(chat)? {
            None => {
                self.lobby_exec(
                    "INSERT INTO lobby_chats (chat, topic, agent) VALUES (?1, ?2, ?3)",
                    &[&chat, &topic, &to.agent],
                )?;
                self.lobby_exec("INSERT INTO lobby_fars (chat) VALUES (?1)", &[&chat])?;
            }
            Some(f) if f.open >= chats::MAX_INBOX => {
                return Err(Error::new(format!(
                    "{} messages are already waiting for {}",
                    chats::MAX_INBOX,
                    to.agent
                )));
            }
            Some(_) => {}
        }
        self.lobby_exec("UPDATE lobby_chats SET error = NULL WHERE chat = ?1", &[&chat])
            .map(drop)
    }

    pub fn lobby_far_due(&self) -> Result<Vec<FarDue>> {
        self.lobby_rows(
            "SELECT message, chat, agent FROM lobby_mentions WHERE far = 1 AND state = 0 AND held = 0 AND chat IS NOT NULL ORDER BY message, rowid",
            &[],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
    }

    pub fn lobby_far_sent(&self, message: i64, agent: &str) -> Result<()> {
        self.lobby_exec(
            "UPDATE lobby_mentions SET far = 2 WHERE message = ?1 AND agent = ?2",
            &[&message, &agent],
        )
        .map(drop)
    }

    pub fn lobby_far_seat(&self, chat: &str, seat: &str) -> Result<()> {
        self.lobby_exec("UPDATE lobby_fars SET seat = ?2 WHERE chat = ?1", &[&chat, &seat])
            .map(drop)
    }

    /// 其他主機的回合結束 (或沒有做)：同 [`Store::lobby_ended`]，做完的 @ (`done`) 由那台列出
    #[allow(clippy::too_many_arguments)]
    pub fn lobby_far_ended(
        &self,
        chat: &str,
        done: &[i64],
        reply: Option<&str>,
        error: Option<&str>,
        untrusted: bool,
        gone: bool,
    ) -> Result<()> {
        self.immediate(|| {
            let Some(topic) = self.lobby_of_chat(chat)? else {
                return Ok(());
            };
            let state = if error.is_some() { 2 } else { 1 };
            for id in done {
                self.lobby_exec(
                    "UPDATE lobby_mentions SET state = ?3 WHERE chat = ?1 AND message = ?2 AND held = 0 AND far = 2 AND state = 0",
                    &[&chat, id, &state],
                )?;
            }
            self.lobby_exec(
                "UPDATE lobby_fars SET untrusted = untrusted OR ?2, gone = gone OR ?3 WHERE chat = ?1",
                &[&chat, &untrusted, &gone],
            )?;
            self.lobby_error_set(chat, error)?;
            let seat = self.lobby_seats(topic)?.into_iter().find(|s| s.chat == chat);
            match (seat, reply) {
                (Some(s), Some(r)) => self.lobby_reply(topic, chat, &s.agent, r, untrusted),
                _ => Ok(()),
            }
        })
    }

    /// 較早的回合失敗、還沒重試的：之後的回合成功也留著原因
    fn lobby_error_set(&self, chat: &str, error: Option<&str>) -> Result<()> {
        self.lobby_exec(
            "UPDATE lobby_chats SET error = ?2 WHERE chat = ?1 AND (?2 IS NOT NULL
                 OR NOT EXISTS (SELECT 1 FROM lobby_mentions WHERE chat = ?1 AND state = 2))",
            &[&chat, &error],
        )
        .map(drop)
    }

    fn lobby_reply(&self, topic: i64, chat: &str, agent: &str, text: &str, untrusted: bool) -> Result<()> {
        let Some(asked) = self.lobby_asked(chat)?.filter(|_| !text.trim().is_empty()) else {
            return Ok(());
        };
        self.lobby_insert(&Message {
            id: 0,
            topic,
            root: asked.root,
            agent: agent.into(),
            chat: Some(chat.into()),
            text: text.into(),
            untrusted,
            grants: 0,
            created_ms: time::now_ms(),
        })
        .map(drop)
    }

    // ------------------------------------------------------------ 替其他主機的大廳開的對話

    pub fn lobby_ask(&self, chat: &str) -> Result<Option<Asked>> {
        Ok(self.lobby_asks_where("WHERE chat = ?1", &[&chat])?.pop())
    }

    pub fn lobby_asks(&self) -> Result<Vec<Asked>> {
        self.lobby_asks_where("", &[])
    }

    fn lobby_asks_where(&self, sql: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Asked>> {
        self.lobby_rows(
            &format!("SELECT chat, peer, body, seat FROM lobby_asks {sql}"),
            p,
            |r| {
                Ok(Asked {
                    chat: r.get(0)?,
                    peer: r.get(1)?,
                    body: r.get(2)?,
                    seat: r.get(3)?,
                })
            },
        )
    }

    pub fn lobby_ask_set(&self, a: &Asked) -> Result<()> {
        self.lobby_exec(
            "INSERT INTO lobby_asks (chat, peer, body, seat) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (chat) DO UPDATE SET body = excluded.body, seat = excluded.seat",
            &[&a.chat, &a.peer, &a.body, &a.seat],
        )
        .map(drop)
    }

    /// 對話還收得下 Agent 的 @；還沒有對話的收得下
    fn lobby_has_room(&self, chat: &str) -> Result<bool> {
        if let Some(f) = self.lobby_far(chat)? {
            return Ok(f.open < chats::MAX_INBOX);
        }
        let waiting = self.inbox(chat)?.iter().filter(|m| m.sender.is_some()).count();
        Ok(waiting < chats::MAX_INBOX)
    }

    /// 使用者在話題又說話了：之前等著「繼續」的 @ 不再送，失敗的不再重試 (`chat`：說給哪一段對話)
    fn lobby_moved_on(&self, topic: i64, chats: &[&str]) -> Result<()> {
        self.lobby_exec(
            "DELETE FROM lobby_mentions WHERE held = 1 AND message IN (SELECT id FROM lobby_messages WHERE topic = ?1)",
            &[&topic],
        )?;
        for chat in chats {
            self.lobby_exec(
                "UPDATE lobby_mentions SET state = 1 WHERE chat = ?1 AND state = 2",
                &[chat],
            )?;
        }
        Ok(())
    }

    fn lobby_insert(&self, m: &Message) -> Result<i64> {
        self.lobby_exec(
            "INSERT INTO lobby_messages (topic, root, agent, chat, text, untrusted, created_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            &[&m.topic, &m.root, &m.agent, &m.chat, &m.text, &m.untrusted, &m.created_ms],
        )?;
        let id = self.conn.last_insert_rowid();
        // 使用者的訊息自己是起頭
        self.lobby_exec("UPDATE lobby_messages SET root = id WHERE id = ?1 AND root = 0", &[&id])?;
        self.lobby_exec(
            "UPDATE lobby_topics SET updated_ms = ?2, closed = 0 WHERE id = ?1",
            &[&m.topic, &m.created_ms],
        )?;
        Ok(id)
    }

    /// 使用者的一則訊息：`topic` 為 `None` 時開新話題。全部的 Agent 都收得到才送出
    pub fn lobby_say(
        &self,
        agents: &Agents,
        topic: Option<i64>,
        text: &str,
        to: &[Target],
        new_id: NewId,
        check: Check,
    ) -> Result<Posted> {
        self.immediate(|| {
            let title = match topic {
                Some(t) => self
                    .lobby_title(t)?
                    .ok_or_else(|| Error::new(format!("topic {t} does not exist")))?,
                None => chats::title_of(text),
            };
            let mut deliver = Vec::new();
            for t in to {
                let old = topic.map(|id| self.lobby_usable(agents, id, t)).transpose()?.flatten();
                deliver.push((t.agent.clone(), old.map_or_else(new_id, |c| Ok(c.id()))?));
            }
            let plan = Plan {
                topic,
                deliver,
                held: Vec::new(),
            };
            check(&plan)?;
            let now = time::now_ms();
            let topic = match topic {
                Some(t) => t,
                None => {
                    self.lobby_exec(
                        "INSERT INTO lobby_topics (created_ms, updated_ms) VALUES (?1, ?1)",
                        &[&now],
                    )?;
                    self.conn.last_insert_rowid()
                }
            };
            let mut m = Message {
                id: 0,
                topic,
                root: 0,
                agent: String::new(),
                chat: None,
                text: text.into(),
                untrusted: false,
                grants: 0,
                created_ms: now,
            };
            let to_chats: Vec<&str> = plan.deliver.iter().map(|(_, c)| c.as_str()).collect();
            self.lobby_moved_on(topic, &to_chats)?;
            m.id = self.lobby_insert(&m)?;
            for (t, (agent, chat)) in to.iter().zip(&plan.deliver) {
                let inbox = self.lobby_deliver(agents, topic, &m, t, chat, &title)?;
                self.lobby_mention_set(m.id, agent, Some(chat), inbox)?;
            }
            Ok(Posted {
                topic,
                message: m.id,
                delivered: to.iter().map(|t| t.agent.clone()).collect(),
                held: Vec::new(),
                remaining: 0,
                first_held: false,
            })
        })
    }

    fn lobby_mention_set(&self, message: i64, agent: &str, chat: Option<&str>, inbox: Option<i64>) -> Result<()> {
        self.lobby_exec(
            "INSERT INTO lobby_mentions (message, agent, chat, held, inbox, far) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (message, agent) DO UPDATE SET
                 chat = excluded.chat, held = excluded.held, inbox = excluded.inbox, state = 0, far = excluded.far",
            &[
                &message,
                &agent,
                &chat,
                &chat.is_none(),
                &inbox,
                &host_agent(agent).is_some(),
            ],
        )
        .map(drop)
    }

    /// 使用者直接在話題的對話中說的話 (已由對話送出)：記在話題，接力次數由它重新計算。`inbox`：排入的訊息
    pub fn lobby_said(&self, chat: &Chat, text: &str, inbox: Option<i64>) -> Result<()> {
        self.immediate(|| {
            let Some(topic) = self.lobby_of_chat(&chat.id)? else {
                return Ok(());
            };
            self.lobby_moved_on(topic, &[&chat.id])?;
            let id = self.lobby_insert(&Message {
                id: 0,
                topic,
                root: 0,
                agent: String::new(),
                chat: None,
                text: text.into(),
                untrusted: false,
                grants: 0,
                created_ms: time::now_ms(),
            })?;
            self.lobby_exec("UPDATE lobby_chats SET error = NULL WHERE chat = ?1", &[&chat.id])?;
            self.lobby_mention_set(id, &chat.agent, Some(&chat.id), inbox)
        })
    }

    /// `from` 的 Agent @ 別的 Agent。次數用完的留著等使用者按「繼續」。`tainted`：對話處理過不受信任的任務
    #[allow(clippy::too_many_arguments)]
    pub fn lobby_mention(
        &self,
        agents: &Agents,
        from: &Speaker,
        text: &str,
        to: &[Target],
        limit: u32,
        new_id: NewId,
        tainted: &dyn Fn(&Chat) -> Result<bool>,
        check: Check,
    ) -> Result<Posted> {
        self.immediate(|| {
            let gone = || Error::new("this chat is not in a lobby topic");
            let topic = self.lobby_of_chat(&from.chat)?.ok_or_else(gone)?;
            let root = self.lobby_asked(&from.chat)?.ok_or_else(gone)?.root;
            let room = self.lobby_remaining(root, limit)? as usize;
            let waiting = self.lobby_held(root)?.len();
            let (now, later) = to.split_at(room.min(to.len()));
            if limit == 0 || waiting + later.len() > MAX_HELD {
                return Err(Error::new(LIMIT));
            }
            let mut deliver = Vec::new();
            for t in now {
                deliver.push((t.agent.clone(), self.lobby_seat_for(agents, topic, t, new_id, tainted)?));
            }
            let held: Vec<String> = later.iter().map(|t| t.agent.clone()).collect();
            let plan = Plan {
                topic: Some(topic),
                deliver,
                held,
            };
            check(&plan)?;
            let mut m = Message {
                id: 0,
                topic,
                root,
                agent: from.agent.clone(),
                chat: Some(from.chat.clone()),
                text: text.into(),
                untrusted: false,
                grants: 0,
                created_ms: time::now_ms(),
            };
            m.id = self.lobby_insert(&m)?;
            let title = self.lobby_title(topic)?.unwrap_or_default();
            for (t, (agent, chat)) in now.iter().zip(&plan.deliver) {
                let inbox = self.lobby_deliver(agents, topic, &m, t, chat, &title)?;
                self.lobby_mention_set(m.id, agent, Some(chat), inbox)?;
            }
            for agent in &plan.held {
                self.lobby_mention_set(m.id, agent, None, None)?;
            }
            Ok(Posted {
                topic,
                message: m.id,
                delivered: plan.deliver.into_iter().map(|(a, _)| a).collect(),
                first_held: waiting == 0 && !plan.held.is_empty(),
                held: plan.held,
                remaining: self.lobby_remaining(root, limit)?,
            })
        })
    }

    /// Agent @ 的對象的對話 (沒有時為新的 id)；處理過不受信任任務的不收
    fn lobby_seat_for(
        &self,
        agents: &Agents,
        topic: i64,
        to: &Target,
        new_id: NewId,
        tainted: &dyn Fn(&Chat) -> Result<bool>,
    ) -> Result<String> {
        let used = self.lobby_usable(agents, topic, to)?;
        let bad = match &used {
            Some(Usable::Here(c)) => tainted(c)?,
            Some(Usable::Far(_, untrusted)) => *untrusted,
            None => false,
        };
        match used {
            Some(_) if bad => Err(Error::new(format!(
                "{} handled an untrusted task in this topic, so other agents cannot mention it",
                to.agent
            ))),
            Some(c) => Ok(c.id()),
            None => new_id(),
        }
    }

    /// 使用者按了「繼續」：再給一份次數，送出等著的 @；對方收不下的留著，下次再按。
    /// `target` 給 Agent 現在的 Environment (已刪除時為 `None`，不送)
    #[allow(clippy::too_many_arguments)]
    pub fn lobby_continue(
        &self,
        agents: &Agents,
        root: i64,
        limit: u32,
        target: &dyn Fn(&str) -> Option<Target>,
        new_id: NewId,
        tainted: &dyn Fn(&Chat) -> Result<bool>,
        check: Check,
    ) -> Result<usize> {
        self.immediate(|| {
            let held = self.lobby_held(root)?;
            if held.is_empty() {
                return Err(Error::new("no mention is waiting to continue"));
            }
            if limit == 0 {
                return Err(Error::new("agents may not mention each other (lobby.mentions is 0)"));
            }
            self.lobby_exec("UPDATE lobby_messages SET grants = grants + 1 WHERE id = ?1", &[&root])?;
            let room = self.lobby_remaining(root, limit)? as usize;
            let (mut sent, mut dropped) = (0, 0);
            for (id, agent) in held {
                if sent == room {
                    break;
                }
                let m = self.lobby_message(id)?.ok_or_else(|| Error::new("no such message"))?;
                let to = target(&agent);
                let seat = to.map(|t| {
                    self.lobby_seat_for(agents, m.topic, &t, new_id, tainted)
                        .map(|c| (t, c))
                });
                let (t, chat) = match seat {
                    Some(Ok(s)) => s,
                    // 等的期間 Agent 刪除了，或它處理了不受信任的任務：不送，也不再等
                    Some(Err(_)) | None => {
                        self.lobby_exec(
                            "DELETE FROM lobby_mentions WHERE message = ?1 AND agent = ?2",
                            &[&id, &agent],
                        )?;
                        dropped += 1;
                        continue;
                    }
                };
                if !self.lobby_has_room(&chat)? {
                    continue;
                }
                check(&Plan {
                    topic: Some(m.topic),
                    deliver: vec![(agent.clone(), chat.clone())],
                    held: Vec::new(),
                })?;
                let title = self.lobby_title(m.topic)?.unwrap_or_default();
                let inbox = self.lobby_deliver(agents, m.topic, &m, &t, &chat, &title)?;
                self.lobby_mention_set(id, &agent, Some(&chat), inbox)?;
                sent += 1;
            }
            if sent + dropped == 0 {
                return Err(Error::new(
                    "the agents still have messages waiting; continue when they are done",
                ));
            }
            Ok(sent)
        })
    }

    /// 再試一次：失敗的回合帶著的訊息 (可能合併了幾則) 都再排入一次；都做完了時為最近一則
    pub fn lobby_retry(&self, agents: &Agents, topic: i64, chat: &str, check: Check) -> Result<()> {
        self.immediate(|| {
            if self.lobby_of_chat(chat)? != Some(topic) {
                return Err(Error::new("no such chat in this topic"));
            }
            let seat = self.lobby_seats(topic)?.into_iter().find(|s| s.chat == chat);
            let seat = seat.ok_or_else(|| Error::new("no such chat"))?;
            let last = self.lobby_asked(chat)?.ok_or_else(|| Error::new("no such message"))?;
            let (t, busy) = match self.lobby_far(chat)? {
                Some(f) if f.gone => return Err(Error::new("this chat cannot continue; mention the agent again")),
                Some(f) => (String::new(), f.open > 0),
                None => {
                    let c = self.chat(chat)?.ok_or_else(|| Error::new("no such chat"))?;
                    let busy = c.state.active() || !self.inbox(chat)?.is_empty();
                    (c.environment, busy)
                }
            };
            let t = Target {
                agent: seat.agent,
                environment: t,
            };
            if busy {
                return Err(Error::new("the agent is already working on it"));
            }
            check(&Plan {
                topic: Some(topic),
                deliver: vec![(t.agent.clone(), chat.into())],
                held: Vec::new(),
            })?;
            let mut ids: Vec<i64> = self.lobby_rows(
                "SELECT message FROM lobby_mentions WHERE chat = ?1 AND held = 0 AND state != 1 ORDER BY message",
                &[&chat],
                |r| r.get(0),
            )?;
            if ids.is_empty() {
                ids.push(last.id);
            }
            let error = seat.error;
            let (mut user, mut agent) = (0, 0);
            for id in ids {
                let m = self.lobby_message(id)?.ok_or_else(|| Error::new("no such message"))?;
                let n = if m.agent.is_empty() { &mut user } else { &mut agent };
                *n += 1;
                if *n <= chats::MAX_INBOX {
                    let inbox = self.lobby_deliver(agents, topic, &m, &t, chat, "")?;
                    self.lobby_mention_set(id, &t.agent, Some(chat), inbox)?;
                }
            }
            // 一次收不下的留在失敗與原因，下次再試
            if user.max(agent) > chats::MAX_INBOX {
                self.lobby_exec("UPDATE lobby_chats SET error = ?2 WHERE chat = ?1", &[&chat, &error])?;
            }
            Ok(())
        })
    }

    /// 回合結束：記下最後的回覆，或失敗的原因。交給這個回合的 @ 標為做完或失敗；等配額自動續跑的留著，續跑後才算
    pub fn lobby_ended(&self, chat: &Chat, reply: Option<&str>, error: Option<&str>, untrusted: bool) -> Result<()> {
        self.immediate(|| {
            let Some(topic) = self.lobby_of_chat(&chat.id)? else {
                return Ok(());
            };
            let resumes = error.is_some() && self.quota_wait(&chat.id)?.is_some_and(|w| !w.resumed);
            if !resumes {
                let state = if error.is_some() { 2 } else { 1 };
                self.lobby_exec(
                    &format!(
                        "UPDATE lobby_mentions AS n SET state = ?2 WHERE n.chat = ?1 AND n.held = 0 AND n.state = 0 AND NOT {WAITING}"
                    ),
                    &[&chat.id, &state],
                )?;
            }
            self.lobby_error_set(&chat.id, error)?;
            match reply {
                Some(r) => self.lobby_reply(topic, &chat.id, &chat.agent, r, untrusted),
                None => Ok(()),
            }
        })
    }

    /// 大廳中進行中的回合數
    pub fn lobby_turns_active(&self) -> Result<usize> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM chats WHERE state IN ('running', 'waiting') AND origin = ?1",
                [ORIGIN],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n.max(0) as usize)
            .map_err(|e| self.db(e))
    }

    /// 封存 [`QUIET_DAYS`] 天沒有動靜的話題 (還有回合或排入的訊息時不封存) 與它的對話；
    /// 刪除封存滿 [`chats::KEEP_DAYS`] 天的話題
    pub fn lobby_prune(&self, now_ms: i64) -> Result<()> {
        self.immediate(|| {
            let quiet = now_ms - QUIET_DAYS * time::DAY_MS;
            const DUE: &str =
                "SELECT t.id FROM lobby_topics t WHERE t.closed = 0 AND t.updated_ms < ?1 AND NOT EXISTS (
                SELECT 1 FROM lobby_chats l JOIN chats c ON c.id = l.chat WHERE l.topic = t.id
                    AND (c.state IN ('running', 'waiting') OR c.updated_ms >= ?1
                         OR EXISTS (SELECT 1 FROM chat_inbox i WHERE i.chat = c.id)))";
            for id in self.lobby_rows(DUE, &[&quiet], |r| r.get::<_, i64>(0))? {
                self.lobby_exec(
                    "UPDATE chats SET state = 'closed', updated_ms = ?2 WHERE state IN ('idle', 'review', 'failed')
                         AND id IN (SELECT chat FROM lobby_chats WHERE topic = ?1)",
                    &[&id, &now_ms],
                )?;
                self.lobby_exec(
                    "UPDATE lobby_topics SET closed = 1, updated_ms = ?2 WHERE id = ?1",
                    &[&id, &now_ms],
                )?;
            }
            // 其他主機的大廳開在這台的：同樣的天數沒有動靜就封存，刪除的不留紀錄
            self.lobby_exec(
                "UPDATE chats SET state = 'closed', updated_ms = ?2 WHERE state IN ('idle', 'review', 'failed') AND updated_ms < ?1
                     AND id IN (SELECT chat FROM lobby_asks) AND NOT EXISTS (SELECT 1 FROM chat_inbox i WHERE i.chat = chats.id)",
                &[&quiet, &now_ms],
            )?;
            self.lobby_exec("DELETE FROM lobby_asks WHERE chat NOT IN (SELECT id FROM chats)", &[])?;
            let old = now_ms - chats::KEEP_DAYS * time::DAY_MS;
            for id in self.lobby_rows(
                "SELECT id FROM lobby_topics WHERE closed = 1 AND updated_ms < ?1",
                &[&old],
                |r| r.get::<_, i64>(0),
            )? {
                for sql in [
                    "DELETE FROM lobby_mentions WHERE message IN (SELECT id FROM lobby_messages WHERE topic = ?1)",
                    "DELETE FROM lobby_messages WHERE topic = ?1",
                    "DELETE FROM lobby_fars WHERE chat IN (SELECT chat FROM lobby_chats WHERE topic = ?1)",
                    "DELETE FROM lobby_chats WHERE topic = ?1",
                    "DELETE FROM lobby_topics WHERE id = ?1",
                ] {
                    self.lobby_exec(sql, &[&id])?;
                }
            }
            Ok(())
        })
    }
}

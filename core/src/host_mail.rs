//! 與其他主機的 uran 之間的信箱，和其他主機的主對話 (`docs/hosts.md`「指揮」)。[`Store`] 的子模組。
//!
//! 要送的先存進資料庫並編號，對方確認收到第幾封才刪除；收的一方記下收到第幾封，重送的略過：斷線或重啟都不遺漏、不重複。

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::Store;
use super::chats::{Agents, Chat};
use crate::agents::{AgentEntry, Conduct, MAX_THREAD_DEPTH, MODE_COORDINATE};
use crate::error::{Error, Result};
use crate::time;

/// 一次最多帶多少 (bytes)；單獨一封超過時仍送出。控制通道一行的上限是 1 MiB
pub const BAG_BYTES: usize = 512 * 1024;
/// 每台最多留幾封，滿了就拒絕新的 (對方很久沒有連上)；[`must_arrive`] 的不受限
const MAX_MAIL: i64 = 5000;
/// 單獨一封的上限：送出時的一行不能超過控制通道的 1 MiB
const MAX_BODY: usize = 900 * 1024;

/// 其他主機的主對話帶來的指揮設定，取代 `agents.<名稱>` 的 (那個 Agent 不在這台電腦)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Directs {
    /// 可以指揮的這台電腦的 Agent；空的為不能指揮
    pub agents: Vec<String>,
    pub approves: Vec<String>,
    pub conduct: Conduct,
    pub thread_depth: u8,
}

impl Directs {
    pub fn check(&self) -> Result<()> {
        use uran_web_proto::agents::{approves_ok, coordinates_ok};
        let ok = coordinates_ok(&self.agents) && approves_ok(&self.approves) && self.thread_depth <= MAX_THREAD_DEPTH;
        match self.conduct.check() {
            Ok(()) if ok => Ok(()),
            Ok(()) => Err(Error::new("invalid coordinator settings")),
            Err(why) => Err(Error::new(why)),
        }
    }

    fn entry(self) -> AgentEntry {
        AgentEntry {
            modes: if self.agents.is_empty() {
                Vec::new()
            } else {
                vec![MODE_COORDINATE.into()]
            },
            coordinates: self.agents,
            approves: Some(self.approves),
            conduct: self.conduct,
            thread_depth: self.thread_depth,
            ..AgentEntry::default()
        }
    }
}

/// 不會再送一次、少了就永遠等不到的：流程與大廳的回報、對話結束
fn must_arrive(kind: &str) -> bool {
    kind.starts_with("flow_") || kind == "closed" || kind == "lobby_end"
}

/// 編成一行後佔多少
fn size(body: &str) -> usize {
    serde_json::to_string(body).map_or(usize::MAX, |s| s.len())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mail {
    pub id: i64,
    pub kind: String,
    /// JSON
    pub body: String,
}

/// 一次交換：這一方要送的，與收到對方第幾封
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bag {
    /// 這一方的信箱編號
    pub from: String,
    /// (對方的信箱編號, 收到第幾封)
    pub seen: Option<(String, i64)>,
    pub items: Vec<Mail>,
    /// 還有放不下的
    pub more: bool,
}

/// 其他主機的 Thread：互傳訊息的來源
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FarPeer {
    pub host: String,
    pub id: String,
    pub agent: String,
    pub title: String,
}

/// 其他主機的主對話 ([`Store::host_chat_set`])
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostChat {
    pub chat: String,
    pub peer: String,
    /// 主對話在 `peer` 轉送的哪一台；空的為 `peer` 自己
    pub via: String,
    /// `<主機>:<Agent>`
    pub agent: String,
    pub directs: String,
}

/// 另一台主機：直接相連的 `peer`，或經它轉送的 `via` ([`crate::hosts::route`])
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Route {
    pub peer: String,
    /// 空的為 `peer` 自己
    pub via: String,
}

impl Store {
    fn host_box(&self) -> Result<String> {
        self.immediate(|| {
            let id = self
                .conn
                .query_row("SELECT id FROM host_box", [], |r| r.get(0))
                .optional()
                .map_err(|e| self.db(e))?;
            if let Some(id) = id {
                return Ok(id);
            }
            self.conn
                .execute("INSERT INTO host_box (id) VALUES (lower(hex(randomblob(16))))", [])
                .and_then(|_| self.conn.query_row("SELECT id FROM host_box", [], |r| r.get(0)))
                .map_err(|e| self.db(e))
        })
    }

    pub fn mail_put(&self, peer: &str, kind: &str, body: &str) -> Result<i64> {
        if size(body) > MAX_BODY {
            return Err(Error::new("too large to send to another host"));
        }
        self.immediate(|| {
            if !must_arrive(kind) && self.mail_full(peer)? {
                return Err(Error::new(
                    "too much is waiting to be sent to that host; try again after it connects",
                ));
            }
            self.mail_must(peer, kind, body)
        })
    }

    /// 滿了也放
    pub fn mail_must(&self, peer: &str, kind: &str, body: &str) -> Result<i64> {
        self.conn
            .execute(
                "INSERT INTO host_mail (peer, kind, body, created_ms) VALUES (?1, ?2, ?3, ?4)",
                params![peer, kind, body, time::now_ms()],
            )
            .map_err(|e| self.db(e))?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn mail_full(&self, peer: &str) -> Result<bool> {
        Ok(i64::from(self.mail_waiting(peer)?) >= MAX_MAIL)
    }

    /// 還沒送到 `peer` 的有幾則
    pub fn mail_waiting(&self, peer: &str) -> Result<u32> {
        self.conn
            .query_row("SELECT count(*) FROM host_mail WHERE peer = ?1", [peer], |r| r.get(0))
            .map_err(|e| self.db(e))
    }

    /// 不送了 (等不到對方)。回傳有沒有送出過 (對方可能已收到)；已收到回條的為 `None`
    pub fn mail_drop(&self, id: i64) -> Result<Option<bool>> {
        self.conn
            .query_row("DELETE FROM host_mail WHERE id = ?1 RETURNING sent", [id], |r| r.get(0))
            .optional()
            .map_err(|e| self.db(e))
    }

    /// `kind` 的信中還沒送出過的：(編號, 對方, 內容)，先放的在前
    pub fn mail_unsent(&self, kind: &str) -> Result<Vec<(i64, String, String)>> {
        let mut st = self
            .conn
            .prepare("SELECT id, peer, body FROM host_mail WHERE kind = ?1 AND sent = 0 ORDER BY id")
            .map_err(|e| self.db(e))?;
        st.query_map([kind], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .and_then(Iterator::collect)
            .map_err(|e| self.db(e))
    }

    /// 取出要送給 `peer` 的一包，記下它們送出過
    pub fn mail_send(&self, peer: &str) -> Result<Bag> {
        self.immediate(|| {
            let bag = self.mail_bag(peer)?;
            if let Some(last) = bag.items.last() {
                self.conn
                    .execute(
                        "UPDATE host_mail SET sent = 1 WHERE peer = ?1 AND id <= ?2 AND sent = 0",
                        params![peer, last.id],
                    )
                    .map_err(|e| self.db(e))?;
            }
            Ok(bag)
        })
    }

    /// 要送給 `peer` 的，先放的在前，最多 [`BAG_BYTES`]
    pub fn mail_bag(&self, peer: &str) -> Result<Bag> {
        let seen = self
            .conn
            .query_row("SELECT box, last FROM host_seen WHERE peer = ?1", [peer], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()
            .map_err(|e| self.db(e))?;
        let mut st = self
            .conn
            .prepare("SELECT id, kind, body FROM host_mail WHERE peer = ?1 ORDER BY id")
            .map_err(|e| self.db(e))?;
        let mut rows = st.query([peer]).map_err(|e| self.db(e))?;
        let (mut items, mut total, mut more) = (Vec::new(), 0, false);
        while let Some(r) = rows.next().map_err(|e| self.db(e))? {
            let get = || -> rusqlite::Result<Mail> {
                Ok(Mail {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    body: r.get(2)?,
                })
            };
            let m = get().map_err(|e| self.db(e))?;
            total += size(&m.body);
            if total > BAG_BYTES && !items.is_empty() {
                more = true;
                break;
            }
            items.push(m);
        }
        Ok(Bag {
            from: self.host_box()?,
            seen,
            items,
            more,
        })
    }

    /// 收下對方的一包：刪掉對方已收到的，對沒收過的每一封執行 `store` (同一個 transaction)，回傳它們
    pub fn mail_take(&self, peer: &str, bag: Bag, store: &dyn Fn(&Mail) -> Result<()>) -> Result<Vec<Mail>> {
        let own = self.host_box()?;
        self.immediate(|| {
            // 編號是對這個資料庫的才算數
            if let Some((_, last)) = bag.seen.as_ref().filter(|(b, _)| *b == own) {
                self.conn
                    .execute(
                        "DELETE FROM host_mail WHERE peer = ?1 AND id <= ?2",
                        params![peer, last],
                    )
                    .map_err(|e| self.db(e))?;
            }
            let last: i64 = self
                .conn
                .query_row(
                    "SELECT last FROM host_seen WHERE peer = ?1 AND box = ?2",
                    [peer, &bag.from],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| self.db(e))?
                .unwrap_or(0);
            let new: Vec<Mail> = bag.items.into_iter().filter(|m| m.id > last).collect();
            if let Some(m) = new.iter().map(|m| m.id).max() {
                self.conn
                    .execute(
                        "INSERT INTO host_seen (peer, box, last) VALUES (?1, ?2, ?3)
                         ON CONFLICT (peer) DO UPDATE SET box = ?2, last = ?3",
                        params![peer, bag.from, m],
                    )
                    .map_err(|e| self.db(e))?;
            }
            new.iter().try_for_each(store)?;
            Ok(new)
        })
    }

    /// 移除的主機：還沒送的不留
    pub fn mail_forget(&self, keep: &dyn Fn(&str) -> bool) -> Result<()> {
        let mut st = self
            .conn
            .prepare("SELECT DISTINCT peer FROM host_mail")
            .map_err(|e| self.db(e))?;
        let peers: Vec<String> = st
            .query_map([], |r| r.get(0))
            .and_then(Iterator::collect)
            .map_err(|e| self.db(e))?;
        for p in peers.iter().filter(|p| !keep(p)) {
            self.conn
                .execute("DELETE FROM host_mail WHERE peer = ?1", [p])
                .map_err(|e| self.db(e))?;
        }
        Ok(())
    }

    // ------------------------------------------------------------ 收到、還沒執行的工作

    pub fn work_add(&self, peer: &str, body: &str) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO host_work (peer, body, created_ms) VALUES (?1, ?2, ?3)",
                params![peer, body, time::now_ms()],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 每一台最早的一件：(編號, 對方, 內容)。同一台的依序執行
    pub fn work_next(&self) -> Result<Vec<(i64, String, String)>> {
        let mut st = self
            .conn
            .prepare("SELECT min(id), peer, body FROM host_work GROUP BY peer ORDER BY 1")
            .map_err(|e| self.db(e))?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .and_then(Iterator::collect)
            .map_err(|e| self.db(e))
    }

    pub fn work_done(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM host_work WHERE id = ?1", [id])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    // ------------------------------------------------------------ 轉送

    /// 這台把 `source` 的主對話 `chat` 的 Thread 開在 `target`
    pub fn relay_add(&self, chat: &str, source: &str, target: &str) -> Result<()> {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO host_relays (chat, source, target) VALUES (?1, ?2, ?3)",
                [chat, source, target],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    pub fn relayed(&self, chat: &str, source: &str, target: &str) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT count(*) FROM host_relays WHERE chat = ?1 AND source = ?2 AND target = ?3",
                [chat, source, target],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n > 0)
            .map_err(|e| self.db(e))
    }

    pub fn relay_remove(&self, chat: &str, source: &str, target: &str) -> Result<()> {
        self.conn
            .execute(
                "DELETE FROM host_relays WHERE chat = ?1 AND source = ?2 AND target = ?3",
                [chat, source, target],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 兩段跨主機的 Thread 又傳了一則；回傳連續第幾則 (超過 `max` 之後停在 `max + 1`)
    pub fn talk_add(&self, chat: &str, ends: &[String; 2], max: usize) -> Result<usize> {
        let mut ends = ends.clone();
        ends.sort();
        self.conn
            .query_row(
                "INSERT INTO peer_talks (chat, ends, said) VALUES (?1, ?2, 1)
                 ON CONFLICT (chat, ends) DO UPDATE SET said = min(said + 1, ?3) RETURNING said",
                params![chat, ends.join(" "), max as i64 + 1],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n.max(0) as usize)
            .map_err(|e| self.db(e))
    }

    /// 使用者或主對話開口了
    pub fn talk_reset(&self, chat: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM peer_talks WHERE chat = ?1", [chat])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    // ------------------------------------------------------------ 其他主機的主對話

    /// 其他主機的主對話：在這台有一列 `chats` (`origin` 為 `host`，不會有回合)，Thread 照常掛在它下面。
    /// `id` 已經是這台的對話，或屬於另一台時拒絕：對方不能借用別人的主對話
    pub fn host_chat_set(&self, c: &HostChat, title: &str) -> Result<()> {
        self.immediate(|| {
            let now = time::now_ms();
            match self.chat(&c.chat)? {
                None => {
                    self.conn
                        .execute(
                            "INSERT INTO chats (id, agent, environment, origin, state, title, created_ms, updated_ms)
                             VALUES (?1, ?2, '', 'host', 'idle', ?3, ?4, ?4)",
                            params![c.chat, c.agent, super::chats::title_of(title), now],
                        )
                        .map_err(|e| self.db(e))?;
                }
                Some(_)
                    if self
                        .host_chat(&c.chat)?
                        .is_none_or(|h| (h.peer, h.via) != (c.peer.clone(), c.via.clone())) =>
                {
                    return Err(Error::new("this chat ID belongs to something else here"));
                }
                Some(_) => {
                    self.conn
                        .execute(
                            "UPDATE chats SET agent = ?2, title = ?3, updated_ms = ?4, state = 'idle' WHERE id = ?1",
                            params![c.chat, c.agent, super::chats::title_of(title), now],
                        )
                        .map_err(|e| self.db(e))?;
                }
            }
            self.conn
                .execute(
                    "INSERT INTO host_chats (chat, peer, directs, via) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (chat) DO UPDATE SET directs = ?3",
                    params![c.chat, c.peer, c.directs, c.via],
                )
                .map(drop)
                .map_err(|e| self.db(e))
        })
    }

    fn host_chats_where(&self, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<HostChat>> {
        let mut st = self
            .conn
            .prepare(&format!(
                "SELECT h.chat, h.peer, c.agent, h.directs, h.via FROM host_chats h JOIN chats c ON c.id = h.chat
                 WHERE c.origin = 'host' AND {cond}"
            ))
            .map_err(|e| self.db(e))?;
        st.query_map(p, |r| {
            Ok(HostChat {
                chat: r.get(0)?,
                peer: r.get(1)?,
                agent: r.get(2)?,
                directs: r.get(3)?,
                via: r.get(4)?,
            })
        })
        .and_then(Iterator::collect)
        .map_err(|e| self.db(e))
    }

    pub fn host_chat(&self, chat: &str) -> Result<Option<HostChat>> {
        Ok(self.host_chats_where("h.chat = ?1", &[&chat])?.pop())
    }

    /// 對話的 Agent 的設定；其他主機的主對話為它帶來的 ([`Directs`])。沒有 (已刪除、讀不懂) 時為 `None`
    pub fn agent_of(&self, agents: &Agents, c: &Chat) -> Result<Option<AgentEntry>> {
        if c.origin != "host" {
            return Ok(agents.get(&c.agent).cloned());
        }
        let d = self
            .host_chat(&c.id)?
            .and_then(|h| serde_json::from_str::<Directs>(&h.directs).ok());
        Ok(d.map(Directs::entry))
    }

    /// 不再讓 `peer` 的主對話指揮與代核准；進行中的 Thread 不停
    pub fn host_chat_revoke(&self, chat: &str) -> Result<()> {
        let none = serde_json::to_string(&Directs::default()).map_err(|e| Error::new(e.to_string()))?;
        self.conn
            .execute(
                "UPDATE host_chats SET directs = ?2 WHERE chat = ?1 AND directs <> ?2",
                [chat, &none],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 還沒結束的
    pub fn host_chats(&self) -> Result<Vec<HostChat>> {
        self.host_chats_where("c.state != 'closed'", &[])
    }

    /// 要送回 `peer` 的主對話的通知：移進信箱
    pub fn host_wake_send(&self, c: &HostChat, wakes: &[(i64, String)]) -> Result<()> {
        self.immediate(|| {
            for (_, body) in wakes {
                self.mail_put(&c.peer, "wake", body)?;
            }
            let ids: Vec<i64> = wakes.iter().map(|(i, _)| *i).collect();
            self.wakes_delivered(&c.chat, &ids, false)
        })
    }

    /// 這台的主對話在 `to` 開了 Thread
    pub fn host_direct_add(&self, chat: &str, to: &Route) -> Result<()> {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO host_directs (chat, peer, via) VALUES (?1, ?2, ?3)",
                [chat, &to.peer, &to.via],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 這段主對話在哪些主機有 Thread
    pub fn host_directs(&self, chat: &str) -> Result<Vec<Route>> {
        let mut st = self
            .conn
            .prepare("SELECT peer, via FROM host_directs WHERE chat = ?1 ORDER BY peer, via")
            .map_err(|e| self.db(e))?;
        st.query_map([chat], |r| {
            Ok(Route {
                peer: r.get(0)?,
                via: r.get(1)?,
            })
        })
        .and_then(Iterator::collect)
        .map_err(|e| self.db(e))
    }

    /// 已結束或刪除、但在其他主機開過 Thread 的主對話：(對話, 主機)。取出後就不再列
    pub fn host_directs_over(&self) -> Result<Vec<(String, Route)>> {
        let mut st = self
            .conn
            .prepare(
                "DELETE FROM host_directs WHERE chat NOT IN (SELECT id FROM chats WHERE state != 'closed')
                 RETURNING chat, peer, via",
            )
            .map_err(|e| self.db(e))?;
        st.query_map([], |r| {
            Ok((
                r.get(0)?,
                Route {
                    peer: r.get(1)?,
                    via: r.get(2)?,
                },
            ))
        })
        .and_then(Iterator::collect)
        .map_err(|e| self.db(e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let s = Store::open(&home).unwrap();
        (tmp, s)
    }

    fn bodies(m: &[Mail]) -> Vec<&str> {
        m.iter().map(|m| m.body.as_str()).collect()
    }

    /// 每一封剛好收到一次：重送、回條遺失、處理失敗、對方的資料庫換過
    #[test]
    fn every_mail_arrives_once() {
        let ((_a, a), (_b, b)) = (store(), store());
        a.mail_put("b", "x", "1").unwrap();
        a.mail_put("b", "x", "2").unwrap();
        a.mail_put("other", "x", "not for b").unwrap();
        let bag = a.mail_bag("b").unwrap();
        // 處理失敗：整包都不算收到
        assert!(
            b.mail_take("a", bag.clone(), &|m| match m.body.as_str() {
                "2" => Err(Error::new("no")),
                _ => Ok(()),
            })
            .is_err()
        );
        assert_eq!(bodies(&b.mail_take("a", bag.clone(), &|_| Ok(())).unwrap()), ["1", "2"]);
        // 回條沒有送到：重送的不再收
        assert!(b.mail_take("a", bag.clone(), &|_| Ok(())).unwrap().is_empty());
        a.mail_put("b", "x", "3").unwrap();
        let again = a.mail_bag("b").unwrap();
        assert_eq!(bodies(&again.items), ["1", "2", "3"]);
        assert_eq!(bodies(&b.mail_take("a", again, &|_| Ok(())).unwrap()), ["3"]);
        // 回條送到：刪除；別人的不動
        a.mail_take("b", b.mail_bag("a").unwrap(), &|_| Ok(())).unwrap();
        assert!(a.mail_bag("b").unwrap().items.is_empty());
        assert_eq!(bodies(&a.mail_bag("other").unwrap().items), ["not for b"]);
        // a 的資料庫重建：編號從 1 開始也收得到，舊的回條不會刪掉新的
        let (_c, a) = store();
        a.mail_put("b", "x", "new").unwrap();
        a.mail_take("b", b.mail_bag("a").unwrap(), &|_| Ok(())).unwrap();
        let bag = a.mail_bag("b").unwrap();
        assert_eq!(bodies(&b.mail_take("a", bag, &|_| Ok(())).unwrap()), ["new"]);
    }

    #[test]
    fn a_bag_is_limited_but_never_stuck() {
        let (_t, s) = store();
        s.mail_put("b", "x", &"a".repeat(BAG_BYTES + 1)).unwrap();
        s.mail_put("b", "x", "small").unwrap();
        let bag = s.mail_bag("b").unwrap();
        assert_eq!((bag.items.len(), bag.more), (1, true));
        // 送出過的，對方可能已收到
        assert_eq!(s.mail_send("b").unwrap(), bag);
        assert_eq!(s.mail_unsent("x").unwrap().len(), 1);
        assert_eq!(s.mail_drop(bag.items[0].id).unwrap(), Some(true));
        assert_eq!(s.mail_drop(bag.items[0].id).unwrap(), None);
        let bag = s.mail_bag("b").unwrap();
        assert_eq!((bodies(&bag.items), bag.more), (vec!["small"], false));
        s.mail_forget(&|p| p == "c").unwrap();
        assert!(s.mail_bag("b").unwrap().items.is_empty());
    }

    /// 對方給的對話編號不能是這台的對話，也不能是另一台的
    /// 滿了就拒絕新的，舊的不丟；流程與大廳的回報、對話結束照收
    #[test]
    fn a_full_box_refuses_new_mail_and_keeps_the_old() {
        let (_t, s) = store();
        s.conn
            .execute(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
                 INSERT INTO host_mail (peer, kind, body, created_ms) SELECT 'b', 'wake', i, 0 FROM n",
                [MAX_MAIL],
            )
            .unwrap();
        assert!(
            s.mail_put("b", "call", "x")
                .unwrap_err()
                .0
                .contains("after it connects")
        );
        for k in ["flow_state", "closed"] {
            s.mail_put("b", k, "x").unwrap();
        }
        s.mail_put("other", "call", "x").unwrap();
        assert_eq!(s.mail_waiting("b").unwrap() as i64, MAX_MAIL + 2);
        assert_eq!(s.mail_waiting("none").unwrap(), 0);
        assert_eq!(s.mail_bag("b").unwrap().items[0].body, "1");
    }

    #[test]
    fn a_host_chat_cannot_take_over_another() {
        let (_t, s) = store();
        let id = |n: u32| format!("00000000-0000-4000-8000-{n:012}");
        s.chat_create(&id(1), "main", "default", "web", None, "mine").unwrap();
        let h = |n: u32, peer: &str| HostChat {
            chat: id(n),
            peer: peer.into(),
            via: String::new(),
            agent: format!("{peer}/main"),
            directs: "{}".into(),
        };
        assert!(s.host_chat_set(&h(1, "a"), "t").is_err());
        s.host_chat_set(&h(2, "a"), "t").unwrap();
        s.host_chat_set(&h(2, "a"), "new title").unwrap();
        assert!(s.host_chat_set(&h(2, "b"), "t").is_err());
        // 同一台轉送的另一台也不行
        let other = HostChat {
            via: "vm2".into(),
            ..h(2, "a")
        };
        assert!(s.host_chat_set(&other, "t").is_err());
        assert_eq!(s.chat(&id(2)).unwrap().unwrap().title, "new title");
        assert_eq!(s.host_chats().unwrap(), [h(2, "a")]);
        assert!(s.host_chat(&id(1)).unwrap().is_none());
    }
}

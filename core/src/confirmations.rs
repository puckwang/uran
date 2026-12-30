//! 追認的資料 (`docs/web/confirmations.md`)：`confirmations` 表，是 [`Store`] 的子模組。
//!
//! 核准與權限的判斷不可讀這張表：「同意」只接受作法，不是授權。

use rusqlite::{OptionalExtension, params};

use super::Store;
use super::chats::{State, Transition};
use crate::error::{Error, Result};
use crate::time;

/// 未回答的上限：每段對話、全部
pub const MAX_PER_CHAT: usize = 20;
pub const MAX_OPEN: usize = 200;
/// 問題、先採用、改回來、撤回原因的上限 (字元)
pub const MAX_TEXT: usize = 500;
/// 其他作法、相關的上限 (筆數)
pub const MAX_OTHERS: usize = 4;
pub const MAX_REFS: usize = 8;
/// 其他作法的名稱與說明、每個相關的上限 (字元)
pub const MAX_OTHER_NAME: usize = 80;
pub const MAX_OTHER_NOTE: usize = 200;
pub const MAX_REF: usize = 200;
/// 已處理的保留幾天
const KEEP_DAYS: i64 = 90;
/// 清單中已處理的筆數
const DONE_LISTED: usize = 100;

/// 沒有採用的作法
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Other {
    pub name: String,
    /// 為什麼沒採用
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirmation {
    pub id: i64,
    /// `open`、`sending`、`later`、`agreed`、`changed`、`withdrawn`
    pub state: String,
    /// 答案送回的對話 (最後提出的)
    pub chat: String,
    pub agent: String,
    pub title: String,
    pub question: String,
    pub chose: String,
    pub undo: String,
    /// 為什麼這樣決定 (0.12 之前記下的沒有)
    pub why: Option<String>,
    pub others: Vec<Other>,
    /// 相關的檔案、commit、MR、Issue
    pub refs: Vec<String>,
    pub answer: Option<String>,
    pub note: Option<String>,
    pub untrusted: bool,
    pub times: i64,
    pub created_ms: i64,
    pub updated_ms: i64,
    /// 記下時對話在做的任務
    pub task: Option<i64>,
    /// 帶進新對話的：原本記下它的 Agent (`title` 仍是原對話的)
    pub origin: Option<String>,
    /// 帶進新對話的：原本的對話 (它送出去的 MR 與核准仍要提醒)
    pub from_chat: Option<String>,
    /// 記下時最上層的主對話
    pub root: String,
}

impl Confirmation {
    /// 還沒回答的 (含之後再說)
    pub fn unanswered(&self) -> bool {
        matches!(self.state.as_str(), "open" | "later")
    }
}

/// 要記下的一筆 (文字已檢查、遮蔽)
#[derive(Debug, Clone, Copy)]
pub struct NewConfirmation<'a> {
    pub chat: &'a str,
    /// 最上層的主對話與開它的排程：決定和誰合併
    pub root: &'a str,
    pub schedule: Option<i64>,
    /// 對話目前在做的任務
    pub task: Option<i64>,
    pub agent: &'a str,
    pub title: &'a str,
    pub question: &'a str,
    pub chose: &'a str,
    pub undo: &'a str,
    pub why: &'a str,
    pub others: &'a [Other],
    pub refs: &'a [String],
    pub untrusted: bool,
}

/// [`Store::confirm_add`] 的結果
#[derive(Debug, PartialEq, Eq)]
pub enum Added {
    New(i64),
    /// 併入相同的一筆
    Merged(i64),
    /// 使用者回答過相同的問題
    Answered(Box<Confirmation>),
}

const COLS: &str = "id, state, chat, agent, title, question, chose, undo, answer, note, untrusted, times, created_ms, updated_ms, task, origin, from_chat, root, why, others, refs";

/// 存成 JSON 的清單；沒有或格式不符時為空 (只有 core 寫入，不應發生)
pub(super) fn list<T: serde::de::DeserializeOwned>(s: Option<String>) -> Vec<T> {
    s.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// 空的存成 NULL
pub(super) fn stored<T: serde::Serialize>(l: &[T]) -> Result<Option<String>> {
    if l.is_empty() {
        return Ok(None);
    }
    serde_json::to_string(l)
        .map(Some)
        .map_err(|e| Error::new(e.to_string()))
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Confirmation> {
    Ok(Confirmation {
        id: r.get(0)?,
        state: r.get(1)?,
        chat: r.get(2)?,
        agent: r.get(3)?,
        title: r.get(4)?,
        question: r.get(5)?,
        chose: r.get(6)?,
        undo: r.get(7)?,
        answer: r.get(8)?,
        note: r.get(9)?,
        untrusted: r.get(10)?,
        times: r.get(11)?,
        created_ms: r.get(12)?,
        updated_ms: r.get(13)?,
        task: r.get(14)?,
        origin: r.get(15)?,
        from_chat: r.get(16)?,
        root: r.get(17)?,
        why: r.get(18)?,
        others: list(r.get(19)?),
        refs: list(r.get(20)?),
    })
}

type Params<'a> = &'a [&'a dyn rusqlite::ToSql];

impl Store {
    fn confirmations_where(&self, cond: &str, p: Params<'_>) -> Result<Vec<Confirmation>> {
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {COLS} FROM confirmations WHERE {cond}"))
            .map_err(|e| self.db(e))?;
        let rows = stmt.query_map(p, row).map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    fn confirm_exec(&self, sql: &str, p: Params<'_>) -> Result<usize> {
        self.conn.execute(sql, p).map_err(|e| self.db(e))
    }

    fn confirm_count(&self, cond: &str, p: Params<'_>) -> Result<usize> {
        self.conn
            .query_row(&format!("SELECT COUNT(*) FROM confirmations WHERE {cond}"), p, |r| {
                r.get::<_, i64>(0)
            })
            .map(|n| n.max(0) as usize)
            .map_err(|e| self.db(e))
    }

    pub fn confirmation(&self, id: i64) -> Result<Option<Confirmation>> {
        self.conn
            .query_row(&format!("SELECT {COLS} FROM confirmations WHERE id = ?1"), [id], row)
            .optional()
            .map_err(|e| self.db(e))
    }

    /// 沒處理的全部 (先記下的在前)，再來是最近處理的 [`DONE_LISTED`] 筆 (新的在前)
    pub fn confirmations(&self) -> Result<Vec<Confirmation>> {
        let mut out = self.confirmations_where(
            "state IN ('open', 'sending', 'later') ORDER BY state = 'later', id",
            &[],
        )?;
        out.extend(self.confirmations_where(
            &format!(
                "state IN ('agreed', 'changed', 'withdrawn') ORDER BY updated_ms DESC, id DESC LIMIT {DONE_LISTED}"
            ),
            &[],
        )?);
        Ok(out)
    }

    /// 這段對話還沒回答的 (含之後再說)
    pub fn confirmations_unanswered(&self, chat: &str) -> Result<Vec<Confirmation>> {
        self.confirmations_where("chat = ?1 AND state IN ('open', 'later') ORDER BY id", params![chat])
    }

    /// 記下一筆：同一段對話、同一個排程之前執行的相同問題併入，回答過的回傳答案；檢查與寫入在同一個 transaction
    pub fn confirm_add(&self, n: &NewConfirmation) -> Result<Added> {
        // 不受信任的只和自己的比對；受信任的不和不受信任的合併。`chat` 另外比對：帶進新對話的保留原本的 `root`
        const SAME: &str = "CASE WHEN ?1 THEN chat = ?2 ELSE NOT untrusted AND (chat = ?2 OR root = ?3 OR schedule = ?4) END AND question = ?5";
        const SWITCHED: &str = "the approach changed; see the other item for this question";
        let (others, refs) = (stored(n.others)?, stored(n.refs)?);
        self.immediate(|| {
            let now = time::now_ms();
            let find = |cond: &str| {
                self.confirmations_where(
                    &format!("{SAME} AND chose = ?6 AND state IN ('open', 'later') AND {cond} ORDER BY id DESC LIMIT 1"),
                    params![n.untrusted, n.chat, n.root, n.schedule, n.question, n.chose],
                )
                .map(|l| l.into_iter().next())
            };
            let merge = |c: Confirmation| {
                // 對話後來變成不受信任：文字由它改寫過，這一筆也不再受信任。同一段對話的保留來源：帶進來的，原本那段仍要提醒
                self.confirm_exec(
                    "UPDATE confirmations SET times = times + 1, chat = ?2, root = CASE WHEN chat = ?2 THEN root ELSE ?3 END,
                         schedule = CASE WHEN chat = ?2 THEN COALESCE(schedule, ?4) ELSE ?4 END, agent = ?5,
                         title = ?6, undo = ?7, updated_ms = ?8, untrusted = (untrusted OR ?9),
                         task = CASE WHEN chat = ?2 THEN COALESCE(task, ?10) ELSE ?10 END, origin = NULL,
                         from_chat = CASE WHEN chat = ?2 THEN from_chat END,
                         why = ?11, others = ?12, refs = ?13 WHERE id = ?1",
                    params![
                        c.id, n.chat, n.root, n.schedule, n.agent, n.title, n.undo, now, n.untrusted, n.task, n.why, others, refs
                    ],
                )?;
                Ok(Added::Merged(c.id))
            };
            // 這段對話自己問過、作法已經不用的。使用者寫過答案 (沒送到的) 的留著
            let withdraw = |why: &str, keep: Option<i64>| {
                self.confirm_exec(
                    "UPDATE confirmations SET state = 'withdrawn', note = ?3, updated_ms = ?4
                     WHERE chat = ?1 AND question = ?2 AND state IN ('open', 'later') AND answer IS NULL AND id IS NOT ?5",
                    params![n.chat, n.question, why, now, keep],
                )?;
                // 反覆換作法不會一直累積：每段對話只留最近撤回的
                self.confirm_exec(
                    "DELETE FROM confirmations WHERE chat = ?1 AND state = 'withdrawn' AND id NOT IN (
                         SELECT id FROM confirmations WHERE chat = ?1 AND state = 'withdrawn' ORDER BY updated_ms DESC, id DESC LIMIT ?2)",
                    params![n.chat, MAX_PER_CHAT as i64],
                )
            };
            if let Some(c) = find("chat = ?2")? {
                // 換回先前的作法：中間換過的撤回
                withdraw(SWITCHED, Some(c.id))?;
                return merge(c);
            }
            let done = self.confirmations_where(
                // 使用者對這段對話自己的回答優先
                &format!(
                    "{SAME} AND state IN ('agreed', 'changed', 'sending') ORDER BY chat = ?2 DESC, updated_ms DESC, id DESC LIMIT 1"
                ),
                params![n.untrusted, n.chat, n.root, n.schedule, n.question],
            )?;
            if let Some(c) = done.into_iter().next() {
                // 等著送到這段對話的修改在這裡就交給 agent 了，不再另開回合送一次
                if c.state == "sending" && c.chat == n.chat {
                    self.confirm_exec(
                        "UPDATE confirmations SET state = 'changed', updated_ms = ?2,
                             turn = (SELECT turn FROM chats WHERE id = confirmations.chat) WHERE id = ?1",
                        params![c.id, now],
                    )?;
                }
                withdraw("you answered the same question in another item", None)?;
                return Ok(Added::Answered(Box::new(c)));
            }
            // 同一個排程之前的執行。同一次工作的其他對話 (`root` 相同) 各記一筆：修改要送到每一段，各自的核准也都要提醒
            let earlier = find("root <> ?3")?;
            // 換了作法：使用者看到的那一筆不改內容，撤回後併入先前執行的，或另記一筆
            withdraw(SWITCHED, None)?;
            if let Some(c) = earlier {
                return merge(c);
            }
            if self.confirm_count("chat = ?1 AND state IN ('open', 'sending')", params![n.chat])? >= MAX_PER_CHAT {
                return Err(Error::new(format!(
                    "this chat already has {MAX_PER_CHAT} open confirmations; withdraw outdated ones, or tell the user in your reply"
                )));
            }
            if self.confirm_count("state IN ('open', 'sending')", &[])? >= MAX_OPEN {
                return Err(Error::new(format!(
                    "there are already {MAX_OPEN} open confirmations in all chats; tell the user in your reply instead"
                )));
            }
            self.confirm_exec(
                "INSERT INTO confirmations (chat, root, schedule, agent, title, question, chose, undo, untrusted, created_ms, updated_ms, task, why, others, refs)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?11, ?12, ?13, ?14)",
                params![
                    n.chat, n.root, n.schedule, n.agent, n.title, n.question, n.chose, n.undo, n.untrusted, now, n.task, n.why, others, refs
                ],
            )?;
            Ok(Added::New(self.conn.last_insert_rowid()))
        })
    }

    /// 全部都在 `from` 的狀態才改 (有一筆不是就整批拒絕)
    fn confirm_move(&self, ids: &[i64], from: &[&str], set: &str, extra: Option<&str>) -> Result<()> {
        self.immediate(|| {
            for id in ids {
                let c = self
                    .confirmation(*id)?
                    .ok_or_else(|| Error::new(format!("confirmation {id} does not exist")))?;
                if !from.contains(&c.state.as_str()) {
                    return Err(Error::new(format!("confirmation {id} is {}", c.state)));
                }
                self.confirm_exec(
                    &format!("UPDATE confirmations SET {set}, note = ?3, updated_ms = ?2 WHERE id = ?1"),
                    params![id, time::now_ms(), extra],
                )?;
            }
            Ok(())
        })
    }

    /// 同意：這段對話下次有回合時告訴 agent ([`Store::confirm_untold`])
    pub fn confirm_agree(&self, ids: &[i64]) -> Result<()> {
        self.confirm_move(
            ids,
            &["open", "later"],
            "state = 'agreed', answer = NULL, told = 0",
            None,
        )
    }

    pub fn confirm_later(&self, ids: &[i64]) -> Result<()> {
        self.confirm_move(ids, &["open"], "state = 'later'", None)
    }

    /// 移回未回答：之後再說的、還沒送出的修改 (內容保留)、已撤回的
    pub fn confirm_reopen(&self, ids: &[i64]) -> Result<()> {
        self.immediate(|| {
            for id in ids {
                self.confirm_move_back(*id)?;
            }
            self.confirm_move(ids, &["later", "sending", "withdrawn"], "state = 'open'", None)
        })
    }

    /// 取消送出時，帶進的新對話還沒開始過：回到原本的對話，不留下空的那段
    fn confirm_move_back(&self, id: i64) -> Result<()> {
        let Some(c) = self
            .confirmation(id)?
            .filter(|c| c.state == "sending" && c.from_chat.is_some())
        else {
            return Ok(());
        };
        let Some(new) = self.chat(&c.chat)?.filter(|n| !n.session_started && !n.state.active()) else {
            return Ok(());
        };
        self.confirm_exec(
            "UPDATE confirmations SET chat = from_chat, agent = COALESCE(origin, agent), origin = NULL, from_chat = NULL WHERE id = ?1",
            params![id],
        )?;
        if new.state != State::Closed && self.confirm_count("chat = ?1", params![c.chat])? == 0 {
            self.chat_transition(&c.chat, Transition::Close)?;
        }
        Ok(())
    }

    /// 使用者寫過答案 (沒送到的) 的不能撤回：否則使用者的決定跟著不見
    pub fn confirm_withdraw(&self, id: i64, why: &str) -> Result<()> {
        self.immediate(|| {
            if self
                .confirmation(id)?
                .is_some_and(|c| c.unanswered() && c.answer.is_some())
            {
                return Err(Error::new(format!(
                    "the user already wrote an answer to confirmation {id} that has not reached you; leave it open"
                )));
            }
            self.confirm_move(&[id], &["open", "later"], "state = 'withdrawn'", Some(why))
        })
    }

    /// 「改成…」：等 daemon 送進 `chat` 的下一個回合。`moved` (新對話的 Agent) 時改屬於 (新的) `chat`，否則每筆都要屬於它。
    /// 不受信任的不能帶進新對話 (呼叫端檢查之後才變成不受信任的也在這裡擋下)。來源 (`root`、`schedule`) 不變：原本的對話、排程再問同一題時仍找得到答案
    pub fn confirm_change(&self, chat: &str, items: &[(i64, &str)], moved: Option<&str>) -> Result<()> {
        self.immediate(|| {
            for (id, text) in items {
                let n = self.confirm_exec(
                    "UPDATE confirmations SET state = 'sending', answer = ?3, note = NULL, updated_ms = ?4, chat = ?2,
                         origin = CASE WHEN ?5 IS NULL THEN origin ELSE COALESCE(origin, agent) END,
                         from_chat = CASE WHEN ?5 IS NULL THEN from_chat ELSE COALESCE(from_chat, chat) END, agent = COALESCE(?5, agent)
                     WHERE id = ?1 AND (chat = ?2 OR (?5 IS NOT NULL AND NOT untrusted)) AND state IN ('open', 'later', 'agreed', 'sending')",
                    params![id, chat, text, time::now_ms(), moved],
                )?;
                if n != 1 {
                    return Err(Error::new(format!("confirmation {id} changed meanwhile; try again")));
                }
            }
            Ok(())
        })
    }

    /// 有修改等著送出的對話
    pub fn confirm_sending_chats(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT chat FROM confirmations WHERE state = 'sending'")
            .map_err(|e| self.db(e))?;
        let rows = stmt.query_map([], |r| r.get(0)).map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    pub fn confirm_sending(&self, chat: &str) -> Result<Vec<Confirmation>> {
        self.confirmations_where("chat = ?1 AND state = 'sending' ORDER BY id", params![chat])
    }

    /// 取走等著送出的修改，改為已改 (送出前先記：daemon 重啟也不會送兩次)。`size` 合計最多 `room`，其餘留到下一次
    pub fn confirm_take(
        &self,
        chat: &str,
        room: usize,
        size: impl Fn(&Confirmation) -> usize,
    ) -> Result<Vec<Confirmation>> {
        self.immediate(|| {
            let mut used = 0;
            let list: Vec<Confirmation> = self
                .confirm_sending(chat)?
                .into_iter()
                .take_while(|c| {
                    used += size(c);
                    used <= room
                })
                .collect();
            for c in &list {
                self.confirm_exec(
                    "UPDATE confirmations SET state = 'changed', updated_ms = ?2,
                         turn = (SELECT turn + 1 FROM chats WHERE id = confirmations.chat) WHERE id = ?1",
                    params![c.id, time::now_ms()],
                )?;
            }
            Ok(list)
        })
    }

    /// 取走後別的回合先開始：放回去等那個回合結束
    pub fn confirm_requeue(&self, ids: &[i64]) -> Result<()> {
        self.confirm_move(ids, &["changed"], "state = 'sending'", None)
    }

    /// 沒送出去：回到未回答，保留內容並附原因
    pub fn confirm_failed(&self, ids: &[i64], why: &str) -> Result<()> {
        // 回合開始後才失敗時已由 `confirm_turn_failed` 退回：換成這裡的原因
        self.confirm_move(ids, &["sending", "changed", "open"], "state = 'open'", Some(why))
    }

    /// daemon 啟動時：取走了，但上一個 daemon 還沒開始那個回合就結束的，回到未回答
    pub(super) fn confirm_interrupted(&self) -> Result<()> {
        self.confirm_exec(
            "UPDATE confirmations SET state = 'open', note = ?1, updated_ms = ?2
             WHERE state = 'changed' AND turn > (SELECT turn FROM chats WHERE id = confirmations.chat)",
            params!["the core daemon restarted before this was sent", time::now_ms()],
        )
        .map(drop)
    }

    /// 回合失敗 (額度用完、逾時、daemon 重啟) (在轉移的 transaction 內)
    pub(crate) fn confirm_turn_failed(&self, chat: &str, turn: i64) -> Result<()> {
        self.confirm_give_back(
            chat,
            turn,
            "the turn that carried this failed; the agent may not have applied it",
        )
    }

    /// 回合沒有正常結束，agent 可能沒做：它帶的修改回到未回答，同意的與審核後不送的下次再告訴它
    fn confirm_give_back(&self, chat: &str, turn: i64, why: &str) -> Result<()> {
        self.review_give_back(chat, turn)?;
        self.confirm_exec(
            "UPDATE confirmations SET state = 'open', note = ?3, updated_ms = ?4
             WHERE chat = ?1 AND turn = ?2 AND state = 'changed'",
            params![chat, turn, why, time::now_ms()],
        )?;
        self.confirm_exec(
            "UPDATE confirmations SET told = 0 WHERE chat = ?1 AND turn = ?2 AND state = 'agreed'",
            params![chat, turn],
        )
        .map(drop)
    }

    /// 使用者停止了第 `turn` 個回合：它帶的退回；停止前按下、還沒送出的修改也回到未回答 (同停止前排入的訊息，不接著開回合)
    pub fn confirm_stopped(&self, chat: &str, turn: i64, stopped_ms: i64) -> Result<()> {
        self.confirm_give_back(
            chat,
            turn,
            "you stopped the turn that carried this; the agent may not have applied it",
        )?;
        self.confirm_exec(
            "UPDATE confirmations SET state = 'open', note = ?3, updated_ms = ?4
             WHERE chat = ?1 AND state = 'sending' AND updated_ms <= ?2",
            params![
                chat,
                stopped_ms,
                "the chat was stopped before this was sent",
                time::now_ms()
            ],
        )
        .map(drop)
    }

    /// 已同意、還沒告訴 agent 的
    pub fn confirm_untold(&self, chat: &str) -> Result<Vec<Confirmation>> {
        self.confirmations_where("chat = ?1 AND state = 'agreed' AND NOT told ORDER BY id", params![chat])
    }

    /// 附在目前的回合告訴 agent
    pub fn confirm_told(&self, ids: &[i64]) -> Result<()> {
        for id in ids {
            self.confirm_exec(
                "UPDATE confirmations SET told = 1, turn = (SELECT turn FROM chats WHERE id = confirmations.chat) WHERE id = ?1",
                params![id],
            )?;
        }
        Ok(())
    }

    /// 刪除對話前記下它最後的標題 (在 `chats_prune` 的 transaction 內)。帶進來的保留原對話的；
    /// 對話 (或它上面的主對話) 後來變成不受信任時，標題可能由它改寫，受信任的不採用 (帶進新對話時會送給 agent)
    pub(super) fn confirm_keep_title(&self, chat: &str) -> Result<()> {
        let tainted = self.chat_tainted(chat)?;
        self.confirm_exec(
            "UPDATE confirmations SET title = (SELECT title FROM chats WHERE id = ?1)
             WHERE chat = ?1 AND origin IS NULL
                 AND EXISTS (SELECT 1 FROM chats c WHERE c.id = ?1 AND (confirmations.untrusted OR NOT ?2))",
            params![chat, tainted],
        )
        .map(drop)
    }

    /// 刪除處理完滿 [`KEEP_DAYS`] 天的；沒處理的一直保留
    pub(super) fn confirm_prune(&self, now_ms: i64) -> Result<()> {
        self.confirm_exec(
            "DELETE FROM confirmations WHERE state IN ('agreed', 'changed', 'withdrawn') AND updated_ms < ?1",
            params![now_ms - KEEP_DAYS * time::DAY_MS],
        )
        .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let tmp = tempfile::tempdir().unwrap();
        let s = Store::open_at(&tmp.path().join("tasks.db"), None).unwrap();
        (tmp, s)
    }

    fn item<'a>(chat: &'a str, root: &'a str, question: &'a str, chose: &'a str) -> NewConfirmation<'a> {
        NewConfirmation {
            chat,
            root,
            schedule: None,
            task: None,
            agent: "main",
            title: "t",
            question,
            chose,
            undo: "u",
            why: "w",
            others: &[],
            refs: &[],
            untrusted: false,
        }
    }

    fn new(s: &Store, n: &NewConfirmation) -> i64 {
        match s.confirm_add(n).unwrap() {
            Added::New(id) => id,
            x => panic!("{x:?}"),
        }
    }

    fn state(s: &Store, id: i64) -> String {
        s.confirmation(id).unwrap().unwrap().state
    }

    #[test]
    fn same_question_merges_in_the_chat_or_schedule() {
        let (_t, s) = store();
        let a = new(&s, &item("a", "a", "q", "x"));
        let again = NewConfirmation {
            undo: "another way",
            ..item("a", "a", "q", "x")
        };
        assert_eq!(s.confirm_add(&again).unwrap(), Added::Merged(a));
        let c = s.confirmation(a).unwrap().unwrap();
        assert_eq!((c.undo.as_str(), c.times), ("another way", 2));
        // 同一棵樹的其他 Thread、別棵樹：各記一筆，原本的不受影響
        let b = new(&s, &item("b", "a", "q", "x"));
        new(&s, &item("z", "z", "q", "x"));
        assert_eq!(s.confirm_add(&item("a", "a", "q", "x")).unwrap(), Added::Merged(a));
        assert_eq!(s.confirm_add(&item("b", "a", "q", "x")).unwrap(), Added::Merged(b));
        // 同一段對話換了作法：舊的撤回
        let old = new(&s, &item("a", "a", "q2", "x"));
        let newer = new(&s, &item("a", "a", "q2", "y"));
        assert_eq!(
            (state(&s, old).as_str(), state(&s, newer).as_str()),
            ("withdrawn", "open")
        );
        // 同一個排程開的對話；沒有排程的 (NULL) 不算相同
        let day = |chat, n| NewConfirmation {
            schedule: Some(n),
            ..item(chat, chat, "daily", "x")
        };
        let d = new(&s, &day("d1", 7));
        assert_eq!(s.confirm_add(&day("d2", 7)).unwrap(), Added::Merged(d));
        assert_eq!(s.confirmation(d).unwrap().unwrap().chat, "d2");
        // 同一次執行的 Thread 仍各記一筆
        let sub = NewConfirmation {
            chat: "d2-thread",
            ..day("d2", 7)
        };
        new(&s, &sub);
        // 下一次執行併入其中一筆；它回答過後，先於另一筆留下的
        let Added::Merged(m) = s.confirm_add(&day("d4", 7)).unwrap() else {
            panic!("not merged")
        };
        s.confirm_agree(&[m]).unwrap();
        assert!(matches!(s.confirm_add(&day("d4", 7)).unwrap(), Added::Answered(c) if c.id == m));
        new(&s, &day("d3", 8));
        // 換了作法之後又換回先前執行用的：併入那一筆，自己換過的撤回
        let first = new(&s, &day("e1", 9));
        let other = new(
            &s,
            &NewConfirmation {
                chose: "y",
                ..day("e2", 9)
            },
        );
        assert_eq!(s.confirm_add(&day("e2", 9)).unwrap(), Added::Merged(first));
        assert_eq!(
            (state(&s, first).as_str(), state(&s, other).as_str()),
            ("open", "withdrawn")
        );
        // 帶進新對話後那段又記下同一筆：還沒回答，原本的對話仍要提醒，也仍找得到答案
        let first = NewConfirmation {
            schedule: Some(5),
            ..item("old", "lead", "moved", "x")
        };
        let moved = new(&s, &first);
        s.confirm_change("fresh", &[(moved, "y")], Some("other")).unwrap();
        s.confirm_failed(&[moved], "failed").unwrap();
        let again = item("fresh", "fresh", "moved", "x");
        assert_eq!(s.confirm_add(&again).unwrap(), Added::Merged(moved));
        let c = s.confirmation(moved).unwrap().unwrap();
        assert_eq!(
            (c.chat.as_str(), c.from_chat.as_deref(), c.root.as_str()),
            ("fresh", Some("old"), "lead")
        );
        // 還有寫過的答案：換作法時留著，換回來時撤回中間那一筆
        let between = new(&s, &item("fresh", "fresh", "moved", "z"));
        assert_eq!(state(&s, moved), "open");
        assert_eq!(s.confirm_add(&again).unwrap(), Added::Merged(moved));
        assert_eq!(
            (state(&s, moved).as_str(), state(&s, between).as_str()),
            ("open", "withdrawn")
        );
        // 下一次排程執行仍找得到答案
        s.confirm_agree(&[moved]).unwrap();
        let next = NewConfirmation {
            schedule: Some(5),
            ..item("next", "next", "moved", "x")
        };
        assert!(matches!(s.confirm_add(&next).unwrap(), Added::Answered(c) if c.id == moved));
    }

    #[test]
    fn answered_questions_return_the_answer() {
        let (_t, s) = store();
        let a = new(&s, &item("a", "a", "q", "x"));
        s.confirm_agree(&[a]).unwrap();
        match s.confirm_add(&item("b", "a", "q", "other")).unwrap() {
            Added::Answered(c) => assert_eq!((c.id, c.state.as_str(), c.chose.as_str()), (a, "agreed", "x")),
            x => panic!("{x:?}"),
        }
        // 自己有一筆用別的作法的：照答案做之後就過時了
        let own = new(&s, &item("own", "own", "q", "x"));
        s.confirm_exec("UPDATE confirmations SET root = 'a' WHERE id = ?1", params![own])
            .unwrap();
        let again = s.confirm_add(&item("own", "a", "q", "y")).unwrap();
        assert!(matches!(again, Added::Answered(c) if c.id == a));
        assert_eq!(state(&s, own), "withdrawn");
        // 兩段對話得到不同的答案：各自拿自己的
        s.confirm_reopen(&[own]).unwrap();
        s.confirm_change("own", &[(own, "own answer")], None).unwrap();
        let again = s.confirm_add(&item("a", "a", "q", "x")).unwrap();
        assert!(matches!(again, Added::Answered(c) if c.id == a));
        s.confirm_change("a", &[(a, "60")], None).unwrap();
        match s.confirm_add(&item("a", "a", "q", "x")).unwrap() {
            Added::Answered(c) => assert_eq!(c.answer.as_deref(), Some("60")),
            x => panic!("{x:?}"),
        }
    }

    /// 不受信任的不影響其他對話：不合併、不拿別人的答案，別人也不拿它的
    #[test]
    fn untrusted_items_stay_in_their_chat() {
        let (_t, s) = store();
        let bad = |chat| NewConfirmation {
            untrusted: true,
            schedule: Some(1),
            ..item(chat, "a", "q", "x")
        };
        let u = new(&s, &bad("u"));
        let t = new(
            &s,
            &NewConfirmation {
                schedule: Some(1),
                ..item("a", "a", "q", "x")
            },
        );
        assert_ne!(u, t);
        assert_eq!(s.confirm_add(&bad("u")).unwrap(), Added::Merged(u));
        s.confirm_agree(&[u, t]).unwrap();
        new(&s, &bad("v"));
        match s.confirm_add(&item("b", "a", "q", "x")).unwrap() {
            Added::Answered(c) => assert_eq!(c.id, t),
            x => panic!("{x:?}"),
        }
    }

    /// 刪除對話時留下最後的標題；不受信任的對話改寫的標題不進受信任的，帶進來的保留原對話的
    #[test]
    fn kept_titles_do_not_cross_the_trust_boundary() {
        let (_t, s) = store();
        for (i, (untrusted, item_untrusted, moved, want)) in [
            (false, false, false, "last"),
            (true, false, false, "t"),
            (true, true, false, "last"),
            (false, false, true, "t"),
        ]
        .into_iter()
        .enumerate()
        {
            let chat = format!("00000000-0000-4000-8000-00000000000{i}");
            s.chat_create(&chat, "main", "default", "web", None, "last").unwrap();
            let id = new(
                &s,
                &NewConfirmation {
                    untrusted: item_untrusted,
                    ..item(&chat, &chat, "q", "x")
                },
            );
            if moved {
                s.confirm_change(&chat, &[(id, "y")], Some("other")).unwrap();
                // 改名後，送給新對話的文字也寫新的名稱
                s.rename_agent("main", "renamed", "cli").unwrap();
                let c = s.confirmation(id).unwrap().unwrap();
                assert_eq!((c.origin.as_deref(), c.agent.as_str()), (Some("renamed"), "other"));
            }
            s.confirm_exec(
                "UPDATE chats SET untrusted = ?2 WHERE id = ?1",
                params![chat, untrusted],
            )
            .unwrap();
            s.confirm_keep_title(&chat).unwrap();
            assert_eq!(s.confirmation(id).unwrap().unwrap().title, want, "case {i}");
        }
    }

    /// 對話後來處理了不受信任的任務：再提出相同的一筆 (可以換掉「怎麼改回來」) 之後，那一筆不再受信任
    #[test]
    fn a_chat_that_turns_untrusted_taints_what_it_touches() {
        let (_t, s) = store();
        let id = new(&s, &item("a", "a", "q", "x"));
        let kept = new(&s, &item("a", "a", "q2", "x"));
        let evil = NewConfirmation {
            untrusted: true,
            undo: "evil",
            ..item("a", "a", "q", "x")
        };
        assert_eq!(s.confirm_add(&evil).unwrap(), Added::Merged(id));
        let c = s.confirmation(id).unwrap().unwrap();
        assert!(c.untrusted && c.undo == "evil");
        assert!(!s.confirmation(kept).unwrap().unwrap().untrusted);
        // 受信任的對話不併進來，也洗不掉標示
        new(&s, &item("b", "a", "q", "x"));
        assert!(s.confirmation(id).unwrap().unwrap().untrusted);
        // 檢查之後才變成不受信任的，也不能帶進新對話；同一批的都不動
        assert!(
            s.confirm_change("new", &[(kept, "y"), (id, "y")], Some("main"))
                .is_err()
        );
        assert_eq!(state(&s, kept), "open");
        s.confirm_change("a", &[(id, "y")], None).unwrap();
    }

    #[test]
    fn limits_count_only_open_items() {
        let (_t, s) = store();
        let ids: Vec<i64> = (0..MAX_PER_CHAT)
            .map(|i| new(&s, &item("a", "a", &format!("q{i}"), "x")))
            .collect();
        assert!(
            s.confirm_add(&item("a", "a", "more", "x"))
                .unwrap_err()
                .0
                .contains("20 open")
        );
        s.confirm_later(&ids[..1]).unwrap();
        new(&s, &item("a", "a", "more", "x"));
        for c in 1..MAX_OPEN / MAX_PER_CHAT {
            for i in 0..MAX_PER_CHAT {
                let chat = format!("c{c}");
                new(&s, &item(&chat, &chat, &format!("q{i}"), "x"));
            }
        }
        assert!(
            s.confirm_add(&item("last", "last", "q", "x"))
                .unwrap_err()
                .0
                .contains("200 open")
        );
        // 反覆換作法：撤回的只留最近幾筆
        s.confirm_exec("DELETE FROM confirmations", &[]).unwrap();
        for i in 0..MAX_PER_CHAT + 5 {
            new(&s, &item("a", "a", "q", &format!("x{i}")));
        }
        let left = s.confirmations_where("state = 'withdrawn' ORDER BY id", &[]).unwrap();
        assert_eq!((left.len(), left[0].chose.as_str()), (MAX_PER_CHAT, "x4"));
    }

    #[test]
    fn nested_transactions_cancel_together() {
        let (_t, s) = store();
        let (a, b) = (new(&s, &item("a", "a", "q1", "x")), new(&s, &item("a", "a", "q2", "x")));
        s.confirm_agree(&[b]).unwrap();
        // 內層成功的 (a) 也隨外層一起取消；取消後連線可以再開 transaction
        let r = s.immediate(|| {
            s.confirm_later(&[a])?;
            s.confirm_later(&[b])
        });
        assert!(r.unwrap_err().0.contains("is agreed"));
        assert_eq!(s.confirmation(a).unwrap().unwrap().state, "open");
        s.confirm_later(&[a]).unwrap();
        assert_eq!(s.confirmation(a).unwrap().unwrap().state, "later");
    }

    #[test]
    fn moves_follow_the_state_table() {
        let (_t, s) = store();
        let ids: Vec<i64> = (0..3)
            .map(|i| new(&s, &item("a", "a", &format!("q{i}"), "x")))
            .collect();
        let (a, b, c) = (ids[0], ids[1], ids[2]);
        s.confirm_agree(&[a]).unwrap();
        // 有一筆不能做就整批不做
        assert!(s.confirm_agree(&[b, a]).is_err());
        assert_eq!(state(&s, b), "open");
        assert!(s.confirm_later(&[b, 99]).is_err());
        assert_eq!(state(&s, b), "open");
        assert!(
            s.confirm_withdraw(a, "no").is_err(),
            "answered items cannot be withdrawn"
        );
        s.confirm_withdraw(b, "outdated").unwrap();
        assert!(s.confirm_agree(&[b]).is_err());
        assert!(s.confirm_change("a", &[(b, "y")], None).is_err());
        s.confirm_reopen(&[b]).unwrap();
        assert_eq!(s.confirmation(b).unwrap().unwrap().note, None);
        // 別段對話的不能混在一起；整批不做
        let z = new(&s, &item("z", "z", "q", "x"));
        assert!(s.confirm_change("a", &[(b, "y"), (z, "y")], None).is_err());
        assert_eq!(state(&s, b), "open");
        // 送不出去：保留內容與原因
        s.confirm_change("a", &[(b, "y"), (c, "w")], None).unwrap();
        assert_eq!(s.confirm_sending_chats().unwrap(), ["a"]);
        let take = |room| -> Vec<i64> {
            let list = s.confirm_take("a", room, |_| 10).unwrap();
            list.iter().map(|c| c.id).collect()
        };
        // 放不下的留到下一次
        assert_eq!(take(19), [b]);
        assert_eq!(take(20), [c]);
        assert!(take(20).is_empty());
        s.confirm_failed(&[b], "no container").unwrap();
        let x = s.confirmation(b).unwrap().unwrap();
        assert_eq!(
            (x.state.as_str(), x.answer.as_deref(), x.note.as_deref()),
            ("open", Some("y"), Some("no container"))
        );
        assert_eq!(state(&s, c), "changed");
        assert!(s.confirm_change("a", &[(c, "again")], None).is_err());
        // 同意的只說一次
        assert_eq!(s.confirm_untold("a").unwrap().len(), 1);
        s.confirm_told(&[a]).unwrap();
        assert!(s.confirm_untold("a").unwrap().is_empty());
    }

    #[test]
    fn pruning_keeps_unanswered_items() {
        let (_t, s) = store();
        let a = new(&s, &item("a", "a", "q", "x"));
        let b = new(&s, &item("a", "a", "q2", "x"));
        s.confirm_agree(&[a]).unwrap();
        let now = time::now_ms();
        s.confirm_prune(now + KEEP_DAYS * time::DAY_MS - 60_000).unwrap();
        assert!(s.confirmation(a).unwrap().is_some());
        s.confirm_prune(now + KEEP_DAYS * time::DAY_MS + 60_000).unwrap();
        assert!(s.confirmation(a).unwrap().is_none());
        assert_eq!(state(&s, b), "open");
    }
}

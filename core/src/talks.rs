//! 用量分析的關係圖 (`docs/web/screens.md`「用量分析」)：誰主動找誰。[`Store`] 的子模組。
//!
//! 來源是主機的稽核 ([`crate::audit`])：上次讀到哪裡就從那裡接著讀 ([`Store::talks_read`])，讀過的存在 `talks`。
//! 對話、Thread、大廳、交接與流程都已先寫稽核才執行，所以不必在每個送出的地方另記一次；保留的期間同用量。

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::Path;

use rusqlite::{OptionalExtension, params};
use serde_json::Value;
use uran_web_proto::usage::{Talk, TalkKind, TalkThread, TalkView};

use super::{Store, USAGE_DAYS};
use crate::error::{Error, Result};
use crate::time;

/// 一次最多回幾筆 (誰找誰)
pub const MAX_TALKS: usize = 500;
/// 稽核的一行最多讀多少：再長的不是這裡要的
const MAX_LINE: usize = 64 * 1024;
/// 名稱與 id 的上限 (稽核的內容可能是舊版寫的)
const MAX_NAME: usize = 100;

/// 其他主機的 Thread，不知道是哪個 Agent (`<主機>:?`)
const UNKNOWN: &str = "?";

pub const YOU: &str = "you";

/// 稽核中的一次「誰找誰」。Agent 為空字串：你
#[derive(Debug, Clone, PartialEq, Eq)]
struct Said {
    ts_ms: i64,
    kind: TalkKind,
    from: (String, Option<String>),
    to: (String, Option<String>),
    /// `to` 的對話是 Thread
    thread: bool,
    /// 流程的執行：由誰開始的要另外查
    run: Option<i64>,
}

fn text(v: &Value) -> Option<String> {
    v.as_str()
        .filter(|s| !s.is_empty() && s.len() <= MAX_NAME)
        .map(str::to_string)
}

/// 一行稽核中的「誰找誰」。只算主動找對方：回覆、`report`、排入後真正送出 (`send_queued`、`send_now`) 不重複算
fn said(line: &str) -> Vec<Said> {
    // 先以文字篩掉不相關的 (多數是設定與執行紀錄)，再解析 JSON
    if !["chat", "lobby", "handoff", "flow"]
        .iter()
        .any(|e| line.contains(&format!(r#""event":"{e}""#)))
    {
        return Vec::new();
    }
    parse(line).unwrap_or_default()
}

fn parse(line: &str) -> Option<Vec<Said>> {
    let v: Value = serde_json::from_str(line).ok()?;
    let ts_ms = time::parse_rfc3339(v["ts"].as_str()?)?;
    let (agent, chat) = (text(&v["agent"]), text(&v["chat"]));
    let one = |kind, from, to, thread| {
        vec![Said {
            ts_ms,
            kind,
            from,
            to,
            thread,
            run: None,
        }]
    };
    let you = || (String::new(), None);
    let far = |name: String| match text(&v["host"]) {
        Some(h) if crate::agents::split_far(&name).is_none() => crate::agents::far_name(&h, &name),
        _ => name,
    };
    // 其他主機的 Thread 不知道是哪個 Agent：看得到開它的那筆 (`spawn`) 時由那筆找
    let unknown = || text(&v["host"]).map_or_else(String::new, |h| crate::agents::far_name(&h, UNKNOWN));
    Some(match (v["event"].as_str()?, v["action"].as_str().unwrap_or_default()) {
        ("chat", "start" | "send" | "queue") => one(TalkKind::Say, you(), (agent?, chat), false),
        ("chat", a @ ("spawn" | "message" | "message_queue" | "peer")) => {
            let kind = if a == "spawn" {
                TalkKind::Spawn
            } else {
                TalkKind::Message
            };
            // 其他主機的 Thread 只記了 id 與主機
            let to = text(&v["to"]).unwrap_or_else(unknown);
            one(kind, (agent?, chat), (to, Some(text(&v["thread"])?)), true)
        }
        ("chat", "host_direct") => match v["tool"].as_str()? {
            // 舊版沒有記 Thread 的 id：算成找那個 Agent
            "spawn_thread" => {
                let thread = text(&v["thread"]);
                let is = thread.is_some();
                one(TalkKind::Spawn, (agent?, chat), (far(text(&v["to"])?), thread), is)
            }
            "message_thread" => one(
                TalkKind::Message,
                (agent?, chat),
                (unknown(), Some(text(&v["to"])?)),
                true,
            ),
            _ => return None,
        },
        ("lobby", a @ ("send" | "mention")) => {
            let from = if a == "send" { you() } else { (agent?, chat) };
            v["to"]
                .as_array()?
                .iter()
                // 請其他主機的大廳送出的只有名稱，是那一台的說法：`you` 為這台
                .filter_map(|t| {
                    text(&t["agent"]).or_else(|| {
                        let name = text(t)?;
                        Some(match crate::agents::split_far(&name) {
                            Some((h, own)) if v["you"] == h => own.to_string(),
                            _ => far(name),
                        })
                    })
                })
                .flat_map(|to| one(TalkKind::Lobby, from.clone(), (to, None), false))
                .collect()
        }
        ("handoff", _) => one(TalkKind::Handoff, (agent?, chat), (text(&v["to"])?, None), false),
        // 其他主機的流程交來的 (`via` 為 host)：由那一台記
        ("flow", "turn") if v["via"] != "host" => {
            // 請其他主機做的步驟：`agent` 只有名稱，主機在 `host`
            let mut s = one(TalkKind::Flow, you(), (far(agent?), chat), false);
            s[0].run = Some(v["id"].as_i64()?);
            s
        }
        _ => return None,
    })
}

/// 從 `offset` 起的完整的行；回傳讀到哪裡 (寫到一半的那行下次再讀)
fn read_lines(path: &Path, offset: u64, each: &mut dyn FnMut(&str)) -> std::io::Result<u64> {
    let mut f = std::fs::File::open(path)?;
    let mut at = f.seek(SeekFrom::Start(offset))?;
    let mut r = BufReader::with_capacity(256 * 1024, f);
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = r.read_until(b'\n', &mut line)?;
        if n == 0 || line.last() != Some(&b'\n') {
            return Ok(at);
        }
        at += n as u64;
        if n <= MAX_LINE
            && let Ok(s) = std::str::from_utf8(&line)
        {
            each(s);
        }
    }
}

impl Store {
    /// 讀入上次之後的稽核 (`dir`)，並刪除超過 [`USAGE_DAYS`] 天的。第一次讀時補回這段期間的
    pub fn talks_read(&self, dir: &Path) -> Result<()> {
        let since = time::now_ms() - USAGE_DAYS * time::DAY_MS;
        let oldest = time::date(since);
        let from = self.talks_marks()?;
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(Error::io(dir.display(), e)),
        };
        // 每個日檔各記讀到哪裡：時鐘曾經超前而多出之後日期的檔案時，之間的日子仍會讀
        let mut days: Vec<String> = entries
            .flatten()
            .filter_map(|e| crate::audit::file_date(e.file_name().to_str()?).map(str::to_string))
            .filter(|d| *d >= oldest)
            .collect();
        days.sort();
        let mut list = Vec::new();
        let mut to = BTreeMap::new();
        for day in days {
            let path = dir.join(format!("{day}.jsonl"));
            let start = from.get(&day).copied();
            // 檔案比上次短 (換了一份)：從頭讀會重複，從現在的結尾接著
            let len = std::fs::metadata(&path)
                .map_err(|e| Error::io(path.display(), e))?
                .len();
            if start == Some(len) {
                continue;
            }
            let end = read_lines(&path, start.unwrap_or(0).min(len), &mut |l| {
                list.extend(said(l).into_iter().filter(|s| s.ts_ms >= since));
            })
            .map_err(|e| Error::io(path.display(), e))?;
            if start != Some(end) {
                to.insert(day, end);
            }
        }
        if to.is_empty() {
            return Ok(());
        }
        self.immediate(|| {
            // 同時有另一個程序讀完：它已經存了
            if self.talks_marks()? != from {
                return Ok(());
            }
            for s in &list {
                self.talked_add(s)?;
            }
            let run =
                |sql: &str, p: &[&dyn rusqlite::ToSql]| self.conn.execute(sql, p).map(drop).map_err(|e| self.db(e));
            for (day, end) in &to {
                run(
                    "INSERT INTO talks_read (day, offset) VALUES (?1, ?2) ON CONFLICT (day) DO UPDATE SET offset = ?2",
                    &[day, &(*end as i64)],
                )?;
            }
            run("DELETE FROM talks_read WHERE day < ?1", &[&oldest])?;
            run("DELETE FROM talks WHERE ts_ms < ?1", &[&since])
        })
    }

    fn talks_marks(&self) -> Result<BTreeMap<String, u64>> {
        let mut q = self
            .conn
            .prepare("SELECT day, offset FROM talks_read")
            .map_err(|e| self.db(e))?;
        q.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)?.max(0) as u64)))
            .and_then(Iterator::collect)
            .map_err(|e| self.db(e))
    }

    fn talked_add(&self, s: &Said) -> Result<()> {
        // 流程的步驟算成開始流程的人找它：Agent 開始的為那個 Agent，其他為你
        let by: Option<(Option<String>, Option<String>)> = match s.run {
            Some(id) => self
                .conn
                .query_row("SELECT agent, chat FROM flow_runs WHERE id = ?1", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()
                .map_err(|e| self.db(e))?,
            None => None,
        };
        let (from, chat) = match by {
            Some((Some(agent), chat)) => (agent, chat),
            _ => s.from.clone(),
        };
        self.conn
            .execute(
                "INSERT INTO talks (ts_ms, kind, from_agent, from_chat, to_agent, to_chat, thread) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![s.ts_ms, kind_str(s.kind), from, chat, s.to.0, s.to.1, s.thread],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// `[from, to)` 的誰找誰。`agent` 指定時只含它與它的 Thread 的
    pub fn talks(&self, from: i64, to: i64, agent: Option<&str>) -> Result<TalkView> {
        let mut known = Known {
            store: self,
            threads: BTreeMap::new(),
        };
        let mut q = self
            .conn
            .prepare(
                "SELECT kind, from_agent, from_chat, to_agent, to_chat, COUNT(*), MAX(ts_ms) AS last FROM talks
                 WHERE ts_ms >= ?1 AND ts_ms < ?2 GROUP BY 1, 2, 3, 4, 5 ORDER BY last DESC",
            )
            .map_err(|e| self.db(e))?;
        let rows = q
            .query_map(params![from, to], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    (r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?),
                    (r.get::<_, String>(3)?, r.get::<_, Option<String>>(4)?),
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                ))
            })
            .map_err(|e| self.db(e))?;
        let mut pairs: BTreeMap<(String, String), Talk> = BTreeMap::new();
        for row in rows {
            let (kind, a, b, count, last) = row.map_err(|e| self.db(e))?;
            let Some(kind) = kind_of(&kind) else { continue };
            let (Some((from, by)), Some((to, of))) = (known.node(a.0, a.1)?, known.node(b.0, b.1)?) else {
                continue;
            };
            if from == to || agent.is_some_and(|x| !by.contains(&x.to_string()) && !of.contains(&x.to_string())) {
                continue;
            }
            let count = count.clamp(0, i64::from(u32::MAX)) as u32;
            let t = pairs.entry((from.clone(), to.clone())).or_insert_with(|| Talk {
                from,
                to,
                count: 0,
                last_ms: 0,
                kinds: BTreeMap::new(),
            });
            t.count = t.count.saturating_add(count);
            t.last_ms = t.last_ms.max(last.max(0) as u64);
            let k = t.kinds.entry(kind).or_default();
            *k = k.saturating_add(count);
        }
        let mut list: Vec<Talk> = pairs.into_values().collect();
        list.sort_by_key(|t| std::cmp::Reverse(t.last_ms));
        list.truncate(MAX_TALKS);
        let mut threads: BTreeMap<String, TalkThread> =
            known.threads.into_iter().filter_map(|(k, t)| Some((k, t?))).collect();
        threads.retain(|id, _| {
            let key = thread_key(id);
            list.iter().any(|t| t.from == key || t.to == key)
        });
        Ok(TalkView {
            asker: None,
            threads: threads.into_values().collect(),
            list,
        })
    }
}

fn kind_str(k: TalkKind) -> &'static str {
    match k {
        TalkKind::Say => "say",
        TalkKind::Spawn => "spawn",
        TalkKind::Message => "message",
        TalkKind::Lobby => "lobby",
        TalkKind::Handoff => "handoff",
        TalkKind::Flow => "flow",
    }
}

fn kind_of(s: &str) -> Option<TalkKind> {
    [
        TalkKind::Say,
        TalkKind::Spawn,
        TalkKind::Message,
        TalkKind::Lobby,
        TalkKind::Handoff,
        TalkKind::Flow,
    ]
    .into_iter()
    .find(|k| kind_str(*k) == s)
}

fn thread_key(id: &str) -> String {
    format!("thread:{id}")
}

/// 查過的對話：是 Thread 的話，它的 Agent、標題與最上層的主 Agent
struct Known<'a> {
    store: &'a Store,
    threads: BTreeMap<String, Option<TalkThread>>,
}

/// 節點與篩選 Agent 時比對的名稱
type Node = (String, Vec<String>);

impl Known<'_> {
    fn node(&mut self, agent: String, chat: Option<String>) -> Result<Option<Node>> {
        if let Some(id) = chat
            && let Some(t) = self.thread(&id)?
        {
            return Ok(Some((thread_key(&id), vec![t.agent, t.root])));
        }
        Ok(Some(match agent.as_str() {
            "" => (YOU.to_string(), Vec::new()),
            a => (format!("agent:{a}"), vec![agent.clone()]),
        }))
    }

    /// 這段對話是 Thread 時的資料。對話刪除後由開它的那筆 (`spawn`) 找 Agent 與上層
    fn thread(&mut self, id: &str) -> Result<Option<TalkThread>> {
        if let Some(t) = self.threads.get(id) {
            return Ok(t.clone());
        }
        let t = self.look(id)?;
        self.threads.insert(id.to_string(), t.clone());
        Ok(t)
    }

    /// (標題、Agent、上層對話、上層的 Agent)；不是 Thread 時為 `None`
    #[allow(clippy::type_complexity)]
    fn up(&self, id: &str) -> Result<Option<(Option<String>, String, Option<String>, String)>> {
        let s = self.store;
        let chat = s.chat(id)?;
        if chat.as_ref().is_some_and(|c| c.parent.is_none()) {
            return Ok(None);
        }
        let first: Option<(String, Option<String>, String)> = s
            .conn
            .query_row(
                "SELECT to_agent, from_chat, from_agent FROM talks WHERE to_chat = ?1 AND thread != 0
                 ORDER BY kind != 'spawn', to_agent = '', ts_ms LIMIT 1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| s.db(e))?;
        Ok(match (chat, first) {
            (Some(c), first) => {
                let by = match &c.parent {
                    Some(p) => s.chat(p)?.map(|p| p.agent),
                    None => None,
                };
                let by = by.or(first.map(|f| f.2)).unwrap_or_else(|| c.agent.clone());
                Some((Some(c.title), c.agent, c.parent, by))
            }
            (None, Some((agent, chat, by))) => Some((None, agent, chat, by)),
            (None, None) => None,
        })
    }

    fn look(&self, id: &str) -> Result<Option<TalkThread>> {
        let Some((title, agent, mut parent, mut root)) = self.up(id)? else {
            return Ok(None);
        };
        // Thread 開的 Thread：往上找到主對話 (層數有上限，資料異常時也會停)
        for _ in 0..10 {
            let Some(p) = &parent else { break };
            let Some((_, _, next, by)) = self.up(p)? else { break };
            (parent, root) = (next, by);
        }
        // 只傳過訊息、找不到開它的那筆：不知道是哪個 Agent
        let agent = if agent.is_empty() { root.clone() } else { agent };
        Ok(Some(TalkThread {
            id: id.to_string(),
            host: crate::agents::split_far(&agent).map(|(h, _)| h.to_string()),
            agent,
            title,
            root,
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use serde_json::json;

    use super::*;

    struct Log {
        _tmp: tempfile::TempDir,
        dir: std::path::PathBuf,
        store: Store,
    }

    impl Log {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
            let store = Store::open(&home).unwrap();
            let dir = home.root.join(crate::audit::HOST_DIR);
            std::fs::create_dir_all(&dir).unwrap();
            Self { _tmp: tmp, dir, store }
        }

        /// 寫一行 `ago` 毫秒前的稽核
        fn put(&self, ago: i64, event: &str, mut v: Value) {
            let at = time::now_ms() - ago;
            v["ts"] = json!(time::rfc3339(at));
            v["source"] = json!("uran");
            v["event"] = json!(event);
            self.raw(at, &format!("{v}\n"));
        }

        fn raw(&self, at: i64, line: &str) {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.dir.join(format!("{}.jsonl", time::date(at))))
                .unwrap()
                .write_all(line.as_bytes())
                .unwrap();
        }

        fn view(&self, agent: Option<&str>) -> TalkView {
            self.store.talks_read(&self.dir).unwrap();
            self.store.talks(0, i64::MAX, agent).unwrap()
        }

        /// `誰 > 誰 次數`，依名稱排序
        fn lines(&self, agent: Option<&str>) -> Vec<String> {
            let mut out: Vec<String> = self
                .view(agent)
                .list
                .iter()
                .map(|t| {
                    assert_eq!(t.count, t.kinds.values().sum::<u32>());
                    format!("{} > {} {}", t.from, t.to, t.count)
                })
                .collect();
            out.sort();
            out
        }
    }

    const MAIN: &str = "00000000-0000-4000-8000-000000000001";
    const T1: &str = "00000000-0000-4000-8000-000000000011";
    const T2: &str = "00000000-0000-4000-8000-000000000012";

    fn spawn(chat: &str, agent: &str, thread: &str, to: &str) -> Value {
        json!({"action": "spawn", "agent": agent, "chat": chat, "thread": thread, "to": to})
    }

    #[test]
    fn you_agents_and_threads_become_nodes() {
        let l = Log::new();
        l.put(50, "chat", json!({"action": "start", "chat": MAIN, "agent": "main"}));
        l.put(49, "chat", json!({"action": "queue", "chat": MAIN, "agent": "main"}));
        // 同一則訊息之後真的送出、停止、回報、自動繼續：不再算
        for a in ["send_queued", "send_now", "stop", "auto_continue"] {
            l.put(48, "chat", json!({"action": a, "chat": MAIN, "agent": "main"}));
        }
        l.put(48, "chat", json!({"action": "report", "chat": T1, "agent": "dev"}));
        l.put(40, "chat", spawn(MAIN, "main", T1, "dev"));
        l.put(
            39,
            "chat",
            json!({"action": "message", "agent": "main", "chat": MAIN, "thread": T1, "to": "dev"}),
        );
        // Thread 開的 Thread、Thread 互傳、你直接對 Thread 說話
        l.put(38, "chat", spawn(T1, "dev", T2, "reviewer"));
        l.put(
            37,
            "chat",
            json!({"action": "peer", "agent": "reviewer", "chat": T2, "thread": T1, "to": "dev"}),
        );
        l.put(36, "chat", json!({"action": "send", "chat": T2, "agent": "reviewer"}));
        l.put(
            35,
            "lobby",
            json!({"action": "send", "to": [{"agent": "main", "chat": "x"}, {"agent": "dev", "chat": "y"}]}),
        );
        l.put(
            34,
            "lobby",
            json!({"action": "mention", "agent": "main", "chat": "x", "to": [{"agent": "dev", "chat": "y"}]}),
        );
        l.put(
            33,
            "handoff",
            json!({"agent": "dev", "chat": T1, "to": "main", "id": 1}),
        );
        let (t1, t2) = (format!("thread:{T1}"), format!("thread:{T2}"));
        let mut want = vec![
            "you > agent:main 3".to_string(),
            "you > agent:dev 1".into(),
            format!("agent:main > {t1} 2"),
            format!("{t1} > {t2} 1"),
            format!("{t2} > {t1} 1"),
            format!("you > {t2} 1"),
            "agent:main > agent:dev 1".into(),
            format!("{t1} > agent:main 1"),
        ];
        want.sort();
        assert_eq!(l.lines(None), want);
        // 對話已刪除：上層由開它的紀錄找到主 Agent
        let v = l.view(None);
        let t: Vec<_> = v
            .threads
            .iter()
            .map(|t| (t.agent.as_str(), t.root.as_str(), &t.title))
            .collect();
        assert_eq!(t, [("dev", "main", &None), ("reviewer", "main", &None)]);
        // 只看一個 Agent：它自己與它的 Thread；dev 另含以它執行的 Thread
        assert_eq!(l.lines(Some("main")).len(), 7);
        assert_eq!(l.lines(Some("reviewer")), {
            let mut w = vec![
                format!("{t1} > {t2} 1"),
                format!("{t2} > {t1} 1"),
                format!("you > {t2} 1"),
            ];
            w.sort();
            w
        });
        assert!(l.lines(Some("nobody")).is_empty());
    }

    #[test]
    fn titles_and_parents_come_from_the_chats() {
        let l = Log::new();
        l.store
            .chat_create(MAIN, "main", "default", "web", None, "主對話")
            .unwrap();
        l.store
            .chat_create(T1, "dev", "default", "web", None, "修登入")
            .unwrap();
        l.store
            .conn
            .execute("UPDATE chats SET parent = ?1 WHERE id = ?2", [MAIN, T1])
            .unwrap();
        l.put(5, "chat", json!({"action": "send", "chat": T1, "agent": "dev"}));
        let v = l.view(None);
        assert_eq!(v.list[0].to, format!("thread:{T1}"));
        let t = &v.threads[0];
        assert_eq!(
            (t.title.as_deref(), t.agent.as_str(), t.root.as_str()),
            (Some("修登入"), "dev", "main")
        );
        assert_eq!(t.host, None);
    }

    #[test]
    fn other_hosts_use_far_names() {
        let l = Log::new();
        let direct = |tool: &str, to: &str, thread: Value| json!({"action": "host_direct", "agent": "main", "chat": MAIN, "host": "vm1", "tool": tool, "to": to, "thread": thread});
        l.put(9, "chat", direct("spawn_thread", "dev", json!(T1)));
        l.put(8, "chat", direct("message_thread", T1, Value::Null));
        l.put(7, "chat", direct("read_thread", T1, Value::Null));
        // 舊版沒有記 Thread 的 id
        l.put(6, "chat", direct("spawn_thread", "ops", Value::Null));
        l.put(
            5,
            "lobby",
            json!({"action": "mention", "agent": "main", "chat": "x", "host": "hub", "you": "me", "to": ["web", "vm2:dev", "me:ops"]}),
        );
        // 由那一台記的
        l.put(
            4,
            "flow",
            json!({"action": "turn", "via": "host", "id": 1, "agent": "dev", "chat": "z"}),
        );
        let lines = l.lines(None);
        assert_eq!(
            lines,
            [
                "agent:main > agent:hub:web 1".to_string(),
                "agent:main > agent:ops 1".into(),
                "agent:main > agent:vm1:ops 1".into(),
                "agent:main > agent:vm2:dev 1".into(),
                format!("agent:main > thread:{T1} 2"),
            ]
        );
        let t = &l.view(None).threads[0];
        assert_eq!(
            (t.agent.as_str(), t.root.as_str(), t.host.as_deref()),
            ("vm1:dev", "main", Some("vm1"))
        );
    }

    /// 其他主機開的 Thread，只看得到傳給它的訊息：主機照紀錄，不借用傳訊息的那一方
    #[test]
    fn a_thread_known_only_by_a_message_keeps_its_host() {
        let l = Log::new();
        l.put(
            9,
            "chat",
            json!({"action": "peer", "agent": "main", "chat": MAIN, "host": "vm2", "thread": T2}),
        );
        let t = &l.view(None).threads[0];
        assert_eq!(
            (t.agent.as_str(), t.root.as_str(), t.host.as_deref()),
            ("vm2:?", "main", Some("vm2"))
        );
        // 有開它的那筆時用那筆的
        l.put(
            20,
            "chat",
            json!({"action": "host_direct", "agent": "main", "chat": MAIN, "host": "vm2", "tool": "spawn_thread", "to": "dev", "thread": T2}),
        );
        assert_eq!(l.view(None).threads[0].agent, "vm2:dev");
    }

    #[test]
    fn flow_steps_belong_to_who_started_the_run() {
        let l = Log::new();
        for (id, agent) in [(1, None), (2, Some("lead"))] {
            l.store
                .conn
                .execute(
                    "INSERT INTO flow_runs (id, flow, name, text, status, state, created_ms, updated_ms, agent) VALUES (?1, 1, 'f', '', 'done', '{}', 1, 1, ?2)",
                    params![id, agent],
                )
                .unwrap();
        }
        for id in [1, 2, 3] {
            l.put(
                5,
                "flow",
                json!({"action": "turn", "via": "daemon", "id": id, "agent": "dev", "chat": "c"}),
            );
        }
        // 請 vm1 做的步驟：是它的 dev，不是這台的
        l.put(
            4,
            "flow",
            json!({"action": "turn", "via": "daemon", "id": 2, "agent": "dev", "host": "vm1"}),
        );
        assert_eq!(
            l.lines(None),
            [
                "agent:lead > agent:dev 1",
                "agent:lead > agent:vm1:dev 1",
                "you > agent:dev 2"
            ]
        );
        assert_eq!(l.lines(Some("dev")).len(), 2);
    }

    #[test]
    fn every_line_is_read_once() {
        let l = Log::new();
        let say = || json!({"action": "send", "chat": MAIN, "agent": "main"});
        l.put(31 * time::DAY_MS, "chat", say());
        l.put(29 * time::DAY_MS, "chat", say());
        l.put(2 * time::DAY_MS, "chat", say());
        assert_eq!(l.lines(None), ["you > agent:main 2"], "only the last 30 days");
        assert_eq!(l.lines(None), ["you > agent:main 2"]);
        // 接在同一個日檔、換到下一個日檔
        l.put(2 * time::DAY_MS, "chat", say());
        l.put(0, "chat", say());
        assert_eq!(l.lines(None), ["you > agent:main 4"]);
        // 寫到一半的行：寫完才算，而且只算一次
        let line = format!(
            "{}\n",
            json!({"ts": time::rfc3339(time::now_ms()), "event": "chat", "action": "send", "chat": MAIN, "agent": "main"})
        );
        l.raw(time::now_ms(), &line[..20]);
        assert_eq!(l.lines(None), ["you > agent:main 4"]);
        l.raw(time::now_ms(), &line[20..]);
        assert_eq!(l.lines(None), ["you > agent:main 5"]);
        // 檔案變短：不重複算
        std::fs::write(l.dir.join(format!("{}.jsonl", time::date(time::now_ms()))), "").unwrap();
        assert_eq!(l.lines(None), ["you > agent:main 5"]);
    }

    /// 時鐘曾經超前：之後改回來，中間的日子仍會讀
    #[test]
    fn a_file_from_the_future_does_not_stop_reading() {
        let l = Log::new();
        let say = || json!({"action": "send", "chat": MAIN, "agent": "main"});
        l.put(-3 * time::DAY_MS, "chat", say());
        assert_eq!(l.lines(None).len(), 1);
        l.put(0, "chat", say());
        l.put(time::DAY_MS, "chat", say());
        assert_eq!(l.lines(None), ["you > agent:main 3"]);
        l.put(-3 * time::DAY_MS, "chat", say());
        assert_eq!(l.lines(None), ["you > agent:main 4"]);
    }

    /// 稽核的內容不合格時略過那一行，不影響其他行，也不會變成別人
    #[test]
    fn malformed_lines_are_skipped() {
        let l = Log::new();
        let now = time::now_ms();
        l.raw(now, "{\"event\":\"chat\" broken\n\n[]\n\"event\":\"chat\"\n");
        l.raw(now, "{\"event\":\"chat\",\"action\":\"send\",\"agent\":\"main\"}\n");
        for v in [
            json!({"action": "send", "chat": MAIN}),
            json!({"action": "send", "agent": ""}),
            json!({"action": "send", "agent": "x".repeat(101)}),
            json!({"action": "send", "agent": ["main"]}),
            json!({"action": "spawn", "agent": "main", "chat": MAIN, "to": "dev"}),
            json!({"action": "SEND", "agent": "main"}),
            json!({"action": "stop", "agent": "main", "note": "\"event\":\"lobby\""}),
        ] {
            l.put(1, "chat", v);
        }
        // Agent 寫的文字中有看起來像稽核的內容：只認最外層的欄位
        l.put(
            1,
            "gitlab",
            json!({"action": "send", "agent": "main", "text": r#"{"event":"chat","action":"send"}"#}),
        );
        l.put(
            1,
            "chat",
            json!({"action": "send", "agent": "main", "pad": "x".repeat(MAX_LINE)}),
        );
        l.put(1, "chat", json!({"action": "send", "agent": "ok"}));
        assert_eq!(l.lines(None), ["you > agent:ok 1"]);
    }

    #[test]
    fn renaming_an_agent_moves_its_talks() {
        let l = Log::new();
        l.put(9, "chat", spawn(MAIN, "main", T1, "dev"));
        l.put(
            8,
            "lobby",
            json!({"action": "mention", "agent": "dev", "to": [{"agent": "main"}]}),
        );
        l.store.talks_read(&l.dir).unwrap();
        l.store.rename_agent("main", "lead", "cli").unwrap();
        assert_eq!(
            l.lines(None),
            [
                "agent:dev > agent:lead 1".to_string(),
                format!("agent:lead > thread:{T1} 1")
            ]
        );
        assert_eq!(l.view(None).threads[0].root, "lead");
    }

    #[test]
    fn the_list_is_capped_with_only_its_threads() {
        let l = Log::new();
        for i in 0..MAX_TALKS + 20 {
            l.put(i as i64 + 1, "chat", spawn(MAIN, "main", &format!("t{i}"), "dev"));
        }
        let v = l.view(None);
        assert_eq!((v.list.len(), v.threads.len()), (MAX_TALKS, MAX_TALKS));
        assert_eq!(v.list[0].to, "thread:t0", "the newest first");
    }
}

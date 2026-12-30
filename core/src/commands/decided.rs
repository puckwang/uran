//! 做決定時的對話：由對話的事件找到 Agent 呼叫 tool 的那一刻，取出當時說的話與同一個回合改的檔案
//! (`docs/web/confirmations.md` 的「當時的對話」)。不另外存：對話刪除後就找不到。

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;
use uran_web_proto::chats::ChatEvent;
use uran_web_proto::confirmations::{EditView, Moment, SaidView};

use super::chat;
use super::web::Masker;
use crate::error::Result;
use crate::home::Home;
use crate::tasks::chats;

/// 決定之前 Agent 說的，最多幾段
const SAID: usize = 3;
/// 每段話、每處修改的一邊的上限 (字元)
const SAID_CHARS: usize = 4000;
const EDIT_CHARS: usize = 8000;
/// 最多幾處修改，與它們合計的上限 (bytes)
const MAX_EDITS: usize = 40;
const EDIT_BYTES: usize = 256 * 1024;
/// 一次讀的事件數與大小
const PAGE: usize = 500;
const PAGE_BYTES: usize = 8 * 1024 * 1024;
/// 用來比對的結果 (只有編號與一句說明)
const RESULT_BYTES: usize = 4 * 1024;
/// 事件與資料表的時間可能差一點 (不同時寫入)
const SLACK_MS: i64 = 60_000;

/// 要找的那一次呼叫
pub(super) struct Call<'a> {
    pub tools: &'a [&'a str],
    /// 參數 (太長時沒有) 與結果相符
    pub is: &'a dyn Fn(Option<&Value>, Option<&str>) -> bool,
    /// 這段時間之內 (毫秒)
    pub from_ms: i64,
    pub until_ms: i64,
    /// 相關的檔案 (`path` 或 `path:line`)：有相符的修改時只給它們
    pub refs: &'a [String],
}

/// 這段對話中最後一次相符的呼叫；找不到時為 `None`
pub(super) fn moment(home: &Home, mask: &Masker, id: &str, call: &Call) -> Result<Option<Moment>> {
    let path = chats::event_path(home, id)?;
    let Some(at) = find(&path, call)? else {
        return Ok(None);
    };
    let turn = turn_of(&path, &at)?;
    let show = |s: &str, max: usize| {
        let s = mask.stored(s);
        match s.char_indices().nth(max) {
            Some((i, _)) => (s[..i].to_string(), true),
            None => (s, false),
        }
    };
    let said = said(&turn, at.seq)
        .into_iter()
        .map(|e| {
            let (text, cut) = show(e.text.as_deref().unwrap_or_default(), SAID_CHARS);
            SaidView {
                user: e.kind == "user" && e.from.is_none(),
                text,
                truncated: cut || e.truncated,
            }
        })
        .collect();
    let (all, mut left_out) = edits(&turn);
    let named: Vec<&Edit> = all
        .iter()
        .filter(|e| call.refs.iter().any(|r| same_file(r, &e.path)))
        .collect();
    let related = !named.is_empty();
    let shown: Vec<&Edit> = if related { named } else { all.iter().collect() };
    let mut out: Vec<EditView> = Vec::new();
    let mut used = 0;
    for e in shown {
        let old = e.old.as_deref().map(|t| show(t, EDIT_CHARS));
        let (new, cut) = show(&e.new, EDIT_CHARS);
        used += new.len() + old.as_ref().map_or(0, |o| o.0.len()) + e.path.len();
        if out.len() == MAX_EDITS || used > EDIT_BYTES {
            left_out = true;
            break;
        }
        out.push(EditView {
            path: mask.field(&e.path),
            truncated: cut || old.as_ref().is_some_and(|o| o.1),
            old: old.map(|o| o.0),
            new,
        });
    }
    Ok(Some(Moment {
        chat: id.to_string(),
        seq: at.seq,
        said,
        edits: out,
        related,
        more: left_out,
    }))
}

/// 由新到舊找；早於 `from_ms` 就停
fn find(path: &Path, call: &Call) -> Result<Option<ChatEvent>> {
    let mut before = u64::MAX;
    // 結果在呼叫之後：往前找時先看到
    let mut results: HashMap<String, String> = HashMap::new();
    loop {
        let (events, more) = chats::read_before(path, 0, before, PAGE, PAGE_BYTES)?;
        for e in events.iter().filter(|e| e.kind == "tool_result") {
            if let (Some(id), Some(t)) = (&e.tool_use_id, e.text.as_ref().filter(|t| t.len() <= RESULT_BYTES)) {
                results.insert(id.clone(), t.clone());
            }
        }
        let Some(first) = events.first().map(|e| (e.seq, e.ts_ms)) else {
            return Ok(None);
        };
        let hit = events.into_iter().rev().find(|e| {
            e.kind == "tool_use"
                && e.tool.as_deref().is_some_and(|t| call.tools.contains(&t))
                && e.ts_ms <= call.until_ms.saturating_add(SLACK_MS)
                && {
                    let input: Option<Value> = e.input.as_deref().and_then(|i| serde_json::from_str(i).ok());
                    let result = e.tool_use_id.as_ref().and_then(|id| results.get(id));
                    (call.is)(input.as_ref(), result.map(String::as_str))
                }
        });
        if hit.is_some() || !more || first.1 < call.from_ms.saturating_sub(SLACK_MS) {
            return Ok(hit);
        }
        before = first.0;
    }
}

/// `at` 所在回合的事件，由舊到新 (前後各最多 [`PAGE`] 的 4 倍)
fn turn_of(path: &Path, at: &ChatEvent) -> Result<Vec<ChatEvent>> {
    let mut back: Vec<ChatEvent> = Vec::new();
    let mut before = at.seq + 1;
    for _ in 0..4 {
        let (mut events, more) = chats::read_before(path, 0, before, PAGE, PAGE_BYTES)?;
        let start = events.iter().rposition(|e| e.turn != at.turn).map_or(0, |i| i + 1);
        let page = events.split_off(start);
        before = page.first().map_or(before, |e| e.seq);
        back.splice(0..0, page);
        if start > 0 || !more {
            break;
        }
    }
    let mut after = at.seq;
    for _ in 0..4 {
        let (events, more) = chats::read_page(path, after, PAGE, PAGE_BYTES)?;
        let len = events.len();
        back.extend(events.into_iter().take_while(|e| e.turn == at.turn));
        let last = back.last().map_or(after, |e| e.seq);
        if !more || last < after + len as u64 {
            break;
        }
        after = last;
    }
    Ok(back)
}

/// 使用者 (或主對話) 最近說的一句，與之後、決定之前 Agent 說的最後幾段
fn said(turn: &[ChatEvent], seq: u64) -> Vec<&ChatEvent> {
    let before: Vec<&ChatEvent> = turn.iter().filter(|e| e.seq < seq).collect();
    let user = before.iter().rposition(|e| e.kind == "user");
    let texts: Vec<&ChatEvent> = before[user.map_or(0, |i| i + 1)..]
        .iter()
        .filter(|e| e.kind == "text")
        .copied()
        .collect();
    let skip = texts.len().saturating_sub(SAID);
    user.map(|i| before[i])
        .into_iter()
        .chain(texts[skip..].iter().copied())
        .collect()
}

struct Edit {
    path: String,
    /// `Write` 沒有原本的內容
    old: Option<String>,
    new: String,
}

/// 成功的 `Edit`、`MultiEdit`、`Write`；第二個值是有太長、讀不出內容的
fn edits(turn: &[ChatEvent]) -> (Vec<Edit>, bool) {
    let ok = |id: &Option<String>| {
        id.is_some()
            && turn
                .iter()
                .any(|r| r.kind == "tool_result" && r.tool_use_id == *id && !r.error)
    };
    let (mut out, mut lost) = (Vec::new(), false);
    for e in turn.iter().filter(|e| e.kind == "tool_use") {
        let tool = e.tool.as_deref().unwrap_or_default();
        if !matches!(tool, "Edit" | "MultiEdit" | "Write") || !ok(&e.tool_use_id) {
            continue;
        }
        let Some(v) = e.input.as_deref().and_then(|i| serde_json::from_str::<Value>(i).ok()) else {
            lost = true;
            continue;
        };
        let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let Some(path) = text(&v, "file_path") else { continue };
        let mut push = |v: &Value| {
            if let (Some(old), Some(new)) = (text(v, "old_string"), text(v, "new_string")) {
                out.push(Edit {
                    path: path.clone(),
                    old: Some(old),
                    new,
                });
            }
        };
        match tool {
            "Edit" => push(&v),
            "MultiEdit" => v
                .get("edits")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .for_each(push),
            _ => out.extend(text(&v, "content").map(|new| Edit { path, old: None, new })),
        }
    }
    (out, lost)
}

/// `r` (`src/a.rs`、`src/a.rs:12`、`src/a.rs:12-20`) 是不是 `path`：完整相同，或是它結尾的幾層
fn same_file(r: &str, path: &str) -> bool {
    let file = match r.rsplit_once(':') {
        Some((f, line)) if !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit() || b == b'-') => f,
        _ => r,
    };
    let file = file.trim_start_matches("./");
    !file.is_empty()
        && path
            .strip_suffix(file)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('/'))
}

/// 比對用：事件與資料表的空白、看不見的字元處理不同
pub(super) fn same_text(a: &str, b: &str) -> bool {
    let bare = |s: &str| -> String {
        chat::mask()
            .stored(s)
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '\u{FFFD}' && !uran_web_proto::text::is_hidden(*c))
            .collect()
    };
    bare(a) == bare(b)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const ID: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

    struct Log {
        _tmp: tempfile::TempDir,
        home: Home,
        events: Vec<ChatEvent>,
        turn: u64,
    }

    impl Log {
        fn new() -> Log {
            let tmp = tempfile::tempdir().unwrap();
            let home = Home::open_at(&tmp.path().join("u")).unwrap();
            Log {
                _tmp: tmp,
                home,
                events: Vec::new(),
                turn: 1,
            }
        }

        /// 序號由 1 起、每個事件差 1 秒
        fn push(&mut self, e: ChatEvent) -> u64 {
            let seq = self.events.len() as u64 + 1;
            self.events.push(ChatEvent {
                seq,
                ts_ms: seq as i64 * 1000,
                turn: self.turn,
                ..e
            });
            seq
        }

        fn say(&mut self, kind: &str, text: &str) -> u64 {
            self.push(chats::event(kind, Some(text.into())))
        }

        fn call(&mut self, tool: &str, input: Value, error: bool) -> u64 {
            let id = Some(format!("t{}", self.events.len()));
            let seq = self.push(ChatEvent {
                tool: Some(tool.into()),
                input: Some(input.to_string()),
                tool_use_id: id.clone(),
                ..chats::event("tool_use", None)
            });
            self.push(ChatEvent {
                tool_use_id: id,
                error,
                ..chats::event("tool_result", Some("ok".into()))
            });
            seq
        }

        fn edit(&mut self, path: &str, old: &str, new: &str, error: bool) {
            self.call(
                "Edit",
                json!({"file_path": path, "old_string": old, "new_string": new}),
                error,
            );
        }

        fn at(&self, q: &str, until_ms: i64, refs: &[&str]) -> Option<Moment> {
            let path = chats::event_path(&self.home, ID).unwrap();
            let _ = std::fs::remove_file(&path);
            chats::append(&path, &self.events, |_| Ok(())).unwrap();
            let refs: Vec<String> = refs.iter().map(|s| s.to_string()).collect();
            let call = Call {
                tools: &["note"],
                is: &|v, r| v.is_some_and(|v| v["q"] == q) && r == Some("ok"),
                from_ms: 0,
                until_ms,
                refs: &refs,
            };
            moment(&self.home, &Masker::new(&["sekrit-value-123".into()]), ID, &call).unwrap()
        }
    }

    fn paths(m: &Moment) -> Vec<&str> {
        m.edits.iter().map(|e| e.path.as_str()).collect()
    }

    /// 只給同一個回合的：使用者那句、決定之前最後三段話，成功的修改 (之後才改的也算)
    #[test]
    fn a_moment_is_the_turn_around_the_call() {
        let mut l = Log::new();
        l.say("user", "上一個回合");
        l.edit("/w/old.rs", "a", "b", false);
        l.turn = 2;
        l.say("user", "加上逾時 sekrit-value-123");
        for n in 0..5 {
            l.say("text", &format!("想法 {n}"));
        }
        l.edit("/w/app/src/session.rs", "15", "30 sekrit-value-123", false);
        l.edit("/w/app/src/failed.rs", "x", "y", true);
        let seq = l.call("note", json!({"q": "多久"}), false);
        l.say("text", "決定之後");
        l.call("Write", json!({"file_path": "/w/app/new.rs", "content": "n"}), false);
        l.call(
            "MultiEdit",
            json!({"file_path": "/w/app/m.rs", "edits": [{"old_string": "1", "new_string": "2"}, {"old_string": "3", "new_string": "4"}]}),
            false,
        );
        l.call("Bash", json!({"command": "sed -i s/a/b/ x"}), false);
        l.turn = 3;
        l.edit("/w/next.rs", "a", "b", false);

        let m = l.at("多久", i64::MAX, &[]).unwrap();
        assert_eq!((m.chat.as_str(), m.seq), (ID, seq));
        let said: Vec<(bool, &str)> = m.said.iter().map(|s| (s.user, s.text.as_str())).collect();
        assert_eq!(
            said,
            [
                (true, "加上逾時 [secret]"),
                (false, "想法 2"),
                (false, "想法 3"),
                (false, "想法 4")
            ]
        );
        assert_eq!(
            paths(&m),
            ["/w/app/src/session.rs", "/w/app/new.rs", "/w/app/m.rs", "/w/app/m.rs"]
        );
        assert_eq!(m.edits[0].new, "30 [secret]");
        assert_eq!(m.edits[1].old, None);
        assert!(!m.related && !m.more);

        // 有相關的檔案時只給它；名稱只有一部分相同的不算
        let m = l
            .at("多久", i64::MAX, &["src/session.rs:12-20", "group/app!3"])
            .unwrap();
        assert_eq!((paths(&m), m.related), (vec!["/w/app/src/session.rs"], true));
        for r in ["ession.rs", "", "/", "12"] {
            assert!(!l.at("多久", i64::MAX, &[r]).unwrap().related, "{r}");
        }
        assert!(l.at("別的", i64::MAX, &[]).is_none());
    }

    /// 之後又問到同一題的不是那一刻；很長的對話往前翻頁找
    #[test]
    fn the_latest_call_before_the_answer_is_found_across_pages() {
        let mut l = Log::new();
        l.say("user", "go");
        let first = l.call("note", json!({"q": "q"}), false);
        let until = first as i64 * 1000;
        for n in 0..PAGE * 2 + 10 {
            l.say("text", &n.to_string());
        }
        let again = l.call("note", json!({"q": "q"}), false);
        assert_eq!(l.at("q", until, &[]).unwrap().seq, first);
        let m = l.at("q", i64::MAX, &[]).unwrap();
        assert_eq!(m.seq, again);
        // 回合很長時仍有使用者那句
        assert!(m.said[0].user && m.said.len() == 1 + SAID);
    }

    #[test]
    fn long_content_is_cut() {
        let mut l = Log::new();
        l.say("user", &"字".repeat(SAID_CHARS + 1));
        for _ in 0..MAX_EDITS + 1 {
            l.edit("/w/a.rs", "a", "b", false);
        }
        l.edit("/w/b.rs", &"x".repeat(EDIT_CHARS + 1), "b", false);
        l.call("note", json!({"q": "q"}), false);
        let m = l.at("q", i64::MAX, &[]).unwrap();
        assert_eq!(m.said[0].text.chars().count(), SAID_CHARS);
        assert!(m.said[0].truncated && m.more);
        assert_eq!(m.edits.len(), MAX_EDITS);
        let m = l.at("q", i64::MAX, &["b.rs"]).unwrap();
        assert_eq!(m.edits[0].old.as_ref().unwrap().len(), EDIT_CHARS);
        assert!(m.edits[0].truncated);
    }
}

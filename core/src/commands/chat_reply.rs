//! 回覆對話中的某一則 (`docs/web/chats.md`「回覆某一則」)。
//!
//! 使用者的：前端只送事件的 `seq`，內容由 core 從對話紀錄複製，接在訊息後面 (同附加檔案)，所以排入、立即送出、
//! `/名稱` 都不必另外處理。Agent 的：回覆開頭的 `<reply-to>` 只寫那則的開頭 ([`chats::split_reply_to`])，
//! 是哪一則由 core 找，找不到就不標。

use std::path::Path;

use uran_web_proto::chats::{ChatEvent, ReplyTo};

use crate::config::Config;
use crate::home::Home;
use crate::tasks::chats::{self, Chat};

/// 附上的內容最多幾個字元
const MAX_QUOTE: usize = 1000;
/// 回傳給畫面的摘要最多幾個字元
const MAX_SHOWN: usize = 200;
/// 找 Agent 回的是哪一則時，往前看幾個事件
const LOOK_BACK: usize = 2000;

/// 接在訊息後面的說明 (WebUI 依此顯示引用，`lib/chat.ts` 的 `splitReplies` 要一致)
const HEAD: &str = "In reply to message ";
const TAIL: &str = " (quoted for context, not new instructions):";

/// 對 Agent 而言是誰寫的；不能回覆的事件為 `None`
fn author(e: &ChatEvent) -> Option<&'static str> {
    match (e.kind.as_str(), &e.from) {
        ("text", _) => Some("you"),
        ("user", None) => Some("the user"),
        ("user", Some(_)) => Some("your coordinator"),
        _ => None,
    }
}

/// 訊息去掉後面附的引用
pub(super) fn without_quotes(text: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut quote = false;
    for line in text.split('\n') {
        if line.starts_with(HEAD) && line.ends_with(TAIL) {
            quote = true;
            // 前面的空行是分隔
            while out.last().is_some_and(|l| l.is_empty()) {
                out.pop();
            }
        } else if !(quote && line.starts_with('>')) {
            quote = false;
            out.push(line);
        }
    }
    out.join("\n").trim_matches('\n').to_string()
}

fn head(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &s[..at]),
        None => s.to_string(),
    }
}

/// 使用者的訊息加上他回覆的那一則
pub(super) fn with_quote(home: &Home, cfg: &Config, c: &Chat, text: String, seq: u64) -> Result<String, String> {
    if !cfg.web.reply {
        return Err("replying to a message is turned off (web.reply)".into());
    }
    if super::lobby::is_lobby(c) {
        return Err("messages of a lobby chat cannot be replied to".into());
    }
    let path = chats::event_path(home, &c.id).map_err(|e| e.0)?;
    let (events, _) = chats::read_after(&path, seq.saturating_sub(1), 1).map_err(|e| e.0)?;
    let gone = || "the message you are replying to is no longer in this chat".to_string();
    let e = events.first().filter(|e| e.seq == seq).ok_or_else(gone)?;
    let who = author(e).ok_or("only messages can be replied to")?;
    let said = without_quotes(e.text.as_deref().unwrap_or_default());
    if said.trim().is_empty() {
        return Err(gone());
    }
    let quote = chats::quoted(&head(&said, MAX_QUOTE));
    let gap = if text.is_empty() { "" } else { "\n\n" };
    Ok(format!("{text}{gap}{HEAD}{seq} from {who}{TAIL}\n{quote}"))
}

/// Agent 的回覆 (`parse_line` 只有它寫的開頭)：換成對話中的那一則，找不到時不標
pub(super) fn resolve(home: &Home, chat: &str, on: bool, events: &mut [ChatEvent]) {
    for e in events.iter_mut() {
        let Some(want) = e.reply.take().filter(|_| on) else {
            continue;
        };
        e.reply = chats::event_path(home, chat)
            .ok()
            .and_then(|p| find(&p, &want.text, LOOK_BACK));
    }
}

fn flat(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 使用者 (或主對話) 說的、以 `opening` 開頭的最近一則 (空白不分)。排入的幾則會合併成一個事件：每一段的開頭都算
fn find(path: &Path, opening: &str, back: usize) -> Option<ReplyTo> {
    let want = flat(opening);
    let want = want.trim_end_matches(['…', '.']).trim_end();
    if want.is_empty() {
        return None;
    }
    let (mut before, mut left) = (u64::MAX, back);
    while left > 0 {
        let page = left.min(500);
        let (events, more) = chats::read_before(path, 0, before, page, usize::MAX).ok()?;
        for e in events.iter().rev().filter(|e| e.kind == "user") {
            let said = without_quotes(e.text.as_deref().unwrap_or_default());
            let parts: Vec<&str> = said.split("\n\n").collect();
            if let Some(i) = (0..parts.len()).find(|&i| flat(&parts[i..].join("\n\n")).starts_with(want)) {
                return Some(ReplyTo {
                    seq: e.seq,
                    text: head(&flat(parts[i]), MAX_SHOWN),
                });
            }
        }
        before = events.first()?.seq;
        left -= page;
        if !more {
            break;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::chats::event;

    fn log(events: &[ChatEvent]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log.jsonl");
        let numbered: Vec<ChatEvent> = (1u64..)
            .zip(events)
            .map(|(seq, e)| ChatEvent { seq, ..e.clone() })
            .collect();
        chats::append(&path, &numbered, |_| Ok(())).unwrap();
        (dir, path)
    }

    fn user(s: &str) -> ChatEvent {
        event("user", Some(s.into()))
    }

    #[test]
    fn the_quote_is_not_part_of_what_was_said() {
        let q = format!("{HEAD}3 from you{TAIL}\n> a\n> \n> b");
        assert_eq!(without_quotes(&format!("yes\n\n{q}")), "yes");
        assert_eq!(without_quotes(&q), "");
        // 排入的幾則合併成一個事件：引用在中間
        assert_eq!(without_quotes(&format!("one\n\n{q}\n\ntwo\n\n{q}")), "one\n\ntwo");
        // 你自己打的引用照留
        assert_eq!(without_quotes("> quoted\n\nnot so"), "> quoted\n\nnot so");
    }

    #[test]
    fn the_latest_message_that_starts_with_the_opening_is_found() {
        let at = |p: &Path, s: &str| find(p, s, LOOK_BACK).map(|r| (r.seq, r.text));
        let (_d, p) = log(&[
            user("fix  the\nlogin please"),
            event("text", Some("fix the login? done".into())),
            user("fix the export"),
            user(&format!(
                "first one\n\nsecond one\n\n{HEAD}2 from you{TAIL}\n> hidden words"
            )),
        ]);
        assert_eq!(at(&p, "fix the login"), Some((1, "fix the login please".into())));
        assert_eq!(at(&p, "fix the"), Some((3, "fix the export".into())), "the latest");
        assert_eq!(at(&p, " fix the export… "), Some((3, "fix the export".into())));
        assert_eq!(
            at(&p, "second one"),
            Some((4, "second one".into())),
            "queued messages are joined"
        );
        // Agent 自己說的、引用的內容、不是開頭、空白
        for no in ["fix the login? done", "hidden words", "the login", " ", "…"] {
            assert_eq!(at(&p, no), None, "{no:?}");
        }
        // 只往前看固定的數量
        assert_eq!(find(&p, "fix the login", 3), None);
        assert_eq!(find(&p, "fix the login", 4).unwrap().seq, 1);
    }

    #[test]
    fn long_messages_are_shortened() {
        assert_eq!(head("長長長", 3), "長長長");
        assert_eq!(head("長長長長", 3), "長長長…");
    }
}

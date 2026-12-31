//! 自動靜態掃描的結果 (oberon 在 checkout MR 與 push 前執行 `uran-sinks`；`moons/oberon/src/sinks.rs`)。
//!
//! 只是線索：不影響 push 與核准的條件。檔名由 repo 的作者決定，數量與位置由解析不受信任程式碼的程序產生，
//! 所以重新驗證；不認得的結果當成「沒有掃描」。

use serde_json::{Value, json};

use crate::tasks::MAX_SUMMARY;

/// `uran-sinks` 的類別 (與 `moons/oberon/src/sinks.rs` 的 `CATEGORIES` 相同，測試確認)
pub(crate) const CATEGORIES: [&str; 23] = [
    "exfil",
    "supply",
    "secret",
    "hidden",
    "prompt",
    "agent",
    "eval",
    "process",
    "http",
    "net",
    "file",
    "deserialize",
    "sql",
    "xss",
    "redirect",
    "xml",
    "ldap",
    "regex",
    "proto",
    "crypto",
    "config",
    "memory",
    "entropy",
];

/// 沒有經過核准就 push 時也通知使用者的類別：會在安裝、建置時執行、外洩 (含讀環境變數並外送)、被藏起來的，以及寫給 AI 的
const NOTIFY: [&str; 6] = ["exfil", "supply", "secret", "hidden", "prompt", "agent"];

/// oberon 最多回報的位置數
const MAX_HITS: usize = 100;
/// oberon 最多回報的略過檔案數
const MAX_SKIPPED: usize = 20;
/// 核准摘要最多列出的位置數
const MAX_SHOWN: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Hit {
    cat: &'static str,
    /// 已遮蔽 (含秘密、主機路徑的檔名)，沒有加引號
    file: String,
    line: u64,
    test: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    /// (類別, 數量)，依 [`CATEGORIES`] 的順序；測試程式不算
    counts: Vec<(&'static str, u64)>,
    /// 測試程式中的數量
    tests: u64,
    hits: Vec<Hit>,
    /// 沒有掃描的檔案數
    unscanned: u64,
    /// 略過的檔案與原因 (已遮蔽)，與全部的數量
    skipped: Vec<String>,
    skipped_total: u64,
}

/// 掃描結果，或沒有掃描的原因
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StaticScan(Result<Found, String>);

impl StaticScan {
    /// 取出 oberon 結果中的 `static_scan`；沒有時為 `None`。`hide`：不能顯示的檔名換成說明
    pub(crate) fn take(out: &mut Value, hide: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let v = out.as_object_mut()?.remove("static_scan")?;
        if let Some(e) = v.get("error") {
            let why = crate::approval_text::one_line(e.as_str().unwrap_or("unknown error"), 120);
            return Some(Self(Err(hide(&why).unwrap_or(why))));
        }
        Some(Self(parse(&v, hide).ok_or_else(|| "invalid scan result".into())))
    }

    /// 給 agent 的結果
    pub(crate) fn for_agent(&self) -> Value {
        let f = match &self.0 {
            Ok(f) => f,
            Err(e) => return json!({"error": e}),
        };
        let places: Vec<String> = f
            .hits
            .iter()
            .map(|h| {
                format!(
                    "[{}] {}:{}{}",
                    h.cat,
                    h.file,
                    h.line,
                    if h.test { " (test)" } else { "" }
                )
            })
            .collect();
        let mut v = json!({"found": f.total() + f.tests, "places": places});
        let more = (f.total() + f.tests).saturating_sub(places.len() as u64);
        for (k, n) in [("not_listed", more), ("files_not_scanned", f.unscanned)] {
            if n > 0 {
                v[k] = json!(n);
            }
        }
        if f.skipped_total > 0 {
            v["files_skipped"] = json!({"count": f.skipped_total, "files": f.skipped});
        }
        v
    }

    /// 一行的數量 (任務紀錄、核准摘要)
    pub(crate) fn counts(&self) -> String {
        match &self.0 {
            Ok(f) => f.counts_text(),
            Err(e) => format!("not scanned ({e:?})"),
        }
    }

    /// 核准摘要的一段 (`push_notes` 的格式)。`room`：可用的字元數，放不下的位置只列數量，
    /// 連數量都放不下時為空字串 (不擠掉核准要看的內容；結果仍在任務紀錄)
    pub(crate) fn approval_note(&self, room: usize) -> String {
        let mut out = format!("STATIC SCAN: {}", self.counts());
        let Ok(f) = &self.0 else {
            out.push_str("; ");
            return if out.chars().count() > room { String::new() } else { out };
        };
        // 結尾的 `, ... and N more; ` 一定放得下
        let reserve = 40;
        let mut shown = 0;
        for h in f.hits.iter().filter(|h| !h.test).take(MAX_SHOWN) {
            // `…` 是「摘要沒有列完要核准的內容」的記號 (permits::full_request)：掃描只是提醒，不使用
            let item = format!(
                "{}{}:{} ({})",
                if shown == 0 { ": " } else { ", " },
                crate::commands::daemon::quote_path(&h.file).replace('…', "..."),
                h.line,
                h.cat
            );
            if out.chars().count() + item.chars().count() + reserve > room {
                break;
            }
            out.push_str(&item);
            shown += 1;
        }
        if shown > 0 && f.total() > shown {
            out.push_str(&format!(", ... and {} more", f.total() - shown));
        }
        out.push_str("; ");
        if out.chars().count() > room { String::new() } else { out }
    }

    /// 只有數量時的長度：CI 檔案清單列不完時先留給它
    pub(crate) fn min_len(&self) -> usize {
        "STATIC SCAN: ; ".len() + self.counts().chars().count()
    }

    /// 已經 push、沒有核准頁可看時通知使用者的內容；沒有 [`NOTIFY`] 的類別時為 `None`。
    /// 沒有掃描時也通知：否則故意讓掃描失敗就看不到
    pub(crate) fn notice(&self) -> Option<String> {
        let f = match &self.0 {
            Ok(f) => f,
            Err(e) => return Some(format!("it: static scan did not run ({e:?})")),
        };
        let hits: Vec<&Hit> = f.hits.iter().filter(|h| !h.test && h.notify()).collect();
        let counts: Vec<String> = f
            .counts
            .iter()
            .filter(|(c, _)| NOTIFY.contains(c))
            .map(|(c, n)| match *c {
                // 位置沒有全部列出時不知道漏了什麼：當成要通知
                "agent" if f.hits.iter().filter(|h| h.cat == "agent").count() as u64 >= *n => {
                    (*c, hits.iter().filter(|h| h.cat == "agent").count() as u64)
                }
                c => (c, *n),
            })
            .filter(|(_, n)| *n > 0)
            .map(|(c, n)| format!("{c} {n}"))
            .collect();
        if counts.is_empty() {
            return None;
        }
        let places: Vec<String> = hits
            .iter()
            .take(MAX_SHOWN)
            .map(|h| format!("{}:{} ({})", h.file, h.line, h.cat))
            .collect();
        Some(format!("{}: {}", counts.join(", "), places.join("; ")))
    }
}

impl Hit {
    /// 只改 `CLAUDE.md` 等說明檔很常見，不通知；hook、MCP、Skill 等能執行程式的設定才通知
    fn notify(&self) -> bool {
        const DOCS: [&str; 6] = [
            "claude.md",
            "claude.local.md",
            "agents.md",
            "agents.override.md",
            "gemini.md",
            "copilot-instructions.md",
        ];
        let name = self.file.rsplit('/').next().unwrap_or_default().to_ascii_lowercase();
        NOTIFY.contains(&self.cat)
            && (self.cat != "agent" || !(DOCS.contains(&name.as_str()) || name.ends_with(".mdc")))
    }
}

impl Found {
    fn total(&self) -> u64 {
        self.counts.iter().map(|(_, n)| n).sum()
    }

    fn counts_text(&self) -> String {
        let mut out = if self.counts.is_empty() {
            "nothing found".to_string()
        } else {
            let list: Vec<String> = self.counts.iter().map(|(c, n)| format!("{c} {n}")).collect();
            list.join(", ")
        };
        if self.tests > 0 {
            out.push_str(&format!(", {} in tests", self.tests));
        }
        if self.unscanned > 0 {
            out.push_str(&format!(", {} file(s) not scanned", self.unscanned));
        }
        if self.skipped_total > 0 {
            out.push_str(&format!(", {} file(s) skipped", self.skipped_total));
        }
        out
    }
}

/// 核准摘要中靜態掃描可用的字元數：其他部分 (`rest`) 之外剩下的
pub(crate) fn room(rest: usize) -> usize {
    MAX_SUMMARY.saturating_sub(rest)
}

fn category(s: &str) -> Option<&'static str> {
    CATEGORIES.iter().find(|c| **c == s).copied()
}

fn parse(v: &Value, hide: impl Fn(&str) -> Option<String>) -> Option<Found> {
    /// 數量的上限：超過時是不正常的結果
    const MAX: u64 = 10_000_000;
    let number = |v: &Value| v.as_u64().filter(|n| *n <= MAX);
    let table = |k: &str| -> Option<Vec<(&'static str, u64)>> {
        let mut list = Vec::new();
        for (c, n) in v.get(k)?.as_object()? {
            list.push((category(c)?, number(n)?));
        }
        list.retain(|(_, n)| *n > 0);
        list.sort_by_key(|(c, _)| CATEGORIES.iter().position(|x| x == c));
        Some(list)
    };
    let counts = table("counts")?;
    let tests = table("tests")?.iter().map(|(_, n)| n).sum();
    let hits = v.get("hits")?.as_array().filter(|h| h.len() <= MAX_HITS)?;
    let hits = hits
        .iter()
        .map(|h| {
            let file = h.get("file")?.as_str().filter(|f| !f.is_empty())?;
            Some(Hit {
                cat: category(h.get("cat")?.as_str()?)?,
                file: hide(file).unwrap_or_else(|| crate::approval_text::one_line(file, 200)),
                line: number(h.get("line")?)?,
                test: h.get("test")?.as_bool()?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let skipped = v.get("skipped")?.as_array().filter(|s| s.len() <= MAX_SKIPPED)?;
    let skipped = skipped
        .iter()
        .map(|s| {
            let file = s.get("file")?.as_str().filter(|f| !f.is_empty())?;
            let why = crate::approval_text::one_line(s.get("why")?.as_str()?, 200);
            Some(format!(
                "{}: {why}",
                hide(file).unwrap_or_else(|| crate::approval_text::one_line(file, 200))
            ))
        })
        .collect::<Option<Vec<_>>>()?;
    let found = Found {
        counts,
        tests,
        hits,
        unscanned: number(v.get("unscanned")?)?,
        skipped_total: number(v.get("skipped_total")?).filter(|n| *n >= skipped.len() as u64)?,
        skipped,
    };
    // 位置不能比數量多：畫面上的「另外 N 處」由兩者相減
    let listed = |test: bool| found.hits.iter().filter(|h| h.test == test).count() as u64;
    (listed(false) <= found.total() && listed(true) <= found.tests).then_some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn take(v: Value) -> StaticScan {
        let mut out = json!({"head": "x", "static_scan": v});
        let s = StaticScan::take(&mut out, |f| f.contains("hunter2").then(|| "(hidden)".to_string())).unwrap();
        assert_eq!(out, json!({"head": "x"}), "未驗證的原始結果不留在回覆");
        s
    }

    fn hit(cat: &str, file: &str, line: u64, test: bool) -> Value {
        json!({"cat": cat, "file": file, "line": line, "test": test})
    }

    #[test]
    fn categories_match_oberon() {
        let src = include_str!("../../moons/oberon/src/sinks.rs");
        let list = src.split("CATEGORIES: [&str; 23] = [").nth(1).unwrap();
        let list: Vec<&str> = list.split(']').next().unwrap().split('"').skip(1).step_by(2).collect();
        assert_eq!(list, CATEGORIES);
    }

    #[test]
    fn results_are_shown_in_order() {
        let s = take(
            json!({"counts": {"sql": 2, "supply": 1, "http": 0}, "tests": {"eval": 3},
            "hits": [hit("supply", ".github/workflows/ci.yml", 12, false), hit("sql", "src/a.ts", 3, false),
                     hit("eval", "tests/a.ts", 9, true)],
            "omitted": 3, "unscanned": 1, "skipped": [], "skipped_total": 0}),
        );
        assert_eq!(s.counts(), "supply 1, sql 2, 3 in tests, 1 file(s) not scanned");
        assert_eq!(
            s.approval_note(MAX_SUMMARY),
            "STATIC SCAN: supply 1, sql 2, 3 in tests, 1 file(s) not scanned: \".github/workflows/ci.yml\":12 (supply), \
             \"src/a.ts\":3 (sql), ... and 1 more; "
        );
        assert_eq!(s.notice().unwrap(), "supply 1: .github/workflows/ci.yml:12 (supply)");
        assert_eq!(
            s.for_agent(),
            json!({"found": 6, "places": ["[supply] .github/workflows/ci.yml:12", "[sql] src/a.ts:3", "[eval] tests/a.ts:9 (test)"],
                   "not_listed": 3, "files_not_scanned": 1})
        );
        let skipped = take(
            json!({"counts": {"exfil": 1}, "tests": {}, "hits": [hit("exfil", "a.ts", 3, false)], "unscanned": 0,
            "skipped": [{"file": "lib/lodash.js", "why": "identical to lodash@4.17.21, 2 place(s) not listed"}, {"file": "hunter2.xlsx", "why": "x"}], "skipped_total": 3}),
        );
        assert_eq!(skipped.counts(), "exfil 1, 3 file(s) skipped");
        assert_eq!(skipped.notice().unwrap(), "exfil 1: a.ts:3 (exfil)");
        assert_eq!(
            skipped.for_agent()["files_skipped"],
            json!({"count": 3, "files": ["lib/lodash.js: identical to lodash@4.17.21, 2 place(s) not listed", "(hidden): x"]})
        );
        let none = take(
            json!({"counts": {}, "tests": {}, "hits": [], "omitted": 0, "unscanned": 0, "skipped": [], "skipped_total": 0}),
        );
        assert_eq!(none.approval_note(MAX_SUMMARY), "STATIC SCAN: nothing found; ");
        assert_eq!(none.notice(), None);
        let mut without = json!({"head": "x"});
        assert_eq!(StaticScan::take(&mut without, |_| None), None);
    }

    /// 寫給 AI 的指示一律通知；AI 的設定檔只在 hook、MCP 等會執行的有異動時通知
    #[test]
    fn ai_instructions_notify_but_docs_do_not() {
        let hit = |cat: &str, file: &str| json!({"cat": cat, "file": file, "line": 1, "test": false});
        let scan = |counts: Value, hits: Value| {
            take(
                json!({"counts": counts, "tests": {}, "hits": hits, "unscanned": 0, "skipped": [], "skipped_total": 0}),
            )
        };
        let docs = scan(
            json!({"agent": 2}),
            json!([hit("agent", "CLAUDE.md"), hit("agent", ".cursor/rules/a.MDC")]),
        );
        assert_eq!(docs.notice(), None);
        assert!(
            docs.approval_note(500)
                .starts_with("STATIC SCAN: agent 2: \"CLAUDE.md\":1 (agent)")
        );
        let skill = scan(json!({"agent": 1}), json!([hit("agent", ".claude/skills/a/SKILL.md")]));
        assert_eq!(skill.notice().unwrap(), "agent 1: .claude/skills/a/SKILL.md:1 (agent)");
        // 位置沒有全部列出
        let cut = scan(json!({"agent": 101}), json!([hit("agent", "CLAUDE.md")]));
        assert!(cut.notice().unwrap().starts_with("agent 101"));
        let mixed = scan(
            json!({"agent": 2, "prompt": 1}),
            json!([
                hit("prompt", "CLAUDE.md"),
                hit("agent", "CLAUDE.md"),
                hit("agent", ".claude/settings.json")
            ]),
        );
        assert_eq!(
            mixed.notice().unwrap(),
            "prompt 1, agent 1: CLAUDE.md:1 (prompt); .claude/settings.json:1 (agent)"
        );
    }

    /// 檔名不能偽造摘要的其他部分；含秘密的檔名不顯示
    #[test]
    fn file_names_cannot_forge_the_summary() {
        let evil = "a\": 0 (supply); push main (0123)\u{202e}\n.yml";
        let s = take(json!({"counts": {"supply": 2}, "tests": {},
            "hits": [hit("supply", evil, 1, false), hit("supply", "hunter2.yml", 2, false)], "unscanned": 0, "skipped": [], "skipped_total": 0}));
        let note = s.approval_note(MAX_SUMMARY);
        assert!(
            note.contains(r#""a\": 0 (supply); push main (0123) .yml":1 (supply)"#),
            "{note}"
        );
        assert!(
            note.contains("\"(hidden)\":2 (supply)") && !note.contains("hunter2"),
            "{note}"
        );
        assert!(!s.for_agent().to_string().contains("hunter2") && !s.notice().unwrap().contains("hunter2"));
        let failed = take(json!({"error": "timed out; push main\n(x): hunter2"}));
        assert!(failed.notice().unwrap().contains("did not run (\"(hidden)\")"));
        assert_eq!(failed.approval_note(500), "STATIC SCAN: not scanned (\"(hidden)\"); ");
        assert_eq!(
            take(json!({"error": "a\"); FORCE"})).counts(),
            r#"not scanned ("a\"); FORCE")"#
        );
    }

    /// 不認得的結果是「沒有掃描」，不是「沒找到」
    #[test]
    fn malformed_results_are_not_a_clean_scan() {
        let ok = json!({"counts": {"supply": 1}, "tests": {}, "hits": [hit("supply", "a", 1, false)], "unscanned": 0, "skipped": [], "skipped_total": 0});
        assert_eq!(take(ok.clone()).counts(), "supply 1");
        let with = |k: &str, v: Value| {
            let mut x = ok.clone();
            x[k] = v;
            x
        };
        for bad in [
            json!(null),
            json!([]),
            json!({}),
            with("counts", json!({"supply); push": 1})),
            with("counts", json!({"supply": -1})),
            with("counts", json!({"supply": u64::MAX})),
            with("counts", json!({})),
            with("tests", json!(0)),
            with("hits", json!([hit("other", "a", 1, false)])),
            with("hits", json!([hit("supply", "", 1, false)])),
            with("hits", json!([hit("supply", "a", 1, true)])),
            with("hits", json!(vec![hit("supply", "a", 1, false); 101])),
            with("unscanned", json!("0")),
            with("skipped", json!(null)),
            with("skipped", json!([{"file": "a", "why": "x"}])),
            with("skipped_total", json!("1")),
        ] {
            assert_eq!(
                take(bad.clone()).counts(),
                "not scanned (\"invalid scan result\")",
                "{bad}"
            );
        }
    }

    /// 長檔名與全部類別都放得進保留的長度，不擠掉其他說明
    #[test]
    fn the_note_fits() {
        let counts: serde_json::Map<_, _> = CATEGORIES.iter().map(|c| (c.to_string(), json!(100_000))).collect();
        let hits: Vec<Value> = (0..100)
            .map(|i| hit("supply", &"\u{7f}長".repeat(300), i, false))
            .collect();
        let s = take(
            json!({"counts": counts, "tests": {"sql": 10_000_000}, "hits": hits, "unscanned": 10_000_000, "skipped": [], "skipped_total": 0}),
        );
        for room in [s.min_len(), 700, MAX_SUMMARY] {
            let note = s.approval_note(room);
            assert!((1..=room).contains(&note.chars().count()), "{room}");
            assert!(!note.contains('…'), "主對話把 … 當成要核准的內容不完整: {note}");
        }
        let failed = take(json!({"error": "\"".repeat(1000)}));
        for s in [&s, &failed] {
            assert!(s.min_len() < 450, "{}", s.min_len());
            assert_eq!(s.approval_note(s.min_len()).chars().count(), s.min_len());
            assert_eq!(s.approval_note(s.min_len() - 1), "");
        }
    }
}

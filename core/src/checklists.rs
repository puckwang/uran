//! review checklist：由 `git diff -U0` 產生，一個 hunk 一項；agent 為每一項加上 tag (例：`reviewed`、`issue`)，
//! 再以 tag 或缺少的 tag 篩選，確認每一段變更都看過。只能動自己的 checklist (docs/protocol.md)。
//!
//! 是 [`Store`] 的子模組 (共用連線與交易)。

use rusqlite::params;
use serde::Serialize;

use super::{Store, clean_line};
use crate::error::{Error, Result};
use crate::time;

/// 一份 checklist 最多幾項 (超過的 hunk 不列，回傳 `truncated`)
pub const MAX_ITEMS: usize = 2000;
/// 每個 agent 最多幾份 (超過時刪除最舊的)
pub const MAX_CHECKLISTS: usize = 50;
/// 每一項最多幾個 tag
pub const MAX_TAGS: usize = 16;
/// 保留天數
pub const KEEP_DAYS: i64 = 30;
/// 檔案路徑的上限 (字元)
const MAX_FILE: usize = 512;
const MAX_NAME: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hunk {
    pub file: String,
    pub start: i64,
    pub end: i64,
}

#[derive(Debug, Serialize)]
pub struct ChecklistSummary {
    pub checklist_id: i64,
    pub name: String,
    pub repo: String,
    pub base: String,
    pub created: String,
    pub items: i64,
    /// 各 tag 的項目數
    pub tags: std::collections::BTreeMap<String, i64>,
}

#[derive(Debug, Serialize)]
pub struct Item {
    pub item_id: i64,
    pub file: String,
    pub start: i64,
    pub end: i64,
    pub tags: Vec<String>,
}

/// tag：小寫英數開頭，之後為小寫英數與 `-`、`:`，1..=32 字元
pub fn valid_tag(t: &str) -> bool {
    (1..=32).contains(&t.len())
        && t.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && t.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b':'))
}

/// diff 的基準 (commit、分支、tag，可加 `~N`、`^`)：英數與 `._/~^-`，不以 `-` 開頭 (不會被當成選項)，
/// 不含 `..` (不接受範圍)，1..=255 bytes
pub fn valid_base(b: &str) -> bool {
    (1..=255).contains(&b.len())
        && !b.starts_with('-')
        && !b.contains("..")
        && b.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'/' | b'~' | b'^' | b'-'))
}

/// 在 agent 容器內執行的 git 參數 (repo 在 `/workspace/<agent>/<rel>`)：關閉 repo 設定能觸發的外部程式
/// (fsmonitor、hooks、external diff、textconv)，`--end-of-options` 之後的基準不會被當成選項
pub fn git_args(agent: &str, rel: &str, base: &str) -> Vec<String> {
    [
        "git",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        // 非 ASCII 的檔名照原樣輸出 (其餘特殊字元仍以引號表示，parse_diff 會還原)
        "core.quotePath=false",
        "-c",
        "diff.external=",
        "-C",
        &format!("/workspace/{agent}/{rel}"),
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--no-renames",
        "-U0",
        "--end-of-options",
        base,
        "--",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// git 以 C 字串引號表示的路徑 (含引號、反斜線、控制字元的檔名：`"b/we\"ird\tname"`) → 原本的路徑；
/// 沒有引號的照原樣。八進位 (`\346`) 為 bytes，最後以 UTF-8 解讀 (不合法的換成 `�`)
fn unquote(p: &str) -> String {
    let Some(inner) = p.strip_prefix('"').and_then(|x| x.strip_suffix('"')) else {
        return p.to_string();
    };
    let b = inner.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' || i + 1 >= b.len() {
            out.push(b[i]);
            i += 1;
            continue;
        }
        let c = b[i + 1];
        let oct = |x: u8| (b'0'..=b'7').contains(&x);
        if oct(c) && i + 3 < b.len() && oct(b[i + 2]) && oct(b[i + 3]) {
            let n = u32::from(c - b'0') * 64 + u32::from(b[i + 2] - b'0') * 8 + u32::from(b[i + 3] - b'0');
            out.push(n as u8);
            i += 4;
            continue;
        }
        out.push(match c {
            b'n' => b'\n',
            b't' => b'\t',
            b'r' => b'\r',
            b'a' => 7,
            b'b' => 8,
            b'f' => 12,
            b'v' => 11,
            other => other,
        });
        i += 2;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `--- a/<path>`、`+++ b/<path>` 的路徑：去掉檔名有空白時 git 加在行尾的 tab、還原引號、去掉 `a/`、`b/`
fn header_path(p: &str, prefix: &str) -> String {
    let p = unquote(p.strip_suffix('\t').unwrap_or(p));
    p.strip_prefix(prefix).unwrap_or(&p).to_string()
}

/// `git diff -U0` 的輸出 → hunk 清單 (新檔案的行號；刪除的 hunk 以刪除位置的下一行標示)。
/// 檔名取 `+++ b/` (刪除的檔案取 `--- a/`)，清除控制字元並截斷。
/// `---`、`+++` 只在檔案的標頭 (`diff --git` 之後、第一個 `@@` 之前) 才是檔名：
/// 內容中以 `-- `、`++ ` 開頭的行在 diff 裡也是 `--- `、`+++ `，不當成檔名
pub fn parse_diff(text: &str) -> Vec<Hunk> {
    let mut out = Vec::new();
    let mut old = String::new();
    let mut file = String::new();
    let mut header = false;
    for line in text.lines() {
        if line.starts_with("diff --git ") {
            header = true;
            old.clear();
            file.clear();
        } else if let Some(p) = line.strip_prefix("--- ").filter(|_| header) {
            old = header_path(p, "a/");
        } else if let Some(p) = line.strip_prefix("+++ ").filter(|_| header) {
            file = if p == "/dev/null" {
                old.clone()
            } else {
                header_path(p, "b/")
            };
            file = file
                .chars()
                .filter(|c| !crate::sanitize::is_unsafe(*c))
                .take(MAX_FILE)
                .collect();
        } else if let Some(rest) = line.strip_prefix("@@ ") {
            header = false;
            // @@ -a[,b] +c[,d] @@
            let Some(new) = rest.split(' ').find_map(|p| p.strip_prefix('+')) else {
                continue;
            };
            let mut it = new.splitn(2, ',');
            let Some(start) = it.next().and_then(|s| s.parse::<i64>().ok()) else {
                continue;
            };
            let count = it.next().map_or(Some(1), |s| s.parse::<i64>().ok()).unwrap_or(1);
            if file.is_empty() {
                continue;
            }
            let (start, end) = if count == 0 {
                (start + 1, start + 1)
            } else {
                (start, start + count - 1)
            };
            out.push(Hunk {
                file: file.clone(),
                start,
                end,
            });
        }
    }
    out
}

/// `checklist_list` 一頁的大小 (Claude Code 的 MCP tool 結果太大時 agent 讀不到)
pub const LIST_PAGE_BYTES: usize = 24 * 1024;

/// 從第 `offset` 項起放到 `max` bytes 為止 (至少一項)；回傳 (這一頁, 下一頁的 offset)
pub fn page_items(items: Vec<Item>, offset: usize, max: usize) -> (Vec<Item>, Option<usize>) {
    let total = items.len();
    let mut used = 0usize;
    let mut page = Vec::new();
    for (i, item) in items.into_iter().enumerate().skip(offset) {
        // JSON 的欄位名稱、數字與標點約 80 bytes
        let n = 80 + item.file.len() + item.tags.iter().map(|t| t.len() + 3).sum::<usize>();
        if !page.is_empty() && used + n > max {
            return (page, Some(i));
        }
        used += n;
        page.push(item);
    }
    debug_assert!(offset >= total || !page.is_empty());
    (page, None)
}

fn split_tags(s: &str) -> Vec<String> {
    s.split(',').filter(|t| !t.is_empty()).map(str::to_string).collect()
}

impl Store {
    /// 30 天前的 checklist 與每個 agent 超過 [`MAX_CHECKLISTS`] 份的最舊幾份
    fn checklist_prune(&self, agent: &str) -> Result<()> {
        let cutoff = time::now_ms() - KEEP_DAYS * 86_400_000;
        self.conn
            .execute_batch(&format!(
                "DELETE FROM checklists WHERE created_ms < {cutoff};
                 DELETE FROM checklist_items WHERE checklist_id NOT IN (SELECT id FROM checklists);"
            ))
            .map_err(|e| self.db(e))?;
        self.conn
            .execute(
                "DELETE FROM checklists WHERE agent = ?1 AND id NOT IN
                   (SELECT id FROM checklists WHERE agent = ?1 ORDER BY id DESC LIMIT ?2)",
                params![agent, MAX_CHECKLISTS as i64 - 1],
            )
            .map_err(|e| self.db(e))?;
        self.conn
            .execute(
                "DELETE FROM checklist_items WHERE checklist_id NOT IN (SELECT id FROM checklists)",
                [],
            )
            .map_err(|e| self.db(e))?;
        Ok(())
    }

    /// 新增 checklist；回傳 (id, 項目數, 是否截斷)
    pub fn checklist_add(
        &self,
        agent: &str,
        name: &str,
        repo: &str,
        base: &str,
        hunks: &[Hunk],
    ) -> Result<(i64, usize, bool)> {
        let name = clean_line(name, MAX_NAME, "name")?;
        if !valid_base(base) {
            return Err(Error::new("invalid base"));
        }
        let kept = &hunks[..hunks.len().min(MAX_ITEMS)];
        let id = self.immediate(|| {
            self.checklist_prune(agent)?;
            self.conn
                .execute(
                    "INSERT INTO checklists (agent, name, repo, base, created_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![agent, name, repo, base, time::now_ms()],
                )
                .map_err(|e| self.db(e))?;
            let id = self.conn.last_insert_rowid();
            let mut stmt = self
                .conn
                .prepare(
                    "INSERT INTO checklist_items (checklist_id, file, start_line, end_line) VALUES (?1, ?2, ?3, ?4)",
                )
                .map_err(|e| self.db(e))?;
            for h in kept {
                stmt.execute(params![id, h.file, h.start, h.end])
                    .map_err(|e| self.db(e))?;
            }
            Ok(id)
        })?;
        Ok((id, kept.len(), hunks.len() > kept.len()))
    }

    /// 自己的 checklist；不存在或不是自己的都回報不存在
    fn checklist_owned(&self, agent: &str, id: i64) -> Result<()> {
        let n: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM checklists WHERE id = ?1 AND agent = ?2",
                params![id, agent],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))?;
        if n == 1 {
            Ok(())
        } else {
            Err(Error::new(format!("no checklist {id} for {agent}")))
        }
    }

    /// 加上或移除 tag；`items` 為 `None` 時是全部的項目。回傳變更的項目數
    pub fn checklist_tag(&self, agent: &str, id: i64, items: Option<&[i64]>, tag: &str, remove: bool) -> Result<usize> {
        if !valid_tag(tag) {
            return Err(Error::new(
                "tag must be 1..=32 of a-z, 0-9, '-', ':' (starting with a letter or digit)",
            ));
        }
        self.immediate(|| {
            self.checklist_owned(agent, id)?;
            let all = self.checklist_items(agent, id)?;
            if let Some(ids) = items
                && let Some(bad) = ids.iter().find(|i| !all.iter().any(|x| x.item_id == **i))
            {
                return Err(Error::new(format!("item {bad} is not in checklist {id}")));
            }
            let mut changed = 0;
            for it in all.iter().filter(|x| items.is_none_or(|ids| ids.contains(&x.item_id))) {
                let has = it.tags.iter().any(|t| t == tag);
                let mut tags = it.tags.clone();
                if remove && has {
                    tags.retain(|t| t != tag);
                } else if !remove && !has {
                    if tags.len() >= MAX_TAGS {
                        return Err(Error::new(format!("item {} already has {MAX_TAGS} tags", it.item_id)));
                    }
                    tags.push(tag.to_string());
                    tags.sort();
                } else {
                    continue;
                }
                self.conn
                    .execute(
                        "UPDATE checklist_items SET tags = ?2 WHERE id = ?1",
                        params![it.item_id, tags.join(",")],
                    )
                    .map_err(|e| self.db(e))?;
                changed += 1;
            }
            Ok(changed)
        })
    }

    /// 自己的 checklist 的項目，依檔案與行號排序
    pub fn checklist_items(&self, agent: &str, id: i64) -> Result<Vec<Item>> {
        self.checklist_owned(agent, id)?;
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, file, start_line, end_line, tags FROM checklist_items WHERE checklist_id = ?1
                 ORDER BY file, start_line, id",
            )
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map([id], |r| {
                Ok(Item {
                    item_id: r.get(0)?,
                    file: r.get(1)?,
                    start: r.get(2)?,
                    end: r.get(3)?,
                    tags: split_tags(&r.get::<_, String>(4)?),
                })
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// checklist 的摘要 (`agent` 省略時為全部，WebUI 用)，新的在前
    pub fn checklists(&self, agent: Option<&str>) -> Result<Vec<ChecklistSummary>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT c.id, c.name, c.repo, c.base, c.created_ms, c.agent,
                        (SELECT group_concat(i.tags, ';') FROM checklist_items i WHERE i.checklist_id = c.id),
                        (SELECT COUNT(*) FROM checklist_items i WHERE i.checklist_id = c.id)
                 FROM checklists c WHERE ?1 = '' OR c.agent = ?1 ORDER BY c.id DESC",
            )
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map([agent.unwrap_or_default()], |r| {
                let mut tags = std::collections::BTreeMap::new();
                for t in r.get::<_, Option<String>>(6)?.unwrap_or_default().split([';', ',']) {
                    if !t.is_empty() {
                        *tags.entry(t.to_string()).or_insert(0) += 1;
                    }
                }
                Ok(ChecklistSummary {
                    checklist_id: r.get(0)?,
                    name: r.get(1)?,
                    repo: r.get(2)?,
                    base: r.get(3)?,
                    created: time::rfc3339(r.get(4)?),
                    items: r.get(7)?,
                    tags,
                })
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_hunks_use_new_line_numbers() {
        let diff = "\
diff --git a/src/a.rs b/src/a.rs
index 1..2 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -3 +3 @@ fn x
-a
+b
@@ -10,0 +11,4 @@
+c
@@ -20,2 +24,0 @@
-d
diff --git a/old.txt b/old.txt
deleted file mode 100644
--- a/old.txt
+++ /dev/null
@@ -1,2 +0,0 @@
diff --git a/new\tname b/new\x1bname
--- /dev/null
+++ b/new\x1bname
@@ -0,0 +1 @@
";
        let h = |f: &str, s, e| Hunk {
            file: f.into(),
            start: s,
            end: e,
        };
        assert_eq!(
            parse_diff(diff),
            vec![
                h("src/a.rs", 3, 3),
                h("src/a.rs", 11, 14),
                h("src/a.rs", 25, 25),
                h("old.txt", 1, 1),
                h("newname", 1, 1),
            ]
        );
        // 沒有檔名的 hunk、格式錯誤的行號不列
        assert!(parse_diff("@@ -1 +1 @@\n+++ b/x\n@@ -1 +zz @@\n").is_empty());
    }

    /// 內容中以 `++ `、`-- ` 開頭的行 (diff 裡是 `+++ `、`--- `) 不是檔名；有引號的路徑、非 ASCII 的檔名、
    /// 檔名有空白時行尾的 tab 都還原
    #[test]
    fn diff_headers_are_not_confused_with_content() {
        let diff = "diff --git a/src/A.hs b/src/A.hs
--- a/src/A.hs
+++ b/src/A.hs
@@ -1 +1,2 @@
+++ rest
--- gone
@@ -9 +10 @@
+x
diff --git \"a/we\\\"ird\\tname\" \"b/we\\\"ird\\tname\"
--- \"a/we\\\"ird\\tname\"
+++ \"b/we\\\"ird\\tname\"
@@ -1 +1 @@
diff --git a/docs/說明.md b/docs/說明.md
--- a/docs/說明.md
+++ b/docs/說明.md
@@ -2 +2 @@
diff --git \"a/\\346\\252\\224.md\" \"b/\\346\\252\\224.md\"
--- \"a/\\346\\252\\224.md\"
+++ \"b/\\346\\252\\224.md\"
@@ -3 +3 @@
diff --git a/my file.txt b/my file.txt
--- a/my file.txt\t
+++ b/my file.txt\t
@@ -4 +4 @@
";
        let files: Vec<(String, i64)> = parse_diff(diff).into_iter().map(|h| (h.file, h.start)).collect();
        assert_eq!(
            files,
            [
                ("src/A.hs".to_string(), 1),
                ("src/A.hs".to_string(), 10),
                // 引號與跳脫還原
                ("we\"ird\tname".to_string(), 1),
                ("docs/說明.md".to_string(), 2),
                ("檔.md".to_string(), 3),
                ("my file.txt".to_string(), 4),
            ]
        );
        assert_eq!(unquote("plain"), "plain");
        assert_eq!(unquote("\"a\\\\b\""), "a\\b");
        // 不完整的跳脫、不合法的 UTF-8 不 panic
        assert_eq!(unquote("\"a\\\""), "a\\");
        assert_eq!(unquote("\"\\377\""), "\u{fffd}");
    }

    /// 分頁：依序累計，超過時給下一頁的 offset；至少一項；接續後每項恰好一次
    #[test]
    fn list_items_are_paged_by_size() {
        let item = |n: i64| Item {
            item_id: n,
            file: "x".repeat(420),
            start: 1,
            end: 1,
            tags: vec!["reviewed".into()],
        };
        // 每項 80 + 420 + 11 = 511 bytes
        let (page, next) = page_items((0..10).map(item).collect(), 0, 511 * 3);
        assert_eq!((page.len(), next), (3, Some(3)));
        let (page, next) = page_items((0..10).map(item).collect(), 9, 511 * 3);
        assert_eq!((page.len(), page[0].item_id, next), (1, 9, None));
        let (page, next) = page_items((0..3).map(item).collect(), 0, 511 * 3);
        assert_eq!((page.len(), next), (3, None));
        let (page, next) = page_items(Vec::new(), 0, 10);
        assert_eq!((page.len(), next), (0, None));
        let (page, next) = page_items((0..3).map(item).collect(), 50, 10);
        assert_eq!((page.len(), next), (0, None));
        // 比一頁還大的一項仍回傳 (不卡住)
        let (page, next) = page_items((0..3).map(item).collect(), 0, 10);
        assert_eq!((page.len(), next), (1, Some(1)));
        // 2000 項、路徑 512 字元、16 個 tag：每頁的 JSON 約在一頁內，全部頁面合起來每項恰好一次
        let big = |n: i64| Item {
            item_id: n,
            file: "路".repeat(512),
            start: 1,
            end: 1,
            tags: (0..16).map(|_| "a".repeat(32)).collect(),
        };
        let (mut seen, mut offset) = (Vec::new(), 0);
        loop {
            let (page, next) = page_items((0..2000).map(big).collect(), offset, LIST_PAGE_BYTES);
            assert!(serde_json::to_string(&page).unwrap().len() <= LIST_PAGE_BYTES + 2048);
            seen.extend(page.iter().map(|i| i.item_id));
            match next {
                Some(n) => offset = n,
                None => break,
            }
        }
        assert_eq!(seen, (0..2000).collect::<Vec<_>>());
    }

    #[test]
    fn tags_and_bases_are_checked() {
        for ok in ["reviewed", "issue:high", "a", "x-1", &"a".repeat(32)] {
            assert!(valid_tag(ok), "{ok}");
        }
        for bad in ["", "-x", ":x", "Reviewed", "a b", "a,b", "a;b", "標籤", &"a".repeat(33)] {
            assert!(!valid_tag(bad), "{bad}");
        }
        for ok in ["origin/main", "HEAD~3", "abc123^", "v1.2.0", "feature/x-y"] {
            assert!(valid_base(ok), "{ok}");
        }
        // 選項注入、範圍、shell 字元、路徑以外的字元
        for bad in [
            "",
            "--output=/tmp/x",
            "-p",
            "a..b",
            "a...b",
            "main;id",
            "a b",
            "$(id)",
            "@{u}",
            "a\nb",
            &"a".repeat(256),
        ] {
            assert!(!valid_base(bad), "{bad}");
        }
        let a = git_args("main", "work/app", "origin/main");
        let i = a.iter().position(|x| x == "--end-of-options").unwrap();
        assert_eq!(&a[i + 1..], ["origin/main", "--"]);
        assert!(a.contains(&"core.fsmonitor=false".to_string()));
        assert!(a.contains(&"--no-ext-diff".to_string()) && a.contains(&"--no-textconv".to_string()));
        assert!(a.contains(&"/workspace/main/work/app".to_string()));
    }

    fn store() -> (tempfile::TempDir, Store) {
        let t = tempfile::tempdir().unwrap();
        let s = Store::open_at(&t.path().join("tasks.db"), None).unwrap();
        (t, s)
    }

    #[test]
    fn checklists_are_owned_tagged_and_capped() {
        let (_t, s) = store();
        let hunks: Vec<Hunk> = (1..=3)
            .map(|i| Hunk {
                file: format!("f{i}.rs"),
                start: i,
                end: i + 1,
            })
            .collect();
        let (id, n, cut) = s
            .checklist_add("main", "mr 7", "work/app", "origin/main", &hunks)
            .unwrap();
        assert_eq!((n, cut), (3, false));
        let items = s.checklist_items("main", id).unwrap();
        assert_eq!(items.len(), 3);
        // 別的 agent 看不到、改不到
        assert!(s.checklist_items("other", id).is_err());
        assert!(s.checklist_tag("other", id, None, "reviewed", false).is_err());
        // 一項、全部、移除；重複加上不算變更
        assert_eq!(
            s.checklist_tag("main", id, Some(&[items[0].item_id]), "reviewed", false)
                .unwrap(),
            1
        );
        assert_eq!(s.checklist_tag("main", id, None, "reviewed", false).unwrap(), 2);
        assert_eq!(s.checklist_tag("main", id, None, "reviewed", false).unwrap(), 0);
        assert_eq!(
            s.checklist_tag("main", id, Some(&[items[1].item_id]), "issue", false)
                .unwrap(),
            1
        );
        assert_eq!(
            s.checklist_tag("main", id, Some(&[items[2].item_id]), "reviewed", true)
                .unwrap(),
            1
        );
        assert_eq!(s.checklist_items("main", id).unwrap()[1].tags, ["issue", "reviewed"]);
        // 不在這份 checklist 的項目、不合法的 tag
        assert!(s.checklist_tag("main", id, Some(&[9999]), "x", false).is_err());
        assert!(s.checklist_tag("main", id, None, "a,b", false).is_err());
        let sum = &s.checklists(Some("main")).unwrap()[0];
        assert_eq!((sum.items, sum.tags["reviewed"], sum.tags["issue"]), (3, 2, 1));
        assert!(s.checklists(Some("other")).unwrap().is_empty());
        // tag 上限
        for i in 0..MAX_TAGS - 2 {
            s.checklist_tag("main", id, Some(&[items[1].item_id]), &format!("t{i}"), false)
                .unwrap();
        }
        assert!(
            s.checklist_tag("main", id, Some(&[items[1].item_id]), "one-more", false)
                .is_err()
        );
        // 項目上限
        let many: Vec<Hunk> = (0..MAX_ITEMS as i64 + 5)
            .map(|i| Hunk {
                file: "x".into(),
                start: i + 1,
                end: i + 1,
            })
            .collect();
        let (_, n, cut) = s.checklist_add("main", "big", "work/app", "HEAD", &many).unwrap();
        assert_eq!((n, cut), (MAX_ITEMS, true));
        // 份數上限：保留最新的 MAX_CHECKLISTS 份
        for _ in 0..MAX_CHECKLISTS {
            s.checklist_add("main", "n", "work/app", "HEAD", &hunks[..1]).unwrap();
        }
        assert_eq!(s.checklists(Some("main")).unwrap().len(), MAX_CHECKLISTS);
        assert!(s.checklist_items("main", id).is_err(), "oldest pruned");
        let orphans: i64 = s
            .conn
            .query_row(
                "SELECT COUNT(*) FROM checklist_items WHERE checklist_id NOT IN (SELECT id FROM checklists)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(orphans, 0);
        // 名稱與基準
        assert!(s.checklist_add("main", " ", "work/app", "HEAD", &[]).is_err());
        assert!(s.checklist_add("main", "x", "work/app", "--output=x", &[]).is_err());
    }
}

//! review checklist：由 `git diff -U0` (含還沒 `git add` 的新檔案) 產生，一個 hunk 一項 (沒有 hunk 的檔案一項)；agent 為每一項加上 tag (例：`reviewed`、`issue`)，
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

/// 在 agent 容器內執行 git 的 shell 腳本 (`$1` 為 repo、`$2` 為基準；都是位置參數，不經字串組合)：
/// 1. `git diff -U0 $(git merge-base <基準> HEAD)`：已追蹤的檔案。與基準的分歧點比較 (同 `<基準>...HEAD` 再加上
///    工作目錄的修改)：基準 (例如 MR 的目標分支) 在開分支後前進時，基準上別人的變更不會變成反向的項目。
///    找不到分歧點 (不相關的歷史、shallow clone 缺少 commit) 時直接與基準比較；還沒有任何 commit 時 `HEAD` 換成空的 tree
/// 2. 還沒 `git add` 的新檔案 (`ls-files --others --exclude-standard`，不含內層 repo 的資料夾)：最多 [`MAX_ITEMS`] + 1 個，
///    多的一個讓 [`Store::checklist_add`] 看得出截斷。在暫存的 index (不動 repo 的) 以 `git add -N` 登記後一次 diff；
///    檔名由 stdin 傳入，不當成選項或 pathspec 的語法。列出後才被刪除的略過 (`add` 失敗時重新檢查，最多 3 次)；
///    讀不到的以空的新檔案列出 (只有標頭、沒有內容)，不讓一個檔案使整份 diff 失敗
///
/// 關閉 repo 設定能觸發的外部程式 (fsmonitor、hooks、external diff、textconv)，固定 `a/`、`b/` 前綴；
/// 不讀全域的 gitattributes (agent 容器把 lock 檔設為 `-diff`，審查時仍要看到 lock 檔的變更)；
/// 非 ASCII 的檔名照原樣輸出 (其餘特殊字元仍以引號表示，parse_diff 會還原)
const GIT_SCRIPT: &str = "\
C='-c core.fsmonitor=false -c core.hooksPath=/dev/null -c core.attributesFile=/dev/null -c core.quotePath=false -c diff.external= -c diff.noprefix=false -c diff.mnemonicPrefix=false'
O='--no-ext-diff --no-textconv --no-color --no-renames -U0 --src-prefix=a/ --dst-prefix=b/'
cd -- \"$1\" || exit 1
b=$(git $C merge-base --end-of-options \"$2\" HEAD 2>/dev/null) || b=$2
[ \"$b\" != HEAD ] || git $C rev-parse -q --verify HEAD >/dev/null || b=$(git $C hash-object -t tree /dev/null) || exit 1
git $C diff $O --end-of-options \"$b\" -- || exit 1
cd -- \"$(git $C rev-parse --show-toplevel)\" || exit 1
t=$(mktemp -d) || exit 1
trap 'rm -rf -- \"$t\"' EXIT
git $C ls-files -z --others --exclude-standard | grep -zv '/$' | head -z -n 2001 >\"$t/new\"
[ -s \"$t/new\" ] || exit 0
export GIT_INDEX_FILE=\"$t/index\"
E=$(git $C hash-object -w -t blob --stdin </dev/null) || exit 1
export E
n=0
while :; do
xargs -0 sh -c 'for f; do
if [ -L \"$f\" ] || { [ -f \"$f\" ] && [ -r \"$f\" ]; }; then printf \"%s\\0\" \"$f\"
elif [ -f \"$f\" ]; then printf \"100644 %s\\t%s\\0\" \"$E\" \"$f\" >&3; fi
done' sh <\"$t/new\" >\"$t/add\" 3>\"$t/skip\" || exit 1
[ -s \"$t/add\" ] || break
git $C --literal-pathspecs -c core.sparseCheckout=false add -N --pathspec-from-file=\"$t/add\" --pathspec-file-nul && break
n=$((n+1)); [ $n -lt 3 ] || exit 1
done
git $C diff $O || exit 1
[ -s \"$t/skip\" ] || exit 0
export GIT_INDEX_FILE=\"$t/skipped\"
git $C update-index -z --index-info <\"$t/skip\" || exit 1
git $C diff $O --cached \"$(git $C hash-object -t tree /dev/null)\" -- || exit 1
";

/// 在 agent 容器內執行的指令 (repo 在 `/workspace/<agent>/<rel>`)：固定的 [`GIT_SCRIPT`]，repo 與基準為位置參數
pub fn git_args(agent: &str, rel: &str, base: &str) -> Vec<String> {
    debug_assert_eq!(MAX_ITEMS + 1, 2001, "GIT_SCRIPT 的 head -n");
    [
        "/bin/sh",
        "-c",
        GIT_SCRIPT,
        "sh",
        &format!("/workspace/{agent}/{rel}"),
        base,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// WebUI 對話的「變更」：同 [`git_args`] 對 `HEAD`，但帶 3 行上下文 (給人看)
pub fn view_args(agent: &str, rel: &str) -> Vec<String> {
    let mut a = git_args(agent, rel, "HEAD");
    a[2] = GIT_SCRIPT.replace(" -U0 ", " -U3 ");
    a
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

/// `diff --git a/<path> b/<path>` 的路徑 (`--no-renames`：兩邊相同)：有引號時取第一個，
/// 沒有引號時以兩邊等長切開 (檔名可含空白)；切不開時取最後一個 ` b/` 之後
fn git_line_path(rest: &str) -> String {
    if rest.starts_with('"') {
        let b = rest.as_bytes();
        let mut i = 1;
        while i < b.len() && b[i] != b'"' {
            i += if b[i] == b'\\' { 2 } else { 1 };
        }
        let end = (i + 1).min(rest.len());
        return header_path(&rest[..end], "a/");
    }
    if rest.len() >= 5 && (rest.len() - 5).is_multiple_of(2) {
        let n = (rest.len() - 5) / 2;
        if rest.is_char_boundary(2 + n)
            && rest.starts_with("a/")
            && rest[2 + n..].strip_prefix(" b/") == Some(&rest[2..2 + n])
        {
            return rest[2..2 + n].to_string();
        }
    }
    rest.rsplit_once(" b/").map_or_else(String::new, |(_, p)| p.to_string())
}

/// 檔名：清除控制字元並截斷
fn clean_file(p: &str) -> String {
    p.chars()
        .filter(|c| !crate::sanitize::is_unsafe(*c))
        .take(MAX_FILE)
        .collect()
}

/// `git diff -U0` 的輸出 → hunk 清單 (新檔案的行號；刪除的 hunk 以刪除位置的下一行標示)。
/// 檔名取 `+++ b/` (刪除的檔案取 `--- a/`；都沒有時取 `diff --git` 那一行)，清除控制字元並截斷。
/// 沒有 hunk 的檔案 (二進位、只改權限、新增或刪除的空檔) 列一項，行號為 0 (整個檔案)。
/// `---`、`+++` 只在檔案的標頭 (`diff --git` 之後、第一個 `@@` 之前) 才是檔名：
/// 內容中以 `-- `、`++ ` 開頭的行在 diff 裡也是 `--- `、`+++ `，不當成檔名
pub fn parse_diff(text: &str) -> Vec<Hunk> {
    let mut out = Vec::new();
    let mut old = String::new();
    let mut file = String::new();
    let mut header = false;
    // 目前的檔案還沒有 hunk
    let mut bare = false;
    let flush = |out: &mut Vec<Hunk>, file: &str, bare: bool| {
        if bare && !file.is_empty() {
            out.push(Hunk {
                file: file.to_string(),
                start: 0,
                end: 0,
            });
        }
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            flush(&mut out, &file, bare);
            header = true;
            bare = true;
            old.clear();
            file = clean_file(&git_line_path(rest));
        } else if let Some(p) = line.strip_prefix("--- ").filter(|_| header) {
            old = header_path(p, "a/");
        } else if let Some(p) = line.strip_prefix("+++ ").filter(|_| header) {
            file = clean_file(&if p == "/dev/null" {
                old.clone()
            } else {
                header_path(p, "b/")
            });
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
            bare = false;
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
    flush(&mut out, &file, bare);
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

    /// 對話的「變更」：與 git_args 相同的腳本 (關閉 hooks、fsmonitor、外部 diff)，只把上下文改為 3 行
    #[test]
    fn view_args_only_widen_the_context() {
        let base = git_args("main", "team/app", "HEAD");
        let view = view_args("main", "team/app");
        assert_eq!(base.len(), view.len());
        assert!(base[2].contains(" -U0 ") && !base[2].contains(" -U3 "));
        assert!(view[2].contains(" -U3 ") && !view[2].contains(" -U0 "));
        assert_eq!(view[2].replace(" -U3 ", " -U0 "), base[2]);
        for (i, (a, b)) in base.iter().zip(&view).enumerate() {
            if i != 2 {
                assert_eq!(a, b, "{i}");
            }
        }
    }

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
        // 固定的腳本；repo 與基準是位置參數 (不組進腳本)
        let a = git_args("main", "work/app", "origin/main");
        assert_eq!(&a[..2], ["/bin/sh", "-c"]);
        assert_eq!(&a[3..], ["sh", "/workspace/main/work/app", "origin/main"]);
        assert_eq!(git_args("x", "y", "$(id)")[2], a[2]);
        for want in [
            "core.fsmonitor=false",
            "core.hooksPath=/dev/null",
            "core.attributesFile=/dev/null",
            "--no-ext-diff",
            "--no-textconv",
            "merge-base --end-of-options \"$2\" HEAD",
            "--end-of-options \"$b\" --",
            "--literal-pathspecs",
        ] {
            assert!(a[2].contains(want), "{want}");
        }
    }

    /// 實際的 git (主機有 git、GNU head 時)：已追蹤的修改、還沒 `git add` 的新檔案、二進位、
    /// 只改權限、新增的空檔都列出；.gitignore 的檔案不列；`-` 開頭、含空白或引號的檔名不被當成選項
    // GIT_SCRIPT 在 agent 容器 (Linux、GNU coreutils) 執行；macOS 的 head 沒有 -z，在 macOS 上無從驗證
    #[cfg(target_os = "linux")]
    #[test]
    fn git_script_lists_untracked_binary_and_mode_changes() {
        let has = |c: &str| {
            std::process::Command::new(c)
                .arg("--version")
                .output()
                .is_ok_and(|o| o.status.success())
        };
        if !has("git") || !has("head") {
            return;
        }
        let t = tempfile::tempdir().unwrap();
        let repo = t.path().join("repo");
        std::fs::create_dir_all(repo.join("sub")).unwrap();
        let git = |args: &[&str]| {
            let o = std::process::Command::new("git")
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap();
            assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
        };
        git(&["init", "-q"]);
        std::fs::write(repo.join("a.txt"), "1\n2\n").unwrap();
        std::fs::write(repo.join("run.sh"), "echo\n").unwrap();
        std::fs::write(repo.join("img.bin"), [0u8, 1, 2, 3]).unwrap();
        std::fs::write(repo.join(".gitignore"), "ignored.txt\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "init"]);
        std::fs::write(repo.join("a.txt"), "1\nx\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(repo.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(repo.join("img.bin"), [9u8, 0, 8]).unwrap();
        std::fs::write(repo.join("new.rs"), "fn a() {}\nfn b() {}\n").unwrap();
        std::fs::write(repo.join("sub/-rf my \"f\".txt"), "x\n").unwrap();
        std::fs::write(repo.join("empty"), "").unwrap();
        std::fs::write(repo.join("ignored.txt"), "x\n").unwrap();
        // 像 pathspec 語法的檔名、symlink、sparse-checkout 排除的路徑、內層的 repo (不列)
        std::fs::write(repo.join(":(glob)*"), "x\n").unwrap();
        std::os::unix::fs::symlink("a.txt", repo.join("link")).unwrap();
        git(&["config", "core.sparseCheckout", "true"]);
        std::fs::write(repo.join(".git/info/sparse-checkout"), "/*\n!/.claude/\n").unwrap();
        std::fs::create_dir(repo.join(".claude")).unwrap();
        std::fs::write(repo.join(".claude/x"), "x\n").unwrap();
        git(&["init", "-q", "inner"]);
        std::fs::write(repo.join("inner/y"), "y\n").unwrap();
        let index = std::fs::read(repo.join(".git/index")).unwrap();
        let mut argv = git_args("main", "x", "HEAD");
        // 從子資料夾執行：新檔案的路徑仍相對於 repo 的根 (與 git diff 相同)
        argv[4] = repo.join("sub").display().to_string();
        let out = std::process::Command::new(&argv[0]).args(&argv[1..]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let mut got: Vec<(String, i64, i64)> = parse_diff(&String::from_utf8_lossy(&out.stdout))
            .into_iter()
            .map(|h| (h.file, h.start, h.end))
            .collect();
        got.sort();
        let w = |f: &str, s, e| (f.to_string(), s, e);
        assert_eq!(
            got,
            [
                w(".claude/x", 1, 1),
                w(":(glob)*", 1, 1),
                w("a.txt", 2, 2),
                w("empty", 0, 0),
                w("img.bin", 0, 0),
                w("link", 1, 1),
                w("new.rs", 1, 2),
                w("run.sh", 0, 0),
                w("sub/-rf my \"f\".txt", 1, 1),
            ]
        );
        assert_eq!(
            std::fs::read(repo.join(".git/index")).unwrap(),
            index,
            "index unchanged"
        );
        // 不存在的基準：失敗 (不產生空的 checklist)
        argv[5] = "no-such-ref".into();
        let out = std::process::Command::new(&argv[0]).args(&argv[1..]).output().unwrap();
        assert!(!out.status.success());
    }

    /// 還沒有任何 commit 的 repo：已 `git add` 與還沒 add 的檔案都列出；其他不存在的基準仍失敗。
    /// 未追蹤的檔案超過上限時截斷並標示
    // GIT_SCRIPT 在 agent 容器 (Linux、GNU coreutils) 執行；macOS 的 head 沒有 -z，在 macOS 上無從驗證
    #[cfg(target_os = "linux")]
    #[test]
    fn git_script_handles_unborn_head_and_many_untracked_files() {
        let run = |c: &str, args: &[&str], dir: &std::path::Path| {
            std::process::Command::new(c).args(args).current_dir(dir).output()
        };
        let t = tempfile::tempdir().unwrap();
        let repo = t.path();
        if !run("git", &["init", "-q"], repo).is_ok_and(|o| o.status.success()) {
            return;
        }
        let diff = |base: &str| {
            let mut argv = git_args("main", "x", base);
            argv[4] = repo.display().to_string();
            let args: Vec<&str> = argv[1..].iter().map(String::as_str).collect();
            let o = run(&argv[0], &args, repo).unwrap();
            (o.status.success(), parse_diff(&String::from_utf8_lossy(&o.stdout)))
        };
        let files = |h: &[Hunk]| h.iter().map(|x| x.file.clone()).collect::<Vec<_>>();
        assert_eq!(diff("HEAD"), (true, vec![]));
        std::fs::write(repo.join("a"), "a\n").unwrap();
        std::fs::write(repo.join("b"), "b\n").unwrap();
        assert!(run("git", &["add", "a"], repo).unwrap().status.success());
        let (ok, got) = diff("HEAD");
        assert!(ok);
        assert_eq!(files(&got), ["a", "b"]);
        assert!(!diff("main").0);
        std::fs::remove_file(repo.join("b")).unwrap();
        assert!(run("git", &["rm", "-qf", "a"], repo).unwrap().status.success());
        for i in 0..MAX_ITEMS + 5 {
            std::fs::write(repo.join(format!("n{i}")), "x\n").unwrap();
        }
        let (ok, got) = diff("HEAD");
        assert!(ok);
        let (_h, s) = store();
        let (_, n, cut) = s.checklist_add("main", "big", "work/app", "HEAD", &got).unwrap();
        assert_eq!((n, cut), (MAX_ITEMS, true));
    }

    /// 未追蹤的檔案在列出後被刪除、讀不到：其他檔案的差異照樣列出，讀不到的列為整個檔案 (沒有行號)
    // GIT_SCRIPT 在 agent 容器 (Linux、GNU coreutils) 執行；macOS 的 head 沒有 -z，在 macOS 上無從驗證
    #[cfg(target_os = "linux")]
    #[test]
    fn git_script_survives_vanished_and_unreadable_files() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let (repo, bin) = (t.path().join("repo"), t.path().join("bin"));
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let sh = |script: &str| {
            let o = std::process::Command::new("sh")
                .args(["-c", script])
                .current_dir(&repo)
                .output();
            o.is_ok_and(|o| o.status.success())
        };
        if !sh("git init -q && echo 1 >a && git add a") {
            return;
        }
        for f in ["gone", "new", "se\ncret \"x\""] {
            std::fs::write(repo.join(f), "x\n").unwrap();
        }
        let secret = repo.join("se\ncret \"x\"");
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o000)).unwrap();
        // `ls-files` 與 `add` 之間刪除：包裝的 git 在 `add` 之前刪檔
        let git = bin.join("git");
        let wrapper = "#!/bin/sh\nPATH=${PATH#*:}\ncase \"$*\" in *' add -N '*) rm -f gone ;; esac\nexec git \"$@\"\n";
        std::fs::write(&git, wrapper).unwrap();
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut argv = git_args("main", "x", "HEAD");
        argv[4] = repo.display().to_string();
        // root 讀得到所有檔案：去掉 capability 再執行 (同 agent 容器)
        if std::fs::read(&secret).is_ok() {
            let drop = ["setpriv", "--bounding-set=-all", "--inh-caps=-all"];
            argv.splice(0..0, drop.map(String::from));
        }
        let out = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()))
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{err}");
        assert!(err.contains("gone"), "the race was exercised: {err}");
        assert!(!repo.join("gone").exists());
        let mut got: Vec<(String, i64)> = parse_diff(&String::from_utf8_lossy(&out.stdout))
            .into_iter()
            .map(|h| (h.file, h.start))
            .collect();
        got.sort();
        let w = |f: &str, n| (f.to_string(), n);
        assert_eq!(got, [w("a", 1), w("new", 1), w("se\ncret \"x\"", 0)]);
    }

    /// 全域 gitattributes 把 lock 檔設為 `-diff` (agent 容器的設定) 時，審查的 diff 仍列出 lock 檔的每一行變更
    // GIT_SCRIPT 在 agent 容器 (Linux、GNU coreutils) 執行；macOS 的 head 沒有 -z，在 macOS 上無從驗證
    #[cfg(target_os = "linux")]
    #[test]
    fn git_script_ignores_global_attributes() {
        let has = |c: &str| {
            std::process::Command::new(c)
                .arg("--version")
                .output()
                .is_ok_and(|o| o.status.success())
        };
        if !has("git") || !has("head") {
            return;
        }
        let t = tempfile::tempdir().unwrap();
        let repo = t.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let attrs = t.path().join("attrs");
        std::fs::write(&attrs, "package-lock.json -diff\nnew.lock -diff\n").unwrap();
        let global = t.path().join("gitconfig");
        std::fs::write(&global, format!("[core]\n\tattributesFile = {}\n", attrs.display())).unwrap();
        let git = |args: &[&str]| {
            let o = std::process::Command::new("git")
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(&repo)
                .env("GIT_CONFIG_GLOBAL", &global)
                .output()
                .unwrap();
            assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
        };
        git(&["init", "-q"]);
        std::fs::write(repo.join("package-lock.json"), "{\n\"a\": 1\n}\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "init"]);
        std::fs::write(repo.join("package-lock.json"), "{\n\"a\": 2\n}\n").unwrap();
        std::fs::write(repo.join("new.lock"), "x\ny\n").unwrap();
        let mut argv = git_args("main", "x", "HEAD");
        argv[4] = repo.display().to_string();
        let out = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .env("GIT_CONFIG_GLOBAL", &global)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("Binary files"), "{text}");
        let mut got: Vec<(String, i64, i64)> = parse_diff(&text)
            .into_iter()
            .map(|h| (h.file, h.start, h.end))
            .collect();
        got.sort();
        assert_eq!(
            got,
            [("new.lock".to_string(), 1, 2), ("package-lock.json".to_string(), 2, 2)]
        );
    }

    /// 基準在開分支後前進：只列這個分支 (含工作目錄) 的變更，基準上別人的變更不會變成反向的項目 (merge-base)；
    /// 基準是 HEAD 的祖先時與原本相同；沒有共同祖先時直接與基準比較；`..` 範圍仍不接受
    // GIT_SCRIPT 在 agent 容器 (Linux、GNU coreutils) 執行；macOS 的 head 沒有 -z，在 macOS 上無從驗證
    #[cfg(target_os = "linux")]
    #[test]
    fn git_script_diffs_from_the_merge_base() {
        let has = |c: &str| {
            std::process::Command::new(c)
                .arg("--version")
                .output()
                .is_ok_and(|o| o.status.success())
        };
        if !has("git") || !has("head") {
            return;
        }
        let t = tempfile::tempdir().unwrap();
        let repo = t.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let o = std::process::Command::new("git")
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap();
            assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "1\n2\n3\n").unwrap();
        std::fs::write(repo.join("b.txt"), "1\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "init"]);
        git(&["checkout", "-q", "-b", "feature"]);
        std::fs::write(repo.join("a.txt"), "1\nX\n3\n").unwrap();
        git(&["commit", "-q", "-am", "feature"]);
        // 目標分支前進：別人改了 b.txt、新增 c.txt
        git(&["checkout", "-q", "main"]);
        std::fs::write(repo.join("b.txt"), "1\nother\n").unwrap();
        std::fs::write(repo.join("c.txt"), "c\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "main moved"]);
        git(&["checkout", "-q", "feature"]);
        // 還沒 commit 的修改也列出
        std::fs::write(repo.join("a.txt"), "1\nX\n3\n4\n").unwrap();
        let run = |base: &str| {
            let mut argv = git_args("main", "x", base);
            argv[4] = repo.display().to_string();
            let out = std::process::Command::new(&argv[0]).args(&argv[1..]).output().unwrap();
            assert!(out.status.success(), "{base}: {}", String::from_utf8_lossy(&out.stderr));
            let mut got: Vec<(String, i64, i64)> = parse_diff(&String::from_utf8_lossy(&out.stdout))
                .into_iter()
                .map(|h| (h.file, h.start, h.end))
                .collect();
            got.sort();
            got
        };
        let w = |f: &str, s, e| (f.to_string(), s, e);
        assert_eq!(run("main"), [w("a.txt", 2, 2), w("a.txt", 4, 4)]);
        // 基準是 HEAD 的祖先 (HEAD~1)：與直接比較相同
        assert_eq!(run("HEAD~1"), [w("a.txt", 2, 2), w("a.txt", 4, 4)]);
        assert_eq!(run("HEAD"), [w("a.txt", 4, 4)]);
        // 沒有共同祖先：直接與基準比較 (不失敗)
        git(&["checkout", "-q", "--orphan", "lonely"]);
        git(&["rm", "-rqf", "--cached", "."]);
        for f in ["a.txt", "b.txt", "c.txt"] {
            let _ = std::fs::remove_file(repo.join(f));
        }
        std::fs::write(repo.join("z.txt"), "z\n").unwrap();
        git(&["add", "z.txt"]);
        git(&["commit", "-q", "-m", "lonely"]);
        git(&["checkout", "-q", "feature"]);
        let got = run("lonely");
        assert!(
            got.iter().any(|h| h.0 == "z.txt") && got.iter().any(|h| h.0 == "a.txt"),
            "{got:?}"
        );
        // 範圍與選項形狀的基準仍拒絕
        for bad in ["main...HEAD", "main..HEAD", "--output=/tmp/x", "-p"] {
            assert!(!valid_base(bad), "{bad}");
        }
    }

    /// 沒有 hunk 的檔案 (二進位、只改權限、空檔) 列一項，行號 0；`diff --git` 那一行的路徑可含空白與引號
    #[test]
    fn files_without_hunks_are_listed() {
        let diff = "\
diff --git a/img.png b/img.png
index 1..2 100644
Binary files a/img.png and b/img.png differ
diff --git a/my run.sh b/my run.sh
old mode 100644
new mode 100755
diff --git \"a/q\\\"x\" \"b/q\\\"x\"
new file mode 100644
diff --git a/a b/a
--- a/a
+++ b/a
@@ -1 +1 @@
";
        let got: Vec<(String, i64)> = parse_diff(diff).into_iter().map(|h| (h.file, h.start)).collect();
        assert_eq!(
            got,
            [
                ("img.png".to_string(), 0),
                ("my run.sh".to_string(), 0),
                ("q\"x".to_string(), 0),
                ("a".to_string(), 1),
            ]
        );
        assert_eq!(git_line_path("a/x b/y"), "y");
        assert_eq!(git_line_path("a/a b/c b/a b/c"), "a b/c");
        // 沒有結尾的引號、跳脫在最後：不 panic
        let _ = git_line_path("\"a/\\");
        let _ = git_line_path("\"");
        assert_eq!(git_line_path(""), "");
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

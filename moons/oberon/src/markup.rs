//! 交給 agent 的 GitLab 文字 (留言、描述) 去掉不影響內容的標記，減少 agent 讀到的量。
//!
//! review bot 的留言常是 HTML 表格、`<details>`、圖片與 HTML 註解：只留文字。
//! fenced code block 內不動 (程式碼的 `<T>` 不是標記)；只拿掉已知的 HTML 標籤，其他 `<…>` 原樣保留。

/// 只拿掉這些 HTML 標籤 (小寫比對)；`a` 留下連結文字
const TAGS: &[&str] = &[
    "a",
    "abbr",
    "b",
    "blockquote",
    "br",
    "center",
    "code",
    "dd",
    "del",
    "details",
    "div",
    "dl",
    "dt",
    "em",
    "font",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "i",
    "img",
    "ins",
    "kbd",
    "li",
    "ol",
    "p",
    "picture",
    "pre",
    "s",
    "samp",
    "small",
    "source",
    "span",
    "strike",
    "strong",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "tt",
    "u",
    "ul",
];
/// 換成換行的標籤 (區塊)
const BLOCK: &[&str] = &[
    "br", "details", "div", "h1", "h2", "h3", "h4", "h5", "h6", "hr", "li", "p", "pre", "summary", "table", "tr",
];

/// 去掉 HTML 註解、已知的 HTML 標籤與 Markdown 圖片，解開常見的 entity，合併多餘的空行與行尾空白。
pub fn compact(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut fence: Option<&str> = None;
    for line in s.split_inclusive('\n') {
        let t = line.trim_start();
        if let Some(f) = fence {
            out.push_str(line);
            if t.trim_end().starts_with(f) {
                fence = None;
            }
            continue;
        }
        if let Some(f) = ["```", "~~~"].into_iter().find(|f| t.starts_with(f)) {
            fence = Some(f);
            out.push_str(line);
            continue;
        }
        out.push_str(&compact_line(line));
    }
    tidy(&strip_comments(&out))
}

/// HTML 註解 (fenced code block 外；跨行也拿掉)
fn strip_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    let mut fence = false;
    while !rest.is_empty() {
        // 在 code block 內時照抄到 block 結束
        let line_end = rest.find('\n').map_or(rest.len(), |i| i + 1);
        let line = &rest[..line_end];
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = !fence;
        }
        if fence || !line.contains("<!--") {
            out.push_str(line);
            rest = &rest[line_end..];
            continue;
        }
        let start = rest.find("<!--").unwrap();
        out.push_str(&rest[..start]);
        match rest[start + 4..].find("-->") {
            Some(e) => rest = &rest[start + 4 + e + 3..],
            None => rest = "",
        }
    }
    out
}

fn compact_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(i) = rest.find(['<', '!', '&']) {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if let Some((n, tag)) = html_tag(rest) {
            if BLOCK.contains(&tag.as_str()) && !out.ends_with('\n') && !out.is_empty() {
                out.push('\n');
            }
            rest = &rest[n..];
        } else if let Some(n) = md_image(rest) {
            rest = &rest[n..];
        } else if let Some((n, c)) = entity(rest) {
            out.push_str(c);
            rest = &rest[n..];
        } else {
            let c = rest.chars().next().unwrap();
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out.push_str(rest);
    out
}

/// `<tag …>`、`</tag>`、`<tag/>`：已知的標籤回傳 (長度, 小寫名稱)
fn html_tag(s: &str) -> Option<(usize, String)> {
    let b = s.strip_prefix('<')?;
    let b = b.strip_prefix('/').unwrap_or(b);
    let name: String = b.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
    let after = &b[name.len()..];
    if name.is_empty() || !(after.starts_with(['>', ' ', '/', '\t', '\n'])) {
        return None;
    }
    let name = name.to_ascii_lowercase();
    if !TAGS.contains(&name.as_str()) {
        return None;
    }
    // 屬性內的 `>` 在引號中
    let mut quote = None;
    for (i, c) in s.char_indices().skip(1) {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '>') => return Some((i + 1, name)),
            (None, '<') => return None,
            _ => {}
        }
    }
    None
}

/// Markdown 圖片 `![alt](url)`：回傳長度 (badge、截圖對 agent 沒有內容)
fn md_image(s: &str) -> Option<usize> {
    let b = s.strip_prefix("![")?;
    let close = b.find("](")?;
    if b[..close].contains(['\n', '[', ']']) {
        return None;
    }
    let url = &b[close + 2..];
    let end = url.find(')')?;
    if url[..end].contains(['\n', ' ']) && !url[..end].contains('"') {
        return None;
    }
    Some(2 + close + 2 + end + 1)
}

fn entity(s: &str) -> Option<(usize, &'static str)> {
    [
        ("&nbsp;", " "),
        ("&amp;", "&"),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
    ]
    .into_iter()
    .find(|(e, _)| s.starts_with(e))
    .map(|(e, c)| (e.len(), c))
}

/// 行尾空白、只有空白的行與連續的空行 (code block 外最多一行空行)
fn tidy(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut blank = 0;
    let mut fence = false;
    for line in s.lines() {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = !fence;
        }
        let line = if fence { line } else { line.trim_end() };
        if !fence && line.is_empty() {
            blank += 1;
            if blank > 1 || out.is_empty() {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(line);
        out.push('\n');
    }
    while out.ends_with('\n') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::compact;

    #[test]
    fn review_bot_markup_is_reduced_to_text() {
        let s = "## PR Reviewer Guide 🔍\n\n<!-- bot:meta {\"x\":1} -->\n<table><tr><td>\n\n**⏱️ Effort**: 3</td></tr>\n<tr><td><details><summary><strong>Possible bug</strong></summary>\n\nNull &amp; empty <code>id</code> are not handled.\n</details></td></tr></table>\n\n![badge](https://img.example/x.svg)\n<img src=\"https://img.example/y.png\" alt=\"a > b\" width=\"20\">\n\n\n\nSee <a href=\"https://example.test/doc\">the doc</a>.";
        assert_eq!(
            compact(s),
            "## PR Reviewer Guide 🔍\n\n**⏱️ Effort**: 3\n\nPossible bug\n\nNull & empty id are not handled.\n\nSee the doc."
        );
    }

    #[test]
    fn code_and_unknown_tags_are_kept() {
        let s = "Use `Vec<T>` or <Foo>.\n```rust\nlet x: Vec<u8> = <b>; // <!-- not a comment -->\n\n\n```\n3 < 4 and a<b>c</b>";
        assert_eq!(
            compact(s),
            "Use `Vec<T>` or <Foo>.\n```rust\nlet x: Vec<u8> = <b>; // <!-- not a comment -->\n\n\n```\n3 < 4 and ac"
        );
    }

    #[test]
    fn odd_input_does_not_panic_or_lose_text() {
        for s in [
            "<",
            "<b",
            "<!--",
            "<!-- x",
            "![",
            "![a](",
            "&",
            "&am",
            "<a href=\"x>",
            "é<br>ü",
            "a\r\nb",
        ] {
            let _ = compact(s);
        }
        assert_eq!(compact("<!-- open\nrest"), "");
        assert_eq!(compact("a <b"), "a <b");
        assert_eq!(compact("x<br>y"), "x\ny");
        // 一般文字的 HTML 註解外的內容與換行不受影響
        assert_eq!(compact("one\n\ntwo\nthree"), "one\n\ntwo\nthree");
    }
}

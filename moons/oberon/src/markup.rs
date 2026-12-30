//! 交給 agent 的 GitLab 文字 (留言、描述) 去掉不影響內容的標記，減少 agent 讀到的量。
//!
//! review bot 的留言常是 HTML 表格、`<details>`、圖片與 HTML 註解：只留文字。
//! fenced code block 內不動 (程式碼的 `<T>` 不是標記)；只拿掉已知的 HTML 標籤，其他 `<…>` 原樣保留。
//!
//! 內容由任何人寫，而且在 async 執行緒內處理：時間必須隨長度線性。

/// inline code 找結尾的範圍 (bytes)：超過時視為沒有結尾
const MAX_SPAN: usize = 16 * 1024;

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

/// fenced code block 的狀態 (三個 pass 共用)：開頭的字元與長度。規則同 CommonMark：至少三個 `` ` `` 或 `~`；
/// 結尾是同一種字元、至少一樣長、後面只有空白；`` ` `` 的開頭那一行之後不能再有 `` ` `` (那是 inline code)
#[derive(Default)]
struct Fence(Option<(char, usize)>);

impl Fence {
    /// 這一行在 code block 內 (含開頭與結尾那一行) 時回傳 true
    fn feed(&mut self, line: &str) -> bool {
        let t = line.trim_start();
        if self.0.is_none() && !t.starts_with(['`', '~']) {
            return false;
        }
        let t = t.trim_end();
        let run = |c: char| t.chars().take_while(|x| *x == c).count();
        match self.0 {
            Some((c, n)) => {
                if run(c) >= n && t.chars().all(|x| x == c) {
                    self.0 = None;
                }
                true
            }
            None => {
                self.0 = ['`', '~']
                    .into_iter()
                    .map(|c| (c, run(c)))
                    .find(|(c, n)| *n >= 3 && !(*c == '`' && t[*n..].contains('`')));
                self.0.is_some()
            }
        }
    }
}

/// 去掉 HTML 註解與已知的 HTML 標籤，圖片換成標記 ([`crate::images::marker`])，解開常見的 entity，合併多餘的空行與行尾空白。
/// fenced code block 與 inline code (`` `…` ``) 內不動；註解在解開 entity 之前拿掉 (`&lt;!--` 不會變成註解)
pub fn compact(s: &str) -> String {
    walk(s, &mut |_| ())
}

/// [`compact`] 換成標記的每張圖片的網址，依出現的順序 (code block、註解內的不算)
pub fn images(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    walk(s, &mut |url| out.push(url.to_string()));
    out
}

fn walk(s: &str, image: &mut dyn FnMut(&str)) -> String {
    let s = strip_comments(s);
    let mut out = String::with_capacity(s.len());
    let mut fence = Fence::default();
    for line in s.split_inclusive('\n') {
        if fence.feed(line) {
            out.push_str(line);
        } else {
            out.push_str(&compact_line(line, image));
        }
    }
    tidy(&out)
}

/// inline code 的長度：`` ` `` 開頭，到同樣長度的 backtick 為止 (同一行、[`MAX_SPAN`] 內)；沒有結尾時為 None
fn code_span(s: &str) -> Option<usize> {
    let n = s.bytes().take_while(|b| *b == b'`').count();
    if n == 0 {
        return None;
    }
    // 剛好 n 個 backtick 的一段 (每個 byte 只看一次)
    let mut run = 0;
    for (i, b) in s.bytes().enumerate().skip(n).take(MAX_SPAN) {
        if b == b'`' {
            run += 1;
            continue;
        }
        if run == n {
            return Some(i);
        }
        if b == b'\n' {
            return None;
        }
        run = 0;
    }
    (run == n && s.len() - n <= MAX_SPAN).then_some(s.len())
}

/// HTML 註解 (fenced code block 與 inline code 外；跨行也拿掉)。沒有結尾的 `<!--` 原樣保留
fn strip_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut fence = Fence::default();
    let mut rest = s;
    // 目前這一行的長度 (含換行)：同一行有很多註解時不重找
    let mut line_end = 0;
    // `rest` 在行首：只有這時判斷 fence。註解後面的剩餘部分不是行首 (每拿掉一個註解就判斷一次會是 O(n²))
    let mut at_start = true;
    while !rest.is_empty() {
        if line_end == 0 {
            line_end = rest.find('\n').map_or(rest.len(), |i| i + 1);
        }
        let line = &rest[..line_end];
        if (at_start && fence.feed(line)) || !line.contains("<!--") {
            out.push_str(line);
            at_start = true;
            rest = &rest[std::mem::take(&mut line_end)..];
            continue;
        }
        // 這一行：逐段找 inline code 外的 `<!--`
        let mut i = 0;
        let mut cut = None;
        while i < line.len() {
            let r = &line[i..];
            if let Some(n) = code_span(r) {
                i += n;
            } else if r.starts_with("<!--") {
                cut = Some(i);
                break;
            } else if r.starts_with('`') {
                // 沒有結尾的一段整個略過 (同 compact_line)
                i += r.bytes().take_while(|b| *b == b'`').count();
            } else {
                i += r.chars().next().map_or(1, char::len_utf8);
            }
        }
        let Some(start) = cut else {
            out.push_str(line);
            at_start = true;
            rest = &rest[std::mem::take(&mut line_end)..];
            continue;
        };
        match rest[start + 4..].find("-->") {
            Some(e) => {
                out.push_str(&rest[..start]);
                let end = start + 4 + e + 3;
                rest = &rest[end..];
                line_end = line_end.saturating_sub(end);
                at_start = false;
            }
            None => {
                out.push_str(rest);
                rest = "";
            }
        }
    }
    out
}

/// 圖片的標記。連續的外部圖片 (review bot 的 badge) 只留一個
fn put_image(out: &mut String, url: &str, image: &mut dyn FnMut(&str)) {
    image(url);
    let mark = crate::images::marker(url);
    if mark == crate::images::EXTERNAL {
        let end = out.trim_end().len();
        if out[..end].ends_with(&mark) {
            // 一併去掉中間的空白：留著的話，每張都要重看一次
            out.truncate(end);
            return;
        }
    }
    out.push_str(&mark);
}

fn compact_line(line: &str, image: &mut dyn FnMut(&str)) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(i) = rest.find(['<', '!', '&', '`']) {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if let Some(n) = code_span(rest) {
            out.push_str(&rest[..n]);
            rest = &rest[n..];
        } else if rest.starts_with('`') {
            let n = rest.bytes().take_while(|b| *b == b'`').count();
            out.push_str(&rest[..n]);
            rest = &rest[n..];
        } else if let Some((n, tag)) = html_tag(rest) {
            if matches!(tag.as_str(), "td" | "th") && !rest.starts_with("</") {
                // 同一行的下一個儲存格：隔開，否則 `High`、`3` 會變成 `High3`
                out.truncate(out.trim_end_matches(|c: char| c != '\n' && c.is_whitespace()).len());
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push_str(" | ");
                }
            } else if BLOCK.contains(&tag.as_str()) && !out.ends_with('\n') && !out.is_empty() {
                out.push('\n');
            }
            if tag == "img"
                && let Some(url) = src(&rest[..n])
            {
                put_image(&mut out, url, image);
            }
            rest = &rest[n..];
        } else if let Some((n, url)) = md_image(rest) {
            put_image(&mut out, url, image);
            rest = &rest[n..];
            rest = &rest[image_size(rest)..];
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

/// `<img …>` 的 `src`
fn src(tag: &str) -> Option<&str> {
    let mut rest = tag.get(4..)?;
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq].trim_end().rsplit([' ', '\t', '/']).next()?;
        let value = rest[eq + 1..].trim_start();
        let (v, after) = match value.chars().next()? {
            q @ ('"' | '\'') => value[1..].split_once(q)?,
            _ => value.split_at(value.find([' ', '\t', '>']).unwrap_or(value.len())),
        };
        if name.eq_ignore_ascii_case("src") {
            return Some(v.trim());
        }
        rest = after;
    }
    None
}

/// Markdown 圖片 `![alt](url)`：回傳長度與網址
fn md_image(s: &str) -> Option<(usize, &str)> {
    let b = s.strip_prefix("![")?;
    // alt 內不可有這些字元：遇到第一個就停，不掃到行尾
    let close = b.find(['\n', '[', ']'])?;
    let url = b[close..].strip_prefix("](")?;
    // 網址只看到下一個 `![` 為止：大量重複的開頭不會每個都掃到行尾
    let url = &url[..url.find("![").unwrap_or(url.len())];
    let end = url.find(')')?;
    let url = &url[..end];
    if url.contains(['\n', ' ']) && !url.contains('"') {
        return None;
    }
    // `![a](<url> "title")`
    let link = url.trim_start().split([' ', '\t']).next().unwrap_or_default();
    let link = link.trim_start_matches('<').trim_end_matches('>');
    Some((2 + close + 2 + end + 1, link))
}

/// GitLab 接在圖片後的大小 `{width=600 height=400}` 的長度；沒有時為 0
fn image_size(s: &str) -> usize {
    let Some(b) = s.strip_prefix("{width=").or_else(|| s.strip_prefix("{height=")) else {
        return 0;
    };
    let len = b
        .bytes()
        .take(64)
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b' ' | b'=' | b'"' | b'%' | b'.'))
        .count();
    if b[len..].starts_with('}') {
        s.len() - b.len() + len + 1
    } else {
        0
    }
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
    let mut fences = Fence::default();
    for line in s.lines() {
        let fence = fences.feed(line);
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
    use super::{compact, images};

    #[test]
    fn review_bot_markup_is_reduced_to_text() {
        let s = "## PR Reviewer Guide 🔍\n\n<!-- bot:meta {\"x\":1} -->\n<table><tr><td>\n\n**⏱️ Effort**: 3</td></tr>\n<tr><td><details><summary><strong>Possible bug</strong></summary>\n\nNull &amp; empty <code>id</code> are not handled.\n</details></td></tr></table>\n\n![badge](https://img.example/x.svg)\n<img src=\"https://img.example/y.png\" alt=\"a > b\" width=\"20\">\n\n\n\nSee <a href=\"https://example.test/doc\">the doc</a>.";
        assert_eq!(
            compact(s),
            "## PR Reviewer Guide 🔍\n\n**⏱️ Effort**: 3\n\nPossible bug\n\nNull & empty id are not handled.\n\n[external image]\n[external image]\n\nSee the doc."
        );
    }

    #[test]
    fn uploaded_images_become_markers() {
        let a = "0123456789abcdef0123456789abcdef";
        let b = "fedcba9876543210fedcba9876543210";
        let s = format!(
            "Before ![x](/uploads/{a}/login.png){{width=600 height=400}} after\n<img alt=\"src=/no\" SRC='/uploads/{b}/new%20page.png' width=\"3\">\n[![ci](https://ci.example/a.svg) ![cov](https://ci.example/b.svg)](https://ci.example)\n`![x](/uploads/{a}/code.png)`\n```\n![x](/uploads/{a}/block.png)\n```\n<!-- ![x](/uploads/{a}/hidden.png) -->\n![t](</uploads/{a}/t.png> \"title\"){{.cls}}"
        );
        assert_eq!(
            compact(&s),
            format!(
                "Before [image 0123456789ab: login.png] after\n[image fedcba987654: new page.png]\n[[external image]](https://ci.example)\n`![x](/uploads/{a}/code.png)`\n```\n![x](/uploads/{a}/block.png)\n```\n\n[image 0123456789ab: t.png]{{.cls}}"
            )
        );
        assert_eq!(
            images(&s),
            [
                format!("/uploads/{a}/login.png"),
                format!("/uploads/{b}/new%20page.png"),
                "https://ci.example/a.svg".into(),
                "https://ci.example/b.svg".into(),
                format!("/uploads/{a}/t.png"),
            ]
        );
        assert_eq!(compact("<img alt=x>a"), "a");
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
    fn inline_code_and_escaped_markup_are_kept() {
        // inline code 內的標籤、entity、註解不動；entity 寫的註解不是註解；沒有結尾的註解保留後文
        let s = "replace `&amp;` with `&` and drop the `<br>` and ``a `<b>` b``\nkeep &lt;!-- x --&gt; text\nsee `<!-- y -->` <!-- gone --> end\nopen <!-- not closed\nnext line";
        assert_eq!(
            compact(s),
            "replace `&amp;` with `&` and drop the `<br>` and ``a `<b>` b``\nkeep <!-- x --> text\nsee `<!-- y -->`  end\nopen <!-- not closed\nnext line"
        );
        // ``` 的 block 內的 ~~~ 不結束 block
        let s = "```\n~~~\n<!-- in code --> <b>x</b>\n```\n<b>y</b>";
        assert_eq!(compact(s), "```\n~~~\n<!-- in code --> <b>x</b>\n```\ny");
    }

    #[test]
    fn fences_end_only_with_a_matching_line() {
        // 較短的、有 info string 的都不是結尾
        for (open, inner, close) in [
            ("````md", "```\n<div>a</div>\n```", "````"),
            ("```", "```js\n<div>a</div> <!-- b -->", "```"),
            ("```", "<div>a</div>", "`````  "),
            ("~~~~", "~~~\n![x](y)", "~~~~"),
        ] {
            let block = format!("{open}\n{inner}\n{close}");
            assert_eq!(compact(&format!("{block}\n<b>after</b>")), format!("{block}\nafter"));
        }
        // 只有行首的才是開頭：同一行的註解後面、跨行註解結尾後面的不是，之後的註解照樣拿掉
        assert_eq!(compact("a <!-- 1 -->~~~\nb <!-- 2 -->\nc"), "a ~~~\nb\nc");
        assert_eq!(compact("a <!-- 1\n--> ~~~ d\nb <!-- 2 -->\nc"), "a  ~~~ d\nb\nc");
        // 一行內的 ```…``` 是 inline code，不是開頭
        assert_eq!(compact("```<b>```\n<b>x</b>"), "```<b>```\nx");
    }

    #[test]
    fn table_cells_are_separated() {
        let s = "<table><tr><th>Level</th><th>Count</th></tr>\n<tr><td>High</td> <td align=\"right\">3</td></tr>\n<tr><td>a</td><td></td><td>b</td></tr></table>";
        assert_eq!(compact(s), "Level | Count\n\nHigh | 3\n\na | | b");
    }

    /// 任何人都能寫的留言 (GitLab 上限約 100 萬字元)：時間隨長度線性，不會卡住執行緒 (修正前要數十秒到數分鐘)
    #[test]
    fn hostile_input_takes_linear_time() {
        const LEN: usize = 1_000_000;
        let fill = |s: &str| s.repeat(LEN / s.len());
        let runs: String = (1..1400).map(|n| "`".repeat(n) + " ").collect();
        for (name, s) in [
            ("image", fill("![")),
            ("image alt", fill("![a")),
            ("image url", format!("{} )", fill("![a]("))),
            ("image title", format!("{} )", fill("![a](b "))),
            ("code runs", runs.clone()),
            ("code runs and comments", runs + &fill("<!---->")),
            ("comments", fill("<!---->")),
            (
                "comments and spaces",
                fill("<!---->")[..LEN / 2].to_string() + &" ".repeat(LEN / 2),
            ),
            ("cells", format!("x{}", fill("<td>"))),
            ("indented cells", " ".repeat(LEN / 2) + &fill("<td>")[..LEN / 2]),
            ("open tags", fill("<a \"<b '")),
            ("open comments", fill("<!--")),
            // 註解後面以 fence 的字元開頭、行尾是大量空白：每一行只判斷一次 fence
            (
                "tilde after comments",
                fill("~<!---->")[..LEN / 2].to_string() + &" ".repeat(LEN / 2),
            ),
            (
                "code after comments",
                fill("`x`<!---->")[..LEN / 2].to_string() + &" ".repeat(LEN / 2),
            ),
            (
                "tildes and comments",
                "~".repeat(LEN / 2) + &fill("<!---->~")[..LEN / 2],
            ),
            ("multiline comments", fill("<!--\n-->~")),
            ("quoted tags", fill("<a '\"")),
            ("long tag names", fill(&format!("<{}", "a".repeat(1000)))),
            ("fence lines", fill("~~\n")),
            ("entities", fill("&&amp;")),
            ("external images", fill("![](x)")),
            ("external images and spaces", fill("![](x)   ")),
            ("img attributes", format!("<img {}>", fill("a= "))),
            ("img tags", fill("<img src=x>")),
            ("image sizes", fill("![](x){width=")),
            // 每一段 backtick 都看完 MAX_SPAN 才知道沒有結尾 (每個 byte 固定倍數，取四分之一長)
            (
                "unclosed code runs",
                fill(&(1..=185).map(|n| "`".repeat(n) + " ").collect::<String>())[..LEN / 4].to_string() + "<!-- x -->",
            ),
        ] {
            let t = std::time::Instant::now();
            let _ = compact(&s);
            assert!(t.elapsed().as_secs() < 5, "{name}: {:?}", t.elapsed());
        }
        // 圖片與 inline code 照常處理；相鄰的 `![` 不影響後面的圖片
        assert_eq!(compact("![ ![a](b)c"), "![ [external image]c");
        assert_eq!(compact("![a](b \"t\") ![a](b c)"), "[external image] ![a](b c)");
        assert_eq!(compact("`` ` <b> `` <b>x</b> `<i>`"), "`` ` <b> `` x `<i>`");
        assert_eq!(compact("a <!-- 1 --> b <!-- 2\n3 --> c <!-- 4 --> d"), "a  b  c  d");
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
        assert_eq!(compact("<!-- open\nrest"), "<!-- open\nrest");
        assert_eq!(compact("a <b"), "a <b");
        assert_eq!(compact("x<br>y"), "x\ny");
        // 一般文字的 HTML 註解外的內容與換行不受影響
        assert_eq!(compact("one\n\ntwo\nthree"), "one\n\ntwo\nthree");
    }
}

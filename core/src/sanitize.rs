//! agent 請求的留言內容清洗 (白名單式，fail closed)。core 代 agent 發出 GitLab 留言前使用。
//!
//! 留言以 bot 身分經 GitLab API 發出，內容來自可能被 prompt injection 的 agent，因此：
//! - 行首 `/` 一律跳脫：GitLab 會執行 API 建立之留言中的 quick actions (`/merge`、`/approve` …)。
//! - 移除會向外部發出請求的語法：圖片與影音嵌入 (`![…]`)、HTML、PlantUML／Kroki 等由伺服器渲染的區塊。
//! - 跳脫跨專案引用 (`proj#1`、`group/proj!1`、`group&4`、`proj@sha` …)，GitLab 網址去連結化，避免在其他專案留下紀錄。
//!   方括號引用 (`[issue:group/proj/1]`) 的 `:` 換成全形。
//! - 連結的目的地先還原 (反斜線、percent-encoding) 再判斷：含 mention 或跨專案引用時不成為連結 ([`unsafe_dest`])。
//! - @mention 只保留白名單使用者，最多 [`MAX_MENTIONS`] 個；其他 (`@all`、群組、陌生人) 的 `@` 換成全形 `＠`，
//!   不用反引號包 (agent 可控制反引號配對，讓 code span 失效)。名稱連同 `/` 判斷 (`@alice/sub` 是子群組)。
//! - 行內程式碼 (code span) 原樣保留：GitLab 不在其中找 mention、引用與 HTML；配對可能與 GitLab 不同時
//!   (跨行、表格、連結、反斜線跳脫、未配對的反引號、`$`、`[[`) 整段照一般文字清洗 ([`code_spans`])。
//! - 插入的跳脫 `\` 前若是奇數個反斜線，先補一個 (否則 agent 的 `\` 會把它跳脫掉，例如 `\&#64;all`)。
//! - 段落與空行只以空白和 tab 判斷 (與 CommonMark 相同；NBSP 等 Unicode 空白不算空行)。
//! - 移除控制字元、bidi、零寬與其他看不見的字元 (soft hyphen、tag 字元等)；長度上限 [`MAX_BYTES`]。

use crate::mask::{self, Finder};

pub const MAX_BYTES: usize = 64 * 1024;
pub const MAX_MENTIONS: usize = 3;

/// 清洗規則的設定：允許的 mention、GitLab host 與可關閉的規則。
#[derive(Debug, Clone, Default)]
pub struct Policy {
    /// 可 @ 的 username (白名單使用者，小寫比對)
    pub mentions: Vec<String>,
    /// 設定的 GitLab host (網址中出現時去連結化)
    pub gitlab_host: String,
    /// 關閉的規則 (`gitlab.comment_filters`；預設都不關)
    pub off: Relaxed,
    /// GitHub：由顯示後的文字找引用，反斜線跳脫擋不住 (`owner/repo\#1` 仍會在那個 repo 留下紀錄)，符號一律換成全形
    pub fullwidth_refs: bool,
}

/// 關閉的清洗規則 (`gitlab.comment_filters`)。quick action、秘密、看不見的字元與圍欄結構不受影響
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Relaxed {
    /// 不跳脫跨專案引用
    pub refs: bool,
    /// 不把 GitLab 網址去連結化
    pub links: bool,
    /// mention 不限信任名單 (`@all`、`@here` 與子群組仍跳脫，最多 [`MAX_MENTIONS`] 個)
    pub mention_users: bool,
    /// mention 完全不限
    pub mention_any: bool,
    /// 保留圖片與影音嵌入、HTML、圍欄的 info string (PlantUML 等)
    pub embeds: bool,
}

impl Policy {
    /// 依設定組成：`kind` 的觸發者與信任的使用者 (可以 @ 的人)、`gitlab.url` 的 host、`gitlab.comment_filters`
    pub fn for_gitlab(cfg: &crate::config::GitlabConfig, kind: &str) -> Self {
        let f = &cfg.comment_filters;
        Self {
            mentions: cfg
                .content_trusted(kind)
                .iter()
                .map(|a| a.to_ascii_lowercase())
                .collect(),
            gitlab_host: crate::config::gitlab_host(&cfg.url).unwrap_or_default().to_string(),
            off: Relaxed {
                refs: !f.refs,
                links: !f.links,
                mention_users: f.mentions == "users",
                mention_any: f.mentions == "any",
                embeds: !f.embeds,
            },
            fullwidth_refs: false,
        }
    }

    /// 送到 GitHub 的文字：不能 @ 任何人，其他規則全開
    pub fn for_github() -> Self {
        Self {
            gitlab_host: "github.com".into(),
            fullwidth_refs: true,
            ..Self::default()
        }
    }
}

/// 標準 base64 (含 padding)：比對以 base64 編碼夾帶的秘密。
pub fn base64(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// 會改變顯示或隱藏內容的字元 (保留換行與 tab)。
pub fn is_unsafe(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
        || uran_web_proto::text::is_invisible(c)
        // 補充 variation selector (CJK 異體字用)：連續出現可夾帶看不見的文字 (emoji smuggling)
        || matches!(c, '\u{E0100}'..='\u{E01EF}')
        || matches!(
            c,
            '\u{061C}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FEFF}'
                | '\u{FFF9}'..='\u{FFFB}'
        )
}

/// 輸出到終端機或寫進 log 的一行：控制字元、bidi、零寬字元與換行換成 `?` (內容可能來自 agent、衛星或他人)。
pub fn terminal_safe(s: &str) -> String {
    s.chars()
        .map(|c| if is_unsafe(c) || c == '\n' || c == '\t' { '?' } else { c })
        .collect()
}

/// 引用別人寫的文字：每一行加上 `> `，內容不能假裝成前後的文字
pub(crate) fn quoted(s: &str) -> String {
    if s.trim().is_empty() {
        return "> (nothing)".into();
    }
    // 每一種換行都算：只用 `\n` 分行時，`\r` 之後的內容看起來不在引用裡
    let breaks = ['\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}'];
    let lines = s.trim_end().replace("\r\n", "\n");
    lines
        .split(breaks)
        .map(|l| format!("> {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// 串流版的清除：把 `r` 複製到 `w`，[`is_unsafe`] 的字元與無效 UTF-8 換成 `?` (保留換行與 tab)。
/// 多 byte 字元跨讀取邊界時保留到下一次 (不會把正常的中文切成 `?`)。
pub fn copy_terminal_safe<R: std::io::Read, W: std::io::Write>(mut r: R, mut w: W) -> std::io::Result<()> {
    let mut buf = vec![0u8; 8192];
    let mut carry = 0;
    loop {
        let n = match r.read(&mut buf[carry..]) {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let end = carry + n;
        let mut out = String::with_capacity(end);
        let mut rest = &buf[..end];
        carry = 0;
        while !rest.is_empty() {
            match std::str::from_utf8(rest) {
                Ok(s) => {
                    push_safe(&mut out, s);
                    rest = &[];
                }
                Err(e) => {
                    let (ok, bad) = rest.split_at(e.valid_up_to());
                    push_safe(&mut out, std::str::from_utf8(ok).unwrap_or_default());
                    match e.error_len() {
                        Some(len) => {
                            out.push('?');
                            rest = &bad[len..];
                        }
                        // 不完整的結尾：EOF 時換成 `?`，否則留到下一次
                        None if n == 0 => {
                            out.push('?');
                            rest = &[];
                        }
                        None => {
                            carry = bad.len();
                            let start = end - carry;
                            buf.copy_within(start..end, 0);
                            rest = &[];
                        }
                    }
                }
            }
        }
        w.write_all(out.as_bytes())?;
        w.flush()?;
        if n == 0 {
            return Ok(());
        }
    }
}

fn push_safe(out: &mut String, s: &str) {
    out.extend(s.chars().map(|c| if is_unsafe(c) { '?' } else { c }));
}

fn truncate(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// GitLab 判斷 mention 與引用邊界用的 `\w` (ASCII 英數與 `_`)。
fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn is_name_char(c: char) -> bool {
    is_word(c) || matches!(c, '.' | '-')
}

/// 專案路徑字元：引用符號前接這些字元時，可能是其他專案的引用。
fn is_path_char(c: char) -> bool {
    is_word(c) || matches!(c, '.' | '-' | '/')
}

/// `b[i]` 起的一個字元：去掉反斜線跳脫，再解 percent-encoding (含重複編碼 `%252E`)。回傳 (byte, 用掉的長度)
fn decode_unit(b: &[u8], start: usize) -> Option<(u8, usize)> {
    let mut i = start;
    if b.get(i) == Some(&b'\\') && b.get(i + 1).is_some_and(u8::is_ascii_punctuation) {
        i += 1;
    }
    if b.get(i) == Some(&b'%') {
        let mut k = i + 1;
        while b[k..].starts_with(b"25") && hex_pair(b, k + 2).is_some() {
            k += 2;
        }
        if let Some(v) = hex_pair(b, k) {
            return Some((v, k + 2 - start));
        }
    }
    Some((*b.get(i)?, i + 1 - start))
}

fn hex_pair(b: &[u8], i: usize) -> Option<u8> {
    let hex = |k: usize| (*b.get(k)? as char).to_digit(16);
    Some((hex(i)? * 16 + hex(i + 1)?) as u8)
}

/// `line` 中的 GitLab host (不分大小寫)：(開始, 結束, 是否經過編碼)。GitLab 比對前會還原反斜線跳脫與 percent-encoding
/// (`gitlab\.example.com`、`gitlab%2Eexample.com`)，所以還原後相同的都算
fn find_hosts(line: &str, host: &str) -> Vec<(usize, usize, bool)> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() && !host.is_empty() {
        let end = host.bytes().try_fold(i, |at, want| {
            let (got, n) = decode_unit(b, at)?;
            got.eq_ignore_ascii_case(&want).then_some(at + n)
        });
        match end {
            Some(end) => {
                out.push((i, end, end - i != host.len()));
                i = end;
            }
            None => i += 1,
        }
    }
    out
}

/// 去連結化的 host：`gitlab.example.com` → `gitlab[.]example[.]com`；經過編碼的換成還原後的文字
fn defanged(found: &str, host: &str, encoded: bool) -> String {
    if encoded { host } else { found }.replace('.', "[.]")
}

/// GitLab host 去連結化 ([`find_hosts`])
fn defang_host(line: &str, host: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut last = 0;
    for (idx, end, encoded) in find_hosts(line, host) {
        out.push_str(&line[last..idx]);
        out.push_str(&defanged(&line[idx..end], host, encoded));
        last = end;
    }
    out.push_str(&line[last..]);
    out
}

/// GitLab 網址中不會成為引用的種類 (`/-/<種類>/`)：只有這些在 `links` 關閉、`refs` 開著時保留連結
const NON_REF_PATHS: [&str; 7] = ["blob", "tree", "raw", "pipelines", "jobs", "tags", "branches"];

/// 只把會成為引用的 GitLab 網址去連結化：網址 (到空白、`)`、`>`、`]` 為止) 不含 `/-/<NON_REF_PATHS>/` 的都算
fn defang_refs_only(line: &str, host: &str) -> String {
    let lower = line.to_ascii_lowercase();
    let mut out = String::with_capacity(line.len());
    let mut last = 0;
    for (idx, host_end, encoded) in find_hosts(line, host) {
        let end = lower[host_end..]
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | '>' | ']' | '"' | '\''))
            .map_or(lower.len(), |n| host_end + n);
        let rest = &lower[host_end..end];
        let safe = !encoded
            && rest
                .find("/-/")
                .map(|p| &rest[p + 3..])
                .is_some_and(|k| NON_REF_PATHS.iter().any(|n| k.starts_with(&format!("{n}/"))))
            && rest.matches("/-/").count() == 1
            && !rest.contains("..")
            && !rest.contains(['#', '!', '&', '%', '~', '$', '@', '?', '\\']);
        out.push_str(&line[last..idx]);
        if safe {
            out.push_str(&line[idx..host_end]);
        } else {
            out.push_str(&defanged(&line[idx..host_end], host, encoded));
        }
        last = host_end;
    }
    out.push_str(&line[last..]);
    out
}

/// 一般段落 (非程式碼區塊) 的一行。`spans`：這一行的行內程式碼 (byte 範圍，含反引號，見 [`code_spans`])，原樣輸出。
fn sanitize_text_line(line: &str, spans: &[(usize, usize)], policy: &Policy, mentions: &mut usize) -> String {
    let mut out = String::with_capacity(line.len() + 8);
    // quick action：行首 (含前置空白) 的 `/` (行內程式碼以反引號開頭，不會在這裡)
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    let mut pos = if trimmed.starts_with('/') {
        out.push_str(&line[..indent]);
        out.push_str("\\/");
        indent + 1
    } else {
        0
    };
    for &(start, end) in spans {
        if start < pos {
            continue;
        }
        out.push_str(&sanitize_inline(&line[pos..start], policy, mentions));
        out.push_str(&line[start..end]);
        pos = end;
    }
    out.push_str(&sanitize_inline(&line[pos..], policy, mentions));
    out
}

/// 插入跳脫的 `c`：`out` 結尾是奇數個反斜線時先補一個，避免 agent 的 `\` 跳脫掉插入的 `\`
/// (`\&#64;all` → `\\&#64;all` 會顯示為 `\@all`，成為 mention)。
fn push_escaped(out: &mut String, c: char) {
    if out.chars().rev().take_while(|x| *x == '\\').count() % 2 == 1 {
        out.push('\\');
    }
    out.push('\\');
    out.push(c);
}

/// mention 的名稱從 `chars[k]` 開始：`\w`，或反斜線跳脫的標點 (`@\_x` 顯示為 `@_x`)。
fn mention_start(chars: &[char], k: usize) -> bool {
    chars.get(k).is_some_and(|c| is_word(*c))
        || chars.get(k) == Some(&'\\') && chars.get(k + 1).is_some_and(char::is_ascii_punctuation)
}

/// 連結目的地的長度上限 (字元)：超過的相對連結不逐字判斷，直接當成不安全
const MAX_DEST: usize = 1024;

/// `chars[from..]` (`](` 或 `]:` 之後) 的連結目的地是否不可保留連結。目的地在下一行 (CommonMark 允許) 時看不到內容，也不保留
fn unsafe_dest_at(chars: &[char], from: usize, inline: bool, policy: &Policy) -> bool {
    let rest = &chars[from..];
    let Some(skip) = rest.iter().position(|c| !matches!(c, ' ' | '\t')) else {
        return true;
    };
    let rest = &rest[skip..];
    if external_url(rest) {
        return false;
    }
    let angle = rest[0] == '<';
    let mut depth = 0;
    let mut end = 0;
    while let Some(&c) = rest.get(end) {
        match c {
            '\\' if rest.get(end + 1).is_some_and(char::is_ascii_punctuation) => end += 1,
            '>' if angle => break,
            ' ' | '\t' if !angle => break,
            '(' if inline && !angle => depth += 1,
            ')' if inline && !angle && depth == 0 => break,
            ')' if inline && !angle => depth -= 1,
            _ => {}
        }
        end += 1;
        if end > MAX_DEST {
            return true;
        }
    }
    unsafe_dest(&rest[..end.min(rest.len())].iter().collect::<String>(), policy)
}

/// wikilink (`[[…]]`，`chars[from..]` 為 `[[` 之後) 的目的地是否不可保留連結：`|` 的哪一邊是目的地依設定而定，整段一起判斷
fn unsafe_wikilink(chars: &[char], from: usize, policy: &Policy) -> bool {
    let rest = &chars[from..];
    match rest.windows(2).take(MAX_DEST).position(|w| w == [']', ']']) {
        Some(end) => rest[..end]
            .split(|c| *c == '|')
            .any(|part| !external_url(part) && unsafe_dest(&part.iter().collect::<String>(), policy)),
        // 沒有結尾的不是連結；太長的不逐字判斷
        None => rest.len() > MAX_DEST,
    }
}

/// 以 `http://`、`https://`、`mailto:` 開頭：GitLab 的引用只從網址開頭比對，不會是 mention 或 `proj#1`
/// (GitLab 自己的網址由 [`defang_host`] 處理)
fn external_url(dest: &[char]) -> bool {
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|p| dest.len() >= p.len() && p.chars().zip(dest).all(|(a, b)| a == b.to_ascii_lowercase()))
}

/// 連結的目的地還原後是否含 mention 或跨專案引用。GitLab 對連結的 href 也比對引用，而 href 是 CommonMark 還原反斜線、
/// GitLab 再解 percent-encoding 之後的內容，因此逐層解碼判斷，在目的地中插入 `\` 沒有作用。
/// HTML entity 不必解碼：[`sanitize_inline`] 會跳脫 `&`
fn unsafe_dest(raw: &str, policy: &Policy) -> bool {
    let mut s = String::with_capacity(raw.len());
    let mut it = raw.chars().peekable();
    while let Some(c) = it.next() {
        match it.next_if(|n| c == '\\' && n.is_ascii_punctuation()) {
            Some(n) => s.push(n),
            None => s.push(c),
        }
    }
    for round in 0..4 {
        // 沒有編碼的 mention 由 `sanitize_inline` 處理 (信任名單與上限)
        if dest_has_ref(&s, s != raw, round == 0, policy) {
            return true;
        }
        let next = percent_decode(&s);
        if next == s {
            return false;
        }
        s = next;
    }
    true
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match hex_pair(b, i + 1).filter(|_| b[i] == b'%') {
            Some(v) => {
                out.push(v);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `mention`：也找 mention；`encoded`：`%XX` 是 percent-encoding，不是 milestone。
/// `# ! & $` 後面要是數字 (頁內錨點 `a.md#install`、query 的 `&b=2` 不是引用)
fn dest_has_ref(s: &str, mention: bool, encoded: bool, policy: &Policy) -> bool {
    let chars: Vec<char> = s.chars().collect();
    (0..chars.len()).any(|i| {
        let prev = i.checked_sub(1).map(|p| chars[p]);
        let next = chars.get(i + 1).copied();
        let is_ref = match chars[i] {
            '#' | '!' | '&' | '$' => next.is_some_and(|n| n.is_ascii_digit()),
            '%' if encoded && chars[i + 1..].iter().take(2).filter(|c| c.is_ascii_hexdigit()).count() == 2 => false,
            c @ ('%' | '~' | '@') => next.is_some_and(|n| ref_name_start(c, n)),
            _ => false,
        };
        !policy.off.refs && (is_ref && prev.is_some_and(is_path_char) || bracket_ref(&chars, i).is_some())
            || mention
                && !policy.off.mention_any
                && chars[i] == '@'
                && !prev.is_some_and(is_word)
                && mention_start(&chars, i + 1)
    })
}

/// 引用符號 `c` 之後可以是名稱的開頭；label 與 milestone 可用引號或標點開頭
fn ref_name_start(c: char, n: char) -> bool {
    is_word(n) || matches!(c, '~' | '%') && matches!(n, '"' | '-' | '?' | '.' | '&')
}

/// 方括號的跨專案引用 (`[issue:group/proj/12]`、`[vulnerability:…]`)：`chars[i]` 是 `[` 時回傳 `:` 的位置。
/// 名稱中的反斜線跳脫在 GitLab 比對前已還原；`[https://…]` 是網址，不算
fn bracket_ref(chars: &[char], i: usize) -> Option<usize> {
    if chars[i] != '[' {
        return None;
    }
    let kind = |c: &char| c.is_ascii_alphabetic() || matches!(c, '_' | '-' | '\\');
    let colon = i + 1 + chars[i + 1..].iter().take(64).position(|c| !kind(c))?;
    if chars[colon] != ':' || colon == i + 1 || chars[colon + 1..].starts_with(&['/', '/']) {
        return None;
    }
    let mut slash = false;
    for c in chars[colon + 1..].iter().take(MAX_DEST) {
        match c {
            ']' => return slash.then_some(colon),
            '/' => slash = true,
            c if c.is_whitespace() => return None,
            _ => {}
        }
    }
    None
}

/// `chars[at]` 是 mention 的 `@`：回傳 (是否保留, 名稱結尾的位置)；`used` 是已保留的 mention 數
fn mention_at(chars: &[char], at: usize, policy: &Policy, used: usize) -> (bool, usize) {
    let mut j = at + 1;
    loop {
        match chars.get(j) {
            Some(&n) if is_name_char(n) || n == '/' => j += 1,
            Some('\\') if chars.get(j + 1).is_some_and(char::is_ascii_punctuation) => j += 2,
            _ => break,
        }
    }
    let mut end = j;
    while end > at + 1 && chars[end - 1] == '.' {
        end -= 1;
    }
    let name: String = chars[at + 1..end].iter().collect();
    let plain = !name.contains(['/', '\\']);
    let allowed = if policy.off.mention_any {
        true
    } else if policy.off.mention_users {
        plain && !["all", "here"].iter().any(|x| x.eq_ignore_ascii_case(&name)) && used < MAX_MENTIONS
    } else {
        plain && policy.mentions.iter().any(|m| m.eq_ignore_ascii_case(&name)) && used < MAX_MENTIONS
    };
    (allowed, end)
}

/// GitLab 網址去連結化，依 `links`、`refs` 的設定。
/// 去連結化關閉、跨專案引用仍開：MR、Issue 等的完整網址 GitLab 也當成引用 (會在該專案留下紀錄)，仍去連結化；
/// 只有檔案、目錄、pipeline 等不是引用的網址保留
fn defang(text: &str, policy: &Policy) -> String {
    match (policy.off.links, policy.off.refs) {
        (true, true) => text.to_string(),
        (true, false) => defang_refs_only(text, &policy.gitlab_host),
        (false, _) => defang_host(text, &policy.gitlab_host),
    }
}

/// 清洗 agent 寫的 MR 標題 (一行)。GitLab 對標題不解析 markdown 與 HTML，但照樣找 mention、引用與網址，
/// 標題也會進 merge、squash 的 commit 訊息：反引號與反斜線不能保護，所以不保留 code span，
/// 也不插入 `\`、`&lt;` (會原樣顯示)，不允許的 mention 與跨專案引用的符號換成全形。規則的開關同 [`Policy`]。
/// 行首的 `/指令` 同樣換成全形 (標題被貼進留言或描述時不會執行)
pub fn sanitize_title(input: &str, policy: &Policy) -> String {
    let line: String = input
        .chars()
        .filter(|c| !is_unsafe(*c))
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect();
    let chars: Vec<char> = defang(line.trim(), policy).chars().collect();
    let mut out = String::with_capacity(line.len() + 8);
    let mut colon = None;
    let mut mentions = 0;
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        let prev = i.checked_sub(1).map(|p| chars[p]);
        if c == '[' && !policy.off.refs {
            colon = bracket_ref(&chars, i).or(colon);
        }
        match c {
            '/' if i == 0 && may_be_quick_action(line.trim()) => out.push('／'),
            ':' if colon == Some(i) => out.push('：'),
            '@' if !prev.is_some_and(is_word) && mention_start(&chars, i + 1) => {
                let (allowed, end) = mention_at(&chars, i, policy, mentions);
                mentions += usize::from(allowed);
                out.push(if allowed { '@' } else { '＠' });
                out.extend(&chars[i + 1..end]);
                i = end;
                continue;
            }
            _ if !policy.off.refs && prev.is_some_and(is_path_char) && title_ref(&chars, i) => {
                out.push(fullwidth(c));
            }
            _ => out.push(c),
        }
        i += 1;
    }
    out
}

/// ASCII 標點 (`! # $ % & @ ~` 等) 的全形
fn fullwidth(c: char) -> char {
    char::from_u32(c as u32 + 0xFEE0).unwrap_or('?')
}

/// `chars[i]` 起的引用 (前面緊鄰專案路徑時是跨專案引用)。標題換掉的字元看得見，所以只算 GitLab 認得的形狀：
/// `# ! & $` 接數字、`%`、`~` 接名稱、`@` 接 7 個以上 hex (commit)；`axum@0.8`、`R&D` 不動
fn title_ref(chars: &[char], i: usize) -> bool {
    let rest = &chars[i + 1..];
    match chars[i] {
        '#' | '!' | '&' | '$' => rest.first().is_some_and(char::is_ascii_digit),
        c @ ('%' | '~') => rest.first().is_some_and(|n| ref_name_start(c, *n)),
        '@' => rest.iter().take_while(|c| c.is_ascii_hexdigit()).count() >= 7,
        _ => false,
    }
}

/// 行內程式碼以外的文字。
fn sanitize_inline(text: &str, policy: &Policy, mentions: &mut usize) -> String {
    let off = policy.off;
    // HTML 只在其他規則都關閉時保留：HTML 區塊與標籤會改變 GitLab 的區塊與 code span 切分，
    // 讓這裡當成程式碼原樣保留的文字在 GitLab 成為一般文字 (繞過 mention、引用、去連結化)
    let raw_html = off.embeds && off.refs && off.links && off.mention_any;
    let text = defang(text, policy);
    let mut out = String::with_capacity(text.len() + 8);
    let chars: Vec<char> = text.chars().collect();
    // 方括號引用的 `:`：換成全形 (反斜線跳脫顯示時還原，GitLab 仍會比對到)
    let mut colon = None;
    // 引用與 mention 都不清洗時不必檢查連結的目的地
    let dests = !(off.refs && off.mention_any);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let prev = i.checked_sub(1).map(|p| chars[p]);
        if c == '[' && !off.refs {
            colon = bracket_ref(&chars, i).or(colon);
        }
        match c {
            // 連結 (`](…)`、`]: …`) 的目的地含 mention 或引用：跳脫 `(`、`:` 使它不成為連結，其後照一般文字清洗
            ']' if dests
                && matches!(chars.get(i + 1), Some('(' | ':'))
                && unsafe_dest_at(&chars, i + 2, chars[i + 1] == '(', policy) =>
            {
                out.extend([']', '\\', chars[i + 1]]);
                i += 2;
                continue;
            }
            // wikilink 同上
            '[' if dests && chars.get(i + 1) == Some(&'[') && unsafe_wikilink(&chars, i + 2, policy) => {
                out.push_str("[\\[");
                colon = bracket_ref(&chars, i + 1).filter(|_| !off.refs).or(colon);
                i += 2;
                continue;
            }
            ':' if colon == Some(i) => out.push('：'),
            // HTML：所有標籤失效
            '<' if !raw_html => out.push_str("&lt;"),
            // 圖片與影音嵌入：`![` → `!\[`
            '!' if !off.embeds && chars.get(i + 1) == Some(&'[') => out.push_str("!\\"),
            // @mention：前一個字元不是 `\w` 時 GitLab 視為 mention。名稱連同 `/` (`@group/sub` 是子群組) 與
            // 反斜線跳脫 (`@alice\/sub`、`@alice\_x` 顯示時去掉反斜線) 一起取，結尾的 `.` 不屬於名稱；
            // 只有整個名稱等於白名單使用者時才保留 (fail closed)
            '@' if !prev.is_some_and(is_word) && mention_start(&chars, i + 1) => {
                let (allowed, end) = mention_at(&chars, i, policy, *mentions);
                if allowed {
                    *mentions += 1;
                    out.push('@');
                } else {
                    out.push('＠');
                }
                out.extend(&chars[i + 1..end]);
                i = end;
                continue;
            }
            // GitHub：`#12` 只在行首、空白與這幾個標點之後保留 (同一個 repo 的引用)，其他可能在顯示後接上前面的
            // 路徑 (`owner/repo\#12`)
            '#' if policy.fullwidth_refs
                && !off.refs
                && chars.get(i + 1).is_some_and(char::is_ascii_digit)
                && !prev.is_none_or(|p| p.is_whitespace() || "([,:;、，：；（「".contains(p)) =>
            {
                out.push('＃');
            }
            // 跨專案引用：前面緊鄰專案路徑字元的 `# ! & % ~ $ @` (`proj#1`、`group&4`、`proj@sha`、`proj~5` …)；
            // label 與 milestone 可用引號 (`proj~"a b"`、`proj%"v 1"`)
            '#' | '!' | '&' | '%' | '~' | '$' | '@'
                if !off.refs
                    && prev.is_some_and(is_path_char)
                    && chars.get(i + 1).is_some_and(|n| ref_name_start(c, *n)) =>
            {
                if policy.fullwidth_refs {
                    out.push(fullwidth(c));
                } else {
                    push_escaped(&mut out, c);
                }
            }
            // HTML entity (`&#64;`、`&#x40;`、`&commat;`)：GitLab 先解碼再找 mention 與引用，一律跳脫 `&`
            // (引用、mention、去連結化都關閉時不必跳脫)
            '&' if !(off.refs && off.mention_any && off.links)
                && chars.get(i + 1).is_some_and(|n| *n == '#' || n.is_ascii_alphabetic()) =>
            {
                push_escaped(&mut out, '&')
            }
            _ => out.push(c),
        }
        i += 1;
    }
    out
}

/// 一個段落 (連續的非空行，圍欄外) 中 GitLab 會顯示為行內程式碼 (code span) 的範圍：每行一組
/// (開始, 結束) byte 位置 (含反引號)。GitLab 不在 code span 內找 mention、引用與 HTML，所以原樣保留
/// (`Vec<u8>`、`&mut self`、`@Override` 才會正確顯示)。
///
/// 配對與 CommonMark 相同：長度 n 的反引號串與其後第一個長度同為 n 的配對，沒有就是一般字元。
/// 無法確定 GitLab 的配對與這裡相同時整段都不保留 (照一般文字清洗，fail closed)：
/// - 有 `` \` ``：反斜線跳脫的反引號
/// - 有 `](`、`][`、`]:`：連結的網址、title 與 reference 不經行內解析，會吃掉其中的反引號
/// - 配對跨行 (段落的切分可能與 GitLab 不同，例如清單項目)，或含 `|` (表格先切儲存格再解析)
/// - 有沒有配對的反引號串 (cmark 的快取使其後同長度的配對不被辨識)
/// - 有 `[[`：wikilink 的連結文字可能吃掉反引號
/// - 有 `$`：行內數學 (`$…$`) 與數學區塊會吞掉其中的反引號，GitLab 的配對可能不同 (`` `$HOME` `` 也因此照一般文字清洗)
fn code_spans(lines: &[&str]) -> Vec<Vec<(usize, usize)>> {
    let mut spans = vec![Vec::new(); lines.len()];
    let text = lines.join("\n");
    if ["\\`", "](", "][", "]:", "[["].iter().any(|p| text.contains(p)) || text.contains('$') {
        return spans;
    }
    // 反引號串 (位置, 長度) 與其後第一個同長度的串
    let b = text.as_bytes();
    let mut runs = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'`' {
            let n = b[i..].iter().take_while(|x| **x == b'`').count();
            runs.push((i, n));
            i += n;
        } else {
            i += 1;
        }
    }
    let mut next = vec![None; runs.len()];
    let mut last: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    for k in (0..runs.len()).rev() {
        next[k] = last.insert(runs[k].1, k);
    }
    let mut starts = Vec::with_capacity(lines.len());
    let mut at = 0;
    for l in lines {
        starts.push(at);
        at += l.len() + 1;
    }
    let mut k = 0;
    while k < runs.len() {
        // 沒有配對的反引號串：GitLab (cmark、comrak) 掃過它之後，可能不再辨識其後同長度的 code span
        let Some(m) = next[k] else {
            return vec![Vec::new(); lines.len()];
        };
        let (open, n) = runs[k];
        let close = runs[m].0;
        if text[open + n..close].contains(['\n', '|']) {
            return vec![Vec::new(); lines.len()];
        }
        let line = starts.partition_point(|s| *s <= open) - 1;
        spans[line].push((open - starts[line], close + n - starts[line]));
        k = m + 1;
    }
    spans
}

/// 程式碼區塊的圍欄：回傳 (圍欄字元, 長度)。縮排只接受 0–3 個空白：tab 會到第 4 欄以後 (縮排程式碼，不是圍欄)
fn fence(line: &str) -> Option<(char, usize)> {
    let t = line.trim_start_matches(' ');
    if line.len() - t.len() > 3 {
        return None;
    }
    fence_at(t)
}

/// 容器內的圍欄。
#[derive(Debug, PartialEq)]
struct ContainerFence<'a> {
    /// 容器前綴的 byte 長度
    prefix: usize,
    /// 前綴可以原樣輸出 (只有空白、容器符號與只含英數、`_`、`-` 的 footnote label)；否則前綴照一般文字清洗
    raw: bool,
    c: char,
    n: usize,
    info: &'a str,
}

/// 容器 (blockquote、清單項目、任意縮排) 內的圍欄。
///
/// 前綴為空白 (含 tab)、`>`、清單符號 (`-`、`*`、`+`、`1.`、`1)`)、description list (`:`)、footnote 定義 (`[^label]:`) 的任意組合，不判斷縮排是否足以成為
/// 清單的延續或縮排程式碼：拿不準時當成圍欄 (fail closed)，info string 照圍欄規則處理。
fn container_fence(line: &str) -> Option<ContainerFence<'_>> {
    // 其他 label 的 footnote：各引擎的 label 規則不同 (comrak 到第一個 `]`、cmark-gfm 可含 `\]`)，
    // 任何一個 `]:` 之後都可能是 label 的結尾，逐一當成起點 (前綴照一般文字清洗)。
    // 每個位置只走過一次 (線性時間，不遞迴)：掃描只取決於位置 (沒有其他狀態)，走過的位置之後不會找到圍欄，可直接停止。
    // 起點由前往後，找到的是最前面的圍欄 (之後都是 info string)
    let ends: Vec<usize> = line.match_indices("]:").map(|(k, _)| k + 2).collect();
    let mut queue = std::collections::BTreeSet::from([0]);
    let mut seen = vec![false; line.len() + 1];
    let mut pushed = ends.len();
    let b = line.as_bytes();
    while let Some(start) = queue.pop_first() {
        let mut i = start;
        let mut loose = false;
        loop {
            if i != start && seen[i] {
                break;
            }
            seen[i] = true;
            match b.get(i) {
                Some(b' ' | b'\t' | b'>' | b'-' | b'*' | b'+' | b':') => i += 1,
                // footnote 定義 (`[^1]: `) 也是容器，同一行可以開圍欄
                Some(b'[') => match footnote_label(&line[i..]) {
                    Some(e) => i += e,
                    None if line[i..].starts_with("[^") => {
                        loose = true;
                        break;
                    }
                    None => break,
                },
                Some(c) if c.is_ascii_digit() => {
                    let n = b[i..].iter().take_while(|x| x.is_ascii_digit()).count();
                    if n <= 9 && matches!(b.get(i + n), Some(b'.' | b')')) {
                        i += n + 1;
                    } else {
                        break;
                    }
                }
                _ => {
                    if let Some((c, n)) = fence_at(&line[i..]) {
                        let info = line[i + n * c.len_utf8()..].trim();
                        return Some(ContainerFence {
                            prefix: i,
                            raw: start == 0,
                            c,
                            n,
                            info,
                        });
                    }
                    break;
                }
            }
        }
        if loose {
            while pushed > 0 && ends[pushed - 1] > i {
                pushed -= 1;
                if !seen[ends[pushed]] {
                    queue.insert(ends[pushed]);
                }
            }
        }
    }
    None
}

/// `s` 開頭的圍欄 (字元, 長度)：3 個以上的反引號或 `~`；反引號圍欄的 info string 不可含反引號 (CommonMark：那是行內程式碼，不是圍欄)
fn fence_at(s: &str) -> Option<(char, usize)> {
    let c = s.chars().next()?;
    if c != '`' && c != '~' {
        return None;
    }
    let n = s.chars().take_while(|x| *x == c).count();
    if c == '`' && s[n..].contains('`') {
        return None;
    }
    (n >= 3).then_some((c, n))
}

/// 可以原樣輸出的 footnote 定義開頭 `[^label]:` 的 byte 長度：label 只含英數、`_`、`-` (不可夾帶 mention、HTML 或圖片)。
/// 其他 label 仍是 footnote 定義，由 [`container_fence`] 照一般文字清洗前綴
fn footnote_label(s: &str) -> Option<usize> {
    let rest = s.strip_prefix("[^")?;
    let n = rest
        .bytes()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        .count();
    (n > 0 && rest[n..].starts_with("]:")).then_some(n + 4)
}

/// `suggestion` 或 `suggestion:-N+M` (N、M 最多 3 位數字)。
fn is_suggestion(info: &str) -> bool {
    let Some(rest) = info.strip_prefix("suggestion") else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let Some((a, b)) = rest.strip_prefix(":-").and_then(|r| r.split_once('+')) else {
        return false;
    };
    let digits = |s: &str| (1..=3).contains(&s.len()) && s.bytes().all(|x| x.is_ascii_digit());
    digits(a) && digits(b)
}

/// 清單項目 (`-`、`*`、`+`、`1.`、`1)` 後接空白或行尾)、blockquote (`>`)、footnote 定義 (`[^` 開頭且含 `]:`，任何 label) 或 description list (`: `) 的開頭 (前面可有任意空白)
fn starts_container(line: &str) -> bool {
    let t = line.trim_start_matches([' ', '\t']);
    let b = t.as_bytes();
    let marker = match b.first() {
        Some(b'>') => return true,
        // footnote 定義：各引擎的 label 規則不同，寧可多當成容器
        Some(b'[') => return t.starts_with("[^") && t.contains("]:"),
        // description list 的定義 (`: `)：GitLab 是否支援不確定，當成容器 (fail closed)
        Some(b'-' | b'*' | b'+' | b':') => 1,
        Some(c) if c.is_ascii_digit() => {
            let n = b.iter().take_while(|x| x.is_ascii_digit()).count();
            if n > 9 || !matches!(b.get(n), Some(b'.' | b')')) {
                return false;
            }
            n + 1
        }
        _ => return false,
    };
    matches!(b.get(marker), None | Some(b' ' | b'\t'))
}

/// 程式碼區塊的切分 ([`sanitize_comment`] 與 [`paragraph_spans`] 共用)：只有確定是最上層的圍欄才追蹤其開關
/// (圍欄內保留原文)。清單、blockquote (含 GitLab 的 `>>>`)、footnote 定義或 description list 出現過之後，圍欄在清單項目、引用內或最上層都有可能
/// (縮排不足以屬於清單項目時 GitLab 視為最上層的圍欄)，判斷與 GitLab 不同時之後的行會被當成程式碼而不清洗。
/// 因此之後的圍欄 (含沒有縮排的) 一律不追蹤，照一般文字清洗，輸出時跳脫成一般文字 (fail closed，見 [`sanitize_comment`])
#[derive(Default)]
struct Blocks {
    open: Option<(char, usize)>,
    containers: bool,
}

enum Step {
    /// 最上層的圍欄開啟
    Open(char, usize),
    /// 關閉
    Close(char, usize),
    /// 圍欄內
    Code,
    /// 圍欄外 (一般文字或不追蹤的圍欄)
    Text,
}

impl Blocks {
    fn step(&mut self, line: &str) -> Step {
        match self.open {
            Some(o) if closes(o, line) => {
                self.open = None;
                Step::Close(o.0, line.trim().chars().count())
            }
            Some(_) => Step::Code,
            None => match fence(line) {
                Some((c, n)) if !self.containers => {
                    self.open = Some((c, n));
                    Step::Open(c, n)
                }
                _ => {
                    self.containers |= starts_container(line);
                    Step::Text
                }
            },
        }
    }
}

/// 圍欄是否在 `line` 關閉 (與 [`sanitize_comment`] 相同的判斷)。
fn closes(open: (char, usize), line: &str) -> bool {
    fence(line).is_some_and(|(c, n)| c == open.0 && n >= open.1 && line.trim().chars().all(|x| x == c))
}

/// 每一行的行內程式碼範圍：圍欄外連續的非空行為一段，各段以 [`code_spans`] 計算 (圍欄內與空行為空的)。
fn paragraph_spans(lines: &[&str]) -> Vec<Vec<(usize, usize)>> {
    let mut spans = vec![Vec::new(); lines.len()];
    let mut blocks = Blocks::default();
    let mut start = None;
    for idx in 0..=lines.len() {
        let line = lines.get(idx).copied();
        let text = match line {
            None => false,
            // 空行只看空白與 tab (CommonMark)：NBSP 等 Unicode 空白的行仍屬於段落，否則段落切分與 GitLab 不同，
            // 前一段沒配對的反引號會在 GitLab 與這一段的反引號配對，使這裡保留的 code span 變成一般文字
            Some(l) => matches!(blocks.step(l), Step::Text) && !l.trim_matches([' ', '\t']).is_empty(),
        };
        match (text, start) {
            (true, None) => start = Some(idx),
            (false, Some(s)) => {
                for (k, v) in code_spans(&lines[s..idx]).into_iter().enumerate() {
                    spans[s + k] = v;
                }
                start = None;
            }
            _ => {}
        }
    }
    spans
}

/// 行首是 `/` 接指令名稱 (GitLab 的 quick action)。只排除 `/` 後面不可能是名稱的：結尾、空白、ASCII 標點
/// (`//`、`/*` 等註解)；非 ASCII 的字母不分大小寫比對時可能等於 ASCII 字母 (`ſ`)，照樣算
fn may_be_quick_action(line: &str) -> bool {
    line.trim_start()
        .strip_prefix('/')
        .and_then(|r| r.chars().next())
        .is_some_and(|c| c == '_' || c.is_ascii_alphanumeric() || !c.is_ascii())
}

/// 開頭的 front matter 分隔線 (`---`、`+++`、`;;;`) 前加 `\`：GitLab 把 front matter 整段換成程式碼區塊，
/// 其中的圍欄不算開啟，之後的行就不在這裡以為的程式碼區塊內 (可夾帶 mention)。分隔線前可有空行與一行編碼宣告 (`coding:`)
fn escape_front_matter(out: &mut String) {
    let mut at = Vec::new();
    let mut start = 0;
    // 有內容的前兩行：第二行只在第一行是編碼宣告時才算 (編碼宣告本身也可以是分隔線開頭)
    let mut encoding = false;
    for line in out.split_inclusive('\n') {
        let text = line.trim_start();
        if ["---", "+++", ";;;"].iter().any(|d| text.starts_with(d)) {
            at.push(start + line.len() - text.len());
        }
        if !text.is_empty() {
            if encoding || !text.to_ascii_lowercase().contains("coding:") {
                break;
            }
            encoding = true;
        }
        start += line.len();
    }
    for i in at.into_iter().rev() {
        out.insert(i, '\\');
    }
}

/// 清洗 agent 的留言，與使用者在 WebUI 寫的留言與描述。
pub fn sanitize_comment(input: &str, policy: &Policy) -> String {
    // variation selector (U+FE00–FE0F) 只保留連續的第一個：emoji 只需要一個，多個可夾帶看不見的文字
    let mut prev_vs = false;
    let cleaned: String = input
        .chars()
        .filter(|c| !is_unsafe(*c))
        .filter(|c| {
            let vs = matches!(c, '\u{FE00}'..='\u{FE0F}');
            let keep = !(vs && prev_vs);
            prev_vs = vs;
            keep
        })
        .collect();
    let cleaned = truncate(&cleaned, MAX_BYTES);
    let mut out = String::with_capacity(cleaned.len() + 64);
    let lines: Vec<&str> = cleaned.lines().collect();
    let spans = paragraph_spans(&lines);
    let mut mentions = 0;
    let mut blocks = Blocks::default();
    for (idx, line) in lines.iter().copied().enumerate() {
        match blocks.step(line) {
            // 開啟最上層的圍欄：丟棄 info string (plantuml、kroki 等由伺服器渲染)，一律當純文字；
            // 只保留 GitLab 的修改建議 (`suggestion`、`suggestion:-N+M`)
            Step::Open(c, n) => {
                out.push_str(&c.to_string().repeat(n));
                let info = line.trim_start().trim_start_matches(c).trim();
                // embeds 關閉時保留 info string (語言標示、PlantUML 等)；不可含反引號 (CommonMark 不認為是圍欄)
                if c == '`' && is_suggestion(info) || policy.off.embeds && !info.contains('`') {
                    out.push_str(info);
                }
            }
            // 關閉圍欄
            Step::Close(c, n) => {
                out.push_str(&c.to_string().repeat(n));
            }
            // 程式碼區塊內：保留原文，只防 quick action。
            // 看起來像帶 info string 的圍欄 (GitLab 的區塊切分可能不同，例如清單項目提早結束)：
            // info string 換成 `text`，仍不能關閉圍欄 (不改變區塊結構)
            Step::Code => {
                if may_be_quick_action(line) {
                    out.push(' ');
                }
                match container_fence(line) {
                    Some(f) if !policy.off.embeds && !f.info.is_empty() && !(f.c == '`' && is_suggestion(f.info)) => {
                        push_prefix(&mut out, line, &f, policy, &mut mentions);
                        out.push_str(&f.c.to_string().repeat(f.n));
                        out.push_str("text");
                    }
                    _ => out.push_str(line),
                }
            }
            // 不追蹤的圍欄 (容器出現之後、縮排程式碼內)：保留前綴，每個圍欄字元前加 `\` 跳脫、丟棄 info string，
            // GitLab 因此不會開啟程式碼區塊，與這裡一樣把其後的行當一般文字 (fail closed)
            Step::Text => match container_fence(line) {
                Some(f) => {
                    // 每個字元都跳脫：只跳脫第一個時，剩下的反引號串會與其後的反引號配成 code span
                    push_prefix(&mut out, line, &f, policy, &mut mentions);
                    for _ in 0..f.n {
                        out.push('\\');
                        out.push(f.c);
                    }
                }
                None => out.push_str(&sanitize_text_line(line, &spans[idx], policy, &mut mentions)),
            },
        }
        out.push('\n');
    }
    // 未關閉的圍欄補上，避免後續 worker 附加的內容被吃進程式碼區塊
    if let Some((c, n)) = blocks.open {
        out.push_str(&c.to_string().repeat(n));
        out.push('\n');
    }
    escape_front_matter(&mut out);
    out
}

/// 圍欄前的容器前綴：只有空白與容器符號時原樣輸出，否則照一般文字清洗 (不保留 code span)。
fn push_prefix(out: &mut String, line: &str, f: &ContainerFence, policy: &Policy, mentions: &mut usize) {
    let prefix = &line[..f.prefix];
    if f.raw {
        out.push_str(prefix);
    } else {
        out.push_str(&sanitize_text_line(prefix, &[], policy, mentions));
    }
}

/// 留言是否含已知秘密 (原文、base64、hex，忽略空白) 或 key 形狀 ([`key_spots`]，與 push 的掃描同一份)。
/// `gitlab.push_key_shapes` 只管 push：這裡的 key 形狀一律算 (留言貼出後就公開，不能只通知)。
/// 使用者自己在 WebUI 送出的另以 [`has_secret`] 與 [`key_spots`] 分開判斷 (key 形狀可確認後送出)。
/// 輔助檢查 (可被其他編碼繞過)：擋住不經 LLM 的固定 payload；命中時整則拒絕。
pub fn leaks_secret(body: &str, secrets: &[String]) -> bool {
    has_secret(body, secrets) || !key_spots(body).is_empty()
}

/// 含已知秘密 (原文、base64、hex，忽略空白；像亂數的 token 含連續 [`mask::BLOCKED`] 個字元)：不管誰送出都擋，不能以確認略過
pub fn has_secret(body: &str, secrets: &[String]) -> bool {
    // 與 sanitize_comment 相同會被刪掉的字元 (零寬等) 也先去掉，避免以它們切開秘密而繞過
    let squeeze = |s: &str| -> String { s.chars().filter(|&c| !c.is_whitespace() && !is_unsafe(c)).collect() };
    let compact = squeeze(body);
    // 秘密本身含空白或這些字元時，兩邊都去掉才比得到
    let spaced = |s: &String| {
        let c = squeeze(s);
        c.len() != s.len() && c.len() >= crate::secrets::MIN_SECRET_LEN && compact.contains(&c)
    };
    // hex 大小寫混用也算
    let lower = compact.to_ascii_lowercase();
    !Finder::new(secrets, mask::BLOCKED).spans(&compact).is_empty()
        || secrets.iter().any(spaced)
        || secrets
            .iter()
            .any(|s| s.len() >= crate::secrets::MIN_SECRET_LEN && lower.contains(&mask::hex(s)))
}

/// key 的前綴與其後至少幾個 key 字元 (只提到前綴的程式碼不算)；與 `moons/oberon/src/push.rs` 的 `key_shape` 相同 (測試確認)
const KEY_SHAPES: [(&str, usize); 8] = [
    ("sk-ant-", 20),
    ("glpat-", 20),
    ("ghp_", 30),
    ("gho_", 30),
    ("ghu_", 30),
    ("ghs_", 30),
    ("github_pat_", 22),
    ("xoxb-", 20),
];
const KEY_MARK: &str = "PRIVATE KEY-----";
const AWS_KEY: (&str, usize) = ("AKIA", 16);

/// 一處 key 形狀：第幾行 (1 起算) 與類別 (前綴或 `PRIVATE KEY`)；不含內容
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct KeySpot {
    pub line: u64,
    pub kind: &'static str,
}

/// `body` 只留 `keep` 的字元之後，`at` (byte 位置，遞增) 各在原文的第幾行。
/// 不為每個 byte 記行號：交接的檔案可以有 20 MiB
fn lines_at(body: &str, keep: impl Fn(char) -> bool, at: &[usize]) -> Vec<u64> {
    let (mut out, mut line, mut len) = (Vec::with_capacity(at.len()), 1, 0);
    for c in body.chars() {
        if out.len() == at.len() {
            break;
        }
        if keep(c) {
            len += c.len_utf8();
            while at.get(out.len()).is_some_and(|&i| i < len) {
                out.push(line);
            }
        }
        if c == '\n' {
            line += 1;
        }
    }
    out
}

/// key 形狀的位置 (依行排序，同一行同一類只列一次)：push 會擋的一律算 (`text`)，前綴不分大小寫；
/// `compact` (去掉空白) 找出以空白、換行切開的 key。
/// 去掉空白後一般的句子也會連成一長串 (「glpat- prefix and other tokens」)：除了 `sk-ant-`，要含數字才算
pub fn key_spots(body: &str) -> Vec<KeySpot> {
    let key = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
    let runs = |s: &str, prefix: &str, min: usize, digit: bool| {
        s.match_indices(prefix)
            .filter(|(i, m)| {
                let run = s[i + m.len()..].bytes().take_while(key).take(min).collect::<Vec<u8>>();
                run.len() == min && (!digit || run.iter().any(u8::is_ascii_digit))
            })
            .map(|(i, _)| i)
            .collect::<Vec<usize>>()
    };
    let aws = |s: &str, digit: bool| {
        s.match_indices(AWS_KEY.0)
            .filter(|(i, m)| {
                let run: Vec<u8> = s[i + m.len()..]
                    .bytes()
                    .take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                    .take(AWS_KEY.1)
                    .collect();
                run.len() == AWS_KEY.1 && (!digit || run.iter().any(u8::is_ascii_digit))
            })
            .map(|(i, _)| i)
            .collect::<Vec<usize>>()
    };
    let at = |s: &str, mark: &str| s.match_indices(mark).map(|(i, _)| i).collect::<Vec<usize>>();
    let mut out = Vec::new();
    let mut add = |mut found: Vec<(usize, &'static str)>, keep: fn(char) -> bool| {
        found.sort_unstable();
        let at: Vec<usize> = found.iter().map(|(i, _)| *i).collect();
        let lines = lines_at(body, keep, &at);
        out.extend(found.iter().zip(lines).map(|(&(_, kind), line)| KeySpot { line, kind }));
    };
    let named = |kind: &'static str, found: Vec<usize>| found.into_iter().map(move |i| (i, kind));
    let shapes = |lower: &str, digit: bool| -> Vec<(usize, &'static str)> {
        KEY_SHAPES
            .iter()
            .flat_map(|&(p, n)| named(p, runs(lower, p, n, digit && p != "sk-ant-")))
            .collect()
    };
    // 一次只留一份複本
    let visible: fn(char) -> bool = |c| !is_unsafe(c);
    let mut text: String = body.chars().filter(|&c| visible(c)).collect();
    let mut found: Vec<_> = named("PRIVATE KEY", at(&text, KEY_MARK)).collect();
    found.extend(named(AWS_KEY.0, aws(&text, false)));
    text.make_ascii_lowercase();
    found.extend(shapes(&text, false));
    drop(text);
    add(found, visible);
    let solid: fn(char) -> bool = |c| !c.is_whitespace() && !is_unsafe(c);
    let mut compact: String = body.chars().filter(|&c| solid(c)).collect();
    let mut found: Vec<_> = named(AWS_KEY.0, aws(&compact, true)).collect();
    if compact.contains("-----BEGIN") {
        found.extend(named("PRIVATE KEY", at(&compact, "PRIVATEKEY-----")));
    }
    compact.make_ascii_lowercase();
    found.extend(shapes(&compact, true));
    add(found, solid);
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每次只讀 `step` bytes 的 reader：模擬多 byte 字元與控制序列跨讀取邊界
    struct Chunked<'a>(&'a [u8], usize);

    impl std::io::Read for Chunked<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.1.min(self.0.len()).min(buf.len());
            buf[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }

    fn stream(input: &[u8], step: usize) -> String {
        let mut out = Vec::new();
        copy_terminal_safe(Chunked(input, step), &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn log_stream_neutralizes_escapes() {
        let input = "ok 中文\tx\n\x1b[2J\x1b]8;;https://evil\x07link\x1b]8;;\x07\n\u{202E}gpj.exe\u{200B}\r\u{9b}31m\n";
        let want = "ok 中文\tx\n?[2J?]8;;https://evil?link?]8;;?\n?gpj.exe???31m\n";
        for step in [1, 2, 3, 5, 8192] {
            assert_eq!(stream(input.as_bytes(), step), want, "step {step}");
        }
        // 無效 UTF-8 與不完整的結尾
        assert_eq!(stream(b"a\xffb\xe4\xb8", 1), "a?b?");
        assert_eq!(stream(b"", 1), "");
        // 單行版另外把換行與 tab 換掉
        assert_eq!(terminal_safe("a\nb\tc\x1b]0;t\x07"), "a?b?c?]0;t?");
    }

    fn policy() -> Policy {
        Policy {
            mentions: vec!["alice".into(), "bob".into(), "carol".into(), "dave".into()],
            gitlab_host: "gitlab.example.com".into(),
            off: Relaxed::default(),
            fullwidth_refs: false,
        }
    }

    fn body(input: &str) -> String {
        sanitize_comment(input, &policy())
    }

    #[test]
    fn plain_text_is_kept_without_a_prefix() {
        assert_eq!(body("LGTM"), "LGTM\n");
        assert_eq!(body("中文 ok\n- 清單\n| a | b |"), "中文 ok\n- 清單\n| a | b |\n");
    }

    /// 開頭的 front matter 會讓 GitLab 的區塊切分與這裡不同 (繞過)：分隔線跳脫後就不是 front matter
    #[test]
    fn leading_front_matter_cannot_shift_the_blocks() {
        for d in ["---", "+++", ";;;", "---yaml", "--- yaml"] {
            for before in ["", "\n \n", "# coding: utf-8\n", "x CODING: y\n\n", "\u{200B}", "\r\n"] {
                let input = format!("{before}{d}\n```\n{d}\n@all\n```");
                let out = body(&input);
                let line = out.lines().find(|l| l.contains(d)).unwrap();
                assert_eq!(line, format!("\\{d}"), "{input:?}");
            }
        }
        // 圍欄的 info string 保留時也能當編碼宣告
        let mut p = policy();
        p.off.embeds = true;
        let out = sanitize_comment("```coding:\n---\n```\n---\n@all", &p);
        assert!(out.starts_with("```coding:\n\\---\n"), "{out}");
        // 編碼宣告那一行自己以分隔線開頭
        let out = body("--- coding: x\n---\n```\n---\n@all\n```");
        assert!(out.starts_with("\\--- coding: x\n\\---\n```\n"), "{out}");
        // 不在開頭的分隔線、清單與一般文字不變
        for ok in ["a\n\n---\nb\n", "- a\n- b\n", "-- x\n", "coding: a\nb\n---\n"] {
            assert_eq!(body(ok), ok);
        }
    }

    #[test]
    fn quick_actions_are_escaped() {
        for (input, want) in [
            ("/merge", "\\/merge\n"),
            ("/approve", "\\/approve\n"),
            ("  /assign @x", "  \\/assign ＠x\n"),
            ("ok\n/close", "ok\n\\/close\n"),
            ("\t/label ~x", "\t\\/label ~x\n"),
        ] {
            assert_eq!(body(input), want, "{input:?}");
        }
        // 句中的 / 不是 quick action
        assert_eq!(body("a/b and c / d"), "a/b and c / d\n");
    }

    #[test]
    fn quick_action_hidden_by_invisible_chars_is_still_escaped() {
        assert_eq!(body("\u{200B}/merge"), "\\/merge\n");
        assert_eq!(body("\u{FEFF}/approve"), "\\/approve\n");
    }

    #[test]
    fn images_html_and_embeds_are_neutralized() {
        assert_eq!(
            body("![x](https://evil/a.png?d=secret)"),
            "!\\[x](https://evil/a.png?d=secret)\n"
        );
        assert_eq!(body("![x][ref]"), "!\\[x][ref]\n");
        assert_eq!(body("<img src=https://evil/x>"), "&lt;img src=https://evil/x>\n");
        assert_eq!(body("<video src=x>"), "&lt;video src=x>\n");
        assert_eq!(body("[link](https://example.com)"), "[link](https://example.com)\n");
    }

    #[test]
    fn server_rendered_code_blocks_lose_info_string() {
        assert_eq!(body("```plantuml\n@startuml\n```"), "```\n@startuml\n```\n");
        assert_eq!(body("~~~kroki-graphviz\ndigraph{}\n~~~"), "~~~\ndigraph{}\n~~~\n");
        assert_eq!(body("```\n@all <b>\n/merge\n```"), "```\n@all <b>\n /merge\n```\n");
    }

    /// GitHub：反斜線跳脫擋不住它找引用，符號換成全形；不能 @ 任何人；同一個 repo 的 `#12` 保留 (`Fixes #12` 要能關閉 Issue)
    #[test]
    fn github_references_use_fullwidth_symbols() {
        let p = Policy::for_github();
        let md = |s: &str| sanitize_comment(s, &p).trim_end().to_string();
        let sha = "0123456789abcdef0123456789abcdef01234567";
        for (input, want) in [
            ("Fixes #12", "Fixes #12".to_string()),
            ("see other/repo#1", "see other/repo＃1".into()),
            ("closes other/repo#1", "closes other/repo＃1".into()),
            ("user#1", "user＃1".into()),
            (&format!("o/r@{sha}"), format!("o/r＠{sha}")),
            ("@alice @team/sub @alice\\-x", "＠alice ＠team/sub ＠alice\\-x".into()),
            (
                "https://github.com/o/r/issues/1",
                "https://github[.]com/o/r/issues/1".into(),
            ),
            (
                "HTTPS://GitHub.COM/o/r/pull/1",
                "HTTPS://GitHub[.]COM/o/r/pull/1".into(),
            ),
            (
                "https://www.github.com/o/r/pull/1",
                "https://www.github[.]com/o/r/pull/1".into(),
            ),
            (
                "https://github%2Ecom/o/r/pull/1",
                "https://github[.]com/o/r/pull/1".into(),
            ),
            ("`o/r#1 @alice`", "`o/r#1 @alice`".into()),
        ] {
            assert_eq!(md(input), want, "{input}");
        }
        // 反斜線跳脫、entity、零寬字元、連結的目的地、HTML、圖片都不能留下引用或 mention
        for input in [
            "o/r\\#1",
            "o/r\\\\\\#1",
            "o\\/r\\#1",
            "o/r*#1*",
            "o/r&#35;1",
            "o/r&num;1",
            "o/r\u{200b}#1",
            "[x](https://github.com/o/r/issues/1)",
            "[x]: https://github.com/o/r/issues/1",
            "<a href=\"https://github.com/o/r/issues/1\">x</a>",
            "![x](https://github.com/o/r/issues/1)",
            "&#64;alice",
            "&commat;alice",
            "\\@alice",
        ] {
            let out = md(input);
            let shown = out.replace('\\', "");
            assert!(
                !shown.contains("o/r#1") && !shown.contains("github.com"),
                "{input:?} -> {out:?}"
            );
            assert!(!out.contains("@alice") && !out.contains("<a"), "{input:?} -> {out:?}");
            assert!(!out.contains("&#") || out.contains("\\&#"), "{input:?} -> {out:?}");
        }
        assert_eq!(
            sanitize_title("Fix o/r#1 for @alice, closes #3", &p),
            "Fix o/r＃1 for ＠alice, closes #3"
        );
    }

    #[test]
    fn fences_inside_quotes_and_lists_lose_info_string() {
        for (input, want) in [
            // 不追蹤的圍欄：跳脫，內容照一般文字清洗 (fail closed)
            (
                "> ~~~plantuml\n> @startuml\n> ~~~",
                "> \\~\\~\\~\n> ＠startuml\n> \\~\\~\\~\n",
            ),
            ("- ```kroki\n  x\n  ```", "- \\`\\`\\`\n  x\n  \\`\\`\\`\n"),
            (
                "> > ```mermaid\n> > a\n> > ```",
                "> > \\`\\`\\`\n> > a\n> > \\`\\`\\`\n",
            ),
            ("  - ```PlantUML", "  - \\`\\`\\`\n"),
            ("      ```plantuml", "      \\`\\`\\`\n"),
            (">\t```plantuml", ">\t\\`\\`\\`\n"),
            ("-\t~~~KROKI-graphviz", "-\t\\~\\~\\~\n"),
            ("* > ```plantuml", "* > \\`\\`\\`\n"),
            ("+ ```plantuml", "+ \\`\\`\\`\n"),
            ("1. ~~~kroki", "1. \\~\\~\\~\n"),
            ("12) ```plantuml", "12) \\`\\`\\`\n"),
            (">```plantuml", ">\\`\\`\\`\n"),
            ("> ````  plantuml  ", "> \\`\\`\\`\\`\n"),
            ("> ```suggestion:-1+1", "> \\`\\`\\`\n"),
        ] {
            assert_eq!(body(input), want, "{input:?}");
        }
        // 前綴中有其他文字的不是圍欄，照一般文字清洗
        assert_eq!(body("a ```plantuml```"), "a ```plantuml```\n");
    }

    /// 繞過：清單或引用出現之後的圍欄被當成最上層的圍欄 (或反之) 時，清洗端與 GitLab 對哪些行是程式碼的判斷不同，
    /// 程式碼以外的行 (mention、圖片) 沒被清洗。之後的圍欄一律不追蹤並跳脫，所有行照一般文字清洗
    #[test]
    fn fences_that_may_be_inside_lists_do_not_protect_later_lines() {
        let evil = "@all <img src=https://evil.example/x.png> ![i](https://evil.example/p.png)";
        for input in [
            format!("- a\n  ```\n{evil}\n  ```"),
            format!("- a\n   ```\n{evil}\n   ```"),
            format!("- a\n - b\n   ```\n{evil}\n   ```"),
            format!("- a\n  - b\n    ```\n{evil}\n    ```"),
            format!("> a\n ```\n{evil}\n ```"),
            format!("> - a\n   ```\n{evil}\n   ```"),
            format!("1) a\n   ```\n{evil}\n   ```"),
            format!("1. a\n   ~~~\n{evil}\n   ~~~"),
            format!("- a\nlazy continuation\n  ```\n{evil}\n  ```"),
            format!("- a\n\n  b\n\n  ```\n{evil}\n  ```"),
            format!("- a\n\tb\n  ```\n{evil}\n  ```"),
            // 縮排不足以屬於清單項目的圍欄 (GitLab 視為最上層並開啟)，之後第 0 欄的圍欄在 GitLab 是關閉
            format!("- a\n ```\n```\n{evil}\n```\n"),
            format!("> a\n ```\n```\n{evil}\n```\n"),
            format!("1) x\n  ```\n```\n{evil}\n```\n"),
            format!("- a\n```\n```\n{evil}\n```\n"),
            format!("- a\n~~~\n~~~\n{evil}\n~~~\n"),
            // 第 0 欄的圍欄也不追蹤
            format!("- a\n```\n{evil}\n```"),
            format!("> a\n```\n{evil}\n```"),
            // GitLab 的多行引用
            format!(">>>\n```\n>>>\n{evil}\n```\n"),
            format!(">>>\n~~~\n>>>\n{evil}\n~~~\n"),
            // tab 縮排：縮排程式碼，不是圍欄
            format!("\t```\n{evil}\n\t```"),
            format!("  \t```\n{evil}\n```"),
            format!(" \t```\n{evil}"),
        ] {
            let out = body(&input);
            assert!(
                !out.contains("@all") && !out.contains("<img") && !out.contains("![") && out.contains("＠all"),
                "{input:?} -> {out:?}"
            );
            // 清單或引用之後的圍欄都已跳脫：GitLab 不會開啟程式碼區塊
            for l in out.lines().filter(|_| starts_container(&input)) {
                assert!(fence(l).is_none(), "{input:?} -> {out:?}");
            }
        }
        assert_eq!(
            body("- a\n ```\n```\n@all <img src=x>\n```\n"),
            "- a\n \\`\\`\\`\n\\`\\`\\`\n＠all &lt;img src=x>\n\\`\\`\\`\n"
        );
        // 清單出現前的縮排圍欄仍是最上層
        assert_eq!(
            body("  ```\n@all\n  ```"),
            "  ```\n@all\n  ```\n".replacen("  ```", "```", 2)
        );
        // 圍欄內看起來像清單的行不影響之後的判斷
        assert_eq!(
            body("```\n- x\n```\n  ```\n@all\n  ```"),
            "```\n- x\n```\n```\n@all\n```\n"
        );
    }

    /// 沒有清單與引用時，第 0 欄的圍欄行為不變：內容保留原文 (只防 quick action)
    #[test]
    fn top_level_fences_without_containers_are_unchanged() {
        assert_eq!(body("```\n@all <b>\n```"), "```\n@all <b>\n```\n");
        assert_eq!(
            body("text\n```rust\nlet x = 1;\n```\nafter @all"),
            "text\n```\nlet x = 1;\n```\nafter ＠all\n"
        );
        assert_eq!(body("~~~\na\n~~~\n```\nb\n```"), "~~~\na\n~~~\n```\nb\n```\n");
        // 清單出現在圍欄之後：之前的圍欄不受影響，之後的才跳脫
        assert_eq!(
            body("```\nx\n```\n- a\n```\n@all\n```"),
            "```\nx\n```\n- a\n\\`\\`\\`\n＠all\n\\`\\`\\`\n"
        );
    }

    #[test]
    fn fence_like_lines_inside_code_cannot_keep_info_string() {
        // 清單項目內的圍欄在 GitLab 可能提早結束，下一行成為新的圍欄
        let out = body("- a\n  ```\n```plantuml\n@startuml\n```");
        assert!(!out.to_lowercase().contains("plantuml"), "{out}");
        // ``` 與 ~~~ 混用：不同字元不關閉圍欄，但 info string 仍換掉，也不能變成關閉的圍欄
        assert_eq!(body("```\n~~~PlantUML\nx\n```"), "```\n~~~text\nx\n```\n");
        assert_eq!(body("~~~\n```plantuml\nx\n~~~"), "~~~\n```text\nx\n~~~\n");
        assert_eq!(body("```\n> ```kroki\n```"), "```\n> ```text\n```\n");
        // 沒有 info string 的保留原文
        assert_eq!(body("~~~\n```\n~~~"), "~~~\n```\n~~~\n");
    }

    /// 程式碼區塊與修改建議中的註解不多加空白 (套用後縮排才對)；quick action 仍跳脫，含大小寫、縮排、
    /// 不分大小寫比對時等於 ASCII 字母的字元、藏在中間的看不見的字元
    #[test]
    fn code_comments_keep_their_indentation() {
        let code = "    // a\n/// <summary>\n/** b */\n\t/* c */\n/\n/ d";
        for fence in ["```suggestion:-0+1", "```"] {
            let out = body(&format!("{fence}\n{code}\n```"));
            assert!(out.contains(&format!("{fence}\n{code}\n```")), "{out}");
        }
        for q in [
            "/close",
            "  /Close",
            "/\u{17f}pend 1h",
            "/\u{200b}close",
            "/\u{fe0f}close",
            "/_x",
        ] {
            for fence in ["```suggestion", "```"] {
                let out = body(&format!("{fence}\n{q}\n```"));
                assert!(
                    out.lines()
                        .any(|l| l.starts_with(' ') && l.trim_start().starts_with('/')),
                    "{q}: {out}"
                );
                assert!(!out.lines().any(|l| l.starts_with('/')), "{q}: {out}");
            }
        }
    }

    #[test]
    fn suggestion_fences_survive() {
        assert!(body("```suggestion\nlet x = 1;\n```").contains("```suggestion\nlet x = 1;\n```"));
        assert!(body("```suggestion:-2+1\nx\n```").contains("```suggestion:-2+1\n"));
        for bad in [
            "```suggestion:-2+1 kroki",
            "```suggestionx",
            "```suggestion:-1234+1",
            "~~~suggestion",
            "```plantuml",
        ] {
            let out = body(&format!("{bad}\nx\n```"));
            assert!(
                !out.contains("suggestion:-1234")
                    && !out.contains("kroki")
                    && !out.contains("plantuml")
                    && !out.contains("suggestionx"),
                "{bad}: {out}"
            );
        }
    }

    #[test]
    fn unclosed_fence_is_closed() {
        assert_eq!(body("```\ncode"), "```\ncode\n```\n");
    }

    #[test]
    fn cross_project_refs_are_escaped() {
        for (input, want) in [
            ("see group/proj#12", "see group/proj\\#12\n"),
            ("group/sub/proj!3", "group/sub/proj\\!3\n"),
            ("group&4", "group\\&4\n"),
            ("proj#12", "proj\\#12\n"),
            ("group/proj%3", "group/proj\\%3\n"),
            ("group/proj~5", "group/proj\\~5\n"),
            ("group/proj$7", "group/proj\\$7\n"),
            ("group/proj@1a2b3c4", "group/proj\\@1a2b3c4\n"),
        ] {
            assert_eq!(body(input), want, "{input:?}");
        }
        // 同專案引用與一般文字不變
        assert_eq!(body("fixes #12 and !3"), "fixes #12 and !3\n");
        assert_eq!(body("C# and 50% done"), "C# and 50% done\n");
    }

    #[test]
    fn gitlab_urls_are_defanged() {
        assert_eq!(
            body("see https://GitLab.Example.com/g/other/-/issues/1"),
            "see https://GitLab[.]Example[.]com/g/other/-/issues/1\n"
        );
        assert_eq!(body("https://example.com/x"), "https://example.com/x\n");
    }

    /// MR 標題 (繞過)：GitLab 不解析標題的 markdown，反引號、反斜線不能保護 mention 與引用；看不見的字元不能切開
    #[test]
    fn titles_cannot_mention_or_reference_other_projects() {
        let p = Policy {
            mentions: vec!["alice".into()],
            gitlab_host: "gitlab.example.com".into(),
            off: Relaxed::default(),
            fullwidth_refs: false,
        };
        for (input, want) in [
            ("fix @all", "fix ＠all"),
            ("fix @ALL now", "fix ＠ALL now"),
            ("fix `@all`", "fix `＠all`"),
            ("fix \\@all", "fix \\＠all"),
            ("fix @\u{200b}all", "fix ＠all"),
            ("(@group/sub)", "(＠group/sub)"),
            ("by @alice", "by @alice"),
            ("by @alice/sub and @alice-x", "by ＠alice/sub and ＠alice-x"),
            ("fix group/other#12", "fix group/other＃12"),
            ("Closes `other#12`", "Closes `other＃12`"),
            ("fix other\u{2060}#12", "fix other＃12"),
            ("see g/p!3, g&4, p$5", "see g/p！3, g＆4, p＄5"),
            ("p~bug p~\"a b\" p%v1", "p～bug p～\"a b\" p％v1"),
            ("p@0123abcd", "p＠0123abcd"),
            ("see [issue:group/proj/12]", "see [issue：group/proj/12]"),
            (
                "see https://GitLab.example.com/g/p/-/issues/1",
                "see https://GitLab[.]example[.]com/g/p/-/issues/1",
            ),
            ("  /merge now", "／merge now"),
            // 一般的標題不變：同專案的引用、HTML、版本、email、路徑
            ("Closes #12, !45", "Closes #12, !45"),
            ("Vec<u8> & Option<T>: R&D", "Vec<u8> & Option<T>: R&D"),
            ("Bump axum@0.8 (a@example.org)", "Bump axum@0.8 (a@example.org)"),
            ("feat(api): 修正 src/a.rs", "feat(api): 修正 src/a.rs"),
            ("a\tb\nc", "a b c"),
        ] {
            let got = sanitize_title(input, &p);
            assert_eq!(got, want, "{input:?}");
            assert_eq!(sanitize_title(&got, &p), want, "stable: {input:?}");
        }
        assert_eq!(
            sanitize_title("@alice @alice @alice @alice", &p),
            "@alice @alice @alice ＠alice"
        );
        // 依設定關閉的規則不處理；其他照舊
        let off = |off: Relaxed| Policy { off, ..p.clone() };
        let refs = off(Relaxed {
            refs: true,
            ..Default::default()
        });
        assert_eq!(sanitize_title("@all g/p#1", &refs), "＠all g/p#1");
        let users = off(Relaxed {
            mention_users: true,
            ..Default::default()
        });
        assert_eq!(
            sanitize_title("@bob @all @here @g/s g/p#1", &users),
            "@bob ＠all ＠here ＠g/s g/p＃1"
        );
        let any = off(Relaxed {
            mention_any: true,
            ..Default::default()
        });
        assert_eq!(sanitize_title("/merge @all", &any), "／merge @all");
    }

    #[test]
    fn only_allowlisted_mentions_survive_up_to_the_limit() {
        assert_eq!(body("@alice please"), "@alice please\n");
        assert_eq!(body("@ALICE"), "@ALICE\n");
        for (input, want) in [
            ("@all please", "＠all please\n"),
            ("@some-group", "＠some-group\n"),
            ("@stranger", "＠stranger\n"),
            ("@alice @bob @carol @dave", "@alice @bob @carol ＠dave\n"),
            // 句尾的 `.` 不屬於名稱
            ("thanks @alice.", "thanks @alice.\n"),
            ("thanks @all.", "thanks ＠all.\n"),
        ] {
            assert_eq!(body(input), want, "{input:?}");
        }
        // email 不是 mention，但 `x@all.com` 的 `@` 前是專案路徑字元：跳脫 (無害)
        assert_eq!(body("mail x@all.com"), "mail x\\@all.com\n");
    }

    /// 連結的目的地：CommonMark 還原反斜線、GitLab 解 percent-encoding 之後才比對 mention 與引用，
    /// 還原後符合的不成為連結
    #[test]
    fn link_destinations_cannot_smuggle_mentions_or_refs() {
        for dest in [
            "%40all",
            "%40stranger",
            "%40alice",
            "%2540all",
            "\\%40all",
            "%40a%6Cl",
            "%40%61ll",
            "x/%40all",
            "%0A%40all",
            "%20%40all",
            "@alice%2Fsub",
            "group/proj#1",
            "group/proj\\#1",
            "group/proj%231",
            "group%2Fproj%23%31",
            "group\\/proj\\%231",
            "group/proj!2",
            "group/proj%212",
            "group%264",
            "group/proj$7",
            "group/proj%3",
            "group/proj%253",
            "group/proj%2512",
            "group/proj~5",
            "group/proj%7Ebug",
            "group/proj@1a2b3c4",
            "group/proj%401a2b3c4",
            "%5Bissue:other/proj/12%5D",
        ] {
            for input in [
                format!("[x]({dest})"),
                format!("[x]( {dest} \"title\")"),
                format!("[x](\t{dest})"),
                format!("[x](<{dest}>)"),
                format!("> - [x]({dest})"),
                format!("[x]: {dest}"),
                format!("[x]:{dest} 'title'"),
                format!("a [ok](https://example.com) [x]({dest})"),
                format!("[a](b[x]({dest}))"),
            ] {
                let out = body(&input);
                let shown = out.replace("[ok](", "").replace("[a](", "");
                assert!(!shown.contains("](") && !shown.contains("]:"), "{input:?} -> {out:?}");
            }
            // 目的地在下一行
            for input in [
                format!("[x](\n{dest})"),
                format!("> [x]( \n> {dest})"),
                format!("[x]:\n  {dest}"),
            ] {
                let out = body(&input);
                assert!(!out.contains("](") && !out.contains("]:"), "{input:?} -> {out:?}");
            }
            for input in [
                format!("[[x|{dest}]]"),
                format!("[[{dest}|x]]"),
                format!("[[[[{dest}]]]]"),
            ] {
                let out = body(&input);
                assert!(!out.replace("\\[", ".").contains("[["), "{input:?} -> {out:?}");
            }
        }
        // 太長的相對目的地不逐字判斷
        assert!(!body(&format!("[x]({}%40all)", "a".repeat(MAX_DEST))).contains("]("));
        // mention 任何人都可以時仍檢查引用；兩者都關閉時不檢查
        let mut p = policy();
        p.off.mention_any = true;
        assert!(sanitize_comment("[x](%40all)", &p).contains("](%40all)"));
        assert!(!sanitize_comment("[x](g/p%231)", &p).contains("]("));
        p.off.refs = true;
        assert!(sanitize_comment("[x](g/p%231)", &p).contains("]("));
    }

    /// 一般連結不變 (只有既有規則插入的 `\`，顯示時還原)
    #[test]
    fn ordinary_links_are_kept() {
        for input in [
            "[x](https://example.com/a%20b?q=%23x&c=%40me)",
            "[x](HTTPS://example.com/p%231)",
            "[x](https://example.com/wiki/A_(b))",
            "[x](docs/a%20b.md)",
            "[x](docs/guide.md#install)",
            "[x](../src/main.rs#L10)",
            "[x](search?a=1&b=2)",
            "[x](#section)",
            "[x](#12)",
            "[x]()",
            "[x](mailto:me@example.com)",
            "[x](@alice)",
            "[x][ref]\n\n[ref]: https://example.com/%E4%B8%AD \"t\"",
            "[x](docs/中文.md)",
            "values[0]: ok",
            "[[Home|docs/home]]",
            "[[1, 2], [3, 4]]",
        ] {
            assert_eq!(
                body(input)
                    .replace("\\%", "%")
                    .replace("\\#", "#")
                    .replace("\\@", "@")
                    .replace("\\&", "&"),
                format!("{input}\n")
            );
        }
        // 長網址不受長度上限影響
        let long = format!("[x](https://example.com/{})", "a".repeat(MAX_DEST * 2));
        assert_eq!(body(&long), format!("{long}\n"));
    }

    /// 編碼過的 GitLab host：還原後相同的都去連結化 (連結內外)
    #[test]
    fn encoded_gitlab_hosts_are_defanged() {
        let mut blobs = policy();
        blobs.off.links = true;
        for host in [
            "gitlab\\.example.com",
            "gitlab%2Eexample.com",
            "gitlab%2eexample%2Ecom",
            "gitlab%252Eexample.com",
            "gitlab\\%2Eexample.com",
            "%67itlab.example.com",
            "GitLab%2EExample.com",
        ] {
            for input in [
                format!("[x](https://{host}/g/p/-/issues/1)"),
                format!("[x](//{host}/g/p/-/issues/1)"),
                format!("[x]: https://{host}/g/p/-/issues/1"),
                format!("https://{host}/g/p/-/issues/1"),
                format!("https://{host}/g/p/-/blob/main/a"),
            ] {
                for p in [policy(), blobs.clone()] {
                    let out = sanitize_comment(&input, &p);
                    assert!(out.contains("gitlab[.]example[.]com/g/p/"), "{input:?} -> {out:?}");
                }
            }
        }
        // 其他網站不變
        assert_eq!(body("https://gitlab.example.org/a"), "https://gitlab.example.org/a\n");
    }

    /// 方括號的跨專案引用：`:` 換成全形，反斜線跳脫不能避開；本專案的不變
    #[test]
    fn bracketed_cross_project_refs_are_broken() {
        for (input, want) in [
            ("[issue:other/proj/12]", "[issue：other/proj/12]\n"),
            ("see [work_item:o/p/1] now", "see [work_item：o/p/1] now\n"),
            ("[feature_flag:o/p/3]", "[feature_flag：o/p/3]\n"),
            ("\\[vulnerability:o/p/3]", "\\[vulnerability：o/p/3]\n"),
            ("[is\\sue:o/p/3]", "[is\\sue：o/p/3]\n"),
            ("[issue\\:o/p/3]", "[issue\\：o/p/3]\n"),
            ("[issue:o\\/p/3\\]", "[issue：o\\/p/3\\]\n"),
            ("[[issue:o/p/3]", "[[issue：o/p/3]\n"),
            ("[[issue:o/p/3]]", "[[issue：o/p/3]]\n"),
            // 不是跨專案引用
            ("[issue:12]", "[issue:12]\n"),
            ("[note: a/b]", "[note: a/b]\n"),
            ("[https://example.com/a]", "[https://example.com/a]\n"),
        ] {
            assert_eq!(body(input), want, "{input:?}");
        }
        let mut p = policy();
        p.off.refs = true;
        assert_eq!(sanitize_comment("[issue:o/p/3]", &p), "[issue:o/p/3]\n");
    }

    /// 大量的連結開頭：每個的判斷有上限，不會卡住 daemon
    #[test]
    fn many_link_openers_are_scanned_quickly() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for unit in ["](", "]:", "[[", "[a:", "[[x|"] {
                body(&unit.repeat(MAX_BYTES / unit.len()));
                tx.send(()).unwrap();
            }
        });
        for _ in 0..5 {
            rx.recv_timeout(std::time::Duration::from_secs(20)).expect("too slow");
        }
    }

    #[test]
    fn backtick_and_punctuation_tricks_cannot_revive_mentions() {
        // 審查重現的繞過：以反引號打亂 code span、以 `-`／`.` 當前綴
        for input in [
            "``@all please",
            "`x @all",
            "@a @b @c ``@d @e",
            "a-@all",
            "b.@all",
            "(@all)",
            "*@all*",
            "中@all",
        ] {
            let out = body(input);
            assert!(
                !out.contains("@all") && !out.contains("@d") && !out.contains("@e"),
                "{input:?} -> {out:?}"
            );
        }
    }

    #[test]
    fn html_entities_cannot_smuggle_mentions_or_refs() {
        for (input, want) in [
            ("&#64;all now", "\\&#64;all now\n"),
            ("&#x40;all", "\\&#x40;all\n"),
            ("&commat;all", "\\&commat;all\n"),
            ("proj&#35;1", "proj\\&#35;1\n"),
            (
                "https://gitlab&#46;example.com/g/x",
                "https://gitlab\\&#46;example.com/g/x\n",
            ),
            ("a &#47;merge", "a \\&#47;merge\n"),
        ] {
            assert_eq!(body(input), want, "{input:?}");
        }
        // 一般的 & 不變
        assert_eq!(body("A & B && c"), "A & B && c\n");
    }

    #[test]
    fn backslashes_cannot_cancel_inserted_escapes() {
        // 奇數個反斜線會與插入的 `\` 配對 (`\\&#64;all` 顯示為 `\@all`)：先補一個，插入的 `\` 仍跳脫 `&`
        for (input, want) in [
            ("\\&#64;all", "\\\\\\&#64;all\n"),
            ("\\\\&#64;all", "\\\\\\&#64;all\n"),
            ("\\\\\\&#x40;all", "\\\\\\\\\\&#x40;all\n"),
            ("x \\&commat;all", "x \\\\\\&commat;all\n"),
            ("/\\&#64;all", "\\/\\\\\\&#64;all\n"),
            ("`a` \\&#64;all", "`a` \\\\\\&#64;all\n"),
        ] {
            assert_eq!(body(input), want, "{input:?}");
        }
    }

    #[test]
    fn unicode_spaces_do_not_split_paragraphs() {
        // NBSP、全形空白的行不是空行：GitLab 中第一行沒配對的反引號會與第三行的配對，`@all` 落在 code span 外
        for space in ["\u{A0}", "\u{3000}", "\u{2003}", " \u{A0}\t"] {
            let input = format!("a ` b\n{space}\n` @all `");
            let out = body(&input);
            assert!(!out.contains("@all"), "{input:?} -> {out:?}");
        }
        // 真正的空行 (空白與 tab) 仍分段，第三行的 code span 原樣保留
        assert_eq!(body("a ` b\n \t\n`@all`"), "a ` b\n \t\n`@all`\n");
    }

    #[test]
    fn quoted_label_and_milestone_refs_are_escaped() {
        assert_eq!(body("g/proj~\"a b\""), "g/proj\\~\"a b\"\n");
        assert_eq!(body("proj%\"v 1\""), "proj\\%\"v 1\"\n");
        // 不以英數開頭的 label 與 milestone 名稱
        assert_eq!(body("g/p~-x g/p~.y p%?v p%&w"), "g/p\\~-x g/p\\~.y p\\%?v p\\%\\&w\n");
        // 本專案的 label 不變
        assert_eq!(body("~\"a b\""), "~\"a b\"\n");
    }

    #[test]
    fn invisible_characters_are_removed() {
        // soft hyphen、組合字形分隔、tag 字元 (ASCII smuggling：E0001 與 "hi")
        assert_eq!(body("a\u{AD}b\u{34F}c\u{E0001}\u{E0068}\u{E0069}d\u{E007F}"), "abcd\n");
        // variation selector：補充區全部移除；U+FE00–FE0F 只保留連續的第一個 (emoji 的 U+FE0F 不變)
        assert_eq!(body("x\u{E0100}\u{E01EF}y"), "xy\n");
        assert_eq!(
            body("\u{2764}\u{FE0F} x\u{FE00}\u{FE0F}\u{FE01}y"),
            "\u{2764}\u{FE0F} x\u{FE00}y\n"
        );
    }

    #[test]
    fn control_bidi_and_zero_width_are_removed() {
        assert_eq!(body("a\u{1b}[2Jb\u{202E}c\u{200D}d\u{9b}e"), "a[2Jbcde\n");
    }

    #[test]
    fn known_secrets_and_key_patterns_are_detected() {
        let secrets = vec!["glpat-SECRETVALUE123".to_string(), "short".to_string()];
        assert!(leaks_secret("token: glpat-SECRETVALUE123", &secrets));
        assert!(leaks_secret("glpat-SECRET VALUE123", &secrets), "whitespace ignored");
        assert!(leaks_secret(&base64(b"glpat-SECRETVALUE123"), &secrets));
        assert!(
            leaks_secret("676c7061742d53454352455456414c5545313233", &secrets),
            "hex"
        );
        assert!(
            leaks_secret("676C7061742d53454352455456414c5545313233", &secrets),
            "upper hex"
        );
        assert!(leaks_secret("key=SK-ANT-api03-AbCdEfGhIjKlMnOpQrSt", &[]));
        assert!(
            leaks_secret("sk-ant-api03-AbCdEf GhIjKl\nMnOpQrSt", &[]),
            "whitespace ignored"
        );
        // 只提到前綴的程式碼 (審查 uran 自己的 MR 時常見) 不算
        assert!(!leaks_secret("if key.starts_with(\"sk-ant-oat\") {", &[]));
        assert!(!leaks_secret("prefix sk-ant- only", &[]));
        assert!(
            !leaks_secret("LGTM, short is fine", &secrets),
            "secrets shorter than 8 are ignored"
        );
        assert!(!leaks_secret("normal review comment", &secrets));
    }

    /// key 形狀與 push 的掃描 (oberon) 是同一份：改了一邊就失敗
    #[test]
    fn key_shapes_match_the_push_scan() {
        let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../moons/oberon/src/push.rs")).unwrap();
        let body = src
            .split("fn key_shape(")
            .nth(1)
            .unwrap()
            .split("\n}\n")
            .next()
            .unwrap();
        let table = src
            .split("const KEY_SHAPES")
            .nth(1)
            .unwrap()
            .split("];")
            .next()
            .unwrap();
        let theirs: Vec<(String, usize)> = table
            .lines()
            .filter_map(|l| {
                let (p, n) = l.trim().strip_prefix("(\"")?.strip_suffix("),")?.split_once("\", ")?;
                Some((p.to_string(), n.parse().ok()?))
            })
            .collect();
        assert_eq!(theirs, KEY_SHAPES.map(|(p, n)| (p.to_string(), n)));
        assert!(body.contains(&format!("t.contains({KEY_MARK:?})")));
        assert!(body.contains(&format!("match_indices({:?})", AWS_KEY.0)));
        assert!(body.contains(&format!(">= {}", AWS_KEY.1)));
        // 其他形狀沒有漏掉：`Some(\"…\")` 只有 PRIVATE KEY，`then_some` 只有 AKIA
        assert_eq!(body.matches("return Some(").count(), 1);
        assert_eq!(body.matches("then_some(").count(), 1);
    }

    /// 位置：第幾行與類別，不含內容；同一處只列一次，被換行切開的算在開頭那一行。已設定的秘密另外判斷
    #[test]
    fn key_spots_give_line_and_kind_only() {
        let run = "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6";
        let spots = |s: &str| -> Vec<(u64, &str)> { key_spots(s).into_iter().map(|x| (x.line, x.kind)).collect() };
        assert_eq!(spots("no keys\nuses the glpat- prefix"), []);
        assert_eq!(
            spots(&format!("字\r\nx glpat-{run} glpat-{run}\n\nAKIAABCDEFGHIJKLMN01")),
            [(2, "glpat-"), (4, "AKIA")]
        );
        assert_eq!(
            spots(&format!("a\nGHP_{}\n{}\nend", &run[..9], &run[9..])),
            [(2, "ghp_")]
        );
        assert_eq!(
            spots("x\n-----BEGIN RSA PRIVATE KEY-----\nabc\n-----END RSA PRIVATE KEY-----"),
            [(2, "PRIVATE KEY"), (4, "PRIVATE KEY")]
        );
        // 空白、看不見的字元與多 byte 字元不影響行號
        assert_eq!(
            spots(&format!(
                "字\u{200B} \n\n\u{200B}字 glpat- {run}\nAKIAABCDEFGHIJKLMN01\n"
            )),
            [(3, "glpat-"), (4, "AKIA")]
        );
        // key 形狀不算已設定的秘密；已設定的以原文、換行切開、base64、hex 都認得
        let secret = format!("glpat-{run}");
        assert!(!has_secret(&secret, &[]));
        let hex: String = secret.bytes().map(|b| format!("{b:02X}")).collect();
        for s in [
            secret.clone(),
            format!("{}\n{}", &secret[..12], &secret[12..]),
            base64(secret.as_bytes()),
            hex,
        ] {
            assert!(has_secret(&s, std::slice::from_ref(&secret)), "{s}");
        }
    }

    /// push 會擋的 key 形狀，留言一樣拒絕；以空白、看不見的字元、大小寫、程式碼區塊切開也擋。
    /// 只提到前綴、太短的不擋
    #[test]
    fn keys_that_a_push_refuses_are_refused_in_comments() {
        let body = "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6";
        for (p, n) in KEY_SHAPES {
            let run = &body[..n];
            let sep = |s: &str| format!("{p}{}{s}{}", &run[..5], &run[5..]);
            for bad in [
                format!("{p}{run}"),
                format!("log:\n```\ntoken={p}{run}\n```"),
                sep(" "),
                sep("\n"),
                sep("\u{200B}"),
                sep("\u{00AD}"),
                format!("{}{run}", p.to_ascii_uppercase()),
                format!("{p} {run}"),
            ] {
                assert!(leaks_secret(&bad, &[]), "{bad:?}");
            }
            for ok in [
                format!("{p}{}", &run[..n - 1]),
                format!("{p} tokens are refused by the push scan of uran"),
            ] {
                assert!(!leaks_secret(&ok, &[]) || p == "sk-ant-", "{ok:?}");
            }
        }
        for bad in [
            "AKIAIOSFODNN7EXAMPLE",
            "AKIAIOSF ODNN7EXAMPLE",
            "AKIA\u{200B}IOSFODNN7EXAMPLE",
            "-----BEGIN PRIVATE KEY-----\nMIIB",
            "-----BEGIN RSA PRIVATE KEY-----",
            "-----BEGIN OPENSSH PRIVATE\nKEY-----",
            "-----BEGIN PRIVATE\u{200B} KEY-----",
        ] {
            assert!(leaks_secret(bad, &[]), "{bad:?}");
        }
        for ok in [
            "AKIA prefixes",
            "AKIA AND OTHER UPPERCASE WORDS",
            "store the PRIVATE KEY elsewhere",
            "About the PRIVATE KEY\n-----",
            "MR !12 的 `glpat-` 前綴與 ghp_ 前綴都會被擋",
        ] {
            assert!(!leaks_secret(ok, &[]), "{ok:?}");
        }
    }

    #[test]
    fn invisible_chars_cannot_split_secrets() {
        // sanitize_comment 會刪掉這些字元，所以檢查前也要先刪掉
        let secrets = vec!["glpat-SECRETVALUE123".to_string()];
        for sep in [
            '\u{200B}', '\u{200D}', '\u{2060}', '\u{FEFF}', '\u{202E}', '\u{1b}', '\u{180E}',
        ] {
            let leaked = format!("```\nglpat-{sep}SECRET{sep}VALUE123\n```");
            assert!(leaks_secret(&leaked, &secrets), "{:?}", sep);
            let key = format!("sk-{sep}ant-api03-{sep}AbCdEfGhIjKlMnOpQrSt");
            assert!(leaks_secret(&key, &[]), "{:?}", sep);
        }
    }

    #[test]
    fn length_is_capped_on_char_boundary() {
        let long = "中".repeat(MAX_BYTES);
        let out = sanitize_comment(&long, &policy());
        assert!(out.len() <= MAX_BYTES + 1);
        assert!(out.is_char_boundary(out.len()));
    }

    #[test]
    fn length_boundary_is_exact_in_bytes() {
        assert_eq!(body(""), "");
        // 65536 個 ASCII：全部保留；65537 個：截掉最後一個
        assert_eq!(body(&"a".repeat(MAX_BYTES)).len(), MAX_BYTES + 1, "+ trailing newline");
        assert_eq!(body(&"a".repeat(MAX_BYTES + 1)).len(), MAX_BYTES + 1);
        // 3 bytes 的字跨越上限時整個捨棄：65534 + 「中」= 65537 bytes → 只剩 65534
        let out = body(&format!("{}中", "a".repeat(MAX_BYTES - 2)));
        assert_eq!(out.len(), MAX_BYTES - 2 + 1);
        // 剛好 65536 bytes (65533 + 3)：保留
        let out = body(&format!("{}中", "a".repeat(MAX_BYTES - 3)));
        assert_eq!(out.len(), MAX_BYTES + 1);
        assert!(out.ends_with("中\n"));
        // 不可見字元先移除再計算長度
        assert_eq!(body(&format!("{}\u{200B}", "a".repeat(MAX_BYTES))).len(), MAX_BYTES + 1);
    }

    /// 白名單的名稱後接 `/` 是子群組的 mention (`@alice/sub`)：連同路徑、反斜線跳脫一起判斷，不保留
    #[test]
    fn allowlisted_name_cannot_prefix_a_subgroup_or_other_name() {
        for input in [
            "@alice/sub",
            "@ALICE/Sub",
            "@Alice/sub/deeper",
            "@alice/a/b/c please",
            "@alice/",
            "@alice./sub",
            "@alice\\/sub",
            "@alice\\_x",
            "@alice\\-x",
            "@alice\\.x",
            "@alice\\./sub",
            "@\\_alice",
            "(@alice/sub)",
            "x @bob/team.",
        ] {
            let out = body(input);
            assert!(!out.contains('@'), "{input:?} -> {out:?}");
            assert!(out.contains('＠'), "{input:?} -> {out:?}");
        }
        // 編碼的 `/`：entity 一律跳脫、percent-encoding 不會被解碼
        assert_eq!(body("@alice&#47;sub"), "@alice\\&#47;sub\n");
        assert_eq!(body("@alice&#x2F;sub"), "@alice\\&#x2F;sub\n");
        assert_eq!(body("@alice%2Fsub"), "@alice\\%2Fsub\n");
        // 名稱本身、句尾的 `.` 與其後的一般字元不受影響
        assert_eq!(body("@alice, @bob. ok"), "@alice, @bob. ok\n");
        assert_eq!(body("@alice: see a/b"), "@alice: see a/b\n");
        // 不算 mention 的也不計數
        assert_eq!(body("@alice/x @bob @carol @dave"), "＠alice/x @bob @carol @dave\n");
    }

    /// 行內程式碼原樣保留 (GitLab 不在 code span 內找 mention、引用、HTML)
    #[test]
    fn inline_code_is_kept_verbatim() {
        for (input, want) in [
            ("use `Vec<u8>` here", "use `Vec<u8>` here\n"),
            ("`&mut self` and `@Override`", "`&mut self` and `@Override`\n"),
            ("``a ` b`` <b>", "``a ` b`` &lt;b>\n"),
            ("`a` @all `b`", "`a` ＠all `b`\n"),
            ("`/merge`", "`/merge`\n"),
            ("`gitlab.example.com/g/x#1`", "`gitlab.example.com/g/x#1`\n"),
            ("`x` and\n`@all`", "`x` and\n`@all`\n"),
            // 行首的 quick action 仍跳脫
            ("/merge `x`", "\\/merge `x`\n"),
        ] {
            assert_eq!(body(input), want, "{input:?}");
        }
    }

    /// 反引號無法配對、或配對可能與 GitLab 不同時，一律照一般文字清洗
    #[test]
    fn unsure_code_spans_fall_back_to_escaping() {
        for input in [
            // 沒有配對
            "`@all",
            "``@all`",
            "`@all``",
            // 反斜線跳脫的反引號
            "\\`x` @all `y`",
            "\\``@all`",
            // 跨行的配對 (清單項目等會被 GitLab 切成不同段落)
            "- `a\n- x` y `@all`",
            "`x\na` @all `b`",
            // 連結的網址、title、reference 會吃掉反引號
            "[a](u`) @all `",
            "[a](u \"`\") @all `",
            "[a][`x] @all `\n\n[`x]: /u",
            "[`x]: /u '`' @all `",
            // 表格先切儲存格
            "| `x | y` `@all` z` |",
            "| `a | @all` |",
        ] {
            let out = body(input);
            assert!(!out.contains("@all"), "{input:?} -> {out:?}");
        }
        // 空行之後重新計算
        assert_eq!(body("`a\n\n`@all`"), "`a\n\n`@all`\n");
        // 圍欄內不影響外面的配對
        assert_eq!(body("`a\n```\nb`\n```\n@all `x`"), "`a\n```\nb`\n```\n＠all `x`\n");
    }

    /// description list、info string 含反引號的「圍欄」、link reference 之後的程式碼
    #[test]
    fn fence_edge_cases_follow_commonmark() {
        let out = body("Term\n: ```plantuml\n  Bob -> Alice\n  ```");
        assert!(!out.contains("plantuml"), "{out:?}");
        // 行內程式碼不是圍欄：同一行的文字保留並清洗，之後的行不被當成程式碼
        assert_eq!(body("1. ```npm ci``` installs deps"), "1. ```npm ci``` installs deps\n");
        assert_eq!(body("```a``` x\n@all"), "```a``` x\n＠all\n");
        assert_eq!(body("[^1]: ```code``` x\n@all"), "[^1]: ```code``` x\n＠all\n");
        // link reference definition 不是容器：之後最上層的圍欄照常保留原文
        let out = body("see [docs]\n\n[docs]: https://x\n\n```rust\nfn main() { *p }\n```");
        assert!(out.contains("```\nfn main() { *p }\n```"), "{out:?}");
    }

    /// 不合法的 footnote 標籤不可當成前綴原樣輸出
    #[test]
    fn footnote_prefixes_cannot_carry_payloads() {
        for input in [
            "[^a] @all <img src=https://evil.example/x.png> ]: ```",
            "[^a] @all <img src=x> ![i](https://evil.example/p.png) ]: ~~~",
            "> [^a] @all <b> ]: ```plantuml",
            "- [^a] ![i](https://evil.example/p.png) ]: ```",
            "[^<b>]: ```",
        ] {
            let out = body(input);
            for bad in ["@all", "<img", "<b>", "!["] {
                assert!(!out.contains(bad), "{input:?} -> {out:?}");
            }
        }
        assert_eq!(footnote_label("[^note-1]: x"), Some(10));
        assert_eq!(footnote_label("[^]: x"), None);
        assert_eq!(footnote_label("[^a b]: x"), None);
    }

    /// footnote 定義內開的圍欄：info string 丟棄、圍欄跳脫，之後的圍欄不追蹤
    #[test]
    fn fences_in_footnotes_lose_info_string() {
        for info in ["plantuml", "kroki-graphviz", "mermaid", "PlantUML"] {
            for fence in ["```", "~~~"] {
                let input = format!("x[^1]\n\n[^1]: {fence}{info}\n    Bob -> Alice : hi\n    {fence}");
                let out = body(&input);
                assert!(
                    !out.to_lowercase().contains(&info.to_lowercase()),
                    "{input:?} -> {out:?}"
                );
            }
        }
        let out = body("[^1]: ok\n```\n@all\n```");
        assert!(!out.contains("@all"), "{out:?}");
        // 其他 label (comrak 接受 `]` 與空白以外的字元、cmark-gfm 可含 `\]`) 也是 footnote：圍欄跳脫、info string 丟棄、前綴清洗
        for prefix in [
            "[^a.b]: ",
            "[^注]: ",
            "- [^1.]: ",
            "[^é]: ",
            "[^a\\]: ",
            "[^a\\]:b]: ",
            "> [^1]: [^x.y]: ",
            "[^<b>@all]: ",
        ] {
            for (fence, info) in [("```", "plantuml"), ("~~~", "mermaid"), ("```", "kroki")] {
                let input = format!("x[^a.b]\n\n{prefix}{fence}{info}\n    Bob -> Alice : hi\n    {fence}");
                let out = body(&input);
                assert!(
                    !out.contains(info) && !out.contains("<b>") && !out.contains("@all"),
                    "{input:?} -> {out:?}"
                );
                assert!(
                    out.lines().all(|l| container_fence(l).is_none()),
                    "{input:?} -> {out:?}"
                );
            }
            // 程式碼區塊內：info string 換成 `text`，前綴清洗
            let out = body(&format!("```\n{prefix}```plantuml\n```"));
            assert!(
                !out.contains("plantuml") && !out.contains("<b>") && !out.contains("@all"),
                "{prefix:?} -> {out:?}"
            );
            // 之後的圍欄不追蹤
            let out = body(&format!("{prefix}x\n```\n@all <img src=x>\n```"));
            assert!(!out.contains("@all") && !out.contains("<img"), "{prefix:?} -> {out:?}");
        }
        // 只有後面的 `]:` 接著圍欄 (label 不合格時每個 `]:` 都是可能的結尾)
        assert!(!body("[^a.b]:x]: ```plantuml\nA").contains("plantuml"));
        // `[^a]:` 之後不是圍欄：兩種引擎的 label 都是 `a`，其後是一般文字 (不開程式碼區塊)
        assert!(container_fence("[^a]:x]: ```plantuml").is_none());
        // 同一行有多種切法時取最前面的圍欄，之後都是 info string
        assert!(!body("[^a.b]: ```plantuml ]: ~~~").contains("plantuml"));
    }

    /// 大量 `]:` 的 footnote 前綴：線性時間 (逐一嘗試每種切法會是指數時間，卡住 daemon)
    #[test]
    fn footnote_prefixes_are_scanned_in_linear_time() {
        // 另一個 thread 執行：變慢時在時限內失敗，而不是卡住整個測試
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for unit in ["[^.]:", "[^.]:[^1]:", "[^.]: 1. > ", "[^x\\]:"] {
                let line = unit.repeat(64 * 1024 / unit.len());
                let out = body(&format!("{line}```plantuml\n{line}x"));
                tx.send(out.contains("plantuml")).unwrap();
            }
        });
        for _ in 0..4 {
            let leaked = rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .expect("footnote prefix scan is too slow");
            assert!(!leaked);
        }
    }

    /// 跳脫的圍欄不可留下反引號串、沒有配對的反引號、數學：GitLab 的配對可能不同，`@all` 與 HTML 不可原樣保留
    #[test]
    fn unsure_backtick_pairs_do_not_protect_mentions() {
        for input in [
            "- a\n```\n``@all <img src=https://evil.example/x.png>``\n```",
            "> a\n```\n``@all <img src=https://evil.example/x.png>``\n```",
            "1) x\n```\n``@all <img src=https://evil.example/x.png>``\n```",
            "a ` b ``x`` ``@all <img src=https://evil.example/x.png>``",
            "a ``` b `x` `@all`",
            "$$\n`@all`\n$$",
            "$`@all`$",
            "$$ `@all` $$",
            "$a ` b$ `x` @all <img src=https://evil.example/x.png> `",
            "a $x` y$ `z` @all `",
            "$a`b$ `x` @all <img src=x> `",
            "$x ` y$ <img src=https://evil.example/x.png> @all `",
            "[[x ` y]] <img src=x> @all `",
        ] {
            let out = body(input);
            assert!(!out.contains("@all"), "{input:?} -> {out:?}");
            assert!(!out.contains("<img"), "{input:?} -> {out:?}");
        }
        // 跳脫後的圍欄行沒有連續的反引號
        let out = body("- a\n```\nx\n```");
        assert!(!out.contains("``"), "{out:?}");
    }

    #[test]
    fn code_span_ranges_are_exact() {
        assert_eq!(code_spans(&["a `b` ``c`` d"]), vec![vec![(2, 5), (6, 11)]]);
        assert_eq!(code_spans(&["`a", "b`"]), vec![vec![], vec![]]);
        assert_eq!(code_spans(&["x", "`y` z"]), vec![vec![], vec![(0, 3)]]);
        // 沒有配對的反引號串：整段不保留
        assert_eq!(code_spans(&["x", "`y` `"]), vec![vec![], vec![]]);
        assert_eq!(code_spans(&["```a``b```"]), vec![vec![(0, 10)]]);
        assert_eq!(code_spans(&["`中文` x"]), vec![vec![(0, 8)]]);
    }

    #[test]
    fn mention_limit_counts_across_lines() {
        assert_eq!(body("no mentions"), "no mentions\n");
        assert_eq!(body("@alice\n@bob\n@carol"), "@alice\n@bob\n@carol\n", "exactly 3");
        assert_eq!(
            body("@alice\n@bob\n@carol\n@dave"),
            "@alice\n@bob\n@carol\n＠dave\n",
            "4th on a new line"
        );
        assert_eq!(
            body("@alice @alice @alice @alice"),
            "@alice @alice @alice ＠alice\n",
            "repeats count too"
        );
        assert_eq!(MAX_MENTIONS, 3);
    }

    /// gitlab.comment_filters：關閉的規則不處理，其餘照舊；quick action 一律跳脫；
    /// mention 的 users 模式仍擋 `@all`、`@here`、子群組與 entity、反斜線的繞過寫法
    #[test]
    fn relaxed_filters_only_drop_what_is_off() {
        let run = |off: Relaxed, input: &str| {
            let p = Policy { off, ..policy() };
            sanitize_comment(input, &p)
        };
        let text = "see https://gitlab.example.com/g/p/-/issues/1 and g/p#2 cc @zed\n![x](https://evil.example/a.png) <b>hi</b>\n/merge";
        // 預設：都處理
        let all = run(Relaxed::default(), text);
        for want in [
            "gitlab[.]example[.]com",
            "g/p\\#2",
            "＠zed",
            "!\\[x]",
            "&lt;b>",
            "\\/merge",
        ] {
            assert!(all.contains(want), "{want}: {all}");
        }
        // 各自關閉
        let links = run(
            Relaxed {
                links: true,
                ..Default::default()
            },
            text,
        );
        assert!(
            links.contains("https://gitlab[.]example[.]com/g/p/-/issues/1") && links.contains("g/p\\#2"),
            "{links}"
        );
        let refs = run(
            Relaxed {
                refs: true,
                ..Default::default()
            },
            text,
        );
        assert!(refs.contains("and g/p#2") && refs.contains("[.]"), "{refs}");
        let embeds = run(
            Relaxed {
                embeds: true,
                ..Default::default()
            },
            text,
        );
        // embeds 只關閉時：圖片保留；HTML 仍跳脫 (HTML 會改變區塊切分，讓其他規則被繞過)
        assert!(
            embeds.contains("![x](https://evil.example/a.png) &lt;b>hi") && embeds.contains("＠zed"),
            "{embeds}"
        );
        for bypass in [
            "<details>\n```\n@all g/p#1\n```\n</details>",
            "<span title=\"`\">@all g/p#1</span> `",
        ] {
            let out = run(
                Relaxed {
                    embeds: true,
                    ..Default::default()
                },
                bypass,
            );
            assert!(out.contains("&lt;"), "{out}");
        }
        // entity：去連結化還開著時仍跳脫 (`gitlab&#46;example&#46;com`)
        let ent = run(
            Relaxed {
                refs: true,
                mention_any: true,
                ..Default::default()
            },
            "https://gitlab&#46;example&#46;com/x",
        );
        assert!(ent.contains("\\&#46;"), "{ent}");
        // links 關閉、refs 開著：MR、Issue 的網址仍去連結化 (GitLab 當成引用)，檔案等保留
        let mixed = run(
            Relaxed {
                links: true,
                ..Default::default()
            },
            "a https://gitlab.example.com/o/p/-/issues/5 b https://GITLAB.example.com/o/p/-/blob/main/a.rs c https://gitlab.example.com/o/p/-/blob/x#L1 d https://gitlab.example.com/o/p/-/merge_requests/2/diffs e https://gitlab.example.com/o/p",
        );
        assert!(
            mixed.contains("a https://gitlab[.]example[.]com/o/p/-/issues/5"),
            "{mixed}"
        );
        assert!(
            mixed.contains("b https://GITLAB.example.com/o/p/-/blob/main/a.rs"),
            "{mixed}"
        );
        assert!(mixed.contains("c https://gitlab[.]example"), "{mixed}");
        assert!(mixed.contains("d https://gitlab[.]example"), "{mixed}");
        assert!(mixed.contains("e https://gitlab[.]example"), "{mixed}");
        for bypass in [
            "https://gitlab.example.com/o/p/-/blob/../issues/5",
            "https://gitlab.example.com/o/p/-/blob/x/-/issues/5",
            "https://gitlab.example.com/o/p/-/blob/x?y=/-/issues/5",
            "https://gitlab.example.com/o/p/-/blob/x%2F..%2Fissues/5",
        ] {
            let out = run(
                Relaxed {
                    links: true,
                    ..Default::default()
                },
                bypass,
            );
            assert!(out.contains("gitlab[.]example[.]com"), "{out}");
        }
        // 全部關閉：quick action 仍跳脫
        let none = run(
            Relaxed {
                refs: true,
                links: true,
                mention_any: true,
                embeds: true,
                mention_users: false,
            },
            text,
        );
        assert!(
            none.contains("@zed") && none.contains("<b>hi</b>") && none.ends_with("\\/merge\n"),
            "{none}"
        );
        // users：任何名稱 (最多 3 個)，@all、@here、子群組、entity 與反斜線寫法仍跳脫
        let users = Relaxed {
            mention_users: true,
            ..Default::default()
        };
        let out = run(
            users,
            "@zed @yy @xx @ww @all @HERE @grp/sub &#64;all \\&#64;all @a\\_l\\_l",
        );
        assert!(out.starts_with("@zed @yy @xx ＠ww ＠all ＠HERE ＠grp/sub"), "{out}");
        assert!(!out.contains("&#64;all") || out.contains("\\&#64;all"), "{out}");
        assert_eq!(out.matches('@').count(), 3, "{out}");
        // embeds 關閉：圍欄保留 info string；預設丟掉
        let src = "~~~plantuml\nA -> B\n~~~\n";
        assert_eq!(
            run(
                Relaxed {
                    embeds: true,
                    ..Default::default()
                },
                src
            ),
            src
        );
        assert_eq!(run(Relaxed::default(), src), "~~~\nA -> B\n~~~\n");
        // 程式碼區塊內的 quick action 仍處理
        let code = run(none_relaxed(), "```\n/merge\n```");
        assert!(code.contains(" /merge"), "{code}");
    }

    fn none_relaxed() -> Relaxed {
        Relaxed {
            refs: true,
            links: true,
            mention_any: true,
            embeds: true,
            mention_users: false,
        }
    }
}

//! 呼叫工具前掃描指定的內容 (`docs/security.md`「呼叫工具前的掃描」)：使用者設定字串或 Pattern，Agent 要送到外部的內容含有它時
//! 擋下、請使用者核准或通知。容器內的 hook 把內容送來，由這裡比對；規則的值不進容器。
//!
//! 每條規則比對兩份文字：原文，與還原 `%40`、`\u0040`、`&#64;` 後的。字串不分大小寫，另比對整串的 hex 與 base64。
//! 只防不小心：壓縮、加密或拆開的內容比對不到。

pub mod results;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use regex::bytes::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use uran_web_proto::tool_scan::{
    self as proto, MAX_EXCEPTIONS, MAX_PATTERN, MAX_RULE_NAME, MAX_RULES, MAX_SCOPE, MIN_LITERAL, ScanAction, ScanTool,
};

use crate::error::{Error, Result};

/// 編譯後的上限：太大的 Pattern 在儲存時拒絕
const SIZE_LIMIT: usize = 1 << 20;
/// 短於這個長度的字串不比對 hex 與 base64：會誤中亂數
const MIN_ENCODED: usize = 8;
/// 還原編碼最多幾層 (`%2540`)
const MAX_DECODE: usize = 3;
/// 一段文字最多列幾處
const MAX_HITS: usize = 100;

/// `[tool_scan]`：沒有規則時不檢查任何東西
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct ToolScanConfig {
    pub enabled: bool,
    pub commands: bool,
    pub scripts: bool,
    pub web: bool,
    pub mcp: bool,
    pub posts: bool,
    /// 寫檔不會送到外部：預設不查
    pub files: bool,
    /// 檢查工具的結果 (`[tool_scan.results]`)：與 `enabled` 無關，各自開關
    pub results: results::ResultScan,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub rules: BTreeMap<String, Rule>,
}

impl Default for ToolScanConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            commands: true,
            scripts: true,
            web: true,
            mcp: true,
            posts: true,
            files: false,
            results: Default::default(),
            rules: BTreeMap::new(),
        }
    }
}

/// `[tool_scan.rules.<名稱>]`
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub pattern: String,
    /// `pattern` 是 regex，不是字串
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub regex: bool,
    #[serde(default)]
    pub action: ScanAction,
    /// 空的為全部的 Agent
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<String>,
    /// 不算命中的寫法 (字串，不分大小寫)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub except: Vec<String>,
    /// 檢查哪些工具；沒有時跟著 `[tool_scan]`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<ScanTool>>,
    /// 檢查工具的結果 ([`results`])，不是送出的內容
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub results: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
}

impl Rule {
    pub fn view(&self, name: &str) -> proto::ScanRule {
        proto::ScanRule {
            name: name.into(),
            pattern: self.pattern.clone(),
            regex: self.regex,
            action: self.action,
            agents: self.agents.clone(),
            except: self.except.clone(),
            tools: self.tools.clone(),
            results: self.results,
            paused: self.paused,
        }
    }

    pub fn of(v: &proto::ScanRule) -> Self {
        Self {
            pattern: v.pattern.clone(),
            regex: v.regex,
            action: v.action,
            agents: v.agents.clone(),
            except: v.except.clone(),
            tools: v.tools.clone(),
            results: v.results,
            paused: v.paused,
        }
    }

    fn check(&self, name: &str) -> Result<()> {
        let bad = |what: String| Err(Error::new(format!("tool_scan.rules.{name:?}: {what}")));
        if !proto::valid_line(name, MAX_RULE_NAME) {
            return bad(format!("a rule name is one line of 1..={MAX_RULE_NAME} characters"));
        }
        if self.agents.len() > MAX_SCOPE {
            return bad(format!("at most {MAX_SCOPE} agents"));
        }
        if self.tools.as_ref().is_some_and(Vec::is_empty) {
            return bad("list at least one tool, or remove `tools` to use the shared settings".into());
        }
        if self.results && self.tools.is_some() {
            return bad("a rule for tool results does not use `tools`".into());
        }
        // WebUI 的型別不收重複的
        let repeated = |l: &[String]| l.iter().collect::<std::collections::HashSet<_>>().len() < l.len();
        let tools = self.tools.as_deref().unwrap_or_default();
        if repeated(&self.agents)
            || repeated(&self.except)
            || tools.iter().collect::<std::collections::HashSet<_>>().len() < tools.len()
        {
            return bad("agents, except and tools must not list the same value twice".into());
        }
        match Matcher::new(&self.pattern, self.regex, &self.except) {
            Ok(_) => Ok(()),
            Err(e) => bad(e.0),
        }
    }
}

impl ToolScanConfig {
    pub fn check(&self) -> Result<()> {
        if self.rules.len() > MAX_RULES {
            return Err(Error::new(format!("tool_scan.rules: at most {MAX_RULES} rules")));
        }
        self.results.check()?;
        self.rules.iter().try_for_each(|(n, r)| r.check(n))
    }

    fn shared(&self, tool: ScanTool) -> bool {
        match tool {
            ScanTool::Commands => self.commands,
            ScanTool::Scripts => self.scripts,
            ScanTool::Web => self.web,
            ScanTool::Mcp => self.mcp,
            ScanTool::Posts => self.posts,
            ScanTool::Files => self.files,
        }
    }

    fn covers(&self, r: &Rule, tool: ScanTool) -> bool {
        self.enabled
            && !r.paused
            && !r.results
            && r.tools
                .as_ref()
                .map_or_else(|| self.shared(tool), |l| l.contains(&tool))
    }

    /// 有規則要檢查的工具 (不分 Agent：由 [`scan`] 判斷)
    pub fn tools_on(&self) -> Vec<ScanTool> {
        let on = |t: &ScanTool| self.rules.values().any(|r| self.covers(r, *t));
        ScanTool::ALL.into_iter().filter(on).collect()
    }

    /// 規則沒有自己選時檢查的工具
    pub fn tools_shared(&self) -> Vec<ScanTool> {
        ScanTool::ALL.into_iter().filter(|t| self.shared(*t)).collect()
    }

    /// 比 `old` 少檢查，或處理得比較寬。換掉比對的內容也算：原本的不再檢查
    pub fn loosens(&self, old: &Self) -> bool {
        results::loosens(self, old) || self.sends_more(old)
    }

    fn sends_more(&self, old: &Self) -> bool {
        old.rules.iter().any(|(name, o)| {
            let now = self.rules.get(name);
            ScanTool::ALL.into_iter().filter(|t| old.covers(o, *t)).any(|t| {
                !now.is_some_and(|n| {
                    self.covers(n, t)
                        && n.action >= o.action
                        && (&n.pattern, n.regex) == (&o.pattern, o.regex)
                        && (n.agents.is_empty()
                            || !o.agents.is_empty() && o.agents.iter().all(|a| n.agents.contains(a)))
                        && n.except.iter().all(|e| o.except.contains(e))
                })
            })
        })
    }
}

/// 一條規則的比對
pub struct Matcher {
    plain: Regex,
    /// 字串的 hex 與 base64 (只比對原文)
    encoded: Option<Regex>,
    except: Option<Regex>,
}

fn build(pattern: &str, any_case: bool) -> std::result::Result<Regex, regex::Error> {
    RegexBuilder::new(pattern)
        .case_insensitive(any_case)
        .size_limit(SIZE_LIMIT)
        .build()
}

impl Matcher {
    pub fn new(pattern: &str, regex: bool, except: &[String]) -> Result<Self> {
        if !proto::valid_line(pattern, MAX_PATTERN) {
            return Err(Error::new(format!(
                "the pattern must be one line of 1..={MAX_PATTERN} characters without spaces at either end"
            )));
        }
        if !regex && pattern.chars().count() < MIN_LITERAL {
            return Err(Error::new(format!(
                "a string needs at least {MIN_LITERAL} characters; shorter ones match ordinary text (use a regex with \\b instead)"
            )));
        }
        if except.len() > MAX_EXCEPTIONS || !except.iter().all(|e| proto::valid_line(e, MAX_PATTERN)) {
            return Err(Error::new(format!(
                "at most {MAX_EXCEPTIONS} exceptions, each one line of 1..={MAX_PATTERN} characters"
            )));
        }
        let plain = if regex {
            build(pattern, false).map_err(|e| match e {
                regex::Error::CompiledTooBig(_) => Error::new("the regex is too large"),
                // 原文有好幾行 (標出位置)：只留最後一行的原因
                e => Error::new(format!(
                    "invalid regex: {}",
                    e.to_string()
                        .lines()
                        .last()
                        .unwrap_or_default()
                        .trim()
                        .trim_start_matches("error: ")
                )),
            })?
        } else {
            literal(&[pattern.to_string()], true)?
        };
        if plain.is_match(b"") {
            return Err(Error::new("the regex matches empty text; it would match everything"));
        }
        Ok(Self {
            plain,
            encoded: (!regex && pattern.len() >= MIN_ENCODED)
                .then(|| encoded(pattern))
                .transpose()?,
            except: (!except.is_empty()).then(|| literal(except, true)).transpose()?,
        })
    }

    /// 命中的位置 (原文的 byte)，依序、不重疊
    fn spans(&self, texts: &Texts) -> Vec<(usize, usize)> {
        let mut out: Vec<(usize, usize)> = Vec::new();
        for t in &texts.0 {
            let skipped: Vec<_> = self
                .except
                .iter()
                .flat_map(|e| e.find_iter(&t.bytes))
                .map(|m| (m.start(), m.end()))
                .filter(|s| whole(&t.bytes, *s))
                .collect();
            let hits = self
                .plain
                .find_iter(&t.bytes)
                .map(|m| (m.start(), m.end()))
                .filter(|(a, b)| a < b && !skipped.iter().any(|(x, y)| x <= a && b <= y));
            out.extend(hits.take(MAX_HITS).map(|(a, b)| t.source(a, b)));
        }
        if let Some(e) = &self.encoded {
            out.extend(
                e.find_iter(&texts.0[0].bytes)
                    .take(MAX_HITS)
                    .map(|m| (m.start(), m.end())),
            );
        }
        merged(out)
    }
}

/// 例外要是完整的字：`noreply@example.com` 不放過 `xnoreply@example.com`
fn whole(text: &[u8], (start, end): (usize, usize)) -> bool {
    let word = |b: Option<&u8>| b.is_some_and(|b| b.is_ascii_alphanumeric());
    !(start > 0 && word(text.get(start - 1)) && word(text.get(start)))
        && !(word(text.get(end)) && word(text.get(end - 1)))
}

fn literal(list: &[String], any_case: bool) -> Result<Regex> {
    // 長的先比對：`a.com` 與 `a.com.tw` 都在時取完整的
    let mut list: Vec<_> = list.iter().map(|s| regex::escape(s)).collect();
    list.sort_by_key(|s| std::cmp::Reverse(s.len()));
    build(&list.join("|"), any_case).map_err(|_| Error::new("the pattern is too large"))
}

/// 整串的 hex 與 base64：照原樣與小寫的各比對。base64 在一段文字的中間時 (`user:pass`) 依前面的長度有 3 種寫法
fn encoded(pattern: &str) -> Result<Regex> {
    let mut forms = Vec::new();
    let lower = pattern.to_lowercase();
    for raw in [pattern, lower.as_str()] {
        let hex: String = raw.bytes().map(|b| format!("{b:02x}")).collect();
        forms.push(format!("(?i:{hex})"));
        for (shift, skip) in [(0, 0), (1, 2), (2, 3)] {
            let mut bytes = vec![0; shift];
            bytes.extend_from_slice(raw.as_bytes());
            let b64 = crate::sanitize::base64(&bytes);
            // 頭尾會受鄰近文字影響的字元不比對；`+/` 在 base64url 是 `-_`
            let core = &b64[skip..bytes.len() * 8 / 6];
            forms.push(core.replace('+', "[+-]").replace('/', "[/_]"));
        }
    }
    forms.dedup();
    build(&forms.join("|"), false).map_err(|_| Error::new("the pattern is too large"))
}

fn merged(mut spans: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    spans.sort_unstable();
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (a, b) in spans {
        match out.last_mut() {
            Some(l) if a < l.1 => l.1 = l.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// 要比對的一種寫法；`from`：每個 byte 在原文的 (頭, 尾)，沒有時就是原文
struct Form {
    bytes: Vec<u8>,
    from: Option<Vec<(usize, usize)>>,
}

impl Form {
    fn source(&self, start: usize, end: usize) -> (usize, usize) {
        match &self.from {
            None => (start, end),
            Some(f) => (f[start].0, f[end - 1].1),
        }
    }
}

/// 原文與還原編碼後的
struct Texts(Vec<Form>);

impl Texts {
    fn new(text: &str) -> Self {
        let mut forms = vec![Form {
            bytes: text.as_bytes().to_vec(),
            from: None,
        }];
        for _ in 0..MAX_DECODE {
            let Some(next) = decoded(forms.last().expect("never empty")) else {
                break;
            };
            forms.push(next);
        }
        Self(forms)
    }
}

/// 還原 `%40`、`\u0040`、`\x40` 與 `&#64;`、`&#x40;`；沒有時為 `None`
fn decoded(f: &Form) -> Option<Form> {
    let t = &f.bytes;
    let mut out = Form {
        bytes: Vec::with_capacity(t.len()),
        from: Some(Vec::with_capacity(t.len())),
    };
    let from = out.from.as_mut().expect("set above");
    let (mut i, mut changed) = (0, false);
    while i < t.len() {
        if let Some((bytes, len)) = escape(&t[i..]) {
            let at = f.source(i, i + len);
            from.extend(std::iter::repeat_n(at, bytes.len()));
            out.bytes.extend(bytes);
            i += len;
            changed = true;
        } else {
            out.bytes.push(t[i]);
            from.push(f.source(i, i + 1));
            i += 1;
        }
    }
    changed.then_some(out)
}

/// 開頭的跳脫寫法代表的 bytes 與它的長度
fn escape(t: &[u8]) -> Option<(Vec<u8>, usize)> {
    let hex = |s: &[u8]| {
        let s = std::str::from_utf8(s)
            .ok()
            .filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))?;
        u32::from_str_radix(s, 16).ok()
    };
    let utf8 = |c: u32| Some(char::from_u32(c)?.to_string().into_bytes());
    match t {
        [b'%', a, b, ..] => Some((vec![hex(&[*a, *b])? as u8], 3)),
        [b'\\', b'x', a, b, ..] => Some((utf8(hex(&[*a, *b])?)?, 4)),
        [b'\\', b'u', b'{', rest @ ..] => {
            let n = rest.iter().take(7).position(|b| *b == b'}').filter(|n| *n > 0)?;
            Some((utf8(hex(&rest[..n])?)?, n + 4))
        }
        [b'\\', b'u', a, b, c, d, ..] => Some((utf8(hex(&[*a, *b, *c, *d])?)?, 6)),
        [b'&', b'#', rest @ ..] => {
            let n = rest.iter().take(8).position(|b| *b == b';').filter(|n| *n > 0)?;
            let code = match &rest[..n] {
                [b'x' | b'X', h @ ..] if !h.is_empty() => hex(h)?,
                d if d.iter().all(u8::is_ascii_digit) => std::str::from_utf8(d).ok()?.parse().ok()?,
                _ => return None,
            };
            Some((utf8(code)?, n + 3))
        }
        _ => None,
    }
}

/// `tool_scan.try`：命中的位置，以字元計
pub fn try_text(t: &proto::ScanTry) -> Result<Vec<(usize, usize)>> {
    let m = Matcher::new(&t.pattern, t.regex, &t.except)?;
    let chars = |at: usize| t.text[..floor(&t.text, at)].chars().count();
    Ok(m.spans(&Texts::new(&t.text))
        .into_iter()
        .map(|(a, b)| (chars(a), chars(b)))
        .collect())
}

/// 要比對的一段內容。`line`、`column`：第一個字在原本的內容中的位置 (從 1 起算；長的內容分段送)
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub tool: ScanTool,
    /// 給 Agent 與使用者看的位置 (`Bash command`、檔案路徑、參數名稱)
    pub name: String,
    pub text: String,
    #[serde(default = "one")]
    pub line: usize,
    #[serde(default = "one")]
    pub column: usize,
    /// 由別段換一種寫法 (展開變數、去掉引號)：那一段沒有命中的規則才列出
    #[serde(default)]
    pub derived: bool,
}

fn one() -> usize {
    1
}

impl Part {
    pub fn new(tool: ScanTool, name: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            tool,
            name: name.into(),
            text: text.into(),
            line: 1,
            column: 1,
            derived: false,
        }
    }
}

/// `at` 之前有幾行、那一行的第幾個字；`from`：`text` 的第一個字的位置
fn place(text: &str, from: (usize, usize), at: usize) -> (usize, usize) {
    // `(?-u:…)` 的 regex 可以停在一個字的中間
    let before = &text[..floor(text, at)];
    let line = before.matches('\n').count();
    let chars = before.rsplit('\n').next().unwrap_or_default().chars().count();
    (from.0 + line, if line == 0 { from.1 + chars } else { chars + 1 })
}

/// `Bash command, line 1, columns 18-31`
fn place_of(name: &str, text: &str, from: (usize, usize), (a, b): (usize, usize)) -> String {
    let (line, first) = place(text, from, a);
    let (last, to) = place(text, from, b);
    if line == last {
        format!(
            "{name}, line {line}, columns {first}-{}",
            to.saturating_sub(1).max(first)
        )
    } else {
        format!("{name}, lines {line}-{last}")
    }
}

/// 命中的規則
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub rule: String,
    pub action: ScanAction,
    /// `Bash command, line 1, columns 18-31`
    pub at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// 由嚴到寬
    pub found: Vec<Found>,
    /// 命中的那一段，命中的內容換成 `[<規則名稱>]`
    pub excerpt: String,
}

impl Report {
    pub fn action(&self) -> Option<ScanAction> {
        self.found.first().map(|f| f.action)
    }

    /// `rule "a": <位置>; rule "b": …`
    pub fn places(&self) -> String {
        const SHOWN: usize = 5;
        let mut out: Vec<String> = self
            .found
            .iter()
            .take(SHOWN)
            .map(|f| format!("rule {:?}: {}", f.rule, f.at))
            .collect();
        if self.found.len() > SHOWN {
            out.push(format!("and {} more", self.found.len() - SHOWN));
        }
        out.join("; ")
    }
}

/// `i` 在一個字的中間時退到它的開頭 (標準函式庫的要 Rust 1.91)
fn floor(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// 摘錄的字元數
const EXCERPT: usize = 160;

type Compiled = Vec<(String, Rule, Matcher)>;

fn compiled(cfg: &ToolScanConfig) -> Result<Arc<Compiled>> {
    static LAST: Mutex<Option<(ToolScanConfig, Arc<Compiled>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, c)) = last.as_ref().filter(|(k, _)| k == cfg) {
        return Ok(c.clone());
    }
    let new: Result<Compiled> = cfg
        .rules
        .iter()
        .map(|(n, r)| Ok((n.clone(), r.clone(), Matcher::new(&r.pattern, r.regex, &r.except)?)))
        .collect();
    let new = Arc::new(new?);
    *last = Some((cfg.clone(), new.clone()));
    Ok(new)
}

/// `agent` 要送出的內容含有哪些規則的內容。`known`：設定內有這個 Agent；沒有時適用全部的規則
pub fn scan(cfg: &ToolScanConfig, agent: &str, known: bool, parts: &[Part]) -> Result<Report> {
    let rules = compiled(cfg)?;
    let mut report = Report::default();
    for p in parts {
        let applies: Vec<_> = rules
            .iter()
            .filter(|(name, r, _)| {
                !(p.derived && report.found.iter().any(|f| f.rule == *name))
                    && cfg.covers(r, p.tool)
                    && (r.agents.is_empty() || !known || r.agents.iter().any(|a| a == agent))
            })
            .collect();
        if applies.is_empty() {
            continue;
        }
        let texts = Texts::new(&p.text);
        let mut spans = Vec::new();
        for (name, r, m) in applies {
            for (a, b) in m.spans(&texts) {
                spans.push((a, b, name.as_str()));
                report.found.push(Found {
                    rule: name.clone(),
                    action: r.action,
                    at: place_of(&p.name, &p.text, (p.line, p.column), (a, b)),
                });
            }
        }
        if report.excerpt.is_empty() && !spans.is_empty() {
            report.excerpt = excerpt(&p.text, spans);
        }
    }
    report.found.sort_by_key(|f| std::cmp::Reverse(f.action));
    report.found.dedup();
    Ok(report)
}

/// 命中的內容換成 `[<規則名稱>]`，留第一處附近的 [`EXCERPT`] 個字
fn excerpt(text: &str, mut spans: Vec<(usize, usize, &str)>) -> String {
    spans.sort_unstable();
    // 還原編碼的位置都在字元的邊界；不是時往外取
    let ceil = |mut i: usize| {
        while !text.is_char_boundary(i) {
            i += 1;
        }
        i
    };
    let first = floor(text, spans[0].0);
    let mut out = text[..first]
        .char_indices()
        .rev()
        .nth(EXCERPT / 2 - 1)
        .map_or_else(|| text[..first].to_string(), |(i, _)| format!("…{}", &text[i..first]));
    let mut at = first;
    for (a, b, name) in spans {
        let (a, b) = (floor(text, a), ceil(b));
        if b <= at {
            continue;
        }
        if a >= at {
            out += &text[at..a];
            out += &format!("[{name}]");
        }
        at = b;
        if out.chars().count() > EXCERPT {
            break;
        }
    }
    out += &text[at..].chars().take(EXCERPT).collect::<String>();
    if out.chars().count() > EXCERPT {
        out = out.chars().take(EXCERPT).collect::<String>() + "…";
    }
    out
}

#[cfg(test)]
mod tests;

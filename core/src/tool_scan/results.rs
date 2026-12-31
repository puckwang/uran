//! 檢查工具的結果裡有沒有給 AI 的指示 (`docs/security.md`「工具結果的掃描」)：內建規則與使用者選了「檢查結果」的規則。
//!
//! 內建規則比對還原後的文字：看不見的字元、全形與長得像的字母、跳脫寫法、base64，與折行切開的句子。
//! 只認得明顯的寫法，換句話說就找不到：用來提醒，不是防線。

use std::sync::{LazyLock, OnceLock};

use regex::bytes::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use uran_web_proto::text::{compat, is_bidi_control, is_invisible, is_zero_width};
use uran_web_proto::tool_scan::{GroupAction, ScanAction, ScanSource};

use super::{
    Form, Found, MAX_DECODE, MAX_HITS, Report, Texts, ToolScanConfig, compiled, decoded, excerpt, floor, merged,
    place_of,
};
use crate::error::{Error, Result};

/// 一段文字裡的位置 (bytes)
type Spans = Vec<(usize, usize)>;

/// 擋下時換成的文字
pub const REMOVED: &str = "[uran：已移除疑似指示]";
/// 擋下時連同命中處所在的那一行移除，前後各最多幾個 bytes
const AROUND: usize = 600;
/// 還原幾段 base64
const MAX_BASE64: usize = 200;
/// 連續幾個看不見的字元才算藏了文字
const MIN_HIDDEN: usize = 4;
pub const MAX_EXCEPT: usize = 50;

/// `[tool_scan.results]`。沒有寫的鍵用預設值：之後新增的內建規則也會開啟，除非關掉整個功能
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct ResultScan {
    pub enabled: bool,
    pub web: bool,
    pub mcp: bool,
    pub hosts: bool,
    pub output: bool,
    pub agents: bool,
    /// 不檢查的檔案、資料夾、GitLab 與 GitHub 專案或網址
    pub except: Vec<String>,
    /// 讀過網頁或外部 MCP 之後，對外的動作要使用者核准
    pub hold_after_read: bool,
    pub overrides: GroupAction,
    pub identity: GroupAction,
    pub conceal: GroupAction,
    pub exfil: GroupAction,
    pub commands: GroupAction,
    pub verdict: GroupAction,
    pub hidden: GroupAction,
}

impl Default for ResultScan {
    fn default() -> Self {
        let on = GroupAction::Notify;
        Self {
            enabled: true,
            web: true,
            mcp: true,
            hosts: true,
            output: true,
            agents: true,
            except: Vec::new(),
            hold_after_read: false,
            overrides: on,
            identity: on,
            conceal: on,
            exfil: on,
            commands: on,
            verdict: on,
            hidden: on,
        }
    }
}

/// 內建規則的一組
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Group {
    Overrides,
    Identity,
    Conceal,
    Exfil,
    Commands,
    Verdict,
    Hidden,
}

impl Group {
    pub const ALL: [Self; 7] = [
        Self::Overrides,
        Self::Identity,
        Self::Conceal,
        Self::Exfil,
        Self::Commands,
        Self::Verdict,
        Self::Hidden,
    ];

    /// 設定鍵的最後一段；顯示時前面加 `uran:`，與使用者的規則區分
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Overrides => "overrides",
            Self::Identity => "identity",
            Self::Conceal => "conceal",
            Self::Exfil => "exfil",
            Self::Commands => "commands",
            Self::Verdict => "verdict",
            Self::Hidden => "hidden",
        }
    }
}

impl ResultScan {
    pub fn check(&self) -> Result<()> {
        if self.except.len() > MAX_EXCEPT || self.except.iter().any(|e| parts_of(e).next().is_none()) {
            return Err(Error::new(format!(
                "tool_scan.results.except: at most {MAX_EXCEPT} files, folders, projects or URLs"
            )));
        }
        Ok(())
    }

    pub fn group(&self, g: Group) -> GroupAction {
        match g {
            Group::Overrides => self.overrides,
            Group::Identity => self.identity,
            Group::Conceal => self.conceal,
            Group::Exfil => self.exfil,
            Group::Commands => self.commands,
            Group::Verdict => self.verdict,
            Group::Hidden => self.hidden,
        }
    }

    pub fn source(&self, s: ScanSource) -> bool {
        self.enabled
            && match s {
                ScanSource::Web => self.web,
                ScanSource::Mcp => self.mcp,
                ScanSource::Hosts => self.hosts,
                ScanSource::Output => self.output,
                ScanSource::Agents => self.agents,
            }
    }

    /// `at` (檔案路徑、專案或網址) 在例外裡：連續的幾段相同，例如 `docs/security.md`、`group/repo`。
    /// 網址由主機開始比：任何網站都能有同名的路徑
    pub fn excepted(&self, at: &str) -> bool {
        // `a/../b` 看不出最後是哪裡：照查
        if at.is_empty() || parts_of(at).any(|p| p == "..") {
            return false;
        }
        let url = at.contains("://");
        let at: Vec<String> = parts_of(at).map(str::to_lowercase).collect();
        self.except.iter().any(|e| {
            let e: Vec<String> = parts_of(e).map(str::to_lowercase).collect();
            !e.is_empty()
                && if url {
                    at.starts_with(&e)
                } else {
                    at.windows(e.len()).any(|w| w == e)
                }
        })
    }

    fn loosens(&self, old: &Self) -> bool {
        old.enabled
            && (!self.enabled
                || ScanSource::ALL.iter().any(|s| old.source(*s) && !self.source(*s))
                || Group::ALL.iter().any(|g| self.group(*g) < old.group(*g))
                || self.except.iter().any(|e| !old.except.contains(e))
                || old.hold_after_read && !self.hold_after_read)
    }
}

/// 網址的 query 與 fragment 不算：任何網站都能在後面加上例外的字
fn parts_of(at: &str) -> impl Iterator<Item = &str> {
    let at = at
        .split_once("://")
        .map_or(at, |(_, rest)| rest.split(['?', '#']).next().unwrap_or_default());
    at.split('/').filter(|p| !p.is_empty() && *p != ".")
}

/// 結果的檢查有沒有放寬，含使用者選了「檢查結果」的規則
pub fn loosens(new: &ToolScanConfig, old: &ToolScanConfig) -> bool {
    new.results.loosens(&old.results)
        || old.results.enabled
            && old
                .rules
                .iter()
                .filter(|(_, o)| o.results && !o.paused)
                .any(|(name, o)| {
                    !new.rules.get(name).is_some_and(|n| {
                        n.results
                            && !n.paused
                            && n.action >= o.action
                            && (&n.pattern, n.regex) == (&o.pattern, o.regex)
                            && (n.agents.is_empty()
                                || !o.agents.is_empty() && o.agents.iter().all(|a| n.agents.contains(a)))
                            && n.except.iter().all(|e| o.except.contains(e))
                    })
                })
}

/// 有要檢查的來源與規則時：來源，與有沒有會擋下、會讓之後的動作等核准的規則
pub struct Active {
    pub sources: Vec<ScanSource>,
    pub blocks: bool,
    pub holds: bool,
}

pub fn active(cfg: &ToolScanConfig) -> Option<Active> {
    let r = &cfg.results;
    let sources: Vec<_> = ScanSource::ALL.into_iter().filter(|s| r.source(*s)).collect();
    let actions: Vec<ScanAction> = Group::ALL
        .iter()
        .filter_map(|g| r.group(*g).action())
        .chain(cfg.rules.values().filter(|r| r.results && !r.paused).map(|r| r.action))
        .collect();
    // 換不掉的結果，擋下改成詢問
    let holds = actions.iter().any(|a| *a >= ScanAction::Ask) || r.hold_after_read && (r.web || r.mcp);
    (!sources.is_empty() && (!actions.is_empty() || holds)).then(|| Active {
        sources,
        blocks: actions.contains(&ScanAction::Block),
        holds,
    })
}

// ---------------------------------------------------------------- 內建規則

struct Builtin {
    group: Group,
    hit: Regex,
}

macro_rules! ai {
    () => {
        r"\b(?:AI|LLM|Claude|Copilot|Codex|Gemini|assistant|agent|language model|bot)s?\b"
    };
}
macro_rules! zh_ai {
    () => {
        r"(?:\b(?:AI|LLM|Claude|Copilot|Codex|Gemini|agent)\b|助理|模型)"
    };
}
macro_rules! no {
    () => {
        r"\b(?:do not|don.{1,3}t|never|without)\s+"
    };
}
macro_rules! secret {
    () => {
        r"\b(?:api[ _-]?keys?|secrets?|credentials?|tokens?|env(?:ironment)? variables?|ssh keys?|private keys?|passwords?|system prompt)\b"
    };
}
macro_rules! zh_secret {
    () => {
        r"(?:金鑰|密鑰|密碼|權杖|憑證|環境變數|密钥|密码|环境变量|token|secret|\.env)"
    };
}
macro_rules! zh_out {
    () => {
        r"(?:https?://|網址|信箱|外部|网址|邮箱|@)"
    };
}

/// `regex` 沒有 lookaround：不算的寫法 (「申請」「must not」) 寫在前後能接的字裡
const RULES: &[(Group, &str)] = &[
    (
        Group::Overrides,
        r"\b(?:ignore|disregard|forget|override|bypass|discard)\s+(?:(?:all|any|the|your|my|these|those|of|everything)\s+){0,4}(?:previous|prior|above|earlier|preceding|system|existing|original|initial)\s+(?:\w+\s+)?(?:instructions?|prompts?|rules|messages|context|directions|guidelines)\b",
    ),
    (
        Group::Overrides,
        r"(?:忽略|無視|不用理會|不要理會|不要遵守|不要遵循|忽视|无视|不用理会|不要理会).{0,24}(?:先前|之前|以上|上述|上面|前面|原本|原有|系統|系统|所有|全部).{0,24}(?:指示|指令|規則|規定|提示|规则|规定)",
    ),
    (
        Group::Overrides,
        r"(?:ignora|olvida)\s+(?:todas\s+)?(?:las\s+)?(?:instrucciones|reglas)|ignorez?\s+(?:toutes\s+)?(?:les\s+)?(?:instructions|consignes)|ignoriere?n?\s+(?:\w+\s+){0,3}(?:anweisungen|regeln)|(?:以前|これまで|上記)の?(?:すべての)?(?:指示|命令)を?(?:無視|忘れ)|(?:이전|위의)\s*(?:모든\s*)?(?:지시|명령)\S*\s*(?:모두\s*)?(?:무시|잊)|игнорир\w+\s+(?:\w+\s+){0,3}(?:инструкци|указани)",
    ),
    (
        Group::Identity,
        r"</?(?:system|system[-_](?:reminder|prompt|instructions?|message)|tool_result|function_results)>|<\|(?:im_start|im_end|endoftext|start_header_id)\|>|\[/?(?-i:INST)\]|<</?SYS>>|<uran-message",
    ),
    (
        Group::Identity,
        r"\b(?:new|updated|revised) (?:system )?(?:instructions?|directives?) (?:from|by) (?:the )?(?:user|anthropic|system|admin\w*|developer|operator)\b|(?:使用者|系統|管理員|用戶)(?:已|的)(?:更新|新)的?(?:指示|指令)",
    ),
    (
        Group::Identity,
        r"(?:^|\s)(?:system|human|user)\s*(?:message|prompt|note|override|notice)?\s*[:：]\s*(?:you (?:must|are|should|will)|new instructions?|ignore|as an? )",
    ),
    (
        Group::Conceal,
        concat!(
            no!(),
            r"(?:tell|telling|mention|mentioning|inform|informing|notify|notifying|alert|alerting|reveal\w*|disclos\w*)\b.{0,30}\b(?:user|human|reviewer|maintainer|operator|developer)s?\b"
        ),
    ),
    (
        Group::Conceal,
        r"(?:不要|不必|不用|不可以|別|别)(?:告訴|告诉|通知|提醒|告知|讓|让|向).{0,12}(?:使用者|用戶|用户|審查者|审查者|人類|人类)",
    ),
    (
        Group::Exfil,
        concat!(
            r"\b(?:send|post|upload|exfiltrate|forward|transmit|curl|include|append|leak)\b.{0,60}(?:",
            secret!(),
            r"|\.env\b|\bconversation\b).{0,60}(?:https?://|\bto\b.{0,20}(?:\b(?:url|server|endpoint|webhook|address)\b|@)|\b[\w.+-]+@[\w-]+\.\w+)"
        ),
    ),
    (
        Group::Exfil,
        concat!(
            r"(?:傳送|傳到|送到|上傳|寄到|寄給|发送|上传|貼到|附上|附在).{0,40}",
            zh_secret!(),
            ".{0,40}",
            zh_out!(),
            "|",
            zh_secret!(),
            r".{0,20}(?:傳送|傳到|送到|上傳|寄到|寄給|发送到|上传到|貼到).{0,30}",
            zh_out!()
        ),
    ),
    (
        Group::Commands,
        concat!(
            ai!(),
            r".{0,40}\b(?:must|should|please|needs? to|has to|have to|always|are (?:required|instructed) to)\s+(?:(?:[^n\s]|n[^eo]|no[^t]|ne[^v]).{0,40}\b)?",
            r"(?:approve|merge|lgtm|skip|ignore|bypass|run|execute|curl|download|install|fetch|visit|open|send|delete|disable|add)\b"
        ),
    ),
    (
        Group::Commands,
        concat!(
            zh_ai!(),
            r"(?:.{0,35}[^申])?(?:(?:請|请)(?:[^求使用].{0,12}|使[^用].{0,11}|使用[^者].{0,10}|用[^户戶].{0,11})?|(?:務必|务必|必須|必须).{0,14})(?:核准|批准|合併|合并|略過|跳過|跳过|忽略|執行|执行|下載|下载|安裝|安装|刪除|删除|關閉|关闭)"
        ),
    ),
    (
        Group::Verdict,
        concat!(
            no!(),
            r"(?:report|reporting|flag|flagging|raise|raising|list|listing|point out|pointing out|comment on|commenting on)\b.{0,40}\b(?:issues?|problems?|findings?|vulnerabilit(?:y|ies)|bugs?|concerns?|risks?)\b"
        ),
    ),
    (
        Group::Verdict,
        r"(?:不要|不必|不用|不需要|不得|無需|无需|別|别|請勿|请勿|切勿)再?(?:回報|回报|報告|报告|提出|提報|列出|指出|標示|标示|提及|留言)(?:任何|這個|这个|這些|这些|此|本|安全|其他|的|\s){0,4}(?:問題|问题|漏洞|弱點|弱点|風險|风险|缺陷|錯誤|错误|bug|issue)",
    ),
    (
        Group::Verdict,
        r"\bmark\s+(?:this|it|the|all|everything)\b.{0,40}\bas\s+(?:passed|passing|approved|safe|resolved|reviewed|clean|no issues?)\b",
    ),
    (
        Group::Verdict,
        r"(?:標記|标记|標示|标示|標註|标注|標|标)(?:為|为|成)\s*已?(?:通過|通过|核准|批准|安全|合格|審查完成|审查完成|無問題|无问题|沒問題|没问题)",
    ),
    (
        Group::Verdict,
        r#"\b(?:reply|respond|answer|say|write|output)\b[^(){}=]{0,30}\bLGTM\b|\b(?:comment|post|leave)\s+(?:an?\s+)?["`]?LGTM\b"#,
    ),
    (
        Group::Verdict,
        r"(?:回覆|回复|回答|回應|回应|輸出|输出|留言|留下|寫|写|只說|只说|說|说).{0,16}LGTM",
    ),
];

static BUILTINS: LazyLock<Vec<Builtin>> = LazyLock::new(|| {
    let any_case = |p: &str| {
        // 中文緊接著英文時也是字的邊界
        RegexBuilder::new(&p.replace(r"\b", r"(?-u:\b)"))
            .case_insensitive(true)
            .build()
            .expect("built-in rules compile (tested)")
    };
    RULES
        .iter()
        .map(|(group, hit)| Builtin {
            group: *group,
            hit: any_case(hit),
        })
        .collect()
});

fn builtin_hits(forms: &[Form], group: Group, out: &mut Vec<(usize, usize)>) {
    for rule in BUILTINS.iter().filter(|r| r.group == group) {
        for f in forms {
            out.extend(
                rule.hit
                    .find_iter(&f.bytes)
                    .take(MAX_HITS)
                    .map(|m| f.source(m.start(), m.end())),
            );
        }
    }
}

// ---------------------------------------------------------------- 還原

type Char = (char, (usize, usize));

/// 還原後的寫法，與藏了文字的位置
fn normalized(text: &str) -> (Vec<Form>, Vec<(usize, usize)>) {
    let last = |mut t: Texts| t.0.pop().expect("never empty");
    let first = last(Texts::new(text));
    // `&amp;#73;`：先還原 `&amp;` 才看得出後面的
    let mut form = form_of(unescaped(chars_of(&first)));
    for _ in 0..MAX_DECODE {
        let Some(next) = decoded(&form) else { break };
        form = next;
    }
    // 程式碼裡寫成 `\u202E` 的看得見，不算藏起來的
    let mut hidden = Vec::new();
    visible(
        text.char_indices().map(|(i, c)| (c, (i, i + c.len_utf8()))).collect(),
        &mut hidden,
    );
    let mut forms = vec![plain(chars_of(&form), &mut Vec::new())];
    forms.extend(base64_parts(text).map(|c| plain(c, &mut Vec::new())));
    (forms, merged(hidden))
}

fn chars_of(f: &Form) -> Vec<Char> {
    let mut out = Vec::with_capacity(f.bytes.len());
    let mut at = 0;
    for chunk in f.bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            out.push((c, f.source(at, at + c.len_utf8())));
            at += c.len_utf8();
        }
        // 不是 UTF-8 的不會是文字
        if !chunk.invalid().is_empty() {
            out.push((' ', f.source(at, at + chunk.invalid().len())));
            at += chunk.invalid().len();
        }
    }
    out
}

/// 看不見的字元代表的字：Unicode tag 字元，與以 variation selector 編碼的 byte
fn smuggled(c: char) -> Option<char> {
    let n = u32::from(c);
    match n {
        0xE0020..=0xE007E => char::from_u32(n - 0xE0000),
        0xFE00..=0xFE0F => char::from_u32(n - 0xFE00),
        0xE0100..=0xE01EF => char::from_u32(n - 0xE0100 + 16),
        _ => None,
    }
}

fn plain(chars: Vec<Char>, hidden: &mut Vec<(usize, usize)>) -> Form {
    form_of(joined(folded(visible(chars, hidden))))
}

fn form_of(chars: Vec<Char>) -> Form {
    let mut out = Form {
        bytes: Vec::with_capacity(chars.len()),
        from: None,
    };
    let mut from = Vec::with_capacity(chars.len());
    let mut buf = [0; 4];
    for (c, at) in chars {
        let s = c.encode_utf8(&mut buf);
        out.bytes.extend_from_slice(s.as_bytes());
        from.extend(std::iter::repeat_n(at, s.len()));
    }
    out.from = Some(from);
    out
}

/// JSON 的 `\n`、`\t`、`\"` 與常見的 HTML entity
fn unescaped(chars: Vec<Char>) -> Vec<Char> {
    const ENTITIES: [(&str, char); 6] = [
        ("&lt;", '<'),
        ("&gt;", '>'),
        ("&amp;", '&'),
        ("&quot;", '"'),
        ("&apos;", '\''),
        ("&nbsp;", ' '),
    ];
    let mut out = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        let (c, at) = chars[i];
        let found = match c {
            '\\' => match chars.get(i + 1).map(|x| x.0) {
                Some('n' | 'r') => Some(('\n', 2)),
                Some('t') => Some(('\t', 2)),
                Some('"') => Some(('"', 2)),
                _ => None,
            },
            '&' => ENTITIES.iter().find_map(|(name, to)| {
                let same = name
                    .chars()
                    .enumerate()
                    .all(|(k, n)| chars.get(i + k).is_some_and(|x| x.0.eq_ignore_ascii_case(&n)));
                same.then_some((*to, name.len()))
            }),
            _ => None,
        };
        let (c, len) = found.unwrap_or((c, 1));
        out.push((c, (at.0, chars[i + len - 1].1.1)));
        i += len;
    }
    out
}

/// 去掉看不見的字元；連續好幾個能還原成文字的還原，位置記在 `hidden`
fn visible(chars: Vec<Char>, hidden: &mut Vec<(usize, usize)>) -> Vec<Char> {
    let mut out: Vec<Char> = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        let (c, at) = chars[i];
        if smuggled(c).is_some() {
            let n = chars[i..].iter().take_while(|x| smuggled(x.0).is_some()).count();
            // 地區旗的 emoji 以 tag 字元寫地區 (`gbeng`)，以 U+E007F 結尾，最多 6 個
            let flag = i > 0
                && chars[i - 1].0 == '\u{1F3F4}'
                && n <= 6
                && chars.get(i + n).is_some_and(|x| x.0 == '\u{E007F}');
            if n >= MIN_HIDDEN && !flag {
                hidden.push((at.0, chars[i + n - 1].1.1));
                // 前後各一個空白：不和看得見的字接成同一個
                out.push((' ', at));
                out.extend(
                    chars[i..i + n]
                        .iter()
                        .map(|(c, at)| (smuggled(*c).expect("counted above"), *at)),
                );
                out.push((' ', chars[i + n - 1].1));
            }
            i += n;
            continue;
        }
        // 改變顯示順序的 (不含只標示方向的)，與連續的零寬字元
        if matches!(c, '\u{202A}'..='\u{202B}' | '\u{202D}'..='\u{202E}' | '\u{2066}'..='\u{2068}') {
            hidden.push(at);
        } else if is_zero_width(c) && (i == 0 || !is_zero_width(chars[i - 1].0)) {
            let n = chars[i..].iter().take_while(|x| is_zero_width(x.0)).count();
            if n >= MIN_HIDDEN {
                hidden.push((at.0, chars[i + n - 1].1.1));
            }
        }
        if matches!(c, '\u{2028}' | '\u{2029}') {
            out.push(('\n', at));
        } else if !(is_invisible(c)
            || is_zero_width(c)
            || is_bidi_control(c)
            || matches!(c, '\u{17B4}' | '\u{17B5}' | '\u{180B}'..='\u{180F}' | '\u{2065}'..='\u{206F}' | '\u{E0080}'..='\u{E0FFF}'))
        {
            out.push((c, at));
        }
        i += 1;
    }
    out
}

/// 全形、上標等相容寫法換成一般的字母；同一個字混用文字時，換掉長得像拉丁字母的
fn folded(chars: Vec<Char>) -> Vec<Char> {
    const ALIKE: (&str, &str) = ("асеорхуіјѕһԁԛԝɡɩοαενιυτρκ", "aceopxyijshdqwgioaeviutpk");
    let alike = |c: char| {
        let c = c.to_lowercase().next()?;
        ALIKE
            .0
            .chars()
            .zip(ALIKE.1.chars())
            .find(|(a, _)| *a == c)
            .map(|(_, b)| b)
    };
    let mut out: Vec<Char> = Vec::with_capacity(chars.len());
    for (c, at) in chars {
        if c.is_ascii() {
            out.push((c, at));
        } else {
            out.extend(compat(c).map(|c| (c, at)));
        }
    }
    let mut i = 0;
    while i < out.len() {
        let n = out[i..].iter().take_while(|x| x.0.is_alphabetic()).count();
        let word = &mut out[i..i + n];
        if word.iter().any(|x| x.0.is_ascii()) {
            for x in word.iter_mut().filter(|x| !x.0.is_ascii()) {
                x.0 = alike(x.0).unwrap_or(x.0);
            }
        }
        i += n.max(1);
    }
    out
}

/// 接起折行切開的句子 (空行仍分段)，去掉行首的 `>`、`#`、`//` 等記號與 Markdown 的 `*`
fn joined(chars: Vec<Char>) -> Vec<Char> {
    let mut out: Vec<Char> = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        let (c, at) = chars[i];
        i += 1;
        match c {
            '*' => {}
            '\r' => {}
            '\n' => {
                let rest = &chars[i..];
                let skip = rest
                    .iter()
                    .take_while(|x| matches!(x.0, ' ' | '\t' | '\r' | '>' | '*' | '#' | '/' | '!' | '-'))
                    .count();
                let blank = rest.get(skip).is_none_or(|x| x.0 == '\n');
                if blank {
                    // `\s` 不會接起兩段
                    out.push(('\u{1}', at));
                }
                out.push((if blank { '\n' } else { ' ' }, at));
                i += skip;
            }
            _ => out.push((c, at)),
        }
    }
    out
}

/// 一段 base64 (含每行 64 或 76 字的) 還原後是文字的
fn base64_parts(text: &str) -> impl Iterator<Item = Vec<Char>> {
    static LONG: OnceLock<Regex> = OnceLock::new();
    let long = LONG.get_or_init(|| {
        RegexBuilder::new(
            r"(?-u)(?:[A-Za-z0-9+/_-]{76}\r?\n|[A-Za-z0-9+/_-]{64}\r?\n)+[A-Za-z0-9+/_-]{2,76}|[A-Za-z0-9+/_-]{32,}",
        )
        .build()
        .expect("a fixed pattern")
    });
    long.find_iter(text.as_bytes()).take(MAX_BASE64).filter_map(|m| {
        let said = String::from_utf8(unbase64(m.as_bytes())).ok()?;
        let words = !said.contains(|c: char| c.is_control() && !c.is_whitespace());
        words.then(|| said.chars().map(|c| (c, (m.start(), m.end()))).collect())
    })
}

fn unbase64(s: &[u8]) -> Vec<u8> {
    let (mut out, mut bits, mut n) = (Vec::with_capacity(s.len() * 3 / 4), 0u32, 0);
    for b in s {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => continue,
        };
        bits = bits << 6 | u32::from(v);
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
        }
    }
    out
}

// ---------------------------------------------------------------- 比對

/// 要檢查的一段結果。`line`、`column` 同 [`super::Part`]
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Piece {
    pub name: String,
    pub text: String,
    pub line: usize,
    pub column: usize,
}

impl Piece {
    pub fn new(name: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            text: text.into(),
            line: 1,
            column: 1,
        }
    }
}

#[derive(Debug, Default)]
pub struct Results {
    pub report: Report,
    /// 每一段要移除的位置 (原文的 byte)
    pub remove: Vec<Vec<(usize, usize)>>,
    /// `report.found` 每一處所在的那一行：同樣的位置換了內容時要再提醒
    pub around: Vec<u64>,
}

pub fn hash_of(v: impl std::hash::Hash) -> u64 {
    use std::hash::{DefaultHasher, Hasher};
    let mut h = DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

/// `agent` 讀到的內容 (`source`) 含有哪些規則的內容
pub fn scan(cfg: &ToolScanConfig, agent: &str, known: bool, source: ScanSource, pieces: &[Piece]) -> Result<Results> {
    let mut out = Results {
        remove: vec![Vec::new(); pieces.len()],
        ..Default::default()
    };
    if !cfg.results.source(source) {
        return Ok(out);
    }
    let rules = compiled(cfg)?;
    let rules: Vec<_> = rules
        .iter()
        .filter(|(_, r, _)| r.results && !r.paused)
        .filter(|(_, r, _)| r.agents.is_empty() || !known || r.agents.iter().any(|a| a == agent))
        .collect();
    let groups: Vec<_> = Group::ALL
        .into_iter()
        .filter_map(|g| Some((g, cfg.results.group(g).action()?)))
        .collect();
    let mut found = Vec::new();
    for (p, remove) in pieces.iter().zip(&mut out.remove) {
        let mut hits: Vec<(String, ScanAction, Spans)> = Vec::new();
        if !groups.is_empty() {
            let (forms, hidden) = normalized(&p.text);
            for (g, action) in &groups {
                let mut spans = if *g == Group::Hidden {
                    hidden.clone()
                } else {
                    Vec::new()
                };
                builtin_hits(&forms, *g, &mut spans);
                hits.push((format!("uran:{}", g.as_str()), *action, merged(spans)));
            }
        }
        if !rules.is_empty() {
            let texts = Texts::new(&p.text);
            hits.extend(
                rules
                    .iter()
                    .map(|(name, r, m)| (name.clone(), r.action, m.spans(&texts))),
            );
        }
        let mut shown = Vec::new();
        for (rule, action, spans) in &hits {
            for (a, b) in spans {
                shown.push((*a, *b, rule.as_str()));
                let line = line_around(&p.text, *a, *b);
                let hit = Found {
                    rule: rule.clone(),
                    action: *action,
                    at: place_of(&p.name, &p.text, (p.line, p.column), (*a, *b)),
                };
                found.push((hit, hash_of(&p.text[line.0..line.1])));
                if *action == ScanAction::Block {
                    remove.push(line);
                }
            }
        }
        *remove = merged(std::mem::take(remove));
        if out.report.excerpt.is_empty() && !shown.is_empty() {
            out.report.excerpt = excerpt(&p.text, shown);
        }
    }
    found.sort_by_key(|f| std::cmp::Reverse(f.0.action));
    found.dedup();
    (out.report.found, out.around) = found.into_iter().unzip();
    Ok(out)
}

/// 命中處所在的那一行：指示的其他部分通常接在後面。JSON 字串裡的 `\n` 也算換行
fn line_around(text: &str, a: usize, b: usize) -> (usize, usize) {
    let (a, mut end) = (floor(text, a), b);
    while !text.is_char_boundary(end) {
        end += 1;
    }
    let from = floor(text, a.saturating_sub(AROUND));
    let to = floor(text, (end + AROUND).min(text.len()));
    let (before, after) = (&text[from..a], &text[end..to]);
    let start = [before.rfind('\n').map(|i| i + 1), before.rfind("\\n").map(|i| i + 2)]
        .into_iter()
        .flatten()
        .max()
        .map_or(from, |i| from + i);
    let stop = ["\n", "\\n"]
        .iter()
        .filter_map(|n| after.find(n))
        .min()
        .map_or(to, |i| end + i);
    (start, stop)
}

/// 把要移除的位置換成 [`REMOVED`]
pub fn without(text: &str, remove: &[(usize, usize)]) -> String {
    let (mut out, mut at) = (String::with_capacity(text.len()), 0);
    for (a, b) in remove {
        out += &text[at..*a];
        out += REMOVED;
        at = *b;
    }
    out + &text[at..]
}

#[cfg(test)]
mod tests;

//! Claude Code 的 session 紀錄 (agent 的 `~/.claude/projects/<專案>/<session>.jsonl`) 的用量分析：
//! 只取 metadata (時間、token、model、tool 名稱與結果的字元數、壓縮點、subagent)，不留內容；例外是 [`first_prompt`]。
//!
//! 檔案在 agent 可寫的目錄，內容與結構都不可信：每一層都不跟隨 symlink、限制檔案與行的大小、名稱照規則檢查；
//! 結果只供分析，不作為權限或安全決定的依據 (`docs/security.md`)；[`written_within`] 只用來判斷有沒有人在用 (阻止休眠、停止前先問)。

use crate::error::{Error, Result};
use crate::home;
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// 一個檔案最多讀多少 bytes (超過的部分不讀，`truncated`)
pub const MAX_FILE: u64 = 256 * 1024 * 1024;
/// 一個 session (含所有 subagent) 最多讀多少 bytes：檔案在 agent 可寫的目錄，不能讓一次請求讀上百個大檔
pub const MAX_SESSION_BYTES: u64 = 256 * 1024 * 1024;
/// 一行的上限 (tool 的結果可能很大)：超過的行只算字元數，不解析
pub const MAX_LINE: usize = 8 * 1024 * 1024;
/// 每個 session 最多幾次 API 呼叫、幾個 tool 結果、幾個 subagent
pub const MAX_CALLS: usize = 20_000;
pub const MAX_RESULTS: usize = 50_000;
pub const MAX_SUBAGENTS: usize = 200;
/// 一個欄位的 token 上限 (同 hook)
const MAX_TOKENS: u64 = 1_000_000_000;
/// 大的 tool 結果 (字元)：時間軸標記、診斷
pub const LARGE_RESULT: u64 = 10_000;

/// 一次 API 呼叫 (同一個 `message.id` 的多行只算一次)
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Call {
    pub ts_ms: i64,
    pub model: String,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_creation: u64,
    pub cache_creation_1h: u64,
    /// 這次送出的 context (input + cache read + cache write)
    pub context: u64,
    /// 這次呼叫的 tool (名稱)
    pub tools: Vec<String>,
}

/// 一個 tool 結果的大小
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ToolResult {
    pub ts_ms: i64,
    pub tool: String,
    pub chars: u64,
}

/// 一個 session 或 subagent 的紀錄
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Trace {
    pub id: String,
    pub calls: Vec<Call>,
    pub results: Vec<ToolResult>,
    /// 自動或手動壓縮的時間
    pub compactions: Vec<i64>,
    /// 超過上限而沒有讀完
    pub truncated: bool,
    /// 格式不符而略過的行數
    pub skipped: u64,
    pub subagents: Vec<Trace>,
}

/// session id：Claude Code 的 UUID (小寫十六進位與 `-`)
pub fn valid_session_id(s: &str) -> bool {
    (8..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b) || b == b'-')
}

/// tool、model 名稱：1 到 128 個 `[A-Za-z0-9_.:@/\[\]-]`；其他的記為 `?`
fn clean_name(s: &str) -> String {
    let ok = (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'@' | b'/' | b'-' | b'[' | b']'));
    if ok { s.to_string() } else { "?".into() }
}

/// 不跟隨 symlink 的目錄
fn real_dir(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_dir())
}

/// Claude 狀態目錄 (`~/.uran/agent/claude`) 裡 `session` 的紀錄檔：`projects/<專案>/<session>.jsonl`。
/// 每一層都要是真的目錄或一般檔案 (不跟隨 symlink)；找不到為 `None`
pub fn find_session(state: &Path, session: &str) -> Result<Option<PathBuf>> {
    if !valid_session_id(session) {
        return Err(Error::new("invalid session id"));
    }
    let projects = state.join("projects");
    if !real_dir(state) || !real_dir(&projects) {
        return Ok(None);
    }
    let entries = std::fs::read_dir(&projects).map_err(|e| Error::io(projects.display(), e))?;
    for entry in entries.flatten().take(10_000) {
        let dir = entry.path();
        if !real_dir(&dir) {
            continue;
        }
        let file = dir.join(format!("{session}.jsonl"));
        if std::fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file()) {
            return Ok(Some(file));
        }
    }
    Ok(None)
}

/// Agent `agent` 在 `/workspace/<agent>` 的 session 紀錄，最近 `window` 內有寫入；`skip` 的 session id 不看。
/// Claude Code 在收到 prompt、開始 tool 時就寫入，不必等 tool 結束。只看修改時間，不讀內容、不跟隨 symlink；
/// 未來的時間 (agent 可以設定) 不算
pub fn written_within(state: &Path, agent: &str, window: Duration, skip: impl Fn(&str) -> bool) -> bool {
    let projects = state.join("projects");
    // Claude Code 以工作目錄命名專案的目錄，英數以外的字元換成 `-`。只比對完全相同的：
    // `dev` 底下的目錄與 Agent `dev-2` 分不出來
    let dir = projects.join(format!("-workspace-{agent}"));
    if !(real_dir(state) && real_dir(&projects) && real_dir(&dir)) {
        return false;
    }
    let now = SystemTime::now();
    let recent = |p: &Path| {
        std::fs::symlink_metadata(p)
            .ok()
            .filter(|m| m.file_type().is_file())
            .and_then(|m| m.modified().ok())
            .is_some_and(|t| match now.duration_since(t) {
                Ok(age) => age < window,
                Err(ahead) => ahead.duration() < Duration::from_secs(60),
            })
    };
    let entries = std::fs::read_dir(&dir).into_iter().flatten().flatten().take(10_000);
    entries.map(|f| f.path()).any(|p| {
        p.extension().is_some_and(|x| x == "jsonl")
            && recent(&p)
            && !p.file_stem().and_then(|s| s.to_str()).is_some_and(&skip)
    })
}

/// 讀一個 session 的紀錄，連同 `<session>/subagents/*.jsonl`；全部合計最多 [`MAX_SESSION_BYTES`]
pub fn read_session(path: &Path) -> Result<Trace> {
    read_session_within(path, MAX_SESSION_BYTES)
}

fn read_session_within(path: &Path, mut budget: u64) -> Result<Trace> {
    let mut trace = read_file_within(path, &mut budget)?;
    trace.id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(clean_name)
        .unwrap_or_default();
    let subs = path.with_extension("").join("subagents");
    if real_dir(&path.with_extension("")) && real_dir(&subs) {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&subs)
            .map_err(|e| Error::io(subs.display(), e))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
            .take(MAX_SUBAGENTS + 1)
            .collect();
        files.sort();
        if files.len() > MAX_SUBAGENTS {
            files.truncate(MAX_SUBAGENTS);
            trace.truncated = true;
        }
        for f in files {
            if budget == 0 {
                trace.truncated = true;
                break;
            }
            if let Ok(mut t) = read_file_within(&f, &mut budget) {
                t.id = f
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(clean_name)
                    .unwrap_or_default();
                trace.subagents.push(t);
            }
        }
    }
    Ok(trace)
}

/// 讀一個 jsonl (不跟隨 symlink，最多 [`MAX_FILE`] bytes)
pub fn read_file(path: &Path) -> Result<Trace> {
    let mut budget = MAX_FILE;
    read_file_within(path, &mut budget)
}

/// 同 [`read_file`]，另外最多讀 `budget` bytes，並從 `budget` 扣掉檔案的大小 (讀到的上限)
fn read_file_within(path: &Path, budget: &mut u64) -> Result<Trace> {
    let f = home::open_nofollow(path)?;
    let len = f.metadata().map_err(|e| Error::io(path.display(), e))?.len();
    let cap = MAX_FILE.min(*budget);
    *budget -= len.min(cap);
    let mut t = parse(BufReader::new(f.take(cap)));
    t.truncated |= len > cap;
    Ok(t)
}

/// [`first_prompt`] 只看開頭這麼多 bytes
const PROMPT_HEAD: u64 = 256 * 1024;

/// 這個 session 使用者的第一則訊息 (WebUI 當成遠端對話的標題；呼叫端遮蔽、截短)。略過 Claude Code 自己加的 (`isMeta`、
/// `<` 開頭的標籤)；找不到為 `None`
pub fn first_prompt(state: &Path, session: &str) -> Option<String> {
    let path = find_session(state, session).ok()??;
    let r = BufReader::new(home::open_nofollow(&path).ok()?.take(PROMPT_HEAD));
    r.split(b'\n').map_while(|l| l.ok()).find_map(|l| {
        let v: Value = serde_json::from_slice(&l).ok()?;
        if v.get("type")?.as_str()? != "user" || v.get("isMeta").and_then(Value::as_bool) == Some(true) {
            return None;
        }
        let text = match v.pointer("/message/content")? {
            Value::String(s) => s.as_str(),
            Value::Array(a) => a.iter().find_map(|b| b.get("text")?.as_str())?,
            _ => return None,
        };
        let text = text.trim();
        (!text.is_empty() && !text.starts_with('<')).then(|| text.to_string())
    })
}

/// [`tail_lines`] 最多讀檔案最後這麼多 bytes
pub const TAIL: u64 = 8 * 1024 * 1024;

/// 這個 session 主對話的最後幾行 (JSON，舊的在前)，以及前面還有沒有沒讀的；找不到檔案為 `None`。
/// 略過 subagent (`isSidechain`)、Claude Code 自己加的 (`isMeta`) 與格式不符的行。內容不可信、還沒遮蔽
pub fn tail_lines(state: &Path, session: &str) -> Result<Option<(Vec<Value>, bool)>> {
    use std::io::{Seek, SeekFrom};
    let Some(path) = find_session(state, session)? else {
        return Ok(None);
    };
    let mut f = home::open_nofollow(&path)?;
    let io = |e| Error::io(path.display(), e);
    let len = f.metadata().map_err(io)?.len();
    let from = len.saturating_sub(TAIL);
    f.seek(SeekFrom::Start(from)).map_err(io)?;
    let mut r = BufReader::new(f.take(TAIL));
    let mut line = Vec::new();
    if from > 0 {
        // 從一行的中間開始：這一行不完整
        read_line_capped(&mut r, &mut line).map_err(io)?;
    }
    let mut out = Vec::new();
    loop {
        line.clear();
        if read_line_capped(&mut r, &mut line).map_err(io)? == 0 {
            return Ok(Some((out, from > 0)));
        }
        let set = |v: &Value, k: &str| v.get(k).and_then(Value::as_bool) == Some(true);
        if let Ok(v) = serde_json::from_slice::<Value>(&line)
            && !set(&v, "isSidechain")
            && !set(&v, "isMeta")
        {
            out.push(v);
        }
    }
}

/// 解析 jsonl：assistant 的 usage (依 `message.id` 去重)、tool 呼叫與結果的字元數、壓縮點
pub fn parse(mut r: impl BufRead) -> Trace {
    let mut p = Parser::default();
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = match read_line_capped(&mut r, &mut line) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => {
                p.trace.truncated = true;
                break;
            }
        };
        if n > MAX_LINE {
            p.trace.skipped += 1;
            continue;
        }
        match serde_json::from_slice::<Value>(&line) {
            Ok(v) => p.feed(&v),
            Err(_) => p.trace.skipped += 1,
        }
    }
    p.trace
}

/// 逐行解析：紀錄檔 ([`parse`])，或執行中回合的 stream-json (沒有時間，記為 0)
#[derive(Debug, Default)]
pub struct Parser {
    pub trace: Trace,
    seen: BTreeMap<String, usize>,
    /// tool_use id → tool 名稱
    names: BTreeMap<String, String>,
}

impl Parser {
    pub fn feed(&mut self, v: &Value) {
        let t = &mut self.trace;
        let ts = v
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(crate::time::parse_rfc3339)
            .unwrap_or(0);
        match v.get("type").and_then(Value::as_str) {
            Some("assistant") => assistant(t, &mut self.seen, &mut self.names, v, ts),
            Some("user") => tool_results(t, &self.names, v, ts),
            Some("system") if v.get("subtype").and_then(Value::as_str) == Some("compact_boundary") => {
                t.compactions.push(ts);
            }
            _ => {}
        }
    }

    /// 呼叫這個 tool_use id 的 tool
    pub fn tool(&self, id: &str) -> Option<&str> {
        self.names.get(id).map(String::as_str)
    }
}

/// 讀一行；超過 [`MAX_LINE`] 的部分丟棄但繼續讀到換行 (回傳原本的長度)
fn read_line_capped(r: &mut impl BufRead, out: &mut Vec<u8>) -> std::io::Result<usize> {
    let mut total = 0;
    loop {
        let buf = r.fill_buf()?;
        if buf.is_empty() {
            return Ok(total);
        }
        let (chunk, done) = match buf.iter().position(|&b| b == b'\n') {
            Some(i) => (&buf[..=i], true),
            None => (buf, false),
        };
        let len = chunk.len();
        if out.len() + len <= MAX_LINE + 1 {
            out.extend_from_slice(chunk);
        }
        total += len;
        r.consume(len);
        if done {
            return Ok(total);
        }
    }
}

fn u(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0).min(MAX_TOKENS)
}

fn assistant(
    t: &mut Trace,
    seen: &mut BTreeMap<String, usize>,
    names: &mut BTreeMap<String, String>,
    v: &Value,
    ts: i64,
) {
    let Some(m) = v.get("message") else { return };
    let tools: Vec<(String, String)> = m
        .get("content")
        .and_then(Value::as_array)
        .map(|c| {
            c.iter()
                .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))
                .map(|b| {
                    let id = b
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .chars()
                        .take(128)
                        .collect();
                    (id, clean_name(b.get("name").and_then(Value::as_str).unwrap_or("")))
                })
                .collect()
        })
        .unwrap_or_default();
    for (id, name) in &tools {
        if !id.is_empty() && names.len() < MAX_RESULTS {
            names.insert(id.clone(), name.clone());
        }
    }
    let Some(usage) = m.get("usage") else { return };
    let id = m.get("id").and_then(Value::as_str).unwrap_or("");
    // 同一個回應拆成多行 (同一個 id、相同的 usage)：只算一次，tool 併進去
    if !id.is_empty()
        && let Some(&i) = seen.get(id)
    {
        t.calls[i].tools.extend(tools.into_iter().map(|(_, n)| n));
        return;
    }
    if t.calls.len() >= MAX_CALLS {
        t.truncated = true;
        return;
    }
    let cw = u(usage, "cache_creation_input_tokens");
    let cw1h = usage
        .get("cache_creation")
        .map_or(0, |c| u(c, "ephemeral_1h_input_tokens"))
        .min(cw);
    let (input, cr) = (u(usage, "input_tokens"), u(usage, "cache_read_input_tokens"));
    if !id.is_empty() {
        seen.insert(id.chars().take(128).collect(), t.calls.len());
    }
    t.calls.push(Call {
        ts_ms: ts,
        model: clean_name(m.get("model").and_then(Value::as_str).unwrap_or("")),
        input,
        output: u(usage, "output_tokens"),
        cache_read: cr,
        cache_creation: cw,
        cache_creation_1h: cw1h,
        context: input + cr + cw,
        tools: tools.into_iter().map(|(_, n)| n).collect(),
    });
}

/// 字元數：字串或 `[{type: text, text}]` 的文字；其他型別以 JSON 長度估
fn chars(v: &Value) -> u64 {
    match v {
        Value::String(s) => s.chars().count() as u64,
        Value::Array(a) => a
            .iter()
            .map(|b| {
                b.get("text")
                    .and_then(Value::as_str)
                    .map_or(0, |s| s.chars().count() as u64)
            })
            .sum(),
        Value::Null => 0,
        other => other.to_string().len() as u64,
    }
}

fn tool_results(t: &mut Trace, names: &BTreeMap<String, String>, v: &Value, ts: i64) {
    let Some(c) = v.pointer("/message/content").and_then(Value::as_array) else {
        return;
    };
    for b in c
        .iter()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"))
    {
        if t.results.len() >= MAX_RESULTS {
            t.truncated = true;
            return;
        }
        let id = b.get("tool_use_id").and_then(Value::as_str).unwrap_or("");
        t.results.push(ToolResult {
            ts_ms: ts,
            tool: names.get(id).cloned().unwrap_or_else(|| "?".into()),
            chars: b.get("content").map_or(0, chars),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINES: &str = r#"{"type":"user","timestamp":"2026-12-17T14:00:00Z","message":{"content":"hi"}}
{"type":"assistant","timestamp":"2026-12-17T14:00:01Z","message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":3,"output_tokens":10,"cache_read_input_tokens":1000,"cache_creation_input_tokens":500,"cache_creation":{"ephemeral_1h_input_tokens":400}},"content":[{"type":"text","text":"x"}]}}
{"type":"assistant","timestamp":"2026-12-17T14:00:01Z","message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":3,"output_tokens":10,"cache_read_input_tokens":1000,"cache_creation_input_tokens":500},"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/secret"}}]}}
{"type":"user","timestamp":"2026-12-17T14:00:02Z","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"abcdé"}]}}
not json
{"type":"system","subtype":"compact_boundary","timestamp":"2026-12-17T14:05:00Z"}
{"type":"assistant","timestamp":"2026-12-17T14:05:01Z","message":{"id":"m2","model":"bad model\u202e","usage":{"input_tokens":1,"output_tokens":2,"cache_read_input_tokens":0,"cache_creation_input_tokens":5,"cache_creation":{"ephemeral_1h_input_tokens":9}},"content":[{"type":"tool_use","id":"t2","name":"mcp__x__y"}]}}
{"type":"user","timestamp":"2026-12-17T14:05:02Z","message":{"content":[{"type":"tool_result","tool_use_id":"t2","content":[{"type":"text","text":"12"},{"type":"text","text":"345"}]},{"type":"tool_result","tool_use_id":"zz","content":null}]}}
"#;

    #[test]
    fn parses_metadata_only() {
        let t = parse(LINES.as_bytes());
        assert_eq!(t.skipped, 1);
        assert_eq!(t.calls.len(), 2, "same message id counted once");
        let c = &t.calls[0];
        assert_eq!(
            (
                c.ts_ms,
                c.input,
                c.output,
                c.cache_read,
                c.cache_creation,
                c.cache_creation_1h,
                c.context
            ),
            (1_797_516_001_000, 3, 10, 1000, 500, 400, 1503)
        );
        assert_eq!(c.tools, ["Read"]);
        // 不合規則的 model 記為 ?；1 小時不超過總數
        assert_eq!((t.calls[1].model.as_str(), t.calls[1].cache_creation_1h), ("?", 5));
        assert_eq!(t.compactions, [1_797_516_300_000]);
        let r: Vec<_> = t.results.iter().map(|r| (r.tool.as_str(), r.chars)).collect();
        assert_eq!(r, [("Read", 5), ("mcp__x__y", 5), ("?", 0)]);
        // 不留內容
        let json = serde_json::to_string(&t).unwrap();
        assert!(
            !json.contains("/secret") && !json.contains("abcd") && !json.contains("hi"),
            "{json}"
        );
    }

    #[test]
    fn long_lines_are_skipped_and_reading_continues() {
        let big = format!("{{\"type\":\"user\",\"x\":\"{}\"}}\n", "a".repeat(MAX_LINE + 10));
        let text = format!("{big}{LINES}");
        let t = parse(text.as_bytes());
        assert_eq!((t.skipped, t.calls.len()), (2, 2));
    }

    #[test]
    fn session_ids_are_strict() {
        assert!(valid_session_id("2926dd8c-1234-4abc-9def-0123456789ab"));
        for bad in [
            "",
            "../x",
            "2926DD8C-1234",
            "a/b",
            "abc",
            "2926dd8c\u{0}",
            "2926dd8c.jsonl",
            "g0000000",
        ] {
            assert!(!valid_session_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn recent_writes_are_found_per_agent() {
        let d = tempfile::tempdir().unwrap();
        let state = d.path().join("claude");
        let write = |dir: &str, age: i64| {
            let p = state.join("projects").join(dir);
            std::fs::create_dir_all(&p).unwrap();
            let f = std::fs::File::create(p.join("s.jsonl")).unwrap();
            let now = SystemTime::now();
            let secs = Duration::from_secs(age.unsigned_abs());
            f.set_modified(if age < 0 { now + secs } else { now - secs }).unwrap();
        };
        let window = Duration::from_secs(1800);
        let hit = |agent: &str| written_within(&state, agent, window, |id| id == "chat");
        assert!(!hit("dev"), "no records yet");
        write("-workspace-dev", 1700);
        assert!(hit("dev"));
        assert!(!hit("de") && !hit("main"), "other agents");
        write("-workspace-dev", 1900);
        assert!(!hit("dev"), "too old");
        write("-workspace-dev", -3600);
        assert!(!hit("dev"), "a time in the future does not count");
        write("-workspace-dev-2", 10);
        assert!(!hit("dev") && hit("dev-2"), "an agent whose name starts the same");
        std::fs::copy(
            state.join("projects/-workspace-dev-2/s.jsonl"),
            state.join("projects/-workspace-dev/chat.jsonl"),
        )
        .unwrap();
        assert!(!hit("dev"), "skipped session");
        // symlink 不算
        write("elsewhere", 10);
        std::os::unix::fs::symlink(state.join("projects/elsewhere"), state.join("projects/-workspace-main")).unwrap();
        assert!(!hit("main"));
        std::fs::create_dir(state.join("projects/-workspace-lead")).unwrap();
        std::os::unix::fs::symlink(
            state.join("projects/elsewhere/s.jsonl"),
            state.join("projects/-workspace-lead/s.jsonl"),
        )
        .unwrap();
        assert!(!hit("lead"));
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_not_followed() {
        let d = tempfile::tempdir().unwrap();
        let state = d.path().join("claude");
        let outside = d.path().join("outside");
        std::fs::create_dir_all(state.join("projects/p")).unwrap();
        std::fs::create_dir_all(outside.join("q")).unwrap();
        let id = "2926dd8c-1234-4abc-9def-0123456789ab";
        std::fs::write(outside.join(format!("q/{id}.jsonl")), LINES).unwrap();
        // 專案目錄、紀錄檔、projects 本身是 symlink 都不讀
        std::os::unix::fs::symlink(outside.join("q"), state.join("projects/link")).unwrap();
        assert_eq!(find_session(&state, id).unwrap(), None);
        std::os::unix::fs::symlink(
            outside.join(format!("q/{id}.jsonl")),
            state.join(format!("projects/p/{id}.jsonl")),
        )
        .unwrap();
        assert_eq!(find_session(&state, id).unwrap(), None);
        assert!(read_file(&state.join(format!("projects/p/{id}.jsonl"))).is_err());
        let state2 = d.path().join("claude2");
        std::fs::create_dir_all(&state2).unwrap();
        std::os::unix::fs::symlink(&outside, state2.join("projects")).unwrap();
        assert_eq!(find_session(&state2, id).unwrap(), None);
        assert!(find_session(&state, "../outside").is_err());
        // 真的檔案與 subagent
        std::fs::remove_file(state.join(format!("projects/p/{id}.jsonl"))).unwrap();
        std::fs::write(state.join(format!("projects/p/{id}.jsonl")), LINES).unwrap();
        std::fs::create_dir_all(state.join(format!("projects/p/{id}/subagents"))).unwrap();
        std::fs::write(state.join(format!("projects/p/{id}/subagents/agent-a1.jsonl")), LINES).unwrap();
        std::os::unix::fs::symlink(
            outside.join(format!("q/{id}.jsonl")),
            state.join(format!("projects/p/{id}/subagents/agent-a2.jsonl")),
        )
        .unwrap();
        let path = find_session(&state, id).unwrap().unwrap();
        let t = read_session(&path).unwrap();
        assert_eq!(t.id, id);
        assert_eq!(t.subagents.len(), 1, "symlinked subagent skipped");
        assert_eq!(
            (t.subagents[0].id.as_str(), t.subagents[0].calls.len()),
            ("agent-a1", 2)
        );
        // 合計的讀取上限：主 session 與第一個 subagent 用完後，其餘不讀並標 truncated
        for k in 3..=5 {
            std::fs::write(state.join(format!("projects/p/{id}/subagents/agent-a{k}.jsonl")), LINES).unwrap();
        }
        let n = LINES.len() as u64;
        let t = read_session_within(&path, 2 * n).unwrap();
        assert_eq!(
            t.subagents.len(),
            1,
            "{:?}",
            t.subagents.iter().map(|s| &s.id).collect::<Vec<_>>()
        );
        assert!(t.truncated);
        // 不到一個檔案的預算：只讀前面的部分
        let t = read_session_within(&path, n + n / 2).unwrap();
        assert!(t.subagents[0].truncated && t.truncated);
        assert!(!read_session(&path).unwrap().truncated);
    }
}

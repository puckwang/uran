//! 稽核來源的解析：Claude Code OTel 事件 (collector file exporter 的 OTLP JSON)、
//! Squid access log (collector tcplog receiver 收到的文字行)、Portia JSONL、uran worker 稽核 JSONL (stdin)。
//!
//! 每一行獨立解析；格式不符的行計入 `unparsed`，不中止 (報表照常產出，並顯示無法解析的筆數)。

use std::collections::BTreeMap;

use serde_json::Value;

use crate::time;

/// Claude Code 的 tool 呼叫 (`tool_result`)。
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub ms: i64,
    pub session: String,
    pub project: String,
    pub tool: String,
    pub success: Option<bool>,
    /// 參數摘要：Bash 為指令本身，其他 tool 為 `tool_input` 原文 (JSON)。
    pub input: Option<String>,
}

/// Claude Code 的一次 API 請求 (`api_request`)：金額與 token 照 Claude Code 回報的原始值
#[derive(Debug, Clone, PartialEq)]
pub struct ApiRequest {
    pub ms: i64,
    pub session: String,
    pub project: String,
    pub model: String,
    pub cost_usd: f64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
    pub duration_ms: u64,
}

/// Claude Code 的權限決策 (`tool_decision`)，只保留拒絕的。
#[derive(Debug, Clone, PartialEq)]
pub struct Rejection {
    pub ms: i64,
    pub project: String,
    pub tool: String,
    pub source: String,
    pub input: Option<String>,
}

/// 使用者 prompt (`user_prompt`)。
#[derive(Debug, Clone, PartialEq)]
pub struct Prompt {
    pub ms: i64,
    pub project: String,
    pub text: String,
}

/// Squid access log 一行。
#[derive(Debug, Clone, PartialEq)]
pub struct Egress {
    pub ms: i64,
    pub client: String,
    pub allowed: bool,
    pub result: String,
    pub bytes: u64,
    pub method: String,
    /// CONNECT 為 `host:port`，其他為網址的 host (不含路徑)。
    pub host: String,
}

/// Portia 稽核紀錄一行。
#[derive(Debug, Clone, PartialEq)]
pub struct Package {
    pub ms: i64,
    pub ecosystem: String,
    pub package: String,
    pub version: Option<String>,
    pub kind: String,
    pub allowed: bool,
    /// 放行但沒有完整送達 (狀態碼 ≥ 400，或傳送中斷)
    pub failed: bool,
    pub reason: String,
    /// Portia 的 `client_name` (uran 的 Environment)；沒有時為 `None`
    pub client: Option<String>,
}

/// uran worker 稽核紀錄一行 (只取報表需要的欄位)。
#[derive(Debug, Clone, PartialEq)]
pub struct WorkerEvent {
    pub ms: i64,
    pub event: String,
    pub job: String,
    pub project_id: Option<u64>,
    pub iid: Option<u64>,
    /// `result`、`decision` 或 `end` (依事件而定)
    pub outcome: String,
    pub reason: String,
}

#[derive(Debug, Default)]
pub struct Data {
    pub tools: Vec<ToolCall>,
    pub rejections: Vec<Rejection>,
    pub prompts: Vec<Prompt>,
    pub requests: Vec<ApiRequest>,
    pub egress: Vec<Egress>,
    pub packages: Vec<Package>,
    pub worker: Vec<WorkerEvent>,
    /// 有沒有傳入 worker 稽核：沒有時報表不列 worker (0 筆會被當成沒有任務)
    pub worker_read: bool,
    pub unparsed: usize,
    /// 目錄不存在的來源 (報表明示，不當作「沒有紀錄」)。
    pub missing: Vec<String>,
}

fn attr_value(v: &Value) -> Option<String> {
    let (kind, inner) = v.as_object()?.iter().next()?;
    match kind.as_str() {
        "stringValue" | "intValue" => inner.as_str().map(str::to_string).or_else(|| Some(inner.to_string())),
        "boolValue" | "doubleValue" => Some(inner.to_string()),
        _ => None,
    }
}

fn attributes(v: &Value) -> BTreeMap<String, String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| Some((a.get("key")?.as_str()?.to_string(), attr_value(a.get("value")?)?)))
        .collect()
}

fn nanos_to_ms(v: Option<&Value>) -> Option<i64> {
    let s = v?.as_str()?;
    let n: i128 = s.parse().ok()?;
    i64::try_from(n / 1_000_000).ok().filter(|ms| *ms > 0)
}

/// 網址只保留 scheme 與 host[:port]：路徑、query、fragment 換成 `/…`，userinfo (可能含 token) 移除。
/// 套用在 tool 參數與 prompt (網址的路徑與 query 可能含 token，報表只記 host)。
pub fn redact_urls(s: &str) -> String {
    let end_of =
        |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | '(' | ')' | '\\' | '|' | ',');
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(idx) = rest.find("://") {
        // scheme：`://` 前連續的英數與 `+.-`，且以字母開頭
        let before = &rest[..idx];
        let scheme_len = before
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
            .count();
        let scheme = &before[before.len() - scheme_len..];
        if !scheme.starts_with(|c: char| c.is_ascii_alphabetic()) {
            out.push_str(&rest[..idx + 3]);
            rest = &rest[idx + 3..];
            continue;
        }
        out.push_str(&rest[..idx + 3]);
        let after = &rest[idx + 3..];
        let url_len = after.find(end_of).unwrap_or(after.len());
        let url = &after[..url_len];
        let auth_len = url.find(['/', '?', '#']).unwrap_or(url.len());
        let authority = &url[..auth_len];
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        out.push_str(host);
        if auth_len < url.len() {
            out.push_str("/…");
        }
        rest = &after[url_len..];
    }
    out.push_str(rest);
    out
}

/// 啟動 subagent 的 tool：參數含給 subagent 的 prompt，只保留 [`SUBAGENT_KEYS`]
const SUBAGENT_TOOLS: [&str; 2] = ["Task", "Agent"];
const SUBAGENT_KEYS: [&str; 2] = ["description", "subagent_type"];

/// Bash 的 `tool_input` 取出 `command`；Task、Agent 只保留 `description`、`subagent_type`
/// (不含 prompt；不是 JSON 物件時不輸出)；其他 tool 保留原始 JSON 字串。網址只保留 host。
fn input_summary(tool: &str, attrs: &BTreeMap<String, String>) -> Option<String> {
    let raw = attrs.get("tool_input").or_else(|| attrs.get("tool_parameters"))?;
    if SUBAGENT_TOOLS.contains(&tool) {
        let Ok(Value::Object(v)) = serde_json::from_str::<Value>(raw) else {
            return None;
        };
        let kept: serde_json::Map<String, Value> = SUBAGENT_KEYS
            .iter()
            .filter_map(|k| Some((k.to_string(), Value::String(v.get(*k)?.as_str()?.to_string()))))
            .collect();
        return Some(truncate(&redact_urls(&Value::Object(kept).to_string())));
    }
    if tool == "Bash"
        && let Ok(v) = serde_json::from_str::<Value>(raw)
    {
        for key in ["command", "full_command", "bash_command"] {
            if let Some(cmd) = v.get(key).and_then(Value::as_str) {
                return Some(truncate(&redact_urls(cmd)));
            }
        }
    }
    Some(truncate(&redact_urls(raw)))
}

/// 參數最多保留 [`MAX_INPUT_CHARS`] 字 (Write 等 tool 的參數可能是整個檔案)，避免報表佔用大量記憶體。
pub const MAX_INPUT_CHARS: usize = 4096;

fn truncate(s: &str) -> String {
    match s.char_indices().nth(MAX_INPUT_CHARS) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

/// collector file exporter 的一行 (一個 OTLP `ExportLogsServiceRequest`)。
pub fn parse_otlp_line(line: &str, data: &mut Data) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return false;
    };
    let Some(resource_logs) = v.get("resourceLogs").and_then(Value::as_array) else {
        return false;
    };
    for rl in resource_logs {
        let resource = attributes(rl.pointer("/resource/attributes").unwrap_or(&Value::Null));
        let project = resource.get("uran.project").cloned().unwrap_or_else(|| "-".into());
        for sl in rl.get("scopeLogs").and_then(Value::as_array).into_iter().flatten() {
            for rec in sl.get("logRecords").and_then(Value::as_array).into_iter().flatten() {
                let a = attributes(rec.get("attributes").unwrap_or(&Value::Null));
                let Some(ms) =
                    nanos_to_ms(rec.get("timeUnixNano")).or_else(|| nanos_to_ms(rec.get("observedTimeUnixNano")))
                else {
                    data.unparsed += 1;
                    continue;
                };
                let get = |k: &str| a.get(k).cloned().unwrap_or_default();
                match a.get("event.name").map(String::as_str) {
                    Some("tool_result") => {
                        let tool = get("tool_name");
                        data.tools.push(ToolCall {
                            ms,
                            session: get("session.id"),
                            project: project.clone(),
                            success: a.get("success").map(|s| s == "true"),
                            input: input_summary(&tool, &a),
                            tool,
                        });
                    }
                    Some("tool_decision") if a.get("decision").is_some_and(|d| d == "reject") => {
                        let tool = get("tool_name");
                        data.rejections.push(Rejection {
                            ms,
                            project: project.clone(),
                            source: get("source"),
                            input: input_summary(&tool, &a),
                            tool,
                        });
                    }
                    Some("api_request") => {
                        let n = |k: &str| a.get(k).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
                        data.requests.push(ApiRequest {
                            ms,
                            session: get("session.id"),
                            project: project.clone(),
                            model: get("model"),
                            cost_usd: a
                                .get("cost_usd")
                                .and_then(|v| v.parse::<f64>().ok())
                                .filter(|c| c.is_finite() && *c >= 0.0)
                                .unwrap_or(0.0),
                            input_tokens: n("input_tokens"),
                            output_tokens: n("output_tokens"),
                            cache_read_tokens: n("cache_read_tokens"),
                            cache_creation_tokens: n("cache_creation_tokens"),
                            duration_ms: n("duration_ms"),
                        });
                    }
                    Some("user_prompt") => data.prompts.push(Prompt {
                        ms,
                        project: project.clone(),
                        text: a
                            .get("prompt")
                            .map(|p| truncate(&redact_urls(p)))
                            .unwrap_or_else(|| "<redacted>".into()),
                    }),
                    _ => {}
                }
            }
        }
    }
    true
}

/// Squid 預設 `squid` logformat：`時間 耗時 client 結果/狀態 bytes method 目的地 …`。
pub fn parse_squid_line(line: &str) -> Option<Egress> {
    let f: Vec<&str> = line.split_whitespace().collect();
    if f.len() < 7 {
        return None;
    }
    let (secs, frac) = f[0].split_once('.').unwrap_or((f[0], "0"));
    // 先確認是 ASCII 數字再切：非 ASCII 會讓 byte 切片落在字元中間
    if !secs.bytes().all(|b| b.is_ascii_digit()) || frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let frac = format!("{:0<3}", &frac[..frac.len().min(3)]);
    let ms = secs.parse::<i64>().ok()? * 1000 + frac.parse::<i64>().ok()?;
    let result = f[3].to_string();
    let target = f[6];
    // 只留 host[:port]：去掉路徑、query、fragment 與 userinfo (可能含帳密)
    let authority = match target.split_once("://") {
        Some((_, rest)) => rest.split(['/', '?', '#']).next().unwrap_or(rest),
        None => target,
    };
    let host = authority.rsplit('@').next().unwrap_or(authority).to_string();
    Some(Egress {
        ms,
        client: f[2].to_string(),
        // 只有 Squid 實際轉送或建立 tunnel 才算放行；TCP_DENIED、NONE_NONE (請求不完整) 都不算
        allowed: !result.starts_with("TCP_DENIED") && !result.starts_with("NONE"),
        result,
        bytes: f[4].parse().ok()?,
        method: f[5].to_string(),
        host,
    })
}

/// tcplog receiver 寫出的 OTLP 行：每筆 log record 的 body 是一行 Squid log。
pub fn parse_egress_otlp_line(line: &str, data: &mut Data) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return false;
    };
    let Some(resource_logs) = v.get("resourceLogs").and_then(Value::as_array) else {
        return false;
    };
    for rec in resource_logs
        .iter()
        .flat_map(|rl| rl.get("scopeLogs").and_then(Value::as_array).into_iter().flatten())
        .flat_map(|sl| sl.get("logRecords").and_then(Value::as_array).into_iter().flatten())
    {
        match rec
            .pointer("/body/stringValue")
            .and_then(Value::as_str)
            .and_then(parse_squid_line)
        {
            Some(e) => data.egress.push(e),
            None => data.unparsed += 1,
        }
    }
    true
}

/// Portia JSONL 一行。
pub fn parse_portia_line(line: &str) -> Option<Package> {
    let v: Value = serde_json::from_str(line).ok()?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    Some(Package {
        ms: time::parse_rfc3339_utc_ms(&s("ts")?)?,
        ecosystem: s("ecosystem").unwrap_or_else(|| "-".into()),
        package: s("package").unwrap_or_else(|| "-".into()),
        version: s("version"),
        kind: s("kind").unwrap_or_default(),
        allowed: s("decision")? == "allow",
        failed: v.get("status").and_then(Value::as_u64).is_some_and(|n| n >= 400)
            || v.get("complete").and_then(Value::as_bool) == Some(false),
        reason: s("reason").unwrap_or_default(),
        client: s("client_name"),
    })
}

/// uran worker 稽核 JSONL 一行：必須是 `source` 為 `worker` 的物件，且有 `ts` 與 `event`。
pub fn parse_worker_line(line: &str) -> Option<WorkerEvent> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("source")?.as_str()? != "worker" {
        return None;
    }
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let outcome = s("result")
        .or_else(|| s("decision"))
        .or_else(|| s("end"))
        .unwrap_or_default();
    Some(WorkerEvent {
        ms: time::parse_rfc3339_utc_ms(&s("ts")?)?,
        event: s("event")?,
        job: s("job").unwrap_or_default(),
        project_id: v.get("project_id").and_then(Value::as_u64),
        iid: v.get("iid").and_then(Value::as_u64),
        outcome: truncate(&outcome),
        reason: truncate(&s("reason").or_else(|| s("error")).unwrap_or_default()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_keep_only_the_host() {
        for (input, want) in [
            ("curl https://x.test/cb?token=SECRET", "curl https://x.test/…"),
            (
                r#"{"url":"https://u:pw@api.example.com:8443/a#f"}"#,
                r#"{"url":"https://api.example.com:8443/…"}"#,
            ),
            ("git clone https://github.com", "git clone https://github.com"),
            ("see http://a.b?q=1 and ftp://c.d/x", "see http://a.b/… and ftp://c.d/…"),
            ("no url here :// ok", "no url here :// ok"),
            ("1://x/y", "1://x/y"),
            ("中文 https://例.tw/路徑", "中文 https://例.tw/…"),
        ] {
            assert_eq!(redact_urls(input), want, "{input}");
        }
    }

    #[test]
    fn worker_lines_are_parsed_strictly() {
        let ok = r#"{"ts":"2026-11-03T02:00:00.500Z","source":"worker","event":"job_end","job":"gl1-m2-1","project_id":1,"iid":2,"result":"failed","reason":"逾時"}"#;
        assert_eq!(
            parse_worker_line(ok),
            Some(WorkerEvent {
                ms: 1_793_671_200_500,
                event: "job_end".into(),
                job: "gl1-m2-1".into(),
                project_id: Some(1),
                iid: Some(2),
                outcome: "failed".into(),
                reason: "逾時".into(),
            })
        );
        for bad in [
            r#"{"ts":"2026-11-03T02:00:00Z","source":"agent","event":"job_end"}"#,
            r#"{"ts":"2026-11-03T02:00:00Z","event":"job_end"}"#,
            r#"{"ts":"bad","source":"worker","event":"x"}"#,
            r#"{"ts":"2026-11-03T02:00:00Z","source":"worker"}"#,
            r#"["worker"]"#,
            "not json",
        ] {
            assert_eq!(parse_worker_line(bad), None, "{bad}");
        }
    }

    fn otlp(resource: &str, records: &str) -> String {
        format!(
            r#"{{"resourceLogs":[{{"resource":{{"attributes":[{resource}]}},"scopeLogs":[{{"scope":{{}},"logRecords":[{records}]}}]}}]}}"#
        )
    }

    fn s(k: &str, v: &str) -> String {
        format!(
            r#"{{"key":"{k}","value":{{"stringValue":{}}}}}"#,
            serde_json::to_string(v).unwrap()
        )
    }

    fn rec(ns: &str, attrs: &[String]) -> String {
        format!(r#"{{"timeUnixNano":"{ns}","attributes":[{}]}}"#, attrs.join(","))
    }

    #[test]
    fn real_user_prompt_record_is_parsed() {
        // 實測 Claude Code 2.1.318 送出的 user_prompt (欄位節錄)
        let line = r#"{"resourceLogs":[{"resource":{"attributes":[{"key":"service.name","value":{"stringValue":"claude-code"}},{"key":"service.version","value":{"stringValue":"2.1.318"}}]},"scopeLogs":[{"scope":{"name":"com.anthropic.claude_code.events","version":"2.1.318"},"logRecords":[{"timeUnixNano":"1793814199861000000","observedTimeUnixNano":"1793814199861000000","body":{"stringValue":"claude_code.user_prompt"},"attributes":[{"key":"session.id","value":{"stringValue":"0d7efdb6"}},{"key":"event.name","value":{"stringValue":"user_prompt"}},{"key":"event.sequence","value":{"intValue":"5"}},{"key":"prompt_length","value":{"stringValue":"7"}},{"key":"prompt","value":{"stringValue":"attack0"}}]}]}]}]}"#;
        let mut d = Data::default();
        assert!(parse_otlp_line(line, &mut d));
        assert_eq!(
            d.prompts,
            [Prompt {
                ms: 1_793_814_199_861,
                project: "-".into(),
                text: "attack0".into()
            }]
        );
    }

    #[test]
    fn api_requests_keep_raw_cost_and_tokens() {
        // 數值可能是 stringValue、intValue (字串) 或 doubleValue
        let line = otlp(
            &s("uran.project", "demo"),
            &[
                rec(
                    "1793814199861000000",
                    &[
                        s("event.name", "api_request"),
                        s("session.id", "s1"),
                        s("model", "claude-opus-5-5"),
                        r#"{"key":"cost_usd","value":{"doubleValue":0.123456}}"#.into(),
                        r#"{"key":"input_tokens","value":{"intValue":"12"}}"#.into(),
                        s("output_tokens", "345"),
                        s("cache_read_tokens", "67890"),
                        s("cache_creation_tokens", "1234"),
                        s("duration_ms", "4567"),
                    ],
                ),
                // 負數、非數字的金額記為 0；沒有的 token 為 0
                rec(
                    "1793814200000000000",
                    &[
                        s("event.name", "api_request"),
                        s("cost_usd", "-1"),
                        s("input_tokens", "x"),
                    ],
                ),
            ]
            .join(","),
        );
        let mut d = Data::default();
        assert!(parse_otlp_line(&line, &mut d));
        assert_eq!(
            d.requests[0],
            ApiRequest {
                ms: 1_793_814_199_861,
                session: "s1".into(),
                project: "demo".into(),
                model: "claude-opus-5-5".into(),
                cost_usd: 0.123456,
                input_tokens: 12,
                output_tokens: 345,
                cache_read_tokens: 67890,
                cache_creation_tokens: 1234,
                duration_ms: 4567,
            }
        );
        assert_eq!((d.requests[1].cost_usd, d.requests[1].input_tokens), (0.0, 0));
    }

    #[test]
    fn tool_results_and_rejections() {
        let line = otlp(
            &s("uran.project", "demo"),
            &[
                rec(
                    "1793814199861000000",
                    &[
                        s("event.name", "tool_result"),
                        s("tool_name", "Bash"),
                        s("session.id", "s1"),
                        s("success", "true"),
                        s("tool_input", r#"{"command":"git status","description":"x"}"#),
                    ],
                ),
                rec(
                    "1793814200000000000",
                    &[
                        s("event.name", "tool_result"),
                        s("tool_name", "Read"),
                        s("success", "false"),
                        s("tool_input", r#"{"file_path":"/etc/passwd"}"#),
                    ],
                ),
                rec(
                    "1793814201000000000",
                    &[
                        s("event.name", "tool_decision"),
                        s("tool_name", "Bash"),
                        s("decision", "reject"),
                        s("source", "config"),
                    ],
                ),
                rec(
                    "1793814202000000000",
                    &[
                        s("event.name", "tool_decision"),
                        s("tool_name", "Read"),
                        s("decision", "accept"),
                    ],
                ),
                rec("1793814203000000000", &[s("event.name", "api_error")]),
            ]
            .join(","),
        );
        let mut d = Data::default();
        assert!(parse_otlp_line(&line, &mut d));
        assert_eq!(d.tools.len(), 2);
        assert_eq!(d.tools[0].project, "demo");
        assert_eq!(d.tools[0].input.as_deref(), Some("git status"));
        assert_eq!(d.tools[0].success, Some(true));
        assert_eq!(d.tools[1].input.as_deref(), Some(r#"{"file_path":"/etc/passwd"}"#));
        assert_eq!(d.tools[1].success, Some(false));
        assert_eq!(d.rejections.len(), 1);
        assert_eq!(d.rejections[0].source, "config");
    }

    /// uran 的稽核 hook (`runtime/config/hooks/audit`，`agent.audit_source = "hook"`) 送出的紀錄 (實際的輸出)：
    /// 與 OTel 的一樣讀得到 (auto mode 的拒絕、prompt)
    #[test]
    fn audit_hook_records_are_parsed() {
        let line = r#"{"resourceLogs":[{"resource":{"attributes":[{"key":"service.name","value":{"stringValue":"claude-code"}},{"key":"uran.project","value":{"stringValue":"main"}},{"key":"uran.audit","value":{"stringValue":"hook"}}]},"scopeLogs":[{"scope":{"name":"uran.hooks.audit"},"logRecords":[{"timeUnixNano":"1796745371316000000","attributes":[{"key":"event.name","value":{"stringValue":"tool_decision"}},{"key":"decision","value":{"stringValue":"reject"}},{"key":"source","value":{"stringValue":"auto_mode"}},{"key":"tool_name","value":{"stringValue":"Bash"}},{"key":"tool_input","value":{"stringValue":"{\"command\":\"rm -rf /\"}"}},{"key":"session.id","value":{"stringValue":"s1"}}]}]}]},{"resource":{"attributes":[{"key":"uran.project","value":{"stringValue":"main"}}]},"scopeLogs":[{"scope":{"name":"uran.hooks.audit"},"logRecords":[{"timeUnixNano":"1796745371328000000","attributes":[{"key":"event.name","value":{"stringValue":"user_prompt"}},{"key":"prompt","value":{"stringValue":"fix it"}},{"key":"session.id","value":{"stringValue":"s1"}}]}]}]}]}"#;
        let mut d = Data::default();
        assert!(parse_otlp_line(line, &mut d));
        assert_eq!(d.rejections.len(), 1);
        let r = &d.rejections[0];
        assert_eq!(
            (
                r.project.as_str(),
                r.tool.as_str(),
                r.source.as_str(),
                r.input.as_deref(),
                r.ms
            ),
            ("main", "Bash", "auto_mode", Some("rm -rf /"), 1_796_745_371_316)
        );
        assert_eq!(d.prompts.len(), 1);
        assert_eq!(
            (d.prompts[0].project.as_str(), d.prompts[0].text.as_str()),
            ("main", "fix it")
        );
    }

    #[test]
    fn long_input_is_truncated_on_char_boundary() {
        let mut a = BTreeMap::new();
        a.insert("tool_input".to_string(), "中".repeat(MAX_INPUT_CHARS + 10));
        let got = input_summary("Write", &a).unwrap();
        assert_eq!(got.chars().count(), MAX_INPUT_CHARS + 1);
        assert!(got.ends_with('…'));
        a.insert("tool_input".to_string(), "short".into());
        assert_eq!(input_summary("Write", &a).as_deref(), Some("short"));
    }

    /// 繞過：Task、Agent 的 prompt 不能經由其他形式出現 (非 JSON、巢狀、非字串、tool_parameters)
    #[test]
    fn subagent_prompts_are_never_output() {
        let summary = |tool: &str, key: &str, raw: &str| {
            let mut a = BTreeMap::new();
            a.insert(key.to_string(), raw.to_string());
            input_summary(tool, &a)
        };
        let raw = r#"{"description":"修 bug","subagent_type":"general","prompt":"SECRET-PROMPT"}"#;
        for tool in ["Task", "Agent"] {
            assert_eq!(
                summary(tool, "tool_input", raw).as_deref(),
                Some(r#"{"description":"修 bug","subagent_type":"general"}"#)
            );
            assert_eq!(
                summary(tool, "tool_parameters", raw).as_deref(),
                Some(r#"{"description":"修 bug","subagent_type":"general"}"#)
            );
        }
        for bad in [
            "SECRET-PROMPT not json",
            r#"["SECRET-PROMPT"]"#,
            r#""SECRET-PROMPT""#,
            r#"{"description":{"prompt":"SECRET-PROMPT"},"subagent_type":["SECRET-PROMPT"]}"#,
            r#"{"Prompt":"SECRET-PROMPT","PROMPT":"SECRET-PROMPT"}"#,
        ] {
            let got = summary("Task", "tool_input", bad);
            assert!(!got.unwrap_or_default().contains("SECRET-PROMPT"), "{bad}");
        }
        // 其他 tool 照舊保留原文 (大小寫不同的名稱不是 Task)
        assert_eq!(summary("task", "tool_input", raw).as_deref(), Some(raw));
    }

    #[test]
    fn bash_parameters_fallback_and_non_json_input() {
        let mut a = BTreeMap::new();
        a.insert(
            "tool_parameters".to_string(),
            r#"{"bash_command":"ls","full_command":"ls -la /"}"#.to_string(),
        );
        assert_eq!(input_summary("Bash", &a).as_deref(), Some("ls -la /"));
        a.insert("tool_input".to_string(), "not json".to_string());
        assert_eq!(input_summary("Bash", &a).as_deref(), Some("not json"));
        assert_eq!(input_summary("Bash", &BTreeMap::new()), None);
    }

    #[test]
    fn malformed_otlp_is_reported_not_fatal() {
        let mut d = Data::default();
        assert!(!parse_otlp_line("not json", &mut d));
        assert!(!parse_otlp_line(r#"{"other":1}"#, &mut d));
        // 沒有時間的 record 計入 unparsed
        assert!(parse_otlp_line(&otlp("", r#"{"attributes":[]}"#), &mut d));
        assert_eq!(d.unparsed, 1);
    }

    #[test]
    fn squid_lines() {
        let e = parse_squid_line(
            "1793813044.550      0 172.19.0.5 TCP_DENIED/403 3348 CONNECT denied.test:443 - HIER_NONE/- text/html",
        )
        .unwrap();
        assert_eq!(
            e,
            Egress {
                ms: 1_793_813_044_550,
                client: "172.19.0.5".into(),
                allowed: false,
                result: "TCP_DENIED/403".into(),
                bytes: 3348,
                method: "CONNECT".into(),
                host: "denied.test:443".into()
            }
        );
        let t = parse_squid_line(
            "1793813045.1   1200 172.19.0.5 TCP_TUNNEL/200 39 CONNECT github.com:443 - HIER_DIRECT/1.2.3.4 -",
        )
        .unwrap();
        assert!(t.allowed);
        assert_eq!(t.ms, 1_793_813_045_100);
        let g = parse_squid_line(
            "1793813046.000 5 10.0.0.2 TCP_MISS/200 314 GET http://allowed.test/a/b?c=d - HIER_DIRECT/x text/html",
        )
        .unwrap();
        assert_eq!(g.host, "allowed.test");
        let n = parse_squid_line(
            "1793813046.000 0 10.0.0.2 NONE_NONE/000 0 - error:transaction-end-before-headers - HIER_NONE/- -",
        )
        .unwrap();
        assert!(!n.allowed);
        for bad in [
            "",
            "garbage",
            "x 0 1.2.3.4 TCP_MISS/200 1 GET http://a/",
            "1.0 0 1.2.3.4 TCP_MISS/200 notanumber GET http://a/",
        ] {
            assert_eq!(parse_squid_line(bad), None, "{bad}");
        }
    }

    #[test]
    fn egress_otlp_wrapping() {
        let line = r#"{"resourceLogs":[{"resource":{},"scopeLogs":[{"scope":{"name":"tcplogreceiver"},"logRecords":[{"observedTimeUnixNano":"1","body":{"stringValue":"1793813044.550 0 172.19.0.5 TCP_DENIED/403 3348 CONNECT denied.test:443 - HIER_NONE/- text/html"}},{"body":{"stringValue":"broken"}}]}]}]}"#;
        let mut d = Data::default();
        assert!(parse_egress_otlp_line(line, &mut d));
        assert_eq!(d.egress.len(), 1);
        assert_eq!(d.unparsed, 1);
    }

    #[test]
    fn portia_lines() {
        let p = parse_portia_line(r#"{"ts":"2026-10-28T01:23:45.678Z","ecosystem":"npm","kind":"download","package":"react","version":"19.0.0","decision":"allow","reason":"allowlisted","status":200}"#).unwrap();
        assert_eq!(
            p,
            Package {
                ms: 1_793_150_625_678,
                ecosystem: "npm".into(),
                package: "react".into(),
                version: Some("19.0.0".into()),
                kind: "download".into(),
                allowed: true,
                failed: false,
                reason: "allowlisted".into(),
                client: None
            }
        );
        let d = parse_portia_line(r#"{"ts":"2026-10-28T01:23:45Z","ecosystem":"pypi","kind":"metadata","package":"requests","version":null,"decision":"deny","reason":"not-allowlisted"}"#).unwrap();
        assert!(!d.allowed);
        assert_eq!(d.version, None);
        assert_eq!(parse_portia_line(r#"{"ts":"bad","decision":"allow"}"#), None);
        assert_eq!(parse_portia_line(r#"{"ts":"2026-10-28T01:23:45Z"}"#), None);
    }
}

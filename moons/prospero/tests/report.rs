//! 以實際執行 binary 的方式驗證報表：區間篩選、彙總數值、JSON 輸出、終端機注入防護。

use std::path::Path;
use std::process::{Command, Output};

fn otlp_record(ns: u64, attrs: &[(&str, &str)]) -> String {
    let a: Vec<String> = attrs
        .iter()
        .map(|(k, v)| {
            format!(
                r#"{{"key":"{k}","value":{{"stringValue":{}}}}}"#,
                serde_json::to_string(v).unwrap()
            )
        })
        .collect();
    format!(r#"{{"timeUnixNano":"{ns}","attributes":[{}]}}"#, a.join(","))
}

fn otlp_line(project: &str, records: &[String]) -> String {
    format!(
        r#"{{"resourceLogs":[{{"resource":{{"attributes":[{{"key":"uran.project","value":{{"stringValue":"{project}"}}}}]}},"scopeLogs":[{{"logRecords":[{}]}}]}}]}}"#,
        records.join(",")
    )
}

fn squid_line(lines: &[&str]) -> String {
    let recs: Vec<String> = lines
        .iter()
        .map(|l| {
            format!(
                r#"{{"observedTimeUnixNano":"1","body":{{"stringValue":{}}}}}"#,
                serde_json::to_string(l).unwrap()
            )
        })
        .collect();
    format!(
        r#"{{"resourceLogs":[{{"resource":{{}},"scopeLogs":[{{"logRecords":[{}]}}]}}]}}"#,
        recs.join(",")
    )
}

// 時間點 (UTC)：D1 = 2026-11-03 02:00:00 (+0800 為 10:00)，D2 = 2026-11-04 02:00:00
// 以 `date -u -d '2026-11-03 02:00:00' +%s` 驗算：1793671200、1793757600
const D1: u64 = 1_793_671_200;
const D2: u64 = 1_793_757_600;

fn fixture(root: &Path) {
    for d in ["claude", "egress", "portia"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    let ns = |s: u64| s * 1_000_000_000;
    let claude = [
        otlp_line(
            "demo",
            &[
                otlp_record(
                    ns(D1),
                    &[
                        ("event.name", "tool_result"),
                        ("tool_name", "Bash"),
                        ("success", "true"),
                        ("tool_input", r#"{"command":"git status"}"#),
                    ],
                ),
                otlp_record(
                    ns(D1) + 1,
                    &[
                        ("event.name", "tool_result"),
                        ("tool_name", "Bash"),
                        ("success", "true"),
                        ("tool_input", r#"{"command":"git status"}"#),
                    ],
                ),
                otlp_record(
                    ns(D2),
                    &[
                        ("event.name", "tool_result"),
                        ("tool_name", "Bash"),
                        ("success", "false"),
                        ("tool_input", "{\"command\":\"echo \\u001b[2Jpwned | tee x\"}"),
                    ],
                ),
                otlp_record(
                    ns(D2),
                    &[
                        ("event.name", "tool_result"),
                        ("tool_name", "Read"),
                        ("success", "true"),
                        ("tool_input", r#"{"file_path":"/workspace/demo/a.rs"}"#),
                    ],
                ),
                otlp_record(
                    ns(D2),
                    &[
                        ("event.name", "tool_decision"),
                        ("tool_name", "Bash"),
                        ("decision", "reject"),
                        ("source", "config"),
                        ("tool_input", r#"{"command":"printenv"}"#),
                    ],
                ),
                otlp_record(ns(D2), &[("event.name", "user_prompt"), ("prompt", "fix the bug")]),
            ],
        ),
        "garbage line".to_string(),
    ]
    .join("\n");
    std::fs::write(root.join("claude/claude.jsonl"), claude + "\n").unwrap();
    let egress = squid_line(&[
        &format!("{D1}.000 10 10.0.0.2 TCP_TUNNEL/200 5000 CONNECT github.com:443 - HIER_DIRECT/x -"),
        &format!("{D2}.000 10 10.0.0.2 TCP_TUNNEL/200 1000 CONNECT github.com:443 - HIER_DIRECT/x -"),
        &format!("{D2}.000 10 10.0.0.2 TCP_TUNNEL/200 300 CONNECT api.anthropic.com:443 - HIER_DIRECT/x -"),
        &format!("{D2}.000 0 10.0.0.2 TCP_DENIED/403 3300 CONNECT evil.example:443 - HIER_NONE/- text/html"),
        &format!("{D2}.000 0 10.0.0.2 TCP_DENIED/403 3300 CONNECT evil.example:443 - HIER_NONE/- text/html"),
        &format!("{D2}.000 0 10.0.0.2 TCP_DENIED/403 3300 GET http://x.test/secret?q=1 - HIER_NONE/- text/html"),
    ]);
    std::fs::write(root.join("egress/egress.jsonl"), egress + "\n").unwrap();
    let portia = [
        r#"{"ts":"2026-11-04T02:00:00Z","ecosystem":"npm","kind":"download","package":"react","version":"19.0.0","decision":"allow","reason":"allowlisted"}"#,
        r#"{"ts":"2026-11-04T02:00:01Z","ecosystem":"npm","kind":"metadata","package":"react","version":null,"decision":"allow","reason":"allowlisted"}"#,
        r#"{"ts":"2026-11-04T02:00:02Z","ecosystem":"pypi","kind":"metadata","package":"requestz","version":null,"decision":"deny","reason":"not-allowlisted"}"#,
        r#"{"ts":"2026-11-03T02:00:00Z","ecosystem":"npm","kind":"download","package":"lodash","version":"4.17.21","decision":"allow","reason":"allowlisted"}"#,
    ];
    std::fs::write(root.join("portia/audit-2026-11-04.jsonl"), portia.join("\n") + "\n").unwrap();
}

fn report(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_prospero"))
        .arg("report")
        .args(args)
        .env("PROSPERO_CLAUDE_DIR", root.join("claude"))
        .env("PROSPERO_EGRESS_DIR", root.join("egress"))
        .env("PROSPERO_PORTIA_DIR", root.join("portia"))
        .output()
        .unwrap()
}

fn text(out: &Output) -> String {
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout.clone()).unwrap()
}

#[test]
fn full_range_markdown() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let out = text(&report(
        tmp.path(),
        &[
            "--since",
            "2026-11-01",
            "--until",
            "2026-11-04",
            "--tz",
            "+0800",
            "--section",
            "summary,tools,bash,rejected,prompts,hosts,denied,packages",
        ],
    ));
    for expected in [
        "# 稽核報表：2026-11-01 00:00:00 ～ 2026-11-04 23:59:59 (+0800)",
        "| tool 呼叫 | 4 (失敗 1) |",
        "| 被拒絕的 tool | 1 |",
        "| prompt | 1 |",
        "| 對外連線 | 6 (封鎖 3) |",
        "| 套件請求 | 4 (拒絕 1，失敗 0) |",
        "| 無法解析的紀錄 | 1 |",
        "| Bash | 3 | 1 |",
        "| Read | 1 | 0 |",
        "| 2 | `git status` |",
        "| config | printenv |",
        "| fix the bug |",
        "| github.com:443 | 2 | 6000 |",
        "| api.anthropic.com:443 | 1 | 300 |",
        "| evil.example:443 | 2 |",
        "| x.test | 1 |",
        "| npm | react | 19.0.0 | 1 |",
        "| npm | lodash | 4.17.21 | 1 |",
        "| pypi | requestz | not-allowlisted | 1 |",
    ] {
        assert!(out.contains(expected), "missing {expected:?} in\n{out}");
    }
    // 網址路徑與 query 不出現在報表 (只記 host)
    assert!(!out.contains("secret"));
}

#[test]
fn terminal_escape_from_agent_is_neutralized() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let out = report(tmp.path(), &["--since", "all", "--section", "bash"]);
    assert!(!out.stdout.contains(&0x1b), "raw ESC must not reach the host terminal");
    let s = text(&out);
    assert!(s.contains("echo �[2Jpwned \\| tee x"), "{s}");
}

#[test]
fn day_filter_uses_timezone() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    // 2026-11-03 (+0800) 只含 D1 的紀錄
    let day1 = text(&report(
        tmp.path(),
        &[
            "--since",
            "2026-11-03",
            "--until",
            "2026-11-03",
            "--tz",
            "+0800",
            "--section",
            "summary",
        ],
    ));
    assert!(day1.contains("| tool 呼叫 | 2 (失敗 0) |"), "{day1}");
    assert!(day1.contains("| 對外連線 | 1 (封鎖 0) |"), "{day1}");
    assert!(day1.contains("| 套件請求 | 1 (拒絕 0，失敗 0) |"), "{day1}");
    // UTC-12：D1 (02:00 UTC) 落在當地 11/02，2026-11-03 只剩 D2
    let shifted = text(&report(
        tmp.path(),
        &[
            "--since",
            "2026-11-03",
            "--until",
            "2026-11-03",
            "--tz",
            "-1200",
            "--section",
            "summary",
        ],
    ));
    assert!(shifted.contains("| tool 呼叫 | 2 (失敗 1) |"), "{shifted}");
}

#[test]
fn json_output() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let out = text(&report(
        tmp.path(),
        &["--since", "all", "--json", "--section", "summary,denied"],
    ));
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["summary"]["tool_calls"], 4);
    assert_eq!(v["summary"]["egress_blocked"], 3);
    assert_eq!(v["denied"][0]["key"], "evil.example:443");
    assert_eq!(v["denied"][0]["count"], 2);
    assert!(v["range"]["start_ms"].is_null());
}

#[test]
fn missing_directories_give_empty_report() {
    let tmp = tempfile::tempdir().unwrap();
    let out = text(&report(tmp.path(), &["--since", "all", "--section", "summary"]));
    assert!(out.contains("| tool 呼叫 | 0 (失敗 0) |"));
}

#[test]
fn invalid_arguments_exit_2() {
    let tmp = tempfile::tempdir().unwrap();
    for args in [
        &["--since", "2026-13-01"][..],
        &["--tz", "Asia/Taipei"],
        &["--section", "x"],
    ] {
        assert_eq!(report(tmp.path(), args).status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn json_mode_has_no_raw_terminal_controls_or_bidi() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let evil = otlp_line(
        "demo",
        &[otlp_record(
            1_793_757_600_000_000_000,
            &[
                ("event.name", "tool_result"),
                ("tool_name", "Bash"),
                ("tool_input", "{\"command\":\"x\u{9b}2J\u{202E}y\"}"),
            ],
        )],
    );
    std::fs::write(tmp.path().join("claude/claude-2.jsonl"), evil + "\n").unwrap();
    let out = report(tmp.path(), &["--since", "all", "--json", "--section", "bash"]);
    let s = text(&out);
    assert!(!s.contains('\u{9b}') && !s.contains('\u{202E}'), "{s}");
    assert!(s.contains("\\u009b") && s.contains("\\u202e"), "{s}");
    let md = text(&report(tmp.path(), &["--since", "all", "--section", "bash"]));
    assert!(!md.contains('\u{9b}') && !md.contains('\u{202E}'));
}

#[test]
fn negative_offset_header_keeps_sign() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let out = text(&report(
        tmp.path(),
        &[
            "--since",
            "2026-11-03",
            "--until",
            "2026-11-03",
            "--tz",
            "-0030",
            "--section",
            "summary",
        ],
    ));
    assert!(out.contains("(-0030)"), "{out}");
}

#[test]
fn missing_source_is_flagged_not_silent() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    std::fs::remove_dir_all(tmp.path().join("portia")).unwrap();
    let out = text(&report(tmp.path(), &["--since", "all", "--section", "summary"]));
    assert!(out.contains("| ⚠ 來源不存在或不完整 | portia |"), "{out}");
}

fn report_stdin(root: &Path, args: &[&str], stdin: &[u8]) -> Output {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_prospero"))
        .arg("report")
        .args(args)
        .env("PROSPERO_CLAUDE_DIR", root.join("claude"))
        .env("PROSPERO_EGRESS_DIR", root.join("egress"))
        .env("PROSPERO_PORTIA_DIR", root.join("portia"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // 不帶 --worker-stdin 時 prospero 不讀 stdin，可能已結束
    if let Err(e) = child.stdin.take().unwrap().write_all(stdin) {
        assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe, "{e}");
    }
    child.wait_with_output().unwrap()
}

#[test]
fn worker_audit_from_stdin() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let input = concat!(
        r#"{"ts":"2026-11-03T02:00:00Z","source":"worker","event":"job_start","job":"gl1-m2-1","project_id":1,"iid":2}"#,
        "\n",
        r#"{"ts":"2026-11-03T02:10:00Z","source":"worker","event":"job_end","job":"gl1-m2-1","project_id":1,"iid":2,"result":"failed","reason":"逾時 | x"}"#,
        "\n",
        // 偽造 source 的行不採用
        r#"{"ts":"2026-11-03T02:20:00Z","source":"agent","event":"job_end","result":"done"}"#,
        "\n"
    );
    let input = format!(
        "{input}{{\"source\":\"uran\",\"event\":\"end\",\"bytes\":{}}}\n",
        input.len()
    );
    let out = text(&report_stdin(
        tmp.path(),
        &["--since", "all", "--section", "summary,worker", "--worker-stdin"],
        input.as_bytes(),
    ));
    assert!(out.contains("| worker job | 1 (失敗 1) |"), "{out}");
    assert!(!out.contains("傳輸不完整"), "{out}");
    assert!(out.contains("| gl1-m2-1 | 1!2 | failed | 逾時 \\| x |"), "{out}");
    // fixture 本身有 1 筆無法解析，加上偽造 source 的 1 行
    assert!(out.contains("| 無法解析的紀錄 | 2 |"), "{out}");
    // 沒有 --worker-stdin 時不讀 stdin，也不列 worker：0 會被當成沒有任務
    let out = text(&report_stdin(tmp.path(), &["--since", "all"], input.as_bytes()));
    assert!(!out.contains("worker") && out.contains("## 摘要"), "{out}");
    // uran 讀不到 worker 稽核時明示
    let out = text(&report_stdin(
        tmp.path(),
        &["--since", "all", "--section", "summary", "--worker-unreadable"],
        b"",
    ));
    assert!(out.contains("worker (未讀取)"), "{out}");
}

/// 下載過的套件：次數、第一次與最後一次的時間、來源 (Portia 的 client_name，依名稱、不重複)
#[test]
fn downloaded_packages_have_their_sources() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let extra = [
        r#"{"ts":"2026-11-04T03:00:00Z","ecosystem":"npm","kind":"download","package":"react","version":"19.0.0","decision":"allow","reason":"allowlisted","client_name":"web"}"#,
        r#"{"ts":"2026-11-04T01:00:00Z","ecosystem":"npm","kind":"download","package":"react","version":"19.0.0","decision":"allow","reason":"allowlisted","client_name":"default"}"#,
        r#"{"ts":"2026-11-04T04:00:00Z","ecosystem":"npm","kind":"download","package":"react","version":"19.0.0","decision":"allow","reason":"allowlisted","client_name":"web"}"#,
        // 拒絕的與 metadata 不算來源
        r#"{"ts":"2026-11-04T05:00:00Z","ecosystem":"npm","kind":"download","package":"react","version":"19.0.0","decision":"deny","reason":"x","client_name":"evil"}"#,
        r#"{"ts":"2026-11-04T05:00:00Z","ecosystem":"npm","kind":"metadata","package":"react","version":"19.0.0","decision":"allow","reason":"x","client_name":"meta"}"#,
    ];
    let path = tmp.path().join("portia/audit-2026-11-04.jsonl");
    let mut text_now = std::fs::read_to_string(&path).unwrap();
    text_now.push_str(&(extra.join("\n") + "\n"));
    std::fs::write(&path, text_now).unwrap();
    let out = text(&report(
        tmp.path(),
        &["--since", "all", "--json", "--section", "packages"],
    ));
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let react = v["packages"]["downloaded"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["package"] == "react")
        .unwrap()
        .clone();
    assert_eq!(react["count"], 4, "{react}");
    assert_eq!(react["clients"], serde_json::json!(["default", "web"]));
    assert_eq!(react["first_ms"], 1_793_754_000_000i64, "{react}");
    assert_eq!(react["last_ms"], 1_793_764_800_000i64, "{react}");
    let lodash = v["packages"]["downloaded"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["package"] == "lodash")
        .unwrap()
        .clone();
    assert_eq!(lodash["clients"], serde_json::json!([]));
}

/// 上游沒有的版本、連線失敗、傳送中斷不算已下載 (學習模式以 downloaded 提出白名單)，另外列出
#[test]
fn failed_downloads_are_not_listed_as_downloaded() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let line = |package: &str, kind: &str, status: u16, complete: bool| {
        serde_json::json!({"ts": "2026-11-04T03:00:00Z", "ecosystem": "npm", "kind": kind, "package": package,
            "version": "1.0.0", "decision": "allow", "reason": "learn-mode", "status": status,
            "complete": complete, "client_name": "web"})
        .to_string()
    };
    let lines = [
        line("no-such", "download", 404, true),
        line("bad-gateway", "download", 502, true),
        line("cut-off", "download", 200, false),
        line("no-meta", "metadata", 404, true),
        // 同一個版本先失敗再成功：只算成功的那一次
        line("retried", "download", 502, true),
        line("retried", "download", 200, true),
    ];
    std::fs::write(tmp.path().join("portia/audit-2026-11-05.jsonl"), lines.join("\n")).unwrap();
    let out = text(&report(
        tmp.path(),
        &["--since", "all", "--json", "--section", "summary,packages"],
    ));
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let list = |key: &str| -> Vec<(String, u64)> {
        v["packages"][key]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p["package"].as_str().unwrap().into(), p["count"].as_u64().unwrap()))
            .collect()
    };
    assert_eq!(
        list("downloaded"),
        [("lodash".into(), 1), ("react".into(), 1), ("retried".into(), 1)]
    );
    assert_eq!(
        list("failed"),
        [
            ("bad-gateway".into(), 1),
            ("cut-off".into(), 1),
            ("no-such".into(), 1),
            ("retried".into(), 1)
        ]
    );
    assert_eq!(v["summary"]["package_failed"], 5);
    let md = text(&report(tmp.path(), &["--since", "all"]));
    assert!(md.contains("| 套件請求 | 10 (拒絕 1，失敗 5) |"), "{md}");
    let (_, failed) = md.split_once("## 套件下載 (失敗)").unwrap();
    assert!(failed.contains("| npm | no-such | 1.0.0 | 1 |"), "{md}");
}

/// `requests` 只列 `--limit` 筆時，`requests_total` 仍是區間內全部的合計
#[test]
fn request_totals_ignore_the_limit() {
    let tmp = tempfile::tempdir().unwrap();
    for d in ["claude", "egress", "portia"] {
        std::fs::create_dir_all(tmp.path().join(d)).unwrap();
    }
    let request = |cost: &str, input: &str| {
        otlp_record(
            D1 * 1_000_000_000,
            &[
                ("event.name", "api_request"),
                ("cost_usd", cost),
                ("input_tokens", input),
                ("output_tokens", "10"),
                ("cache_read_tokens", "100"),
                ("cache_creation_tokens", "7"),
            ],
        )
    };
    let line = otlp_line("demo", &[request("0.25", "1"), request("0.5", "2"), request("2", "4")]);
    std::fs::write(tmp.path().join("claude/claude.jsonl"), line + "\n").unwrap();
    let args = ["--since", "all", "--section", "requests", "--json", "--limit", "1"];
    let v: serde_json::Value = serde_json::from_str(&text(&report(tmp.path(), &args))).unwrap();
    assert_eq!(v["requests"].as_array().unwrap().len(), 1);
    assert_eq!(
        v["requests_total"],
        serde_json::json!({"count": 3, "cost_usd": 2.75, "input_tokens": 7, "output_tokens": 30,
            "cache_read_tokens": 300, "cache_creation_tokens": 21})
    );
}

/// `--section requests`：每次 API 請求的金額與四種 token 照原始值輸出 (不在預設)；agent 寫的 model 與 session 清除控制字元
#[test]
fn api_requests_are_listed_raw() {
    let tmp = tempfile::tempdir().unwrap();
    for d in ["claude", "egress", "portia"] {
        std::fs::create_dir_all(tmp.path().join(d)).unwrap();
    }
    let line = otlp_line(
        "demo",
        &[otlp_record(
            D1 * 1_000_000_000,
            &[
                ("event.name", "api_request"),
                ("session.id", "s\u{1b}[2J1"),
                ("model", "claude-opus-5-5"),
                ("cost_usd", "0.0123"),
                ("input_tokens", "12"),
                ("output_tokens", "345"),
                ("cache_read_tokens", "67890"),
                ("cache_creation_tokens", "1234"),
                ("duration_ms", "4567"),
            ],
        )],
    );
    std::fs::write(tmp.path().join("claude/claude.jsonl"), line + "\n").unwrap();
    let json = text(&report(
        tmp.path(),
        &["--since", "all", "--section", "requests", "--json"],
    ));
    // JSON：危險字元寫成 `\u001b` (輸出本身沒有 ESC)，解析後是原值
    assert!(!json.contains('\u{1b}'));
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(
        v["requests"][0],
        serde_json::json!({"ms": D1 * 1000, "project": "demo", "session": "s\u{1b}[2J1", "model": "claude-opus-5-5",
            "cost_usd": 0.0123, "input_tokens": 12, "output_tokens": 345, "cache_read_tokens": 67890,
            "cache_creation_tokens": 1234, "duration_ms": 4567})
    );
    let md = text(&report(
        tmp.path(),
        &["--since", "all", "--section", "requests", "--tz", "+0000"],
    ));
    assert!(
        md.contains("| demo | s\u{fffd}[2J1 | claude-opus-5-5 | 0.0123 | 12 | 345 | 67890 | 1234 | 4567 |"),
        "{md}"
    );
    assert!(!md.contains('\u{1b}'));
    // 預設的報表沒有這一節
    assert!(!text(&report(tmp.path(), &["--since", "all"])).contains("API 請求"));
}

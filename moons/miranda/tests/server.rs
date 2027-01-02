//! 實際啟動 HTTP server 與假的 core，驗證 agent 端的入口檢查與轉送。
//! 繞過測試：缺少或偽造的 agent header、重複 header、Origin、錯誤的 content-type、超過 body 上限、GET。

use std::time::Duration;

use miranda::conn::{Limits, Listener, Peer};
use miranda::relay::{Relay, read_line};
use miranda::{MAX_BODY, MAX_LINE, server};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};

/// 假 core 收到的 (agent, op, source)：確認來源 IP 只由連線決定
static SEEN: std::sync::Mutex<Vec<(String, String, Value)>> = std::sync::Mutex::new(Vec::new());

/// 啟動 server；`core` 為 true 時接上會照實回覆的假 core。回傳 port。
async fn start(core: bool) -> u16 {
    let relay = Relay::new(Duration::from_secs(2));
    if core {
        let (ours, theirs) = tokio::io::duplex(MAX_LINE * 2);
        let (r, w) = tokio::io::split(theirs);
        let r2 = relay.clone();
        tokio::spawn(async move { r2.attach(r, w).await });
        tokio::spawn(async move {
            let (cr, mut cw) = tokio::io::split(ours);
            let mut cr = BufReader::new(cr);
            while let Ok(Some(line)) = read_line(&mut cr, MAX_LINE).await {
                let req: Value = serde_json::from_str(&line).unwrap();
                SEEN.lock().unwrap().push((
                    req["agent"].as_str().unwrap_or_default().to_string(),
                    req["op"].as_str().unwrap_or_default().to_string(),
                    req["source"].clone(),
                ));
                // 回傳收到的內容，讓測試確認轉送的欄位
                let mut result = json!({"op": req["op"], "agent": req["agent"], "args": req["args"]});
                if req["op"] == "tool_scan" && req["args"]["tool"] != "Broken" {
                    result["action"] = json!("block");
                    result["message"] = json!("why");
                }
                if req["op"] == "scan_results" && req["args"]["tool"] != "Broken" {
                    result["action"] = json!("block");
                    result["message"] = json!("why");
                    result["spans"] = json!([[[0, 1]]]);
                }
                // session 有值時一併回傳 (空字串為沒有 header)
                if req["session"].as_str().is_some_and(|s| !s.is_empty()) {
                    result["session"] = req["session"].clone();
                }
                let reply = json!({"id": req["id"], "ok": true, "result": result});
                cw.write_all(format!("{reply}\n").as_bytes()).await.unwrap();
            }
        });
        while !relay.connected().await {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = tcp.local_addr().unwrap().port();
    tokio::spawn(async move {
        axum::serve(
            Listener::new(tcp, Limits::default()),
            server::router(relay).into_make_service_with_connect_info::<Peer>(),
        )
        .await
        .unwrap()
    });
    port
}

/// 送出原始 HTTP 請求，回傳 (status, body)。
async fn http(port: u16, method: &str, headers: &[(&str, &str)], body: &[u8]) -> (u16, String) {
    http_to(port, "/mcp", method, headers, body).await
}

async fn http_to(port: u16, path: &str, method: &str, headers: &[(&str, &str)], body: &[u8]) -> (u16, String) {
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: miranda\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    // 結果維持 JSON (精簡文字另有測試)
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("X-Uran-Format")) {
        req.push_str("X-Uran-Format: json\r\n");
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    let _ = s.write_all(body).await;
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out).await;
    let text = String::from_utf8_lossy(&out).into_owned();
    let status = text.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let body = text.split("\r\n\r\n").nth(1).unwrap_or_default().to_string();
    (status, body)
}

const JSON: (&str, &str) = ("Content-Type", "application/json");

/// Claude Code (沒有 `X-Uran-Format: json`) 收到精簡文字；`json` 不分大小寫，其他值也是精簡文字
#[tokio::test]
async fn tool_results_are_compact_text_unless_json_is_asked() {
    let port = start(true).await;
    let body = br#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"claim_task","arguments":{"id":3}}}"#;
    for fmt in [None, Some("text"), Some("jsonx"), Some("")] {
        let mut h = vec![JSON, ("X-Uran-Agent", "reviewer")];
        h.push(("X-Uran-Format", fmt.unwrap_or("text")));
        let (status, out) = http(port, "POST", &h, body).await;
        assert_eq!(status, 200);
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            v["result"]["content"][0]["text"], "agent: reviewer\nargs.id: 3\nop: claim_task",
            "{fmt:?}"
        );
    }
    let (_, out) = http(
        port,
        "POST",
        &[JSON, ("X-Uran-Agent", "reviewer"), ("X-Uran-Format", "JSON")],
        body,
    )
    .await;
    let v: Value = serde_json::from_str(&out).unwrap();
    assert!(serde_json::from_str::<Value>(v["result"]["content"][0]["text"].as_str().unwrap()).is_ok());
}

#[tokio::test]
async fn tool_call_is_forwarded_with_the_session_agent() {
    let port = start(true).await;
    let body = br#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"claim_task","arguments":{"id":3}}}"#;
    let (status, out) = http(port, "POST", &[JSON, ("X-Uran-Agent", "reviewer")], body).await;
    assert_eq!(status, 200);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["id"], 7);
    assert_eq!(v["result"]["isError"], false);
    let text: Value = serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        text,
        json!({"op": "claim_task", "agent": "reviewer", "args": {"id": 3}})
    );
}

/// tool 呼叫帶上連線的來源 IP (core 以它確認 Environment)；header、參數、hook 都不能指定
#[tokio::test]
async fn tool_calls_carry_the_connection_source_only() {
    let port = start(true).await;
    let call = |extra: &'static [(&'static str, &'static str)], args: &'static str| async move {
        let body = format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"checklist","arguments":{args}}}}}"#
        );
        let mut h = vec![JSON, ("X-Uran-Agent", "srcprobe")];
        h.extend_from_slice(extra);
        http(port, "POST", &h, body.as_bytes()).await
    };
    assert_eq!(call(&[], r#"{"action":"list"}"#).await.0, 200);
    // 偽造的 header 不影響來源；參數帶 source 被拒絕 (不轉送)
    assert_eq!(
        call(
            &[("X-Uran-Source", "10.231.0.11"), ("X-Forwarded-For", "10.231.0.11")],
            r#"{"action":"list"}"#
        )
        .await
        .0,
        200
    );
    let (_, out) = call(&[], r#"{"action":"list","source":"10.231.0.11"}"#).await;
    assert!(out.contains("error") || out.contains(r#""isError":true"#), "{out}");
    let (status, _) = http_to(
        port,
        "/hook/quota",
        "POST",
        &[JSON, ("X-Uran-Agent", "srcprobe"), ("X-Uran-Source", "10.231.0.11")],
        br#"{"five_hour":{"used_percentage":42,"resets_at":1796700000}}"#,
    )
    .await;
    assert_eq!(status, 204);
    let seen: Vec<_> = SEEN
        .lock()
        .unwrap()
        .iter()
        .filter(|(a, _, _)| a == "srcprobe")
        .cloned()
        .collect();
    let tools: Vec<_> = seen.iter().filter(|(_, op, _)| op == "checklist_list").collect();
    assert_eq!(tools.len(), 2, "{seen:?}");
    assert!(tools.iter().all(|(_, _, s)| s == "127.0.0.1"), "{seen:?}");
    // hook 不帶來源 (core 只在 checklist_gen 使用)
    assert!(
        seen.iter()
            .filter(|(_, op, _)| op == "quota_report")
            .all(|(_, _, s)| s.is_null()),
        "{seen:?}"
    );
}

/// clone 只轉送專案參照，agent 名稱來自 session header (參數裡帶 agent 會被拒絕)
#[tokio::test]
async fn clone_is_forwarded_with_the_session_agent() {
    let port = start(true).await;
    let body = br#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"clone","arguments":{"project":"team/app"}}}"#;
    let (status, out) = http(port, "POST", &[JSON, ("X-Uran-Agent", "reviewer")], body).await;
    assert_eq!(status, 200);
    let v: Value = serde_json::from_str(&out).unwrap();
    let text: Value = serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        text,
        json!({"op": "clone", "agent": "reviewer", "args": {"project": "team/app"}})
    );
}

/// 送出一個 tool 呼叫，回傳 (轉送到 core 的內容，或 None：在 miranda 就被拒絕)
/// 測試以 core 的 op 撰寫：合併的 tool (checklist、gitlab_list) 換成 agent 呼叫的名稱與選擇參數
fn public(op: &str, args: &str) -> (String, String) {
    let pick = |tool: &str, key: &str, value: &str| {
        let rest = args.trim().strip_prefix('{').unwrap_or(args).trim_start();
        let sep = if rest.starts_with('}') { "" } else { "," };
        (tool.to_string(), format!(r#"{{"{key}":"{value}"{sep}{rest}"#))
    };
    if let Some(a) = op.strip_prefix("checklist_") {
        return pick("checklist", "action", a);
    }
    if let Some(k) = op.strip_prefix("list_").filter(|k| *k != "agents") {
        return pick("gitlab_list", "kind", k);
    }
    (op.to_string(), args.to_string())
}

async fn tool(port: u16, op: &str, args: &str) -> Option<Value> {
    let (name, args) = public(op, args);
    let body =
        format!(r#"{{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{{"name":"{name}","arguments":{args}}}}}"#);
    let (status, out) = http(port, "POST", &[JSON, ("X-Uran-Agent", "reviewer")], body.as_bytes()).await;
    assert_eq!(status, 200, "{out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    if v["error"].is_object() || v["result"]["isError"] == true {
        return None;
    }
    Some(serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap())
}

/// checklist、相關 MR、交接、checkout 的 path、reviewed：只轉送宣告的欄位，agent 名稱來自 session header；
/// 冒用其他 agent (參數帶 agent、to)、未知欄位、型別混淆、release_clone (已移除) 都不轉送
#[tokio::test]
async fn new_tools_are_forwarded_with_the_session_agent_and_strict() {
    let port = start(true).await;
    for (name, args, want) in [
        (
            "checklist_gen",
            r#"{"repo":"work/app","base":"origin/main"}"#,
            json!({"repo": "work/app", "base": "origin/main"}),
        ),
        (
            "checklist_tag",
            r#"{"checklist_id":1,"items":[2,3],"tag":"reviewed"}"#,
            json!({"checklist_id": 1, "items": [2, 3], "tag": "reviewed"}),
        ),
        (
            "checklist_list",
            r#"{"checklist_id":1,"missing":"reviewed"}"#,
            json!({"checklist_id": 1, "missing": "reviewed"}),
        ),
        ("list_agents", r#"{}"#, json!({})),
        (
            "transfer_task",
            r#"{"id":5,"to":"main"}"#,
            json!({"id": 5, "to": "main"}),
        ),
        (
            "read_mr",
            r#"{"project":"g/q","iid":4}"#,
            json!({"project": "g/q", "iid": 4}),
        ),
        (
            "read_mr",
            r#"{"project":"g/q","iid":4,"section":"diff","path":"a.rs","offset":2,"line":40}"#,
            json!({"project": "g/q", "iid": 4, "section": "diff", "path": "a.rs", "offset": 2, "line": 40}),
        ),
        ("read_threads", r#"{"id":3}"#, json!({"id": 3})),
        (
            "resolve_thread",
            r#"{"id":3,"discussion_id":"ab12","resolved":false}"#,
            json!({"id": 3, "discussion_id": "ab12", "resolved": false}),
        ),
        (
            "mr_versions",
            r#"{"id":3,"from":1,"to":2}"#,
            json!({"id": 3, "from": 1, "to": 2}),
        ),
        (
            "read_issue",
            r#"{"project":"g/q","iid":4}"#,
            json!({"project": "g/q", "iid": 4}),
        ),
        (
            "read_images",
            r#"{"kind":"issue","project":"g/q","iid":4,"images":["0123456789ab"]}"#,
            json!({"kind": "issue", "project": "g/q", "iid": 4, "images": ["0123456789ab"]}),
        ),
        ("read_reports", r#"{"id":3}"#, json!({"id": 3})),
        ("read_reports", r#"{"id":3,"job":61}"#, json!({"id": 3, "job": 61})),
        (
            "read_reports",
            r#"{"project":"g/p","iid":3,"job":61,"line":1}"#,
            json!({"project": "g/p", "iid": 3, "job": 61, "line": 1}),
        ),
        (
            "run_pipeline",
            r#"{"project":"g/p","iid":3,"action":"retry"}"#,
            json!({"project": "g/p", "iid": 3, "action": "retry"}),
        ),
        (
            "search_code",
            r#"{"project":"7","query":"fn main"}"#,
            json!({"project": "7", "query": "fn main"}),
        ),
        (
            "request_approval",
            r#"{"question":"drop table?","task_id":3}"#,
            json!({"question": "drop table?", "task_id": 3}),
        ),
        (
            "request_package",
            r#"{"ecosystem":"npm","name":"left-pad","reason":"tests"}"#,
            json!({"ecosystem": "npm", "name": "left-pad", "reason": "tests"}),
        ),
        (
            "request_learn_mode",
            r#"{"minutes":15,"reason":"tests"}"#,
            json!({"minutes": 15, "reason": "tests"}),
        ),
        ("uran_info", "{}", json!({})),
        (
            "propose_setting",
            r#"{"key":"gitlab.groups","value":["a","b"],"reason":"x"}"#,
            json!({"key": "gitlab.groups", "value": ["a", "b"], "reason": "x"}),
        ),
        (
            "propose_setting",
            r#"{"key":"gitlab.groups","value":null,"reason":"x"}"#,
            json!({"key": "gitlab.groups", "value": null, "reason": "x"}),
        ),
        (
            "request_component",
            r#"{"component":"node","version":"26","reason":"tests"}"#,
            json!({"component": "node", "version": "26", "reason": "tests"}),
        ),
        (
            "request_related_mrs",
            r#"{"id":3,"mrs":[{"project":"g/q","iid":4}],"reason":"same feature"}"#,
            json!({"id": 3, "mrs": [{"project": "g/q", "iid": 4}], "reason": "same feature"}),
        ),
        (
            "checkout",
            r#"{"id":3,"path":"work/mr"}"#,
            json!({"id": 3, "path": "work/mr"}),
        ),
        (
            "review",
            r#"{"id":3,"action":"reviewed"}"#,
            json!({"id": 3, "action": "reviewed"}),
        ),
        ("list_projects", r#"{"search":"app"}"#, json!({"search": "app"})),
        (
            "list_mrs",
            r#"{"project":"g/q","state":"opened","labels":["bug"]}"#,
            json!({"project": "g/q", "state": "opened", "labels": ["bug"]}),
        ),
        (
            "list_issues",
            r#"{"project":"g/q","page":2}"#,
            json!({"project": "g/q", "page": 2}),
        ),
        ("list_branches", r#"{"project":"7"}"#, json!({"project": "7"})),
        (
            "list_pipelines",
            r#"{"project":"7","ref":"main","status":"failed"}"#,
            json!({"project": "7", "ref": "main", "status": "failed"}),
        ),
        (
            "comment_on",
            r#"{"project":"g/q","kind":"issue","iid":4,"body":"hi"}"#,
            json!({"project": "g/q", "kind": "issue", "iid": 4, "body": "hi"}),
        ),
        (
            "label_on",
            r#"{"project":"g/q","kind":"mr","iid":4,"add_labels":["bug"]}"#,
            json!({"project": "g/q", "kind": "mr", "iid": 4, "add_labels": ["bug"], "remove_labels": []}),
        ),
        (
            "merge_mr",
            r#"{"project":"g/q","iid":4,"sha":"0123456789abcdef0123456789abcdef01234567"}"#,
            json!({"project": "g/q", "iid": 4, "sha": "0123456789abcdef0123456789abcdef01234567"}),
        ),
        ("list_labels", r#"{"project":"7"}"#, json!({"project": "7"})),
        (
            "ask_human",
            r#"{"id":3,"question":"which db?"}"#,
            json!({"id": 3, "question": "which db?"}),
        ),
        (
            "request_human_takeover",
            r#"{"id":3,"reason":"needs prod access"}"#,
            json!({"id": 3, "reason": "needs prod access"}),
        ),
    ] {
        let got = tool(port, name, args).await.unwrap_or_else(|| panic!("{name} {args}"));
        assert_eq!(got, json!({"op": name, "agent": "reviewer", "args": want}), "{name}");
    }
    for (name, args) in [
        ("checklist_gen", r#"{"repo":"a","base":"HEAD","agent":"main"}"#),
        ("checklist_tag", r#"{"checklist_id":1,"tag":"x","agent":"main"}"#),
        ("checklist_list", r#"{"agent":"main"}"#),
        ("request_handover", r#"{"id":5,"reason":"r"}"#),
        ("answer_handover", r#"{"handover_id":1,"accept":true}"#),
        ("list_agents", r#"{"session":"0123456789abcdef"}"#),
        ("transfer_task", r#"{"id":5,"to":"main","agent":"other"}"#),
        ("request_approval", r#"{"question":"q","agent":"main"}"#),
        (
            "request_related_mrs",
            r#"{"id":3,"mrs":[{"project":"g/q","iid":4}],"reason":"r","agent":"main"}"#,
        ),
        (
            "request_related_mrs",
            r#"{"id":3,"mrs":{"project":"g/q","iid":4},"reason":"r"}"#,
        ),
        ("list_agents", r#"{"all":true}"#),
        ("release_clone", r#"{"lease":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#),
        ("checkout", r#"{"id":3,"path":""}"#),
        ("list_mrs", r#"{"project":"g/q","agent":"main"}"#),
        ("list_issues", r#"{"page":51}"#),
        ("list_issues", r#"{"page":0}"#),
        ("list_projects", r#"{"search":"a\u001b[2J"}"#),
        ("list_mrs", r#"{"labels":[]}"#),
        ("list_branches", r#"{"project":""}"#),
        ("comment_on", r#"{"project":"g/q","kind":"repo","iid":4,"body":"x"}"#),
        ("comment_on", r#"{"project":"g/q","kind":"MR","iid":4,"body":"x"}"#),
        ("comment_on", r#"{"project":"g/q","kind":"mr","iid":"4","body":"x"}"#),
        (
            "comment_on",
            r#"{"project":"g/q","kind":"mr","iid":4,"body":"x","agent":"main"}"#,
        ),
        ("ask_human", r#"{"id":3,"question":""}"#),
        ("ask_human", r#"{"id":3,"question":"q","agent":"main"}"#),
        ("request_human_takeover", r#"{"id":3}"#),
    ] {
        assert!(tool(port, name, args).await.is_none(), "{name} {args}");
    }
}

/// mr_update 轉送 (agent 來自 session header)；參數格式錯誤的不轉送
#[tokio::test]
async fn mr_update_is_forwarded_and_strict() {
    let port = start(true).await;
    let body = br#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"mr_update","arguments":{"id":3,"add_reviewers":["uran-bot"]}}}"#;
    let (status, out) = http(port, "POST", &[JSON, ("X-Uran-Agent", "reviewer")], body).await;
    assert_eq!(status, 200);
    let v: Value = serde_json::from_str(&out).unwrap();
    let text: Value = serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        text,
        json!({"op": "mr_update", "agent": "reviewer", "args": {"id": 3, "add_reviewers": ["uran-bot"], "remove_reviewers": []}})
    );
    let body = br#"{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"mr_update","arguments":{"id":3,"mr":5,"project":"g/q","add_reviewers":["a"]}}}"#;
    let (_, out) = http(port, "POST", &[JSON, ("X-Uran-Agent", "reviewer")], body).await;
    assert!(out.contains("g/q"), "{out}");
    for args in [
        r#"{"id":3}"#,
        r#"{"id":3,"add_reviewers":["a&b"]}"#,
        r#"{"id":3,"mr":5,"project":"","add_reviewers":["a"]}"#,
        r#"{"id":3,"add_reviewers":["a"],"agent":"main"}"#,
    ] {
        let body = format!(
            r#"{{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{{"name":"mr_update","arguments":{args}}}}}"#
        );
        let (_, out) = http(port, "POST", &[JSON, ("X-Uran-Agent", "reviewer")], body.as_bytes()).await;
        let v: Value = serde_json::from_str(&out).unwrap();
        assert!(
            v["error"].is_object() || v["result"]["isError"] == true,
            "{args}: {out}"
        );
    }
}

#[tokio::test]
async fn notifications_get_202() {
    let port = start(false).await;
    let (status, _) = http(
        port,
        "POST",
        &[JSON, ("X-Uran-Agent", "main")],
        br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    )
    .await;
    assert_eq!(status, 202);
}

#[tokio::test]
async fn entry_checks_cannot_be_bypassed() {
    let port = start(true).await;
    let ok = br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    assert_eq!(http(port, "POST", &[JSON, ("X-Uran-Agent", "main")], ok).await.0, 200);
    // agent header：缺少、格式錯誤 (路徑穿越、大寫、換行編碼)、重複
    for bad in [
        vec![JSON],
        vec![JSON, ("X-Uran-Agent", "../core")],
        vec![JSON, ("X-Uran-Agent", "Main")],
        vec![JSON, ("X-Uran-Agent", "main%0a")],
        vec![JSON, ("X-Uran-Agent", "")],
        vec![JSON, ("X-Uran-Agent", "main"), ("X-Uran-Agent", "other")],
        // session header：16 個小寫 hex；大寫、未展開的變數、換行編碼、重複都拒絕
        vec![JSON, ("X-Uran-Agent", "main"), ("X-Uran-Session", "0123456789ABCDEF")],
        vec![JSON, ("X-Uran-Agent", "main"), ("X-Uran-Session", "${URAN_SESSION}")],
        vec![JSON, ("X-Uran-Agent", "main"), ("X-Uran-Session", "0123456789abcde%0a")],
        vec![JSON, ("X-Uran-Agent", "main"), ("X-Uran-Session", "0123456789abcdef0")],
        vec![
            JSON,
            ("X-Uran-Agent", "main"),
            ("X-Uran-Session", "0123456789abcdef"),
            ("X-Uran-Session", "fedcba9876543210"),
        ],
    ] {
        assert_eq!(http(port, "POST", &bad, ok).await.0, 400, "{bad:?}");
    }
    // session header：正確的值或空字串可以 (空字串為沒有 session)
    for good in ["0123456789abcdef", ""] {
        assert_eq!(
            http(
                port,
                "POST",
                &[JSON, ("X-Uran-Agent", "main"), ("X-Uran-Session", good)],
                ok
            )
            .await
            .0,
            200,
            "{good:?}"
        );
    }
    // 轉送給 core 的 session 來自 header (tool 參數不能指定)
    let call = br#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_agents","arguments":{}}}"#;
    let (_, out) = http(
        port,
        "POST",
        &[JSON, ("X-Uran-Agent", "main"), ("X-Uran-Session", "0123456789abcdef")],
        call,
    )
    .await;
    let v: Value = serde_json::from_str(&out).unwrap();
    let text: Value = serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text["session"], "0123456789abcdef");
    // 瀏覽器來源
    assert_eq!(
        http(
            port,
            "POST",
            &[JSON, ("X-Uran-Agent", "main"), ("Origin", "http://evil.example")],
            ok
        )
        .await
        .0,
        403
    );
    // content-type
    for ct in ["text/plain", "application/jsonx", "application/x-www-form-urlencoded"] {
        assert_eq!(
            http(port, "POST", &[("Content-Type", ct), ("X-Uran-Agent", "main")], ok)
                .await
                .0,
            415,
            "{ct}"
        );
    }
    assert_eq!(
        http(
            port,
            "POST",
            &[
                ("Content-Type", "application/json; charset=utf-8"),
                ("X-Uran-Agent", "main")
            ],
            ok
        )
        .await
        .0,
        200
    );
    // body 上限
    let big = vec![b' '; MAX_BODY + 1];
    assert_eq!(http(port, "POST", &[JSON, ("X-Uran-Agent", "main")], &big).await.0, 413);
    // 沒有 SSE stream 與 session
    assert_eq!(http(port, "GET", &[("X-Uran-Agent", "main")], b"").await.0, 405);
    assert_eq!(http(port, "DELETE", &[("X-Uran-Agent", "main")], b"").await.0, 405);
}

/// hook 的用量：/hook 與 /mcp 相同的入口檢查 (agent、session、Origin、Content-Type)；格式不對回 400；core 斷線時 503
#[tokio::test]
async fn hook_events_are_forwarded_and_strict() {
    let port = start(true).await;
    let ok = br#"{"kind":"tool","tool":"Skill","skill":"pdf"}"#;
    let id = [JSON, ("X-Uran-Agent", "main"), ("X-Uran-Session", "0123456789abcdef")];
    assert_eq!(http_to(port, "/hook", "POST", &id, ok).await.0, 204);
    for bad in [
        vec![JSON],
        vec![JSON, ("X-Uran-Agent", "Main")],
        vec![JSON, ("X-Uran-Agent", "main"), ("X-Uran-Agent", "other")],
        vec![JSON, ("X-Uran-Agent", "main"), ("X-Uran-Session", "${URAN_SESSION}")],
        vec![("Content-Type", "text/plain"), ("X-Uran-Agent", "main")],
    ] {
        let status = http_to(port, "/hook", "POST", &bad, ok).await.0;
        assert!(matches!(status, 400 | 415), "{bad:?}: {status}");
    }
    assert_eq!(
        http_to(
            port,
            "/hook",
            "POST",
            &[JSON, ("X-Uran-Agent", "main"), ("Origin", "http://x")],
            ok
        )
        .await
        .0,
        403
    );
    for body in [
        &br#"{"kind":"tool","tool":"Bash","extra":1}"#[..],
        br#"{"kind":"tool"}"#,
        br#"{"kind":"turn","input_tokens":"5"}"#,
        br#"not json"#,
    ] {
        assert_eq!(http_to(port, "/hook", "POST", &id, body).await.0, 400);
    }
    assert_eq!(http_to(port, "/hook", "GET", &id, b"").await.0, 405);
    let port = start(false).await;
    assert_eq!(http_to(port, "/hook", "POST", &id, ok).await.0, 503);
}

/// statusLine 的配額：/hook/quota 與 /hook 相同的入口檢查；嚴格 schema；core 斷線時 503
#[tokio::test]
async fn quota_reports_are_forwarded_and_strict() {
    let port = start(true).await;
    let id = [JSON, ("X-Uran-Agent", "main"), ("X-Uran-Session", "0123456789abcdef")];
    let ok = br#"{"five_hour":{"used_percentage":42,"resets_at":1796700000}}"#;
    assert_eq!(http_to(port, "/hook/quota", "POST", &id, ok).await.0, 204);
    for body in [
        &br#"{}"#[..],
        br#"{"five_hour":{"used_percentage":420,"resets_at":1796700000}}"#,
        br#"{"five_hour":{"used_percentage":42,"resets_at":1796700000},"agent":"x"}"#,
        br#"not json"#,
    ] {
        assert_eq!(http_to(port, "/hook/quota", "POST", &id, body).await.0, 400, "{body:?}");
    }
    let origin = [JSON, ("X-Uran-Agent", "main"), ("Origin", "http://x")];
    assert_eq!(http_to(port, "/hook/quota", "POST", &origin, ok).await.0, 403);
    assert_eq!(http_to(port, "/hook/quota", "POST", &[JSON], ok).await.0, 400);
    let port = start(false).await;
    assert_eq!(http_to(port, "/hook/quota", "POST", &id, ok).await.0, 503);
}

/// 等著的訊息：/hook/inbox 與 /hook 相同的入口檢查，另外一定要有 session、body 固定；轉送連線的來源 (header 不能指定)
#[tokio::test]
async fn inbox_requests_carry_the_real_source() {
    let port = start(true).await;
    let id = [
        JSON,
        ("X-Uran-Agent", "inboxer"),
        ("X-Uran-Session", "0123456789abcdef"),
        ("X-Uran-Source", "10.231.0.11"),
    ];
    let (status, out) = http_to(port, "/hook/inbox", "POST", &id, b"{}").await;
    assert_eq!(status, 200, "{out}");
    assert!(
        serde_json::from_str::<Value>(&out).unwrap().get("text").is_some(),
        "{out}"
    );
    let seen = SEEN.lock().unwrap().clone();
    let mine: Vec<_> = seen.iter().filter(|(a, _, _)| a == "inboxer").collect();
    assert_eq!(mine.len(), 1);
    assert_eq!(
        (mine[0].1.as_str(), mine[0].2.as_str()),
        ("chat_inbox", Some("127.0.0.1"))
    );
    for body in [&b""[..], b"[]", br#"{"session":"fedcba9876543210"}"#, b"not json"] {
        assert_eq!(http_to(port, "/hook/inbox", "POST", &id, body).await.0, 400, "{body:?}");
    }
    let no_session = [JSON, ("X-Uran-Agent", "inboxer")];
    assert_eq!(http_to(port, "/hook/inbox", "POST", &no_session, b"{}").await.0, 400);
    let origin = [JSON, id[1], id[2], ("Origin", "http://x")];
    assert_eq!(http_to(port, "/hook/inbox", "POST", &origin, b"{}").await.0, 403);
    let port = start(false).await;
    assert_eq!(http_to(port, "/hook/inbox", "POST", &id, b"{}").await.0, 503);
}

/// 比對暫停中的 secret：入口檢查同 /hook，來源取自連線；段數、大小與欄位不對時不送到 core
#[tokio::test]
async fn mask_requests_are_strict_and_carry_the_real_source() {
    let port = start(true).await;
    let id = [JSON, ("X-Uran-Agent", "masker"), ("X-Uran-Source", "10.231.0.11")];
    let (status, out) = http_to(port, "/hook/mask", "POST", &id, br#"{"texts":["a b"]}"#).await;
    assert_eq!(status, 200, "{out}");
    assert!(serde_json::from_str::<Value>(&out).unwrap().get("spans").is_some());
    let many = json!({"texts": vec!["x"; 1001]}).to_string();
    for body in [
        "",
        "[]",
        "{}",
        r#"{"texts":[]}"#,
        r#"{"texts":[1]}"#,
        r#"{"texts":["x"],"environment":"web"}"#,
        &many,
    ] {
        let status = http_to(port, "/hook/mask", "POST", &id, body.as_bytes()).await.0;
        assert_eq!(status, 400, "{}", &body[..body.len().min(60)]);
    }
    let seen = SEEN.lock().unwrap().clone();
    let mine: Vec<_> = seen.iter().filter(|(a, _, _)| a == "masker").collect();
    assert_eq!(mine.len(), 1);
    assert_eq!(
        (mine[0].1.as_str(), mine[0].2.as_str()),
        ("mask_paused", Some("127.0.0.1"))
    );
    let ok = br#"{"texts":["a"]}"#;
    assert_eq!(http_to(port, "/hook/mask", "POST", &[JSON], ok).await.0, 400);
    let origin = [JSON, id[1], ("Origin", "http://x")];
    assert_eq!(http_to(port, "/hook/mask", "POST", &origin, ok).await.0, 403);
    assert_eq!(http_to(port, "/hook/mask", "GET", &id, b"").await.0, 405);
    let port = start(false).await;
    assert_eq!(http_to(port, "/hook/mask", "POST", &id, ok).await.0, 503);
}

/// 呼叫工具前的掃描：入口檢查同 /hook，來源取自連線；欄位不對時不送到 core，沒有明確的回答不當成放行
#[tokio::test]
async fn scan_requests_are_strict_and_never_pass_by_default() {
    let port = start(true).await;
    let id = [JSON, ("X-Uran-Agent", "scanner"), ("X-Uran-Source", "10.231.0.11")];
    let part = r#"{"tool":"commands","name":"Bash command","text":"x","line":1,"column":1,"derived":false}"#;
    let ask = |tool: &str| format!(r#"{{"tool":"{tool}","tool_use_id":"t1","parts":[{part}]}}"#);
    let post = |body: String| async move { http_to(port, "/hook/scan", "POST", &id, body.as_bytes()).await };
    let (status, out) = post(ask("Bash")).await;
    assert_eq!(status, 200, "{out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v, json!({"action": "block", "message": "why"}), "only these fields");
    // core 的回答沒有 action
    assert_eq!(post(ask("Broken")).await.0, 503);
    let ok = ask("Bash");
    for (a, b) in [
        (r#""derived":false"#, r#""derived":false,"agent":"other""#),
        (r#","derived":false"#, ""),
        (r#""line":1"#, r#""line":-1"#),
        (r#""text":"x""#, r#""text":["x"]"#),
        (r#"{"tool":"Bash","#, "{"),
        (part, ""),
        (r#""tool_use_id":"t1","#, ""),
        ("}]}", r#"}],"why":"x"}"#),
        (r#"{"tool":"Bash""#, r#"{"tool":"Bash","agent":"other""#),
    ] {
        assert!(ok.contains(a), "{a}");
        assert_eq!(post(ok.replacen(a, b, 1)).await.0, 400, "{b}");
    }
    assert_eq!(post(String::new()).await.0, 400);
    let own = r#"{"tool":"Bash","tool_use_id":"t1","parts":[],"why":"too long"}"#;
    assert_eq!(post(own.into()).await.0, 200);
    let seen = SEEN.lock().unwrap().clone();
    let mine: Vec<_> = seen.iter().filter(|(a, _, _)| a == "scanner").collect();
    assert_eq!(mine.len(), 3);
    assert_eq!(
        (mine[0].1.as_str(), mine[0].2.as_str()),
        ("tool_scan", Some("127.0.0.1"))
    );
    let ok = ok.as_bytes();
    assert_eq!(http_to(port, "/hook/scan", "POST", &[JSON], ok).await.0, 400);
    let origin = [JSON, id[1], ("Origin", "http://x")];
    assert_eq!(http_to(port, "/hook/scan", "POST", &origin, ok).await.0, 403);
    assert_eq!(http_to(port, "/hook/scan", "GET", &id, b"").await.0, 405);
    let port = start(false).await;
    assert_eq!(http_to(port, "/hook/scan", "POST", &id, ok).await.0, 503);
}

/// 工具結果的掃描：入口檢查同 /hook/scan；core 沒有明確的回答時 503，由 hook 決定
#[tokio::test]
async fn result_scans_are_strict_and_need_a_clear_answer() {
    let port = start(true).await;
    let id = [JSON, ("X-Uran-Agent", "reader"), ("X-Uran-Source", "10.231.0.11")];
    let ask = |tool: &str| {
        format!(
            r#"{{"tool":"{tool}","at":"/a","call":"c","replaceable":true,"parts":[{{"name":"Read","text":"x","line":1,"column":1}}]}}"#
        )
    };
    let post = |body: String| async move { http_to(port, "/hook/results", "POST", &id, body.as_bytes()).await };
    let (status, out) = post(ask("Read")).await;
    assert_eq!(status, 200, "{out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v, json!({"action": "block", "message": "why", "spans": [[[0, 1]]]}));
    assert_eq!(post(ask("Broken")).await.0, 503);
    let ok = ask("Read");
    for (a, b) in [
        (r#""at":"/a","#, ""),
        (r#""call":"c","#, ""),
        (r#""replaceable":true"#, r#""replaceable":1"#),
        (r#""line":1"#, r#""line":-1"#),
        (r#""column":1"#, r#""column":1,"agent":"other""#),
        (r#"{"tool":"Read""#, r#"{"tool":"Read","session":"other""#),
    ] {
        assert!(ok.contains(a), "{a}");
        assert_eq!(post(ok.replacen(a, b, 1)).await.0, 400, "{b}");
    }
    let seen = SEEN.lock().unwrap().clone();
    let mine: Vec<_> = seen.iter().filter(|(a, _, _)| a == "reader").collect();
    assert_eq!(mine.len(), 2);
    assert_eq!(
        (mine[0].1.as_str(), mine[0].2.as_str()),
        ("scan_results", Some("127.0.0.1"))
    );
    let ok = ok.as_bytes();
    assert_eq!(http_to(port, "/hook/results", "POST", &[JSON], ok).await.0, 400);
    let origin = [JSON, id[1], ("Origin", "http://x")];
    assert_eq!(http_to(port, "/hook/results", "POST", &origin, ok).await.0, 403);
    let port = start(false).await;
    assert_eq!(http_to(port, "/hook/results", "POST", &id, ok).await.0, 503);
}

/// 合併前的名稱 (core 的 op) 不能直接呼叫；合併的 tool 帶 core 的 op 名稱當選擇也不行
#[tokio::test]
async fn merged_tool_ops_are_not_callable_by_name() {
    let port = start(true).await;
    for (name, args) in [
        ("checklist_list", r#"{}"#),
        ("list_mrs", r#"{"project":"7"}"#),
        ("checklist", r#"{"action":"checklist_list"}"#),
        ("gitlab_list", r#"{"kind":"list_mrs","project":"7"}"#),
        ("gitlab_list", r#"{"kind":"issues","project":"7","reviewer":"bob"}"#),
    ] {
        let body = format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"{name}","arguments":{args}}}}}"#
        );
        let (status, out) = http(port, "POST", &[JSON, ("X-Uran-Agent", "reviewer")], body.as_bytes()).await;
        assert_eq!(status, 200);
        let v: Value = serde_json::from_str(&out).unwrap();
        assert!(
            v["error"].is_object() || v["result"]["isError"] == true,
            "{name} {args}: {out}"
        );
    }
}

/// Thread 的 tool：轉送 header 的 session 與連線的來源 (core 以兩者對到主對話的回合)；參數不能指定 session、主對話或來源
#[tokio::test]
async fn thread_tools_carry_the_header_session() {
    let port = start(true).await;
    let id = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let call = |args: String| async move {
        let body = format!(
            r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"message_thread","arguments":{args}}}}}"#
        );
        let h = [JSON, ("X-Uran-Agent", "lead"), ("X-Uran-Session", "0123456789abcdef")];
        http(port, "POST", &h, body.as_bytes()).await
    };
    let (status, out) = call(format!(r#"{{"thread_id":"{id}","text":"go"}}"#)).await;
    assert_eq!(status, 200);
    let v: Value = serde_json::from_str(&out).unwrap();
    let text: Value = serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        text,
        json!({"op": "message_thread", "agent": "lead", "args": {"thread_id": id, "text": "go"}, "session": "0123456789abcdef"})
    );
    for args in [
        format!(r#"{{"thread_id":"{id}","text":"go","session":"fedcba9876543210"}}"#),
        format!(r#"{{"thread_id":"{id}","text":"go","parent":"{id}"}}"#),
        format!(r#"{{"thread_id":"{id}","text":"go","source":"10.231.0.11"}}"#),
        format!(r#"{{"thread_id":"{}","text":"go"}}"#, id.to_uppercase()),
    ] {
        let (_, out) = call(args.clone()).await;
        assert!(
            out.contains(r#""isError":true"#) || out.contains("\"error\""),
            "{args}: {out}"
        );
    }
}

/// fetch_repo：只轉送 repo (agent 名稱來自 session header)；未知欄位、型別錯誤、空字串、過長的路徑都不轉送
#[tokio::test]
async fn fetch_repo_is_forwarded_strictly() {
    let port = start(true).await;
    assert_eq!(
        tool(port, "fetch_repo", r#"{"repo":"/workspace/reviewer/gitlab/app"}"#).await,
        Some(json!({"op": "fetch_repo", "agent": "reviewer", "args": {"repo": "/workspace/reviewer/gitlab/app"}}))
    );
    let long = format!(r#"{{"repo":"/{}"}}"#, "a".repeat(5000));
    for bad in [
        r#"{}"#,
        r#"{"repo":""}"#,
        r#"{"repo":1}"#,
        r#"{"repo":"/w","agent":"main"}"#,
        r#"{"repo":"/w","extra":true}"#,
        long.as_str(),
    ] {
        assert_eq!(tool(port, "fetch_repo", bad).await, None, "{bad}");
    }
}

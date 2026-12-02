//! 實際啟動 HTTP server 與假的 core，驗證 agent 端的入口檢查與轉送。
//! 繞過測試：缺少或偽造的 agent header、重複 header、Origin、錯誤的 content-type、超過 body 上限、GET。

use std::time::Duration;

use miranda::relay::{Relay, read_line};
use miranda::{MAX_BODY, MAX_LINE, server};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};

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
                // 回傳收到的內容，讓測試確認轉送的欄位
                let reply = json!({"id": req["id"], "ok": true, "result": {"op": req["op"], "agent": req["agent"], "args": req["args"]}});
                cw.write_all(format!("{reply}\n").as_bytes()).await.unwrap();
            }
        });
        while !relay.connected().await {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = tcp.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(tcp, server::router(relay)).await.unwrap() });
    port
}

/// 送出原始 HTTP 請求，回傳 (status, body)。
async fn http(port: u16, method: &str, headers: &[(&str, &str)], body: &[u8]) -> (u16, String) {
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut req = format!(
        "{method} /mcp HTTP/1.1\r\nHost: miranda\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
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

/// release_clone 只轉送 lease；多餘的欄位 (例如 agent) 拒絕
#[tokio::test]
async fn release_clone_is_forwarded_and_strict() {
    let port = start(true).await;
    let body = br#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"release_clone","arguments":{"lease":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}}"#;
    let (status, out) = http(port, "POST", &[JSON, ("X-Uran-Agent", "reviewer")], body).await;
    assert_eq!(status, 200);
    let v: Value = serde_json::from_str(&out).unwrap();
    let text: Value = serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        text,
        json!({"op": "release_clone", "agent": "reviewer", "args": {"lease": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}})
    );
    for args in [
        r#"{"lease":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","agent":"main"}"#,
        r#"{}"#,
        r#"{"lease":7}"#,
        r#"{"lease":"abc"}"#,
    ] {
        let body = format!(
            r#"{{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{{"name":"release_clone","arguments":{args}}}}}"#
        );
        let (_, out) = http(port, "POST", &[JSON, ("X-Uran-Agent", "reviewer")], body.as_bytes()).await;
        let v: Value = serde_json::from_str(&out).unwrap();
        assert!(
            v["error"].is_object() || v["result"]["isError"] == true,
            "{args}: {out}"
        );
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
    for args in [
        r#"{"id":3}"#,
        r#"{"id":3,"add_reviewers":["a&b"]}"#,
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
    ] {
        assert_eq!(http(port, "POST", &bad, ok).await.0, 400, "{bad:?}");
    }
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

//! `portia latest` 對 registry 回應的處理 (版本的選擇在 `src/latest.rs` 的測試)

use portia::latest::from;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

const BEFORE: &str = "2026-12-20T00:00:00Z";

async fn serve(resp: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET")).respond_with(resp).mount(&server).await;
    server
}

#[tokio::test]
async fn reads_the_newest_installable_version() {
    let doc = serde_json::json!({
        "dist-tags": {"latest": "2.1.10"},
        "versions": {"2.1.9": {"name": "x", "deprecated": false}, "2.1.10": {}},
        "time": {"2.1.9": "2026-12-18T10:00:00.000Z", "2.1.10": "2026-12-22T10:00:00.000Z"}
    });
    let server = serve(ResponseTemplate::new(200).set_body_json(doc)).await;
    assert_eq!(from(&server.uri(), BEFORE).await.unwrap(), "2.1.9");
    let sent = &server.received_requests().await.unwrap()[0];
    for h in ["authorization", "cookie", "npm-auth-type"] {
        assert!(!sent.headers.contains_key(h), "{h}");
    }
}

/// 繞過：redirect 不跟隨；錯誤的狀態碼、內容與過大的回應都失敗
#[tokio::test]
async fn unexpected_responses_are_errors() {
    let other = serve(ResponseTemplate::new(200)).await;
    let to_other = ResponseTemplate::new(302).insert_header("location", other.uri().as_str());
    for resp in [
        to_other,
        ResponseTemplate::new(404),
        ResponseTemplate::new(200).set_body_string("<html>"),
        ResponseTemplate::new(200).set_body_string("{}"),
        ResponseTemplate::new(200).set_body_bytes(vec![b' '; 32 * 1024 * 1024 + 1]),
    ] {
        let server = serve(resp).await;
        assert!(from(&server.uri(), BEFORE).await.is_err());
    }
    assert!(other.received_requests().await.unwrap().is_empty());
}

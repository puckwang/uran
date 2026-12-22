//! 端對端測試：wiremock 模擬上游，對實際啟動的 proxy 發請求。

mod common;

use common::Proxy;
use portia::AppState;
use portia::adapters::Kind;
use portia::audit::Audit;
use portia::config::Config;
use portia::policy::Decision;
use std::time::Duration;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(data))
}

#[tokio::test]
async fn healthz() {
    let p = Proxy::start("").await;
    let r = p.get("/healthz").await;
    assert_eq!(r.status(), 200);
    assert_eq!(r.text().await.unwrap(), "ok");
}

#[tokio::test]
async fn npm_metadata_is_rewritten_and_tarball_is_audited() {
    let up = MockServer::start().await;
    let doc = serde_json::json!({
        "name": "react",
        "versions": { "19.0.0": { "dist": { "tarball": format!("{}/react/-/react-19.0.0.tgz", up.uri()) } } }
    });
    Mock::given(method("GET"))
        .and(path("/react"))
        .respond_with(ResponseTemplate::new(200).set_body_json(doc))
        .mount(&up)
        .await;
    Mock::given(method("GET"))
        .and(path("/react/-/react-19.0.0.tgz"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(b"tarball".to_vec(), "application/octet-stream"))
        .mount(&up)
        .await;

    let mut p = Proxy::start(&format!("[npm]\nupstream = \"{}/\"", up.uri())).await;

    let body = p.get("/npm/react").await.text().await.unwrap();
    let expected = format!("{}/npm/react/-/react-19.0.0.tgz", p.base);
    assert!(body.contains(&expected), "{body}");
    let ev = p.event().await;
    assert_eq!(
        (ev.kind, ev.package.as_deref(), ev.reason),
        (Kind::Metadata, Some("react"), "record-mode")
    );
    assert_eq!(ev.ecosystem, Some("npm"));
    assert_eq!(ev.client_ip, "127.0.0.1");

    let tgz = p.get("/npm/react/-/react-19.0.0.tgz").await.bytes().await.unwrap();
    assert_eq!(&tgz[..], b"tarball");
    let ev = p.event().await;
    assert_eq!(ev.kind, Kind::Download);
    assert_eq!(ev.version.as_deref(), Some("19.0.0"));
    assert_eq!(ev.bytes, 7);
    assert_eq!(ev.sha256, Some(sha256_hex(b"tarball")));
    assert!(ev.complete);
}

/// restore_tarball_urls：metadata 的網址保留上游 (lock 的 resolved 不指向 Portia)；白名單、稽核與 redirect 的改寫不變
#[tokio::test]
async fn npm_restore_tarball_urls_keeps_metadata_but_not_redirects() {
    let up = MockServer::start().await;
    let tarball = format!("{}/react/-/react-19.0.0.tgz", up.uri());
    Mock::given(method("GET"))
        .and(path("/react"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            serde_json::json!({"name": "react", "versions": {"19.0.0": {"dist": {"tarball": tarball}}}}),
        ))
        .mount(&up)
        .await;
    // 繞過：redirect 到上游的網址仍要改寫回 Portia (不能讓客戶端直連)
    Mock::given(method("GET"))
        .and(path("/react/-/react-19.0.0.tgz"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", format!("{}/cdn/react.tgz", up.uri())))
        .mount(&up)
        .await;
    Mock::given(method("GET"))
        .and(path("/evil/-/evil-1.0.0.tgz"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "https://attacker.example/x.tgz"))
        .mount(&up)
        .await;
    let mut p = Proxy::start(&format!(
        "[npm]\nupstream = \"{}/\"\nrestore_tarball_urls = true\nmode = \"enforce\"\nallow = [\"react\", \"evil\"]",
        up.uri()
    ))
    .await;
    let body = p.get("/npm/react").await.text().await.unwrap();
    assert!(body.contains(&tarball), "{body}");
    assert!(!body.contains(&p.base), "{body}");
    assert_eq!(p.event().await.reason, "allowlisted");
    let no_redirect = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let r = no_redirect
        .get(format!("{}/npm/react/-/react-19.0.0.tgz", p.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 302);
    let loc = r.headers()["location"].to_str().unwrap().to_string();
    assert!(loc.starts_with(&format!("{}/npm/", p.base)), "{loc}");
    p.event().await;
    let r = no_redirect
        .get(format!("{}/npm/evil/-/evil-1.0.0.tgz", p.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 502);
    assert_eq!(p.event().await.reason, "redirect-outside-proxy");
    // 白名單照常
    assert_eq!(p.get("/npm/lodash").await.status(), 403);
    assert_eq!(p.event().await.reason, "not-allowlisted");
}

#[tokio::test]
async fn npm_scoped_package_keeps_encoding() {
    let up = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&up)
        .await;
    let mut p = Proxy::start(&format!("[npm]\nupstream = \"{}/\"", up.uri())).await;

    assert_eq!(p.get("/npm/@types%2fnode").await.status(), 200);
    let ev = p.event().await;
    assert_eq!(ev.package.as_deref(), Some("@types/node"));
    assert!(ev.upstream.unwrap().ends_with("/@types%2fnode"));
}

#[tokio::test]
async fn enforce_mode_blocks_unlisted_packages() {
    let up = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&up)
        .await;
    let mut p = Proxy::start(&format!(
        "[npm]\nupstream = \"{}/\"\nmode = \"enforce\"\nallow = [\"lod*\", \"@company/*\"]",
        up.uri()
    ))
    .await;

    assert_eq!(p.get("/npm/react").await.status(), 403);
    let ev = p.event().await;
    assert_eq!(
        (ev.decision, ev.reason, ev.status),
        (Decision::Deny, "not-allowlisted", 403)
    );
    assert_eq!(ev.upstream_status, None);

    assert_eq!(p.get("/npm/lodash").await.status(), 200);
    assert_eq!(p.event().await.reason, "allowlisted");

    assert_eq!(p.get("/npm/@company%2fui").await.status(), 200);
    assert_eq!(p.event().await.reason, "allowlisted");

    // 非套件請求不受白名單影響
    assert_eq!(p.get("/npm/-/ping").await.status(), 200);
    assert_eq!(p.event().await.reason, "not-package-scoped");
}

#[tokio::test]
async fn clients_use_their_own_allowlist_by_source_ip() {
    let up = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&up)
        .await;
    let base = format!(
        "[server]\ntrust_forwarded = true\n[npm]\nupstream = \"{}/\"\nmode = \"enforce\"\nallow = [\"lodash\", \"react\"]\n",
        up.uri()
    );
    // 測試的連線來自 127.0.0.1：符合 client "web" → 只用它的白名單 (取代全域的 allow)
    let mut p = Proxy::start(&format!(
        "{base}[[clients]]\nname = \"web\"\nips = [\"127.0.0.1\"]\nnpm = [\"left-pad\"]\n"
    ))
    .await;
    assert_eq!(p.get("/npm/left-pad").await.status(), 200);
    let ev = p.event().await;
    assert_eq!((ev.reason, ev.client_name.as_deref()), ("allowlisted", Some("web")));
    for path in ["/npm/react", "/npm/LEFT-PAD-x", "/npm/left-pad%2f..%2freact"] {
        assert_eq!(p.get(path).await.status(), 403, "{path}");
        let ev = p.event().await;
        assert_eq!(
            (ev.decision, ev.client_name.as_deref()),
            (Decision::Deny, Some("web")),
            "{path}"
        );
    }
    // 繞過：X-Forwarded-For 冒用別的位址不改變 client 的對應 (只看 TCP 來源)
    let r = p
        .http
        .get(format!("{}/npm/react", p.base))
        .header("x-forwarded-for", "10.231.0.99")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    assert_eq!(p.event().await.client_name.as_deref(), Some("web"));

    // 其他位址的 client 不影響本機：用全域的 allow
    let mut p = Proxy::start(&format!(
        "{base}[[clients]]\nname = \"web\"\nips = [\"10.231.0.11\"]\nnpm = [\"left-pad\"]\n"
    ))
    .await;
    assert_eq!(p.get("/npm/react").await.status(), 200);
    let ev = p.event().await;
    assert_eq!((ev.reason, ev.client_name), ("allowlisted", None));
    let r = p
        .http
        .get(format!("{}/npm/left-pad", p.base))
        .header("x-forwarded-for", "10.231.0.11")
        .send()
        .await
        .unwrap();
    assert_eq!(
        r.status(),
        403,
        "a forged header does not borrow another client's allowlist"
    );
    assert_eq!(p.event().await.client_name, None);
}

#[tokio::test]
async fn learn_mode_records_until_it_expires() {
    let up = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&up)
        .await;
    let now = portia::policy::now_unix();
    let cfg = |until: u64| {
        format!(
            "[learn]\nuntil_unix = {until}\n[npm]\nupstream = \"{}/\"\nmode = \"enforce\"\nallow = [\"lodash\"]\n[pypi]\nupstream = \"{}/simple/\"\nhosts = [\"{}\"]\nmode = \"enforce\"",
            up.uri(),
            up.uri(),
            up.uri()
        )
    };
    // 學習中：不在白名單的套件放行並標記 learn-mode
    let mut p = Proxy::start(&cfg(now + 600)).await;
    assert_eq!(p.get("/npm/react").await.status(), 200);
    assert_eq!(p.event().await.reason, "learn-mode");
    assert_eq!(p.get("/npm/lodash").await.status(), 200);
    assert_eq!(p.event().await.reason, "allowlisted");
    // 學習中仍拒絕無法辨識的請求 (不可藉學習模式繞過 hosts 與套件歸屬)
    let path = format!("/pypi/~/{}/not-a-package", up.uri().trim_start_matches("http://"));
    assert_eq!(p.get(&path).await.status(), 403);
    assert_eq!(p.event().await.reason, "unattributed-request");
    // 已到期：恢復阻擋 (不需要外部程序切回)
    let mut p = Proxy::start(&cfg(now.saturating_sub(1))).await;
    assert_eq!(p.get("/npm/react").await.status(), 403);
    assert_eq!(p.event().await.reason, "not-allowlisted");
}

#[tokio::test]
async fn rejects_writes_and_unknown_routes() {
    let mut p = Proxy::start("").await;

    let r = p.http.put(format!("{}/npm/react", p.base)).send().await.unwrap();
    assert_eq!(r.status(), 405);
    assert_eq!(p.event().await.reason, "method-not-allowed");

    assert_eq!(p.get("/maven/foo").await.status(), 404);
    assert_eq!(p.event().await.reason, "unknown-ecosystem");

    assert_eq!(p.get("/pypi/~/evil.example.com/x.whl").await.status(), 404);
    assert_eq!(p.event().await.reason, "no-upstream-route");
}

#[tokio::test]
async fn nuget_service_index_and_package_download() {
    let up = MockServer::start().await;
    let index = serde_json::json!({
        "version": "3.0.0",
        "resources": [{ "@id": format!("{}/v3-flatcontainer/", up.uri()), "@type": "PackageBaseAddress/3.0.0" }]
    });
    Mock::given(method("GET"))
        .and(path("/v3/index.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(index))
        .mount(&up)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/v3-flatcontainer/newtonsoft.json/13.0.1/newtonsoft.json.13.0.1.nupkg",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_raw(b"nupkg".to_vec(), "application/octet-stream"))
        .mount(&up)
        .await;

    // 模擬 nuget.org 的結構：resource 不在 service index 目錄下，需明確允許整個主機
    let mut p = Proxy::start(&format!(
        "[nuget]\nupstream = \"{0}/v3/index.json\"\nhosts = [\"{0}\"]",
        up.uri()
    ))
    .await;
    let key = up.uri().trim_start_matches("http://").to_string();

    let body = p.get("/nuget/v3/index.json").await.text().await.unwrap();
    let flat = format!("{}/nuget/~/{key}/v3-flatcontainer/", p.base);
    assert!(body.contains(&flat), "{body}");
    assert_eq!(p.event().await.kind, Kind::Other);

    let path = format!("/nuget/~/{key}/v3-flatcontainer/newtonsoft.json/13.0.1/newtonsoft.json.13.0.1.nupkg");
    assert_eq!(p.get(&path).await.bytes().await.unwrap().as_ref(), b"nupkg");
    let ev = p.event().await;
    assert_eq!(ev.kind, Kind::Download);
    assert_eq!(ev.package.as_deref(), Some("newtonsoft.json"));
    assert_eq!(ev.version.as_deref(), Some("13.0.1"));
}

#[tokio::test]
async fn pypi_simple_page_redirect_and_file() {
    let up = MockServer::start().await;
    let html = format!(
        "<a href=\"{}/packages/ab/cd/Django-5.0-py3-none-any.whl#sha256=00\">Django-5.0-py3-none-any.whl</a>",
        up.uri()
    );
    Mock::given(method("GET"))
        .and(path("/simple/Django/"))
        .respond_with(ResponseTemplate::new(301).insert_header("Location", "/simple/django/"))
        .mount(&up)
        .await;
    Mock::given(method("GET"))
        .and(path("/simple/django/"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(html, "text/html"))
        .mount(&up)
        .await;
    Mock::given(method("GET"))
        .and(path("/packages/ab/cd/Django-5.0-py3-none-any.whl"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(b"wheel".to_vec(), "application/octet-stream"))
        .mount(&up)
        .await;

    let mut p = Proxy::start(&format!(
        "[pypi]\nupstream = \"{0}/simple/\"\nhosts = [\"{0}\"]\nmode = \"enforce\"\nallow = [\"django\"]",
        up.uri()
    ))
    .await;
    let key = up.uri().trim_start_matches("http://").to_string();

    let no_redirect = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let r = no_redirect
        .get(format!("{}/pypi/simple/Django/", p.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 301);
    assert_eq!(
        r.headers()["location"],
        format!("{}/pypi/simple/django/", p.base).as_str()
    );
    let ev = p.event().await;
    assert_eq!((ev.package.as_deref(), ev.reason), (Some("django"), "allowlisted"));

    let body = p.get("/pypi/simple/django/").await.text().await.unwrap();
    assert!(
        body.contains(&format!(
            "{}/pypi/~/{key}/packages/ab/cd/Django-5.0-py3-none-any.whl#sha256=00",
            p.base
        )),
        "{body}"
    );
    p.event().await;

    let file = format!("/pypi/~/{key}/packages/ab/cd/Django-5.0-py3-none-any.whl");
    assert_eq!(p.get(&file).await.bytes().await.unwrap().as_ref(), b"wheel");
    let ev = p.event().await;
    assert_eq!(
        (ev.kind, ev.package.as_deref(), ev.version.as_deref()),
        (Kind::Download, Some("django"), Some("5.0"))
    );
}

/// 回 200 空 JSON 的上游
async fn any_ok() -> MockServer {
    let up = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&up)
        .await;
    up
}

/// GitLab 的 npm registry：tarball 的檔名帶 scope。metadata 改寫後的網址在 enforce 下可下載並記錄；scope 不同時拒絕
#[tokio::test]
async fn enforce_serves_tarballs_with_the_scope_in_the_file_name() {
    let up = MockServer::start().await;
    let tarball = format!("{}/@corp/ui/-/@corp/ui-1.0.0.tgz", up.uri());
    Mock::given(method("GET"))
        .and(path("/@corp%2fui"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            serde_json::json!({"name": "@corp/ui", "versions": {"1.0.0": {"dist": {"tarball": tarball}}}}),
        ))
        .mount(&up)
        .await;
    Mock::given(method("GET"))
        .and(path("/@corp/ui/-/@corp/ui-1.0.0.tgz"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(b"tarball".to_vec(), "application/octet-stream"))
        .expect(1)
        .mount(&up)
        .await;
    let mut p = Proxy::start(&format!(
        "[npm]\nupstream = \"{}/\"\nmode = \"enforce\"\nallow = [\"@corp/ui\"]",
        up.uri()
    ))
    .await;
    let body = p.get("/npm/@corp%2fui").await.text().await.unwrap();
    let rewritten = "/npm/@corp/ui/-/@corp/ui-1.0.0.tgz";
    assert!(body.contains(&format!("{}{rewritten}", p.base)), "{body}");
    p.event().await;
    assert_eq!(p.get(rewritten).await.bytes().await.unwrap(), &b"tarball"[..]);
    let ev = p.event().await;
    assert_eq!((ev.kind, ev.reason), (Kind::Download, "allowlisted"));
    assert_eq!(
        (ev.package.as_deref(), ev.version.as_deref()),
        (Some("@corp/ui"), Some("1.0.0"))
    );
    for bad in [
        "/npm/@corp/ui/-/@evil/ui-1.0.0.tgz",
        "/npm/@evil/ui/-/@corp/ui-1.0.0.tgz",
    ] {
        assert_eq!(p.get(bad).await.status(), 403, "{bad}");
        assert_eq!(p.event().await.decision, Decision::Deny, "{bad}");
    }
}

#[tokio::test]
async fn enforce_requires_public_url() {
    let cfg = Config::parse("[npm]\nmode = \"enforce\"").unwrap();
    let err = AppState::new(&cfg, Audit::channel().0).err().expect("must fail");
    assert!(err.contains("public_url"), "{err}");
}

#[tokio::test]
async fn enforce_blocks_unattributed_host_requests() {
    let up = any_ok().await;
    let mut p = Proxy::start(&format!(
        "[pypi]\nupstream = \"{0}/simple/\"\nhosts = [\"{0}\"]\nmode = \"enforce\"\nallow = [\"*\"]",
        up.uri()
    ))
    .await;
    let key = up.uri().trim_start_matches("http://").to_string();

    assert_eq!(
        p.get(&format!("/pypi/~/{key}/packages/ab/payload.exe")).await.status(),
        403
    );
    let ev = p.event().await;
    assert_eq!((ev.decision, ev.reason), (Decision::Deny, "unattributed-request"));
}

#[tokio::test]
async fn enforce_allows_nuget_index_documents_on_hosts() {
    let up = any_ok().await;
    let mut p = Proxy::start(&format!(
        "[nuget]\nupstream = \"{}/v3/index.json\"\nmode = \"enforce\"",
        up.uri()
    ))
    .await;
    let key = up.uri().trim_start_matches("http://").to_string();

    let r = p.get(&format!("/nuget/~/{key}/v3/vulnerabilities/index.json")).await;
    assert_eq!(r.status(), 200);
    assert_eq!(p.event().await.reason, "not-package-scoped");
}

#[tokio::test]
async fn npm_names_are_case_sensitive() {
    let up = any_ok().await;
    let mut p = Proxy::start(&format!(
        "[npm]\nupstream = \"{}/\"\nmode = \"enforce\"\nallow = [\"jsonstream\"]",
        up.uri()
    ))
    .await;

    assert_eq!(p.get("/npm/JSONStream").await.status(), 403);
    assert_eq!(p.event().await.package.as_deref(), Some("JSONStream"));
    assert_eq!(p.get("/npm/jsonstream").await.status(), 200);
    p.event().await;
}

#[tokio::test]
async fn forwarded_for_uses_last_hop() {
    let up = any_ok().await;
    let mut p = Proxy::start(&format!(
        "[server]\ntrust_forwarded = true\n[npm]\nupstream = \"{}/\"",
        up.uri()
    ))
    .await;

    p.http
        .get(format!("{}/npm/react", p.base))
        .header("x-forwarded-for", "1.1.1.1, 2.2.2.2")
        .send()
        .await
        .unwrap();
    assert_eq!(p.event().await.client_ip, "2.2.2.2");
}

#[tokio::test]
async fn enforce_blocks_ambiguous_npm_names() {
    let up = any_ok().await;
    let mut p = Proxy::start(&format!(
        "[npm]\nupstream = \"{}/\"\nmode = \"enforce\"\nallow = [\"lodash*\"]",
        up.uri()
    ))
    .await;

    assert_eq!(p.get("/npm/lodash%2f..%2f..%2fevil").await.status(), 403);
    let ev = p.event().await;
    assert_eq!((ev.decision, ev.reason), (Decision::Deny, "unattributed-request"));
}

#[tokio::test]
async fn redirect_outside_proxy_is_rejected() {
    let up = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/react"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", "https://elsewhere.example.com/react"))
        .mount(&up)
        .await;
    let mut p = Proxy::start(&format!("[npm]\nupstream = \"{}/\"", up.uri())).await;

    let no_redirect = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let r = no_redirect.get(format!("{}/npm/react", p.base)).send().await.unwrap();
    assert_eq!(r.status(), 502);
    assert_eq!(p.event().await.reason, "redirect-outside-proxy");
}

#[tokio::test]
async fn record_mode_flags_unattributed_requests() {
    let up = any_ok().await;
    let mut p = Proxy::start(&format!(
        "[pypi]\nupstream = \"{0}/simple/\"\nhosts = [\"{0}\"]",
        up.uri()
    ))
    .await;
    let key = up.uri().trim_start_matches("http://").to_string();

    assert_eq!(
        p.get(&format!("/pypi/~/{key}/packages/ab/payload.exe")).await.status(),
        200
    );
    let ev = p.event().await;
    assert_eq!((ev.decision, ev.reason), (Decision::Allow, "unattributed-request"));
}

#[tokio::test]
async fn download_query_is_not_forwarded() {
    let up = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/react/-/react-19.0.0.tgz"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(b"tgz".to_vec(), "application/octet-stream"))
        .mount(&up)
        .await;
    let mut p = Proxy::start(&format!("[npm]\nupstream = \"{}/\"", up.uri())).await;

    p.get("/npm/react/-/react-19.0.0.tgz?versionId=old")
        .await
        .bytes()
        .await
        .unwrap();
    let ev = p.event().await;
    assert!(!ev.upstream.unwrap().contains('?'));
    let received = up.received_requests().await.unwrap();
    assert_eq!(received[0].url.query(), None);
}

#[tokio::test]
async fn hosts_are_limited_to_path_prefix() {
    let up = any_ok().await;
    let mut p = Proxy::start(&format!(
        "[pypi]\nupstream = \"{0}/simple/\"\nhosts = [\"{0}/packages/\"]",
        up.uri()
    ))
    .await;
    let key = up.uri().trim_start_matches("http://").to_string();

    assert_eq!(
        p.get(&format!("/pypi/~/{key}/raw/Django-5.0-py3-none-any.whl"))
            .await
            .status(),
        404
    );
    assert_eq!(p.event().await.reason, "no-upstream-route");
    assert_eq!(
        p.get(&format!("/pypi/~/{key}/packages/Django-5.0-py3-none-any.whl"))
            .await
            .status(),
        200
    );
    p.event().await;
}

#[tokio::test]
async fn downloads_are_never_rewritten() {
    let up = MockServer::start().await;
    let body = format!("{}/react", up.uri());
    Mock::given(method("GET"))
        .and(path("/react/-/react-19.0.0.tgz"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(body.clone(), "application/json"))
        .mount(&up)
        .await;
    let mut p = Proxy::start(&format!("[npm]\nupstream = \"{}/\"", up.uri())).await;

    let got = p.get("/npm/react/-/react-19.0.0.tgz").await.text().await.unwrap();
    assert_eq!(got, body);
    assert_eq!(p.event().await.sha256, Some(sha256_hex(body.as_bytes())));
}

#[tokio::test]
async fn nuget_index_rejects_encoded_slash_outside_prefix() {
    let up = any_ok().await;
    let mut p = Proxy::start(&format!(
        "[nuget]\nupstream = \"{}/repository/nuget/v3/index.json\"\nmode = \"enforce\"",
        up.uri()
    ))
    .await;
    let key = up.uri().trim_start_matches("http://").to_string();

    let r = p
        .get(&format!(
            "/nuget/~/{key}/repository/nuget/v3/..%2f..%2fnpm-private%2fsecret.json"
        ))
        .await;
    assert_eq!(r.status(), 403);
    assert_eq!(p.event().await.reason, "unattributed-request");
}

#[tokio::test]
async fn pypi_relative_file_links_go_through_proxy() {
    let up = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repository/pypi/simple/foo/"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            "<a href=\"../../packages/foo/1.0/foo-1.0.tar.gz#sha256=00\">foo-1.0.tar.gz</a>",
            "text/html",
        ))
        .mount(&up)
        .await;
    Mock::given(method("GET"))
        .and(path("/repository/pypi/packages/foo/1.0/foo-1.0.tar.gz"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(b"sdist".to_vec(), "application/octet-stream"))
        .mount(&up)
        .await;
    let mut p = Proxy::start(&format!(
        "[pypi]\nupstream = \"{}/repository/pypi/simple/\"\nmode = \"enforce\"\nallow = [\"foo\"]",
        up.uri()
    ))
    .await;

    // 客戶端以 /pypi/simple/foo/ 解析相對連結
    let page = format!("{}/pypi/simple/foo/", p.base);
    let body = p.get("/pypi/simple/foo/").await.text().await.unwrap();
    let href = body.split('"').nth(1).unwrap();
    let file = url::Url::parse(&page).unwrap().join(href).unwrap();
    p.event().await;

    let r = p.http.get(file).send().await.unwrap();
    assert_eq!(r.bytes().await.unwrap().as_ref(), b"sdist");
    let ev = p.event().await;
    assert_eq!(
        (ev.kind, ev.package.as_deref(), ev.reason),
        (Kind::Download, Some("foo"), "allowlisted")
    );

    // 不在白名單的套件檔仍被擋
    assert_eq!(p.get("/pypi/packages/bar/1.0/bar-1.0.tar.gz").await.status(), 403);
    assert_eq!(p.event().await.reason, "not-allowlisted");
}

#[tokio::test]
async fn enforce_rejects_requests_when_audit_fails() {
    let up = any_ok().await;
    let mut p = Proxy::start(&format!(
        "[npm]\nupstream = \"{0}/\"\nmode = \"enforce\"\nallow = [\"react\"]\n[pypi]\nupstream = \"{0}/simple/\"",
        up.uri()
    ))
    .await;
    // 關閉接收端，之後的紀錄都寫不進去
    p.events.close();

    assert_eq!(p.get("/npm/react").await.status(), 200);
    assert_eq!(p.get("/npm/react").await.status(), 503);
    // record 模式照常放行
    assert_eq!(p.get("/pypi/simple/django/").await.status(), 200);
}

#[tokio::test]
async fn enforce_rejects_non_utf8_metadata() {
    let up = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(vec![0xff, 0xfe, b'x'], "text/html"))
        .mount(&up)
        .await;
    let toml = |mode: &str| {
        format!(
            "[pypi]\nupstream = \"{}/simple/\"\nmode = \"{mode}\"\nallow = [\"django\"]",
            up.uri()
        )
    };

    let mut p = Proxy::start(&toml("enforce")).await;
    assert_eq!(p.get("/pypi/simple/django/").await.status(), 502);
    assert_eq!(p.event().await.reason, "metadata-not-utf8");

    let mut p = Proxy::start(&toml("record")).await;
    assert_eq!(p.get("/pypi/simple/django/").await.status(), 200);
    p.event().await;
}

#[tokio::test]
async fn empty_forwarded_for_falls_back_to_peer() {
    let up = any_ok().await;
    let mut p = Proxy::start(&format!(
        "[server]\ntrust_forwarded = true\n[npm]\nupstream = \"{}/\"",
        up.uri()
    ))
    .await;

    p.http
        .get(format!("{}/npm/react", p.base))
        .header("x-forwarded-for", "1.1.1.1,")
        .send()
        .await
        .unwrap();
    assert_eq!(p.event().await.client_ip, "127.0.0.1");
}

/// 繞過：不等回應就斷線 (上游已收到請求) 仍留下紀錄，不能藉此查詢上游而不留痕跡
#[tokio::test]
async fn requests_abandoned_before_the_response_are_audited() {
    let up = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({}))
                .set_delay(std::time::Duration::from_secs(30)),
        )
        .mount(&up)
        .await;
    let single = format!("[npm]\nupstream = \"{0}/\"\nhosts = [\"{0}/\"]", up.uri());
    let ordered = format!(
        "[[npm.upstreams]]\nname = \"corp\"\nurl = \"{0}/\"\nallow_http = true\n[[npm.upstreams]]\nname = \"pub\"\nurl = \"{0}/\"\nallow_http = true",
        up.uri()
    );
    for (config, path, package) in [
        (&single, "/npm/-/v1/search?text=EXFIL", None),
        (&single, "/npm/react", Some("react")),
        (&single, "/npm/react/-/react-19.0.0.tgz", Some("react")),
        (&ordered, "/npm/react", Some("react")),
        // 還在查擁有者時斷線
        (&ordered, "/npm/react/-/react-19.0.0.tgz", Some("react")),
    ] {
        let mut p = Proxy::start(config).await;
        let before = up.received_requests().await.unwrap().len();
        let url = format!("{}{path}", p.base);
        let request = tokio::spawn(p.http.get(url).send());
        for _ in 0..100 {
            if up.received_requests().await.unwrap().len() > before {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(
            up.received_requests().await.unwrap().len() > before,
            "{path}: reached the upstream"
        );
        request.abort();
        let _ = request.await;
        p.http = reqwest::Client::new();
        let ev = p.event().await;
        assert_eq!(ev.path, path);
        assert_eq!(ev.package.as_deref(), package, "{path}");
        assert_eq!((ev.reason, ev.status, ev.complete), ("client-disconnected", 0, false));
        assert!(p.events.try_recv().is_err(), "{path}: only one record");
    }
}

/// 上游把 .tgz 標成 `Content-Encoding: gzip`：內容與 sha256 仍是上游的檔案，不解壓
#[tokio::test]
async fn packages_labelled_gzip_are_not_decompressed() {
    // `printf x | gzip -n`
    let tgz: Vec<u8> = vec![
        0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3, 0xab, 0, 0, 0x83, 0x16, 0xdc, 0x8c, 1, 0, 0, 0,
    ];
    let up = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-encoding", "gzip")
                .set_body_raw(tgz.clone(), "application/octet-stream"),
        )
        .mount(&up)
        .await;
    let single = format!("[npm]\nupstream = \"{}/\"", up.uri());
    let several = format!(
        "[[npm.upstreams]]\nname = \"corp\"\nurl = \"{}/\"\nallow_http = true",
        up.uri()
    );
    for toml in [single, several] {
        let mut p = Proxy::start(&toml).await;
        let got = p.get("/npm/left-pad/-/left-pad-1.0.0.tgz").await.bytes().await.unwrap();
        assert_eq!(got, tgz, "{toml}");
        let ev = p.event().await;
        assert_eq!(ev.sha256, Some(sha256_hex(&tgz)));
        assert!(ev.complete);
    }
}

/// 不讀回應的客戶端一直佔著 metadata 的名額 (內容仍在記憶體)，斷線才歸還
#[tokio::test]
async fn unread_metadata_keeps_its_slot() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let up = MockServer::start().await;
    let big = format!("\"{}\"", "x".repeat(8 << 20));
    for (name, body) in [("/big", big.as_str()), ("/small", "{}")] {
        Mock::given(path(name))
            .respond_with(ResponseTemplate::new(200).set_body_raw(body, "application/json"))
            .mount(&up)
            .await;
    }
    let p = Proxy::start(&format!("[npm]\nupstream = \"{}/\"", up.uri())).await;
    let addr: std::net::SocketAddr = p.base.strip_prefix("http://").unwrap().parse().unwrap();
    let mut held = Vec::new();
    // 同一來源對同一上游的份 (24)
    for _ in 0..24 {
        let sock = tokio::net::TcpSocket::new_v4().unwrap();
        sock.set_recv_buffer_size(4096).unwrap();
        let mut s = sock.connect(addr).await.unwrap();
        s.write_all(b"GET /npm/big HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
        // 回應已開始送，之後不再讀
        s.read_exact(&mut [0u8; 15]).await.unwrap();
        held.push(s);
    }
    let small = p.get("/npm/small");
    tokio::pin!(small);
    assert!(
        tokio::time::timeout(Duration::from_millis(700), &mut small)
            .await
            .is_err(),
        "the slots were released while the bodies are still in memory"
    );
    // 排隊的請求還沒送到上游：不會收到 header 後閒置到逾時
    let sent = up.received_requests().await.unwrap();
    assert_eq!(sent.iter().filter(|r| r.url.path() == "/small").count(), 0);
    held.clear();
    let r = tokio::time::timeout(Duration::from_secs(5), small)
        .await
        .expect("slots are returned");
    assert_eq!(r.status(), 200);
}

/// 只回 `body` 的 HTTPS 上游，提供 `alpn` 的協定；回傳網址與 CA 檔 (在自己的暫存目錄)
async fn tls_upstream(alpn: &[&str], body: bytes::Bytes) -> (String, std::path::PathBuf) {
    use portia::conn::{Limits, Listener, Peer};
    use portia::tls::{TlsListener, server_config};
    let dir = std::env::temp_dir().join(format!("portia-alpn-{}-{}", std::process::id(), alpn.len()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("cnf"), "[req]\ndistinguished_name = dn\n[dn]\n").unwrap();
    let openssl = |name: &str, extra: &[&str]| {
        let (key, crt, subject) = (format!("{name}.key"), format!("{name}.crt"), format!("/CN={name}"));
        let out = std::process::Command::new("openssl")
            .args(["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256"])
            .args(["-nodes", "-days", "30", "-config", "cnf", "-subj", &subject])
            .args(["-keyout", &key, "-out", &crt])
            .args(extra)
            .current_dir(&dir)
            .output()
            .expect("openssl");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    };
    openssl("ca", &["-addext", "basicConstraints=critical,CA:TRUE"]);
    let leaf = ["-addext", "basicConstraints=critical,CA:FALSE", "-addext"];
    openssl(
        "leaf",
        &[
            &leaf[..],
            &["subjectAltName=IP:127.0.0.1", "-CA", "ca.crt", "-CAkey", "ca.key"],
        ]
        .concat(),
    );
    let mut tls = (*server_config(&dir.join("leaf.crt"), &dir.join("leaf.key")).unwrap()).clone();
    tls.alpn_protocols = alpn.iter().map(|p| p.as_bytes().to_vec()).collect();
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://{}/", tcp.local_addr().unwrap());
    let listener = TlsListener::new(Listener::new(tcp, Limits::default()), tls.into()).unwrap();
    let app = axum::Router::new().fallback(move || async move { body });
    tokio::spawn(async move {
        axum::serve(listener, app.into_make_service_with_connect_info::<Peer>())
            .await
            .unwrap();
    });
    (url, dir.join("ca.crt"))
}

/// 不讀內容的下載不影響其他人對同一個上游的下載：上游同時支援 HTTP/2 時也各用一條連線
#[tokio::test]
async fn unread_downloads_do_not_stall_others() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    // 大於 HTTP/2 每個 stream 的 window (2 MB)；三個就超過連線的 window (5 MB)
    const LEN: usize = 32 << 20;
    let body = bytes::Bytes::from(vec![7u8; LEN]);
    for alpn in [&["h2", "http/1.1"][..], &["http/1.1"]] {
        let (url, ca) = tls_upstream(alpn, body.clone()).await;
        let p = Proxy::start(&format!(
            "[[npm.upstreams]]\nname = \"corp\"\nurl = \"{url}\"\nca_file = {:?}",
            ca.display().to_string()
        ))
        .await;
        let addr: std::net::SocketAddr = p.base.strip_prefix("http://").unwrap().parse().unwrap();
        let mut held = Vec::new();
        for i in 0..4 {
            let sock = tokio::net::TcpSocket::new_v4().unwrap();
            sock.set_recv_buffer_size(4096).unwrap();
            let mut s = sock.connect(addr).await.unwrap();
            let req = format!("GET /npm/big/-/big-1.0.{i}.tgz HTTP/1.1\r\nHost: x\r\n\r\n");
            s.write_all(req.as_bytes()).await.unwrap();
            s.read_exact(&mut [0u8; 15]).await.unwrap();
            held.push(s);
        }
        // 等未讀的資料填滿途中的 buffer
        tokio::time::sleep(Duration::from_millis(500)).await;
        let other = async { p.get("/npm/big/-/big-2.0.0.tgz").await.bytes().await.unwrap() };
        let got = tokio::time::timeout(Duration::from_secs(15), other)
            .await
            .unwrap_or_else(|_| panic!("{alpn:?}: stalled by the unread downloads"));
        assert_eq!(got.len(), LEN, "{alpn:?}");
        drop(held);
        std::fs::remove_dir_all(ca.parent().unwrap()).unwrap();
    }
}

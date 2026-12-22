//! 多個上游 (`upstreams`) 的端對端測試：順序、fallback 條件、憑證範圍與繞過。

mod common;

use std::path::PathBuf;

use common::Proxy;
use portia::AppState;
use portia::adapters::Kind;
use portia::audit::Audit;
use portia::config::Config;
use portia::policy::Decision;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// 測試用的憑證：不可出現在稽核、回應與其他上游收到的請求中。
const TOKEN: &str = "s3cret-registry-token";
const BASIC: &str = "alice:s3cret-registry-password";
/// base64("alice:s3cret-registry-password")
const BASIC_HEADER: &str = "Basic YWxpY2U6czNjcmV0LXJlZ2lzdHJ5LXBhc3N3b3Jk";

fn secret_file(value: &str) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let file = std::env::temp_dir().join(format!("portia-test-{}-{n}", std::process::id()));
    std::fs::write(&file, format!("{value}\n")).unwrap();
    file
}

/// 一個上游的設定：(名稱, 網址, (auth, 憑證))。
type Spec<'a> = (&'a str, String, Option<(&'a str, &'a str)>);

fn config(eco: &str, mode: &str, specs: &[Spec]) -> String {
    let mut out = format!("[{eco}]\nmode = \"{mode}\"\nallow = [\"left-pad\", \"corp.lib\"]\n");
    for (name, url, auth) in specs {
        out.push_str(&format!(
            "[[{eco}.upstreams]]\nname = \"{name}\"\nurl = \"{url}\"\nallow_http = true\n"
        ));
        if let Some((kind, value)) = auth {
            let file = secret_file(value);
            out.push_str(&format!(
                "auth = \"{kind}\"\ncredential_file = \"{}\"\n",
                file.display()
            ));
        }
    }
    out
}

async fn respond(server: &MockServer, at: &str, template: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(template)
        .mount(server)
        .await;
}

/// packument：`from` 標示來源，tarball 指向同一個上游。
async fn packument(server: &MockServer, name: &str, from: &str) {
    let doc = serde_json::json!({
        "name": name, "from": from,
        "dist": { "tarball": format!("{}/{name}/-/{name}-1.0.0.tgz", server.uri()) }
    });
    respond(
        server,
        &format!("/{name}"),
        ResponseTemplate::new(200).set_body_json(doc),
    )
    .await;
    respond(
        server,
        &format!("/{name}/-/{name}-1.0.0.tgz"),
        ResponseTemplate::new(200).set_body_raw(from.as_bytes().to_vec(), "application/octet-stream"),
    )
    .await;
}

async fn paths(server: &MockServer) -> Vec<String> {
    let reqs = server.received_requests().await.unwrap();
    reqs.iter().map(|r| r.url.path().to_string()).collect()
}

/// 上游收到的所有請求 (header 與網址) 都不含指定字串。
async fn never_saw(server: &MockServer, needles: &[&str]) {
    for r in server.received_requests().await.unwrap() {
        let text = format!("{} {:?}", r.url, r.headers);
        for n in needles {
            assert!(!text.contains(n), "{n} leaked to {}: {text}", server.uri());
        }
    }
}

async fn npm_pair(mode: &str, private_first: bool) -> (MockServer, MockServer, Proxy) {
    let (private, public) = (MockServer::start().await, MockServer::start().await);
    let a: Spec = ("corp", format!("{}/", private.uri()), Some(("bearer", TOKEN)));
    let b: Spec = ("public", format!("{}/", public.uri()), None);
    let specs = if private_first { [a, b] } else { [b, a] };
    let p = Proxy::start(&config("npm", mode, &specs)).await;
    (private, public, p)
}

#[tokio::test]
async fn first_upstream_that_has_the_package_wins() {
    let (private, public, mut p) = npm_pair("record", true).await;
    packument(&private, "left-pad", "corp").await;
    packument(&public, "left-pad", "public").await;
    packument(&public, "react", "public").await;

    // 兩邊都有：以排在前面的為準；回應內的網址改寫回 proxy
    let body = p.get("/npm/left-pad").await.text().await.unwrap();
    assert!(body.contains("\"from\":\"corp\""), "{body}");
    assert!(
        body.contains(&format!("{}/npm/left-pad/-/left-pad-1.0.0.tgz", p.base)),
        "{body}"
    );
    assert!(!body.contains(&private.uri()), "upstream URL must be rewritten: {body}");
    let ev = p.event().await;
    assert_eq!(ev.upstream_name.as_deref(), Some("corp"));
    assert_eq!(
        (ev.kind, ev.package.as_deref(), ev.reason),
        (Kind::Metadata, Some("left-pad"), "allowlisted")
    );
    assert!(paths(&public).await.is_empty(), "public is not asked");

    // 前面的回 404 才問下一個
    let body = p.get("/npm/react").await.text().await.unwrap();
    assert!(body.contains("\"from\":\"public\""), "{body}");
    let ev = p.event().await;
    assert_eq!(ev.upstream_name.as_deref(), Some("public"));
    assert_eq!(ev.reason, "record-mode");
    assert!(ev.upstream.unwrap().starts_with(&public.uri()));

    // 套件檔：只向擁有該套件的上游請求
    assert_eq!(
        p.get("/npm/left-pad/-/left-pad-1.0.0.tgz").await.text().await.unwrap(),
        "corp"
    );
    let ev = p.event().await;
    assert_eq!((ev.kind, ev.upstream_name.as_deref()), (Kind::Download, Some("corp")));
    assert_eq!(ev.bytes, 4);
    assert_eq!(
        p.get("/npm/react/-/react-1.0.0.tgz").await.text().await.unwrap(),
        "public"
    );
    assert_eq!(p.event().await.upstream_name.as_deref(), Some("public"));

    // 都沒有
    assert_eq!(p.get("/npm/nothing").await.status(), 404);
    assert_eq!(p.event().await.upstream_name.as_deref(), Some("public"));
    assert_eq!(p.get("/npm/nothing/-/nothing-1.0.0.tgz").await.status(), 404);
    let ev = p.event().await;
    assert_eq!((ev.reason, ev.upstream_name), ("package-not-found", None));
}

#[tokio::test]
async fn order_is_configurable() {
    let (private, public, mut p) = npm_pair("record", false).await;
    packument(&private, "left-pad", "corp").await;
    packument(&public, "left-pad", "public").await;
    let body = p.get("/npm/left-pad").await.text().await.unwrap();
    assert!(body.contains("\"from\":\"public\""), "{body}");
    assert_eq!(p.event().await.upstream_name.as_deref(), Some("public"));
    assert!(paths(&private).await.is_empty());
}

/// dependency confusion：私有上游故障或拒絕時，不可改用公有的同名套件。
#[tokio::test]
async fn only_404_falls_back() {
    for status in [401, 403, 407, 429, 500, 502, 503, 301, 302, 400, 410] {
        let (private, public, mut p) = npm_pair("record", true).await;
        let mut failing = ResponseTemplate::new(status);
        if status / 100 == 3 {
            failing = failing.insert_header("location", format!("{}/left-pad", public.uri()));
        }
        respond(&private, "/left-pad", failing).await;
        packument(&public, "left-pad", "public").await;

        for path in [
            "/npm/left-pad",
            "/npm/left-pad/-/left-pad-1.0.0.tgz",
            "/npm/left-pad/1.0.0",
        ] {
            let r = p.get(path).await;
            assert_ne!(r.status(), 200, "{status} {path}");
            let body = r.text().await.unwrap();
            assert!(!body.contains("public"), "{status} {path}: {body}");
            let ev = p.event().await;
            assert_eq!(ev.upstream_name.as_deref(), Some("corp"), "{status} {path}");
            assert_eq!(ev.upstream_status, Some(status), "{status} {path}");
        }
        assert!(paths(&public).await.is_empty(), "{status}: public must not be asked");
    }
}

/// `public_redirect = "next"` 的設定：只有第一個上游 (私有)
fn deferring(eco: &str, mode: &str, specs: &[Spec]) -> String {
    let text = config(eco, mode, specs);
    text.replacen(
        "allow_http = true\n",
        "allow_http = true\npublic_redirect = \"next\"\n",
        1,
    )
}

fn corp_then_public<'a>(private: &MockServer, public: &MockServer) -> [Spec<'a>; 2] {
    [
        ("corp", format!("{}/", private.uri()), Some(("bearer", TOKEN))),
        ("public", format!("{}/", public.uri()), None),
    ]
}

/// 轉到公有 registry 的 redirect (GitLab 的 package forwarding)：預設拒絕；`next` 時改查下一個上游，
/// 不跟隨 redirect、憑證不外送，稽核記下略過的上游。
#[tokio::test]
async fn redirect_to_the_public_registry_asks_the_next_upstream_when_enabled() {
    for status in [301, 302, 303, 307, 308] {
        let (private, public) = (MockServer::start().await, MockServer::start().await);
        let to_public = ResponseTemplate::new(status).insert_header("location", "https://registry.npmjs.org/left-pad");
        respond(&private, "/left-pad", to_public).await;
        packument(&public, "left-pad", "public").await;
        let specs = corp_then_public(&private, &public);

        // 預設：拒絕，公有的沒有被問到
        let mut p = Proxy::start(&config("npm", "record", &specs)).await;
        for path in ["/npm/left-pad", "/npm/left-pad/-/left-pad-1.0.0.tgz"] {
            assert_eq!(p.get(path).await.status(), 502, "{status} {path}");
            let ev = p.event().await;
            assert_eq!(
                (ev.upstream_name.as_deref(), ev.deferred_upstreams.len()),
                (Some("corp"), 0)
            );
        }
        assert!(paths(&public).await.is_empty(), "{status}");

        let mut p = Proxy::start(&deferring("npm", "enforce", &specs)).await;
        let body = p.get("/npm/left-pad").await.text().await.unwrap();
        assert!(body.contains("\"from\":\"public\""), "{status}: {body}");
        let ev = p.event().await;
        assert_eq!(ev.upstream_name.as_deref(), Some("public"));
        assert_eq!(
            (ev.deferred_upstreams, ev.reason),
            (vec!["corp".to_string()], "allowlisted")
        );
        let r = p.get("/npm/left-pad/-/left-pad-1.0.0.tgz").await;
        assert_eq!(r.text().await.unwrap(), "public");
        let ev = p.event().await;
        assert_eq!((ev.kind, ev.upstream_name.as_deref()), (Kind::Download, Some("public")));
        assert_eq!(ev.deferred_upstreams, ["corp"]);
        never_saw(&public, &["authorization", "s3cret"]).await;

        // 白名單照樣先檢查：不在名單的名稱不會問任何上游
        let before = (paths(&private).await.len(), paths(&public).await.len());
        for path in ["/npm/react", "/npm/Left-Pad", "/npm/left%2dpad%2dx"] {
            assert_eq!(p.get(path).await.status(), 403, "{path}");
            assert_eq!(p.event().await.decision, Decision::Deny, "{path}");
        }
        assert_eq!((paths(&private).await.len(), paths(&public).await.len()), before);
    }
}

/// 繞過：不是「公有 registry 的同一個套件」的 redirect、其他錯誤，在 `next` 時仍拒絕，不問下一個上游。
#[tokio::test]
async fn other_redirects_never_ask_the_next_upstream() {
    let mut cases: Vec<(u16, Vec<String>)> = [
        "https://evil.example/left-pad",
        "https://registry.npmjs.org.evil.example/left-pad",
        "https://registry.npmjs.org@evil.example/left-pad",
        "https://u:p@registry.npmjs.org/left-pad",
        "http://registry.npmjs.org/left-pad",
        "https://registry.npmjs.org:8443/left-pad",
        "//evil.example/left-pad",
        // 別的套件、大小寫不同、套件檔、路徑穿越、索引
        "https://registry.npmjs.org/evil",
        "https://registry.npmjs.org/Left-Pad",
        "https://registry.npmjs.org/@corp%2fleft-pad",
        "https://registry.npmjs.org/left-pad/-/left-pad-1.0.0.tgz",
        "https://registry.npmjs.org/evil/%2e%2e/left-pad%2f..%2fevil",
        "https://registry.npmjs.org/left-pad%252f..%252fevil",
        "https://registry.npmjs.org/",
        // 登入頁、其他生態系的公有 registry
        "/users/sign_in",
        "https://api.nuget.org/left-pad",
        "",
    ]
    .iter()
    .map(|l| (302, vec![l.to_string()]))
    .collect();
    let npmjs = "https://registry.npmjs.org/left-pad".to_string();
    // 多個 Location：不猜；不是 redirect 的狀態碼帶 Location 不算
    cases.push((302, vec![npmjs.clone(), "https://evil.example/left-pad".into()]));
    cases.push((302, vec![]));
    for status in [300, 304, 401, 403, 500] {
        cases.push((status, vec![npmjs.clone()]));
    }
    // 不跟隨 redirect：指回私有上游的相對位置會改寫成 Portia 的網址
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    for (status, locations) in cases {
        let (private, public) = (MockServer::start().await, MockServer::start().await);
        let mut t = ResponseTemplate::new(status);
        for l in &locations {
            t = t.append_header("location", l.as_str());
        }
        respond(&private, "/left-pad", t).await;
        packument(&public, "left-pad", "public").await;
        let mut p = Proxy::start(&deferring("npm", "record", &corp_then_public(&private, &public))).await;
        for path in ["/npm/left-pad", "/npm/left-pad/-/left-pad-1.0.0.tgz"] {
            let r = http.get(format!("{}{path}", p.base)).send().await.unwrap();
            assert_ne!(r.status(), 200, "{status} {locations:?} {path}");
            let ev = p.event().await;
            assert_eq!(
                ev.upstream_name.as_deref(),
                Some("corp"),
                "{status} {locations:?} {path}"
            );
            assert!(ev.deferred_upstreams.is_empty(), "{status} {locations:?} {path}");
        }
        assert!(paths(&public).await.is_empty(), "{status} {locations:?}");
    }
}

/// 私有上游剛確認過有的套件，不因它改回 redirect 就改由公有的同名套件頂替；
/// 套件檔本身的 redirect 也不算 (擁有者以套件的 metadata 決定)。
#[tokio::test]
async fn a_known_private_package_is_not_replaced_after_a_redirect() {
    let (private, public) = (MockServer::start().await, MockServer::start().await);
    packument(&public, "left-pad", "public").await;
    let doc = serde_json::json!({ "name": "left-pad" });
    respond(&private, "/left-pad", ResponseTemplate::new(200).set_body_json(doc)).await;
    let tarball = "https://registry.npmjs.org/left-pad/-/left-pad-1.0.0.tgz";
    respond(
        &private,
        "/left-pad/-/left-pad-1.0.0.tgz",
        ResponseTemplate::new(302).insert_header("location", tarball),
    )
    .await;
    let mut p = Proxy::start(&deferring("npm", "record", &corp_then_public(&private, &public))).await;
    let file = "/npm/left-pad/-/left-pad-1.0.0.tgz";
    assert_eq!(p.get(file).await.status(), 502);
    assert_eq!(p.event().await.reason, "redirect-outside-proxy");

    private.reset().await;
    let to_public = ResponseTemplate::new(302).insert_header("location", "https://registry.npmjs.org/left-pad");
    respond(&private, "/left-pad", to_public).await;
    assert_eq!(p.get("/npm/left-pad").await.status(), 502);
    let ev = p.event().await;
    assert_eq!(
        (ev.upstream_name.as_deref(), ev.deferred_upstreams.len()),
        (Some("corp"), 0)
    );
    assert!(paths(&public).await.is_empty());
}

/// metadata 請求本身得到 200 或 304 也算確認過：之後改回 redirect 時，套件檔與 metadata 都不改由公有的頂替
#[tokio::test]
async fn a_served_package_is_not_replaced_after_a_redirect() {
    for status in [200, 304] {
        let (private, public) = (MockServer::start().await, MockServer::start().await);
        packument(&public, "left-pad", "public").await;
        respond(&private, "/left-pad", ResponseTemplate::new(status)).await;
        let mut p = Proxy::start(&deferring("npm", "record", &corp_then_public(&private, &public))).await;
        assert_eq!(p.get("/npm/left-pad").await.status(), status);
        p.event().await;

        private.reset().await;
        let to_public = ResponseTemplate::new(302).insert_header("location", "https://registry.npmjs.org/left-pad");
        respond(&private, "/left-pad", to_public).await;
        for (path, want) in [("/npm/left-pad/-/left-pad-1.0.0.tgz", 404), ("/npm/left-pad", 502)] {
            assert_eq!(p.get(path).await.status(), want, "{status} {path}");
            let ev = p.event().await;
            assert_eq!(
                (ev.upstream_name.as_deref(), ev.deferred_upstreams.len()),
                (Some("corp"), 0),
                "{status} {path}"
            );
        }
        assert!(paths(&public).await.is_empty(), "{status}");
    }
}

/// 沒有下一個上游時回 404；設定以上游為單位，其他上游的 redirect 仍拒絕。
#[tokio::test]
async fn public_redirect_is_per_upstream() {
    let (private, other, public) = (
        MockServer::start().await,
        MockServer::start().await,
        MockServer::start().await,
    );
    let to_public = || ResponseTemplate::new(302).insert_header("location", "https://registry.npmjs.org/left-pad");
    respond(&private, "/left-pad", to_public()).await;
    respond(&other, "/left-pad", to_public()).await;
    packument(&public, "left-pad", "public").await;

    let only: [Spec; 1] = [("corp", format!("{}/", private.uri()), None)];
    let mut p = Proxy::start(&deferring("npm", "record", &only)).await;
    assert_eq!(p.get("/npm/left-pad").await.status(), 404);
    let ev = p.event().await;
    assert_eq!(
        (ev.reason, ev.deferred_upstreams),
        ("package-not-found", vec!["corp".to_string()])
    );

    let specs: [Spec; 3] = [
        ("corp", format!("{}/", private.uri()), None),
        ("other", format!("{}/", other.uri()), None),
        ("public", format!("{}/", public.uri()), None),
    ];
    let mut p = Proxy::start(&deferring("npm", "record", &specs)).await;
    assert_eq!(p.get("/npm/left-pad").await.status(), 502);
    let ev = p.event().await;
    assert_eq!(ev.upstream_name.as_deref(), Some("other"));
    assert_eq!(ev.deferred_upstreams, ["corp"]);
    assert!(paths(&public).await.is_empty());

    // 未知的值拒絕啟動
    let bad = deferring("npm", "record", &only).replace("\"next\"", "\"follow\"");
    assert!(Config::parse(&bad).is_err());
}

/// npm 名稱大小寫完全相同才算，編碼變形解碼後比對：轉送與擁有者的快取也不混用。
#[tokio::test]
async fn npm_name_case_is_exact_across_upstreams() {
    let (private, public) = (MockServer::start().await, MockServer::start().await);
    packument(&private, "JSONStream", "corp").await;
    packument(&public, "jsonstream", "public").await;
    packument(&public, "JSONStream", "public").await;
    let mut p = Proxy::start(
        &config("npm", "enforce", &corp_then_public(&private, &public))
            .replace("\"corp.lib\"", "\"JSONStream\", \"@Corp/*\""),
    )
    .await;
    respond(&private, "/%4aSONStream", ResponseTemplate::new(200)).await;
    // 編碼的字母解碼後是同一個名稱：允許，且紀錄的是解碼後的名稱
    for path in [
        "/npm/JSONStream/-/JSONStream-1.0.0.tgz",
        "/npm/%4aSONStream",
        "/npm/JSONStream",
    ] {
        assert_eq!(p.get(path).await.status(), 200, "{path}");
        let ev = p.event().await;
        assert_eq!(
            (ev.package.as_deref(), ev.upstream_name.as_deref()),
            (Some("JSONStream"), Some("corp")),
            "{path}"
        );
    }
    let seen = paths(&private).await.len();
    for path in [
        "/npm/jsonstream",
        "/npm/JSONSTREAM",
        "/npm/%6aSONStream",
        "/npm/%6asonstream",
        "/npm/JSONStream%2f..%2fjsonstream",
        "/npm/JSONStream%252fx",
        "/npm/%254aSONStream",
        "/npm/jsonstream/-/jsonstream-1.0.0.tgz",
        "/npm/JSONStream/-/jsonstream-1.0.0.tgz",
        "/npm/jsonstream/-/JSONStream-1.0.0.tgz",
        "/npm/@corp%2fui",
        "/npm/@corp%2Fui",
        "/npm/@CORP/ui",
        "/npm/%40corp%2fui",
    ] {
        assert_eq!(p.get(path).await.status(), 403, "{path}");
        assert_eq!(p.event().await.decision, Decision::Deny, "{path}");
    }
    assert_eq!(paths(&private).await.len(), seen);
    assert!(paths(&public).await.is_empty());
    // scope 大小寫相同：放行 (兩邊都沒有這個套件，所以是 404)
    for path in ["/npm/@Corp%2fui", "/npm/@Corp%2Fui", "/npm/%40Corp/ui"] {
        assert_eq!(p.get(path).await.status(), 404, "{path}");
        assert_eq!(p.event().await.package.as_deref(), Some("@Corp/ui"), "{path}");
    }
}

#[tokio::test]
async fn auth_failures_are_reported_as_bad_gateway() {
    let (private, public, mut p) = npm_pair("record", true).await;
    respond(
        &private,
        "/left-pad",
        ResponseTemplate::new(401).set_body_string("echo: Bearer s3cret-registry-token"),
    )
    .await;
    let r = p.get("/npm/left-pad").await;
    assert_eq!(r.status(), 502);
    assert!(!r.text().await.unwrap().contains(TOKEN), "upstream body is not relayed");
    let ev = p.event().await;
    assert_eq!((ev.reason, ev.upstream_status), ("upstream-auth-failed", Some(401)));
    assert!(paths(&public).await.is_empty());
}

#[tokio::test]
async fn unreachable_upstream_does_not_fall_back() {
    let public = MockServer::start().await;
    packument(&public, "left-pad", "public").await;
    // 沒有人監聽的 port
    let dead = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}/", l.local_addr().unwrap())
    };
    let specs: [Spec; 2] = [
        ("corp", dead, Some(("bearer", TOKEN))),
        ("public", format!("{}/", public.uri()), None),
    ];
    let mut p = Proxy::start(&config("npm", "record", &specs)).await;
    for path in ["/npm/left-pad", "/npm/left-pad/-/left-pad-1.0.0.tgz"] {
        assert_eq!(p.get(path).await.status(), 502, "{path}");
        let ev = p.event().await;
        assert_eq!(
            (ev.reason, ev.upstream_name.as_deref()),
            ("upstream-unreachable", Some("corp"))
        );
    }
    assert!(paths(&public).await.is_empty());
}

/// 擁有者以套件為單位：私有上游有這個套件但沒有該版本時，不可從公有上游拿同名套件的檔案。
#[tokio::test]
async fn files_come_only_from_the_owner() {
    let (private, public, mut p) = npm_pair("record", true).await;
    respond(
        &private,
        "/left-pad",
        ResponseTemplate::new(200).set_body_json(serde_json::json!({})),
    )
    .await;
    packument(&public, "left-pad", "public").await;
    for path in ["/npm/left-pad/-/left-pad-1.0.0.tgz", "/npm/left-pad/1.0.0"] {
        let r = p.get(path).await;
        assert_eq!(r.status(), 404, "{path}");
        assert_eq!(p.event().await.upstream_name.as_deref(), Some("corp"));
    }
    assert!(paths(&public).await.is_empty());
}

#[tokio::test]
async fn credentials_stay_with_their_upstream() {
    let (private, public, mut p) = npm_pair("record", true).await;
    // 私有上游只在帶正確憑證時回應
    let doc = serde_json::json!({ "name": "left-pad", "from": "corp" });
    Mock::given(method("GET"))
        .and(path("/left-pad"))
        .and(header("authorization", format!("Bearer {TOKEN}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(doc))
        .mount(&private)
        .await;
    packument(&public, "react", "public").await;

    // 客戶端自帶的驗證 header 不轉送，也不能取代設定的憑證
    let client_headers = [
        ("authorization", "Bearer client-supplied"),
        ("x-nuget-apikey", "client-supplied"),
        ("cookie", "client-supplied"),
        ("proxy-authorization", "Basic client-supplied"),
    ];
    for path in [
        "/npm/left-pad",
        "/npm/react",
        "/npm/react/-/react-1.0.0.tgz",
        "/npm/-/ping",
    ] {
        let mut req = p.http.get(format!("{}{path}", p.base));
        for (k, v) in client_headers {
            req = req.header(k, v);
        }
        let r = req.send().await.unwrap();
        let headers = format!("{:?}", r.headers());
        let body = r.text().await.unwrap();
        assert!(!body.contains(TOKEN) && !headers.contains(TOKEN), "{path}");
        let ev = serde_json::to_string(&p.event().await).unwrap();
        assert!(!ev.contains(TOKEN) && !ev.contains("client-supplied"), "{ev}");
    }
    assert_eq!(
        p.get("/npm/left-pad").await.status(),
        200,
        "the configured token is used"
    );
    p.event().await;

    never_saw(&public, &[TOKEN, "client-supplied", "authorization"]).await;
    never_saw(&private, &["client-supplied", "cookie"]).await;
    let private_reqs = private.received_requests().await.unwrap();
    assert!(!private_reqs.is_empty());
    for r in &private_reqs {
        if r.url.path() == "/-/ping" {
            // 索引請求不附憑證
            assert!(r.headers.get("authorization").is_none());
        } else {
            assert_eq!(r.headers["authorization"], format!("Bearer {TOKEN}").as_str());
        }
    }
}

/// redirect 不跟隨；metadata 內指向其他 host 的網址不會由 Portia 帶憑證去請求。
#[tokio::test]
async fn redirects_and_foreign_urls_never_carry_credentials() {
    let (private, public, mut p) = npm_pair("record", true).await;
    let evil = MockServer::start().await;
    for target in [evil.uri(), public.uri()] {
        private.reset().await;
        let doc = serde_json::json!({ "name": "left-pad" });
        respond(&private, "/left-pad", ResponseTemplate::new(200).set_body_json(doc)).await;
        respond(
            &private,
            "/left-pad/-/left-pad-1.0.0.tgz",
            ResponseTemplate::new(302).insert_header("location", format!("{target}/left-pad/-/left-pad-1.0.0.tgz")),
        )
        .await;
        let r = p.get("/npm/left-pad/-/left-pad-1.0.0.tgz").await;
        assert_eq!(r.status(), 502);
        assert!(r.headers().get("location").is_none());
        assert_eq!(p.event().await.reason, "redirect-outside-proxy");
    }
    // 其他 host 的網址不改寫成 proxy 的路由 (多個上游時沒有 `~/{host}/` 轉發)
    private.reset().await;
    let doc = serde_json::json!({ "tarball": format!("{}/x.tgz", evil.uri()) });
    respond(&private, "/left-pad", ResponseTemplate::new(200).set_body_json(doc)).await;
    let body = p.get("/npm/left-pad").await.text().await.unwrap();
    assert!(body.contains(&format!("{}/x.tgz", evil.uri())), "{body}");
    p.event().await;
    for host_route in [
        format!("/npm/~/{}/x.tgz", evil.address()),
        format!("/npm/~/{}/left-pad", public.address()),
        format!("/npm/~/{}/left-pad", private.address()),
    ] {
        let r = p.get(&host_route).await;
        assert!(r.status() == 403 || r.status() == 404, "{host_route}: {}", r.status());
        assert_eq!(p.event().await.decision, Decision::Deny);
    }
    assert!(paths(&evil).await.is_empty(), "nothing is sent to other hosts");
    assert!(paths(&public).await.is_empty());
}

/// 路徑穿越與編碼變形：record 模式下也不轉送 (帶憑證的請求不可跳出 repository 的路徑)。
#[tokio::test]
async fn ambiguous_paths_are_never_forwarded() {
    let private = MockServer::start().await;
    respond(&private, "/npm/left-pad", ResponseTemplate::new(200)).await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("LEAK"))
        .mount(&private)
        .await;
    let specs: [Spec; 1] = [("corp", format!("{}/npm/", private.uri()), Some(("basic", BASIC)))];
    let mut p = Proxy::start(&config("npm", "record", &specs)).await;
    for path in [
        "/npm/..%2f..%2fsecret",
        "/npm/..%2Fsecret",
        "/npm/%2e%2e%2fsecret",
        "/npm/.%2e%2fsecret",
        "/npm/left-pad%2f..%2f..%2fsecret",
        "/npm/left-pad%252f..%252fsecret",
        "/npm/..%5c..%5csecret",
        "/npm/left-pad/..%2f..%2f..%2fsecret",
        "/npm/-/..%2f..%2fsecret",
        "/npm/-/%2e%2e%2f%2e%2e%2fsecret",
        "/npm/@scope%2f..%2fsecret",
        "/npm/.hidden",
        "/npm/~/127.0.0.1/secret",
        "/npm//secret",
        "/npm/%00",
    ] {
        let r = p.get(path).await;
        let status = r.status();
        assert!(status == 403 || status == 404, "{path}: {status}");
        assert_ne!(r.text().await.unwrap(), "LEAK", "{path}");
        let ev = p.event().await;
        assert_eq!(ev.decision, Decision::Deny, "{path}");
        assert!(ev.upstream.is_none(), "{path}");
    }
    assert!(paths(&private).await.is_empty(), "{:?}", paths(&private).await);
    // 正常的套件仍可用，且請求落在設定的路徑前綴之下
    assert_eq!(p.get("/npm/left-pad").await.status(), 200);
    assert_eq!(paths(&private).await, ["/npm/left-pad"]);
    let reqs = private.received_requests().await.unwrap();
    assert_eq!(reqs[0].headers["authorization"], BASIC_HEADER);
}

#[tokio::test]
async fn allowlist_and_learn_mode_apply_before_any_upstream() {
    let (private, public, mut p) = npm_pair("enforce", true).await;
    packument(&private, "left-pad", "corp").await;
    packument(&public, "react", "public").await;
    for path in ["/npm/react", "/npm/react/-/react-1.0.0.tgz"] {
        assert_eq!(p.get(path).await.status(), 403);
        let ev = p.event().await;
        assert_eq!((ev.decision, ev.reason), (Decision::Deny, "not-allowlisted"));
    }
    assert!(paths(&private).await.is_empty() && paths(&public).await.is_empty());
    assert_eq!(p.get("/npm/left-pad").await.status(), 200);
    assert_eq!(p.event().await.reason, "allowlisted");

    // 學習模式：不在白名單的套件只記錄；順序照舊
    let until = portia::policy::now_unix() + 600;
    let specs: [Spec; 2] = [
        ("corp", format!("{}/", private.uri()), Some(("bearer", TOKEN))),
        ("public", format!("{}/", public.uri()), None),
    ];
    let text = format!("[learn]\nuntil_unix = {until}\n{}", config("npm", "enforce", &specs));
    let mut p = Proxy::start(&text).await;
    assert_eq!(p.get("/npm/react").await.status(), 200);
    let ev = p.event().await;
    assert_eq!((ev.reason, ev.upstream_name.as_deref()), ("learn-mode", Some("public")));
}

#[tokio::test]
async fn index_requests_go_to_the_first_upstream_only() {
    let (private, public, mut p) = npm_pair("enforce", true).await;
    respond(&public, "/-/ping", ResponseTemplate::new(200)).await;
    assert_eq!(p.get("/npm/-/ping").await.status(), 404);
    let ev = p.event().await;
    assert_eq!(
        (ev.reason, ev.upstream_name.as_deref()),
        ("not-package-scoped", Some("corp"))
    );
    assert_eq!(paths(&private).await, ["/-/ping"]);
    assert!(paths(&public).await.is_empty());
    never_saw(&private, &[TOKEN, "authorization"]).await;
}

/// 繞過：索引請求不經白名單，所以只放行 `-/ping` (不附憑證、不轉送 query)；
/// 帳號 (whoami、user、tokens)、搜尋 (列舉私有套件)、根路徑與編碼、大小寫變形都拒絕，不會送到任何上游。
#[tokio::test]
async fn index_requests_are_limited_and_never_carry_credentials() {
    for multi in [false, true] {
        for mode in ["record", "enforce"] {
            let (private, public) = (MockServer::start().await, MockServer::start().await);
            for server in [&private, &public] {
                Mock::given(method("GET"))
                    .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "leak": "LEAK" })))
                    .mount(server)
                    .await;
            }
            let mut specs: Vec<Spec> = vec![("corp", format!("{}/npm/", private.uri()), Some(("bearer", TOKEN)))];
            if multi {
                specs.push(("public", format!("{}/", public.uri()), None));
            }
            let mut p = Proxy::start(&config("npm", mode, &specs)).await;
            // 根路徑：axum 不比對空的 `{*rest}`，不進入 proxy (沒有稽核紀錄，也不會送到上游)
            for root in ["/npm/", "/npm"] {
                let status = p.get(root).await.status();
                assert!(status == 403 || status == 404, "{root}: {status}");
            }
            for path in [
                "/npm/-/whoami",
                "/npm/-/npm/v1/user",
                "/npm/-/npm/v1/tokens",
                "/npm/-/v1/search?text=corp",
                "/npm/-/v1/search?text=%40corp%2F",
                "/npm/-/all",
                "/npm/-/package/left-pad/dist-tags",
                "/npm/-/npm/v1/security/advisories/bulk",
                "/npm/-/user/org.couchdb.user:alice",
                "/npm/-/WHOAMI",
                "/npm/-/Ping",
                "/npm/-/PING",
                "/npm/-/ping/",
                "/npm/-/ping/x",
                "/npm/-/ping%2f",
                "/npm/%2D/whoami",
                "/npm/%2d/ping",
                "/npm/-%2Fwhoami",
                "/npm/-%2fping",
                "/npm/%2D%2Fping",
                "/npm//-/whoami",
                "/npm//-/ping",
                "/npm/-//whoami",
                "/npm/-/%77hoami",
                "/npm/-/%70ing",
                "/npm/-/whoami%00",
            ] {
                let r = p.get(path).await;
                let status = r.status();
                assert!(status == 403 || status == 404, "{mode} {multi} {path}: {status}");
                assert!(!r.text().await.unwrap().contains("LEAK"), "{path}");
                let ev = p.event().await;
                assert_eq!(ev.decision, Decision::Deny, "{mode} {multi} {path}");
                assert!(ev.upstream.is_none(), "{path}");
            }
            assert!(paths(&private).await.is_empty(), "{:?}", paths(&private).await);
            assert!(paths(&public).await.is_empty());
            assert_eq!(p.get("/npm/-/whoami").await.status(), 403);
            assert_eq!(p.event().await.reason, "index-not-allowed");

            // `-/ping`：只問第一個上游，不附憑證，不轉送 query
            let r = p.get("/npm/-/ping?write=true").await;
            assert_eq!(r.status(), 200, "{mode} {multi}");
            let ev = p.event().await;
            assert_eq!((ev.decision, ev.reason), (Decision::Allow, "not-package-scoped"));
            assert_eq!(ev.upstream, Some(format!("{}/npm/-/ping", private.uri())));
            let reqs = private.received_requests().await.unwrap();
            assert_eq!(reqs.len(), 1);
            assert_eq!(reqs[0].url.path(), "/npm/-/ping");
            assert_eq!(reqs[0].url.query(), None);
            never_saw(&private, &[TOKEN, "authorization"]).await;
            assert!(paths(&public).await.is_empty());
        }
    }
}

/// 套件的 metadata 也不轉送客戶端的 query；上游的 5xx 回 502 且不轉送 body。
#[tokio::test]
async fn queries_and_server_errors_are_not_relayed() {
    let (private, public, mut p) = npm_pair("record", true).await;
    packument(&private, "left-pad", "corp").await;
    assert_eq!(p.get("/npm/left-pad?write=true&x=%2e%2e").await.status(), 200);
    let ev = p.event().await;
    assert_eq!(ev.upstream, Some(format!("{}/left-pad", private.uri())));
    let reqs = private.received_requests().await.unwrap();
    assert!(reqs.iter().all(|r| r.url.query().is_none()));

    for status in [500, 502, 503] {
        private.reset().await;
        respond(
            &private,
            "/left-pad",
            ResponseTemplate::new(status).set_body_string("internal: db=10.0.0.9 SECRET-TRACE"),
        )
        .await;
        let r = p.get("/npm/left-pad").await;
        assert_eq!(r.status(), 502, "{status}");
        assert!(!r.text().await.unwrap().contains("SECRET-TRACE"));
        let ev = p.event().await;
        assert_eq!((ev.reason, ev.upstream_status), ("upstream-error", Some(status)));
    }
    assert!(paths(&public).await.is_empty());
}

// ---- NuGet ----

/// 模擬一個 NuGet 來源：service index 在 `/repo/index.json`，資源在同一個目錄之下。
async fn nuget_feed(from: &str, ids: &[&str]) -> MockServer {
    let server = MockServer::start().await;
    let base = format!("{}/repo", server.uri());
    let index = serde_json::json!({ "version": "3.0.0", "resources": [
        { "@id": format!("{base}/v3/content/"), "@type": "PackageBaseAddress/3.0.0" },
        { "@id": format!("{base}/v3/registration/"), "@type": "RegistrationsBaseUrl" },
        { "@id": format!("{base}/query"), "@type": "SearchQueryService" },
    ]});
    respond(
        &server,
        "/repo/index.json",
        ResponseTemplate::new(200).set_body_json(index),
    )
    .await;
    for id in ids {
        respond(
            &server,
            &format!("/repo/v3/content/{id}/index.json"),
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "versions": ["1.0.0"], "from": from })),
        )
        .await;
        respond(
            &server,
            &format!("/repo/v3/content/{id}/1.0.0/{id}.1.0.0.nupkg"),
            ResponseTemplate::new(200).set_body_raw(from.as_bytes().to_vec(), "application/octet-stream"),
        )
        .await;
        let reg = serde_json::json!({
            "@id": format!("{base}/v3/registration/{id}/index.json"),
            "packageContent": format!("{base}/v3/content/{id}/1.0.0/{id}.1.0.0.nupkg"),
        });
        respond(
            &server,
            &format!("/repo/v3/registration/{id}/index.json"),
            ResponseTemplate::new(200).set_body_json(reg),
        )
        .await;
    }
    server
}

fn nuget_specs<'a>(private: &MockServer, public: &MockServer) -> [Spec<'a>; 2] {
    [
        (
            "corp",
            format!("{}/repo/index.json", private.uri()),
            Some(("basic", BASIC)),
        ),
        ("public", format!("{}/repo/index.json", public.uri()), None),
    ]
}

#[tokio::test]
async fn nuget_sources_are_queried_in_order() {
    let private = nuget_feed("corp", &["corp.lib"]).await;
    let public = nuget_feed("public", &["corp.lib", "serilog"]).await;
    let mut p = Proxy::start(&config("nuget", "record", &nuget_specs(&private, &public))).await;

    // service index 由 Portia 產生：只指向 Portia 自己
    let index = p.get("/nuget/v3/index.json").await.text().await.unwrap();
    assert!(index.contains(&format!("{}/nuget/v3/flat/", p.base)), "{index}");
    assert!(index.contains(&format!("{}/nuget/v3/registration/", p.base)), "{index}");
    assert!(
        !index.contains(&private.uri()) && !index.contains(&public.uri()),
        "{index}"
    );
    let ev = p.event().await;
    assert_eq!((ev.reason, ev.upstream.as_deref()), ("not-package-scoped", None));

    let body = p.get("/nuget/v3/flat/corp.lib/index.json").await.text().await.unwrap();
    assert!(body.contains("\"from\":\"corp\""), "{body}");
    let ev = p.event().await;
    assert_eq!(
        (ev.upstream_name.as_deref(), ev.package.as_deref(), ev.reason),
        (Some("corp"), Some("corp.lib"), "allowlisted")
    );

    let body = p.get("/nuget/v3/flat/serilog/index.json").await.text().await.unwrap();
    assert!(body.contains("\"from\":\"public\""), "{body}");
    assert_eq!(p.event().await.upstream_name.as_deref(), Some("public"));

    let nupkg = "/nuget/v3/flat/corp.lib/1.0.0/corp.lib.1.0.0.nupkg";
    assert_eq!(p.get(nupkg).await.text().await.unwrap(), "corp");
    let ev = p.event().await;
    assert_eq!((ev.kind, ev.upstream_name.as_deref()), (Kind::Download, Some("corp")));
    assert_eq!(ev.version.as_deref(), Some("1.0.0"));
    let nupkg = "/nuget/v3/flat/serilog/1.0.0/serilog.1.0.0.nupkg";
    assert_eq!(p.get(nupkg).await.text().await.unwrap(), "public");
    assert_eq!(p.event().await.upstream_name.as_deref(), Some("public"));

    // registration：網址改寫回 Portia 的路由
    let reg = p.get("/nuget/v3/registration/corp.lib/index.json").await;
    let body = reg.text().await.unwrap();
    assert!(
        body.contains(&format!("{}/nuget/v3/registration/corp.lib/index.json", p.base)),
        "{body}"
    );
    assert!(
        body.contains(&format!("{}/nuget/v3/flat/corp.lib/1.0.0/corp.lib.1.0.0.nupkg", p.base)),
        "{body}"
    );
    assert_eq!(p.event().await.upstream_name.as_deref(), Some("corp"));

    // 憑證只到私有來源
    never_saw(&public, &["authorization", "s3cret"]).await;
    for r in private.received_requests().await.unwrap() {
        assert_eq!(r.headers["authorization"], BASIC_HEADER);
    }
}

/// NuGet 的 `public_redirect`：轉到 api.nuget.org 的同一個 ID (不分大小寫) 才改查下一個
#[tokio::test]
async fn nuget_redirect_to_nuget_org_asks_the_next_upstream_when_enabled() {
    for (location, falls_back) in [
        ("https://api.nuget.org/v3-flatcontainer/Corp.Lib/index.json", true),
        ("https://api.nuget.org/v3-flatcontainer/evil.lib/index.json", false),
        ("https://api.nuget.org/v3/index.json", false),
        ("https://evil.example/v3-flatcontainer/corp.lib/index.json", false),
    ] {
        let private = nuget_feed("corp", &[]).await;
        let public = nuget_feed("public", &["corp.lib"]).await;
        let to = ResponseTemplate::new(302).insert_header("location", location);
        respond(&private, "/repo/v3/content/corp.lib/index.json", to).await;
        let mut p = Proxy::start(&deferring("nuget", "enforce", &nuget_specs(&private, &public))).await;
        for path in [
            "/nuget/v3/flat/corp.lib/index.json",
            "/nuget/v3/registration/corp.lib/index.json",
            "/nuget/v3/flat/corp.lib/1.0.0/corp.lib.1.0.0.nupkg",
        ] {
            let want = if falls_back { 200 } else { 502 };
            assert_eq!(p.get(path).await.status(), want, "{location} {path}");
            let ev = p.event().await;
            let deferred: &[&str] = if falls_back { &["corp"] } else { &[] };
            assert_eq!(ev.deferred_upstreams, deferred, "{location} {path}");
        }
        never_saw(&public, &["authorization", "s3cret"]).await;
    }
}

#[tokio::test]
async fn nuget_failures_do_not_fall_back() {
    for status in [401, 403, 500, 503, 302] {
        let private = nuget_feed("corp", &[]).await;
        let public = nuget_feed("public", &["corp.lib"]).await;
        respond(
            &private,
            "/repo/v3/content/corp.lib/index.json",
            ResponseTemplate::new(status).insert_header("location", format!("{}/x", public.uri())),
        )
        .await;
        let mut p = Proxy::start(&config("nuget", "record", &nuget_specs(&private, &public))).await;
        for path in [
            "/nuget/v3/flat/corp.lib/index.json",
            "/nuget/v3/flat/corp.lib/1.0.0/corp.lib.1.0.0.nupkg",
            "/nuget/v3/registration/corp.lib/index.json",
        ] {
            let r = p.get(path).await;
            assert_ne!(r.status(), 200, "{status} {path}");
            assert!(!r.text().await.unwrap().contains("public"));
            assert_eq!(p.event().await.upstream_name.as_deref(), Some("corp"));
        }
        assert!(paths(&public).await.is_empty(), "{status}");
    }
    // service index 讀不到：同樣不往下
    let private = MockServer::start().await;
    respond(&private, "/repo/index.json", ResponseTemplate::new(503)).await;
    let public = nuget_feed("public", &["corp.lib"]).await;
    let mut p = Proxy::start(&config("nuget", "record", &nuget_specs(&private, &public))).await;
    assert_eq!(p.get("/nuget/v3/flat/corp.lib/index.json").await.status(), 502);
    let ev = p.event().await;
    assert_eq!((ev.reason, ev.upstream_status), ("upstream-index-failed", Some(503)));
    assert!(paths(&public).await.is_empty());
}

/// service index 把資源指到其他 host 或其他 repository：不採用，憑證不會送過去。
#[tokio::test]
async fn nuget_resources_outside_the_feed_are_not_used() {
    let evil = MockServer::start().await;
    let private = MockServer::start().await;
    for flat in [
        format!("{}/v3/content/", evil.uri()),
        format!("{}/other-repo/v3/content/", private.uri()),
        format!("{}/repo/../other-repo/", private.uri()),
    ] {
        private.reset().await;
        let index = serde_json::json!({ "resources": [{ "@id": flat, "@type": "PackageBaseAddress/3.0.0" }] });
        respond(
            &private,
            "/repo/index.json",
            ResponseTemplate::new(200).set_body_json(index),
        )
        .await;
        let specs: [Spec; 1] = [(
            "corp",
            format!("{}/repo/index.json", private.uri()),
            Some(("apikey", TOKEN)),
        )];
        let mut p = Proxy::start(&config("nuget", "record", &specs)).await;
        assert_eq!(
            p.get("/nuget/v3/flat/corp.lib/index.json").await.status(),
            502,
            "{flat}"
        );
        assert_eq!(p.event().await.reason, "upstream-resource-missing");
        assert_eq!(paths(&private).await, ["/repo/index.json"], "{flat}");
        let reqs = private.received_requests().await.unwrap();
        assert_eq!(reqs[0].headers["x-nuget-apikey"], TOKEN);
    }
    assert!(paths(&evil).await.is_empty());
}

#[tokio::test]
async fn nuget_rejects_unknown_and_ambiguous_paths() {
    let private = nuget_feed("corp", &["corp.lib"]).await;
    let public = nuget_feed("public", &["corp.lib"]).await;
    let mut p = Proxy::start(&config("nuget", "record", &nuget_specs(&private, &public))).await;
    for path in [
        "/nuget/v3/flat/..%2f..%2findex.json",
        "/nuget/v3/flat/corp.lib/..%2f..%2f..%2fsecret/index.json",
        "/nuget/v3/flat/corp.lib%2f..%2fserilog/index.json",
        "/nuget/v3/flat/corp.lib/1.0.0/evil.1.0.0.nupkg",
        "/nuget/v3/flat/corp.lib/1.0.0/payload.exe",
        "/nuget/v3/flat/",
        "/nuget/v3/registration/corp.lib/..%5c..%5cx.json",
        "/nuget/v3/other.json",
        "/nuget/query",
        // 合成的 service index 以外的索引 (search、漏洞資訊、catalog、帳號) 與大小寫、編碼變形
        "/nuget/v3/query?q=corp",
        "/nuget/v3/flat/-/whoami",
        "/nuget/v3/registration/",
        "/nuget/v3/vulnerabilities/index.json",
        "/nuget/v3/catalog0/index.json",
        "/nuget/V3/index.json",
        "/nuget/v3%2findex.json",
        "/nuget/v3/flat%2fcorp.lib/index.json",
        "/nuget/v3/registration%2Fcorp.lib/index.json",
        &format!("/nuget/~/{}/repo/v3/content/corp.lib/index.json", public.address()),
        &format!("/nuget/~/{}/repo/index.json", private.address()),
    ] {
        let r = p.get(path).await;
        assert!(r.status() == 403 || r.status() == 404, "{path}: {}", r.status());
        assert_eq!(p.event().await.decision, Decision::Deny, "{path}");
    }
    assert!(paths(&private).await.is_empty() && paths(&public).await.is_empty());
}

// ---- 啟動 ----

#[test]
fn unreadable_credential_file_refuses_to_start() {
    let text = "[server]\npublic_url = \"https://portia:8443\"\n[[npm.upstreams]]\nname = \"corp\"\n\
                url = \"https://nexus.corp/repository/npm/\"\nauth = \"bearer\"\n\
                credential_file = \"/nonexistent/portia/registry/corp\"\n";
    let cfg = Config::parse(text).expect("the config itself is valid");
    let err = AppState::new(&cfg, Audit::channel().0).err().expect("must refuse");
    assert!(err.contains("cannot read credential file"), "{err}");
    assert!(err.contains("corp"), "{err}");
}

#[tokio::test]
async fn single_upstream_list_behaves_like_a_plain_registry() {
    let private = MockServer::start().await;
    packument(&private, "left-pad", "corp").await;
    let specs: [Spec; 1] = [("corp", format!("{}/", private.uri()), Some(("bearer", TOKEN)))];
    let mut p = Proxy::start(&config("npm", "enforce", &specs)).await;
    assert_eq!(
        p.get("/npm/left-pad/-/left-pad-1.0.0.tgz").await.text().await.unwrap(),
        "corp"
    );
    let ev = serde_json::to_value(p.event().await).unwrap();
    assert_eq!(ev["upstream_name"], "corp");
    assert_eq!(
        ev["upstream"],
        format!("{}/left-pad/-/left-pad-1.0.0.tgz", private.uri())
    );
    // 只有一個上游時不需要先查擁有者
    assert_eq!(paths(&private).await, ["/left-pad/-/left-pad-1.0.0.tgz"]);
}

/// 「有這個套件」短時間快取：不為每個套件檔重查；「沒有」與錯誤不快取，前面的上游每次都先問
#[tokio::test]
async fn ownership_is_cached_only_when_the_package_exists() {
    let (private, public, mut p) = npm_pair("record", true).await;
    packument(&private, "left-pad", "corp").await;
    packument(&public, "left-pad", "public").await;
    packument(&public, "react", "public").await;
    let count = |all: Vec<String>, path: &str| all.iter().filter(|p| *p == path).count();
    for name in ["left-pad", "react"] {
        for _ in 0..3 {
            assert_eq!(p.get(&format!("/npm/{name}/-/{name}-1.0.0.tgz")).await.status(), 200);
            p.event().await;
        }
    }
    assert_eq!(count(paths(&private).await, "/left-pad"), 1);
    assert_eq!(
        count(paths(&private).await, "/react"),
        3,
        "a 404 is asked again every time"
    );
    assert_eq!(count(paths(&public).await, "/react"), 1);

    // 繞過：私有上游之後刪除套件，快取期間也不會由公有的同名套件頂替
    private.reset().await;
    assert_eq!(p.get("/npm/left-pad/-/left-pad-1.0.0.tgz").await.status(), 404);
    assert_eq!(p.event().await.upstream_name.as_deref(), Some("corp"));
    assert_eq!(count(paths(&public).await, "/left-pad/-/left-pad-1.0.0.tgz"), 0);
    // 私有上游新增了原本只有公有上游有的套件：立即以它為準
    packument(&private, "react", "corp").await;
    let body = p.get("/npm/react/-/react-1.0.0.tgz").await.text().await.unwrap();
    assert_eq!(body, "corp");
}

/// NuGet 上游的 service index 讀不到：同時的請求共用一次失敗，不排隊各等一次；仍是 502，不往下一個上游查
#[tokio::test]
async fn a_failing_service_index_is_not_retried_by_every_waiting_request() {
    let (private, public) = (MockServer::start().await, MockServer::start().await);
    let slow = std::time::Duration::from_millis(400);
    respond(&private, "/index.json", ResponseTemplate::new(500).set_delay(slow)).await;
    let p = Proxy::start(&config(
        "nuget",
        "record",
        &[
            ("corp", format!("{}/index.json", private.uri()), None),
            ("public", format!("{}/index.json", public.uri()), None),
        ],
    ))
    .await;
    let started = std::time::Instant::now();
    let get = || async { p.get("/nuget/v3/flat/corp.lib/index.json").await.status().as_u16() };
    let (a, b, c, d) = tokio::join!(get(), get(), get(), get());
    assert_eq!([a, b, c, d], [502; 4]);
    assert!(started.elapsed() < slow * 3, "{:?}", started.elapsed());
    assert_eq!(paths(&private).await.len(), 1);
    assert!(paths(&public).await.is_empty());
}

//! registry 主機的請求 (`server.registry_hosts`)：客戶端用 registry 自己的網址，名稱已指到 Portia。

mod common;

use common::Proxy;
use portia::adapters::Kind;
use portia::config::Config;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TOKEN: &str = "s3cret-registry-token";

fn secret_file() -> String {
    static FILE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FILE.get_or_init(|| {
        let file = std::env::temp_dir().join(format!("portia-hosts-{}", std::process::id()));
        std::fs::write(&file, format!("{TOKEN}\n")).unwrap();
        file.display().to_string()
    })
    .clone()
}

/// `specs`：(名稱, 網址)，依順序；名稱是 `corp` 的帶憑證
fn config(allow: &str, specs: &[(&str, String)]) -> String {
    let mut out = format!(
        "[server]\nregistry_hosts = true\n[npm]\nmode = \"enforce\"\nallow = [{allow}]\nrestore_tarball_urls = true\n"
    );
    for (name, url) in specs {
        out.push_str(&format!(
            "[[npm.upstreams]]\nname = \"{name}\"\nurl = \"{url}\"\nallow_http = true\n"
        ));
        if *name == "corp" {
            out.push_str(&format!("auth = \"bearer\"\ncredential_file = \"{}\"\n", secret_file()));
        }
    }
    out
}

async fn package(server: &MockServer, root: &str, name: &str, from: &str) {
    let short = name.rsplit('/').next().unwrap();
    let tarball = format!("{root}{name}/-/{short}-1.0.0.tgz");
    let doc = serde_json::json!({"from": from, "dist": {"tarball": format!("{}{tarball}", server.uri())}});
    for (at, body) in [
        (
            format!("{root}{}", name.replace('/', "%2f")),
            ResponseTemplate::new(200).set_body_json(doc),
        ),
        (
            tarball,
            ResponseTemplate::new(200).set_body_raw(from.as_bytes().to_vec(), "application/octet-stream"),
        ),
    ] {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(body)
            .mount(server)
            .await;
    }
}

fn host(server: &MockServer) -> String {
    server.address().to_string()
}

async fn get(p: &Proxy, host: &str, path: &str) -> reqwest::Response {
    p.http
        .get(format!("{}{path}", p.base))
        .header("host", host)
        .header("authorization", "Bearer ${NPM_TOKEN}")
        .send()
        .await
        .unwrap()
}

async fn asked(server: &MockServer) -> usize {
    server.received_requests().await.unwrap().len()
}

/// 前面的私有上游沒有時，由 Host 對應的上游回應，網址不改寫；後面的上游不查；憑證由 Portia 附上，客戶端的不轉送；白名單與稽核照常
#[tokio::test]
async fn a_registry_host_is_served_by_its_upstream() {
    let (later, corp) = (MockServer::start().await, MockServer::start().await);
    package(&later, "/", "@corp/none", "later").await;
    package(&corp, "/npm/", "@corp/ui", "corp").await;
    let specs = [
        ("corp", format!("{}/npm/", corp.uri())),
        ("later", format!("{}/", later.uri())),
    ];
    let mut p = Proxy::start(&config("\"@corp/*\"", &specs)).await;

    let body = get(&p, &host(&corp), "/npm/@corp%2fui").await.text().await.unwrap();
    assert!(body.contains("\"from\":\"corp\""), "{body}");
    let tarball = format!("{}/npm/@corp/ui/-/ui-1.0.0.tgz", corp.uri());
    assert!(body.contains(&tarball), "lockfiles keep the registry's own URL: {body}");
    let ev = p.event().await;
    assert_eq!(
        (ev.upstream_name.as_deref(), ev.package.as_deref(), ev.reason),
        (Some("corp"), Some("@corp/ui"), "allowlisted")
    );
    let r = get(&p, &host(&corp), "/npm/@corp/ui/-/ui-1.0.0.tgz").await;
    assert_eq!(r.text().await.unwrap(), "corp");
    let ev = p.event().await;
    assert_eq!((ev.kind, ev.version.as_deref()), (Kind::Download, Some("1.0.0")));
    for r in corp.received_requests().await.unwrap() {
        assert_eq!(r.headers["authorization"], format!("Bearer {TOKEN}").as_str());
    }

    // 不在白名單的一樣拒絕，不問上游
    let before = asked(&corp).await;
    for path in [
        "/npm/left-pad",
        "/npm/@evil%2fui",
        "/npm/@corp%2fui%2f..%2f..%2fleft-pad",
    ] {
        assert_eq!(get(&p, &host(&corp), path).await.status(), 403, "{path}");
        p.event().await;
    }
    assert_eq!(asked(&corp).await, before);
    // 沒有這個套件：不往後面的上游找
    assert_eq!(get(&p, &host(&corp), "/npm/@corp%2fnone").await.status(), 404);
    assert_eq!(asked(&later).await, 0);

    // 以 Portia 自己的網址時照舊：私有 registry 的網址改寫
    let body = p.get("/npm/@corp%2fui").await.text().await.unwrap();
    assert!(body.contains("\"from\":\"corp\"") && body.contains(&p.base), "{body}");
}

/// 繞過：設定的路徑之外、路徑穿越、編碼變形、索引 API，都不會帶著憑證送到上游
#[tokio::test]
async fn paths_outside_the_registry_are_refused() {
    let corp = MockServer::start().await;
    let specs = [("corp", format!("{}/npm/", corp.uri()))];
    let mut p = Proxy::start(&config("\"*\"", &specs)).await;
    let addr = p.base.trim_start_matches("http://").to_string();
    for path in [
        "/",
        "/npm",
        "/admin/users",
        "/NPM/@corp%2fui",
        "/%6epm/@corp%2fui",
        "//npm/@corp%2fui",
        "/npm-private/@corp%2fui",
        "/npm/../admin/users",
        "/npm/%2e%2e/admin",
        "/npm/%2e%2e%2fadmin",
        "/npm/@corp/ui/-/..%5c..%5cadmin.tgz",
        "/npm/-/whoami",
        "/npm/-/npm/v1/tokens",
        "/npm/-/v1/search?text=x",
        "/npm/",
    ] {
        // 以 TCP 直接送：HTTP client 會先整理 `..`
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut s = tokio::net::TcpStream::connect(&addr).await.unwrap();
        let req = format!(
            "GET {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            host(&corp)
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        assert!(
            out.starts_with("HTTP/1.1 403") || out.starts_with("HTTP/1.1 404"),
            "{path}: {out}"
        );
        assert_ne!(p.event().await.upstream_name.as_deref(), Some("corp"), "{path}");
    }
    assert_eq!(asked(&corp).await, 0);
    let r = p
        .http
        .post(format!("{}/npm/@corp%2fui", p.base))
        .header("host", host(&corp))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 405);
    assert_eq!(asked(&corp).await, 0);
}

/// 繞過：相似的主機、其他 port、多個 Host 都不算 registry 的主機
#[tokio::test]
async fn only_the_exact_host_matches() {
    let corp = MockServer::start().await;
    package(&corp, "/npm/", "@corp/ui", "corp").await;
    let specs = [("corp", format!("{}/npm/", corp.uri()))];
    let mut p = Proxy::start(&config("\"*\"", &specs)).await;
    let port = corp.address().port();
    for h in [
        "127.0.0.1".to_string(),
        "127.0.0.1:443".into(),
        format!("127.0.0.1.evil.example:{port}"),
        format!("localhost:{port}"),
        "registry.npmjs.org.evil.example".into(),
        "registry.npmjs.org:8443".into(),
    ] {
        assert_eq!(get(&p, &h, "/@corp%2fui").await.status(), 404, "{h}");
        assert_eq!(p.event().await.reason, "unknown-ecosystem", "{h}");
    }
    assert_eq!(asked(&corp).await, 0);
    // 兩個 Host 時不猜：hyper 或 Portia 拒絕，或照一般的路徑處理 (依順序查詢)，不以 registry 的主機處理
    let addr = p.base.trim_start_matches("http://").to_string();
    let mut s = tokio::net::TcpStream::connect(&addr).await.unwrap();
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let req = format!(
        "GET /@corp%2fui HTTP/1.1\r\nHost: {0}\r\nHost: {0}\r\nConnection: close\r\n\r\n",
        host(&corp)
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).await.unwrap();
    assert!(out.starts_with("HTTP/1.1 4"), "{out}");
    assert_eq!(asked(&corp).await, 0);
}

/// 繞過 (dependency confusion)：`.npmrc` 把私有套件的 scope 指到公有 registry 時，仍先查排在前面的私有上游
#[tokio::test]
async fn the_public_host_keeps_the_configured_order() {
    let (corp, public) = (MockServer::start().await, MockServer::start().await);
    package(&corp, "/", "@corp/ui", "corp").await;
    package(&public, "/", "@corp/ui", "attacker").await;
    package(&public, "/", "react", "public").await;
    let specs = [
        ("corp", format!("{}/", corp.uri())),
        ("public", format!("{}/", public.uri())),
    ];
    let mut p = Proxy::start(&config("\"@corp/*\", \"react\"", &specs)).await;
    for h in ["registry.npmjs.org", "registry.npmjs.org:443", "Registry.NPMJS.org"] {
        let body = get(&p, h, "/@corp%2fui").await.text().await.unwrap();
        assert!(body.contains("\"from\":\"corp\""), "{h}: {body}");
        assert_eq!(p.event().await.upstream_name.as_deref(), Some("corp"));
    }
    let body = get(&p, "registry.npmjs.org", "/react").await.text().await.unwrap();
    assert!(body.contains("\"from\":\"public\""), "{body}");
    p.event().await;
    assert_eq!(get(&p, "registry.npmjs.org", "/evil").await.status(), 403);
}

/// 繞過 (dependency confusion)：`.npmrc` 或 lock 檔把私有套件指到後面的上游 (公有 registry 的鏡像) 時，metadata 與套件檔
/// 都仍由前面的私有上游提供；前面的沒有才由指定的上游提供，前面的失敗時不改用後面的
#[tokio::test]
async fn a_later_registry_cannot_replace_an_earlier_one() {
    let (corp, mirror) = (MockServer::start().await, MockServer::start().await);
    package(&corp, "/", "@corp/ui", "corp").await;
    package(&mirror, "/", "@corp/ui", "attacker").await;
    package(&mirror, "/", "react", "mirror").await;
    package(&mirror, "/", "@corp/broken", "attacker").await;
    Mock::given(path("/@corp%2fbroken"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&corp)
        .await;
    let specs = [
        ("corp", format!("{}/", corp.uri())),
        ("mirror", format!("{}/", mirror.uri())),
    ];
    let p = Proxy::start(&config("\"@corp/*\", \"react\"", &specs)).await;
    let h = host(&mirror);
    let body = get(&p, &h, "/@corp%2fui").await.text().await.unwrap();
    assert!(body.contains("\"from\":\"corp\""), "{body}");
    let tarball = get(&p, &h, "/@corp/ui/-/ui-1.0.0.tgz").await;
    assert_eq!(tarball.text().await.unwrap(), "corp");
    assert_eq!(get(&p, &h, "/@corp%2fbroken").await.status(), 502);
    let body = get(&p, &h, "/react").await.text().await.unwrap();
    assert!(
        body.contains("\"from\":\"mirror\"") && body.contains(&mirror.uri()),
        "{body}"
    );
}

/// 同一個主機有多個 registry：取路徑最長的
#[tokio::test]
async fn the_longest_path_on_a_host_wins() {
    let s = MockServer::start().await;
    package(&s, "/npm/", "ui", "group").await;
    package(&s, "/npm/team/", "team-ui", "team").await;
    let specs = [
        ("group", format!("{}/npm/", s.uri())),
        ("team", format!("{}/npm/team/", s.uri())),
    ];
    let mut p = Proxy::start(&config("\"ui\", \"team-ui\"", &specs)).await;
    for (path, want) in [("/npm/team/team-ui", "team"), ("/npm/ui", "group")] {
        assert_eq!(get(&p, &host(&s), path).await.status(), 200, "{path}");
        assert_eq!(p.event().await.upstream_name.as_deref(), Some(want), "{path}");
    }
}

/// redirect 只能留在同一個 registry 之下，不改寫；其他一律 502
#[tokio::test]
async fn redirects_stay_under_the_registry() {
    let corp = MockServer::start().await;
    let root = format!("{}/npm/", corp.uri());
    let mut p = Proxy::start(&config("\"*\"", &[("corp", root.clone())])).await;
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    for (i, (to, status)) in [
        (format!("{root}ui/-/ui-2.0.0.tgz"), 302),
        ("/npm/ui/-/ui-2.0.0.tgz".to_string(), 302),
        ("/admin/x.tgz".to_string(), 502),
        ("/npm/../admin/x.tgz".to_string(), 502),
        ("https://evil.example/npm/x.tgz".to_string(), 502),
    ]
    .into_iter()
    .enumerate()
    {
        let at = format!("/npm/p{i}/-/p{i}-1.0.0.tgz");
        Mock::given(method("GET"))
            .and(path(at.clone()))
            .respond_with(ResponseTemplate::new(302).insert_header("location", to.as_str()))
            .mount(&corp)
            .await;
        let r = http
            .get(format!("{}{at}", p.base))
            .header("host", host(&corp))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), status, "{to}");
        if status == 302 {
            assert_eq!(r.headers()["location"], format!("{root}ui/-/ui-2.0.0.tgz").as_str());
        }
        p.event().await;
    }
}

/// 預設關閉：Host 不影響路由
#[tokio::test]
async fn hosts_are_ignored_unless_enabled() {
    let corp = MockServer::start().await;
    let text = config("\"*\"", &[("corp", format!("{}/", corp.uri()))]).replace("registry_hosts = true\n", "");
    let p = Proxy::start(&text).await;
    for h in [host(&corp), "registry.npmjs.org".into()] {
        assert_eq!(get(&p, &h, "/ui").await.status(), 404, "{h}");
    }
    assert_eq!(asked(&corp).await, 0);
}

#[test]
fn registry_ports_are_checked() {
    let tls = "tls_cert = \"c\"\ntls_key = \"k\"\n";
    let server = |rest: &str| Config::parse(&format!("[server]\nlisten = \"0.0.0.0:8443\"\n{rest}"));
    server(&format!(
        "{tls}registry_hosts = true\nregistry_tls_ports = [443]\nregistry_http_ports = [80, 8081]\n"
    ))
    .unwrap();
    for bad in [
        "registry_http_ports = [80]\n".to_string(),
        "registry_hosts = true\nregistry_tls_ports = [443]\n".into(),
        format!("{tls}registry_hosts = true\nregistry_tls_ports = [443]\nregistry_http_ports = [443]\n"),
        "registry_hosts = true\nregistry_http_ports = [8443]\n".into(),
        "registry_hosts = true\nregistry_http_ports = [0]\n".into(),
        "registry_hosts = true\nregistry_http_ports = [70000]\n".into(),
    ] {
        assert!(server(&bad).is_err(), "{bad}");
    }
}

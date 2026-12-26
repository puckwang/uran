//! 整個流程：假的 OSV-Scanner (shell script) 與假的 registry

use std::os::unix::fs::PermissionsExt;

use cressida::info::{self, Query};
use cressida::license::Class;
use cressida::lockfile::Eco;
use cressida::lookup::{Endpoints, repo_id, sane};
use cressida::scan::*;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct World {
    server: MockServer,
    dir: tempfile::TempDir,
    scanner: Scanner,
}

/// `canned` 是 OSV-Scanner 的輸出，其中的 `ROOT` 換成掃描的目錄；另加上 npm 的已知漏洞 (掃描器每次都檢查)
async fn world(mut canned: Value, exit: u8) -> World {
    canned["results"].as_array_mut().unwrap().push(json!({
        "source": {"path": "ROOT/canary/npm/package-lock.json"},
        "packages": [{"package": {"name": "lodash", "version": "4.17.15", "ecosystem": "npm"}, "groups": [{"ids": ["GHSA-x"]}]}]
    }));
    bare_world(canned, exit).await
}

async fn bare_world(canned: Value, exit: u8) -> World {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("canned.json");
    std::fs::write(&out, canned.to_string()).unwrap();
    let bin = dir.path().join("osv-scanner");
    let script = format!(
        "#!/bin/sh\n[ -z \"$HTTPS_PROXY\" ] || exit 9\ncase \" $* \" in *' --offline '*) ;; *) exit 9 ;; esac\nfor last; do :; done\n/usr/bin/env sed \"s#ROOT#$last#g\" {}\nexit {exit}\n",
        out.display()
    );
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let data = dir.path().join("data");
    for eco in Eco::ALL {
        let file = cressida::db::path(&data, eco);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "x").unwrap();
    }
    let work = dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let uri = server.uri();
    let at = Endpoints {
        npm: format!("{uri}/npm"),
        pypi: format!("{uri}/pypi"),
        nuget: format!("{uri}/nuget"),
        depsdev: format!("{uri}/dd"),
        osv: uri,
    };
    World {
        scanner: Scanner { bin, data, work, at },
        server,
        dir,
    }
}

impl World {
    async fn get(&self, at: &str, body: Value) {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&self.server)
            .await;
    }

    async fn requests(&self) -> Vec<String> {
        self.server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| r.url.path().to_string())
            .collect()
    }
}

fn npm_lock(packages: &[(&str, &str, Value)]) -> String {
    let mut map = serde_json::Map::new();
    for (name, version, extra) in packages {
        let base = name.rsplit('/').next().unwrap();
        let mut v = json!({"version": version, "resolved": format!("https://registry.npmjs.org/{name}/-/{base}-{version}.tgz")});
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        map.insert(format!("node_modules/{name}"), v);
    }
    json!({"lockfileVersion": 3, "packages": map}).to_string()
}

fn input(old: Option<String>, new: String, options: Value) -> Input {
    serde_json::from_value(json!({
        "files": [{"path": "web/package-lock.json", "old": old, "new": new}],
        "options": options,
    }))
    .unwrap()
}

fn none() -> Value {
    json!({"results": []})
}

fn get<'a>(r: &'a Report, name: &str) -> &'a Package {
    r.packages
        .iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("{name}: {r:?}"))
}

#[tokio::test]
async fn reports_only_what_changed() {
    let vuln = |id: &str| json!({"vulnerabilities": [{"id": id}], "groups": [{"ids": [id], "max_severity": "9.8"}]});
    let pkg = |n: &str, v: &str, extra: Value| {
        let mut p = json!({"package": {"name": n, "version": v, "ecosystem": "npm"}});
        for (k, x) in extra.as_object().unwrap() {
            p[k] = x.clone();
        }
        p
    };
    let w = world(
        json!({"results": [
            {"source": {"path": "ROOT/n/0/package-lock.json"}, "packages": [
                pkg("same", "1.0.0", vuln("GHSA-old")), pkg("bad", "1.14.1", vuln("MAL-1")), pkg("up", "2.0.0", json!({}))]},
            {"source": {"path": "ROOT/o/0/package-lock.json"}, "packages": [
                pkg("same", "1.0.0", vuln("GHSA-old")), pkg("up", "1.0.0", vuln("GHSA-gone"))]}]}),
        1,
    )
    .await;
    w.get("/npm/up/2.0.0", json!({"license": "AGPL-3.0-only", "scripts": {"postinstall": "node x.js", "test": "t"}, "dist": {"integrity": "sha512-up"}})).await;
    w.get("/npm/up/1.0.0", json!({"license": "MIT"})).await;
    w.get(
        "/dd/v3/systems/NPM/packages/up/versions/2.0.0",
        json!({"publishedAt": "2020-01-01T00:00:00Z", "licenses": ["AGPL-3.0-only"]}),
    )
    .await;
    let old = npm_lock(&[("same", "1.0.0", json!({})), ("up", "1.0.0", json!({}))]);
    let new = npm_lock(&[
        ("same", "1.0.0", json!({})),
        (
            "up",
            "2.0.0",
            json!({"integrity": "sha512-up", "hasInstallScript": true}),
        ),
        ("bad", "1.14.1", json!({"license": "MIT"})),
    ]);
    let r = w.scanner.scan(input(Some(old), new, json!({}))).await.unwrap();
    assert_eq!(
        (r.changed, r.existing_vulnerable, r.vulns_unchecked.clone()),
        (2, 1, None),
        "{r:?}"
    );
    assert_eq!(r.packages[0].name, "bad", "惡意套件排最前面");
    let bad = get(&r, "bad");
    assert!(bad.vulns[0].malware && bad.missing && bad.from.is_none());
    assert_eq!(
        bad.license_class,
        Class::Unknown,
        "registry 上沒有：不採用 lockfile 寫的授權"
    );
    let up = get(&r, "up");
    assert_eq!(
        (up.from.as_deref(), up.license_class, up.license_from.as_deref()),
        (Some("1.0.0"), Class::Agpl, Some("MIT"))
    );
    assert_eq!(up.scripts, ["postinstall: node x.js"]);
    assert_eq!(
        (up.published.as_deref(), up.fresh, up.integrity, up.missing),
        (Some("2020-01-01"), false, None, false)
    );
    // 暫存檔已刪除
    assert_eq!(std::fs::read_dir(&w.scanner.work).unwrap().count(), 0);
}

#[tokio::test]
async fn fresh_versions_and_existing_scripts() {
    let w = world(none(), 0).await;
    let scripts = json!({"license": "MIT", "scripts": {"install": "node-gyp rebuild"}});
    w.get("/npm/a/2.0.0", scripts.clone()).await;
    w.get("/npm/a/1.0.0", scripts).await;
    // deps.dev 還沒收錄：改查 npm 的完整 metadata。未來的時間 (時鐘誤差) 當成 0 天
    w.get("/npm/a", json!({"time": {"2.0.0": "2999-01-01T00:00:00.000Z"}}))
        .await;
    let r = w
        .scanner
        .scan(input(
            Some(npm_lock(&[("a", "1.0.0", json!({}))])),
            npm_lock(&[("a", "2.0.0", json!({}))]),
            json!({}),
        ))
        .await
        .unwrap();
    let a = get(&r, "a");
    assert_eq!((a.age_days, a.fresh), (Some(0), true));
    assert!(a.scripts.is_empty(), "上一版就有的安裝腳本不再列出");
}

#[tokio::test]
async fn tampering_is_reported() {
    let w = world(none(), 0).await;
    w.get(
        "/npm/reg/1.0.0",
        json!({"license": "MIT", "dist": {"integrity": "sha512-real"}}),
    )
    .await;
    let old = npm_lock(&[
        ("swap", "1.0.0", json!({"integrity": "sha512-a"})),
        ("moved", "1.0.0", json!({})),
        ("algo", "1.0.0", json!({"integrity": "sha1-a"})),
    ]);
    let new = npm_lock(&[
        ("swap", "1.0.0", json!({"integrity": "sha512-b"})),
        (
            "moved",
            "1.0.0",
            json!({"resolved": "https://evil.example/moved-1.0.0.tgz"}),
        ),
        ("algo", "1.0.0", json!({"integrity": "sha512-a"})),
        ("reg", "1.0.0", json!({"integrity": "sha512-fake"})),
        (
            "wrong",
            "1.0.0",
            json!({"resolved": "https://registry.npmjs.org/evil/-/evil-1.0.0.tgz"}),
        ),
    ]);
    let mut i = input(Some(old), new, json!({}));
    i.files[0].manifest = Some("{}".into());
    let r = w.scanner.scan(i).await.unwrap();
    assert_eq!(get(&r, "swap").integrity, Some("changed"));
    assert_eq!(get(&r, "moved").source.as_deref(), Some("https://evil.example"));
    assert_eq!(get(&r, "reg").integrity, Some("registry"));
    assert_eq!(
        get(&r, "wrong").source.as_deref(),
        Some("https://registry.npmjs.org/evil/-/evil-1.0.0.tgz")
    );
    assert!(!r.packages.iter().any(|p| p.name == "algo"), "只換雜湊演算法不算");
    // 來源不是官方的套件，名稱可能是內部的：不對外查
    assert!(!w.requests().await.iter().any(|p| p.contains("moved")));
}

#[tokio::test]
async fn private_names_never_leave() {
    let lock = npm_lock(&[
        ("@acme/core", "1.0.0", json!({})),
        (
            "inhouse",
            "1.0.0",
            json!({"resolved": "https://portia:8443/npm/inhouse/-/inhouse-1.0.0.tgz"}),
        ),
        (
            "hosted",
            "1.0.0",
            json!({"resolved": "https://git.corp/api/npm/hosted.tgz"}),
        ),
    ]);
    let base =
        json!({"portia": ["https://portia:8443"], "registries": ["https://git.corp/api/npm/"], "ambiguous": ["npm"]});
    // 沒填 `private`：經 Portia 下載的分不出來，也不查
    let w = world(none(), 0).await;
    let mut o = base.clone();
    o["private"] = json!([]);
    let r = w.scanner.scan(input(None, lock.clone(), o)).await.unwrap();
    assert_eq!(get(&r, "inhouse").unchecked, Some("maybe_private"));
    assert_eq!(get(&r, "hosted").unchecked, Some("private"));
    assert!(
        w.requests().await.iter().all(|p| p.contains("core")),
        "{:?}",
        w.requests().await
    );

    // 填了：只有符合的不查，大小寫與編碼照名稱比對
    let w = world(none(), 0).await;
    let mut o = base;
    o["private"] = json!(["@acme/*"]);
    let r = w.scanner.scan(input(None, lock, o)).await.unwrap();
    assert_eq!(get(&r, "@acme/core").unchecked, Some("private"));
    let asked = w.requests().await;
    assert!(
        !asked.is_empty() && asked.iter().all(|p| p.contains("inhouse")),
        "{asked:?}"
    );
    let q = Query {
        ecosystem: "npm".into(),
        name: "@acme/x".into(),
        version: None,
        options: Options {
            private: vec!["@acme/*".into()],
            ..Options::default()
        },
    };
    assert_eq!(
        info::info(&w.scanner, q).await.unwrap().unchecked.as_deref(),
        Some("private")
    );
    assert_eq!(w.requests().await.len(), asked.len());
}

#[tokio::test]
async fn failures_are_never_a_pass() {
    // OSV-Scanner 失敗
    let w = world(none(), 127).await;
    let lock = npm_lock(&[("a", "1.0.0", json!({}))]);
    let r = w.scanner.scan(input(None, lock.clone(), json!({}))).await.unwrap();
    assert!(r.vulns_unchecked.is_some());
    // 正常結束，但沒有用到漏洞資料
    let w = bare_world(none(), 0).await;
    let r = w.scanner.scan(input(None, lock.clone(), json!({}))).await.unwrap();
    assert!(r.vulns_unchecked.unwrap().contains("did not use the npm"));
    // 還沒下載資料
    std::fs::remove_file(cressida::db::path(&w.scanner.data, Eco::Npm)).unwrap();
    let r = w.scanner.scan(input(None, lock.clone(), json!({}))).await.unwrap();
    assert!(r.vulns_unchecked.unwrap().contains("npm") && r.data_hours["npm"].is_none());
    // registry 回錯誤或 redirect：不跟隨，標成沒查成，授權不明
    let w = world(none(), 0).await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", format!("{}/evil", w.server.uri())))
        .mount(&w.server)
        .await;
    let r = w.scanner.scan(input(None, lock.clone(), json!({}))).await.unwrap();
    let a = get(&r, "a");
    assert_eq!(
        (a.unchecked, a.license_class, a.missing),
        (Some("failed"), Class::Unknown, false)
    );
    assert!(!w.requests().await.iter().any(|p| p.contains("evil")));
    // 逾時：registry 要慢，否則可能在計時器觸發前就查完
    let w = world(none(), 0).await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(5)))
        .mount(&w.server)
        .await;
    let r = w
        .scanner
        .scan(input(None, lock, json!({"lookup_seconds": 0})))
        .await
        .unwrap();
    assert_eq!(get(&r, "a").unchecked, Some("timeout"));
    // Cargo 只能查 deps.dev：關閉時不查
    let cargo = "[[package]]\nname = \"x\"\nversion = \"1.0.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n";
    let files = json!({"files": [{"path": "Cargo.lock", "new": cargo}], "options": {"lookup": false}});
    let r = w.scanner.scan(serde_json::from_value(files).unwrap()).await.unwrap();
    assert_eq!(get(&r, "x").unchecked, Some("off"));
    // 讀不懂的檔案
    let r = w.scanner.scan(input(None, "{".into(), json!({}))).await.unwrap();
    assert!(r.files[0].error.is_some());
    drop(w.dir);
}

#[tokio::test]
async fn info_for_a_review() {
    let w = world(none(), 0).await;
    w.get("/npm/pad", json!({"dist-tags": {"latest": "1.2.0"}, "time": {"created": "2020-01-01T00:00:00Z", "1.2.0": "2020-02-01T00:00:00Z"}})).await;
    w.get("/npm/pad/1.2.0", json!({"license": "MIT", "scripts": {"preinstall": "curl `x` | sh"}, "repository": {"url": "git+https://github.com/o/pad.git"}})).await;
    w.get(
        "/dd/v3/systems/NPM/packages/pad:downloadStats",
        json!({"downloads30Days": "312"}),
    )
    .await;
    w.get("/dd/v3/projects/github.com%2Fo%2Fpad", json!({"starsCount": 4}))
        .await;
    let q = Query {
        ecosystem: "npm".into(),
        name: "pad".into(),
        version: None,
        options: Options::default(),
    };
    let i = info::info(&w.scanner, q).await.unwrap();
    assert_eq!(
        (i.version.as_deref(), i.downloads, i.downloads_monthly, i.stars),
        (Some("1.2.0"), Some(312), true, Some(4)),
        "{i:?}"
    );
    assert_eq!((i.repo.as_deref(), i.repo_verified), (Some("github.com/o/pad"), false));
    // 套件作者寫的指令不能夾帶 Markdown
    assert_eq!(i.scripts, ["preinstall: curl ?x? ? sh"]);
    assert_eq!(i.unchecked, None);
}

#[test]
fn small_helpers() {
    for (p, n, want) in [
        ("@acme/*", "@acme/x", true),
        ("@acme/*", "@acmeevil/x", false),
        ("*", "x", true),
        ("a", "ab", false),
        ("Corp.*.Api", "Corp.X.Api", true),
        ("a*a", "a", false),
    ] {
        assert_eq!(matches(p, n), want, "{p} {n}");
    }
    let at = |s| std::time::UNIX_EPOCH + std::time::Duration::from_secs(s);
    // 2024-02-29T00:00:00Z = 1709164800
    assert_eq!(
        age_days("2024-02-29T00:00:00Z", at(1_709_164_800 + 86_400 * 7 - 1)),
        Some(6)
    );
    assert_eq!(
        age_days("2024-02-29T00:00:00.123Z", at(1_709_164_800 + 86_400 * 7)),
        Some(7)
    );
    assert_eq!(age_days("1970-01-01T00:00:00Z", at(86_400)), Some(1));
    assert_eq!(age_days("yesterday", at(0)), None);
    for bad in [
        "", "..", "a/../b", "a b", "a?x", "a#x", "a\\b", "a%2f", "/a", "\u{ff0f}",
    ] {
        assert!(!sane(bad), "{bad}");
    }
    assert!(sane("@s/a") && sane("1.0.0-rc.1+x"));
    for (raw, want) in [
        ("git+https://github.com/a/b.git", Some("github.com/a/b")),
        ("git@github.com:a/b.git", Some("github.com/a/b")),
        ("github:a/b", Some("github.com/a/b")),
        ("a/b", Some("github.com/a/b")),
        ("https://github.com/a/b/tree/main/x", Some("github.com/a/b")),
        ("https://github.com@evil.example/a/b", None),
        ("https://evil.example/github.com/a/b", None),
        ("https://github.com/../b", None),
    ] {
        assert_eq!(repo_id(raw).as_deref(), want, "{raw}");
    }
}

fn npm(name: &str, version: &str) -> Value {
    json!({"package": {"name": name, "version": version, "ecosystem": "npm"}})
}

/// lockfile 自己寫的授權不能讓套件看起來查過了；不是從 registry 下載的不算私有
#[tokio::test]
async fn unverified_licenses_are_marked() {
    let w = world(none(), 0).await;
    w.get("/npm/nolicense/1.0.0", json!({"dist": {}})).await;
    w.get("/npm/real/1.0.0", json!({"license": "MIT"})).await;
    let mit = json!({"license": "MIT"});
    let lock = npm_lock(&[
        ("down", "1.0.0", mit.clone()),
        ("nolicense", "1.0.0", mit.clone()),
        ("real", "1.0.0", mit),
        (
            "git",
            "1.0.0",
            json!({"resolved": "git+https://github.com/x/agpl.git#a", "license": "MIT"}),
        ),
    ]);
    Mock::given(method("GET"))
        .and(path("/npm/down/1.0.0"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&w.server)
        .await;
    let r = w
        .scanner
        .scan(input(None, lock, json!({"lookup": false})))
        .await
        .unwrap();
    let of = |n: &str| {
        (
            get(&r, n).license_class,
            get(&r, n).license_claimed,
            get(&r, n).unchecked,
        )
    };
    assert_eq!(of("down"), (Class::Ok, true, Some("failed")));
    assert_eq!(of("git"), (Class::Ok, true, Some("other_source")));
    assert_eq!(of("nolicense"), (Class::Unknown, true, None));
    assert_eq!(of("real"), (Class::Ok, false, None));
    assert!(!w.requests().await.iter().any(|p| p.contains("git")));
}

/// OSV-Scanner 也列出 repo 自己的套件：不檢查，名稱不送出去
#[tokio::test]
async fn own_packages_are_never_looked_up() {
    let w = world(
        json!({"results": [{"source": {"path": "ROOT/n/0/package-lock.json"}, "packages": [npm("secret-app", "1.0.0"), npm("web", "2.0.0"), npm("linked", ""), npm("dep", "1.0.0")]}]}),
        0,
    )
    .await;
    let lock = json!({"lockfileVersion": 3, "packages": {"": {"name": "secret-app", "version": "1.0.0"},
        "packages/web": {"name": "web", "version": "2.0.0"}}});
    let r = w.scanner.scan(input(None, lock.to_string(), json!({}))).await.unwrap();
    assert_eq!(r.packages.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["dep"]);
    assert!(
        !w.requests()
            .await
            .iter()
            .any(|p| p.contains("secret-app") || p.contains("web"))
    );
}

#[tokio::test]
async fn skipped_files_and_unindexed_crates_are_reported() {
    let w = world(none(), 0).await;
    let cargo = "[[package]]\nname = \"new\"\nversion = \"1.0.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n";
    let input = serde_json::from_value(json!({"files": [
        {"path": "yarn.lock", "skipped": "a symlink"}, {"path": "Cargo.lock", "new": cargo}]}));
    let r = w.scanner.scan(input.unwrap()).await.unwrap();
    assert_eq!(r.files[0].error.as_deref(), Some("a symlink"));
    let p = get(&r, "new");
    assert_eq!(p.unchecked, Some("failed"));
    assert!(p.unchecked_detail.as_deref().unwrap().contains("very new"));
}

/// Yarn 換了快取版本時每個 checksum 都不同：不是被改過
#[tokio::test]
async fn yarn_cache_versions_are_not_compared() {
    let w = world(none(), 0).await;
    let lock = |sum: &str| {
        format!(
            "__metadata:\n  version: 8\n\n\"a@npm:^1.0\":\n  version: 1.0.0\n  resolution: \"a@npm:1.0.0\"\n  checksum: {sum}\n"
        )
    };
    for (old, new, changed) in [
        ("8/aa", "10c0/bb", 0),
        ("10c0/aa", "10c0/bb", 1),
        ("aa", "bb", 1),
        ("10c0/aa", "10c0/aa", 0),
    ] {
        let input = json!({"files": [{"path": "yarn.lock", "old": lock(old), "new": lock(new)}]});
        let r = w.scanner.scan(serde_json::from_value(input).unwrap()).await.unwrap();
        assert_eq!(r.changed, changed, "{old} {new}");
    }
}

#[test]
fn nuget_versions_are_normalized() {
    use cressida::lookup::nuget_version;
    for (raw, want) in [
        ("13.0", "13.0.0"),
        ("2", "2.0.0"),
        ("1.2.3.0", "1.2.3"),
        ("1.2.3.4", "1.2.3.4"),
        ("1.02.3+build", "1.2.3"),
        ("1.0-Beta.1", "1.0.0-beta.1"),
        ("../x", "../x"),
    ] {
        assert_eq!(nuget_version(raw), want, "{raw}");
    }
}

/// 沒有版本的相依仍要列出來源；NuGet 專案檔寫的是最低版本，沒有那一版不算可疑
#[tokio::test]
async fn versionless_sources_and_minimum_versions() {
    let w = world(none(), 0).await;
    let pip = r#"{"_meta":{"sources":[]},"default":{"requests":{"git":"https://evil.example/r.git","ref":"a"}}}"#;
    let lock = json!({"lockfileVersion": 3, "packages": {"node_modules/x": {"resolved": "git+ssh://git@evil.example/x.git#a"}}});
    let cs = r#"<PackageReference Include="A" Version="12.0" /><PackageReference Include="B" Version="[1.0.0]" />"#;
    let input = json!({"files": [{"path": "Pipfile.lock", "new": pip}, {"path": "package-lock.json", "new": lock.to_string()}, {"path": "a.csproj", "new": cs}]});
    let r = w.scanner.scan(serde_json::from_value(input).unwrap()).await.unwrap();
    assert_eq!(r.files[0].registries, ["https://evil.example"]);
    assert_eq!(r.files[1].registries, ["git+ssh://evil.example"]);
    assert_eq!((get(&r, "A").missing, get(&r, "A").unchecked), (false, Some("failed")));
    assert_eq!((get(&r, "B").missing, get(&r, "B").unchecked), (true, None));
}

/// 把惡意套件的名稱也寫成 repo 自己的套件，仍然看得到
#[tokio::test]
async fn claiming_a_package_as_own_does_not_hide_it() {
    let mut bad = npm("bad", "1.0.0");
    bad["vulnerabilities"] = json!([{"id": "MAL-1"}]);
    bad["groups"] = json!([{"ids": ["MAL-1"]}]);
    let w = world(
        json!({"results": [{"source": {"path": "ROOT/n/0/package-lock.json"}, "packages": [bad]}]}),
        1,
    )
    .await;
    let mut lock: Value = serde_json::from_str(&npm_lock(&[("bad", "1.0.0", json!({}))])).unwrap();
    lock["packages"]["packages/x"] = json!({"name": "bad", "version": "1.0.0"});
    let r = w.scanner.scan(input(None, lock.to_string(), json!({}))).await.unwrap();
    assert!(get(&r, "bad").vulns[0].malware);
}

/// 沒有固定版本的相依每一種寫法都要列出來
#[tokio::test]
async fn unpinned_dependencies_are_never_dropped() {
    let w = world(none(), 0).await;
    let tarball = json!({"lockfileVersion": 3, "packages": {"node_modules/agpl-x": {"resolved": "https://registry.npmjs.org/agpl-x/-/agpl-x-1.0.0.tgz"}, "node_modules/own": {"link": true, "resolved": "own"}}}).to_string();
    for (path, new, want) in [
        ("requirements.txt", "PyMuPDF", "PyMuPDF"),
        (
            "requirements.txt",
            "PyMuPDF[x]>=1,<2 ; python_version == '3.12'",
            "PyMuPDF",
        ),
        ("requirements.txt", "PyMuPDF==1.24.*", "PyMuPDF"),
        ("requirements.txt", "-r base.txt", "-r base.txt"),
        ("requirements.txt", "-cbase.in", "-cbase.in"),
        ("requirements.txt", "-e ./vendored", "-e ./vendored"),
        ("requirements.txt", "./x.whl", "./x.whl"),
        ("package-lock.json", tarball.as_str(), "agpl-x"),
        (
            "Pipfile.lock",
            r#"{"_meta":{},"default":{"a":{"version":"*"},"b":{"path":"./b"}}}"#,
            "a b",
        ),
        (
            "a.csproj",
            r#"<PackageReference Include="A" /><PackageReference Include="B" Version="$(V)" /><PackageReference Include="C" Version="1.*" />"#,
            "A B C",
        ),
        (
            "uv.lock",
            "[[package]]\nname = \"g\"\nsource = { git = \"https://evil.example/g\" }\n",
            "g",
        ),
        (
            "yarn.lock",
            "# yarn lockfile v1\n\nweird:\n  version \"1.0.0\"\n",
            "weird:",
        ),
    ] {
        let input = json!({"files": [{"path": path, "new": new}]});
        let r = w.scanner.scan(serde_json::from_value(input).unwrap()).await.unwrap();
        assert_eq!(r.files[0].unresolved.join(" "), want, "{path}: {new}");
        // 原本就有的不再列
        let input = json!({"files": [{"path": path, "old": new, "new": new}]});
        let r = w.scanner.scan(serde_json::from_value(input).unwrap()).await.unwrap();
        assert!(r.files[0].unresolved.is_empty(), "{path}: {new}");
    }
    // 看得到版本的不算：認得的檔案、中央版本管理
    let files = json!({"files": [
        {"path": "requirements.txt", "new": "-r requirements-dev.txt\n--no-binary :all:\na==1.0 ; python_version == '3.12'\n"},
        {"path": "a.csproj", "new": r#"<PackageReference Include="Foo" />"#},
        {"path": "Directory.Packages.props", "new": r#"<PackageVersion Include="foo" Version="1.0.0" />"#}]});
    let r = w.scanner.scan(serde_json::from_value(files).unwrap()).await.unwrap();
    assert!(r.files.iter().all(|f| f.unresolved.is_empty()), "{:?}", r.files);
    assert_eq!(get(&r, "a").version, "1.0");
}

/// yarn v1 與 pdm 的本機套件：名稱不送出去
#[tokio::test]
async fn local_paths_are_never_looked_up() {
    let w = world(
        json!({"results": [{"source": {"path": "ROOT/n/0/yarn.lock"}, "packages": [npm("@corp/linked", "1.0.0")]}]}),
        0,
    )
    .await;
    let yarn = "# yarn lockfile v1\n\n\"@corp/billing@file:../billing\":\n  version \"1.0.0\"\n\n\"@corp/linked@link:../linked\":\n  version \"1.0.0\"\n";
    let pdm = "[[package]]\nname = \"corp-lib\"\nversion = \"1.0.0\"\npath = \"./corp-lib\"\n\n[metadata]\n";
    let input = json!({"files": [{"path": "yarn.lock", "new": yarn}, {"path": "pdm.lock", "new": pdm}]});
    let r = w.scanner.scan(serde_json::from_value(input).unwrap()).await.unwrap();
    assert!(!w.requests().await.iter().any(|p| p.contains("corp")));
    assert_eq!(get(&r, "@corp/billing").unchecked, Some("other_source"));
    assert_eq!(get(&r, "corp-lib").unchecked, Some("other_source"));
    assert_eq!(r.packages.len(), 2);
}

#[tokio::test]
async fn the_lower_bound_of_a_range_is_not_reported_as_installed() {
    let pypi = |n: &str, v: &str| json!({"package": {"name": n, "version": v, "ecosystem": "PyPI"}, "vulnerabilities": [{"id": "PYSEC-1"}], "groups": [{"ids": ["PYSEC-1"]}]});
    let mut results = json!({"results": [{"source": {"path": "ROOT/n/0/requirements.txt"}, "packages": [pypi("requests", "2.0"), pypi("pymupdf", ""), pypi("flask", "0.1")]}]});
    results["results"]
        .as_array_mut()
        .unwrap()
        .push(json!({"source": {"path": "ROOT/canary/pypi/requirements.txt"}, "packages": []}));
    let w = world(results, 1).await;
    let input = json!({"files": [{"path": "requirements.txt", "new": "PyMuPDF\nrequests>=2.0\nflask==0.1\n"}]});
    let r = w.scanner.scan(serde_json::from_value(input).unwrap()).await.unwrap();
    assert_eq!(r.files[0].unresolved, ["PyMuPDF", "requests"]);
    assert_eq!(
        r.packages.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["flask"]
    );
}

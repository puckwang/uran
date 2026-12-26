//! lockfile 的解析與來源判斷 (含偽裝成官方網址的變形)

use cressida::lockfile::*;

fn entry<'a>(lock: &'a Lock, name: &str) -> &'a Entry {
    lock.entries
        .iter()
        .find(|e| e.name == name)
        .unwrap_or_else(|| panic!("{name} in {lock:?}"))
}

#[test]
fn file_names_pick_the_parser() {
    for (path, kind) in [
        ("web/package-lock.json", Some(Kind::PackageLock)),
        ("a/b/Cargo.lock", Some(Kind::Cargo)),
        ("requirements-dev.txt", Some(Kind::Requirements)),
        ("src/App/App.csproj", Some(Kind::NugetXml)),
        ("Directory.Packages.props", Some(Kind::NugetXml)),
        ("package.json", None),
        ("package-lock.json/readme.md", None),
        ("notes.txt", None),
    ] {
        assert_eq!(Kind::of(path), kind, "{path}");
    }
}

#[test]
fn package_lock_v3() {
    let lock = parse(
        Kind::PackageLock,
        r#"{"lockfileVersion":3,"packages":{
          "":{"dependencies":{"a":"^1"},"devDependencies":{"tool":"1"}},
          "node_modules/a":{"version":"1.2.0","resolved":"https://registry.npmjs.org/a/-/a-1.2.0.tgz","integrity":"sha512-x","license":"MIT","dependencies":{"b":"*"}},
          "node_modules/b":{"version":"2.0.0","hasInstallScript":true},
          "node_modules/a/node_modules/@s/c":{"version":"3.0.0","dev":true},
          "node_modules/alias":{"name":"real","version":"1.0.0"},
          "node_modules/ws":{"link":true,"resolved":"packages/ws"},
          "packages/ws":{"version":"0.0.0","dependencies":{"alias":"1"}}}}"#,
    )
    .unwrap();
    assert_eq!(lock.entries.len(), 4);
    let a = entry(&lock, "a");
    assert_eq!((a.version.as_str(), a.license.as_deref()), ("1.2.0", Some("MIT")));
    assert!(entry(&lock, "b").script && entry(&lock, "@s/c").dev);
    assert_eq!(entry(&lock, "real").version, "1.0.0");
    assert_eq!(lock.via().get("b"), Some(&"a"));
    assert!(lock.direct.contains("tool") && lock.direct.contains("alias"));
}

#[test]
fn package_lock_v1_reads_nested_and_git() {
    let lock = parse(
        Kind::PackageLock,
        r#"{"lockfileVersion":1,"dependencies":{
          "a":{"version":"1.0.0","dependencies":{"b":{"version":"2.0.0"}}},
          "g":{"version":"git+ssh://git@github.com/x/y.git#abc"},
          "z":{"version":"npm:real@3.0.0"}}}"#,
    )
    .unwrap();
    assert_eq!(entry(&lock, "b").version, "2.0.0");
    assert!(entry(&lock, "g").source.as_deref().unwrap().starts_with("git+ssh"));
    assert_eq!(entry(&lock, "real").version, "3.0.0");
}

#[test]
fn yarn_v1_and_berry() {
    let v1 = "# yarn lockfile v1\n\n\"@s/a@^1.0\", \"@s/a@^1.1\":\n  version \"1.1.0\"\n  resolved \"https://registry.yarnpkg.com/@s/a/-/a-1.1.0.tgz#abc\"\n  integrity sha512-x\n  dependencies:\n    b \"^2\"\n\nfoo@npm:bar@1:\n  version \"1.0.0\"\n";
    let lock = parse(Kind::Yarn, v1).unwrap();
    let a = entry(&lock, "@s/a");
    assert_eq!(a.version, "1.1.0");
    assert_eq!(
        a.source.as_deref(),
        Some("https://registry.yarnpkg.com/@s/a/-/a-1.1.0.tgz")
    );
    assert_eq!(a.deps, ["b"]);
    assert_eq!(entry(&lock, "bar").version, "1.0.0");

    let berry = "__metadata:\n  version: 8\n\n\"a@npm:^1.0\":\n  version: 1.1.0\n  resolution: \"a@npm:1.1.0\"\n  checksum: 10c0/ff\n\n\"me@workspace:.\":\n  version: 0.0.0-use.local\n  resolution: \"me@workspace:.\"\n\n\"g@https://evil.example/g.tgz\":\n  version: 1.0.0\n  resolution: \"g@https://evil.example/g.tgz\"\n";
    let lock = parse(Kind::Yarn, berry).unwrap();
    assert_eq!(lock.entries.len(), 2, "{lock:?}");
    assert_eq!(entry(&lock, "a").version, "1.1.0");
    assert_eq!(entry(&lock, "g").source.as_deref(), Some("https://evil.example/g.tgz"));
}

#[test]
fn pnpm_packages_section() {
    let raw = "lockfileVersion: '9.0'\n\nimporters:\n  .:\n    dependencies:\n      x:\n        version: 1.0.0\n\npackages:\n\n  '@s/a@1.0.0':\n    resolution: {integrity: sha512-x}\n\n  b@2.0.0(c@1):\n    resolution: {tarball: https://evil.example/b.tgz, integrity: sha512-y}\n\nsnapshots:\n\n  b@2.0.0: {}\n";
    let lock = parse(Kind::Pnpm, raw).unwrap();
    assert_eq!(lock.entries.len(), 2);
    assert!(entry(&lock, "@s/a").hashes.contains("sha512-x"));
    assert_eq!(entry(&lock, "b").version, "2.0.0");
    assert_eq!(entry(&lock, "b").source.as_deref(), Some("https://evil.example/b.tgz"));
}

#[test]
fn toml_locks() {
    let cargo = "[[package]]\nname = \"me\"\nversion = \"0.1.0\"\ndependencies = [\"serde 1.0.1\"]\n\n[[package]]\nname = \"serde\"\nversion = \"1.0.1\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"ff\"\ndependencies = [\"serde_derive\"]\n\n[[package]]\nname = \"serde_derive\"\nversion = \"1.0.1\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n";
    let lock = parse(Kind::Cargo, cargo).unwrap();
    assert_eq!(lock.entries.len(), 2);
    assert_eq!(lock.via().get("serde_derive"), Some(&"serde"));

    let uv = "[[package]]\nname = \"me\"\nversion = \"0\"\nsource = { virtual = \".\" }\ndependencies = [{ name = \"requests\" }]\n\n[[package]]\nname = \"requests\"\nversion = \"2.0\"\nsource = { registry = \"https://pypi.org/simple\" }\nsdist = { url = \"u\", hash = \"sha256:aa\" }\nwheels = [{ url = \"u\", hash = \"sha256:bb\" }]\n";
    let lock = parse(Kind::Uv, uv).unwrap();
    assert_eq!(entry(&lock, "requests").hashes.len(), 2);
    assert!(lock.direct.contains("requests"));

    let poetry = "[[package]]\nname = \"A_b\"\nversion = \"1\"\nfiles = [{file = \"f\", hash = \"sha256:aa\"}]\n\n[package.dependencies]\nc = \"*\"\n\n[[package]]\nname = \"C\"\nversion = \"2\"\n";
    let lock = parse(Kind::Poetry, poetry).unwrap();
    assert_eq!(lock.direct.iter().collect::<Vec<_>>(), ["A_b"]);

    assert!(parse(Kind::Cargo, "not = [toml").is_err());
}

#[test]
fn python_lists() {
    let raw = "--index-url https://evil.example/simple\n-r other.txt\nrequests[socks]==2.31.0 \\\n    --hash=sha256:aa\nflask>=2\nx @ https://evil.example/x.whl\n";
    let lock = parse(Kind::Requirements, raw).unwrap();
    assert_eq!(lock.entries.len(), 1);
    assert_eq!(
        (lock.entries[0].name.as_str(), lock.entries[0].version.as_str()),
        ("requests", "2.31.0")
    );
    assert!(lock.entries[0].hashes.contains("sha256:aa"));
    assert_eq!(lock.registries.len(), 2);
    assert!(!plain_requirements(raw).contains("other.txt"));
    assert!(!plain_requirements("  -r/proc/self/environ\n").contains("proc"));

    let pip = r#"{"_meta":{"sources":[{"url":"https://pypi.org/simple"}]},"default":{"a":{"version":"==1.0","hashes":["sha256:aa"]}},"develop":{"b":{"version":"==2"}}}"#;
    let lock = parse(Kind::Pipfile, pip).unwrap();
    assert_eq!(entry(&lock, "a").version, "1.0");
    assert!(entry(&lock, "b").dev);
}

#[test]
fn nuget_lock_and_project_files() {
    let raw = r#"{"version":1,"dependencies":{"net8.0":{"A":{"type":"Direct","resolved":"1.0.0","contentHash":"x","dependencies":{"B":"2"}},"B":{"type":"Transitive","resolved":"2.0.0"},"mine":{"type":"Project"}}}}"#;
    let lock = parse(Kind::NugetLock, raw).unwrap();
    assert_eq!(lock.entries.len(), 2);
    assert_eq!(lock.via().get("B"), Some(&"A"));

    let xml = r#"<Project><!-- <PackageReference Include="Old" Version="1.0" /> --><ItemGroup>
      <PackageReference Include="A" Version="1.2.3" />
      <PackageReference Version='[2.0.0]' Include='B'></PackageReference>
      <PackageReference Include="C"><PrivateAssets>all</PrivateAssets><Version>3.0.0</Version></PackageReference>
      <PackageReference Include="NoVersion" /><PackageReference Include="D" Version="4.*" />
      <PackageReference Include="E" Version="$(EVersion)" /></ItemGroup></Project>"#;
    let lock = parse(Kind::NugetXml, xml).unwrap();
    let got: Vec<_> = lock
        .entries
        .iter()
        .map(|e| (e.name.as_str(), e.version.as_str()))
        .collect();
    assert_eq!(got, [("A", "1.2.3"), ("B", "2.0.0"), ("C", "3.0.0")]);
    let round = parse(Kind::NugetLock, &as_nuget_lock(&lock)).unwrap();
    assert_eq!(round.entries.len(), 3);
}

#[test]
fn manifest_must_agree_with_the_lock() {
    let lock = r#"{"packages":{"":{"dependencies":{"a":"^1","evil":"1"}}}}"#;
    assert_eq!(
        manifest_mismatch(r#"{"dependencies":{"a":"^1"}}"#, lock).unwrap(),
        ["evil"]
    );
    assert_eq!(
        manifest_mismatch(r#"{"dependencies":{"a":"^2","evil":"1"}}"#, lock).unwrap(),
        ["a"]
    );
    assert!(
        manifest_mismatch(r#"{"dependencies":{"a":"^1","evil":"1"}}"#, lock)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn look_alike_urls_are_not_official() {
    let portia = ["https://portia:8443".to_string()];
    let private = ["https://git.example/api/npm".to_string()];
    let of = |url: &str| {
        let e = Entry {
            name: "lodash".into(),
            version: "4.17.21".into(),
            source: Some(url.into()),
            ..Entry::default()
        };
        origin(Eco::Npm, &e, &portia, &private)
    };
    assert_eq!(
        of("https://registry.npmjs.org/lodash/-/lodash-4.17.21.tgz"),
        Origin::Official
    );
    assert_eq!(
        of("https://REGISTRY.npmjs.org/lodash/-/lodash-4.17.21.tgz"),
        Origin::Official
    );
    assert_eq!(
        of("https://portia:8443/npm/lodash/-/lodash-4.17.21.tgz"),
        Origin::Portia
    );
    assert_eq!(of("https://git.example/api/npm/lodash.tgz"), Origin::Private);
    for other in [
        "http://registry.npmjs.org/lodash/-/lodash-4.17.21.tgz",
        "https://registry.npmjs.org@evil.example/lodash/-/lodash-4.17.21.tgz",
        "https://registry.npmjs.org.evil.example/lodash/-/lodash-4.17.21.tgz",
        "https://registry.npmjs.org:8443/lodash/-/lodash-4.17.21.tgz",
        "https://user@registry.npmjs.org/lodash/-/lodash-4.17.21.tgz",
        "https://portia:9443/npm/lodash/-/lodash-4.17.21.tgz",
        "https://git.example/api/npm-evil/lodash.tgz",
        "https://git.example/api/npm/../other/lodash.tgz",
        "git+ssh://git@github.com/lodash/lodash.git#abc",
        "file:../lodash.tgz",
        "not a url",
    ] {
        assert!(matches!(of(other), Origin::Other(_)), "{other}: {:?}", of(other));
    }
    for wrong in [
        "https://registry.npmjs.org/evil/-/evil-4.17.21.tgz",
        "https://registry.npmjs.org/lodash/-/lodash-4.17.20.tgz",
        "https://registry.npmjs.org/lodash/../evil/-/evil-1.0.0.tgz",
        "https://registry.npmjs.org/evil/-/evil-1.0.0.tgz?x=/lodash/-/lodash-4.17.21.tgz",
    ] {
        assert!(matches!(of(wrong), Origin::WrongPackage(_)), "{wrong}: {:?}", of(wrong));
    }
    // 不顯示網址裡的帳號密碼
    assert_eq!(
        of("https://u:secret@evil.example/x.tgz?token=t"),
        Origin::Other("https://evil.example".into())
    );
}

#[test]
fn names_are_compared_the_way_each_registry_does() {
    assert_eq!(Eco::Pypi.key("Foo._-Bar"), "foo-bar");
    assert_eq!(Eco::Nuget.key("Newtonsoft.Json"), "newtonsoft.json");
    assert_eq!(Eco::Npm.key("A"), "A");
}

/// 讀不出套件的內容不能當成「沒有套件」
#[test]
fn unrecognized_contents_are_errors_not_empty_lockfiles() {
    for path in [
        "package-lock.json",
        "yarn.lock",
        "pnpm-lock.yaml",
        "bun.lock",
        "Cargo.lock",
        "uv.lock",
        "poetry.lock",
        "pdm.lock",
        "Pipfile.lock",
        "packages.lock.json",
    ] {
        let kind = Kind::of(path).unwrap();
        for raw in [
            "",
            "{}",
            "[]",
            "evil@1.0.0:\n  version \"1.0.0\"\n",
            "a = 1\n",
            "\u{feff}garbage",
        ] {
            assert!(parse(kind, raw).is_err(), "{path}: {raw:?}");
        }
    }
    assert!(parse(Kind::of("requirements.txt").unwrap(), "").is_ok());
}

#[test]
fn pnpm_before_version_6_uses_another_key_format() {
    let raw = "lockfileVersion: 5.4\n\npackages:\n\n  /@s/a/1.0.0_react@17.0.2:\n    resolution: {integrity: sha512-x}\n\n  /my_lib/2.0.0:\n    resolution: {integrity: sha512-y}\n\n  github.com/evil/x/abc:\n    resolution: {tarball: https://codeload.github.com/evil/x}\n";
    let lock = parse(Kind::Pnpm, raw).unwrap();
    let got: Vec<_> = lock
        .entries
        .iter()
        .map(|e| (e.name.as_str(), e.version.as_str()))
        .collect();
    assert_eq!(got[..2], [("@s/a", "1.0.0"), ("my_lib", "2.0.0")]);
    assert!(matches!(origin(Eco::Npm, &lock.entries[2], &[], &[]), Origin::Other(_)));
}

/// 沒有版本的 Python 相依 (直接從 git、網址安裝) 不能不見
#[test]
fn python_urls_are_reported_in_every_form() {
    let pip = r#"{"_meta":{"sources":[]},"default":{"requests":{"git":"https://evil.example/r.git","ref":"a"},"w":{"file":"https://evil.example/w.whl"}}}"#;
    assert_eq!(
        parse(Kind::Pipfile, pip)
            .unwrap()
            .entries
            .iter()
            .filter(|e| e.source.is_some())
            .count(),
        2
    );
    for line in [
        "git+https://evil.example/x.git#egg=requests",
        "https://evil.example/x.whl",
        "-e git+https://evil.example/x.git",
        "--editable=git+https://evil.example/x.git",
        "requests @ https://evil.example/x.whl ; python_version > '3'",
        "requests@git+https://evil.example/x.git",
        "requests[a]@https://evil.example/x==1.whl",
        "-r https://evil.example/requirements.txt",
        "--extra-index-url=https://evil.example/simple",
        "-i https://evil.example/simple",
        "\u{4e2d}https://evil.example/x.whl",
    ] {
        let lock = parse(Kind::Requirements, line).unwrap();
        assert!(lock.entries.is_empty(), "{line}");
        let found = lock.registries.iter().any(|r| {
            let e = Entry {
                source: Some(r.clone()),
                ..Entry::default()
            };
            matches!(origin(Eco::Pypi, &e, &[], &[]), Origin::Other(o) if o.ends_with("https://evil.example"))
        });
        assert!(found, "{line}: {:?}", lock.registries);
    }
    let comment = parse(
        Kind::Requirements,
        "# https://evil.example\na==1.0  # via https://evil.example\n",
    )
    .unwrap();
    assert!(comment.registries.is_empty() && comment.entries.len() == 1);
}

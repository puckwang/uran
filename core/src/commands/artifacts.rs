//! Artifact 與專案網站 (`docs/web/artifacts.md`)：`show_artifact` 把 Agent 自己資料夾內的檔案複製一份到
//! `~/.uran/artifacts/<id>/<版本>`，WebUI 讀出來放進隔離的網域顯示；`show_site` 只記下 port 與路徑，
//! 使用者打開時才由 [`super::browser_view`] 啟動瀏覽器。
//!
//! 內容由 agent 決定 (不可信)：core 不解讀，也不掛進任何容器。

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde::Deserialize;
use serde_json::{Value, json};
use uran_web_proto::artifacts::{
    ARTIFACT_PART, ArtifactKind, ArtifactList, ArtifactPart, ArtifactRead, ArtifactVersion, ArtifactView, SiteUrl,
};
use uran_web_proto::chats::ChatId;

use super::daemon::ContainerExec;
use super::threads::{Origin, args, audit_first, caller};
use super::web::{Masker, OpResult, internal, to_value};
use super::{Context, chat, handoff};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::sanitize;
use crate::tasks::Store;
use crate::tasks::artifacts::{MAX_TOTAL, New};
use crate::tasks::chats;

/// 一版的上限 (bytes)
const MAX_BYTES: usize = 5 * 1024 * 1024;

/// 寫檔、清理不交錯
fn lock() -> MutexGuard<'static, ()> {
    static FILES: Mutex<()> = Mutex::new(());
    FILES.lock().unwrap_or_else(|e| e.into_inner())
}

fn dir(home: &Home) -> PathBuf {
    home.path(home::ARTIFACTS)
}

fn file(home: &Home, id: &str, version: u64) -> PathBuf {
    dir(home).join(id).join(version.to_string())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArtifactArgs {
    path: String,
    title: Option<String>,
}

/// `show_artifact`。`container` 是送出請求的容器，檔案在裡面以 agent 的身分讀取
pub fn show(
    store: &Store,
    home: &Home,
    cfg: &Config,
    from: &Origin,
    (container, exec): (&str, &ContainerExec),
    secrets: &[String],
    a: Value,
) -> Result<Value> {
    let a: ArtifactArgs = args(a)?;
    let c = caller(store, cfg, from.agent, from.session, from.source)?;
    let bad = |why: &str| Error::new(format!("{:?} was not shown: {why}", a.path));
    let name = handoff::own_path(&a.path).map_err(bad)?;
    let kind = ArtifactKind::of(name).ok_or_else(|| bad("only .html, .svg, .md and .mmd files can be shown"))?;
    if a.path.split('/').any(handoff::is_credentials) {
        return Err(bad("the name is one of credentials or environment files"));
    }
    if sanitize::leaks_secret(&a.path, secrets) {
        return Err(Error::new("the path contains a secret; nothing was shown"));
    }
    let title = a.title.as_deref().map(|t| {
        // 同 set_title：秘密遮蔽，看不見的字元與第一行以外去掉
        let t = chats::title_of(&chat::masked_title(t));
        if t.is_empty() || t.chars().count() > chats::MAX_AGENT_TITLE {
            return Err(Error::new(format!(
                "title must be 1 to {} characters on one line",
                chats::MAX_AGENT_TITLE
            )));
        }
        Ok(t)
    });
    let title = title.transpose()?;
    let body = handoff::read_own(exec, container, from.agent, &a.path, MAX_BYTES)
        .ok_or_else(|| bad("it must be a readable regular file in your own folder, with no symlink in its path"))?;
    if body.len() > MAX_BYTES {
        return Err(bad("it is larger than 5 MiB"));
    }
    let text = String::from_utf8(body).map_err(|_| bad("it is not UTF-8 text"))?;
    let text = Masker::new(secrets).redact(&text);
    let sha256 = crate::assets::sha256_hex(text.as_bytes());
    let new = New {
        chat: &c.chat.id,
        path: &a.path,
        name,
        title: title.as_deref(),
        bytes: text.len() as u64,
        sha256: &sha256,
    };
    let _g = lock();
    let added = store.artifact_add(&chat::new_uuid()?, &new, MAX_TOTAL)?;
    for (id, v) in &added.gone {
        remove(&file(home, id, *v));
    }
    let path = file(home, &added.id, added.version);
    // 登記後、寫檔前中斷過的：同樣的內容再交一次時補寫
    if added.changed || std::fs::symlink_metadata(&path).is_err() {
        audit_first(
            home,
            &c.agent,
            json!({"action": "artifact", "chat": c.chat.id, "artifact": added.id, "version": added.version,
                   "name": name, "bytes": text.len(), "sha256": sha256}),
        )
        .and_then(|()| write(home, &path, text.as_bytes()))
        .inspect_err(|_| {
            let _ = store.artifact_drop(&added.id, added.version);
            remove(&path);
        })?;
    }
    Ok(
        json!({"artifact": added.id, "version": added.version, "title": added.title, "name": name, "kind": kind,
               "note": "The user sees a card and opens it when they want. This is a copy: call show_artifact again after you change the file."}),
    )
}

fn write(home: &Home, path: &Path, body: &[u8]) -> Result<()> {
    home::ensure_private_dir(&dir(home))?;
    home::ensure_private_dir(path.parent().ok_or_else(|| Error::new("no artifact folder"))?)?;
    home::write_new_private(path, body)
}

/// 刪除一版的檔案，目錄空了也刪除；刪不掉的留給 [`prune`]
fn remove(path: &Path) {
    let _ = std::fs::remove_file(path);
    if let Some(d) = path.parent() {
        let _ = std::fs::remove_dir(d);
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SiteArgs {
    port: u16,
    #[serde(default)]
    path: String,
}

/// `show_site`：對話頁由結果顯示卡片
pub fn site(store: &Store, home: &Home, cfg: &Config, from: &Origin, a: Value) -> Result<Value> {
    let a: SiteArgs = args(a)?;
    let c = caller(store, cfg, from.agent, from.session, from.source)?;
    if !a.path.is_empty() && !a.path.starts_with('/') {
        return Err(Error::new("path must start with /"));
    }
    let site = SiteUrl::parse(&format!("{}{}", a.port, a.path)).map_err(|_| {
        Error::new("port must be 1 to 65535, and path at most 1000 visible ASCII characters (percent-encode others)")
    })?;
    audit_first(
        home,
        &c.agent,
        json!({"action": "site", "chat": c.chat.id, "port": a.port}),
    )?;
    Ok(json!({"site": site,
        "note": "The user sees a card and opens it when they want. Keep the server running (uran-bg) until they are done."}))
}

/// `chats.artifacts`
pub(super) fn list(ctx: &Context, id: &ChatId) -> OpResult {
    let store = Store::open(&ctx.home).map_err(internal)?;
    let artifacts = store
        .artifacts(id.as_str())
        .map_err(internal)?
        .into_iter()
        .filter_map(|a| {
            Some(ArtifactView {
                kind: ArtifactKind::of(&a.name)?,
                id: a.id,
                title: a.title,
                name: a.name,
                versions: a
                    .versions
                    .iter()
                    .map(|v| ArtifactVersion {
                        version: v.version,
                        bytes: v.bytes,
                        created_ms: v.created_ms,
                    })
                    .collect(),
            })
        })
        .collect();
    to_value(ArtifactList { artifacts })
}

/// `chats.artifact`
pub(super) fn part(ctx: &Context, a: &ArtifactRead) -> OpResult {
    let gone = || {
        to_value(ArtifactPart {
            data: String::new(),
            parts: 0,
        })
    };
    let (id, version) = (a.id.as_str(), a.version.get());
    let store = Store::open(&ctx.home).map_err(internal)?;
    if !store.artifact_exists(id, version).map_err(internal)? {
        return gone();
    }
    let mut body = Vec::new();
    let read = home::open_nofollow(&file(&ctx.home, id, version))
        .map(|mut f| std::io::Read::read_to_end(&mut f, &mut body).is_ok());
    if !matches!(read, Ok(true)) {
        return gone();
    }
    // 空的檔案也有一段
    let parts = body.len().div_ceil(ARTIFACT_PART).max(1);
    let n = a.part as usize;
    if n >= parts {
        return Err("the artifact has no such part".into());
    }
    let end = body.len().min((n + 1) * ARTIFACT_PART);
    to_value(ArtifactPart {
        data: sanitize::base64(&body[n * ARTIFACT_PART..end]),
        parts: parts as u32,
    })
}

/// 刪除對話已刪除的，以及資料庫沒有的檔案
pub fn prune(home: &Home, store: &Store) -> Result<()> {
    let _g = lock();
    home::ensure_private_dir(&dir(home))?;
    let keep: std::collections::HashSet<PathBuf> = store
        .artifacts_prune()?
        .iter()
        .map(|(id, v)| file(home, id, *v))
        .collect();
    let list = |d: &Path| -> Result<Vec<PathBuf>> {
        std::fs::read_dir(d)
            .map_err(|e| Error::io(d.display(), e))?
            .map(|e| e.map(|e| e.path()).map_err(|e| Error::io(d.display(), e)))
            .collect()
    };
    for d in list(&dir(home))? {
        if !keep.iter().any(|k| k.starts_with(&d)) {
            crate::assets::remove_tree(&d)?;
            continue;
        }
        for p in list(&d)?.iter().filter(|p| !keep.contains(*p)) {
            crate::assets::remove_tree(p)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::artifacts::{MAX_PER_CHAT, MAX_VERSIONS};
    use uran_web_proto::wire::Id;

    const SESSION: &str = "0123456789abcdef";
    const SECRET: &str = "registered-secret-0123456789";

    struct Fix {
        _tmp: tempfile::TempDir,
        ctx: Context,
        store: Store,
        chat: String,
        ip: String,
    }

    fn fix() -> Fix {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::default();
        cfg.agents.insert("main".into(), Default::default());
        cfg.save(&home).unwrap();
        let store = Store::open(&home).unwrap();
        let ip = crate::agents::ip_of(&cfg.environments, "default").unwrap();
        let mut f = Fix {
            _tmp: tmp,
            ctx: Context::for_test(home, cfg),
            store,
            chat: String::new(),
            ip,
        };
        f.chat = f.new_chat();
        f
    }

    impl Fix {
        /// 新的對話，並讓它成為 [`SESSION`] 的回合
        fn new_chat(&self) -> String {
            let id = chat::new_uuid().unwrap();
            self.store
                .chat_create(&id, "main", "default", "web", None, "t")
                .unwrap();
            chat::fake_turn_for_test("main", SESSION, &id, "default");
            id
        }

        fn from(&self) -> Origin<'_> {
            Origin {
                agent: "main",
                session: SESSION,
                source: Some(&self.ip),
            }
        }

        fn show(&self, a: Value, body: &[u8]) -> Result<Value> {
            let body = body.to_vec();
            let exec = move |c: &str, argv: &[String]| {
                assert_eq!((c, argv[7].as_str()), ("uran-agent", "main"));
                Some(body.clone())
            };
            let secrets = [SECRET.to_string()];
            show(
                &self.store,
                &self.ctx.home,
                &self.ctx.cfg,
                &self.from(),
                ("uran-agent", &exec),
                &secrets,
                a,
            )
        }

        fn site(&self, a: Value) -> Result<Value> {
            site(&self.store, &self.ctx.home, &self.ctx.cfg, &self.from(), a)
        }

        fn part(&self, id: &str, version: u64, part: u64) -> std::result::Result<(Vec<u8>, u64), String> {
            let a = ArtifactRead {
                id: ChatId::parse(id).unwrap(),
                version: Id::new(version).unwrap(),
                part,
            };
            super::part(&self.ctx, &a).map(|v| {
                let data = crate::tls::base64_decode(v["data"].as_str().unwrap()).unwrap();
                (data, v["parts"].as_u64().unwrap())
            })
        }

        fn list(&self) -> Value {
            list(&self.ctx, &ChatId::parse(&self.chat).unwrap()).unwrap()["artifacts"].take()
        }

        fn files(&self) -> usize {
            let Ok(d) = std::fs::read_dir(dir(&self.ctx.home)) else {
                return 0;
            };
            d.map(|d| std::fs::read_dir(d.unwrap().path()).unwrap().count()).sum()
        }

        fn log(&self) -> Vec<Value> {
            let Ok(d) = std::fs::read_dir(self.ctx.home.root.join(crate::audit::HOST_DIR)) else {
                return Vec::new();
            };
            d.flat_map(|e| {
                let text = std::fs::read_to_string(e.unwrap().path()).unwrap();
                text.lines()
                    .map(|l| serde_json::from_str(l).unwrap())
                    .collect::<Vec<Value>>()
            })
            .collect()
        }
    }

    #[test]
    fn the_same_file_becomes_a_new_version() {
        let f = fix();
        let a = f
            .show(json!({"path": "out/Report.HTML", "title": "訂單"}), b"<b>1</b>")
            .unwrap();
        assert_eq!(
            (&a["version"], &a["title"], &a["name"], &a["kind"]),
            (&json!(1), &json!("訂單"), &json!("Report.HTML"), &json!("html"))
        );
        let id = a["artifact"].as_str().unwrap();
        // 內容沒變：不另存；沒給標題時沿用
        let same = f.show(json!({"path": "out/Report.HTML"}), b"<b>1</b>").unwrap();
        assert_eq!(
            (&same["artifact"], &same["version"], &same["title"]),
            (&a["artifact"], &json!(1), &json!("訂單"))
        );
        let two = f.show(json!({"path": "out/Report.HTML"}), b"<b>2</b>").unwrap();
        assert_eq!((&two["artifact"], &two["version"]), (&a["artifact"], &json!(2)));
        // 檔案不見了 (登記後中斷)：同樣的內容再交一次就補寫
        std::fs::remove_file(file(&f.ctx.home, id, 2)).unwrap();
        assert_eq!(f.part(id, 2, 0).unwrap().1, 0);
        assert_eq!(
            f.show(json!({"path": "out/Report.HTML"}), b"<b>2</b>").unwrap()["version"],
            2
        );
        assert_eq!(f.part(id, 2, 0).unwrap().0, b"<b>2</b>");
        assert_eq!(f.part(id, 1, 0).unwrap(), (b"<b>1</b>".to_vec(), 1));
        assert_eq!(f.part(id, 2, 0).unwrap(), (b"<b>2</b>".to_vec(), 1));
        assert_eq!(f.part(id, 3, 0).unwrap().1, 0, "no such version");
        assert!(f.part(id, 2, 1).is_err());
        // 別的檔案另外一份，最近更新的在前；別的對話看不到
        f.show(json!({"path": "b.mmd"}), b"graph TD").unwrap();
        let l = f.list();
        assert_eq!((&l[0]["title"], &l[0]["kind"]), (&json!("b.mmd"), &json!("mermaid")));
        assert_eq!(l[1]["versions"][0]["version"], 2);
        assert_eq!(l[1]["versions"][1]["bytes"], 8);
        let other = f.new_chat();
        let c = f.show(json!({"path": "out/Report.HTML"}), b"<b>1</b>").unwrap();
        assert_ne!(c["artifact"], a["artifact"]);
        assert_eq!(f.store.artifacts(&other).unwrap().len(), 1);
        // 稽核：每一版一筆，補寫的另記一筆，沒有內容
        let log = f.log();
        let log: Vec<_> = log.iter().filter(|e| e["action"] == "artifact").collect();
        assert_eq!(log.len(), 5);
        let sha = crate::assets::sha256_hex(b"<b>1</b>");
        assert_eq!(
            (
                &log[0]["event"],
                &log[0]["via"],
                &log[0]["chat"],
                &log[0]["version"],
                &log[0]["sha256"]
            ),
            (&json!("chat"), &json!("agent"), &json!(f.chat), &json!(1), &json!(sha))
        );
        assert!(!log.iter().any(|e| e.to_string().contains("<b>")));
    }

    /// 不收的在讀檔之前擋下：路徑穿越、憑證檔、其他副檔名 (含大小寫與結尾變形)、含秘密的路徑
    #[test]
    fn paths_and_types_are_checked_before_reading() {
        let f = fix();
        let exec = |_: &str, _: &[String]| -> Option<Vec<u8>> { panic!("read") };
        for bad in [
            "",
            "../b/x.html",
            "a/../../b/x.html",
            "/etc/x.html",
            "./x.html",
            "a//x.html",
            "a\\x.html",
            "a\u{202e}.html",
            "a\n.html",
            "x.htm\u{200b}l",
            "x",
            "x.js",
            "x.html.exe",
            "x.html/",
            "x.html.",
            "html",
            ".env/x.html",
            "a/.Env.local/x.md",
            "secrets.json/x.md",
            "registered-secret-0123456789.html",
        ] {
            let at: (&str, &ContainerExec) = ("uran-agent", &exec);
            let r = show(
                &f.store,
                &f.ctx.home,
                &f.ctx.cfg,
                &f.from(),
                at,
                &[SECRET.into()],
                json!({"path": bad}),
            );
            let e = r.expect_err(bad).0;
            assert!(!e.contains(SECRET), "{e}");
        }
        assert!(f.show(json!({"path": "a.html", "title": " "}), b"x").is_err());
        assert!(f.show(json!({"path": "a.html", "chat": f.chat}), b"x").is_err());
        assert!(f.show(json!({"path": "a.html"}), b"\xff\xfe").is_err(), "not UTF-8");
        let big = vec![b'x'; MAX_BYTES + 1];
        assert!(f.show(json!({"path": "a.html"}), &big).is_err());
        assert!(
            f.show(json!({"path": "a.html"}), &big[1..]).is_ok(),
            "exactly the limit"
        );
        // 5 MiB = 10 段 512 KiB
        let id = f.list()[0]["id"].as_str().unwrap().to_string();
        let (last, parts) = f.part(&id, 1, 9).unwrap();
        assert_eq!((last.len(), parts), (ARTIFACT_PART, 10));
        assert!(f.part(&id, 1, 10).is_err());
    }

    /// 只有這段對話執行中的回合、來自它的 Environment 才能用
    #[test]
    fn only_the_calling_chat_turn_can_show() {
        let f = fix();
        let exec = |_: &str, _: &[String]| -> Option<Vec<u8>> { panic!("read") };
        for (agent, session, source) in [
            ("main", "", Some(f.ip.as_str())),
            ("main", "fedcba9876543210", Some(&f.ip)),
            ("other", SESSION, Some(&f.ip)),
            ("main", SESSION, None),
            ("main", SESSION, Some("10.231.0.99")),
        ] {
            let from = Origin { agent, session, source };
            let at: (&str, &ContainerExec) = ("uran-agent", &exec);
            let (s, h, c) = (&f.store, &f.ctx.home, &f.ctx.cfg);
            assert!(show(s, h, c, &from, at, &[], json!({"path": "a.html"})).is_err());
            assert!(site(s, h, c, &from, json!({"port": 80})).is_err());
        }
    }

    #[test]
    fn secrets_are_masked_and_other_characters_are_kept() {
        let f = fix();
        let body = format!("<p>{SECRET}</p>\u{202e}\r\n");
        let a = f.show(json!({"path": "a.html"}), body.as_bytes()).unwrap();
        let (shown, _) = f.part(a["artifact"].as_str().unwrap(), 1, 0).unwrap();
        assert_eq!(String::from_utf8(shown).unwrap(), "<p>[secret]</p>\u{202e}\r\n");
    }

    #[test]
    fn versions_and_artifacts_have_limits() {
        let f = fix();
        let mut id = String::new();
        for i in 1..=MAX_VERSIONS + 2 {
            let a = f.show(json!({"path": "a.html"}), i.to_string().as_bytes()).unwrap();
            assert_eq!(a["version"], i);
            id = a["artifact"].as_str().unwrap().into();
        }
        assert_eq!(f.files(), MAX_VERSIONS as usize);
        assert_eq!(f.part(&id, 2, 0).unwrap().1, 0, "the oldest are gone");
        assert_eq!(f.part(&id, 3, 0).unwrap().0, b"3");
        for i in 1..MAX_PER_CHAT {
            f.show(json!({"path": format!("{i}.md")}), b"x").unwrap();
        }
        assert!(f.show(json!({"path": "one-more.md"}), b"x").is_err());
        assert!(
            f.show(json!({"path": "1.md"}), b"y").is_ok(),
            "a new version still fits"
        );
    }

    /// 滿了只刪已封存對話的，最久沒更新的先刪；仍放不下時拒絕，什麼都不改
    #[test]
    fn a_full_area_drops_archived_chats_first() {
        let f = fix();
        let add = |chat: &str, path: &str, bytes: u64, max: u64| {
            let new = New {
                chat,
                path,
                name: "a.md",
                title: None,
                bytes,
                sha256: path,
            };
            f.store.artifact_add(&chat::new_uuid().unwrap(), &new, max)
        };
        let archived = f.new_chat();
        let old = add(&archived, "1", 60, 100).unwrap();
        assert!(add(&f.chat, "2", 60, 100).is_err(), "still open");
        assert_eq!(f.store.artifacts(&f.chat).unwrap(), []);
        f.store.chat_transition(&archived, chats::Transition::Close).unwrap();
        assert!(add(&f.chat, "3", 101, 100).is_err(), "larger than the area");
        assert_eq!(f.store.artifacts(&archived).unwrap().len(), 1, "nothing was dropped");
        let new = add(&f.chat, "2", 60, 100).unwrap();
        assert_eq!(new.gone, [(old.id, 1)]);
        assert_eq!(f.store.artifacts(&archived).unwrap(), []);
    }

    /// 清理：對話已刪除的、資料庫沒有的都刪除，其他留下
    #[test]
    fn prune_removes_what_no_chat_owns() {
        let f = fix();
        let a = f.show(json!({"path": "a.html"}), b"x").unwrap();
        let id = a["artifact"].as_str().unwrap();
        let root = dir(&f.ctx.home);
        std::fs::write(root.join(id).join("9"), "left over").unwrap();
        std::fs::create_dir(root.join("stray")).unwrap();
        prune(&f.ctx.home, &f.store).unwrap();
        assert_eq!((f.files(), root.join("stray").exists()), (1, false));
        f.store
            .artifact_add(
                &chat::new_uuid().unwrap(),
                &New {
                    chat: "gone",
                    path: "a.md",
                    name: "a.md",
                    title: None,
                    bytes: 1,
                    sha256: "x",
                },
                MAX_TOTAL,
            )
            .unwrap();
        prune(&f.ctx.home, &f.store).unwrap();
        assert_eq!(f.store.artifacts("gone").unwrap(), []);
        assert_eq!(f.part(id, 1, 0).unwrap().0, b"x");
    }

    /// 寫不進稽核就不收
    #[test]
    fn nothing_is_kept_without_an_audit_record() {
        let f = fix();
        let logs = f.ctx.home.root.join(crate::audit::HOST_DIR);
        let _ = crate::assets::remove_tree(&logs);
        std::fs::write(&logs, "not a directory").unwrap();
        assert!(f.show(json!({"path": "a.html"}), b"x").is_err());
        assert!(f.site(json!({"port": 80})).is_err());
        assert_eq!((f.files(), f.store.artifacts(&f.chat).unwrap()), (0, Vec::new()));
    }

    #[test]
    fn a_site_is_always_on_localhost() {
        let f = fix();
        let r = f.site(json!({"port": 5173, "path": "/orders?x=1"})).unwrap();
        assert_eq!(r["site"], "5173/orders?x=1");
        assert_eq!(f.site(json!({"port": 80})).unwrap()["site"], "80");
        for bad in [
            json!({}),
            json!({"port": 0}),
            json!({"port": 65536}),
            json!({"port": "80"}),
            json!({"port": 80, "path": "@evil.example/"}),
            json!({"port": 80, "path": ".evil.example"}),
            json!({"port": 80, "path": "/\\evil.example"}),
            json!({"port": 80, "path": "/a b"}),
            json!({"port": 80, "path": "/中"}),
            json!({"port": 80, "path": format!("/{}", "x".repeat(1024))}),
            json!({"port": 80, "url": "https://evil.example"}),
        ] {
            assert!(f.site(bad.clone()).is_err(), "{bad}");
        }
        let log = f.log();
        assert_eq!(log.iter().filter(|e| e["action"] == "site").count(), 2);
    }
}

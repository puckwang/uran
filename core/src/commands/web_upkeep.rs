//! WebUI 的設定維護：私有套件 registry (`upstreams.*`)、repo 登記的刪除 (`repos.remove`)、
//! 設定遷移 (`migrations.*`)。規則與 CLI 的 `uran package upstream`、`uran repo remove`、
//! `uran config migrate` 相同 (`docs/web/README.md`)。

use serde_json::json;
use uran_web_proto::Username;
use uran_web_proto::agents::{MirrorDelete, RepoRemove};
use uran_web_proto::registry::{
    UpstreamAdd, UpstreamAuth, UpstreamEcosystem, UpstreamOrder, UpstreamRemove, UpstreamView,
};
use uran_web_proto::settings::{MigrationApply, MigrationView};

use super::web::{
    Masker, OpResult, apply_settings, audit_first, internal, load_cfg, settings_lock, to_value, write_lock,
};
use super::{Context, policy};
use crate::cli::{Ecosystem, Service};
use crate::config::Config;
use crate::registry::{self, Auth, Upstream};
use crate::secrets;
use crate::tasks::Store;

fn eco(e: UpstreamEcosystem) -> Ecosystem {
    match e {
        UpstreamEcosystem::Npm => Ecosystem::Npm,
        UpstreamEcosystem::Nuget => Ecosystem::Nuget,
    }
}

fn auth(a: UpstreamAuth) -> Auth {
    match a {
        UpstreamAuth::None => Auth::None,
        UpstreamAuth::Basic => Auth::Basic,
        UpstreamAuth::Bearer => Auth::Bearer,
        UpstreamAuth::Apikey => Auth::Apikey,
    }
}

fn web_auth(a: Auth) -> UpstreamAuth {
    match a {
        Auth::None => UpstreamAuth::None,
        Auth::Basic => UpstreamAuth::Basic,
        Auth::Bearer => UpstreamAuth::Bearer,
        Auth::Apikey => UpstreamAuth::Apikey,
    }
}

fn err(e: crate::error::Error) -> String {
    crate::sanitize::terminal_safe(&e.0)
}

/// `upstreams.list`：同 `uran package upstream list` (沒有設定時列出預設的公有 registry)。不含憑證與 CA 的內容。
pub(super) fn upstreams_list(ctx: &Context) -> OpResult {
    let cfg = load_cfg(ctx)?;
    let mut out = Vec::new();
    for e in UpstreamEcosystem::ALL {
        let list = cfg.package.upstreams.list(eco(e)).map_err(internal)?;
        let public = registry::public_url(eco(e)).map_err(internal)?;
        if list.is_empty() {
            out.push(UpstreamView {
                ecosystem: e,
                position: 1,
                name: registry::PUBLIC.into(),
                url: public.into(),
                auth: UpstreamAuth::None,
                secret: None,
                credential_set: false,
                ca: false,
                allow_http: false,
                default: true,
            });
        }
        for (i, u) in list.iter().enumerate() {
            let secret = u.secret();
            let credential_set = secret
                .as_deref()
                .is_some_and(|s| secrets::path(&ctx.home, s).is_ok_and(|p| std::fs::symlink_metadata(p).is_ok()));
            out.push(UpstreamView {
                ecosystem: e,
                position: i as u32 + 1,
                name: u.name.clone(),
                url: u.url.clone().unwrap_or_else(|| public.into()),
                auth: web_auth(u.auth),
                secret,
                credential_set,
                ca: u.ca.is_some(),
                allow_http: u.allow_http,
                default: false,
            });
        }
    }
    to_value(out)
}

/// `upstreams.add`：放寬 (portia 連線到新的位址)。憑證先寫成秘密再存設定 (同 CLI)，寫入前加入遮蔽。
pub(super) fn upstreams_add(ctx: &Context, mask: &Masker, actor: &Username, a: &UpstreamAdd) -> OpResult {
    let (e, name) = (eco(a.ecosystem), a.name.as_str().to_string());
    let url = registry::check_url(e, &a.url, a.allow_http).map_err(err)?;
    if !registry::valid_name(&name) {
        return Err(format!(
            "invalid upstream name {name:?} (lowercase letters, digits and -; `public` is reserved)"
        ));
    }
    let up = Upstream {
        name: name.clone(),
        url: Some(url.clone()),
        auth: auth(a.auth),
        allow_http: a.allow_http,
        ca: a.ca.clone(),
    };
    let secret = up.secret();
    let credential = match (&secret, &a.credential) {
        (Some(_), Some(c)) => {
            policy::check_credential(up.auth, c.expose()).map_err(err)?;
            Some(c.expose().to_string())
        }
        (Some(_), None) => return Err(format!("auth {} needs a credential", up.auth.name())),
        (None, Some(_)) => return Err("auth none takes no credential".into()),
        (None, None) => None,
    };
    let (_g, _lock, cfg) = write_lock(ctx)?;
    if cfg.package.upstreams.private().any(|u| u.name == name) {
        return Err(format!("{name} already exists; remove it first or choose another name"));
    }
    // 存檔前的檢查 (上限、apikey 只限 NuGet 等) 先做：不通過時不留下秘密
    let mut check = cfg.clone();
    registry::add(check.package.upstreams.list_mut(e).map_err(err)?, up.clone());
    check.check().map_err(err)?;
    // 同名的秘密若已存在，是先前移除上游時沒刪掉的殘留 (上面已確認沒有同名的上游)。
    // 覆寫前先留下舊值：設定沒有存成時還原 (原本沒有或讀不到的刪除)
    let mut backup = None;
    if let (Some(secret), Some(value)) = (&secret, &credential) {
        audit_first(
            ctx,
            "settings_changed",
            Some(actor),
            json!({"key": "secret", "op": "set", "name": secret}),
        )?;
        mask.add(value);
        super::chat::add_secret(value);
        let old = secrets::get(&ctx.home, secret).ok().flatten();
        secrets::set(&ctx.home, secret, value).map_err(internal)?;
        backup = Some(SecretBackup {
            name: secret.clone(),
            old,
        });
    }
    let saved = apply_settings(
        ctx,
        cfg,
        actor,
        Service::Portia,
        json!({"key": "package.upstream", "op": "add", "ecosystem": e.name(), "name": name, "url": url,
               "auth": up.auth.name(), "allow_http": up.allow_http, "ca": up.ca.is_some(), "loosening": true}),
        |cfg| {
            registry::add(cfg.package.upstreams.list_mut(e).map_err(err)?, up);
            Ok(())
        },
    );
    // 「已存檔但重啟 portia 失敗」也是錯誤：這時設定已引用新的憑證，不可還原。讀不到設定時同樣保留
    if saved.is_err()
        && let Some(b) = backup
        && Config::load(&ctx.home).is_ok_and(|c| !c.package.upstreams.private().any(|u| u.name == name))
    {
        b.restore(&ctx.home);
    }
    saved
}

/// 覆寫前的秘密值 (`None`：原本沒有，或是讀不到的殘留)。
struct SecretBackup {
    name: String,
    old: Option<String>,
}

impl SecretBackup {
    /// 還原成覆寫前的值；原本沒有的刪除。失敗只記錄 (這個秘密沒有被設定引用)。
    fn restore(self, home: &crate::home::Home) {
        let r = match &self.old {
            Some(v) => secrets::set(home, &self.name, v),
            None => secrets::unset(home, &self.name),
        };
        if let Err(e) = r {
            dlog!("restore secret {}: {}", self.name, crate::sanitize::terminal_safe(&e.0));
        }
    }
}

/// `upstreams.remove`：私有上游移除後，它的套件名稱改由公有 registry 解析 (放寬，稽核記 `loosening`)。
/// 設定存檔後刪除不再使用的憑證。
pub(super) fn upstreams_remove(ctx: &Context, actor: &Username, a: &UpstreamRemove) -> OpResult {
    let (e, name) = (eco(a.ecosystem), a.name.as_str().to_string());
    let (_g, _lock, cfg) = write_lock(ctx)?;
    let (out, widens) = registry::remove(cfg.package.upstreams.list(e).map_err(err)?, &name).map_err(err)?;
    let result = apply_settings(
        ctx,
        cfg,
        actor,
        Service::Portia,
        json!({"key": "package.upstream", "op": "remove", "ecosystem": e.name(), "name": name, "loosening": widens}),
        |cfg| {
            *cfg.package.upstreams.list_mut(e).map_err(err)? = out;
            Ok(())
        },
    );
    // 設定已不再引用：刪除憑證 (存檔失敗時保留；重建 portia 失敗時設定已存檔)
    let saved = Config::load_readonly(&ctx.home)
        .map(|c| c.package.upstreams.private().all(|u| u.name != name))
        .unwrap_or(false);
    if saved && name != registry::PUBLIC {
        secrets::unset(&ctx.home, &registry::secret_name(&name)).map_err(internal)?;
    }
    result
}

/// `upstreams.order`：`public` 排到私有之前是放寬。
pub(super) fn upstreams_order(ctx: &Context, actor: &Username, a: &UpstreamOrder) -> OpResult {
    let e = eco(a.ecosystem);
    let names: Vec<String> = a.names.iter().map(|n| n.as_str().to_string()).collect();
    let (_g, _lock, cfg) = write_lock(ctx)?;
    let (out, widens) = registry::reorder(cfg.package.upstreams.list(e).map_err(err)?, &names).map_err(err)?;
    apply_settings(
        ctx,
        cfg,
        actor,
        Service::Portia,
        json!({"key": "package.upstream", "op": "order", "ecosystem": e.name(), "value": names, "loosening": widens}),
        |cfg| {
            *cfg.package.upstreams.list_mut(e).map_err(err)? = out;
            Ok(())
        },
    )
}

/// `repos.remove`：只刪登記，不碰 workspace 的檔案 (同 `uran repo remove`)。路徑以位元組完全相等比對登記的路徑
/// (CLI 不分大小寫；網頁只接受清單上的原樣)。稽核 `repo` 先寫 (`via: web`)，寫不進去就拒絕。
pub(super) fn repos_remove(ctx: &Context, actor: &Username, a: &RepoRemove) -> OpResult {
    let agent = a.agent.as_str();
    // 稽核由這裡寫 (先寫、fail closed)，Store 不再另記一筆
    let store = Store::open_at(&ctx.home.path(crate::tasks::FILE), None).map_err(internal)?;
    let registered = store.repos(Some(agent)).map_err(internal)?;
    let Some(r) = registered
        .iter()
        .find(|r| r.path.as_bytes() == a.path.as_str().as_bytes())
    else {
        return Err(format!("not a registered repository of {agent}"));
    };
    audit_first(
        ctx,
        "repo",
        Some(actor),
        json!({"agent": agent, "op": "remove", "path": r.path, "project_id": r.project_id}),
    )?;
    match store.remove_repo(agent, &r.path).map_err(internal)? {
        Some(_) => Ok(json!({})),
        None => Err(format!("not a registered repository of {agent}")),
    }
}

/// `mirrors.delete`：刪除沒有登記的 repo 使用的 mirror (「設定 → 維護」)。有 repo 登記這個專案時拒絕 (repo 以
/// alternates 讀 mirror 的物件，刪了會壞)；oberon 持有 mirror 的 lock 後再檢查一次 (最近 10 分鐘內有交付的拒絕)。
/// 稽核先寫 (`via: web`)，寫不進去就拒絕
pub(super) fn mirrors_delete(ctx: &Context, actor: &Username, a: &MirrorDelete) -> OpResult {
    let id = a.project_id.get();
    let store = Store::open_at(&ctx.home.path(crate::tasks::FILE), None).map_err(internal)?;
    let users: Vec<String> = store
        .repos(None)
        .map_err(internal)?
        .into_iter()
        .filter(|r| r.project_id == id)
        .map(|r| format!("{}:{}", r.agent, r.path))
        .collect();
    if !users.is_empty() {
        return Err(format!(
            "mirror {id} is used by {} registered repositories; remove their registrations and delete those repository folders first",
            users.len()
        ));
    }
    let link = super::web_gitlab::link(ctx)?;
    audit_first(ctx, "mirror", Some(actor), json!({"op": "delete", "project_id": id}))?;
    let out = link
        .call(
            "mirror_remove",
            json!({"project_id": id}),
            std::time::Duration::from_secs(120),
        )
        .map_err(|e| e.0)?;
    match out.get("removed").and_then(serde_json::Value::as_bool) {
        Some(true) => Ok(json!({})),
        Some(false) => Err(format!("mirror {id} does not exist")),
        None => Err("oberon: invalid result".into()),
    }
}

/// `migrations.list`：等待確認的設定遷移 (最多一個)
pub(super) fn migrations_list(ctx: &Context, mask: &Masker) -> OpResult {
    let cfg = load_cfg(ctx)?;
    let list: Vec<MigrationView> = cfg
        .pending_migration
        .iter()
        .map(|p| MigrationView {
            id: p.id,
            name: p.name.to_string(),
            reason: mask.field(&p.reason),
        })
        .collect();
    to_value(list)
}

/// `migrations.apply`：只套用名稱相符、等待確認的遷移 (同 `uran config migrate --yes`；放寬)。
/// daemon 不停止自己：GitLab 等設定在下次 `uran start` 生效。
pub(super) fn migrations_apply(ctx: &Context, actor: &Username, a: &MigrationApply) -> OpResult {
    let (_g, _lock) = settings_lock(ctx)?;
    let cfg = load_cfg(ctx)?;
    let Some(p) = cfg.pending_migration else {
        return Err("no migration is waiting for confirmation".into());
    };
    if p.name.as_bytes() != a.name.as_bytes() {
        return Err("the pending migration has changed; reload the page".into());
    }
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"op": "migrate", "migration": p.id, "name": p.name, "loosening": true}),
    )?;
    Config::migrate_confirmed(&ctx.home).map_err(internal)?;
    Ok(json!({"restart": true}))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::web::{Limiter, handle};
    use super::*;

    const CRED: &str = "registry-token-12345";

    fn ctx() -> (tempfile::TempDir, Context) {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("uran")).unwrap();
        let mut cfg = Config::default();
        cfg.agents.insert("main".into(), Default::default());
        cfg.save(&home).unwrap();
        (tmp, Context::for_test(home, cfg))
    }

    fn call_with(ctx: &Context, limiter: &Limiter, op: &str, args: Value) -> (Value, String) {
        let m = Masker::new(&[]);
        let line = json!({"id": 1, "op": op, "actor": "uran", "args": args}).to_string();
        let out = handle(ctx, &m, limiter, line.as_bytes());
        (serde_json::from_str(&out).unwrap(), out)
    }

    fn call(ctx: &Context, op: &str, args: Value) -> Value {
        call_with(ctx, &Limiter::default(), op, args).0
    }

    fn err(v: &Value) -> String {
        assert_eq!(v["ok"], false, "{v}");
        v["error"].as_str().unwrap().to_string()
    }

    fn audits(ctx: &Context) -> String {
        let dir = ctx.home.path(crate::audit::HOST_DIR);
        let mut s = String::new();
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            s.push_str(&std::fs::read_to_string(e.path()).unwrap());
        }
        s
    }

    fn secret_exists(ctx: &Context, name: &str) -> bool {
        std::fs::symlink_metadata(secrets::path(&ctx.home, name).unwrap()).is_ok()
    }

    fn add(name: &str, url: &str, auth: &str, credential: Option<&str>) -> Value {
        let mut a = json!({"ecosystem": "npm", "name": name, "url": url, "auth": auth});
        if let Some(c) = credential {
            a["credential"] = json!(c);
        }
        a
    }

    #[test]
    fn upstreams_follow_the_cli_rules() {
        let (_t, c) = ctx();
        let list = call(&c, "upstreams.list", json!({}));
        assert_eq!(list["result"][0]["name"], "public");
        assert_eq!(list["result"][0]["default"], true);
        // 繞過：明文 http、本機與 metadata 位址、數字形式的 IP、帳密、大寫、保留名稱、
        // 憑證缺少或多給、apikey 用在 npm
        for (args, why) in [
            (
                add("corp", "http://npm.corp.example/", "none", None),
                "invalid upstream url",
            ),
            (add("corp", "https://127.0.0.1/", "none", None), "invalid upstream url"),
            (
                add("corp", "https://169.254.169.254/", "none", None),
                "invalid upstream url",
            ),
            (add("corp", "https://2130706433/", "none", None), "invalid upstream url"),
            (add("corp", "https://0x7f.1/", "none", None), "invalid upstream url"),
            (add("corp", "https://localhost/", "none", None), "invalid upstream url"),
            (add("corp", "https://portia/", "none", None), "invalid upstream url"),
            (
                add("corp", "https://u:p@npm.corp.example/", "none", None),
                "invalid upstream url",
            ),
            (
                add("corp", "https://NPM.corp.example/", "none", None),
                "invalid upstream url",
            ),
            (
                add("corp", "https://npm.corp.example/%2e%2e/", "none", None),
                "invalid upstream url",
            ),
            (
                add("corp", "https://npm.corp.example/a/../b/", "none", None),
                "invalid upstream url",
            ),
            (
                add("corp", "https://npm.corp.example/?x=1", "none", None),
                "invalid upstream url",
            ),
            (add("public", "https://npm.corp.example/", "none", None), "reserved"),
            (
                add("corp", "https://npm.corp.example/", "bearer", None),
                "needs a credential",
            ),
            (
                add("corp", "https://npm.corp.example/", "none", Some(CRED)),
                "no credential",
            ),
            (
                add("corp", "https://npm.corp.example/", "basic", Some(CRED)),
                "user:password",
            ),
            (
                add("corp", "https://npm.corp.example/", "apikey", Some(CRED)),
                "NuGet only",
            ),
        ] {
            let e = err(&call(&c, "upstreams.add", args.clone()));
            assert!(e.contains(why), "{args}: {e}");
            assert!(!e.contains(CRED), "{e}");
        }
        assert!(
            !secret_exists(&c, "registry-corp"),
            "nothing is stored for a refused add"
        );
        // proto 擋下的：pypi、未知欄位
        let mut pypi = add("corp", "https://x.example/", "none", None);
        pypi["ecosystem"] = json!("pypi");
        err(&call(&c, "upstreams.add", pypi));
        let mut extra = add("corp", "https://x.example/", "none", None);
        extra["secret"] = json!("registry-github");
        err(&call(&c, "upstreams.add", extra));

        let (ok, raw) = call_with(
            &c,
            &Limiter::default(),
            "upstreams.add",
            add("corp", "https://npm.corp.example", "bearer", Some(CRED)),
        );
        assert_eq!(ok["ok"], true, "{ok}");
        assert!(!raw.contains(CRED));
        assert!(secret_exists(&c, "registry-corp"));
        let log = audits(&c);
        assert!(!log.contains(CRED), "{log}");
        assert!(log.contains(r#""name":"registry-corp""#), "{log}");
        assert!(
            log.contains(r#""op":"add""#) && log.contains(r#""loosening":true"#),
            "{log}"
        );
        let saved = Config::load(&c.home).unwrap();
        assert_eq!(
            saved.package.upstreams.npm[0].url.as_deref(),
            Some("https://npm.corp.example/")
        );
        // 重複的名稱 (另一個生態系也不行)
        let mut dup = add("corp", "https://nuget.corp.example/v3/index.json", "none", None);
        dup["ecosystem"] = json!("nuget");
        assert!(err(&call(&c, "upstreams.add", dup)).contains("already exists"));

        let (list, raw) = call_with(&c, &Limiter::default(), "upstreams.list", json!({}));
        assert!(!raw.contains(CRED));
        let rows = list["result"].as_array().unwrap();
        assert_eq!(rows[0]["name"], "corp");
        assert_eq!(rows[0]["credential_set"], true);
        assert_eq!(rows[0]["secret"], "registry-corp");
        assert_eq!(rows[1]["name"], "public");
        assert_eq!(rows[2]["ecosystem"], "nuget");

        // 順序：要列出全部、不重複；public 排到前面是放寬
        assert!(
            err(&call(
                &c,
                "upstreams.order",
                json!({"ecosystem": "npm", "names": ["corp"]})
            ))
            .contains("exactly once")
        );
        assert!(
            err(&call(
                &c,
                "upstreams.order",
                json!({"ecosystem": "npm", "names": ["corp", "other"]})
            ))
            .contains("not an upstream")
        );
        let r = call(
            &c,
            "upstreams.order",
            json!({"ecosystem": "npm", "names": ["public", "corp"]}),
        );
        assert_eq!(r["ok"], true, "{r}");
        assert!(audits(&c).contains(r#""op":"order""#));
        assert!(audits(&c).lines().last().unwrap().contains(r#""loosening":true"#));

        // 移除：不存在的拒絕；移除後刪除憑證，稽核記放寬
        assert!(
            err(&call(
                &c,
                "upstreams.remove",
                json!({"ecosystem": "nuget", "name": "corp"})
            ))
            .contains("not an upstream")
        );
        let r = call(&c, "upstreams.remove", json!({"ecosystem": "npm", "name": "corp"}));
        assert_eq!(r["ok"], true, "{r}");
        assert!(!secret_exists(&c, "registry-corp"));
        assert!(Config::load(&c.home).unwrap().package.upstreams.is_empty());
        let last = audits(&c).lines().last().unwrap().to_string();
        assert!(
            last.contains(r#""op":"remove""#) && last.contains(r#""loosening":true"#),
            "{last}"
        );
    }

    /// 殘留的同名秘密：覆寫後設定沒存成時還原舊值；原本沒有的刪除
    #[test]
    fn a_failed_add_restores_the_leftover_secret() {
        let (_t, c) = ctx();
        secrets::set(&c.home, "registry-corp", "old-leftover-123").unwrap();
        secrets::set(&c.home, "registry-corp", CRED).unwrap();
        SecretBackup {
            name: "registry-corp".into(),
            old: Some("old-leftover-123".into()),
        }
        .restore(&c.home);
        assert_eq!(
            secrets::get(&c.home, "registry-corp").unwrap().as_deref(),
            Some("old-leftover-123")
        );
        SecretBackup {
            name: "registry-corp".into(),
            old: None,
        }
        .restore(&c.home);
        assert!(!secret_exists(&c, "registry-corp"));
    }

    /// 已存檔但套用 (寫出 build 目錄、重啟 portia) 失敗：設定已引用新的憑證，不可還原成舊值
    #[test]
    fn an_add_that_was_saved_keeps_the_new_secret() {
        let (_t, c) = ctx();
        secrets::set(&c.home, "registry-corp", "old-leftover-123").unwrap();
        let build = c.home.build_dir();
        let _ = std::fs::remove_dir_all(&build);
        std::fs::write(&build, "not a directory").unwrap();
        let r = call(
            &c,
            "upstreams.add",
            add("corp", "https://npm.corp.example/", "bearer", Some(CRED)),
        );
        err(&r);
        let saved = Config::load(&c.home).unwrap();
        assert!(saved.package.upstreams.private().any(|u| u.name == "corp"));
        assert_eq!(secrets::get(&c.home, "registry-corp").unwrap().as_deref(), Some(CRED));
    }

    #[test]
    fn adding_upstreams_is_rate_limited_like_secrets() {
        let (_t, c) = ctx();
        let limiter = Limiter::default();
        for _ in 0..5 {
            call_with(
                &c,
                &limiter,
                "upstreams.add",
                add("x", "http://x.example/", "none", None),
            );
        }
        let (r, _) = call_with(
            &c,
            &limiter,
            "upstreams.add",
            add("corp", "https://npm.corp.example/", "none", None),
        );
        assert!(err(&r).contains("too many"), "{r}");
    }

    /// mirror 的刪除：有任何 agent 登記這個專案的 repo 時拒絕 (不呼叫 oberon、不寫稽核)；GitLab 未啟用時拒絕
    #[test]
    fn mirrors_in_use_are_never_deleted() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        s.register_repo("other", "gitlab/g/p/-/repo", 7, "g/p").unwrap();
        let e = err(&call(&c, "mirrors.delete", json!({"project_id": 7})));
        assert!(e.contains("used by 1 registered"), "{e}");
        let e = err(&call(&c, "mirrors.delete", json!({"project_id": 8})));
        assert!(e.contains("not enabled"), "{e}");
        let audit = std::fs::read_dir(c.home.root.join("audit"))
            .map(|d| {
                d.flatten()
                    .map(|f| std::fs::read_to_string(f.path()).unwrap_or_default())
                    .collect::<String>()
            })
            .unwrap_or_default();
        assert!(!audit.contains("\"mirror\""), "{audit}");
    }

    #[test]
    fn repos_are_removed_only_by_their_exact_path() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        s.register_repo("main", "gitlab/g/p/1/repo", 1, "g/p").unwrap();
        s.register_repo("other", "gitlab/g/p/1/repo", 1, "g/p").unwrap();
        for (agent, path) in [
            ("main", "gitlab/g/p/1/Repo"),
            ("main", "/workspace/main/gitlab/g/p/1/repo"),
            ("main", "gitlab/g/p/1/repo/"),
            ("main", "gitlab/g/p/1/../1/repo"),
            ("ghost", "gitlab/g/p/1/repo"),
        ] {
            let e = err(&call(&c, "repos.remove", json!({"agent": agent, "path": path})));
            assert!(e.contains("not a registered"), "{path}: {e}");
        }
        assert_eq!(s.repos(None).unwrap().len(), 2);
        let r = call(
            &c,
            "repos.remove",
            json!({"agent": "main", "path": "gitlab/g/p/1/repo"}),
        );
        assert_eq!(r["ok"], true, "{r}");
        assert!(s.repos(Some("main")).unwrap().is_empty());
        assert_eq!(s.repos(Some("other")).unwrap().len(), 1, "other agents keep theirs");
        let log = audits(&c);
        assert_eq!(log.matches(r#""op":"remove""#).count(), 1, "{log}");
        assert!(log.contains(r#""via":"web""#), "{log}");
        // 已刪除的再刪一次
        err(&call(
            &c,
            "repos.remove",
            json!({"agent": "main", "path": "gitlab/g/p/1/repo"}),
        ));
    }

    #[test]
    fn only_the_pending_migration_is_applied() {
        let (_t, c) = ctx();
        assert_eq!(call(&c, "migrations.list", json!({}))["result"], json!([]));
        assert!(err(&call(&c, "migrations.apply", json!({"name": "gitlab_single_scope"}))).contains("no migration"));
        // 舊版的設定：MR 與 Issue 的範圍不同，需要確認
        let path = c.home.path(crate::home::SETTINGS);
        let old = "config_version = 2026111501\n[gitlab]\nenabled = true\nurl = \"https://gitlab.example\"\n\
                   trusted_users = [\"alice\"]\nbot_username = \"bot\"\n\
                   [gitlab.mr]\nprojects = [7]\n[gitlab.issue]\nprojects = [8]\n";
        crate::home::write_atomic(&path, old.as_bytes()).unwrap();
        let list = call(&c, "migrations.list", json!({}));
        assert_eq!(list["result"][0]["name"], "gitlab_single_scope", "{list}");
        assert!(!list["result"][0]["reason"].as_str().unwrap().is_empty());
        // 其他設定變更在確認前拒絕
        assert!(
            err(&call(
                &c,
                "network.allow",
                json!({"domain": "example.com", "include_subdomains": false})
            ))
            .contains("migration")
        );
        for name in ["agents", "web_hostname", "gitlab_single_scopE", "gitlab_single_scope_"] {
            err(&call(&c, "migrations.apply", json!({"name": name})));
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), old, "unchanged");
        let r = call(&c, "migrations.apply", json!({"name": "gitlab_single_scope"}));
        assert_eq!(r["result"]["restart"], true, "{r}");
        let cfg = Config::load(&c.home).unwrap();
        assert!(cfg.pending_migration.is_none());
        assert!(audits(&c).contains(r#""migration":2026120101"#));
        assert_eq!(call(&c, "migrations.list", json!({}))["result"], json!([]));
    }
}

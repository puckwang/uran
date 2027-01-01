//! WebUI 的設定維護：私有套件 registry (`upstreams.*`)、repo 登記的刪除 (`repos.remove`)、
//! 設定遷移 (`migrations.*`)、權限規則 (`permissions.*`)。規則與 CLI 的 `uran package upstream`、`uran repo remove`、
//! `uran config migrate` 相同 (`docs/web/README.md`)。

use serde_json::{Value, json};
use uran_web_proto::Username;
use uran_web_proto::agents::{MirrorDelete, RepoRemove};
use uran_web_proto::permissions::{PermissionMode, PermissionView, PermissionsSet};
use uran_web_proto::registry::{
    PublicRedirect as WebRedirect, UpstreamAdd, UpstreamAuth, UpstreamCredential, UpstreamEcosystem, UpstreamOrder,
    UpstreamRedirect, UpstreamRemove, UpstreamView,
};
use uran_web_proto::settings::{MigrationApply, MigrationView};

use super::web::{
    Masker, OpResult, apply_saved, apply_settings, audit_first, internal, load_cfg, settings_lock, to_value, write_lock,
};
use super::{Context, policy};
use crate::cli::{Ecosystem, Service};
use crate::config::Config;
use crate::permits::Mode;
use crate::registry::{self, Auth, PublicRedirect, Upstream};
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

fn public_redirect(r: WebRedirect) -> PublicRedirect {
    match r {
        WebRedirect::Deny => PublicRedirect::Deny,
        WebRedirect::Next => PublicRedirect::Next,
    }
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
                public_redirect: WebRedirect::Deny,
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
                public_redirect: match u.public_redirect {
                    PublicRedirect::Deny => WebRedirect::Deny,
                    PublicRedirect::Next => WebRedirect::Next,
                },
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
        public_redirect: public_redirect(a.public_redirect),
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
               "auth": up.auth.name(), "allow_http": up.allow_http, "ca": up.ca.is_some(),
               "public_redirect": up.public_redirect.name(), "loosening": true}),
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

/// `upstreams.credential`：同 `uran secret set registry-<名稱>`，換一個私有上游的憑證並重建 portia
pub(super) fn upstreams_credential(ctx: &Context, mask: &Masker, actor: &Username, a: &UpstreamCredential) -> OpResult {
    let (_g, _lock, cfg) = write_lock(ctx)?;
    let name = a.name.as_str();
    let up =
        policy::upstream_with_auth(&cfg, name).ok_or_else(|| format!("no upstream named {name} needs a credential"))?;
    if up.url.as_deref() != Some(a.url.as_str()) {
        return Err(format!(
            "{name} has another address on this computer; its settings are not up to date yet"
        ));
    }
    let value = a.credential.expose();
    policy::check_credential(up.auth, value).map_err(err)?;
    let secret = up
        .secret()
        .ok_or_else(|| format!("no upstream named {name} needs a credential"))?;
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "secret", "op": "set", "name": secret}),
    )?;
    mask.add(value);
    super::chat::add_secret(value);
    secrets::set(&ctx.home, &secret, value).map_err(internal)?;
    // 還缺別的憑證時不重建：Portia 讀不到會拒絕啟動，全部套件都不能裝
    if !crate::assets::write_registry_credentials(&ctx.home, &cfg)
        .map_err(internal)?
        .is_empty()
    {
        return Ok(json!({"applied": false}));
    }
    apply_saved(ctx, cfg, Service::Portia)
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

/// `upstreams.redirect`：同 `uran package upstream public-redirect`；改成 `next` 是放寬。
pub(super) fn upstreams_redirect(ctx: &Context, actor: &Username, a: &UpstreamRedirect) -> OpResult {
    let (e, name, value) = (eco(a.ecosystem), a.name.as_str(), public_redirect(a.public_redirect));
    let (_g, _lock, cfg) = write_lock(ctx)?;
    let (out, widens) =
        registry::set_public_redirect(cfg.package.upstreams.list(e).map_err(err)?, name, value).map_err(err)?;
    apply_settings(
        ctx,
        cfg,
        actor,
        Service::Portia,
        json!({"key": "package.upstream", "op": "public_redirect", "ecosystem": e.name(), "name": name,
               "value": value.name(), "loosening": widens}),
        |cfg| {
            *cfg.package.upstreams.list_mut(e).map_err(err)? = out;
            Ok(())
        },
    )
}

/// `permissions.list`：同 `uran permission list`
pub(super) fn permissions_list(ctx: &Context) -> OpResult {
    let list = crate::permits::all(&load_cfg(ctx)?).map_err(internal)?;
    let out: Vec<PermissionView> = list
        .into_iter()
        .map(|(name, kind, mode, default)| PermissionView {
            name,
            kind: kind.into(),
            mode: web_mode(mode),
            default: web_mode(default),
        })
        .collect();
    to_value(out)
}

fn web_mode(m: Mode) -> PermissionMode {
    match m {
        Mode::Deny => PermissionMode::Deny,
        Mode::Ask => PermissionMode::Ask,
        Mode::Notify => PermissionMode::Notify,
        Mode::Silent => PermissionMode::Silent,
    }
}

/// `permissions.set`：同 `uran permission set|unset`，整批一起存。放寬記在稽核 (core 自己算，網頁先確認)。
/// 動作立即生效；規則寫進 managed-settings，agent 容器重建後生效
pub(super) fn permissions_set(ctx: &Context, actor: &Username, a: &PermissionsSet) -> OpResult {
    use crate::permits;
    let (_g, _lock, cfg) = write_lock(ctx)?;
    let names: Vec<&str> = a.names.iter().map(|n| n.as_str()).collect();
    let mode = a.mode.and_then(|m| Mode::parse(m.as_str()));
    let new = permits::set_modes(&cfg, &names, mode).map_err(err)?;
    if new == cfg {
        return Ok(json!({}));
    }
    let changes: Vec<Value> = permits::all(&cfg)
        .map_err(internal)?
        .into_iter()
        .zip(permits::all(&new).map_err(internal)?)
        .filter(|((.., old, _), (.., now, _))| old != now)
        .map(|((name, _, old, _), (.., now, _))| {
            json!({"key": name, "old": old.as_str(), "new": now.as_str(), "loosening": now > old})
        })
        .collect();
    let loosening = permits::loosened(&cfg, &new);
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "permissions", "op": "set", "changes": changes, "loosening": loosening}),
    )?;
    new.save(&ctx.home).map_err(internal)?;
    crate::assets::write_build_dir(&ctx.home.build_dir(), &new, super::learn::portia_until(&ctx.home))
        .map_err(internal)?;
    Ok(json!({}))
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
    // 登記移除後資料夾可能還在：仍以 alternates 借用這個 mirror 的 repo，刪除後會讀不到物件 (看不完時不刪)
    let cfg = load_cfg(ctx)?;
    let workspace = super::agent::workspace_path(&cfg).map_err(internal)?;
    match borrowed(ctx, &workspace) {
        None => {
            return Err(format!(
                "mirror {id} was not deleted: the workspace could not be scanned completely, so a repository that still uses it may exist"
            ));
        }
        Some(used) if used.contains(&id) => {
            return Err(format!(
                "mirror {id} is still used by a repository folder in the workspace (its registration was removed); delete the folder first"
            ));
        }
        Some(_) => {}
    }
    let link = if crate::github::is_id(id) {
        super::oberon::github_web_link().map_err(|e| e.0)?
    } else {
        super::web_gitlab::link(ctx)?
    };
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

/// `cache.clear`：刪除套件快取的內容 (「設定 → 維護」)。有 session 或回合時拒絕；稽核先寫
pub(super) fn cache_clear(ctx: &Context, actor: &Username) -> OpResult {
    audit_first(ctx, "package_cache", Some(actor), json!({"op": "clear"}))?;
    super::vm_files::clear_cache(ctx)
        .map_err(|e| super::restart::without_paths(&ctx.home, &crate::sanitize::terminal_safe(&e)))?;
    Ok(json!({}))
}

/// 自動刪除的 mirror：沒有登記的 repo 使用、最後一次 fetch 早於 `days` 天前 (`gitlab.mirror_retention_days`；
/// 0 為不刪)。讀不到 fetch 時間的不刪
pub fn stale_mirrors(
    mirrors: &[(u64, Option<i64>)],
    used: &std::collections::BTreeSet<u64>,
    days: u32,
    now_ms: i64,
) -> Vec<u64> {
    if days == 0 {
        return Vec::new();
    }
    let cutoff = now_ms.saturating_sub(i64::from(days) * 86_400_000);
    mirrors
        .iter()
        .filter(|(id, fetched)| !used.contains(id) && fetched.is_some_and(|t| t < cutoff))
        .map(|(id, _)| *id)
        .collect()
}

/// workspace 與虛擬機裡的 repo 借用的 mirror ([`alternates_in_use`])；有一邊看不完就是 `None`
fn borrowed(ctx: &Context, workspace: &std::path::Path) -> Option<std::collections::BTreeSet<u64>> {
    let mut used = alternates_in_use(workspace)?;
    let there = super::vm_files::alternates(ctx)?;
    used.extend(there.iter().filter_map(|l| alternate_mirror(l)));
    Some(used)
}

/// alternates 一行指到的 mirror：`/mirrors/<id>.git/objects`、GitHub 的 `/mirrors-github/<id>.git/objects`
/// (oberon 寫的格式，可有結尾的 `/`)
fn alternate_mirror(line: &str) -> Option<u64> {
    let line = line.trim();
    let rest = line
        .strip_prefix("/mirrors/")
        .or_else(|| line.strip_prefix("/mirrors-github/"))?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let id = rest.strip_suffix(".git/objects")?;
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    id.parse().ok()
}

/// [`alternates_in_use`] 最多看這麼多個目錄項目、這麼深；超過就不知道 (不刪)
const SCAN_ENTRIES: usize = 500_000;
const SCAN_DEPTH: usize = 16;

/// workspace 裡仍以 alternates 借用 mirror 的 repo (含 `.git/modules` 的 submodule；登記已移除但資料夾還在的也算)。
/// 不跟隨 symlink；略過 `node_modules` 與有 `CACHEDIR.TAG` 的快取目錄 (例如 cargo 的 `target`)。
/// 有讀不到的目錄或檔案 (掃描途中消失的除外)、目錄太多或太深時為 `None` (不刪任何 mirror)
pub fn alternates_in_use(workspace: &std::path::Path) -> Option<std::collections::BTreeSet<u64>> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    let gone = |e: &std::io::Error| matches!(e.kind(), NotFound | NotADirectory);
    let mut used = std::collections::BTreeSet::new();
    let mut stack = vec![(workspace.to_path_buf(), 0usize)];
    let mut seen = 0usize;
    std::fs::read_dir(workspace).ok()?;
    while let Some((dir, depth)) = stack.pop() {
        match std::fs::read(dir.join("objects/info/alternates")) {
            Ok(b) => used.extend(String::from_utf8_lossy(&b).lines().filter_map(alternate_mirror)),
            Err(e) if gone(&e) => {}
            Err(_) => return None,
        }
        let entries = match std::fs::read_dir(&dir) {
            Ok(x) => x,
            Err(e) if gone(&e) => continue,
            Err(_) => return None,
        };
        for e in entries {
            seen += 1;
            if seen > SCAN_ENTRIES {
                return None;
            }
            let e = e.ok()?;
            // file_type 不跟隨 symlink
            let is_dir = match e.file_type() {
                Ok(t) => t.is_dir(),
                Err(x) if gone(&x) => false,
                Err(_) => return None,
            };
            if !is_dir || e.file_name() == "node_modules" {
                continue;
            }
            let path = e.path();
            if path.join("CACHEDIR.TAG").is_file() {
                continue;
            }
            if depth + 1 > SCAN_DEPTH {
                return None;
            }
            stack.push((path, depth + 1));
        }
    }
    Some(used)
}

/// daemon 的 mirror 清理 (每小時)：[`stale_mirrors`] 逐一經 oberon 刪除 (`link_of`：那個專案所屬的連線) (oberon 持鎖後再檢查一次，最近 10 分鐘有交付的
/// 拒絕)。workspace 裡仍有 repo 以 alternates 借用的不刪 ([`alternates_in_use`]，看不完時整次不刪)。
/// 刪除前再讀一次登記的 repo；稽核先寫 (`via: daemon`)，寫不進去就不刪。回傳刪掉的專案 id
pub fn prune_mirrors<'a>(
    ctx: &Context,
    link_of: &dyn Fn(u64) -> Option<&'a super::oberon::Oberon>,
    workspace: &std::path::Path,
    days: u32,
    now_ms: i64,
) -> Vec<u64> {
    let list = super::web_agents::mirror_dirs(&ctx.home);
    let used = |store: &Store| -> Option<std::collections::BTreeSet<u64>> {
        Some(store.repos(None).ok()?.into_iter().map(|r| r.project_id).collect())
    };
    let Ok(store) = Store::open_at(&ctx.home.path(crate::tasks::FILE), None) else {
        return Vec::new();
    };
    let Some(before) = used(&store) else {
        return Vec::new();
    };
    let stale = stale_mirrors(&list, &before, days, now_ms);
    if stale.is_empty() {
        return Vec::new();
    }
    let Some(borrowed) = borrowed(ctx, workspace) else {
        dlog!("mirror cleanup skipped: the workspace could not be scanned completely");
        return Vec::new();
    };
    let mut removed = Vec::new();
    for id in stale.into_iter().filter(|id| !borrowed.contains(id)) {
        // 沒有連線的這次不刪
        let Some(link) = link_of(id) else {
            continue;
        };
        // 這段期間可能有新的登記 (clone)：再確認一次
        if used(&store).is_none_or(|u| u.contains(&id)) {
            continue;
        }
        let fields = json!({"op": "delete", "project_id": id, "via": "daemon", "retention_days": days});
        if crate::audit::Audit::open_host(&ctx.home.root)
            .and_then(|a| a.try_record("mirror", fields))
            .is_err()
        {
            break;
        }
        match link.call(
            "mirror_remove",
            json!({"project_id": id}),
            std::time::Duration::from_secs(120),
        ) {
            Ok(v) if v.get("removed").and_then(serde_json::Value::as_bool) == Some(true) => removed.push(id),
            Ok(_) => {}
            Err(e) => dlog!("mirror {id}: {}", crate::sanitize::terminal_safe(&e.0)),
        }
    }
    removed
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

    /// alternates 的格式：只認 oberon 寫的 `/mirrors/<數字>.git/objects`；路徑穿越、相對路徑、其他目錄不算
    #[test]
    fn alternate_mirror_only_accepts_the_oberon_format() {
        for (line, want) in [
            ("/mirrors/42.git/objects", Some(42)),
            ("/mirrors/42.git/objects/", Some(42)),
            ("  /mirrors/7.git/objects\r", Some(7)),
            ("/mirrors-github/4503599627370538.git/objects", Some(4503599627370538)),
            ("/mirrors-github/../mirrors/42.git/objects", None),
            ("/mirrors-github42.git/objects", None),
            ("/mirrors/../42.git/objects", None),
            ("/mirrors/4a.git/objects", None),
            ("/mirrors/.git/objects", None),
            ("/mirrors/+1.git/objects", None),
            ("mirrors/42.git/objects", None),
            ("/other/42.git/objects", None),
            ("/mirrors/42.git", None),
            ("/mirrors/99999999999999999999999.git/objects", None),
        ] {
            assert_eq!(alternate_mirror(line), want, "{line:?}");
        }
    }

    /// workspace 掃描：登記已移除但資料夾還在的 repo、submodule 的 gitdir 都算；symlink 不跟隨；
    /// node_modules 與快取目錄略過；讀不到 workspace 為 None
    #[test]
    fn alternates_in_workspace_are_found() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        let put = |rel: &str, text: &str| {
            let p = ws.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        put("main/app/.git/objects/info/alternates", "/mirrors/1.git/objects\n");
        put(
            "main/app/.git/modules/lib/objects/info/alternates",
            "/mirrors/2.git/objects\n",
        );
        put(
            "rev/deep/a/b/c/.git/objects/info/alternates",
            "/mirrors/3.git/objects\n",
        );
        put(
            "main/app/node_modules/x/.git/objects/info/alternates",
            "/mirrors/4.git/objects\n",
        );
        put(
            "main/app/target/CACHEDIR.TAG",
            "Signature: 8a477f597d28d172789f06886806bc55",
        );
        put(
            "main/app/target/.git/objects/info/alternates",
            "/mirrors/5.git/objects\n",
        );
        let outside = dir.path().join("outside/.git/objects/info");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("alternates"), "/mirrors/6.git/objects\n").unwrap();
        std::os::unix::fs::symlink(dir.path().join("outside"), ws.join("link")).unwrap();
        let got = alternates_in_use(&ws).unwrap();
        assert_eq!(got.into_iter().collect::<Vec<_>>(), vec![1, 2, 3]);
        assert!(alternates_in_use(&dir.path().join("missing")).is_none());
        // 不是 UTF-8 的 alternates 仍認得其中的 mirror
        let odd = ws.join("rev/deep/a/b/c/.git/objects/info/alternates");
        std::fs::write(&odd, b"\xff\n/mirrors/3.git/objects\n").unwrap();
        assert!(alternates_in_use(&ws).unwrap().contains(&3));
        // 讀不到的 alternates (以目錄代替：root 執行測試時權限擋不住)：不知道，不刪任何 mirror
        std::fs::remove_file(&odd).unwrap();
        std::fs::create_dir(&odd).unwrap();
        assert!(alternates_in_use(&ws).is_none());
        std::fs::remove_dir(&odd).unwrap();
        assert!(alternates_in_use(&ws).is_some());
        // 太深：看不完就不知道
        let mut deep = ws.clone();
        for _ in 0..=SCAN_DEPTH {
            deep = deep.join("d");
        }
        std::fs::create_dir_all(&deep).unwrap();
        assert!(alternates_in_use(&ws).is_none());
    }

    /// 自動刪除：使用中、讀不到 fetch 時間、還沒超過天數 (含剛好等於) 的不刪；0 天為關閉
    #[test]
    fn stale_mirrors_are_only_unused_and_old() {
        let day = 86_400_000_i64;
        let now = 100 * day;
        let list = [
            (1, Some(now - 31 * day)),
            (2, Some(now - 31 * day)),
            (3, Some(now - 30 * day)),
            (4, None),
            (5, Some(now - 5 * day)),
            (6, Some(now + day)),
            (7, Some(now - 30 * day - 1)),
        ];
        let used = std::collections::BTreeSet::from([2]);
        assert_eq!(stale_mirrors(&list, &used, 30, now), [1, 7]);
        assert!(stale_mirrors(&list, &used, 0, now).is_empty());
        assert_eq!(stale_mirrors(&list, &used, 1, now), [1, 3, 5, 7]);
        assert_eq!(
            stale_mirrors(&list, &Default::default(), 3650, i64::MIN),
            Vec::<u64>::new()
        );
    }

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

    /// 權限規則：清單含每條規則與動作；整批改、恢復預設、放寬記在稽核並寫進 managed-settings；
    /// 不認得的名稱 (含 force push 的規則、變形)、動作設成 deny 時整批不改
    #[test]
    fn permissions_are_set_one_by_one_or_together() {
        let (_t, c) = ctx();
        let list = |c: &Context| {
            call(c, "permissions.list", json!({}))["result"]
                .as_array()
                .unwrap()
                .clone()
        };
        let mode = |c: &Context, name: &str| {
            let r = list(c).into_iter().find(|r| r["name"] == name).unwrap();
            (
                r["mode"].as_str().unwrap().to_string(),
                r["default"].as_str().unwrap().to_string(),
            )
        };
        let all = list(&c);
        assert_eq!(
            all.len(),
            crate::permits::ACTIONS.len() + crate::permits::embedded_rules().unwrap().len()
        );
        assert!(all.len() <= uran_web_proto::permissions::MAX_PERMISSIONS);
        assert_eq!(
            all.iter().filter(|r| r["kind"] == "action").count(),
            crate::permits::ACTIONS.len()
        );
        assert_eq!(mode(&c, "Bash(sh)"), ("ask".into(), "ask".into()));
        let set = |names: Value, mode: Value| call(&c, "permissions.set", json!({"names": names, "mode": mode}));
        // 整批不改
        for (names, mode) in [
            (
                json!(["Bash(git config *)", "Bash(git push *--force*)"]),
                json!("silent"),
            ),
            (json!(["Bash(git config *)", "bash(sh)"]), json!("silent")),
            (json!(["Bash(git config *)", "Bash(*)"]), json!("silent")),
            (json!(["Bash(git config *)", "package"]), json!("deny")),
        ] {
            err(&set(names, mode));
        }
        assert!(Config::load(&c.home).unwrap().permissions.rules.is_empty());
        assert!(!audits(&c).contains("permissions"));
        // 放寬
        let r = set(json!(["Bash(git config *)", "package"]), json!("notify"));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(mode(&c, "Bash(git config *)"), ("notify".into(), "deny".into()));
        assert_eq!(mode(&c, "package"), ("notify".into(), "ask".into()));
        let last = audits(&c).lines().last().unwrap().to_string();
        assert!(
            last.contains(r#""loosening":true"#) && last.contains("Bash(git config *)"),
            "{last}"
        );
        let managed = || std::fs::read_to_string(c.home.build_dir().join(crate::assets::MANAGED_SETTINGS)).unwrap();
        assert!(!managed().contains("Bash(git config *)"));
        // 沒有改變：不寫稽核；恢復預設是收緊，設定檔不留下預設值
        let n = audits(&c).lines().count();
        set(json!(["package"]), json!("notify"));
        assert_eq!(audits(&c).lines().count(), n);
        // 選了與預設相同的模式：存下來，之後預設變寬時不跟著變
        set(json!(["Bash(git config *)"]), json!("deny"));
        assert_eq!(
            Config::load(&c.home).unwrap().permissions.rules["Bash(git config *)"],
            "deny"
        );
        let r = set(json!(["Bash(git config *)", "package"]), json!(null));
        assert_eq!(r["ok"], true, "{r}");
        assert!(audits(&c).lines().last().unwrap().contains(r#""loosening":false"#));
        let cfg = Config::load(&c.home).unwrap();
        assert!(cfg.permissions.rules.is_empty() && cfg.permissions.actions.is_empty());
        assert!(managed().contains("Bash(git config *)"));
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

        // redirect 到公有 registry 的處理：預設拒絕；改成 next 是放寬，public 與不存在的名稱拒絕
        assert_eq!(rows[0]["public_redirect"], "deny");
        let redirect = |name: &str, v: &str| {
            call(
                &c,
                "upstreams.redirect",
                json!({"ecosystem": "npm", "name": name, "public_redirect": v}),
            )
        };
        assert!(err(&redirect("public", "next")).contains("no options"));
        assert!(err(&redirect("other", "next")).contains("not an upstream"));
        err(&redirect("corp", "follow"));
        for (value, loosening) in [("next", true), ("next", false), ("deny", false)] {
            let r = redirect("corp", value);
            assert_eq!(r["ok"], true, "{r}");
            let last = audits(&c).lines().last().unwrap().to_string();
            assert!(last.contains(&format!(r#""value":"{value}""#)), "{last}");
            assert!(last.contains(r#""op":"public_redirect""#), "{last}");
            assert!(last.contains(&format!(r#""loosening":{loosening}"#)), "{last}");
            let rows = call(&c, "upstreams.list", json!({}));
            let corp = rows["result"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["name"] == "corp")
                .unwrap();
            assert_eq!(corp["public_redirect"], value);
        }

        // 換憑證：只有需要憑證的上游，值不出現在回覆與稽核
        let next = "npm_9sT4kW7bQ2xM6vR1";
        let swap_at = |name: &str, url: &str| {
            call(
                &c,
                "upstreams.credential",
                json!({"name": name, "url": url, "credential": next}),
            )
        };
        let swap = |name: &str| swap_at(name, "https://npm.corp.example/");
        // 網址不同 (設定還沒跟上)：憑證不交給另一個網址
        assert!(err(&swap_at("corp", "https://other.example/")).contains("another address"));
        assert_ne!(secrets::get(&c.home, "registry-corp").unwrap().as_deref(), Some(next));
        for name in ["public", "other"] {
            assert!(err(&swap(name)).contains("needs a credential"), "{name}");
        }
        let r = swap("corp");
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(secrets::get(&c.home, "registry-corp").unwrap().as_deref(), Some(next));
        assert!(!r.to_string().contains(next) && !audits(&c).contains(next));
        assert!(audits(&c).lines().last().unwrap().contains(r#""name":"registry-corp""#));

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

    /// mirror 的刪除：有任何 agent 登記這個專案的 repo，或 workspace 裡還有借用它的資料夾 (看不完也算) 時拒絕
    /// (不呼叫 oberon、不寫稽核)；GitLab 未啟用時拒絕
    #[test]
    fn mirrors_in_use_are_never_deleted() {
        let (t, c) = ctx();
        let ws = t.path().join("ws");
        let mut cfg = c.cfg.clone();
        cfg.workspace = Some(ws.to_string_lossy().into_owned());
        cfg.save(&c.home).unwrap();
        let e = err(&call(&c, "mirrors.delete", json!({"project_id": 9})));
        assert!(e.contains("could not be scanned"), "{e}");
        let info = ws.join("main/gitlab/g/q/-/repo/.git/objects/info");
        std::fs::create_dir_all(&info).unwrap();
        std::fs::write(info.join("alternates"), "/mirrors/9.git/objects\n").unwrap();
        let e = err(&call(&c, "mirrors.delete", json!({"project_id": 9})));
        assert!(e.contains("still used by a repository folder"), "{e}");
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

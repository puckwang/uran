//! `uran network`、`uran package`：egress 與 Portia 的白名單。
//! 改完立即套用：egress 熱載 (Squid 重新讀取白名單，失敗時重建)，portia 重建；egress 另比對容器內檔案的 hash。

use serde_json::json;

use super::{Context, services};
use crate::audit::Audit;
use crate::cli::{Ecosystem, NetworkCmd, PackageCmd, PermissionCmd, Service, UpstreamCmd};
use crate::error::{Error, Result};
use crate::lock::{self, Lock};
use crate::{assets, registry};

/// 網域正規化與驗證 (規則與 WebUI 共用：`uran-web-proto`)；回傳 (網域, 是否含所有子網域)。
pub fn parse_domain(input: &str) -> Result<(String, bool)> {
    uran_web_proto::parse_domain(input).map_err(|why| Error::new(format!("invalid domain {input:?}: {why}")))
}

/// 要 `--yes` 的項目：所有子網域，或 `host:port` 與 IP (非 HTTP 的內容看不到)
fn confirm_wide(entry: &str) -> Result<()> {
    if entry.starts_with('.') {
        return Err(Error::new(format!(
            "{entry} allows every subdomain; add --yes to confirm"
        )));
    }
    if let Some((_, ports)) = uran_web_proto::exact_host(entry) {
        let on = if ports.len() > 1 { " on ports 80 and 443" } else { "" };
        return Err(Error::new(format!(
            "{entry} lets agents open any TCP connection to it{on}; uran logs the destination, time and bytes but not the \
             content; add --yes to confirm"
        )));
    }
    Ok(())
}

/// 套用前的提醒：撤銷 `host:port` 與 IP 會重建 egress
fn warn_revoke(entry: &str) {
    if uran_web_proto::exact_host(entry).is_some() {
        println!("egress restarts to cut open connections to {entry}; other agents' connections drop once");
    }
}

/// 兩個項目是同一台主機，而且有共同的 port (`10.0.0.5` 與 `10.0.0.5:80`)
fn overlaps(a: &str, b: &str) -> bool {
    match (uran_web_proto::exact_host(a), uran_web_proto::exact_host(b)) {
        (Some((ha, pa)), Some((hb, pb))) => ha == hb && pa.iter().any(|p| pb.contains(p)),
        _ => false,
    }
}

/// 仍放行這個 `host:port` 或 IP (的任一個 port) 的 SSH 金鑰 (`uran ssh`，不受白名單的移除與暫停影響)
pub fn ssh_grants(cfg: &crate::config::Config, entry: &str) -> Vec<String> {
    cfg.ssh
        .iter()
        .filter(|(_, k)| !k.paused && k.parsed().is_ok_and(|l| l.iter().any(|d| overlaps(&d.entry(), entry))))
        .map(|(name, _)| name.clone())
        .collect()
}

/// 主機仍因 MCP Server 開放的 (`uran env mcp`，不受白名單的移除與暫停影響)：(Environment, Server)
pub fn mcp_grants(cfg: &crate::config::Config, entry: &str) -> Vec<(String, String)> {
    let host = |url: &str| uran_web_proto::mcp_servers::parse_url(url).ok();
    cfg.environments
        .iter()
        .flat_map(|(env, e)| e.mcp.iter().map(move |(name, s)| (env, name, s)))
        .filter(|(_, _, s)| host(&s.url).is_some_and(|h| crate::agents::covers(entry, &h)))
        .map(|(env, name, _)| (env.clone(), name.clone()))
        .collect()
}

/// 從全域白名單移除或暫停 `entry` 後，仍放行它的：萬用項目、同一台主機的其他項目 (只有一部分 port 也算)、SSH 金鑰 (`ssh.<名稱>`)、MCP Server (`mcp.<Environment>.<名稱>`)
pub fn still_allowed_by(cfg: &crate::config::Config, entry: &str) -> Option<String> {
    covered_by(cfg, entry)
        .or_else(|| {
            assets::active_allowlist(cfg)
                .into_iter()
                .find(|e| e != entry && overlaps(e, entry))
        })
        .or_else(|| ssh_grants(cfg, entry).first().map(|n| format!("ssh.{n}")))
        .or_else(|| mcp_grants(cfg, entry).first().map(|(env, n)| format!("mcp.{env}.{n}")))
}

/// 移除或暫停後，白名單仍有放行它 (或它一部分 port) 的項目
fn note_overlap(cfg: &crate::config::Config, entry: &str, verb: &str) {
    for e in assets::active_allowlist(cfg) {
        if e != entry && (covers_entry(&e, entry) || overlaps(&e, entry)) {
            println!("note: {entry} is still allowed by {e}; {verb} {e} too to block it");
        }
    }
}

fn note_grants(cfg: &crate::config::Config, entry: &str) {
    for (env, name) in mcp_grants(cfg, entry) {
        println!(
            "note: {env} can still connect to the MCP server {name}; `uran env mcp remove {env} {name}` to block it"
        );
    }
    for name in ssh_grants(cfg, entry) {
        let env = &cfg.ssh[&name].environment;
        println!("note: {entry} is still allowed in {env} by the SSH key {name}; `uran ssh pause {name}` to block it");
    }
}

/// 白名單中現在的規則不允許的網域 (舊版加入的，例如 `host.docker.internal`)：(網域, 原因)。
pub fn disallowed_entries(cfg: &crate::config::Config) -> Vec<(String, &'static str)> {
    assets::effective_allowlist(cfg)
        .into_iter()
        .filter_map(|d| uran_web_proto::parse_domain(&d).err().map(|why| (d, why)))
        .collect()
}

pub fn proto_ecosystem(eco: Ecosystem) -> uran_web_proto::Ecosystem {
    match eco {
        Ecosystem::Npm => uran_web_proto::Ecosystem::Npm,
        Ecosystem::Nuget => uran_web_proto::Ecosystem::Nuget,
        Ecosystem::Pypi => uran_web_proto::Ecosystem::Pypi,
    }
}

/// 套件名稱驗證 (規則與 WebUI 共用)；回傳是否含 `*` (大範圍)。
pub fn parse_package(eco: Ecosystem, name: &str) -> Result<bool> {
    uran_web_proto::parse_package(proto_ecosystem(eco), name)
        .map_err(|_| Error::new(format!("invalid {} package name {name:?}", eco.name())))
}

pub(super) fn audit(ctx: &Context, fields: serde_json::Value) {
    if let Ok(a) = Audit::open_host(&ctx.home.root) {
        a.record("settings_changed", fields);
    }
}

/// 只取得全域鎖 (不讀 `settings.toml` 的變更，例如 `~/.uran/claude/`)
pub(super) fn lock_only(ctx: &Context) -> Result<Lock> {
    Lock::wait_at(&ctx.path(lock::START_FILE), "another uran is starting services", 30)
}

/// 白名單的變更與 WebUI (core daemon) 互斥：取得全域鎖後重讀 `settings.toml`，再修改 (不蓋掉對方剛存的變更)。
pub(super) fn lock_and_reload(ctx: &mut Context) -> Result<Lock> {
    let lock = lock_only(ctx)?;
    ctx.cfg = crate::config::Config::load(&ctx.home)?;
    Ok(lock)
}

pub fn network(ctx: &mut Context, cmd: NetworkCmd) -> Result<()> {
    let _lock = match cmd {
        NetworkCmd::List => None,
        _ => Some(lock_and_reload(ctx)?),
    };
    let mut cfg = ctx.cfg.clone();
    let event = match cmd {
        NetworkCmd::List => {
            for d in assets::effective_allowlist(&cfg) {
                if ctx.cfg.network_paused.contains(&d) {
                    println!("{d} (paused)");
                } else {
                    println!("{d}");
                }
            }
            return Ok(());
        }
        NetworkCmd::Pause { .. } | NetworkCmd::Resume { .. } => {
            let (domains, resume, yes) = match cmd {
                NetworkCmd::Resume { domains, yes } => (domains, true, yes),
                NetworkCmd::Pause { domains } => (domains, false, false),
                _ => unreachable!(),
            };
            let domains: Vec<String> = domains.iter().map(|d| d.trim().to_ascii_lowercase()).collect();
            set_paused(&mut cfg, &domains, !resume).map_err(Error::new)?;
            if resume && !yes {
                domains.iter().try_for_each(|d| confirm_wide(d))?;
            }
            for domain in domains.iter().filter(|_| !resume) {
                note_overlap(&cfg, domain, "pause");
                warn_revoke(domain);
                note_grants(&cfg, domain);
            }
            pause_event("network", domains.into_iter().map(Into::into).collect(), !resume)
        }
        NetworkCmd::Allow { domain, yes } => {
            let (domain, _) = parse_domain(&domain)?;
            if !yes {
                confirm_wide(&domain)?;
            }
            if !allow_domain(&mut cfg, &domain).map_err(Error::new)? {
                println!("{domain} is already allowed");
                return Ok(());
            }
            json!({"key": "network", "op": "allow", "value": domain, "loosening": true})
        }
        NetworkCmd::Remove { domain } => {
            let domain = domain.trim().to_ascii_lowercase();
            remove_domain(&mut cfg, &domain).map_err(Error::new)?;
            note_overlap(&cfg, &domain, "remove");
            warn_revoke(&domain);
            note_grants(&cfg, &domain);
            json!({"key": "network", "op": "remove", "value": domain})
        }
    };
    save_and_apply(ctx, cfg, Service::Egress, event)
}

/// 加入白名單 (CLI 與 WebUI 共用；`domain` 已正規化)。已在清單上時回 `false`；暫停中的拒絕並說明要恢復
/// (它在清單上，但 agent 連不到)
pub fn allow_domain(cfg: &mut crate::config::Config, domain: &str) -> std::result::Result<bool, String> {
    if cfg.network_paused.iter().any(|d| d == domain) {
        return Err(format!(
            "{domain} is paused; resume it to allow it again (`uran network resume {domain}`)"
        ));
    }
    let mut list = assets::effective_allowlist(cfg);
    if list.iter().any(|d| d == domain) {
        return Ok(false);
    }
    list.push(domain.to_string());
    cfg.network = Some(list);
    Ok(true)
}

/// 從白名單移除網域 (CLI 與 WebUI 共用)，暫停狀態一併拿掉 (之後再加入時是生效的)。
/// 不在清單上、Claude Code 必要的網域 (同 [`set_paused`]) 拒絕
pub fn remove_domain(cfg: &mut crate::config::Config, domain: &str) -> std::result::Result<(), String> {
    let mut list = assets::effective_allowlist(cfg);
    let before = list.len();
    list.retain(|d| d != domain);
    if list.len() == before {
        return Err(format!("{domain} is not in the allowlist"));
    }
    if crate::agents::REQUIRED_DOMAINS.contains(&domain) {
        return Err(format!("{domain} is required by Claude Code and cannot be removed"));
    }
    cfg.network_paused.retain(|d| list.contains(d));
    cfg.network = Some(list);
    Ok(())
}

/// 生效中、涵蓋 `domain` 的另一個項目：萬用 (`.example.com` 也放行 `example.com`)，或只寫 IP 的 (`10.0.0.5` 也放行 `10.0.0.5:80`)
pub fn covered_by(cfg: &crate::config::Config, domain: &str) -> Option<String> {
    assets::active_allowlist(cfg)
        .into_iter()
        .find(|e| e != domain && covers_entry(e, domain))
}

/// `wide` 放行 `entry` 的全部
fn covers_entry(wide: &str, entry: &str) -> bool {
    if wide.starts_with('.') {
        return entry == &wide[1..] || entry.ends_with(wide);
    }
    match (uran_web_proto::exact_host(wide), uran_web_proto::exact_host(entry)) {
        (Some((hw, pw)), Some((he, pe))) => hw == he && pe.iter().all(|p| pw.contains(p)),
        _ => false,
    }
}

/// 暫停或恢復白名單上的網域 (CLI 與 WebUI 共用)。`domains` 要是清單上的原樣 (小寫，含子網域時以 `.` 開頭)。
/// 不在清單上、已是那個狀態、Claude Code 必要的網域 (暫停會讓登入與編輯容器失效)、仍被生效中的萬用項目涵蓋的都拒絕；
/// 有一個被拒絕就整批不改。涵蓋是以整批暫停後的清單判斷：萬用項目與它涵蓋的可以一起暫停
pub fn set_paused(
    cfg: &mut crate::config::Config,
    domains: &[String],
    paused: bool,
) -> std::result::Result<(), String> {
    let list = assets::effective_allowlist(cfg);
    let mut next = cfg.clone();
    for domain in domains {
        if !list.contains(domain) {
            return Err(format!("{domain} is not in the allowlist"));
        }
        if paused && crate::agents::REQUIRED_DOMAINS.contains(&domain.as_str()) {
            return Err(format!("{domain} is required by Claude Code and cannot be paused"));
        }
        flip(&mut next.network_paused, domain, paused).map_err(|why| format!("{domain} {why}"))?;
    }
    // 仍被涵蓋時，暫停沒有效果：先暫停涵蓋的那個
    if paused && let Some((domain, wide)) = domains.iter().find_map(|d| Some((d, covered_by(&next, d)?))) {
        return Err(format!("{domain} is still allowed by {wide}; pause {wide} first"));
    }
    *cfg = next;
    Ok(())
}

/// 在暫停的清單上加入或移除一項；已是那個狀態時為錯誤
pub(super) fn flip(list: &mut Vec<String>, item: &str, paused: bool) -> std::result::Result<(), &'static str> {
    match (paused, list.iter().any(|x| x == item)) {
        (true, true) => Err("is already paused"),
        (false, false) => Err("is not paused"),
        (true, false) => {
            list.push(item.to_string());
            Ok(())
        }
        (false, true) => {
            list.retain(|x| x != item);
            Ok(())
        }
    }
}

/// 稽核用：一項時是 `value`，多項時是 `items`
pub(super) fn pause_event(key: &str, items: Vec<serde_json::Value>, paused: bool) -> serde_json::Value {
    let mut event = json!({"key": key, "op": if paused { "pause" } else { "resume" }, "loosening": !paused});
    match <[_; 1]>::try_from(items) {
        Ok([serde_json::Value::Object(one)]) => {
            for (k, v) in one {
                event[k] = v;
            }
        }
        Ok([one]) => event["value"] = one,
        Err(many) => event["items"] = many.into(),
    }
    event
}

/// 暫停的套件 (只比對全域清單上的原樣)
pub fn paused_packages(cfg: &crate::config::Config, eco: Ecosystem) -> &[String] {
    match eco {
        Ecosystem::Npm => &cfg.package.npm_paused,
        Ecosystem::Nuget => &cfg.package.nuget_paused,
        Ecosystem::Pypi => &cfg.package.pypi_paused,
    }
}

pub fn paused_packages_mut(cfg: &mut crate::config::Config, eco: Ecosystem) -> &mut Vec<String> {
    match eco {
        Ecosystem::Npm => &mut cfg.package.npm_paused,
        Ecosystem::Nuget => &mut cfg.package.nuget_paused,
        Ecosystem::Pypi => &mut cfg.package.pypi_paused,
    }
}

/// `pattern` 允許的包含 `name` (名稱的寫法照各 registry 的規則，同 Portia)
fn covers_package(eco: Ecosystem, pattern: &str, name: &str) -> bool {
    let fold = |s: &str| super::learn::fold_name(eco, s);
    crate::agents::glob(&fold(pattern), &fold(name))
}

/// 使用者暫停的項目中，涵蓋這個套件的。Agent 申請時用：暫停是使用者的決定，不論加進哪一份清單都拒絕
pub fn package_paused_by(cfg: &crate::config::Config, eco: Ecosystem, name: &str) -> Option<String> {
    paused_packages(cfg, eco)
        .iter()
        .find(|p| covers_package(eco, p, name))
        .cloned()
}

/// 允許 `name` 會讓哪一個暫停的項目失效：寫法不同的同一個套件、範圍涵蓋它，或在它的範圍內
pub(super) fn undoes_pause(cfg: &crate::config::Config, eco: Ecosystem, name: &str) -> Option<String> {
    package_paused_by(cfg, eco, name).or_else(|| {
        let mut paused = paused_packages(cfg, eco).iter();
        paused.find(|p| covers_package(eco, name, p)).cloned()
    })
}

/// 暫停或恢復全域白名單上的套件 (CLI 與 WebUI 共用；規則同 [`set_paused`])：有一個被拒絕就整批不改
pub fn set_packages_paused(
    cfg: &mut crate::config::Config,
    items: &[(Ecosystem, String)],
    paused: bool,
) -> std::result::Result<(), String> {
    let mut next = cfg.clone();
    for (eco, name) in items {
        if !allowlist(cfg, *eco).contains(name) {
            return Err(format!("{} {name} is not in the allowlist", eco.name()));
        }
        flip(paused_packages_mut(&mut next, *eco), name, paused)
            .map_err(|why| format!("{} {name} {why}", eco.name()))?;
    }
    for (eco, name) in items.iter().filter(|_| paused) {
        let active = assets::active_packages(&next, proto_ecosystem(*eco));
        if let Some(wide) = active.iter().find(|p| covers_package(*eco, p, name)) {
            return Err(format!(
                "{} {name} is still allowed by {wide}; pause {wide} first",
                eco.name()
            ));
        }
    }
    // 恢復的項目也允許還暫停著的：要一起恢復
    for (eco, name) in items.iter().filter(|_| !paused) {
        let mut still = paused_packages(&next, *eco).iter();
        if let Some(p) = still.find(|p| covers_package(*eco, name, p)) {
            return Err(format!(
                "{0} {name} would also allow {p}, which is paused; resume them together",
                eco.name()
            ));
        }
    }
    *cfg = next;
    Ok(())
}

/// 加入全域的套件白名單 (CLI 與 WebUI 共用；名稱已檢查)。已在清單上時回 `false`；會允許到暫停中的 ([`undoes_pause`]) 時拒絕並說明
pub fn allow_package(cfg: &mut crate::config::Config, eco: Ecosystem, name: &str) -> std::result::Result<bool, String> {
    if paused_packages(cfg, eco).iter().any(|n| n == name) {
        return Err(format!(
            "{0} {name} is paused; resume it to allow it again (`uran package resume {0} {name}`)",
            eco.name()
        ));
    }
    if allowlist(cfg, eco).iter().any(|n| n == name) {
        return Ok(false);
    }
    if let Some(p) = undoes_pause(cfg, eco, name) {
        return Err(format!(
            "{0} {name} overlaps {p}, which is paused; resume or remove {p} first (`uran package resume {0} {p}`)",
            eco.name()
        ));
    }
    let list = allowlist_mut(cfg, eco);
    list.push(name.to_string());
    Ok(true)
}

/// 從全域的套件白名單移除 (CLI 與 WebUI 共用)，暫停狀態一併拿掉
pub fn remove_package(cfg: &mut crate::config::Config, eco: Ecosystem, name: &str) -> std::result::Result<(), String> {
    let list = allowlist_mut(cfg, eco);
    let before = list.len();
    list.retain(|n| n != name);
    if list.len() == before {
        return Err(format!("{} {name} is not in the allowlist", eco.name()));
    }
    paused_packages_mut(cfg, eco).retain(|n| n != name);
    Ok(())
}

pub fn allowlist(cfg: &crate::config::Config, eco: Ecosystem) -> &[String] {
    match eco {
        Ecosystem::Npm => &cfg.package.npm,
        Ecosystem::Nuget => &cfg.package.nuget,
        Ecosystem::Pypi => &cfg.package.pypi,
    }
}

pub fn allowlist_mut(cfg: &mut crate::config::Config, eco: Ecosystem) -> &mut Vec<String> {
    match eco {
        Ecosystem::Npm => &mut cfg.package.npm,
        Ecosystem::Nuget => &mut cfg.package.nuget,
        Ecosystem::Pypi => &mut cfg.package.pypi,
    }
}

/// 稽核用
pub(super) fn package_items(items: &[(Ecosystem, String)]) -> Vec<serde_json::Value> {
    items
        .iter()
        .map(|(e, n)| json!({"ecosystem": e.name(), "value": n}))
        .collect()
}

pub fn package(ctx: &mut Context, cmd: PackageCmd) -> Result<()> {
    let _lock = match cmd {
        PackageCmd::Allow { .. } | PackageCmd::Remove { .. } | PackageCmd::Pause { .. } | PackageCmd::Resume { .. } => {
            Some(lock_and_reload(ctx)?)
        }
        PackageCmd::List | PackageCmd::Learn { .. } | PackageCmd::Upstream { .. } => None,
    };
    let mut cfg = ctx.cfg.clone();
    let event = match cmd {
        PackageCmd::List => {
            for eco in [Ecosystem::Npm, Ecosystem::Nuget, Ecosystem::Pypi] {
                for name in allowlist(&cfg, eco).iter() {
                    let paused = if paused_packages(&cfg, eco).contains(name) {
                        " (paused)"
                    } else {
                        ""
                    };
                    println!("{} {name}{paused}", eco.name());
                }
            }
            return Ok(());
        }
        PackageCmd::Allow { ecosystem, name, yes } => {
            if parse_package(ecosystem, &name)? && !yes {
                return Err(Error::new(format!(
                    "{name} matches many packages; add --yes to confirm"
                )));
            }
            if !allow_package(&mut cfg, ecosystem, &name).map_err(Error::new)? {
                println!("{} {name} is already allowed", ecosystem.name());
                return Ok(());
            }
            json!({"key": "package", "op": "allow", "ecosystem": ecosystem.name(), "value": name, "loosening": true})
        }
        PackageCmd::Pause { .. } | PackageCmd::Resume { .. } => {
            let (ecosystem, names, resume, yes) = match cmd {
                PackageCmd::Resume { ecosystem, names, yes } => (ecosystem, names, true, yes),
                PackageCmd::Pause { ecosystem, names } => (ecosystem, names, false, false),
                _ => unreachable!(),
            };
            let items: Vec<_> = names.into_iter().map(|n| (ecosystem, n)).collect();
            set_packages_paused(&mut cfg, &items, !resume).map_err(Error::new)?;
            if let Some((_, name)) = items.iter().find(|(_, n)| resume && !yes && n.contains('*')) {
                return Err(Error::new(format!(
                    "{name} matches many packages; add --yes to confirm"
                )));
            }
            pause_event("package", package_items(&items), !resume)
        }
        PackageCmd::Learn { cmd } => return super::learn::run(ctx, cmd),
        PackageCmd::Upstream { cmd } => return upstream(ctx, cmd),
        PackageCmd::Remove { ecosystem, name } => {
            remove_package(&mut cfg, ecosystem, &name).map_err(Error::new)?;
            json!({"key": "package", "op": "remove", "ecosystem": ecosystem.name(), "value": name})
        }
    };
    save_and_apply(ctx, cfg, Service::Portia, event)
}

/// 存檔、重寫 `build/` 的設定檔，並套用到執行中的服務 (egress 熱載、portia 重建)。
/// 稽核在存檔成功後才寫入。
/// `uran permission`：動作 (`permissions.<動作>`) 與規則 (`permissions.rules`) 的模式。存檔後重寫 managed-settings
/// (規則在 agent 下次啟動時生效；動作立即生效)
pub fn permission(ctx: &mut Context, cmd: PermissionCmd) -> Result<()> {
    use crate::permits::{self, Mode};
    if cmd == PermissionCmd::List {
        for a in permits::ACTIONS {
            let now = permits::action_mode(&ctx.cfg, a);
            println!("{a}\t{}\tdefault ask", now.as_str());
        }
        for (r, e) in permits::embedded_rules()? {
            let (now, def) = (
                permits::rule_mode(&ctx.cfg, &r, e),
                permits::default_mode(&ctx.cfg, &r, e),
            );
            let kind = permits::risk(&r);
            // 可以 `uran config set permissions.<群組>` 一起設定的規則標出群組
            let note = match permits::GROUPS.iter().find(|(_, k)| *k == kind) {
                Some((key, _)) => format!("\t{key}"),
                None if kind == permits::Risk::High => "\thigh risk".into(),
                None => String::new(),
            };
            println!("{r}\t{}\tdefault {}{note}", now.as_str(), def.as_str());
        }
        return Ok(());
    }
    let _lock = lock_and_reload(ctx)?;
    let mut cfg = ctx.cfg.clone();
    let (name, mode, yes) = match cmd {
        PermissionCmd::Set { name, mode, yes } => (name, Some(mode), yes),
        PermissionCmd::Unset { name, yes } => (name, None, yes),
        PermissionCmd::List => unreachable!(),
    };
    let map = if permits::ACTIONS.contains(&name.as_str()) {
        &mut cfg.permissions.actions
    } else {
        &mut cfg.permissions.rules
    };
    match &mode {
        Some(m) => {
            if Mode::parse(m).is_none() {
                return Err(Error::new("mode must be deny, ask, notify or silent"));
            }
            map.insert(name.clone(), m.clone());
        }
        None => {
            map.remove(&name);
        }
    }
    cfg.check()?;
    let loosening = permits::loosened(&ctx.cfg, &cfg);
    if loosening && !yes {
        return Err(Error::new(format!(
            "{name}: this runs actions without asking you first; add --yes to confirm"
        )));
    }
    let event = json!({"key": "permissions", "op": if mode.is_some() { "set" } else { "unset" }, "name": name,
        "value": mode, "loosening": loosening});
    cfg.save(&ctx.home)?;
    ctx.cfg = cfg;
    audit(ctx, event);
    assets::write_build_dir(&ctx.home.build_dir(), &ctx.cfg, super::learn::portia_until(&ctx.home))?;
    println!("{}", permission_effect(&name));
    Ok(())
}

/// `uran permission set|unset` 何時生效：動作由 daemon 每次讀取，規則在 managed-settings
fn permission_effect(name: &str) -> &'static str {
    if crate::permits::ACTIONS.contains(&name) {
        "saved; applies to the next request"
    } else {
        "saved; rules take effect when the agents start next time"
    }
}

/// 改一條規則的模式 (WebUI 的「永久允許」)：持鎖重讀設定、存檔、重寫 managed-settings 並寫稽核
pub(super) fn set_rule_mode(ctx: &Context, rule: &str, mode: crate::permits::Mode) -> Result<()> {
    let _lock = Lock::wait_at(&ctx.path(lock::START_FILE), "another uran is starting services", 30)?;
    let mut cfg = crate::config::Config::load(&ctx.home)?;
    cfg.permissions
        .rules
        .insert(rule.to_string(), mode.as_str().to_string());
    cfg.check()?;
    cfg.save(&ctx.home)?;
    assets::write_build_dir(&ctx.home.build_dir(), &cfg, super::learn::portia_until(&ctx.home))?;
    audit(
        ctx,
        json!({"key": "permissions", "op": "set", "name": rule, "value": mode.as_str(), "loosening": true}),
    );
    Ok(())
}

pub(super) fn save_and_apply(
    ctx: &mut Context,
    cfg: crate::config::Config,
    service: Service,
    event: serde_json::Value,
) -> Result<()> {
    cfg.save(&ctx.home)?;
    ctx.cfg = cfg;
    audit(ctx, event);
    assets::write_build_dir(&ctx.home.build_dir(), &ctx.cfg, super::learn::portia_until(&ctx.home))?;
    apply(ctx, service)
}

/// 套用到執行中的服務。Portia：先寫出私有 registry 的憑證；缺少時不重建 (Portia 讀不到憑證會拒絕啟動)。
fn apply(ctx: &Context, service: Service) -> Result<()> {
    if service == Service::Portia {
        let missing = assets::write_registry_credentials(&ctx.home, &ctx.cfg)?;
        if !missing.is_empty() {
            println!(
                "saved; portia is not restarted until the registry credential is set: uran secret set {}",
                missing.join(", ")
            );
            return Ok(());
        }
    }
    let applied = match ctx.engine() {
        Ok(_) => services::apply(ctx, service)?,
        Err(_) => false,
    };
    if !applied {
        println!("saved; applies when services start (uran start)");
        return Ok(());
    }
    println!("applied");
    Ok(())
}

/// 設定中需要憑證的私有 registry。
pub(super) fn upstream_with_auth<'a>(cfg: &'a crate::config::Config, name: &str) -> Option<&'a registry::Upstream> {
    cfg.package
        .upstreams
        .private()
        .find(|u| u.name == name && u.auth != registry::Auth::None)
}

/// 憑證的格式 (單行可見 ASCII 由 `secrets` 檢查)：Basic 必須是 `帳號:密碼`。
pub(super) fn check_credential(auth: registry::Auth, value: &str) -> Result<()> {
    if auth == registry::Auth::Basic && !assets::valid_basic(value) {
        return Err(Error::new("basic auth expects user:password"));
    }
    Ok(())
}

/// `uran secret list` 的 registry 憑證：(秘密名稱, 說明)。
pub(super) fn registry_secrets(cfg: &crate::config::Config) -> Vec<(String, String)> {
    cfg.package
        .upstreams
        .all()
        .filter_map(|(eco, u)| {
            let about = format!(
                "{} credential for the {} registry {} (portia only)",
                u.auth.name(),
                eco.name(),
                u.name
            );
            u.secret().map(|s| (s, about))
        })
        .collect()
}

/// `uran secret set registry-<名稱>`：更換私有 registry 的憑證並重建 portia。上游必須已設定且需要憑證。
pub(super) fn set_registry_secret(
    ctx: &Context,
    secret: &str,
    name: &str,
    read: impl FnOnce() -> Result<String>,
) -> Result<()> {
    let auth = |cfg: &crate::config::Config| {
        upstream_with_auth(cfg, name).map(|u| u.auth).ok_or_else(|| {
            Error::new(format!(
                "no upstream named {name} needs a credential; see `uran package upstream list`"
            ))
        })
    };
    // 先讀值再取鎖：等使用者輸入時不擋住其他變更；取得鎖後以當時的設定再檢查一次
    auth(&crate::config::Config::load_readonly(&ctx.home)?)?;
    let value = read()?;
    let _lock = lock_only(ctx)?;
    let cfg = crate::config::Config::load(&ctx.home)?;
    check_credential(auth(&cfg)?, &value)?;
    crate::secrets::set(&ctx.home, secret, &value)?;
    audit(ctx, json!({"key": "secret", "op": "set", "name": secret}));
    let fresh = Context::with(ctx.home.clone(), cfg);
    apply(&fresh, Service::Portia)
}

/// `uran secret unset registry-<名稱>`：上游還在使用時拒絕 (Portia 會因讀不到憑證而無法啟動)。
pub(super) fn unset_registry_secret(ctx: &Context, secret: &str, name: &str) -> Result<()> {
    let cfg = crate::config::Config::load(&ctx.home)?;
    if upstream_with_auth(&cfg, name).is_some() {
        return Err(Error::new(format!(
            "{secret} is used by the upstream {name}; remove it first (uran package upstream remove)"
        )));
    }
    crate::secrets::unset(&ctx.home, secret)?;
    audit(ctx, json!({"key": "secret", "op": "unset", "name": secret}));
    Ok(())
}

/// `public_redirect = next` 的風險 (dependency confusion)
const PUBLIC_REDIRECT_RISK: &str = "when this registry redirects a package to the public registry, portia asks the next \
     upstream instead of failing: a private package it stops serving (deleted, or its credential expired) can be \
     replaced by a public package of the same name";

fn read_ca(path: &std::path::Path) -> Result<String> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(128 * 1024).read_to_string(&mut text))
        .map_err(|e| Error::io(path.display(), e))?;
    registry::check_ca(&text)?;
    Ok(text)
}

fn print_upstreams(cfg: &crate::config::Config) -> Result<()> {
    for eco in [Ecosystem::Npm, Ecosystem::Nuget] {
        let list = cfg.package.upstreams.list(eco)?;
        if list.is_empty() {
            println!(
                "{} 1 {} {} (default)",
                eco.name(),
                registry::PUBLIC,
                registry::public_url(eco)?
            );
        }
        for (i, u) in list.iter().enumerate() {
            let url = u.url.as_deref().unwrap_or(registry::public_url(eco)?);
            let mut line = format!("{} {} {} {url}", eco.name(), i + 1, u.name);
            if let Some(secret) = u.secret() {
                line.push_str(&format!(" auth={} secret={secret}", u.auth.name()));
            }
            if u.ca.is_some() {
                line.push_str(" ca");
            }
            if u.allow_http {
                line.push_str(" http");
            }
            if !u.public_redirect.is_deny() {
                line.push_str(&format!(" public_redirect={}", u.public_redirect.name()));
            }
            println!("{line}");
        }
    }
    Ok(())
}

/// 加入私有上游：名稱重複、設定不合法時拒絕
fn add_upstream(cfg: &mut crate::config::Config, eco: Ecosystem, up: &registry::Upstream) -> Result<()> {
    if cfg.package.upstreams.private().any(|u| u.name == up.name) {
        return Err(Error::new(format!(
            "{} already exists; remove it first or choose another name",
            up.name
        )));
    }
    registry::add(cfg.package.upstreams.list_mut(eco)?, up.clone());
    cfg.check()
}

/// `uran package upstream`：私有 registry 與順序。憑證不經參數 (從 stdin 讀，存成秘密)。
fn upstream(ctx: &mut Context, cmd: UpstreamCmd) -> Result<()> {
    upstream_with(ctx, cmd, super::settings::read_value)
}

/// 同 [`upstream`]；`read` 讀入名稱對應的憑證
fn upstream_with(ctx: &mut Context, cmd: UpstreamCmd, read: impl FnOnce(&str) -> Result<String>) -> Result<()> {
    if cmd == UpstreamCmd::List {
        return print_upstreams(&ctx.cfg);
    }
    // 先檢查並讀入憑證再取鎖：等使用者輸入時不擋住其他變更；取得鎖後以當時的設定再檢查一次
    let mut new = None;
    // 以 IP 位址表示的 npm registry ([`registry::hosts`] 不含)
    let mut by_ip = None;
    if let UpstreamCmd::Add {
        ecosystem,
        name,
        url,
        auth,
        ca,
        allow_http,
        public_redirect,
        yes,
    } = &cmd
    {
        let url = registry::check_url(*ecosystem, url, *allow_http)?;
        if !registry::valid_name(name) {
            return Err(Error::new(format!(
                "invalid upstream name {name:?} (lowercase letters, digits and -; `public` is reserved)"
            )));
        }
        if *ecosystem == Ecosystem::Npm {
            by_ip = registry::ip_host(&url).map(str::to_string);
        }
        let up = registry::Upstream {
            name: name.clone(),
            url: Some(url.clone()),
            auth: *auth,
            allow_http: *allow_http,
            ca: ca.as_deref().map(read_ca).transpose()?,
            public_redirect: *public_redirect,
        };
        add_upstream(&mut ctx.cfg.clone(), *ecosystem, &up)?;
        if !yes {
            return Err(Error::new(format!(
                "portia will connect to {url} and try it before the public registry{}{}; add --yes to confirm",
                if *allow_http { " over plain http" } else { "" },
                if public_redirect.is_deny() {
                    String::new()
                } else {
                    format!(". {PUBLIC_REDIRECT_RISK}")
                }
            )));
        }
        let credential = match up.secret() {
            Some(secret) => {
                let value = read(&secret)?;
                check_credential(*auth, &value)?;
                Some((secret, value))
            }
            None => None,
        };
        new = Some((up, credential));
    }
    let _lock = lock_and_reload(ctx)?;
    let mut cfg = ctx.cfg.clone();
    // 移除後不再使用的秘密
    let mut drop_secret = None;
    // 加入時寫入的憑證與它原本的值 (存檔失敗時還原)
    let mut added_secret = None;
    let event = match cmd {
        UpstreamCmd::List => return Ok(()),
        UpstreamCmd::Add { ecosystem, .. } => {
            let (up, credential) = new.ok_or_else(|| Error::new("no upstream to add"))?;
            add_upstream(&mut cfg, ecosystem, &up)?;
            if let Some((secret, value)) = credential {
                // 讀不到的殘留視為沒有 (同 WebUI)
                let old = crate::secrets::get(&ctx.home, &secret).unwrap_or(None);
                crate::secrets::set(&ctx.home, &secret, &value)?;
                added_secret = Some((secret, old));
            }
            json!({"key": "package.upstream", "op": "add", "ecosystem": ecosystem.name(), "name": up.name,
                   "url": up.url, "auth": up.auth.name(), "allow_http": up.allow_http, "ca": up.ca.is_some(),
                   "public_redirect": up.public_redirect.name(), "loosening": true})
        }
        UpstreamCmd::Remove { ecosystem, name, yes } => {
            let list = cfg.package.upstreams.list_mut(ecosystem)?;
            let (out, widens) = registry::remove(list, &name)?;
            if widens && !yes {
                return Err(Error::new(format!(
                    "after removing {name}, its package names resolve from the public registry; add --yes to confirm"
                )));
            }
            *list = out;
            if name != registry::PUBLIC {
                drop_secret = Some(registry::secret_name(&name));
            }
            json!({"key": "package.upstream", "op": "remove", "ecosystem": ecosystem.name(), "name": name,
                   "loosening": widens})
        }
        UpstreamCmd::PublicRedirect {
            ecosystem,
            name,
            value,
            yes,
        } => {
            let list = cfg.package.upstreams.list_mut(ecosystem)?;
            let (out, widens) = registry::set_public_redirect(list, &name, value)?;
            if widens && !yes {
                return Err(Error::new(format!("{PUBLIC_REDIRECT_RISK}; add --yes to confirm")));
            }
            *list = out;
            json!({"key": "package.upstream", "op": "public_redirect", "ecosystem": ecosystem.name(), "name": name,
                   "value": value.name(), "loosening": widens})
        }
        UpstreamCmd::Order { ecosystem, names, yes } => {
            let list = cfg.package.upstreams.list_mut(ecosystem)?;
            let (out, widens) = registry::reorder(list, &names)?;
            if widens && !yes {
                return Err(Error::new(format!(
                    "{} before a private registry lets anyone publish a package there under a private name; add --yes to confirm",
                    registry::PUBLIC
                )));
            }
            *list = out;
            json!({"key": "package.upstream", "op": "order", "ecosystem": ecosystem.name(), "value": names,
                   "loosening": widens})
        }
    };
    if let Err(e) = cfg.save(&ctx.home) {
        if let Some((secret, old)) = added_secret {
            match old {
                Some(v) => crate::secrets::set(&ctx.home, &secret, &v)?,
                None => crate::secrets::unset(&ctx.home, &secret)?,
            }
        }
        return Err(e);
    }
    if let Some((secret, _)) = added_secret {
        audit(ctx, json!({"key": "secret", "op": "set", "name": secret}));
    }
    if let Some(host) = &by_ip {
        println!(
            "note: a project whose .npmrc or lockfile names {host} cannot install through portia, because uran redirects registries by host name; use the registry's host name in the project and here"
        );
    }
    let hosts = registry::host_names(&ctx.cfg.package.upstreams);
    let moved = hosts != registry::host_names(&cfg.package.upstreams);
    let applied = save_and_apply(ctx, cfg, Service::Portia, event);
    if moved && applied.is_ok() {
        let fresh = &crate::config::Config::load_readonly(&ctx.home)?;
        let all = registry::host_names(&fresh.package.upstreams);
        for env in crate::agents::environment_names(&fresh.environments) {
            let through = assets::portia_hosts(fresh, &env);
            for h in all.iter().filter(|h| !through.contains(h)) {
                println!(
                    "{h} is in the network allowlist of environment {env}: npm connects to it directly there, not through portia, when a project's .npmrc names it"
                );
            }
        }
        println!(
            "agent containers pick up the npm registry addresses when they are recreated: run `uran start` once no session is open"
        );
    }
    // 設定已存檔、不再引用：刪除憑證。在稽核與套用之後，刪除失敗時不會漏掉它們
    if let Some(secret) = drop_secret {
        crate::secrets::unset(&ctx.home, &secret)?;
    }
    applied
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pause(cfg: &mut crate::config::Config, domains: &[&str]) -> std::result::Result<(), String> {
        set_paused(cfg, &domains.iter().map(|d| d.to_string()).collect::<Vec<_>>(), true)
    }

    /// 只提示放行同一台主機、同一個 port 的 SSH 金鑰
    #[test]
    fn ssh_keys_that_still_allow_a_port_are_named() {
        let mut cfg = crate::config::Config::default();
        for (name, to) in [
            ("a", "x@h.example:22"),
            ("b", "y@h.example:22"),
            ("c", "x@h.example:2222"),
        ] {
            cfg.ssh.insert(name.into(), crate::ssh::tests::key("default", to));
        }
        assert_eq!(ssh_grants(&cfg, "h.example:22"), ["a", "b"]);
        assert_eq!(ssh_grants(&cfg, "h.example:2222"), ["c"]);
        for other in ["h.example", "example:22", ".h.example", "h.example:2"] {
            assert!(ssh_grants(&cfg, other).is_empty(), "{other}");
        }
    }

    /// 暫停：仍被生效中的萬用項目涵蓋時拒絕 (Squid 的 `.github.com` 也放行 `github.com`)；
    /// 名稱只是結尾相同 (`evilgithub.com`)、萬用項目已暫停時可以
    #[test]
    fn pausing_a_domain_still_covered_by_a_wildcard_is_refused() {
        let mut cfg = crate::config::Config {
            network: Some(
                ["github.com", ".github.com", "api.github.com", "evilgithub.com", ".com"]
                    .map(String::from)
                    .to_vec(),
            ),
            ..Default::default()
        };
        for d in ["github.com", "api.github.com", ".github.com", "evilgithub.com"] {
            let err = pause(&mut cfg, &[d]).unwrap_err();
            assert!(err.contains("still allowed by"), "{d}: {err}");
        }
        pause(&mut cfg, &[".com"]).unwrap();
        pause(&mut cfg, &["evilgithub.com"]).unwrap();
        assert_eq!(
            pause(&mut cfg, &["github.com"]).unwrap_err(),
            "github.com is still allowed by .github.com; pause .github.com first"
        );
        pause(&mut cfg, &[".github.com"]).unwrap();
        pause(&mut cfg, &["github.com"]).unwrap();
        pause(&mut cfg, &["api.github.com"]).unwrap();
        assert_eq!(
            cfg.network_paused,
            [".com", "evilgithub.com", ".github.com", "github.com", "api.github.com"]
        );
    }

    /// 批次：以整批暫停後的清單判斷涵蓋；有一個不能改就整批不改
    #[test]
    fn pausing_domains_is_all_or_nothing() {
        let mut cfg = crate::config::Config {
            network: Some(
                ["api.anthropic.com", "github.com", ".github.com", "pypi.org"]
                    .map(String::from)
                    .to_vec(),
            ),
            ..Default::default()
        };
        let before = cfg.clone();
        for bad in [
            &["pypi.org", "api.anthropic.com"][..],
            &["pypi.org", "github.com"],
            &["pypi.org", "nope.example"],
            &["pypi.org", "PyPI.org"],
            &["pypi.org", "pypi.org."],
            &["pypi.org", ".pypi.org"],
            &["pypi.org", "pypi.org"],
        ] {
            assert!(pause(&mut cfg, bad).is_err(), "{bad:?}");
            assert_eq!(cfg, before, "{bad:?}");
        }
        // 萬用項目與它涵蓋的可以一起暫停，順序無關
        pause(&mut cfg, &["github.com", ".github.com"]).unwrap();
        assert_eq!(assets::active_allowlist(&cfg), ["api.anthropic.com", "pypi.org"]);
        let both = [".github.com".to_string(), "pypi.org".to_string()];
        assert!(set_paused(&mut cfg, &both, false).is_err(), "one is not paused");
        assert_eq!(cfg.network_paused.len(), 2);
    }

    /// 套件：暫停的不寫進 Portia、不算在 Environment 的清單；名稱寫法不同的涵蓋 (NuGet 不分大小寫、PyPI 的 `-_.`) 也擋
    #[test]
    fn paused_packages_are_not_allowed() {
        use Ecosystem::{Npm, Nuget, Pypi};
        let mut cfg = crate::config::Config::default();
        for (e, l) in [
            (Npm, &["react", "@types/*", "@types/node", "React"][..]),
            (Nuget, &["Dapper", "dapper", "Newtonsoft.*", "newtonsoft.json"]),
            (Pypi, &["typing_extensions", "typing-extensions", "requests"]),
        ] {
            *allowlist_mut(&mut cfg, e) = l.iter().map(|s| s.to_string()).collect();
        }
        let before = cfg.clone();
        let mut pause = |l: &[(Ecosystem, &str)], paused: bool| {
            let l: Vec<_> = l.iter().map(|(e, n)| (*e, n.to_string())).collect();
            let r = set_packages_paused(&mut cfg, &l, paused);
            (r, cfg.clone())
        };
        for (items, why) in [
            (&[(Npm, "react"), (Npm, "@types/node")][..], "covered by @types/*"),
            (&[(Npm, "react"), (Nuget, "Dapper")], "still allowed in another case"),
            (&[(Npm, "react"), (Nuget, "newtonsoft.json")], "covered in another case"),
            (&[(Npm, "react"), (Pypi, "typing_extensions")], "the same PyPI name"),
            (&[(Npm, "react"), (Pypi, "react")], "another registry"),
            (&[(Npm, "react"), (Npm, "react ")], "not the listed form"),
            (&[(Npm, "react"), (Npm, "react")], "twice"),
        ] {
            let (r, now) = pause(items, true);
            assert!(r.is_err() && now == before, "{why}: {r:?}");
        }
        let all = [
            (Npm, "react"),
            (Npm, "@types/node"),
            (Npm, "@types/*"),
            (Nuget, "Dapper"),
            (Nuget, "dapper"),
            (Pypi, "typing-extensions"),
            (Pypi, "typing_extensions"),
        ];
        let (r, now) = pause(&all, true);
        r.unwrap();
        now.check().unwrap();
        let active = |e| assets::active_packages(&now, e);
        assert_eq!(active(uran_web_proto::Ecosystem::Npm), ["React"]);
        assert_eq!(active(uran_web_proto::Ecosystem::Pypi), ["requests"]);
        let toml: toml::Table = assets::render_portia(&now, None).unwrap().parse().unwrap();
        assert_eq!(toml["npm"]["allow"].as_array().unwrap().len(), 1);
        assert_eq!(toml["nuget"]["allow"].as_array().unwrap().len(), 2);
        assert_eq!(toml["pypi"]["allow"].as_array().unwrap().len(), 1);
        let env = crate::agents::EnvironmentConfig::default();
        assert_eq!(
            assets::environment_packages(&now, &env, uran_web_proto::Ecosystem::Npm),
            ["React"]
        );
        assert_eq!(allowlist(&now, Npm).len(), 4, "still listed");
        // agent 不能換寫法申請暫停的套件
        for (e, n) in [(Npm, "@types/react"), (Nuget, "DAPPER"), (Pypi, "Typing.Extensions")] {
            assert!(package_paused_by(&now, e, n).is_some(), "{n}");
        }
        assert_eq!(package_paused_by(&now, Npm, "React"), None);
        let mut next = now.clone();
        assert!(
            allow_package(&mut next, Npm, "react")
                .unwrap_err()
                .contains("is paused")
        );
        // 換寫法、涵蓋它的範圍、在暫停的範圍內：都會讓暫停失效
        for (e, n) in [
            (Nuget, "DAPPER"),
            (Nuget, "dap*"),
            (Pypi, "Typing.Extensions"),
            (Pypi, "typing-*"),
            (Npm, "@types/react"),
            (Npm, "@types/n*"),
            (Npm, "@*"),
            (Npm, "*"),
        ] {
            let r = allow_package(&mut next, e, n);
            assert!(r.as_ref().is_err_and(|why| why.contains("paused")), "{n}: {r:?}");
        }
        assert_eq!(next, now);
        for (e, n) in [(Npm, "react-dom"), (Npm, "types"), (Pypi, "dapper")] {
            assert_eq!(allow_package(&mut now.clone(), e, n), Ok(true), "{n}");
        }
        // 只恢復範圍或其中一種寫法時，還暫停著的也會跟著允許
        for (items, ok) in [
            (&[(Npm, "@types/*")][..], false),
            (&[(Nuget, "Dapper")], false),
            (&[(Npm, "@types/*"), (Npm, "@types/node")], true),
            (&[(Npm, "@types/node")], true),
        ] {
            let items: Vec<_> = items.iter().map(|(e, n)| (*e, n.to_string())).collect();
            let r = set_packages_paused(&mut now.clone(), &items, false);
            assert_eq!(r.is_ok(), ok, "{items:?}: {r:?}");
        }
        // 移除時暫停狀態一併拿掉，之後再加入是生效的
        remove_package(&mut next, Npm, "react").unwrap();
        assert_eq!(allow_package(&mut next, Npm, "react"), Ok(true));
        assert!(assets::active_packages(&next, uran_web_proto::Ecosystem::Npm).contains(&"react".to_string()));
        let (r, now) = pause(&all, false);
        r.unwrap();
        assert_eq!(now, before);
    }

    /// 只寫 IP 的項目涵蓋它的 80、443：暫停 `host:80` 沒有效果時說明，其他 port 與反方向不算；兩者都要 `--yes`
    #[test]
    fn a_bare_ip_covers_its_web_ports() {
        let mut cfg = crate::config::Config {
            network: Some(["10.0.0.5", "10.0.0.5:80", "10.0.0.5:8080"].map(String::from).to_vec()),
            ..Default::default()
        };
        assert_eq!(covered_by(&cfg, "10.0.0.5:80").as_deref(), Some("10.0.0.5"));
        for other in ["10.0.0.5", "10.0.0.5:8080", "10.0.0.50:80", "x.example:80"] {
            assert_eq!(covered_by(&cfg, other), None, "{other}");
        }
        // 移除、暫停只寫 IP 的項目後，仍有一部分 port 放行：要說明 (不擋)
        assert_eq!(still_allowed_by(&cfg, "10.0.0.5").as_deref(), Some("10.0.0.5:80"));
        for other in ["10.0.0.5:8080", "10.0.0.50"] {
            assert_eq!(still_allowed_by(&cfg, other), None, "{other}");
        }
        let mut ssh = crate::config::Config::default();
        ssh.ssh
            .insert("nas".into(), crate::ssh::tests::key("default", "me@10.0.0.6:443"));
        assert_eq!(still_allowed_by(&ssh, "10.0.0.6").as_deref(), Some("ssh.nas"));
        assert!(pause(&mut cfg, &["10.0.0.5:80"]).is_err());
        pause(&mut cfg, &["10.0.0.5"]).unwrap();
        pause(&mut cfg, &["10.0.0.5:80"]).unwrap();
        for entry in ["10.0.0.5", "10.0.0.5:8080", ".example.com"] {
            assert!(confirm_wide(entry).is_err(), "{entry}");
        }
        assert!(confirm_wide("example.com").is_ok());
    }

    #[test]
    fn domains_are_normalized() {
        assert_eq!(parse_domain("Example.COM").unwrap(), ("example.com".into(), false));
        assert_eq!(parse_domain(" .github.com ").unwrap(), (".github.com".into(), true));
        assert_eq!(parse_domain("GitHub.com").unwrap(), ("github.com".into(), false));
        assert_eq!(
            parse_domain("xn--fiqs8s.example.tw").unwrap().0,
            "xn--fiqs8s.example.tw"
        );
        assert_eq!(parse_domain("api.example.co.uk").unwrap().0, "api.example.co.uk");
    }

    #[test]
    fn dangerous_domains_are_rejected() {
        for bad in [
            "",
            ".",
            "com",
            ".com",
            "localhost",
            "example.com.",
            "127.0.0.1",
            "169.254.169.254",
            "[::1]",
            "co.uk",
            ".com.tw",
            "nip.io",
            "10.0.0.1.nip.io",
            "x.sslip.io",
            "a..b",
            "-a.com",
            "a-.com",
            "a_b.com",
            "*.example.com",
            "example.com\n.com",
            "example.com/path",
            "exa mple.com",
            "例子.com",
            &format!("{}.com", "a".repeat(64)),
            // 主機與區域網路的名稱 (容器經 gateway 連回主機)
            "host.docker.internal",
            "host.containers.internal",
            "foo.localhost",
            "printer.local",
            "router.home.arpa",
        ] {
            assert!(parse_domain(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn old_entries_that_break_the_rules_are_reported() {
        let mut cfg = crate::config::Config::default();
        assert!(disallowed_entries(&cfg).is_empty(), "the defaults follow the rules");
        cfg.network = Some(vec![
            "pypi.org".into(),
            "host.docker.internal".into(),
            ".lan.example.com".into(),
            "nas.lan".into(),
        ]);
        let bad: Vec<String> = disallowed_entries(&cfg).into_iter().map(|(d, _)| d).collect();
        assert_eq!(bad, ["host.docker.internal", "nas.lan"]);
    }

    #[test]
    fn package_names_are_checked() {
        assert!(!parse_package(Ecosystem::Npm, "react").unwrap());
        assert!(parse_package(Ecosystem::Npm, "@types/*").unwrap());
        assert!(!parse_package(Ecosystem::Nuget, "Newtonsoft.Json").unwrap());
        assert!(parse_package(Ecosystem::Pypi, "*").unwrap());
        assert!(!parse_package(Ecosystem::Npm, "JSONStream").unwrap());
        for (eco, bad) in [
            (Ecosystem::Npm, "Re%61ct"),
            (Ecosystem::Npm, "a\nb"),
            (Ecosystem::Npm, "a\"b"),
            (Ecosystem::Nuget, "a/b"),
            (Ecosystem::Pypi, "a b"),
            (Ecosystem::Pypi, ""),
        ] {
            assert!(parse_package(eco, bad).is_err(), "{bad:?}");
        }
    }

    fn ctx(cfg: crate::config::Config) -> (tempfile::TempDir, Context) {
        let t = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&t.path().join("u")).unwrap();
        cfg.save(&home).unwrap();
        (t, Context::for_test(home, cfg))
    }

    fn audits(ctx: &Context) -> String {
        std::fs::read_dir(ctx.path(crate::audit::HOST_DIR))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
            .collect()
    }

    /// 等使用者輸入憑證時不持有全域鎖；輸入期間設定改變 (同名的上游已加入、上游已移除) 時拒絕，不留下憑證
    #[test]
    fn credentials_are_read_without_the_lock() {
        let (_t, mut ctx) = ctx(crate::config::Config::default());
        let root = ctx.home.clone();
        let free = || drop(Lock::acquire_at(&root.path(lock::START_FILE), "held").unwrap());
        let add = |name: &str| UpstreamCmd::Add {
            ecosystem: Ecosystem::Npm,
            name: name.into(),
            url: "https://nexus.example.com/repository/npm/".into(),
            auth: registry::Auth::Bearer,
            ca: None,
            allow_http: false,
            public_redirect: registry::PublicRedirect::Deny,
            yes: true,
        };
        upstream_with(&mut ctx, add("nexus"), |_| {
            free();
            Ok("token-12345".into())
        })
        .unwrap();
        set_registry_secret(&ctx, "registry-nexus", "nexus", || {
            free();
            Ok("token-67890".into())
        })
        .unwrap();
        assert!(crate::secrets::is_set(&ctx.home, "registry-nexus").unwrap());
        // 輸入期間別人加了同名的上游
        let err = upstream_with(&mut ctx, add("late"), |_| {
            let mut cfg = crate::config::Config::load(&root).unwrap();
            let mut other = cfg.package.upstreams.private().next().unwrap().clone();
            other.name = "late".into();
            add_upstream(&mut cfg, Ecosystem::Npm, &other).unwrap();
            cfg.save(&root).unwrap();
            Ok("token-12345".into())
        })
        .unwrap_err();
        assert!(err.0.contains("already exists"), "{err}");
        assert!(!crate::secrets::is_set(&ctx.home, "registry-late").unwrap());
        // 輸入期間上游被移除
        let err = set_registry_secret(&ctx, "registry-late", "late", || {
            crate::config::Config::default().save(&root).unwrap();
            Ok("token-12345".into())
        })
        .unwrap_err();
        assert!(err.0.contains("no upstream named"), "{err}");
        assert!(!crate::secrets::is_set(&ctx.home, "registry-late").unwrap());
    }

    /// 放寬的變更在稽核記 loosening (CLI 與 WebUI 相同)；收緊的不記
    #[test]
    fn loosening_changes_are_marked_in_the_audit() {
        let (_t, mut ctx) = ctx(crate::config::Config::default());
        network(
            &mut ctx,
            NetworkCmd::Allow {
                domain: ".example.com".into(),
                yes: true,
            },
        )
        .unwrap();
        package(
            &mut ctx,
            PackageCmd::Allow {
                ecosystem: Ecosystem::Npm,
                name: "react".into(),
                yes: false,
            },
        )
        .unwrap();
        let mode = |ctx: &mut Context, mode: &str| {
            let cmd = PermissionCmd::Set {
                name: "forward".into(),
                mode: mode.into(),
                yes: true,
            };
            permission(ctx, cmd).unwrap();
        };
        mode(&mut ctx, "silent");
        let log = audits(&ctx);
        assert_eq!(log.lines().count(), 3, "{log}");
        assert!(log.lines().all(|l| l.contains(r#""loosening":true"#)), "{log}");
        mode(&mut ctx, "ask");
        network(
            &mut ctx,
            NetworkCmd::Remove {
                domain: ".example.com".into(),
            },
        )
        .unwrap();
        assert_eq!(audits(&ctx).matches(r#""loosening":true"#).count(), 3);
    }

    /// 移除仍被萬用項目涵蓋的網域：照做，並找出涵蓋它的那筆；暫停中的不算
    #[test]
    fn removed_domains_still_covered_are_reported() {
        let mut cfg = crate::config::Config {
            network: Some([".github.com", "api.github.com"].map(String::from).to_vec()),
            ..Default::default()
        };
        remove_domain(&mut cfg, "api.github.com").unwrap();
        assert_eq!(covered_by(&cfg, "api.github.com").as_deref(), Some(".github.com"));
        assert_eq!(covered_by(&cfg, "evilgithub.com"), None);
        pause(&mut cfg, &[".github.com"]).unwrap();
        assert_eq!(covered_by(&cfg, "api.github.com"), None);
    }

    /// 暫停中的網域再 allow：說明已暫停 (仍被擋)，不說已經允許
    #[test]
    fn allowing_a_paused_domain_says_it_is_paused() {
        let (_t, mut ctx) = ctx(crate::config::Config {
            network: Some(vec!["github.com".into()]),
            network_paused: vec!["github.com".into()],
            ..Default::default()
        });
        let cmd = NetworkCmd::Allow {
            domain: "GitHub.com".into(),
            yes: true,
        };
        let e = network(&mut ctx, cmd).unwrap_err().0;
        assert!(e.contains("uran network resume github.com"), "{e}");
        assert_eq!(ctx.cfg.network_paused, ["github.com"]);
    }

    #[test]
    fn permission_changes_say_when_they_apply() {
        assert!(permission_effect("forward").contains("next request"));
        assert!(permission_effect("Bash(tmux kill-*)").contains("start next time"));
    }

    /// 加入的存檔失敗時不留下憑證；移除時刪除憑證失敗，設定、稽核與 build/ 仍是移除後的
    #[test]
    fn upstream_changes_do_not_stop_halfway() {
        let (_t, mut ctx) = ctx(crate::config::Config::default());
        let root = ctx.home.clone();
        let add = |name: &str| UpstreamCmd::Add {
            ecosystem: Ecosystem::Npm,
            name: name.into(),
            url: "https://nexus.example.com/repository/npm/".into(),
            auth: registry::Auth::Bearer,
            ca: None,
            allow_http: false,
            public_redirect: registry::PublicRedirect::Deny,
            yes: true,
        };
        // 讀得到、但不能存檔的設定 (手動改的 agent.apt_packages)
        let err = upstream_with(&mut ctx, add("nexus"), |_| {
            let mut bad = crate::config::Config::default();
            bad.agent.apt_packages = vec!["BAD NAME".into()];
            std::fs::write(root.path(crate::home::SETTINGS), toml::to_string(&bad).unwrap()).unwrap();
            Ok("token-12345".into())
        });
        assert!(err.is_err());
        assert!(!crate::secrets::is_set(&ctx.home, "registry-nexus").unwrap());
        assert!(!audits(&ctx).contains("registry-nexus"));

        std::fs::remove_file(root.path(crate::home::SETTINGS)).unwrap();
        crate::config::Config::default().save(&root).unwrap();
        upstream_with(&mut ctx, add("nexus"), |_| Ok("token-12345".into())).unwrap();
        let p = crate::secrets::path(&ctx.home, "registry-nexus").unwrap();
        // 刪除會失敗：`secrets` 變成一般檔案
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p.parent().unwrap(), "").unwrap();
        let rm = UpstreamCmd::Remove {
            ecosystem: Ecosystem::Npm,
            name: "nexus".into(),
            yes: true,
        };
        assert!(upstream_with(&mut ctx, rm, |_| unreachable!()).is_err());
        assert!(audits(&ctx).contains(r#""op":"remove""#), "{}", audits(&ctx));
        let build = std::fs::read_to_string(ctx.home.build_dir().join(assets::PORTIA)).unwrap();
        assert!(!build.contains("nexus.example.com"), "{build}");
    }
}

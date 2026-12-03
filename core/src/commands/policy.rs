//! `uran network`、`uran package`：egress 與 Portia 的白名單。
//! 改完立即套用：重建執行中的 egress 或 portia，egress 另比對容器內檔案的 hash。

use serde_json::json;

use super::{Context, services};
use crate::assets;
use crate::audit::Audit;
use crate::cli::{Ecosystem, NetworkCmd, PackageCmd, Service};
use crate::error::{Error, Result};
use crate::lock::{self, Lock};

/// 網域正規化與驗證 (規則與 WebUI 共用：`uran-web-proto`)；回傳 (網域, 是否含所有子網域)。
pub fn parse_domain(input: &str) -> Result<(String, bool)> {
    uran_web_proto::parse_domain(input).map_err(|why| Error::new(format!("invalid domain {input:?}: {why}")))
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

/// 白名單的變更與 WebUI (core daemon) 互斥：取得全域鎖後重讀 `settings.toml`，再修改 (不蓋掉對方剛存的變更)。
pub(super) fn lock_and_reload(ctx: &mut Context) -> Result<Lock> {
    let lock = Lock::wait_at(&ctx.path(lock::START_FILE), "another uran is starting services", 30)?;
    ctx.cfg = crate::config::Config::load(&ctx.home)?;
    Ok(lock)
}

pub fn network(ctx: &mut Context, cmd: NetworkCmd) -> Result<()> {
    let _lock = match cmd {
        NetworkCmd::List => None,
        _ => Some(lock_and_reload(ctx)?),
    };
    let mut list = assets::effective_allowlist(&ctx.cfg);
    let event = match cmd {
        NetworkCmd::List => {
            for d in list {
                println!("{d}");
            }
            return Ok(());
        }
        NetworkCmd::Allow { domain, yes } => {
            let (domain, wide) = parse_domain(&domain)?;
            if wide && !yes {
                return Err(Error::new(format!(
                    "{domain} allows every subdomain; add --yes to confirm"
                )));
            }
            if list.contains(&domain) {
                println!("{domain} is already allowed");
                return Ok(());
            }
            list.push(domain.clone());
            json!({"key": "network", "op": "allow", "value": domain})
        }
        NetworkCmd::Remove { domain } => {
            let domain = domain.trim().to_ascii_lowercase();
            let before = list.len();
            list.retain(|d| *d != domain);
            if list.len() == before {
                return Err(Error::new(format!("{domain} is not in the allowlist")));
            }
            json!({"key": "network", "op": "remove", "value": domain})
        }
    };
    let mut cfg = ctx.cfg.clone();
    cfg.network = Some(list);
    save_and_apply(ctx, cfg, Service::Egress, event)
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

pub fn package(ctx: &mut Context, cmd: PackageCmd) -> Result<()> {
    let _lock = match cmd {
        PackageCmd::Allow { .. } | PackageCmd::Remove { .. } => Some(lock_and_reload(ctx)?),
        PackageCmd::List | PackageCmd::Learn { .. } => None,
    };
    let mut cfg = ctx.cfg.clone();
    let event = match cmd {
        PackageCmd::List => {
            for eco in [Ecosystem::Npm, Ecosystem::Nuget, Ecosystem::Pypi] {
                for name in allowlist(&cfg, eco).iter() {
                    println!("{} {name}", eco.name());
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
            let list = allowlist_mut(&mut cfg, ecosystem);
            if list.contains(&name) {
                println!("{} {name} is already allowed", ecosystem.name());
                return Ok(());
            }
            list.push(name.clone());
            json!({"key": "package", "op": "allow", "ecosystem": ecosystem.name(), "value": name})
        }
        PackageCmd::Learn { cmd } => return super::learn::run(ctx, cmd),
        PackageCmd::Remove { ecosystem, name } => {
            let list = allowlist_mut(&mut cfg, ecosystem);
            let before = list.len();
            list.retain(|n| *n != name);
            if list.len() == before {
                return Err(Error::new(format!(
                    "{} {name} is not in the allowlist",
                    ecosystem.name()
                )));
            }
            json!({"key": "package", "op": "remove", "ecosystem": ecosystem.name(), "value": name})
        }
    };
    save_and_apply(ctx, cfg, Service::Portia, event)
}

/// 存檔、重寫 `build/` 的設定檔，並重建執行中的服務。
/// 稽核在存檔成功後才寫入。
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
    let applied = match ctx.engine() {
        Ok(_) => services::recreate(ctx, service)?,
        Err(_) => false,
    };
    if !applied {
        println!("saved; applies when services start (uran start)");
        return Ok(());
    }
    println!("applied");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
            "1.2.3.4",
            "10.0.0.1",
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
        for (eco, bad) in [
            (Ecosystem::Npm, "React"),
            (Ecosystem::Npm, "a\nb"),
            (Ecosystem::Npm, "a\"b"),
            (Ecosystem::Nuget, "a/b"),
            (Ecosystem::Pypi, "a b"),
            (Ecosystem::Pypi, ""),
        ] {
            assert!(parse_package(eco, bad).is_err(), "{bad:?}");
        }
    }
}

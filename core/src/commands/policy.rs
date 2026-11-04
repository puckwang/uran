//! `uran network`、`uran package`：egress 與 Portia 的白名單。
//! 改完立即套用：重建執行中的 egress 或 portia，egress 另比對容器內檔案的 hash。

use serde_json::json;

use super::{Context, services};
use crate::assets;
use crate::audit::Audit;
use crate::cli::{Ecosystem, NetworkCmd, PackageCmd, Service};
use crate::error::{Error, Result};

/// 可由他人自訂解析結果的萬用 DNS 網域 (解析到內網 IP 也會被 egress 放行)。
const WILDCARD_DNS: [&str; 10] = [
    "nip.io",
    "sslip.io",
    "xip.io",
    "traefik.me",
    "localtest.me",
    "lvh.me",
    "vcap.me",
    "lacolhost.com",
    "local.gd",
    "nip.direct",
];

/// 常見的第二層公共後綴 (`com.tw`、`co.uk` 等)：放行它等於放行整個國家的網域。
const SECOND_LEVEL: [&str; 13] = [
    "com", "co", "net", "org", "gov", "edu", "ac", "ne", "or", "go", "idv", "gr", "ed",
];

/// 網域正規化與驗證；回傳 (網域, 是否含所有子網域)。
pub fn parse_domain(input: &str) -> Result<(String, bool)> {
    let bad = |why: &str| Error::new(format!("invalid domain {input:?}: {why}"));
    let d = input.trim().to_ascii_lowercase();
    let (wide, body) = match d.strip_prefix('.') {
        Some(rest) => (true, rest),
        None => (false, d.as_str()),
    };
    if body.is_empty() || body.len() > 253 || body.ends_with('.') {
        return Err(bad("empty, too long or trailing dot"));
    }
    let labels: Vec<&str> = body.split('.').collect();
    let label_ok = |l: &&str| {
        (1..=63).contains(&l.len())
            && l.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    if !labels.iter().all(label_ok) {
        return Err(bad("use letters, digits and '-' (IDN as punycode)"));
    }
    if labels.len() < 2 {
        return Err(bad("top-level domains are not allowed"));
    }
    if !labels.last().is_some_and(|t| t.bytes().any(|b| b.is_ascii_lowercase())) {
        return Err(bad("IP addresses are not allowed"));
    }
    if labels.len() == 2 && SECOND_LEVEL.contains(&labels[0]) && labels[1].len() == 2 {
        return Err(bad("public suffixes are not allowed"));
    }
    if WILDCARD_DNS
        .iter()
        .any(|w| body == *w || body.ends_with(&format!(".{w}")))
    {
        return Err(bad("wildcard DNS domains resolve to any IP"));
    }
    let domain = if wide { format!(".{body}") } else { body.to_string() };
    Ok((domain, wide))
}

/// 套件名稱驗證；回傳是否含 `*` (大範圍)。
pub fn parse_package(eco: Ecosystem, name: &str) -> Result<bool> {
    let ok_char = |b: u8| match eco {
        Ecosystem::Npm => b.is_ascii_lowercase() || b.is_ascii_digit() || b"@/._~*-".contains(&b),
        Ecosystem::Nuget | Ecosystem::Pypi => b.is_ascii_alphanumeric() || b"._*-".contains(&b),
    };
    if name.is_empty() || name.len() > 214 || !name.bytes().all(ok_char) {
        return Err(Error::new(format!("invalid {} package name {name:?}", eco.name())));
    }
    Ok(name.contains('*'))
}

pub(super) fn audit(ctx: &Context, fields: serde_json::Value) {
    if let Ok(a) = Audit::open_host(&ctx.home.root) {
        a.record("settings_changed", fields);
    }
}

pub fn network(ctx: &mut Context, cmd: NetworkCmd) -> Result<()> {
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
        ] {
            assert!(parse_domain(bad).is_err(), "{bad:?}");
        }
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

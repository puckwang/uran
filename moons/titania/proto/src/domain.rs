//! egress 與 Portia 白名單的網域、套件名稱規則 (CLI 與 WebUI 共用，core 執行前一律以此驗證)。

use serde::{Deserialize, Serialize};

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

/// 不在公共 DNS 的頂級網域：容器引擎與區域網路用它們指向主機或內網
/// (`host.docker.internal`、`host.containers.internal`、`*.localhost`、mDNS 的 `.local`、`home.arpa` 等)。
const PRIVATE_TLDS: [&str; 7] = ["internal", "localhost", "local", "arpa", "lan", "home", "corp"];

/// 網域正規化與驗證 (CLI 的輸入可帶空白與大寫)；回傳 (網域, 是否含所有子網域)。錯誤為原因。
pub fn parse_domain(input: &str) -> Result<(String, bool), &'static str> {
    let d = input.trim().to_ascii_lowercase();
    let (wide, body) = match d.strip_prefix('.') {
        Some(rest) => (true, rest),
        None => (false, d.as_str()),
    };
    if body.is_empty() || body.len() > 253 || body.ends_with('.') {
        return Err("empty, too long or trailing dot");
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
        return Err("use letters, digits and '-' (IDN as punycode)");
    }
    if labels.len() < 2 {
        return Err("top-level domains are not allowed");
    }
    let tld = labels[labels.len() - 1];
    if !tld.bytes().any(|b| b.is_ascii_lowercase()) {
        return Err("IP addresses are not allowed");
    }
    if PRIVATE_TLDS.contains(&tld) {
        return Err("local and private names are not allowed (they can point to the host or the LAN)");
    }
    if labels.len() == 2 && SECOND_LEVEL.contains(&labels[0]) && labels[1].len() == 2 {
        return Err("public suffixes are not allowed");
    }
    if WILDCARD_DNS
        .iter()
        .any(|w| body == *w || body.ends_with(&format!(".{w}")))
    {
        return Err("wildcard DNS domains resolve to any IP");
    }
    let domain = if wide { format!(".{body}") } else { body.to_string() };
    Ok((domain, wide))
}

/// WebUI 的網域：輸入必須已是正規形式 (小寫、無空白、不以 `.` 開頭；子網域另以旗標指定)，不替使用者修正。
pub fn parse_web_domain(input: &str, include_subdomains: bool) -> Result<String, &'static str> {
    if input.is_empty() || input.starts_with('.') || input != input.trim() || input != input.to_ascii_lowercase() {
        return Err("enter the domain in lowercase without spaces or a leading dot");
    }
    let raw = if include_subdomains {
        format!(".{input}")
    } else {
        input.to_string()
    };
    parse_domain(&raw).map(|(d, _)| d)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Ecosystem {
    Npm,
    Nuget,
    Pypi,
}

impl Ecosystem {
    pub const ALL: [Ecosystem; 3] = [Ecosystem::Npm, Ecosystem::Nuget, Ecosystem::Pypi];

    pub fn name(self) -> &'static str {
        match self {
            Ecosystem::Npm => "npm",
            Ecosystem::Nuget => "nuget",
            Ecosystem::Pypi => "pypi",
        }
    }
}

/// 套件名稱驗證；回傳是否含 `*` (大範圍)。名稱不改大小寫：npm 的比對區分大小寫
/// (`JSONStream` 與 `jsonstream` 是不同套件)，NuGet、PyPI 由 Portia 正規化後比對。
pub fn parse_package(eco: Ecosystem, name: &str) -> Result<bool, &'static str> {
    let symbols: &[u8] = match eco {
        Ecosystem::Npm => b"@/._~*-",
        Ecosystem::Nuget | Ecosystem::Pypi => b"._*-",
    };
    let ok_char = |b: u8| b.is_ascii_alphanumeric() || symbols.contains(&b);
    if name.is_empty() || name.len() > 214 || !name.bytes().all(ok_char) {
        return Err("invalid package name");
    }
    Ok(name.contains('*'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domains_are_normalized() {
        assert_eq!(parse_domain("Example.COM").unwrap(), ("example.com".into(), false));
        assert_eq!(parse_domain(" .github.com ").unwrap(), (".github.com".into(), true));
        assert_eq!(
            parse_domain("xn--fiqs8s.example.tw").unwrap().0,
            "xn--fiqs8s.example.tw"
        );
        assert_eq!(parse_domain("api.example.co.uk").unwrap().0, "api.example.co.uk");
        // 名稱中含 internal 等字樣但頂級網域是公共的：允許
        assert_eq!(parse_domain("internal.example.com").unwrap().0, "internal.example.com");
        assert_eq!(
            parse_domain("localhost.example.com").unwrap().0,
            "localhost.example.com"
        );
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
            "HOST.DOCKER.INTERNAL",
            "host.containers.internal",
            "gateway.docker.internal",
            "host.lima.internal",
            ".internal.",
            "foo.localhost",
            ".localhost",
            "printer.local",
            "router.home.arpa",
            "1.0.0.127.in-addr.arpa",
            "nas.lan",
            "box.home",
            "intranet.corp",
            "host.docker.internal.",
            " host.docker.internal ",
            "host.docker.internal%00.com",
            "host.docker.internal\u{0}",
            "host.docker.ınternal",
        ] {
            assert!(parse_domain(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn web_domains_must_already_be_canonical() {
        assert_eq!(parse_web_domain("pypi.org", false).unwrap(), "pypi.org");
        assert_eq!(parse_web_domain("crates.io", true).unwrap(), ".crates.io");
        for bad in [
            "PyPI.org",
            " pypi.org",
            "pypi.org ",
            ".pypi.org",
            "",
            "host.docker.internal",
        ] {
            assert!(parse_web_domain(bad, false).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn package_names_are_checked() {
        assert!(!parse_package(Ecosystem::Npm, "react").unwrap());
        assert!(parse_package(Ecosystem::Npm, "@types/*").unwrap());
        assert!(!parse_package(Ecosystem::Nuget, "Newtonsoft.Json").unwrap());
        assert!(parse_package(Ecosystem::Pypi, "*").unwrap());
        assert!(!parse_package(Ecosystem::Npm, "JSONStream").unwrap());
        assert!(!parse_package(Ecosystem::Npm, "@Corp/UI").unwrap());
        for (eco, bad) in [
            // 編碼變形與相似字：只收 ASCII，不解碼
            (Ecosystem::Npm, "@corp%2fui"),
            (Ecosystem::Npm, "%4aSONStream"),
            (Ecosystem::Npm, "JSONStre\u{0430}m"),
            (Ecosystem::Npm, "\u{ff2a}SONStream"),
            (Ecosystem::Npm, "a\nb"),
            (Ecosystem::Npm, "a\"b"),
            (Ecosystem::Nuget, "a/b"),
            (Ecosystem::Pypi, "a b"),
            (Ecosystem::Pypi, ""),
        ] {
            assert!(parse_package(eco, bad).is_err(), "{bad:?}");
        }
        assert!(parse_package(Ecosystem::Npm, &"a".repeat(215)).is_err());
    }

    #[test]
    fn ecosystem_json_is_exact() {
        assert_eq!(serde_json::from_str::<Ecosystem>("\"npm\"").unwrap(), Ecosystem::Npm);
        assert!(serde_json::from_str::<Ecosystem>("\"NPM\"").is_err());
        assert!(serde_json::from_str::<Ecosystem>("\"maven\"").is_err());
    }
}

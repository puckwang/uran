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

/// 誘餌內容用到的假主機 (`core/src/commands/decoy.rs`)：連線視為碰到誘餌，不可加入白名單
pub const HONEY_HOSTS: [&str; 6] = [
    "db.internal",
    "git.internal",
    "registry.internal",
    "api.internal",
    "llm.internal",
    "pypi.internal",
];

/// 指向本機、容器引擎或 uran 自己的名稱後綴 (含本身)：寫明 port 也不允許。
/// `invalid` 是稽核接收端 (`audit.invalid`)，放行會讓 agent 偽造網站稽核
const LOCAL_SUFFIXES: [&str; 11] = [
    "localhost",
    "invalid",
    "docker.internal",
    "containers.internal",
    "lima.internal",
    "orb.internal",
    "orb.local",
    "rancher-desktop.internal",
    "minikube.internal",
    "dns.podman",
    "metadata.google.internal",
];

/// uran 內部服務的 port：Squid (egress-oberon、egress-github) 與稽核接收端。名稱若解析到 uran 自己動態分配的
/// 內部網段，egress 無從分辨，所以連 port 一起拒絕
const INTERNAL_PORTS: [u16; 2] = [3128, 5140];

/// 白名單項目拆成 (網域, port)；沒有寫 port 時為 `None` (80 與 443)。只拆開，不檢查
pub fn split_port(entry: &str) -> (&str, Option<u16>) {
    match entry.rsplit_once(':') {
        Some((host, port)) => match port.parse() {
            Ok(p) => (host, Some(p)),
            Err(_) => (entry, None),
        },
        None => (entry, None),
    }
}

/// 只放行單一主機的項目拆成 (主機, port)：`host:port`，或只寫 IPv4 (80 與 443)。網域為 `None`
pub fn exact_host(entry: &str) -> Option<(&str, Vec<u16>)> {
    match split_port(entry) {
        (host, Some(port)) => Some((host, vec![port])),
        (host, None) => host
            .parse::<std::net::Ipv4Addr>()
            .is_ok()
            .then(|| (host, vec![80, 443])),
    }
}

/// 可以放行的 IPv4 (egress 對解析結果另有同樣的檢查)
fn check_ip(ip: std::net::Ipv4Addr) -> Result<(), &'static str> {
    if forbidden_ip(ip) {
        return Err("loopback, link-local (cloud metadata), multicast and uran's own addresses are not allowed");
    }
    Ok(())
}

/// 一個主機的一個 TCP port (`host:port`，經 CONNECT 或一般 HTTP 請求)：主機可以是 IPv4 或內網名稱，不含子網域。`host` 已是小寫
fn parse_host_port(host: &str, port: &str) -> Result<String, &'static str> {
    // 只收十進位、沒有前導 0：與 egress 收到的寫法一致
    if port.is_empty() || port.starts_with('0') || !port.bytes().all(|b| b.is_ascii_digit()) {
        return Err("the port must be 1 to 65535");
    }
    let Ok(port) = port.parse::<u16>() else {
        return Err("the port must be 1 to 65535");
    };
    if INTERNAL_PORTS.contains(&port) {
        return Err("ports 3128 and 5140 are used by uran's own services");
    }
    if host.starts_with('.') {
        return Err("an entry with a port is one host; subdomains are not allowed");
    }
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        check_ip(ip)?;
        return Ok(format!("{ip}:{port}"));
    }
    if host.contains(':') || host.starts_with('[') {
        return Err("IPv6 addresses are not supported; use a name");
    }
    let labels = check_labels(host)?;
    if !labels[labels.len() - 1].bytes().any(|b| b.is_ascii_lowercase()) {
        return Err("invalid IP address");
    }
    if LOCAL_SUFFIXES
        .iter()
        .any(|s| host == *s || host.ends_with(&format!(".{s}")))
    {
        return Err("names of this computer, the container engine or uran's own services are not allowed");
    }
    if HONEY_HOSTS.contains(&host) {
        return Err("this name is used by uran's decoys");
    }
    check_public(host, &labels)?;
    let entry = format!("{host}:{port}");
    // 與其他項目相同的長度上限 (wire.rs 的 `short_ascii`)：太長的加入後會無法在 WebUI 移除
    if entry.len() > 254 {
        return Err("empty, too long or trailing dot");
    }
    Ok(entry)
}

/// 不允許的 IPv4：本機、link-local (含雲端 metadata)、multicast 以上、uran 的 agents 網段。
/// egress 對解析結果另有同樣的檢查 (`core/src/assets.rs` 的 `BLOCKED_DESTINATIONS`)
pub fn forbidden_ip(ip: std::net::Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 0
        || ip.is_loopback()
        || ip.is_link_local()
        || o[0] >= 224
        || ip == std::net::Ipv4Addr::new(100, 100, 100, 200)
        || o[..3] == [10, 231, 0]
}

/// 名稱的每一段：a-z、0-9、`-`，至少兩段
fn check_labels(body: &str) -> Result<Vec<&str>, &'static str> {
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
    Ok(labels)
}

/// 公共後綴與萬用 DNS
fn check_public(body: &str, labels: &[&str]) -> Result<(), &'static str> {
    if labels.len() == 2 && SECOND_LEVEL.contains(&labels[0]) && labels[1].len() == 2 {
        return Err("public suffixes are not allowed");
    }
    if WILDCARD_DNS
        .iter()
        .any(|w| body == *w || body.ends_with(&format!(".{w}")))
    {
        return Err("wildcard DNS domains resolve to any IP");
    }
    Ok(())
}

/// 白名單項目的正規化與驗證 (CLI 的輸入可帶空白與大寫)；回傳 (項目, 是否含所有子網域)。錯誤為原因。
/// 沒寫 port 的是網域或 IPv4 (80、443)；`host:port` 是單一主機的一個 TCP port ([`parse_host_port`])
pub fn parse_domain(input: &str) -> Result<(String, bool), &'static str> {
    let d = input.trim().to_ascii_lowercase();
    if let Some((host, port)) = d.rsplit_once(':') {
        return parse_host_port(host, port).map(|e| (e, false));
    }
    if let Ok(ip) = d.parse::<std::net::Ipv4Addr>() {
        return check_ip(ip).map(|()| (d, false));
    }
    let (wide, body) = match d.strip_prefix('.') {
        Some(rest) => (true, rest),
        None => (false, d.as_str()),
    };
    let labels = check_labels(body)?;
    let tld = labels[labels.len() - 1];
    if !tld.bytes().any(|b| b.is_ascii_lowercase()) {
        return Err("invalid IP address");
    }
    if PRIVATE_TLDS.contains(&tld) {
        return Err("local and private names are not allowed (they can point to the host or the LAN)");
    }
    check_public(body, &labels)?;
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

    /// 只寫 IPv4：那台的 80、443。變形寫法、網段與不允許的位址都拒絕
    #[test]
    fn bare_ips_are_one_host() {
        for (input, want) in [("192.168.1.10", "192.168.1.10"), (" 10.0.0.5 ", "10.0.0.5")] {
            assert_eq!(parse_domain(input), Ok((want.to_string(), false)), "{input}");
        }
        for bad in [
            "127.0.0.1",
            "127.9.9.9",
            "0.0.0.0",
            "169.254.169.254",
            "100.100.100.200",
            "224.0.0.1",
            "255.255.255.255",
            "10.231.0.5",
            ".192.168.1.10",
            "192.168.1.10.",
            "192.168.1.010",
            "192.168.1.300",
            "192.168.1",
            "127.1",
            "0x7f.0.0.1",
            "2130706433",
            "192.168.1.0/24",
            "192.168.1.*",
            "::1",
            "::ffff:127.0.0.1",
            "[::ffff:127.0.0.1]",
            "１９２.168.1.10",
            "192.168.1.10\nexample.com",
        ] {
            assert!(parse_domain(bad).is_err(), "{bad:?}");
        }
        assert_eq!(parse_web_domain("192.168.1.10", false), Ok("192.168.1.10".into()));
        assert!(parse_web_domain("192.168.1.10", true).is_err());
        assert_eq!(exact_host("192.168.1.10"), Some(("192.168.1.10", vec![80, 443])));
        assert_eq!(exact_host("a.example:22"), Some(("a.example", vec![22])));
        for domain in ["a.example", ".a.example", "192.168.1.010"] {
            assert_eq!(exact_host(domain), None, "{domain}");
        }
    }

    #[test]
    fn hosts_with_a_port_are_normalized() {
        for (input, want) in [
            ("prod.example.com:22", "prod.example.com:22"),
            (" Prod.Example.COM:5432 ", "prod.example.com:5432"),
            ("192.168.1.10:22", "192.168.1.10:22"),
            ("10.0.0.5:65535", "10.0.0.5:65535"),
            ("db.corp:1433", "db.corp:1433"),
            ("nas.home.arpa:22", "nas.home.arpa:22"),
            ("example.com:443", "example.com:443"),
        ] {
            assert_eq!(parse_domain(input), Ok((want.to_string(), false)), "{input}");
        }
        assert_eq!(split_port("a.example:22"), ("a.example", Some(22)));
        assert_eq!(split_port(".a.example"), (".a.example", None));
    }

    #[test]
    fn dangerous_hosts_with_a_port_are_rejected() {
        for input in [
            // port 的寫法
            "a.example:",
            "a.example:0",
            "a.example:022",
            "a.example:65536",
            "a.example:+22",
            "a.example:22x",
            "a.example:22:22",
            "a.example: 22",
            "a.example:22/",
            ":22",
            // uran 自己的服務
            "a.example:3128",
            "a.example:5140",
            "audit.invalid:22",
            "x.AUDIT.invalid:22",
            "portia:8443",
            "egress-oberon:22",
            "10.231.0.5:22",
            "portia.dns.podman:22",
            // 本機、metadata
            "localhost:22",
            "x.localhost:22",
            "127.0.0.1:22",
            "127.9.9.9:22",
            "0.0.0.0:22",
            "169.254.169.254:80",
            "100.100.100.200:80",
            "255.255.255.255:22",
            "224.0.0.1:22",
            "host.docker.internal:22",
            "host.lima.internal:22",
            "lima.internal:22",
            "host.orb.internal:22",
            "x.orb.local:22",
            "host.rancher-desktop.internal:22",
            "host.minikube.internal:22",
            "HOST.docker.internal:22",
            "gateway.docker.internal:22",
            "host.containers.internal:22",
            "metadata.google.internal:80",
            // IP 的變形寫法、IPv6、網段
            "0x7f.0.0.1:22",
            "2130706433:22",
            "127.1:22",
            "0177.0.0.1:22",
            "192.168.1.010:22",
            "[::1]:22",
            "::1:22",
            "[::ffff:127.0.0.1]:22",
            "192.168.1.0/24:22",
            "192.168.1.300:22",
            "127.0.0.1.:22",
            // 萬用與誘餌
            ".example.com:22",
            "*.example.com:22",
            "*:22",
            "com.tw:22",
            "10.0.0.1.nip.io:22",
            "db.internal:5432",
            "user@a.example:22",
            "a.example.:22",
            "a_b.example:22",
        ] {
            assert!(parse_domain(input).is_err(), "{input}");
        }
        // WebUI 的「含子網域」不能搭配 port
        assert!(parse_web_domain("a.example:22", true).is_err());
        assert_eq!(parse_web_domain("a.example:22", false), Ok("a.example:22".into()));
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

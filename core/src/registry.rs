//! 套件的上游 registry (`settings.toml` 的 `[[package.upstreams.<npm|nuget>]]`)：私有 registry 與公有 registry 的順序。
//!
//! | 項目 | 位置 |
//! |---|---|
//! | 名稱、網址、驗證方式、CA、是否允許 http | `settings.toml` |
//! | 憑證 | 秘密 `registry-<名稱>` (`uran secret set`)，不在 `settings.toml` |
//! | 給 Portia 的檔案 | `build/config/registry/` (`assets.rs` 寫出，唯讀掛給 portia 容器) |
//!
//! 清單是空的時候 Portia 只用公有 registry (與沒有這項功能時相同)。

use clap::ValueEnum;
use serde::{Deserialize, Serialize};

use crate::cli::Ecosystem;
use crate::error::{Error, Result};

/// 公有 registry 在清單中的名稱 (網址內建，不可自訂)
pub const PUBLIC: &str = "public";
/// 憑證的秘密名稱前綴：`registry-<名稱>`
pub const SECRET_PREFIX: &str = "registry-";

const MAX_URL: usize = 256;
const MAX_CA_BYTES: usize = 64 * 1024;
/// 每個生態系的上游數量上限 (每個請求最多問這麼多個上游)
pub const MAX_UPSTREAMS: usize = 8;

/// Portia 所在網路上的其他服務與主機本身：不可當成上游 (Portia 會代 agent 對它發 GET)。
/// 與 `runtime/compose.yml` 的服務一致 (測試比對)；其他 Environment 的服務與容器名稱見 [`internal_host`]
const INTERNAL_HOSTS: [&str; 34] = [
    "localhost",
    "portia",
    "egress",
    "egress-oberon",
    "egress-github",
    "egress-github-fetch",
    "egress-components",
    "egress-cressida",
    "cressida",
    "env-store",
    "env-owner",
    "vm-owner",
    "vm-files",
    "env-tags",
    "env-rust",
    "db",
    "db-relay",
    "uplink",
    "outlet",
    "egress-hosts",
    "audit",
    "audit-report",
    "telemetry",
    "miranda",
    "oberon",
    "oberon-github",
    "github-fetch",
    "titania",
    "umbriel",
    "agent",
    "agent-edit",
    "host.docker.internal",
    "host.containers.internal",
    "metadata.google.internal",
];

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Auth {
    #[default]
    None,
    /// `Authorization: Basic`；秘密的值為 `帳號:密碼`
    Basic,
    /// `Authorization: Bearer`；秘密的值為 token
    Bearer,
    /// `X-NuGet-ApiKey` (只限 NuGet)；秘密的值為 API key
    Apikey,
}

impl Auth {
    pub fn name(self) -> &'static str {
        match self {
            Auth::None => "none",
            Auth::Basic => "basic",
            Auth::Bearer => "bearer",
            Auth::Apikey => "apikey",
        }
    }

    fn is_none(&self) -> bool {
        *self == Auth::None
    }
}

/// 私有上游把套件 redirect 到公有 registry 時的處理 (例如 GitLab 的 package forwarding)。Portia 都不跟隨 redirect。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum PublicRedirect {
    /// 拒絕，安裝失敗
    #[default]
    Deny,
    /// 視為這個上游沒有這個套件，改查下一個上游 (放寬：dependency confusion)
    Next,
}

impl PublicRedirect {
    pub fn name(self) -> &'static str {
        match self {
            PublicRedirect::Deny => "deny",
            PublicRedirect::Next => "next",
        }
    }

    pub fn is_deny(&self) -> bool {
        *self == PublicRedirect::Deny
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Upstream {
    pub name: String,
    /// 私有 registry 的網址；`public` 沒有 (內建)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Auth::is_none")]
    pub auth: Auth,
    /// 允許 `http://` (明文)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_http: bool,
    /// 私有 CA 的憑證 (PEM)；設定後這個上游只信任它
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca: Option<String>,
    #[serde(default, skip_serializing_if = "PublicRedirect::is_deny")]
    pub public_redirect: PublicRedirect,
}

impl Upstream {
    pub fn public() -> Self {
        Self {
            name: PUBLIC.into(),
            url: None,
            auth: Auth::None,
            allow_http: false,
            ca: None,
            public_redirect: PublicRedirect::Deny,
        }
    }

    pub fn is_public(&self) -> bool {
        self.name == PUBLIC
    }

    /// 憑證的秘密名稱；不需要憑證時為 `None`。
    pub fn secret(&self) -> Option<String> {
        (self.auth != Auth::None).then(|| secret_name(&self.name))
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Upstreams {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub npm: Vec<Upstream>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nuget: Vec<Upstream>,
}

impl Upstreams {
    pub fn is_empty(&self) -> bool {
        self.npm.is_empty() && self.nuget.is_empty()
    }

    /// 該生態系的清單；PyPI 不支援。
    pub fn list(&self, eco: Ecosystem) -> Result<&Vec<Upstream>> {
        match eco {
            Ecosystem::Npm => Ok(&self.npm),
            Ecosystem::Nuget => Ok(&self.nuget),
            Ecosystem::Pypi => Err(unsupported()),
        }
    }

    pub fn list_mut(&mut self, eco: Ecosystem) -> Result<&mut Vec<Upstream>> {
        match eco {
            Ecosystem::Npm => Ok(&mut self.npm),
            Ecosystem::Nuget => Ok(&mut self.nuget),
            Ecosystem::Pypi => Err(unsupported()),
        }
    }

    pub fn all(&self) -> impl Iterator<Item = (Ecosystem, &Upstream)> {
        let npm = self.npm.iter().map(|u| (Ecosystem::Npm, u));
        npm.chain(self.nuget.iter().map(|u| (Ecosystem::Nuget, u)))
    }

    /// 私有上游 (名稱在兩個生態系之間也不重複：秘密與檔名以名稱區分)。
    pub fn private(&self) -> impl Iterator<Item = &Upstream> {
        self.all().map(|(_, u)| u).filter(|u| !u.is_public())
    }

    /// 存檔與產生 `portia.toml` 前的檢查 (手動修改的 `settings.toml` 也在這裡擋下)。
    pub fn check(&self) -> Result<()> {
        let mut seen: Vec<&str> = Vec::new();
        for eco in [Ecosystem::Npm, Ecosystem::Nuget] {
            let list = self.list(eco)?;
            let at =
                |u: &Upstream, why: &str| Error::new(format!("package.upstreams.{} {:?}: {why}", eco.name(), u.name));
            if list.len() > MAX_UPSTREAMS {
                return Err(Error::new(format!(
                    "package.upstreams.{}: at most {MAX_UPSTREAMS} upstreams",
                    eco.name()
                )));
            }
            if list.iter().filter(|u| u.is_public()).count() > 1 {
                return Err(Error::new(format!(
                    "package.upstreams.{}: {PUBLIC} is listed twice",
                    eco.name()
                )));
            }
            for u in list {
                if u.is_public() {
                    if u.url.is_some()
                        || u.auth != Auth::None
                        || u.allow_http
                        || u.ca.is_some()
                        || !u.public_redirect.is_deny()
                    {
                        return Err(at(u, "the public registry takes no options"));
                    }
                    continue;
                }
                if !valid_name(&u.name) {
                    return Err(at(u, "invalid name"));
                }
                if seen.contains(&u.name.as_str()) {
                    return Err(at(u, "duplicate name"));
                }
                seen.push(&u.name);
                let url = u.url.as_deref().ok_or_else(|| at(u, "url is required"))?;
                if check_url(eco, url, u.allow_http)? != url {
                    return Err(at(u, "url is not in its normalized form"));
                }
                if u.auth == Auth::Apikey && eco != Ecosystem::Nuget {
                    return Err(at(u, "auth apikey is NuGet only"));
                }
                if let Some(ca) = &u.ca {
                    check_ca(ca)?;
                }
            }
        }
        Ok(())
    }
}

fn unsupported() -> Error {
    Error::new("upstreams are supported for npm and nuget only")
}

pub fn secret_name(name: &str) -> String {
    format!("{SECRET_PREFIX}{name}")
}

/// 公有 registry 的網址 (與 Portia 的預設相同)。
pub fn public_url(eco: Ecosystem) -> Result<&'static str> {
    match eco {
        Ecosystem::Npm => Ok("https://registry.npmjs.org/"),
        Ecosystem::Nuget => Ok("https://api.nuget.org/v3/index.json"),
        Ecosystem::Pypi => Err(unsupported()),
    }
}

/// 名稱會成為秘密與掛載檔案的檔名：小寫英數字開頭，只含小寫英數字與 `-`，最長 32 字元；`public` 保留。
pub fn valid_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name != PUBLIC
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// 上游網址的檢查與正規化 (npm 補上結尾的 `/`)。只接受 `https://host[:port]/path`：
/// 不含帳密、query、fragment、編碼字元、`.` 與 `..` 路徑段；`http` 需 `allow_http`。
/// 錯誤訊息不含網址 (可能夾帶憑證)。
pub fn check_url(eco: Ecosystem, raw: &str, allow_http: bool) -> Result<String> {
    let bad = |why: &str| Error::new(format!("invalid upstream url: {why}"));
    if raw.len() > MAX_URL {
        return Err(bad("too long"));
    }
    let (scheme, rest) = raw.split_once("://").ok_or_else(|| bad("expected https://host/path"))?;
    match scheme {
        "https" => {}
        "http" if allow_http => {}
        "http" => {
            return Err(bad(
                "http sends everything (credentials included) in clear text; it needs --allow-http",
            ));
        }
        _ => return Err(bad("only https is accepted (lowercase)")),
    }
    let (authority, path) = match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if let Some(p) = port
        && !(p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok_and(|n| n != 0))
    {
        return Err(bad("invalid port"));
    }
    let label = |l: &str| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    if host.len() > 253 || !host.split('.').all(label) {
        return Err(bad(
            "invalid host (lowercase DNS name or IPv4; no credentials, no IPv6)",
        ));
    }
    let ip = ipv4_host(host).map_err(|()| bad("invalid IPv4 address"))?;
    if internal_host(host) || ip.is_some_and(forbidden_ip) {
        return Err(bad("this host is the machine itself or one of uran's own services"));
    }
    // 數字形式 (`2130706433`、`0x7f.1`、`010.0.0.1`) 不易看出實際位址：只接受點分十進位
    if ip.is_some_and(|ip| ip.to_string() != host) {
        return Err(bad("write IPv4 addresses in dotted decimal (e.g. 10.0.0.5)"));
    }
    let seg_ok = |s: &str| s != "." && s != "..";
    if !path.bytes().all(|b| b.is_ascii_alphanumeric() || b"._~/-".contains(&b))
        || path.contains("//")
        || !path.split('/').all(seg_ok)
    {
        return Err(bad("invalid path (no query, fragment, encoding or dot segments)"));
    }
    let path = match eco {
        Ecosystem::Npm if path.ends_with('/') => path.to_string(),
        Ecosystem::Npm => format!("{path}/"),
        Ecosystem::Nuget if path.ends_with(".json") => path.to_string(),
        Ecosystem::Nuget => return Err(bad("NuGet needs the service index URL (…/index.json)")),
        Ecosystem::Pypi => return Err(unsupported()),
    };
    Ok(format!("{scheme}://{authority}{path}"))
}

/// 依 WHATWG URL 的 host 解析規則 (Portia 的 `url` crate 也依此解析) 判斷 host 是否為 IPv4：
/// 最後一段是數字 (十進位、`0x` 十六進位或 `0` 開頭的八進位) 時，整個 host 依 IPv4 解析，
/// 例如 `2130706433`、`0177.0.0.1`、`0x7f.1` 都是 127.0.0.1。不是 IPv4 時回 `Ok(None)`，
/// 看起來是 IPv4 但不合法 (超出範圍、超過 4 段) 時回 `Err` (URL 解析本身會失敗)。
fn ipv4_host(host: &str) -> std::result::Result<Option<std::net::Ipv4Addr>, ()> {
    fn number(part: &str) -> Option<u64> {
        let (digits, radix) = if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
            (hex, 16)
        } else if part.len() > 1 && part.starts_with('0') {
            (&part[1..], 8)
        } else {
            (part, 10)
        };
        if digits.is_empty() {
            // `0x` 為 0；空字串不是數字
            return (radix == 16).then_some(0);
        }
        if !digits.chars().all(|c| c.is_digit(radix)) {
            return None;
        }
        // 太長的數字一定超出範圍
        u64::from_str_radix(digits, radix).ok().or(Some(u64::MAX))
    }
    let mut parts: Vec<&str> = host.split('.').collect();
    if parts.len() > 1 && parts.last() == Some(&"") {
        parts.pop();
    }
    let last = parts.last().copied().unwrap_or_default();
    let ends_in_number = !last.is_empty() && (last.bytes().all(|b| b.is_ascii_digit()) || number(last).is_some());
    if !ends_in_number {
        return Ok(None);
    }
    if parts.len() > 4 {
        return Err(());
    }
    let nums = parts
        .iter()
        .map(|p| number(p))
        .collect::<Option<Vec<u64>>>()
        .ok_or(())?;
    let (head, tail) = nums.split_at(nums.len() - 1);
    if head.iter().any(|&n| n > 255) || tail[0] >= 1u64 << (8 * (5 - nums.len())) {
        return Err(());
    }
    let mut addr = tail[0];
    for (i, &n) in head.iter().enumerate() {
        addr += n << (8 * (3 - i));
    }
    Ok(Some(std::net::Ipv4Addr::from(addr as u32)))
}

/// 不可當成上游的 IPv4：本機 (loopback、`0.0.0.0/8`)、link-local (含雲端 metadata `169.254.169.254`)、
/// 廣播、metadata 服務 (`100.100.100.200`)。區域網路的私有位址是使用者核准的上游，允許。
fn forbidden_ip(ip: std::net::Ipv4Addr) -> bool {
    let agents = crate::agents::AGENT_SUBNET.trim_end_matches("0/24");
    ip.to_string().starts_with(agents)
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.octets()[0] == 0
        || ip == std::net::Ipv4Addr::new(100, 100, 100, 200)
}

/// 本機、metadata 服務與 uran 的容器：服務名稱、容器名稱 (`uran-*`)、其他 Environment 的服務 (`agent-env-*`)，
/// 以及 Podman 的 DNS 後綴 (`portia.dns.podman`)
fn internal_host(host: &str) -> bool {
    let name = host.strip_suffix(".dns.podman").unwrap_or(host);
    INTERNAL_HOSTS.contains(&name)
        || host.ends_with(".localhost")
        || !name.contains('.') && (name.starts_with("uran-") || name.starts_with("agent-env-"))
}

/// CA：PEM 憑證 (可多張)，不可含私鑰；64 KiB 以內。
pub fn check_ca(pem: &str) -> Result<()> {
    let ok = pem.len() <= MAX_CA_BYTES
        && pem.contains("-----BEGIN CERTIFICATE-----")
        && pem.contains("-----END CERTIFICATE-----")
        && !pem.contains("PRIVATE KEY")
        && pem
            .bytes()
            .all(|b| b.is_ascii_graphic() || b == b' ' || b == b'\n' || b == b'\r');
    if ok {
        Ok(())
    } else {
        Err(Error::new(
            "invalid CA: expected PEM certificates (no private keys, at most 64 KiB)",
        ))
    }
}

/// agent 容器內指到 Portia 的 registry 主機 ([`hosts`])。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryHost {
    pub host: String,
    pub port: u16,
    pub tls: bool,
}

/// 專案的 `.npmrc` 可為 scope 指定 registry (`@corp:registry=…`)，優先於 uran 給的 registry，lock 檔也記著它的網址。
/// agent 容器把這些主機指到 Portia (`extra_hosts`)，Portia 依 `Host` 找出對應的上游：公有的 npm registry 與設定的 npm 上游。
///
/// 不含 IP 位址 (不經名稱解析，憑證也簽不了)，以及與 Portia 或前面的上游用同一個 port 但一個 http、一個 https 的。
pub fn hosts(ups: &Upstreams) -> Vec<RegistryHost> {
    let mut out = vec![RegistryHost {
        host: "registry.npmjs.org".into(),
        port: 443,
        tls: true,
    }];
    for url in ups.npm.iter().filter_map(|u| u.url.as_deref()) {
        // 網址已由 [`check_url`] 正規化
        let Some((scheme, rest)) = url.split_once("://") else {
            continue;
        };
        let tls = scheme == "https";
        let authority = rest.split('/').next().unwrap_or_default();
        let (host, port) = match authority.split_once(':') {
            Some((h, p)) => (h, p.parse().ok()),
            None => (authority, Some(if tls { 443 } else { 80 })),
        };
        let Some(port) = port else { continue };
        if ipv4_host(host) != Ok(None)
            || out.iter().any(|h| h.port == port && h.tls != tls)
            || port == PORTIA_PORT && !tls
        {
            continue;
        }
        let new = RegistryHost {
            host: host.into(),
            port,
            tls,
        };
        if !out.contains(&new) {
            out.push(new);
        }
    }
    out
}

/// 所有上游 (清單是空的為公有的) 的 `host:port`
pub fn upstream_entries(ups: &Upstreams) -> Vec<String> {
    let mut out = Vec::new();
    for (eco, list) in [(Ecosystem::Npm, &ups.npm), (Ecosystem::Nuget, &ups.nuget)] {
        let public = public_url(eco).ok();
        if list.is_empty() {
            out.extend(public.and_then(host_port));
        }
        out.extend(list.iter().filter_map(|u| host_port(u.url.as_deref().or(public)?)));
    }
    // PyPI 沒有私有上游
    out.extend(["pypi.org:443".to_string(), "files.pythonhosted.org:443".to_string()]);
    out
}

/// 已正規化的網址的 `host:port`
fn host_port(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split('/').next()?;
    Some(match authority.contains(':') {
        true => authority.to_string(),
        false => format!("{authority}:{}", if scheme == "https" { 443 } else { 80 }),
    })
}

/// 網址的主機是 IPv4 位址時，那個位址
pub fn ip_host(url: &str) -> Option<&str> {
    let authority = url.split_once("://")?.1.split('/').next()?;
    let host = authority.split(':').next()?;
    (ipv4_host(host) != Ok(None)).then_some(host)
}

/// Portia 自己的 port (HTTPS；與 `runtime/config/portia.toml` 一致)
pub const PORTIA_PORT: u16 = 8443;

/// [`hosts`] 的主機名稱 (不重複)
pub fn host_names(ups: &Upstreams) -> Vec<String> {
    let mut out: Vec<String> = hosts(ups).into_iter().map(|h| h.host).collect();
    out.sort();
    out.dedup();
    out
}

/// 只剩公有 registry 時等同預設：清空。
fn normalize(list: &mut Vec<Upstream>) {
    if list.iter().all(Upstream::is_public) {
        list.clear();
    }
}

/// 公有 registry 排在任何私有上游之前：別人可在公有 registry 註冊同名套件，取代私有套件。
pub fn public_shadows_private(list: &[Upstream]) -> bool {
    match list.iter().position(Upstream::is_public) {
        Some(i) => list[i + 1..].iter().any(|u| !u.is_public()),
        None => false,
    }
}

/// 加入私有上游：排在最前面 (優先於公有)；清單原本是空的時候，公有 registry 補在後面。
pub fn add(list: &mut Vec<Upstream>, up: Upstream) {
    if list.is_empty() {
        list.push(Upstream::public());
    }
    list.insert(0, up);
}

/// 移除後的清單，以及是否放寬：移除私有上游後，它的套件名稱改由公有 registry 解析。
pub fn remove(list: &[Upstream], name: &str) -> Result<(Vec<Upstream>, bool)> {
    let i = list
        .iter()
        .position(|u| u.name == name)
        .ok_or_else(|| Error::new(format!("{name} is not an upstream; see `uran package upstream list`")))?;
    let mut out = list.to_vec();
    let removed = out.remove(i);
    normalize(&mut out);
    let widens = !removed.is_public() && (out.is_empty() || out.iter().any(Upstream::is_public));
    Ok((out, widens))
}

/// 改一個私有上游的 `public_redirect`，以及是否放寬 (改成 `next`)。
pub fn set_public_redirect(list: &[Upstream], name: &str, value: PublicRedirect) -> Result<(Vec<Upstream>, bool)> {
    if name == PUBLIC {
        return Err(Error::new("the public registry takes no options"));
    }
    let mut out = list.to_vec();
    let u = out
        .iter_mut()
        .find(|u| u.name == name)
        .ok_or_else(|| Error::new(format!("{name} is not an upstream; see `uran package upstream list`")))?;
    let widens = u.public_redirect == PublicRedirect::Deny && value == PublicRedirect::Next;
    u.public_redirect = value;
    Ok((out, widens))
}

/// 依 `names` 重新排序 (必須恰好是現有的名稱)，以及是否放寬 (公有排到私有之前)。
pub fn reorder(list: &[Upstream], names: &[String]) -> Result<(Vec<Upstream>, bool)> {
    let mut out = Vec::with_capacity(list.len());
    for n in names {
        let u = list
            .iter()
            .find(|u| u.name == *n)
            .ok_or_else(|| Error::new(format!("{n} is not an upstream; see `uran package upstream list`")))?;
        if out.contains(u) {
            return Err(Error::new(format!("{n} is listed twice")));
        }
        out.push(u.clone());
    }
    if out.len() != list.len() {
        return Err(Error::new("list every upstream exactly once, in the new order"));
    }
    let widens = public_shadows_private(&out);
    Ok((out, widens))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// compose 的每個服務、每個 Environment 的服務與容器、agent 網段都不能當成上游
    #[test]
    fn uran_services_are_not_upstreams() {
        let compose = include_str!("../../runtime/compose.yml");
        let services = compose.split_once("\nservices:\n").unwrap().1;
        let services = services.split_once("\nnetworks:\n").unwrap().0;
        let mut hosts: Vec<String> = services
            .lines()
            .filter_map(|l| l.strip_prefix("  ")?.strip_suffix(':'))
            .filter(|n| !n.starts_with([' ', '#']))
            .map(str::to_string)
            .collect();
        assert!(hosts.len() >= 14, "{hosts:?}");
        for env in ["default", "web"] {
            hosts.push(crate::agents::service(env));
            hosts.push(crate::agents::container(env));
        }
        hosts.extend(["uran-miranda", "portia.dns.podman", "uran-egress-1.dns.podman"].map(String::from));
        hosts.extend(["10.231.0.11", "10.231.0.200", "0x0ae7000b"].map(String::from));
        for h in hosts {
            for url in [format!("http://{h}/"), format!("https://{h}:3000/npm/")] {
                assert!(check_url(Ecosystem::Npm, &url, true).is_err(), "{url}");
            }
        }
        for ok in ["agent-env-x.corp", "uran-npm.corp", "10.231.1.5", "10.23.0.5", "agents"] {
            let url = format!("https://{ok}/");
            assert!(check_url(Ecosystem::Npm, &url, false).is_ok(), "{url}");
        }
    }

    fn private(name: &str) -> Upstream {
        Upstream {
            name: name.into(),
            url: Some(format!("https://{name}.corp/repository/npm/")),
            auth: Auth::Bearer,
            allow_http: false,
            ca: None,
            public_redirect: PublicRedirect::Deny,
        }
    }

    fn names(list: &[Upstream]) -> Vec<&str> {
        list.iter().map(|u| u.name.as_str()).collect()
    }

    #[test]
    fn urls_are_normalized() {
        let npm = |u: &str| check_url(Ecosystem::Npm, u, false);
        assert_eq!(
            npm("https://nexus.corp/repository/npm").unwrap(),
            "https://nexus.corp/repository/npm/"
        );
        assert_eq!(npm("https://nexus.corp").unwrap(), "https://nexus.corp/");
        assert_eq!(npm("https://10.1.2.3:8443/npm/").unwrap(), "https://10.1.2.3:8443/npm/");
        assert_eq!(
            npm("https://nexus/").unwrap(),
            "https://nexus/",
            "single-label internal name"
        );
        assert_eq!(
            check_url(
                Ecosystem::Nuget,
                "https://nexus.corp/repository/nuget/index.json",
                false
            )
            .unwrap(),
            "https://nexus.corp/repository/nuget/index.json"
        );
        assert_eq!(
            check_url(Ecosystem::Npm, "http://nexus.corp:8081/npm", true).unwrap(),
            "http://nexus.corp:8081/npm/"
        );
    }

    /// 繞過：明文、其他 scheme、帳密、query、fragment、編碼、路徑穿越、大小寫變形、控制字元、內部服務。
    #[test]
    fn dangerous_urls_are_rejected_without_echoing_them() {
        for bad in [
            "http://nexus.corp/npm/",
            "HTTPS://nexus.corp/npm/",
            "Https://nexus.corp/npm/",
            "ftp://nexus.corp/npm/",
            "file:///etc/passwd",
            "nexus.corp/npm/",
            "https://",
            "https:///npm/",
            "https://user:hunter2@nexus.corp/npm/",
            "https://hunter2@nexus.corp/npm/",
            "https://nexus.corp/npm/?token=hunter2",
            "https://nexus.corp/npm/#hunter2",
            "https://nexus.corp/npm/%2e%2e/hunter2",
            "https://nexus.corp/npm/../hunter2",
            "https://nexus.corp/npm/./hunter2",
            "https://nexus.corp//hunter2",
            "https://nexus.corp/npm\\hunter2",
            "https://nexus.corp/np m/",
            "https://nexus.corp/npm/\nhunter2",
            "https://NEXUS.corp/npm/",
            "https://nexus..corp/npm/",
            "https://-nexus.corp/npm/",
            "https://nexus.corp:0/npm/",
            "https://nexus.corp:99999/npm/",
            "https://nexus.corp:80a/npm/",
            "https://[::1]/npm/",
            "https://localhost/npm/",
            "https://127.0.0.1/npm/",
            "https://169.254.169.254/latest/",
            "https://0.0.0.0/npm/",
            // 數字形式的 IPv4 (WHATWG URL 解析後是 127.0.0.1、0.0.0.0、169.254.169.254)
            "https://2130706433/npm/",
            "https://0177.0.0.1/npm/",
            "https://0x7f.0.0.1/npm/",
            "https://0x7f000001/npm/",
            "https://127.1/npm/",
            "https://0/npm/",
            "https://0x0/npm/",
            "https://00/npm/",
            "https://2852039166/latest/",
            "https://0xa9.0xfe.0xa9.0xfe/latest/",
            "https://0251.0376.0251.0376/latest/",
            "https://169.254.1.1/npm/",
            "https://127.255.255.254/npm/",
            "https://0.1.2.3/npm/",
            "https://255.255.255.255/npm/",
            "https://100.100.100.200/npm/",
            "https://metadata.google.internal/computeMetadata/",
            // 不合法的 IPv4 (URL 解析本身會失敗)
            "https://256.0.0.1/npm/",
            "https://1.2.3.4.5/npm/",
            "https://4294967296/npm/",
            "https://099.0.0.1/npm/",
            "https://x.localhost/npm/",
            "https://host.docker.internal/npm/",
            "https://host.containers.internal:8081/npm/",
            "https://miranda/npm/",
            "https://db:5432/",
            "https://egress:3128/",
            &format!("https://nexus.corp/{}", "a".repeat(260)),
        ] {
            let err = npm_err(bad);
            assert!(!err.contains("hunter2"), "{err}");
        }
        fn npm_err(u: &str) -> String {
            check_url(Ecosystem::Npm, u, false).expect_err(u).0
        }
        // --allow-http 只放寬 scheme
        for bad in ["http://u:hunter2@nexus.corp/", "http://localhost/", "ftp://nexus.corp/"] {
            assert!(check_url(Ecosystem::Npm, bad, true).is_err(), "{bad}");
        }
        assert!(check_url(Ecosystem::Nuget, "https://nexus.corp/repository/nuget/", false).is_err());
        assert!(check_url(Ecosystem::Pypi, "https://nexus.corp/simple/", false).is_err());
    }

    /// IPv4 依 WHATWG URL 規則解析 (與 Portia 的 `url` crate 相同)；數值以手算驗證。
    #[test]
    fn ipv4_hosts_are_parsed_like_urls() {
        use std::net::Ipv4Addr;
        let ip = |h: &str| ipv4_host(h).unwrap().unwrap();
        assert_eq!(ip("2130706433"), Ipv4Addr::new(127, 0, 0, 1)); // 127 × 2^24 + 1
        assert_eq!(ip("0177.0.0.1"), Ipv4Addr::new(127, 0, 0, 1)); // 0o177 = 127
        assert_eq!(ip("0x7f.0.0.1"), Ipv4Addr::new(127, 0, 0, 1));
        assert_eq!(ip("127.1"), Ipv4Addr::new(127, 0, 0, 1));
        assert_eq!(ip("0"), Ipv4Addr::new(0, 0, 0, 0));
        assert_eq!(ip("0x"), Ipv4Addr::new(0, 0, 0, 0));
        assert_eq!(ip("2852039166"), Ipv4Addr::new(169, 254, 169, 254)); // 0xA9FEA9FE
        assert_eq!(ip("10.1.65535"), Ipv4Addr::new(10, 1, 255, 255));
        assert_eq!(ip("192.168.1.10."), Ipv4Addr::new(192, 168, 1, 10));
        assert_eq!(ip("4294967295"), Ipv4Addr::new(255, 255, 255, 255));
        for not_ip in ["nexus.corp", "nexus", "a.b.c.d", "1.2.3.nexus", "0x7f.corp"] {
            assert_eq!(ipv4_host(not_ip), Ok(None), "{not_ip}");
        }
        for invalid in [
            "4294967296",
            "256.0.0.1",
            "1.2.3.4.5",
            "1.2.3.256",
            "1.2.65536",
            "099",
            "1..2",
            "08.1",
        ] {
            assert_eq!(ipv4_host(invalid), Err(()), "{invalid}");
        }
        // 區域網路的私有位址是使用者核准的上游
        for ok in [
            "https://10.0.0.5/npm/",
            "https://192.168.1.10:8081/repository/npm/",
            "https://172.16.0.1/npm/",
            "https://100.64.0.1/npm/",
        ] {
            assert!(check_url(Ecosystem::Npm, ok, false).is_ok(), "{ok}");
        }
    }

    /// 指到 Portia 的主機：公有與每個 npm 上游；IP 位址、NuGet、port 衝突的不含
    #[test]
    fn registry_hosts_follow_the_npm_upstreams() {
        let list = |urls: &[&str]| Upstreams {
            npm: urls
                .iter()
                .enumerate()
                .map(|(i, u)| Upstream {
                    url: Some(check_url(Ecosystem::Npm, u, true).unwrap()),
                    ..private(&format!("n{i}"))
                })
                .chain([Upstream::public()])
                .collect(),
            nuget: vec![private("nuget")],
        };
        let of = |urls: &[&str]| -> Vec<String> {
            let found = hosts(&list(urls)).into_iter().skip(1);
            found.map(|h| format!("{}:{}:{}", h.host, h.port, h.tls)).collect()
        };
        let public = RegistryHost {
            host: "registry.npmjs.org".into(),
            port: 443,
            tls: true,
        };
        assert_eq!(hosts(&Upstreams::default()), [public]);
        assert_eq!(
            of(&[
                "https://npm.corp/a/",
                "https://npm.corp/b/",
                "http://nexus:8081/npm/",
                "https://npm.corp:8443/"
            ]),
            ["npm.corp:443:true", "nexus:8081:false", "npm.corp:8443:true"]
        );
        assert!(of(&["https://10.0.0.5/npm/", "http://192.168.1.2:8081/"]).is_empty());
        assert_eq!(ip_host("http://192.168.1.2:8081/npm/"), Some("192.168.1.2"));
        assert_eq!(ip_host("http://nexus:8081/npm/"), None);
        assert!(of(&["http://npm.corp:443/", "http://npm.corp:8443/"]).is_empty());
        assert_eq!(
            of(&["http://a.corp:8081/", "https://b.corp:8081/"]),
            ["a.corp:8081:false"]
        );
        assert_eq!(
            host_names(&list(&["https://npm.corp/a/", "https://npm.corp:8443/"])),
            ["npm.corp", "registry.npmjs.org"]
        );
    }

    #[test]
    fn names_are_file_name_safe() {
        for good in ["nexus", "nexus-npm", "0a", &"a".repeat(32)] {
            assert!(valid_name(good), "{good}");
        }
        for bad in [
            "",
            "public",
            "Nexus",
            "-a",
            "a_b",
            "a.b",
            "a/b",
            "../a",
            "a b",
            "a\n",
            &"a".repeat(33),
        ] {
            assert!(!valid_name(bad), "{bad:?}");
        }
        assert_eq!(secret_name("nexus"), "registry-nexus");
    }

    #[test]
    fn add_puts_private_first_and_keeps_public() {
        let mut list = Vec::new();
        add(&mut list, private("a"));
        assert_eq!(names(&list), ["a", "public"]);
        add(&mut list, private("b"));
        assert_eq!(names(&list), ["b", "a", "public"]);
        assert!(!public_shadows_private(&list));
    }

    #[test]
    fn remove_reports_widening() {
        let list = vec![private("a"), private("b"), Upstream::public()];
        // 移除私有、公有仍在：放寬
        let (out, widens) = remove(&list, "a").unwrap();
        assert_eq!((names(&out), widens), (vec!["b", "public"], true));
        // 移除公有：收緊
        let (only_private, widens) = remove(&list, "public").unwrap();
        assert_eq!((names(&only_private), widens), (vec!["a", "b"], false));
        // 沒有公有時移除其中一個私有：不放寬
        let (out, widens) = remove(&only_private, "a").unwrap();
        assert_eq!((names(&out), widens), (vec!["b"], false));
        // 移除最後一個私有：回到預設 (只用公有)，放寬
        let (out, widens) = remove(&out, "b").unwrap();
        assert!(out.is_empty() && widens);
        // 只剩公有時清空 (等同預設)
        let (out, widens) = remove(&[private("a"), Upstream::public()], "a").unwrap();
        assert!(out.is_empty() && widens);
        assert!(remove(&list, "missing").is_err());
    }

    #[test]
    fn reorder_needs_every_name_once_and_reports_widening() {
        let list = vec![private("a"), private("b"), Upstream::public()];
        let order = |n: &[&str]| reorder(&list, &n.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let (out, widens) = order(&["b", "a", "public"]).unwrap();
        assert_eq!((names(&out), widens), (vec!["b", "a", "public"], false));
        assert!(order(&["public", "a", "b"]).unwrap().1, "public first");
        assert!(order(&["a", "public", "b"]).unwrap().1, "public before one private");
        for bad in [
            &["a", "b"][..],
            &["a", "a", "public"],
            &["a", "b", "public", "c"],
            &["a", "b", "public", "a"],
            &[],
        ] {
            assert!(order(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn public_redirect_is_per_upstream_and_reports_widening() {
        let list = vec![private("a"), private("b"), Upstream::public()];
        let (next, widens) = set_public_redirect(&list, "a", PublicRedirect::Next).unwrap();
        assert!(widens);
        assert_eq!(next[0].public_redirect, PublicRedirect::Next);
        assert_eq!(next[1..], list[1..], "only the named upstream changes");
        assert!(!set_public_redirect(&next, "a", PublicRedirect::Next).unwrap().1);
        assert_eq!(
            set_public_redirect(&next, "a", PublicRedirect::Deny).unwrap(),
            (list.clone(), false)
        );
        for bad in ["public", "missing", "A"] {
            assert!(set_public_redirect(&list, bad, PublicRedirect::Next).is_err(), "{bad}");
        }
        // 設定檔：預設不寫；未知的值拒絕讀取
        let text = toml::to_string(&list[0]).unwrap();
        assert!(!text.contains("public_redirect"), "{text}");
        assert_eq!(toml::from_str::<Upstream>(&text).unwrap(), list[0]);
        assert!(
            toml::to_string(&next[0])
                .unwrap()
                .contains("public_redirect = \"next\"")
        );
        for bad in ["\"follow\"", "\"NEXT\"", "true", "\"\""] {
            let text = format!("{text}public_redirect = {bad}\n");
            assert!(toml::from_str::<Upstream>(&text).is_err(), "{bad}");
        }
    }

    #[test]
    fn settings_are_checked() {
        let ok = Upstreams {
            npm: vec![private("a"), Upstream::public()],
            nuget: vec![],
        };
        ok.check().unwrap();
        let broken = |edit: fn(&mut Upstreams)| {
            let mut u = ok.clone();
            edit(&mut u);
            u.check().is_err()
        };
        assert!(broken(|u| u.npm[0].url = None));
        assert!(broken(|u| u.npm[0].url = Some("http://a.corp/".into())));
        assert!(
            broken(|u| u.npm[0].url = Some("https://a.corp/npm".into())),
            "not normalized"
        );
        assert!(broken(|u| u.npm[0].url = Some("https://u:p@a.corp/".into())));
        assert!(broken(|u| u.npm[0].name = "../a".into()));
        assert!(broken(|u| u.npm[0].auth = Auth::Apikey));
        assert!(broken(|u| u.npm[0].ca = Some("-----BEGIN PRIVATE KEY-----".into())));
        assert!(broken(|u| u.npm.push(Upstream::public())));
        assert!(
            broken(|u| u.npm[1].url = Some("https://evil.example/".into())),
            "public has no url"
        );
        assert!(broken(|u| u.npm[1].auth = Auth::Bearer));
        assert!(broken(|u| u.npm[1].public_redirect = PublicRedirect::Next));
        assert!(
            broken(|u| u.nuget.push(u.npm[0].clone())),
            "names are unique across ecosystems"
        );
        assert!(broken(|u| u.npm = (0..9).map(|i| private(&format!("n{i}"))).collect()));
    }

    #[test]
    fn ca_must_be_certificates_only() {
        let cert = "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";
        check_ca(cert).unwrap();
        for bad in [
            "",
            "MIIB",
            "-----BEGIN CERTIFICATE-----\nMIIB\n",
            &format!("{cert}-----BEGIN PRIVATE KEY-----\nMIIB\n-----END PRIVATE KEY-----\n"),
            &format!("{cert}\0"),
            &format!("{cert}{}", "A".repeat(MAX_CA_BYTES)),
        ] {
            assert!(check_ca(bad).is_err());
        }
    }
}

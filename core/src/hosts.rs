//! 遠端的 uran (`uran host`，`docs/hosts.md`)：設定的格式與檢查、兩邊握手的內容、`authorized_keys` 的一行。
//! 連線在 [`crate::commands::host_link`]，被連的一方在 [`crate::commands::hosts`]。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uran_web_proto::wire;

use crate::config::Config;
use crate::error::{Error, Result};
use crate::ssh;
use crate::tasks::host_mail::Route;

/// 秘密的名稱：`host-<名稱>`，值同 [`ssh::SECRET_PREFIX`] 的
pub const SECRET_PREFIX: &str = "host-";
/// 那一台的解鎖碼 ([`crate::vault`])：`vault-<名稱>`
pub const VAULT_PREFIX: &str = "vault-";
/// 兩邊在 op 協定之外的部分 (握手、請求的外層) 改變時加一
const VERSION: u32 = 4;

/// `[hosts.<名稱>]`
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Host {
    /// `帳號@主機:port`
    pub destination: String,
    /// `類型 base64`
    pub host_key: String,
    /// 那台主機的主對話可以指揮的這台電腦的 Agent (`uran host direct`)；`*` 為全部，預設都不行
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub directs: Vec<String>,
    /// 那台主機可以連哪些 Environment 的 Agent 分享的 server (`uran host share-server`)；`<主機>:<Environment>` 為另一台的
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<String>,
    /// 和那一台同步 Agent 的記憶 (`uran host memory --mode`，`docs/hosts.md`「記憶」)
    #[serde(default, skip_serializing_if = "MemoryMode::is_default")]
    pub memory: MemoryMode,
    /// 它的對外網路由這台提供 (`uran host egress`，[`crate::uplink`])；沒有時它自己連
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub egress: Option<crate::uplink::HostEgress>,
}

/// 那一台的記憶怎麼進這台。這台的一律自動送過去
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum MemoryMode {
    /// 等你核准
    #[default]
    Ask,
    /// 直接收下 (兩台改了同一段的、檢討仍等你)
    Auto,
    /// 不同步
    Off,
}

impl MemoryMode {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Auto => "auto",
            Self::Off => "off",
        }
    }
}

/// `[host_access]`
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct HostAccess {
    pub enabled: bool,
    /// 連進來的電腦 (key 的 fingerprint) 在這裡的名稱：這裡的 Agent 以 `<名稱>:<Agent>` 指揮它的
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub names: BTreeMap<String, String>,
    /// 這台的設定跟著哪一台電腦 (key 的 fingerprint，`uran host allow --follow`)；秘密與金鑰不跟著
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follows: Option<String>,
    /// 對外網路經跟著的那台 (由它決定，[`crate::uplink::on`])
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub uplink: bool,
}

impl HostAccess {
    pub fn is_off(&self) -> bool {
        *self == Self::default()
    }
}

/// 加入其他主機的那台，在被加入的主機上的名稱 (`uran host allow` 沒有指定時)，也是它在 WebUI 的名稱
pub const MANAGER: &str = "manager";

/// 另一台主機在信箱與紀錄中的代號：連過去的為 `host:<名稱>`，連進來的為 `key:<fingerprint>`
pub fn peer_of(cfg: &Config, name: &str) -> Option<String> {
    if cfg.hosts.contains_key(name) {
        return Some(format!("host:{name}"));
    }
    let key = cfg.host_access.names.iter().find(|(_, n)| *n == name)?.0;
    Some(format!("key:{key}"))
}

/// [`peer_of`] 的反向；連進來而沒有取名的為 `None`
pub fn name_of<'a>(cfg: &'a Config, peer: &'a str) -> Option<&'a str> {
    match peer.split_once(':')? {
        ("host", n) => cfg.hosts.contains_key(n).then_some(n),
        ("key", k) => cfg.host_access.names.get(k).map(String::as_str),
        _ => None,
    }
}

/// 到 `name` 的路：直接相連的，或請連進來的電腦 (manager) 轉送。那一台有沒有連著 `name`、允不允許，由它檢查。
/// 設定跟著某一台時由它轉送，否則只有一台連進來時才分得出來
pub fn route(cfg: &Config, name: &str) -> Option<Route> {
    if let Some(peer) = peer_of(cfg, name) {
        return Some(Route {
            peer,
            via: String::new(),
        });
    }
    let access = &cfg.host_access;
    let mut names = access.names.keys();
    let key = access
        .follows
        .as_ref()
        .or_else(|| names.next().filter(|_| names.next().is_none()))?;
    (access.enabled && ssh::valid_name(name)).then(|| Route {
        peer: format!("key:{key}"),
        via: name.into(),
    })
}

/// 這台電腦的 Agent 可以指揮的其他主機 (每台可以有一個名稱)
pub fn names(cfg: &Config) -> impl Iterator<Item = &String> {
    cfg.hosts.keys().chain(cfg.host_access.names.values())
}

pub fn secret(name: &str) -> String {
    format!("{SECRET_PREFIX}{name}")
}

pub fn vault_secret(name: &str) -> String {
    format!("{VAULT_PREFIX}{name}")
}

/// 拆開的位址。由使用者自己加入，所以區域網路與本機 (VM) 的位址都可以，不套用白名單網域的規則
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    pub user: String,
    /// 名稱、IPv4 或 IPv6 (不含方括號)
    pub host: String,
    pub port: u16,
}

impl Destination {
    /// `帳號@主機[:port]`，IPv6 寫成 `[::1]`
    pub fn parse(s: &str) -> Result<Self> {
        let bad = |why: &str| Error::new(format!("invalid address {s:?}: {why}"));
        let (user, rest) = s.split_once('@').ok_or_else(|| bad("use user@host[:port]"))?;
        if !uran_web_proto::ssh::valid_user(user) {
            return Err(bad("the user may use letters, digits, '.', '_' and '-'"));
        }
        let (host, port) = match rest.strip_prefix('[') {
            Some(v6) => {
                let (host, tail) = v6.split_once(']').ok_or_else(|| bad("use [IPv6]:port"))?;
                host.parse::<std::net::Ipv6Addr>()
                    .map_err(|_| bad("not an IPv6 address"))?;
                let port = match tail {
                    "" => None,
                    _ => Some(tail.strip_prefix(':').ok_or_else(|| bad("use [IPv6]:port"))?),
                };
                (host, port)
            }
            None => match rest.split_once(':') {
                Some((h, p)) => (h, Some(p)),
                None => (rest, None),
            },
        };
        // 開頭不是 `-`：不會被 ssh 當成參數
        let name_ok = host.len() <= 253
            && host.split('.').all(|l| {
                !l.is_empty()
                    && !l.starts_with('-')
                    && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            });
        if !rest.starts_with('[') && !name_ok {
            return Err(bad("not a host name or IP address"));
        }
        let port = match port {
            None => 22,
            Some(p) => p
                .parse::<u16>()
                .ok()
                .filter(|n| *n > 0 && n.to_string() == p)
                .ok_or_else(|| bad("the port must be 1 to 65535"))?,
        };
        Ok(Self {
            user: user.into(),
            host: host.to_ascii_lowercase(),
            port,
        })
    }

    /// `known_hosts` 的一行 (`key`：`類型 base64`)
    pub fn known_hosts(&self, key: &str) -> String {
        match self.port {
            22 => format!("{} {key}\n", self.host),
            port => format!("[{}]:{port} {key}\n", self.host),
        }
    }
}

impl std::fmt::Display for Destination {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.host.contains(':') {
            write!(f, "{}@[{}]:{}", self.user, self.host, self.port)
        } else {
            write!(f, "{}@{}:{}", self.user, self.host, self.port)
        }
    }
}

impl Host {
    pub fn check(&self, name: &str) -> Result<()> {
        let bad = |why: &str| Err(Error::new(format!("hosts.{name}: {why}")));
        if !ssh::valid_name(name) {
            return bad("names use a-z, 0-9 and '-', starting with a letter (up to 32)");
        }
        if Destination::parse(&self.destination)?.to_string() != self.destination {
            return bad("the address must be user@host:port in lowercase");
        }
        if !crate::agents::directs_ok(&self.directs) {
            return bad(
                "directs must be [\"*\"] or agent names, each once, and <host>:<agent> for agents on other hosts",
            );
        }
        if !servers_ok(&self.servers) {
            return bad("servers must be environment names, each once, and <host>:<environment> for other hosts");
        }
        if let Some(why) = self.egress.as_ref().and_then(|e| e.check().err()) {
            return bad(why);
        }
        ssh::host_key_fingerprint(&self.host_key)
            .map(|_| ())
            .or_else(|_| bad("invalid host key"))
    }
}

fn servers_ok(v: &[String]) -> bool {
    let name = |s: &str| uran_web_proto::admin::agent_name_ok(s);
    v.len() <= 64
        && v.iter()
            .enumerate()
            .all(|(i, e)| !v[..i].contains(e) && (name(e) || crate::agents::host_agent(e).is_some()))
}

/// 設定的檢查 ([`Config::check_savable`])
pub fn check(cfg: &Config) -> Result<()> {
    if cfg.hosts.len() > wire::MAX_HOSTS {
        return Err(Error::new(format!("at most {} hosts", wire::MAX_HOSTS)));
    }
    cfg.hosts.iter().try_for_each(|(name, h)| h.check(name))?;
    for (name, h) in &cfg.hosts {
        let slot = |x: &Host| x.egress.as_ref().map(|e| e.slot);
        if slot(h).is_some_and(|s| cfg.hosts.values().filter(|x| slot(x) == Some(s)).count() > 1) {
            return Err(Error::new(format!("hosts.{name}.egress.slot: used by another host")));
        }
        for (to, _) in h.directs.iter().filter_map(|d| crate::agents::host_agent(d)) {
            if to == name || !cfg.hosts.contains_key(to) {
                return Err(Error::new(format!("hosts.{name}.directs: no other host {to}")));
            }
        }
        for (from, _) in h.servers.iter().filter_map(|d| crate::agents::host_agent(d)) {
            if from == name || !cfg.hosts.contains_key(from) {
                return Err(Error::new(format!("hosts.{name}.servers: no other host {from}")));
            }
        }
    }
    let access = &cfg.host_access.names;
    if access.len() > wire::MAX_HOSTS {
        return Err(Error::new(format!("host_access: at most {} names", wire::MAX_HOSTS)));
    }
    if cfg.host_access.follows.as_ref().is_some_and(|k| !valid_fingerprint(k)) {
        return Err(Error::new("host_access.follows: must be a key fingerprint (SHA256:…)"));
    }
    for (key, name) in access {
        if !valid_fingerprint(key) || !ssh::valid_name(name) {
            return Err(Error::new(format!("host_access.names: invalid entry {name:?}")));
        }
        if names(cfg).filter(|n| *n == name).count() > 1 {
            return Err(Error::new(format!("{name} already names another host")));
        }
    }
    check_agents(cfg)
}

/// Agent 的 `coordinates`、`handoff_to` 列出的主機都在設定內。有電腦連進來時，不認得的由它轉送 ([`route`])
fn check_agents(cfg: &Config) -> Result<()> {
    if !cfg.host_access.is_off() {
        return Ok(());
    }
    for (agent, a) in &cfg.agents {
        for n in a.coordinates.iter().chain(&a.handoff_to) {
            if let Some((host, _)) = crate::agents::host_agent(n)
                && !names(cfg).any(|h| h == host)
            {
                return Err(Error::new(format!("agents.{agent}: no host {host} ({n})")));
            }
        }
    }
    Ok(())
}

/// 為連進來的電腦 (`key`) 取名：沒有指定時沿用原本的，再來是 [`MANAGER`]。
/// 名稱已給另一把 key 時：指定了名稱，或設定要跟著它 (`follow`)，就改給這一把；否則不取名。
/// 回傳它現在的名稱，以及原本用這個名稱、設定跟著的那台是不是由它取代 (換了 key 後重新加入)
pub fn name_key(cfg: &mut Config, key: &str, name: Option<&str>, follow: bool) -> (Option<String>, bool) {
    let access = &cfg.host_access;
    let name = match name {
        Some(n) => n.to_string(),
        None => {
            if let Some(n) = access.names.get(key) {
                return (Some(n.clone()), false);
            }
            let taken = access.names.values().any(|n| n == MANAGER);
            if cfg.hosts.contains_key(MANAGER) || (taken && !follow) {
                return (None, false);
            }
            MANAGER.to_string()
        }
    };
    let mut replaces = false;
    let access = &mut cfg.host_access;
    access.names.retain(|k, old| {
        let keep = *old != name || k == key;
        if !keep && access.follows.as_ref() == Some(k) {
            access.follows = None;
            replaces = true;
        }
        keep
    });
    if let Some(old) = access.names.insert(key.into(), name.clone())
        && old != name
    {
        forget(cfg, &old);
    }
    (Some(name), replaces)
}

/// 移除主機後，Agent 的 `coordinates`、`handoff_to` 與其他主機的 `directs`、`servers` 不再列它的
pub fn forget(cfg: &mut Config, name: &str) {
    forget_where(cfg, |h| h == name);
}

/// 不再有電腦能連進來轉送：不認得的主機都拿掉
pub fn forget_unknown(cfg: &mut Config) {
    if cfg.host_access.is_off() {
        let known: Vec<String> = names(cfg).cloned().collect();
        forget_where(cfg, |h| !known.iter().any(|k| k == h));
    }
}

fn forget_where(cfg: &mut Config, gone: impl Fn(&str) -> bool) {
    let agents = cfg
        .agents
        .values_mut()
        .flat_map(|a| [&mut a.coordinates, &mut a.handoff_to]);
    for list in agents.chain(cfg.hosts.values_mut().flat_map(|h| [&mut h.directs, &mut h.servers])) {
        list.retain(|n| crate::agents::host_agent(n).is_none_or(|(h, _)| !gone(h)));
    }
}

/// 被連的一方先送的一行。`protocol` 相同才能互通：op 的參數與結果都是嚴格解析
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    pub uran: String,
    pub protocol: String,
    /// 送的一方的設定跟著收的一方
    pub follows: bool,
}

impl Hello {
    pub fn current(follows: bool) -> Self {
        Self {
            uran: env!("CARGO_PKG_VERSION").into(),
            protocol: protocol(),
            follows,
        }
    }
}

/// op 協定的原始碼 (內嵌的 `moons/titania/proto`) 的 SHA-256
fn protocol() -> String {
    let mut all = format!("{VERSION}\0").into_bytes();
    for (path, data, _) in crate::assets::SATELLITE_FILES {
        if path.contains("titania/proto/src/") {
            all.extend_from_slice(path.as_bytes());
            all.push(0);
            all.extend_from_slice(data);
            all.push(0);
        }
    }
    crate::assets::sha256_hex(&all)
}

/// 一個請求：沒有 actor (由執行的一方填自己的帳號)。寫入類必須有 `request`，重送時不變
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostRequest {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    pub op: String,
    pub args: serde_json::Value,
}

/// 請求編號：32 個小寫 hex
pub fn valid_request(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// 公鑰的指紋 (`SHA256:…`)，也是稽核中對方的識別
pub fn valid_fingerprint(s: &str) -> bool {
    s.strip_prefix("SHA256:")
        .is_some_and(|b| b.len() == 43 && b.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/'))
}

/// 使用者貼上的公鑰 → `類型 base64`；只收 uran 產生的類型，註解不用
pub fn parse_public_key(s: &str) -> Result<String> {
    let f: Vec<&str> = s.split_whitespace().collect();
    match f[..] {
        [kind @ "ssh-ed25519", blob] | [kind @ "ssh-ed25519", blob, _] if ssh::valid_host_key(kind, blob) => {
            Ok(format!("{kind} {blob}"))
        }
        _ => Err(Error::new(
            "not the key printed by `uran host add`; paste the whole `ssh-ed25519 …` text in quotes",
        )),
    }
}

/// `authorized_keys` 的一行：這把 key 只能執行 `host serve`，不能開 shell、轉發或換成別的指令。
/// `home` 只在不是預設位置時帶
pub fn authorized_line(exe: &str, home: Option<&str>, key: &str) -> Result<String> {
    // 這一行由對方帳號的 shell 解析，外面還有一層雙引號：只收不需要跳脫的字元
    let plain = |p: &str| p.starts_with('/') && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._+-".contains(&b));
    if let Some(p) = [Some(exe), home].into_iter().flatten().find(|p| !plain(p)) {
        return Err(Error::new(format!(
            "{p:?} has characters that cannot go into authorized_keys; use a path with only letters, digits, '/', '.', '_', '+' and '-'"
        )));
    }
    let env = home.map(|h| format!("URAN_HOME={h} ")).unwrap_or_default();
    let from = ssh::host_key_fingerprint(key)?;
    Ok(format!(
        r#"restrict,command="{env}{exe} host serve {from}" {key} uran-host"#
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = ssh::tests::HOST;

    #[test]
    fn destinations() {
        for (input, want) in [
            ("puck@vm", "puck@vm:22"),
            ("puck@127.0.0.1:2222", "puck@127.0.0.1:2222"),
            ("puck@VM.local:22", "puck@vm.local:22"),
            ("puck@[::1]:2222", "puck@[::1]:2222"),
            ("puck@[fe80::1]", "puck@[fe80::1]:22"),
        ] {
            assert_eq!(Destination::parse(input).unwrap().to_string(), want);
        }
        for bad in [
            "vm",
            "@vm",
            "puck@",
            "puck@-oProxyCommand=x",
            "-l@vm",
            "puck@vm:0",
            "puck@vm:022",
            "puck@vm:65536",
            "puck@vm:",
            "puck@a b",
            "puck@a\nb",
            "puck@a;b",
            "puck@a..b",
            "puck@::1",
            "puck@[::1",
            "puck@[::1]x",
            "puck@[vm]:22",
            "a@b@c",
            "puck@$(x)",
            "puck@%h",
        ] {
            assert!(Destination::parse(bad).is_err(), "{bad}");
        }
        let d = Destination::parse("puck@vm:2222").unwrap();
        assert_eq!(d.known_hosts("k v"), "[vm]:2222 k v\n");
        assert_eq!(Destination::parse("puck@vm").unwrap().known_hosts("k v"), "vm k v\n");
    }

    #[test]
    fn settings_are_checked() {
        let ok = Host {
            destination: "puck@vm:22".into(),
            host_key: KEY.into(),
            directs: vec![],
            servers: Vec::new(),
            memory: Default::default(),
            egress: None,
        };
        assert!(ok.check("vm").is_ok());
        assert!(ok.check("../vm").is_err());
        for (d, k) in [
            ("puck@vm", KEY),
            ("puck@VM:22", KEY),
            ("puck@vm:22", "ssh-ed25519 AAAA"),
        ] {
            let h = Host {
                destination: d.into(),
                host_key: k.into(),
                directs: vec![],
                servers: Vec::new(),
                memory: Default::default(),
                egress: None,
            };
            assert!(h.check("vm").is_err(), "{d} {k}");
        }
    }

    #[test]
    fn the_computer_that_connects_is_called_manager() {
        let (a, b) = (
            format!("SHA256:{}", "a".repeat(43)),
            format!("SHA256:{}", "b".repeat(43)),
        );
        let named = |cfg: &Config, k: &str| cfg.host_access.names.get(k).cloned();
        let some = |n: &str| Some(n.to_string());
        let mut cfg = Config::default();
        assert_eq!(name_key(&mut cfg, &a, None, false), (some(MANAGER), false));
        // 沿用：重新執行不改名，指定的名稱也留著
        assert_eq!(name_key(&mut cfg, &a, Some("laptop"), false), (some("laptop"), false));
        assert_eq!(name_key(&mut cfg, &a, None, true), (some("laptop"), false));
        // 第二台：名稱還空著就給它；已有人用時不搶
        assert_eq!(name_key(&mut cfg, &b, None, false), (some(MANAGER), false));
        cfg.host_access.names.remove(&a);
        assert_eq!(name_key(&mut cfg, &a, None, false), (None, false));
        assert_eq!((named(&cfg, &a), named(&cfg, &b)), (None, some(MANAGER)));
        // 換了 key 後重新加入：設定跟著它的，名稱也改給它
        cfg.host_access.follows = Some(b.clone());
        assert_eq!(name_key(&mut cfg, &a, None, true), (some(MANAGER), true));
        assert_eq!((named(&cfg, &a), named(&cfg, &b)), (some(MANAGER), None));
        assert_eq!(cfg.host_access.follows, None);
        // 這台加入的主機已用這個名稱
        let mut cfg = Config::default();
        cfg.hosts.insert(
            MANAGER.into(),
            Host {
                destination: "a@b:22".into(),
                host_key: String::new(),
                directs: vec![],
                servers: vec![],
                memory: Default::default(),
                egress: None,
            },
        );
        assert_eq!(name_key(&mut cfg, &a, None, true), (None, false));
        assert!(cfg.host_access.names.is_empty());
    }

    #[test]
    fn names_are_unique_and_agents_only_list_known_hosts() {
        let host = |directs: &[&str]| Host {
            destination: "puck@vm:22".into(),
            host_key: KEY.into(),
            directs: directs.iter().map(|s| s.to_string()).collect(),
            servers: Vec::new(),
            memory: Default::default(),
            egress: None,
        };
        let from = ssh::host_key_fingerprint(KEY).unwrap();
        let mut cfg = Config::default();
        cfg.hosts.insert("vm".into(), host(&["*"]));
        cfg.host_access.names.insert(from.clone(), "mac".into());
        check(&cfg).unwrap();
        assert_eq!(peer_of(&cfg, "vm").as_deref(), Some("host:vm"));
        let key = format!("key:{from}");
        assert_eq!(peer_of(&cfg, "mac"), Some(key.clone()));
        assert_eq!(
            (name_of(&cfg, &key), name_of(&cfg, "host:vm")),
            (Some("mac"), Some("vm"))
        );
        assert_eq!((name_of(&cfg, "host:mac"), name_of(&cfg, "key:x")), (None, None));
        // Agent 只能列設定內的主機；移除主機時一併拿掉
        let main = cfg.agents.entry("main".into()).or_default();
        main.coordinates = vec!["vm:dev".into(), "mac:dev".into()];
        check(&cfg).unwrap();
        let mut gone = cfg.clone();
        gone.hosts.remove("vm");
        // 有電腦連進來：可能由它轉送
        check(&gone).unwrap();
        let via = |v: &str| Route {
            peer: key.clone(),
            via: v.into(),
        };
        assert_eq!(route(&gone, "mac"), Some(via("")));
        assert_eq!(route(&gone, "vm"), None, "nobody may connect");
        gone.host_access.enabled = true;
        assert_eq!(route(&gone, "vm"), Some(via("vm")));
        assert_eq!(route(&gone, "../vm"), None);
        let second = format!("SHA256:{}", "A".repeat(43));
        gone.host_access.names.insert(second.clone(), "pc".into());
        assert_eq!(route(&gone, "vm"), None, "two computers connect");
        gone.host_access.follows = Some(from.clone());
        assert_eq!(route(&gone, "vm"), Some(via("vm")));
        gone.host_access = HostAccess::default();
        gone.agents.get_mut("main").unwrap().coordinates.pop();
        assert!(check(&gone).unwrap_err().0.contains("no host vm"));
        gone.agents.get_mut("main").unwrap().coordinates.push("dev".into());
        forget_unknown(&mut gone);
        check(&gone).unwrap();
        assert_eq!(gone.agents["main"].coordinates, ["dev"]);
        let mut gone = cfg.clone();
        gone.hosts.insert("nas".into(), host(&["*", "vm:dev"]));
        check(&gone).unwrap();
        for bad in ["nas:dev", "lab:dev", "mac:dev"] {
            gone.hosts.get_mut("nas").unwrap().directs = vec![bad.into()];
            assert!(check(&gone).is_err(), "{bad}");
        }
        gone.hosts.insert("nas".into(), host(&["*", "vm:dev"]));
        gone.hosts.remove("vm");
        forget(&mut gone, "vm");
        check(&gone).unwrap();
        assert_eq!(gone.agents["main"].coordinates, ["mac:dev"]);
        assert_eq!(gone.hosts["nas"].directs, ["*"]);
        // 同名、變形的名稱、directs
        cfg.host_access.names.insert(from.clone(), "vm".into());
        assert!(check(&cfg).is_err());
        cfg.host_access.names.insert(from, "Mac".into());
        assert!(check(&cfg).is_err());
        for bad in [
            &["*", "dev"][..],
            &["dev", "dev"],
            &["../dev"],
            &["vm:*"],
            &["a/vm:dev"],
            &[""],
        ] {
            assert!(host(bad).check("vm").is_err(), "{bad:?}");
        }
    }

    /// 這一行只能執行 host serve：不能以路徑或貼上的公鑰夾帶別的選項、指令或換行
    #[test]
    fn authorized_lines_cannot_carry_anything_else() {
        let from = ssh::host_key_fingerprint(KEY).unwrap();
        assert_eq!(
            authorized_line("/usr/local/bin/uran", None, KEY).unwrap(),
            format!(r#"restrict,command="/usr/local/bin/uran host serve {from}" {KEY} uran-host"#)
        );
        assert!(
            authorized_line("/opt/uran", Some("/srv/u"), KEY)
                .unwrap()
                .starts_with(r#"restrict,command="URAN_HOME=/srv/u /opt/uran host serve "#)
        );
        for bad in ["uran", "/a b", "/a\"", "/a;b", "/a$b", "/a\nb", "/a`b", "/a'b", "/a\\b"] {
            assert!(authorized_line(bad, None, KEY).is_err(), "{bad:?}");
            assert!(authorized_line("/uran", Some(bad), KEY).is_err(), "{bad:?}");
        }
        assert!(valid_fingerprint(&from));
        for bad in ["", "SHA256:", "SHA256:a b", "MD5:x"] {
            assert!(!valid_fingerprint(bad));
        }
        assert_eq!(parse_public_key(&format!("{KEY} uran-host-vm")).unwrap(), KEY);
        for bad in [
            format!("restrict,pty {KEY}"),
            format!("{KEY} a b"),
            format!("command=\"x\" {KEY}"),
            "ssh-ed25519 AAAA".into(),
            KEY.replace("ssh-ed25519", "ssh-rsa"),
            String::new(),
        ] {
            assert!(parse_public_key(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_protocol_covers_the_op_sources() {
        assert_eq!(protocol().len(), 64);
        assert!(
            crate::assets::SATELLITE_FILES
                .iter()
                .any(|(p, _, _)| p.ends_with("titania/proto/src/wire.rs"))
        );
        assert!(valid_request(&"0a".repeat(16)));
        for bad in ["", "0A", &"0A".repeat(16), &"0a".repeat(17)] {
            assert!(!valid_request(bad));
        }
    }
}

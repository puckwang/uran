//! worker 的對外網路經 manager (`uran host egress`，`docs/hosts.md`「對外網路」)：設定、規則與產生的設定檔。
//! 連線在 [`crate::commands::uplink`]。
//!
//! 白名單以 manager 的為準：worker 以同步來的先擋一次，manager 的 `egress-hosts` 以同一份再判斷。
//! 另外只給某一台的 ([`HostEgress::allow`]) 也只在 manager 改得動。

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::agents::covers;
use crate::config::{Config, gitlab_host};
use crate::error::{Error, Result};
use crate::{agents, assets, registry, ssh};

/// worker 上的 `uplink` 容器
pub const UPLINK_CONTAINER: &str = "uran-uplink";
/// manager 上的 `outlet` 容器
pub const OUTLET_CONTAINER: &str = "uran-outlet";
/// `uplink` 的位址：egress 與 Portia 的上一層 proxy (`runtime/config/uplink-peer.conf`)
pub const UPLINK_IP: &str = "10.231.1.2";
const UPLINK_PROXY: &str = "http://10.231.1.2:3128";
/// 編號的上限 (umbriel 的 `MAX_GUEST`)
pub const MAX_SLOT: u8 = 199;
/// 只給一台的項目數
pub const MAX_ALLOW: usize = 200;

/// `[hosts.<名稱>.egress]`：這台 (manager) 提供對外網路給它
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HostEgress {
    /// `egress-hosts` 與稽核以它分辨是哪一台 ([`guest_ip`])
    pub slot: u8,
    /// 只給這一台的網域、`host:port` (它的 GitLab、SSH 目的地、它的 Agent 申請的)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
}

impl HostEgress {
    pub fn check(&self) -> std::result::Result<(), &'static str> {
        if self.slot > MAX_SLOT {
            return Err("egress.slot must be 0 to 199");
        }
        let ok = |(i, d): (usize, &String)| {
            !self.allow[..i].contains(d) && uran_web_proto::parse_domain(d).is_ok_and(|(canon, _)| canon == *d)
        };
        if self.allow.len() > MAX_ALLOW || !self.allow.iter().enumerate().all(ok) {
            return Err("egress.allow must be domains, host:port or IPv4 addresses, each once (up to 200)");
        }
        Ok(())
    }

    /// 比 `old` 多放行了什麼
    pub fn loosens(&self, old: Option<&Self>) -> bool {
        old.is_none_or(|o| self.allow.iter().any(|d| !o.allow.contains(d)))
    }
}

/// 還沒使用的編號
pub fn next_slot(cfg: &Config) -> Result<u8> {
    (0..=MAX_SLOT)
        .find(|s| !guests(cfg).any(|(_, e)| e.slot == *s))
        .ok_or_else(|| Error::new("too many hosts"))
}

/// 代表那一台的來源位址：只出現在 `egress-hosts` 的規則與稽核，不是真的位址
pub fn guest_ip(slot: u8) -> String {
    format!("10.231.2.{}", u16::from(slot) + 10)
}

/// 這台 (manager) 提供對外網路的主機
pub fn guests(cfg: &Config) -> impl Iterator<Item = (&String, &HostEgress)> {
    cfg.hosts.iter().filter_map(|(n, h)| Some((n, h.egress.as_ref()?)))
}

/// 這台 (worker) 的對外網路經 manager。不再跟著它時一併結束
pub fn on(cfg: &Config) -> bool {
    let a = &cfg.host_access;
    a.uplink && a.enabled && a.follows.is_some()
}

/// uran 固定的白名單檔 (`runtime/config/allowlist-*.txt`)
fn fixed(name: &str) -> Vec<String> {
    let path = format!("config/allowlist-{name}.txt");
    let text = assets::ASSETS.iter().find(|(p, _, _)| *p == path).map(|(_, d, _)| *d);
    String::from_utf8_lossy(text.unwrap_or_default())
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

/// `cfg` 會連出去的全部：各 Environment 的白名單、SSH 金鑰的目的地、套件 registry、啟用的 connector 與套件檢查。
/// manager 以送給 worker 的那一份計算 (不含它自己的 SSH 金鑰與 connector)
pub fn entries(cfg: &Config) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = assets::active_allowlist(cfg).into_iter().collect();
    for name in agents::environment_names(&cfg.environments) {
        let env = agents::environment(&cfg.environments, &name)
            .cloned()
            .unwrap_or_default();
        out.extend(assets::environment_domains(cfg, &env));
        out.extend(ssh::grants(cfg, &name));
        if !env.components.is_empty() {
            out.extend(fixed("components"));
        }
    }
    out.extend(registry::upstream_entries(&cfg.package.upstreams));
    if cfg.sca.enabled {
        out.extend(fixed("cressida"));
    }
    if cfg.github.enabled {
        out.extend(fixed("github"));
    }
    if cfg.gitlab.enabled
        && let Some(h) = gitlab_host(&cfg.gitlab.url)
    {
        // 帶 port：只有一段或內網結尾的名稱 (`gitlab.corp`) 才放行得了
        out.insert(format!("{h}:443"));
    }
    out.retain(|e| renderable(e));
    out
}

/// 可以寫進 Squid 設定的寫法 (手動改出的項目不會變成別的規則)
fn renderable(e: &str) -> bool {
    let (host, _) = uran_web_proto::split_port(e);
    !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-.".contains(&b))
}

/// `list` 已放行 `entry`
fn allowed(list: &BTreeSet<String>, entry: &str) -> bool {
    if list.contains(entry) {
        return true;
    }
    match uran_web_proto::exact_host(entry) {
        // 443 與 80 由網域放行
        Some((host, ports)) => {
            let web = ports.iter().all(|p| [80, 443].contains(p));
            web && list.iter().any(|d| d == host || covers(d, host))
        }
        None => match entry.strip_prefix('.') {
            Some(base) => list.iter().any(|d| d.starts_with('.') && covers(d, base)),
            None => list.iter().any(|d| covers(d, entry)),
        },
    }
}

/// 這台 (worker) 自己允許、但 manager 不會放行的：`theirs` 為送來的設定，`allow` 為 manager 另外給這台的
pub fn outside(cfg: &Config, theirs: &Config, allow: &[String]) -> Vec<String> {
    let mut list = entries(theirs);
    list.extend(allow.iter().cloned());
    entries(cfg).into_iter().filter(|e| !allowed(&list, e)).collect()
}

/// 網域清單檔的內容：已由較寬的項目涵蓋的不列 (Squid 拒絕重疊的)
fn domains(list: &BTreeSet<String>) -> String {
    let own: Vec<&String> = list
        .iter()
        .filter(|d| uran_web_proto::exact_host(d).is_none())
        .collect();
    let wider = |d: &str| {
        own.iter()
            .any(|w| *w != d && w.starts_with('.') && covers(w, d.strip_prefix('.').unwrap_or(d)))
    };
    let mut out = String::from("# 由 uran 依 settings.toml 產生；請勿手動修改\n");
    for d in own.iter().filter(|d| !wider(d)) {
        out.push_str(d);
        out.push('\n');
    }
    out
}

/// 對外網路經 manager 時用的網段：`uran_uplink` 與代表各台的來源
const OWN_NETWORKS: &str = "10.231.1.0/24 10.231.2.0/24";
const SHARED: &str = "_shared.txt";

/// `egress-hosts` 的設定檔
pub struct Files {
    pub access: String,
    pub ports: String,
    /// `config/egress-hosts/` 的白名單 (檔名, 內容)
    pub lists: Vec<(String, String)>,
}

/// 送給 worker 的那一份會連的：不含這台自己的 SSH 金鑰與 connector (`host_follow` 的 `shared`)
pub fn given(cfg: &Config) -> BTreeSet<String> {
    let mut c = cfg.clone();
    c.ssh.clear();
    c.gitlab.enabled = false;
    c.github.enabled = false;
    entries(&c)
}

/// 沒有主機使用時什麼都不放行
pub fn render(cfg: &Config) -> Files {
    let list = given(cfg);
    let all: Vec<_> = guests(cfg).collect();
    let head = "# 由 uran 依 settings.toml 的 hosts 產生；請勿手動修改\n";
    let (mut access, mut ports) = (String::from(head), String::from(head));
    ports.push_str(&format!(
        "acl uran_blocked_dst dst {} {OWN_NETWORKS}\nacl uran_http proto HTTP\n",
        assets::BLOCKED_DESTINATIONS
    ));
    let mut lists = vec![(SHARED.to_string(), domains(&list))];
    let mut grant = |acl: &str, src: &str, file: &str, list: &BTreeSet<String>| {
        access.push_str(&format!(
            "acl {acl} src {src}\nacl {acl}_domains dstdomain -n \"/etc/squid/env/{file}\"\n\
             http_access deny {acl} {acl}_domains uran_blocked_dst\nhttp_access allow {acl} {acl}_domains\n"
        ));
        ports.push_str(&format!("acl {acl}_src src {src}\n"));
        for (i, e) in list.iter().enumerate() {
            let Some((host, p)) = uran_web_proto::exact_host(e) else {
                continue;
            };
            let p = p.iter().map(u16::to_string).collect::<Vec<_>>().join(" ");
            ports.push_str(&format!(
                "# grant {acl} {e}\nacl {acl}_{i}_port port {p}\nacl {acl}_{i}_host dstdomain -n {host}\n"
            ));
            for kind in ["CONNECT", "uran_http"] {
                let cond = format!("{kind} {acl}_src {acl}_{i}_port {acl}_{i}_host");
                ports.push_str(&format!(
                    "http_access deny {cond} uran_blocked_dst\nhttp_access allow {cond}\n"
                ));
            }
        }
    };
    if !all.is_empty() {
        let src: Vec<String> = all.iter().map(|(_, e)| format!("{}/32", guest_ip(e.slot))).collect();
        grant("uran_hosts", &src.join(" "), SHARED, &list);
    }
    for (_, e) in &all {
        let own: BTreeSet<String> = e.allow.iter().filter(|x| renderable(x)).cloned().collect();
        let file = format!("host-{}.txt", e.slot);
        grant(
            &format!("uran_host_{}", e.slot),
            &format!("{}/32", guest_ip(e.slot)),
            &file,
            &own,
        );
        lists.push((file, domains(&own)));
    }
    Files { access, ports, lists }
}

/// 會連外的服務，除了 Portia：都是 Ariel
const EGRESSES: [&str; 6] = [
    "egress",
    "egress-oberon",
    "egress-github",
    "egress-github-fetch",
    "egress-cressida",
    "egress-components",
];

/// worker 模式的 compose 覆寫 (`services:` 之下，與 `networks:`)：對外的網路換成沒有路由的，裡面只有 `uplink` 接得出去。
/// 網路換了名稱：compose 不會改掉已建立的網路
pub fn compose(cfg: &Config) -> Option<(String, String)> {
    if !on(cfg) {
        return None;
    }
    let mut services: String = EGRESSES
        .iter()
        .map(|s| format!("  {s}:\n    volumes:\n      - ./config/uplink-peer.conf:/etc/squid/extra.conf:ro\n"))
        .collect();
    services.push_str(&format!(
        "  portia:\n    environment:\n      HTTP_PROXY: {UPLINK_PROXY}\n      HTTPS_PROXY: {UPLINK_PROXY}\n  \
         uplink:\n    networks:\n      outbound:\n        ipv4_address: {UPLINK_IP}\n"
    ));
    let networks = "networks:\n  outbound:\n    name: uran_uplink\n    internal: true\n    ipam:\n      config:\n        \
                    - subnet: 10.231.1.0/24\n          ip_range: 10.231.1.128/25\n";
    Some((services, networks.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hosts::Host;

    fn host(egress: Option<HostEgress>) -> Host {
        Host {
            destination: "me@vm:22".into(),
            host_key: String::new(),
            directs: Vec::new(),
            servers: Vec::new(),
            memory: Default::default(),
            egress,
        }
    }

    fn guest(slot: u8, allow: &[&str]) -> Option<HostEgress> {
        Some(HostEgress {
            slot,
            allow: allow.iter().map(|s| s.to_string()).collect(),
        })
    }

    fn manager(network: &[&str]) -> Config {
        let mut c = Config {
            network: Some(network.iter().map(|s| s.to_string()).collect()),
            ..Default::default()
        };
        c.hosts.insert("vm".into(), host(guest(0, &[])));
        c
    }

    /// `moons/ariel/tests/bypass.sh` 以真的 Squid 驗證這裡產生的檔案，兩邊要相同
    #[test]
    fn the_smoke_test_uses_the_rendered_files() {
        let mut c = manager(&[
            "allowed.test",
            "loop.test",
            "loop.test:8080",
            "web.test:8080",
            ".wild.test",
        ]);
        c.sca.enabled = false;
        c.hosts
            .insert("vm".into(), host(guest(0, &["only.test", "ssh.test:22"])));
        c.hosts.insert("other".into(), host(guest(1, &[])));
        c.hosts.insert("off".into(), host(None));
        let f = render(&c);
        let mut files = vec![("access.conf".to_string(), f.access), ("ports.conf".into(), f.ports)];
        files.extend(f.lists);
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../moons/ariel/tests/hosts");
        for (name, text) in files {
            let path = dir.join(&name);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text, "{name}");
        }
    }

    /// 每一條放行前都先擋下不能到的位址，而且限定來源；沒有主機時什麼都不放行
    #[test]
    fn every_allow_is_bound_to_a_host_and_checked() {
        let mut c = manager(&["a.example.com", "10.1.2.3", "git.example.com:22"]);
        c.hosts
            .insert("b".into(), host(guest(7, &["b.example.com", "b.example.com:8443"])));
        let f = render(&c);
        let all = f.access + &f.ports;
        let lines: Vec<&str> = all.lines().collect();
        let allows: Vec<usize> = (0..lines.len())
            .filter(|i| lines[*i].starts_with("http_access allow"))
            .collect();
        assert!(allows.len() > 5);
        for i in allows {
            let cond = lines[i].strip_prefix("http_access allow ").unwrap();
            assert_eq!(lines[i - 1], format!("http_access deny {cond} uran_blocked_dst"));
            assert!(cond.contains("uran_host"), "{cond}");
        }
        assert!(all.contains("src 10.231.2.17/32") && !all.contains("src 0.0.0.0"));
        assert!(lines.contains(&"acl uran_hosts src 10.231.2.17/32 10.231.2.10/32"));
        let none = render(&Config::default());
        assert!(!(none.access + &none.ports).contains("http_access allow"));
    }

    /// 手動寫進設定檔的內容不會變成別的規則，也不會讓 Squid 起不來
    #[test]
    fn entries_cannot_add_rules() {
        for bad in [
            "a.example.com\nhttp_access allow all",
            "a.example.com\r",
            "a b",
            "\"/etc/passwd\"",
            "*.example.com",
            "",
            "A.example.com",
            "a.example.com # x",
        ] {
            assert!(!renderable(bad), "{bad:?}");
            assert!(guest(0, &[bad]).unwrap().check().is_err(), "{bad:?}");
            let mut c = manager(&["ok.example.com", bad]);
            c.hosts.insert("vm".into(), host(guest(0, &[bad])));
            let f = render(&c);
            let text = f.access + &f.ports + &f.lists.iter().map(|l| l.1.clone()).collect::<String>();
            assert!(
                !text.contains("allow all") && !text.contains('\r') && !text.contains("passwd"),
                "{bad:?}"
            );
            assert!(text.contains("ok.example.com"));
        }
        assert!(guest(200, &[]).unwrap().check().is_err());
        assert!(guest(0, &["a.example.com", "a.example.com"]).unwrap().check().is_err());
        assert!(guest(199, &["a.example.com", "10.0.0.1:22"]).unwrap().check().is_ok());
    }

    /// 重疊的只留較寬的 (Squid 拒絕同一個 ACL 有重疊的網域)
    #[test]
    fn overlapping_domains_are_written_once() {
        let set = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
        let list = |l: &[&str]| domains(&set(l)).lines().skip(1).map(str::to_string).collect::<Vec<_>>();
        assert_eq!(
            list(&[".example.com", "example.com", "a.example.com", ".b.example.com"]),
            [".example.com"]
        );
        assert_eq!(
            list(&["notexample.com", ".example.com"]),
            [".example.com", "notexample.com"]
        );
        assert_eq!(list(&["example.com", "a.example.com:22"]), ["example.com"]);
    }

    /// worker 看得到自己有哪些 manager 不會放行：它的 connector、SSH 與它的使用者核准的
    #[test]
    fn a_worker_reports_what_the_manager_does_not_allow() {
        let theirs = manager(&["a.example.com", ".wide.example.com"]);
        let mut c = theirs.clone();
        c.hosts.clear();
        assert_eq!(outside(&c, &theirs, &[]), Vec::<String>::new());
        c.gitlab.enabled = true;
        c.gitlab.url = "https://gitlab.corp.example".into();
        c.network.as_mut().unwrap().extend(
            [
                "x.wide.example.com",
                "new.example.com",
                "a.example.com:443",
                "a.example.com:22",
            ]
            .map(String::from),
        );
        assert_eq!(
            outside(&c, &theirs, &[]),
            ["a.example.com:22", "gitlab.corp.example:443", "new.example.com"]
        );
        let allow = [
            "gitlab.corp.example:443".to_string(),
            "a.example.com:22".into(),
            "new.example.com".into(),
        ];
        assert_eq!(outside(&c, &theirs, &allow), Vec::<String>::new());
        // manager 自己的 SSH 目的地與 GitLab 不給 worker
        let mut m = theirs.clone();
        m.gitlab = c.gitlab.clone();
        let gitlab = |s: &BTreeSet<String>| s.iter().any(|x| x.starts_with("gitlab."));
        assert!(!gitlab(&given(&m)) && gitlab(&entries(&m)));
        // 內部名稱也按得了「允許」
        m.gitlab.url = "https://gitlab.corp".into();
        assert!(entries(&m).contains("gitlab.corp:443") && guest(0, &["gitlab.corp:443"]).unwrap().check().is_ok());
    }

    /// 只有設定跟著另一台時才算；不再跟著就結束
    #[test]
    fn only_a_follower_goes_out_through_the_manager() {
        let mut c = Config::default();
        c.host_access.uplink = true;
        assert!(!on(&c) && compose(&c).is_none());
        c.host_access.follows = Some("SHA256:x".into());
        assert!(!on(&c));
        c.host_access.enabled = true;
        assert!(on(&c));
        let (services, networks) = compose(&c).unwrap();
        assert!(networks.contains("internal: true") && networks.contains("name: uran_uplink"));
        for s in EGRESSES {
            assert!(
                services.contains(&format!("  {s}:\n    volumes:\n      - ./config/uplink-peer.conf")),
                "{s}"
            );
        }
        assert!(services.contains("HTTPS_PROXY: http://10.231.1.2:3128"));
    }

    /// 每個接 outbound 的 egress 都交給 `uplink`：漏掉的會沒有出口 (網路是 internal)，但也要能用
    #[test]
    fn no_service_with_a_way_out_is_forgotten() {
        let text = assets::ASSETS.iter().find(|(p, _, _)| *p == "compose.yml").unwrap().1;
        let text = String::from_utf8_lossy(text);
        let body = &text[text.find("\nservices:").unwrap()..text.find("\nnetworks:").unwrap()];
        let mut name = String::new();
        let mut out = BTreeSet::new();
        for l in body.lines() {
            if let Some(n) = l.strip_prefix("  ").filter(|l| !l.starts_with([' ', '#'])) {
                name = n.trim_end_matches(':').to_string();
            }
            if l.starts_with("    networks:") && l.contains("outbound") || l.trim().starts_with("outbound:") {
                out.insert(name.clone());
            }
        }
        // egress-hosts：worker 不會再提供給別台；uplink 本身就是出口
        let known: BTreeSet<String> = EGRESSES
            .iter()
            .copied()
            .chain(["portia", "uplink", "egress-hosts"])
            .map(String::from)
            .collect();
        assert_eq!(out, known);
    }

    #[test]
    fn slots_are_reused_and_unique() {
        let mut c = manager(&[]);
        assert_eq!(next_slot(&c).unwrap(), 1);
        c.hosts.insert("b".into(), host(guest(1, &[])));
        c.hosts.remove("vm");
        assert_eq!(next_slot(&c).unwrap(), 0);
        assert_eq!(
            (guest_ip(0), guest_ip(MAX_SLOT)),
            ("10.231.2.10".into(), "10.231.2.209".into())
        );
    }
}

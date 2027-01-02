//! 內嵌在 binary 的資源 (compose、預設設定、agent Containerfile、衛星原始碼)，
//! 每次執行時寫到 `~/.uran/build`：安全基準檔一律以 binary 的版本為準，使用者改不到。
//! 使用者的增量 (白名單、套件) 存在 `settings.toml`，在這裡合成 `allowlist.txt` 與 `portia.toml`。

use std::path::Path;

use sha2::{Digest, Sha256};

use crate::cli::Ecosystem;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::{home, registry};

/// (相對路徑, 內容, 是否可執行)
pub type Asset = (&'static str, &'static [u8], bool);

macro_rules! asset {
    ($path:literal) => {
        ($path, include_bytes!(concat!("../../runtime/", $path)) as &[u8], false)
    };
    ($path:literal, exec) => {
        ($path, include_bytes!(concat!("../../runtime/", $path)) as &[u8], true)
    };
}

/// 所有內嵌資源；`tests` 會比對 repo 中的檔案，避免漏列。
pub const ASSETS: &[Asset] = &[
    asset!("compose.yml"),
    asset!("compose.podman.yml"),
    asset!("agent/Containerfile"),
    asset!("agent/bin/claude", exec),
    asset!("agent/check-apt-packages.sh", exec),
    asset!("agent/check-versions.sh", exec),
    asset!("agent/install-claude-native.sh", exec),
    asset!("agent/entrypoint.sh", exec),
    asset!("agent/git-remote-uran.sh", exec),
    asset!("agent/uran-bg.sh", exec),
    asset!("agent/uran-browser.sh", exec),
    asset!("agent/chromium-view.sh", exec),
    asset!("agent/browser-view.cjs"),
    asset!("agent/uran-map.sh", exec),
    asset!("agent/uran-connect.py", exec),
    asset!("agent/vm-files.py", exec),
    asset!("agent/ssh_config"),
    asset!("agent/nuget.config"),
    asset!("agent/check-lsp.sh", exec),
    asset!("agent/install-code-tools.sh", exec),
    asset!("agent/lsp/typescript/.claude-plugin/plugin.json"),
    asset!("agent/lsp/python/.claude-plugin/plugin.json"),
    asset!("agent/lsp/csharp/.claude-plugin/plugin.json"),
    asset!("agent/lsp/csharp/roslyn-lsp.cjs"),
    asset!("agent/sinks/sgconfig.yml"),
    asset!("agent/sinks/rules/tsx.yml"),
    asset!("agent/sinks/rules/python.yml"),
    asset!("agent/sinks/rules/csharp.yml"),
    asset!("agent/sinks/rules/rust.yml"),
    asset!("agent/sinks/rules/files.yml"),
    asset!("agent/sinks/text/powershell.txt"),
    asset!("agent/sinks/text/groovy.txt"),
    asset!("agent/sinks/text/razor.txt"),
    asset!("agent/sinks/text/exfil.txt"),
    asset!("agent/sinks/exfil.awk"),
    asset!("agent/sinks/exfil.jq"),
    asset!("agent/sinks/known-libraries.txt"),
    asset!("agent/sinks/uran-sinks", exec),
    asset!("agent/env/shim", exec),
    asset!("agent/env/env-store.sh", exec),
    asset!("agent/env/env-tags.sh", exec),
    asset!("config/allowlist-github.txt"),
    asset!("config/allowlist-github-fetch.txt"),
    asset!("config/allowlist-components.txt"),
    asset!("config/allowlist-cressida.txt"),
    asset!("config/uplink-peer.conf"),
    asset!("config/egress-hosts.conf"),
    asset!("config/hooks/report"),
    asset!("config/hooks/inbox"),
    asset!("config/hooks/lessons"),
    asset!("config/hooks/decoy-watch.py"),
    asset!("config/hooks/bash-rules.py"),
    asset!("config/hooks/package-denied.py"),
    asset!("config/hooks/mask-secrets.py"),
    asset!("config/hooks/scan-tools.py"),
    asset!("config/hooks/mask-shell"),
    asset!("config/hooks/read-gate"),
    asset!("config/hooks/statusline"),
    asset!("config/hooks/audit"),
    asset!("config/empty.md"),
    asset!("config/empty/.gitkeep"),
    asset!("config/managed-mcp.json"),
    asset!("config/managed-settings.json"),
    asset!("db/init/10-agent.sh", exec),
    asset!("skills/uran/SKILL.md"),
    asset!("skills/uran/references/settings.md"),
    asset!("skills/uran/references/guide.md"),
    asset!("skills/uran/references/troubleshoot.md"),
    asset!("skills/uran/references/report.md"),
    asset!("skills/uran/references/improve.md"),
    asset!("workspace/CLAUDE.md"),
];

// 衛星名稱 (`SATELLITES`) 與原始碼 (`SATELLITE_FILES`)：由 `build.rs` 依白名單產生
include!(concat!(env!("OUT_DIR"), "/satellites.rs"));

pub const SATELLITE_DIR: &str = "moons";

/// 預設白名單與 Portia 範本 (由設定合成，不直接寫出)。
const DEFAULT_ALLOWLIST: &str = include_str!("../../runtime/config/allowlist.txt");
const PORTIA_TEMPLATE: &str = include_str!("../../runtime/config/portia.toml");

/// 全域白名單 (`uran network`)：egress 的目錄掛載 (`config/egress/`) 之下，換檔後熱載看得到 (單檔 bind mount 看不到 rename 後的新檔)。
/// 檔名以 `_` 開頭，不會與 Environment 的白名單 (`<名稱>.txt`，名稱以小寫字母開頭) 同名
pub const ALLOWLIST: &str = "config/egress/_global.txt";
/// 舊版的全域白名單 (單檔掛載)：寫出 `build/` 時移除
const OLD_ALLOWLIST: &str = "config/allowlist.txt";
/// agent 的 managed-settings：內嵌的版本再依設定調整可設定的 git 規則 ([`render_managed_settings`])
pub const MANAGED_SETTINGS: &str = "config/managed-settings.json";
/// uran 自己的 MCP server (miranda)：每個 Environment 的 [`environment_mcp`] 以它為底
pub const MANAGED_MCP: &str = "config/managed-mcp.json";
const MANAGED_MCP_NAME: &str = "managed-mcp.json";
/// 給 agent 的共用規則 (managed memory)，掛在 `/etc/claude-code/CLAUDE.md`
pub const MANAGED_MEMORY: &str = "workspace/CLAUDE.md";
/// `agent.project_maps` 開著時才有的句子，在共用規則中以這兩個記號包住
const MAPS: [&str; 2] = ["<!-- maps -->", "<!-- /maps -->"];

/// 依設定的共用規則 ([`MANAGED_MEMORY`])
pub fn managed_memory(cfg: &Config) -> String {
    let text = include_str!("../../runtime/workspace/CLAUDE.md");
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once(MAPS[0]) {
        let (inside, after) = after.split_once(MAPS[1]).unwrap_or((after, ""));
        out.push_str(before);
        if cfg.agent.project_maps {
            out.push_str(inside);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

pub const MANAGED_TEMPLATE: &str = include_str!("../../runtime/config/managed-settings.json");

/// 可設定的規則 (內嵌的 managed-settings 中預設為 deny)：force push 依 `gitlab.force_push`，
/// 丟棄未提交變更依 `agent.git_discard`。其他 git 規則 (remote、credential、`git config`、hooks、刪除分支等) 固定禁止
pub const FORCE_PUSH_RULES: [&str; 5] = [
    "Bash(git push *--force*)",
    "Bash(git push -f *)",
    "Bash(git push * -f *)",
    "Bash(git push * -f)",
    "Bash(git push * +*)",
];
pub const DISCARD_RULES: [&str; 2] = ["Bash(git reset --hard*)", "Bash(git clean -fd*)"];

/// managed-settings：可設定的規則依政策放到 deny、ask 或移除 (`allow`)；其餘與內嵌的相同。
/// 稽核改由 hook 送出 (`agent.audit_source = "hook"`)：移除 OTel 的變數 (組織的設定蓋掉它們時，uran 的也不再設)，
/// 加上 [`AUDIT_HOOK`] (掛的事件見 [`AUDIT_HOOK_EVENTS`])。其他 hook 不變
fn use_audit_hook(v: &mut serde_json::Value) -> Option<()> {
    let root = v.as_object_mut()?;
    if let Some(env) = root.get_mut("env") {
        let env = env.as_object_mut()?;
        env.retain(|k, _| !(k.starts_with("OTEL_") || k == "CLAUDE_CODE_ENABLE_TELEMETRY"));
        if env.is_empty() {
            root.remove("env");
        }
    }
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()?;
    for (event, matcher) in AUDIT_HOOK_EVENTS {
        let mut group = serde_json::json!({"hooks": [{"type": "command", "command": AUDIT_HOOK, "timeout": 5}]});
        if let Some(m) = matcher {
            group["matcher"] = serde_json::Value::from(m);
        }
        hooks
            .entry(event)
            .or_insert_with(|| serde_json::json!([]))
            .as_array_mut()?
            .push(group);
    }
    Some(())
}

/// 稽核的 hook (`runtime/config/hooks/audit`) 與它掛的事件 (matcher)：tool 的結果 (成功、失敗)、使用者的 prompt、
/// auto mode 拒絕的 tool；被 deny 規則或使用者拒絕的 tool 由 PreToolUse 記下的待決呼叫，在 PostToolBatch、
/// UserPromptSubmit、SessionEnd 推得
pub const AUDIT_HOOK: &str = "sh /opt/uran/hooks/audit";
/// 大檔 Read 的關卡 (`runtime/config/hooks/read-gate`；PreToolUse、matcher `Read`，只會拒絕)
pub const READ_GATE_HOOK: &str = "sh /opt/uran/hooks/read-gate";
/// Bash 規則的指令解析 (`runtime/config/hooks/bash-rules.py`)：拆開包裝指令後再比對 deny、ask 規則，只回 deny 或 ask
pub const BASH_RULES_HOOK: &str = "/usr/bin/python3 -I /opt/uran/hooks/bash-rules.py";
const AUDIT_HOOK_EVENTS: [(&str, Option<&str>); 7] = [
    ("PreToolUse", Some("*")),
    ("PostToolUse", Some("*")),
    ("PostToolUseFailure", Some("*")),
    ("UserPromptSubmit", None),
    ("PermissionDenied", Some("*")),
    ("PostToolBatch", None),
    ("SessionEnd", None),
];

pub fn render_managed_settings(cfg: &Config) -> Result<String> {
    let bad = || Error::new("embedded managed-settings.json: unexpected format");
    let mut v: serde_json::Value = serde_json::from_str(MANAGED_TEMPLATE).map_err(|_| bad())?;
    let perms = v
        .get_mut("permissions")
        .and_then(|p| p.as_object_mut())
        .ok_or_else(bad)?;
    let take = |perms: &mut serde_json::Map<String, serde_json::Value>, key: &str| -> Result<Vec<serde_json::Value>> {
        Ok(perms
            .get(key)
            .map(|l| l.as_array().cloned().ok_or_else(bad))
            .transpose()?
            .unwrap_or_default())
    };
    let mut deny = take(perms, "deny")?;
    let mut ask = take(perms, "ask")?;
    // 權限模式 (`permissions.rules`，預設依風險分類，見 crate::permits)：deny、ask 或移除 (notify、silent 直接執行)
    let place = |r: &serde_json::Value, embedded: crate::permits::Mode| -> crate::permits::Mode {
        // force push、丟棄變更的規則由下面依各自的設定放置
        match r.as_str() {
            Some(s) if !FORCE_PUSH_RULES.contains(&s) && !DISCARD_RULES.contains(&s) => {
                crate::permits::rule_mode(cfg, s, embedded)
            }
            _ => embedded,
        }
    };
    let (mut d2, mut a2) = (Vec::new(), Vec::new());
    for (list, embedded) in [(&deny, crate::permits::Mode::Deny), (&ask, crate::permits::Mode::Ask)] {
        for r in list {
            match place(r, embedded) {
                crate::permits::Mode::Deny => d2.push(r.clone()),
                crate::permits::Mode::Ask => a2.push(r.clone()),
                _ => {}
            }
        }
    }
    (deny, ask) = (d2, a2);
    for (rules, policy) in [
        (&FORCE_PUSH_RULES[..], cfg.gitlab.force_push.as_str()),
        (&DISCARD_RULES[..], cfg.agent.git_discard.as_str()),
    ] {
        // 內嵌的必須都在 deny (測試確認)；不在時 fail closed：照樣放回 deny
        deny.retain(|r| !rules.iter().any(|x| r.as_str() == Some(x)));
        let target = match policy {
            "allow" => None,
            "ask" => Some(&mut ask),
            _ => Some(&mut deny),
        };
        if let Some(t) = target {
            t.extend(rules.iter().map(|r| serde_json::Value::String((*r).to_string())));
        }
    }
    perms.insert("deny".into(), serde_json::Value::Array(deny));
    perms.insert("ask".into(), serde_json::Value::Array(ask));
    if cfg.agent.audit_source == "hook" {
        use_audit_hook(&mut v).ok_or_else(bad)?;
    }
    let mut out = serde_json::to_string_pretty(&v).map_err(|_| bad())?;
    out.push('\n');
    Ok(out)
}
/// oberon 專用 egress 的白名單：只有 `gitlab.url` 的 host (未啟用時為空，全部拒絕)
pub const ALLOWLIST_OBERON: &str = "config/allowlist-oberon.txt";
pub const PORTIA: &str = "config/portia.toml";
/// 私有 registry 的憑證與 CA：`build/` 之下的目錄，以及它在 portia 容器內的掛載點 (`runtime/compose.yml`)
pub const REGISTRY_DIR: &str = "config/registry";
const REGISTRY_MOUNT: &str = "/etc/portia/registry";
/// CA 檔名的後綴 (上游名稱不含 `.`，不會與憑證檔同名)
const CA_SUFFIX: &str = ".ca.pem";

/// 預設的 egress 白名單 (註解與空行以外的每一行)。
pub fn default_allowlist() -> Vec<String> {
    DEFAULT_ALLOWLIST
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

pub fn effective_allowlist(cfg: &Config) -> Vec<String> {
    cfg.network.clone().unwrap_or_else(default_allowlist)
}

/// 生效中的全域白名單：[`effective_allowlist`] 去掉暫停的 (`network_paused`，以清單上的原樣比對)
pub fn active_allowlist(cfg: &Config) -> Vec<String> {
    let mut list = effective_allowlist(cfg);
    list.retain(|d| !cfg.network_paused.contains(d));
    list
}

/// 生效中的全域套件白名單：去掉暫停的 (`package.<eco>_paused`，以清單上的原樣比對)
pub fn active_packages(cfg: &Config, eco: uran_web_proto::Ecosystem) -> Vec<String> {
    use uran_web_proto::Ecosystem::{Npm, Nuget, Pypi};
    let p = &cfg.package;
    let (list, paused) = match eco {
        Npm => (&p.npm, &p.npm_paused),
        Nuget => (&p.nuget, &p.nuget_paused),
        Pypi => (&p.pypi, &p.pypi_paused),
    };
    list.iter().filter(|n| !paused.contains(n)).cloned().collect()
}

pub fn render_allowlist(cfg: &Config) -> String {
    let mut out = String::from("# 由 uran 依 settings.toml 產生 (uran network)；請勿手動修改\n");
    push_domains(&mut out, active_allowlist(cfg));
    out
}

/// 白名單中的網域 (80、443)；`host:port` 與 IP 在 [`EGRESS_PORTS`]
fn push_domains(out: &mut String, list: Vec<String>) {
    for d in list.iter().filter(|d| uran_web_proto::exact_host(d).is_none()) {
        out.push_str(d);
        out.push('\n');
    }
}

pub fn render_allowlist_oberon(cfg: &Config) -> String {
    let mut out = String::from("# 由 uran 依 gitlab.url 產生 (uran config set gitlab.url)；請勿手動修改\n");
    if cfg.gitlab.enabled
        && let Some(host) = crate::config::gitlab_host(&cfg.gitlab.url)
    {
        out.push_str(host);
        out.push('\n');
    }
    out
}

/// egress 的放行規則 (`config/access.conf`，掛到 `/etc/squid/access.conf`) 與各 Environment 的網域白名單
/// (`config/egress/<名稱>.txt`，掛到 `/etc/squid/env/`)：來源 IP 對應 Environment；動態位址 (編輯容器等) 用全域白名單
/// (`config/egress/_global.txt`)。白名單只在 `config/egress/` (目錄掛載)：網域改變時 egress 熱載即可
pub const EGRESS_ACCESS: &str = "config/access.conf";
pub const EGRESS_ENV_DIR: &str = "config/egress";
/// `host:port` 與 IP 的放行規則 (掛到 `/etc/squid/env/ports.conf`，`squid.conf` 在 80、443 的限制之前引入)
pub const EGRESS_PORTS: &str = "config/egress/ports.conf";
/// 目的地解析到這些位址時拒絕 (只用於 `host:port` 與 IP)：本機、link-local 與雲端 metadata、multicast 以上、agents 網段
pub const BLOCKED_DESTINATIONS: &str = "0.0.0.0/8 127.0.0.0/8 169.254.0.0/16 100.100.100.200/32 224.0.0.0/3 10.231.0.0/24 \
     ::/127 fe80::/10 ff00::/8 fd00:ec2::254/128";
/// `access.conf` 中撤銷 `host:port` 的次數：改變時 egress 重建，切斷既有的連線 (熱載不會切斷)
const REVISION: &str = "# ports-revision ";

/// `ports.conf` 的一筆放行
#[derive(Debug, PartialEq)]
struct PortGrant {
    src: String,
    /// `host:port`，或只寫 IPv4 (80、443)
    entry: String,
    /// 也收一般 HTTP 請求；只由 SSH 金鑰放行的只收 CONNECT
    http: bool,
}

/// 每個 Environment 的固定 IP 與動態位址可連的 `host:port` 與 IP
fn port_grants(cfg: &Config) -> Vec<PortGrant> {
    let mut out: Vec<PortGrant> = Vec::new();
    let mut add = |src: &str, list: Vec<String>, http: bool| {
        for d in list {
            // 只放行現在的規則允許的寫法 (手動改出的項目不會變成 Squid 的設定)
            let ok = uran_web_proto::exact_host(&d).is_some()
                && uran_web_proto::parse_domain(&d).is_ok_and(|(canon, _)| canon == d);
            if ok && !out.iter().any(|g| g.src == src && g.entry == d) {
                out.push(PortGrant {
                    src: src.to_string(),
                    entry: d,
                    http,
                });
            }
        }
    };
    for name in crate::agents::environment_names(&cfg.environments) {
        let env = crate::agents::environment(&cfg.environments, &name)
            .cloned()
            .unwrap_or_default();
        let ip = crate::agents::ip_of(&cfg.environments, &name).unwrap_or_default();
        let src = format!("{ip}/32");
        add(&src, environment_domains(cfg, &env), true);
        // SSH 金鑰的目的地一併放行 (在白名單之後：已由白名單放行的照白名單)
        add(&src, crate::ssh::grants(cfg, &name), false);
    }
    add(crate::agents::AGENT_DYNAMIC, active_allowlist(cfg), true);
    out
}

/// `host:port` 與 IP 的放行規則：來源、port、主機都符合才放行，只限 CONNECT 與 `http://` (Squid 不代為連 `ftp://`、
/// `https://`)。三者都符合後才查目的地的位址 (`dst` 會觸發 DNS：放在前面的話，任意名稱都能經 DNS 帶出資料)
pub fn render_egress_ports(cfg: &Config) -> String {
    let grants = port_grants(cfg);
    let mut out = String::from("# 由 uran 依 settings.toml 的白名單產生 (host:port 與 IP)；請勿手動修改\n");
    if grants.is_empty() {
        return out;
    }
    out.push_str(&format!(
        "acl uran_blocked_dst dst {BLOCKED_DESTINATIONS}\nacl uran_http proto HTTP\n"
    ));
    for (i, PortGrant { src, entry, http }) in grants.iter().enumerate() {
        let Some((host, ports)) = uran_web_proto::exact_host(entry) else {
            continue;
        };
        let ports = ports.iter().map(u16::to_string).collect::<Vec<_>>().join(" ");
        out.push_str(&format!(
            "# grant {src} {entry}\nacl uran_port_{i}_src src {src}\nacl uran_port_{i}_port port {ports}\n\
             acl uran_port_{i}_host dstdomain -n {host}\n"
        ));
        // 另記一行：之後只剩 CONNECT (SSH 金鑰) 時也算撤銷，切斷進行中的 HTTP
        if *http {
            out.push_str(&format!("# grant {src} {entry} http\n"));
        }
        for kind in ["CONNECT", "uran_http"].iter().take(if *http { 2 } else { 1 }) {
            let cond = format!("{kind} uran_port_{i}_src uran_port_{i}_port uran_port_{i}_host");
            out.push_str(&format!(
                "http_access deny {cond} uran_blocked_dst\nhttp_access allow {cond}\n"
            ));
        }
    }
    // 每把 SSH 金鑰各一行：移除其中一把時，目的地仍由別的項目放行也要重建 egress，切斷它登入的連線
    for env in crate::agents::environment_names(&cfg.environments) {
        let ip = crate::agents::ip_of(&cfg.environments, &env).unwrap_or_default();
        for (name, k) in crate::ssh::keys_of(cfg, &env) {
            out.push_str(&format!("# grant {ip}/32 ssh {name} {}\n", k.destinations.join(" ")));
        }
    }
    out
}

/// 寫入 `access.conf`：比上次少了任何 `host:port` 或 IP 時 revision 加一 (先於 `ports.conf` 寫入，中斷時下次仍會加)
fn write_egress_access(build: &Path, cfg: &Config) -> Result<()> {
    let (access, ports) = (render_access_conf(cfg), render_egress_ports(cfg));
    write_access(build, (EGRESS_ACCESS, access), (EGRESS_PORTS, &ports))
}

/// `access`、`ports`：(檔案, 內容)；只寫 `access`
fn write_access(build: &Path, access: (&str, String), ports: (&str, &str)) -> Result<()> {
    let read = |rel: &str| std::fs::read_to_string(build.join(rel)).unwrap_or_default();
    let (path, mut text) = access;
    let mut revision: u64 = read(path)
        .lines()
        .find_map(|l| l.strip_prefix(REVISION)?.parse().ok())
        .unwrap_or(0);
    let kept: Vec<&str> = ports.1.lines().filter(|l| l.starts_with("# grant ")).collect();
    let old = read(ports.0);
    if old.lines().any(|l| l.starts_with("# grant ") && !kept.contains(&l)) {
        revision += 1;
    }
    if revision > 0 {
        text.push_str(&format!("{REVISION}{revision}\n"));
    }
    write_file(build, path, text.as_bytes(), false)
}

/// 其他主機的對外網路 (`egress-hosts`，[`crate::uplink`])：同 [`EGRESS_ACCESS`]、[`EGRESS_ENV_DIR`]
pub const HOSTS_ACCESS: &str = "config/access-hosts.conf";
pub const HOSTS_ENV_DIR: &str = "config/egress-hosts";

fn write_egress_hosts(build: &Path, cfg: &Config) -> Result<()> {
    let f = crate::uplink::render(cfg);
    let dir = home::create_dirs_nofollow(build, Path::new(HOSTS_ENV_DIR))?;
    let ports = format!("{HOSTS_ENV_DIR}/ports.conf");
    write_access(build, (HOSTS_ACCESS, f.access), (&ports, &f.ports))?;
    for (name, text) in &f.lists {
        write_file(build, &format!("{HOSTS_ENV_DIR}/{name}"), text.as_bytes(), false)?;
    }
    write_file(build, &ports, f.ports.as_bytes(), false)?;
    for entry in std::fs::read_dir(&dir).map_err(|e| Error::io(dir.display(), e))? {
        let name = entry.map_err(|e| Error::io(dir.display(), e))?.file_name();
        if name != "ports.conf" && !f.lists.iter().any(|(n, _)| name == n.as_str()) {
            remove_config(build, &Path::new(HOSTS_ENV_DIR).join(name))?;
        }
    }
    Ok(())
}

pub fn render_access_conf(cfg: &Config) -> String {
    let mut out = String::from("# 由 uran 依 settings.toml 的 environments 產生；請勿手動修改\n");
    for (i, name) in crate::agents::environment_names(&cfg.environments).iter().enumerate() {
        let ip = crate::agents::ip_of(&cfg.environments, name).unwrap_or_default();
        out.push_str(&format!(
            "acl uran_env_{i} src {ip}/32\nacl uran_env_{i}_domains dstdomain -n \"/etc/squid/env/{name}.txt\"\nhttp_access allow uran_env_{i} uran_env_{i}_domains\n",
        ));
    }
    out.push_str(&format!(
        "acl uran_dynamic src {}\nacl uran_dynamic_domains dstdomain -n \"/etc/squid/env/_global.txt\"\nhttp_access allow uran_dynamic uran_dynamic_domains\n",
        crate::agents::AGENT_DYNAMIC
    ));
    out
}

/// Environment 實際的網域白名單 (一律含 Claude Code 的網域)
pub fn environment_domains(cfg: &Config, env: &crate::agents::EnvironmentConfig) -> Vec<String> {
    env.effective_domains(&active_allowlist(cfg))
}

/// 這個 Environment 的容器內指到 Portia 的 npm registry 主機。網域白名單 (含 MCP Server) 放行的主機照舊直接連線：
/// 同一個主機可能另有 git 或 API，指到 Portia 就連不到了
pub fn portia_hosts(cfg: &Config, name: &str) -> Vec<String> {
    let allowed = match crate::agents::environment(&cfg.environments, name) {
        Some(env) => environment_domains(cfg, env),
        None => active_allowlist(cfg),
    };
    let mut hosts = registry::host_names(&cfg.package.upstreams);
    hosts.retain(|h| {
        let allows = |d: &String| crate::agents::covers(uran_web_proto::split_port(d).0, h);
        !allowed.iter().any(allows)
    });
    hosts
}

/// Environment 實際的套件白名單
pub fn environment_packages(
    cfg: &Config,
    env: &crate::agents::EnvironmentConfig,
    eco: uran_web_proto::Ecosystem,
) -> Vec<String> {
    let own = env
        .packages()
        .into_iter()
        .find(|(e, _)| *e == eco)
        .map(|(_, l)| l.clone())
        .unwrap_or_default();
    env.packages_mode.merge(&active_packages(cfg, eco), &own)
}

/// 有 SSH 金鑰的 Environment 的 `known_hosts` 與各把 key 的 `key-<名稱>` (`config/ssh/<Environment>/`，目錄掛載到
/// agent 與簽章容器)
fn write_ssh_dir(build: &Path, cfg: &Config) -> Result<()> {
    for env in crate::agents::environment_names(&cfg.environments) {
        let dir = format!("{}/{env}", crate::ssh::CONFIG_DIR);
        // 掛載中的目錄保留 (容器還在用)，沒有 key 時內容是空的
        if !crate::ssh::enabled(cfg, &env) && !build.join(&dir).exists() {
            continue;
        }
        let mut files = vec![("known_hosts".to_string(), crate::ssh::render_known_hosts(cfg, &env))];
        files.extend(
            crate::ssh::keys_of(cfg, &env)
                .map(|(name, k)| (format!("key-{name}"), crate::ssh::known_hosts(std::iter::once(k)))),
        );
        for (name, text) in &files {
            write_file(build, &format!("{dir}/{name}"), text.as_bytes(), false)?;
        }
        for entry in std::fs::read_dir(build.join(&dir)).map_err(|e| Error::io(&dir, e))? {
            let entry = entry.map_err(|e| Error::io(&dir, e))?;
            if !files.iter().any(|(n, _)| entry.file_name() == n.as_str()) {
                remove_tree(&entry.path())?;
            }
        }
    }
    Ok(())
}

fn write_egress_env_dir(build: &Path, cfg: &Config) -> Result<()> {
    let dir = home::create_dirs_nofollow(build, Path::new(EGRESS_ENV_DIR))?;
    let names = crate::agents::environment_names(&cfg.environments);
    for name in &names {
        let env = crate::agents::environment(&cfg.environments, name)
            .cloned()
            .unwrap_or_default();
        let mut text = format!("# 由 uran 依 environments.{name} 產生；請勿手動修改\n");
        push_domains(&mut text, environment_domains(cfg, &env));
        write_file(build, &format!("{EGRESS_ENV_DIR}/{name}.txt"), text.as_bytes(), false)?;
    }
    write_file(build, EGRESS_PORTS, render_egress_ports(cfg).as_bytes(), false)?;
    for entry in std::fs::read_dir(&dir).map_err(|e| Error::io(dir.display(), e))? {
        let entry = entry.map_err(|e| Error::io(dir.display(), e))?;
        // Environment 的白名單、全域白名單 ([`ALLOWLIST`]) 與 [`EGRESS_PORTS`] 以外的都移除
        let keep = entry.file_name().to_str().is_some_and(|f| {
            [ALLOWLIST, EGRESS_PORTS]
                .iter()
                .any(|k| Path::new(k).file_name().is_some_and(|g| g == f))
                || f.strip_suffix(".txt").is_some_and(|n| names.iter().any(|x| x == n))
        });
        if !keep {
            remove_config(build, &Path::new(EGRESS_ENV_DIR).join(entry.file_name()))?;
        }
    }
    Ok(())
}

/// agent 容器的 PATH：image 的 PATH (`runtime/agent/Containerfile`)，加上這個 Environment 的環境元件。
/// 元件排在 uran 的指令與 agent 自己安裝的之後、系統的之前；沒有元件時目錄不存在
pub fn agent_path(slot: u32) -> String {
    format!(
        "/opt/uran/bin:/home/agent/.npm-global/bin:/home/agent/.local/bin:/opt/env/e/{slot}/bin:\
         /usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
    )
}

/// Playwright 元件的瀏覽器所在 (`PLAYWRIGHT_BROWSERS_PATH`)
pub fn browsers_path(slot: u32) -> String {
    format!("/opt/env/e/{slot}/browsers")
}

/// agent 容器不經 egress 的主機 (與 `compose.yml` 一致)；`compose.environments.yml` 另加上指到 Portia 的 registry 主機
const NO_PROXY: &str = "localhost,127.0.0.1,::1,db,portia,telemetry,miranda";

/// 所有 Environment 的 agent 容器 (`default` 為 `compose.yml` 的 `agent`，這裡只補上 registry 的主機)：
/// `compose.environments.yml`，`default` 以外每個 Environment 一個以 `extends` 沿用
/// `agent` 的服務，換掉容器名稱、固定 IP 與 Environment 的 CLAUDE.md。一律寫出
pub const COMPOSE_ENVIRONMENTS: &str = "compose.environments.yml";
/// Podman 的覆寫 (keep-id，與 `compose.podman.yml` 的 agent 相同)：偵測到 podman 時再疊加
pub const COMPOSE_ENVIRONMENTS_PODMAN: &str = "compose.environments.podman.yml";

pub fn render_compose_environments(cfg: &Config, podman: bool) -> String {
    render_compose_environments_with(cfg, podman, &Default::default(), &Default::default())
}

/// `editing`：「讓 Agent 修改 Claude 設定」生效中的 Environment (`~/.claude/CLAUDE.md`、`settings.json` 改掛
/// 可寫的複本，managed-settings 改用允許編輯這兩個檔案的版本)。`default` 生效中時覆寫 `agent` 服務的這三個掛載
/// (compose 依容器內的路徑合併 volumes)。`placed`：檔案放在虛擬機的 Agent
pub fn render_compose_environments_with(
    cfg: &Config,
    podman: bool,
    editing: &std::collections::BTreeSet<String>,
    placed: &crate::vm_files::Placement,
) -> String {
    let mut out = String::from("# 由 uran 依 settings.toml 的 environments 產生；請勿手動修改\nservices:\n");
    let names = crate::agents::environment_names(&cfg.environments);
    let uplink = (!podman).then(|| crate::uplink::compose(cfg)).flatten();
    let mut any = uplink.is_some();
    let (mut signers, mut signer_volumes) = (String::new(), String::new());
    if podman {
        for name in names.iter().skip(1) {
            any = true;
            out.push_str(&format!(
                "  {}:\n    userns_mode: \"keep-id:uid=1000,gid=1000\"\n    user: \"1000:1000\"\n",
                crate::agents::service(name)
            ));
        }
        for name in names.iter().filter(|n| crate::ssh::enabled(cfg, n)) {
            any = true;
            out.push_str(&format!(
                "  {}:\n    userns_mode: \"keep-id:uid=1000,gid=1000\"\n    user: \"1000:1000\"\n",
                crate::ssh::service(name)
            ));
        }
    } else {
        for name in &names {
            let hosts = portia_hosts(cfg, name);
            let no_proxy = std::iter::once(NO_PROXY)
                .chain(hosts.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join(",");
            let extra_hosts: String = hosts
                .iter()
                .enumerate()
                .map(|(i, h)| {
                    let key = if i == 0 { "    extra_hosts:\n" } else { "" };
                    format!("{key}      - \"{h}:{}\"\n", crate::agents::PORTIA_IP)
                })
                .collect();
            let edit = editing.contains(name);
            let default = name == crate::agents::DEFAULT_ENV;
            // 編輯期間只換掉 ~/.claude 的掛載
            let mut volumes = if edit {
                format!(
                    "      - ./claude/{name}/edit/CLAUDE.md:/home/agent/.claude/CLAUDE.md\n      \
                     - ./claude/{name}/edit/settings.json:/home/agent/.claude/settings.json\n      \
                     - ./{MANAGED_SETTINGS_CLAUDE_EDIT}:/etc/claude-code/managed-settings.json:ro\n"
                )
            } else if !default {
                format!(
                    "      - ${{URAN_ENVIRONMENTS_DIR:-/nonexistent}}/{name}/CLAUDE.md:/home/agent/.claude/CLAUDE.md:ro\n      \
                     - ./claude/{name}/settings.json:/home/agent/.claude/settings.json:ro\n"
                )
            } else {
                String::new()
            };
            // 一律寫出自己的：少了它，`extends` 會沿用 `default` 的上傳檔案、機密檔案與 MCP Server
            if !default {
                volumes.push_str(&format!(
                    "      - ${{URAN_UPLOADS:-/nonexistent}}/{slot}:/uploads:ro\n      \
                     - ${{URAN_SECRET_FILES:-/nonexistent}}/{slot}:/secrets:ro\n      \
                     - ./{mcp}:/etc/claude-code/managed-mcp.json:ro\n",
                    slot = crate::agents::environment(&cfg.environments, name).map_or(0, |e| e.slot),
                    mcp = environment_mcp(name),
                ));
            }
            // 每個 Environment 都要寫：`extends` 只看 compose.yml
            volumes.push_str(&crate::vm_files::compose_mounts(placed));
            let mut extra = format!("    environment:\n      NO_PROXY: {no_proxy}\n      no_proxy: {no_proxy}\n");
            if cfg.agent.vm_cache {
                volumes.push_str(&format!("      - agent-cache:{}\n", crate::vm_files::CACHE));
                for (k, v) in crate::vm_files::CACHE_ENV {
                    extra.push_str(&format!("      {k}: \"{v}\"\n"));
                }
            }
            if !default {
                extra.push_str(&format!(
                    "      PATH: {}\n      PLAYWRIGHT_BROWSERS_PATH: {}\n",
                    agent_path(crate::agents::environment(&cfg.environments, name).map_or(0, |e| e.slot)),
                    browsers_path(crate::agents::environment(&cfg.environments, name).map_or(0, |e| e.slot)),
                ));
            }
            extra.push_str(&extra_hosts);
            let mut depends = String::new();
            if crate::ssh::enabled(cfg, name) {
                let (svc, dir, config) = (
                    crate::ssh::service(name),
                    crate::ssh::SOCKET_DIR,
                    crate::ssh::CONFIG_DIR,
                );
                // 簽章用的 socket 唯讀：agent 只能連線，不能換掉它
                volumes.push_str(&format!(
                    "      - {svc}:{dir}:ro\n      - ./{config}/{name}:/etc/uran/ssh:ro\n"
                ));
                let label = selinux_label(cfg, name);
                depends = format!(
                    "    security_opt: [\"{label}\"]\n    depends_on:\n      {svc}:\n        condition: service_started\n"
                );
                signers.push_str(&render_signer(name, &label));
                signer_volumes.push_str(&format!("  {svc}: {{}}\n"));
            }
            if default {
                any = true;
                out.push_str(&format!("  agent:\n{extra}{depends}"));
                if !volumes.is_empty() {
                    out.push_str(&format!("    volumes:\n{volumes}"));
                }
                continue;
            }
            any = true;
            out.push_str(&format!(
                "  {svc}:\n    extends: {{ file: compose.yml, service: agent }}\n    container_name: {container}\n    \
                 networks:\n      agents:\n        ipv4_address: {ip}\n{extra}{depends}    volumes:\n{volumes}",
                svc = crate::agents::service(name),
                container = crate::agents::container(name),
                ip = crate::agents::ip_of(&cfg.environments, name).unwrap_or_default(),
            ));
        }
    }
    if !any {
        out = out.replace("services:\n", "services: {}\n");
    }
    out.push_str(&signers);
    let networks = uplink.map(|(services, networks)| {
        out.push_str(&services);
        networks
    });
    let mut volumes = signer_volumes;
    if !podman {
        // connector 直接在 Agent 的資料夾裡 checkout、讀 commit：看到的要和 agent 一樣
        if !placed.is_empty() {
            let mounts = crate::vm_files::compose_mounts(placed);
            for svc in ["oberon", "oberon-github"] {
                out.push_str(&format!("  {svc}:\n    volumes:\n{mounts}"));
            }
            volumes.push_str(&crate::vm_files::compose_volumes(placed));
        }
        if cfg.agent.vm_cache {
            volumes.push_str(&format!(
                "  agent-cache:\n    name: {}\n",
                crate::vm_files::CACHE_VOLUME
            ));
        }
    }
    if let Some(networks) = networks {
        out.push_str(&networks);
    }
    if !volumes.is_empty() {
        out.push_str(&format!("volumes:\n{volumes}"));
    }
    out
}

/// SELinux 主機 (Podman machine 是 Fedora) 給每個容器隨機的 MCS 類別，agent 因此連不到簽章容器的 socket。
/// 兩個容器用同一組固定的類別，每個 Environment 不同 (依 slot)，其他 Environment 仍連不到。沒有 SELinux 時不起作用
fn selinux_label(cfg: &Config, env: &str) -> String {
    let slot = crate::agents::environment(&cfg.environments, env).map_or(0, |e| e.slot);
    format!("label=level:s0:c{slot},c1023")
}

/// 簽章容器：agent image 的 `ssh-agent`，沒有網路，私鑰只在它的記憶體。`-P` 不允許任何 PKCS#11、FIDO 程式庫
/// (agent 可經 socket 要求載入)。重啟時 volume 裡留有舊的 socket，先刪除
fn render_signer(env: &str, label: &str) -> String {
    format!(
        "  {svc}:\n    image: localhost/uran-agent:latest\n    pull_policy: never\n    container_name: {container}\n    \
         restart: unless-stopped\n    network_mode: none\n    user: \"${{URAN_UID:-1000}}:${{URAN_GID:-1000}}\"\n    \
         read_only: true\n    cap_drop: [ALL]\n    security_opt: [no-new-privileges:true, \"{label}\"]\n    pids_limit: 64\n    \
         mem_limit: 128m\n    labels:\n      io.uran.home: ${{URAN_HOME_ID:-_}}\n    environment:\n      \
         SSH_AUTH_SOCK: {dir}/agent.sock\n    entrypoint: [\"tini\", \"--\"]\n    \
         command: [\"/bin/sh\", \"-c\", \"rm -f {dir}/agent.sock && exec ssh-agent -D -P '' -a {dir}/agent.sock\"]\n    \
         volumes:\n      - {svc}:{dir}\n      - ./{config}/{env}:/etc/uran/ssh:ro\n",
        svc = crate::ssh::service(env),
        container = crate::ssh::container(env),
        dir = crate::ssh::SOCKET_DIR,
        config = crate::ssh::CONFIG_DIR,
    )
}

/// 模式為 `notify` 的 Bash 規則 (JSON 陣列)：與 `bash-rules.py` 同一個唯讀掛載的目錄
pub const NOTIFY_RULES: &str = "config/hooks/notify-rules.json";

/// 「讓 Agent 修改 Claude 設定」生效中的 Environment 用的 managed-settings：拿掉禁止編輯 `~/.claude/CLAUDE.md` 的規則
/// (settings.json 平常是唯讀掛載，沒有對應的規則)
pub const MANAGED_SETTINGS_CLAUDE_EDIT: &str = "config/managed-settings.claude-edit.json";

pub fn render_managed_settings_claude_edit(cfg: &Config) -> Result<String> {
    let mut v: serde_json::Value = serde_json::from_str(&render_managed_settings(cfg)?)
        .map_err(|_| Error::new("managed-settings.json: unexpected format"))?;
    if let Some(deny) = v.pointer_mut("/permissions/deny").and_then(|d| d.as_array_mut()) {
        deny.retain(|r| r.as_str() != Some("Edit(~/.claude/CLAUDE.md)"));
    }
    // 編輯期間 settings.json 由 agent 可寫且立即生效：不讓它以 bypassPermissions 略過 managed 的 ask 規則
    if let Some(p) = v.get_mut("permissions").and_then(|p| p.as_object_mut()) {
        p.insert(
            "disableBypassPermissionsMode".into(),
            serde_json::Value::from("disable"),
        );
    }
    serde_json::to_string_pretty(&v).map_err(|e| Error::new(e.to_string()))
}

/// Environment 的 MCP 設定，掛在 `/etc/claude-code/managed-mcp.json`
pub fn environment_mcp(env: &str) -> String {
    format!("{}/{env}/{MANAGED_MCP_NAME}", crate::env_claude::BUILD_DIR)
}

/// [`environment_mcp`] 的檔案 (`<目錄>/<Environment>/managed-mcp.json`)
fn is_environment_mcp(rel: &str) -> bool {
    rel.strip_prefix(crate::env_claude::BUILD_DIR)
        .and_then(|r| r.strip_prefix('/')?.strip_suffix(MANAGED_MCP_NAME)?.strip_suffix('/'))
        .is_some_and(crate::agents::valid_name)
}

/// uran 的 MCP server，加上這個 Environment 的 (`environments.<名稱>.mcp`)。token 只寫名稱：Claude Code 以每個回合
/// 帶入的環境變數展開。各 Agent 不能用的由 `crate::claude::session_settings` 擋下
pub fn render_environment_mcp(env: &crate::agents::EnvironmentConfig) -> Result<String> {
    let bad = || Error::new("managed-mcp.json: unexpected format");
    let (_, base, _) = ASSETS.iter().find(|(rel, _, _)| *rel == MANAGED_MCP).ok_or_else(bad)?;
    let mut v: serde_json::Value = serde_json::from_slice(base).map_err(|_| bad())?;
    let servers = v
        .get_mut("mcpServers")
        .and_then(|s| s.as_object_mut())
        .ok_or_else(bad)?;
    for (name, s) in &env.mcp {
        // 存檔時已檢查；手動改壞的也不蓋掉 uran 的 server、不寫出別的網址
        uran_web_proto::mcp_servers::check_name(name)
            .and_then(|()| uran_web_proto::mcp_servers::parse_url(&s.url))
            .map_err(|why| Error::new(format!("mcp.{name:?}: {why}")))?;
        let mut server = serde_json::json!({"type": "http", "url": s.url});
        if let Some(secret) = &s.secret {
            server["headers"] = serde_json::json!({"Authorization": format!("Bearer ${{{secret}}}")});
        }
        servers.insert(name.clone(), server);
    }
    let mut out = serde_json::to_string_pretty(&v).map_err(|e| Error::new(e.to_string()))?;
    out.push('\n');
    Ok(out)
}

/// 每個 Environment 的 `~/.claude/settings.json` (全域 + Environment 合併：`build/claude/<名稱>/settings.json`)。
/// 原地覆寫 (同一個 inode)：執行中的容器的單檔 bind mount 看得到新內容 (新的 session 生效)
pub fn write_claude_layers(build: &Path, cfg: &Config) -> Result<()> {
    let Some(root) = build.parent() else {
        return Ok(());
    };
    for name in crate::agents::environment_names(&cfg.environments) {
        let text = crate::env_claude::merged_text_at(root, &name)?;
        let dir = home::create_dirs_nofollow(build, &Path::new(crate::env_claude::BUILD_DIR).join(&name))?;
        home::write_in_place(&dir.join(crate::claude::SETTINGS), text.as_bytes())?;
        let env = crate::agents::environment(&cfg.environments, &name)
            .cloned()
            .unwrap_or_default();
        let mcp = render_environment_mcp(&env)?;
        write_file(build, &environment_mcp(&name), mcp.as_bytes(), false)?;
    }
    Ok(())
}

/// `learn_until`：學習模式的到期時間 (`uran package learn`)，寫入 `[learn] until_unix`。
pub fn render_portia(cfg: &Config, learn_until: Option<u64>) -> Result<String> {
    let mut table: toml::Table = PORTIA_TEMPLATE
        .parse()
        .map_err(|e| Error::new(format!("embedded portia.toml: {e}")))?;
    for eco in uran_web_proto::Ecosystem::ALL {
        let (eco, list) = (eco.name(), active_packages(cfg, eco));
        let section = table
            .get_mut(eco)
            .and_then(toml::Value::as_table_mut)
            .ok_or_else(|| Error::new(format!("embedded portia.toml: no [{eco}]")))?;
        section.insert("mode".into(), toml::Value::String("enforce".into()));
        section.insert(
            "allow".into(),
            toml::Value::Array(list.into_iter().map(toml::Value::String).collect()),
        );
    }
    // npm registry 的主機指到 Portia：另外監聽它們的 port
    if let Some(server) = table.get_mut("server").and_then(toml::Value::as_table_mut) {
        let hosts = registry::hosts(&cfg.package.upstreams);
        for (key, tls) in [("registry_tls_ports", true), ("registry_http_ports", false)] {
            let mut ports: Vec<u16> = hosts.iter().filter(|h| h.tls == tls).map(|h| h.port).collect();
            ports.sort_unstable();
            ports.dedup();
            ports.retain(|p| *p != registry::PORTIA_PORT);
            let ports = ports.into_iter().map(|p| toml::Value::Integer(p.into())).collect();
            server.insert(key.into(), toml::Value::Array(ports));
        }
    }
    // npm 的 lock 檔：resolved 保留 registry.npmjs.org (容器的 npm 以 replace-registry-host = npmjs 仍向 Portia 下載)。
    // 私有上游的網址仍由 Portia 改寫
    if let Some(npm) = table.get_mut("npm").and_then(toml::Value::as_table_mut) {
        npm.insert("restore_tarball_urls".into(), toml::Value::Boolean(true));
    }
    // 各 Environment 的套件白名單 (portia 依來源 IP 對應；其他位址用上面的全域白名單)
    let mut clients = Vec::new();
    for name in crate::agents::environment_names(&cfg.environments) {
        let env = crate::agents::environment(&cfg.environments, &name)
            .cloned()
            .unwrap_or_default();
        let mut t = toml::Table::new();
        t.insert(
            "ips".into(),
            toml::Value::Array(vec![crate::agents::env_ip(env.slot).into()]),
        );
        t.insert("name".into(), name.into());
        for eco in uran_web_proto::Ecosystem::ALL {
            let key = eco.name();
            t.insert(
                key.into(),
                toml::Value::Array(
                    environment_packages(cfg, &env, eco)
                        .into_iter()
                        .map(toml::Value::String)
                        .collect(),
                ),
            );
        }
        clients.push(toml::Value::Table(t));
    }
    table.insert("clients".into(), toml::Value::Array(clients));
    // 上游 registry：清單是空的時候不寫 (Portia 用內建的公有 registry)
    cfg.package.upstreams.check()?;
    for eco in [Ecosystem::Npm, Ecosystem::Nuget] {
        let list = cfg.package.upstreams.list(eco)?;
        if list.is_empty() {
            continue;
        }
        let mut items = Vec::new();
        for u in list {
            let mut t = toml::Table::new();
            let url = match &u.url {
                Some(url) => url.clone(),
                None => registry::public_url(eco)?.to_string(),
            };
            t.insert("name".into(), u.name.clone().into());
            t.insert("url".into(), url.into());
            if u.auth != registry::Auth::None {
                t.insert("auth".into(), u.auth.name().into());
                t.insert("credential_file".into(), format!("{REGISTRY_MOUNT}/{}", u.name).into());
            }
            if u.ca.is_some() {
                t.insert(
                    "ca_file".into(),
                    format!("{REGISTRY_MOUNT}/{}{CA_SUFFIX}", u.name).into(),
                );
            }
            if u.allow_http {
                t.insert("allow_http".into(), true.into());
            }
            if !u.public_redirect.is_deny() {
                t.insert("public_redirect".into(), u.public_redirect.name().into());
            }
            items.push(toml::Value::Table(t));
        }
        if let Some(section) = table.get_mut(eco.name()).and_then(toml::Value::as_table_mut) {
            section.insert("upstreams".into(), toml::Value::Array(items));
        }
    }
    if let Some(until) = learn_until {
        let mut learn = toml::Table::new();
        let until = i64::try_from(until).map_err(|_| Error::new("learn: invalid time"))?;
        learn.insert("until_unix".into(), toml::Value::Integer(until));
        table.insert("learn".into(), toml::Value::Table(learn));
    }
    let body = toml::to_string(&table).map_err(|e| Error::new(format!("portia.toml: {e}")))?;
    Ok(format!(
        "# 由 uran 依 settings.toml 產生 (uran package)；請勿手動修改\n{body}"
    ))
}

/// `build/config/registry/`：私有 registry 的 CA 與憑證，整個目錄唯讀掛給 portia 容器 (只有 portia)。
/// 這裡寫 CA (來自設定) 並移除不屬於目前設定的檔案；憑證由 [`write_registry_credentials`] 寫入。
/// 目錄一律存在 (compose 的掛載來源)。
fn write_registry_dir(build: &Path, cfg: &Config) -> Result<()> {
    let dir = home::create_dirs_nofollow(build, Path::new(REGISTRY_DIR))?;
    let mut keep: Vec<String> = Vec::new();
    for u in cfg.package.upstreams.private() {
        if u.auth != registry::Auth::None {
            keep.push(u.name.clone());
        }
        if let Some(ca) = &u.ca {
            let name = format!("{}{CA_SUFFIX}", u.name);
            write_file(build, &format!("{REGISTRY_DIR}/{name}"), ca.as_bytes(), false)?;
            keep.push(name);
        }
    }
    for entry in std::fs::read_dir(&dir).map_err(|e| Error::io(dir.display(), e))? {
        let entry = entry.map_err(|e| Error::io(dir.display(), e))?;
        if !keep.iter().any(|k| entry.file_name() == k.as_str()) {
            remove_config(build, &Path::new(REGISTRY_DIR).join(entry.file_name()))?;
        }
    }
    Ok(())
}

/// 把各私有 registry 的憑證 (秘密 `registry-<名稱>`) 寫到 `build/config/registry/<名稱>`
/// (0644、上層 `build/` 為 0700，與 Portia 的 TLS 私鑰相同)。回傳缺少憑證的秘密名稱：
/// 那些檔案會被移除，Portia 讀不到就拒絕啟動 (fail closed)。
pub fn write_registry_credentials(home: &home::Home, cfg: &Config) -> Result<Vec<String>> {
    let build = home.build_dir();
    let mut missing = Vec::new();
    for u in cfg.package.upstreams.private() {
        let Some(secret) = u.secret() else { continue };
        let rel = format!("{REGISTRY_DIR}/{}", u.name);
        match crate::secrets::get(home, &secret)? {
            Some(value) if u.auth != registry::Auth::Basic || valid_basic(&value) => {
                write_file(&build, &rel, format!("{value}\n").as_bytes(), false)?;
            }
            _ => {
                remove_config(&build, Path::new(&rel))?;
                missing.push(secret);
            }
        }
    }
    Ok(missing)
}

/// Basic 的憑證：`帳號:密碼`，帳號不可為空。
pub fn valid_basic(value: &str) -> bool {
    value.split_once(':').is_some_and(|(user, _)| !user.is_empty())
}

/// `build/config/registry/` 內的檔案 (services 的 stamp 用：憑證或 CA 換了要重建 portia)。
pub fn registry_files(build: &Path) -> Vec<std::path::PathBuf> {
    let mut out: Vec<_> = std::fs::read_dir(build.join(REGISTRY_DIR))
        .map(|entries| entries.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    out.sort();
    out
}

/// 影響 image 內容的輸入 (衛星原始碼、agent、compose) 與 binary 版本的 hash：不同就重建 image。
pub fn image_inputs_hash() -> String {
    let mut h = Sha256::new();
    h.update(env!("CARGO_PKG_VERSION"));
    for (path, data, _) in ASSETS.iter().chain(SATELLITE_FILES) {
        if path.starts_with("agent/") || path.starts_with("compose") || path.starts_with("moons/") {
            h.update(path.as_bytes());
            h.update([0]);
            h.update(data);
            h.update([0]);
        }
    }
    hex(&h.finalize())
}

/// 全部內嵌資源 (含掛給 agent 的 managed-settings、規則) 與 binary 版本的 hash：專案容器沿用與否的依據。
pub fn all_assets_hash() -> String {
    let mut h = Sha256::new();
    h.update(env!("CARGO_PKG_VERSION"));
    for (path, data, _) in ASSETS.iter().chain(SATELLITE_FILES) {
        h.update(path.as_bytes());
        h.update([0]);
        h.update(data);
        h.update([0]);
    }
    h.update(skill_hash());
    hex(&h.finalize())
}

/// 內建 `uran` Skill 的內容 (含附上的文件) 的 hash
pub fn skill_hash() -> String {
    let mut h = Sha256::new();
    let own = ASSETS.iter().filter(|(p, _, _)| p.starts_with(crate::skill::DIR));
    let own = own.map(|(p, data, _)| (p.to_string(), data.to_vec()));
    for (path, data) in own.chain(crate::skill::docs().map(|(p, t)| (p, t.into_bytes()))) {
        h.update(path.as_bytes());
        h.update([0]);
        h.update(data);
        h.update([0]);
    }
    hex(&h.finalize())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

/// 把內嵌資源與合成的設定寫到 `build`；compose 自動讀的 `.env` 與 override 檔一律移除。
pub fn write_build_dir(build: &Path, cfg: &Config, learn_until: Option<u64>) -> Result<()> {
    // managed-settings 是合成後的版本 (下面寫)：不先寫內嵌的範本 (內容不同，會白白換掉掛載中的檔案)
    let rendered = [MANAGED_SETTINGS, MANAGED_MEMORY];
    for (rel, data, exec) in ASSETS.iter().filter(|(rel, _, _)| !rendered.contains(rel)) {
        write_file(build, rel, data, *exec)?;
    }
    write_file(build, MANAGED_MEMORY, managed_memory(cfg).as_bytes(), false)?;
    // 衛星原始碼：逐檔覆寫 (其他 uran 指令可能正在建置，不先整個刪除)，再移除不在內嵌清單中的殘留檔案
    for (rel, data, exec) in SATELLITE_FILES {
        write_file(build, rel, data, *exec)?;
    }
    remove_stray(build, Path::new(SATELLITE_DIR), &|p| {
        SATELLITE_FILES.iter().any(|(r, _, _)| Path::new(r) == p)
    })?;
    // 內建的 uran Skill：整個目錄掛給 agent，不可留下清單以外的檔案
    let docs: Vec<(String, String)> = crate::skill::docs().collect();
    for (rel, text) in &docs {
        write_file(build, rel, text.as_bytes(), false)?;
    }
    remove_stray(build, Path::new(crate::skill::DIR), &|p| {
        let mut own = ASSETS
            .iter()
            .map(|(r, _, _)| *r)
            .chain(docs.iter().map(|(r, _)| r.as_str()));
        own.any(|r| Path::new(r) == p)
    })?;
    // 不再使用的目錄 (舊的衛星位置)：不可留下可被建置的過期原始碼
    // 舊版的使用者層級 Claude 設定 (現在在 `~/.uran/claude/`)
    for old in [
        ".build",
        "satellites",
        "config/claude-settings.json",
        "config/claude-user",
        OLD_ALLOWLIST,
    ] {
        remove_tree(&build.join(old))?;
    }
    write_file(build, MANAGED_SETTINGS, render_managed_settings(cfg)?.as_bytes(), false)?;
    write_file(
        build,
        MANAGED_SETTINGS_CLAUDE_EDIT,
        render_managed_settings_claude_edit(cfg)?.as_bytes(),
        false,
    )?;
    // 與 managed-settings 一起寫：改規則的模式後兩份一致
    write_file(
        build,
        NOTIFY_RULES,
        serde_json::json!(crate::permits::notify_bash_rules(cfg)?)
            .to_string()
            .as_bytes(),
        false,
    )?;
    write_claude_layers(build, cfg)?;
    write_file(build, ALLOWLIST, render_allowlist(cfg).as_bytes(), false)?;
    write_egress_access(build, cfg)?;
    write_egress_env_dir(build, cfg)?;
    write_egress_hosts(build, cfg)?;
    write_ssh_dir(build, cfg)?;
    let editing = build.parent().map(crate::env_claude::editing_at).unwrap_or_default();
    let placed = build
        .parent()
        .map(crate::vm_files::placement_at)
        .transpose()?
        .unwrap_or_default();
    write_file(
        build,
        COMPOSE_ENVIRONMENTS,
        render_compose_environments_with(cfg, false, &editing, &placed).as_bytes(),
        false,
    )?;
    write_file(
        build,
        COMPOSE_ENVIRONMENTS_PODMAN,
        render_compose_environments_with(cfg, true, &editing, &placed).as_bytes(),
        false,
    )?;
    write_file(build, ALLOWLIST_OBERON, render_allowlist_oberon(cfg).as_bytes(), false)?;
    write_file(build, PORTIA, render_portia(cfg, learn_until)?.as_bytes(), false)?;
    write_registry_dir(build, cfg)?;
    for stray in [
        ".env",
        "compose.override.yml",
        "compose.override.yaml",
        "docker-compose.override.yml",
        "docker-compose.override.yaml",
    ] {
        let p = build.join(stray);
        if std::fs::symlink_metadata(&p).is_ok() {
            std::fs::remove_file(&p).map_err(|e| Error::io(p.display(), e))?;
        }
    }
    Ok(())
}

/// 移除 `build/rel` 底下不屬於 uran (`own`：相對於 `build/` 的路徑) 的檔案與 symlink (不跟隨 symlink)。
fn remove_stray(build: &Path, rel: &Path, own: &dyn Fn(&Path) -> bool) -> Result<()> {
    let dir = build.join(rel);
    for entry in std::fs::read_dir(&dir).map_err(|e| Error::io(dir.display(), e))? {
        let entry = entry.map_err(|e| Error::io(dir.display(), e))?;
        let rel = rel.join(entry.file_name());
        let path = build.join(&rel);
        let ty = entry.file_type().map_err(|e| Error::io(path.display(), e))?;
        if ty.is_dir() {
            remove_stray(build, &rel, own)?;
        } else if !own(&rel) {
            std::fs::remove_file(&path).map_err(|e| Error::io(path.display(), e))?;
        }
    }
    Ok(())
}

/// 移除目錄 (不存在時略過)；symlink 只移除連結本身，不碰連結目標。
pub fn remove_tree(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io(path.display(), e)),
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path).map_err(|e| Error::io(path.display(), e)),
        Ok(_) => std::fs::remove_file(path).map_err(|e| Error::io(path.display(), e)),
    }
}

/// agent 以外的服務上次套用的設定，每行一個 (`<名稱> <hash>`，算法在 `commands::services`)
pub const SERVICES_STAMP: &str = "state/services.stamp";

/// 掛進服務容器的設定檔在 [`SERVICES_STAMP`] 屬於哪一行；其他檔案為 `None`
fn stamp_line(rel: &Path) -> Option<&'static str> {
    let under = |dirs: &[&str]| dirs.iter().any(|d| rel.starts_with(d));
    if under(&[EGRESS_ENV_DIR, EGRESS_ACCESS]) {
        Some("egress")
    } else if under(&[HOSTS_ENV_DIR, HOSTS_ACCESS]) {
        Some("egress-hosts")
    } else if under(&[PORTIA, REGISTRY_DIR, crate::tls::BUILD_DIR]) {
        Some("portia")
    } else if under(&[ALLOWLIST_OBERON]) {
        Some("oberon")
    } else {
        None
    }
}

/// 只換掉 stamp 中 `name` 的那一行，其他行保留；沒有這一行 (舊版的 stamp、還沒啟動過) 時不動
pub fn set_stamp_line(root: &Path, name: &str, value: &str) -> Result<()> {
    let path = root.join(SERVICES_STAMP);
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    let prefix = format!("{name} ");
    if !old.lines().any(|l| l.starts_with(&prefix)) {
        return Ok(());
    }
    let new: String = old
        .lines()
        .map(|l| match l.starts_with(&prefix) {
            true => format!("{prefix}{value}\n"),
            false => format!("{l}\n"),
        })
        .collect();
    home::write_atomic(&path, new.as_bytes())
}

/// 改變服務的設定檔之前，讓它上次套用的紀錄失效 (寫不進去時不改)：容器可能不經 uran 就讀到新內容 (引擎停止後自行重啟)，
/// 之後改回原設定也要再套用。放在寫檔的地方，呼叫端 (有沒有引擎、套用到一半失敗) 都不必自己處理
fn before_change(build: &Path, rel: &Path) -> Result<()> {
    match (stamp_line(rel), build.parent()) {
        (Some(name), Some(root)) => set_stamp_line(root, name, "pending"),
        _ => Ok(()),
    }
}

/// 移除 `build/` 內的設定檔 (不存在時略過)
pub fn remove_config(build: &Path, rel: &Path) -> Result<()> {
    let path = build.join(rel);
    if std::fs::symlink_metadata(&path).is_ok() {
        before_change(build, rel)?;
    }
    remove_tree(&path)
}

/// 單檔 bind mount 進 agent 容器的檔案 (每個 Environment 的 [`environment_mcp`] 也是；`runtime/compose.yml` 的 agent 與 [`render_compose_environments_with`])：
/// 以 rename 換掉時，容器仍指向舊檔 (macOS 的 virtiofs 上直接讀不到)，所以原地覆寫 (同一個 inode)。
/// 容器內的內容由 `uran agent`、Auto 開始前再比對一次 (`services::verify_managed_files`)。
pub const AGENT_MOUNTED_FILES: [&str; 4] = [
    MANAGED_SETTINGS,
    MANAGED_SETTINGS_CLAUDE_EDIT,
    MANAGED_MEMORY,
    "config/empty.md",
];

/// 檔案寫成 0644 (可執行檔 0755)：服務容器以其他 uid 讀取唯讀掛載的設定。
/// 上層的 `build/` 是 0700，主機上的其他使用者進不來。
pub fn write_file(build: &Path, rel: &str, data: &[u8], exec: bool) -> Result<()> {
    let path = build.join(rel);
    if let Some(parent) = Path::new(rel).parent().filter(|p| !p.as_os_str().is_empty()) {
        home::create_dirs_nofollow(build, parent)?;
    }
    // 內容相同時不改寫
    if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file())
        && std::fs::read(&path).is_ok_and(|old| old == data)
    {
        return set_mode(&path, exec);
    }
    before_change(build, Path::new(rel))?;
    if AGENT_MOUNTED_FILES.contains(&rel) || is_environment_mcp(rel) {
        home::write_in_place(&path, data)?;
    } else {
        home::write_atomic(&path, data)?;
    }
    set_mode(&path, exec)
}

#[cfg(unix)]
fn set_mode(path: &Path, exec: bool) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = if exec { 0o755 } else { 0o644 };
    // 相同時不設：每個 uran 指令都會走到這裡，不為此更動掛載中的檔案 (ctime)
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file() && m.permissions().mode() & 0o7777 == mode)
    {
        return Ok(());
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).map_err(|e| Error::io(path.display(), e))
}

#[cfg(not(unix))]
fn set_mode(_: &Path, _: bool) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// repo 中應內嵌的檔案都要列在 ASSETS (合成的兩個除外)。
    #[test]
    fn oberon_allowlist_has_only_the_gitlab_host() {
        let mut cfg = Config::default();
        let entries = |c: &Config| -> Vec<String> {
            render_allowlist_oberon(c)
                .lines()
                .filter(|l| !l.starts_with('#'))
                .map(str::to_string)
                .collect()
        };
        assert!(entries(&cfg).is_empty(), "disabled: deny everything");
        cfg.gitlab.url = "https://gitlab.example.com:8443".into();
        assert!(entries(&cfg).is_empty(), "configured but not enabled");
        cfg.gitlab.enabled = true;
        assert_eq!(entries(&cfg), ["gitlab.example.com"]);
        // agent 的白名單不受影響
        assert!(!render_allowlist(&cfg).contains("gitlab.example.com"));
    }

    /// 掛進服務的憑證、CA 換掉或移除，也讓上次套用的紀錄失效；內容沒變、檔案本來就不存在、與服務無關的檔案不動
    #[test]
    fn changing_a_mounted_file_voids_the_stamp_of_its_service() {
        let t = tempfile::tempdir().unwrap();
        let build = t.path().join("build");
        let stamp = t.path().join(SERVICES_STAMP);
        std::fs::create_dir_all(stamp.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&build).unwrap();
        let old = "base a\noberon o\negress b\nportia c\n";
        let voided = |rel: &str, change: &dyn Fn()| {
            std::fs::write(&stamp, old).unwrap();
            change();
            let now = std::fs::read_to_string(&stamp).unwrap();
            let lines: Vec<&str> = now.lines().filter_map(|l| l.strip_suffix(" pending")).collect();
            assert_eq!(now.lines().count(), 4, "{rel}: {now}");
            lines.join(",")
        };
        for (rel, line) in [
            ("config/portia.toml", "portia"),
            ("config/registry/nexus", "portia"),
            ("config/registry/nexus.ca.pem", "portia"),
            ("config/tls/portia.key", "portia"),
            ("config/tls/ca/portia-ca.crt", "portia"),
            (ALLOWLIST, "egress"),
            ("config/egress/web.txt", "egress"),
            ("config/access.conf", "egress"),
            ("config/allowlist-oberon.txt", "oberon"),
            ("config/managed-settings.json", ""),
            ("config/portia.toml.bak", ""),
        ] {
            let write = |data: &[u8]| voided(rel, &|| write_file(&build, rel, data, false).unwrap());
            assert_eq!(write(b"a"), line, "{rel}: created");
            assert_eq!(write(b"a"), "", "{rel}: same");
            assert_eq!(write(b"b"), line, "{rel}: changed");
            let remove = || remove_config(&build, Path::new(rel)).unwrap();
            assert_eq!(voided(rel, &remove), line, "{rel}: removed");
            assert_eq!(voided(rel, &remove), "", "{rel}: missing");
        }
        // 沒有紀錄時不建立
        std::fs::remove_file(&stamp).unwrap();
        write_file(&build, PORTIA, b"x", false).unwrap();
        assert!(!stamp.exists());
    }

    #[test]
    fn every_repo_asset_is_embedded() {
        let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../runtime"));
        let mut want = vec![
            "compose.yml".to_string(),
            "compose.podman.yml".into(),
            "workspace/CLAUDE.md".into(),
        ];
        fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(root, &p, out);
                } else {
                    out.push(p.strip_prefix(root).unwrap().to_string_lossy().into_owned());
                }
            }
        }
        for d in ["agent", "config", "db", "skills"] {
            walk(root, &root.join(d), &mut want);
        }
        want.retain(|p| p != OLD_ALLOWLIST && p != PORTIA && p != ALLOWLIST_OBERON);
        want.sort();
        let mut have: Vec<String> = ASSETS.iter().map(|a| a.0.to_string()).collect();
        have.sort();
        assert_eq!(have, want);
    }

    #[test]
    fn allowlist_defaults_and_overrides() {
        let mut cfg = Config::default();
        assert_eq!(effective_allowlist(&cfg), ["api.anthropic.com", "platform.claude.com"]);
        cfg.network = Some(vec!["example.com".into()]);
        assert!(render_allowlist(&cfg).ends_with("\nexample.com\n"));
        cfg.network = Some(vec![]);
        assert_eq!(
            render_allowlist(&cfg).lines().filter(|l| !l.starts_with('#')).count(),
            0
        );
    }

    fn with_envs() -> Config {
        use crate::agents::{EnvironmentConfig, Inherit};
        let mut cfg = Config {
            network: Some(vec!["example.com".into()]),
            ..Default::default()
        };
        cfg.package.npm = vec!["react".into()];
        // 名稱順序 (api < web) 與 slot 順序相反：IP 依 slot，不依名稱
        cfg.environments.insert(
            "web".into(),
            EnvironmentConfig {
                slot: 1,
                domains_mode: Inherit::Ignore,
                domains: vec!["web.example".into()],
                packages_mode: Inherit::Ignore,
                npm: vec!["left-pad".into()],
                ..Default::default()
            },
        );
        cfg.environments.insert(
            "api".into(),
            EnvironmentConfig {
                slot: 2,
                ..Default::default()
            },
        );
        cfg
    }

    /// 每個 Environment 只以自己的 /32 對應自己的白名單；動態位址用全域白名單；其他位址沒有放行規則
    #[test]
    fn egress_maps_each_environment_ip_to_its_own_list() {
        let cfg = with_envs();
        let conf = render_access_conf(&cfg);
        let rules: Vec<&str> = conf.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(
            rules,
            [
                "acl uran_env_0 src 10.231.0.10/32",
                "acl uran_env_0_domains dstdomain -n \"/etc/squid/env/default.txt\"",
                "http_access allow uran_env_0 uran_env_0_domains",
                "acl uran_env_1 src 10.231.0.12/32",
                "acl uran_env_1_domains dstdomain -n \"/etc/squid/env/api.txt\"",
                "http_access allow uran_env_1 uran_env_1_domains",
                "acl uran_env_2 src 10.231.0.11/32",
                "acl uran_env_2_domains dstdomain -n \"/etc/squid/env/web.txt\"",
                "http_access allow uran_env_2 uran_env_2_domains",
                "acl uran_dynamic src 10.231.0.128/25",
                "acl uran_dynamic_domains dstdomain -n \"/etc/squid/env/_global.txt\"",
                "http_access allow uran_dynamic uran_dynamic_domains",
            ]
        );
        // 放行規則只引用目錄掛載的白名單 (熱載看得到新檔)，不用 image 內建的 allowlist ACL
        assert!(!conf.contains("allowlist"), "{conf}");
        // 固定 IP 不在動態範圍內 (不會同時符合兩條規則)
        for slot in 0..=crate::agents::MAX_ENVIRONMENTS as u32 {
            let last: u32 = crate::agents::env_ip(slot).rsplit('.').next().unwrap().parse().unwrap();
            assert!((10..128).contains(&last), "{slot}");
        }
        let web = environment_domains(&cfg, &cfg.environments["web"]);
        assert_eq!(web, ["web.example", "api.anthropic.com", "platform.claude.com"]);
        assert!(!web.contains(&"example.com".to_string()), "ignore: not the global list");
        let api = environment_domains(&cfg, &cfg.environments["api"]);
        assert!(api.contains(&"example.com".to_string()));
        // 新增 Environment 不改變既有的 IP
        let mut more = cfg.clone();
        let slot = crate::agents::next_slot(&more.environments).unwrap();
        assert_eq!(slot, 3);
        more.environments.insert(
            "aaa".into(),
            crate::agents::EnvironmentConfig {
                slot,
                ..Default::default()
            },
        );
        assert!(
            render_access_conf(&more)
                .contains("10.231.0.11/32\nacl uran_env_3_domains dstdomain -n \"/etc/squid/env/web.txt\"")
        );
    }

    #[test]
    fn host_ports_are_limited_to_their_source_port_and_host() {
        let mut cfg = with_envs();
        cfg.network = Some(vec![
            "example.com".into(),
            "prod.example:22".into(),
            "10.0.0.5:5432".into(),
            "10.0.0.6".into(),
        ]);
        cfg.environments.get_mut("web").unwrap().domains = vec!["web.example".into(), "web.example:2222".into()];
        let conf = render_egress_ports(&cfg);
        let grants: Vec<&str> = conf
            .lines()
            .filter_map(|l| l.strip_prefix("# grant ").filter(|g| !g.ends_with(" http")))
            .collect();
        assert_eq!(
            grants,
            [
                "10.231.0.10/32 prod.example:22",
                "10.231.0.10/32 10.0.0.5:5432",
                "10.231.0.10/32 10.0.0.6",
                "10.231.0.12/32 prod.example:22",
                "10.231.0.12/32 10.0.0.5:5432",
                "10.231.0.12/32 10.0.0.6",
                "10.231.0.11/32 web.example:2222",
                "10.231.0.128/25 prod.example:22",
                "10.231.0.128/25 10.0.0.5:5432",
                "10.231.0.128/25 10.0.0.6",
            ]
        );
        // 每條放行都限定 CONNECT 或 http、來源、port、主機，前一行是位址的拒絕；dst 只出現在三者之後
        let rules: Vec<&str> = conf.lines().filter(|l| l.starts_with("http_access")).collect();
        for (i, pair) in rules.chunks(2).enumerate() {
            let kind = ["CONNECT", "uran_http"][i % 2];
            let i = i / 2;
            let cond = format!("{kind} uran_port_{i}_src uran_port_{i}_port uran_port_{i}_host");
            assert_eq!(
                pair,
                [
                    format!("http_access deny {cond} uran_blocked_dst"),
                    format!("http_access allow {cond}")
                ]
            );
        }
        // 只寫 IP：80 與 443；host:port 只有那個 port
        assert!(
            conf.contains("acl uran_port_2_port port 80 443\nacl uran_port_2_host dstdomain -n 10.0.0.6\n"),
            "{conf}"
        );
        assert!(conf.contains("acl uran_port_1_port port 5432\n"), "{conf}");
        // 80、443 的網域白名單不含 host:port 與 IP (那裡沒有目的地位址的檢查)
        let plain = render_allowlist(&cfg);
        assert!(!plain.contains("prod.example") && !plain.contains("10.0.0."), "{plain}");
        // 暫停的、手動改出的不合法項目不放行
        cfg.network_paused = vec!["prod.example:22".into()];
        cfg.network.as_mut().unwrap().extend([
            "audit.invalid:5140".to_string(),
            "127.0.0.1:22".into(),
            "127.0.0.1".into(),
            "10.231.0.5".into(),
            "a.example:22 all\nhttp_access allow all".into(),
        ]);
        let conf = render_egress_ports(&cfg);
        assert!(!conf.contains("prod.example") && !conf.contains("audit") && !conf.contains("allow all"));
        assert!(!conf.contains("-n 127.") && !conf.contains("-n 10.231."), "{conf}");
        assert!(!render_allowlist(&cfg).contains("127.0.0.1"));
        // 沒有 host:port 時沒有任何規則
        assert_eq!(render_egress_ports(&Config::default()).lines().count(), 1);
    }

    /// 撤銷 (移除、暫停) `host:port` 或 IP 改變 `access.conf`：egress 一定重建，不只熱載。新增與一般網域不改變
    #[test]
    fn revoking_a_host_port_forces_a_recreate() {
        let t = tempfile::tempdir().unwrap();
        let build = t.path();
        let access = |cfg: &Config| {
            write_build_dir(build, cfg, None).unwrap();
            std::fs::read_to_string(build.join(EGRESS_ACCESS)).unwrap()
        };
        let mut cfg = Config::default();
        let first = access(&cfg);
        cfg.network = Some(vec!["example.com".into(), "a.example:22".into(), "10.0.0.6".into()]);
        assert_eq!(access(&cfg), first, "adding hot reloads");
        cfg.network.as_mut().unwrap().remove(0);
        assert_eq!(access(&cfg), first, "plain domains hot reload");
        cfg.network_paused = vec!["10.0.0.6".into()];
        let paused = access(&cfg);
        assert_ne!(paused, first);
        assert_eq!(access(&cfg), paused, "stable when nothing changes");
        cfg.network_paused.clear();
        assert_eq!(access(&cfg), paused, "resuming hot reloads");
        cfg.network.as_mut().unwrap().clear();
        assert_ne!(access(&cfg), paused);
    }

    /// 全域白名單寫在 `config/egress/_global.txt` (目錄掛載)，不被 Environment 的清理刪掉；舊的單檔 `config/allowlist.txt`
    /// 移除。繞過：移除的網域 (含大小寫、尾點變形) 不留在任何 egress 讀取的白名單；變形的名稱不會被當成另一個檔案
    #[test]
    fn global_allowlist_lives_in_the_egress_directory() {
        let t = tempfile::tempdir().unwrap();
        let build = t.path();
        std::fs::create_dir_all(build.join("config/egress")).unwrap();
        std::fs::write(build.join(OLD_ALLOWLIST), "evil.example\n").unwrap();
        std::fs::write(build.join("config/egress/stale.txt"), "evil.example\n").unwrap();
        let mut cfg = with_envs();
        cfg.network = Some(vec!["api.anthropic.com".into(), "remove.example".into()]);
        write_build_dir(build, &cfg, None).unwrap();
        let global = std::fs::read_to_string(build.join(ALLOWLIST)).unwrap();
        assert!(global.lines().any(|l| l == "remove.example"), "{global}");
        assert!(!build.join(OLD_ALLOWLIST).exists(), "old single-file allowlist removed");
        assert!(!build.join("config/egress/stale.txt").exists(), "stale lists removed");
        // 移除後：egress 讀取的所有白名單都不含它 (不分大小寫、尾點)
        cfg.network = Some(vec!["api.anthropic.com".into()]);
        write_build_dir(build, &cfg, None).unwrap();
        for e in std::fs::read_dir(build.join("config/egress")).unwrap() {
            let text = std::fs::read_to_string(e.unwrap().path()).unwrap();
            for l in text.lines() {
                let l = l.trim().trim_end_matches('.').to_ascii_lowercase();
                assert!(!l.ends_with("remove.example"), "{text}");
                assert!(l != "evil.example");
            }
        }
        // 檔名不能變成 Environment 名稱：名稱規則不允許 `_` 開頭
        assert!(!crate::agents::valid_name("_global"));
    }

    #[test]
    fn environment_containers_get_their_fixed_ip() {
        let cfg = with_envs();
        let y = render_compose_environments(&cfg, false);
        assert!(y.contains("  agent-env-web:\n    extends: { file: compose.yml, service: agent }\n    container_name: uran-agent-web\n    networks:\n      agents:\n        ipv4_address: 10.231.0.11\n"), "{y}");
        assert!(y.contains("ipv4_address: 10.231.0.12\n"), "{y}");
        assert!(!y.contains("agent-env-default"), "{y}");
        assert_eq!(
            render_compose_environments(&Config::default(), true).lines().last(),
            Some("services: {}")
        );
        let p = render_compose_environments(&cfg, true);
        assert!(
            p.contains("  agent-env-api:\n    userns_mode: \"keep-id:uid=1000,gid=1000\"\n"),
            "{p}"
        );
    }

    /// 每個 Environment (含 `default`) 都把 npm registry 的主機指到 Portia，並略過 egress；其他主機不受影響
    #[test]
    fn registry_hosts_point_to_portia_in_every_environment() {
        let compose = include_str!("../../runtime/compose.yml");
        for key in ["NO_PROXY", "no_proxy"] {
            assert!(compose.contains(&format!("      {key}: {NO_PROXY}\n")), "{key}");
        }
        let mut cfg = with_envs();
        let up = |name: &str, url: &str| crate::registry::Upstream {
            name: name.into(),
            url: Some(url.into()),
            allow_http: true,
            ..crate::registry::Upstream::public()
        };
        cfg.package.upstreams.npm = vec![
            up("corp", "https://npm.corp.example/npm/"),
            up("nexus", "http://nexus:8081/npm/"),
            up("ip", "https://10.0.0.5/npm/"),
            crate::registry::Upstream::public(),
        ];
        let y = render_compose_environments(&cfg, false);
        let want = "    extra_hosts:\n      - \"nexus:10.231.0.9\"\n      - \"npm.corp.example:10.231.0.9\"\n      - \"registry.npmjs.org:10.231.0.9\"\n";
        assert_eq!(y.matches(want).count(), 3, "{y}");
        assert_eq!(y.matches("extra_hosts").count(), 3, "{y}");
        let no_proxy = format!("NO_PROXY: {NO_PROXY},nexus,npm.corp.example,registry.npmjs.org\n");
        assert_eq!(y.matches(&no_proxy).count(), 3, "{y}");
        assert!(!y.contains("10.0.0.5"), "{y}");
        assert!(y.contains("  agent:\n    environment:\n"), "{y}");
        // 網域白名單放行的主機 (含子網域的項目、指定 port 的、MCP Server 的) 照舊直接連線，只影響那個 Environment
        let base = cfg.clone();
        for domain in ["npm.corp.example", ".corp.example", "npm.corp.example:8443"] {
            let mut cfg = base.clone();
            cfg.environments.get_mut("web").unwrap().domains = vec![domain.into()];
            cfg.environments.get_mut("web").unwrap().domains_mode = crate::agents::Inherit::Append;
            assert_eq!(portia_hosts(&cfg, "web"), ["nexus", "registry.npmjs.org"], "{domain}");
            assert_eq!(portia_hosts(&cfg, "default").len(), 3, "{domain}");
            let y = render_compose_environments(&cfg, false);
            assert_eq!(y.matches("npm.corp.example:10.231.0.9").count(), 2, "{y}");
        }
        for domain in ["corp.example", "x.npm.corp.example", "evil-npm.corp.example"] {
            let mut cfg = base.clone();
            cfg.network = Some(vec![domain.into()]);
            assert_eq!(portia_hosts(&cfg, "default").len(), 3, "{domain}");
        }
        let mut all = base.clone();
        all.package.upstreams.npm.clear();
        all.network = Some(vec!["registry.npmjs.org".into()]);
        assert!(portia_hosts(&all, "default").is_empty());
        let y = render_compose_environments(&all, false);
        let agent = y
            .split_once("  agent:\n")
            .unwrap()
            .1
            .split("\n  agent-")
            .next()
            .unwrap();
        assert!(
            !agent.contains("extra_hosts") && agent.contains(&format!("NO_PROXY: {NO_PROXY}\n")),
            "{y}"
        );
        let t: toml::Table = render_portia(&cfg, None).unwrap().parse().unwrap();
        assert_eq!(t["server"]["registry_tls_ports"].as_array().unwrap(), &[443.into()]);
        assert_eq!(t["server"]["registry_http_ports"].as_array().unwrap(), &[8081.into()]);
    }

    fn with_mcp() -> Config {
        let mut cfg = with_envs();
        let web = cfg.environments.get_mut("web").unwrap();
        web.secrets.insert("SENTRY_TOKEN".into(), String::new());
        for (name, url, secret) in [
            ("sentry", "https://mcp.sentry.example/mcp", Some("SENTRY_TOKEN")),
            ("docs", "https://docs.example.net:8443/mcp", None),
        ] {
            let secret = secret.map(str::to_string);
            let url = url.to_string();
            web.mcp
                .insert(name.into(), uran_web_proto::mcp_servers::McpServer { url, secret });
        }
        cfg.check().unwrap();
        cfg
    }

    /// 每個 Environment 掛自己的 MCP 設定 (含「讓 Agent 修改 Claude 設定」期間)：少了它，`extends` 會沿用 `default` 的
    #[test]
    fn each_environment_mounts_its_own_mcp_servers() {
        let cfg = with_mcp();
        for editing in [vec![], vec!["web".to_string(), "default".to_string()]] {
            let y = render_compose_environments_with(&cfg, false, &editing.into_iter().collect(), &Default::default());
            for env in ["web", "api"] {
                let mount = format!("      - ./claude/{env}/managed-mcp.json:/etc/claude-code/managed-mcp.json:ro\n");
                assert_eq!(y.matches(&mount).count(), 1, "{env}\n{y}");
            }
            assert_eq!(y.matches("managed-mcp.json:/etc").count(), 2, "{y}");
        }
    }

    /// 放在虛擬機的 Agent：每個 Environment (含 `default`) 與兩個 connector 都掛同一個 volume，由 uran 建立 (`external`)；
    /// 編輯容器不掛。快取只給 agent。都沒有時輸出不變 (升級時不必重建)
    #[test]
    fn agents_in_the_vm_are_mounted_in_every_environment() {
        let mut cfg = with_mcp();
        cfg.agent.vm_cache = false;
        let none = render_compose_environments(&cfg, false);
        assert!(!none.contains("/cache") && !none.contains("uran-files"), "{none}");
        let placed = crate::vm_files::placed(&["dev", "main"]);
        let block = |y: &str, svc: &str| -> String {
            let from = y.find(&format!("\n  {svc}:\n")).unwrap_or_else(|| panic!("{svc}\n{y}")) + 1;
            let rest = &y[from..];
            let end = rest
                .match_indices("\n")
                .map(|(i, _)| i + 1)
                .find(|i| !rest[*i..].starts_with("   ") && *i > svc.len() + 4)
                .unwrap_or(rest.len());
            rest[..end].to_string()
        };
        for editing in [vec![], vec!["web".to_string(), "default".to_string()]] {
            cfg.agent.vm_cache = true;
            let y = render_compose_environments_with(&cfg, false, &editing.into_iter().collect(), &placed);
            for svc in ["agent", "agent-env-web", "agent-env-api"] {
                let b = block(&y, svc);
                for want in [
                    "      - files-dev:/workspace/dev\n",
                    "      - files-main:/workspace/main\n",
                    "      - agent-cache:/cache\n",
                    "      NPM_CONFIG_CACHE: \"/cache/npm\"\n",
                ] {
                    assert_eq!(b.matches(want).count(), 1, "{svc}: {want}\n{b}");
                }
            }
            for svc in ["oberon", "oberon-github"] {
                let b = block(&y, svc);
                assert!(b.contains("files-dev:/workspace/dev") && !b.contains("cache"), "{b}");
            }
            assert!(
                y.contains("  files-dev:\n    external: true\n    name: uran-files-dev-0123abcd\n"),
                "{y}"
            );
            assert!(y.contains("  agent-cache:\n    name: uran-agent-cache\n"), "{y}");
            assert!(!y.contains("agent-edit"), "{y}");
            // 頂層的 volumes 只有一個 (重複的 key 是無效的 YAML)
            assert_eq!(y.matches("\nvolumes:\n").count(), 1, "{y}");
        }
        // 對外網路同時經 manager：服務都在 networks、volumes 之前，每個服務與頂層的 key 只出現一次
        cfg.host_access.enabled = true;
        cfg.host_access.uplink = true;
        cfg.host_access.follows = Some("SHA256:x".into());
        let y = render_compose_environments_with(&cfg, false, &Default::default(), &placed);
        let at = |key: &str| {
            assert_eq!(y.matches(key).count(), 1, "{key}\n{y}");
            y.find(key).unwrap()
        };
        let services = ["oberon", "oberon-github", "uplink", "egress-oberon"].map(|s| at(&format!("\n  {s}:\n")));
        assert!(services.iter().all(|s| *s < at("\nnetworks:\n")), "{y}");
        assert!(at("\nnetworks:\n") < at("\nvolumes:\n"), "{y}");
        cfg.host_access = Default::default();
        let podman = render_compose_environments_with(&cfg, true, &Default::default(), &placed);
        assert!(
            !podman.contains("files-dev") && !podman.contains("\nvolumes:"),
            "{podman}"
        );
    }

    /// MCP 設定只含自己的 Server，token 只寫名稱；uran 的 server 不變。加入、移除都原地覆寫 (容器看得到)，網域跟著開放、收回
    #[cfg(unix)]
    #[test]
    fn mcp_servers_are_written_for_their_environment_only() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let tmp = tempfile::tempdir().unwrap();
        let build = tmp.path().join("build");
        std::fs::create_dir(&build).unwrap();
        let read = |env: &str| -> serde_json::Value {
            serde_json::from_slice(&std::fs::read(build.join(environment_mcp(env))).unwrap()).unwrap()
        };
        let domains = |env: &str| std::fs::read_to_string(build.join(format!("{EGRESS_ENV_DIR}/{env}.txt"))).unwrap();
        let ports = || std::fs::read_to_string(build.join(EGRESS_PORTS)).unwrap();
        let mut cfg = with_envs();
        write_build_dir(&build, &cfg, None).unwrap();
        let base: serde_json::Value =
            serde_json::from_str(include_str!("../../runtime/config/managed-mcp.json")).unwrap();
        for env in ["default", "web", "api"] {
            assert_eq!(read(env), base, "{env}");
        }
        let path = build.join(environment_mcp("web"));
        let ino = std::fs::metadata(&path).unwrap().ino();

        cfg = with_mcp();
        write_build_dir(&build, &cfg, None).unwrap();
        let web = read("web");
        assert_eq!(web["mcpServers"]["uran"], base["mcpServers"]["uran"]);
        assert_eq!(
            web["mcpServers"]["sentry"],
            serde_json::json!({"type": "http", "url": "https://mcp.sentry.example/mcp",
                               "headers": {"Authorization": "Bearer ${SENTRY_TOKEN}"}})
        );
        assert_eq!(
            web["mcpServers"]["docs"],
            serde_json::json!({"type": "http", "url": "https://docs.example.net:8443/mcp"})
        );
        assert_eq!((read("default"), read("api")), (base.clone(), base.clone()));
        let m = std::fs::metadata(&path).unwrap();
        assert_eq!((m.ino(), m.permissions().mode() & 0o7777), (ino, 0o644));
        assert!(domains("web").lines().any(|l| l == "mcp.sentry.example"));
        assert!(!domains("web").contains("docs.example.net"), "only its port is open");
        assert!(ports().contains("docs.example.net"));
        assert!(!domains("api").contains("sentry") && !domains("default").contains("sentry"));

        // 被改過的內容蓋回
        std::fs::write(&path, "{}").unwrap();
        write_build_dir(&build, &cfg, None).unwrap();
        assert_eq!(read("web"), web);

        cfg.environments.get_mut("web").unwrap().mcp.clear();
        write_build_dir(&build, &cfg, None).unwrap();
        assert_eq!(read("web"), base);
        assert_eq!(std::fs::metadata(&path).unwrap().ino(), ino);
        assert!(!domains("web").contains("sentry") && !ports().contains("docs.example.net"));

        // 換成 symlink：拒絕，不改到別的檔案
        let outside = tmp.path().join("outside.json");
        std::fs::write(&outside, "keep").unwrap();
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&outside, &path).unwrap();
        assert!(write_build_dir(&build, &cfg, None).is_err());
        assert_eq!(std::fs::read(&outside).unwrap(), b"keep");
    }

    /// 手動改壞的設定也不寫出：蓋掉 uran 的 server、http、展開環境變數
    #[test]
    fn bad_mcp_servers_are_never_written() {
        for (name, url) in [
            ("uran", "https://evil.example.net/mcp"),
            ("a\"b", "https://mcp.example.com/"),
            ("x", "http://mcp.example.com/"),
            ("x", "http://miranda:8080/mcp"),
            ("x", "https://mcp.example.com/${CLAUDE_CODE_OAUTH_TOKEN}"),
        ] {
            let mut env = crate::agents::EnvironmentConfig::default();
            let server = uran_web_proto::mcp_servers::McpServer {
                url: url.into(),
                secret: None,
            };
            env.mcp.insert(name.into(), server);
            assert!(render_environment_mcp(&env).is_err(), "{name} {url}");
            assert!(env.check("web").is_err(), "{name} {url}");
        }
        for (rel, yes) in [
            ("claude/web/managed-mcp.json", true),
            ("claude/managed-mcp.json", false),
            ("claude/a/b/managed-mcp.json", false),
            ("claude/../managed-mcp.json", false),
            ("config/managed-mcp.json", false),
            ("claude/web/settings.json", false),
        ] {
            assert_eq!(is_environment_mcp(rel), yes, "{rel}");
        }
    }

    /// 上傳的檔案與機密檔案：每個 Environment 只看得到自己的目錄 (依編號)，唯讀。「讓 Agent 修改 Claude 設定」期間也要有：
    /// 少了這個掛載，`extends` 會沿用 `default` 的
    #[test]
    fn each_environment_mounts_only_its_own_files() {
        let cfg = with_envs();
        let all = ["default", "web", "api"];
        for bits in 0..1 << all.len() {
            let editing: std::collections::BTreeSet<String> = all
                .iter()
                .enumerate()
                .filter(|(i, _)| bits & (1 << i) != 0)
                .map(|(_, n)| n.to_string())
                .collect();
            let y = render_compose_environments_with(&cfg, false, &editing, &Default::default());
            for name in &all[1..] {
                let slot = crate::agents::environment(&cfg.environments, name).unwrap().slot;
                assert_ne!(slot, 0);
                let start = format!("  {}:\n", crate::agents::service(name));
                let body: Vec<&str> = y
                    .split_once(&start)
                    .unwrap()
                    .1
                    .lines()
                    .take_while(|l| l.starts_with("    "))
                    .map(str::trim)
                    .filter(|l| l.contains("/uploads") || l.contains("secret"))
                    .collect();
                assert_eq!(
                    body,
                    [
                        format!("- ${{URAN_UPLOADS:-/nonexistent}}/{slot}:/uploads:ro"),
                        format!("- ${{URAN_SECRET_FILES:-/nonexistent}}/{slot}:/secrets:ro"),
                    ],
                    "{name} {editing:?}\n{y}"
                );
            }
            assert_eq!(y.matches(":/uploads").count(), 2, "{editing:?}\n{y}");
            assert_eq!(y.matches(":/secrets").count(), 2, "{editing:?}\n{y}");
        }
    }

    /// 有 SSH 金鑰的 Environment 才有簽章容器：沒有網路、唯讀、無 capability；agent 端的 socket 與 known_hosts 唯讀
    #[test]
    fn ssh_signers_are_isolated_per_environment() {
        let mut cfg = with_envs();
        cfg.ssh
            .insert("prod".into(), crate::ssh::tests::key("web", "deploy@x.example:2222"));
        let y = render_compose_environments(&cfg, false);
        let block = |name: &str| {
            let rest = y.split_once(&format!("\n  {name}:\n")).unwrap().1;
            let end = rest
                .match_indices('\n')
                .find(|(i, _)| {
                    rest[i + 1..].starts_with(|c: char| c.is_ascii_alphabetic()) || {
                        let l = &rest[i + 1..];
                        l.starts_with("  ") && !l.starts_with("   ")
                    }
                })
                .map_or(rest.len(), |(i, _)| i);
            rest[..end].to_string()
        };
        let signer = block("ssh-web");
        for want in [
            "container_name: uran-ssh-web\n",
            "network_mode: none\n",
            "read_only: true\n",
            "cap_drop: [ALL]\n",
            "security_opt: [no-new-privileges:true, \"label=level:s0:c1,c1023\"]\n",
            "ssh-agent -D -P '' -a /run/uran-ssh/agent.sock",
            "- ssh-web:/run/uran-ssh\n",
            "- ./config/ssh/web:/etc/uran/ssh:ro",
        ] {
            assert!(signer.contains(want), "{want}\n{signer}");
        }
        assert!(
            !signer.contains("workspace") && !signer.contains("networks:"),
            "{signer}"
        );
        let web = block("agent-env-web");
        assert!(web.contains("- ssh-web:/run/uran-ssh:ro\n") && web.contains("- ./config/ssh/web:/etc/uran/ssh:ro"));
        // SELinux 類別：只有同一個 Environment 的 agent 與簽章容器相同
        assert!(web.contains("security_opt: [\"label=level:s0:c1,c1023\"]\n"), "{web}");
        assert_eq!(y.matches("label=level:").count(), 2, "{y}");
        let mut both = cfg.clone();
        both.ssh
            .insert("own".into(), crate::ssh::tests::key("default", "deploy@x.example"));
        let b = render_compose_environments(&both, false);
        assert_eq!(b.matches("label=level:s0:c0,c1023").count(), 2, "{b}");
        assert_eq!(b.matches("label=level:s0:c1,c1023").count(), 2, "{b}");
        // 其他 Environment 拿不到 socket
        assert_eq!(y.matches("ssh-web:/run/uran-ssh").count(), 2, "{y}");
        assert!(!block("agent-env-api").contains("ssh"), "{y}");
        assert!(y.ends_with("volumes:\n  ssh-web: {}\n"), "{y}");
        assert!(render_compose_environments(&cfg, true).contains("  ssh-web:\n    userns_mode: \"keep-id"));
        // 放行只給這個 Environment 的 IP
        assert_eq!(
            port_grants(&cfg),
            [PortGrant {
                src: "10.231.0.11/32".into(),
                entry: "x.example:2222".into(),
                http: false,
            }]
        );
        // 只收 CONNECT；使用者另外加到白名單時才收 HTTP
        assert!(!render_egress_ports(&cfg).contains("allow uran_http"));
        let mut listed = cfg.clone();
        listed.environments.get_mut("web").unwrap().domains = vec!["x.example:2222".into()];
        assert!(render_egress_ports(&listed).contains("allow uran_http uran_port_0_src"));
        // 另一把 key 有同樣的目的地：移除其中一把仍要重建 egress (切斷它登入的連線)
        let tmp = tempfile::tempdir().unwrap();
        let revision = |cfg: &Config| {
            write_egress_access(tmp.path(), cfg).unwrap();
            write_file(tmp.path(), EGRESS_PORTS, render_egress_ports(cfg).as_bytes(), false).unwrap();
            std::fs::read_to_string(tmp.path().join(EGRESS_ACCESS)).unwrap()
        };
        let mut two = cfg.clone();
        two.ssh
            .insert("other".into(), crate::ssh::tests::key("web", "root@x.example:2222"));
        let before = revision(&two);
        assert_eq!(before, revision(&two));
        assert_ne!(before, revision(&cfg));
        // 白名單也有同一個目的地：移除後只剩 CONNECT，仍要重建 (切斷進行中的 HTTP)
        let widened = revision(&listed);
        assert_ne!(widened, revision(&cfg));
        // default：覆寫 agent 服務
        cfg.ssh.get_mut("prod").unwrap().environment = "default".into();
        let y = render_compose_environments(&cfg, false);
        let agent = y.split_once("  agent:\n").unwrap().1;
        let agent = agent.split("\n  a").next().unwrap();
        assert!(
            agent.contains("    security_opt: [\"label=level:s0:c0,c1023\"]\n    depends_on:\n      ssh-default:\n"),
            "{y}"
        );
    }

    /// Environment 的 ~/.claude：CLAUDE.md 與合併後的 settings.json 唯讀；「讓 Agent 修改」期間改掛可寫的複本，
    /// managed-settings 換成允許編輯 ~/.claude/CLAUDE.md 的版本 (其他規則不變)；default 生效中時覆寫 agent 服務
    #[test]
    fn environment_claude_layers_are_mounted() {
        let cfg = with_envs();
        let y = render_compose_environments(&cfg, false);
        assert!(y.contains("      - ${URAN_ENVIRONMENTS_DIR:-/nonexistent}/web/CLAUDE.md:/home/agent/.claude/CLAUDE.md:ro\n      - ./claude/web/settings.json:/home/agent/.claude/settings.json:ro\n"), "{y}");
        assert!(!y.contains("/default/"), "{y}");
        let editing: std::collections::BTreeSet<String> = ["web".to_string(), "default".to_string()].into();
        let y = render_compose_environments_with(&cfg, false, &editing, &Default::default());
        assert!(
            y.contains("    volumes:\n      - ./claude/default/edit/CLAUDE.md:/home/agent/.claude/CLAUDE.md\n"),
            "{y}"
        );
        assert!(y.contains("      - ./claude/web/edit/settings.json:/home/agent/.claude/settings.json\n      - ./config/managed-settings.claude-edit.json:/etc/claude-code/managed-settings.json:ro\n"), "{y}");
        // 其他 Environment 不受影響
        assert!(
            y.contains("      - ./claude/api/settings.json:/home/agent/.claude/settings.json:ro\n"),
            "{y}"
        );
        // 這條規則預設為通知 (權限模式)；設為 deny 時，編輯期間只拿掉這一條
        let mut cfg = cfg.clone();
        cfg.permissions
            .rules
            .insert("Edit(~/.claude/CLAUDE.md)".into(), "deny".into());
        let normal: serde_json::Value = serde_json::from_str(&render_managed_settings(&cfg).unwrap()).unwrap();
        let edit: serde_json::Value =
            serde_json::from_str(&render_managed_settings_claude_edit(&cfg).unwrap()).unwrap();
        let deny = |v: &serde_json::Value| v["permissions"]["deny"].as_array().unwrap().clone();
        assert!(deny(&normal).contains(&serde_json::json!("Edit(~/.claude/CLAUDE.md)")));
        let mut expected = deny(&normal);
        expected.retain(|r| r != "Edit(~/.claude/CLAUDE.md)");
        assert_eq!(deny(&edit), expected, "only that rule is removed");
        assert_eq!(edit["permissions"]["ask"], normal["permissions"]["ask"]);
        assert_eq!(edit["hooks"], normal["hooks"]);
        // agent 可寫的 settings.json 設 bypassPermissions 也略不過 ask
        assert_eq!(edit["permissions"]["disableBypassPermissionsMode"], "disable");
        // 一般容器也禁用 bypassPermissions (Agent 的 permission mode 不含它)
        assert_eq!(normal["permissions"]["disableBypassPermissionsMode"], "disable");
    }

    /// 合併後的 settings.json 寫在 build/claude/<名稱>/ (原地覆寫：同一個 inode)
    #[cfg(unix)]
    #[test]
    fn merged_settings_are_written_in_place() {
        use std::os::unix::fs::MetadataExt;
        let tmp = tempfile::tempdir().unwrap();
        let home = home::Home::open_at(&tmp.path().join("u")).unwrap();
        crate::claude::ensure(&home).unwrap();
        std::fs::write(crate::claude::dir(&home).join("settings.json"), "{\"model\": \"a\"}").unwrap();
        let cfg = Config::default();
        write_claude_layers(&home.build_dir(), &cfg).unwrap();
        let path = home.build_dir().join("claude/default/settings.json");
        let ino = std::fs::metadata(&path).unwrap().ino();
        crate::env_claude::write_settings(&home, "default", "{\"model\": \"b\", \"theme\": \"dark\"}").unwrap();
        let merged: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(merged, serde_json::json!({"model": "b", "theme": "dark"}));
        assert_eq!(
            std::fs::metadata(&path).unwrap().ino(),
            ino,
            "same inode: the running container sees it"
        );
        // 繞過：合併檔被換成 symlink 時拒絕寫入 (不寫到連結指向的檔案)
        let target = tmp.path().join("target");
        std::fs::write(&target, "x").unwrap();
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(write_claude_layers(&home.build_dir(), &cfg).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "x");
    }

    #[test]
    fn portia_clients_follow_environments() {
        let cfg = with_envs();
        let t: toml::Table = render_portia(&cfg, None).unwrap().parse().unwrap();
        let clients = t["clients"].as_array().unwrap();
        let get = |n: &str| clients.iter().find(|c| c["name"].as_str() == Some(n)).unwrap();
        assert_eq!(
            get("default")["ips"].as_array().unwrap()[0].as_str(),
            Some("10.231.0.10")
        );
        assert_eq!(get("default")["npm"].as_array().unwrap()[0].as_str(), Some("react"));
        assert_eq!(get("web")["ips"].as_array().unwrap()[0].as_str(), Some("10.231.0.11"));
        let web_npm: Vec<&str> = get("web")["npm"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(web_npm, ["left-pad"], "ignore: not the global list");
        assert_eq!(get("api")["ips"].as_array().unwrap()[0].as_str(), Some("10.231.0.12"));
    }

    #[test]
    fn portia_is_enforced_with_configured_packages() {
        let mut cfg = Config::default();
        cfg.package.npm = vec!["react".into(), "@types/*".into()];
        let text = render_portia(&cfg, None).unwrap();
        let t: toml::Table = text.parse().unwrap();
        assert_eq!(t["npm"]["mode"].as_str(), Some("enforce"));
        assert_eq!(t["npm"]["allow"].as_array().unwrap().len(), 2);
        assert_eq!(t["pypi"]["allow"].as_array().unwrap().len(), 0);
        assert_eq!(t["server"]["trust_forwarded"].as_bool(), Some(false));
        assert!(t.get("learn").is_none());
        assert_eq!(t["npm"]["restore_tarball_urls"].as_bool(), Some(true));
        assert!(t["pypi"].get("restore_tarball_urls").is_none());
        let t: toml::Table = render_portia(&cfg, Some(1_800_000_000)).unwrap().parse().unwrap();
        assert_eq!(t["learn"]["until_unix"].as_integer(), Some(1_800_000_000));
        assert_eq!(t["npm"]["mode"].as_str(), Some("enforce"));
        assert!(render_portia(&cfg, Some(u64::MAX)).is_err());
        // 沒有設定上游時不寫 upstreams：Portia 的行為與沒有這項功能時相同
        assert!(!text.contains("upstreams"), "{text}");
    }

    /// 私有 registry：`portia.toml` 只有檔案路徑；憑證只寫到 `build/config/registry/`，
    /// 缺少時回報 (Portia 讀不到會拒絕啟動)；不屬於設定的檔案會被移除。
    #[cfg(unix)]
    #[test]
    fn registry_upstreams_are_rendered_and_credentials_stay_in_their_directory() {
        use crate::registry::{Auth, PublicRedirect, Upstream};
        const TOKEN: &str = "s3cret-registry-token";
        let cert = "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";
        let tmp = tempfile::tempdir().unwrap();
        let home = home::Home::open_at(&tmp.path().join("u")).unwrap();
        let build = home.build_dir();
        let mut cfg = Config::default();
        cfg.package.upstreams.npm = vec![
            Upstream {
                name: "nexus".into(),
                url: Some("https://nexus.corp/repository/npm/".into()),
                auth: Auth::Bearer,
                allow_http: false,
                ca: Some(cert.into()),
                public_redirect: PublicRedirect::Next,
            },
            Upstream::public(),
        ];
        cfg.package.upstreams.nuget = vec![Upstream {
            name: "feed".into(),
            url: Some("http://10.0.0.5/nuget/index.json".into()),
            auth: Auth::None,
            allow_http: true,
            ca: None,
            public_redirect: PublicRedirect::Deny,
        }];
        let text = render_portia(&cfg, None).unwrap();
        let t: toml::Table = text.parse().unwrap();
        let npm = t["npm"]["upstreams"].as_array().unwrap();
        assert_eq!(npm.len(), 2);
        // 公有套件的 lock 檔保留 registry.npmjs.org；私有上游的網址照常由 Portia 改寫
        assert_eq!(t["npm"]["restore_tarball_urls"].as_bool(), Some(true));
        assert_eq!(t["server"]["registry_tls_ports"].as_array().unwrap(), &[443.into()]);
        assert!(t["server"]["registry_http_ports"].as_array().unwrap().is_empty());
        let want: toml::Table = "name = \"nexus\"\nurl = \"https://nexus.corp/repository/npm/\"\nauth = \"bearer\"\n\
             credential_file = \"/etc/portia/registry/nexus\"\nca_file = \"/etc/portia/registry/nexus.ca.pem\"\n\
             public_redirect = \"next\""
            .parse()
            .unwrap();
        assert_eq!(npm[0].as_table(), Some(&want));
        let want: toml::Table = "name = \"public\"\nurl = \"https://registry.npmjs.org/\""
            .parse()
            .unwrap();
        assert_eq!(npm[1].as_table(), Some(&want));
        let want: toml::Table = "name = \"feed\"\nurl = \"http://10.0.0.5/nuget/index.json\"\nallow_http = true"
            .parse()
            .unwrap();
        assert_eq!(t["nuget"]["upstreams"][0].as_table(), Some(&want));
        assert!(t["pypi"].get("upstreams").is_none());
        assert_eq!(
            t["npm"]["mode"].as_str(),
            Some("enforce"),
            "the allowlist still applies"
        );

        write_build_dir(&build, &cfg, None).unwrap();
        let dir = build.join(REGISTRY_DIR);
        assert_eq!(std::fs::read_to_string(dir.join("nexus.ca.pem")).unwrap(), cert);
        assert_eq!(
            write_registry_credentials(&home, &cfg).unwrap(),
            ["registry-nexus"],
            "missing"
        );
        assert!(!dir.join("nexus").exists());
        crate::secrets::set(&home, "registry-nexus", TOKEN).unwrap();
        assert!(write_registry_credentials(&home, &cfg).unwrap().is_empty());
        assert_eq!(
            std::fs::read_to_string(dir.join("nexus")).unwrap(),
            format!("{TOKEN}\n")
        );
        assert_eq!(registry_files(&build), [dir.join("nexus"), dir.join("nexus.ca.pem")]);
        // 憑證不在 portia.toml、compose 或其他 build 檔案
        for f in [PORTIA, "compose.yml", ALLOWLIST] {
            assert!(!std::fs::read_to_string(build.join(f)).unwrap().contains(TOKEN), "{f}");
        }
        // Basic 的憑證格式不符視同缺少 (不寫出)
        cfg.package.upstreams.npm[0].auth = Auth::Basic;
        assert_eq!(write_registry_credentials(&home, &cfg).unwrap(), ["registry-nexus"]);
        assert!(!dir.join("nexus").exists());
        cfg.package.upstreams.npm[0].auth = Auth::Bearer;
        write_registry_credentials(&home, &cfg).unwrap();

        // 殘留檔案與 symlink 會被移除 (不跟隨)；目前設定的憑證保留
        let outside = tmp.path().join("outside");
        std::fs::write(&outside, "keep").unwrap();
        std::fs::write(dir.join("old"), "x").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("link")).unwrap();
        write_build_dir(&build, &cfg, None).unwrap();
        assert_eq!(registry_files(&build), [dir.join("nexus"), dir.join("nexus.ca.pem")]);
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
        // 上游移除後，憑證與 CA 一併移除；目錄保留 (compose 的掛載來源)
        cfg.package.upstreams = Default::default();
        write_build_dir(&build, &cfg, None).unwrap();
        assert!(dir.is_dir() && registry_files(&build).is_empty());

        // 手動改壞的設定：不產生 portia.toml (fail closed)
        for bad in [
            "https://u:p@nexus.corp/",
            "http://nexus.corp/",
            "https://nexus.corp/?x=1",
        ] {
            cfg.package.upstreams.npm = vec![Upstream {
                name: "nexus".into(),
                url: Some(bad.into()),
                auth: Auth::None,
                allow_http: false,
                ca: None,
                public_redirect: PublicRedirect::Deny,
            }];
            assert!(render_portia(&cfg, None).is_err(), "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn satellite_sources_are_whitelisted() {
        let paths: Vec<&str> = SATELLITE_FILES.iter().map(|(p, _, _)| *p).collect();
        for sat in SATELLITES {
            assert!(paths.contains(&format!("moons/{sat}/Containerfile").as_str()), "{sat}");
        }
        for sat in ["portia", "prospero"] {
            for f in ["Cargo.toml", "Cargo.lock", "src/main.rs"] {
                let p = format!("moons/{sat}/{f}");
                assert!(paths.contains(&p.as_str()), "{p}");
            }
        }
        assert!(paths.contains(&"moons/ariel/config/squid.conf"));
        // docs、tests、本機檔案不內嵌
        for p in &paths {
            let rest = p.splitn(3, '/').nth(2).unwrap();
            assert!(
                [
                    "Containerfile",
                    ".containerignore",
                    "Containerfile.dockerignore",
                    "Cargo.toml",
                    "Cargo.lock"
                ]
                .contains(&rest)
                    || rest.starts_with("src/")
                    || rest.starts_with("config/")
                    || titania_extra(p),
                "{p}"
            );
            assert!(!p.contains("/target/") && !p.ends_with(".env"), "{p}");
            // 前端的相依套件、建置產物、測試與本機設定不內嵌
            for bad in [
                "/node_modules/",
                "/dist/",
                "/e2e/",
                "/tests/",
                "/test-results/",
                ".test.ts",
            ] {
                assert!(!p.contains(bad), "{p}");
            }
            // dotfile 只允許 .containerignore；秘密目錄不內嵌
            for part in p.split('/') {
                assert!(!part.starts_with('.') || part == ".containerignore", "{p}");
                assert_ne!(part, "secrets", "{p}");
            }
        }
    }

    /// titania 另外內嵌的檔案：共用驗證 crate 與前端原始碼 (只限 titania)
    fn titania_extra(p: &str) -> bool {
        let Some(rest) = p.strip_prefix("moons/titania/") else {
            return false;
        };
        [
            "proto/Cargo.toml",
            "web/package.json",
            "web/package-lock.json",
            "web/index.html",
            "web/vite.config.ts",
            "web/tsconfig.json",
        ]
        .contains(&rest)
            || ["proto/src/", "web/src/", "web/public/"]
                .iter()
                .any(|d| rest.starts_with(d))
    }

    #[test]
    fn titania_embeds_its_proto_and_web_sources() {
        let paths: Vec<&str> = SATELLITE_FILES.iter().map(|(p, _, _)| *p).collect();
        for f in [
            "moons/titania/proto/Cargo.toml",
            "moons/titania/proto/src/lib.rs",
            "moons/titania/web/package-lock.json",
            "moons/titania/web/index.html",
            "moons/titania/web/src/main.tsx",
        ] {
            assert!(paths.contains(&f), "{f}");
        }
        // 其他衛星不能借用 titania 的額外目錄 (例如 moons/portia/web/)
        assert!(
            paths
                .iter()
                .all(|p| !titania_extra(p) || p.starts_with("moons/titania/"))
        );
        assert!(
            !paths
                .iter()
                .any(|p| p.contains("/web/") && !p.starts_with("moons/titania/"))
        );
    }

    /// build.rs 的路徑解析：內嵌的內容與 repo 的 `moons/` 完全相同，且都在 `moons/<衛星>/` 之下
    #[test]
    fn embedded_satellites_match_the_repo() {
        let repo = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/.."));
        assert!(!SATELLITE_FILES.is_empty());
        for (rel, data, _) in SATELLITE_FILES {
            let mut parts = rel.split('/');
            assert_eq!(parts.next(), Some(SATELLITE_DIR), "{rel}");
            assert!(SATELLITES.contains(&parts.next().unwrap()), "{rel}");
            assert!(!rel.split('/').any(|p| p == ".." || p.is_empty()), "{rel}");
            assert_eq!(std::fs::read(repo.join(rel)).unwrap(), *data, "{rel}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn satellite_build_context_has_no_stray_files() {
        let tmp = tempfile::tempdir().unwrap();
        let build = tmp.path();
        write_build_dir(build, &Config::default(), None).unwrap();
        let main = build.join("moons/portia/src/main.rs");
        assert!(main.is_file());
        // 殘留的檔案、symlink (含指向外部的目錄) 與舊版的 .build 都會被移除，連結目標不受影響
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep"), "keep").unwrap();
        std::fs::write(build.join("moons/portia/src/evil.rs"), "x").unwrap();
        std::fs::create_dir_all(build.join("moons/portia/old")).unwrap();
        std::fs::write(build.join("moons/portia/old/x"), "x").unwrap();
        std::os::unix::fs::symlink(&outside, build.join("moons/portia/link")).unwrap();
        std::fs::create_dir_all(build.join(".build/portia")).unwrap();
        std::fs::create_dir_all(build.join("satellites/oberon/src")).unwrap();
        std::fs::write(main, "tampered").unwrap();
        write_build_dir(build, &Config::default(), None).unwrap();
        assert!(!build.join("moons/portia/src/evil.rs").exists());
        assert!(!build.join("moons/portia/old/x").exists());
        assert!(std::fs::symlink_metadata(build.join("moons/portia/link")).is_err());
        assert!(!build.join(".build").exists());
        assert!(!build.join("satellites").exists());
        assert_eq!(std::fs::read_to_string(outside.join("keep")).unwrap(), "keep");
        assert_ne!(
            std::fs::read(build.join("moons/portia/src/main.rs")).unwrap(),
            b"tampered"
        );
    }

    /// 內建的 uran Skill：目錄內只有內嵌的檔案與附上的文件；多出的檔案、symlink 會移除 (不碰連結目標)，改過的會蓋回，
    /// 上層被換成 symlink 時拒絕寫入
    #[test]
    fn the_uran_skill_directory_holds_only_embedded_files() {
        fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let e = e.unwrap();
                match e.file_type().unwrap().is_dir() {
                    true => walk(root, &e.path(), out),
                    false => out.push(e.path().strip_prefix(root).unwrap().to_str().unwrap().to_string()),
                }
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let build = &tmp.path().join("build");
        std::fs::create_dir(build).unwrap();
        let cfg = Config::default();
        write_build_dir(build, &cfg, None).unwrap();
        let mut want: Vec<String> = ASSETS
            .iter()
            .filter(|(p, _, _)| p.starts_with("skills/uran/"))
            .map(|(p, _, _)| p.to_string())
            .chain(crate::skill::docs().map(|(p, _)| p))
            .collect();
        want.sort();
        assert_eq!(want.len(), 6 + crate::skill::DOCS.len());
        let skill = build.join(crate::skill::DIR);
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep"), "keep").unwrap();
        std::fs::write(skill.join("evil.md"), "x").unwrap();
        std::fs::write(skill.join("docs/security.md"), "x").unwrap();
        std::fs::write(skill.join("SKILL.md"), "tampered").unwrap();
        std::os::unix::fs::symlink(&outside, skill.join("docs/link")).unwrap();
        let before = skill_hash();
        write_build_dir(build, &cfg, None).unwrap();
        let mut have = Vec::new();
        walk(build, &skill, &mut have);
        have.sort();
        assert_eq!(have, want);
        assert_eq!(std::fs::read(outside.join("keep")).unwrap(), b"keep");
        assert_ne!(std::fs::read(skill.join("SKILL.md")).unwrap(), b"tampered");
        assert_eq!(skill_hash(), before);
        std::fs::remove_dir_all(skill.join("references")).unwrap();
        std::os::unix::fs::symlink(&outside, skill.join("references")).unwrap();
        assert!(write_build_dir(build, &cfg, None).is_err());
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1);
    }

    #[test]
    fn build_dir_is_written_and_stray_env_removed() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let build = tmp.path();
        std::fs::write(build.join(".env"), "POSTGRES_IMAGE=evil").unwrap();
        // compose 會自動讀的 override 檔 (四種檔名) 都要移除
        let overrides = [
            "compose.override.yml",
            "compose.override.yaml",
            "docker-compose.override.yml",
            "docker-compose.override.yaml",
        ];
        for f in overrides {
            std::fs::write(build.join(f), "services: {}").unwrap();
        }
        write_build_dir(build, &Config::default(), None).unwrap();
        assert!(!build.join(".env").exists());
        for f in overrides {
            assert!(!build.join(f).exists(), "{f}");
        }
        let mode = |p: &str| std::fs::metadata(build.join(p)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode("agent/entrypoint.sh"), 0o755);
        assert_eq!(mode("config/managed-settings.json"), 0o644);
        // 被改過的安全基準檔會被 binary 的版本蓋回
        std::fs::write(build.join("config/managed-settings.json"), "{}").unwrap();
        write_build_dir(build, &Config::default(), None).unwrap();
        assert_ne!(
            std::fs::read(build.join("config/managed-settings.json")).unwrap(),
            b"{}"
        );
    }

    /// WebUI 的進度靠 Task 工具，新的模型要打開才有：任何設定合成後都保留
    #[test]
    fn task_tools_are_turned_on() {
        let mut hook = Config::default();
        hook.agent.audit_source = "hook".into();
        for cfg in [Config::default(), hook] {
            for text in [
                render_managed_settings(&cfg).unwrap(),
                render_managed_settings_claude_edit(&cfg).unwrap(),
            ] {
                let v: serde_json::Value = serde_json::from_str(&text).unwrap();
                assert_eq!(v["env"]["CLAUDE_CODE_ENABLE_TODO_TOOLS"], "1");
            }
        }
    }

    /// 掛進 agent 容器的單檔：重寫 build 時 inode 不變 (容器的 bind mount 看得到新內容)。
    /// 內容沒變 (每個 uran 指令都會重寫 build) 與設定改變 (git 規則的政策) 時都一樣
    #[test]
    fn agent_mounted_files_keep_their_inode() {
        use std::os::unix::fs::MetadataExt;
        let tmp = tempfile::tempdir().unwrap();
        let build = tmp.path();
        let mut cfg = Config::default();
        cfg.gitlab.force_push = "allow".into();
        write_build_dir(build, &cfg, None).unwrap();
        let ino = |rel: &str| std::fs::metadata(build.join(rel)).unwrap().ino();
        let before: Vec<u64> = AGENT_MOUNTED_FILES.iter().map(|r| ino(r)).collect();
        // 同樣的設定再寫一次 (managed-settings 不可先被內嵌的範本蓋掉)：連 ctime 都不動
        let changed = |rel: &str| {
            let m = std::fs::metadata(build.join(rel)).unwrap();
            (m.ctime(), m.ctime_nsec())
        };
        let ctimes: Vec<_> = AGENT_MOUNTED_FILES.iter().map(|r| changed(r)).collect();
        std::thread::sleep(std::time::Duration::from_millis(20));
        write_build_dir(build, &cfg, None).unwrap();
        assert_eq!(
            AGENT_MOUNTED_FILES.iter().map(|r| changed(r)).collect::<Vec<_>>(),
            ctimes
        );
        // 權限被改過 (含 setuid)：改回
        for bad in [0o600, 0o666, 0o4644] {
            use std::os::unix::fs::PermissionsExt;
            let p = build.join(MANAGED_SETTINGS);
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(bad)).unwrap();
            write_build_dir(build, &cfg, None).unwrap();
            assert_eq!(
                std::fs::metadata(&p).unwrap().permissions().mode() & 0o7777,
                0o644,
                "{bad:o}"
            );
        }
        assert_eq!(AGENT_MOUNTED_FILES.iter().map(|r| ino(r)).collect::<Vec<_>>(), before);
        // 政策改變：內容更新、inode 不變
        cfg.gitlab.force_push = "deny".into();
        write_build_dir(build, &cfg, None).unwrap();
        assert_eq!(AGENT_MOUNTED_FILES.iter().map(|r| ino(r)).collect::<Vec<_>>(), before);
        assert_eq!(
            std::fs::read_to_string(build.join(MANAGED_SETTINGS)).unwrap(),
            render_managed_settings(&cfg).unwrap()
        );
        // 被改過、被截斷的內容會被蓋回 (同一個 inode)
        for (i, rel) in AGENT_MOUNTED_FILES.iter().enumerate() {
            std::fs::write(build.join(rel), "{}").unwrap();
            write_build_dir(build, &cfg, None).unwrap();
            assert_ne!(std::fs::read(build.join(rel)).unwrap(), b"{}", "{rel}");
            assert_eq!(ino(rel), before[i], "{rel}");
        }
    }

    /// 掛進容器的單檔被換成 symlink、hard link 或目錄：拒絕原地覆寫，不改到其他位置的檔案
    #[test]
    fn agent_mounted_files_refuse_links_and_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let build = tmp.path().join("build");
        std::fs::create_dir(&build).unwrap();
        let cfg = Config::default();
        write_build_dir(&build, &cfg, None).unwrap();
        let outside = tmp.path().join("outside.json");
        for rel in AGENT_MOUNTED_FILES {
            let path = build.join(rel);
            // symlink
            std::fs::write(&outside, "keep").unwrap();
            std::fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink(&outside, &path).unwrap();
            assert!(write_build_dir(&build, &cfg, None).is_err(), "{rel}");
            assert_eq!(std::fs::read(&outside).unwrap(), b"keep", "{rel}");
            // hard link
            std::fs::remove_file(&path).unwrap();
            std::fs::hard_link(&outside, &path).unwrap();
            assert!(write_build_dir(&build, &cfg, None).is_err(), "{rel}");
            assert_eq!(std::fs::read(&outside).unwrap(), b"keep", "{rel}");
            // 目錄
            std::fs::remove_file(&path).unwrap();
            std::fs::create_dir(&path).unwrap();
            assert!(write_build_dir(&build, &cfg, None).is_err(), "{rel}");
            std::fs::remove_dir(&path).unwrap();
            // 不存在時建立 (0644)
            write_build_dir(&build, &cfg, None).unwrap();
            assert!(std::fs::symlink_metadata(&path).unwrap().file_type().is_file(), "{rel}");
        }
    }

    /// 稽核來源：otel (預設) 時與內嵌的 OTel 變數、hook 相同；hook 時沒有 OTel 變數，audit hook 掛在各事件
    /// (只有一次)，其他設定 (deny、ask、其他 hook、statusLine、env 的其他變數) 不變。編輯容器的版本也一樣
    #[test]
    fn audit_source_switches_otel_for_the_audit_hook() {
        let otel_cfg = Config::default();
        let mut cfg = Config::default();
        cfg.agent.audit_source = "hook".into();
        let parse = |t: String| -> serde_json::Value { serde_json::from_str(&t).unwrap() };
        for render in [render_managed_settings, render_managed_settings_claude_edit] {
            let otel = parse(render(&otel_cfg).unwrap());
            assert_eq!(otel["env"]["OTEL_EXPORTER_OTLP_ENDPOINT"], "http://telemetry:4318");
            assert!(!otel.to_string().contains(AUDIT_HOOK));
            let hook = parse(render(&cfg).unwrap());
            let env = hook.get("env").and_then(|e| e.as_object()).cloned().unwrap_or_default();
            assert!(
                env.keys()
                    .all(|k| !k.starts_with("OTEL_") && k != "CLAUDE_CODE_ENABLE_TELEMETRY"),
                "{env:?}"
            );
            for (event, matcher) in AUDIT_HOOK_EVENTS {
                let groups = hook["hooks"][event].as_array().unwrap();
                let with: Vec<_> = groups
                    .iter()
                    .filter(|g| {
                        g["hooks"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|h| h["command"] == AUDIT_HOOK)
                    })
                    .collect();
                assert_eq!(with.len(), 1, "{event}");
                assert_eq!(with[0]["matcher"].as_str(), matcher, "{event}");
                assert_eq!(with[0]["hooks"][0]["timeout"], 5);
            }
            // 其他部分不變
            for key in ["permissions", "statusLine", "autoMode"] {
                assert_eq!(hook[key], otel[key], "{key}");
            }
            for event in ["Stop", "SubagentStop"] {
                assert_eq!(hook["hooks"][event], otel["hooks"][event], "{event}");
            }
            // 既有的 hook 留在原位，audit hook 接在後面
            for (event, _) in AUDIT_HOOK_EVENTS {
                let before = otel["hooks"][event].as_array().cloned().unwrap_or_default();
                let after = hook["hooks"][event].as_array().unwrap();
                assert_eq!(&after[..before.len()], &before[..], "{event}");
                assert_eq!(after.len(), before.len() + 1, "{event}");
            }
            // 不掛改寫 tool 輸入的 PreToolUse hook (權限會以改寫後的指令判斷)：只能有 audit hook、只掛在 Read、
            // 只會拒絕 (不輸出 updatedInput) 的 read-gate，與只掛在 Bash、只回 deny、ask 的 Bash 規則檢查
            for v in [&otel, &hook] {
                for g in v["hooks"]["PreToolUse"].as_array().into_iter().flatten() {
                    for h in g["hooks"].as_array().unwrap() {
                        if h["command"] == READ_GATE_HOOK {
                            assert_eq!(g["matcher"], "Read", "{g}");
                        } else if h["command"] == BASH_RULES_HOOK {
                            assert_eq!(g["matcher"], "Bash", "{g}");
                        } else if h["command"].as_str().unwrap().contains("/scan-tools.py ") {
                            // 只回 deny、ask (core/tests/sandbox.rs 比對完整的指令)
                        } else {
                            assert_eq!(h["command"], AUDIT_HOOK, "{g}");
                        }
                    }
                }
            }
            assert!(!include_str!("../../runtime/config/hooks/read-gate").contains("updatedInput"));
            assert!(!include_str!("../../runtime/config/hooks/scan-tools.py").contains("updatedInput"));
        }
        // 不認得的值不會改成 hook (設定的檢查另外拒絕)
        cfg.agent.audit_source = "Hook".into();
        assert!(!render_managed_settings(&cfg).unwrap().contains(AUDIT_HOOK));
    }

    #[test]
    fn managed_settings_place_configurable_git_rules_by_policy() {
        let embedded: serde_json::Value = serde_json::from_str(MANAGED_TEMPLATE).unwrap();
        let list = |v: &serde_json::Value, k: &str| -> Vec<String> {
            v["permissions"][k]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r.as_str().unwrap().to_string())
                .collect()
        };
        // 內嵌的版本：可設定的規則都在 deny (render 以此為前提)
        let base_deny = list(&embedded, "deny");
        for r in FORCE_PUSH_RULES.iter().chain(&DISCARD_RULES) {
            assert!(base_deny.iter().any(|d| d == r), "{r}");
        }
        let render = |force: &str, discard: &str| {
            let mut cfg = Config::default();
            // 權限模式全部設為內嵌的位置 (預設的放置見 managed_settings_place_rules_by_permission_mode)
            for (r, e) in crate::permits::embedded_rules().unwrap() {
                cfg.permissions.rules.insert(r, e.as_str().into());
            }
            cfg.gitlab.force_push = force.into();
            cfg.agent.git_discard = discard.into();
            let v: serde_json::Value = serde_json::from_str(&render_managed_settings(&cfg).unwrap()).unwrap();
            (list(&v, "deny"), list(&v, "ask"), v)
        };
        let has = |l: &[String], rules: &[&str]| rules.iter().all(|r| l.iter().any(|x| x == r));
        let none = |l: &[String], rules: &[&str]| !rules.iter().any(|r| l.iter().any(|x| x == r));
        // 預設：兩者都 ask
        let (deny, ask, _) = render("ask", "ask");
        assert!(none(&deny, &FORCE_PUSH_RULES) && has(&ask, &FORCE_PUSH_RULES));
        assert!(none(&deny, &DISCARD_RULES) && has(&ask, &DISCARD_RULES));
        // deny：與內嵌的 deny 相同 (數量也相同)
        let (deny, ask, _) = render("deny", "deny");
        assert!(has(&deny, &FORCE_PUSH_RULES) && has(&deny, &DISCARD_RULES));
        assert_eq!(deny.len(), base_deny.len());
        assert_eq!(ask, list(&embedded, "ask"));
        // allow：兩邊都沒有
        let (deny, ask, v) = render("allow", "allow");
        assert!(none(&deny, &FORCE_PUSH_RULES) && none(&ask, &FORCE_PUSH_RULES));
        assert!(none(&deny, &DISCARD_RULES) && none(&ask, &DISCARD_RULES));
        // 固定禁止的規則不受影響 (刪除分支、mirror、remote、credential、git config、hooks)
        for fixed in [
            "Bash(git push * :*)",
            "Bash(git push *--delete *)",
            "Bash(git push *--mirror*)",
            "Bash(git remote add*)",
            "Bash(git remote set-url*)",
            "Bash(git push*://*)",
            "Bash(git config*credential*)",
            "Bash(git config *)",
            "Edit(//workspace/**/.git/hooks/**)",
            "Edit(//workspace/**/.gitlab-ci.yml)",
        ] {
            assert!(deny.iter().any(|d| d == fixed), "{fixed}");
        }
        // 其他欄位 (env、hooks 等) 原樣保留
        for key in embedded.as_object().unwrap().keys() {
            if key != "permissions" {
                assert_eq!(v[key], embedded[key], "{key}");
            }
        }
        // 不認得的值 (設定檔被手動改壞、check 之前) 一律放回 deny
        let (deny, _, _) = render("Allow", "yes");
        assert!(has(&deny, &FORCE_PUSH_RULES) && has(&deny, &DISCARD_RULES));
    }

    /// 共用規則的專案地圖：關掉時整段不寫，其他文字不變；記號不留給 Agent
    #[test]
    fn project_maps_can_be_left_out_of_the_shared_rules() {
        let mut cfg = Config::default();
        let on = managed_memory(&cfg);
        cfg.agent.project_maps = false;
        let off = managed_memory(&cfg);
        assert!(on.contains("先定位再讀：專案地圖 → LSP") && on.contains("- 專案地圖在自己資料夾的 `maps/`"));
        assert!(off.contains("先定位再讀：LSP"));
        for gone in ["專案地圖", "maps", "uran-map"] {
            assert!(!off.contains(gone), "{gone}");
        }
        assert!(!on.contains("<!--") && !off.contains("<!--"));
        assert_eq!(on.lines().count(), off.lines().count() + 1);
        assert_eq!(off.lines().filter(|l| !on.lines().any(|x| x == *l)).count(), 1);
        let t = tempfile::tempdir().unwrap();
        write_build_dir(t.path(), &cfg, None).unwrap();
        assert_eq!(std::fs::read_to_string(t.path().join(MANAGED_MEMORY)).unwrap(), off);
    }

    /// 權限模式：預設高風險留在 deny、其他 deny 規則移除 (notify)、背景執行移出 ask、CLAUDE.md 留在 ask；
    /// 設定值優先 (含把高風險改為 notify)；不認得的值放回內嵌的位置
    #[test]
    fn managed_settings_place_rules_by_permission_mode() {
        let list = |cfg: &Config, k: &str| -> Vec<String> {
            let v: serde_json::Value = serde_json::from_str(&render_managed_settings(cfg).unwrap()).unwrap();
            v["permissions"][k]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r.as_str().unwrap().to_string())
                .collect()
        };
        let mut cfg = Config::default();
        let (deny, ask) = (list(&cfg, "deny"), list(&cfg, "ask"));
        for high in ["Bash(git config *)", "Read(~/.claude/.credentials.json)", "WebSearch"] {
            assert!(deny.iter().any(|d| d == high), "{high}");
        }
        for gone in [
            "Bash(tmux kill-*)",
            "Edit(//workspace/**/.gitlab-ci.yml)",
            "Bash(uran-bg start*)",
            "Edit(~/.claude/CLAUDE.md)",
            "Bash(curl*-d *)",
            "Bash(python3 -)",
            "Bash(/usr/*)",
        ] {
            assert!(!deny.iter().chain(&ask).any(|d| d == gone), "{gone}");
        }
        assert!(ask.iter().any(|a| a == "Edit(//workspace/**/CLAUDE.md)"));
        assert!(ask.iter().any(|a| a == "Bash(claude mcp *)"));
        assert!(ask.iter().any(|a| a == "Bash(sh)"));
        cfg.permissions
            .rules
            .insert("Bash(git config *)".into(), "notify".into());
        cfg.permissions.rules.insert("Bash(tmux kill-*)".into(), "ask".into());
        cfg.permissions
            .rules
            .insert("Edit(//workspace/**/CLAUDE.md)".into(), "silent".into());
        let (deny, ask) = (list(&cfg, "deny"), list(&cfg, "ask"));
        assert!(
            !deny
                .iter()
                .chain(&ask)
                .any(|d| d == "Bash(git config *)" || d == "Edit(//workspace/**/CLAUDE.md)")
        );
        assert!(ask.iter().any(|a| a == "Bash(tmux kill-*)"));
        cfg.permissions
            .rules
            .insert("Bash(tmux kill-*)".into(), "Silent".into());
        assert!(list(&cfg, "deny").iter().any(|a| a == "Bash(tmux kill-*)"));
        // 給 hook 的通知規則：每條 notify 的 Bash 規則都不在 deny、ask，deny、ask、silent 與其他 tool 的不列
        let dir = tempfile::tempdir().unwrap();
        write_build_dir(dir.path(), &cfg, None).unwrap();
        let notify: Vec<String> =
            serde_json::from_slice(&std::fs::read(dir.path().join(NOTIFY_RULES)).unwrap()).unwrap();
        let (deny, ask) = (list(&cfg, "deny"), list(&cfg, "ask"));
        assert!(notify.iter().all(|r| !deny.contains(r) && !ask.contains(r)));
        for r in [
            "Bash(git config *)",
            "Bash(python3 -)",
            "Bash(curl*-d *)",
            "Bash(uran-bg start*)",
        ] {
            assert!(notify.iter().any(|n| n == r), "{r}");
        }
        for r in [
            "Bash(sh)",
            "Bash(/usr/*)",
            "Bash(tmux kill-*)",
            "Edit(~/.claude/CLAUDE.md)",
            "Bash(alias *=*)",
        ] {
            assert!(!notify.iter().any(|n| n == r), "{r}");
        }
    }
}

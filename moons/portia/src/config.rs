//! TOML 設定檔。

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::policy::Mode;

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub server: ServerConfig,
    pub audit: AuditConfig,
    pub learn: LearnConfig,
    pub npm: EcoConfig,
    pub nuget: EcoConfig,
    pub pypi: EcoConfig,
    /// 依來源 IP 套用的白名單 (uran 的 Environment)；不符任何 client 的請求用各生態系的 `allow`
    pub clients: Vec<ClientConfig>,
}

/// 一組來源 IP 的白名單：取代 (不是附加) 各生態系的 `allow`；`mode` 與學習模式沿用生態系的設定。
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientConfig {
    /// 稽核紀錄的 `client_name`
    pub name: String,
    /// 來源 IP (完全相等，不支援網段)
    pub ips: Vec<std::net::IpAddr>,
    #[serde(default)]
    pub npm: Vec<String>,
    #[serde(default)]
    pub nuget: Vec<String>,
    #[serde(default)]
    pub pypi: Vec<String>,
}

impl ClientConfig {
    pub fn allow(&self, eco: &str) -> &[String] {
        match eco {
            "npm" => &self.npm,
            "nuget" => &self.nuget,
            _ => &self.pypi,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    /// 監聽位址
    pub listen: String,
    /// 客戶端看到的對外網址；未設定時依 Host header 推算
    pub public_url: Option<String>,
    /// 是否信任 X-Forwarded-For / X-Forwarded-Proto (前面有 reverse proxy 時才開)
    pub trust_forwarded: bool,
    /// HTTPS：憑證鏈與私鑰的 PEM 檔 (兩者都設定才啟用；只設一個時拒絕啟動)
    pub tls_cert: Option<std::path::PathBuf>,
    pub tls_key: Option<std::path::PathBuf>,
    /// 請求的 `Host` 是某個 `npm.upstreams` 的主機時，路徑視為那個 registry 自己的網址，由它提供 (排在前面的私有上游
    /// 有同一個套件時以前面的為準)；`registry.npmjs.org` 視為 `/npm/`。用於專案的 `.npmrc` 為 scope 指定 registry、名稱已指到 Portia 的客戶端
    pub registry_hosts: bool,
    /// `registry_hosts` 另外監聽的 port (IP 同 `listen`)：HTTPS (用同一張憑證) 與 HTTP
    pub registry_tls_ports: Vec<u16>,
    pub registry_http_ports: Vec<u16>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            listen: "0.0.0.0:8080".into(),
            public_url: None,
            trust_forwarded: false,
            tls_cert: None,
            tls_key: None,
            registry_hosts: false,
            registry_tls_ports: Vec::new(),
            registry_http_ports: Vec::new(),
        }
    }
}

impl ServerConfig {
    fn check(&self) -> Result<(), String> {
        let (tls, http) = (&self.registry_tls_ports, &self.registry_http_ports);
        if !self.registry_hosts && !(tls.is_empty() && http.is_empty()) {
            return Err("server.registry_tls_ports and registry_http_ports need registry_hosts = true".into());
        }
        if !tls.is_empty() && self.tls_cert.is_none() {
            return Err("server.registry_tls_ports needs tls_cert and tls_key".into());
        }
        let listen = self.listen.rsplit_once(':').and_then(|(_, p)| p.parse().ok());
        let mut seen: std::collections::HashSet<u16> = listen.into_iter().collect();
        match tls.iter().chain(http).find(|p| **p == 0 || !seen.insert(**p)) {
            Some(p) => Err(format!("server: registry port {p} is 0 or used twice")),
            None => Ok(()),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuditConfig {
    /// 輸出到 stdout
    pub stdout: bool,
    /// 輸出到此目錄，每日一檔：audit-YYYY-MM-DD.jsonl
    pub dir: Option<PathBuf>,
    /// 檔案保留天數 (含今天)；0 表示全部保留
    pub retention_days: u32,
}

impl Default for AuditConfig {
    fn default() -> Self {
        Self {
            stdout: true,
            dir: None,
            retention_days: 0,
        }
    }
}

/// 學習模式：到期前 (unix 秒)，enforce 的生態系對不在白名單的套件只記錄、不阻擋 (reason `learn-mode`)。
/// 到期由 Portia 自行判斷，不靠外部程序切回。
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LearnConfig {
    pub until_unix: Option<u64>,
}

/// 學習模式最長 24 小時；超過視為設定錯誤 (fail closed)。
pub const MAX_LEARN_SECS: u64 = 24 * 3600;

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EcoConfig {
    pub enabled: bool,
    /// 上游網址；未設定時用各 adapter 的預設值
    pub upstream: Option<String>,
    /// 允許經 `/{eco}/~/{host}/` 轉發的額外上游主機；未設定時用各 adapter 的預設值
    pub hosts: Option<Vec<String>>,
    pub mode: Mode,
    /// 白名單，支援 `*`
    pub allow: Vec<String>,
    /// 多個上游 (依序查詢，只限 npm、NuGet)；設定後不可再設 `upstream`、`hosts`
    pub upstreams: Vec<UpstreamConfig>,
    /// npm 限定：metadata 內的網址不改寫成 Portia (lock 檔的 `resolved` 保留 `registry.npmjs.org`)。
    /// 客戶端靠 npm 的 `replace-registry-host` (預設 `npmjs`，只換 `registry.npmjs.org`) 仍向 Portia 下載；
    /// 有 `upstreams` 時只有公有 registry 的內容不改寫；不可與 `hosts` 併用
    pub restore_tarball_urls: bool,
}

impl Default for EcoConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            upstream: None,
            hosts: None,
            mode: Mode::Record,
            allow: Vec::new(),
            upstreams: Vec::new(),
            restore_tarball_urls: false,
        }
    }
}

/// 上游的驗證方式；憑證內容在 `credential_file`，不在設定檔。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthKind {
    #[default]
    None,
    /// `Authorization: Basic`；檔案內容為 `帳號:密碼`
    Basic,
    /// `Authorization: Bearer`；檔案內容為 token
    Bearer,
    /// `X-NuGet-ApiKey` (只限 NuGet)；檔案內容為 API key
    Apikey,
}

/// 上游把套件 redirect 到公有 registry 時的處理 (Portia 都不跟隨 redirect)。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PublicRedirect {
    /// 拒絕 (502)
    #[default]
    Deny,
    /// 視為這個上游沒有這個套件，改查下一個上游
    Next,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpstreamConfig {
    /// 稽核紀錄的 `upstream_name`
    pub name: String,
    /// npm：registry 根網址；NuGet：service index 網址
    pub url: String,
    #[serde(default)]
    pub auth: AuthKind,
    /// 憑證檔 (單行)；`auth` 不是 `none` 時必填，讀不到時拒絕啟動
    pub credential_file: Option<PathBuf>,
    /// 只信任這個 PEM 檔內的 CA (私有 CA)；未設定時用系統的 CA
    pub ca_file: Option<PathBuf>,
    /// 允許 `http://` (明文，憑證也以明文傳送)
    #[serde(default)]
    pub allow_http: bool,
    /// 套件的 metadata redirect 到公有 registry 的同名套件時的處理；其他 redirect 不受影響
    #[serde(default)]
    pub public_redirect: PublicRedirect,
}

/// 上游名稱：小寫英數字開頭，只含小寫英數字與 `-`，最長 32 字元。
pub fn valid_upstream_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// 上游網址：https (或明確允許的 http)、有 host、不含 userinfo、query、fragment。
/// 錯誤訊息不含網址本身 (可能夾帶憑證)。
pub fn check_upstream_url(raw: &str, allow_http: bool) -> Result<url::Url, &'static str> {
    let url = url::Url::parse(raw).map_err(|_| "not a valid URL")?;
    match url.scheme() {
        "https" => {}
        "http" if allow_http => {}
        "http" => return Err("http needs allow_http = true"),
        _ => return Err("only https is accepted"),
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err("no host");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("credentials in the URL are not accepted; use credential_file");
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("query and fragment are not accepted");
    }
    Ok(url)
}

impl EcoConfig {
    fn check(&self, eco: &str) -> Result<(), String> {
        // 網址中的帳密會出現在稽核紀錄的 `upstream`
        if let Some(Ok(u)) = self.upstream.as_deref().map(url::Url::parse)
            && (!u.username().is_empty() || u.password().is_some())
        {
            return Err(format!("{eco}.upstream must not contain credentials"));
        }
        if self.restore_tarball_urls && (eco != "npm" || self.hosts.is_some()) {
            return Err(format!("{eco}.restore_tarball_urls is only for npm without hosts"));
        }
        if self.upstreams.is_empty() {
            return Ok(());
        }
        if eco == "pypi" {
            return Err("pypi.upstreams is not supported".into());
        }
        if self.upstream.is_some() || self.hosts.is_some() {
            return Err(format!(
                "{eco}.upstreams cannot be combined with {eco}.upstream or {eco}.hosts"
            ));
        }
        for (i, u) in self.upstreams.iter().enumerate() {
            let at = format!("{eco}.upstreams[{i}]");
            if !valid_upstream_name(&u.name) {
                return Err(format!("{at}: invalid name"));
            }
            let at = format!("{at} ({})", u.name);
            if self.upstreams[..i].iter().any(|o| o.name == u.name) {
                return Err(format!("{at}: duplicate name"));
            }
            check_upstream_url(&u.url, u.allow_http).map_err(|why| format!("{at}: {why}"))?;
            match (u.auth, &u.credential_file) {
                (AuthKind::None, Some(_)) => return Err(format!("{at}: credential_file needs auth")),
                (AuthKind::None, None) => {}
                (_, None) => return Err(format!("{at}: auth needs credential_file")),
                (AuthKind::Apikey, _) if eco != "nuget" => {
                    return Err(format!("{at}: auth = \"apikey\" is NuGet only"));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, String> {
        let c: Self = toml::from_str(text).map_err(|e| format!("invalid config: {e}"))?;
        c.check_learn(crate::policy::now_unix())?;
        if c.server.tls_cert.is_some() != c.server.tls_key.is_some() {
            return Err("invalid config: server.tls_cert and server.tls_key must be set together".into());
        }
        c.server.check().map_err(|why| format!("invalid config: {why}"))?;
        for (eco, e) in [("npm", &c.npm), ("nuget", &c.nuget), ("pypi", &c.pypi)] {
            e.check(eco).map_err(|why| format!("invalid config: {why}"))?;
        }
        c.check_clients().map_err(|why| format!("invalid config: {why}"))?;
        Ok(c)
    }

    /// client 名稱同上游名稱的規則且不重複；同一個 IP 只能屬於一個 client，否則套用哪份白名單會不明確。
    fn check_clients(&self) -> Result<(), String> {
        let mut seen = std::collections::HashSet::new();
        for (i, c) in self.clients.iter().enumerate() {
            let at = format!("clients[{i}]");
            if !valid_upstream_name(&c.name) {
                return Err(format!("{at}: invalid name"));
            }
            if self.clients[..i].iter().any(|o| o.name == c.name) {
                return Err(format!("{at} ({}): duplicate name", c.name));
            }
            if c.ips.is_empty() {
                return Err(format!("{at} ({}): ips is empty", c.name));
            }
            for ip in &c.ips {
                if ip.is_unspecified() || !seen.insert(*ip) {
                    return Err(format!("{at} ({}): {ip} is unspecified or used twice", c.name));
                }
            }
        }
        Ok(())
    }

    fn check_learn(&self, now: u64) -> Result<(), String> {
        match self.learn.until_unix {
            Some(until) if until > now.saturating_add(MAX_LEARN_SECS) => Err(format!(
                "invalid config: learn.until_unix must be within {} hours",
                MAX_LEARN_SECS / 3600
            )),
            _ => Ok(()),
        }
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Self::parse(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_when_empty() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.server.listen, "0.0.0.0:8080");
        assert!(c.audit.stdout);
        assert!(c.npm.enabled);
        assert_eq!(c.npm.mode, Mode::Record);
    }

    #[test]
    fn tls_needs_both_files() {
        assert!(Config::parse("[server]\ntls_cert = \"/c\"").is_err());
        assert!(Config::parse("[server]\ntls_key = \"/k\"").is_err());
        let c = Config::parse("[server]\ntls_cert = \"/c\"\ntls_key = \"/k\"").unwrap();
        assert_eq!(c.server.tls_cert.as_deref(), Some(Path::new("/c")));
    }

    #[test]
    fn rejects_unknown_fields() {
        assert!(Config::parse("[npm]\nallowlist = []").is_err());
    }

    #[test]
    fn restore_tarball_urls_is_npm_without_hosts_only() {
        assert!(Config::parse("[npm]\nrestore_tarball_urls = true\n").is_ok());
        assert!(Config::parse("[npm]\nupstream = \"https://r.corp/\"\nrestore_tarball_urls = true\n").is_ok());
        for bad in [
            "[pypi]\nrestore_tarball_urls = true\n",
            "[nuget]\nrestore_tarball_urls = true\n",
            "[npm]\nhosts = [\"cdn.corp\"]\nrestore_tarball_urls = true\n",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn clients_are_strict() {
        let ok = Config::parse(
            "[[clients]]\nname = \"default\"\nips = [\"10.231.0.10\"]\nnpm = [\"left-pad\"]\n\
             [[clients]]\nname = \"web\"\nips = [\"10.231.0.11\", \"fd00::1\"]\n",
        )
        .unwrap();
        assert_eq!(ok.clients.len(), 2);
        assert_eq!(ok.clients[0].allow("npm"), ["left-pad".to_string()]);
        assert!(ok.clients[1].allow("pypi").is_empty());
        for bad in [
            "[[clients]]\nname = \"a\"\nips = []\n",
            "[[clients]]\nname = \"A\"\nips = [\"10.0.0.1\"]\n",
            "[[clients]]\nname = \"a\"\nips = [\"10.0.0.1/24\"]\n",
            "[[clients]]\nname = \"a\"\nips = [\"0.0.0.0\"]\n",
            "[[clients]]\nname = \"a\"\nips = [\"10.0.0.1\"]\nnpm = [\"x\"]\nextra = 1\n",
            "[[clients]]\nname = \"a\"\nips = [\"10.0.0.1\"]\n[[clients]]\nname = \"a\"\nips = [\"10.0.0.2\"]\n",
            "[[clients]]\nname = \"a\"\nips = [\"10.0.0.1\"]\n[[clients]]\nname = \"b\"\nips = [\"10.0.0.1\"]\n",
            "[[clients]]\nname = \"a\"\nips = [\"10.0.0.1\", \"10.0.0.1\"]\n",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn learn_window_boundary_is_exact() {
        let c = |until: Option<u64>| Config {
            learn: LearnConfig { until_unix: until },
            ..Config::parse("").unwrap()
        };
        let now = 1_800_000_000;
        assert_eq!(MAX_LEARN_SECS, 86_400);
        assert!(c(None).check_learn(now).is_ok());
        assert!(c(Some(0)).check_learn(now).is_ok(), "expired values are fine");
        assert!(c(Some(now)).check_learn(now).is_ok());
        assert!(c(Some(now + 86_400)).check_learn(now).is_ok(), "exactly 24 h");
        assert!(c(Some(now + 86_401)).check_learn(now).is_err(), "24 h + 1 s");
        assert!(
            c(Some(u64::MAX)).check_learn(u64::MAX - 10).is_ok(),
            "no overflow near the end of time"
        );
        assert!(c(Some(u64::MAX)).check_learn(0).is_err());
    }

    #[test]
    fn learn_window_is_bounded() {
        let now = crate::policy::now_unix();
        assert!(Config::parse("").unwrap().learn.until_unix.is_none());
        let ok = format!("[learn]\nuntil_unix = {}", now + 900);
        assert_eq!(Config::parse(&ok).unwrap().learn.until_unix, Some(now + 900));
        // 已過期的值可以載入 (視同未啟用)
        assert!(Config::parse("[learn]\nuntil_unix = 1").is_ok());
        let far = format!("[learn]\nuntil_unix = {}", now + MAX_LEARN_SECS + 60);
        assert!(Config::parse(&far).is_err(), "longer than 24h");
        for bad in [
            "[learn]\nuntil_unix = -1",
            "[learn]\nuntil_unix = \"soon\"",
            "[learn]\nuntil = 1",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
    }

    fn up(eco: &str, body: &str) -> Result<Config, String> {
        Config::parse(&format!("[[{eco}.upstreams]]\nname = \"nexus\"\n{body}"))
    }

    #[test]
    fn upstreams_accept_https_with_or_without_auth() {
        let c = up("npm", "url = \"https://nexus.corp/repository/npm/\"").unwrap();
        assert_eq!(c.npm.upstreams[0].auth, AuthKind::None);
        let c = up(
            "nuget",
            "url = \"https://nexus.corp/repository/nuget/index.json\"\nauth = \"apikey\"\ncredential_file = \"/k\"",
        )
        .unwrap();
        assert_eq!(c.nuget.upstreams[0].auth, AuthKind::Apikey);
        assert!(up("npm", "url = \"http://10.0.0.5:8081/npm/\"\nallow_http = true").is_ok());
    }

    /// 繞過：明文、其他 scheme、網址夾帶帳密、query、fragment、大小寫變形都拒絕；錯誤訊息不含網址。
    #[test]
    fn upstream_urls_are_strict() {
        for url in [
            "http://nexus.corp/npm/",
            "HTTP://nexus.corp/npm/",
            "ftp://nexus.corp/npm/",
            "file:///etc/passwd",
            "https://user:hunter2@nexus.corp/npm/",
            "https://user@nexus.corp/npm/",
            "https://:hunter2@nexus.corp/npm/",
            "https://nexus.corp/npm/?token=hunter2",
            "https://nexus.corp/npm/#hunter2",
            "https:///",
            "nexus.corp/npm/",
            "",
        ] {
            let err = up("npm", &format!("url = \"{url}\"")).expect_err(url);
            assert!(!err.contains("hunter2"), "{err}");
        }
        // http 需要明確旗標；旗標不放寬其他檢查
        for url in ["http://user:hunter2@nexus.corp/npm/", "ftp://nexus.corp/"] {
            assert!(
                up("npm", &format!("url = \"{url}\"\nallow_http = true")).is_err(),
                "{url}"
            );
        }
        // 既有的單一 upstream 也不接受帳密 (會進稽核紀錄)
        let err = Config::parse("[npm]\nupstream = \"https://u:hunter2@nexus.corp/\"").unwrap_err();
        assert!(!err.contains("hunter2"), "{err}");
    }

    #[test]
    fn upstreams_reject_inconsistent_settings() {
        let url = "url = \"https://nexus.corp/npm/\"";
        for (eco, body) in [
            ("pypi", url.to_string()),
            ("npm", format!("{url}\nauth = \"bearer\"")),
            ("npm", format!("{url}\ncredential_file = \"/k\"")),
            ("npm", format!("{url}\nauth = \"apikey\"\ncredential_file = \"/k\"")),
            ("npm", format!("{url}\nauth = \"digest\"\ncredential_file = \"/k\"")),
            ("npm", format!("{url}\npassword = \"x\"")),
            ("npm", format!("{url}\n[[npm.upstreams]]\nname = \"nexus\"\n{url}")),
        ] {
            assert!(up(eco, &body).is_err(), "{eco}: {body}");
        }
        for name in ["", "Nexus", "a/b", "../x", "a b", "-a", &"a".repeat(33)] {
            let text = format!("[[npm.upstreams]]\nname = \"{name}\"\n{url}");
            assert!(Config::parse(&text).is_err(), "{name:?}");
        }
        for extra in ["upstream = \"https://registry.npmjs.org/\"", "hosts = [\"cdn.corp\"]"] {
            let text = format!("[npm]\n{extra}\n[[npm.upstreams]]\nname = \"nexus\"\n{url}");
            assert!(Config::parse(&text).is_err(), "{extra}");
        }
    }

    #[test]
    fn parses_ecosystem() {
        let c = Config::parse("[pypi]\nmode = \"enforce\"\nallow = [\"django*\"]").unwrap();
        assert_eq!(c.pypi.mode, Mode::Enforce);
        assert_eq!(c.pypi.allow, vec!["django*"]);
    }
}

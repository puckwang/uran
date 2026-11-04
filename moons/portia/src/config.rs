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
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            listen: "0.0.0.0:8080".into(),
            public_url: None,
            trust_forwarded: false,
            tls_cert: None,
            tls_key: None,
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
}

impl Default for EcoConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            upstream: None,
            hosts: None,
            mode: Mode::Record,
            allow: Vec::new(),
        }
    }
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, String> {
        let c: Self = toml::from_str(text).map_err(|e| format!("invalid config: {e}"))?;
        c.check_learn(crate::policy::now_unix())?;
        if c.server.tls_cert.is_some() != c.server.tls_key.is_some() {
            return Err("invalid config: server.tls_cert and server.tls_key must be set together".into());
        }
        Ok(c)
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

    #[test]
    fn parses_ecosystem() {
        let c = Config::parse("[pypi]\nmode = \"enforce\"\nallow = [\"django*\"]").unwrap();
        assert_eq!(c.pypi.mode, Mode::Enforce);
        assert_eq!(c.pypi.allow, vec!["django*"]);
    }
}

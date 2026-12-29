//! 給 agent 的 secret (`env_secrets.*`、`uran env secret`)：環境變數的名稱、值與說明的規則，與 WebUI 的參數。
//! 值只從瀏覽器往 core 走，沒有讀出它的 op。

use serde::{Deserialize, Deserializer, Serialize, de};

use crate::agents::Name;
use crate::settings::SecretValue;

/// 每個 Environment 最多幾個
pub const MAX_ENV_SECRETS: usize = 32;
/// 說明的字元數上限
pub const MAX_ABOUT: usize = 200;
/// 短於這個長度的值 uran 不遮蔽、不比對：不收
pub const MIN_VALUE: usize = 8;

/// 不能用的開頭。名稱會成為容器內的環境變數，也會成為主機上容器引擎 CLI 的環境變數 (值不能放在參數)：
/// 兩邊會讀的都不收
const RESERVED_PREFIXES: &[&str] = &[
    // uran、Claude Code 與它的登入
    "URAN_",
    "ANTHROPIC_",
    "CLAUDE",
    "OTEL_",
    "DISABLE_",
    "MCP_",
    "BASH_",
    "ENABLE_",
    // 容器引擎 CLI
    "DOCKER_",
    "BUILDX_",
    "BUILDKIT_",
    "COMPOSE_",
    "CONTAINER_",
    "CONTAINERS_",
    "PODMAN_",
    "STORAGE_",
    "REGISTRY_AUTH",
    "XDG_",
    "DBUS_",
    "SSH_",
    "SUDO_",
    // 動態連結器、libc 與語言的 runtime
    "LD_",
    "DYLD_",
    "GLIBC_",
    "MALLOC_",
    "LC_",
    "NODE_",
    "NPM_CONFIG_",
    "PYTHON",
    "PERL5",
    "RUBY",
    "JAVA_",
    "JDK_",
    "DOTNET_",
    "CARGO_",
    "RUST",
    // 套件來源、憑證、git 與資料庫
    "PIP_",
    "UV_",
    "NUGET_",
    "SSL_",
    "OPENSSL_",
    "GNUPG",
    "PLAYWRIGHT_",
    "API_TIMEOUT_",
    "MAX_",
    "CURL_",
    "REQUESTS_CA",
    "GIT_",
    "PG",
];

/// managed 設定拒絕指令中含這些字的 (`runtime/config/managed-settings.json`)：名稱含它們的，agent 用不了
const BLOCKED_IN_COMMANDS: &[&str] = &[
    "GITHUB_TOKEN",
    "NUGET_",
    "NPM_CONFIG_",
    "PIP_INDEX_URL",
    "PIP_EXTRA_INDEX_URL",
    "PIP_FIND_LINKS",
    "PIP_CONFIG_FILE",
    "UV_INDEX_URL",
    "UV_EXTRA_INDEX_URL",
    "UV_FIND_LINKS",
    "UV_DEFAULT_INDEX",
    "UV_CONFIG_FILE",
    "IGNORE_SCRIPTS",
    "ONLY_BINARY",
    "NO_BINARY",
    "PARSECHECKOUT",
];

const RESERVED: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "PWD",
    "OLDPWD",
    "TERM",
    "LANG",
    "LANGUAGE",
    "TZ",
    "TZDIR",
    "HOSTNAME",
    "TMPDIR",
    "TMP",
    "TEMP",
    "ENV",
    "IFS",
    "CDPATH",
    "PS4",
    "PROMPT_COMMAND",
    "SHELLOPTS",
    "EDITOR",
    "VISUAL",
    "PAGER",
    "BROWSER",
    "DISPLAY",
    "GCONV_PATH",
    "LOCPATH",
    "NLSPATH",
    "HOSTALIASES",
    "LOCALDOMAIN",
    "RES_OPTIONS",
    "NOTIFY_SOCKET",
    "GODEBUG",
    "GOGC",
    "GOMEMLIMIT",
    "GOMAXPROCS",
    "GOTRACEBACK",
    "GOCOVERDIR",
    "GOPROXY",
    "GOFLAGS",
    "DATABASE_URL",
];

/// 環境變數的名稱：`[A-Z][A-Z0-9_]{0,63}`，而且不是系統、uran 或容器引擎在用的
pub fn check_name(name: &str) -> Result<(), &'static str> {
    let ok = name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_uppercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    if !ok {
        return Err("names are [A-Z][A-Z0-9_]{0,63}");
    }
    if RESERVED.contains(&name)
        || name.ends_with("_PROXY")
        || RESERVED_PREFIXES.iter().any(|p| name.starts_with(p))
        || BLOCKED_IN_COMMANDS.iter().any(|s| name.contains(s))
    {
        return Err("this name is used by the system, uran or the container engine; choose another one");
    }
    Ok(())
}

/// 值：同 [`SecretValue`]，另外不可短於 [`MIN_VALUE`]
pub fn check_value(value: &str) -> Result<(), &'static str> {
    if value.len() < MIN_VALUE {
        return Err("the value must be at least 8 characters, because uran cannot mask shorter ones");
    }
    SecretValue::parse(value)
        .map(|_| ())
        .map_err(|_| "the value must be one line of at most 4095 visible ASCII characters without spaces")
}

/// 給 agent 看的說明：一行，可省略
pub fn check_about(about: &str) -> Result<(), &'static str> {
    if about.chars().count() > MAX_ABOUT {
        return Err("the description may have at most 200 characters");
    }
    if about != about.trim() || about.chars().any(crate::text::is_hidden) {
        return Err("the description must be one line of visible text without spaces at either end");
    }
    Ok(())
}

/// 看起來是 GitLab、GitHub 的 token：agent 拿著它可以直接呼叫 API，不經 uran 的核准與掃描 (只警告)
pub fn bypasses_connector(name: &str, value: Option<&str>) -> bool {
    ["GITLAB", "GITHUB", "GH_"].iter().any(|p| name.starts_with(p))
        || value.is_some_and(|v| {
            ["glpat-", "gho_", "ghp_", "ghs_", "ghu_", "github_pat_"]
                .iter()
                .any(|p| v.starts_with(p))
        })
}

fn name<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    check_name(&s).map_err(de::Error::custom)?;
    Ok(s)
}

fn about<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    check_about(&s).map_err(de::Error::custom)?;
    Ok(s)
}

fn value<'de, D: Deserializer<'de>>(d: D) -> Result<Option<SecretValue>, D::Error> {
    // serde 的型別錯誤會附上輸入的內容：換成固定的訊息
    let v = Option::<SecretValue>::deserialize(d).map_err(|_| de::Error::custom("invalid value"))?;
    if let Some(v) = &v {
        check_value(v.expose()).map_err(de::Error::custom)?;
    }
    Ok(v)
}

/// `env_secrets.set`：新增、換值或改說明 (放寬)
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EnvSecretSet {
    pub environment: Name,
    #[serde(deserialize_with = "name")]
    pub name: String,
    #[serde(deserialize_with = "about")]
    pub about: String,
    /// `null`：值不變，只改說明
    #[serde(deserialize_with = "value")]
    pub value: Option<SecretValue>,
    /// 新增：已有同名的就拒絕，不覆寫
    pub create: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EnvSecretUnset {
    pub environment: Name,
    #[serde(deserialize_with = "name")]
    pub name: String,
}

/// `env_secrets.pause`：暫停或恢復。1..=[`MAX_ENV_SECRETS`] 個、不重複，有一個不能改就整批不改
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EnvSecretsPause {
    pub environment: Name,
    #[serde(deserialize_with = "names")]
    pub names: Vec<String>,
    pub paused: bool,
}

fn names<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    crate::wire::batch(Vec::deserialize(d)?, MAX_ENV_SECRETS, |s| check_name(s).is_ok())
}

/// `environments.list` 中的一個 secret；不含值
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvSecretView {
    pub name: String,
    pub about: String,
    /// 值讀得到；`false` 時這個 Environment 的回合不會開始 (暫停中的不影響)
    pub ready: bool,
    /// 暫停中：不交給 agent
    #[serde(default)]
    pub paused: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_the_system_reads_are_refused() {
        for ok in [
            "SENTRY_TOKEN",
            "A",
            "NPM_TOKEN",
            "AWS_ACCESS_KEY_ID",
            "GITLAB_TOKEN",
            "GH_TOKEN",
            "S3_KEY2",
        ] {
            assert_eq!(check_name(ok), Ok(()), "{ok}");
        }
        let long = "A".repeat(65);
        for bad in [
            "",
            "a",
            "Path",
            "path",
            "http_proxy",
            "1A",
            "_A",
            "A-B",
            "A B",
            "A=B",
            "A\n",
            "A\0",
            "A.B",
            "A/../B",
            "A*",
            "Ａ",
            "SENTRY_TOKEN=x",
            &long,
            // 蓋掉 proxy、登入、套件來源，或影響主機上的 docker、podman
            "PATH",
            "HOME",
            "ENV",
            "BASH_ENV",
            "LD_PRELOAD",
            "LD_LIBRARY_PATH",
            "DYLD_INSERT_LIBRARIES",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "ALL_PROXY",
            "NO_PROXY",
            "NODE_OPTIONS",
            "NODE_EXTRA_CA_CERTS",
            "NODE_USE_ENV_PROXY",
            "GITHUB_TOKEN",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_BASE_URL",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDECODE",
            "URAN_AGENT",
            "URAN_SESSION",
            "OTEL_RESOURCE_ATTRIBUTES",
            "DISABLE_TELEMETRY",
            "GIT_SSH_COMMAND",
            "NPM_CONFIG_REGISTRY",
            "PIP_INDEX_URL",
            "UV_INDEX_URL",
            "SSL_CERT_DIR",
            "PGPASSWORD",
            "DATABASE_URL",
            "DOCKER_HOST",
            "DOCKER_CONFIG",
            "CONTAINER_HOST",
            "CONTAINERS_CONF",
            "XDG_RUNTIME_DIR",
            "SSH_AUTH_SOCK",
            "PYTHONSTARTUP",
            "PERL5OPT",
            "JAVA_TOOL_OPTIONS",
            "GODEBUG",
            "TMPDIR",
            "OPENSSL_CONF",
            "GNUPGHOME",
            "PLAYWRIGHT_BROWSERS_PATH",
            "API_TIMEOUT_MS",
            "MAX_THINKING_TOKENS",
            // agent 的指令含這些字時一律被擋
            "MY_GITHUB_TOKEN",
            "GITHUB_TOKEN_RO",
            "MY_NUGET_KEY",
        ] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn set_checks_every_field() {
        let base = json!({"environment": "web", "name": "SENTRY_TOKEN", "about": "查 Sentry", "value": "12345678", "create": true});
        let with = |k: &str, v: serde_json::Value| {
            let mut a = base.clone();
            a[k] = v;
            serde_json::from_value::<EnvSecretSet>(a)
        };
        assert_eq!(
            with("create", json!(false)).unwrap().value.unwrap().expose(),
            "12345678"
        );
        assert_eq!(with("value", json!(null)).unwrap().value, None);
        assert!(with("value", json!("a".repeat(4095))).is_ok());
        assert!(with("about", json!("字".repeat(200))).is_ok());
        for (k, v) in [
            ("environment", json!("../web")),
            ("environment", json!("Web")),
            ("name", json!("PATH")),
            ("name", json!("sentry")),
            ("name", json!(["SENTRY_TOKEN"])),
            ("about", json!("a\nb")),
            ("about", json!(" a")),
            ("about", json!("a\u{202e}b")),
            ("about", json!("a\u{200b}b")),
            ("about", json!("字".repeat(201))),
            ("about", json!(null)),
            ("value", json!("1234567")),
            ("value", json!("")),
            ("value", json!("1234 5678")),
            ("value", json!("12345678\n")),
            ("value", json!("密碼密碼密碼")),
            ("value", json!("a".repeat(4096))),
            ("value", json!(12345678)),
            ("create", json!("true")),
            ("force", json!(true)),
        ] {
            let e = with(k, v.clone()).expect_err(&format!("{k} {v}")).to_string();
            assert!(
                !e.contains("12345678") && !e.contains("1234 5678"),
                "the value is not shown: {e}"
            );
        }
        for missing in ["environment", "name", "about", "value", "create"] {
            let mut a = base.clone();
            a.as_object_mut().unwrap().remove(missing);
            assert!(serde_json::from_value::<EnvSecretSet>(a).is_err(), "{missing}");
        }
        let twice = r#"{"environment":"web","name":"A","name":"B"}"#;
        assert!(serde_json::from_str::<EnvSecretUnset>(twice).is_err());
        assert!(!format!("{:?}", with("create", json!(true)).unwrap()).contains("12345678"));
    }

    #[test]
    fn connector_tokens_are_recognised() {
        for (name, value, yes) in [
            ("GITLAB_TOKEN", None, true),
            ("GITHUB_PAT", None, true),
            ("GH_TOKEN", Some("x"), true),
            ("DEPLOY", Some("glpat-abc"), true),
            ("DEPLOY", Some("github_pat_abc"), true),
            ("HIGH_SCORE", Some("abc"), false),
            ("SENTRY_TOKEN", None, false),
        ] {
            assert_eq!(bypasses_connector(name, value), yes, "{name}");
        }
    }
}

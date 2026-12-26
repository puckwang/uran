//! 給 agent 的 MCP Server (`mcp.*`、`uran env mcp`)：名稱與網址的規則，與 WebUI 的參數。
//! 只收 `https://` 的遠端 Server；網址的主機會加入 Environment 的 egress 白名單。

use serde::{Deserialize, Deserializer, Serialize, de};

use crate::agents::Name;

/// 每個 Environment 最多幾個
pub const MAX_MCP_SERVERS: usize = 16;
/// 網址的長度上限 (bytes)
pub const MAX_URL: usize = 1024;

/// uran 自己的 Server，與 Claude Code 保留的名稱 (`claude mcp add` 拒絕，或內建使用)
const RESERVED: &[&str] = &["uran", "workspace", "computer-use", "ide"];
/// 看起來像 uran 或 Claude Code 內建的
const RESERVED_PREFIXES: &[&str] = &["uran-", "claude-"];

/// 一個 Server (`environments.<名稱>.mcp.<Server>`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpServer {
    pub url: String,
    /// 以 `Authorization: Bearer` 送出的 secret (同一個 Environment 的 `secrets` 名稱)。省略為不送：
    /// 公開的 Server，或以 OAuth 登入 (`uran env mcp login`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
}

/// Server 的名稱：同 Environment 的規則，而且不是 uran 或 Claude Code 在用的。tool 的名稱為 `mcp__<名稱>__<tool>`
pub fn check_name(name: &str) -> Result<(), &'static str> {
    if !crate::admin::agent_name_ok(name) {
        return Err("names are [a-z][a-z0-9-]{0,31}");
    }
    if RESERVED.contains(&name) || RESERVED_PREFIXES.iter().any(|p| name.starts_with(p)) {
        return Err("this name is used by uran or Claude Code; choose another one");
    }
    Ok(())
}

/// 檢查網址，回傳要加入 egress 白名單的項目 (`host`，或 443 以外的 `host:port`)。
///
/// 只收已是正規形式的：uran 判斷的主機必須與 Claude Code 連線的相同，看法可能不同的寫法 (帳號、`\`、大寫、
/// 數字結尾的主機) 一律拒絕。`$` 會在設定檔中展開成環境變數，也拒絕
pub fn parse_url(url: &str) -> Result<String, &'static str> {
    if url.len() > MAX_URL {
        return Err("the URL may have at most 1024 characters");
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return Err("the URL must start with https://");
    };
    if !url.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("the URL must be visible ASCII without spaces (encode other characters)");
    }
    if url.contains(['$', '#', '\\', '"', '\'', '<', '>', '`', '{', '}', '|', '^']) {
        return Err("the URL contains a character that is not allowed (such as $, # or \\)");
    }
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    if authority.contains('@') {
        return Err("the URL must not contain a user name or password");
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    // 先當成沒有 port 的網域檢查：`host:port` 的規則會放行內網的名稱與 IP
    match crate::domain::parse_domain(host) {
        Err(why) => return Err(why),
        Ok((canon, wide)) if wide || canon != host => return Err("write the host in lowercase"),
        Ok(_) => {}
    }
    // WHATWG 把最後一段是數字 (含 0x) 的主機當成 IPv4
    if host
        .rsplit('.')
        .next()
        .is_some_and(|l| l.starts_with(|c: char| c.is_ascii_digit()))
    {
        return Err("IP addresses are not allowed");
    }
    match port {
        None => Ok(host.to_string()),
        Some(p) => {
            let entry = crate::domain::parse_domain(&format!("{host}:{p}"))?.0;
            Ok(if p == "443" { host.to_string() } else { entry })
        }
    }
}

fn name<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    check_name(&s).map_err(de::Error::custom)?;
    Ok(s)
}

fn url<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    parse_url(&s).map_err(de::Error::custom)?;
    Ok(s)
}

fn secret<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let s = Option::<String>::deserialize(d)?;
    if let Some(s) = &s {
        crate::env_secrets::check_name(s).map_err(de::Error::custom)?;
    }
    Ok(s)
}

/// `mcp.add`：新增 (放寬：Server 的網域對整個 Environment 開放)；已有同名的就拒絕
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct McpAdd {
    pub environment: Name,
    #[serde(deserialize_with = "name")]
    pub name: String,
    #[serde(deserialize_with = "url")]
    pub url: String,
    /// 登入用的 secret；`null` 為不用登入，或以 OAuth 登入
    #[serde(deserialize_with = "secret")]
    pub secret: Option<String>,
}

/// `mcp.remove`：同時取消這個 Environment 所有 Agent 的勾選，並收回網域
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct McpRemove {
    pub environment: Name,
    #[serde(deserialize_with = "name")]
    pub name: String,
}

/// `environments.list` 中的一個 Server
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpServerView {
    pub name: String,
    pub url: String,
    pub secret: Option<String>,
    /// 可以使用它的 Agent
    pub agents: Vec<String>,
}

/// Agent 可用的 Server 名稱 (`agents.save`)：不重複，最多 [`MAX_MCP_SERVERS`] 個
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct McpNames(Vec<String>);

impl McpNames {
    pub fn items(&self) -> &[String] {
        &self.0
    }
}

impl<'de> Deserialize<'de> for McpNames {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Vec::<String>::deserialize(d)?;
        if v.len() > MAX_MCP_SERVERS {
            return Err(de::Error::custom("too many MCP servers"));
        }
        for (i, n) in v.iter().enumerate() {
            check_name(n).map_err(de::Error::custom)?;
            if v[..i].contains(n) {
                return Err(de::Error::custom("an MCP server is listed twice"));
            }
        }
        Ok(Self(v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn urls_give_the_host_to_allow() {
        for (url, entry) in [
            ("https://mcp.example.com/mcp", "mcp.example.com"),
            ("https://mcp.example.com", "mcp.example.com"),
            ("https://mcp.example.com:443/mcp", "mcp.example.com"),
            ("https://mcp.example.com:8443/mcp", "mcp.example.com:8443"),
            ("https://mcp.example.com?a=1&b=%20", "mcp.example.com"),
            ("https://mcp.example.com/@scope/x:y", "mcp.example.com"),
            ("https://xn--fiqs8s.example.tw/", "xn--fiqs8s.example.tw"),
        ] {
            assert_eq!(parse_url(url).as_deref(), Ok(entry), "{url}");
        }
    }

    /// 繞過攻擊：另一個主機、內網、uran 自己、環境變數展開、降級成 http
    #[test]
    fn urls_that_could_reach_something_else_are_refused() {
        let long = format!("https://mcp.example.com/{}", "a".repeat(MAX_URL));
        for bad in [
            "",
            "https://",
            "https:///mcp",
            "http://mcp.example.com/mcp",
            "HTTPS://mcp.example.com/mcp",
            "ws://mcp.example.com",
            "file:///etc/passwd",
            "//mcp.example.com",
            " https://mcp.example.com",
            "https://mcp.example.com/a b",
            "https://mcp.example.com/\n",
            "https://mcp.example.com/\0",
            "https://mcp.example.com/\u{202e}",
            "https://ｍcp.example.com/",
            // 看起來是 A、實際連到 B
            "https://mcp.example.com@evil.example.net/",
            "https://user:pw@mcp.example.com/",
            "https://mcp.example.com\\@evil.example.net/",
            "https://evil.example.net\\.mcp.example.com/",
            "https://mcp.example.com#@evil.example.net/",
            "https://mcp.example.com%2eevil.net/",
            "https://.example.com/",
            "https://*.example.com/",
            "https://MCP.example.com/",
            "https://mcp.example.com./",
            // 設定檔會展開
            "https://${ANTHROPIC_API_KEY}.evil.example.net/",
            "https://mcp.example.com/${CLAUDE_CODE_OAUTH_TOKEN}",
            "https://mcp.example.com/$HOME",
            // 內網、本機與 uran 的服務：寫明 port 也一樣
            "https://127.0.0.1/",
            "https://127.0.0.1:8443/",
            "https://10.231.0.2:3128/",
            "https://192.168.1.10:8443/",
            "https://169.254.169.254/latest",
            "https://2130706433/",
            "https://127.0.0.0x1/",
            "https://a.b.0x7f/",
            "https://1.2.3.4a/",
            "https://[::1]/",
            "https://[::1]:8443/",
            "https://localhost/",
            "https://localhost:8443/",
            "https://miranda:8080/mcp",
            "https://egress:3128/",
            "https://audit.invalid:5140/",
            "https://host.docker.internal:8443/",
            "https://db.internal:8443/",
            "https://nas.local:8443/",
            "https://127.0.0.1.nip.io/",
            "https://com.tw/",
            // port
            "https://mcp.example.com:/",
            "https://mcp.example.com:0/",
            "https://mcp.example.com:0443/",
            "https://mcp.example.com:+443/",
            "https://mcp.example.com:99999/",
            "https://mcp.example.com:3128/",
            "https://mcp.example.com:5140/",
            "https://mcp.example.com:443:443/",
            &long,
        ] {
            assert!(parse_url(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn names_of_uran_and_claude_code_are_refused() {
        for ok in ["sentry", "a", "my-server-2", "uranium"] {
            assert_eq!(check_name(ok), Ok(()), "{ok}");
        }
        for bad in [
            "",
            "uran",
            "URAN",
            "uran-push",
            "Uran",
            "workspace",
            "claude-in-chrome",
            "computer-use",
            "ide",
            "a_b",
            "a__b",
            "sentry__push",
            "a b",
            "a.b",
            "1a",
            "-a",
            "../a",
            "a\n",
            "ｕran",
            "plugin:x:y",
            &"a".repeat(33),
        ] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn add_checks_every_field() {
        let base = json!({"environment": "web", "name": "sentry", "url": "https://mcp.example.com/mcp", "secret": "SENTRY_TOKEN"});
        let with = |k: &str, v: serde_json::Value| {
            let mut a = base.clone();
            a[k] = v;
            serde_json::from_value::<McpAdd>(a)
        };
        assert_eq!(with("secret", json!(null)).unwrap().secret, None);
        for (k, v) in [
            ("environment", json!("../web")),
            ("name", json!("uran")),
            ("name", json!(["sentry"])),
            ("url", json!("http://mcp.example.com")),
            ("url", json!(null)),
            ("secret", json!("PATH")),
            ("secret", json!("CLAUDE_CODE_OAUTH_TOKEN")),
            ("secret", json!("A} ${B")),
            ("secret", json!("")),
            ("headers", json!({"X": "y"})),
            ("command", json!("sh")),
        ] {
            assert!(with(k, v.clone()).is_err(), "{k} {v}");
        }
        for missing in ["environment", "name", "url", "secret"] {
            let mut a = base.clone();
            a.as_object_mut().unwrap().remove(missing);
            assert!(serde_json::from_value::<McpAdd>(a).is_err(), "{missing}");
        }
        assert!(serde_json::from_value::<McpNames>(json!(["a", "b"])).is_ok());
        for bad in [
            json!(["a", "a"]),
            json!(["uran"]),
            json!(["*"]),
            json!("a"),
            json!(vec!["a"; 17]),
        ] {
            assert!(serde_json::from_value::<McpNames>(bad.clone()).is_err(), "{bad}");
        }
    }
}

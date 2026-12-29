//! SSH 登入 (`ssh.*`，`docs/cli/ssh.md`)：目的地、host key 的規則 (core 的 `uran ssh` 共用) 與 WebUI 的參數、結果。
//! 私鑰不在任何訊息中。

use serde::{Deserialize, Deserializer, Serialize, de};

use crate::agents::Name;
use crate::domain::{parse_domain, split_port};

/// `ssh-add -h` 把帳號當成 pattern 比對：不收 `*`、`?`、`,`、`!`
pub fn valid_user(user: &str) -> bool {
    (1..=32).contains(&user.len())
        && !user.starts_with('-')
        && user.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// `帳號@主機[:port]` → (帳號, 主機, port)；port 省略時為 22，主機的規則同白名單的 `host:port`
pub fn parse_destination(s: &str) -> Result<(String, String, u16), &'static str> {
    const FORM: &str = "use user@host[:port]";
    let (user, host) = s.trim().split_once('@').ok_or(FORM)?;
    if !valid_user(user) {
        return Err("the user may use letters, digits, '.', '_' and '-'");
    }
    let (host, port) = parse_host(host)?;
    Ok((user.to_string(), host, port))
}

fn parse_host(host: &str) -> Result<(String, u16), &'static str> {
    let entry = if host.contains(':') {
        host.to_string()
    } else {
        format!("{host}:22")
    };
    let (entry, _) = parse_domain(&entry)?;
    match split_port(&entry) {
        (host, Some(port)) => Ok((host.to_string(), port)),
        _ => Err("use host[:port]"),
    }
}

/// 可以固定的 host key 類型，依優先順序
pub const HOST_KEY_KINDS: [&str; 5] = [
    "ssh-ed25519",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "ssh-rsa",
];

/// WebUI 的 `主機:port`：必須已是正規形式 (小寫、寫明 port)，不替使用者修正
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct HostPort(String);

impl HostPort {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for HostPort {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        match parse_host(&s) {
            Ok((host, port)) if format!("{host}:{port}") == s => Ok(Self(s)),
            Ok(_) => Err(de::Error::custom("enter the host in lowercase as host:port")),
            Err(why) => Err(de::Error::custom(why)),
        }
    }
}

fn user<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if valid_user(&s) {
        Ok(s)
    } else {
        Err(de::Error::custom("invalid user"))
    }
}

/// `類型 base64`；內容是否相符由 core 檢查
fn host_key<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    let ok = s.split_once(' ').is_some_and(|(kind, blob)| {
        HOST_KEY_KINDS.contains(&kind)
            && (16..=2048).contains(&blob.len())
            && blob.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
    });
    if ok {
        Ok(s)
    } else {
        Err(de::Error::custom("invalid host key"))
    }
}

/// `ssh.scan`：由主機連到 `host` 抓取它的 host key
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SshScan {
    pub host: HostPort,
}

/// `ssh.add`：產生一把新的 key (放寬)
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SshAdd {
    pub name: Name,
    pub environment: Name,
    #[serde(deserialize_with = "user")]
    pub user: String,
    pub host: HostPort,
    /// 使用者核對過指紋的 host key：`ssh.scan` 回傳的原樣
    #[serde(deserialize_with = "host_key")]
    pub host_key: String,
}

/// `ssh.edit` 的登入對象
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SshLogin {
    #[serde(deserialize_with = "user")]
    pub user: String,
    pub host: HostPort,
    /// 使用者核對過指紋的 host key；`主機:port` 不變時為 `null` (沿用原本固定的)
    #[serde(deserialize_with = "optional_host_key")]
    pub host_key: Option<String>,
}

fn optional_host_key<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    struct Checked(#[serde(deserialize_with = "host_key")] String);
    Ok(Option::<Checked>::deserialize(d)?.map(|c| c.0))
}

/// 私鑰檔文字的長度上限 (存成一行後另有 4095 bytes 的上限)
pub const MAX_PRIVATE_KEY: usize = 5 * 1024;

/// 貼上的私鑰檔；內容由 core 檢查。Debug 不顯示內容，錯誤訊息不含值
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct SshPrivateKey(String);

impl SshPrivateKey {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for SshPrivateKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SshPrivateKey(..)")
    }
}

impl<'de> Deserialize<'de> for SshPrivateKey {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // 不是字串時 serde 的訊息會含那個值 (例如數字)：一律換成固定的文字
        let bad = || de::Error::custom("invalid private key");
        let s = String::deserialize(d).map_err(|_| bad())?;
        let ok = (1..=MAX_PRIVATE_KEY).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_graphic() || matches!(b, b' ' | b'\n' | b'\r'));
        if ok { Ok(Self(s)) } else { Err(bad()) }
    }
}

/// 換 key 的方式
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SshNewKey {
    /// core 產生
    Generate,
    /// 使用者貼上的
    Paste(SshPrivateKey),
}

/// `ssh.edit`：修改已加入的 key。改登入對象或換 key 是放寬
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SshEdit {
    pub name: Name,
    /// 修改後的名稱；不改時與 `name` 相同
    pub new_name: Name,
    /// `null`：不變 (有多個目的地的 key 只能不變)
    #[serde(deserialize_with = "Option::deserialize")]
    pub login: Option<SshLogin>,
    /// `null`：不換 key
    #[serde(deserialize_with = "Option::deserialize")]
    pub new_key: Option<SshNewKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SshRemove {
    pub name: Name,
}

/// 整個 uran 最多幾把 key
pub const MAX_KEYS: usize = 32;

/// `ssh.pause`：暫停或恢復。1..=[`MAX_KEYS`] 把、不重複，有一把不能改就整批不改
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SshPause {
    #[serde(deserialize_with = "names")]
    pub names: Vec<String>,
    pub paused: bool,
}

fn names<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    crate::wire::batch(Vec::deserialize(d)?, MAX_KEYS, |s| Name::parse(s).is_ok())
}

// ---- 結果 ----

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshScanned {
    /// `類型 base64`
    pub host_key: String,
    /// `SHA256:…`
    pub fingerprint: String,
    /// 這是設定的 GitLab 主機：以 SSH push 不經 uran 的秘密掃描與核准
    pub gitlab: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshAdded {
    pub key: SshKeyView,
    /// 簽章容器沒有在執行 (例如 Environment 的第一把 key)：要 `uran start` 才能使用
    pub start: bool,
}

/// `ssh.edit` 已存檔，但沒有完全套用的部分
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SshProblem {
    /// egress 沒有重建：既有的連線可能還在，要 `uran start`
    Egress,
    /// 簽章容器還沒載入 key，daemon 會再試
    Load,
    /// 改名後，舊名稱的私鑰檔刪不掉
    OldFile,
}

/// 已存檔時一律回修改後的 key，沒有套用的部分在 `problems`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshEdited {
    pub key: SshKeyView,
    /// 同 [`SshAdded::start`]
    pub start: bool,
    pub problems: Vec<SshProblem>,
}

/// `environments.list` 中的一把 key
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshKeyView {
    pub name: String,
    /// `帳號@主機:port`
    pub destinations: Vec<String>,
    /// 公鑰的指紋；私鑰讀不到時為 null
    pub fingerprint: Option<String>,
    /// 要加進主機 `authorized_keys` 的一行；私鑰讀不到時為 null
    pub authorized_key: Option<String>,
    /// 固定的 host key 的指紋
    pub host_fingerprints: Vec<String>,
    /// 暫停中：不能登入，目的地也不放行
    #[serde(default)]
    pub paused: bool,
}

/// `ssh.pause` 的結果
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshPaused {
    /// 恢復了，但簽章容器沒有在執行：要 `uran start` 才能使用
    pub start: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILZ4FXtKVw/c4NjSRemdcUTpaIT+xe0ITOYSmHpG9lg5";

    #[test]
    fn hosts_must_already_be_canonical() {
        let scan = |h: &str| serde_json::from_value::<SshScan>(serde_json::json!({"host": h}));
        for ok in ["prod.example.com:22", "10.0.0.5:2222", "nas.lan:22"] {
            assert_eq!(scan(ok).unwrap().host.as_str(), ok);
        }
        for bad in [
            "",
            "prod.example.com",
            "Prod.example.com:22",
            " prod.example.com:22",
            "prod.example.com:22\n",
            "prod.example.com:022",
            "prod.example.com:0",
            "prod.example.com:65536",
            ".example.com:22",
            "*.example.com:22",
            "-oProxyCommand=x:22",
            "a@prod.example.com:22",
            "localhost:22",
            "127.0.0.1:22",
            "127.1:22",
            "2130706433:22",
            "0x7f.0.0.1:22",
            "0.0.0.0:22",
            "169.254.169.254:80",
            "10.231.0.10:22",
            "metadata.google.internal:80",
            "host.docker.internal:22",
            "127.0.0.1.nip.io:22",
            "[::1]:22",
            "::1:22",
            "prod.example.com:3128",
            "ｐrod.example.com:22",
        ] {
            assert!(scan(bad).is_err(), "{bad:?}");
        }
        assert!(serde_json::from_str::<SshScan>(r#"{"host":"a.example:22","port":22}"#).is_err());
        assert!(serde_json::from_str::<SshScan>(r#"{"host":"a.example:22","host":"b.example:22"}"#).is_err());
    }

    #[test]
    fn edits_are_strict_and_never_show_the_pasted_key() {
        let base = serde_json::json!({"name": "prod", "new_name": "web",
            "login": {"user": "deploy", "host": "prod.example.com:22", "host_key": KEY},
            "new_key": {"paste": "-----BEGIN X-----\r\nc2VjcmV0\n-----END X-----\n"}});
        let with = |path: &str, v: serde_json::Value| {
            let mut a = base.clone();
            match path.split_once('.') {
                Some((o, k)) => a[o][k] = v,
                None => a[path] = v,
            }
            serde_json::from_value::<SshEdit>(a)
        };
        let ok = with("name", "prod".into()).unwrap();
        assert!(!format!("{ok:?}").contains("c2VjcmV0"));
        assert_eq!(serde_json::to_value(&ok).unwrap(), base);
        for (k, v) in [
            ("login", serde_json::Value::Null),
            ("login.host_key", serde_json::Value::Null),
            ("new_key", serde_json::Value::Null),
            ("new_key", "generate".into()),
        ] {
            assert!(with(k, v.clone()).is_ok(), "{k} {v}");
        }
        for (k, v) in [
            ("name", serde_json::json!("../github")),
            ("new_name", serde_json::json!("Prod")),
            ("new_name", serde_json::json!(null)),
            ("environment", serde_json::json!("other")),
            ("login.user", serde_json::json!("*")),
            ("login.host", serde_json::json!("127.0.0.1:22")),
            ("login.host", serde_json::json!("Prod.example.com:22")),
            ("login.host_key", serde_json::json!(format!("{KEY}\n* {KEY}"))),
            ("login.port", serde_json::json!(22)),
            ("new_key", serde_json::json!("paste")),
            ("new_key", serde_json::json!({"paste": ""})),
            ("new_key", serde_json::json!({"paste": 73737373})),
            ("new_key", serde_json::json!({"paste": "73737373\u{0}"})),
            ("new_key", serde_json::json!({"paste": "73737373 密"})),
            ("new_key", serde_json::json!({"paste": "7".repeat(MAX_PRIVATE_KEY + 1)})),
            ("new_key", serde_json::json!({"paste": "73737373", "generate": null})),
        ] {
            let e = with(k, v.clone()).expect_err(&format!("{k} {v}")).to_string();
            assert!(!e.contains("73737373"), "{e}");
        }
        for missing in ["name", "new_name", "login", "new_key"] {
            let mut a = base.clone();
            a.as_object_mut().unwrap().remove(missing);
            assert!(serde_json::from_value::<SshEdit>(a).is_err(), "{missing}");
        }
        let mut a = base.clone();
        a["login"].as_object_mut().unwrap().remove("host_key");
        assert!(serde_json::from_value::<SshEdit>(a).is_err());
    }

    #[test]
    fn add_takes_one_user_one_host_and_one_host_key() {
        let base = serde_json::json!({"name": "prod", "environment": "default", "user": "deploy",
            "host": "prod.example.com:22", "host_key": KEY});
        let with = |k: &str, v: serde_json::Value| {
            let mut a = base.clone();
            a[k] = v;
            serde_json::from_value::<SshAdd>(a)
        };
        assert!(with("name", "prod".into()).is_ok());
        for (k, v) in [
            ("name", "Prod"),
            ("name", "../github"),
            ("name", ""),
            ("environment", "a/b"),
            ("user", "*"),
            ("user", "a,b"),
            ("user", "!a"),
            ("user", "-oProxyCommand=x"),
            ("user", "a b"),
            ("user", "a@b"),
            ("user", ""),
            ("host", "prod.example.com"),
            ("host_key", ""),
            ("host_key", "ssh-ed25519"),
            ("host_key", "ssh-dss AAAAC3NzaC1lZDI1NTE5AAAA"),
            ("host_key", &format!("* {KEY}")),
            ("host_key", &format!("{KEY}\n* {KEY}")),
            ("host_key", &format!("{KEY} comment")),
            ("host_key", &format!("ssh-rsa {}", "A".repeat(2049))),
            // 不能帶私鑰
            ("private_key", "x"),
        ] {
            assert!(with(k, v.into()).is_err(), "{k} {v:?}");
        }
    }
}

//! SSH 金鑰 (`uran ssh`)：私鑰只交給每個 Environment 各自的簽章容器 (`ssh-agent`，沒有網路、只在記憶體)，agent 只拿得到
//! 簽章用的 socket。每把 key 以 `ssh-add -h` 限定「帳號@主機」：主機以使用者提供的 host key 辨認，連到別處時拒絕簽章。

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::error::{Error, Result};

/// 秘密的名稱：`ssh-<名稱>`，值是 OpenSSH 私鑰的 base64 內容 (一行)
pub const SECRET_PREFIX: &str = "ssh-";
/// 簽章容器的 volume 在兩邊的掛載點 (agent 唯讀) 與 socket
pub const SOCKET_DIR: &str = "/run/uran-ssh";
/// 掛進兩邊的 `known_hosts` 的目錄：`<Environment>/known_hosts`，以及限定各把 key 用的 `<Environment>/key-<名稱>`
pub const CONFIG_DIR: &str = "config/ssh";
const MAX_KEYS: usize = 32;
const MAX_LIST: usize = 16;
const BEGIN: &str = "-----BEGIN OPENSSH PRIVATE KEY-----";
const END: &str = "-----END OPENSSH PRIVATE KEY-----";

/// `[ssh.<名稱>]`
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    pub environment: String,
    /// `帳號@主機:port`
    pub destinations: Vec<String>,
    /// `主機 類型 base64` (主機是 `destinations` 中的，不含 port)
    pub host_keys: Vec<String>,
}

/// 拆開的目的地
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    pub user: String,
    pub host: String,
    pub port: u16,
}

impl Destination {
    /// `帳號@主機[:port]` (port 省略時為 22)。主機的規則同白名單的 `host:port`
    pub fn parse(s: &str) -> Result<Destination> {
        let bad = |why: &str| Error::new(format!("invalid destination {s:?}: {why}"));
        let (user, host) = s.trim().split_once('@').ok_or_else(|| bad("use user@host[:port]"))?;
        // `ssh-add -h` 把帳號當成 pattern 比對：不收 `*`、`?`、`,`、`!`
        let user_ok = (1..=32).contains(&user.len())
            && !user.starts_with('-')
            && user.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
        if !user_ok {
            return Err(bad("the user may use letters, digits, '.', '_' and '-'"));
        }
        let entry = if host.contains(':') {
            host.to_string()
        } else {
            format!("{host}:22")
        };
        let (entry, _) = uran_web_proto::parse_domain(&entry).map_err(bad)?;
        match uran_web_proto::split_port(&entry) {
            (host, Some(port)) => Ok(Destination {
                user: user.to_string(),
                host: host.to_string(),
                port,
            }),
            _ => Err(bad("use user@host[:port]")),
        }
    }

    pub fn entry(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    /// `known_hosts` 中的主機寫法
    fn known_name(&self) -> String {
        if self.port == 22 {
            self.host.clone()
        } else {
            format!("[{}]:{}", self.host, self.port)
        }
    }
}

impl std::fmt::Display for Destination {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}@{}:{}", self.user, self.host, self.port)
    }
}

pub fn valid_name(n: &str) -> bool {
    (1..=32).contains(&n.len())
        && n.starts_with(|c: char| c.is_ascii_lowercase())
        && n.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub fn service(env: &str) -> String {
    format!("ssh-{env}")
}

pub fn container(env: &str) -> String {
    format!("uran-ssh-{env}")
}

fn valid_host_key(kind: &str, blob: &str) -> bool {
    matches!(
        kind,
        "ssh-ed25519" | "ssh-rsa" | "ecdsa-sha2-nistp256" | "ecdsa-sha2-nistp384" | "ecdsa-sha2-nistp521"
    ) && (16..=2048).contains(&blob.len())
        && decode64(blob)
            .is_some_and(|b| b.starts_with(&(kind.len() as u32).to_be_bytes()) && b[4..].starts_with(kind.as_bytes()))
}

impl Key {
    pub fn parsed(&self) -> Result<Vec<Destination>> {
        self.destinations.iter().map(|d| Destination::parse(d)).collect()
    }

    fn check(&self, name: &str) -> Result<()> {
        let bad = |why: String| Err(Error::new(format!("ssh.{name}: {why}")));
        if !valid_name(name) {
            return bad("names use a-z, 0-9 and '-', starting with a letter (up to 32)".into());
        }
        if self.destinations.is_empty() || self.destinations.len() > MAX_LIST {
            return bad(format!("1 to {MAX_LIST} destinations"));
        }
        let dests = self.parsed()?;
        for (d, text) in dests.iter().zip(&self.destinations) {
            if d.to_string() != *text {
                return bad(format!("invalid destination {text:?}"));
            }
        }
        for line in &self.host_keys {
            let parts: Vec<&str> = line.split(' ').collect();
            let ok = matches!(parts[..], [host, kind, blob]
                if dests.iter().any(|d| d.host == host) && valid_host_key(kind, blob));
            if !ok {
                return bad("invalid host key".into());
            }
        }
        // 沒有 host key 的主機無法限定，key 會對任何主機簽章
        match dests
            .iter()
            .find(|d| !self.host_keys.iter().any(|l| l.split(' ').next() == Some(&d.host)))
        {
            Some(d) => bad(format!("no host key for {}", d.host)),
            None => Ok(()),
        }
    }
}

/// 設定的檢查 ([`Config::check`])。Environment 是否存在由 `uran ssh add` 與產生 compose 時處理
pub fn check(cfg: &Config) -> Result<()> {
    if cfg.ssh.len() > MAX_KEYS {
        return Err(Error::new(format!("at most {MAX_KEYS} SSH keys")));
    }
    cfg.ssh.iter().try_for_each(|(name, k)| k.check(name))
}

/// 這個 Environment 的 key (不合法的不算：不放行、不載入)
pub fn keys_of<'a>(cfg: &'a Config, env: &'a str) -> impl Iterator<Item = (&'a String, &'a Key)> {
    cfg.ssh
        .iter()
        .filter(move |(name, k)| k.environment == env && k.check(name).is_ok())
}

pub fn enabled(cfg: &Config, env: &str) -> bool {
    keys_of(cfg, env).next().is_some()
}

/// egress 要放行的 `host:port`
pub fn grants(cfg: &Config, env: &str) -> Vec<String> {
    keys_of(cfg, env)
        .flat_map(|(_, k)| k.parsed().unwrap_or_default())
        .map(|d| d.entry())
        .collect()
}

/// 能登入的 `帳號@主機:port`
pub fn logins(cfg: &Config, env: &str) -> Vec<String> {
    keys_of(cfg, env)
        .flat_map(|(_, k)| k.destinations.iter().cloned())
        .collect()
}

/// Environment 的 `known_hosts` (agent 的 ssh 使用)
pub fn render_known_hosts(cfg: &Config, env: &str) -> String {
    known_hosts(keys_of(cfg, env).map(|(_, k)| k))
}

/// 這些 key 的 `known_hosts`。`ssh-add -h` 以主機名稱查、ssh 連非 22 的 port 時以 `[主機]:port` 查：兩種都寫。
/// 限定 key 時只用它自己的 (同一個主機名稱的不同 port 可能是另一把 key 的機器)
pub fn known_hosts<'a>(keys: impl Iterator<Item = &'a Key>) -> String {
    let mut lines = std::collections::BTreeSet::new();
    for k in keys {
        for d in k.parsed().unwrap_or_default() {
            for line in &k.host_keys {
                if let Some((host, key)) = line.split_once(' ')
                    && host == d.host
                {
                    lines.insert(format!("{host} {key}\n"));
                    lines.insert(format!("{} {key}\n", d.known_name()));
                }
            }
        }
    }
    let mut out = String::from("# 由 uran 依 settings.toml 的 ssh 產生；請勿手動修改\n");
    out.extend(lines);
    out
}

/// 由使用者的 `known_hosts` 取出這些目的地的 host key (`主機 類型 base64`)；缺任何一個主機時失敗
pub fn host_keys(known_hosts: &str, dests: &[Destination]) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for d in dests {
        let want = d.known_name();
        let mut found = false;
        for line in known_hosts.lines() {
            let mut f = line.split_whitespace();
            let (Some(hosts), Some(kind), Some(blob)) = (f.next(), f.next(), f.next()) else {
                continue;
            };
            // `@revoked`、`@cert-authority` 與註解的第一欄不會等於主機
            if hosts.split(',').any(|h| h.eq_ignore_ascii_case(&want)) && valid_host_key(kind, blob) {
                found = true;
                let entry = format!("{} {kind} {blob}", d.host);
                if !out.contains(&entry) {
                    out.push(entry);
                }
            }
        }
        if !found {
            return Err(Error::new(format!(
                "the known_hosts file has no key for {want} (hashed entries cannot be read); create one with \
                 `ssh-keyscan -p {} {} > file` and compare its fingerprint (`ssh-keygen -lf file`) with the server's",
                d.port, d.host
            )));
        }
    }
    Ok(out)
}

fn decode64(s: &str) -> Option<Vec<u8>> {
    let body = s.trim_end_matches('=');
    if s.len() - body.len() > 2 || !s.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(body.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for b in body.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// OpenSSH 私鑰檔 → 存成秘密的一行 (base64 內容)。只收沒有密語的 OpenSSH 格式：簽章容器無法詢問密語
pub fn parse_private_key(text: &str) -> Result<String> {
    let bad = || {
        Error::new(
            "not an OpenSSH private key; convert it with `ssh-keygen -p -f <copy of the key>` (this rewrites the file)",
        )
    };
    let body = text
        .trim()
        .strip_prefix(BEGIN)
        .and_then(|t| t.strip_suffix(END))
        .ok_or_else(bad)?;
    let line: String = body.split_whitespace().collect();
    fingerprint(&line)?;
    Ok(line)
}

/// 秘密的值 → 公鑰的 fingerprint (`SHA256:…`，與 `ssh-add -l` 相同)。有密語或格式不對時失敗
pub fn fingerprint(line: &str) -> Result<String> {
    let bad = || Error::new("not an OpenSSH private key");
    let data = decode64(line).ok_or_else(bad)?;
    let mut rest = data.strip_prefix(b"openssh-key-v1\0").ok_or_else(bad)?;
    let mut field = || -> Option<&[u8]> {
        let (len, tail) = rest.split_at_checked(4)?;
        let (value, tail) = tail.split_at_checked(u32::from_be_bytes(len.try_into().ok()?) as usize)?;
        rest = tail;
        Some(value)
    };
    let cipher = field().ok_or_else(bad)?;
    if cipher != b"none" {
        return Err(Error::new(
            "the key has a passphrase, which the signing container cannot ask for; use a dedicated key without one",
        ));
    }
    let _kdf = field().ok_or_else(bad)?;
    let _options = field().ok_or_else(bad)?;
    // 只有一把 key
    rest = rest.strip_prefix(&1u32.to_be_bytes()).ok_or_else(bad)?;
    let (len, tail) = rest.split_at_checked(4).ok_or_else(bad)?;
    let len = u32::from_be_bytes(len.try_into().map_err(|_| bad())?) as usize;
    let public = tail.get(..len).ok_or_else(bad)?;
    let hash = crate::sanitize::base64(&Sha256::digest(public));
    Ok(format!("SHA256:{}", hash.trim_end_matches('=')))
}

/// 秘密的值 → 交給 `ssh-add -` 的私鑰檔
pub fn private_key_file(line: &str) -> String {
    let mut out = format!("{BEGIN}\n");
    for chunk in line.as_bytes().chunks(70) {
        out.push_str(&String::from_utf8_lossy(chunk));
        out.push('\n');
    }
    out.push_str(END);
    out.push('\n');
    out
}

/// 建議加進主機 `authorized_keys` 的選項：關閉轉發，避免那台主機成為跳板
pub const AUTHORIZED_KEYS_HINT: &str = "restrict,pty";

#[cfg(test)]
pub mod tests {
    use super::*;

    /// OpenSSH 私鑰的格式 (內容是假的)：magic、cipher、kdf、kdf 選項、1、公鑰、私鑰
    fn key_blob(cipher: &str, seed: u8) -> String {
        let field = |b: &[u8]| [&(b.len() as u32).to_be_bytes()[..], b].concat();
        let public = [field(b"ssh-ed25519"), field(&[seed; 32])].concat();
        crate::sanitize::base64(
            &[
                b"openssh-key-v1\0".to_vec(),
                field(cipher.as_bytes()),
                field(b"none"),
                field(b""),
                1u32.to_be_bytes().to_vec(),
                field(&public),
                field(&[9; 136]),
            ]
            .concat(),
        )
    }

    /// 秘密的值；`seed` 不同就是不同的 key
    pub fn private_key(seed: u8) -> String {
        key_blob("none", seed)
    }

    pub fn key_file() -> String {
        private_key_file(&key_blob("none", 7))
    }

    /// host 的公鑰 (測試時產生，沒有使用在任何地方)
    pub const HOST: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILZ4FXtKVw/c4NjSRemdcUTpaIT+xe0ITOYSmHpG9lg5";

    pub fn key(env: &str, dest: &str) -> Key {
        let d = Destination::parse(dest).unwrap();
        Key {
            environment: env.into(),
            destinations: vec![d.to_string()],
            host_keys: vec![format!("{} {HOST}", d.host)],
        }
    }

    #[test]
    fn destinations_are_one_user_on_one_host() {
        let d = Destination::parse("deploy@Prod.example.com").unwrap();
        assert_eq!(d.to_string(), "deploy@prod.example.com:22");
        assert_eq!(
            Destination::parse("a.b_c-1@10.0.0.5:2222").unwrap().entry(),
            "10.0.0.5:2222"
        );
        for bad in [
            "prod.example.com",
            "@prod.example.com",
            "*@prod.example.com",
            "a?@prod.example.com",
            "a,b@x.example",
            "!a@x.example",
            "-oProxyCommand=x@x.example",
            "a b@x.example",
            "a@*.example.com",
            "a@.example.com",
            "a@x.example:0",
            "a@b@x.example",
            "a@localhost",
            "a@127.0.0.1",
            "a@audit.invalid",
            "a@x.example\n",
            "a@x.example>b.example",
            "",
        ] {
            // 尾端換行由 trim 去掉，仍是同一個主機
            if bad.ends_with('\n') {
                assert_eq!(Destination::parse(bad).unwrap().entry(), "x.example:22");
                continue;
            }
            assert!(Destination::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn private_keys_round_trip_and_passphrases_are_refused() {
        let line = parse_private_key(&key_file()).unwrap();
        assert!(!line.contains(char::is_whitespace));
        // 公鑰 (ssh-ed25519、32 個 0x07) 的 SHA-256，另以 python hashlib 算出
        assert_eq!(
            fingerprint(&line).unwrap(),
            "SHA256:gNSIRW+2Iyiuvsdp/bgjy38bvWHw6wQm3tuoXrl3WjQ"
        );
        assert_eq!(private_key_file(&line), key_file());
        let locked = private_key_file(&key_blob("aes256-ctr", 7));
        assert!(parse_private_key(&locked).unwrap_err().0.contains("passphrase"));
        for bad in [
            "",
            "ssh-ed25519 AAAA",
            "-----BEGIN RSA PRIVATE KEY-----\nAAAA\n-----END RSA PRIVATE KEY-----",
        ] {
            assert!(parse_private_key(bad).is_err());
        }
        assert!(fingerprint(&line[..40]).is_err());
    }

    #[test]
    fn host_keys_come_from_exact_entries() {
        let dests = [
            Destination::parse("a@x.example").unwrap(),
            Destination::parse("a@y.example:2222").unwrap(),
        ];
        let known = format!("# c\nX.example,10.0.0.1 {HOST} comment\n[y.example]:2222 {HOST}\nz.example {HOST}\n");
        assert_eq!(
            host_keys(&known, &dests).unwrap(),
            [format!("x.example {HOST}"), format!("y.example {HOST}")]
        );
        for bad in [
            format!("x.example.evil {HOST}\n"),
            format!("*.example {HOST}\n"),
            format!("@revoked x.example {HOST}\n"),
            format!("|1|c2FsdA==|aGFzaA== {HOST}\n"),
            "x.example ssh-ed25519 AAAA\n".into(),
            // 類型與內容不符
            format!("x.example ssh-rsa {}\n", HOST.split(' ').nth(1).unwrap()),
            // 22 的 key 不用在 2222
            format!("y.example {HOST}\n"),
        ] {
            let d = if bad.starts_with('y') { &dests[1..] } else { &dests[..1] };
            assert!(host_keys(&bad, d).is_err(), "{bad}");
        }
    }

    #[test]
    fn invalid_entries_are_not_used() {
        let mut cfg = Config::default();
        cfg.ssh.insert("prod".into(), key("default", "a@x.example:2222"));
        assert!(check(&cfg).is_ok());
        assert_eq!(grants(&cfg, "default"), ["x.example:2222"]);
        assert!(grants(&cfg, "other").is_empty());
        let known = render_known_hosts(&cfg, "default");
        assert!(
            known.contains(&format!("\nx.example {HOST}\n")) && known.contains(&format!("\n[x.example]:2222 {HOST}\n"))
        );
        // 沒有 host key (無法限定主機)、host key 屬於別的主機、換行夾帶
        type Break = fn(&mut Key);
        let breaks: [Break; 4] = [
            |k| k.host_keys.clear(),
            |k| k.host_keys = vec![format!("y.example {HOST}")],
            |k| k.host_keys.push(format!("x.example {HOST}\n* {HOST}")),
            |k| k.destinations.push("a@localhost:22".into()),
        ];
        for b in breaks {
            let mut bad = cfg.clone();
            b(bad.ssh.get_mut("prod").unwrap());
            assert!(check(&bad).is_err());
            assert!(grants(&bad, "default").is_empty() && !enabled(&bad, "default"));
        }
    }
}

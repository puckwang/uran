//! SSH 金鑰 (`uran ssh`)：私鑰只交給每個 Environment 各自的簽章容器 (`ssh-agent`，沒有網路、只在記憶體)，agent 只拿得到
//! 簽章用的 socket。每把 key 以 `ssh-add -h` 限定「帳號@主機」：主機以使用者提供的 host key 辨認，連到別處時拒絕簽章。

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::error::{Error, Result};
use uran_web_proto::ssh::{HOST_KEY_KINDS, MAX_KEYS};

/// 秘密的名稱：`ssh-<名稱>`，值是 OpenSSH 私鑰的 base64 內容 (一行)
pub const SECRET_PREFIX: &str = "ssh-";
/// 簽章容器的 volume 在兩邊的掛載點 (agent 唯讀) 與 socket
pub const SOCKET_DIR: &str = "/run/uran-ssh";
/// 掛進兩邊的 `known_hosts` 的目錄：`<Environment>/known_hosts`，以及限定各把 key 用的 `<Environment>/key-<名稱>`
pub const CONFIG_DIR: &str = "config/ssh";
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
    /// 暫停中 (`uran ssh pause`)：不載入簽章容器，目的地也不放行；私鑰留著
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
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
        let (user, host, port) = uran_web_proto::ssh::parse_destination(s)
            .map_err(|why| Error::new(format!("invalid destination {s:?}: {why}")))?;
        Ok(Destination { user, host, port })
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

pub(crate) fn valid_host_key(kind: &str, blob: &str) -> bool {
    HOST_KEY_KINDS.contains(&kind)
        && (16..=2048).contains(&blob.len())
        && decode64(blob)
            .is_some_and(|b| b.starts_with(&(kind.len() as u32).to_be_bytes()) && b[4..].starts_with(kind.as_bytes()))
}

impl Key {
    pub fn parsed(&self) -> Result<Vec<Destination>> {
        self.destinations.iter().map(|d| Destination::parse(d)).collect()
    }

    /// 固定的 host key 的指紋
    pub fn host_fingerprints(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .host_keys
            .iter()
            .filter_map(|l| host_key_fingerprint(l.split_once(' ')?.1).ok())
            .collect();
        out.sort();
        out.dedup();
        out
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

/// 這個 Environment 的 key，含暫停的 (不合法的不算)
fn all_of<'a>(cfg: &'a Config, env: &'a str) -> impl Iterator<Item = (&'a String, &'a Key)> {
    cfg.ssh
        .iter()
        .filter(move |(name, k)| k.environment == env && k.check(name).is_ok())
}

/// 這個 Environment 可以使用的 key (不合法與暫停的不算：不放行、不載入)
pub fn keys_of<'a>(cfg: &'a Config, env: &'a str) -> impl Iterator<Item = (&'a String, &'a Key)> {
    all_of(cfg, env).filter(|(_, k)| !k.paused)
}

/// 要有簽章容器。只剩暫停的 key 時也算：恢復時直接載入，不必 `uran start`
pub fn enabled(cfg: &Config, env: &str) -> bool {
    all_of(cfg, env).next().is_some()
}

/// egress 要放行的 `host:port`
pub fn grants(cfg: &Config, env: &str) -> Vec<String> {
    keys_of(cfg, env)
        .flat_map(|(_, k)| k.parsed().unwrap_or_default())
        .map(|d| d.entry())
        .collect()
}

/// 這個 Environment 的 key，給 WebUI (不含私鑰)
pub fn views(cfg: &Config, home: &crate::home::Home, env: &str) -> Vec<uran_web_proto::ssh::SshKeyView> {
    all_of(cfg, env).map(|(name, k)| view(home, name, k)).collect()
}

pub fn view(home: &crate::home::Home, name: &str, k: &Key) -> uran_web_proto::ssh::SshKeyView {
    let line = crate::secrets::get(home, &format!("{SECRET_PREFIX}{name}"))
        .ok()
        .flatten();
    uran_web_proto::ssh::SshKeyView {
        name: name.into(),
        destinations: k.destinations.clone(),
        fingerprint: line.as_deref().and_then(|l| fingerprint(l).ok()),
        authorized_key: line.as_deref().and_then(|l| authorized_key(name, l).ok()),
        host_fingerprints: k.host_fingerprints(),
        paused: k.paused,
    }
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

/// `類型 base64` 的 host key → fingerprint (與 `ssh-keygen -lf` 相同)
pub fn host_key_fingerprint(key: &str) -> Result<String> {
    key.split_once(' ')
        .filter(|(kind, blob)| valid_host_key(kind, blob))
        .and_then(|(_, blob)| decode64(blob))
        .map(|b| sha256_fingerprint(&b))
        .ok_or_else(|| Error::new("invalid host key"))
}

/// `ssh-keyscan` 的輸出 → 一個 host key (`類型 base64`)：ed25519 優先。主機一欄不看，因為只掃一個位址
pub fn scanned_host_key(output: &str) -> Option<String> {
    let keys: Vec<(&str, &str)> = output
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut f = l.split_whitespace().skip(1);
            Some((f.next()?, f.next()?))
        })
        .filter(|(kind, blob)| valid_host_key(kind, blob))
        .collect();
    HOST_KEY_KINDS
        .iter()
        .find_map(|want| keys.iter().find(|(kind, _)| kind == want))
        .map(|(kind, blob)| format!("{kind} {blob}"))
}

/// 由主機連線的位址：任何一個解析結果是本機、link-local (含 metadata)、multicast 或 uran 的網段就拒絕
/// (同 egress 的 `BLOCKED_DESTINATIONS`)
pub fn scan_address(addrs: &[std::net::IpAddr]) -> Option<std::net::IpAddr> {
    use std::net::IpAddr;
    let blocked = |ip: &IpAddr| match ip {
        IpAddr::V4(v4) => uran_web_proto::domain::forbidden_ip(*v4),
        IpAddr::V6(v6) => {
            v6.to_ipv4().is_some_and(uran_web_proto::domain::forbidden_ip)
                || v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_unicast_link_local()
                || v6.is_multicast()
                || *v6 == std::net::Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254)
        }
    };
    if addrs.iter().any(blocked) {
        return None;
    }
    addrs.iter().find(|a| a.is_ipv4()).or(addrs.first()).copied()
}

pub(crate) fn decode64(s: &str) -> Option<Vec<u8>> {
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
    // 不支援的類型 (DSA、需要實體金鑰的 sk-*) 載入時才會失敗，那時舊的 key 已經收回
    let kind = public_key(&line)?;
    if !HOST_KEY_KINDS.contains(&kind.split(' ').next().unwrap_or_default()) {
        return Err(Error::new("unsupported key type; use ed25519, ECDSA or RSA"));
    }
    if !complete(&line) {
        return Err(Error::new(
            "the private key is incomplete or damaged; copy the whole file",
        ));
    }
    Ok(line)
}

/// 公鑰之後剛好是一段私鑰，且開頭兩個 checkint 相同 (沒有密語時)：貼上時少了一段就不會符合
fn complete(line: &str) -> bool {
    let check = || -> Option<bool> {
        let data = decode64(line)?;
        let mut rest = data.strip_prefix(b"openssh-key-v1\0")?;
        let field = |rest: &mut &[u8]| -> Option<Vec<u8>> {
            let (len, tail) = rest.split_at_checked(4)?;
            let (value, tail) = tail.split_at_checked(u32::from_be_bytes(len.try_into().ok()?) as usize)?;
            *rest = tail;
            Some(value.to_vec())
        };
        for _ in 0..3 {
            field(&mut rest)?;
        }
        rest = rest.get(4..)?;
        field(&mut rest)?;
        let private = field(&mut rest)?;
        Some(rest.is_empty() && private.len() > 8 && private[..4] == private[4..8])
    };
    check().unwrap_or(false)
}

/// 秘密的值 → 公鑰。有密語或格式不對時失敗
fn public_blob(line: &str) -> Result<Vec<u8>> {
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
    Ok(public.to_vec())
}

fn sha256_fingerprint(blob: &[u8]) -> String {
    let hash = crate::sanitize::base64(&Sha256::digest(blob));
    format!("SHA256:{}", hash.trim_end_matches('='))
}

/// 秘密的值 → 公鑰的 fingerprint (`SHA256:…`，與 `ssh-add -l` 相同)。有密語或格式不對時失敗
pub fn fingerprint(line: &str) -> Result<String> {
    Ok(sha256_fingerprint(&public_blob(line)?))
}

/// 秘密的值 → 要加進主機 `authorized_keys` 的一行
pub fn authorized_key(name: &str, line: &str) -> Result<String> {
    Ok(format!("{AUTHORIZED_KEYS_HINT} {} uran-{name}", public_key(line)?))
}

/// 秘密的值 → 公鑰 (`類型 base64`)
pub fn public_key(line: &str) -> Result<String> {
    let blob = public_blob(line)?;
    let kind = blob
        .split_at_checked(4)
        .and_then(|(len, rest)| rest.get(..u32::from_be_bytes(len.try_into().ok()?) as usize))
        .and_then(|k| std::str::from_utf8(k).ok())
        .filter(|k| !k.is_empty() && k.bytes().all(|b| b.is_ascii_graphic()))
        .ok_or_else(|| Error::new("not an OpenSSH private key"))?;
    Ok(format!("{kind} {}", crate::sanitize::base64(&blob)))
}

/// 產生一把 ed25519 key，回傳秘密的值 (同 [`parse_private_key`])
pub fn generate(name: &str) -> Result<String> {
    let bad = |_| Error::new("cannot generate an SSH key");
    let pair = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).map_err(bad)?;
    let public: [u8; 32] = rcgen::PublicKeyData::der_bytes(&pair)
        .try_into()
        .map_err(|_| Error::new("cannot generate an SSH key"))?;
    // PKCS#8 (RFC 8410)：版本與演算法之後是 OCTET STRING { OCTET STRING { 32 bytes } }
    const HEAD: &[u8] = &[0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20];
    let der = pair.serialize_der();
    let seed = der
        .windows(HEAD.len())
        .position(|w| w == HEAD)
        .and_then(|i| der.get(i + HEAD.len()..i + HEAD.len() + 32))
        .ok_or_else(|| Error::new("cannot generate an SSH key"))?;
    Ok(encode_ed25519(seed, &public, &format!("uran-{name}")))
}

/// `openssh-key-v1` 格式 (OpenSSH 的 PROTOCOL.key)，沒有密語
fn encode_ed25519(seed: &[u8], public: &[u8; 32], comment: &str) -> String {
    fn field(out: &mut Vec<u8>, b: &[u8]) {
        out.extend((b.len() as u32).to_be_bytes());
        out.extend(b);
    }
    let mut blob = Vec::new();
    field(&mut blob, b"ssh-ed25519");
    field(&mut blob, public);
    // 兩個相同的 checkint：只用來確認解密正確，沒有密語時任何值都可以
    let check = &Sha256::digest(public)[..4];
    let mut private = [check, check].concat();
    field(&mut private, b"ssh-ed25519");
    field(&mut private, public);
    field(&mut private, &[seed, public].concat());
    field(&mut private, comment.as_bytes());
    let pad = private.len().next_multiple_of(8) - private.len();
    private.extend((1..=pad as u8).collect::<Vec<_>>());
    let mut out = b"openssh-key-v1\0".to_vec();
    field(&mut out, b"none");
    field(&mut out, b"none");
    field(&mut out, b"");
    out.extend(1u32.to_be_bytes());
    field(&mut out, &blob);
    field(&mut out, &private);
    crate::sanitize::base64(&out)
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
        blob_of("ssh-ed25519", cipher, seed)
    }

    fn blob_of(kind: &str, cipher: &str, seed: u8) -> String {
        let field = |b: &[u8]| [&(b.len() as u32).to_be_bytes()[..], b].concat();
        let public = [field(kind.as_bytes()), field(&[seed; 32])].concat();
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
            paused: false,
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
        for kind in ["ssh-dss", "sk-ssh-ed25519@openssh.com"] {
            let e = parse_private_key(&private_key_file(&blob_of(kind, "none", 7))).unwrap_err();
            assert!(e.0.contains("unsupported"), "{}", e.0);
        }
        // 少了中間或結尾的一段：公鑰還讀得到，但不完整
        for cut in [
            line[..line.len() - 40].to_string(),
            format!("{}{}", &line[..160], &line[200..]),
        ] {
            assert!(fingerprint(&cut).is_ok());
            let e = parse_private_key(&private_key_file(&cut)).unwrap_err();
            assert!(e.0.contains("incomplete"), "{}", e.0);
        }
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

    /// 固定的 seed 與公鑰 (RFC 8032 的第一組測試向量)；整個檔案另以 `ssh-keygen -y`、`-lf` 核對
    #[test]
    fn generated_keys_are_openssh_files() {
        let hex = |h: &str| -> Vec<u8> {
            (0..h.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap())
                .collect()
        };
        let seed = hex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60");
        let public: [u8; 32] = hex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
            .try_into()
            .unwrap();
        let line = encode_ed25519(&seed, &public, "uran-prod");
        assert_eq!(parse_private_key(&private_key_file(&line)).unwrap(), line);
        assert_eq!(
            fingerprint(&line).unwrap(),
            "SHA256:bbXpuKG6zhzdmnxq256TlqzFBzRl2f6OOg722cYNbU8"
        );
        assert_eq!(
            authorized_key("prod", &line).unwrap(),
            "restrict,pty ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINdamAGCsQq31Uv+08lkBzoO4XLz2qYjJa8CGmj3B1Ea uran-prod"
        );
        // 每次不同；私鑰不在公開的那一行
        let (a, b) = (generate("prod").unwrap(), generate("prod").unwrap());
        assert_ne!(fingerprint(&a).unwrap(), fingerprint(&b).unwrap());
        assert_eq!(parse_private_key(&private_key_file(&a)).unwrap(), a);
        assert!(authorized_key("prod", &line[..40]).is_err());
    }

    #[test]
    fn one_scanned_host_key_is_used() {
        let ecdsa = format!(
            "ecdsa-sha2-nistp256 {}",
            crate::sanitize::base64(&[&19u32.to_be_bytes()[..], b"ecdsa-sha2-nistp256", &[7; 72]].concat())
        );
        let out = format!("# 10.0.0.5:22 SSH-2.0-x\n10.0.0.5 {ecdsa}\n[10.0.0.5]:2222 {HOST}\n");
        assert_eq!(scanned_host_key(&out).as_deref(), Some(HOST));
        assert_eq!(
            scanned_host_key(&format!("10.0.0.5 {ecdsa}\n")).as_deref(),
            Some(ecdsa.as_str())
        );
        for bad in [
            "",
            "# x\n",
            "10.0.0.5 ssh-dss AAAAAAAAAAAAAAAAAAAA\n",
            "10.0.0.5 ssh-ed25519 AAAA\n",
            "x",
        ] {
            assert_eq!(scanned_host_key(bad), None, "{bad:?}");
        }
        // 類型與內容不符
        let blob = HOST.split(' ').nth(1).unwrap();
        assert_eq!(scanned_host_key(&format!("h ssh-rsa {blob}\n")), None);
        assert!(host_key_fingerprint(&format!("ssh-rsa {blob}")).is_err());
        assert!(host_key_fingerprint(blob).is_err());
        assert_eq!(
            host_key_fingerprint(HOST).unwrap(),
            "SHA256:HsI0mlRqlsB+iPsdWSNmL07xcyTb/MGjX4ZFxfj5vKE"
        );
    }

    #[test]
    fn scans_never_reach_this_computer_or_metadata() {
        let ip = |s: &str| s.parse::<std::net::IpAddr>().unwrap();
        for bad in [
            "127.0.0.1",
            "127.8.8.8",
            "0.0.0.0",
            "169.254.169.254",
            "100.100.100.200",
            "224.0.0.1",
            "255.255.255.255",
            "10.231.0.10",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "::127.0.0.1",
            "fe80::1",
            "ff02::1",
            "fd00:ec2::254",
        ] {
            assert_eq!(scan_address(&[ip(bad)]), None, "{bad}");
            // 混在正常的位址中也拒絕
            assert_eq!(scan_address(&[ip("192.0.2.1"), ip(bad)]), None, "{bad}");
        }
        assert_eq!(scan_address(&[]), None);
        assert_eq!(scan_address(&[ip("2001:db8::1"), ip("10.0.0.5")]), Some(ip("10.0.0.5")));
        assert_eq!(scan_address(&[ip("2001:db8::1")]), Some(ip("2001:db8::1")));
    }
}

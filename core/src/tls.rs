//! Portia 的 HTTPS 憑證：uran 以 `rcgen` (純 Rust，ring) 產生，不依賴主機的 `openssl`。
//!
//! | 檔案 | 位置 | 給誰 |
//! |---|---|---|
//! | CA 私鑰 | `~/.uran/tls/ca.key` (0600) | 只在主機 (簽發 Portia 憑證) |
//! | CA 憑證 | `~/.uran/tls/ca.crt` → `build/config/tls/ca/` (含 OpenSSL 的 hash 檔名) | agent 容器 (信任) |
//! | Portia 憑證與私鑰 | `~/.uran/tls/portia.{crt,key}` → `build/config/tls/` | portia 容器 |
//! | 狀態 | `~/.uran/tls/state.json` | 到期日與簽發的 CA (不解析憑證) |
//!
//! CA 有名稱限制 (`permitted;DNS:portia` 與指到 Portia 的 npm registry 主機，[`crate::registry::hosts`])：即使 CA 私鑰外洩，
//! 也只能簽這些名稱。主機改變時重新產生 CA。
//! CA 10 年，Portia 憑證 397 天；剩不到 30 天時重新簽發 (每次 `uran start`、`uran agent` 檢查)。

use std::path::{Path, PathBuf};

use rcgen::{
    BasicConstraints, CertificateParams, CidrSubnet, DistinguishedName, DnType, ExtendedKeyUsagePurpose,
    GeneralSubtree, IsCa, Issuer, KeyPair, KeyUsagePurpose, NameConstraints, PKCS_ECDSA_P256_SHA256, SanType,
    SerialNumber,
};
use serde::{Deserialize, Serialize};
use sha2::Digest;

use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::vault;

/// 資料目錄下的位置
pub const DIR: &str = "tls";
/// build 目錄下 (compose 掛載的來源)
pub const BUILD_DIR: &str = "config/tls";
/// agent 信任的 CA 憑證 (build 目錄下)
pub const CA_DIR: &str = "config/tls/ca";
pub const CA_FILE: &str = "portia-ca.crt";

/// CA 的 subject (固定：OpenSSL 的 subject hash 因此也固定)
const CA_NAME: &str = "uran local CA (portia only)";
/// `openssl x509 -subject_hash` of `CN=uran local CA (portia only)` (SSL_CERT_DIR 以 `<hash>.0` 查找；測試以 openssl 驗算)
const CA_HASH: &str = "e3887481";
const CA_DAYS: i64 = 3650;
const LEAF_DAYS: i64 = 397;
/// 剩下的天數少於這個值就重新簽發
const RENEW_DAYS: i64 = 30;
const DAY_MS: i64 = 86_400_000;

/// 產生時記下的狀態 (不解析憑證)：到期日與 CA 憑證的 sha256 (Portia 憑證由哪個 CA 簽發)。
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    ca_sha256: String,
    /// CA 私鑰 (換掉的私鑰不沿用)
    ca_key_sha256: String,
    ca_not_after_ms: i64,
    leaf_ca_sha256: String,
    /// Portia 憑證與私鑰 (被換掉時重新簽發)
    leaf_sha256: String,
    leaf_key_sha256: String,
    leaf_not_after_ms: i64,
    /// CA 名稱限制中 [`Profile::dns`] 以外的名稱
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    ca_extra: Vec<String>,
    /// 葉憑證的名稱 (以逗號分隔)；空字串是加入這個欄位前的狀態檔，視為 [`Profile::dns`]
    #[serde(default)]
    leaf_dns: String,
}

/// 檔案存在、是一般檔案 (不跟隨 symlink)。
fn regular(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file())
}

fn read(dir: &Path, f: &str) -> Result<Vec<u8>> {
    let data = std::fs::read(dir.join(f)).map_err(|e| Error::io(dir.join(f).display(), e))?;
    opened(dir, f, data)
}

/// 私鑰可能加密過 ([`vault`])。`dir`：`~/.uran/tls`
fn opened(dir: &Path, f: &str, data: Vec<u8>) -> Result<Vec<u8>> {
    if !vault::is_sealed(&data) {
        return Ok(data);
    }
    vault::open(&home_of(dir), &format!("{DIR}/{f}"), data)
}

fn home_of(dir: &Path) -> Home {
    let root = dir.parent().unwrap_or(dir).to_path_buf();
    Home { root }
}

fn sha256(data: &[u8]) -> String {
    crate::assets::hex(&sha2::Sha256::digest(data))
}

fn tls_err(e: rcgen::Error) -> Error {
    Error::new(format!("local certificate: {e}"))
}

/// 一組本機 CA 與它簽發的憑證。
struct Profile {
    ca_name: &'static str,
    /// CA 名稱限制允許的名稱 (含其子網域)，也是預設的葉憑證名稱
    dns: &'static str,
    ca_key: &'static str,
    ca_crt: &'static str,
    leaf_key: &'static str,
    leaf_crt: &'static str,
    state: &'static str,
}

/// Portia (agent 信任這個 CA)
const PORTIA: Profile = Profile {
    ca_name: CA_NAME,
    dns: "portia",
    ca_key: "ca.key",
    ca_crt: "ca.crt",
    leaf_key: "portia.key",
    leaf_crt: "portia.crt",
    state: "state.json",
};

/// WebUI (使用者在 macOS 鑰匙圈信任這個 CA；與 Portia 的 CA 分開，agent 不信任它)
const WEB: Profile = Profile {
    ca_name: "uran local CA (WebUI only)",
    dns: "localhost",
    ca_key: "web-ca.key",
    ca_crt: "web-ca.crt",
    leaf_key: "web.key",
    leaf_crt: "web.crt",
    state: "web-state.json",
};

/// 今天 (UTC) 往後 `days` 天的午夜 (天數，自 1970-01-01)。
fn day(now_ms: i64, days: i64) -> i64 {
    now_ms.div_euclid(DAY_MS) + days
}

/// 日期 (天數，自 1970-01-01) 的年、月、日。
fn ymd(days: i64) -> (i32, u8, u8) {
    let (y, m, d) = crate::time::civil_from_days(days);
    (y as i32, m as u8, d as u8)
}

/// 證書的有效期間：昨天到 `days` 天後 (UTC 午夜)。
fn validity(p: &mut CertificateParams, now_ms: i64, days: i64) {
    let (y, m, d) = ymd(day(now_ms, -1));
    p.not_before = rcgen::date_time_ymd(y, m, d);
    let (y, m, d) = ymd(day(now_ms, days));
    p.not_after = rcgen::date_time_ymd(y, m, d);
}

/// 隨機的序號 (16 bytes，正數)。
fn serial() -> Result<SerialNumber> {
    let mut buf = [0u8; 16];
    use std::io::Read;
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .map_err(|e| Error::io("/dev/urandom", e))?;
    buf[0] &= 0x7f;
    Ok(SerialNumber::from_slice(&buf))
}

/// Portia 的 CA 參數 (測試用)
#[cfg(test)]
fn ca_params(now_ms: i64) -> CertificateParams {
    ca_params_for(&PORTIA, &[], now_ms)
}

/// CA 的參數 (簽發憑證時以同樣的 subject 與私鑰重建 issuer)。
fn ca_params_for(profile: &Profile, extra: &[String], now_ms: i64) -> CertificateParams {
    let mut p = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, profile.ca_name);
    p.distinguished_name = dn;
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    p.name_constraints = Some(NameConstraints {
        permitted_subtrees: std::iter::once(profile.dns.to_string())
            .chain(extra.iter().cloned())
            .map(GeneralSubtree::DnsName)
            .collect(),
        // IP 位址也不可簽 (DNS 的限制不涵蓋 IP SAN)
        excluded_subtrees: vec![
            GeneralSubtree::IpAddress(CidrSubnet::V4([0; 4], [0; 4])),
            GeneralSubtree::IpAddress(CidrSubnet::V6([0; 16], [0; 16])),
        ],
    });
    validity(&mut p, now_ms, CA_DAYS);
    p
}

/// 私鑰：新檔 0600 (不跟隨 symlink；既有的先移除)。
fn write_key(path: &Path, pem: &str) -> Result<()> {
    let (dir, file) = (path.parent().unwrap_or(path), path.file_name().unwrap_or_default());
    // 鎖住時在這裡失敗，原本的留著
    let data = vault::seal(
        &home_of(dir),
        &format!("{DIR}/{}", file.to_string_lossy()),
        pem.as_bytes(),
    )?;
    if std::fs::symlink_metadata(path).is_ok() {
        std::fs::remove_file(path).map_err(|e| Error::io(path.display(), e))?;
    }
    home::write_new_private(path, &data)
}

fn write_cert(path: &Path, pem: &str) -> Result<()> {
    if std::fs::symlink_metadata(path).is_ok() {
        std::fs::remove_file(path).map_err(|e| Error::io(path.display(), e))?;
    }
    home::write_atomic(path, pem.as_bytes())
}

fn load_state(dir: &Path, file: &str) -> State {
    std::fs::read(dir.join(file))
        .ok()
        .filter(|_| regular(&dir.join(file)))
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// CA 與 Portia 憑證：缺少、快到期、名稱不同或不是目前 CA 簽發的就重新產生；再寫到 build 目錄。回傳是否有變更。
/// `hosts`：`portia` 以外的名稱 ([`crate::registry::host_names`])
pub fn ensure(home: &Home, hosts: &[String]) -> Result<bool> {
    ensure_at(home, hosts, crate::time::now_ms())
}

fn ensure_at(home: &Home, hosts: &[String], now_ms: i64) -> Result<bool> {
    let dir = home.path(DIR);
    home::ensure_private_dir(&dir)?;
    let changed = ensure_profile(&dir, now_ms, &PORTIA, &[PORTIA.dns], hosts)?;
    for f in ["ca.cnf", "leaf.cnf", "portia.csr"] {
        let _ = std::fs::remove_file(dir.join(f));
    }
    publish(&dir, &home.build_dir())?;
    Ok(changed)
}

/// WebUI 的憑證與私鑰 (PEM) 與使用者要信任的 CA 憑證位置。私鑰只經控制通道交給 titania，不寫到 build 目錄。
pub struct WebTls {
    pub cert_pem: String,
    pub key_pem: String,
    pub ca_path: PathBuf,
}

/// 這個程序同時只有一處檢查、更新 WebUI 的 CA
static WEB_CA: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// WebUI 與 HTTPS 轉送共用的 CA 憑證的位置 (沒有時產生)
pub fn web_ca(home: &Home) -> Result<PathBuf> {
    let _one = WEB_CA.lock().unwrap_or_else(|e| e.into_inner());
    let dir = home.path(DIR);
    home::ensure_private_dir(&dir)?;
    let mut state = load_state(&dir, WEB.state);
    // CA 換掉時葉憑證的 `leaf_ca_sha256` 不再相符，由 [`ensure_profile`] 重新簽發
    if ensure_ca(&dir, crate::time::now_ms(), &WEB, &[], &mut state)? {
        save_state(&dir, &WEB, &state)?;
    }
    Ok(dir.join(WEB.ca_crt))
}

/// HTTPS 轉送的憑證：由 WebUI 的 CA 簽發，只涵蓋 `<名稱>.localhost`。每次都是新的私鑰，只在記憶體，不寫檔
pub fn issue_dev(home: &Home, names: &[String]) -> Result<(String, String)> {
    web_ca(home)?;
    let names = names
        .iter()
        .map(|n| match uran_web_proto::agents::HttpsName::parse(n) {
            Ok(_) => Ok(format!("{n}.localhost")),
            Err(e) => Err(Error::new(e.to_string())),
        })
        .collect::<Result<Vec<_>>>()?;
    issue(
        &home.path(DIR),
        crate::time::now_ms(),
        &WEB,
        &[],
        "uran HTTPS forwards",
        &names,
    )
}

/// 為連到的遠端 uran 簽它的 HTTPS 轉送的憑證：這台的瀏覽器只要信任這台的 CA。
/// 不簽這台 WebUI 的名稱：那一台會拿到私鑰
pub fn issue_for_host(home: &Home, names: &[String], web: &str) -> Result<(String, String)> {
    if let Some(n) = names
        .iter()
        .find(|n| web.eq_ignore_ascii_case(&format!("{n}.localhost")))
    {
        return Err(Error::new(format!(
            "{n}.localhost is the WebUI of this computer; rename that HTTPS forward"
        )));
    }
    issue_dev(home, names)
}

/// WebUI 的本機 CA 與它簽發的憑證：缺少、快到期、被換掉或名稱不同時重新產生。
/// 名稱一定有 Artifact 的網域；`web.hostname` 是 `localhost`、`*.localhost` 時也包含它
/// (CA 的名稱限制只准這些)，其他名稱要用自備憑證 (`uran web cert`)。
pub fn ensure_web(home: &Home, hostname: &uran_web_proto::WebHost) -> Result<WebTls> {
    let _one = WEB_CA.lock().unwrap_or_else(|e| e.into_inner());
    let dir = home.path(DIR);
    home::ensure_private_dir(&dir)?;
    let mut names = vec![uran_web_proto::artifacts::ARTIFACT_HOST];
    if hostname.is_localhost() {
        names.insert(0, hostname.as_str());
    }
    ensure_profile(&dir, crate::time::now_ms(), &WEB, &names, &[])?;
    let text = |f: &str| String::from_utf8(read(&dir, f)?).map_err(|_| Error::new(format!("tls/{f} is not PEM")));
    Ok(WebTls {
        cert_pem: text(WEB.leaf_crt)?,
        key_pem: text(WEB.leaf_key)?,
        ca_path: dir.join(WEB.ca_crt),
    })
}

/// CA：缺少、快到期或被換掉時重新產生。更新 `state` (還沒寫檔)，回傳是否有變更
fn ensure_ca(dir: &Path, now_ms: i64, profile: &Profile, extra: &[String], state: &mut State) -> Result<bool> {
    let renew = now_ms + RENEW_DAYS * DAY_MS;
    let ok = regular(&dir.join(profile.ca_key))
        && regular(&dir.join(profile.ca_crt))
        && read(dir, profile.ca_crt).is_ok_and(|c| sha256(&c) == state.ca_sha256)
        && read(dir, profile.ca_key).is_ok_and(|k| sha256(&k) == state.ca_key_sha256)
        && state.ca_extra == extra
        && state.ca_not_after_ms > renew;
    if ok {
        return Ok(false);
    }
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(tls_err)?;
    let mut params = ca_params_for(profile, extra, now_ms);
    params.serial_number = Some(serial()?);
    let cert = params.self_signed(&key).map_err(tls_err)?;
    write_key(&dir.join(profile.ca_key), &key.serialize_pem())?;
    write_cert(&dir.join(profile.ca_crt), &cert.pem())?;
    state.ca_sha256 = sha256(cert.pem().as_bytes());
    state.ca_key_sha256 = sha256(key.serialize_pem().as_bytes());
    state.ca_not_after_ms = day(now_ms, CA_DAYS) * DAY_MS;
    state.ca_extra = extra.to_vec();
    Ok(true)
}

fn save_state(dir: &Path, profile: &Profile, state: &State) -> Result<()> {
    let text = serde_json::to_string(state).map_err(|e| Error::new(e.to_string()))?;
    write_cert(&dir.join(profile.state), &text)
}

/// 以 CA 的私鑰簽一張新的憑證 (新的私鑰)：(憑證, 私鑰) 的 PEM
fn issue(
    dir: &Path,
    now_ms: i64,
    profile: &Profile,
    extra: &[String],
    cn: &str,
    names: &[String],
) -> Result<(String, String)> {
    let ca_key_pem = String::from_utf8(read(dir, profile.ca_key)?)
        .map_err(|_| Error::new(format!("tls/{} is not PEM", profile.ca_key)))?;
    let ca_key = KeyPair::from_pem(&ca_key_pem).map_err(tls_err)?;
    let issuer = Issuer::new(ca_params_for(profile, extra, now_ms), ca_key);
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(tls_err)?;
    let mut p = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, cn);
    p.distinguished_name = dn;
    p.subject_alt_names = names
        .iter()
        .map(|n| Ok(SanType::DnsName(n.as_str().try_into().map_err(tls_err)?)))
        .collect::<Result<_>>()?;
    p.is_ca = IsCa::ExplicitNoCa;
    p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    p.use_authority_key_identifier_extension = true;
    p.serial_number = Some(serial()?);
    validity(&mut p, now_ms, LEAF_DAYS);
    let cert = p.signed_by(&key, &issuer).map_err(tls_err)?;
    Ok((cert.pem(), key.serialize_pem()))
}

/// CA 與它簽發的 `names` (與 `extra`) 憑證：缺少、快到期、不是目前 CA 簽發的或名稱不同就重新產生。回傳是否有變更。
fn ensure_profile(dir: &Path, now_ms: i64, profile: &Profile, names: &[&str], extra: &[String]) -> Result<bool> {
    let leaf_dns = names.join(",");
    let mut state = load_state(dir, profile.state);
    let renew = now_ms + RENEW_DAYS * DAY_MS;
    let mut changed = ensure_ca(dir, now_ms, profile, extra, &mut state)?;
    let leaf_ok = regular(&dir.join(profile.leaf_key))
        && regular(&dir.join(profile.leaf_crt))
        && state.leaf_ca_sha256 == state.ca_sha256
        && read(dir, profile.leaf_crt).is_ok_and(|c| sha256(&c) == state.leaf_sha256)
        && read(dir, profile.leaf_key).is_ok_and(|k| sha256(&k) == state.leaf_key_sha256)
        && state.leaf_not_after_ms > renew
        && (if state.leaf_dns.is_empty() {
            profile.dns
        } else {
            state.leaf_dns.as_str()
        }) == leaf_dns;
    if changed || !leaf_ok {
        // 名稱與 CA 的限制相同：`extra` 改變時 CA 已重新產生
        let all: Vec<String> = names
            .iter()
            .map(|n| n.to_string())
            .chain(extra.iter().cloned())
            .collect();
        let (cert, key) = issue(dir, now_ms, profile, extra, names[0], &all)?;
        write_key(&dir.join(profile.leaf_key), &key)?;
        write_cert(&dir.join(profile.leaf_crt), &cert)?;
        state.leaf_ca_sha256 = state.ca_sha256.clone();
        state.leaf_sha256 = sha256(cert.as_bytes());
        state.leaf_key_sha256 = sha256(key.as_bytes());
        state.leaf_not_after_ms = day(now_ms, LEAF_DAYS) * DAY_MS;
        state.leaf_dns = leaf_dns;
        changed = true;
    }
    if changed {
        save_state(dir, profile, &state)?;
    }
    Ok(changed)
}

/// build 目錄：portia 的憑證與私鑰 (0644：portia 容器以其他 uid 讀；build 目錄本身 0700)、
/// agent 的 CA 目錄 (`portia-ca.crt` 與 OpenSSL 查找用的 `<subject hash>.0`)。CA 私鑰不寫出。
fn publish(dir: &Path, build: &Path) -> Result<()> {
    let read = |f: &str| read(dir, f);
    crate::assets::write_file(build, &format!("{BUILD_DIR}/portia.crt"), &read("portia.crt")?, false)?;
    crate::assets::write_file(build, &format!("{BUILD_DIR}/portia.key"), &read("portia.key")?, false)?;
    let ca = read("ca.crt")?;
    let hash = CA_HASH;
    // 舊的 hash 檔 (CA 換過) 移除，CA 目錄只留兩個檔
    let ca_dir = build.join(CA_DIR);
    if let Ok(entries) = std::fs::read_dir(&ca_dir) {
        for e in entries.flatten() {
            let name = e.file_name();
            if name != CA_FILE && name.to_string_lossy() != format!("{hash}.0") {
                let _ = crate::assets::remove_config(build, &Path::new(CA_DIR).join(&name));
            }
        }
    }
    crate::assets::write_file(build, &format!("{CA_DIR}/{CA_FILE}"), &ca, false)?;
    crate::assets::write_file(build, &format!("{CA_DIR}/{hash}.0"), &ca, false)?;
    Ok(())
}

/// 使用者自備的 WebUI 憑證與私鑰 (`uran web cert`；`~/.uran/tls/`，私鑰 0600)
pub const CUSTOM_CRT: &str = "web-custom.crt";
pub const CUSTOM_KEY: &str = "web-custom.key";
/// 自備憑證、私鑰檔的大小上限 (含中繼憑證的鏈也遠小於此)
const CUSTOM_MAX: u64 = 64 * 1024;

/// 自備憑證的 PEM 外觀檢查；完整的驗證 (SAN 涵蓋 `web.hostname`、私鑰配對) 由 titania 在 init 時做。
/// 錯誤時拒絕：憑證檔夾帶私鑰、加密的私鑰、不是 PEM、太大。
pub fn check_custom_pem(cert: &[u8], key: &[u8]) -> Result<(String, String)> {
    let text = |what: &str, b: &[u8]| -> Result<String> {
        if b.len() as u64 > CUSTOM_MAX {
            return Err(Error::new(format!("{what}: larger than {CUSTOM_MAX} bytes")));
        }
        String::from_utf8(b.to_vec()).map_err(|_| Error::new(format!("{what}: not PEM text")))
    };
    let (c, k) = (text("certificate", cert)?, text("private key", key)?);
    if !c.contains("-----BEGIN CERTIFICATE-----") {
        return Err(Error::new("certificate: no PEM CERTIFICATE block"));
    }
    if c.contains("PRIVATE KEY") {
        return Err(Error::new(
            "certificate: contains a private key; pass the key as the second file",
        ));
    }
    if k.contains("ENCRYPTED") {
        return Err(Error::new("private key: encrypted keys are not supported"));
    }
    let key_blocks = [
        "-----BEGIN PRIVATE KEY-----",
        "-----BEGIN EC PRIVATE KEY-----",
        "-----BEGIN RSA PRIVATE KEY-----",
    ];
    if !key_blocks.iter().any(|b| k.contains(b)) {
        return Err(Error::new("private key: no PEM PRIVATE KEY block"));
    }
    Ok((c, k))
}

/// PEM 的第一個憑證的到期時間 (X.509 的 notAfter，毫秒)；讀不出來時為 `None`。
/// 只用來提醒到期 (瀏覽器自己會拒絕過期的憑證)，不是信任判斷。
pub fn not_after_ms(pem: &str) -> Option<i64> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    let body = &pem[pem.find(BEGIN)? + BEGIN.len()..];
    let der = base64_decode(&body[..body.find("-----END CERTIFICATE-----")?])?;
    let (_, cert, _) = der_tlv(&der, 0x30)?;
    let (_, tbs, _) = der_tlv(cert, 0x30)?;
    let mut rest = tbs;
    // [0] version (選用)、serialNumber、signature、issuer
    if rest.first() == Some(&0xa0) {
        rest = der_tlv(rest, 0xa0)?.2;
    }
    rest = der_tlv(rest, 0x02)?.2;
    rest = der_tlv(rest, 0x30)?.2;
    rest = der_tlv(rest, 0x30)?.2;
    let (_, validity, _) = der_tlv(rest, 0x30)?;
    let (_, _, after) = der_any(validity)?;
    let (tag, t, _) = der_any(after)?;
    der_time(tag, t)
}

/// 一個 DER 的 TLV (只接受 definite 長度，最多 4 bytes)：(tag, 內容, 之後的資料)
fn der_any(b: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, b) = b.split_first()?;
    let (&first, mut b) = b.split_first()?;
    let len = if first < 0x80 {
        usize::from(first)
    } else {
        let n = usize::from(first & 0x7f);
        if !(1..=4).contains(&n) || b.len() < n {
            return None;
        }
        let len = b[..n].iter().fold(0usize, |acc, x| (acc << 8) | usize::from(*x));
        b = &b[n..];
        len
    };
    (b.len() >= len).then(|| (tag, &b[..len], &b[len..]))
}

fn der_tlv(b: &[u8], tag: u8) -> Option<(u8, &[u8], &[u8])> {
    der_any(b).filter(|(t, _, _)| *t == tag)
}

/// UTCTime (`YYMMDDHHMMSSZ`，50 以上為 19xx) 或 GeneralizedTime (`YYYYMMDDHHMMSSZ`) → 毫秒
fn der_time(tag: u8, v: &[u8]) -> Option<i64> {
    // 只接受 ASCII (之後以位元組位置切字串，多位元組字元會 panic)
    if !v.is_ascii() {
        return None;
    }
    let s = std::str::from_utf8(v).ok()?;
    let digits = |x: &str| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit());
    let full = match (tag, s.len()) {
        (0x17, 13) => {
            let yy: u32 = s.get(..2).filter(|x| digits(x))?.parse().ok()?;
            format!("{}{s}", if yy >= 50 { 19 } else { 20 })
        }
        (0x18, 15) => s.to_string(),
        _ => return None,
    };
    if !digits(&full[..14]) || &full[14..] != "Z" {
        return None;
    }
    let f = |a: usize, b: usize| &full[a..b];
    crate::time::parse_rfc3339(&format!(
        "{}-{}-{}T{}:{}:{}Z",
        f(0, 4),
        f(4, 6),
        f(6, 8),
        f(8, 10),
        f(10, 12),
        f(12, 14)
    ))
}

/// 標準 base64 (忽略空白；`=` 只能在結尾)
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits, mut pad) = (0u32, 0u32, 0usize);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace()) {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                pad += 1;
                continue;
            }
            _ => return None,
        };
        if pad > 0 {
            return None;
        }
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    (pad <= 2).then_some(out)
}

/// 自備憑證的到期時間 (毫秒)；沒有自備憑證或讀不出來時為 `None`
pub fn custom_web_not_after(home: &Home) -> Option<i64> {
    custom_web(home).ok().flatten().and_then(|(c, _)| not_after_ms(&c))
}

/// 本機 CA 簽發的 WebUI 憑證 (與 CA) 要重新簽發的時間 (毫秒)：到期前 [`RENEW_DAYS`] 天。沒有狀態時為 `None`
pub fn web_renew_at_ms(home: &Home) -> Option<i64> {
    let state = load_state(&home.path(DIR), WEB.state);
    (state.leaf_not_after_ms > 0 && state.ca_not_after_ms > 0)
        .then(|| state.leaf_not_after_ms.min(state.ca_not_after_ms) - RENEW_DAYS * DAY_MS)
}

/// 自備憑證剩下的天數少於這個值時提醒 (待處理、`uran web cert`)
pub const CUSTOM_WARN_DAYS: i64 = RENEW_DAYS;

/// 讀使用者指定的來源檔 (可為 symlink，例如 certbot 的 `live/`)：必須是一般檔案且不超過上限
fn read_source(path: &Path) -> Result<Vec<u8>> {
    use std::io::Read;
    let m = std::fs::metadata(path).map_err(|e| Error::io(path.display(), e))?;
    if !m.is_file() {
        return Err(Error::new(format!("{}: must be a regular file", path.display())));
    }
    let f = std::fs::File::open(path).map_err(|e| Error::io(path.display(), e))?;
    let mut buf = Vec::new();
    f.take(CUSTOM_MAX + 1)
        .read_to_end(&mut buf)
        .map_err(|e| Error::io(path.display(), e))?;
    Ok(buf)
}

/// 複製自備憑證到資料目錄；回傳憑證的 SHA-256 (稽核用)。已過期的拒絕。
pub fn set_custom_web(home: &Home, cert: &Path, key: &Path) -> Result<String> {
    set_custom_web_at(home, cert, key, crate::time::now_ms())
}

fn set_custom_web_at(home: &Home, cert: &Path, key: &Path, now_ms: i64) -> Result<String> {
    let (c, k) = check_custom_pem(&read_source(cert)?, &read_source(key)?)?;
    if let Some(t) = not_after_ms(&c).filter(|t| *t <= now_ms) {
        return Err(Error::new(format!(
            "certificate: expired at {}",
            crate::time::rfc3339(t)
        )));
    }
    let dir = home.path(DIR);
    home::ensure_private_dir(&dir)?;
    write_key(&dir.join(CUSTOM_KEY), &k)?;
    write_cert(&dir.join(CUSTOM_CRT), &c)?;
    Ok(sha256(c.as_bytes()))
}

/// 自備憑證的任一個檔存在 (含 symlink 等異常狀態；不檢查內容)
pub fn has_custom_web_files(home: &Home) -> bool {
    let dir = home.path(DIR);
    [CUSTOM_CRT, CUSTOM_KEY]
        .iter()
        .any(|f| std::fs::symlink_metadata(dir.join(f)).is_ok())
}

/// 移除自備憑證；回傳是否有檔案被移除
pub fn remove_custom_web(home: &Home) -> Result<bool> {
    let dir = home.path(DIR);
    let mut removed = false;
    for f in [CUSTOM_CRT, CUSTOM_KEY] {
        let p = dir.join(f);
        if std::fs::symlink_metadata(&p).is_ok() {
            std::fs::remove_file(&p).map_err(|e| Error::io(p.display(), e))?;
            removed = true;
        }
    }
    Ok(removed)
}

/// 目前的自備憑證：兩個檔都沒有為 `None`；只有一個、不是一般檔案 (symlink 也拒絕)、內容不對時錯誤
/// (fail closed：不退回本機 CA 的 `localhost` 憑證)
pub fn custom_web(home: &Home) -> Result<Option<(String, String)>> {
    let dir = home.path(DIR);
    let (cp, kp) = (dir.join(CUSTOM_CRT), dir.join(CUSTOM_KEY));
    let exists = |p: &Path| std::fs::symlink_metadata(p).is_ok();
    match (exists(&cp), exists(&kp)) {
        (false, false) => return Ok(None),
        (true, true) => {}
        _ => {
            return Err(Error::new(format!(
                "tls/{CUSTOM_CRT} and tls/{CUSTOM_KEY} must both exist (uran web cert)"
            )));
        }
    }
    home::check_private(&kp, false)?;
    let read = |p: &Path| -> Result<Vec<u8>> {
        use std::io::Read;
        let f = home::open_nofollow(p)?;
        let mut buf = Vec::new();
        f.take(CUSTOM_MAX + 1 + vault::OVERHEAD as u64)
            .read_to_end(&mut buf)
            .map_err(|e| Error::io(p.display(), e))?;
        opened(&dir, &p.file_name().unwrap_or_default().to_string_lossy(), buf)
    };
    check_custom_pem(&read(&cp)?, &read(&kp)?).map(Some)
}

/// build 目錄裡會掛進容器的 TLS 檔 (services、agent 的 stamp 用)。
pub fn published(build: &Path) -> Vec<PathBuf> {
    let mut out = vec![
        build.join(BUILD_DIR).join("portia.crt"),
        build.join(BUILD_DIR).join("portia.key"),
    ];
    if let Ok(entries) = std::fs::read_dir(build.join(CA_DIR)) {
        let mut names: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        names.sort();
        out.extend(names);
    }
    out
}

/// 測試用：`y-m-d` 午夜到期的自簽憑證 (rcgen：2050 年前為 UTCTime，之後為 GeneralizedTime)
#[cfg(test)]
pub(crate) fn test_cert_until(y: i32, m: u8, d: u8) -> String {
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
    let mut p = CertificateParams::new(vec!["uran.test".to_string()]).unwrap();
    p.not_before = rcgen::date_time_ymd(2020, 1, 1);
    p.not_after = rcgen::date_time_ymd(y, m, d);
    p.self_signed(&key).unwrap().pem()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn home() -> (tempfile::TempDir, Home) {
        let tmp = tempfile::tempdir().unwrap();
        let h = Home::open_at(&tmp.path().join("u")).unwrap();
        (tmp, h)
    }

    /// 以 openssl 獨立驗證 (只在測試使用；正式程式不依賴 openssl)
    fn openssl(dir: &Path, args: &[&str]) -> (bool, String) {
        let out = Command::new("openssl")
            .args(args)
            .current_dir(dir)
            .output()
            .expect("openssl for tests");
        (
            out.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    }

    fn text(dir: &Path, cert: &str) -> String {
        openssl(dir, &["x509", "-noout", "-text", "-in", cert]).1
    }

    fn signed_by_ca(dir: &Path) -> bool {
        openssl(dir, &["verify", "-CAfile", "ca.crt", "portia.crt"]).0
    }

    /// 第一次產生；之後沿用；Portia 憑證由 CA 簽發、只對 portia 有效；CA 有名稱限制；私鑰 0600、不寫到 build；
    /// hash 檔名與 openssl 算的相同
    #[test]
    fn certificates_are_created_once_and_published() {
        let (_t, h) = home();
        assert!(ensure(&h, &[]).unwrap(), "created");
        let dir = h.path(DIR);
        assert!(!ensure(&h, &[]).unwrap(), "kept");
        assert!(signed_by_ca(&dir));
        let leaf = text(&dir, "portia.crt");
        assert!(leaf.contains("DNS:portia"), "{leaf}");
        assert!(leaf.contains("TLS Web Server Authentication"), "{leaf}");
        assert!(leaf.contains("CA:FALSE"), "{leaf}");
        assert!(
            leaf.contains("Digital Signature") && !leaf.contains("Certificate Sign"),
            "{leaf}"
        );
        let ca = text(&dir, "ca.crt");
        assert!(ca.contains("CA:TRUE") && ca.contains("pathlen:0"), "{ca}");
        assert!(
            ca.contains("Permitted") && ca.contains("DNS:portia"),
            "name constraints: {ca}"
        );
        assert!(ca.contains("X509v3 Name Constraints: critical"), "{ca}");
        assert!(ca.contains("Certificate Sign"), "{ca}");
        let (_, hash) = openssl(&dir, &["x509", "-subject_hash", "-noout", "-in", "ca.crt"]);
        assert_eq!(hash.trim(), CA_HASH);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for k in ["ca.key", "portia.key"] {
                let mode = std::fs::metadata(dir.join(k)).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600, "{k}");
            }
        }
        let build = h.build_dir();
        let files = published(&build);
        assert_eq!(files.len(), 4, "{files:?}");
        assert!(build.join(CA_DIR).join(format!("{CA_HASH}.0")).is_file());
        // CA 私鑰不在 build 目錄的任何地方
        let ca_key = std::fs::read(dir.join("ca.key")).unwrap();
        for f in walk(&build) {
            assert_ne!(std::fs::read(&f).unwrap(), ca_key, "{}", f.display());
        }
    }

    /// 同一個 CA 簽 portia 以外的名稱：名稱限制讓 openssl 拒絕
    #[test]
    fn name_constraints_reject_other_names() {
        let (_t, h) = home();
        ensure(&h, &[]).unwrap();
        let dir = h.path(DIR);
        let ca_key = KeyPair::from_pem(&std::fs::read_to_string(dir.join("ca.key")).unwrap()).unwrap();
        let issuer = Issuer::new(ca_params(crate::time::now_ms()), ca_key);
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
        let mut p = CertificateParams::new(vec!["evil.example".to_string()]).unwrap();
        p.use_authority_key_identifier_extension = true;
        std::fs::write(dir.join("evil.crt"), p.signed_by(&key, &issuer).unwrap().pem()).unwrap();
        let (ok, out) = openssl(&dir, &["verify", "-CAfile", "ca.crt", "evil.crt"]);
        assert!(!ok && out.contains("permitted subtree violation"), "{out}");
        // IP SAN 也拒絕 (DNS 的限制不涵蓋 IP：另以 excluded 排除所有 IPv4、IPv6)
        for ip in ["127.0.0.1", "10.0.0.1", "::1"] {
            let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
            let mut p = CertificateParams::new(vec![ip.to_string()]).unwrap();
            p.use_authority_key_identifier_extension = true;
            std::fs::write(dir.join("ip.crt"), p.signed_by(&key, &issuer).unwrap().pem()).unwrap();
            let (ok, out) = openssl(&dir, &["verify", "-CAfile", "ca.crt", "ip.crt"]);
            assert!(!ok && out.contains("subtree violation"), "{ip}: {out}");
        }
    }

    /// 指到 Portia 的 registry 主機：憑證涵蓋它們，CA 也只多允許它們；主機改變時換 CA，不留下較寬的
    #[test]
    fn registry_hosts_are_covered_and_nothing_else() {
        let (_t, h) = home();
        let hosts = ["npm.corp.example".to_string(), "registry.npmjs.org".into()];
        ensure(&h, &hosts).unwrap();
        assert!(!ensure(&h, &hosts).unwrap(), "kept");
        let dir = h.path(DIR);
        let verify =
            |cert: &str, name: &str| openssl(&dir, &["verify", "-CAfile", "ca.crt", "-verify_hostname", name, cert]).0;
        for ok in ["portia", "npm.corp.example", "registry.npmjs.org"] {
            assert!(verify("portia.crt", ok), "{ok}");
        }
        // 憑證只涵蓋完全相同的名稱
        for bad in [
            "corp.example",
            "x.npm.corp.example",
            "npm.corp.example.evil",
            "npmjs.org",
            "github.com",
        ] {
            assert!(!verify("portia.crt", bad), "{bad}");
        }
        // 即使用 CA 私鑰另外簽，其他名稱與 IP 也不被接受
        let ca_key = KeyPair::from_pem(&std::fs::read_to_string(dir.join("ca.key")).unwrap()).unwrap();
        let issuer = Issuer::new(ca_params_for(&PORTIA, &hosts, crate::time::now_ms()), ca_key);
        for bad in [
            "corp.example",
            "evil-npm.corp.example",
            "npmjs.org",
            "api.anthropic.com",
            "10.0.0.5",
        ] {
            let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
            let mut p = CertificateParams::new(vec![bad.to_string()]).unwrap();
            p.use_authority_key_identifier_extension = true;
            std::fs::write(dir.join("evil.crt"), p.signed_by(&key, &issuer).unwrap().pem()).unwrap();
            let (ok, out) = openssl(&dir, &["verify", "-CAfile", "ca.crt", "evil.crt"]);
            assert!(!ok && out.contains("subtree violation"), "{bad}: {out}");
        }
        // 移除上游：換成較窄的 CA
        let wide = std::fs::read(dir.join("ca.crt")).unwrap();
        assert!(ensure(&h, &hosts[1..]).unwrap());
        assert_ne!(std::fs::read(dir.join("ca.crt")).unwrap(), wide);
        assert!(!text(&dir, "ca.crt").contains("npm.corp.example"));
        assert!(!verify("portia.crt", "npm.corp.example") && verify("portia.crt", "registry.npmjs.org"));
    }

    /// 到期前 30 天內重新簽發 Portia 憑證 (CA 沿用)；CA 快到期時兩者都換
    #[test]
    fn renewal_follows_the_expiry_dates() {
        let (_t, h) = home();
        let now = crate::time::now_ms();
        ensure_at(&h, &[], now).unwrap();
        let dir = h.path(DIR);
        let ca = std::fs::read(dir.join("ca.crt")).unwrap();
        let leaf = std::fs::read(dir.join("portia.crt")).unwrap();
        // 到期前 31 天：不換
        let leaf_end = day(now, LEAF_DAYS) * DAY_MS;
        assert!(!ensure_at(&h, &[], leaf_end - 31 * DAY_MS).unwrap());
        // 剛好剩 30 天：換 Portia 憑證，CA 不變
        assert!(ensure_at(&h, &[], leaf_end - 30 * DAY_MS).unwrap());
        assert_ne!(std::fs::read(dir.join("portia.crt")).unwrap(), leaf);
        assert_eq!(std::fs::read(dir.join("ca.crt")).unwrap(), ca);
        // CA 剩 30 天：都換
        let ca_end = day(now, CA_DAYS) * DAY_MS;
        assert!(ensure_at(&h, &[], ca_end - 30 * DAY_MS).unwrap());
        assert_ne!(std::fs::read(dir.join("ca.crt")).unwrap(), ca);
    }

    fn walk(p: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(p).unwrap().flatten() {
            let path = e.path();
            if path.is_dir() {
                out.extend(walk(&path));
            } else {
                out.push(path);
            }
        }
        out
    }

    /// 缺檔、被換成 symlink、換了 CA、狀態檔被竄改時重新產生 (不讀連結目標、不寫到連結目標)
    #[test]
    fn broken_or_replaced_material_is_regenerated() {
        let (_t, h) = home();
        ensure(&h, &[]).unwrap();
        let dir = h.path(DIR);
        let first_ca = std::fs::read(dir.join("ca.crt")).unwrap();
        // Portia 私鑰被換成 symlink：重新簽發
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("target"), "keep").unwrap();
        std::fs::remove_file(dir.join("portia.key")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("target"), dir.join("portia.key")).unwrap();
        assert!(ensure(&h, &[]).unwrap());
        assert!(
            !std::fs::symlink_metadata(dir.join("portia.key"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_to_string(outside.path().join("target")).unwrap(), "keep");
        assert_eq!(std::fs::read(dir.join("ca.crt")).unwrap(), first_ca, "CA kept");
        // CA 不見：都重新產生
        std::fs::remove_file(dir.join("ca.key")).unwrap();
        assert!(ensure(&h, &[]).unwrap());
        assert_ne!(std::fs::read(dir.join("ca.crt")).unwrap(), first_ca);
        assert!(signed_by_ca(&dir));
        assert_eq!(std::fs::read_dir(h.build_dir().join(CA_DIR)).unwrap().count(), 2);
        // CA 憑證被換掉 (與狀態不符)：重新產生，Portia 憑證也跟著換
        std::fs::write(dir.join("ca.crt"), "tampered").unwrap();
        assert!(ensure(&h, &[]).unwrap());
        assert!(signed_by_ca(&dir));
        // Portia 憑證被換成別的 (例如其他 CA 簽的)、私鑰被換掉：重新簽發
        for f in ["portia.crt", "portia.key", "ca.key"] {
            let before = std::fs::read(dir.join("portia.crt")).unwrap();
            let mut data = std::fs::read(dir.join(f)).unwrap();
            data.push(b'\n');
            std::fs::write(dir.join(f), data).unwrap();
            assert!(ensure(&h, &[]).unwrap(), "{f}");
            assert_ne!(std::fs::read(dir.join("portia.crt")).unwrap(), before, "{f}");
            assert!(signed_by_ca(&dir), "{f}");
        }
        // 狀態檔壞掉或被刪：重新產生
        std::fs::write(dir.join("state.json"), "{").unwrap();
        assert!(ensure(&h, &[]).unwrap());
        assert!(signed_by_ca(&dir));
        std::fs::remove_file(dir.join("state.json")).unwrap();
        assert!(ensure(&h, &[]).unwrap());
        assert!(signed_by_ca(&dir));
    }

    /// WebUI：localhost 憑證由獨立的 CA 簽發，CA 只能簽 localhost (IP 也不行)；與 Portia 的 CA 不同；私鑰 0600 且不寫到 build 目錄
    #[test]
    fn web_certificate_is_limited_to_localhost() {
        let (_t, h) = home();
        ensure(&h, &[]).unwrap();
        let web = ensure_web(&h, &host("localhost")).unwrap();
        let dir = h.path(DIR);
        assert_eq!(web.ca_path, dir.join("web-ca.crt"));
        assert!(openssl(&dir, &["verify", "-CAfile", "web-ca.crt", "web.crt"]).0);
        assert!(
            !openssl(&dir, &["verify", "-CAfile", "ca.crt", "web.crt"]).0,
            "not signed by the Portia CA"
        );
        assert!(!openssl(&dir, &["verify", "-CAfile", "web-ca.crt", "portia.crt"]).0);
        let leaf = text(&dir, "web.crt");
        assert!(leaf.contains("DNS:localhost") && leaf.contains("CA:FALSE"), "{leaf}");
        let ca = text(&dir, "web-ca.crt");
        assert!(
            ca.contains("Permitted") && ca.contains("DNS:localhost") && ca.contains("pathlen:0"),
            "{ca}"
        );
        assert_eq!(web.cert_pem, std::fs::read_to_string(dir.join("web.crt")).unwrap());
        // 第二次沿用
        let again = ensure_web(&h, &host("localhost")).unwrap();
        assert_eq!(again.key_pem, web.key_pem);
        // 同一個 CA 簽其他名稱或 IP：名稱限制讓 openssl 拒絕
        let ca_key = KeyPair::from_pem(&std::fs::read_to_string(dir.join("web-ca.key")).unwrap()).unwrap();
        let issuer = Issuer::new(ca_params_for(&WEB, &[], crate::time::now_ms()), ca_key);
        for name in ["evil.example", "localhost.evil.example", "127.0.0.1", "::1"] {
            let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
            let mut p = CertificateParams::new(vec![name.to_string()]).unwrap();
            p.use_authority_key_identifier_extension = true;
            std::fs::write(dir.join("x.crt"), p.signed_by(&key, &issuer).unwrap().pem()).unwrap();
            let (ok, out) = openssl(&dir, &["verify", "-CAfile", "web-ca.crt", "x.crt"]);
            assert!(!ok && out.contains("subtree violation"), "{name}: {out}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for k in ["web-ca.key", "web.key"] {
                let mode = std::fs::metadata(dir.join(k)).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600, "{k}");
            }
        }
        let key = std::fs::read(dir.join("web.key")).unwrap();
        for f in walk(&h.build_dir()) {
            assert_ne!(std::fs::read(&f).unwrap(), key, "{}", f.display());
        }
    }

    fn host(name: &str) -> uran_web_proto::WebHost {
        uran_web_proto::WebHost::parse(name).unwrap()
    }

    /// `*.localhost`：同一個 CA (名稱限制 `DNS:localhost`) 簽發，openssl 驗證通過；葉憑證只有這個名稱與
    /// Artifact 的網域；換名稱時重簽、CA 不變；不是 localhost 的名稱不簽 (含看起來像 localhost 的)
    #[test]
    fn web_certificate_follows_localhost_subdomains() {
        let (_t, h) = home();
        let dir = h.path(DIR);
        let first = ensure_web(&h, &host("localhost")).unwrap();
        let ca = std::fs::read(dir.join("web-ca.crt")).unwrap();
        for name in ["uran.localhost", "a.b.localhost", "localhost"] {
            let web = ensure_web(&h, &host(name)).unwrap();
            assert_ne!(web.key_pem, first.key_pem, "{name}: re-signed");
            for n in [name, "uran-artifact.localhost"] {
                let args = ["verify", "-CAfile", "web-ca.crt", "-verify_hostname", n, "web.crt"];
                let (ok, out) = openssl(&dir, &args);
                assert!(ok, "{name}: {n}: {out}");
            }
            let leaf = text(&dir, "web.crt");
            assert!(leaf.contains(&format!("DNS:{name}")), "{name}: {leaf}");
            assert_eq!(leaf.matches("DNS:").count(), 2, "{name}: only these names: {leaf}");
            assert_eq!(std::fs::read(dir.join("web-ca.crt")).unwrap(), ca, "{name}: same CA");
            // 同一個名稱沿用
            assert_eq!(ensure_web(&h, &host(name)).unwrap().key_pem, web.key_pem, "{name}");
            // 其他名稱不通過 hostname 驗證
            assert!(
                !openssl(
                    &dir,
                    &[
                        "verify",
                        "-CAfile",
                        "web-ca.crt",
                        "-verify_hostname",
                        "localhost.evil.example",
                        "web.crt"
                    ]
                )
                .0
            );
        }
        for name in [
            "uran.home.test",
            "localhost.evil.example",
            "xlocalhost.example",
            "uran.localhost.example",
        ] {
            ensure_web(&h, &host(name)).unwrap();
            let leaf = text(&dir, "web.crt");
            assert!(!leaf.contains(name), "{name}: {leaf}");
            assert!(
                leaf.contains("DNS:uran-artifact.localhost") && leaf.matches("DNS:").count() == 1,
                "{name}: {leaf}"
            );
        }
    }

    /// HTTPS 轉送的憑證：WebUI 的 CA 簽發，只涵蓋選的名稱；每次新的私鑰、不寫檔；不影響 WebUI 的憑證
    #[test]
    fn dev_certificates_cover_only_their_names() {
        let (_t, h) = home();
        let dir = h.path(DIR);
        let web = ensure_web(&h, &host("localhost")).unwrap();
        let names = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (cert, key) = issue_dev(&h, &names(&["app", "api"])).unwrap();
        assert_ne!(issue_dev(&h, &names(&["app", "api"])).unwrap().1, key);
        for f in walk(&h.root) {
            let text = String::from_utf8_lossy(&std::fs::read(&f).unwrap()).into_owned();
            assert!(!text.contains(key.trim()), "{}", f.display());
        }
        std::fs::write(dir.join("dev.crt"), &cert).unwrap();
        let verify = |name: &str| {
            let args = ["verify", "-CAfile", "web-ca.crt", "-verify_hostname", name, "dev.crt"];
            openssl(&dir, &args).0
        };
        assert!(verify("app.localhost") && verify("api.localhost"));
        for bad in [
            "localhost",
            "other.localhost",
            "x.app.localhost",
            "app.localhost.evil.example",
        ] {
            assert!(!verify(bad), "{bad}");
        }
        assert_eq!(text(&dir, "dev.crt").matches("DNS:").count(), 2);
        for bad in ["*", "a.b", "", "App", "evil.example"] {
            assert!(issue_dev(&h, &names(&[bad])).is_err(), "{bad}");
        }
        assert_eq!(ensure_web(&h, &host("localhost")).unwrap().key_pem, web.key_pem);
        // CA 不見了：重新產生，WebUI 的憑證跟著換
        std::fs::remove_file(dir.join("web-ca.key")).unwrap();
        let (cert, _) = issue_dev(&h, &names(&["app"])).unwrap();
        std::fs::write(dir.join("dev.crt"), cert).unwrap();
        assert!(verify("app.localhost"));
        assert_ne!(ensure_web(&h, &host("localhost")).unwrap().key_pem, web.key_pem);
    }

    /// 加入 `leaf_dns` 前的狀態檔：視為原本的名稱 (localhost、portia)。Portia 升級後不重簽；WebUI 加上 Artifact 的網域
    #[test]
    fn legacy_state_without_leaf_dns_keeps_the_certificate() {
        let (_t, h) = home();
        let dir = h.path(DIR);
        ensure(&h, &[]).unwrap();
        let web = ensure_web(&h, &host("localhost")).unwrap();
        for f in ["state.json", "web-state.json"] {
            let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join(f)).unwrap()).unwrap();
            v.as_object_mut().unwrap().remove("leaf_dns").expect("written");
            std::fs::write(dir.join(f), serde_json::to_vec(&v).unwrap()).unwrap();
        }
        assert!(!ensure(&h, &[]).unwrap(), "portia kept");
        let ca = std::fs::read(dir.join("web-ca.crt")).unwrap();
        assert_ne!(ensure_web(&h, &host("localhost")).unwrap().key_pem, web.key_pem);
        assert_eq!(std::fs::read(dir.join("web-ca.crt")).unwrap(), ca, "same CA");
    }

    /// 日期換算 (獨立驗算)：1970-01-02 是第 1 天；2026-12-01 是第 20,788 天
    #[test]
    fn day_arithmetic() {
        assert_eq!(day(0, 0), 0);
        assert_eq!(day(DAY_MS - 1, 0), 0);
        assert_eq!(day(DAY_MS, 0), 1);
        assert_eq!(day(-1, 0), -1);
        assert_eq!(ymd(1), (1970, 1, 2));
        assert_eq!(ymd(20_788), (2026, 12, 1));
    }

    const CERT: &str = "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";
    const KEY: &str = "-----BEGIN PRIVATE KEY-----\nMIGH\n-----END PRIVATE KEY-----\n";

    #[test]
    fn custom_pem_is_checked() {
        assert!(check_custom_pem(CERT.as_bytes(), KEY.as_bytes()).is_ok());
        let ec = "-----BEGIN EC PRIVATE KEY-----\nx\n-----END EC PRIVATE KEY-----\n";
        assert!(check_custom_pem(CERT.as_bytes(), ec.as_bytes()).is_ok());
        let enc = "-----BEGIN ENCRYPTED PRIVATE KEY-----\nx\n-----END ENCRYPTED PRIVATE KEY-----\n";
        let both = format!("{CERT}{KEY}");
        let big = format!("{CERT}{}", "A".repeat(70_000));
        for (c, k, why) in [
            (CERT, enc, "encrypted"),
            (KEY, KEY, "no PEM CERTIFICATE"),
            (both.as_str(), KEY, "contains a private key"),
            (CERT, CERT, "no PEM PRIVATE KEY"),
            (big.as_str(), KEY, "larger than"),
            (CERT, "", "no PEM PRIVATE KEY"),
        ] {
            let e = check_custom_pem(c.as_bytes(), k.as_bytes()).unwrap_err().0;
            assert!(e.contains(why), "{why}: {e}");
        }
        assert!(
            check_custom_pem(&[0xff, 0xfe], KEY.as_bytes())
                .unwrap_err()
                .0
                .contains("not PEM")
        );
    }

    #[cfg(unix)]
    #[test]
    fn custom_cert_is_copied_private_and_fails_closed() {
        use std::os::unix::fs::PermissionsExt;
        let (tmp, h) = home();
        assert!(custom_web(&h).unwrap().is_none());
        let (c, k) = (tmp.path().join("c.pem"), tmp.path().join("k.pem"));
        std::fs::write(&c, CERT).unwrap();
        std::fs::write(&k, KEY).unwrap();
        // 來源可以是 symlink (certbot 的 live/)
        let link = tmp.path().join("live.pem");
        std::os::unix::fs::symlink(&k, &link).unwrap();
        let sha = set_custom_web(&h, &c, &link).unwrap();
        assert_eq!(sha.len(), 64);
        let dir = h.path(DIR);
        let mode = std::fs::metadata(dir.join(CUSTOM_KEY)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(custom_web(&h).unwrap(), Some((CERT.to_string(), KEY.to_string())));
        // 來源是目錄：拒絕
        assert!(set_custom_web(&h, tmp.path(), &k).is_err());
        // 私鑰權限太寬、被換成 symlink、只剩一個檔：錯誤 (不退回本機 CA)
        std::fs::set_permissions(dir.join(CUSTOM_KEY), std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(custom_web(&h).is_err());
        std::fs::remove_file(dir.join(CUSTOM_KEY)).unwrap();
        assert!(custom_web(&h).unwrap_err().0.contains("must both exist"));
        std::os::unix::fs::symlink(&k, dir.join(CUSTOM_KEY)).unwrap();
        assert!(custom_web(&h).is_err(), "symlinked key");
        std::fs::remove_file(dir.join(CUSTOM_CRT)).unwrap();
        std::os::unix::fs::symlink(&c, dir.join(CUSTOM_CRT)).unwrap();
        assert!(custom_web(&h).is_err(), "symlinked cert and key");
        // 重新設定會取代 symlink (不寫到 symlink 指向的檔)
        set_custom_web(&h, &c, &k).unwrap();
        assert!(
            !std::fs::symlink_metadata(dir.join(CUSTOM_KEY))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_to_string(&k).unwrap(), KEY);
        assert!(custom_web(&h).unwrap().is_some());
        assert!(remove_custom_web(&h).unwrap());
        assert!(!remove_custom_web(&h).unwrap());
        assert!(custom_web(&h).unwrap().is_none());
    }

    use super::test_cert_until as cert_until;

    /// 數值以 Python 的 `datetime(...).timestamp()` 獨立算出
    #[test]
    fn certificate_expiry_is_read() {
        assert_eq!(not_after_ms(&cert_until(2027, 1, 31)), Some(1_801_353_600_000));
        assert_eq!(not_after_ms(&cert_until(2049, 12, 31)), Some(2_524_521_600_000));
        assert_eq!(not_after_ms(&cert_until(2050, 1, 1)), Some(2_524_608_000_000));
        // 鏈：第一個憑證 (葉) 的值
        let chain = format!("{}{}", cert_until(2027, 1, 31), cert_until(2049, 12, 31));
        assert_eq!(not_after_ms(&chain), Some(1_801_353_600_000));
        // UTCTime 50 以上為 19xx；格式不對、時區不是 Z、日期不存在：讀不出
        assert_eq!(der_time(0x17, b"991231235959Z"), Some(946_684_799_000));
        assert_eq!(der_time(0x17, b"490101000000Z"), Some(2_493_072_000_000));
        assert_eq!(der_time(0x18, b"20270131000000Z"), Some(1_801_353_600_000));
        for (tag, bad) in [
            (0x17, &b"270131000000+0800"[..]),
            (0x17, b"2701310000Z"),
            (0x18, b"270131000000Z"),
            (0x18, b"20270231000000Z"),
            (0x18, b"2027013100000aZ"),
            // 非 ASCII (以位元組位置切開會 panic)
            (0x18, "2027013100000é".as_bytes()),
            (0x17, "27013100000é".as_bytes()),
            (0x18, b"+0270131000000Z"),
            (0x02, b"20270131000000Z"),
        ] {
            assert_eq!(der_time(tag, bad), None, "{}", String::from_utf8_lossy(bad));
        }
        // 不是憑證、截斷、base64 錯誤：None (不 panic)
        let good = cert_until(2027, 1, 31);
        for bad in [
            CERT.to_string(),
            String::new(),
            good.replace("-----END CERTIFICATE-----", ""),
            good.replacen('M', "*", 1),
            format!(
                "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
                "MIIFAAAA"
            ),
            format!(
                "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
                "MIQAAAAAAA=="
            ),
        ] {
            assert_eq!(not_after_ms(&bad), None, "{bad}");
        }
        let body: String = good.lines().filter(|l| !l.starts_with("-----")).collect();
        let der = base64_decode(&body).unwrap();
        for n in 0..der.len() {
            let pem = format!(
                "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
                crate::sanitize::base64(&der[..n])
            );
            assert_eq!(not_after_ms(&pem), None, "truncated at {n}");
        }
        assert_eq!(base64_decode("QUJD"), Some(b"ABC".to_vec()));
        assert_eq!(base64_decode("QQ=="), Some(b"A".to_vec()));
        assert_eq!(base64_decode("Q=Q="), None);
        assert_eq!(base64_decode("QQ==="), None);
    }

    /// `uran web cert`：過期的拒絕，未過期、讀不出到期時間的照常存入 (titania 在 init 時再驗證)
    #[test]
    fn expired_custom_certificate_is_refused() {
        let (tmp, h) = home();
        let (c, k) = (tmp.path().join("c.pem"), tmp.path().join("k.pem"));
        std::fs::write(&k, KEY).unwrap();
        std::fs::write(&c, cert_until(2027, 1, 31)).unwrap();
        let e = set_custom_web_at(&h, &c, &k, 1_801_353_600_000).unwrap_err().0;
        assert!(e.contains("expired at 2027-01-31"), "{e}");
        assert!(custom_web(&h).unwrap().is_none(), "nothing is written");
        set_custom_web_at(&h, &c, &k, 1_801_353_599_999).unwrap();
        assert_eq!(custom_web_not_after(&h), Some(1_801_353_600_000));
        std::fs::write(&c, CERT).unwrap();
        set_custom_web_at(&h, &c, &k, 1_801_353_600_000).unwrap();
        assert_eq!(custom_web_not_after(&h), None);
    }

    /// 本機 CA 的 WebUI 憑證：重新簽發的時間是葉憑證與 CA 較早到期者的前 30 天
    #[test]
    fn web_renewal_time_follows_the_state() {
        let (_tmp, h) = home();
        assert_eq!(web_renew_at_ms(&h), None);
        let now = 1_796_860_800_000; // 2026-12-10
        let dir = h.path(DIR);
        home::ensure_private_dir(&dir).unwrap();
        ensure_profile(&dir, now, &WEB, &["localhost"], &[]).unwrap();
        // 葉憑證：397 天後的午夜 (2028-01-11 = 1_831_161_600_000)，減 30 天
        assert_eq!(web_renew_at_ms(&h), Some(now + (LEAF_DAYS - RENEW_DAYS) * DAY_MS));
        assert_eq!(web_renew_at_ms(&h), Some(1_831_161_600_000 - 30 * 86_400_000));
    }
}

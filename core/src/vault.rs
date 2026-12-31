//! 加密存在 `~/.uran` 的 Secret、機密檔案與私鑰 (`uran encrypt`，`docs/encryption.md`)。
//!
//! 每個檔案以資料金鑰加密 (ChaCha20-Poly1305，檔名為附加資料：檔案互換時解不開)。資料金鑰由解鎖碼包住，放在
//! [`KEY_FILE`]；解鎖碼只給使用者 (復原碼)，並放在 macOS 的鑰匙圈，或 Linux 的記憶體檔案系統 (重開機後消失)。
//! 沒有開啟時，[`seal`] 與 [`open`] 原樣傳回，行為與以前相同。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::hkdf;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::Digest;

use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::process;

const DIR: &str = "vault";
const KEY_FILE: &str = "vault/key.json";
/// 加密後的機密檔案 (`<Environment 的 slot>/<檔名>`)：明文只在 uran 執行時寫到掛給 agent 的目錄
pub const FILES: &str = "vault/secret-files";
/// 加密的檔案以這一行開頭：`uran-enc:1:<資料金鑰的 id>\n`，後面是 nonce 與密文
const MAGIC: &[u8] = b"uran-enc:1:";
/// 加密後最多增加的長度
pub const OVERHEAD: usize = 64;
const VERSION: u32 = 1;
/// 鎖住時的錯誤的開頭；連到這台的 manager 也以它判斷要不要送解鎖碼
pub const LOCKED: &str = "the secrets of this uran are locked";
pub const OTHER_CODE: &str = "this recovery code is for another uran, or an older one";
const KEYCHAIN_SERVICE: &str = "uran-encryption";
const KEYCHAIN_TIMEOUT: Duration = Duration::from_secs(60);

type DataKey = [u8; 32];
/// 金鑰檔與解開的資料金鑰 (id, 金鑰)
type Unlocked = (KeyFile, Vec<(String, DataKey)>);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyFile {
    version: u32,
    /// 解鎖碼的 id：換解鎖碼時改變，也是鑰匙圈與記憶體中的名稱
    id: String,
    /// 新寫入的檔案用的資料金鑰；`None`：正在關閉加密，寫入明文
    active: Option<String>,
    keys: Vec<Wrapped>,
    /// 由哪台 manager 解鎖 (它的 key 的指紋)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    manager: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wrapped {
    id: String,
    /// 以解鎖碼包住的資料金鑰 (hex)
    data: String,
}

// ---------------------------------------------------------------- 解鎖碼

/// 解鎖碼，也是使用者抄下的復原碼：128 bits 亂數，加 10 bits 檢查碼
#[derive(Clone, PartialEq, Eq)]
pub struct Code([u8; 16]);

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_CHARS: usize = 28;

impl Code {
    pub fn generate() -> Result<Self> {
        Ok(Self(random()?))
    }

    fn check(&self) -> u128 {
        let h = sha2::Sha256::digest([b"uran recovery code".as_slice(), &self.0].concat());
        u128::from(u16::from_be_bytes([h[0], h[1]]) >> 6)
    }

    /// 給使用者看的寫法：7 組，每組 4 字
    pub fn show(&self) -> String {
        let n = u128::from_be_bytes(self.0);
        // 128 + 10 bits，前面補 2 bits 0：28 個字元
        let digits = (0..CODE_CHARS).map(|i| {
            let v = match i {
                26 => self.check() >> 5,
                27 => self.check(),
                _ => {
                    let shift = 5 * (25 - i);
                    n >> shift
                }
            };
            ALPHABET[(v & 31) as usize] as char
        });
        let all: String = digits.collect();
        let groups: Vec<&str> = (0..7).map(|i| &all[i * 4..i * 4 + 4]).collect();
        groups.join("-")
    }

    /// 不分大小寫，空白與 `-` 不計；`I`、`L` 當作 1，`O` 當作 0
    pub fn parse(s: &str) -> Result<Self> {
        let bad = || Error::new("this is not a uran recovery code (7 groups of 4 letters and digits)");
        let values = s
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .map(|c| {
                let c = match c.to_ascii_uppercase() {
                    'I' | 'L' => '1',
                    'O' => '0',
                    c => c,
                };
                ALPHABET.iter().position(|a| *a as char == c).map(|p| p as u128)
            })
            .collect::<Option<Vec<_>>>()
            .filter(|v| v.len() == CODE_CHARS && v[0] < 8)
            .ok_or_else(bad)?;
        let n = values[..26].iter().fold(0u128, |n, v| n << 5 | v);
        let code = Self(n.to_be_bytes());
        if values[26] << 5 | values[27] != code.check() {
            return Err(Error::new("this recovery code has a typo; check it and try again"));
        }
        Ok(code)
    }
}

impl std::fmt::Debug for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Code(…)")
    }
}

// ---------------------------------------------------------------- 加密

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    SystemRandom::new()
        .fill(&mut b)
        .map_err(|_| Error::new("cannot get random numbers from the system"))?;
    Ok(b)
}

fn aead(key: &[u8; 32]) -> LessSafeKey {
    LessSafeKey::new(UnboundKey::new(&CHACHA20_POLY1305, key).expect("32 bytes"))
}

fn encrypt(key: &[u8; 32], aad: &str, data: &[u8]) -> Result<Vec<u8>> {
    let nonce: [u8; NONCE_LEN] = random()?;
    let mut body = data.to_vec();
    aead(key)
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad.as_bytes()),
            &mut body,
        )
        .map_err(|_| Error::new("encryption failed"))?;
    Ok([nonce.as_slice(), &body].concat())
}

fn decrypt(key: &[u8; 32], aad: &str, sealed: &[u8]) -> Option<Vec<u8>> {
    let (nonce, body) = sealed.split_at_checked(NONCE_LEN)?;
    let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
    let mut body = body.to_vec();
    let n = aead(key)
        .open_in_place(nonce, Aad::from(aad.as_bytes()), &mut body)
        .ok()?
        .len();
    body.truncate(n);
    Some(body)
}

/// 包住資料金鑰的金鑰
fn wrapping(code: &Code, id: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    hkdf::Salt::new(hkdf::HKDF_SHA256, id.as_bytes())
        .extract(&code.0)
        .expand(&[b"uran vault"], hkdf::HKDF_SHA256)
        .and_then(|okm| okm.fill(&mut out))
        .expect("32 bytes");
    out
}

fn wrap(code: &Code, id: &str, (key_id, key): &(String, DataKey)) -> Result<Wrapped> {
    Ok(Wrapped {
        id: key_id.clone(),
        data: crate::assets::hex(&encrypt(&wrapping(code, id), key_id, key)?),
    })
}

fn unwrap(code: &Code, f: &KeyFile) -> Option<Vec<(String, DataKey)>> {
    let k = wrapping(code, &f.id);
    f.keys
        .iter()
        .map(|w| {
            let key = decrypt(&k, &w.id, &unhex(&w.data)?)?;
            Some((w.id.clone(), key.try_into().ok()?))
        })
        .collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.is_ascii() || !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

// ---------------------------------------------------------------- 金鑰檔與解鎖碼的位置

/// 這個程序用過的解鎖碼：資料目錄 → (id, 解鎖碼)
static CODES: Mutex<Option<HashMap<PathBuf, (String, Code)>>> = Mutex::new(None);

fn codes() -> MutexGuard<'static, Option<HashMap<PathBuf, (String, Code)>>> {
    CODES.lock().unwrap_or_else(|e| e.into_inner())
}

fn remember(home: &Home, id: &str, code: &Code) {
    codes()
        .get_or_insert_default()
        .insert(home.root.clone(), (id.into(), code.clone()));
}

fn forget(home: &Home) {
    if let Some(c) = codes().as_mut() {
        c.remove(&home.root);
    }
}

/// 有沒有開啟加密 (讀不到時當作有：之後的讀取會說明原因)
pub fn on(home: &Home) -> bool {
    !matches!(std::fs::symlink_metadata(home.path(KEY_FILE)), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// 新存的秘密會加密 (關閉加密的途中、讀不到金鑰檔時不算)
pub fn encrypting(home: &Home) -> bool {
    load(home).is_ok_and(|f| f.is_some_and(|f| f.active.is_some()))
}

fn load(home: &Home) -> Result<Option<KeyFile>> {
    if !on(home) {
        return Ok(None);
    }
    let p = home.path(KEY_FILE);
    home::check_private(&p, false)?;
    let text = std::fs::read(&p).map_err(|e| Error::io(p.display(), e))?;
    let f: KeyFile = serde_json::from_slice(&text)
        .map_err(|_| Error::new(format!("{}: damaged, or made by a newer uran", p.display())))?;
    if f.version != VERSION {
        return Err(Error::new(format!(
            "{}: made by a newer uran; update uran",
            p.display()
        )));
    }
    Ok(Some(f))
}

fn save(home: &Home, f: &KeyFile) -> Result<()> {
    home::ensure_private_dir(&home.path(DIR))?;
    let text = serde_json::to_vec(f).map_err(|e| Error::new(e.to_string()))?;
    home::write_atomic(&home.path(KEY_FILE), &text)
}

/// 鑰匙圈或記憶體中的名稱
fn account(home: &Home, id: &str) -> String {
    let root = crate::assets::sha256_hex(home.root.as_os_str().as_encoded_bytes());
    format!("{}-{id}", &root[..16])
}

/// macOS 以外：只在記憶體的目錄。都不是記憶體檔案系統時為 `None`
fn memory_dir(home: &Home) -> Option<PathBuf> {
    if cfg!(test) {
        return Some(home.path("test-memory")).filter(|d| home::ensure_private_dir(d).is_ok());
    }
    let mounts = std::fs::read_to_string("/proc/mounts").ok()?;
    let uid = home::current_uid().ok()?;
    [format!("/run/user/{uid}"), "/dev/shm".into()]
        .into_iter()
        .map(PathBuf::from)
        .find(|d| d.is_dir() && in_memory(&mounts, d))
}

/// `/proc/mounts` 中 `dir` 所在的檔案系統只在記憶體
fn in_memory(mounts: &str, dir: &Path) -> bool {
    mounts
        .lines()
        .filter_map(|l| {
            let mut f = l.split(' ').skip(1);
            Some((Path::new(f.next()?), f.next()?))
        })
        .filter(|(at, _)| dir.starts_with(at))
        // 同一個位置掛了兩次時，後面的在上面
        .max_by_key(|(at, _)| at.components().count())
        .is_some_and(|(_, kind)| ["tmpfs", "ramfs"].contains(&kind))
}

/// Mac 的金鑰放在自己的 keychain；單元測試不碰 keychain，和 Linux 相同
pub const KEYCHAIN: bool = cfg!(all(target_os = "macos", not(test)));

fn memory_file(home: &Home, id: &str) -> Result<PathBuf> {
    memory_dir(home)
        .map(|d| d.join(format!("uran-{}", account(home, id))))
        .ok_or_else(|| Error::new("no memory-only directory to keep the key in (/run/user/<uid> or /dev/shm)"))
}

fn stored(home: &Home, id: &str) -> Option<Code> {
    let text = if KEYCHAIN {
        let mut c = std::process::Command::new("/usr/bin/security");
        c.args([
            "find-generic-password",
            "-s",
            KEYCHAIN_SERVICE,
            "-a",
            &account(home, id),
            "-w",
        ]);
        process::capture(&mut c, None, KEYCHAIN_TIMEOUT, 4096)?
    } else {
        let p = memory_file(home, id).ok()?;
        home::check_private(&p, false).ok()?;
        std::fs::read(&p).ok()?
    };
    Code::parse(&String::from_utf8(text).ok()?).ok()
}

/// 存解鎖碼。值經 stdin 交給 `security`，不出現在程序的參數
fn store(home: &Home, id: &str, code: &Code) -> Result<()> {
    if KEYCHAIN {
        let line = format!(
            "add-generic-password -U -s {KEYCHAIN_SERVICE} -a {} -w {}\n",
            account(home, id),
            code.show()
        );
        let mut c = std::process::Command::new("/usr/bin/security");
        process::capture(c.arg("-i"), Some(line.as_bytes()), KEYCHAIN_TIMEOUT, 64 * 1024);
    } else {
        home::write_atomic(&memory_file(home, id)?, code.show().as_bytes())?;
    }
    if stored(home, id).as_ref() == Some(code) {
        return Ok(());
    }
    Err(Error::new(if KEYCHAIN {
        "the key could not be saved in the login keychain; unlock the keychain and try again (this does not work over SSH)"
    } else {
        "the key could not be kept in memory"
    }))
}

fn discard(home: &Home, id: &str) {
    if KEYCHAIN {
        let mut c = std::process::Command::new("/usr/bin/security");
        c.args([
            "delete-generic-password",
            "-s",
            KEYCHAIN_SERVICE,
            "-a",
            &account(home, id),
        ]);
        process::capture(&mut c, None, KEYCHAIN_TIMEOUT, 64 * 1024);
    } else if let Ok(p) = memory_file(home, id) {
        let _ = std::fs::remove_file(p);
    }
}

fn locked_error(f: &KeyFile) -> Error {
    Error::new(if KEYCHAIN {
        format!(
            "{LOCKED}: the login keychain is locked or no longer has the key; unlock it, or enter the recovery code (uran encrypt unlock)"
        )
    } else if f.manager.is_some() {
        format!(
            "{LOCKED} after a restart: they unlock when the uran that manages this one connects, or enter the recovery code (uran encrypt unlock)"
        )
    } else {
        format!("{LOCKED} after a restart: enter the recovery code (uran encrypt unlock)")
    })
}

/// 開啟加密時的金鑰檔與解開的資料金鑰；鎖住時為錯誤
fn keys(home: &Home) -> Result<Option<Unlocked>> {
    let Some(f) = load(home)? else { return Ok(None) };
    let known = codes()
        .as_ref()
        .and_then(|c| c.get(&home.root))
        .filter(|(id, _)| *id == f.id)
        .map(|(_, c)| c.clone());
    let code = match known {
        Some(c) => {
            // 登出後 `/run/user/<uid>` 會清空：還在執行的程序補回去，之後的命令不必再解鎖
            if !KEYCHAIN && memory_file(home, &f.id).is_ok_and(|p| !p.exists()) {
                let _ = store(home, &f.id, &c);
            }
            c
        }
        None => {
            let c = stored(home, &f.id).ok_or_else(|| locked_error(&f))?;
            remember(home, &f.id, &c);
            c
        }
    };
    let keys = unwrap(&code, &f).ok_or_else(|| Error::new(format!("{KEY_FILE}: does not match the saved key")))?;
    Ok(Some((f, keys)))
}

/// 開啟了加密，但沒有解鎖碼
pub fn locked(home: &Home) -> bool {
    matches!(keys(home), Err(e) if e.0.starts_with(LOCKED))
}

/// 誰解鎖這台：manager 的 key 的指紋
pub fn manager(home: &Home) -> Result<Option<String>> {
    Ok(load(home)?.and_then(|f| f.manager))
}

// ---------------------------------------------------------------- 讀寫

pub fn is_sealed(data: &[u8]) -> bool {
    data.starts_with(MAGIC)
}

fn seal_with((id, key): &(String, DataKey), name: &str, data: &[u8]) -> Result<Vec<u8>> {
    Ok([MAGIC, id.as_bytes(), b"\n", &encrypt(key, name, data)?].concat())
}

/// 要寫進檔案的內容：開啟時加密，否則原樣。`name`：資料目錄下的相對路徑，讀的時候要相同
pub fn seal(home: &Home, name: &str, data: &[u8]) -> Result<Vec<u8>> {
    let Some((f, keys)) = keys(home)? else {
        return Ok(data.to_vec());
    };
    let Some(active) = &f.active else {
        return Ok(data.to_vec());
    };
    let key = keys
        .iter()
        .find(|(id, _)| id == active)
        .ok_or_else(|| Error::new(format!("{KEY_FILE}: the active key is missing")))?;
    seal_with(key, name, data)
}

/// 檔案的內容：加密的解開，明文原樣 (沒有開啟，或開啟時還沒轉換完)
pub fn open(home: &Home, name: &str, data: Vec<u8>) -> Result<Vec<u8>> {
    let Some(rest) = data.strip_prefix(MAGIC) else {
        return Ok(data);
    };
    let bad = |why: &str| Error::new(format!("{name}: {why}"));
    let Some((_, keys)) = keys(home)? else {
        return Err(bad("encrypted, but the key file is missing (~/.uran/vault/key.json)"));
    };
    let (id, sealed) = rest
        .iter()
        .position(|b| *b == b'\n')
        .map(|n| (&rest[..n], &rest[n + 1..]))
        .ok_or_else(|| bad("damaged"))?;
    let (_, key) = keys
        .iter()
        .find(|(k, _)| k.as_bytes() == id)
        .ok_or_else(|| bad("encrypted with a key this uran does not have"))?;
    decrypt(key, name, sealed).ok_or_else(|| bad("changed or damaged, so it cannot be decrypted"))
}

// ---------------------------------------------------------------- 開啟、關閉、換金鑰 (持有全域鎖時呼叫)

/// 加密的檔案：(名稱, 路徑)
fn targets(home: &Home) -> Result<Vec<(String, PathBuf)>> {
    let mut out = Vec::new();
    let mut add = |rel: &str, key_only: bool| -> Result<()> {
        for f in files(&home.path(rel))? {
            let name = f.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            // `.` 開頭的是寫到一半的暫存檔
            if !name.starts_with('.') && (!key_only || name.ends_with(".key")) {
                out.push((format!("{rel}/{name}"), f));
            }
        }
        Ok(())
    };
    add(home::SECRETS, false)?;
    add(crate::tls::DIR, true)?;
    for d in dirs(&home.path(FILES))? {
        let slot = d.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        add(&format!("{FILES}/{slot}"), false)?;
    }
    Ok(out)
}

fn entries(dir: &Path, want: fn(&std::fs::FileType) -> bool) -> Result<Vec<PathBuf>> {
    let io = |e| Error::io(dir.display(), e);
    let mut out = Vec::new();
    match std::fs::read_dir(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(io(e)),
        Ok(l) => {
            for e in l {
                let e = e.map_err(io)?;
                if want(&e.file_type().map_err(io)?) {
                    out.push(e.path());
                }
            }
        }
    }
    out.sort();
    Ok(out)
}

fn files(dir: &Path) -> Result<Vec<PathBuf>> {
    entries(dir, |t| t.is_file())
}

fn dirs(dir: &Path) -> Result<Vec<PathBuf>> {
    entries(dir, |t| t.is_dir())
}

/// 全部檔案換成目前的寫法 (`active` 的金鑰，或明文)。修改時間不變：daemon 以它判斷秘密有沒有換過
fn convert(home: &Home) -> Result<()> {
    let Some(f) = load(home)? else { return Ok(()) };
    let want = f
        .active
        .map(|id| [MAGIC, id.as_bytes(), b"\n"].concat())
        .unwrap_or_default();
    for (name, p) in targets(home)? {
        home::check_private(&p, false)?;
        let io = |e| Error::io(p.display(), e);
        let old = std::fs::read(&p).map_err(io)?;
        if if want.is_empty() {
            !is_sealed(&old)
        } else {
            old.starts_with(&want)
        } {
            continue;
        }
        let at = std::fs::metadata(&p).and_then(|m| m.modified()).map_err(io)?;
        let new = seal(home, &name, &open(home, &name, old)?)?;
        home::write_atomic(&p, &new)?;
        std::fs::File::options()
            .write(true)
            .open(&p)
            .and_then(|f| f.set_modified(at))
            .map_err(io)?;
    }
    Ok(())
}

fn new_key() -> Result<(String, DataKey)> {
    Ok((crate::assets::hex(&random::<8>()?), random()?))
}

/// 開啟加密，並把現有的檔案加密。已開啟時確認解鎖碼相同，做完上次沒做完的
pub fn enable(home: &Home, code: &Code, manager: Option<&str>) -> Result<()> {
    if let Some(mut f) = load(home)? {
        unlock(home, code)?;
        if manager.is_some() && f.manager.as_deref() != manager {
            f.manager = manager.map(Into::into);
            save(home, &f)?;
        }
        return resume(home);
    }
    let id = crate::assets::hex(&random::<8>()?);
    let key = new_key()?;
    store(home, &id, code)?;
    // 先放好加密的機密檔案才存金鑰檔：從那一刻起都從加密的位置讀
    crate::assets::remove_tree(&home.path(FILES))?;
    for d in dirs(&home.path(home::SECRET_FILES))? {
        let slot = d.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        // 暫停的和其他的放在一起：正本不分暫停
        let slot = slot.strip_suffix(".paused").unwrap_or(slot);
        for f in files(&d)? {
            let name = f.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            if name.starts_with('.') {
                continue;
            }
            let rel = format!("{FILES}/{slot}/{name}");
            let body = std::fs::read(&f).map_err(|e| Error::io(f.display(), e))?;
            write_file(home, &rel, &seal_with(&key, &rel, &body)?)?;
        }
    }
    save(
        home,
        &KeyFile {
            version: VERSION,
            active: Some(key.0.clone()),
            keys: vec![wrap(code, &id, &key)?],
            id: id.clone(),
            manager: manager.map(Into::into),
        },
    )?;
    remember(home, &id, code);
    finish(home)
}

/// 寫入 `rel`，建立上層目錄
pub fn write_file(home: &Home, rel: &str, data: &[u8]) -> Result<()> {
    let p = home.path(rel);
    let above: Vec<&Path> = p.ancestors().skip(1).take_while(|d| *d != home.root).collect();
    for d in above.into_iter().rev() {
        home::ensure_private_dir(d)?;
    }
    home::write_atomic(&p, data)
}

/// 已開啟時，把還是明文的檔案也加密
pub fn resume(home: &Home) -> Result<()> {
    if load(home)?.is_some_and(|f| f.active.is_none()) {
        return Err(Error::new(
            "encryption is being turned off; run `uran encrypt off` again first",
        ));
    }
    finish(home)
}

/// 轉換完成後，刪掉不再使用的資料金鑰
fn finish(home: &Home) -> Result<()> {
    convert(home)?;
    if let Some(mut f) = load(home)?
        && f.keys.len() > 1
    {
        f.keys.retain(|k| Some(&k.id) == f.active.as_ref());
        save(home, &f)?;
    }
    Ok(())
}

/// 檔案都改回明文。`files`：機密檔案改回明文的位置
pub fn disable(home: &Home, files: impl FnOnce() -> Result<()>) -> Result<()> {
    let Some((mut f, _)) = keys(home)? else { return Ok(()) };
    f.active = None;
    save(home, &f)?;
    convert(home)?;
    files()?;
    let p = home.path(KEY_FILE);
    std::fs::remove_file(&p).map_err(|e| Error::io(p.display(), e))?;
    forget(home);
    discard(home, &f.id);
    crate::assets::remove_tree(&home.path(DIR))
}

/// 以解鎖碼解鎖，直到重開機 (macOS：存回鑰匙圈)
pub fn unlock(home: &Home, code: &Code) -> Result<()> {
    let Some(f) = load(home)? else {
        return Err(Error::new("nothing is encrypted here (uran encrypt on)"));
    };
    unwrap(code, &f).ok_or_else(|| Error::new(OTHER_CODE))?;
    store(home, &f.id, code)?;
    remember(home, &f.id, code);
    Ok(())
}

/// 換解鎖碼與資料金鑰，全部重新加密；舊的都不能用。每一步中斷後，再執行 [`enable`] 或這裡都能做完
pub fn rotate(home: &Home, code: &Code) -> Result<()> {
    finish(home)?;
    let Some((f, old)) = keys(home)? else {
        return Err(Error::new("nothing is encrypted here (uran encrypt on)"));
    };
    let id = crate::assets::hex(&random::<8>()?);
    let key = new_key()?;
    store(home, &id, code)?;
    let all = std::iter::once(&key).chain(&old);
    save(
        home,
        &KeyFile {
            version: VERSION,
            active: Some(key.0.clone()),
            keys: all.map(|k| wrap(code, &id, k)).collect::<Result<_>>()?,
            id: id.clone(),
            manager: f.manager.clone(),
        },
    )?;
    remember(home, &id, code);
    discard(home, &f.id);
    finish(home)
}

/// 刪掉金鑰與解鎖碼 (撤銷這台主機)
pub fn destroy(home: &Home) -> Result<()> {
    if let Ok(Some(f)) = load(home) {
        discard(home, &f.id);
    }
    forget(home);
    crate::assets::remove_tree(&home.path(DIR))
}

/// 沒有開啟加密，而且存著外洩後別人能用的 token 或私鑰 (資料庫與 WebUI 的密碼只在這台有用)
pub fn advised(home: &Home) -> bool {
    const LOCAL_ONLY: [&str; 3] = ["db-password", "db-agent-password", "web-password"];
    !on(home)
        && files(&home.path(home::SECRETS)).is_ok_and(|l| {
            l.iter()
                .filter_map(|p| p.file_name()?.to_str())
                .any(|n| !n.starts_with('.') && !LOCAL_ONLY.contains(&n))
        })
}

/// (加密的檔案數, 還是明文的)
pub fn count(home: &Home) -> Result<(usize, Vec<String>)> {
    let (mut sealed, mut plain) = (0, Vec::new());
    for (name, p) in targets(home)? {
        let mut head = vec![0; MAGIC.len()];
        let read = std::fs::File::open(&p).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head));
        if read.is_ok() && head == MAGIC {
            sealed += 1;
        } else {
            plain.push(name);
        }
    }
    Ok((sealed, plain))
}

// ---------------------------------------------------------------- 整顆硬碟的加密

/// 資料目錄所在的硬碟有沒有加密 (FileVault、LUKS)；判斷不了時為 `None`
pub fn disk_encrypted(home: &Home) -> Option<bool> {
    let run = |program: &str, args: &[&str]| {
        process::output_within(std::process::Command::new(program).args(args), Duration::from_secs(5))
    };
    if cfg!(target_os = "macos") {
        let out = run("/usr/bin/fdesetup", &["status"])?;
        return Some(out.contains("FileVault is On"));
    }
    let source = run("findmnt", &["-nvo", "SOURCE", "--target", home.root.to_str()?])?;
    let source = source.lines().next()?.trim();
    let kinds = run("lsblk", &["-snro", "TYPE", source])?;
    Some(kinds.lines().any(|k| k.trim() == "crypt"))
}

/// 測試用：像重開機一樣，這個程序與記憶體中的解鎖碼都不見
#[doc(hidden)]
pub fn forget_until_unlocked(home: &Home) {
    if let Ok(Some(f)) = load(home) {
        discard(home, &f.id);
    }
    forget(home);
}

#[cfg(test)]
mod tests {
    use super::{forget_until_unlocked as reboot, *};
    use crate::secrets;

    fn home() -> (tempfile::TempDir, Home) {
        let tmp = tempfile::tempdir().unwrap();
        let h = Home::open_at(&tmp.path().join("u")).unwrap();
        (tmp, h)
    }

    fn raw(h: &Home, rel: &str) -> Vec<u8> {
        std::fs::read(h.path(rel)).unwrap()
    }

    #[test]
    fn codes_are_checked() {
        // 獨立算出的樣本 (Python：int.from_bytes 與 hashlib)
        let c = Code([0xff; 16]);
        assert_eq!(&c.show()[..32], "7ZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZ");
        for _ in 0..50 {
            let c = Code::generate().unwrap();
            let s = c.show();
            assert_eq!(s.len(), 34);
            assert_eq!(Code::parse(&s).unwrap(), c);
            assert_eq!(Code::parse(&s.to_lowercase().replace('-', " ")).unwrap(), c);
            assert_eq!(
                Code::parse(&s.replace('1', "l").replace('0', "o")).unwrap(),
                c,
                "look-alike letters"
            );
            // 相鄰兩字對調、少一字
            assert!(Code::parse(&s[1..]).is_err());
        }
        for bad in ["", "ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ", "héé"] {
            assert!(Code::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(format!("{c:?}"), "Code(…)");
    }

    #[test]
    fn nothing_changes_until_it_is_turned_on() {
        let (_t, h) = home();
        assert!(!on(&h) && !locked(&h));
        secrets::set(&h, "gitlab-bot-token", "glpat-abcdefgh").unwrap();
        assert_eq!(raw(&h, "secrets/gitlab-bot-token"), b"glpat-abcdefgh\n");
    }

    #[test]
    fn secrets_are_encrypted_and_survive_a_restart() {
        let (_t, h) = home();
        secrets::set(&h, "gitlab-bot-token", "glpat-abcdefgh").unwrap();
        let p = h.path("secrets/gitlab-bot-token");
        let at = std::fs::metadata(&p).unwrap().modified().unwrap();
        let code = Code::generate().unwrap();
        enable(&h, &code, None).unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().modified().unwrap(), at);
        assert_eq!(count(&h).unwrap(), (1, vec![]));
        let get = |n| secrets::get(&h, n).map_err(|e| e.0);
        assert_eq!(get("gitlab-bot-token").unwrap().unwrap(), "glpat-abcdefgh");
        secrets::set(&h, "claude-oauth-token", "sk-ant-oat-1").unwrap();
        for f in ["secrets/gitlab-bot-token", "secrets/claude-oauth-token", KEY_FILE] {
            let b = raw(&h, f);
            assert!(!b.windows(5).any(|w| w == b"glpat" || w == b"sk-an"), "{f}");
            assert!(!String::from_utf8_lossy(&b).contains(&code.show()));
        }

        reboot(&h);
        assert!(locked(&h));
        assert!(get("gitlab-bot-token").unwrap_err().starts_with(LOCKED));
        assert!(secrets::set(&h, "claude-oauth-token", "sk-new-value").is_err());
        assert!(secrets::is_set(&h, "claude-oauth-token").unwrap());
        assert!(unlock(&h, &Code::generate().unwrap()).is_err());
        assert!(locked(&h), "a wrong code changes nothing");
        unlock(&h, &code).unwrap();
        assert_eq!(get("claude-oauth-token").unwrap().unwrap(), "sk-ant-oat-1");
    }

    /// 檔案互換、改過、截斷、換成別台的：都拒絕，不當成明文或空的
    #[test]
    fn moved_or_changed_files_are_refused() {
        let (_t, h) = home();
        enable(&h, &Code::generate().unwrap(), None).unwrap();
        secrets::set(&h, "gitlab-bot-token", "glpat-abcdefgh").unwrap();
        secrets::set(&h, "claude-oauth-token", "sk-ant-oat-1").unwrap();
        let (a, b) = (h.path("secrets/gitlab-bot-token"), h.path("secrets/claude-oauth-token"));
        let good = std::fs::read(&a).unwrap();
        let put = |d: &[u8]| {
            home::write_atomic(&a, d).unwrap();
            secrets::get(&h, "gitlab-bot-token").is_err()
        };
        assert!(put(&std::fs::read(&b).unwrap()), "swapped");
        for i in [MAGIC.len(), good.len() / 2, good.len() - 1] {
            let mut d = good.clone();
            d[i] ^= 1;
            assert!(put(&d), "byte {i}");
        }
        for n in [MAGIC.len(), MAGIC.len() + 17, good.len() - 1] {
            assert!(put(&good[..n]), "cut at {n}");
        }
        assert!(!put(&good));

        let (_t2, other) = home();
        enable(&other, &Code::generate().unwrap(), None).unwrap();
        home::write_atomic(&other.path("secrets/gitlab-bot-token"), &good).unwrap();
        assert!(secrets::get(&other, "gitlab-bot-token").is_err());
        // 金鑰檔不見：錯誤，不會重新產生
        std::fs::remove_file(h.path(KEY_FILE)).unwrap();
        assert!(
            secrets::get(&h, "gitlab-bot-token")
                .unwrap_err()
                .0
                .contains("key file is missing")
        );
    }

    #[test]
    fn turning_it_off_restores_plain_files() {
        let (_t, h) = home();
        enable(&h, &Code::generate().unwrap(), None).unwrap();
        secrets::set(&h, "gitlab-bot-token", "glpat-abcdefgh").unwrap();
        disable(&h, || Ok(())).unwrap();
        assert!(!on(&h));
        assert_eq!(raw(&h, "secrets/gitlab-bot-token"), b"glpat-abcdefgh\n");
        assert!(std::fs::read_dir(h.path("test-memory")).unwrap().next().is_none());
    }

    #[test]
    fn rotating_replaces_the_code_and_the_key() {
        let (_t, h) = home();
        let (old, new) = (Code::generate().unwrap(), Code::generate().unwrap());
        enable(&h, &old, Some("SHA256:x")).unwrap();
        secrets::set(&h, "gitlab-bot-token", "glpat-abcdefgh").unwrap();
        let before = raw(&h, "secrets/gitlab-bot-token");
        let kept = raw(&h, KEY_FILE);
        rotate(&h, &new).unwrap();
        assert_ne!(before, raw(&h, "secrets/gitlab-bot-token"));
        assert_eq!(load(&h).unwrap().unwrap().keys.len(), 1);
        assert_eq!(manager(&h).unwrap().as_deref(), Some("SHA256:x"));
        reboot(&h);
        assert!(unlock(&h, &old).is_err());
        unlock(&h, &new).unwrap();
        assert_eq!(secrets::get(&h, "gitlab-bot-token").unwrap().unwrap(), "glpat-abcdefgh");
        // 以舊的金鑰檔也解不開新的檔案
        home::write_atomic(&h.path(KEY_FILE), &kept).unwrap();
        unlock(&h, &old).unwrap();
        assert!(secrets::get(&h, "gitlab-bot-token").is_err());
    }

    /// 轉換到一半中斷：明文與加密的都讀得到，再執行一次就做完
    #[test]
    fn an_interrupted_conversion_can_be_finished() {
        let (_t, h) = home();
        let code = Code::generate().unwrap();
        enable(&h, &code, None).unwrap();
        home::write_atomic(&h.path("secrets/gitlab-bot-token"), b"glpat-abcdefgh\n").unwrap();
        assert_eq!(count(&h).unwrap().1, ["secrets/gitlab-bot-token"]);
        assert_eq!(secrets::get(&h, "gitlab-bot-token").unwrap().unwrap(), "glpat-abcdefgh");
        assert!(enable(&h, &Code::generate().unwrap(), None).is_err(), "another code");
        enable(&h, &code, None).unwrap();
        assert_eq!(count(&h).unwrap(), (1, vec![]));
        // 關到一半
        let mut f = load(&h).unwrap().unwrap();
        f.active = None;
        save(&h, &f).unwrap();
        secrets::set(&h, "claude-oauth-token", "sk-ant-oat-1").unwrap();
        assert_eq!(count(&h).unwrap(), (1, vec!["secrets/claude-oauth-token".into()]));
        assert!(enable(&h, &code, None).is_err());
        disable(&h, || Ok(())).unwrap();
        assert_eq!(raw(&h, "secrets/gitlab-bot-token"), b"glpat-abcdefgh\n");
    }

    #[test]
    fn the_key_is_only_kept_on_a_memory_file_system() {
        let mounts = "/dev/sda1 / ext4 rw 0 0\ntmpfs /run tmpfs rw 0 0\ntmpfs /run/user/1000 tmpfs rw 0 0\n/dev/sda2 /dev/shm ext4 rw 0 0\n";
        assert!(in_memory(mounts, Path::new("/run/user/1000")));
        assert!(!in_memory(mounts, Path::new("/dev/shm")));
        assert!(!in_memory(mounts, Path::new("/home/a")));
        assert!(!in_memory("", Path::new("/run/user/1000")));
        let over = "tmpfs /dev/shm tmpfs rw 0 0\n/dev/sda2 /dev/shm ext4 rw 0 0\n";
        assert!(!in_memory(over, Path::new("/dev/shm")));
    }
}

//! WebUI 提出、等待 `uran confirm` 的設定變更 (docs/web/README.md「設定」)：`state/web-proposals.json` (0600)。
//!
//! 規則：每個鍵最多一筆 (新的取代舊的)、全部最多 [`MAX`] 筆、128 bit 隨機 id、[`TTL_MS`] 後過期、
//! 綁定提出時該鍵的有效值 (套用預設值後的 SHA-256；之後該鍵改變就作廢，其他設定的變更與預設值的寫出不影響)、套用或拒絕後刪除 (只能用一次)。
//! 只存設定鍵與值，不存 Secret。寫入的呼叫端必須持有全域鎖 (`lock::START_FILE`)。

use std::io::Read;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::home::{self, Home};

pub const FILE: &str = "state/web-proposals.json";
/// 同時存在的上限
pub const MAX: usize = 8;
/// 有效時間
pub const TTL_MS: i64 = 60 * 60 * 1000;
/// 檔案大小上限 (超過視為損毀，fail closed)
const MAX_FILE: u64 = 256 * 1024;
/// 能提出的鍵 (core 級別表的「待確認」；兩邊由測試對齊)
pub const KEYS: [&str; 2] = ["workspace", "gitlab.url"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    /// 32 個小寫 hex
    pub id: String,
    pub key: String,
    /// `uran config set` 的原始值；`None` 為恢復預設
    pub value: Option<String>,
    pub created_ms: i64,
    /// 提出時這個鍵的有效值的 SHA-256 ([`key_hash`]；欄位名稱沿用舊版，
    /// 舊版存的整份檔案或原始值的 SHA-256 不會相符：視為作廢)
    pub settings_sha256: String,
    pub actor: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Valid,
    Expired,
    /// 提出後這個鍵的有效值改變
    Stale,
}

impl Proposal {
    pub fn state(&self, now_ms: i64, settings_sha256: &str) -> State {
        if now_ms >= self.created_ms.saturating_add(TTL_MS) || now_ms < self.created_ms {
            State::Expired
        } else if self.settings_sha256 != settings_sha256 {
            State::Stale
        } else {
            State::Valid
        }
    }
}

/// `key` (以 `.` 分隔的路徑) 目前的有效值 (`settings.toml` 套用預設值與遷移後) 的 SHA-256：
/// 寫出與省略預設值、其他鍵的儲存都不改變結果。檔案讀不到或格式不對時回錯誤 (fail closed)
pub fn key_hash(home: &Home, key: &str) -> Result<String> {
    let cfg = crate::config::Config::load_readonly(home)?;
    let all = serde_json::to_value(&cfg).map_err(|e| Error::new(e.to_string()))?;
    let value = key
        .split('.')
        .try_fold(&all, |v, part| v.get(part))
        .unwrap_or(&serde_json::Value::Null);
    let value = serde_json::to_string(value).map_err(|e| Error::new(e.to_string()))?;
    Ok(crate::assets::sha256_hex(format!("{key}\0{value}").as_bytes()))
}

/// 所有提案 (含過期與作廢的)；檔案不存在時為空。權限、格式不對時報錯 (fail closed)。
pub fn load(home: &Home) -> Result<Vec<Proposal>> {
    let p = home.path(FILE);
    match std::fs::symlink_metadata(&p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io(p.display(), e)),
        Ok(_) => home::check_private(&p, false)?,
    }
    let mut text = String::new();
    std::fs::File::open(&p)
        .and_then(|f| f.take(MAX_FILE + 1).read_to_string(&mut text))
        .map_err(|e| Error::io(p.display(), e))?;
    if text.len() as u64 > MAX_FILE {
        return Err(Error::new(format!("{}: too large", p.display())));
    }
    let list: Vec<Proposal> = serde_json::from_str(&text).map_err(|e| Error::new(format!("{}: {e}", p.display())))?;
    if list.iter().any(|x| !KEYS.contains(&x.key.as_str())) {
        return Err(Error::new(format!("{}: unknown key", p.display())));
    }
    Ok(list)
}

fn save(home: &Home, list: &[Proposal]) -> Result<()> {
    let p = home.path(FILE);
    if list.is_empty() {
        return match std::fs::remove_file(&p) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(Error::io(p.display(), e)),
        };
    }
    let text = serde_json::to_string_pretty(list).map_err(|e| Error::new(e.to_string()))?;
    home::write_atomic(&p, text.as_bytes())
}

/// 有效 (未過期、未作廢) 的提案
pub fn valid(home: &Home, now_ms: i64) -> Result<Vec<Proposal>> {
    let mut out = Vec::new();
    for p in load(home)? {
        if p.state(now_ms, &key_hash(home, &p.key)?) == State::Valid {
            out.push(p);
        }
    }
    Ok(out)
}

fn random_id() -> Result<String> {
    let mut buf = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .map_err(|e| Error::io("/dev/urandom", e))?;
    Ok(crate::assets::hex(&buf))
}

/// 新增提案 (綁定 `settings.toml` 中這個鍵目前的值)：同一個鍵的舊提案、過期與作廢的一併移除；超過上限時拒絕。
pub fn propose(home: &Home, key: &str, value: Option<String>, actor: &str, now_ms: i64) -> Result<Proposal> {
    if !KEYS.contains(&key) {
        return Err(Error::new(format!("{key} cannot be proposed")));
    }
    let hash = key_hash(home, key)?;
    let mut list: Vec<Proposal> = valid(home, now_ms)?.into_iter().filter(|p| p.key != key).collect();
    if list.len() >= MAX {
        return Err(Error::new(format!(
            "too many pending changes (at most {MAX}); confirm or cancel some first"
        )));
    }
    let p = Proposal {
        id: random_id()?,
        key: key.to_string(),
        value,
        created_ms: now_ms,
        settings_sha256: hash,
        actor: actor.to_string(),
    };
    list.push(p.clone());
    save(home, &list)?;
    Ok(p)
}

/// 刪除某個鍵的提案；回傳被刪除的提案 (沒有時 `None`)
pub fn cancel(home: &Home, key: &str) -> Result<Option<Proposal>> {
    remove_where(home, |p| p.key == key)
}

/// 取出 (刪除) 指定 id 的提案：只能用一次
pub fn take(home: &Home, id: &str) -> Result<Option<Proposal>> {
    remove_where(home, |p| p.id == id)
}

fn remove_where(home: &Home, pick: impl Fn(&Proposal) -> bool) -> Result<Option<Proposal>> {
    let mut list = load(home)?;
    let Some(i) = list.iter().position(pick) else {
        return Ok(None);
    };
    let p = list.remove(i);
    save(home, &list)?;
    Ok(Some(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> (tempfile::TempDir, Home) {
        let tmp = tempfile::tempdir().unwrap();
        let h = Home::open_at(&tmp.path().join("u")).unwrap();
        (tmp, h)
    }

    #[test]
    fn one_per_key_with_random_ids() {
        let (_t, h) = home();
        let a = propose(&h, "workspace", Some("/a".into()), "uran", 1000).unwrap();
        let b = propose(&h, "workspace", Some("/b".into()), "uran", 1000).unwrap();
        assert_ne!(a.id, b.id);
        assert_eq!(a.id.len(), 32);
        assert!(a.id.bytes().all(|c| c.is_ascii_hexdigit()));
        let list = load(&h).unwrap();
        assert_eq!(list, vec![b.clone()], "the newer one replaces the older");
        propose(&h, "gitlab.url", None, "uran", 1000).unwrap();
        assert_eq!(valid(&h, 1000).unwrap().len(), 2);
        // 只有待確認的鍵
        for bad in ["agent.memory", "Workspace", "gitlab.URL", "web.port", ""] {
            assert!(propose(&h, bad, Some("x".into()), "uran", 1000).is_err(), "{bad}");
        }
        // 單次：取出後就沒有了
        assert_eq!(take(&h, &b.id).unwrap(), Some(b.clone()));
        assert_eq!(take(&h, &b.id).unwrap(), None);
        assert!(cancel(&h, "gitlab.url").unwrap().is_some());
        assert!(!h.path(FILE).exists(), "empty list removes the file");
    }

    /// 過期與作廢：只有該鍵的值改變才作廢；其他設定的變更 (核准套件、白名單、遷移寫回) 不影響
    #[test]
    fn expiry_and_settings_changes_void_proposals() {
        let (_t, h) = home();
        let p = propose(&h, "workspace", Some("/a".into()), "uran", 10_000).unwrap();
        let hash = key_hash(&h, "workspace").unwrap();
        assert_eq!(p.state(10_000 + TTL_MS - 1, &hash), State::Valid);
        assert_eq!(p.state(10_000 + TTL_MS, &hash), State::Expired);
        // 時鐘倒退也不接受
        assert_eq!(p.state(9_999, &hash), State::Expired);
        // 其他鍵改變 (檔案的內容與 SHA-256 都變了)：仍有效
        let mut cfg = crate::config::Config::default();
        cfg.package.npm = vec!["react".into()];
        cfg.save(&h).unwrap();
        assert_eq!(key_hash(&h, "workspace").unwrap(), hash, "workspace is still absent");
        assert_eq!(valid(&h, 10_001).unwrap(), std::slice::from_ref(&p));
        let g = propose(&h, "gitlab.url", Some("https://a.example".into()), "uran", 10_000).unwrap();
        // 這個鍵改變：作廢 (另一個鍵的提案不受影響)
        cfg.workspace = Some("/b".into());
        cfg.save(&h).unwrap();
        let now_hash = key_hash(&h, "workspace").unwrap();
        assert_ne!(hash, now_hash);
        assert_eq!(p.state(10_001, &now_hash), State::Stale);
        assert_eq!(valid(&h, 10_001).unwrap(), std::slice::from_ref(&g));
        // 改回原本的值以外的值再改回：值相同就相同 (綁定的是值)
        cfg.gitlab.url = "https://b.example".into();
        cfg.save(&h).unwrap();
        assert!(valid(&h, 10_001).unwrap().is_empty(), "gitlab.url changed too");
        // 讀不到或格式不對：錯誤 (fail closed)
        std::fs::write(h.path(home::SETTINGS), "[[[").unwrap();
        assert!(key_hash(&h, "workspace").is_err());
        assert!(valid(&h, 10_001).is_err());
        // 鍵名不同、值相同：hash 不同
        std::fs::remove_file(h.path(home::SETTINGS)).unwrap();
        assert_ne!(key_hash(&h, "workspace").unwrap(), key_hash(&h, "gitlab.url").unwrap());
    }

    /// KEYS 的每個鍵：改值後雜湊一定改變，路徑對得到設定中的欄位 (對不到時永遠是 null，改值也不會作廢提案)。
    /// 新增鍵時這裡要給一個合法的新值
    #[test]
    fn every_key_hash_follows_its_value() {
        for key in KEYS {
            let (_t, h) = home();
            let before = key_hash(&h, key).unwrap();
            let toml = match key {
                "workspace" => format!("workspace = {:?}\n", h.root.join("ws-other").display().to_string()),
                "gitlab.url" => "[gitlab]\nurl = \"https://other.example\"\n".to_string(),
                other => panic!("give {other} a new value in this test"),
            };
            home::write_atomic(&h.path(home::SETTINGS), toml.as_bytes()).unwrap();
            let after = key_hash(&h, key).unwrap();
            assert_ne!(after, before, "{key}");
            let cfg = crate::config::Config::load_readonly(&h).unwrap();
            let all = serde_json::to_value(&cfg).unwrap();
            assert!(
                key.split('.')
                    .try_fold(&all, |v, p| v.get(p))
                    .is_some_and(|v| !v.is_null()),
                "{key} is not a settings field"
            );
            // 其他鍵不受影響
            for k in KEYS.iter().filter(|k| **k != key) {
                let (_t2, h2) = home();
                assert_eq!(key_hash(&h, k).unwrap(), key_hash(&h2, k).unwrap(), "{key} -> {k}");
            }
        }
    }

    /// 雜湊的是套用預設值後的有效值：沒有檔案、省略的鍵、明確寫出的預設值都相同；
    /// 無關的儲存 (會寫出所有預設值) 不讓提案作廢
    #[test]
    fn hashes_use_effective_values() {
        let (_t, h) = home();
        let absent: Vec<String> = KEYS.iter().map(|k| key_hash(&h, k).unwrap()).collect();
        let p = propose(&h, "gitlab.url", Some("https://a.example".into()), "uran", 10_000).unwrap();
        // 只有一個無關的鍵、其他省略
        home::write_atomic(&h.path(home::SETTINGS), b"[package]\nnpm = [\"react\"]\n").unwrap();
        for (k, want) in KEYS.iter().zip(&absent) {
            assert_eq!(&key_hash(&h, k).unwrap(), want, "{k}");
        }
        // 無關的儲存：所有預設值都寫出
        let mut cfg = crate::config::Config::load(&h).unwrap();
        cfg.package.npm.push("vue".into());
        cfg.save(&h).unwrap();
        let text = std::fs::read_to_string(h.path(home::SETTINGS)).unwrap();
        assert!(text.contains("[gitlab]"), "{text}");
        for (k, want) in KEYS.iter().zip(&absent) {
            assert_eq!(&key_hash(&h, k).unwrap(), want, "{k}");
        }
        assert_eq!(valid(&h, 10_001).unwrap(), std::slice::from_ref(&p));
        // 值真的改變才作廢
        cfg.gitlab.url = "https://b.example".into();
        cfg.save(&h).unwrap();
        assert_ne!(key_hash(&h, "gitlab.url").unwrap(), absent[1]);
        assert!(valid(&h, 10_001).unwrap().is_empty());
    }

    #[test]
    fn at_most_eight() {
        let (_t, h) = home();
        // 只有兩個鍵能提出：直接寫入 8 筆，模擬上限
        let base = propose(&h, "workspace", Some("/a".into()), "uran", 1).unwrap();
        let many: Vec<Proposal> = (0..MAX)
            .map(|i| Proposal {
                id: format!("{i:032x}"),
                key: "gitlab.url".into(),
                settings_sha256: key_hash(&h, "gitlab.url").unwrap(),
                ..base.clone()
            })
            .collect();
        save(&h, &many).unwrap();
        let e = propose(&h, "workspace", Some("/b".into()), "uran", 2).unwrap_err();
        assert!(e.0.contains("too many"), "{}", e.0);
    }

    #[cfg(unix)]
    #[test]
    fn tampered_files_fail_closed() {
        use std::os::unix::fs::PermissionsExt;
        let (t, h) = home();
        propose(&h, "workspace", Some("/a".into()), "uran", 1).unwrap();
        let p = h.path(FILE);
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load(&h).is_err(), "world-readable");
        std::fs::remove_file(&p).unwrap();
        let outside = t.path().join("x.json");
        std::fs::write(&outside, "[]").unwrap();
        std::os::unix::fs::symlink(&outside, &p).unwrap();
        assert!(load(&h).is_err(), "symlink");
        std::fs::remove_file(&p).unwrap();
        home::write_atomic(
            &p,
            br#"[{"id":"x","key":"web.port","value":"1","created_ms":1,"settings_sha256":"a","actor":"u"}]"#,
        )
        .unwrap();
        assert!(load(&h).is_err(), "key that cannot be proposed");
    }
}

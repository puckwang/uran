//! WebUI 提出、等待 `uran confirm` 的設定變更 (docs/web/README.md「設定」)：`state/web-proposals.json` (0600)。
//!
//! 規則：每個鍵最多一筆 (新的取代舊的)、全部最多 [`MAX`] 筆、128 bit 隨機 id、[`TTL_MS`] 後過期、
//! 綁定提出時 `settings.toml` 的 SHA-256 (之後設定改變就作廢)、套用或拒絕後刪除 (只能用一次)。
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
    /// 提出時 `settings.toml` 的 SHA-256 (檔案不存在時為 `absent`)
    pub settings_sha256: String,
    pub actor: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Valid,
    Expired,
    /// 提出後 `settings.toml` 改變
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

/// `settings.toml` 目前內容的 SHA-256；不存在時為 `absent`
pub fn settings_hash(home: &Home) -> Result<String> {
    let p = home.path(home::SETTINGS);
    match std::fs::read(&p) {
        Ok(b) => Ok(crate::assets::sha256_hex(&b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok("absent".into()),
        Err(e) => Err(Error::io(p.display(), e)),
    }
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
    let hash = settings_hash(home)?;
    Ok(load(home)?
        .into_iter()
        .filter(|p| p.state(now_ms, &hash) == State::Valid)
        .collect())
}

fn random_id() -> Result<String> {
    let mut buf = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .map_err(|e| Error::io("/dev/urandom", e))?;
    Ok(crate::assets::hex(&buf))
}

/// 新增提案 (綁定目前的 `settings.toml`)：同一個鍵的舊提案、過期與作廢的一併移除；超過上限時拒絕。
pub fn propose(home: &Home, key: &str, value: Option<String>, actor: &str, now_ms: i64) -> Result<Proposal> {
    if !KEYS.contains(&key) {
        return Err(Error::new(format!("{key} cannot be proposed")));
    }
    let hash = settings_hash(home)?;
    let mut list: Vec<Proposal> = load(home)?
        .into_iter()
        .filter(|p| p.key != key && p.state(now_ms, &hash) == State::Valid)
        .collect();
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

    #[test]
    fn expiry_and_settings_changes_void_proposals() {
        let (_t, h) = home();
        let p = propose(&h, "workspace", Some("/a".into()), "uran", 10_000).unwrap();
        let hash = settings_hash(&h).unwrap();
        assert_eq!(p.state(10_000 + TTL_MS - 1, &hash), State::Valid);
        assert_eq!(p.state(10_000 + TTL_MS, &hash), State::Expired);
        // 時鐘倒退也不接受
        assert_eq!(p.state(9_999, &hash), State::Expired);
        // settings.toml 改變：作廢
        crate::config::Config::default().save(&h).unwrap();
        let now_hash = settings_hash(&h).unwrap();
        assert_ne!(hash, now_hash);
        assert_eq!(p.state(10_001, &now_hash), State::Stale);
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

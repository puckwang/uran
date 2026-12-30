//! 秘密 (`~/.uran/secrets/`)：每項一個檔 (0600)，只能經 `uran secret set` 寫入 (值從 stdin 讀)，不能讀出。

use std::io::Read;
use std::path::PathBuf;

use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::vault;

/// 名稱與說明。
pub struct Spec {
    pub name: &'static str,
    pub about: &'static str,
}

/// 舊版直接交給 agent 的 GitHub PAT：不再使用、不能設定，只能移除。還存著時照樣遮蔽與比對
pub const OLD_GITHUB_PAT: &str = "github";

/// [`OLD_GITHUB_PAT`] 不能再設定
pub fn refuse_old(name: &str) -> Result<()> {
    if name == OLD_GITHUB_PAT {
        return Err(Error::new(
            "GitHub tokens are no longer given to the agent; connect a GitHub App instead (WebUI: Settings > GitHub, or docs/github/README.md)",
        ));
    }
    Ok(())
}

/// 要列出的項目：[`OLD_GITHUB_PAT`] 只在還存著時列出
pub fn listed(home: &Home) -> impl Iterator<Item = &'static Spec> {
    SPECS
        .iter()
        .filter(|s| s.name != OLD_GITHUB_PAT || is_set(home, s.name).unwrap_or(true))
}

pub const SPECS: &[Spec] = &[
    Spec {
        name: "anthropic-api-key",
        about: "ANTHROPIC_API_KEY for the agent",
    },
    Spec {
        name: "claude-oauth-token",
        about: "CLAUDE_CODE_OAUTH_TOKEN for the agent",
    },
    Spec {
        name: OLD_GITHUB_PAT,
        about: "no longer used: remove it with `uran secret unset github` and revoke it on GitHub",
    },
    Spec {
        name: "gitlab-bot-token",
        about: "GitLab bot token for oberon (api scope; read_repository is implied); never given to the agent",
    },
    Spec {
        name: crate::github::KEY_SECRET,
        about: "private key (.pem) of your GitHub App; stays on the host, which signs 10-minute tokens for oberon-github",
    },
    Spec {
        name: "db-password",
        about: "PostgreSQL superuser password (generated)",
    },
    Spec {
        name: "db-agent-password",
        about: "PostgreSQL agent password (generated)",
    },
    Spec {
        name: "db-replica-password",
        about: "PostgreSQL replication password (generated); shared with the computer that keeps the copy (uran db standby)",
    },
    Spec {
        name: "web-password",
        about: "WebUI login password hash (argon2id); set with `uran web passwd`",
    },
];

pub fn spec(name: &str) -> Result<&'static Spec> {
    SPECS
        .iter()
        .find(|s| s.name == name)
        .ok_or_else(|| Error::new(format!("unknown secret {name:?}; see `uran secret list`")))
}

/// `registry-<名稱>`：私有套件 registry 的憑證 (只交給 portia)；回傳上游名稱。
/// 名稱規則見 [`crate::registry::valid_name`] (不含路徑字元)；是否有這個上游由呼叫端檢查。
pub fn registry_upstream(name: &str) -> Option<&str> {
    name.strip_prefix(crate::registry::SECRET_PREFIX)
        .filter(|n| crate::registry::valid_name(n))
}

/// `ssh-<名稱>`：SSH 私鑰 (`uran ssh add` 寫入，只交給簽章容器)；回傳 key 的名稱
pub fn ssh_key(name: &str) -> Option<&str> {
    name.strip_prefix(crate::ssh::SECRET_PREFIX)
        .filter(|n| crate::ssh::valid_name(n))
}

/// `host-<名稱>`：連到遠端 uran 的 SSH 私鑰 (`uran host add` 產生，只有 core daemon 使用)；回傳主機的名稱
pub fn host_key(name: &str) -> Option<&str> {
    name.strip_prefix(crate::hosts::SECRET_PREFIX)
        .filter(|n| crate::ssh::valid_name(n))
}

/// `vault-<名稱>`：遠端 uran 的解鎖碼 (`uran encrypt on --host` 存入)；回傳主機的名稱
pub fn host_vault(name: &str) -> Option<&str> {
    name.strip_prefix(crate::hosts::VAULT_PREFIX)
        .filter(|n| crate::ssh::valid_name(n))
}

/// 給 agent 的 secret ([`crate::commands::env_secrets`]) 的檔名：`env-<Environment>.<環境變數>`。
/// Environment 的名稱不含 `.`，不同的 Environment 與名稱不會是同一個檔
pub fn env_file(env: &str, name: &str) -> String {
    format!("env-{env}.{name}")
}

/// [`env_file`] 的檔名 → (Environment, 環境變數)；名稱不合規則 (含路徑字元) 時為 `None`
pub fn env_secret(file: &str) -> Option<(&str, &str)> {
    file.strip_prefix("env-")?
        .split_once('.')
        .filter(|(env, name)| crate::agents::valid_name(env) && uran_web_proto::env_secrets::check_name(name).is_ok())
}

/// 秘密檔的路徑 (名稱必須是 [`SPECS`] 之一，或 `registry-<上游名稱>`、`ssh-<名稱>`、`host-<名稱>`、`vault-<名稱>`、`env-<Environment>.<環境變數>`)。
/// 舊版的 `github` 是每專案一個檔的目錄 (`secrets/github/<id>`)：不再使用，`unset` 時一併移除。
pub fn path(home: &Home, name: &str) -> Result<PathBuf> {
    let file = if registry_upstream(name).is_some()
        || ssh_key(name).is_some()
        || host_key(name).is_some()
        || host_vault(name).is_some()
        || env_secret(name).is_some()
    {
        name
    } else {
        spec(name)?.name
    };
    Ok(home.path(home::SECRETS).join(file))
}

/// 舊版留下的目錄 (不跟隨 symlink)；不是目錄時不動。
fn remove_legacy_dir(p: &std::path::Path) -> Result<()> {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_dir() => {
            std::fs::remove_dir_all(p).map_err(|e| Error::io(p.display(), e))?;
            eprintln!("[uran] removed the old per-project tokens in {}", p.display());
            Ok(())
        }
        _ => Ok(()),
    }
}

/// 短於這個長度 (bytes) 的秘密不遮蔽、不比對：太短的值會誤中一般文字
pub const MIN_SECRET_LEN: usize = 8;

/// 值太短而不會遮蔽與比對時的警告；私有 registry 的 `帳號:密碼` 看密碼的長度
fn short_warning(name: &str, value: &str) -> Option<String> {
    let secret = match value.split_once(':') {
        Some((_, password)) if registry_upstream(name).is_some() => password,
        _ => value,
    };
    (secret.len() < MIN_SECRET_LEN).then(|| {
        format!(
            "{name} is shorter than {MIN_SECRET_LEN} characters: it is not masked in the WebUI or records, and GitLab comments and pushes are not checked for it; use a longer one"
        )
    })
}

/// 值：一行可見 ASCII (去掉頭尾空白)，上限 4095 bytes (加上換行後符合 `read_secret` 的 4 KB 上限)。
pub fn validate(value: &str) -> Result<String> {
    let v = value.trim();
    if v.is_empty() || v.len() > 4095 || !v.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(Error::new(
            "secret must be a single line of visible ASCII (max 4095 bytes)",
        ));
    }
    Ok(v.to_string())
}

pub fn read_stdin() -> Result<String> {
    validate(&read_raw()?)
}

/// stdin 的原文 (最多 8 KB)
pub(crate) fn read_raw() -> Result<String> {
    let mut buf = String::new();
    std::io::stdin()
        .take(8192)
        .read_to_string(&mut buf)
        .map_err(|e| Error::io("stdin", e))?;
    Ok(buf)
}

pub fn set(home: &Home, name: &str, value: &str) -> Result<()> {
    let value = if name == crate::github::KEY_SECRET {
        validate(&crate::github::parse_key(value)?)?
    } else {
        validate(value)?
    };
    refuse_old(name)?;
    let p = path(home, name)?;
    home::write_atomic(
        &p,
        &vault::seal(home, &sealed_name(&p), format!("{value}\n").as_bytes())?,
    )?;
    if let Some(w) = short_warning(name, &value) {
        eprintln!("[uran] warning: {w}");
    }
    Ok(())
}

pub fn unset(home: &Home, name: &str) -> Result<()> {
    let p = path(home, name)?;
    remove_legacy_dir(&p)?;
    match std::fs::remove_file(&p) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io(p.display(), e)),
    }
}

/// 讀取 (只供組成容器環境變數)；不存在時為 `None`，權限或格式不對時報錯 (fail closed)。
pub fn get(home: &Home, name: &str) -> Result<Option<String>> {
    let p = path(home, name)?;
    match std::fs::symlink_metadata(&p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io(p.display(), e)),
        // 舊版的每專案目錄：視為未設定 (不採用其中任何一把)
        Ok(m) if m.file_type().is_dir() => {
            eprintln!(
                "[uran] {} holds old per-project tokens and is ignored; run `uran secret unset {name}`",
                p.display()
            );
            Ok(None)
        }
        Ok(_) => read_secret(home, &p).map(Some),
    }
}

/// 加密時綁定的名稱 ([`vault`])
fn sealed_name(p: &std::path::Path) -> String {
    let file = p.file_name().unwrap_or_default().to_string_lossy();
    format!("{}/{file}", home::SECRETS)
}

/// 秘密檔：一般檔案 (非 symlink)、擁有者為目前使用者、0600、4 KB 以內、單行可見 ASCII。
fn read_secret(home: &Home, p: &std::path::Path) -> Result<String> {
    home::check_private(p, false)?;
    let mut data = Vec::new();
    std::fs::File::open(p)
        .and_then(|f| f.take(4097 + vault::OVERHEAD as u64).read_to_end(&mut data))
        .map_err(|e| Error::io(p.display(), e))?;
    let text = String::from_utf8(vault::open(home, &sealed_name(p), data)?)
        .map_err(|_| Error::new(format!("{}: not text", p.display())))?;
    if text.len() > 4096 {
        return Err(Error::new(format!("{}: too large for a secret", p.display())));
    }
    validate(&text).map_err(|e| Error::new(format!("{}: {}", p.display(), e.0)))
}

pub fn is_set(home: &Home, name: &str) -> Result<bool> {
    Ok(std::fs::symlink_metadata(path(home, name)?).is_ok())
}

/// 不存在時產生 32 bytes 隨機值 (hex)；db 密碼用。
pub fn get_or_generate(home: &Home, name: &str) -> Result<String> {
    if let Some(v) = get(home, name)? {
        return Ok(v);
    }
    let mut buf = [0u8; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .map_err(|e| Error::io("/dev/urandom", e))?;
    let value = crate::assets::hex(&buf);
    set(home, name, &value)?;
    Ok(value)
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
    fn short_secrets_are_warned_about() {
        for (name, value, short) in [
            ("github", "1234567", true),
            ("github", "12345678", false),
            ("github", "a:1234567", false),
            ("registry-corp", "user:pass12", true),
            ("registry-corp", "u:password", false),
            ("registry-corp", "tok", true),
        ] {
            let w = short_warning(name, value);
            assert_eq!(w.is_some(), short, "{name} {value}");
            assert!(!w.is_some_and(|w| w.contains(value)), "the value is not shown");
        }
    }

    #[test]
    fn set_get_unset_round_trip() {
        let (_t, h) = home();
        assert_eq!(get(&h, "anthropic-api-key").unwrap(), None);
        set(&h, "anthropic-api-key", " sk-ant-api03-x \n").unwrap();
        assert_eq!(get(&h, "anthropic-api-key").unwrap().as_deref(), Some("sk-ant-api03-x"));
        assert!(is_set(&h, "anthropic-api-key").unwrap());
        unset(&h, "anthropic-api-key").unwrap();
        assert!(!is_set(&h, "anthropic-api-key").unwrap());
    }

    #[test]
    fn names_and_values_are_checked() {
        let (_t, h) = home();
        for bad in [
            "../x",
            "github/../../x",
            "unknown",
            "",
            "oberon-token",
            "job-anthropic-api-key",
            // registry-<名稱>：名稱不合規則 (路徑穿越、大小寫、保留字) 一律拒絕
            "registry-",
            "registry-../github",
            "registry-a/b",
            "registry-Nexus",
            "registry-public",
            // env-<Environment>.<環境變數>：兩段都要合規則
            "env-",
            "env-web",
            "env-web.",
            "env-.TOKEN",
            "env-web.path",
            "env-web.PATH",
            "env-web.A/../../github",
            "env-../x.TOKEN",
            "env-Web.TOKEN",
            "env-web.a.TOKEN",
            "registry-a.b",
            "Registry-nexus",
        ] {
            assert!(set(&h, bad, "v").is_err(), "{bad:?}");
        }
        set(&h, "registry-nexus-npm", "alice:pw").unwrap();
        assert_eq!(get(&h, "registry-nexus-npm").unwrap().as_deref(), Some("alice:pw"));
        assert_eq!(
            path(&h, "registry-nexus-npm").unwrap(),
            h.path(home::SECRETS).join("registry-nexus-npm")
        );
        for bad in ["", "a b", "a\nb", "a\0b", "é", &"a".repeat(4096)] {
            assert!(set(&h, "anthropic-api-key", bad).is_err(), "{bad:?}");
        }
        set(&h, "anthropic-api-key", "sk-x").unwrap();
        assert_eq!(get(&h, "anthropic-api-key").unwrap().as_deref(), Some("sk-x"));
    }

    #[cfg(unix)]
    #[test]
    fn tampered_secret_files_fail_closed() {
        use std::os::unix::fs::PermissionsExt;
        let (t, h) = home();
        let p = path(&h, "github").unwrap();
        std::fs::write(&p, "ghp_x\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(get(&h, "github").is_err(), "world-readable");
        std::fs::remove_file(&p).unwrap();
        let outside = t.path().join("outside");
        std::fs::write(&outside, "ghp_x\n").unwrap();
        std::os::unix::fs::symlink(&outside, &p).unwrap();
        assert!(get(&h, "github").is_err(), "symlink");
        std::fs::remove_file(&p).unwrap();
        std::fs::write(&p, "a\nb\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(get(&h, "github").is_err(), "multi-line");
    }

    #[test]
    fn legacy_per_project_directory_is_ignored_then_removed() {
        let (_t, h) = home();
        let dir = path(&h, "github").unwrap();
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("app-0123456789ab"), "ghp_old\n").unwrap();
        assert_eq!(get(&h, "github").unwrap(), None, "old tokens are not used");
        assert!(!is_set(&h, "github").unwrap() || dir.is_dir());
        unset(&h, "github").unwrap();
        assert!(!dir.exists());
    }

    /// 舊版的 PAT：不能設定，沒有時不列出；還存著時列出、讀得到 (供遮蔽)、可以移除
    #[test]
    fn the_old_github_pat_can_only_be_removed() {
        let (_t, h) = home();
        let shown = || listed(&h).any(|s| s.name == "github");
        assert!(set(&h, "github", "ghp_x").unwrap_err().0.contains("GitHub App"));
        assert!(!is_set(&h, "github").unwrap() && !shown());
        crate::home::write_atomic(&path(&h, "github").unwrap(), b"ghp_old_token\n").unwrap();
        assert!(set(&h, "github", "ghp_x").is_err());
        assert_eq!(get(&h, "github").unwrap().as_deref(), Some("ghp_old_token"));
        assert!(shown());
        unset(&h, "github").unwrap();
        assert!(!is_set(&h, "github").unwrap() && !shown());
    }

    #[cfg(unix)]
    #[test]
    fn legacy_cleanup_does_not_follow_symlinks() {
        let (t, h) = home();
        let outside = t.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep"), "keep").unwrap();
        std::os::unix::fs::symlink(&outside, path(&h, "github").unwrap()).unwrap();
        assert!(get(&h, "github").is_err(), "symlink fails closed");
        assert!(unset(&h, "github").is_ok());
        assert!(outside.join("keep").exists());
    }

    #[test]
    fn generated_passwords_are_stable() {
        let (_t, h) = home();
        let a = get_or_generate(&h, "db-password").unwrap();
        assert_eq!(a.len(), 64);
        assert_eq!(get_or_generate(&h, "db-password").unwrap(), a);
        assert_ne!(get_or_generate(&h, "db-agent-password").unwrap(), a);
    }
}

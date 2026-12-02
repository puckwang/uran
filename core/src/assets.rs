//! 內嵌在 binary 的資源 (compose、預設設定、agent Containerfile、衛星原始碼)，
//! 每次執行時寫到 `~/.uran/build`：安全基準檔一律以 binary 的版本為準，使用者改不到。
//! 使用者的增量 (白名單、套件) 存在 `settings.toml`，在這裡合成 `allowlist.txt` 與 `portia.toml`。

use std::path::Path;

use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::error::{Error, Result};
use crate::home;

/// (相對路徑, 內容, 是否可執行)
pub type Asset = (&'static str, &'static [u8], bool);

macro_rules! asset {
    ($path:literal) => {
        ($path, include_bytes!(concat!("../../runtime/", $path)) as &[u8], false)
    };
    ($path:literal, exec) => {
        ($path, include_bytes!(concat!("../../runtime/", $path)) as &[u8], true)
    };
}

/// 所有內嵌資源；`tests` 會比對 repo 中的檔案，避免漏列。
pub const ASSETS: &[Asset] = &[
    asset!("compose.yml"),
    asset!("compose.podman.yml"),
    asset!("agent/Containerfile"),
    asset!("agent/bin/claude", exec),
    asset!("agent/check-apt-packages.sh", exec),
    asset!("agent/check-versions.sh", exec),
    asset!("agent/install-claude-native.sh", exec),
    asset!("agent/entrypoint.sh", exec),
    asset!("agent/git-credential-env.sh", exec),
    asset!("agent/nuget.config"),
    asset!("config/hooks/.gitkeep"),
    asset!("config/empty.md"),
    asset!("config/empty/.gitkeep"),
    asset!("config/managed-mcp.json"),
    asset!("config/managed-settings.json"),
    asset!("db/init/10-agent.sh", exec),
    asset!("workspace/CLAUDE.md"),
];

// 衛星名稱 (`SATELLITES`) 與原始碼 (`SATELLITE_FILES`)：由 `build.rs` 依白名單產生
include!(concat!(env!("OUT_DIR"), "/satellites.rs"));

pub const SATELLITE_DIR: &str = "moons";

/// 預設白名單與 Portia 範本 (由設定合成，不直接寫出)。
const DEFAULT_ALLOWLIST: &str = include_str!("../../runtime/config/allowlist.txt");
const PORTIA_TEMPLATE: &str = include_str!("../../runtime/config/portia.toml");

pub const ALLOWLIST: &str = "config/allowlist.txt";
/// oberon 專用 egress 的白名單：只有 `gitlab.url` 的 host (未啟用時為空，全部拒絕)
pub const ALLOWLIST_OBERON: &str = "config/allowlist-oberon.txt";
pub const PORTIA: &str = "config/portia.toml";

/// 預設的 egress 白名單 (註解與空行以外的每一行)。
pub fn default_allowlist() -> Vec<String> {
    DEFAULT_ALLOWLIST
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

pub fn effective_allowlist(cfg: &Config) -> Vec<String> {
    cfg.network.clone().unwrap_or_else(default_allowlist)
}

pub fn render_allowlist(cfg: &Config) -> String {
    let mut out = String::from("# 由 uran 依 settings.toml 產生 (uran network)；請勿手動修改\n");
    for d in effective_allowlist(cfg) {
        out.push_str(&d);
        out.push('\n');
    }
    out
}

pub fn render_allowlist_oberon(cfg: &Config) -> String {
    let mut out = String::from("# 由 uran 依 gitlab.url 產生 (uran config set gitlab.url)；請勿手動修改\n");
    if cfg.gitlab.enabled
        && let Some(host) = crate::config::gitlab_host(&cfg.gitlab.url)
    {
        out.push_str(host);
        out.push('\n');
    }
    out
}

/// `learn_until`：學習模式的到期時間 (`uran package learn`)，寫入 `[learn] until_unix`。
pub fn render_portia(cfg: &Config, learn_until: Option<u64>) -> Result<String> {
    let mut table: toml::Table = PORTIA_TEMPLATE
        .parse()
        .map_err(|e| Error::new(format!("embedded portia.toml: {e}")))?;
    for (eco, list) in [
        ("npm", &cfg.package.npm),
        ("nuget", &cfg.package.nuget),
        ("pypi", &cfg.package.pypi),
    ] {
        let section = table
            .get_mut(eco)
            .and_then(toml::Value::as_table_mut)
            .ok_or_else(|| Error::new(format!("embedded portia.toml: no [{eco}]")))?;
        section.insert("mode".into(), toml::Value::String("enforce".into()));
        section.insert(
            "allow".into(),
            toml::Value::Array(list.iter().cloned().map(toml::Value::String).collect()),
        );
    }
    if let Some(until) = learn_until {
        let mut learn = toml::Table::new();
        let until = i64::try_from(until).map_err(|_| Error::new("learn: invalid time"))?;
        learn.insert("until_unix".into(), toml::Value::Integer(until));
        table.insert("learn".into(), toml::Value::Table(learn));
    }
    let body = toml::to_string(&table).map_err(|e| Error::new(format!("portia.toml: {e}")))?;
    Ok(format!(
        "# 由 uran 依 settings.toml 產生 (uran package)；請勿手動修改\n{body}"
    ))
}

/// 影響 image 內容的輸入 (衛星原始碼、agent、compose) 與 binary 版本的 hash：不同就重建 image。
pub fn image_inputs_hash() -> String {
    let mut h = Sha256::new();
    h.update(env!("CARGO_PKG_VERSION"));
    for (path, data, _) in ASSETS.iter().chain(SATELLITE_FILES) {
        if path.starts_with("agent/") || path.starts_with("compose") || path.starts_with("moons/") {
            h.update(path.as_bytes());
            h.update([0]);
            h.update(data);
            h.update([0]);
        }
    }
    hex(&h.finalize())
}

/// 全部內嵌資源 (含掛給 agent 的 managed-settings、規則) 與 binary 版本的 hash：專案容器沿用與否的依據。
pub fn all_assets_hash() -> String {
    let mut h = Sha256::new();
    h.update(env!("CARGO_PKG_VERSION"));
    for (path, data, _) in ASSETS.iter().chain(SATELLITE_FILES) {
        h.update(path.as_bytes());
        h.update([0]);
        h.update(data);
        h.update([0]);
    }
    hex(&h.finalize())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

/// 把內嵌資源與合成的設定寫到 `build`；compose 自動讀的 `.env` 與 override 檔一律移除。
pub fn write_build_dir(build: &Path, cfg: &Config, learn_until: Option<u64>) -> Result<()> {
    for (rel, data, exec) in ASSETS {
        write_file(build, rel, data, *exec)?;
    }
    // 衛星原始碼：逐檔覆寫 (其他 uran 指令可能正在建置，不先整個刪除)，再移除不在內嵌清單中的殘留檔案
    for (rel, data, exec) in SATELLITE_FILES {
        write_file(build, rel, data, *exec)?;
    }
    remove_stray(build, Path::new(SATELLITE_DIR))?;
    // 不再使用的目錄 (舊的衛星位置)：不可留下可被建置的過期原始碼
    // 舊版的使用者層級 Claude 設定 (現在在 `~/.uran/claude/`)
    for old in [
        ".build",
        "satellites",
        "config/claude-settings.json",
        "config/claude-user",
    ] {
        remove_tree(&build.join(old))?;
    }
    write_file(build, ALLOWLIST, render_allowlist(cfg).as_bytes(), false)?;
    write_file(build, ALLOWLIST_OBERON, render_allowlist_oberon(cfg).as_bytes(), false)?;
    write_file(build, PORTIA, render_portia(cfg, learn_until)?.as_bytes(), false)?;
    for stray in [
        ".env",
        "compose.override.yml",
        "compose.override.yaml",
        "docker-compose.override.yml",
        "docker-compose.override.yaml",
    ] {
        let p = build.join(stray);
        if std::fs::symlink_metadata(&p).is_ok() {
            std::fs::remove_file(&p).map_err(|e| Error::io(p.display(), e))?;
        }
    }
    Ok(())
}

/// 移除 `build/rel` 底下不屬於 [`SATELLITE_FILES`] 的檔案與 symlink (不跟隨 symlink)。
fn remove_stray(build: &Path, rel: &Path) -> Result<()> {
    let dir = build.join(rel);
    for entry in std::fs::read_dir(&dir).map_err(|e| Error::io(dir.display(), e))? {
        let entry = entry.map_err(|e| Error::io(dir.display(), e))?;
        let rel = rel.join(entry.file_name());
        let path = build.join(&rel);
        let ty = entry.file_type().map_err(|e| Error::io(path.display(), e))?;
        if ty.is_dir() {
            remove_stray(build, &rel)?;
        } else if !SATELLITE_FILES.iter().any(|(r, _, _)| Path::new(r) == rel) {
            std::fs::remove_file(&path).map_err(|e| Error::io(path.display(), e))?;
        }
    }
    Ok(())
}

/// 移除目錄 (不存在時略過)；symlink 只移除連結本身，不碰連結目標。
pub fn remove_tree(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io(path.display(), e)),
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path).map_err(|e| Error::io(path.display(), e)),
        Ok(_) => std::fs::remove_file(path).map_err(|e| Error::io(path.display(), e)),
    }
}

/// 檔案寫成 0644 (可執行檔 0755)：服務容器以其他 uid 讀取唯讀掛載的設定。
/// 上層的 `build/` 是 0700，主機上的其他使用者進不來。
pub fn write_file(build: &Path, rel: &str, data: &[u8], exec: bool) -> Result<()> {
    let path = build.join(rel);
    if let Some(parent) = Path::new(rel).parent().filter(|p| !p.as_os_str().is_empty()) {
        home::create_dirs_nofollow(build, parent)?;
    }
    // 內容相同時不改寫：避免 inode 改變 (容器的單檔 bind mount 會看不到新檔)
    if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file())
        && std::fs::read(&path).is_ok_and(|old| old == data)
    {
        return set_mode(&path, exec);
    }
    home::write_atomic(&path, data)?;
    set_mode(&path, exec)
}

#[cfg(unix)]
fn set_mode(path: &Path, exec: bool) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = if exec { 0o755 } else { 0o644 };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).map_err(|e| Error::io(path.display(), e))
}

#[cfg(not(unix))]
fn set_mode(_: &Path, _: bool) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// repo 中應內嵌的檔案都要列在 ASSETS (合成的兩個除外)。
    #[test]
    fn oberon_allowlist_has_only_the_gitlab_host() {
        let mut cfg = Config::default();
        let entries = |c: &Config| -> Vec<String> {
            render_allowlist_oberon(c)
                .lines()
                .filter(|l| !l.starts_with('#'))
                .map(str::to_string)
                .collect()
        };
        assert!(entries(&cfg).is_empty(), "disabled: deny everything");
        cfg.gitlab.url = "https://gitlab.example.com:8443".into();
        assert!(entries(&cfg).is_empty(), "configured but not enabled");
        cfg.gitlab.enabled = true;
        assert_eq!(entries(&cfg), ["gitlab.example.com"]);
        // agent 的白名單不受影響
        assert!(!render_allowlist(&cfg).contains("gitlab.example.com"));
    }

    #[test]
    fn every_repo_asset_is_embedded() {
        let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../runtime"));
        let mut want = vec![
            "compose.yml".to_string(),
            "compose.podman.yml".into(),
            "workspace/CLAUDE.md".into(),
        ];
        fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(root, &p, out);
                } else {
                    out.push(p.strip_prefix(root).unwrap().to_string_lossy().into_owned());
                }
            }
        }
        for d in ["agent", "config", "db"] {
            walk(root, &root.join(d), &mut want);
        }
        want.retain(|p| p != ALLOWLIST && p != PORTIA && p != ALLOWLIST_OBERON);
        want.sort();
        let mut have: Vec<String> = ASSETS.iter().map(|a| a.0.to_string()).collect();
        have.sort();
        assert_eq!(have, want);
    }

    #[test]
    fn allowlist_defaults_and_overrides() {
        let mut cfg = Config::default();
        assert_eq!(effective_allowlist(&cfg), ["api.anthropic.com", "platform.claude.com"]);
        cfg.network = Some(vec!["example.com".into()]);
        assert!(render_allowlist(&cfg).ends_with("\nexample.com\n"));
        cfg.network = Some(vec![]);
        assert_eq!(
            render_allowlist(&cfg).lines().filter(|l| !l.starts_with('#')).count(),
            0
        );
    }

    #[test]
    fn portia_is_enforced_with_configured_packages() {
        let mut cfg = Config::default();
        cfg.package.npm = vec!["react".into(), "@types/*".into()];
        let text = render_portia(&cfg, None).unwrap();
        let t: toml::Table = text.parse().unwrap();
        assert_eq!(t["npm"]["mode"].as_str(), Some("enforce"));
        assert_eq!(t["npm"]["allow"].as_array().unwrap().len(), 2);
        assert_eq!(t["pypi"]["allow"].as_array().unwrap().len(), 0);
        assert_eq!(t["server"]["trust_forwarded"].as_bool(), Some(false));
        assert!(t.get("learn").is_none());
        let t: toml::Table = render_portia(&cfg, Some(1_800_000_000)).unwrap().parse().unwrap();
        assert_eq!(t["learn"]["until_unix"].as_integer(), Some(1_800_000_000));
        assert_eq!(t["npm"]["mode"].as_str(), Some("enforce"));
        assert!(render_portia(&cfg, Some(u64::MAX)).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn satellite_sources_are_whitelisted() {
        let paths: Vec<&str> = SATELLITE_FILES.iter().map(|(p, _, _)| *p).collect();
        for sat in SATELLITES {
            assert!(paths.contains(&format!("moons/{sat}/Containerfile").as_str()), "{sat}");
        }
        for sat in ["portia", "prospero"] {
            for f in ["Cargo.toml", "Cargo.lock", "src/main.rs"] {
                let p = format!("moons/{sat}/{f}");
                assert!(paths.contains(&p.as_str()), "{p}");
            }
        }
        assert!(paths.contains(&"moons/ariel/config/squid.conf"));
        // docs、tests、本機檔案不內嵌
        for p in &paths {
            let rest = p.splitn(3, '/').nth(2).unwrap();
            assert!(
                [
                    "Containerfile",
                    ".containerignore",
                    "Containerfile.dockerignore",
                    "Cargo.toml",
                    "Cargo.lock"
                ]
                .contains(&rest)
                    || rest.starts_with("src/")
                    || rest.starts_with("config/")
                    || titania_extra(p),
                "{p}"
            );
            assert!(!p.contains("/target/") && !p.ends_with(".env"), "{p}");
            // 前端的相依套件、建置產物、測試與本機設定不內嵌
            for bad in [
                "/node_modules/",
                "/dist/",
                "/e2e/",
                "/tests/",
                "/test-results/",
                ".test.ts",
            ] {
                assert!(!p.contains(bad), "{p}");
            }
            // dotfile 只允許 .containerignore；秘密目錄不內嵌
            for part in p.split('/') {
                assert!(!part.starts_with('.') || part == ".containerignore", "{p}");
                assert_ne!(part, "secrets", "{p}");
            }
        }
    }

    /// titania 另外內嵌的檔案：共用驗證 crate 與前端原始碼 (只限 titania)
    fn titania_extra(p: &str) -> bool {
        let Some(rest) = p.strip_prefix("moons/titania/") else {
            return false;
        };
        [
            "proto/Cargo.toml",
            "web/package.json",
            "web/package-lock.json",
            "web/index.html",
            "web/vite.config.ts",
            "web/tsconfig.json",
        ]
        .contains(&rest)
            || ["proto/src/", "web/src/", "web/public/"]
                .iter()
                .any(|d| rest.starts_with(d))
    }

    #[test]
    fn titania_embeds_its_proto_and_web_sources() {
        let paths: Vec<&str> = SATELLITE_FILES.iter().map(|(p, _, _)| *p).collect();
        for f in [
            "moons/titania/proto/Cargo.toml",
            "moons/titania/proto/src/lib.rs",
            "moons/titania/web/package-lock.json",
            "moons/titania/web/index.html",
            "moons/titania/web/src/main.tsx",
        ] {
            assert!(paths.contains(&f), "{f}");
        }
        // 其他衛星不能借用 titania 的額外目錄 (例如 moons/portia/web/)
        assert!(
            paths
                .iter()
                .all(|p| !titania_extra(p) || p.starts_with("moons/titania/"))
        );
        assert!(
            !paths
                .iter()
                .any(|p| p.contains("/web/") && !p.starts_with("moons/titania/"))
        );
    }

    /// build.rs 的路徑解析：內嵌的內容與 repo 的 `moons/` 完全相同，且都在 `moons/<衛星>/` 之下
    #[test]
    fn embedded_satellites_match_the_repo() {
        let repo = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/.."));
        assert!(!SATELLITE_FILES.is_empty());
        for (rel, data, _) in SATELLITE_FILES {
            let mut parts = rel.split('/');
            assert_eq!(parts.next(), Some(SATELLITE_DIR), "{rel}");
            assert!(SATELLITES.contains(&parts.next().unwrap()), "{rel}");
            assert!(!rel.split('/').any(|p| p == ".." || p.is_empty()), "{rel}");
            assert_eq!(std::fs::read(repo.join(rel)).unwrap(), *data, "{rel}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn satellite_build_context_has_no_stray_files() {
        let tmp = tempfile::tempdir().unwrap();
        let build = tmp.path();
        write_build_dir(build, &Config::default(), None).unwrap();
        let main = build.join("moons/portia/src/main.rs");
        assert!(main.is_file());
        // 殘留的檔案、symlink (含指向外部的目錄) 與舊版的 .build 都會被移除，連結目標不受影響
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep"), "keep").unwrap();
        std::fs::write(build.join("moons/portia/src/evil.rs"), "x").unwrap();
        std::fs::create_dir_all(build.join("moons/portia/old")).unwrap();
        std::fs::write(build.join("moons/portia/old/x"), "x").unwrap();
        std::os::unix::fs::symlink(&outside, build.join("moons/portia/link")).unwrap();
        std::fs::create_dir_all(build.join(".build/portia")).unwrap();
        std::fs::create_dir_all(build.join("satellites/oberon/src")).unwrap();
        std::fs::write(main, "tampered").unwrap();
        write_build_dir(build, &Config::default(), None).unwrap();
        assert!(!build.join("moons/portia/src/evil.rs").exists());
        assert!(!build.join("moons/portia/old/x").exists());
        assert!(std::fs::symlink_metadata(build.join("moons/portia/link")).is_err());
        assert!(!build.join(".build").exists());
        assert!(!build.join("satellites").exists());
        assert_eq!(std::fs::read_to_string(outside.join("keep")).unwrap(), "keep");
        assert_ne!(
            std::fs::read(build.join("moons/portia/src/main.rs")).unwrap(),
            b"tampered"
        );
    }

    #[test]
    fn build_dir_is_written_and_stray_env_removed() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let build = tmp.path();
        std::fs::write(build.join(".env"), "POSTGRES_IMAGE=evil").unwrap();
        // compose 會自動讀的 override 檔 (四種檔名) 都要移除
        let overrides = [
            "compose.override.yml",
            "compose.override.yaml",
            "docker-compose.override.yml",
            "docker-compose.override.yaml",
        ];
        for f in overrides {
            std::fs::write(build.join(f), "services: {}").unwrap();
        }
        write_build_dir(build, &Config::default(), None).unwrap();
        assert!(!build.join(".env").exists());
        for f in overrides {
            assert!(!build.join(f).exists(), "{f}");
        }
        let mode = |p: &str| std::fs::metadata(build.join(p)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode("agent/entrypoint.sh"), 0o755);
        assert_eq!(mode("config/managed-settings.json"), 0o644);
        // 被改過的安全基準檔會被 binary 的版本蓋回
        std::fs::write(build.join("config/managed-settings.json"), "{}").unwrap();
        write_build_dir(build, &Config::default(), None).unwrap();
        assert_ne!(
            std::fs::read(build.join("config/managed-settings.json")).unwrap(),
            b"{}"
        );
    }
}

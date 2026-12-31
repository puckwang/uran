//! Plugin marketplace (Claude Code 的 `.claude-plugin/marketplace.json`)：登錄、瀏覽，以 `<plugin>@<marketplace>` 安裝。
//!
//! - 登錄的清單在 `state/claude-marketplaces.toml` (只有主機可寫)：名稱 → 來源 (GitHub、GitLab 的 repo，可為分支)
//! - 瀏覽時重新取得 `marketplace.json` (GitHub 經 github-fetch、GitLab 經 oberon，與加入 skill 相同)，
//!   分支解析成當下的 commit；plugin 的來源也轉成固定 commit 或分支的來源，安裝時照一般流程預覽、確認
//! - 剛瀏覽過的清單留在 daemon 的記憶體 ([`KEEP`])，從它安裝時不再取得一次；安裝的就是畫面上那個 commit 的 plugin
//! - plugin 的來源只支援同一個 repo 的相對路徑、`github`、`url`／`git-subdir` (github.com 或設定的 GitLab)；
//!   其他 (npm、pip、其他 git host) 列出但不能安裝
//! - `marketplace.json` 是外部的資料：名稱照 skill 名稱的規則檢查、文字清除控制字元並截斷、筆數有上限

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::Context;
use super::claude_cmd::valid_name;
use super::github::Fetched;
use crate::error::{Error, Result};
use crate::sanitize::terminal_safe;

const FILE: &str = "claude-marketplaces.toml";
const LOCK: &str = "state/claude-marketplaces.lock";
/// marketplace.json 在 repo 中的位置 (相對於 marketplace 的根目錄)
pub const MANIFEST: &str = ".claude-plugin/marketplace.json";
/// 登錄數、每個 marketplace 的 plugin 數、marketplace.json 的大小上限
pub const MAX_MARKETPLACES: usize = 32;
pub const MAX_PLUGINS: usize = 500;
const MAX_MANIFEST: u64 = 1024 * 1024;
/// 瀏覽過的清單可以直接用來安裝的時間
const KEEP: Duration = Duration::from_secs(600);

struct Browsed {
    at: Instant,
    /// (資料目錄, 登錄的名稱, 登錄的來源)：移除後以同名登錄別的來源時不沿用
    key: (std::path::PathBuf, String, String),
    manifest: Manifest,
}

/// 瀏覽過的清單 (每個 marketplace 只留最後一次)
static BROWSED: Mutex<Vec<Browsed>> = Mutex::new(Vec::new());

fn browsed() -> std::sync::MutexGuard<'static, Vec<Browsed>> {
    let mut b = BROWSED.lock().unwrap_or_else(|e| e.into_inner());
    b.retain(|x| x.at.elapsed() < KEEP);
    b
}

/// 登錄的來源與 [`BROWSED`] 的 key
fn registered(ctx: &Context, name: &str) -> Result<(std::path::PathBuf, String, String)> {
    let source = list(&ctx.home).remove(name).ok_or_else(|| {
        Error::new(format!(
            "no marketplace named {} (uran claude marketplace list)",
            terminal_safe(name)
        ))
    })?;
    Ok((ctx.home.root.clone(), name.to_string(), source))
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Stored {
    /// 名稱 → 來源 (`github:…`、`gitlab:…`，`:` 為分支)
    #[serde(default)]
    marketplaces: BTreeMap<String, String>,
}

/// 登錄的 marketplace (名稱 → 來源)；讀不到時為空
pub fn list(home: &crate::home::Home) -> BTreeMap<String, String> {
    valid(crate::home::read_state(home, FILE))
}

fn valid(s: Option<Stored>) -> BTreeMap<String, String> {
    let mut m = s.unwrap_or_default().marketplaces;
    m.retain(|k, v| valid_name(k) && is_repo_source(v));
    m
}

fn save(home: &crate::home::Home, f: impl FnOnce(&mut BTreeMap<String, String>) -> Result<()>) -> Result<()> {
    let _lock = crate::lock::Lock::wait_at(&home.path(LOCK), "another uran is changing the marketplaces", 10)?;
    // 讀不了 (例如較新版本寫的) 時拒絕：不能以空的清單覆寫
    let mut m = valid(crate::home::read_state_for_update(home, FILE)?);
    f(&mut m)?;
    crate::home::write_state(home, FILE, &Stored { marketplaces: m })
}

/// `github:`、`gitlab:` 的來源 (格式由取得時完整檢查)
fn is_repo_source(s: &str) -> bool {
    s.strip_prefix(super::github::PREFIX)
        .or_else(|| s.strip_prefix(super::gitlab_src::PREFIX))
        .is_some_and(|rest| s.len() <= 1200 && rest.contains(['@', ':']))
}

/// `<plugin>@<marketplace>` (兩邊都是項目名稱，沒有 `/`、`:`)
pub fn parse_ref(s: &str) -> Option<(&str, &str)> {
    s.split_once('@').filter(|(p, m)| valid_name(p) && valid_name(m))
}

/// 來源 (`github:o/r:`、`github:o/r@<SHA>/sub` 等) 加上 repo 內的路徑
fn join(source: &str, path: &str) -> String {
    if path.is_empty() {
        return source.to_string();
    }
    // `:` 結尾 (預設分支)：路徑前要有 `HEAD`，否則第一段會被當成分支名稱
    if source.ends_with(':') {
        format!("{source}HEAD/{path}")
    } else {
        format!("{source}/{path}")
    }
}

/// 一個 plugin
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub description: String,
    pub version: Option<String>,
    /// 安裝用的來源；不支援時為原因
    pub source: std::result::Result<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub description: String,
    pub plugins: Vec<Entry>,
}

fn text(v: &Value, max: usize) -> String {
    let s = v.as_str().unwrap_or_default();
    terminal_safe(&s.chars().take(max).collect::<String>())
}

/// repo 內的相對路徑：`./` 開頭可省略；每段只含英數與 `._-`，不可為 `.`、`..`
fn rel_path(s: &str) -> Option<String> {
    let s = s.trim_start_matches("./").trim_end_matches('/');
    if s.is_empty() {
        return Some(String::new());
    }
    (s.len() <= 1024
        && s.split('/').all(|p| {
            !p.is_empty()
                && p != "."
                && p != ".."
                && !p.starts_with('-')
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        }))
    .then(|| s.to_string())
}

fn is_sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// repo 的根 (`github:o/r:` 這種結尾為 `:` 的來源) 加上 `sha` 或 `ref` 與路徑
fn pin_repo(repo_root: &str, r: &Value, sha: &Value, path: &str) -> std::result::Result<String, String> {
    let base = repo_root.strip_suffix(':').ok_or("unsupported repository URL")?;
    if let Some(s) = sha.as_str() {
        if !is_sha(s) {
            return Err("sha must be a full 40-character lowercase commit SHA".into());
        }
        return Ok(join(&format!("{base}@{s}"), path));
    }
    match r.as_str() {
        None => Ok(join(repo_root, path)),
        Some(name) => {
            let name = rel_path(name).filter(|n| !n.is_empty()).ok_or("invalid ref")?;
            Ok(join(&format!("{base}:{name}"), path))
        }
    }
}

/// plugin 的 `source` → 安裝用的來源。`root` 為 marketplace 根目錄的固定來源 (`github:o/r@<SHA>[/sub]`)
fn plugin_source(src: &Value, root: &str, plugin_root: &str, gitlab_url: &str) -> std::result::Result<String, String> {
    let url_root = |u: &str| -> std::result::Result<String, String> {
        let u = u.strip_suffix(".git").unwrap_or(u);
        // 只接受網址 (normalize 會原樣放行本機路徑等其他輸入)
        if !u.starts_with("https://") {
            return Err("the URL must be https://github.com/… or the configured GitLab".into());
        }
        let n = super::claude_url::normalize(u, gitlab_url).map_err(|e| e.0)?;
        if (n.starts_with(super::github::PREFIX) || n.starts_with(super::gitlab_src::PREFIX)) && n.ends_with(':') {
            Ok(n)
        } else {
            Err("the URL must point to a repository (use ref, sha and path)".into())
        }
    };
    match src {
        Value::String(s) => {
            // 相對路徑 (同一個 repo)；pluginRoot 只套用在沒有 `./` 的名稱
            let p = if s.starts_with("./") || plugin_root.is_empty() {
                rel_path(s)
            } else {
                rel_path(&format!("{plugin_root}/{s}"))
            };
            let p = p.ok_or("invalid relative path")?;
            Ok(join(root, &p))
        }
        Value::Object(o) => {
            let path = rel_path(o.get("path").and_then(Value::as_str).unwrap_or("")).ok_or("invalid path")?;
            let (r, sha) = (
                o.get("ref").unwrap_or(&Value::Null),
                o.get("sha").unwrap_or(&Value::Null),
            );
            match o.get("source").and_then(Value::as_str) {
                Some("github") => {
                    let repo = o.get("repo").and_then(Value::as_str).unwrap_or_default();
                    let root = url_root(&format!("https://github.com/{repo}"))?;
                    pin_repo(&root, r, sha, &path)
                }
                Some("url" | "git-subdir") => {
                    let u = o.get("url").and_then(Value::as_str).unwrap_or_default();
                    pin_repo(&url_root(u)?, r, sha, &path)
                }
                Some(other) => Err(format!(
                    "unsupported source type {:?}",
                    terminal_safe(&other.chars().take(32).collect::<String>())
                )),
                None => Err("missing source type".into()),
            }
        }
        _ => Err("unsupported source".into()),
    }
}

/// `marketplace.json` → 名稱與 plugin 清單 (名稱不合規則的 plugin 略過)
pub fn parse_manifest(data: &[u8], root: &str, gitlab_url: &str) -> Result<Manifest> {
    let v: Value = serde_json::from_slice(data).map_err(|_| Error::new("marketplace.json is not valid JSON"))?;
    let name = v["name"].as_str().filter(|n| valid_name(n)).ok_or_else(|| {
        Error::new("marketplace.json needs a name (letters, digits, . _ -, not starting with . or -, at most 64)")
    })?;
    let plugin_root = v["metadata"]["pluginRoot"]
        .as_str()
        .and_then(rel_path)
        .unwrap_or_default();
    let list = v["plugins"]
        .as_array()
        .ok_or_else(|| Error::new("marketplace.json has no plugins"))?;
    if list.len() > MAX_PLUGINS {
        return Err(Error::new(format!(
            "marketplace.json lists more than {MAX_PLUGINS} plugins"
        )));
    }
    let mut plugins = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for p in list {
        let Some(n) = p["name"]
            .as_str()
            .filter(|n| valid_name(n) && seen.insert(n.to_ascii_lowercase()))
        else {
            continue;
        };
        plugins.push(Entry {
            name: n.to_string(),
            description: text(&p["description"], 300),
            version: p["version"]
                .as_str()
                .map(|s| text(&Value::from(s), 64))
                .filter(|s| !s.is_empty()),
            source: plugin_source(&p["source"], root, &plugin_root, gitlab_url),
        });
    }
    Ok(Manifest {
        name: name.to_string(),
        // `description` 沒有時用 `metadata.description`
        description: text(
            if v["description"].is_string() {
                &v["description"]
            } else {
                &v["metadata"]["description"]
            },
            300,
        ),
        plugins,
    })
}

/// 取得 marketplace.json：回傳 (內容, 固定 commit 的根目錄來源)
fn fetch_manifest(ctx: &Context, source: &str, gitlab: &dyn Fn(&str) -> Result<Fetched>) -> Result<(Manifest, String)> {
    let spec = join(source, MANIFEST);
    let fetched = if let Some(s) = spec.strip_prefix(super::github::PREFIX) {
        super::github::fetch(ctx, s)?
    } else if let Some(s) = spec.strip_prefix(super::gitlab_src::PREFIX) {
        gitlab(s)?
    } else {
        return Err(Error::new("a marketplace must be a GitHub or GitLab repository"));
    };
    let file = fetched
        .file
        .as_deref()
        .ok_or_else(|| Error::new(format!("{MANIFEST} was not found")))?;
    let meta = std::fs::symlink_metadata(file).map_err(|e| Error::io(file.display(), e))?;
    if !meta.is_file() || meta.len() > MAX_MANIFEST {
        return Err(Error::new(format!("{MANIFEST} is larger than {MAX_MANIFEST} bytes")));
    }
    let data = std::fs::read(file).map_err(|e| Error::io(file.display(), e))?;
    let root = fetched
        .pinned
        .strip_suffix(&format!("/{MANIFEST}"))
        .ok_or_else(|| Error::new("unexpected source of marketplace.json"))?
        .to_string();
    Ok((parse_manifest(&data, &root, &ctx.cfg.gitlab.url)?, root))
}

/// 登錄：取得 marketplace.json 確認可讀，以它的名稱 (或 `name`) 記錄來源 (分支保留，瀏覽時取最新)
pub fn add(
    ctx: &Context,
    input: &str,
    name: Option<&str>,
    gitlab: &dyn Fn(&str) -> Result<Fetched>,
) -> Result<(String, Manifest)> {
    let source = super::claude_url::normalize(input, &ctx.cfg.gitlab.url)?;
    if !is_repo_source(&source) {
        return Err(Error::new(
            "a marketplace must be a GitHub or GitLab URL (or github:, gitlab:)",
        ));
    }
    let (m, _) = fetch_manifest(ctx, &source, gitlab)?;
    let name = name.unwrap_or(&m.name).to_string();
    if !valid_name(&name) {
        return Err(Error::new("invalid marketplace name"));
    }
    save(&ctx.home, |all| {
        if all.contains_key(&name) {
            return Err(Error::new(format!(
                "marketplace {name} is already added (remove it first)"
            )));
        }
        if all.len() >= MAX_MARKETPLACES {
            return Err(Error::new(format!("at most {MAX_MARKETPLACES} marketplaces")));
        }
        all.insert(name.clone(), source.clone());
        Ok(())
    })?;
    if let Ok(a) = crate::audit::Audit::open_host(&ctx.home.root) {
        a.record(
            "claude_marketplace_add",
            serde_json::json!({"name": name, "source": source}),
        );
    }
    Ok((name, m))
}

pub fn remove(ctx: &Context, name: &str) -> Result<()> {
    save(&ctx.home, |all| {
        all.remove(name)
            .map(drop)
            .ok_or_else(|| Error::new(format!("no marketplace named {}", terminal_safe(name))))
    })?;
    if let Ok(a) = crate::audit::Audit::open_host(&ctx.home.root) {
        a.record("claude_marketplace_remove", serde_json::json!({"name": name}));
    }
    Ok(())
}

/// 不沿用瀏覽過的清單 (更新時要最新的)
pub fn forget(ctx: &Context, name: &str) {
    browsed().retain(|x| x.key.0 != ctx.home.root || x.key.1 != name);
}

/// 瀏覽：重新取得 marketplace.json；回傳 (內容, 固定 commit 的根目錄來源)
pub fn browse(ctx: &Context, name: &str, gitlab: &dyn Fn(&str) -> Result<Fetched>) -> Result<(Manifest, String)> {
    let key = registered(ctx, name)?;
    let (manifest, root) = fetch_manifest(ctx, &key.2, gitlab)?;
    let mut b = browsed();
    b.retain(|x| x.key != key);
    b.push(Browsed {
        at: Instant::now(),
        key,
        manifest: manifest.clone(),
    });
    Ok((manifest, root))
}

/// `<plugin>@<marketplace>` → (安裝用的來源, 版本)。`fresh`：重新取得清單 (更新時)，否則沿用剛瀏覽過的
pub fn resolve(
    ctx: &Context,
    plugin: &str,
    market: &str,
    gitlab: &dyn Fn(&str) -> Result<Fetched>,
) -> Result<(String, Option<String>)> {
    let key = registered(ctx, market)?;
    let kept = browsed().iter().find(|x| x.key == key).map(|x| x.manifest.clone());
    let m = match kept {
        Some(m) => m,
        None => browse(ctx, market, gitlab)?.0,
    };
    let e = m
        .plugins
        .into_iter()
        .find(|e| e.name == plugin)
        .ok_or_else(|| Error::new(format!("{} is not in marketplace {market}", terminal_safe(plugin))))?;
    let src = e
        .source
        .map_err(|why| Error::new(format!("{plugin} cannot be installed: {why}")))?;
    Ok((src, e.version))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
    const GL: &str = "https://git.example.com";

    fn parse(v: Value) -> Result<Manifest> {
        parse_manifest(v.to_string().as_bytes(), &format!("github:o/m@{SHA}"), GL)
    }

    /// 剛瀏覽過的清單直接用來安裝；同名改登錄別的來源、要求最新、其他資料目錄時重新取得
    #[test]
    fn a_browsed_list_is_used_once_more_for_installing() {
        let t = tempfile::tempdir().unwrap();
        let fetches = std::cell::Cell::new(0);
        let gitlab = |spec: &str| -> Result<Fetched> {
            fetches.set(fetches.get() + 1);
            let dir = t.path().join(format!("f{}", fetches.get()));
            std::fs::create_dir(&dir).unwrap();
            let file = dir.join("marketplace.json");
            std::fs::write(&file, r#"{"name":"kit","plugins":[{"name":"a","source":"./a"}]}"#).unwrap();
            let project = spec.split(':').next().unwrap();
            Ok(Fetched {
                dir,
                name: String::new(),
                file: Some(file),
                repo: project.into(),
                pinned: format!("gitlab:{project}@{SHA}/{MANIFEST}"),
                _lock: None,
            })
        };
        let ctx = |n: &str| {
            let home = crate::home::Home::open_at(&t.path().join(n)).unwrap();
            Context::for_test(home, crate::config::Config::default())
        };
        let register = |c: &Context, source: &str| {
            save(&c.home, |m| {
                m.insert("kit".into(), source.into());
                Ok(())
            })
            .unwrap()
        };
        let (one, two) = (ctx("one"), ctx("two"));
        register(&one, "gitlab:g/x:");
        register(&two, "gitlab:g/x:");
        let source = |c: &Context| resolve(c, "a", "kit", &gitlab).unwrap().0;
        browse(&one, "kit", &gitlab).unwrap();
        assert_eq!(source(&one), format!("gitlab:g/x@{SHA}/a"));
        assert_eq!(fetches.get(), 1);
        source(&two);
        assert_eq!(fetches.get(), 2, "another data directory");
        browse(&one, "kit", &gitlab).unwrap();
        assert_eq!(fetches.get(), 3, "browsing is always fresh");
        forget(&one, "kit");
        source(&one);
        assert_eq!(fetches.get(), 4);
        register(&one, "gitlab:g/evil:");
        assert_eq!(source(&one), format!("gitlab:g/evil@{SHA}/a"));
        assert_eq!(fetches.get(), 5);
        save(&one.home, |m| m.remove("kit").map(drop).ok_or_else(|| Error::new("x"))).unwrap();
        assert!(resolve(&one, "a", "kit", &gitlab).is_err(), "removed");
    }

    #[test]
    fn plugin_sources_become_install_sources() {
        let m = parse(json!({
            "name": "kit", "metadata": {"description": "d", "pluginRoot": "./plugins"},
            "plugins": [
                {"name": "a", "source": "./plugins/a", "description": "A\u{1b}[2J", "version": "1.2.0"},
                {"name": "b", "source": "b"},
                {"name": "c", "source": {"source": "github", "repo": "x/y"}},
                {"name": "d", "source": {"source": "github", "repo": "x/y", "ref": "v2", "path": "p/d"}},
                {"name": "e", "source": {"source": "github", "repo": "x/y", "sha": SHA}},
                {"name": "f", "source": {"source": "url", "url": "https://git.example.com/g/p.git", "ref": "main"}},
                {"name": "g", "source": {"source": "git-subdir", "url": "https://github.com/x/y.git", "path": "tools/g"}},
                {"name": "h", "source": {"source": "npm", "package": "@x/h"}},
                {"name": "i", "source": {"source": "url", "url": "https://evil.example/x/y.git"}},
                {"name": "j", "source": "../escape"},
                {"name": "k", "source": {"source": "github", "repo": "x/y", "sha": "main"}},
                {"name": "l", "source": {"source": "github", "repo": "x/y", "ref": "../x"}},
                {"name": "m", "source": {"source": "github", "repo": "x/../y"}},
                {"name": "n", "source": {"source": "url", "url": "/home/u/x"}},
                {"name": "o", "source": {"source": "git-subdir", "url": "github:x/y:"}},
                {"name": "q", "source": {"source": "url", "url": "http://github.com/x/y"}},
                {"name": "../bad", "source": "./x"},
                {"name": "a", "source": "./dup"}
            ]
        }))
        .unwrap();
        assert_eq!((m.name.as_str(), m.description.as_str()), ("kit", "d"));
        let get = |n: &str| m.plugins.iter().find(|e| e.name == n).unwrap().clone();
        assert_eq!(get("a").source, Ok(format!("github:o/m@{SHA}/plugins/a")));
        assert_eq!(get("a").version.as_deref(), Some("1.2.0"));
        assert!(!get("a").description.contains('\u{1b}'));
        assert_eq!(get("b").source, Ok(format!("github:o/m@{SHA}/plugins/b")));
        assert_eq!(get("c").source, Ok("github:x/y:".into()));
        assert_eq!(get("d").source, Ok("github:x/y:v2/p/d".into()));
        assert_eq!(get("e").source, Ok(format!("github:x/y@{SHA}")));
        assert_eq!(get("f").source, Ok("gitlab:g/p:main".into()));
        assert_eq!(get("g").source, Ok("github:x/y:HEAD/tools/g".into()));
        for n in ["h", "i", "j", "k", "l", "m", "n", "o", "q"] {
            assert!(get(n).source.is_err(), "{n}");
        }
        // 名稱不合規則或重複的略過
        assert_eq!(m.plugins.len(), 16);
    }

    #[test]
    fn manifests_are_checked() {
        for bad in [
            json!({"plugins": []}),
            json!({"name": "../x", "plugins": []}),
            json!({"name": "kit"}),
            json!({"name": "kit", "plugins": (0..=MAX_PLUGINS).map(|i| json!({"name": format!("p{i}"), "source": "./x"})).collect::<Vec<_>>()}),
        ] {
            assert!(parse(bad.clone()).is_err(), "{bad}");
        }
        assert!(parse_manifest(b"not json", "github:o/m:", GL).is_err());
    }

    #[test]
    fn refs_and_joins() {
        assert_eq!(parse_ref("review@kit"), Some(("review", "kit")));
        for bad in ["review", "a/b@kit", "r@k@x", "@kit", "r@", "github:o/r@x", "./a@b"] {
            assert_eq!(parse_ref(bad), None, "{bad}");
        }
        assert_eq!(join("github:o/r:", MANIFEST), format!("github:o/r:HEAD/{MANIFEST}"));
        assert_eq!(join("github:o/r:main", "a"), "github:o/r:main/a");
        assert_eq!(join(&format!("gitlab:g/p@{SHA}"), "a"), format!("gitlab:g/p@{SHA}/a"));
    }

    /// 登錄檔讀不了 (較新版本的欄位、損壞、symlink) 時拒絕加入，原內容不變
    #[test]
    fn an_unreadable_registry_is_never_overwritten() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let add = |n: &str| {
            save(&home, |m| {
                m.insert(n.to_string(), "github:o/r:".to_string());
                Ok(())
            })
        };
        add("first").unwrap();
        let file = home.path("state").join(FILE);
        for text in [
            "future = 1\n[marketplaces]\nkeep = \"github:o/r:\"\n",
            "[marketplaces\n",
        ] {
            std::fs::write(&file, text).unwrap();
            let e = add("second").unwrap_err().0;
            assert!(e.contains("was not changed"), "{e}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        }
        let real = tmp.path().join("real.toml");
        std::fs::rename(&file, &real).unwrap();
        std::os::unix::fs::symlink(&real, &file).unwrap();
        assert!(add("second").is_err());
    }

    #[test]
    fn stored_marketplaces_are_filtered() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        crate::home::write_state(
            &home,
            FILE,
            &Stored {
                marketplaces: [
                    ("ok".to_string(), "github:o/r:".to_string()),
                    ("../x".into(), "github:o/r:".into()),
                    ("local".into(), "/etc".into()),
                    ("http".into(), "https://github.com/o/r".into()),
                ]
                .into(),
            },
        )
        .unwrap();
        assert_eq!(
            list(&home).into_iter().collect::<Vec<_>>(),
            [("ok".into(), "github:o/r:".into())]
        );
    }
}

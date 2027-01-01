//! `uran claude add|list|remove`：把 skill、rule、command、agent、output style、hook、plugin 加入
//! 所有 agent 共用的使用者層級設定 (`~/.uran/claude/`，容器內唯讀掛載為 `~/.claude/`；plugin 掛在
//! `/etc/uran/plugins`，以 `--plugin-dir` 載入)。來源是本機路徑、GitHub 或 GitLab 的網址 ([`super::claude_url`])、
//! `github:` (經 github-fetch 取得，見 [`super::github`])、`gitlab:` 或 `<plugin>@<marketplace>` ([`super::claude_market`])；
//! 檢查後列出內容，確認才寫入 (中斷時復原)，不重建 agent 容器，新的 session 或下一個回合生效。
//! 含 hook 或 MCP server (會在 agent 容器內執行程式) 時要輸入 `yes` 才寫入。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;

use serde_json::json;

use super::Context;
use crate::claude;
use crate::claude::PLUGIN_MANIFEST;
pub use crate::claude::{code_files, runs_code};
use crate::cli::{ClaudeCmd, ClaudeKind, MarketplaceCmd};
use crate::error::{Error, Result};
use crate::sanitize::terminal_safe;

/// 名稱：英數與 `._-`，不以 `.` 或 `-` 開頭，1..=64 字元。
pub(super) fn valid_name(n: &str) -> bool {
    (1..=64).contains(&n.len())
        && !n.starts_with(['.', '-'])
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// `<種類>` 目錄 → 種類
fn kind_of(tree: &str) -> Option<ClaudeKind> {
    [
        ClaudeKind::Skill,
        ClaudeKind::Rule,
        ClaudeKind::Command,
        ClaudeKind::Agent,
        ClaudeKind::OutputStyle,
        ClaudeKind::Hook,
        ClaudeKind::Plugin,
    ]
    .into_iter()
    .find(|k| subdir(*k) == tree)
}

fn subdir(kind: ClaudeKind) -> &'static str {
    match kind {
        ClaudeKind::Skill => "skills",
        ClaudeKind::Rule => "rules",
        ClaudeKind::Command => "commands",
        ClaudeKind::Agent => "agents",
        ClaudeKind::OutputStyle => "output-styles",
        ClaudeKind::Hook => "hooks",
        ClaudeKind::Plugin => claude::PLUGINS,
    }
}

const MARKETPLACE_MANIFEST: &str = ".claude-plugin/marketplace.json";

/// (相對路徑, 內容) 的清單
type Files = Vec<(String, Vec<u8>)>;

/// 一次最多加入的 skill 數 (預覽要在控制通道的一行以內)
const MAX_ITEMS: usize = 256;

/// 來源中的一個項目
#[derive(Debug)]
struct Planned {
    /// `<種類>/<名稱>`
    base: String,
    /// 在來源中的位置 (相對路徑；來源本身為空字串)
    sub: String,
    /// 加入後的路徑 (相對於 `~/.uran/claude/`；資料夾為 `<base>/...`、檔案為 `<base>`) 與內容
    files: Files,
}

/// 來源的項目，與沒有加入的檔案數 (多個 skill 的來源中，不在任何 skill 裡的檔案)。
///
/// 種類未指定時：有 `SKILL.md` 的資料夾是 skill；單一檔案要指定 (`--as`)。來源本身不是 skill 而底下有 skill 時，
/// 每個最上層的 skill 各是一個項目 ([`plan_skills`])。`name` 為指定的名稱，`default_name` 為來源的預設名稱
fn plan(src: &Path, kind: Option<ClaudeKind>, name: Option<&str>, default_name: &str) -> Result<(Vec<Planned>, usize)> {
    let files = claude::read_source(src)?;
    let is_file = files.len() == 1 && files[0].0.is_empty();
    let has = |p: &str| files.iter().any(|(r, _)| r == p);
    let many = !is_file && !has("SKILL.md") && files.iter().any(|(r, _)| r.ends_with("/SKILL.md"));
    let kind = match kind {
        Some(k) => k,
        None if !is_file && has(PLUGIN_MANIFEST) => ClaudeKind::Plugin,
        None if !is_file && has("SKILL.md") => ClaudeKind::Skill,
        None if !is_file && has(MARKETPLACE_MANIFEST) => {
            return Err(Error::new(
                "this is a plugin marketplace; add one plugin's folder instead (e.g. github:<owner>/<repo>@<sha>/plugins/<name>), or --as skill to add the skills in it",
            ));
        }
        None if many => ClaudeKind::Skill,
        None => {
            return Err(Error::new(
                "cannot tell what this is; add --as skill|rule|command|agent|output-style|hook|plugin",
            ));
        }
    };
    if kind == ClaudeKind::Skill && many {
        if name.is_some() {
            return Err(Error::new(
                "a name needs a single skill, a folder with SKILL.md; this folder only has skills in its subfolders",
            ));
        }
        return plan_skills(files);
    }
    if kind == ClaudeKind::Plugin && (is_file || !has(PLUGIN_MANIFEST)) {
        return Err(Error::new("a plugin must be a folder with .claude-plugin/plugin.json"));
    }
    if kind == ClaudeKind::Skill && (is_file || !has("SKILL.md")) {
        return Err(Error::new(
            "a skill must be a folder with SKILL.md, or a folder that contains such folders",
        ));
    }
    let name = name.unwrap_or(default_name);
    if !valid_name(name) {
        return Err(Error::new(format!(
            "invalid name {:?}: letters, digits, . _ - (add --name)",
            terminal_safe(name)
        )));
    }
    if is_file && !name.contains('.') && kind != ClaudeKind::Hook {
        return Err(Error::new(
            "the file name needs an extension, e.g. style.md (add --name)",
        ));
    }
    let base = format!("{}/{name}", subdir(kind));
    // status line 腳本是 WebUI 的固定位置，不當成加入的項目 (APFS 不分大小寫)
    if base.eq_ignore_ascii_case(claude::STATUSLINE) {
        return Err(Error::new(format!(
            "{} is the status line script; edit it in the WebUI (Settings → Claude → Status line)",
            claude::STATUSLINE
        )));
    }
    let item = Planned {
        files: placed(&base, files)?,
        base,
        sub: String::new(),
    };
    Ok((vec![item], 0))
}

/// 來源裡每個最上層的 skill (有 `SKILL.md`，而上層資料夾都沒有的資料夾)，以資料夾名稱為名。
/// 同名 (不分大小寫) 時錯誤並列出兩個位置，由使用者改指定其中一個上層資料夾
fn plan_skills(files: Files) -> Result<(Vec<Planned>, usize)> {
    let dirs: BTreeSet<String> = files
        .iter()
        .filter_map(|(r, _)| r.strip_suffix("/SKILL.md"))
        .map(str::to_string)
        .collect();
    let mut found: BTreeMap<String, Files> = BTreeMap::new();
    let mut ignored = 0;
    for (rel, data) in files {
        // 最上層的 skill：由外往內第一個有 SKILL.md 的上層資料夾
        let top = rel
            .match_indices('/')
            .map(|(i, _)| i)
            .find(|i| dirs.contains(&rel[..*i]));
        match top {
            Some(i) => found
                .entry(rel[..i].to_string())
                .or_default()
                .push((rel[i + 1..].to_string(), data)),
            None => ignored += 1,
        }
    }
    if found.len() > MAX_ITEMS {
        return Err(Error::new(format!(
            "{} skills in this folder (max {MAX_ITEMS} at a time); add a subfolder",
            found.len()
        )));
    }
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let mut out = Vec::new();
    for (sub, files) in found {
        let name = sub.rsplit('/').next().unwrap_or_default();
        if !valid_name(name) {
            return Err(Error::new(format!(
                "invalid skill folder name {:?}: letters, digits, . _ - (add that folder alone with --name)",
                terminal_safe(&sub)
            )));
        }
        if let Some(other) = names.insert(name.to_ascii_lowercase(), sub.clone()) {
            return Err(Error::new(format!(
                "two skills have the same name: {} and {}; add one of the folders that contain them instead",
                terminal_safe(&other),
                terminal_safe(&sub)
            )));
        }
        let base = format!("{}/{name}", subdir(ClaudeKind::Skill));
        out.push(Planned {
            files: placed(&base, files)?,
            base,
            sub,
        });
    }
    Ok((out, ignored))
}

/// 檔案加入後的路徑 (`base` 底下)，並檢查層數、編碼、大小與 [`check_collisions`]
fn placed(base: &str, files: Files) -> Result<Files> {
    check_collisions(files.iter().map(|(r, _)| r.as_str()))?;
    let mut out = Vec::with_capacity(files.len());
    for (rel, data) in files {
        let rel = if rel.is_empty() {
            base.to_string()
        } else {
            format!("{base}/{rel}")
        };
        claude::check_content(&rel, &data)?;
        out.push((rel, data));
    }
    Ok(out)
}

/// macOS (APFS) 會當成同一個檔案或資料夾的路徑 (只差大小寫或 Unicode 正規化) 拒絕：寫到磁碟時會互相覆蓋或混在一起。
/// 遠端的來源要在寫出之前檢查
pub(super) fn check_collisions<'a>(paths: impl IntoIterator<Item = &'a str>) -> Result<()> {
    let mut seen: HashMap<String, &str> = HashMap::new();
    for rel in paths {
        for (end, _) in rel.match_indices('/').chain([(rel.len(), "")]) {
            let path = &rel[..end];
            let first = *seen.entry(uran_web_proto::text::path_key(path)).or_insert(path);
            if first != path {
                return Err(Error::new(format!(
                    "{} and {} are the same path on macOS (only case or Unicode form differs)",
                    terminal_safe(first),
                    terminal_safe(path)
                )));
            }
        }
    }
    Ok(())
}

/// `path` 在 `dir` 底下 (兩者都先解析 symlink；不分大小寫，macOS 的 APFS)。解析不了時視為在底下 (fail closed)。
fn inside(path: &Path, dir: &Path) -> bool {
    let (Ok(p), Ok(d)) = (path.canonicalize(), dir.canonicalize()) else {
        return dir.exists();
    };
    let (p, d) = (p.to_string_lossy().to_lowercase(), d.to_string_lossy().to_lowercase());
    p == d || p.starts_with(&format!("{}/", d.trim_end_matches('/')))
}

/// 現有的檔案加上 (或取代) `base` 底下的新檔案。
fn merged(current: Vec<(String, Vec<u8>)>, base: &str, add: Vec<(String, Vec<u8>)>) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<_> = current.into_iter().filter(|(r, _)| !is_under(r, base)).collect();
    files.extend(add);
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

/// 已加入的項目：(種類/名稱, 檔案數, bytes)。
pub fn items(files: &[(String, Vec<u8>)]) -> Vec<(String, usize, usize)> {
    let mut out: Vec<(String, usize, usize)> = Vec::new();
    for (rel, data) in files {
        // status line 腳本有自己的編輯處 (WebUI)，不是加入的項目
        if rel == claude::STATUSLINE {
            continue;
        }
        let mut parts = rel.splitn(3, '/');
        let (Some(kind), Some(name)) = (parts.next(), parts.next()) else {
            continue;
        };
        let key = format!("{kind}/{name}");
        match out.iter_mut().find(|(k, _, _)| *k == key) {
            Some(e) => {
                e.1 += 1;
                e.2 += data.len();
            }
            None => out.push((key, 1, data.len())),
        }
    }
    out
}

/// 準備加入的內容 (確認後以 [`apply`] 一次寫入全部項目)
pub struct Prepared {
    pub items: Vec<Item>,
    /// 會執行程式的原因 (非空時要完整輸入 [`Prepared::confirm`])
    pub risky: Vec<String>,
    /// uran 無法顯示內容的檔案數 ([`claude::is_binary`]；不為 0 時也要完整輸入)
    pub binaries: usize,
    /// 整個來源：固定 commit 的 `github:`、`gitlab:`，或本機路徑
    pub source: String,
    /// 來源中不屬於任何 skill、沒有加入的檔案數
    pub ignored: usize,
    /// 要輸入的字：來源的 repo (GitHub 的 `owner/repo`、GitLab 的專案路徑)，本機路徑為 `yes`
    pub confirm: String,
}

/// 準備加入的一個項目
pub struct Item {
    /// `<種類>/<名稱>`
    pub base: String,
    pub add: Files,
    /// 取代同名的項目
    pub replacing: bool,
    pub record: Record,
}

/// 一個項目的來源紀錄
#[derive(Debug, Clone)]
pub struct Record {
    /// 固定 commit 的 `github:`、`gitlab:`，或本機路徑
    pub source: String,
    /// 以分支、tag 或 marketplace 加入時，「更新」要重新解析的來源 (`github:<o>/<r>:<ref>…`、`<plugin>@<marketplace>`)
    pub track: Option<String>,
    /// marketplace 的 plugin
    pub origin: Option<Origin>,
}

/// 來源底下的子資料夾 `sub` 的來源 (`source` 為 `github:`、`gitlab:` 的 `@<SHA>[/<path>]`、`:<ref>[/<path>]` 或本機路徑)
fn sub_source(source: &str, sub: &str) -> String {
    if sub.is_empty() {
        return source.to_string();
    }
    // 省略分支 (預設分支)：路徑前要有明確的參照
    let head = if is_ref_source(source) && source.ends_with(':') {
        "HEAD"
    } else {
        ""
    };
    format!("{}{head}/{sub}", source.trim_end_matches('/'))
}

/// marketplace 安裝的 plugin 的出處
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    pub marketplace: String,
    pub plugin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

impl Prepared {
    /// 給使用者的提醒
    pub fn notes(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.source.starts_with(super::github::PREFIX) {
            // GitHub 的 fork 共用物件：上游 repo 的網址也取得到只在 fork 裡的 commit
            out.push(
                "the commit SHA fixes the content, not who wrote it (GitHub also serves commits that exist only in forks); add it only if you trust this SHA",
            );
        }
        if self.untracked() {
            out.push(
                "a skill is in a folder whose name has other characters than letters, digits, . _ -; its source is not recorded, so it cannot be updated, only added again",
            );
        }
        if self.files().any(|(_, d)| is_lfs_pointer(d)) {
            out.push(
                "some files are stored in Git LFS; only small pointer files are added, not their contents (commit the files without LFS, or add a local folder after `git lfs pull`)",
            );
        }
        if self.items.iter().any(|i| i.base.starts_with("hooks/")) {
            out.push("hooks run commands inside the agent container; settings.json must reference them");
        }
        // managed-mcp.json 存在時 Claude Code 只載入它的 server
        let brings_mcp = |r: &String| {
            ["MCP servers (.mcp.json)", "mcpServers in plugin.json"]
                .iter()
                .any(|w| r.contains(w))
        };
        if self.risky.iter().any(brings_mcp) {
            out.push(
                "MCP servers in plugins are not loaded; add them on the environment page of the WebUI or with `uran env mcp add`",
            );
        }
        out
    }

    /// 遠端來源的項目中，路徑有中文、空白等而不能記錄來源的 (之後不能「更新」，要重新加入)
    fn untracked(&self) -> bool {
        let remote = [super::github::PREFIX, super::gitlab_src::PREFIX];
        self.items
            .iter()
            .map(|i| i.record.source.as_str())
            .any(|s| remote.iter().any(|p| s.starts_with(p)) && !is_remote(s))
    }

    /// 要完整輸入 [`Prepared::confirm`] 才寫入：會執行程式，或有使用者看不到內容的檔案
    pub fn strict(&self) -> bool {
        !self.risky.is_empty() || self.binaries > 0
    }

    pub fn files(&self) -> impl Iterator<Item = &(String, Vec<u8>)> {
        self.items.iter().flat_map(|i| &i.add)
    }

    /// 會執行程式的檔案 (`<種類>/<名稱>/...`)
    pub fn code_files(&self) -> HashSet<&str> {
        self.items
            .iter()
            .flat_map(|i| code_files(&i.base, &i.add))
            .map(|(_, rel)| rel)
            // `hooks/` 的總說明不屬於某個檔案；單一檔案的項目已換成完整路徑
            .filter(|rel| !rel.is_empty())
            .collect()
    }

    /// 內容佔用的 bytes
    pub fn bytes(&self) -> usize {
        self.files().map(|(_, d)| d.len()).sum()
    }

    /// 項目的名稱 (結果的顯示用)
    pub fn names(&self) -> String {
        self.items
            .iter()
            .map(|i| i.base.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// 稽核 `claude_added` 的欄位，每個項目一筆 (CLI 與 WebUI 相同)
    pub fn audit_events(&self) -> Vec<serde_json::Value> {
        self.items
            .iter()
            .map(|i| {
                json!({"item": i.base, "source": i.record.source, "track": i.record.track, "replacing": i.replacing,
                       "files": i.add.len(), "binaries": count_binaries(&i.add), "runs_code": runs_code(&i.base, &i.add)})
            })
            .collect()
    }
}

/// Git LFS 的 pointer 檔 (取得 repo 時只有它，不是檔案的內容)
fn is_lfs_pointer(data: &[u8]) -> bool {
    data.len() < 1024 && data.starts_with(b"version https://git-lfs.github.com/spec/")
}

fn count_binaries(files: &[(String, Vec<u8>)]) -> usize {
    files.iter().filter(|(_, d)| claude::is_binary(d)).count()
}

/// 分支或 tag 的來源 (`github:<o>/<r>:…`、`gitlab:<專案>:…`)
fn is_ref_source(s: &str) -> bool {
    s.strip_prefix(super::github::PREFIX)
        .or_else(|| s.strip_prefix(super::gitlab_src::PREFIX))
        .is_some_and(|r| r.contains(':'))
}

/// 來源 (本機路徑、網址、`github:`、`gitlab:`、`<plugin>@<marketplace>`) 取得、檢查並決定位置；`gitlab` 取得
/// `gitlab:` 的來源 (CLI 經 daemon 的佇列，WebUI 直接經 oberon)。`local` 為 false (WebUI) 時不讀主機上的任何路徑：
/// 不是遠端的來源在讀取前就拒絕
pub fn prepare(
    ctx: &Context,
    current: &[(String, Vec<u8>)],
    input: &str,
    mut kind: Option<ClaudeKind>,
    mut name: Option<String>,
    local: bool,
    gitlab: &dyn Fn(&str) -> Result<super::github::Fetched>,
) -> Result<Prepared> {
    let mut source = super::claude_url::normalize(input, &ctx.cfg.gitlab.url)?;
    let mut origin = None;
    let mut track = is_ref_source(&source).then(|| source.clone());
    // `<plugin>@<marketplace>`：CLI 在同名的本機路徑 (例 `review@v2` 資料夾) 存在時當成本機路徑
    if let Some((plugin, market)) = super::claude_market::parse_ref(&source)
        && !(local && std::fs::symlink_metadata(&source).is_ok())
    {
        let (plugin, market) = (plugin.to_string(), market.to_string());
        if kind.is_some_and(|k| k != ClaudeKind::Plugin) {
            return Err(Error::new("a marketplace entry is always a plugin"));
        }
        let (src, version) = super::claude_market::resolve(ctx, &plugin, &market, gitlab)?;
        kind = Some(ClaudeKind::Plugin);
        name = name.or_else(|| Some(plugin.clone()));
        track = Some(format!("{plugin}@{market}"));
        origin = Some(Origin {
            marketplace: market,
            plugin,
            version,
        });
        source = src;
    }
    let source = source.as_str();
    if !local && !(source.starts_with(super::github::PREFIX) || source.starts_with(super::gitlab_src::PREFIX)) {
        return Err(Error::new("only GitHub and GitLab sources are allowed here"));
    }
    let fetched = if let Some(spec) = source.strip_prefix(super::github::PREFIX) {
        Some(super::github::fetch(ctx, spec)?)
    } else if let Some(spec) = source.strip_prefix(super::gitlab_src::PREFIX) {
        Some(gitlab(spec)?)
    } else {
        None
    };
    let src = fetched.as_ref().map_or(Path::new(source), |f| f.source());
    let default_name = match &fetched {
        Some(f) => f.name.clone(),
        None => src.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string(),
    };
    let confirm = fetched.as_ref().map_or_else(|| "yes".to_string(), |f| f.repo.clone());
    // agent 可寫的 workspace 內的來源：讀取途中可被換成 symlink，把主機的檔案帶進所有 agent 讀得到的設定 (拒絕)
    if fetched.is_none()
        && let Ok(ws) = super::agent::workspace_path(&ctx.cfg)
        && inside(src, &ws)
    {
        return Err(Error::new(format!(
            "{} is inside the agent workspace ({}); review it and copy it elsewhere first (agents can change files there while uran reads them)",
            terminal_safe(source),
            ws.display()
        )));
    }
    let (planned, ignored) = plan(src, kind, name.as_deref(), &default_name)?;
    let source = fetched
        .as_ref()
        .map_or_else(|| source.to_string(), |f| f.pinned.clone());
    let mut items = Vec::with_capacity(planned.len());
    for p in planned {
        if let Some(other) = case_variant(current, &p.base) {
            return Err(Error::new(format!(
                "{} differs from the installed {} only in upper and lower case, and macOS stores both in the same place; use the same name to replace it, or another name (--name)",
                terminal_safe(&p.base),
                terminal_safe(&other)
            )));
        }
        items.push(Item {
            replacing: count_under(current, &p.base) > 0,
            add: p.files,
            base: p.base,
            record: Record {
                source: sub_source(&source, &p.sub),
                track: track.as_ref().map(|t| sub_source(t, &p.sub)),
                origin: origin.clone(),
            },
        });
    }
    // 加上已安裝的之後仍在上限內 (確認前就知道，不等到寫入)
    let sizes = claude::tree_size(
        current
            .iter()
            .filter(|(r, _)| !items.iter().any(|i| is_under(r, &i.base)))
            .chain(items.iter().flat_map(|i| &i.add)),
    );
    claude::check_size(sizes)?;
    let mut risky: Vec<String> = Vec::new();
    for i in &items {
        for w in runs_code(&i.base, &i.add) {
            if !risky.contains(&w) {
                risky.push(w);
            }
        }
    }
    Ok(Prepared {
        binaries: items.iter().map(|i| count_binaries(&i.add)).sum(),
        items,
        risky,
        source,
        ignored,
        confirm,
    })
}

/// 各項目的來源 (`state/claude-sources.toml`，只有主機可寫；不放在掛進容器的 `~/.uran/claude/`)：
/// `github:`、`gitlab:` 來源加入的項目才有，供清單顯示與「更新」 (換 commit SHA 再加入一次)
const SOURCES: &str = "claude-sources.toml";
const SOURCES_LOCK: &str = "state/claude-sources.lock";

#[derive(serde::Serialize, serde::Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Sources {
    #[serde(default)]
    items: BTreeMap<String, String>,
    /// 以分支、tag 或 marketplace 加入的項目：「更新」重新解析的來源
    #[serde(default)]
    tracks: BTreeMap<String, String>,
    /// marketplace 安裝的 plugin
    #[serde(default)]
    plugins: BTreeMap<String, Origin>,
}

/// 一個項目的來源資訊 (顯示與「更新」用)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Info {
    pub source: Option<String>,
    pub track: Option<String>,
    pub origin: Option<Origin>,
}

/// 各項目 (`<種類>/<名稱>`) 的來源資訊；不合格式的略過
pub fn infos(home: &crate::home::Home) -> BTreeMap<String, Info> {
    let s = read_sources(home);
    let mut out: BTreeMap<String, Info> = BTreeMap::new();
    for (k, v) in s.items {
        out.entry(k).or_default().source = Some(v);
    }
    for (k, v) in s.tracks {
        out.entry(k).or_default().track = Some(v);
    }
    for (k, v) in s.plugins {
        out.entry(k).or_default().origin = Some(v);
    }
    out
}

fn read_sources(home: &crate::home::Home) -> Sources {
    valid_sources(crate::home::read_state(home, SOURCES))
}

fn valid_sources(s: Option<Sources>) -> Sources {
    let mut s = s.unwrap_or_default();
    let key_ok = |k: &String| check_item(k).is_ok_and(|b| b == *k);
    s.items.retain(|k, v| key_ok(k) && is_remote(v));
    s.tracks.retain(|k, v| key_ok(k) && is_remote(v));
    s.plugins.retain(|k, o| {
        key_ok(k)
            && k.starts_with(&format!("{}/", claude::PLUGINS))
            && valid_name(&o.marketplace)
            && valid_name(&o.plugin)
            && o.version
                .as_ref()
                .is_none_or(|v| v.len() <= 64 && !v.chars().any(char::is_control))
    });
    s
}

/// `github:`、`gitlab:` 的來源，且符合 WebUI 的格式 (清單上的來源會原樣填進「更新」的對話框)
fn is_remote(source: &str) -> bool {
    uran_web_proto::agents::ClaudeSource::parse(source).is_ok()
}

/// 記錄 (`Some`) 或刪除 (`None`) `base` 的來源；本機路徑不記錄 (路徑可能已不同，也不能從 WebUI 加入)
/// CLI 與 WebUI (daemon) 可能同時寫入：以 lock 檔序列化讀取與寫入
fn set_source(home: &crate::home::Home, base: &str, p: Option<&Record>) -> Result<()> {
    let _lock = crate::lock::Lock::wait_at(&home.path(SOURCES_LOCK), "another uran is recording a source", 10)?;
    // 讀不了 (例如較新版本寫的) 時拒絕：不能以空的清單覆寫
    let mut s = valid_sources(crate::home::read_state_for_update(home, SOURCES)?);
    s.items.remove(base);
    s.tracks.remove(base);
    s.plugins.remove(base);
    if let Some(p) = p.filter(|p| is_remote(&p.source)) {
        s.items.insert(base.to_string(), p.source.clone());
        if let Some(t) = p.track.as_ref().filter(|t| is_remote(t)) {
            s.tracks.insert(base.to_string(), t.clone());
        }
        if let Some(o) = &p.origin {
            s.plugins.insert(base.to_string(), o.clone());
        }
    }
    crate::home::write_state(home, SOURCES, &s).map_err(|e| {
        Error::new(format!(
            "{} was saved, but recording its source failed: {e}",
            terminal_safe(base)
        ))
    })
}

/// CLI 的稽核 (套用成功後)
fn audit(ctx: &Context, event: &str, fields: serde_json::Value) {
    if let Ok(a) = crate::audit::Audit::open_host(&ctx.home.root) {
        a.record(event, fields);
    }
}

/// 呼叫端持有全域鎖。一次寫入全部項目 (目前的內容加上或取代每個 `base` 底下的檔案) 並記錄來源；任何一項不行就都不寫入。
/// 預覽之後有人加入或移除了同名的項目時拒絕 (「新增」與「取代」不同，要重新預覽)
pub fn apply(ctx: &Context, p: Prepared) -> Result<()> {
    let mut files = claude::read(&ctx.home)?;
    for i in &p.items {
        if (count_under(&files, &i.base) > 0) != i.replacing || case_variant(&files, &i.base).is_some() {
            return Err(Error::new(format!(
                "{} changed after the preview; preview it again",
                terminal_safe(&i.base)
            )));
        }
    }
    let mut records = Vec::with_capacity(p.items.len());
    for i in p.items {
        files = merged(files, &i.base, i.add);
        records.push((i.base, i.record));
    }
    claude::replace(&ctx.home, &files)?;
    for (base, record) in &records {
        record_source(&ctx.home, base, Some(record));
    }
    Ok(())
}

/// 記錄來源 (顯示用)：失敗時只警告，項目已寫入
fn record_source(home: &crate::home::Home, base: &str, p: Option<&Record>) {
    if let Err(e) = set_source(home, base, p) {
        eprintln!("[uran] warning: {e}");
    }
}

/// 移除 `<種類>/<名稱>` (呼叫端持有全域鎖)；回傳移除的檔案數 (不存在時錯誤)
pub fn remove(ctx: &Context, item: &str) -> Result<usize> {
    let base = check_item(item)?;
    let current = claude::read(&ctx.home)?;
    let n = count_under(&current, &base);
    if n == 0 {
        return Err(Error::new(format!("{} is not installed", terminal_safe(&base))));
    }
    claude::replace(&ctx.home, &merged(current, &base, Vec::new()))?;
    record_source(&ctx.home, &base, None);
    Ok(n)
}

/// 「更新」：以記錄的分支、tag 或 marketplace 重新取得 (種類與名稱不變)
pub fn prepare_update(
    ctx: &Context,
    current: &[(String, Vec<u8>)],
    item: &str,
    gitlab: &dyn Fn(&str) -> Result<super::github::Fetched>,
) -> Result<Prepared> {
    let base = check_item(item)?;
    let track = infos(&ctx.home).remove(&base).and_then(|i| i.track).ok_or_else(|| {
        Error::new(format!(
            "{} was not added from a branch, tag or marketplace; add it again with a new source",
            terminal_safe(&base)
        ))
    })?;
    let (tree, name) = base.split_once('/').unwrap_or_default();
    if let Some((_, market)) = super::claude_market::parse_ref(&track) {
        super::claude_market::forget(ctx, market);
    }
    // 追蹤的來源一定是遠端：不讀主機上同名的路徑
    let p = prepare(
        ctx,
        current,
        &track,
        kind_of(tree),
        Some(name.to_string()),
        false,
        gitlab,
    )?;
    if p.items.len() != 1 || p.items[0].base != base {
        return Err(Error::new("the update would change the item; add it again instead"));
    }
    Ok(p)
}

/// marketplace 的 plugin 的狀態：`installed`、`update` (版本或固定的來源不同)、`not_installed`
pub fn plugin_status(
    infos: &BTreeMap<String, Info>,
    market: &str,
    e: &super::claude_market::Entry,
) -> (&'static str, Option<String>) {
    let found = infos.iter().find(|(_, i)| {
        i.origin
            .as_ref()
            .is_some_and(|o| o.marketplace == market && o.plugin == e.name)
    });
    let Some((base, info)) = found else {
        return ("not_installed", None);
    };
    let o = info.origin.as_ref();
    let newer = match (o.and_then(|o| o.version.as_ref()), e.version.as_ref()) {
        (Some(a), Some(b)) => a != b,
        // 沒有版本：固定 commit 的來源不同 (分支的來源要取得才知道)
        _ => e
            .source
            .as_ref()
            .is_ok_and(|s| !is_ref_source(s) && info.source.as_ref() != Some(s)),
    };
    (if newer { "update" } else { "installed" }, Some(base.clone()))
}

/// `<種類>/<名稱>` (`uran claude list` 的格式)
pub fn check_item(item: &str) -> Result<String> {
    item.split_once('/')
        .filter(|(k, n)| claude::TREES.contains(k) && valid_name(n))
        .map(|(k, n)| format!("{k}/{n}"))
        .ok_or_else(|| Error::new("item must be <kind>/<name> as shown by `uran claude list` (e.g. skills/review)"))
}

/// 取得的內容與已安裝的完全相同 (檔案與內容)
fn unchanged(current: &[(String, Vec<u8>)], p: &Item) -> bool {
    let new: BTreeMap<&str, &[u8]> = p.add.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
    let old: BTreeMap<&str, &[u8]> = current
        .iter()
        .filter(|(n, _)| is_under(n, &p.base))
        .map(|(n, d)| (n.as_str(), d.as_slice()))
        .collect();
    !new.is_empty() && new == old
}

/// 只和 `base` 差在大小寫的既有項目 (主機預設的 APFS 不分大小寫：寫入後會和它混在同一個位置)
fn case_variant(files: &[(String, Vec<u8>)], base: &str) -> Option<String> {
    files.iter().find_map(|(rel, _)| {
        let item = rel.splitn(3, '/').take(2).collect::<Vec<_>>().join("/");
        (item != base && item.eq_ignore_ascii_case(base)).then_some(item)
    })
}

fn is_under(rel: &str, base: &str) -> bool {
    rel.strip_prefix(base)
        .is_some_and(|t| t.is_empty() || t.starts_with('/'))
}

fn count_under(files: &[(String, Vec<u8>)], base: &str) -> usize {
    files.iter().filter(|(r, _)| is_under(r, base)).count()
}

/// 一般內容 `y`；`strict` (會執行程式，或有看不到內容的檔案) 時要完整輸入 `word` (來源的 repo，本機路徑為 `yes`)
fn confirm_level(strict: bool, word: &str) -> Result<bool> {
    if !strict {
        return confirm("apply?");
    }
    if !std::io::stdin().is_terminal() {
        return Err(Error::new("not a terminal; add --yes to confirm"));
    }
    eprint!("type {} to apply: ", terminal_safe(word));
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| Error::io("stdin", e))?;
    // 只去掉行尾的換行：大小寫與空白都要相同
    Ok(line.trim_end_matches(['\n', '\r']) == word)
}

pub(super) fn confirm(question: &str) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        return Err(Error::new("not a terminal; add --yes to confirm"));
    }
    eprint!("{question} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| Error::io("stdin", e))?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes"))
}

/// 列出要寫入的內容，確認後寫入 (`uran claude add`、`update`)
fn confirm_and_apply(ctx: &Context, dir: &Path, p: Prepared, yes: bool) -> Result<()> {
    if p.items.len() > 1 {
        println!("{} skills from {}:", p.items.len(), terminal_safe(&p.source));
    }
    for i in &p.items {
        println!(
            "{} {} from {}:",
            if i.replacing { "replace" } else { "add" },
            terminal_safe(&i.base),
            terminal_safe(&i.record.source)
        );
        for (rel, data) in &i.add {
            let mark = if claude::is_binary(data) { ", binary" } else { "" };
            println!("  {}  ({} bytes{mark})", terminal_safe(rel), data.len());
        }
    }
    if p.ignored > 0 {
        println!("note: {} files outside the skills are not added", p.ignored);
    }
    for n in p.notes() {
        println!("note: {n}");
    }
    if p.binaries > 0 {
        println!(
            "warning: {} binary files; uran cannot show or check their contents",
            p.binaries
        );
    }
    if !p.risky.is_empty() {
        println!(
            "warning: this runs programs inside every agent container: {}",
            p.risky.join(", ")
        );
    }
    if !yes && !confirm_level(p.strict(), &p.confirm)? {
        return Err(Error::new("cancelled"));
    }
    let saved = match p.items.as_slice() {
        [one] => dir.join(&one.base),
        _ => dir.join(subdir(ClaudeKind::Skill)),
    };
    let events = p.audit_events();
    {
        let _lock = super::policy::lock_only(ctx)?;
        apply(ctx, p)?;
    }
    for e in events {
        audit(ctx, "claude_added", e);
    }
    println!("saved to {}; new sessions and the next turn use it", saved.display());
    Ok(())
}

fn marketplace(ctx: &Context, cmd: MarketplaceCmd) -> Result<()> {
    use super::claude_market as m;
    let gitlab = |spec: &str| super::gitlab_src::request(ctx, spec);
    match cmd {
        MarketplaceCmd::List => {
            let all = m::list(&ctx.home);
            if all.is_empty() {
                println!("no marketplaces (uran claude marketplace add <GitHub or GitLab URL>)");
            }
            for (name, source) in all {
                println!("{}  {}", terminal_safe(&name), terminal_safe(&source));
            }
            Ok(())
        }
        MarketplaceCmd::Add { url, name } => {
            if let Some(n) = name.as_deref().filter(|n| !valid_name(n)) {
                return Err(Error::new(format!("invalid name {}", terminal_safe(n))));
            }
            let added = m::add(ctx, &url, name.as_deref(), &gitlab);
            super::github::close(ctx);
            let (name, man) = added?;
            println!(
                "added marketplace {} ({} plugins); see `uran claude marketplace browse {}`",
                terminal_safe(&name),
                man.plugins.len(),
                terminal_safe(&name)
            );
            Ok(())
        }
        MarketplaceCmd::Remove { name } => {
            m::remove(ctx, &name)?;
            println!("removed marketplace {}; installed plugins stay", terminal_safe(&name));
            Ok(())
        }
        MarketplaceCmd::Browse { name } => {
            let found = m::browse(ctx, &name, &gitlab);
            super::github::close(ctx);
            let (man, root) = found?;
            println!("{} ({})", terminal_safe(&man.name), terminal_safe(&root));
            let info = infos(&ctx.home);
            for e in &man.plugins {
                let (status, base) = plugin_status(&info, &name, e);
                let status = match (status, &e.source) {
                    (_, Err(why)) => format!("cannot install: {why}"),
                    ("update", _) => format!("update: uran claude update {}", base.unwrap_or_default()),
                    ("installed", _) => "installed".into(),
                    _ => format!("uran claude add {}@{}", e.name, name),
                };
                println!(
                    "  {}{}  {}  [{}]",
                    terminal_safe(&e.name),
                    e.version.as_ref().map(|v| format!(" {v}")).unwrap_or_default(),
                    e.description,
                    terminal_safe(&status)
                );
            }
            Ok(())
        }
    }
}

pub fn run(ctx: &Context, cmd: ClaudeCmd) -> Result<()> {
    let dir = claude::ensure(&ctx.home)?;
    let current = claude::read(&ctx.home)?;
    match cmd {
        ClaudeCmd::List => {
            let list = items(&current);
            if list.is_empty() {
                println!(
                    "no skills, rules, commands, agents, output styles, hooks or plugins (uran claude add <path>)"
                );
            }
            let info = infos(&ctx.home);
            for (key, n, bytes) in list {
                let i = info.get(&key).cloned().unwrap_or_default();
                println!(
                    "{}  ({n} file{}, {bytes} bytes){}{}",
                    terminal_safe(&key),
                    if n == 1 { "" } else { "s" },
                    i.source
                        .map(|s| format!("  from {}", terminal_safe(&s)))
                        .unwrap_or_default(),
                    i.track
                        .map(|t| format!("  (uran claude update follows {})", terminal_safe(&t)))
                        .unwrap_or_default()
                );
            }
            Ok(())
        }
        ClaudeCmd::Add { path, kind, name, yes } => {
            let p = prepare(ctx, &current, &path, kind, name, true, &|spec| {
                super::gitlab_src::request(ctx, spec)
            });
            super::github::close(ctx);
            confirm_and_apply(ctx, &dir, p?, yes)
        }
        ClaudeCmd::Update { item, yes } => {
            let p = prepare_update(ctx, &current, &item, &|spec| super::gitlab_src::request(ctx, spec));
            super::github::close(ctx);
            let p = p?;
            if let [i] = p.items.as_slice()
                && unchanged(&current, i)
            {
                // 內容相同但來源可能是較新的 commit 或版本：記下來，之後不再顯示要更新
                record_source(&ctx.home, &i.base, Some(&i.record));
                println!("{} is already up to date", terminal_safe(&i.base));
                return Ok(());
            }
            confirm_and_apply(ctx, &dir, p, yes)
        }
        ClaudeCmd::Marketplace { cmd } => marketplace(ctx, cmd),
        ClaudeCmd::Remove { item, yes } => {
            let base = check_item(&item)?;
            let n = count_under(&current, &base);
            if n == 0 {
                return Err(Error::new(format!("{} is not installed", terminal_safe(&base))));
            }
            if !yes && !confirm(&format!("remove {} ({n} files)?", terminal_safe(&base)))? {
                return Err(Error::new("cancelled"));
            }
            {
                let _lock = super::policy::lock_only(ctx)?;
                remove(ctx, &base)?;
            }
            audit(ctx, "claude_removed", json!({"item": base}));
            println!(
                "removed {}; new sessions and the next turn no longer use it",
                terminal_safe(&base)
            );
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 只有一個項目的來源：(`<種類>/<名稱>`, 檔案)
    fn plan(src: &Path, kind: Option<ClaudeKind>, name: Option<&str>) -> Result<(String, Files)> {
        let default = src.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let (mut items, ignored) = super::plan(src, kind, name, default)?;
        assert_eq!((items.len(), ignored), (1, 0));
        let i = items.remove(0);
        Ok((i.base, i.files))
    }

    #[test]
    fn names_and_kinds() {
        for ok in ["review", "a.b_c-1", "x"] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in ["", ".hidden", "-x", "a/b", "..", "a b", "界", &"a".repeat(65)] {
            assert!(!valid_name(bad), "{bad}");
        }
        let files = vec![
            ("skills/a/SKILL.md".to_string(), b"x".to_vec()),
            ("skills/a/ref.md".to_string(), b"yy".to_vec()),
            ("skills/ab/SKILL.md".to_string(), b"z".to_vec()),
            ("rules/style.md".to_string(), b"r".to_vec()),
            ("settings.json".to_string(), b"{}".to_vec()),
            ("hooks/statusline.sh".to_string(), b"echo".to_vec()),
        ];
        assert_eq!(
            items(&files),
            [
                ("skills/a".into(), 2, 3),
                ("skills/ab".into(), 1, 1),
                ("rules/style.md".into(), 1, 1)
            ]
        );
        // 取代只影響同一個名稱 (skills/a 不會動到 skills/ab)
        let m = merged(
            files.clone(),
            "skills/a",
            vec![("skills/a/SKILL.md".into(), b"new".to_vec())],
        );
        let names: Vec<&str> = m.iter().map(|(r, _)| r.as_str()).collect();
        assert_eq!(
            names,
            [
                "hooks/statusline.sh",
                "rules/style.md",
                "settings.json",
                "skills/a/SKILL.md",
                "skills/ab/SKILL.md"
            ]
        );
    }

    /// 只差大小寫的項目 (APFS 上是同一個位置)：預覽與寫入都拒絕，不會混進既有的項目；同名的照常取代
    #[test]
    fn items_that_differ_only_in_case_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("uran")).unwrap();
        let ctx = Context::for_test(home, crate::config::Config::default());
        let current = vec![("skills/pdf/SKILL.md".to_string(), b"old".to_vec())];
        let add = |name: &str| {
            let src = tmp.path().join("src").join(name);
            put(&src, "SKILL.md", "new");
            prepare(
                &ctx,
                &current,
                &src.to_string_lossy(),
                None,
                None,
                true,
                &|_| unreachable!(),
            )
        };
        for name in ["PDF", "Pdf"] {
            let e = add(name).err().unwrap().0;
            assert!(e.contains("only in upper and lower case"), "{e}");
        }
        assert!(add("pdf").unwrap().items[0].replacing);
        assert!(!add("pdf2").unwrap().items[0].replacing);
        assert_eq!(case_variant(&current, "rules/PDF"), None);
    }

    /// 放了多個 skill 的資料夾：每個最上層的 skill 是一個項目 (底下的 SKILL.md 屬於它)，不在 skill 裡的檔案不加入
    #[test]
    fn folders_of_skills_become_items() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("agent-skills");
        let deep = "dist/codex/skills/cai-diag/references/offline/cmm/basic/cai-deployment-architecture.md";
        put(&src, "README.md", "x");
        put(&src, "dist/codex/skills/cai-diag/SKILL.md", "x");
        put(&src, deep, "x");
        put(&src, "dist/codex/skills/cai-diag/examples/inner/SKILL.md", "x");
        put(&src, "dist/codex/skills/cai/SKILL.md", "x");
        put(&src, "dist/codex/skills/notes.md", "x");
        let (items, ignored) = super::plan(&src, None, None, "agent-skills").unwrap();
        let got: Vec<_> = items
            .iter()
            .map(|i| (i.base.as_str(), i.sub.as_str(), i.files.len()))
            .collect();
        assert_eq!(
            got,
            [
                ("skills/cai", "dist/codex/skills/cai", 1),
                ("skills/cai-diag", "dist/codex/skills/cai-diag", 3)
            ]
        );
        assert_eq!(ignored, 2);
        assert!(
            items[1]
                .files
                .iter()
                .any(|(r, _)| r == "skills/cai-diag/references/offline/cmm/basic/cai-deployment-architecture.md")
        );
        // 指定名稱、其他種類：不展開
        for (kind, name) in [
            (None, Some("x")),
            (Some(ClaudeKind::Skill), Some("x")),
            (Some(ClaudeKind::Plugin), None),
        ] {
            assert!(super::plan(&src, kind, name, "agent-skills").is_err());
        }
        // 同名 (不分大小寫)：列出兩個位置
        put(&src, "dist/claude/skills/CAI/SKILL.md", "x");
        let e = super::plan(&src, None, None, "agent-skills").unwrap_err().0;
        assert!(
            e.contains("dist/claude/skills/CAI") && e.contains("dist/codex/skills/cai;"),
            "{e}"
        );
        // 不合法的資料夾名稱
        let odd = tmp.path().join("odd");
        put(&odd, "skills/-x/SKILL.md", "x");
        assert!(
            super::plan(&odd, None, None, "odd")
                .unwrap_err()
                .0
                .contains("skills/-x")
        );
        // plugin 與 marketplace 優先於底下的 skill；--as skill 才展開
        put(&odd, ".claude-plugin/marketplace.json", "{}");
        assert!(
            super::plan(&odd, None, None, "odd")
                .unwrap_err()
                .0
                .contains("marketplace")
        );
        put(&odd, ".claude-plugin/plugin.json", "{}");
        assert_eq!(super::plan(&odd, None, None, "odd").unwrap().0[0].base, "plugins/odd");
    }

    /// macOS 上是同一個位置的路徑 (大小寫、NFC 與 NFD、上層資料夾) 拒絕；壞的 byte 不能藏在會載入的檔案裡
    #[test]
    fn colliding_paths_and_broken_text_are_refused() {
        let f = |r: &str| (r.to_string(), b"x".to_vec());
        for (a, b) in [
            ("a.md", "A.md"),
            ("docs/a.md", "Docs/b.md"),
            ("caf\u{e9}.md", "cafe\u{301}.md"),
            ("CAF\u{c9}/a", "cafe\u{301}/b"),
        ] {
            let e = placed("skills/x", vec![f(a), f(b)]).unwrap_err().0;
            assert!(e.contains("same path on macOS"), "{a} {b}: {e}");
        }
        assert_eq!(placed("skills/x", vec![f("a/b"), f("a/c"), f("ab")]).unwrap().len(), 3);
        for rel in ["SKILL.md", "Skill.MD", "x.json"] {
            let e = placed("skills/x", vec![(rel.into(), b"!`id`\xff".to_vec())])
                .unwrap_err()
                .0;
            assert!(e.contains("UTF-8"), "{rel}: {e}");
        }
        assert!(placed("rules/x", vec![("a.png".into(), vec![0xff])]).is_err());
        // 安裝後太深：預覽時就拒絕，不等到確認之後
        let deep = |n: usize| vec![f(&format!("{}/a.md", vec!["d"; n].join("/")))];
        assert!(placed("skills/x", deep(14)).is_ok());
        assert!(placed("skills/x", deep(15)).unwrap_err().0.contains("16 levels"));
    }

    /// 多個 skill 一次寫入，各自記錄自己的來源 (之後可以分別「更新」)；任何一項在預覽後變了就全部不寫入；
    /// 看不到內容的二進位檔要完整輸入確認的字
    #[test]
    fn several_skills_are_applied_together() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("uran")).unwrap();
        let ctx = Context::for_test(home, crate::config::Config::default());
        let src = tmp.path().join("kit");
        put(&src, "skills/a/SKILL.md", "a");
        put(&src, "skills/b/SKILL.md", "b");
        let dir = claude::ensure(&ctx.home).unwrap();
        let get = || {
            let current = claude::check(&dir).unwrap();
            prepare(
                &ctx,
                &current,
                src.to_str().unwrap(),
                None,
                None,
                true,
                &|_| unreachable!(),
            )
            .unwrap()
        };
        let p = get();
        assert_eq!((p.names().as_str(), p.strict()), ("skills/a, skills/b", false));
        assert!(p.items[1].record.source.ends_with("/kit/skills/b"));
        // 預覽之後 b 已經被加入：整批不寫入
        put(&dir, "skills/b/SKILL.md", "other");
        assert!(apply(&ctx, p).unwrap_err().0.contains("skills/b changed after"));
        assert!(!dir.join("skills/a").exists());
        std::fs::write(src.join("skills/a/x.png"), b"\x89PNG\xff").unwrap();
        // LFS 的 pointer：提示內容沒有取得，不擋
        let lfs = |p: &Prepared| p.notes().iter().any(|n| n.contains("Git LFS"));
        assert!(!lfs(&get()));
        let pointer = "version https://git-lfs.github.com/spec/v1\noid sha256:00\nsize 5\n";
        put(&src, "skills/a/model.bin", pointer);
        assert!(lfs(&get()));
        std::fs::remove_file(src.join("skills/a/model.bin")).unwrap();
        let p = get();
        assert_eq!((p.binaries, p.strict(), p.risky.len()), (1, true, 0));
        assert_eq!(p.items.iter().map(|i| i.replacing).collect::<Vec<_>>(), [false, true]);
        let events = p.audit_events();
        assert_eq!((events.len(), &events[0]["binaries"]), (2, &json!(1)));
        apply(&ctx, p).unwrap();
        assert_eq!(std::fs::read(dir.join("skills/a/x.png")).unwrap(), b"\x89PNG\xff");
        assert_eq!(std::fs::read(dir.join("skills/b/SKILL.md")).unwrap(), b"b");
    }

    #[test]
    fn sources_of_subfolders() {
        let sha = "a".repeat(40);
        for (source, want) in [
            (format!("github:o/r@{sha}"), format!("github:o/r@{sha}/s/a")),
            (format!("gitlab:g/p@{sha}/x"), format!("gitlab:g/p@{sha}/x/s/a")),
            ("github:o/r:".into(), "github:o/r:HEAD/s/a".into()),
            ("gitlab:g/p:main".into(), "gitlab:g/p:main/s/a".into()),
            ("/tmp/kit/".into(), "/tmp/kit/s/a".into()),
            ("/tmp/x:".into(), "/tmp/x:/s/a".into()),
        ] {
            assert_eq!(sub_source(&source, "s/a"), want);
            assert_eq!(sub_source(&source, ""), source);
        }
    }

    /// 內容完全相同才算沒有更新：多一個、少一個、內容不同的檔案，或名稱只有開頭相同的項目都不算
    #[test]
    fn updates_without_changes_are_recognized() {
        let f = |n: &str, d: &str| (n.to_string(), d.as_bytes().to_vec());
        let current = vec![
            f("skills/a/SKILL.md", "x"),
            f("skills/a/r.md", "y"),
            f("skills/ab/SKILL.md", "z"),
        ];
        let p = |add: Files| Item {
            base: "skills/a".into(),
            add,
            replacing: true,
            record: prep("", None, None),
        };
        assert!(unchanged(
            &current,
            &p(vec![f("skills/a/r.md", "y"), f("skills/a/SKILL.md", "x")])
        ));
        for add in [
            vec![],
            vec![f("skills/a/SKILL.md", "x")],
            vec![f("skills/a/SKILL.md", "x"), f("skills/a/r.md", "Y")],
            vec![
                f("skills/a/SKILL.md", "x"),
                f("skills/a/r.md", "y"),
                f("skills/a/n.md", ""),
            ],
        ] {
            assert!(!unchanged(&current, &p(add)));
        }
    }

    #[test]
    fn workspace_sources_are_detected() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        std::fs::create_dir_all(ws.join("main/skill")).unwrap();
        std::fs::create_dir_all(tmp.path().join("ws2")).unwrap();
        assert!(inside(&ws.join("main/skill"), &ws));
        assert!(inside(&ws, &ws));
        assert!(!inside(&tmp.path().join("ws2"), &ws), "prefix of the name only");
        // symlink 指進 workspace 也算
        std::os::unix::fs::symlink(ws.join("main"), tmp.path().join("link")).unwrap();
        assert!(inside(&tmp.path().join("link/skill"), &ws));
    }

    /// WebUI (`local` 為 false)：主機上的路徑在讀取前就拒絕 (存在的 skill、symlink、`<plugin>@<marketplace>` 形式、
    /// 編碼變形)；`<plugin>@<marketplace>` 一律查 marketplace，不看同名的本機路徑
    #[test]
    fn remote_only_never_reads_host_paths() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("uran")).unwrap();
        let ctx = Context::for_test(home, crate::config::Config::with_workspace(Some("/w")));
        let skill = tmp.path().join("review");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "# review").unwrap();
        for d in [tmp.path().to_path_buf(), skill.clone()] {
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        std::os::unix::fs::symlink(&skill, tmp.path().join("link")).unwrap();
        let no_gitlab = |_: &str| -> Result<super::super::github::Fetched> { panic!("must not fetch") };
        let path = skill.to_str().unwrap().to_string();
        // CLI 可以加入本機路徑 (對照組)
        assert_eq!(
            prepare(&ctx, &[], &path, None, None, true, &no_gitlab).unwrap().names(),
            "skills/review"
        );
        for src in [
            path.clone(),
            tmp.path().join("link").to_str().unwrap().to_string(),
            format!("{}/../review", skill.to_str().unwrap()),
            "./review".to_string(),
            "file:///etc".to_string(),
            "GITHUB:o/r@0000000000000000000000000000000000000000".to_string(),
        ] {
            let err = prepare(&ctx, &[], &src, None, None, false, &no_gitlab).err().unwrap().0;
            assert!(err.contains("only GitHub and GitLab"), "{src}: {err}");
        }
        // 未登錄的 marketplace：查 marketplace 失敗，不會當成本機路徑
        let err = prepare(&ctx, &[], "review@kit", None, None, false, &no_gitlab)
            .err()
            .unwrap()
            .0;
        assert!(!err.contains("only GitHub and GitLab") && err.contains("kit"), "{err}");
    }

    /// 來源的判斷：有 SKILL.md 的資料夾是 skill；檔案要 --as；symlink、名稱不合法、路徑穿越的名稱拒絕
    #[test]
    fn plan_reads_sources_safely() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let skill = tmp.path().join("review");
        std::fs::create_dir_all(skill.join("docs")).unwrap();
        std::fs::write(skill.join("SKILL.md"), "# review").unwrap();
        std::fs::write(skill.join("docs/x.md"), "x").unwrap();
        for d in [tmp.path().to_path_buf(), skill.clone(), skill.join("docs")] {
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let (base, files) = plan(&skill, None, None).unwrap();
        assert_eq!(base, "skills/review");
        let rels: Vec<&str> = files.iter().map(|(r, _)| r.as_str()).collect();
        assert_eq!(rels, ["skills/review/SKILL.md", "skills/review/docs/x.md"]);
        let rule = tmp.path().join("style.md");
        std::fs::write(&rule, "be brief").unwrap();
        std::fs::set_permissions(&rule, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(plan(&rule, None, None).unwrap_err().0.contains("--as"));
        assert_eq!(plan(&rule, Some(ClaudeKind::Rule), None).unwrap().0, "rules/style.md");
        assert!(
            plan(&rule, Some(ClaudeKind::Skill), None).is_err(),
            "a skill must be a folder"
        );
        assert!(plan(&rule, Some(ClaudeKind::Rule), Some("../x")).is_err());
        assert!(plan(&rule, Some(ClaudeKind::Rule), Some("noext")).is_err());
        // status line 腳本的位置：大小寫不同 (macOS 的 APFS 是同一個檔案) 也拒絕；其他 hook 名稱照常
        for n in ["statusline.sh", "StatusLine.sh", "STATUSLINE.SH"] {
            let e = plan(&rule, Some(ClaudeKind::Hook), Some(n)).unwrap_err();
            assert!(e.0.contains("status line"), "{n}: {e:?}");
        }
        assert_eq!(
            plan(&rule, Some(ClaudeKind::Hook), Some("statusline2.sh")).unwrap().0,
            "hooks/statusline2.sh"
        );
        assert_eq!(
            plan(&rule, Some(ClaudeKind::Rule), Some("statusline.sh")).unwrap().0,
            "rules/statusline.sh"
        );
        // symlink (來源本身或裡面)：拒絕
        let link = tmp.path().join("link.md");
        std::os::unix::fs::symlink("/etc/passwd", &link).unwrap();
        assert!(plan(&link, Some(ClaudeKind::Rule), None).is_err());
        std::os::unix::fs::symlink("/etc/passwd", skill.join("docs/p.md")).unwrap();
        assert!(plan(&skill, None, None).is_err());
    }

    fn put(dir: &Path, rel: &str, data: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }

    /// plugin：.claude-plugin/plugin.json 的資料夾自動判斷；marketplace 拒絕 (要指定其中一個 plugin)；
    /// 檔案或缺 manifest 的 --as plugin 拒絕
    #[test]
    fn plugins_are_detected_and_marketplaces_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let kit = tmp.path().join("review-kit");
        put(&kit, ".claude-plugin/plugin.json", r#"{"name":"review-kit"}"#);
        put(&kit, "skills/a/SKILL.md", "x");
        let (base, files) = plan(&kit, None, None).unwrap();
        assert_eq!(base, "plugins/review-kit");
        assert!(
            files
                .iter()
                .any(|(r, _)| r == "plugins/review-kit/.claude-plugin/plugin.json")
        );
        assert!(runs_code(&base, &files).is_empty());
        let mkt = tmp.path().join("mkt");
        put(&mkt, ".claude-plugin/marketplace.json", "{}");
        assert!(plan(&mkt, None, None).unwrap_err().0.contains("marketplace"));
        assert!(
            plan(&mkt, Some(ClaudeKind::Plugin), None)
                .unwrap_err()
                .0
                .contains("plugin.json")
        );
        let file = tmp.path().join("p.json");
        put(tmp.path(), "p.json", "{}");
        assert!(plan(&file, Some(ClaudeKind::Plugin), Some("p.json")).is_err());
        // 名稱：--name 或 github 的預設名稱也要合法 (不能變成其他路徑或 --plugin-dir 以外的參數)
        for bad in ["../x", "--x", ".x", "a/b"] {
            assert!(plan(&kit, None, Some(bad)).is_err(), "{bad}");
        }
    }

    fn prep(source: &str, track: Option<&str>, origin: Option<Origin>) -> Record {
        Record {
            source: source.into(),
            track: track.map(str::to_string),
            origin,
        }
    }

    /// 來源記錄：只有 github:、gitlab: (固定 commit 或分支) 與 marketplace 且符合 WebUI 格式的；被改過的檔案
    /// (本機路徑、穿越的 key、其他協定、未知欄位、symlink、不是 plugin 的出處) 不顯示，也不會用於「更新」
    #[test]
    fn sources_are_filtered() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("uran")).unwrap();
        let sha = "a".repeat(40);
        let keys = |h: &crate::home::Home| infos(h).keys().cloned().collect::<Vec<_>>();
        let origin = Origin {
            marketplace: "kit".into(),
            plugin: "p".into(),
            version: Some("1.0".into()),
        };
        set_source(
            &home,
            "skills/a",
            Some(&prep(&format!("github:o/r@{sha}/a"), Some("github:o/r:main/a"), None)),
        )
        .unwrap();
        set_source(
            &home,
            "plugins/p",
            Some(&prep(
                &format!("github:o/m@{sha}/p"),
                Some("p@kit"),
                Some(origin.clone()),
            )),
        )
        .unwrap();
        set_source(&home, "skills/b", Some(&prep("/tmp/b", None, None))).unwrap();
        assert_eq!(keys(&home), ["plugins/p", "skills/a"], "local paths are not recorded");
        let i = infos(&home);
        assert_eq!(i["skills/a"].track.as_deref(), Some("github:o/r:main/a"));
        assert_eq!(i["plugins/p"].origin, Some(origin));
        // 重新加入 (沒有分支)：舊的 track 一起清掉
        set_source(
            &home,
            "skills/a",
            Some(&prep(&format!("github:o/r@{sha}/a"), None, None)),
        )
        .unwrap();
        assert_eq!(infos(&home)["skills/a"].track, None);
        set_source(&home, "skills/a", None).unwrap();
        set_source(&home, "plugins/p", None).unwrap();
        assert!(infos(&home).is_empty());

        let state = home.path("state").join(SOURCES);
        // 讀不了的檔案 (較新版本的欄位) 不覆寫
        let newer = "future = 1\n[items]\n";
        std::fs::write(&state, newer).unwrap();
        assert!(set_source(&home, "skills/a", None).is_err());
        assert_eq!(std::fs::read_to_string(&state).unwrap(), newer);
        let write = |text: String| std::fs::write(&state, text).unwrap();
        write(format!(
            "[items]\n\"skills/ok\" = \"gitlab:g/p@{sha}\"\n\"skills/../x\" = \"github:o/r@{sha}\"\n\
             \"settings.json\" = \"github:o/r@{sha}\"\n\"skills/l\" = \"/etc\"\n\
             \"skills/f\" = \"file:o/r@{sha}\"\n\"skills/u\" = \"GitHub:o/r@{sha}\"\n\
             \"skills/s\" = \"github:\"\n\"Skills/c\" = \"github:o/r@{sha}\"\n\
             [tracks]\n\"skills/t\" = \"/etc\"\n\"skills/h\" = \"https://evil/x\\\"\"\n\
             [plugins]\n\"skills/ok\" = {{ marketplace = \"kit\", plugin = \"p\" }}\n\
             \"plugins/x\" = {{ marketplace = \"../kit\", plugin = \"p\" }}\n"
        ));
        assert_eq!(keys(&home), ["skills/ok"]);
        assert_eq!(
            infos(&home)["skills/ok"].origin,
            None,
            "plugin origins only for plugins/"
        );
        write(format!("other = 1\n[items]\n\"skills/ok\" = \"gitlab:g/p@{sha}\"\n"));
        assert!(infos(&home).is_empty(), "unknown fields");
        std::fs::remove_file(&state).unwrap();
        let elsewhere = tmp.path().join("elsewhere.toml");
        std::fs::write(&elsewhere, format!("[items]\n\"skills/ok\" = \"gitlab:g/p@{sha}\"\n")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &state).unwrap();
        assert!(infos(&home).is_empty(), "symlink");
    }

    /// marketplace 的 plugin 狀態：版本不同、沒有版本時固定的來源不同為 update；分支的來源不比較
    #[test]
    fn plugin_status_compares_versions_and_pins() {
        use super::super::claude_market::Entry;
        let sha = "a".repeat(40);
        let mut infos = BTreeMap::new();
        infos.insert(
            "plugins/p".to_string(),
            Info {
                source: Some(format!("github:o/m@{sha}/p")),
                track: Some("p@kit".into()),
                origin: Some(Origin {
                    marketplace: "kit".into(),
                    plugin: "p".into(),
                    version: Some("1.0".into()),
                }),
            },
        );
        let e = |v: Option<&str>, src: &str| Entry {
            name: "p".into(),
            description: String::new(),
            version: v.map(str::to_string),
            source: Ok(src.into()),
        };
        let pinned = format!("github:o/m@{sha}/p");
        let moved = format!("github:o/m@{}/p", "b".repeat(40));
        assert_eq!(plugin_status(&infos, "kit", &e(Some("1.0"), &moved)).0, "installed");
        assert_eq!(plugin_status(&infos, "kit", &e(Some("1.1"), &pinned)).0, "update");
        assert_eq!(
            plugin_status(&infos, "other", &e(Some("1.0"), &pinned)),
            ("not_installed", None)
        );
        infos.get_mut("plugins/p").unwrap().origin.as_mut().unwrap().version = None;
        assert_eq!(plugin_status(&infos, "kit", &e(None, &pinned)).0, "installed");
        assert_eq!(
            plugin_status(&infos, "kit", &e(None, &moved)),
            ("update", Some("plugins/p".into()))
        );
        assert_eq!(plugin_status(&infos, "kit", &e(None, "github:x/y:main")).0, "installed");
        assert_eq!(kind_of("plugins"), Some(ClaudeKind::Plugin));
        assert_eq!(kind_of("output-styles"), Some(ClaudeKind::OutputStyle));
        assert_eq!(kind_of("etc"), None);
    }

    /// 會執行程式的 plugin 要輸入 yes：hooks/、.mcp.json、.lsp.json、背景 monitor、bin/、狀態列的指令與 plugin.json 的對應欄位，
    /// 以及解析不了的 plugin.json (fail closed)；只比對這個項目底下的檔案
    #[test]
    fn code_running_plugins_are_flagged() {
        let f = |r: &str, d: &str| (r.to_string(), d.as_bytes().to_vec());
        let base = "plugins/p";
        for (files, want) in [
            (vec![f("plugins/p/hooks/hooks.json", "{}")], "hooks.json"),
            (vec![f("plugins/p/.mcp.json", "{}")], ".mcp.json"),
            (vec![f("plugins/p/.lsp.json", "{}")], ".lsp.json"),
            (
                vec![f("plugins/p/.claude-plugin/plugin.json", r#"{"hooks":"./h.json"}"#)],
                "hooks in",
            ),
            (
                vec![f("plugins/p/.claude-plugin/plugin.json", r#"{"mcpServers":{}}"#)],
                "mcpServers",
            ),
            (
                vec![f("plugins/p/.claude-plugin/plugin.json", r#"{"lspServers":{}}"#)],
                "lspServers",
            ),
            (
                vec![f("plugins/p/.claude-plugin/plugin.json", "not json")],
                "plugin.json",
            ),
            (vec![f("plugins/p/hooks/index.ts", "x")], "plugin hooks (hooks/)"),
            (vec![f("plugins/p/monitors/monitors.json", "[]")], "monitors.json"),
            (vec![f("plugins/p/bin/git", "x")], "(bin/)"),
            (
                vec![f("plugins/p/settings.json", r#"{"subagentStatusLine":{}}"#)],
                "subagentStatusLine in settings.json",
            ),
            (vec![f("plugins/p/settings.json", "not json")], "settings.json"),
            (
                vec![f("plugins/p/.claude-plugin/plugin.json", r#"{"monitors":"./m.json"}"#)],
                "monitors in plugin.json",
            ),
            (
                vec![f(
                    "plugins/p/.claude-plugin/plugin.json",
                    r#"{"experimental":{"monitors":[]}}"#,
                )],
                "experimental.monitors in plugin.json",
            ),
            (
                vec![f("plugins/p/.claude-plugin/plugin.json", r#"{"binaries":{}}"#)],
                "binaries in plugin.json",
            ),
            (
                vec![f(
                    "plugins/p/.claude-plugin/plugin.json",
                    r#"{"settings":{"subagentStatusLine":{}}}"#,
                )],
                "settings.subagentStatusLine in plugin.json",
            ),
        ] {
            let why = runs_code(base, &files);
            assert!(why.iter().any(|w| w.contains(want)), "{want}: {why:?}");
        }
        assert!(
            runs_code(
                base,
                &[f("plugins/pp/.mcp.json", "{}"), f("plugins/p/skills/a/SKILL.md", "x")]
            )
            .is_empty()
        );
        assert!(
            runs_code(base, &[f("plugins/p/x/hooks/hooks.json", "{}")]).is_empty(),
            "nested is not loaded"
        );
        // 只有同樣會被載入的位置才算；一般 skill 的 bin/ 不在 PATH 上，有 plugin.json 的 skill 是 plugin。同樣的原因只列一次
        for rel in [
            "plugins/p/x/bin/git",
            "plugins/p/x/monitors/monitors.json",
            "plugins/p/x/settings.json",
        ] {
            assert!(runs_code(base, &[f(rel, "{}")]).is_empty(), "{rel}");
        }
        assert!(runs_code(base, &[f("plugins/p/settings.json", r#"{"agent":"a"}"#)]).is_empty());
        let skill = [f("skills/a/bin/x", "x"), f("skills/a/bin/y", "y")];
        assert!(runs_code("skills/a", &skill).is_empty());
        let mut packed = skill.to_vec();
        packed.push(f("skills/a/.Claude-Plugin/plugin.json", "{}"));
        assert_eq!(runs_code("skills/a", &packed), ["commands added to PATH (bin/)"]);
        assert_eq!(runs_code("hooks/check.sh", &[]), ["a hook script"]);
        assert!(runs_code("skills/a", &[f("skills/a/SKILL.md", "x")]).is_empty());
        // frontmatter 的 hooks、mcpServers (skill、subagent、command、單一檔案)：大小寫、引號、BOM、沒結尾都算
        for (base, rel, body) in [
            (
                "skills/a",
                "skills/a/SKILL.md",
                "---\nname: a\nhooks:\n  PreToolUse: []\n---\n",
            ),
            ("skills/a", "skills/a/SKILL.md", "\u{feff}---\nHooks: x\n---\n"),
            ("agents/r.md", "agents/r.md", "---\n\"mcpServers\": {}\n---\n"),
            ("commands/c.md", "", "---\nname: c\n"),
            ("plugins/p", "plugins/p/skills/s/SKILL.md", "---\nhooks: {}\n---\n"),
        ] {
            assert!(!runs_code(base, &[f(rel, body)]).is_empty(), "{rel}: {body:?}");
        }
        // YAML 的其他寫法 (flow mapping、跳脫、explicit key、merge key、anchor、tag)：看不懂就算
        for body in [
            "---\n{hooks: {}, name: x}\n---\n",
            "---\n\"hoo\\x6bs\": {}\n---\n",
            "---\n? hooks\n: {}\n---\n",
            "---\n<<: {hooks: {}}\n---\n",
            "---\n&a hooks: {}\n---\n",
            "---\n!!str hooks: {}\n---\n",
            "---\nname x\n---\n",
        ] {
            assert!(
                !runs_code("skills/a", &[f("skills/a/SKILL.md", body)]).is_empty(),
                "{body:?}"
            );
        }
        // 不在 frontmatter 內、縮排的 (不是頂層)、沒有 frontmatter、註解與空行：不算
        for body in [
            "---\n# hooks: x\nname: a\n\ndescription: \"b: c\"\n---\n",
            "# hooks: x\n",
            "---\nname: a\n---\nhooks: x\n",
            "---\nx:\n  hooks: 1\n---\n",
        ] {
            assert!(
                runs_code("skills/a", &[f("skills/a/SKILL.md", body)]).is_empty(),
                "{body:?}"
            );
        }
        // 檔名大小寫變形 (macOS 的掛載不分大小寫)
        for rel in [
            "plugins/p/Hooks/hooks.json",
            "plugins/p/.MCP.json",
            "plugins/p/.Lsp.JSON",
            "plugins/p/Monitors/Monitors.json",
            "plugins/p/Bin/git",
        ] {
            assert!(!runs_code("plugins/p", &[f(rel, "{}")]).is_empty(), "{rel}");
        }
        assert!(!runs_code("Hooks/x.sh", &[]).is_empty());
    }
}

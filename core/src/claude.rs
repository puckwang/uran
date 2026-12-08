//! 使用者層級的 Claude Code 設定 (`~/.uran/claude/`)：由使用者在主機上編輯 (`uran config edit claude`)
//! 或在編輯容器內修改 (`uran agent --edit-claude`，結束後檢查並確認才套用)，唯讀掛載為 agent 的
//! `~/.claude/settings.json`、`CLAUDE.md` 與 [`SUBDIRS`]。
//!
//! agent 改不到：來源在資料目錄 (agent 與 oberon 都沒有掛載)；容器內的 `~/.claude` 本身是獨立的掛載點
//! (來源 `~/.uran/agent/claude`，不在 agent home 裡)，不能改名或刪除，所以上面的唯讀掛載也搬不走；
//! 掛載配置在建立容器後以 mountinfo 驗證 (`services::verify_mounts`)。全域與安全設定屬於 managed 層
//! (`/etc/claude-code/`)，由 uran 決定，不在這裡。

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::home::{self, Home};

/// 資料目錄下的位置
pub const DIR: &str = "claude";
pub const SETTINGS: &str = "settings.json";
pub const MEMORY: &str = "CLAUDE.md";
/// status line 腳本 (WebUI 編輯)：managed 的 statusLine 在 settings.json 沒有自己的 `statusLine` 時以 `sh` 執行
/// (容器內 `~/.claude/hooks/statusline.sh`，唯讀)
pub const STATUSLINE: &str = "hooks/statusline.sh";
/// 掛載為目錄的部分：規則片段、輸出風格、skill、slash command、subagent、hook 腳本 (settings.json 的 hook
/// 以 `~/.claude/hooks/…` 參照，agent 改不到)
pub const SUBDIRS: [&str; 6] = ["rules", "output-styles", "skills", "commands", "agents", "hooks"];
/// plugin (`plugins/<名稱>/.claude-plugin/plugin.json`)：不掛在 `~/.claude/plugins` (Claude Code 自己的快取)，
/// 唯讀掛在 [`PLUGINS_MOUNT`]，claude 以 `--plugin-dir` 逐一載入 ([`plugin_args`])
pub const PLUGINS: &str = "plugins";
pub const PLUGINS_MOUNT: &str = "/etc/uran/plugins";
/// 檢查與寫入的所有目錄 ([`SUBDIRS`] 與 [`PLUGINS`])
pub const TREES: [&str; 7] = [
    "rules",
    "output-styles",
    "skills",
    "commands",
    "agents",
    "hooks",
    PLUGINS,
];

/// 每個檔案、[`SUBDIRS`] 底下的檔案總數、目錄層數 (`SUBDIRS` 本身為第 1 層) 的上限
pub const MAX_FILE_BYTES: u64 = 256 * 1024;
pub const MAX_FILES: usize = 1024;
pub const MAX_DEPTH: usize = 8;

const DEFAULT_SETTINGS: &str = include_str!("../../runtime/claude-defaults/settings.json");
const DEFAULT_MEMORY: &str = include_str!("../../runtime/claude-defaults/CLAUDE.md");

pub fn dir(home: &Home) -> PathBuf {
    home.path(DIR)
}

/// 建立 `~/.uran/claude/` 與缺少的檔案 (內建預設值)；已存在的檔案不覆蓋。回傳目錄並檢查內容 ([`check`])。
pub fn ensure(home: &Home) -> Result<PathBuf> {
    let dir = dir(home);
    recover(home)?;
    home::ensure_private_dir(&dir)?;
    for (name, default) in [(SETTINGS, DEFAULT_SETTINGS), (MEMORY, DEFAULT_MEMORY)] {
        let path = dir.join(name);
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => home::write_atomic(&path, default.as_bytes())?,
            Err(e) => return Err(Error::io(path.display(), e)),
            Ok(_) => {}
        }
    }
    for sub in TREES {
        home::create_dirs_nofollow(&dir, Path::new(sub))?;
    }
    check(&dir)?;
    Ok(dir)
}

/// 內容的雜湊 (agent 容器的 stamp 用：內容改變時重建，讓唯讀掛載指向新的檔案)。先檢查內容。
/// `settings.json`、`CLAUDE.md` 不算在內：它們原地覆寫 (同一個 inode)，執行中的容器看得到新內容，不必重建
/// (`uran agent --edit-claude` 以 rename 整個取代目錄時，掛載來源變成已刪除，由掛載檢查要求重建)
pub fn fingerprint(dir: &Path) -> Result<String> {
    let files = check(dir)?;
    let mut buf = Vec::new();
    for (rel, data) in files.into_iter().filter(|(rel, _)| rel != SETTINGS && rel != MEMORY) {
        buf.extend_from_slice(rel.as_bytes());
        buf.push(0);
        buf.extend_from_slice(&data);
        buf.push(0);
    }
    Ok(crate::assets::sha256_hex(&buf))
}

/// 檢查 `~/.uran/claude/`：目錄與每個檔案都不是 symlink、擁有者為目前使用者、group/other 不可寫；
/// 檔案是 UTF-8 且不超過上限；`settings.json` 必須是 JSON object。回傳 (相對路徑, 內容)，依路徑排序。
/// 任何一項不符合就拒絕 (fail closed)，不改用預設值。
pub fn check(dir: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    check_owned(dir, true)?;
    let mut files = Vec::new();
    for name in [SETTINGS, MEMORY] {
        let path = dir.join(name);
        files.push((name.to_string(), read_file(&path)?));
    }
    for sub in TREES {
        // 舊版的資料目錄沒有 plugins/ (ensure 會建立；編輯容器的複本也可能沒有)
        if sub == PLUGINS && std::fs::symlink_metadata(dir.join(sub)).is_err() {
            continue;
        }
        walk(dir, &dir.join(sub), 1, &mut files)?;
    }
    if files.len() > MAX_FILES + 2 {
        return Err(Error::new(format!(
            "{}: at most {MAX_FILES} files under {}",
            dir.display(),
            TREES.join(" and ")
        )));
    }
    check_settings(std::str::from_utf8(&files[0].1).unwrap_or_default())
        .map_err(|e| Error::new(format!("{}: {}", dir.join(SETTINGS).display(), e.0)))?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

/// `settings.json` 的格式：JSON object (內容由使用者決定；managed 層的設定一律優先)。
pub fn check_settings(text: &str) -> Result<()> {
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(serde_json::Value::Object(_)) => Ok(()),
        Ok(_) => Err(Error::new("must be a JSON object ({ ... })")),
        Err(e) => Err(Error::new(format!("invalid JSON: {e}"))),
    }
}

fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<(String, Vec<u8>)>) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(Error::new(format!(
            "{}: nested deeper than {MAX_DEPTH} levels",
            dir.display()
        )));
    }
    check_owned(dir, true)?;
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| Error::io(dir.display(), e))?
        .collect::<std::io::Result<_>>()
        .map_err(|e| Error::io(dir.display(), e))?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let path = e.path();
        let ft = std::fs::symlink_metadata(&path)
            .map_err(|err| Error::io(path.display(), err))?
            .file_type();
        if ft.is_dir() {
            walk(root, &path, depth + 1, out)?;
        } else if ft.is_file() && is_os_metadata(&e.file_name()) {
            // Finder 自動產生的中繼檔：不檢查、不納入 stamp 與複本 (取代時不寫入)
            continue;
        } else {
            let rel = path
                .strip_prefix(root)
                .ok()
                .and_then(Path::to_str)
                .ok_or_else(|| Error::new(format!("{}: file names must be UTF-8", path.display())))?
                .to_string();
            out.push((rel, read_file(&path)?));
            if out.len() > MAX_FILES + 2 {
                return Err(Error::new(format!(
                    "{}: too many files (max {MAX_FILES})",
                    root.display()
                )));
            }
        }
    }
    Ok(())
}

/// macOS Finder 的中繼檔：`.DS_Store` 與 AppleDouble 的 `._*`。只在是一般檔案時略過，symlink 等照常拒絕。
fn is_os_metadata(name: &std::ffi::OsStr) -> bool {
    let b = name.as_encoded_bytes();
    b == b".DS_Store" || (b.len() > 2 && b.starts_with(b"._"))
}

/// 一般檔案 (非 symlink、非裝置或 FIFO)、擁有者正確、大小與編碼符合。
fn read_file(path: &Path) -> Result<Vec<u8>> {
    let len = check_owned(path, false)?;
    if len > MAX_FILE_BYTES {
        return Err(Error::new(format!(
            "{}: larger than {} KiB",
            path.display(),
            MAX_FILE_BYTES / 1024
        )));
    }
    let data = std::fs::read(path).map_err(|e| Error::io(path.display(), e))?;
    if data.len() as u64 > MAX_FILE_BYTES {
        return Err(Error::new(format!("{}: changed while reading", path.display())));
    }
    if std::str::from_utf8(&data).is_err() {
        return Err(Error::new(format!("{}: must be UTF-8 text", path.display())));
    }
    Ok(data)
}

/// 型別正確、非 symlink、擁有者為目前使用者、group/other 不可寫。內容不是秘密，所以可讀權限不限制。
/// 回傳大小。
fn check_owned(path: &Path, is_dir: bool) -> Result<u64> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| Error::io(path.display(), e))?;
    let ft = meta.file_type();
    if ft.is_symlink() || (is_dir && !ft.is_dir()) || (!is_dir && !ft.is_file()) {
        return Err(Error::new(format!(
            "{}: must be a {} (not a symlink)",
            path.display(),
            if is_dir { "directory" } else { "regular file" }
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if meta.uid() != home::current_uid()? {
            return Err(Error::new(format!("{}: not owned by the current user", path.display())));
        }
        // 硬連結：內容可能隨另一個路徑改變 (例如連到別處的檔案)
        if !is_dir && meta.nlink() > 1 {
            return Err(Error::new(format!("{}: must not be a hard link", path.display())));
        }
        if meta.permissions().mode() & 0o022 != 0 {
            return Err(Error::new(format!(
                "{}: writable by group or others; run `chmod go-w` on it",
                path.display()
            )));
        }
    }
    Ok(meta.len())
}

/// 單一檔案 (`uran config edit` 的暫存檔)：一般檔案、擁有者、權限、大小、UTF-8；`settings.json` 另檢查格式。
/// 檢查通過才取代原檔。
/// 主機上要加入的來源 (`uran claude add`)：一個檔案，或一個資料夾 (每一層都檢查 symlink、擁有者、大小、UTF-8、深度與數量)。
/// 回傳 (相對於來源的路徑, 內容)；檔案時相對路徑為空字串。
pub fn read_source(path: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| Error::io(path.display(), e))?;
    if meta.file_type().is_symlink() {
        return Err(Error::new(format!("{}: must not be a symlink", path.display())));
    }
    if meta.is_file() {
        return Ok(vec![(String::new(), read_file(path)?)]);
    }
    let mut out = Vec::new();
    walk(path, path, 1, &mut out)?;
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

pub fn check_file(path: &Path, name: &str) -> Result<Vec<u8>> {
    let data = read_file(path)?;
    if name == SETTINGS {
        check_settings(std::str::from_utf8(&data).unwrap_or_default())?;
    }
    Ok(data)
}

fn sibling(home: &Home, suffix: &str) -> PathBuf {
    home.path(format!("{DIR}.{suffix}"))
}

/// [`replace`] 中斷時的復原：`claude/` 不在而 `claude.old/` 在時改回來；殘留的 `claude.new/` 移除。
fn recover(home: &Home) -> Result<()> {
    let dir = dir(home);
    let old = sibling(home, "old");
    if std::fs::symlink_metadata(&dir).is_err() && std::fs::symlink_metadata(&old).is_ok_and(|m| m.is_dir()) {
        std::fs::rename(&old, &dir).map_err(|e| Error::io(dir.display(), e))?;
    }
    crate::assets::remove_tree(&sibling(home, "new"))?;
    crate::assets::remove_tree(&old)
}

/// 以檢查過的內容 ([`check`] 的回傳值) 整個取代 `~/.uran/claude/`：先寫到 `claude.new/` 並再檢查一次，
/// 再以兩次 rename 交換 (中斷時由 [`ensure`] 復原)。檔案一律重新寫入，不沿用來源的 inode、權限或連結。
pub fn replace(home: &Home, files: &[(String, Vec<u8>)]) -> Result<()> {
    recover(home)?;
    let dir = dir(home);
    let new = sibling(home, "new");
    let old = sibling(home, "old");
    if let Err(e) = write_tree(&new, files).and_then(|()| check(&new).map(|_| ())) {
        crate::assets::remove_tree(&new)?;
        return Err(e);
    }
    std::fs::rename(&dir, &old).map_err(|e| Error::io(dir.display(), e))?;
    if let Err(e) = std::fs::rename(&new, &dir) {
        std::fs::rename(&old, &dir).map_err(|e| Error::io(dir.display(), e))?;
        return Err(Error::io(dir.display(), e));
    }
    crate::assets::remove_tree(&old)
}

/// 把 (相對路徑, 內容) 寫成新的目錄 (0700，[`TREES`] 一律建立)。相對路徑只接受一般的路徑段。
pub fn write_tree(dir: &Path, files: &[(String, Vec<u8>)]) -> Result<()> {
    crate::assets::remove_tree(dir)?;
    home::ensure_private_dir(dir)?;
    for sub in TREES {
        home::create_dirs_nofollow(dir, Path::new(sub))?;
    }
    for (rel, data) in files {
        let rel = Path::new(rel);
        if let Some(parent) = rel.parent().filter(|p| !p.as_os_str().is_empty()) {
            home::create_dirs_nofollow(dir, parent)?;
        }
        if rel.file_name().is_none() {
            return Err(Error::new(format!("invalid file name {}", rel.display())));
        }
        home::write_atomic(&dir.join(rel), data)?;
    }
    Ok(())
}

/// 資料目錄裡已加入的 plugin 名稱 (session 啟動時讀取；讀不到時為空，plugin 不載入)
pub fn installed_plugins(home: &Home) -> Vec<String> {
    let base = dir(home).join(PLUGINS);
    let Ok(entries) = std::fs::read_dir(&base) else {
        return Vec::new();
    };
    let mut out: Vec<String> = entries
        .flatten()
        .filter(|e| {
            std::fs::symlink_metadata(e.path().join(".claude-plugin/plugin.json")).is_ok_and(|m| m.is_file())
                && e.file_type().is_ok_and(|t| t.is_dir())
        })
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    out.sort();
    out
}

/// claude 載入 plugin 的參數：每個 plugin 一組 `--plugin-dir /etc/uran/plugins/<名稱>`。
/// 名稱來自檢查過的目錄名 (`uran claude add` 限制為英數與 `._-`)；不符的名稱不帶入 (不讓它成為其他選項)
pub fn plugin_args(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|n| {
            !n.is_empty()
                && !n.starts_with(['.', '-'])
                && n.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
        .flat_map(|n| ["--plugin-dir".to_string(), format!("{PLUGINS_MOUNT}/{n}")])
        .collect()
}

/// agent 的 managed 層裡保護使用者層級設定的規則 (一般 agent 容器內這些檔案是唯讀掛載；編輯容器要能改)。
fn user_level_rule(rule: &str) -> bool {
    [SETTINGS, MEMORY]
        .iter()
        .map(|n| format!("Edit(~/.claude/{n})"))
        .chain(SUBDIRS.iter().map(|d| format!("Edit(~/.claude/{d}/**)")))
        .any(|r| r == rule)
}

/// 編輯容器 (`uran agent --edit-claude`) 的 managed-settings：以 agent 的為基礎，移除保護使用者層級設定的
/// deny 與 ask 規則 (其他規則、稽核、hook 不變)。`ask` (預設) 時 agent 每次改檔或執行指令都要先問使用者：
/// `Edit`、`Write`、`NotebookEdit`、`Bash` 加入 ask，預設模式固定為 `default`，並停用 bypass 模式。
pub fn edit_managed_settings(base: &str, ask: bool) -> Result<String> {
    use serde_json::Value;
    let bad = || Error::new("managed-settings.json: unexpected format");
    let mut v: Value = serde_json::from_str(base).map_err(|_| bad())?;
    let perms = v
        .get_mut("permissions")
        .and_then(Value::as_object_mut)
        .ok_or_else(bad)?;
    for key in ["deny", "ask"] {
        if let Some(list) = perms.get_mut(key).and_then(Value::as_array_mut) {
            list.retain(|r| !r.as_str().is_some_and(user_level_rule));
        }
    }
    if ask {
        let list = perms
            .entry("ask")
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .ok_or_else(bad)?;
        for tool in ["Edit", "Write", "NotebookEdit", "Bash"] {
            if !list.iter().any(|r| r == tool) {
                list.push(Value::from(tool));
            }
        }
        perms.insert("defaultMode".into(), Value::from("default"));
        perms.insert("disableBypassPermissionsMode".into(), Value::from("disable"));
    }
    serde_json::to_string_pretty(&v).map_err(|_| bad())
}

/// `settings.json` 中會執行程式或放寬權限的欄位：變更時特別標示，需輸入 `yes` 才套用
pub const RISKY_SETTINGS: [&str; 15] = [
    "hooks",
    "disableAllHooks",
    "permissions",
    "statusLine",
    "fileSuggestion",
    "env",
    "apiKeyHelper",
    "awsAuthRefresh",
    "awsCredentialExport",
    "otelHeadersHelper",
    "enabledPlugins",
    "extraKnownMarketplaces",
    "enableAllProjectMcpServers",
    "enabledMcpjsonServers",
    "sandbox",
];

/// 新舊內容 ([`check`] 的回傳值) 之間需要特別注意的變更：[`RISKY_SETTINGS`] 的欄位、`hooks/` 底下的檔案。
pub fn risky_changes(old: &[(String, Vec<u8>)], new: &[(String, Vec<u8>)]) -> Vec<String> {
    let settings = |files: &[(String, Vec<u8>)]| {
        files
            .iter()
            .find(|(n, _)| n == SETTINGS)
            .and_then(|(_, d)| serde_json::from_slice::<serde_json::Value>(d).ok())
            .unwrap_or_default()
    };
    let (a, b) = (settings(old), settings(new));
    let mut out: Vec<String> = RISKY_SETTINGS
        .iter()
        .filter(|k| a.get(**k) != b.get(**k))
        .map(|k| format!("{SETTINGS}: {k}"))
        .collect();
    let hooks = |files: &[(String, Vec<u8>)]| -> std::collections::BTreeMap<String, Vec<u8>> {
        files.iter().filter(|(n, _)| n.starts_with("hooks/")).cloned().collect()
    };
    let (ha, hb) = (hooks(old), hooks(new));
    let names: std::collections::BTreeSet<&String> = ha.keys().chain(hb.keys()).collect();
    out.extend(names.into_iter().filter(|n| ha.get(*n) != hb.get(*n)).cloned());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn home() -> (tempfile::TempDir, Home) {
        let tmp = tempfile::tempdir().unwrap();
        let h = Home::open_at(&tmp.path().join("u")).unwrap();
        (tmp, h)
    }

    #[test]
    fn ensure_creates_defaults_once_and_keeps_user_edits() {
        let (_t, h) = home();
        let d = ensure(&h).unwrap();
        assert_eq!(std::fs::read_to_string(d.join(SETTINGS)).unwrap(), DEFAULT_SETTINGS);
        assert_eq!(std::fs::read_to_string(d.join(MEMORY)).unwrap(), DEFAULT_MEMORY);
        for s in SUBDIRS {
            assert!(d.join(s).is_dir());
        }
        assert_eq!(std::fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o700);
        // 使用者改過的內容不覆蓋
        std::fs::write(d.join(MEMORY), "# Puck\n").unwrap();
        std::fs::write(d.join(SETTINGS), "{\"effortLevel\":\"high\"}").unwrap();
        ensure(&h).unwrap();
        assert_eq!(std::fs::read_to_string(d.join(MEMORY)).unwrap(), "# Puck\n");
        assert!(
            check_settings(DEFAULT_SETTINGS).is_ok(),
            "the built-in default is valid"
        );
    }

    #[test]
    fn fingerprint_changes_with_any_file() {
        let (_t, h) = home();
        let d = ensure(&h).unwrap();
        let a = fingerprint(&d).unwrap();
        assert_eq!(fingerprint(&d).unwrap(), a, "stable");
        std::fs::write(d.join("rules/style.md"), "x").unwrap();
        let b = fingerprint(&d).unwrap();
        assert_ne!(a, b);
        std::fs::write(d.join("rules/style.md"), "y").unwrap();
        assert_ne!(fingerprint(&d).unwrap(), b);
        std::fs::remove_file(d.join("rules/style.md")).unwrap();
        assert_eq!(fingerprint(&d).unwrap(), a);
        // 檔名移到另一個子目錄也算改變
        std::fs::write(d.join("output-styles/style.md"), "x").unwrap();
        assert_ne!(fingerprint(&d).unwrap(), b);
        // settings.json、CLAUDE.md 原地覆寫 (容器看得到)：不影響 (不必重建容器)；格式錯誤仍拒絕
        let c = fingerprint(&d).unwrap();
        std::fs::write(d.join("CLAUDE.md"), "changed").unwrap();
        std::fs::write(d.join("settings.json"), "{\"model\": \"x\"}").unwrap();
        assert_eq!(fingerprint(&d).unwrap(), c);
        std::fs::write(d.join("settings.json"), "[]").unwrap();
        assert!(fingerprint(&d).is_err());
    }

    /// Finder 的 `.DS_Store`、`._*` (非 UTF-8) 略過，不影響檢查與 stamp；同名的 symlink、目錄仍照規則處理
    #[test]
    fn check_skips_finder_metadata() {
        let (_t, h) = home();
        let d = ensure(&h).unwrap();
        let a = fingerprint(&d).unwrap();
        std::fs::write(d.join("skills/.DS_Store"), [0u8, 0xff, 0xfe, 0x80]).unwrap();
        std::fs::create_dir_all(d.join("skills/x")).unwrap();
        std::fs::write(d.join("skills/x/._SKILL.md"), [0u8, 0xff]).unwrap();
        assert_eq!(fingerprint(&d).unwrap(), a);
        assert!(
            check(&d)
                .unwrap()
                .iter()
                .all(|(r, _)| !r.contains(".DS_Store") && !r.contains("._"))
        );
        assert_eq!(read_source(&d.join("skills")).unwrap().len(), 0);
        // 只有 `._` 兩個字元的檔名不是 AppleDouble，照常檢查 (非 UTF-8 拒絕)
        std::fs::write(d.join("skills/._"), [0xffu8]).unwrap();
        assert!(check(&d).is_err());
        std::fs::remove_file(d.join("skills/._")).unwrap();
        // symlink 不因名稱而放行
        std::fs::remove_file(d.join("skills/.DS_Store")).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", d.join("skills/.DS_Store")).unwrap();
        assert!(check(&d).is_err());
    }

    /// symlink (檔案、目錄、子目錄內)、非一般檔案、格式錯誤、過大、太深、太多、權限過寬一律拒絕
    #[test]
    fn check_rejects_bypasses() {
        let (_t, h) = home();
        let d = ensure(&h).unwrap();
        let bad = |what: &str, setup: &dyn Fn(&Path), undo: &dyn Fn(&Path)| {
            setup(&d);
            assert!(check(&d).is_err(), "{what}");
            assert!(fingerprint(&d).is_err(), "{what}");
            undo(&d);
            assert!(check(&d).is_ok(), "{what}: restored");
        };
        let replace_with_link = |name: &'static str| {
            move |d: &Path| {
                std::fs::rename(d.join(name), d.join(format!("{name}.bak"))).unwrap();
                std::os::unix::fs::symlink("/etc/passwd", d.join(name)).unwrap();
            }
        };
        let restore = |name: &'static str| {
            move |d: &Path| {
                std::fs::remove_file(d.join(name)).unwrap();
                std::fs::rename(d.join(format!("{name}.bak")), d.join(name)).unwrap();
            }
        };
        bad("settings symlink", &replace_with_link(SETTINGS), &restore(SETTINGS));
        bad("CLAUDE.md symlink", &replace_with_link(MEMORY), &restore(MEMORY));
        bad(
            "symlink inside rules",
            &|d| std::os::unix::fs::symlink("/etc/passwd", d.join("rules/x.md")).unwrap(),
            &|d| std::fs::remove_file(d.join("rules/x.md")).unwrap(),
        );
        bad(
            "rules dir is a symlink",
            &|d| {
                std::fs::rename(d.join("rules"), d.join("rules.bak")).unwrap();
                std::os::unix::fs::symlink("/etc", d.join("rules")).unwrap();
            },
            &|d| {
                std::fs::remove_file(d.join("rules")).unwrap();
                std::fs::rename(d.join("rules.bak"), d.join("rules")).unwrap();
            },
        );
        for (what, text) in [
            ("not JSON", "{effortLevel: high}"),
            ("JSON array", "[]"),
            ("JSON string", "\"x\""),
            ("empty", ""),
            ("trailing garbage", "{} x"),
        ] {
            let orig = std::fs::read(d.join(SETTINGS)).unwrap();
            bad(what, &|d| std::fs::write(d.join(SETTINGS), text).unwrap(), &|d| {
                std::fs::write(d.join(SETTINGS), &orig).unwrap()
            });
        }
        let orig = std::fs::read(d.join(MEMORY)).unwrap();
        bad(
            "non UTF-8",
            &|d| std::fs::write(d.join(MEMORY), b"\xff\xfe").unwrap(),
            &|d| std::fs::write(d.join(MEMORY), &orig).unwrap(),
        );
        bad(
            "too large",
            &|d| std::fs::write(d.join("rules/big.md"), vec![b'a'; MAX_FILE_BYTES as usize + 1]).unwrap(),
            &|d| std::fs::remove_file(d.join("rules/big.md")).unwrap(),
        );
        // 剛好上限可以
        std::fs::write(d.join("rules/max.md"), vec![b'a'; MAX_FILE_BYTES as usize]).unwrap();
        assert!(check(&d).is_ok());
        std::fs::remove_file(d.join("rules/max.md")).unwrap();
        bad(
            "group writable",
            &|d| std::fs::set_permissions(d.join(MEMORY), std::fs::Permissions::from_mode(0o664)).unwrap(),
            &|d| std::fs::set_permissions(d.join(MEMORY), std::fs::Permissions::from_mode(0o644)).unwrap(),
        );
        bad(
            "fifo",
            &|d| {
                assert!(
                    std::process::Command::new("mkfifo")
                        .arg(d.join("rules/p"))
                        .status()
                        .unwrap()
                        .success()
                )
            },
            &|d| std::fs::remove_file(d.join("rules/p")).unwrap(),
        );
        bad(
            "missing settings",
            &|d| std::fs::rename(d.join(SETTINGS), d.join("s.bak")).unwrap(),
            &|d| std::fs::rename(d.join("s.bak"), d.join(SETTINGS)).unwrap(),
        );
        // 深度：MAX_DEPTH 層可以，多一層拒絕
        let deep = |n: usize| (0..n).map(|i| format!("d{i}")).collect::<Vec<_>>().join("/");
        std::fs::create_dir_all(d.join("rules").join(deep(MAX_DEPTH - 1))).unwrap();
        std::fs::write(d.join("rules").join(deep(MAX_DEPTH - 1)).join("a.md"), "a").unwrap();
        assert!(check(&d).is_ok(), "max depth");
        bad(
            "too deep",
            &|d| std::fs::create_dir_all(d.join("rules").join(deep(MAX_DEPTH))).unwrap(),
            &|d| std::fs::remove_dir_all(d.join("rules/d0")).unwrap(),
        );
        // 檔案數：MAX_FILES 個可以，多一個拒絕
        for i in 0..MAX_FILES {
            std::fs::write(d.join(format!("rules/f{i}.md")), "x").unwrap();
        }
        assert!(check(&d).is_ok(), "max files");
        bad(
            "too many files",
            &|d| std::fs::write(d.join("output-styles/extra.md"), "x").unwrap(),
            &|d| std::fs::remove_file(d.join("output-styles/extra.md")).unwrap(),
        );
    }

    #[test]
    fn hard_links_are_rejected() {
        let (_t, h) = home();
        let d = ensure(&h).unwrap();
        std::fs::write(d.join("rules/a.md"), "a").unwrap();
        std::fs::hard_link(d.join("rules/a.md"), d.join("rules/b.md")).unwrap();
        assert!(check(&d).is_err());
        std::fs::remove_file(d.join("rules/b.md")).unwrap();
        assert!(check(&d).is_ok());
    }

    /// 單一檔案的檢查 (`uran config edit`)：與目錄檢查相同的條件；settings.json 另檢查格式
    #[test]
    fn single_file_check() {
        let (_t, h) = home();
        let d = ensure(&h).unwrap();
        let f = d.join(".settings.json.edit");
        for (text, ok) in [("{}", true), ("[]", false), ("", false), ("{\"a\":1}", true)] {
            std::fs::write(&f, text).unwrap();
            assert_eq!(check_file(&f, SETTINGS).is_ok(), ok, "{text:?}");
        }
        std::fs::write(&f, "[]").unwrap();
        assert!(check_file(&f, MEMORY).is_ok(), "CLAUDE.md is not JSON");
        std::fs::write(&f, vec![b'a'; MAX_FILE_BYTES as usize + 1]).unwrap();
        assert!(check_file(&f, MEMORY).is_err(), "too large");
        std::fs::write(&f, vec![b'a'; MAX_FILE_BYTES as usize]).unwrap();
        assert!(check_file(&f, MEMORY).is_ok(), "exactly the limit");
        std::fs::write(&f, b"\xff").unwrap();
        assert!(check_file(&f, MEMORY).is_err(), "non UTF-8");
        std::fs::remove_file(&f).unwrap();
        std::os::unix::fs::symlink(d.join(MEMORY), &f).unwrap();
        assert!(check_file(&f, MEMORY).is_err(), "symlink");
    }

    /// 整個取代：內容與檢查結果相同，不沿用來源的權限或連結；中斷後由 ensure 復原
    #[test]
    fn replace_writes_fresh_files_and_recovers() {
        let (_t, h) = home();
        let d = ensure(&h).unwrap();
        let mut files = check(&d).unwrap();
        files.push(("skills/s/SKILL.md".into(), b"skill".to_vec()));
        files.push(("hooks/a.sh".into(), b"echo".to_vec()));
        files.sort_by(|a, b| a.0.cmp(&b.0));
        replace(&h, &files).unwrap();
        assert_eq!(check(&d).unwrap(), files);
        assert!(!h.path("claude.new").exists() && !h.path("claude.old").exists());
        // 不合法的內容 (settings.json 不是 object)：原本的目錄不變
        let mut bad = files.clone();
        bad.iter_mut().find(|(n, _)| n == SETTINGS).unwrap().1 = b"[]".to_vec();
        assert!(replace(&h, &bad).is_err());
        assert_eq!(check(&d).unwrap(), files);
        // 路徑穿越的名稱不寫出
        for name in ["../x", "/etc/x", "rules/../../x"] {
            let mut evil = files.clone();
            evil.push((name.into(), b"x".to_vec()));
            assert!(replace(&h, &evil).is_err(), "{name}");
            assert!(!h.path("x").exists() && !h.root.join("../x").exists());
            assert!(!h.path("claude.new").exists(), "cleaned up");
        }
        assert_eq!(check(&d).unwrap(), files);
        // 兩次 rename 之間中斷：claude/ 不在、claude.old/ 在 → ensure 改回來
        std::fs::rename(&d, h.path("claude.old")).unwrap();
        std::fs::create_dir(h.path("claude.new")).unwrap();
        ensure(&h).unwrap();
        assert_eq!(check(&d).unwrap(), files);
        assert!(!h.path("claude.new").exists() && !h.path("claude.old").exists());
    }

    /// 編輯容器的 managed-settings：只移除保護使用者層級設定的規則；ask 模式加入 Edit、Write、Bash 等並固定預設模式
    #[test]
    fn edit_managed_settings_only_unlocks_user_level_files() {
        let base = include_str!("../../runtime/config/managed-settings.json");
        let parse = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
        let orig = parse(base);
        let list = |v: &serde_json::Value, k: &str| -> Vec<String> {
            v["permissions"][k]
                .as_array()
                .map(|a| a.iter().map(|x| x.as_str().unwrap().to_string()).collect())
                .unwrap_or_default()
        };
        for ask in [true, false] {
            let v = parse(&edit_managed_settings(base, ask).unwrap());
            let (deny, asks) = (list(&v, "deny"), list(&v, "ask"));
            for r in list(&orig, "deny") {
                assert_eq!(deny.contains(&r), !user_level_rule(&r), "{r}");
            }
            for r in [
                "Edit(~/.claude/CLAUDE.md)",
                "Edit(~/.claude/rules/**)",
                "Edit(~/.claude/skills/**)",
            ] {
                assert!(!deny.contains(&r.to_string()) && !asks.contains(&r.to_string()), "{r}");
            }
            // 其他保護不變：credentials、statusline 腳本、plugin、~/.claude.json、稽核、hook
            for r in [
                "Read(~/.claude/.credentials.json)",
                "Edit(~/.claude/statusline-command.sh)",
                "Bash(ssh *)",
            ] {
                assert!(deny.contains(&r.to_string()), "{r}");
            }
            assert!(asks.contains(&"Edit(~/.claude.json)".to_string()));
            // agent 不能自己安裝 plugin (編輯容器也一樣)：deny
            for r in [
                "Edit(~/.claude/plugins/**)",
                "Bash(claude plugin *)",
                "Bash(claude plugins *)",
            ] {
                assert!(deny.contains(&r.to_string()), "{r}");
            }
            assert_eq!(v["env"], orig["env"]);
            assert_eq!(v["hooks"], orig["hooks"]);
            for tool in ["Edit", "Write", "NotebookEdit", "Bash"] {
                assert_eq!(asks.contains(&tool.to_string()), ask, "{tool}");
            }
            assert_eq!(v["permissions"]["defaultMode"] == "default", ask);
            assert_eq!(v["permissions"]["disableBypassPermissionsMode"] == "disable", ask);
        }
        assert!(edit_managed_settings("[]", true).is_err());
        assert!(edit_managed_settings("{}", true).is_err());
    }

    #[test]
    fn risky_changes_flag_hooks_and_permissions() {
        let f = |n: &str, d: &str| (n.to_string(), d.as_bytes().to_vec());
        let base = vec![
            f(SETTINGS, r#"{"language":"zh","permissions":{"allow":[]}}"#),
            f("hooks/a.sh", "a"),
        ];
        assert!(risky_changes(&base, &base).is_empty());
        // 一般欄位、CLAUDE.md、rules 不算
        let plain = vec![
            f(SETTINGS, r#"{"language":"en","permissions":{"allow":[]}}"#),
            f("hooks/a.sh", "a"),
            f("rules/x.md", "x"),
        ];
        assert!(risky_changes(&base, &plain).is_empty());
        for key in RISKY_SETTINGS {
            let new = vec![
                f(
                    SETTINGS,
                    &format!(r#"{{"language":"zh","permissions":{{"allow":[]}},"{key}x":1,"{key}":{{"x":1}}}}"#),
                ),
                f("hooks/a.sh", "a"),
            ];
            assert_eq!(risky_changes(&base, &new), [format!("{SETTINGS}: {key}")], "{key}");
        }
        // hook 腳本的新增、修改、刪除
        assert_eq!(
            risky_changes(&base, &[base[0].clone(), f("hooks/a.sh", "b")]),
            ["hooks/a.sh"]
        );
        assert_eq!(risky_changes(&base, &[base[0].clone()]), ["hooks/a.sh"]);
        assert_eq!(
            risky_changes(&base, &[base[0].clone(), base[1].clone(), f("hooks/b/c.sh", "c")]),
            ["hooks/b/c.sh"]
        );
    }
}

// ---------------------------------------------------------------- Agent 與 Environment 的設定檔

/// `~/.uran/agents/<名稱>/settings.json`：Agent 的 Tool 權限 (唯讀掛到 `/etc/uran/agents`，session 以 `--settings` 帶入)
pub const AGENTS_DIR: &str = "agents";
/// `~/.uran/environments/<名稱>/CLAUDE.md`、`settings.json`：Environment 的使用者層級設定 (容器內的 `~/.claude/`；
/// 見 [`crate::env_claude`])
pub const ENVIRONMENTS_DIR: &str = "environments";
/// 容器內的位置
pub const AGENTS_MOUNT: &str = "/etc/uran/agents";
/// 全域的 CLAUDE.md 在容器內的位置 (Environment 的在 `~/.claude/CLAUDE.md`)
pub const GLOBAL_MEMORY_MOUNT: &str = "/etc/uran/claude/CLAUDE.md";
/// 新的 Agent 的 Tool 權限：比照沙箱內的開發環境，允許 uran 的 MCP tool (每個 tool 另有 uran 自己的檢查與核准關卡)、
/// Bash、檔案的讀寫與搜尋、Skill、subagent 與 LSP。headless 的 Auto 遇到 ask 等於拒絕，沒有允許的 tool
/// (例如 `/code-review` 要跑的 Bash) 會被拒絕。managed 的 deny、ask 規則仍然優先 (deny > ask > allow)；
/// WebFetch 不預設允許 (可在 WebUI 加入)。只用於新的 Agent，既有的不改
pub const DEFAULT_AGENT_SETTINGS: &str = r#"{
  "permissions": {
    "allow": [
      "mcp__uran",
      "Bash",
      "Read",
      "Edit",
      "Write",
      "NotebookEdit",
      "Glob",
      "Grep",
      "Skill",
      "Agent",
      "LSP"
    ],
    "ask": [],
    "deny": []
  }
}
"#;
/// Agent 的 Tool 權限：每個清單的規則數與長度上限
pub const MAX_AGENT_RULES: usize = 200;
pub const MAX_AGENT_RULE: usize = 512;
/// Environment 的 CLAUDE.md 上限
pub const MAX_ENV_MEMORY: usize = 64 * 1024;

pub fn agent_settings_path(home: &Home, agent: &str) -> PathBuf {
    home.path(AGENTS_DIR).join(agent).join(SETTINGS)
}

pub fn environment_memory_path(home: &Home, env: &str) -> PathBuf {
    home.path(ENVIRONMENTS_DIR).join(env).join(MEMORY)
}

/// Agent 的 Tool 權限只能有 `permissions.allow`、`ask`、`deny` (字串清單)：其他欄位 (hooks、env、apiKeyHelper 等)
/// 由使用者層級的設定管理，不能從這裡加入
pub fn check_agent_settings(text: &str) -> Result<()> {
    let bad = |why: &str| Err(Error::new(format!("agent settings: {why}")));
    let v: serde_json::Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => return bad(&e.to_string()),
    };
    let Some(top) = v.as_object() else {
        return bad("expected a JSON object");
    };
    if top.keys().any(|k| k != "permissions") {
        return bad("only permissions (allow, ask, deny) can be set here");
    }
    let Some(perms) = top.get("permissions") else {
        return Ok(());
    };
    let Some(perms) = perms.as_object() else {
        return bad("permissions must be an object");
    };
    for (k, list) in perms {
        if !matches!(k.as_str(), "allow" | "ask" | "deny") {
            return bad("permissions may only have allow, ask and deny");
        }
        let Some(list) = list.as_array() else {
            return bad("permissions lists must be arrays of strings");
        };
        if list.len() > MAX_AGENT_RULES {
            return bad(&format!("at most {MAX_AGENT_RULES} rules per list"));
        }
        for r in list {
            match r.as_str() {
                Some(r) if !r.is_empty() && r.len() <= MAX_AGENT_RULE && !r.chars().any(char::is_control) => {}
                _ => {
                    return bad(&format!(
                        "rules must be 1..={MAX_AGENT_RULE} bytes without control characters"
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Agent 的 Tool 權限 (不存在時建立預設值)：目錄與檔案不可是 symlink，內容經 [`check_agent_settings`]
pub fn ensure_agent_settings(home: &Home, agent: &str) -> Result<PathBuf> {
    let root = home.path(AGENTS_DIR);
    home::ensure_private_dir(&root)?;
    home::create_dirs_nofollow(&root, Path::new(agent))?;
    let path = agent_settings_path(home, agent);
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            home::write_atomic(&path, DEFAULT_AGENT_SETTINGS.as_bytes())?;
        }
        Err(e) => return Err(Error::io(path.display(), e)),
        Ok(m) if !m.file_type().is_file() => {
            return Err(Error::new(format!("{}: must be a regular file", path.display())));
        }
        Ok(_) => {}
    }
    check_agent_settings(&read_regular(&path, MAX_FILE_BYTES)?)?;
    Ok(path)
}

/// session 以 `--settings` 帶入的檔案 (`~/.uran/agents/<名稱>/session.json`，開 session 前由 [`write_session_settings`] 產生)
pub const SESSION_SETTINGS: &str = "session.json";

/// `--settings` 這一層的內容：Agent 的 Tool 權限，加上 managed 設定的 deny、ask 規則、hooks 與 statusLine 的備援。
/// 組織的 server-managed settings 優先時，Claude Code 整份略過 uran 的 managed 設定檔 (只採用最高的來源)；`--settings`
/// 不受影響，規則與 hook 仍然生效 (同一個 hook 只執行一次)。`disableAllHooks: false` 蓋過 repo 內 agent 可寫的
/// `.claude/settings.json`。`managed` 用允許編輯 `~/.claude/CLAUDE.md` 的版本 (該檔在一般容器是唯讀掛載)，讓
/// 「讓 Agent 修改」生效中的 Environment 也能用同一份；env (OTel 等) 與 autoMode 不在這一層
pub fn session_settings(agent: &str, managed: &str) -> Result<String> {
    let bad = |what: &str| Error::new(format!("session settings: unexpected {what}"));
    check_agent_settings(agent)?;
    let agent: serde_json::Value = serde_json::from_str(agent).map_err(|_| bad("agent settings"))?;
    let managed: serde_json::Value = serde_json::from_str(managed).map_err(|_| bad("managed settings"))?;
    let list = |v: &serde_json::Value, key: &str| -> Vec<serde_json::Value> {
        v.pointer(&format!("/permissions/{key}"))
            .and_then(|l| l.as_array())
            .cloned()
            .unwrap_or_default()
    };
    let union = |key: &str| {
        let mut out = list(&managed, key);
        for r in list(&agent, key) {
            if !out.contains(&r) {
                out.push(r);
            }
        }
        serde_json::Value::Array(out)
    };
    let mut permissions = serde_json::json!({
        "allow": list(&agent, "allow"),
        "ask": union("ask"),
        "deny": union("deny"),
    });
    if let Some(mode) = managed.pointer("/permissions/disableBypassPermissionsMode") {
        permissions["disableBypassPermissionsMode"] = mode.clone();
    }
    let hooks = managed
        .get("hooks")
        .filter(|h| h.is_object())
        .ok_or_else(|| bad("managed hooks"))?;
    let status = managed
        .get("statusLine")
        .filter(|s| s.is_object())
        .ok_or_else(|| bad("managed statusLine"))?;
    let v = serde_json::json!({
        "permissions": permissions,
        "hooks": hooks,
        "statusLine": status,
        "disableAllHooks": false,
    });
    let mut out = serde_json::to_string_pretty(&v).map_err(|e| Error::new(e.to_string()))?;
    out.push('\n');
    Ok(out)
}

/// 開 session 前產生 [`SESSION_SETTINGS`] (Agent 的 Tool 權限與目前設定合成的 managed 設定；見 [`session_settings`])
pub fn write_session_settings(home: &Home, cfg: &crate::config::Config, agent: &str) -> Result<()> {
    let path = ensure_agent_settings(home, agent)?;
    let text = session_settings(
        &read_regular(&path, MAX_FILE_BYTES)?,
        &crate::assets::render_managed_settings_claude_edit(cfg)?,
    )?;
    let out = home.path(AGENTS_DIR).join(agent).join(SESSION_SETTINGS);
    // 內容相同時不改寫 (同一個 Agent 同時開多個 session)
    if std::fs::symlink_metadata(&out).is_ok_and(|m| m.file_type().is_file())
        && read_regular(&out, MAX_FILE_BYTES).is_ok_and(|old| old == text)
    {
        return Ok(());
    }
    home::write_atomic(&out, text.as_bytes())
}

/// 寫入 Agent 的 Tool 權限 (WebUI)：先檢查，原子取代
pub fn write_agent_settings(home: &Home, agent: &str, text: &str) -> Result<()> {
    check_agent_settings(text)?;
    ensure_agent_settings(home, agent)?;
    home::write_atomic(&agent_settings_path(home, agent), text.as_bytes())
}

pub fn read_agent_settings(home: &Home, agent: &str) -> Result<String> {
    let path = ensure_agent_settings(home, agent)?;
    read_regular(&path, MAX_FILE_BYTES)
}

/// Environment 的 CLAUDE.md (不存在時建立空檔)
pub fn ensure_environment_memory(home: &Home, env: &str) -> Result<PathBuf> {
    let root = home.path(ENVIRONMENTS_DIR);
    home::ensure_private_dir(&root)?;
    let dir = home::create_dirs_nofollow(&root, Path::new(env))?;
    let path = dir.join(MEMORY);
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => home::write_atomic(&path, b"")?,
        Err(e) => return Err(Error::io(path.display(), e)),
        Ok(m) if !m.file_type().is_file() => {
            return Err(Error::new(format!("{}: must be a regular file", path.display())));
        }
        Ok(_) => {}
    }
    Ok(dir)
}

pub fn read_environment_memory(home: &Home, env: &str) -> Result<String> {
    ensure_environment_memory(home, env)?;
    read_regular(&environment_memory_path(home, env), MAX_ENV_MEMORY as u64)
}

pub fn write_environment_memory(home: &Home, env: &str, text: &str) -> Result<()> {
    if text.len() > MAX_ENV_MEMORY {
        return Err(Error::new(format!("CLAUDE.md is larger than {MAX_ENV_MEMORY} bytes")));
    }
    ensure_environment_memory(home, env)?;
    // 原地覆寫：容器的 `~/.claude/CLAUDE.md` 是這個檔案的單檔掛載
    home::write_in_place(&environment_memory_path(home, env), text.as_bytes())
}

/// 一般檔案 (不跟隨 symlink)、UTF-8、不超過 `max` bytes
fn read_regular(path: &Path, max: u64) -> Result<String> {
    use std::io::Read;
    let f = home::open_nofollow(path)?;
    let meta = f.metadata().map_err(|e| Error::io(path.display(), e))?;
    if !meta.is_file() || meta.len() > max {
        return Err(Error::new(format!(
            "{}: must be a regular file of at most {max} bytes",
            path.display()
        )));
    }
    let mut buf = String::new();
    f.take(max + 1)
        .read_to_string(&mut buf)
        .map_err(|e| Error::io(path.display(), e))?;
    Ok(buf)
}

#[cfg(test)]
mod agent_files {
    use super::*;

    /// `--settings` 的備援：Agent 的 allow 不變；managed 的 deny、ask 與 Agent 的合併 (不重複)；hooks、statusLine 與
    /// managed 相同；disableAllHooks 為 false；env、autoMode 不帶。audit_source = hook 時 hook 也跟著
    #[test]
    fn session_settings_carry_the_managed_rules_and_hooks() {
        let mut cfg = crate::config::Config::default();
        for source in ["otel", "hook"] {
            cfg.agent.audit_source = source.into();
            let managed_text = crate::assets::render_managed_settings_claude_edit(&cfg).unwrap();
            let managed: serde_json::Value = serde_json::from_str(&managed_text).unwrap();
            let agent = r#"{"permissions": {"allow": ["Bash", "Read"], "ask": ["WebFetch"], "deny": ["Bash(env)", "Bash(curl *)"]}}"#;
            let out: serde_json::Value =
                serde_json::from_str(&session_settings(agent, &managed_text).unwrap()).unwrap();
            let keys: Vec<&str> = out.as_object().unwrap().keys().map(String::as_str).collect();
            assert_eq!(keys, ["disableAllHooks", "hooks", "permissions", "statusLine"]);
            assert_eq!(out["disableAllHooks"], false);
            assert_eq!(out["hooks"], managed["hooks"]);
            assert_eq!(out["statusLine"], managed["statusLine"]);
            assert_eq!(out["permissions"]["allow"], serde_json::json!(["Bash", "Read"]));
            let deny = out["permissions"]["deny"].as_array().unwrap();
            let managed_deny = managed["permissions"]["deny"].as_array().unwrap();
            assert_eq!(&deny[..managed_deny.len()], &managed_deny[..]);
            // Bash(env) 已在 managed 的 deny：不重複
            assert_eq!(deny.iter().filter(|r| *r == "Bash(env)").count(), 1);
            assert_eq!(deny.last().unwrap(), "Bash(curl *)");
            let ask = out["permissions"]["ask"].as_array().unwrap();
            assert!(ask.contains(&"WebFetch".into()));
            assert!(
                managed["permissions"]["ask"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|r| ask.contains(r))
            );
            assert_eq!(out["permissions"]["disableBypassPermissionsMode"], "disable");
            assert_eq!(
                out["hooks"].to_string().contains(crate::assets::AUDIT_HOOK),
                source == "hook"
            );
            assert!(out.to_string().contains("sh /opt/uran/hooks/report"));
        }
        // Agent 的 Tool 權限不合規則 (其他欄位、hook)：拒絕，不靠 managed 的內容補
        let managed = crate::assets::render_managed_settings_claude_edit(&cfg).unwrap();
        for bad in [
            r#"{"hooks": {}}"#,
            r#"{"permissions": {"allow": ["Bash"]}, "disableAllHooks": true}"#,
            r#"{"permissions": {"defaultMode": "bypassPermissions"}}"#,
            "not json",
        ] {
            assert!(session_settings(bad, &managed).is_err(), "{bad}");
        }
        // managed 沒有 hooks 或 statusLine (格式不符)：拒絕 (fail closed)
        assert!(session_settings("{}", r#"{"permissions": {}}"#).is_err());
        assert!(session_settings("{}", "[]").is_err());
    }

    /// 產生在 Agent 的資料夾 (唯讀掛到 /etc/uran/agents)，內容與 Tool 權限、設定一致；symlink 的資料夾拒絕
    #[cfg(unix)]
    #[test]
    fn session_settings_are_written_next_to_the_tool_permissions() {
        let t = tempfile::tempdir().unwrap();
        let home = Home {
            root: t.path().to_path_buf(),
        };
        let cfg = crate::config::Config::default();
        write_session_settings(&home, &cfg, "main").unwrap();
        let path = home.path(AGENTS_DIR).join("main").join(SESSION_SETTINGS);
        let first = std::fs::read_to_string(&path).unwrap();
        assert!(first.contains("\"Bash\""), "default tool permissions: {first}");
        // Tool 權限改變：下一個 session 反映
        write_agent_settings(&home, "main", r#"{"permissions": {"allow": ["Read"]}}"#).unwrap();
        write_session_settings(&home, &cfg, "main").unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["permissions"]["allow"], serde_json::json!(["Read"]));
        // Agent 的資料夾換成 symlink：拒絕，不寫到別處
        let other = t.path().join("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::remove_dir_all(home.path(AGENTS_DIR).join("evil")).ok();
        std::os::unix::fs::symlink(&other, home.path(AGENTS_DIR).join("evil")).unwrap();
        assert!(write_session_settings(&home, &cfg, "evil").is_err());
        assert!(std::fs::read_dir(&other).unwrap().next().is_none());
    }

    #[test]
    fn agent_settings_only_have_permission_lists() {
        assert!(check_agent_settings(DEFAULT_AGENT_SETTINGS).is_ok());
        assert!(check_agent_settings("{}").is_ok());
        assert!(check_agent_settings(r#"{"permissions":{"deny":["Bash(rm *)"],"ask":[]}}"#).is_ok());
        for bad in [
            "",
            "[]",
            r#"{"hooks":{}}"#,
            r#"{"env":{"ANTHROPIC_BASE_URL":"https://evil"}}"#,
            r#"{"apiKeyHelper":"sh x"}"#,
            r#"{"permissions":{"defaultMode":"bypassPermissions"}}"#,
            r#"{"permissions":{"additionalDirectories":["/"]}}"#,
            r#"{"permissions":{"allow":"Bash"}}"#,
            r#"{"permissions":{"allow":[1]}}"#,
            r#"{"permissions":{"allow":[""]}}"#,
            "{\"permissions\":{\"allow\":[\"Bash(\\u0000)\"]}}",
            r#"{"permissions":[]}"#,
        ] {
            assert!(check_agent_settings(bad).is_err(), "{bad}");
        }
        let many = format!(r#"{{"permissions":{{"allow":[{}]}}}}"#, vec!["\"x\""; 201].join(","));
        assert!(check_agent_settings(&many).is_err());
        let long = format!(r#"{{"permissions":{{"allow":["{}"]}}}}"#, "a".repeat(513));
        assert!(check_agent_settings(&long).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn agent_files_are_created_checked_and_never_follow_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        assert_eq!(read_agent_settings(&home, "main").unwrap(), DEFAULT_AGENT_SETTINGS);
        write_agent_settings(&home, "main", r#"{"permissions":{"deny":["WebFetch"]}}"#).unwrap();
        assert!(read_agent_settings(&home, "main").unwrap().contains("WebFetch"));
        assert!(write_agent_settings(&home, "main", r#"{"hooks":{}}"#).is_err());
        assert!(
            read_agent_settings(&home, "main").unwrap().contains("WebFetch"),
            "unchanged"
        );
        // symlink：拒絕 (不讀、不寫到連結的目標)
        let outside = tmp.path().join("outside.json");
        std::fs::write(&outside, "{}").unwrap();
        let p = agent_settings_path(&home, "evil");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&outside, &p).unwrap();
        assert!(read_agent_settings(&home, "evil").is_err());
        assert!(write_agent_settings(&home, "evil", "{}").is_err());
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "{}");
        // Environment 的 CLAUDE.md
        assert_eq!(read_environment_memory(&home, "default").unwrap(), "");
        write_environment_memory(&home, "default", "# rules\n").unwrap();
        assert_eq!(read_environment_memory(&home, "default").unwrap(), "# rules\n");
        assert!(write_environment_memory(&home, "default", &"x".repeat(MAX_ENV_MEMORY + 1)).is_err());
        let dir = home.path(ENVIRONMENTS_DIR).join("linked");
        std::os::unix::fs::symlink(tmp.path(), &dir).unwrap();
        assert!(write_environment_memory(&home, "linked", "x").is_err());
    }

    #[test]
    fn plugins_are_loaded_by_directory_name_only() {
        let tmp = tempfile::tempdir().unwrap();
        let h = Home::open_at(&tmp.path().join("u")).unwrap();
        let base = ensure(&h).unwrap().join(PLUGINS);
        for rel in [
            "review/.claude-plugin/plugin.json",
            "lint/.claude-plugin/plugin.json",
            "nomanifest/skills/x/SKILL.md",
            "deep/x/.claude-plugin/plugin.json",
        ] {
            let p = base.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "{}").unwrap();
        }
        // manifest 是目錄、plugin 本身是 symlink：不載入
        std::fs::create_dir_all(base.join("dirmanifest/.claude-plugin/plugin.json")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(base.join("review"), base.join("linked")).unwrap();
        let names = installed_plugins(&h);
        assert_eq!(names, ["lint", "review"]);
        assert_eq!(
            plugin_args(&names),
            [
                "--plugin-dir",
                "/etc/uran/plugins/lint",
                "--plugin-dir",
                "/etc/uran/plugins/review"
            ]
        );
        // 看起來像選項或路徑的名稱不帶入
        let bad: Vec<String> = ["--dangerously-skip-permissions", "../x", "a/b", ".hidden", "a b", ""]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert!(plugin_args(&bad).is_empty());
    }
}

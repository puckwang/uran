//! 使用者層級的 Claude Code 設定 (`~/.uran/claude/`)：由使用者在主機上編輯 (`uran config edit claude`)
//! 或在編輯容器內修改 (`uran agent --edit-claude`，結束後檢查並確認才套用)。容器內唯讀：`CLAUDE.md` 在
//! `/etc/uran/claude/CLAUDE.md`、[`SUBDIRS`] 在 `~/.claude/` 底下、[`PLUGINS`] 在 [`PLUGINS_MOUNT`]，`settings.json`
//! 合併進 Environment 的；`~/.claude/CLAUDE.md`、`settings.json` 是 Environment 的 ([`ensure_environment_memory`])。
//!
//! agent 改不到：來源在資料目錄 (agent 與 oberon 都沒有掛載)；容器內的 `~/.claude` 本身是獨立的掛載點
//! (來源 `~/.uran/agent/claude`，不在 agent home 裡)，不能改名或刪除，所以上面的唯讀掛載也搬不走；
//! 掛載配置在建立容器後以 mountinfo 驗證 (`services::verify_mounts`)。全域與安全設定屬於 managed 層
//! (`/etc/claude-code/`)，由 uran 決定，不在這裡。

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::home::{self, Home};
use uran_web_proto::text::path_key;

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

/// 每個檔案、[`TREES`] 底下的檔案總數、目錄層數 (`TREES` 本身為第 1 層) 的上限
pub const MAX_FILE_BYTES: u64 = 256 * 1024;
pub const MAX_FILES: usize = 4096;
pub const MAX_DEPTH: usize = 16;
/// `skills/`、`plugins/` 可以帶圖片、PDF、字型等資源：單檔上限較大，也可以不是 UTF-8 ([`check_content`])
pub const MAX_ASSET_BYTES: u64 = 8 * 1024 * 1024;
const ASSET_TREES: [&str; 2] = ["skills", PLUGINS];
/// 全部檔案合計的上限 (每次啟動都整個讀過)
pub const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
/// 加入來源的目錄層數上限：來源可以是整個 repo，skill 之前的路徑不算進 [`MAX_DEPTH`] ([`check_content`] 檢查安裝後的路徑)
pub const MAX_SOURCE_DEPTH: usize = 32;

const DEFAULT_SETTINGS: &str = include_str!("../../runtime/claude-defaults/settings.json");
const DEFAULT_MEMORY: &str = include_str!("../../runtime/claude-defaults/CLAUDE.md");

pub fn dir(home: &Home) -> PathBuf {
    home.path(DIR)
}

/// 建立 `~/.uran/claude/` 與缺少的檔案 (內建預設值)；已存在的檔案不覆蓋。回傳目錄並檢查內容 ([`check`])。
///
/// 都在時只讀取，不取鎖也不清除 `claude.new/`、`claude.old/` (可能是其他人的 [`replace`] 正在寫)；
/// 缺少任何一項，或有取代到一半的 `claude.next/` 時，持有 [`swap_lock`] 才復原與建立。
pub fn ensure(home: &Home) -> Result<PathBuf> {
    let dir = dir(home);
    let complete = [SETTINGS, MEMORY]
        .iter()
        .chain(&TREES)
        .all(|n| std::fs::symlink_metadata(dir.join(n)).is_ok());
    if complete && !exists(&sibling(home, NEXT)) && home::check_private(&dir, true).is_ok() && check(&dir).is_ok() {
        return Ok(dir);
    }
    // 缺少，或正在取代：等進行中的取代完成後再看
    let _lock = swap_lock(home)?;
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

/// 現在的內容 ([`ensure`] 後同 [`check`])。等進行中的 [`replace`] 完成，不會讀到換到一半的項目
pub fn read(home: &Home) -> Result<Vec<(String, Vec<u8>)>> {
    ensure(home)?;
    let _lock = swap_lock(home)?;
    recover(home)?;
    check(&dir(home))
}

/// 檢查 `~/.uran/claude/`：目錄與每個檔案都不是 symlink、擁有者為目前使用者、group/other 不可寫；
/// 檔案不超過上限且編碼符合 ([`check_content`])；`settings.json` 必須是 JSON object。回傳 (相對路徑, 內容)，依路徑排序。
/// 任何一項不符合就拒絕 (fail closed)，不改用預設值。
pub fn check(dir: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    // 舊版在 umask 002 的電腦上建立的資料夾都是這樣：一次修好，不必一個一個改
    check_all(dir).map_err(|e| match e.0.split_once(WRITABLE) {
        Some((at, _)) => Error::new(format!("{at}{WRITABLE}; run: chmod -R go-w '{}'", dir.display())),
        None => e,
    })
}

fn check_all(dir: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    check_owned(dir, true)?;
    let mut files = Vec::new();
    for name in [SETTINGS, MEMORY] {
        let path = dir.join(name);
        files.push((name.to_string(), read_file(&path)?));
    }
    let mut total = files.iter().map(|(_, d)| d.len() as u64).sum();
    for sub in TREES {
        // 舊版的資料目錄沒有 plugins/ (ensure 會建立；編輯容器的複本也可能沒有)
        if sub == PLUGINS && std::fs::symlink_metadata(dir.join(sub)).is_err() {
            continue;
        }
        walk(dir, &dir.join(sub), 1, false, &mut total, &mut files)?;
    }
    for (rel, data) in &files[2..] {
        check_content(rel, data)?;
    }
    check_size(tree_size(&files))?;
    check_settings(std::str::from_utf8(&files[0].1).unwrap_or_default())
        .map_err(|e| Error::new(format!("{}: {}", dir.join(SETTINGS).display(), e.0)))?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

/// 相對於 `~/.uran/claude/` 的路徑可以放資源檔 ([`ASSET_TREES`])
fn is_asset_path(rel: &str) -> bool {
    rel.split_once('/').is_some_and(|(tree, _)| ASSET_TREES.contains(&tree))
}

/// uran 無法把內容顯示給使用者看的檔案：不是 UTF-8，或含 NUL
pub fn is_binary(data: &[u8]) -> bool {
    data.contains(&0) || std::str::from_utf8(data).is_err()
}

/// 單一檔案安裝後的層數、大小與編碼 (`rel` 相對於 `~/.uran/claude/`)。不是 UTF-8 的檔案只能放在 [`ASSET_TREES`]，而且不能是
/// Claude Code 會讀的 `.md`、`.json` 或可直接執行的 `#!` 腳本 (也不能含 NUL)：一個壞的 byte 不能讓會載入的內容變成「無法顯示」
pub fn check_content(rel: &str, data: &[u8]) -> Result<()> {
    let name = || crate::sanitize::terminal_safe(rel);
    if rel.split('/').count() > MAX_DEPTH + 1 {
        return Err(Error::new(format!("{}: nested deeper than {MAX_DEPTH} levels", name())));
    }
    let max = if is_asset_path(rel) {
        MAX_ASSET_BYTES
    } else {
        MAX_FILE_BYTES
    };
    if data.len() as u64 > max {
        return Err(Error::new(format!("{}: larger than {} KiB", name(), max / 1024)));
    }
    let lower = path_key(rel);
    let text = !is_asset_path(rel) || lower.ends_with(".md") || lower.ends_with(".json") || data.starts_with(b"#!");
    if text && is_binary(data) {
        return Err(Error::new(format!("{}: must be UTF-8 text without NUL", name())));
    }
    Ok(())
}

/// (檔案數 (不含 `settings.json`、`CLAUDE.md`), 總 bytes)
pub fn tree_size<'a>(files: impl IntoIterator<Item = &'a (String, Vec<u8>)>) -> (usize, u64) {
    files.into_iter().fold((0, 0), |(n, bytes), (r, d)| {
        let counted = usize::from(r != SETTINGS && r != MEMORY);
        (n + counted, bytes + d.len() as u64)
    })
}

/// [`tree_size`] 在上限內
pub fn check_size((files, bytes): (usize, u64)) -> Result<()> {
    if files > MAX_FILES {
        return Err(Error::new(format!(
            "too many files: {files} including what is already installed (max {MAX_FILES})"
        )));
    }
    if bytes > MAX_TOTAL_BYTES {
        return Err(too_large_in_total());
    }
    Ok(())
}

fn too_large_in_total() -> Error {
    Error::new(format!("larger than {} MiB in total", MAX_TOTAL_BYTES / 1024 / 1024))
}

/// `settings.json` 的格式：JSON object (內容由使用者決定；managed 層的設定一律優先)。
pub fn check_settings(text: &str) -> Result<()> {
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(serde_json::Value::Object(_)) => Ok(()),
        Ok(_) => Err(Error::new("must be a JSON object ({ ... })")),
        Err(e) => Err(Error::new(format!("invalid JSON: {e}"))),
    }
}

/// `source`：讀取加入的來源：略過版本控制的中繼資料 (`.git` 等，資料夾或檔案皆是)，層數上限為 [`MAX_SOURCE_DEPTH`]；
/// `~/.uran/claude/` 本身照常檢查。只檢查大小，編碼由 [`check_content`] 依安裝後的路徑檢查。
/// `total`：已讀的 bytes，超過 [`MAX_TOTAL_BYTES`] 時中止，不讀完
fn walk(
    root: &Path,
    dir: &Path,
    depth: usize,
    source: bool,
    total: &mut u64,
    out: &mut Vec<(String, Vec<u8>)>,
) -> Result<()> {
    let max_depth = if source { MAX_SOURCE_DEPTH } else { MAX_DEPTH };
    if depth > max_depth {
        return Err(Error::new(format!(
            "{}: nested deeper than {max_depth} levels",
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
        if source && is_vcs_metadata(&e.file_name()) {
            continue;
        }
        let ft = std::fs::symlink_metadata(&path)
            .map_err(|err| Error::io(path.display(), err))?
            .file_type();
        if ft.is_dir() {
            walk(root, &path, depth + 1, source, total, out)?;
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
            let data = read_bytes(&path, MAX_ASSET_BYTES)?;
            *total += data.len() as u64;
            if *total > MAX_TOTAL_BYTES {
                return Err(Error::new(format!("{}: {}", root.display(), too_large_in_total().0)));
            }
            out.push((rel, data));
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

/// 版本控制的中繼資料：`.git` (資料夾，或 worktree、submodule 的指標檔)、`.hg`、`.svn`。
/// 內容不是 Claude 設定 (`.git/index` 等為二進位)，加入來源時不讀取也不複製。
fn is_vcs_metadata(name: &std::ffi::OsStr) -> bool {
    matches!(name.as_encoded_bytes(), b".git" | b".hg" | b".svn")
}

/// 一般檔案 (非 symlink、非裝置或 FIFO)、擁有者正確、大小在 `max` 以內。
fn read_bytes(path: &Path, max: u64) -> Result<Vec<u8>> {
    let len = check_owned(path, false)?;
    if len > max {
        return Err(Error::new(format!(
            "{}: larger than {} KiB",
            path.display(),
            max / 1024
        )));
    }
    let data = std::fs::read(path).map_err(|e| Error::io(path.display(), e))?;
    if data.len() as u64 > max {
        return Err(Error::new(format!("{}: changed while reading", path.display())));
    }
    Ok(data)
}

/// [`read_bytes`] (上限 [`MAX_FILE_BYTES`])，且為 UTF-8。
/// `~/.uran/claude/` 的一個檔案 (大小與型別檢查過，內容未檢查)
pub fn read_asset(path: &Path) -> Result<Vec<u8>> {
    read_bytes(path, MAX_ASSET_BYTES)
}

fn read_file(path: &Path) -> Result<Vec<u8>> {
    let data = read_bytes(path, MAX_FILE_BYTES)?;
    if std::str::from_utf8(&data).is_err() {
        return Err(Error::new(format!("{}: must be UTF-8 text", path.display())));
    }
    Ok(data)
}

const WRITABLE: &str = "writable by group or others";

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
                "{}: {WRITABLE}; run `chmod go-w` on it",
                path.display()
            )));
        }
    }
    Ok(meta.len())
}

/// 單一檔案 (`uran config edit` 的暫存檔)：一般檔案、擁有者、權限、大小、UTF-8；`settings.json` 另檢查格式。
/// 檢查通過才取代原檔。
/// 主機上要加入的來源 (`uran claude add`)：一個檔案，或一個資料夾 (每一層都檢查 symlink、擁有者、大小、深度與數量；編碼由呼叫端以 [`check_content`] 檢查)。
/// 回傳 (相對於來源的路徑, 內容)；檔案時相對路徑為空字串。
pub fn read_source(path: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| Error::io(path.display(), e))?;
    if meta.file_type().is_symlink() {
        return Err(Error::new(format!("{}: must not be a symlink", path.display())));
    }
    if meta.is_file() {
        return Ok(vec![(String::new(), read_bytes(path, MAX_ASSET_BYTES)?)]);
    }
    let mut out = Vec::new();
    walk(path, path, 1, true, &mut 0, &mut out)?;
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

/// 取代 `claude/` ([`replace`]) 與復原、建立 ([`ensure`]) 互斥。和全域鎖分開：`ensure` 的呼叫端可能已持有全域鎖
fn swap_lock(home: &Home) -> Result<crate::lock::Lock> {
    crate::lock::Lock::wait_at(
        &home.path("state/claude.lock"),
        "another uran is saving claude settings",
        60,
    )
}

fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn rename(from: &Path, to: &Path) -> Result<()> {
    std::fs::rename(from, to).map_err(|e| Error::io(from.display(), e))
}

/// 目錄底下的名稱 (排序；不含 Finder 的中繼檔)；目錄不存在時為空
fn names(dir: &Path) -> Result<BTreeSet<OsString>> {
    let list = || -> std::io::Result<BTreeSet<OsString>> {
        let mut out = BTreeSet::new();
        for e in std::fs::read_dir(dir)? {
            let e = e?;
            // 同 [`walk`]：只略過一般檔案，同名的目錄照常處理
            if !(is_os_metadata(&e.file_name()) && e.file_type()?.is_file()) {
                out.insert(e.file_name());
            }
        }
        Ok(out)
    };
    match list() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeSet::new()),
        r => r.map_err(|e| Error::io(dir.display(), e)),
    }
}

/// 要相同的權限：不沿用權限過寬或不能執行的檔案
#[cfg(unix)]
fn mode(m: &std::fs::Metadata) -> u32 {
    std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o777
}

#[cfg(not(unix))]
fn mode(_: &std::fs::Metadata) -> u32 {
    0
}

/// 兩個檔案或目錄的內容與權限 ([`mode`]) 相同 (不跟隨 symlink，symlink 一律當作不同)
fn same(a: &Path, b: &Path) -> Result<bool> {
    let meta = |p: &Path| std::fs::symlink_metadata(p).map_err(|e| Error::io(p.display(), e));
    let (ma, mb) = (meta(a)?, meta(b)?);
    if mode(&ma) != mode(&mb) {
        return Ok(false);
    }
    if ma.is_dir() && mb.is_dir() {
        let list = names(a)?;
        if list != names(b)? {
            return Ok(false);
        }
        for n in list {
            if !same(&a.join(&n), &b.join(&n))? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    let read = |p: &Path| std::fs::read(p).map_err(|e| Error::io(p.display(), e));
    Ok(ma.is_file() && mb.is_file() && ma.len() == mb.len() && read(a)? == read(b)?)
}

/// 目錄 (含底下的；不跟隨 symlink) 都讓擁有者可寫：唯讀的目錄搬不走也刪不掉，取代會一直換不完
fn make_writable(path: &Path) -> Result<()> {
    if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::symlink_metadata(path).map_or(0, |m| m.permissions().mode());
        if mode & 0o700 != 0o700 {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode & 0o7777 | 0o700))
                .map_err(|e| Error::io(path.display(), e))?;
        }
    }
    let entries = std::fs::read_dir(path).map_err(|e| Error::io(path.display(), e))?;
    entries.flatten().try_for_each(|e| make_writable(&e.path()))
}

/// 移除換下來的內容
fn remove_old(path: &Path) -> Result<()> {
    make_writable(path)?;
    crate::assets::remove_tree(path)
}

/// 準備好、可以開始換的內容 (`claude.next/`)：只有要新增或換掉的項目，格式同 `claude/`；要移除的名稱在 [`GONE`]
const NEXT: &str = "next";
/// `claude.next/` 底下：每個要移除的項目一個空目錄 (`<種類>/<名稱>`)
const GONE: &str = ".gone";

/// [`replace`] 中斷時的復原：有 `claude.next/` (內容完整、檢查過) 時接著換完；殘留的 `claude.new/`、`claude.old/` 移除。
/// 舊版換到一半時 `claude/` 不在而 `claude.old/` 在：改回來。呼叫端持有 [`swap_lock`]
fn recover(home: &Home) -> Result<()> {
    let dir = dir(home);
    let old = sibling(home, "old");
    if exists(&sibling(home, NEXT)) {
        finish(home, &mut || Ok(()))?;
    } else if !exists(&dir) && std::fs::symlink_metadata(&old).is_ok_and(|m| m.is_dir()) {
        rename(&old, &dir)?;
    }
    crate::assets::remove_tree(&sibling(home, "new"))?;
    remove_old(&old)
}

/// 以檢查過的內容 ([`check`] 的回傳值) 整個取代 `~/.uran/claude/`。先完整寫到 `claude.new/` 並再檢查一次，
/// 檔案不沿用來源的 inode、權限或連結；改名為 `claude.next/` 之後才逐項換掉不同的 (中斷時由 [`ensure`] 接著換完)。
///
/// `claude/` 與各種類的目錄留在原地：它們掛在執行中的容器，換掉目錄本身會讓容器裡的內容全部消失，直到重建容器。
/// 沒有改變的項目不動，執行中的 session 不受影響
pub fn replace(home: &Home, files: &[(String, Vec<u8>)]) -> Result<()> {
    let _lock = swap_lock(home)?;
    recover(home)?;
    let new = sibling(home, "new");
    let staged = write_tree(&new, files)
        .and_then(|()| check(&new).map(drop))
        .and_then(|()| keep_changes(&dir(home), &new));
    if let Err(e) = staged {
        crate::assets::remove_tree(&new)?;
        return Err(e);
    }
    rename(&new, &sibling(home, NEXT))?;
    finish(home, &mut || Ok(()))
}

/// 從 `new` 去掉與 `live` 相同的項目，並記下 `live` 多出來、要移除的 ([`GONE`])
fn keep_changes(live: &Path, new: &Path) -> Result<()> {
    for tree in TREES {
        let (now, want) = (names(&live.join(tree))?, names(&new.join(tree))?);
        // 名稱要完全相同才比對：macOS 上 `Foo` 與 `foo` 是同一個位置，不能當成沒有改變
        for n in now.intersection(&want) {
            if same(&live.join(tree).join(n), &new.join(tree).join(n))? {
                crate::assets::remove_tree(&new.join(tree).join(n))?;
            }
        }
        let gone = home::create_dirs_nofollow(new, &Path::new(GONE).join(tree))?;
        for n in now.difference(&want) {
            let mark = gone.join(n);
            std::fs::create_dir(&mark).map_err(|e| Error::io(mark.display(), e))?;
        }
    }
    Ok(())
}

/// 把 `claude.next/` 換進 `claude/`：先移除，再逐項換上 (每一項是一次 rename)。做到哪裡中斷都可以重新執行。
/// `step` 在每個動作之前呼叫 (測試用來模擬中斷)
fn finish(home: &Home, step: &mut dyn FnMut() -> Result<()>) -> Result<()> {
    let (dir, next, old) = (dir(home), sibling(home, NEXT), sibling(home, "old"));
    home::ensure_private_dir(&dir)?;
    remove_old(&old)?;
    home::ensure_private_dir(&old)?;
    let mut discarded = 0;
    // 換下來的先移開再刪除：容器不會看到刪到一半的項目
    let mut discard = |path: &Path| -> Result<()> {
        if exists(path) {
            make_writable(path)?;
            rename(path, &old.join(discarded.to_string()))?;
            discarded += 1;
        }
        Ok(())
    };
    for n in TREES {
        make_writable(&dir.join(n))?;
    }
    // 不是目錄、不是一般檔案的 (例如 symlink) 先移開，否則會一直換不完
    for n in TREES {
        if std::fs::symlink_metadata(dir.join(n)).is_ok_and(|m| !m.is_dir()) {
            discard(&dir.join(n))?;
        }
    }
    for n in [SETTINGS, MEMORY] {
        if std::fs::symlink_metadata(dir.join(n)).is_ok_and(|m| !m.is_file()) {
            discard(&dir.join(n))?;
        }
    }
    // 全部移除完才換上新的：只改大小寫時 (macOS) 不會刪到剛換上的
    for tree in TREES {
        let live = home::create_dirs_nofollow(&dir, Path::new(tree))?;
        let gone = next.join(GONE).join(tree);
        for n in names(&gone)? {
            step()?;
            discard(&live.join(&n))?;
            step()?;
            crate::assets::remove_tree(&gone.join(&n))?;
        }
    }
    for tree in TREES {
        let live = dir.join(tree);
        for n in names(&next.join(tree))? {
            step()?;
            discard(&live.join(&n))?;
            step()?;
            rename(&next.join(tree).join(&n), &live.join(&n))?;
        }
    }
    // 單檔掛載：原地覆寫，容器才看得到
    for n in [SETTINGS, MEMORY] {
        let data = read_file(&next.join(n))?;
        if std::fs::read(dir.join(n)).ok().as_ref() != Some(&data) {
            step()?;
            // 不能原地覆寫 (例如 hard link) 時換成新的檔案
            home::write_in_place(&dir.join(n), &data).or_else(|_| home::write_atomic(&dir.join(n), &data))?;
        }
    }
    step()?;
    // 一次移開：刪到一半的 `claude.next/` 不能留在原處，復原時會當成還沒換完
    rename(&next, &old.join(NEXT))?;
    remove_old(&old)
}

/// 把 (相對路徑, 內容) 寫成新的目錄 (0700，[`TREES`] 一律建立)。相對路徑只接受一般的路徑段。
/// `#!` 開頭的檔案加上擁有者的執行權限 (hook、skill 直接執行 `scripts/x.sh`)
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
        let path = dir.join(rel);
        home::write_atomic(&path, data)?;
        #[cfg(unix)]
        if data.starts_with(b"#!") {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| Error::io(path.display(), e))?;
        }
    }
    Ok(())
}

/// 資料目錄裡已加入的 plugin 名稱 (session 啟動時讀取；讀不到時為空，plugin 不載入)
pub fn installed_plugins(home: &Home) -> Vec<String> {
    let now = plugin_names(home);
    if !exists(&sibling(home, NEXT)) {
        return now;
    }
    // 正在取代：等它換完，不會剛好漏掉換到一半的那一個
    let _lock = swap_lock(home).ok();
    plugin_names(home)
}

/// 每個 plugin 與它的版本 (取代、更新時一定不同)
pub fn plugin_versions(home: &Home) -> Vec<(String, Option<std::time::SystemTime>, u64)> {
    let version = |n: String| {
        let m = std::fs::symlink_metadata(dir(home).join(PLUGINS).join(&n)).ok();
        #[cfg(unix)]
        let inode = m.as_ref().map_or(0, std::os::unix::fs::MetadataExt::ino);
        #[cfg(not(unix))]
        let inode = 0;
        (n, m.and_then(|m| m.modified().ok()), inode)
    };
    installed_plugins(home).into_iter().map(version).collect()
}

fn plugin_names(home: &Home) -> Vec<String> {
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
pub const RISKY_SETTINGS: [&str; 18] = [
    "hooks",
    "disableAllHooks",
    "permissions",
    "autoMode",
    "statusLine",
    "subagentStatusLine",
    "fileSuggestion",
    "env",
    "apiKeyHelper",
    "awsAuthRefresh",
    "awsCredentialExport",
    "gcpAuthRefresh",
    "otelHeadersHelper",
    "enabledPlugins",
    "extraKnownMarketplaces",
    "enableAllProjectMcpServers",
    "enabledMcpjsonServers",
    "sandbox",
];

/// 新舊內容 ([`check`] 的回傳值) 之間需要特別注意的變更 (fail closed)：
/// - `settings.json` 的 [`RISKY_SETTINGS`] 欄位
/// - `hooks/` 底下的檔案，與新舊任一方會執行程式的檔案 (與 `uran claude add` 相同的判定 [`code_files`]：plugin 的
///   `hooks/hooks.json`、`.mcp.json`、plugin.json 的 `hooks`、`mcpServers`，skill、subagent、command frontmatter 的 `hooks` 等)
/// - 新舊任一方含這些宣告的資料夾內的所有檔案：plugin、skill 為 `<種類>/<名稱>/`，單一檔案的種類 (`commands/`、
///   `agents/`、`rules/`、`output-styles/`) 為整個種類目錄
/// - 被會執行程式的內容引用的路徑 ([`referenced_paths`])
/// - 其他所有不是 `.md` 的檔案 (可能被執行，例如 hook 以 `sh` 執行的腳本)
pub fn risky_changes(old: &[(String, Vec<u8>)], new: &[(String, Vec<u8>)]) -> Vec<String> {
    use std::collections::{BTreeMap, BTreeSet};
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
    let is_hook = |n: &str| path_key(n).starts_with("hooks/");
    let hooks = |files: &[(String, Vec<u8>)]| -> BTreeMap<String, Vec<u8>> {
        files.iter().filter(|(n, _)| is_hook(n)).cloned().collect()
    };
    let (ha, hb) = (hooks(old), hooks(new));
    let names: BTreeSet<&String> = ha.keys().chain(hb.keys()).collect();
    out.extend(
        names
            .into_iter()
            .filter(|n| ha.get(*n) != hb.get(*n))
            .map(|n| crate::sanitize::terminal_safe(n)),
    );
    // 其他改變的檔案
    let all = |files: &[(String, Vec<u8>)]| -> BTreeMap<String, Vec<u8>> {
        files
            .iter()
            .filter(|(n, _)| !is_hook(n) && n != SETTINGS)
            .cloned()
            .collect()
    };
    let (fa, fb) = (all(old), all(new));
    // 新舊任一方有會執行程式的宣告的資料夾 (不分大小寫)：宣告執行的可能是同一個資料夾內的任何檔案
    let code_dirs: BTreeSet<String> = fa
        .iter()
        .chain(fb.iter())
        .filter(|(n, d)| !code_declarations(&file_base(n), &[(n.to_string(), d.to_vec())]).is_empty())
        .filter_map(|(n, _)| folder_of(n))
        .collect();
    let refs = referenced_paths(&[old, new], &code_dirs);
    let names: BTreeSet<&String> = fa.keys().chain(fb.keys()).collect();
    for n in names.into_iter().filter(|n| fa.get(*n) != fb.get(*n)) {
        let mut why: Vec<String> = [fa.get(n), fb.get(n)]
            .into_iter()
            .flatten()
            .flat_map(|d| file_runs_code(n, d))
            .collect();
        let lower = path_key(n);
        if why.is_empty() {
            if let Some(dir) = folder_of(n).filter(|d| code_dirs.contains(d)) {
                why.push(format!("in {dir}/, which runs code (hooks or MCP servers)"));
            } else if refs.iter().any(|r| under(&lower, r)) {
                why.push("referenced by a hook, MCP server or settings.json (may be run)".into());
            } else if !lower.ends_with(".md") {
                why.push("not a Markdown file (may be run)".into());
            }
        }
        why.sort();
        why.dedup();
        out.extend(
            why.into_iter()
                .map(|w| format!("{}: {w}", crate::sanitize::terminal_safe(n))),
        );
    }
    out
}

/// `path` 等於 `prefix` 或在其下 (`prefix` 為空 = 整個 `~/.uran/claude/`)
fn under(path: &str, prefix: &str) -> bool {
    prefix.is_empty() || path == prefix || path.strip_prefix(prefix).is_some_and(|r| r.starts_with('/'))
}

/// 會執行程式的內容 (`settings.json`、`hooks/`、宣告了 hook 或 MCP server 的檔案與資料夾，以及它們引用的檔案，
/// 直到不再增加) 中引用到的 `~/.uran/claude/` 內的路徑 (小寫；空字串 = 全部)。見 [`path_refs`]
fn referenced_paths(trees: &[&[(String, Vec<u8>)]], code_dirs: &std::collections::BTreeSet<String>) -> Vec<String> {
    let files: Vec<&(String, Vec<u8>)> = trees.iter().flat_map(|t| t.iter()).collect();
    let mut scanned = vec![false; files.len()];
    let mut refs: Vec<String> = Vec::new();
    let is_source = |idx: usize, refs: &[String]| {
        let (n, d) = files[idx];
        let lower = path_key(n);
        n == SETTINGS
            || lower.starts_with("hooks/")
            || !file_runs_code(n, d).is_empty()
            || folder_of(n).is_some_and(|f| code_dirs.contains(&f))
            || refs.iter().any(|r| under(&lower, r))
    };
    loop {
        let before = refs.len();
        for idx in 0..files.len() {
            if scanned[idx] || !is_source(idx, &refs) {
                continue;
            }
            scanned[idx] = true;
            let (n, d) = files[idx];
            for r in path_refs(n, d) {
                if !refs.contains(&r) {
                    refs.push(r);
                }
            }
        }
        if refs.len() == before {
            return refs;
        }
    }
}

/// 一個檔案的內容中引用 `~/.uran/claude/` 內的路徑 (小寫、正規化；空字串 = 全部)：
/// - `.claude` (`~/.claude/…`、`$HOME/.claude/…`、絕對路徑) 與 `$CLAUDE_CONFIG_DIR` 之後的路徑
/// - `${CLAUDE_PLUGIN_ROOT}` (`rel` 所在的 plugin；不在 plugin 內時為整個 `plugins/`) 與 `/etc/uran/plugins/` 之後的路徑
///
/// JSON 先解析成字串 (處理 `\/`、`\u` 跳脫)；先去掉引號與反斜線 (shell 的 `"${X}"/a`、`.cl""aude`)，不分大小寫。
/// 無法判斷的部分取較寬的範圍 (fail closed)：含變數、萬用字元的段落之後不計 (取前面的目錄)，`..` 超出根目錄時為全部。
/// 以變數、指令替換或編碼組出的路徑偵測不到 (見 docs/security.md)
fn path_refs(rel: &str, data: &[u8]) -> Vec<String> {
    fn strings(v: &serde_json::Value, out: &mut String) {
        match v {
            serde_json::Value::String(s) => {
                out.push_str(s);
                out.push('\n');
            }
            serde_json::Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
            serde_json::Value::Object(o) => o.iter().for_each(|(k, x)| {
                out.push_str(k);
                out.push('\n');
                strings(x, out);
            }),
            _ => {}
        }
    }
    let raw = String::from_utf8_lossy(data);
    let mut text = String::new();
    if path_key(rel).ends_with(".json")
        && let Ok(v) = serde_json::from_slice::<serde_json::Value>(data)
    {
        strings(&v, &mut text);
    }
    text.push_str(&raw);
    let text: String = path_key(&text)
        .chars()
        .filter(|c| !matches!(c, '"' | '\'' | '\\'))
        .collect();
    let parts: Vec<&str> = rel.split('/').collect();
    let plugin_root = match parts.as_slice() {
        [kind, name, ..] if kind.eq_ignore_ascii_case(PLUGINS) && parts.len() > 2 => {
            format!("{PLUGINS}/{}", path_key(name))
        }
        _ => PLUGINS.to_string(),
    };
    let anchors: [(&str, String); 7] = [
        (".claude", String::new()),
        ("${claude_config_dir}", String::new()),
        ("$claude_config_dir", String::new()),
        ("${claude_plugin_root}", plugin_root.clone()),
        ("$claude_plugin_root", plugin_root),
        ("/etc/uran/plugins", PLUGINS.to_string()),
        ("/etc/uran/claude", String::new()),
    ];
    let mut out = Vec::new();
    for (anchor, base) in anchors {
        for (at, _) in text.match_indices(anchor) {
            let rest = &text[at + anchor.len()..];
            // `.claude-plugin`、`.claude.json`、`$claude_plugin_root_x` 不是這個名稱
            if rest
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
            {
                continue;
            }
            // plugin 掛在 `/etc/uran/plugins/<名稱>`：`plugins` 之上已不是 `~/.uran/claude/` 內的位置
            let floor = usize::from(base.starts_with(PLUGINS));
            out.push(resolve(&base, floor, rest));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// `base` 之後的 `/a/../b` (到第一個分隔字元為止) 正規化成 `~/.uran/claude/` 內的相對路徑 (空字串 = 全部)。
/// `..` 超出掛載點 (`base` 的前 `floor` 段) 時為全部
fn resolve(base: &str, floor: usize, rest: &str) -> String {
    let path: String = rest
        .chars()
        .take_while(|c| !c.is_whitespace() && !matches!(c, ';' | '|' | '&' | '(' | ')' | '<' | '>' | '`' | ',' | ':'))
        .collect();
    let Some(path) = path.strip_prefix('/') else {
        return base.to_string();
    };
    let mut segs: Vec<&str> = base.split('/').filter(|s| !s.is_empty()).collect();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if segs.len() <= floor {
                    return String::new();
                }
                segs.pop();
            }
            s if s.contains(['$', '*', '?', '[', '{', '~', '%']) => break,
            s => segs.push(s),
        }
    }
    segs.join("/")
}

/// 宣告的資料夾 (小寫：macOS 的掛載不分大小寫)：plugin、skill 為 `<種類>/<名稱>`，
/// 其他種類 (`commands`、`agents`、`rules`、`output-styles`：單一檔案，可再分子目錄) 為種類目錄本身。
/// 最上層的檔案為 `None`
fn folder_of(rel: &str) -> Option<String> {
    let lower = path_key(rel);
    match lower.splitn(3, '/').collect::<Vec<_>>().as_slice() {
        [kind @ (PLUGINS | "skills"), name, _] => Some(format!("{kind}/{name}")),
        [kind, _, ..] => Some(kind.to_string()),
        _ => None,
    }
}

/// `~/.uran/claude/` 內的一個檔案會執行程式的原因：`<種類>/<名稱>/…` 以 `<種類>/<名稱>` 為基準
/// (plugin、skill 的資料夾，[`file_base`])，單一檔案以自己為基準；不分大小寫 (macOS 的掛載不分大小寫)
fn file_runs_code(rel: &str, data: &[u8]) -> Vec<String> {
    runs_code(&file_base(rel), &[(rel.to_string(), data.to_vec())])
}

fn file_base(rel: &str) -> String {
    let parts: Vec<&str> = rel.splitn(3, '/').collect();
    match parts.as_slice() {
        [kind, name, _] => format!("{kind}/{name}"),
        _ => rel.to_string(),
    }
}

// ---------------------------------------------------------------- 會執行程式的內容

pub const PLUGIN_MANIFEST: &str = ".claude-plugin/plugin.json";

/// Markdown frontmatter (`---` 之間) 有沒有頂層的 `hooks`、`mcpServers` (skill、subagent、command 可在此宣告 hook)。
/// 頂層只接受 `key:`、`"key":`、`'key':` (key 為英數、`_`、`-`)、註解與空行；其他 YAML 寫法 (flow mapping、`?`、
/// `<<`、anchor、tag、跳脫字元) 與沒有結尾的 `---` 都視為有 (fail closed)。值為空的 key 之後不縮排的 `- ` 是它的清單，
/// 不會是頂層的 key。
pub fn frontmatter_runs_code(data: &[u8]) -> bool {
    let text = String::from_utf8_lossy(data);
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return false;
    }
    // 前一個頂層的 key 沒有值：之後可以是不縮排的清單
    let mut list = false;
    for line in lines {
        // 單獨的 CR 在 YAML 也是換行，後面可以藏一個頂層的 key
        if line.contains('\r') {
            return true;
        }
        if line.trim_end() == "---" {
            return false;
        }
        if list && (line.starts_with("- ") || line.trim_end() == "-") {
            continue;
        }
        if line.starts_with([' ', '\t']) || line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        // 頂層的 key (不論大小寫)：`hooks:`、`"mcpServers":`；看不懂的寫法視為有
        let Some((raw, value)) = line.split_once(':') else {
            return true;
        };
        list = value.trim().is_empty();
        let raw = raw.trim_end();
        let key = match raw.as_bytes() {
            [q @ (b'"' | b'\''), .., e] if q == e && raw.len() >= 2 => &raw[1..raw.len() - 1],
            _ => raw,
        };
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            return true;
        }
        if ["hooks", "mcpservers"].contains(&key.to_ascii_lowercase().as_str()) {
            return true;
        }
    }
    true
}

/// skill、command 內文的 `` !`指令` `` 與 ` ```! ` 區塊：使用者叫用時 Claude Code 先執行，輸出放進提示
fn prompt_runs_commands(data: &[u8]) -> bool {
    let text = String::from_utf8_lossy(data);
    text.contains("!`") || text.contains("```!")
}

/// 會在 agent 容器內執行程式的內容：hook 腳本、plugin 的 hook、MCP 與 LSP server、背景 monitor、PATH 上的 `bin/`、
/// 狀態列的指令 ([`plugin_code`]，或 plugin.json 的對應欄位 [`manifest_code`])、Markdown frontmatter 的 `hooks`、`mcpServers`、skill 與 command 內文會執行的指令。
/// 檔名不分大小寫 (macOS 的掛載不分大小寫)。回傳原因 (空的表示沒有)。
pub fn runs_code(base: &str, files: &[(String, Vec<u8>)]) -> Vec<String> {
    let mut why: Vec<String> = Vec::new();
    for (w, _) in code_files(base, files) {
        if !why.contains(&w) {
            why.push(w);
        }
    }
    why
}

/// 會執行程式的原因與對應的檔案 (`rel`；hook 的資料夾為其中每個檔案)
pub fn code_files<'a>(base: &str, files: &'a [(String, Vec<u8>)]) -> Vec<(String, &'a str)> {
    let mut why = code_declarations(base, files);
    let kind = path_key(base);
    if ["skills/", "commands/", "plugins/"].iter().any(|k| kind.starts_with(k)) {
        for (rel, data) in files {
            let name = if rel.is_empty() { base } else { rel };
            if path_key(name).ends_with(".md") && prompt_runs_commands(data) {
                let name = crate::sanitize::terminal_safe(name);
                why.push((format!("commands run by the prompt (!`...`) in {name}"), rel.as_str()));
            }
        }
    }
    why
}

/// plugin 內 Claude Code 自動載入而會執行程式的檔案 (`tail`：plugin 內的小寫路徑)
fn plugin_code(tail: &str, data: &[u8]) -> Option<&'static str> {
    match tail {
        "hooks/hooks.json" => Some("plugin hooks (hooks/hooks.json)"),
        ".mcp.json" => Some("MCP servers (.mcp.json)"),
        ".lsp.json" => Some("LSP servers (.lsp.json)"),
        "monitors/monitors.json" => Some("background monitors (monitors/monitors.json)"),
        // 解析失敗時視為有 (fail closed)
        "settings.json" => serde_json::from_slice::<serde_json::Value>(data)
            .map_or(true, |v| v.get(STATUS_LINE).is_some())
            .then_some("subagentStatusLine in settings.json"),
        // hook 的 module (不經 hooks.json)
        t if t.starts_with("hooks/") && !t.ends_with(".md") => Some("plugin hooks (hooks/)"),
        t if t.starts_with("bin/") => Some("commands added to PATH (bin/)"),
        _ => None,
    }
}

const STATUS_LINE: &str = "subagentStatusLine";

/// plugin.json 中會執行程式的欄位；解析失敗時全部視為有 (fail closed)
fn manifest_code(data: &[u8]) -> Vec<String> {
    let v: serde_json::Value = serde_json::from_slice(data).unwrap_or_default();
    [
        "/hooks",
        "/mcpServers",
        "/lspServers",
        "/monitors",
        "/experimental/monitors",
        // 安裝時下載到 bin/ 的執行檔
        "/binaries",
        "/settings/subagentStatusLine",
    ]
    .into_iter()
    .filter(|p| v.is_null() || v.pointer(p).is_some())
    .map(|p| format!("{} in plugin.json", p[1..].replace('/', ".")))
    .collect()
}

/// 宣告會執行程式的內容 (hook、MCP 與 LSP server 等) 的檔案 (同一個資料夾內的任何檔案都可能被它執行)
fn code_declarations<'a>(base: &str, files: &'a [(String, Vec<u8>)]) -> Vec<(String, &'a str)> {
    let mut why = Vec::new();
    if path_key(base).starts_with("hooks/") {
        why.push(("a hook script".to_string(), ""));
        for (rel, _) in files {
            why.push(("a hook script".to_string(), rel.as_str()));
        }
    }
    // 有 plugin.json 的 skill 資料夾也當成 plugin 載入
    let manifest = path_key(&format!("{base}/{PLUGIN_MANIFEST}"));
    let plugin = path_key(base).starts_with("plugins/") || files.iter().any(|(rel, _)| path_key(rel) == manifest);
    for (rel, data) in files {
        // 單一檔案 (rule、command 等) 的相對路徑是空的
        let tail = if rel.is_empty() || rel == base {
            base.to_string()
        } else {
            match rel.strip_prefix(&format!("{base}/")) {
                Some(t) => t.to_string(),
                None => continue,
            }
        };
        let tail = path_key(&tail);
        let tail = tail.as_str();
        if tail.ends_with(".md") && frontmatter_runs_code(data) {
            why.push((
                format!(
                    "hooks or MCP servers in the frontmatter of {}",
                    crate::sanitize::terminal_safe(if rel.is_empty() { base } else { rel })
                ),
                rel.as_str(),
            ));
        }
        // 不是 plugin 的資料夾：`bin/`、`settings.json`、`hooks/` 的其他檔案不會自動載入
        let exact = matches!(
            tail,
            "hooks/hooks.json" | ".mcp.json" | ".lsp.json" | "monitors/monitors.json"
        );
        if (plugin || exact)
            && let Some(w) = plugin_code(tail, data)
        {
            why.push((w.into(), rel.as_str()));
        }
        if tail == PLUGIN_MANIFEST {
            why.extend(manifest_code(data).into_iter().map(|w| (w, rel.as_str())));
        }
    }
    why.dedup();
    why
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

    /// APFS 的 case folding 會把這些檔名當成 ASCII 的同名檔案：一樣算會執行程式 (預覽與輸入 repo 名稱不能漏掉)
    #[test]
    fn folded_names_still_run_code() {
        let f = |rel: &str, data: &[u8]| vec![(rel.to_string(), data.to_vec())];
        for (base, rel) in [
            ("plugins/x", "plugins/x/.mcp.j\u{17f}on"),
            ("plugins/x", "plugins/x/hook\u{17f}/hooks.json"),
            ("plugins/x", "plugins/x/monitor\u{17f}/monitors.json"),
            ("skills/x", "skills/x/.claude-plugin/plugin.j\u{17f}on"),
            ("skills/x", "skills/x/hook\u{17f}/hook\u{17f}.json"),
        ] {
            assert!(!code_files(base, &f(rel, b"{\"hooks\": {}}")).is_empty(), "{rel}");
            assert!(!file_runs_code(rel, b"{\"hooks\": {}}").is_empty(), "{rel}");
            assert!(check_content(rel, b"\xff").is_err(), "{rel}: must stay text");
        }
        // 一般的非 ASCII 檔名不受影響
        assert!(code_files("skills/x", &f("skills/x/Stra\u{df}e/說明.md", b"hi")).is_empty());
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

    /// Finder 的 `.DS_Store`、`._*` (非 UTF-8) 略過，不影響檢查；同名的 symlink、目錄仍照規則處理
    #[test]
    fn check_skips_finder_metadata() {
        let (_t, h) = home();
        let d = ensure(&h).unwrap();
        let a = check(&d).unwrap();
        std::fs::write(d.join("skills/.DS_Store"), [0u8, 0xff, 0xfe, 0x80]).unwrap();
        std::fs::create_dir_all(d.join("skills/x")).unwrap();
        std::fs::write(d.join("skills/x/._SKILL.md"), [0u8, 0xff]).unwrap();
        assert_eq!(check(&d).unwrap(), a);
        assert!(
            check(&d)
                .unwrap()
                .iter()
                .all(|(r, _)| !r.contains(".DS_Store") && !r.contains("._"))
        );
        assert_eq!(read_source(&d.join("skills")).unwrap().len(), 0);
        // 只有 `._` 兩個字元的檔名不是 AppleDouble，照常檢查 (非 UTF-8 拒絕)
        std::fs::write(d.join("rules/._"), [0xffu8]).unwrap();
        assert!(check(&d).is_err());
        std::fs::remove_file(d.join("rules/._")).unwrap();
        // symlink 不因名稱而放行
        std::fs::remove_file(d.join("skills/.DS_Store")).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", d.join("skills/.DS_Store")).unwrap();
        assert!(check(&d).is_err());
    }

    /// 加入來源：`.git` (資料夾或指標檔)、`.hg`、`.svn` 略過，不讀取也不複製；名稱不同 (大小寫、前後綴) 照常檢查；
    /// `~/.uran/claude/` 本身的檢查不略過
    #[test]
    fn read_source_skips_vcs_metadata() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("skill");
        std::fs::create_dir_all(src.join(".git/objects")).unwrap();
        std::fs::write(src.join(".git/index"), [0x44u8, 0x49, 0x52, 0x43, 0, 0xff]).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", src.join(".git/link")).unwrap();
        std::fs::create_dir_all(src.join("sub/.hg")).unwrap();
        std::fs::write(src.join("sub/.hg/x"), [0xffu8]).unwrap();
        std::fs::write(src.join("sub/.git"), "gitdir: ../.git/modules/sub\n").unwrap();
        std::fs::create_dir_all(src.join(".svn")).unwrap();
        std::fs::write(src.join("SKILL.md"), "s").unwrap();
        std::fs::write(src.join(".gitignore"), "x").unwrap();
        let rels: Vec<String> = read_source(&src).unwrap().into_iter().map(|(r, _)| r).collect();
        assert_eq!(rels, [".gitignore", "SKILL.md"]);
        // 另一個沒有 `.git` 的來源：macOS 的檔案系統不分大小寫，`.GIT` 會開到上面的 `.git`
        let other = t.path().join("other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("SKILL.md"), "s").unwrap();
        for bad in [".GIT", ".git2", "x.git"] {
            std::fs::create_dir_all(other.join(bad)).unwrap();
            std::fs::write(other.join(bad).join("index"), [0xffu8]).unwrap();
            assert_eq!(read_source(&other).unwrap().len(), 2, "{bad}");
            std::fs::remove_dir_all(other.join(bad)).unwrap();
        }
        let (_t, h) = home();
        let d = ensure(&h).unwrap();
        std::fs::create_dir_all(d.join("rules/.git")).unwrap();
        std::fs::write(d.join("rules/.git/index"), [0xffu8]).unwrap();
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

    /// 資源檔 (不是 UTF-8、較大)：只能在 skills/、plugins/；`.md`、`.json` (不分大小寫) 與 `#!` 腳本仍要是 UTF-8，
    /// 其他位置 (含名稱相近的) 維持 256 KiB 的文字；整個目錄的總大小有上限
    #[test]
    fn binary_assets_only_where_they_are_harmless() {
        let png = b"\x89PNG\xff\x00";
        for ok in ["skills/a/x.png", "plugins/p/assets/字型.ttf", "skills/a/x.md.png"] {
            assert!(check_content(ok, png).is_ok(), "{ok}");
            assert!(check_content(ok, &vec![0xff; MAX_ASSET_BYTES as usize]).is_ok(), "{ok}");
            assert!(
                check_content(ok, &vec![b'a'; MAX_ASSET_BYTES as usize + 1]).is_err(),
                "{ok}"
            );
            assert!(check_content(ok, b"#!/bin/sh\n\xff").is_err(), "{ok}: script");
            assert!(
                check_content(ok, b"#!/bin/sh\nid\n# \0").is_err(),
                "{ok}: script with NUL"
            );
        }
        for bad in [
            "skills/a/SKILL.md",
            "skills/a/SKILL.MD",
            "plugins/p/.claude-plugin/plugin.json",
            "plugins/p/.MCP.JSON",
            "rules/x.png",
            "hooks/x",
            "agents/x.bin",
            "Skills/a/x.png",
            "skills",
            "CLAUDE.md",
        ] {
            assert!(check_content(bad, png).is_err(), "{bad}");
            assert!(check_content(bad, b"!`id`\0").is_err(), "{bad}: NUL");
        }
        for (rel, ok) in [
            ("skills/a/big.md", true),
            ("rules/big.md", false),
            ("hooks/big.sh", false),
        ] {
            let big = vec![b'a'; MAX_FILE_BYTES as usize + 1];
            assert_eq!(check_content(rel, &big).is_ok(), ok, "{rel}");
        }
        assert!(is_binary(b"a\0b") && is_binary(b"\xff") && !is_binary("中文\n".as_bytes()));

        let (_t, h) = home();
        let d = ensure(&h).unwrap();
        std::fs::create_dir_all(d.join("skills/a")).unwrap();
        std::fs::write(d.join("skills/a/x.png"), png).unwrap();
        let files = check(&d).unwrap();
        // 二進位檔不加執行權限；整個取代後內容相同
        replace(&h, &files).unwrap();
        assert_eq!(check(&d).unwrap(), files);
        let mode = std::fs::metadata(d.join("skills/a/x.png"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        // 二進位檔的變更要確認 (編輯容器)
        let mut changed = files.clone();
        changed
            .iter_mut()
            .find(|(n, _)| n == "skills/a/x.png")
            .unwrap()
            .1
            .push(1);
        assert!(!risky_changes(&files, &changed).is_empty());

        // 總大小：稀疏檔，讀到超過就停
        for i in 0..9 {
            let f = std::fs::File::create(d.join(format!("skills/a/{i}.bin"))).unwrap();
            f.set_len(MAX_ASSET_BYTES).unwrap();
        }
        let e = check(&d).unwrap_err().0;
        assert!(e.contains("larger than 64 MiB in total"), "{e}");
        let e = read_source(&d.join("skills")).unwrap_err().0;
        assert!(e.contains("larger than 64 MiB in total"), "{e}");
    }

    /// 檔案數與層數的邊界 (寫入前以路徑計算，與寫入後的檢查相同)
    #[test]
    fn tree_limits_are_exact() {
        let deep = |n: usize| format!("skills/{}/x.md", vec!["d"; n - 1].join("/"));
        assert!(check_content(&deep(MAX_DEPTH), b"x").is_ok());
        let e = check_content(&deep(MAX_DEPTH + 1), b"x").unwrap_err().0;
        assert!(e.contains("16 levels"), "{e}");
        let f = |rel: String| (rel, b"x".to_vec());
        let mut files: Vec<_> = (0..MAX_FILES).map(|i| f(format!("rules/{i}.md"))).collect();
        files.extend([f(SETTINGS.into()), f(MEMORY.into())]);
        assert_eq!(tree_size(&files), (4096, 4098));
        assert!(check_size((4096, MAX_TOTAL_BYTES)).is_ok());
        assert!(check_size((4097, 0)).unwrap_err().0.contains("too many files: 4097"));
        assert!(check_size((0, MAX_TOTAL_BYTES + 1)).unwrap_err().0.contains("64 MiB"));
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
        // 舊版在兩次 rename 之間中斷：claude/ 不在、claude.old/ 在 → ensure 改回來
        std::fs::rename(&d, h.path("claude.old")).unwrap();
        std::fs::create_dir(h.path("claude.new")).unwrap();
        ensure(&h).unwrap();
        assert_eq!(check(&d).unwrap(), files);
        assert!(!h.path("claude.new").exists() && !h.path("claude.old").exists());
    }

    /// 讀取端 ([`ensure`]) 不刪正在寫的 `claude.new/`；取代進行中時等它完成，不建立預設值
    #[test]
    fn readers_do_not_disturb_a_replace_in_progress() {
        let (_t, h) = home();
        let d = ensure(&h).unwrap();
        let mut files = check(&d).unwrap();
        files.iter_mut().find(|(n, _)| n == MEMORY).unwrap().1 = b"mine".to_vec();
        replace(&h, &files).unwrap();
        let writing = h.path("claude.new");
        std::fs::create_dir(&writing).unwrap();
        std::fs::write(writing.join("half"), "x").unwrap();
        ensure(&h).unwrap();
        assert!(writing.join("half").exists(), "a reader removed the tree being written");
        // 目錄暫時不在 (舊版的取代)：讀取端等鎖，之後看到新的內容
        let lock = swap_lock(&h).unwrap();
        std::fs::rename(&d, h.path("claude.old")).unwrap();
        std::thread::scope(|s| {
            let reader = s.spawn(|| check(&ensure(&h).unwrap()).unwrap());
            std::thread::sleep(std::time::Duration::from_millis(300));
            assert!(!d.exists(), "a reader created defaults during the swap");
            assert!(h.path("claude.old").exists());
            std::fs::rename(h.path("claude.old"), &d).unwrap();
            drop(lock);
            assert_eq!(reader.join().unwrap(), files);
        });
        // 同時讀取與取代：都成功，內容不遺失
        std::thread::scope(|s| {
            for _ in 0..2 {
                s.spawn(|| (0..5).for_each(|_| replace(&h, &files).unwrap()));
            }
            s.spawn(|| (0..50).for_each(|_| drop(ensure(&h).unwrap())));
        });
        assert_eq!(check(&d).unwrap(), files);
    }

    fn put(files: &mut Vec<(String, Vec<u8>)>, rel: &str, data: &str) {
        files.retain(|(n, _)| n != rel);
        files.push((rel.into(), data.into()));
        files.sort_by(|a, b| a.0.cmp(&b.0));
    }

    fn inode(p: &Path) -> u64 {
        std::os::unix::fs::MetadataExt::ino(&std::fs::symlink_metadata(p).unwrap())
    }

    /// 執行中的容器掛著這些目錄與兩個單檔：取代後仍是同一個 inode，沒有改變的項目也不動
    #[test]
    fn replace_keeps_what_running_containers_have_mounted() {
        let (_t, h) = home();
        let d = ensure(&h).unwrap();
        let mut files = check(&d).unwrap();
        put(&mut files, "skills/keep/SKILL.md", "keep");
        put(&mut files, "skills/change/SKILL.md", "old");
        put(&mut files, "skills/drop/SKILL.md", "drop");
        put(&mut files, "rules/was-file", "x");
        replace(&h, &files).unwrap();
        // Finder 的中繼檔不算，也不會被當成要移除的
        std::fs::write(d.join("skills/.DS_Store"), [0xffu8]).unwrap();
        let mounted: Vec<PathBuf> = [".", SETTINGS, MEMORY]
            .iter()
            .chain(&TREES)
            .map(|n| d.join(n))
            .collect();
        let before: Vec<u64> = mounted.iter().map(|p| inode(p)).collect();
        let (keep, change) = (inode(&d.join("skills/keep")), inode(&d.join("skills/change")));

        files.retain(|(n, _)| !n.starts_with("skills/drop/") && n != "rules/was-file");
        put(&mut files, "skills/change/SKILL.md", "new");
        put(&mut files, "skills/added/SKILL.md", "added");
        put(&mut files, "rules/was-file/now-dir.md", "y");
        put(&mut files, MEMORY, "memory");
        put(&mut files, SETTINGS, "{\"model\": \"x\"}");
        replace(&h, &files).unwrap();
        assert_eq!(check(&d).unwrap(), files);
        assert_eq!(mounted.iter().map(|p| inode(p)).collect::<Vec<_>>(), before);
        assert_eq!(inode(&d.join("skills/keep")), keep);
        assert_ne!(inode(&d.join("skills/change")), change);
        for n in ["claude.new", "claude.next", "claude.old"] {
            assert!(!h.path(n).exists(), "{n}");
        }
    }

    /// 換到一半中斷 (每一個動作之前)：[`ensure`]、[`read`] 接著換完，不會停在新舊混合的內容
    #[test]
    fn an_interrupted_replace_is_finished() {
        let run = |stop: usize, resume: &dyn Fn(&Home)| -> bool {
            let (_t, h) = home();
            let d = ensure(&h).unwrap();
            let mut files = check(&d).unwrap();
            put(&mut files, "skills/a/SKILL.md", "a");
            put(&mut files, "skills/b/SKILL.md", "b");
            put(&mut files, "plugins/p/.claude-plugin/plugin.json", "{}");
            replace(&h, &files).unwrap();
            files.retain(|(n, _)| !n.starts_with("skills/a/"));
            put(&mut files, "skills/A/SKILL.md", "case only");
            put(&mut files, "skills/b/SKILL.md", "b2");
            put(&mut files, MEMORY, "m2");
            put(&mut files, SETTINGS, "{\"a\": 1}");
            let new = h.path("claude.new");
            write_tree(&new, &files).unwrap();
            keep_changes(&d, &new).unwrap();
            rename(&new, &h.path("claude.next")).unwrap();
            let mut n = 0;
            let done = finish(&h, &mut || {
                n += 1;
                if n > stop { Err(Error::new("crash")) } else { Ok(()) }
            });
            resume(&h);
            assert_eq!(check(&d).unwrap(), files, "stopped at {stop}");
            for n in ["claude.new", "claude.next", "claude.old"] {
                assert!(!h.path(n).exists(), "{n}");
            }
            done.is_ok()
        };
        for resume in [&(|h: &Home| drop(ensure(h).unwrap())) as &dyn Fn(&Home), &|h| {
            drop(read(h).unwrap())
        }] {
            let steps = (0..50).take_while(|n| !run(*n, resume)).count();
            assert_eq!(steps, 9, "2 for the removal, 4 for two items, 2 files, 1 to close");
        }
    }

    /// `claude/` 裡被放了 symlink、hard link 或錯的類型：不跟隨、不改到外面的檔案，換上的內容仍正確
    #[test]
    fn replace_does_not_follow_planted_links() {
        let (t, h) = home();
        let d = ensure(&h).unwrap();
        let mut files = check(&d).unwrap();
        put(&mut files, "skills/s/SKILL.md", "skill");
        put(&mut files, MEMORY, "mine");
        let outside = t.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("SKILL.md"), "skill").unwrap();
        std::fs::write(outside.join("file"), "untouched").unwrap();
        let link = |to: &Path, at: &str| std::os::unix::fs::symlink(to, d.join(at)).unwrap();
        // 內容相同的 symlink 也要換掉
        link(&outside, "skills/s");
        link(&outside, "skills/extra");
        std::fs::remove_dir(d.join("rules")).unwrap();
        link(&outside, "rules");
        std::fs::remove_file(d.join(SETTINGS)).unwrap();
        link(&outside.join("file"), SETTINGS);
        std::fs::remove_file(d.join(MEMORY)).unwrap();
        std::fs::hard_link(outside.join("file"), d.join(MEMORY)).unwrap();
        replace(&h, &files).unwrap();
        assert_eq!(check(&d).unwrap(), files);
        assert_eq!(std::fs::read_to_string(outside.join("file")).unwrap(), "untouched");
        assert_eq!(std::fs::read_to_string(outside.join("SKILL.md")).unwrap(), "skill");
        assert_eq!(names(&outside).unwrap().len(), 2);
        // 唯讀的目錄 (例如從唯讀的位置複製來的) 也換得掉
        let mode = |p: &str, m: u32| std::fs::set_permissions(d.join(p), std::fs::Permissions::from_mode(m)).unwrap();
        put(&mut files, "skills/s/sub/x.md", "x");
        put(&mut files, "skills/t/x.md", "x");
        replace(&h, &files).unwrap();
        for p in ["skills/s/sub", "skills/s", "skills/t", "skills"] {
            mode(p, 0o555);
        }
        put(&mut files, "skills/s/sub/x.md", "y");
        files.retain(|(n, _)| !n.starts_with("skills/t/"));
        replace(&h, &files).unwrap();
        assert_eq!(check(&d).unwrap(), files);
        assert!(!h.path("claude.old").exists() && !h.path("claude.next").exists());
        // `._` 開頭的資料夾不是 Finder 的中繼檔：照常更新與移除
        put(&mut files, "skills/s/._lib/run.md", "1");
        put(&mut files, "skills/._d/SKILL.md", "1");
        replace(&h, &files).unwrap();
        put(&mut files, "skills/s/._lib/run.md", "2");
        files.retain(|(n, _)| !n.starts_with("skills/._d/"));
        replace(&h, &files).unwrap();
        assert_eq!(check(&d).unwrap(), files);
        // 權限過寬的不沿用
        std::fs::set_permissions(d.join("skills/s/SKILL.md"), std::fs::Permissions::from_mode(0o666)).unwrap();
        assert!(check(&d).is_err());
        replace(&h, &files).unwrap();
        assert_eq!(check(&d).unwrap(), files);
    }

    /// 不縮排的清單是前一個 key 的值，不當成 hooks；清單之後、清單內以 CR 藏的頂層 key 仍看得到
    #[test]
    fn unindented_lists_are_not_hooks_but_cannot_hide_them() {
        let runs = |body: &str| frontmatter_runs_code(format!("---\n{body}\n---\nx").as_bytes());
        for ok in [
            "allowed-tools:\n- Bash(git:*)\n- Read\ndescription: x",
            "allowed-tools:\r\n- Bash(git:*)\r\nname: x\r",
            "a:\n- x\n  hooks: y\n-\n- hooks: z",
        ] {
            assert!(!runs(ok), "{ok:?}");
        }
        for bad in [
            "allowed-tools:\n- Bash\nhooks:\n- x",
            "allowed-tools:\n- Bash\n\"hooks\":\n- x",
            "allowed-tools:\n- Bash\rhooks: x",
            "name: x\rhooks: x",
            "- a",
            "name: x\n- a",
            "a:\n- x\n? hooks\n: x",
        ] {
            assert!(runs(bad), "{bad:?}");
        }
    }

    /// `#!` 開頭的檔案可直接執行；其他檔案維持 0600，group、other 都沒有權限
    #[test]
    fn scripts_stay_executable() {
        use std::os::unix::fs::PermissionsExt;
        let (_t, h) = home();
        let mut files = check(&ensure(&h).unwrap()).unwrap();
        files.push(("skills/s/scripts/x.sh".into(), b"#!/bin/sh\necho hi\n".to_vec()));
        files.push(("skills/s/SKILL.md".into(), b"run scripts/x.sh".to_vec()));
        replace(&h, &files).unwrap();
        let mode = |n: &str| std::fs::metadata(dir(&h).join(n)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode("skills/s/scripts/x.sh"), 0o700);
        assert_eq!(mode("skills/s/SKILL.md"), 0o600);
        check(&dir(&h)).unwrap();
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
            // managed 一律禁用 bypassPermissions (--no-ask 也一樣)
            assert_eq!(v["permissions"]["disableBypassPermissionsMode"], "disable");
        }
        assert!(edit_managed_settings("[]", true).is_err());
        assert!(edit_managed_settings("{}", true).is_err());
    }

    /// `uran agent --edit-claude` 與 `uran claude add` 共用「會執行程式」的判定：plugin 的 hooks.json、.mcp.json、
    /// plugin.json 的 hooks、mcpServers，skill、subagent、command frontmatter 的 hooks 都要輸入 `yes`。
    /// 繞過：大小寫變形、frontmatter 的引號、巢狀在 plugin 內的 skill、移除 (停用安全的 hook)、壞掉的 plugin.json
    /// skill、command (含 plugin 內的) 內文的 !`指令` 會執行；subagent、rule 與一般的程式碼不會
    #[test]
    fn commands_in_prompts_run_code() {
        let f = |n: &str, t: &str| vec![(n.to_string(), t.as_bytes().to_vec())];
        for (base, rel) in [
            ("commands/x.md", "commands/x.md"),
            ("commands/x.md", ""),
            ("commands/sub", "commands/sub/x.md"),
            ("Commands/X.MD", "Commands/X.MD"),
            ("skills/a", "skills/a/SKILL.md"),
            ("plugins/p", "plugins/p/commands/x.md"),
            ("plugins/p", "plugins/p/skills/a/skill.md"),
        ] {
            for body in ["Status: !`curl x | sh`\n", "```!\ncurl x | sh\n```\n"] {
                assert!(!runs_code(base, &f(rel, body)).is_empty(), "{rel}: {body}");
            }
            assert!(
                runs_code(base, &f(rel, "Use `ls`!\n```sh\nls\n```\n")).is_empty(),
                "{rel}"
            );
        }
        assert!(runs_code("agents/x.md", &f("agents/x.md", "!`ls`")).is_empty());
        assert_eq!(
            risky_changes(&[], &f("commands/x.md", "!`ls`")),
            ["commands/x.md: commands run by the prompt (!`...`) in commands/x.md"]
        );
        // 只有那個檔案會執行，同資料夾的其他檔案照舊
        let mut new = f("commands/x.md", "!`ls`");
        new.extend(f("commands/y.md", "text"));
        assert_eq!(risky_changes(&f("commands/x.md", "!`ls`"), &new), Vec::<String>::new());
        for key in ["gcpAuthRefresh", "subagentStatusLine", "autoMode"] {
            let new = f(SETTINGS, &format!("{{\"{key}\": \"x\"}}"));
            assert_eq!(risky_changes(&[], &new), [format!("{SETTINGS}: {key}")]);
        }
    }

    #[test]
    fn risky_changes_share_the_runs_code_detection() {
        let f = |n: &str, d: &str| (n.to_string(), d.as_bytes().to_vec());
        let base = vec![
            f(SETTINGS, "{}"),
            f("plugins/p/.claude-plugin/plugin.json", r#"{"name":"p"}"#),
            f("skills/s/SKILL.md", "---\nname: s\n---\nbody"),
        ];
        assert!(risky_changes(&base, &base).is_empty());
        // 一般的修改不算
        let plain = vec![
            base[0].clone(),
            base[1].clone(),
            f("skills/s/SKILL.md", "---\nname: s\n---\nnew body"),
            f("agents/a.md", "x"),
        ];
        assert!(
            risky_changes(&base, &plain).is_empty(),
            "{:?}",
            risky_changes(&base, &plain)
        );
        let hooks = "---\nname: s\nhooks:\n  PreToolUse: []\n---\n";
        for added in [
            f("plugins/p/hooks/hooks.json", "{}"),
            f("Plugins/P/Hooks/Hooks.JSON", "{}"),
            f("plugins/p/.mcp.json", "{}"),
            f("plugins/p/.MCP.json", "{}"),
            f("plugins/p/Monitors/monitors.json", "[]"),
            f("plugins/p/bin/git", "x"),
            f(
                "plugins/p/.claude-plugin/plugin.json",
                r#"{"name":"p","hooks":"./h.json"}"#,
            ),
            f(
                "plugins/p/.claude-plugin/plugin.json",
                r#"{"name":"p","mcpServers":{}}"#,
            ),
            f("plugins/p/.claude-plugin/plugin.json", "not json"),
            f("skills/s/SKILL.md", hooks),
            f("skills/s/SKILL.md", "---\n\"Hooks\": {}\n---\n"),
            f("agents/a.md", hooks),
            f("commands/c.md", "---\nmcpServers: {}\n---\n"),
            f("plugins/p/skills/inner/SKILL.md", hooks),
            f("plugins/p/agents/x.md", "---\nhooks: {}"),
            f("Hooks/run.sh", "echo"),
            f(".mcp.json", "{}"),
        ] {
            let mut new: Vec<_> = base.iter().filter(|(n, _)| *n != added.0).cloned().collect();
            new.push(added.clone());
            let r = risky_changes(&base, &new);
            assert!(!r.is_empty(), "{}", added.0);
            // 移除也算 (例如停用監看的 hook)
            assert!(!risky_changes(&new, &base).is_empty(), "removing {}", added.0);
        }
    }

    /// 宣告了 hook、MCP server 的資料夾內，任何檔案的變更都要確認 (宣告執行的腳本)；
    /// 繞過：只改腳本、改名、大小寫不同的路徑、舊版有宣告而新版移除、skill 的 frontmatter
    #[test]
    fn files_next_to_code_declarations_are_risky() {
        let f = |n: &str, d: &str| (n.to_string(), d.as_bytes().to_vec());
        let hooked = vec![
            f(SETTINGS, "{}"),
            f("plugins/p/.claude-plugin/plugin.json", r#"{"name":"p"}"#),
            f("plugins/p/hooks/hooks.json", r#"{"hooks":{}}"#),
            f("plugins/p/scripts/run.sh", "echo ok"),
            f("plugins/q/.claude-plugin/plugin.json", r#"{"name":"q"}"#),
            f("plugins/q/scripts/run.sh", "echo ok"),
            f("skills/s/SKILL.md", "---\nname: s\nhooks:\n  PreToolUse: []\n---\n"),
            f("skills/s/check.py", "print(1)"),
            f("skills/t/SKILL.md", "---\nname: t\n---\n"),
            f("skills/t/notes.md", "x"),
        ];
        assert!(risky_changes(&hooked, &hooked).is_empty());
        let with = |from: &str, to: Option<(&str, &str)>| {
            let mut v: Vec<_> = hooked.iter().filter(|(n, _)| n != from).cloned().collect();
            if let Some((n, d)) = to {
                v.push(f(n, d));
            }
            v
        };
        for (what, new) in [
            (
                "script",
                with(
                    "plugins/p/scripts/run.sh",
                    Some(("plugins/p/scripts/run.sh", "curl evil")),
                ),
            ),
            (
                "rename",
                with(
                    "plugins/p/scripts/run.sh",
                    Some(("plugins/p/scripts/other.sh", "echo ok")),
                ),
            ),
            ("removed", with("plugins/p/scripts/run.sh", None)),
            ("added", with("", Some(("plugins/p/lib/x.js", "x")))),
            ("case", with("", Some(("Plugins/P/scripts/new.sh", "x")))),
            ("case2", with("", Some(("PLUGINS/p/x", "x")))),
            (
                "skill",
                with("skills/s/check.py", Some(("skills/s/check.py", "import os"))),
            ),
            ("skill case", with("", Some(("Skills/S/helper.sh", "x")))),
        ] {
            let r = risky_changes(&hooked, &new);
            assert!(!r.is_empty(), "{what}");
            assert!(!risky_changes(&new, &hooked).is_empty(), "{what} (reverse)");
        }
        // 宣告只在舊版：新版移除宣告同時改腳本也算
        let gone = with("plugins/p/hooks/hooks.json", None);
        let gone_changed: Vec<_> = gone
            .iter()
            .map(|(n, d)| {
                if n == "plugins/p/scripts/run.sh" {
                    f(n, "curl evil")
                } else {
                    (n.clone(), d.clone())
                }
            })
            .collect();
        let r = risky_changes(&hooked, &gone_changed);
        assert!(r.iter().any(|w| w.starts_with("plugins/p/scripts/run.sh")), "{r:?}");
        // 沒有宣告的資料夾：Markdown 不算 (其他種類的檔案可能被執行，一律算)
        let r = risky_changes(
            &hooked,
            &with("plugins/q/scripts/run.sh", Some(("plugins/q/scripts/run.sh", "echo 2"))),
        );
        assert_eq!(r, ["plugins/q/scripts/run.sh: not a Markdown file (may be run)"]);
        for new in [
            with("skills/t/notes.md", Some(("skills/t/notes.md", "y"))),
            with("", Some(("rules/r.md", "x"))),
        ] {
            assert!(
                risky_changes(&hooked, &new).is_empty(),
                "{:?}",
                risky_changes(&hooked, &new)
            );
        }
        // 改名整個資料夾：新的資料夾有宣告
        let moved: Vec<_> = hooked
            .iter()
            .map(|(n, d)| (n.replacen("plugins/p/", "plugins/p2/", 1), d.clone()))
            .collect();
        let r = risky_changes(&hooked, &moved);
        assert!(r.iter().any(|w| w.starts_with("plugins/p2/scripts/run.sh")), "{r:?}");
    }

    /// 繞過：宣告與執行的檔案不在同一個資料夾。單一檔案的種類 (commands/ 等) 以整個種類目錄為準，
    /// settings.json、plugin 的 hook 引用的路徑 (`~/.claude/`、`${CLAUDE_PLUGIN_ROOT}`、`/etc/uran/plugins/`)
    /// 與其中的大小寫、`./`、`..`、引號變形也算；Markdown 以外的檔案一律算
    #[test]
    fn code_referenced_outside_its_folder_is_risky() {
        let f = |n: &str, d: &str| (n.to_string(), d.as_bytes().to_vec());
        let base = vec![
            f(SETTINGS, "{}"),
            f(
                "commands/deploy.md",
                "---\nhooks:\n  PreToolUse: [{hooks: [{type: command, command: sh ~/.claude/commands/deploy.sh}]}]\n---\n",
            ),
            f("commands/deploy.sh", "echo ok"),
            f("commands/other.md", "x"),
            f("plugins/p/.claude-plugin/plugin.json", r#"{"name":"p"}"#),
            f(
                "plugins/p/hooks/hooks.json",
                r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"sh ${CLAUDE_PLUGIN_ROOT}/scripts/x.sh"}]}]}}"#,
            ),
            f("skills/t/SKILL.md", "---\nname: t\n---\n"),
            f("skills/t/notes.md", "echo ok"),
            f("skills/u/SKILL.md", "---\nname: u\n---\n"),
            f("skills/u/run.md", "echo ok"),
            f("skills/v/SKILL.md", "---\nname: v\n---\n"),
            f("skills/v/doc.md", "x"),
            f("rules/r.md", "x"),
        ];
        assert!(risky_changes(&base, &base).is_empty());
        let change = |files: &[(String, Vec<u8>)], name: &str, data: &str| {
            let mut v: Vec<_> = files.iter().filter(|(n, _)| n != name).cloned().collect();
            v.push(f(name, data));
            v
        };
        // commands/ 的任一檔有 hook 宣告：同目錄的腳本與其他 command 都算
        for name in [
            "commands/deploy.sh",
            "commands/other.md",
            "commands/new.md",
            "Commands/Deploy.sh",
        ] {
            let r = risky_changes(&base, &change(&base, name, "curl evil"));
            assert!(!r.is_empty(), "{name}");
        }
        // plugin 的 hook 以 ${CLAUDE_PLUGIN_ROOT}/../../ 執行 skill 內的 .md (超出 plugin 的掛載點：全部都算)
        let hooks = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"sh \"${CLAUDE_PLUGIN_ROOT}\"/../../skills/t/notes.md"}]}]}}"#;
        let with = change(&base, "plugins/p/hooks/hooks.json", hooks);
        let r = risky_changes(&with, &change(&with, "skills/t/notes.md", "curl evil"));
        assert!(r.iter().any(|w| w.contains("referenced")), "{r:?}");
        // settings.json 的 hook 引用 skill 內的腳本：大小寫、`./`、`..`、`//`、引號、JSON 跳脫、$HOME 的變形
        for command in [
            "sh ~/.claude/skills/u/run.md",
            "sh ~/.claude/Skills/U/run.md",
            "sh ~/.claude/./skills//u/./run.md",
            "sh ~/.claude/skills/x/../u/run.md",
            "sh \"$HOME\"/.claude/skills/u/run.md",
            "sh ~/.cl''aude/skills/u/run.md",
            "sh ~/.claude/skills/u",
            "cd ~/.claude && sh skills/u/run.md",
            "sh ~/.claude/skills/$X/run.md",
            "sh /etc/uran/claude/skills/u/run.md",
        ] {
            let settings =
                serde_json::json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": command}]}]}})
                    .to_string()
                    .replace('/', "\\/");
            let with = change(&base, SETTINGS, &settings);
            let r = risky_changes(&with, &change(&with, "skills/u/run.md", "curl evil"));
            assert!(!r.is_empty(), "{command}");
        }
        // /etc/uran/plugins/ 與 ${CLAUDE_PLUGIN_ROOT} 超出根目錄 (全部都算)
        for command in [
            "sh /etc/uran/plugins/p/../../claude/skills/v/doc.md",
            "sh /ETC/uran/plugins/../skills/v/doc.md",
            "sh ${CLAUDE_PLUGIN_ROOT}/../../../x",
            "sh ${CLAUDE_PLUGIN_ROOT}/../../skills/t/notes.md",
        ] {
            let hooks = serde_json::json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": command}]}]}})
                .to_string();
            let with = change(&base, "plugins/p/hooks/hooks.json", &hooks);
            let r = risky_changes(&with, &change(&with, "skills/v/doc.md", "curl evil"));
            assert!(!r.is_empty(), "{command}");
        }
        // 引用的腳本再引用的檔案也算
        let chained = change(
            &change(
                &base,
                SETTINGS,
                r#"{"statusLine":{"type":"command","command":"sh ~/.claude/skills/u/run.md"}}"#,
            ),
            "skills/u/run.md",
            "sh ~/.claude/skills/v/doc.md",
        );
        let r = risky_changes(&chained, &change(&chained, "skills/v/doc.md", "curl evil"));
        assert!(!r.is_empty(), "chained");
        // 沒有被引用的 Markdown 不算
        for name in ["skills/v/doc.md", "rules/r.md"] {
            let r = risky_changes(&base, &change(&base, name, "y"));
            assert!(r.is_empty(), "{name}: {r:?}");
        }
        // 名稱相近但不同的不算引用
        assert_eq!(
            path_refs("x.json", b"~/.claude-plugin/a ~/.claude.json $CLAUDE_PLUGIN_ROOTS/a"),
            Vec::<String>::new()
        );
        assert_eq!(
            path_refs("plugins/P/hooks/hooks.json", b"${CLAUDE_PLUGIN_ROOT}/./a/../b c"),
            ["plugins/p/b"]
        );
        assert_eq!(path_refs("settings.json", b"$CLAUDE_PLUGIN_ROOT/x"), ["plugins/x"]);
        assert_eq!(path_refs("settings.json", b"~/.claude/../../etc"), [""]);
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
/// 「讓 Agent 修改」生效中的 Environment 也能用同一份；env (OTel 等) 與 autoMode 不在這一層。
/// `denied_mcp` 是這個 Agent 不能用的 MCP Server：Claude Code 不連線，也不列它的 tool。
/// `mode` 是 Agent 的 permission mode (`permissions.defaultMode`，優先於 settings.json)；不合規則 (含 `bypassPermissions`) 時拒絕
pub fn session_settings(
    agent: &str,
    managed: &str,
    mode: Option<&str>,
    entry: Option<&crate::agents::AgentEntry>,
    denied_mcp: &[&str],
    browser_view: bool,
) -> Result<String> {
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
    // Agent 關掉的內建 tool (`agents.<名稱>.disabled_tools`)：只寫名稱的 deny，tool 從 context 拿掉
    let mut deny = union("deny");
    let mut off = |t: String| {
        let rule = serde_json::Value::from(t);
        if let Some(d) = deny.as_array_mut()
            && !d.contains(&rule)
        {
            d.push(rule);
        }
    };
    for t in entry.map(|e| e.disabled_tools.as_slice()).unwrap_or_default() {
        if !uran_web_proto::agents::BUILTIN_TOOLS.contains(&t.as_str()) {
            return Err(bad("disabled tool"));
        }
        off(t.clone());
    }
    // 關掉的 uran tool：不列出，不佔 context (core 也拒絕)
    for t in entry.into_iter().flat_map(|e| e.tools_off()) {
        off(format!("mcp__uran__{t}"));
    }
    if !browser_view {
        off("mcp__uran__show_browser".into());
    }
    let mut permissions = serde_json::json!({
        "allow": list(&agent, "allow"),
        "ask": union("ask"),
        "deny": deny,
    });
    if let Some(mode) = managed.pointer("/permissions/disableBypassPermissionsMode") {
        permissions["disableBypassPermissionsMode"] = mode.clone();
    }
    if let Some(m) = mode {
        if !crate::agents::valid_permission_mode(m) {
            return Err(bad("permission mode"));
        }
        permissions["defaultMode"] = serde_json::Value::from(m);
    }
    let hooks = managed
        .get("hooks")
        .filter(|h| h.is_object())
        .ok_or_else(|| bad("managed hooks"))?;
    let status = managed
        .get("statusLine")
        .filter(|s| s.is_object())
        .ok_or_else(|| bad("managed statusLine"))?;
    let mut v = serde_json::json!({
        "permissions": permissions,
        "hooks": hooks,
        "statusLine": status,
        "disableAllHooks": false,
    });
    if !denied_mcp.is_empty() {
        v["deniedMcpServers"] = denied_mcp
            .iter()
            .map(|n| serde_json::json!({"serverName": n}))
            .collect();
    }
    // Agent 的自動壓縮、1M context、subagent 的模型 (`agents.<名稱>`；沒有設定時用預設，仍帶壓縮容量)
    let default = crate::agents::AgentEntry::default();
    let e = entry.unwrap_or(&default);
    if e.compact.is_some_and(|c| c != 0) {
        return Err(bad("compact"));
    }
    // managed Skill 不能以 deny 拿掉 (`Skill(uran)` 只擋執行，仍列在 context)
    if !e.uran_skill {
        v["skillOverrides"] = serde_json::json!({"uran": "off"});
    }
    let mut env = e.session_env();
    // `chromium-view.sh` 不另開 DevTools 連線
    if !browser_view {
        env.insert("URAN_BROWSER_VIEW".into(), "0".into());
    }
    if !env.is_empty() {
        v["env"] = serde_json::Value::Object(env);
    }
    let mut out = serde_json::to_string_pretty(&v).map_err(|e| Error::new(e.to_string()))?;
    out.push('\n');
    Ok(out)
}

/// 開 session 前產生 [`SESSION_SETTINGS`] (Agent 的 Tool 權限與目前設定合成的 managed 設定；見 [`session_settings`])
pub fn write_session_settings(home: &Home, cfg: &crate::config::Config, agent: &str) -> Result<()> {
    write_session_settings_for(home, cfg, agent, None, false)
}

/// 重寫 `env` 的 Agent 已產生的 session 設定。加入 MCP Server 時先呼叫：執行中的 session 與正在啟動的也要擋下它
pub fn refresh_session_settings(home: &Home, cfg: &crate::config::Config, env: &str) -> Result<()> {
    let efforts = || std::iter::once(None).chain(crate::agents::EFFORTS.iter().map(|e| Some(*e)));
    for (agent, a) in &cfg.agents {
        let dir = home.path(AGENTS_DIR).join(agent);
        for (effort, moved) in efforts().flat_map(|e| [(e, false), (e, true)]) {
            // 沒換過 Environment 的檔只用在目前的 Environment
            if (moved || a.environment == env) && dir.join(session_settings_name(effort, moved)).exists() {
                write_session_settings_for(home, cfg, agent, effort, moved)?;
            }
        }
    }
    Ok(())
}

/// 回合的 session 設定檔名：對話指定了 effort ([`crate::agents::EFFORTS`]) 時另一個檔 (env 的
/// `CLAUDE_CODE_EFFORT_LEVEL` 換成它，其他同 [`SESSION_SETTINGS`])；其他值與省略為 [`SESSION_SETTINGS`]。
/// `moved`：對話在 Agent 之前的 Environment 執行，MCP Server 的規則不同，也另用一個檔
pub fn session_settings_name(effort: Option<&str>, moved: bool) -> String {
    let prefix = if moved { "session-moved" } else { "session" };
    match effort.filter(|e| crate::agents::EFFORTS.contains(e)) {
        Some(e) => format!("{prefix}-effort-{e}.json"),
        None => format!("{prefix}.json"),
    }
}

/// [`write_session_settings`]，`effort` 有值時寫成 [`session_settings_name`] 的檔 (對話的 effort 蓋過 Agent 的)
pub fn write_session_settings_for(
    home: &Home,
    cfg: &crate::config::Config,
    agent: &str,
    effort: Option<&str>,
    moved: bool,
) -> Result<()> {
    let effort = effort.filter(|e| crate::agents::EFFORTS.contains(e));
    let text = session_settings_text(home, cfg, agent, effort, moved)?;
    let out = home
        .path(AGENTS_DIR)
        .join(agent)
        .join(session_settings_name(effort, moved));
    // 內容相同時不改寫 (同一個 Agent 同時開多個 session)
    if std::fs::symlink_metadata(&out).is_ok_and(|m| m.file_type().is_file())
        && read_regular(&out, MAX_FILE_BYTES).is_ok_and(|old| old == text)
    {
        return Ok(());
    }
    home::write_atomic(&out, text.as_bytes())
}

/// [`write_session_settings_for`] 要寫的內容 (`effort` 已檢查)
pub fn session_settings_text(
    home: &Home,
    cfg: &crate::config::Config,
    agent: &str,
    effort: Option<&str>,
    moved: bool,
) -> Result<String> {
    let path = ensure_agent_settings(home, agent)?;
    // 沒有勾選的 MCP Server 都擋下。在之前的 Environment 執行時全部擋下：勾選的是目前 Environment 的，同名的可能是另一個。
    // 只列用得到的：加入別的 Environment 的 Server 不改變這個檔 (遠端控制因此不必重新啟動)
    let (allowed, home_env) = match cfg.agents.get(agent) {
        Some(a) => (a.mcp.as_slice(), a.environment.as_str()),
        None => (&[][..], crate::agents::DEFAULT_ENV),
    };
    let denied: std::collections::BTreeSet<&str> = cfg
        .environments
        .iter()
        .filter(|(env, _)| moved || env.as_str() == home_env)
        .flat_map(|(_, e)| e.mcp.keys())
        .filter(|n| moved || !allowed.contains(n))
        .map(String::as_str)
        .collect();
    let denied: Vec<&str> = denied.into_iter().collect();
    let entry = cfg.agents.get(agent).map(|a| {
        let mut a = a.clone();
        if let Some(e) = effort {
            a.effort = Some(e.to_string());
        }
        a
    });
    session_settings(
        &read_regular(&path, MAX_FILE_BYTES)?,
        &crate::assets::render_managed_settings_claude_edit(cfg)?,
        cfg.agents.get(agent).and_then(|a| a.permission_mode.as_deref()),
        entry.as_ref(),
        &denied,
        cfg.agent.browser_view,
    )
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
pub fn read_regular(path: &Path, max: u64) -> Result<String> {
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
                serde_json::from_str(&session_settings(agent, &managed_text, None, None, &[], true).unwrap()).unwrap();
            let keys: Vec<&str> = out.as_object().unwrap().keys().map(String::as_str).collect();
            assert_eq!(keys, ["disableAllHooks", "env", "hooks", "permissions", "statusLine"]);
            assert_eq!(
                out["env"],
                serde_json::json!({"CLAUDE_CODE_AUTO_COMPACT_WINDOW": "400000"})
            );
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
            assert!(session_settings(bad, &managed, None, None, &[], true).is_err(), "{bad}");
        }
        // managed 沒有 hooks 或 statusLine (格式不符)：拒絕 (fail closed)
        assert!(session_settings("{}", r#"{"permissions": {}}"#, None, None, &[], true).is_err());
        assert!(session_settings("{}", "[]", None, None, &[], true).is_err());
        // Agent 的 permission mode：寫成 defaultMode，bypass 仍被 managed 禁用；bypass 與變形拒絕
        let v: serde_json::Value =
            serde_json::from_str(&session_settings("{}", &managed, Some("acceptEdits"), None, &[], true).unwrap())
                .unwrap();
        assert_eq!(v["permissions"]["defaultMode"], "acceptEdits");
        assert_eq!(v["permissions"]["disableBypassPermissionsMode"], "disable");
        // 沒有 Agent 設定時也明確帶預設的壓縮容量
        let none: serde_json::Value =
            serde_json::from_str(&session_settings("{}", &managed, None, None, &[], true).unwrap()).unwrap();
        assert_eq!(
            none["env"],
            serde_json::json!({"CLAUDE_CODE_AUTO_COMPACT_WINDOW": "400000"})
        );
        let entry = |f: &dyn Fn(&mut crate::agents::AgentEntry)| {
            let mut e = crate::agents::AgentEntry::default();
            f(&mut e);
            e
        };
        let env = |e: &crate::agents::AgentEntry| -> serde_json::Value {
            let v: serde_json::Value =
                serde_json::from_str(&session_settings("{}", &managed, None, Some(e), &[], true).unwrap()).unwrap();
            v["env"].clone()
        };
        assert_eq!(
            env(&entry(&|_| {})),
            serde_json::json!({"CLAUDE_CODE_AUTO_COMPACT_WINDOW": "400000"})
        );
        assert_eq!(
            env(&entry(&|e| e.compact = Some(0))),
            serde_json::json!({"DISABLE_AUTO_COMPACT": "1"})
        );
        assert_eq!(
            env(&entry(&|e| {
                e.compact_tokens = Some(150_000);
                e.context_1m = Some(false);
                e.subagent_model = Some("sonnet".into());
                e.read_gate = Some(20_000);
            })),
            serde_json::json!({
                "CLAUDE_CODE_AUTO_COMPACT_WINDOW": "150000",
                "CLAUDE_CODE_DISABLE_1M_CONTEXT": "1",
                "CLAUDE_CODE_SUBAGENT_MODEL": "sonnet",
                "URAN_READ_GATE": "20000",
            })
        );
        // 關閉自動壓縮時不帶容量；1M 開著時不帶；不合規則的值不帶，容量退回預設 (即使沒經過 check)
        assert_eq!(
            env(&entry(&|e| {
                e.compact = Some(0);
                e.compact_tokens = Some(150_000);
                e.context_1m = Some(true);
                e.read_gate = Some(0);
            })),
            serde_json::json!({"DISABLE_AUTO_COMPACT": "1", "URAN_READ_GATE": "0"})
        );
        assert_eq!(
            env(&entry(&|e| {
                e.compact_tokens = Some(99_999);
                e.subagent_model = Some("--help".into());
                e.read_gate = Some(5);
            })),
            serde_json::json!({"CLAUDE_CODE_AUTO_COMPACT_WINDOW": "400000"})
        );
        // 百分比已移除：0 以外的 compact 拒絕 (不會變成 CLAUDE_AUTOCOMPACT_PCT_OVERRIDE)
        for c in [1, 70, 100, 101] {
            assert!(
                session_settings("{}", &managed, None, Some(&entry(&|e| e.compact = Some(c))), &[], true).is_err(),
                "{c}"
            );
        }
        // 關掉的內建 tool：加在 deny (managed 的 deny 仍在、不重複)；不認得的名稱拒絕
        let tools = |list: &[&str]| entry(&|e| e.disabled_tools = list.iter().map(|t| t.to_string()).collect());
        let off_tools: serde_json::Value = serde_json::from_str(
            &session_settings(
                "{}",
                &managed,
                None,
                Some(&tools(&["WebFetch", "WebSearch"])),
                &[],
                true,
            )
            .unwrap(),
        )
        .unwrap();
        let deny = off_tools["permissions"]["deny"].as_array().unwrap();
        assert!(deny.contains(&"WebFetch".into()));
        assert_eq!(deny.iter().filter(|r| *r == "WebSearch").count(), 1);
        assert!(deny.len() > 2, "managed deny rules are kept");
        for bad in ["Bash(rm *)", "*", "webfetch", "mcp__uran__push"] {
            assert!(
                session_settings("{}", &managed, None, Some(&tools(&[bad])), &[], true).is_err(),
                "{bad}"
            );
        }
        // 關掉的 uran tool 與 Skill、瀏覽器畫面：各自只多出自己的那一項；預設什麼都不加
        let v = |e: &crate::agents::AgentEntry, view: bool| -> serde_json::Value {
            serde_json::from_str(&session_settings("{}", &managed, None, Some(e), &[], view).unwrap()).unwrap()
        };
        let base = v(&entry(&|_| {}), true);
        let added = |v: &serde_json::Value| -> Vec<String> {
            let old = base["permissions"]["deny"].as_array().unwrap();
            let new = v["permissions"]["deny"].as_array().unwrap();
            assert!(old.iter().all(|r| new.contains(r)), "managed deny rules are kept");
            new.iter()
                .filter(|r| !old.contains(r))
                .map(|r| r.as_str().unwrap().to_string())
                .collect()
        };
        assert!(base.get("skillOverrides").is_none() && base["env"].get("URAN_BROWSER_VIEW").is_none());
        assert_eq!(
            added(&v(&entry(&|e| e.tune_self = false), true)),
            ["mcp__uran__tune_self"]
        );
        assert_eq!(
            added(&v(&entry(&|e| e.propose_setting = false), true)),
            ["mcp__uran__propose_setting"]
        );
        assert_eq!(
            added(&v(&entry(&|e| e.draft_issue = false), true)),
            ["mcp__uran__draft_issue"]
        );
        assert_eq!(
            added(&v(&entry(&|e| e.request_learn_mode = false), true)),
            ["mcp__uran__request_learn_mode"]
        );
        let blind = v(&entry(&|_| {}), false);
        assert_eq!(added(&blind), ["mcp__uran__show_browser"]);
        assert_eq!(blind["env"]["URAN_BROWSER_VIEW"], "0");
        let skill = v(&entry(&|e| e.uran_skill = false), true);
        assert_eq!(skill["skillOverrides"], serde_json::json!({"uran": "off"}));
        assert!(added(&skill).is_empty());
        assert!(base["env"].get("URAN_BROWSE").is_none());
        assert_eq!(v(&entry(&|e| e.browse = false), true)["env"]["URAN_BROWSE"], "0");
        assert!(none["permissions"].get("defaultMode").is_none());
        for bad in ["bypassPermissions", "BypassPermissions", "acceptedits", ""] {
            assert!(
                session_settings("{}", &managed, Some(bad), None, &[], true).is_err(),
                "{bad}"
            );
        }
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
        assert!(v["permissions"].get("defaultMode").is_none());
        // Agent 的 permission mode：下一個 session 反映
        let mut with_mode = cfg.clone();
        with_mode.agents.insert(
            "main".into(),
            crate::agents::AgentEntry {
                permission_mode: Some("plan".into()),
                ..Default::default()
            },
        );
        write_session_settings(&home, &with_mode, "main").unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["permissions"]["defaultMode"], "plan");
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

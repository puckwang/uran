//! Agent 的記憶檔 (`docs/backup.md`、`docs/hosts.md`「記憶」)：Claude Code 自己記的 `memory/*.md`，與 Agent 資料夾的
//! `CLAUDE.md`、`CLAUDE.local.md`。都在 agent 寫得到的位置：讀寫都不跟隨 symlink，只收一般的 `.md`，限制大小與數量。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::agents;
use crate::error::{Error, Result};
use crate::home::{self, Home};

/// 單檔與每個 Agent 的上限
pub const MAX_FILE: u64 = 256 * 1024;
pub const MAX_FILES: usize = 500;
/// Agent 資料夾的 `CLAUDE.md`
pub const FOLDER: &str = "CLAUDE.md";
/// 只對這台電腦成立的事：不同步，只備份
pub const LOCAL: &str = "CLAUDE.local.md";
/// Claude Code 自己記的檔案，在清單中的前綴
pub const NOTES: &str = "memory/";

/// 檔案的名稱 (`memory/<檔名>.md`、`CLAUDE.md`、`CLAUDE.local.md`) → 內容
pub type Files = BTreeMap<String, Vec<u8>>;

/// 讀到的內容，與不收的檔案 (原因)
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Read {
    pub files: Files,
    pub skipped: Vec<String>,
    /// 有這個檔案，但讀不到內容或不能收 (不是刪除了)
    pub held: Vec<String>,
    /// 太多，沒有全部列出
    pub full: bool,
}

/// 可以收的名稱
pub fn valid(name: &str) -> bool {
    match name.strip_prefix(NOTES) {
        None => name == FOLDER || name == LOCAL,
        Some(f) => {
            f.len() <= 200
                && f.len() > 3
                && f.ends_with(".md")
                && !f.starts_with('.')
                && !f.contains(['/', '\\'])
                && !f.chars().any(|c| c.is_control() || crate::sanitize::is_unsafe(c))
        }
    }
}

/// `name` 在主機上的位置：(agent 寫不到的上層, 相對路徑)
fn place(home: &Home, workspace: &Path, agent: &str, name: &str) -> Result<(PathBuf, PathBuf)> {
    if !agents::valid_name(agent) || !valid(name) {
        return Err(Error::new(format!("{agent}: {name:?} is not a memory file")));
    }
    Ok(match name.strip_prefix(NOTES) {
        Some(f) => (home.path(home::AGENT), notes(agent).join(f)),
        None => (workspace.to_path_buf(), Path::new(agent).join(name)),
    })
}

/// Claude Code 以工作目錄 (`/workspace/<agent>`) 命名專案的目錄
fn notes(agent: &str) -> PathBuf {
    Path::new("claude/projects")
        .join(format!("-workspace-{agent}"))
        .join("memory")
}

/// Agent 的資料夾在虛擬機：`CLAUDE.md`、`CLAUDE.local.md` 主機讀不到，由每天的備份處理 (`commands/vm_files.rs`)
fn in_vm(home: &Home, agent: &str) -> Result<bool> {
    crate::vm_files::placement(home).map(|p| p.contains_key(agent))
}

/// Claude Code 自己記的檔案 (`memory/<檔名>.md`)，與名稱不能收的
fn note_names(home: &Home, agent: &str) -> Result<(Vec<String>, Vec<String>)> {
    let (mut names, mut skipped) = (Vec::new(), Vec::new());
    let base = home.path(home::AGENT);
    if real_dirs(&base, &notes(agent)) {
        let dir = base.join(notes(agent));
        let entries = std::fs::read_dir(&dir).map_err(|e| Error::io(dir.display(), e))?;
        for e in entries.flatten().take(10_000) {
            match e.file_name().to_str().map(|n| format!("{NOTES}{n}")) {
                Some(n) if valid(&n) => names.push(n),
                // Claude Code 的其他檔案 (不是 .md) 本來就不收，不必說
                Some(n) if !n.ends_with(".md") => {}
                n => skipped.push(format!(
                    "{agent}/{}: invalid name",
                    n.unwrap_or_else(|| "(not UTF-8)".into())
                )),
            }
        }
    }
    Ok((names, skipped))
}

/// 一個記憶檔 ([`notes_of`])
#[derive(Debug, PartialEq, Eq)]
pub struct Note {
    /// 檔名，不含 [`NOTES`]
    pub file: String,
    pub bytes: u64,
    pub modified_ms: i64,
    /// 太大、不是 UTF-8 或不能收時為 `None`
    pub text: Option<String>,
}

/// Claude Code 自己記的檔案，最多 [`MAX_FILES`] 個；第二個值為還有沒列出的。不是一般檔案的不列
pub fn notes_of(home: &Home, agent: &str) -> Result<(Vec<Note>, bool)> {
    if !agents::valid_name(agent) {
        return Err(Error::new(format!("{agent:?} is not an agent")));
    }
    let (mut names, _) = note_names(home, agent)?;
    names.sort();
    let more = names.len() > MAX_FILES;
    names.truncate(MAX_FILES);
    Ok((names.iter().filter_map(|n| note(home, agent, n)).collect(), more))
}

/// 全部的記憶檔原本的樣子 (備份用)，合計最多 `max` 位元組。有讀不到的就拒絕，不少留
pub fn raw_notes(home: &Home, agent: &str, max: u64) -> Result<Vec<(String, Vec<u8>)>> {
    if !agents::valid_name(agent) {
        return Err(Error::new(format!("{agent:?} is not an agent")));
    }
    let (names, skipped) = note_names(home, agent)?;
    if let Some(bad) = skipped.first() {
        return Err(Error::new(format!("cannot back up {bad}")));
    }
    let (base, mut left, mut out) = (home.path(home::AGENT), max, Vec::new());
    for n in names {
        let rel = notes(agent).join(n.strip_prefix(NOTES).unwrap_or(&n));
        let data =
            home::read_under(&base, &rel, left).map_err(|e| Error::new(format!("cannot back up {n}: {}", e.0)))?;
        if let Some(d) = data {
            left = left.saturating_sub(d.len() as u64);
            out.push((n, d));
        }
    }
    Ok(out)
}

/// `name` 含 [`NOTES`]；沒有這個檔案或不是一般檔案時為 `None`
pub fn note(home: &Home, agent: &str, name: &str) -> Option<Note> {
    let file = name
        .strip_prefix(NOTES)
        .filter(|_| agents::valid_name(agent) && valid(name))?;
    let (base, rel) = (home.path(home::AGENT), notes(agent).join(file));
    if !real_dirs(&base, &notes(agent)) {
        return None;
    }
    let m = std::fs::symlink_metadata(base.join(&rel))
        .ok()
        .filter(|m| m.is_file())?;
    let text = home::read_under(&base, &rel, MAX_FILE).ok().flatten();
    Some(Note {
        file: file.into(),
        bytes: m.len(),
        modified_ms: m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as i64),
        text: text.and_then(|d| String::from_utf8(d).ok()),
    })
}

/// 讀取一個 Agent 的全部記憶檔。單一檔案不能收時略過並說明，不影響其他檔案
pub fn read(home: &Home, workspace: &Path, agent: &str) -> Result<Read> {
    let (found, skipped) = note_names(home, agent)?;
    let mut out = Read {
        skipped,
        ..Read::default()
    };
    let mut names = vec![FOLDER.to_string(), LOCAL.to_string()];
    names.extend(found);
    names.sort();
    if names.len() > MAX_FILES {
        out.skipped.push(format!("{agent}: more than {MAX_FILES} memory files"));
        names.truncate(MAX_FILES);
        out.full = true;
    }
    let in_vm = in_vm(home, agent)?;
    for n in names {
        if in_vm && !n.starts_with(NOTES) {
            // workspace 的資料夾只有說明：不能當成使用者刪除了這兩個檔案
            out.held.push(n);
            continue;
        }
        let (base, rel) = place(home, workspace, agent, &n)?;
        match home::read_under(&base, &rel, MAX_FILE) {
            Ok(Some(d)) if std::str::from_utf8(&d).is_ok() => {
                out.files.insert(n, d);
            }
            Ok(Some(_)) => {
                out.skipped.push(format!("{agent}/{n}: not UTF-8"));
                out.held.push(n);
            }
            Ok(None) => {}
            Err(e) => {
                out.skipped.push(format!("{agent}/{n}: {}", e.0));
                out.held.push(n);
            }
        }
    }
    Ok(out)
}

/// `rel` 的每一層都是真的目錄
fn real_dirs(base: &Path, rel: &Path) -> bool {
    let mut cur = base.to_path_buf();
    rel.components().all(|c| {
        cur.push(c);
        std::fs::symlink_metadata(&cur).is_ok_and(|m| m.is_dir())
    })
}

/// 寫入 (`None` 為刪除)。呼叫前要確認這個 Agent 沒有回合在執行
pub fn write(home: &Home, workspace: &Path, agent: &str, name: &str, data: Option<&[u8]>) -> Result<()> {
    let (base, rel) = place(home, workspace, agent, name)?;
    if !name.starts_with(NOTES) && in_vm(home, agent)? {
        return Err(Error::new(format!(
            "{agent}/{name}: the files of {agent} are in the VM"
        )));
    }
    let path = base.join(&rel);
    let Some(data) = data else {
        if !real_dirs(&base, rel.parent().unwrap_or(Path::new(""))) {
            return Ok(());
        }
        return match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Ok(m) if m.is_file() => std::fs::remove_file(&path).map_err(|e| Error::io(path.display(), e)),
            _ => Err(Error::new(format!("{}: must be a regular file", path.display()))),
        };
    };
    if data.len() as u64 > MAX_FILE || std::str::from_utf8(data).is_err() {
        return Err(Error::new(format!("{agent}/{name}: too large or not UTF-8")));
    }
    let dir = home::create_dirs_nofollow(&base, rel.parent().unwrap_or(Path::new("")))?;
    home::write_atomic(&dir.join(rel.file_name().unwrap_or_default()), data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, Home, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("uran")).unwrap();
        let ws = tmp.path().join("ws");
        std::fs::create_dir_all(ws.join("main")).unwrap();
        std::fs::create_dir_all(home.path(home::AGENT)).unwrap();
        (tmp, home, ws)
    }

    #[test]
    fn written_files_are_read_back_and_removed() {
        let (_t, home, ws) = fixture();
        for n in ["memory/a.md", "CLAUDE.md", "CLAUDE.local.md"] {
            write(&home, &ws, "main", n, Some(n.as_bytes())).unwrap();
        }
        let r = read(&home, &ws, "main").unwrap();
        assert_eq!(
            r.files.keys().collect::<Vec<_>>(),
            ["CLAUDE.local.md", "CLAUDE.md", "memory/a.md"]
        );
        assert_eq!(r.files["memory/a.md"], b"memory/a.md");
        write(&home, &ws, "main", "memory/a.md", None).unwrap();
        write(&home, &ws, "main", "memory/none.md", None).unwrap();
        assert_eq!(read(&home, &ws, "main").unwrap().files.len(), 2);
    }

    /// 檔案在虛擬機：主機上的 CLAUDE.md 不是 Agent 的，不收也不寫，也不當成刪除；其他記憶照常
    #[test]
    fn files_in_the_vm_are_held_not_deleted() {
        let (_t, home, ws) = fixture();
        write(&home, &ws, "main", "memory/a.md", Some(b"a")).unwrap();
        std::fs::write(ws.join("main/CLAUDE.md"), "leftover").unwrap();
        crate::vm_files::save(
            &home,
            &crate::vm_files::State {
                agents: crate::vm_files::placed(&["main"]),
                ..Default::default()
            },
        )
        .unwrap();
        let r = read(&home, &ws, "main").unwrap();
        assert_eq!(r.files.keys().collect::<Vec<_>>(), ["memory/a.md"]);
        assert_eq!(r.held, ["CLAUDE.local.md", "CLAUDE.md"]);
        assert!(write(&home, &ws, "main", "CLAUDE.md", Some(b"x")).is_err());
        assert!(write(&home, &ws, "main", "CLAUDE.md", None).is_err());
        write(&home, &ws, "main", "memory/a.md", Some(b"b")).unwrap();
        assert_eq!(std::fs::read(ws.join("main/CLAUDE.md")).unwrap(), b"leftover");
        // 不知道在哪裡時不當成在 workspace
        std::fs::write(home.path("state/vm-files.toml"), "x").unwrap();
        assert!(read(&home, &ws, "main").is_err());
    }

    #[test]
    fn names_cannot_leave_the_folder() {
        for n in [
            "memory/../x.md",
            "memory/a/b.md",
            "memory/.md",
            "memory/.x.md",
            "memory/x.sh",
            "memory/x\\y.md",
            "memory/a\u{202e}b.md",
            "memory/a\nb.md",
            "../CLAUDE.md",
            ".claude/settings.json",
            "claude.md",
            "",
        ] {
            assert!(!valid(n), "{n:?}");
        }
        let (_t, home, ws) = fixture();
        assert!(write(&home, &ws, "../x", "CLAUDE.md", Some(b"x")).is_err());
    }

    #[test]
    fn links_and_odd_files_are_not_followed() {
        use std::os::unix::fs::symlink;
        let (t, home, ws) = fixture();
        let out = t.path().join("secret.md");
        std::fs::write(&out, "secret").unwrap();
        symlink(&out, ws.join("main/CLAUDE.md")).unwrap();
        std::fs::hard_link(&out, ws.join("main/CLAUDE.local.md")).unwrap();
        write(&home, &ws, "main", "memory/ok.md", Some(b"ok")).unwrap();
        let dir = home.path(home::AGENT).join(notes("main"));
        symlink(&out, dir.join("link.md")).unwrap();
        std::fs::write(dir.join("big.md"), vec![b'a'; MAX_FILE as usize + 1]).unwrap();
        std::fs::write(dir.join("bin.md"), [0xff, 0xfe]).unwrap();
        let r = read(&home, &ws, "main").unwrap();
        assert_eq!(r.files.keys().collect::<Vec<_>>(), ["memory/ok.md"]);
        assert_eq!(r.skipped.len(), 5, "{:?}", r.skipped);
        assert!(write(&home, &ws, "main", "CLAUDE.md", Some(b"x")).is_err());
        assert!(write(&home, &ws, "main", "CLAUDE.md", None).is_err());
        assert_eq!(std::fs::read(&out).unwrap(), b"secret");
        // 上層是 symlink
        std::fs::remove_dir_all(&dir).unwrap();
        symlink(t.path(), &dir).unwrap();
        assert!(read(&home, &ws, "main").unwrap().files.is_empty());
        assert!(write(&home, &ws, "main", "memory/x.md", Some(b"x")).is_err());
        write(&home, &ws, "main", "memory/secret.md", None).unwrap();
        assert!(out.exists());
    }
}

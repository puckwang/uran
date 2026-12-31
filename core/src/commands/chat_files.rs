//! 對話中提到的檔案 (`docs/web/chats.md`「檔案」)：文字在 WebUI 檢視 (`chats.file`)，或在主機上以本機的 App 開啟
//! (`chats.file_open`)；使用者貼上的主機路徑換成容器內的 ([`to_container`])。
//!
//! 檢視的內容在 Agent 的容器內以 agent 的身分讀，不在主機上讀 workspace (agent 可以在檢查之後把目錄換成 symlink)，
//! 並遮蔽 uran 保存的秘密。
//!
//! 檔案是 Agent 寫的，不交給系統依類型選 App (`.command`、`.app`、`.html` 會執行內容)：文字用 `web.text_app` 的文字編輯器，
//! 圖片與 PDF 固定用「預覽程式」，其他只在 Finder 標出位置。檢查之後檔案被換掉時，開的仍是這幾個 App；換成資料夾時編輯器會當成專案開啟
//! (docs/security.md「主機端執行」)。
//!
//! 不在這台 workspace 的 (其他主機的，與容器的 `/tmp` 等)：由那台在 Agent 的容器內以 agent 的身分讀 (`chats.file_read`)，
//! 這裡存成唯讀的副本 (`~/.uran/state/opened/`) 再開。

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};

use serde_json::json;
use uran_web_proto::Username;
use uran_web_proto::chats::{
    ChatFile, ChatFileOpen, ChatFileRead, ChatFiles, FileChunk, FileOpen, FileOpened, FileState, FileView, FilesThere,
};
use uran_web_proto::text::is_hidden;
use uran_web_proto::wire::Op;

use super::host_link::Link;
use super::web::{MAX_FILE_TEXT, Masker, OpResult, audit_first, internal, load_cfg, to_value, via};
use super::web_chats::{fit_lines, get, store};
use super::{Context, agent, handoff, services, uploads};
use crate::config::Config;
use crate::home::{self, Home};
use crate::process;

/// 容器內的 workspace：只有它是主機上使用者的資料夾
const WORKSPACE: &str = "/workspace";
/// 其他可以抓副本的位置 (容器內)；`/secrets`、agent home 不在內
const OTHERS: [&str; 3] = [handoff::MOUNT, uploads::MOUNT, "/tmp"];
const TIMEOUT: Duration = Duration::from_secs(15);
/// 看這麼多內容判斷是不是文字
const HEAD: usize = 8 * 1024;
/// 同名的檔案最多列幾個
const MAX_MATCHES: usize = 20;
/// 找下一層的專案時最多看幾個
const MAX_DIRS: usize = 500;

/// 副本的位置 (`~/.uran` 之下，不掛進容器)
const COPIES: &str = "state/opened";
/// 副本的上限；一次讀一段，編成 base64 後放得進一行
const MAX_COPY: u64 = 20 * 1024 * 1024;
const PART: usize = 512 * 1024;
/// 抓一份副本的期限
const COPY_WITHIN: Duration = Duration::from_secs(60);
/// 副本留多久、最多幾份
const KEEP: Duration = Duration::from_secs(24 * 3600);
const MAX_COPIES: usize = 50;

/// 參數：可以讀的位置 (以 `:` 分開)、從第幾個 byte (由 1 起)、讀幾個、Agent 的資料夾、相對路徑 (絕對路徑時為空)，之後是候選的
/// 絕對路徑。都不是檔案時再找資料夾下一層 (沒有登記的專案)。先確認實際的位置才開檔 (打開誘餌檔會停止容器)，開檔後再列出開著的
/// 檔案的路徑，由主機判斷能不能讀。輸出第一行是狀態；檔案的路徑以 NUL 結尾 (檔名可以含換行)，下一行是大小與版本
const READ: &str = r#"roots=$1 from=$2 max=$3 own=$4 rel=$5; shift 5
nl='
'
hits= n=0 dir= out=
inside() {
  IFS=:
  for x in $roots; do case "$1" in "$x"/*) unset IFS; return 0 ;; esac; done
  unset IFS; return 1
}
try() {
  if [ ! -f "$1" ]; then [ ! -d "$1" ] || dir=1; return 0; fi
  r=$(realpath -e -- "$1") || return 0
  inside "$r" || { out=1; return 0; }
  case "$nl$hits" in *"$nl$r$nl"*) return 0 ;; esac
  hits="$hits$r$nl" n=$((n + 1))
}
for c; do try "$c"; done
if [ "$n" = 0 ] && [ -n "$rel" ]; then for c in "$own"/*/"$rel"; do try "$c"; done; fi
if [ "$n" = 0 ]; then if [ -n "$out" ]; then echo refused; elif [ -n "$dir" ]; then echo folder; else echo missing; fi; exit 0; fi
if [ "$n" -gt 1 ]; then echo many; printf %s "$hits" | head -c 32768; exit 0; fi
f=${hits%"$nl"}
[ -r "$f" ] || { echo missing; exit 0; }
exec 3<"$f"
[ -f /proc/self/fd/3 ] || { echo missing; exit 0; }
echo file
readlink -z /proc/self/fd/3
stat -L -c '%s %i-%Y' /proc/self/fd/3
tail -c "+$from" <&3 | head -c "$max""#;

/// 還在不在 (`chats.files`)，找法同 [`READ`]。參數：可以看的位置、Agent 的資料夾、repo 的個數與各 repo，之後是要問的路徑。
/// 只看檔案系統的資訊，不開檔 (打開誘餌檔會停止容器)。每個路徑輸出一行：`y`、`n`，實際的位置在外面時為 `?` (經過連結指到外面的，不在時也是)
const THERE: &str = r#"roots=$1 own=$2 n=$3; shift 3
nl='
'
repos=
while [ "$n" -gt 0 ]; do repos="$repos$1$nl" n=$((n - 1)); shift; done
inside() {
  IFS=:
  for x in $roots; do case "$1" in "$x"|"$x"/*) unset IFS; return 0 ;; esac; done
  unset IFS; return 1
}
at() {
  if [ -e "$1" ]; then
    r=$(realpath -e -- "$1") || return 1
    if inside "$r"; then s=y; return 0; fi
    s='?'; return 1
  fi
  d=$1
  while [ -n "$d" ]; do
    if [ -L "$d" ]; then r=$(realpath -m -- "$1") && inside "$r" || s='?'; return 1; fi
    case "$d" in */*) d=${d%/*} ;; *) d= ;; esac
  done
  return 1
}
look() {
  case "$1" in /*) at "$1"; return ;; esac
  at "$own/$1" && return
  set -f; IFS=$nl
  for x in $repos; do unset IFS; at "$own/$x/$1" && { set +f; return; }; done
  set +f; unset IFS
  for sub in "$own"/*/; do
    if [ -L "${sub%/}" ]; then r=$(realpath -e -- "$sub") && inside "$r" || continue; fi
    at "$sub$1" && return
  done
}
for p; do s=n; look "$p"; echo "$s"; done"#;

#[derive(Debug, PartialEq, Eq)]
enum Found {
    Missing,
    Refused,
    /// 實際的路徑
    One(PathBuf),
    /// 容器內的路徑
    Many(Vec<String>),
}

fn only(state: FileOpen) -> FileOpened {
    FileOpened {
        state,
        copy: false,
        matches: Vec::new(),
    }
}

/// 可以開啟：在 `root` 之下，且沒有一段是憑證、環境變數或 git 的內部資料
fn allowed(path: &Path, root: &Path) -> bool {
    path.strip_prefix(root).ok().and_then(Path::to_str).is_some_and(|rel| {
        !rel.is_empty()
            && !rel.chars().any(is_hidden)
            && rel
                .split('/')
                .all(|p| !uploads::is_private(p) && handoff::fold(p) != ".git")
    })
}

/// 容器內的路徑 → 主機上實際的位置。`root` 為 workspace 實際的路徑；相對的依序在 Agent 的資料夾、它登記的 repo、
/// 資料夾下一層 (沒有登記的專案) 找
fn find(root: &Path, agent: &str, repos: &[String], path: &str) -> Found {
    let own = root.join(agent);
    let mut hits: Vec<PathBuf> = Vec::new();
    let mut out = false;
    let mut look = |p: PathBuf| match p.canonicalize() {
        Ok(real) if !allowed(&real, root) => out = true,
        Ok(real) => {
            if !hits.contains(&real) {
                hits.push(real);
            }
        }
        Err(_) => {}
    };
    if path.starts_with('/') {
        match path.strip_prefix(WORKSPACE).and_then(|p| p.strip_prefix('/')) {
            // 多的 `/` 會讓 join 換成絕對路徑
            Some(rel) => look(root.join(rel.trim_start_matches('/'))),
            None => return Found::Refused,
        }
    } else {
        look(own.join(path));
        repos.iter().for_each(|r| look(own.join(r).join(path)));
        if !std::iter::once(own.join(path))
            .chain(repos.iter().map(|r| own.join(r).join(path)))
            .any(|p| p.exists())
        {
            let dirs = std::fs::read_dir(&own).into_iter().flatten().flatten().take(MAX_DIRS);
            dirs.for_each(|d| look(d.path().join(path)));
        }
    }
    match hits.len() {
        0 if out => Found::Refused,
        0 => Found::Missing,
        1 => Found::One(hits.remove(0)),
        _ => {
            let inside = |p: &PathBuf| Some(format!("{WORKSPACE}/{}", p.strip_prefix(root).ok()?.to_str()?));
            let mut all: Vec<String> = hits.iter().filter_map(inside).collect();
            all.sort();
            all.truncate(MAX_MATCHES);
            Found::Many(all)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum App {
    Editor,
    Preview,
    /// 只標出位置
    Finder,
}

/// 圖片與 PDF：固定用「預覽程式」
fn is_preview(path: &Path) -> bool {
    matches!(
        extension(path).as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "pdf"
    )
}

/// 編輯器的專案檔：編輯器不顯示內容，而是載入整個 workspace 與裡面的 task
fn is_project(path: &Path) -> bool {
    matches!(
        extension(path).as_str(),
        "code-workspace" | "sublime-project" | "sublime-workspace"
    )
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(handoff::fold)
        .unwrap_or_default()
}

/// 用哪個 App：`head` 為檔案的前段，資料夾與讀不到時為 `None`；`plain` 為選的編輯器只顯示原文 (系統的「文字編輯」不是)
fn app(path: &Path, head: Option<&[u8]>, plain: bool) -> App {
    let Some(head) = head else { return App::Finder };
    if is_preview(path) {
        return App::Preview;
    }
    if head.contains(&0) || is_project(path) {
        return App::Finder;
    }
    if plain {
        return App::Editor;
    }
    match extension(path).as_str() {
        // 「文字編輯」會排版這些格式，HTML 還會載入外部的圖片
        "html" | "htm" | "xhtml" | "shtml" | "xht" | "rtf" | "webarchive" => return App::Finder,
        _ => {}
    }
    let text = String::from_utf8_lossy(head).to_lowercase();
    let start = text.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}');
    let formatted = ["<!doctype", "<html", "<head", "<body", "{\\rtf"];
    if formatted.iter().any(|f| start.starts_with(f)) {
        return App::Finder;
    }
    App::Editor
}

/// `web.text_app` 選的 App 在應用程式資料夾的名稱；系統預設的為 `None`
fn bundle(choice: &str) -> Option<&'static str> {
    match choice {
        "zed" => Some("Zed.app"),
        "vscode" => Some("Visual Studio Code.app"),
        "cursor" => Some("Cursor.app"),
        "sublime" => Some("Sublime Text.app"),
        _ => None,
    }
}

/// 選的 App 裝在哪裡。只找應用程式資料夾：以名稱讓系統找時，可能找到 Agent 放在 workspace 的同名 App
fn installed(name: &str, home: &Path) -> Option<PathBuf> {
    [Path::new("/Applications").to_path_buf(), home.join("Applications")]
        .into_iter()
        .map(|d| d.join(name))
        .find(|p| p.is_dir())
}

/// 開啟的指令；`editor` 為選的 App，系統預設的為 `None`。路徑是絕對路徑，不會被當成選項或網址。macOS 以外沒有不會執行內容的共通作法：只打開所在的資料夾
fn command(app: App, path: &Path, editor: Option<&Path>, mac: bool) -> Command {
    if !mac {
        let mut c = Command::new("xdg-open");
        c.arg(path.parent().unwrap_or(path));
        return c;
    }
    let mut c = Command::new("/usr/bin/open");
    match app {
        App::Editor => match editor {
            Some(e) => c.arg("-a").arg(e),
            None => c.arg("-t"),
        },
        App::Preview => c.args(["-b", "com.apple.Preview"]),
        App::Finder => c.arg("-R"),
    };
    c.arg(path);
    c
}

/// 檔案的前段；以有時限的程序讀，檔案被換成 named pipe 時不會卡住
fn head(path: &Path) -> Option<Vec<u8>> {
    if !path.is_file() {
        return None;
    }
    let mut c = Command::new("/usr/bin/head");
    c.arg("-c").arg(HEAD.to_string()).arg(path);
    process::capture_head(&mut c, TIMEOUT, HEAD).map(|(b, _)| b)
}

/// 這台用哪個 App 開文字檔 ([`FileView::app`])
pub(super) fn text_app(ctx: &Context) -> Result<String, String> {
    if !cfg!(target_os = "macos") {
        return Ok("folder".into());
    }
    Ok(load_cfg(ctx)?.web.text_app)
}

/// 以本機的 App 開啟；回傳開了或只標出位置
fn launch(ctx: &Context, path: &Path, reveal: bool) -> Result<FileOpen, String> {
    let mac = cfg!(target_os = "macos");
    let name = bundle(&load_cfg(ctx)?.web.text_app);
    let app = if reveal {
        App::Finder
    } else {
        app(path, head(path).as_deref(), name.is_some())
    };
    let mut editor = None;
    if let (true, App::Editor, Some(name)) = (mac, app, name) {
        editor = installed(name, &home::user_home().map_err(internal)?);
        if editor.is_none() {
            return Ok(FileOpen::NoApp);
        }
    }
    // 判斷之後換成資料夾時，編輯器會當成專案開啟。Agent 仍可能在這之後才換 (docs/security.md「主機端執行」)
    if app == App::Editor && !path.is_file() {
        return Err("the file changed while it was being opened; try again".into());
    }
    if !process::succeeds_within(&mut command(app, path, editor.as_deref(), mac), TIMEOUT) {
        return Err("this computer could not open the file".into());
    }
    Ok(if mac && app != App::Finder {
        FileOpen::Opened
    } else {
        FileOpen::Revealed
    })
}

fn repos(s: &crate::tasks::Store, agent: &str) -> Result<Vec<String>, String> {
    let list = s.repos(Some(agent)).map_err(internal)?;
    Ok(list.into_iter().map(|r| r.path).collect())
}

/// `chats.file_open`：這台的對話
pub(super) fn open(ctx: &Context, mask: &Masker, actor: &Username, a: &ChatFileOpen) -> OpResult {
    let path = a.path.as_str();
    if OTHERS
        .iter()
        .any(|r| path.strip_prefix(r).is_some_and(|p| p.starts_with('/')))
    {
        return copy(ctx, mask, actor, None, a, |r| read_part(ctx, mask, r));
    }
    let s = store(ctx)?;
    let c = get(&s, a.id.as_str())?;
    // 檔案在虛擬機：主機上沒有，開啟唯讀的副本
    if in_vm(ctx, &c.agent, path)? {
        return copy(ctx, mask, actor, None, a, |r| read_part(ctx, mask, r));
    }
    let root = agent::workspace_path(&load_cfg(ctx)?)
        .map_err(internal)?
        .canonicalize()
        .map_err(|_| "the workspace folder cannot be read")?;
    to_value(match find(&root, &c.agent, &repos(&s, &c.agent)?, path) {
        Found::Missing => only(FileOpen::Missing),
        Found::Refused => only(FileOpen::Refused),
        Found::Many(m) => FileOpened {
            matches: m.iter().map(|p| mask.stored(p)).collect(),
            ..only(FileOpen::Many)
        },
        Found::One(path) => {
            let shown = mask.stored(&path.display().to_string());
            audit_first(
                ctx,
                "chat",
                Some(actor),
                json!({"action": "file_open", "chat": a.id, "path": shown}),
            )?;
            only(launch(ctx, &path, a.reveal)?)
        }
    })
}

/// `path` (容器內的絕對路徑，或相對於 `agent` 的資料夾) 在放進虛擬機的 Agent 的資料夾裡
fn in_vm(ctx: &Context, agent: &str, path: &str) -> Result<bool, String> {
    let placed = crate::vm_files::placement(&ctx.home).map_err(internal)?;
    let owner = match path.strip_prefix(WORKSPACE).and_then(|r| r.strip_prefix('/')) {
        Some(rest) => rest.split('/').next().unwrap_or_default(),
        None => agent,
    };
    Ok(placed.contains_key(owner))
}

/// `chats.file_open`：其他主機的對話，在這台開啟副本
pub(super) fn open_from(
    ctx: &Context,
    mask: &Masker,
    actor: &Username,
    host: &str,
    link: &Link,
    a: &ChatFileOpen,
) -> OpResult {
    copy(ctx, mask, actor, Some(host), a, |r| {
        let v = link.call(&Op::ChatsFileRead(r))?;
        serde_json::from_value(v).map_err(|_| format!("{host} sent a reply that uran does not understand"))
    })
}

enum Got {
    State(FileOpened),
    File { path: String, body: Vec<u8> },
}

/// 逐段讀完一個檔案；內容在途中變了就失敗
fn fetch(a: &ChatFileOpen, mut part: impl FnMut(ChatFileRead) -> Result<FileChunk, String>) -> Result<Got, String> {
    let begun = Instant::now();
    let mut body = Vec::new();
    let mut first: Option<(String, u64, String)> = None;
    for n in 0.. {
        let c = part(ChatFileRead {
            id: a.id.clone(),
            path: a.path.clone(),
            part: n,
        })?;
        if let Some(state) = c.state {
            if first.is_some() {
                return Err("the file changed while it was being copied; try again".into());
            }
            return Ok(Got::State(FileOpened {
                matches: c
                    .matches
                    .into_iter()
                    .filter(|m| !m.chars().any(is_hidden))
                    .take(MAX_MATCHES)
                    .collect(),
                ..only(state)
            }));
        }
        let (path, bytes, version) = first.get_or_insert_with(|| (c.path.clone(), c.bytes, c.version.clone()));
        if *bytes > MAX_COPY {
            return Ok(Got::State(only(FileOpen::Large)));
        }
        if (&c.path, &c.bytes, &c.version) != (&*path, &*bytes, &*version) {
            return Err("the file changed while it was being copied; try again".into());
        }
        let data = crate::tls::base64_decode(&c.data).ok_or("the copy of the file is damaged")?;
        body.extend_from_slice(&data);
        if body.len() as u64 == *bytes {
            let path = std::mem::take(path);
            return Ok(Got::File { path, body });
        }
        // 每段都是滿的，只有最後一段例外
        if data.len() != PART || body.len() as u64 > *bytes {
            return Err("the file changed while it was being copied; try again".into());
        }
        if begun.elapsed() > COPY_WITHIN {
            return Err("copying the file took too long".into());
        }
    }
    unreachable!()
}

/// 副本的檔名：看得出是副本，副檔名照舊。路徑由另一台送來，再檢查一次
fn copy_name(path: &str, host: Option<&str>) -> Option<String> {
    let name = path.rsplit('/').next()?;
    if matches!(name, "" | "." | "..") || name.chars().any(is_hidden) || uploads::is_private(name) {
        return None;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= 20 => name.split_at(i),
        _ => (name, ""),
    };
    // 檔名最多 255 bytes
    let end = (0..=stem.len().min(150)).rev().find(|&i| stem.is_char_boundary(i))?;
    let from = host.map(|h| format!("{h} 的")).unwrap_or_default();
    Some(format!("{}（{from}副本）{ext}", &stem[..end]))
}

fn copy(
    ctx: &Context,
    mask: &Masker,
    actor: &Username,
    host: Option<&str>,
    a: &ChatFileOpen,
    part: impl FnMut(ChatFileRead) -> Result<FileChunk, String>,
) -> OpResult {
    audit_first(
        ctx,
        "chat",
        Some(actor),
        json!({"action": "file_open", "chat": a.id, "host": host, "copy": true, "path": mask.stored(a.path.as_str())}),
    )?;
    let (path, body) = match fetch(a, part)? {
        Got::State(s) => return to_value(s),
        Got::File { path, body } => (path, body),
    };
    let Some(name) = copy_name(&path, host) else {
        return to_value(only(FileOpen::Refused));
    };
    let at = save(&ctx.home, &name, &body).map_err(internal)?;
    to_value(FileOpened {
        copy: true,
        ..only(launch(ctx, &at, a.reveal)?)
    })
}

/// 存成只能讀的檔案，各自一個資料夾 (同名的不會互相蓋掉)
fn save(home: &Home, name: &str, body: &[u8]) -> crate::error::Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    prune(home, SystemTime::now());
    let root = home.path(COPIES);
    home::ensure_private_dir(&root)?;
    let dir = root.join(super::host_link::new_request()?);
    home::ensure_private_dir(&dir)?;
    let at = dir.join(name);
    home::write_new_private(&at, body)?;
    std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o400))
        .map_err(|e| crate::error::Error::io(at.display(), e))?;
    Ok(at)
}

/// 刪除過期與太多的副本
pub(super) fn prune(home: &Home, now: SystemTime) {
    let mut all: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(home.path(COPIES))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|d| Some((d.metadata().ok()?.modified().ok()?, d.path())))
        .collect();
    all.sort_by(|a, b| b.cmp(a));
    for (i, (at, dir)) in all.iter().enumerate() {
        // 留位置給接著要存的一份
        if i + 1 >= MAX_COPIES || now.duration_since(*at).is_ok_and(|d| d > KEEP) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

// ---------------------------------------------------------------- 在 Agent 的容器內讀 (`chats.file_read`)

/// 可以讀：在 `roots` 之下，其他同 [`allowed`]
fn readable(path: &str, roots: &[&str]) -> bool {
    // 刪掉之後 Linux 在路徑後面加註：檔名比對會失準
    !path.ends_with(" (deleted)") && roots.iter().any(|r| allowed(Path::new(path), Path::new(r)))
}

/// 從第 `from` 個 byte (由 0 起) 讀 `max` 個
fn args(roots: &[&str], own: &str, repos: &[String], path: &str, from: u64, max: usize) -> Vec<String> {
    let absolute = path.starts_with('/');
    let candidates: Vec<String> = if absolute {
        vec![path.into()]
    } else {
        std::iter::once(format!("{own}/{path}"))
            .chain(repos.iter().map(|r| format!("{own}/{r}/{path}")))
            .collect()
    };
    [
        "/bin/sh",
        "-c",
        READ,
        "sh",
        &roots.join(":"),
        &(from + 1).to_string(),
        &max.to_string(),
        own,
        if absolute { "" } else { path },
    ]
    .map(String::from)
    .into_iter()
    .chain(candidates)
    .collect()
}

/// 檔案實際的路徑，找法同檢視；只在 Agent 的資料夾 `own` 之下找。找不到、有好幾個、不是檔案時為 `None`
pub(super) fn locate(
    exec: &super::daemon::ContainerExec,
    container: &str,
    own: &str,
    repos: &[String],
    path: &str,
) -> Option<String> {
    let mut argv: Vec<String> = ["/usr/bin/env", "-i", "PATH=/usr/bin:/bin"].map(String::from).into();
    argv.extend(args(&[own], own, repos, path, 0, 0));
    let out = exec(container, &argv)?;
    let rest = out.strip_prefix(b"file\n")?;
    let end = rest.iter().position(|b| *b == 0)?;
    let at = std::str::from_utf8(&rest[..end]).ok()?;
    readable(at, &[own]).then(|| at.to_string())
}

/// [`READ`] 的結果
enum Read<'a> {
    /// 沒有讀 (`Many` 時另有同名的檔案)
    No(FileOpen, Vec<String>),
    /// 實際的路徑、整個檔案的大小、版本、讀到的一段
    File {
        path: String,
        bytes: u64,
        version: String,
        body: &'a [u8],
    },
}

/// [`READ`] 的輸出；格式不符時為 `None`
fn parse<'a>(out: &'a [u8], mask: &Masker, roots: &[&str]) -> Option<Read<'a>> {
    let until = |end: u8, b: &[u8]| -> Option<(String, usize)> {
        let i = b.iter().position(|&c| c == end)?;
        Some((String::from_utf8_lossy(&b[..i]).into_owned(), i + 1))
    };
    let no = |s: FileOpen| Some(Read::No(s, Vec::new()));
    let (state, at) = until(b'\n', out)?;
    let rest = &out[at..];
    match state.as_str() {
        "missing" => return no(FileOpen::Missing),
        "refused" => return no(FileOpen::Refused),
        "folder" => return no(FileOpen::Folder),
        "many" => {
            let matches: Vec<String> = String::from_utf8_lossy(rest)
                .lines()
                .filter(|p| readable(p, roots))
                .take(MAX_MATCHES)
                .map(|p| mask.stored(p))
                .collect();
            return if matches.is_empty() {
                no(FileOpen::Refused)
            } else {
                Some(Read::No(FileOpen::Many, matches))
            };
        }
        "file" => {}
        _ => return None,
    }
    let (path, at) = until(0, rest)?;
    let rest = &rest[at..];
    if !readable(&path, roots) {
        return no(FileOpen::Refused);
    }
    let (stat, at) = until(b'\n', rest)?;
    let (bytes, version) = stat.split_once(' ')?;
    Some(Read::File {
        path,
        bytes: bytes.parse().ok()?,
        version: version.into(),
        body: &rest[at..],
    })
}

fn chunk(r: Read) -> FileChunk {
    match r {
        Read::No(state, matches) => FileChunk {
            state: Some(state),
            matches,
            ..FileChunk::default()
        },
        Read::File {
            path,
            bytes,
            version,
            body,
        } => FileChunk {
            path,
            bytes,
            version,
            data: crate::sanitize::base64(body),
            ..FileChunk::default()
        },
    }
}

/// 要檢視的內容 (`body` 為前 [`MAX_FILE_TEXT`] bytes)
fn viewed(r: Read, mask: &Masker) -> FileView {
    let (path, bytes, body) = match r {
        Read::No(state, matches) => {
            return FileView {
                state: match state {
                    FileOpen::Many => FileState::Many,
                    FileOpen::Refused => FileState::Refused,
                    FileOpen::Folder => FileState::Folder,
                    FileOpen::Stopped => FileState::Stopped,
                    _ => FileState::Missing,
                },
                matches,
                ..FileView::default()
            };
        }
        Read::File { path, bytes, body, .. } => (path, bytes, body),
    };
    let other = body.contains(&0) || body.starts_with(b"%PDF-") || is_preview(Path::new(&path));
    let mut v = FileView {
        state: FileState::Other,
        path: mask.stored(&path),
        bytes,
        ..FileView::default()
    };
    if !other {
        // 先遮蔽再截斷：秘密不會被切成兩半而漏掉
        let (text, cut) = fit_lines(&mask.stored(&String::from_utf8_lossy(body)));
        v.state = FileState::Text;
        v.truncated = cut || bytes > body.len() as u64;
        v.text = text;
    }
    v
}

/// 可以問在不在：照字面走完 `..` 之後仍在 `roots` 之內 (否則能由回答看出 `/secrets`、agent home 有哪些檔案)
fn askable(path: &str, own: &str, roots: &[&str]) -> bool {
    let full = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("{own}/{path}")
    };
    let mut at: Vec<&str> = Vec::new();
    for p in full.split('/') {
        match p {
            "" | "." => {}
            ".." => drop(at.pop()),
            p => at.push(p),
        }
    }
    let at = format!("/{}", at.join("/"));
    roots.iter().any(|r| Path::new(&at).starts_with(r))
}

/// `paths` 還在不在；`run` 執行指令並回傳輸出。不能問的、輸出不對的為 `None`
fn there(
    (roots, own, repos): (&[&str], &str, &[String]),
    paths: &[&str],
    run: impl FnOnce(Vec<String>) -> Option<Vec<u8>>,
) -> Vec<Option<bool>> {
    let mut out = vec![None; paths.len()];
    let asked: Vec<usize> = (0..paths.len()).filter(|&i| askable(paths[i], own, roots)).collect();
    if asked.is_empty() {
        return out;
    }
    let argv = [
        "/bin/sh",
        "-c",
        THERE,
        "sh",
        &roots.join(":"),
        own,
        &repos.len().to_string(),
    ]
    .into_iter()
    .chain(repos.iter().map(String::as_str))
    .chain(asked.iter().map(|&i| paths[i]))
    .map(String::from)
    .collect();
    let got = run(argv).unwrap_or_default();
    let lines: Vec<&[u8]> = got.split_inclusive(|b| *b == b'\n').collect();
    // 少了一行就對不上是哪一個
    if lines.len() == asked.len() {
        for (i, l) in asked.into_iter().zip(lines) {
            out[i] = match l {
                b"y\n" => Some(true),
                b"n\n" => Some(false),
                _ => None,
            };
        }
    }
    out
}

/// Agent 容器內的指令；容器沒有在執行時為 `None`
fn in_container(ctx: &Context, environment: &str) -> Result<Option<Command>, String> {
    let running = services::running_services(ctx).map_err(internal)?;
    if !running.contains(&crate::agents::service(environment)) {
        return Ok(None);
    }
    let mut cmd = ctx.engine().map_err(internal)?.cli();
    cmd.args([
        "exec",
        "-e",
        super::monitor::SAFE_PATH,
        &crate::agents::container(environment),
    ]);
    Ok(Some(cmd))
}

/// 容器內可以看的位置
fn roots() -> Vec<&'static str> {
    std::iter::once(WORKSPACE).chain(OTHERS).collect()
}

/// `chats.files`
pub(super) fn check(ctx: &Context, a: &ChatFiles) -> OpResult {
    let s = store(ctx)?;
    let c = get(&s, a.id.as_str())?;
    let paths: Vec<&str> = a.paths.iter().map(|p| p.as_str()).collect();
    let there = match in_container(ctx, &c.environment)? {
        None => vec![None; paths.len()],
        Some(mut cmd) => {
            let own = format!("{WORKSPACE}/{}", c.agent);
            there((&roots(), &own, &repos(&s, &c.agent)?), &paths, |argv| {
                process::capture_head(cmd.args(argv), TIMEOUT, 2 * paths.len() + 1).map(|(out, _)| out)
            })
        }
    };
    to_value(FilesThere { there })
}

/// 在 Agent 的容器內讀一段，交給 `then`
fn read_with<T>(
    ctx: &Context,
    mask: &Masker,
    (id, path): (&str, &str),
    (from, max): (u64, usize),
    then: impl FnOnce(Read) -> T,
) -> Result<T, String> {
    let s = store(ctx)?;
    let c = get(&s, id)?;
    let Some(mut cmd) = in_container(ctx, &c.environment)? else {
        return Ok(then(Read::No(FileOpen::Stopped, Vec::new())));
    };
    let roots = roots();
    let own = format!("{WORKSPACE}/{}", c.agent);
    cmd.args(args(&roots, &own, &repos(&s, &c.agent)?, path, from, max));
    // 內容之前的一段 (狀態、路徑、大小) 最多 64 KiB
    process::capture_head(&mut cmd, TIMEOUT, 64 * 1024 + max)
        .and_then(|(out, _)| parse(&out, mask, &roots).map(then))
        .ok_or_else(|| "the file could not be read".into())
}

fn read_part(ctx: &Context, mask: &Masker, a: ChatFileRead) -> Result<FileChunk, String> {
    if a.part >= MAX_COPY.div_ceil(PART as u64) {
        return Err("part: out of range".into());
    }
    read_with(
        ctx,
        mask,
        (a.id.as_str(), a.path.as_str()),
        (a.part * PART as u64, PART),
        chunk,
    )
}

/// `chats.file`
pub(super) fn view(ctx: &Context, mask: &Masker, a: &ChatFile) -> OpResult {
    let mut v = read_with(ctx, mask, (a.id.as_str(), a.path.as_str()), (0, MAX_FILE_TEXT), |r| {
        viewed(r, mask)
    })?;
    // 掛載的 workspace 在主機上的位置：複製後在 Finder、終端機用
    if let Some(rel) = v.path.strip_prefix(WORKSPACE)
        && !in_vm(ctx, "", &v.path)?
    {
        v.host_path = agent::workspace_path(&load_cfg(ctx)?)
            .ok()
            .map(|w| format!("{}{rel}", w.display()));
    }
    v.app = text_app(ctx)?;
    to_value(v)
}

/// `chats.file_read`：給加入這台的另一台電腦抓副本。內容不遮蔽，所以不給這台的 WebUI
pub(super) fn read(ctx: &Context, mask: &Masker, a: &ChatFileRead) -> OpResult {
    if via() != "host" {
        return Err("chats.file_read is only for another computer".into());
    }
    to_value(read_part(ctx, mask, a.clone())?)
}

// ---------------------------------------------------------------- 使用者貼上的主機路徑

/// 使用者的訊息中，這台 workspace 之內的路徑換成容器內的 (`/Users/me/uran-workspace/a.md` → `/workspace/a.md`)；
/// 讀不到設定時照原文
pub(super) fn to_container(cfg: &Config, text: &str) -> String {
    let (Ok(root), Ok(home)) = (agent::workspace_path(cfg), home::user_home()) else {
        return text.into();
    };
    let mut roots = vec![root.clone()];
    roots.extend(root.canonicalize());
    let mut homes = vec![home.clone()];
    homes.extend(home.canonicalize());
    let roots: Vec<&str> = roots.iter().filter_map(|r| r.to_str()).collect();
    let homes: Vec<&str> = homes.iter().filter_map(|h| h.to_str()).collect();
    replace_roots(text, &roots, &homes)
}

fn replace_roots(text: &str, roots: &[&str], homes: &[&str]) -> String {
    let mut forms: Vec<String> = Vec::new();
    for r in roots {
        forms.push((*r).into());
        forms.extend(
            homes
                .iter()
                .filter_map(|h| r.strip_prefix(h))
                .filter(|rest| rest.starts_with('/'))
                .map(|rest| format!("~{rest}")),
        );
    }
    // 拖進終端機再複製的：空白前有 `\`
    let escaped: Vec<String> = forms
        .iter()
        .filter(|f| f.contains(' '))
        .map(|f| f.replace(' ', "\\ "))
        .collect();
    forms.extend(escaped);
    // 到這裡是完整的一段：`uran-workspace2`、`uran-workspace.bak` 不是
    let ends = |rest: &str| {
        let mut c = rest.chars();
        match c.next() {
            Some('.') => !c.next().is_some_and(char::is_alphanumeric),
            Some(c) => !(c.is_alphanumeric() || c == '_' || c == '-'),
            None => true,
        }
    };
    let mut out = String::with_capacity(text.len());
    let mut before = None;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let starts = !before.is_some_and(|b: char| b.is_ascii_alphanumeric() || "/._-~\\".contains(b));
        if starts {
            if let Some((path, len)) = file_url(rest, roots) {
                out.push_str(&path);
                before = Some('/');
                rest = &rest[len..];
                continue;
            }
            if let Some(f) = forms.iter().find(|f| rest.strip_prefix(f.as_str()).is_some_and(ends)) {
                out.push_str(WORKSPACE);
                before = Some('e');
                rest = &rest[f.len()..];
                continue;
            }
        }
        out.push(c);
        before = Some(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// 開頭是 workspace 之內的 `file://` 網址時：解碼後的容器內路徑、原文的長度
fn file_url(text: &str, roots: &[&str]) -> Option<(String, usize)> {
    let url = text.strip_prefix("file://")?;
    let path = url.strip_prefix("localhost").unwrap_or(url);
    let head = text.len() - path.len();
    let len = path
        .find(|c: char| c.is_whitespace() || "\"'`<>()、。，；「」".contains(c))
        .unwrap_or(path.len());
    let mut bytes = Vec::with_capacity(len);
    let mut raw = path[..len].bytes();
    while let Some(b) = raw.next() {
        bytes.push(match b {
            b'%' => {
                let hex = [raw.next()?, raw.next()?];
                u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?
            }
            b => b,
        });
    }
    let path = String::from_utf8(bytes).ok()?;
    if path.chars().any(is_hidden) {
        return None;
    }
    let rel = roots
        .iter()
        .filter_map(|r| path.strip_prefix(r))
        .find(|rel| rel.is_empty() || rel.starts_with('/'))?;
    Some((format!("{WORKSPACE}{rel}"), head + len))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn tree() -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        for p in [
            "ws/main/notes.md",
            "ws/main/group/app/src/a.rs",
            "ws/main/site/src/b.ts",
            "ws/main/one/x.md",
            "ws/main/two/x.md",
            "ws/main/.env",
            "ws/main/.git/config",
            "ws/main/ID_RSA",
            "ws/main/server.PEM",
            "ws/other/plan.md",
            "ws2/a.md",
            "home/run.command",
        ] {
            let f = t.path().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "x\n").unwrap();
        }
        let ws = t.path().join("ws").canonicalize().unwrap();
        (t, ws)
    }

    #[test]
    fn paths_are_found_in_the_folder_the_repos_and_one_level_down() {
        let (_t, ws) = tree();
        let at = |repos: &[&str], p: &str| {
            let repos: Vec<String> = repos.iter().map(|r| r.to_string()).collect();
            find(&ws, "main", &repos, p)
        };
        let one = |p: &str| Found::One(ws.join(p));
        assert_eq!(at(&[], "/workspace/main/notes.md"), one("main/notes.md"));
        assert_eq!(at(&[], "/workspace//main/notes.md"), one("main/notes.md"));
        assert_eq!(at(&[], "./notes.md"), one("main/notes.md"));
        assert_eq!(at(&["group/app"], "src/a.rs"), one("main/group/app/src/a.rs"));
        assert_eq!(at(&[], "src/b.ts"), one("main/site/src/b.ts"));
        assert_eq!(at(&[], "../other/plan.md"), one("other/plan.md"));
        assert_eq!(at(&[], "/workspace/main/site"), one("main/site"));
        assert_eq!(at(&[], "src/a.rs"), Found::Missing);
        let both = ["/workspace/main/one/x.md", "/workspace/main/two/x.md"].map(String::from);
        assert_eq!(at(&["two", "one"], "x.md"), Found::Many(both.to_vec()));
    }

    #[test]
    fn credentials_and_anything_outside_the_workspace_are_refused() {
        let (t, ws) = tree();
        let main = ws.join("main");
        symlink(t.path().join("home/run.command"), main.join("report.md")).unwrap();
        symlink(t.path().join("home"), main.join("docs")).unwrap();
        symlink(main.join(".env"), main.join("env.txt")).unwrap();
        for p in [
            "report.md",
            "docs/run.command",
            "env.txt",
            ".env",
            ".git/config",
            ".git",
            "ID_RSA",
            "server.PEM",
            "../../home/run.command",
            "../../ws2/a.md",
            "/workspace/../home/run.command",
            "/workspace//../home/run.command",
            "/workspace/main/../../home/run.command",
            "/workspace/",
            "/workspace",
            "/workspace2/a.md",
            "/tmp/a.md",
            "/secrets/a.txt",
            "/etc/passwd",
            "/uploads/i/a.png",
        ] {
            assert_eq!(find(&ws, "main", &[], p), Found::Refused, "{p}");
        }
        for p in [
            "/workspace//etc/passwd",
            "~/a.md",
            "$HOME/a.md",
            "file:///etc/passwd",
            "https://x.test/a.md",
        ] {
            assert_eq!(find(&ws, "main", &[], p), Found::Missing, "{p}");
        }
        for name in [
            ".ENV",
            ".env.local",
            "id_r\u{17F}a",
            ".\u{FEFF}env",
            "a\nb",
            "\u{202E}a.md",
        ] {
            assert!(!allowed(&ws.join(name).join("a.md"), &ws), "{name:?}");
        }
    }

    /// Agent 寫的內容不會被執行：只有三種固定的開法，不交給系統依類型選
    #[test]
    fn nothing_the_agent_wrote_is_run() {
        let args = |name: &str, head: Option<&[u8]>| {
            let p = Path::new("/w").join(name);
            let c = command(app(&p, head, false), &p, None, true);
            assert_eq!(c.get_program(), "/usr/bin/open");
            let a: Vec<String> = c.get_args().map(|a| a.to_str().unwrap().into()).collect();
            assert_eq!(a.last().unwrap(), p.to_str().unwrap());
            a[..a.len() - 1].join(" ")
        };
        for name in [
            "a.md",
            "a.command",
            "a.sh",
            "a.py",
            "a.terminal",
            "a.webloc",
            "a.svg",
            "Makefile",
        ] {
            assert_eq!(args(name, Some(b"echo hi\n")), "-t", "{name}");
        }
        for name in ["a.png", "a.JPG", "a.pdf"] {
            assert_eq!(args(name, Some(b"\x89PNG\0")), "-b com.apple.Preview", "{name}");
        }
        for (name, head) in [
            ("a.html", Some(&b"hi"[..])),
            ("a.HTM", Some(b"hi")),
            ("a.txt", Some(b"\xEF\xBB\xBF\n <!DOCTYPE html><img src=x>")),
            ("a", Some(b"{\\rtf1")),
            ("a.md", Some(b"MZ\0\0")),
            ("a.zip", Some(b"PK\x03\x04\0\0")),
            ("a.app", None),
            ("a.pdf", None),
        ] {
            assert_eq!(args(name, head), "-R", "{name}");
        }
        // 沒有「文字編輯」的系統：只打開資料夾，不打開檔案本身
        let zed = Path::new("/Applications/Zed.app");
        let c = command(App::Editor, Path::new("/w/a.command"), Some(zed), true);
        assert_eq!(
            c.get_args().collect::<Vec<_>>(),
            ["-a", "/Applications/Zed.app", "/w/a.command"]
        );
        // 只顯示原文的編輯器可以開 HTML；二進位檔仍不開
        assert_eq!(app(Path::new("a.html"), Some(b"<html>"), true), App::Editor);
        assert_eq!(app(Path::new("a.txt"), Some(b"MZ\0"), true), App::Finder);
        // 專案檔會載入 Agent 寫的 task
        for name in [
            "a.code-workspace",
            "A.Code-Workspace",
            "a.sublime-project",
            "a.sublime-workspace",
        ] {
            assert_eq!(app(Path::new(name), Some(b"{}"), true), App::Finder, "{name}");
            assert_eq!(app(Path::new(name), Some(b"{}"), false), App::Finder, "{name}");
        }
        // 每個選項都對到固定的 App，不在清單的不會變成 App 的名稱
        for t in uran_web_proto::settings::TEXT_APPS {
            assert_eq!(bundle(t).is_none(), t == "default", "{t}");
        }
        assert_eq!(bundle("Terminal"), None);
        // 只認應用程式資料夾裡的
        let t = tempfile::tempdir().unwrap();
        assert_eq!(installed("uran-test.app", t.path()), None);
        std::fs::create_dir_all(t.path().join("uran-workspace/uran-test.app")).unwrap();
        assert_eq!(installed("uran-test.app", t.path()), None);
        std::fs::create_dir_all(t.path().join("Applications/uran-test.app")).unwrap();
        assert!(installed("uran-test.app", t.path()).is_some());
        let c = command(App::Editor, Path::new("/w/a.desktop"), None, false);
        assert_eq!(
            (c.get_program().to_str(), c.get_args().collect::<Vec<_>>()),
            (Some("xdg-open"), vec!["/w".as_ref()])
        );
    }

    #[test]
    fn only_the_start_of_a_regular_file_is_read() {
        let (_t, ws) = tree();
        std::fs::write(ws.join("big"), vec![b'a'; HEAD * 3]).unwrap();
        assert_eq!(head(&ws.join("big")).map(|b| b.len()), Some(HEAD));
        std::fs::write(ws.join("empty"), "").unwrap();
        assert_eq!(
            app(&ws.join("empty"), head(&ws.join("empty")).as_deref(), false),
            App::Editor
        );
        assert_eq!(head(&ws), None);
    }

    const SECRET: &str = "glpat-abcdefgh12345678";

    /// 以真的 sh 執行 [`READ`]，`<tmp>/ws` 代替 `/workspace`
    #[cfg(target_os = "linux")]
    fn run<T>(ws: &Path, repos: &[&str], path: &str, at: (u64, usize), then: impl FnOnce(Read) -> T) -> T {
        let ws = ws.to_str().unwrap();
        let repos: Vec<String> = repos.iter().map(|r| r.to_string()).collect();
        let argv = args(&[ws], &format!("{ws}/main"), &repos, path, at.0, at.1);
        let out = Command::new(&argv[0]).args(&argv[1..]).output().unwrap();
        then(parse(&out.stdout, &Masker::new(&[SECRET.into()]), &[ws]).expect("parsed"))
    }

    #[cfg(target_os = "linux")]
    fn part(ws: &Path, repos: &[&str], path: &str, n: u64) -> FileChunk {
        run(ws, repos, path, (n * PART as u64, PART), chunk)
    }

    #[cfg(target_os = "linux")]
    fn seen(ws: &Path, repos: &[&str], path: &str) -> FileView {
        run(ws, repos, path, (0, MAX_FILE_TEXT), |r| {
            viewed(r, &Masker::new(&[SECRET.into()]))
        })
    }

    fn ask(path: &str) -> ChatFileOpen {
        serde_json::from_value(json!({"id": "20000000-0000-4000-8000-000000000003", "path": path, "reveal": false}))
            .unwrap()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn copies_are_whole_and_only_of_readable_files() {
        let (t, ws) = tree();
        let main = ws.join("main");
        let big: Vec<u8> = (0..PART * 2 + 7).map(|i| (i % 251) as u8).collect();
        std::fs::write(main.join("big.bin"), &big).unwrap();
        std::fs::write(main.join("full.bin"), &big[..PART]).unwrap();
        std::fs::write(main.join("empty.txt"), "").unwrap();
        for (name, want) in [("big.bin", &big[..]), ("full.bin", &big[..PART]), ("empty.txt", b"")] {
            match fetch(&ask(name), |r| Ok(part(&ws, &[], r.path.as_str(), r.part))).unwrap() {
                Got::File { path, body } => {
                    assert!(body == want, "{name}");
                    assert!(path.ends_with(name));
                }
                Got::State(s) => panic!("{name}: {s:?}"),
            }
        }
        let state = |repos: &[&str], p: &str| part(&ws, repos, p, 0).state;
        assert_eq!(state(&["group/app"], "src/a.rs"), None);
        assert_eq!(state(&[], "src/b.ts"), None);
        assert_eq!(state(&[], "site/src"), Some(FileOpen::Folder));
        assert_eq!(state(&["one", "two"], "x.md"), Some(FileOpen::Many));
        symlink(t.path().join("home/run.command"), main.join("report.md")).unwrap();
        symlink(t.path().join("home"), main.join("docs")).unwrap();
        symlink(main.join(".env"), main.join("env.txt")).unwrap();
        // 檔名含換行：不能把後半段當成大小與內容
        let odd = main.join("x\n4 1-1\n");
        std::fs::create_dir(&odd).unwrap();
        std::fs::write(odd.join("a.md"), "ok\n").unwrap();
        symlink(odd.join("a.md"), main.join("m.md")).unwrap();
        for p in [
            "report.md",
            "docs/run.command",
            "env.txt",
            ".env",
            ".git/config",
            "ID_RSA",
            "server.PEM",
            "../../home/run.command",
            "/etc/passwd",
            "/proc/self/environ",
            "m.md",
        ] {
            let c = part(&ws, &[], p, 0);
            assert!(
                matches!(c.state, Some(FileOpen::Refused | FileOpen::Missing)),
                "{p}: {c:?}"
            );
            assert!(c.data.is_empty() && c.path.is_empty(), "{p}: {c:?}");
        }
        // 路徑只是參數，不會被 shell 執行
        for p in [
            "$(touch pwned)",
            "`touch pwned`.md",
            "a;touch pwned",
            "-n",
            "*.md",
            "\"; touch pwned; \"",
        ] {
            assert_eq!(part(&ws, &[], p, 0).state, Some(FileOpen::Missing), "{p}");
        }
        assert!(!main.join("pwned").exists() && !Path::new("pwned").exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn text_is_shown_masked_and_cut() {
        let (t, ws) = tree();
        let main = ws.join("main");
        let write = |n: &str, b: &[u8]| std::fs::write(main.join(n), b).unwrap();
        write("log.txt", format!("token {SECRET}\n\u{202E}x\n").as_bytes());
        let v = seen(&ws, &[], "log.txt");
        assert!(!v.text.contains("abcdefgh") && v.text.contains("[secret]"), "{v:?}");
        assert!(!v.text.contains('\u{202E}') && !v.truncated);
        write("big.txt", "0123456789\n".repeat(200_000).as_bytes());
        let v = seen(&ws, &[], "big.txt");
        assert_eq!((v.state, v.bytes, v.truncated), (FileState::Text, 2_200_000, true));
        assert!(v.text.len() > 500_000 && v.text.ends_with("9\n"));
        // 只有一行的大檔 (壓縮過的 JSON) 也看得到前段
        write("min.json", &vec![b'a'; 2_000_000]);
        let v = seen(&ws, &[], "min.json");
        assert!(v.truncated && v.text.len() > 100_000, "{}", v.text.len());
        write("empty.txt", b"");
        let v = seen(&ws, &[], "empty.txt");
        assert_eq!((v.state, v.bytes, v.truncated), (FileState::Text, 0, false));
        write("a.zip", b"PK\x03\x04\0\0");
        write("a.PNG", b"\x89PNG");
        write("a.txt", b"%PDF-1.7\n");
        write("page.html", b"<script>1</script>");
        for (name, state) in [
            ("a.zip", FileState::Other),
            ("a.PNG", FileState::Other),
            ("a.txt", FileState::Other),
            ("page.html", FileState::Text),
            ("site/src", FileState::Folder),
        ] {
            assert_eq!(seen(&ws, &[], name).state, state, "{name}");
        }
        let v = seen(&ws, &["one", "two"], "x.md");
        assert_eq!((v.state, v.matches.len()), (FileState::Many, 2));
        symlink(t.path().join("home/run.command"), main.join("report.md")).unwrap();
        for p in [
            "report.md",
            ".env",
            "ID_RSA",
            ".git/config",
            "../../home/run.command",
            "/etc/passwd",
        ] {
            let v = seen(&ws, &[], p);
            assert!(matches!(v.state, FileState::Refused | FileState::Missing), "{p}: {v:?}");
            assert!(v.text.is_empty() && v.path.is_empty(), "{p}: {v:?}");
        }
    }

    #[test]
    fn pasted_paths_inside_the_workspace_become_container_paths() {
        let to = |t: &str| replace_roots(t, &["/Users/me/uran-workspace"], &["/Users/me"]);
        for (from, want) in [
            ("看 /Users/me/uran-workspace/main/a.md", "看 /workspace/main/a.md"),
            (
                "看/Users/me/uran-workspace/main/a.md，謝謝",
                "看/workspace/main/a.md，謝謝",
            ),
            ("~/uran-workspace/main/a.md:12", "/workspace/main/a.md:12"),
            ("'~/uran-workspace/a b.md'", "'/workspace/a b.md'"),
            ("/Users/me/uran-workspace/a\\ b.md", "/workspace/a\\ b.md"),
            ("/Users/me/uran-workspace", "/workspace"),
            ("在 ~/uran-workspace.", "在 /workspace."),
            (
                "file:///Users/me/uran-workspace/main/%E5%A0%B1%20%E5%91%8A.md 與 (file://localhost/Users/me/uran-workspace/b.md)",
                "/workspace/main/報 告.md 與 (/workspace/b.md)",
            ),
            (
                "/Users/me/uran-workspace/a ~/uran-workspace/b\n/Users/me/uran-workspace/c",
                "/workspace/a /workspace/b\n/workspace/c",
            ),
        ] {
            assert_eq!(to(from), want, "{from}");
        }
        for same in [
            "",
            "/Users/me/uran-workspace2/a.md",
            "/Users/me/uran-workspace.bak/a.md",
            "/Users/me/uran-workspace-old/a.md",
            "/Users/me/other/a.md",
            "/Volumes/x/Users/me/uran-workspace/a.md",
            "https://x.test/Users/me/uran-workspace/a.md",
            "https://x.test/~/uran-workspace/a.md",
            "file:///Users/me/uran-workspace2/a.md",
            "file:///Users/me/uran-workspace/%zz.md x",
            "file:///Users/me/uran-workspace/%E2%80%AEa.md",
            "file:///etc/passwd",
            "/workspace/main/a.md",
            "~/a.md",
        ] {
            if same.contains("%") {
                assert!(to(same).starts_with("file://"), "{same}");
            } else {
                assert_eq!(to(same), same);
            }
        }
        let space = |t: &str| replace_roots(t, &["/Volumes/My Work/ws"], &["/Users/me"]);
        assert_eq!(space("/Volumes/My Work/ws/a.md"), "/workspace/a.md");
        assert_eq!(space("/Volumes/My\\ Work/ws/a.md"), "/workspace/a.md");
        assert_eq!(space("file:///Volumes/My%20Work/ws/a.md"), "/workspace/a.md");
        // 換過的再換一次不變
        assert_eq!(to(&to("~/uran-workspace/a.md")), "/workspace/a.md");
    }

    /// 另一台送來的內容不可信：大小、段數、版本不符都不存
    #[test]
    fn a_copy_that_does_not_add_up_is_dropped() {
        let part = |bytes: u64, version: &str, body: &[u8]| FileChunk {
            path: "/tmp/a.txt".into(),
            bytes,
            version: version.into(),
            data: crate::sanitize::base64(body),
            ..FileChunk::default()
        };
        let run = |parts: Vec<FileChunk>| {
            let mut it = parts.into_iter();
            fetch(&ask("/tmp/a.txt"), move |_| it.next().ok_or("no more".into()))
        };
        let full = vec![1u8; PART];
        assert!(run(vec![part(3, "1", b"ab")]).is_err(), "short");
        assert!(run(vec![part(3, "1", b"abcd")]).is_err(), "long");
        assert!(
            run(vec![
                part(PART as u64 + 1, "1", &full),
                part(PART as u64 + 1, "2", b"a")
            ])
            .is_err()
        );
        assert!(
            run(vec![
                part(PART as u64 + 1, "1", &full),
                chunk(Read::No(FileOpen::Missing, Vec::new()))
            ])
            .is_err()
        );
        let large = run(vec![part(MAX_COPY + 1, "1", &full)]).unwrap();
        assert!(matches!(large, Got::State(s) if s.state == FileOpen::Large));
        assert!(matches!(run(vec![part(1, "1", b"a")]).unwrap(), Got::File { body, .. } if body == b"a"));
    }

    /// 還在不在：找法同檢視；外面的一律說不知道，不能用來探查 `/secrets` 等處有哪些檔案。不開檔
    #[test]
    fn existence_is_told_without_opening_and_only_inside() {
        let t = tempfile::tempdir().unwrap();
        let base = t.path().canonicalize().unwrap();
        let (ws, secret) = (base.join("ws"), base.join("secrets"));
        for d in ["main/work/a b/src", "main/other", "dev", "ops"] {
            std::fs::create_dir_all(ws.join(d)).unwrap();
        }
        std::fs::create_dir_all(&secret).unwrap();
        for f in [
            "main/a.md",
            "main/work/a b/src/x.rs",
            "main/other/only.md",
            "main/*.md",
            "main/$(id).md",
            "main/-n",
            "dev/b.md",
            "ops/z.md",
        ] {
            std::fs::write(ws.join(f), "x").unwrap();
        }
        std::fs::write(secret.join("key"), "x").unwrap();
        std::os::unix::fs::symlink(secret.join("key"), ws.join("main/link")).unwrap();
        std::os::unix::fs::symlink(&secret, ws.join("main/out")).unwrap();
        std::os::unix::fs::symlink(ws.join("ops"), ws.join("main/in")).unwrap();
        std::os::unix::fs::symlink("/nowhere", ws.join("main/broken")).unwrap();
        std::os::unix::fs::symlink("gone.md", ws.join("main/stale")).unwrap();
        // 沒有讀取權限也答得出來：沒有開檔 (root 不受權限限制，另以 FIFO 確認不會卡住)
        assert!(
            Command::new("mkfifo")
                .arg(ws.join("main/pipe"))
                .status()
                .unwrap()
                .success()
        );
        let root = ws.to_str().unwrap();
        let own = format!("{root}/main");
        let repos = ["work/a b".to_string(), "gone".into()];
        let ask = |paths: &[&str]| {
            there((&[root, "/none"], &own, &repos), paths, |argv| {
                let mut c = Command::new(&argv[0]);
                process::capture_head(c.args(&argv[1..]), TIMEOUT, 4096).map(|(o, _)| o)
            })
        };
        let (yes, no) = (Some(true), Some(false));
        let abs = format!("{root}/dev/b.md");
        let gone = format!("{root}/dev/c.md");
        assert_eq!(
            ask(&[
                "a.md",
                "b.md",
                "src/x.rs",
                "only.md",
                "other",
                "../dev/b.md",
                &abs,
                &gone,
                "pipe"
            ]),
            [yes, no, yes, yes, yes, yes, yes, no, yes]
        );
        // 路徑只是文字：萬用字元、指令、選項都不解讀
        assert_eq!(
            ask(&[
                "*.md", "$(id).md", "-n", "[a].md", "?.md", "`id`", "stale", "in/z.md", "in/c.md", "z.md", "key"
            ]),
            [yes, yes, yes, no, no, no, no, yes, no, yes, no]
        );
        // 外面的：有沒有都是不知道
        let key = secret.join("key").display().to_string();
        let none = secret.join("none").display().to_string();
        let climb = format!("{root}/../secrets/none");
        let near = format!("{root}-x/a");
        let outside = [
            "/secrets/a",
            "/etc/passwd",
            "../../secrets/key",
            "../../secrets/none",
            "a/../../../secrets/none",
            "./..//../secrets/none",
            "link",
            "out/key",
            "out/none",
            "out/none/x",
            "broken",
            &key,
            &none,
            &climb,
            &near,
            "/",
        ];
        assert_eq!(ask(&outside), [None; 16]);
        // 沒有可以問的時不執行；輸出不對時都是不知道
        there((&[root], &own, &repos), &["/etc/passwd"], |_| panic!("nothing to ask"));
        for out in [
            None,
            Some(b"y\n".to_vec()),
            Some(b"y\nn".to_vec()),
            Some(b"y\ny\ny\n".to_vec()),
        ] {
            let r = there((&[root], &own, &repos), &["a.md", "b.md"], |_| out.clone());
            assert!(r[1].is_none(), "{out:?} {r:?}");
        }
    }

    #[test]
    fn copies_are_named_read_only_and_cleaned_up() {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            copy_name("/workspace/main/login.ts", Some("vm")).unwrap(),
            "login（vm 的副本）.ts"
        );
        assert_eq!(copy_name("/tmp/Makefile", None).unwrap(), "Makefile（副本）");
        assert_eq!(copy_name("/tmp/.bashrc", None).unwrap(), ".bashrc（副本）");
        assert!(
            copy_name(&format!("/tmp/{}.md", "報".repeat(80)), Some("vm"))
                .unwrap()
                .len()
                < 255
        );
        for bad in [
            "/tmp/",
            "/tmp/.env",
            "/tmp/id_rsa",
            "/tmp/a\u{202E}b.md",
            "/tmp/a\nb",
            "/tmp/..",
            "/tmp/.",
            "",
        ] {
            assert_eq!(copy_name(bad, Some("vm")), None, "{bad:?}");
        }

        let t = tempfile::tempdir().unwrap();
        let home = Home::open_at(&t.path().join("uran")).unwrap();
        let a = save(&home, "a.txt", b"one").unwrap();
        let b = save(&home, "a.txt", b"two").unwrap();
        assert_ne!(a, b);
        assert_eq!(std::fs::read(&a).unwrap(), b"one");
        assert_eq!(std::fs::metadata(&a).unwrap().permissions().mode() & 0o777, 0o400);
        for _ in 0..MAX_COPIES + 5 {
            save(&home, "a.txt", b"x").unwrap();
        }
        let count = || std::fs::read_dir(home.path(COPIES)).unwrap().count();
        assert_eq!(count(), MAX_COPIES);
        prune(&home, SystemTime::now() + KEEP + Duration::from_secs(60));
        assert_eq!(count(), 0);
    }
}

//! Artifact 與專案網站 (`docs/web/artifacts.md`)：`show_artifact` 把 Agent 自己資料夾內的檔案複製一份到
//! `~/.uran/artifacts/<id>/<版本>`，WebUI 讀出來放進隔離的網域顯示；Agent 在訊息中寫的 `artifact:` 連結也一樣 ([`Links`])。`show_site` 只記下 port 與路徑，
//! 使用者打開時才由 [`super::browser_view`] 啟動瀏覽器。
//!
//! 內容由 agent 決定 (不可信)：core 不解讀，也不掛進任何容器。

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard};

use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use uran_web_proto::Username;
use uran_web_proto::artifacts::{
    ARTIFACT_PART, ArtifactKind, ArtifactList, ArtifactOpen, ArtifactOpened, ArtifactPart, ArtifactQuery, ArtifactRead,
    ArtifactVersion, ArtifactView, SiteUrl,
};
use uran_web_proto::chats::ChatId;

use super::daemon::ContainerExec;
use super::threads::{Origin, args, audit_first, caller};
use super::web::{Masker, OpResult, internal, to_value};
use super::{Context, chat, handoff};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::sanitize;
use crate::tasks::Store;
use crate::tasks::artifacts::{Added, FULL, MANY, MAX_TOTAL, New, Options};
use crate::tasks::chats;

/// `web.artifacts` 關閉時不列出的 tool
pub(super) const TOOLS: [&str; 2] = ["mcp__uran__show_artifact", "mcp__uran__show_site"];
/// 一版的上限 (bytes)
const MAX_BYTES: usize = 16 * 1024 * 1024;
/// 頁面帶上的檔案：幾個、往下找幾層
const MAX_FILES: usize = 200;
const MAX_DEPTH: usize = 5;
/// 頁面中的網址最長多少 bytes
const MAX_REF: usize = 600;
/// 一次幾張圖
const MAX_IMAGES: usize = 12;
/// 選項：幾個、每個幾個字元
const MAX_OPTIONS: usize = 6;
const MAX_OPTION: usize = 80;
/// 一則訊息最多存幾個連結的內容
const MAX_LINKS: usize = 10;
/// 告訴 Agent 的清單最多幾項
const MAX_TOLD: usize = 10;

/// 寫檔、清理不交錯
fn lock() -> MutexGuard<'static, ()> {
    static FILES: Mutex<()> = Mutex::new(());
    FILES.lock().unwrap_or_else(|e| e.into_inner())
}

fn dir(home: &Home) -> PathBuf {
    home.path(home::ARTIFACTS)
}

fn file(home: &Home, id: &str, version: u64) -> PathBuf {
    dir(home).join(id).join(version.to_string())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArtifactArgs {
    path: Option<String>,
    images: Option<Vec<Image>>,
    title: Option<String>,
    options: Option<Vec<String>>,
    recommended: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Image {
    path: String,
    label: Option<String>,
}

/// 讀檔的容器與它的 Agent
#[derive(Clone, Copy)]
struct At<'a> {
    exec: &'a ContainerExec,
    container: &'a str,
    agent: &'a str,
}

/// 不能顯示的原因。對話中的連結只記代號，文字由前端寫
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum No {
    Missing,
    Kind,
    Refused,
    Large,
    Text,
    Many,
    Full,
    Failed,
}

impl No {
    fn code(self) -> &'static str {
        match self {
            No::Missing => "missing",
            No::Kind => "kind",
            No::Refused => "refused",
            No::Large => "large",
            No::Text => "text",
            No::Many => "many",
            No::Full => "full",
            No::Failed => "failed",
        }
    }

    fn why(self) -> &'static str {
        match self {
            No::Missing => "it must be a readable regular file in your own folder, with no symlink in its path",
            No::Kind => "only .html, .svg, .md, .mmd and image files (.png, .jpg, .gif, .webp, .avif) can be shown",
            No::Refused => "the name is one of credentials, settings or git data",
            No::Large => "it is larger than 16 MiB together with the files it uses",
            No::Text => "it is not UTF-8 text",
            No::Many => {
                "this chat already has the most artifacts it can hold; write to a file you showed before instead"
            }
            No::Full => "there is no room left for artifacts; the user can archive chats they no longer need",
            No::Failed => "uran could not save it; the user can find the reason in `uran logs daemon`",
        }
    }
}

/// 一版的內容：第一行是 JSON (`files`：路徑與大小，第一個是主檔；`labels`：圖片的說明)，後面依序接各檔的內容
struct Bundle {
    body: Vec<u8>,
    /// 一起帶上的檔案
    files: Vec<String>,
    /// 頁面用到但讀不到的
    missing: Vec<String>,
    /// 含秘密而沒有帶上的
    withheld: Vec<String>,
}

fn pack(files: &[(String, Vec<u8>)], labels: &[String]) -> Vec<u8> {
    let list: Vec<Value> = files
        .iter()
        .map(|(p, b)| json!({"path": p, "bytes": b.len()}))
        .collect();
    let mut head = json!({ "files": list });
    if !labels.is_empty() {
        head["labels"] = json!(labels);
    }
    let mut out = head.to_string().into_bytes();
    out.push(b'\n');
    files.iter().for_each(|(_, b)| out.extend_from_slice(b));
    out
}

/// 可以讀的路徑：Agent 自己資料夾內的相對路徑，沒有一段是憑證、設定或 git 的資料
fn readable(path: &str) -> std::result::Result<&str, No> {
    handoff::own_path(path).map_err(|_| No::Missing)?;
    handoff::check_path(path).map_err(|_| No::Refused)
}

/// 一次讀多個檔案：每個輸出一行大小，接著是內容；讀不到為 `-`，超過剩下的空間為 `+`。檢查同 [`handoff::read_own`]
const READ: &str = r#"own=$1 left=$2; shift 2
for x; do
  p="/workspace/$own/$x"
  if [ -f "$p" ] && [ ! -L "$p" ] && [ "$(realpath -e -- "$p")" = "$p" ] && [ -r "$p" ]; then
    n=$(stat -c %s -- "$p")
    if [ "$n" -gt "$left" ]; then echo +; else
      echo "$n"; head -c "$n" -- "$p"; left=$((left - n))
    fi
  else echo -; fi
done"#;

/// `None`：輸出不對 (讀的時候檔案變短了)
fn read_many(at: At, paths: &[String], room: usize) -> Option<Vec<std::result::Result<Vec<u8>, No>>> {
    let room = room.to_string();
    let args: Vec<&str> = [at.agent, &room]
        .into_iter()
        .chain(paths.iter().map(String::as_str))
        .collect();
    let out = (at.exec)(at.container, &handoff::in_shell(READ, &args))?;
    let mut rest = out.as_slice();
    let mut got = Vec::new();
    for _ in paths {
        let end = rest.iter().position(|b| *b == b'\n')?;
        let line = std::str::from_utf8(&rest[..end]).ok()?;
        rest = &rest[end + 1..];
        got.push(match line {
            "-" => Err(No::Missing),
            "+" => Err(No::Large),
            n => {
                let n: usize = n.parse().ok()?;
                let body = rest.get(..n)?.to_vec();
                rest = &rest[n..];
                Ok(body)
            }
        });
    }
    rest.is_empty().then_some(got)
}

/// 文字檔：遮蔽後可以再找裡面用到的檔案
const TEXTS: &[&str] = &[
    "html", "htm", "css", "js", "mjs", "svg", "json", "md", "csv", "txt", "mmd",
];
/// 跟著頁面帶上的其他檔案
const OTHERS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "avif", "ico", "woff", "woff2", "ttf", "otf", "mp4", "webm", "mp3", "wav",
];

fn extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

fn percent_decode(s: &str) -> Option<String> {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::with_capacity(s.len()), 0);
    while i < b.len() {
        let hex = (b[i] == b'%')
            .then(|| b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()))
            .flatten()
            .filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit()))
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8(out).ok()
}

/// `r` (頁面中的網址) 指的檔案：相對於主檔的資料夾。外部的、走出那個資料夾的、不收的種類為 `None`。`from` 是寫著它的檔案
fn target(from: &str, r: &str) -> Option<String> {
    let r = r.split(['?', '#']).next()?.trim();
    if r.is_empty() || r.contains(':') || r.starts_with("//") {
        return None;
    }
    let r = percent_decode(r)?;
    let mut at: Vec<&str> = match (r.starts_with('/'), from.rsplit_once('/')) {
        (false, Some((dir, _))) => dir.split('/').collect(),
        _ => Vec::new(),
    };
    for p in r.split('/') {
        match p {
            "" | "." => {}
            ".." => drop(at.pop()?),
            p => at.push(p),
        }
    }
    let path = at.join("/");
    let ext = extension(&path);
    (TEXTS.contains(&ext.as_str()) || OTHERS.contains(&ext.as_str())).then_some(path)
}

/// 文字檔中寫到的檔案：引號、括號內的整段，與空白、逗號、等號分開的一段 (`srcset`、沒有引號的屬性)
fn refs(from: &str, text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let script = matches!(extension(from).as_str(), "js" | "mjs" | "json");
    let mut add = |r: &str| {
        // script 裡的網址相對於頁面，不是 script 自己
        for p in [target(from, r), script.then(|| target("", r)).flatten()]
            .into_iter()
            .flatten()
        {
            if !out.contains(&p) {
                out.push(p);
            }
        }
    };
    for whole in text
        .split(['"', '\'', '`', '(', ')', '<', '>', '\n'])
        .filter(|w| w.len() <= MAX_REF)
    {
        // 大多數的文字不含副檔名，先略過
        if !whole.contains('.') {
            continue;
        }
        add(whole);
        whole
            .split([' ', '\t', ',', '='])
            .filter(|p| p.len() < whole.len())
            .for_each(&mut add);
    }
    out
}

/// 內容遮蔽秘密；二進位檔含秘密時為 `None` (不能只遮蔽一段)
fn masked(path: &str, body: Vec<u8>, mask: &Masker) -> Option<Vec<u8>> {
    let text = TEXTS.contains(&extension(path).as_str());
    match String::from_utf8(body) {
        Ok(t) => Some(mask.redact(&t).into_bytes()),
        Err(_) if text => None,
        Err(e) => {
            let body = e.into_bytes();
            (!mask.in_bytes(&body)).then_some(body)
        }
    }
}

/// 主檔與它用到的檔案 (只限主檔所在的資料夾之下)
fn page(at: At, path: &str, mask: &Masker) -> std::result::Result<Bundle, No> {
    let name = readable(path)?;
    let dir = &path[..path.len() - name.len()];
    let body = handoff::read_own(at.exec, at.container, at.agent, path, MAX_BYTES).ok_or(No::Missing)?;
    if body.len() > MAX_BYTES {
        return Err(No::Large);
    }
    let text = String::from_utf8(body).map_err(|_| No::Text)?;
    let text = mask.redact(&text);
    let mut room = MAX_BYTES.saturating_sub(text.len());
    let mut next = refs(name, &text);
    let mut b = Bundle {
        body: Vec::new(),
        files: Vec::new(),
        missing: Vec::new(),
        withheld: Vec::new(),
    };
    let mut files = vec![(name.to_string(), text.into_bytes())];
    let mut seen = std::collections::HashSet::from([name.to_string()]);
    // 第一輪是頁面自己寫的：讀不到就告訴 Agent；之後的多半是 script 裡的字串
    for round in 0..MAX_DEPTH {
        next.retain(|p| readable(&format!("{dir}{p}")).is_ok() && seen.insert(p.clone()));
        next.truncate((MAX_FILES + 1).saturating_sub(files.len()));
        if next.is_empty() {
            break;
        }
        let full: Vec<String> = next.iter().map(|p| format!("{dir}{p}")).collect();
        let got = read_many(at, &full, room).ok_or(No::Missing)?;
        let mut found = Vec::new();
        for (p, r) in std::mem::take(&mut next).into_iter().zip(got) {
            let body = match r {
                Ok(b) => b,
                Err(No::Large) => return Err(No::Large),
                Err(_) => {
                    if round == 0 && b.missing.len() < MAX_TOLD {
                        b.missing.push(p);
                    }
                    continue;
                }
            };
            room = room.saturating_sub(body.len());
            let Some(body) = masked(&p, body, mask) else {
                b.withheld.push(p);
                continue;
            };
            if TEXTS.contains(&extension(&p).as_str())
                && let Ok(t) = std::str::from_utf8(&body)
            {
                found.extend(refs(&p, t));
            }
            b.files.push(p.clone());
            files.push((p, body));
        }
        next = found;
    }
    b.body = pack(&files, &[]);
    Ok(b)
}

/// 圖片：依順序排在一起
fn pictures(at: At, images: &[Image], mask: &Masker) -> std::result::Result<Bundle, No> {
    let mut paths = Vec::new();
    for i in images {
        if ArtifactKind::of(readable(&i.path)?) != Some(ArtifactKind::Image) {
            return Err(No::Kind);
        }
        paths.push(i.path.clone());
    }
    let got = read_many(at, &paths, MAX_BYTES).ok_or(No::Missing)?;
    let mut files = Vec::new();
    for (p, body) in paths.iter().zip(got) {
        files.push((p.clone(), masked(p, body?, mask).ok_or(No::Refused)?));
    }
    let labels: Vec<String> = images.iter().map(|i| i.label.clone().unwrap_or_default()).collect();
    Ok(Bundle {
        body: pack(&files, &labels),
        files: Vec::new(),
        missing: Vec::new(),
        withheld: Vec::new(),
    })
}

/// 一行的短文字：秘密遮蔽，看不見的字元與第一行以外去掉
fn line(what: &str, s: &str, max: usize) -> Result<String> {
    let t = chats::title_of(&chat::masked_title(s));
    if t.is_empty() || t.chars().count() > max {
        return Err(Error::new(format!("{what} must be 1 to {max} characters on one line")));
    }
    Ok(t)
}

struct Kept {
    added: Added,
    bundle: Bundle,
}

/// 讀取、登記並寫檔。`options` 為 `None` 時不動原本的選項 (對話中的連結)
#[allow(clippy::too_many_arguments)]
fn keep(
    store: &Store,
    home: &Home,
    chat: &str,
    (key, name): (&str, &str),
    (title, label): (Option<&str>, Option<&str>),
    options: Option<&Options>,
    bundle: Bundle,
    audit: &dyn Fn(Value) -> Result<()>,
) -> Result<Kept> {
    let sha256 = crate::assets::sha256_hex(&bundle.body);
    let new = New {
        chat,
        path: key,
        name,
        title,
        label,
        bytes: bundle.body.len() as u64,
        sha256: &sha256,
        options,
    };
    let _g = lock();
    let added = store.artifact_add(&chat::new_uuid()?, &new, MAX_TOTAL)?;
    for (id, v) in &added.gone {
        remove(&file(home, id, *v));
    }
    let path = file(home, &added.id, added.version);
    // 登記後、寫檔前中斷過的：同樣的內容再交一次時補寫
    if added.changed || std::fs::symlink_metadata(&path).is_err() {
        audit(
            json!({"action": "artifact", "chat": chat, "artifact": added.id, "version": added.version,
                     "name": name, "bytes": bundle.body.len(), "sha256": sha256}),
        )
        .and_then(|()| write(home, &path, &bundle.body))
        .inspect_err(|_| {
            let _ = store.artifact_drop(&added.id, added.version);
            remove(&path);
        })?;
    }
    Ok(Kept { added, bundle })
}

/// `show_artifact`。`container` 是送出請求的容器，檔案在裡面以 agent 的身分讀取
pub fn show(
    store: &Store,
    home: &Home,
    cfg: &Config,
    from: &Origin,
    (container, exec): (&str, &ContainerExec),
    secrets: &[String],
    a: Value,
) -> Result<Value> {
    let a: ArtifactArgs = args(a)?;
    enabled(cfg)?;
    let c = caller(store, cfg, from)?;
    let images = match (a.path, a.images) {
        (Some(path), None) => vec![Image { path, label: None }],
        (None, Some(l)) if (1..=MAX_IMAGES).contains(&l.len()) => l
            .into_iter()
            .map(|i| {
                let label = i.label.map(|l| line("label", &l, MAX_OPTION)).transpose()?;
                Ok(Image { label, ..i })
            })
            .collect::<Result<Vec<_>>>()?,
        _ => {
            return Err(Error::new(format!(
                "give path, or images with 1 to {MAX_IMAGES} pictures"
            )));
        }
    };
    if images.iter().any(|i| sanitize::leaks_secret(&i.path, secrets)) {
        return Err(Error::new("the path contains a secret; nothing was shown"));
    }
    let bad = |why: No| Error::new(format!("{:?} was not shown: {}", images[0].path, why.why()));
    let first = images[0].path.as_str();
    handoff::own_path(first).map_err(|why| Error::new(format!("{first:?} was not shown: {why}")))?;
    let name = readable(first).map_err(bad)?;
    let kind = ArtifactKind::of(name).ok_or_else(|| bad(No::Kind))?;
    let title = a
        .title
        .as_deref()
        .map(|t| line("title", t, chats::MAX_AGENT_TITLE))
        .transpose()?;
    let options = Options {
        list: a
            .options
            .unwrap_or_default()
            .iter()
            .map(|o| line("each option", o, MAX_OPTION))
            .collect::<Result<_>>()?,
        recommended: a.recommended.map(|r| line("recommended", &r, MAX_OPTION)).transpose()?,
    };
    if options.list.len() == 1 || options.list.len() > MAX_OPTIONS {
        return Err(Error::new(format!("options must list 2 to {MAX_OPTIONS} choices")));
    }
    if options.recommended.as_ref().is_some_and(|r| !options.list.contains(r)) {
        return Err(Error::new("recommended must be one of options"));
    }
    let mask = Masker::new(secrets);
    let at = At {
        exec,
        container,
        agent: from.agent,
    };
    let bundle = if kind == ArtifactKind::Image {
        pictures(at, &images, &mask)
    } else {
        page(at, first, &mask)
    }
    .map_err(bad)?;
    let key = images.iter().map(|i| i.path.as_str()).collect::<Vec<_>>().join("\n");
    let Kept { added, bundle } = keep(
        store,
        home,
        &c.chat.id,
        (&key, name),
        (title.as_deref(), None),
        Some(&options),
        bundle,
        &|e| audit_first(home, &c.agent, e),
    )?;
    let mut out = json!({"artifact": added.id, "version": added.version, "title": added.title, "name": name, "kind": kind,
        "link": format!("artifact:{}", added.id),
        "note": "The user sees a card and opens it next to this chat. This is a copy: call show_artifact again after you change the file. Write link as a markdown link to refer to it, also from another chat."});
    if !options.list.is_empty() {
        out["options"] = json!(options.list);
        out["note"] = json!(
            "The user sees a card and picks an option next to the page; the choice and comments arrive as their next message. A choice is not an approval for push, merge requests or settings. This is a copy: call show_artifact again after you change the file."
        );
    }
    for (k, l) in [
        ("files", &bundle.files),
        ("missing", &bundle.missing),
        ("withheld", &bundle.withheld),
    ] {
        if !l.is_empty() {
            out[k] = json!(l);
        }
    }
    Ok(out)
}

fn enabled(cfg: &Config) -> Result<()> {
    if cfg.web.artifacts {
        return Ok(());
    }
    Err(Error::new(
        "artifacts are turned off (web.artifacts); put the content in your reply",
    ))
}

// ---------------------------------------------------------------- 對話中的連結

/// Agent 下一回合要知道的：上一則訊息打不開的連結
fn told() -> MutexGuard<'static, HashMap<String, Vec<String>>> {
    static TOLD: LazyLock<Mutex<HashMap<String, Vec<String>>>> = LazyLock::new(Default::default);
    TOLD.lock().unwrap_or_else(|e| e.into_inner())
}

/// 接在下一則訊息後面的說明；沒有時為空
pub(super) fn notes(chat: &str) -> String {
    let Some(l) = told().remove(chat) else {
        return String::new();
    };
    format!(
        "\n\n[uran] Problems with the artifact links in your last messages (the user sees them too):\n{}",
        l.join("\n")
    )
}

/// 一個回合中 Agent 的文字：`[標題](artifact:<路徑>)` 當場存一份，換成 `artifact:<id>@<版本>`；存不了的換成 `artifact:!<原因>`
pub(super) struct Links {
    pub home: Home,
    pub chat: String,
    pub agent: String,
    pub container: String,
    pub exec: Box<ContainerExec>,
}

impl Links {
    pub fn resolve(&self, text: &str, mask: &Masker) -> Option<String> {
        static LINK: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"\[([^\[\]\n]{1,200})\]\(\s*(?:<artifact:([^<>\n]{1,1100})>|artifact:([^\s()<>]{1,1100}))\s*\)")
                .expect("fixed pattern")
        });
        if !text.contains("artifact:") {
            return None;
        }
        let store = Store::open(&self.home).ok()?;
        let repos: Vec<String> = store
            .repos(Some(&self.agent))
            .ok()?
            .into_iter()
            .map(|r| r.path)
            .collect();
        let (mut out, mut fence, mut done) = (String::new(), false, 0);
        for l in text.split_inclusive('\n') {
            if l.trim_start().starts_with("```") {
                fence = !fence;
            }
            if fence {
                out.push_str(l);
                continue;
            }
            let mut from = 0;
            for m in LINK.captures_iter(l) {
                let (all, want) = (m.get(0)?, m.get(2).or(m.get(3))?.as_str());
                // 在 `code` 裡是範例
                if l[..all.start()].matches('`').count() % 2 == 1 || done == MAX_LINKS {
                    continue;
                }
                done += 1;
                out.push_str(&l[from..all.start()]);
                let (path, place) = want.split_once('#').map_or((want, None), |(p, f)| (p, Some(f)));
                let to = self
                    .one(
                        &store,
                        &repos,
                        (path, line("label", &m[1], chats::MAX_AGENT_TITLE).ok().as_deref()),
                        mask,
                    )
                    .unwrap_or_else(|no| {
                        self.tell(path, no.why());
                        format!("!{}", no.code())
                    });
                out.push_str(&format!("[{}](artifact:{to}", &m[1]));
                if let Some(f) = place.filter(|f| f.len() <= 200) {
                    out.push_str(&format!("#{f}"));
                }
                out.push(')');
                from = all.end();
            }
            out.push_str(&l[from..]);
        }
        (out != text).then_some(out)
    }

    /// 編號 (可以帶版本) 或路徑 → `<id>@<版本>`
    fn one(
        &self,
        store: &Store,
        repos: &[String],
        (want, label): (&str, Option<&str>),
        mask: &Masker,
    ) -> std::result::Result<String, No> {
        let (id, version) = want.split_once('@').map_or((want, None), |(i, v)| (i, Some(v)));
        if ChatId::parse(id).is_ok() {
            let a = store.artifact(id).ok().flatten().ok_or(No::Missing)?;
            let v = match version {
                None => a.versions.first(),
                Some(v) => a.versions.iter().find(|x| x.version.to_string() == v),
            };
            return Ok(format!("{id}@{}", v.ok_or(No::Missing)?.version));
        }
        let at = At {
            exec: &*self.exec,
            container: &self.container,
            agent: &self.agent,
        };
        let path = percent_decode(want).ok_or(No::Missing)?;
        let audit = |e: Value| audit_first(&self.home, &self.agent, e);
        let k = snapshot(store, &self.home, at, &self.chat, repos, (&path, label), mask, &audit)?;
        for (l, why) in [
            (&k.bundle.missing, "could not be read"),
            (&k.bundle.withheld, "left out: contains a secret"),
        ] {
            if !l.is_empty() {
                self.tell(want, &format!("opens, but files it uses {why}: {}", l.join(", ")));
            }
        }
        Ok(format!("{}@{}", k.added.id, k.added.version))
    }

    /// 下一個回合告訴 Agent
    fn tell(&self, path: &str, why: &str) {
        let mut t = told();
        let l = t.entry(self.chat.clone()).or_default();
        if l.len() < MAX_TOLD {
            l.push(format!("- {path}: {why}"));
        }
    }
}

/// 存下檔案現在的內容。`path` 的找法同對話中的檔案路徑 ([`super::chat_files::locate`])
#[allow(clippy::too_many_arguments)]
fn snapshot(
    store: &Store,
    home: &Home,
    at: At,
    chat: &str,
    repos: &[String],
    (path, label): (&str, Option<&str>),
    mask: &Masker,
    audit: &dyn Fn(Value) -> Result<()>,
) -> std::result::Result<Kept, No> {
    let plain =
        !path.is_empty() && path.len() <= 1024 && !path.chars().any(|c| c.is_control() || sanitize::is_unsafe(c));
    if !plain || mask.has_secret(path) {
        return Err(No::Missing);
    }
    let kind = ArtifactKind::of(path.rsplit('/').next().unwrap_or(path)).ok_or(No::Kind)?;
    let own = format!("/workspace/{}", at.agent);
    let real = super::chat_files::locate(at.exec, at.container, &own, repos, path).ok_or(No::Missing)?;
    let rel = real
        .strip_prefix(&own)
        .and_then(|p| p.strip_prefix('/'))
        .ok_or(No::Missing)?;
    let name = readable(rel)?;
    // 實際的檔名也要是同一種 (路徑可以經過連結)
    if ArtifactKind::of(name) != Some(kind) {
        return Err(No::Kind);
    }
    let bundle = if kind == ArtifactKind::Image {
        pictures(
            at,
            &[Image {
                path: rel.into(),
                label: None,
            }],
            mask,
        )?
    } else {
        page(at, rel, mask)?
    };
    keep(store, home, chat, (rel, name), (None, label), None, bundle, audit).map_err(|e| {
        dlog!("artifact: {}", sanitize::terminal_safe(&e.0));
        match e.0.as_str() {
            m if m.starts_with(MANY) => No::Many,
            m if m.starts_with(FULL) => No::Full,
            _ => No::Failed,
        }
    })
}

/// `chats.artifact_open`：打開對話中寫到的檔案，看到的是它現在的內容
pub(super) fn open(ctx: &Context, mask: &Masker, actor: &Username, a: &ArtifactOpen) -> OpResult {
    let cfg = super::web::load_cfg(ctx)?;
    enabled(&cfg).map_err(|e| e.0)?;
    let store = Store::open(&ctx.home).map_err(internal)?;
    let c = super::web_chats::get(&store, a.id.as_str())?;
    let no = |why: &str| {
        to_value(ArtifactOpened {
            problem: Some(why.into()),
            ..ArtifactOpened::default()
        })
    };
    let running = super::services::running_services(ctx).map_err(internal)?;
    if !running.contains(&crate::agents::service(&c.environment)) {
        return no("stopped");
    }
    let exec = super::daemon::container_exec(ctx.engine().map_err(internal)?.clone());
    let at = At {
        exec: &*exec,
        container: &crate::agents::container(&c.environment),
        agent: &c.agent,
    };
    let repos: Vec<String> = store
        .repos(Some(&c.agent))
        .map_err(internal)?
        .into_iter()
        .map(|r| r.path)
        .collect();
    let audit = |e: Value| super::web::audit_first(ctx, "chat", Some(actor), e).map_err(Error::new);
    match snapshot(
        &store,
        &ctx.home,
        at,
        &c.id,
        &repos,
        (a.path.as_str(), None),
        mask,
        &audit,
    ) {
        Ok(k) => to_value(ArtifactOpened {
            id: k.added.id,
            version: k.added.version,
            problem: None,
        }),
        Err(e) => no(e.code()),
    }
}

fn write(home: &Home, path: &Path, body: &[u8]) -> Result<()> {
    home::ensure_private_dir(&dir(home))?;
    home::ensure_private_dir(path.parent().ok_or_else(|| Error::new("no artifact folder"))?)?;
    home::write_atomic(path, body)
}

/// 刪除一版的檔案，目錄空了也刪除；刪不掉的留給 [`prune`]
fn remove(path: &Path) {
    let _ = std::fs::remove_file(path);
    if let Some(d) = path.parent() {
        let _ = std::fs::remove_dir(d);
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SiteArgs {
    port: u16,
    #[serde(default)]
    path: String,
}

/// `show_site`：對話頁由結果顯示卡片
pub fn site(store: &Store, home: &Home, cfg: &Config, from: &Origin, a: Value) -> Result<Value> {
    let a: SiteArgs = args(a)?;
    enabled(cfg)?;
    let c = caller(store, cfg, from)?;
    if !a.path.is_empty() && !a.path.starts_with('/') {
        return Err(Error::new("path must start with /"));
    }
    let site = SiteUrl::parse(&format!("{}{}", a.port, a.path)).map_err(|_| {
        Error::new("port must be 1 to 65535, and path at most 1000 visible ASCII characters (percent-encode others)")
    })?;
    audit_first(
        home,
        &c.agent,
        json!({"action": "site", "chat": c.chat.id, "port": a.port}),
    )?;
    Ok(json!({"site": site,
        "note": "The user sees a card and opens it when they want. Keep the server running (uran-bg) until they are done."}))
}

/// `chats.artifacts`：一段對話的、一份，或全部
pub(super) fn list(ctx: &Context, a: &ArtifactQuery) -> OpResult {
    let store = Store::open(&ctx.home).map_err(internal)?;
    let on = super::web::load_cfg(ctx)?.web.artifacts;
    let all = a.id.is_none() && a.artifact.is_none();
    let mut artifacts: Vec<_> = store
        .artifacts(
            a.id.as_ref().map(ChatId::as_str),
            a.artifact.as_ref().map(ChatId::as_str),
        )
        .map_err(internal)?
        .into_iter()
        .filter_map(|a| {
            Some(ArtifactView {
                kind: ArtifactKind::of(&a.name)?,
                id: a.id,
                title: a.title,
                name: a.name,
                chat: a.chat,
                chat_title: a.chat_title,
                agent: a.agent,
                main: a.main,
                updated_ms: a.updated_ms,
                options: a.options.list,
                recommended: a.options.recommended,
                waiting: a.waiting && on,
                answer: a.answer,
                versions: a
                    .versions
                    .iter()
                    .map(|v| ArtifactVersion {
                        version: v.version,
                        bytes: v.bytes,
                        created_ms: v.created_ms,
                    })
                    .collect(),
            })
        })
        .collect();
    let total = artifacts.len();
    if all {
        // 等你選的先留下；前端依更新時間排
        artifacts.sort_by_key(|a: &ArtifactView| !a.waiting);
        artifacts = super::web::fit(artifacts.into_iter().take(super::web::LIST_MAX));
    }
    to_value(ArtifactList {
        truncated: artifacts.len() < total,
        artifacts,
    })
}

/// `chats.artifact`
pub(super) fn part(ctx: &Context, a: &ArtifactRead) -> OpResult {
    let gone = || {
        to_value(ArtifactPart {
            data: String::new(),
            parts: 0,
        })
    };
    let (id, version) = (a.id.as_str(), a.version.get());
    let store = Store::open(&ctx.home).map_err(internal)?;
    if !store.artifact_exists(id, version).map_err(internal)? {
        return gone();
    }
    let Ok(mut f) = home::open_nofollow(&file(&ctx.home, id, version)) else {
        return gone();
    };
    let Ok(len) = f.metadata().map(|m| m.len()) else {
        return gone();
    };
    let size = ARTIFACT_PART as u64;
    // 空的檔案也有一段
    let parts = len.div_ceil(size).max(1);
    if a.part >= parts {
        return Err("the artifact has no such part".into());
    }
    let mut body = Vec::new();
    let read = f
        .seek(SeekFrom::Start(a.part * size))
        .and_then(|_| f.take(size).read_to_end(&mut body));
    if read.is_err() {
        return gone();
    }
    to_value(ArtifactPart {
        data: sanitize::base64(&body),
        parts: parts as u32,
    })
}

/// 刪除對話已刪除的，以及資料庫沒有的檔案
pub fn prune(home: &Home, store: &Store) -> Result<()> {
    let _g = lock();
    home::ensure_private_dir(&dir(home))?;
    let keep: std::collections::HashSet<PathBuf> = store
        .artifacts_prune()?
        .iter()
        .map(|(id, v)| file(home, id, *v))
        .collect();
    let list = |d: &Path| -> Result<Vec<PathBuf>> {
        std::fs::read_dir(d)
            .map_err(|e| Error::io(d.display(), e))?
            .map(|e| e.map(|e| e.path()).map_err(|e| Error::io(d.display(), e)))
            .collect()
    };
    for d in list(&dir(home))? {
        if !keep.iter().any(|k| k.starts_with(&d)) {
            crate::assets::remove_tree(&d)?;
            continue;
        }
        for p in list(&d)?.iter().filter(|p| !keep.contains(*p)) {
            crate::assets::remove_tree(p)?;
        }
    }
    Ok(())
}

/// 讀檔的腳本照實執行 (容器內是 Linux)，`/workspace` 換成暫存資料夾
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::tasks::artifacts::{MAX_PER_CHAT, MAX_VERSIONS};
    use uran_web_proto::wire::Id;

    const SESSION: &str = "0123456789abcdef";
    const SECRET: &str = "registered-secret-0123456789";

    struct Fix {
        _tmp: tempfile::TempDir,
        ctx: Context,
        store: Store,
        chat: String,
        ip: String,
    }

    fn fix() -> Fix {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::default();
        cfg.agents.insert("main".into(), Default::default());
        cfg.save(&home).unwrap();
        let store = Store::open(&home).unwrap();
        let ip = crate::agents::ip_of(&cfg.environments, "default").unwrap();
        let mut f = Fix {
            _tmp: tmp,
            ctx: Context::for_test(home, cfg),
            store,
            chat: String::new(),
            ip,
        };
        f.chat = f.new_chat();
        f
    }

    impl Fix {
        /// 新的對話，並讓它成為 [`SESSION`] 的回合
        fn new_chat(&self) -> String {
            let id = chat::new_uuid().unwrap();
            self.store
                .chat_create(&id, "main", "default", "web", None, "t")
                .unwrap();
            chat::fake_turn_for_test("main", SESSION, &id, "default");
            id
        }

        fn from(&self) -> Origin<'_> {
            Origin {
                agent: "main",
                session: SESSION,
                source: Some(&self.ip),
                host: None,
            }
        }

        /// `~/<path>` (agent `main` 的資料夾)
        fn put(&self, path: &str, body: &[u8]) {
            let p = self.ws().join("main").join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }

        fn ws(&self) -> PathBuf {
            std::fs::canonicalize(self._tmp.path()).unwrap().join("ws")
        }

        fn exec(&self) -> Box<ContainerExec> {
            let ws = self.ws().to_str().unwrap().to_string();
            Box::new(move |c: &str, argv: &[String]| {
                assert_eq!(c, "uran-agent");
                let argv: Vec<String> = argv.iter().map(|a| a.replace("/workspace", &ws)).collect();
                let out = std::process::Command::new(&argv[0]).args(&argv[1..]).output().unwrap();
                // 腳本印出的實際路徑換回容器內的
                let n = ws.len();
                let body = match out.stdout.strip_prefix(b"file\n") {
                    Some(b) if b.starts_with(ws.as_bytes()) => [b"file\n/workspace", &b[n..]].concat(),
                    _ => out.stdout,
                };
                out.status.success().then_some(body)
            })
        }

        fn show(&self, a: Value, body: &[u8]) -> Result<Value> {
            if let Some(p) = a["path"].as_str() {
                self.put(p, body);
            }
            let exec = self.exec();
            let secrets = [SECRET.to_string()];
            show(
                &self.store,
                &self.ctx.home,
                &self.ctx.cfg,
                &self.from(),
                ("uran-agent", &*exec),
                &secrets,
                a,
            )
        }

        fn site(&self, a: Value) -> Result<Value> {
            site(&self.store, &self.ctx.home, &self.ctx.cfg, &self.from(), a)
        }

        fn part(&self, id: &str, version: u64, part: u64) -> std::result::Result<(Vec<u8>, u64), String> {
            let a = ArtifactRead {
                id: ChatId::parse(id).unwrap(),
                version: Id::new(version).unwrap(),
                part,
            };
            super::part(&self.ctx, &a).map(|v| {
                let data = crate::tls::base64_decode(v["data"].as_str().unwrap()).unwrap();
                (data, v["parts"].as_u64().unwrap())
            })
        }

        /// 一版的檔案與說明
        fn bundle(&self, id: &str, version: u64) -> (Vec<(String, Vec<u8>)>, Value) {
            let (mut body, parts) = self.part(id, version, 0).unwrap();
            for n in 1..parts {
                body.extend(self.part(id, version, n).unwrap().0);
            }
            let end = body.iter().position(|b| *b == b'\n').unwrap();
            let head: Value = serde_json::from_slice(&body[..end]).unwrap();
            let mut rest = &body[end + 1..];
            let files = head["files"].as_array().unwrap().iter().map(|f| {
                let (one, next) = rest.split_at(f["bytes"].as_u64().unwrap() as usize);
                rest = next;
                (f["path"].as_str().unwrap().to_string(), one.to_vec())
            });
            let files: Vec<_> = files.collect();
            assert!(rest.is_empty());
            (files, head["labels"].clone())
        }

        fn main(&self, id: &str, version: u64) -> Vec<u8> {
            self.bundle(id, version).0.remove(0).1
        }

        fn names(&self, id: &str) -> Vec<String> {
            self.bundle(id, 1).0.into_iter().map(|f| f.0).collect()
        }

        fn links(&self) -> Links {
            Links {
                home: Home::open_at(&self.ctx.home.root).unwrap(),
                chat: self.chat.clone(),
                agent: "main".into(),
                container: "uran-agent".into(),
                exec: self.exec(),
            }
        }

        fn list(&self) -> Value {
            let q = ArtifactQuery {
                id: Some(ChatId::parse(&self.chat).unwrap()),
                artifact: None,
            };
            list(&self.ctx, &q).unwrap()["artifacts"].take()
        }

        fn files(&self) -> usize {
            let Ok(d) = std::fs::read_dir(dir(&self.ctx.home)) else {
                return 0;
            };
            d.map(|d| std::fs::read_dir(d.unwrap().path()).unwrap().count()).sum()
        }

        fn log(&self) -> Vec<Value> {
            let Ok(d) = std::fs::read_dir(self.ctx.home.root.join(crate::audit::HOST_DIR)) else {
                return Vec::new();
            };
            d.flat_map(|e| {
                let text = std::fs::read_to_string(e.unwrap().path()).unwrap();
                text.lines()
                    .map(|l| serde_json::from_str(l).unwrap())
                    .collect::<Vec<Value>>()
            })
            .collect()
        }
    }

    #[test]
    fn the_same_file_becomes_a_new_version() {
        let f = fix();
        let a = f
            .show(json!({"path": "out/Report.HTML", "title": "訂單"}), b"<b>1</b>")
            .unwrap();
        assert_eq!(
            (&a["version"], &a["title"], &a["name"], &a["kind"]),
            (&json!(1), &json!("訂單"), &json!("Report.HTML"), &json!("html"))
        );
        let id = a["artifact"].as_str().unwrap();
        // 內容沒變：不另存；沒給標題時沿用
        let same = f.show(json!({"path": "out/Report.HTML"}), b"<b>1</b>").unwrap();
        assert_eq!(
            (&same["artifact"], &same["version"], &same["title"]),
            (&a["artifact"], &json!(1), &json!("訂單"))
        );
        let two = f.show(json!({"path": "out/Report.HTML"}), b"<b>2</b>").unwrap();
        assert_eq!((&two["artifact"], &two["version"]), (&a["artifact"], &json!(2)));
        // 檔案不見了 (登記後中斷)：同樣的內容再交一次就補寫
        std::fs::remove_file(file(&f.ctx.home, id, 2)).unwrap();
        assert_eq!(f.part(id, 2, 0).unwrap().1, 0);
        assert_eq!(
            f.show(json!({"path": "out/Report.HTML"}), b"<b>2</b>").unwrap()["version"],
            2
        );
        assert_eq!(f.main(id, 1), b"<b>1</b>");
        assert_eq!(f.main(id, 2), b"<b>2</b>");
        assert_eq!(f.part(id, 3, 0).unwrap().1, 0, "no such version");
        assert!(f.part(id, 2, 1).is_err());
        // 別的檔案另外一份，最近更新的在前；別的對話看不到
        f.show(json!({"path": "b.mmd"}), b"graph TD").unwrap();
        let l = f.list();
        assert_eq!((&l[0]["title"], &l[0]["kind"]), (&json!("b.mmd"), &json!("mermaid")));
        assert_eq!(l[1]["versions"][0]["version"], 2);
        let whole = pack(&[("Report.HTML".into(), b"<b>1</b>".to_vec())], &[]);
        assert_eq!(l[1]["versions"][1]["bytes"], whole.len());
        let other = f.new_chat();
        let c = f.show(json!({"path": "out/Report.HTML"}), b"<b>1</b>").unwrap();
        assert_ne!(c["artifact"], a["artifact"]);
        assert_eq!(f.store.artifacts(Some(&other), None).unwrap().len(), 1);
        // 稽核：每一版一筆，補寫的另記一筆，沒有內容
        let log = f.log();
        let log: Vec<_> = log.iter().filter(|e| e["action"] == "artifact").collect();
        assert_eq!(log.len(), 5);
        let sha = crate::assets::sha256_hex(&whole);
        assert_eq!(
            (
                &log[0]["event"],
                &log[0]["via"],
                &log[0]["chat"],
                &log[0]["version"],
                &log[0]["sha256"]
            ),
            (&json!("chat"), &json!("agent"), &json!(f.chat), &json!(1), &json!(sha))
        );
        assert!(!log.iter().any(|e| e.to_string().contains("<b>")));
    }

    /// 不收的在讀檔之前擋下：路徑穿越、憑證檔、其他副檔名 (含大小寫與結尾變形)、含秘密的路徑
    #[test]
    fn paths_and_types_are_checked_before_reading() {
        let f = fix();
        let exec = |_: &str, _: &[String]| -> Option<Vec<u8>> { panic!("read") };
        for bad in [
            "",
            "../b/x.html",
            "a/../../b/x.html",
            "/etc/x.html",
            "./x.html",
            "a//x.html",
            "a\\x.html",
            "a\u{202e}.html",
            "a\n.html",
            "x.htm\u{200b}l",
            "x",
            "x.js",
            "x.html.exe",
            "x.html/",
            "x.png.js",
            "../b/x.png",
            "x.html.",
            "html",
            ".env/x.html",
            "a/.Env.local/x.md",
            "secrets.json/x.md",
            "registered-secret-0123456789.html",
        ] {
            let at: (&str, &ContainerExec) = ("uran-agent", &exec);
            let r = show(
                &f.store,
                &f.ctx.home,
                &f.ctx.cfg,
                &f.from(),
                at,
                &[SECRET.into()],
                json!({"path": bad}),
            );
            let e = r.expect_err(bad).0;
            assert!(!e.contains(SECRET), "{e}");
        }
        assert!(f.show(json!({"path": "a.html", "title": " "}), b"x").is_err());
        assert!(f.show(json!({"path": "a.html", "chat": f.chat}), b"x").is_err());
        assert!(f.show(json!({"path": "a.html"}), b"\xff\xfe").is_err(), "not UTF-8");
        let big = vec![b'x'; MAX_BYTES + 1];
        assert!(f.show(json!({"path": "a.html"}), &big).is_err());
        assert!(
            f.show(json!({"path": "a.html"}), &big[1..]).is_ok(),
            "exactly the limit"
        );
        // 第一行之後剛好 16 MiB：33 段
        let id = f.list()[0]["id"].as_str().unwrap().to_string();
        assert_eq!(f.main(&id, 1).len(), MAX_BYTES);
        let head = pack(&[("a.html".into(), vec![b'x'; MAX_BYTES])], &[]).len() - MAX_BYTES;
        let (last, parts) = f.part(&id, 1, 32).unwrap();
        assert_eq!((last.len(), parts), (head, 33));
        assert!(f.part(&id, 1, 33).is_err());
    }

    /// 只有這段對話執行中的回合、來自它的 Environment 才能用
    #[test]
    fn only_the_calling_chat_turn_can_show() {
        let f = fix();
        let exec = |_: &str, _: &[String]| -> Option<Vec<u8>> { panic!("read") };
        for (agent, session, source) in [
            ("main", "", Some(f.ip.as_str())),
            ("main", "fedcba9876543210", Some(&f.ip)),
            ("other", SESSION, Some(&f.ip)),
            ("main", SESSION, None),
            ("main", SESSION, Some("10.231.0.99")),
        ] {
            let from = Origin {
                agent,
                session,
                source,
                host: None,
            };
            let at: (&str, &ContainerExec) = ("uran-agent", &exec);
            let (s, h, c) = (&f.store, &f.ctx.home, &f.ctx.cfg);
            assert!(show(s, h, c, &from, at, &[], json!({"path": "a.html"})).is_err());
            assert!(site(s, h, c, &from, json!({"port": 80})).is_err());
        }
    }

    #[test]
    fn secrets_are_masked_and_other_characters_are_kept() {
        let f = fix();
        let body = format!("<p>{SECRET}</p>\u{202e}\r\n");
        let a = f.show(json!({"path": "a.html"}), body.as_bytes()).unwrap();
        let shown = f.main(a["artifact"].as_str().unwrap(), 1);
        assert_eq!(String::from_utf8(shown).unwrap(), "<p>[secret]</p>\u{202e}\r\n");
    }

    #[test]
    fn versions_and_artifacts_have_limits() {
        let f = fix();
        let mut id = String::new();
        for i in 1..=MAX_VERSIONS + 2 {
            let a = f.show(json!({"path": "a.html"}), i.to_string().as_bytes()).unwrap();
            assert_eq!(a["version"], i);
            id = a["artifact"].as_str().unwrap().into();
        }
        assert_eq!(f.files(), MAX_VERSIONS as usize);
        assert_eq!(f.part(&id, 2, 0).unwrap().1, 0, "the oldest are gone");
        assert_eq!(f.main(&id, 3), b"3");
        for i in 1..MAX_PER_CHAT {
            f.show(json!({"path": format!("{i}.md")}), b"x").unwrap();
        }
        assert!(f.show(json!({"path": "one-more.md"}), b"x").is_err());
        assert!(
            f.show(json!({"path": "1.md"}), b"y").is_ok(),
            "a new version still fits"
        );
        // 對話中的連結也說得出原因
        f.put("more.md", b"x");
        let text = f.links().resolve("[a](artifact:more.md)", &Masker::new(&[]));
        assert_eq!(text.as_deref(), Some("[a](artifact:!many)"));
    }

    /// 查全部：每份只有最新的一版，等你選的不會被擠掉，還有沒列出的時說明
    #[test]
    fn the_whole_list_stays_small() {
        let f = fix();
        let all = || list(&f.ctx, &ArtifactQuery::default()).unwrap();
        f.show(json!({"path": "a.html", "options": ["甲", "乙"]}), b"1")
            .unwrap();
        f.show(json!({"path": "a.html", "options": ["甲", "乙"]}), b"2")
            .unwrap();
        let l = all();
        assert_eq!(l["truncated"], false);
        assert_eq!(l["artifacts"][0]["versions"].as_array().unwrap().len(), 1);
        assert_eq!(l["artifacts"][0]["versions"][0]["version"], 2);
        assert_eq!(f.list()[0]["versions"].as_array().unwrap().len(), 2);
        for c in 0..4 {
            let chat = f.new_chat();
            for i in 0..MAX_PER_CHAT {
                let path = format!("{c}-{i}.md");
                let new = New {
                    chat: &chat,
                    path: &path,
                    name: "a.md",
                    title: None,
                    label: None,
                    options: None,
                    bytes: 1,
                    sha256: "x",
                };
                f.store.artifact_add(&chat::new_uuid().unwrap(), &new, 1000).unwrap();
            }
        }
        let l = all();
        assert_eq!(l["truncated"], true);
        let got = l["artifacts"].as_array().unwrap();
        assert_eq!(
            (got.len(), &got[0]["waiting"]),
            (super::super::web::LIST_MAX, &json!(true))
        );
    }

    /// 滿了只刪已封存對話的，最久沒更新的先刪；仍放不下時拒絕，什麼都不改
    #[test]
    fn a_full_area_drops_archived_chats_first() {
        let f = fix();
        let add = |chat: &str, path: &str, bytes: u64, max: u64| {
            let new = New {
                chat,
                path,
                name: "a.md",
                title: None,
                label: None,
                options: None,
                bytes,
                sha256: path,
            };
            f.store.artifact_add(&chat::new_uuid().unwrap(), &new, max)
        };
        let archived = f.new_chat();
        let old = add(&archived, "1", 60, 100).unwrap();
        assert!(add(&f.chat, "2", 60, 100).is_err(), "still open");
        assert_eq!(f.store.artifacts(Some(&f.chat), None).unwrap(), []);
        f.store.chat_transition(&archived, chats::Transition::Close).unwrap();
        assert!(add(&f.chat, "3", 101, 100).is_err(), "larger than the area");
        assert_eq!(
            f.store.artifacts(Some(&archived), None).unwrap().len(),
            1,
            "nothing was dropped"
        );
        let new = add(&f.chat, "2", 60, 100).unwrap();
        assert_eq!(new.gone, [(old.id, 1)]);
        assert_eq!(f.store.artifacts(Some(&archived), None).unwrap(), []);
    }

    /// 清理：對話已刪除的、資料庫沒有的都刪除，其他留下
    #[test]
    fn prune_removes_what_no_chat_owns() {
        let f = fix();
        let a = f.show(json!({"path": "a.html"}), b"x").unwrap();
        let id = a["artifact"].as_str().unwrap();
        let root = dir(&f.ctx.home);
        std::fs::write(root.join(id).join("9"), "left over").unwrap();
        std::fs::create_dir(root.join("stray")).unwrap();
        prune(&f.ctx.home, &f.store).unwrap();
        assert_eq!((f.files(), root.join("stray").exists()), (1, false));
        f.store
            .artifact_add(
                &chat::new_uuid().unwrap(),
                &New {
                    chat: "gone",
                    path: "a.md",
                    name: "a.md",
                    title: None,
                    label: None,
                    options: None,
                    bytes: 1,
                    sha256: "x",
                },
                MAX_TOTAL,
            )
            .unwrap();
        prune(&f.ctx.home, &f.store).unwrap();
        assert_eq!(f.store.artifacts(Some("gone"), None).unwrap(), []);
        assert_eq!(f.main(id, 1), b"x");
    }

    /// 寫不進稽核就不收
    #[test]
    fn nothing_is_kept_without_an_audit_record() {
        let f = fix();
        let logs = f.ctx.home.root.join(crate::audit::HOST_DIR);
        let _ = crate::assets::remove_tree(&logs);
        std::fs::write(&logs, "not a directory").unwrap();
        assert!(f.show(json!({"path": "a.html"}), b"x").is_err());
        assert!(f.site(json!({"port": 80})).is_err());
        assert_eq!(
            (f.files(), f.store.artifacts(Some(&f.chat), None).unwrap()),
            (0, Vec::new())
        );
    }

    #[test]
    fn a_site_is_always_on_localhost() {
        let f = fix();
        let r = f.site(json!({"port": 5173, "path": "/orders?x=1"})).unwrap();
        assert_eq!(r["site"], "5173/orders?x=1");
        assert_eq!(f.site(json!({"port": 80})).unwrap()["site"], "80");
        for bad in [
            json!({}),
            json!({"port": 0}),
            json!({"port": 65536}),
            json!({"port": "80"}),
            json!({"port": 80, "path": "@evil.example/"}),
            json!({"port": 80, "path": ".evil.example"}),
            json!({"port": 80, "path": "/\\evil.example"}),
            json!({"port": 80, "path": "/a b"}),
            json!({"port": 80, "path": "/中"}),
            json!({"port": 80, "path": format!("/{}", "x".repeat(1024))}),
            json!({"port": 80, "url": "https://evil.example"}),
        ] {
            assert!(f.site(bad.clone()).is_err(), "{bad}");
        }
        let log = f.log();
        assert_eq!(log.iter().filter(|e| e["action"] == "site").count(), 2);
    }

    /// 頁面用到的檔案一起帶上，只限它的資料夾之內；讀不到的告訴 Agent
    #[test]
    fn a_page_brings_the_files_it_uses() {
        let f = fix();
        f.put(
            "out/css/a b.css",
            b"@import 'more.css'; i{background:url(../img/x.png)}",
        );
        f.put("out/css/more.css", b"b{}");
        f.put("out/img/x.png", b"\x89PNG\xff");
        f.put("out/img/2x.webp", b"w");
        f.put("out/app.js", b"import './lib.mjs'; fetch('data/list.json')");
        f.put("out/lib.mjs", b"1");
        f.put("out/data/list.json", b"[]");
        f.put("out/two.html", b"<img src=img/x.png>");
        f.put("out/unused.css", b"");
        f.put("top.css", b"outside the folder");
        f.put("out/.env/x.css", b"TOKEN=1");
        f.put("out/id_rsa.txt", b"key");
        std::fs::create_dir_all(f.ws().join("dev")).unwrap();
        std::fs::write(f.ws().join("dev/secret.css"), "other agent").unwrap();
        let out = f.ws().join("main/out");
        std::os::unix::fs::symlink("../../dev/secret.css", out.join("link.css")).unwrap();
        std::os::unix::fs::symlink("../../dev", out.join("dev")).unwrap();
        let html = r#"<link rel=stylesheet href="css/a%20b.css?v=1"><script src='./app.js'></script>
<img srcset="img/2x.webp 2x, img/x.png 1x"><a href=two.html#x>2</a><link href="gone.css">
<img src="../top.css"><img src="%2e%2e/top.css"><img src="..%2ftop.css"><img src="css/../../top.css">
<img src="/etc/passwd.txt"><img src="file:///etc/x.txt"><img src="//evil.example/x.js"><img src="https://evil.example/x.js">
<img src="link.css"><img src="dev/secret.css"><img src=".env/x.css"><img src="css\..\..\top.css">"#;
        let a = f.show(json!({"path": "out/index.html"}), html.as_bytes()).unwrap();
        let id = a["artifact"].as_str().unwrap();
        let mut names = f.names(id);
        assert_eq!(names.remove(0), "index.html");
        names.sort();
        assert_eq!(
            names,
            [
                "app.js",
                "css/a b.css",
                "css/more.css",
                "data/list.json",
                "img/2x.webp",
                "img/x.png",
                "lib.mjs",
                "two.html"
            ]
        );
        let (files, _) = f.bundle(id, 1);
        assert!(files.contains(&("img/x.png".into(), b"\x89PNG\xff".to_vec())));
        let missing = a["missing"].to_string();
        for p in ["gone.css", "link.css", "dev/secret.css"] {
            assert!(missing.contains(p), "{missing}");
        }
        assert!(
            !files
                .iter()
                .any(|(_, b)| String::from_utf8_lossy(b).contains("other agent"))
        );
        // 只有帶上的檔案變了也是新的一版
        f.put("out/lib.mjs", b"2");
        assert_eq!(
            f.show(json!({"path": "out/index.html"}), html.as_bytes()).unwrap()["version"],
            2
        );
    }

    /// 帶上的檔案也遮蔽秘密；二進位檔含秘密的整個不帶。加起來超過上限時整頁不收
    #[test]
    fn files_of_a_page_are_masked_and_counted() {
        let f = fix();
        f.put("s.js", format!("k='{SECRET}'").as_bytes());
        f.put("s.png", &[b"\xff\xfe", SECRET.as_bytes()].concat());
        let html = b"<script src=s.js></script><img src=s.png>";
        let a = f.show(json!({"path": "a.html"}), html).unwrap();
        let (files, _) = f.bundle(a["artifact"].as_str().unwrap(), 1);
        assert_eq!(files[1], ("s.js".to_string(), b"k='[secret]'".to_vec()));
        assert_eq!((files.len(), &a["withheld"]), (2, &json!(["s.png"])));
        f.put("s.png", &vec![0xff; MAX_BYTES]);
        let e = f.show(json!({"path": "a.html"}), html).unwrap_err().0;
        assert!(e.contains("16 MiB"), "{e}");
    }

    #[test]
    fn pictures_and_options_are_kept_together() {
        let f = fix();
        f.put("now.png", b"\x89now");
        f.put("b/new.png", b"\x89new");
        let two = json!([{"path": "now.png", "label": "現在"}, {"path": "b/new.png"}]);
        let a = f
            .show(
                json!({"images": two, "title": "匯出頁", "options": ["A：左", "B：右"], "recommended": "A：左"}),
                b"",
            )
            .unwrap();
        let id = a["artifact"].as_str().unwrap();
        let (files, labels) = f.bundle(id, 1);
        assert_eq!(
            files,
            [
                ("now.png".to_string(), b"\x89now".to_vec()),
                ("b/new.png".into(), b"\x89new".to_vec())
            ]
        );
        assert_eq!(labels, json!(["現在", ""]));
        let l = f.list();
        assert_eq!(
            (&l[0]["kind"], &l[0]["waiting"], &l[0]["recommended"], &l[0]["options"]),
            (
                &json!("image"),
                &json!(true),
                &json!("A：左"),
                &json!(["A：左", "B：右"])
            )
        );
        // 選了就不再等；再交一次同樣的又要選一次
        f.store
            .artifacts_answered("another chat", Some((id, Some("A：左"))))
            .unwrap();
        let l = f.list();
        assert_eq!((&l[0]["waiting"], &l[0]["answer"]), (&json!(false), &json!("A：左")));
        f.show(json!({"images": two, "options": ["A", "B"]}), b"").unwrap();
        assert_eq!(
            (&f.list()[0]["waiting"], &f.list()[0]["title"]),
            (&json!(true), &json!("匯出頁"))
        );
        f.store.artifacts_answered(&f.chat, None).unwrap();
        assert_eq!(f.list()[0]["waiting"], false);
        for bad in [
            json!({}),
            json!({"images": []}),
            json!({"path": "now.png", "images": two}),
            json!({"images": [{"path": "now.png"}, {"path": "../main/now.png"}]}),
            json!({"images": [{"path": "now.png"}, {"path": "a.html"}]}),
            json!({"images": [{"path": "now.png"}, {"path": "gone.png"}]}),
            json!({"images": two, "options": ["A"]}),
            json!({"images": two, "options": ["A", "B"], "recommended": "C"}),
            json!({"images": two, "options": ["A", "x".repeat(MAX_OPTION + 1)]}),
            json!({"images": vec![json!({"path": "now.png"}); MAX_IMAGES + 1]}),
        ] {
            let exec = f.exec();
            let at: (&str, &ContainerExec) = ("uran-agent", &*exec);
            let r = show(&f.store, &f.ctx.home, &f.ctx.cfg, &f.from(), at, &[], bad.clone());
            assert!(r.is_err(), "{bad}");
        }
        // 先問了別的才選、之後改選：記下最後選的；只說話不會清掉
        let pick = |c| f.store.artifacts_answered(&f.chat, Some((id, c))).unwrap();
        let answer = || f.store.artifact(id).unwrap().unwrap().answer;
        pick(Some("A：左"));
        pick(Some("B"));
        pick(None);
        assert_eq!(answer().as_deref(), Some("B"));
    }

    /// 訊息中的連結換成存下的那一版；存不了的留下原因，下一回合告訴 Agent 一次
    #[test]
    fn links_in_a_message_keep_a_copy() {
        let f = fix();
        f.put("export/index.html", b"<b>1</b>");
        f.put("a b.md", b"# x");
        f.put(".env", b"TOKEN=1");
        std::fs::create_dir_all(f.ws().join("dev")).unwrap();
        std::fs::write(f.ws().join("dev/x.html"), "other agent").unwrap();
        std::os::unix::fs::symlink("../dev/x.html", f.ws().join("main/far.html")).unwrap();
        let (links, mask) = (f.links(), Masker::new(&[SECRET.to_string()]));
        let to = |t: &str| links.resolve(t, &mask);
        let one = to("看 [匯出頁](artifact:export/index.html#b) 與 [x](https://x.example)。\n").unwrap();
        let id = f.list()[0]["id"].as_str().unwrap().to_string();
        assert_eq!(
            one,
            format!("看 [匯出頁](artifact:{id}@1#b) 與 [x](https://x.example)。\n")
        );
        assert_eq!(f.list()[0]["title"], "匯出頁");
        // 存好的是當時的內容
        f.put("export/index.html", b"<b>2</b>");
        assert_eq!(
            to("[v2](artifact:export/index.html)").unwrap(),
            format!("[v2](artifact:{id}@2)")
        );
        assert_eq!(
            (f.main(&id, 1), f.main(&id, 2)),
            (b"<b>1</b>".to_vec(), b"<b>2</b>".to_vec())
        );
        // 編號：最新版，或指定的版本；別段對話做的也可以
        assert_eq!(
            to(&format!("[n](artifact:{id})")).unwrap(),
            format!("[n](artifact:{id}@2)")
        );
        assert_eq!(to(&format!("[n](artifact:{id}@1)")), None, "already resolved");
        assert_eq!(to(&format!("[n](artifact:{id}@9)")).unwrap(), "[n](artifact:!missing)");
        assert!(
            to("[s](<artifact:a b.md>) [t](artifact:a%20b.md)")
                .unwrap()
                .matches("@1)")
                .count()
                == 2
        );
        assert_eq!(notes(&f.chat).matches("\n- ").count(), 1);
        // 範例不動
        for same in [
            "`[x](artifact:export/index.html)`",
            "```\n[x](artifact:export/index.html)\n```",
            "artifact:x.html",
        ] {
            assert_eq!(to(same), None, "{same}");
        }
        for (bad, why) in [
            ("gone.html", "missing"),
            ("../dev/x.html", "missing"),
            ("%2e%2e/dev/x.html", "missing"),
            ("/workspace/dev/x.html", "missing"),
            ("/etc/x.html", "missing"),
            ("far.html", "missing"),
            ("run.sh", "kind"),
            (".env", "kind"),
            ("a%00.html", "missing"),
            ("registered-secret-0123456789.html", "missing"),
        ] {
            assert_eq!(
                to(&format!("[x](artifact:{bad})")).unwrap(),
                format!("[x](artifact:!{why})"),
                "{bad}"
            );
        }
        let n = notes(&f.chat);
        assert!(n.contains("- gone.html: "), "{n}");
        assert_eq!(notes(&f.chat), "", "only once");
        // 打得開但少了檔案的也說
        f.put("export/thin.html", b"<link rel=stylesheet href=none.css>");
        assert!(to("[x](artifact:export/thin.html)").unwrap().ends_with("@1)"));
        let n = notes(&f.chat);
        assert!(
            n.contains("- export/thin.html: opens, but") && n.contains("none.css"),
            "{n}"
        );
        let many = "[x](artifact:export/index.html) ".repeat(MAX_LINKS + 1);
        assert_eq!(to(&many).unwrap().matches(&id).count(), MAX_LINKS);
        // 關掉之後 tool 不能用
        let mut off = f.ctx.cfg.clone();
        off.web.artifacts = false;
        assert!(site(&f.store, &f.ctx.home, &off, &f.from(), json!({"port": 80})).is_err());
    }

    /// 全部的清單含所有對話；Thread 做的附上主對話
    #[test]
    fn the_list_covers_every_chat() {
        let f = fix();
        f.show(json!({"path": "a.html"}), b"1").unwrap();
        let thread = chat::new_uuid().unwrap();
        f.store
            .thread_create(&thread, "main", "default", &f.chat, "提案", 0)
            .unwrap();
        chat::fake_turn_for_test("main", SESSION, &thread, "default");
        f.put("b.html", b"2");
        let exec = f.exec();
        let at: (&str, &ContainerExec) = ("uran-agent", &*exec);
        let b = show(
            &f.store,
            &f.ctx.home,
            &f.ctx.cfg,
            &f.from(),
            at,
            &[],
            json!({"path": "b.html"}),
        )
        .unwrap();
        let all = list(&f.ctx, &ArtifactQuery::default()).unwrap();
        assert_eq!(all["artifacts"].as_array().unwrap().len(), 2);
        let b = ChatId::parse(b["artifact"].as_str().unwrap()).unwrap();
        let q = ArtifactQuery {
            id: None,
            artifact: Some(b),
        };
        let one = list(&f.ctx, &q).unwrap()["artifacts"].take();
        assert_eq!(
            (one.as_array().unwrap().len(), &one[0]["main"], &one[0]["chat_title"]),
            (1, &json!(f.chat), &json!("提案"))
        );
    }
}

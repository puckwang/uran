//! 和設定跟著這台的主機同步 Agent 的記憶 (`docs/hosts.md`「記憶」)。這台 (manager) 主動：讀那一台的，三方合併
//! ([`crate::memory_merge`])，把這台改的寫過去；那一台改的等使用者收下才寫進這台。
//!
//! 走備份的連線 ([`super::backup::Pipe`])。寫入前兩邊都確認 Agent 沒有回合、內容還是剛才讀到的，並留下原本的檔案。

use std::collections::{BTreeMap, BTreeSet};
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uran_web_proto::Username;
use uran_web_proto::backup::{MemoryDecide, MemoryFile, MemoryHunk, MemoryView};

use super::backup::{Ask, Pipe, Tell};
use super::web::{self, Masker, OpResult};
use super::{Context, agent, daemon, improve, policy};
use crate::audit::Audit;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::hosts::MemoryMode;
use crate::lock::Lock;
use crate::memory;
use crate::memory_merge::{self, LESSONS, Merged, Part};
use crate::tasks::Store;
use crate::{sanitize, time};

/// `state/memory/<主機>/<Agent>.json`
const DIR: &str = "state/memory";
/// 寫入前的檔案：`backups/memory/<Agent>/<時間>/`
const OLD: &str = "backups/memory";
const KEEP_OLD: usize = 30;
/// 一個 Agent 同步的上限，與一次傳送的上限
const MAX_AGENT: usize = 4 * 1024 * 1024;
const MAX_BODY: u64 = 64 * 1024 * 1024;
/// 待辦一次最多列多少文字 (控制通道一行的上限為 1 MiB)
const MAX_VIEW: usize = 300 * 1024;
/// Claude Code 只載入記憶索引的前面這些 (WebUI 的 `lib/agentMemory.ts` 相同)
const INDEX_LINES: usize = 200;
const INDEX_BYTES: usize = 25 * 1024;

pub type Texts = BTreeMap<String, String>;

/// 使用者決定後加一：同步的 thread 不等下一次
static DECIDED: AtomicU64 = AtomicU64::new(0);

pub fn decided() -> u64 {
    DECIDED.load(Ordering::Relaxed)
}

/// 那一台送來的一個 Agent。`files` 為 `None`：和 `have` 相同
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sent {
    files: Option<Texts>,
    held: Vec<String>,
    /// 那一台在 Agent 頁刪除、現在也沒有的 ([`dropped`])
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    dropped: BTreeSet<String>,
}
pub type Theirs = BTreeMap<String, std::result::Result<Sent, String>>;

/// 要寫入的 (`None` 為刪除)
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Patch {
    agent: String,
    /// 寫入前的內容 ([`digest`])
    was: String,
    files: BTreeMap<String, Option<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Done,
    /// Agent 有回合在執行
    Busy,
    /// 剛才又改過
    Changed,
}

/// 和一台同步一個 Agent 的狀況
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Synced {
    /// 比較的基準
    base: Texts,
    /// 那一台最後的內容
    theirs: Texts,
    /// 兩邊任一邊不同步的檔案
    held: BTreeSet<String>,
    /// 不收的：檔案 → [`Merged::change`]
    refused: BTreeMap<String, String>,
    /// 已經收下，等 Agent 做完回合
    accepted: Option<Accepted>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Accepted {
    digest: String,
    theirs: BTreeSet<String>,
}

fn digest(t: &impl Serialize) -> String {
    crate::assets::sha256_hex(&serde_json::to_vec(t).unwrap_or_default())
}

// ---------------------------------------------------------------- 這台的記憶

struct Mine {
    files: Texts,
    held: BTreeSet<String>,
}

fn workspace(cfg: &Config) -> Result<PathBuf> {
    agent::workspace_path(cfg)
}

/// 可以同步的檔案與檢討。含已登記的秘密的不送
fn read(home: &Home, cfg: &Config, store: &Store, agent: &str, secrets: &[String]) -> Result<Mine> {
    let r = memory::read(home, &workspace(cfg)?, agent)?;
    if r.full {
        return Err(Error::new(format!(
            "{agent} has more than {} memory files; remove some",
            memory::MAX_FILES
        )));
    }
    let mut held: BTreeSet<String> = r.held.into_iter().filter(|n| memory_merge::synced(n)).collect();
    let mut files = Texts::new();
    let lessons: Vec<String> = store.lessons(Some(agent))?.into_iter().map(|l| l.lesson).collect();
    let lessons = (!lessons.is_empty()).then(|| (LESSONS.to_string(), lessons.join("\n").into_bytes()));
    for (n, d) in r.files.into_iter().chain(lessons) {
        if !memory_merge::synced(&n) {
            continue;
        }
        // 讀的時候已確認是 UTF-8
        let text = String::from_utf8_lossy(&d).into_owned();
        if sanitize::leaks_secret(&text, secrets) {
            held.insert(n);
        } else {
            files.insert(n, text);
        }
    }
    if size(&files) > MAX_AGENT {
        return Err(Error::new(format!("the memory of {agent} is larger than 4 MiB")));
    }
    Ok(Mine { files, held })
}

fn size(t: &Texts) -> usize {
    t.iter().map(|(n, t)| n.len() + t.len()).sum()
}

fn secrets(home: &Home, cfg: &Config) -> Result<Vec<String>> {
    let (found, bad) = daemon::known_secrets(home, cfg);
    match bad.first() {
        // 認不出秘密時不送
        Some((n, e)) => Err(Error::new(format!("secret {n} cannot be read: {}", e.0))),
        None => Ok(found),
    }
}

/// 寫入一個 Agent 的記憶。`from`：寫進稽核與檢討的原因
fn write(home: &Home, cfg: &Config, p: &Patch, from: &str, secrets: &[String]) -> Result<Outcome> {
    if !cfg.agents.contains_key(&p.agent) {
        return Err(Error::new(format!("agent {} does not exist", p.agent)));
    }
    if let Some((n, _)) = p
        .files
        .iter()
        .find(|(n, t)| !memory_merge::synced(n) || t.as_ref().is_some_and(|t| t.len() as u64 > memory::MAX_FILE))
    {
        return Err(Error::new(format!("{n:?} is not a memory file, or is too large")));
    }
    let store = Store::open(home)?;
    if store.agent_running(&p.agent)? {
        return Ok(Outcome::Busy);
    }
    let now = read(home, cfg, &store, &p.agent, secrets)?;
    if digest(&now.files) != p.was || p.files.keys().any(|n| now.held.contains(n)) {
        return Ok(Outcome::Changed);
    }
    let files: BTreeMap<&str, Option<String>> = p
        .files
        .iter()
        .map(|(n, t)| (n.as_str(), t.as_ref().map(|t| crate::assets::sha256_hex(t.as_bytes()))))
        .collect();
    Audit::open_host(&home.root)
        .and_then(|a| {
            a.try_record(
                "memory_sync",
                json!({"agent": p.agent, "from": from, "files": files, "loosening": true}),
            )
        })
        .map_err(|_| Error::new("the audit log cannot be written, so the change was refused"))?;
    keep_old(home, &p.agent, &now.files, p)?;
    let ws = workspace(cfg)?;
    for (n, t) in &p.files {
        if n == LESSONS {
            let want: Vec<String> = t.iter().flat_map(|t| t.split('\n')).map(str::to_string).collect();
            improve::sync_lessons(&store, home, &p.agent, &want, from)?;
        } else {
            memory::write(home, &ws, &p.agent, n, t.as_deref().map(str::as_bytes))?;
        }
    }
    Ok(Outcome::Done)
}

/// 留下要改的檔案原本的內容，最多 [`KEEP_OLD`] 份
fn keep_old(home: &Home, agent: &str, now: &Texts, p: &Patch) -> Result<()> {
    let old: Vec<_> = p
        .files
        .keys()
        .filter_map(|n| now.get(n).map(|t| (n.as_str(), t.as_str())))
        .collect();
    keep(home, agent, &old)
}

/// 同 [`keep_old`]：檔案的名稱 (檢討為 [`LESSONS`]) 與內容
pub(super) fn keep<T: AsRef<[u8]>>(home: &Home, agent: &str, old: &[(&str, T)]) -> Result<()> {
    if old.is_empty() {
        return Ok(());
    }
    let dir = home::create_dirs_nofollow(&home.root, &Path::new(OLD).join(agent))?;
    let at = time::rfc3339(time::now_ms()).replace(':', "");
    // 同一秒內的第二次
    let name = (0..100)
        .map(|i| if i == 0 { at.clone() } else { format!("{at}-{i:02}") })
        .find(|n| std::fs::symlink_metadata(dir.join(n)).is_err())
        .ok_or_else(|| Error::new(format!("{}: too many versions", dir.display())))?;
    for (n, t) in old {
        let rel = if *n == LESSONS { "lessons.md" } else { n };
        let rel = Path::new(&name).join(rel);
        let to = home::create_dirs_nofollow(&dir, rel.parent().unwrap_or(Path::new("")))?;
        home::write_atomic(&to.join(rel.file_name().unwrap_or_default()), t.as_ref())?;
    }
    let mut all: Vec<_> = std::fs::read_dir(&dir)
        .map_err(|e| Error::io(dir.display(), e))?
        .flatten()
        .map(|e| e.file_name())
        .collect();
    all.sort();
    for n in all.iter().take(all.len().saturating_sub(KEEP_OLD)) {
        let _ = std::fs::remove_dir_all(dir.join(n));
    }
    Ok(())
}

/// [`dropped`] 的位置：和各台的狀況並列，主機的名稱不會有 `@`
const PAGE: &str = "@page";

/// 你在這台的 Agent 頁刪除、現在也沒有的檔案：全部刪光時也是刪除，不當成遺失 ([`lost`])
fn dropped(home: &Home, agent: &str, here: &Texts) -> BTreeSet<String> {
    let mut all: BTreeSet<String> = load(home, PAGE, agent);
    all.retain(|n| !here.contains_key(n));
    all
}

/// 你在 Agent 頁修改或刪除 (`None`)。`check` 看現在的檔案，決定要寫入什麼；寫入前留下原本的內容，之後立即同步。
/// Agent 有回合在執行時拒絕：它寫得到那個資料夾，會互相覆蓋，也可能在寫入的途中換掉目錄
pub(super) fn edit(
    home: &Home,
    cfg: &Config,
    agent: &str,
    check: impl FnOnce() -> std::result::Result<BTreeMap<String, Option<String>>, String>,
) -> std::result::Result<(), String> {
    let _lock = lock(home).map_err(|e| e.0)?;
    let busy = Store::open(home).and_then(|s| s.agent_running(agent));
    if busy.map_err(web::internal)? {
        return Err("the agent is working; change its memory after the turn ends".into());
    }
    let files = check()?;
    let old: Vec<(&str, String)> = files
        .keys()
        .filter_map(|n| Some((n.as_str(), memory::note(home, agent, n)?.text?)))
        .collect();
    let run = || -> Result<()> {
        let old: Vec<_> = old.iter().map(|(n, t)| (*n, t.as_str())).collect();
        keep(home, agent, &old)?;
        if files.values().any(Option::is_none) {
            // 先記下再刪除：中斷時頂多多記，檔案還在的不算
            clear_gone(home, PAGE, cfg);
            let mut all: BTreeSet<String> = load(home, PAGE, agent);
            all.retain(|n| memory::note(home, agent, n).is_none());
            all.extend(files.iter().filter(|(_, t)| t.is_none()).map(|(n, _)| n.clone()));
            save(home, PAGE, agent, &all)?;
        }
        let ws = workspace(cfg)?;
        for (n, t) in &files {
            memory::write(home, &ws, agent, n, t.as_deref().map(str::as_bytes))?;
        }
        Ok(())
    };
    run().map_err(web::internal)?;
    DECIDED.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

// ---------------------------------------------------------------- 被連的一方

/// 送出各 Agent 的記憶
pub(super) fn tell<R: Read, W: Write>(p: &mut Pipe<R, W>, home: &Home, have: &BTreeMap<String, String>) -> Result<()> {
    let cfg = Config::load_readonly(home)?;
    let secrets = secrets(home, &cfg)?;
    let store = Store::open(home)?;
    let mut out = Theirs::new();
    let mut total = 0;
    for a in cfg.agents.keys() {
        let one = read(home, &cfg, &store, a, &secrets).map(|m| {
            let same = have.get(a) == Some(&digest(&m.files));
            total += if same { 0 } else { size(&m.files) };
            Sent {
                dropped: dropped(home, a, &m.files),
                files: (!same).then_some(m.files),
                held: m.held.into_iter().collect(),
            }
        });
        // 一次送不完的，下一次再送
        if total > MAX_BODY as usize / 4 && !out.is_empty() {
            break;
        }
        out.insert(a.clone(), one.map_err(|e| e.0));
    }
    let body = serde_json::to_vec(&out).map_err(|e| Error::new(e.to_string()))?;
    p.send_with(&Tell::Memory { len: body.len() as u64 }, &body)
}

/// 寫入送來的
pub(super) fn remember<R: Read, W: Write>(p: &mut Pipe<R, W>, home: &Home, len: u64) -> Result<()> {
    let body = p.body(len, MAX_BODY)?;
    let patch: Patch =
        serde_json::from_slice(&body).map_err(|_| Error::new("the other side did not answer like uran"))?;
    let cfg = Config::load_readonly(home)?;
    let done = write(home, &cfg, &patch, "the computer it follows", &secrets(home, &cfg)?);
    p.send(&match done {
        Ok(o) => Tell::Remembered(o),
        Err(e) => Tell::Error(e.0),
    })
}

// ---------------------------------------------------------------- 主動的一方

fn lock(home: &Home) -> Result<Lock> {
    home::create_dirs_nofollow(&home.root, Path::new(DIR))?;
    Lock::wait_at(
        &home.path(DIR).join("lock"),
        "memory is being synced; try again in a moment",
        10,
    )
}

fn load<T: Default + DeserializeOwned>(home: &Home, host: &str, agent: &str) -> T {
    let rel = Path::new(DIR).join(host).join(format!("{agent}.json"));
    // 讀不出來時當成第一次同步：兩邊都留，不同的由使用者選
    home::read_under(&home.root, &rel, MAX_BODY)
        .ok()
        .flatten()
        .and_then(|d| serde_json::from_slice(&d).ok())
        .unwrap_or_default()
}

fn save(home: &Home, host: &str, agent: &str, s: &impl Serialize) -> Result<()> {
    let dir = home::create_dirs_nofollow(&home.root, &Path::new(DIR).join(host))?;
    let data = serde_json::to_vec(s).map_err(|e| Error::new(e.to_string()))?;
    home::write_atomic(&dir.join(format!("{agent}.json")), &data)
}

/// 忘記同步到哪裡 (`None` 為全部的主機)：還原備份、移除主機之後。下次當成第一次，不會刪除任何一邊的
pub fn forget(home: &Home, host: Option<&str>) -> Result<()> {
    if home::create_dirs_nofollow(&home.root, Path::new("state")).is_err() || !home.path(DIR).exists() {
        return Ok(());
    }
    let _lock = lock(home)?;
    let dirs: Vec<PathBuf> = match host {
        Some(h) => vec![home.path(DIR).join(h)],
        None => std::fs::read_dir(home.path(DIR))
            .map_err(|e| Error::io(DIR, e))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()))
            .collect(),
    };
    for d in dirs {
        match std::fs::remove_dir_all(&d) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(Error::io(d.display(), e)),
            _ => {}
        }
    }
    Ok(())
}

/// 那一台送來的內容能不能用
fn check(t: &Texts) -> Result<()> {
    if t.len() > memory::MAX_FILES + 3 || size(t) > MAX_AGENT {
        return Err(Error::new("the other side sent too much"));
    }
    match t
        .iter()
        .find(|(n, t)| !memory_merge::synced(n) || t.len() as u64 > memory::MAX_FILE)
    {
        Some((n, _)) => Err(Error::new(format!(
            "the other side sent {n:?}, which is not a memory file"
        ))),
        None => Ok(()),
    }
}

/// 一次少了全部的檔案 (重灌、整個清空)，不是一個一個刪除的
fn lost(before: &Texts, now: &Texts) -> bool {
    let count = |t: &Texts| t.keys().filter(|n| *n != LESSONS).count();
    count(before) > 1 && count(now) == 0
}

/// 每個檔案合併的結果
fn merged(s: &Synced, here: &Texts, held: &BTreeSet<String>) -> BTreeMap<String, Merged> {
    let names: BTreeSet<&String> = here.keys().chain(s.theirs.keys()).chain(s.base.keys()).collect();
    names
        .into_iter()
        .filter(|n| !held.contains(*n) && !s.held.contains(*n))
        .map(|n| {
            let m = memory_merge::merge(
                n,
                s.base.get(n).map(String::as_str),
                here.get(n).map(String::as_str),
                s.theirs.get(n).map(String::as_str),
            );
            (n.clone(), m)
        })
        .collect()
}

/// 要使用者決定的，與它們的 digest
fn open(s: &Synced, all: &BTreeMap<String, Merged>) -> Option<(BTreeMap<String, Merged>, String)> {
    let list: BTreeMap<String, Merged> = all
        .iter()
        .filter(|(n, m)| !m.settled() && s.refused.get(*n) != Some(&m.change()))
        .map(|(n, m)| (n.clone(), m.clone()))
        .collect();
    let seen: Vec<_> = list
        .iter()
        .map(|(n, m)| (n, m.accepted(false), m.accepted(true), m.change()))
        .collect();
    let d = digest(&seen);
    (!list.is_empty()).then_some((list, d))
}

fn put(t: &mut Texts, name: &str, text: Option<String>) {
    match text {
        Some(x) => drop(t.insert(name.into(), x)),
        None => drop(t.remove(name)),
    }
}

/// 和 `host` 同步 `agent` 時都用到的
#[derive(Clone, Copy)]
struct With<'a> {
    home: &'a Home,
    cfg: &'a Config,
    secrets: &'a [String],
    host: &'a str,
    agent: &'a str,
}

/// 收下 `list`：寫進這台，並讓那一台下次換成收下的內容
fn take(
    w: With,
    s: &mut Synced,
    here: &Texts,
    list: &BTreeMap<String, Merged>,
    theirs: &BTreeSet<String>,
) -> Result<Outcome> {
    let mut p = Patch {
        agent: w.agent.into(),
        was: digest(here),
        files: BTreeMap::new(),
    };
    for (n, m) in list {
        let new = m.accepted(theirs.contains(n));
        if new.as_ref() != here.get(n) {
            p.files.insert(n.clone(), new);
        }
    }
    if !p.files.is_empty() {
        let done = write(w.home, w.cfg, &p, w.host, w.secrets)?;
        if done != Outcome::Done {
            return Ok(done);
        }
    }
    for n in list.keys() {
        put(&mut s.base, n, s.theirs.get(n).cloned());
        s.refused.remove(n);
    }
    s.accepted = None;
    Ok(Outcome::Done)
}

/// 同步一次。回傳沒有同步的檔案 (`<Agent>/<檔案>`)
pub fn sync<R: Read, W: Write>(home: &Home, host: &str, mode: MemoryMode, p: &mut Pipe<R, W>) -> Result<Vec<String>> {
    let _lock = lock(home)?;
    let cfg = Config::load_readonly(home)?;
    let secrets = secrets(home, &cfg)?;
    let store = Store::open(home)?;
    clear_gone(home, host, &cfg);
    let mut states: BTreeMap<&str, Synced> = cfg.agents.keys().map(|a| (a.as_str(), load(home, host, a))).collect();
    let have = states.iter().map(|(a, s)| (a.to_string(), digest(&s.theirs))).collect();
    p.send(&Ask::Memory { have })?;
    let len = match p.told()? {
        Tell::Memory { len } => len,
        _ => return Err(Error::new("the other side did not answer like uran")),
    };
    let mut got: Theirs = serde_json::from_slice(&p.body(len, MAX_BODY)?)
        .map_err(|_| Error::new("the other side did not answer like uran"))?;
    let (mut held, mut failed) = (Vec::new(), None);
    for (a, s) in &mut states {
        // 那一台還沒有這個 Agent (設定正在送過去)，或這次沒送
        let Some(sent) = got.remove(*a) else { continue };
        let before = s.clone();
        let w = With {
            home,
            cfg: &cfg,
            secrets: &secrets,
            host,
            agent: a,
        };
        let one = sent
            .map_err(|e| Error::new(sanitize::terminal_safe(&e)))
            .and_then(|sent| one(w, &store, mode, s, sent, p));
        if *s != before {
            save(home, host, a, s)?;
        }
        match one {
            Ok(()) => held.extend(s.held.iter().map(|n| format!("{a}/{n}"))),
            Err(e) if e.0 == super::backup::LOST => return Err(e),
            Err(e) => failed = Some(Error::new(format!("{a}: {}", e.0))),
        }
    }
    failed.map_or(Ok(held), Err)
}

/// 已經刪除的 Agent：之後同名的當成新的
fn clear_gone(home: &Home, host: &str, cfg: &Config) {
    let Ok(dir) = std::fs::read_dir(home.path(DIR).join(host)) else {
        return;
    };
    for e in dir.flatten() {
        let name = e.file_name();
        let agent = name.to_str().and_then(|n| n.strip_suffix(".json"));
        if agent.is_some_and(|a| !cfg.agents.contains_key(a)) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

fn one<R: Read, W: Write>(
    w: With,
    store: &Store,
    mode: MemoryMode,
    s: &mut Synced,
    sent: Sent,
    p: &mut Pipe<R, W>,
) -> Result<()> {
    let mut gone = false;
    if let Some(t) = sent.files {
        check(&t)?;
        gone = lost(&s.theirs, &t);
        s.theirs = t;
    }
    let mine = read(w.home, w.cfg, store, w.agent, w.secrets)?;
    let there = sent.held.into_iter().filter(|n| memory_merge::synced(n));
    s.held = there.chain(mine.held).collect();
    let here = mine.files;
    // 當成第一次同步：另一邊的留著
    if gone || lost(&s.base, &here) {
        let mut meant = dropped(w.home, w.agent, &here);
        meant.extend(sent.dropped.into_iter().filter(|n| !s.theirs.contains_key(n)));
        s.base.retain(|n, _| n == LESSONS || meant.contains(n));
    }
    let all = merged(s, &here, &s.held);

    // 這台改的寫過去
    let patch = Patch {
        agent: w.agent.into(),
        was: digest(&s.theirs),
        files: all
            .iter()
            .map(|(n, m)| (n, m.there()))
            .filter(|(n, t)| t.as_ref() != s.theirs.get(*n))
            .map(|(n, t)| (n.clone(), t))
            .collect(),
    };
    let sent = if patch.files.is_empty() {
        true
    } else {
        let body = serde_json::to_vec(&patch).map_err(|e| Error::new(e.to_string()))?;
        p.send_with(&Ask::Remember { len: body.len() as u64 }, &body)?;
        match p.told()? {
            Tell::Remembered(o) => o == Outcome::Done,
            _ => return Err(Error::new("the other side did not answer like uran")),
        }
    };
    for (n, m) in &all {
        if sent || !patch.files.contains_key(n) {
            put(&mut s.base, n, m.base());
            put(&mut s.theirs, n, m.there());
        }
    }
    s.refused
        .retain(|n, d| all.get(n).is_some_and(|m| !m.settled() && m.change() == *d));

    // 那一台改的
    let Some((list, d)) = open(s, &all) else {
        s.accepted = None;
        return Ok(());
    };
    if let Some(a) = s.accepted.clone() {
        if a.digest == d {
            take(w, s, &here, &list, &a.theirs)?;
            return Ok(());
        }
        // 之後又改過：重新問
        s.accepted = None;
    }
    if mode == MemoryMode::Auto {
        let easy: BTreeMap<_, _> = list.into_iter().filter(|(n, m)| n != LESSONS && !m.clashes()).collect();
        if !easy.is_empty() {
            take(w, s, &here, &easy, &BTreeSet::new())?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- 決定

/// 一台、一個 Agent 等決定的
struct Open {
    host: String,
    agent: String,
    state: Synced,
    here: Texts,
    list: BTreeMap<String, Merged>,
    digest: String,
}

impl Open {
    fn waiting(&self) -> bool {
        self.state.accepted.as_ref().is_some_and(|a| a.digest == self.digest)
    }
}

fn opened(home: &Home, cfg: &Config, secrets: &[String], host: &str, agent: &str) -> Result<Option<Open>> {
    let off = cfg.hosts.get(host).is_none_or(|h| h.memory == MemoryMode::Off);
    if off || !cfg.agents.contains_key(agent) {
        return Ok(None);
    }
    let state: Synced = load(home, host, agent);
    if state == Synced::default() {
        return Ok(None);
    }
    let mine = read(home, cfg, &Store::open(home)?, agent, secrets)?;
    let all = merged(&state, &mine.files, &mine.held);
    Ok(open(&state, &all).map(|(list, digest)| Open {
        host: host.into(),
        agent: agent.into(),
        state,
        here: mine.files,
        list,
        digest,
    }))
}

fn all_open(home: &Home, cfg: &Config, secrets: &[String]) -> Result<Vec<Open>> {
    let mut out = Vec::new();
    for h in cfg.hosts.keys() {
        for a in cfg.agents.keys() {
            out.extend(opened(home, cfg, secrets, h, a)?);
        }
    }
    Ok(out)
}

/// 收下或不收。`digest`：使用者看到的那一份
fn settle(
    home: &Home,
    cfg: &Config,
    host: &str,
    agent: &str,
    digest: &str,
    accept: bool,
    theirs: &BTreeSet<String>,
) -> Result<Outcome> {
    let _lock = lock(home)?;
    let secrets = secrets(home, cfg)?;
    let Some(mut o) = opened(home, cfg, &secrets, host, agent)?.filter(|o| o.digest == digest) else {
        return Err(Error::new("it changed since you opened it; look at it again"));
    };
    let done = if accept {
        let w = With {
            home,
            cfg,
            secrets: &secrets,
            host,
            agent,
        };
        let done = take(w, &mut o.state, &o.here, &o.list, theirs)?;
        if done != Outcome::Done {
            o.state.accepted = Some(Accepted {
                digest: o.digest,
                theirs: theirs.clone(),
            });
        }
        done
    } else {
        o.state.accepted = None;
        o.state
            .refused
            .extend(o.list.iter().map(|(n, m)| (n.clone(), m.change())));
        Outcome::Done
    };
    save(home, host, agent, &o.state)?;
    DECIDED.fetch_add(1, Ordering::Relaxed);
    Ok(done)
}

/// 標題列的行號與內容
pub(super) fn hunks(m: &Merged) -> Vec<(usize, &[String], &[String], bool)> {
    let mut out = Vec::new();
    let mut line = 1;
    for p in &m.0 {
        match p {
            Part::Same(l) => line += l.len(),
            Part::Fresh { old, new } => {
                out.push((line, old.as_slice(), new.as_slice(), false));
                line += old.len();
            }
            Part::Clash { here, there, .. } => {
                out.push((line, here.as_slice(), there.as_slice(), true));
                line += here.len();
            }
        }
    }
    out
}

fn file_view(
    n: &str,
    m: &Merged,
    here: &Texts,
    left: &mut usize,
    cut: &mut bool,
    text: &dyn Fn(&str) -> String,
) -> MemoryFile {
    let after = m.accepted(true);
    let mut lines = |l: &[String]| -> Vec<String> {
        let mut out = Vec::new();
        for l in l {
            let t = text(l);
            // 一行最多佔三倍 (JSON 的跳脫)
            if t.len() + 8 > *left {
                *cut = true;
                break;
            }
            *left -= t.len() + 8;
            out.push(t);
        }
        out
    };
    let list = hunks(m)
        .into_iter()
        .map(|(line, old, new, clash)| MemoryHunk {
            line: line as u32,
            old: lines(old),
            new: lines(new),
            clash,
        })
        .collect();
    let hidden = hunks(m)
        .iter()
        .flat_map(|h| h.2)
        .flat_map(|l| l.chars())
        .filter(|c| sanitize::is_unsafe(*c))
        .count();
    MemoryFile {
        name: text(n),
        kind: match (here.contains_key(n), &after) {
            (false, _) => "add",
            (true, None) => "delete",
            _ => "edit",
        }
        .into(),
        hunks: list,
        hidden: hidden as u32,
        long: n == "memory/MEMORY.md"
            && after.is_some_and(|t| t.len() > INDEX_BYTES || t.lines().count() > INDEX_LINES),
    }
}

pub(super) fn views(ctx: &Context, mask: &Masker) -> OpResult {
    let cfg = Config::load_readonly(&ctx.home).map_err(web::internal)?;
    if cfg.hosts.is_empty() {
        return web::to_value(Vec::<MemoryView>::new());
    }
    let secrets = secrets(&ctx.home, &cfg).map_err(web::internal)?;
    let mut left = MAX_VIEW;
    let out: Vec<MemoryView> = all_open(&ctx.home, &cfg, &secrets)
        .map_err(web::internal)?
        .into_iter()
        .map(|o| {
            let mut cut = false;
            let files = o
                .list
                .iter()
                .map(|(n, m)| file_view(n, m, &o.here, &mut left, &mut cut, &|s| mask.stored(s)))
                .collect();
            MemoryView {
                waiting: o.waiting(),
                from: o.host,
                agent: o.agent,
                digest: o.digest,
                files,
                cut,
            }
        })
        .collect();
    web::to_value(out)
}

pub(super) fn decide(ctx: &Context, actor: &Username, a: &MemoryDecide) -> OpResult {
    let cfg = Config::load_readonly(&ctx.home).map_err(web::internal)?;
    let theirs: BTreeSet<String> = a.theirs.iter().cloned().collect();
    web::audit_first(
        ctx,
        "memory_decide",
        Some(actor),
        json!({"host": a.from.as_str(), "agent": a.agent.as_str(), "accept": a.accept, "sha256": a.digest,
               "theirs": theirs, "loosening": a.accept}),
    )?;
    let done = settle(
        &ctx.home,
        &cfg,
        a.from.as_str(),
        a.agent.as_str(),
        &a.digest,
        a.accept,
        &theirs,
    )
    .map_err(|e| sanitize::terminal_safe(&e.0))?;
    Ok(json!({"waiting": done != Outcome::Done}))
}

// ---------------------------------------------------------------- `uran host memory`

pub struct Cli {
    pub name: Option<String>,
    pub agent: Option<String>,
    pub accept: bool,
    pub theirs: Vec<String>,
    pub refuse: bool,
    pub yes: bool,
}

pub fn run(ctx: &Context, c: &Cli) -> Result<()> {
    let cfg = Config::load_readonly(&ctx.home)?;
    let secrets = secrets(&ctx.home, &cfg)?;
    if let Some(n) = c.name.as_ref().filter(|n| !cfg.hosts.contains_key(*n)) {
        return Err(Error::new(format!("no host {n} (uran host list)")));
    }
    let list: Vec<Open> = all_open(&ctx.home, &cfg, &secrets)?
        .into_iter()
        .filter(|o| c.name.as_ref().is_none_or(|n| *n == o.host) && c.agent.as_ref().is_none_or(|a| *a == o.agent))
        .collect();
    if c.name.is_none() {
        for (n, h) in &cfg.hosts {
            println!("{n}: {}", h.memory.as_str());
        }
    }
    if list.is_empty() {
        println!("no memory from other computers waits for you");
        return if c.accept || c.refuse {
            Err(Error::new("nothing to decide"))
        } else {
            Ok(())
        };
    }
    if c.agent.is_none() {
        for o in &list {
            let names: Vec<String> = o.list.keys().map(|n| sanitize::terminal_safe(n)).collect();
            let waiting = if o.waiting() {
                " (accepted; written when the agent is idle)"
            } else {
                ""
            };
            println!("{} {}: {}{waiting}", o.host, o.agent, names.join(", "));
        }
        println!("see one with: uran host memory <host> <agent>");
        return Ok(());
    }
    let mask = Masker::new(&secrets);
    for o in &list {
        for (n, m) in &o.list {
            println!("== {}", sanitize::terminal_safe(n));
            for (line, old, new, clash) in hunks(m) {
                println!(
                    "@@ line {line}{}",
                    if clash { " (changed on both computers)" } else { "" }
                );
                for (mark, l) in old.iter().map(|l| ('-', l)).chain(new.iter().map(|l| ('+', l))) {
                    println!("{mark} {}", sanitize::terminal_safe(&mask.stored(l)));
                }
            }
        }
    }
    if !c.accept && !c.refuse {
        println!(
            "decide with --accept or --refuse; for files changed on both, add --theirs <file> to use that computer's"
        );
        return Ok(());
    }
    let theirs: BTreeSet<String> = c.theirs.iter().cloned().collect();
    for o in &list {
        if let Some(f) = theirs.iter().find(|f| !o.list.contains_key(*f)) {
            return Err(Error::new(format!("{f:?} is not in the list above")));
        }
        if c.accept && !c.yes && !confirm(&format!("write this into the memory of {}?", o.agent))? {
            return Err(Error::new("nothing changed"));
        }
        let done = settle(&ctx.home, &cfg, &o.host, &o.agent, &o.digest, c.accept, &theirs)?;
        policy::audit(
            ctx,
            json!({"key": format!("hosts.{}.memory", o.host), "op": if c.accept { "accept" } else { "refuse" },
                   "agent": o.agent, "sha256": o.digest, "loosening": c.accept}),
        );
        println!(
            "{}",
            match (c.accept, done) {
                (false, _) => "not taken; the other computer keeps its own",
                (true, Outcome::Done) => "taken; other computers get it within 2 minutes",
                (true, _) => "taken; it is written when the agent finishes its turn",
            }
        );
    }
    Ok(())
}

fn confirm(question: &str) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        return Err(Error::new("not a terminal; add --yes to confirm"));
    }
    eprint!("{question} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| Error::io("stdin", e))?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes"))
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;

    use super::*;

    struct Side {
        _tmp: tempfile::TempDir,
        home: Home,
        cfg: Config,
    }

    impl Side {
        fn new(change: impl FnOnce(&mut Config)) -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().canonicalize().unwrap();
            let home = Home::open_at(&root.join("u")).unwrap();
            std::fs::create_dir_all(root.join("ws")).unwrap();
            let mut cfg = Config::load(&home).unwrap();
            cfg.workspace = Some(root.join("ws").to_string_lossy().into_owned());
            cfg.agents.entry("main".into()).or_default();
            change(&mut cfg);
            cfg.save(&home).unwrap();
            drop(Store::open(&home).unwrap());
            Self { _tmp: tmp, home, cfg }
        }

        fn put(&self, name: &str, text: &str) {
            memory::write(
                &self.home,
                &workspace(&self.cfg).unwrap(),
                "main",
                name,
                (text != "-").then_some(text.as_bytes()),
            )
            .unwrap();
        }

        fn has(&self, name: &str) -> String {
            let m = read(&self.home, &self.cfg, &Store::open(&self.home).unwrap(), "main", &[]).unwrap();
            m.files.get(name).cloned().unwrap_or("-".into())
        }

        fn chat(&self, state: &str) {
            let db = rusqlite::Connection::open(self.home.path("state/tasks.db")).unwrap();
            db.execute("DELETE FROM chats", []).unwrap();
            db.execute(
                "INSERT INTO chats (id, agent, environment, title, origin, state, created_ms, updated_ms) VALUES ('c', 'main', 'default', 't', 'chat', ?1, 1, 1)",
                [state],
            )
            .unwrap();
        }
    }

    struct Pair {
        here: Side,
        there: Side,
        mode: MemoryMode,
    }

    const HOST: &str = "vm";

    impl Pair {
        fn new() -> Self {
            Self {
                here: Side::new(|c| {
                    let host = crate::hosts::Host {
                        destination: "a@b:22".into(),
                        host_key: crate::ssh::tests::HOST.into(),
                        directs: vec![],
                        memory: MemoryMode::Ask,
                        servers: Vec::new(),
                        egress: None,
                    };
                    c.hosts.insert(HOST.into(), host);
                }),
                there: Side::new(|_| {}),
                mode: MemoryMode::Ask,
            }
        }

        fn sync(&self) -> Result<Vec<String>> {
            let (a, b) = UnixStream::pair().unwrap();
            std::thread::scope(|s| {
                let there = &self.there.home;
                s.spawn(move || {
                    let mut p = Pipe::new(b.try_clone().unwrap(), b);
                    while let Ok(Some(ask)) = p.line() {
                        match ask {
                            Ask::Memory { have } => tell(&mut p, there, &have).unwrap(),
                            Ask::Remember { len } => remember(&mut p, there, len).unwrap(),
                            _ => unreachable!(),
                        }
                    }
                });
                sync(
                    &self.here.home,
                    HOST,
                    self.mode,
                    &mut Pipe::new(a.try_clone().unwrap(), a),
                )
            })
        }

        fn open(&self) -> Option<Open> {
            opened(&self.here.home, &self.here.cfg, &[], HOST, "main").unwrap()
        }

        fn decide(&self, accept: bool, theirs: &[&str]) -> Outcome {
            let d = self.open().unwrap().digest;
            let theirs = theirs.iter().map(|s| s.to_string()).collect();
            settle(&self.here.home, &self.here.cfg, HOST, "main", &d, accept, &theirs).unwrap()
        }

        fn both(&self, name: &str) -> (String, String) {
            (self.here.has(name), self.there.has(name))
        }
    }

    const A: &str = "memory/a.md";

    #[test]
    fn mine_go_there_and_theirs_wait_for_me() {
        let p = Pair::new();
        p.here.put(A, "mine\n");
        p.there.put("memory/b.md", "theirs\n");
        p.there.put("CLAUDE.local.md", "port 1234\n");
        p.sync().unwrap();
        assert_eq!(p.both(A), ("mine\n".into(), "mine\n".into()));
        assert_eq!(p.both("memory/b.md"), ("-".into(), "theirs\n".into()));
        let o = p.open().unwrap();
        assert_eq!(
            o.list.keys().collect::<Vec<_>>(),
            ["memory/b.md"],
            "the local file stays there"
        );
        // 沒決定時再同步也不變
        p.sync().unwrap();
        assert_eq!(p.open().unwrap().digest, o.digest);

        assert_eq!(p.decide(true, &[]), Outcome::Done);
        assert_eq!(p.here.has("memory/b.md"), "theirs\n");
        assert!(p.open().is_none());
        // 刪除也一樣：這台刪的過去，那台刪的要問
        p.here.put(A, "-");
        p.there.put("memory/b.md", "-");
        p.sync().unwrap();
        assert_eq!(p.there.has(A), "-");
        assert_eq!(p.here.has("memory/b.md"), "theirs\n");
        p.decide(true, &[]);
        assert_eq!(p.here.has("memory/b.md"), "-");
        // 原本的內容留著
        let old: Vec<_> = std::fs::read_dir(p.here.home.path("backups/memory/main"))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(old.len(), 1);
        assert_eq!(
            std::fs::read_to_string(old[0].path().join("memory/b.md")).unwrap(),
            "theirs\n"
        );
    }

    #[test]
    fn refused_ones_come_back_only_when_they_change() {
        let p = Pair::new();
        p.there.put(A, "one\n");
        p.sync().unwrap();
        p.decide(false, &[]);
        p.sync().unwrap();
        assert!(p.open().is_none());
        assert_eq!(p.both(A), ("-".into(), "one\n".into()), "it keeps its own");
        // 這台改別的檔案不會再問；那一台再改才問
        p.here.put("memory/z.md", "z");
        p.sync().unwrap();
        assert!(p.open().is_none());
        p.there.put(A, "one\ntwo\n");
        p.sync().unwrap();
        assert!(p.open().is_some());
    }

    #[test]
    fn the_same_place_takes_the_one_i_choose() {
        for (theirs, want) in [(&[][..], "a\nhere\nc\n"), (&["CLAUDE.md"][..], "a\nthere\nc\n")] {
            let p = Pair::new();
            p.here.put("CLAUDE.md", "a\nb\nc\n");
            p.sync().unwrap();
            p.here.put("CLAUDE.md", "a\nhere\nc\n");
            p.there.put("CLAUDE.md", "a\nthere\nc\n");
            p.sync().unwrap();
            assert_eq!(p.both("CLAUDE.md"), ("a\nhere\nc\n".into(), "a\nthere\nc\n".into()));
            let o = p.open().unwrap();
            let h = hunks(&o.list["CLAUDE.md"]);
            assert_eq!((h.len(), h[0].0, h[0].3), (1, 2, true));
            p.decide(true, theirs);
            p.sync().unwrap();
            assert_eq!(p.both("CLAUDE.md"), (want.into(), want.into()));
            assert!(p.open().is_none());
        }
    }

    /// 在任一台的 Agent 頁全部刪除：不當成遺失，另一台的也刪除，不會再回來。不是你刪的 (重灌) 才補回
    #[test]
    fn what_i_delete_on_the_page_stays_deleted() {
        const B: &str = "memory/b.md";
        for (on_here, by_me) in [(true, true), (true, false), (false, true), (false, false)] {
            let p = Pair::new();
            p.here.put(A, "a");
            p.here.put(B, "b");
            p.sync().unwrap();
            let side = if on_here { &p.here } else { &p.there };
            // 沒有連上時一次刪光
            for n in [A, B] {
                if by_me {
                    edit(&side.home, &side.cfg, "main", || Ok([(n.to_string(), None)].into())).unwrap();
                } else {
                    side.put(n, "-");
                }
            }
            p.sync().unwrap();
            if !on_here && by_me {
                // 其他主機的刪除要在 manager 收下
                assert_eq!(p.both(A), ("a".into(), "-".into()));
                assert_eq!(p.decide(true, &[]), Outcome::Done);
                p.sync().unwrap();
            }
            let want = match (on_here, by_me) {
                (_, true) => ("-", "-"),
                (true, false) => ("-", "a"),
                (false, false) => ("a", "a"),
            };
            assert_eq!(p.both(A), (want.0.into(), want.1.into()), "{on_here} {by_me}");
            assert_eq!(p.open().is_some(), on_here && !by_me);
            p.sync().unwrap();
            assert_eq!(p.both(B).0, if want.0 == "a" { "b" } else { "-" });
            // 之後又寫了同名的：不再算是刪除的
            p.here.put(A, "new");
            assert!(!dropped(&p.here.home, "main", &[(A.into(), String::new())].into()).contains(A));
        }
    }

    #[test]
    fn nothing_is_written_during_a_turn() {
        let p = Pair::new();
        p.here.put(A, "v1");
        p.there.chat("running");
        p.sync().unwrap();
        assert_eq!(p.there.has(A), "-");
        p.there.chat("idle");
        p.sync().unwrap();
        assert_eq!(p.there.has(A), "v1");

        p.there.put(A, "v2");
        p.sync().unwrap();
        p.here.chat("waiting");
        assert_eq!(p.decide(true, &[]), Outcome::Busy);
        assert!(p.open().unwrap().waiting());
        p.sync().unwrap();
        assert_eq!(p.here.has(A), "v1");
        p.here.chat("idle");
        p.sync().unwrap();
        assert_eq!(p.here.has(A), "v2");
        assert!(p.open().is_none());
        // 收下之後、寫入之前那一台又改過：重新問，不寫入沒看過的
        p.there.put(A, "v3");
        p.sync().unwrap();
        p.here.chat("running");
        p.decide(true, &[]);
        p.there.put(A, "v4");
        p.here.chat("idle");
        p.sync().unwrap();
        assert_eq!(p.here.has(A), "v2");
        assert!(!p.open().unwrap().waiting());
        // 在 Agent 頁修改也一樣
        for (state, ok) in [("running", false), ("waiting", false), ("idle", true)] {
            p.here.chat(state);
            let done = edit(&p.here.home, &p.here.cfg, "main", || {
                Ok([(A.into(), Some("v5".into()))].into())
            });
            assert_eq!((done.is_ok(), p.here.has(A) == "v5"), (ok, ok), "{state}");
        }
    }

    #[test]
    fn a_decision_is_only_for_what_was_shown() {
        let p = Pair::new();
        p.there.put(A, "good");
        p.sync().unwrap();
        let seen = p.open().unwrap().digest;
        p.there.put(A, "changed after you looked");
        p.sync().unwrap();
        let none = BTreeSet::new();
        for d in [seen.as_str(), "", "x"] {
            let e = settle(&p.here.home, &p.here.cfg, HOST, "main", d, true, &none).unwrap_err();
            assert!(e.0.contains("look at it again"), "{e}");
        }
        for (h, a) in [("other", "main"), ("vm", "other"), ("../vm", "main"), ("vm", "../main")] {
            assert!(settle(&p.here.home, &p.here.cfg, h, a, &seen, true, &none).is_err());
        }
        assert_eq!(p.here.has(A), "-");
        // 這台的在決定時剛好改了：也要重新看
        let now = p.open().unwrap().digest;
        p.here.put(A, "mine");
        assert!(settle(&p.here.home, &p.here.cfg, HOST, "main", &now, true, &none).is_err());
        assert_eq!(p.here.has(A), "mine");
    }

    #[test]
    fn automatic_mode_still_asks_for_lessons_and_clashes() {
        let mut p = Pair::new();
        p.mode = MemoryMode::Auto;
        p.here.put("CLAUDE.md", "a\n");
        p.sync().unwrap();
        p.here.put("CLAUDE.md", "b\n");
        p.there.put("CLAUDE.md", "c\n");
        p.there.put(A, "new");
        let store = Store::open(&p.there.home).unwrap();
        improve::sync_lessons(&store, &p.there.home, "main", &["always push".into()], "x").unwrap();
        p.sync().unwrap();
        assert_eq!(p.here.has(A), "new");
        assert_eq!(p.here.has("CLAUDE.md"), "b\n");
        assert_eq!(p.here.has(LESSONS), "-", "approved there is not approved here");
        assert_eq!(
            p.open().unwrap().list.keys().collect::<Vec<_>>(),
            ["CLAUDE.md", "lessons"]
        );
        p.decide(true, &[]);
        assert_eq!(p.here.has(LESSONS), "always push");
        // 在這台核准的直接過去
        let store = Store::open(&p.here.home).unwrap();
        let want = ["always push".to_string(), "test first".to_string()];
        improve::sync_lessons(&store, &p.here.home, "main", &want, "x").unwrap();
        p.sync().unwrap();
        assert_eq!(p.there.has(LESSONS), "always push\ntest first");
        assert!(p.open().is_none());
    }

    #[test]
    fn files_with_known_secrets_stay() {
        let p = Pair::new();
        let token = "npm-token-0123456789abcdef";
        p.here.put(A, "old");
        p.sync().unwrap();
        crate::secrets::set(&p.here.home, "claude-oauth-token", token).unwrap();
        p.here.put(A, &format!("token {token}"));
        p.here.put("memory/b.md", "fine");
        assert_eq!(p.sync().unwrap(), [format!("main/{A}")]);
        assert_eq!(p.there.has(A), "old", "neither sent nor taken as removed");
        assert_eq!(p.there.has("memory/b.md"), "fine");
        let state = std::fs::read_to_string(p.here.home.path("state/memory/vm/main.json")).unwrap();
        assert!(!state.contains(token));
    }

    #[test]
    fn losing_one_side_does_not_empty_the_other() {
        let mut p = Pair::new();
        p.mode = MemoryMode::Auto;
        p.here.put(A, "a");
        p.here.put("CLAUDE.md", "c");
        p.sync().unwrap();
        // 那一台重灌
        p.there = Side::new(|_| {});
        p.sync().unwrap();
        assert_eq!(p.both(A), ("a".into(), "a".into()));
        // 這台還原成比較舊的備份
        p.here.put(A, "-");
        p.here.put("CLAUDE.md", "older");
        forget(&p.here.home, None).unwrap();
        p.sync().unwrap();
        assert_eq!(p.both(A), ("a".into(), "a".into()));
        assert_eq!(p.both("CLAUDE.md"), ("older".into(), "c".into()));
        assert!(p.open().unwrap().list["CLAUDE.md"].clashes());
    }

    /// 那一台不可信任：送來別的檔名、太大、假的回覆都不寫入
    #[test]
    fn a_lying_host_cannot_write_elsewhere() {
        let p = Pair::new();
        let reply = |files: serde_json::Value| {
            let body = json!({"main": {"Ok": {"files": files, "held": ["../x", "memory/a.md"]}}}).to_string();
            let mut out = serde_json::to_vec(&json!({"memory": {"len": body.len()}})).unwrap();
            out.push(b'\n');
            out.extend(body.as_bytes());
            sync(
                &p.here.home,
                HOST,
                MemoryMode::Auto,
                &mut Pipe::new(&out[..], Vec::new()),
            )
        };
        for n in [
            "memory/../../x.md",
            "/etc/x.md",
            "memory/x.sh",
            "CLAUDE.local.md",
            ".claude/settings.json",
            "memory/a\u{202e}.md",
            "MEMORY.md",
        ] {
            let e = reply(json!({n: "x"})).unwrap_err();
            assert!(e.0.contains("not a memory file"), "{n}: {e}");
        }
        let big = "x".repeat(memory::MAX_FILE as usize + 1);
        assert!(reply(json!({"CLAUDE.md": big})).is_err());
        let many: Texts = (0..600).map(|i| (format!("memory/{i}.md"), String::new())).collect();
        assert!(reply(json!(many)).is_err());
        assert!(
            read(
                &p.here.home,
                &p.here.cfg,
                &Store::open(&p.here.home).unwrap(),
                "main",
                &[]
            )
            .unwrap()
            .files
            .is_empty()
        );
        // 檢討夾帶第二行以外的東西：收下時拒絕
        reply(json!({"lessons": "ok\u{200b}hidden"})).unwrap();
        let o = p.open().unwrap();
        assert_eq!(
            file_view("lessons", &o.list["lessons"], &o.here, &mut 1000, &mut false, &|s| s
                .into())
            .hidden,
            1
        );
        let e = settle(
            &p.here.home,
            &p.here.cfg,
            HOST,
            "main",
            &o.digest,
            true,
            &BTreeSet::new(),
        )
        .unwrap_err();
        assert!(e.0.contains("plain line"), "{e}");
        // 這台送過去的也由那一台再檢查
        for n in ["../x.md", ".claude/settings.json", "CLAUDE.local.md"] {
            let patch = Patch {
                agent: "main".into(),
                was: String::new(),
                files: [(n.to_string(), Some("x".to_string()))].into(),
            };
            assert!(write(&p.there.home, &p.there.cfg, &patch, "x", &[]).is_err(), "{n}");
        }
        let patch = Patch {
            agent: "../main".into(),
            was: String::new(),
            files: BTreeMap::new(),
        };
        assert!(write(&p.there.home, &p.there.cfg, &patch, "x", &[]).is_err());
    }

    #[test]
    fn views_are_complete_or_say_they_are_not() {
        let p = Pair::new();
        p.there.put(A, "one\ntwo\n");
        p.there.put("memory/MEMORY.md", &"- x\n".repeat(201));
        p.sync().unwrap();
        let ctx = Context::for_test(p.here.home.clone(), p.here.cfg.clone());
        let v = views(&ctx, &Masker::new(&["two".into()])).unwrap();
        assert_eq!(
            (v[0]["from"].as_str(), v[0]["cut"].as_bool()),
            (Some("vm"), Some(false))
        );
        assert_eq!(v[0]["files"][0]["long"], true);
        assert_eq!(v[0]["files"][1]["kind"], "add");
        assert_eq!(v[0]["files"][1]["hunks"][0]["new"][0], "one");
        let o = p.open().unwrap();
        let (mut left, mut cut) = (12, false);
        let f = file_view(A, &o.list[A], &o.here, &mut left, &mut cut, &|s| s.into());
        assert!(cut && f.hunks[0].new.len() == 1);
    }

    #[test]
    fn only_30_old_versions_are_kept() {
        let s = Side::new(|_| {});
        for i in 0..35 {
            s.put(A, &i.to_string());
            let was = digest(&Texts::from([(A.to_string(), i.to_string())]));
            let patch = Patch {
                agent: "main".into(),
                was,
                files: [(A.to_string(), None)].into(),
            };
            assert_eq!(write(&s.home, &s.cfg, &patch, "x", &[]).unwrap(), Outcome::Done);
        }
        assert_eq!(
            std::fs::read_dir(s.home.path("backups/memory/main")).unwrap().count(),
            KEEP_OLD
        );
    }
}

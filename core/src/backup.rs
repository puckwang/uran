//! 備份的儲存 (`docs/backup.md`)：`~/.uran/backups/` 之下，這台的在 `local/`，其他主機的在 `hosts/<名稱>/`。
//!
//! 內容切成 [`CHUNK`] 大小的塊，以 SHA-256 命名放在 `objects/`；每份備份是一個 [`Manifest`]，記下每個檔案由哪些塊組成。
//! 沒有改變的塊各份共用：每 15 分鐘一份也只多出改變的部分，傳到另一台也只送它沒有的。
//! 讀回時逐塊比對雜湊與大小，任何一塊不符就當作損壞。

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};

use crate::assets::sha256_hex;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::lock::Lock;
use crate::tasks::{self, chats};
use crate::{agents, claude, env_claude, memory, migrations, time};

pub const DIR: &str = "backups";
const LOCAL: &str = "local";
const HOSTS: &str = "hosts";
/// 一塊的大小
pub const CHUNK: usize = 1024 * 1024;
/// 一份備份的上限 (另一台送來的也以此限制)
pub const MAX_TOTAL: u64 = 8 * 1024 * 1024 * 1024;
pub const MAX_MANIFEST: u64 = 32 * 1024 * 1024;
const MAX_ENTRIES: usize = 50_000;
/// 一台的備份佔用的上限：另一台不能把這台的磁碟寫滿
pub const MAX_STORE: u64 = 16 * 1024 * 1024 * 1024;
/// 每天留一份的天數、每週留一份的週數
const DAYS: i64 = 7;
const WEEKS: i64 = 4;
const FORMAT: u32 = 1;

/// 資料庫、設定在備份中的路徑
pub const TASKS: &str = tasks::FILE;
pub const SETTINGS: &str = home::SETTINGS;
pub const CHATS: &str = "state/chats/";
const MEMORY: &str = "memory/";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub size: u64,
    pub chunks: Vec<String>,
}

impl Entry {
    /// 第 `i` 塊應有的大小
    fn chunk_size(&self, i: usize) -> u64 {
        (self.size - (i as u64 * CHUNK as u64)).min(CHUNK as u64)
    }
}

/// 一份備份
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: u32,
    pub created_ms: i64,
    /// 資料目錄的編號 ([`Backups::origin`])：重灌後同名的主機，不會把重灌前的最後一份擠掉
    pub origin: String,
    /// 建立它的 uran 版本
    pub uran: String,
    /// `tasks.db` 的 schema 版本
    pub schema: i64,
    /// 還原之前的資料：不依天數清除以外的規則合併
    #[serde(default)]
    pub before_restore: bool,
    /// 沒有備份到的檔案與原因
    #[serde(default)]
    pub skipped: Vec<String>,
    /// 路徑 → 內容。Agent 的記憶為 `memory/<agent>/<名稱>` ([`memory`])，其他為相對於資料目錄
    pub files: BTreeMap<String, Entry>,
}

impl Manifest {
    pub fn size(&self) -> u64 {
        self.files.values().map(|e| e.size).sum()
    }

    /// 需要的塊與各自的大小
    pub fn chunks(&self) -> BTreeMap<&str, u64> {
        self.files
            .values()
            .flat_map(|e| e.chunks.iter().enumerate().map(|(i, c)| (c.as_str(), e.chunk_size(i))))
            .collect()
    }

    /// 檢查來自磁碟或另一台的內容：路徑、大小與數量
    pub fn check(&self) -> Result<()> {
        if self.format > FORMAT {
            return Err(Error::new(format!(
                "this backup was made by a newer uran ({}); update uran here first",
                crate::sanitize::terminal_safe(&self.uran)
            )));
        }
        let bad = |why: &str| Err(Error::new(format!("the backup is damaged ({why})")));
        if self.files.len() > MAX_ENTRIES || self.skipped.len() > MAX_ENTRIES {
            return bad("too many files");
        }
        let mut total = 0u64;
        let mut sizes: BTreeMap<&str, u64> = BTreeMap::new();
        for (path, e) in &self.files {
            if !valid_path(path) {
                return bad("a file is outside the backup's scope");
            }
            total = total.saturating_add(e.size);
            if e.chunks.len() as u64 != e.size.div_ceil(CHUNK as u64) {
                return bad("the size of a file does not match");
            }
            for (i, c) in e.chunks.iter().enumerate() {
                let n = e.chunk_size(i);
                if !valid_hash(c) || *sizes.entry(c).or_insert(n) != n {
                    return bad("invalid content reference");
                }
            }
        }
        if total > MAX_TOTAL {
            return bad("too large");
        }
        if self.origin.len() != 32 || !self.origin.bytes().all(|b| b.is_ascii_hexdigit()) {
            return bad("invalid origin");
        }
        if !self.files.contains_key(TASKS) {
            return bad("tasks.db is missing");
        }
        Ok(())
    }
}

fn valid_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// 備份只含這些路徑：另一台送來的備份不能寫到其他位置
pub fn valid_path(p: &str) -> bool {
    let plain = !p.contains(['\0', '\\'])
        && Path::new(p).components().all(|c| matches!(c, Component::Normal(_)))
        && Path::new(p).components().map(|c| c.as_os_str()).collect::<PathBuf>() == Path::new(p)
        && !p.ends_with('/')
        && !p.contains("//")
        && !p.contains("/./");
    if !plain {
        return false;
    }
    if p == TASKS || p == SETTINGS {
        return true;
    }
    if let Some(n) = p.strip_prefix(CHATS) {
        return chats::file_chat(n)
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'));
    }
    if let Some((agent, name)) = p.strip_prefix(MEMORY).and_then(|r| r.split_once('/')) {
        return agents::valid_name(agent) && memory::valid(name);
    }
    let named = |dir: &str, files: &[&str]| {
        p.strip_prefix(dir)
            .and_then(|r| r.strip_prefix('/'))
            .and_then(|r| r.split_once('/'))
            .is_some_and(|(n, f)| agents::valid_name(n) && files.contains(&f))
    };
    p.strip_prefix(claude::DIR).is_some_and(|r| r.starts_with('/'))
        || named(claude::AGENTS_DIR, &[claude::SETTINGS, LESSONS])
        || named(claude::ENVIRONMENTS_DIR, &[claude::MEMORY, env_claude::SETTINGS])
}

/// 核准過的檢討 (由 `lessons` 表產生)
const LESSONS: &str = "lessons.md";

/// 一台電腦的備份
pub struct Backups {
    root: PathBuf,
    max: u64,
}

/// 沒有改變的檔案不重讀：路徑 → (大小、時間、inode, 內容)
#[derive(Default)]
pub struct Cache(BTreeMap<String, (Stamp, Entry)>);

/// 檔案有沒有改過：大小、修改時間 (秒、奈秒) 與 inode
type Stamp = (u64, i64, i64, u64);

impl Backups {
    pub fn local(home: &Home) -> Self {
        Self {
            root: home.path(DIR).join(LOCAL),
            max: u64::MAX,
        }
    }

    /// 另一台主機 `name` (檢查過的名稱) 的備份在這台的一份
    pub fn host(home: &Home, name: &str) -> Self {
        Self {
            root: home.path(DIR).join(HOSTS).join(name),
            max: MAX_STORE,
        }
    }

    /// 有備份的其他主機 (含已移除的)
    pub fn hosts(home: &Home) -> Vec<String> {
        let mut out: Vec<String> = std::fs::read_dir(home.path(DIR).join(HOSTS))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| crate::ssh::valid_name(n))
            .collect();
        out.sort();
        out
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    /// 同時只有一個寫入、清除或還原
    pub fn lock(&self) -> Result<Lock> {
        self.prepare()?;
        Lock::acquire_at(&self.root.join("lock"), "another backup or restore is running")
    }

    fn prepare(&self) -> Result<()> {
        // `backups/` 之下只有 uran 寫入；每一層都不可以是 symlink
        let mut dirs: Vec<&Path> = self.root.ancestors().take(3).collect();
        dirs.reverse();
        for d in dirs
            .into_iter()
            .filter(|d| d.components().any(|c| c.as_os_str() == DIR))
        {
            home::ensure_private_dir(d)?;
        }
        for d in ["objects", "snapshots"] {
            home::ensure_private_dir(&self.root.join(d))?;
        }
        Ok(())
    }

    /// 這個資料目錄的編號，第一次用到時產生
    fn origin(&self) -> Result<String> {
        let path = self.root.join("origin");
        if let Ok(id) = std::fs::read_to_string(&path)
            && id.len() == 32
        {
            return Ok(id);
        }
        let mut b = [0u8; 16];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut b))
            .map_err(|e| Error::io("/dev/urandom", e))?;
        let id: String = b.iter().map(|b| format!("{b:02x}")).collect();
        home::write_atomic(&path, id.as_bytes())?;
        Ok(id)
    }

    // ------------------------------------------------------------ 塊

    fn object(&self, hash: &str) -> PathBuf {
        self.root.join("objects").join(&hash[..2]).join(hash)
    }

    pub fn has(&self, hash: &str, size: u64) -> bool {
        std::fs::symlink_metadata(self.object(hash)).is_ok_and(|m| m.is_file() && m.len() == size)
    }

    fn put(&self, data: &[u8]) -> Result<String> {
        let hash = sha256_hex(data);
        self.put_as(&hash, data)?;
        Ok(hash)
    }

    /// 存入 `hash` 的內容；內容不符時拒絕
    pub fn put_as(&self, hash: &str, data: &[u8]) -> Result<()> {
        if !valid_hash(hash) || sha256_hex(data) != hash {
            return Err(Error::new("the content does not match its hash"));
        }
        if self.has(hash, data.len() as u64) {
            return Ok(());
        }
        let path = self.object(hash);
        home::ensure_private_dir(path.parent().unwrap_or(&self.root))?;
        home::write_atomic(&path, data)
    }

    /// 讀出一塊並比對
    pub fn get(&self, hash: &str, size: u64) -> Result<Vec<u8>> {
        let damaged = || Error::new("the backup is damaged (missing or changed content)");
        if !valid_hash(hash) {
            return Err(damaged());
        }
        let f = home::open_nofollow(&self.object(hash)).map_err(|_| damaged())?;
        let mut data = Vec::new();
        f.take(CHUNK as u64 + 1).read_to_end(&mut data).map_err(|_| damaged())?;
        if data.len() as u64 != size || sha256_hex(&data) != hash {
            return Err(damaged());
        }
        Ok(data)
    }

    /// 切塊存入，直到讀完或到達 `max`
    fn add(&self, from: &mut impl Read, max: u64) -> Result<Entry> {
        let io = |e| Error::io("backup", e);
        let mut out = Entry {
            size: 0,
            chunks: Vec::new(),
        };
        let mut buf = Vec::with_capacity(CHUNK);
        while out.size < max {
            buf.clear();
            let want = (CHUNK as u64).min(max - out.size);
            from.by_ref().take(want).read_to_end(&mut buf).map_err(io)?;
            if buf.is_empty() {
                break;
            }
            out.size += buf.len() as u64;
            out.chunks.push(self.put(&buf)?);
            if (buf.len() as u64) < want {
                break;
            }
        }
        Ok(out)
    }

    /// 一個檔案的內容
    pub fn read(&self, e: &Entry) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.copy(e, &mut out)?;
        Ok(out)
    }

    fn copy(&self, e: &Entry, to: &mut impl Write) -> Result<()> {
        for (i, c) in e.chunks.iter().enumerate() {
            to.write_all(&self.get(c, e.chunk_size(i))?)
                .map_err(|e| Error::io("restore", e))?;
        }
        Ok(())
    }

    /// 寫成新的檔案 (0600)
    pub fn extract(&self, e: &Entry, to: &Path) -> Result<()> {
        home::write_new_private(to, b"")?;
        let mut f = home::open_append_nofollow(to)?;
        self.copy(e, &mut f)?;
        f.sync_all().map_err(|e| Error::io(to.display(), e))
    }

    // ------------------------------------------------------------ 各份備份

    fn snapshot_path(&self, ms: i64) -> PathBuf {
        self.root.join("snapshots").join(format!("{ms}.json"))
    }

    /// 各份備份的時間，新的在前
    pub fn list(&self) -> Vec<i64> {
        let mut out: Vec<i64> = std::fs::read_dir(self.root.join("snapshots"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.strip_suffix(".json")?.parse().ok())
            .filter(|ms| *ms > 0)
            .collect();
        out.sort_unstable_by(|a, b| b.cmp(a));
        out
    }

    pub fn load(&self, ms: i64) -> Result<Manifest> {
        let f = home::open_nofollow(&self.snapshot_path(ms))?;
        let mut text = Vec::new();
        f.take(MAX_MANIFEST + 1)
            .read_to_end(&mut text)
            .map_err(|e| Error::io("backup", e))?;
        parse(&text).and_then(|m| {
            if m.created_ms == ms {
                Ok(m)
            } else {
                Err(Error::new("the backup is damaged (its time does not match)"))
            }
        })
    }

    /// 存下一份。所有的塊都要已經在這裡
    pub fn save(&self, m: &Manifest) -> Result<()> {
        m.check()?;
        if m.chunks().iter().any(|(c, n)| !self.has(c, *n)) {
            return Err(Error::new("the backup is incomplete"));
        }
        let text = serde_json::to_vec(m).map_err(|e| Error::new(e.to_string()))?;
        if text.len() as u64 > MAX_MANIFEST {
            return Err(Error::new("the backup has too many files"));
        }
        home::write_atomic(&self.snapshot_path(m.created_ms), &text)
    }

    #[cfg(test)]
    pub(crate) fn limit(mut self, max: u64) -> Self {
        self.max = max;
        self
    }

    /// 所有塊佔用的大小
    fn used(&self) -> u64 {
        self.objects().map(|(_, n)| n).sum()
    }

    fn objects(&self) -> impl Iterator<Item = (PathBuf, u64)> {
        std::fs::read_dir(self.root.join("objects"))
            .into_iter()
            .flatten()
            .flatten()
            .flat_map(|d| std::fs::read_dir(d.path()).into_iter().flatten().flatten())
            .filter_map(|e| Some((e.path(), e.metadata().ok()?.len())))
    }

    /// 再放 `more` bytes 會不會超過這台的上限
    pub fn room(&self, more: u64) -> Result<()> {
        if self.max != u64::MAX && self.used().saturating_add(more) > self.max {
            return Err(Error::new(format!(
                "the backups of this host would take more than {} GiB here",
                self.max >> 30
            )));
        }
        Ok(())
    }

    /// 依 [`keep`] 清除舊的備份與不再用到的塊。讀不出來的備份不刪，也不清除塊 (可能是它的)
    pub fn prune(&self, now_ms: i64, offset_s: i64) -> Result<()> {
        let mut kept = Vec::new();
        for ms in self.list() {
            kept.push(self.load(ms)?);
        }
        let times: Vec<Kept> = kept
            .iter()
            .map(|m| (m.created_ms, m.before_restore, m.origin.as_str()))
            .collect();
        let keep = keep(&times, now_ms, offset_s);
        for m in kept.iter().filter(|m| !keep.contains(&m.created_ms)) {
            let p = self.snapshot_path(m.created_ms);
            std::fs::remove_file(&p).map_err(|e| Error::io(p.display(), e))?;
        }
        kept.retain(|m| keep.contains(&m.created_ms));
        let used: HashSet<&str> = kept.iter().flat_map(|m| m.chunks().into_keys()).collect();
        for (p, _) in self.objects() {
            if !p.file_name().and_then(|n| n.to_str()).is_some_and(|n| used.contains(n)) {
                std::fs::remove_file(&p).map_err(|e| Error::io(p.display(), e))?;
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------ 建立

    /// 備份 `home` 目前的資料。內容和上一份相同、而且上一份是今天的時候不另存，回傳 `None`
    pub fn create(
        &self,
        home: &Home,
        workspace: Option<&Path>,
        cache: &mut Cache,
        before_restore: bool,
    ) -> Result<Option<Manifest>> {
        let now = time::now_ms();
        let mut m = Manifest {
            format: FORMAT,
            created_ms: now,
            origin: self.origin()?,
            uran: env!("CARGO_PKG_VERSION").into(),
            schema: 0,
            before_restore,
            skipped: Vec::new(),
            files: BTreeMap::new(),
        };
        // 先備份資料庫再讀對話：多出來的事件在還原時依資料庫的序號截掉 (`trim_chats`)
        let (schema, db) = self.tasks(home)?;
        m.schema = schema;
        m.files.insert(TASKS.into(), db);
        self.chats(home, cache, &mut m)?;
        self.settings(home, workspace, &mut m)?;
        let last = self.list().first().and_then(|ms| self.load(*ms).ok());
        if let Some(l) = &last {
            let day = |ms| day(ms, time::display_offset());
            if !before_restore && l.files == m.files && day(l.created_ms) == day(now) {
                return Ok(None);
            }
            // 時鐘往回調時也不蓋掉上一份
            m.created_ms = now.max(l.created_ms + 1);
        }
        self.save(&m)?;
        Ok(Some(m))
    }

    /// `tasks.db`：以 SQLite 的 online backup 複製，頁面留在原位，沒改到的塊就不變。WAL 下一次複製完，不擋其他人寫入
    fn tasks(&self, home: &Home) -> Result<(i64, Entry)> {
        let db = |e: rusqlite::Error| Error::new(format!("cannot back up tasks.db: {e}"));
        let from = home.path(tasks::FILE);
        home::check_private(&from, false)?;
        let tmp = self.root.join("tasks.tmp");
        let clean = || {
            for suffix in ["", "-wal", "-shm", "-journal"] {
                let _ = std::fs::remove_file(self.root.join(format!("tasks.tmp{suffix}")));
            }
        };
        clean();
        home::write_new_private(&tmp, b"")?;
        let copy = || -> Result<(i64, Entry)> {
            let src = Connection::open_with_flags(&from, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(db)?;
            src.busy_timeout(Duration::from_secs(10)).map_err(db)?;
            let mut dst = Connection::open(&tmp).map_err(db)?;
            {
                let b = rusqlite::backup::Backup::new(&src, &mut dst).map_err(db)?;
                let mut tries = 0;
                loop {
                    use rusqlite::backup::StepResult;
                    match b.step(-1).map_err(db)? {
                        StepResult::Done => break,
                        _ if tries < 50 => {
                            tries += 1;
                            std::thread::sleep(Duration::from_millis(200));
                        }
                        _ => return Err(Error::new("cannot back up tasks.db: it stays busy")),
                    }
                }
            }
            dst.pragma_update(None, "journal_mode", "DELETE").map_err(db)?;
            let schema = dst.pragma_query_value(None, "user_version", |r| r.get(0)).map_err(db)?;
            dst.close().map_err(|(_, e)| db(e))?;
            let mut f = home::open_nofollow(&tmp)?;
            Ok((schema, self.add(&mut f, MAX_TOTAL)?))
        };
        let out = copy();
        clean();
        out
    }

    fn chats(&self, home: &Home, cache: &mut Cache, m: &mut Manifest) -> Result<()> {
        let dir = home.path(home::STATE).join(chats::DIR);
        let mut seen = BTreeSet::new();
        // 中間換檔 (`<id>.jsonl` 改名) 會漏掉剛換下來的：列到沒有新的為止
        for _ in 0..5 {
            let names: Vec<String> = std::fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| !seen.contains(n) && valid_path(&format!("{CHATS}{n}")))
                .collect();
            if names.is_empty() {
                break;
            }
            for n in names {
                let path = dir.join(&n);
                let key = format!("{CHATS}{n}");
                seen.insert(n);
                let mut f = match home::open_nofollow(&path) {
                    Ok(f) => f,
                    Err(_) if std::fs::symlink_metadata(&path).is_err() => continue,
                    Err(e) => {
                        m.skipped.push(e.0);
                        continue;
                    }
                };
                let meta = f.metadata().map_err(|e| Error::io(path.display(), e))?;
                let stamp = (meta.len(), meta.mtime(), meta.mtime_nsec(), meta.ino());
                let entry = match cache.0.get(&key) {
                    Some((s, e))
                        if *s == stamp && e.chunks.iter().enumerate().all(|(i, c)| self.has(c, e.chunk_size(i))) =>
                    {
                        e.clone()
                    }
                    _ => {
                        // 只到開始時的長度：讀取期間附加的留給下一份
                        let e = self.add(&mut f, meta.len())?;
                        cache.0.insert(key.clone(), (stamp, e.clone()));
                        e
                    }
                };
                m.files.insert(key, entry);
            }
        }
        cache.0.retain(|k, _| m.files.contains_key(k));
        Ok(())
    }

    /// 設定、Claude 檔案與 Agent 的記憶。單一檔案讀不到時略過並記下，不讓整份備份失敗
    /// 設定、Claude 的設定與記憶：路徑與內容，另有讀不出來的原因
    fn small_files(home: &Home, workspace: Option<&Path>) -> Result<(SmallFiles, Vec<String>)> {
        let mut skips: Vec<String> = Vec::new();
        let mut files: SmallFiles = Vec::new();
        let optional = |rel: String, skipped: &mut Vec<String>, files: &mut SmallFiles| match home::read_under(
            &home.root,
            Path::new(&rel),
            claude::MAX_ASSET_BYTES,
        ) {
            Ok(Some(d)) => files.push((rel, d)),
            Ok(None) => {}
            Err(e) => skipped.push(e.0),
        };
        optional(SETTINGS.into(), &mut skips, &mut files);
        let dir = claude::dir(home);
        if dir.exists() {
            match claude::check(&dir) {
                Ok(l) => files.extend(l.into_iter().map(|(p, d)| (format!("{}/{p}", claude::DIR), d))),
                Err(e) => skips.push(e.0),
            }
        }
        match Config::load_readonly(home) {
            Ok(cfg) => {
                for a in cfg.agents.keys() {
                    for f in [claude::SETTINGS, LESSONS] {
                        optional(format!("{}/{a}/{f}", claude::AGENTS_DIR), &mut skips, &mut files);
                    }
                    let Some(ws) = workspace else { continue };
                    let r = memory::read(home, ws, a)?;
                    skips.extend(r.skipped);
                    files.extend(r.files.into_iter().map(|(n, d)| (format!("{MEMORY}{a}/{n}"), d)));
                }
                for e in agents::environment_names(&cfg.environments) {
                    for f in [claude::MEMORY, env_claude::SETTINGS] {
                        optional(format!("{}/{e}/{f}", claude::ENVIRONMENTS_DIR), &mut skips, &mut files);
                    }
                }
            }
            Err(e) => skips.push(e.0),
        }
        Ok((files, skips))
    }

    fn settings(&self, home: &Home, workspace: Option<&Path>, m: &mut Manifest) -> Result<()> {
        let (files, skipped) = Self::small_files(home, workspace)?;
        m.skipped.extend(skipped);
        for (p, d) in files {
            if !valid_path(&p) {
                m.skipped.push(format!("{p}: invalid path"));
                continue;
            }
            m.files.insert(p, self.add(&mut d.as_slice(), u64::MAX)?);
        }
        Ok(())
    }
}

pub fn parse(text: &[u8]) -> Result<Manifest> {
    // 較新的格式可能有不認得的欄位：先看版本
    #[derive(Deserialize)]
    struct Head {
        format: u32,
        uran: String,
    }
    let damaged = |_| Error::new("the backup is damaged (its list of files cannot be read)");
    if text.len() as u64 > MAX_MANIFEST {
        return Err(Error::new("the backup is damaged (too large)"));
    }
    let h: Head = serde_json::from_slice(text).map_err(damaged)?;
    if h.format > FORMAT {
        return Err(Error::new(format!(
            "this backup was made by a newer uran ({}); update uran here first",
            crate::sanitize::terminal_safe(&h.uran)
        )));
    }
    let m: Manifest = serde_json::from_slice(text).map_err(damaged)?;
    m.check()?;
    Ok(m)
}

fn day(ms: i64, offset_s: i64) -> i64 {
    (ms + offset_s * 1000).div_euclid(time::DAY_MS)
}

/// (時間, 是不是還原之前的, 資料目錄的編號)
type Kept<'a> = (i64, bool, &'a str);

/// 要留下的時間：最新的一份、最近 7 天每天最後一份、最近 4 週每週 (週一起) 最後一份。
/// 還原之前的留 7 天；4 週內換過資料目錄 (重灌) 時，各留最後一份
fn keep(all: &[Kept], now_ms: i64, offset_s: i64) -> BTreeSet<i64> {
    let today = day(now_ms, offset_s);
    // 1970-01-01 是週四
    let week = |d: i64| (d + 3).div_euclid(7);
    let mut out: BTreeSet<i64> = all.iter().map(|k| k.0).max().into_iter().collect();
    let mut last_of: BTreeMap<(&str, i64), i64> = BTreeMap::new();
    for (ms, before, origin) in all {
        let d = day(*ms, offset_s);
        let mut last = |k| {
            let e = last_of.entry(k).or_insert(*ms);
            *e = (*e).max(*ms);
        };
        if d > today - DAYS {
            if *before {
                out.insert(*ms);
            }
            last(("day", d));
        }
        if week(d) > week(today) - WEEKS {
            last(("week", week(d)));
            last((origin, 0));
        }
    }
    out.extend(last_of.into_values());
    out
}

// ---------------------------------------------------------------- 還原

/// 要還原的內容
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// 全部
    All,
    /// 任務、對話與記憶：設定跟著別台的電腦，設定由那一台送來
    Data,
}

/// 還原的結果
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Restored {
    pub chats: usize,
    /// 先暫停、等使用者決定的 (`tasks::restored`)
    pub paused: usize,
    /// 等待核准的
    pub approvals: usize,
    /// 還原前的資料另存的時間
    pub before_ms: Option<i64>,
    /// 沒有寫回的檔案與原因
    pub skipped: Vec<String>,
}

/// 路徑與內容
type SmallFiles = Vec<(String, Vec<u8>)>;

/// 還原前的資料讀不出來時 (例如 `tasks.db` 已損壞) 原樣搬到這裡
const BROKEN: &str = "broken";

impl Backups {
    /// 還原 `m`：先整份讀出來檢查，全部完好才開始取代。`local` 為這台自己的備份 (還原前的資料存在那裡)。
    /// 呼叫端已確認沒有服務在執行
    pub fn restore(
        &self,
        home: &Home,
        workspace: Option<&Path>,
        m: &Manifest,
        scope: Scope,
        local: &Backups,
    ) -> Result<Restored> {
        m.check()?;
        if m.schema > migrations::tasks::latest() {
            return Err(Error::new(format!(
                "this backup was made by a newer uran ({}); update uran here first",
                crate::sanitize::terminal_safe(&m.uran)
            )));
        }
        local.prepare()?;
        let stage = home.path(DIR).join("restoring");
        crate::assets::remove_tree(&stage)?;
        home::ensure_private_dir(&stage)?;
        let done = self.restore_from(home, workspace, m, scope, local, &stage);
        let _ = crate::assets::remove_tree(&stage);
        done
    }

    fn restore_from(
        &self,
        home: &Home,
        workspace: Option<&Path>,
        m: &Manifest,
        scope: Scope,
        local: &Backups,
        stage: &Path,
    ) -> Result<Restored> {
        // 1. 全部讀出來並比對雜湊；大檔寫到暫存目錄，其他留在記憶體
        let staged = Home::open_at(stage)?;
        home::ensure_private_dir(&staged.path(home::STATE))?;
        home::ensure_private_dir(&staged.path(home::STATE).join(chats::DIR))?;
        let mut small = BTreeMap::new();
        for (p, e) in &m.files {
            if p == TASKS || p.starts_with(CHATS) {
                self.extract(e, &staged.path(p))?;
            } else {
                small.insert(p.as_str(), self.read(e)?);
            }
        }
        check_db(&staged.path(TASKS))?;
        if let Some(text) = small.get(SETTINGS).filter(|_| scope == Scope::All) {
            home::write_atomic(&staged.path(SETTINGS), text)?;
            Config::load_readonly(&staged).map_err(|e| Error::new(format!("the settings in this backup: {}", e.0)))?;
        }
        // 2. 換成新的 schema，暫停還沒做完的事，對話截到資料庫記得的地方
        let mut out = Restored::default();
        {
            let store = tasks::Store::open_at(&staged.path(TASKS), None)?;
            (out.paused, out.approvals) = store.hold_restored()?;
            out.chats = store.trim_chats(&staged)?;
            store.checkpoint()?;
        }
        // 3. 另存目前的資料
        let mut broken = None;
        match local.create(home, workspace, &mut Cache::default(), true) {
            Ok(b) => out.before_ms = b.map(|b| b.created_ms),
            Err(_) if std::fs::symlink_metadata(home.path(TASKS)).is_err() => {}
            Err(e) => {
                let to = home.path(DIR).join(format!("{BROKEN}-{}", time::now_ms()));
                home::ensure_private_dir(&to)?;
                for f in ["tasks.db", "tasks.db-wal", "tasks.db-shm"] {
                    let from = home.path(home::STATE).join(f);
                    if std::fs::symlink_metadata(&from).is_ok() {
                        std::fs::copy(&from, to.join(f)).map_err(|e| Error::io(from.display(), e))?;
                    }
                }
                self.set_aside(home, workspace, &to, &mut out)?;
                out.skipped.push(format!(
                    "the data before the restore could not be backed up ({}); it is kept as it was in {}",
                    e.0,
                    to.display()
                ));
                broken = Some(to);
            }
        }
        // 4. 取代
        let old_chats = broken.unwrap_or_else(|| stage.to_path_buf()).join("old-chats");
        self.replace(home, workspace, scope, &staged, small, &old_chats, &mut out)
            .map_err(|e| {
                let back = match out.before_ms {
                    Some(ms) => format!("; the data before it: uran backup restore {}", stamp(ms)),
                    None => String::new(),
                };
                Error::new(format!("the restore stopped halfway: {}{back}", e.0))
            })?;
        Ok(out)
    }

    /// 原樣留一份設定與記憶到 `to` (對話由 [`Self::replace`] 整個搬過去)
    fn set_aside(&self, home: &Home, workspace: Option<&Path>, to: &Path, out: &mut Restored) -> Result<()> {
        let kept = Home::open_at(to)?;
        let (files, skipped) = Self::small_files(home, workspace)?;
        out.skipped.extend(skipped);
        for (p, d) in files.into_iter().filter(|(p, _)| valid_path(p)) {
            let p = Path::new(&p);
            let dir = home::create_dirs_nofollow(&kept.root, p.parent().unwrap_or(Path::new("")))?;
            home::write_atomic(&dir.join(p.file_name().unwrap_or_default()), &d)?;
        }
        Ok(())
    }

    /// `old_chats`：換下來的對話搬到哪裡
    #[allow(clippy::too_many_arguments)]
    fn replace(
        &self,
        home: &Home,
        workspace: Option<&Path>,
        scope: Scope,
        staged: &Home,
        small: BTreeMap<&str, Vec<u8>>,
        old_chats: &Path,
        out: &mut Restored,
    ) -> Result<()> {
        let state = home::create_dirs_nofollow(&home.root, Path::new(home::STATE))?;
        let rename = |from: &Path, to: &Path| std::fs::rename(from, to).map_err(|e| Error::io(to.display(), e));
        for f in ["tasks.db-wal", "tasks.db-shm"] {
            match std::fs::remove_file(state.join(f)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(Error::io(f, e)),
                _ => {}
            }
        }
        rename(&staged.path(TASKS), &home.path(TASKS))?;
        let chats = state.join(chats::DIR);
        if std::fs::symlink_metadata(&chats).is_ok() {
            rename(&chats, old_chats)?;
        }
        rename(&staged.path(home::STATE).join(chats::DIR), &chats)?;
        let mut memories: BTreeMap<&str, memory::Files> = BTreeMap::new();
        let mut tree = Vec::new();
        for (p, d) in small {
            if let Some((a, n)) = p.strip_prefix(MEMORY).and_then(|r| r.split_once('/')) {
                memories.entry(a).or_default().insert(n.into(), d);
            } else if scope == Scope::Data {
                continue;
            } else if let Some(r) = p.strip_prefix(claude::DIR).and_then(|r| r.strip_prefix('/')) {
                tree.push((r.to_string(), d));
            } else {
                let p = Path::new(p);
                let dir = p.parent().unwrap_or(Path::new(""));
                let dir = home::create_dirs_nofollow(&home.root, dir)?;
                home::write_atomic(&dir.join(p.file_name().unwrap_or_default()), &d)?;
            }
        }
        if !tree.is_empty() {
            claude::ensure(home)?;
            claude::replace(home, &tree)?;
        }
        let Some(ws) = workspace else {
            return Ok(());
        };
        for (a, files) in memories {
            // Agent 資料夾裡的東西可能擋住寫入 (symlink 等)：略過並說明，不讓整個還原失敗
            let now = memory::read(home, ws, a)?.files;
            let gone = now.keys().filter(|n| !files.contains_key(*n)).map(|n| (n, None));
            let write = files.iter().map(|(n, d)| (n, Some(d.as_slice())));
            for (n, d) in gone.chain(write) {
                if let Err(e) = memory::write(home, ws, a, n, d) {
                    out.skipped.push(e.0);
                }
            }
        }
        Ok(())
    }
}

/// 命令列用的時間 (`2026-12-29T23:45:10`)
pub fn stamp(ms: i64) -> String {
    time::local_secs(ms, time::display_offset()).replace(' ', "T")
}

/// 命令列的時間對應的一份：完全相同，或只寫到分鐘時那一分鐘最新的
pub fn find(all: &[i64], text: &str) -> Option<i64> {
    let text = text.replace(' ', "T");
    let hit = |ms: &&i64| {
        let s = stamp(**ms);
        s == text || (text.len() == 16 && s.starts_with(&text))
    };
    all.iter().filter(hit).max().copied()
}

fn check_db(path: &Path) -> Result<()> {
    let damaged = |why: String| Error::new(format!("the backup is damaged (tasks.db: {why})"));
    let c = Connection::open(path).map_err(|e| damaged(e.to_string()))?;
    let r: String = c
        .query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))
        .map_err(|e| damaged(e.to_string()))?;
    if r != "ok" {
        return Err(damaged(r));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::Store;

    struct F {
        _t: tempfile::TempDir,
        home: Home,
        ws: PathBuf,
        b: Backups,
    }

    fn fixture() -> F {
        let t = tempfile::tempdir().unwrap();
        let home = Home::open_at(&t.path().join("uran")).unwrap();
        let ws = t.path().join("ws");
        std::fs::create_dir_all(ws.join("main")).unwrap();
        std::fs::create_dir_all(home.path(home::AGENT)).unwrap();
        home::write_atomic(&home.path(SETTINGS), b"[agents.main]\n").unwrap();
        Store::open(&home).unwrap().add("first", "", "user").unwrap();
        let b = Backups::local(&home);
        F { _t: t, home, ws, b }
    }

    impl F {
        fn create(&self) -> Option<Manifest> {
            let _l = self.b.lock().unwrap();
            self.b
                .create(&self.home, Some(&self.ws), &mut Cache::default(), false)
                .unwrap()
        }

        fn restore(&self, m: &Manifest, scope: Scope) -> Result<Restored> {
            self.b.restore(&self.home, Some(&self.ws), m, scope, &self.b)
        }

        fn titles(&self) -> Vec<String> {
            let l = Store::open(&self.home).unwrap().list(true).unwrap();
            l.into_iter().map(|t| t.title).collect()
        }

        fn chat(&self, id: &str, lines: u64, seq: i64) {
            let p = chats::event_path(&self.home, id).unwrap();
            let text: String = (1..=lines).map(|n| format!("{{\"seq\":{n},\"x\":1}}\n")).collect();
            std::fs::write(&p, text).unwrap();
            let c = Connection::open(self.home.path(TASKS)).unwrap();
            c.execute(
                "INSERT INTO chats (id, agent, environment, origin, state, title, turn, seq, bytes, created_ms, updated_ms)
                 VALUES (?1, 'main', 'default', 'web', 'idle', 't', 1, ?2, 0, 1, 1)",
                rusqlite::params![id, seq],
            )
            .unwrap();
        }
    }

    const CHAT: &str = "0a0a0a0a-0000-4000-8000-000000000001";

    #[test]
    fn a_backup_restores_everything_and_keeps_what_was_there() {
        let f = fixture();
        f.chat(CHAT, 3, 3);
        memory::write(&f.home, &f.ws, "main", "memory/a.md", Some(b"pnpm")).unwrap();
        let m = f.create().unwrap();
        assert!(f.create().is_none(), "nothing changed");

        Store::open(&f.home).unwrap().add("second", "", "user").unwrap();
        home::write_atomic(&f.home.path(SETTINGS), b"[agents.other]\n").unwrap();
        memory::write(&f.home, &f.ws, "main", "memory/a.md", Some(b"npm")).unwrap();
        memory::write(&f.home, &f.ws, "main", "memory/b.md", Some(b"later")).unwrap();
        std::fs::remove_file(chats::event_path(&f.home, CHAT).unwrap()).unwrap();

        let r = f.restore(&m, Scope::Data).unwrap();
        assert_eq!((r.chats, r.paused, r.skipped.len()), (1, 1, 0), "{r:?}");
        assert_eq!(f.titles(), ["first"]);
        let files = memory::read(&f.home, &f.ws, "main").unwrap().files;
        assert_eq!(
            files.into_iter().collect::<Vec<_>>(),
            [("memory/a.md".into(), b"pnpm".to_vec())]
        );
        let chat = chats::event_path(&f.home, CHAT).unwrap();
        assert_eq!(std::fs::read_to_string(&chat).unwrap().lines().count(), 3);
        let text = std::fs::read_to_string(f.home.path(SETTINGS)).unwrap();
        assert!(text.contains("other"), "the settings are not part of it");
        f.restore(&m, Scope::All).unwrap();
        assert!(std::fs::read_to_string(f.home.path(SETTINGS)).unwrap().contains("main"));

        // 還原前的資料也還原得回來
        let before = f.b.load(r.before_ms.unwrap()).unwrap();
        assert!(before.before_restore);
        f.restore(&before, Scope::All).unwrap();
        assert_eq!(f.titles().len(), 2);
        assert!(!f.home.path("backups/restoring").exists());
    }

    /// 對話在資料庫之後才讀：多出來的事件截掉，接下來的序號才不會重複
    #[test]
    fn events_newer_than_the_database_are_cut() {
        let f = fixture();
        f.chat(CHAT, 9, 4);
        let id2 = CHAT.replace("01", "02");
        f.chat(&id2, 0, 5);
        let p2 = chats::event_path(&f.home, &id2).unwrap();
        // 備份期間換檔：1..=7 換下來、8 在新的檔案
        let line = |n: u64| format!("{{\"seq\":{n},\"x\":1}}\n");
        std::fs::write(p2.with_extension("7.jsonl"), (1..=7).map(line).collect::<String>()).unwrap();
        std::fs::write(&p2, line(8)).unwrap();
        let orphan = chats::event_path(&f.home, "0b0b").unwrap();
        std::fs::write(&orphan, line(1)).unwrap();
        let m = f.create().unwrap();
        f.restore(&m, Scope::Data).unwrap();
        let lines = |p: &Path| std::fs::read_to_string(p).unwrap().lines().count();
        assert_eq!(lines(&chats::event_path(&f.home, CHAT).unwrap()), 4);
        assert_eq!(lines(&p2), 5);
        assert!(!p2.with_extension("7.jsonl").exists() && !orphan.exists());
        let c = Store::open(&f.home).unwrap().chat(CHAT).unwrap().unwrap();
        assert_eq!(c.bytes, 4 * line(1).len() as i64);
    }

    #[test]
    fn a_damaged_or_newer_backup_changes_nothing() {
        let f = fixture();
        let good = f.create().unwrap();
        let same = |why: &str, e: Error| {
            assert!(e.0.contains(why), "{e}");
            assert_eq!(f.titles(), ["first"]);
            assert_eq!(f.b.list().len(), 1, "no copy of the current data either");
        };
        let mut m = good.clone();
        m.schema = migrations::tasks::latest() + 1;
        same("newer uran", f.restore(&m, Scope::All).unwrap_err());
        let text = |v: serde_json::Value| serde_json::to_vec(&v).unwrap();
        let mut v = serde_json::to_value(&good).unwrap();
        v["format"] = 2.into();
        v["something_new"] = 1.into();
        same("newer uran", parse(&text(v)).unwrap_err());
        // 塊的內容被改、不見
        let hash = &good.files[TASKS].chunks[0];
        let p = f.b.object(hash);
        let mut data = std::fs::read(&p).unwrap();
        data[100] ^= 1;
        std::fs::write(&p, &data).unwrap();
        same("damaged", f.restore(&good, Scope::All).unwrap_err());
        std::fs::remove_file(&p).unwrap();
        same("damaged", f.restore(&good, Scope::All).unwrap_err());
        // 雜湊相符，但不是資料庫
        let mut m = good.clone();
        m.files
            .insert(TASKS.into(), f.b.add(&mut b"not a database".as_slice(), 99).unwrap());
        same("damaged", f.restore(&m, Scope::All).unwrap_err());
    }

    /// 目前的資料庫壞了、備份不了：全部原樣留著，不只資料庫
    #[test]
    fn data_that_cannot_be_backed_up_is_set_aside() {
        let f = fixture();
        let m = f.create().unwrap();
        let chat = chats::event_path(&f.home, CHAT).unwrap();
        std::fs::write(&chat, "written later\n").unwrap();
        home::write_atomic(&f.home.path(SETTINGS), b"# later\n[agents.main]\n").unwrap();
        std::fs::write(f.home.path(TASKS), b"not a database, and longer than its header ....").unwrap();
        let r = f.restore(&m, Scope::All).unwrap();
        assert!(r.before_ms.is_none());
        assert!(r.skipped.iter().any(|s| s.contains("could not be backed up")), "{r:?}");
        assert_eq!(f.titles(), ["first"]);
        assert!(!chat.exists());
        let kept = std::fs::read_dir(f.home.path(DIR))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.file_name().unwrap().to_string_lossy().starts_with(BROKEN))
            .unwrap();
        let read = |p: &str| std::fs::read_to_string(kept.join(p)).unwrap();
        assert!(read("tasks.db").starts_with("not a database"));
        assert_eq!(read(&format!("old-chats/{CHAT}.jsonl")), "written later\n");
        assert!(read(SETTINGS).starts_with("# later"));
    }

    /// 另一台送來的清單不能寫到備份以外的位置，也不能謊報大小
    #[test]
    fn a_hostile_manifest_is_refused() {
        let f = fixture();
        let good = f.create().unwrap();
        let entry = good.files[SETTINGS].clone();
        for p in [
            "../x",
            "/etc/passwd",
            "claude/../../x",
            "claude//x",
            "claude/./x",
            "claude/",
            "claude",
            "secrets/gitlab-bot-token",
            "build/compose.yml",
            "state/audit/x",
            "state/chats/../tasks.db",
            "state/chats/x.jsonl",
            "state/chats/.jsonl",
            "state/chats/0a/0a.jsonl",
            "State/tasks.db",
            "agents/../settings.json",
            "agents/Main/settings.json",
            "agents/main/hooks.sh",
            "environments/default/x",
            "memory/main/../../x",
            "memory/main/.claude/settings.json",
            "memory/../CLAUDE.md",
            "memory/main/memory/a.sh",
            "a\0b",
        ] {
            let mut m = good.clone();
            m.files.insert(p.into(), entry.clone());
            assert!(m.check().is_err(), "{p:?}");
        }
        type Change = fn(&mut Entry);
        let changes: [Change; 4] = [
            |e| e.size += 1 << 40,
            |e| e.size = 0,
            |e| e.chunks.push("0".repeat(64)),
            |e| e.chunks[0] = "../../../../etc/passwd".into(),
        ];
        for c in changes {
            let mut m = good.clone();
            c(m.files.get_mut(SETTINGS).unwrap());
            assert!(m.check().is_err());
        }
        let mut m = good.clone();
        m.files.remove(TASKS);
        assert!(m.check().is_err());
        assert!(f.b.put_as(&"0".repeat(64), b"x").is_err());
    }

    /// 小幅修改後大部分的塊共用；清除之後，留下的仍讀得回來
    #[test]
    fn unchanged_content_is_shared_and_pruning_keeps_what_is_used() {
        let f = fixture();
        {
            let c = Connection::open(f.home.path(TASKS)).unwrap();
            c.execute_batch(
                "CREATE TABLE big (x); WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000)
                 INSERT INTO big SELECT randomblob(4000) FROM n;",
            )
            .unwrap();
        }
        let a = f.create().unwrap();
        Store::open(&f.home).unwrap().add("second", "", "user").unwrap();
        let b = f.create().unwrap();
        let (x, y) = (a.chunks(), b.chunks());
        let new = y.keys().filter(|c| !x.contains_key(*c)).count();
        assert!(y.len() >= 8 && new <= 3, "{new} of {}", y.len());
        f.b.prune(b.created_ms, 0).unwrap();
        assert_eq!(f.b.list(), [b.created_ms]);
        assert!(b.chunks().iter().all(|(c, n)| f.b.has(c, *n)));
        assert_eq!(f.b.objects().count(), b.chunks().len());
    }

    #[test]
    fn each_day_and_week_keeps_its_last_backup() {
        // 2026-12-29 (週二) 12:00 UTC
        let now = time::days_from_civil(2026, 12, 29) * time::DAY_MS + time::DAY_MS / 2;
        let h = |days: i64, hours: i64| now - days * time::DAY_MS - hours * 3_600_000;
        let all: Vec<Kept> = vec![
            (h(0, 0), false, "a"),
            (h(0, 1), false, "a"),
            (h(0, 2), true, "a"),
            (h(1, 0), false, "a"),
            (h(1, 5), false, "a"),
            (h(6, 0), false, "a"),
            (h(7, 0), false, "a"), // 週二 12-22：那一週最後的是 12-23 (h(6))
            (h(9, 0), false, "a"), // 週日 12-20：那一週的最後一份
            (h(10, 0), false, "a"),
            (h(20, 0), true, "a"),  // 12-09：不是那一週最後的，還原前的也只留 7 天
            (h(17, 0), false, "a"), // 12-12
            (h(22, 0), false, "b"), // 12-07 (週一)：重灌前的最後一份
            (h(23, 0), false, "a"), // 12-06：第五週
        ];
        let want: BTreeSet<i64> = [h(0, 0), h(0, 2), h(1, 0), h(6, 0), h(9, 0), h(17, 0), h(22, 0)].into();
        assert_eq!(keep(&all, now, 0), want);
        // 很久沒有新的：最後一份一直留著
        assert_eq!(keep(&[(5, false, "a"), (9, false, "a")], now, 0), [9].into());
        // 依當地時間分日：台灣 12-30 00:30 與 12-29 23:30 是兩天
        let tw = 8 * 3600;
        let t = time::days_from_civil(2026, 12, 29) * time::DAY_MS + 16 * 3_600_000;
        let two = [(t + 1_800_000, false, "a"), (t - 1_800_000, false, "a")];
        assert_eq!(keep(&two, t + 3_600_000, tw).len(), 2);
        assert_eq!(keep(&two, t + 3_600_000, 0).len(), 1);
    }

    #[test]
    fn times_are_found_by_minute_or_second() {
        let t = 1_800_000_000_000;
        let s = stamp(t);
        assert_eq!(find(&[t, t + 5_000, t + 600_000], &s[..16]), Some(t + 5_000));
        assert_eq!(find(&[t, t + 5_000], &s), Some(t));
        assert_eq!(find(&[t], &s.replace('T', " ")), Some(t));
        assert_eq!(find(&[t], "2026"), None);
    }
}

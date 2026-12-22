//! agent 登記的 repo 的狀態 (WebUI 總覽的 Repo)：只在主機上讀 `.git` 的 `HEAD`、ref、reflog 與 index，
//! 不執行 git (repo 的設定由 agent 寫，git 會依它執行程式，見 docs/tasks.md 的 Repo 的狀態與大小)。
//!
//! 路徑在 agent 可寫的 workspace：每一層都不跟隨 symlink，只讀一般檔案 (另一個 thread、逾時、大小上限)，
//! 讀不到或格式不對時為「不明」。

use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// 推送狀態
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushState {
    /// 目前的分支與 `origin` 的同名分支指向同一個 commit
    Synced,
    /// 與 `origin` 不同 (有沒推送的 commit，或 origin 比較新)
    Diverged,
    /// `origin` 沒有同名的分支 (還沒推送過)
    NoRemote,
    /// HEAD 不在分支上
    Detached,
    /// 讀不到或格式不對
    Unknown,
}

impl PushState {
    pub fn as_str(self) -> &'static str {
        match self {
            PushState::Synced => "synced",
            PushState::Diverged => "diverged",
            PushState::NoRemote => "no_remote",
            PushState::Detached => "detached",
            PushState::Unknown => "unknown",
        }
    }
}

/// 一個 ref 檔、`HEAD`、`packed-refs`、reflog 的大小上限
const MAX_FILE: u64 = 1024 * 1024;
/// index 的大小上限
const MAX_INDEX: u64 = 32 * 1024 * 1024;
/// 比對內容時，一個檔案與一次比對的合計上限 (超過時為不明)
const MAX_HASH_FILE: u64 = 64 * 1024 * 1024;
const MAX_HASH_TOTAL: u64 = 256 * 1024 * 1024;
/// index 的項目上限
const MAX_INDEX_ENTRIES: usize = 200_000;
/// 讀取的 thread 被卡住 (FIFO 等) 時最多同時留幾個；超過時不再讀 (不無限增加 thread)
const MAX_STUCK: usize = 8;

/// `base` 之下的 `rel` (只有一般的路徑段)，每一層都必須是真實目錄 (不是 symlink)
fn real_dir(base: &Path, rel: &Path) -> Option<PathBuf> {
    let mut p = base.to_path_buf();
    if !std::fs::symlink_metadata(&p).ok()?.is_dir() {
        return None;
    }
    for c in rel.components() {
        let Component::Normal(name) = c else {
            return None;
        };
        p.push(name);
        if !std::fs::symlink_metadata(&p).ok()?.is_dir() {
            return None;
        }
    }
    Some(p)
}

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// 讀 ref 等小檔案的 thread 數
static LIGHT: AtomicUsize = AtomicUsize::new(0);
/// 比對內容、計算大小的 thread 數 (與 [`LIGHT`] 分開：重的計算不影響推送狀態)
static HEAVY: AtomicUsize = AtomicUsize::new(0);
/// 比對內容、計算大小最多同時幾個
const MAX_HEAVY: usize = 4;

/// 在另一個 thread 執行 `f`；`pool` 的 thread 已有 `max` 個時不執行 (卡住的 thread 不無限增加)
fn spawn_in<T: Send + 'static>(
    pool: &'static AtomicUsize,
    max: usize,
    f: impl FnOnce() -> T + Send + 'static,
) -> Option<std::sync::mpsc::Receiver<T>> {
    if pool.fetch_add(1, Ordering::SeqCst) >= max {
        pool.fetch_sub(1, Ordering::SeqCst);
        return None;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let v = f();
        pool.fetch_sub(1, Ordering::SeqCst);
        let _ = tx.send(v);
    });
    Some(rx)
}

/// 在另一個 thread 執行 `f`，`timeout` 內沒結束就放棄 (不阻塞 daemon)
fn bounded<T: Send + 'static>(timeout: Duration, f: impl FnOnce() -> Option<T> + Send + 'static) -> Option<T> {
    spawn_in(&LIGHT, MAX_STUCK, f)?.recv_timeout(timeout).ok().flatten()
}

/// 每個 repo 一份的背景計算結果
struct Background<T> {
    done: Mutex<Option<HashMap<PathBuf, (Instant, T)>>>,
    running: Mutex<Option<HashSet<PathBuf>>>,
}

impl<T: Copy + Send + 'static> Background<T> {
    const fn new() -> Self {
        Background {
            done: Mutex::new(None),
            running: Mutex::new(None),
        }
    }

    /// `ttl` 內的結果直接回傳；否則在背景計算 (同一個 repo 同時只算一次)，最多等 `wait`，
    /// 等不到時回傳上一次的結果 (沒有時 `None`)；計算完成時寫入結果，下次讀取用
    fn get(
        &'static self,
        key: PathBuf,
        ttl: Duration,
        wait: Duration,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        let prev = self
            .done
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(|m| m.get(&key).copied()));
        if let Some((at, v)) = prev
            && at.elapsed() < ttl
        {
            return Some(v);
        }
        let stale = prev.map(|(_, v)| v);
        {
            let Ok(mut g) = self.running.lock() else {
                return stale;
            };
            if !g.get_or_insert_with(HashSet::new).insert(key.clone()) {
                return stale;
            }
        }
        let k = key.clone();
        let rx = spawn_in(&HEAVY, MAX_HEAVY, move || {
            let v = f();
            if let Ok(mut g) = self.done.lock() {
                let m = g.get_or_insert_with(HashMap::new);
                // 舊的項目 (已刪除的 repo) 不無限累積
                m.retain(|_, (at, _)| at.elapsed() < ttl * 4);
                m.insert(k.clone(), (Instant::now(), v));
            }
            if let Ok(mut g) = self.running.lock()
                && let Some(s) = g.as_mut()
            {
                s.remove(&k);
            }
            v
        });
        let Some(rx) = rx else {
            if let Ok(mut g) = self.running.lock()
                && let Some(s) = g.as_mut()
            {
                s.remove(&key);
            }
            return stale;
        };
        rx.recv_timeout(wait).ok().or(stale)
    }
}

/// 開一般檔案：開檔前 (lstat) 與開檔後 (fstat) 都必須是同一個一般檔案 (不跟隨 symlink)，大小在 `max` 以內。
/// 兩次檢查之間被換成 FIFO 時 `open` 會阻塞：呼叫端要在 [`bounded`] 裡執行
fn open_file(path: &Path, max: u64) -> Option<(std::fs::File, u64)> {
    let before = std::fs::symlink_metadata(path).ok()?;
    if !before.file_type().is_file() || before.len() > max {
        return None;
    }
    let f = std::fs::File::open(path).ok()?;
    let after = f.metadata().ok()?;
    (after.is_file() && after.len() <= max && same_file(&before, &after)).then_some((f, after.len()))
}

fn read_limited(path: &Path, max: u64) -> Option<Vec<u8>> {
    let path = path.to_path_buf();
    bounded(Duration::from_millis(500), move || {
        let (f, _) = open_file(&path, max)?;
        let mut v = Vec::new();
        f.take(max).read_to_end(&mut v).ok()?;
        Some(v)
    })
}

fn read_small(path: &Path) -> Option<String> {
    String::from_utf8(read_limited(path, MAX_FILE)?).ok()
}

#[cfg(unix)]
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(not(unix))]
fn same_file(_: &std::fs::Metadata, _: &std::fs::Metadata) -> bool {
    false
}

/// 分支名稱 (git 的規則)：沒有控制字元、空白與 `~^:?*[\`，不含 `..`、`//`、`@{`，每一段不以 `.` 開頭、
/// 不以 `.lock` 結尾，不以 `/`、`-` 開頭
fn valid_branch(b: &str) -> bool {
    (1..=200).contains(&b.len())
        && !b.starts_with(['/', '-'])
        && !b.ends_with(['/', '.'])
        && !b.contains("..")
        && !b.contains("//")
        && !b.contains("@{")
        && b != "@"
        && b.split('/').all(|seg| !seg.starts_with('.') && !seg.ends_with(".lock"))
        && !b.bytes().any(|c| c < 0x20 || c == 0x7f || b" ~^:?*[\\".contains(&c))
}

fn valid_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

/// ref (`refs/heads/x`) 指向的 commit：先看 loose ref，再看 `packed-refs`
fn resolve(git: &Path, name: &str) -> Option<String> {
    let loose =
        real_dir(git, Path::new(name).parent()?).and_then(|d| read_small(&d.join(Path::new(name).file_name()?)));
    if let Some(s) = loose {
        let oid = s.trim();
        return valid_oid(oid).then(|| oid.to_string());
    }
    let packed = read_small(&git.join("packed-refs"))?;
    packed.lines().find_map(|l| {
        let (oid, r) = l.split_once(' ')?;
        (r == name && valid_oid(oid)).then(|| oid.to_string())
    })
}

/// 計算大小最多看幾個項目 (檔案與目錄)：超過時為「不明」(agent 的 repo 可能有很大的 node_modules)
const MAX_ENTRIES: u64 = 200_000;
/// 大小的快取時間
const SIZE_TTL: Duration = Duration::from_secs(300);

/// 目錄的大小 (一般檔案，不跟隨 symlink，最多 32 層)；項目超過 `budget` 時為 `None`
fn tree_size(p: &Path, depth: usize, budget: &mut u64) -> Option<u64> {
    // 進入前再確認是真實目錄 (列出之後被換成 symlink 時不算)
    if depth > 32 || !std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()) {
        return Some(0);
    }
    let mut sum = 0u64;
    for e in std::fs::read_dir(p).ok()?.flatten() {
        *budget = budget.checked_sub(1)?;
        sum = sum.saturating_add(match e.file_type() {
            Ok(t) if t.is_dir() => tree_size(&e.path(), depth + 1, budget)?,
            Ok(t) if t.is_file() => e.metadata().map(|m| m.len()).unwrap_or(0),
            _ => 0,
        });
    }
    Some(sum)
}

/// `workspace/<agent>/<rel>` 的大小 (bytes)：路徑的每一層都必須是真實目錄；在背景計算，結果快取 [`SIZE_TTL`]，
/// 最多等 `wait`；讀不到、項目太多或還沒算好時為 `None`
pub fn repo_size(workspace: &Path, agent: &str, rel: &str, wait: Duration) -> Option<u64> {
    static SIZES: Background<Option<u64>> = Background::new();
    let repo = real_dir(workspace, &Path::new(agent).join(rel))?;
    let r = repo.clone();
    SIZES
        .get(repo, SIZE_TTL, wait, move || {
            let mut budget = MAX_ENTRIES;
            tree_size(&r, 0, &mut budget)
        })
        .flatten()
}

/// 目前的分支與兩個 commit (本地、origin)
struct Refs {
    git: PathBuf,
    branch: String,
    local: String,
    remote: Option<String>,
}

/// `HEAD` 與 ref：`Err` 為推送狀態已確定 (分離的 HEAD、不明)
fn refs(repo: &Path) -> Result<Refs, PushState> {
    let git = real_dir(repo, Path::new(".git")).ok_or(PushState::Unknown)?;
    let head = read_small(&git.join("HEAD")).ok_or(PushState::Unknown)?;
    let head = head.trim();
    let Some(branch) = head.strip_prefix("ref: refs/heads/") else {
        return Err(if valid_oid(head) {
            PushState::Detached
        } else {
            PushState::Unknown
        });
    };
    if !valid_branch(branch) {
        return Err(PushState::Unknown);
    }
    let local = resolve(&git, &format!("refs/heads/{branch}")).ok_or(PushState::Unknown)?;
    let remote = resolve(&git, &format!("refs/remotes/origin/{branch}"));
    Ok(Refs {
        branch: branch.to_string(),
        git,
        local,
        remote,
    })
}

fn push_of(r: &Refs) -> PushState {
    match &r.remote {
        None => PushState::NoRemote,
        Some(remote) if *remote == r.local => PushState::Synced,
        Some(_) => PushState::Diverged,
    }
}

/// `workspace/<agent>/<rel>` 的推送狀態
pub fn push_state(workspace: &Path, agent: &str, rel: &str) -> PushState {
    let Some(repo) = real_dir(workspace, &Path::new(agent).join(rel)) else {
        return PushState::Unknown;
    };
    refs(&repo).map_or_else(|s| s, |r| push_of(&r))
}

/// 未推送的 commit 數：從分支的 reflog 由新到舊，沿著 `commit` 的紀錄走到 origin 的 commit
/// (amend 換掉的 commit 不在歷史上：不算，origin 指向它時為 `None`)。
/// 中間有其他操作 (reset、rebase、pull 等)、origin 比較新或 reflog 讀不到時為 `None`
fn ahead(r: &Refs) -> Option<u32> {
    let remote = r.remote.as_deref()?;
    let name = Path::new("logs/refs/heads").join(&r.branch);
    let log = read_small(&real_dir(&r.git, name.parent()?)?.join(name.file_name()?))?;
    let mut cur = r.local.as_str();
    let mut n = 0u32;
    // 目前的 `cur` 是被 amend 換掉的 commit (不在分支的歷史上)
    let mut replaced = false;
    for line in log.lines().rev() {
        if cur == remote {
            return (!replaced).then_some(n);
        }
        let (head, msg) = line.split_once('\t')?;
        let mut f = head.split(' ');
        let (old, new) = (f.next()?, f.next()?);
        if new != cur || !valid_oid(old) {
            return None;
        }
        // merge commit 會帶進其他分支的 commit，數量算不出來
        let amend = msg.starts_with("commit (amend):");
        if !amend && !msg.starts_with("commit:") && !msg.starts_with("commit (initial):") {
            return None;
        }
        if !replaced {
            n = n.checked_add(1)?;
        }
        replaced = amend;
        cur = old;
    }
    (cur == remote && !replaced).then_some(n)
}

/// SHA-1 (FIPS 180-4)：只用來比對 git 的 blob id (不做安全用途)
struct Sha1 {
    h: [u32; 5],
    buf: Vec<u8>,
    len: u64,
}

impl Sha1 {
    fn new() -> Self {
        Sha1 {
            h: [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0],
            buf: Vec::with_capacity(64),
            len: 0,
        }
    }

    fn block(&mut self, b: &[u8]) {
        let mut w = [0u32; 80];
        for (i, c) in b.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*c);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut bb, mut c, mut d, mut e] = self.h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((bb & c) | (!bb & d), 0x5A82_7999),
                20..=39 => (bb ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((bb & c) | (bb & d) | (c & d), 0x8F1B_BCDC),
                _ => (bb ^ c ^ d, 0xCA62_C1D6),
            };
            let t = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*wi);
            e = d;
            d = c;
            c = bb.rotate_left(30);
            bb = a;
            a = t;
        }
        for (h, v) in self.h.iter_mut().zip([a, bb, c, d, e]) {
            *h = h.wrapping_add(v);
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.len = self.len.wrapping_add(data.len() as u64);
        if !self.buf.is_empty() {
            let take = (64 - self.buf.len()).min(data.len());
            self.buf.extend_from_slice(&data[..take]);
            data = &data[take..];
            if self.buf.len() == 64 {
                let b = std::mem::take(&mut self.buf);
                self.block(&b);
            }
        }
        let (chunks, rest) = data.as_chunks::<64>();
        for c in chunks {
            self.block(c);
        }
        self.buf.extend_from_slice(rest);
    }

    fn finish(mut self) -> Vec<u8> {
        let bits = self.len.wrapping_mul(8);
        self.update(&[0x80]);
        while self.buf.len() != 56 {
            self.update(&[0]);
        }
        self.update(&bits.to_be_bytes());
        self.h.iter().flat_map(|h| h.to_be_bytes()).collect()
    }
}

/// blob id 的雜湊 (repo 的 object format：SHA-1 或 SHA-256)
enum Hasher {
    Sha1(Sha1),
    Sha256(sha2::Sha256),
}

impl Hasher {
    fn new(sha256: bool) -> Self {
        if sha256 {
            use sha2::Digest;
            Hasher::Sha256(sha2::Sha256::new())
        } else {
            Hasher::Sha1(Sha1::new())
        }
    }

    fn update(&mut self, b: &[u8]) {
        match self {
            Hasher::Sha1(h) => h.update(b),
            Hasher::Sha256(h) => sha2::Digest::update(h, b),
        }
    }

    fn finish(self) -> Vec<u8> {
        match self {
            Hasher::Sha1(h) => h.finish(),
            Hasher::Sha256(h) => sha2::Digest::finalize(h).to_vec(),
        }
    }
}

/// index 的一個項目 (比對需要的欄位)
#[derive(Debug, PartialEq, Eq)]
struct Entry {
    mtime: (u32, u32),
    mode: u32,
    size: u32,
    oid: Vec<u8>,
    /// 0 以外為合併衝突
    stage: u16,
    /// assume-valid 或 skip-worktree：git 不比對
    skip: bool,
    path: Vec<u8>,
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

/// git 的 index (版本 2、3、4) 的項目與項目之後的位置 (延伸資料從這裡開始)；格式不對時為 `None`
fn parse_index(b: &[u8], oid_len: usize) -> Option<(Vec<Entry>, usize)> {
    if b.get(..4)? != b"DIRC" {
        return None;
    }
    let version = be32(b, 4)?;
    let count = usize::try_from(be32(b, 8)?).ok()?;
    if !(2..=4).contains(&version) || count > MAX_INDEX_ENTRIES {
        return None;
    }
    let mut at = 12;
    let mut out: Vec<Entry> = Vec::with_capacity(count);
    for _ in 0..count {
        let start = at;
        let mtime = (be32(b, at + 8)?, be32(b, at + 12)?);
        let mode = be32(b, at + 24)?;
        let size = be32(b, at + 36)?;
        let oid = b.get(at + 40..at + 40 + oid_len)?.to_vec();
        at += 40 + oid_len;
        let flags = be16(b, at)?;
        at += 2;
        let mut skip = flags & 0x8000 != 0;
        if flags & 0x4000 != 0 {
            if version < 3 {
                return None;
            }
            skip |= be16(b, at)? & 0x4000 != 0;
            at += 2;
        }
        let path = if version == 4 {
            // 前一個路徑去掉尾端 n 個位元組，再接上這次的 (varint 的 n)
            let mut n: usize = 0;
            loop {
                let c = *b.get(at)?;
                at += 1;
                n = n.checked_mul(128)?.checked_add(usize::from(c & 0x7f))?;
                if c & 0x80 == 0 {
                    break;
                }
                n = n.checked_add(1)?;
            }
            let prev = out.last().map_or(&[][..], |e| e.path.as_slice());
            let keep = prev.len().checked_sub(n)?;
            let end = at + b.get(at..)?.iter().position(|&c| c == 0)?;
            let mut p = prev[..keep].to_vec();
            p.extend_from_slice(&b[at..end]);
            at = end + 1;
            p
        } else {
            let end = at + b.get(at..)?.iter().position(|&c| c == 0)?;
            let p = b[at..end].to_vec();
            // 項目補 NUL 到 8 的倍數 (至少一個)
            at = start + (end - start + 8) / 8 * 8;
            p
        };
        out.push(Entry {
            mtime,
            mode,
            size,
            oid,
            stage: (flags >> 12) & 3,
            skip,
            path,
        });
    }
    Some((out, at))
}

/// index 有沒有 git 定為必要的延伸 (名稱不是大寫開頭：split index 的 `link`、sparse index 的 `sdir`)：
/// 看不懂時項目不完整，不能比對；格式不對時為 `None`
fn required_extension(b: &[u8], mut at: usize, oid_len: usize) -> Option<bool> {
    let end = b.len().checked_sub(oid_len)?;
    while at + 8 <= end {
        if !b[at].is_ascii_uppercase() {
            return Some(true);
        }
        at = at
            .checked_add(8)?
            .checked_add(usize::try_from(be32(b, at + 4)?).ok()?)?;
    }
    (at <= end).then_some(false)
}

/// index 的 cache-tree 延伸 (`TREE`) 的根是否有效：`git add` 等改了 index 而還沒寫成 tree 時失效 (-1)；
/// 沒有這個延伸時為 `None`
fn cache_tree_valid(b: &[u8], mut at: usize, oid_len: usize) -> Option<bool> {
    let end = b.len().checked_sub(oid_len)?;
    while at + 8 <= end {
        let sig = b.get(at..at + 4)?;
        let size = usize::try_from(be32(b, at + 4)?).ok()?;
        let data = b.get(at + 8..at.checked_add(8)?.checked_add(size)?)?;
        if sig == b"TREE" {
            // 根的項目：空的路徑、NUL、項目數 (ASCII，-1 為失效)、空白
            let (path, rest) = data.split_at(data.iter().position(|&c| c == 0)?);
            if !path.is_empty() {
                return None;
            }
            let count = rest.get(1..)?.split(|&c| c == b' ').next()?;
            return Some(count != b"-1");
        }
        at += 8 + size;
    }
    None
}

/// `.gitignore` 的一條規則 (`base`：所在目錄的相對路徑，結尾有 `/`；根目錄為空)
#[derive(Debug)]
struct Rule {
    pat: Vec<u8>,
    neg: bool,
    dir_only: bool,
    /// 含 `/`：對所在目錄的相對路徑比對；否則只比對名稱
    anchored: bool,
    base: Vec<u8>,
}

/// 一條規則與一個樣式的長度上限 (超過的忽略)
const MAX_RULE: usize = 512;
/// 一個 ignore 檔最多幾條規則
const MAX_RULES: usize = 2000;

fn parse_ignore(text: &[u8], base: &[u8]) -> Vec<Rule> {
    text.split(|&c| c == b'\n')
        .filter_map(|l| {
            let mut l = l.strip_suffix(b"\r").unwrap_or(l);
            // 結尾的空白去掉 (以 \ 跳脫的保留)
            while l.ends_with(b" ") && !l.ends_with(b"\\ ") {
                l = &l[..l.len() - 1];
            }
            if l.is_empty() || l[0] == b'#' || l.len() > MAX_RULE {
                return None;
            }
            let (neg, l) = match l.strip_prefix(b"!") {
                Some(r) => (true, r),
                None => (false, l),
            };
            let l = l
                .strip_prefix(b"\\")
                .filter(|r| r.starts_with(b"!") || r.starts_with(b"#"))
                .unwrap_or(l);
            let (dir_only, l) = match l.strip_suffix(b"/") {
                Some(r) => (true, r),
                None => (false, l),
            };
            let anchored = l.contains(&b'/');
            let pat = l.strip_prefix(b"/").unwrap_or(l).to_vec();
            (!pat.is_empty()).then(|| Rule {
                pat,
                neg,
                dir_only,
                anchored,
                base: base.to_vec(),
            })
        })
        .take(MAX_RULES)
        .collect()
}

/// 萬用字元的比對 (`*`、`?`、`[...]`、`**`、`\` 跳脫；`*` 與 `?` 不跨過 `/`)；步數用完時為不符
fn glob(p: &[u8], s: &[u8], steps: &mut u32) -> bool {
    glob_at(p, s, true, steps)
}

/// `seg`：`p` 是否在路徑段的開頭 (`**` 只在段首才跨目錄，其他位置當成一般的 `*`)
fn glob_at(p: &[u8], s: &[u8], seg: bool, steps: &mut u32) -> bool {
    if *steps == 0 {
        return false;
    }
    *steps -= 1;
    match p.first() {
        None => s.is_empty(),
        // `**/` 跨目錄 (與 git 相同：`x**/k` 先比對字面的 `x`，剩下的 `**/k` 跨目錄)；結尾的 `**` 只在段首
        Some(b'*') if p.starts_with(b"**") && ((seg && p.len() == 2) || p.get(2) == Some(&b'/')) => {
            if p.len() == 2 {
                return true;
            }
            // `**/`：零或多層目錄
            (0..=s.len()).any(|i| (i == 0 || s[i - 1] == b'/') && glob_at(&p[3..], &s[i..], true, steps))
        }
        Some(b'*') => {
            // 連續的 `*` (段首以外) 與一個 `*` 相同
            let rest = &p[p.iter().take_while(|&&c| c == b'*').count()..];
            for i in 0..=s.len() {
                if glob_at(rest, &s[i..], false, steps) {
                    return true;
                }
                if *steps == 0 || (i < s.len() && s[i] == b'/') {
                    break;
                }
            }
            false
        }
        Some(b'?') => s.first().is_some_and(|&c| c != b'/') && glob_at(&p[1..], &s[1..], false, steps),
        Some(b'[') => match class(&p[1..], s.first().copied()) {
            Some((ok, used)) => ok && glob_at(&p[1 + used..], &s[1..], false, steps),
            // 沒有結尾的 `]`：當成一般字元
            None => s.first() == Some(&b'[') && glob_at(&p[1..], &s[1..], false, steps),
        },
        Some(b'\\') if p.len() > 1 => s.first() == Some(&p[1]) && glob_at(&p[2..], &s[1..], false, steps),
        Some(&c) => s.first() == Some(&c) && glob_at(&p[1..], &s[1..], c == b'/', steps),
    }
}

/// `[...]` (從 `[` 之後開始)：(是否符合, 用掉的位元組數，含 `]`)；格式不完整時為 `None`
fn class(p: &[u8], c: Option<u8>) -> Option<(bool, usize)> {
    let c = c.filter(|&c| c != b'/');
    let (neg, start) = match p.first() {
        Some(b'!' | b'^') => (true, 1),
        _ => (false, 0),
    };
    let mut i = start;
    let mut hit = false;
    loop {
        let a = *p.get(i)?;
        if a == b']' && i > start {
            break;
        }
        // POSIX 的字元類別 (`[:alpha:]` 等)
        if a == b'['
            && p.get(i + 1) == Some(&b':')
            && let Some(len) = p[i + 2..].windows(2).position(|w| w == b":]")
        {
            let name = &p[i + 2..i + 2 + len];
            hit |= c.is_some_and(|c| match name {
                b"alpha" => c.is_ascii_alphabetic(),
                b"digit" => c.is_ascii_digit(),
                b"alnum" => c.is_ascii_alphanumeric(),
                b"upper" => c.is_ascii_uppercase(),
                b"lower" => c.is_ascii_lowercase(),
                b"space" => c.is_ascii_whitespace(),
                b"punct" => c.is_ascii_punctuation(),
                b"xdigit" => c.is_ascii_hexdigit(),
                b"blank" => c == b' ' || c == b'\t',
                b"cntrl" => c.is_ascii_control(),
                b"print" => (0x20..0x7f).contains(&c),
                b"graph" => c.is_ascii_graphic(),
                _ => false,
            });
            i += len + 4;
            continue;
        }
        if p.get(i + 1) == Some(&b'-') && p.get(i + 2).is_some_and(|&b| b != b']') {
            let b = p[i + 2];
            hit |= c.is_some_and(|c| a <= c && c <= b);
            i += 3;
        } else {
            hit |= c == Some(a);
            i += 1;
        }
    }
    Some((c.is_some() && hit != neg, i + 1))
}

/// `rel` (相對於 repo 的路徑) 是否被忽略：最後一條符合的規則決定。`steps` 為整次走訪共用的步數，
/// 用完時為 `None` (病態的規則不讓主機一直算下去)
fn ignored(rules: &[Rule], rel: &[u8], is_dir: bool, steps: &mut u32) -> Option<bool> {
    let name = rel.rsplit(|&c| c == b'/').next().unwrap_or(rel);
    for r in rules.iter().rev() {
        if r.dir_only && !is_dir {
            continue;
        }
        let Some(sub) = rel.strip_prefix(r.base.as_slice()) else {
            continue;
        };
        let hit = glob(&r.pat, if r.anchored { sub } else { name }, steps);
        if *steps == 0 {
            return None;
        }
        if hit {
            return Some(!r.neg);
        }
    }
    Some(false)
}

/// 比對 `.gitignore` 的步數上限 (整次走訪)
const MAX_GLOB_STEPS: u32 = 20_000_000;
/// 走訪工作目錄的深度上限
const MAX_DEPTH: usize = 32;
/// 比對未提交變更的時間上限 (超過為不明)
const DIRTY_DEADLINE: Duration = Duration::from_secs(2);

/// 工作目錄有沒有 git 會列為「未追蹤」的檔案：不在 index、也沒有被 `.gitignore`、`.git/info/exclude` 忽略。
/// 不跟隨 symlink (symlink 本身算一個檔案)；被忽略的目錄不進入；項目超過上限時為 `None`
#[cfg(unix)]
fn untracked(repo: &Path, git: &Path, tracked: &HashSet<&[u8]>, until: Instant) -> Option<bool> {
    use std::os::unix::ffi::OsStrExt;
    let read_rules = |p: &Path, base: &[u8]| {
        open_file(p, MAX_FILE)
            .and_then(|(mut f, _)| {
                let mut v = Vec::new();
                f.read_to_end(&mut v).ok().map(|_| v)
            })
            .map(|t| parse_ignore(&t, base))
            .unwrap_or_default()
    };
    // agent 容器的 core.excludesFile 預設排除 .DS_Store (entrypoint.sh)，順位最低
    let mut rules = parse_ignore(b".DS_Store", b"");
    if let Some(d) = real_dir(git, Path::new("info")) {
        rules.extend(read_rules(&d.join("exclude"), b""));
    }
    struct Walk<'a> {
        entries: u64,
        steps: u32,
        until: Instant,
        tracked: &'a HashSet<&'a [u8]>,
    }
    let mut w = Walk {
        entries: MAX_ENTRIES,
        steps: MAX_GLOB_STEPS,
        until,
        tracked,
    };
    // 目錄、相對路徑 (結尾有 /，根為空)、深度
    fn walk(
        dir: &Path,
        rel: &[u8],
        depth: usize,
        rules: &mut Vec<Rule>,
        w: &mut Walk,
        read_rules: &dyn Fn(&Path, &[u8]) -> Vec<Rule>,
    ) -> Option<bool> {
        if depth > MAX_DEPTH || Instant::now() > w.until {
            return None;
        }
        // 進入前再確認是真實目錄 (不跟隨 symlink)
        if !std::fs::symlink_metadata(dir).ok()?.is_dir() {
            return Some(false);
        }
        let before = rules.len();
        rules.extend(read_rules(&dir.join(".gitignore"), rel));
        let mut found = false;
        for e in std::fs::read_dir(dir).ok()?.flatten() {
            w.entries = w.entries.checked_sub(1)?;
            let name = e.file_name();
            let name = name.as_bytes();
            if name.eq_ignore_ascii_case(b".git") {
                continue;
            }
            let Ok(t) = e.file_type() else { continue };
            let mut path = rel.to_vec();
            path.extend_from_slice(name);
            if t.is_dir() {
                // 已登記的 submodule (index 裡的 gitlink)：由它自己的 repo 管
                if w.tracked.contains(path.as_slice()) || ignored(rules, &path, true, &mut w.steps)? {
                    continue;
                }
                // 巢狀的 repo (有 .git) 由它自己管：git 只列出目錄本身
                if std::fs::symlink_metadata(e.path().join(".git")).is_ok() {
                    found = true;
                    break;
                }
                path.push(b'/');
                if walk(&e.path(), &path, depth + 1, rules, w, read_rules)? {
                    found = true;
                    break;
                }
            } else if (t.is_file() || t.is_symlink())
                && !w.tracked.contains(path.as_slice())
                && !ignored(rules, &path, false, &mut w.steps)?
            {
                found = true;
                break;
            }
        }
        rules.truncate(before);
        Some(found)
    }
    walk(repo, b"", 0, &mut rules, &mut w, &read_rules)
}

/// index 的路徑：只有一般的路徑段，不含 `.git`
fn entry_path(p: &[u8]) -> Option<PathBuf> {
    let s = std::str::from_utf8(p).ok()?;
    if s.is_empty() || s.starts_with("./") || s.contains("/./") || s.ends_with("/.") || s.contains("//") {
        return None;
    }
    let path = Path::new(s);
    path.components()
        .all(|c| matches!(c, Component::Normal(n) if !n.eq_ignore_ascii_case(".git")))
        .then(|| path.to_path_buf())
}

/// 工作目錄的檔案與 index 的項目是否不同：先比 stat (大小、修改時間)，不同時比內容的雜湊；
/// `None` 為讀不到或超過上限
#[cfg(unix)]
fn changed(
    repo: &Path,
    e: &Entry,
    index_mtime: (u32, u32),
    sha256: bool,
    filemode: bool,
    budget: &mut u64,
    dirs: &mut std::collections::HashSet<PathBuf>,
) -> Option<bool> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let rel = entry_path(&e.path)?;
    if let Some(parent) = rel.parent().filter(|p| !p.as_os_str().is_empty())
        && !dirs.contains(parent)
    {
        if real_dir(repo, parent).is_none() {
            // 上層不是目錄 (被刪除或換成 symlink)：檔案不在了
            return Some(true);
        }
        dirs.insert(parent.to_path_buf());
    }
    let path = repo.join(&rel);
    let Ok(m) = std::fs::symlink_metadata(&path) else {
        return Some(true);
    };
    let kind = e.mode & 0o170000;
    let link = m.file_type().is_symlink();
    match kind {
        0o100000 if !m.file_type().is_file() => return Some(true),
        0o100000 if filemode && (e.mode & 0o111 != 0) != (m.permissions().mode() & 0o111 != 0) => {
            return Some(true);
        }
        0o120000 if !link => return Some(true),
        0o100000 | 0o120000 => {}
        _ => return None,
    }
    if m.len() as u32 != e.size {
        return Some(true);
    }
    let mtime = (m.mtime() as u32, m.mtime_nsec() as u32);
    // 修改時間相同且早於 index 的寫入時間：與 git 相同視為沒變 (同一秒內寫入的「racy」項目要比內容)
    if mtime == e.mtime && mtime < index_mtime {
        return Some(false);
    }
    let len = m.len();
    *budget = budget.checked_sub(len)?;
    let mut h = Hasher::new(sha256);
    h.update(format!("blob {len}\0").as_bytes());
    if link {
        use std::os::unix::ffi::OsStrExt;
        let target = std::fs::read_link(&path).ok()?;
        let t = target.as_os_str().as_bytes();
        if t.len() as u64 != len {
            return Some(true);
        }
        h.update(t);
    } else {
        let (mut f, size) = open_file(&path, MAX_HASH_FILE)?;
        if size != len {
            return Some(true);
        }
        let mut buf = vec![0u8; 64 * 1024];
        let mut read = 0u64;
        loop {
            let n = f.read(&mut buf).ok()?;
            if n == 0 {
                break;
            }
            read += n as u64;
            if read > len {
                return Some(true);
            }
            h.update(&buf[..n]);
        }
        if read != len {
            return Some(true);
        }
    }
    Some(h.finish() != e.oid)
}

/// 未提交的變更
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dirty {
    Clean,
    /// 已追蹤的檔案與 index 不同、合併衝突、未追蹤的檔案
    Changed,
    /// 工作目錄與 index 相同，但 index 改過還沒寫成 tree (cache-tree 失效)：可能有只加進 index 的變更
    /// (加進後又還原也會這樣，到下次 commit 為止)
    IndexOnly,
}

/// 有沒有未提交的變更：已追蹤的檔案與 index 不同、未追蹤的檔案、只加進 index 的變更 (cache-tree 失效)
#[cfg(unix)]
fn dirty(repo: &Path, git: &Path) -> Option<Dirty> {
    let until = Instant::now() + DIRTY_DEADLINE;
    use std::os::unix::fs::MetadataExt;
    let config = read_small(&git.join("config")).unwrap_or_default();
    let setting = |key: &str, value: &str| {
        config.lines().any(|l| {
            let l: String = l
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
                .to_ascii_lowercase();
            l == format!("{key}={value}")
        })
    };
    let sha256 = setting("objectformat", "sha256");
    // core.fileMode = false：與 git 相同不比對執行權限
    let filemode = !setting("filemode", "false");
    let index_path = git.join("index");
    let meta = std::fs::symlink_metadata(&index_path).ok()?;
    let index_mtime = (meta.mtime() as u32, meta.mtime_nsec() as u32);
    let oid_len = if sha256 { 32 } else { 20 };
    let raw = read_limited(&index_path, MAX_INDEX)?;
    let (entries, end) = parse_index(&raw, oid_len)?;
    if required_extension(&raw, end, oid_len)? {
        return None;
    }
    let mut budget = MAX_HASH_TOTAL;
    let mut dirs = std::collections::HashSet::new();
    for e in &entries {
        if e.stage != 0 {
            return Some(Dirty::Changed);
        }
        if e.skip || e.mode & 0o170000 == 0o160000 {
            continue;
        }
        if Instant::now() > until {
            return None;
        }
        if changed(repo, e, index_mtime, sha256, filemode, &mut budget, &mut dirs)? {
            return Some(Dirty::Changed);
        }
    }
    let tracked: HashSet<&[u8]> = entries.iter().map(|e| e.path.as_slice()).collect();
    if untracked(repo, git, &tracked, until)? {
        return Some(Dirty::Changed);
    }
    // 只加進 index、還沒 commit 的變更：cache-tree 失效
    Some(if cache_tree_valid(&raw, end, oid_len) == Some(false) {
        Dirty::IndexOnly
    } else {
        Dirty::Clean
    })
}

#[cfg(not(unix))]
fn dirty(_: &Path, _: &Path) -> Option<Dirty> {
    None
}

/// repo 的狀態
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepoStatus {
    pub push: PushState,
    /// 未推送的 commit 數 (見 [`ahead`])
    pub ahead: Option<u32>,
    /// 未提交的變更 (見 [`dirty`])
    pub dirty: Option<Dirty>,
    /// 最後更新 (`.git` 的 `index`、`HEAD`、`logs/HEAD` 中最新的修改時間，epoch 毫秒；不跟隨 symlink)
    pub updated_ms: Option<u64>,
}

/// 未提交變更的快取時間
const DIRTY_TTL: Duration = Duration::from_secs(30);

/// `workspace/<agent>/<rel>` 的狀態：推送狀態與未推送的 commit 數每次讀；未提交的變更在背景比對，
/// 結果快取 [`DIRTY_TTL`]，最多等 `wait` (等不到時用上一次的結果)
pub fn status(workspace: &Path, agent: &str, rel: &str, wait: Duration) -> RepoStatus {
    static DIRTY: Background<Option<Dirty>> = Background::new();
    let Some(repo) = real_dir(workspace, &Path::new(agent).join(rel)) else {
        return RepoStatus {
            push: PushState::Unknown,
            ahead: None,
            dirty: None,
            updated_ms: None,
        };
    };
    let (push, ahead) = match refs(&repo) {
        Err(push) => (push, None),
        Ok(r) => {
            let push = push_of(&r);
            (push, if push == PushState::Synced { Some(0) } else { ahead(&r) })
        }
    };
    // 不在分支上 (detached) 時也比對未提交的變更
    let dirty = match (push, real_dir(&repo, Path::new(".git"))) {
        (PushState::Unknown, _) | (_, None) => None,
        (_, Some(git)) => {
            let repo2 = repo.clone();
            DIRTY
                .get(repo.clone(), DIRTY_TTL, wait, move || dirty(&repo2, &git))
                .flatten()
        }
    };
    let updated_ms = real_dir(&repo, Path::new(".git")).and_then(|git| {
        // logs 也不跟隨 symlink (每一層都是真實目錄)
        let logs = real_dir(&git, Path::new("logs")).map(|d| d.join("HEAD"));
        [Some(git.join("index")), Some(git.join("HEAD")), logs]
            .into_iter()
            .flatten()
            .filter_map(|f| std::fs::symlink_metadata(f).ok())
            .filter(|m| m.is_file())
            .filter_map(|m| m.modified().ok())
            .filter_map(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .max()
    });
    RepoStatus {
        push,
        ahead,
        dirty,
        updated_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "1111111111111111111111111111111111111111";
    const B: &str = "2222222222222222222222222222222222222222";

    fn repo(ws: &Path, head: &str, refs: &[(&str, &str)], packed: &str) -> PathBuf {
        let r = ws.join("main/work/app");
        let git = r.join(".git");
        std::fs::create_dir_all(&git).unwrap();
        std::fs::write(git.join("HEAD"), head).unwrap();
        for (name, oid) in refs {
            let p = git.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, format!("{oid}\n")).unwrap();
        }
        if !packed.is_empty() {
            std::fs::write(git.join("packed-refs"), packed).unwrap();
        }
        r
    }

    /// 大小：只算一般檔案、不跟隨 symlink (指到外面的大檔案不算)；repo 本身是 symlink 時為 None
    #[test]
    #[cfg(unix)]
    fn repo_size_counts_regular_files_only() {
        let t = tempfile::tempdir().unwrap();
        let ws = t.path().join("ws");
        let r = ws.join("main/work/app");
        std::fs::create_dir_all(r.join("src/deep")).unwrap();
        std::fs::write(r.join("a"), vec![0u8; 1000]).unwrap();
        std::fs::write(r.join("src/deep/b"), vec![0u8; 234]).unwrap();
        let big = t.path().join("big");
        std::fs::write(&big, vec![0u8; 50_000]).unwrap();
        std::os::unix::fs::symlink(&big, r.join("link")).unwrap();
        std::os::unix::fs::symlink(t.path(), r.join("dirlink")).unwrap();
        assert_eq!(repo_size(&ws, "main", "work/app", Duration::from_secs(5)), Some(1234));
        std::os::unix::fs::symlink(&r, ws.join("main/alias")).unwrap();
        assert_eq!(repo_size(&ws, "main", "alias", Duration::from_secs(5)), None);
        assert_eq!(repo_size(&ws, "main", "../../big", Duration::from_secs(5)), None);
        // 項目太多：不明
        let mut budget = 2;
        assert_eq!(tree_size(&r, 0, &mut budget), None);
    }

    /// loose ref、packed-refs、沒有遠端、分離的 HEAD、相同與不同
    #[test]
    fn push_state_reads_refs_only() {
        type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], String, PushState);
        let cases: [Case; 6] = [
            (
                "ref: refs/heads/main\n",
                &[("refs/heads/main", A), ("refs/remotes/origin/main", A)],
                String::new(),
                PushState::Synced,
            ),
            (
                "ref: refs/heads/main\n",
                &[("refs/heads/main", A), ("refs/remotes/origin/main", B)],
                String::new(),
                PushState::Diverged,
            ),
            (
                "ref: refs/heads/uran/fix\n",
                &[("refs/heads/uran/fix", A)],
                String::new(),
                PushState::NoRemote,
            ),
            (
                "ref: refs/heads/main\n",
                &[],
                format!("# pack-refs with: peeled\n{A} refs/heads/main\n{A} refs/remotes/origin/main\n"),
                PushState::Synced,
            ),
            (&format!("{A}\n"), &[], String::new(), PushState::Detached),
            (
                "ref: refs/heads/main\n",
                &[("refs/heads/main", "not-an-oid")],
                String::new(),
                PushState::Unknown,
            ),
        ];
        for (head, refs, packed, want) in cases {
            let t = tempfile::tempdir().unwrap();
            repo(t.path(), head, refs, &packed);
            assert_eq!(push_state(t.path(), "main", "work/app"), want, "{head} {refs:?}");
        }
    }

    /// 繞過：路徑穿越、symlink (repo、.git、refs 的目錄、ref 檔)、FIFO (不阻塞)、過大的檔案、奇怪的分支名稱
    #[test]
    #[cfg(unix)]
    fn push_state_does_not_follow_symlinks_or_block() {
        use std::os::unix::fs::symlink;
        let t = tempfile::tempdir().unwrap();
        let ws = t.path().join("ws");
        let outside = t.path().join("outside");
        repo(
            &outside,
            "ref: refs/heads/main\n",
            &[("refs/heads/main", A), ("refs/remotes/origin/main", A)],
            "",
        );
        let src = outside.join("main/work/app");
        // 穿越
        std::fs::create_dir_all(ws.join("main")).unwrap();
        assert_eq!(
            push_state(&ws, "main", "../../outside/main/work/app"),
            PushState::Unknown
        );
        assert_eq!(push_state(&ws, "main", "/etc"), PushState::Unknown);
        // repo 本身、.git 是 symlink
        symlink(&src, ws.join("main/link")).unwrap();
        assert_eq!(push_state(&ws, "main", "link"), PushState::Unknown);
        std::fs::create_dir_all(ws.join("main/r2")).unwrap();
        symlink(src.join(".git"), ws.join("main/r2/.git")).unwrap();
        assert_eq!(push_state(&ws, "main", "r2"), PushState::Unknown);
        // HEAD、ref 檔是 symlink
        let r3 = repo(
            &ws.join("x"),
            "ref: refs/heads/main\n",
            &[("refs/remotes/origin/main", A)],
            "",
        );
        std::fs::remove_file(r3.join(".git/HEAD")).ok();
        symlink(src.join(".git/HEAD"), r3.join(".git/HEAD")).unwrap();
        assert_eq!(push_state(&ws.join("x"), "main", "work/app"), PushState::Unknown);
        let r4 = repo(
            &ws.join("y"),
            "ref: refs/heads/main\n",
            &[("refs/remotes/origin/main", A)],
            "",
        );
        std::fs::create_dir_all(r4.join(".git/refs/heads")).unwrap();
        symlink(src.join(".git/refs/heads/main"), r4.join(".git/refs/heads/main")).unwrap();
        assert_eq!(push_state(&ws.join("y"), "main", "work/app"), PushState::Unknown);
        // refs/heads 是 symlink 的目錄
        let r5 = repo(
            &ws.join("z"),
            "ref: refs/heads/main\n",
            &[("refs/remotes/origin/main", A)],
            "",
        );
        std::fs::create_dir_all(r5.join(".git/refs")).unwrap();
        symlink(src.join(".git/refs/heads"), r5.join(".git/refs/heads")).unwrap();
        assert_eq!(push_state(&ws.join("z"), "main", "work/app"), PushState::Unknown);
        // FIFO：不阻塞，回不明
        let r6 = repo(&ws.join("f"), "ref: refs/heads/main\n", &[], "");
        let fifo = r6.join(".git/HEAD");
        std::fs::remove_file(&fifo).unwrap();
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let start = std::time::Instant::now();
        assert_eq!(push_state(&ws.join("f"), "main", "work/app"), PushState::Unknown);
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
        // 過大的 packed-refs、奇怪的分支名稱
        let big = format!("{A} refs/heads/main\n").repeat(30_000);
        repo(&ws.join("g"), "ref: refs/heads/main\n", &[], &big);
        assert_eq!(push_state(&ws.join("g"), "main", "work/app"), PushState::Unknown);
        for b in ["../../x", "-x", "a//b", "a b", ".hidden", "a/"] {
            let w = t.path().join(format!("b{}", b.len()));
            repo(&w, &format!("ref: refs/heads/{b}\n"), &[], "");
            assert_eq!(push_state(&w, "main", "work/app"), PushState::Unknown, "{b}");
        }
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|c| format!("{c:02x}")).collect()
    }

    /// SHA-1 的標準測試向量 (FIPS 180-4 範例) 與 git 的 blob id (`git hash-object`)
    #[test]
    fn sha1_matches_known_vectors() {
        let one = |parts: &[&[u8]]| {
            let mut h = Sha1::new();
            for p in parts {
                h.update(p);
            }
            hex(&h.finish())
        };
        assert_eq!(one(&[b""]), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(one(&[b"abc"]), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            one(&[b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"]),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
        // 分段輸入與一次輸入相同；跨越 64 位元組的邊界
        let a = vec![b'a'; 1_000_000];
        assert_eq!(one(&[&a]), "34aa973cd4c4daa4f61eeb2bdbad27316534016f");
        assert_eq!(
            one(&[&a[..63], &a[63..65], &a[65..]]),
            "34aa973cd4c4daa4f61eeb2bdbad27316534016f"
        );
        assert_eq!(one(&[b"blob 6\0hello\n"]), "ce013625030ba8dba906f756967f9e9ca394464a");
    }

    fn entry_bytes(path: &str, mode: u32, size: u32, oid: &[u8], flags_extra: u16) -> Vec<u8> {
        let mut v = Vec::new();
        for x in [0u32, 0, 5, 6, 0, 0, mode, 0, 0, size] {
            v.extend_from_slice(&x.to_be_bytes());
        }
        v.extend_from_slice(oid);
        v.extend_from_slice(&((path.len() as u16) | flags_extra).to_be_bytes());
        v.extend_from_slice(path.as_bytes());
        let pad = 8 - (v.len() % 8);
        v.extend(std::iter::repeat_n(0u8, pad));
        v
    }

    /// index 版本 2：補 NUL 到 8 的倍數、stage、assume-valid；格式不對時 None
    #[test]
    fn parse_index_v2() {
        let oid = [7u8; 20];
        let mut b = b"DIRC".to_vec();
        b.extend_from_slice(&2u32.to_be_bytes());
        b.extend_from_slice(&3u32.to_be_bytes());
        b.extend(entry_bytes("a.txt", 0o100644, 6, &oid, 0));
        b.extend(entry_bytes("dir/bb", 0o100755, 1, &oid, 0x2000));
        b.extend(entry_bytes("c", 0o120000, 2, &oid, 0x8000));
        let (e, end) = parse_index(&b, 20).unwrap();
        assert_eq!(end, b.len());
        assert_eq!(e.len(), 3);
        assert_eq!(
            (e[0].path.as_slice(), e[0].mtime, e[0].size, e[0].stage, e[0].skip),
            (&b"a.txt"[..], (5, 6), 6, 0, false)
        );
        assert_eq!(
            (e[1].path.as_slice(), e[1].mode, e[1].stage),
            (&b"dir/bb"[..], 0o100755, 2)
        );
        assert!(e[2].skip);
        // 項目數比實際多、簽章不對、版本不支援、v2 卻有延伸旗標
        let mut more = b.clone();
        more[8..12].copy_from_slice(&4u32.to_be_bytes());
        assert_eq!(parse_index(&more, 20), None);
        assert_eq!(parse_index(b"DIRX\0\0\0\x02\0\0\0\0", 20), None);
        assert_eq!(parse_index(b"DIRC\0\0\0\x05\0\0\0\0", 20), None);
        let mut ext = b"DIRC".to_vec();
        ext.extend_from_slice(&2u32.to_be_bytes());
        ext.extend_from_slice(&1u32.to_be_bytes());
        ext.extend(entry_bytes("x", 0o100644, 0, &oid, 0x4000));
        assert_eq!(parse_index(&ext, 20), None);
    }

    /// index 的路徑：`..`、絕對路徑、`.git` (大小寫) 不接受
    #[test]
    fn entry_path_rejects_traversal() {
        assert!(entry_path(b"src/a.rs").is_some());
        for p in [
            &b"../x"[..],
            b"/etc/passwd",
            b"a/../../x",
            b".git/config",
            b"sub/.GIT/hooks/x",
            b"./a",
            b"",
        ] {
            assert_eq!(entry_path(p), None, "{}", String::from_utf8_lossy(p));
        }
    }

    fn git(dir: &Path, args: &[&str]) -> bool {
        std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "init.defaultBranch=main",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .is_ok_and(|o| o.status.success())
    }

    /// 以真的 git 建立的 repo (版本 2 與 4 的 index)：未推送的 commit 數、修改、刪除、權限、symlink；
    /// reset 之後算不出來；沒有 git 時跳過
    #[test]
    #[cfg(unix)]
    fn status_matches_git() {
        let t = tempfile::tempdir().unwrap();
        if !git(t.path(), &["--version"]) {
            eprintln!("skip: git not found");
            return;
        }
        for version in ["2", "4"] {
            let ws = t.path().join(format!("ws{version}"));
            let origin = ws.join("origin.git");
            let r = ws.join("main/work/app");
            std::fs::create_dir_all(&r).unwrap();
            std::fs::create_dir_all(&origin).unwrap();
            assert!(git(&origin, &["init", "-q", "--bare"]));
            assert!(git(&r, &["init", "-q"]));
            assert!(git(&r, &["config", "index.version", version]));
            std::fs::create_dir_all(r.join("src/deep")).unwrap();
            std::fs::write(r.join("a.txt"), "hello\n").unwrap();
            std::fs::write(r.join("src/deep/b.rs"), "fn main() {}\n").unwrap();
            std::os::unix::fs::symlink("a.txt", r.join("link")).unwrap();
            assert!(git(&r, &["add", "-A"]));
            assert!(git(&r, &["commit", "-q", "-m", "one"]));
            assert!(git(&r, &["remote", "add", "origin", origin.to_str().unwrap()]));
            assert!(git(&r, &["push", "-q", "origin", "main"]));
            let st = |r: &Path| {
                let rf = refs(r).ok().unwrap();
                (push_of(&rf), ahead(&rf), dirty(r, &rf.git).map(|d| d != Dirty::Clean))
            };
            // 同一秒內寫入的檔案也要正確 (racy：比內容)
            assert_eq!(st(&r), (PushState::Synced, Some(0), Some(false)), "v{version}");
            for (i, msg) in ["two", "three"].iter().enumerate() {
                std::fs::write(r.join("a.txt"), format!("hello {i}\n")).unwrap();
                assert!(git(&r, &["commit", "-q", "-am", msg]));
            }
            assert!(git(&r, &["commit", "-q", "--amend", "-m", "three!"]));
            assert_eq!(st(&r), (PushState::Diverged, Some(2), Some(false)), "v{version}");
            // 內容改了 (大小相同)、刪除、權限、symlink 的目標、上層換成 symlink
            let base = std::fs::read(r.join("a.txt")).unwrap();
            let mut same = base.clone();
            same[0] = b'j';
            std::fs::write(r.join("a.txt"), &same).unwrap();
            assert_eq!(st(&r).2, Some(true));
            std::fs::write(r.join("a.txt"), &base).unwrap();
            assert_eq!(st(&r).2, Some(false));
            std::fs::remove_file(r.join("src/deep/b.rs")).unwrap();
            assert_eq!(st(&r).2, Some(true));
            assert!(git(&r, &["checkout", "-q", "--", "src/deep/b.rs"]));
            assert_eq!(st(&r).2, Some(false));
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(r.join("a.txt"), std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(st(&r).2, Some(true));
            // core.fileMode = false：權限不算
            assert!(git(&r, &["config", "core.fileMode", "false"]));
            assert_eq!(st(&r).2, Some(false));
            assert!(git(&r, &["config", "core.fileMode", "true"]));
            std::fs::set_permissions(r.join("a.txt"), std::fs::Permissions::from_mode(0o644)).unwrap();
            std::fs::remove_file(r.join("link")).unwrap();
            std::os::unix::fs::symlink("b.txt", r.join("link")).unwrap();
            assert_eq!(st(&r).2, Some(true));
            std::fs::remove_file(r.join("link")).unwrap();
            std::os::unix::fs::symlink("a.txt", r.join("link")).unwrap();
            assert_eq!(st(&r).2, Some(false));
            let outside = t.path().join(format!("out{version}"));
            std::fs::create_dir_all(&outside).unwrap();
            std::fs::write(outside.join("b.rs"), "fn main() {}\n").unwrap();
            std::fs::rename(r.join("src/deep"), r.join("src/deep2")).unwrap();
            std::os::unix::fs::symlink(&outside, r.join("src/deep")).unwrap();
            assert_eq!(st(&r).2, Some(true), "parent symlink is not followed");
            std::fs::remove_file(r.join("src/deep")).unwrap();
            std::fs::rename(r.join("src/deep2"), r.join("src/deep")).unwrap();
            // 未追蹤的檔案；.git/info/exclude、各層的 .gitignore (否定、只限目錄、**、錨定) 忽略的不算；
            // 每一步與 git status 的結果相同
            let porcelain = |r: &Path| {
                let o = std::process::Command::new("git")
                    .args([
                        "-c",
                        "core.hooksPath=/dev/null",
                        "status",
                        "--porcelain",
                        "--untracked-files=normal",
                    ])
                    .current_dir(r)
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .env("GIT_CONFIG_GLOBAL", "/dev/null")
                    .output()
                    .unwrap();
                !o.stdout.is_empty()
            };
            let check = |r: &Path, want: bool, why: &str| {
                assert_eq!(porcelain(r), want, "git: {why}");
                assert_eq!(st(r).2, Some(want), "ours: {why}");
            };
            std::fs::write(r.join("new.txt"), "x").unwrap();
            check(&r, true, "untracked file");
            std::fs::write(r.join(".git/info/exclude"), "new.txt\n").unwrap();
            check(&r, false, "info/exclude");
            std::fs::create_dir_all(r.join("node_modules/pkg")).unwrap();
            std::fs::write(r.join("node_modules/pkg/index.js"), "x").unwrap();
            std::fs::create_dir_all(r.join("build/keep")).unwrap();
            std::fs::write(r.join("build/out.o"), "x").unwrap();
            std::fs::write(r.join("build/keep/README"), "x").unwrap();
            std::fs::write(r.join("src/deep/trace.log"), "x").unwrap();
            std::fs::write(
                r.join(".gitignore"),
                "node_modules/\n/build/*\n!/build/keep/\n**/*.log\n# comment\n",
            )
            .unwrap();
            check(&r, true, ".gitignore itself and build/keep are untracked");
            assert!(git(&r, &["add", ".gitignore", "build/keep/README"]));
            check(&r, true, "staged but not committed");
            assert!(git(&r, &["commit", "-q", "-m", "ignore"]));
            check(&r, false, "ignored by .gitignore");
            std::fs::write(r.join("src/.gitignore"), "!deep/trace.log\n").unwrap();
            check(&r, true, "nested .gitignore (untracked itself)");
            std::fs::write(r.join("src/deep/.gitignore"), "*\n").unwrap();
            std::fs::remove_file(r.join("src/.gitignore")).unwrap();
            check(&r, false, "a .gitignore that ignores itself");
            std::fs::remove_file(r.join("src/deep/.gitignore")).unwrap();
            // symlink 的目錄不進入 (git 也只列出 symlink 本身)
            std::os::unix::fs::symlink(&outside, r.join("outlink")).unwrap();
            check(&r, true, "a symlink is an untracked file");
            std::fs::remove_file(r.join("outlink")).unwrap();
            check(&r, false, "clean again");
            // 深度超過上限：不明 (不會堆疊溢位)
            let mut deep = r.join("deep0");
            for i in 1..=40 {
                deep = deep.join(format!("d{i}"));
            }
            std::fs::create_dir_all(&deep).unwrap();
            let rf = refs(&r).ok().unwrap();
            assert_eq!(dirty(&r, &rf.git), None, "too deep");
            std::fs::remove_dir_all(r.join("deep0")).unwrap();
            // 病態的 .gitignore：整次走訪的步數用完時為不明 (不會一直算下去)
            std::fs::write(r.join("x.txt.tmp"), "x").unwrap();
            let evil: String = (0..2000).map(|i| format!("*a*a*a*a*a*a*a*a*a*b{i}\n")).collect();
            std::fs::write(r.join(".git/info/exclude"), evil).unwrap();
            for i in 0..50 {
                std::fs::write(r.join(format!("{}.x", "a".repeat(40 + i))), "x").unwrap();
            }
            let start = std::time::Instant::now();
            assert_eq!(dirty(&r, &rf.git), None, "glob budget");
            assert!(start.elapsed() < Duration::from_secs(10));
            for i in 0..50 {
                std::fs::remove_file(r.join(format!("{}.x", "a".repeat(40 + i)))).unwrap();
            }
            std::fs::remove_file(r.join("x.txt.tmp")).unwrap();
            std::fs::write(r.join(".git/info/exclude"), "new.txt\n").unwrap();
            // 只加進 index 後又還原：工作目錄與 index 相同、cache-tree 失效 → 只是 index
            std::fs::write(r.join("a.txt"), "staged\n").unwrap();
            assert!(git(&r, &["add", "a.txt"]));
            assert_eq!(dirty(&r, &rf.git), Some(Dirty::IndexOnly), "staged only");
            assert!(git(&r, &["restore", "--staged", "a.txt"]));
            assert!(git(&r, &["restore", "a.txt"]));
            assert!(!porcelain(&r), "git: clean after restore");
            assert_eq!(
                dirty(&r, &rf.git),
                Some(Dirty::IndexOnly),
                "cache-tree stays invalid until the next commit"
            );
            // reset 之後 reflog 的鏈斷了：算不出來
            assert!(git(&r, &["reset", "-q", "--soft", "HEAD~1"]));
            assert_eq!(st(&r).1, None);
            // 經公開的入口 (快取、另一個 thread)
            let s = status(&ws, "main", "work/app", Duration::from_secs(5));
            assert_eq!(s.push, PushState::Diverged);
            // 最後更新：.git 的 index 等的修改時間 (剛剛)
            let age = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64
                - s.updated_ms.unwrap();
            assert!(age < 120_000, "{age}");
            assert_eq!(
                status(&ws, "main", "../../x", Duration::from_secs(5)),
                RepoStatus {
                    push: PushState::Unknown,
                    ahead: None,
                    dirty: None,
                    updated_ms: None
                }
            );
        }
    }

    /// submodule (index 裡的 gitlink) 的內容不算未追蹤的檔案；沒有 git 時跳過
    #[test]
    #[cfg(unix)]
    fn submodules_are_not_untracked() {
        let t = tempfile::tempdir().unwrap();
        if !git(t.path(), &["--version"]) {
            return;
        }
        let sub = t.path().join("sub");
        let r = t.path().join("r");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&r).unwrap();
        assert!(git(&sub, &["init", "-q"]));
        std::fs::write(sub.join("f"), "x").unwrap();
        assert!(git(&sub, &["add", "f"]));
        assert!(git(&sub, &["commit", "-q", "-m", "s"]));
        assert!(git(&r, &["init", "-q"]));
        assert!(git(
            &r,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "-q",
                sub.to_str().unwrap(),
                "lib"
            ]
        ));
        assert!(git(&r, &["commit", "-q", "-m", "add sub"]));
        let rf = refs(&r).ok().unwrap();
        assert_eq!(dirty(&r, &rf.git), Some(Dirty::Clean));
    }

    /// split index：項目不完整，為不明；沒有 git 時跳過
    #[test]
    #[cfg(unix)]
    fn split_index_is_unknown() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        if !git(r, &["--version"]) {
            return;
        }
        assert!(git(r, &["init", "-q"]));
        for i in 0..5 {
            std::fs::write(r.join(format!("f{i}")), "x").unwrap();
        }
        assert!(git(r, &["add", "."]));
        assert!(git(r, &["commit", "-q", "-m", "one"]));
        assert_eq!(dirty(r, &r.join(".git")), Some(Dirty::Clean));
        assert!(git(r, &["update-index", "--split-index"]));
        assert_eq!(dirty(r, &r.join(".git")), None);
        assert!(git(r, &["update-index", "--no-split-index"]));
        assert_eq!(dirty(r, &r.join(".git")), Some(Dirty::Clean));
    }

    /// 沒有列在 `.gitignore` 的 `.DS_Store` 不算未追蹤 (同容器內的 git)；專案自己取消忽略時算
    #[test]
    #[cfg(unix)]
    fn ds_store_is_ignored_by_default() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        std::fs::create_dir_all(r.join(".git/info")).unwrap();
        std::fs::create_dir(r.join("a")).unwrap();
        std::fs::write(r.join(".DS_Store"), "x").unwrap();
        std::fs::write(r.join("a/.DS_Store"), "x").unwrap();
        let found = || {
            untracked(
                r,
                &r.join(".git"),
                &HashSet::new(),
                Instant::now() + Duration::from_secs(5),
            )
        };
        assert_eq!(found(), Some(false));
        std::fs::write(r.join(".git/info/exclude"), "!.DS_Store\n").unwrap();
        assert_eq!(found(), Some(true));
    }

    /// reflog：amend 不算、其他操作或鏈斷掉時為 None、origin 較新時為 None
    #[test]
    fn ahead_follows_commit_entries_only() {
        let t = tempfile::tempdir().unwrap();
        let git = t.path().to_path_buf();
        let c = "3333333333333333333333333333333333333333";
        let d = "4444444444444444444444444444444444444444";
        let z = "0000000000000000000000000000000000000000";
        let log = |lines: &[(&str, &str, &str)]| {
            std::fs::create_dir_all(git.join("logs/refs/heads")).unwrap();
            let body: String = lines
                .iter()
                .map(|(o, n, m)| format!("{o} {n} t <t> 1 +0000\t{m}\n"))
                .collect();
            std::fs::write(git.join("logs/refs/heads/main"), body).unwrap();
        };
        let r = |local: &str, remote: &str| Refs {
            git: git.clone(),
            branch: "main".into(),
            local: local.into(),
            remote: Some(remote.into()),
        };
        log(&[
            (z, A, "clone: from x"),
            (A, B, "commit: b"),
            (B, c, "commit (amend): b2"),
            (c, d, "commit: d"),
        ]);
        assert_eq!(ahead(&r(d, A)), Some(2));
        assert_eq!(ahead(&r(d, B)), None, "origin points at an amended-away commit");
        assert_eq!(ahead(&r(A, A)), Some(0));
        assert_eq!(ahead(&r(d, "5555555555555555555555555555555555555555")), None);
        log(&[
            (z, A, "clone: from x"),
            (A, B, "reset: moving to HEAD~1"),
            (B, c, "commit: c"),
        ]);
        assert_eq!(ahead(&r(c, A)), None);
        log(&[(z, A, "clone: from x"), (A, B, "commit: b"), ("x", c, "commit: c")]);
        assert_eq!(ahead(&r(c, A)), None);
        log(&[(z, A, "clone"), (A, B, "commit b")]);
        assert_eq!(ahead(&r(B, A)), None, "no tab");
        // merge commit：帶進來的 commit 數算不出來
        log(&[(z, A, "clone: from x"), (A, B, "commit (merge): Merge branch 'f'")]);
        assert_eq!(ahead(&r(B, A)), None, "merge");
    }

    /// 背景計算：快取、過期時回上一次的結果、同一個 repo 計算中不重複啟動、完成後寫入
    #[test]
    fn background_runs_once_and_keeps_the_last_result() {
        static B: Background<u32> = Background::new();
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let k = PathBuf::from("/repo/k");
        let long = Duration::from_secs(60);
        assert_eq!(B.get(k.clone(), long, Duration::from_secs(5), || 1), Some(1));
        assert_eq!(B.get(k.clone(), long, Duration::from_secs(5), || 2), Some(1));
        let slow = || {
            std::thread::sleep(Duration::from_millis(400));
            3
        };
        assert_eq!(
            B.get(k.clone(), Duration::ZERO, Duration::from_millis(10), slow),
            Some(1)
        );
        let c = calls.clone();
        let again = move || {
            c.fetch_add(1, Ordering::SeqCst);
            4
        };
        assert_eq!(
            B.get(k.clone(), Duration::ZERO, Duration::from_millis(10), again),
            Some(1)
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0, "not started while the first one runs");
        std::thread::sleep(Duration::from_millis(800));
        assert_eq!(B.get(k.clone(), long, Duration::ZERO, || 5), Some(3));
        // 沒有上一次的結果、等不到：None
        assert_eq!(
            B.get(PathBuf::from("/repo/new"), long, Duration::from_millis(10), slow),
            None
        );
    }

    /// .gitignore 的萬用字元：`*`、`?`、`[...]`、`**`、跳脫；`*` 不跨過 `/`；步數上限
    #[test]
    fn glob_follows_gitignore_rules() {
        let g = |p: &str, s: &str| glob(p.as_bytes(), s.as_bytes(), &mut 100_000);
        assert!(g("*.log", "a.log"));
        assert!(!g("*.log", "dir/a.log"));
        assert!(g("a?c", "abc") && !g("a?c", "a/c"));
        assert!(g("[a-c]x", "bx") && !g("[!a-c]x", "bx") && g("[^a-c]x", "dx"));
        assert!(!g("[a-c]x", "/x"));
        assert!(g("[x", "[x"), "unterminated class is literal");
        assert!(g("**/foo", "foo") && g("**/foo", "a/b/foo") && !g("**/foo", "afoo"));
        assert!(g("a/**/b", "a/b") && g("a/**/b", "a/x/y/b") && !g("a/**/b", "ab"));
        assert!(g("abc/**", "abc/x/y") && !g("abc/**", "abc"));
        assert!(g("\\*x", "*x") && !g("\\*x", "ax"));
        // `**` 不在段首時是一般的 `*` (不跨目錄)
        assert!(g("x**k", "xak") && !g("x**k", "xa/k"));
        assert!(
            g("x**/k", "x/y/k") && g("x**/k", "xa/k"),
            "x**/k: git's check-ignore matches x/y/k"
        );
        // POSIX 的字元類別
        assert!(g("[[:upper:]]*", "README") && !g("[[:upper:]]*", "readme"));
        assert!(g("v[[:digit:]]", "v7") && g("[![:alpha:]]x", "1x") && !g("[![:alpha:]]x", "ax"));
        // 病態的樣式：步數用完時為不符 (不卡住)
        let mut steps = 1000;
        assert!(!glob(b"*a*a*a*a*a*a*a*a*a*b", "a".repeat(60).as_bytes(), &mut steps));
        assert_eq!(steps, 0);
    }

    /// 分支名稱：git 允許的字元 (含 `#`、`+`、`@`、非 ASCII)；`..`、`@{`、`.lock`、控制字元等不接受
    #[test]
    fn branch_names_follow_git_rules() {
        for b in ["main", "fix#1", "feat+x", "user@host", "功能/分支", "a.b/c-d"] {
            assert!(valid_branch(b), "{b}");
        }
        for b in [
            "",
            "../x",
            "a..b",
            "-x",
            "/x",
            "x/",
            "x.",
            ".x",
            "a/.b",
            "x.lock",
            "a/b.lock/c",
            "a@{1}",
            "@",
            "a b",
            "a~1",
            "a^",
            "a:b",
            "a?",
            "a*",
            "a[",
            "a\\b",
            "a\u{7}",
        ] {
            assert!(!valid_branch(b), "{b:?}");
        }
    }

    /// .gitignore 的解析：註解、否定、跳脫、只限目錄、錨定、結尾空白
    #[test]
    fn ignore_rules_parse_and_last_match_wins() {
        let ig = |r: &[Rule], p: &[u8], d: bool| ignored(r, p, d, &mut 100_000).unwrap();
        let r = parse_ignore(b"# c\n\n*.o  \n!keep.o\n\\!bang\n/root.txt\nlogs/\nsub/x\n", b"");
        assert_eq!(r.len(), 6);
        assert!(ig(&r, b"a/b.o", false));
        assert!(!ig(&r, b"a/keep.o", false));
        assert!(ig(&r, b"!bang", false));
        assert!(ig(&r, b"root.txt", false) && !ig(&r, b"a/root.txt", false));
        assert!(ig(&r, b"x/logs", true) && !ig(&r, b"x/logs", false));
        assert!(ig(&r, b"sub/x", false) && !ig(&r, b"a/sub/x", false));
        // 下層的規則只管下層
        let mut r2 = parse_ignore(b"*.tmp\n", b"");
        r2.extend(parse_ignore(b"!a.tmp\n", b"d/"));
        assert!(!ig(&r2, b"d/a.tmp", false) && ig(&r2, b"a.tmp", false));
    }

    /// cache-tree：根有效、失效 (-1)、沒有延伸
    #[test]
    fn cache_tree_root() {
        let oid = [0u8; 20];
        let mut b = b"DIRC\0\0\0\x02\0\0\0\0".to_vec();
        let end = b.len();
        let mut ext = b"\x001 0\n".to_vec();
        ext.extend_from_slice(&oid);
        b.extend_from_slice(b"TREE");
        b.extend_from_slice(&(ext.len() as u32).to_be_bytes());
        b.extend_from_slice(&ext);
        b.extend_from_slice(&oid);
        assert_eq!(cache_tree_valid(&b, end, 20), Some(true));
        let mut bad = b"DIRC\0\0\0\x02\0\0\0\0".to_vec();
        bad.extend_from_slice(b"TREE\0\0\0\x06\0-1 1\n");
        bad.extend_from_slice(&oid);
        assert_eq!(cache_tree_valid(&bad, end, 20), Some(false));
        let mut none = b"DIRC\0\0\0\x02\0\0\0\0".to_vec();
        none.extend_from_slice(&oid);
        assert_eq!(cache_tree_valid(&none, end, 20), None);
        // 長度超出檔案：None
        let mut cut = b"DIRC\0\0\0\x02\0\0\0\0TREE\0\0\xff\xff".to_vec();
        cut.extend_from_slice(&oid);
        assert_eq!(cache_tree_valid(&cut, end, 20), None);
        // 必要的延伸 (小寫)：在 TREE 之前或之後都看得到
        assert_eq!(required_extension(&none, end, 20), Some(false));
        assert_eq!(required_extension(&b, end, 20), Some(false));
        assert_eq!(required_extension(&cut, end, 20), None);
        let mut link = b.clone();
        link.splice(b.len() - 20..b.len() - 20, *b"link\0\0\0\0");
        assert_eq!(required_extension(&link, end, 20), Some(true));
    }
}

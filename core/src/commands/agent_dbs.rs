//! Agent 的 database (`docs/configuration.md`「db」)：`agent_db`，與 `db.create_databases` 開啟時 agent 自己建立的。
//!
//! 名稱、locale 與內容都由 agent 決定：
//! - 不以 postgres 連進 agent 的 database，備份與還原都用 agent 的帳號
//! - 名稱一律經 [`ident`]、[`literal`] 或 [`conninfo`]，不當檔名；`pg_dump -d` 會把含 `=` 的名稱當成連線字串
//! - 一個備份不了的不影響其他的，由 [`Dumped::skipped`] 說明

use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::Context;
use super::backup::bytes;
use crate::db_pair::Role;
use crate::error::{Error, Result};
use crate::lock::Lock;
use crate::{config, db_pair, home, process, sanitize, time};

/// 在 db 容器執行固定的程式
pub type Exec<'a> = &'a dyn Fn(&[&str]) -> Result<Command>;

pub const DB: &str = "agent_db";
pub const USER: &str = "agent_db_user";
const ADMIN: &str = "postgres";
/// 還原時先放在這裡，全部成功才換過去；後面接 16 個十六進位
const TEMP: &str = "uran_restore_";
/// 被換掉的先改成這個名稱，新的換上之後才刪除
const OLD: &str = "uran_replaced_";

pub const KEEP: usize = 7;
/// 一份備份中全部 database 的大小合計
pub const MAX: u64 = 2 * 1024 * 1024 * 1024;
pub const TIMEOUT: Duration = Duration::from_secs(30 * 60);
const SQL_TIMEOUT: Duration = Duration::from_secs(120);
/// agent 鎖住的資料表最多等這麼久 (毫秒)。第一次不久等，其他的都備份完再試一次
const LOCK_WAITS: [&str; 2] = ["--lock-wait-timeout=10000", "--lock-wait-timeout=60000"];
/// `agent_db` 以外最多幾個。還原時檔案同時開著，macOS 預設只能開 256 個
const MAX_MORE: usize = 100;
/// 清單記下幾個沒備份到的
const MAX_SKIPPED: usize = 100;
const MAX_INDEX: u64 = 1024 * 1024;
const MAX_LOCALE: usize = 200;
const FORMAT: u32 = 1;

// ---------------------------------------------------------------- SQL

fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// E'' 的跳脫：不受 standard_conforming_strings 影響
fn literal(s: &str) -> String {
    format!("E'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// `-d` 的值
fn conninfo(name: &str) -> String {
    format!("dbname='{}'", name.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// 一段 SQL。`-c`：不展開 psql 的變數與指令
fn sql(exec: Exec, user: &str, db: &str, sql: &str) -> Result<String> {
    let args = [
        "psql",
        "-X",
        "-q",
        "-A",
        "-t",
        "-v",
        "ON_ERROR_STOP=1",
        "-U",
        user,
        "-d",
        db,
        "-c",
        sql,
    ];
    process::output_bytes_or_reason(&mut exec(&args)?, SQL_TIMEOUT)
        .map(|o| String::from_utf8_lossy(&o).trim().to_string())
        .map_err(|why| Error::new(format!("the database {}", sanitize::terminal_safe(&why))))
}

fn admin(exec: Exec, s: &str) -> Result<String> {
    sql(exec, ADMIN, ADMIN, s)
}

// ---------------------------------------------------------------- 權限

/// agent 自己把 `public` 改成自己的：之後 owner 換掉時仍能使用。以 agent 的帳號執行
const KEEP_PUBLIC: &str = "DO $$ BEGIN IF EXISTS (SELECT FROM pg_catalog.pg_namespace WHERE nspname = 'public' \
 AND pg_catalog.pg_get_userbyid(nspowner) = 'pg_database_owner') \
 THEN ALTER SCHEMA public OWNER TO agent_db_user; END IF; END $$";

/// `db` 的 owner 改為 postgres：能建立 database 的 agent 可以從別的 database 刪除、改名自己擁有的
fn protect(exec: Exec, db: &str) -> Result<()> {
    sql(exec, USER, &conninfo(db), KEEP_PUBLIC)?;
    let db = ident(db);
    // 同一個 transaction：換 owner 時原本的權限跟著換過去，中間不能讓 agent 連不上
    admin(
        exec,
        &format!("ALTER DATABASE {db} OWNER TO {ADMIN}; GRANT ALL ON DATABASE {db} TO {USER}"),
    )
    .map(drop)
}

#[derive(Deserialize)]
struct Rights {
    recovery: bool,
    create: bool,
    owner: Option<String>,
}

/// agent 能不能建立 database，依 `db.create_databases`。已經正確時不寫入 (一主一備以交易的編號判斷誰寫過)。
/// 關閉時已建立的都留著。回傳有沒有改變；還是唯讀 (備庫，或剛要升為主庫) 時為 `None`
pub fn permit(exec: Exec, on: bool) -> Result<Option<bool>> {
    let now = admin(
        exec,
        "SELECT json_build_object('recovery', pg_is_in_recovery(), \
         'create', (SELECT rolcreatedb FROM pg_roles WHERE rolname = 'agent_db_user'), \
         'owner', (SELECT pg_get_userbyid(datdba) FROM pg_database WHERE datname = 'agent_db'))",
    )?;
    let now: Rights = serde_json::from_str(&now).map_err(|_| Error::new("the database: unexpected answer"))?;
    if now.recovery {
        return Ok(None);
    }
    // 先保護好才開放
    if on && now.owner.as_deref() == Some(USER) {
        protect(exec, DB)?;
    }
    if now.create == on {
        return Ok(Some(false));
    }
    let to = if on { "CREATEDB" } else { "NOCREATEDB" };
    admin(exec, &format!("ALTER ROLE {USER} {to}"))?;
    Ok(Some(true))
}

const LOOK: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_secs(30);
const RECHECK: Duration = Duration::from_secs(60 * 60);

/// daemon：讓資料庫的權限跟著設定。啟動、改設定、升為主庫之後各確認一次
pub(super) fn watch(ctx: &Context) {
    let exec = |args: &[&str]| super::backup::db_exec(ctx, args);
    let mut done: Option<(bool, Option<Role>)> = None;
    let mut at: Option<Instant> = None;
    let mut told = String::new();
    loop {
        std::thread::sleep(LOOK);
        let pair = db_pair::load(&ctx.home);
        // 備庫只能讀，跟著主庫
        if !ctx.applied().db.enabled || pair.as_ref().is_some_and(|p| p.role == Role::Standby) {
            (done, at) = (None, None);
            continue;
        }
        let Ok(cfg) = config::Config::load_readonly(&ctx.home) else {
            continue;
        };
        let want = (cfg.db.create_databases, pair.map(|p| p.role));
        let wait = if done == Some(want) { RECHECK } else { RETRY };
        // 設定剛改變時不等
        if at.is_some_and(|t| t.elapsed() < wait) && (done.is_none() || done == Some(want)) {
            continue;
        }
        at = Some(Instant::now());
        match permit(&exec, want.0) {
            // 停止一主一備時先清除配對，才升級
            Ok(None) => done = None,
            Ok(Some(changed)) => {
                if changed {
                    dlog!(
                        "database: agents {} create databases",
                        if want.0 { "can" } else { "can no longer" }
                    );
                }
                done = Some(want);
                told.clear();
            }
            Err(e) => {
                done = None;
                if told != e.0 {
                    dlog!("database: {}", sanitize::terminal_safe(&e.0));
                    told = e.0;
                }
            }
        }
    }
}

// ---------------------------------------------------------------- 清單

/// 還原時要重新建立的 database
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub name: String,
    encoding: String,
    /// `c` (libc)、`i` (ICU)、`b` (內建)
    provider: String,
    collate: String,
    ctype: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    locale: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rules: Option<String>,
}

impl Entry {
    /// 來自另一台或磁碟上的清單：不能換掉 agent 以外的 database
    fn valid(&self) -> bool {
        let text = [&self.encoding, &self.provider, &self.collate, &self.ctype];
        !self.name.is_empty()
            && self.name.len() <= 63
            && ![DB, ADMIN, "template0", "template1"].contains(&self.name.as_str())
            && text
                .into_iter()
                .chain(&self.locale)
                .chain(&self.rules)
                .all(|s| s.len() <= MAX_LOCALE * 4)
            && !text
                .into_iter()
                .chain([&self.name])
                .chain(&self.locale)
                .chain(&self.rules)
                .any(|s| s.contains('\0'))
    }

    fn create(&self, temp: &str) -> Result<String> {
        let (provider, locale) = match self.provider.as_str() {
            "c" => ("libc", None),
            "i" => ("icu", Some("ICU_LOCALE")),
            "b" => ("builtin", Some("BUILTIN_LOCALE")),
            _ => return Err(Error::new("the backup has an unknown locale provider")),
        };
        let mut out = format!(
            "CREATE DATABASE {} OWNER {USER} TEMPLATE template0 ENCODING {} LOCALE_PROVIDER {provider} LC_COLLATE {} LC_CTYPE {}",
            ident(temp),
            literal(&self.encoding),
            literal(&self.collate),
            literal(&self.ctype),
        );
        if let (Some(k), Some(v)) = (locale, &self.locale) {
            out += &format!(" {k} {}", literal(v));
        }
        if let Some(v) = &self.rules {
            out += &format!(" ICU_RULES {}", literal(v));
        }
        Ok(out)
    }
}

/// 沒有備份到的
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Skipped {
    pub name: String,
    pub why: String,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    format: u32,
    /// 沒有備份到 `agent_db`，所以沒有 `<ms>.dump`
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    without_main: bool,
    /// `agent_db` 以外的；第 n 個在 `<ms>-<n>.dump`
    databases: Vec<Entry>,
    skipped: Vec<Skipped>,
}

/// 名稱以 bytes 傳回：它可能不是 UTF-8 (由 SQL_ASCII 的 database 建立)。
/// 個數與 locale 的長度有上限：agent 建立得再多，也不能讓整份清單讀不進來
const LIST: &str = "SELECT coalesce(json_agg(x), '[]') FROM (SELECT \
 encode(textsend(datname::text), 'hex') AS name, coalesce(pg_database_size(d.oid), 0) AS size, datallowconn AS open, \
 pg_encoding_to_char(encoding) AS encoding, datlocprovider AS provider, left(datcollate, 200) AS collate, left(datctype, 200) AS ctype, \
 left(l.locale, 200) AS locale, left(l.rules, 200) AS rules, \
 greatest(length(datcollate), length(datctype), length(l.locale), length(l.rules)) > 200 AS long, count(*) OVER () AS total \
 FROM pg_database d, LATERAL (SELECT to_jsonb(d) - 'datname' AS j) j, \
 LATERAL (SELECT coalesce(j ->> 'datlocale', j ->> 'daticulocale') AS locale, j ->> 'daticurules' AS rules) l \
 WHERE datconnlimit <> -2 AND datname !~ '^uran_(restore|replaced)_[0-9a-f]{16}$' \
 AND (datname = 'agent_db' OR pg_get_userbyid(datdba) = 'agent_db_user') \
 ORDER BY datname = 'agent_db' DESC, 2 LIMIT 300) x";

#[derive(Deserialize)]
struct Found {
    name: String,
    size: u64,
    open: bool,
    encoding: String,
    provider: String,
    collate: String,
    ctype: String,
    locale: Option<String>,
    rules: Option<String>,
    long: Option<bool>,
    total: usize,
}

fn unhex(s: &str) -> Vec<u8> {
    let digit = |b: u8| (b as char).to_digit(16).unwrap_or(0) as u8;
    s.as_bytes()
        .chunks(2)
        .map(|p| (digit(p[0]) << 4) | p.get(1).map_or(0, |b| digit(*b)))
        .collect()
}

struct Database {
    entry: Entry,
    size: u64,
    /// 不能備份的原因
    bad: Option<&'static str>,
}

/// `agent_db`，再來是 agent 擁有的，小的在前。另外回傳沒有列出的個數
fn databases(exec: Exec) -> Result<(Vec<Database>, usize)> {
    let found: Vec<Found> =
        serde_json::from_str(&admin(exec, LIST)?).map_err(|_| Error::new("the database: unexpected list"))?;
    let more = found.first().map_or(0, |f| f.total.saturating_sub(found.len()));
    let list = found
        .into_iter()
        .map(|f| {
            let name = String::from_utf8(unhex(&f.name));
            let bad = if name.is_err() {
                Some("its name is not UTF-8")
            } else if f.long == Some(true) {
                Some("its locale is too long")
            } else if !f.open {
                Some("it does not accept connections")
            } else {
                None
            };
            Database {
                entry: Entry {
                    name: name.unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()),
                    encoding: f.encoding,
                    provider: f.provider,
                    collate: f.collate,
                    ctype: f.ctype,
                    locale: f.locale,
                    rules: f.rules,
                },
                size: f.size,
                bad,
            }
        })
        .collect();
    Ok((list, more))
}

// ---------------------------------------------------------------- 檔案

/// 備份的時間，新的在前。`<ms>.dump` (`agent_db`) 最後才寫，有它才是完整的一份；沒有備份到它時，由最後寫的清單說明
pub fn times(dir: &Path) -> Vec<i64> {
    let all = files(dir);
    let ms = |f: &String, end: &str| f.strip_suffix(end)?.parse::<i64>().ok();
    let mut out: BTreeSet<i64> = all.iter().filter_map(|f| ms(f, ".dump")).collect();
    let alone = |ms: &i64| index(dir, *ms).is_ok_and(|i| i.without_main);
    let lists: Vec<i64> = all.iter().filter_map(|f| ms(f, ".json")).collect();
    out.extend(lists.into_iter().filter(alone));
    out.into_iter().rev().collect()
}

fn files(dir: &Path) -> Vec<String> {
    let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
    all.filter_map(|e| e.file_name().into_string().ok()).collect()
}

pub fn main_file(dir: &Path, ms: i64) -> PathBuf {
    dir.join(format!("{ms}.dump"))
}

fn more_file(dir: &Path, ms: i64, n: usize) -> PathBuf {
    dir.join(format!("{ms}-{n}.dump"))
}

fn index_file(dir: &Path, ms: i64) -> PathBuf {
    dir.join(format!("{ms}.json"))
}

/// 這個檔案屬於哪一份備份
fn set_of(name: &str) -> Option<i64> {
    let base = name.strip_suffix(".dump").or_else(|| name.strip_suffix(".json"))?;
    base.split('-').next()?.parse().ok()
}

/// 只留 [`KEEP`] 份，並刪掉沒寫完的
fn prune(dir: &Path) {
    let keep: BTreeSet<i64> = times(dir).into_iter().take(KEEP).collect();
    for f in files(dir) {
        if set_of(&f).is_some_and(|ms| !keep.contains(&ms)) {
            let _ = std::fs::remove_file(dir.join(f));
        }
    }
}

/// 舊版 uran 的備份沒有清單：只有 `agent_db`
fn index(dir: &Path, ms: i64) -> Result<Index> {
    let path = index_file(dir, ms);
    if std::fs::symlink_metadata(&path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        return Ok(Index::default());
    }
    let mut text = Vec::new();
    home::open_nofollow(&path)?
        .take(MAX_INDEX)
        .read_to_end(&mut text)
        .map_err(|e| Error::io(path.display(), e))?;
    let i: Index =
        serde_json::from_slice(&text).map_err(|_| Error::new("the list of databases in the backup is damaged"))?;
    if i.format > FORMAT {
        return Err(Error::new("the backup is from a newer uran; run uran update"));
    }
    Ok(i)
}

/// 一份的大小與其中的名稱
pub fn describe(dir: &Path, ms: i64) -> (u64, Vec<String>) {
    let i = index(dir, ms).unwrap_or_default();
    let size = |p: PathBuf| std::fs::metadata(p).map_or(0, |m| m.len());
    let more: u64 = (0..i.databases.len()).map(|n| size(more_file(dir, ms, n))).sum();
    let main = (!i.without_main).then(|| DB.to_string());
    let names = main
        .into_iter()
        .chain(i.databases.into_iter().map(|e| e.name))
        .collect();
    (size(main_file(dir, ms)) + more, names)
}

/// 同一天重做的只留一份，不擠掉前幾天的：`new` 至少有 `old` 的每一個時留 `new`。回傳留下的
pub fn better(dir: &Path, old: i64, new: i64) -> Result<i64> {
    let _lock = writing(dir)?;
    let had = describe(dir, new).1;
    let (keep, gone) = if describe(dir, old).1.iter().all(|n| had.contains(n)) {
        (new, old)
    } else {
        (old, new)
    };
    for f in files(dir).into_iter().filter(|f| set_of(f) == Some(gone)) {
        std::fs::remove_file(dir.join(&f)).map_err(|e| Error::io(f, e))?;
    }
    Ok(keep)
}

/// `dir` 正在寫入一份；其他人在寫時等它
fn writing(dir: &Path) -> Result<Lock> {
    Lock::wait_at(
        &dir.join("lock"),
        "another backup of the database is running",
        TIMEOUT.as_secs(),
    )
}

/// 寫進新的檔案，失敗時不留下
fn fresh(path: &Path, fill: impl FnOnce(File) -> Result<()>) -> Result<()> {
    let _ = std::fs::remove_file(path);
    home::write_new_private(path, b"")?;
    fill(home::open_append_nofollow(path)?).inspect_err(|_| {
        let _ = std::fs::remove_file(path);
    })
}

fn rename(from: &Path, to: &Path) -> Result<()> {
    std::fs::rename(from, to).map_err(|e| Error::io(from.display(), e))
}

fn save_index(dir: &Path, ms: i64, i: &Index) -> Result<()> {
    if i.databases.is_empty() && i.skipped.is_empty() && !i.without_main {
        return Ok(());
    }
    let text = serde_json::to_vec(i).map_err(|e| Error::new(e.to_string()))?;
    let path = index_file(dir, ms);
    let _ = std::fs::remove_file(&path);
    home::write_new_private(&path, &text)
}

// ---------------------------------------------------------------- 備份

#[derive(Debug)]
pub struct Dumped {
    pub ms: i64,
    /// 有的只是這次失敗 (例如 agent 鎖著資料表)，晚點可能就備份得到
    pub again: bool,
    pub skipped: Vec<Skipped>,
}

/// 沒備份到的；太多時只列前幾個
fn problem(skipped: &[Skipped]) -> Option<String> {
    const SHOWN: usize = 5;
    let one = |s: &Skipped| {
        format!(
            "{} ({})",
            sanitize::terminal_safe(&s.name),
            sanitize::terminal_safe(&s.why)
        )
    };
    let mut list: Vec<String> = skipped.iter().take(SHOWN).map(one).collect();
    if skipped.len() > SHOWN {
        list.push(format!("{} more", skipped.len() - SHOWN));
    }
    (!list.is_empty()).then(|| format!("not backed up: {}", list.join(", ")))
}

fn refused(problem: &str) -> Error {
    Error::new(format!(
        "nothing was replaced, because these databases are {problem}; back them up yourself with pg_dump (uran db forward) and drop them"
    ))
}

impl Dumped {
    pub fn problem(&self) -> Option<String> {
        problem(&self.skipped)
    }

    /// 接著要換掉全部的資料：每一個都要備份到
    pub fn all(self) -> Result<i64> {
        match self.problem() {
            None => Ok(self.ms),
            Some(p) => Err(refused(&p)),
        }
    }
}

/// 備份一份到 `dir`。以 agent 的帳號 (不是 superuser) 執行：資料庫的內容由 agent 決定
pub fn dump(exec: Exec, dir: &Path) -> Result<Dumped> {
    let s = save_set(exec, dir, MAX)?;
    match (s.ms, s.main) {
        (Some(ms), _) => Ok(Dumped {
            ms,
            again: s.again,
            skipped: s.skipped,
        }),
        (None, Some(e)) => Err(e),
        (None, None) => Err(Error::new("no database could be backed up")),
    }
}

struct Set {
    /// 一個都沒備份到時為 `None`
    ms: Option<i64>,
    again: bool,
    skipped: Vec<Skipped>,
    /// `agent_db` 沒備份到的原因
    main: Option<Error>,
}

fn save_set(exec: Exec, dir: &Path, max: u64) -> Result<Set> {
    home::ensure_private_dir(dir)?;
    // 定時備份、還原前與換主庫前都會備份：一次一份
    let _lock = writing(dir)?;
    let (all, unlisted) = databases(exec)?;
    let (main, more): (Vec<_>, Vec<_>) = all.into_iter().partition(|d| d.entry.name == DB);
    prune(dir);
    let ms = times(dir).first().map_or(0, |l| l + 1).max(time::now_ms());
    let until = Instant::now() + TIMEOUT;
    let save = |name: &str, path: &Path, wait: &str| {
        fresh(path, |out| {
            let db = conninfo(name);
            let args = ["pg_dump", "-U", USER, "-d", &db, "-Fc", wait];
            let time = until.saturating_duration_since(Instant::now());
            process::run_files(&mut exec(&args)?, Stdio::null(), out.into(), time)
        })
    };
    let mut left = max;
    let mut failed = false;
    let mut i = Index {
        format: FORMAT,
        ..Index::default()
    };
    let mut skipped: Vec<Skipped> = Vec::new();
    let mut skip = |name: String, why: String| skipped.push(Skipped { name, why });
    let tmp = dir.join("dump.tmp");
    let saved = match main.first() {
        None => Err((
            "it does not exist".into(),
            Error::new(format!("the database {DB} does not exist")),
        )),
        Some(d) if d.size > max => Err((
            format!("{}, over 2 GiB", bytes(d.size)),
            Error::new(format!(
                "the database is {} (over 2 GiB), so it is not backed up; back it up yourself with pg_dump (uran db forward)",
                bytes(d.size)
            )),
        )),
        Some(d) => {
            left -= d.size;
            save(DB, &tmp, LOCK_WAITS[1]).map_err(|e| {
                failed = true;
                (e.0.clone(), e)
            })
        }
    };
    let main = saved.err().map(|(why, e)| {
        skip(DB.into(), why);
        e
    });
    i.without_main = main.is_some();
    let mut again = Vec::new();
    let full = |n: usize| format!("there are more than {n} databases");
    for d in more {
        let why = if let Some(bad) = d.bad {
            bad.to_string()
        } else if !d.entry.valid() {
            "its name is not supported".into()
        } else if i.databases.len() + again.len() >= MAX_MORE {
            full(MAX_MORE)
        } else if d.size > left {
            format!("{}; all databases together are over 2 GiB", bytes(d.size))
        } else {
            left -= d.size;
            match save(&d.entry.name, &more_file(dir, ms, i.databases.len()), LOCK_WAITS[0]) {
                Ok(()) => i.databases.push(d.entry),
                Err(_) => again.push(d.entry),
            }
            continue;
        };
        skip(d.entry.name, why);
    }
    for entry in again {
        match save(&entry.name, &more_file(dir, ms, i.databases.len()), LOCK_WAITS[1]) {
            Ok(()) => i.databases.push(entry),
            Err(e) => {
                failed = true;
                skip(entry.name, e.0);
            }
        }
    }
    if unlisted > 0 {
        skip(format!("{unlisted} others"), full(MAX_MORE));
    }
    if i.without_main && i.databases.is_empty() {
        return Ok(Set {
            ms: None,
            again: failed,
            skipped,
            main,
        });
    }
    i.skipped = skipped.iter().take(MAX_SKIPPED).cloned().collect();
    save_index(dir, ms, &i)?;
    if !i.without_main {
        rename(&tmp, &main_file(dir, ms))?;
    }
    prune(dir);
    Ok(Set {
        ms: Some(ms),
        again: failed,
        skipped,
        main,
    })
}

// ---------------------------------------------------------------- 還原

#[derive(Debug)]
pub struct Restored {
    pub names: Vec<String>,
    /// 還原之前的備份；那時一個 database 都沒有時為 `None`
    pub before: Option<i64>,
}

fn not_changed(e: Error) -> Error {
    Error::new(format!("the database was not changed: {}", e.0))
}

/// 把 `dir` 的 `ms` 那一份還原到 `exec` 的資料庫：先全部放進新的 database，都成功才逐一換過去。
/// `only`：只還原這一個。備份裡沒有的 database 不動。`home`：先另存目前的到這裡
pub fn restore(exec: Exec, dir: &Path, ms: i64, only: Option<&str>, home: &Path) -> Result<Restored> {
    let mut from: Vec<(String, Option<Entry>, File)> = Vec::new();
    let wanted = |name: &str| only.is_none_or(|o| o == name);
    let index = index(dir, ms)?;
    if wanted(DB) && !index.without_main {
        from.push((DB.into(), None, home::open_nofollow(&main_file(dir, ms))?));
    }
    for (n, e) in index.databases.into_iter().enumerate() {
        if wanted(&e.name) {
            if !e.valid() {
                return Err(Error::new("the list of databases in the backup is damaged"));
            }
            from.push((e.name.clone(), Some(e), home::open_nofollow(&more_file(dir, ms, n))?));
        }
    }
    if from.is_empty() {
        return Err(Error::new(format!(
            "that backup has no database {}; uran backup list shows them",
            sanitize::terminal_safe(only.unwrap_or_default())
        )));
    }
    home::ensure_private_dir(home)?;
    let _lock = Lock::wait_at(
        &home.join("restore.lock"),
        "another restore of the database is running",
        5,
    )?;
    let mut present = BTreeSet::new();
    for (name, entry, _) in &from {
        let owner = admin(
            exec,
            &format!(
                "SELECT pg_get_userbyid(datdba) FROM pg_database WHERE datname = {}",
                literal(name)
            ),
        )?;
        if entry.is_some() && !owner.is_empty() && owner != USER {
            return Err(Error::new(format!(
                "the database {} does not belong to the agents, so it is not replaced",
                sanitize::terminal_safe(name)
            )));
        }
        // 刪到一半中斷的沒有內容可留
        let whole = format!(
            "SELECT FROM pg_database WHERE datname = {} AND datconnlimit <> -2",
            literal(name)
        );
        if !owner.is_empty() && admin(exec, &format!("SELECT EXISTS ({whole})"))? == "t" {
            present.insert(name.clone());
        }
    }
    // 先另存：保留的份數滿了時，要還原的已經開著，刪掉也讀得到
    let before = save_set(exec, home, MAX)?;
    let saved = before.ms.map_or(Vec::new(), |ms| describe(home, ms).1);
    let lost: Vec<Skipped> = present
        .into_iter()
        .filter(|n| !saved.contains(n))
        .map(|name| {
            let known = before.skipped.iter().find(|s| s.name == name);
            let why = known.map_or("there are too many databases".into(), |s| s.why.clone());
            Skipped { name, why }
        })
        .collect();
    if let Some(p) = problem(&lost) {
        return Err(refused(&p));
    }
    let before = before.ms;

    // 上次中斷時留下的：換掉之前都有備份
    let temps = "SELECT datname FROM pg_database WHERE datname ~ '^uran_(restore|replaced)_[0-9a-f]{16}$'";
    for name in admin(exec, temps)?.lines() {
        drop_database(exec, name)?;
    }
    let mut ready: Vec<(String, String)> = Vec::new();
    let fill = || -> Result<()> {
        for (name, entry, file) in from {
            let temp = temp_name()?;
            let create = match &entry {
                None => format!("CREATE DATABASE {} OWNER {USER}", ident(&temp)),
                Some(e) => e.create(&temp)?,
            };
            admin(exec, &create)?;
            ready.push((name, temp.clone()));
            if entry.is_none() {
                admin(exec, &format!("REVOKE ALL ON DATABASE {} FROM PUBLIC", ident(&temp)))?;
            }
            let args = [
                "pg_restore",
                "-U",
                USER,
                "-d",
                &temp,
                "--single-transaction",
                "--exit-on-error",
            ];
            process::run_files(&mut exec(&args)?, file.into(), Stdio::null(), TIMEOUT)?;
            if entry.is_none() {
                protect(exec, &temp)?;
            }
        }
        Ok(())
    };
    if let Err(e) = fill() {
        for (_, temp) in &ready {
            let _ = drop_database(exec, temp);
        }
        return Err(not_changed(e));
    }
    let mut names = Vec::new();
    for (n, (name, temp)) in ready.iter().enumerate() {
        if let Err(e) = swap(exec, temp, name) {
            for (_, temp) in &ready[n..] {
                let _ = drop_database(exec, temp);
            }
            let done = if names.is_empty() {
                "nothing".into()
            } else {
                names.join(", ")
            };
            return Err(Error::new(format!(
                "{} could not be replaced: {}; restored before that: {}{}",
                sanitize::terminal_safe(name),
                e.0,
                sanitize::terminal_safe(&done),
                before.map_or(String::new(), |b| format!(
                    "; the data before the restore: uran db restore {}",
                    crate::backup::stamp(b)
                ))
            )));
        }
        names.push(name.clone());
    }
    Ok(Restored { names, before })
}

fn temp_name() -> Result<String> {
    let mut b = [0u8; 8];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .map_err(|e| Error::io("/dev/urandom", e))?;
    Ok(format!("{TEMP}{}", crate::assets::hex(&b)))
}

/// 標成 template 的不能直接刪除 (agent 可以標自己的)；刪到一半中斷的只能刪除，不能改
fn drop_database(exec: Exec, name: &str) -> Result<()> {
    let look = format!(
        "SELECT datistemplate AND datconnlimit <> -2 FROM pg_database WHERE datname = {}",
        literal(name)
    );
    let name = ident(name);
    match admin(exec, &look)?.as_str() {
        "" => return Ok(()),
        "t" => admin(exec, &format!("ALTER DATABASE {name} IS_TEMPLATE false")).map(drop)?,
        _ => {}
    }
    admin(exec, &format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)")).map(drop)
}

/// 有人連著時不能改名：中斷連線再改。之間 agent 可能又連上，再試
fn rename_database(exec: Exec, from: &str, to: &str) -> Result<()> {
    let mut tries = 0;
    loop {
        tries += 1;
        let done = admin(
            exec,
            &format!(
                "SELECT pg_terminate_backend(pid, 2000) FROM pg_stat_activity WHERE datname = {}",
                literal(from)
            ),
        )
        .and_then(|_| admin(exec, &format!("ALTER DATABASE {} RENAME TO {}", ident(from), ident(to))));
        match done {
            Ok(_) => return Ok(()),
            Err(e) if tries >= 5 => return Err(e),
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

/// 換上 `temp`。做不到時 `name` 還是原本的
fn swap(exec: Exec, temp: &str, name: &str) -> Result<()> {
    let look = format!(
        "SELECT datconnlimit = -2 FROM pg_database WHERE datname = {}",
        literal(name)
    );
    let old = match admin(exec, &look)?.as_str() {
        "" => None,
        // 刪到一半中斷的，沒有內容可留
        "t" => {
            drop_database(exec, name)?;
            None
        }
        _ => {
            let old = temp.replacen(TEMP, OLD, 1);
            rename_database(exec, name, &old)?;
            Some(old)
        }
    };
    if let Err(e) = rename_database(exec, temp, name) {
        if let Some(old) = &old
            && let Err(back) = rename_database(exec, old, name)
        {
            return Err(Error::new(format!("{}; it is now named {old}: {}", e.0, back.0)));
        }
        return Err(e);
    }
    if let Some(old) = &old
        && let Err(e) = drop_database(exec, old)
    {
        // 已經換好了；下次還原時再刪除
        eprintln!("{old} is no longer used but could not be dropped: {}", e.0);
    }
    Ok(())
}

// ---------------------------------------------------------------- 送到另一台

/// 一份備份送到另一台的內容：`agent_db` 之後依序接著每一個
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct More {
    entry: Entry,
    pub len: u64,
}

/// 要送的一份
pub struct Sending {
    pub len: u64,
    pub more: Vec<More>,
    /// 每個檔案與長度，`agent_db` 在第一個
    pub files: Vec<(File, u64)>,
}

pub fn open_set(dir: &Path, ms: i64) -> Result<Sending> {
    let open = |p: PathBuf| -> Result<(File, u64)> {
        let f = home::open_nofollow(&p)?;
        let len = f.metadata().map_err(|e| Error::io(p.display(), e))?.len();
        Ok((f, len))
    };
    let main = open(main_file(dir, ms))?;
    let mut out = Sending {
        len: main.1,
        more: Vec::new(),
        files: vec![main],
    };
    for (n, entry) in index(dir, ms)?.databases.into_iter().enumerate() {
        let file = open(more_file(dir, ms, n))?;
        out.more.push(More { entry, len: file.1 });
        out.files.push(file);
    }
    Ok(out)
}

/// 全部的長度；對方送來的不合理時為 `None`
pub fn total(len: u64, more: &[More]) -> Option<u64> {
    if more.len() > MAX_MORE || !more.iter().all(|m| m.entry.valid()) {
        return None;
    }
    more.iter()
        .try_fold(len, |a, m| a.checked_add(m.len))
        .filter(|n| *n <= MAX)
}

/// 收下另一台的 `ms` 那一份。`read` 寫入接下來的長度；中斷時不留下
pub fn receive(
    dir: &Path,
    ms: i64,
    len: u64,
    more: Vec<More>,
    read: &mut dyn FnMut(&mut File, u64) -> Result<()>,
) -> Result<()> {
    home::ensure_private_dir(dir)?;
    let _lock = writing(dir)?;
    let tmp = dir.join("dump.tmp");
    let done = fresh(&tmp, |mut f| read(&mut f, len)).and_then(|()| {
        for (n, m) in more.iter().enumerate() {
            fresh(&more_file(dir, ms, n), |mut f| read(&mut f, m.len))?;
        }
        save_index(
            dir,
            ms,
            &Index {
                format: FORMAT,
                databases: more.into_iter().map(|m| m.entry).collect(),
                ..Index::default()
            },
        )?;
        rename(&tmp, &main_file(dir, ms))
    });
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    // 沒收完的也在這裡清掉
    prune(dir);
    done
}

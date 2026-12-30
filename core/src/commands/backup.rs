//! 備份 (`docs/backup.md`)：`uran backup`、daemon 每 15 分鐘的備份與每天的 PostgreSQL dump、把跟著這台設定的主機的備份
//! 存一份到這台，以及還原後暫停的事。儲存的格式在 [`crate::backup`]。
//!
//! 主機之間另開一條 SSH (`uran host serve` 的 [`MODE`])：大量資料不佔用操作與轉送的連線。那一端不經 daemon，
//! 直接讀備份，所以 uran 停著時也還原得回去。只給它跟著設定的那一台。

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;
use uran_web_proto::backup::{RestoredDecide, RestoredView};
use uran_web_proto::wire::Op;

use super::web::{self, Masker, OpResult};
use super::{Context, agent, daemon, flows, host_link, policy, schedules, services, web_chats};
use crate::audit::Audit;
use crate::backup::{self, Backups, CHATS, CHUNK, Cache, MAX_MANIFEST, Manifest, Restored, Scope};
use crate::cli::BackupCmd;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::lock::Lock;
use crate::tasks::Store;
use crate::{process, sanitize, time};

/// ssh 送來的指令：備份的連線
pub const MODE: &str = "backup";
const EVERY_MS: i64 = 15 * 60 * 1000;
/// 失敗多久後再試
const RETRY_MS: i64 = 60 * 1000;
/// 連續失敗這麼久才通知
const TELL_MS: i64 = 60 * 60 * 1000;
const TICK: Duration = Duration::from_secs(20);
const STATE_FILE: &str = "backup.toml";
pub const NOTICE: &str = "backup_failed";
/// 一次要幾塊
const BATCH: usize = 256;
/// 還沒收完就斷線
pub(super) const LOST: &str = "the connection was lost";
/// 一塊不在了 (那一台剛清除舊的備份)
const MISSING: u32 = u32::MAX;
const MAX_LINE: usize = 1024 * 1024;

// ---------------------------------------------------------------- PostgreSQL

/// `~/.uran/backups/postgres/<ms>.dump`
const PG_DIR: &str = "backups/postgres";
const PG_KEEP: usize = 7;
const PG_MAX: u64 = 2 * 1024 * 1024 * 1024;
const PG_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const DB: &str = "agent_db";
const DB_USER: &str = "agent_db_user";
/// 還原時先放在這裡，全部成功才換過去
const DB_NEW: &str = "agent_db_restore";

/// 在 db 容器執行固定的程式
fn db_exec(ctx: &Context, args: &[&str]) -> Result<Command> {
    let mut c = ctx.compose_all()?;
    c.args(["exec", "-T", "db"]).args(args);
    Ok(c)
}

/// 以 postgres 執行一段 SQL (內容固定，不含外部輸入)
pub(super) fn db_sql(ctx: &Context, db: &str, sql: &str) -> Result<String> {
    process::output_bytes_or_reason(
        &mut db_exec(
            ctx,
            &[
                "psql",
                "-X",
                "-A",
                "-t",
                "-v",
                "ON_ERROR_STOP=1",
                "-U",
                "postgres",
                "-d",
                db,
                "-c",
                sql,
            ],
        )?,
        Duration::from_secs(120),
    )
    .map_err(|why| Error::new(format!("the database {why}")))
    .and_then(|o| String::from_utf8(o).map_err(|_| Error::new("the database: non UTF-8 output")))
    .map(|s| s.trim().to_string())
}

fn dumps(dir: &Path) -> Vec<i64> {
    let mut out: Vec<i64> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".dump")?.parse().ok())
        .collect();
    out.sort_unstable_by(|a, b| b.cmp(a));
    out
}

fn dump_path(dir: &Path, ms: i64) -> PathBuf {
    dir.join(format!("{ms}.dump"))
}

/// 主機 `name` 的資料庫換成這台的內容之前的備份
fn host_dumps(home: &Home, name: &str) -> PathBuf {
    Backups::host(home, name).path("postgres")
}

/// `dir` 正在寫入一份 (`dump.tmp`)；其他人在寫時等它
fn dumping(dir: &Path) -> Result<Lock> {
    Lock::wait_at(
        &dir.join("lock"),
        "another backup of the database is running",
        PG_TIMEOUT.as_secs(),
    )
}

/// 備份一份。以 agent 的帳號 (不是 superuser) 執行：資料庫的內容由 agent 決定
pub(super) fn dump(ctx: &Context) -> Result<i64> {
    let size: u64 = db_sql(ctx, "postgres", &format!("SELECT pg_database_size('{DB}')"))?
        .parse()
        .map_err(|_| Error::new("the database did not report its size"))?;
    if size > PG_MAX {
        return Err(Error::new(format!(
            "the database is {} (over 2 GiB), so it is not backed up; back it up yourself with pg_dump (uran db forward)",
            bytes(size)
        )));
    }
    let dir = ctx.path(PG_DIR);
    home::ensure_private_dir(&ctx.path(backup::DIR))?;
    home::ensure_private_dir(&dir)?;
    // 定時備份、還原前與換主庫前都會備份：一次一份
    let _lock = dumping(&dir)?;
    let tmp = dir.join("dump.tmp");
    let _ = std::fs::remove_file(&tmp);
    home::write_new_private(&tmp, b"")?;
    let out = home::open_append_nofollow(&tmp)?;
    let done = process::run_files(
        &mut db_exec(ctx, &["pg_dump", "-U", DB_USER, "-d", DB, "-Fc"])?,
        Stdio::null(),
        out.into(),
        PG_TIMEOUT,
    );
    if let Err(e) = done {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    let ms = dumps(&dir).first().map_or(0, |l| l + 1).max(time::now_ms());
    std::fs::rename(&tmp, dump_path(&dir, ms)).map_err(|e| Error::io(tmp.display(), e))?;
    for old in dumps(&dir).into_iter().skip(PG_KEEP) {
        let _ = std::fs::remove_file(dump_path(&dir, old));
    }
    Ok(ms)
}

/// `uran db restore`：先還原到新的資料庫，全部成功才換過去；換之前另存一份目前的
pub fn restore_db(ctx: &Context, at: &str) -> Result<()> {
    if !ctx.cfg.db.enabled || !services::running_services(ctx)?.iter().any(|s| s == "db") {
        return Err(Error::new("the database is not running (uran db enable, uran start)"));
    }
    if crate::db_pair::load(&ctx.home).is_some_and(|p| p.role == crate::db_pair::Role::Standby) {
        return Err(Error::new(
            "the database here is a copy; restore on the computer with the primary (uran db standby shows it)",
        ));
    }
    let hosts = Backups::hosts(&ctx.home).into_iter().map(|h| host_dumps(&ctx.home, &h));
    let (dir, ms) = std::iter::once(ctx.path(PG_DIR))
        .chain(hosts)
        .find_map(|d| backup::find(&dumps(&d), at).map(|ms| (d, ms)))
        .ok_or_else(|| none_at(at))?;
    let file = home::open_nofollow(&dump_path(&dir, ms))?;
    // 先另存：保留的份數滿了時，要還原的那一份已經開著，刪掉也讀得到
    let before = dump(ctx)?;
    let sql = |s: &str| db_sql(ctx, "postgres", s).map(drop);
    sql(&format!("DROP DATABASE IF EXISTS {DB_NEW} WITH (FORCE)"))?;
    sql(&format!("CREATE DATABASE {DB_NEW} OWNER {DB_USER}"))?;
    sql(&format!("REVOKE ALL ON DATABASE {DB_NEW} FROM PUBLIC"))?;
    let filled = process::run_files(
        &mut db_exec(
            ctx,
            &[
                "pg_restore",
                "-U",
                DB_USER,
                "-d",
                DB_NEW,
                "--single-transaction",
                "--exit-on-error",
            ],
        )?,
        file.into(),
        Stdio::null(),
        PG_TIMEOUT,
    );
    if let Err(e) = filled {
        let _ = sql(&format!("DROP DATABASE IF EXISTS {DB_NEW} WITH (FORCE)"));
        return Err(Error::new(format!("the database was not changed: {}", e.0)));
    }
    sql(&format!("DROP DATABASE IF EXISTS {DB} WITH (FORCE)"))?;
    sql(&format!("ALTER DATABASE {DB_NEW} RENAME TO {DB}"))?;
    println!("restored the database from {}", backup::stamp(ms));
    println!("the data before it: uran db restore {}", backup::stamp(before));
    Ok(())
}

// ---------------------------------------------------------------- 命令

fn none_at(at: &str) -> Error {
    Error::new(format!(
        "no backup at {}; uran backup list shows them",
        sanitize::terminal_safe(at)
    ))
}

pub(super) fn bytes(n: u64) -> String {
    match n {
        0..=1_048_575 => format!("{} KB", n.div_ceil(1024)),
        1_048_576..=1_073_741_823 => format!("{} MB", n.div_ceil(1 << 20)),
        _ => format!("{:.1} GB", n as f64 / (1u64 << 30) as f64),
    }
}

pub fn run(ctx: &mut Context, cmd: BackupCmd) -> Result<()> {
    match cmd {
        BackupCmd::List => {
            list(ctx);
            Ok(())
        }
        BackupCmd::Restore { time, host: None } => restore(ctx, &time),
        BackupCmd::Restore { time, host: Some(h) } => restore_host(ctx, &time, &h),
    }
}

fn list(ctx: &Context) {
    let show = |b: &Backups, name: &str| {
        for ms in b.list() {
            match b.load(ms) {
                Ok(m) => println!(
                    "{}\t{name}\t{}{}{}",
                    backup::stamp(ms),
                    bytes(m.size()),
                    if m.before_restore { "\tbefore a restore" } else { "" },
                    match m.skipped.len() {
                        0 => String::new(),
                        n => format!("\t{n} files not included"),
                    }
                ),
                Err(e) => println!("{}\t{name}\t{}", backup::stamp(ms), sanitize::terminal_safe(&e.0)),
            }
        }
    };
    show(&Backups::local(&ctx.home), "this computer");
    for h in Backups::hosts(&ctx.home) {
        show(&Backups::host(&ctx.home, &h), &h);
    }
    let show = |dir: &Path, name: &str| {
        for ms in dumps(dir) {
            let n = std::fs::metadata(dump_path(dir, ms)).map_or(0, |m| m.len());
            println!("{}\tPostgreSQL{name}\t{}", backup::stamp(ms), bytes(n));
        }
    };
    show(&ctx.path(PG_DIR), "");
    for h in Backups::hosts(&ctx.home) {
        show(&host_dumps(&ctx.home, &h), &format!(" of {h}"));
    }
    if !enabled(&ctx.home) {
        println!("automatic backups are off (backup.enabled)");
        return;
    }
    let s = state(&ctx.home);
    for p in [&s.problem, &s.db_problem].into_iter().flatten() {
        println!("problem: {}", sanitize::terminal_safe(p));
    }
    if Backups::local(&ctx.home).list().is_empty() {
        println!("no backups yet; uran makes one every 15 minutes while it runs");
    }
}

/// 還原會換掉資料庫與對話：任何服務在執行時都不可以
fn require_stopped(ctx: &Context) -> Result<()> {
    let stop = || Error::new("uran is running; run uran stop first");
    if daemon::running(ctx)?.is_some() {
        return Err(stop());
    }
    // 引擎沒有啟動時，容器也不會在執行
    if ctx.engine().is_ok() && !services::running_services(ctx)?.is_empty() {
        return Err(stop());
    }
    Ok(())
}

fn restore(ctx: &mut Context, at: &str) -> Result<()> {
    let _lock = policy::lock_and_reload(ctx)?;
    require_stopped(ctx)?;
    let b = Backups::local(&ctx.home);
    let ms = backup::find(&b.list(), at).ok_or_else(|| none_at(at))?;
    let m = b.load(ms)?;
    let _own = b.lock()?;
    // 設定跟著別台時，設定由那一台送來
    let scope = if ctx.cfg.host_access.follows.is_some() {
        Scope::Data
    } else {
        Scope::All
    };
    let r = apply(ctx, &b, &m, scope)?;
    print!("{}", report(&r, "uran start"));
    Ok(())
}

fn apply(ctx: &Context, b: &Backups, m: &Manifest, scope: Scope) -> Result<Restored> {
    let ws = agent::workspace_path(&ctx.cfg).ok();
    let r = b.restore(&ctx.home, ws.as_deref(), m, scope, &Backups::local(&ctx.home))?;
    // 還原後的記憶比較舊：不能當成你把新的刪除了
    super::memories::forget(&ctx.home, None)?;
    if let Ok(a) = Audit::open_host(&ctx.home.root) {
        a.record(
            "backup_restore",
            json!({"backup": time::rfc3339(m.created_ms), "chats": r.chats}),
        );
    }
    Ok(r)
}

fn report(r: &Restored, start: &str) -> String {
    let mut out = format!("restored {} chats\n", r.chats);
    if r.paused + r.approvals > 0 {
        out += &format!(
            "{} unfinished items are paused and {} approvals wait again, because they may already have run after this backup; decide them in the inbox of the WebUI\n",
            r.paused, r.approvals
        );
    }
    if let Some(ms) = r.before_ms {
        out += &format!(
            "the data before the restore: uran backup restore {}\n",
            backup::stamp(ms)
        );
    }
    for s in &r.skipped {
        out += &format!("not restored: {}\n", sanitize::terminal_safe(s));
    }
    out + &format!("next: {start}\n")
}

/// 把存在這台的備份還原到那一台
fn restore_host(ctx: &Context, at: &str, name: &str) -> Result<()> {
    if !ctx.cfg.hosts.contains_key(name) {
        return Err(Error::new(format!(
            "{} is not one of the hosts; add it first (uran host add)",
            sanitize::terminal_safe(name)
        )));
    }
    let b = Backups::host(&ctx.home, name);
    let ms = backup::find(&b.list(), at).ok_or_else(|| none_at(at))?;
    let m = b.load(ms)?;
    // 送出途中不讓 daemon 清除舊的
    let _lock = b.lock()?;
    super::memories::forget(&ctx.home, Some(name))?;
    let r = host_link::connect(&ctx.home, &ctx.cfg, name)?
        .side(&ctx.home, MODE, |p| push(p, &b, &m))
        .map_err(|e| Error::new(format!("{name}: {}", e.0)))?;
    print!("{}", report(&r, &format!("uran start on {name}")));
    Ok(())
}

// ---------------------------------------------------------------- 傳送

/// 要求的一方送出的
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Ask {
    /// PostgreSQL 的這一份備份
    Dump { at: i64 },
    /// 最新的一份；和 `have` 相同時不必送
    Latest { have: Option<i64> },
    /// 這幾塊的內容
    Get(Vec<String>),
    /// 還原接下來的 `len` bytes 這份清單
    Restore { len: u64 },
    /// 各 Agent 的記憶；內容的 digest 和 `have` 相同的不必送 ([`super::memories`])
    Memory { have: BTreeMap<String, String> },
    /// 寫入接下來的 `len` bytes ([`super::memories::Patch`])
    Remember { len: u64 },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Tell {
    /// 接在後面的 `len` bytes
    Dump {
        len: u64,
    },
    /// 沒有更新的
    None,
    /// 清單，接在後面的 `len` bytes
    Manifest {
        len: u64,
    },
    /// 還原的一方還缺這幾塊
    Need(Vec<String>),
    Restored(Restored),
    /// 接在後面的 `len` bytes ([`super::memories::Theirs`])
    Memory {
        len: u64,
    },
    Remembered(super::memories::Outcome),
    Error(String),
}

/// 兩端都不信任對方送來的長度與內容
pub struct Pipe<R: Read, W: Write> {
    from: BufReader<R>,
    to: W,
}

impl<R: Read, W: Write> Pipe<R, W> {
    pub fn new(from: R, to: W) -> Self {
        Self {
            from: BufReader::new(from),
            to,
        }
    }

    fn io(e: std::io::Error) -> Error {
        Error::io("the connection", e)
    }

    pub(super) fn send(&mut self, m: &impl Serialize) -> Result<()> {
        let mut line = serde_json::to_vec(m).map_err(|e| Error::new(e.to_string()))?;
        line.push(b'\n');
        self.to
            .write_all(&line)
            .and_then(|()| self.to.flush())
            .map_err(Self::io)
    }

    /// 一行；對方結束時為 `None`
    pub(super) fn line<T: serde::de::DeserializeOwned>(&mut self) -> Result<Option<T>> {
        let mut line = Vec::new();
        self.from
            .by_ref()
            .take(MAX_LINE as u64)
            .read_until(b'\n', &mut line)
            .map_err(Self::io)?;
        if line.is_empty() {
            return Ok(None);
        }
        serde_json::from_slice(&line)
            .map(Some)
            .map_err(|_| Error::new("the other side did not answer like uran"))
    }

    pub(super) fn told(&mut self) -> Result<Tell> {
        match self.line()? {
            Some(Tell::Error(why)) => Err(Error::new(sanitize::terminal_safe(&why))),
            Some(t) => Ok(t),
            None => Err(Error::new(LOST)),
        }
    }

    pub(super) fn body(&mut self, len: u64, max: u64) -> Result<Vec<u8>> {
        if len > max {
            return Err(Error::new("the other side sent too much"));
        }
        let mut out = Vec::new();
        self.from.by_ref().take(len).read_to_end(&mut out).map_err(Self::io)?;
        if out.len() as u64 != len {
            return Err(Error::new(LOST));
        }
        Ok(out)
    }

    /// 一行，後面接著內容
    pub(super) fn send_with(&mut self, m: &impl Serialize, body: &[u8]) -> Result<()> {
        self.send(m)?;
        self.to.write_all(body).and_then(|()| self.to.flush()).map_err(Self::io)
    }

    fn send_chunk(&mut self, data: Option<&[u8]>) -> Result<()> {
        let n = data.map_or(MISSING, |d| d.len() as u32);
        self.to
            .write_all(&n.to_be_bytes())
            .and_then(|()| self.to.write_all(data.unwrap_or_default()))
            .map_err(Self::io)
    }

    /// 收下一塊並比對
    fn take_chunk(&mut self, b: &Backups, hash: &str, size: u64) -> Result<()> {
        let head = self.body(4, 4)?;
        let n = u32::from_be_bytes(head.try_into().unwrap_or_default());
        if n == MISSING {
            return Err(Error::new("that backup was just replaced by a newer one; try again"));
        }
        if u64::from(n) != size {
            return Err(Error::new("the other side sent content of another size"));
        }
        let data = self.body(size, CHUNK as u64)?;
        b.put_as(hash, &data)
    }
}

/// 另一台換成主庫的內容之前的備份 (`at`)，在這台也存一份：可以用 `uran db restore` 還原
pub fn pull_dump<R: Read, W: Write>(p: &mut Pipe<R, W>, home: &Home, name: &str, at: i64) -> Result<()> {
    let dir = host_dumps(home, name);
    if dumps(&dir).contains(&at) {
        return Ok(());
    }
    p.send(&Ask::Dump { at })?;
    let len = match p.told()? {
        Tell::Dump { len } => len,
        Tell::None => return Err(Error::new("the backup of the old database is no longer there")),
        _ => return Err(Error::new("the other side did not answer like uran")),
    };
    if len > PG_MAX {
        return Err(Error::new("the other side sent too much"));
    }
    let kept = Backups::host(home, name);
    if kept.room(len).is_err() {
        let _lock = kept.lock()?;
        kept.prune(time::now_ms(), time::display_offset())?;
        kept.room(len)?;
    }
    home::ensure_private_dir(&dir)?;
    let _lock = dumping(&dir)?;
    let tmp = dir.join("dump.tmp");
    let _ = std::fs::remove_file(&tmp);
    home::write_new_private(&tmp, b"")?;
    let mut out = home::open_append_nofollow(&tmp)?;
    let got = std::io::copy(&mut p.from.by_ref().take(len), &mut out).map_err(Pipe::<R, W>::io);
    if got.as_ref().ok() != Some(&len) {
        let _ = std::fs::remove_file(&tmp);
        got?;
        return Err(Error::new(LOST));
    }
    std::fs::rename(&tmp, dump_path(&dir, at)).map_err(|e| Error::io(tmp.display(), e))?;
    for old in dumps(&dir).into_iter().skip(PG_KEEP) {
        let _ = std::fs::remove_file(dump_path(&dir, old));
    }
    Ok(())
}

/// `m` 還缺的塊
fn missing(b: &Backups, m: &Manifest) -> Vec<(String, u64)> {
    let all = m.chunks().into_iter().filter(|(c, n)| !b.has(c, *n));
    all.map(|(c, n)| (c.to_string(), n)).collect()
}

/// 要求的一方：拿最新的一份。沒有新的為 `false`
pub fn pull<R: Read, W: Write>(p: &mut Pipe<R, W>, b: &Backups) -> Result<bool> {
    let _lock = b.lock()?;
    let have = b.list().first().copied();
    p.send(&Ask::Latest { have })?;
    let len = match p.told()? {
        Tell::None => return Ok(false),
        Tell::Manifest { len } => len,
        _ => return Err(Error::new("the other side did not answer like uran")),
    };
    let m = backup::parse(&p.body(len, MAX_MANIFEST)?)?;
    let now = time::now_ms();
    if m.created_ms > now + 3_600_000 {
        return Err(Error::new(
            "its clock is more than an hour ahead of this computer; fix the clock there",
        ));
    }
    let more = |need: &[(String, u64)]| need.iter().map(|n| n.1).sum();
    let mut need = missing(b, &m);
    // 滿了：先清掉到期的，否則之後都收不進來，也不會再清。清理也會刪掉上次收到一半的塊，所以重新看缺哪些
    if b.room(more(&need)).is_err() {
        b.prune(now, time::display_offset())?;
        need = missing(b, &m);
        b.room(more(&need))?;
    }
    for part in need.chunks(BATCH) {
        p.send(&Ask::Get(part.iter().map(|n| n.0.clone()).collect()))?;
        for (c, n) in part {
            p.take_chunk(b, c, *n)?;
        }
    }
    b.save(&m)?;
    b.prune(now, time::display_offset())?;
    Ok(true)
}

/// 要求的一方：把 `m` 還原到那一台
fn push<R: Read, W: Write>(p: &mut Pipe<R, W>, b: &Backups, m: &Manifest) -> Result<Restored> {
    // 送出之前先確認整份完好
    let sizes = m.chunks();
    for (c, n) in &sizes {
        b.get(c, *n)?;
    }
    let text = serde_json::to_vec(m).map_err(|e| Error::new(e.to_string()))?;
    if let Err(e) = p.send_with(&Ask::Restore { len: text.len() as u64 }, &text) {
        // 還沒送完它就拒絕並結束了：說明它的原因，不是連線中斷
        return Err(p.told().err().filter(|why| why.0 != LOST).unwrap_or(e));
    }
    loop {
        match p.told()? {
            Tell::Restored(r) => return Ok(r),
            Tell::Need(list) => {
                for c in &list {
                    let n = sizes
                        .get(c.as_str())
                        .ok_or_else(|| Error::new("the other side asked for unknown content"))?;
                    p.send_chunk(Some(&b.get(c, *n)?))?;
                }
                p.to.flush().map_err(Pipe::<R, W>::io)?;
            }
            _ => return Err(Error::new("the other side did not answer like uran")),
        }
    }
}

/// 被連的一方 (`uran host serve` 的 [`MODE`])。`key`：對方的 key，只回應設定跟著的那一台
pub fn serve(key: &str) -> Result<()> {
    let home = Home::open()?;
    let mut p = Pipe::new(std::io::stdin(), std::io::stdout());
    let allowed = |home: &Home| {
        Config::load_readonly(home)
            .is_ok_and(|c| c.host_access.enabled && c.host_access.follows.as_deref() == Some(key))
    };
    let done = answer(&mut p, &home, &|| allowed(&home), &|b, m| {
        let mut ctx = Context::load()?;
        let _lock = policy::lock_and_reload(&mut ctx)?;
        require_stopped(&ctx)?;
        // 在取得鎖之後再看一次：期間可能已收回
        if !allowed(&ctx.home) {
            return Err(Error::new(NOT_FOLLOWING));
        }
        apply(&ctx, b, m, Scope::Data)
    });
    if let Err(e) = &done {
        let _ = p.send(&Tell::Error(e.0.clone()));
    }
    done
}

const NOT_FOLLOWING: &str = "the settings there do not follow this computer (uran host allow --follow)";

fn answer<R: Read, W: Write>(
    p: &mut Pipe<R, W>,
    home: &Home,
    allowed: &dyn Fn() -> bool,
    restore: &dyn Fn(&Backups, &Manifest) -> Result<Restored>,
) -> Result<()> {
    let b = Backups::local(home);
    let mut sizes = BTreeMap::new();
    while let Some(ask) = p.line()? {
        if !allowed() {
            return Err(Error::new(NOT_FOLLOWING));
        }
        match ask {
            Ask::Latest { have } => {
                let Some(ms) = b.list().first().copied().filter(|ms| Some(*ms) != have) else {
                    p.send(&Tell::None)?;
                    continue;
                };
                let m = b.load(ms)?;
                sizes = m.chunks().into_iter().map(|(c, n)| (c.to_string(), n)).collect();
                let text = serde_json::to_vec(&m).map_err(|e| Error::new(e.to_string()))?;
                p.send_with(&Tell::Manifest { len: text.len() as u64 }, &text)?;
            }
            Ask::Get(list) => {
                for c in list {
                    // 只送剛才那份清單裡的
                    let data = sizes.get(&c).and_then(|n| b.get(&c, *n).ok());
                    p.send_chunk(data.as_deref())?;
                }
                p.to.flush().map_err(Pipe::<R, W>::io)?;
            }
            Ask::Restore { len } => {
                let m = backup::parse(&p.body(len, MAX_MANIFEST)?)?;
                let _lock = b.lock()?;
                for part in missing(&b, &m).chunks(BATCH) {
                    p.send(&Tell::Need(part.iter().map(|n| n.0.clone()).collect()))?;
                    for (c, n) in part {
                        p.take_chunk(&b, c, *n)?;
                    }
                }
                let r = restore(&b, &m)?;
                p.send(&Tell::Restored(r))?;
            }
            Ask::Dump { at } => {
                let dir = home.path(PG_DIR);
                // 只送換成對方的內容之前的那一份
                let asked = crate::db_pair::load(home).is_some_and(|p| p.dumped == Some(at));
                if !asked || !dumps(&dir).contains(&at) {
                    p.send(&Tell::None)?;
                    continue;
                }
                let file = home::open_nofollow(&dump_path(&dir, at))?;
                let len = file.metadata().map_err(Pipe::<R, W>::io)?.len();
                p.send(&Tell::Dump { len })?;
                let sent = std::io::copy(&mut file.take(len), &mut p.to).map_err(Pipe::<R, W>::io)?;
                if sent != len {
                    return Err(Error::new(LOST));
                }
                p.to.flush().map_err(Pipe::<R, W>::io)?;
            }
            Ask::Memory { have } => super::memories::tell(p, home, &have)?,
            Ask::Remember { len } => super::memories::remember(p, home, len)?,
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- daemon

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct State {
    /// 上次成功的時間 (沒有改變、不必另存的也算)
    done_ms: i64,
    /// 開始連續失敗的時間與原因
    failed_ms: Option<i64>,
    problem: Option<String>,
    told: bool,
    db_ms: i64,
    db_problem: Option<String>,
}

fn state(home: &Home) -> State {
    home::read_state(home, STATE_FILE).unwrap_or_default()
}

/// daemon：每 15 分鐘備份一次，每天一份 PostgreSQL
pub(super) fn watch(ctx: &Context) {
    let mut w = Watch::default();
    loop {
        w.tick(ctx, time::now_ms());
        std::thread::sleep(TICK);
    }
}

/// `backup.enabled`，每次重讀。設定讀不到時照樣備份
fn enabled(home: &Home) -> bool {
    Config::load_readonly(home).map_or(true, |c| c.backup.enabled)
}

#[derive(Default)]
struct Watch {
    cache: Cache,
    tried: i64,
    db_tried: i64,
}

impl Watch {
    /// 關掉時略過；還原前、換主庫前的備份不經過這裡
    fn tick(&mut self, ctx: &Context, now: i64) {
        if !enabled(&ctx.home) {
            return;
        }
        let mut s = state(&ctx.home);
        // 時鐘往回調過時也要備份
        if (now - s.done_ms).abs() >= EVERY_MS && (now - self.tried).abs() >= RETRY_MS {
            self.tried = now;
            let done = once(ctx, &mut self.cache, now);
            settle(ctx, &mut s, done, now);
        }
        // 啟動後等一輪，資料庫才起得來；失敗的每小時再試
        if (now - s.db_ms).abs() >= time::DAY_MS && (now - self.db_tried).abs() >= TELL_MS {
            let running =
                ctx.applied().db.enabled && services::running_services(ctx).is_ok_and(|l| l.iter().any(|x| x == "db"));
            if running {
                self.db_tried = now;
                let done = dump(ctx).map(drop);
                let new = done.err().map(|e| e.0);
                match &new {
                    None => s.db_ms = now,
                    Some(why) if s.db_problem != new => tell(ctx, &format!("the PostgreSQL backup failed: {why}")),
                    _ => {}
                }
                s.db_problem = new;
                save(ctx, &s);
            }
        }
    }
}

fn once(ctx: &Context, cache: &mut Cache, now: i64) -> Result<()> {
    let b = Backups::local(&ctx.home);
    let _lock = b.lock()?;
    let ws = agent::workspace_path(&ctx.applied()).ok();
    if b.create(&ctx.home, ws.as_deref(), cache, false)?.is_some() {
        b.prune(now, time::display_offset())?;
    }
    Ok(())
}

fn settle(ctx: &Context, s: &mut State, done: Result<()>, now: i64) {
    match done {
        Ok(()) => {
            *s = State {
                done_ms: now,
                db_ms: s.db_ms,
                db_problem: s.db_problem.take(),
                ..State::default()
            };
        }
        Err(e) => {
            if s.problem.as_deref() != Some(&e.0) {
                dlog!("backup: {}", sanitize::terminal_safe(&e.0));
            }
            let since = *s.failed_ms.get_or_insert(now);
            if !s.told && now - since >= TELL_MS {
                s.told = true;
                tell(ctx, &format!("no backup for an hour: {}", e.0));
            }
            s.problem = Some(e.0);
        }
    }
    save(ctx, s);
}

fn save(ctx: &Context, s: &State) {
    if let Err(e) = home::write_state(&ctx.home, STATE_FILE, s) {
        dlog!("backup: {}", sanitize::terminal_safe(&e.0));
    }
}

fn tell(ctx: &Context, text: &str) {
    dlog!("backup: {}", sanitize::terminal_safe(text));
    if let Err(e) = Store::open(&ctx.home).and_then(|s| s.notice_add("uran", NOTICE, text, None)) {
        dlog!("backup: {}", sanitize::terminal_safe(&e.0));
    }
}

// ---------------------------------------------------------------- 斷線時看舊對話

/// 從備份取出來看的地方 (`backups/hosts/<名稱>/view/`)，和各份備份分開，可以隨時刪除
const VIEW: &str = "view";
const VIEW_STAMP: &str = "backup-view.toml";

/// 取出來的是哪一份
#[derive(PartialEq, Eq, Serialize, Deserialize)]
struct Viewed {
    ms: i64,
}

static VIEWING: Mutex<()> = Mutex::new(());

/// 連不上的主機的對話：從它最新的備份讀。不是對話的讀取，或沒有備份、讀不出來時為 `None` (照實回報連不上)
pub(super) fn offline(ctx: &Context, name: &str, op: &Op) -> Option<OpResult> {
    let chat = match op {
        Op::ChatsList(_) => None,
        Op::ChatsThreads(_) => None,
        Op::ChatsEvents(a) => Some(a.id.as_str()),
        Op::ChatsImage(a) => Some(a.id.as_str()),
        _ => return None,
    };
    let there = match view(&ctx.home, name, chat) {
        Ok(c) => c?,
        Err(e) => {
            dlog!("host {name}: backup: {}", sanitize::terminal_safe(&e.0));
            return None;
        }
    };
    Some(match op {
        Op::ChatsList(a) => web_chats::list(&there, a.all),
        Op::ChatsThreads(a) => web_chats::threads(&there, a),
        Op::ChatsEvents(a) => web_chats::events(&there, a),
        Op::ChatsImage(a) => web_chats::image(&there, a),
        _ => return None,
    })
}

/// 取出最新的一份；`chat`：另外取出這段對話的檔案 (全部可能有好幾 GB，看到才取)
fn view(home: &Home, name: &str, chat: Option<&str>) -> Result<Option<Context>> {
    let b = Backups::host(home, name);
    let Some(ms) = b.list().first().copied() else {
        return Ok(None);
    };
    let _one = VIEWING.lock().unwrap_or_else(|e| e.into_inner());
    let root = b.path(VIEW);
    let mut there = Home::open_at(&root)?;
    let m = b.load(ms)?;
    if home::read_state(&there, VIEW_STAMP) != Some(Viewed { ms }) {
        std::fs::remove_dir_all(&root).map_err(|e| Error::io(root.display(), e))?;
        there = Home::open_at(&root)?;
        for f in [backup::TASKS, backup::SETTINGS] {
            if let Some(e) = m.files.get(f) {
                b.extract(e, &there.path(f))?;
            }
        }
        Store::open(&there)?.rest_chats()?;
        home::write_state(&there, VIEW_STAMP, &Viewed { ms })?;
    }
    if let Some(id) = chat {
        let mine = |p: &str| {
            p.strip_prefix(CHATS)
                .and_then(|f| f.strip_prefix(id))
                .is_some_and(|rest| rest.starts_with('.') && !rest.contains('/'))
        };
        home::create_dirs_nofollow(&there.root, std::path::Path::new(CHATS))?;
        for (p, e) in m.files.iter().filter(|(p, _)| mine(p)) {
            let to = there.path(p);
            if std::fs::symlink_metadata(&to).is_err() {
                // 取到一半中斷的不會被當成完整的
                let tmp = to.with_extension("part");
                let _ = std::fs::remove_file(&tmp);
                b.extract(e, &tmp)?;
                std::fs::rename(&tmp, &to).map_err(|e| Error::io(to.display(), e))?;
            }
        }
    }
    let cfg = Config::load_readonly(&there)?;
    Ok(Some(Context::with(there, cfg)))
}

// ---------------------------------------------------------------- 還原後暫停的事

pub(super) fn restored_views(ctx: &Context, mask: &Masker) -> OpResult {
    let store = Store::open(&ctx.home).map_err(web::internal)?;
    let mut out = Vec::new();
    for h in store.restored().map_err(web::internal)? {
        let chat = match &h.chat {
            Some(c) => store.chat(c).map_err(web::internal)?,
            None => None,
        };
        out.push(RestoredView {
            id: h.id.max(0) as u64,
            kind: h.kind,
            agent: h.agent.or_else(|| chat.as_ref().map(|c| c.agent.clone())),
            title: chat.map(|c| mask.text(&c.title, 200)),
            chat: h.chat,
            text: mask.text(&h.label, 500),
        });
    }
    web::to_value(out)
}

/// 繼續或不做
pub(super) fn restored_decide(ctx: &Context, actor: &uran_web_proto::Username, a: &RestoredDecide) -> OpResult {
    let store = Store::open(&ctx.home).map_err(web::internal)?;
    let h = store
        .restored_get(web::id_i64(a.id))
        .map_err(web::internal)?
        .ok_or("already decided")?;
    web::audit_first(
        ctx,
        "restored_decide",
        Some(actor),
        json!({"id": h.id, "kind": h.kind, "resume": a.resume}),
    )?;
    let id = h.target.unwrap_or_default();
    let done = || -> Result<()> {
        // 先處理原本的一筆：失敗時仍留在清單。排程、流程與任務可能已經從它們自己的頁面處理了
        match h.kind.as_str() {
            "schedule" | "watch" if a.resume => schedules::resume(ctx, &store, id)?,
            "watch" => drop(store.schedule_remove(id)?),
            "wake" => store.wake_restore(id, a.resume)?,
            "flow" if !a.resume => flows::stop_restored(&store, id)?,
            "task" if a.resume => store.set_held(id, false)?,
            "task" if store.get(id)?.is_some_and(|t| t.held) => store.cancel(id)?,
            _ => {}
        }
        store.restored_done(&h, a.resume)
    };
    done().map_err(|e| sanitize::terminal_safe(&e.0))?;
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::os::unix::net::UnixStream;

    use super::*;

    struct Side {
        _tmp: tempfile::TempDir,
        home: Home,
    }

    fn side() -> Side {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        drop(Store::open(&home).unwrap());
        Side { _tmp: tmp, home }
    }

    fn snapshot(home: &Home) -> Manifest {
        let b = Backups::local(home);
        let _l = b.lock().unwrap();
        b.create(home, None, &mut Cache::default(), true).unwrap().unwrap()
    }

    /// 兩端接起來：`there` 是被連的一方
    fn talk<T>(
        there: &Home,
        allowed: &(dyn Fn() -> bool + Sync),
        f: impl FnOnce(&mut Pipe<UnixStream, UnixStream>) -> Result<T>,
    ) -> Result<T> {
        let (a, b) = UnixStream::pair().unwrap();
        std::thread::scope(|s| {
            s.spawn(move || {
                let mut p = Pipe::new(b.try_clone().unwrap(), b);
                let done = answer(&mut p, there, allowed, &|b, m| {
                    b.restore(there, None, m, Scope::Data, b)
                });
                if let Err(e) = done {
                    let _ = p.send(&Tell::Error(e.0));
                }
            });
            f(&mut Pipe::new(a.try_clone().unwrap(), a))
        })
    }

    /// 對方照 `reply` 回答 (不看問什麼)
    fn liar<T>(reply: Vec<u8>, f: impl FnOnce(&mut Pipe<&[u8], Vec<u8>>) -> Result<T>) -> Result<T> {
        f(&mut Pipe::new(&reply[..], Vec::new()))
    }

    #[test]
    fn a_host_backup_is_copied_and_restored_there() {
        let (here, there) = (side(), side());
        Store::open(&there.home)
            .unwrap()
            .notice_add("uran", "k", "kept text", None)
            .unwrap();
        let m = snapshot(&there.home);
        let kept = Backups::host(&here.home, "vm1");
        assert!(talk(&there.home, &|| true, |p| pull(p, &kept)).unwrap());
        assert_eq!(kept.load(m.created_ms).unwrap(), m);
        assert!(!talk(&there.home, &|| true, |p| pull(p, &kept)).unwrap(), "nothing new");

        // 那一台的備份整個不見了，仍能從這台還原
        std::fs::remove_dir_all(there.home.path(backup::DIR)).unwrap();
        Store::open(&there.home)
            .unwrap()
            .notice_add("uran", "k", "written later", None)
            .unwrap();
        talk(&there.home, &|| true, |p| push(p, &kept, &m)).unwrap();
        let texts: Vec<String> = Store::open(&there.home)
            .unwrap()
            .notices(9)
            .unwrap()
            .into_iter()
            .map(|n| n.text)
            .collect();
        assert_eq!(texts, ["kept text"], "replaced by the backup");
    }

    /// 滿了時先清掉到期的再收，不會從此收不進來；清了仍放不下時拒絕
    #[test]
    fn a_full_store_drops_old_backups_first() {
        let (here, there) = (side(), side());
        let add = |n: i64| {
            let c = rusqlite::Connection::open(there.home.path("state/tasks.db")).unwrap();
            c.execute_batch(&format!(
                "DROP TABLE IF EXISTS big; CREATE TABLE big (x); WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1000)
                 INSERT INTO big SELECT randomblob(4000) FROM n; -- {n}"
            ))
            .unwrap();
            drop(c);
            let m = snapshot(&there.home);
            (m.created_ms, m.chunks().values().sum::<u64>())
        };
        let kept = || Backups::host(&here.home, "vm1");
        let get = |b: &Backups| talk(&there.home, &|| true, |p| pull(p, b));
        let (first, size) = add(1);
        get(&kept()).unwrap();
        let (second, _) = add(2);
        get(&kept()).unwrap();
        assert_eq!(kept().list(), [second, first]);
        // 第一份是 40 天前的
        let mut m = kept().load(first).unwrap();
        m.created_ms = first - 40 * crate::time::DAY_MS;
        kept().save(&m).unwrap();
        std::fs::remove_file(kept().path("snapshots").join(format!("{first}.json"))).unwrap();
        let (third, _) = add(3);
        assert!(get(&kept().limit(size * 5 / 2)).unwrap());
        assert_eq!(kept().list(), [third, second]);
        add(4);
        let e = get(&kept().limit(size * 5 / 2)).unwrap_err().0;
        assert!(e.contains("would take more than"), "{e}");
        assert_eq!(kept().list(), [third, second], "nothing that is still needed is lost");
    }

    /// 換掉之前的資料庫另存一份：只拿得到換掉前的那一份，中斷時不留下半份
    #[test]
    fn the_replaced_database_is_kept_here_too() {
        use crate::db_pair::{Pair, Role};
        let (here, there) = (side(), side());
        let dir = there.home.path(PG_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dump_path(&dir, 5), b"old data").unwrap();
        std::fs::write(dump_path(&dir, 6), b"another").unwrap();
        let get = |at| talk(&there.home, &|| true, |p| pull_dump(p, &here.home, "vm1", at));
        assert!(get(5).is_err(), "nothing was replaced");
        crate::db_pair::update(&there.home, |x| {
            *x = Some(Pair {
                dumped: Some(5),
                ..Pair::new("key:k", Role::Standby)
            });
            Ok(())
        })
        .unwrap();
        assert!(get(6).is_err(), "not the one before the copy");
        get(5).unwrap();
        let kept = host_dumps(&here.home, "vm1");
        assert_eq!(std::fs::read(dump_path(&kept, 5)).unwrap(), b"old data");
        std::fs::remove_file(dump_path(&dir, 5)).unwrap();
        get(5).unwrap();
        assert!(talk(&there.home, &|| false, |p| pull_dump(p, &here.home, "vm2", 5)).is_err());

        let tell = |len: u64, body: &[u8]| {
            let mut out = serde_json::to_vec(&Tell::Dump { len }).unwrap();
            out.push(b'\n');
            out.extend(body);
            out
        };
        for (what, bytes) in [
            ("cut off", tell(9, b"short")),
            ("too large", tell(PG_MAX + 1, b"")),
            ("another answer", b"{\"none\":null}\n".to_vec()),
        ] {
            assert!(liar(bytes, |p| pull_dump(p, &here.home, "vm1", 7)).is_err(), "{what}");
            assert_eq!(dumps(&kept), [5], "{what}");
            assert!(!kept.join("dump.tmp").exists(), "{what}");
        }
    }

    /// 連不上時從備份看對話：只有讀對話的操作，換了新的備份就看新的，那一台的備份不會被改到
    #[test]
    fn chats_of_a_lost_host_come_from_its_backup() {
        use crate::tasks::chats;
        let (here, there) = (side(), side());
        let ctx = Context::for_test(here.home.clone(), Config::load(&here.home).unwrap());
        let op = |name: &str, args: serde_json::Value| {
            let line = json!({"id": 1, "op": name, "actor": "uran", "args": args}).to_string();
            uran_web_proto::wire::Request::parse(line.as_bytes()).unwrap().op
        };
        let all = op("chats.list", json!({"all": true}));
        assert!(offline(&ctx, "vm1", &all).is_none(), "no backup");

        let id = "0f8fad5b-d9cb-469f-a165-70867728950e";
        let insert = |title: &str| {
            let db = rusqlite::Connection::open(there.home.path(backup::TASKS)).unwrap();
            db.execute(
                "INSERT OR REPLACE INTO chats (id, agent, environment, title, origin, state, created_ms, updated_ms) VALUES (?1, 'main', 'default', ?2, 'chat', 'running', 1, 1)",
                [id, title],
            )
            .unwrap();
        };
        insert("first");
        let events = chats::event_path(&there.home, id).unwrap();
        std::fs::write(&events, "").unwrap();
        let kept = Backups::host(&here.home, "vm1");
        snapshot(&there.home);
        talk(&there.home, &|| true, |p| pull(p, &kept)).unwrap();
        let list = offline(&ctx, "vm1", &all).unwrap().unwrap();
        assert_eq!(list["chats"][0]["title"], "first");
        assert_eq!(list["chats"][0]["state"], "idle", "nothing runs in a backup");
        let read = op("chats.events", json!({"id": id, "after": 0}));
        assert_eq!(offline(&ctx, "vm1", &read).unwrap().unwrap()["chat"]["id"], id);
        assert!(kept.path(&format!("view/state/chats/{id}.jsonl")).is_file());

        insert("second");
        snapshot(&there.home);
        talk(&there.home, &|| true, |p| pull(p, &kept)).unwrap();
        let list = offline(&ctx, "vm1", &all).unwrap().unwrap();
        assert_eq!(list["chats"][0]["title"], "second");
        for (n, a) in [
            ("tasks.add", json!({"title": "x", "body": ""})),
            ("chats.stop", json!({"id": id})),
            ("network.list", json!({})),
        ] {
            assert!(offline(&ctx, "vm1", &op(n, a)).is_none(), "{n}");
        }
        let m = kept.load(kept.list()[0]).unwrap();
        for (c, n) in m.chunks() {
            kept.get(c, n).unwrap();
        }
    }

    /// 只回應設定跟著的那一台，中途收回也停下
    #[test]
    fn only_the_followed_computer_may_ask() {
        let (here, there) = (side(), side());
        let m = snapshot(&there.home);
        let kept = Backups::host(&here.home, "vm1");
        let e = talk(&there.home, &|| false, |p| pull(p, &kept)).unwrap_err();
        assert_eq!(e.0, NOT_FOLLOWING);
        assert!(kept.list().is_empty());

        assert!(talk(&there.home, &|| true, |p| pull(p, &kept)).unwrap());
        let e = talk(&there.home, &|| false, |p| push(p, &kept, &m)).unwrap_err();
        assert_eq!(e.0, NOT_FOLLOWING);

        let asked = std::sync::atomic::AtomicUsize::new(0);
        let once = || asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0;
        let other = Backups::host(&here.home, "vm2");
        assert!(
            talk(&there.home, &once, |p| pull(p, &other)).is_err(),
            "revoked after the first request"
        );
        assert!(other.list().is_empty());
    }

    /// 對方只能拿到剛送出的那份清單裡的內容
    #[test]
    fn content_outside_the_backup_is_not_sent() {
        let there = side();
        let m = snapshot(&there.home);
        let known = m.chunks().keys().next().unwrap().to_string();
        let asks = [
            known.clone(),
            "../../../secrets".into(),
            "a".repeat(64),
            known[..63].into(),
        ];
        for (i, first) in [false, true].into_iter().enumerate() {
            talk(&there.home, &|| true, |p| {
                if first {
                    p.send(&Ask::Latest { have: None })?;
                    let Tell::Manifest { len } = p.told()? else { panic!() };
                    p.body(len, MAX_MANIFEST)?;
                }
                p.send(&Ask::Get(asks.to_vec()))?;
                for (n, a) in asks.iter().enumerate() {
                    let len = u32::from_be_bytes(p.body(4, 4)?.try_into().unwrap());
                    if first && n == 0 {
                        assert_ne!(len, MISSING);
                        p.body(len.into(), CHUNK as u64)?;
                    } else {
                        assert_eq!(len, MISSING, "{i} {a}");
                    }
                }
                Ok(())
            })
            .unwrap();
        }
    }

    /// 被連的一方送來的內容不對：不寫入，也不留下那一份
    #[test]
    fn a_lying_host_leaves_nothing() {
        let (here, there) = (side(), side());
        let good = snapshot(&there.home);
        let src = Backups::local(&there.home);
        let kept = Backups::host(&here.home, "vm1");
        let reply = |m: &Manifest, chunk: &dyn Fn(&str, u64) -> Vec<u8>| {
            let text = serde_json::to_vec(m).unwrap();
            let mut out = serde_json::to_vec(&Tell::Manifest { len: text.len() as u64 }).unwrap();
            out.push(b'\n');
            out.extend(text);
            for (c, n) in m.chunks() {
                out.extend(chunk(c, n));
            }
            out
        };
        let frame = |d: &[u8]| [&(d.len() as u32).to_be_bytes()[..], d].concat();
        let honest = |c: &str, n: u64| frame(&src.get(c, n).unwrap());
        let refuse = |bytes: Vec<u8>, what: &str| {
            assert!(liar(bytes, |p| pull(p, &kept)).is_err(), "{what}");
            assert!(kept.list().is_empty(), "{what}");
        };
        refuse(reply(&good, &|_, n| frame(&vec![7; n as usize])), "other content");
        refuse(reply(&good, &|_, n| frame(&vec![7; n as usize + 1])), "too long");
        refuse(reply(&good, &|_, _| MISSING.to_be_bytes().to_vec()), "missing");
        refuse(reply(&good, &|_, _| Vec::new()), "cut off");
        let mut late = good.clone();
        late.created_ms = time::now_ms() + 2 * 3_600_000;
        refuse(reply(&late, &honest), "a clock far ahead would hide every later backup");
        for path in ["../settings.toml", "/etc/passwd", "a/../../b", "a//b", "a\0b"] {
            let mut m = good.clone();
            let e = m.files.values().next().unwrap().clone();
            m.files.insert(path.into(), e);
            refuse(reply(&m, &honest), path);
        }
        refuse(b"{\"manifest\":{\"len\":99999999999}}\n".to_vec(), "a huge list");
        refuse(b"hello\n".to_vec(), "not uran");
        refuse(vec![b'x'; MAX_LINE * 2], "an endless line");
        assert!(liar(reply(&good, &honest), |p| pull(p, &kept)).unwrap());
    }

    /// 關掉：不產生新的，舊的留著也還能讀；再開啟就繼續。設定讀不到時照樣備份
    #[test]
    fn turning_backups_off_keeps_the_old_ones() {
        let s = side();
        let set = |on: bool| {
            let mut c = Config::load(&s.home).unwrap();
            c.backup.enabled = on;
            c.save(&s.home).unwrap();
        };
        let ctx = Context::for_test(s.home.clone(), Config::load(&s.home).unwrap());
        let b = Backups::local(&s.home);
        let (mut w, t) = (Watch::default(), time::now_ms());
        w.tick(&ctx, t);
        assert_eq!(b.list().len(), 1, "on by default");
        let old = b.list()[0];
        std::fs::remove_file(s.home.path(STATE_FILE)).ok();
        set(false);
        // 上次的時間清掉、也過了重試的間隔：只剩開關擋著
        let _ = home::write_state(&s.home, STATE_FILE, &State::default());
        w.tick(&ctx, t + 2 * EVERY_MS);
        assert_eq!(b.list(), [old]);
        assert_eq!(state(&s.home).done_ms, 0);
        assert!(b.load(old).is_ok());
        set(true);
        w.tick(&ctx, t + 3 * EVERY_MS);
        assert_eq!(state(&s.home).done_ms, t + 3 * EVERY_MS);
        std::fs::write(s.home.path(home::SETTINGS), "not toml [").unwrap();
        assert!(enabled(&s.home));
    }

    #[test]
    fn a_failing_backup_is_told_once_after_an_hour() {
        let s = side();
        let ctx = Context::for_test(s.home.clone(), Config::load(&s.home).unwrap());
        let notices = || {
            let all = Store::open(&ctx.home).unwrap();
            all.notices_starting("uran", NOTICE, "", 0).unwrap()
        };
        let (mut st, fail) = (State::default(), || Err(Error::new("disk full")));
        let t = Cell::new(1_000_000_000_000);
        for _ in 0..3 {
            settle(&ctx, &mut st, fail(), t.get());
            assert_eq!(notices(), 0);
            t.set(t.get() + TELL_MS / 3);
        }
        for _ in 0..3 {
            settle(&ctx, &mut st, fail(), t.get());
            t.set(t.get() + TELL_MS);
        }
        assert_eq!(notices(), 1);
        assert_eq!(state(&ctx.home).problem.as_deref(), Some("disk full"));
        settle(&ctx, &mut st, Ok(()), t.get());
        assert_eq!(
            state(&ctx.home),
            State {
                done_ms: t.get(),
                ..State::default()
            }
        );
    }
}

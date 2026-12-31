//! 連到加入的遠端 uran (`uran host add`，`docs/hosts.md`)：每台一條 `ssh`，在那一台執行 `uran host serve`，
//! 逐行送出 op、收回結果。斷線後自動重連；寫入在等結果時斷線，重連後以同一個編號重送，對方只會執行一次。
//!
//! 各台互不影響：各自的 thread、名額與逾時。用系統的 `ssh`，不讀使用者的 `~/.ssh`。

use std::collections::{BTreeMap, HashMap};
use std::io::{BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uran_web_proto::backup::{BackupView, MemorySync};
use uran_web_proto::settings::{SecretName, SecretSet, SecretValue};
use uran_web_proto::wire::{Empty, FollowView, HostView, MAX_LINE, Op, Reply};

use super::host_forward::{self, Dest, Mux, Ports, Reach, Target};
use super::host_gate::Hosts;
use super::https_forward::{self, Lent};
use super::web::OpResult;
use super::{Context, backup, daemon, host_agents, host_follow, hosts as remote, memories};
use crate::backup::Backups;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::hosts::{self, Destination, Hello, Host, HostRequest, MemoryMode};
use crate::tasks::{Store, host_mail::Bag};
use crate::{sanitize, secrets, ssh, time, tls, vault};

/// 讀取設定的間隔 (`uran host add`、`remove` 多久生效)
const RECHECK: Duration = Duration::from_secs(2);
/// 沒有請求時也送一行，對方才分得出斷線
pub const PING: Duration = Duration::from_secs(20);
/// 從啟動 ssh 到收到對方的第一行
const HELLO_TIMEOUT: Duration = Duration::from_secs(30);
/// 一次操作 (含等重連) 的上限；titania 的寫入最多等 90 秒
const CALL_TIMEOUT: Duration = Duration::from_secs(80);
/// 那一台要連到外部取得內容的操作 (加入 Skill、查元件版本)；titania 最多等 10 分鐘
const FETCH_TIMEOUT: Duration = Duration::from_secs(590);
/// 交換一次信箱的上限
const MAIL_TIMEOUT: Duration = Duration::from_secs(30);
/// 送一次設定的上限：那一台可能要重建白名單的容器
/// 停止、啟動 PostgreSQL 與等它升級 ([`super::db_pair`])
const DB_TIMEOUT: Duration = Duration::from_secs(8 * 60);
const FOLLOW_TIMEOUT: Duration = Duration::from_secs(180);
/// 每台同時的請求數 (對方的上限為 8，留給信箱與跟著的設定各一個)，其中較慢的
const MAX_CALLS: usize = 6;
const MAX_SLOW: usize = 4;
/// 名額滿時最多等多久
const SLOT_WAIT: Duration = Duration::from_secs(10);
/// 版本不同時多久再試一次 (對方更新後自動連上)
const MISMATCH_RETRY: Duration = Duration::from_secs(60);
const MAX_DETAIL: usize = 300;
const STATE_FILE: &str = "hosts.toml";
/// 給 ssh 的私鑰與 `known_hosts`，每條連線一個目錄 ([`Link::dir`])
pub(super) const FILES_DIR: &str = "state/hosts";
/// 使用者指定的轉送 port：主機 → (那一台的 port → 這台電腦的)
const PORTS_FILE: &str = "host-ports.toml";
type AskedPorts = BTreeMap<String, BTreeMap<String, u16>>;
/// 多久拿一次那一台的備份；失敗時也是
const BACKUP_EVERY: Duration = Duration::from_secs(5 * 60);
/// 同步記憶的間隔；使用者決定後立即
const MEMORY_EVERY: Duration = Duration::from_secs(2 * 60);
/// 斷線多久後，對話改由備份讀出
const LOST_AFTER: Duration = Duration::from_secs(30);
/// 問那一台正在轉送哪些 port 的間隔
const PORTS_EVERY: Duration = Duration::from_secs(2);

/// 那一台要開資料庫等連線時怎麼接 (代號, 種類)；`None` 為不接
type AcceptDest<'a> = &'a (dyn Fn(&str, Dest) -> Option<Reach> + Sync);

/// 一台主機的連線狀態
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Status {
    Connecting,
    Connected {
        uran: String,
        /// 它的設定跟著這台電腦
        #[serde(default)]
        follows: bool,
    },
    /// 連不上：原因 (ssh 的訊息，已去掉控制字元)
    Failed {
        why: String,
    },
    /// 兩邊的協定不同
    Version {
        uran: String,
    },
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Status::Connecting => f.write_str("connecting"),
            Status::Connected { uran, follows } => write!(
                f,
                "connected (uran {uran}){}",
                if *follows {
                    ", its settings follow this computer"
                } else {
                    ""
                }
            ),
            Status::Failed { why } => write!(f, "cannot connect: {why}"),
            Status::Version { uran } => write!(
                f,
                "different version: uran {uran} there, {} here; update both to the same version",
                env!("CARGO_PKG_VERSION")
            ),
        }
    }
}

/// daemon 最後寫下的各台狀態 (`uran host list`)
pub fn saved(home: &Home) -> BTreeMap<String, Status> {
    home::read_state(home, STATE_FILE).unwrap_or_default()
}

struct Inner {
    status: Status,
    /// 每次連上加一：等待中的請求據此知道連線換過
    epoch: u64,
    next_id: u64,
    /// 等待中的請求；收到回覆時放進去
    pending: HashMap<u64, Option<Reply>>,
    calls: usize,
    slow: usize,
    child: Option<Child>,
    /// 備份的連線
    backup: Option<Child>,
    /// 已從設定移除
    stopped: bool,
    /// 連上或斷線的時間、下次重試、延遲與設定跟上的時間 (顯示用，同 [`HostView`])
    since_ms: i64,
    retry_ms: Option<i64>,
    /// 送出還沒有回覆的 ping
    pinged: Option<Instant>,
    latency_ms: Option<u32>,
    synced_ms: Option<i64>,
    /// 從什麼時候起沒有連上
    down: Option<Instant>,
}

pub struct Link {
    name: String,
    host: Host,
    /// 私鑰 (秘密的值)
    key: String,
    inner: Mutex<Inner>,
    changed: Condvar,
    writer: Mutex<Option<ChildStdin>>,
    /// 那一台的轉送在這台電腦開的 port
    ports: Arc<Ports>,
    /// 寫私鑰檔 (兩條連線各寫一次)
    files: Mutex<()>,
    /// 那一台的設定跟到哪裡
    follow: Mutex<FollowView>,
    /// 那一台的備份存到這台的情況
    backup: Mutex<BackupView>,
    memory: Mutex<MemorySync>,
}

/// 用掉的名額；結束時歸還
struct Slot<'a>(&'a Link, bool);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        let mut i = self.0.lock();
        i.calls -= 1;
        i.slow -= usize::from(self.1);
        drop(i);
        self.0.changed.notify_all();
    }
}

/// 一次等待的結果
enum Outcome {
    Reply(Reply),
    /// 沒有收到回覆就斷線
    Lost,
    Timeout,
}

impl Link {
    pub fn new(name: &str, host: Host, key: String) -> Self {
        Self {
            name: name.into(),
            host,
            key,
            inner: Mutex::new(Inner {
                status: Status::Connecting,
                epoch: 0,
                next_id: 1,
                pending: HashMap::new(),
                calls: 0,
                slow: 0,
                child: None,
                backup: None,
                stopped: false,
                since_ms: time::now_ms(),
                retry_ms: None,
                pinged: None,
                latency_ms: None,
                synced_ms: None,
                down: Some(Instant::now()),
            }),
            changed: Condvar::new(),
            writer: Mutex::new(None),
            ports: Arc::default(),
            files: Mutex::new(()),
            follow: Mutex::default(),
            backup: Mutex::default(),
            memory: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait<'a>(&self, g: MutexGuard<'a, Inner>, until: Instant) -> MutexGuard<'a, Inner> {
        let left = until.saturating_duration_since(Instant::now());
        self.changed.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0
    }

    /// 含 key 的 hash：同名的主機換過之後，舊的結束時不會刪到新的
    fn dir(&self) -> std::path::PathBuf {
        let id = crate::assets::sha256_hex(self.key.as_bytes());
        std::path::Path::new(FILES_DIR).join(format!("{}-{}", self.name, &id[..12]))
    }

    pub fn status(&self) -> Status {
        self.lock().status.clone()
    }

    /// `unsent`：等它連上才送出的訊息
    pub fn view(&self, unsent: u32) -> HostView {
        let follows = self.follows() == Some(true);
        // 以下各自取鎖，要在握住狀態之前讀完
        let mut backup = self.backup.lock().unwrap_or_else(|e| e.into_inner()).clone();
        backup.shown = backup.at.is_some() && self.lost();
        let i = self.lock();
        let (state, uran, why) = match i.status.clone() {
            Status::Connecting => ("connecting", None, None),
            Status::Connected { uran, .. } => ("connected", Some(uran), None),
            Status::Failed { why } => ("failed", None, Some(why)),
            Status::Version { uran } => ("version", Some(uran), None),
        };
        HostView {
            name: self.name.clone(),
            destination: self.host.destination.clone(),
            state: state.into(),
            uran,
            why,
            follow: follows.then(|| self.follow().clone()),
            backup: (backup != BackupView::default()).then_some(backup),
            since_ms: i.since_ms,
            retry_ms: i.retry_ms,
            latency_ms: i.latency_ms,
            synced_ms: i.synced_ms.filter(|_| follows),
            unsent,
            memory: follows
                .then(|| self.memory.lock().unwrap_or_else(|e| e.into_inner()).clone())
                .filter(|m| !m.mode.is_empty()),
            egress: None,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    fn follow(&self) -> MutexGuard<'_, FollowView> {
        self.follow.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 那一台的設定跟不跟著這台電腦；沒有連上為 `None`
    pub fn follows(&self) -> Option<bool> {
        match self.lock().status {
            Status::Connected { follows, .. } => Some(follows),
            _ => None,
        }
    }

    /// 斷線一段時間了：短暫的斷線仍等重連，畫面不會退回較舊的內容
    pub fn lost(&self) -> bool {
        self.lock().down.is_some_and(|t| t.elapsed() >= LOST_AFTER)
    }

    fn set(&self, status: Status) {
        let mut i = self.lock();
        if i.status != status {
            dlog!("host {}: {status}", self.name);
            let on = |s: &Status| matches!(s, Status::Connected { .. });
            if on(&i.status) != on(&status) {
                i.since_ms = time::now_ms();
                (i.latency_ms, i.synced_ms) = (None, None);
                // 剛連上時，第一個 ping 可能已經送出
                if !on(&status) {
                    i.pinged = None;
                }
            }
            i.down = match status {
                Status::Connected { .. } => None,
                _ => i.down.or(Some(Instant::now())),
            };
            i.status = status;
        }
        drop(i);
        self.changed.notify_all();
    }

    pub fn stop(&self) {
        let mut i = self.lock();
        i.stopped = true;
        let g = &mut *i;
        for c in [&mut g.child, &mut g.backup].into_iter().flatten() {
            let _ = c.kill();
        }
        drop(i);
        self.changed.notify_all();
    }

    fn kill(&self) {
        if let Some(c) = &mut self.lock().child {
            let _ = c.kill();
        }
    }

    // ------------------------------------------------------------ 送出

    /// 在那台主機執行 `op`。沒有連上時立刻回錯誤；寫入等結果時斷線則等重連，讀取直接失敗
    pub fn call(&self, op: &Op) -> OpResult {
        self.call_within(op, if op.fetches() { FETCH_TIMEOUT } else { CALL_TIMEOUT })
    }

    /// 把這台已存的 Secret 存進那一台：設定跟著這台的才送，那一台也會再檢查。值只經過 SSH，不回傳
    pub fn copy_secret(&self, home: &Home, name: SecretName) -> std::result::Result<(), String> {
        match self.follows() {
            Some(true) => {}
            Some(false) => {
                return Err(format!(
                    "the secrets and keys of {} cannot be changed from here unless its settings follow this computer; which ones exist is changed here",
                    self.name
                ));
            }
            None => return Err(format!("{}: {}", self.name, self.status())),
        }
        let value = secrets::get(home, name.as_str())
            .map_err(super::web::internal)?
            .ok_or_else(|| format!("{} is not set on this computer", name.as_str()))?;
        let value = SecretValue::parse(&value).map_err(|_| "invalid secret value".to_string())?;
        self.call(&Op::SecretsSet(SecretSet { name, value })).map(|_| ())
    }

    fn call_within(&self, op: &Op, timeout: Duration) -> OpResult {
        let deadline = Instant::now() + timeout;
        let _slot = self.slot(op.heavy_read() || op.writes())?;
        let request = if op.writes() {
            Some(new_request().map_err(|e| e.0)?)
        } else {
            None
        };
        let mut sent = false;
        loop {
            let epoch = {
                let mut i = self.lock();
                loop {
                    match &i.status {
                        Status::Connected { .. } => break i.epoch,
                        s if !sent => return Err(format!("{}: {s}", self.name)),
                        _ if i.stopped || Instant::now() >= deadline => {
                            return Err(format!(
                                "the connection to {} was lost before it answered, so the result is unknown; check there before trying again",
                                self.name
                            ));
                        }
                        _ => i = self.wait(i, deadline),
                    }
                }
            };
            sent = true;
            match self.exchange(op.name(), op.args_json(), request.clone(), epoch, deadline) {
                Outcome::Reply(r) if r.ok => return Ok(r.result.unwrap_or(Value::Null)),
                Outcome::Reply(r) => return Err(r.error.unwrap_or_else(|| "failed without a reason".into())),
                Outcome::Lost if request.is_some() => {}
                Outcome::Lost => return Err(format!("{}: the connection was lost; try again", self.name)),
                Outcome::Timeout if request.is_some() => {
                    return Err(format!(
                        "{} did not answer in time, so the result is unknown; check there before trying again",
                        self.name
                    ));
                }
                Outcome::Timeout => return Err(format!("{} did not answer in time", self.name)),
            }
        }
    }

    fn slot(&self, slow: bool) -> std::result::Result<Slot<'_>, String> {
        let until = Instant::now() + SLOT_WAIT;
        let mut i = self.lock();
        while i.calls >= MAX_CALLS || (slow && i.slow >= MAX_SLOW) {
            if Instant::now() >= until {
                return Err(format!("{} is busy; try again", self.name));
            }
            i = self.wait(i, until);
        }
        i.calls += 1;
        i.slow += usize::from(slow);
        Ok(Slot(self, slow))
    }

    fn exchange(&self, op: &str, args: Value, request: Option<String>, epoch: u64, deadline: Instant) -> Outcome {
        let id = {
            let mut i = self.lock();
            if i.epoch != epoch {
                return Outcome::Lost;
            }
            let id = i.next_id;
            i.next_id += 1;
            i.pending.insert(id, None);
            id
        };
        if !self.send(&HostRequest {
            id,
            request,
            op: op.into(),
            args,
        }) {
            // 寫不進去：結束 ssh，讀的一方收到 EOF 後改變狀態
            self.kill();
        }
        let mut i = self.lock();
        let out = loop {
            if let Some(Some(r)) = i.pending.get_mut(&id).map(Option::take) {
                break Outcome::Reply(r);
            }
            if i.epoch != epoch || !matches!(i.status, Status::Connected { .. }) {
                break Outcome::Lost;
            }
            if Instant::now() >= deadline {
                break Outcome::Timeout;
            }
            i = self.wait(i, deadline);
        };
        i.pending.remove(&id);
        out
    }

    fn send(&self, req: &HostRequest) -> bool {
        let Ok(mut line) = serde_json::to_string(req) else {
            return false;
        };
        line.push('\n');
        let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        w.as_mut()
            .is_some_and(|w| w.write_all(line.as_bytes()).and_then(|()| w.flush()).is_ok())
    }

    // ------------------------------------------------------------ 連線

    /// 連線直到從設定移除
    pub fn run(&self, home: &Home) {
        let mut backoff = 1;
        while !self.lock().stopped {
            let started = Instant::now();
            self.lock().retry_ms = None;
            let ended = self.session(home);
            let ended_connected = ended.is_ok();
            let status = match ended {
                // 連上過才斷：下一輪立刻顯示為連線中
                Ok(()) => Status::Connecting,
                Err(s) => s,
            };
            // 連了一段時間才斷：馬上重試，一直連不上才拉長間隔
            if ended_connected && started.elapsed() > Duration::from_secs(10) {
                backoff = 1;
            }
            let pause = if matches!(status, Status::Version { .. }) {
                MISMATCH_RETRY
            } else {
                Duration::from_secs(backoff)
            };
            backoff = daemon::next_backoff(backoff);
            let locked = matches!(&status, Status::Failed { why } if why.contains(vault::LOCKED));
            self.set(status);
            if locked && self.unlock(home) {
                // 那一台的 `uran start` 接著啟動
                backoff = 1;
            }
            let until = Instant::now() + pause;
            let mut i = self.lock();
            i.retry_ms = Some(time::now_ms() + pause.as_millis() as i64);
            while !i.stopped && Instant::now() < until {
                i = self.wait(i, until);
            }
        }
        let _ = std::fs::remove_dir_all(home.path(self.dir()));
    }

    /// 寫出私鑰與 `known_hosts`，回傳 ssh 的指令
    fn write_files(&self, home: &Home, mode: &str) -> Result<Command> {
        let _one = self.files.lock().unwrap_or_else(|e| e.into_inner());
        let dest = Destination::parse(&self.host.destination)?;
        let dir = home::create_dirs_nofollow(&home.root, &self.dir())?;
        let (key, known) = (dir.join("key"), dir.join("known_hosts"));
        home::write_atomic(&key, ssh::private_key_file(&self.key).as_bytes())?;
        home::write_atomic(&known, dest.known_hosts(&self.host.host_key).as_bytes())?;
        Ok(ssh_command(&dest, &key, &known, mode))
    }

    /// 在那一台執行 `mode` 的 ssh 指令
    pub fn command(&self, home: &Home, mode: &str) -> Result<Command> {
        self.write_files(home, mode)
    }

    /// 一次連線。連上後才結束為 `Ok`
    fn session(&self, home: &Home) -> std::result::Result<(), Status> {
        let failed = |why: String| Status::Failed { why };
        let mut cmd = self
            .write_files(home, remote::MODE_OPS)
            .map_err(|e| failed(detail(&e.0)))?;
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| failed(detail(&format!("cannot run ssh: {e}"))))?;
        let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        {
            let mut i = self.lock();
            if i.stopped {
                let _ = child.kill();
            }
            i.child = Some(child);
        }
        let result = std::thread::scope(|s| {
            // 對方的 stderr：連不上時的原因。一直讀完，否則寫滿 pipe 後 ssh 會停住
            let errors = s.spawn(move || {
                let mut head = Vec::new();
                if let Some(mut e) = stderr {
                    let _ = e.by_ref().take(4096).read_to_end(&mut head);
                    let _ = std::io::copy(&mut e, &mut std::io::sink());
                }
                String::from_utf8_lossy(&head).into_owned()
            });
            let (alive, watch) = std::sync::mpsc::channel::<()>();
            let (greeted, hello_in) = std::sync::mpsc::channel::<()>();
            s.spawn(move || {
                use std::sync::mpsc::RecvTimeoutError::Timeout;
                if matches!(hello_in.recv_timeout(HELLO_TIMEOUT), Err(Timeout)) {
                    self.kill();
                    return;
                }
                loop {
                    // 編號 0 的回覆沒有人等，只用來量延遲
                    self.lock().pinged = Some(Instant::now());
                    self.send(&HostRequest {
                        id: 0,
                        request: None,
                        op: "version".into(),
                        args: serde_json::json!({}),
                    });
                    if !matches!(watch.recv_timeout(PING), Err(Timeout)) {
                        break;
                    }
                }
            });
            let mut reader = stdout.map(BufReader::new);
            let mut read = || {
                let r = reader.as_mut()?;
                daemon::read_line(r, MAX_LINE).ok().flatten()
            };
            let hello = read().map(|l| serde_json::from_slice::<Hello>(&l));
            drop(greeted);
            let result = match hello {
                None => None,
                Some(Err(_)) => Some(Err(failed("the other side did not answer like uran".into()))),
                Some(Ok(h)) if h.protocol != Hello::current(false).protocol => {
                    Some(Err(Status::Version { uran: detail(&h.uran) }))
                }
                Some(Ok(h)) => {
                    *self.writer.lock().unwrap_or_else(|e| e.into_inner()) = stdin;
                    self.lock().epoch += 1;
                    self.set(Status::Connected {
                        uran: detail(&h.uran),
                        follows: h.follows,
                    });
                    while let Some(line) = read() {
                        let Ok(reply) = serde_json::from_slice::<Reply>(&line) else {
                            break;
                        };
                        let mut i = self.lock();
                        if reply.id == 0
                            && let Some(at) = i.pinged.take()
                        {
                            i.latency_ms = Some((at.elapsed().as_millis() as u32).max(1));
                        }
                        if let Some(p) = i.pending.get_mut(&reply.id) {
                            *p = Some(reply);
                        }
                        drop(i);
                        self.changed.notify_all();
                    }
                    Some(Ok(()))
                }
            };
            drop(alive);
            self.kill();
            let errors = errors.join().unwrap_or_default();
            // ssh 自己結束時，最後一行是原因 (前面可能有伺服器的公告)
            result.unwrap_or_else(|| Err(failed(ended(&errors))))
        });
        // 先標記斷線，等待中的請求才不會再送到舊的連線
        if result.is_ok() {
            self.set(Status::Connecting);
        }
        *self.writer.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let child = self.lock().child.take();
        if let Some(mut c) = child {
            let _ = c.wait();
        }
        result
    }
}

impl Link {
    // ------------------------------------------------------------ 信箱

    /// 與那一台交換信箱，直到從設定移除 ([`host_agents`])
    pub fn run_mail(&self, home: &Home) {
        let peer = format!("host:{}", self.name);
        let mut posted = 0;
        let mut failed = false;
        while !self.lock().stopped {
            let result = self.swap(home, &peer);
            if let Err(e) = &result
                && !failed
            {
                dlog!("host {}: mail: {}", self.name, sanitize::terminal_safe(e));
            }
            failed = result.is_err();
            match result {
                Ok(true) => {}
                Ok(false) => host_agents::wait_mail(&mut posted),
                Err(_) => std::thread::sleep(Duration::from_secs(1)),
            }
        }
    }

    /// 不是 WebUI 的 op 的請求。沒有連上或斷線時為 `None`
    fn ask(&self, op: &str, args: Value, timeout: Duration) -> Option<OpResult> {
        let epoch = {
            let i = self.lock();
            match i.status {
                Status::Connected { .. } => i.epoch,
                _ => return None,
            }
        };
        Some(match self.exchange(op, args, None, epoch, Instant::now() + timeout) {
            Outcome::Reply(r) if r.ok => Ok(r.result.unwrap_or(Value::Null)),
            Outcome::Reply(r) => Err(r.error.unwrap_or_default()),
            Outcome::Lost => return None,
            Outcome::Timeout => Err("no answer".into()),
        })
    }

    /// 那一台的設定跟著這台電腦時：連上與改變時送出，直到從設定移除 ([`host_follow`])
    pub fn run_follow(&self, home: &Home) {
        let mut progress = host_follow::Progress::default();
        let mut failed = String::new();
        while !self.lock().stopped {
            if self.follows() == Some(true) {
                let send = |args| {
                    self.ask(remote::FOLLOW, args, FOLLOW_TIMEOUT)
                        .unwrap_or_else(|| Err("the connection was lost".into()))
                };
                let view = match progress.round(home, &self.name, &send) {
                    Ok(v) => v,
                    Err(why) => Some(FollowView {
                        problem: Some(why),
                        ..Default::default()
                    }),
                };
                if let Some(v) = view {
                    let why = v.problem.as_deref().map(detail).unwrap_or_default();
                    if why != failed && !why.is_empty() {
                        dlog!("host {}: settings: {why}", self.name);
                    }
                    failed = why;
                    if v.done && v.problem.is_none() {
                        let (now, mut i) = (time::now_ms(), self.lock());
                        if i.synced_ms.is_none_or(|t| now - t >= 60_000) {
                            i.synced_ms = Some(now);
                        }
                    }
                    *self.follow() = v;
                }
            } else {
                // 重連後立刻再送
                progress = Default::default();
                *self.follow() = FollowView::default();
            }
            // 每個回覆都會叫醒：等滿時間
            let until = Instant::now() + RECHECK;
            let mut i = self.lock();
            while !i.stopped && Instant::now() < until {
                i = self.wait(i, until);
            }
        }
    }

    /// 一次交換。回傳還有沒有 (兩邊任一邊有放不下的，或要送回條)；沒有連上時不做
    fn swap(&self, home: &Home, peer: &str) -> std::result::Result<bool, String> {
        // 取信會記下送出過：斷線時不取，才列得出「等那台連上」、取消得掉
        if !matches!(self.status(), Status::Connected { .. }) {
            return Ok(false);
        }
        let bag = host_agents::outgoing(home, peer).map_err(|e| e.0)?;
        let more = bag.more;
        let args = serde_json::to_value(bag).map_err(|e| e.to_string())?;
        let Some(reply) = self.ask(remote::MAIL, args, MAIL_TIMEOUT) else {
            return Ok(false);
        };
        let reply = reply?;
        let bag: Bag = serde_json::from_value(reply).map_err(|e| e.to_string())?;
        let more = more || !bag.items.is_empty();
        host_agents::received(home, peer, bag).map_err(|e| e.0)?;
        Ok(more)
    }
}

impl Link {
    // ------------------------------------------------------------ 備份

    /// 另開一條 ssh 做一件事；做完就關掉
    pub fn side<T>(
        &self,
        home: &Home,
        mode: &str,
        f: impl FnOnce(&mut backup::Pipe<std::process::ChildStdout, ChildStdin>) -> Result<T>,
    ) -> Result<T> {
        let mut child = self
            .write_files(home, mode)?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| Error::new(format!("cannot run ssh: {e}")))?;
        let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        {
            let mut i = self.lock();
            if i.stopped {
                let _ = child.kill();
            }
            i.backup = Some(child);
        }
        let done = match (stdin, stdout) {
            (Some(w), Some(r)) => f(&mut backup::Pipe::new(r, w)),
            _ => Err(Error::new("ssh has no pipes")),
        };
        // 還沒開始就斷線：原因在 ssh 的 stderr
        let mut why = String::new();
        if done.as_ref().is_err_and(|e| e.0 == backup::LOST)
            && let Some(e) = stderr
        {
            let _ = e.take(4096).read_to_string(&mut why);
        }
        if let Some(mut c) = self.lock().backup.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        match done {
            Err(_) if !why.trim().is_empty() => Err(Error::new(detail(&why))),
            other => other,
        }
    }

    /// 設定跟著這台電腦的主機：把它的備份存一份到這台
    pub fn run_backup(&self, home: &Home) {
        let store = Backups::host(home, &self.name);
        let mut tried: Option<Instant> = None;
        let mut failed = String::new();
        let mut synced: Option<(Instant, u64)> = None;
        while !self.lock().stopped {
            let due = tried.is_none_or(|t| t.elapsed() >= BACKUP_EVERY);
            if due && self.follows() == Some(true) {
                tried = Some(Instant::now());
                let done = self.side(home, backup::MODE, |p| backup::pull(p, &store));
                let why = done.err().map(|e| detail(&e.0)).unwrap_or_default();
                if why != failed && !why.is_empty() {
                    dlog!("host {}: backup: {why}", self.name);
                }
                failed = why;
                if let Some(at) = super::db_pair::seen(home).there.get(&self.name).and_then(|n| n.dumped) {
                    let done = self.side(home, backup::MODE, |p| backup::pull_dump(p, home, &self.name, at));
                    if let Err(e) = done {
                        dlog!("host {}: backup of its old database: {}", self.name, detail(&e.0));
                    }
                }
            } else if self.follows().is_none() {
                // 重連後立刻再試
                tried = None;
                synced = None;
            }
            if self.follows() == Some(true)
                && synced.is_none_or(|(t, n)| t.elapsed() >= MEMORY_EVERY || n != memories::decided())
            {
                synced = Some((Instant::now(), memories::decided()));
                self.sync_memory(home);
            }
            *self.backup.lock().unwrap_or_else(|e| e.into_inner()) = BackupView {
                at: store.list().first().copied(),
                problem: (!failed.is_empty()).then(|| failed.clone()),
                shown: false,
            };
            let until = Instant::now() + RECHECK;
            let mut i = self.lock();
            while !i.stopped && Instant::now() < until {
                i = self.wait(i, until);
            }
        }
    }
}

/// 為那一台的 HTTPS 轉送簽的憑證：名稱改變時重簽，每 [`https_forward::LEND_EVERY`] 再送一次 (那一台只在記憶體留一陣子)
#[derive(Default)]
struct Signed {
    lent: Option<Lent>,
    sent: Option<Instant>,
    failed: String,
}

impl Signed {
    fn keep(&mut self, link: &Link, home: &Home, names: Vec<String>) {
        if names.is_empty() {
            *self = Self::default();
            return;
        }
        if self.lent.as_ref().is_none_or(|l| l.names != names) {
            self.lent = None;
            self.sent = None;
        }
        if self.sent.is_some_and(|t| t.elapsed() < https_forward::LEND_EVERY) {
            return;
        }
        self.sent = Some(Instant::now());
        let why = self.send(link, home, names).err().unwrap_or_default();
        if why != self.failed && !why.is_empty() {
            dlog!("host {}: HTTPS forwards: {}", link.name, detail(&why));
        }
        self.failed = why;
    }

    fn send(&mut self, link: &Link, home: &Home, names: Vec<String>) -> std::result::Result<(), String> {
        if self.lent.is_none() {
            let cfg = Config::load_readonly(home).map_err(|e| e.0)?;
            let (cert_pem, key_pem) = tls::issue_for_host(home, &names, &cfg.web.hostname).map_err(|e| e.0)?;
            self.lent = Some(Lent {
                names,
                cert_pem,
                key_pem,
            });
        }
        let args = serde_json::to_value(&self.lent).map_err(|e| e.to_string())?;
        match link.ask(remote::CERTIFICATE, args, Duration::from_secs(10)) {
            Some(r) => r.map(|_| ()),
            // 斷線：連上後馬上再送
            None => {
                self.sent = None;
                Ok(())
            }
        }
    }
}

impl Link {
    // ------------------------------------------------------------ 記憶

    fn sync_memory(&self, home: &Home) {
        let Some(mode) = Config::load_readonly(home)
            .ok()
            .and_then(|c| c.hosts.get(&self.name).map(|h| h.memory))
        else {
            return;
        };
        let done = match mode {
            MemoryMode::Off => None,
            _ => Some(self.side(home, backup::MODE, |p| memories::sync(home, &self.name, mode, p))),
        };
        let mut m = self.memory.lock().unwrap_or_else(|e| e.into_inner());
        m.mode = mode.as_str().into();
        match done {
            None => {
                *m = MemorySync {
                    mode: mode.as_str().into(),
                    ..MemorySync::default()
                }
            }
            Some(Ok(held)) => {
                m.at = Some(crate::time::now_ms());
                m.problem = None;
                m.held = held.iter().map(|h| sanitize::terminal_safe(h)).collect();
            }
            Some(Err(e)) => {
                let why = detail(&e.0);
                if m.problem.as_ref() != Some(&why) {
                    dlog!("host {}: memory: {why}", self.name);
                }
                m.problem = Some(why);
            }
        }
    }
}

impl Link {
    // ------------------------------------------------------------ 轉送

    /// 跟著那一台的轉送開關這台電腦的 port；連上時另開一條 ssh，轉送與資料庫的連線都在裡面
    pub fn run_ports(&self, home: &Home, accept: AcceptDest) {
        std::thread::scope(|scope| {
            let mut tunnel: Option<std::thread::ScopedJoinHandle<()>> = None;
            let mut retry = Instant::now();
            let mut signed = Signed::default();
            while !self.lock().stopped {
                let up = matches!(self.status(), Status::Connected { .. });
                let want = if up { self.forwarded() } else { Some(Default::default()) };
                // 問不到 (忙碌) 時維持原狀
                if let Some((want, https, names)) = want {
                    signed.keep(self, home, names);
                    if let Ok(cfg) = Config::load_readonly(home) {
                        let reserved = host_forward::reserved(&cfg);
                        let mut asked = asked_ports(home, &self.name);
                        asked.extend(https.map(|p| (p, p)));
                        self.ports.sync(&want, &asked, &reserved, Hosts::of(&cfg));
                    }
                }
                // 再看一次：問的途中斷線時不開，不然馬上又會關掉
                let up = matches!(self.status(), Status::Connected { .. });
                if up && Instant::now() >= retry && tunnel.as_ref().is_none_or(|t| t.is_finished()) {
                    retry = Instant::now() + PORTS_EVERY * 2;
                    tunnel = Some(scope.spawn(|| {
                        if let Err(why) = self.tunnel(home, accept) {
                            dlog!("host {}: forwards: {why}", self.name);
                        }
                    }));
                }
                let i = self.lock();
                if !i.stopped {
                    drop(self.wait(i, Instant::now() + PORTS_EVERY));
                }
            }
            self.ports.close();
        });
    }

    /// 那一台正在轉送的 port，與其中的 HTTPS 轉送：它比對網址的 port，所以這台只能用同一個。問不到時為 `None`
    fn forwarded(&self) -> Option<(Vec<u16>, Option<u16>, Vec<String>)> {
        #[derive(Deserialize)]
        struct Forward {
            port: u16,
            active: bool,
            https: Option<String>,
        }
        let list = self
            .call_within(&Op::ForwardList(Empty {}), Duration::from_secs(10))
            .ok()?;
        let list: Vec<Forward> = serde_json::from_value(list).ok()?;
        let on = || list.iter().filter(|f| f.active);
        let mut ports: Vec<u16> = on().map(|f| f.port).collect();
        ports.sort_unstable();
        ports.dedup();
        let mut names: Vec<String> = on().filter_map(|f| f.https.clone()).collect();
        names.sort_unstable();
        names.dedup();
        Some((ports, on().find(|f| f.https.is_some()).map(|f| f.port), names))
    }

    /// 轉送用的一條 ssh：沒有轉送、斷線或移除主機時結束
    fn tunnel(&self, home: &Home, accept: AcceptDest) -> std::result::Result<(), String> {
        let mut child = self
            .write_files(home, remote::MODE_FORWARD)
            .map_err(|e| detail(&e.0))?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot run ssh: {e}"))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err("ssh has no pipes".into());
        };
        let (done, ended) = std::sync::mpsc::channel::<()>();
        let greeted = std::sync::atomic::AtomicBool::new(false);
        let mux = Mux::new(Box::new(stdin), true);
        std::thread::scope(|s| {
            s.spawn(|| {
                use std::sync::atomic::Ordering::SeqCst;
                let ended = ended;
                let started = Instant::now();
                let mut pinged = started;
                while matches!(
                    ended.recv_timeout(Duration::from_millis(500)),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                ) {
                    let connected = matches!(self.status(), Status::Connected { .. });
                    if !connected || (!greeted.load(SeqCst) && started.elapsed() > HELLO_TIMEOUT) {
                        break;
                    }
                    if greeted.load(SeqCst) && pinged.elapsed() > PING {
                        pinged = Instant::now();
                        if !mux.ping() {
                            break;
                        }
                    }
                }
                let _ = child.kill();
                let _ = child.wait();
            });
            let mut reader = BufReader::new(stdout);
            let hello = daemon::read_line(&mut reader, MAX_LINE).ok().flatten();
            let ok = hello
                .and_then(|l| serde_json::from_slice::<Hello>(&l).ok())
                .is_some_and(|h| h.protocol == Hello::current(false).protocol);
            if ok {
                greeted.store(true, std::sync::atomic::Ordering::SeqCst);
                self.ports.attach(Some(mux.clone()));
                let peer = format!("host:{}", self.name);
                host_forward::during(&peer, &mux, || {
                    mux.read(reader, &|t| match t {
                        Target::Port(_) => None,
                        Target::Dest(d) => accept(&peer, d),
                    });
                });
                self.ports.attach(None);
            }
            drop(done);
            if ok { Ok(()) } else { Err("cannot connect".into()) }
        })
    }

    /// 那一台的轉送清單加上這台電腦的 port：`local_port`，開不了時為 `local_error`
    pub fn with_local_ports(&self, mut list: Value) -> Value {
        for f in list.as_array_mut().into_iter().flatten() {
            let port = f["port"].as_u64().and_then(|p| u16::try_from(p).ok());
            let Some(o) = f.as_object_mut() else { continue };
            // 只用這台電腦的：對方不能填
            o.remove("local_port");
            o.remove("local_error");
            match port.and_then(|p| self.ports.local(p)) {
                Some(Ok(p)) => o.insert("local_port".into(), p.into()),
                Some(Err(why)) => o.insert("local_error".into(), why.into()),
                None => continue,
            };
        }
        list
    }

    /// 指定那一台的 `port` 在這台電腦用哪一個；`None` 為自動
    pub fn choose_port(&self, home: &Home, port: u16, local: Option<u16>) -> OpResult {
        if let Some(l) = local
            && self.ports.local(port) != Some(Ok(l))
        {
            let cfg = Config::load_readonly(home).map_err(|e| e.0)?;
            host_forward::check(l, &host_forward::reserved(&cfg))?;
        }
        let _one = PORTS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut all: AskedPorts = home::read_state_for_update(home, PORTS_FILE)
            .map_err(|e| e.0)?
            .unwrap_or_default();
        // 已移除的主機的一併清掉
        all.retain(|n, _| links().contains_key(n));
        let mine = all.entry(self.name.clone()).or_default();
        match local {
            Some(l) => mine.insert(port.to_string(), l),
            None => mine.remove(&port.to_string()),
        };
        if mine.len() > MAX_ASKED {
            return Err(format!("at most {MAX_ASKED} chosen ports for a host"));
        }
        home::write_state(home, PORTS_FILE, &all).map_err(|e| e.0)?;
        self.changed.notify_all();
        Ok(Value::Null)
    }
}

const MAX_ASKED: usize = 64;
static PORTS_LOCK: Mutex<()> = Mutex::new(());

fn asked_ports(home: &Home, host: &str) -> BTreeMap<u16, u16> {
    let all: AskedPorts = home::read_state(home, PORTS_FILE).unwrap_or_default();
    let mine = all.get(host).into_iter().flatten();
    mine.filter_map(|(p, l)| Some((p.parse().ok()?, *l))).collect()
}

/// 登入成功，但那台的 `authorized_keys` 沒有 `command=`：shell 把 [`remote::MODE_OPS`] 當成指令
const NOT_LIMITED: &str = "that computer has this key in ~/.ssh/authorized_keys without command=; delete that line there, then run the `uran host allow` command there and the lines it prints";

/// ssh 自己結束時的原因：最後一行 (前面可能有伺服器的公告)
fn ended(errors: &str) -> String {
    let why = errors.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("ssh ended");
    // bash、dash、zsh、fish 的說法
    let low = why.to_ascii_lowercase();
    let ops = remote::MODE_OPS;
    let missing = [
        format!("{ops}: command not found"),
        format!("{ops}: not found"),
        format!("command not found: {ops}"),
        format!("unknown command: {ops}"),
    ];
    if missing.iter().any(|m| low.trim_end().ends_with(m)) {
        return NOT_LIMITED.into();
    }
    detail(why.trim_start_matches("error: "))
}

fn detail(s: &str) -> String {
    let line = sanitize::terminal_safe(s);
    line.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_DETAIL)
        .collect()
}

/// 128 bit 亂數。讀不到亂數時不送出 (編號相同會被當成重送)
pub(super) fn new_request() -> Result<String> {
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .map_err(|e| Error::io("/dev/urandom", e))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// 只用這把 key、只認固定的 host key，不讀使用者的設定、不用 agent、不轉發
fn ssh_command(dest: &Destination, key: &std::path::Path, known: &std::path::Path, mode: &str) -> Command {
    let mut c = Command::new("ssh");
    c.args(["-F", "/dev/null", "-T", "-a", "-x"]);
    // 路徑可能有空白 (URAN_HOME)：ssh 的設定值以雙引號包住
    let quoted = |p: &std::path::Path| format!("\"{}\"", p.display());
    for opt in [
        format!("IdentityFile={}", quoted(key)),
        format!("UserKnownHostsFile={}", quoted(known)),
        "GlobalKnownHostsFile=/dev/null".into(),
        "StrictHostKeyChecking=yes".into(),
        "UpdateHostKeys=no".into(),
        "IdentitiesOnly=yes".into(),
        "IdentityAgent=none".into(),
        "PreferredAuthentications=publickey".into(),
        "BatchMode=yes".into(),
        "ConnectTimeout=10".into(),
        "ServerAliveInterval=5".into(),
        "ServerAliveCountMax=3".into(),
        "ClearAllForwardings=yes".into(),
        "PermitLocalCommand=no".into(),
        "ControlMaster=no".into(),
        "ControlPath=none".into(),
        "LogLevel=ERROR".into(),
    ] {
        c.arg("-o").arg(opt);
    }
    c.args(["-p", &dest.port.to_string(), "-l", &dest.user, "--"])
        .arg(&dest.host)
        .arg(mode);
    c
}

// ---------------------------------------------------------------- 所有主機

static LINKS: Mutex<BTreeMap<String, Arc<Link>>> = Mutex::new(BTreeMap::new());

fn links() -> MutexGuard<'static, BTreeMap<String, Arc<Link>>> {
    LINKS.lock().unwrap_or_else(|e| e.into_inner())
}

/// 加入的主機的連線；沒有加入 (或剛加入，還沒讀到設定) 時為 `None`
pub(super) fn find(name: &str) -> Option<Arc<Link>> {
    links().get(name).cloned()
}

/// 命令用的：不是 daemon 的連線，只能 [`Link::side`]
pub(super) fn connect(home: &Home, cfg: &Config, name: &str) -> Result<Link> {
    let host = cfg
        .hosts
        .get(name)
        .ok_or_else(|| Error::new(format!("no host {name}")))?;
    host.check(name)?;
    let key = secrets::get(home, &hosts::secret(name))?
        .ok_or_else(|| Error::new(format!("host {name} has no key; add it again (uran host add)")))?;
    Ok(Link::new(name, host.clone(), key))
}

/// WebUI 的主機清單：依名稱排序
pub(super) fn views(store: &Store, cfg: &Config) -> Result<Vec<HostView>> {
    let links: Vec<Arc<Link>> = links().values().cloned().collect();
    links
        .iter()
        .map(|l| {
            let egress = cfg.hosts.get(&l.name).and_then(|h| h.egress.as_ref());
            Ok(HostView {
                egress: egress.map(|e| e.allow.clone()),
                ..l.view(store.mail_waiting(&format!("host:{}", l.name))?)
            })
        })
        .collect()
}

/// 對外網路由這台提供的主機有 Agent 在工作：這台休眠它就斷網
pub(super) fn guests_working(cfg: &Config) -> bool {
    crate::uplink::guests(cfg)
        .any(|(name, _)| find(name).is_some_and(|l| l.follows() == Some(true) && l.follow().working))
}

/// 請設定跟著這台的主機做資料庫的事；沒有連上或沒有跟著為 `None`
pub(super) fn ask_db(name: &str, call: &super::db_pair::Call) -> Option<OpResult> {
    let link = find(name).filter(|l| l.follows() == Some(true))?;
    link.ask(remote::DB, serde_json::to_value(call).ok()?, DB_TIMEOUT)
}

/// 連著而且設定跟著這台的主機
pub(super) fn following() -> Vec<String> {
    links()
        .iter()
        .filter(|(_, l)| l.follows() == Some(true))
        .map(|(n, _)| n.clone())
        .collect()
}

/// daemon：依設定連線，加入、移除與改變的 [`RECHECK`] 內生效。讀不到設定時維持原狀
pub(super) fn serve(ctx: &Context) {
    // 上一個 daemon 已移除的主機留下的私鑰檔
    let _ = std::fs::remove_dir_all(ctx.path(FILES_DIR));
    let mut written = None;
    std::thread::scope(|scope| {
        loop {
            if let Ok(cfg) = Config::load_readonly(&ctx.home) {
                for l in sync(&ctx.home, &cfg) {
                    let (f, m, s, b) = (l.clone(), l.clone(), l.clone(), l.clone());
                    scope.spawn(move || l.run(&ctx.home));
                    scope.spawn(move || f.run_ports(&ctx.home, &|peer, d| host_forward::accept_dest(ctx, peer, d)));
                    scope.spawn(move || m.run_mail(&ctx.home));
                    scope.spawn(move || s.run_follow(&ctx.home));
                    scope.spawn(move || b.run_backup(&ctx.home));
                }
            }
            let now: BTreeMap<String, Status> = links().iter().map(|(n, l)| (n.clone(), l.status())).collect();
            if written.as_ref() != Some(&now) {
                match home::write_state(&ctx.home, STATE_FILE, &now) {
                    Ok(()) => written = Some(now),
                    Err(e) => dlog!("hosts: {}", sanitize::terminal_safe(&e.0)),
                }
            }
            std::thread::sleep(RECHECK);
        }
    });
}

/// 對齊設定：停止移除或改變的，回傳要開始的
fn sync(home: &Home, cfg: &Config) -> Vec<Arc<Link>> {
    let mut links = links();
    let want: BTreeMap<&String, (&Host, String)> = cfg
        .hosts
        .iter()
        .filter(|(n, h)| h.check(n).is_ok())
        .filter_map(|(n, h)| Some((n, (h, secrets::get(home, &hosts::secret(n)).ok()??))))
        .collect();
    links.retain(|n, l| {
        let keep = want
            .get(n)
            .is_some_and(|(h, k)| h.destination == l.host.destination && h.host_key == l.host.host_key && *k == l.key);
        if !keep {
            l.stop();
        }
        keep
    });
    let mut new = Vec::new();
    for (n, (h, k)) in want {
        if !links.contains_key(n) {
            let l = Arc::new(Link::new(n, h.clone(), k));
            links.insert(n.clone(), l.clone());
            new.push(l);
        }
    }
    new
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 沒有 `command=` 的 key：各種 shell 都認得；其他原因照原樣
    #[test]
    fn a_key_without_command_is_explained() {
        for e in [
            "bash: line 1: ops: command not found",
            "Welcome\nbash: ops: command not found\n\n",
            "sh: 1: ops: not found",
            "zsh:1: command not found: ops",
            "fish: Unknown command: ops",
        ] {
            assert_eq!(ended(e), NOT_LIMITED, "{e}");
        }
        for e in [
            "bash: uran: command not found",
            "user@vm: Permission denied (publickey).",
            "",
        ] {
            assert_ne!(ended(e), NOT_LIMITED, "{e}");
        }
        assert_eq!(detail(NOT_LIMITED), NOT_LIMITED, "not cut");
    }

    /// 斷線時不取信：還沒送出的仍列得出來、取消得掉
    #[test]
    fn mail_is_not_marked_as_sent_while_disconnected() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home {
            root: tmp.path().into(),
        };
        let store = crate::tasks::Store::open(&home).unwrap();
        store.mail_put("host:vm", "work", "{}").unwrap();
        let host = Host {
            destination: "me@vm:22".into(),
            host_key: String::new(),
            directs: Vec::new(),
            servers: Vec::new(),
            memory: Default::default(),
            egress: None,
        };
        let link = Link::new("vm", host, String::new());
        for status in [Status::Connecting, Status::Failed { why: "refused".into() }] {
            link.set(status);
            assert_eq!(link.swap(&home, "host:vm"), Ok(false));
            assert_eq!(store.mail_unsent("work").unwrap().len(), 1);
        }
    }
}

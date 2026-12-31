//! 兩台主機的 PostgreSQL 一主一備 (`docs/hosts.md`「資料庫」)：複製、斷線、升為主庫與換回。
//!
//! 加入主機的那台 (manager) 決定要做什麼 ([`steer`])，兩台各做自己的部分 ([`act`])；要求走主機之間既有的連線。
//! 資料的連線都從備庫那台開出：agent 與備庫的 PostgreSQL → `uran-db-relay` → 這個 daemon → ssh → 主庫。
//!
//! 換成另一台的內容一律整份重新複製，舊的留到新的能用為止。
//! 角色記在 `state/db-pair.toml` ([`crate::db_pair`])，先寫檔再動手，中斷後從那裡接著做。

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::host_forward::{Dest, Mux, Target};
use super::web::OpResult;
use super::{Context, backup, forward, host_forward};
use crate::db_pair::{self, Copying, Fork, Node, Pair, Role, Side, Verdict, Want};
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::lock::Lock;
use crate::{process, sanitize, secrets, time};

const CONTAINER: &str = "uran-db-relay";
const PROGRAM: &str = "/umbriel";
const IMAGE: &str = "localhost/uran-umbriel:latest";
/// compose 的 `db-data`
const VOLUME: &str = "uran_db-data";
const STAMP: &str = "state/db-relay.stamp";
/// 主庫多久確認一次轉接容器的 image 還在，不在時重建
const BUILD_LOOK_EVERY: Duration = Duration::from_secs(5 * 60);
/// 複製用帳號的密碼。只有 LOGIN 與 REPLICATION，不能讀寫資料表
pub const REPLICA_SECRET: &str = "db-replica-password";
const AGENT_SECRET: &str = "db-agent-password";
/// 兩台最近的狀況，給 CLI 與 WebUI
const SEEN: &str = "db-nodes.toml";
const ACT_LOCK: &str = "state/db-act.lock";

const TICK: Duration = Duration::from_millis(500);
const STEER_EVERY: Duration = Duration::from_secs(5);
/// 沒有配對時：只為了知道能不能配對
const LOOK_EVERY: Duration = Duration::from_secs(60);
/// 連著卻沒有在複製這麼久：重新複製
const STUCK: Duration = Duration::from_secs(120);
/// 自動重新複製的間隔：複製完又馬上跟不上時不一直重做
const RECOPY_EVERY: Duration = Duration::from_secs(60 * 60);
/// 交出主庫之後，這麼久還沒叫另一台升級就不換了
const PROMOTE_WITHIN: Duration = Duration::from_secs(90);
/// 交出主庫之後沒有下文 (斷線)：自己恢復。要長於 [`PROMOTE_WITHIN`] 加上另一台升級最久的時間
/// (等 PostgreSQL 回應約 150 秒、升級 60 秒)，否則兩台都能寫
const HANDED_MAX: Duration = Duration::from_secs(6 * 60);
const SQL_TIMEOUT: Duration = Duration::from_secs(60);
const SERVER_TIMEOUT: Duration = Duration::from_secs(180);
const COPY_TIMEOUT: Duration = Duration::from_secs(6 * 60 * 60);

static WAKE: super::daemon::Wake = super::daemon::Wake::new();

pub fn wake() {
    WAKE.wake();
}

// ---------------------------------------------------------------- 容器

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Server {
    Start,
    Stop,
    Restart,
}

/// 這台的 PostgreSQL 與轉接容器 (測試以本機程序代替容器)
pub trait Place: Sync {
    fn home(&self) -> &Home;
    /// 設定啟用了資料庫
    fn enabled(&self) -> bool;
    /// 在執行中的 db 容器執行
    fn exec(&self, args: &[&str]) -> Result<Command>;
    /// db 容器停著時，在同一個 volume 執行一段固定的 bash
    fn offline(&self, script: &str) -> Result<Command>;
    fn server(&self, to: Server) -> Result<()>;
    fn server_up(&self) -> bool;
    /// 在轉接容器執行 `umbriel <args>`
    fn relay(&self, args: &[&str]) -> Result<Command>;
    /// 轉接容器在執行，而且比 db 容器晚啟動 (db 重啟後它還留在舊的 network namespace)
    fn relay_fresh(&self) -> bool;
    /// 轉接容器的 image 已是這個版本的
    fn relay_built(&self) -> bool;
    fn relay_build(&self) -> Result<()>;
    /// `relay_built` 之後才能啟動
    fn relay_start(&self) -> Result<()>;
    fn relay_stop(&self) -> Result<()>;
    /// 到另一台的連線；沒有連上為 `None`
    fn mux(&self, peer: &str) -> Option<Arc<Mux>>;
    fn dump(&self) -> Result<i64>;
    /// 資料庫的密碼換了：agent 容器要重建
    fn password_changed(&self);
}

struct Real<'a>(&'a Context);

/// 和 `uran start` 不同時進行
fn starting(ctx: &Context) -> Result<Lock> {
    Lock::wait_at(
        &ctx.path(crate::lock::START_FILE),
        "another uran is starting services",
        900,
    )
}

impl Real<'_> {
    fn started_at(&self, container: &str) -> Option<String> {
        let mut cmd = self.0.engine().ok()?.cli();
        cmd.args([
            "inspect",
            "--type",
            "container",
            "-f",
            r#"{{.State.Running}} {{index .Config.Labels "io.uran.home"}} {{.State.StartedAt}}"#,
            container,
        ]);
        let out = process::output_within(&mut cmd, Duration::from_secs(10))?;
        let (running, rest) = out.trim().split_once(' ')?;
        let (label, at) = rest.split_once(' ')?;
        (running == "true" && label == super::home_id(&self.0.home)).then(|| at.to_string())
    }

    fn db_container(&self) -> Option<String> {
        let mut cmd = self.0.compose_all().ok()?;
        let id = process::output_within(cmd.args(["ps", "-q", "db"]), Duration::from_secs(10))?;
        Some(id.trim().to_string()).filter(|i| !i.is_empty())
    }
}

impl Place for Real<'_> {
    fn home(&self) -> &Home {
        &self.0.home
    }

    fn enabled(&self) -> bool {
        self.0.applied().db.enabled
    }

    fn exec(&self, args: &[&str]) -> Result<Command> {
        let mut c = self.0.compose_all()?;
        c.args(["exec", "-T", "db"]).args(args);
        Ok(c)
    }

    fn offline(&self, script: &str) -> Result<Command> {
        let mut c = self.0.compose_all()?;
        c.args([
            "run",
            "--rm",
            "--no-deps",
            "-T",
            "--entrypoint",
            "/bin/bash",
            "db",
            "-c",
            script,
        ]);
        Ok(c)
    }

    fn server(&self, to: Server) -> Result<()> {
        let mut c = self.0.compose_all()?;
        match to {
            Server::Start => c.args(["up", "-d", "--no-deps", "--no-build", "db"]),
            // PostgreSQL 停止前會把剩下的紀錄送完
            Server::Stop => c.args(["stop", "-t", "120", "db"]),
            Server::Restart => c.args(["restart", "-t", "120", "db"]),
        };
        process::output_bytes_or_reason(&mut c, SERVER_TIMEOUT)
            .map(drop)
            .map_err(|e| Error::new(format!("the database container: {e}")))
    }

    fn server_up(&self) -> bool {
        self.db_container().and_then(|c| self.started_at(&c)).is_some()
    }

    fn relay(&self, args: &[&str]) -> Result<Command> {
        let mut c = self.0.engine()?.cli();
        c.args(["exec", "-i", CONTAINER, PROGRAM]).args(args);
        Ok(c)
    }

    fn relay_fresh(&self) -> bool {
        let db = self.db_container().and_then(|c| self.started_at(&c));
        // RFC 3339，同一台引擎：直接比字串
        matches!((db, self.started_at(CONTAINER)), (Some(db), Some(relay)) if relay >= db)
    }

    fn relay_built(&self) -> bool {
        let want = crate::assets::image_inputs_hash();
        std::fs::read_to_string(self.0.path(STAMP)).is_ok_and(|s| s.trim() == want)
            && self
                .0
                .engine()
                .is_ok_and(|e| process::succeeds(e.cli().args(["image", "inspect", IMAGE])))
    }

    fn relay_build(&self) -> Result<()> {
        let ctx = self.0;
        let _lock = starting(ctx)?;
        let stamp = ctx.path(STAMP);
        let _ = std::fs::remove_file(&stamp);
        super::clock::checked(ctx, || super::build::run_satellite(ctx, "db-relay"))?;
        home::write_atomic(&stamp, crate::assets::image_inputs_hash().as_bytes())
    }

    fn relay_start(&self) -> Result<()> {
        let ctx = self.0;
        // exec 的內容是所有查詢與資料
        if let Some(why) = super::web::insecure_engine_host(&|v| std::env::var(v).ok()) {
            return Err(Error::new(why));
        }
        let _lock = starting(ctx)?;
        let mut up = ctx.compose_all()?;
        up.args(["up", "-d", "--no-deps", "--no-build", "--force-recreate", "db-relay"]);
        process::output_bytes_or_reason(&mut up, SERVER_TIMEOUT)
            .map(drop)
            .map_err(|e| Error::new(format!("the database relay: {e}")))
    }

    fn relay_stop(&self) -> Result<()> {
        if self.started_at(CONTAINER).is_none()
            && !process::succeeds(self.0.engine()?.cli().args([
                "inspect",
                "--type",
                "container",
                "-f",
                "{{.Id}}",
                CONTAINER,
            ]))
        {
            return Ok(());
        }
        let mut c = self.0.compose_all()?;
        process::output_bytes_or_reason(c.args(["rm", "-s", "-f", "db-relay"]), SERVER_TIMEOUT)
            .map(drop)
            .map_err(|e| Error::new(format!("the database relay: {e}")))
    }

    fn mux(&self, peer: &str) -> Option<Arc<Mux>> {
        host_forward::mux(peer)
    }

    fn dump(&self) -> Result<i64> {
        backup::dump(self.0)?.all()
    }

    fn password_changed(&self) {
        use uran_web_proto::admin::{RestartAct, RestartDo};
        let done = serde_json::from_value(json!(self.0.cfg.web.user))
            .map_err(|e| e.to_string())
            .and_then(|user| {
                super::restart::act(
                    self.0,
                    &user,
                    &RestartAct {
                        action: RestartDo::Wait,
                    },
                )
            });
        if let Err(e) = done {
            dlog!(
                "database: agents need uran start to use the new password: {}",
                sanitize::terminal_safe(&e)
            );
        }
    }
}

// ---------------------------------------------------------------- PostgreSQL

/// 只有本機 socket 免密碼。官方 image 的預設也讓 127.0.0.1 免密碼，另一台與轉接容器都從那裡連，不能留
const HBA: &str = "local all all trust\n\
host all postgres all reject\n\
host all uran_replica all reject\n\
host replication uran_replica samehost scram-sha-256\n\
host all all all scram-sha-256\n";

/// 換上 [`HBA`]，再執行 stdin 的 SQL
fn setup_script() -> String {
    format!(
        "set -euo pipefail\numask 077\ncat > \"$PGDATA/pg_hba.conf.new\" <<'EOF'\n{HBA}EOF\n\
         mv \"$PGDATA/pg_hba.conf.new\" \"$PGDATA/pg_hba.conf\"\n\
         exec psql -X -q -A -t -v ON_ERROR_STOP=1 -U postgres -d postgres -f -"
    )
}

/// 密碼：自動產生的十六進位，或使用者設定的一行可見 ASCII
fn quoted(s: &str) -> Result<String> {
    let s = secrets::validate(s)?;
    // E'' 的跳脫：不受 standard_conforming_strings 影響
    Ok(format!("E'{}'", s.replace('\\', "\\\\").replace('\'', "\\'")))
}

fn failed(what: &str) -> impl Fn(String) -> Error + '_ {
    move |why| Error::new(format!("{what}: {why}"))
}

/// 一段 SQL，經 stdin (含密碼，不出現在命令列)
fn setup(p: &dyn Place, sql: &str) -> Result<()> {
    let sql =
        format!("SET log_min_error_statement = panic;\nSET log_statement = 'none';\n{sql}\nSELECT pg_reload_conf();\n");
    process::feed(&mut p.exec(&["/bin/bash", "-c", &setup_script()])?, &sql, SQL_TIMEOUT)
        .map(drop)
        .map_err(failed("PostgreSQL"))
}

fn query(p: &dyn Place, sql: &str) -> Result<String> {
    process::feed(
        &mut p.exec(&[
            "psql",
            "-X",
            "-q",
            "-A",
            "-t",
            "-v",
            "ON_ERROR_STOP=1",
            "-U",
            "postgres",
            "-d",
            "postgres",
            "-f",
            "-",
        ])?,
        sql,
        SQL_TIMEOUT,
    )
    .map(|s| s.trim().to_string())
    .map_err(failed("PostgreSQL"))
}

/// 一行 JSON。LSN 以位元組數表示。最後寫入的時間在重新啟動後要從交易的編號查
const STATUS: &str = "SELECT json_build_object(
 'recovery', pg_is_in_recovery(),
 'major', current_setting('server_version_num')::int / 10000,
 'size', coalesce((SELECT sum(pg_database_size(oid)) FROM pg_database WHERE datconnlimit <> -2
   AND datname !~ '^uran_(restore|replaced)_[0-9a-f]{16}$'
   AND (datname = 'agent_db' OR pg_get_userbyid(datdba) = 'agent_db_user')), 0),
 'next_xid', pg_snapshot_xmax(pg_current_snapshot())::text::numeric,
 'last_write_ms', CASE WHEN current_setting('track_commit_timestamp') = 'on'
   THEN floor(extract(epoch FROM coalesce((SELECT timestamp FROM pg_last_committed_xact()), pg_xact_commit_timestamp(
     ((pg_snapshot_xmax(pg_current_snapshot())::text::bigint - 1) % 4294967296)::text::xid))) * 1000)::bigint END,
 'streaming', EXISTS (SELECT FROM pg_stat_replication WHERE usename = 'uran_replica' AND state = 'streaming'),
 'lag', CASE WHEN NOT pg_is_in_recovery() THEN (SELECT greatest(pg_wal_lsn_diff(pg_current_wal_lsn(), replay_lsn), 0)::bigint
   FROM pg_stat_replication WHERE usename = 'uran_replica' AND state = 'streaming' ORDER BY replay_lsn DESC NULLS LAST LIMIT 1) END,
 'lost', EXISTS (SELECT FROM pg_replication_slots WHERE slot_name = 'uran_standby' AND wal_status = 'lost'),
 'received', CASE WHEN pg_is_in_recovery() THEN
   greatest(pg_wal_lsn_diff(pg_last_wal_receive_lsn(), '0/0'), pg_wal_lsn_diff(pg_last_wal_replay_lsn(), '0/0'))::bigint END,
 'listen', current_setting('listen_addresses'),
 'stamps', current_setting('track_commit_timestamp') = 'on')";

#[derive(Debug, Deserialize)]
struct Pg {
    recovery: bool,
    major: u32,
    size: u64,
    next_xid: u64,
    last_write_ms: Option<i64>,
    streaming: bool,
    lag: Option<u64>,
    lost: bool,
    received: Option<u64>,
    listen: String,
    stamps: bool,
}

fn pg(p: &dyn Place) -> Result<Pg> {
    serde_json::from_str(&query(p, STATUS)?).map_err(|e| Error::new(format!("PostgreSQL: unexpected status: {e}")))
}

/// 等到接受連線
fn ready(p: &dyn Place) -> Result<Pg> {
    let until = Instant::now() + Duration::from_secs(90);
    loop {
        match pg(p) {
            Ok(s) => return Ok(s),
            Err(e) if Instant::now() >= until => return Err(e),
            Err(_) => std::thread::sleep(TICK),
        }
    }
}

fn restart(p: &dyn Place) -> Result<Pg> {
    p.server(Server::Restart)?;
    ready(p)
}

/// 讓這台當主庫：複製用的帳號、保留給備庫的紀錄 (最多 2 GB)、只接受要密碼的連線
fn prepare(p: &dyn Place) -> Result<()> {
    let password = quoted(&secrets::get_or_generate(p.home(), REPLICA_SECRET)?)?;
    setup(
        p,
        &format!(
            "DO $$ BEGIN IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'uran_replica') THEN CREATE ROLE uran_replica; END IF; END $$;
ALTER ROLE uran_replica LOGIN REPLICATION NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS NOINHERIT CONNECTION LIMIT 8 PASSWORD {password};
SELECT pg_drop_replication_slot(slot_name) FROM pg_replication_slots WHERE slot_name = 'uran_standby' AND wal_status = 'lost' AND NOT active;
SELECT pg_create_physical_replication_slot('uran_standby', true) WHERE NOT EXISTS (SELECT FROM pg_replication_slots WHERE slot_name = 'uran_standby');
ALTER SYSTEM SET max_slot_wal_keep_size = '2GB';
ALTER SYSTEM SET track_commit_timestamp = on;
ALTER SYSTEM RESET listen_addresses;
ALTER SYSTEM RESET primary_conninfo;
ALTER SYSTEM RESET primary_slot_name;"
        ),
    )?;
    let s = pg(p)?;
    if s.listen != "*" || !s.stamps {
        let s = restart(p)?;
        if s.listen != "*" {
            return Err(Error::new(format!(
                "PostgreSQL listens on {:?}, not on the internal network",
                s.listen
            )));
        }
    }
    Ok(())
}

/// 備庫的設定：只聽 loopback (agent 的連線由轉接容器接)，向轉接容器要主庫的資料。密碼從 stdin 讀
const FOLLOW_CONF: &str = r#"
[[ "$PGPASSWORD" =~ ^[0-9A-Za-z]+$ ]] || { echo "unexpected replication password" >&2; exit 1; }
cat >> "$to/postgresql.auto.conf" <<EOF
listen_addresses = '127.0.0.1'
primary_conninfo = 'host=127.0.0.1 port=5434 user=uran_replica password=$PGPASSWORD application_name=uran sslmode=disable'
primary_slot_name = 'uran_standby'
EOF
touch "$to/standby.signal"
"#;

/// 從主庫複製整份到 `incoming`。這台的資料還在用原本的資料夾。
/// 這台的 PostgreSQL 剛重新啟動，轉接容器要跟著重建才接得到主庫，先等它
fn copy_script() -> String {
    format!(
        "set -euo pipefail\numask 077\nread -r PGPASSWORD\nexport PGPASSWORD\nto=\"${{PGDATA%/*}}/incoming\"\nrm -rf \"$to\"\n\
         for _ in {{1..60}}; do pg_isready -q -h 127.0.0.1 -p 5434 -U uran_replica && break; sleep 0.5; done\n\
         pg_basebackup -h 127.0.0.1 -p 5434 -U uran_replica -D \"$to\" -X stream -S uran_standby --checkpoint=fast --no-password\n\
         {FOLLOW_CONF}touch \"$to/uran-complete\"\n"
    )
}

/// 換上 `incoming`。每一步都可以重做；舊的留在 `previous`
const SWAP: &str = r#"set -euo pipefail
cd "${PGDATA%/*}"
[ -e incoming/uran-complete ] || { echo "the copy is not complete" >&2; exit 3; }
if [ -d previous ]; then rm -rf "$PGDATA"; else mv "$PGDATA" previous; fi
mv incoming "$PGDATA"
rm "$PGDATA/uran-complete"
sync
"#;

const CLEAN: &str = "rm -rf \"${PGDATA%/*}/incoming\" \"${PGDATA%/*}/previous\"";

/// 主庫正常停止後改當備庫，不必重新複製
fn rejoin_script() -> String {
    format!("set -euo pipefail\numask 077\nread -r PGPASSWORD\nto=\"$PGDATA\"\n{FOLLOW_CONF}")
}

/// 停止時最後一筆紀錄的位置
const LAST_LSN: &str = "LC_ALL=C pg_controldata \"$PGDATA\" | sed -n -e 's/^Database cluster state: *//p' -e 's/^Latest checkpoint location: *//p'";

fn lsn(s: &str) -> Option<u64> {
    let (hi, lo) = s.split_once('/')?;
    let hex = |s: &str| u32::from_str_radix(s, 16).ok().map(u64::from);
    Some(hex(hi)? << 32 | hex(lo)?)
}

// ---------------------------------------------------------------- 一台的動作

/// 一台要做的事。[`Call::Status`] 以外的同時只做一件
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Call {
    Status,
    /// 當主庫，讓對方來複製；回傳 [`Passwords`]
    Serve,
    /// 備庫升為主庫
    Promote,
    /// 換成對方的內容，之後當備庫。先備份；在背景做，進度看 [`Node::copying`]
    Follow(Passwords),
    /// 主庫停止寫入，回傳最後的位置
    HandOver,
    /// 沒有換成：繼續當主庫
    Resume,
    /// [`Call::HandOver`] 之後當備庫
    Rejoin(Passwords),
    /// 不再配對，留下目前的內容自己用
    Leave,
}

/// 兩台的資料庫帳號相同
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Passwords {
    agent: String,
    replica: String,
}

impl Passwords {
    fn of(home: &Home) -> Result<Self> {
        Ok(Self {
            agent: secrets::get_or_generate(home, AGENT_SECRET)?,
            replica: secrets::get_or_generate(home, REPLICA_SECRET)?,
        })
    }

    /// 存進 `secrets/`；agent 的密碼有沒有變
    fn save(&self, home: &Home) -> Result<bool> {
        let changed = secrets::get(home, AGENT_SECRET)?.as_deref() != Some(&self.agent);
        for (name, v) in [(AGENT_SECRET, &self.agent), (REPLICA_SECRET, &self.replica)] {
            if secrets::get(home, name)?.as_deref() != Some(v) {
                secrets::set(home, name, v)?;
            }
        }
        Ok(changed)
    }
}

#[derive(Default)]
struct Memory {
    /// 停下來交出主庫的時間
    handed: Option<Instant>,
}

static MEMORY: Mutex<Memory> = Mutex::new(Memory { handed: None });

fn memory() -> MutexGuard<'static, Memory> {
    MEMORY.lock().unwrap_or_else(|e| e.into_inner())
}

fn acting(home: &Home) -> Result<Lock> {
    Lock::wait_at(&home.path(ACT_LOCK), "another change of the database is running", 300)
}

pub fn status(p: &dyn Place) -> Node {
    let pair = db_pair::load(p.home());
    let mut n = Node {
        role: pair.as_ref().map(|p| p.role),
        copying: pair.as_ref().is_some_and(|p| p.copying.is_some()),
        fork: pair.as_ref().and_then(|p| p.fork.clone()),
        dumped: pair
            .as_ref()
            .and_then(|p| p.copying.as_ref().map_or(p.dumped, |c| c.dumped)),
        problem: pair.and_then(|p| p.problem),
        arch: std::env::consts::ARCH.into(),
        ..Node::default()
    };
    if !p.enabled() {
        n.problem = Some("the database is disabled (uran db enable)".into());
        return n;
    }
    match pg(p) {
        Ok(s) => {
            n.up = true;
            n.major = s.major;
            n.recovery = s.recovery;
            n.size = s.size;
            n.next_xid = s.next_xid;
            n.last_write_ms = s.last_write_ms;
            n.streaming = s.streaming;
            // 另一台已經跟著這台：升級時的位置不再有用，留著會讓下次斷線後分不出誰寫過
            if s.streaming && n.role == Some(Role::Primary) && n.fork.is_some() {
                n.fork = None;
                let cleared = db_pair::update(p.home(), |x| {
                    if let Some(x) = x.as_mut().filter(|x| x.role == Role::Primary) {
                        x.fork = None;
                    }
                    Ok(())
                });
                if let Err(e) = cleared {
                    n.problem.get_or_insert(e.0);
                }
            }
            n.lag = s.lag;
            n.lost = s.lost;
            n.received = s.received;
        }
        Err(e) => {
            n.problem.get_or_insert(e.0);
        }
    }
    n
}

/// 執行一件事。`peer`：對方的代號，只能動和它的配對
pub fn act(p: &dyn Place, peer: &str, call: Call) -> Result<Value> {
    if let Call::Status = call {
        return serde_json::to_value(status(p)).map_err(|e| Error::new(e.to_string()));
    }
    let home = p.home();
    let _lock = acting(home)?;
    let pair = db_pair::load(home);
    if let Some(other) = pair.as_ref().filter(|x| x.peer != peer) {
        return Err(Error::new(format!(
            "the database here is already paired with another computer ({}); stop that first (uran db standby --stop)",
            other.peer
        )));
    }
    if !p.enabled() && !matches!(call, Call::Leave) {
        return Err(Error::new("the database is disabled (uran db enable)"));
    }
    let role = pair.as_ref().map(|p| p.role);
    let done = match call {
        Call::Status => Value::Null,
        Call::Serve => {
            if role == Some(Role::Standby) {
                return Err(Error::new("the database here is the standby"));
            }
            prepare(p)?;
            save(home, peer, Role::Primary, |_| {})?;
            serde_json::to_value(Passwords::of(home)?).map_err(|e| Error::new(e.to_string()))?
        }
        Call::Promote => {
            promote(p, peer)?;
            serde_json::to_value(Passwords::of(home)?).map_err(|e| Error::new(e.to_string()))?
        }
        Call::Follow(pw) => {
            if !pw.replica.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err(Error::new("unexpected replication password"));
            }
            let changed = pw.save(home)?;
            save(home, peer, Role::Standby, |x| {
                x.fork = None;
                x.copying = Some(Copying {
                    since_ms: time::now_ms(),
                    closed: false,
                    dumped: None,
                    password_changed: changed || x.copying.as_ref().is_some_and(|c| c.password_changed),
                });
            })?;
            Value::Null
        }
        Call::HandOver => {
            if role != Some(Role::Primary) {
                return Err(Error::new("the database here is not the primary"));
            }
            // 換成備庫後要它才連得到主庫；建置要幾分鐘，先停主庫的話這段時間沒有資料庫
            if !p.relay_built() {
                return Err(Error::new(
                    "the database relay of the primary is still being built (uran logs daemon there); nothing was switched, try again in a few minutes",
                ));
            }
            memory().handed = Some(Instant::now());
            let last = hand_over(p).inspect_err(|_| {
                memory().handed = None;
                let _ = p.server(Server::Start);
            })?;
            // 停止要多久不一定：停好才開始算
            memory().handed = Some(Instant::now());
            last
        }
        Call::Resume => {
            resume(p)?;
            Value::Null
        }
        Call::Rejoin(pw) => {
            if memory().handed.take().is_none() {
                return Err(Error::new("the database here was not handed over"));
            }
            let changed = pw.save(home)?;
            process::feed(
                &mut p.offline(&rejoin_script())?,
                &format!("{}\n", pw.replica),
                SERVER_TIMEOUT,
            )
            .map_err(failed("PostgreSQL"))?;
            save(home, peer, Role::Standby, |x| x.fork = None)?;
            p.server(Server::Start)?;
            ready(p)?;
            // 之前替對方保留的紀錄
            query(
                p,
                "SELECT pg_drop_replication_slot(slot_name) FROM pg_replication_slots WHERE slot_name = 'uran_standby' AND NOT active",
            )?;
            if changed {
                p.password_changed();
            }
            Value::Null
        }
        Call::Leave => {
            if role.is_some() {
                leave(p)?;
            }
            Value::Null
        }
    };
    wake();
    Ok(done)
}

fn save(home: &Home, peer: &str, role: Role, f: impl FnOnce(&mut Pair)) -> Result<()> {
    db_pair::update(home, |x| {
        let was = x.get_or_insert_with(|| Pair::new(peer, role));
        was.role = role;
        was.problem = None;
        f(was);
        Ok(())
    })
}

/// 等備庫套用完收到的紀錄。最後一筆可能只收到一半，套用不了，所以不一直等
fn replayed(p: &dyn Place) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(5);
    let done = "SELECT coalesce(pg_last_wal_replay_lsn() >= pg_last_wal_receive_lsn(), true)";
    while query(p, done)? != "t" && Instant::now() < until {
        std::thread::sleep(TICK);
    }
    Ok(())
}

/// 備庫升為主庫。先記下升級前的位置：之後才知道兩邊各自有沒有寫過
fn promote(p: &dyn Place, peer: &str) -> Result<()> {
    let home = p.home();
    let pair = db_pair::load(home).ok_or_else(|| Error::new("the database here is not paired"))?;
    if pair.role != Role::Standby {
        return Ok(());
    }
    if pair.copying.is_some() {
        return Err(Error::new(
            "the copy is not complete, so the database here cannot become the primary",
        ));
    }
    if ready(p)?.recovery {
        replayed(p)?;
        // 升級之後才看會連這台剛寫的也算進去，另一台寫過的就漏掉，沒問就換掉它的。升級前的只會偏低：頂多多問一次
        let xid = pg(p)?.next_xid;
        db_pair::update(home, |x| {
            if let Some(x) = x {
                x.fork = Some(Fork {
                    xid,
                    at_ms: time::now_ms(),
                });
            }
            Ok(())
        })?;
        if query(p, "SELECT pg_promote(true, 60)")? != "t" {
            return Err(Error::new("PostgreSQL did not become the primary within 60 seconds"));
        }
    }
    save(home, peer, Role::Primary, |_| {})?;
    // 先放開 5432，PostgreSQL 才聽得了
    p.relay_stop()?;
    prepare(p)
}

/// 不交出去了
fn resume(p: &dyn Place) -> Result<()> {
    memory().handed = None;
    p.server(Server::Start)?;
    ready(p).map(drop)
}

/// 交出去之後太久沒有下文
fn abandoned(handed: Option<Instant>, now: Instant) -> bool {
    handed.is_some_and(|t| now.saturating_duration_since(t) > HANDED_MAX)
}

/// 交出去之後沒有下文時恢復。等鎖的期間可能剛交出去或已當備庫，取得之後再看一次
fn give_up(p: &dyn Place) -> Result<()> {
    let _lock = acting(p.home())?;
    if !abandoned(memory().handed, Instant::now()) {
        return Ok(());
    }
    dlog!("database: nobody took over, so this computer stays the primary");
    resume(p)
}

fn hand_over(p: &dyn Place) -> Result<Value> {
    let s = pg(p)?;
    if s.recovery || !s.streaming {
        return Err(Error::new(
            "the standby is not copying right now, so the primary cannot be switched without losing data",
        ));
    }
    p.server(Server::Stop)?;
    let out = process::feed(&mut p.offline(LAST_LSN)?, "", SERVER_TIMEOUT).map_err(failed("PostgreSQL"))?;
    let mut lines = out.lines().map(str::trim);
    if lines.next() != Some("shut down") {
        return Err(Error::new("PostgreSQL did not shut down cleanly"));
    }
    let at = lines
        .next()
        .and_then(lsn)
        .ok_or_else(|| Error::new("PostgreSQL did not report its last position"))?;
    Ok(json!(at))
}

/// 不再配對。備庫留下目前的內容，改成可以寫的
fn leave(p: &dyn Place) -> Result<()> {
    let home = p.home();
    let pair = db_pair::load(home);
    // 先不讓對方連，再收拾
    db_pair::update(home, |x| {
        *x = None;
        Ok(())
    })?;
    memory().handed = None;
    p.relay_stop()?;
    if !p.enabled() {
        return Ok(());
    }
    if !p.server_up() {
        p.server(Server::Start)?;
    }
    if ready(p)?.recovery && query(p, "SELECT pg_promote(true, 60)")? != "t" {
        return Err(Error::new("PostgreSQL did not become writable within 60 seconds"));
    }
    setup(
        p,
        "SELECT pg_terminate_backend(active_pid) FROM pg_replication_slots WHERE slot_name = 'uran_standby' AND active;
SELECT pg_sleep(0.2);
SELECT pg_drop_replication_slot(slot_name) FROM pg_replication_slots WHERE slot_name = 'uran_standby' AND NOT active;
DO $$ BEGIN IF EXISTS (SELECT FROM pg_roles WHERE rolname = 'uran_replica') THEN ALTER ROLE uran_replica NOLOGIN PASSWORD NULL; END IF; END $$;
ALTER SYSTEM RESET listen_addresses;
ALTER SYSTEM RESET primary_conninfo;
ALTER SYSTEM RESET primary_slot_name;",
    )?;
    if pg(p)?.listen != "*" {
        restart(p)?;
    }
    if pair.is_some_and(|p| p.copying.is_some()) {
        clean(p);
    }
    Ok(())
}

/// 清掉複製到一半與換下來的
fn clean(p: &dyn Place) {
    let done = p
        .exec(&["/bin/bash", "-c", CLEAN])
        .and_then(|mut c| process::feed(&mut c, "", SERVER_TIMEOUT).map_err(Error::new));
    if let Err(e) = done {
        dlog!("database: {}", sanitize::terminal_safe(&e.0));
    }
}

/// [`Call::Follow`] 的背景工作；中斷後重來 (備份過的不再備份)
fn copy(p: &dyn Place) -> Result<()> {
    let home = p.home();
    let current = || {
        db_pair::load(home)
            .filter(|x| x.role == Role::Standby)
            .and_then(|x| x.copying)
    };
    let mark = |f: &dyn Fn(&mut Copying)| {
        db_pair::update(home, |x| {
            if let Some(c) = x.as_mut().and_then(|x| x.copying.as_mut()) {
                f(c);
            }
            Ok(())
        })
    };
    let Some(mut c) = current() else { return Ok(()) };
    if !c.closed {
        let _lock = acting(home)?;
        if !p.server_up() {
            p.server(Server::Start)?;
        }
        ready(p)?;
        // 之後的寫入不會在備份裡：先只留這台自己的連線
        setup(p, "ALTER SYSTEM SET listen_addresses = '127.0.0.1';")?;
        restart(p)?;
        mark(&|c| c.closed = true)?;
        c.closed = true;
    }
    if c.dumped.is_none() {
        let at = p.dump()?;
        mark(&|c| c.dumped = Some(at))?;
    }
    if !p.server_up() {
        p.server(Server::Start)?;
        ready(p)?;
    }
    let password = secrets::get(home, REPLICA_SECRET)?.ok_or_else(|| Error::new("no replication password"))?;
    process::feed(
        &mut p.exec(&["/bin/bash", "-c", &copy_script()])?,
        &format!("{password}\n"),
        COPY_TIMEOUT,
    )
    .map_err(failed("copying from the primary"))?;
    let _lock = acting(home)?;
    // 複製途中取消了
    let Some(c) = current() else { return Ok(()) };
    p.server(Server::Stop)?;
    process::feed(&mut p.offline(SWAP)?, "", SERVER_TIMEOUT).map_err(failed("PostgreSQL"))?;
    p.server(Server::Start)?;
    if !ready(p)?.recovery {
        return Err(Error::new("PostgreSQL did not start as a standby"));
    }
    save(
        home,
        &db_pair::load(home).map(|x| x.peer).unwrap_or_default(),
        Role::Standby,
        |x| {
            x.copying = None;
            x.dumped = c.dumped;
        },
    )?;
    clean(p);
    if c.password_changed {
        p.password_changed();
    }
    wake();
    Ok(())
}

// ---------------------------------------------------------------- 轉接

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Off,
    Upstream,
    Local,
}

/// agent 的連線現在接到哪裡
fn mode(pair: &Pair, linked: bool) -> Mode {
    match &pair.copying {
        // PostgreSQL 還佔著 5432
        Some(c) if !c.closed => Mode::Off,
        _ if linked => Mode::Upstream,
        // 這台的內容即將換掉，不能再寫
        Some(_) => Mode::Off,
        None => Mode::Local,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum FromRelay {
    Open { id: u64 },
}

fn end(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// 一條轉接的控制通道，執行到這台不再是備庫 (`Ok`) 或通道中斷
fn session(p: &dyn Place, over: &AtomicBool) -> Result<()> {
    if !p.relay_fresh() {
        if !p.relay_built() {
            p.relay_build()?;
        }
        p.relay_start()?;
    }
    let mut child = p
        .relay(&["control"])?
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| Error::io("the database relay", e))?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        end(&mut child);
        return Err(Error::new("the database relay: no stdio"));
    };
    let control = Mutex::new(stdin);
    let closed = AtomicBool::new(false);
    let res = std::thread::scope(|s| {
        s.spawn(|| {
            opens(p, stdout, &control, &closed);
            closed.store(true, Ordering::SeqCst);
        });
        let res = keep_mode(p, over, &control, &closed);
        closed.store(true, Ordering::SeqCst);
        let _ = child.kill();
        res
    });
    let _ = child.wait();
    res
}

fn send(control: &Mutex<ChildStdin>, v: &Value) -> std::io::Result<()> {
    let mut w = control.lock().unwrap_or_else(|e| e.into_inner());
    w.write_all(format!("{v}\n").as_bytes())?;
    w.flush()
}

fn keep_mode(p: &dyn Place, over: &AtomicBool, control: &Mutex<ChildStdin>, closed: &AtomicBool) -> Result<()> {
    let mut sent = None;
    let mut looked = Instant::now();
    loop {
        let pair = db_pair::load(p.home()).filter(|x| x.role == Role::Standby);
        let Some(pair) = pair.filter(|_| p.enabled() && !over.load(Ordering::SeqCst)) else {
            return Ok(());
        };
        if closed.load(Ordering::SeqCst) {
            return Err(Error::new("the database relay closed its control channel"));
        }
        if looked.elapsed() > Duration::from_secs(5) {
            if !p.relay_fresh() {
                return Err(Error::new("the database restarted"));
            }
            looked = Instant::now();
        }
        let want = mode(&pair, p.mux(&pair.peer).is_some());
        if sent != Some(want) {
            let name = match want {
                Mode::Off => "off",
                Mode::Upstream => "upstream",
                Mode::Local => "local",
            };
            send(control, &json!({"mode": name})).map_err(|e| Error::io("the database relay", e))?;
            sent = Some(want);
        }
        std::thread::sleep(TICK);
    }
}

/// 把轉接容器要的連線接到主庫
fn opens(p: &dyn Place, stdout: impl Read, control: &Mutex<ChildStdin>, closed: &AtomicBool) {
    let mut reader = BufReader::new(stdout);
    std::thread::scope(|s| {
        loop {
            let mut line = Vec::new();
            let id = match (&mut reader).take(1024).read_until(b'\n', &mut line) {
                Ok(n) if n > 0 => serde_json::from_slice(&line).ok(),
                _ => None,
            };
            let Some(FromRelay::Open { id }) = id else {
                closed.store(true, Ordering::SeqCst);
                return;
            };
            s.spawn(move || {
                if bridge(p, id, closed).is_none() {
                    let _ = send(control, &json!({"failed": id}));
                }
            });
        }
    });
}

fn bridge(p: &dyn Place, id: u64, closed: &AtomicBool) -> Option<()> {
    let peer = db_pair::load(p.home()).filter(|x| x.role == Role::Standby)?.peer;
    let mux = p.mux(&peer)?;
    let cmd = p.relay(&["attach", &id.to_string()]).ok()?;
    let (here, there) = UnixStream::pair().ok()?;
    std::thread::scope(|s| {
        s.spawn(|| mux.open(there, Target::Dest(Dest::Db), None));
        // 斷線後換了新的連線：舊的不會再有資料
        let gone = || closed.load(Ordering::SeqCst) || !p.mux(&peer).is_some_and(|m| Arc::ptr_eq(&m, &mux));
        forward::relay_stream(here, cmd, gone).ok().map(|_| ())
    })
}

// ---------------------------------------------------------------- 兩台一起

/// 兩台最近一次的狀況
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Seen {
    pub at_ms: i64,
    /// 配對的那台現在有沒有連上
    pub linked: bool,
    /// 斷線時各自寫過，等使用者選
    pub choose: bool,
    pub here: Node,
    pub there: BTreeMap<String, Node>,
}

pub fn seen(home: &Home) -> Seen {
    home::read_state(home, SEEN).unwrap_or_default()
}

/// 請另一台做；沒有連上為 `None`
pub type Ask<'a> = &'a dyn Fn(&Call) -> Option<OpResult>;

#[derive(Default)]
pub struct Steer {
    stuck: Option<Instant>,
    recopied: Option<Instant>,
}

struct Both<'a> {
    p: &'a dyn Place,
    peer: &'a str,
    ask: Ask<'a>,
}

impl Both<'_> {
    fn call(&self, side: Side, call: Call) -> Result<Value> {
        match side {
            Side::Here => act(self.p, self.peer, call),
            Side::There => (self.ask)(&call)
                .ok_or_else(|| Error::new("the connection was lost"))?
                .map_err(Error::new),
        }
    }

    fn passwords(&self, side: Side, call: Call) -> Result<Passwords> {
        serde_json::from_value(self.call(side, call)?)
            .map_err(|_| Error::new("the other side did not answer like uran"))
    }

    fn node(&self, side: Side) -> Result<Node> {
        serde_json::from_value(self.call(side, Call::Status)?)
            .map_err(|_| Error::new("the other side did not answer like uran"))
    }

    /// 以 `side` 為準，另一台重新複製
    fn keep(&self, side: Side) -> Result<()> {
        let role = self.node(side)?.role;
        let pw = self.passwords(
            side,
            match role {
                Some(Role::Standby) => Call::Promote,
                _ => Call::Serve,
            },
        )?;
        self.call(side.other(), Call::Follow(pw)).map(drop)
    }

    /// 等備庫收完主庫的最後一筆才交換
    fn switch(&self, to: Side) -> Result<()> {
        let from = to.other();
        let last = self.call(from, Call::HandOver)?.as_u64().unwrap_or(u64::MAX);
        let handed = Instant::now();
        let caught_up = || {
            let until = Instant::now() + Duration::from_secs(30);
            while Instant::now() < until {
                // `last` 是最後一筆的開頭，收到的要超過它
                if self.node(to)?.received.is_some_and(|r| r > last) {
                    return Ok(());
                }
                std::thread::sleep(TICK);
            }
            Err(Error::new(
                "the standby did not receive everything; nothing was switched",
            ))
        };
        let in_time = |()| match handed.elapsed() > PROMOTE_WITHIN {
            true => Err(Error::new("the standby answered too slowly; nothing was switched")),
            false => Ok(()),
        };
        if let Err(e) = caught_up().and_then(in_time) {
            let _ = self.call(from, Call::Resume);
            return Err(e);
        }
        let pw = match self.passwords(to, Call::Promote) {
            Ok(pw) => pw,
            Err(e) => {
                // 沒有升成才能恢復；分不出來 (斷線) 時由那台自己恢復，之後比對
                if self.node(to).is_ok_and(|n| n.role == Some(Role::Standby) && n.recovery) {
                    let _ = self.call(from, Call::Resume);
                }
                return Err(e);
            }
        };
        self.call(from, Call::Rejoin(pw)).map(drop)
    }
}

/// manager 的一輪：做使用者要的，或讓兩台回到一主一備。`name`：另一台的名稱
pub fn steer(p: &dyn Place, name: &str, mem: &mut Steer, ask: Ask) {
    let home = p.home();
    let Some(pair) = db_pair::load(home) else { return };
    let both = Both {
        p,
        peer: &pair.peer,
        ask,
    };
    let here = status(p);
    let there = both.node(Side::There);
    let linked = there.is_ok();
    let mut choose = false;
    let mut done: Result<()> = Ok(());
    let mut finish = false;
    match (pair.want, &there) {
        (Some(Want::Stop), _) => {
            // 連不上時只停這台的；連上後再請它停 ([`look`])
            let _ = both.call(Side::There, Call::Leave);
            done = both.call(Side::Here, Call::Leave).map(drop);
        }
        (Some(Want::Keep(side)), Ok(_)) => {
            done = both.keep(side);
            finish = done.is_ok();
        }
        (Some(Want::Switch(side)), Ok(_)) => {
            done = both.switch(side);
            finish = true;
        }
        (Some(Want::Promote), _) | (Some(_), Err(_)) => {}
        (None, Err(_)) => mem.stuck = None,
        (None, Ok(there)) => match auto(&here, there, mem) {
            Next::Nothing => {}
            Next::Choose => choose = true,
            Next::Keep(side) => done = both.keep(side),
            Next::Problem(why) => done = Err(Error::new(why)),
        },
    }
    if let Err(e) = &done {
        dlog!("database: {}", sanitize::terminal_safe(&e.0));
    }
    let saved = db_pair::update(home, |x| {
        if let Some(x) = x {
            if finish && x.want == pair.want {
                x.want = None;
            }
            match &done {
                Err(e) => x.problem = Some(sanitize::terminal_safe(&e.0)),
                // 複製的問題由複製的工作清除
                Ok(()) if x.copying.is_none() && linked => x.problem = None,
                Ok(()) => {}
            }
        }
        Ok(())
    });
    if let Err(e) = saved {
        dlog!("database: {}", sanitize::terminal_safe(&e.0));
    }
    let mut all = seen(home).there;
    if let Ok(n) = there {
        all.insert(name.into(), n);
    }
    record(
        home,
        Seen {
            at_ms: time::now_ms(),
            linked,
            choose,
            here,
            there: all,
        },
    );
}

fn record(home: &Home, s: Seen) {
    if let Err(e) = home::write_state(home, SEEN, &s) {
        dlog!("database: {}", sanitize::terminal_safe(&e.0));
    }
}

#[derive(Debug, PartialEq)]
enum Next {
    Nothing,
    Choose,
    Keep(Side),
    Problem(&'static str),
}

/// 兩台都連得到、使用者沒有要做別的時
fn auto(here: &Node, there: &Node, mem: &mut Steer) -> Next {
    let (primary, standby, side) = match (here.role, there.role) {
        (Some(Role::Primary), Some(Role::Primary)) => {
            // 有一台沒在執行時看不出寫過沒有
            if !here.up || !there.up {
                return Next::Nothing;
            }
            return match db_pair::verdict(here, there) {
                Verdict::Ask => Next::Choose,
                Verdict::Keep(side) => Next::Keep(side),
            };
        }
        (Some(Role::Primary), Some(Role::Standby)) => (here, there, Side::Here),
        (Some(Role::Standby), Some(Role::Primary)) => (there, here, Side::There),
        (Some(Role::Standby), Some(Role::Standby)) => {
            return Next::Problem("neither database is the primary; choose one with uran db keep");
        }
        _ => return Next::Problem("the other computer no longer keeps a copy; run uran db standby again"),
    };
    if standby.copying || !primary.up || primary.streaming {
        mem.stuck = None;
        return Next::Nothing;
    }
    let since = *mem.stuck.get_or_insert_with(Instant::now);
    if !primary.lost && since.elapsed() < STUCK {
        return Next::Nothing;
    }
    if mem.recopied.is_some_and(|t| t.elapsed() < RECOPY_EVERY) {
        return Next::Problem("the standby stopped copying again; look at uran logs db on both computers");
    }
    mem.recopied = Some(Instant::now());
    mem.stuck = None;
    Next::Keep(side)
}

// ---------------------------------------------------------------- daemon

/// 這台自己的部分：轉接、複製、斷線時升級、交出主庫後沒有下文
pub fn upkeep(p: &dyn Place, over: &AtomicBool) {
    std::thread::scope(|s| {
        let mut relay: Option<std::thread::ScopedJoinHandle<()>> = None;
        let mut copying: Option<std::thread::ScopedJoinHandle<()>> = None;
        let mut retry = Instant::now();
        let mut removed = false;
        let mut checked = false;
        let mut building: Option<std::thread::ScopedJoinHandle<()>> = None;
        let mut build_at = Instant::now();
        while !over.load(Ordering::SeqCst) {
            let pair = db_pair::load(p.home()).filter(|_| p.enabled());
            let idle = |t: &Option<std::thread::ScopedJoinHandle<()>>| t.as_ref().is_none_or(|t| t.is_finished());
            match &pair {
                Some(x) if x.role == Role::Standby => {
                    removed = false;
                    if x.copying.is_none() {
                        retry = Instant::now();
                    }
                    if idle(&relay) {
                        relay = Some(s.spawn(|| relay_loop(p, over)));
                    }
                    if x.copying.is_some() && idle(&copying) && Instant::now() >= retry && p.mux(&x.peer).is_some() {
                        retry = Instant::now() + Duration::from_secs(30);
                        copying = Some(s.spawn(|| {
                            // 第一次要先建置轉接容器，幾分鐘。還沒好之前一定連不上主庫：不停掉這台的資料庫，也不算出錯
                            while !p.relay_built() {
                                if over.load(Ordering::SeqCst) || !copying_now(p) {
                                    return;
                                }
                                std::thread::sleep(Duration::from_secs(1));
                            }
                            let why = copy(p).err().map(|e| sanitize::terminal_safe(&e.0));
                            if let Some(why) = &why {
                                dlog!("database: {why}");
                            }
                            let _ = db_pair::update(p.home(), |x| {
                                if let Some(x) = x.as_mut().filter(|x| x.copying.is_some()) {
                                    x.problem = why;
                                }
                                Ok(())
                            });
                        }));
                    }
                }
                other => {
                    retry = Instant::now();
                    if !removed && idle(&relay) {
                        removed = p.relay_stop().is_ok();
                    }
                    // 主庫先備好轉接的 image，換主庫時不必等建置
                    if other.is_some() && idle(&building) && Instant::now() >= build_at {
                        build_at = Instant::now() + BUILD_LOOK_EVERY;
                        building = Some(s.spawn(|| {
                            if !p.relay_built()
                                && let Err(e) = p.relay_build()
                            {
                                dlog!("database: {}", sanitize::terminal_safe(&e.0));
                            }
                        }));
                    }
                    // 交出主庫的途中 daemon 停了：PostgreSQL 還停著
                    if other.is_some() && !checked && memory().handed.is_none() && !p.server_up() {
                        let _ = p.server(Server::Start);
                    }
                }
            }
            checked = true;
            if let Some(x) = &pair {
                if x.want == Some(Want::Promote) {
                    let done = match p.mux(&x.peer) {
                        Some(_) => Err(Error::new(
                            "the primary is connected; switch with uran db switch on the computer that added the other one",
                        )),
                        None => act(p, &x.peer, Call::Promote).map(drop),
                    };
                    let _ = db_pair::update(p.home(), |x| {
                        if let Some(x) = x {
                            x.want = None;
                            x.problem = done.err().map(|e| sanitize::terminal_safe(&e.0));
                        }
                        Ok(())
                    });
                }
                // 由另一台決定的那邊沒有 [`steer`]：斷線時停止這台的
                if x.want == Some(Want::Stop)
                    && !x.peer.starts_with("host:")
                    && let Err(e) = act(p, &x.peer, Call::Leave)
                {
                    dlog!("database: {}", sanitize::terminal_safe(&e.0));
                }
                if abandoned(memory().handed, Instant::now())
                    && let Err(e) = give_up(p)
                {
                    dlog!("database: {}", sanitize::terminal_safe(&e.0));
                }
            }
            WAKE.wait(TICK);
        }
    });
}

fn relay_loop(p: &dyn Place, over: &AtomicBool) {
    if let Err(e) = session(p, over) {
        let why = sanitize::terminal_safe(&e.0);
        dlog!("database: {why}");
        // 轉接容器起不來就複製不了
        if copying_now(p) && !p.relay_built() {
            let _ = db_pair::update(p.home(), |x| {
                if let Some(x) = x {
                    x.problem = Some(why);
                }
                Ok(())
            });
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn copying_now(p: &dyn Place) -> bool {
    db_pair::load(p.home()).is_some_and(|x| x.copying.is_some())
}

pub(super) fn serve(ctx: &Context) {
    let p = Real(ctx);
    let over = AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| upkeep(&p, &over));
        s.spawn(|| {
            let mut mem = Steer::default();
            let mut looked: Option<Instant> = None;
            loop {
                std::thread::sleep(STEER_EVERY);
                match db_pair::load(&ctx.home) {
                    Some(pair) => match pair.peer.strip_prefix("host:") {
                        Some(name) => steer(&p, name, &mut mem, &|c| super::host_link::ask_db(name, c)),
                        // 由另一台決定；這裡只留給畫面
                        None => record(
                            &ctx.home,
                            Seen {
                                at_ms: time::now_ms(),
                                linked: p.mux(&pair.peer).is_some(),
                                here: status(&p),
                                ..Seen::default()
                            },
                        ),
                    },
                    None if p.enabled() && looked.is_none_or(|t| t.elapsed() >= LOOK_EVERY) => {
                        looked = Some(Instant::now());
                        look(&p, &super::host_link::following());
                    }
                    None => {}
                }
            }
        });
    });
}

/// 沒有配對時：看哪些主機可以當備庫。對方還記得配對 (停止時連不上) 就請它停
fn look(p: &Real, hosts: &[String]) {
    if hosts.is_empty() {
        return;
    }
    let mut there = BTreeMap::new();
    for name in hosts {
        let ask = |c: &Call| super::host_link::ask_db(name, c)?.ok();
        let node = ask(&Call::Status).and_then(|v| serde_json::from_value::<Node>(v).ok());
        if let Some(n) = node {
            if n.role.is_some() && db_pair::load(p.home()).is_none() {
                let _ = ask(&Call::Leave);
            }
            there.insert(name.clone(), n);
        }
    }
    record(
        p.home(),
        Seen {
            at_ms: time::now_ms(),
            linked: false,
            choose: false,
            here: status(p),
            there,
        },
    );
}

/// 另一台 (設定跟著的電腦，呼叫端已確認) 要這台做的事
pub(super) fn receive(ctx: &Context, key: &str, args: Value) -> OpResult {
    let call: Call = serde_json::from_value(args).map_err(|_| "database: fields or types do not match".to_string())?;
    act(&Real(ctx), &format!("key:{key}"), call).map_err(|e| sanitize::terminal_safe(&e.0))
}

/// 移除主機 (`uran host remove`)：不再讓它連資料庫，停用複製的帳號並換掉給過它的密碼。
/// 配對不是和它時不做事。回傳還要使用者做的事
pub fn revoke(ctx: &Context, name: &str) -> Result<Option<String>> {
    let peer = format!("host:{name}");
    if db_pair::load(&ctx.home).is_none_or(|p| p.peer != peer) {
        return Ok(None);
    }
    revoke_at(&Real(ctx), &peer).map(Some)
}

/// 清除主機 `name` 之前 (`uran host remove --wipe`)：主庫在那裡時，清掉就沒有最新的資料
pub fn may_wipe(home: &Home, name: &str) -> Result<()> {
    let there = |p: &Pair| p.peer == format!("host:{name}") && p.role == Role::Standby;
    if db_pair::load(home).as_ref().is_some_and(there) {
        return Err(Error::new(format!(
            "{name} has the primary database; take it back first (uran db switch {})",
            super::db_choice::HERE
        )));
    }
    Ok(())
}

/// 清除這台 (`uran host remove --wipe`，容器都已移除)：刪掉配對的資料庫，內容與複製的密碼都在 volume 裡。
/// 沒有配對時不動資料庫
pub fn wipe(ctx: &Context) -> Result<()> {
    if db_pair::load(&ctx.home).is_none() {
        return Ok(());
    }
    process::output_bytes_or_reason(ctx.engine()?.cli().args(["volume", "rm", "-f", VOLUME]), SERVER_TIMEOUT)
        .map_err(|e| Error::new(format!("the database volume: {e}")))?;
    db_pair::update(&ctx.home, |x| {
        *x = None;
        Ok(())
    })?;
    home::remove_state(&ctx.home, SEEN)
}

pub fn revoke_at(p: &dyn Place, peer: &str) -> Result<String> {
    let left = act(p, peer, Call::Leave);
    // 收拾失敗 (例如資料庫停著) 也不能讓它再連
    db_pair::update(p.home(), |x| {
        *x = None;
        Ok(())
    })?;
    secrets::unset(p.home(), REPLICA_SECRET)?;
    left?;
    let before = secrets::get(p.home(), AGENT_SECRET)?;
    secrets::unset(p.home(), AGENT_SECRET)?;
    let new = secrets::get_or_generate(p.home(), AGENT_SECRET)?;
    if let Err(e) = setup(p, &format!("ALTER ROLE agent_db_user PASSWORD {};", quoted(&new)?)) {
        if let Some(b) = before {
            secrets::set(p.home(), AGENT_SECRET, &b)?;
        }
        return Err(e);
    }
    Ok("the database password is new; run uran start so that the agents use it".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 另一台還可能升級時不能恢復：兩台會都能寫
    #[test]
    fn the_old_primary_waits_longer_than_a_promotion_takes() {
        // `ready`：重試 90 秒，最後一次查詢 60 秒；`pg_promote` 60 秒
        assert!(HANDED_MAX > PROMOTE_WITHIN + Duration::from_secs(90) + SQL_TIMEOUT + Duration::from_secs(60));
        let t = Instant::now();
        assert!(!abandoned(None, t + HANDED_MAX * 2));
        assert!(!abandoned(Some(t), t + HANDED_MAX));
        assert!(abandoned(Some(t), t + HANDED_MAX + Duration::from_secs(1)));
        assert!(!abandoned(Some(t + HANDED_MAX), t), "handed over again meanwhile");
    }

    #[test]
    fn positions_are_numbers() {
        assert_eq!(lsn("0/3000028"), Some(0x3000028));
        assert_eq!(lsn("1A/B0"), Some(0x1A_0000_00B0));
        for bad in ["", "0", "x/1", "1/", "1/100000000", "1/2/3"] {
            assert_eq!(lsn(bad), None, "{bad}");
        }
    }

    #[test]
    fn agents_never_write_to_data_that_will_be_replaced() {
        let mut p = Pair::new("host:vm", Role::Standby);
        assert_eq!(mode(&p, true), Mode::Upstream);
        assert_eq!(mode(&p, false), Mode::Local);
        let mut c = Copying {
            since_ms: 0,
            closed: false,
            dumped: None,
            password_changed: false,
        };
        p.copying = Some(c.clone());
        assert_eq!((mode(&p, true), mode(&p, false)), (Mode::Off, Mode::Off));
        c.closed = true;
        p.copying = Some(c);
        assert_eq!((mode(&p, true), mode(&p, false)), (Mode::Upstream, Mode::Off));
    }

    #[test]
    fn passwords_cannot_leave_the_quotes() {
        assert_eq!(quoted("abc").unwrap(), "E'abc'");
        assert_eq!(quoted(r"a'b\").unwrap(), r"E'a\'b\\'");
        assert!(quoted("a b").is_err() && quoted("a\nb").is_err() && quoted("").is_err());
    }

    #[test]
    fn the_only_current_data_is_not_wiped() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("h")).unwrap();
        may_wipe(&home, "vm").unwrap();
        for (role, ok) in [(Role::Primary, true), (Role::Standby, false)] {
            db_pair::update(&home, |x| {
                *x = Some(Pair::new("host:vm", role));
                Ok(())
            })
            .unwrap();
            assert_eq!(may_wipe(&home, "vm").is_ok(), ok);
            assert!(may_wipe(&home, "vm2").is_ok());
        }
    }

    #[test]
    fn a_stuck_copy_is_redone_once() {
        let node = |role, streaming| Node {
            role: Some(role),
            up: true,
            streaming,
            ..Node::default()
        };
        let mut m = Steer::default();
        let (a, b) = (node(Role::Primary, false), node(Role::Standby, false));
        assert_eq!(auto(&a, &b, &mut m), Next::Nothing, "it may still be connecting");
        m.stuck = Instant::now().checked_sub(STUCK * 2);
        assert_eq!(auto(&a, &b, &mut m), Next::Keep(Side::Here));
        // 又停了：不一直重做
        m.stuck = Instant::now().checked_sub(STUCK * 2);
        assert!(matches!(auto(&a, &b, &mut m), Next::Problem(_)));
        // 保留的紀錄清掉了：不必等
        let lost = Node {
            lost: true,
            ..a.clone()
        };
        assert_eq!(auto(&b, &lost, &mut Steer::default()), Next::Keep(Side::There));
        assert_eq!(auto(&node(Role::Primary, true), &b, &mut m), Next::Nothing);
        assert!(m.stuck.is_none());
        // 沒在執行的看不出寫過沒有
        let down = Node { up: false, ..a.clone() };
        assert_eq!(auto(&a, &down, &mut Steer::default()), Next::Nothing);
        assert_eq!(auto(&a, &a, &mut Steer::default()), Next::Choose);
        assert!(matches!(auto(&b, &b, &mut Steer::default()), Next::Problem(_)));
        assert!(matches!(
            auto(&a, &Node::default(), &mut Steer::default()),
            Next::Problem(_)
        ));
    }
}

//! 以兩個真的 PostgreSQL 與真的 umbriel 測試一主一備 (`docs/hosts.md`「資料庫」)。
//!
//! 每台主機的 db 容器以一個 network namespace 代替；兩台 daemon 之間的 ssh 以 socket 代替。
//! 需要 root、`ip`、PostgreSQL 與 `URAN_TEST_UMBRIEL_BIN`；缺少時略過，`URAN_REQUIRE_PG_TESTS=1` (CI) 時失敗。

use std::io::BufReader;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use uran::commands::agent_dbs::{self, Exec};
use uran::commands::db_pair::{self, Call, Place, Server, Steer};
use uran::commands::forward;
use uran::commands::host_forward::{Mux, Reach, Target};
use uran::db_pair::{Role, Side, Want};
use uran::error::{Error, Result};
use uran::home::Home;
use uran::{process, secrets};

const LONG: Duration = Duration::from_secs(60);

fn pg_bin() -> Option<PathBuf> {
    let mut all: Vec<PathBuf> = std::fs::read_dir("/usr/lib/postgresql")
        .ok()?
        .flatten()
        .map(|e| e.path().join("bin"))
        .filter(|p| p.join("pg_basebackup").exists() && p.join("initdb").exists())
        .collect();
    all.sort();
    all.pop()
}

fn umbriel() -> Option<PathBuf> {
    let p = std::env::var_os("URAN_TEST_UMBRIEL_BIN").map(PathBuf::from)?;
    p.is_file().then(|| p.canonicalize().unwrap())
}

fn needs() -> Option<(PathBuf, PathBuf)> {
    let root = Command::new("id").arg("-u").output().is_ok_and(|o| o.stdout == b"0\n");
    let ip = Command::new("ip")
        .args(["netns", "list"])
        .output()
        .is_ok_and(|o| o.status.success());
    let found = pg_bin().zip(umbriel()).filter(|_| root && ip);
    if found.is_none() {
        assert_ne!(
            std::env::var("URAN_REQUIRE_PG_TESTS").as_deref(),
            Ok("1"),
            "root, ip, PostgreSQL and URAN_TEST_UMBRIEL_BIN are required"
        );
        eprintln!("skipped: needs root, ip, PostgreSQL and URAN_TEST_UMBRIEL_BIN");
    }
    found
}

/// 一台主機
struct Machine {
    name: String,
    netns: String,
    ip: String,
    dir: PathBuf,
    home: Home,
    pg: PathBuf,
    umbriel: PathBuf,
    peer: Mutex<Option<Arc<Mux>>>,
    /// 對方的代號
    peer_id: String,
    relay: Mutex<Option<Child>>,
    restarted: AtomicUsize,
    relay_of: AtomicUsize,
    new_password: AtomicUsize,
    built: AtomicBool,
}

impl Machine {
    fn new(root: &Path, name: &str, n: u8, peer_id: &str, bins: &(PathBuf, PathBuf)) -> Self {
        let netns = format!("uran-{}-{name}", std::process::id());
        let ip = format!("10.77.0.{n}");
        let dir = root.join(name);
        std::fs::create_dir_all(dir.join("vol")).unwrap();
        for d in [&dir, &dir.join("vol")] {
            std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o777)).unwrap();
        }
        let m = Self {
            home: Home::open_at(&dir.join("uran")).unwrap(),
            name: name.into(),
            netns,
            ip,
            dir,
            pg: bins.0.clone(),
            umbriel: bins.1.clone(),
            peer: Mutex::default(),
            peer_id: peer_id.into(),
            relay: Mutex::default(),
            restarted: AtomicUsize::new(1),
            relay_of: AtomicUsize::new(0),
            new_password: AtomicUsize::new(0),
            built: AtomicBool::new(false),
        };
        let ns = ["ip", "netns", "add", &m.netns];
        run(Command::new(ns[0]).args(&ns[1..]));
        run(Command::new("ip").args(["-n", &m.netns, "link", "set", "lo", "up"]));
        run(Command::new("ip").args(["-n", &m.netns, "addr", "add", &format!("{}/32", m.ip), "dev", "lo"]));
        // 同官方 image 的 entrypoint
        m.bash(
            "initdb -U postgres --auth-local=trust --auth-host=trust >/dev/null
             echo 'host all all all scram-sha-256' >> $PGDATA/pg_hba.conf
             echo \"listen_addresses = '*'\" >> $PGDATA/postgresql.conf",
        );
        m.server(Server::Start).unwrap();
        until("PostgreSQL", || {
            m.inside(&["pg_isready", "-q"]).status().is_ok_and(|s| s.success())
        });
        let init = Path::new(env!("CARGO_MANIFEST_DIR")).join("../runtime/db/init/10-agent.sh");
        let init = std::fs::read_to_string(init).unwrap();
        let password = secrets::get_or_generate(&m.home, "db-agent-password").unwrap();
        m.bash(&format!(
            "export POSTGRES_USER=postgres POSTGRES_DB=postgres AGENT_DB=agent_db AGENT_DB_USER=agent_db_user AGENT_DB_PASSWORD={password}\n{init}"
        ));
        m
    }

    /// 在這台的 network namespace，以 postgres 帳號執行 (db 容器內)
    fn inside(&self, args: &[&str]) -> Command {
        let mut c = Command::new("ip");
        c.args(["netns", "exec", &self.netns, "setpriv"])
            .args(["--reuid=postgres", "--regid=postgres", "--clear-groups", "env", "-i"])
            .arg(format!("PATH={}:/usr/bin:/bin", self.pg.display()))
            .arg(format!("PGDATA={}", self.dir.join("vol/pgdata").display()))
            .arg(format!("PGHOST={}", self.dir.join("vol").display()))
            .args(args)
            .current_dir("/");
        c
    }

    fn bash(&self, script: &str) {
        let script = format!("set -e\n{script}");
        run(&mut self.inside(&["bash", "-c", &script]));
    }

    /// agent 執行一段 SQL：連 `db:5432`，用這台的密碼
    fn agent(&self, sql: &str) -> std::result::Result<String, String> {
        let password = secrets::get(&self.home, "db-agent-password").unwrap().unwrap();
        self.login("agent_db_user", &password, "agent_db", sql)
    }

    fn login(&self, user: &str, password: &str, db: &str, sql: &str) -> std::result::Result<String, String> {
        let to = format!(
            "host={} port=5432 user={user} password={password} dbname={db} connect_timeout=5",
            self.ip
        );
        process::output_bytes_or_reason(
            &mut self.inside(&["psql", "-XAtq", "-v", "ON_ERROR_STOP=1", "-d", &to, "-c", sql]),
            Duration::from_secs(20),
        )
        .map(|o| String::from_utf8(o).unwrap().trim().to_string())
    }

    fn dumps(&self) -> PathBuf {
        self.dir.join("dumps")
    }

    /// 備份的內容：第 `n` 個 agent 建立的 database，`None` 為 `agent_db`
    fn dumped(&self, at: i64, n: Option<usize>) -> String {
        let name = n.map_or(format!("{at}.dump"), |n| format!("{at}-{n}.dump"));
        let file = std::fs::File::open(self.dumps().join(name)).unwrap();
        let o = self.inside(&["pg_restore", "-f", "-"]).stdin(file).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8(o.stdout).unwrap()
    }

    fn role(&self) -> Option<Role> {
        uran::db_pair::load(&self.home).map(|p| p.role)
    }

    /// 已是備庫，而且轉接已跟著重啟的 PostgreSQL 重啟：在那之前連線會再中斷一次
    fn standby(&self) -> bool {
        self.role() == Some(Role::Standby) && self.relay_fresh()
    }

    fn want(&self, w: Want) {
        uran::db_pair::update(&self.home, |x| {
            x.as_mut().unwrap().want = Some(w);
            Ok(())
        })
        .unwrap();
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        if std::thread::panicking() || std::env::var_os("URAN_TEST_PG_LOG").is_some() {
            let log = std::fs::read_to_string(self.dir.join("vol/log")).unwrap_or_default();
            eprintln!("--- {} ({:?})\n{log}", self.name, uran::db_pair::load(&self.home));
        }
        let _ = self.relay_stop();
        let _ = self.inside(&["pg_ctl", "stop", "-m", "immediate"]).output();
        let _ = Command::new("ip").args(["netns", "del", &self.netns]).status();
    }
}

fn run(c: &mut Command) {
    let o = c.output().unwrap();
    assert!(
        o.status.success(),
        "{c:?}\n{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
}

impl Place for Machine {
    fn home(&self) -> &Home {
        &self.home
    }

    fn enabled(&self) -> bool {
        true
    }

    fn exec(&self, args: &[&str]) -> Result<Command> {
        if !self.server_up() {
            return Err(Error::new("the container is not running"));
        }
        Ok(self.inside(args))
    }

    fn offline(&self, script: &str) -> Result<Command> {
        assert!(!self.server_up(), "PostgreSQL must be stopped");
        Ok(self.inside(&["bash", "-c", script]))
    }

    fn server(&self, to: Server) -> Result<()> {
        if to != Server::Start && self.server_up() {
            // 容器停止時同一個 network namespace 的轉接也接不到新的連線
            process::output_bytes_or_reason(&mut self.inside(&["pg_ctl", "stop", "-m", "fast", "-t", "60"]), LONG)
                .map_err(Error::new)?;
        }
        if to != Server::Stop && !self.server_up() {
            let opt = format!("-k {}", self.dir.join("vol").display());
            let log = self.dir.join("vol/log").display().to_string();
            process::output_bytes_or_reason(
                &mut self.inside(&["pg_ctl", "start", "-W", "-l", &log, "-o", &opt]),
                LONG,
            )
            .map_err(Error::new)?;
            self.restarted.fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    }

    fn server_up(&self) -> bool {
        self.inside(&["pg_ctl", "status"])
            .output()
            .is_ok_and(|o| o.status.success())
    }

    fn relay(&self, args: &[&str]) -> Result<Command> {
        let mut c = Command::new("ip");
        c.args(["netns", "exec", &self.netns])
            .arg(&self.umbriel)
            .args(args)
            .env("UMBRIEL_DIR", self.dir.join("relay"));
        Ok(c)
    }

    fn relay_fresh(&self) -> bool {
        let alive = self
            .relay
            .lock()
            .unwrap()
            .as_mut()
            .is_some_and(|c| c.try_wait().is_ok_and(|s| s.is_none()));
        alive && self.relay_of.load(Ordering::SeqCst) == self.restarted.load(Ordering::SeqCst)
    }

    fn relay_built(&self) -> bool {
        self.built.load(Ordering::SeqCst)
    }

    fn relay_build(&self) -> Result<()> {
        self.built.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn relay_start(&self) -> Result<()> {
        assert!(self.relay_built());
        self.relay_stop()?;
        let child = self.relay(&["relay"])?.stdin(Stdio::null()).spawn().unwrap();
        *self.relay.lock().unwrap() = Some(child);
        self.relay_of
            .store(self.restarted.load(Ordering::SeqCst), Ordering::SeqCst);
        let up = Instant::now();
        while !self.relay(&["health"])?.output().is_ok_and(|o| o.status.success()) {
            assert!(up.elapsed() < LONG, "the relay did not start");
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }

    fn relay_stop(&self) -> Result<()> {
        if let Some(mut c) = self.relay.lock().unwrap().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        Ok(())
    }

    fn mux(&self, peer: &str) -> Option<Arc<Mux>> {
        self.peer.lock().unwrap().clone().filter(|_| peer == self.peer_id)
    }

    fn dump(&self) -> Result<i64> {
        agent_dbs::dump(&|args| self.exec(args), &self.dumps())?.all()
    }

    fn password_changed(&self) {
        self.new_password.fetch_add(1, Ordering::SeqCst);
    }
}

/// 兩台之間的連線；放掉就是斷線
struct Wire(Vec<UnixStream>, Arc<Machine>, Arc<Machine>);

impl Wire {
    fn new(mac: &Arc<Machine>, vm: &Arc<Machine>) -> Wire {
        let (a, b) = UnixStream::pair().unwrap();
        let mut keep = Vec::new();
        for (m, s, first) in [(mac, a, true), (vm, b, false)] {
            keep.push(s.try_clone().unwrap());
            let mux = Mux::new(Box::new(s.try_clone().unwrap()), first);
            *m.peer.lock().unwrap() = Some(mux.clone());
            let m = m.clone();
            std::thread::spawn(move || {
                mux.read(BufReader::new(s), &|t| {
                    // 同 host_forward::accept_dest
                    if !matches!(t, Target::Dest(_)) || !uran::db_pair::serves(&m.home, &m.peer_id) {
                        return None;
                    }
                    let to = format!("/dev/tcp/{}/", m.ip);
                    let script = forward::db_peer_args()[5].replace("/dev/tcp/db/", &to);
                    assert!(script.contains(&to));
                    let cmd = m.inside(&["bash", "-c", &script]);
                    Some(Reach::Run(Box::new(move |sock| {
                        let _ = forward::relay_stream(sock, cmd, || false);
                    })))
                });
            });
        }
        Wire(keep, mac.clone(), vm.clone())
    }
}

impl Drop for Wire {
    fn drop(&mut self) {
        for m in [&self.1, &self.2] {
            *m.peer.lock().unwrap() = None;
        }
        for s in &self.0 {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }
}

fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let t = Instant::now();
    while !ok() {
        assert!(t.elapsed() < LONG * 2, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
    println!("{what}: {:.1}s", t.elapsed().as_secs_f64());
}

#[test]
fn one_primary_and_one_standby() {
    let Some(bins) = needs() else { return };
    let tmp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    let mac = Arc::new(Machine::new(tmp.path(), "mac", 1, "host:vm", &bins));
    let vm = Arc::new(Machine::new(tmp.path(), "vm", 2, "key:mac", &bins));
    let over = AtomicBool::new(false);
    std::thread::scope(|s| {
        struct Stop<'a>(&'a AtomicBool);
        impl Drop for Stop<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        // 測試失敗 (panic) 時也讓背景的 thread 結束
        let _stop = Stop(&over);
        for m in [&mac, &vm] {
            let over = &over;
            s.spawn(move || db_pair::upkeep(&**m, over));
        }
        {
            let (mac, vm, over) = (&mac, &vm, &over);
            s.spawn(move || {
                let mut mem = Steer::default();
                while !over.load(Ordering::SeqCst) {
                    db_pair::steer(&**mac, "vm", &mut mem, &|c| {
                        // 經過真的序列化
                        let v = serde_json::to_value(c).unwrap();
                        mac.mux("host:vm")?;
                        let c: Call = serde_json::from_value(v).unwrap();
                        Some(db_pair::act(&**vm, "key:mac", c).map_err(|e| e.0))
                    });
                    std::thread::sleep(Duration::from_millis(300));
                }
            });
        }
        story(&mac, &vm);
    });
}

fn story(mac: &Arc<Machine>, vm: &Arc<Machine>) {
    let rows = |m: &Machine| m.agent("SELECT string_agg(v, ',' ORDER BY v) FROM t");
    let add = |m: &Machine, v: &str| m.agent(&format!("INSERT INTO t VALUES ('{v}')"));
    mac.agent("CREATE TABLE t (v text); INSERT INTO t VALUES ('a')")
        .unwrap();
    vm.agent("CREATE TABLE old (v text); INSERT INTO old VALUES ('vm only')")
        .unwrap();
    // Agent 建立的 database 一起備份、一起複製
    let there = |m: &Machine, db: &str| {
        let has = format!("SELECT count(*) FROM pg_database WHERE datname = '{db}'");
        m.agent(&has).as_deref() == Ok("1")
    };
    let permit = |m: &Machine, on| agent_dbs::permit(&|args| m.exec(args), on);
    assert_eq!(permit(vm, true).unwrap(), Some(true));
    vm.agent("CREATE DATABASE vm_own").unwrap();
    let small = db_pair::status(&**vm).size;
    let password = secrets::get(&vm.home, "db-agent-password").unwrap().unwrap();
    vm.login(
        "agent_db_user",
        &password,
        "vm_own",
        "CREATE TABLE o AS SELECT 'vm made this' || n FROM generate_series(1, 50000) n",
    )
    .unwrap();
    assert!(
        db_pair::status(&**vm).size > small + 1_000_000,
        "all databases are counted"
    );
    let before = secrets::get(&vm.home, "db-agent-password").unwrap();
    let wire = Wire::new(mac, vm);

    // uran db standby vm
    uran::db_pair::update(&mac.home, |x| {
        *x = Some(uran::db_pair::Pair::new("host:vm", Role::Primary));
        Ok(())
    })
    .unwrap();
    mac.want(Want::Keep(Side::Here));
    until("the copy", || vm.new_password.load(Ordering::SeqCst) == 1);
    assert_ne!(secrets::get(&vm.home, "db-agent-password").unwrap(), before);
    until("vm to reach the primary", || {
        vm.standby() && rows(vm).as_deref() == Ok("a")
    });
    // 換掉的內容有備份
    let at = uran::db_pair::load(&vm.home).unwrap().dumped.unwrap();
    assert!(vm.dumped(at, None).contains("vm only"));
    assert!(vm.dumped(at, Some(0)).contains("vm made this"));
    assert!(!there(vm, "vm_own"), "the whole server was replaced");

    // vm 的寫入到主庫，新的表兩台都看得到
    add(vm, "b").unwrap();
    assert_eq!(rows(mac).as_deref(), Ok("a,b"));
    vm.agent("CREATE TABLE more (n serial PRIMARY KEY); INSERT INTO more DEFAULT VALUES")
        .unwrap();
    assert_eq!(mac.agent("SELECT count(*) FROM more").as_deref(), Ok("1"));
    until("streaming", || db_pair::status(&**mac).streaming);

    // 以主庫那台的設定為準：在備庫那台不改，也不出錯
    assert_eq!((permit(vm, false).unwrap(), permit(vm, true).unwrap()), (None, None));
    assert!(vm.agent("CREATE DATABASE shared").is_err());
    assert_eq!(permit(mac, true).unwrap(), Some(true));
    vm.agent("CREATE DATABASE shared").unwrap();
    assert!(there(mac, "shared"));

    // 繞過：另一台與它的 agent 拿不到 superuser、複製的帳號不能讀資料、沒有密碼進不來
    let replica = secrets::get(&vm.home, "db-replica-password").unwrap().unwrap();
    for (user, password, db) in [
        ("postgres", "", "postgres"),
        ("postgres", replica.as_str(), "agent_db"),
        ("uran_replica", replica.as_str(), "agent_db"),
        ("uran_replica", replica.as_str(), "postgres"),
        ("agent_db_user", "", "agent_db"),
        ("agent_db_user", "wrong", "agent_db"),
    ] {
        for m in [vm, mac] {
            let e = m.login(user, password, db, "SELECT 1").unwrap_err();
            assert!(
                e.contains("fe_sendauth") || e.contains("authentication") || e.contains("reject"),
                "{user} {db}: {e}"
            );
        }
    }
    let flags = "SELECT rolsuper, rolcreatedb, rolcreaterole, rolbypassrls, rolreplication FROM pg_roles WHERE rolname = 'uran_replica'";
    assert_eq!(mac.agent(flags).as_deref(), Ok("f|f|f|f|t"));

    // 斷線：mac 照常，vm 只能讀自己的
    drop(wire);
    until("vm to read its own copy", || rows(vm).as_deref() == Ok("a,b"));
    assert!(there(vm, "shared"));
    let e = add(vm, "x").unwrap_err();
    assert!(e.contains("read-only"), "{e}");
    // 這台的備庫也一樣要密碼
    assert!(vm.login("postgres", "", "postgres", "SELECT 1").is_err());
    assert!(vm.login("agent_db_user", "", "agent_db", "SELECT 1").is_err());
    add(mac, "c").unwrap();

    // 連上：自動補上
    let wire = Wire::new(mac, vm);
    until("vm to reach the primary again", || add(vm, "d").is_ok());
    until("vm to catch up", || {
        db_pair::status(&**mac).lag.is_some_and(|l| l == 0) && rows(mac).as_deref() == Ok("a,b,c,d")
    });
    // 連著時不能升級
    vm.want(Want::Promote);
    until("the refusal", || uran::db_pair::load(&vm.home).unwrap().want.is_none());
    assert_eq!(vm.role(), Some(Role::Standby));

    // 只有 vm 寫過：連上後自動以它為準，mac 變成備庫
    drop(wire);
    vm.want(Want::Promote);
    until("vm to become the primary", || add(vm, "e").is_ok());
    let wire = Wire::new(mac, vm);
    until("mac to follow", || {
        mac.standby() && rows(mac).as_deref() == Ok("a,b,c,d,e") && db_pair::status(&**vm).streaming
    });
    add(mac, "f").unwrap();
    assert_eq!(rows(vm).as_deref(), Ok("a,b,c,d,e,f"));

    // 主庫還沒備好轉接的 image：不換，照常讀寫
    until("the relay of the primary", || vm.relay_built());
    vm.built.store(false, Ordering::SeqCst);
    let refused = db_pair::act(&**vm, "key:mac", Call::HandOver).unwrap_err();
    assert!(refused.0.contains("still being built"), "{refused:?}");
    assert_eq!(rows(vm).as_deref(), Ok("a,b,c,d,e,f"));
    vm.built.store(true, Ordering::SeqCst);

    // uran db switch：換回來，不遺失
    mac.want(Want::Switch(Side::Here));
    until("the switch", || {
        mac.role() == Some(Role::Primary) && vm.standby() && add(vm, "g").is_ok()
    });
    assert_eq!(rows(mac).as_deref(), Ok("a,b,c,d,e,f,g"));
    until("vm to catch up after the switch", || {
        db_pair::status(&**mac).lag == Some(0)
    });

    // 升級過的主庫之後斷線，另一台升級，只有它寫過：仍分得出來，不用問
    until("the old promotion to be forgotten", || {
        uran::db_pair::load(&mac.home).unwrap().fork.is_none()
    });
    drop(wire);
    vm.want(Want::Promote);
    until("vm to become the primary again", || add(vm, "h").is_ok());
    let wire = Wire::new(mac, vm);
    until("mac to follow again", || {
        mac.standby() && rows(mac).as_deref() == Ok("a,b,c,d,e,f,g,h") && db_pair::status(&**vm).streaming
    });
    until("the relay of the primary", || vm.relay_built());
    mac.want(Want::Switch(Side::Here));
    until("the second switch", || {
        mac.role() == Some(Role::Primary) && vm.standby() && add(vm, "i").is_ok()
    });
    until("vm to catch up after the second switch", || {
        db_pair::status(&**mac).lag == Some(0)
    });

    // 兩邊都寫過：等使用者選，兩邊各用各的
    // 升級的途中就有人在寫：mac 只寫一筆也要算寫過，不能直接換掉它的
    mac.agent("CREATE TABLE busy (n int)").unwrap();
    until("vm to have the new table", || db_pair::status(&**mac).lag == Some(0));
    drop(wire);
    std::thread::scope(|s| {
        for _ in 0..3 {
            s.spawn(|| {
                while vm.role() == Some(Role::Standby) {
                    let _ = vm.agent("INSERT INTO busy VALUES (1)");
                }
            });
        }
        vm.want(Want::Promote);
        until("vm to become the primary", || add(vm, "vm").is_ok());
    });
    add(mac, "mac").unwrap();
    let wire = Wire::new(mac, vm);
    until("the question", || db_pair::seen(&mac.home).choose);
    let s = db_pair::seen(&mac.home);
    assert!(
        s.here.last_write_ms.is_some() && s.there["vm"].last_write_ms.is_some(),
        "{s:?}"
    );
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(rows(mac).as_deref(), Ok("a,b,c,d,e,f,g,h,i,mac"));
    assert_eq!(rows(vm).as_deref(), Ok("a,b,c,d,e,f,g,h,i,vm"));

    // uran db keep vm：mac 的先備份再換掉
    mac.want(Want::Keep(Side::There));
    until("mac to follow vm", || {
        mac.standby()
            && uran::db_pair::load(&mac.home).unwrap().copying.is_none()
            && rows(mac).as_deref() == Ok("a,b,c,d,e,f,g,h,i,vm")
    });
    let at = uran::db_pair::load(&mac.home).unwrap().dumped.unwrap();
    assert!(
        mac.dumped(at, None).contains("\nmac\n"),
        "the writes that were not kept are in the backup"
    );
    assert!(!db_pair::seen(&mac.home).choose);
    until("streaming", || db_pair::status(&**vm).streaming);

    // 移除主機：mac 留下內容、可以寫、換密碼；vm 之前拿到的都不能再用
    let old = secrets::get(&mac.home, "db-agent-password").unwrap().unwrap();
    db_pair::revoke_at(&**mac, "host:vm").unwrap();
    assert_eq!(mac.role(), None);
    until("mac on its own", || add(mac, "own").is_ok());
    assert_ne!(secrets::get(&mac.home, "db-agent-password").unwrap().unwrap(), old);
    assert!(mac.login("agent_db_user", &old, "agent_db", "SELECT 1").is_err());
    assert!(secrets::get(&mac.home, "db-replica-password").unwrap().is_none());
    assert_eq!(rows(vm).as_deref(), Ok("a,b,c,d,e,f,g,h,i,vm"));
    drop(wire);
    println!("{} and {} are done", mac.name, vm.name);
}

#[test]
fn agents_have_their_own_databases() {
    let Some(bins) = needs() else { return };
    let tmp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    let m = Machine::new(tmp.path(), "own", 3, "", &bins);
    own_databases(&|args| m.exec(args), &m.dumps());
}

/// 設定開啟、關閉、備份與還原，以及 agent 能用的繞過方法。`exec`：在 PostgreSQL 的容器內執行
fn own_databases(exec: Exec, dir: &Path) {
    let psql = |user: &str, db: &str, sql: &str| {
        let db = format!("dbname='{}'", db.replace('\\', "\\\\").replace('\'', "\\'"));
        process::output_bytes_or_reason(
            &mut exec(&[
                "psql",
                "-XAtq",
                "-v",
                "ON_ERROR_STOP=1",
                "-U",
                user,
                "-d",
                &db,
                "-c",
                sql,
            ])
            .unwrap(),
            LONG,
        )
        .map(|o| String::from_utf8_lossy(&o).trim().to_string())
    };
    let agent = |db: &str, sql: &str| psql("agent_db_user", db, sql);
    let admin = |sql: &str| psql("postgres", "postgres", sql).unwrap();
    let refused = |db: &str, sql: &str| {
        let e = agent(db, sql).expect_err(sql);
        assert!(
            [
                "permission denied",
                "must be owner",
                "must be able to SET ROLE",
                "does not have CONNECT"
            ]
            .iter()
            .any(|w| e.contains(w)),
            "{sql}: {e}"
        );
    };
    let names = || {
        admin(
            "SELECT string_agg(datname, ',' ORDER BY datname COLLATE \"C\") FROM pg_database WHERE datdba = 'agent_db_user'::regrole",
        )
    };
    let xid = || admin("SELECT pg_snapshot_xmax(pg_current_snapshot())");

    // 預設關閉；已經正確時不寫入
    refused("agent_db", "CREATE DATABASE a");
    let at = xid();
    assert_eq!(agent_dbs::permit(exec, false).unwrap(), Some(false));
    assert_eq!(xid(), at, "nothing is written");
    agent("agent_db", "CREATE TABLE keep AS SELECT 'kept' AS v").unwrap();

    // 開啟：能建立、刪除自己的；agent_db、其他 database 與帳號都動不了
    assert_eq!(agent_dbs::permit(exec, true).unwrap(), Some(true));
    let at = xid();
    assert_eq!(agent_dbs::permit(exec, true).unwrap(), Some(false));
    assert_eq!(xid(), at, "nothing is written");
    agent("agent_db", "CREATE DATABASE a").unwrap();
    for sql in [
        "DROP DATABASE agent_db WITH (FORCE)",
        "ALTER DATABASE agent_db RENAME TO gone",
        "ALTER DATABASE agent_db CONNECTION LIMIT 0",
        "ALTER DATABASE agent_db OWNER TO agent_db_user",
        "ALTER DATABASE agent_db IS_TEMPLATE true",
        "DROP DATABASE postgres",
        "DROP DATABASE template1",
        "CREATE DATABASE b TEMPLATE postgres",
        "CREATE DATABASE b OWNER postgres",
        "CREATE ROLE r",
        "CREATE ROLE r SUPERUSER",
        "ALTER ROLE agent_db_user SUPERUSER",
        "ALTER ROLE agent_db_user CREATEROLE",
        "ALTER ROLE agent_db_user REPLICATION",
        "ALTER ROLE agent_db_user BYPASSRLS",
        "ALTER ROLE postgres PASSWORD 'x'",
        "SET ROLE postgres",
        "COPY (SELECT 1) TO PROGRAM 'id'",
        "SELECT pg_read_file('/etc/passwd')",
    ] {
        refused("a", sql);
    }
    refused("postgres", "SELECT 1");
    refused("template1", "SELECT 1");
    // agent_db 照常使用
    agent(
        "agent_db",
        "CREATE SCHEMA main; CREATE TABLE main.t (n int); CREATE TABLE public.p (n int); DROP TABLE public.p; ALTER TABLE keep ADD n int",
    )
    .unwrap();

    // 名稱與屬性都由 agent 決定：連線字串、引號、換行、選項、不是 UTF-8、不接受連線、鎖住、標成 template
    let odd = [
        "host=evil.example dbname=agent_db",
        "it's \"quoted\" \\ $(id)",
        "../../etc/x\n.dump",
        "--file=x",
        "\u{1b}[31mred",
    ];
    for name in odd {
        let q = name.replace('"', "\"\"");
        agent("a", &format!("CREATE DATABASE \"{q}\"")).unwrap();
        agent(name, "CREATE TABLE mine AS SELECT current_database() AS v").unwrap();
    }
    agent("a", "CREATE TABLE t AS SELECT 1 AS n").unwrap();
    agent(
        "a",
        "CREATE DATABASE latin ENCODING 'LATIN1' LC_COLLATE 'C' LC_CTYPE 'C' TEMPLATE template0",
    )
    .unwrap();
    agent("a", "ALTER DATABASE a IS_TEMPLATE true").unwrap();
    let good = agent_dbs::dump(exec, dir).unwrap();
    assert_eq!(good.problem(), None);
    assert_eq!(agent_dbs::describe(dir, good.ms).1.len(), odd.len() + 3);
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert!(
        files.iter().all(|f| f == "lock"
            || f == "restore.lock"
            || f.trim_end_matches(".dump")
                .trim_end_matches(".json")
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b'-')),
        "names of databases are not file names: {files:?}"
    );

    agent("a", "CREATE DATABASE closed").unwrap();
    agent("a", "ALTER DATABASE closed ALLOW_CONNECTIONS false").unwrap();
    agent(
        "a",
        "CREATE DATABASE ascii ENCODING 'SQL_ASCII' LC_COLLATE 'C' LC_CTYPE 'C' TEMPLATE template0",
    )
    .unwrap();
    agent("ascii", "SET client_encoding = SQL_ASCII; DO $$ BEGIN NULL; END $$").unwrap();
    let bytes = "printf 'CREATE DATABASE \"\\377x\"' | PGCLIENTENCODING=SQL_ASCII psql -Xq -v ON_ERROR_STOP=1 -U agent_db_user -d ascii";
    process::output_bytes_or_reason(&mut exec(&["bash", "-c", bytes]).unwrap(), LONG).unwrap();
    let d = agent_dbs::dump(exec, dir).unwrap();
    let why = d.problem().unwrap();
    assert_eq!(d.skipped.len(), 2, "{why}");
    assert!(
        why.contains("closed (it does not accept connections)") && why.contains("not UTF-8"),
        "{why}"
    );
    // 要換掉整份資料時，少一個都不行
    let e = d.all().unwrap_err().0;
    assert!(e.contains("nothing was replaced") && e.contains("closed"), "{e}");
    // 還原也不換掉沒備份到的
    agent("a", "DROP DATABASE latin").unwrap();
    agent("a", "ALTER DATABASE closed RENAME TO latin").unwrap();
    let e = agent_dbs::restore(exec, dir, good.ms, Some("latin"), dir)
        .unwrap_err()
        .0;
    assert!(e.contains("nothing was replaced") && e.contains("latin"), "{e}");
    agent("a", "DROP DATABASE latin").unwrap();

    // 還原全部：改掉、刪掉的都回來，之後才建立的不動
    agent("agent_db", "DROP TABLE keep").unwrap();
    agent("a", "DROP TABLE t").unwrap();
    agent("a", "CREATE DATABASE later").unwrap();
    for name in odd {
        agent("a", &format!("DROP DATABASE \"{}\"", name.replace('"', "\"\""))).unwrap();
    }
    let r = agent_dbs::restore(exec, dir, good.ms, None, dir).unwrap();
    assert_eq!(r.names.len(), odd.len() + 3);
    assert_eq!(agent("agent_db", "SELECT v FROM keep").as_deref(), Ok("kept"));
    assert_eq!(agent("a", "SELECT n FROM t").as_deref(), Ok("1"));
    for name in odd {
        assert_eq!(agent(name, "SELECT v FROM mine").as_deref(), Ok(name));
    }
    assert_eq!(
        admin("SELECT pg_encoding_to_char(encoding) || datcollate FROM pg_database WHERE datname = 'latin'"),
        "LATIN1C"
    );
    assert!(names().contains("later"));
    assert_eq!(
        admin("SELECT count(*) FROM pg_database WHERE datname LIKE 'uran_restore%'"),
        "0"
    );
    refused("a", "DROP DATABASE agent_db WITH (FORCE)");
    agent("agent_db", "CREATE TABLE public.again (n int); CREATE SCHEMA dev").unwrap();

    // 只還原一個；備份裡沒有的、名稱被別的帳號用掉的都拒絕
    agent("agent_db", "INSERT INTO keep VALUES ('new')").unwrap();
    agent("a", "DROP TABLE t").unwrap();
    let r = agent_dbs::restore(exec, dir, good.ms, Some("a"), dir).unwrap();
    assert_eq!(r.names, ["a"]);
    assert_eq!(agent("a", "SELECT n FROM t").as_deref(), Ok("1"));
    assert_eq!(agent("agent_db", "SELECT count(*) FROM keep").as_deref(), Ok("2"));
    for name in ["postgres", "later", "A", ""] {
        let e = agent_dbs::restore(exec, dir, good.ms, Some(name), dir).unwrap_err().0;
        assert!(e.contains("has no database"), "{name}: {e}");
    }
    let index = dir.join(format!("{}.json", good.ms));
    let text = std::fs::read_to_string(&index).unwrap();
    std::fs::write(&index, text.replace("\"name\":\"a\"", "\"name\":\"template1\"")).unwrap();
    let e = agent_dbs::restore(exec, dir, good.ms, Some("template1"), dir)
        .unwrap_err()
        .0;
    assert!(e.contains("damaged"), "{e}");
    admin("CREATE DATABASE theirs");
    std::fs::write(&index, text.replace("\"name\":\"a\"", "\"name\":\"theirs\"")).unwrap();
    let e = agent_dbs::restore(exec, dir, good.ms, Some("theirs"), dir)
        .unwrap_err()
        .0;
    assert!(e.contains("does not belong to the agents"), "{e}");
    std::fs::write(&index, &text).unwrap();

    // 壞掉的備份：什麼都沒換
    let last = agent_dbs::dump(exec, dir).unwrap().ms;
    std::fs::write(dir.join(format!("{last}-0.dump")), b"broken").unwrap();
    let e = agent_dbs::restore(exec, dir, last, None, dir).unwrap_err().0;
    assert!(e.contains("was not changed"), "{e}");
    assert_eq!(agent("agent_db", "SELECT count(*) FROM keep").as_deref(), Ok("2"));
    assert_eq!(
        admin("SELECT count(*) FROM pg_database WHERE datname LIKE 'uran_restore%'"),
        "0"
    );

    // 上次還原中斷時留下的不備份，下次還原時清掉；刪到一半的也是
    let good = agent_dbs::dump(exec, dir).unwrap();
    let left = "uran_restore_0123456789abcdef";
    agent("a", &format!("CREATE DATABASE {left}")).unwrap();
    agent("a", "CREATE DATABASE uran_replaced_0123456789abcdef").unwrap();
    admin(&format!(
        "UPDATE pg_database SET datconnlimit = -2 WHERE datname IN ('{left}', 'later')"
    ));
    let d = agent_dbs::dump(exec, dir).unwrap();
    let listed = agent_dbs::describe(dir, d.ms).1;
    assert!(
        listed.iter().all(|n| !n.starts_with("uran_re") && n != "later"),
        "{listed:?}"
    );
    agent_dbs::restore(exec, dir, good.ms, Some("a"), dir).unwrap();
    assert_eq!(
        admin("SELECT count(*) FROM pg_database WHERE datname LIKE 'uran_re%'"),
        "0"
    );
    agent("a", "DROP DATABASE later").unwrap();
    agent("a", "CREATE DATABASE later").unwrap();

    // 連著的 session 不擋還原；鎖住的資料表等一下再試，仍不行就略過
    agent("later", "CREATE TABLE held (n int)").unwrap();
    let busy = [
        ("a", "SELECT pg_sleep(60)"),
        ("later", "BEGIN; LOCK TABLE held; SELECT pg_sleep(15); COMMIT"),
    ];
    let mut busy = busy.map(|(db, sql)| {
        let args = ["psql", "-U", "agent_db_user", "-d", db, "-c", sql];
        let quiet = std::process::Stdio::null;
        let mut c = exec(&args).unwrap();
        c.stdin(quiet()).stdout(quiet()).stderr(quiet()).spawn().unwrap()
    });
    let sleeping = "SELECT count(*) FROM pg_stat_activity WHERE wait_event = 'PgSleep' AND datname IN ('a', 'later')";
    while admin(sleeping) != "2" {
        std::thread::sleep(Duration::from_millis(100));
    }
    let d = agent_dbs::dump(exec, dir).unwrap();
    assert!(
        !d.again && !d.problem().unwrap_or_default().contains("later"),
        "{:?}",
        d.problem()
    );
    agent_dbs::restore(exec, dir, good.ms, Some("a"), dir).unwrap();
    for c in &mut busy {
        c.wait().unwrap();
    }

    // 重做的一份比較完整才換掉原本的
    let (few, full) = (
        agent_dbs::dump(exec, dir).unwrap().ms,
        agent_dbs::dump(exec, dir).unwrap().ms,
    );
    agent("a", "CREATE DATABASE extra").unwrap();
    let more = agent_dbs::dump(exec, dir).unwrap().ms;
    assert_eq!(agent_dbs::better(dir, full, more).unwrap(), more);
    assert_eq!(agent_dbs::better(dir, more, few).unwrap(), more);
    let kept = agent_dbs::times(dir);
    assert!(kept.contains(&more) && !kept.contains(&few) && !kept.contains(&full));
    agent("a", "DROP DATABASE extra").unwrap();

    let good = agent_dbs::dump(exec, dir).unwrap();
    // 換不過去：原本的還在，也不留下暫存的
    let stuck = |args: &[&str]| {
        let bad = args.iter().any(|a| a.starts_with("ALTER DATABASE \"uran_restore_"));
        if bad { Err(Error::new("stuck")) } else { exec(args) }
    };
    agent("a", "CREATE TABLE since (n int)").unwrap();
    let e = agent_dbs::restore(&stuck, dir, good.ms, Some("a"), dir).unwrap_err().0;
    assert!(e.contains("a could not be replaced: stuck"), "{e}");
    agent("a", "DROP TABLE since").unwrap();
    assert_eq!(
        admin("SELECT count(*) FROM pg_database WHERE datname LIKE 'uran_re%'"),
        "0"
    );

    // agent_db 不見了：其他的照樣備份，也還原得回來
    admin("ALTER DATABASE agent_db RENAME TO aside");
    let d = agent_dbs::dump(exec, dir).unwrap();
    assert!(d.problem().unwrap().contains("agent_db (it does not exist)"));
    assert!(agent_dbs::times(dir).contains(&d.ms));
    assert!(!agent_dbs::describe(dir, d.ms).1.contains(&"agent_db".to_string()));
    let e = agent_dbs::restore(exec, dir, d.ms, Some("agent_db"), dir)
        .unwrap_err()
        .0;
    assert!(e.contains("has no database"), "{e}");
    agent_dbs::restore(exec, dir, good.ms, Some("agent_db"), dir).unwrap();
    assert_eq!(agent("agent_db", "SELECT v FROM keep").as_deref(), Ok("kept\nnew"));
    admin("DROP DATABASE agent_db");
    admin("ALTER DATABASE aside RENAME TO agent_db");

    // 只留最近幾份，舊的連同每個 database 的檔案一起刪除
    for _ in 0..agent_dbs::KEEP {
        agent_dbs::dump(exec, dir).unwrap();
    }
    let kept = agent_dbs::times(dir);
    assert_eq!(kept.len(), agent_dbs::KEEP);
    for f in std::fs::read_dir(dir).unwrap() {
        let f = f.unwrap().file_name().into_string().unwrap();
        assert!(
            f == "lock" || f == "restore.lock" || kept.iter().any(|k| f.starts_with(&k.to_string())),
            "{f}"
        );
    }

    // 關閉：不能再建立；已建立的照常使用，也刪得掉
    let before = names();
    assert_eq!(agent_dbs::permit(exec, false).unwrap(), Some(true));
    assert_eq!(names(), before);
    refused("a", "CREATE DATABASE z");
    refused("a", "ALTER DATABASE later RENAME TO z");
    refused("a", "DROP DATABASE agent_db WITH (FORCE)");
    agent("later", "CREATE TABLE t (n int)").unwrap();
    agent("a", "DROP DATABASE later").unwrap();
}

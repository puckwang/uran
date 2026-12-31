//! 連到遠端的 uran：真的 `ssh`、`sshd` 與 `uran host serve`，兩邊的 daemon 端在同一個程序 (不使用容器)。
//! 中間隔著一個 proxy，讓測試在指定的時候斷線。
//!
//! 沒有 `sshd` 時略過；`URAN_REQUIRE_HOST_TESTS=1` (CI) 時改為失敗。

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;
use uran::commands::Context;
use uran::commands::encrypt::Ask;
use uran::commands::host_forward::{self, Dest, Target};
use uran::commands::host_link::{Link, Status};
use uran::commands::hosts as access;
use uran::commands::web::Masker;
use uran::config::Config;
use uran::home::Home;
use uran::hosts::{Host, authorized_line};
use uran::tasks::Store;
use uran::{secrets, vault};
use uran_web_proto::wire::{Op, Request};

fn sshd() -> Option<PathBuf> {
    let found = ["/usr/sbin/sshd", "/usr/local/sbin/sshd", "/sbin/sshd"]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file());
    if found.is_none() {
        assert_ne!(
            std::env::var("URAN_REQUIRE_HOST_TESTS").as_deref(),
            Ok("1"),
            "sshd is not installed"
        );
        eprintln!("skipping: sshd is not installed");
    }
    found
}

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn op(name: &str, args: serde_json::Value) -> Op {
    let line = json!({"id": 1, "op": name, "actor": "uran", "args": args}).to_string();
    Request::parse(line.as_bytes()).unwrap().op
}

fn add(title: &str) -> Op {
    op("tasks.add", json!({"title": title, "body": ""}))
}

/// ssh 與 sshd 之間：可以扣住其中一個方向的資料，也可以切斷所有連線
#[derive(Default)]
struct Proxy {
    port: u16,
    hold_up: AtomicBool,
    hold_down: AtomicBool,
    refuse: AtomicBool,
    open: Mutex<Vec<TcpStream>>,
}

impl Proxy {
    fn start(target: u16) -> Arc<Self> {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let p = Arc::new(Self {
            port: l.local_addr().unwrap().port(),
            ..Default::default()
        });
        let me = p.clone();
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                if me.refuse.load(Ordering::SeqCst) {
                    continue;
                }
                let s = TcpStream::connect(("127.0.0.1", target)).unwrap();
                me.open
                    .lock()
                    .unwrap()
                    .extend([c.try_clone().unwrap(), s.try_clone().unwrap()]);
                let (c2, s2) = (c.try_clone().unwrap(), s.try_clone().unwrap());
                let (up, down) = (me.clone(), me.clone());
                std::thread::spawn(move || pump(c, s, || up.hold_up.load(Ordering::SeqCst)));
                std::thread::spawn(move || pump(s2, c2, || down.hold_down.load(Ordering::SeqCst)));
            }
        });
        p
    }

    /// 切斷現有的連線；扣住的資料丟掉
    fn cut(&self) {
        for s in self.open.lock().unwrap().drain(..) {
            let _ = s.shutdown(Shutdown::Both);
        }
        self.hold_up.store(false, Ordering::SeqCst);
        self.hold_down.store(false, Ordering::SeqCst);
    }
}

fn pump(mut from: TcpStream, mut to: TcpStream, held: impl Fn() -> bool) {
    let mut buf = [0u8; 65536];
    while let Ok(n) = from.read(&mut buf) {
        if n == 0 {
            break;
        }
        while held() {
            std::thread::sleep(Duration::from_millis(5));
        }
        if to.write_all(&buf[..n]).is_err() {
            break;
        }
    }
    let _ = to.shutdown(Shutdown::Both);
}

struct Sshd {
    child: Child,
    port: u16,
    host_key: String,
}

impl Drop for Sshd {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start_sshd(bin: &Path, dir: &Path, authorized: &str) -> Sshd {
    let host_key = uran::ssh::generate("sshd").unwrap();
    let write = |name: &str, text: &str| {
        let p = dir.join(name);
        uran::home::write_atomic(&p, text.as_bytes()).unwrap();
        p
    };
    let key = write("host_key", &uran::ssh::private_key_file(&host_key));
    let keys = write("authorized_keys", &format!("{authorized}\n"));
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let conf = write(
        "sshd_config",
        &format!(
            "ListenAddress 127.0.0.1\nPort {port}\nHostKey {}\nAuthorizedKeysFile {}\nStrictModes no\nUsePAM no\n\
             PasswordAuthentication no\nPermitRootLogin yes\nPidFile none\n",
            key.display(),
            keys.display()
        ),
    );
    // 以 root 執行時 sshd 需要它的 privsep 目錄
    let _ = std::fs::create_dir_all("/run/sshd");
    let child = Command::new(bin)
        .args(["-D", "-e", "-f"])
        .arg(conf)
        .stdin(Stdio::null())
        .stderr(std::fs::File::create(dir.join("sshd.log")).unwrap())
        .spawn()
        .unwrap();
    let up = || TcpStream::connect(("127.0.0.1", port)).is_ok();
    wait_for("sshd", up);
    Sshd {
        child,
        port,
        host_key: uran::ssh::public_key(&host_key).unwrap(),
    }
}

struct World {
    _tmp: tempfile::TempDir,
    remote: Home,
    local: Home,
    proxy: Arc<Proxy>,
    sshd: Sshd,
    user: String,
    key: String,
    dir: PathBuf,
}

impl World {
    fn new() -> Option<Self> {
        let bin = sshd()?;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let remote = Home::open_at(&dir.join("remote")).unwrap();
        let local = Home::open_at(&dir.join("local")).unwrap();
        let mut cfg = Config::default();
        cfg.host_access.enabled = true;
        cfg.save(&remote).unwrap();
        let key = uran::ssh::generate("host-vm").unwrap();
        let public = uran::ssh::public_key(&key).unwrap();
        let root = remote.root.to_str().unwrap();
        let line = authorized_line(env!("CARGO_BIN_EXE_uran"), Some(root), &public).unwrap();
        let sshd = start_sshd(&bin, &dir, &line);
        let user = Command::new("id").arg("-un").output().unwrap().stdout;
        // 程序結束時才停 (`serve` 不返回)
        // 不用自動偵測：CI 的 runner 有真的 podman，會蓋過測試的假 docker
        cfg.engine = uran::config::EnginePref::Docker;
        let ctx = Context::with(remote.clone(), cfg);
        std::thread::spawn(move || access::serve(&ctx, &Masker::new(&[])));
        wait_for("the remote socket", || remote.path("state/host.sock").exists());
        Some(Self {
            proxy: Proxy::start(sshd.port),
            user: String::from_utf8(user).unwrap().trim().into(),
            _tmp: tmp,
            remote,
            local,
            sshd,
            key,
            dir,
        })
    }

    fn link_with(&self, host_key: &str) -> Arc<Link> {
        let host = Host {
            memory: Default::default(),
            directs: Vec::new(),
            servers: Vec::new(),
            destination: format!("{}@127.0.0.1:{}", self.user, self.proxy.port),
            host_key: host_key.into(),
            egress: None,
        };
        host.check("vm").unwrap();
        let link = Arc::new(Link::new("vm", host, self.key.clone()));
        let (l, home) = (link.clone(), self.local.clone());
        std::thread::spawn(move || l.run(&home));
        link
    }

    fn connected(&self) -> Arc<Link> {
        let link = self.link_with(&self.sshd.host_key);
        self.wait_connected(&link);
        link
    }

    fn wait_connected(&self, link: &Link) {
        let start = Instant::now();
        while !matches!(link.status(), Status::Connected { .. }) {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "{:?}\n{}",
                link.status(),
                std::fs::read_to_string(self.dir.join("sshd.log")).unwrap_or_default()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn titles(&self) -> Vec<String> {
        let s = Store::open(&self.remote).unwrap();
        s.recent(true, 100, None, None)
            .unwrap()
            .into_iter()
            .map(|t| t.title)
            .collect()
    }
}

#[test]
fn a_remote_uran_is_used_over_ssh() {
    let Some(w) = World::new() else { return };
    let link = w.connected();
    link.call(&add("remote task")).unwrap();
    assert_eq!(w.titles(), ["remote task"]);
    assert!(!w.local.path("state/tasks.db").exists(), "nothing is written here");
    let list = link
        .call(&op("tasks.list", json!({"all": true, "q": "", "agent": ""})))
        .unwrap();
    assert!(list.to_string().contains("remote task"), "{list}");
    let allow = op(
        "network.allow",
        json!({"domain": "example.com", "include_subdomains": false}),
    );
    assert!(link.call(&allow).unwrap_err().contains("do it there"));
    // 同時的請求不互相等待，也不會拿錯結果
    std::thread::scope(|s| {
        for n in 0..12 {
            let link = &link;
            s.spawn(move || {
                for _ in 0..10 {
                    if n % 2 == 0 {
                        assert!(link.call(&op("version", json!({}))).unwrap().get("uran").is_some());
                    } else {
                        assert!(link.call(&op("network.list", json!({}))).unwrap().is_array());
                    }
                }
            });
        }
    });

    // 這把 key 不能做別的：開 shell、執行指令、轉發
    let key = w.dir.join("key");
    uran::home::write_atomic(&key, uran::ssh::private_key_file(&w.key).as_bytes()).unwrap();
    let ssh = |args: &[&str], cmd: &[&str]| {
        let out = Command::new("ssh")
            .args([
                "-F",
                "/dev/null",
                "-T",
                "-o",
                "StrictHostKeyChecking=no",
                "-o",
                "UserKnownHostsFile=/dev/null",
            ])
            .args([
                "-o",
                "BatchMode=yes",
                "-o",
                "IdentitiesOnly=yes",
                "-o",
                "IdentityAgent=none",
                "-i",
            ])
            .arg(&key)
            .args(["-p", &w.sshd.port.to_string(), "-l", &w.user])
            .args(args)
            .arg("127.0.0.1")
            .args(cmd)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    for cmd in [&["id"][..], &[], &["ops; id"], &["ops", "id"], &["OPS"], &["ops\nid"]] {
        let (ok, out, err) = ssh(&[], cmd);
        assert!(
            !ok && out.is_empty() && err.contains("cannot open a shell"),
            "{cmd:?}: {out} {err}"
        );
    }
    let target = format!("127.0.0.1:{}", w.sshd.port);
    let (ok, out, _) = ssh(&["-W", &target], &[]);
    assert!(!ok && out.is_empty(), "forwarding must be refused: {out}");
    link.stop();
}

/// 送出後、收到結果前斷線：重連後以同一個編號查到結果，只執行一次
#[test]
fn a_write_survives_a_lost_connection() {
    let Some(w) = World::new() else { return };
    let link = w.connected();
    // 已執行，回覆沒有送回來
    std::thread::scope(|s| {
        w.proxy.hold_down.store(true, Ordering::SeqCst);
        let call = s.spawn(|| link.call(&add("answered late")));
        wait_for("the task there", || !w.titles().is_empty());
        w.proxy.cut();
        call.join().unwrap().unwrap();
    });
    assert_eq!(w.titles(), ["answered late"]);
    // 請求根本沒送到
    w.wait_connected(&link);
    std::thread::scope(|s| {
        w.proxy.hold_up.store(true, Ordering::SeqCst);
        let call = s.spawn(|| link.call(&add("never arrived")));
        std::thread::sleep(Duration::from_millis(300));
        w.proxy.cut();
        call.join().unwrap().unwrap();
    });
    let mut titles = w.titles();
    titles.sort();
    assert_eq!(titles, ["answered late", "never arrived"]);

    // 讀取不等重連；連不上時寫入也立刻失敗，而且沒有執行
    w.wait_connected(&link);
    w.proxy.refuse.store(true, Ordering::SeqCst);
    w.proxy.cut();
    wait_for("the link to notice", || {
        !matches!(link.status(), Status::Connected { .. })
    });
    let started = Instant::now();
    assert!(link.call(&op("version", json!({}))).is_err());
    assert!(link.call(&add("not connected")).is_err());
    assert!(started.elapsed() < Duration::from_secs(1));
    w.proxy.refuse.store(false, Ordering::SeqCst);
    w.wait_connected(&link);
    assert_eq!(w.titles().len(), 2);
    link.stop();
}

/// host key 不同就不連；在遠端關掉後立刻斷線
#[test]
fn the_host_key_is_pinned_and_access_can_be_turned_off() {
    let Some(w) = World::new() else { return };
    let other = uran::ssh::public_key(&uran::ssh::generate("other").unwrap()).unwrap();
    let wrong = w.link_with(&other);
    wait_for(
        "the refusal",
        || matches!(wrong.status(), Status::Failed { why } if why.contains("Host key verification failed")),
    );
    wrong.stop();

    let link = w.connected();
    // 連上後馬上量延遲；斷線時換成斷線與下次重試的時間
    wait_for("the latency", || link.view(0).latency_ms.is_some());
    let on = link.view(2);
    assert_eq!((on.state.as_str(), on.retry_ms, on.unsent), ("connected", None, 2));
    Config::default().save(&w.remote).unwrap();
    wait_for(
        "the disconnection",
        || matches!(link.status(), Status::Failed { why } if why.contains("does not accept connections")),
    );
    wait_for("the next try", || {
        let off = link.view(0);
        off.latency_ms.is_none() && off.since_ms >= on.since_ms && off.retry_ms.is_some_and(|t| t >= off.since_ms)
    });
    assert!(!w.remote.path("state/host.sock").exists());
    link.stop();
    // 停止後不留下私鑰檔
    wait_for("the key file to go", || {
        std::fs::read_dir(w.local.path("state/hosts")).map_or(true, |mut d| d.next().is_none())
    });
}

/// 設定跟著這台：允許後不必重新加入，斷線時的變更在連上後套用；收回後不再跟著
#[test]
fn settings_follow_only_while_allowed() {
    let Some(w) = World::new() else { return };
    let days = || Config::load(&w.remote).unwrap().agent.image_max_age_days;
    let set_here = |days: u32| {
        let mut cfg = Config::load(&w.local).unwrap();
        cfg.agent.image_max_age_days = days;
        cfg.save(&w.local).unwrap();
    };
    let link = w.connected();
    let host = Host {
        memory: Default::default(),
        directs: Vec::new(),
        servers: Vec::new(),
        destination: format!("{}@127.0.0.1:{}", w.user, w.proxy.port),
        host_key: w.sshd.host_key.clone(),
        egress: None,
    };
    let mut cfg = Config::load(&w.local).unwrap();
    cfg.hosts.insert("vm".into(), host);
    cfg.save(&w.local).unwrap();
    let (l, home) = (link.clone(), w.local.clone());
    let follower = std::thread::spawn(move || l.run_follow(&home));
    set_here(41);
    assert_eq!(link.follows(), Some(false));
    std::thread::sleep(Duration::from_secs(3));
    assert_ne!(days(), 41);

    let from = uran::ssh::host_key_fingerprint(&uran::ssh::public_key(&w.key).unwrap()).unwrap();
    let mut cfg = Config::load(&w.remote).unwrap();
    cfg.host_access.follows = Some(from);
    cfg.save(&w.remote).unwrap();
    wait_for("the first settings", || days() == 41);
    let direct = op(
        "config.set",
        json!({"changes": [{"key": "agent.image_max_age_days", "value": 9}]}),
    );
    assert!(link.call(&direct).unwrap_err().contains("follow"));
    // 秘密寫進那一台；這一台不留
    let token = "glpat-3kQ9xV7mT2wR5nB8";
    let key = op("secrets.set", json!({"name": "gitlab-bot-token", "value": token}));
    let reply = link.call(&key).unwrap();
    assert!(!reply.to_string().contains(token));
    assert_eq!(
        uran::secrets::get(&w.remote, "gitlab-bot-token").unwrap().as_deref(),
        Some(token)
    );
    assert!(!uran::secrets::is_set(&w.local, "gitlab-bot-token").unwrap());
    // 這台已存的值：不用重填就能送過去；沒有設定的說明原因
    let app = uran_web_proto::settings::SecretName::AnthropicApiKey;
    let why = link.copy_secret(&w.local, app).unwrap_err();
    assert!(why.contains("anthropic-api-key is not set on this computer"), "{why}");
    let kept = "sk-ant-api03-7Hq2Zk9Lw4Xc8Vb1";
    uran::secrets::set(&w.local, app.as_str(), kept).unwrap();
    link.copy_secret(&w.local, app).unwrap();
    assert_eq!(
        uran::secrets::get(&w.remote, app.as_str()).unwrap().as_deref(),
        Some(kept)
    );

    w.proxy.refuse.store(true, Ordering::SeqCst);
    w.proxy.cut();
    set_here(42);
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(days(), 41);
    // 斷線時不送，也不留到連上後才送
    uran::secrets::set(&w.local, app.as_str(), "sk-ant-api03-later").unwrap();
    assert!(link.copy_secret(&w.local, app).is_err());
    w.proxy.refuse.store(false, Ordering::SeqCst);
    wait_for("the settings after reconnecting", || days() == 42);

    let mut cfg = Config::load(&w.remote).unwrap();
    cfg.host_access.follows = None;
    cfg.save(&w.remote).unwrap();
    wait_for("the withdrawal", || link.follows() == Some(false));
    let key = op("secrets.set", json!({"name": "gitlab-bot-token", "value": "other"}));
    assert!(link.call(&key).unwrap_err().contains("secrets or keys"));
    // 不再跟著的主機：這台就不送出
    let why = link.copy_secret(&w.local, app).unwrap_err();
    assert!(why.contains("follow this computer"), "{why}");
    assert_eq!(
        uran::secrets::get(&w.remote, app.as_str()).unwrap().as_deref(),
        Some(kept)
    );
    set_here(43);
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(days(), 42);
    link.stop();
    follower.join().unwrap();
}

/// 那一台的轉送在這台電腦可以連：假的 `docker` 把 `exec` 的 stdin 原樣送回。
/// PATH 在程序開始前就要設好，所以由這個測試再執行自己一次
#[test]
fn forwards_there_are_reachable_here() {
    const CHILD: &str = "URAN_TEST_FORWARDS_CHILD";
    if std::env::var_os(CHILD).is_some() {
        return forwards_with_a_fake_engine();
    }
    if sshd().is_none() {
        return;
    }
    let bin = tempfile::tempdir().unwrap();
    let docker = bin.path().join("docker");
    let script = "#!/bin/sh\ncase \"$1 $2\" in\n\"compose version\") echo 'Docker Compose version v2.30.0' ;;\n\
                  exec*) exec cat ;;\n\
                  compose*) case \" $* \" in *\" exec -T db /bin/bash -c \"*) exec cat ;; esac ;;\nesac\n";
    std::fs::write(&docker, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.path().display(), std::env::var("PATH").unwrap());
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "forwards_there_are_reachable_here", "--nocapture"])
        .env(CHILD, "1")
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn forwards_with_a_fake_engine() {
    let w = World::new().unwrap();
    let link = w.connected();
    let (l, home) = (link.clone(), w.local.clone());
    std::thread::spawn(move || l.run_ports(&home, &|_, _| None));

    let mut cfg = Config::load(&w.remote).unwrap();
    cfg.engine = uran::config::EnginePref::Docker;
    let port = free_port();
    cfg.environments.insert(
        "web".into(),
        uran::agents::EnvironmentConfig {
            slot: 1,
            forwards: vec![port.into()],
            ..Default::default()
        },
    );
    cfg.save(&w.remote).unwrap();
    let there = Context::with(w.remote.clone(), cfg.clone());
    uran::commands::reconcile_forwards(&there);

    let list = || link.with_local_ports(link.call(&op("forward.list", json!({}))).unwrap());
    let local = || list()[0]["local_port"].as_u64().map(|p| p as u16);
    wait_for("the port here", || local().is_some());
    let first = local().unwrap();
    // 兩台是同一台電腦：那一台已經用了同一個 port，這裡用下一個
    assert_ne!(first, port, "{}", list());

    let echo = |p: u16, data: &[u8]| -> std::io::Result<Vec<u8>> {
        let mut s = TcpStream::connect(("127.0.0.1", p))?;
        s.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut half = s.try_clone()?;
        let data = data.to_vec();
        let up = std::thread::spawn(move || {
            half.write_all(&data)?;
            half.shutdown(Shutdown::Write)
        });
        let mut back = Vec::new();
        s.read_to_end(&mut back)?;
        let _ = up.join();
        Ok(back)
    };
    wait_for("the tunnel", || echo(first, b"hi").is_ok_and(|b| b == b"hi"));
    // 超過流量視窗的大小，多條同時
    let big: Vec<u8> = (0..3_000_000u32).map(|n| (n % 251) as u8).collect();
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| assert!(echo(first, &big).unwrap() == big));
        }
    });

    // 換成指定的 port；這台電腦的 uran 自己要用的不行
    let mine = free_port();
    let web = Config::default().web.port;
    assert!(
        link.choose_port(&w.local, port, Some(web))
            .unwrap_err()
            .contains("used by the uran")
    );
    link.choose_port(&w.local, port, Some(mine)).unwrap();
    wait_for("the chosen port", || local() == Some(mine));
    wait_for("the old port to close", || {
        TcpStream::connect(("127.0.0.1", first)).is_err()
    });

    // 斷線時關閉，重連後開同一個
    let mut held = TcpStream::connect(("127.0.0.1", mine)).unwrap();
    held.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    held.write_all(b"ws").unwrap();
    let mut two = [0u8; 2];
    held.read_exact(&mut two).unwrap();
    w.proxy.cut();
    assert!(matches!(held.read(&mut two), Ok(0) | Err(_)), "the connection must end");
    w.wait_connected(&link);
    wait_for("the port to come back", || {
        echo(mine, b"again").is_ok_and(|b| b == b"again")
    });

    // 資料庫：那一台是主庫、備庫是這台時才接，不必有轉送
    let pair = |peer: &str, role: &str| {
        uran::home::write_atomic(
            &w.remote.path("state/db-pair.toml"),
            format!("peer = {peer:?}\nrole = {role:?}\n").as_bytes(),
        )
        .unwrap();
    };
    let me = format!(
        "key:{}",
        uran::ssh::host_key_fingerprint(&uran::ssh::public_key(&w.key).unwrap()).unwrap()
    );
    let db = || {
        let (mut ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        ours.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mux = host_forward::mux("host:vm").unwrap();
        std::thread::spawn(move || mux.open(theirs, Target::Dest(Dest::Db), None));
        let _ = ours
            .write_all(b"select 1")
            .and_then(|()| ours.shutdown(Shutdown::Write));
        let mut back = Vec::new();
        let _ = ours.read_to_end(&mut back);
        back
    };
    assert!(db().is_empty(), "no pair");
    for (peer, role) in [
        ("host:vm", "primary"),
        ("key:SHA256:other", "primary"),
        (&me, "standby"),
    ] {
        pair(peer, role);
        assert!(db().is_empty(), "{peer} {role}");
    }
    pair(&me, "primary");
    assert_eq!(db(), b"select 1");

    // 在那一台停止後，這裡的也關閉
    cfg.environments.get_mut("web").unwrap().forwards.clear();
    cfg.save(&w.remote).unwrap();
    uran::commands::reconcile_forwards(&there);
    wait_for("the port here to close", || {
        TcpStream::connect(("127.0.0.1", mine)).is_err()
    });
    link.stop();
}

/// 設定跟著這台的主機：備份經 ssh 存到這台；收回後不再給
#[test]
fn the_backup_of_a_following_host_is_kept_here() {
    use uran::backup::{Backups, Cache};
    let Some(w) = World::new() else { return };
    let id = Store::open(&w.remote)
        .unwrap()
        .notice_add("uran", "k", "remote text", None)
        .unwrap();
    assert!(id > 0);
    let snapshot = || {
        let b = Backups::local(&w.remote);
        let _lock = b.lock().unwrap();
        b.create(&w.remote, None, &mut Cache::default(), true).unwrap().unwrap()
    };
    let made = snapshot();
    let kept = Backups::host(&w.local, "vm");
    let from = uran::ssh::host_key_fingerprint(&uran::ssh::public_key(&w.key).unwrap()).unwrap();
    let follow = |on: bool| {
        let mut cfg = Config::load(&w.remote).unwrap();
        cfg.host_access.follows = on.then(|| from.clone());
        cfg.save(&w.remote).unwrap();
    };
    let link = w.connected();
    let (l, home) = (link.clone(), w.local.clone());
    let runs = std::thread::spawn(move || l.run_backup(&home));
    std::thread::sleep(Duration::from_secs(3));
    assert!(kept.list().is_empty(), "it does not follow this computer");
    follow(true);
    wait_for("the backup", || kept.list() == [made.created_ms]);
    assert_eq!(kept.load(made.created_ms).unwrap(), made);
    follow(false);
    let e = link
        .side(&w.local, "backup", |p| uran::commands::backup::pull(p, &kept))
        .unwrap_err();
    assert!(e.0.contains("do not follow"), "{}", e.0);
    link.stop();
    runs.join().unwrap();
}

/// Thread 的通知經過真的連線：回條遺失、重連後重送，主對話只收到一次
#[test]
fn a_note_from_a_remote_thread_arrives_once() {
    const CHAT: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let Some(w) = World::new() else { return };
    let link = w.connected();
    let mut cfg = Config::default();
    let host = Host {
        memory: Default::default(),
        directs: Vec::new(),
        servers: Vec::new(),
        destination: format!("{}@127.0.0.1:{}", w.user, w.proxy.port),
        host_key: w.sshd.host_key.clone(),
        egress: None,
    };
    cfg.hosts.insert("vm".into(), host);
    cfg.save(&w.local).unwrap();
    let here = Store::open(&w.local).unwrap();
    here.chat_create(CHAT, "main", "default", "web", None, "main").unwrap();
    let route = uran::tasks::host_mail::Route {
        peer: "host:vm".into(),
        via: String::new(),
    };
    here.host_direct_add(CHAT, &route).unwrap();

    let public = uran::ssh::public_key(&w.key).unwrap();
    let peer = format!("key:{}", uran::ssh::host_key_fingerprint(&public).unwrap());
    let there = Store::open(&w.remote).unwrap();
    let send = |n: u32| {
        let id = format!("7c9e6679-7425-40de-944b-e07fc1f90a{n:02}");
        let body =
            json!({"chat": CHAT, "text": format!("Thread {id} (dev) finished."), "shown": format!("thread:{id}:idle")});
        there.mail_put(&peer, "wake", &body.to_string()).unwrap();
    };
    let notes = || -> Vec<String> {
        let list = here.wakes_pending_shown(CHAT).unwrap();
        list.into_iter().map(|(_, _, shown)| shown.unwrap()).collect()
    };
    let (l, home) = (link.clone(), w.local.clone());
    let mail = std::thread::spawn(move || l.run_mail(&home));
    send(1);
    wait_for("the first note", || notes().len() == 1);

    // 那台送出第二則，但回覆沒有送到就斷線；重連後再送一次，之後的照順序
    w.proxy.hold_down.store(true, Ordering::SeqCst);
    send(2);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(notes().len(), 1);
    w.proxy.cut();
    w.wait_connected(&link);
    send(3);
    wait_for("the other notes", || notes().len() >= 3);
    // 再等幾次交換：不會重複，兩邊的信箱都清空
    wait_for("the receipts", || there.mail_bag(&peer).unwrap().items.is_empty());
    std::thread::sleep(Duration::from_millis(1500));
    let expected = [1, 2, 3].map(|n| format!("thread:vm:7c9e6679-7425-40de-944b-e07fc1f90a{n:02}:idle"));
    assert_eq!(notes(), expected);
    link.stop();
    mail.join().unwrap();
}

/// 遠端加密後重開機：manager 連上時自動解鎖；撤銷後秘密都清掉，也連不上
#[test]
fn a_restarted_remote_is_unlocked_and_can_be_wiped() {
    // macOS 的金鑰在鑰匙圈，不能經 SSH 開啟
    if cfg!(target_os = "macos") {
        return;
    }
    let Some(w) = World::new() else { return };
    secrets::set(&w.remote, "gitlab-bot-token", "glpat-abcdefgh").unwrap();
    let host = Host {
        directs: Vec::new(),
        servers: Vec::new(),
        destination: format!("{}@127.0.0.1:{}", w.user, w.proxy.port),
        host_key: w.sshd.host_key.clone(),
        memory: Default::default(),
        egress: None,
    };
    let link = Link::new("vm", host, w.key.clone());
    let code = vault::Code::generate().unwrap().show();
    let enable = Ask::Enable { code: code.clone() };
    // 還沒跟著這台：不能加密
    let why = link.vault(&w.local, &enable).unwrap_err().0;
    assert!(why.contains("do not follow"), "{why}");
    let public = uran::ssh::public_key(&w.key).unwrap();
    let mut cfg = Config::load(&w.remote).unwrap();
    cfg.host_access.follows = Some(uran::ssh::host_key_fingerprint(&public).unwrap());
    cfg.save(&w.remote).unwrap();
    link.vault(&w.local, &enable).unwrap();
    let file = w.remote.path("secrets/gitlab-bot-token");
    assert!(vault::is_sealed(&std::fs::read(&file).unwrap()));
    assert!(!vault::locked(&w.remote));

    // 重開機：記憶體清空、daemon 還沒啟動
    vault::forget_until_unlocked(&w.remote);
    std::fs::remove_file(w.remote.path("state/host.sock")).unwrap();
    assert!(vault::locked(&w.remote));
    let link = w.link_with(&w.sshd.host_key);
    wait_for(
        "the reason",
        || matches!(link.status(), Status::Failed { why } if why.contains(vault::LOCKED)),
    );
    assert!(vault::locked(&w.remote), "nothing to unlock it with");
    // 連線由 daemon 持有，存進去之後下一次重連就解鎖
    secrets::set(&w.local, "vault-vm", &code).unwrap();
    wait_for("the unlock", || !vault::locked(&w.remote));
    assert_eq!(
        secrets::get(&w.remote, "gitlab-bot-token").unwrap().unwrap(),
        "glpat-abcdefgh"
    );

    // 沒有容器引擎時容器移除不了：照實列出，其餘仍清掉
    let a = link.vault(&w.local, &Ask::Wipe {}).unwrap();
    assert_eq!(a.wiped, ["gitlab-bot-token"]);
    assert!(!file.exists() && !vault::on(&w.remote));
    assert!(link.vault(&w.local, &Ask::Wipe {}).is_err());
    link.stop();
}

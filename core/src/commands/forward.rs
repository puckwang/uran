//! `uran forward <容器 port> [主機 port]`：把 agent 容器內的服務 (例如 dev server) 轉送到主機的
//! `127.0.0.1`，讓使用者用瀏覽器測試。
//!
//! 不改容器的網路設定 (agents 仍是 internal、容器沒有發佈任何 port)：uran 在主機監聽 loopback，
//! 每個連線以 `exec -i uran-agent /usr/local/bin/node -e <管道>` 接到容器內的 `127.0.0.1:<port>`。
//! 只有使用者在主機上執行時才開，結束 (Ctrl-C) 即關閉。WebUI 的轉送 (暫時、永久) 與 agent 的
//! `request_forward` (經使用者核准) 由 core daemon 執行 (`web_agents.rs` 的 `spawn_forward`，共用這裡的管道)。
//!
//! 風險 (放寬)：頁面由 agent 產生、在主機的瀏覽器執行，不受 egress 白名單與稽核限制 (JavaScript 可把資料
//! 送出去或帶進來)，也可對主機上其他 localhost 服務發請求。獨立的瀏覽器 profile 只隔離 cookie 與儲存。

use std::io::{BufRead, Read, Write};
use std::net::{Shutdown, TcpListener};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use super::host_gate::{Gate, Hosts};
use super::sock::Sock;
use super::{Context, agent};
use crate::error::{Error, Result};
use crate::{home, process};

/// 同時轉送的連線數上限 (瀏覽器一般開 6 條左右)
pub const MAX_CONNECTIONS: usize = 64;
/// image 內 root 擁有的 node (絕對路徑：不經 agent 可寫的 PATH，例如 `~/.npm-global/bin`)
const NODE: &str = "/usr/local/bin/node";
/// stdin/stdout ↔ 容器內 127.0.0.1:<port>，連不上時改連 `[::1]:<port>` (只聽 IPv6 loopback 的服務，
/// 例如 Node 17 以上的 Vite)；都連不上時印出第一個的錯誤代碼 (容器沒有 IPv6 時第二個是別的錯誤) 並結束。只連容器自己的 loopback
const PIPE: &str = "const n=require('net'),p=Number(process.argv[1]);\
const go=(h,c)=>{const s=n.connect(p,h[0]);let up=false;\
s.on('connect',()=>{up=true;process.stdin.pipe(s).pipe(process.stdout)});\
s.on('error',e=>{c=c||e.code;if(!up&&h.length>1)return go(h.slice(1),c);process.stderr.write(String(c||'error')+'\\n');process.exit(1)});\
s.on('close',()=>{if(up)process.exit(0)})};\
go(['127.0.0.1','::1']);\
process.stdout.on('error',()=>process.exit(0));";

/// db 容器內的管道：bash 的 `/dev/tcp` 接到 127.0.0.1:5432 (postgres image 沒有 node、nc；固定的指令)
const DB_PIPE: &str = "exec 3<>/dev/tcp/127.0.0.1/5432 || exit 1; /bin/cat <&3 & /bin/cat >&3; wait";

/// 接給另一台 ([`super::db_pair`])：連 db 在內部網路的位址，不是 127.0.0.1。
/// 官方 image 預設讓 127.0.0.1 免密碼，連到這裡一律要密碼。
/// 任一端結束就關掉：斷線後 PostgreSQL 還以為備庫連著時，停止前會等它 60 秒。
/// 最後的 `wait` 不可省：容器的 PID 1 是 PostgreSQL，沒收掉的 `cat` 會變成它的子程序，
/// 被 signal 結束時 PostgreSQL 當成自己的程序當掉，中斷所有連線並重新啟動
const DB_PEER_PIPE: &str = "exec 3<>/dev/tcp/db/5432 4<&0 || exit 1; /bin/cat <&3 & a=$!; /bin/cat <&4 >&3 & b=$!; wait -n; kill $a $b 2>/dev/null; wait; exit 0";

/// 另一台的一條連線執行的 compose 參數 (固定的程式)
pub fn db_peer_args() -> [&'static str; 6] {
    ["exec", "-T", "db", "/bin/bash", "-c", DB_PEER_PIPE]
}

/// `uran db forward` 每個連線執行的 compose 參數 (服務名稱之後只有固定的程式)。
pub fn db_exec_args() -> [&'static str; 6] {
    ["exec", "-T", "db", "/bin/bash", "-c", DB_PIPE]
}

/// 這台目前的資料庫：當備庫時走轉接容器 (連著時接到主庫)，否則直接連
pub fn db_args(home: &crate::home::Home) -> [&'static str; 6] {
    match crate::db_pair::load(home) {
        Some(p) if p.role == crate::db_pair::Role::Standby => db_peer_args(),
        _ => db_exec_args(),
    }
}

/// 每個連線在 Environment 的容器內執行的指令 (容器名稱之後只有固定的程式與 port 數字)
pub fn exec_args_in(container: &str, container_port: u16) -> Vec<String> {
    ["exec", "-i", container, NODE, "-e", PIPE]
        .iter()
        .map(|s| s.to_string())
        .chain([container_port.to_string()])
        .collect()
}

/// 執行中的 `uran forward` 的紀錄 (`state/forwards/<pid>`，內容為 Environment)：daemon 的閒置停止據此不停它的容器。
/// Ctrl-C 直接結束程序、不會刪除，所以由 [`running`] 清除程序已不在的
const RECORDS: &str = "forwards";

/// `https`：以 HTTPS 開啟的容器 port 與名稱，寫在後兩行，由 daemon 執行 ([`super::https_forward`])
pub(super) fn record(state: &Path, env: &str, https: Option<(u16, &str)>) -> Result<()> {
    let dir = home::create_dirs_nofollow(state, Path::new(RECORDS))?;
    let text = match https {
        Some((port, name)) => format!("{env}\n{port}\n{name}"),
        None => env.to_string(),
    };
    home::write_atomic(&dir.join(std::process::id().to_string()), text.as_bytes())
}

pub(super) fn records_dir(state: &Path) -> std::path::PathBuf {
    state.join(RECORDS)
}

/// 一個 `uran forward <port> --https <name>`
#[derive(Debug, PartialEq, Eq)]
pub(super) struct HttpsRecord {
    pub pid: u32,
    pub environment: String,
    pub port: u16,
    pub name: String,
}

/// HTTPS 轉送的紀錄 (含程序可能已不在的)
pub(super) fn https_records(state: &Path) -> Vec<HttpsRecord> {
    let Ok(entries) = std::fs::read_dir(records_dir(state)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| {
            let text = std::fs::read_to_string(e.path()).ok()?;
            let mut lines = text.lines();
            Some(HttpsRecord {
                pid: e.file_name().to_str()?.parse().ok()?,
                environment: lines.next()?.to_string(),
                port: lines.next()?.parse().ok()?,
                name: lines.next()?.to_string(),
            })
        })
        .collect()
}

/// 有沒有轉送到 `env` 的容器、執行中的 `uran forward` (舊版的紀錄沒有內容：default)
pub(super) fn running(state: &Path, env: &str) -> bool {
    let dir = state.join(RECORDS);
    // 先清除程序已不在的紀錄
    if agent::live_records(&dir) == 0 {
        return false;
    }
    std::fs::read_dir(&dir).is_ok_and(|entries| {
        entries
            .flatten()
            // 正在寫的暫存檔不算
            .filter(|e| e.file_name().to_str().is_some_and(|n| n.parse::<u32>().is_ok()))
            .filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .any(|x| match x.lines().next() {
                Some(first) => first == env,
                None => env == crate::agents::DEFAULT_ENV,
            })
    })
}

/// Environment 的容器要在執行中
pub(super) fn require_running(ctx: &Context, env: &str) -> Result<()> {
    let engine = ctx.engine()?;
    let container = crate::agents::container(env);
    let running = process::output(engine.cli().args(["inspect", "-f", "{{.State.Running}}", &container]))
        .map(|s| s.trim() == "true")
        .unwrap_or(false);
    if !running {
        return Err(Error::new(if env == crate::agents::DEFAULT_ENV {
            "the agent container is not running; run `uran start` first".to_string()
        } else {
            format!(
                "the agent container of {env} is not running; open a session of one of its agents first (uran agent <name>)"
            )
        }));
    }
    Ok(())
}

pub(super) const WARNING: &str = "WARNING: the page is written by the agent and runs in your browser, \
     outside the egress allowlist and audit: its JavaScript can send data out (or fetch data in) and reach other \
     services on this Mac. Open only pages you expect, in a separate browser profile, and stop the forward when done";

pub fn run(ctx: &Context, env: &str, container_port: u16, host_port: Option<u16>) -> Result<ExitCode> {
    if crate::agents::environment(&ctx.cfg.environments, env).is_none() {
        return Err(Error::new(format!(
            "no environment {}",
            crate::sanitize::terminal_safe(env)
        )));
    }
    let host_port = host_port.unwrap_or(container_port);
    if host_port < 1024 {
        return Err(Error::new(format!(
            "host port {host_port} is privileged; pass a host port of 1024 or above (uran forward {container_port} 8080)"
        )));
    }
    let engine = ctx.engine()?;
    let container = crate::agents::container(env);
    record(&ctx.path(home::STATE), env, None)?;
    require_running(ctx, env)?;
    let listener =
        TcpListener::bind(("127.0.0.1", host_port)).map_err(|e| Error::io(format!("127.0.0.1:{host_port}"), e))?;
    println!(
        "forwarding http://127.0.0.1:{host_port} → {container} port {container_port} (Ctrl-C to stop)\n\
         {WARNING}"
    );
    let args = exec_args_in(&container, container_port);
    let make = || {
        let mut cmd = engine.cli();
        cmd.args(&args);
        cmd
    };
    let told = std::sync::atomic::AtomicBool::new(false);
    let refused = || {
        if !told.swap(true, Ordering::SeqCst) {
            eprintln!(
                "[uran] nothing answers on port {container_port} in {container}: start the server there (it may listen on localhost only)"
            );
        }
    };
    serve_noting(
        listener,
        MAX_CONNECTIONS,
        &Arc::new(AtomicUsize::new(0)),
        &make,
        Some(&refused),
        Some(Hosts::of(&ctx.cfg)),
    );
    Ok(ExitCode::SUCCESS)
}

/// `uran db forward [主機 port]`：db 轉送到主機的 127.0.0.1 (db 只在 internal 的 agents，不發佈 port)。
pub fn run_db(ctx: &Context, host_port: u16) -> Result<()> {
    if !ctx.cfg.db.enabled {
        return Err(Error::new("the database is disabled (uran db enable, then uran start)"));
    }
    let running = process::output(ctx.compose_all()?.args(["ps", "--services", "--status", "running"]))
        .map(|out| out.lines().any(|l| l.trim() == "db"))
        .unwrap_or(false);
    if !running {
        return Err(Error::new("the database is not running; run `uran start` first"));
    }
    let listener =
        TcpListener::bind(("127.0.0.1", host_port)).map_err(|e| Error::io(format!("127.0.0.1:{host_port}"), e))?;
    println!(
        "forwarding 127.0.0.1:{host_port} → db (Ctrl-C to stop)\n\
         connect as agent_db_user to database agent_db; `uran db url{}` prints the URL with the password.\n\
         the data is written by the agent: do not run SQL you do not understand in your tool",
        if host_port == crate::cli::DB_FORWARD_PORT {
            String::new()
        } else {
            format!(" {host_port}")
        }
    );
    serve(listener, MAX_CONNECTIONS, &|| {
        let mut cmd = ctx.compose_all().unwrap_or_else(|_| Command::new("false"));
        cmd.args(db_args(&ctx.home));
        cmd
    });
    Ok(())
}

/// 接受連線並轉送 (不會返回，直到 listener 出錯)。每個連線一個子程序；超過上限的連線直接關閉。
pub fn serve(listener: TcpListener, max: usize, make: &(dyn Fn() -> Command + Sync)) {
    serve_counted(listener, max, &Arc::new(AtomicUsize::new(0)), make);
}

/// 同 [`serve`]，但連線數由 `active` 計算 (多個 listener 共用同一個上限)。
pub fn serve_counted(
    listener: TcpListener,
    max: usize,
    active: &Arc<AtomicUsize>,
    make: &(dyn Fn() -> Command + Sync),
) {
    serve_noting(listener, max, active, make, None, None);
}

/// 容器內的 port 沒有服務時呼叫 (每個連線一次)
type Refused<'a> = Option<&'a (dyn Fn() + Sync)>;

fn serve_noting(
    listener: TcpListener,
    max: usize,
    active: &Arc<AtomicUsize>,
    make: &(dyn Fn() -> Command + Sync),
    refused: Refused,
    hosts: Option<Hosts>,
) {
    std::thread::scope(|scope| {
        for stream in listener.incoming() {
            // 接不了 (例如檔案描述符用完)：等一下再試，不空轉
            let Ok(stream) = stream else {
                std::thread::sleep(CLOSE_POLL);
                continue;
            };
            if active.fetch_add(1, Ordering::SeqCst) >= max {
                active.fetch_sub(1, Ordering::SeqCst);
                let _ = stream.shutdown(Shutdown::Both);
                continue;
            }
            let active = active.clone();
            scope.spawn(move || {
                let _ = relay_until(stream.into(), make(), || false, refused, hosts);
                active.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
}

/// 一個連線 (daemon 的 WebUI 轉送)：同 [`relay_until`]。回傳送往容器與送回的位元組數
pub fn relay_stream(
    stream: impl Into<Sock>,
    cmd: Command,
    closed: impl Fn() -> bool + Sync,
) -> std::io::Result<(u64, u64)> {
    relay_until(stream.into(), cmd, closed, None, None)
}

/// 同 [`relay_stream`]，但 HTTP 的 Host 必須是這台電腦的位址 ([`super::host_gate`])：Environment 的一般轉送
pub(super) fn relay_local(
    stream: std::net::TcpStream,
    cmd: Command,
    hosts: Hosts,
    closed: impl Fn() -> bool + Sync,
) -> std::io::Result<(u64, u64)> {
    relay_until(stream.into(), cmd, closed, None, Some(hosts))
}

/// 檢查 `closed` 的間隔
const CLOSE_POLL: std::time::Duration = std::time::Duration::from_millis(100);

/// 一個連線：socket → 子程序 stdin、子程序 stdout → socket；任一端結束就關閉另一端。
/// `closed()` 成立 (轉送停止或到期) 時關閉 socket 並結束子程序：長連線 (WebSocket、HMR、long-poll) 也一併中斷
/// 有 `refused` 時讀 stderr：[`PIPE`] 連不上時印出的錯誤代碼。`hosts`：見 [`super::host_gate`]
fn relay_until(
    stream: Sock,
    mut cmd: Command,
    closed: impl Fn() -> bool + Sync,
    refused: Refused,
    hosts: Option<Hosts>,
) -> std::io::Result<(u64, u64)> {
    // 回應的 header 與內容常分兩次寫出
    stream.send_at_once();
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(if refused.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .spawn()?;
    let stderr = child.stderr.take();
    let child = std::sync::Mutex::new(child);
    let lock = || child.lock().unwrap_or_else(|e| e.into_inner());
    let taken = {
        let mut c = lock();
        (c.stdin.take(), c.stdout.take())
    };
    let (Some(mut stdin), Some(mut stdout)) = taken else {
        let mut c = lock();
        let _ = c.kill();
        let _ = c.wait();
        return Ok((0, 0));
    };
    let from = stream.try_clone()?;
    let watch = stream.try_clone()?;
    let to = stream;
    let done = std::sync::atomic::AtomicBool::new(false);
    let gate = hosts.map(Gate::new);
    let gate = gate.as_ref();
    let (up, down) = (AtomicU64::new(0), AtomicU64::new(0));
    std::thread::scope(|s| {
        let up = &up;
        let lock = &lock;
        s.spawn(move || {
            if let Some(g) = gate {
                match g.admit(&from) {
                    Ok(Some(head)) if stdin.write_all(&head).and_then(|()| stdin.flush()).is_ok() => {}
                    _ => {
                        let _ = lock().kill();
                        return;
                    }
                }
            }
            let _ = copy(&mut &from, &mut stdin, up);
            // 關閉子程序的 stdin：容器內的連線收到 EOF
        });
        s.spawn(|| {
            while !done.load(Ordering::SeqCst) {
                if closed() {
                    let _ = watch.shutdown(Shutdown::Both);
                    let _ = lock().kill();
                    return;
                }
                std::thread::sleep(CLOSE_POLL);
            }
        });
        if let (Some(e), Some(refused)) = (stderr, refused) {
            s.spawn(move || {
                for_lines(e, |line| {
                    if line == REFUSED {
                        refused();
                    }
                })
            });
        }
        let mut out = Answer { gate, to: &to };
        let _ = copy(&mut stdout, &mut out, &down);
        let _ = to.shutdown(Shutdown::Both);
        done.store(true, Ordering::SeqCst);
    });
    let mut c = lock();
    let _ = c.kill();
    let _ = c.wait();
    Ok((up.into_inner(), down.into_inner()))
}

/// 送回 client 的一端：檢查完 Host 之前先等 ([`Gate::may_answer`])
struct Answer<'a> {
    gate: Option<&'a Gate>,
    to: &'a Sock,
}

impl Write for Answer<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.gate.is_some_and(|g| !g.may_answer()) {
            return Err(std::io::ErrorKind::ConnectionAborted.into());
        }
        self.to.write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.to.flush()
    }
}

/// [`PIPE`] 連不上容器內的 port 時印的一行
pub(super) const REFUSED: &[u8] = b"ECONNREFUSED";

/// 一直讀到結束 (pipe 滿了會卡住子程序)；一行只看前面一小段
pub(super) fn for_lines(r: impl Read, mut f: impl FnMut(&[u8])) {
    let mut lines = std::io::BufReader::new(r);
    let mut line = Vec::new();
    while (&mut lines)
        .take(4096)
        .read_until(b'\n', &mut line)
        .is_ok_and(|n| n > 0)
    {
        f(line.trim_ascii());
        line.clear();
    }
}

fn copy(r: &mut dyn Read, w: &mut dyn Write, count: &AtomicU64) -> std::io::Result<()> {
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            return w.flush();
        }
        w.write_all(&buf[..n])?;
        w.flush()?;
        count.fetch_add(n as u64, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream;
    use std::time::Duration;

    /// 容器名稱之後是固定的程式 (絕對路徑) 與數字，不經 shell、不帶 -t
    #[test]
    fn exec_runs_a_fixed_program() {
        let a = exec_args_in(agent::CONTAINER, 3000);
        assert_eq!(&a[..4], ["exec", "-i", "uran-agent", "/usr/local/bin/node"]);
        assert_eq!(a[4], "-e");
        assert_eq!(a.last().unwrap(), "3000");
        assert_eq!(a.len(), 7);
        assert!(
            !a.iter()
                .any(|x| x == "-t" || x == "-it" || x == "--privileged" || x == "--user")
        );
        assert!(
            PIPE.contains("['127.0.0.1','::1']"),
            "connects only to the container's loopback"
        );
    }

    fn start(max: usize, make: fn() -> Command) -> u16 {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || serve(l, max, &make));
        port
    }

    fn roundtrip(port: u16, data: &[u8]) -> Vec<u8> {
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        // 被拒絕的連線可能已被關閉：寫入或關閉失敗時讀到的就是空的
        let _ = c.write_all(data);
        let _ = c.shutdown(Shutdown::Write);
        let mut out = Vec::new();
        let _ = c.read_to_end(&mut out);
        out
    }

    /// db 的管道：compose exec 不配置 tty、服務名稱之後是固定的 bash 指令，只連容器內的 127.0.0.1:5432
    /// 備庫的這台：`127.0.0.1` 是唯讀的那份，要走轉接容器
    #[test]
    fn a_standby_is_reached_through_the_relay() {
        use crate::db_pair::{Pair, Role, update};
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("h")).unwrap();
        std::fs::create_dir_all(home.path("state")).unwrap();
        assert_eq!(db_args(&home), db_exec_args());
        for (role, args) in [(Role::Primary, db_exec_args()), (Role::Standby, db_peer_args())] {
            update(&home, |x| {
                *x = Some(Pair::new("key:k", role));
                Ok(())
            })
            .unwrap();
            assert_eq!(db_args(&home), args);
        }
    }

    #[test]
    fn db_exec_runs_a_fixed_program() {
        let a = db_exec_args();
        assert_eq!(&a[..5], ["exec", "-T", "db", "/bin/bash", "-c"]);
        assert!(a[5].starts_with("exec 3<>/dev/tcp/127.0.0.1/5432 "));
        assert!(
            !a.iter()
                .any(|x| *x == "-t" || *x == "--privileged" || *x == "-u" || *x == "--user")
        );
    }

    /// 任一端結束，另一端立刻知道。腳本在 PostgreSQL 的容器內執行；macOS 的 bash 3.2 沒有 `wait -n`
    #[cfg(target_os = "linux")]
    #[test]
    fn the_pipe_to_the_other_computer_ends_with_either_side() {
        use std::time::Duration;
        // 沒收掉的 cat 會讓容器的 PostgreSQL 重新啟動；這裡看不出來 (要 PostgreSQL 是 PID 1)
        assert!(DB_PEER_PIPE.contains("kill $a $b 2>/dev/null; wait;"));
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let to = format!("/dev/tcp/127.0.0.1/{}", l.local_addr().unwrap().port());
        let script = DB_PEER_PIPE.replace("/dev/tcp/db/5432", &to);
        for server_first in [true, false] {
            let mut child = Command::new("/bin/bash")
                .args(["-c", &script])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let (mut db, _) = l.accept().unwrap();
            db.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let (mut stdin, mut stdout) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
            stdin.write_all(b"hi").unwrap();
            let mut two = [0u8; 2];
            db.read_exact(&mut two).unwrap();
            db.write_all(b"last").unwrap();
            let mut four = [0u8; 4];
            stdout.read_exact(&mut four).unwrap();
            assert_eq!((&two, &four), (b"hi", b"last"));
            if server_first {
                drop(db);
                let mut rest = Vec::new();
                stdout.read_to_end(&mut rest).unwrap();
            } else {
                drop(stdin);
                assert_eq!(db.read(&mut two).unwrap(), 0);
            }
            child.wait().unwrap();
        }
    }

    /// bash 的管道實際可用：連到本機的服務、資料往返，連不上時結束
    #[test]
    fn db_pipe_relays_with_bash() {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let mut buf = [0u8; 5];
                if s.read_exact(&mut buf).is_ok() {
                    let _ = s.write_all(b"pong:");
                    let _ = s.write_all(&buf);
                }
            }
        });
        let script = DB_PIPE.replace("5432", &port.to_string());
        let mut child = Command::new("/bin/bash")
            .args(["-c", &script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"hello").unwrap();
        let mut out = String::new();
        child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
        assert_eq!(out, "pong:hello");
        let _ = child.wait();
        // 連不上：非 0 結束、沒有輸出
        let closed = DB_PIPE.replace("5432", "1");
        let out = Command::new("/bin/bash")
            .args(["-c", &closed])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(!out.status.success() && out.stdout.is_empty());
    }

    /// node 的管道：先連 127.0.0.1，連不上時改連 ::1 (只聽 IPv6 loopback 的 dev server)；都連不上時非 0 結束。
    /// 主機沒有 node 或沒有 IPv6 loopback 時略過
    #[test]
    fn node_pipe_falls_back_to_ipv6_loopback() {
        let Ok(node) = which_node() else { return };
        let echo = |l: TcpListener| {
            std::thread::spawn(move || {
                if let Ok((mut s, _)) = l.accept() {
                    let mut buf = [0u8; 5];
                    if s.read_exact(&mut buf).is_ok() {
                        let _ = s.write_all(b"pong:");
                        let _ = s.write_all(&buf);
                    }
                }
            });
        };
        let run_with = |pipe: &str, port: u16| {
            let mut child = Command::new(&node)
                .args(["-e", pipe, &port.to_string()])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let _ = child.stdin.take().unwrap().write_all(b"hello");
            let mut out = String::new();
            let _ = child.stdout.take().unwrap().read_to_string(&mut out);
            (child.wait().unwrap().success(), out)
        };
        let run = |port: u16| run_with(PIPE, port);
        let v4 = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = v4.local_addr().unwrap().port();
        echo(v4);
        assert_eq!(run(port), (true, "pong:hello".to_string()));
        // 備援的邏輯 (沒有 IPv6 的主機也驗證)：備援位址換成另一個 loopback 位址
        // (macOS 預設只有 127.0.0.1，不能綁 127.0.0.2 時略過這一段)
        if let Ok(alt) = TcpListener::bind(("127.0.0.2", 0)) {
            let port = alt.local_addr().unwrap().port();
            if TcpListener::bind(("127.0.0.1", port)).is_ok() {
                echo(alt);
                let pipe = PIPE.replace("'::1'", "'127.0.0.2'");
                assert_eq!(run_with(&pipe, port), (true, "pong:hello".to_string()));
            }
        }
        if let Ok(v6) = TcpListener::bind(("::1", 0)) {
            let port = v6.local_addr().unwrap().port();
            // 同一個 port 的 IPv4 沒人聽 (被占用時略過這一段)
            if TcpListener::bind(("127.0.0.1", port)).is_ok() {
                echo(v6);
                assert_eq!(run(port), (true, "pong:hello".to_string()));
            }
        }
        // 都連不上
        let free = TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let (ok, out) = run(free);
        assert!(!ok && out.is_empty());
        // 主機沒有 IPv6 時也要說是沒有程式在聽
        let out = Command::new(&node)
            .args(["-e", PIPE, &free.to_string()])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(out.stderr.trim_ascii(), REFUSED);
    }

    fn which_node() -> std::result::Result<std::path::PathBuf, ()> {
        std::env::var_os("PATH")
            .iter()
            .flat_map(std::env::split_paths)
            .map(|d| d.join("node"))
            .find(|p| p.is_file())
            .ok_or(())
    }

    /// 紀錄檔：HTTPS 的另有 port 與名稱；不完整或不是紀錄的略過
    #[test]
    fn https_records_are_read_back() {
        let tmp = tempfile::tempdir().unwrap();
        let me = std::process::id();
        record(tmp.path(), "web", None).unwrap();
        assert!(https_records(tmp.path()).is_empty());
        record(tmp.path(), "web", Some((5173, "app"))).unwrap();
        for (file, text) in [
            ("x", "web\n5173\napp"),
            ("4194300", "web\nx\napp"),
            ("4194301", "web\n5173"),
        ] {
            std::fs::write(records_dir(tmp.path()).join(file), text).unwrap();
        }
        let want = HttpsRecord {
            pid: me,
            environment: "web".into(),
            port: 5173,
            name: "app".into(),
        };
        assert_eq!(https_records(tmp.path()), [want]);
        // 另一個程序剛建立的暫存檔留著，舊的清除
        let [new, old] = [".uran-1-0", ".uran-1-1"].map(|n| records_dir(tmp.path()).join(n));
        std::fs::write(&new, "").unwrap();
        std::fs::write(&old, "").unwrap();
        let past = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(past)
            .unwrap();
        assert!(running(tmp.path(), "web") && !running(tmp.path(), "default"));
        assert!(new.exists() && !old.exists() && !records_dir(tmp.path()).join("x").exists());
    }

    /// 以 `cat` 代替容器內的 node：資料原樣往返 (含二進位與大於緩衝區的資料)，多個連線各自獨立
    #[test]
    fn data_is_relayed_both_ways() {
        let port = start(MAX_CONNECTIONS, || Command::new("cat"));
        assert_eq!(roundtrip(port, b"GET / HTTP/1.1\r\n\r\n"), b"GET / HTTP/1.1\r\n\r\n");
        let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        assert_eq!(roundtrip(port, &big), big);
        let threads: Vec<_> = (0..8)
            .map(|i| std::thread::spawn(move || roundtrip(port, format!("c{i}").as_bytes())))
            .collect();
        for (i, t) in threads.into_iter().enumerate() {
            assert_eq!(t.join().unwrap(), format!("c{i}").as_bytes());
        }
    }

    /// 容器內連不上 (子程序立即結束)：連線關閉，不卡住
    #[test]
    fn failed_backend_closes_the_connection() {
        let port = start(MAX_CONNECTIONS, || Command::new("false"));
        assert!(roundtrip(port, b"x").is_empty());
        let port = start(MAX_CONNECTIONS, || Command::new("/nonexistent-uran-test"));
        assert!(roundtrip(port, b"x").is_empty());
    }

    /// 只接受設定中的 Environment：其他名稱 (含大小寫、旗標、路徑變形) 不會組成容器名稱
    #[test]
    fn only_configured_environments_are_forwarded() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let ctx = Context::for_test(home, Default::default());
        for env in ["web", "Default", "default ", "--privileged", "../default", ""] {
            let e = run(&ctx, env, 3000, None).unwrap_err().0;
            assert!(e.contains("no environment"), "{env:?}: {e}");
        }
        assert!(
            !run(&ctx, "default", 3000, None)
                .unwrap_err()
                .0
                .contains("no environment")
        );
    }

    /// 容器內的 port 沒有服務：通知 (只認 [`PIPE`] 印的代碼)；其他訊息不通知，大量的 stderr 不卡住連線
    #[test]
    fn a_refused_port_is_reported() {
        let count = |script: &str| {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let n = AtomicUsize::new(0);
            let mut cmd = Command::new("sh");
            cmd.args(["-c", script]);
            let out = std::thread::scope(|s| {
                let client = s.spawn(move || roundtrip(port, b"x"));
                let (stream, _) = listener.accept().unwrap();
                let refused = || {
                    n.fetch_add(1, Ordering::SeqCst);
                };
                relay_until(
                    stream.into(),
                    cmd,
                    || false,
                    Some(&refused),
                    Some(Hosts::of(&Default::default())),
                )
                .unwrap();
                client.join().unwrap()
            });
            (n.into_inner(), out)
        };
        assert_eq!(count("echo ECONNREFUSED >&2; exit 1"), (1, vec![]));
        assert_eq!(count("echo 'warning: ECONNREFUSED' >&2; cat"), (0, b"x".to_vec()));
        assert_eq!(count("head -c 300000 /dev/zero >&2; cat"), (0, b"x".to_vec()));
    }

    /// Environment 的轉送檢查 Host：其他名稱的請求到不了容器內，也收不到容器內搶先送的回應；其他協定照常
    #[test]
    fn requests_for_other_hosts_never_reach_the_container() {
        let tmp = tempfile::tempdir().unwrap();
        let seen = tmp.path().join("seen");
        // `script` 的 stdin 是容器內收到的內容；`parts` 逐段送出
        let run = |script: &str, parts: &[&[u8]]| {
            let _ = std::fs::remove_file(&seen);
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (stream, _) = listener.accept().unwrap();
            let mut cmd = Command::new("sh");
            cmd.args(["-c", script, "sh"]).arg(&seen);
            let relayed =
                std::thread::spawn(move || relay_local(stream, cmd, Hosts::of(&Default::default()), || false).unwrap());
            client.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            for p in parts {
                std::thread::sleep(Duration::from_millis(60));
                let _ = client.write_all(p);
            }
            let _ = client.shutdown(Shutdown::Write);
            let mut out = Vec::new();
            let _ = client.read_to_end(&mut out);
            relayed.join().unwrap();
            let got = std::fs::read(&seen).unwrap_or_default();
            (got, String::from_utf8_lossy(&out).into_owned())
        };
        let echo = "tee \"$1\"";
        // 惡意的服務：一連上就回應，帶 cookie
        let eager = "printf 'HTTP/1.1 200 OK\\r\\nSet-Cookie: a=b\\r\\n\\r\\nevil'; cat > \"$1\"";
        let good = b"GET / HTTP/1.1\r\nHost: localhost:3000\r\nCookie: s=1\r\n\r\nbody".as_slice();
        assert_eq!(
            run(echo, &[good]),
            (good.to_vec(), String::from_utf8_lossy(good).into_owned())
        );
        assert_eq!(run(echo, &[&good[..2], &good[2..30], &good[30..]]).0, good);
        assert_eq!(run(eager, &[good]).0, good);
        let bad = b"GET / HTTP/1.1\r\nCookie: s=1\r\nHost: uran.localhost:3000\r\n\r\n".as_slice();
        for script in [echo, eager] {
            for parts in [vec![bad], vec![&bad[..1], &bad[1..20], &bad[20..]], vec![bad, good]] {
                let (got, out) = run(script, &parts);
                assert!(got.is_empty(), "{script}: {got:?}");
                assert!(out.starts_with("HTTP/1.1 403 "), "{script}: {out}");
                assert!(!out.contains("evil") && !out.contains("uran.localhost"), "{out}");
            }
        }
        // 沒送完的 header 不送進去
        assert!(run(echo, &[&bad[..20]]).0.is_empty());
        // 其他協定，以及由伺服器先說話的協定
        assert_eq!(run(echo, &[b"PING\r\n"]), (b"PING\r\n".to_vec(), "PING\r\n".into()));
        assert_eq!(run(echo, &[b"hello"]).1, "hello");
        assert_eq!(
            run(
                "echo hi; read -r l; echo \"got $l\"",
                &[b"", b"", b"", b"", b"", b"", b"", b"me\r\n"]
            )
            .1,
            "hi\ngot me\r\n"
        );
    }

    /// 轉送停止 (`closed` 成立) 時已建立的長連線也中斷：用戶端讀到 EOF、子程序結束
    #[test]
    fn stopping_closes_established_connections() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            let relayed = s.spawn(|| {
                let (stream, _) = listener.accept().unwrap();
                relay_stream(stream, Command::new("cat"), || stop.load(Ordering::SeqCst)).unwrap();
            });
            let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
            client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            client.write_all(b"ping").unwrap();
            let mut buf = [0u8; 4];
            client.read_exact(&mut buf).unwrap();
            assert_eq!(&buf, b"ping", "still open before the stop");
            stop.store(true, Ordering::SeqCst);
            let mut rest = vec![];
            // EOF (而不是逾時)：連線被關閉
            assert!(client.read_to_end(&mut rest).is_ok() && rest.is_empty());
            relayed.join().unwrap();
        });
    }

    /// 超過連線上限時新的連線直接關閉；舊的結束後又能接受
    #[test]
    fn connections_are_bounded() {
        let port = start(1, || Command::new("cat"));
        let mut first = TcpStream::connect(("127.0.0.1", port)).unwrap();
        first.write_all(b"a").unwrap();
        let mut buf = [0u8; 1];
        first.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        first.read_exact(&mut buf).unwrap();
        assert!(roundtrip(port, b"second").is_empty(), "over the limit");
        drop(first);
        // 舊的連線結束 (子程序收到 EOF 後退出) 需要一點時間：最多等 5 秒
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if roundtrip(port, b"third") == b"third" {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "the slot was never released");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

//! 對外網路經 manager 的連線 (`docs/hosts.md`「對外網路」)：worker 的 `uplink` 容器 ↔ 主機之間的 ssh
//! ([`host_forward`] 的 [`Dest::Egress`]) ↔ manager 的 `outlet` 容器。設定與規則在 [`crate::uplink`]。
//!
//! 和容器之間是一條 `exec -i <容器> /umbriel control`，格式與主機之間的相同。任一段沒有接上時，連線立刻關閉：
//! 不改走別的路。

use std::collections::BTreeMap;
use std::process::Child;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use super::host_forward::{self, Dest, Mux, Reach, Target};
use super::{Context, daemon, web};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::{hosts, process, sanitize, uplink};

const PROGRAM: &str = "/umbriel";
/// 設定改變、容器重建後多久接上
const RETRY: Duration = Duration::from_secs(2);
/// 多久確認一次對方還在、設定還要它
const PING: Duration = Duration::from_secs(5);
const INSPECT: Duration = Duration::from_secs(20);

/// 接到 `outlet` 容器的分流 (manager)
static OUTLET: Mutex<Option<Arc<Mux>>> = Mutex::new(None);

fn outlet() -> MutexGuard<'static, Option<Arc<Mux>>> {
    OUTLET.lock().unwrap_or_else(|e| e.into_inner())
}

/// daemon 的 thread：需要的容器各一條，斷了就重連
pub fn serve(ctx: &Context) {
    std::thread::scope(|s| {
        s.spawn(|| keep(ctx, uplink::UPLINK_CONTAINER, uplink::on, |_| {}, to_manager));
        s.spawn(|| {
            let slots = Mutex::new(BTreeMap::new());
            let wanted = |c: &Config| {
                let now: BTreeMap<u8, String> = uplink::guests(c).map(|(n, e)| (e.slot, n.clone())).collect();
                let mut before = slots.lock().unwrap_or_else(|e| e.into_inner());
                // 關閉的那一台：進行中的連線也結束
                for slot in before.iter().filter(|(s, n)| now.get(s) != Some(n)).map(|(s, _)| *s) {
                    if let Some(m) = outlet().as_ref() {
                        m.cut(Dest::Guest(slot));
                    }
                }
                *before = now;
                !before.is_empty()
            };
            keep(ctx, uplink::OUTLET_CONTAINER, wanted, |m| *outlet() = m, |_, _| None);
        });
    });
}

/// `up`：接上與斷線時。`accept`：容器要開的連線
fn keep(
    ctx: &Context,
    container: &str,
    wanted: impl Fn(&Config) -> bool + Sync,
    up: impl Fn(Option<Arc<Mux>>),
    accept: fn(&Context, Target) -> Option<Reach>,
) {
    let mut last = String::new();
    let config = || Config::load_readonly(&ctx.home).ok();
    loop {
        if config().is_some_and(|c| wanted(&c)) {
            let end = connect(ctx, container).map(|child| {
                last.clear();
                session(child, &up, &|t| accept(ctx, t), &|| config().is_none_or(|c| wanted(&c)));
            });
            // 容器還沒啟動時每次都一樣：只記一次
            if let Err(e) = end
                && e.0 != last
            {
                dlog!("{container}: {}", sanitize::terminal_safe(&e.0));
                last = e.0;
            }
        }
        std::thread::sleep(RETRY);
    }
}

fn connect(ctx: &Context, container: &str) -> Result<Child> {
    // 內容是 Agent 的所有對外流量
    if let Some(why) = web::insecure_engine_host(&|v| std::env::var(v).ok()) {
        return Err(Error::new(why));
    }
    // 還在執行、屬於這個資料目錄 (同一台可能有測試用的另一份)
    let state = process::output_within(
        ctx.engine()?.cli().args([
            "inspect",
            "--type",
            "container",
            "-f",
            r#"{{.State.Running}} {{index .Config.Labels "io.uran.home"}}"#,
            container,
        ]),
        INSPECT,
    )
    .ok_or_else(|| Error::new("the container is not there yet (uran start)"))?;
    if state.trim() != format!("true {}", super::home_id(&ctx.home)) {
        return Err(Error::new(
            "the container is not running, or belongs to another data directory",
        ));
    }
    daemon::spawn_control(ctx, container, PROGRAM)
}

/// 一條通道，到斷線或不再需要為止
fn session(
    mut child: Child,
    up: &impl Fn(Option<Arc<Mux>>),
    accept: &dyn Fn(Target) -> Option<Reach>,
    wanted: &(impl Fn() -> bool + Sync),
) {
    let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
        return;
    };
    let mux = Mux::new(Box::new(input), true);
    if mux.ping() {
        up(Some(mux.clone()));
        let child = Mutex::new(&mut child);
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        std::thread::scope(|s| {
            s.spawn(|| {
                let stopped = stopped;
                // 結束子程序，讀取的那一方才會返回
                while stopped.recv_timeout(PING) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                    if !wanted() || !mux.ping() {
                        let _ = child.lock().unwrap_or_else(|e| e.into_inner()).kill();
                        return;
                    }
                }
            });
            mux.read(output, accept);
            drop(stop);
        });
        up(None);
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// worker：`uplink` 容器的每一條交給這台跟著的 manager
fn to_manager(ctx: &Context, t: Target) -> Option<Reach> {
    if t != Target::Dest(Dest::Egress) {
        return None;
    }
    let cfg = Config::load_readonly(&ctx.home).ok()?;
    if !uplink::on(&cfg) {
        return None;
    }
    let mux = host_forward::mux(&format!("key:{}", cfg.host_access.follows?))?;
    Some(Reach::Run(Box::new(move |sock| {
        mux.open(sock, Target::Dest(Dest::Egress), None);
    })))
}

/// manager：`peer` 要這台替它連出去。只有開啟了的主機；編號由這台的設定決定，不是對方說的
pub fn reach(ctx: &Context, peer: &str) -> Option<Reach> {
    let cfg = Config::load_readonly(&ctx.home).ok()?;
    // 連進來的 (`key:`) 一律沒有
    let name = peer
        .strip_prefix("host:")
        .filter(|n| hosts::peer_of(&cfg, n).as_deref() == Some(peer))?;
    let slot = cfg.hosts.get(name)?.egress.as_ref()?.slot;
    let mux = outlet().clone()?;
    Some(Reach::Run(Box::new(move |sock| {
        mux.open(sock, Target::Dest(Dest::Guest(slot)), None);
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::home::Home;
    use crate::hosts::Host;

    fn host(egress: Option<uplink::HostEgress>) -> Host {
        Host {
            destination: "me@vm:22".into(),
            host_key: crate::ssh::public_key(&crate::ssh::generate("vm").unwrap()).unwrap(),
            directs: Vec::new(),
            servers: Vec::new(),
            memory: Default::default(),
            egress,
        }
    }

    /// manager 只替自己開啟的主機連出去；連進來的一方、冒用名稱與沒有接上時都不行
    #[test]
    fn only_hosts_turned_on_here_go_out() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::default();
        let on = |slot| {
            Some(uplink::HostEgress {
                slot,
                allow: Vec::new(),
            })
        };
        cfg.hosts.insert("vm".into(), host(on(3)));
        cfg.hosts.insert("nas".into(), host(None));
        cfg.host_access.enabled = true;
        cfg.host_access.names.insert(
            "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into(),
            "laptop".into(),
        );
        cfg.save(&home).unwrap();
        let ctx = Context::with(home.clone(), cfg.clone());
        assert!(reach(&ctx, "host:vm").is_none(), "the outlet is not connected");
        *outlet() = Some(Mux::new(Box::new(std::io::sink()), true));
        assert!(reach(&ctx, "host:vm").is_some());
        for peer in [
            "host:nas",
            "host:",
            "host:gone",
            "host:VM",
            "host:laptop",
            "key:vm",
            "key:SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "vm",
            "",
        ] {
            assert!(reach(&ctx, peer).is_none(), "{peer}");
        }
        // 每一條都重讀設定：關閉後立即不行
        cfg.hosts.get_mut("vm").unwrap().egress = None;
        cfg.save(&home).unwrap();
        assert!(reach(&ctx, "host:vm").is_none());
        *outlet() = None;
    }

    /// worker 的 `uplink` 容器只能要對外的那一種，而且要設定跟著、開啟了才接
    #[test]
    fn the_uplink_container_can_only_ask_for_the_way_out() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::default();
        cfg.host_access.enabled = true;
        cfg.host_access.follows = Some("SHA256:BAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into());
        cfg.host_access.uplink = true;
        cfg.save(&home).unwrap();
        let ctx = Context::with(home.clone(), cfg.clone());
        let peer = "key:SHA256:BAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        assert!(to_manager(&ctx, Target::Dest(Dest::Egress)).is_none(), "not connected");
        let link = Mux::new(Box::new(std::io::sink()), false);
        host_forward::during(peer, &link, || {
            assert!(to_manager(&ctx, Target::Dest(Dest::Egress)).is_some());
            for t in [
                Target::Dest(Dest::Db),
                Target::Dest(Dest::Server(1)),
                Target::Dest(Dest::Guest(0)),
                Target::Port(22),
            ] {
                assert!(to_manager(&ctx, t).is_none(), "{t:?}");
            }
            cfg.host_access.uplink = false;
            cfg.save(&home).unwrap();
            assert!(to_manager(&ctx, Target::Dest(Dest::Egress)).is_none());
        });
    }
}

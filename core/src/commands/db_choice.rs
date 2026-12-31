//! 使用者對一主一備的決定：`uran db standby|promote|keep|switch` 與 WebUI 的「資料庫」(`docs/hosts.md`「資料庫」)。
//! 這裡只檢查並記下要什麼 ([`Want`])，由 daemon 做 ([`super::db_pair`])。

use std::io::{IsTerminal, Write};
use std::time::{Duration, Instant};

use serde_json::json;
use uran_web_proto::db::{DbAct, DbDo, DbHostView, DbNodeView, DbPairView, DbState};

use super::db_pair::{self as engine, Seen};
use super::web::{self, OpResult};
use super::{Context, backup};
use crate::config::Config;
use crate::db_pair::{self, Node, Pair, Role, Side, Want, compatible};
use crate::error::{Error, Result};
use crate::{hosts, sanitize, time};

/// daemon 每 60 秒看一次 (配對後每 5 秒)：比這更舊的不能當依據
const FRESH_MS: i64 = 150_000;
/// CLI 等 daemon 做完
const WAIT: Duration = Duration::from_secs(180);

const NOT_SEEN: &str = "uran has not checked the other database yet; make sure uran runs on both computers (uran start) and try again in a minute";
const NOT_HERE: &str = "decide this on the computer that added the other one (uran host add)";

struct Now<'a> {
    pair: Option<&'a Pair>,
    seen: &'a Seen,
    /// 另一台的名稱；沒有取名時為 `None`
    peer: Option<&'a str>,
    now_ms: i64,
}

impl<'a> Now<'a> {
    fn fresh(&self) -> bool {
        (self.now_ms - self.seen.at_ms).abs() <= FRESH_MS
    }

    fn linked(&self) -> bool {
        self.fresh() && self.seen.linked
    }

    /// 由這台決定 (加入主機的那台)
    fn decides(&self) -> bool {
        self.pair.is_none_or(|p| p.peer.starts_with("host:"))
    }

    fn there(&self) -> Option<&'a Node> {
        self.seen.there.get(self.peer?)
    }

    fn copying(&self) -> bool {
        self.pair.is_some_and(|p| p.copying.is_some()) || self.there().is_some_and(|n| n.copying)
    }

    fn state(&self) -> DbState {
        match self.pair {
            None => DbState::Single,
            Some(_) if self.copying() => DbState::Copying,
            Some(p) if matches!(p.want, Some(Want::Promote | Want::Stop)) => DbState::Working,
            Some(_) if !self.linked() => DbState::Offline,
            Some(p) if p.want.is_some() => DbState::Working,
            Some(_) if self.seen.choose || self.no_primary() => DbState::Choose,
            Some(_) => DbState::Ok,
        }
    }

    /// 兩台都是備庫：和「都寫過」一樣要選一台
    fn no_primary(&self) -> bool {
        self.pair.is_some_and(|p| p.role == Role::Standby)
            && self.there().is_some_and(|n| n.role == Some(Role::Standby))
    }

    /// 另一台已經不當備庫 (在那裡停止過)
    fn left(&self) -> bool {
        self.pair.is_some() && self.linked() && self.there().is_some_and(|n| n.role.is_none())
    }
}

/// 檢查後的下一份 [`Pair`]
fn next(n: &Now, a: &DbAct) -> Result<Pair> {
    let no = |s: &str| Err(Error::new(s));
    let named = a.host.as_ref().map(|h| h.as_str());
    if a.action == DbDo::Standby {
        let host = named.ok_or_else(|| Error::new("choose a computer"))?;
        if !n.decides() {
            return no(NOT_HERE);
        }
        match n.pair {
            Some(p) if n.left() && n.peer == Some(host) => return ready(p).map(|p| want(p, Want::Keep(Side::Here))),
            Some(_) => return no("the database already has a standby; stop it first (uran db standby --stop)"),
            None => {}
        }
        let there = n.seen.there.get(host).filter(|_| n.fresh());
        let there = there.ok_or_else(|| Error::new(NOT_SEEN))?;
        if let Some(why) = unable(&n.seen.here, host, there) {
            return Err(Error::new(why));
        }
        return Ok(want(
            Pair::new(&format!("host:{host}"), Role::Primary),
            Want::Keep(Side::Here),
        ));
    }
    let pair = n
        .pair
        .ok_or_else(|| Error::new("the database has no standby (uran db standby <host>)"))?;
    if named.is_some_and(|h| n.peer != Some(h)) {
        return no("the database is paired with another computer; look again");
    }
    if a.action == DbDo::Stop {
        if !n.decides() && n.linked() {
            return no(NOT_HERE);
        }
        return Ok(want(pair.clone(), Want::Stop));
    }
    let pair = ready(pair)?;
    if a.action == DbDo::Promote {
        if pair.role == Role::Primary {
            return no("the database here is already the primary");
        }
        if n.copying() {
            return no("the copy is not complete, so the database here cannot become the primary");
        }
        if !n.fresh() {
            return no(NOT_SEEN);
        }
        if n.linked() {
            return no("the primary is connected; switch with uran db switch on the computer that added the other one");
        }
        return Ok(want(pair, Want::Promote));
    }
    if !n.decides() {
        return no(NOT_HERE);
    }
    if !n.linked() {
        return no("the other computer is not connected");
    }
    if n.copying() {
        return no("the copy is not complete yet");
    }
    let side = match a.action {
        DbDo::KeepHere | DbDo::SwitchHere => Side::Here,
        _ => Side::There,
    };
    if matches!(a.action, DbDo::KeepHere | DbDo::KeepThere) {
        if !n.seen.choose && !n.no_primary() {
            return no("there is nothing to choose: one database is the primary and the other follows it");
        }
        return Ok(want(pair, Want::Keep(side)));
    }
    if n.seen.choose || n.no_primary() {
        return no("both databases have changes of their own; choose one with uran db keep");
    }
    let primary = if pair.role == Role::Primary {
        Side::Here
    } else {
        Side::There
    };
    if primary == side {
        return no("that database is already the primary");
    }
    let from = match primary {
        Side::Here => Some(&n.seen.here),
        Side::There => n.there(),
    };
    if !from.is_some_and(|f| f.streaming) {
        return no("the standby is not copying right now, so the primary cannot be switched without losing data");
    }
    Ok(want(pair, Want::Switch(side)))
}

fn ready(p: &Pair) -> Result<Pair> {
    match p.want {
        None => Ok(p.clone()),
        Some(_) => Err(Error::new("the last change of the database is still running")),
    }
}

fn want(mut p: Pair, w: Want) -> Pair {
    p.want = Some(w);
    p.problem = None;
    p
}

/// `there` 不能當備庫的原因
fn unable(here: &Node, host: &str, there: &Node) -> Option<String> {
    if !here.up {
        return Some("the database here is not running (uran db enable, uran start)".into());
    }
    if !there.up {
        return Some(format!(
            "the database of {host} is not running{}",
            there
                .problem
                .as_ref()
                .map(|p| format!(": {}", sanitize::terminal_safe(p)))
                .unwrap_or_default()
        ));
    }
    compatible((THIS, here), (host, there)).err()
}

struct Loaded {
    pair: Option<Pair>,
    seen: Seen,
    peer: Option<String>,
}

impl Loaded {
    fn of(ctx: &Context, cfg: &Config) -> Self {
        let pair = db_pair::load(&ctx.home);
        let peer = pair
            .as_ref()
            .and_then(|p| hosts::name_of(cfg, &p.peer).map(str::to_string));
        Self {
            seen: engine::seen(&ctx.home),
            pair,
            peer,
        }
    }

    fn now(&self) -> Now<'_> {
        Now {
            pair: self.pair.as_ref(),
            seen: &self.seen,
            peer: self.peer.as_deref(),
            now_ms: time::now_ms(),
        }
    }
}

fn apply(ctx: &Context, a: &DbAct, before: impl FnOnce(&Pair) -> Result<()>) -> Result<()> {
    let cfg = Config::load_readonly(&ctx.home)?;
    if !cfg.db.enabled && a.action != DbDo::Stop {
        return Err(Error::new("the database is disabled (uran db enable)"));
    }
    if let Some(h) = a.host.as_ref().map(|h| h.as_str())
        && a.action == DbDo::Standby
        && !cfg.hosts.contains_key(h)
    {
        return Err(Error::new(format!("no host {h} (uran host list)")));
    }
    let l = Loaded::of(ctx, &cfg);
    db_pair::update(&ctx.home, |x| {
        let n = Now {
            pair: x.as_ref(),
            ..l.now()
        };
        let p = next(&n, a)?;
        // 稽核寫不進去就不做
        before(&p)?;
        *x = Some(p);
        Ok(())
    })?;
    engine::wake();
    Ok(())
}

fn event(a: &DbAct, p: &Pair) -> serde_json::Value {
    json!({"key": "db.pair", "op": a.action, "peer": p.peer})
}

// ---------------------------------------------------------------- WebUI

fn node(n: &Node, primary: bool) -> DbNodeView {
    DbNodeView {
        primary,
        copying: n.copying,
        size: n.up.then_some(n.size),
        last_write: n.last_write_ms.filter(|_| n.up),
    }
}

fn view(l: &Loaded, cfg: &Config) -> DbPairView {
    let n = l.now();
    let clean = |p: &Option<String>| p.as_ref().map(|p| sanitize::terminal_safe(p));
    let there = n.there().filter(|_| n.pair.is_some());
    let role = |r: Option<Role>| r != Some(Role::Standby);
    DbPairView {
        enabled: cfg.db.enabled,
        state: n.state(),
        peer: n.pair.map(|_| l.peer.clone().unwrap_or_default()),
        decides: n.decides(),
        here: node(&l.seen.here, role(n.pair.map(|p| p.role))),
        there: there.map(|t| node(t, t.role == Some(Role::Primary))),
        lag: [Some(&l.seen.here), there]
            .into_iter()
            .flatten()
            .filter(|_| n.pair.is_some() && n.linked())
            .find(|x| x.streaming)
            .and_then(|x| x.lag),
        problem: n
            .pair
            .and_then(|p| clean(&p.problem).or_else(|| clean(&there?.problem))),
        hosts: if n.pair.is_some() && !n.left() {
            Vec::new()
        } else {
            cfg.hosts
                .keys()
                .map(|h| {
                    let t = l.seen.there.get(h).filter(|_| n.fresh());
                    DbHostView {
                        name: h.clone(),
                        size: t.filter(|t| t.up).map(|t| t.size),
                        problem: match t {
                            None => Some(NOT_SEEN.into()),
                            Some(t) => unable(&l.seen.here, h, t),
                        },
                    }
                })
                .collect()
        },
    }
}

pub(super) fn pair_view(ctx: &Context) -> OpResult {
    let cfg = Config::load_readonly(&ctx.home).map_err(web::internal)?;
    web::to_value(view(&Loaded::of(ctx, &cfg), &cfg))
}

pub(super) fn pair_act(ctx: &Context, actor: &uran_web_proto::Username, a: &DbAct) -> OpResult {
    apply(ctx, a, |p| {
        web::audit_first(ctx, "settings_changed", Some(actor), event(a, p)).map_err(Error::new)
    })
    .map_err(|e| sanitize::terminal_safe(&e.0))?;
    Ok(json!({}))
}

// ---------------------------------------------------------------- CLI

/// 這台電腦的名稱 (`uran db keep manager`)
pub const HERE: &str = "manager";
const THIS: &str = "this computer";

pub enum Cli {
    Show,
    Standby(String),
    Stop,
    Promote,
    Keep(String),
    Switch(String),
}

/// 名稱是 `manager` 的主機優先
fn side(peer: Option<&str>, name: &str) -> Result<Side> {
    match name {
        n if peer == Some(n) => Ok(Side::There),
        HERE => Ok(Side::Here),
        n => Err(Error::new(format!(
            "{} is not one of the two computers ({HERE} or {})",
            sanitize::terminal_safe(n),
            peer.unwrap_or("the other one")
        ))),
    }
}

pub fn run(ctx: &Context, c: Cli, yes: bool) -> Result<()> {
    let cfg = Config::load_readonly(&ctx.home)?;
    let l = Loaded::of(ctx, &cfg);
    let other = l.peer.as_deref().unwrap_or("the other computer");
    let act = |action, host: Option<&str>| -> Result<DbAct> {
        serde_json::from_value(json!({"action": action, "host": host}))
            .map_err(|_| Error::new("that is not a valid computer name"))
    };
    let replaced = |host: &str, n: Option<&Node>| {
        format!(
            "the database of {host} ({}) will be replaced; a backup of it is kept {}",
            n.filter(|n| n.up)
                .map_or("size unknown".into(), |n| backup::bytes(n.size)),
            if host == THIS { "here" } else { "on both computers" }
        )
    };
    let peer = l.peer.as_deref();
    let (a, warn) = match &c {
        Cli::Show => {
            print!("{}", describe(&l));
            return Ok(());
        }
        Cli::Standby(h) => (act(DbDo::Standby, Some(h))?, replaced(h, l.seen.there.get(h))),
        Cli::Stop => (
            act(DbDo::Stop, None)?,
            "both databases keep what they have now and no longer copy each other".into(),
        ),
        Cli::Promote => (
            act(DbDo::Promote, None)?,
            format!(
                "the database here becomes the primary. Changes on {other} that did not arrive here stay there; if both get new data, you choose one later"
            ),
        ),
        Cli::Keep(name) => match side(peer, name)? {
            Side::Here => (act(DbDo::KeepHere, peer)?, replaced(other, l.now().there())),
            Side::There => (act(DbDo::KeepThere, peer)?, replaced(THIS, Some(&l.seen.here))),
        },
        Cli::Switch(name) => (
            act(
                match side(peer, name)? {
                    Side::Here => DbDo::SwitchHere,
                    Side::There => DbDo::SwitchThere,
                },
                peer,
            )?,
            "connections of the agents to the database are cut for a few seconds".into(),
        ),
    };
    // 做不到的先說，不必先問
    next(&l.now(), &a)?;
    println!("{warn}");
    if !yes && !confirm("continue?")? {
        println!("nothing was changed");
        return Ok(());
    }
    apply(ctx, &a, |p| {
        crate::audit::Audit::open_host(&ctx.home.root)
            .and_then(|l| l.try_record("settings_changed", event(&a, p)))
            .map_err(|_| Error::new("the audit log cannot be written, so the change was refused"))
    })?;
    wait(ctx)?;
    println!(
        "{}",
        match c {
            Cli::Standby(h) => format!(
                "copying to {h} has started; until it is done, {h} has no database (uran db standby shows the progress)"
            ),
            Cli::Keep(_) => "copying has started (uran db standby shows the progress)".into(),
            Cli::Stop => "stopped; each computer has its own database again".into(),
            Cli::Promote => "the database here is now the primary".into(),
            Cli::Switch(n) => format!("the database of {n} is now the primary"),
            Cli::Show => String::new(),
        }
    );
    Ok(())
}

/// 等 daemon 做完；做不到時回報原因 (`Keep` 會一直再試)
fn wait(ctx: &Context) -> Result<()> {
    let until = Instant::now() + WAIT;
    loop {
        match db_pair::load(&ctx.home) {
            None => return Ok(()),
            Some(Pair { problem: Some(why), .. }) => return Err(Error::new(sanitize::terminal_safe(&why))),
            Some(Pair { want: None, .. }) => return Ok(()),
            Some(_) if Instant::now() >= until => {
                return Err(Error::new(
                    "this is not done yet; the uran daemon continues it (uran db standby shows the progress)",
                ));
            }
            Some(_) => std::thread::sleep(Duration::from_millis(300)),
        }
    }
}

fn describe(l: &Loaded) -> String {
    let n = l.now();
    let Some(p) = n.pair else {
        return "the database has no standby (uran db standby <host>)\n".into();
    };
    let other = l.peer.as_deref().unwrap_or("the other computer");
    let role = |r: Option<Role>| match r {
        Some(Role::Primary) => "primary",
        Some(Role::Standby) => "standby",
        None => "not paired",
    };
    let line = |name: &str, r: Option<Role>, x: &Node| {
        let mut s = format!("{name}\t{}", role(r));
        if x.up {
            s += &format!("\t{}", backup::bytes(x.size));
            if let Some(ms) = x.last_write_ms {
                s += &format!("\tlast change {}", crate::backup::stamp(ms));
            }
        }
        if x.copying {
            s += "\tcopying";
        }
        s + "\n"
    };
    let mut out = line(THIS, Some(p.role), &l.seen.here);
    match n.there() {
        Some(t) => out += &line(other, t.role, t),
        None => out += &format!("{other}\n"),
    }
    out += match n.state() {
        DbState::Offline => "not connected\n",
        DbState::Choose => "both databases have changes of their own; choose one with uran db keep\n",
        DbState::Working => "a change is running\n",
        _ => "",
    };
    if let Some(why) = p.problem.as_ref().or_else(|| n.there()?.problem.as_ref()) {
        out += &format!("problem: {}\n", sanitize::terminal_safe(why));
    }
    out
}

fn confirm(question: &str) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        return Err(Error::new("not a terminal; add --yes to confirm"));
    }
    eprint!("{question} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| Error::io("stdin", e))?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes"))
}

/// 有備庫時不能停用資料庫：另一台會一直等它
pub fn may_disable(home: &crate::home::Home) -> Result<()> {
    match db_pair::load(home) {
        Some(_) => Err(Error::new(
            "the database is shared with another computer; stop that first (uran db standby --stop)",
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn up(role: Option<Role>) -> Node {
        Node {
            role,
            up: true,
            arch: "x".into(),
            major: 16,
            size: 5,
            ..Node::default()
        }
    }

    fn act(action: DbDo, host: Option<&str>) -> DbAct {
        serde_json::from_value(json!({"action": action, "host": host})).unwrap()
    }

    struct Case {
        pair: Option<Pair>,
        seen: Seen,
    }

    impl Case {
        /// 這台是主庫、`vm` 跟著
        fn normal() -> Self {
            let mut c = Self {
                pair: Some(Pair::new("host:vm", Role::Primary)),
                seen: Seen {
                    at_ms: 1_000_000,
                    linked: true,
                    choose: false,
                    here: up(Some(Role::Primary)),
                    there: [("vm".to_string(), up(Some(Role::Standby)))].into(),
                },
            };
            c.seen.here.streaming = true;
            c
        }

        fn single() -> Self {
            let mut c = Self::normal();
            c.pair = None;
            c.seen.linked = false;
            c.seen.here = up(None);
            c.seen.there.insert("vm".into(), up(None));
            c
        }

        fn now(&self) -> Now<'_> {
            Now {
                pair: self.pair.as_ref(),
                seen: &self.seen,
                peer: self.pair.as_ref().map(|_| "vm"),
                now_ms: 1_001_000,
            }
        }

        fn try_act(&self, a: DbDo, host: Option<&str>) -> std::result::Result<Want, String> {
            next(&self.now(), &act(a, host))
                .map(|p| p.want.unwrap())
                .map_err(|e| e.0)
        }
    }

    #[test]
    fn a_standby_needs_a_database_that_was_just_seen() {
        let mut c = Case::single();
        let p = next(&c.now(), &act(DbDo::Standby, Some("vm"))).unwrap();
        assert_eq!((p.peer.as_str(), p.role), ("host:vm", Role::Primary));
        assert_eq!(p.want, Some(Want::Keep(Side::Here)));
        assert!(c.try_act(DbDo::Standby, None).is_err());
        assert_eq!(c.try_act(DbDo::Standby, Some("other")).unwrap_err(), NOT_SEEN);
        c.seen.there.get_mut("vm").unwrap().arch = "arm".into();
        assert!(c.try_act(DbDo::Standby, Some("vm")).unwrap_err().contains("same CPU"));
        c.seen.there.get_mut("vm").unwrap().up = false;
        assert!(
            c.try_act(DbDo::Standby, Some("vm"))
                .unwrap_err()
                .contains("not running")
        );
        let mut old = Case::single();
        old.seen.at_ms -= FRESH_MS + 1000;
        assert_eq!(old.try_act(DbDo::Standby, Some("vm")).unwrap_err(), NOT_SEEN);
        for a in [DbDo::Stop, DbDo::Promote, DbDo::KeepHere, DbDo::SwitchThere] {
            assert!(c.try_act(a, None).unwrap_err().contains("no standby"), "{a:?}");
        }
    }

    #[test]
    fn only_choices_that_fit_the_state_are_taken() {
        let mut c = Case::normal();
        assert_eq!(c.now().state(), DbState::Ok);
        assert_eq!(c.try_act(DbDo::SwitchThere, None), Ok(Want::Switch(Side::There)));
        assert_eq!(c.try_act(DbDo::Stop, Some("vm")), Ok(Want::Stop));
        for (a, h) in [
            (DbDo::SwitchHere, None),
            (DbDo::KeepHere, None),
            (DbDo::KeepThere, None),
            (DbDo::Promote, None),
            (DbDo::Standby, Some("vm")),
            (DbDo::SwitchThere, Some("vm2")),
            (DbDo::Stop, Some("vm2")),
        ] {
            assert!(c.try_act(a, h).is_err(), "{a:?} {h:?}");
        }
        c.seen.here.streaming = false;
        assert!(c.try_act(DbDo::SwitchThere, None).is_err(), "it would lose data");
        c.seen.here.streaming = true;

        c.seen.choose = true;
        assert_eq!(c.now().state(), DbState::Choose);
        assert_eq!(c.try_act(DbDo::KeepThere, Some("vm")), Ok(Want::Keep(Side::There)));
        assert!(c.try_act(DbDo::SwitchThere, None).is_err());

        c.seen.linked = false;
        assert_eq!(c.now().state(), DbState::Offline);
        assert!(c.try_act(DbDo::KeepThere, None).is_err());

        let mut c = Case::normal();
        c.seen.there.get_mut("vm").unwrap().copying = true;
        assert_eq!(c.now().state(), DbState::Copying);
        assert!(c.try_act(DbDo::SwitchThere, None).is_err());
        assert_eq!(c.try_act(DbDo::Stop, None), Ok(Want::Stop));

        // 上一件還沒做完；停止不必等
        let mut c = Case::normal();
        c.pair.as_mut().unwrap().want = Some(Want::Keep(Side::Here));
        assert_eq!(c.now().state(), DbState::Working);
        assert!(c.try_act(DbDo::SwitchThere, None).is_err());
        assert_eq!(c.try_act(DbDo::Stop, None), Ok(Want::Stop));

        // 那一台自己停止過：可以再請它當備庫
        let mut c = Case::normal();
        c.seen.there.insert("vm".into(), up(None));
        assert_eq!(c.try_act(DbDo::Standby, Some("vm")), Ok(Want::Keep(Side::Here)));
    }

    #[test]
    fn a_standby_becomes_the_primary_only_when_disconnected() {
        let mut c = Case::normal();
        c.pair = Some(Pair::new("key:k", Role::Standby));
        c.seen.there.clear();
        assert!(c.try_act(DbDo::Promote, None).unwrap_err().contains("connected"));
        assert_eq!(c.try_act(DbDo::Stop, None).unwrap_err(), NOT_HERE);
        c.seen.linked = false;
        assert_eq!(c.try_act(DbDo::Promote, None), Ok(Want::Promote));
        assert_eq!(c.try_act(DbDo::Stop, None), Ok(Want::Stop));
        for a in [DbDo::KeepHere, DbDo::SwitchHere, DbDo::KeepThere] {
            assert_eq!(c.try_act(a, None).unwrap_err(), NOT_HERE, "{a:?}");
        }
        assert_eq!(c.try_act(DbDo::Standby, Some("vm")).unwrap_err(), NOT_HERE);
        c.pair.as_mut().unwrap().copying = Some(crate::db_pair::Copying {
            since_ms: 0,
            closed: true,
            dumped: None,
            password_changed: false,
        });
        assert!(c.try_act(DbDo::Promote, None).is_err());
        c.pair.as_mut().unwrap().copying = None;
        // daemon 沒在執行：不知道有沒有連上
        c.seen.at_ms = 0;
        assert_eq!(c.try_act(DbDo::Promote, None).unwrap_err(), NOT_SEEN);
    }

    #[test]
    fn a_shared_database_cannot_be_disabled() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("h")).unwrap();
        may_disable(&home).unwrap();
        std::fs::create_dir_all(home.path("state")).unwrap();
        db_pair::update(&home, |x| {
            *x = Some(Pair::new("host:vm", Role::Primary));
            Ok(())
        })
        .unwrap();
        assert!(may_disable(&home).is_err());
    }

    #[test]
    fn a_host_called_manager_wins() {
        assert_eq!(side(Some("vm"), "vm").unwrap(), Side::There);
        assert_eq!(side(Some("vm"), HERE).unwrap(), Side::Here);
        assert_eq!(side(Some(HERE), HERE).unwrap(), Side::There);
        assert!(side(Some("vm"), "vm2").is_err());
    }
}

//! 把 Agent 的資料夾搬進容器引擎的 volume，或搬回 workspace (`docs/architecture.md`「檔案放在虛擬機」)，
//! 以及 core 需要讀那些檔案時在 agent 容器內做的事 (mirror 的使用情形、repo 的狀態、備份、清除快取)。
//!
//! 搬移一律「複製、核對、才切換」：任何一步失敗都維持原來的位置。舊的資料夾留在 `<workspace>/.moved/`，uran 不刪除；
//! volume 只在內容已核對搬回 workspace 之後才刪除。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::json;

use super::cleanup::{Cleared, Stopped};
use super::{Context, agent, daemon, services};
use crate::agents::{self, Files};
use crate::config::Config;
use crate::engine::{Engine, Kind};
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::vm_files::{self, Placed, Placement, State};
use crate::{process, sanitize, time};

const PROFILE: &str = "vm-files";
/// 複製用的容器 (同時只有一個)
const COPIER: &str = "uran-vm-files";
/// 搬出來的舊資料夾
const MOVED: &str = ".moved";
const NOTE: &str = "README.txt";
const SCRIPT: &str = "/opt/uran/vm-files";
const COPY_TIMEOUT: Duration = Duration::from_secs(12 * 60 * 60);
const STEP_TIMEOUT: Duration = Duration::from_secs(120);
/// 停掉 daemon 後，等它的回合結束多久
const TURNS_END: Duration = Duration::from_secs(10);

// ---------------------------------------------------------------- 搬移

#[derive(Debug, Deserialize)]
struct Copied {
    files: u64,
    bytes: u64,
    skipped: u64,
}

/// 檔案在 volume 的 Agent 在 workspace 裡的掛載點：要是真的資料夾 (agent 可寫的位置，不跟隨 symlink)
pub(super) fn prepare_mountpoints(home: &Home, workspace: &Path) -> Result<()> {
    for agent in vm_files::placement(home)?.keys() {
        home::create_dirs_nofollow(workspace, Path::new(agent))?;
    }
    Ok(())
}

/// 引擎有每個 Agent 的 volume。換了引擎、重建虛擬機後會不見：不啟動，不讓 agent 在空的資料夾工作
pub(super) fn check_volumes(ctx: &Context) -> Result<()> {
    let engine = ctx.engine()?;
    for (agent, p) in vm_files::placement(&ctx.home)? {
        if !process::succeeds_within(engine.cli().args(["volume", "inspect", &p.volume]), STEP_TIMEOUT) {
            return Err(Error::new(format!(
                "the files of {agent} are in the volume {}, but {} does not have it. If you switched the container engine, switch back; \
                 if the volume was deleted, restore from {} and remove its entry from {}",
                p.volume,
                engine.kind.program(),
                ctx.path(BACKUPS).join(&agent).display(),
                ctx.path("state/vm-files.toml").display(),
            )));
        }
    }
    Ok(())
}

/// `uran start`：搬移設定與實際位置不同的 Agent。呼叫端持有啟動的鎖，image 已是最新。
/// 有 session 時不搬 (之後的 `uran start` 再試)。搬不成時記下原因並警告，uran 以原來的位置照常啟動
pub(super) fn apply(ctx: &Context) -> Result<()> {
    let todo = vm_files::pending(&ctx.cfg, &vm_files::placement(&ctx.home)?);
    if todo.is_empty() {
        return Ok(());
    }
    if let Some(why) = quiet(ctx)? {
        not_moved(&ctx.home, &todo, &why)?;
    } else {
        for one in &todo {
            let (agent, to) = one;
            let done = match to {
                Files::Vm => move_in(ctx, agent),
                Files::Mac => move_out(ctx, agent),
            };
            match done {
                Ok(()) => moved(&ctx.home, agent)?,
                Err(e) => not_moved(&ctx.home, std::slice::from_ref(one), &e.0)?,
            }
        }
    }
    crate::assets::write_build_dir(&ctx.home.build_dir(), &ctx.cfg, super::learn::portia_until(&ctx.home))
}

/// 複製時不可以有人改檔案：先停 daemon (它的回合跟著結束)，再停掛著 workspace 的容器。做不到時回傳原因
fn quiet(ctx: &Context) -> Result<Option<String>> {
    let state = ctx.path(home::STATE);
    let open = |n: usize| format!("{n} session(s) are open; exit them and run `uran start` again");
    // daemon 停了也不會結束的：終端機的 `uran agent`，與使用中的遠端控制
    let turns = agent::live_turns(&state);
    let own = agent::live_sessions(&state).saturating_sub(turns);
    if own > 0 {
        return Ok(Some(open(own)));
    }
    if std::env::var_os(super::reload::ONLY_ENV).is_some() {
        super::reload::refuse_restart()?;
    }
    if turns > 0 {
        eprintln!("[uran] warning: moving files interrupts {turns} running task or chat turn(s)");
    }
    if let Err(e) = daemon::stop(ctx) {
        return Ok(Some(e.0));
    }
    let until = Instant::now() + TURNS_END;
    let left = loop {
        match agent::live_sessions(&state) {
            n if n == 0 || Instant::now() >= until => break n,
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    if left > 0 {
        return Ok(Some(open(left)));
    }
    Ok(stop_users(ctx).err().map(|e| e.0))
}

fn moved(home: &Home, agent: &str) -> Result<()> {
    let mut s = vm_files::load(home)?;
    match s.problems.remove(agent) {
        Some(_) => vm_files::save(home, &s),
        None => Ok(()),
    }
}

/// 警告並記下原因 (WebUI 的 Agent 頁)
fn not_moved(home: &Home, todo: &[(String, Files)], why: &str) -> Result<()> {
    let why = sanitize::terminal_safe(why);
    let mut s = vm_files::load(home)?;
    for (agent, _) in todo {
        eprintln!("[uran] warning: the files of {agent} were not moved and stay where they were: {why}");
        s.problems.insert(agent.clone(), why.clone());
    }
    vm_files::save(home, &s)
}

/// 停止掛著 workspace 的容器，並確認都停了
fn stop_users(ctx: &Context) -> Result<()> {
    let users = |running: Vec<String>| -> Vec<String> {
        let mut own: BTreeSet<String> = agents::environment_names(&ctx.cfg.environments)
            .iter()
            .map(|e| agents::service(e))
            .collect();
        own.extend(["oberon".to_string(), "oberon-github".to_string()]);
        running.into_iter().filter(|s| own.contains(s)).collect()
    };
    let up = users(services::running_services(ctx)?);
    if !up.is_empty() {
        process::run_timeout(ctx.compose_all()?.arg("stop").args(&up), Duration::from_secs(300))?;
    }
    match users(services::running_services(ctx)?).first() {
        None => Ok(()),
        Some(s) => Err(Error::new(format!("{s} is still running"))),
    }
}

/// `YYYYmmdd-HHMMSS`
fn stamp() -> String {
    time::local_secs(time::now_ms(), time::display_offset())
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_ascii_digit() => Some(c),
            _ => None,
        })
        .collect()
}

fn compose(ctx: &Context, volume: &str) -> Result<Command> {
    let engine = ctx.engine()?;
    let mut cmd = engine.compose();
    // Podman 以 keep-id 執行，容器內固定是 1000
    let owner = match engine.kind {
        Kind::Podman => "1000:1000".to_string(),
        Kind::Docker => {
            let (uid, gid) = agent::owner_ids(&agent::agent_home_path(&ctx.home))?;
            format!("{uid}:{gid}")
        }
    };
    cmd.env("URAN_VM_VOLUME", volume).env("URAN_VM_OWNER", owner);
    cmd.args(["--profile", PROFILE, "run", "--rm", "-T"]);
    Ok(cmd)
}

fn copy(ctx: &Context, volume: &str, args: &[&str]) -> Result<Copied> {
    let engine = ctx.engine()?;
    // 上一次被中斷而留下的
    let clean = || {
        let _ = process::succeeds_within(engine.cli().args(["rm", "-f", COPIER]), STEP_TIMEOUT);
    };
    clean();
    let mut cmd = compose(ctx, volume)?;
    cmd.args(["--name", COPIER, "vm-files"]).args(args);
    let out = process::ask(&mut cmd, b"", COPY_TIMEOUT, 64 * 1024);
    clean();
    let out = out.map_err(|e| Error::new(reason(&e)))?;
    serde_json::from_slice(&out).map_err(|_| Error::new("the copy did not report a result"))
}

/// 腳本說的原因：前面是 compose 建立容器的進度
fn reason(said: &str) -> &str {
    said.rsplit_once("vm-files: ").map_or(said, |(_, why)| why).trim()
}

fn report(agent: &str, c: &Copied) {
    println!("{agent}: copied and verified {} files", c.files);
    if c.skipped > 0 {
        println!("{agent}: {} sockets and pipes were not copied", c.skipped);
    }
}

/// 停止的容器仍佔著 volume：連同它們一起移除 (只有 uran 的容器掛著它，之後會重建)
fn remove_volume(engine: &Engine, volume: &str) -> bool {
    let users = process::output_within(
        engine
            .cli()
            .args(["ps", "-aq", "--filter", &format!("volume={volume}")]),
        STEP_TIMEOUT,
    );
    let users = users.unwrap_or_default();
    let users: Vec<&str> = users.split_whitespace().collect();
    if !users.is_empty() {
        let _ = process::succeeds_within(engine.cli().args(["rm", "-f"]).args(users), STEP_TIMEOUT);
    }
    process::succeeds_within(engine.cli().args(["volume", "rm", volume]), STEP_TIMEOUT)
}

fn record(ctx: &Context, agent: &str, op: &str, c: &Copied) {
    if let Ok(a) = crate::audit::Audit::open_host(&ctx.home.root) {
        a.record(
            "agent_files",
            json!({"agent": agent, "op": op, "files": c.files, "bytes": c.bytes}),
        );
    }
}

fn move_in(ctx: &Context, agent: &str) -> Result<()> {
    let ws = agent::workspace_path(&ctx.cfg)?;
    let from = home::create_dirs_nofollow(&ws, Path::new(agent))?;
    let volume = vm_files::new_volume(agent)?;
    let engine = ctx.engine()?;
    eprintln!("[uran] {agent}: copying its files into the VM");
    process::run_timeout(
        engine.cli().args([
            "volume",
            "create",
            "--label",
            &format!("io.uran.home={}", super::home_id(&ctx.home)),
            &volume,
        ]),
        STEP_TIMEOUT,
    )?;
    let done = process::run_timeout(compose(ctx, &volume)?.arg("vm-owner"), STEP_TIMEOUT)
        .and_then(|()| copy(ctx, &volume, &["in", agent]))
        .and_then(|c| switch_in(&ctx.home, &ws, &from, agent, &volume).map(|old| (c, old)));
    let (c, old) = done.inspect_err(|_| {
        remove_volume(engine, &volume);
    })?;
    report(agent, &c);
    println!(
        "the old copy stays in {}; delete it when you no longer need it",
        old.display()
    );
    record(ctx, agent, "into the VM", &c);
    Ok(())
}

/// 內容已核對：記下新的位置，再把舊的資料夾移開。中途被中斷時檔案仍完整：先記位置，舊的資料夾只是還沒移開
fn switch_in(home: &Home, ws: &Path, from: &Path, agent: &str, volume: &str) -> Result<PathBuf> {
    let old = home::create_dirs_nofollow(ws, Path::new(MOVED))?.join(format!("{agent}-{}", stamp()));
    let before = vm_files::load(home)?;
    let mut s = before.clone();
    s.agents.insert(
        agent.to_string(),
        Placed {
            volume: volume.to_string(),
            back: false,
        },
    );
    vm_files::save(home, &s)?;
    if let Err(e) = move_new(from, &old) {
        vm_files::save(home, &before)?;
        return Err(e);
    }
    // 掛載點與說明：做不到時下次啟動會再建立，不影響內容
    if let Ok(dir) = home::create_dirs_nofollow(ws, Path::new(agent)) {
        let _ = home::write_new_private(&dir.join(NOTE), note(agent).as_bytes());
    }
    Ok(old)
}

fn note(agent: &str) -> String {
    format!(
        "{agent} 的檔案放在虛擬機，不在這個資料夾；放進這裡的檔案 Agent 看不到。\n\
         在 WebUI 的對話看檔案，或搬回這台電腦：uran agent {agent} --files mac\n\n\
         The files of {agent} are in the VM, not in this folder. {agent} does not see files you put here.\n\
         View them in a chat of the WebUI, or move them back: uran agent {agent} --files mac\n"
    )
}

/// rename 到不存在的位置
fn move_new(from: &Path, to: &Path) -> Result<()> {
    if to.symlink_metadata().is_ok() {
        return Err(Error::new(format!("{} already exists", to.display())));
    }
    std::fs::rename(from, to).map_err(|e| Error::io(from.display(), e))
}

fn move_out(ctx: &Context, agent: &str) -> Result<()> {
    let ws = agent::workspace_path(&ctx.cfg)?;
    let engine = ctx.engine()?;
    let Some(p) = vm_files::placement(&ctx.home)?.remove(agent) else {
        return Ok(());
    };
    eprintln!("[uran] {agent}: copying its files back to {}", ws.join(agent).display());
    let folder = format!("{agent}-{}-back", stamp());
    let copied = home::create_dirs_nofollow(&ws, &Path::new(MOVED).join(&folder))?;
    let done = copy(ctx, &p.volume, &["out", agent, &folder])
        .and_then(|c| switch_out(&ctx.home, &ws, &copied, agent).map(|()| c));
    let c = done.inspect_err(|_| {
        // 沒複製完的，內容仍在 volume
        if copied.symlink_metadata().is_ok() {
            let _ = crate::assets::remove_tree(&copied);
        }
    })?;
    report(agent, &c);
    println!("{agent}: its files are in {}", ws.join(agent).display());
    record(ctx, agent, "back to the workspace", &c);
    if !remove_volume(engine, &p.volume) {
        eprintln!(
            "[uran] warning: the volume {} is no longer used but could not be deleted: {} volume rm {}",
            p.volume,
            engine.kind.program(),
            p.volume
        );
    }
    Ok(())
}

/// 內容已核對：換掉只有說明的資料夾，再記下新的位置。中途被中斷時 volume 仍在使用，下次再搬一次
fn switch_out(home: &Home, ws: &Path, copied: &Path, agent: &str) -> Result<()> {
    let at = home::create_dirs_nofollow(ws, Path::new(agent))?;
    let extra = std::fs::read_dir(&at)
        .map_err(|e| Error::io(at.display(), e))?
        .flatten()
        .any(|e| e.file_name() != NOTE && e.file_name() != ".DS_Store");
    if extra {
        // 使用者之後放進去的檔案：移開，不刪除
        let aside = ws.join(MOVED).join(format!("{agent}-{}-found", stamp()));
        move_new(&at, &aside)?;
        println!(
            "{agent}: files that were in its folder on this computer are now in {}",
            aside.display()
        );
    } else {
        crate::assets::remove_tree(&at)?;
    }
    move_new(copied, &at)?;
    let mut s = vm_files::load(home)?;
    s.agents.remove(agent);
    vm_files::save(home, &s)
}

// ---------------------------------------------------------------- `uran agent <名稱> --files`

pub fn cli(ctx: &mut Context, name: &str, to: &str, yes: bool) -> Result<()> {
    let to = match to {
        "vm" => Files::Vm,
        _ => Files::Mac,
    };
    let name = agent::parse_name(name)?.to_string();
    let lock = super::policy::lock_and_reload(ctx)?;
    let mut s = vm_files::load(&ctx.home)?;
    let configured = ctx.cfg.agents.get(&name).map(|a| a.files);
    let placed = s.agents.contains_key(&name);
    if configured.is_none() && !(placed && to == Files::Mac) {
        return Err(Error::new(format!("no agent {name}")));
    }
    if placed == (to == Files::Vm) && configured.is_none_or(|f| f == to) {
        println!("the files of {name} are already {}", place(to));
        return Ok(());
    }
    match agent::live_sessions(&ctx.path(home::STATE)) {
        0 => {}
        1 => return Err(Error::new("1 session is running; stop it first")),
        n => return Err(Error::new(format!("{n} sessions are running; stop them first"))),
    }
    let ws = agent::workspace_path(&ctx.cfg)?;
    match to {
        Files::Vm => {
            if !cfg!(target_os = "macos") {
                println!("note: this is faster only on macOS; here the files are on a local disk already");
            }
            let repos = crate::tasks::Store::open(&ctx.home)?.repos(Some(&name))?.len();
            println!(
                "{name}: {repos} repos, {} will move into the VM; Finder and editors on this Mac will not see them",
                super::backup::bytes(folder_size(&ws.join(&name)))
            );
        }
        Files::Mac => println!("{name}: its files will move back to {}", ws.join(&name).display()),
    }
    if !yes && !super::claude_cmd::confirm("continue?")? {
        return Err(Error::new("cancelled; nothing changed"));
    }
    let before = ctx.cfg.clone();
    let mut cfg = ctx.cfg.clone();
    match cfg.agents.get_mut(&name) {
        Some(a) => {
            a.files = to;
            cfg.save(&ctx.home)?;
            ctx.cfg = cfg;
        }
        None => {
            if let Some(p) = s.agents.get_mut(&name) {
                p.back = true;
            }
            vm_files::save(&ctx.home, &s)?;
        }
    }
    super::policy::audit(
        ctx,
        json!({"key": format!("agents.{name}.files"), "op": "set", "value": to.as_str()}),
    );
    drop(lock);
    let started = services::start(ctx, false);
    let s = vm_files::load(&ctx.home)?;
    if s.agents.contains_key(&name) == (to == Files::Vm) {
        return started;
    }
    // 沒搬成：設定改回去，之後的 `uran start` 不會自己再試
    let _lock = super::policy::lock_and_reload(ctx)?;
    if let Some(a) = ctx.cfg.agents.get_mut(&name) {
        a.files = before.agents.get(&name).map_or(Files::Mac, |a| a.files);
        ctx.cfg.save(&ctx.home)?;
    }
    let mut s = vm_files::load(&ctx.home)?;
    if let Some(p) = s.agents.get_mut(&name) {
        p.back = false;
    }
    let why = s.problems.remove(&name);
    vm_files::save(&ctx.home, &s)?;
    started?;
    Err(Error::new(format!(
        "the files of {name} were not moved: {}",
        why.as_deref().unwrap_or("a session was opened meanwhile")
    )))
}

fn place(f: Files) -> &'static str {
    match f {
        Files::Vm => "in the VM",
        Files::Mac => "in the workspace",
    }
}

/// 一般檔案的大小合計 (不跟隨 symlink)；只給確認時看，讀不到的略過
fn folder_size(top: &Path) -> u64 {
    let mut stack = vec![top.to_path_buf()];
    let mut sum = 0u64;
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(e.path()),
                Ok(t) if t.is_file() => sum += e.metadata().map_or(0, |m| m.len()),
                _ => {}
            }
        }
    }
    sum
}

// ---------------------------------------------------------------- 在執行中的 agent 容器內

/// 以 agent 的身分在容器內執行 `vm-files <args>`。每個 Environment 都掛著全部的 Agent：先用它自己的，再試 default
fn inside(engine: &Engine, cfg: &Config, agent: &str, args: &[&str]) -> Vec<Command> {
    let own = cfg.agents.get(agent).map(|a| a.environment.as_str());
    let mut envs = vec![own.unwrap_or(agents::DEFAULT_ENV)];
    if envs[0] != agents::DEFAULT_ENV {
        envs.push(agents::DEFAULT_ENV);
    }
    envs.iter().map(|env| exec(engine, env, args)).collect()
}

fn exec(engine: &Engine, env: &str, args: &[&str]) -> Command {
    let mut cmd = engine.cli();
    cmd.args([
        "exec",
        "-i",
        "-e",
        super::monitor::SAFE_PATH,
        &agents::container(env),
        SCRIPT,
    ])
    .args(args);
    cmd
}

fn ask(cmds: Vec<Command>, input: &[u8], timeout: Duration) -> std::result::Result<Vec<u8>, String> {
    let mut last = Err("no agent container".to_string());
    for mut c in cmds {
        last = process::ask(&mut c, input, timeout, 8 * 1024 * 1024);
        if last.is_ok() {
            break;
        }
    }
    last
}

/// volume 裡的 repo 的 alternates 內容。任何一個 Agent 看不完都是 `None` (不刪 mirror)
pub(super) fn alternates(ctx: &Context) -> Option<Vec<String>> {
    let placed = vm_files::placement(&ctx.home).ok()?;
    let mut out = Vec::new();
    for agent in placed.keys() {
        let cmds = inside(ctx.engine().ok()?, &ctx.applied(), agent, &["alternates", agent]);
        let said = ask(cmds, b"", Duration::from_secs(300)).ok()?;
        out.extend(serde_json::from_slice::<Vec<String>>(&said).ok()?);
    }
    Some(out)
}

/// 容器內回報的 repo 狀態
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub(super) struct RepoState {
    pub push: String,
    pub ahead: Option<u32>,
    pub dirty: Option<bool>,
    pub updated_ms: Option<u64>,
    pub bytes: Option<u64>,
}

type Repos = BTreeMap<String, RepoState>;

#[derive(Default)]
struct Cached {
    at_ms: i64,
    running: bool,
    repos: Repos,
}

const STATUS_EVERY_MS: i64 = 60 * 1000;

/// 檔案在 volume 的 Agent 的 repo 狀態：在背景問容器，立刻回傳上一次的結果 (還沒有時為空)
pub(super) fn repo_states(ctx: &Context, agent: &str, paths: Vec<String>) -> Repos {
    static CACHE: Mutex<BTreeMap<String, Cached>> = Mutex::new(BTreeMap::new());
    let mut all = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let c = all.entry(agent.to_string()).or_default();
    let now = time::now_ms();
    if !c.running
        && (now - c.at_ms).abs() >= STATUS_EVERY_MS
        && let Ok(engine) = ctx.engine()
        && let Ok(input) = serde_json::to_vec(&paths)
    {
        c.running = true;
        let cmds = inside(engine, &ctx.applied(), agent, &["status", agent]);
        let agent = agent.to_string();
        std::thread::spawn(move || {
            let got = ask(cmds, &input, Duration::from_secs(300))
                .ok()
                .and_then(|o| serde_json::from_slice::<Repos>(&o).ok());
            let mut all = CACHE.lock().unwrap_or_else(|e| e.into_inner());
            let c = all.entry(agent).or_default();
            // 失敗時不留著舊的：不知道就說不知道
            c.repos = got.unwrap_or_default();
            (c.at_ms, c.running) = (time::now_ms(), false);
        });
    }
    c.repos.clone()
}

const CLEAN_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// 容器內清理的回報
#[derive(Deserialize)]
struct Cleaned {
    bytes: u64,
    left: Option<u64>,
}

fn cleaned(said: std::result::Result<Vec<u8>, String>) -> std::result::Result<Cleaned, String> {
    let c: Cleaned = serde_json::from_slice(&said?).map_err(|e| format!("vm-files: {e}"))?;
    // 由容器回報，不可信：太大的存不進狀態檔 (TOML 的整數是 i64)，記不下來就會每分鐘重做
    let most = 1 << 53;
    Ok(Cleaned {
        bytes: c.bytes.min(most),
        left: c.left.map(|n| n.min(most)),
    })
}

/// 刪除 `agent.vm_cache` 的內容；沒有超過 `min` bytes 時不刪 (0 為一律刪)。有回合或 session 時不刪：可能正在安裝套件。
/// 腳本先把內容整個移開再刪，所以刪除途中開始的安裝不受影響
pub(super) fn clear_cache(ctx: &Context, min: u64) -> std::result::Result<Cleared, Stopped> {
    let n = agent::live_sessions(&ctx.path(home::STATE));
    if n > 0 {
        return Err(Stopped::Busy(format!(
            "{n} session(s) are running and may be using the cache; try again when they finish"
        )));
    }
    let engine = ctx.engine().map_err(|e| e.0)?;
    let min = min.to_string();
    let args = ["clear-cache", &min];
    let args = if min == "0" { &args[..1] } else { &args[..] };
    let envs = super::cleanup::running(ctx)?;
    // 沒有 session 時，以 uran-bg 啟動的編譯或安裝可能還在用。每個容器只看得到自己的程式
    for env in &envs {
        #[derive(Deserialize)]
        struct Use {
            busy: bool,
        }
        let said = ask(vec![exec(engine, env, &["cache-busy"])], b"", Duration::from_secs(60))?;
        let said: Use = serde_json::from_slice(&said).map_err(|e| format!("vm-files: {e}"))?;
        if said.busy {
            return Err(Stopped::Busy("a program is using the package cache".into()));
        }
    }
    let got = cleaned(ask(vec![exec(engine, &envs[0], args)], b"", CLEAN_TIMEOUT))?;
    Ok(Cleared {
        freed: Some(got.bytes),
        left: got.left,
    })
}

/// 刪除這個 Environment 的容器裡 `/tmp` 超過 `days` 天沒有使用的，回傳釋放多少
pub(super) fn clean_tmp(engine: &Engine, env: &str, days: u32) -> std::result::Result<u64, String> {
    let cmd = exec(engine, env, &["clean-tmp", &days.to_string()]);
    cleaned(ask(vec![cmd], b"", CLEAN_TIMEOUT)).map(|c| c.bytes)
}

// ---------------------------------------------------------------- 備份

/// `~/.uran/backups/files/<Agent>/<ms>.tar.gz`
const BACKUPS: &str = "backups/files";
const KEEP: usize = 7;
const BACKUP_TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);

/// 一份備份最大多少：腳本自己有上限，這裡再擋一次 (它在 agent 的容器內執行)
const MAX_ARCHIVE: u64 = 9 << 30;
const BACKUP_STATE: &str = "files-backup.toml";
/// 沒備份成的多久後再試
const RETRY_MS: i64 = 60 * 60 * 1000;

/// 一個 Agent 上一次的備份
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(default)]
struct Backed {
    tried_ms: i64,
    problem: Option<String>,
}

type Backups = BTreeMap<String, Backed>;

/// 上一次沒備份到的原因 (`uran backup list`)
pub(super) fn problem(home: &Home) -> Option<String> {
    let all: Backups = home::read_state(home, BACKUP_STATE)?;
    let bad: Vec<String> = all
        .into_iter()
        .filter_map(|(a, b)| b.problem.map(|why| format!("{a}: {why}")))
        .collect();
    (!bad.is_empty()).then(|| bad.join("; "))
}

/// 現在要備份的 Agent：各自每天一次，上次失敗的隔 [`RETRY_MS`]。一個一直失敗時，其他的不會跟著重做而擠掉舊的備份
fn due(before: &Backups, placed: &Placement, now: i64) -> Vec<String> {
    let late = |a: &String| {
        before.get(a).is_none_or(|b| {
            let every = if b.problem.is_some() { RETRY_MS } else { time::DAY_MS };
            (now - b.tried_ms).abs() >= every
        })
    };
    placed.keys().filter(|a| late(a)).cloned().collect()
}

/// daemon：每天備份一次 (`backup.enabled` 與 `backup.agent_files` 都開著時)。
/// 不和其他備份共用 thread：檔案多時要一段時間
pub(super) fn watch(ctx: &Context) {
    loop {
        std::thread::sleep(Duration::from_secs(60));
        let on = Config::load_readonly(&ctx.home).map_or(true, |c| c.backup.enabled && c.backup.agent_files);
        // 狀態檔讀不到時 `uran start` 會失敗並說明
        let Ok(placed) = vm_files::placement(&ctx.home) else {
            continue;
        };
        if !on || placed.is_empty() {
            continue;
        }
        let mut all: Backups = home::read_state(&ctx.home, BACKUP_STATE).unwrap_or_default();
        for agent in due(&all, &placed, time::now_ms()) {
            let after = Backed {
                tried_ms: time::now_ms(),
                problem: backup_one(ctx, &agent).err().map(|e| e.0),
            };
            let before = all.insert(agent.clone(), after.clone()).and_then(|b| b.problem);
            if let Some(why) = after.problem.filter(|w| before.as_ref() != Some(w)) {
                super::backup::tell(ctx, &format!("the files of {agent} in the VM are not backed up: {why}"));
            }
            all.retain(|a, _| placed.contains_key(a));
            if let Err(e) = home::write_state(&ctx.home, BACKUP_STATE, &all) {
                dlog!("backup: {}", sanitize::terminal_safe(&e.0));
            }
        }
    }
}

fn backup_one(ctx: &Context, agent: &str) -> Result<()> {
    let dir = home::create_dirs_nofollow(&ctx.home.root, &Path::new(BACKUPS).join(agent))?;
    let part = dir.join("part");
    let mut last = Err(Error::new("no agent container"));
    for mut c in inside(ctx.engine()?, &ctx.applied(), agent, &["backup", agent]) {
        let _ = std::fs::remove_file(&part);
        home::write_new_private(&part, b"")?;
        let f = std::fs::OpenOptions::new()
            .write(true)
            .open(&part)
            .map_err(|e| Error::io(part.display(), e))?;
        last = process::run_capped(&mut c, f, MAX_ARCHIVE, BACKUP_TIMEOUT);
        if last.is_ok() {
            break;
        }
    }
    if let Err(e) = last {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    let to = dir.join(format!("{}.tar.gz", time::now_ms()));
    std::fs::rename(&part, &to).map_err(|e| Error::io(to.display(), e))?;
    for ms in times(&dir).into_iter().skip(KEEP) {
        let _ = std::fs::remove_file(dir.join(format!("{ms}.tar.gz")));
    }
    Ok(())
}

/// 新到舊
fn times(dir: &Path) -> Vec<i64> {
    let mut all: Vec<i64> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".tar.gz")?.parse().ok())
        .collect();
    all.sort_unstable_by(|a, b| b.cmp(a));
    all
}

/// `uran backup list` 的幾行：(時間, Agent, 檔案)
pub(super) fn backups(home: &Home) -> Vec<(i64, String, PathBuf)> {
    let root = home.path(BACKUPS);
    let mut out = Vec::new();
    for e in std::fs::read_dir(&root).into_iter().flatten().flatten() {
        let Some(agent) = e
            .file_name()
            .to_str()
            .filter(|n| agents::valid_name(n))
            .map(String::from)
        else {
            continue;
        };
        out.extend(
            times(&e.path())
                .into_iter()
                .map(|ms| (ms, agent.clone(), e.path().join(format!("{ms}.tar.gz")))),
        );
    }
    out.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    out
}

/// WebUI 的 Agent 詳細資料：實際的位置，與上一次沒搬成的原因
pub(super) fn now(home: &Home, agent: &str) -> (Files, Option<String>) {
    let State { agents, problems } = vm_files::load(home).unwrap_or_default();
    let at = if agents.contains_key(agent) {
        Files::Vm
    } else {
        Files::Mac
    };
    (at, problems.get(agent).cloned())
}

pub(super) fn is_placed(home: &Home, agent: &str) -> Result<bool> {
    vm_files::placement(home).map(|p: Placement| p.contains_key(agent))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct T {
        _tmp: tempfile::TempDir,
        home: Home,
        ws: PathBuf,
    }

    fn setup() -> T {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let home = Home::open_at(&root.join("uran")).unwrap();
        let ws = root.join("ws");
        std::fs::create_dir_all(ws.join("dev")).unwrap();
        std::fs::write(ws.join("dev/a"), "1").unwrap();
        T { _tmp: tmp, home, ws }
    }

    const VOLUME: &str = "uran-files-dev-0123abcd";

    fn moved(ws: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(ws.join(MOVED))
            .map(|d| d.map(|e| e.unwrap().path()).collect())
            .unwrap_or_default()
    }

    /// 搬進去：先記位置，舊的資料夾完整留在 .moved；原處只剩說明。再搬回來時換掉它
    #[test]
    fn switching_keeps_the_old_copy_and_the_note() {
        let t = setup();
        let old = switch_in(&t.home, &t.ws, &t.ws.join("dev"), "dev", VOLUME).unwrap();
        assert_eq!(std::fs::read_to_string(old.join("a")).unwrap(), "1");
        assert!(is_placed(&t.home, "dev").unwrap() && now(&t.home, "dev").0 == Files::Vm);
        let here: Vec<_> = std::fs::read_dir(t.ws.join("dev"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(here, [NOTE]);

        let back = t.ws.join(MOVED).join("dev-back");
        std::fs::create_dir(&back).unwrap();
        std::fs::write(back.join("a"), "2").unwrap();
        switch_out(&t.home, &t.ws, &back, "dev").unwrap();
        assert_eq!(std::fs::read_to_string(t.ws.join("dev/a")).unwrap(), "2");
        assert!(!t.ws.join("dev").join(NOTE).exists());
        assert!(!is_placed(&t.home, "dev").unwrap());
        assert_eq!(moved(&t.ws), [old]);
    }

    /// 搬回來時，使用者放進原處的檔案移到旁邊，不刪除
    #[test]
    fn files_put_in_the_empty_folder_are_kept() {
        let t = setup();
        let old = switch_in(&t.home, &t.ws, &t.ws.join("dev"), "dev", VOLUME).unwrap();
        std::fs::write(t.ws.join("dev/mine"), "x").unwrap();
        let back = t.ws.join(MOVED).join("dev-back");
        std::fs::create_dir(&back).unwrap();
        switch_out(&t.home, &t.ws, &back, "dev").unwrap();
        let found: Vec<_> = moved(&t.ws).into_iter().filter(|p| *p != old).collect();
        assert_eq!(found.len(), 1);
        assert!(found[0].join("mine").exists() && !t.ws.join("dev/mine").exists());
    }

    /// agent 把 workspace 裡的資料夾換成 symlink：不跟隨，位置與外面的檔案都不變
    #[test]
    fn symlinked_folders_are_refused() {
        let t = setup();
        let out = t.ws.parent().unwrap().join("outside");
        std::fs::create_dir(&out).unwrap();
        std::fs::write(out.join("keep"), "x").unwrap();
        std::os::unix::fs::symlink(&out, t.ws.join(MOVED)).unwrap();
        assert!(switch_in(&t.home, &t.ws, &t.ws.join("dev"), "dev", VOLUME).is_err());
        assert!(!is_placed(&t.home, "dev").unwrap() && t.ws.join("dev/a").exists());
        std::fs::remove_file(t.ws.join(MOVED)).unwrap();

        switch_in(&t.home, &t.ws, &t.ws.join("dev"), "dev", VOLUME).unwrap();
        crate::assets::remove_tree(&t.ws.join("dev")).unwrap();
        std::os::unix::fs::symlink(&out, t.ws.join("dev")).unwrap();
        assert!(prepare_mountpoints(&t.home, &t.ws).is_err());
        let back = t.ws.join(MOVED).join("dev-back");
        std::fs::create_dir(&back).unwrap();
        assert!(switch_out(&t.home, &t.ws, &back, "dev").is_err());
        assert!(is_placed(&t.home, "dev").unwrap());
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);
    }

    /// 清快取、搬移都不在有 session 時做
    #[test]
    fn nothing_happens_while_a_session_is_open() {
        let t = setup();
        let dir = t.home.path(home::STATE).join("sessions");
        std::fs::create_dir_all(&dir).unwrap();
        let mut cfg = Config {
            workspace: Some(t.ws.display().to_string()),
            ..Default::default()
        };
        cfg.agents.entry("dev".into()).or_default().files = Files::Vm;
        std::fs::write(dir.join(std::process::id().to_string()), "").unwrap();
        let ctx = Context::for_test(t.home, cfg);
        assert!(matches!(clear_cache(&ctx, 0), Err(Stopped::Busy(why)) if why.contains("running")));
        // 沒有引擎：碰到引擎就會失敗。原因留在 Agent 頁
        apply(&ctx).unwrap();
        assert!(t.ws.join("dev/a").exists());
        let (at, why) = now(&ctx.home, "dev");
        assert!(at == Files::Mac && why.unwrap().contains("1 session(s) are open"));
        super::moved(&ctx.home, "dev").unwrap();
        assert_eq!(now(&ctx.home, "dev").1, None);
        let mut ctx = ctx;
        ctx.cfg.save(&ctx.home).unwrap();
        assert!(
            cli(&mut ctx, "dev", "vm", true)
                .unwrap_err()
                .0
                .contains("stop it first")
        );
        assert!(cli(&mut ctx, "nobody", "vm", true).unwrap_err().0.contains("no agent"));
        assert!(cli(&mut ctx, "../dev", "vm", true).is_err());
    }

    /// 各自計時：失敗的一小時後再試，不會讓其他 Agent 跟著重做
    #[test]
    fn each_agent_is_backed_up_on_its_own_schedule() {
        const HOUR: i64 = 3_600_000;
        let t = setup();
        let one = |tried_ms, problem: Option<&str>| Backed {
            tried_ms,
            problem: problem.map(String::from),
        };
        let all: Backups = [
            ("bad".to_string(), one(0, Some("full"))),
            ("good".to_string(), one(0, None)),
        ]
        .into();
        let placed = vm_files::placed(&["bad", "good", "new"]);
        assert_eq!(due(&all, &placed, HOUR - 1), ["new"]);
        assert_eq!(due(&all, &placed, HOUR), ["bad", "new"]);
        assert_eq!(due(&all, &placed, 24 * HOUR), ["bad", "good", "new"]);
        // 時鐘往回調
        assert_eq!(due(&all, &placed, -24 * HOUR), ["bad", "good", "new"]);
        assert_eq!(problem(&t.home), None);
        home::write_state(&t.home, BACKUP_STATE, &all).unwrap();
        assert_eq!(problem(&t.home).unwrap(), "bad: full");
    }

    #[test]
    fn the_reason_leaves_out_the_progress_of_compose() {
        let said = " Container uran-vm-files Creating \n Container uran-vm-files Created \nvm-files: Read and read\n";
        assert_eq!(reason(said), "Read and read");
        assert_eq!(reason("no such image"), "no such image");
    }

    #[test]
    fn old_backups_are_listed_newest_first() {
        let t = setup();
        let dir = t.home.path(BACKUPS);
        for (a, ms) in [("dev", 5), ("dev", 7), ("main", 6)] {
            std::fs::create_dir_all(dir.join(a)).unwrap();
            std::fs::write(dir.join(a).join(format!("{ms}.tar.gz")), "x").unwrap();
        }
        std::fs::write(dir.join("dev/9.tar.gz.part"), "x").unwrap();
        std::fs::create_dir(dir.join("Bad Name")).unwrap();
        let got: Vec<_> = backups(&t.home).into_iter().map(|(ms, a, _)| (ms, a)).collect();
        assert_eq!(got, [(7, "dev".to_string()), (6, "main".into()), (5, "dev".into())]);
    }
}

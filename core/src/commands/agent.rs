//! `uran agent [name]`：在固定的 agent 容器 (`uran-agent`) 內開一個 session。
//!
//! 每個 agent (session 名稱) 有自己的資料夾 `<workspace>/<name>/` (容器內 `/workspace/<name>`)；
//! workspace 預設為 `~/uran-workspace`，可由 `uran config set workspace` 改變；
//! 所有 agent 在同一個容器，技術上看得到彼此的資料夾 (之後以 ACL 強化)。
//! 容器的網路、capability 定義在 `compose.yml` 的 `agent` service，由 `uran start` 啟動。

use std::ffi::OsString;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;

use super::{Context, daemon, services};
use crate::config::Config;
use crate::engine::Engine;
use crate::error::{Error, Result};
use crate::home::{self, create_dirs_nofollow};
use crate::lock::{self, Lock};
use crate::process;

pub const CONTAINER: &str = "uran-agent";
pub const DEFAULT_NAME: &str = "main";
/// 預設的 workspace：`~/uran-workspace`
pub const WORKSPACE_DIR: &str = "uran-workspace";
/// agent home (`~/.uran/agent/home`)：agent 可寫
const HOME_DIR: &str = "home";

/// agent 名稱：小寫英數與 `-`，英文字母開頭，最長 32 字元 (同時是資料夾名稱與稽核欄位)。
pub fn parse_name(name: &str) -> Result<&str> {
    let ok = (1..=32).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(name)
    } else {
        Err(Error::new(format!(
            "invalid agent name {name:?}: use a-z, 0-9 and '-', starting with a letter (max 32)"
        )))
    }
}

/// agent home 的位置 (不建立)。
pub fn agent_home_path(home: &home::Home) -> PathBuf {
    home.path(home::AGENT).join(HOME_DIR)
}

/// 不可做為 workspace 的系統目錄 (本身與底下)。
const SYSTEM_TREES: &[&str] = &[
    "/bin",
    "/boot",
    "/dev",
    "/etc",
    "/lib",
    "/lib32",
    "/lib64",
    "/libx32",
    "/nix",
    "/proc",
    "/root",
    "/run",
    "/sbin",
    "/snap",
    "/sys",
    "/usr",
    "/Applications",
    "/Library",
    "/System",
    "/cores",
    "/private/etc",
    "/private/var/root",
];
/// 只拒絕本身的目錄：底下可以是使用者的目錄 (例如外接磁碟 `/Volumes/x`、`/mnt/x`)。
const SYSTEM_ROOTS: &[&str] = &[
    "/home",
    "/media",
    "/mnt",
    "/opt",
    "/private",
    "/private/tmp",
    "/private/var",
    "/srv",
    "/tmp",
    "/Users",
    "/var",
    "/Volumes",
];

/// workspace 的位置 (不建立、不讀檔案系統以外的檢查)：`uran config set workspace` 的值，
/// 未設定時為 `$HOME` (解析 symlink 後) 底下的 `uran-workspace`。設定的值只做路徑格式檢查，其餘在 [`prepare_workspace`]。
pub fn workspace_path(cfg: &Config) -> Result<PathBuf> {
    match &cfg.workspace {
        Some(p) => {
            let p = PathBuf::from(p);
            check_workspace_syntax(&p).map_err(|e| configured(&p, e))?;
            Ok(p)
        }
        None => {
            let h = home::user_home()?;
            Ok(h.canonicalize()
                .map_err(|e| Error::io(h.display(), e))?
                .join(WORKSPACE_DIR))
        }
    }
}

/// 設定的 workspace 有誤時告訴使用者怎麼修 (例如手動改了 settings.toml)。
fn configured(path: &Path, e: Error) -> Error {
    Error::new(format!(
        "workspace {:?} in settings.toml is refused: {}; fix it with `uran config set workspace <absolute path> --yes` or `uran config unset workspace`",
        path.display().to_string(),
        e.0
    ))
}

/// 路徑本身：絕對路徑、已正規化 (沒有 `.`、`..`、`//`、結尾的 `/`)、不是 `/`、可放進掛載參數。
fn check_workspace_syntax(p: &Path) -> Result<()> {
    use std::path::Component;
    let bad = |why: &str| Err(Error::new(format!("{}: {why}", p.display())));
    if !p.is_absolute() {
        return bad("must be an absolute path");
    }
    // 只有一般的路徑段 (`Path::components` 會略過中間的 `.`，所以另外比對重組後的字串)
    let mut normal = 0;
    for c in p.components() {
        match c {
            Component::RootDir => {}
            Component::Normal(_) => normal += 1,
            _ => return bad("must not contain `.` or `..`"),
        }
    }
    let rebuilt: PathBuf = p.components().collect();
    if rebuilt.as_os_str() != p.as_os_str() {
        return bad(&format!("must be a normalized path (use {})", rebuilt.display()));
    }
    if normal == 0 {
        return bad("must not be the root directory");
    }
    home::check_mount_safe(p, "workspace")
}

/// `path` 在 `base` 底下或等於 `base`；不分大小寫 (macOS 預設的檔案系統不分大小寫)。
fn within(path: &Path, base: &Path) -> bool {
    let key = |c: std::path::Component| c.as_os_str().to_string_lossy().to_lowercase();
    let mut p = path.components();
    base.components().all(|b| p.next().is_some_and(|c| key(c) == key(b)))
}

/// 檢查 workspace (不建立)，回傳是否已存在。
///
/// - 路徑格式 ([`check_workspace_syntax`])
/// - 不是系統目錄、`$HOME` 本身或它的上層、`$HOME` 底下的隱藏目錄或 `~/Library` (agent 會寫入 `.ssh`、shell 設定等)
/// - 與資料目錄互不包含 (否則 agent 看得到秘密，或資料目錄被 agent 寫入)
/// - 每一層都不是 symlink (macOS 的 `/tmp`、`/var` 是 symlink：請用 `/private/...`)；不自動解析
/// - 上層目錄必須存在 (外接磁碟沒掛上時拒絕，不建立中間目錄)，擁有者為目前使用者或 root
/// - 已存在時必須是目前使用者擁有的目錄
pub fn check_workspace(dir: &Path, data_dir: &Path, user_home: &Path) -> Result<bool> {
    check_workspace_syntax(dir)?;
    let bad = |why: String| Err(Error::new(format!("{}: {why}", dir.display())));
    if SYSTEM_TREES.iter().any(|s| within(dir, Path::new(s))) || SYSTEM_ROOTS.iter().any(|s| within(Path::new(s), dir))
    {
        return bad("system directories cannot be the workspace".into());
    }
    let user_home = user_home
        .canonicalize()
        .map_err(|e| Error::io(user_home.display(), e))?;
    if within(&user_home, dir) {
        return bad("must not be your home directory or contain it".into());
    }
    if within(dir, &user_home) {
        let first = dir.components().nth(user_home.components().count());
        if first.is_some_and(|c| {
            let c = c.as_os_str().to_string_lossy();
            c.starts_with('.') || c.eq_ignore_ascii_case("Library")
        }) {
            return bad("must not be inside a hidden directory or ~/Library in your home".into());
        }
    }
    let data = data_dir.canonicalize().map_err(|e| Error::io(data_dir.display(), e))?;
    if within(dir, &data) || within(&data, dir) {
        return bad(format!(
            "overlaps the uran data directory {}; move one of them",
            data.display()
        ));
    }
    // 由上而下逐層檢查 (不跟隨 symlink)
    let mut cur = PathBuf::new();
    let count = dir.components().count();
    let mut exists = false;
    for (i, c) in dir.components().enumerate() {
        cur.push(c);
        let leaf = i + 1 == count;
        match std::fs::symlink_metadata(&cur) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && leaf => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return bad(format!(
                    "{} does not exist (is the disk mounted?); create it first, uran only creates the last directory",
                    cur.display()
                ));
            }
            Err(e) => return Err(Error::io(cur.display(), e)),
            Ok(m) if m.file_type().is_symlink() => {
                let real = cur
                    .canonicalize()
                    .map(|r| format!(" (use the real path {})", r.display()));
                let which = if leaf {
                    "it".to_string()
                } else {
                    cur.display().to_string()
                };
                return bad(format!(
                    "{which} is a symlink; symlinks are not followed{}",
                    real.unwrap_or_default()
                ));
            }
            Ok(m) if !m.file_type().is_dir() => {
                return bad(format!("{} must be a directory", cur.display()));
            }
            Ok(_) => exists = leaf,
        }
    }
    // 大小寫不同的別名 (不分大小寫的檔案系統) 也要用實際路徑，比對才準確
    let existing = if exists { dir } else { dir.parent().unwrap_or(dir) };
    let real = existing.canonicalize().map_err(|e| Error::io(existing.display(), e))?;
    if real != existing {
        return bad(format!(
            "use the real path ({} resolves to {})",
            existing.display(),
            real.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let uid = home::current_uid()?;
        if let Some(parent) = dir.parent() {
            let owner = std::fs::symlink_metadata(parent)
                .map_err(|e| Error::io(parent.display(), e))?
                .uid();
            if owner != uid && owner != 0 {
                return bad(format!("{} is owned by another user", parent.display()));
            }
        }
        if exists
            && std::fs::symlink_metadata(dir)
                .map_err(|e| Error::io(dir.display(), e))?
                .uid()
                != uid
        {
            return bad("not owned by the current user".into());
        }
    }
    Ok(exists)
}

/// 檢查 ([`check_workspace`]) 並建立 (只建最後一層) workspace，再建立根目錄的掛載點。
pub fn prepare_workspace(dir: &Path, data_dir: &Path, user_home: &Path) -> Result<PathBuf> {
    if !check_workspace(dir, data_dir, user_home)? {
        std::fs::create_dir(dir).map_err(|e| Error::io(dir.display(), e))?;
        // 建立與檢查之間被換掉時拒絕
        check_workspace(dir, data_dir, user_home)?;
    }
    prepare_mountpoints(dir)?;
    Ok(dir.to_path_buf())
}

/// workspace 根目錄的唯讀掛載點 (compose 的 `/workspace/CLAUDE.md` 等)：預先建立成一般檔案與目錄，
/// 不讓容器引擎在掛載時建立；已是 symlink 或型別不符時拒絕 (fail closed)。
pub fn prepare_mountpoints(workspace: &Path) -> Result<()> {
    for (name, dir) in [("CLAUDE.md", false), ("CLAUDE.local.md", false), (".claude", true)] {
        let p = workspace.join(name);
        match std::fs::symlink_metadata(&p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let res = if dir {
                    std::fs::create_dir(&p)
                } else {
                    std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&p)
                        .map(|_| ())
                };
                res.map_err(|e| Error::io(p.display(), e))?;
            }
            Err(e) => return Err(Error::io(p.display(), e)),
            Ok(m) if (dir && m.file_type().is_dir()) || (!dir && m.file_type().is_file()) => {}
            Ok(_) => {
                return Err(Error::new(format!(
                    "{}: must be a {} (not a symlink); remove it",
                    p.display(),
                    if dir { "directory" } else { "regular file" }
                )));
            }
        }
    }
    Ok(())
}

/// agent 的 Claude Code 狀態 (`~/.uran/agent/claude`：對話紀錄、登入狀態、plugin)：掛載為容器內的
/// `~/.claude` (agent 可寫)。不放在 agent home 裡：agent 不能把這個掛載來源換成 symlink (否則重建容器時
/// 引擎會跟著 symlink 把主機上的其他目錄以可寫掛進來)。
const CLAUDE_STATE_DIR: &str = "claude";

pub fn agent_claude_path(home: &home::Home) -> PathBuf {
    home.path(home::AGENT).join(CLAUDE_STATE_DIR)
}

/// agent home 與 Claude 狀態目錄；舊版放在 `home/.claude` 的狀態搬到 [`agent_claude_path`]；
/// 再準備掛載點 ([`prepare_claude_mountpoints`])。
pub fn prepare_agent_home(home: &home::Home) -> Result<PathBuf> {
    let root = home.path(home::AGENT);
    create_dirs_nofollow(&root, Path::new(HOME_DIR))?;
    migrate_claude_state(&root)?;
    create_dirs_nofollow(&root, Path::new(CLAUDE_STATE_DIR))?;
    prepare_claude_mountpoints(home)?;
    Ok(agent_home_path(home))
}

/// 舊版的 `home/.claude` (實際的目錄才搬；symlink 不跟隨，由 [`prepare_claude_mountpoints`] 換成空目錄)。
fn migrate_claude_state(root: &Path) -> Result<()> {
    let old = root.join(HOME_DIR).join(".claude");
    let new = root.join(CLAUDE_STATE_DIR);
    if std::fs::symlink_metadata(&new).is_ok() {
        return Ok(());
    }
    match std::fs::symlink_metadata(&old) {
        Ok(m) if m.file_type().is_dir() => {
            std::fs::rename(&old, &new).map_err(|e| Error::io(old.display(), e))?;
            eprintln!(
                "[uran] moved the agent's Claude state from {} to {}",
                old.display(),
                new.display()
            );
            Ok(())
        }
        _ => Ok(()),
    }
}

/// agent 可寫位置上的掛載點 (容器內的路徑由主機上的這些檔案與目錄決定)：
/// agent home 的 `.claude`，與狀態目錄裡唯讀掛載的 `settings.json`、`CLAUDE.md`、[`crate::claude::SUBDIRS`]。
/// 不存在就建立；是 symlink 或型別不符 (agent 在掛載失效時換掉的) 就移除後重建 (不跟隨 symlink)，並警告。
/// 檢查到 `compose up` 之間仍可能被換掉：建立容器後由 `services::verify_mounts` 再確認 (fail closed)。
pub fn prepare_claude_mountpoints(home: &home::Home) -> Result<()> {
    let state = agent_claude_path(home);
    let mut points = vec![(agent_home_path(home).join(".claude"), true)];
    for name in [crate::claude::SETTINGS, crate::claude::MEMORY] {
        points.push((state.join(name), false));
    }
    for sub in crate::claude::SUBDIRS {
        points.push((state.join(sub), true));
    }
    for (path, dir) in points {
        if ensure_mountpoint(&path, dir)? {
            eprintln!(
                "[uran] warning: {} was not a {} (replaced; it may have been changed by the agent)",
                path.display(),
                if dir { "directory" } else { "regular file" }
            );
        }
    }
    Ok(())
}

/// 掛載點 `path` 是一般檔案或目錄 (不跟隨 symlink)；型別不符時移除再建立，回傳是否換過。
pub fn ensure_mountpoint(path: &Path, dir: bool) -> Result<bool> {
    let create = || {
        if dir {
            std::fs::create_dir(path)
        } else {
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .map(|_| ())
        }
        .map_err(|e| Error::io(path.display(), e))
    };
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => create().map(|_| false),
        Err(e) => Err(Error::io(path.display(), e)),
        Ok(m) if (dir && m.file_type().is_dir()) || (!dir && m.file_type().is_file()) => Ok(false),
        Ok(_) => {
            crate::assets::remove_tree(path)?;
            create()?;
            Ok(true)
        }
    }
}

/// 容器內執行身分：與 agent home 的擁有者 (建立它的主機使用者) 相同，bind mount 才寫得進去。
/// 擁有者是 root 時拒絕：agent 不可以 root 執行。Podman 以 `compose.podman.yml` 的 keep-id 覆寫。
pub fn owner(path: &Path) -> Result<(u32, u32)> {
    let (uid, gid) = owner_ids(path)?;
    check_user(uid, gid).map_err(|e| Error::new(format!("{}: {e}", path.display())))
}

/// 擁有者的 uid、gid (不檢查；compose 變數用，實際啟動前由 [`prepare`] 以 [`owner`] 檢查)。
#[cfg(unix)]
pub fn owner_ids(path: &Path) -> Result<(u32, u32)> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path).map_err(|e| Error::io(path.display(), e))?;
    Ok((meta.uid(), meta.gid()))
}

#[cfg(not(unix))]
pub fn owner_ids(_: &Path) -> Result<(u32, u32)> {
    Ok((1000, 1000))
}

pub fn check_user(uid: u32, gid: u32) -> std::result::Result<(u32, u32), &'static str> {
    if uid == 0 || gid == 0 {
        Err("owned by root; run uran as a normal user (the agent must not run as root)")
    } else {
        Ok((uid, gid))
    }
}

/// oberon 的 mirror (`~/.uran/mirrors`)：oberon 可寫掛在 `/mirrors`，agent 唯讀掛在同一路徑 (alternates 兩邊都有效)。
pub fn mirrors_path(home: &home::Home) -> PathBuf {
    home.path(home::MIRRORS)
}

/// oberon-github 的 mirror (`~/.uran/mirrors-github`)：同上，掛在 `/mirrors-github`
pub fn github_mirrors_path(home: &home::Home) -> PathBuf {
    home.path(home::MIRRORS_GITHUB)
}

/// 主機端路徑都準備好 (workspace、agent home)；在第一次使用容器引擎之前呼叫 (compose 變數依此產生)。
/// 回傳解析後的 workspace 路徑。
pub fn prepare(ctx: &Context) -> Result<PathBuf> {
    // 手動修改的 agent.apt_packages：在建立資料夾、偵測容器引擎、建置之前拒絕
    ctx.cfg.agent.apt_packages_arg()?;
    let path = workspace_path(&ctx.cfg)?;
    let workspace =
        prepare_workspace(&path, &ctx.home.root, &home::user_home()?).map_err(|e| match ctx.cfg.workspace {
            Some(_) => configured(&path, e),
            None => e,
        })?;
    super::vm_files::prepare_mountpoints(&ctx.home, &workspace)?;
    owner(&prepare_agent_home(&ctx.home)?)?;
    // oberon 的 mirror (agent 唯讀掛載)：0700、非 symlink、擁有者為目前使用者
    home::ensure_private_dir(&mirrors_path(&ctx.home))?;
    home::ensure_private_dir(&github_mirrors_path(&ctx.home))?;
    // 交接的檔案 (agent 唯讀掛載)
    home::ensure_private_dir(&super::handoff::dir(&ctx.home))?;
    // 使用者上傳的檔案 (agent 唯讀掛載)
    super::uploads::ensure_dirs(&ctx.home, &ctx.cfg)?;
    // 給 agent 的機密檔案 (同上)
    super::env_secret_files::ensure_dirs(&ctx.home, &ctx.cfg)?;
    // 使用者層級的 Claude 設定 (唯讀掛載的來源)：第一次建立預設值；格式錯誤時拒絕啟動
    crate::claude::ensure(&ctx.home)?;
    // Agent 的 Tool 權限與 Environment 的 CLAUDE.md (唯讀掛載的來源)：不存在時建立預設值
    home::ensure_private_dir(&ctx.home.path(crate::claude::AGENTS_DIR))?;
    for name in ctx.cfg.agents.keys() {
        crate::claude::ensure_agent_settings(&ctx.home, name)?;
    }
    for env in crate::agents::environment_names(&ctx.cfg.environments) {
        crate::claude::ensure_environment_memory(&ctx.home, &env)?;
    }
    // 私有套件 registry 的憑證：缺少時 Portia 會拒絕啟動，先在這裡說明原因
    let missing = crate::assets::write_registry_credentials(&ctx.home, &ctx.cfg)?;
    if !missing.is_empty() {
        return Err(Error::new(format!(
            "a package registry needs its credential: run `uran secret set {}` (or remove it with `uran package upstream remove`)",
            missing.join("`, `uran secret set ")
        )));
    }
    // Portia 的 HTTPS 憑證：缺少或快到期時產生 (變更由 services.stamp 偵測，重建 portia)。
    // 在檢查憑證之後：重建不了 portia 時不先換掉 agent 信任的 CA
    crate::tls::ensure(&ctx.home, &crate::registry::host_names(&ctx.cfg.package.upstreams))?;
    Ok(workspace)
}

/// `uran agent` 省略名稱時的 Agent：`main`；沒有 `main` 而有 `default` (`uran start` 自動建立的) 時用它，不另外建立
fn default_name(cfg: &crate::config::Config) -> &'static str {
    if !cfg.agents.contains_key(DEFAULT_NAME) && cfg.agents.contains_key(DEFAULT_AGENT) {
        DEFAULT_AGENT
    } else {
        DEFAULT_NAME
    }
}

/// `uran agent [name] [--shell | --remote] [-- args]`。沒有設定的名稱自動建立 Agent (Default Environment、預設的 Tool 權限)。
pub fn run(ctx: &mut Context, name: Option<&str>, program: Program, args: &[OsString]) -> Result<ExitCode> {
    // 輸出導到檔案或 pipe 時不配置 TTY：pty 會把 stderr 混進 stdout，並把換行改成 CRLF
    let interactive = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if program == Program::Remote {
        check_remote(interactive, args)?;
        if !ctx.cfg.agent.remote_control {
            return Err(Error::new(
                "Remote Control is turned off for every agent (agent.remote_control = false); turn it on in the WebUI under Settings > Features, or with `uran config set agent.remote_control true --yes`",
            ));
        }
    }
    let name = parse_name(name.unwrap_or(default_name(&ctx.cfg)))?.to_string();
    // 手動修改的 agent.apt_packages：在存檔、建立資料夾、偵測容器引擎之前拒絕
    ctx.cfg.agent.apt_packages_arg()?;
    ensure_agent(ctx, &name)?;
    let mut workspace = prepare(ctx)?;
    let lock = Lock::wait_at(&ctx.path(lock::START_FILE), "another uran is starting services", 900)?;
    // 等鎖期間設定可能改變 (Agent 改名、刪除、移到別的 Environment)：以現在的設定開始
    if ctx.reload()? {
        workspace = prepare(ctx)?;
    }
    let env = environment_of(&ctx.cfg, &name)?;
    super::env_secret_files::sync_for(&ctx.home, &ctx.cfg, &env)?;
    // agent 可能把自己的資料夾換成 symlink：不跟隨 (fail closed)
    create_dirs_nofollow(&workspace, Path::new(&name))?;
    // --settings 帶入的 Tool 權限與 managed 設定的備援 (shell 也產生：之後的 claude 指令可以用)
    crate::claude::write_session_settings(&ctx.home, &ctx.cfg, &name)?;
    services::start_locked(ctx)?;
    services::ensure_environment(ctx, &env)?;
    let remote = program == Program::Remote;
    if remote {
        // 舊版的 daemon 不認得遠端 session (條款風險的檢查、停止留下的 server、閒置的判斷)
        if daemon::restart_if_changed(ctx, true)? {
            return Err(Error::new(
                "--remote needs the current core daemon; run it again when the running turns finish",
            ));
        }
        daemon::ensure_running(ctx)?;
    } else {
        services::ensure_daemon_or_warn(ctx);
    }
    services::warn_if_image_stale(ctx);
    super::update::warn(ctx);
    let secrets = super::env_secrets::values(&ctx.home, &ctx.cfg, &env)?;
    let sid = new_session_id();
    let kind = if remote {
        SessionKind::Remote
    } else {
        SessionKind::Agent
    };
    let session = Session::start(&ctx.path(home::STATE), &session_label(kind, &name, &sid, &env, None))?;
    drop(lock);
    let mut server = None;
    if remote {
        // daemon 沒有執行時，上次留下的 server 由這裡停止
        for w in sweep_remote_servers(ctx) {
            eprintln!("[uran] warning: {w}");
        }
        let state = ctx.path(home::STATE);
        server = Some(if ctx.cfg.agents.get(&name).is_some_and(|a| a.remote) {
            record_only_server(&state, &sid, &env, &name, 60)?
        } else {
            record_remote_server(&state, &sid, &env, &name)?
        });
        remote_notice(ctx);
    }
    // 使用者自己開的 session：設定的語言全部載入 (含會執行 repo 程式的 C#)
    let lsp = ctx.cfg.agent.lsp_languages(true);
    let plugins = crate::claude::installed_plugins(&ctx.home);
    let model = ctx.cfg.agents.get(&name).and_then(|a| a.model.clone());
    let status = process::status(&mut exec_command(
        ctx.engine()?,
        &Exec {
            env: &env,
            agent: &name,
            session: &sid,
            interactive,
            program,
            telemetry: ctx.cfg.agent.telemetry,
            lsp: &lsp,
            plugins: &plugins,
            model: model.as_deref(),
            secrets: &secrets,
        },
        args,
    ));
    // 容器引擎的 client 先結束時，server 會留在容器內；停不了的留著紀錄，由 daemon 再試
    if let Some(record) = server
        && !record.stop(ctx, &env, &sid)
    {
        eprintln!("[uran] warning: {}", still_running(&name, &env));
    }
    session.finish();
    let status = status?;
    Ok(match status.code() {
        Some(code) => ExitCode::from(code.clamp(0, 255) as u8),
        None => ExitCode::FAILURE,
    })
}

/// 記錄開了遠端控制的 Agent 的 server：同一個資料夾只能有一個。先寫自己的紀錄再看別人的，daemon 與終端機同時啟動時
/// 至少一邊會看到對方。`tries` 是每 100 ms 看一次的次數：daemon 每分鐘會試一次還沒登入或還沒確認的，幾秒就結束，終端機等它一下
pub(super) fn record_only_server(state: &Path, sid: &str, env: &str, name: &str, tries: u32) -> Result<ServerRecord> {
    let record = record_remote_server(state, sid, env, name)?;
    let taken = || remote_servers(state).map(|all| all.iter().any(|s| s.agent == name && s.id != sid && s.in_use()));
    for i in 0..tries {
        match taken() {
            Ok(false) => return Ok(record),
            Ok(true) if i + 1 < tries => std::thread::sleep(Duration::from_millis(100)),
            Ok(true) => {}
            Err(e) => {
                let _ = std::fs::remove_file(&record.path);
                return Err(e);
            }
        }
    }
    let _ = std::fs::remove_file(&record.path);
    Err(Error::new(format!(
        "Remote Control of {name} is already on (turned on in the WebUI): connect from the Claude app, or turn it off on the agent page first"
    )))
}

/// Agent 的 Environment；Agent 已不在設定中 (等鎖期間被刪除或改名) 時為錯誤
fn environment_of(cfg: &crate::config::Config, name: &str) -> Result<String> {
    cfg.agents
        .get(name)
        .map(|a| a.environment.clone())
        .ok_or_else(|| Error::new(format!("agent {name} was removed or renamed; run the command again")))
}

/// 沒有設定的 Agent：以預設值加入 `settings.toml` (Default Environment) 並建立預設的 Tool 權限
pub fn ensure_agent(ctx: &mut Context, name: &str) -> Result<()> {
    if ctx.cfg.agents.contains_key(name) {
        return Ok(());
    }
    if ctx.cfg.pending_migration.is_some() {
        return Err(Error::new(
            "confirm the pending settings migration first (uran config migrate)",
        ));
    }
    // 全域鎖內重讀：不覆蓋同時的其他變更 (別的指令可能剛建立同名的 Agent)
    let _lock = super::policy::lock_and_reload(ctx)?;
    if ctx.cfg.agents.contains_key(name) {
        return Ok(());
    }
    let mut cfg = ctx.cfg.clone();
    cfg.agents
        .insert(name.to_string(), crate::agents::AgentEntry::default());
    cfg.check()?;
    cfg.save(&ctx.home)?;
    ctx.cfg = cfg;
    crate::claude::ensure_agent_settings(&ctx.home, name)?;
    super::policy::audit(ctx, serde_json::json!({"key": "agents", "op": "create", "agent": name}));
    eprintln!("[uran] created agent {name} (environment default)");
    Ok(())
}

/// 沒有任何 Agent 時建立的 Agent 名稱
pub const DEFAULT_AGENT: &str = "default";

/// 沒有任何 Agent 時加入 `default` (Environment `default`，模式：對話＋指揮 (只有自己)，其他為預設)。
/// 呼叫端持有全域鎖並已重讀設定；有等待確認的遷移時不建立。回傳是否加入 (之後由呼叫端稽核、存檔)
pub fn add_default_agent(cfg: &mut crate::config::Config) -> bool {
    if !cfg.agents.is_empty() || cfg.pending_migration.is_some() {
        return false;
    }
    cfg.agents.insert(
        DEFAULT_AGENT.to_string(),
        crate::agents::AgentEntry {
            modes: vec![crate::agents::MODE_COORDINATE.to_string()],
            ..Default::default()
        },
    );
    true
}

/// `default` Agent 建立時的稽核欄位
pub fn default_agent_audit() -> serde_json::Value {
    serde_json::json!({"key": "agents", "op": "create", "agent": DEFAULT_AGENT,
                       "modes": [crate::agents::MODE_COORDINATE], "reason": "no agents"})
}

/// `uran start`：沒有任何 Agent 時建立 `default` ([`add_default_agent`])，稽核 `agents` `create`
pub fn ensure_default_agent(ctx: &mut Context) -> Result<()> {
    // 設定本身有錯時不建立，留給後面的檢查回報原本的錯誤 (含修正方式)
    if !ctx.cfg.agents.is_empty() || ctx.cfg.pending_migration.is_some() || ctx.cfg.check_savable().is_err() {
        return Ok(());
    }
    let _lock = super::policy::lock_and_reload(ctx)?;
    let mut cfg = ctx.cfg.clone();
    if !add_default_agent(&mut cfg) {
        return Ok(());
    }
    cfg.check()?;
    cfg.save(&ctx.home)?;
    ctx.cfg = cfg;
    crate::claude::ensure_agent_settings(&ctx.home, DEFAULT_AGENT)?;
    super::policy::audit(ctx, default_agent_audit());
    eprintln!("[uran] created agent {DEFAULT_AGENT} (no agents were set up; environment default, chat and coordinate)");
    Ok(())
}

/// 刪除 Agent 前的檢查：有執行中的 session、Auto 開啟、claim 中或指定給它的任務時拒絕 (先結束、停止或轉移)
pub fn check_removable(
    home: &crate::home::Home,
    cfg: &crate::config::Config,
    store: &crate::tasks::Store,
    name: &str,
) -> Result<()> {
    if !cfg.agents.contains_key(name) {
        return Err(Error::new(format!("no agent {name}")));
    }
    check_idle(home, name)?;
    if let Some(id) = store.claimed_by(name)?.first() {
        return Err(Error::new(format!(
            "{name} holds task {id}; finish or transfer it first"
        )));
    }
    if let Some(t) = store
        .list(false)?
        .into_iter()
        .find(|t| t.assignee.as_deref() == Some(name) && t.status == crate::tasks::Status::Queued)
    {
        return Err(Error::new(format!(
            "task {} is assigned to {name}; cancel it or assign it to another agent first",
            t.id
        )));
    }
    Ok(())
}

/// 刪除 Agent：設定 (`[agents.<名稱>]`、分派順序) 與 Tool 權限 (`~/.uran/agents/<名稱>/`)。
/// 它等待中與已核准未使用的核准 (含轉移給它的) 先失效：核准頁不再列出、核准後也不生效，
/// 之後建立的同名 Agent 也不能用掉 (失效失敗時不刪除，fail closed)。
/// 新的設定不合格時什麼都不動；對話在存檔成功後才封存 (不能復原)，封存失敗時還原設定。
/// workspace 的資料夾 (含 CLAUDE.md) 保留，同名的 Agent 之後可以再建立
pub fn remove_agent(
    home: &crate::home::Home,
    cfg: &mut crate::config::Config,
    store: &crate::tasks::Store,
    name: &str,
    actor: &str,
) -> Result<()> {
    let mut next = cfg.clone();
    next.agents.remove(name);
    // 指揮它的 Agent 不再指揮它
    for a in next.agents.values_mut() {
        a.coordinates.retain(|n| n != name);
        a.handoff_to.retain(|n| n != name);
    }
    // 之後建立的同名 Agent 要重新允許其他主機指揮
    for h in next.hosts.values_mut() {
        h.directs.retain(|n| n != name);
    }
    next.check()?;
    store.revoke_agent_approvals(name, actor)?;
    next.save(home)?;
    // WebUI 的對話：回合已結束 (有 session 時已拒絕)，全部結束
    if let Err(e) = store
        .clear_ended_assignee(name)
        .and_then(|()| store.chats_close_agent(name))
        .and_then(|_| store.schedules_pause_agent(name, "its agent was deleted"))
        .and_then(|()| store.handoffs_forget(name))
        .and_then(|()| store.lessons_forget(name))
    {
        cfg.save(home)?;
        return Err(e);
    }
    *cfg = next;
    crate::assets::remove_tree(&home.path(crate::claude::AGENTS_DIR).join(name))
}

/// `uran agent <名稱>` 要改的設定 (`None` 為不改)
pub struct AgentSet<'a> {
    pub model: Option<&'a str>,
    pub permission_mode: Option<&'a str>,
    pub coordinate: Option<&'a str>,
    /// 可以使用的 MCP Server (逗號分隔)
    pub mcp: Option<&'a str>,
    pub modes: Option<&'a str>,
    pub thread_depth: Option<u8>,
    pub effort: Option<&'a str>,
    pub parallel: Option<u8>,
    pub subagent_model: Option<&'a str>,
    /// 自動壓縮開著
    pub compact: Option<bool>,
    pub pending_approvals: Option<u8>,
    pub pending_per_action: Option<u8>,
    /// 確認提高等待中的核准上限
    pub yes: bool,
}

/// `--modes`：逗號分隔，`chat` 一律開 (略過)；其餘原樣交給設定的檢查 (大小寫、空白不同都拒絕)
fn mode_list(s: &str) -> Vec<String> {
    name_list(s).into_iter().filter(|m| m != "chat").collect()
}

/// 逗號分隔的 Agent 名稱 (空的略過；空字串為清除)
fn name_list(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(str::to_string)
        .collect()
}

/// `uran agent <名稱> --model <模型>`、`--permission-mode <mode>`、`--coordinate <Agent,…|*>`、`--mcp <Server,…>`、`--modes <模式,…>`、
/// `--thread-depth <N>`、`--effort <值|default>`、`--parallel <N>`、`--subagent-model <模型|default>`、`--compact <on|off>`、
/// `--pending-approvals <N>`、`--pending-per-action <N>` (提高時要 `--yes`)：沒有設定的 Agent 以預設值建立；設定經
/// [`crate::config::Config::check`] (模型名稱、permission mode、模式、指揮的 Agent、層數、effort) 後才存檔，並寫稽核。
/// 開了新的模式、多了可指揮的 Agent (含 `*`)、多了可用的 MCP Server、層數變大、permission mode 變寬記 `loosening`
pub fn set_cli(ctx: &mut Context, name: &str, set: AgentSet<'_>) -> Result<()> {
    let AgentSet {
        model,
        permission_mode,
        coordinate,
        mcp,
        modes,
        thread_depth,
        effort,
        parallel,
        subagent_model,
        compact,
        pending_approvals,
        pending_per_action,
        yes,
    } = set;
    if yes && pending_approvals.is_none() && pending_per_action.is_none() {
        return Err(Error::new(
            "--yes only confirms --pending-approvals and --pending-per-action",
        ));
    }
    let name = parse_name(name)?.to_string();
    let apply = |cfg: &mut crate::config::Config| -> Result<bool> {
        let entry = cfg
            .agents
            .get_mut(&name)
            .ok_or_else(|| Error::new(format!("no agent {name}")))?;
        if let Some(m) = model {
            entry.model = (m != "default").then(|| m.to_string());
        }
        let mode_before = entry.permission_mode.clone();
        if let Some(p) = permission_mode {
            entry.permission_mode = (p != "inherit").then(|| p.to_string());
        }
        let loosening = crate::agents::permission_mode_rank(entry.permission_mode.as_deref())
            > crate::agents::permission_mode_rank(mode_before.as_deref());
        let before = entry.clone();
        if let Some(c) = coordinate {
            entry.coordinates = name_list(c);
        }
        if let Some(m) = mcp {
            entry.mcp = name_list(m);
        }
        if let Some(m) = modes {
            entry.modes = mode_list(m);
        }
        if let Some(d) = thread_depth {
            entry.thread_depth = d;
        }
        if let Some(e) = effort {
            entry.effort = (e != "default").then(|| e.to_string());
        }
        if let Some(n) = parallel {
            entry.parallel = n;
        }
        if let Some(m) = subagent_model {
            entry.subagent_model = (m != "default").then(|| m.to_string());
        }
        if let Some(on) = compact {
            entry.compact = (!on).then_some(0);
        }
        if let Some(n) = pending_approvals {
            entry.pending_approvals = Some(n);
        }
        if let Some(n) = pending_per_action {
            entry.pending_per_action = Some(n);
        }
        let more_pending = before.pending_loosens(entry);
        let loosening = loosening || before.modes_loosen(entry) || before.mcp_loosens(entry) || more_pending;
        cfg.check()?;
        if more_pending && !yes {
            return Err(Error::new(format!(
                "raising the limit on waiting approvals of {name} loosens its restrictions (more requests can pile up and hide important ones); add --yes to confirm"
            )));
        }
        Ok(loosening)
    };
    // 新的 Agent：值不合格時不建立 (先套用在複製的設定上檢查)
    if !ctx.cfg.agents.contains_key(&name) {
        let mut probe = ctx.cfg.clone();
        probe.agents.entry(name.clone()).or_default();
        apply(&mut probe)?;
    }
    // ensure_agent 自己取全域鎖 (不可重入)：先建立，再取鎖重讀
    ensure_agent(ctx, &name)?;
    let _lock = super::policy::lock_and_reload(ctx)?;
    let mut cfg = ctx.cfg.clone();
    let loosening = apply(&mut cfg)?;
    let after = cfg.agents[&name].clone();
    let (m, p, c) = (
        after.model.clone(),
        after.permission_mode.clone(),
        after.coordinates.clone(),
    );
    cfg.save(&ctx.home)?;
    ctx.cfg = cfg;
    super::policy::audit(
        ctx,
        serde_json::json!({"key": "agents", "op": "set", "agent": name, "model": m, "permission_mode": p,
                           "coordinates": c, "mcp": after.mcp, "modes": after.modes, "thread_depth": after.thread_depth,
                           "effort": after.effort, "parallel": after.parallel,
                           "subagent_model": after.subagent_model, "compact": after.compact,
                           "pending_approvals": after.pending_approvals, "pending_per_action": after.pending_per_action,
                           "loosening": loosening}),
    );
    let list = |v: &[String], none: &str| if v.is_empty() { none.to_string() } else { v.join(", ") };
    let mut shown = vec!["chat".to_string()];
    shown.extend(after.modes.iter().cloned());
    println!(
        "agent {name}: modes {}, model {}, effort {}, permission mode {}, coordinates {}, MCP servers {}, thread depth {}, \
         parallel tasks {}, subagent model {}, auto compact {}, waiting approvals {} ({} per operation) \
         (applies to the next session)",
        shown.join(", "),
        m.as_deref().unwrap_or("default"),
        after.effort.as_deref().unwrap_or("default"),
        p.as_deref().unwrap_or("inherit"),
        list(&c, "only itself"),
        list(&after.mcp, "none"),
        after.thread_depth,
        after.parallel,
        after.subagent_model.as_deref().unwrap_or("default"),
        if after.compact == Some(0) { "off" } else { "on" },
        after.pending_limits().0,
        after.pending_limits().1
    );
    Ok(())
}

/// `uran agent <名稱> --remove`
pub fn remove_cli(ctx: &mut Context, name: &str) -> Result<()> {
    let name = parse_name(name)?.to_string();
    let _lock = super::policy::lock_and_reload(ctx)?;
    let store = crate::tasks::Store::open(&ctx.home)?;
    check_removable(&ctx.home, &ctx.cfg, &store, &name)?;
    let mut cfg = ctx.cfg.clone();
    remove_agent(&ctx.home, &mut cfg, &store, &name, "cli")?;
    ctx.cfg = cfg;
    super::policy::audit(ctx, serde_json::json!({"key": "agents", "op": "remove", "agent": name}));
    if super::vm_files::is_placed(&ctx.home, &name)? {
        println!("removed agent {name}; its files stay in the VM (uran agent {name} --files mac brings them back)");
    } else {
        println!("removed agent {name}; its folder in the workspace is kept");
    }
    Ok(())
}

/// 改名前的檢查：閒置 (沒有 session、Auto 關閉、沒有 claim 中的任務與待核准) 且新名稱沒有被使用
pub fn check_renamable(
    home: &crate::home::Home,
    cfg: &crate::config::Config,
    store: &crate::tasks::Store,
    old: &str,
    new: &str,
) -> Result<()> {
    parse_name(new)?;
    if old == new {
        return Err(Error::new("the new name is the same as the old one"));
    }
    if !cfg.agents.contains_key(old) {
        return Err(Error::new(format!("no agent {old}")));
    }
    if cfg.agents.contains_key(new) {
        return Err(Error::new(format!("agent {new} already exists")));
    }
    check_idle(home, old)?;
    // 沒有搬的資料夾：mirror 的 worktree、對話都記著 `/workspace/<名稱>`，volume 裡的也要跟著改
    if cfg.agents[old].files == crate::agents::Files::Vm || super::vm_files::is_placed(home, old)? {
        return Err(Error::new(format!(
            "the files of {old} are in the VM; move them back first (uran agent {old} --files mac), then rename it"
        )));
    }
    if super::vm_files::is_placed(home, new)? {
        return Err(Error::new(format!(
            "the files of a removed agent named {new} are still in the VM; bring them back first (uran agent {new} --files mac)"
        )));
    }
    if let Some(id) = store.claimed_by(old)?.first() {
        return Err(Error::new(format!(
            "{old} holds task {id}; finish or transfer it first"
        )));
    }
    // 轉移給它的待核准 (detail 是目標 Agent)：核准後會交給已不存在的名稱
    if let Some(a) = store
        .approvals(false)?
        .iter()
        .find(|a| a.agent == old || (a.action == super::daemon::TRANSFER_ACTION && a.detail == old))
    {
        return Err(Error::new(format!(
            "{old} has pending approval {}; decide it first",
            a.id
        )));
    }
    if store.has_agent_rows(new)? {
        return Err(Error::new(format!(
            "tasks data of a removed agent named {new} remains (repos); choose another name"
        )));
    }
    // 目的地已存在 (例如刪除過的同名 Agent，資料夾會保留)：先拒絕，稽核與改名都不開始
    for (from, to) in rename_dirs(home, cfg, old, new)? {
        if from.symlink_metadata().is_ok() && to.symlink_metadata().is_ok() {
            return Err(Error::new(format!(
                "{} already exists; move it away or choose another name",
                to.display()
            )));
        }
    }
    Ok(())
}

/// 搬移一個目錄 (存在時)：來源必須是真的目錄 (不是 symlink)，目的地不可存在。
/// 目的地在檢查後才出現 (例如 agent 放上的 symlink) 時 rename(2) 失敗 (ENOTDIR、ENOTEMPTY)，碰不到它指向的地方
fn move_dir(from: &Path, to: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(from) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(Error::io(from.display(), e)),
        Ok(m) if !m.file_type().is_dir() => {
            return Err(Error::new(format!("{}: must be a directory", from.display())));
        }
        Ok(_) => {}
    }
    match std::fs::symlink_metadata(to) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(Error::io(to.display(), e)),
        Ok(_) => return Err(Error::new(format!("{} already exists", to.display()))),
    }
    std::fs::rename(from, to).map_err(|e| Error::io(from.display(), e))?;
    Ok(true)
}

/// 改名要搬移的資料夾 (從, 到)：workspace 的資料夾與 Tool 權限
fn rename_dirs(
    home: &crate::home::Home,
    cfg: &crate::config::Config,
    old: &str,
    new: &str,
) -> Result<[(PathBuf, PathBuf); 2]> {
    let ws = workspace_path(cfg)?;
    let tools = home.path(crate::claude::AGENTS_DIR);
    Ok([(ws.join(old), ws.join(new)), (tools.join(old), tools.join(new))])
}

/// Agent 改名 (呼叫端已持有全域鎖並通過 [`check_renamable`])：搬移 workspace 的資料夾與 Tool 權限，
/// 改寫設定 (`[agents]`、分派順序) 與 Task List (repo 登記、指定給它的未結束任務)。
/// 任一步失敗時還原已搬移的資料夾；已結束的任務、稽核與 Claude 的對話紀錄維持舊名
pub fn rename_agent(
    home: &crate::home::Home,
    cfg: &mut crate::config::Config,
    store: &crate::tasks::Store,
    old: &str,
    new: &str,
    actor: &str,
) -> Result<()> {
    let moves = rename_dirs(home, cfg, old, new)?;
    let mut done: Vec<(&Path, &Path)> = Vec::new();
    let undo = |done: &[(&Path, &Path)]| {
        for (from, to) in done.iter().rev() {
            let _ = std::fs::rename(to, from);
        }
    };
    for (from, to) in &moves {
        match move_dir(from, to) {
            Ok(true) => done.push((from, to)),
            Ok(false) => {}
            Err(e) => {
                undo(&done);
                return Err(e);
            }
        }
    }
    let mut next = cfg.clone();
    let Some(entry) = next.agents.remove(old) else {
        undo(&done);
        return Err(Error::new(format!("no agent {old}")));
    };
    next.agents.insert(new.to_string(), entry);
    for n in next
        .agents
        .values_mut()
        .flat_map(|a| a.coordinates.iter_mut().chain(a.handoff_to.iter_mut()))
        .chain(next.hosts.values_mut().flat_map(|h| h.directs.iter_mut()))
        .chain(next.tool_scan.rules.values_mut().flat_map(|r| r.agents.iter_mut()))
        .filter(|n| *n == old)
    {
        *n = new.to_string();
    }
    if let Err(e) = next.check().and_then(|()| next.save(home)) {
        undo(&done);
        return Err(e);
    }
    // Task List 失敗時復原設定與目錄 (不留下設定是新名稱、任務還是舊名稱的狀態)。
    // WebUI 的對話接續的是舊名的 workspace 與 claude 的 session：最後才全部結束 (不能復原，改名失敗時不可先封存)
    // 還沒讀入的稽核是舊名：先讀，關係圖才跟著改名
    if let Err(e) = store.talks_read(&home.root.join(crate::audit::HOST_DIR)) {
        eprintln!("relationship map: {}", crate::sanitize::terminal_safe(&e.0));
    }
    let renamed = store.rename_agent(old, new, actor).and_then(|()| {
        store.chats_close_agent(old).map(drop).inspect_err(|_| {
            let _ = store.rename_agent(new, old, actor);
        })
    });
    if let Err(e) = renamed {
        let _ = cfg.save(home);
        undo(&done);
        return Err(e);
    }
    *cfg = next;
    super::host_follow::renamed(home, super::host_follow::Renamed::Agent, old, new);
    Ok(())
}

/// `uran agent <名稱> --rename <新名稱>`
pub fn rename_cli(ctx: &mut Context, old: &str, new: &str) -> Result<()> {
    let old = parse_name(old)?.to_string();
    let _lock = super::policy::lock_and_reload(ctx)?;
    let store = crate::tasks::Store::open(&ctx.home)?;
    check_renamable(&ctx.home, &ctx.cfg, &store, &old, new)?;
    let mut cfg = ctx.cfg.clone();
    rename_agent(&ctx.home, &mut cfg, &store, &old, new, "cli")?;
    ctx.cfg = cfg;
    super::policy::audit(
        ctx,
        serde_json::json!({"key": "agents", "op": "rename", "agent": old, "value": new}),
    );
    println!("renamed agent {old} to {new}");
    Ok(())
}

/// 在容器內執行的程式
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    /// claude 的 session
    Claude,
    /// bash 或使用者的指令
    Shell,
    /// `claude remote-control`：從 Claude app、claude.ai/code 開 session 的 server
    Remote,
}

/// 使用者參數有沒有 `flag` (`--flag x` 或 `--flag=x`)
fn has_flag(args: &[OsString], flag: &str) -> bool {
    // 以 bytes 比對：值不是 UTF-8 的 `--flag=<路徑>` 也算
    args.iter().any(|a| {
        a.as_encoded_bytes()
            .strip_prefix(flag.as_bytes())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(b"="))
    })
}

/// 同時的遠端 session 上限 (Claude Code 預設 32)：同一個 Agent 的 session 共用資料夾，會互相改到檔案
const REMOTE_CAPACITY: &str = "4";

/// `--remote` 的前置檢查 (啟動任何容器之前)：第一次的確認要終端機；`--settings` 只能是 Agent 的 Tool 權限
fn check_remote(interactive: bool, args: &[OsString]) -> Result<()> {
    if has_flag(args, "--settings") {
        return Err(Error::new(
            "--remote always uses the agent's tool permissions; --settings is not allowed here",
        ));
    }
    if !interactive {
        return Err(Error::new(
            "--remote needs a terminal (Claude Code asks to trust the folder and to enable Remote Control the first time)",
        ));
    }
    Ok(())
}

/// 改用 claude.ai 帳號 (有設定 API key 或 OAuth token 時) 與對話存放位置的提示
fn remote_notice(ctx: &Context) {
    let set = |name| matches!(crate::secrets::get(&ctx.home, name), Ok(Some(v)) if !v.trim().is_empty());
    if set("anthropic-api-key") || set("claude-oauth-token") {
        eprintln!(
            "[uran] Remote Control uses the claude.ai account from /login, not the anthropic-api-key or claude-oauth-token secret"
        );
    }
    eprintln!("[uran] conversations opened from the Claude app are stored on Anthropic's servers");
}

/// `claude remote-control` 的參數：Agent 的 Tool 權限，其他沒有指定時用 uran 的預設
fn remote_args(agent: &str, user: &[OsString]) -> Vec<OsString> {
    let mut a: Vec<OsString> = vec!["remote-control".into(), "--settings".into(), settings_arg(agent).into()];
    let has = |f| has_flag(user, f);
    // 接回既有的 session 時，Claude Code 不接受 --spawn、--capacity
    let resume = has("--continue") || has("-c") || has("--session-id");
    if !resume && !has("--spawn") {
        a.extend(["--spawn".into(), "same-dir".into()]);
    }
    let single =
        user.iter().any(|x| x == "--spawn=session") || user.windows(2).any(|w| w[0] == "--spawn" && w[1] == "session");
    if !resume && !single && !has("--capacity") {
        a.extend(["--capacity".into(), REMOTE_CAPACITY.into()]);
    }
    if !has("--name") && !has("--remote-control-session-name-prefix") {
        a.extend(["--remote-control-session-name-prefix".into(), agent.into()]);
    }
    a.extend(user.iter().cloned());
    a
}

/// server 不收 `--plugin-dir`、`--model`：以環境變數交給它開的 session
fn remote_env(x: &Exec<'_>) -> Vec<String> {
    let dirs: Vec<String> = lsp_args(x.lsp)
        .into_iter()
        .chain(crate::claude::plugin_args(x.plugins))
        .filter(|a| a != "--plugin-dir")
        .collect();
    // 中斷的回合 (容器停止、斷線) 接回後不自動重跑：碰到誘餌檔而停止的回合，解鎖後會再讀一次又被鎖住。
    // 中斷的 tool 呼叫留在紀錄中，否則接回後的 agent 以為自己沒有執行過
    let mut env = vec![
        "CLAUDE_CODE_RESUME_INTERRUPTED_TURN=0".to_string(),
        "CLAUDE_CODE_RESUME_SHOWS_CUT_OFF_CALLS=1".to_string(),
    ];
    if !dirs.is_empty() {
        env.push(format!("CLAUDE_CODE_PLUGIN_DIRS={}", dirs.join(":")));
    }
    if let [_, model] = model_args(x.model, &[]).as_slice() {
        env.push(format!("ANTHROPIC_MODEL={model}"));
    }
    env
}

/// 執行中的 `uran agent --remote`：`state/remote/<session id>`，內容為 `<Environment> <Agent>`，uran 執行期間
/// 持有它的檔案鎖 (結束時由 kernel 釋放；不看 pid 與時間，時鐘調整、pid 重用時不會停到使用中的 server)。
/// 關掉終端機或 `kill` uran 時，容器內的 server 不會跟著結束，仍可從 Claude app 操作；session 紀錄 (`state/sessions`)
/// 會被任何人清除，所以另外記，由 [`sweep_remote_servers`] 停止
const REMOTE_DIR: &str = "remote";
/// 等容器引擎停止 server 的上限 ([`STOP_SCRIPT`] 最多等 5 秒才強制結束)
const STOP_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 20 });

/// uran 結束後，紀錄至少留這麼久才刪除：容器引擎的 client 可能比 uran 晚結束，之後才啟動 server
const REMOTE_GRACE: Duration = Duration::from_secs(60);

/// 停止環境變數 `URAN_SESSION` 為 `$1` 的程序 (server 與它開的 session)：TERM，5 秒後 KILL；還有剩時失敗。
/// `uran-bg` 的背景程式 (`URAN_BG`) 留著，與其他 session 結束時相同。讀不到環境變數的 remote-control 可能就是它，也算失敗
const STOP_SCRIPT: &str = r#"
find_all() {
  for p in /proc/[0-9]*; do
    grep -qzx "URAN_SESSION=$1" "$p/environ" 2>/dev/null || continue
    grep -qz '^URAN_BG=.' "$p/environ" 2>/dev/null || echo "${p#/proc/}"
  done
}
for i in 0 1 2 3 4 5 6; do
  pids=$(find_all "$1")
  if [ -z "$pids" ]; then
    for p in /proc/[0-9]*; do
      grep -qzx 'remote-control' "$p/cmdline" 2>/dev/null || continue
      grep -qz '' "$p/environ" 2>/dev/null
      [ $? -lt 2 ] || exit 1
    done
    exit 0
  fi
  case $i in 0) kill -TERM $pids ;; 5) kill -KILL $pids ;; esac 2>/dev/null
  sleep 1
done
exit 1
"#;

/// 改名、刪除之前：沒有執行中的 session，也沒有還沒停止的 Remote Control server (終端機已關、仍可從 Claude app 操作)
fn check_idle(home: &crate::home::Home, name: &str) -> Result<()> {
    let state = home.path(crate::home::STATE);
    let sessions = live_session_list(&state).iter().filter(|s| s.agent == name).count();
    if sessions > 0 {
        return Err(Error::new(format!("{name} has {sessions} session(s); exit them first")));
    }
    if remote_servers(&state)?.iter().any(|s| s.agent == name) {
        return Err(Error::new(format!(
            "the Remote Control server of {name} is on or still stopping; turn off Remote Control on its agent page, then try again in a minute (uran start if the core daemon is not running)"
        )));
    }
    Ok(())
}

pub(super) fn record_remote_server(state: &Path, sid: &str, env: &str, agent: &str) -> Result<ServerRecord> {
    let path = create_dirs_nofollow(state, Path::new(REMOTE_DIR))?.join(sid);
    home::write_atomic(&path, format!("{env} {agent}\n").as_bytes())?;
    let io = |e| Error::io(path.display(), e);
    let lock = std::fs::File::open(&path).map_err(io)?;
    lock.lock().map_err(io)?;
    Ok(ServerRecord { path, _lock: lock })
}

/// 這個程序啟動的 server 的紀錄；drop 時只釋放鎖，檔案留給 [`sweep_remote_servers`]
pub(super) struct ServerRecord {
    path: PathBuf,
    _lock: std::fs::File,
}

impl ServerRecord {
    /// 停止 server 並刪除紀錄；停不了的留著紀錄，由 [`sweep_remote_servers`] 再試
    pub(super) fn stop(self, ctx: &Context, env: &str, sid: &str) -> bool {
        let stopped = stop_remote_server(ctx, env, sid);
        if stopped {
            let _ = std::fs::remove_file(&self.path);
        }
        stopped
    }
}

/// `state/remote` 的一筆紀錄
#[derive(Debug, PartialEq, Eq)]
pub(super) struct RemoteServer {
    file: PathBuf,
    pub id: String,
    environment: String,
    pub agent: String,
}

impl RemoteServer {
    /// 啟動它的 uran 還在執行；查不到時當作還在 (不停止使用中的 server)
    fn owned(&self) -> bool {
        match std::fs::File::open(&self.file).map(|f| f.try_lock_shared()) {
            Ok(Ok(())) => false,
            Ok(Err(_)) => true,
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        }
    }

    /// 紀錄寫入後的時間；不明 (含時鐘往回調) 時為 `None`
    fn age(&self) -> Option<Duration> {
        std::fs::metadata(&self.file).ok()?.modified().ok()?.elapsed().ok()
    }

    /// 剛寫入、可能還沒取得鎖 ([`record_remote_server`])：不當成沒有人用
    fn starting(&self) -> bool {
        self.age().is_some_and(|age| age < Duration::from_secs(5))
    }

    /// 使用中，或剛寫入
    pub(super) fn in_use(&self) -> bool {
        self.owned() || self.starting()
    }

    /// 紀錄已超過 [`REMOTE_GRACE`]；時間不明時為 `false`
    fn settled(&self) -> bool {
        self.age().is_some_and(|age| age > REMOTE_GRACE)
    }
}

/// 還沒確認停止的 server (含 uran 已結束、還留在容器內的)；格式不符的紀錄刪除，讀不到時為錯誤
pub(super) fn remote_servers(state: &Path) -> Result<Vec<RemoteServer>> {
    let missing = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    let dir = state.join(REMOTE_DIR);
    let entries = match std::fs::read_dir(&dir) {
        Ok(x) => x,
        Err(e) if missing(&e) => return Ok(Vec::new()),
        Err(e) => return Err(Error::io(dir.display(), e)),
    };
    let mut out = Vec::new();
    for e in entries {
        let e = e.map_err(|e| Error::io(dir.display(), e))?;
        let (file, name) = (e.path(), e.file_name());
        // write_atomic 寫到一半的暫存檔不是紀錄
        let Some(sid) = name.to_str().filter(|n| valid_session(n)) else {
            continue;
        };
        let text = match std::fs::read(&file) {
            Ok(x) => String::from_utf8_lossy(&x).into_owned(),
            // 剛停止而刪除
            Err(e) if missing(&e) => continue,
            Err(e) => return Err(Error::io(file.display(), e)),
        };
        let fields: Vec<&str> = text.trim_end().split(' ').collect();
        match fields[..] {
            [env, agent] if crate::agents::valid_name(env) && parse_name(agent).is_ok() => {
                out.push(RemoteServer {
                    id: sid.to_string(),
                    environment: env.to_string(),
                    agent: agent.to_string(),
                    file,
                });
            }
            _ => {
                let _ = std::fs::remove_file(&file);
            }
        }
    }
    Ok(out)
}

/// 停止 uran 已結束、仍留在容器內的 Remote Control server (daemon 定期執行；`--remote` 開始前也執行)。回傳停不了的說明
pub(super) fn sweep_remote_servers(ctx: &Context) -> Vec<String> {
    let servers = match remote_servers(&ctx.path(home::STATE)) {
        Ok(s) => s,
        Err(e) => return vec![format!("cannot read the Remote Control records: {e}")],
    };
    let mut failed = Vec::new();
    for s in servers {
        if s.owned() || s.starting() {
            continue;
        }
        if stop_remote_server(ctx, &s.environment, &s.id) {
            if s.settled() {
                let _ = std::fs::remove_file(s.file);
            }
        } else {
            failed.push(still_running(&s.agent, &s.environment));
        }
    }
    failed
}

/// 總開關 (`agent.remote_control`) 關閉：停止所有 server，含終端機的 `--remote` (那個 uran 會隨之結束並清掉紀錄)
pub(super) fn stop_remote_servers(ctx: &Context) {
    let servers = match remote_servers(&ctx.path(home::STATE)) {
        Ok(s) => s,
        Err(e) => return dlog!("cannot read the Remote Control records: {e}"),
    };
    for s in servers.iter().filter(|s| !s.starting()) {
        if !stop_remote_server(ctx, &s.environment, &s.id) {
            dlog!("{}", still_running(&s.agent, &s.environment));
        }
    }
}

/// 停止 daemon 而不停容器的指令 (設定改變，下次 `uran start` 才套用)：先停止留下的 server；還有 server 時提醒，
/// daemon 沒有執行時，關掉終端機後沒有人停止它
pub(super) fn stop_daemon_until_start(ctx: &Context) -> Result<()> {
    daemon::stop(ctx)?;
    let mut warnings = sweep_remote_servers(ctx);
    if remote_servers(&ctx.path(home::STATE)).is_ok_and(|all| all.iter().any(RemoteServer::owned)) {
        warnings.push(
            "a Remote Control server (uran agent --remote) is running; run `uran start` before closing its terminal, or it stays reachable from the Claude app"
                .into(),
        );
    }
    for w in warnings {
        eprintln!("[uran] warning: {w}");
    }
    Ok(())
}

pub(super) fn still_running(agent: &str, env: &str) -> String {
    format!(
        "could not stop the Remote Control server of agent {agent} in environment {env}; it may still accept sessions from the Claude app (uran stop ends it)"
    )
}

#[cfg(test)]
thread_local! {
    /// 這個測試 thread 停止 server 的結果 (不呼叫容器引擎)
    pub(super) static TEST_STOPPED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// 要求停止過的 server
    pub(super) static TEST_STOPS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// 在容器內停止 `sid` 的 server；已停止 (含容器沒有在執行) 時為 `true`
fn stop_remote_server(ctx: &Context, env: &str, sid: &str) -> bool {
    #[cfg(test)]
    if let Some(stopped) = TEST_STOPPED.get() {
        TEST_STOPS.with_borrow_mut(|x| x.push(sid.to_string()));
        return stopped;
    }
    let Ok(engine) = ctx.engine() else { return false };
    let container = crate::agents::container(env);
    let mut stop = engine.cli();
    stop.args(["exec", "-e", super::monitor::SAFE_PATH, &container])
        .args(["/bin/sh", "-c", STOP_SCRIPT, "sh", sid]);
    if crate::process::run_timeout(stop.stderr(std::process::Stdio::null()), STOP_TIMEOUT).is_ok() {
        return true;
    }
    // exec 失敗：容器確定沒有在執行時，程序也不在了；查不到時保留紀錄，之後再試
    let mut ps = engine.cli();
    ps.args(["ps", "--format", "{{.Names}}"]);
    crate::process::output_timeout(&mut ps, STOP_TIMEOUT).is_ok_and(|names| !names.lines().any(|n| n == container))
}

/// session 以 `--settings` 帶入的檔案在容器內的路徑
fn settings_arg(agent: &str) -> String {
    format!(
        "{}/{agent}/{}",
        crate::claude::AGENTS_MOUNT,
        crate::claude::SESSION_SETTINGS
    )
}

/// 一個 session 的執行參數
pub(super) struct Exec<'a> {
    pub env: &'a str,
    pub agent: &'a str,
    pub session: &'a str,
    pub interactive: bool,
    pub program: Program,
    pub telemetry: bool,
    /// claude 載入的 LSP plugin ([`lsp_args`])；shell 時不使用
    pub lsp: &'a [&'static str],
    /// 使用者加入的 plugin ([`crate::claude::plugin_args`])；shell 時不使用
    pub plugins: &'a [String],
    /// Agent 的 `model` ([`model_args`])；shell 時不使用
    pub model: Option<&'a str>,
    /// 這個 Environment 給 agent 的 (環境變數, 值) ([`super::env_secrets::values`])
    pub secrets: &'a [(String, String)],
}

/// claude 的 `--model <模型>`：Agent 有設定，且使用者的參數沒有自己的 `--model` 時
pub(super) fn model_args(model: Option<&str>, user: &[OsString]) -> Vec<String> {
    let own = user
        .iter()
        .any(|a| a == "--model" || a.to_str().is_some_and(|s| s.starts_with("--model=")));
    match model {
        Some(m) if !own && crate::agents::valid_model(m) => vec!["--model".into(), m.into()],
        _ => Vec::new(),
    }
}

/// image 內 LSP plugin 的位置 (`<目錄>/<語言>/.claude-plugin/plugin.json`，Containerfile 建立)
pub(super) const LSP_PLUGIN_DIR: &str = "/opt/uran/lsp";

/// claude 載入 LSP plugin 的參數：每個語言一組 `--plugin-dir <目錄>/<語言>`。
/// 語言來自 [`crate::config::AgentConfig::lsp_languages`] (固定的名稱)，不含使用者輸入
pub(super) fn lsp_args(langs: &[&str]) -> Vec<String> {
    langs
        .iter()
        .flat_map(|l| ["--plugin-dir".to_string(), format!("{LSP_PLUGIN_DIR}/{l}")])
        .collect()
}

/// 在 Environment 的 agent 容器內啟動 claude 或 bash。`exec` 在容器名稱之後就不再解析自己的選項，
/// 所以使用者參數原樣接在程式之後，只會成為該程式的參數 (不經 shell)。claude 一律帶 Agent 的 Tool 權限
/// (`--settings`，唯讀掛載；優先於專案層的 `.claude/settings`)。
pub(super) fn exec_command(engine: &Engine, x: &Exec<'_>, args: &[OsString]) -> Command {
    let mut cmd = engine.cli();
    cmd.arg("exec");
    cmd.arg(if x.interactive { "-it" } else { "-i" });
    cmd.arg("-w").arg(format!("/workspace/{}", x.agent));
    // 稽核：OTel 的匯出設定在 managed-settings (agent 無法覆寫)；這裡只標記是哪個 agent
    cmd.arg("-e")
        .arg(format!("OTEL_RESOURCE_ATTRIBUTES=uran.project={}", x.agent));
    // MCP (miranda) 以此辨識 agent 與 session：managed-mcp.json 的 X-Uran-Agent、X-Uran-Session header 展開這兩個值
    cmd.arg("-e").arg(format!("URAN_AGENT={}", x.agent));
    cmd.arg("-e").arg(format!("URAN_SESSION={}", x.session));
    cmd.arg("-e").arg(format!("URAN_ENVIRONMENT={}", x.env));
    // 值不放在參數 (主機的 `ps` 看得到)：只給名稱，容器引擎的 CLI 由自己的環境變數取值
    for (name, value) in x.secrets {
        cmd.arg("-e").arg(name).env(name, value);
    }
    if !x.secrets.is_empty() {
        // hook 依這份名稱遮蔽 tool 的結果 (runtime/config/hooks/mask-secrets.py)
        let names: Vec<&str> = x.secrets.iter().map(|(n, _)| n.as_str()).collect();
        cmd.arg("-e").arg(format!("URAN_SECRETS={}", names.join(",")));
    }
    if x.program == Program::Remote {
        for v in remote_env(x) {
            cmd.arg("-e").arg(v);
        }
    }
    cmd.arg(crate::agents::container(x.env));
    if x.telemetry {
        cmd.args(TELEMETRY_ON);
    }
    match (x.program, args) {
        (Program::Remote, _) => {
            cmd.args(LOGIN_ONLY).arg("claude").args(remote_args(x.agent, args));
        }
        (Program::Claude, _) => {
            cmd.arg("claude")
                .arg("--settings")
                .arg(settings_arg(x.agent))
                .args(lsp_args(x.lsp))
                .args(crate::claude::plugin_args(x.plugins))
                .args(model_args(x.model, args))
                .args(args);
        }
        // 不讀 agent 可寫的 ~/.profile、~/.bashrc (避免 agent 竄改使用者 shell 的 PATH、alias)
        (Program::Shell, []) => {
            cmd.args(["bash", "--noprofile", "--norc"]);
        }
        (Program::Shell, _) => {
            cmd.args(args);
        }
    }
    cmd
}

/// Remote Control 只接受 claude.ai 帳號的 `/login`：移除容器的 API key 與 OAuth token (Claude Code 優先採用它們)
const LOGIN_ONLY: [&str; 5] = [
    "/usr/bin/env",
    "-u",
    "ANTHROPIC_API_KEY",
    "-u",
    "CLAUDE_CODE_OAUTH_TOKEN",
];

/// `agent.telemetry = true`：session 的程式前加上這段，移除容器的 `DISABLE_TELEMETRY` (exec 的 `-e` 只能設值，
/// 不能移除；Claude Code 只要有這個變數就關閉)。`env` 以絕對路徑執行 (root 擁有，agent 改不了)
pub(super) const TELEMETRY_ON: [&str; 3] = ["/usr/bin/env", "-u", "DISABLE_TELEMETRY"];

/// session 紀錄 (`state/sessions/<pid>`)：仍有 session 時不重建 agent 容器、不停止系統。
pub(super) struct Session {
    file: PathBuf,
}

impl Session {
    /// 紀錄內容為 `label`：`uran agent` 為 [`session_label`] (WebUI 的 Agent 頁用)，編輯容器為空。
    pub(super) fn start(state: &Path, label: &str) -> Result<Self> {
        let dir = create_dirs_nofollow(state, Path::new("sessions"))?;
        let file = dir.join(std::process::id().to_string());
        home::write_atomic(&file, label.as_bytes())?;
        Ok(Self { file })
    }

    pub(super) fn finish(self) {
        let _ = std::fs::remove_file(&self.file);
    }

    /// daemon 啟動的 session (`uran auto`)：紀錄以子程序的 pid 命名、內容為 `label`；回傳紀錄的路徑 (結束時由呼叫端刪除)。
    pub(super) fn record(state: &Path, pid: u32, label: &str) -> Result<PathBuf> {
        let dir = create_dirs_nofollow(state, Path::new("sessions"))?;
        let file = dir.join(pid.to_string());
        home::write_atomic(&file, label.as_bytes())?;
        Ok(file)
    }
}

/// session 紀錄的種類 (紀錄第一行的前綴，後接 agent 名稱)：寫 ([`session_label`]) 與讀 ([`parse_session`]) 共用
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    /// `uran agent` 的互動 session
    Agent,
    /// WebUI 的對話：觸發者限制視為互動 session
    Chat,
    /// 任務回合
    Auto,
    /// `uran agent --remote`：以 `/login` 的訂閱執行，同一個 id 之下可能有多段對話
    Remote,
}

impl SessionKind {
    const ALL: [Self; 4] = [Self::Agent, Self::Chat, Self::Auto, Self::Remote];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::Chat => "chat",
            Self::Auto => "auto",
            Self::Remote => "remote",
        }
    }
}

/// 執行中的 Session：Agent 的一次執行 (`uran agent` 的互動 session 或 Auto 的一次任務)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveSession {
    pub pid: u32,
    /// 16 個小寫 hex (`URAN_SESSION`，miranda 的 `X-Uran-Session`)
    pub id: String,
    pub agent: String,
    pub environment: String,
    /// `agent` (互動)、`chat` (WebUI 的對話)、`auto` (任務回合) 或 `remote` (Remote Control)
    pub kind: &'static str,
    /// 任務回合處理的任務
    pub task: Option<i64>,
}

/// session id 的格式：16 個小寫 hex
pub fn valid_session(s: &str) -> bool {
    uran_web_proto::agents::session_ok(s)
}

/// 新的 session id (16 個小寫 hex)
pub fn new_session_id() -> String {
    let mut b = [0u8; 8];
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b))
        .is_err()
    {
        // 讀不到亂數時以時間與 pid 組成 (只用來分辨 session 與統計用量，不是秘密)
        let t = crate::time::now_ms() as u64 ^ (u64::from(std::process::id()) << 32);
        b = t.to_le_bytes();
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// session 紀錄的內容：`<kind> <agent>`、`session <id>`、`env <environment>`、(Auto) `task <id>`，一行一項
pub fn session_label(kind: SessionKind, agent: &str, id: &str, env: &str, task: Option<i64>) -> String {
    let mut s = format!("{} {agent}\nsession {id}\nenv {env}\n", kind.as_str());
    if let Some(t) = task {
        s.push_str(&format!("task {t}\n"));
    }
    s
}

/// 紀錄的內容 → session (格式不符、名稱不合規則的為 `None`；舊版只有第一行的紀錄 session id 為空)
pub fn parse_session(pid: u32, content: &str) -> Option<LiveSession> {
    let mut lines = content.lines();
    let first = lines.next()?;
    let (kind, agent) = first.split_once(' ')?;
    let kind = SessionKind::ALL.into_iter().find(|k| k.as_str() == kind)?;
    let agent = parse_name(agent).ok()?.to_string();
    let (mut id, mut environment, mut task) = (String::new(), crate::agents::DEFAULT_ENV.to_string(), None);
    for l in lines {
        if let Some(v) = l.strip_prefix("session ") {
            id = v.to_string();
        } else if let Some(v) = l.strip_prefix("env ") {
            environment = v.to_string();
        } else if let Some(v) = l.strip_prefix("task ") {
            task = v.parse().ok();
        }
    }
    if !(id.is_empty() || (id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))))
        || !crate::agents::valid_name(&environment)
    {
        return None;
    }
    Some(LiveSession {
        pid,
        id,
        agent,
        environment,
        kind: kind.as_str(),
        task,
    })
}

/// 紀錄 `file` 的程序 `pid` 仍在執行：程序存在，且在紀錄寫入前就已啟動。
/// 當機、重開機或 `kill -9` 後殘留的紀錄，pid 被之後的程序重用時不算 (例如 root 的程序：`kill -0` 為 EPERM)。
/// 讀不到紀錄的時間時只看程序是否存在 (fail safe)。
fn record_alive(file: &Path, pid: u32) -> bool {
    match std::fs::symlink_metadata(file).and_then(|m| m.modified()) {
        Ok(t) => lock::alive_since(pid, t),
        Err(_) => lock::alive(pid),
    }
}

/// 執行中的 session (程序已不存在、pid 被重用的紀錄不算)
pub fn live_session_list(state: &Path) -> Vec<LiveSession> {
    let Ok(entries) = std::fs::read_dir(state.join("sessions")) else {
        return Vec::new();
    };
    let mut out: Vec<LiveSession> = entries
        .flatten()
        .filter_map(|e| {
            let pid = e
                .file_name()
                .to_str()?
                .parse::<u32>()
                .ok()
                .filter(|p| record_alive(&e.path(), *p))?;
            let content = std::fs::read(e.path()).ok()?;
            parse_session(pid, std::str::from_utf8(&content).ok()?)
        })
        .collect();
    out.sort_by(|a, b| (a.agent.as_str(), a.pid).cmp(&(b.agent.as_str(), b.pid)));
    out
}

/// core daemon 執行中的回合數 (任務、對話與 Thread)：重啟 daemon 會中斷它們，`uran agent` (含 `--remote`) 的 session 不會
pub fn live_turns(state: &Path) -> usize {
    live_sessions(state);
    live_session_list(state)
        .iter()
        .filter(|s| ![SessionKind::Agent.as_str(), SessionKind::Remote.as_str()].contains(&s.kind))
        .count()
}

/// 仍在執行的 session 數；程序已不存在、pid 被重用的紀錄一併清除。
pub fn live_sessions(state: &Path) -> usize {
    live_records(&state.join("sessions"))
}

/// `write_atomic` 在 1 分鐘內建立的暫存檔
fn fresh(e: &std::fs::DirEntry) -> bool {
    if !e.file_name().to_string_lossy().starts_with(".uran-") {
        return false;
    }
    let age = e
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok());
    age.is_some_and(|a| a < std::time::Duration::from_secs(60))
}

/// `dir` 中以 pid 命名、程序仍在執行的紀錄數；其他的清除
pub(super) fn live_records(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut alive = 0;
    for e in entries.flatten() {
        match e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) {
            Some(pid) if record_alive(&e.path(), pid) => alive += 1,
            // 剛建立的暫存檔 (`write_atomic`)：另一個程序正在寫它的紀錄
            None if fresh(&e) => {}
            _ => {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    alive
}

#[cfg(test)]
mod tests {
    /// `uran agent <名稱> --parallel`、`--subagent-model`、`--compact`：存檔、清除，不合格的拒絕且不改設定
    #[test]
    fn cli_sets_parallel_subagent_model_and_compact() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let cfg = crate::config::Config {
            workspace: Some(tmp.path().join("ws").to_string_lossy().into_owned()),
            ..Default::default()
        };
        cfg.save(&home).unwrap();
        let mut ctx = crate::commands::Context::for_test(home, cfg);
        let mut set = |parallel, subagent_model, compact| {
            let set = super::AgentSet {
                model: None,
                permission_mode: None,
                coordinate: None,
                mcp: None,
                modes: None,
                thread_depth: None,
                effort: None,
                parallel,
                subagent_model,
                compact,
                pending_approvals: None,
                pending_per_action: None,
                yes: false,
            };
            let r = super::set_cli(&mut ctx, "dev", set);
            let a = crate::config::Config::load(&ctx.home).unwrap().agents["dev"].clone();
            (r.is_ok(), a.parallel, a.subagent_model, a.compact)
        };
        let sonnet = || Some("sonnet".to_string());
        assert_eq!(set(Some(3), Some("sonnet"), Some(false)), (true, 3, sonnet(), Some(0)));
        assert_eq!(set(Some(0), None, None), (false, 3, sonnet(), Some(0)));
        assert_eq!(set(Some(9), None, None), (false, 3, sonnet(), Some(0)));
        assert_eq!(set(None, Some("a b"), None), (false, 3, sonnet(), Some(0)));
        assert_eq!(set(None, Some("default"), Some(true)), (true, 3, None, None));
    }

    /// `--pending-approvals`、`--pending-per-action`：提高要 `--yes` (新的 Agent 與預設比)，調低不用；
    /// 稽核記 loosening；範圍外、單獨的 `--yes` 拒絕且不改設定
    #[test]
    fn cli_raises_pending_limits_only_with_yes() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let cfg = crate::config::Config {
            workspace: Some(tmp.path().join("ws").to_string_lossy().into_owned()),
            ..Default::default()
        };
        cfg.save(&home).unwrap();
        let mut ctx = crate::commands::Context::for_test(home, cfg);
        let mut set = |pending_approvals, pending_per_action, yes| {
            let set = super::AgentSet {
                model: None,
                permission_mode: None,
                coordinate: None,
                mcp: None,
                modes: None,
                thread_depth: None,
                effort: None,
                parallel: None,
                subagent_model: None,
                compact: None,
                pending_approvals,
                pending_per_action,
                yes,
            };
            let r = super::set_cli(&mut ctx, "dev", set).map_err(|e| e.0);
            let cfg = crate::config::Config::load(&ctx.home).unwrap();
            let log: String = std::fs::read_dir(ctx.home.root.join(crate::audit::HOST_DIR))
                .into_iter()
                .flatten()
                .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap_or_default())
                .collect();
            let loosening = log
                .lines()
                .rfind(|l| l.contains("pending_per_action"))
                .is_some_and(|l| l.contains(r#""loosening":true"#));
            (r, cfg.agents.get("dev").map(|a| a.pending_limits()), loosening)
        };
        let (r, a, _) = set(Some(50), None, false);
        assert!(r.unwrap_err().contains("--yes") && a.is_none(), "not created");
        assert_eq!(set(Some(50), None, true), (Ok(()), Some((50, 3)), true));
        assert_eq!(set(Some(10), Some(2), false), (Ok(()), Some((10, 2)), false));
        for bad in [
            (Some(11), None, false),
            (None, Some(3), false),
            (Some(101), None, true),
            (None, Some(0), true),
            (None, None, true),
        ] {
            let (r, a, _) = set(bad.0, bad.1, bad.2);
            assert!(r.is_err() && a == Some((10, 2)), "{bad:?}");
        }
    }

    /// 值不合格時不留下新建立的 Agent (設定、Tool 權限與稽核都沒有)
    #[test]
    fn a_bad_value_does_not_leave_a_new_agent() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let cfg = crate::config::Config::default();
        cfg.save(&home).unwrap();
        let mut ctx = crate::commands::Context::for_test(home, cfg);
        let mut set = |model, modes| {
            let set = super::AgentSet {
                model,
                permission_mode: None,
                coordinate: None,
                mcp: None,
                modes,
                thread_depth: None,
                effort: None,
                parallel: None,
                subagent_model: None,
                compact: None,
                pending_approvals: None,
                pending_per_action: None,
                yes: false,
            };
            let ok = super::set_cli(&mut ctx, "foo", set).is_ok();
            let cfg = crate::config::Config::load(&ctx.home).unwrap();
            let dir = ctx.home.path(crate::claude::AGENTS_DIR).join("foo").exists();
            (ok, cfg.agents.contains_key("foo"), dir)
        };
        assert_eq!(set(Some("BAD NAME"), None), (false, false, false));
        assert_eq!(set(None, Some("typo")), (false, false, false));
        assert_eq!(set(Some("opus"), Some("tasks")), (true, true, true));
    }

    /// default Agent：沒有任何 Agent 時才加入 (對話＋指揮自己、Environment default)；等待確認的遷移時不加
    #[test]
    fn default_agent_only_when_there_is_none() {
        let mut cfg = crate::config::Config::default();
        assert!(super::add_default_agent(&mut cfg));
        let a = &cfg.agents["default"];
        assert_eq!(
            (a.environment.as_str(), a.modes.clone()),
            ("default", vec!["coordinate".to_string()])
        );
        assert!(a.may_coordinate("default", "default") && !a.tasks_on());
        cfg.check().unwrap();
        assert!(!super::add_default_agent(&mut cfg), "already has one");
        let mut other = crate::config::Config::default();
        other.agents.insert("solo".into(), Default::default());
        assert!(!super::add_default_agent(&mut other));
        assert_eq!(other.agents.len(), 1);
        let mut pending = crate::config::Config {
            pending_migration: Some(crate::migrations::Pending {
                id: 1,
                name: "x",
                reason: "y".into(),
            }),
            ..Default::default()
        };
        assert!(!super::add_default_agent(&mut pending));
        assert!(pending.agents.is_empty());
    }

    use super::*;
    use crate::engine::Kind;

    /// 刪除時設定存不進去：Agent 還在，對話不封存
    #[test]
    fn a_failed_removal_keeps_the_chats() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = crate::config::Config::default();
        cfg.agents.insert("x".into(), Default::default());
        cfg.hosts.insert(
            "vm".into(),
            crate::hosts::Host {
                destination: "me@vm.local:22".into(),
                host_key: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl".into(),
                directs: vec!["x".into()],
                servers: Vec::new(),
                memory: Default::default(),
                egress: None,
            },
        );
        let store = crate::tasks::Store::open(&home).unwrap();
        let id = "0f8fad5b-d9cb-469f-a165-70867728950e";
        store.chat_create(id, "x", "default", "web", None, "hi").unwrap();
        let open = || store.chats_open_web().unwrap();
        // settings.toml 是目錄：寫不進去
        let settings = home.path(home::SETTINGS);
        let _ = std::fs::remove_file(&settings);
        std::fs::create_dir(&settings).unwrap();
        assert!(remove_agent(&home, &mut cfg, &store, "x", "cli").is_err());
        assert!(cfg.agents.contains_key("x"));
        assert_eq!(open(), 1);
        std::fs::remove_dir(&settings).unwrap();
        remove_agent(&home, &mut cfg, &store, "x", "cli").unwrap();
        assert!(!cfg.agents.contains_key("x"));
        assert!(
            cfg.hosts["vm"].directs.is_empty(),
            "a new x is not open to the other host"
        );
        assert_eq!(open(), 0);
    }

    /// 等鎖期間設定改變：重讀後用新的 Environment；Agent 被刪除時拒絕
    #[test]
    fn settings_are_reread_after_waiting_for_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = crate::config::Config::load(&home).unwrap();
        cfg.agents.insert("x".into(), Default::default());
        cfg.save(&home).unwrap();
        let mut ctx = Context::with(home.clone(), crate::config::Config::load(&home).unwrap());
        assert!(!ctx.reload().unwrap());
        cfg.environments.insert(
            "web".into(),
            crate::agents::EnvironmentConfig {
                slot: 1,
                ..Default::default()
            },
        );
        cfg.agents.get_mut("x").unwrap().environment = "web".into();
        cfg.save(&home).unwrap();
        assert!(ctx.reload().unwrap());
        assert_eq!(environment_of(&ctx.cfg, "x").unwrap(), "web");
        cfg.agents.remove("x");
        cfg.save(&home).unwrap();
        assert!(ctx.reload().unwrap());
        assert!(environment_of(&ctx.cfg, "x").is_err());
    }

    /// `$HOME` 為資料目錄旁的 `home` (測試的 workspace 都不在它底下)
    fn prep(ws: &Path, data: &Path) -> Result<PathBuf> {
        let home = data.parent().unwrap().join("home");
        std::fs::create_dir_all(&home).unwrap();
        prepare_workspace(ws, data, &home)
    }

    fn args(cmd: &Command) -> Vec<String> {
        cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn agent_names_are_strict() {
        for ok in ["main", "reviewer", "a", "a-1", &"a".repeat(32)] {
            assert_eq!(parse_name(ok).unwrap(), ok);
        }
        for bad in [
            "",
            "Main",
            "1abc",
            "-a",
            "a_b",
            "a.b",
            "..",
            "a/b",
            "../x",
            "a b",
            "é",
            "a\n",
            &"a".repeat(33),
        ] {
            assert!(parse_name(bad).is_err(), "{bad:?}");
        }
    }

    fn x<'a>(env: &'a str, agent: &'a str, interactive: bool, shell: bool, telemetry: bool) -> Exec<'a> {
        Exec {
            env,
            agent,
            session: "0123456789abcdef",
            interactive,
            program: if shell { Program::Shell } else { Program::Claude },
            telemetry,
            lsp: &[],
            plugins: &[],
            model: None,
            secrets: &[],
        }
    }

    /// Agent 的模型：使用者參數之前帶 `--model`；使用者自己給 `--model` 時、shell、不合法的值都不帶
    #[test]
    fn exec_uses_the_agent_model_unless_overridden() {
        let engine = Engine::new(Kind::Docker, Path::new("/r"));
        let with = |model, user: &[&str], shell| {
            let user: Vec<OsString> = user.iter().map(OsString::from).collect();
            let e = Exec {
                model,
                ..x("default", "main", false, shell, false)
            };
            args(&exec_command(&engine, &e, &user))
        };
        let a = with(Some("opus"), &["-c"], false);
        assert!(a.ends_with(&["--model".into(), "opus".into(), "-c".into()]), "{a:?}");
        assert_eq!(
            with(Some("opus"), &["--model", "haiku"], false)
                .iter()
                .filter(|s| *s == "--model")
                .count(),
            1
        );
        assert!(!with(Some("opus"), &["--model=haiku"], false).contains(&"opus".to_string()));
        assert!(!with(Some("opus"), &[], true).contains(&"--model".to_string()));
        assert!(!with(Some("--dangerously-skip-permissions"), &[], false).contains(&"--model".to_string()));
        assert!(!with(None, &[], false).contains(&"--model".to_string()));
    }

    /// 給 agent 的 secret：參數只有名稱 (在容器名稱之前)，值只在容器引擎 CLI 的環境變數；三種程式都帶
    #[test]
    fn exec_passes_secrets_without_their_values() {
        let secrets = [("SENTRY_TOKEN".to_string(), "sntrys-0123456789".to_string())];
        for program in [Program::Claude, Program::Shell, Program::Remote] {
            for kind in [Kind::Docker, Kind::Podman] {
                let e = Exec {
                    program,
                    secrets: &secrets,
                    ..x("web", "main", false, false, false)
                };
                let cmd = exec_command(&Engine::new(kind, Path::new("/r")), &e, &[]);
                let a = args(&cmd);
                let at = a.iter().position(|s| s == "SENTRY_TOKEN").unwrap();
                let container = a.iter().position(|s| *s == crate::agents::container("web")).unwrap();
                assert!(a[at - 1] == "-e" && at < container, "{a:?}");
                assert!(!a.iter().any(|s| s.contains("sntrys")), "{a:?}");
                assert!(a.contains(&"URAN_SECRETS=SENTRY_TOKEN".to_string()), "{a:?}");
                let value = cmd.get_envs().find(|(k, _)| *k == "SENTRY_TOKEN").unwrap().1;
                assert_eq!(value.unwrap(), "sntrys-0123456789");
            }
        }
    }

    /// LSP plugin 接在 --settings 之後、使用者參數之前；shell 不帶；沒有語言時不帶
    #[test]
    fn exec_loads_lsp_plugins() {
        let engine = Engine::new(Kind::Docker, Path::new("/r"));
        let user = [OsString::from("--plugin-dir"), OsString::from("/workspace/main/mine")];
        let langs = ["typescript", "csharp"];
        let plugins = ["review".to_string()];
        let cl = Exec {
            lsp: &langs,
            plugins: &plugins,
            ..x("default", "main", false, false, false)
        };
        let a = args(&exec_command(&engine, &cl, &user));
        assert!(a.ends_with(&[
            "claude".into(),
            "--settings".into(),
            "/etc/uran/agents/main/session.json".into(),
            "--plugin-dir".into(),
            "/opt/uran/lsp/typescript".into(),
            "--plugin-dir".into(),
            "/opt/uran/lsp/csharp".into(),
            "--plugin-dir".into(),
            "/etc/uran/plugins/review".into(),
            "--plugin-dir".into(),
            "/workspace/main/mine".into(),
        ]));
        let sh = Exec {
            lsp: &langs,
            plugins: &plugins,
            ..x("default", "main", false, true, false)
        };
        let shell = args(&exec_command(&engine, &sh, &[]));
        assert!(!shell.iter().any(|a| a.contains("lsp") || a.contains("plugin")));
        assert!(lsp_args(&[]).is_empty());
    }

    fn remote(user: &[&str], x: Exec<'_>) -> Vec<String> {
        let user: Vec<OsString> = user.iter().map(OsString::from).collect();
        let e = Exec {
            program: Program::Remote,
            ..x
        };
        args(&exec_command(&Engine::new(Kind::Docker, Path::new("/r")), &e, &user))
    }

    /// Remote Control：不帶容器的 API key、OAuth token；Tool 權限在 `remote-control` 之後
    /// (放在前面時 Claude Code 拒絕啟動)；plugin、LSP、模型以環境變數帶入
    #[test]
    fn remote_control_keeps_the_agent_settings() {
        let langs = ["typescript"];
        let plugins = [
            "review".to_string(),
            "../x".to_string(),
            "a:/workspace/evil".to_string(),
        ];
        let a = remote(
            &["--verbose"],
            Exec {
                lsp: &langs,
                plugins: &plugins,
                model: Some("opus"),
                ..x("web", "dev", true, false, true)
            },
        );
        assert_eq!(
            a,
            [
                "exec",
                "-it",
                "-w",
                "/workspace/dev",
                "-e",
                "OTEL_RESOURCE_ATTRIBUTES=uran.project=dev",
                "-e",
                "URAN_AGENT=dev",
                "-e",
                "URAN_SESSION=0123456789abcdef",
                "-e",
                "URAN_ENVIRONMENT=web",
                "-e",
                "CLAUDE_CODE_RESUME_INTERRUPTED_TURN=0",
                "-e",
                "CLAUDE_CODE_RESUME_SHOWS_CUT_OFF_CALLS=1",
                "-e",
                "CLAUDE_CODE_PLUGIN_DIRS=/opt/uran/lsp/typescript:/etc/uran/plugins/review",
                "-e",
                "ANTHROPIC_MODEL=opus",
                &crate::agents::container("web"),
                "/usr/bin/env",
                "-u",
                "DISABLE_TELEMETRY",
                "/usr/bin/env",
                "-u",
                "ANTHROPIC_API_KEY",
                "-u",
                "CLAUDE_CODE_OAUTH_TOKEN",
                "claude",
                "remote-control",
                "--settings",
                "/etc/uran/agents/dev/session.json",
                "--spawn",
                "same-dir",
                "--capacity",
                "4",
                "--remote-control-session-name-prefix",
                "dev",
                "--verbose",
            ]
        );
        // 沒有 plugin、模型不合法時不設定變數
        let b = remote(
            &[],
            Exec {
                model: Some("--help"),
                ..x("default", "main", true, false, false)
            },
        );
        assert!(
            !b.iter()
                .any(|v| v.contains("PLUGIN_DIRS") || v.contains("ANTHROPIC_MODEL")),
            "{b:?}"
        );
    }

    /// 使用者的參數優先；接回既有 session 時不帶 Claude Code 不接受的 --spawn、--capacity
    #[test]
    fn remote_control_defaults_give_way_to_user_args() {
        let run = |user: &[&str]| remote(user, x("default", "main", true, false, false));
        let count = |a: &[String], f: &str| a.iter().filter(|v| v.split('=').next() == Some(f)).count();
        for (user, spawn, capacity) in [
            (&["--capacity", "8"][..], 1, 1),
            (&["--capacity=8"], 1, 1),
            (&["--spawn", "worktree"], 1, 1),
            (&["--spawn", "session"], 1, 0),
            (&["--spawn=session"], 1, 0),
            (&["--continue"], 0, 0),
            (&["-c"], 0, 0),
            (&["--session-id", "abc"], 0, 0),
            (&["--session-id=abc"], 0, 0),
        ] {
            let a = run(user);
            assert_eq!(
                (count(&a, "--spawn"), count(&a, "--capacity"), count(&a, "--settings")),
                (spawn, capacity, 1),
                "{user:?}"
            );
            assert!(a.ends_with(&user.iter().map(|s| s.to_string()).collect::<Vec<_>>()));
        }
        assert_eq!(count(&run(&["--name", "x"]), "--remote-control-session-name-prefix"), 0);
    }

    /// 不能以 `--settings` 換掉 Agent 的 Tool 權限；沒有終端機時在啟動容器前拒絕
    #[test]
    fn remote_control_refuses_other_settings_and_pipes() {
        let os = |a: &[&str]| a.iter().map(OsString::from).collect::<Vec<_>>();
        for bad in [
            &["--settings", "/workspace/main/x.json"][..],
            &["--settings=/workspace/main/x.json"],
            &["--verbose", "--settings", "x"],
        ] {
            assert!(
                check_remote(true, &os(bad)).unwrap_err().0.contains("tool permissions"),
                "{bad:?}"
            );
        }
        // 繞過：路徑不是 UTF-8
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            let raw = OsString::from_vec(b"--settings=/workspace/main/\xff.json".to_vec());
            assert!(check_remote(true, &[raw]).unwrap_err().0.contains("tool permissions"));
        }
        assert!(check_remote(false, &[]).unwrap_err().0.contains("terminal"));
        assert!(check_remote(true, &os(&["--permission-mode", "plan"])).is_ok());
    }

    /// uran 結束後留下的 server 仍列出 (條款風險的檢查用)；寫到一半的暫存檔不動，格式不符的刪除
    #[test]
    fn leftover_remote_servers_are_found() {
        let t = tempfile::tempdir().unwrap();
        let live = record_remote_server(t.path(), "0123456789abcdef", "web", "main").unwrap();
        let dir = t.path().join(REMOTE_DIR);
        let dead = dir.join("fedcba9876543210");
        std::fs::write(&dead, "default dev\n").unwrap();
        let bad = [
            "x default main",
            "default",
            "../evil main",
            "--all main",
            "default ../x",
        ]
        .map(|text| {
            let f = dir.join(new_session_id());
            std::fs::write(&f, text).unwrap();
            f
        });
        let tmp = dir.join(".tmp-1");
        std::fs::write(&tmp, "1").unwrap();
        let mut all = remote_servers(t.path()).unwrap();
        all.sort_by(|a, b| a.id.cmp(&b.id));
        let seen: Vec<_> = all
            .iter()
            .map(|s| (s.id.as_str(), s.environment.as_str(), s.agent.as_str(), s.owned()))
            .collect();
        assert_eq!(
            seen,
            [
                ("0123456789abcdef", "web", "main", true),
                ("fedcba9876543210", "default", "dev", false)
            ]
        );
        assert!(dead.exists());
        // uran 結束 (鎖釋放) 後才算沒有人用；剛寫入的紀錄先留著，超過時間才可刪除
        let path = live.path.clone();
        drop(live);
        let left = remote_servers(t.path()).unwrap();
        let s = left.iter().find(|s| s.file == path).unwrap();
        assert!(!s.owned() && s.starting() && !s.settled());
        let old = std::time::SystemTime::now() - REMOTE_GRACE - Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert!(s.settled() && !s.starting());
        // 讀不到時為錯誤 (呼叫端 fail closed)，不當成沒有 server；資料夾不存在才是沒有
        std::fs::create_dir(dir.join("aaaaaaaaaaaaaaaa")).unwrap();
        assert!(remote_servers(t.path()).is_err());
        let empty = tempfile::tempdir().unwrap();
        assert!(remote_servers(empty.path()).unwrap().is_empty());
        std::fs::write(empty.path().join(REMOTE_DIR), "x").unwrap();
        assert!(remote_servers(empty.path()).is_err());
        assert!(path.exists() && tmp.exists() && bad.iter().all(|f| !f.exists()));
    }

    /// 檔案在虛擬機 (或等著搬) 時不能改名；也不能改成檔案還留在虛擬機的舊 Agent 的名稱
    #[test]
    fn agents_in_the_vm_cannot_be_renamed() {
        let t = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&t.path().join("u")).unwrap();
        let store = crate::tasks::Store::open(&home).unwrap();
        let mut cfg = Config::default();
        cfg.agents.entry("dev".into()).or_default();
        cfg.agents.entry("vm".into()).or_default().files = crate::agents::Files::Vm;
        let check = |old, new| check_renamable(&home, &cfg, &store, old, new).map_err(|e| e.0);
        check("dev", "gone").unwrap();
        assert!(check("vm", "other").unwrap_err().contains("--files mac"));
        let s = crate::vm_files::State {
            agents: crate::vm_files::placed(&["dev", "gone"]),
            ..Default::default()
        };
        crate::vm_files::save(&home, &s).unwrap();
        assert!(check("dev", "other").unwrap_err().contains("in the VM"));
        let s = crate::vm_files::State {
            agents: crate::vm_files::placed(&["gone"]),
            ..Default::default()
        };
        crate::vm_files::save(&home, &s).unwrap();
        assert!(check("dev", "gone").unwrap_err().contains("removed agent named gone"));
        check("dev", "other").unwrap();
    }

    /// 改名、刪除：session 紀錄已不在、server 還沒停止時也拒絕；別的 Agent 的不影響，讀不到紀錄時拒絕
    #[test]
    fn leftover_remote_servers_block_renaming() {
        let t = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&t.path().join("u")).unwrap();
        let state = home.path(home::STATE);
        assert!(check_idle(&home, "main").is_ok());
        let file = record_remote_server(&state, "0123456789abcdef", "default", "main")
            .unwrap()
            .path;
        assert!(check_idle(&home, "main").unwrap_err().0.contains("Remote Control"));
        assert!(check_idle(&home, "dev").is_ok());
        let only = |sid: &str, agent: &str| record_only_server(&state, sid, "default", agent, 1);
        let discard = |r: ServerRecord| std::fs::remove_file(&r.path).unwrap();
        // 剛寫入、還沒取得鎖的也算有人用；沒有程序持有的舊紀錄 (等著清除) 不算
        assert!(only("aaaaaaaaaaaaaaaa", "main").is_err());
        let past = std::time::SystemTime::now() - Duration::from_secs(120);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(past)
            .unwrap();
        let held = only("aaaaaaaaaaaaaaaa", "main").unwrap();
        // 第二個拒絕，而且不留下自己的紀錄
        assert!(only("bbbbbbbbbbbbbbbb", "main").err().unwrap().0.contains("already on"));
        assert!(!state.join(REMOTE_DIR).join("bbbbbbbbbbbbbbbb").exists());
        discard(only("cccccccccccccccc", "dev").unwrap());
        discard(held);
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(check_idle(&home, "main").is_err());
    }

    /// 停止的 script 只停止這個 session 的程序 (含不理會 TERM 的)，`uran-bg` 的背景程式、其他 session 與只是提到 id 的程序不受影響
    #[cfg(target_os = "linux")]
    #[test]
    fn the_stop_script_only_ends_its_session() {
        let spawn = |sid: &str, script: &str, arg: &str| {
            std::process::Command::new("sh")
                .args(["-c", script, "sh", arg])
                .env("URAN_SESSION", sid)
                .spawn()
                .unwrap()
        };
        let (mine, other) = (new_session_id(), new_session_id());
        let mut gone = [
            spawn(&mine, "exec sleep 60", ""),
            // 繞過：其他變數的值含 `\c`、換行與看起來像 URAN_BG 的內容
            std::process::Command::new("sleep")
                .arg("60")
                .env_clear()
                .env("A", "x\\c")
                .env("B", "x\\nURAN_BG=x")
                .env("C", "x\nURAN_BG=x")
                .env("PATH", std::env::var_os("PATH").unwrap())
                .env("URAN_SESSION", &mine)
                .spawn()
                .unwrap(),
            spawn(&mine, "trap '' TERM; while :; do sleep 1; done", ""),
        ];
        let mut background = std::process::Command::new("sleep");
        background.arg("60").env("URAN_SESSION", &mine).env("URAN_BG", "web");
        let mut kept = [
            background.spawn().unwrap(),
            spawn(&other, "exec sleep 60", ""),
            std::process::Command::new("sleep")
                .arg("60")
                .env("URAN_SESSION", &other)
                .env("C", format!("x\nURAN_SESSION={mine}"))
                .spawn()
                .unwrap(),
            spawn(&other, "while :; do sleep 1; done", &format!("URAN_SESSION={mine}")),
        ];
        // 等 exec 完成，環境變數才在 /proc 看得到
        std::thread::sleep(Duration::from_millis(300));
        let waiting = std::thread::spawn(move || {
            gone.iter_mut().for_each(|c| {
                c.wait().unwrap();
            })
        });
        let ok = std::process::Command::new("sh")
            .args(["-c", STOP_SCRIPT, "sh", &mine])
            .env_remove("URAN_SESSION")
            .status()
            .unwrap();
        assert!(ok.success());
        waiting.join().unwrap();
        for c in &mut kept {
            assert!(c.try_wait().unwrap().is_none(), "another session was stopped");
            c.kill().unwrap();
            c.wait().unwrap();
        }
    }

    #[test]
    fn exec_puts_user_args_after_the_program() {
        let engine = Engine::new(Kind::Docker, Path::new("/r"));
        let user = [OsString::from("-p"), OsString::from("x; rm -rf /")];
        let cmd = exec_command(&engine, &x("default", "reviewer", false, false, false), &user);
        assert_eq!(
            args(&cmd),
            [
                "exec",
                "-i",
                "-w",
                "/workspace/reviewer",
                "-e",
                "OTEL_RESOURCE_ATTRIBUTES=uran.project=reviewer",
                "-e",
                "URAN_AGENT=reviewer",
                "-e",
                "URAN_SESSION=0123456789abcdef",
                "-e",
                "URAN_ENVIRONMENT=default",
                "uran-agent",
                "claude",
                "--settings",
                "/etc/uran/agents/reviewer/session.json",
                "-p",
                "x; rm -rf /"
            ]
        );
        // 其他 Environment 的容器
        let cmd = exec_command(&engine, &x("web", "reviewer", false, false, false), &user);
        assert!(args(&cmd).contains(&"uran-agent-web".to_string()));
        let sh = exec_command(&engine, &x("default", "main", true, true, false), &[]);
        assert_eq!(&args(&sh)[1..2], ["-it"]);
        assert!(args(&sh).ends_with(&["bash".into(), "--noprofile".into(), "--norc".into()]));
        let cmd = exec_command(
            &engine,
            &x("default", "main", false, true, false),
            &[OsString::from("npm"), OsString::from("test")],
        );
        assert!(args(&cmd).ends_with(&["uran-agent".into(), "npm".into(), "test".into()]));
        assert!(
            !args(&cmd)
                .iter()
                .any(|a| a == "--privileged" || a == "-u" || a == "--user")
        );
    }

    /// telemetry 預設關閉 (不動容器的 DISABLE_TELEMETRY)；開啟時只移除這一個變數，使用者參數仍在程式之後
    #[test]
    fn telemetry_only_unsets_its_own_variable() {
        let engine = Engine::new(Kind::Docker, Path::new("/r"));
        let user = [OsString::from("-p"), OsString::from("x")];
        let off = args(&exec_command(
            &engine,
            &x("default", "main", false, false, false),
            &user,
        ));
        assert!(
            !off.iter()
                .any(|a| a.contains("DISABLE_TELEMETRY") || a == "/usr/bin/env")
        );
        let on = args(&exec_command(&engine, &x("default", "main", false, false, true), &user));
        assert!(on.ends_with(&[
            "uran-agent".into(),
            "/usr/bin/env".into(),
            "-u".into(),
            "DISABLE_TELEMETRY".into(),
            "claude".into(),
            "--settings".into(),
            "/etc/uran/agents/main/session.json".into(),
            "-p".into(),
            "x".into()
        ]));
        for other in ["DISABLE_ERROR_REPORTING", "DISABLE_AUTOUPDATER"] {
            assert!(!on.iter().any(|a| a == other), "{other} stays");
        }
        let sh = args(&exec_command(&engine, &x("default", "main", true, true, true), &[]));
        assert!(sh.ends_with(&[
            "/usr/bin/env".into(),
            "-u".into(),
            "DISABLE_TELEMETRY".into(),
            "bash".into(),
            "--noprofile".into(),
            "--norc".into()
        ]));
    }

    #[test]
    fn session_records_round_trip_and_are_strict() {
        let l = session_label(SessionKind::Auto, "reviewer", "0123456789abcdef", "web", Some(12));
        let s = parse_session(7, &l).unwrap();
        assert_eq!(
            (s.agent.as_str(), s.id.as_str(), s.environment.as_str(), s.kind, s.task),
            ("reviewer", "0123456789abcdef", "web", "auto", Some(12))
        );
        for kind in SessionKind::ALL {
            let l = session_label(kind, "main", "0123456789abcdef", "web", None);
            assert_eq!(parse_session(7, &l).unwrap().kind, kind.as_str());
        }
        // 舊版的紀錄 (只有第一行)
        let old = parse_session(7, "agent main").unwrap();
        assert_eq!(
            (old.id.as_str(), old.environment.as_str(), old.kind),
            ("", "default", "agent")
        );
        for bad in [
            "auto",
            "",
            "agent Main",
            "agent main\nsession ABC",
            "agent main\nsession 0123456789abcdef\nenv ../x",
            "user main",
            "agentmain",
            "Agent main",
        ] {
            assert!(parse_session(7, bad).is_none(), "{bad:?}");
        }
        assert_eq!(new_session_id().len(), 16);
        assert_ne!(new_session_id(), new_session_id());
    }

    #[test]
    fn root_owner_is_refused() {
        assert!(check_user(0, 20).is_err());
        assert!(check_user(501, 0).is_err());
        assert_eq!(check_user(501, 20), Ok((501, 20)));
    }

    #[test]
    fn workspace_is_created_and_checked() {
        let tmp = tempfile::Builder::new().prefix("uran-test").tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let data = base.join("data");
        std::fs::create_dir(&data).unwrap();
        let ws = base.join("uran-workspace");
        assert_eq!(prep(&ws, &data).unwrap(), ws);
        assert!(ws.is_dir());
        assert_eq!(prep(&ws, &data).unwrap(), ws, "existing");
        assert!(ws.join("CLAUDE.md").is_file());
        assert!(ws.join("CLAUDE.local.md").is_file());
        assert!(ws.join(".claude").is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn root_mountpoints_cannot_be_redirected() {
        let tmp = tempfile::Builder::new().prefix("uran-test").tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let data = base.join("data");
        std::fs::create_dir(&data).unwrap();
        let ws = base.join("ws");
        std::fs::create_dir(&ws).unwrap();
        let outside = base.join("outside.md");
        std::fs::write(&outside, "secret").unwrap();
        std::os::unix::fs::symlink(&outside, ws.join("CLAUDE.md")).unwrap();
        assert!(prep(&ws, &data).is_err());
        std::fs::remove_file(ws.join("CLAUDE.md")).unwrap();
        std::fs::create_dir(ws.join("CLAUDE.local.md")).unwrap();
        assert!(prep(&ws, &data).is_err(), "wrong type");
        std::fs::remove_dir(ws.join("CLAUDE.local.md")).unwrap();
        std::os::unix::fs::symlink(&data, ws.join(".claude")).unwrap();
        assert!(prep(&ws, &data).is_err());
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "secret");
    }

    #[cfg(unix)]
    #[test]
    fn workspace_bypasses_are_refused() {
        let tmp = tempfile::Builder::new().prefix("uran-test").tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let data = base.join("data");
        std::fs::create_dir(&data).unwrap();
        // symlink (指向資料目錄或其他地方)
        let link = base.join("ws-link");
        std::os::unix::fs::symlink(&data, &link).unwrap();
        assert!(prep(&link, &data).is_err());
        // 一般檔案
        let file = base.join("ws-file");
        std::fs::write(&file, "x").unwrap();
        assert!(prep(&file, &data).is_err());
        // 與資料目錄重疊：workspace 在資料目錄內、資料目錄在 workspace 內
        let inside = data.join("ws");
        assert!(prep(&inside, &data).is_err());
        let ws = base.join("ws");
        std::fs::create_dir(&ws).unwrap();
        let data_in_ws = ws.join(".uran");
        std::fs::create_dir(&data_in_ws).unwrap();
        assert!(prep(&ws, &data_in_ws).is_err());
        // 掛載參數會被誤解的字元
        let colon = base.join("a:b");
        assert!(prep(&colon, &data).is_err());
        // 路徑經 `..` 繞回資料目錄
        let dotdot = base.join("ws").join("..").join("data").join("x");
        assert!(prep(&dotdot, &data).is_err());
        assert!(!data.join("x").exists(), "nothing is created inside the data directory");
        // 上層目錄是指向資料目錄的 symlink
        let via_link = link.join("ws");
        assert!(prep(&via_link, &data).is_err());
        assert!(!data.join("ws").exists());
    }

    #[test]
    fn workspace_path_must_be_normalized_and_absolute() {
        for bad in [
            "", "ws", "./ws", "~/ws", "/", "//", "/a/../b", "/a/./b", "/a//b", "/a/b/", "/a/..", "/a,b", "/a:b",
            "/a\nb", "/a$HOME",
        ] {
            let cfg = Config::with_workspace(Some(bad));
            let e = workspace_path(&cfg).unwrap_err();
            assert!(
                e.0.contains("settings.toml") && e.0.contains("uran config"),
                "{bad:?}: {e}"
            );
        }
        let cfg = Config::with_workspace(Some("/Volumes/Work/agents"));
        assert_eq!(workspace_path(&cfg).unwrap(), Path::new("/Volumes/Work/agents"));
    }

    /// 設定的 workspace：系統目錄、`$HOME` 與其上層、隱藏目錄、資料目錄 (含大小寫變形)、symlink、
    /// 不存在的上層、掛載參數字元都拒絕，且不留下任何東西。
    #[cfg(unix)]
    #[test]
    fn configured_workspace_bypasses_are_refused() {
        let tmp = tempfile::Builder::new().prefix("uran-test").tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let home = base.join("home");
        let data = home.join(".uran");
        std::fs::create_dir_all(&data).unwrap();
        let refused = |p: &Path| check_workspace(p, &data, &home).is_err();
        for sys in [
            "/",
            "/etc",
            "/etc/uran",
            "/usr/local/ws",
            "/tmp",
            "/var",
            "/Volumes",
            "/home",
            "/Users",
            "/private/tmp",
            "/System/x",
            "/ETC/x",
        ] {
            assert!(refused(Path::new(sys)), "{sys}");
        }
        // $HOME 本身與上層、$HOME 底下的隱藏目錄與 ~/Library
        assert!(refused(&home));
        assert!(refused(&base));
        assert!(refused(&home.join(".ssh")));
        assert!(refused(&home.join(".config/ws")));
        assert!(refused(&home.join("Library/ws")));
        assert!(refused(&home.join("LIBRARY")));
        // 與資料目錄重疊：在裡面、包含它 (含大小寫變形)
        assert!(refused(&data.join("ws")));
        assert!(refused(&home.join(".URAN/ws")));
        let data2 = base.join("projects/data");
        std::fs::create_dir_all(&data2).unwrap();
        assert!(check_workspace(&base.join("projects"), &data2, &home).is_err());
        assert!(check_workspace(&base.join("PROJECTS"), &data2, &home).is_err());
        // workspace 本身是 symlink、上層是 symlink
        let real = base.join("real");
        std::fs::create_dir(&real).unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let e = check_workspace(&link, &data, &home).unwrap_err();
        assert!(e.0.contains("symlink") && e.0.contains(real.to_str().unwrap()), "{e}");
        assert!(refused(&link.join("ws")));
        assert!(!real.join("ws").exists());
        // 上層不存在：拒絕且不建立中間目錄
        let missing = base.join("unmounted/ws");
        let e = prepare_workspace(&missing, &data, &home).unwrap_err();
        assert!(e.0.contains("does not exist"), "{e}");
        assert!(!base.join("unmounted").exists());
        // 已存在的一般檔案
        std::fs::write(base.join("file"), "x").unwrap();
        assert!(refused(&base.join("file")));
        assert!(refused(&base.join("file/ws")));
        // 掛載參數會被誤解的字元
        for name in ["a,b", "a:b", "a\nb"] {
            assert!(prepare_workspace(&base.join(name), &data, &home).is_err(), "{name:?}");
            assert!(!base.join(name).exists());
        }
        // 合法：上層存在時只建最後一層
        let ws = base.join("Work");
        assert!(!check_workspace(&ws, &data, &home).unwrap());
        assert_eq!(prepare_workspace(&ws, &data, &home).unwrap(), ws);
        assert!(check_workspace(&ws, &data, &home).unwrap());
        assert!(ws.join("CLAUDE.md").is_file());
        // 已存在時大小寫必須與實際相同 (不分大小寫的檔案系統上的別名)
        if base.join("work").exists() {
            assert!(refused(&base.join("work")));
        }
        // $HOME 底下的一般資料夾可以
        assert!(check_workspace(&home.join("agents"), &data, &home).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn agent_folder_symlink_is_not_followed() {
        let tmp = tempfile::Builder::new().prefix("uran-test").tempdir().unwrap();
        let ws = tmp.path().join("ws");
        std::fs::create_dir(&ws).unwrap();
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, ws.join("main")).unwrap();
        assert!(create_dirs_nofollow(&ws, Path::new("main")).is_err());
        assert!(create_dirs_nofollow(&ws, Path::new("reviewer")).unwrap().is_dir());
    }

    #[test]
    fn agent_home_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let h = home::Home::open_at(&tmp.path().join("u")).unwrap();
        let p = prepare_agent_home(&h).unwrap();
        assert_eq!(p, h.path("agent/home"));
        // ~/.claude 的來源在 agent home 之外；agent home 裡只有掛載點
        let state = agent_claude_path(&h);
        assert_eq!(state, h.path("agent/claude"));
        assert!(!state.starts_with(&p));
        assert!(p.join(".claude").is_dir());
        assert_eq!(std::fs::read_dir(p.join(".claude")).unwrap().count(), 0);
        assert!(state.join("settings.json").is_file());
        assert!(state.join("CLAUDE.md").is_file());
        for sub in crate::claude::SUBDIRS {
            assert!(state.join(sub).is_dir(), "{sub}");
        }
    }

    /// 舊版的 home/.claude (實際的目錄) 搬到 agent/claude；已搬過時不再動
    #[test]
    fn old_claude_state_is_migrated_once() {
        let tmp = tempfile::tempdir().unwrap();
        let h = home::Home::open_at(&tmp.path().join("u")).unwrap();
        let old = h.path("agent/home/.claude");
        std::fs::create_dir_all(old.join("projects")).unwrap();
        std::fs::write(old.join(".credentials.json"), "{}").unwrap();
        prepare_agent_home(&h).unwrap();
        let state = agent_claude_path(&h);
        assert_eq!(std::fs::read_to_string(state.join(".credentials.json")).unwrap(), "{}");
        assert!(state.join("projects").is_dir());
        assert_eq!(
            std::fs::read_dir(&old).unwrap().count(),
            0,
            "only the empty mountpoint is left"
        );
        // 再次執行：新的 home/.claude 內容不會覆蓋狀態目錄
        std::fs::write(old.join("x"), "").unwrap();
        prepare_agent_home(&h).unwrap();
        assert!(!state.join("x").exists());
    }

    /// 舊版的 home/.claude 是 symlink (agent 換的)：不跟隨、不搬移 (否則會把連結目標當成狀態目錄)
    #[test]
    fn symlinked_old_state_is_not_migrated() {
        let tmp = tempfile::tempdir().unwrap();
        let h = home::Home::open_at(&tmp.path().join("u")).unwrap();
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep"), "secret").unwrap();
        std::fs::create_dir_all(h.path("agent/home")).unwrap();
        std::os::unix::fs::symlink(&outside, h.path("agent/home/.claude")).unwrap();
        prepare_agent_home(&h).unwrap();
        let mp = h.path("agent/home/.claude");
        assert!(
            std::fs::symlink_metadata(&mp).unwrap().is_dir(),
            "replaced by a real directory"
        );
        assert_eq!(
            std::fs::read_to_string(outside.join("keep")).unwrap(),
            "secret",
            "target untouched"
        );
        assert!(!agent_claude_path(&h).join("keep").exists());
    }

    /// 掛載點被 agent 換成 symlink (指向 managed-settings、主機目錄、..)、型別不符：移除後重建，
    /// 不跟隨、不動連結目標
    #[test]
    fn replaced_mountpoints_are_restored() {
        let tmp = tempfile::tempdir().unwrap();
        let h = home::Home::open_at(&tmp.path().join("u")).unwrap();
        prepare_agent_home(&h).unwrap();
        let target = tmp.path().join("managed-settings.json");
        std::fs::write(&target, "managed").unwrap();
        let state = agent_claude_path(&h);
        type Plant<'a> = Box<dyn Fn(&Path) + 'a>;
        let cases: Vec<(PathBuf, Plant<'_>, bool)> = vec![
            (
                state.join("settings.json"),
                Box::new(|p: &Path| std::os::unix::fs::symlink(&target, p).unwrap()),
                false,
            ),
            (
                state.join("CLAUDE.md"),
                Box::new(|p: &Path| std::os::unix::fs::symlink("../../..", p).unwrap()),
                false,
            ),
            (
                state.join("CLAUDE.md"),
                Box::new(|p: &Path| std::fs::create_dir(p).unwrap()),
                false,
            ),
            (
                state.join("rules"),
                Box::new(|p: &Path| std::os::unix::fs::symlink("/etc", p).unwrap()),
                true,
            ),
            (
                state.join("hooks"),
                Box::new(|p: &Path| std::fs::write(p, "x").unwrap()),
                true,
            ),
            (
                h.path("agent/home/.claude"),
                Box::new(|p: &Path| std::os::unix::fs::symlink("../..", p).unwrap()),
                true,
            ),
        ];
        for (path, plant, dir) in cases {
            crate::assets::remove_tree(&path).unwrap();
            plant(&path);
            prepare_claude_mountpoints(&h).unwrap();
            let m = std::fs::symlink_metadata(&path).unwrap();
            assert!(!m.file_type().is_symlink(), "{}", path.display());
            assert_eq!(m.is_dir(), dir, "{}", path.display());
        }
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "managed");
        assert!(h.path("secrets").is_dir(), "the data directory is untouched");
        // 型別正確時不換 (內容保留)
        std::fs::write(state.join("settings.json"), "x").unwrap();
        assert!(!ensure_mountpoint(&state.join("settings.json"), false).unwrap());
        assert_eq!(std::fs::read_to_string(state.join("settings.json")).unwrap(), "x");
    }

    /// 省略名稱：`main`；只有 `default` (自動建立的) 時用它，不多建立一個
    #[test]
    fn the_default_name_prefers_an_existing_agent() {
        let mut cfg = crate::config::Config::default();
        assert_eq!(super::default_name(&cfg), "main");
        assert!(super::add_default_agent(&mut cfg));
        assert_eq!(super::default_name(&cfg), "default");
        cfg.agents.insert("main".into(), Default::default());
        assert_eq!(super::default_name(&cfg), "main");
    }

    /// daemon 重啟會中斷的回合：任務與對話 (含 Thread) 都算，`uran agent` 的 session 不算
    #[test]
    fn chat_turns_count_as_turns() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("sessions");
        std::fs::create_dir(&dir).unwrap();
        let record = dir.join(std::process::id().to_string());
        for (kind, turns) in [
            (SessionKind::Agent, 0),
            (SessionKind::Remote, 0),
            (SessionKind::Chat, 1),
            (SessionKind::Auto, 1),
        ] {
            let label = session_label(kind, "main", "0123456789abcdef", "default", None);
            std::fs::write(&record, label).unwrap();
            assert_eq!(super::live_turns(tmp.path()), turns, "{kind:?}");
        }
    }

    #[test]
    fn stale_sessions_are_cleared() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("sessions");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join(std::process::id().to_string()), "").unwrap();
        std::fs::write(dir.join("4194300"), "").unwrap();
        std::fs::write(dir.join("garbage"), "").unwrap();
        assert_eq!(live_sessions(tmp.path()), 1);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    }

    /// 殘留的紀錄 (當機、重開機後)，pid 被之後才啟動的程序重用：不算 session，並被清除
    #[test]
    fn sessions_with_reused_pids_are_stale() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("sessions");
        std::fs::create_dir(&dir).unwrap();
        let label = session_label(SessionKind::Agent, "main", "0123456789abcdef", "default", None);
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(10 * 365 * 24 * 3600);
        // 這個測試程序與 pid 1 (非 root 時 kill -0 為 EPERM)：都比紀錄晚啟動
        for pid in [std::process::id(), 1] {
            let f = dir.join(pid.to_string());
            std::fs::write(&f, &label).unwrap();
            std::fs::File::options()
                .write(true)
                .open(&f)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        assert!(live_session_list(tmp.path()).is_empty());
        assert_eq!(live_sessions(tmp.path()), 0);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        // 程序啟動後寫入的紀錄：存在
        std::fs::write(dir.join(std::process::id().to_string()), &label).unwrap();
        assert_eq!(live_session_list(tmp.path()).len(), 1);
    }
}

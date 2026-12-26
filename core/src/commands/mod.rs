//! 子指令實作。每個子指令拿到同一個 [`Context`] (資料目錄、設定、容器引擎)。

/// core daemon 寫進 daemon.log 的一行：UTC 時間與 `[uran daemon]` 前綴 (經 [`daemon::log_line`]，超過上限時輪替)。
macro_rules! dlog {
    ($($t:tt)*) => {
        $crate::commands::daemon::log_line(&format!(
            "{} [uran daemon] {}",
            $crate::time::rfc3339($crate::time::now_ms()),
            format!($($t)*)
        ))
    };
}

mod agent;
pub mod agent_dbs;
mod agent_memory;
mod artifacts;
mod audit;
pub mod backup;
mod browser_view;
mod build;
mod chat;
mod chat_files;
mod chat_images;
mod chat_jobs;
mod chat_reply;
pub(crate) mod claude_cmd;
mod claude_edit;
mod claude_market;
mod claude_url;
mod cleanup;
mod clock;
mod comment_reviews;
mod confirm;
mod confirmations;
pub mod daemon;
pub mod db_choice;
pub mod db_pair;
mod decided;
pub(crate) mod decoy;
pub mod encrypt;
pub mod env_components;
pub mod env_mcp;
pub mod env_secret_files;
pub mod env_secrets;
mod envs;
mod flow_cli;
mod flow_edit;
mod flow_far;
pub(crate) mod flows;
pub mod forward;
mod github;
mod gitlab_src;
mod handoff;
mod hold;
mod host_agents;
mod host_follow;
pub mod host_forward;
mod host_gate;
pub mod host_link;
pub mod hosts;
pub mod https_forward;
mod improve;
mod interject;
mod keep_awake;
mod learn;
mod learn_flows;
pub(crate) mod lobby;
pub mod memories;
mod monitor;
mod notify;
pub mod oberon;
mod once;
mod policy;
mod quota_resume;
mod reload;
mod remote;
mod restart;
pub mod result_scan;
pub(crate) mod schedules;
mod self_tune;
mod services;
mod settings;
mod slash;
pub mod sock;
mod ssh;
mod task;
pub mod task_run;
mod threads;
mod tidy_lessons;
pub mod tool_scan;
mod update;
mod uploads;
mod uran_skill;
mod vm_files;
mod watches;
pub mod web;
mod web_admin;
mod web_agents;
/// 整合測試以它開始轉送
pub use web_agents::reconcile_forwards;
pub mod uplink;
mod web_chats;
mod web_claude;
mod web_dashboard;
mod web_gitlab;
mod web_review;
mod web_ssh;
mod web_upkeep;
mod web_usage;
mod with_parent;

/// 處理 `uran claude add gitlab:` 的佇列 (公開供整合測試以真的 oberon 執行)
pub use gitlab_src::serve_queue as serve_gitlab_adds;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, OnceLock, RwLock};

use crate::cli::{Command, Service};
use crate::config::Config;
use crate::engine::{self, Engine};
use crate::error::Result;
use crate::home::Home;
use crate::{assets, process, secrets, vault};

pub const DB_PROFILE: &str = "db";
/// 資料庫的轉接 ([`db_pair`])
pub const DB_RELAY_PROFILE: &str = "db-relay";
pub const GITLAB_PROFILE: &str = "gitlab";
/// 編輯容器 (`uran agent --edit-claude`)：`compose up` 不指定時不啟動
pub const EDIT_PROFILE: &str = "edit";
/// GitHub connector (oberon-github 與 egress-github)：github.enabled 且私鑰已設定時
pub const GITHUB_PROFILE: &str = "github";
/// github-fetch 與 egress-github-fetch (一次性；`uran claude add github:…`)
pub const GITHUB_FETCH_PROFILE: &str = "github-fetch";
/// 環境元件的一次性容器 (env-store、env-owner、env-tags、env-rust) 與 egress-components (`uran env components`)
pub const COMPONENTS_PROFILE: &str = "components";
/// 套件檢查 (cressida 與 egress-cressida)：sca.enabled 時
pub const SCA_PROFILE: &str = "sca";
/// WebUI (titania)：web.enabled 時
pub const WEB_PROFILE: &str = "web";
/// HTTPS 轉送的 umbriel：有 HTTPS 轉送時由 core daemon 建置與啟動 ([`https_forward`])
pub const HTTPS_PROFILE: &str = "https";

/// 對外網路經 manager ([`crate::uplink::on`]) 的 worker
pub const UPLINK_PROFILE: &str = "uplink";
/// 提供對外網路給其他主機 ([`crate::uplink::guests`])
pub const HOSTS_PROFILE: &str = "hosts";

pub struct Context {
    pub home: Home,
    /// 讀入時的設定。daemon 執行中換過設定時 ([`reload`])，目前套用的在 [`Context::applied`]
    pub cfg: Config,
    engine: OnceLock<Engine>,
    applied: RwLock<Option<Applied>>,
}

/// daemon 執行中換上的設定 ([`Context::apply`])
struct Applied {
    cfg: Arc<Config>,
    engine: Engine,
}

impl Context {
    /// 開啟資料目錄、讀取設定，並把內嵌資源寫到 `build/`。容器引擎在第一次使用時才偵測。
    pub fn load() -> Result<Self> {
        let home = Home::open()?;
        let cfg = Config::load(&home)?;
        assets::write_build_dir(&home.build_dir(), &cfg, learn::portia_until(&home))?;
        // 私有 registry 的憑證 (只給 portia)；缺少的在啟動服務時報錯 (`agent::prepare`)
        // 開啟加密時只在啟動服務時寫：uran 停止後不留明文
        if !vault::on(&home) {
            assets::write_registry_credentials(&home, &cfg)?;
        }
        Ok(Self::with(home, cfg))
    }

    /// 取得全域鎖之後重讀設定 (等鎖期間其他指令或 WebUI 可能改過)；改變時重寫 `build/`，容器引擎的變數也重新產生。
    /// 回傳設定是否改變
    pub(crate) fn reload(&mut self) -> Result<bool> {
        let cfg = Config::load(&self.home)?;
        if cfg == self.cfg {
            return Ok(false);
        }
        assets::write_build_dir(&self.home.build_dir(), &cfg, learn::portia_until(&self.home))?;
        self.cfg = cfg;
        self.engine = OnceLock::new();
        Ok(true)
    }

    pub fn path(&self, rel: impl AsRef<Path>) -> PathBuf {
        self.home.path(rel)
    }

    /// 指定資料目錄與設定 (不寫 `build/`、不偵測容器引擎)：跨程序測試 (`tests/protocol.rs`) 與 daemon 內
    /// 不需要容器引擎的設定變更 (`tune_self`)；其他正式程式一律用 [`Context::load`]。
    pub fn with(home: Home, cfg: Config) -> Self {
        Self {
            home,
            cfg,
            engine: OnceLock::new(),
            applied: RwLock::new(None),
        }
    }

    /// 測試用：指定資料目錄與設定 (不偵測容器引擎)，並寫出 `build/`。
    #[cfg(test)]
    pub fn for_test(home: Home, cfg: Config) -> Self {
        assets::write_build_dir(&home.build_dir(), &cfg, None).unwrap();
        Self::with(home, cfg)
    }

    /// 容器引擎；compose 的所有變數在這裡一次設定。
    pub fn engine(&self) -> Result<&Engine> {
        if let Some(e) = self.engine.get() {
            return Ok(e);
        }
        // 單元測試不碰主機的容器引擎：有 docker、podman 時 (例如 CI runner) 偵測可能等到 15 秒的逾時
        if cfg!(test) {
            return Err(crate::error::Error::new("no container engine in unit tests"));
        }
        let kind = detect_engine(&self.home, self.cfg.engine, probe_engine)?;
        let engine = self.engine_with(kind, &self.cfg)?;
        Ok(self.engine.get_or_init(|| engine))
    }

    /// 以 `cfg` 的 compose 變數建立 `kind` 引擎
    fn engine_with(&self, kind: engine::Kind, cfg: &Config) -> Result<Engine> {
        let mut env = compose_env(&self.home, cfg)?;
        // agent.cpus 超過引擎 (Podman machine、Docker Desktop VM) 的 CPU 數時，容器會建立失敗：調降並警告
        if let Some((_, v)) = env.iter_mut().find(|(k, _)| k == "URAN_AGENT_CPUS") {
            let (cpus, warning) = clamp_cpus(v, engine_cpus(kind));
            if let Some(w) = warning {
                eprintln!("[uran] warning: {w}");
            }
            *v = cpus;
        }
        Ok(Engine::new(kind, &self.home.build_dir()).with_env(env))
    }

    /// 目前套用的設定：daemon 執行中換過 ([`Context::apply`]) 時是新的，否則是 `cfg`
    pub fn applied(&self) -> Arc<Config> {
        match &*self.applied.read().unwrap_or_else(|e| e.into_inner()) {
            Some(a) => a.cfg.clone(),
            None => Arc::new(self.cfg.clone()),
        }
    }

    /// 換上新的設定。`engine` 帶新的 compose 變數，種類不變 (換引擎要重啟 daemon)
    fn apply(&self, cfg: Config, engine: Engine) {
        *self.applied.write().unwrap_or_else(|e| e.into_inner()) = Some(Applied {
            cfg: Arc::new(cfg),
            engine,
        });
    }

    /// 已偵測的引擎，帶目前套用的 compose 變數；還沒偵測時為 `None`
    fn applied_engine(&self) -> Option<Engine> {
        match &*self.applied.read().unwrap_or_else(|e| e.into_inner()) {
            Some(a) => Some(a.engine.clone()),
            None => self.engine.get().cloned(),
        }
    }

    /// 含選用 profile (`db`、`gitlab`、`edit`) 的 compose 指令 (status、down、logs 需涵蓋它們)。
    pub fn compose_all(&self) -> Result<std::process::Command> {
        Ok(compose_all_of(self.engine()?))
    }

    /// 建置用的 compose：WebUI 停用時不含 `web` profile (不建置 titania，建置時不需要 npm registry)。
    pub fn compose_build(&self) -> Result<std::process::Command> {
        let mut cmd = self.engine()?.compose();
        cmd.args([
            "--profile",
            DB_PROFILE,
            "--profile",
            GITLAB_PROFILE,
            "--profile",
            EDIT_PROFILE,
        ]);
        if self.cfg.web.enabled {
            cmd.args(["--profile", WEB_PROFILE]);
        }
        if self.cfg.sca.enabled {
            cmd.args(["--profile", SCA_PROFILE]);
        }
        if crate::uplink::on(&self.cfg) {
            cmd.args(["--profile", UPLINK_PROFILE]);
        }
        if crate::uplink::guests(&self.cfg).next().is_some() {
            cmd.args(["--profile", HOSTS_PROFILE]);
        }
        Ok(cmd)
    }

    /// 依設定需要執行的常駐服務。
    pub fn services(&self) -> Vec<Service> {
        services_for(&self.home, &self.cfg)
    }
}

/// 設定要啟動的服務。
pub fn services_for(home: &Home, cfg: &Config) -> Vec<Service> {
    let mut out = Service::BASE.to_vec();
    if cfg.db.enabled {
        out.push(Service::Db);
    }
    // GitLab connector：啟用且 token 已設定時 (token 未設定時 daemon 會提示)
    if cfg.gitlab.enabled && secrets::is_set(home, "gitlab-bot-token").unwrap_or(false) {
        out.extend([Service::EgressOberon, Service::Oberon]);
    }
    // GitHub connector：啟用且 App 的私鑰已設定時
    if crate::github::ready(home, cfg) {
        out.extend([Service::EgressGithub, Service::OberonGithub]);
    }
    if cfg.sca.enabled {
        out.extend([Service::EgressCressida, Service::Cressida]);
    }
    if crate::uplink::on(cfg) {
        out.push(Service::Uplink);
    }
    if crate::uplink::guests(cfg).next().is_some() {
        out.extend([Service::EgressHosts, Service::Outlet]);
    }
    // WebUI：啟用且已設定密碼時 (未設定時 daemon 會記錄原因)
    if cfg.web.enabled && secrets::is_set(home, web::PASSWORD_SECRET).unwrap_or(false) {
        out.push(Service::Titania);
    }
    out
}

/// [`Context::compose_all`] 的指令 (轉送的執行緒以複製的 [`Engine`] 每條連線建立一次)
pub fn compose_all_of(engine: &Engine) -> std::process::Command {
    let mut cmd = engine.compose();
    cmd.args([
        "--profile",
        DB_PROFILE,
        "--profile",
        GITLAB_PROFILE,
        "--profile",
        EDIT_PROFILE,
        "--profile",
        WEB_PROFILE,
        "--profile",
        GITHUB_PROFILE,
        "--profile",
        GITHUB_FETCH_PROFILE,
        "--profile",
        COMPONENTS_PROFILE,
        "--profile",
        SCA_PROFILE,
        "--profile",
        HTTPS_PROFILE,
        "--profile",
        DB_RELAY_PROFILE,
        "--profile",
        UPLINK_PROFILE,
        "--profile",
        HOSTS_PROFILE,
    ]);
    cmd
}

/// compose 檔中所有 `${...}` 的值：一律明確設定 (空字串也設)，不讓 compose 採用主機環境或 `.env`。
/// 路徑在 `uran start`、`uran agent` 時由 [`agent::prepare`] 檢查並建立。
pub fn compose_env(home: &Home, cfg: &Config) -> Result<Vec<(String, String)>> {
    let secret = |name: &str| -> Result<String> { Ok(secrets::get(home, name)?.unwrap_or_default()) };
    // db 未啟用時不產生密碼 (compose 仍需要值才能解析)
    let db_secret = |name: &str| -> Result<String> {
        if cfg.db.enabled {
            secrets::get_or_generate(home, name)
        } else {
            Ok("disabled".into())
        }
    };
    let agent_home = agent::agent_home_path(home);
    // agent home 尚未建立時以資料目錄的擁有者為準 (兩者都由目前使用者建立)
    let (uid, gid) = container_ids(home)?;
    let pairs: Vec<(&str, String)> = vec![
        ("URAN_HOME_ID", home_id(home)),
        ("URAN_WORKSPACE", agent::workspace_path(cfg)?.display().to_string()),
        ("URAN_AGENT_HOME", agent_home.display().to_string()),
        ("URAN_MIRRORS", agent::mirrors_path(home).display().to_string()),
        (
            "URAN_MIRRORS_GITHUB",
            agent::github_mirrors_path(home).display().to_string(),
        ),
        ("URAN_HANDOFF", handoff::dir(home).display().to_string()),
        ("URAN_UPLOADS", uploads::dir(home).display().to_string()),
        ("URAN_SECRET_FILES", env_secret_files::dir(home).display().to_string()),
        (
            "URAN_AGENT_CLAUDE",
            agent::agent_claude_path(home).display().to_string(),
        ),
        ("URAN_CLAUDE_DIR", crate::claude::dir(home).display().to_string()),
        (
            "URAN_AGENTS_DIR",
            home.path(crate::claude::AGENTS_DIR).display().to_string(),
        ),
        (
            "URAN_ENVIRONMENTS_DIR",
            home.path(crate::claude::ENVIRONMENTS_DIR).display().to_string(),
        ),
        (
            "URAN_CLAUDE_EDIT",
            claude_edit::staging_path(home).display().to_string(),
        ),
        (
            "URAN_CLAUDE_EDIT_WORKSPACE",
            claude_edit::workspace_path(home).display().to_string(),
        ),
        // github-fetch 的輸出目錄：`uran claude add github:…` 執行時才指定 (平常不掛載任何東西)
        ("URAN_GITHUB_OUT", "/nonexistent".to_string()),
        // 環境元件的 Rust：安裝時才指定官方 image 的 digest
        ("URAN_ENV_RUST_IMAGE", "localhost/uran-none".to_string()),
        // 搬移 Agent 的檔案時才指定 (`vm_files`)
        ("URAN_VM_VOLUME", "uran-files-none".to_string()),
        ("URAN_VM_OWNER", "1000:1000".to_string()),
        ("URAN_UID", uid.to_string()),
        ("URAN_GID", gid.to_string()),
        // 有 SSH 金鑰時 agent image 才裝 openssh-client；ssh 要求執行的 uid 在 /etc/passwd
        (
            "URAN_SSH",
            if cfg.ssh.is_empty() {
                String::new()
            } else {
                uid.to_string()
            },
        ),
        ("ANTHROPIC_API_KEY", secret("anthropic-api-key")?),
        ("CLAUDE_CODE_OAUTH_TOKEN", secret("claude-oauth-token")?),
        ("POSTGRES_PASSWORD", db_secret("db-password")?),
        ("AGENT_DB_PASSWORD", db_secret("db-agent-password")?),
    ];
    Ok(pairs
        .into_iter()
        .chain(settings_env(cfg)?)
        .map(|(k, v)| (k.to_string(), v))
        .collect())
}

/// compose 變數中來自 `agent.*` 設定的部分 (秘密與路徑以外)：值改變時 agent 容器要重建。
/// core daemon 也以這些值重建 agent 容器 (Auto、WebUI)，所以也列入 daemon 的 [`daemon::config_stamp`]：
/// `uran start` 以新的值重建容器時一併重啟 daemon，兩邊不會以不同的值互相重建
pub fn settings_env(cfg: &Config) -> Result<Vec<(&'static str, String)>> {
    Ok(vec![
        ("GIT_USER_NAME", cfg.agent.git_user_name.clone()),
        ("GIT_USER_EMAIL", cfg.agent.git_user_email.clone()),
        ("URAN_AGENT_MEMORY", cfg.agent.memory.clone()),
        ("URAN_AGENT_CPUS", cfg.agent.cpus.clone()),
        ("URAN_APT_PACKAGES", cfg.agent.apt_packages_arg()?),
        ("URAN_LSP", cfg.agent.lsp_arg()?),
        ("URAN_VM_CACHE", if cfg.agent.vm_cache { "1" } else { "" }.to_string()),
        ("URAN_NPM_MIN_AGE_DAYS", cfg.agent.npm_min_age_days.to_string()),
    ])
}

/// 引擎可用的 CPU 數 (VM 內的數量，不一定等於主機)；查不到時為 `None`。
pub(super) fn engine_cpus(k: engine::Kind) -> Option<u32> {
    let format = match k {
        engine::Kind::Docker => "{{.NCPU}}",
        engine::Kind::Podman => "{{.Host.CPUs}}",
    };
    process::output_within(
        std::process::Command::new(k.program()).args(["info", "--format", format]),
        std::time::Duration::from_secs(15),
    )?
    .trim()
    .parse()
    .ok()
}

/// 設定的 CPU 數超過引擎可用的數量時調降為可用數量；查不到可用數量時照設定 (由引擎自行拒絕)。
pub fn clamp_cpus(configured: &str, available: Option<u32>) -> (String, Option<String>) {
    match (configured.parse::<f64>(), available) {
        (Ok(want), Some(have)) if have > 0 && want > f64::from(have) => (
            have.to_string(),
            Some(format!(
                "agent.cpus = {configured} exceeds the {have} CPUs available to the container engine; using {have}"
            )),
        ),
        _ => (configured.to_string(), None),
    }
}

/// agent 容器的使用者：agent home 的擁有者，還沒建立時為資料目錄的
fn container_ids(home: &Home) -> Result<(u32, u32)> {
    agent::owner_ids(&agent::agent_home_path(home)).or_else(|_| agent::owner_ids(&home.root))
}

/// 上次啟動服務的容器引擎 (`podman`、`docker`)；`uran down` 時清除
pub(super) const ENGINE_FILE: &str = "state/engine";

/// [`ENGINE_FILE`] 記錄的引擎；沒有或不認得時為 `None`
pub(super) fn last_engine(home: &Home) -> Option<engine::Kind> {
    let name = std::fs::read_to_string(home.path(ENGINE_FILE)).ok()?;
    [engine::Kind::Podman, engine::Kind::Docker]
        .into_iter()
        .find(|k| k.program() == name.trim())
}

/// 決定引擎：`engine = auto` 而且上次使用的引擎仍可用時沿用它 (容器與 daemon 都在那裡，
/// 不因另一個引擎後來啟動而換過去)，否則依 [`engine::detect`]
fn detect_engine(
    home: &Home,
    pref: crate::config::EnginePref,
    probe: impl Fn(engine::Kind) -> engine::Availability,
) -> Result<engine::Kind> {
    if pref == crate::config::EnginePref::Auto
        && let Some(last) = last_engine(home)
        && probe(last) == engine::Availability::Ready
    {
        return Ok(last);
    }
    engine::detect(pref, probe)
}

/// 引擎狀態：`compose version` 可執行才算安裝，且必須是 Docker Compose ([`engine::supported_compose`])；
/// `info` 在時限內成功才算服務在執行
/// (Podman machine 停著或 Docker daemon 沒開時 `info` 會失敗或卡住)。
/// Podman 另外要求 API socket 存在：Linux 上 podman 不需要服務也能 `info`，
/// 但 `podman compose` 交給 docker-compose 時需要 socket。
fn probe_engine(k: engine::Kind) -> engine::Availability {
    use std::process::Command;
    use std::time::Duration;
    let Some(version) = process::output_within(
        Command::new(k.program()).args(["compose", "version"]),
        Duration::from_secs(15),
    ) else {
        return engine::Availability::Missing;
    };
    if !engine::supported_compose(&version) {
        return engine::Availability::UnsupportedCompose;
    }
    let ready = match k {
        engine::Kind::Docker => process::succeeds_within(Command::new("docker").arg("info"), Duration::from_secs(15)),
        engine::Kind::Podman => process::output_within(
            Command::new("podman").args(["info", "--format", "{{.Host.RemoteSocket.Exists}}"]),
            Duration::from_secs(15),
        )
        .is_some_and(|out| out.trim() == "true"),
    };
    if ready {
        engine::Availability::Ready
    } else {
        engine::Availability::NotRunning
    }
}

/// 資料目錄的識別 (服務容器的 `io.uran.home` 標籤)。
pub fn home_id(home: &Home) -> String {
    assets::sha256_hex(home.root.as_os_str().as_encoded_bytes())[..16].to_string()
}

pub fn run(command: Command) -> Result<ExitCode> {
    // 每次連線都執行：不讀設定、不寫 build 目錄
    if let Command::Host {
        cmd: crate::cli::HostCmd::Serve { key },
    } = &command
    {
        return hosts::serve_stdio(key);
    }
    let mut ctx = Context::load()?;
    host_follow::guard_cli(&ctx, &command)?;
    if !matches!(
        command,
        Command::Package {
            cmd: crate::cli::PackageCmd::Learn { .. }
        }
    ) {
        learn::expire(&mut ctx);
        learn::notice(&ctx.home);
    }
    match command {
        Command::Start { rebuild } => {
            encrypt::wait_unlocked(&ctx.home);
            restart::begin(&ctx.home);
            let result = agent::ensure_default_agent(&mut ctx).and_then(|()| services::start(&mut ctx, rebuild));
            restart::finish(&ctx.home, &result);
            result
        }
        Command::Stop => services::stop(&ctx),
        Command::Down => services::down(&ctx),
        Command::Agent {
            edit_claude: true,
            no_ask,
            ..
        } => return claude_edit::run(&ctx, !no_ask),
        Command::Agent {
            name: Some(name),
            remove: true,
            ..
        } => agent::remove_cli(&mut ctx, &name),
        Command::Agent {
            name: Some(name),
            rename: Some(new),
            ..
        } => agent::rename_cli(&mut ctx, &name, &new),
        Command::Agent {
            name: Some(name),
            files: Some(to),
            yes,
            ..
        } => return vm_files::cli(&mut ctx, &name, &to, yes).map(|()| ExitCode::SUCCESS),
        Command::Agent {
            name: Some(name),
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
            ..
        } if model.is_some()
            || permission_mode.is_some()
            || coordinate.is_some()
            || mcp.is_some()
            || modes.is_some()
            || thread_depth.is_some()
            || effort.is_some()
            || parallel.is_some()
            || subagent_model.is_some()
            || compact.is_some()
            || pending_approvals.is_some()
            || pending_per_action.is_some()
            || yes =>
        {
            agent::set_cli(
                &mut ctx,
                &name,
                agent::AgentSet {
                    model: model.as_deref(),
                    permission_mode: permission_mode.as_deref(),
                    coordinate: coordinate.as_deref(),
                    mcp: mcp.as_deref(),
                    modes: modes.as_deref(),
                    thread_depth,
                    effort: effort.as_deref(),
                    parallel,
                    subagent_model: subagent_model.as_deref(),
                    compact: compact.map(|c| c == "on"),
                    pending_approvals,
                    pending_per_action,
                    yes,
                },
            )
        }
        Command::Agent {
            name,
            remote: true,
            args,
            ..
        } => return agent::run(&mut ctx, name.as_deref(), agent::Program::Remote, &args),
        Command::Agent { name, shell, args, .. } => {
            let program = if shell {
                agent::Program::Shell
            } else {
                agent::Program::Claude
            };
            return agent::run(&mut ctx, name.as_deref(), program, &args);
        }
        Command::Forward {
            container_port,
            host_port,
            env,
            https,
        } => {
            return match https {
                Some(name) => https_forward::run(&ctx, &env, container_port, &name),
                None => forward::run(&ctx, &env, container_port, host_port),
            };
        }
        Command::Status => services::status(&ctx),
        Command::Update { what } => update::run(&mut ctx, what),
        Command::Task { cmd } => task::run(&ctx, cmd),
        Command::Approval { cmd } => task::approval(&ctx, cmd),
        Command::Decoy { cmd } => match cmd {
            crate::cli::DecoyCmd::List => decoy::cli(&ctx, None),
            crate::cli::DecoyCmd::Ack { environment } if crate::agents::valid_name(&environment) => {
                decoy::cli(&ctx, Some(&environment))
            }
            crate::cli::DecoyCmd::Ack { environment } => Err(crate::error::Error::new(format!(
                "invalid environment name {environment:?}"
            ))),
        },
        Command::Env { cmd } => envs::run(&mut ctx, cmd),
        Command::Chat { cmd } => chat::cli(&ctx, cmd),
        Command::Schedule { cmd } => schedules::cli(&ctx, cmd),
        Command::Flow { cmd } => flow_cli::cli(&ctx, cmd),
        Command::Confirmations { cmd } => confirmations::cli(&ctx, cmd),
        Command::Improve { cmd } => improve::cli(&ctx, cmd),
        Command::Repo { cmd } => task::repo(&ctx, cmd),
        Command::Daemon => daemon::run(&ctx),
        Command::Audit { args } => return audit::run(&ctx, &args),
        Command::Logs {
            follow,
            service: Some(crate::cli::LogSource::Daemon),
        } => daemon::show_log(&ctx.path(daemon::LOG_FILE), follow),
        Command::Logs {
            follow,
            service: Some(crate::cli::LogSource::Tasks),
        } => daemon::show_log(&ctx.path(task_run::LOG_FILE), follow),
        Command::Logs { follow, service } => services::logs(&ctx, follow, service),
        Command::Network { cmd } => policy::network(&mut ctx, cmd),
        Command::Package { cmd } => policy::package(&mut ctx, cmd),
        Command::Host { cmd } => hosts::run(&mut ctx, cmd),
        Command::Ssh { cmd } => ssh::run(&mut ctx, cmd),
        Command::Permission { cmd } => policy::permission(&mut ctx, cmd),
        Command::Scan { cmd } => tool_scan::cli(&mut ctx, cmd),
        Command::Secret { cmd } => settings::secret(&ctx, cmd),
        Command::Encrypt { cmd } => encrypt::run(&mut ctx, cmd),
        Command::Config { cmd } => settings::config(&mut ctx, cmd),
        Command::Confirm => confirm::run(&mut ctx),
        Command::Claude { cmd } => claude_cmd::run(&ctx, cmd),
        Command::Db { cmd } => settings::db(&mut ctx, cmd),
        Command::Backup { cmd } => backup::run(&mut ctx, cmd),
        Command::Web { cmd } => return web::run(&ctx, cmd),
    }
    .map(|()| ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `engine = auto`：上次使用的引擎還能用時沿用 (Podman 後來才啟動也不換過去)；不能用、沒有紀錄或明確指定時照偵測規則
    #[test]
    fn auto_keeps_the_engine_in_use() {
        use crate::config::EnginePref;
        use engine::{Availability::*, Kind};
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        let probe = |podman, docker| {
            move |k| match k {
                Kind::Podman => podman,
                Kind::Docker => docker,
            }
        };
        let auto = |p, d| detect_engine(&home, EnginePref::Auto, probe(p, d)).unwrap();
        assert_eq!(auto(Ready, Ready), Kind::Podman, "nothing recorded");
        std::fs::write(home.path(ENGINE_FILE), "docker\n").unwrap();
        assert_eq!(auto(Ready, Ready), Kind::Docker);
        assert_eq!(auto(Ready, NotRunning), Kind::Podman);
        let podman = detect_engine(&home, EnginePref::Podman, probe(Ready, Ready));
        assert_eq!(podman, Ok(Kind::Podman), "explicit setting wins");
        for bad in ["", "Docker", "docker x", "../podman"] {
            std::fs::write(home.path(ENGINE_FILE), bad).unwrap();
            assert_eq!(last_engine(&home), None, "{bad:?}");
        }
    }

    #[test]
    fn agent_cpus_are_clamped_to_the_engine() {
        // 未超過、剛好等於：照設定
        assert_eq!(clamp_cpus("4", Some(8)), ("4".to_string(), None));
        assert_eq!(clamp_cpus("4", Some(4)), ("4".to_string(), None));
        assert_eq!(clamp_cpus("1.5", Some(2)), ("1.5".to_string(), None));
        // 超過 (含小數)：調降為可用數量並警告
        let (v, w) = clamp_cpus("4", Some(2));
        assert_eq!(v, "2");
        assert!(w.unwrap().contains("exceeds the 2 CPUs"));
        assert_eq!(clamp_cpus("2.5", Some(2)).0, "2");
        // 查不到或回報 0：照設定，由引擎決定
        assert_eq!(clamp_cpus("4", None), ("4".to_string(), None));
        assert_eq!(clamp_cpus("4", Some(0)), ("4".to_string(), None));
    }

    /// compose 的 workspace 掛載 (agent、oberon 的 `${URAN_WORKSPACE}`) 使用設定的位置
    #[test]
    fn compose_mounts_the_configured_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        let get = |cfg: &Config| {
            compose_env(&home, cfg)
                .unwrap()
                .into_iter()
                .find(|(k, _)| k == "URAN_WORKSPACE")
                .unwrap()
                .1
        };
        let cfg = Config::with_workspace(Some("/Volumes/Work/agents"));
        assert_eq!(get(&cfg), "/Volumes/Work/agents");
        let mirrors = compose_env(&home, &Config::default())
            .unwrap()
            .into_iter()
            .find(|(k, _)| k == "URAN_MIRRORS")
            .unwrap()
            .1;
        assert_eq!(mirrors, home.path(crate::home::MIRRORS).display().to_string());
        assert!(get(&Config::default()).ends_with("/uran-workspace"));
        // 格式不對的值 (手動修改 settings.toml)：不產生 compose 變數 (fail closed)
        for bad in ["relative", "/a/../b", "/a,b", "/a:b", "/a\nb", "/"] {
            let cfg = Config::with_workspace(Some(bad));
            assert!(compose_env(&home, &cfg).is_err(), "{bad:?}");
        }
    }

    /// agent image 的 build arg：以單一空白分隔；不合法的清單 (手動修改 settings.toml) 不產生 compose 變數
    #[test]
    fn apt_packages_build_arg_is_exact_and_checked() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        let get = |pkgs: &[&str]| {
            let mut cfg = Config::default();
            cfg.agent.apt_packages = pkgs.iter().map(|p| p.to_string()).collect();
            compose_env(&home, &cfg).map(|env| env.into_iter().find(|(k, _)| k == "URAN_APT_PACKAGES").unwrap().1)
        };
        assert_eq!(get(&[]).unwrap(), "");
        assert_eq!(get(&["ffmpeg"]).unwrap(), "ffmpeg");
        assert_eq!(
            get(&["ffmpeg", "imagemagick", "g++", "libc6-dev"]).unwrap(),
            "ffmpeg imagemagick g++ libc6-dev"
        );
        for bad in [
            &["-oDpkg::Pre-Invoke::=id"][..],
            &["--allow-unauthenticated"],
            &["foo bar"],
            &["foo\nbar"],
            &["foo;rm"],
            &["pkg=1.0"],
            &["pkg:amd64"],
            &["ffmpeg", "ffmpeg"],
            &[""],
        ] {
            assert!(get(bad).is_err(), "{bad:?}");
        }
    }

    /// compose 檔中每個 `${VAR` 都由 CLI 明確設定。
    #[test]
    fn every_compose_variable_is_set_by_the_cli() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        let env = compose_env(&home, &Config::default()).unwrap();
        let keys: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
        for file in ["compose.yml", "compose.podman.yml"] {
            let text =
                std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../runtime").join(file)).unwrap();
            for line in text.lines().filter(|l| !l.trim_start().starts_with('#')) {
                let line = line.split(" #").next().unwrap_or(line);
                for part in line.split("${").skip(1) {
                    let name: String = part
                        .chars()
                        .take_while(|c| c.is_ascii_uppercase() || *c == '_' || c.is_ascii_digit())
                        .collect();
                    assert!(
                        keys.contains(&name.as_str()),
                        "{file}: ${{{name}}} is not set by compose_env"
                    );
                }
            }
        }
    }
}

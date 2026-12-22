//! `uran env`：Environment (agent 容器、對外網域與套件白名單、生命週期) 的管理，與核准後的設定變更
//! (`request_package` 核准後加入白名單、`transfer_task` 核准後轉移)。
//!
//! Environment 的網域與套件改變時重寫 `build/` (egress 的 `access.conf`、`config/egress/`、portia.toml) 並套用到
//! egress (熱載) 與 portia (重建)；新增的 Environment 的容器在第一次使用時建立 (`uran agent`、Auto)。

use serde_json::json;

use super::{Context, policy, services};
use crate::agents::{self, EnvironmentConfig, Inherit};
use crate::cli::{EnvCmd, Service};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::sanitize::terminal_safe;
use crate::tasks::Store;

pub fn run(ctx: &mut Context, cmd: EnvCmd) -> Result<()> {
    // 變更：取得全域鎖並重讀 settings.toml (不覆蓋 WebUI 或其他指令同時的變更)
    let _lock = match cmd {
        EnvCmd::List => None,
        _ => Some(policy::lock_and_reload(ctx)?),
    };
    match cmd {
        EnvCmd::List => {
            list(ctx);
            Ok(())
        }
        EnvCmd::Add { name } => {
            if !agents::valid_name(&name) || name == agents::DEFAULT_ENV {
                return Err(Error::new(
                    "environment names are [a-z][a-z0-9-]{0,31} (default always exists)",
                ));
            }
            let mut cfg = ctx.cfg.clone();
            if cfg.environments.contains_key(&name) {
                return Err(Error::new(format!("environment {name} already exists")));
            }
            check_no_stale_lock(&ctx.home, &name)?;
            let slot = agents::next_slot(&cfg.environments)?;
            cfg.environments.insert(
                name.clone(),
                EnvironmentConfig {
                    slot,
                    ..Default::default()
                },
            );
            save(ctx, cfg, json!({"key": "environments", "op": "add", "value": name}))?;
            crate::claude::ensure_environment_memory(&ctx.home, &name)?;
            println!("added environment {name} (domains and packages inherit the global lists)");
            Ok(())
        }
        EnvCmd::Remove { name } => {
            let store = Store::open(&ctx.home)?;
            let mut cfg = ctx.cfg.clone();
            check_removable(ctx, &cfg, &store, &name)?;
            remove_environment(ctx, &mut cfg, &name)?;
            save(ctx, cfg, json!({"key": "environments", "op": "remove", "value": name}))?;
            println!("removed environment {name}");
            Ok(())
        }
        EnvCmd::Rename { name, new } => {
            let store = Store::open(&ctx.home)?;
            let mut cfg = ctx.cfg.clone();
            rename_environment(ctx, &mut cfg, &store, &name, &new)?;
            if let Err(e) = save(
                ctx,
                cfg,
                json!({"key": "environments", "op": "rename", "value": name, "to": new}),
            ) {
                revert_rename(ctx, &name, &new);
                return Err(e);
            }
            rename_chats(&store, &name, &new);
            println!("renamed environment {name} to {new}");
            Ok(())
        }
        EnvCmd::Set { name, key, value, yes } => {
            let mut cfg = ctx.cfg.clone();
            let old = agents::environment(&cfg.environments, &name)
                .cloned()
                .ok_or_else(|| Error::new(format!("no environment {name}")))?;
            let new = set_field(&old, &key, &value)?;
            new.check(&name)?;
            if loosened(&ctx.cfg, &old, &new) && !yes {
                return Err(Error::new(format!(
                    "this lets agents in {name} reach more domains or packages; add --yes to confirm"
                )));
            }
            cfg.environments.insert(name.clone(), new);
            save(
                ctx,
                cfg,
                json!({"key": format!("environments.{name}.{key}"), "op": "set", "value": value}),
            )?;
            println!("saved");
            Ok(())
        }
        EnvCmd::Claude { name, cmd } => claude_cmd(ctx, &name, cmd),
        EnvCmd::Assign { agent, env, yes } => {
            let agent = super::agent::parse_name(&agent)?.to_string();
            let mut cfg = ctx.cfg.clone();
            if agents::environment(&cfg.environments, &env).is_none() {
                return Err(Error::new(format!("no environment {env}")));
            }
            let from = cfg
                .agents
                .get(&agent)
                .map_or(agents::DEFAULT_ENV.to_string(), |a| a.environment.clone());
            let loosening = moving_loosens(&cfg, &from, &env);
            if loosening && !yes {
                return Err(Error::new(format!(
                    "{env} lets {agent} reach more domains or packages than {from}; add --yes to confirm"
                )));
            }
            cfg.agents.entry(agent.clone()).or_default().environment = env.clone();
            save(
                ctx,
                cfg,
                json!({"key": format!("agents.{agent}.environment"), "op": "set", "value": env, "loosening": loosening}),
            )?;
            println!("{agent} now runs in {env} (from its next session)");
            let running = super::agent::live_session_list(&ctx.path(crate::home::STATE))
                .iter()
                .filter(|s| s.agent == agent && s.environment != env)
                .count();
            if running > 0 {
                println!("{running} running session(s) stay in their environment until they end");
            }
            Ok(())
        }
    }
}

fn list(ctx: &Context) {
    for name in agents::environment_names(&ctx.cfg.environments) {
        let env = agents::environment(&ctx.cfg.environments, &name)
            .cloned()
            .unwrap_or_default();
        let members: Vec<&str> = ctx
            .cfg
            .agents
            .iter()
            .filter(|(_, a)| a.environment == name)
            .map(|(n, _)| n.as_str())
            .collect();
        let pk = |eco| crate::assets::environment_packages(&ctx.cfg, &env, eco).len();
        println!(
            "{name}: domains {} ({}), packages {} (npm {}, nuget {}, pypi {}), requests {}, {}{}; agents: {}",
            env.domains_mode.name(),
            crate::assets::environment_domains(&ctx.cfg, &env).len(),
            env.packages_mode.name(),
            pk(uran_web_proto::Ecosystem::Npm),
            pk(uran_web_proto::Ecosystem::Nuget),
            pk(uran_web_proto::Ecosystem::Pypi),
            env.package_requests,
            env.lifecycle,
            if env.lifecycle == "idle" {
                format!(" after {} min", env.idle_minutes)
            } else {
                String::new()
            },
            if members.is_empty() {
                "-".to_string()
            } else {
                members.join(", ")
            }
        );
    }
}

/// Environment 改名 (呼叫端已持有全域鎖；存檔、稽核、重建由呼叫端做)：default 不可改名；
/// 被誘餌鎖住、容器在執行、有 session、正在讓 Agent 修改 Claude 設定或有待核准的套件、轉送請求時拒絕。
/// 停止的容器先移除 (容器名稱含 Environment 名稱)，搬移 `~/.uran/environments/<名稱>/`，
/// 再改寫設定 (Environment、使用它的 Agent；轉送在 Environment 的設定內，跟著改)
pub fn rename_environment(ctx: &Context, cfg: &mut Config, store: &Store, old: &str, new: &str) -> Result<()> {
    check_rename_names(cfg, old, new)?;
    rename_checked(ctx, cfg, store, old, new)
}

/// 設定存檔後：對話跟著新名稱 (接續的回合在改名後的 Environment 執行)。失敗只警告：那些對話不能接續，要開新對話
pub fn rename_chats(store: &Store, old: &str, new: &str) {
    if let Err(e) = store.chats_rename_environment(old, new) {
        eprintln!(
            "[uran] warning: the chats of {old} still name it, so they cannot be continued: {}",
            crate::sanitize::terminal_safe(&e.0)
        );
    }
}

/// 改名後儲存設定失敗時，把 `~/.uran/environments/<new>/` 搬回 `<old>` (設定仍是舊名稱)
pub fn revert_rename(ctx: &Context, old: &str, new: &str) {
    let root = ctx.home.path(crate::claude::ENVIRONMENTS_DIR);
    let (from, to) = (root.join(new), root.join(old));
    if std::fs::symlink_metadata(&to).is_err() && std::fs::symlink_metadata(&from).is_ok_and(|m| m.file_type().is_dir())
    {
        let _ = std::fs::rename(&from, &to);
    }
}

/// 改名的名稱檢查 (不讀檔案系統、不碰容器)
pub fn check_rename_names(cfg: &Config, old: &str, new: &str) -> Result<()> {
    if old == agents::DEFAULT_ENV {
        return Err(Error::new("the default environment cannot be renamed"));
    }
    if !agents::valid_name(new) || new == agents::DEFAULT_ENV {
        return Err(Error::new(
            "environment names are [a-z][a-z0-9-]{0,31} (default always exists)",
        ));
    }
    if old == new {
        return Err(Error::new("the new name is the same as the old one"));
    }
    if !cfg.environments.contains_key(old) {
        return Err(Error::new(format!("no environment {old}")));
    }
    if cfg.environments.contains_key(new) {
        return Err(Error::new(format!("environment {new} already exists")));
    }
    Ok(())
}

/// 改名與刪除共同的前提 (不改變任何東西、不碰容器)：
/// - 沒有被誘餌鎖住 (改名或刪除會略過「確認並寫稽核」才解鎖的流程：先 `uran decoy ack`)；鎖檔讀不到時拒絕
/// - 沒有它的 package 與轉送待核准 (detail：`<Environment> …`；核准後會作用在舊名稱或之後同名的另一個 Environment)
/// - Agent 沒有在修改它的 Claude 設定 (含檢視中的提案)
/// - 沒有 session
pub fn check_environment_changeable(ctx: &Context, store: &Store, env: &str) -> Result<()> {
    let locks = super::decoy::locks(&ctx.home).map_err(|e| {
        Error::new(format!(
            "cannot read the decoy locks ({}); refusing to change {env}",
            e.0
        ))
    })?;
    if let Some(x) = locks.get(env) {
        return Err(Error::new(format!(
            "environment {env} is locked: a decoy file ({}) was touched at {}; check the audit log, then run `uran decoy ack {env}` first",
            x.path, x.at
        )));
    }
    let prefix = format!("{env} ");
    if let Some(a) = store.approvals(false)?.iter().find(|a| {
        matches!(
            a.action.as_str(),
            super::daemon::PACKAGE_ACTION | super::daemon::FORWARD_ACTION
        ) && a.detail.starts_with(&prefix)
    }) {
        return Err(Error::new(format!(
            "{env} has pending {} request {}; decide it first",
            a.action, a.id
        )));
    }
    if crate::env_claude::editing(&ctx.home, env) || crate::env_claude::proposal_dir(&ctx.home, env).exists() {
        return Err(Error::new(format!(
            "agents are allowed to edit the Claude settings of {env}; finish it first"
        )));
    }
    services::check_environment_removable(ctx, env)
}

/// 新的名稱 (新增、改名) 不可有之前留下的誘餌鎖 (例如舊版刪除時留下的)：否則一建立就被鎖住；
/// 確認後以 `uran decoy ack` 解除。鎖檔讀不到時拒絕
pub fn check_no_stale_lock(home: &crate::home::Home, env: &str) -> Result<()> {
    let locks = super::decoy::locks(home)
        .map_err(|e| Error::new(format!("cannot read the decoy locks ({}); refusing to use {env}", e.0)))?;
    if locks.contains_key(env) {
        return Err(Error::new(format!(
            "a decoy lock for {env} remains from an earlier environment; check the audit log, then run `uran decoy ack {env}` first"
        )));
    }
    Ok(())
}

/// 刪除的檢查 (不改變任何東西；稽核在這之後)：default 不可刪、沒有 Agent 使用、存在，與 [`check_environment_changeable`]
pub fn check_removable(ctx: &Context, cfg: &Config, store: &Store, name: &str) -> Result<()> {
    if name == agents::DEFAULT_ENV {
        return Err(Error::new("the default environment cannot be removed"));
    }
    if let Some((a, _)) = cfg.agents.iter().find(|(_, a)| a.environment == name) {
        return Err(Error::new(format!(
            "agent {a} uses {name}; move it first (uran env assign {a} default)"
        )));
    }
    if !cfg.environments.contains_key(name) {
        return Err(Error::new(format!("no environment {name}")));
    }
    check_environment_changeable(ctx, store, name)
}

/// 刪除 (呼叫端已持有全域鎖並呼叫過 [`check_removable`]；存檔由呼叫端做)：移除容器與
/// `~/.uran/environments/<名稱>/` (之後同名的 Environment 不繼承舊的 CLAUDE.md 與 settings.json)，再從設定移除
pub fn remove_environment(ctx: &Context, cfg: &mut Config, name: &str) -> Result<()> {
    services::remove_environment_container(ctx, name)?;
    remove_environment_dir(&ctx.home, name)?;
    cfg.environments.remove(name);
    Ok(())
}

/// 移除 `~/.uran/environments/<名稱>/`：名稱必須合法 (不含 `/`、`.`)，只在資料目錄內；
/// 是 symlink 或檔案時只移除它本身，不跟隨
pub fn remove_environment_dir(home: &crate::home::Home, env: &str) -> Result<()> {
    if !agents::valid_name(env) || env == agents::DEFAULT_ENV {
        return Err(Error::new(format!("invalid environment name {env:?}")));
    }
    let p = home.path(crate::claude::ENVIRONMENTS_DIR).join(env);
    match std::fs::symlink_metadata(&p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io(p.display(), e)),
        Ok(m) if m.file_type().is_dir() => std::fs::remove_dir_all(&p).map_err(|e| Error::io(p.display(), e)),
        Ok(_) => std::fs::remove_file(&p).map_err(|e| Error::io(p.display(), e)),
    }
}

fn rename_checked(ctx: &Context, cfg: &mut Config, store: &Store, old: &str, new: &str) -> Result<()> {
    check_environment_changeable(ctx, store, old)?;
    check_no_stale_lock(&ctx.home, new)?;
    if services::environment_running(ctx, old)? {
        return Err(Error::new(format!(
            "the container of {old} is running; stop it first (uran stop, or wait for its idle stop)"
        )));
    }
    let root = ctx.home.path(crate::claude::ENVIRONMENTS_DIR);
    let (from, to) = (root.join(old), root.join(new));
    if std::fs::symlink_metadata(&to).is_ok() {
        return Err(Error::new(format!("{} already exists", to.display())));
    }
    services::remove_environment_container(ctx, old)?;
    if std::fs::symlink_metadata(&from).is_ok_and(|m| m.file_type().is_dir()) {
        std::fs::rename(&from, &to).map_err(|e| Error::io(from.display(), e))?;
    }
    let entry = cfg.environments.remove(old).expect("checked above");
    cfg.environments.insert(new.to_string(), entry);
    for a in cfg.agents.values_mut().filter(|a| a.environment == old) {
        a.environment = new.to_string();
    }
    crate::claude::ensure_environment_memory(&ctx.home, new)?;
    Ok(())
}

/// 一個欄位的新值 (清單以空白或 `,` 分隔)
pub fn set_field(old: &EnvironmentConfig, key: &str, value: &str) -> Result<EnvironmentConfig> {
    let mut e = old.clone();
    let list = || -> Vec<String> {
        value
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    };
    let mode = || match value {
        "inherit" => Ok(Inherit::Inherit),
        "append" => Ok(Inherit::Append),
        "ignore" => Ok(Inherit::Ignore),
        _ => Err(Error::new(format!("{key} must be inherit, append or ignore"))),
    };
    match key {
        "domains_mode" => e.domains_mode = mode()?,
        "packages_mode" => e.packages_mode = mode()?,
        "domains" => {
            e.domains = list()
                .iter()
                .map(|d| super::policy::parse_domain(d).map(|(d, _)| d))
                .collect::<Result<_>>()?
        }
        "npm" => e.npm = list(),
        "nuget" => e.nuget = list(),
        "pypi" => e.pypi = list(),
        "package_requests" => e.package_requests = value.to_string(),
        "lifecycle" => e.lifecycle = value.to_string(),
        "idle_minutes" => {
            e.idle_minutes = value
                .parse()
                .map_err(|_| Error::new("idle_minutes must be a number of minutes"))?
        }
        "forwards" => {
            e.forwards = list()
                .iter()
                .map(|p| p.parse::<u16>().map_err(|_| Error::new(format!("invalid port {p:?}"))))
                .collect::<Result<_>>()?
        }
        _ => {
            return Err(Error::new(
                "key must be domains_mode, packages_mode, domains, npm, nuget, pypi, package_requests, lifecycle, idle_minutes or forwards",
            ));
        }
    }
    Ok(e)
}

/// Environment 的變更是放寬：實際的網域或套件多了任何一個
pub fn loosened(cfg: &Config, old: &EnvironmentConfig, new: &EnvironmentConfig) -> bool {
    let more = |a: Vec<String>, b: Vec<String>| b.iter().any(|x| !a.contains(x));
    // 永久轉送多了 port
    new.forwards.iter().any(|p| !old.forwards.contains(p))
        || more(
            crate::assets::environment_domains(cfg, old),
            crate::assets::environment_domains(cfg, new),
        )
        || uran_web_proto::Ecosystem::ALL.into_iter().any(|eco| {
            more(
                crate::assets::environment_packages(cfg, old, eco),
                crate::assets::environment_packages(cfg, new, eco),
            )
        })
}

/// `uran env claude <名稱> …`
fn claude_cmd(ctx: &mut Context, env: &str, cmd: crate::cli::EnvClaudeCmd) -> Result<()> {
    use crate::cli::EnvClaudeCmd;
    use crate::env_claude as ec;
    if agents::environment(&ctx.cfg.environments, env).is_none() {
        return Err(Error::new(format!("no environment {env}")));
    }
    match cmd {
        EnvClaudeCmd::Show => {
            let root = ctx.home.root.display().to_string();
            println!("CLAUDE.md (all are loaded, later ones add to earlier ones):");
            println!("  managed       /etc/claude-code/CLAUDE.md (uran's rules)");
            println!("  global        {root}/claude/CLAUDE.md -> /etc/uran/claude/CLAUDE.md");
            println!("  environment   {root}/environments/{env}/CLAUDE.md -> ~/.claude/CLAUDE.md");
            println!("  agent         <workspace>/<agent>/CLAUDE.md");
            println!("settings.json (higher wins for values; permissions: deny > ask > allow at any level):");
            println!("  managed       /etc/claude-code/managed-settings.json");
            println!("  agent         {root}/agents/<agent>/settings.json (--settings)");
            println!(
                "  global + env  {root}/claude/settings.json + {root}/environments/{env}/settings.json -> ~/.claude/settings.json (environment overrides)"
            );
            match ec::load(&ctx.home).envs.get(env) {
                None => println!("agents can change them: no"),
                Some(e) => println!("agents can change them: {:?} ({} min)", e.phase, e.minutes),
            }
            Ok(())
        }
        EnvClaudeCmd::Edit { minutes, yes } => {
            if !yes {
                return Err(Error::new(format!(
                    "agents in {env} could change its ~/.claude/CLAUDE.md and settings.json (hooks, permissions, env) for {minutes} min; \
                     you review the changes afterwards. Add --yes to confirm"
                )));
            }
            ec::request_on(&ctx.home, env, minutes, "cli")?;
            policy::audit(
                ctx,
                json!({"key": format!("environments.{env}.claude"), "op": "edit", "minutes": minutes, "loosening": true}),
            );
            println!(
                "agents in {env} can change its Claude settings once its sessions end (the core daemon applies it within 30 s)"
            );
            Ok(())
        }
        EnvClaudeCmd::Stop => {
            ec::request_off(&ctx.home, env)?;
            policy::audit(
                ctx,
                json!({"key": format!("environments.{env}.claude"), "op": "edit_stop"}),
            );
            println!("stopping once the sessions of {env} end; then review with `uran env claude {env} review`");
            Ok(())
        }
        EnvClaudeCmd::Review { apply, discard } => {
            if apply || discard {
                ec::decide(&ctx.home, env, apply)?;
                policy::audit(
                    ctx,
                    json!({"key": format!("environments.{env}.claude"), "op": if apply { "review_apply" } else { "review_discard" }}),
                );
                println!(
                    "{}",
                    if apply {
                        "applied (new sessions use it)"
                    } else {
                        "discarded"
                    }
                );
                return Ok(());
            }
            let p = ec::read_proposal(&ctx.home, env)?;
            println!(
                "--- settings.json (environment layer)\n{}",
                crate::sanitize::terminal_safe(&p.settings)
            );
            println!("--- CLAUDE.md\n{}", crate::sanitize::terminal_safe(&p.memory));
            for l in &p.lost {
                println!("not applied: {}", crate::sanitize::terminal_safe(l));
            }
            println!("apply with --apply, or --discard");
            Ok(())
        }
    }
}

/// 「讓 Agent 修改 Claude 設定」的階段前進 (daemon 每 30 秒)：Environment 沒有 session 時才生效或收回；
/// 收回時先讀回複本成為提案，再重寫 `build/` (掛載回到唯讀) 並重建執行中的容器
pub fn claude_edit_tick(ctx: &Context) -> Result<()> {
    let sessions = super::agent::live_session_list(&ctx.path(crate::home::STATE));
    let busy = |env: &str| sessions.iter().any(|s| s.environment == env);
    let rebuild = crate::env_claude::advance(&ctx.home, crate::time::now_ms().max(0) as u64 / 1000, &busy)?;
    if rebuild.is_empty() {
        return Ok(());
    }
    let cfg = Config::load_readonly(&ctx.home)?;
    let state = crate::env_claude::load(&ctx.home);
    for env in &rebuild {
        if state.envs.get(env).map(|e| e.phase) == Some(crate::env_claude::Phase::Review) {
            let p = crate::env_claude::collect(&ctx.home, env)?;
            policy::audit(
                ctx,
                json!({"key": format!("environments.{env}.claude"), "op": "edit_end", "lost": p.lost}),
            );
        } else {
            policy::audit(
                ctx,
                json!({"key": format!("environments.{env}.claude"), "op": "edit_start"}),
            );
        }
    }
    crate::assets::write_build_dir(&ctx.home.build_dir(), &cfg, super::learn::portia_until(&ctx.home))?;
    let fresh = super::web::fresh(ctx, cfg);
    let running = services::running_services(&fresh).unwrap_or_default();
    for env in rebuild {
        // 停止中的容器不啟動 (下次使用時以新的掛載建立)
        if running.contains(&agents::service(&env)) {
            services::ensure_agent_container(&fresh, &env)?;
        }
    }
    Ok(())
}

/// Agent 從 `from` 移到 `to`：`to` 的網域或套件比 `from` 多 (放寬)
pub fn moving_loosens(cfg: &Config, from: &str, to: &str) -> bool {
    match (
        agents::environment(&cfg.environments, from),
        agents::environment(&cfg.environments, to),
    ) {
        (Some(a), Some(b)) => loosened(cfg, a, b),
        _ => true,
    }
}

/// 存檔、重寫 `build/`，並套用到執行中的 egress 與 portia (白名單在掛載的檔案)
pub fn save(ctx: &mut Context, cfg: Config, event: serde_json::Value) -> Result<()> {
    cfg.check()?;
    cfg.save(&ctx.home)?;
    ctx.cfg = cfg;
    policy::audit(ctx, event);
    crate::assets::write_build_dir(&ctx.home.build_dir(), &ctx.cfg, super::learn::portia_until(&ctx.home))?;
    apply(ctx)
}

/// 執行中的 egress 熱載 (放行規則 `access.conf` 改變時重建)、portia 重建 (沒在執行時下次 `uran start` 套用)
pub fn apply(ctx: &Context) -> Result<()> {
    if ctx.engine().is_err() {
        return Ok(());
    }
    for s in [Service::Egress, Service::Portia] {
        services::apply(ctx, s)?;
    }
    Ok(())
}

/// 核准後由 uran 直接套用的操作 (其他核准由 agent 重試時使用)
pub const APPLIED_ACTIONS: &[&str] = &[
    super::daemon::PACKAGE_ACTION,
    super::daemon::FORWARD_ACTION,
    super::daemon::TRANSFER_ACTION,
];

/// 已核准、還沒套用 (套用失敗) 的核准：可以再套用一次
pub fn reapplicable(ap: &crate::tasks::Approval) -> bool {
    ap.status == "approved" && APPLIED_ACTIONS.contains(&ap.action.as_str())
}

/// 核准後的設定變更 (核准本身已寫入)：`package` 加入白名單、`forward` 加入轉送、`transfer` 轉移任務。
/// 其他核准由 agent 重試時使用。
///
/// | 失敗 | 結果 |
/// |---|---|
/// | 暫時的 (等鎖逾時、讀不到設定、稽核或存檔失敗) | 保持 approved：daemon 每 30 秒重試 ([`retry_approvals`])，使用者也可再核准一次，過期後停止 |
/// | 不能套用 (內容不合、Environment 已刪除、任務已不是 agent 的) | 改為 denied 並記 `approval_failed`：agent 以 `approval_status` 得知，可重新申請 |
///
/// 狀態在鎖內重查：同時套用 (daemon 重試與使用者核准) 時只有一個生效
pub fn after_approval(ctx: &Context, store: &Store, id: i64) -> Result<Option<String>> {
    let Some(ap) = store.approval(id)? else { return Ok(None) };
    if ap.status != "approved" {
        return Ok(None);
    }
    let still_approved = || -> Result<bool> { Ok(store.approval(id)?.is_some_and(|a| a.status == "approved")) };
    match ap.action.as_str() {
        super::daemon::PACKAGE_ACTION => {
            let mut parts = ap.detail.splitn(3, ' ');
            let (Some(env), Some(eco), Some(name)) = (parts.next(), parts.next(), parts.next()) else {
                return refuse_approved(store, &ap, "invalid package approval");
            };
            let eco = match eco {
                "npm" => uran_web_proto::Ecosystem::Npm,
                "nuget" => uran_web_proto::Ecosystem::Nuget,
                "pypi" => uran_web_proto::Ecosystem::Pypi,
                _ => return refuse_approved(store, &ap, "invalid package approval"),
            };
            // 與其他設定變更互斥，鎖內重讀 (核准期間可能有其他變更)
            let _lock = crate::lock::Lock::wait_at(
                &ctx.path(crate::lock::START_FILE),
                "another uran is starting services",
                30,
            )?;
            if !still_approved()? {
                return Ok(None);
            }
            let mut cfg = Config::load(&ctx.home)?;
            if let Err(e) = add_package(&mut cfg, env, eco, name).and_then(|_| cfg.check()) {
                return refuse_approved(store, &ap, &e.0);
            }
            // 稽核寫不進去就不變更；存檔後立即消耗核准 (之後的步驟失敗也不重複套用)
            audit_required(
                ctx,
                json!({"key": "package", "op": "allow", "ecosystem": eco.name(), "value": name, "environment": env, "approval": id}),
            )?;
            cfg.save(&ctx.home)?;
            store.use_approval(id)?;
            let mut msg = format!("allowed {} {} in {env}", eco.name(), terminal_safe(name));
            let fresh = super::web::fresh(ctx, cfg);
            let applied = crate::assets::write_build_dir(
                &ctx.home.build_dir(),
                &fresh.cfg,
                super::learn::portia_until(&ctx.home),
            )
            .and_then(|_| match fresh.engine() {
                Ok(_) => services::recreate(&fresh, Service::Portia).map(|_| ()),
                Err(_) => Ok(()),
            });
            if let Err(e) = applied {
                msg.push_str(&format!(
                    " (saved; portia not reloaded: {}; run `uran start`)",
                    terminal_safe(&e.0)
                ));
            }
            Ok(Some(msg))
        }
        super::daemon::FORWARD_ACTION => {
            let (Some(env), Some(port)) = ap
                .detail
                .split_once(' ')
                .map(|(e, p)| (Some(e.to_string()), p.parse::<u16>().ok()))
                .unwrap_or((None, None))
            else {
                return refuse_approved(store, &ap, "invalid forward approval");
            };
            let _lock = crate::lock::Lock::wait_at(
                &ctx.path(crate::lock::START_FILE),
                "another uran is starting services",
                30,
            )?;
            if !still_approved()? {
                return Ok(None);
            }
            let mut cfg = Config::load(&ctx.home)?;
            if agents::environment(&cfg.environments, &env).is_none() {
                return refuse_approved(store, &ap, &format!("no environment {env}"));
            }
            let e = cfg.environments.entry(env.clone()).or_default();
            if !e.forwards.contains(&port) {
                e.forwards.push(port);
            }
            if let Err(e) = cfg.check() {
                return refuse_approved(store, &ap, &e.0);
            }
            audit_required(
                ctx,
                json!({"key": format!("environments.{env}.forwards"), "op": "add", "value": port, "approval": id, "loosening": true}),
            )?;
            cfg.save(&ctx.home)?;
            store.use_approval(id)?;
            Ok(Some(format!(
                "port {port} of {env} is forwarded to 127.0.0.1:{port} (permanent; starts within 30 s while uran runs)"
            )))
        }
        super::daemon::TRANSFER_ACTION => {
            // 對方在核准期間關掉任務佇列 (或設定讀不到) 時不轉移 (fail closed)
            let queue = crate::config::Config::load_readonly(&ctx.home)
                .and_then(|cfg| super::daemon::require_task_queue(&cfg, &ap.detail));
            if let Err(e) = queue {
                return refuse_approved(store, &ap, &e.0);
            }
            // 先取用 (同時只有一個成功)，轉移失敗 (任務已不是 agent 的) 時改為 denied
            if !store.take_approval(id)? {
                return Ok(None);
            }
            if let Err(e) = store.transfer(ap.task_id, &ap.agent, &ap.detail, "user") {
                let _ = store.event(ap.task_id, "uran", &format!("approval_failed {id}: {}", e.0));
                let _ = store.refuse_taken(id);
                return Err(Error::new(format!(
                    "approval {id} cannot be applied: {}; it is now denied",
                    e.0
                )));
            }
            Ok(Some(format!(
                "task {} is now queued for {}",
                ap.task_id,
                terminal_safe(&ap.detail)
            )))
        }
        _ => Ok(None),
    }
}

/// 已核准但不能套用：改為 denied、記 `approval_failed` (不再重試)，回傳錯誤
fn refuse_approved(store: &Store, ap: &crate::tasks::Approval, why: &str) -> Result<Option<String>> {
    if store.take_approval(ap.id)? {
        let _ = store.event(ap.task_id, "uran", &format!("approval_failed {}: {why}", ap.id));
        store.refuse_taken(ap.id)?;
    }
    Err(Error::new(format!(
        "approval {} cannot be applied: {why}; it is now denied",
        ap.id
    )))
}

/// 使用者核准 (WebUI、CLI) 後套用：暫時的失敗在訊息註明仍是 approved、會重試
pub fn apply_approval(ctx: &Context, store: &Store, id: i64) -> Result<Option<String>> {
    after_approval(ctx, store, id).map_err(|e| {
        if store
            .approval(id)
            .ok()
            .flatten()
            .is_some_and(|a| a.status == "approved")
        {
            Error::new(format!(
                "{} (still approved: the daemon retries every 30 s until it expires, or approve it again)",
                e.0
            ))
        } else {
            e
        }
    })
}

/// daemon 每 30 秒：已核准、套用失敗 (保持 approved) 的套件、轉送、轉移再套用一次
pub fn retry_approvals(ctx: &Context) {
    // 有 Environment 被誘餌檔鎖住 (或讀不到) 時不自動套用：可能已被入侵，等使用者處理 (fail closed)
    if !super::decoy::locks(&ctx.home).is_ok_and(|l| l.is_empty()) {
        return;
    }
    let Ok(store) = Store::open(&ctx.home) else { return };
    for action in APPLIED_ACTIONS {
        for ap in store.approved(action).unwrap_or_default() {
            match after_approval(ctx, &store, ap.id) {
                Ok(Some(done)) => dlog!("approval {} applied on retry: {done}", ap.id),
                Ok(None) => {}
                Err(e) => dlog!("approval {}: {}", ap.id, terminal_safe(&e.0)),
            }
        }
    }
}

/// 變更前的稽核 (`settings_changed`)：寫不進去就拒絕
fn audit_required(ctx: &Context, fields: serde_json::Value) -> Result<()> {
    crate::audit::Audit::open_host(&ctx.home.root)
        .and_then(|a| a.try_record("settings_changed", fields))
        .map_err(|_| Error::new("the audit log cannot be written, so the change was refused"))
}

/// 套件加入 Environment 的白名單 (繼承全域的 Environment 加到全域清單)
pub fn add_package(cfg: &mut Config, env: &str, eco: uran_web_proto::Ecosystem, name: &str) -> Result<()> {
    uran_web_proto::parse_package(eco, name).map_err(|why| Error::new(format!("invalid package: {why}")))?;
    let mode = agents::environment(&cfg.environments, env)
        .ok_or_else(|| Error::new(format!("no environment {env}")))?
        .packages_mode;
    let list = if mode == Inherit::Inherit {
        match eco {
            uran_web_proto::Ecosystem::Npm => &mut cfg.package.npm,
            uran_web_proto::Ecosystem::Nuget => &mut cfg.package.nuget,
            uran_web_proto::Ecosystem::Pypi => &mut cfg.package.pypi,
        }
    } else {
        cfg.environments.entry(env.to_string()).or_default().packages_mut(eco)
    };
    if !list.iter().any(|p| p == name) {
        list.push(name.to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_are_parsed_and_loosening_is_detected() {
        let cfg = Config::default();
        let base = EnvironmentConfig::default();
        let e = set_field(&base, "domains", "GitHub.com, .crates.io").unwrap();
        assert_eq!(e.domains, ["github.com", ".crates.io"]);
        // inherit：自己的清單不生效 → 不算放寬
        assert!(!loosened(&cfg, &base, &e));
        let e2 = set_field(&e, "domains_mode", "append").unwrap();
        assert!(loosened(&cfg, &e, &e2), "append adds the own list");
        let e3 = set_field(&e2, "domains_mode", "ignore").unwrap();
        // ignore：只剩自己的 + Claude 的網域；全域的預設 (api.anthropic.com 等) 仍在 → 多了 github.com 已在 e2
        assert!(!loosened(&cfg, &e2, &e3));
        assert!(set_field(&base, "domains_mode", "merge").is_err());
        assert!(set_field(&base, "lifecycle", "never").unwrap().check("x").is_err());
        assert_eq!(set_field(&base, "idle_minutes", "60").unwrap().idle_minutes, 60);
        assert!(set_field(&base, "idle_minutes", "x").is_err());
        assert!(set_field(&base, "unknown", "x").is_err());
        // 永久轉送：port 清單；多了 port 是放寬，移除不是
        let fw = set_field(&base, "forwards", "5173, 3000").unwrap();
        assert_eq!(fw.forwards, [5173, 3000]);
        assert!(loosened(&cfg, &base, &fw) && !loosened(&cfg, &fw, &base));
        for bad in ["http", "70000", "-1"] {
            assert!(set_field(&base, "forwards", bad).is_err(), "{bad}");
        }
        let p = set_field(&set_field(&base, "packages_mode", "append").unwrap(), "npm", "react").unwrap();
        assert!(loosened(&cfg, &base, &p));
    }

    /// Agent 移到網域或套件較多的 Environment 是放寬；較少或相同不是；不存在的 Environment 視為放寬 (fail closed)
    #[test]
    fn moving_to_a_wider_environment_is_loosening() {
        let mut cfg = Config::default();
        cfg.environments.insert(
            "narrow".into(),
            EnvironmentConfig {
                domains_mode: Inherit::Ignore,
                slot: 1,
                ..Default::default()
            },
        );
        cfg.environments.insert(
            "wide".into(),
            EnvironmentConfig {
                domains_mode: Inherit::Append,
                domains: vec!["example.com".into()],
                slot: 2,
                ..Default::default()
            },
        );
        cfg.environments.insert(
            "pkgs".into(),
            EnvironmentConfig {
                domains_mode: Inherit::Ignore,
                packages_mode: Inherit::Append,
                npm: vec!["react".into()],
                slot: 3,
                ..Default::default()
            },
        );
        assert!(moving_loosens(&cfg, "default", "wide"));
        assert!(!moving_loosens(&cfg, "wide", "default"));
        assert!(!moving_loosens(&cfg, "default", "narrow"));
        assert!(moving_loosens(&cfg, "narrow", "pkgs"), "packages");
        assert!(!moving_loosens(&cfg, "pkgs", "narrow"));
        assert!(!moving_loosens(&cfg, "wide", "wide"));
        assert!(moving_loosens(&cfg, "default", "missing"));
    }

    #[test]
    fn approved_packages_go_to_the_right_list() {
        let mut cfg = Config::default();
        add_package(&mut cfg, "default", uran_web_proto::Ecosystem::Npm, "react").unwrap();
        assert_eq!(cfg.package.npm, ["react"], "default inherits: the global list");
        cfg.environments.insert(
            "web".into(),
            EnvironmentConfig {
                packages_mode: Inherit::Append,
                slot: 1,
                ..Default::default()
            },
        );
        add_package(&mut cfg, "web", uran_web_proto::Ecosystem::Pypi, "django").unwrap();
        assert_eq!(cfg.environments["web"].pypi, ["django"]);
        assert!(cfg.package.pypi.is_empty());
        add_package(&mut cfg, "web", uran_web_proto::Ecosystem::Pypi, "django").unwrap();
        assert_eq!(cfg.environments["web"].pypi.len(), 1, "no duplicates");
        assert!(add_package(&mut cfg, "nope", uran_web_proto::Ecosystem::Npm, "x").is_err());
        assert!(add_package(&mut cfg, "web", uran_web_proto::Ecosystem::Npm, "Bad Name").is_err());
    }

    fn env_ctx() -> (tempfile::TempDir, Context, Store) {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::default();
        for (n, slot) in [("web", 1), ("api", 2)] {
            cfg.environments.insert(
                n.into(),
                EnvironmentConfig {
                    slot,
                    ..Default::default()
                },
            );
        }
        let store = Store::open(&home).unwrap();
        let ctx = Context::for_test(home, cfg);
        (tmp, ctx, store)
    }

    /// 核准後套用失敗 (#72)：暫時的失敗保持 approved，之後重試 (daemon 或再核准) 可以套用；
    /// 不能套用的 (Environment 已刪除、任務已不是 agent 的) 改為 denied 並記 approval_failed；
    /// 已套用的不會再套用一次 (稽核只有一筆)
    #[test]
    fn approvals_that_fail_to_apply_are_retried_or_denied() {
        use super::super::daemon::{FORWARD_ACTION, PACKAGE_ACTION, TRANSFER_ACTION};
        let (_t, ctx, store) = env_ctx();
        ctx.cfg.save(&ctx.home).unwrap();
        let audit_dir = ctx.home.path(crate::audit::HOST_DIR);
        let audits = || -> String {
            std::fs::read_dir(&audit_dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
                .collect()
        };
        let pkg = store
            .request_approval(0, "a", PACKAGE_ACTION, "h1", "s", "web npm left-pad")
            .unwrap();
        store.decide(pkg, true).unwrap();
        // 稽核寫不進去 (暫時的失敗)：不變更、保持 approved，訊息說明會重試
        let _ = std::fs::remove_dir_all(&audit_dir);
        std::fs::create_dir_all(audit_dir.parent().unwrap()).unwrap();
        std::fs::write(&audit_dir, "not a directory").unwrap();
        let e = apply_approval(&ctx, &store, pkg).unwrap_err().0;
        assert!(e.contains("still approved"), "{e}");
        assert_eq!(store.approval(pkg).unwrap().unwrap().status, "approved");
        assert!(
            Config::load(&ctx.home).unwrap().package.npm.is_empty(),
            "inherit: the global list"
        );
        assert!(reapplicable(&store.approval(pkg).unwrap().unwrap()));
        // 恢復後由 daemon 的重試套用；之後再套用 (重複核准、daemon 下一輪) 不再變更
        std::fs::remove_file(&audit_dir).unwrap();
        // 繞過：有 Environment 被誘餌檔鎖住時不自動套用 (鎖檔讀不到時也一樣)
        super::super::decoy::lock(&ctx.home, "web", "/x", &[]).unwrap();
        retry_approvals(&ctx);
        assert_eq!(store.approval(pkg).unwrap().unwrap().status, "approved");
        super::super::decoy::ack(&ctx.home, "web").unwrap();
        let lock_file = ctx.home.path(crate::home::STATE).join(super::super::decoy::LOCK_FILE);
        std::fs::write(&lock_file, "not json").unwrap();
        retry_approvals(&ctx);
        assert_eq!(store.approval(pkg).unwrap().unwrap().status, "approved");
        std::fs::remove_file(&lock_file).unwrap();
        retry_approvals(&ctx);
        assert_eq!(store.approval(pkg).unwrap().unwrap().status, "used");
        assert_eq!(Config::load(&ctx.home).unwrap().package.npm, ["left-pad"]);
        assert!(after_approval(&ctx, &store, pkg).unwrap().is_none());
        retry_approvals(&ctx);
        assert_eq!(audits().matches(r#""op":"allow""#).count(), 1);
        assert!(!reapplicable(&store.approval(pkg).unwrap().unwrap()));

        // Environment 已刪除：不能套用，改為 denied (agent 重新申請時是新的核准，不會一直等)
        let fwd = store
            .request_approval(0, "a", FORWARD_ACTION, "h2", "s", "gone 5173")
            .unwrap();
        store.decide(fwd, true).unwrap();
        let e = apply_approval(&ctx, &store, fwd).unwrap_err().0;
        assert!(e.contains("no environment gone") && e.contains("now denied"), "{e}");
        assert_eq!(store.approval(fwd).unwrap().unwrap().status, "denied");
        assert!(
            store
                .request_approval(0, "a", FORWARD_ACTION, "h2", "s", "gone 5173")
                .unwrap()
                != fwd
        );
        // 繞過：Environment 名稱的大小寫變形不是同一個
        let bad = store
            .request_approval(0, "a", PACKAGE_ACTION, "h3", "s", "WEB npm x")
            .unwrap();
        store.decide(bad, true).unwrap();
        assert!(after_approval(&ctx, &store, bad).is_err());
        assert_eq!(store.approval(bad).unwrap().unwrap().status, "denied");

        // 轉移：任務已不是 agent 的 → denied，事件記 approval_failed
        let task = store.add("t", "", "user").unwrap();
        let tr = store
            .request_approval(task, "a", TRANSFER_ACTION, "h4", "s", "b")
            .unwrap();
        store.decide(tr, true).unwrap();
        assert!(after_approval(&ctx, &store, tr).is_err());
        assert_eq!(store.approval(tr).unwrap().unwrap().status, "denied");
        let events: Vec<String> = store.task_events(task, 100).unwrap().into_iter().map(|e| e.2).collect();
        assert!(
            events.iter().any(|e| e.starts_with(&format!("approval_failed {tr}:"))),
            "{events:?}"
        );
        // claim 中的任務：對方沒開任務佇列 (設定外的名稱也是) → denied，任務不變
        store.claim(task, "a").unwrap();
        let tr = store
            .request_approval(task, "a", TRANSFER_ACTION, "h5", "s", "b")
            .unwrap();
        store.decide(tr, true).unwrap();
        let e = after_approval(&ctx, &store, tr).unwrap_err();
        assert!(e.0.contains("task queue off"), "{}", e.0);
        assert_eq!(store.approval(tr).unwrap().unwrap().status, "denied");
        assert_eq!(store.get(task).unwrap().unwrap().claimed_by.as_deref(), Some("a"));
        // 開著任務佇列：照常轉移
        let mut cfg = Config::load(&ctx.home).unwrap();
        cfg.agents.insert(
            "b".into(),
            crate::agents::AgentEntry {
                modes: vec!["tasks".into()],
                ..Default::default()
            },
        );
        cfg.save(&ctx.home).unwrap();
        let tr = store
            .request_approval(task, "a", TRANSFER_ACTION, "h6", "s", "b")
            .unwrap();
        store.decide(tr, true).unwrap();
        assert!(after_approval(&ctx, &store, tr).unwrap().is_some());
        assert_eq!(store.approval(tr).unwrap().unwrap().status, "used");
    }

    /// 被誘餌鎖住的 Environment 不可改名或刪除 (會略過 `uran decoy ack` 的確認)；鎖檔壞掉時也拒絕 (fail closed)。
    /// 繞過：改成別的名稱再改回、大小寫變形、改成或新增帶著舊鎖的名稱
    #[test]
    fn decoy_locked_environments_cannot_be_renamed_or_removed() {
        let (_t, ctx, store) = env_ctx();
        super::super::decoy::lock(&ctx.home, "web", "/opt/backup/.env", &["open".into()]).unwrap();
        let dir = crate::claude::ensure_environment_memory(&ctx.home, "web").unwrap();
        let mut cfg = ctx.cfg.clone();
        let e = rename_environment(&ctx, &mut cfg, &store, "web", "web2").unwrap_err().0;
        assert!(e.contains("uran decoy ack web"), "{e}");
        assert!(cfg.environments.contains_key("web") && !cfg.environments.contains_key("web2"));
        assert!(dir.exists(), "nothing moved");
        let e = check_removable(&ctx, &cfg, &store, "web").unwrap_err().0;
        assert!(e.contains("uran decoy ack web"), "{e}");
        // 大小寫變形不是另一個 Environment
        for v in ["WEB", "Web", "web ", " web"] {
            assert!(check_removable(&ctx, &cfg, &store, v).is_err(), "{v:?}");
            assert!(rename_environment(&ctx, &mut cfg, &store, v, "web3").is_err(), "{v:?}");
        }
        // 改成帶著舊鎖的名稱 (例如舊版刪除後留下的)：拒絕，不讓鎖套到別的 Environment 或被繞過
        let e = rename_environment(&ctx, &mut cfg, &store, "api", "web").unwrap_err().0;
        assert!(e.contains("already exists") || e.contains("decoy"), "{e}");
        super::super::decoy::lock(&ctx.home, "old", "/opt/backup/.env", &["open".into()]).unwrap();
        assert!(
            check_no_stale_lock(&ctx.home, "old")
                .unwrap_err()
                .0
                .contains("uran decoy ack old")
        );
        assert!(check_no_stale_lock(&ctx.home, "api").is_ok());
        let e = rename_environment(&ctx, &mut cfg, &store, "api", "old").unwrap_err().0;
        assert!(e.contains("uran decoy ack old"), "{e}");
        assert!(cfg.environments.contains_key("api"));
        // 確認後解除：之後的檢查不再因為鎖拒絕 (接著是 session、容器的檢查)
        super::super::decoy::ack(&ctx.home, "web").unwrap();
        let e = check_environment_changeable(&ctx, &store, "web");
        assert!(e.is_ok(), "{e:?}");
        // 鎖檔讀不到：拒絕
        std::fs::write(
            ctx.home.path(crate::home::STATE).join(super::super::decoy::LOCK_FILE),
            "{",
        )
        .unwrap();
        assert!(check_environment_changeable(&ctx, &store, "web").is_err());
        assert!(check_no_stale_lock(&ctx.home, "new").is_err());
    }

    /// 刪除與改名有相同的檢查：它的 package、轉送待核准，Agent 正在修改它的 Claude 設定 (檢視中的提案)
    #[test]
    fn removal_has_the_same_checks_as_rename() {
        let (_t, ctx, store) = env_ctx();
        let cfg = ctx.cfg.clone();
        assert!(check_removable(&ctx, &cfg, &store, "web").is_ok());
        assert!(check_removable(&ctx, &cfg, &store, "default").is_err());
        assert!(check_removable(&ctx, &cfg, &store, "nope").is_err());
        let task = store.add("t", "", "user").unwrap();
        for action in [
            super::super::daemon::PACKAGE_ACTION,
            super::super::daemon::FORWARD_ACTION,
        ] {
            let id = store
                .request_approval(task, "main", action, action, "s", "web npm react")
                .unwrap();
            let e = check_removable(&ctx, &cfg, &store, "web").unwrap_err().0;
            assert!(e.contains("pending"), "{e}");
            // 名稱是前綴的另一個 Environment 不受影響
            assert!(check_removable(&ctx, &cfg, &store, "api").is_ok());
            store.decide(id, false).unwrap();
        }
        assert!(check_removable(&ctx, &cfg, &store, "web").is_ok());
        let p = crate::env_claude::proposal_dir(&ctx.home, "web");
        std::fs::create_dir_all(&p).unwrap();
        assert!(
            check_removable(&ctx, &cfg, &store, "web")
                .unwrap_err()
                .0
                .contains("Claude settings")
        );
        std::fs::remove_dir(&p).unwrap();
        let mut with_agent = cfg.clone();
        with_agent.agents.entry("main".into()).or_default().environment = "web".into();
        assert!(
            check_removable(&ctx, &with_agent, &store, "web")
                .unwrap_err()
                .0
                .contains("agent main")
        );
    }

    /// 刪除時移除 `~/.uran/environments/<名稱>/` (之後同名的不繼承)；只在資料目錄內：
    /// 不合法的名稱 (路徑穿越) 拒絕，symlink 只移除它本身
    #[test]
    fn environment_dir_is_removed_within_the_data_dir_only() {
        let (t, ctx, _store) = env_ctx();
        let dir = crate::claude::ensure_environment_memory(&ctx.home, "web").unwrap();
        std::fs::write(dir.join("settings.json"), "{}").unwrap();
        remove_environment_dir(&ctx.home, "web").unwrap();
        assert!(!dir.exists());
        remove_environment_dir(&ctx.home, "web").unwrap();
        let outside = t.path().join("outside");
        std::fs::create_dir_all(outside.join("keep")).unwrap();
        std::fs::write(outside.join("keep/f"), "x").unwrap();
        let root = ctx.home.path(crate::claude::ENVIRONMENTS_DIR);
        for bad in [
            "..",
            ".",
            "",
            "../outside",
            "web/../..",
            "/tmp",
            "Web",
            "default",
            "a\0b",
            "../../outside/keep",
        ] {
            assert!(remove_environment_dir(&ctx.home, bad).is_err(), "{bad:?}");
        }
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        remove_environment_dir(&ctx.home, "link").unwrap();
        assert!(std::fs::symlink_metadata(root.join("link")).is_err());
        assert!(outside.join("keep/f").exists(), "the link target is kept");
        assert!(root.exists());
    }
}

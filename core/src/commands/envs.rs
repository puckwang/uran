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
    // 安裝要幾分鐘：自己的鎖，只在存檔時取得全域鎖
    if let EnvCmd::Components { name, cmd } = cmd {
        return super::env_components::cli(ctx, &name, cmd);
    }
    // 等使用者輸入值的時候不持有全域鎖
    if let EnvCmd::Secret(cmd) = cmd {
        return super::env_secrets::cli(ctx, cmd);
    }
    if let EnvCmd::SecretFile(cmd) = cmd {
        return super::env_secret_files::cli(ctx, cmd);
    }
    // 登入要啟動容器並等使用者：各自取得鎖
    if let EnvCmd::Mcp(cmd) = cmd {
        return super::env_mcp::cli(ctx, cmd);
    }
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
            super::uploads::clear(&ctx.home, slot)?;
            super::env_secret_files::clear(&ctx.home, slot)?;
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
            let saved = save(ctx, cfg, json!({"key": "environments", "op": "remove", "value": name}));
            finish_removal(&ctx.home, &name);
            saved?;
            println!("removed environment {name}");
            Ok(())
        }
        EnvCmd::Rename { name, new } => {
            let store = Store::open(&ctx.home)?;
            let mut cfg = ctx.cfg.clone();
            rename_environment(ctx, &mut cfg, &store, &name, &new)?;
            let saved = save(
                ctx,
                cfg,
                json!({"key": "environments", "op": "rename", "value": name, "to": new}),
            );
            if saved.is_err() && still_configured(&ctx.home, &name) {
                revert_rename(&ctx.home, &name, &new);
                return saved;
            }
            finish_rename(&ctx.home, &store, &name, &new);
            saved?;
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
            let loosening = loosened(&ctx.cfg, &old, &new);
            if loosening && !yes {
                let what = if key == "forwards" {
                    format!("this forwards more ports of {name} to this host's loopback, permanently")
                } else {
                    format!("this lets agents in {name} reach more domains or packages")
                };
                return Err(Error::new(format!("{what}; add --yes to confirm")));
            }
            cfg.environments.insert(name.clone(), new);
            save(
                ctx,
                cfg,
                json!({"key": format!("environments.{name}.{key}"), "op": "set", "value": value, "loosening": loosening}),
            )?;
            let daemon = super::daemon::running(ctx).is_ok_and(|p| p.is_some());
            println!("{}", set_effect(&key, &value, daemon));
            Ok(())
        }
        // 在上面處理 (不持有全域鎖)
        EnvCmd::Components { .. } | EnvCmd::Secret(_) | EnvCmd::SecretFile(_) | EnvCmd::Mcp(_) => Ok(()),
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
                    "{env} lets {agent} reach more domains, packages, SSH hosts or secrets than {from}; add --yes to confirm"
                )));
            }
            let dropped = cfg.agents.entry(agent.clone()).or_default().move_to(&env);
            save(
                ctx,
                cfg,
                json!({"key": format!("agents.{agent}.environment"), "op": "set", "value": env, "loosening": loosening}),
            )?;
            println!("{agent} now runs in {env} (from its next session)");
            if !dropped.is_empty() {
                println!(
                    "it can no longer use the MCP servers of {from}: {}; allow those of {env} with `uran agent {agent} --mcp <names>`",
                    dropped.join(", ")
                );
            }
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

/// `uran env set` 存檔後的說明：何時生效 (`daemon`：core daemon 執行中)
fn set_effect(key: &str, value: &str, daemon: bool) -> &'static str {
    match key {
        // daemon 只負責閒置停止，不啟動容器
        "lifecycle" if value == "always" => {
            "saved; it no longer stops when idle; if it is stopped now, `uran start` or its next session starts it"
        }
        "forwards" | "lifecycle" | "idle_minutes" if !daemon => {
            "saved; the core daemon is not running, so it applies after `uran start`"
        }
        "forwards" => "saved; the core daemon opens or closes the forwards within 30 s",
        "lifecycle" | "idle_minutes" => "saved; the core daemon applies it within a minute",
        "package_requests" => "saved; applies to the next request",
        _ => "saved; running services use it now, others after `uran start`",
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
            "{name}: domains {} ({}), packages {} (npm {}, nuget {}, pypi {}), requests {}, {}{}{}; agents: {}",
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
            if env.components.is_empty() {
                String::new()
            } else {
                format!("; components: {}", env.components.join(", "))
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

/// 設定存檔後：刪掉舊名稱的 secret，對話跟著新名稱 (接續的回合在改名後的 Environment 執行)。
/// 失敗只警告：那些對話不能接續，要開新對話
pub fn finish_rename(home: &crate::home::Home, store: &Store, old: &str, new: &str) {
    super::env_secrets::remove_files(home, old);
    super::host_follow::renamed(home, super::host_follow::Renamed::Environment, old, new);
    if let Err(e) = store.chats_rename_environment(old, new) {
        eprintln!(
            "[uran] warning: the chats of {old} still name it, so they cannot be continued: {}",
            crate::sanitize::terminal_safe(&e.0)
        );
    }
}

/// 存檔的步驟失敗後，磁碟上的設定是否仍有這個 Environment (沒存進去：要還原它的目錄)。
/// 存檔後的步驟 (重寫 `build/`、套用) 失敗時設定已改變，不還原；讀不到設定時視為沒存進去
pub fn still_configured(home: &crate::home::Home, env: &str) -> bool {
    Config::load_readonly(home).map_or(true, |c| c.environments.contains_key(env))
}

/// 改名沒有完成時，把 `~/.uran/environments/<new>/` 搬回 `<old>`，刪掉複製到新名稱的 secret (設定仍是舊名稱)
pub fn revert_rename(home: &crate::home::Home, old: &str, new: &str) {
    super::env_secrets::remove_files(home, new);
    let root = home.path(crate::claude::ENVIRONMENTS_DIR);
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
/// - 沒有它的 package、轉送與加網域待核准 (核准後會作用在舊名稱或之後同名的另一個 Environment)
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
        (matches!(
            a.action.as_str(),
            super::daemon::PACKAGE_ACTION | super::daemon::FORWARD_ACTION | super::daemon::COMPONENT_ACTION
        ) && a.detail.starts_with(&prefix))
            || super::uran_skill::environment_of(a).as_deref() == Some(env)
    }) {
        return Err(Error::new(format!(
            "{env} has pending {} request {}; decide it first (uran approval approve {} or uran approval deny {})",
            a.action, a.id, a.id, a.id
        )));
    }
    // 等待開啟的也算：狀態以名稱記錄，刪除或改名後會套到之後同名的 Environment
    if crate::env_claude::load_strict(&ctx.home)?.envs.contains_key(env)
        || crate::env_claude::proposal_dir(&ctx.home, env).exists()
    {
        return Err(Error::new(format!(
            "agents are allowed to edit the Claude settings of {env}; finish it first (uran env claude {env} stop, \
             then uran env claude {env} review --apply or --discard)"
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
    if let Some((k, _)) = cfg.ssh.iter().find(|(_, k)| k.environment == name) {
        return Err(Error::new(format!(
            "SSH key {k} belongs to {name}; remove it first (uran ssh remove {k})"
        )));
    }
    if !cfg.environments.contains_key(name) {
        return Err(Error::new(format!("no environment {name}")));
    }
    check_environment_changeable(ctx, store, name)
}

/// 刪除 (呼叫端已持有全域鎖並呼叫過 [`check_removable`])：移除容器、把 `~/.uran/environments/<名稱>/` 移到一旁，
/// 再從設定移除。存檔由呼叫端做，之後 (不論成敗) 呼叫 [`finish_removal`]
pub fn remove_environment(ctx: &Context, cfg: &mut Config, name: &str) -> Result<()> {
    services::remove_environment_container(ctx, name)?;
    set_aside(&ctx.home, name)?;
    cfg.environments.remove(name);
    // 之後建立的同名 Environment 要重新允許其他主機連它的 server
    for h in cfg.hosts.values_mut() {
        h.servers.retain(|e| e != name);
    }
    Ok(())
}

/// 刪除中的 Environment 目錄 (`.` 開頭：不是合法的 Environment 名稱)
fn aside_path(home: &crate::home::Home, env: &str) -> std::path::PathBuf {
    home.path(crate::claude::ENVIRONMENTS_DIR)
        .join(format!(".removed-{env}"))
}

fn set_aside(home: &crate::home::Home, env: &str) -> Result<()> {
    if !agents::valid_name(env) || env == agents::DEFAULT_ENV {
        return Err(Error::new(format!("invalid environment name {env:?}")));
    }
    let aside = aside_path(home, env);
    remove_path(&aside)?;
    let dir = home.path(crate::claude::ENVIRONMENTS_DIR).join(env);
    match std::fs::rename(&dir, &aside) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Error::io(dir.display(), e)),
        _ => Ok(()),
    }
}

/// 刪除的存檔之後：設定已沒有它時刪掉移到一旁的目錄 (之後同名的 Environment 不繼承舊的 CLAUDE.md 與
/// settings.json)；沒存進去時搬回來。失敗只警告
pub fn finish_removal(home: &crate::home::Home, env: &str) {
    let aside = aside_path(home, env);
    let done = if still_configured(home, env) {
        let dir = home.path(crate::claude::ENVIRONMENTS_DIR).join(env);
        match std::fs::rename(&aside, &dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Error::io(aside.display(), e)),
            _ => Ok(()),
        }
    } else {
        super::env_secrets::remove_files(home, env);
        Config::load_readonly(home)
            .and_then(|cfg| super::env_secret_files::sync(home, &cfg))
            .and(remove_path(&aside))
    };
    if let Err(e) = done {
        eprintln!("[uran] warning: {}", terminal_safe(&e.0));
    }
}

/// 移除目錄；是 symlink 或檔案時只移除它本身，不跟隨；不存在時不算錯
fn remove_path(p: &std::path::Path) -> Result<()> {
    match std::fs::symlink_metadata(p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io(p.display(), e)),
        Ok(m) if m.file_type().is_dir() => std::fs::remove_dir_all(p).map_err(|e| Error::io(p.display(), e)),
        Ok(_) => std::fs::remove_file(p).map_err(|e| Error::io(p.display(), e)),
    }
}

/// 改名時搬移 `~/.uran/environments/<old>/` 並確認新位置可用；失敗時搬回
fn move_environment_dir(home: &crate::home::Home, old: &str, new: &str) -> Result<()> {
    let root = home.path(crate::claude::ENVIRONMENTS_DIR);
    let (from, to) = (root.join(old), root.join(new));
    if std::fs::symlink_metadata(&from).is_ok_and(|m| m.file_type().is_dir()) {
        std::fs::rename(&from, &to).map_err(|e| Error::io(from.display(), e))?;
    }
    crate::claude::ensure_environment_memory(home, new)
        .map(|_| ())
        .inspect_err(|_| revert_rename(home, old, new))
}

/// 容器在執行時不能改名的說明：`always` 的不會閒置停止
fn rename_running(env: &str, always: bool) -> String {
    let how = if always {
        format!(
            "its lifecycle is always, so it never stops by itself: uran stop, or uran env set {env} lifecycle idle and wait for its idle stop"
        )
    } else {
        "uran stop, or wait for its idle stop".to_string()
    };
    format!("the container of {env} is running; stop it first ({how})")
}

fn rename_checked(ctx: &Context, cfg: &mut Config, store: &Store, old: &str, new: &str) -> Result<()> {
    check_environment_changeable(ctx, store, old)?;
    check_no_stale_lock(&ctx.home, new)?;
    if services::environment_running(ctx, old)? {
        let always = cfg.environments.get(old).is_some_and(|e| e.lifecycle == "always");
        return Err(Error::new(rename_running(old, always)));
    }
    let to = ctx.home.path(crate::claude::ENVIRONMENTS_DIR).join(new);
    if std::fs::symlink_metadata(&to).is_ok() {
        return Err(Error::new(format!("{} already exists", to.display())));
    }
    services::remove_environment_container(ctx, old)?;
    let secrets = cfg.environments.get(old).cloned().unwrap_or_default();
    super::env_secrets::copy_files(&ctx.home, &secrets, old, new)
        .and_then(|()| move_environment_dir(&ctx.home, old, new))
        .inspect_err(|_| super::env_secrets::remove_files(&ctx.home, new))?;
    let entry = cfg.environments.remove(old).expect("checked above");
    cfg.environments.insert(new.to_string(), entry);
    for a in cfg.agents.values_mut().filter(|a| a.environment == old) {
        a.environment = new.to_string();
    }
    for k in cfg.ssh.values_mut().filter(|k| k.environment == old) {
        k.environment = new.to_string();
    }
    for e in cfg
        .hosts
        .values_mut()
        .flat_map(|h| &mut h.servers)
        .filter(|e| *e == old)
    {
        *e = new.to_string();
    }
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
                .map(|p| agents::PermanentForward::parse(p))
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
            match ec::load_strict(&ctx.home)?.envs.get(env) {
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
        EnvClaudeCmd::Review { apply, discard, yes } => {
            if apply || discard {
                ec::check_decide(&ctx.home, env, apply)?;
                let event = review_audit(&ctx.home, env, apply)?;
                let risky = proposal_risky(&event);
                if !risky.is_empty() && !yes {
                    return Err(Error::new(format!(
                        "these changes run programs or change permissions in every session of {env}: {}; \
                         review them with `uran env claude {env} review`, then add --yes to confirm",
                        terminal_safe(&risky.join(", "))
                    )));
                }
                ec::decide(&ctx.home, env, apply)?;
                policy::audit(ctx, event);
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
            print!("{}", review_text(&p)?);
            let old = ec::read_settings(&ctx.home, env)?;
            let files = |settings: &str, memory: &str| {
                vec![
                    (crate::claude::MEMORY.to_string(), memory.as_bytes().to_vec()),
                    (crate::claude::SETTINGS.to_string(), settings.as_bytes().to_vec()),
                ]
            };
            let before = files(&old, &crate::claude::read_environment_memory(&ctx.home, env)?);
            let root = ctx.path(REVIEW_DIR);
            crate::home::ensure_private_dir(&root)?;
            let shown = super::claude_edit::print_changes(
                &root,
                &format!("the Claude settings of {env}"),
                &before,
                &files(&p.settings, &p.memory),
            );
            let _ = crate::assets::remove_tree(&root);
            shown?;
            let risky = super::web_agents::env_risky(&old, &p.settings);
            if risky.is_empty() {
                println!("apply with --apply, or --discard");
            } else {
                println!("WARNING: these changes run programs or change permissions in every session of {env}:");
                for r in &risky {
                    println!("  - {}", terminal_safe(r));
                }
                println!("apply with --apply --yes, or --discard");
            }
            Ok(())
        }
    }
}

/// 檢視時比較差異用的暫存目錄 (呼叫端持有全域鎖)
const REVIEW_DIR: &str = "state/claude-review";

/// 套用或捨棄提案的稽核 (CLI 與 WebUI 相同)；套用時 `risky` 為有風險的變更
pub fn review_audit(home: &crate::home::Home, env: &str, apply: bool) -> Result<serde_json::Value> {
    let key = format!("environments.{env}.claude");
    if !apply {
        return Ok(json!({"key": key, "op": "review_discard"}));
    }
    let new = crate::env_claude::read_proposal(home, env)?.settings;
    let old = crate::env_claude::read_settings(home, env)?;
    Ok(json!({"key": key, "op": "review_apply", "risky": super::web_agents::env_risky(&old, &new)}))
}

fn proposal_risky(event: &serde_json::Value) -> Vec<&str> {
    event["risky"]
        .as_array()
        .map(|v| v.iter().filter_map(serde_json::Value::as_str).collect())
        .unwrap_or_default()
}

/// 提案的顯示：保留換行與 tab，其他控制字元換掉 (內容由 agent 寫)
fn review_text(p: &crate::env_claude::Proposal) -> Result<String> {
    let block = |title: &str, text: &str| -> Result<String> {
        let mut out = Vec::new();
        crate::sanitize::copy_terminal_safe(text.as_bytes(), &mut out).map_err(|e| Error::io(title, e))?;
        let body = String::from_utf8_lossy(&out).into_owned();
        Ok(format!("--- {title}\n{}\n", body.trim_end_matches('\n')))
    };
    let mut out = block("settings.json (environment layer)", &p.settings)? + &block("CLAUDE.md", &p.memory)?;
    for l in &p.lost {
        out.push_str(&format!("not applied: {}\n", terminal_safe(l)));
    }
    Ok(out)
}

/// 「讓 Agent 修改 Claude 設定」的階段前進 (daemon 每 30 秒，WebUI 開關後立即一次；呼叫端不可持有全域鎖)：
/// Environment 沒有 session 時才生效或收回。階段與 `build/` 在全域鎖內改變 (不蓋掉使用者同時的開關)，
/// 再重建執行中的容器；重建失敗的下一輪重試，收回失敗時移除容器 (下次使用時以唯讀的掛載建立)
pub fn claude_edit_tick(ctx: &Context) -> Result<()> {
    use crate::env_claude::{self, Step};
    /// 同時只有一個 tick；內容是還沒重建容器的 Environment
    static REBUILD: std::sync::Mutex<std::collections::BTreeSet<String>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    let mut rebuild = REBUILD.lock().unwrap_or_else(|e| e.into_inner());
    if rebuild.is_empty() && env_claude::load(&ctx.home).envs.is_empty() {
        return Ok(());
    }
    let mut errors: Vec<String> = Vec::new();
    let (cfg, built) = {
        let _lock = super::web::settings_lock(ctx).map_err(Error::new)?;
        let cfg = Config::load_readonly(&ctx.home)?;
        let sessions = super::agent::live_session_list(&ctx.path(crate::home::STATE));
        let busy = |env: &str| sessions.iter().any(|s| s.environment == env);
        // 等待確認的遷移時讀到的不是完整的設定：不當成已刪除
        let exists =
            |env: &str| cfg.pending_migration.is_some() || agents::environment(&cfg.environments, env).is_some();
        let now = crate::time::now_ms().max(0) as u64 / 1000;
        let (steps, failed) = env_claude::advance(&ctx.home, now, &busy, &exists)?;
        errors.extend(failed.into_iter().map(|(env, e)| format!("{env}: {}", e.0)));
        for (env, step) in steps {
            let key = format!("environments.{env}.claude");
            let event = match &step {
                Step::Started => json!({"key": key, "op": "edit_start", "via": "daemon"}),
                Step::Ended { lost } => json!({"key": key, "op": "edit_end", "lost": lost, "via": "daemon"}),
                Step::Dropped => {
                    json!({"key": key, "op": "edit_stop", "reason": "the environment no longer exists", "via": "daemon"})
                }
            };
            policy::audit(ctx, event);
            if matches!(step, Step::Ended { .. }) {
                notice_review(ctx, &env);
            }
            if step != Step::Dropped {
                rebuild.insert(env);
            }
        }
        if rebuild.is_empty() {
            return joined(errors);
        }
        let built = crate::assets::write_build_dir(&ctx.home.build_dir(), &cfg, super::learn::portia_until(&ctx.home));
        (cfg, built)
    };
    // 重建與移除容器時也持有全域鎖 (不和 `uran start`、`uran agent` 同時重建)；其他 uran 持有時下一輪再做
    let _lock =
        match crate::lock::Lock::acquire_at(&ctx.path(crate::lock::START_FILE), "another uran is starting services") {
            Ok(l) => l,
            Err(e) => {
                errors.push(e.0);
                return joined(errors);
            }
        };
    let fresh = super::web::fresh(ctx, cfg);
    let ready = built.and_then(|()| match fresh.engine() {
        Ok(_) => services::running_services(&fresh).map(Some),
        Err(_) => Ok(None),
    });
    if let Err(e) = &ready {
        errors.push(e.0.clone());
    }
    for env in std::mem::take(&mut *rebuild) {
        let done = match &ready {
            // 停止中的容器不啟動 (下次使用時以新的掛載建立)
            Ok(running) => match running {
                Some(r) if r.contains(&agents::service(&env)) => services::ensure_agent_container(&fresh, &env),
                _ => Ok(()),
            }
            .map_err(|e| errors.push(format!("{env}: {}", e.0)))
            .is_ok(),
            Err(_) => false,
        };
        let revoked =
            || !env_claude::editing(&ctx.home, &env) && services::remove_environment_container(&fresh, &env).is_ok();
        if !done && !revoked() {
            rebuild.insert(env);
        }
    }
    joined(errors)
}

/// Agent 改完了、等使用者檢視：記一則通知 (寫不進去不影響收回；待辦另由階段列出)
fn notice_review(ctx: &Context, env: &str) {
    let text = format!("the Claude settings of environment {env} are ready for review");
    let noted = crate::tasks::Store::open(&ctx.home)
        .and_then(|s| s.notice_add("uran", crate::tasks::REVIEW_NOTICE, &text, None));
    if let Err(e) = noted {
        dlog!("notice: {}", terminal_safe(&e.0));
    }
}

fn joined(errors: Vec<String>) -> Result<()> {
    if errors.is_empty() {
        Ok(())
    } else {
        Err(Error::new(errors.join("; ")))
    }
}

/// Agent 從 `from` 移到 `to`：`to` 的網域、套件或 SSH 目的地比 `from` 多，或有給 agent 的 secret、機密檔案 (放寬；
/// 同名的 secret 值可能不同)
pub fn moving_loosens(cfg: &Config, from: &str, to: &str) -> bool {
    match (
        agents::environment(&cfg.environments, from),
        agents::environment(&cfg.environments, to),
    ) {
        (Some(a), Some(b)) => {
            let have = crate::ssh::logins(cfg, from);
            loosened(cfg, a, b)
                || crate::ssh::logins(cfg, to).iter().any(|d| !have.contains(d))
                || (from != to && !(b.secrets.is_empty() && b.secret_files.is_empty()))
        }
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
    super::daemon::COMPONENT_ACTION,
    super::daemon::FORWARD_ACTION,
    super::daemon::TRANSFER_ACTION,
    super::daemon::SETTING_ACTION,
    super::daemon::LEARN_ACTION,
    super::daemon::FLOW_ACTION,
    super::daemon::LESSON_ACTION,
    super::daemon::TIDY_ACTION,
    super::daemon::FLOW_EDIT_ACTION,
];

/// 已核准、還沒套用 (套用失敗) 的核准：可以再套用一次
pub fn reapplicable(ap: &crate::tasks::Approval) -> bool {
    ap.status == "approved" && APPLIED_ACTIONS.contains(&ap.action.as_str())
}

/// 加入永久轉送 (`https`：以這個名稱開啟) 並檢查整份設定；已在轉送的不變
pub fn add_forward(cfg: &mut Config, env: &str, port: u16, https: Option<&str>) -> Result<()> {
    let new = agents::PermanentForward::new(port, https);
    if let Some(name) = https
        && let Some((other, used)) = super::https_forward::owner(cfg, name)
        && (other != env || used != port)
    {
        return Err(Error::new(super::https_forward::used(name, used, &other)));
    }
    let e = cfg.environments.entry(env.to_string()).or_default();
    if !e.forwards.contains(&new) {
        e.forward_room(env)?;
        e.forwards.push(new);
    }
    if https.is_none() && cfg.db.forward == Some(port) {
        return Err(Error::new(format!(
            "port {port} is used by the permanent forward of the database (db.forward)"
        )));
    }
    cfg.check()
}

/// 核准前確認現在能不能套用：永久轉送已滿或 port 有衝突時不核准，核准維持 pending，
/// 使用者處理後可再核准，或拒絕。內容不合、Environment 已刪除的照常核准，由 [`after_approval`] 改為 denied
pub fn check_applicable(cfg: &Config, ap: &crate::tasks::Approval) -> Result<()> {
    match forward_detail(&ap.detail) {
        Some((env, port, https))
            if ap.action == super::daemon::FORWARD_ACTION && agents::environment(&cfg.environments, env).is_some() =>
        {
            add_forward(&mut cfg.clone(), env, port, https).map_err(|e| still_pending(ap.id, &e))
        }
        _ => Ok(()),
    }
}

/// 轉送核准的 detail：`<Environment> <port>[ <HTTPS 名稱>]`
fn forward_detail(detail: &str) -> Option<(&str, u16, Option<&str>)> {
    let mut parts = detail.split(' ');
    let (env, port, https) = (parts.next()?, parts.next()?.parse().ok()?, parts.next());
    parts.next().is_none().then_some((env, port, https))
}

pub(super) fn still_pending(id: i64, why: &Error) -> Error {
    Error::new(format!("{} (not approved: approval {id} is still pending)", why.0))
}

/// 核准後的設定變更 (核准本身已寫入)：`package` 加入白名單、`forward` 加入轉送、`transfer` 轉移任務、
/// `setting` 改設定或加網域 ([`super::uran_skill::apply`])、`learn` 開始學習模式 ([`super::learn::apply_approved`])、`flow` 開始流程 ([`super::flows::apply_approved`])、
/// `lesson` 寫進 `lessons.md` ([`super::improve::apply`])、`tidy lessons` 整理到 `CLAUDE.md` ([`super::tidy_lessons::apply`])、
/// `edit flow` 改流程 ([`super::flow_edit::apply_approved`])。
/// 其他核准由 agent 重試時使用。
///
/// | 失敗 | 結果 |
/// |---|---|
/// | 暫時的 (等鎖逾時、讀不到設定、稽核或存檔失敗) | 保持 approved：daemon 每 30 秒重試 ([`retry_approvals`])，使用者也可再核准一次，過期後停止 |
/// | 永久轉送已滿或 port 有衝突、上一次學習還沒審查 | 放回 pending 並記 `approval_reopened`：使用者處理後再核准，或拒絕 |
/// | 不能套用 (內容不合、Environment 已刪除、任務已不是 agent 的) | 改為 denied 並記 `approval_failed`：agent 以 `approval_status` 得知，可重新申請 |
///
/// 狀態在鎖內重查：同時套用 (daemon 重試與使用者核准) 時只有一個生效
pub fn after_approval(ctx: &Context, store: &Store, id: i64) -> Result<Option<String>> {
    let Some(ap) = store.approval(id)? else { return Ok(None) };
    if ap.status != "approved" {
        return Ok(None);
    }
    match ap.action.as_str() {
        super::daemon::PACKAGE_ACTION => {
            // `<Environment> <ecosystem> <套件> <global|own>`；升級前建立的沒有最後一項
            let mut parts = ap.detail.split(' ');
            let (Some(env), Some(eco), Some(name)) = (parts.next(), parts.next(), parts.next()) else {
                return refuse_approved(store, &ap, "invalid package approval");
            };
            let list = parts.next();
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
            if !still_approved(store, id)? {
                return Ok(None);
            }
            let mut cfg = Config::load(&ctx.home)?;
            // 使用者核准的是當時的範圍：之後改了 packages_mode 就不套用 (不會從單一 Environment 變成全域)
            let now = agents::environment(&cfg.environments, env).map(|e| package_list(e.packages_mode));
            if list.is_some() && now.is_some() && list != now {
                return refuse_approved(
                    store,
                    &ap,
                    &format!("packages_mode of {env} changed after the request; request the package again"),
                );
            }
            if let Err(e) = add_package(&mut cfg, env, eco, name).and_then(|_| cfg.check()) {
                return refuse_approved(store, &ap, &e.0);
            }
            // 稽核寫不進去就不變更；存檔後立即消耗核准 (之後的步驟失敗也不重複套用)
            audit_required(
                ctx,
                json!({"key": "package", "op": "allow", "ecosystem": eco.name(), "value": name, "environment": env, "approval": id, "loosening": true}),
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
        super::daemon::COMPONENT_ACTION => {
            // 安裝要幾分鐘：由 daemon 在背景進行 ([`retry_approvals`])，這裡只檢查內容
            let Some((env, component)) = component_detail(&ap) else {
                return refuse_approved(store, &ap, "invalid component approval");
            };
            super::daemon::wake_approvals();
            Ok(Some(format!(
                "uran installs {component} in {env} in the background (starts within 30 s while uran runs)"
            )))
        }
        super::daemon::FORWARD_ACTION => {
            let Some((env, port, https)) = forward_detail(&ap.detail) else {
                return refuse_approved(store, &ap, "invalid forward approval");
            };
            let _lock = crate::lock::Lock::wait_at(
                &ctx.path(crate::lock::START_FILE),
                "another uran is starting services",
                30,
            )?;
            if !still_approved(store, id)? {
                return Ok(None);
            }
            let mut cfg = Config::load(&ctx.home)?;
            if agents::environment(&cfg.environments, env).is_none() {
                return refuse_approved(store, &ap, &format!("no environment {env}"));
            }
            // 核准前確認過 ([`check_applicable`])，之後才滿或有衝突：放回等待中，由使用者決定
            if let Err(e) = add_forward(&mut cfg, env, port, https) {
                if store.reopen_approval(id)? {
                    let _ = store.event(ap.task_id, "uran", &format!("approval_reopened {id}: {}", e.0));
                }
                return Err(still_pending(id, &e));
            }
            audit_required(
                ctx,
                json!({"key": format!("environments.{env}.forwards"), "op": "add", "value": port, "https": https, "approval": id, "loosening": true}),
            )?;
            cfg.save(&ctx.home)?;
            store.use_approval(id)?;
            Ok(Some(format!(
                "port {port} of {env} is forwarded to {} (permanent; starts within 30 s while uran runs)",
                super::https_forward::address(&cfg, port, https)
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
        super::daemon::SETTING_ACTION => super::uran_skill::apply(ctx, store, &ap),
        super::daemon::LEARN_ACTION => super::learn::apply_approved(ctx, store, &ap),
        super::daemon::FLOW_ACTION => super::flows::apply_approved(ctx, store, &ap),
        super::daemon::LESSON_ACTION => super::improve::apply(ctx, store, &ap),
        super::daemon::TIDY_ACTION => super::tidy_lessons::apply(ctx, store, &ap),
        super::daemon::FLOW_EDIT_ACTION => super::flow_edit::apply_approved(ctx, store, &ap),
        _ => Ok(None),
    }
}

/// 核准仍是 approved (鎖內重查：同時套用時只有一個生效)
pub(super) fn still_approved(store: &Store, id: i64) -> Result<bool> {
    Ok(store.approval(id)?.is_some_and(|a| a.status == "approved"))
}

/// `request_component` 的核准內容：Environment 與元件
fn component_detail(ap: &crate::tasks::Approval) -> Option<(String, String)> {
    let (env, component) = ap.detail.split_once(' ')?;
    let component = uran_web_proto::Component::parse(component).ok()?;
    agents::valid_name(env).then(|| (env.to_string(), component.to_string()))
}

/// 已核准的 `request_component`：在背景安裝 (這個 Environment 已有進行中的時，下一輪再開始)。
/// 裝不了時改為 denied 並記下原因，agent 可重新申請；暫時的失敗保持 approved
fn install_approved(ctx: &Context, store: &Store, ap: &crate::tasks::Approval) {
    let Some((env, component)) = component_detail(ap) else {
        let _ = refuse_approved(store, ap, "invalid component approval");
        return;
    };
    let (ap, target, new) = (ap.clone(), env.clone(), vec![component.clone()]);
    super::env_components::spawn(ctx, &env, vec![component], move |ctx| {
        let store = Store::open(&ctx.home)?;
        // 排隊期間可能已被處理
        if store.approval(ap.id)?.is_none_or(|a| a.status != "approved") {
            return Ok(());
        }
        let done = super::env_components::set_components(
            ctx,
            &target,
            |now| Ok(super::env_components::added(now, &new, false)),
            Default::default(),
            json!({"approval": ap.id, "via": "daemon"}),
            // 存檔前取用：等待安裝時過期或已處理的不套用
            || store.take_approval(ap.id),
        );
        if let Err(e) = done {
            let saved = Config::load_readonly(&ctx.home).is_ok_and(|c| {
                agents::environment(&c.environments, &target)
                    .is_some_and(|x| new.iter().all(|t| x.components.contains(t)))
            });
            if store.approval(ap.id)?.is_some_and(|a| a.status == "approved") {
                // 暫時的失敗 (另一個 uran 正在啟動服務等)：保持 approved，下一輪再試
                if !e.retry {
                    let _ = refuse_approved(&store, &ap, &e.why.0);
                }
            } else if !saved {
                store.refuse_taken(ap.id)?;
            }
            return Err(e.why);
        }
        Ok(())
    });
}

/// 已核准但不能套用：改為 denied、記 `approval_failed` (不再重試)，回傳錯誤
pub(super) fn refuse_approved(store: &Store, ap: &crate::tasks::Approval, why: &str) -> Result<Option<String>> {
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

/// daemon 每 30 秒：已核准、套用失敗 (保持 approved) 的 ([`APPLIED_ACTIONS`]) 再套用一次
pub fn retry_approvals(ctx: &Context) {
    // 有 Environment 被誘餌檔鎖住 (或讀不到) 時不自動套用：可能已被入侵，等使用者處理 (fail closed)
    if !super::decoy::locks(&ctx.home).is_ok_and(|l| l.is_empty()) {
        return;
    }
    let Ok(store) = Store::open(&ctx.home) else { return };
    for action in APPLIED_ACTIONS {
        for ap in store.approved(action).unwrap_or_default() {
            if ap.action == super::daemon::COMPONENT_ACTION {
                install_approved(ctx, &store, &ap);
                continue;
            }
            match after_approval(ctx, &store, ap.id) {
                Ok(Some(done)) => dlog!("approval {} applied on retry: {done}", ap.id),
                Ok(None) => {}
                Err(e) => dlog!("approval {}: {}", ap.id, terminal_safe(&e.0)),
            }
        }
    }
}

/// 變更前的稽核 (`settings_changed`)：寫不進去就拒絕
pub(super) fn audit_required(ctx: &Context, fields: serde_json::Value) -> Result<()> {
    crate::audit::Audit::open_host(&ctx.home.root)
        .and_then(|a| a.try_record("settings_changed", fields))
        .map_err(|_| Error::new("the audit log cannot be written, so the change was refused"))
}

/// 全域的套件白名單 ([`package_list`])
pub const GLOBAL_LIST: &str = "global";

/// Environment 自己的白名單
pub const OWN_LIST: &str = "own";

/// 套件核准加進哪一份白名單：繼承全域的 Environment 為 [`GLOBAL_LIST`]，其他為自己的
pub fn package_list(mode: Inherit) -> &'static str {
    if mode == Inherit::Inherit {
        GLOBAL_LIST
    } else {
        OWN_LIST
    }
}

/// 使用者暫停的套件 (含暫停的 `*` 涵蓋的)，agent 不能再申請：暫停是使用者的決定
pub fn not_paused(cfg: &Config, eco: uran_web_proto::Ecosystem, name: &str) -> Result<()> {
    let e = match eco {
        uran_web_proto::Ecosystem::Npm => crate::cli::Ecosystem::Npm,
        uran_web_proto::Ecosystem::Nuget => crate::cli::Ecosystem::Nuget,
        uran_web_proto::Ecosystem::Pypi => crate::cli::Ecosystem::Pypi,
    };
    match policy::package_paused_by(cfg, e, name) {
        Some(p) => Err(Error::new(format!(
            "the user paused {0} {p} in the allowlist, so agents cannot request {name}; only the user resumes it (`uran package resume {0} {p}`)",
            e.name()
        ))),
        None => Ok(()),
    }
}

/// 套件加入 Environment 的白名單 (繼承全域的 Environment 加到全域清單)
pub fn add_package(cfg: &mut Config, env: &str, eco: uran_web_proto::Ecosystem, name: &str) -> Result<()> {
    uran_web_proto::parse_package(eco, name).map_err(|why| Error::new(format!("invalid package: {why}")))?;
    not_paused(cfg, eco, name)?;
    let mode = agents::environment(&cfg.environments, env)
        .ok_or_else(|| Error::new(format!("no environment {env}")))?
        .packages_mode;
    let list = if package_list(mode) == GLOBAL_LIST {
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
        let https = set_field(&base, "forwards", "5173, app=5173").unwrap();
        assert_eq!(https.https_forwards().collect::<Vec<_>>(), [(5173, "app")]);
        assert_eq!(https.plain_forwards().collect::<Vec<_>>(), [5173]);
        assert!(loosened(&cfg, &set_field(&base, "forwards", "5173").unwrap(), &https));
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
        // SSH 金鑰：目的地已在白名單也算 (多了登入的能力)
        cfg.environments
            .get_mut("wide")
            .unwrap()
            .domains
            .push("x.example:22".into());
        cfg.environments.get_mut("narrow").unwrap().domains = cfg.environments["wide"].domains.clone();
        assert!(!moving_loosens(&cfg, "wide", "narrow"));
        cfg.ssh
            .insert("prod".into(), crate::ssh::tests::key("narrow", "deploy@x.example"));
        assert!(moving_loosens(&cfg, "wide", "narrow"));
        assert!(!moving_loosens(&cfg, "narrow", "narrow"));
        // 給 agent 的 secret：同名的值可能不同，也算；留在原地不算
        for env in ["pkgs", "default"] {
            let e = cfg.environments.entry(env.into()).or_default();
            e.secrets.insert("SENTRY_TOKEN".into(), String::new());
        }
        assert!(moving_loosens(&cfg, "wide", "default") && moving_loosens(&cfg, "pkgs", "default"));
        assert!(!moving_loosens(&cfg, "default", "default"));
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

    /// 永久轉送已滿或 port 有衝突：不核准、維持 pending (CLI 與主對話代核准相同)；處理後可以核准
    #[test]
    fn forwards_that_do_not_fit_stay_pending() {
        use super::super::daemon::FORWARD_ACTION;
        use crate::cli::ApprovalCmd;
        let (_t, ctx, store) = env_ctx();
        let set = |forwards: Vec<u16>, db: Option<u16>| {
            let mut cfg = ctx.cfg.clone();
            cfg.environments.entry("web".into()).or_default().forwards = forwards.into_iter().map(Into::into).collect();
            cfg.db.forward = db;
            cfg.save(&ctx.home).unwrap();
        };
        let ask = |detail: &str| {
            store
                .request_approval(0, "a", FORWARD_ACTION, detail, "s", detail)
                .unwrap()
        };
        let now = || super::super::web::fresh(&ctx, Config::load(&ctx.home).unwrap());
        let approve = |id| super::super::task::approval(&now(), ApprovalCmd::Approve { id });
        let status = |id| store.approval(id).unwrap().unwrap().status;
        let full: Vec<u16> = (20000..).take(agents::MAX_ENV_FORWARDS).collect();
        let id = ask("web 5173");
        set(full.clone(), None);
        let e = approve(id).unwrap_err().0;
        assert!(e.contains("(20000, 20001, ") && e.contains("still pending"), "{e}");
        assert!(e.chars().count() <= 300, "titania cuts longer errors: {}", e.len());
        assert_eq!(status(id), "pending");
        // db.forward 用了同一個 port
        set(vec![], Some(5173));
        let e = approve(id).unwrap_err().0;
        assert!(
            e.contains("used by the permanent forward of the database") && e.contains("still pending"),
            "{e}"
        );
        assert_eq!(status(id), "pending");
        // 核准之後才滿 (同時核准兩筆、權限模式自動核准)：放回 pending，不改成 denied，也不會之後自己套用
        set(full.clone(), None);
        store.decide(id, true).unwrap();
        retry_approvals(&ctx);
        assert_eq!(status(id), "pending");
        assert_eq!(store.approval(id).unwrap().unwrap().decided_by, None);
        set(full[1..].to_vec(), None);
        retry_approvals(&ctx);
        assert_eq!(status(id), "pending");
        // 繞過：等待中、已拒絕、已使用、已過期的不能經「放回等待中」復活
        assert!(!store.reopen_approval(id).unwrap(), "pending");
        for end in ["denied", "used", "expired"] {
            let x = ask(&format!("web 60{}", end.len()));
            let db = rusqlite::Connection::open(ctx.home.path(crate::tasks::FILE)).unwrap();
            db.execute(
                "UPDATE approvals SET status = ?2 WHERE id = ?1",
                rusqlite::params![x, end],
            )
            .unwrap();
            assert!(!store.reopen_approval(x).unwrap(), "{end}");
            assert_eq!(status(x), end);
            assert!(approve(x).is_err(), "{end}");
            assert_eq!(status(x), end);
        }
        // 繞過：Environment 名稱的變形、超出範圍的 port 不會寫進設定
        for bad in [
            "WEB 5175",
            "web 80",
            "web 0x1437",
            "web 70000",
            "web  5175",
            "../web 5175",
            "web 5175 App",
            "web 5175 a.b",
            "web 5175 app x",
            "web 5175 ",
        ] {
            let x = ask(bad);
            assert!(approve(x).is_err(), "{bad}");
            assert_ne!(status(x), "used", "{bad}");
        }
        assert_eq!(Config::load(&ctx.home).unwrap().environments["web"].forwards, full[1..]);
        // 停掉一個後可以核准；已在轉送的 port 不受上限影響
        set(full[1..].to_vec(), None);
        approve(id).unwrap();
        assert_eq!(status(id), "used");
        let mut want = full[1..].to_vec();
        want.push(5173);
        assert_eq!(Config::load(&ctx.home).unwrap().environments["web"].forwards, want);
        let same = ask("web 20001");
        approve(same).unwrap();
        assert_eq!(status(same), "used");
        assert_eq!(Config::load(&ctx.home).unwrap().environments["web"].forwards, want);
        // HTTPS：名稱一起寫入；別的 port 已用的名稱不能核准
        set(vec![], None);
        approve(ask("web 5173 app")).unwrap();
        let saved = Config::load(&ctx.home).unwrap();
        let named = saved.environments["web"].https_forwards().collect::<Vec<_>>();
        assert_eq!(named, [(5173, "app")]);
        let e = approve(ask("web 5174 app")).unwrap_err().0;
        assert!(
            e.contains("app.localhost is already used by port 5173 of environment web"),
            "{e}"
        );
        set(want.clone(), None);
        // 已滿時仍可拒絕
        let no = ask("web 5174");
        assert!(approve(no).is_err());
        super::super::task::approval(&ctx, ApprovalCmd::Deny { id: no }).unwrap();
        assert_eq!(status(no), "denied");
    }

    /// 核准的元件在背景安裝：核准本身不改設定；Environment 已刪除時改為 denied，
    /// 暫時不能安裝 (這裡沒有容器引擎) 時保持 approved；內容變形的核准直接拒絕
    #[test]
    fn approved_components_that_cannot_be_installed_are_denied() {
        use super::super::daemon::COMPONENT_ACTION;
        let (_t, ctx, store) = env_ctx();
        ctx.cfg.save(&ctx.home).unwrap();
        let before = Config::load(&ctx.home).unwrap();
        let approve = |detail: &str| {
            let id = store
                .request_approval(0, "a", COMPONENT_ACTION, detail, "s", detail)
                .unwrap();
            store.decide(id, true).unwrap();
            id
        };
        for bad in [
            "web",
            "web node",
            "web node@latest",
            "web evil/node@26",
            "web node@26 python@3.14",
            "../web node@26",
            "",
        ] {
            let id = approve(bad);
            let e = apply_approval(&ctx, &store, id).unwrap_err().0;
            assert!(e.contains("now denied"), "{bad}: {e}");
            assert_eq!(store.approval(id).unwrap().unwrap().status, "denied");
        }
        // 兩個不同的 Environment，互不等待
        for detail in ["web node@26", "gone node@26"] {
            let id = approve(detail);
            assert!(
                apply_approval(&ctx, &store, id)
                    .unwrap()
                    .is_some_and(|m| m.contains("in the background"))
            );
            assert_eq!(store.approval(id).unwrap().unwrap().status, "approved");
            install_approved(&ctx, &store, &store.approval(id).unwrap().unwrap());
            let env = detail.split(' ').next().unwrap();
            let start = std::time::Instant::now();
            while super::super::env_components::job(env).is_none_or(|j| j.error.is_none()) {
                assert!(start.elapsed().as_secs() < 30, "{detail}");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            // 服務沒在執行是暫時的：保持 approved，之後再試
            let want = if env == "web" { "approved" } else { "denied" };
            assert_eq!(store.approval(id).unwrap().unwrap().status, want, "{detail}");
        }
        assert_eq!(Config::load(&ctx.home).unwrap(), before);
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
        // 核准的範圍是當時的：等待期間 packages_mode 改變 (自己的 → 全域、全域 → 自己的) 時不套用
        for (was, now) in [(Inherit::Append, Inherit::Inherit), (Inherit::Inherit, Inherit::Ignore)] {
            let mut cfg = Config::load(&ctx.home).unwrap();
            cfg.environments.entry("web".into()).or_default().packages_mode = now;
            cfg.save(&ctx.home).unwrap();
            let before = Config::load(&ctx.home).unwrap();
            let list = package_list(was);
            let ap = store
                .request_approval(0, "a", PACKAGE_ACTION, list, "s", &format!("web npm moved {list}"))
                .unwrap();
            store.decide(ap, true).unwrap();
            let e = after_approval(&ctx, &store, ap).unwrap_err().0;
            assert!(e.contains("packages_mode of web changed"), "{e}");
            assert_eq!(store.approval(ap).unwrap().unwrap().status, "denied");
            assert_eq!(Config::load(&ctx.home).unwrap(), before, "nothing was added");
        }
        // 沒有改變時照常套用到自己的清單
        let ap = store
            .request_approval(0, "a", PACKAGE_ACTION, "same", "s", "web npm moved own")
            .unwrap();
        store.decide(ap, true).unwrap();
        assert!(after_approval(&ctx, &store, ap).unwrap().is_some());
        let cfg = Config::load(&ctx.home).unwrap();
        assert_eq!(cfg.environments["web"].npm, ["moved"]);
        assert!(!cfg.package.npm.iter().any(|p| p == "moved"));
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
        // 等待開啟 (還沒生效) 的也拒絕：否則刪除後新增同名的會直接可寫
        crate::env_claude::request_on(&ctx.home, "web", 10, "uran").unwrap();
        assert!(
            check_removable(&ctx, &cfg, &store, "web")
                .unwrap_err()
                .0
                .contains("Claude settings")
        );
        assert!(check_environment_changeable(&ctx, &store, "web").is_err(), "rename");
        crate::env_claude::request_off(&ctx.home, "web").unwrap();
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

    /// 刪除時移除 `~/.uran/environments/<名稱>/` (之後同名的不繼承)，存檔沒成功時搬回來；只在資料目錄內：
    /// 不合法的名稱 (路徑穿越) 拒絕，symlink 只移除它本身
    #[test]
    fn environment_dir_is_removed_within_the_data_dir_only() {
        let (t, ctx, _store) = env_ctx();
        let home = &ctx.home;
        ctx.cfg.save(home).unwrap();
        let root = home.path(crate::claude::ENVIRONMENTS_DIR);
        let dir = crate::claude::ensure_environment_memory(home, "web").unwrap();
        std::fs::write(dir.join("settings.json"), "{}").unwrap();
        // 設定沒存進去：內容還在
        set_aside(home, "web").unwrap();
        assert!(!dir.exists());
        finish_removal(home, "web");
        assert!(dir.join("settings.json").exists());
        assert!(!aside_path(home, "web").exists());
        // 設定已沒有它 (含存檔後的步驟失敗)：刪除；目錄不存在也可以
        let mut cfg = ctx.cfg.clone();
        cfg.environments.clear();
        cfg.save(home).unwrap();
        for _ in 0..2 {
            set_aside(home, "web").unwrap();
            finish_removal(home, "web");
            assert!(!dir.exists() && !aside_path(home, "web").exists());
        }
        let outside = t.path().join("outside");
        std::fs::create_dir_all(outside.join("keep")).unwrap();
        std::fs::write(outside.join("keep/f"), "x").unwrap();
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
            assert!(set_aside(home, bad).is_err(), "{bad:?}");
        }
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        // 上次中斷留下的也是 symlink：同樣不跟隨
        std::os::unix::fs::symlink(&outside, aside_path(home, "link")).unwrap();
        set_aside(home, "link").unwrap();
        finish_removal(home, "link");
        assert!(std::fs::symlink_metadata(root.join("link")).is_err());
        assert!(std::fs::symlink_metadata(aside_path(home, "link")).is_err());
        assert!(outside.join("keep/f").exists(), "the link target is kept");
        assert!(root.exists());
    }

    /// 改名搬移目錄後的步驟失敗：搬回舊名稱 (設定仍是舊的)
    #[test]
    fn a_failed_rename_moves_the_directory_back() {
        let (_t, ctx, _store) = env_ctx();
        let root = ctx.home.path(crate::claude::ENVIRONMENTS_DIR);
        crate::claude::ensure_environment_memory(&ctx.home, "api").unwrap();
        std::fs::create_dir_all(root.join("web/CLAUDE.md")).unwrap();
        assert!(move_environment_dir(&ctx.home, "web", "web2").is_err());
        assert!(root.join("web/CLAUDE.md").exists() && !root.join("web2").exists());
        std::fs::remove_dir(root.join("web/CLAUDE.md")).unwrap();
        move_environment_dir(&ctx.home, "web", "web2").unwrap();
        assert!(root.join("web2/CLAUDE.md").is_file() && !root.join("web").exists());
    }

    /// 提案保留換行 (可以檢視)，其他控制字元仍換掉
    #[test]
    fn proposals_are_shown_line_by_line() {
        let text = review_text(&crate::env_claude::Proposal {
            settings: "{\n  \"model\": \"b\"\n}\n".into(),
            memory: "a\n\tb\x1b[2J\u{202e}\r\nnot applied: fake".into(),
            lost: vec!["x\ny".into()],
        })
        .unwrap();
        assert_eq!(
            text,
            "--- settings.json (environment layer)\n{\n  \"model\": \"b\"\n}\n--- CLAUDE.md\na\n\tb?[2J??\nnot applied: fake\nnot applied: x?y\n"
        );
    }

    /// CLI 檢視提案：改到 hook 等有風險的變更時，沒有 `--yes` 不套用；稽核記下有哪些
    #[test]
    fn risky_proposals_need_confirmation() {
        use crate::cli::EnvClaudeCmd::Review;
        use crate::env_claude as ec;
        let (_t, mut ctx, _store) = env_ctx();
        ctx.cfg.save(&ctx.home).unwrap();
        crate::claude::ensure(&ctx.home).unwrap();
        let propose = |ctx: &mut Context, text: &str| {
            ec::request_on(&ctx.home, "web", 10, "uran").unwrap();
            ec::advance(&ctx.home, 0, &|_| false, &|_| true).unwrap();
            std::fs::write(ec::edit_dir(&ctx.home.build_dir(), "web").join("settings.json"), text).unwrap();
            ec::request_off(&ctx.home, "web").unwrap();
            ec::advance(&ctx.home, 0, &|_| false, &|_| true).unwrap();
            let show = Review {
                apply: false,
                discard: false,
                yes: false,
            };
            claude_cmd(ctx, "web", show).unwrap();
            assert!(!ctx.path(REVIEW_DIR).exists());
        };
        let apply = |yes| Review {
            apply: true,
            discard: false,
            yes,
        };
        let hooks = r#"{"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "x"}]}]}}"#;
        propose(&mut ctx, hooks);
        let e = claude_cmd(&mut ctx, "web", apply(false)).unwrap_err().0;
        assert!(e.contains("hooks") && e.contains("--yes"), "{e}");
        assert!(!ec::read_settings(&ctx.home, "web").unwrap().contains("Stop"));
        assert_eq!(ec::load(&ctx.home).envs["web"].phase, ec::Phase::Review);
        claude_cmd(&mut ctx, "web", apply(true)).unwrap();
        assert!(ec::read_settings(&ctx.home, "web").unwrap().contains("Stop"));
        let event = review_audit_text(&ctx);
        assert!(
            event.contains("review_apply") && event.contains("settings.json: hooks"),
            "{event}"
        );
    }

    fn review_audit_text(ctx: &Context) -> String {
        std::fs::read_dir(ctx.home.path(crate::audit::HOST_DIR))
            .unwrap()
            .flatten()
            .map(|e| std::fs::read_to_string(e.path()).unwrap())
            .collect::<String>()
            .lines()
            .filter(|l| l.contains("review_apply"))
            .collect()
    }

    /// 推進時持有全域鎖：其他 uran 持有時不改變狀態，放開後才前進
    #[test]
    fn claude_edit_waits_for_the_global_lock() {
        let (_t, ctx, _store) = env_ctx();
        ctx.cfg.save(&ctx.home).unwrap();
        crate::claude::ensure(&ctx.home).unwrap();
        crate::env_claude::request_on(&ctx.home, "web", 10, "uran").unwrap();
        let phase = || crate::env_claude::load(&ctx.home).envs["web"].phase;
        let lock = crate::lock::Lock::acquire_at(&ctx.path(crate::lock::START_FILE), "busy").unwrap();
        std::thread::scope(|s| {
            let t = s.spawn(|| claude_edit_tick(&ctx));
            std::thread::sleep(std::time::Duration::from_millis(500));
            assert_eq!(phase(), crate::env_claude::Phase::PendingOn);
            drop(lock);
            t.join().unwrap().unwrap();
        });
        assert_eq!(phase(), crate::env_claude::Phase::On);
    }

    /// Agent 改完：只在進入檢視時通知一次
    #[test]
    fn a_finished_claude_edit_is_announced_once() {
        let (_t, ctx, store) = env_ctx();
        ctx.cfg.save(&ctx.home).unwrap();
        crate::claude::ensure(&ctx.home).unwrap();
        crate::env_claude::request_on(&ctx.home, "web", 10, "uran").unwrap();
        claude_edit_tick(&ctx).unwrap();
        assert!(store.notices(10).unwrap().is_empty(), "not finished yet");
        crate::env_claude::request_off(&ctx.home, "web").unwrap();
        for _ in 0..3 {
            claude_edit_tick(&ctx).unwrap();
        }
        assert_eq!(
            crate::env_claude::load(&ctx.home).envs["web"].phase,
            crate::env_claude::Phase::Review
        );
        let n = store.notices(10).unwrap();
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].kind, crate::tasks::REVIEW_NOTICE);
        assert_eq!(n[0].text, "the Claude settings of environment web are ready for review");
    }

    #[test]
    fn always_environments_get_their_own_advice() {
        let e = set_effect("lifecycle", "always", true);
        assert!(e.contains("uran start") && !e.contains("within a minute"), "{e}");
        assert!(set_effect("lifecycle", "idle", true).contains("within a minute"));
        assert!(rename_running("web", true).contains("uran env set web lifecycle idle"));
        assert!(!rename_running("web", false).contains("always"));
    }
}

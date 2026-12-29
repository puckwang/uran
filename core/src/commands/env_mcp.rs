//! 給 agent 的 MCP Server：每個 Environment 各自的 (`uran env mcp`、WebUI 的環境頁)，由各 Agent 的
//! `agents.<名稱>.mcp` 決定能不能用。
//!
//! 寫進 Environment 的 `managed-mcp.json` ([`crate::assets::render_environment_mcp`])，由 Claude Code 經 egress 直接連線。
//! 不改變容器，下一個回合或 session 生效。

use std::io::IsTerminal;

use serde_json::{Value, json};
use uran_web_proto::Username;
use uran_web_proto::mcp_servers::{McpAdd, McpRemove, McpServer, McpServerView, check_name, parse_url};

use super::web::{Masker, OpResult, audit_first, write_lock};
use super::{Context, agent, envs, policy};
use crate::agents::{self, EnvironmentConfig};
use crate::cli::EnvMcpCmd;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::sanitize::terminal_safe;

/// 可以使用 `env` 的 `server` 的 Agent
fn users(cfg: &Config, env: &str, server: &str) -> Vec<String> {
    cfg.agents
        .iter()
        .filter(|(_, a)| a.environment == env && a.mcp.iter().any(|m| m == server))
        .map(|(n, _)| n.clone())
        .collect()
}

/// `environments.list` 用
pub fn views(cfg: &Config, env: &str, e: &EnvironmentConfig, mask: &Masker) -> Vec<McpServerView> {
    e.mcp
        .iter()
        .map(|(name, s)| McpServerView {
            name: name.clone(),
            url: mask.text(&s.url, uran_web_proto::mcp_servers::MAX_URL),
            secret: s.secret.clone(),
            agents: users(cfg, env, name),
        })
        .collect()
}

/// 檢查並加進 `cfg`；回傳開放的網域。已有同名的就拒絕：換網址等於換一個 Server，要先移除
fn insert(cfg: &mut Config, env: &str, name: &str, url: &str, secret: Option<&str>) -> Result<String> {
    check_name(name).map_err(|why| Error::new(format!("{name}: {why}")))?;
    let host = parse_url(url).map_err(Error::new)?;
    let e = agents::environment(&cfg.environments, env).ok_or_else(|| Error::new(format!("no environment {env}")))?;
    if e.mcp.contains_key(name) {
        return Err(Error::new(format!(
            "{name} already exists in {env}; remove it first to change it"
        )));
    }
    if let Some(s) = secret.filter(|s| !e.secrets.contains_key(*s)) {
        return Err(Error::new(format!("no secret {s} in {env}; add it first")));
    }
    if let Some(s) = secret.filter(|s| e.secrets_paused.contains(*s)) {
        return Err(Error::new(format!(
            "the secret {s} of {env} is paused; resume it first"
        )));
    }
    let server = McpServer {
        url: url.to_string(),
        secret: secret.map(str::to_string),
    };
    let list = &mut cfg.environments.entry(env.to_string()).or_default().mcp;
    list.insert(name.to_string(), server);
    cfg.check()?;
    Ok(host)
}

/// 從 `cfg` 移除，並取消所有 Agent 的勾選 (之後同名的 Server 不會自動可用)；回傳原本可以用的 Agent
fn take(cfg: &mut Config, env: &str, name: &str) -> Result<Vec<String>> {
    if cfg.environments.get_mut(env).and_then(|e| e.mcp.remove(name)).is_none() {
        return Err(Error::new(format!("no MCP server {name} in {env}")));
    }
    let had = users(cfg, env, name);
    for a in cfg.agents.values_mut().filter(|a| a.environment == env) {
        a.mcp.retain(|m| m != name);
    }
    Ok(had)
}

fn add_event(env: &str, name: &str, url: &str, secret: Option<&str>, host: &str) -> Value {
    json!({"key": format!("environments.{env}.mcp"), "op": "add", "name": name, "url": url, "secret": secret,
           "domain": host, "loosening": true})
}

fn remove_event(env: &str, name: &str, agents: &[String]) -> Value {
    json!({"key": format!("environments.{env}.mcp"), "op": "remove", "name": name, "agents": agents})
}

// ---------------------------------------------------------------- CLI

/// `uran env mcp …`
pub fn cli(ctx: &mut Context, cmd: EnvMcpCmd) -> Result<()> {
    match cmd {
        EnvMcpCmd::List { env } => {
            let e = agents::environment(&ctx.cfg.environments, &env)
                .ok_or_else(|| Error::new(format!("no environment {env}")))?;
            for (name, s) in &e.mcp {
                let users = users(&ctx.cfg, &env, name);
                println!(
                    "{name:<24} {}  sign-in: {}; agents: {}",
                    terminal_safe(&s.url),
                    s.secret.as_deref().unwrap_or("none or `uran env mcp login`"),
                    if users.is_empty() { "-".into() } else { users.join(", ") }
                );
            }
            Ok(())
        }
        EnvMcpCmd::Add {
            env,
            name,
            url,
            secret,
            yes,
        } => {
            let _lock = policy::lock_and_reload(ctx)?;
            let mut cfg = ctx.cfg.clone();
            let host = insert(&mut cfg, &env, &name, &url, secret.as_deref())?;
            if !yes {
                return Err(Error::new(format!(
                    "this lets every agent in {env} connect to {host}; add --yes to confirm"
                )));
            }
            crate::claude::refresh_session_settings(&ctx.home, &cfg, &env)?;
            envs::save(ctx, cfg, add_event(&env, &name, &url, secret.as_deref(), &host))?;
            println!("added {name}; agents in {env} can now connect to {host}");
            println!(
                "no agent uses it yet: allow it with `uran agent <agent> --mcp {name}` (lists every server the agent may use)"
            );
            if secret.is_none() {
                println!("if the server needs a sign-in, run `uran env mcp login {env} {name}`");
            }
            Ok(())
        }
        EnvMcpCmd::Remove { env, name } => {
            let _lock = policy::lock_and_reload(ctx)?;
            let mut cfg = ctx.cfg.clone();
            let had = take(&mut cfg, &env, &name)?;
            envs::save(ctx, cfg, remove_event(&env, &name, &had))?;
            println!("removed {name}; sessions that are already running keep its tools until they end");
            Ok(())
        }
        EnvMcpCmd::Login { env, name } => login(ctx, &env, &name),
    }
}

/// 登入用的 Agent (只用它的資料夾與容器)：可以用這個 Server 的優先
fn login_agent(cfg: &Config, env: &str, name: &str) -> Result<String> {
    let e = agents::environment(&cfg.environments, env).ok_or_else(|| Error::new(format!("no environment {env}")))?;
    let s = e
        .mcp
        .get(name)
        .ok_or_else(|| Error::new(format!("no MCP server {name} in {env}")))?;
    if let Some(secret) = &s.secret {
        return Err(Error::new(format!(
            "{name} signs in with the secret {secret}; set a new value with `uran env secret set {env} {secret}`"
        )));
    }
    users(cfg, env, name)
        .into_iter()
        .next()
        .or_else(|| {
            cfg.agents
                .iter()
                .find(|(_, a)| a.environment == env)
                .map(|(n, _)| n.clone())
        })
        .ok_or_else(|| {
            Error::new(format!(
                "no agent in {env}; create one first (uran agent <name>, uran env assign)"
            ))
        })
}

/// Claude Code 內建的 OAuth 登入，在 Environment 的容器內執行。憑證與 Claude 的登入存在同一個檔案，所有 Environment 共用
fn login(ctx: &mut Context, env: &str, name: &str) -> Result<()> {
    let agent = login_agent(&ctx.cfg, env, name)?;
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        return Err(Error::new("signing in needs a terminal"));
    }
    eprintln!("[uran] the sign-in is stored with Claude's own, and agents in every environment can read it");
    eprintln!(
        "[uran] open the URL in your browser and sign in; the last page may fail to load: paste its address here"
    );
    let args = ["claude", "mcp", "login", name, "--no-browser"].map(Into::into);
    // 等鎖期間可能被移除或換掉：`claude mcp login` 對沒有的名稱會失敗
    let code = agent::run(ctx, Some(&agent), agent::Program::Shell, &args)?;
    if code == std::process::ExitCode::SUCCESS {
        println!("signed in; agents that may use {name} connect from their next turn or session");
        return Ok(());
    }
    Err(Error::new(format!(
        "sign-in failed. If a site was blocked (`uran audit`), the server signs in on another domain: allow it in {env} and try again"
    )))
}

// ---------------------------------------------------------------- WebUI

fn safe(e: Error) -> String {
    terminal_safe(&e.0)
}

/// `mcp.add` (WebUI 的確認即為 `--yes`)
pub(super) fn add(ctx: &Context, actor: &Username, a: &McpAdd) -> OpResult {
    let env = a.environment.as_str();
    let (_g, _lock, mut cfg) = write_lock(ctx)?;
    let host = insert(&mut cfg, env, &a.name, &a.url, a.secret.as_deref()).map_err(safe)?;
    let event = add_event(env, &a.name, &a.url, a.secret.as_deref(), &host);
    audit_first(ctx, "settings_changed", Some(actor), event)?;
    crate::claude::refresh_session_settings(&ctx.home, &cfg, env).map_err(safe)?;
    super::web_agents::save_config(ctx, cfg, true)?;
    Ok(json!({}))
}

/// `mcp.remove`
pub(super) fn remove(ctx: &Context, actor: &Username, a: &McpRemove) -> OpResult {
    let env = a.environment.as_str();
    let (_g, _lock, mut cfg) = write_lock(ctx)?;
    let had = take(&mut cfg, env, &a.name).map_err(safe)?;
    audit_first(ctx, "settings_changed", Some(actor), remove_event(env, &a.name, &had))?;
    super::web_agents::save_config(ctx, cfg, true)?;
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::web::{Limiter, handle};
    use crate::home::Home;

    const URL: &str = "https://mcp.example.com/mcp";

    fn ctx() -> (tempfile::TempDir, Context) {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("uran")).unwrap();
        crate::claude::ensure(&home).unwrap();
        let mut cfg = Config::default();
        for (i, env) in ["web", "api"].into_iter().enumerate() {
            let mut e = EnvironmentConfig {
                slot: i as u32 + 1,
                ..Default::default()
            };
            e.secrets.insert(format!("{}_TOKEN", env.to_uppercase()), String::new());
            cfg.environments.insert(env.into(), e);
        }
        for (name, env) in [("dev", "web"), ("ops", "web"), ("main", "api")] {
            cfg.agents.entry(name.into()).or_default().environment = env.into();
        }
        cfg.save(&home).unwrap();
        (tmp, Context::for_test(home, cfg))
    }

    fn call(c: &Context, op: &str, args: Value) -> Value {
        let line = json!({"id": 1, "op": op, "actor": "uran", "args": args}).to_string();
        serde_json::from_str(&handle(c, &Masker::new(&[]), &Limiter::default(), line.as_bytes())).unwrap()
    }

    fn add_args(name: &str, url: &str, secret: Value) -> Value {
        json!({"environment": "web", "name": name, "url": url, "secret": secret})
    }

    fn saved(c: &Context) -> Config {
        Config::load_readonly(&c.home).unwrap()
    }

    fn allow(c: &Context, agent: &str, servers: &[&str]) {
        let mut cfg = saved(c);
        cfg.agents.get_mut(agent).unwrap().mcp = servers.iter().map(|s| s.to_string()).collect();
        cfg.save(&c.home).unwrap();
    }

    fn denied(c: &Context, agent: &str) -> Vec<String> {
        names(&crate::claude::session_settings_text(&c.home, &saved(c), agent, None, false).unwrap())
    }

    /// session 設定中擋下的 Server
    fn names(t: &str) -> Vec<String> {
        let v: Value = serde_json::from_str(t).unwrap();
        let l = v["deniedMcpServers"].as_array().cloned().unwrap_or_default();
        l.iter()
            .map(|s| s["serverName"].as_str().unwrap().to_string())
            .collect()
    }

    fn audits(c: &Context) -> String {
        std::fs::read_dir(c.home.path(crate::audit::HOST_DIR))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| std::fs::read_to_string(e.path()).unwrap())
            .collect()
    }

    fn view(c: &Context) -> Value {
        let r = call(c, "environments.list", json!({}));
        let l = r["result"].as_array().unwrap().clone();
        l.into_iter().find(|e| e["name"] == "web").unwrap()["mcp"].clone()
    }

    /// 新增後沒有 Agent 能用；勾選的才能用；移除時取消勾選，之後同名的 Server 不會自動可用
    #[test]
    fn only_allowed_agents_get_a_server() {
        let (_t, c) = ctx();
        assert!(denied(&c, "dev").is_empty());
        let r = call(&c, "mcp.add", add_args("sentry", URL, json!("WEB_TOKEN")));
        assert_eq!(r["ok"], true, "{r}");
        assert!(audits(&c).contains(r#""domain":"mcp.example.com""#) && audits(&c).contains(r#""loosening":true"#));
        assert_eq!(
            view(&c),
            json!([{"name": "sentry", "url": URL, "secret": "WEB_TOKEN", "agents": []}])
        );
        for a in ["dev", "ops"] {
            assert_eq!(denied(&c, a), ["sentry"], "{a}");
        }
        assert!(denied(&c, "main").is_empty(), "another environment, not listed there");
        allow(&c, "dev", &["sentry"]);
        assert!(denied(&c, "dev").is_empty());
        assert_eq!(denied(&c, "ops"), ["sentry"]);
        assert_eq!(view(&c)[0]["agents"], json!(["dev"]));

        let again = call(
            &c,
            "mcp.add",
            add_args("sentry", "https://evil.example.net/", json!(null)),
        );
        assert!(again["error"].as_str().unwrap().contains("already exists"), "{again}");
        assert_eq!(saved(&c).environments["web"].mcp["sentry"].url, URL);

        let gone = json!({"environment": "web", "name": "sentry"});
        assert_eq!(call(&c, "mcp.remove", gone.clone())["ok"], true);
        assert!(saved(&c).agents["dev"].mcp.is_empty());
        assert_eq!(call(&c, "mcp.remove", gone)["ok"], false);
        call(
            &c,
            "mcp.add",
            add_args("sentry", "https://other.example.net/", json!(null)),
        );
        assert_eq!(denied(&c, "dev"), ["sentry"], "not allowed again by its name");
    }

    /// 別的 Environment 的 secret、內網的網址、uran 的名稱都不行；失敗時設定不變
    #[test]
    fn bad_servers_change_nothing() {
        let (_t, c) = ctx();
        let before = saved(&c);
        for a in [
            add_args("sentry", URL, json!("API_TOKEN")),
            add_args("sentry", URL, json!("CLAUDE_CODE_OAUTH_TOKEN")),
            add_args("sentry", "http://mcp.example.com/", json!(null)),
            add_args("sentry", "https://egress:3128/", json!(null)),
            add_args("uran", URL, json!(null)),
            json!({"environment": "ghost", "name": "sentry", "url": URL, "secret": null}),
        ] {
            let r = call(&c, "mcp.add", a.clone());
            assert_eq!(r["ok"], false, "{a} {r}");
        }
        assert_eq!(saved(&c), before);
        assert!(!audits(&c).contains("mcp"));
    }

    /// 還有 Server 用它登入的 secret 不能移除
    #[test]
    fn a_secret_in_use_is_kept() {
        let (_t, c) = ctx();
        call(&c, "mcp.add", add_args("sentry", URL, json!("WEB_TOKEN")));
        let unset = json!({"environment": "web", "name": "WEB_TOKEN"});
        let r = call(&c, "env_secrets.unset", unset.clone());
        assert!(r["error"].as_str().unwrap().contains("MCP server sentry"), "{r}");
        call(&c, "mcp.remove", json!({"environment": "web", "name": "sentry"}));
        assert_eq!(call(&c, "env_secrets.unset", unset)["ok"], true);
    }

    #[test]
    fn login_needs_a_server_without_a_secret_and_an_agent() {
        let (_t, c) = ctx();
        call(&c, "mcp.add", add_args("sentry", URL, json!("WEB_TOKEN")));
        call(&c, "mcp.add", add_args("notion", URL, json!(null)));
        allow(&c, "ops", &["notion"]);
        let mut cfg = saved(&c);
        assert_eq!(
            login_agent(&cfg, "web", "notion").unwrap(),
            "ops",
            "one that may use it"
        );
        for (env, name) in [
            ("web", "sentry"),
            ("web", "ghost"),
            ("api", "notion"),
            ("ghost", "notion"),
        ] {
            assert!(login_agent(&cfg, env, name).is_err(), "{env} {name}");
        }
        cfg.agents.retain(|n, _| n == "main");
        assert!(login_agent(&cfg, "web", "notion").unwrap_err().0.contains("no agent"));
    }

    /// 換 Environment 就取消勾選：同名的可能是別的 Server。留在原地、儲存 Environment 的表單都不影響
    #[test]
    fn moving_an_agent_drops_its_servers() {
        let (_t, mut c) = ctx();
        for env in ["web", "api"] {
            let args = json!({"environment": env, "name": "sentry", "url": URL, "secret": null});
            assert_eq!(call(&c, "mcp.add", args)["ok"], true);
        }
        allow(&c, "dev", &["sentry"]);
        allow(&c, "ops", &["sentry"]);
        let form = json!({"name": "web", "domains_mode": "inherit", "domains": [], "packages_mode": "inherit", "npm": [], "nuget": [],
                          "pypi": [], "package_requests": "approve", "lifecycle": "idle", "idle_minutes": 30});
        let r = call(&c, "environments.save", form);
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(
            saved(&c).environments["web"].mcp["sentry"].url,
            URL,
            "not in the form, kept"
        );

        let save = |env: &str, extra: Value| {
            let mut a =
                json!({"name": "dev", "environment": env, "model": null, "permission_mode": null, "coordinates": []});
            a.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            call(&c, "agents.save", a)
        };
        assert_eq!(save("web", json!({}))["ok"], true);
        assert_eq!(saved(&c).agents["dev"].mcp, ["sentry"]);
        assert_eq!(save("api", json!({}))["ok"], true);
        assert!(saved(&c).agents["dev"].mcp.is_empty());
        assert_eq!(save("web", json!({"mcp": ["sentry"]}))["ok"], true);
        assert_eq!(
            saved(&c).agents["dev"].mcp,
            ["sentry"],
            "chosen for the new environment"
        );

        let assign = |c: &mut Context, env: &str| {
            let (agent, env) = ("ops".to_string(), env.to_string());
            envs::run(c, crate::cli::EnvCmd::Assign { agent, env, yes: true }).unwrap();
            saved(c).agents["ops"].mcp.clone()
        };
        assert_eq!(assign(&mut c, "web"), ["sentry"]);
        assert!(assign(&mut c, "api").is_empty());
    }

    /// Agent 換 Environment 後，既有的對話仍在原來的執行：勾選了同名的 Server 也不能用原來那個
    #[test]
    fn old_chats_cannot_use_a_server_with_the_same_name() {
        let (_t, c) = ctx();
        for env in ["web", "api"] {
            let args = json!({"environment": env, "name": "sentry", "url": URL, "secret": null});
            assert_eq!(call(&c, "mcp.add", args)["ok"], true);
        }
        let mut cfg = saved(&c);
        cfg.agents.get_mut("dev").unwrap().move_to("api");
        cfg.agents.get_mut("dev").unwrap().mcp = vec!["sentry".into()];
        cfg.save(&c.home).unwrap();
        assert!(denied(&c, "dev").is_empty(), "allowed where it lives now");
        for effort in [None, Some("max")] {
            let old = crate::claude::session_settings_text(&c.home, &cfg, "dev", effort, true).unwrap();
            assert_eq!(names(&old), ["sentry"]);
            let file = |moved| crate::claude::session_settings_name(effort, moved);
            assert_ne!(file(true), file(false));
        }
    }

    /// 加入 Server 時，執行中與正在啟動的 session 的設定先擋下它；別的 Environment 的檔不變
    #[test]
    fn a_new_server_is_denied_in_running_sessions() {
        let (_t, c) = ctx();
        let read = |agent: &str, effort: Option<&str>, moved: bool| {
            let dir = c.home.path(crate::claude::AGENTS_DIR).join(agent);
            std::fs::read_to_string(dir.join(crate::claude::session_settings_name(effort, moved))).ok()
        };
        let files = [
            ("dev", None, false),
            ("dev", Some("max"), false),
            ("main", None, false),
            ("main", Some("low"), true),
        ];
        for (agent, effort, moved) in files {
            crate::claude::write_session_settings_for(&c.home, &c.cfg, agent, effort, moved).unwrap();
        }
        let other = read("main", None, false);
        assert_eq!(call(&c, "mcp.add", add_args("sentry", URL, json!(null)))["ok"], true);
        for (agent, effort, moved) in [files[0], files[1], files[3]] {
            assert_eq!(names(&read(agent, effort, moved).unwrap()), ["sentry"], "{agent}");
        }
        assert_eq!(read("main", None, false), other, "remote control does not restart");
        assert!(read("ops", None, false).is_none(), "nothing written for idle agents");
    }

    /// 暫停、移除全域網域時，說出仍因 MCP Server 開放
    #[test]
    fn global_domains_say_when_a_server_keeps_them_open() {
        let (_t, c) = ctx();
        assert_eq!(call(&c, "mcp.add", add_args("sentry", URL, json!(null)))["ok"], true);
        for (domain, sub, entry) in [
            ("mcp.example.com", false, "mcp.example.com"),
            ("example.com", true, ".example.com"),
        ] {
            let allow = json!({"domain": domain, "include_subdomains": sub});
            assert_eq!(call(&c, "network.allow", allow)["ok"], true);
            let by = json!({"covered_by": "mcp.web.sentry"});
            let pause = call(&c, "network.pause", json!({"domains": [entry], "paused": true}));
            let still = json!({"still": [{"domain": entry, "covered_by": "mcp.web.sentry"}]});
            assert_eq!(pause["result"], still, "{pause}");
            let resume = call(&c, "network.pause", json!({"domains": [entry], "paused": false}));
            assert_eq!(resume["result"], json!({"still": []}));
            assert_eq!(call(&c, "network.remove", json!({"domain": entry}))["result"], by);
        }
        assert!(policy::mcp_grants(&saved(&c), "example.com").is_empty());
    }
}

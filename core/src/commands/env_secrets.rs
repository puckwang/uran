//! 給 agent 的 secret：每個 Environment 各自的環境變數 (`uran env secret`、WebUI 的環境頁)。
//!
//! 名稱與說明在 `environments.<名稱>.secrets`，值在 `~/.uran/secrets/env-<Environment>.<名稱>`。每個回合與
//! `uran agent` 啟動時才帶入 ([`values`] → [`super::agent::exec_command`])：不寫進容器的設定，改了不必重建容器。

use serde_json::json;
use uran_web_proto::Username;
use uran_web_proto::env_secrets::{
    EnvSecretSet, EnvSecretUnset, EnvSecretView, bypasses_connector, check_about, check_name, check_value,
};

use super::web::{Masker, OpResult, audit_first, internal, write_lock};
use super::{Context, policy};
use crate::agents::{self, EnvironmentConfig};
use crate::cli::EnvSecretCmd;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::Home;
use crate::sanitize::terminal_safe;
use crate::secrets;

/// Environment 的 agent 啟動時要帶入的 (名稱, 值)。有一個讀不到就是錯誤：不在少了 token 的情況下開始
pub fn values(home: &Home, cfg: &Config, env: &str) -> Result<Vec<(String, String)>> {
    super::env_secret_files::check_ready(home, cfg, env)?;
    let Some(e) = agents::environment(&cfg.environments, env) else {
        return Ok(Vec::new());
    };
    // 設定跟著別台時，這台還沒有值的先略過：畫面會列出來，不讓整個 Environment 都不能用
    let follows = cfg.host_access.follows.is_some();
    e.secrets
        .keys()
        .filter(|name| !follows || !matches!(secrets::is_set(home, &secrets::env_file(env, name)), Ok(false)))
        .map(|name| {
            let missing = |why: &str| {
                Error::new(format!(
                    "the secret {name} of environment {env} {why}; set it again (uran env secret set {env} {name}, or the environment page of the WebUI) or remove it"
                ))
            };
            match secrets::get(home, &secrets::env_file(env, name)) {
                Ok(Some(v)) => Ok((name.clone(), v)),
                Ok(None) => Err(missing("has no value")),
                // 原因含主機路徑，agent 可能看得到這個錯誤：只寫進終端機或 daemon.log
                Err(e) => {
                    eprintln!("[uran] {}", terminal_safe(&e.0));
                    Err(missing("cannot be read"))
                }
            }
        })
        .collect()
}

/// `environments.list` 用：不含值
pub fn views(home: &Home, env: &str, e: &EnvironmentConfig, mask: &Masker) -> Vec<EnvSecretView> {
    e.secrets
        .iter()
        .map(|(name, about)| EnvSecretView {
            name: name.clone(),
            about: mask.text(about, uran_web_proto::env_secrets::MAX_ABOUT),
            ready: matches!(secrets::get(home, &secrets::env_file(env, name)), Ok(Some(_))),
        })
        .collect()
}

/// Environment 改名：值複製到新的名稱 (設定存檔後才以 [`remove_files`] 刪掉舊的)
pub fn copy_files(home: &Home, e: &EnvironmentConfig, old: &str, new: &str) -> Result<()> {
    for name in e.secrets.keys() {
        if let Some(v) = secrets::get(home, &secrets::env_file(old, name))? {
            secrets::set(home, &secrets::env_file(new, name), &v)?;
        }
    }
    Ok(())
}

/// 刪掉這個 Environment 的所有值 (含設定裡已沒有的)。失敗只警告：設定沒有列出的值不會交給 agent
pub fn remove_files(home: &Home, env: &str) {
    let dir = home.path(crate::home::SECRETS);
    let files = match std::fs::read_dir(&dir) {
        Ok(l) => l.flatten().filter_map(|f| f.file_name().into_string().ok()).collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            eprintln!("[uran] warning: {}: {e}", dir.display());
            Vec::new()
        }
    };
    for f in files {
        if secrets::env_secret(&f).is_some_and(|(e, _)| e == env)
            && let Err(e) = secrets::unset(home, &f)
        {
            eprintln!("[uran] warning: {}", terminal_safe(&e.0));
        }
    }
}

/// 一次新增、換值或改說明；`None` 的欄位不變
struct Change<'a> {
    env: &'a str,
    name: &'a str,
    about: Option<&'a str>,
    value: Option<&'a str>,
    /// 已有同名的就拒絕
    create: bool,
}

impl Change<'_> {
    /// 檢查並改 `cfg`；回傳是不是新的
    fn edit(&self, cfg: &mut Config) -> Result<bool> {
        check_name(self.name).map_err(|why| Error::new(format!("{}: {why}", self.name)))?;
        if let Some(v) = self.value {
            check_value(v).map_err(Error::new)?;
        }
        if let Some(a) = self.about {
            check_about(a).map_err(Error::new)?;
        }
        if agents::environment(&cfg.environments, self.env).is_none() {
            return Err(Error::new(format!("no environment {}", self.env)));
        }
        let list = &mut cfg.environments.entry(self.env.to_string()).or_default().secrets;
        let new = !list.contains_key(self.name);
        if !new && self.create {
            return Err(Error::new(format!(
                "{} already exists in {}; replace its value instead",
                self.name, self.env
            )));
        }
        if new && self.value.is_none() {
            return Err(Error::new(format!("no secret {} in {}", self.name, self.env)));
        }
        let about = list.entry(self.name.to_string()).or_default();
        if let Some(a) = self.about {
            *about = a.to_string();
        }
        cfg.check()?;
        Ok(new)
    }

    fn event(&self, new: bool) -> serde_json::Value {
        json!({"key": format!("environments.{}.secrets", self.env), "op": if new { "add" } else { "set" },
               "name": self.name, "value_changed": self.value.is_some(), "loosening": new})
    }

    /// 先寫值再存設定：設定列出的一定有值。設定沒存成時，新的值不留下
    fn save(&self, home: &Home, cfg: &Config, new: bool) -> Result<()> {
        let file = secrets::env_file(self.env, self.name);
        if let Some(v) = self.value {
            secrets::set(home, &file, v)?;
        }
        cfg.save(home).inspect_err(|_| {
            // 讀不到設定時保留：可能已被引用
            let listed = Config::load_readonly(home).map_or(true, |c| {
                agents::environment(&c.environments, self.env).is_some_and(|e| e.secrets.contains_key(self.name))
            });
            if new && !listed {
                let _ = secrets::unset(home, &file);
            }
        })
    }
}

/// 從 `cfg` 移除；沒有這一個，或還有 MCP Server 在用時為錯誤
fn take(cfg: &mut Config, env: &str, name: &str) -> Result<()> {
    // MCP Server 用它登入：先移除 Server，不留下登入不了的
    if let Some((server, _)) = cfg
        .environments
        .get(env)
        .and_then(|e| e.mcp.iter().find(|(_, s)| s.secret.as_deref() == Some(name)))
    {
        return Err(Error::new(format!(
            "the MCP server {server} of {env} signs in with {name}; remove the server first"
        )));
    }
    match cfg.environments.get_mut(env).and_then(|e| e.secrets.remove(name)) {
        Some(_) => Ok(()),
        None => Err(Error::new(format!("no secret {name} in {env}"))),
    }
}

fn unset_event(env: &str, name: &str) -> serde_json::Value {
    json!({"key": format!("environments.{env}.secrets"), "op": "remove", "name": name})
}

// ---------------------------------------------------------------- CLI

/// `uran env secret …`
pub fn cli(ctx: &mut Context, cmd: EnvSecretCmd) -> Result<()> {
    match cmd {
        EnvSecretCmd::List { env } => {
            let e = agents::environment(&ctx.cfg.environments, &env)
                .ok_or_else(|| Error::new(format!("no environment {env}")))?;
            for (name, about) in &e.secrets {
                let state = match secrets::get(&ctx.home, &secrets::env_file(&env, name)) {
                    Ok(Some(_)) => "set",
                    _ => "unreadable",
                };
                println!("{name:<24} {state:<10} {}", terminal_safe(about));
            }
            Ok(())
        }
        EnvSecretCmd::Set { env, name, about } => {
            // 輸入值之前先檢查；之後取得鎖並重讀設定再檢查一次
            let change = |value| Change {
                env: &env,
                name: &name,
                about: about.as_deref(),
                value: Some(value),
                create: false,
            };
            change("placeholder").edit(&mut ctx.cfg.clone())?;
            let value = super::settings::read_value(&name)?;
            let _lock = policy::lock_and_reload(ctx)?;
            let mut cfg = ctx.cfg.clone();
            let change = change(&value);
            let new = change.edit(&mut cfg)?;
            change.save(&ctx.home, &cfg, new)?;
            ctx.cfg = cfg;
            policy::audit(ctx, change.event(new));
            println!("saved; agents in {env} get {name} from their next turn or session");
            if bypasses_connector(&name, Some(&value)) {
                eprintln!(
                    "[uran] warning: with a GitLab or GitHub token, agents can call the API directly, without uran's approvals and secret scan"
                );
            }
            Ok(())
        }
        EnvSecretCmd::Unset { env, name } => {
            let _lock = policy::lock_and_reload(ctx)?;
            let mut cfg = ctx.cfg.clone();
            take(&mut cfg, &env, &name)?;
            cfg.save(&ctx.home)?;
            ctx.cfg = cfg;
            policy::audit(ctx, unset_event(&env, &name));
            secrets::unset(&ctx.home, &secrets::env_file(&env, &name))?;
            println!(
                "removed {name}; programs that are already running keep it, so revoke it at its provider to stop its use"
            );
            Ok(())
        }
    }
}

// ---------------------------------------------------------------- WebUI

fn safe(e: Error) -> String {
    terminal_safe(&e.0)
}

/// `env_secrets.set`：值不出現在錯誤、稽核與回覆中
pub(super) fn set(ctx: &Context, mask: &Masker, actor: &Username, a: &EnvSecretSet) -> OpResult {
    let change = Change {
        env: a.environment.as_str(),
        name: &a.name,
        about: Some(&a.about),
        value: a.value.as_ref().map(|v| v.expose()),
        create: a.create,
    };
    let (_g, _lock, mut cfg) = write_lock(ctx)?;
    let new = change.edit(&mut cfg).map_err(safe)?;
    audit_first(ctx, "settings_changed", Some(actor), change.event(new))?;
    // 先加入遮蔽，再寫檔：之後任何回覆都不會含新值
    if let Some(v) = change.value {
        mask.add(v);
        super::chat::add_secret(v);
    }
    change.save(&ctx.home, &cfg, new).map_err(internal)?;
    Ok(json!({}))
}

/// `env_secrets.unset`
pub(super) fn unset(ctx: &Context, actor: &Username, a: &EnvSecretUnset) -> OpResult {
    let env = a.environment.as_str();
    let (_g, _lock, mut cfg) = write_lock(ctx)?;
    take(&mut cfg, env, &a.name).map_err(safe)?;
    audit_first(ctx, "settings_changed", Some(actor), unset_event(env, &a.name))?;
    cfg.save(&ctx.home).map_err(internal)?;
    secrets::unset(&ctx.home, &secrets::env_file(env, &a.name)).map_err(internal)?;
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::web::{Limiter, handle};
    use serde_json::Value;
    use std::os::unix::fs::PermissionsExt;

    const VALUE: &str = "sntrys-0123456789abcdef";

    fn ctx() -> (tempfile::TempDir, Context) {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("uran")).unwrap();
        let mut cfg = Config::default();
        cfg.environments.insert(
            "web".into(),
            EnvironmentConfig {
                slot: 1,
                ..Default::default()
            },
        );
        cfg.save(&home).unwrap();
        (tmp, Context::for_test(home, cfg))
    }

    fn call_with(c: &Context, mask: &Masker, op: &str, args: Value) -> Value {
        let line = json!({"id": 1, "op": op, "actor": "uran", "args": args}).to_string();
        serde_json::from_str(&handle(c, mask, &Limiter::default(), line.as_bytes())).unwrap()
    }

    fn call(c: &Context, op: &str, args: Value) -> Value {
        call_with(c, &Masker::new(&[]), op, args)
    }

    fn args(name: &str, value: Value, create: bool) -> Value {
        json!({"environment": "web", "name": name, "about": "查 Sentry", "value": value, "create": create})
    }

    fn stored(c: &Context, env: &str) -> Vec<(String, String)> {
        values(&c.home, &Config::load_readonly(&c.home).unwrap(), env).unwrap()
    }

    fn audits(c: &Context) -> String {
        std::fs::read_dir(c.home.path(crate::audit::HOST_DIR))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| std::fs::read_to_string(e.path()).unwrap())
            .collect()
    }

    fn files(c: &Context) -> Vec<String> {
        let mut l: Vec<String> = std::fs::read_dir(c.home.path(crate::home::SECRETS))
            .into_iter()
            .flatten()
            .flatten()
            .map(|f| f.file_name().into_string().unwrap())
            .collect();
        l.sort();
        l
    }

    #[test]
    fn a_secret_is_set_replaced_and_removed_without_showing_its_value() {
        let (_t, c) = ctx();
        let mask = Masker::new(&[]);
        let r = call_with(&c, &mask, "env_secrets.set", args("SENTRY_TOKEN", json!(VALUE), true));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(stored(&c, "web"), [("SENTRY_TOKEN".to_string(), VALUE.to_string())]);
        assert!(stored(&c, "default").is_empty(), "other environments do not get it");
        assert!(!mask.text(VALUE, 99).contains(VALUE), "masked at once");
        let mode = std::fs::metadata(c.home.path("secrets/env-web.SENTRY_TOKEN")).unwrap();
        assert_eq!(mode.permissions().mode() & 0o777, 0o600);

        // 新增不覆寫同名的
        let e = call(
            &c,
            "env_secrets.set",
            args("SENTRY_TOKEN", json!("another-value"), true),
        );
        assert!(e["error"].as_str().unwrap().contains("already exists"), "{e}");
        assert_eq!(stored(&c, "web")[0].1, VALUE);
        // 只改說明：值不變
        let mut about = args("SENTRY_TOKEN", Value::Null, false);
        about["about"] = json!("唯讀");
        assert_eq!(call(&c, "env_secrets.set", about)["ok"], true);
        assert_eq!(stored(&c, "web")[0].1, VALUE);
        let list = call(&c, "environments.list", json!({}));
        let web = list["result"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"] == "web")
            .unwrap();
        assert_eq!(
            web["secrets"],
            json!([{"name": "SENTRY_TOKEN", "about": "唯讀", "ready": true}])
        );
        let new = call(
            &c,
            "env_secrets.set",
            args("SENTRY_TOKEN", json!("replaced-value"), false),
        );
        assert_eq!(stored(&c, "web")[0].1, "replaced-value");

        let toml = std::fs::read_to_string(c.home.path(crate::home::SETTINGS)).unwrap();
        let seen = format!("{r}{e}{list}{new}{toml}{}", audits(&c));
        for v in [VALUE, "another-value", "replaced-value"] {
            assert!(!seen.contains(v), "{v} is shown");
        }
        assert!(
            audits(&c).contains(r#""key":"environments.web.secrets","loosening":true"#),
            "{}",
            audits(&c)
        );

        let gone = json!({"environment": "web", "name": "SENTRY_TOKEN"});
        assert_eq!(call(&c, "env_secrets.unset", gone.clone())["ok"], true);
        assert!(stored(&c, "web").is_empty() && files(&c).is_empty());
        assert_eq!(call(&c, "env_secrets.unset", gone)["ok"], false);
    }

    /// 繞過：titania 被攻破時直接送的參數。都不留下設定與檔案，也不改到別的秘密
    #[test]
    fn bad_requests_leave_nothing_behind() {
        let (_t, c) = ctx();
        let before = std::fs::read_to_string(c.home.path(crate::home::SETTINGS)).unwrap();
        for (k, v) in [
            ("environment", json!("missing")),
            ("environment", json!("../web")),
            ("environment", json!("web.X")),
            ("environment", json!("Web")),
            ("name", json!("LD_PRELOAD")),
            ("name", json!("HTTPS_PROXY")),
            ("name", json!("https_proxy")),
            ("name", json!("DOCKER_HOST")),
            ("name", json!("PATH")),
            ("name", json!("URAN_AGENT")),
            ("name", json!("ANTHROPIC_BASE_URL")),
            ("name", json!("A=B")),
            ("name", json!("A/../../github")),
            ("name", json!("A\u{0}")),
            ("value", json!("short")),
            ("value", json!("two\nlines-of-text")),
            ("value", json!(null)),
            ("value", json!(["12345678"])),
            ("about", json!("a\nb")),
            ("extra", json!(true)),
        ] {
            let mut a = args("SENTRY_TOKEN", json!(VALUE), true);
            a[k] = v.clone();
            let r = call(&c, "env_secrets.set", a);
            assert_eq!(r["ok"], false, "{k} {v}: {r}");
            assert!(!r.to_string().contains(VALUE), "{k} {v}: {r}");
        }
        assert!(files(&c).is_empty(), "{:?}", files(&c));
        assert_eq!(
            std::fs::read_to_string(c.home.path(crate::home::SETTINGS)).unwrap(),
            before
        );
    }

    #[test]
    fn at_most_32_per_environment() {
        let (_t, c) = ctx();
        let mut cfg = Config::load_readonly(&c.home).unwrap();
        let add = |cfg: &mut Config, name: &str| {
            Change {
                env: "web",
                name,
                about: None,
                value: Some(VALUE),
                create: true,
            }
            .edit(cfg)
        };
        for i in 0..32 {
            assert!(add(&mut cfg, &format!("T{i}")).unwrap());
        }
        assert!(add(&mut cfg, "T32").unwrap_err().0.contains("at most 32"));
    }

    /// 讀不到 (權限被放寬、檔案不見)：不開始，指出是哪一個，不含主機路徑
    #[test]
    fn an_unreadable_value_is_an_error() {
        let (_t, c) = ctx();
        call(&c, "env_secrets.set", args("SENTRY_TOKEN", json!(VALUE), true));
        let cfg = Config::load_readonly(&c.home).unwrap();
        let p = c.home.path("secrets/env-web.SENTRY_TOKEN");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        for _ in 0..2 {
            let e = values(&c.home, &cfg, "web").unwrap_err().0;
            assert!(
                e.contains("SENTRY_TOKEN") && !e.contains(&*c.home.root.to_string_lossy()),
                "{e}"
            );
            assert!(!views(&c.home, "web", &cfg.environments["web"], &Masker::new(&[]))[0].ready);
            let _ = std::fs::remove_file(&p);
        }
        assert!(values(&c.home, &cfg, "default").unwrap().is_empty());
    }

    /// 儲存 Environment 的表單不含 secret：不能因此清掉
    #[test]
    fn saving_the_environment_keeps_its_secrets() {
        let (_t, c) = ctx();
        call(&c, "env_secrets.set", args("SENTRY_TOKEN", json!(VALUE), true));
        let r = call(
            &c,
            "environments.save",
            json!({"name": "web", "domains_mode": "inherit", "domains": [], "packages_mode": "inherit", "npm": [],
                   "nuget": [], "pypi": [], "package_requests": "deny", "lifecycle": "idle", "idle_minutes": 30}),
        );
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(stored(&c, "web").len(), 1);
    }

    /// 改名時值跟著走；沒完成時留在舊的。刪除後同名的 Environment 不繼承。名稱只是開頭相同的不受影響
    #[test]
    fn values_follow_the_environment() {
        let (_t, c) = ctx();
        call(&c, "env_secrets.set", args("SENTRY_TOKEN", json!(VALUE), true));
        secrets::set(&c.home, "env-web-2.SENTRY_TOKEN", "other-value").unwrap();
        secrets::set(&c.home, "gitlab-bot-token", "glpat-0123456789").unwrap();
        let e = Config::load_readonly(&c.home).unwrap().environments["web"].clone();
        copy_files(&c.home, &e, "web", "api").unwrap();
        assert_eq!(
            files(&c),
            [
                "env-api.SENTRY_TOKEN",
                "env-web-2.SENTRY_TOKEN",
                "env-web.SENTRY_TOKEN",
                "gitlab-bot-token"
            ]
        );
        super::super::envs::revert_rename(&c.home, "web", "api");
        assert_eq!(
            files(&c),
            ["env-web-2.SENTRY_TOKEN", "env-web.SENTRY_TOKEN", "gitlab-bot-token"]
        );
        // 設定還有它：不刪
        super::super::envs::finish_removal(&c.home, "web");
        assert_eq!(stored(&c, "web").len(), 1);
        let mut cfg = Config::load_readonly(&c.home).unwrap();
        cfg.environments.remove("web");
        cfg.save(&c.home).unwrap();
        super::super::envs::finish_removal(&c.home, "web");
        assert_eq!(files(&c), ["env-web-2.SENTRY_TOKEN", "gitlab-bot-token"]);
    }
}

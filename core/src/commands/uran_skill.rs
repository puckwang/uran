//! 內建 `uran` Skill 用的 MCP tool (docs/mcp-tools.md)：`uran_info`、`propose_setting`。
//!
//! - `uran_info`：唯讀。版本、自己的 Environment、服務狀態、可以提出變更的設定的目前值；不含秘密
//! - `propose_setting`：提出一項設定變更或加一個網域，建立核准 [`SETTING_ACTION`]；使用者核准後由
//!   [`super::envs::after_approval`] 套用 ([`apply`])。一律由使用者決定：不在 `permits::ACTIONS` (不能設成
//!   notify、silent)，也不在 `permits::parent_may_approve` (主對話不能代核准)
//!
//! 處理過不受信任內容的對話與任務不能提出，也看不到設定的值 (外部人寫的內容不能藉此誘導放寬)。

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::daemon::{Env, SETTING_ACTION, payload_hash, session_task};
use super::envs::{GLOBAL_LIST, OWN_LIST, audit_required, refuse_approved, still_approved};
use super::settings::{self, Level};
use super::{Context, services};
use crate::agents::Inherit;
use crate::cli::Service;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::tasks::{Approval, Store};
use crate::{approval_text, permits, sanitize};

/// 加網域時的 `key` (不是設定鍵；值為一個網域)
pub const DOMAIN_KEY: &str = "network";
/// 監督 Agent 用的設定：Agent 不能提出變更，`uran_info` 也不列出目前值
const OVERSIGHT: &[&str] = &[
    "agent.telemetry",
    "agent.audit_source",
    "agent.decoys",
    "agent.decoy_locations",
    "tool_scan.enabled",
    "tool_scan.commands",
    "tool_scan.scripts",
    "tool_scan.web",
    "tool_scan.mcp",
    "tool_scan.posts",
    "tool_scan.files",
    "tool_scan.results.enabled",
    "tool_scan.results.web",
    "tool_scan.results.mcp",
    "tool_scan.results.hosts",
    "tool_scan.results.output",
    "tool_scan.results.agents",
    "tool_scan.results.except",
    "tool_scan.results.hold_after_read",
    "tool_scan.results.overrides",
    "tool_scan.results.identity",
    "tool_scan.results.conceal",
    "tool_scan.results.exfil",
    "tool_scan.results.commands",
    "tool_scan.results.verdict",
    "tool_scan.results.hidden",
];
/// 原因的上限 (字元)
const MAX_REASON: usize = 500;
/// 新的值、目前的值顯示在摘要的上限 (字元)：放不下時拒絕 (使用者要看得到全部才能決定)
const MAX_VALUE: usize = 500;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposeArgs {
    key: String,
    /// 必填 (可為 `null`：恢復預設值)：省略時拒絕，不當成 `null`
    #[serde(deserialize_with = "Value::deserialize")]
    value: Value,
    reason: String,
}

/// 核准綁定的內容 (`approvals.detail`)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum Detail {
    /// `raw`：`uran config set` 的原始值 (`None` 恢復預設)；`old`、`new`：核准時看到的值；`loosening`：畫面有沒有標示放寬
    Setting {
        key: String,
        raw: Option<String>,
        old: Value,
        new: Value,
        loosening: bool,
        /// 摘要有警告：變更後會停止處理 GitLab 任務 ([`crate::terms::would_block`])
        blocks: bool,
    },
    /// `list`：加進全域或 Environment 自己的清單
    Domain { env: String, domain: String, list: String },
}

/// 這個核准作用在哪個 Environment (加網域)；設定變更為 `None`。讀不懂的內容也是 `None` (套用時會拒絕)
pub fn environment_of(ap: &Approval) -> Option<String> {
    match serde_json::from_str(&ap.detail) {
        Ok(Detail::Domain { env, .. }) if ap.action == SETTING_ACTION => Some(env),
        _ => None,
    }
}

/// 發出請求的回合
pub(super) struct Caller {
    pub environment: String,
    /// 處理過不受信任的內容
    pub untrusted: bool,
}

/// 以 session 找出發出請求的回合：WebUI 的對話、任務回合或 `uran agent` 的互動 session，請求要來自它的 Environment。
/// 對不到時拒絕 (不知道有沒有處理過不受信任的內容；fail closed)
pub(super) fn caller(
    store: &Store,
    env: &Env,
    cfg: &Config,
    agent: &str,
    session: &str,
    source: Option<&str>,
) -> Result<Caller> {
    let refused = || Error::new("this tool only works in one of your own sessions, from your own environment");
    let turn = super::chat::live_turn(agent, session);
    let live = env
        .sessions()
        .into_iter()
        // 對話的回合只由 `live_turn` 認：剛停止的回合不當成一般 session (否則會略過對話的不受信任檢查)
        .find(|s| turn.is_none() && s.kind != "chat" && !session.is_empty() && s.id == session && s.agent == agent);
    let environment = match (&turn, &live) {
        (Some((_, e)), _) => e.clone(),
        (None, Some(s)) => s.environment.clone(),
        (None, None) => return Err(refused()),
    };
    let want = crate::agents::ip_of(&cfg.environments, &environment);
    if want.is_none() || source != want.as_deref() {
        return Err(refused());
    }
    // 對話：曾經處理過就算 (上下文仍有外部人寫的內容)
    let tainted = match &turn {
        Some((id, _)) => store.chat_tainted(id)?,
        None => false,
    };
    // 這段對話或 session 自己接手過的 (含已結束的)
    let mut task = store.session_claimed_untrusted(session, turn.as_ref().map(|(id, _)| id.as_str()))?;
    // 其他 session 沒有對話紀錄可查：再看它的任務與這個 agent 接手中的任務
    if let Some(s) = &live {
        for id in store.claimed_by(agent)?.into_iter().chain(s.task) {
            task |= store.get(id)?.is_none_or(|t| t.untrusted);
        }
    }
    Ok(Caller {
        environment,
        untrusted: tainted || task,
    })
}

/// 可以提出變更的設定鍵；不行時說明該怎麼改
fn check_key(key: &str) -> Result<()> {
    let shown = approval_text::one_line(key, 64);
    if OVERSIGHT.contains(&key) {
        return Err(Error::new(format!(
            "{key} is how the user supervises agents, so agents cannot propose it; only the user changes it"
        )));
    }
    let section = key.split('.').next().unwrap_or_default();
    match section {
        "permissions" => {
            return Err(Error::new(
                "tool permissions cannot be proposed by an agent; the user changes them on the WebUI's permissions page or with `uran permission set`",
            ));
        }
        "agents" | "environments" | "package" | "network_paused" | "ssh" => {
            return Err(Error::new(format!(
                "{section} cannot be proposed here: use tune_self for your own low-risk settings, request_package for a package, request_learn_mode for many packages, key \"{DOMAIN_KEY}\" for a domain; the user changes the rest in the WebUI or the terminal"
            )));
        }
        // 主機的 port 由使用者決定
        "web" if key == "web.dev_port" => {
            return Err(Error::new(
                "web.dev_port cannot be proposed by an agent; the user changes it in the WebUI's settings or with `uran config set web.dev_port <port>`",
            ));
        }
        _ => {}
    }
    match settings::level(key) {
        Some(Level::Direct) => Ok(()),
        Some(Level::Confirm | Level::ReadOnly) => Err(Error::new(format!(
            "{key} can only be changed by the user in a terminal: give them `uran config set {key} <value>`"
        ))),
        None => Err(Error::new(format!(
            "unknown setting {shown:?}; see docs/configuration.md, docs/gitlab/configuration.md and docs/github/configuration.md in the uran skill"
        ))),
    }
}

/// JSON 的值 → `uran config set` 的原始值 (`null` 為恢復預設)。清單以 `,` 連接，所以項目不可含 `,` 與空白
/// (否則一項會變成兩項，與使用者看到的不同)
fn raw_value(v: &Value) -> Result<Option<String>> {
    let bad = || Error::new("value must be null, true, false, an integer >= 0, a string or a list of strings");
    let item = |v: &Value| match v {
        Value::String(s) if s.is_empty() || s.contains(',') || s.chars().any(char::is_whitespace) => {
            Err(Error::new("a list item must not be empty or contain commas or spaces"))
        }
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) if n.as_u64().is_some() => Ok(n.to_string()),
        _ => Err(bad()),
    };
    let raw = match v {
        Value::Null => return Ok(None),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) if n.as_u64().is_some() => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(l) => l.iter().map(item).collect::<Result<Vec<_>>>()?.join(","),
        _ => return Err(bad()),
    };
    if permits::hides(&raw) || raw.chars().any(char::is_control) {
        return Err(Error::new("value must not contain control or invisible characters"));
    }
    Ok(Some(raw))
}

fn current(cfg: &Config, key: &str) -> Value {
    settings::current_value(cfg, key)
        .and_then(|v| serde_json::to_value(v).ok())
        .unwrap_or(Value::Null)
}

/// `propose_setting`
pub fn propose(
    store: &Store,
    env: &Env,
    agent: &str,
    session: &str,
    source: Option<&str>,
    a: ProposeArgs,
) -> Result<Value> {
    let cfg = env.strict_config()?;
    let from = caller(store, env, &cfg, agent, session, source)?;
    if from.untrusted {
        return Err(Error::new(
            "this session handled an untrusted task, so it cannot propose settings; tell the user what you would change and why",
        ));
    }
    let reason = crate::tasks::clean_line(&a.reason, MAX_REASON, "reason")?;
    let (detail, summary, message) = if a.key == DOMAIN_KEY {
        match domain(&cfg, &from.environment, &a.value)? {
            Ok((domain, list)) => {
                let summary =
                    approval_text::allow_domain(agent, &domain, &from.environment, list == GLOBAL_LIST, &reason);
                let detail = Detail::Domain {
                    env: from.environment,
                    domain,
                    list: list.into(),
                };
                (detail, summary, "once approved, the domain is allowed within seconds")
            }
            Err(done) => return Ok(done),
        }
    } else {
        check_key(&a.key)?;
        follows(&cfg, &a.key)?;
        let key = a.key;
        let raw = raw_value(&a.value)?;
        let next = settings::apply_web(&cfg, &key, raw.as_deref())?;
        next.check()?;
        let (old, new) = (current(&cfg, &key), current(&next, &key));
        if next == cfg {
            return Ok(json!({"status": "unchanged", "message": format!("{key} already has this value")}));
        }
        let long = |v: &Value| v.to_string().chars().count() > MAX_VALUE;
        // 目前值可能是使用者手寫的：放不下、有看不見的字元時使用者無法比較，請使用者自己改
        if long(&old) || long(&new) || permits::hides(&old.to_string()) || permits::hides(&new.to_string()) {
            return Err(Error::new(format!(
                "the value of {key} is too long to review in an approval (more than {MAX_VALUE} characters) or has invisible characters; ask the user to change it with `uran config set {key} <value>`"
            )));
        }
        let loosens = settings::loosening(&cfg, &next).then(|| settings::loosening_what(&cfg, &next));
        let blocks = env.home.as_ref().is_some_and(|h| stops_gitlab(h, &cfg, &next));
        let warning = blocks.then_some(approval_text::STOPS_GITLAB);
        let summary = approval_text::setting(agent, &key, &old, &new, loosens, warning, &reason);
        let effect = settings::set_effect(&key);
        let detail = Detail::Setting {
            key,
            raw,
            old,
            new,
            loosening: loosens.is_some(),
            blocks,
        };
        (detail, summary, effect)
    };
    let detail = serde_json::to_value(&detail).map_err(|e| Error::new(e.to_string()))?;
    let hash = payload_hash(&json!({"op": "propose_setting", "agent": agent, "detail": detail}));
    env.check_per_action(store, agent, SETTING_ACTION, &hash, "setting changes")?;
    let task = session_task(store, agent, session)?.unwrap_or(0);
    let ap = env.request_approval(store, task, agent, SETTING_ACTION, &hash, &summary, &detail.to_string())?;
    Ok(json!({
        "pending_approval": ap,
        "message": format!("asked the user to approve (uran approval approve {ap}); uran applies it after approval, do not call this again. When applied: {message}"),
    }))
}

/// 要加的網域與加進哪一份清單；已允許時為 `Err` (給 agent 的回覆)
fn domain(cfg: &Config, env: &str, value: &Value) -> Result<std::result::Result<(String, &'static str), Value>> {
    let text = value
        .as_str()
        .ok_or_else(|| Error::new("value must be one domain, for example \"example.com\""))?;
    let (domain, wide) = super::policy::parse_domain(text)?;
    if wide {
        return Err(Error::new(
            "ask for one domain at a time, without its subdomains; only the user can allow every subdomain",
        ));
    }
    if uran_web_proto::exact_host(&domain).is_some() {
        return Err(Error::new(format!(
            "agents cannot propose host:port or an IP address (uran cannot see what is sent there); give the user `uran network allow {domain} --yes`"
        )));
    }
    let e = crate::agents::environment(&cfg.environments, env)
        .cloned()
        .unwrap_or_default();
    let allowed = crate::assets::environment_domains(cfg, &e);
    let covered = |d: &String| {
        d == &domain
            || d.strip_prefix('.')
                .is_some_and(|base| domain == base || domain.ends_with(d.as_str()))
    };
    if allowed.iter().any(covered) {
        return Ok(Err(
            json!({"status": "allowed", "message": format!("{domain} is already allowed in your environment")}),
        ));
    }
    let list = domain_list(e.domains_mode);
    // 使用者暫停的網域：現在就說明，不建立套用不了的核准
    add_domain(&mut cfg.clone(), env, &domain)?;
    Ok(Ok((domain, list)))
}

/// 變更後會停止處理 GitLab 任務 (變更前沒有)
fn stops_gitlab(home: &crate::home::Home, old: &Config, new: &Config) -> bool {
    use crate::terms::{Terms, auth, would_block};
    let auth = auth(home);
    would_block(&Terms::new(auth, &old.gitlab), &Terms::new(auth, &new.gitlab))
}

/// 網域加進哪一份清單 (與套件相同)：繼承全域的 Environment 為全域，其他為自己的
fn domain_list(mode: Inherit) -> &'static str {
    if mode == Inherit::Inherit {
        GLOBAL_LIST
    } else {
        OWN_LIST
    }
}

/// 使用者暫停的 secret 與機密檔案：agent 拿不到，標出來讓它知道原因
fn paused(yes: bool, mut item: Value) -> Value {
    if yes {
        item["paused"] = true.into();
    }
    item
}

/// 使用者暫停的網域 (含暫停的萬用項目涵蓋的) 不論加進哪一份清單都拒絕：暫停是使用者的決定
fn add_domain(cfg: &mut Config, env: &str, domain: &str) -> Result<()> {
    let covers = |p: &String| {
        p == domain
            || p.strip_prefix('.')
                .is_some_and(|b| b == domain || domain.ends_with(p.as_str()))
    };
    if let Some(p) = cfg.network_paused.iter().find(|p| covers(p)) {
        return Err(Error::new(format!(
            "the user paused {p} in the allowlist, so agents cannot propose {domain}; only the user resumes it (`uran network resume {p}`)"
        )));
    }
    let mode = crate::agents::environment(&cfg.environments, env)
        .ok_or_else(|| Error::new(format!("no environment {env}")))?
        .domains_mode;
    if domain_list(mode) == GLOBAL_LIST {
        super::policy::allow_domain(cfg, domain).map_err(Error::new)?;
        return Ok(());
    }
    let own = &mut cfg.environments.entry(env.to_string()).or_default().domains;
    if !own.iter().any(|d| d == domain) {
        own.push(domain.to_string());
    }
    Ok(())
}

/// 跟著另一台電腦的設定不能在這裡改 (`docs/hosts.md`)
fn follows(cfg: &Config, key: &str) -> Result<()> {
    match super::host_follow::refusal(cfg) {
        Some(why) if !uran_web_proto::wire::own_key(key) => Err(Error::new(why)),
        _ => Ok(()),
    }
}

/// 套用使用者核准的變更 (由 [`super::envs::after_approval`] 呼叫；失敗的處理同該處的表)。
/// 等待期間目前值、清單的範圍或「是否放寬」與使用者看到的不同時不套用
pub fn apply(ctx: &Context, store: &Store, ap: &Approval) -> Result<Option<String>> {
    let Ok(detail) = serde_json::from_str::<Detail>(&ap.detail) else {
        return refuse_approved(store, ap, "invalid setting approval");
    };
    let _lock = crate::lock::Lock::wait_at(
        &ctx.path(crate::lock::START_FILE),
        "another uran is starting services",
        30,
    )?;
    if !still_approved(store, ap.id)? {
        return Ok(None);
    }
    let cfg = Config::load(&ctx.home)?;
    if cfg.pending_migration.is_some() {
        return Err(Error::new(
            "settings.toml needs a confirmed migration first; run `uran config migrate`",
        ));
    }
    let changed = |what: &str| format!("{what} changed after the request; propose it again");
    let (next, event) = match &detail {
        Detail::Setting {
            key,
            raw,
            old,
            new,
            loosening,
            blocks,
        } => {
            // 建立核准後 uran 可能升級、縮小了可提出的範圍：再檢查一次
            if let Err(e) = check_key(key) {
                return refuse_approved(store, ap, &e.0);
            }
            if let Err(e) = follows(&cfg, key) {
                return refuse_approved(store, ap, &e.0);
            }
            if current(&cfg, key) != *old {
                return refuse_approved(store, ap, &changed(key));
            }
            let next = match settings::apply_web(&cfg, key, raw.as_deref()) {
                Ok(n) => n,
                Err(e) => return refuse_approved(store, ap, &e.0),
            };
            let loose = settings::loosening(&cfg, &next);
            if current(&next, key) != *new || loose != *loosening || stops_gitlab(&ctx.home, &cfg, &next) != *blocks {
                return refuse_approved(store, ap, &changed("a related setting"));
            }
            // 同 `uran config set engine`：舊引擎上還有容器時不換
            if let Err(e) = services::check_engine_change(&super::web::fresh(ctx, cfg.clone()), next.engine) {
                return refuse_approved(store, ap, &e.0);
            }
            let event = json!({"key": key, "op": "set", "old": old, "new": new, "approval": ap.id, "loosening": loose});
            (next, event)
        }
        Detail::Domain { env, domain, list } => {
            let now = crate::agents::environment(&cfg.environments, env).map(|e| domain_list(e.domains_mode));
            if now.is_some_and(|n| n != list) {
                return refuse_approved(store, ap, &changed(&format!("domains_mode of {env}")));
            }
            let mut next = cfg.clone();
            let checked = match super::policy::parse_domain(domain) {
                Ok((d, false)) if d == *domain && uran_web_proto::exact_host(&d).is_none() => {
                    add_domain(&mut next, env, domain)
                }
                _ => Err(Error::new("invalid domain")),
            };
            if let Err(e) = checked {
                return refuse_approved(store, ap, &e.0);
            }
            let event = json!({"key": "network", "op": "allow", "value": domain, "environment": env, "list": list, "approval": ap.id, "loosening": true});
            (next, event)
        }
    };
    if let Err(e) = next.check() {
        return refuse_approved(store, ap, &e.0);
    }
    // 稽核寫不進去就不變更；存檔後立即消耗核准 (之後的步驟失敗也不重複套用)
    audit_required(ctx, event)?;
    next.save(&ctx.home)?;
    store.use_approval(ap.id)?;
    let fresh = super::web::fresh(ctx, next);
    let written =
        crate::assets::write_build_dir(&ctx.home.build_dir(), &fresh.cfg, super::learn::portia_until(&ctx.home));
    let (mut msg, applied) = match &detail {
        Detail::Setting { key, new, .. } => (
            format!(
                "{key} is now {}: {}",
                approval_text::setting_value(new),
                settings::set_effect(key)
            ),
            written,
        ),
        Detail::Domain { env, domain, .. } => (
            format!("allowed {domain} in {env}"),
            written.and_then(|_| match fresh.engine() {
                Ok(_) => services::apply(&fresh, Service::Egress).map(|_| ()),
                Err(_) => Ok(()),
            }),
        ),
    };
    if let Err(e) = applied {
        msg.push_str(&format!(
            " (saved, but not applied: {}; run `uran start`)",
            sanitize::terminal_safe(&e.0)
        ));
    }
    Ok(Some(msg))
}

/// `uran_info`：唯讀的現況。只有自己的 Environment；含秘密的值不列
pub fn info(store: &Store, env: &Env, agent: &str, session: &str, source: Option<&str>) -> Result<Value> {
    let cfg = env.strict_config()?;
    let from = caller(store, env, &cfg, agent, session, source)?;
    let e = crate::agents::environment(&cfg.environments, &from.environment)
        .cloned()
        .unwrap_or_default();
    let packages: serde_json::Map<String, Value> = uran_web_proto::Ecosystem::ALL
        .into_iter()
        .map(|eco| {
            let list = crate::assets::environment_packages(&cfg, &e, eco);
            (eco.name().to_string(), json!(list))
        })
        .collect();
    let running = env.services.as_ref().and_then(|f| f());
    let services: Vec<Value> = env
        .home
        .as_ref()
        .map(|h| super::services_for(h, &cfg))
        .unwrap_or_default()
        .iter()
        .map(|s| {
            let state = match &running {
                Some(r) if r.iter().any(|n| n == s.name()) => "running",
                Some(_) => "stopped",
                None => "unknown",
            };
            json!({"name": s.name(), "state": state})
        })
        .collect();
    let entry = cfg.agents.get(agent).cloned().unwrap_or_default();
    let mut out = json!({
        "uran": env!("CARGO_PKG_VERSION"),
        "restart_needed": env.home.as_ref().is_some_and(|h| super::daemon::start_needed(h, &cfg)),
        "services": services,
        "agent": {"name": agent, "model": entry.model, "permission_mode": entry.permission_mode, "modes": entry.modes},
        "environment": {
            "name": from.environment,
            "domains_mode": e.domains_mode.name(),
            "domains": crate::assets::environment_domains(&cfg, &e),
            "packages_mode": e.packages_mode.name(),
            "package_requests": e.package_requests,
            "packages": packages,
            "forwards": e.forwards,
            "secrets": e.secrets.iter()
                .map(|(name, about)| paused(e.secrets_paused.contains(name), json!({"name": name, "about": about})))
                .collect::<Vec<_>>(),
            "secret_files": e.secret_files.iter()
                .map(|(name, f)| {
                    let path = format!("{}/{name}", super::env_secret_files::MOUNT);
                    paused(f.paused, json!({"path": path, "about": f.about}))
                })
                .collect::<Vec<_>>(),
            // 只列這個 Agent 可以用的
            "mcp_servers": entry.mcp,
        },
        "gitlab": cfg.gitlab.enabled,
        "github": cfg.github.enabled,
        "flows": cfg.flows.enabled,
        "schedules": cfg.schedules.enabled,
    });
    if from.untrusted {
        out["note"] =
            json!("this session handled an untrusted task: settings are not listed and propose_setting is refused");
    } else {
        out["settings"] = changed_settings(&cfg, &env.secrets()?);
        out["note"] = json!(
            "settings lists only the settings you may propose that differ from the default (defaults are in the uran skill's docs). restart_needed: the user must run `uran start` to apply saved settings."
        );
    }
    Ok(out)
}

/// 可以提出變更、與預設值不同的設定；含秘密的值不列
fn changed_settings(cfg: &Config, secrets: &[String]) -> Value {
    let default = Config::default();
    settings::keys()
        .filter(|k| check_key(k).is_ok())
        .filter_map(|k| {
            let v = current(cfg, k);
            (v != current(&default, k) && !sanitize::leaks_secret(&v.to_string(), secrets)).then(|| (k.to_string(), v))
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::{AgentEntry, DEFAULT_ENV, EnvironmentConfig};
    use crate::commands::agent::LiveSession;
    use crate::home::Home;

    const SESSION: &str = "0123456789abcdef";

    struct World {
        _tmp: tempfile::TempDir,
        home: Home,
        store: Store,
        ip: String,
    }

    fn live(environment: &str, task: Option<i64>) -> LiveSession {
        LiveSession {
            pid: 1,
            id: SESSION.into(),
            agent: "dev".into(),
            environment: environment.into(),
            kind: "agent",
            task,
        }
    }

    impl World {
        fn new(edit: impl FnOnce(&mut Config)) -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let home = Home::open_at(&tmp.path().join("u")).unwrap();
            let mut cfg = Config::default();
            cfg.agents.insert("dev".into(), AgentEntry::default());
            edit(&mut cfg);
            cfg.save(&home).unwrap();
            let store = Store::open(&home).unwrap();
            let ip = crate::agents::ip_of(&cfg.environments, DEFAULT_ENV).unwrap();
            Self {
                _tmp: tmp,
                home,
                store,
                ip,
            }
        }

        fn cfg(&self) -> Config {
            Config::load(&self.home).unwrap()
        }

        fn ctx(&self) -> Context {
            Context::for_test(self.home.clone(), self.cfg())
        }

        fn env(&self) -> Env {
            Env {
                home: Some(self.home.clone()),
                sessions_override: Some(vec![live(DEFAULT_ENV, None)]),
                ..Default::default()
            }
        }

        fn propose_as(&self, env: &Env, session: &str, source: Option<&str>, args: Value) -> Result<Value> {
            let a = serde_json::from_value(args).map_err(|e| Error::new(e.to_string()))?;
            propose(&self.store, env, "dev", session, source, a)
        }

        fn propose(&self, key: &str, value: Value) -> Result<Value> {
            let args = json!({"key": key, "value": value, "reason": "why"});
            self.propose_as(&self.env(), SESSION, Some(&self.ip), args)
        }

        /// 建立核准並回傳它
        fn pending(&self, key: &str, value: Value) -> Approval {
            let r = self.propose(key, value).unwrap();
            let id = r["pending_approval"].as_i64().unwrap_or_else(|| panic!("{r}"));
            self.store.approval(id).unwrap().unwrap()
        }

        fn approve(&self, id: i64) -> Result<Option<String>> {
            self.store.decide(id, true).unwrap();
            crate::commands::envs::apply_approval(&self.ctx(), &self.store, id)
        }

        fn status(&self, id: i64) -> String {
            self.store.approval(id).unwrap().unwrap().status
        }
    }

    /// 核准後由 uran 寫入並寫稽核；摘要的值與放寬由 core 產生；核准前設定不變、只套用一次
    #[test]
    fn approved_settings_are_written_once() {
        let w = World::new(|_| {});
        let before = w.cfg().gitlab.mr.max_changed_files;
        let ap = w.pending("gitlab.mr.max_changed_files", json!(before + 50));
        assert_eq!(
            ap.summary,
            format!(
                "dev asks to change the setting gitlab.mr.max_changed_files from {before} to {}; LOOSENS: widens what the GitLab connector may read or post; reason: why",
                before + 50
            )
        );
        assert_eq!(w.cfg().gitlab.mr.max_changed_files, before);
        assert!(
            crate::commands::envs::after_approval(&w.ctx(), &w.store, ap.id)
                .unwrap()
                .is_none()
        );
        let done = w.approve(ap.id).unwrap().unwrap();
        assert!(done.contains("uran start"), "{done}");
        assert_eq!(w.cfg().gitlab.mr.max_changed_files, before + 50);
        assert_eq!(w.status(ap.id), "used");
        // 再套用一次：不動
        assert!(
            crate::commands::envs::after_approval(&w.ctx(), &w.store, ap.id)
                .unwrap()
                .is_none()
        );
        let log: String = std::fs::read_dir(w.home.root.join(crate::audit::HOST_DIR))
            .unwrap()
            .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap_or_default())
            .collect();
        assert!(
            log.contains("gitlab.mr.max_changed_files") && log.contains("\"loosening\":true"),
            "{log}"
        );
        // 收緊不標示放寬；`null` 恢復預設；已經是這個值時不建立核准
        let ap = w.pending("gitlab.mr.max_changed_files", Value::Null);
        assert!(!ap.summary.contains("LOOSENS"), "{}", ap.summary);
        w.approve(ap.id).unwrap().unwrap();
        assert_eq!(w.cfg().gitlab.mr.max_changed_files, before);
        assert_eq!(
            w.propose("gitlab.mr.max_changed_files", json!(before)).unwrap()["status"],
            "unchanged"
        );
        // 清單：整份取代
        let ap = w.pending("gitlab.groups", json!(["team", "other/sub"]));
        w.approve(ap.id).unwrap().unwrap();
        assert_eq!(w.cfg().gitlab.groups, ["team", "other/sub"]);
    }

    /// 繞過：監督用、要終端機確認、唯讀、權限規則、其他 Agent 與 Environment、不存在的鍵與大小寫、空白、編碼的變形
    #[test]
    fn supervised_and_foreign_keys_are_refused() {
        let w = World::new(|_| {});
        let refused = [
            "agent.telemetry",
            "agent.audit_source",
            "agent.decoys",
            "agent.decoy_locations",
            "workspace",
            "gitlab.url",
            "agent.apt_packages",
            "web.enabled",
            "web.port",
            "web.dev_port",
            "web.hostname",
            "web.user",
            "permissions.redefine",
            "permissions.package_source",
            "permissions.rules",
            "permissions",
            "agents.dev.permission_mode",
            "agents.other.model",
            "environments.default.domains",
            "network_paused",
            "package.npm",
            "ssh.key",
            "Agent.decoys",
            "agent.decoys ",
            " agent.decoys",
            "agent..decoys",
            "agent%2Edecoys",
            "agent.decoys\u{200b}",
            "gitlab",
            "gitlab.since",
            "../settings",
            "",
        ];
        for key in refused {
            for value in [json!(true), json!(false), json!("x"), Value::Null] {
                assert!(w.propose(key, value.clone()).is_err(), "{key:?} {value}");
            }
        }
        assert!(w.store.approvals(false).unwrap().is_empty());
        // 可以提出的恰好是 WebUI 直接改的鍵扣掉監督用的、權限規則與 `web.dev_port`：新增的鍵要在這裡表態
        let open = settings::keys().filter(|k| check_key(k).is_ok()).count();
        let direct = settings::keys()
            .filter(|k| settings::level(k) == Some(Level::Direct))
            .count();
        assert_eq!(open, direct - OVERSIGHT.len() - 3);
    }

    /// 繞過：清單項目夾帶 `,` 或空白、控制與看不見的字元、型別混淆、太長看不完的值、省略 value、多餘的參數
    #[test]
    fn values_must_be_reviewable_and_unambiguous() {
        let w = World::new(|_| {});
        for (key, value) in [
            ("gitlab.groups", json!(["a,evil"])),
            ("gitlab.groups", json!(["a evil"])),
            ("gitlab.groups", json!([""])),
            ("gitlab.groups", json!([["a"]])),
            ("gitlab.groups", json!({"a": 1})),
            ("gitlab.comment_prefix", json!("a\u{202e}b")),
            ("gitlab.comment_prefix", json!("a\u{200b}b")),
            ("gitlab.comment_prefix", json!("a\nb")),
            ("gitlab.comment_prefix", json!("/approve")),
            ("gitlab.comment_prefix", json!("x".repeat(MAX_VALUE))),
            ("gitlab.mr.max_changed_files", json!(-1)),
            ("gitlab.mr.max_changed_files", json!(1.5)),
            ("gitlab.enabled", json!("yes")),
        ] {
            assert!(w.propose(key, value.clone()).is_err(), "{key} {value}");
        }
        for args in [
            json!({"key": "gitlab.enabled", "reason": "x"}),
            json!({"key": "gitlab.enabled", "value": true}),
            json!({"key": "gitlab.enabled", "value": true, "reason": " "}),
            json!({"key": "gitlab.enabled", "value": true, "reason": "x", "agent": "other"}),
            json!({"key": "gitlab.enabled", "value": true, "reason": "字".repeat(MAX_REASON + 1)}),
        ] {
            assert!(
                w.propose_as(&w.env(), SESSION, Some(&w.ip), args.clone()).is_err(),
                "{args}"
            );
        }
        assert!(w.store.approvals(false).unwrap().is_empty());
        // 目前值很長時也拒絕 (使用者看不到會丟掉什麼)
        let w = World::new(|c| c.gitlab.groups = (0..100).map(|i| format!("group-{i}")).collect());
        let e = w.propose("gitlab.groups", json!(["a"])).unwrap_err().0;
        assert!(e.contains("too long"), "{e}");
    }

    /// 等待期間這個設定、一起影響放寬的設定改了，或核准的內容被改寫：不套用並改為 denied
    #[test]
    fn stale_or_tampered_approvals_are_not_applied() {
        let w = World::new(|_| {});
        let edit = |f: &dyn Fn(&mut Config)| {
            let mut c = w.cfg();
            f(&mut c);
            c.save(&w.home).unwrap();
        };
        let ap = w.pending("gitlab.mr.max_changed_files", json!(77));
        edit(&|c| c.gitlab.mr.max_changed_files = 60);
        let e = w.approve(ap.id).unwrap_err().0;
        assert!(
            e.contains("changed after the request") && e.contains("now denied"),
            "{e}"
        );
        assert_eq!(w.status(ap.id), "denied");
        assert_eq!(w.cfg().gitlab.mr.max_changed_files, 60);
        // 其他設定改了：不影響
        let ap = w.pending("gitlab.mr.max_changed_files", json!(77));
        edit(&|c| c.gitlab.comment_suffix = "x".into());
        w.approve(ap.id).unwrap().unwrap();
        let after = w.cfg().gitlab;
        assert_eq!((after.mr.max_changed_files, after.comment_suffix.as_str()), (77, "x"));
        // 資料庫裡的內容：監督用的鍵、沒有標示的放寬、認不得的格式、含萬用字元或 port 的網域
        for detail in [
            json!({"kind": "setting", "key": "agent.decoys", "raw": "false", "old": true, "new": false, "loosening": true}),
            json!({"kind": "setting", "key": "gitlab.mr.max_changed_files", "raw": "900", "old": 77, "new": 900, "loosening": false}),
            json!({"kind": "setting", "key": "gitlab.mr.max_changed_files", "raw": "900", "old": 77, "new": 78, "loosening": true}),
            json!({"kind": "setting", "key": "gitlab.mr.max_changed_files"}),
            json!({"kind": "domain", "env": "default", "domain": ".example.com", "list": "global"}),
            json!({"kind": "domain", "env": "default", "domain": "example.com:22", "list": "global"}),
            json!({"kind": "domain", "env": "default", "domain": "10.0.0.5", "list": "global"}),
            json!({"kind": "domain", "env": "default", "domain": "EXAMPLE.com", "list": "global"}),
            json!({"kind": "domain", "env": "gone", "domain": "example.com", "list": "global"}),
            json!("x"),
        ] {
            let before = w.cfg();
            let id = w
                .store
                .request_approval(0, "dev", SETTING_ACTION, &detail.to_string(), "s", &detail.to_string())
                .unwrap();
            assert!(w.approve(id).is_err(), "{detail}");
            assert_eq!(w.status(id), "denied", "{detail}");
            assert_eq!(w.cfg(), before, "{detail}");
        }
    }

    /// 一律由使用者決定：不能設定權限模式 (notify、silent)，主對話什麼都能代核准時也不能代核准
    #[test]
    fn only_the_user_can_approve() {
        let w = World::new(|_| {});
        for mode in ["notify", "silent", "allow", "ask"] {
            let mut cfg = w.cfg();
            cfg.permissions.actions.insert(SETTING_ACTION.into(), mode.into());
            assert!(cfg.check().is_err(), "{mode}: not a configurable action");
        }
        let ap = w.pending("gitlab.mr.max_changed_files", json!(5));
        assert_eq!((ap.status.as_str(), ap.decided_by.as_deref()), ("pending", None));
        let mut all: Vec<String> = permits::APPROVABLE.iter().map(|s| s.to_string()).collect();
        all.push(SETTING_ACTION.into());
        assert!(!permits::parent_may_approve(&all, &ap));
        assert!(!permits::ACTIONS.contains(&SETTING_ACTION));
        assert!(!permits::APPROVABLE.contains(&SETTING_ACTION));
    }

    /// 不受信任的內容：對話曾處理過、任務回合或接手中的任務不受信任時拒絕，uran_info 不列設定。
    /// 對不到 session、來自別的 Environment 或沒有來源時兩個 tool 都拒絕
    #[test]
    fn untrusted_and_unknown_callers_are_refused() {
        let w = World::new(|c| {
            c.gitlab.groups = vec!["team".into()];
            c.environments.insert(
                "other".into(),
                EnvironmentConfig {
                    slot: 1,
                    ..Default::default()
                },
            );
        });
        let other = crate::agents::ip_of(&w.cfg().environments, "other").unwrap();
        let args = || json!({"key": "gitlab.mr.max_changed_files", "value": 5, "reason": "x"});
        let get = |env: &Env, session: &str, source: Option<&str>| info(&w.store, env, "dev", session, source);
        for (session, source) in [
            (SESSION, None),
            (SESSION, Some(other.as_str())),
            (SESSION, Some("10.0.0.1")),
            ("", Some(w.ip.as_str())),
            ("fedcba9876543210", Some(w.ip.as_str())),
        ] {
            assert!(
                w.propose_as(&w.env(), session, source, args()).is_err(),
                "{session} {source:?}"
            );
            assert!(get(&w.env(), session, source).is_err(), "{session} {source:?}");
        }
        assert!(get(&w.env(), SESSION, Some(&w.ip)).unwrap()["settings"].is_object());

        let task = w.store.add("t", "", "user").unwrap();
        w.store
            .conn_for_tests()
            .execute("UPDATE tasks SET untrusted = 1 WHERE id = ?1", [task])
            .unwrap();
        let refused = |env: &Env, session: &str, what: &str| {
            let e = w.propose_as(env, session, Some(&w.ip), args()).unwrap_err().0;
            assert!(e.contains("untrusted"), "{what}: {e}");
            let i = get(env, session, Some(&w.ip)).unwrap();
            assert!(
                i.get("settings").is_none() && !i.to_string().contains("team"),
                "{what}: {i}"
            );
        };
        // 任務回合的任務 (已不在接手中也算)
        let auto = Env {
            sessions_override: Some(vec![live(DEFAULT_ENV, Some(task))]),
            ..w.env()
        };
        refused(&auto, SESSION, "task turn");
        w.store.claim(task, "dev").unwrap();
        refused(&w.env(), SESSION, "claimed task");
        // 剛停止的對話回合 (session 紀錄還在)：拒絕，不當成一般 session
        let mut stopped = live(DEFAULT_ENV, None);
        stopped.kind = "chat";
        let stopped = Env {
            sessions_override: Some(vec![stopped]),
            ..w.env()
        };
        assert!(w.propose_as(&stopped, SESSION, Some(&w.ip), args()).is_err());
        assert!(get(&stopped, SESSION, Some(&w.ip)).is_err());
        // 已完成的仍算 (這個 session 接手過)
        w.store
            .conn_for_tests()
            .execute(
                "UPDATE tasks SET status = 'queued', claimed_by = NULL WHERE id = ?1",
                [task],
            )
            .unwrap();
        w.store.claim_in(task, "dev", None, SESSION, None).unwrap();
        w.store
            .conn_for_tests()
            .execute(
                "UPDATE tasks SET status = 'done', claimed_by = NULL WHERE id = ?1",
                [task],
            )
            .unwrap();
        refused(&w.env(), SESSION, "finished task");
        // WebUI 的對話
        let chat = |t: Option<i64>| {
            let id = crate::commands::chat::new_uuid().unwrap();
            w.store.chat_create(&id, "dev", DEFAULT_ENV, "web", t, "x").unwrap();
            id
        };
        crate::commands::chat::fake_turn_for_test("dev", "aaaaaaaaaaaaaaaa", &chat(Some(task)), DEFAULT_ENV);
        refused(&w.env(), "aaaaaaaaaaaaaaaa", "chat");
        assert!(w.store.approvals(false).unwrap().is_empty());
        // 受信任的對話：同一個 agent 另外接手的不受信任任務不影響它
        let clean = chat(None);
        crate::commands::chat::fake_turn_for_test("dev", "bbbbbbbbbbbbbbbb", &clean, DEFAULT_ENV);
        assert!(w.propose_as(&w.env(), "bbbbbbbbbbbbbbbb", Some(&w.ip), args()).unwrap()["pending_approval"].is_i64());
        // 它在回合中自己以 claim_task 接手：之後的回合 (session 不同) 也拒絕
        w.store
            .conn_for_tests()
            .execute(
                "UPDATE tasks SET status = 'queued', claimed_by = NULL WHERE id = ?1",
                [task],
            )
            .unwrap();
        w.store
            .claim_in(task, "dev", None, "bbbbbbbbbbbbbbbb", Some(&clean))
            .unwrap();
        crate::commands::chat::fake_turn_for_test("dev", "cccccccccccccccc", &clean, DEFAULT_ENV);
        for s in ["bbbbbbbbbbbbbbbb", "cccccccccccccccc"] {
            refused(&w.env(), s, "claimed in the chat");
        }
    }

    /// 變更後會停止處理 GitLab 任務 (Claude 訂閱、多人可觸發)：摘要警告；等待期間結果變了就不套用
    #[test]
    fn stopping_gitlab_tasks_is_shown_before_approval() {
        let w = World::new(|c| c.gitlab.trigger_users = vec!["alice".into()]);
        let ap = w.pending("gitlab.trigger_users", json!(["alice", "bob"]));
        assert!(ap.summary.contains(approval_text::STOPS_GITLAB), "{}", ap.summary);
        crate::secrets::set(&w.home, "anthropic-api-key", "sk-ant-x").unwrap();
        assert!(w.approve(ap.id).is_err());
        assert_eq!(w.cfg().gitlab.trigger_users, ["alice"]);
        // 以 API key 執行時不受限
        let ap = w.pending("gitlab.trigger_users", json!(["alice", "bob"]));
        assert!(!ap.summary.contains("WARNING"), "{}", ap.summary);
        w.approve(ap.id).unwrap().unwrap();
        assert_eq!(w.cfg().gitlab.trigger_users, ["alice", "bob"]);
    }

    /// 使用者暫停的網域：每種 domains_mode、原樣或被暫停的萬用項目涵蓋的都不能提出；核准前才暫停的不套用
    #[test]
    fn paused_domains_cannot_be_proposed() {
        for mode in [Inherit::Inherit, Inherit::Append, Inherit::Ignore] {
            let w = World::new(|c| {
                c.network = Some(vec!["github.com".into(), ".example.com".into()]);
                c.network_paused = vec!["github.com".into(), ".example.com".into()];
                c.environments.entry(DEFAULT_ENV.into()).or_default().domains_mode = mode;
            });
            for d in ["github.com", "GitHub.com", "example.com", "docs.example.com"] {
                let e = w.propose(DOMAIN_KEY, json!(d)).unwrap_err().0;
                assert!(e.contains("paused"), "{d}: {e}");
            }
            let ap = w.pending(DOMAIN_KEY, json!("docs.example.net"));
            let mut c = w.cfg();
            c.network_paused.push(".example.net".into());
            c.network.as_mut().unwrap().push(".example.net".into());
            c.save(&w.home).unwrap();
            assert!(w.approve(ap.id).is_err());
            assert_eq!(w.status(ap.id), "denied");
        }
    }

    /// 網域：一次一個；萬用字元、port、IP、本機與誘餌主機拒絕；範圍依 domains_mode，等待期間改了就不套用
    #[test]
    fn domains_are_added_to_the_right_list() {
        let w = World::new(|_| {});
        for bad in [
            json!(".example.com"),
            json!("*.example.com"),
            json!("example.com:22"),
            json!("10.0.0.5"),
            json!("10.0.0.5:8080"),
            json!("example.com:443"),
            json!("1.2.3.4"),
            json!("host.docker.internal"),
            json!("registry.internal"),
            json!("example.com,evil.com"),
            json!("example.com evil.com"),
            json!("https://example.com/"),
            json!("example.com%2eevil.com"),
            json!("10.0.0.1.nip.io"),
            json!(["example.com"]),
            json!(""),
            Value::Null,
        ] {
            assert!(w.propose(DOMAIN_KEY, bad.clone()).is_err(), "{bad}");
        }
        assert!(w.store.approvals(false).unwrap().is_empty());
        let ap = w.pending(DOMAIN_KEY, json!("Docs.Example.com"));
        assert!(
            ap.summary.contains("docs.example.com in the GLOBAL list") && ap.summary.contains("LOOSENS"),
            "{}",
            ap.summary
        );
        assert_eq!(environment_of(&ap).as_deref(), Some(DEFAULT_ENV));
        // 等待期間改成只用自己的清單：不套用
        let set_mode = |m: Inherit| {
            let mut c = w.cfg();
            c.environments.entry(DEFAULT_ENV.into()).or_default().domains_mode = m;
            c.save(&w.home).unwrap();
        };
        set_mode(Inherit::Append);
        assert!(w.approve(ap.id).is_err());
        assert_eq!(w.status(ap.id), "denied");
        // 自己的清單
        let ap = w.pending(DOMAIN_KEY, json!("docs.example.com"));
        assert!(ap.summary.contains("in the default environment"), "{}", ap.summary);
        w.approve(ap.id).unwrap().unwrap();
        assert_eq!(w.cfg().environments[DEFAULT_ENV].domains, ["docs.example.com"]);
        assert_eq!(w.cfg().network, None);
        assert_eq!(
            w.propose(DOMAIN_KEY, json!("docs.example.com")).unwrap()["status"],
            "allowed"
        );
        // 全域清單：保留預設的網域
        set_mode(Inherit::Inherit);
        let ap = w.pending(DOMAIN_KEY, json!("docs.example.com"));
        w.approve(ap.id).unwrap().unwrap();
        let list = w.cfg().network.unwrap();
        assert!(list.iter().any(|d| d == "docs.example.com") && list.iter().any(|d| d == "api.anthropic.com"));
        // 使用者暫停的網域：不能由 agent 重新打開
        let mut c = w.cfg();
        c.network_paused = vec!["docs.example.com".into()];
        c.save(&w.home).unwrap();
        assert!(
            w.propose(DOMAIN_KEY, json!("docs.example.com"))
                .unwrap_err()
                .0
                .contains("paused")
        );
    }

    /// uran_info：只有自己的 Environment；不列監督用的設定、其他 Environment 的內容與含秘密的值；引擎查不到時為 unknown
    #[test]
    fn info_lists_only_what_the_agent_may_see() {
        let w = World::new(|c| {
            c.agent.decoys = false;
            c.agent.memory = "6g".into();
            c.gitlab.comment_suffix = "sup3r-s3cret-value".into();
            let own = c.environments.entry(DEFAULT_ENV.into()).or_default();
            own.secrets.insert("SENTRY_TOKEN".into(), "read-only".into());
            let file = |about: &str| uran_web_proto::env_secret_files::SecretFile {
                about: about.into(),
                ..Default::default()
            };
            own.secret_files.insert("app.env".into(), file("for the API"));
            // 暫停的標出來：agent 拿不到時知道原因
            own.secrets.insert("OLD_TOKEN".into(), String::new());
            own.secrets_paused.insert("OLD_TOKEN".into());
            own.secret_files.insert("old.env".into(), file(""));
            own.secret_files.get_mut("old.env").unwrap().paused = true;
            for name in ["sentry", "hidden-one"] {
                let server = uran_web_proto::mcp_servers::McpServer {
                    url: "https://mcp.example.com/".into(),
                    secret: None,
                };
                own.mcp.insert(name.into(), server);
            }
            c.agents.entry("dev".into()).or_default().mcp = vec!["sentry".into()];
            c.environments.insert(
                "hidden-env".into(),
                EnvironmentConfig {
                    slot: 1,
                    domains: vec!["hidden.example.com".into()],
                    secret_files: [("hidden.env".to_string(), file("hidden"))].into(),
                    secrets: [("HIDDEN_TOKEN".to_string(), "hidden".to_string())].into(),
                    ..Default::default()
                },
            );
        });
        let mut env = w.env();
        env.secrets = vec!["sup3r-s3cret-value".into()];
        let get = |env: &Env| info(&w.store, env, "dev", SESSION, Some(&w.ip)).unwrap();
        let i = get(&env);
        assert_eq!(i["uran"], env!("CARGO_PKG_VERSION"));
        assert_eq!(i["environment"]["name"], DEFAULT_ENV);
        assert_eq!(
            i["environment"]["secrets"],
            json!([{"name": "OLD_TOKEN", "about": "", "paused": true}, {"name": "SENTRY_TOKEN", "about": "read-only"}])
        );
        assert_eq!(
            i["environment"]["secret_files"],
            json!([{"path": "/secrets/app.env", "about": "for the API"}, {"path": "/secrets/old.env", "about": "", "paused": true}])
        );
        assert_eq!(i["environment"]["mcp_servers"], json!(["sentry"]));
        assert_eq!(i["settings"], json!({"agent.memory": "6g"}));
        assert_eq!(i["services"][0]["state"], "unknown");
        let text = i.to_string();
        for hidden in ["decoy", "hidden", "HIDDEN", "sup3r"] {
            assert!(!text.contains(hidden), "{hidden}: {text}");
        }
        env.services = Some(std::sync::Arc::new(|| Some(vec!["egress".into()])));
        let i = get(&env);
        let state = |n: &str| {
            let l = i["services"].as_array().unwrap();
            l.iter().find(|s| s["name"] == n).unwrap()["state"].clone()
        };
        assert_eq!((state("egress"), state("portia")), (json!("running"), json!("stopped")));
        // 秘密讀不到時比對清單不完整：不回設定
        env.secrets_error = Some("cannot read a secret".into());
        assert!(info(&w.store, &env, "dev", SESSION, Some(&w.ip)).is_err());
    }

    /// 加網域待核准時不能改名或刪除它的 Environment (核准後會作用在之後同名的另一個)
    #[test]
    fn pending_domains_block_environment_changes() {
        let w = World::new(|_| {});
        w.pending(DOMAIN_KEY, json!("docs.example.com"));
        let check = |env: &str| crate::commands::envs::check_environment_changeable(&w.ctx(), &w.store, env);
        assert!(check(DEFAULT_ENV).unwrap_err().0.contains("pending setting request"));
        assert!(!check("defaul").is_err_and(|e| e.0.contains("pending")));
    }
}

//! WebUI 的 Agent、Environment、Auto、mirror、使用者層級的 Claude 設定與轉送 (titania 的 op)。
//!
//! 寫入類都先寫稽核 (`via: web`，寫不進去就拒絕)，設定以 [`write_lock`] 重讀、檢查後存檔。
//! Agent 的 CLAUDE.md 在 workspace (agent 可寫)：讀寫都在 Environment 的容器內進行 (`exec`)，
//! agent 換成 symlink 也只會落在容器看得到的範圍，碰不到主機的資料目錄。

use std::io::Write;
use std::net::TcpListener;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use uran_web_proto::Username;
use uran_web_proto::agents::{
    AgentAutoStart, AgentAutoStop, AgentDetail, AgentFile, AgentFileKind, AgentSave, AutoAgentView, AutoOrder,
    AutoRunView, AutoStatusView, AutoToggle, AutoWaiting, ClaudeItem, ClaudeSaved, ClaudeSet, ClaudeUserFile,
    ClaudeView, DbForwardStart, EnvironmentSave, EnvironmentView, ForwardStart, ForwardStop, ForwardView,
    ListeningPort, MAX_RUN_SLOT, MirrorView, Rename, RuleView, RunUsage, TaskMr, TaskOrigin, TaskTransfer,
};
use uran_web_proto::wire::AgentView;

use super::web::{Masker, OpResult, audit_first, fresh, host_lines, id_i64, internal, load_cfg, to_value, write_lock};
use super::{Context, agent, auto, envs, services};
use crate::agents::{self, EnvironmentConfig, Inherit};
use crate::config::{Config, ProjectRef};
use crate::error::Error;
use crate::tasks::{Status, Store};
use crate::{process, time};

fn safe(e: Error) -> String {
    crate::sanitize::terminal_safe(&e.0)
}

/// 設定存檔 (已持有 [`write_lock`])、重寫 `build/`，重建執行中的 egress 與 portia (Environment 的白名單)
fn save_config(ctx: &Context, cfg: Config, rebuild: bool) -> std::result::Result<Context, String> {
    cfg.check().map_err(safe)?;
    cfg.save(&ctx.home).map_err(internal)?;
    crate::assets::write_build_dir(&ctx.home.build_dir(), &cfg, super::learn::portia_until(&ctx.home))
        .map_err(internal)?;
    let fresh = fresh(ctx, cfg);
    if rebuild && fresh.engine.get().is_some() {
        envs::apply(&fresh).map_err(|e| {
            dlog!("apply environments: {}", safe(e));
            "saved, but restarting egress or portia failed; run `uran start` (details in `uran logs daemon`)"
                .to_string()
        })?;
    }
    Ok(fresh)
}

// ---------------------------------------------------------------- Agent

/// Agent 的狀態：設定的 Agent，加上已從設定移除、但還有 session 或 claim 中任務的名稱 (`configured: false`)
pub(super) fn agents_list(ctx: &Context, store: &Store, mask: &Masker) -> OpResult {
    store.expire().map_err(internal)?;
    let cfg = load_cfg(ctx)?;
    let sessions = agent::live_session_list(&ctx.path(crate::home::STATE));
    let open = store.list(false).map_err(internal)?;
    let pending = store.approvals(false).map_err(internal)?;
    let names = agent_names(
        cfg.agents.keys().cloned(),
        sessions.iter().map(|s| s.agent.clone()),
        open.iter()
            .filter(|t| t.status == Status::Claimed)
            .filter_map(|t| t.claimed_by.clone())
            .chain(pending.iter().map(|a| a.agent.clone())),
    );
    let on = auto::active(&ctx.home);
    let views: Vec<AgentView> = names
        .iter()
        .take(super::web::LIST_MAX)
        .map(|name| {
            let task = open
                .iter()
                .find(|t| t.claimed_by.as_deref() == Some(name.as_str()) && t.status == Status::Claimed);
            let mine = sessions.iter().filter(|s| &s.agent == name).count();
            let until = on.get(name).map(|u| *u as i64 * 1000);
            // claim 中的任務但沒有執行中的 session：程序已結束 (關閉)，標出卡住的任務
            let (state, stuck) = if pending.iter().any(|a| a.agent == *name) {
                ("waiting", None)
            } else if task.is_some() && mine > 0 {
                ("working", None)
            } else if mine > 0 {
                ("session", None)
            } else if until.is_some() && task.is_none() {
                ("idle", None)
            } else if until.is_some() {
                // Auto 開啟中、任務已 claim 但 session 還沒起來 (或剛結束)：視為處理中
                ("working", None)
            } else {
                ("off", task.map(|t| t.id as u64))
            };
            AgentView {
                name: mask.field(name),
                state: state.to_string(),
                task_id: task.map(|t| t.id as u64),
                task_title: task.map(|t| mask.field(&t.title)),
                environment: cfg
                    .agents
                    .get(name)
                    .map_or(agents::DEFAULT_ENV.to_string(), |a| a.environment.clone()),
                auto_until_ms: until,
                sessions: mine as u32,
                stuck_task: stuck,
                configured: cfg.agents.contains_key(name),
                supervises: cfg
                    .agents
                    .get(name)
                    .map(|a| a.supervises.iter().map(|n| mask.field(n)).collect())
                    .unwrap_or_default(),
            }
        })
        .collect();
    to_value(views)
}

/// 列表的名稱：設定的 Agent 加上還在使用中 (session、claim 中的任務、待核准) 的名稱；排序、不重複。
/// 只在任務歷史出現過的名稱 (例如已移除的 Agent) 不列出。
fn agent_names(
    configured: impl Iterator<Item = String>,
    sessions: impl Iterator<Item = String>,
    busy: impl Iterator<Item = String>,
) -> Vec<String> {
    let mut names: Vec<String> = configured.chain(sessions).chain(busy).collect();
    names.sort();
    names.dedup();
    names
}

fn rule_view(r: &agents::AutoRule) -> RuleView {
    RuleView {
        kinds: r.kinds.clone(),
        projects: r
            .projects
            .iter()
            .map(|p| match p {
                ProjectRef::Id(n) => n.to_string(),
                ProjectRef::Path(s) => s.clone(),
            })
            .collect(),
        groups: r.groups.clone(),
    }
}

pub(super) fn agent_get(ctx: &Context, mask: &Masker, name: &str) -> OpResult {
    let cfg = load_cfg(ctx)?;
    let a = cfg
        .agents
        .get(name)
        .cloned()
        .ok_or_else(|| format!("no agent {name}"))?;
    let settings = crate::claude::read_agent_settings(&ctx.home, name).map_err(safe)?;
    // 只讀，不啟動或重建容器：容器沒在執行 (停止、被誘餌鎖住) 時顯示說明 (存檔時拒絕)；
    // 執行中卻讀不到時回錯誤 (顯示空白的話，存檔會蓋掉原檔)
    let memory = view_agent_memory(ctx, &a.environment, name).map_err(safe)?;
    to_value(AgentDetail {
        name: name.to_string(),
        environment: a.environment.clone(),
        concurrency: a.auto.concurrency,
        task_minutes: a.auto.task_minutes,
        rules: a.auto.rules.iter().map(rule_view).collect(),
        model: a.model.as_deref().map(|m| mask.field(m)),
        permission_mode: a.permission_mode.clone(),
        supervises: a.supervises.iter().map(|n| mask.field(n)).collect(),
        supervisors: supervisors_of(&cfg, name).iter().map(|n| mask.field(n)).collect(),
        memory: mask.editable(&memory),
        settings: mask.editable(&settings),
        auto_until_ms: auto::active(&ctx.home).get(name).map(|u| *u as i64 * 1000),
        usage: usage_view(ctx, mask, name).unwrap_or_default(),
    })
}

/// 監督 `name` 的 Agent (依名稱排序)
pub(super) fn supervisors_of(cfg: &Config, name: &str) -> Vec<String> {
    cfg.agents
        .iter()
        .filter(|(_, a)| a.supervises.iter().any(|s| s == name))
        .map(|(n, _)| n.clone())
        .collect()
}

/// 與 `name` 有關的監督關係 (supervisor, 被監督者)
fn supervision_pairs(cfg: &Config, name: &str) -> std::collections::BTreeSet<(String, String)> {
    let mut pairs: std::collections::BTreeSet<_> = supervisors_of(cfg, name)
        .into_iter()
        .map(|s| (s, name.to_string()))
        .collect();
    if let Some(a) = cfg.agents.get(name) {
        pairs.extend(a.supervises.iter().map(|t| (name.to_string(), t.clone())));
    }
    pairs
}

/// 讓監督 `name` 的 Agent 正好是 `wanted`：列出的 Agent 的 `supervises` 加入 `name`，其他的移除。
/// 列出的 Agent 必須已設定 (不會順便建立)；自己、兩層等由 [`Config::check`] 檢查
fn set_supervisors(
    cfg: &mut Config,
    name: &str,
    wanted: &[uran_web_proto::agents::Name],
) -> std::result::Result<(), String> {
    if let Some(w) = wanted.iter().find(|w| !cfg.agents.contains_key(w.as_str())) {
        return Err(format!("no agent {}", w.as_str()));
    }
    for (n, a) in cfg.agents.iter_mut() {
        let want = wanted.iter().any(|w| w.as_str() == n);
        // 自己的 `supervises` 已照參數設定：不在這裡移除 (列出自己時由 check 拒絕)
        if n == name && !want {
            continue;
        }
        let has = a.supervises.iter().any(|s| s == name);
        if want && !has {
            a.supervises.push(name.to_string());
        } else if !want && has {
            a.supervises.retain(|s| s != name);
        }
    }
    Ok(())
}

/// 近 7 天的用量；hook 警示：近 24 小時有超過 2 分鐘的 Auto 執行，從它開始後卻沒有任何回報
fn usage_view(ctx: &Context, mask: &Masker, name: &str) -> crate::error::Result<uran_web_proto::agents::UsageView> {
    use uran_web_proto::agents::{SkillCount, TokenView, ToolCount, UsageView};
    let store = crate::tasks::Store::open(&ctx.home)?;
    let now = crate::time::now_ms();
    let u = store.usage_summary(name, now - 7 * crate::time::DAY_MS)?;
    let last = u.last_ms.unwrap_or(i64::MIN);
    let hook_warning = store.auto_runs(false, 200)?.iter().any(|r| {
        r.agent == name
            && r.started_ms > now - crate::time::DAY_MS
            && r.ended_ms.unwrap_or(now) - r.started_ms > 120_000
            && last < r.started_ms
    });
    Ok(UsageView {
        tools: u
            .tools
            .into_iter()
            .map(|(n, c, f)| ToolCount {
                name: mask.field(&n),
                count: c.max(0) as u64,
                failures: f.max(0) as u64,
            })
            .collect(),
        skills: u
            .skills
            .into_iter()
            .map(|(n, c)| SkillCount {
                name: mask.field(&n),
                count: c.max(0) as u64,
            })
            .collect(),
        tokens: u
            .tokens
            .into_iter()
            .map(|t| TokenView {
                model: mask.field(&t.model),
                input: t.input,
                output: t.output,
                cache_read: t.cache_read,
                cache_creation: t.cache_creation,
                turns: t.turns,
            })
            .collect(),
        last_ms: u.last_ms,
        hook_warning,
    })
}

pub(super) fn agent_save(ctx: &Context, actor: &Username, a: &AgentSave) -> OpResult {
    let (_g, _lock, mut cfg) = write_lock(ctx)?;
    let name = a.name.as_str().to_string();
    let mut rules = Vec::new();
    for r in &a.rules {
        rules.push(agents::AutoRule {
            kinds: r.kinds.items().to_vec(),
            projects: r
                .projects
                .items()
                .iter()
                .map(|p| match p.parse::<u64>() {
                    Ok(n) => ProjectRef::Id(n),
                    Err(_) => ProjectRef::Path(p.clone()),
                })
                .collect(),
            groups: r.groups.items().to_vec(),
        });
    }
    let from = cfg
        .agents
        .get(&name)
        .map_or(agents::DEFAULT_ENV.to_string(), |x| x.environment.clone());
    // 移到網域或套件較多的 Environment 是放寬 (WebUI 的確認對話框即為 --yes；稽核記 loosening)
    let loosening = envs::moving_loosens(&cfg, &from, a.environment.as_str());
    let snapshot = |cfg: &Config| {
        // 新建時以預設值為 before，與既有 Agent 的格式相同
        let entry = cfg.agents.get(&name).cloned().unwrap_or_default();
        let mut v = serde_json::to_value(entry).unwrap_or_default();
        if let Some(o) = v.as_object_mut() {
            o.insert("supervisors".into(), json!(supervisors_of(cfg, &name)));
        }
        v
    };
    let before = snapshot(&cfg);
    let pairs_before = supervision_pairs(&cfg, &name);
    let entry = cfg.agents.entry(name.clone()).or_default();
    entry.environment = a.environment.as_str().to_string();
    entry.auto.concurrency = u32::from(a.concurrency);
    entry.auto.task_minutes = u32::from(a.task_minutes);
    entry.auto.rules = rules;
    entry.model = a.model.as_ref().map(|m| m.as_str().to_string());
    entry.permission_mode = a.permission_mode.as_ref().map(|m| m.as_str().to_string());
    entry.supervises = a.supervises.items().iter().map(|n| n.as_str().to_string()).collect();
    set_supervisors(&mut cfg, &name, a.supervisors.items())?;
    let after = snapshot(&cfg);
    // 新增監督關係是放寬：supervisor 可以看被監督 Agent 的任務、todo 與 tool 使用，並送建議 (WebUI 先確認)
    // permission mode 改成較寬鬆的 (acceptEdits、auto) 是放寬
    let mode_before = before
        .get("permission_mode")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let loosening = loosening
        || agents::permission_mode_rank(a.permission_mode.as_ref().map(|m| m.as_str()))
            > agents::permission_mode_rank(mode_before.as_deref())
        || supervision_pairs(&cfg, &name)
            .difference(&pairs_before)
            .next()
            .is_some();
    cfg.check().map_err(safe)?;
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": format!("agents.{name}"), "op": "set", "before": before, "value": after, "loosening": loosening}),
    )?;
    save_config(ctx, cfg, false)?;
    crate::claude::ensure_agent_settings(&ctx.home, &name).map_err(safe)?;
    Ok(json!({}))
}

pub(super) fn agent_file(ctx: &Context, mask: &Masker, actor: &Username, a: &AgentFile) -> OpResult {
    let name = a.name.as_str();
    let cfg = load_cfg(ctx)?;
    let entry = cfg.agents.get(name).ok_or_else(|| format!("no agent {name}"))?;
    match a.file {
        AgentFileKind::Settings => {
            crate::claude::check_agent_settings(a.text.as_str()).map_err(safe)?;
            let old = crate::claude::read_agent_settings(&ctx.home, name).map_err(safe)?;
            mask.check_edit(&old, a.text.as_str())?;
            audit_first(
                ctx,
                "settings_changed",
                Some(actor),
                json!({"key": format!("agents.{name}.settings"), "op": "set",
                       "sha256": crate::assets::sha256_hex(a.text.as_str().as_bytes())}),
            )?;
            crate::claude::write_agent_settings(&ctx.home, name, a.text.as_str()).map_err(safe)?;
        }
        AgentFileKind::Memory => {
            if a.text.as_str().starts_with(MEMORY_NOT_LOADED) {
                return Err("CLAUDE.md was not loaded (the environment was not running); reload the page after a session starts".into());
            }
            services::ensure_environment(&fresh(ctx, cfg.clone()), &entry.environment).map_err(safe)?;
            let old = read_agent_memory(ctx, &entry.environment, name).map_err(safe)?;
            mask.check_edit(&old, a.text.as_str())?;
            audit_first(
                ctx,
                "settings_changed",
                Some(actor),
                json!({"key": format!("agents.{name}.memory"), "op": "set",
                       "sha256": crate::assets::sha256_hex(a.text.as_str().as_bytes())}),
            )?;
            write_agent_memory(ctx, &entry.environment, name, a.text.as_str()).map_err(safe)?;
        }
    }
    Ok(json!({}))
}

/// Agent 頁面在容器沒在執行時顯示的說明的開頭 (不是 CLAUDE.md 的內容：以它開頭的內容不存檔)
const MEMORY_NOT_LOADED: &str = "\u{FFFD} uran: CLAUDE.md is not loaded";

/// Agent 頁面的 CLAUDE.md：只讀，不啟動或重建 Environment 的容器 (最多 8 GB)。
/// 被誘餌鎖住、停止或確認不了時回傳說明 ([`MEMORY_NOT_LOADED`] 開頭)，頁面的其他設定照常顯示
fn view_agent_memory(ctx: &Context, env: &str, name: &str) -> crate::error::Result<String> {
    let reason = match super::decoy::locks(&ctx.home) {
        Ok(l) if l.contains_key(env) => Some("is locked by a decoy file (uran decoy ack)"),
        Ok(_) => match services::environment_running(ctx, env) {
            Ok(true) => None,
            Ok(false) => Some("is not running"),
            Err(_) => Some("could not be checked"),
        },
        Err(_) => Some("could not be checked (the decoy locks are unreadable)"),
    };
    match reason {
        Some(r) => Ok(format!(
            "{MEMORY_NOT_LOADED}: the container of environment {env} {r}. \
             It is shown after a session of this agent starts; saving this text is refused."
        )),
        None => read_agent_memory(ctx, env, name),
    }
}

/// Agent 的 CLAUDE.md 在 workspace：在 Environment 的容器內讀寫 (不在主機上跟隨 agent 可改的路徑)。
/// 不啟動容器：寫入前由呼叫端 [`services::ensure_environment`]
fn memory_cmd(ctx: &Context, env: &str, name: &str, script: &str) -> crate::error::Result<std::process::Command> {
    let mut cmd = ctx.engine()?.cli();
    cmd.args([
        "exec",
        "-i",
        &agents::container(env),
        "/usr/bin/env",
        "-i",
        "PATH=/usr/bin:/bin",
        "/bin/sh",
        "-c",
        script,
        "sh",
        &format!("/workspace/{name}"),
    ]);
    Ok(cmd)
}

fn read_agent_memory(ctx: &Context, env: &str, name: &str) -> crate::error::Result<String> {
    let mut cmd = memory_cmd(
        ctx,
        env,
        name,
        "test -f \"$1/CLAUDE.md\" || exit 0; head -c 65537 \"$1/CLAUDE.md\"",
    )?;
    let out = process::output_bytes_within(&mut cmd, Duration::from_secs(15))
        .ok_or_else(|| Error::new("could not read CLAUDE.md"))?;
    if out.len() > crate::claude::MAX_ENV_MEMORY {
        return Err(Error::new("CLAUDE.md is larger than 64 KB"));
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

fn write_agent_memory(ctx: &Context, env: &str, name: &str, text: &str) -> crate::error::Result<()> {
    let mut cmd = memory_cmd(
        ctx,
        env,
        name,
        "mkdir -p \"$1\" && cat > \"$1/.CLAUDE.md.uran\" && mv -f \"$1/.CLAUDE.md.uran\" \"$1/CLAUDE.md\"",
    )?;
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| Error::io("exec", e))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(text.as_bytes()).map_err(|e| Error::io("exec", e))?;
    }
    let st = child.wait().map_err(|e| Error::io("exec", e))?;
    if st.success() {
        Ok(())
    } else {
        Err(Error::new("could not write CLAUDE.md in the agent's folder"))
    }
}

// ---------------------------------------------------------------- Environment

pub(super) fn environments_list(ctx: &Context, mask: &Masker) -> OpResult {
    let cfg = load_cfg(ctx)?;
    let running = ctx.engine.get().and_then(|_| services::running_services(ctx).ok());
    let mut out = Vec::new();
    for name in agents::environment_names(&cfg.environments) {
        let e = agents::environment(&cfg.environments, &name)
            .cloned()
            .unwrap_or_default();
        let memory = crate::claude::read_environment_memory(&ctx.home, &name).unwrap_or_default();
        let packages: usize = uran_web_proto::Ecosystem::ALL
            .into_iter()
            .map(|eco| crate::assets::environment_packages(&cfg, &e, eco).len())
            .sum();
        out.push(EnvironmentView {
            name: name.clone(),
            domains_mode: e.domains_mode.name().into(),
            domains: e.domains.clone(),
            packages_mode: e.packages_mode.name().into(),
            npm: e.npm.clone(),
            nuget: e.nuget.clone(),
            pypi: e.pypi.clone(),
            package_requests: e.package_requests.clone(),
            lifecycle: e.lifecycle.clone(),
            idle_minutes: e.idle_minutes,
            memory: mask.editable(&memory),
            effective_domains: crate::assets::environment_domains(&cfg, &e).len() as u32,
            effective_packages: packages as u32,
            agents: cfg
                .agents
                .iter()
                .filter(|(_, a)| a.environment == name)
                .map(|(n, _)| n.clone())
                .collect(),
            forwards: e.forwards.clone(),
            settings: mask.editable(&crate::env_claude::read_settings(&ctx.home, &name).unwrap_or_default()),
            claude_edit: claude_edit_view(ctx, mask, &name),
            container: match &running {
                Some(r) if r.iter().any(|s| *s == agents::service(&name)) => "running",
                Some(_) => "stopped",
                None => "unknown",
            }
            .into(),
        });
    }
    to_value(out)
}

/// 「讓 Agent 修改 Claude 設定」的狀態；檢視中時附上提案與高風險的變更
fn claude_edit_view(ctx: &Context, mask: &Masker, env: &str) -> Option<uran_web_proto::agents::ClaudeEditView> {
    use crate::env_claude::Phase;
    let e = crate::env_claude::load(&ctx.home).envs.get(env).cloned()?;
    let proposal = (e.phase == Phase::Review)
        .then(|| crate::env_claude::read_proposal(&ctx.home, env).ok())
        .flatten()
        .map(|p| {
            let old = crate::env_claude::read_settings(&ctx.home, env).unwrap_or_default();
            uran_web_proto::agents::ClaudeProposalView {
                risky: env_risky(&old, &p.settings),
                settings: mask.text(&p.settings, crate::env_claude::MAX_SETTINGS_BYTES),
                memory: mask.text(&p.memory, crate::claude::MAX_ENV_MEMORY),
                lost: p.lost.iter().map(|l| mask.field(l)).collect(),
            }
        });
    Some(uran_web_proto::agents::ClaudeEditView {
        phase: match e.phase {
            Phase::PendingOn => "pending_on",
            Phase::On => "on",
            Phase::PendingOff => "pending_off",
            Phase::Review => "review",
        }
        .into(),
        minutes: e.minutes,
        until_ms: (e.phase == Phase::On).then_some(e.until_unix as i64 * 1000),
        proposal,
    })
}

/// Environment 的 settings.json 新舊之間的高風險變更 (同使用者層級的規則)
fn env_risky(old: &str, new: &str) -> Vec<String> {
    let as_files = |t: &str| vec![(crate::claude::SETTINGS.to_string(), t.as_bytes().to_vec())];
    crate::claude::risky_changes(&as_files(old), &as_files(new))
}

/// Environment 的 CLAUDE.md 或 settings.json (使用者直接修改)：settings.json 的高風險欄位要確認；
/// 寫入後重新產生合併的 settings.json (原地更新：新的 session 生效)
pub(super) fn env_claude_set(
    ctx: &Context,
    mask: &Masker,
    actor: &Username,
    a: &uran_web_proto::agents::EnvClaudeSet,
) -> OpResult {
    let (_g, _lock, cfg) = write_lock(ctx)?;
    let env = a.name.as_str();
    if agents::environment(&cfg.environments, env).is_none() {
        return Err(format!("no environment {env}"));
    }
    if crate::env_claude::load(&ctx.home).envs.contains_key(env) {
        return Err(format!(
            "agents are changing the Claude settings of {env} (or the changes wait for review); finish that first"
        ));
    }
    let text = a.text.as_str();
    let (key, risky) = match a.file {
        AgentFileKind::Settings => {
            crate::env_claude::parse(text).map_err(safe)?;
            let old = crate::env_claude::read_settings(&ctx.home, env).map_err(safe)?;
            mask.check_edit(&old, text)?;
            ("settings", env_risky(&old, text))
        }
        AgentFileKind::Memory => {
            let old = crate::claude::read_environment_memory(&ctx.home, env).unwrap_or_default();
            mask.check_edit(&old, text)?;
            ("memory", Vec::new())
        }
    };
    if !risky.is_empty() && !a.confirmed {
        return to_value(ClaudeSaved {
            saved: false,
            needs_confirm: risky,
        });
    }
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": format!("environments.{env}.claude.{key}"), "op": "set", "risky": risky,
               "sha256": crate::assets::sha256_hex(text.as_bytes())}),
    )?;
    match a.file {
        AgentFileKind::Settings => crate::env_claude::write_settings(&ctx.home, env, text).map_err(safe)?,
        AgentFileKind::Memory => crate::claude::write_environment_memory(&ctx.home, env, text).map_err(safe)?,
    }
    to_value(ClaudeSaved {
        saved: true,
        needs_confirm: Vec::new(),
    })
}

/// 讓 Agent 修改 Environment 的 Claude 設定 (放寬；等 Environment 沒有 session 才生效)
pub(super) fn env_claude_edit(ctx: &Context, actor: &Username, a: &uran_web_proto::agents::EnvClaudeEdit) -> OpResult {
    let env = a.name.as_str();
    {
        let (_g, _lock, cfg) = write_lock(ctx)?;
        if agents::environment(&cfg.environments, env).is_none() {
            return Err(format!("no environment {env}"));
        }
        audit_first(
            ctx,
            "settings_changed",
            Some(actor),
            json!({"key": format!("environments.{env}.claude"), "op": "edit", "minutes": a.minutes, "loosening": true}),
        )?;
        crate::env_claude::request_on(&ctx.home, env, u64::from(a.minutes), actor.as_str()).map_err(safe)?;
    }
    // 鎖外推進 (沒有 session 時立即生效)；失敗時 daemon 30 秒內再試
    let _ = super::envs::claude_edit_tick(ctx);
    Ok(json!({}))
}

pub(super) fn env_claude_edit_stop(ctx: &Context, actor: &Username, env: &str) -> OpResult {
    {
        let (_g, _lock, _cfg) = write_lock(ctx)?;
        audit_first(
            ctx,
            "settings_changed",
            Some(actor),
            json!({"key": format!("environments.{env}.claude"), "op": "edit_stop"}),
        )?;
        crate::env_claude::request_off(&ctx.home, env).map_err(safe)?;
    }
    let _ = super::envs::claude_edit_tick(ctx);
    Ok(json!({}))
}

/// Agent 修改後的提案：套用 (寫回 Environment 的正本、重新產生合併的設定) 或捨棄
pub(super) fn env_claude_review(
    ctx: &Context,
    actor: &Username,
    a: &uran_web_proto::agents::EnvClaudeReview,
) -> OpResult {
    let (_g, _lock, _cfg) = write_lock(ctx)?;
    let env = a.name.as_str();
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": format!("environments.{env}.claude"), "op": if a.apply { "review_apply" } else { "review_discard" }}),
    )?;
    crate::env_claude::decide(&ctx.home, env, a.apply).map_err(safe)?;
    Ok(json!({}))
}

/// 「套用」後還有 session 的 Environment：daemon 在 session 結束後重建 (daemon 的記憶體；重啟即忘記，畫面會再顯示)
static APPLY_PENDING: Mutex<std::collections::BTreeSet<String>> = Mutex::new(std::collections::BTreeSet::new());

/// 系統頁的「套用」：設定已改變的 Environment 容器，沒有 session 的立即重建，有 session 的等它們結束
pub(super) fn system_apply(ctx: &Context, actor: &Username) -> OpResult {
    let outdated = services::outdated_environments(ctx);
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "containers", "op": "apply", "environments": outdated.iter().map(|o| o.environment.clone()).collect::<Vec<_>>()}),
    )?;
    let cfg = load_cfg(ctx)?;
    let fresh = super::web::fresh(ctx, cfg);
    let (mut applied, mut waiting) = (Vec::new(), Vec::new());
    for o in outdated {
        if o.sessions > 0 {
            APPLY_PENDING
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(o.environment.clone());
            waiting.push(o.environment);
            continue;
        }
        services::ensure_agent_container(&fresh, &o.environment).map_err(safe)?;
        applied.push(o.environment);
    }
    Ok(json!({"applied": applied, "waiting": waiting}))
}

/// daemon 每 30 秒：「套用」時還有 session 的 Environment，session 結束後重建
pub fn apply_pending(ctx: &Context) {
    let pending: Vec<String> = APPLY_PENDING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .cloned()
        .collect();
    if pending.is_empty() {
        return;
    }
    let outdated = services::outdated_environments(ctx);
    let Ok(cfg) = crate::config::Config::load_readonly(&ctx.home) else {
        return;
    };
    let fresh = super::web::fresh(ctx, cfg);
    for env in pending {
        match outdated.iter().find(|o| o.environment == env) {
            None => {
                APPLY_PENDING.lock().unwrap_or_else(|e| e.into_inner()).remove(&env);
            }
            Some(o) if o.sessions == 0 => {
                if services::ensure_agent_container(&fresh, &env).is_ok() {
                    dlog!("environment {env}: recreated after its sessions ended");
                    APPLY_PENDING.lock().unwrap_or_else(|e| e.into_inner()).remove(&env);
                }
            }
            Some(_) => {}
        }
    }
}

fn inherit(s: &str) -> std::result::Result<Inherit, String> {
    match s {
        "inherit" => Ok(Inherit::Inherit),
        "append" => Ok(Inherit::Append),
        "ignore" => Ok(Inherit::Ignore),
        _ => Err("mode must be inherit, append or ignore".into()),
    }
}

pub(super) fn environment_save(ctx: &Context, mask: &Masker, actor: &Username, a: &EnvironmentSave) -> OpResult {
    let (_g, _lock, mut cfg) = write_lock(ctx)?;
    let name = a.name.as_str().to_string();
    mask.check_edit(
        &crate::claude::read_environment_memory(&ctx.home, &name).unwrap_or_default(),
        a.memory.as_str(),
    )?;
    let mut domains = Vec::new();
    for d in a.domains.items() {
        domains.push(uran_web_proto::parse_domain(d).map_err(|why| format!("{d}: {why}"))?.0);
    }
    let new = EnvironmentConfig {
        domains_mode: inherit(&a.domains_mode)?,
        domains,
        packages_mode: inherit(&a.packages_mode)?,
        npm: a.npm.items().to_vec(),
        nuget: a.nuget.items().to_vec(),
        pypi: a.pypi.items().to_vec(),
        package_requests: a.package_requests.clone(),
        lifecycle: a.lifecycle.clone(),
        idle_minutes: u32::from(a.idle_minutes),
        slot: 0,
        forwards: Vec::new(),
    };
    let old = agents::environment(&cfg.environments, &name).cloned();
    let mut new = new;
    // 永久轉送不在這個表單 (由轉送的操作管理)：沿用
    new.forwards = old.as_ref().map(|o| o.forwards.clone()).unwrap_or_default();
    if name != agents::DEFAULT_ENV {
        new.slot = match &old {
            Some(o) => o.slot,
            None => agents::next_slot(&cfg.environments).map_err(safe)?,
        };
    }
    if old.is_none() {
        envs::check_no_stale_lock(&ctx.home, &name).map_err(safe)?;
    }
    new.check(&name).map_err(safe)?;
    let loosening = old.as_ref().is_none_or(|o| envs::loosened(&cfg, o, &new));
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": format!("environments.{name}"), "op": if old.is_some() { "set" } else { "add" },
               "value": serde_json::to_value(&new).unwrap_or_default(), "loosening": loosening,
               "memory_sha256": crate::assets::sha256_hex(a.memory.as_str().as_bytes())}),
    )?;
    cfg.environments.insert(name.clone(), new);
    crate::claude::write_environment_memory(&ctx.home, &name, a.memory.as_str()).map_err(safe)?;
    save_config(ctx, cfg, true)?;
    Ok(json!({}))
}

/// 刪除 Agent (`uran agent <名稱> --remove` 相同的檢查)：設定與 Tool 權限；workspace 的資料夾保留
pub(super) fn agent_delete(ctx: &Context, actor: &Username, name: &str) -> OpResult {
    let (_g, _lock, mut cfg) = write_lock(ctx)?;
    let store = crate::tasks::Store::open(&ctx.home).map_err(internal)?;
    super::agent::check_removable(&ctx.home, &cfg, &store, name).map_err(safe)?;
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "agents", "op": "remove", "agent": name}),
    )?;
    super::agent::remove_agent(&ctx.home, &mut cfg, &store, name, &format!("web:{}", actor.as_str())).map_err(safe)?;
    Ok(json!({}))
}

/// Agent 改名 (`uran agent <名稱> --rename` 相同的檢查與步驟)
pub(super) fn agent_rename(ctx: &Context, actor: &Username, a: &Rename) -> OpResult {
    let (_g, _lock, mut cfg) = write_lock(ctx)?;
    let (old, new) = (a.name.as_str(), a.to.as_str());
    let store = crate::tasks::Store::open(&ctx.home).map_err(internal)?;
    super::agent::check_renamable(&ctx.home, &cfg, &store, old, new).map_err(safe)?;
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "agents", "op": "rename", "agent": old, "value": new}),
    )?;
    super::agent::rename_agent(
        &ctx.home,
        &mut cfg,
        &store,
        old,
        new,
        &format!("web:{}", actor.as_str()),
    )
    .map_err(safe)?;
    Ok(json!({}))
}

/// Environment 改名 (`uran env rename` 相同的檢查與步驟)；改名後重寫 `build/`、重建 egress 與 portia
pub(super) fn environment_rename(ctx: &Context, actor: &Username, a: &Rename) -> OpResult {
    let (_g, _lock, mut cfg) = write_lock(ctx)?;
    let (old, new) = (a.name.as_str(), a.to.as_str());
    let store = crate::tasks::Store::open(&ctx.home).map_err(internal)?;
    let c = fresh(ctx, cfg.clone());
    // 稽核在搬移之前：先做不會改變任何東西的名稱檢查 (其餘檢查在 rename_environment 內)
    super::envs::check_rename_names(&cfg, old, new).map_err(safe)?;
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "environments", "op": "rename", "value": old, "to": new}),
    )?;
    super::envs::rename_environment(&c, &mut cfg, &store, old, new).map_err(safe)?;
    if let Err(e) = save_config(ctx, cfg, true) {
        super::envs::revert_rename(ctx, old, new);
        return Err(e);
    }
    // 暫時轉送跟著 Environment (永久轉送在設定內)
    for f in forwards().iter_mut().filter(|f| f.environment == old) {
        f.environment = new.to_string();
    }
    Ok(json!({}))
}

/// 刪除 Environment (`uran env remove` 相同的檢查與步驟)；它的暫時轉送一起停止
pub(super) fn environment_delete(ctx: &Context, actor: &Username, name: &str) -> OpResult {
    let (_g, _lock, mut cfg) = write_lock(ctx)?;
    let store = crate::tasks::Store::open(&ctx.home).map_err(internal)?;
    super::envs::check_removable(ctx, &cfg, &store, name).map_err(safe)?;
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "environments", "op": "remove", "value": name}),
    )?;
    super::envs::remove_environment(ctx, &mut cfg, name).map_err(safe)?;
    save_config(ctx, cfg, true)?;
    stop_forwards_of(name);
    Ok(json!({}))
}

// ---------------------------------------------------------------- Auto

/// 任務的來源 (類型、專案、iid、GitLab 網址)；網址只在 `gitlab.url` 之下時提供
fn task_origin(t: &crate::tasks::Task, gitlab_url: &str, mask: &Masker) -> TaskOrigin {
    match &t.ext {
        Some(e) => TaskOrigin {
            kind: match e.kind.as_str() {
                k @ ("mr" | "issue" | "repo") => k.to_string(),
                _ => "manual".to_string(),
            },
            project: (!e.path.is_empty()).then(|| mask.field(&e.path)),
            iid: (e.iid > 0).then_some(e.iid),
            url: super::web_admin::gitlab_link(&e.web_url, gitlab_url).filter(|u| mask.text(u, 2000) == *u),
        },
        None => TaskOrigin {
            kind: "manual".to_string(),
            project: None,
            iid: None,
            url: None,
        },
    }
}

fn run_view(store: &Store, r: &crate::tasks::AutoRun, mask: &Masker, gitlab_url: &str) -> AutoRunView {
    let task = store.get(r.task_id).ok().flatten();
    let usage = store
        .session_usage(&r.agent, &r.session, r.started_ms)
        .ok()
        .flatten()
        .map(|u| RunUsage {
            tools: u.tools,
            failures: u.failures,
            input_tokens: u.input_tokens,
            output_tokens: u.output_tokens,
            last_ms: u.last_tool.as_ref().map(|(_, ts)| *ts),
            last_tool: u.last_tool.map(|(t, _)| mask.field(&t)),
        });
    AutoRunView {
        run_id: r.run_id.max(0) as u64,
        agent: mask.field(&r.agent),
        // 格式不符的 (不應發生) 給空字串，不轉送原值
        session: if super::agent::valid_session(&r.session) {
            r.session.clone()
        } else {
            String::new()
        },
        // 範圍外 (不應發生) 視為沒有編號
        slot: u16::try_from(r.slot).ok().filter(|n| *n <= MAX_RUN_SLOT).unwrap_or(0),
        task_id: r.task_id.max(0) as u64,
        task_title: task.as_ref().map(|t| mask.field(&t.title)),
        started_ms: r.started_ms,
        ended_ms: r.ended_ms,
        result: r.result.as_deref().map(|x| mask.text(x, 1000)),
        origin: task.as_ref().map(|t| task_origin(t, gitlab_url, mask)),
        usage,
    }
}

pub(super) fn auto_status(ctx: &Context, store: &Store, mask: &Masker) -> OpResult {
    let cfg = load_cfg(ctx)?;
    let on = auto::active(&ctx.home);
    let open = store.auto_runs(true, 200).map_err(internal)?;
    let agents_view = agents::dispatch_order(&cfg.agents, &cfg.auto.order)
        .into_iter()
        .filter_map(|n| {
            let a = cfg.agents.get(&n)?;
            Some(AutoAgentView {
                name: n.clone(),
                environment: a.environment.clone(),
                until_ms: on.get(&n).map(|u| *u as i64 * 1000),
                concurrency: a.auto.concurrency,
                task_minutes: a.auto.task_minutes,
                rules: a.auto.rules.len() as u32,
                running: open
                    .iter()
                    .filter(|r| r.agent == n)
                    .map(|r| run_view(store, r, mask, &cfg.gitlab.url))
                    .collect(),
            })
        })
        .collect();
    let sessions = agent::live_session_list(&ctx.path(crate::home::STATE));
    let waiting = store
        .list(false)
        .map_err(internal)?
        .into_iter()
        .filter(|t| t.status == Status::Queued && auto::task_kind(t).is_some())
        .filter_map(|t| {
            let reason = auto::waiting_reason(&cfg, &ctx.home, store, &sessions, &t)?;
            Some(AutoWaiting {
                task_id: t.id.max(0) as u64,
                title: mask.field(&t.title),
                agent: auto::target_agent(&cfg, &t),
                reason: mask.field(&reason),
                origin: Some(task_origin(&t, &cfg.gitlab.url, mask)),
            })
        })
        .take(100)
        .collect();
    let history = store
        .auto_runs(false, 100)
        .map_err(internal)?
        .iter()
        .map(|r| run_view(store, r, mask, &cfg.gitlab.url))
        .collect();
    // 開關紀錄：主機稽核的 `key = "auto"` (CLI 與 WebUI)，最近 7 天、新的在前
    let mut toggles: Vec<AutoToggle> = host_lines(ctx, 7)?
        .iter()
        .filter_map(|l| {
            let v: Value = serde_json::from_str(l).ok()?;
            if v.get("key").and_then(Value::as_str) != Some("auto") {
                return None;
            }
            let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
            Some(AutoToggle {
                ts: s("ts"),
                agent: mask.field(&s("agent")),
                op: mask.field(&s("op")),
                minutes: v.get("minutes").and_then(Value::as_u64),
                via: if s("via") == "web" { "web".into() } else { "cli".into() },
                actor: mask.field(&s("actor")),
            })
        })
        .collect();
    toggles.reverse();
    toggles.truncate(100);
    to_value(AutoStatusView {
        agents: agents_view,
        order: cfg.auto.order.clone(),
        duration_minutes: cfg.auto.duration_minutes,
        gitlab_ready: cfg.gitlab.enabled && crate::secrets::is_set(&ctx.home, "gitlab-bot-token").map_err(internal)?,
        waiting,
        history,
        toggles,
    })
}

pub(super) fn auto_start(ctx: &Context, actor: &Username, a: &AgentAutoStart) -> OpResult {
    let (_g, _lock, cfg) = write_lock(ctx)?;
    let name = a.agent.as_str();
    // 沒有規則的 Agent 也可以開啟：只處理指定給它的任務
    cfg.agents.get(name).ok_or_else(|| format!("no agent {name}"))?;
    let m = u64::from(a.minutes);
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "auto", "op": "start", "agent": name, "minutes": m, "loosening": true}),
    )?;
    let until = auto::switch_on(&cfg, &ctx.home, name, m).map_err(safe)?;
    Ok(json!({"until_ms": until as i64 * 1000}))
}

pub(super) fn auto_stop(ctx: &Context, actor: &Username, a: &AgentAutoStop) -> OpResult {
    let (_g, _lock, _cfg) = write_lock(ctx)?;
    let agent = a.agent.as_ref().map(|n| n.as_str());
    if auto::active(&ctx.home).is_empty() && auto::load(&ctx.home).agents.is_empty() {
        return Err("auto is off".into());
    }
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "auto", "op": "stop", "agent": agent.unwrap_or("*")}),
    )?;
    let off = auto::switch_off(&ctx.home, agent).map_err(internal)?;
    Ok(json!({"stopped": off}))
}

pub(super) fn auto_order(ctx: &Context, actor: &Username, a: &AutoOrder) -> OpResult {
    let (_g, _lock, mut cfg) = write_lock(ctx)?;
    cfg.auto.order = a.agents.iter().map(|n| n.as_str().to_string()).collect();
    cfg.check().map_err(safe)?;
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "auto.order", "op": "set", "value": cfg.auto.order}),
    )?;
    save_config(ctx, cfg, false)?;
    Ok(json!({}))
}

// ---------------------------------------------------------------- 任務

pub(super) fn tasks_mr(ctx: &Context, store: &Store, actor: &Username, a: &TaskMr) -> OpResult {
    let cfg = load_cfg(ctx)?;
    let agent = a.agent.as_ref().map(|n| n.as_str());
    if let Some(agent) = agent
        && !cfg.agents.contains_key(agent)
    {
        return Err(format!("no agent {agent}"));
    }
    if a.project.len() > 255 {
        return Err("invalid project".into());
    }
    let kind = a.kind.as_str();
    // 條款風險：OAuth 多人時不建立新的 GitLab 任務
    crate::terms::Terms::load(&ctx.home).check_new().map_err(|e| e.0)?;
    audit_first(
        ctx,
        "web",
        Some(actor),
        json!({"op": "tasks.mr", "kind": kind, "project": a.project, "iid": a.iid.get(), "agent": agent}),
    )?;
    let id = store
        .add_item_request(kind, &a.project, a.iid.get(), agent, a.body.as_str())
        .map_err(safe)?;
    Ok(json!({"id": id}))
}

pub(super) fn tasks_transfer(ctx: &Context, store: &Store, actor: &Username, a: &TaskTransfer) -> OpResult {
    let cfg = load_cfg(ctx)?;
    let to = a.to.as_str();
    if !cfg.agents.contains_key(to) {
        return Err(format!("no agent {to}"));
    }
    let t = store
        .get(id_i64(a.id))
        .map_err(internal)?
        .filter(|t| t.status == Status::Claimed)
        .ok_or_else(|| format!("task {} is not claimed", a.id.get()))?;
    // 條款風險：轉移後由對方的任何 session 處理，視同互動 session 接手 (同 agent 的 transfer_task)
    crate::terms::Terms::load(&ctx.home)
        .check_run(&t, false)
        .map_err(safe)?;
    let from = t.claimed_by.clone().unwrap_or_default();
    audit_first(
        ctx,
        "web",
        Some(actor),
        json!({"op": "tasks.transfer", "task_id": a.id.get(), "from": from, "to": to}),
    )?;
    store.transfer(t.id, &from, to, "user").map_err(safe)?;
    Ok(json!({}))
}

// ---------------------------------------------------------------- mirror

pub(super) fn mirrors_list(ctx: &Context, store: &Store, mask: &Masker) -> OpResult {
    let dir = agent::mirrors_path(&ctx.home);
    let repos = store.repos(None).map_err(internal)?;
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return to_value(out);
    };
    for e in entries.flatten() {
        let name = e.file_name();
        let Some(id) = name
            .to_str()
            .and_then(|n| n.strip_suffix(".git"))
            .and_then(|n| n.parse::<u64>().ok())
            .filter(|n| *n > 0)
        else {
            continue;
        };
        // 不跟隨 symlink (mirror 只有 oberon 寫入，但大小只算一般檔案)
        if !e.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let fetched_ms = ["FETCH_HEAD", "packed-refs", "HEAD"].iter().find_map(|f| {
            std::fs::symlink_metadata(e.path().join(f))
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
        });
        let mine: Vec<&crate::tasks::Repo> = repos.iter().filter(|r| r.project_id == id).collect();
        out.push(MirrorView {
            project_id: id,
            project: mine.first().map(|r| mask.field(&r.project_path)).unwrap_or_default(),
            bytes: dir_size(&e.path(), 0),
            fetched_ms,
            repos: mine.len() as u32,
        });
    }
    out.sort_by_key(|m| m.project_id);
    to_value(out)
}

/// 目錄的大小 (一般檔案，不跟隨 symlink；最多 32 層)
fn dir_size(p: &std::path::Path, depth: usize) -> u64 {
    if depth > 32 {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(p) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path(), depth + 1),
            Ok(t) if t.is_file() => e.metadata().map(|m| m.len()).unwrap_or(0),
            _ => 0,
        })
        .sum()
}

// ---------------------------------------------------------------- 使用者層級的 Claude 設定 (#24)

pub(super) fn claude_get(ctx: &Context, mask: &Masker) -> OpResult {
    let dir = crate::claude::ensure(&ctx.home).map_err(safe)?;
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default();
    // 檢查不過 (權限、編碼、數量) 時清單為空：CLAUDE.md 與 settings.json 仍可在網頁上檢視與修正
    let files = crate::claude::check(&dir).unwrap_or_default();
    let infos = super::claude_cmd::infos(&ctx.home);
    let items = super::claude_cmd::items(&files)
        .into_iter()
        .filter(|(k, _, _)| k.contains('/'))
        .map(|(key, n, bytes)| ClaudeItem {
            source: infos
                .get(&key)
                .and_then(|i| i.source.as_ref())
                .map(|s| mask.text(s, 2000)),
            track: infos
                .get(&key)
                .and_then(|i| i.track.as_ref())
                .map(|s| mask.text(s, 2000)),
            key: mask.text(&key, 200),
            files: n as u64,
            bytes: bytes as u64,
        })
        .collect();
    to_value(ClaudeView {
        memory: mask.editable(&read(crate::claude::MEMORY)),
        settings: mask.editable(&read(crate::claude::SETTINGS)),
        statusline: mask.editable(&read(crate::claude::STATUSLINE)),
        items,
        marketplaces: super::claude_market::list(&ctx.home)
            .into_iter()
            .map(|(name, source)| uran_web_proto::agents::MarketItem {
                name: mask.text(&name, 64),
                source: mask.text(&source, 2000),
            })
            .collect(),
    })
}

pub(super) fn claude_set(ctx: &Context, mask: &Masker, actor: &Username, a: &ClaudeSet) -> OpResult {
    let (_g, _lock, _cfg) = write_lock(ctx)?;
    let dir = crate::claude::ensure(&ctx.home).map_err(safe)?;
    let old = crate::claude::check(&dir).map_err(safe)?;
    let file = claude_user_file(a.file);
    if a.file == ClaudeUserFile::Settings {
        crate::claude::check_settings(a.text.as_str()).map_err(safe)?;
    }
    if let Some((_, d)) = old.iter().find(|(n, _)| n == file) {
        mask.check_edit(&String::from_utf8_lossy(d), a.text.as_str())?;
    }
    let new = claude_user_tree(&old, a.file, a.text.as_str())?;
    if new == old {
        // 內容相同 (例：沒有 status line 時儲存空白)：不寫入、不記稽核
        return to_value(ClaudeSaved {
            saved: true,
            needs_confirm: Vec::new(),
        });
    }
    let removed = !new.iter().any(|(n, _)| n == file);
    // hooks、permissions、env、apiKeyHelper 等：先回報，使用者確認後才寫入 (同 uran agent --edit-claude)
    let risky = crate::claude::risky_changes(&old, &new);
    if !risky.is_empty() && !a.confirmed {
        return to_value(ClaudeSaved {
            saved: false,
            needs_confirm: risky,
        });
    }
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": format!("claude.{file}"), "op": if removed { "remove" } else { "set" }, "risky": risky,
               "sha256": crate::assets::sha256_hex(a.text.as_str().as_bytes())}),
    )?;
    // 原地覆寫 (容器的單檔掛載看得到)，再重新產生各 Environment 合併後的 settings.json：新的 session 生效。
    // status line 腳本在目錄掛載的 hooks/ 裡：寫入、刪除都直接看得到
    if a.file == ClaudeUserFile::Statusline {
        write_statusline(&dir, a.text.as_str())?;
    } else {
        crate::home::write_in_place(&dir.join(file), a.text.as_str().as_bytes()).map_err(internal)?;
    }
    crate::assets::write_claude_layers(&ctx.home.build_dir(), &load_cfg(ctx)?).map_err(safe)?;
    to_value(ClaudeSaved {
        saved: true,
        needs_confirm: Vec::new(),
    })
}

/// `~/.uran/claude/` 下的位置 (固定的三個，不由請求決定路徑)
fn claude_user_file(f: ClaudeUserFile) -> &'static str {
    match f {
        ClaudeUserFile::Memory => crate::claude::MEMORY,
        ClaudeUserFile::Settings => crate::claude::SETTINGS,
        ClaudeUserFile::Statusline => crate::claude::STATUSLINE,
    }
}

/// 寫入後的內容 ([`crate::claude::check`] 的格式)：status line 腳本空白 (只有空白字元) 時移除；
/// 新增的檔案不可超過檔案數上限
fn claude_user_tree(
    old: &[(String, Vec<u8>)],
    f: ClaudeUserFile,
    text: &str,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let file = claude_user_file(f);
    let mut new: Vec<(String, Vec<u8>)> = old.to_vec();
    let remove = f == ClaudeUserFile::Statusline && text.trim().is_empty();
    match (new.iter().position(|(n, _)| n == file), remove) {
        (Some(i), true) => {
            new.remove(i);
        }
        (Some(i), false) => new[i].1 = text.as_bytes().to_vec(),
        (None, true) => {}
        (None, false) => {
            // settings.json、CLAUDE.md 以外的檔案數 (check 的上限)
            if new.len().saturating_sub(2) >= crate::claude::MAX_FILES {
                return Err(format!(
                    "at most {} files under ~/.uran/claude/",
                    crate::claude::MAX_FILES
                ));
            }
            new.push((file.to_string(), text.as_bytes().to_vec()));
        }
    }
    new.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(new)
}

/// status line 腳本：空白時移除 (一般檔案才刪)，否則在 `hooks/` 原地寫入 (不跟隨 symlink、拒絕硬連結)
fn write_statusline(dir: &std::path::Path, text: &str) -> Result<(), String> {
    let path = dir.join(crate::claude::STATUSLINE);
    if text.trim().is_empty() {
        return match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Ok(m) if m.file_type().is_file() => {
                std::fs::remove_file(&path).map_err(|e| internal(Error::io(path.display(), e)))
            }
            _ => Err(safe(Error::new(format!(
                "{}: must be a regular file",
                crate::claude::STATUSLINE
            )))),
        };
    }
    crate::home::create_dirs_nofollow(dir, std::path::Path::new("hooks")).map_err(safe)?;
    crate::home::write_in_place(&path, text.as_bytes()).map_err(safe)
}

// ---------------------------------------------------------------- 轉送 (#18)

/// 一個轉送最長 8 小時；同時最多 8 個
pub const FORWARD_MAX_MINUTES: u16 = 480;
pub const MAX_FORWARDS: usize = 8;

struct Forward {
    /// 轉送內建 PostgreSQL 時為空字串 (見 `db`)
    environment: String,
    /// 轉送內建 PostgreSQL (`db` 容器內的 5432)
    db: bool,
    port: u16,
    /// 到期時間；永久轉送為 `i64::MAX`
    until_ms: i64,
    permanent: bool,
    stop: Arc<AtomicBool>,
}

static FORWARDS: Mutex<Vec<Forward>> = Mutex::new(Vec::new());

fn forwards() -> std::sync::MutexGuard<'static, Vec<Forward>> {
    let mut g = FORWARDS.lock().unwrap_or_else(|e| e.into_inner());
    let now = time::now_ms();
    g.retain(|f| f.until_ms > now && !f.stop.load(Ordering::SeqCst));
    g
}

/// 有執行中的暫時轉送的 Environment (閒置停止不算它們閒置)
pub fn forwarded_environments() -> Vec<String> {
    forwards()
        .iter()
        .filter(|f| !f.permanent)
        .map(|f| f.environment.clone())
        .collect()
}

/// 停止一個 Environment 的暫時轉送 (刪除 Environment 時)
fn stop_forwards_of(env: &str) {
    for f in forwards().iter().filter(|f| f.environment == env) {
        f.stop.store(true, Ordering::SeqCst);
    }
}

/// 執行中的轉送 + 設定了但還沒開始的永久轉送 (`active: false`)
pub(super) fn forward_list(ctx: &Context) -> OpResult {
    let mut list: Vec<ForwardView> = forwards()
        .iter()
        .map(|f| ForwardView {
            environment: f.environment.clone(),
            port: f.port,
            until_ms: (!f.permanent).then_some(f.until_ms),
            permanent: f.permanent,
            active: true,
            db: f.db,
        })
        .collect();
    if let Ok(cfg) = load_cfg(ctx) {
        if let Some(p) = cfg.db.forward
            && !list.iter().any(|f| f.port == p)
        {
            list.push(ForwardView {
                environment: String::new(),
                port: p,
                until_ms: None,
                permanent: true,
                active: false,
                db: true,
            });
        }
        for (env, e) in &cfg.environments {
            for p in &e.forwards {
                if !list.iter().any(|f| f.port == *p) {
                    list.push(ForwardView {
                        environment: env.clone(),
                        port: *p,
                        until_ms: None,
                        permanent: true,
                        active: false,
                        db: false,
                    });
                }
            }
        }
    }
    to_value(list)
}

/// Environment 容器內正在 listen 的 TCP port (`/proc/net/tcp`、`tcp6`；只讀，不跟隨 agent 可寫的路徑)
pub(super) fn forward_ports(ctx: &Context) -> OpResult {
    let cfg = load_cfg(ctx)?;
    let running = services::running_services(ctx).map_err(internal)?;
    let mut out: Vec<ListeningPort> = Vec::new();
    for env in agents::environment_names(&cfg.environments) {
        if !running.iter().any(|s| *s == agents::service(&env)) {
            continue;
        }
        let mut cmd = ctx.engine().map_err(internal)?.cli();
        cmd.args([
            "exec",
            &agents::container(&env),
            "/bin/cat",
            "/proc/net/tcp",
            "/proc/net/tcp6",
        ]);
        let Some(text) = process::output_bytes_within(&mut cmd, Duration::from_secs(6)) else {
            continue;
        };
        let mut ports = listening(&String::from_utf8_lossy(&text));
        ports.dedup();
        out.extend(ports.into_iter().map(|port| ListeningPort {
            environment: env.clone(),
            port,
            process: String::new(),
        }));
    }
    to_value(out)
}

/// `/proc/net/tcp` 的 LISTEN (`0A`) 列的本機 port (排序、去重)
pub fn listening(text: &str) -> Vec<u16> {
    let mut out: Vec<u16> = text
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 4 || f[3] != "0A" {
                return None;
            }
            let port = f[1].rsplit(':').next()?;
            u16::from_str_radix(port, 16).ok().filter(|p| *p > 0)
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// 轉送的目的地
#[derive(Clone, Copy)]
enum Target<'a> {
    /// Environment 容器內的同一個 port
    Env(&'a str),
    /// 內建 PostgreSQL (`db` 容器內的 5432，同 `uran db forward`)
    Db,
}

/// 開始轉送主機的 `127.0.0.1:<port>` → 目的地 (每條連線 `exec` 一次)。
/// 永久轉送沒有期限，設定移除時由 [`reconcile_forwards`] 停止
fn spawn_forward(
    ctx: &Context,
    target: Target,
    port: u16,
    until_ms: i64,
    permanent: bool,
) -> std::result::Result<(), String> {
    if port < agents::MIN_FORWARD_PORT {
        return Err("ports below 1024 cannot be forwarded to the host".into());
    }
    // WebUI 的 port (設定可能在 daemon 啟動後改過：重讀)
    if load_cfg(ctx)?.web.port == port {
        return Err(format!("port {port} is uran's WebUI port and cannot be forwarded"));
    }
    {
        let list = forwards();
        if list.len() >= MAX_FORWARDS + agents::MAX_ENVIRONMENTS * agents::MAX_ENV_FORWARDS {
            return Err("too many forwards".into());
        }
        if list.iter().any(|f| f.port == port) {
            return Err(format!("port {port} is already forwarded"));
        }
    }
    let engine = ctx.engine().map_err(internal)?.clone();
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("127.0.0.1:{port}: {e}"))?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    let (environment, args, db) = match target {
        Target::Env(env) => (
            env.to_string(),
            super::forward::exec_args_in(&agents::container(env), port),
            false,
        ),
        Target::Db => (
            String::new(),
            super::forward::db_exec_args().iter().map(|s| s.to_string()).collect(),
            true,
        ),
    };
    forwards().push(Forward {
        environment,
        db,
        port,
        until_ms,
        permanent,
        stop: stop.clone(),
    });
    std::thread::spawn(move || {
        let active = Arc::new(AtomicUsize::new(0));
        while !stop.load(Ordering::SeqCst) && time::now_ms() < until_ms {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    if active.fetch_add(1, Ordering::SeqCst) >= super::forward::MAX_CONNECTIONS {
                        active.fetch_sub(1, Ordering::SeqCst);
                        continue;
                    }
                    let (engine, args, active) = (engine.clone(), args.clone(), active.clone());
                    std::thread::spawn(move || {
                        // db：compose 的服務名稱 (db 沒有固定的容器名稱)；Environment：容器名稱
                        let mut cmd = if db {
                            super::compose_all_of(&engine)
                        } else {
                            engine.cli()
                        };
                        cmd.args(&args);
                        let _ = super::forward::relay_stream(stream, cmd);
                        active.fetch_sub(1, Ordering::SeqCst);
                    });
                }
                Err(_) => std::thread::sleep(Duration::from_millis(200)),
            }
        }
        stop.store(true, Ordering::SeqCst);
        dlog!("forward: 127.0.0.1:{port} closed");
    });
    Ok(())
}

/// 永久轉送與設定對齊 (daemon 每 30 秒、設定變更後)：設定有、還沒開始的開始 (port 被占用時下次再試)；
/// 設定已移除的停止。容器沒在執行時也開始 (連線時才 `exec`，失敗即關閉該連線)
pub fn reconcile_forwards(ctx: &Context) {
    let Ok(cfg) = crate::config::Config::load_readonly(&ctx.home) else {
        return;
    };
    let want: Vec<(String, u16)> = cfg
        .environments
        .iter()
        .flat_map(|(n, e)| e.forwards.iter().map(move |p| (n.clone(), *p)))
        .collect();
    // db：停用 db 時暫時與永久的轉送都停止
    let db_want = cfg.db.forward.filter(|_| cfg.db.enabled);
    for f in forwards().iter() {
        // 永久轉送：設定中沒有了就停止；暫時轉送：Environment 不在了 (刪除、CLI 改名) 就停止
        let gone = if f.db {
            !cfg.db.enabled || (f.permanent && db_want != Some(f.port))
        } else if f.permanent {
            !want.iter().any(|(e, p)| *e == f.environment && *p == f.port)
        } else {
            !cfg.environments.contains_key(&f.environment) && f.environment != agents::DEFAULT_ENV
        };
        if gone {
            f.stop.store(true, Ordering::SeqCst);
        }
    }
    let running: Vec<u16> = forwards().iter().map(|f| f.port).collect();
    if let Some(port) = db_want
        && !running.contains(&port)
    {
        match spawn_forward(ctx, Target::Db, port, i64::MAX, true) {
            Ok(()) => dlog!("forward: 127.0.0.1:{port} → db (permanent)"),
            Err(e) => dlog!(
                "forward: permanent 127.0.0.1:{port} → db not started: {}",
                crate::sanitize::terminal_safe(&e)
            ),
        }
    }
    for (env, port) in want {
        if running.contains(&port) {
            continue;
        }
        match spawn_forward(ctx, Target::Env(&env), port, i64::MAX, true) {
            Ok(()) => dlog!("forward: 127.0.0.1:{port} → {env} (permanent)"),
            Err(e) => dlog!(
                "forward: permanent 127.0.0.1:{port} → {env} not started: {}",
                crate::sanitize::terminal_safe(&e)
            ),
        }
    }
}

pub(super) fn forward_start(ctx: &Context, actor: &Username, a: &ForwardStart) -> OpResult {
    let env = a.environment.as_str().to_string();
    if a.permanent {
        // 永久：寫進 Environment 的 forwards (放寬，稽核記 loosening)，再對齊
        let (_g, _lock, mut cfg) = write_lock(ctx)?;
        if agents::environment(&cfg.environments, &env).is_none() {
            return Err(format!("no environment {env}"));
        }
        // default 沒有設定段落時以預設值建立 (slot 0)
        let e = cfg.environments.entry(env.clone()).or_default();
        if e.forwards.contains(&a.port) {
            return Err(format!("port {} is already forwarded", a.port));
        }
        e.forwards.push(a.port);
        cfg.check().map_err(safe)?;
        audit_first(
            ctx,
            "settings_changed",
            Some(actor),
            json!({"key": format!("environments.{env}.forwards"), "op": "add", "value": a.port, "loosening": true}),
        )?;
        save_config(ctx, cfg, false)?;
        reconcile_forwards(ctx);
        return Ok(json!({"until_ms": null}));
    }
    let cfg = load_cfg(ctx)?;
    if agents::environment(&cfg.environments, &env).is_none() {
        return Err(format!("no environment {env}"));
    }
    if a.minutes > FORWARD_MAX_MINUTES {
        return Err("at most 480 minutes".into());
    }
    if forwards().iter().filter(|f| !f.permanent).count() >= MAX_FORWARDS {
        return Err(format!("at most {MAX_FORWARDS} forwards at a time"));
    }
    if a.port < agents::MIN_FORWARD_PORT {
        return Err("ports below 1024 cannot be forwarded to the host".into());
    }
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "forward", "op": "start", "environment": env, "port": a.port, "minutes": a.minutes, "loosening": true}),
    )?;
    let until_ms = time::now_ms() + i64::from(a.minutes) * 60_000;
    spawn_forward(ctx, Target::Env(&env), a.port, until_ms, false)?;
    Ok(json!({"until_ms": until_ms}))
}

/// `forward.db`：內建 PostgreSQL 轉送到主機的 `127.0.0.1:<port>` (放寬，稽核記 loosening)。
/// db 停用時拒絕；永久寫進 `db.forward` (只有一個)，暫時的同 Environment 的暫時轉送
pub(super) fn forward_db(ctx: &Context, actor: &Username, a: &DbForwardStart) -> OpResult {
    if a.port < agents::MIN_FORWARD_PORT {
        return Err("ports below 1024 cannot be forwarded to the host".into());
    }
    if a.permanent {
        let (_g, _lock, mut cfg) = write_lock(ctx)?;
        if !cfg.db.enabled {
            return Err("the database is disabled".into());
        }
        if let Some(p) = cfg.db.forward {
            return Err(format!("the database is already forwarded to port {p}"));
        }
        cfg.db.forward = Some(a.port);
        cfg.check().map_err(safe)?;
        audit_first(
            ctx,
            "settings_changed",
            Some(actor),
            json!({"key": "db.forward", "op": "set", "value": a.port, "loosening": true}),
        )?;
        save_config(ctx, cfg, false)?;
        reconcile_forwards(ctx);
        return Ok(json!({"until_ms": null}));
    }
    let cfg = load_cfg(ctx)?;
    if !cfg.db.enabled {
        return Err("the database is disabled".into());
    }
    if a.minutes > FORWARD_MAX_MINUTES {
        return Err("at most 480 minutes".into());
    }
    if forwards().iter().filter(|f| !f.permanent).count() >= MAX_FORWARDS {
        return Err(format!("at most {MAX_FORWARDS} forwards at a time"));
    }
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "forward", "op": "start", "target": "db", "port": a.port, "minutes": a.minutes, "loosening": true}),
    )?;
    let until_ms = time::now_ms() + i64::from(a.minutes) * 60_000;
    spawn_forward(ctx, Target::Db, a.port, until_ms, false)?;
    Ok(json!({"until_ms": until_ms}))
}

pub(super) fn forward_stop(ctx: &Context, actor: &Username, a: &ForwardStop) -> OpResult {
    // 永久轉送：從設定移除後對齊
    let (_g, _lock, mut cfg) = write_lock(ctx)?;
    if cfg.db.forward == Some(a.port) {
        cfg.db.forward = None;
        audit_first(
            ctx,
            "settings_changed",
            Some(actor),
            json!({"key": "db.forward", "op": "unset", "value": a.port}),
        )?;
        save_config(ctx, cfg, false)?;
        reconcile_forwards(ctx);
        return Ok(json!({}));
    }
    if let Some((env, e)) = cfg.environments.iter_mut().find(|(_, e)| e.forwards.contains(&a.port)) {
        let env = env.clone();
        e.forwards.retain(|p| *p != a.port);
        audit_first(
            ctx,
            "settings_changed",
            Some(actor),
            json!({"key": format!("environments.{env}.forwards"), "op": "remove", "value": a.port}),
        )?;
        save_config(ctx, cfg, false)?;
        reconcile_forwards(ctx);
        return Ok(json!({}));
    }
    let list = forwards();
    let Some(f) = list.iter().find(|f| f.port == a.port) else {
        return Err(format!("port {} is not forwarded", a.port));
    };
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "forward", "op": "stop", "environment": f.environment, "db": f.db, "port": a.port}),
    )?;
    f.stop.store(true, Ordering::SeqCst);
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// db 的轉送：db 停用、1024 以下拒絕；永久只有一個、寫進 db.forward ，
    /// forward.stop 從設定移除；停用 db 後對齊時不會再開始
    #[test]
    fn db_forward_needs_the_database_and_is_one_permanent_port() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::with_workspace(Some("/w"));
        cfg.save(&home).unwrap();
        let ctx = Context::for_test(home.clone(), cfg.clone());
        let me = Username::parse("uran").unwrap();
        let start = |port, permanent| DbForwardStart {
            port,
            minutes: 30,
            permanent,
        };
        // db 停用：暫時與永久都拒絕
        assert!(
            forward_db(&ctx, &me, &start(15432, false))
                .unwrap_err()
                .contains("disabled")
        );
        assert!(
            forward_db(&ctx, &me, &start(15432, true))
                .unwrap_err()
                .contains("disabled")
        );
        cfg.db.enabled = true;
        cfg.save(&home).unwrap();
        for p in [0, 22, 1023] {
            assert!(forward_db(&ctx, &me, &start(p, true)).is_err(), "{p}");
        }
        // WebUI 的 port 不行
        assert!(forward_db(&ctx, &me, &start(cfg.web.port, true)).is_err());
        assert_eq!(Config::load(&home).unwrap().db.forward, None);
        // 永久：寫進設定 (轉送本身由對齊開始；測試環境沒有容器引擎時不開始，列為 active: false)
        forward_db(&ctx, &me, &start(25432, true)).unwrap();
        assert_eq!(Config::load(&home).unwrap().db.forward, Some(25432));
        assert!(
            forward_db(&ctx, &me, &start(25433, true))
                .unwrap_err()
                .contains("already")
        );
        let list: Vec<ForwardView> = serde_json::from_value(forward_list(&ctx).unwrap()).unwrap();
        assert!(
            list.iter()
                .any(|f| f.db && f.port == 25432 && f.permanent && f.environment.is_empty())
        );
        forward_stop(&ctx, &me, &ForwardStop { port: 25432 }).unwrap();
        assert_eq!(Config::load(&home).unwrap().db.forward, None);
    }

    /// 打開 Agent 頁面不啟動容器：被誘餌鎖住或沒在執行時回傳說明 (不是錯誤：其他設定照常顯示)；
    /// 說明的文字存檔時拒絕 (不會蓋掉實際的 CLAUDE.md)
    #[test]
    fn agent_memory_view_never_starts_the_container() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::default();
        cfg.agents.entry("main".into()).or_default();
        cfg.save(&home).unwrap();
        let ctx = Context::for_test(home, cfg);
        super::super::decoy::lock(&ctx.home, "default", "/opt/backup/.env", &["open".into()]).unwrap();
        let v = view_agent_memory(&ctx, "default", "main").unwrap();
        assert!(v.starts_with(MEMORY_NOT_LOADED) && v.contains("decoy"), "{v}");
        let d = agent_get(&ctx, &Masker::new(&[]), "main").unwrap();
        assert!(d["memory"].as_str().unwrap().starts_with(MEMORY_NOT_LOADED));
        assert_eq!(d["environment"], "default");
        super::super::decoy::ack(&ctx.home, "default").unwrap();
        // 容器不存在 (或沒有容器引擎)：同樣只回傳說明
        let v = view_agent_memory(&ctx, "default", "main").unwrap();
        assert!(v.starts_with(MEMORY_NOT_LOADED), "{v}");
        let f: AgentFile =
            serde_json::from_value(json!({"name": "main", "file": "memory", "text": v + "\nmore"})).unwrap();
        let e = agent_file(&ctx, &Masker::new(&[]), &Username::parse("uran").unwrap(), &f).unwrap_err();
        assert!(e.contains("not loaded"), "{e}");
    }

    #[test]
    fn claude_user_files_are_fixed_paths() {
        assert_eq!(claude_user_file(ClaudeUserFile::Memory), "CLAUDE.md");
        assert_eq!(claude_user_file(ClaudeUserFile::Settings), "settings.json");
        assert_eq!(claude_user_file(ClaudeUserFile::Statusline), "hooks/statusline.sh");
    }

    #[test]
    fn claude_user_tree_adds_replaces_and_removes_the_status_line() {
        let f = |n: &str, d: &str| (n.to_string(), d.as_bytes().to_vec());
        let base = vec![f("CLAUDE.md", "m"), f("settings.json", "{}"), f("rules/a.md", "a")];
        let added = claude_user_tree(&base, ClaudeUserFile::Statusline, "echo hi\n").unwrap();
        assert_eq!(
            added,
            [
                f("CLAUDE.md", "m"),
                f("hooks/statusline.sh", "echo hi\n"),
                f("rules/a.md", "a"),
                f("settings.json", "{}")
            ]
        );
        // 新增 hooks/ 的檔案是 risky (需確認)
        assert!(!crate::claude::risky_changes(&base, &added).is_empty());
        let replaced = claude_user_tree(&added, ClaudeUserFile::Statusline, "echo x").unwrap();
        assert_eq!(replaced[1], f("hooks/statusline.sh", "echo x"));
        // 空白 = 移除；不存在時不變
        for blank in ["", " \n\t"] {
            let removed = claude_user_tree(&added, ClaudeUserFile::Statusline, blank).unwrap();
            assert!(removed.iter().all(|(n, _)| n != "hooks/statusline.sh"), "{blank:?}");
            assert_eq!(removed.len(), 3);
            assert_eq!(
                claude_user_tree(&base, ClaudeUserFile::Statusline, blank)
                    .unwrap()
                    .len(),
                3
            );
        }
        // memory、settings 不因空白而移除
        let empty = claude_user_tree(&base, ClaudeUserFile::Memory, "").unwrap();
        assert_eq!(empty[0], f("CLAUDE.md", ""));
        // 檔案數上限 (settings.json、CLAUDE.md 以外 MAX_FILES 個)：已滿時不能新增，取代仍可
        let mut full = vec![f("CLAUDE.md", ""), f("settings.json", "{}")];
        full.extend((0..crate::claude::MAX_FILES).map(|i| f(&format!("rules/{i}.md"), "x")));
        assert!(claude_user_tree(&full, ClaudeUserFile::Statusline, "echo").is_err());
        full.pop();
        let at_max = claude_user_tree(&full, ClaudeUserFile::Statusline, "echo").unwrap();
        assert!(claude_user_tree(&at_max, ClaudeUserFile::Statusline, "echo 2").is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn status_line_script_is_written_in_place_and_never_follows_links() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("claude");
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("hooks/statusline.sh");
        // 空白且不存在：不建立任何東西
        write_statusline(&dir, " ").unwrap();
        assert!(!dir.join("hooks").exists());
        write_statusline(&dir, "echo a").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "echo a");
        write_statusline(&dir, "echo bb").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "echo bb");
        write_statusline(&dir, "\n").unwrap();
        assert!(!path.exists());
        // symlink：不寫、不刪 (指向的檔案不變)
        let target = t.path().join("target");
        std::fs::write(&target, "keep").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(write_statusline(&dir, "echo evil").is_err());
        assert!(write_statusline(&dir, "").is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
        assert!(std::fs::symlink_metadata(&path).unwrap().file_type().is_symlink());
        std::fs::remove_file(&path).unwrap();
        // hard link：不覆寫
        std::fs::hard_link(&target, &path).unwrap();
        assert!(write_statusline(&dir, "echo evil").is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
        std::fs::remove_file(&path).unwrap();
        // 目錄：不刪
        std::fs::create_dir(&path).unwrap();
        assert!(write_statusline(&dir, "").is_err());
        assert!(path.is_dir());
        std::fs::remove_dir(&path).unwrap();
        // hooks 本身是 symlink：拒絕 (不寫到別處)
        std::fs::remove_dir(dir.join("hooks")).unwrap();
        let other = t.path().join("other");
        std::fs::create_dir(&other).unwrap();
        std::os::unix::fs::symlink(&other, dir.join("hooks")).unwrap();
        assert!(write_statusline(&dir, "echo evil").is_err());
        assert!(!other.join("statusline.sh").exists());
    }

    #[test]
    fn listening_ports_come_from_listen_rows_only() {
        let text = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
           0: 00000000:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 1\n\
           1: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 2\n\
           2: 0100007F:1F90 0100007F:9C40 01 00000000:00000000 00:00000000 00000000  1000        0 3\n\
           0: 00000000000000000000000000000000:0BB8 00000000000000000000000000000000:0000 0A 0 0 0 0 0 0\n\
           x: garbage\n";
        // 3000 (0BB8) 重複、8080 (1F90)；ESTABLISHED (01) 不算
        assert_eq!(listening(text), [3000, 8080]);
        assert!(listening("").is_empty());
    }

    #[test]
    fn agent_names_skip_history_only_names() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // auto-1 只出現在任務歷史 → 不列；removed 還有 claim 中的任務 → 列
        let names = agent_names(
            s(&["dev", "amend"]).into_iter(),
            s(&["dev"]).into_iter(),
            s(&["removed", "dev"]).into_iter(),
        );
        assert_eq!(names, s(&["amend", "dev", "removed"]));
    }

    #[test]
    fn run_view_passes_only_valid_session_ids() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_at(&dir.path().join("tasks.db"), None).unwrap();
        let mask = Masker::new(&[]);
        let id = store.add("t", "", "cli").unwrap();
        for (session, want) in [
            ("3f9a2c71d04be58e", "3f9a2c71d04be58e"),
            ("3F9A2C71D04BE58E", ""),
            ("3f9a2c71d04be58", ""),
            ("3f9a2c71d04be58e0", ""),
            ("3f9a2c71d04be5\u{e9}", ""),
            ("../../etc/passwd", ""),
            ("", ""),
        ] {
            let run = store.auto_run_start("dev", id, session).unwrap();
            let r = store
                .auto_runs(false, 1000)
                .unwrap()
                .into_iter()
                .find(|r| r.run_id == run)
                .unwrap();
            assert_eq!(run_view(&store, &r, &mask, "").session, want, "{session}");
        }
    }
}

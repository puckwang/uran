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
    AgentDetail, AgentFile, AgentFileKind, AgentFileSaved, AgentSave, AutoActive, AutoAgentView, AutoRunView,
    AutoStatusView, AutoWaiting, ClaudeItem, ClaudeSaved, ClaudeSet, ClaudeUserFile, ClaudeView, DbForwardStart,
    DispatchResult, Dispatched, EnvironmentSave, EnvironmentView, FinishedView, ForwardStart, ForwardStop, ForwardView,
    ListeningPort, MAX_FINISHED, MAX_RUN_SLOT, MirrorView, Rename, RunUsage, Sha256Hex, TaskDispatch, TaskMr,
    TaskOrigin, TaskTransfer,
};
use uran_web_proto::wire::AgentView;

use super::web::{Masker, OpResult, audit_first, fresh, id_i64, internal, load_cfg, to_value, write_lock};
use super::{Context, agent, envs, services, task_run};
use crate::agents::{self, EnvironmentConfig, Inherit};
use crate::config::Config;
use crate::error::Error;
use crate::tasks::{Claimant, Status, Store, Task};
use crate::{process, time};

fn safe(e: Error) -> String {
    crate::sanitize::terminal_safe(&e.0)
}

/// 設定存檔 (已持有 [`write_lock`])、重寫 `build/`，重建執行中的 egress 與 portia (Environment 的白名單)
pub(super) fn save_config(ctx: &Context, cfg: Config, rebuild: bool) -> std::result::Result<Context, String> {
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
    let mut cfg = load_cfg(ctx)?;
    if cfg.agents.is_empty() && cfg.pending_migration.is_none() {
        cfg = ensure_default_agent(ctx)?;
    }
    let sessions = agent::live_session_list(&ctx.path(crate::home::STATE));
    let open = store.list(false).map_err(internal)?;
    let pending = store.approvals(false).map_err(internal)?;
    // 等配額重置的任務：claim 著但沒有 session 是正常的，不算卡住
    let waiting: Vec<(String, i64)> = store
        .quota_waits_pending()
        .map_err(internal)?
        .into_iter()
        .filter_map(|w| Some((w.agent, w.task_id?)))
        .collect();
    let names = agent_names(
        cfg.agents.keys().cloned(),
        sessions.iter().map(|s| s.agent.clone()),
        open.iter()
            .filter(|t| t.status == Status::Claimed)
            .filter_map(|t| t.claimed_by.clone())
            .chain(pending.iter().map(|a| a.agent.clone())),
    );
    let views: Vec<AgentView> = names
        .iter()
        .take(super::web::LIST_MAX)
        .map(|name| {
            let task = open
                .iter()
                .find(|t| t.claimed_by.as_deref() == Some(name.as_str()) && t.status == Status::Claimed);
            let mine = sessions.iter().filter(|s| &s.agent == name).count();
            let entry = cfg.agents.get(name);
            // claim 中的任務但沒有執行中的 session：程序已結束 (關閉)，標出卡住的任務 ([`claimed_state`])。
            // clone、push 建立的 repo 任務只是持有 repo (session 結束後仍保留)，不算卡住
            let work = open.iter().find(|t| {
                t.claimed_by.as_deref() == Some(name.as_str())
                    && t.status == Status::Claimed
                    && !holds_repo_only(t)
                    && claimed_state(store, &sessions, t).is_ok_and(|(s, _)| s == "stuck")
                    && !waiting.iter().any(|(a, id)| a == name && *id == t.id)
            });
            let (state, stuck) = if pending
                .iter()
                .any(|a| a.agent == *name && !super::with_parent::holds_approval(a.id))
            {
                ("waiting", None)
            } else if task.is_some() && mine > 0 {
                ("working", None)
            } else if mine > 0 {
                ("session", None)
            } else {
                ("off", work.map(|t| t.id as u64))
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
                sessions: mine as u32,
                stuck_task: stuck,
                configured: cfg.agents.contains_key(name),
                icon: entry.and_then(|a| a.icon.clone()),
                color: entry.and_then(|a| a.color.clone()),
                icon_only: entry.is_some_and(|a| a.icon_only),
                modes: entry.map(|a| a.modes.clone()).unwrap_or_default(),
                coordinates: entry
                    .map(|a| a.coordinates.iter().map(|n| mask.field(n)).collect())
                    .unwrap_or_default(),
                thread_depth: entry.map_or(1, |a| a.thread_depth),
                effort: entry.and_then(|a| a.effort.clone()),
                remote: entry.filter(|a| a.remote).map(|_| match cfg.agent.remote_control {
                    true => super::remote::view(ctx, store, mask, name),
                    false => super::remote::switched_off(),
                }),
            }
        })
        .collect();
    to_value(views)
}

/// 沒有任何 Agent 時建立 `default` ([`agent::add_default_agent`])：先寫稽核 (寫不進去就不建立)，回傳存檔後的設定
fn ensure_default_agent(ctx: &Context) -> std::result::Result<Config, String> {
    let (_g, _lock, cfg) = write_lock(ctx)?;
    let mut next = cfg.clone();
    // 設定本身有錯 (例如手動改壞的 apt_packages) 時不建立，列表照常
    if !agent::add_default_agent(&mut next) || next.check_savable().is_err() {
        return Ok(cfg);
    }
    let cfg = next;
    audit_first(ctx, "settings_changed", None, agent::default_agent_audit())?;
    let fresh = save_config(ctx, cfg, false)?;
    crate::claude::ensure_agent_settings(&ctx.home, agent::DEFAULT_AGENT).map_err(safe)?;
    Ok(fresh.cfg)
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
    let memory = mask.editable(&view_agent_memory(ctx, &a.environment, name).map_err(safe)?);
    let settings = mask.editable(&settings);
    to_value(AgentDetail {
        name: name.to_string(),
        environment: a.environment.clone(),
        model: a.model.as_deref().map(|m| mask.field(m)),
        permission_mode: a.permission_mode.clone(),
        coordinates: a.coordinates.iter().map(|n| mask.field(n)).collect(),
        handoff_to: a.handoff_to.iter().map(|n| mask.field(n)).collect(),
        mcp: a.mcp.clone(),
        modes: a.modes.clone(),
        thread_depth: a.thread_depth,
        effort: a.effort.clone(),
        approves: crate::permits::listed_approves(&a),
        conduct: a.conduct.clone(),
        icon: a.icon.clone(),
        color: a.color.clone(),
        icon_only: a.icon_only,
        parallel: a.parallel,
        compact: a.compact,
        disabled_tools: a.disabled_tools.clone(),
        compact_tokens: a.compact_tokens,
        context_1m: a.context_1m,
        subagent_model: a.subagent_model.as_deref().map(|m| mask.field(m)),
        read_gate: a.read_gate,
        pending_approvals: a.pending_approvals,
        pending_per_action: a.pending_per_action,
        notify: a.notify,
        confirm_later: a.confirm_later,
        retro: a.retro,
        learn_flows: a.learn_flows,
        tune_self: a.tune_self,
        propose_setting: a.propose_setting,
        draft_issue: a.draft_issue,
        request_learn_mode: a.request_learn_mode,
        uran_skill: a.uran_skill,
        browse: a.browse,
        lessons: super::improve::views(ctx, mask, name).map_err(internal)?,
        quota_resume: a.quota_resume.clone(),
        files: files_view(ctx, mask, name, &a),
        remote: a.remote,
        memory_sha256: crate::assets::sha256_hex(memory.as_bytes()),
        settings_sha256: crate::assets::sha256_hex(settings.as_bytes()),
        memory,
        settings,
        usage: usage_view(ctx, mask, name).unwrap_or_default(),
    })
}

/// 只有容器引擎在虛擬機裡執行的 macOS 需要選；別處仍在 volume 時也顯示，才看得到與搬回
fn files_view(
    ctx: &Context,
    mask: &Masker,
    name: &str,
    a: &agents::AgentEntry,
) -> Option<uran_web_proto::agents::FilesView> {
    let (now, problem) = super::vm_files::now(&ctx.home, name);
    let (want, now) = (a.files.into(), uran_web_proto::agents::FilesAt::from(now));
    let none = uran_web_proto::agents::FilesAt::Mac;
    (cfg!(target_os = "macos") || want != none || now != none).then(|| uran_web_proto::agents::FilesView {
        want,
        now,
        // 使用者改回原來的位置後，上次的原因不再有用
        problem: problem.filter(|_| want != now).map(|p| mask.field(&p)),
    })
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
                cost_micro_usd: crate::tasks::micro_usd(t.cost_usd),
            })
            .collect(),
        last_ms: u.last_ms,
        hook_warning,
    })
}

pub(super) fn agent_save(ctx: &Context, actor: &Username, a: &AgentSave) -> OpResult {
    let (_g, _lock, mut cfg) = write_lock(ctx)?;
    let name = a.name.as_str().to_string();
    let from = cfg
        .agents
        .get(&name)
        .map_or(agents::DEFAULT_ENV.to_string(), |x| x.environment.clone());
    // 移到網域或套件較多的 Environment 是放寬 (WebUI 的確認對話框即為 --yes；稽核記 loosening)
    let loosening = envs::moving_loosens(&cfg, &from, a.environment.as_str());
    // 新建時以預設值為 before，與既有 Agent 的格式相同
    let snapshot =
        |cfg: &Config| serde_json::to_value(cfg.agents.get(&name).cloned().unwrap_or_default()).unwrap_or_default();
    let before = snapshot(&cfg);
    let entry = cfg.agents.entry(name.clone()).or_default();
    entry.move_to(a.environment.as_str());
    entry.model = a.model.as_ref().map(|m| m.as_str().to_string());
    entry.permission_mode = a.permission_mode.as_ref().map(|m| m.as_str().to_string());
    let modes_before = cfg.agents.get(&name).cloned().unwrap_or_default();
    let disabled_before = cfg
        .agents
        .get(&name)
        .map(|e| e.disabled_tools.clone())
        .unwrap_or_default();
    if let Some(entry) = cfg.agents.get_mut(&name) {
        entry.coordinates = a.coordinates.items().to_vec();
        if let Some(h) = &a.handoff_to {
            entry.handoff_to = h.items().to_vec();
        }
        if let Some(m) = &a.mcp {
            entry.mcp = m.items().to_vec();
        }
        // 省略的工作模式、層數、effort 保留原值 (WebUI 只在改過時送)
        if let Some(m) = &a.modes {
            entry.modes = m.items().to_vec();
        }
        if let Some(d) = a.thread_depth {
            entry.thread_depth = d.get();
        }
        if let Some(e) = &a.effort {
            entry.effort = e.as_ref().map(|e| e.as_str().to_string());
        }
        if let Some(l) = &a.approves {
            entry.approves = Some(l.items().to_vec());
        }
        if let Some(c) = &a.conduct {
            entry.conduct = c.clone();
        }
        entry.icon = a.icon.as_ref().map(|i| i.as_str().to_string());
        if let Some(c) = &a.color {
            entry.color = c.as_ref().map(|c| c.as_str().to_string());
        }
        if let Some(on) = a.icon_only {
            entry.icon_only = on;
        }
        entry.parallel = a.parallel.get();
        entry.compact = a.compact.map(|c| c.get());
        entry.disabled_tools = a.disabled_tools.clone().into_inner();
        entry.compact_tokens = a.compact_tokens.map(|c| c.get());
        entry.context_1m = a.context_1m;
        entry.subagent_model = a.subagent_model.as_ref().map(|m| m.as_str().to_string());
        entry.read_gate = a.read_gate.map(|g| g.get());
        if let Some(n) = a.pending_approvals {
            entry.pending_approvals = n.map(|n| n.get());
        }
        if let Some(n) = a.pending_per_action {
            entry.pending_per_action = n.map(|n| n.get());
        }
        if let Some(n) = a.notify {
            entry.notify = n;
        }
        if let Some(on) = a.confirm_later {
            entry.confirm_later = on;
        }
        for (new, to) in [
            (a.retro, &mut entry.retro),
            (a.learn_flows, &mut entry.learn_flows),
            (a.tune_self, &mut entry.tune_self),
            (a.propose_setting, &mut entry.propose_setting),
            (a.draft_issue, &mut entry.draft_issue),
            (a.request_learn_mode, &mut entry.request_learn_mode),
            (a.uran_skill, &mut entry.uran_skill),
            (a.browse, &mut entry.browse),
        ] {
            *to = new.unwrap_or(*to);
        }
        if let Some(q) = a.quota_resume {
            entry.quota_resume = q.map(|q| q.as_str().to_string());
        }
        if let Some(at) = a.files {
            entry.files = at.into();
        }
        if let Some(on) = a.remote {
            entry.remote = on;
        }
    }
    // 開指揮或任務佇列、多了可指揮的 Agent (含改成 *)、Thread 層數變大是放寬：它的對話可以讓那個 Agent 執行回合
    // (docs/web/threads.md)。重新打開關掉的內建 tool、多了代你核准的請求、提高等待中的核准上限、重新允許發瀏覽器通知也是放寬 (稽核記 loosening)
    let approves_before = crate::permits::listed_approves(&modes_before);
    let loosening = loosening
        || modes_before.modes_loosen(&cfg.agents[&name])
        || modes_before.pending_loosens(&cfg.agents[&name])
        || modes_before.handoff_loosens(&cfg.agents[&name])
        || modes_before.mcp_loosens(&cfg.agents[&name])
        || (!modes_before.notifies() && cfg.agents[&name].notifies())
        || crate::permits::listed_approves(&cfg.agents[&name])
            .iter()
            .any(|n| !approves_before.contains(n))
        || disabled_before
            .iter()
            .any(|t| !cfg.agents[&name].disabled_tools.contains(t))
        // 改成配額重置後自動續跑：core 會自己開回合
        || modes_before.quota_resume_loosens(&cfg.agents[&name])
        // 開啟遠端控制：claude.ai 帳號可從別的裝置操作這個 Agent
        || modes_before.remote_loosens(&cfg.agents[&name]);
    let after = snapshot(&cfg);
    // permission mode 改成較寬鬆的 (acceptEdits、auto) 是放寬
    let mode_before = before
        .get("permission_mode")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let loosening = loosening
        || agents::permission_mode_rank(a.permission_mode.as_ref().map(|m| m.as_str()))
            > agents::permission_mode_rank(mode_before.as_deref());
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

/// Agent 經 MCP 的 `tune_self` 調整自己的一個低風險設定 ([`super::self_tune::TUNABLE`])：
/// 請求要來自這個 Agent 的 Environment (同一個容器內的其他 Agent 仍可冒用，見 docs/security.md)。
/// 先寫稽核 (`via: mcp`)，再存檔；值沒有改變時都不寫。回傳 (調整前, 調整後)
pub(super) fn agent_self_set(
    ctx: &Context,
    agent: &str,
    source: Option<&str>,
    setting: &str,
    value: &Value,
    reason: &str,
) -> std::result::Result<(Value, Value), String> {
    let (_g, _lock, mut cfg) = write_lock(ctx)?;
    if let Some(why) = super::host_follow::refusal(&cfg) {
        return Err(why);
    }
    let environments = cfg.environments.clone();
    let entry = cfg
        .agents
        .get_mut(agent)
        .ok_or_else(|| format!("{agent} is not a configured agent"))?;
    let want = agents::ip_of(&environments, &entry.environment);
    if want.is_none() || source != want.as_deref() {
        return Err("tune_self only works from your own Environment".into());
    }
    let before = super::self_tune::current(entry, setting);
    super::self_tune::apply(entry, setting, value).map_err(safe)?;
    let after = super::self_tune::current(entry, setting);
    if before == after {
        return Ok((before, after));
    }
    cfg.check().map_err(safe)?;
    crate::audit::Audit::open_host(&ctx.home.root)
        .and_then(|a| {
            a.try_record(
                "settings_changed",
                json!({"key": format!("agents.{agent}.{setting}"), "op": "set", "before": before, "value": after,
                       "loosening": false, "via": "mcp", "agent": agent, "reason": reason}),
            )
        })
        .map_err(|e| {
            dlog!("audit: {}", safe(e));
            "the audit log cannot be written, so the change was refused".to_string()
        })?;
    save_config(ctx, cfg, false)?;
    crate::claude::ensure_agent_settings(&ctx.home, agent).map_err(safe)?;
    Ok((before, after))
}

pub(super) fn agent_file(ctx: &Context, mask: &Masker, actor: &Username, a: &AgentFile) -> OpResult {
    let name = a.name.as_str();
    let cfg = load_cfg(ctx)?;
    let entry = cfg.agents.get(name).ok_or_else(|| format!("no agent {name}"))?;
    match a.file {
        AgentFileKind::Settings => {
            crate::claude::check_agent_settings(a.text.as_str()).map_err(safe)?;
            let old = crate::claude::read_agent_settings(&ctx.home, name).map_err(safe)?;
            unchanged_since(mask, &old, a)?;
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
            unchanged_since(mask, &old, a)?;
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
    file_saved(mask, a.text.as_str())
}

/// 存好的內容在頁面上的樣子與 SHA-256 (同 `agents.get` 的 `memory`、`memory_sha256`)：頁面接著存時的 `base`
fn file_saved(mask: &Masker, text: &str) -> OpResult {
    let text = mask.editable(text);
    to_value(AgentFileSaved {
        sha256: Sha256Hex::parse(&crate::assets::sha256_hex(text.as_bytes())).map_err(|e| e.to_string())?,
        text,
    })
}

/// 檔案從開頁 (`agents.get`) 之後沒被改過：比對當時顯示的 (遮蔽後的) 內容的 SHA-256。
/// 不相符 (Agent 或 CLI 改了檔案、秘密改變) 時拒絕，不蓋掉別人的修改 (不寫稽核)
fn unchanged_since(mask: &Masker, current: &str, a: &AgentFile) -> std::result::Result<(), String> {
    if crate::assets::sha256_hex(mask.editable(current).as_bytes()) == a.base.as_str() {
        Ok(())
    } else {
        Err(
            "the file was changed after the page was loaded (for example by the agent); \
             reload the page and apply your edits again"
                .into(),
        )
    }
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

pub(super) fn read_agent_memory(ctx: &Context, env: &str, name: &str) -> crate::error::Result<String> {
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

pub(super) fn write_agent_memory(ctx: &Context, env: &str, name: &str, text: &str) -> crate::error::Result<()> {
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
    let installed = super::env_components::installed(&ctx.home);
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
            forwards: e.plain_forwards().collect(),
            ssh: crate::ssh::views(&cfg, &ctx.home, &name),
            secrets: super::env_secrets::views(&ctx.home, &name, &e, mask),
            secret_files: super::env_secret_files::views(&ctx.home, &e, mask),
            mcp: super::env_mcp::views(&cfg, &name, &e, mask),
            settings: mask.editable(&crate::env_claude::read_settings(&ctx.home, &name).unwrap_or_default()),
            claude_edit: claude_edit_view(ctx, mask, &name),
            container: match &running {
                Some(r) if r.iter().any(|s| *s == agents::service(&name)) => "running",
                Some(_) => "stopped",
                None => "unknown",
            }
            .into(),
            components: e
                .components
                .iter()
                .map(|t| {
                    let i = installed.get(t);
                    uran_web_proto::agents::ComponentView {
                        component: t.clone(),
                        version: i.map(|i| i.version.clone()),
                        digest: i.map(|i| i.digest.clone()),
                        installed_ms: i.map(|i| i.installed_ms),
                    }
                })
                .collect(),
            components_job: super::env_components::job(&name).map(|j| uran_web_proto::agents::ComponentsJobView {
                components: j.components,
                error: j.error.map(|e| mask.field(&e)),
            }),
            crates_io: super::env_components::crates_allowed(&cfg, &e),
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
pub(super) fn env_risky(old: &str, new: &str) -> Vec<String> {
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
    if crate::env_claude::load_strict(&ctx.home)
        .map_err(safe)?
        .envs
        .contains_key(env)
    {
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
        crate::env_claude::check_on(&ctx.home, env, u64::from(a.minutes)).map_err(safe)?;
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
        crate::env_claude::check_off(&ctx.home, env).map_err(safe)?;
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
    crate::env_claude::check_decide(&ctx.home, env, a.apply).map_err(safe)?;
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        envs::review_audit(&ctx.home, env, a.apply).map_err(safe)?,
    )?;
    crate::env_claude::decide(&ctx.home, env, a.apply).map_err(safe)?;
    Ok(json!({}))
}

/// 環境元件改成 `a.components`：檢查後在背景安裝，全部成功才寫進設定
pub(super) fn env_components_set(
    ctx: &Context,
    actor: &Username,
    a: &uran_web_proto::agents::EnvComponentsSet,
) -> OpResult {
    let env = a.name.as_str();
    let cfg = load_cfg(ctx)?;
    if cfg.pending_migration.is_some() {
        return Err("settings.toml needs a confirmed migration first; run `uran config migrate --yes`".into());
    }
    let Some(e) = agents::environment(&cfg.environments, env) else {
        return Err(format!("no environment {env}"));
    };
    const CHANGED: &str = "the components of this environment changed; reload and try again";
    if e.components != a.from.items() {
        return Err(CHANGED.into());
    }
    let wanted = uran_web_proto::parse_components(a.components.items())?;
    if a.crates_io && !wanted.iter().any(|t| t.kind == uran_web_proto::ComponentKind::Rust) {
        return Err("crates_io goes with a rust version".into());
    }
    audit_first(
        ctx,
        "env_components_request",
        Some(actor),
        json!({"environment": env, "value": a.components.items(), "update": a.update, "crates_io": a.crates_io,
               "allow_recent": a.allow_recent}),
    )?;
    let opts = super::env_components::Options {
        update: a.update,
        allow_recent: a.allow_recent,
        crates_io: a.crates_io,
    };
    let (from, components) = (a.from.items().to_vec(), a.components.items().to_vec());
    let (target, extra) = (
        env.to_string(),
        json!({"via": super::web::via(), "actor": actor.as_str()}),
    );
    let started = super::env_components::spawn(ctx, env, components.clone(), move |ctx| {
        let change = |now: &[String]| {
            if now == from {
                Ok(components)
            } else {
                Err(crate::error::Error::new(CHANGED))
            }
        };
        super::env_components::set_components(ctx, &target, change, opts, extra, || Ok(true))
            .map(|_| ())
            .map_err(Into::into)
    });
    if started {
        Ok(json!({}))
    } else {
        Err("another installation is running for this environment; wait for it to finish".into())
    }
}

pub(super) fn env_component_versions(ctx: &Context, kind: uran_web_proto::ComponentKind) -> OpResult {
    let items = super::env_components::versions(ctx, kind).map_err(safe)?;
    to_value(uran_web_proto::agents::ComponentList { items })
}

pub(super) fn env_components_check(ctx: &Context, env: &str) -> OpResult {
    let cfg = load_cfg(ctx)?;
    let Some(e) = agents::environment(&cfg.environments, env) else {
        return Err(format!("no environment {env}"));
    };
    let items = super::env_components::outdated(ctx, &e.components).map_err(safe)?;
    to_value(uran_web_proto::agents::ComponentList { items })
}

/// 「套用」後還有 session 的 Environment：daemon 在 session 結束後重建 (daemon 的記憶體；重啟即忘記，畫面會再顯示)
static APPLY_PENDING: Mutex<std::collections::BTreeSet<String>> = Mutex::new(std::collections::BTreeSet::new());
/// [`apply_after_sessions`] 查不到 (例如容器引擎剛啟動)：下一輪再查
static RESCAN: AtomicBool = AtomicBool::new(false);

/// 系統頁的「套用」：設定已改變的 Environment 容器，沒有 session 的立即重建，有 session 的等它們結束
pub(super) fn system_apply(ctx: &Context, actor: &Username) -> OpResult {
    let outdated = services::outdated_environments(ctx).map_err(safe)?;
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "containers", "op": "apply", "environments": outdated.iter().map(|o| o.environment.clone()).collect::<Vec<_>>()}),
    )?;
    let cfg = load_cfg(ctx)?;
    let fresh = super::web::fresh(ctx, cfg);
    to_value(apply_outdated(outdated, |env| {
        services::recreate_environment(&fresh, env)
    }))
}

/// 逐一重建；一個失敗時繼續其他的，最後一起回報。`recreate` 回 `false`：剛有 session 開始，等它結束
fn apply_outdated(
    outdated: Vec<uran_web_proto::admin::OutdatedEnv>,
    recreate: impl Fn(&str) -> crate::error::Result<bool>,
) -> uran_web_proto::admin::ApplyResult {
    let mut out = uran_web_proto::admin::ApplyResult {
        applied: Vec::new(),
        waiting: Vec::new(),
        failed: Vec::new(),
    };
    for o in outdated {
        let done = if o.sessions > 0 {
            Ok(false)
        } else {
            recreate(&o.environment)
        };
        match done {
            Ok(true) => out.applied.push(o.environment),
            Ok(false) => {
                APPLY_PENDING
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(o.environment.clone());
                out.waiting.push(o.environment);
            }
            Err(e) => {
                let reason = safe(e);
                dlog!("environment {}: not recreated: {reason}", o.environment);
                out.failed.push(uran_web_proto::admin::ApplyFailure {
                    environment: o.environment,
                    reason,
                });
            }
        }
    }
    out
}

/// 重啟後：還沒套用設定的 Environment (有 session 而沿用舊容器) 交給 [`apply_pending`]；其他的不必等
pub fn apply_after_sessions(ctx: &Context) {
    RESCAN.store(false, Ordering::Relaxed);
    match services::outdated_environments(ctx) {
        Ok(list) => APPLY_PENDING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend(list.into_iter().map(|o| o.environment)),
        Err(e) => {
            RESCAN.store(true, Ordering::Relaxed);
            dlog!("environments with old settings: {}", safe(e));
        }
    }
}

/// daemon 每 30 秒：「套用」時還有 session 的 Environment，session 結束後重建
pub fn apply_pending(ctx: &Context) {
    if RESCAN.load(Ordering::Relaxed) {
        apply_after_sessions(ctx);
    }
    let pending: Vec<String> = APPLY_PENDING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .cloned()
        .collect();
    if pending.is_empty() {
        return;
    }
    // 查不到時保留等待，下一輪再試 (不當成已經重建)
    let Ok(outdated) = services::outdated_environments(ctx) else {
        return;
    };
    let Ok(cfg) = crate::config::Config::load_readonly(&ctx.home) else {
        return;
    };
    let fresh = super::web::fresh(ctx, cfg);
    for env in pending {
        match outdated.iter().find(|o| o.environment == env) {
            None => {
                APPLY_PENDING.lock().unwrap_or_else(|e| e.into_inner()).remove(&env);
            }
            Some(o) if o.sessions == 0 => match services::recreate_environment(&fresh, &env) {
                Ok(false) => {}
                Ok(true) => {
                    dlog!("environment {env}: recreated after its sessions ended");
                    APPLY_PENDING.lock().unwrap_or_else(|e| e.into_inner()).remove(&env);
                }
                Err(e) => dlog!("environment {env}: not recreated, will retry: {}", safe(e)),
            },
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
    let old = agents::environment(&cfg.environments, &name).cloned();
    // 新增：不覆寫同名的 Environment (設定與 CLAUDE.md)
    if a.create && old.is_some() {
        return Err("name: already exists".into());
    }
    // 省略時不動 CLAUDE.md (既有的在 Claude 設定編輯，不以頁面載入時的內容蓋掉)
    let memory = a.memory.as_ref().map(|m| m.as_str());
    if let Some(m) = memory {
        mask.check_edit(
            &crate::claude::read_environment_memory(&ctx.home, &name).unwrap_or_default(),
            m,
        )?;
    }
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
        components: Vec::new(),
        secrets: Default::default(),
        secrets_paused: Default::default(),
        secret_files: Default::default(),
        mcp: Default::default(),
    };
    let mut new = new;
    // 永久轉送、環境元件、secret、機密檔案與 MCP Server 不在這個表單 (各有自己的操作)：沿用
    new.forwards = old.as_ref().map(|o| o.forwards.clone()).unwrap_or_default();
    new.components = old.as_ref().map(|o| o.components.clone()).unwrap_or_default();
    new.secrets = old.as_ref().map(|o| o.secrets.clone()).unwrap_or_default();
    new.secrets_paused = old.as_ref().map(|o| o.secrets_paused.clone()).unwrap_or_default();
    new.secret_files = old.as_ref().map(|o| o.secret_files.clone()).unwrap_or_default();
    new.mcp = old.as_ref().map(|o| o.mcp.clone()).unwrap_or_default();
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
    if old.is_none() {
        super::uploads::clear(&ctx.home, new.slot).map_err(safe)?;
        super::env_secret_files::clear(&ctx.home, new.slot).map_err(safe)?;
    }
    let loosening = old.as_ref().is_none_or(|o| envs::loosened(&cfg, o, &new));
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": format!("environments.{name}"), "op": if old.is_some() { "set" } else { "add" },
               "value": serde_json::to_value(&new).unwrap_or_default(), "loosening": loosening,
               "memory_sha256": memory.map(|m| crate::assets::sha256_hex(m.as_bytes()))}),
    )?;
    cfg.environments.insert(name.clone(), new);
    if let Some(m) = memory {
        crate::claude::write_environment_memory(&ctx.home, &name, m).map_err(safe)?;
    }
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
    let saved = save_config(ctx, cfg, true);
    if saved.is_err() && super::envs::still_configured(&ctx.home, old) {
        super::envs::revert_rename(&ctx.home, old, new);
        return saved.map(|_| json!({}));
    }
    super::envs::finish_rename(&ctx.home, &store, old, new);
    rename_forwards(old, new);
    saved.map(|_| json!({}))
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
    let saved = save_config(ctx, cfg, true);
    super::envs::finish_removal(&ctx.home, name);
    if saved.is_ok() || !super::envs::still_configured(&ctx.home, name) {
        stop_forwards_of(name);
    }
    saved.map(|_| json!({}))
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
            cache_read_tokens: u.cache_read_tokens,
            cache_creation_tokens: u.cache_creation_tokens,
            cost_micro_usd: crate::tasks::micro_usd(u.cost_usd),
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

/// 完成序列：最近結束的任務 (不論由誰完成)，加上沒有結束任務的 Auto 執行 (重新排入、daemon 停止)。
/// 來源：任務在某次 Auto 執行 (含立即開始) 期間結束的為 `auto`，有對話處理過的為 `chat`，其他為 `session`
fn finished(
    store: &Store,
    runs: &[crate::tasks::AutoRun],
    mask: &Masker,
    gitlab_url: &str,
) -> Result<Vec<FinishedView>, String> {
    let mut out: Vec<FinishedView> = Vec::new();
    for e in store.ended_tasks(MAX_FINISHED).map_err(internal)? {
        let (t, ended_ms) = (e.task, e.ended_ms);
        let run = e
            .last_run
            .filter(|r| r.started_ms <= ended_ms && r.ended_ms.is_none_or(|x| x >= ended_ms));
        let source = if run.is_some() {
            "auto"
        } else if e.has_chat {
            "chat"
        } else {
            "session"
        };
        out.push(FinishedView {
            task_id: t.id.max(0) as u64,
            title: Some(mask.field(&t.title)),
            agent: t
                .claimed_by
                .as_deref()
                .or(run.as_ref().map(|r| r.agent.as_str()))
                .map(|a| mask.field(a)),
            status: t.status.as_str().to_string(),
            result: t.result.as_deref().map(|x| mask.text(x, 1000)),
            ended_ms,
            source: source.into(),
            origin: Some(task_origin(&t, gitlab_url, mask)),
            // 結果與任務的相同，不重複送 (回覆有大小上限)
            run: run.as_ref().map(|r| AutoRunView {
                result: None,
                ..run_view(store, r, mask, gitlab_url)
            }),
        });
    }
    // 執行結束了、任務沒有結束 (結果不是 done、failed、cancelled 開頭)
    for r in runs {
        let (Some(ended_ms), Some(result)) = (r.ended_ms, r.result.as_deref()) else {
            continue;
        };
        let head = result.split(':').next().unwrap_or_default();
        if ["done", "failed", "cancelled"].contains(&head) {
            continue;
        }
        let view = run_view(store, r, mask, gitlab_url);
        out.push(FinishedView {
            task_id: view.task_id,
            title: view.task_title.clone(),
            agent: Some(view.agent.clone()),
            status: if head == "queued" {
                "queued".into()
            } else {
                "stopped".into()
            },
            result: view.result.clone(),
            ended_ms,
            source: "auto".into(),
            origin: view.origin.clone(),
            run: Some(view),
        });
    }
    out.sort_by_key(|f| std::cmp::Reverse(f.ended_ms));
    out.truncate(MAX_FINISHED);
    Ok(out)
}

/// 處理中但沒有任務回合的任務 (`in_run`：有任務回合的任務) 與總數：Thread 的任務一建立就是 `claimed`，不經過等待中；
/// 在對話或 `uran agent` 的 session 中接手的也沒有任務回合
fn active_tasks(
    ctx: &Context,
    store: &Store,
    open: &[Task],
    in_run: &std::collections::HashSet<i64>,
    mask: &Masker,
    gitlab_url: &str,
) -> Result<(Vec<AutoActive>, u64), String> {
    let all: Vec<&Task> = open
        .iter()
        .filter(|t| t.status == Status::Claimed && !holds_repo_only(t) && !in_run.contains(&t.id))
        .collect();
    let sessions = agent::live_session_list(&ctx.path(crate::home::STATE));
    // 等配額重置後續跑的任務 (同一個 Agent 的等待)：claim 著沒有 session 是正常的，顯示為 `quota` (不算卡住)
    let waits = store.quota_waits_pending().map_err(internal)?;
    let mut out = Vec::new();
    // 超過上限時留新的
    for t in all.iter().rev().take(uran_web_proto::agents::MAX_AUTO_ACTIVE) {
        let (state, chat_id) = match waits
            .iter()
            .find(|w| w.task_id == Some(t.id) && t.claimed_by.as_deref() == Some(w.agent.as_str()))
        {
            Some(w) => ("quota", Some(w.chat.clone())),
            None => claimed_state(store, &sessions, t).map_err(internal)?,
        };
        out.push(AutoActive {
            task_id: t.id.max(0) as u64,
            title: mask.field(&t.title),
            agent: mask.field(t.claimed_by.as_deref().unwrap_or_default()),
            state: state.into(),
            chat_id,
            origin: Some(task_origin(t, gitlab_url, mask)),
        });
    }
    Ok((out, all.len() as u64))
}

/// clone、push 自動建立的 repo 任務：只是持有 repo。Thread 的任務綁上 clone 的專案後 `ext` 也是 `repo`，仍是 Thread 的工作
fn holds_repo_only(t: &Task) -> bool {
    t.source != "thread" && t.ext.as_ref().is_some_and(|e| e.kind == "repo")
}

/// claim 中的任務 (沒有任務回合) 的狀態與處理它的對話 (Thread 或接手它的對話，還開著的)：
/// 對話兩個回合之間沒有 session，看對話的狀態；沒有對話 (或已封存) 時看接手的 session，
/// 或這個 Agent 的其他互動 session、對話 (可以接著做同一個任務；任務回合只做它自己的，不算)
fn claimed_state(
    store: &Store,
    sessions: &[agent::LiveSession],
    t: &Task,
) -> crate::error::Result<(&'static str, Option<String>)> {
    let claimant = match &t.chat_id {
        Some(id) => Some(Claimant::Chat(id.clone())),
        None => store.claimant(t.id)?,
    };
    if let Some(Claimant::Chat(id)) = &claimant {
        let chat = store
            .chat(id)?
            .filter(|c| c.state != crate::tasks::chats::State::Closed);
        match chat {
            Some(c) if c.state.resting() && store.thread_is_queued(&c.id)? => return Ok(("queued", Some(c.id))),
            Some(c) => return Ok((super::chat::shown_state(&c), Some(c.id))),
            // Thread 的任務只有那段 Thread 能做；其他的可以在別的 session 接著做
            None if t.chat_id.is_some() => return Ok(("stuck", None)),
            None => {}
        }
    }
    let live = sessions.iter().any(|s| match &claimant {
        Some(Claimant::Session(id)) if &s.id == id => true,
        _ => t.claimed_by.as_deref() == Some(s.agent.as_str()) && s.kind != agent::SessionKind::Auto.as_str(),
    });
    Ok((if live { "session" } else { "stuck" }, None))
}

/// 總覽的看板 (`auto.status`)：執行中與最近的任務回合、其他處理中的任務、等待中的任務、完成序列
pub(super) fn auto_status(ctx: &Context, store: &Store, mask: &Masker) -> OpResult {
    let cfg = load_cfg(ctx)?;
    let open = store.auto_runs(true, 200).map_err(internal)?;
    let in_run = open
        .iter()
        .filter(|r| cfg.agents.contains_key(&r.agent))
        .map(|r| r.task_id)
        .collect();
    let agents_view = cfg
        .agents
        .iter()
        .map(|(n, a)| AutoAgentView {
            name: n.clone(),
            environment: a.environment.clone(),
            running: open
                .iter()
                .filter(|r| &r.agent == n)
                .map(|r| run_view(store, r, mask, &cfg.gitlab.url))
                .collect(),
        })
        .collect();
    let gitlab = super::web_review::link().is_ok_and(|l| l.connected_now());
    let open_tasks = store.list(false).map_err(internal)?;
    let (active, active_total) = active_tasks(ctx, store, &open_tasks, &in_run, mask, &cfg.gitlab.url)?;
    let all_waiting: Vec<Task> = open_tasks
        .into_iter()
        .filter(|t| t.status == Status::Queued && task_run::task_kind(t).is_some())
        .collect();
    let waiting_total = all_waiting.len() as u64;
    let waiting = all_waiting
        .into_iter()
        .take(uran_web_proto::agents::MAX_AUTO_WAITING)
        .map(|t| AutoWaiting {
            task_id: t.id.max(0) as u64,
            title: mask.field(&t.title),
            agent: t.assignee.clone(),
            reason: mask.field(&task_run::waiting_reason(store, &t, gitlab)),
            origin: Some(task_origin(&t, &cfg.gitlab.url, mask)),
        })
        .collect();
    let runs = store.auto_runs(false, 100).map_err(internal)?;
    let finished = finished(store, &runs, mask, &cfg.gitlab.url)?;
    let history = runs.iter().map(|r| run_view(store, r, mask, &cfg.gitlab.url)).collect();
    let (today_done, today_failed) = store
        .ended_counts(day_start(crate::time::now_ms(), crate::time::display_offset()))
        .map_err(internal)?;
    to_value(AutoStatusView {
        agents: agents_view,
        turn_minutes: cfg.web.chat_minutes,
        gitlab_ready: cfg.gitlab.enabled && crate::secrets::is_set(&ctx.home, "gitlab-bot-token").map_err(internal)?,
        waiting,
        waiting_total,
        active,
        active_total,
        history,
        finished,
        today_done,
        today_failed,
    })
}

/// 顯示時區的今天 0 點 (epoch 毫秒)
fn day_start(now_ms: i64, offset_s: i64) -> i64 {
    let day = 86_400_000;
    (now_ms + offset_s * 1000).div_euclid(day) * day - offset_s * 1000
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
    if let Some(agent) = agent {
        super::daemon::require_task_queue(&cfg, agent).map_err(safe)?;
    }
    if a.project.len() > 255 {
        return Err("invalid project".into());
    }
    let kind = a.kind.as_str();
    if a.start && agent.is_none() {
        return Err("choose an agent to start the task".into());
    }
    // 條款風險：OAuth 多人時不建立新的 GitLab 任務
    crate::terms::Terms::load(&ctx.home).check_new().map_err(|e| e.0)?;
    audit_first(
        ctx,
        "web",
        Some(actor),
        json!({"op": "tasks.mr", "kind": kind, "project": a.project, "iid": a.iid.get(), "agent": agent,
               "start": a.start, "loosening": a.start}),
    )?;
    let id = store
        .add_item_request(kind, &a.project, a.iid.get(), agent, a.body.as_str())
        .map_err(safe)?;
    // 立即開始：任務先保留，等 daemon 向 GitLab 確認範圍與信任；排入分派佇列，確認後由 daemon 開始
    // (直接開始會因保留中而失敗)
    if let Some(agent) = agent.filter(|_| a.start) {
        store
            .dispatch_add(id, agent, actor.as_str())
            .map_err(|e| format!("task {id} was created but could not be started: {}", safe(e)))?;
    }
    Ok(json!({"id": id}))
}

/// `tasks.dispatch`：多個 MR、Issue 各建立一個指定給 Agent 的任務；`start` 時排進佇列，
/// 由 daemon 依 `agents.<名稱>.parallel` 開始 ([`super::web_chats::dispatch_tick`])
pub(super) fn tasks_dispatch(ctx: &Context, store: &Store, actor: &Username, a: &TaskDispatch) -> OpResult {
    let cfg = load_cfg(ctx)?;
    let agent = a.agent.as_str();
    if !cfg.agents.contains_key(agent) {
        return Err(format!("no agent {agent}"));
    }
    super::daemon::require_task_queue(&cfg, agent).map_err(safe)?;
    // 條款風險：OAuth 多人時不建立新的 GitLab 任務
    crate::terms::Terms::load(&ctx.home).check_new().map_err(|e| e.0)?;
    let items: Vec<Value> = a
        .items
        .items()
        .iter()
        .map(|i| json!({"kind": i.kind.as_str(), "project": i.project, "iid": i.iid.get()}))
        .collect();
    audit_first(
        ctx,
        "web",
        Some(actor),
        json!({"op": "tasks.dispatch", "agent": agent, "items": items, "start": a.start, "loosening": a.start}),
    )?;
    let mut results = Vec::new();
    for i in a.items.items() {
        let (task_id, state, note) = if i.project.len() > 255 {
            (None, "failed", Some("invalid project".to_string()))
        } else {
            match store.add_item_request(i.kind.as_str(), &i.project, i.iid.get(), Some(agent), a.body.as_str()) {
                Ok(id) if a.start => match store.dispatch_add(id, agent, actor.as_str()) {
                    Ok(()) => (Some(id as u64), "queued", None),
                    Err(e) => (Some(id as u64), "assigned", Some(safe(e))),
                },
                Ok(id) => (Some(id as u64), "assigned", None),
                Err(e) => (None, "failed", Some(safe(e))),
            }
        };
        results.push(DispatchResult {
            kind: i.kind.as_str().to_string(),
            project: mask_short(&i.project),
            iid: i.iid.get(),
            task_id,
            state: state.to_string(),
            note,
        });
    }
    to_value(Dispatched { results })
}

/// 回傳給 WebUI 的專案字串：只回傳 proto 已允許的長度
fn mask_short(p: &str) -> String {
    p.chars().take(255).collect()
}

pub(super) fn tasks_transfer(ctx: &Context, store: &Store, actor: &Username, a: &TaskTransfer) -> OpResult {
    let cfg = load_cfg(ctx)?;
    let to = a.to.as_str();
    if !cfg.agents.contains_key(to) {
        return Err(format!("no agent {to}"));
    }
    // 對方要開著任務佇列 (同指派；不能藉轉移繞過接單的限制)
    super::daemon::require_task_queue(&cfg, to).map_err(safe)?;
    let t = store
        .get(id_i64(a.id))
        .map_err(internal)?
        .filter(|t| t.status == Status::Claimed)
        .ok_or_else(|| format!("task {} is not claimed", a.id.get()))?;
    // Thread 的任務跟著 Thread (封存時結束)：不轉移
    if t.source == "thread" {
        return Err(format!("task {} {}", a.id.get(), crate::tasks::THREAD_TASK_TRANSFER));
    }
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

/// `~/.uran/mirrors` 底下的 mirror：`(專案 id, 路徑, 最後一次 fetch 的時間 (ms))`。只取 `<數字>.git` 的目錄 (不跟隨 symlink)
fn scan_mirrors(home: &crate::home::Home) -> Vec<(u64, std::path::PathBuf, Option<i64>)> {
    let mut out = Vec::new();
    // GitLab 的與 GitHub 的 (id 不會相同)
    let dirs = [agent::mirrors_path(home), agent::github_mirrors_path(home)];
    let entries = dirs.iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten();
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
        out.push((id, e.path(), fetched_ms));
    }
    out.sort_by_key(|m| m.0);
    out
}

/// mirror 的專案 id 與最後一次 fetch 的時間 (daemon 的自動清理)
pub(super) fn mirror_dirs(home: &crate::home::Home) -> Vec<(u64, Option<i64>)> {
    scan_mirrors(home).into_iter().map(|(id, _, t)| (id, t)).collect()
}

pub(super) fn mirrors_list(ctx: &Context, store: &Store, mask: &Masker) -> OpResult {
    let repos = store.repos(None).map_err(internal)?;
    let mut out = Vec::new();
    let mut budget = SizeBudget::new();
    for (id, path, fetched_ms) in scan_mirrors(&ctx.home) {
        let mine: Vec<&crate::tasks::Repo> = repos.iter().filter(|r| r.project_id == id).collect();
        out.push(MirrorView {
            project_id: id,
            project: mine.first().map(|r| mask.field(&r.project_path)).unwrap_or_default(),
            bytes: mirror_size(&path, fetched_ms, &mut budget),
            fetched_ms,
            repos: mine.len() as u32,
        });
    }
    to_value(out)
}

/// 一次 mirror 清單計算大小的上限：走訪的項目數與時間 (mirror 有大量 loose object 時不卡住 daemon)
const SIZE_MAX_ENTRIES: usize = 200_000;
const SIZE_MAX_TIME: Duration = Duration::from_secs(2);
/// 大小的快取時間 (同一個 mirror、最後 fetch 時間沒變時沿用)
const SIZE_CACHE: Duration = Duration::from_secs(10 * 60);

/// 走訪的剩餘額度 (一次請求內所有 mirror 共用)
struct SizeBudget {
    entries: usize,
    deadline: std::time::Instant,
}

impl SizeBudget {
    fn new() -> Self {
        SizeBudget {
            entries: SIZE_MAX_ENTRIES,
            deadline: std::time::Instant::now() + SIZE_MAX_TIME,
        }
    }

    /// 還能走訪下一個項目
    fn take(&mut self) -> bool {
        if self.entries == 0 || std::time::Instant::now() >= self.deadline {
            self.entries = 0;
            return false;
        }
        self.entries -= 1;
        true
    }
}

type SizeCache = std::collections::HashMap<std::path::PathBuf, (Option<i64>, std::time::Instant, u64)>;
static SIZES: Mutex<Option<SizeCache>> = Mutex::new(None);

/// mirror 的大小：快取 (最後 fetch 時間相同且未過期) 或在額度內走訪。額度用完時是已走訪部分的大小 (下限)，不快取
fn mirror_size(p: &std::path::Path, fetched_ms: Option<i64>, budget: &mut SizeBudget) -> u64 {
    let now = std::time::Instant::now();
    if let Some((f, t, bytes)) = SIZES.lock().ok().and_then(|g| g.as_ref()?.get(p).copied())
        && f == fetched_ms
        && now.duration_since(t) < SIZE_CACHE
    {
        return bytes;
    }
    let bytes = dir_size(p, 0, budget);
    if budget.entries > 0
        && let Ok(mut g) = SIZES.lock()
    {
        let cache = g.get_or_insert_with(Default::default);
        cache.retain(|_, (_, t, _)| now.duration_since(*t) < SIZE_CACHE);
        cache.insert(p.to_path_buf(), (fetched_ms, now, bytes));
    }
    bytes
}

/// 目錄的大小 (一般檔案，不跟隨 symlink；最多 32 層；額度用完時停止)
fn dir_size(p: &std::path::Path, depth: usize, budget: &mut SizeBudget) -> u64 {
    if depth > 32 {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(p) else { return 0 };
    let mut total = 0;
    for e in entries.flatten() {
        if !budget.take() {
            break;
        }
        total += match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path(), depth + 1, budget),
            Ok(t) if t.is_file() => e.metadata().map(|m| m.len()).unwrap_or(0),
            _ => 0,
        };
    }
    total
}

// ---------------------------------------------------------------- 使用者層級的 Claude 設定 (#24)

pub(super) fn claude_get(ctx: &Context, mask: &Masker) -> OpResult {
    let dir = crate::claude::ensure(&ctx.home).map_err(safe)?;
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default();
    // 檢查不過 (權限、編碼、數量) 時清單為空：CLAUDE.md 與 settings.json 仍可在網頁上檢視與修正
    let files = crate::claude::read(&ctx.home).unwrap_or_default();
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
    let old = crate::claude::read(&ctx.home).map_err(safe)?;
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
/// 檔案數與總大小不可超過上限 (寫入之後才發現的話，之後的每次檢查都會失敗)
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
        (None, false) => new.push((file.to_string(), text.as_bytes().to_vec())),
    }
    // 縮小或移除一律可以 (已經超過時才降得下來)
    if crate::claude::tree_size(&new) > crate::claude::tree_size(old) {
        crate::claude::check_size(crate::claude::tree_size(&new)).map_err(safe)?;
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
    /// 主機的 port (所有轉送中唯一)；HTTPS 轉送都用 `web.dev_port`，這裡為 0，以名稱辨識
    port: u16,
    /// 容器內的 port (db 為 5432)
    container_port: u16,
    /// 到期時間；永久轉送為 `i64::MAX`
    until_ms: i64,
    permanent: bool,
    /// HTTPS 轉送的名稱 (所有轉送中唯一；由 [`super::https_forward`] 監聽)
    https: Option<String>,
    /// `uran forward --https` 的程序 (它結束時停止)：不列在 WebUI
    cli: Option<u32>,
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

/// 正在轉送的主機 port：其他電腦只能連到這些
pub(super) fn forwarded_ports() -> Vec<u16> {
    let plain = forwards()
        .iter()
        .filter(|f| f.https.is_none())
        .map(|f| f.port)
        .collect::<Vec<_>>();
    plain.into_iter().chain(super::https_forward::listening()).collect()
}

/// 停止一個 Environment 的暫時轉送 (刪除 Environment 時)
fn stop_forwards_of(env: &str) {
    for f in forwards().iter().filter(|f| f.environment == env) {
        f.stop.store(true, Ordering::SeqCst);
    }
    super::https_forward::wake();
}

/// 執行中的 HTTPS 轉送：名稱 → 目的地
pub(super) fn https_routes() -> super::https_forward::Routes {
    forwards()
        .iter()
        .filter_map(|f| {
            let route = super::https_forward::Route {
                environment: f.environment.clone(),
                port: f.container_port,
                until_ms: f.until_ms,
                stop: f.stop.clone(),
            };
            Some((f.https.clone()?, route))
        })
        .collect()
}

/// 加入 HTTPS 轉送；名稱已被使用時失敗。呼叫端已檢查 Environment 與名稱的格式
pub(super) fn start_https(
    env: &str,
    container_port: u16,
    name: &str,
    until_ms: i64,
    permanent: bool,
    cli: Option<u32>,
) -> std::result::Result<(), String> {
    let mut list = forwards();
    if let Some(f) = list.iter().find(|f| f.https.as_deref() == Some(name)) {
        return Err(super::https_forward::used(name, f.container_port, &f.environment));
    }
    if list.iter().filter(|f| f.https.is_some()).count() >= super::https_forward::MAX_NAMES {
        return Err(format!("at most {} HTTPS names", super::https_forward::MAX_NAMES));
    }
    list.push(Forward {
        environment: env.to_string(),
        db: false,
        port: 0,
        container_port,
        until_ms,
        permanent,
        https: Some(name.to_string()),
        cli,
        stop: Arc::default(),
    });
    drop(list);
    super::https_forward::wake();
    Ok(())
}

/// 執行中的 `uran forward --https` (程序的 pid)
pub(super) fn cli_https() -> Vec<u32> {
    forwards().iter().filter_map(|f| f.cli).collect()
}

pub(super) fn stop_cli(pid: u32) {
    for f in forwards().iter().filter(|f| f.cli == Some(pid)) {
        f.stop.store(true, Ordering::SeqCst);
    }
    super::https_forward::wake();
}

/// 轉送 (`db`、`environment`、主機 `port`) 是不是這個目標 (`env`：`None` 為 db) 的 `port`
/// 永久轉送轉到的容器 port：db 為 PostgreSQL 的 port，Environment 為與主機相同的 port
fn permanent_inner(env: Option<&str>, host: u16) -> u16 {
    if env.is_some() { host } else { DB_PORT }
}

/// 轉送的清單是整個程序共用的：對齊會停止其他測試的 Environment 的轉送，用到清單的測試依序執行
#[cfg(test)]
pub(super) fn one_forward_test() -> std::sync::MutexGuard<'static, ()> {
    static TESTS: Mutex<()> = Mutex::new(());
    TESTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// 永久轉送最近一次開始不了的原因：(Environment；`None` 為 db, 主機 port) → 原因
static FORWARD_ERRORS: Mutex<std::collections::BTreeMap<(Option<String>, u16), String>> =
    Mutex::new(std::collections::BTreeMap::new());

fn forward_errors() -> std::sync::MutexGuard<'static, std::collections::BTreeMap<(Option<String>, u16), String>> {
    FORWARD_ERRORS.lock().unwrap_or_else(|e| e.into_inner())
}

/// 永久的 HTTPS 轉送開始不了的原因 (名稱已被暫時的使用)
static HTTPS_ERRORS: Mutex<std::collections::BTreeMap<String, String>> = Mutex::new(std::collections::BTreeMap::new());

fn https_errors() -> std::sync::MutexGuard<'static, std::collections::BTreeMap<String, String>> {
    HTTPS_ERRORS.lock().unwrap_or_else(|e| e.into_inner())
}

fn forward_error(env: Option<&str>, port: u16) -> Option<String> {
    forward_errors().get(&(env.map(str::to_string), port)).cloned()
}

/// 記下永久轉送開始不了的原因；和上次不同時才寫 log (每 30 秒重試一次)。回傳是否寫了 log
fn note_forward_error(env: Option<&str>, port: u16, why: &str) -> bool {
    let why = crate::sanitize::terminal_safe(why);
    let old = forward_errors().insert((env.map(str::to_string), port), why.clone());
    let new = old.as_deref() != Some(why.as_str());
    if new {
        dlog!(
            "forward: permanent 127.0.0.1:{port} → {} not started: {why}",
            env.unwrap_or("db")
        );
    }
    new
}

fn serves(db: bool, environment: &str, port: u16, env: Option<&str>, p: u16) -> bool {
    port == p
        && match env {
            None => db,
            Some(e) => !db && environment == e,
        }
}

/// 執行中的轉送 + 設定了但還沒開始的永久轉送 (`active: false`；容器沒在執行、port 被別的轉送或程式占用)
pub(super) fn forward_list(ctx: &Context) -> OpResult {
    let cfg = load_cfg(ctx);
    let dev_port = cfg.as_ref().map_or(crate::config::DEFAULT_DEV_PORT, |c| c.web.dev_port);
    let mut list: Vec<ForwardView> = forwards()
        .iter()
        .filter(|f| f.cli.is_none())
        .map(|f| {
            // HTTPS：umbriel 還沒準備好時附原因
            let error = f.https.as_deref().and_then(super::https_forward::pending);
            ForwardView {
                environment: f.environment.clone(),
                port: if f.https.is_some() { dev_port } else { f.port },
                container_port: f.container_port,
                until_ms: (!f.permanent).then_some(f.until_ms),
                permanent: f.permanent,
                active: error.is_none(),
                db: f.db,
                error,
                https: f.https.clone(),
                local_port: None,
                local_error: None,
            }
        })
        .collect();
    // 永久轉送以 (Environment、port) 比對：port 被別的轉送占用時仍列出 (等待中)，不藏起來
    let running = |env: Option<&str>, p: u16, l: &[ForwardView]| {
        l.iter().any(|f| {
            f.https.is_none()
                && f.container_port == permanent_inner(env, p)
                && serves(f.db, &f.environment, f.port, env, p)
        })
    };
    if let Ok(cfg) = cfg {
        if let Some(p) = cfg.db.forward
            && !running(None, p, &list)
        {
            list.push(ForwardView {
                environment: String::new(),
                port: p,
                container_port: DB_PORT,
                until_ms: None,
                permanent: true,
                active: false,
                db: true,
                error: forward_error(None, p),
                https: None,
                local_port: None,
                local_error: None,
            });
        }
        for (env, e) in &cfg.environments {
            for (p, name) in e.https_forwards() {
                if !list
                    .iter()
                    .any(|f| f.https.as_deref() == Some(name) && f.environment == *env && f.container_port == p)
                {
                    list.push(ForwardView {
                        environment: env.clone(),
                        port: dev_port,
                        container_port: p,
                        until_ms: None,
                        permanent: true,
                        active: false,
                        db: false,
                        error: https_errors().get(name).cloned(),
                        https: Some(name.to_string()),
                        local_port: None,
                        local_error: None,
                    });
                }
            }
            for p in e.plain_forwards() {
                if !running(Some(env), p, &list) {
                    list.push(ForwardView {
                        environment: env.clone(),
                        port: p,
                        container_port: p,
                        until_ms: None,
                        permanent: true,
                        active: false,
                        db: false,
                        error: forward_error(Some(env), p),
                        https: None,
                        local_port: None,
                        local_error: None,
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
    let engine = ctx.engine().map_err(internal)?;
    // 每個 Environment 同時查 (各最多 12 秒)：沒有回應的容器不拖累其他的，總時間小於 titania 等待 core 的 15 秒
    let out: Vec<ListeningPort> = std::thread::scope(|s| {
        let handles: Vec<_> = agents::environment_names(&cfg.environments)
            .into_iter()
            .filter(|env| running.contains(&agents::service(env)))
            .map(|env| s.spawn(move || environment_ports(engine, &env)))
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok()).flatten().collect()
    });
    to_value(out)
}

/// [`forward_ports`] 的一個 Environment：讀不到 (容器沒有回應) 時為空
fn environment_ports(engine: &crate::engine::Engine, env: &str) -> Vec<ListeningPort> {
    let container = agents::container(env);
    let mut cmd = engine.cli();
    cmd.args(["exec", &container, "/bin/sh", "-c", LISTEN_TABLES]);
    let Some(text) = process::output_bytes_within(&mut cmd, Duration::from_secs(6)) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&text);
    let ports = listening(&text);
    if ports.is_empty() {
        return Vec::new();
    }
    // 程序名稱：取不到 (逾時、其他使用者的程序) 時空白
    let mut cmd = engine.cli();
    cmd.args(["exec", &container, "/bin/sh", "-c", SOCKET_OWNERS]);
    let owners = process::output_bytes_within(&mut cmd, Duration::from_secs(6))
        .map(|b| socket_owners(&String::from_utf8_lossy(&b)))
        .unwrap_or_default();
    let inodes = listen_inodes(&text);
    ports
        .into_iter()
        .map(|port| ListeningPort {
            environment: env.to_string(),
            port,
            process: inodes
                .iter()
                .filter(|(p, _)| *p == port)
                .find_map(|(_, i)| owners.get(i).cloned())
                .unwrap_or_default(),
        })
        // Playwright 的 Chromium 為瀏覽器畫面開的 DevTools port (docs/web/chats.md)：不是服務，轉送出去等於交出瀏覽器
        .filter(|p| !is_chromium(&p.process))
        .collect()
}

/// image 內 Chromium 的程序名稱 (Linux 只留前 15 bytes)
fn is_chromium(process: &str) -> bool {
    [
        "chrome",
        "chrome.real",
        "chrome-headless",
        "headless_shell",
        "headless_shell.",
    ]
    .contains(&process)
}

/// 讀 LISTEN 的表 (固定的指令)：主機核心停用 IPv6 時沒有 `tcp6`，仍要讀得到 `tcp`
const LISTEN_TABLES: &str = "/bin/cat /proc/net/tcp && { /bin/cat /proc/net/tcp6 2>/dev/null || :; }";

/// 容器內列出 socket 的擁有者 (固定的指令，不含任何輸入)：`s /proc/<pid>/fd socket:[<inode>]` 與 `c <pid> <comm>`
const SOCKET_OWNERS: &str = "find /proc -mindepth 3 -maxdepth 3 -path '/proc/[0-9]*/fd/*' -lname 'socket:*' \
-printf 's %h %l\\n' 2>/dev/null; \
for d in /proc/[0-9]*; do read -r n < \"$d/comm\" 2>/dev/null && echo \"c ${d#/proc/} $n\"; done";

/// 程序名稱的字元數上限 (Linux 的 comm 最多 15 bytes；其餘是容器回傳的不可信資料)
const MAX_PROCESS_CHARS: usize = 32;

/// `/proc/net/tcp` 的 LISTEN 列的 (port, inode)
fn listen_inodes(text: &str) -> Vec<(u16, u64)> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 10 || f[3] != "0A" {
                return None;
            }
            let port = u16::from_str_radix(f[1].rsplit(':').next()?, 16).ok()?;
            Some((port, f[9].parse().ok().filter(|i| *i > 0)?))
        })
        .collect()
}

/// [`SOCKET_OWNERS`] 的輸出 → socket inode 對應的程序名稱 (同一個 socket 有多個程序時取 pid 最小的)。
/// 內容來自 agent 容器：格式不符的行略過，名稱去掉控制字元並截斷
fn socket_owners(text: &str) -> std::collections::HashMap<u64, String> {
    let mut comm = std::collections::HashMap::new();
    let mut sockets: Vec<(u64, u64)> = vec![];
    for l in text.lines() {
        let mut f = l.splitn(3, ' ');
        let (Some(kind), Some(pid), Some(rest)) = (f.next(), f.next(), f.next()) else {
            continue;
        };
        let pid = if kind == "s" {
            pid.strip_prefix("/proc/")
                .and_then(|p| p.strip_suffix("/fd"))
                .unwrap_or("")
        } else {
            pid
        };
        let Ok(pid) = pid.parse::<u64>() else { continue };
        match kind {
            "c" => {
                let name: String = crate::sanitize::terminal_safe(rest)
                    .chars()
                    .take(MAX_PROCESS_CHARS)
                    .collect();
                comm.insert(pid, name);
            }
            "s" => {
                if let Some(i) = rest
                    .strip_prefix("socket:[")
                    .and_then(|r| r.strip_suffix(']'))
                    .and_then(|i| i.parse().ok())
                {
                    sockets.push((pid, i));
                }
            }
            _ => {}
        }
    }
    sockets.sort_unstable();
    let mut out = std::collections::HashMap::new();
    for (pid, inode) in sockets {
        if let Some(name) = comm.get(&pid) {
            out.entry(inode).or_insert_with(|| name.clone());
        }
    }
    out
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
    /// Environment 容器內的 port
    Env(&'a str, u16),
    /// 內建 PostgreSQL (`db` 容器內的 5432，同 `uran db forward`)
    Db,
}

/// db 容器內 PostgreSQL 的 port
const DB_PORT: u16 = 5432;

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
    let cfg = load_cfg(ctx)?;
    if cfg.web.port == port {
        return Err(format!("port {port} is uran's WebUI port and cannot be forwarded"));
    }
    if cfg.web.dev_port == port && !https_routes().is_empty() {
        return Err(format!("port {port} is used by the HTTPS forwards (web.dev_port)"));
    }
    {
        let list = forwards();
        if list.len() >= MAX_FORWARDS + agents::MAX_ENVIRONMENTS * agents::MAX_ENV_FORWARDS {
            return Err("too many forwards".into());
        }
        if list.iter().any(|f| f.https.is_none() && f.port == port) {
            return Err(format!("port {port} is already forwarded"));
        }
    }
    let hosts = super::host_gate::Hosts::of(&cfg);
    let engine = ctx.engine().map_err(internal)?.clone();
    let listener = bind_forward(port).map_err(|e| format!("127.0.0.1:{port}: {e}"))?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    let (environment, db, container_port) = match target {
        Target::Env(env, inside) => (env.to_string(), false, inside),
        Target::Db => (String::new(), true, DB_PORT),
    };
    let home = ctx.home.clone();
    forwards().push(Forward {
        environment,
        db,
        port,
        container_port,
        until_ms,
        permanent,
        https: None,
        cli: None,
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
                    // Environment 可能已改名 ([`environment_rename`])：每條連線依目前的名稱
                    let args = if db {
                        Some(super::forward::db_args(&home).map(str::to_string).to_vec())
                    } else {
                        env_exec_args(&stop)
                    };
                    let Some(args) = args else {
                        active.fetch_sub(1, Ordering::SeqCst);
                        continue;
                    };
                    let (engine, active, stop) = (engine.clone(), active.clone(), stop.clone());
                    std::thread::spawn(move || {
                        // db：compose 的服務名稱 (db 沒有固定的容器名稱)；Environment：容器名稱
                        let mut cmd = if db {
                            super::compose_all_of(&engine)
                        } else {
                            engine.cli()
                        };
                        cmd.args(&args);
                        // 停止或到期時已建立的連線也一併關閉
                        let closed = || stop.load(Ordering::SeqCst) || time::now_ms() >= until_ms;
                        let _ = if db {
                            super::forward::relay_stream(stream, cmd, closed)
                        } else {
                            super::forward::relay_local(stream, cmd, hosts, closed)
                        };
                        active.fetch_sub(1, Ordering::SeqCst);
                    });
                }
                Err(_) => std::thread::sleep(ACCEPT_POLL),
            }
        }
        stop.store(true, Ordering::SeqCst);
        drop(listener);
        dlog!("forward: 127.0.0.1:{port} closed");
    });
    Ok(())
}

/// 轉送 (以 `stop` 辨識) 每條連線在容器內執行的指令：容器依 [`Forward`] 目前的 Environment；已停止時為 `None`
fn env_exec_args(stop: &Arc<AtomicBool>) -> Option<Vec<String>> {
    forwards()
        .iter()
        .find(|f| Arc::ptr_eq(&f.stop, stop))
        .map(|f| super::forward::exec_args_in(&agents::container(&f.environment), f.container_port))
}

/// 改名後轉送跟著 Environment (永久與暫時)
fn rename_forwards(old: &str, new: &str) {
    for f in forwards().iter_mut().filter(|f| f.environment == old) {
        f.environment = new.to_string();
    }
    super::https_forward::wake();
}

/// accept 迴圈檢查停止的間隔 (停止後 listener 最晚在這之後釋放)
const ACCEPT_POLL: Duration = Duration::from_millis(50);

/// 監聽轉送的 port。剛停止的轉送在 [`ACCEPT_POLL`] 內才釋放 listener：port 被占用時再試幾次 (最多約 0.5 秒)
fn bind_forward(port: u16) -> std::io::Result<TcpListener> {
    let mut tries = 0;
    loop {
        match TcpListener::bind(("127.0.0.1", port)) {
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && tries < 10 => {
                tries += 1;
                std::thread::sleep(ACCEPT_POLL);
            }
            r => return r,
        }
    }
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
        .flat_map(|(n, e)| e.plain_forwards().map(move |p| (n.clone(), p)))
        .collect();
    let want_https: Vec<(&String, u16, &str)> = cfg
        .environments
        .iter()
        .flat_map(|(n, e)| e.https_forwards().map(move |(p, h)| (n, p, h)))
        .collect();
    // db：停用 db 時暫時與永久的轉送都停止
    let db_want = cfg.db.forward.filter(|_| cfg.db.enabled);
    for f in forwards().iter() {
        // 永久轉送：設定中沒有了就停止；暫時轉送：Environment 不在了 (刪除、CLI 改名) 就停止
        let gone = if f.db {
            !cfg.db.enabled || (f.permanent && db_want != Some(f.port))
        } else if let (true, Some(name)) = (f.permanent, f.https.as_deref()) {
            !want_https.contains(&(&f.environment, f.container_port, name))
        } else if f.permanent {
            !want.iter().any(|(e, p)| *e == f.environment && *p == f.port)
        } else {
            !cfg.environments.contains_key(&f.environment) && f.environment != agents::DEFAULT_ENV
        };
        if gone {
            f.stop.store(true, Ordering::SeqCst);
        }
    }
    super::https_forward::wake();
    let mut errors = std::collections::BTreeMap::new();
    for (env, port, name) in want_https {
        let same = |f: &Forward| f.https.as_deref() == Some(name) && f.environment == *env && f.container_port == port;
        if forwards().iter().any(same) {
            continue;
        }
        if let Err(e) = start_https(env, port, name, i64::MAX, true, None) {
            errors.insert(name.to_string(), e);
        }
    }
    *https_errors() = errors;
    // 以 (Environment、port) 判斷是否已在轉送；port 被別的轉送占用時等待 (之後再試，不重複記錄)
    // 永久轉送的主機 port 等於容器 port：同一個 Environment 的暫時轉送占用同一主機 port 但轉到別的容器 port 時不算
    let running: Vec<(bool, String, u16, u16)> = forwards()
        .iter()
        .filter(|f| f.https.is_none())
        .map(|f| (f.db, f.environment.clone(), f.port, f.container_port))
        .collect();
    let started = |env: Option<&str>, p: u16| {
        running
            .iter()
            .any(|(db, e, port, inner)| *inner == permanent_inner(env, p) && serves(*db, e, *port, env, p))
    };
    let taken = |p: u16| running.iter().any(|(_, _, port, _)| *port == p);
    let targets: Vec<(Option<String>, u16)> = db_want
        .map(|p| (None, p))
        .into_iter()
        .chain(want.into_iter().map(|(e, p)| (Some(e), p)))
        .collect();
    // 已在轉送、已從設定移除的不留原因
    forward_errors().retain(|(e, p), _| targets.contains(&(e.clone(), *p)) && !started(e.as_deref(), *p));
    for (env, port) in &targets {
        let (env, port) = (env.as_deref(), *port);
        if started(env, port) {
            continue;
        }
        if taken(port) {
            note_forward_error(env, port, &format!("port {port} is used by another forward"));
            continue;
        }
        let target = env.map_or(Target::Db, |e| Target::Env(e, port));
        match spawn_forward(ctx, target, port, i64::MAX, true) {
            Ok(()) => {
                forward_errors().remove(&(env.map(str::to_string), port));
                dlog!("forward: 127.0.0.1:{port} → {} (permanent)", env.unwrap_or("db"));
            }
            Err(e) => {
                note_forward_error(env, port, &e);
            }
        }
    }
}

pub(super) fn forward_start(ctx: &Context, actor: &Username, a: &ForwardStart) -> OpResult {
    let env = a.environment.as_str().to_string();
    let host = a.host();
    let https = a.https.as_ref().map(|n| n.as_str());
    if https.is_some() && a.host_port.is_some() {
        return Err("an HTTPS forward has no host_port; it uses web.dev_port".into());
    }
    if a.permanent {
        // 永久：設定只記一個 port (主機與容器相同)
        if host != a.port {
            return Err("a permanent forward uses the container port on the host; omit host_port".into());
        }
        // 永久：寫進 Environment 的 forwards (放寬，稽核記 loosening)，再對齊
        let (_g, _lock, mut cfg) = write_lock(ctx)?;
        if agents::environment(&cfg.environments, &env).is_none() {
            return Err(format!("no environment {env}"));
        }
        // default 沒有設定段落時以預設值建立 (slot 0)
        let e = cfg.environments.entry(env.clone()).or_default();
        let entry = agents::PermanentForward::new(a.port, https);
        if e.forwards.contains(&entry) {
            return Err(match https {
                Some(name) => super::https_forward::used(name, a.port, &env),
                None => format!("port {} is already forwarded", a.port),
            });
        }
        super::envs::add_forward(&mut cfg, &env, a.port, https).map_err(safe)?;
        audit_first(
            ctx,
            "settings_changed",
            Some(actor),
            json!({"key": format!("environments.{env}.forwards"), "op": "add", "value": entry, "loosening": true}),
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
    if forwards().iter().filter(|f| !f.permanent && f.cli.is_none()).count() >= MAX_FORWARDS {
        return Err(format!("at most {MAX_FORWARDS} forwards at a time"));
    }
    let until_ms = time::now_ms() + i64::from(a.minutes) * 60_000;
    if let Some(name) = https {
        cfg.check_https_name(name).map_err(safe)?;
        if let Some((other, port)) = super::https_forward::owner(&cfg, name) {
            return Err(super::https_forward::used(name, port, &other));
        }
        cfg.check_dev_port().map_err(safe)?;
        audit_first(
            ctx,
            "settings_changed",
            Some(actor),
            json!({"key": "forward", "op": "start", "environment": env, "port": a.port, "https": name, "minutes": a.minutes, "loosening": true}),
        )?;
        start_https(&env, a.port, name, until_ms, false, None)?;
        return Ok(json!({"until_ms": until_ms}));
    }
    // 同 `uran forward`：容器內的 port 不限，主機的 port 要 1024 以上 (proto 已檢查，這裡再確認)
    if host < agents::MIN_FORWARD_PORT {
        return Err("host ports below 1024 cannot be used; give a host_port of 1024 or above".into());
    }
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "forward", "op": "start", "environment": env, "port": a.port, "host_port": host, "minutes": a.minutes, "loosening": true}),
    )?;
    spawn_forward(ctx, Target::Env(&env, a.port), host, until_ms, false)?;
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
    if forwards().iter().filter(|f| !f.permanent && f.cli.is_none()).count() >= MAX_FORWARDS {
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

/// 執行中的轉送中，對象 (Environment；`None` 為內建 PostgreSQL) 與主機 port 都相符的那一筆
fn find_forward<'a>(list: &'a [Forward], environment: Option<&str>, port: u16) -> Option<&'a Forward> {
    list.iter()
        .find(|f| !f.permanent && f.https.is_none() && serves(f.db, &f.environment, f.port, environment, port))
}

/// `forward.stop`：以 (對象, 主機 port) 找到那一筆；對象不符時不停止 (不會停掉別的 Environment 的轉送)。
/// `permanent` 時只從設定移除永久轉送；否則只停止暫時轉送 (同一個主機 port 等待中的永久轉送不受影響)
pub(super) fn forward_stop(ctx: &Context, actor: &Username, a: &ForwardStop) -> OpResult {
    let target = a.environment.as_ref().map(|n| n.as_str().to_string());
    let https = a.https.as_ref().map(|n| n.as_str());
    if a.permanent {
        return match (https, target.as_deref()) {
            (Some(name), Some(env)) => https_unset(ctx, actor, env, name),
            (Some(_), None) => Err("the database has no HTTPS forward".into()),
            (None, target) => forward_unset(ctx, actor, target, a.port),
        };
    }
    let list = forwards();
    let found = match https {
        Some(name) => list.iter().find(|f| {
            !f.permanent
                && f.cli.is_none()
                && f.https.as_deref() == Some(name)
                && target.as_deref() == Some(f.environment.as_str())
        }),
        None => find_forward(&list, target.as_deref(), a.port),
    };
    let Some(f) = found else {
        return Err(match &target {
            _ if https.is_some() => format!("{}.localhost is not forwarded", https.unwrap_or_default()),
            None => format!("port {} is not forwarded from the database", a.port),
            Some(env) => format!("port {} is not forwarded from {env}", a.port),
        });
    };
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "forward", "op": "stop", "environment": f.environment, "db": f.db, "port": a.port, "container_port": f.container_port, "https": f.https}),
    )?;
    f.stop.store(true, Ordering::SeqCst);
    super::https_forward::wake();
    Ok(json!({}))
}

/// 永久的 HTTPS 轉送：從設定移除後對齊
fn https_unset(ctx: &Context, actor: &Username, env: &str, name: &str) -> OpResult {
    let (_g, _lock, mut cfg) = write_lock(ctx)?;
    let found = cfg
        .environments
        .get_mut(env)
        .and_then(|e| Some((e.forwards.iter().position(|f| f.host() == Some(name))?, e)));
    let Some((i, e)) = found else {
        return Err(format!("{name}.localhost is not a permanent forward of {env}"));
    };
    let removed = e.forwards.remove(i);
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": format!("environments.{env}.forwards"), "op": "remove", "value": removed}),
    )?;
    save_config(ctx, cfg, false)?;
    reconcile_forwards(ctx);
    Ok(json!({}))
}

/// 永久轉送：從設定移除後對齊
fn forward_unset(ctx: &Context, actor: &Username, target: Option<&str>, port: u16) -> OpResult {
    let (_g, _lock, mut cfg) = write_lock(ctx)?;
    match target {
        None if cfg.db.forward == Some(port) => {
            cfg.db.forward = None;
            audit_first(
                ctx,
                "settings_changed",
                Some(actor),
                json!({"key": "db.forward", "op": "unset", "value": port}),
            )?;
            save_config(ctx, cfg, false)?;
            reconcile_forwards(ctx);
            Ok(json!({}))
        }
        Some(env) if cfg.environments.get(env).is_some_and(|e| e.forwards_port(port)) => {
            if let Some(e) = cfg.environments.get_mut(env) {
                e.forwards.retain(|f| f.host().is_some() || f.port() != port);
            }
            audit_first(
                ctx,
                "settings_changed",
                Some(actor),
                json!({"key": format!("environments.{env}.forwards"), "op": "remove", "value": port}),
            )?;
            save_config(ctx, cfg, false)?;
            reconcile_forwards(ctx);
            Ok(json!({}))
        }
        _ => Err(match target {
            None => format!("port {port} is not a permanent forward of the database"),
            Some(env) => format!("port {port} is not a permanent forward of {env}"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// mirror 的大小：額度內為正確值並快取；額度用完時停止 (下限) 且不快取
    #[test]
    fn mirror_sizes_are_bounded_and_cached() {
        let t = tempfile::tempdir().unwrap();
        let m = t.path().join("7.git");
        std::fs::create_dir_all(m.join("objects/ab")).unwrap();
        std::fs::write(m.join("HEAD"), b"0123456789").unwrap();
        for i in 0..5 {
            std::fs::write(m.join(format!("objects/ab/{i}")), vec![0u8; 100]).unwrap();
        }
        // 項目：HEAD、objects、ab、5 個檔案 = 8；大小 10 + 500
        let mut budget = SizeBudget::new();
        assert_eq!(mirror_size(&m, Some(1), &mut budget), 510);
        assert_eq!(budget.entries, SIZE_MAX_ENTRIES - 8);
        // 快取：最後 fetch 時間相同時不再走訪
        std::fs::write(m.join("objects/ab/new"), vec![0u8; 1000]).unwrap();
        assert_eq!(mirror_size(&m, Some(1), &mut budget), 510);
        assert_eq!(budget.entries, SIZE_MAX_ENTRIES - 8);
        // fetch 過：重算
        assert_eq!(mirror_size(&m, Some(2), &mut budget), 1510);
        // 額度用完：停止且不快取
        let mut small = SizeBudget {
            entries: 3,
            deadline: std::time::Instant::now() + SIZE_MAX_TIME,
        };
        assert!(mirror_size(&m, Some(3), &mut small) < 1510);
        assert_eq!(small.entries, 0);
        let mut done = SizeBudget {
            entries: 0,
            deadline: std::time::Instant::now() + SIZE_MAX_TIME,
        };
        assert_eq!(mirror_size(&m, Some(3), &mut done), 0, "not cached");
        // 時間到也停止
        let mut late = SizeBudget {
            entries: SIZE_MAX_ENTRIES,
            deadline: std::time::Instant::now(),
        };
        assert_eq!(mirror_size(&m, Some(4), &mut late), 0);
    }

    /// 剛停止的轉送稍後才釋放 port：再試直到釋放；一直被占用時仍是錯誤
    #[test]
    fn forward_port_is_reusable_right_after_stop() {
        let held = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = held.local_addr().unwrap().port();
        assert_eq!(
            bind_forward(port).unwrap_err().kind(),
            std::io::ErrorKind::AddrInUse,
            "still in use"
        );
        let release = std::thread::spawn(move || {
            std::thread::sleep(ACCEPT_POLL * 2);
            drop(held);
        });
        assert!(bind_forward(port).is_ok());
        release.join().unwrap();
    }

    /// db 的轉送：db 停用、1024 以下拒絕；永久只有一個、寫進 db.forward ，
    /// forward.stop 從設定移除；停用 db 後對齊時不會再開始
    #[test]
    fn db_forward_needs_the_database_and_is_one_permanent_port() {
        let _one = one_forward_test();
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
        // 對象不符 (Environment 的轉送) 時不停止 db 的轉送
        let as_env = ForwardStop {
            port: 25432,
            environment: Some(uran_web_proto::agents::Name::parse("default").unwrap()),
            permanent: true,
            https: None,
        };
        assert!(forward_stop(&ctx, &me, &as_env).is_err());
        assert_eq!(Config::load(&home).unwrap().db.forward, Some(25432));
        // 停止暫時轉送 (同一個主機 port 的暫時轉送) 不會刪除永久設定
        let temporary = ForwardStop {
            port: 25432,
            environment: None,
            permanent: false,
            https: None,
        };
        assert!(forward_stop(&ctx, &me, &temporary).is_err());
        assert_eq!(Config::load(&home).unwrap().db.forward, Some(25432));
        forward_stop(
            &ctx,
            &me,
            &ForwardStop {
                port: 25432,
                environment: None,
                permanent: true,
                https: None,
            },
        )
        .unwrap();
        assert_eq!(Config::load(&home).unwrap().db.forward, None);
    }

    fn fwd(environment: &str, db: bool, port: u16, container_port: u16) -> Forward {
        Forward {
            environment: environment.into(),
            db,
            port,
            container_port,
            until_ms: i64::MAX,
            permanent: false,
            https: None,
            cli: None,
            stop: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 改名後的新連線 exec 進新名稱的容器；別的 Environment、db 不變；已停止的沒有指令
    #[test]
    fn renamed_forwards_reach_the_new_container() {
        let _one = one_forward_test();
        let (a, b) = (fwd("zzold", false, 31890, 3000), fwd("zzother", false, 31891, 3000));
        let (sa, sb) = (a.stop.clone(), b.stop.clone());
        forwards().extend([a, b]);
        assert!(env_exec_args(&sa).unwrap().contains(&agents::container("zzold")));
        rename_forwards("zzold", "zznew");
        let args = env_exec_args(&sa).unwrap();
        assert_eq!(
            args,
            super::super::forward::exec_args_in(&agents::container("zznew"), 3000)
        );
        assert!(env_exec_args(&sb).unwrap().contains(&agents::container("zzother")));
        sa.store(true, Ordering::SeqCst);
        sb.store(true, Ordering::SeqCst);
        assert!(env_exec_args(&sa).is_none());
    }

    /// 停止轉送以 (對象, 主機 port) 找：兩個 Environment 用同一個容器 port 時停到正確的那一筆；
    /// 對象或 port 不符 (別的 Environment、db、容器的 port) 都找不到
    #[test]
    fn forward_stop_finds_the_exact_forward() {
        let list = vec![
            fwd("web", false, 5173, 5173),
            fwd("api", false, 15173, 5173),
            fwd("", true, 15432, DB_PORT),
        ];
        let hit = |env: Option<&str>, port| find_forward(&list, env, port).map(|f| (f.environment.clone(), f.port));
        // 永久轉送不由停止暫時轉送找到 (只從設定移除)
        let mut perm = fwd("web", false, 18080, 8080);
        perm.permanent = true;
        assert!(find_forward(std::slice::from_ref(&perm), Some("web"), 18080).is_none());
        assert_eq!(hit(Some("api"), 15173), Some(("api".into(), 15173)));
        assert_eq!(hit(Some("web"), 5173), Some(("web".into(), 5173)));
        assert_eq!(hit(None, 15432), Some((String::new(), 15432)));
        for (env, port) in [
            (Some("web"), 15173),
            (Some("api"), 5173),
            (Some("other"), 5173),
            (None, 5173),
            (Some(""), 15432),
            (Some("api"), 15432),
            (None, DB_PORT),
        ] {
            assert_eq!(hit(env, port), None, "{env:?} {port}");
        }
    }

    /// 永久轉送以 (Environment、port) 比對：別的 Environment 的暫時轉送占用同一個主機 port 時，
    /// 永久轉送列為等待中 (`active: false`)，不藏起來；對齊時也不把它當成已在轉送
    #[test]
    fn permanent_forwards_wait_when_another_environment_holds_the_port() {
        let _one = one_forward_test();
        assert!(serves(false, "a", 31999, Some("a"), 31999));
        for (db, env, port, want, p) in [
            (false, "a", 31999, Some("b"), 31999),
            (false, "a", 31999, Some("a"), 31998),
            (false, "", 31999, None, 31999),
            (true, "", 31999, Some(""), 31999),
            (false, "A", 31999, Some("a"), 31999),
        ] {
            assert!(!serves(db, env, port, want, p), "{db} {env} {port} {want:?} {p}");
        }
        assert!(serves(true, "", 31999, None, 31999));
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::with_workspace(Some("/w"));
        for (name, slot, fw) in [("zzhold", 1, vec![31998]), ("zzwait", 2, vec![31999])] {
            cfg.environments.insert(
                name.into(),
                agents::EnvironmentConfig {
                    slot,
                    forwards: fw.into_iter().map(agents::PermanentForward::Port).collect(),
                    ..Default::default()
                },
            );
        }
        cfg.save(&home).unwrap();
        let ctx = Context::for_test(home, cfg);
        // zzhold 的暫時轉送占用主機 31999 (轉送到容器的 3000)
        let stop = Arc::new(AtomicBool::new(false));
        forwards().push(Forward {
            environment: "zzhold".into(),
            db: false,
            port: 31999,
            container_port: 3000,
            until_ms: time::now_ms() + 600_000,
            permanent: false,
            stop: stop.clone(),
            https: None,
            cli: None,
        });
        // zzhold 自己的暫時轉送占用主機 31998 但轉到容器的 3000 (zzhold 的永久轉送是 31998 → 31998)
        forwards().push(Forward {
            environment: "zzhold".into(),
            db: false,
            port: 31998,
            container_port: 3000,
            until_ms: time::now_ms() + 600_000,
            permanent: false,
            stop: stop.clone(),
            https: None,
            cli: None,
        });
        let list: Vec<ForwardView> = serde_json::from_value(forward_list(&ctx).unwrap()).unwrap();
        let row = |env: &str| list.iter().find(|f| f.environment == env && f.port == 31999).cloned();
        assert!(row("zzhold").is_some_and(|f| f.active && !f.permanent && f.container_port == 3000));
        // 同一個 Environment 的暫時轉送占用同一主機 port 但轉到別的容器 port：永久轉送仍列為等待，不當成已轉送
        assert!(
            list.iter()
                .any(|f| f.environment == "zzhold" && f.port == 31998 && f.permanent && !f.active)
        );
        assert!(row("zzwait").is_some_and(|f| !f.active && f.permanent && f.container_port == 31999));
        // 對齊：zzhold 的暫時轉送不受影響，zzwait 等待 (不搶占)
        reconcile_forwards(&ctx);
        // 清單說明等待的原因；原因沒變時不重複記 log，設定移除後不留
        let list: Vec<ForwardView> = serde_json::from_value(forward_list(&ctx).unwrap()).unwrap();
        let waiting = list.iter().find(|f| f.environment == "zzwait").unwrap();
        let why = waiting.error.clone().unwrap();
        assert!(why.contains("used by another forward"), "{why}");
        assert!(!note_forward_error(Some("zzwait"), 31999, &why), "same reason");
        assert!(note_forward_error(Some("zzwait"), 31999, "another reason"));
        note_forward_error(Some("zzgone"), 31997, "x");
        reconcile_forwards(&ctx);
        assert_eq!(forward_error(Some("zzwait"), 31999), Some(why));
        assert_eq!(forward_error(Some("zzgone"), 31997), None);
        let held: Vec<(String, bool)> = forwards()
            .iter()
            .filter(|f| f.port == 31999)
            .map(|f| (f.environment.clone(), f.permanent))
            .collect();
        stop.store(true, Ordering::SeqCst);
        assert_eq!(held, [("zzhold".to_string(), false)]);
    }

    /// 「套用」：一個 Environment 重建失敗時繼續其他的，分別回報；有 session 的等待，引擎查不到時仍等待 (不當成已重建)
    #[test]
    fn applying_continues_after_a_failure_and_keeps_waiting() {
        let env = |e: &str, sessions| uran_web_proto::admin::OutdatedEnv {
            environment: e.into(),
            sessions,
        };
        let list = vec![
            env("zza", 0),
            env("zzb", 0),
            env("zzbusy", 1),
            env("zzc", 0),
            env("zznew", 0),
        ];
        let r = apply_outdated(list, |e| match e {
            "zzb" => Err(Error::new("no image\x1b[2J")),
            // 列出之後才開始的 session：沒有重建，不可回報為已套用
            "zznew" => Ok(false),
            _ => Ok(true),
        });
        assert_eq!(r.applied, ["zza", "zzc"]);
        assert_eq!(r.waiting, ["zzbusy", "zznew"]);
        assert_eq!(r.failed.len(), 1);
        assert_eq!(
            (r.failed[0].environment.as_str(), r.failed[0].reason.as_str()),
            ("zzb", "no image?[2J")
        );
        // 單元測試沒有容器引擎：查詢失敗
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let ctx = Context::for_test(home, Default::default());
        assert!(services::outdated_environments(&ctx).is_err());
        // 重啟後第一次查不到：之後每輪再查
        apply_after_sessions(&ctx);
        assert!(RESCAN.load(Ordering::Relaxed));
        apply_pending(&ctx);
        assert!(RESCAN.swap(false, Ordering::Relaxed), "asked again");
        assert!(APPLY_PENDING.lock().unwrap().remove("zzbusy"), "still waiting");
        assert!(APPLY_PENDING.lock().unwrap().remove("zznew"), "still waiting");
    }

    /// 讀 LISTEN 的表：沒有 `tcp6` (主機核心停用 IPv6) 時仍讀得到 `tcp`
    #[test]
    fn listen_tables_do_not_need_ipv6() {
        let tmp = tempfile::tempdir().unwrap();
        let tcp = tmp.path().join("tcp");
        std::fs::write(&tcp, "ipv4\n").unwrap();
        let script = LISTEN_TABLES
            .replace("/proc/net/tcp6", "/nonexistent/tcp6")
            .replace("/proc/net/tcp", &tcp.display().to_string());
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", &script]);
        let out = process::output_bytes_within(&mut cmd, Duration::from_secs(10));
        assert_eq!(out.as_deref(), Some(b"ipv4\n".as_slice()));
    }

    /// 永久轉送：主機的 port 只能同容器的 port；停止時對象要相符 (不能停掉別的 Environment 的轉送)；
    /// 暫時轉送的主機 port 低於 1024 時拒絕 (proto 已擋，core 再確認)
    #[test]
    fn environment_forwards_are_bound_to_their_environment() {
        let _one = one_forward_test();
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::with_workspace(Some("/w"));
        cfg.environments.insert(
            "web".into(),
            agents::EnvironmentConfig {
                slot: 1,
                ..Default::default()
            },
        );
        cfg.save(&home).unwrap();
        let ctx = Context::for_test(home.clone(), cfg);
        let me = Username::parse("uran").unwrap();
        let name = |n: &str| uran_web_proto::agents::Name::parse(n).unwrap();
        let start = |env: &str, port, host_port, permanent| ForwardStart {
            environment: name(env),
            port,
            host_port,
            minutes: 30,
            permanent,
            https: None,
        };
        assert!(
            forward_start(&ctx, &me, &start("default", 3000, Some(13000), true))
                .unwrap_err()
                .contains("permanent")
        );
        for (port, host) in [(3000, Some(80)), (80, None), (3000, Some(0))] {
            let e = forward_start(&ctx, &me, &start("default", port, host, false)).unwrap_err();
            assert!(e.contains("1024"), "{port} {host:?}: {e}");
        }
        forward_start(&ctx, &me, &start("default", 3000, Some(3000), true)).unwrap();
        let forwards = |env: &str| {
            Config::load(&home)
                .unwrap()
                .environments
                .get(env)
                .map(|e| e.forwards.clone())
                .unwrap_or_default()
        };
        assert_eq!(forwards("default"), [3000]);
        let list: Vec<ForwardView> = serde_json::from_value(forward_list(&ctx).unwrap()).unwrap();
        assert!(
            list.iter()
                .any(|f| f.environment == "default" && f.port == 3000 && f.container_port == 3000)
        );
        // 別的 Environment、db 的名義都停不掉
        for env in [Some(name("web")), None] {
            assert!(
                forward_stop(
                    &ctx,
                    &me,
                    &ForwardStop {
                        port: 3000,
                        environment: env,
                        permanent: true,
                        https: None,
                    }
                )
                .is_err()
            );
        }
        // 暫時轉送的停止不碰永久設定 (bug 133)
        assert!(
            forward_stop(
                &ctx,
                &me,
                &ForwardStop {
                    port: 3000,
                    environment: Some(name("default")),
                    permanent: false,
                    https: None,
                }
            )
            .is_err()
        );
        assert_eq!(forwards("default"), [3000]);
        forward_stop(
            &ctx,
            &me,
            &ForwardStop {
                port: 3000,
                environment: Some(name("default")),
                permanent: true,
                https: None,
            },
        )
        .unwrap();
        assert!(forwards("default").is_empty());
    }

    /// HTTPS 轉送：以名稱辨識，名稱在暫時、永久與終端機的轉送之間唯一；停止時名稱與 Environment 都要相符；
    /// 不佔用一般轉送的 port，也不因同一個容器 port 的一般轉送停止而停止
    #[test]
    fn https_forwards_are_known_by_name() {
        let _one = one_forward_test();
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::with_workspace(Some("/w"));
        cfg.environments.entry("web".into()).or_default().slot = 1;
        cfg.save(&home).unwrap();
        let ctx = Context::for_test(home.clone(), cfg);
        let me = Username::parse("uran").unwrap();
        let start = |env: &str, port, name: &str, permanent| {
            let v = json!({"environment": env, "port": port, "https": name, "minutes": 30, "permanent": permanent});
            forward_start(&ctx, &me, &serde_json::from_value(v).unwrap())
        };
        let stop = |env: &str, name: &str, permanent| {
            let v = json!({"environment": env, "port": 1782, "https": name, "permanent": permanent});
            forward_stop(&ctx, &me, &serde_json::from_value(v).unwrap())
        };
        let list = || -> Vec<ForwardView> { serde_json::from_value(forward_list(&ctx).unwrap()).unwrap() };
        let both = json!({"environment": "web", "port": 5173, "host_port": 8080, "https": "app", "minutes": 30});
        assert!(forward_start(&ctx, &me, &serde_json::from_value(both).unwrap()).is_err());

        start("web", 5173, "app", true).unwrap();
        start("web", 80, "low", false).unwrap();
        for (env, port, name, permanent) in [
            ("web", 5173, "app", true),
            ("web", 5174, "app", true),
            ("default", 5173, "app", false),
            ("default", 5173, "low", false),
        ] {
            let e = start(env, port, name, permanent).unwrap_err();
            assert!(e.contains("already used by port"), "{env} {port} {name}: {e}");
        }
        assert!(start("nope", 5173, "x", false).is_err() && start("nope", 5173, "x", true).is_err());
        let saved = Config::load(&home).unwrap();
        assert_eq!(
            saved.environments["web"].https_forwards().collect::<Vec<_>>(),
            [(5173, "app")]
        );
        let rows = list();
        let row = |n: &str| rows.iter().find(|f| f.https.as_deref() == Some(n)).unwrap();
        assert_eq!(
            (row("app").port, row("app").container_port, row("app").permanent),
            (1782, 5173, true)
        );
        assert!(row("low").until_ms.is_some());
        assert_eq!(https_routes().keys().collect::<Vec<_>>(), ["app", "low"]);

        // 終端機的 (`uran forward --https`) 不列在 WebUI，也不能從 WebUI 停止，但名稱算已使用
        start_https("web", 3000, "term", i64::MAX, false, Some(4_194_300)).unwrap();
        assert!(!list().iter().any(|f| f.https.as_deref() == Some("term")));
        assert!(start("web", 3000, "term", false).is_err() && stop("web", "term", false).is_err());
        assert_eq!(cli_https(), [4_194_300]);
        stop_cli(4_194_300);

        for (env, name, permanent) in [
            ("default", "app", true),
            ("web", "app", false),
            ("web", "low", true),
            ("default", "low", false),
            ("web", "none", true),
        ] {
            assert!(stop(env, name, permanent).is_err(), "{env} {name} {permanent}");
        }
        // 沒有 https 的停止不會動到它們
        for permanent in [true, false] {
            let v = json!({"environment": "web", "port": 5173, "permanent": permanent});
            assert!(forward_stop(&ctx, &me, &serde_json::from_value(v).unwrap()).is_err());
        }
        stop("web", "low", false).unwrap();
        stop("web", "app", true).unwrap();
        assert!(list().is_empty() && https_routes().is_empty());
        assert!(Config::load(&home).unwrap().environments["web"].forwards.is_empty());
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
            serde_json::from_value(json!({"name": "main", "file": "memory", "text": v.clone() + "\nmore",
                                          "base": crate::assets::sha256_hex(v.as_bytes())}))
            .unwrap();
        let e = agent_file(&ctx, &Masker::new(&[]), &Username::parse("uran").unwrap(), &f).unwrap_err();
        assert!(e.contains("not loaded"), "{e}");
    }

    /// Tool 權限的儲存帶開頁時的 SHA-256：之後被改過 (Agent、CLI) 就拒絕且不寫檔、不寫稽核；
    /// 基準是畫面上 (遮蔽後) 的內容：送原始檔案的 SHA-256 (猜秘密) 或其他檔案的都不算
    #[test]
    fn agent_file_refuses_a_stale_base() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::default();
        cfg.agents.entry("main".into()).or_default();
        cfg.save(&home).unwrap();
        let ctx = Context::for_test(home, cfg);
        let mask = Masker::new(&["topsecretvalue".into()]);
        let user = Username::parse("uran").unwrap();
        let save = |text: &str, base: &str| {
            let f: AgentFile =
                serde_json::from_value(json!({"name": "main", "file": "settings", "text": text, "base": base}))
                    .unwrap();
            agent_file(&ctx, &mask, &user, &f)
        };
        let audits = || {
            std::fs::read_dir(ctx.home.path(crate::audit::HOST_DIR))
                .map(|d| {
                    d.flatten()
                        .map(|e| std::fs::read_to_string(e.path()).unwrap())
                        .collect::<String>()
                })
                .unwrap_or_default()
                .matches("agents.main.settings")
                .count()
        };
        let a = r#"{"permissions":{"allow":["Bash(ls)"]}}"#;
        let b = r#"{"permissions":{"allow":["Bash(git status)"]}}"#;
        let c = r#"{"permissions":{"deny":["Bash(rm)"]}}"#;
        let loaded = agent_get(&ctx, &mask, "main").unwrap();
        let base = loaded["settings_sha256"].as_str().unwrap().to_string();
        assert_eq!(
            base,
            crate::assets::sha256_hex(loaded["settings"].as_str().unwrap().as_bytes())
        );
        let saved = save(a, &base).unwrap();
        assert_eq!(audits(), 1);
        // 同一個基準再存一次：檔案已改變 (是自己存的也一樣)
        assert!(
            save(b, &base)
                .unwrap_err()
                .contains("changed after the page was loaded")
        );
        // 存檔回傳的 SHA-256 就是重新開頁會讀到的基準：不必重新讀取就能接著存
        let reloaded = agent_get(&ctx, &mask, "main").unwrap();
        assert_eq!(saved["text"], reloaded["settings"]);
        assert_eq!(saved["sha256"], reloaded["settings_sha256"]);
        // 開頁後 Agent 改了檔案：拒絕，檔案仍是 Agent 的版本
        let base = agent_get(&ctx, &mask, "main").unwrap()["settings_sha256"]
            .as_str()
            .unwrap()
            .to_string();
        crate::claude::write_agent_settings(&ctx.home, "main", c).unwrap();
        assert!(save(b, &base).is_err());
        assert_eq!(crate::claude::read_agent_settings(&ctx.home, "main").unwrap(), c);
        assert_eq!(audits(), 1);
        // 含秘密的檔案：基準只認遮蔽後的內容
        let secret = r#"{"permissions":{"allow":["Bash(echo topsecretvalue)"]}}"#;
        crate::claude::write_agent_settings(&ctx.home, "main", secret).unwrap();
        let raw = crate::assets::sha256_hex(secret.as_bytes());
        assert!(save(b, &raw).unwrap_err().contains("changed after the page was loaded"));
        let shown = agent_get(&ctx, &mask, "main").unwrap();
        assert!(!shown["settings"].as_str().unwrap().contains("topsecretvalue"));
        let base = shown["settings_sha256"].as_str().unwrap();
        assert_ne!(base, raw);
        // 存含秘密的內容：回傳遮蔽後的內容與它的 SHA-256 (不回傳秘密)，之後以它為基準可以接著存
        let saved = save(secret, base).unwrap();
        assert!(!saved["text"].as_str().unwrap().contains("topsecretvalue"));
        assert_eq!(
            saved["sha256"],
            agent_get(&ctx, &mask, "main").unwrap()["settings_sha256"]
        );
        let base = saved["sha256"].as_str().unwrap();
        save(b, base).unwrap();
        assert_eq!(crate::claude::read_agent_settings(&ctx.home, "main").unwrap(), b);
        assert_eq!(audits(), 3);
        // 大寫的 hex 在 proto 就拒絕 (位元組完全相等比對)
        let f: Result<AgentFile, _> =
            serde_json::from_value(json!({"name": "main", "file": "settings", "text": a, "base": base.to_uppercase()}));
        assert!(f.is_err());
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
        assert_eq!(listen_inodes(text), [(3000, 1), (8080, 2)]);
    }

    /// 程序名稱：socket inode → 擁有者的 comm (pid 最小的)；格式不符的行略過，名稱清除控制字元並截斷
    #[test]
    fn devtools_ports_of_the_browser_are_not_listed() {
        // 元件把執行檔改名為 `*.real` (chromium-view.sh)；程序名稱只有前 15 bytes
        for exe in [
            "chrome",
            "chrome.real",
            "chrome-headless-shell.real",
            "headless_shell",
            "headless_shell.real",
        ] {
            assert!(is_chromium(&exe[..exe.len().min(15)]), "{exe}");
        }
        assert!(!is_chromium("node") && !is_chromium(""));
    }

    #[test]
    fn listening_ports_show_their_process() {
        let out = "s /proc/40/fd socket:[1]\n\
                   s /proc/12/fd socket:[1]\n\
                   s /proc/12/fd socket:[7]\n\
                   s /proc/13/fd socket:[2]\n\
                   s /proc/x/fd socket:[3]\n\
                   s /proc/14/fd pipe:[4]\n\
                   s /proc/15/fd socket:[abc]\n\
                   c 12 node\n\
                   c 40 vite\n\
                   c 13 evil\u{1b}[31m name that is far too long to show\n\
                   garbage\n\
                   s 16 socket:[9]\n";
        let owners = socket_owners(out);
        assert_eq!(owners[&1], "node");
        assert_eq!(owners[&7], "node");
        assert_eq!(owners[&2].chars().count(), MAX_PROCESS_CHARS);
        assert!(!owners[&2].contains('\u{1b}'), "{}", owners[&2]);
        assert_eq!(owners.len(), 3);
        assert!(socket_owners("").is_empty());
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

    /// 完成序列：session、對話、Auto 完成的任務都列出，來源正確；沒有結束任務的 Auto 執行也列出
    #[test]
    fn finished_lists_every_ended_task_with_its_source() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_at(&dir.path().join("tasks.db"), None).unwrap();
        let mask = Masker::new(&[]);
        let by_session = store.add("by session", "", "cli").unwrap();
        store.claim(by_session, "dev").unwrap();
        store.complete(by_session, "dev", Status::Done, "ok").unwrap();
        let by_chat = store.add("by chat", "", "cli").unwrap();
        store
            .chat_create(
                "0b5c2f7e-4a1d-4c3e-9f80-1a2b3c4d5e6f",
                "dev",
                "default",
                "web",
                Some(by_chat),
                "t",
            )
            .unwrap();
        store.claim(by_chat, "dev").unwrap();
        store.complete(by_chat, "dev", Status::Failed, "boom").unwrap();
        let by_auto = store.add("by auto", "", "cli").unwrap();
        store.claim(by_auto, "ops").unwrap();
        let run = store.auto_run_start("ops", by_auto, "3f9a2c71d04be58e").unwrap();
        store.complete(by_auto, "ops", Status::Done, "fine").unwrap();
        store.auto_run_end(run, "done: fine").unwrap();
        let requeued = store.add("requeued", "", "cli").unwrap();
        let run2 = store.auto_run_start("ops", requeued, "3f9a2c71d04be58f").unwrap();
        store.auto_run_end(run2, "queued: the core daemon restarted").unwrap();
        let open = store.add("still queued", "", "cli").unwrap();

        let runs = store.auto_runs(false, 100).unwrap();
        let f = finished(&store, &runs, &mask, "").unwrap();
        let find = |id: i64| f.iter().find(|x| x.task_id == id as u64);
        let s = find(by_session).unwrap();
        assert_eq!(
            (s.source.as_str(), s.status.as_str(), s.agent.as_deref()),
            ("session", "done", Some("dev"))
        );
        assert!(s.run.is_none());
        let c = find(by_chat).unwrap();
        assert_eq!(
            (c.source.as_str(), c.status.as_str(), c.result.as_deref()),
            ("chat", "failed", Some("boom"))
        );
        let a = find(by_auto).unwrap();
        assert_eq!((a.source.as_str(), a.status.as_str()), ("auto", "done"));
        assert_eq!(a.run.as_ref().unwrap().run_id, run as u64);
        let q = find(requeued).unwrap();
        assert_eq!((q.source.as_str(), q.status.as_str()), ("auto", "queued"));
        assert!(find(open).is_none());
        assert_eq!(f.len(), 4);
        assert!(f.windows(2).all(|w| w[0].ended_ms >= w[1].ended_ms));
    }

    /// 今天 0 點：UTC+8 的 2026-12-11 01:30 (UTC 12-10 17:30) → 12-10 16:00 UTC；UTC−5 與 UTC 各自的 0 點
    #[test]
    fn day_start_follows_the_display_offset() {
        let at = |s: &str| crate::time::parse_rfc3339(s).unwrap();
        assert_eq!(
            day_start(at("2026-12-10T17:30:00Z"), 8 * 3600),
            at("2026-12-10T16:00:00Z")
        );
        assert_eq!(
            day_start(at("2026-12-10T15:59:59Z"), 8 * 3600),
            at("2026-12-09T16:00:00Z")
        );
        assert_eq!(
            day_start(at("2026-12-11T03:00:00Z"), -5 * 3600),
            at("2026-12-10T05:00:00Z")
        );
        assert_eq!(day_start(at("2026-12-11T00:00:00Z"), 0), at("2026-12-11T00:00:00Z"));
    }

    /// 今日的數字只算 done、failed，取消的不算；從 `since` 起算
    #[test]
    fn ended_counts_only_done_and_failed() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_at(&dir.path().join("tasks.db"), None).unwrap();
        for (i, st) in [Status::Done, Status::Done, Status::Failed].into_iter().enumerate() {
            let id = store.add(&format!("t{i}"), "", "cli").unwrap();
            store.claim(id, "dev").unwrap();
            store.complete(id, "dev", st, "x").unwrap();
        }
        let c = store.add("c", "", "cli").unwrap();
        store.cancel(c).unwrap();
        assert_eq!(store.ended_counts(0).unwrap(), (2, 1));
        assert_eq!(store.ended_counts(crate::time::now_ms() + 60_000).unwrap(), (0, 0));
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

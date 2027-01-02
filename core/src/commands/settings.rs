//! `uran secret`、`uran config`、`uran db`：只經子指令修改設定。
//! 放寬安全設定需 `--yes`；所有變更寫入主機稽核 (`state/audit/`)，不記錄秘密的值。

use std::io::{IsTerminal, Write};

use serde_json::json;

use super::{Context, agent};
use crate::audit::Audit;
use crate::cli::{ConfigCmd, DbCmd, EditTarget, SecretCmd, Service};
use crate::config::{Config, GitlabConfig};
use crate::error::{Error, Result};
use crate::{home, process, secrets};

fn audit(ctx: &Context, fields: serde_json::Value) {
    if let Ok(a) = Audit::open_host(&ctx.home.root) {
        a.record("settings_changed", fields);
    }
}

pub fn secret(ctx: &Context, cmd: SecretCmd) -> Result<()> {
    match cmd {
        SecretCmd::List => {
            for s in secrets::listed(&ctx.home) {
                let state = if secrets::is_set(&ctx.home, s.name)? {
                    "set"
                } else {
                    "-"
                };
                println!("{:<20} {:<4} {}", s.name, state, s.about);
            }
            // 私有套件 registry 的憑證 (`uran package upstream add` 時設定；這裡可更換)
            for (name, about) in super::policy::registry_secrets(&ctx.cfg) {
                let state = if secrets::is_set(&ctx.home, &name)? { "set" } else { "-" };
                println!("{name:<20} {state:<4} {about}");
            }
            Ok(())
        }
        SecretCmd::Set { name } => {
            if let Some(upstream) = secrets::registry_upstream(&name) {
                return super::policy::set_registry_secret(ctx, &name, upstream, || read_value(&name));
            }
            secrets::spec(&name)?;
            secrets::refuse_old(&name)?;
            // 存的是雜湊：從 stdin 放進任意字串會繞過密碼規則與雜湊參數
            if name == "web-password" {
                return Err(Error::new("set the WebUI password with `uran web passwd`"));
            }
            let value = read_value(&name)?;
            let had = secrets::is_set(&ctx.home, &name)?;
            secrets::set(&ctx.home, &name, &value)?;
            audit(ctx, json!({"key": "secret", "op": "set", "name": name}));
            println!("saved");
            if let Some(n) = set_notice(&name, had) {
                println!("{n}");
            }
            Ok(())
        }
        SecretCmd::Unset { name } => {
            if let Some(upstream) = secrets::registry_upstream(&name) {
                return super::policy::unset_registry_secret(ctx, &name, upstream);
            }
            // 只刪檔案的話，簽章容器裡的 key 與放行都還在
            if let Some(key) = secrets::ssh_key(&name) {
                return Err(Error::new(format!("use `uran ssh remove {key}`")));
            }
            // 只刪檔案的話，設定仍列出它，回合就開始不了
            if let Some((env, secret)) = secrets::env_secret(&name) {
                return Err(Error::new(format!("use `uran env secret unset {env} {secret}`")));
            }
            let before = crate::terms::Terms::load(&ctx.home);
            let had = secrets::is_set(&ctx.home, &name)?;
            secrets::unset(&ctx.home, &name)?;
            audit(ctx, json!({"key": "secret", "op": "unset", "name": name}));
            warn_would_block(&before, &crate::terms::Terms::load(&ctx.home));
            println!("{}", unset_notice(&name, had));
            Ok(())
        }
    }
}

/// 警告 B：這個變更讓 GitLab 任務停止處理 (只警告，變更照常儲存；之後由 core 阻擋)
fn warn_would_block(before: &crate::terms::Terms, after: &crate::terms::Terms) {
    if crate::terms::would_block(before, after) {
        eprintln!("[uran] warning: {}", crate::terms::WOULD_BLOCK_MESSAGE);
        eprintln!("[uran] {}", crate::sanitize::terminal_safe(&after.blocked_message()));
        eprintln!("[uran] see {}", crate::terms::LEGAL_URL);
    }
}

const AGENT_SECRETS: [&str; 2] = ["anthropic-api-key", "claude-oauth-token"];

/// `uran secret set` 的說明：何時改用新值 (`had`：原本就有值)。
/// agent 容器的環境變數來自 [`AGENT_SECRETS`]：容器持續執行，不會自己換掉舊值
fn set_notice(name: &str, had: bool) -> Option<String> {
    if AGENT_SECRETS.contains(&name) {
        return Some(
            "the agent container gets the new value on the next `uran start` or `uran agent` (recreated when no session is open); revoke the old value at its provider too"
                .into(),
        );
    }
    if name == "gitlab-bot-token" {
        return Some(
            "the core daemon and oberon use the new token after the next `uran start`; revoke the old token in GitLab too"
                .into(),
        );
    }
    if name == crate::github::KEY_SECRET {
        return Some(
            "the core daemon uses the new key after the next `uran start`; delete the old key in the GitHub App's settings, and the downloaded .pem file"
                .into(),
        );
    }
    had.then(|| db_notice(name)).flatten()
}

/// `uran secret unset` 的說明：哪些功能何時停止
fn unset_notice(name: &str, had: bool) -> String {
    if !had {
        return format!("{name} was not set");
    }
    let effect = match name {
        n if AGENT_SECRETS.contains(&n) => {
            "the agent container keeps it until the next `uran start` or `uran agent` (recreated when no session is open); revoke it at its provider too".to_string()
        }
        secrets::OLD_GITHUB_PAT => {
            "revoke it on GitHub too: agent containers started by an older uran keep it until they are recreated".to_string()
        },
        "gitlab-bot-token" => {
            "GitLab stops after the next `uran start` (oberon is removed); revoke the token in GitLab too".to_string()
        }
        crate::github::KEY_SECRET => {
            "GitHub stops after the next `uran start` (oberon-github is removed); delete the key in the GitHub App's settings too"
                .to_string()
        }
        "web-password" => {
            "the WebUI keeps the old password until the next `uran start`, which removes it; set a new one with `uran web passwd`"
                .to_string()
        }
        n => match db_notice(n) {
            Some(d) => format!("a new one is generated when the database is used; {d}"),
            None => return format!("removed {name}"),
        },
    };
    format!("removed {name}; {effect}")
}

/// 資料庫的密碼只在 volume 第一次建立時寫進資料庫 (`runtime/db/init/`)：之後改了，agent 就連不上
fn db_notice(name: &str) -> Option<String> {
    let role = match name {
        "db-agent-password" => "agent_db_user",
        "db-replica-password" => "uran_replica",
        "db-password" => "postgres",
        _ => return None,
    };
    Some(format!(
        "warning: an existing database keeps its old password, so the new one does not work until you change it there too (as postgres: ALTER ROLE {role} PASSWORD '...')"
    ))
}

/// 從 stdin 讀值；終端機時關閉回顯與行模式 (`stty -echo -icanon`：macOS 的行模式一行最多 1024 bytes，貼上更長的 token
/// 時後面的字與 Enter 都進不來)。值不可放在參數 (會留在 shell history 與 `ps`)。
pub(super) fn read_value(name: &str) -> Result<String> {
    // 多行的檔案：貼在終端機只會讀到第一行
    if name == crate::github::KEY_SECRET {
        if std::io::stdin().is_terminal() {
            return Err(Error::new(format!(
                "give the private key file of the GitHub App: uran secret set {name} < <file>.pem"
            )));
        }
        return crate::github::parse_key(&secrets::read_raw()?);
    }
    if !std::io::stdin().is_terminal() {
        return secrets::read_stdin();
    }
    // 先關閉回顯再顯示提示：看到提示後輸入的字一定不會回顯
    let stty = |args: &[&str]| process::succeeds_on_terminal(std::process::Command::new("stty").args(args));
    let echo_off = stty(&["-echo", "-icanon", "min", "1", "time", "0"]) || stty(&["-echo"]);
    eprint!("{name}: ");
    let _ = std::io::stderr().flush();
    let line = read_typed_line(std::io::stdin().lock());
    if echo_off {
        stty(&["echo", "icanon"]);
    }
    eprintln!();
    let line = String::from_utf8(line.map_err(|e| Error::io("stdin", e))?)
        .map_err(|_| Error::new("the value must be UTF-8 text"))?;
    secrets::validate(&line)
}

/// 讀到 Enter 或 Ctrl-D 為止；沒有行模式時自己處理 Backspace (一個字元) 與 Ctrl-U (整行)
fn read_typed_line(input: impl std::io::BufRead) -> std::io::Result<Vec<u8>> {
    let mut line = Vec::new();
    for b in input.bytes() {
        match b? {
            b'\n' | b'\r' | 0x04 => break,
            0x08 | 0x7f => while line.pop().is_some_and(|c: u8| c & 0xc0 == 0x80) {},
            0x15 => line.clear(),
            c => line.push(c),
        }
    }
    Ok(line)
}

/// 可設定的鍵；網路、套件、db、秘密各有自己的指令。
const KEYS: &[&str] = &[
    "engine",
    "auto_restart",
    "workspace",
    "agent.memory",
    "agent.cpus",
    "agent.git_user_name",
    "agent.git_user_email",
    "agent.image_max_age_days",
    "agent.apt_packages",
    "agent.lsp",
    "agent.npm_min_age_days",
    "agent.telemetry",
    "agent.git_discard",
    "agent.audit_source",
    "agent.decoys",
    "agent.decoy_locations",
    "updates.check",
    "backup.enabled",
    "backup.agent_files",
    "cleanup.package_cache_days",
    "cleanup.package_cache_min_gb",
    "cleanup.build_cache_days",
    "cleanup.tmp_days",
    "cleanup.trim_days",
    "db.create_databases",
    "sca.enabled",
    "sca.lookup",
    "sca.min_age_days",
    "sca.license_agpl",
    "sca.license_gpl",
    "sca.license_unknown",
    "sca.private",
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
    "agent.prevent_sleep",
    "agent.remote_control",
    "agent.browser_view",
    "agent.project_maps",
    "agent.vm_cache",
    "flows.enabled",
    "schedules.enabled",
    "gitlab.enabled",
    "gitlab.url",
    "gitlab.trigger_users",
    "gitlab.trusted_users",
    "gitlab.bot_username",
    "gitlab.branch_prefix",
    "gitlab.extra_branch_prefixes",
    "gitlab.poll_interval",
    "gitlab.mirror_retention_days",
    "gitlab.comment_visibility",
    "gitlab.comment_prefix",
    "gitlab.comment_suffix",
    "gitlab.projects",
    "gitlab.groups",
    "gitlab.allow.review_mr",
    "gitlab.allow.process_issue",
    "gitlab.allow.comment",
    "gitlab.allow.issue_update",
    "gitlab.allow.clone",
    "gitlab.allow.push",
    "gitlab.allow.create_mr",
    "gitlab.allow.approve",
    "gitlab.allow.mr_update",
    "gitlab.allow.claim",
    "gitlab.allow.pipeline",
    "gitlab.read.job_logs",
    "gitlab.read.exclude_jobs",
    "gitlab.read.images",
    "gitlab.allow.merge",
    "gitlab.mr.label",
    "gitlab.mr.triggers",
    "gitlab.mr.allow_untrusted_creators",
    "gitlab.mr.max_changed_files",
    "gitlab.mr.large_mr",
    "gitlab.mr.max_related",
    "gitlab.mr.comment_draft",
    "gitlab.mr.reviewed_note",
    "gitlab.mr.comments",
    "gitlab.mr.trigger_users",
    "gitlab.mr.trusted_users",
    "gitlab.issue.label",
    "gitlab.issue.triggers",
    "gitlab.issue.allow_untrusted_creators",
    "gitlab.issue.trigger_users",
    "gitlab.issue.trusted_users",
    "gitlab.issue.comments",
    "gitlab.approval.push_ci",
    "gitlab.approval.approve",
    "gitlab.approval.clone",
    "gitlab.approval.push",
    "gitlab.approval.create_mr",
    "gitlab.approval.comment",
    "gitlab.approval.issue_update",
    "gitlab.approval.mr_update",
    "gitlab.approval.claim",
    "gitlab.approval.pipeline",
    "gitlab.approval.merge",
    "gitlab.push_foreign",
    "gitlab.push_key_shapes",
    "gitlab.push_secrets",
    "gitlab.static_scan",
    "gitlab.push_ci_merge_base",
    "gitlab.push_merge_own_only",
    "gitlab.comment_filters.refs",
    "gitlab.comment_filters.links",
    "gitlab.comment_filters.mentions",
    "gitlab.comment_filters.embeds",
    "gitlab.force_push",
    "gitlab.force_push_branches",
    "gitlab.exclude.projects",
    "gitlab.exclude.groups",
    "gitlab.read_mr_out_of_scope",
    "gitlab.comment_any",
    "gitlab.label_any",
    "gitlab.repo_claude.keep",
    "gitlab.state_labels",
    "github.enabled",
    "github.app_id",
    "github.repos",
    "github.owners",
    "github.exclude",
    "github.public_repos",
    "github.branch_prefix",
    "github.extra_branch_prefixes",
    "github.force_push",
    "github.force_push_branches",
    "github.push_foreign",
    "github.push_key_shapes",
    "github.push_secrets",
    "github.static_scan",
    "github.allow.clone",
    "github.allow.push",
    "github.allow.create_pr",
    "github.approval.clone",
    "github.approval.push",
    "github.approval.push_ci",
    "github.approval.create_pr",
    "github.repo_claude.keep",
    "web.enabled",
    "web.port",
    "web.dev_port",
    "web.hostname",
    "web.user",
    "web.idle_minutes",
    "web.max_hours",
    "web.chat_minutes",
    "web.background_minutes",
    "permissions.redefine",
    "permissions.package_source",
    "web.self_wakes",
    "web.watch_wakes_per_day",
    "web.watch_pipelines",
    "web.chat_images",
    "web.suggest_replies",
    "web.reply",
    "web.agent_reply",
    "web.artifacts",
    "web.artifact_comments",
    "web.relay_words",
    "web.step_reminder",
    "web.search",
    "web.new_chat_agent",
    "web.text_app",
    "lobby.enabled",
    "lobby.mentions",
];

/// WebUI 能對一個鍵做什麼 (docs/web/README.md「設定」)。表外的鍵一律拒絕 (fail closed)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// 儲存即寫入 (放寬時稽核記 `loosening: true`)
    Direct,
    /// 存成提案，`uran confirm` 才套用
    Confirm,
    /// 只顯示
    ReadOnly,
}

/// WebUI 的級別表：[`KEYS`] 與 `db.enabled` 的每一個鍵都在這裡 (測試確認)。
const LEVELS: &[(&str, Level)] = &[
    ("engine", Level::Direct),
    // 開啟是放寬 (之後的放寬不必再手動重啟就生效)
    ("auto_restart", Level::Direct),
    ("workspace", Level::Confirm),
    ("agent.memory", Level::Direct),
    ("agent.cpus", Level::Direct),
    ("agent.git_user_name", Level::Direct),
    ("agent.git_user_email", Level::Direct),
    ("agent.image_max_age_days", Level::Direct),
    // 建置時以 root 執行套件的 install script
    ("agent.apt_packages", Level::ReadOnly),
    // 固定的三個語言；加入 csharp 是放寬 (稽核記 loosening)
    ("agent.lsp", Level::Direct),
    ("agent.npm_min_age_days", Level::Direct),
    ("agent.telemetry", Level::Direct),
    ("agent.git_discard", Level::Direct),
    // hook 的稽核沒有 OTel 完整 (拒絕的操作可能缺漏)：改為 hook 是放寬 (--yes，WebUI 稽核記 loosening)
    ("agent.audit_source", Level::Direct),
    // 關閉是放寬 (--yes，WebUI 稽核記 loosening)
    ("agent.decoys", Level::Direct),
    // 移除位置是放寬 (--yes，WebUI 稽核記 loosening)
    ("agent.decoy_locations", Level::Direct),
    // 只讀公開的版本資訊，端點固定
    ("updates.check", Level::Direct),
    ("backup.enabled", Level::Direct),
    ("backup.agent_files", Level::Direct),
    // 清的都能重新下載或建置；暫存檔只刪很久沒用的
    ("cleanup.package_cache_days", Level::Direct),
    ("cleanup.package_cache_min_gb", Level::Direct),
    ("cleanup.build_cache_days", Level::Direct),
    ("cleanup.tmp_days", Level::Direct),
    ("cleanup.trim_days", Level::Direct),
    ("agent.vm_cache", Level::Direct),
    ("sca.enabled", Level::Direct),
    ("sca.lookup", Level::Direct),
    ("sca.min_age_days", Level::Direct),
    ("sca.license_agpl", Level::Direct),
    ("sca.license_gpl", Level::Direct),
    ("sca.license_unknown", Level::Direct),
    ("sca.private", Level::Direct),
    // 關閉有規則在用的是放寬 (--yes，WebUI 稽核記 loosening)
    ("tool_scan.enabled", Level::Direct),
    ("tool_scan.commands", Level::Direct),
    ("tool_scan.scripts", Level::Direct),
    ("tool_scan.web", Level::Direct),
    ("tool_scan.mcp", Level::Direct),
    ("tool_scan.posts", Level::Direct),
    ("tool_scan.files", Level::Direct),
    ("tool_scan.results.enabled", Level::Direct),
    ("tool_scan.results.web", Level::Direct),
    ("tool_scan.results.mcp", Level::Direct),
    ("tool_scan.results.hosts", Level::Direct),
    ("tool_scan.results.output", Level::Direct),
    ("tool_scan.results.agents", Level::Direct),
    ("tool_scan.results.except", Level::Direct),
    ("tool_scan.results.hold_after_read", Level::Direct),
    ("tool_scan.results.overrides", Level::Direct),
    ("tool_scan.results.identity", Level::Direct),
    ("tool_scan.results.conceal", Level::Direct),
    ("tool_scan.results.exfil", Level::Direct),
    ("tool_scan.results.commands", Level::Direct),
    ("tool_scan.results.verdict", Level::Direct),
    ("tool_scan.results.hidden", Level::Direct),
    ("agent.prevent_sleep", Level::Direct),
    // 重新開啟是放寬 (--yes，WebUI 稽核記 loosening)
    ("agent.remote_control", Level::Direct),
    // 重新開啟是放寬：使用者可以接手 Agent 的瀏覽器，容器內多一個 DevTools 連線 (--yes，WebUI 稽核記 loosening)
    ("agent.browser_view", Level::Direct),
    ("agent.project_maps", Level::Direct),
    // 開啟是放寬：之後會自己開始 Agent 的回合 (--yes，WebUI 稽核記 loosening)
    ("flows.enabled", Level::Direct),
    ("schedules.enabled", Level::Direct),
    ("gitlab.enabled", Level::Direct),
    // 改網址時 bot token 會送到新的主機：終端機確認，套用時刪除 token
    ("gitlab.url", Level::Confirm),
    ("gitlab.trigger_users", Level::Direct),
    ("gitlab.trusted_users", Level::Direct),
    ("gitlab.bot_username", Level::Direct),
    ("gitlab.branch_prefix", Level::Direct),
    ("gitlab.extra_branch_prefixes", Level::Direct),
    ("gitlab.poll_interval", Level::Direct),
    // 刪的是可重新 fetch 的快取；使用中的不刪
    ("gitlab.mirror_retention_days", Level::Direct),
    ("gitlab.comment_visibility", Level::Direct),
    // 使用者自己的文字 (清洗後才加上)；quick action 由 config 的檢查拒絕
    ("gitlab.comment_prefix", Level::Direct),
    ("gitlab.comment_suffix", Level::Direct),
    ("gitlab.projects", Level::Direct),
    ("gitlab.groups", Level::Direct),
    ("gitlab.allow.review_mr", Level::Direct),
    ("gitlab.allow.process_issue", Level::Direct),
    ("gitlab.allow.comment", Level::Direct),
    ("gitlab.allow.issue_update", Level::Direct),
    ("gitlab.allow.clone", Level::Direct),
    ("gitlab.allow.push", Level::Direct),
    ("gitlab.allow.create_mr", Level::Direct),
    ("gitlab.allow.approve", Level::Direct),
    ("gitlab.allow.mr_update", Level::Direct),
    ("gitlab.allow.claim", Level::Direct),
    ("gitlab.allow.pipeline", Level::Direct),
    // 多給讀一種 job log、少一項排除是放寬 (--yes，WebUI 稽核記 loosening)
    ("gitlab.read.job_logs", Level::Direct),
    ("gitlab.read.exclude_jobs", Level::Direct),
    ("gitlab.read.images", Level::Direct),
    ("gitlab.allow.merge", Level::Direct),
    ("gitlab.mr.label", Level::Direct),
    ("gitlab.mr.triggers", Level::Direct),
    ("gitlab.mr.allow_untrusted_creators", Level::Direct),
    ("gitlab.mr.max_changed_files", Level::Direct),
    ("gitlab.mr.large_mr", Level::Direct),
    ("gitlab.mr.max_related", Level::Direct),
    ("gitlab.mr.comment_draft", Level::Direct),
    ("gitlab.mr.reviewed_note", Level::Direct),
    ("gitlab.mr.comments", Level::Direct),
    ("gitlab.mr.trigger_users", Level::Direct),
    ("gitlab.mr.trusted_users", Level::Direct),
    ("gitlab.issue.label", Level::Direct),
    ("gitlab.issue.triggers", Level::Direct),
    ("gitlab.issue.allow_untrusted_creators", Level::Direct),
    ("gitlab.issue.trigger_users", Level::Direct),
    ("gitlab.issue.trusted_users", Level::Direct),
    ("gitlab.issue.comments", Level::Direct),
    ("gitlab.approval.push_ci", Level::Direct),
    ("gitlab.approval.approve", Level::Direct),
    ("gitlab.approval.clone", Level::Direct),
    ("gitlab.approval.push", Level::Direct),
    ("gitlab.approval.create_mr", Level::Direct),
    ("gitlab.approval.comment", Level::Direct),
    ("gitlab.approval.issue_update", Level::Direct),
    ("gitlab.approval.mr_update", Level::Direct),
    ("gitlab.approval.claim", Level::Direct),
    ("gitlab.approval.pipeline", Level::Direct),
    ("gitlab.approval.merge", Level::Direct),
    ("gitlab.push_foreign", Level::Direct),
    ("gitlab.push_key_shapes", Level::Direct),
    ("gitlab.push_secrets", Level::Direct),
    ("gitlab.static_scan", Level::Direct),
    // 增加專案是放寬 (--yes，WebUI 稽核記 loosening)
    ("gitlab.push_ci_merge_base", Level::Direct),
    ("gitlab.push_merge_own_only", Level::Direct),
    ("gitlab.comment_filters.refs", Level::Direct),
    ("gitlab.comment_filters.links", Level::Direct),
    ("gitlab.comment_filters.mentions", Level::Direct),
    ("gitlab.comment_filters.embeds", Level::Direct),
    ("gitlab.force_push", Level::Direct),
    ("gitlab.force_push_branches", Level::Direct),
    ("gitlab.exclude.projects", Level::Direct),
    ("gitlab.exclude.groups", Level::Direct),
    ("gitlab.read_mr_out_of_scope", Level::Direct),
    ("gitlab.comment_any", Level::Direct),
    ("gitlab.label_any", Level::Direct),
    ("gitlab.repo_claude.keep", Level::Direct),
    ("gitlab.state_labels", Level::Direct),
    ("github.enabled", Level::Direct),
    ("github.app_id", Level::Direct),
    ("github.repos", Level::Direct),
    ("github.owners", Level::Direct),
    ("github.exclude", Level::Direct),
    ("github.public_repos", Level::Direct),
    ("github.branch_prefix", Level::Direct),
    ("github.extra_branch_prefixes", Level::Direct),
    ("github.force_push", Level::Direct),
    ("github.force_push_branches", Level::Direct),
    ("github.push_foreign", Level::Direct),
    ("github.push_key_shapes", Level::Direct),
    ("github.push_secrets", Level::Direct),
    ("github.static_scan", Level::Direct),
    ("github.allow.clone", Level::Direct),
    ("github.allow.push", Level::Direct),
    ("github.allow.create_pr", Level::Direct),
    ("github.approval.clone", Level::Direct),
    ("github.approval.push", Level::Direct),
    ("github.approval.push_ci", Level::Direct),
    ("github.approval.create_pr", Level::Direct),
    ("github.repo_claude.keep", Level::Direct),
    ("db.enabled", Level::Direct),
    // 開啟是放寬 (--yes，WebUI 稽核記 loosening)
    ("db.create_databases", Level::Direct),
    // WebUI 不能改自己的存取設定
    ("web.enabled", Level::ReadOnly),
    ("web.port", Level::ReadOnly),
    // HTTPS 轉送的 port：不影響能不能連到 WebUI
    ("web.dev_port", Level::Direct),
    ("web.hostname", Level::ReadOnly),
    ("web.user", Level::ReadOnly),
    // 登入的有效時間 (延長是放寬，稽核記 loosening)
    ("web.idle_minutes", Level::Direct),
    ("web.max_hours", Level::Direct),
    // 對話每個回合的時限 (延長是放寬，稽核記 loosening)
    ("web.chat_minutes", Level::Direct),
    ("web.background_minutes", Level::Direct),
    // 一次設定一組規則 (crate::permits::GROUPS)；放寬時稽核記 loosening
    ("permissions.redefine", Level::Direct),
    ("permissions.package_source", Level::Direct),
    // Agent 連續自己喚醒的次數 (提高是放寬，稽核記 loosening)
    ("web.self_wakes", Level::Direct),
    ("web.watch_wakes_per_day", Level::Direct),
    ("web.watch_pipelines", Level::Direct),
    ("web.chat_images", Level::Direct),
    ("web.suggest_replies", Level::Direct),
    ("web.reply", Level::Direct),
    ("web.agent_reply", Level::Direct),
    ("web.artifacts", Level::Direct),
    ("web.artifact_comments", Level::Direct),
    ("web.relay_words", Level::Direct),
    ("web.step_reminder", Level::Direct),
    ("web.search", Level::Direct),
    ("web.new_chat_agent", Level::Direct),
    // 固定的清單，都是文字編輯器
    ("web.text_app", Level::Direct),
    // 啟用與調高次數：Agent 可以互相 @ (放寬，稽核記 loosening)
    ("lobby.enabled", Level::Direct),
    ("lobby.mentions", Level::Direct),
];

/// 級別表的所有鍵
pub fn keys() -> impl Iterator<Item = &'static str> {
    LEVELS.iter().map(|(k, _)| *k)
}

/// 鍵的級別 (位元組完全相等)；表外為 `None`
pub fn level(key: &str) -> Option<Level> {
    LEVELS.iter().find(|(k, _)| *k == key).map(|(_, l)| *l)
}

/// WebUI 的寫入：級別表外或唯讀的鍵一律拒絕；`db.enabled` (CLI 為 `uran db enable|disable`) 也在這裡處理。
/// 其他鍵與 `uran config set|unset` 相同 ([`apply_set`])。
pub fn apply_web(cfg: &Config, key: &str, raw: Option<&str>) -> Result<Config> {
    match level(key) {
        Some(Level::Direct | Level::Confirm) => {}
        Some(Level::ReadOnly) => return Err(Error::new(format!("{key} is read-only in the WebUI"))),
        None => return Err(Error::new(format!("unknown key {key:?}"))),
    }
    if key == "db.enabled" {
        let mut new = cfg.clone();
        new.db.enabled = match raw {
            None | Some("false") => false,
            Some("true") => true,
            Some(_) => return Err(Error::new("db.enabled must be true or false")),
        };
        // 停用時一併移除永久轉送 (同 `uran db disable`)
        if !new.db.enabled {
            new.db.forward = None;
        }
        return Ok(new);
    }
    apply_set(cfg, key, raw)
}

/// 一次套用多個鍵 (同 [`apply_web`])，回傳每個鍵與套用它之後的設定，依實際套用的順序。
///
/// 每一步的結果都要合格；要等其他鍵先套用才合格的 (例如 `github.enabled` 要先有 `app_id`) 往後排，結果與送來的順序無關。
/// 排不下去時回最後一個的錯誤：`enabled` 在表單的最前面，真正填錯的在它之後。
pub fn apply_web_all<'a>(cfg: &Config, changes: &[(&'a str, Option<String>)]) -> Result<Vec<(&'a str, Config)>> {
    let mut steps: Vec<(&str, Config)> = Vec::with_capacity(changes.len());
    let mut waiting: Vec<_> = changes.iter().collect();
    while !waiting.is_empty() {
        let before = waiting.len();
        let mut last = None;
        waiting.retain(|(key, raw)| {
            let now = steps.last().map_or(cfg, |(_, c)| c);
            match apply_web(now, key, raw.as_deref()) {
                Ok(next) => {
                    steps.push((*key, next));
                    false
                }
                Err(e) => {
                    last = Some(e);
                    true
                }
            }
        });
        if let Some(e) = last.filter(|_| waiting.len() == before) {
            return Err(e);
        }
    }
    Ok(steps)
}

/// 鍵的目前值 (TOML)；未設定為 `None`。workspace 未設定時為實際使用的位置 (同 `uran config get`)。
pub fn current_value(cfg: &Config, key: &str) -> Option<toml::Value> {
    if let Some(m) = crate::permits::group_mode(cfg, key) {
        return Some(toml::Value::String(m.into()));
    }
    let table = to_table(cfg).ok()?;
    match get_path(&table, key) {
        Some(v) => Some(v.clone()),
        None if key == "workspace" => agent::workspace_path(cfg)
            .ok()
            .map(|p| toml::Value::String(p.display().to_string())),
        None => None,
    }
}

/// 字串以外的鍵：轉成設定檔的型別 (清單以 `,` 分隔，空字串為空清單)。
fn typed_value(key: &str, raw: &str) -> Result<toml::Value> {
    let list = || raw.split(',').map(str::trim).filter(|s| !s.is_empty());
    let field = key.rsplit('.').next().unwrap_or(key);
    let boolean = key.starts_with("gitlab.allow.")
        || key.starts_with("github.allow.")
        || (key.starts_with("gitlab.comment_filters.") && field != "mentions")
        || matches!(
            field,
            "enabled"
                | "allow_untrusted_creators"
                | "telemetry"
                | "state_labels"
                | "static_scan"
                | "lookup"
                | "decoys"
                | "comment_draft"
                | "check"
                | "reviewed_note"
                | "prevent_sleep"
                | "remote_control"
                | "browser_view"
                | "project_maps"
                | "vm_cache"
                | "agent_files"
                | "chat_images"
                | "suggest_replies"
                | "reply"
                | "agent_reply"
                | "artifacts"
                | "artifact_comments"
                | "relay_words"
                | "step_reminder"
                | "search"
                | "auto_restart"
                | "create_databases"
        );
    // 同名的欄位：`gitlab.comment_filters.mentions` 是文字，`lobby.mentions` 是數字
    let field = if key == "lobby.mentions" { key } else { field };
    Ok(match field {
        _ if boolean => match raw {
            "true" => toml::Value::Boolean(true),
            "false" => toml::Value::Boolean(false),
            _ => return Err(Error::new(format!("{key} must be true or false"))),
        },
        // 專案：數字為 id，其他為路徑 (或 `*`)
        "projects" | "push_ci_merge_base" | "push_merge_own_only" => toml::Value::Array(
            list()
                .map(|p| match p.parse::<u32>() {
                    Ok(n) => toml::Value::Integer(n.into()),
                    Err(_) => toml::Value::String(p.to_string()),
                })
                .collect(),
        ),
        // 以空白或 `,` 分隔；重複的名稱只留第一個 (名稱由 apply_set 的 check_apt_packages、check_lsp 檢查)
        "apt_packages" | "lsp" | "decoy_locations" | "triggers" => {
            let mut names: Vec<&str> = Vec::new();
            for n in raw
                .split(|c: char| c.is_ascii_whitespace() || c == ',')
                .filter(|s| !s.is_empty())
            {
                if !names.contains(&n) {
                    names.push(n);
                }
            }
            toml::Value::Array(names.into_iter().map(|n| toml::Value::String(n.to_string())).collect())
        }
        "trigger_users"
        | "trusted_users"
        | "groups"
        | "keep"
        | "force_push_branches"
        | "exclude_jobs"
        | "extra_branch_prefixes"
        | "repos"
        | "owners"
        | "exclude"
        | "private" => toml::Value::Array(list().map(|a| toml::Value::String(a.to_string())).collect()),
        "app_id" => toml::Value::Integer(
            Some(raw)
                .filter(|r| (1..=12).contains(&r.len()) && r.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|r| r.parse::<i64>().ok())
                .ok_or_else(|| Error::new(format!("{key} must be the numeric App ID of your GitHub App")))?,
        ),
        "port" | "dev_port" => toml::Value::Integer(
            Some(raw)
                .filter(|r| !r.is_empty() && r.len() <= 5 && r.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|r| r.parse::<u16>().ok())
                .ok_or_else(|| Error::new(format!("{key} must be a port number (1024..=65535)")))?
                .into(),
        ),
        "image_max_age_days"
        | "npm_min_age_days"
        | "min_age_days"
        | "mirror_retention_days"
        | "package_cache_days"
        | "build_cache_days"
        | "tmp_days"
        | "trim_days" => toml::Value::Integer(
            Some(raw)
                .filter(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|r| r.parse::<u32>().ok())
                .ok_or_else(|| Error::new(format!("{key} must be a number of days (0 disables)")))?
                .into(),
        ),
        "idle_minutes"
        | "max_hours"
        | "chat_minutes"
        | "background_minutes"
        | "self_wakes"
        | "watch_wakes_per_day"
        | "package_cache_min_gb"
        | "lobby.mentions" => toml::Value::Integer(
            Some(raw)
                .filter(|r| !r.is_empty() && r.len() <= 5 && r.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|r| r.parse::<i64>().ok())
                .ok_or_else(|| Error::new(format!("{key} must be a number")))?,
        ),
        "max_related" => toml::Value::Integer(
            raw.parse::<u32>()
                .map_err(|_| Error::new("gitlab.mr.max_related must be a number of merge requests"))?
                .into(),
        ),
        "max_changed_files" => toml::Value::Integer(
            raw.parse::<u32>()
                .map_err(|_| Error::new("gitlab.mr.max_changed_files must be a number of files"))?
                .into(),
        ),
        "poll_interval" => toml::Value::Integer(
            raw.parse::<u32>()
                .map_err(|_| Error::new("gitlab.poll_interval must be a number of seconds"))?
                .into(),
        ),

        _ => toml::Value::String(raw.to_string()),
    })
}

/// GitLab 的範圍或能力是否變大：新增專案或群組、開啟能力、允許不受信任的建立者、新的觸發 label。
fn gitlab_widened(o: &crate::config::GitlabConfig, n: &crate::config::GitlabConfig) -> bool {
    let label_new = |o: &str, n: &str| !n.is_empty() && !n.eq_ignore_ascii_case(o);
    n.projects.iter().any(|p| !o.projects.contains(p))
        || n.groups
            .iter()
            .any(|g| !o.groups.iter().any(|x| x.eq_ignore_ascii_case(g)))
        || n.allow
            .entries()
            .iter()
            .zip(o.allow.entries())
            .any(|((_, new), (_, old))| *new && !old)
        || (n.mr.allow_untrusted_creators && !o.mr.allow_untrusted_creators)
        || (n.issue.allow_untrusted_creators && !o.issue.allow_untrusted_creators)
        // 新的觸發 label：範圍內帶這個 label 的 MR／Issue 都會成為任務
        || label_new(&o.mr.label, &n.mr.label)
        || label_new(&o.issue.label, &n.issue.label)
        // 多開一種 To-Do 觸發
        || n.mr.triggers.iter().any(|t| !o.mr.triggers.contains(t))
        || n.issue.triggers.iter().any(|t| !o.issue.triggers.contains(t))
        // 大 MR：照常審查、或提高上限 (更大的 MR 不經確認就交給 agent)
        || (n.mr.large_mr == "review" && o.mr.large_mr != "review")
        || n.mr.max_changed_files > o.mr.max_changed_files
        // 一次請求更多相關 MR (仍需逐次核准，但一次交給 agent 的 MR 變多)
        || n.mr.max_related > o.mr.max_related
        // MR 的留言從 draft (使用者送出) 改為直接發出
        || (o.mr.comment_draft && !n.mr.comment_draft)
        // 留言：deny → ask (先審核)、ask → allow (直接送出)
        || policy_rank(&n.mr.comments) > policy_rank(&o.mr.comments)
        || policy_rank(&n.issue.comments) > policy_rank(&o.issue.comments)
        // 保留更多 repo 的 Claude 設定 (agent 會讀到 repo 作者寫的設定)
        || n.repo_claude.keep.iter().any(|l| !o.repo_claude.keep.contains(l))
        // Agent 讀得到更多 job 的 log
        || log_rank(&n.read.job_logs) > log_rank(&o.read.job_logs)
        || o.read.exclude_jobs.iter().any(|p| !n.read.exclude_jobs.contains(p))
        // Agent 看得到更多人貼的圖片
        || image_rank(&n.read.images) > image_rank(&o.read.images)
        // 排除清單少了項目 (範圍變大)
        || o.exclude.projects.iter().any(|p| !n.exclude.projects.contains(p))
        || o.exclude
            .groups
            .iter()
            .any(|g| !n.exclude.groups.iter().any(|x| x.eq_ignore_ascii_case(g)))
        // 範圍外的 MR 從拒絕改為可申請核准
        || (n.read_mr_out_of_scope == "ask" && o.read_mr_out_of_scope != "ask")
        // 對任一 MR、Issue 留言：deny → ask、ask → allow
        || policy_rank(&n.comment_any) > policy_rank(&o.comment_any)
        // 改任一 MR、Issue 的 label：deny → ask、ask → allow
        || policy_rank(&n.label_any) > policy_rank(&o.label_any)
        // push 到別人的分支：deny → ask、ask → allow
        || policy_rank(&n.push_foreign) > policy_rank(&o.push_foreign)
        // push 的 key 形狀從擋下改為只通知
        || (n.push_key_shapes == "notify" && o.push_key_shapes != "notify")
        // push 含已設定的秘密：block → ask → notify
        || secret_rank(&n.push_secrets) > secret_rank(&o.push_secrets)
        // 不再自動靜態掃描 (少了給你與 agent 的提示)
        || (o.static_scan && !n.static_scan)
        // push 的 CI 比對、merge 掃描放寬的專案變多
        || crate::config::projects_added(&o.push_ci_merge_base, &n.push_ci_merge_base)
        || crate::config::projects_added(&o.push_merge_own_only, &n.push_merge_own_only)
        // 留言的清洗規則關閉、mention 範圍變大
        || (!n.comment_filters.refs && o.comment_filters.refs)
        || (!n.comment_filters.links && o.comment_filters.links)
        || (!n.comment_filters.embeds && o.comment_filters.embeds)
        || mention_rank(&n.comment_filters.mentions) > mention_rank(&o.comment_filters.mentions)
}

/// `gitlab.comment_filters.mentions` 的寬鬆程度 (不認得的當最寬，fail closed)
fn mention_rank(v: &str) -> usize {
    crate::config::MENTION_MODES
        .iter()
        .position(|x| *x == v)
        .unwrap_or(usize::MAX)
}

/// `gitlab.read.job_logs` 的寬鬆程度 (不認得的當最寬，fail closed)
fn log_rank(v: &str) -> usize {
    crate::config::JOB_LOG_MODES
        .iter()
        .position(|x| *x == v)
        .unwrap_or(usize::MAX)
}

/// `gitlab.read.images` 的寬鬆程度 (不認得的當最寬，fail closed)
fn image_rank(v: &str) -> usize {
    crate::config::IMAGE_MODES
        .iter()
        .position(|x| *x == v)
        .unwrap_or(usize::MAX)
}

/// 改變 agent 可寫的範圍：workspace 移到預設以外的位置。
fn workspace_moved(old: &Config, new: &Config) -> bool {
    new.workspace != old.workspace && new.workspace.is_some()
}

/// agent image 多了套件 (agent 可用的工具變多；套件的 postinst 在建置時以 root 執行)。
fn apt_packages_added(old: &Config, new: &Config) -> bool {
    new.agent
        .apt_packages
        .iter()
        .any(|p| !old.agent.apt_packages.contains(p))
}

/// 加入會執行 repo 程式的 LSP 語言 (C#：載入專案時跑 MSBuild)。
fn lsp_runs_repo_code_added(old: &Config, new: &Config) -> bool {
    let has = |c: &Config| c.agent.lsp.iter().any(|l| l == crate::config::LSP_RUNS_REPO_CODE);
    has(new) && !has(old)
}

/// npm 冷卻期縮短 (更快裝到剛發佈、可能尚未被發現的惡意版本)。
fn npm_cooldown_shortened(old: &Config, new: &Config) -> bool {
    new.agent.npm_min_age_days < old.agent.npm_min_age_days
}

/// Environment 實際的網域或套件變多。
fn environments_widened(old: &Config, new: &Config) -> bool {
    crate::agents::environment_names(&new.environments).iter().any(|n| {
        let (Some(a), b) = (
            crate::agents::environment(&new.environments, n),
            crate::agents::environment(&old.environments, n),
        ) else {
            return false;
        };
        super::envs::loosened(old, &b.cloned().unwrap_or_default(), a)
    })
}

/// WebUI 啟用或改 port、網域 (在本機開放管理介面；網域改變時 Origin 比對的對象也跟著變)。
fn web_opened(old: &Config, new: &Config) -> bool {
    new.web.enabled && (!old.web.enabled || new.web.port != old.web.port || new.web.hostname != old.web.hostname)
}

/// `deny` < `ask` < `allow`：數字越大越寬鬆 (不認得的值視為最嚴格)
fn policy_rank(p: &str) -> u8 {
    match p {
        "allow" => 2,
        "ask" => 1,
        _ => 0,
    }
}

/// `gitlab.push_secrets` 由嚴到寬
fn secret_rank(p: &str) -> u8 {
    match p {
        "notify" => 2,
        "ask" => 1,
        _ => 0,
    }
}

/// git 的放寬：force push 或丟棄變更的政策變寬、可以 force push 的分支變多 (含清空清單回到預設以外的情況)
fn git_loosened(old: &Config, new: &Config) -> bool {
    let force = |o: &GitlabConfig, n: &GitlabConfig| {
        policy_rank(&n.force_push) > policy_rank(&o.force_push)
            || n.force_push_patterns()
                .iter()
                .any(|p| !o.force_push_patterns().contains(p))
    };
    force(&old.gitlab, &new.gitlab)
        || force(&old.github.view(), &new.github.view())
        || policy_rank(&new.agent.git_discard) > policy_rank(&old.agent.git_discard)
}

/// WebUI 的登入維持更久 (閒置或登入上限延長)，或對話的回合時限延長、自己喚醒的次數提高 (agent 無人看管地跑更久)。
fn web_session_longer(old: &Config, new: &Config) -> bool {
    new.web.idle_minutes > old.web.idle_minutes
        || new.web.max_hours > old.web.max_hours
        || new.web.chat_minutes > old.web.chat_minutes
        || new.web.self_wakes > old.web.self_wakes
        || new.web.watch_wakes_per_day > old.web.watch_wakes_per_day
        || new.web.watch_pipelines.and(old.web.watch_pipelines) != new.web.watch_pipelines
}

/// 大廳的 Agent 可以互相 @ 更多次 (含啟用大廳)
fn lobby_relays_more(old: &Config, new: &Config) -> bool {
    new.lobby.relay() > old.lobby.relay()
}

/// 自動重啟開啟：之後放寬的設定不必有人重啟就生效
fn auto_restart_enabled(old: &Config, new: &Config) -> bool {
    new.auto_restart && !old.auto_restart
}

/// Agent 改成配額重置後自動續跑 (`agents.<名稱>.quota_resume = "auto"`，含省略)
fn quota_resume_loosened(old: &Config, new: &Config) -> bool {
    new.agents
        .iter()
        .any(|(name, a)| old.agents.get(name).is_some_and(|o| o.quota_resume_loosens(a)))
}

/// 開啟遠端控制：總開關 (`agent.remote_control`)，或 Agent 的 `agents.<名稱>.remote` (新增的 Agent 一併帶著也算)
fn remote_enabled(old: &Config, new: &Config) -> bool {
    (new.agent.remote_control && !old.agent.remote_control)
        || new
            .agents
            .iter()
            .any(|(name, a)| old.agents.get(name).map_or(a.remote, |o| o.remote_loosens(a)))
}

/// 重新開啟瀏覽器畫面：Chromium 多開 DevTools 連線，使用者可以接手
fn browser_view_enabled(old: &Config, new: &Config) -> bool {
    new.agent.browser_view && !old.agent.browser_view
}

/// Agent 可以建立 database：也能刪除其他 Agent 建立的
fn databases_opened(old: &Config, new: &Config) -> bool {
    new.db.create_databases && !old.db.create_databases
}

/// Claude Code 的使用統計開啟 (使用資料送到 Anthropic)。
fn telemetry_enabled(old: &Config, new: &Config) -> bool {
    new.agent.telemetry && !old.agent.telemetry
}

/// 放寬的變更 (需 `--yes`)：workspace 移到預設以外的位置；agent image 加入套件、載入 C# LSP 或縮短 npm 冷卻期；GitLab 的啟用、改網址、bot 或分支前綴、
/// 加入觸發者或信任的使用者、擴大範圍、改為公開留言。
pub fn loosening(old: &Config, new: &Config) -> bool {
    workspace_moved(old, new)
        || apt_packages_added(old, new)
        || lsp_runs_repo_code_added(old, new)
        || npm_cooldown_shortened(old, new)
        || telemetry_enabled(old, new)
        || auto_restart_enabled(old, new)
        || lobby_relays_more(old, new)
        || audit_from_hook(old, new)
        || decoys_reduced(old, new)
        || environments_widened(old, new)
        || sca_loosened(old, new)
        || new.tool_scan.loosens(&old.tool_scan)
        || web_opened(old, new)
        || web_session_longer(old, new)
        || git_loosened(old, new)
        || crate::permits::loosened(old, new)
        || crate::uplink::guests(new).any(|(n, e)| e.loosens(old.hosts.get(n).and_then(|h| h.egress.as_ref())))
        || new
            .agents
            .iter()
            .any(|(name, a)| old.agents.get(name).is_some_and(|o| o.pending_loosens(a)))
        || quota_resume_loosened(old, new)
        || remote_enabled(old, new)
        || browser_view_enabled(old, new)
        || databases_opened(old, new)
        || crate::features::turned_on(old, new)
        || new.agents.keys().filter(|a| old.agents.contains_key(*a)).any(|a| {
            let before = crate::permits::approves(old, a);
            crate::permits::approves(new, a).iter().any(|n| !before.contains(n))
                || old.agents[a].conduct.loosens(&new.agents[a].conduct)
        })
        || connector_loosened(&old.gitlab, &new.gitlab)
        || connector_loosened(&old.github.view(), &new.github.view())
}

/// connector (`[gitlab]`、`[github]`) 的放寬
fn connector_loosened(o: &GitlabConfig, n: &GitlabConfig) -> bool {
    (n.enabled && !o.enabled)
        || (n.url != o.url && !n.url.is_empty())
        || (n.bot_username != o.bot_username && !n.bot_username.is_empty())
        || n.branch_prefix != o.branch_prefix
        || n.extra_branch_prefixes.iter().any(|p| !o.extra_branch_prefixes.contains(p))
        // 每一類實際使用的名單 (類型自己的或全域的) 多了人
        || ["mr", "issue"].iter().any(|k| {
            added(n.trigger_list(k), o.trigger_list(k)) || added(n.trusted_list(k), o.trusted_list(k))
        })
        || added(&n.trigger_users, &o.trigger_users)
        || added(&n.trusted_users, &o.trusted_users)
        || gitlab_widened(o, n)
        || match (&o.github, &n.github) {
            (Some(a), Some(b)) => (b.id != a.id && b.id != 0) || (b.public_allow && !a.public_allow),
            _ => false,
        }
        || (n.comment_visibility == "public" && o.comment_visibility != "public")
        || n.approval
            .entries()
            .iter()
            .zip(o.approval.entries())
            .any(|((_, new), (_, old))| *new == "auto" && old != "auto")
}

/// 套件檢查變少，或多送出套件名稱
fn sca_loosened(old: &Config, new: &Config) -> bool {
    let (o, n) = (&old.sca, &new.sca);
    let rank = |m: &str| crate::config::LICENSE_MODES.iter().position(|x| *x == m);
    (o.enabled && !n.enabled)
        || (n.lookup && !o.lookup)
        || n.min_age_days < o.min_age_days
        || o.licenses()
            .iter()
            .zip(n.licenses())
            .any(|((_, o), (_, n))| rank(n) < rank(o))
        // 少一個：名稱會送出去；多一個：那些套件不再上網查
        || o.private.iter().any(|p| !n.private.contains(p))
        || n.private.iter().any(|p| !o.private.contains(p))
}

/// 誘餌檔關閉或位置變少 (agent 亂翻檔案時較不會被發現)。
fn decoys_reduced(old: &Config, new: &Config) -> bool {
    let kept = new.agent.decoy_location_list();
    (old.agent.decoys && !new.agent.decoys) || old.agent.decoy_location_list().iter().any(|l| !kept.contains(l))
}

/// tool 稽核改由 agent 容器內的 hook 產生。
fn audit_from_hook(old: &Config, new: &Config) -> bool {
    old.agent.audit_source != "hook" && new.agent.audit_source == "hook"
}

/// [`loosening`] 的說明 (接在設定鍵之後)
pub(super) fn loosening_what(old: &Config, new: &Config) -> &'static str {
    if workspace_moved(old, new) {
        "moves the directory the agent can write"
    } else if apt_packages_added(old, new) {
        "adds packages to the agent image (their install scripts run as root at build time)"
    } else if lsp_runs_repo_code_added(old, new) {
        "loads the C# language server, which runs MSBuild and the targets of every C# project it opens (repo code)"
    } else if npm_cooldown_shortened(old, new) {
        "shortens the npm cooldown (newly published, possibly malicious versions get installed sooner)"
    } else if web_opened(old, new) {
        "opens the WebUI (an admin page for this system) on localhost"
    } else if telemetry_enabled(old, new) {
        "sends Claude Code usage data to Anthropic"
    } else if auto_restart_enabled(old, new) {
        "applies later settings, including looser ones, without anyone running `uran start`"
    } else if lobby_relays_more(old, new) {
        "lets agents in the lobby start turns of other agents by mentioning them"
    } else if decoys_reduced(old, new) {
        "removes decoy files, so an agent that searches for credentials is less likely to be noticed"
    } else if audit_from_hook(old, new) {
        "audits tools and prompts from a hook instead of OpenTelemetry (denials are recorded only with the next prompt)"
    } else if sca_loosened(old, new) {
        "reports less about dependencies, or sends more package names to registries and deps.dev"
    } else if new.tool_scan.loosens(&old.tool_scan) {
        "checks less of what agents send out or read (uran scan)"
    } else if web_session_longer(old, new) {
        "keeps WebUI logins valid or unattended chat turns running for longer"
    } else if quota_resume_loosened(old, new) {
        "lets core start agent turns by itself after a subscription quota resets (quota_resume = auto)"
    } else if remote_enabled(old, new) {
        "lets the claude.ai account operate the agent from other devices (Remote Control)"
    } else if browser_view_enabled(old, new) {
        "opens a DevTools port inside the agent container so that you can watch and take over its browser"
    } else if databases_opened(old, new) {
        "lets agents create databases, and drop the ones that other agents created (they share one account)"
    } else if crate::features::turned_on(old, new) {
        "turns on a feature that starts agent turns by itself (flows, schedules or the lobby)"
    } else if git_loosened(old, new) {
        "allows more force pushes or discarding of git changes"
    } else if new.gitlab.comment_visibility == "public" && old.gitlab.comment_visibility != "public" {
        "makes the bot's comments visible to everyone who can see the merge request or issue (not only project members)"
    } else if new.gitlab != old.gitlab {
        "widens what the GitLab connector may read or post"
    } else if new.github.public_repos == "allow" && old.github.public_repos != "allow" {
        "lets agents push and open pull requests in public GitHub repositories without asking (everyone can see them at once)"
    } else if new.github != old.github {
        "widens what the GitHub connector may read or write"
    } else {
        "allows agents to do more than before"
    }
}

/// `new` 有 `old` 沒有的名稱 (只差 ASCII 大小寫視為相同)
fn added(new: &[String], old: &[String]) -> bool {
    new.iter().any(|a| !old.iter().any(|b| b.eq_ignore_ascii_case(a)))
}

fn to_table(cfg: &Config) -> Result<toml::Table> {
    match toml::Value::try_from(cfg).map_err(|e| Error::new(e.to_string()))? {
        toml::Value::Table(t) => Ok(t),
        _ => Err(Error::new("settings must be a table")),
    }
}

/// `a.b.c` 形式的鍵。
fn get_path<'a>(table: &'a toml::Table, key: &str) -> Option<&'a toml::Value> {
    let mut parts = key.split('.');
    let mut v = table.get(parts.next()?)?;
    for p in parts {
        v = v.as_table()?.get(p)?;
    }
    Some(v)
}

/// `uran config get` 列出、但由其他指令管理的設定：該用的指令
fn other_command(key: &str) -> Option<&'static str> {
    Some(match key.split('.').next()? {
        "db" => "`uran db enable` or `uran db disable`",
        "network" | "network_paused" => "`uran network allow|remove|pause|resume`",
        "package" => "`uran package allow|remove|pause|resume` or `uran package upstream`",
        "permissions" => "`uran permission set|unset`",
        "agents" => "`uran agent <name> --model|--modes|…` or the WebUI",
        "environments" => "`uran env add|set|remove`",
        _ => return None,
    })
}

/// `uran config get <key>` 沒有值時：認得的鍵 (含一整段，例如 `gitlab.mr`) 為未設定，否則是打錯
fn no_value(key: &str) -> Error {
    let section = format!("{key}.");
    if key == "gitlab.since"
        || other_command(key).is_some()
        || KEYS.iter().any(|k| *k == key || k.starts_with(&section))
    {
        Error::new(format!("{key} is not set"))
    } else {
        Error::new(format!("unknown key {key:?}; see `uran config get`"))
    }
}

/// 設定一個鍵 (`raw` 為 `None` 時恢復預設值)：格式檢查後回傳新設定 (呼叫端存檔)。
pub fn apply_set(cfg: &Config, key: &str, raw: Option<&str>) -> Result<Config> {
    if !KEYS.contains(&key) {
        return Err(match other_command(key) {
            Some(cmd) => Error::new(format!("{key} is not set with `uran config`; use {cmd}")),
            None => Error::new(format!("unknown key {key:?}; see `uran config get`")),
        });
    }
    if raw.is_some_and(|r| r.chars().any(char::is_control)) {
        return Err(Error::new("value must not contain control characters"));
    }
    if let Some(new) = crate::permits::set_group(cfg, key, raw) {
        return new;
    }
    let mut table = to_table(cfg)?;
    let parts: Vec<&str> = key.split('.').collect();
    let (field, sections) = parts.split_last().ok_or_else(|| Error::new("empty key"))?;
    let mut t = &mut table;
    for section in sections {
        t = t
            .entry(section.to_string())
            .or_insert_with(|| toml::Value::Table(toml::Table::new()))
            .as_table_mut()
            .ok_or_else(|| Error::new(format!("{section} is not a table")))?;
    }
    match raw {
        Some(raw) => {
            t.insert(field.to_string(), typed_value(key, raw)?);
        }
        None => {
            t.remove(*field);
        }
    }
    let mut new = Config::from_current(table)?;
    // 讀取時不檢查的欄位：寫入前檢查 (存檔時也會再檢查)
    crate::config::check_apt_packages(&new.agent.apt_packages)?;
    crate::config::check_lsp(&new.agent.lsp)?;
    crate::config::check_decoy_locations(&new.agent.decoy_locations)?;
    // 第一次啟用時記下時間：之前就存在的 To-Do 不處理
    if new.gitlab.enabled && new.gitlab.since.is_empty() {
        new.gitlab.since = crate::time::rfc3339(crate::time::now_ms());
    }
    Ok(new)
}

pub fn config(ctx: &mut Context, cmd: ConfigCmd) -> Result<()> {
    match cmd {
        ConfigCmd::Get { key } => {
            let mut table = to_table(&ctx.cfg)?;
            // 未設定的 workspace 顯示實際使用的位置
            if !table.contains_key("workspace")
                && let Ok(p) = agent::workspace_path(&ctx.cfg)
            {
                table.insert("workspace".into(), toml::Value::String(p.display().to_string()));
            }
            match key {
                None => print!("{}", toml::to_string(&table).map_err(|e| Error::new(e.to_string()))?),
                Some(k) => match current_value(&ctx.cfg, &k) {
                    Some(v) => println!("{v}"),
                    None => return Err(no_value(&k)),
                },
            }
            Ok(())
        }
        ConfigCmd::Set { key, value, yes } => {
            // core daemon (WebUI) 也會寫 settings.toml：取得鎖後重讀，不蓋掉對方剛存的變更
            let _lock = super::policy::lock_and_reload(ctx)?;
            let new = apply_set(&ctx.cfg, &key, Some(&value))?;
            save(ctx, &key, new, yes, json!({"key": key, "op": "set", "value": value}))
        }
        ConfigCmd::Unset { key, yes } => {
            let _lock = super::policy::lock_and_reload(ctx)?;
            let new = apply_set(&ctx.cfg, &key, None)?;
            save(ctx, &key, new, yes, json!({"key": key, "op": "unset"}))
        }
        ConfigCmd::Edit { target } => edit_claude(ctx, target),
        ConfigCmd::Migrate { yes } => migrate(ctx, yes),
    }
}

/// `uran config migrate [--yes]`
fn migrate(ctx: &mut Context, yes: bool) -> Result<()> {
    let Some(p) = ctx.cfg.pending_migration.clone() else {
        println!("settings.toml is up to date");
        return Ok(());
    };
    let reason = crate::sanitize::terminal_safe(&p.reason);
    if !yes {
        println!(
            "pending migration {} {}:\n{reason}\nrun `uran config migrate --yes` to apply it",
            p.id, p.name
        );
        return Ok(());
    }
    Config::migrate_confirmed(&ctx.home)?;
    ctx.cfg = Config::load(&ctx.home)?;
    audit(
        ctx,
        json!({"op": "migrate", "migration": p.id, "name": p.name, "loosening": true}),
    );
    // GitLab 等設定改變：daemon 以新的設定重新啟動
    agent::stop_daemon_until_start(ctx)?;
    println!("applied {} {}; applies on the next `uran start`", p.id, p.name);
    Ok(())
}

/// 編輯器：`$VISUAL`、`$EDITOR` (可含參數，以空白分隔；不經 shell)，都沒有時用 `vi`。
fn editor() -> Vec<String> {
    ["VISUAL", "EDITOR"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .map(|v| v.split_whitespace().map(str::to_string).collect::<Vec<_>>())
        .find(|v| !v.is_empty())
        .unwrap_or_else(|| vec!["vi".into()])
}

/// `uran config edit claude|claude-settings`：編輯暫存複本，存檔後檢查格式；沒問題才取代原檔，
/// 有錯或編輯期間原檔被別人改過時不取代，編輯的內容留在 `<檔名>.rejected` 供修正。之後的 `uran start` 依內容重建 agent 容器。
fn edit_claude(ctx: &Context, target: EditTarget) -> Result<()> {
    use crate::claude;
    let dir = claude::ensure(&ctx.home)?;
    let name = match target {
        EditTarget::Claude => claude::MEMORY,
        EditTarget::ClaudeSettings => claude::SETTINGS,
    };
    let path = dir.join(name);
    let before = std::fs::read(&path).map_err(|e| Error::io(path.display(), e))?;
    let tmp = dir.join(format!(".{name}.edit"));
    let _ = std::fs::remove_file(&tmp);
    home::write_atomic(&tmp, &before)?;
    let cmd = editor();
    let status = std::process::Command::new(&cmd[0])
        .args(&cmd[1..])
        .arg(&tmp)
        .status()
        .map_err(|e| Error::io(format!("failed to run editor {:?} (set $EDITOR)", cmd[0]), e));
    let result = (|| {
        let status = status?;
        if !status.success() {
            return Err(Error::new(format!("editor exited with {status}; {name} is unchanged")));
        }
        let after = std::fs::read(&tmp).map_err(|e| Error::io(tmp.display(), e))?;
        if after == before {
            println!("{name}: no changes");
            return Ok(false);
        }
        // 暫存檔本身 (一般檔案、權限、大小、UTF-8、settings.json 的格式) 通過才取代原檔
        let keep = |e: Error| {
            let rejected = dir.join(format!("{name}.rejected"));
            match home::write_atomic(&rejected, &after) {
                Ok(()) => Error::new(format!(
                    "{name}: {}; your edit was not applied and is saved in {}",
                    e.0,
                    rejected.display()
                )),
                Err(w) => w,
            }
        };
        claude::check_file(&tmp, name).map_err(keep)?;
        // 編輯期間 (沒有鎖) WebUI、`uran claude add` 可能改了同一個檔案：鎖內重讀，不蓋掉對方的變更
        let _lock = crate::lock::Lock::wait_at(
            &ctx.path(crate::lock::START_FILE),
            "another uran is starting services",
            30,
        )
        .and_then(|l| match std::fs::read(&path) {
            Ok(now) if now == before => Ok(l),
            Ok(_) => Err(Error::new(format!(
                "{name} was changed by something else while you were editing"
            ))),
            Err(e) => Err(Error::io(path.display(), e)),
        })
        .map_err(keep)?;
        // 取代後整個目錄仍在總大小內 (取代後才檢查的話，超過時之後都不能啟動)
        let (files, bytes) = claude::tree_size(&claude::read(&ctx.home).map_err(keep)?);
        claude::check_size((files, bytes - before.len() as u64 + after.len() as u64)).map_err(keep)?;
        std::fs::rename(&tmp, &path).map_err(|e| Error::io(path.display(), e))?;
        claude::check(&dir)?;
        Ok(true)
    })();
    let _ = std::fs::remove_file(&tmp);
    if result? {
        audit(ctx, json!({"key": format!("claude/{name}"), "op": "edit"}));
        println!(
            "saved {}; run `uran start` to apply it to the agent (the agent container is recreated when no session is open)",
            path.display()
        );
    }
    Ok(())
}

/// `uran config set|unset` 存檔後的說明：何時生效 (docs/configuration.md、docs/gitlab/configuration.md)
pub(super) fn set_effect(key: &str) -> &'static str {
    match key {
        "agent.decoys" | "agent.decoy_locations" => {
            "saved; the core daemon applies it within 20 s (or when `uran start` starts it)"
        }
        "agent.prevent_sleep" => "saved; the core daemon applies it within 10 s (macOS only)",
        "agent.remote_control" => "saved; the core daemon applies it within 5 s",
        "flows.enabled" | "schedules.enabled" => "saved; applies now",
        "agent.telemetry" | "agent.project_maps" => "saved; applies to the next session",
        "agent.browser_view" => "saved; the view opens or closes now, the browser follows from the next turn",
        "backup.enabled" => "saved; the core daemon applies it within 20 s",
        "backup.agent_files" => "saved; the core daemon applies it within a minute",
        k if k.starts_with("cleanup.") => "saved; the core daemon applies it within a minute",
        "db.create_databases" => {
            "saved; the core daemon applies it within a few seconds while the database runs (databases that exist stay)"
        }
        "sca.enabled" => "saved; applies on the next `uran start`",
        k if k.starts_with("sca.") => "saved; applies to the next check",
        k if k.starts_with("tool_scan.") => "saved; applies to the next tool call within a few seconds",
        "auto_restart" => "saved; the core daemon checks it every 10 s",
        "agent.image_max_age_days" | "updates.check" => "saved; applies to the next check",
        "web.chat_minutes"
        | "web.background_minutes"
        | "web.chat_images"
        | "web.suggest_replies"
        | "web.reply"
        | "web.agent_reply"
        | "web.artifacts"
        | "web.artifact_comments"
        | "web.relay_words"
        | "web.step_reminder" => "saved; applies to the next turn",
        "lobby.enabled" | "lobby.mentions" | "web.search" | "web.new_chat_agent" | "web.text_app" => {
            "saved; applies now"
        }
        k if k.starts_with("permissions.") => {
            "saved; applies when the agent container is recreated (the next `uran start` with no session open)"
        }
        "web.dev_port" => "saved; the core daemon moves the HTTPS forwards within a few seconds",
        "web.self_wakes" => "saved; applies the next time an agent sets a wake",
        "web.watch_pipelines" => "saved; applies to the next check of the watched merge requests",
        "web.watch_wakes_per_day" => "saved; applies to the next change of a watched merge request",
        k if k.starts_with("gitlab.") || k.starts_with("github.") => {
            "saved; a stricter value applies now, any other change on the next `uran start`"
        }
        "web.idle_minutes" | "web.max_hours" => "saved; applies on the next `uran start` (without a restart)",
        k if k.starts_with("web.") => "saved; applies on the next `uran start` (existing WebUI sessions end then)",
        _ => "saved; applies on the next `uran start` (the agent is recreated when no session is open)",
    }
}

/// 確認、存檔、稽核。workspace 改變時：有 session 時拒絕 (容器仍掛著舊的位置)、新位置先完整檢查、
/// 停止 core daemon (下次啟動讀入新位置)，舊位置的資料不搬移。
/// 以存檔的設定重寫 `build/`
pub(super) fn write_build(home: &crate::home::Home, cfg: &Config) -> Result<()> {
    crate::assets::write_build_dir(&home.build_dir(), cfg, super::learn::portia_until(home))
}

pub(super) fn save(ctx: &mut Context, key: &str, new: Config, yes: bool, mut fields: serde_json::Value) -> Result<()> {
    // 等待確認的遷移：這次讀到的是 fail closed 的設定，存檔會蓋掉原本的設定
    if let Some(p) = &ctx.cfg.pending_migration {
        return Err(Error::new(format!(
            "settings.toml needs a confirmed migration first ({} {}); run `uran config migrate` to review it",
            p.id, p.name
        )));
    }
    let loosens = loosening(&ctx.cfg, &new);
    if loosens && !yes {
        let what = loosening_what(&ctx.cfg, &new);
        return Err(Error::new(format!("{key} {what}; add --yes to confirm")));
    }
    super::services::check_engine_change(ctx, new.engine)?;
    let moved = new.workspace != ctx.cfg.workspace;
    let old_ws = agent::workspace_path(&ctx.cfg).ok();
    if moved {
        let sessions = agent::live_sessions(&ctx.path(home::STATE));
        if sessions > 0 {
            return Err(Error::new(format!(
                "{sessions} agent session(s) are open; exit them before changing the workspace"
            )));
        }
        let ws = agent::workspace_path(&new)?;
        agent::check_workspace(&ws, &ctx.home.root, &home::user_home()?)?;
    }
    let auth = crate::terms::auth(&ctx.home);
    let (before, after) = (
        crate::terms::Terms::new(auth, &ctx.cfg.gitlab),
        crate::terms::Terms::new(auth, &new.gitlab),
    );
    fields["loosening"] = json!(loosens);
    new.save(&ctx.home)?;
    ctx.cfg = new;
    audit(ctx, fields);
    // daemon 依 `build/` 判斷重啟會重建什麼 (同 WebUI 的儲存)；寫不出來時由下次的指令再寫
    if let Err(e) = write_build(&ctx.home, &ctx.cfg) {
        eprintln!("[uran] warning: {e}");
    }
    warn_would_block(&before, &after);
    println!("{}", set_effect(key));
    if moved {
        agent::stop_daemon_until_start(ctx)?;
        let ws = agent::workspace_path(&ctx.cfg)?;
        println!("workspace: {}", ws.display());
        if let Some(old) = old_ws.filter(|o| *o != ws) {
            println!(
                "the previous workspace {} is left as is; nothing was moved",
                old.display()
            );
        }
        println!("with a Podman machine, re-create it so that it mounts the new path (see docs/configuration.md)");
    }
    Ok(())
}

pub fn db(ctx: &mut Context, cmd: DbCmd) -> Result<()> {
    use super::db_choice;
    match cmd {
        DbCmd::Url { host_port } => {
            println!("{}", db_url(ctx, host_port)?);
            return Ok(());
        }
        DbCmd::Forward { host_port } => return super::forward::run_db(ctx, host_port),
        DbCmd::Restore { time, database } => return super::backup::restore_db(ctx, &time, database.as_deref()),
        DbCmd::Standby { stop: true, yes, .. } => return db_choice::run(ctx, db_choice::Cli::Stop, yes),
        DbCmd::Standby { host: Some(h), yes, .. } => return db_choice::run(ctx, db_choice::Cli::Standby(h), yes),
        DbCmd::Standby { .. } => return db_choice::run(ctx, db_choice::Cli::Show, true),
        DbCmd::Promote { yes } => return db_choice::run(ctx, db_choice::Cli::Promote, yes),
        DbCmd::Keep { host, yes } => return db_choice::run(ctx, db_choice::Cli::Keep(host), yes),
        DbCmd::Switch { host, yes } => return db_choice::run(ctx, db_choice::Cli::Switch(host), yes),
        DbCmd::Enable => {}
        DbCmd::Disable => db_choice::may_disable(&ctx.home)?,
    }
    let enable = cmd == DbCmd::Enable;
    let _lock = super::policy::lock_and_reload(ctx)?;
    let mut cfg = ctx.cfg.clone();
    cfg.db.enabled = enable;
    // 停用時一併移除永久轉送 (再啟用不會自動恢復轉送)
    let unforward = if enable { None } else { cfg.db.forward.take() };
    cfg.save(&ctx.home)?;
    ctx.cfg = cfg;
    audit(ctx, json!({"key": "db.enabled", "op": "set", "value": enable}));
    if let Some(p) = unforward {
        audit(ctx, json!({"key": "db.forward", "op": "unset", "value": p}));
        println!("the permanent forward of the database (127.0.0.1:{p}) is removed");
    }
    if !enable {
        if let Ok(mut cmd) = ctx.compose_all() {
            process::succeeds(cmd.args(["rm", "-s", "-f", Service::Db.name()]));
        }
        println!("db disabled (data volume kept)");
    } else {
        println!("db enabled; starts on the next uran start (the agent connects to db:5432)");
    }
    Ok(())
}

/// `uran db url`：從主機連 agent 資料庫的網址 (含 agent 帳號的密碼；印到 stdout，不寫進 log 或稽核)。
/// db 未啟用或還沒初始化 (沒有密碼) 時拒絕。
pub fn db_url(ctx: &Context, port: u16) -> Result<String> {
    if !ctx.cfg.db.enabled {
        return Err(Error::new("the database is disabled (uran db enable)"));
    }
    let password = crate::secrets::get(&ctx.home, "db-agent-password")?
        .ok_or_else(|| Error::new("the database has not been initialized yet; run `uran start`"))?;
    Ok(connection_url(&password, port))
}

/// `postgresql://agent_db_user:<密碼>@127.0.0.1:<port>/agent_db`：密碼以百分比編碼 (保留字元不會切斷網址)。
pub fn connection_url(password: &str, port: u16) -> String {
    let enc: String = password
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    format!("postgresql://agent_db_user:{enc}@127.0.0.1:{port}/agent_db")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ProjectRef;

    /// 沒有行模式的輸入：超過 1024 bytes 也完整；Enter、Ctrl-D 結束，Backspace 與 Ctrl-U 照常
    #[test]
    fn typed_values_can_be_long_and_edited() {
        let read = |s: &str| String::from_utf8(super::read_typed_line(s.as_bytes()).unwrap()).unwrap();
        let long = "x".repeat(4000);
        assert_eq!(read(&format!("{long}\nrest")), long);
        assert_eq!(read("abc\r"), "abc");
        assert_eq!(read("abc\u{4}def"), "abc");
        assert_eq!(read("ab界\u{7f}\u{8}c\n"), "ac");
        assert_eq!(read("\u{7f}old\u{15}new\n"), "new");
        assert_eq!(read("no newline"), "no newline");
    }

    /// `config get` 列出、但由其他指令管理的鍵說明該用哪個指令；`config get` 打錯的鍵與未設定的鍵分開
    #[test]
    fn unknown_keys_point_to_the_right_command() {
        let cfg = Config::default();
        for (key, cmd) in [
            ("db.enabled", "uran db enable"),
            ("network", "uran network allow"),
            ("package.npm", "uran package allow"),
            ("agents.main.model", "uran agent <name>"),
        ] {
            let e = super::apply_set(&cfg, key, Some("true")).unwrap_err().0;
            assert!(e.contains(cmd), "{key}: {e}");
            assert!(super::no_value(key).0.contains("is not set"), "{key}");
        }
        let e = super::apply_set(&cfg, "agnt.memory", Some("8g")).unwrap_err().0;
        assert!(e.contains("unknown key"), "{e}");
        for key in ["agnt.memory", "agent.memry", "gitlab.m", ""] {
            assert!(super::no_value(key).0.contains("unknown key"), "{key}");
        }
        for key in ["workspace", "gitlab.mr", "gitlab.bot_username"] {
            assert!(super::no_value(key).0.contains("is not set"), "{key}");
        }
    }

    /// 確認訊息說的是實際放寬的東西：與 GitLab 無關的不說成放寬 GitLab connector
    #[test]
    fn loosening_is_described_by_what_changed() {
        let old = Config::default();
        for (key, value, want) in [
            ("agent.decoys", "false", "decoy"),
            ("agent.audit_source", "hook", "hook"),
            ("web.max_hours", "72", "logins"),
            ("agent.git_discard", "allow", "git"),
            ("gitlab.trigger_users", "alice", "GitLab"),
        ] {
            let new = apply_set(&old, key, Some(value)).unwrap();
            assert!(loosening(&old, &new), "{key}");
            let what = loosening_what(&old, &new);
            assert!(what.contains(want), "{key}: {what}");
            assert_eq!(what.contains("GitLab"), key.starts_with("gitlab."), "{key}: {what}");
        }
    }

    /// 繞過：Agent 改成配額重置後自動續跑是放寬 (省略也是 auto)；大小寫不同的值不算 auto (當 notify)
    #[test]
    fn quota_resume_to_auto_is_loosening() {
        let with = |v: Option<&str>| {
            let mut c = Config::default();
            c.agents.insert(
                "main".into(),
                crate::agents::AgentEntry {
                    quota_resume: v.map(str::to_string),
                    ..Default::default()
                },
            );
            c
        };
        for (before, after, loosens) in [
            (Some("off"), Some("auto"), true),
            (Some("notify"), None, true),
            (Some("off"), Some("AUTO"), false),
            (Some("off"), Some("notify"), false),
            (None, Some("off"), false),
            (Some("auto"), None, false),
        ] {
            let (old, new) = (with(before), with(after));
            assert_eq!(loosening(&old, &new), loosens, "{before:?} → {after:?}");
            if loosens {
                assert!(loosening_what(&old, &new).contains("quota_resume"));
            }
        }
    }

    /// 手動在 settings.toml 開啟遠端控制也是放寬 (含跟著新的 Agent)；關閉不是
    #[test]
    fn remote_control_is_loosening() {
        let with = |remote: bool| {
            let mut c = Config::default();
            let entry = crate::agents::AgentEntry {
                remote,
                ..Default::default()
            };
            c.agents.insert("main".into(), entry);
            c
        };
        for old in [with(false), Config::default()] {
            assert!(loosening(&old, &with(true)));
            assert!(loosening_what(&old, &with(true)).contains("Remote Control"));
        }
        assert!(!loosening(&with(true), &with(false)));
        assert!(!loosening(&with(true), &with(true)));
    }

    /// 連線網址：密碼的保留字元以百分比編碼，不會切斷或改寫網址；只連 127.0.0.1
    #[test]
    fn db_connection_url_is_encoded() {
        assert_eq!(
            connection_url("abcXYZ09-._~", 15432),
            "postgresql://agent_db_user:abcXYZ09-._~@127.0.0.1:15432/agent_db"
        );
        assert_eq!(
            connection_url("p@ss:w/rd?#%& ", 1024),
            "postgresql://agent_db_user:p%40ss%3Aw%2Frd%3F%23%25%26%20@127.0.0.1:1024/agent_db"
        );
        assert_eq!(
            connection_url("é", 2000),
            "postgresql://agent_db_user:%C3%A9@127.0.0.1:2000/agent_db"
        );
    }

    #[test]
    fn auto_keys_were_removed() {
        let cfg = Config::default();
        for key in ["auto.duration_minutes", "auto.max_agents"] {
            assert!(apply_set(&cfg, key, Some("4")).is_err(), "{key}");
        }
    }

    /// 三態權限：詢問 → 允許、push_foreign 放寬都要確認；收緊不用。大小寫、空白、未知值拒絕
    #[test]
    fn permission_keys_need_yes_only_when_widened() {
        let cfg = Config::default();
        for key in [
            "gitlab.approval.clone",
            "gitlab.approval.push",
            "gitlab.approval.create_mr",
            "gitlab.approval.comment",
            "gitlab.approval.issue_update",
            "gitlab.approval.claim",
        ] {
            let ask = apply_set(&cfg, key, Some("ask")).unwrap();
            assert!(!loosening(&cfg, &ask), "{key} tightened");
            assert!(loosening(&ask, &cfg), "{key} widened back");
            for bad in ["Ask", " ask", "AUTO", "allow", "", "deny"] {
                assert!(apply_set(&cfg, key, Some(bad)).is_err(), "{key} = {bad:?}");
            }
        }
        let auto = apply_set(&cfg, "gitlab.approval.mr_update", Some("auto")).unwrap();
        assert!(loosening(&cfg, &auto), "mr_update defaults to ask");
        // 合併收不回：預設詢問，改成不用問是放寬，關掉不是
        let auto = apply_set(&cfg, "gitlab.approval.merge", Some("auto")).unwrap();
        assert!(loosening(&cfg, &auto) && !loosening(&auto, &cfg));
        let off = apply_set(&cfg, "gitlab.allow.merge", Some("false")).unwrap();
        assert!(!loosening(&cfg, &off) && loosening(&off, &cfg));
        let deny = apply_set(&cfg, "gitlab.push_foreign", Some("deny")).unwrap();
        assert!(!loosening(&cfg, &deny) && loosening(&deny, &cfg));
        let allow = apply_set(&cfg, "gitlab.push_foreign", Some("allow")).unwrap();
        assert!(loosening(&cfg, &allow));
        assert!(apply_set(&cfg, "gitlab.push_foreign", Some("Allow")).is_err());
        // push 的 key 形狀：只通知是放寬
        let notify = apply_set(&cfg, "gitlab.push_key_shapes", Some("notify")).unwrap();
        assert!(loosening(&cfg, &notify) && !loosening(&notify, &cfg));
        for bad in ["Notify", "off", "allow", "", " block"] {
            assert!(apply_set(&cfg, "gitlab.push_key_shapes", Some(bad)).is_err(), "{bad:?}");
        }
        // 套件檢查：少檢查、多送出名稱是放寬；其他方向不是
        for (key, loose, strict) in [
            ("sca.enabled", "false", "true"),
            ("sca.lookup", "true", "false"),
            ("sca.min_age_days", "3", "7"),
            ("sca.license_agpl", "warn", "ask"),
            ("sca.license_gpl", "off", "warn"),
        ] {
            let (loose, strict) = (
                apply_set(&cfg, key, Some(loose)).unwrap(),
                apply_set(&cfg, key, Some(strict)).unwrap(),
            );
            assert!(loosening(&strict, &loose) && !loosening(&loose, &strict), "{key}");
        }
        // 私有套件：少一個會送出名稱，多一個就不再查它
        let private = |v: &str| apply_set(&cfg, "sca.private", Some(v)).unwrap();
        assert!(loosening(&private("@a/*,b"), &private("@a/*")) && loosening(&private("@a/*"), &private("@a/*,*")));
        assert!(!loosening(&private("@a/*,b"), &private("b,@a/*")));
        for (key, bad) in [
            ("sca.license_agpl", "deny"),
            ("sca.license_agpl", "Warn"),
            ("sca.min_age_days", "366"),
            ("sca.private", "a b"),
            ("sca.private", "https://x"),
            ("sca.enabled", "on"),
        ] {
            assert!(apply_set(&cfg, key, Some(bad)).is_err(), "{key} {bad}");
        }
        // 自動靜態掃描：預設開，關閉是放寬
        for key in ["gitlab.static_scan", "github.static_scan"] {
            let off = apply_set(&cfg, key, Some("false")).unwrap();
            assert!(loosening(&cfg, &off) && !loosening(&off, &cfg), "{key}");
            assert_eq!(apply_set(&off, key, Some("true")).unwrap(), cfg, "{key}");
            assert!(apply_set(&cfg, key, Some("off")).is_err(), "{key}");
        }
        // push 含已設定的秘密：block → ask (預設) → notify 越來越寬
        let set = |v: &str| apply_set(&cfg, "gitlab.push_secrets", Some(v)).unwrap();
        let (block, ask, notify) = (set("block"), set("ask"), set("notify"));
        assert_eq!(cfg.gitlab.push_secrets, "ask");
        assert!(loosening(&block, &ask) && loosening(&ask, &notify) && loosening(&block, &notify));
        assert!(!loosening(&notify, &ask) && !loosening(&ask, &block) && !loosening(&cfg, &ask));
        for bad in ["Ask", "allow", "silent", "", "ask "] {
            assert!(apply_set(&cfg, "gitlab.push_secrets", Some(bad)).is_err(), "{bad:?}");
        }
        // push 檢查放寬的專案：增加 (含 `*`) 要確認，減少或只差大小寫不用
        for key in ["gitlab.push_ci_merge_base", "gitlab.push_merge_own_only"] {
            let set = |v: &str| apply_set(&cfg, key, Some(v)).unwrap();
            let (one, two, all) = (set("7, g/.github"), set("7,G/.GitHub,g/q"), set("*"));
            assert!(
                loosening(&cfg, &one) && loosening(&one, &two) && loosening(&two, &all),
                "{key}"
            );
            assert!(
                !loosening(&all, &two) && !loosening(&two, &one) && !loosening(&one, &cfg),
                "{key}"
            );
            assert!(!loosening(&all, &set("*,7")), "{key}");
            assert_eq!(apply_set(&one, key, None).unwrap(), cfg, "{key}");
            for bad in ["0", "solo", "g/*", "**", "* /x", "g/..", "g/.git", "-1"] {
                assert!(apply_set(&cfg, key, Some(bad)).is_err(), "{key} = {bad:?}");
            }
        }
        // 留言的清洗規則：關閉、mention 變寬是放寬；收緊不用確認
        for key in ["refs", "links", "embeds"] {
            let k = format!("gitlab.comment_filters.{key}");
            let off = apply_set(&cfg, &k, Some("false")).unwrap();
            assert!(loosening(&cfg, &off) && !loosening(&off, &cfg), "{key}");
            assert!(apply_set(&cfg, &k, Some("no")).is_err(), "{key}");
        }
        let users = apply_set(&cfg, "gitlab.comment_filters.mentions", Some("users")).unwrap();
        let any = apply_set(&cfg, "gitlab.comment_filters.mentions", Some("any")).unwrap();
        assert!(loosening(&cfg, &users) && loosening(&users, &any) && !loosening(&any, &users));
        for bad in ["Users", "all", "", "none"] {
            assert!(
                apply_set(&cfg, "gitlab.comment_filters.mentions", Some(bad)).is_err(),
                "{bad:?}"
            );
        }
        let off = apply_set(&cfg, "gitlab.allow.claim", Some("false")).unwrap();
        assert!(!loosening(&cfg, &off) && loosening(&off, &cfg));
    }

    #[test]
    fn web_session_limits_need_yes_only_when_longer() {
        let cfg = Config::default();
        for (key, longer, shorter, max) in [
            ("web.idle_minutes", "60", "10", "480"),
            ("web.max_hours", "24", "2", "72"),
            ("web.chat_minutes", "600", "60", "1440"),
            ("web.self_wakes", "50", "5", "1000"),
            ("web.watch_wakes_per_day", "50", "5", "1000"),
        ] {
            let n = apply_web(&cfg, key, Some(longer)).unwrap();
            assert!(loosening(&cfg, &n), "{key} longer");
            let n = apply_web(&cfg, key, Some(shorter)).unwrap();
            assert!(!loosening(&cfg, &n), "{key} shorter");
            assert!(apply_set(&cfg, key, Some(max)).is_ok(), "{key} = {max}");
            // 只有自己喚醒可以是 0 (關閉)，調回來是放寬
            let zero = apply_set(&cfg, key, Some("0"));
            assert_eq!(zero.is_ok(), key == "web.self_wakes", "{key} = 0");
            if let Ok(n) = zero {
                assert!(!loosening(&cfg, &n) && loosening(&n, &cfg));
            }
            for bad in ["-1", "+2", " 2", "2m", "", "99999", "9999"] {
                assert!(apply_set(&cfg, key, Some(bad)).is_err(), "{key} = {bad:?}");
            }
        }
        assert_eq!(
            apply_set(&cfg, "web.idle_minutes", Some("45"))
                .unwrap()
                .web
                .idle_minutes,
            45
        );
    }

    /// 多一種會喚醒的結果是放寬；變形的值拒絕
    #[test]
    fn waking_for_more_pipelines_is_a_loosening() {
        let all = Config::default();
        let set = |cfg: &Config, v: &str| apply_web(cfg, "web.watch_pipelines", Some(v));
        let [off, failed, success] = ["off", "failed", "success"].map(|v| set(&all, v).unwrap());
        for (old, new, want) in [
            (&all, &off, false),
            (&all, &failed, false),
            (&failed, &off, false),
            (&off, &failed, true),
            (&failed, &success, true),
            (&success, &all, true),
            (&all, &all, false),
        ] {
            assert_eq!(loosening(old, new), want);
        }
        for bad in ["", "ALL", "all ", "true", "failed,success"] {
            assert!(set(&all, bad).is_err(), "{bad:?}");
            assert!(apply_set(&all, "web.watch_pipelines", Some(bad)).is_err(), "{bad:?}");
        }
    }

    /// 只影響畫面：不算放寬；不是名稱的拒絕
    #[test]
    fn the_agent_of_a_new_chat_is_a_name() {
        let cfg = Config::default();
        for ok in ["main", "nas:main"] {
            let n = apply_web(&cfg, "web.new_chat_agent", Some(ok)).unwrap();
            assert_eq!(n.web.new_chat_agent, ok);
            assert!(!loosening(&cfg, &n) && !loosening(&n, &cfg));
            assert_eq!(apply_web(&n, "web.new_chat_agent", None).unwrap(), cfg);
        }
        for bad in [
            ":",
            ":main",
            "nas:",
            "a:b:c",
            "../x",
            "Main",
            "a b",
            "nas/main",
            "nas：main",
        ] {
            assert!(apply_set(&cfg, "web.new_chat_agent", Some(bad)).is_err(), "{bad:?}");
        }
    }

    /// web.hostname：改網域 (WebUI 啟用時) 需要 --yes；IP、大寫、尾點、埠號、萬用字元拒絕
    #[test]
    fn web_hostname_is_validated_and_needs_yes() {
        let on = apply_set(&Config::default(), "web.enabled", Some("true")).unwrap();
        let named = apply_set(&on, "web.hostname", Some("uran.home.test")).unwrap();
        assert_eq!(named.web.hostname, "uran.home.test");
        assert!(
            loosening(&on, &named) && loosening(&named, &on),
            "a new origin either way"
        );
        let off = Config::default();
        assert!(!loosening(
            &off,
            &apply_set(&off, "web.hostname", Some("uran.home.test")).unwrap()
        ));
        for bad in [
            "127.0.0.1",
            "Uran.home.test",
            "uran.home.test.",
            "uran.home.test:443",
            "*.home.test",
            "uran",
            "",
            " uran.home.test",
        ] {
            assert!(apply_set(&on, "web.hostname", Some(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn approves_added_is_loosening() {
        let mut old = Config::default();
        old.agents.insert("main".into(), Default::default());
        let mut new = old.clone();
        assert!(!loosening(&old, &new));
        // 預設以外的名稱、從空清單加回預設
        new.agents.get_mut("main").unwrap().approves = Some(vec!["comment".into(), "package".into()]);
        assert!(loosening(&old, &new));
        old.agents.get_mut("main").unwrap().approves = Some(vec![]);
        new.agents.get_mut("main").unwrap().approves = None;
        assert!(loosening(&old, &new));
        // 收緊
        assert!(!loosening(&new, &old));
    }

    #[test]
    fn git_policies_need_yes_only_when_loosened() {
        let cfg = Config::default();
        for key in ["gitlab.force_push", "agent.git_discard"] {
            let deny = apply_set(&cfg, key, Some("deny")).unwrap();
            assert!(!loosening(&cfg, &deny), "{key}: ask -> deny");
            assert!(loosening(&deny, &cfg), "{key}: deny -> ask");
            let allow = apply_set(&cfg, key, Some("allow")).unwrap();
            assert!(loosening(&cfg, &allow), "{key}: ask -> allow");
            assert!(!loosening(&allow, &cfg), "{key}: allow -> ask");
            for bad in ["Allow", "yes", "", "auto"] {
                assert!(apply_set(&cfg, key, Some(bad)).is_err(), "{key} = {bad:?}");
            }
        }
        // 分支：增加或換成更寬的 pattern 是放寬；空清單 = <branch_prefix>*
        // 排除清單：加入是收緊，移除是放寬；範圍外的 MR 改回 ask 是放寬
        let ex = apply_set(&cfg, "gitlab.exclude.projects", Some("12, g/secret")).unwrap();
        assert_eq!(ex.gitlab.exclude.projects.len(), 2);
        assert!(!loosening(&cfg, &ex) && loosening(&ex, &cfg));
        let exg = apply_set(&cfg, "gitlab.exclude.groups", Some("Hr")).unwrap();
        assert!(!loosening(&cfg, &exg) && loosening(&exg, &cfg));
        assert!(
            !loosening(&exg, &apply_set(&cfg, "gitlab.exclude.groups", Some("hr")).unwrap()),
            "case only"
        );
        let deny = apply_set(&cfg, "gitlab.read_mr_out_of_scope", Some("deny")).unwrap();
        assert!(!loosening(&cfg, &deny) && loosening(&deny, &cfg));
        assert!(apply_set(&cfg, "gitlab.read_mr_out_of_scope", Some("allow")).is_err());
        let wide = apply_set(&cfg, "gitlab.force_push_branches", Some("uran/*, feature/*")).unwrap();
        assert_eq!(wide.gitlab.force_push_branches, ["uran/*", "feature/*"]);
        assert!(loosening(&cfg, &wide));
        let same = apply_set(&cfg, "gitlab.force_push_branches", Some("uran/*")).unwrap();
        assert!(!loosening(&cfg, &same), "the default pattern written out");
        assert!(!loosening(&wide, &cfg), "back to the default");
        for bad in ["uran/..", "a b", "-x", "x.lock"] {
            assert!(
                apply_set(&cfg, "gitlab.force_push_branches", Some(bad)).is_err(),
                "{bad:?}"
            );
        }
        // deny 時不交給 oberon 任何 pattern
        let deny = apply_set(&cfg, "gitlab.force_push", Some("deny")).unwrap();
        assert!(deny.gitlab.force_push_patterns().is_empty());
        assert_eq!(cfg.gitlab.force_push_patterns(), ["uran/*"]);
    }

    #[test]
    fn keys_are_validated() {
        let cfg = Config::default();
        let new = apply_set(&cfg, "agent.memory", Some("4g")).unwrap();
        assert_eq!(new.agent.memory, "4g");
        for (v, days) in [("0", 0), ("7", 7), ("365", 365)] {
            let n = apply_set(&cfg, "agent.image_max_age_days", Some(v)).unwrap();
            assert_eq!(n.agent.image_max_age_days, days, "{v}");
            assert!(!loosening(&cfg, &n), "a reminder is not a security setting");
        }
        let n = apply_set(&cfg, "agent.image_max_age_days", Some("30")).unwrap();
        assert_eq!(
            apply_set(&n, "agent.image_max_age_days", None)
                .unwrap()
                .agent
                .image_max_age_days,
            7
        );
        assert_eq!(
            apply_set(&cfg, "engine", Some("docker")).unwrap().engine,
            crate::config::EnginePref::Docker
        );
        for (k, v) in [
            ("agent.memory", "4x"),
            ("agent.cpus", "0"),
            ("agent.git_user_name", "a\nb"),
            ("agent.git_user_email", "${X}"),
            ("agent.image_max_age_days", "366"),
            ("agent.image_max_age_days", "-1"),
            ("agent.image_max_age_days", "+7"),
            ("agent.image_max_age_days", " 7"),
            ("agent.image_max_age_days", "7d"),
            ("agent.image_max_age_days", "1e2"),
            ("agent.image_max_age_days", ""),
            ("agent.image_max_age_days", "99999999999"),
            ("engine", "nerdctl"),
            ("nope", "1"),
            // 有自己指令的設定
            ("network", "x"),
            ("db.enabled", "true"),
            // 已移除的設定
            ("project_roots", "/Volumes/x"),
            ("worker.gitlab_url", "https://gitlab.example.com"),
            ("job.memory", "4g"),
            ("gitlab.enabled", "yes"),
            ("gitlab.enabled", "true"),
            ("gitlab.url", "http://gitlab.example.com"),
            ("gitlab.url", "https://gitlab.example.com/x"),
            ("gitlab.authors", "alice"),
            ("gitlab.projects", "noslash"),
            ("gitlab.projects", "0"),
            ("gitlab.projects", "../x/y"),
            ("gitlab.groups", "a//b"),
            ("gitlab.allow.push", "yes"),
            ("gitlab.allow.delete", "true"),
            ("gitlab.mr.projects", "7"),
            ("gitlab.mr.mode", "all"),
            ("gitlab.mr.allow_approve", "true"),
            ("gitlab.trusted_users", "a b"),
            ("gitlab.branch_prefix", "main"),
            ("gitlab.poll_interval", "10"),
            ("gitlab.comment_visibility", "all"),
            ("gitlab.since", "2026-01-01T00:00:00Z"),
            ("gitlab.token", "x"),
        ] {
            assert!(apply_set(&cfg, k, Some(v)).is_err(), "{k}={v}");
        }
    }

    /// GitLab 觸發 label：設定或換成新的 label 需 --yes (範圍內帶這個 label 的都會成為任務)；清除不需；
    /// gitlab.read：多給讀、少排除一項要 --yes，收緊不用；清單以 `,` 分隔
    #[test]
    fn job_log_keys_need_yes_only_when_widened() {
        let cfg = Config::default();
        let set = |c: &Config, k: &str, v: &str| apply_set(c, k, Some(v)).unwrap();
        let (logs, jobs) = ("gitlab.read.job_logs", "gitlab.read.exclude_jobs");
        let steps = [
            set(&cfg, logs, "off"),
            set(&cfg, logs, "failed"),
            set(&cfg, logs, "all"),
        ];
        for (a, old) in steps.iter().enumerate() {
            for (b, new) in steps.iter().enumerate() {
                assert_eq!(loosening(old, new), b > a, "{a} -> {b}");
            }
        }
        for bad in ["All", "", "none", "true"] {
            assert!(apply_set(&cfg, logs, Some(bad)).is_err(), "{bad:?}");
        }
        let images = "gitlab.read.images";
        let steps = ["off", "trusted", "all"].map(|v| set(&cfg, images, v));
        for (a, old) in steps.iter().enumerate() {
            for (b, new) in steps.iter().enumerate() {
                assert_eq!(loosening(old, new), b > a, "{a} -> {b}");
            }
        }
        assert!(apply_set(&cfg, images, Some("All")).is_err());
        let two = set(&cfg, jobs, "deploy*, release");
        assert_eq!(two.gitlab.read.exclude_jobs, ["deploy*", "release"]);
        assert!(!loosening(&cfg, &two));
        assert!(loosening(&two, &set(&cfg, jobs, "deploy*")));
        // 觸發 pipeline：詢問 → 允許要確認
        assert!(loosening(&cfg, &set(&cfg, "gitlab.approval.pipeline", "auto")));
        assert!(!loosening(&cfg, &set(&cfg, "gitlab.allow.pipeline", "false")));
    }

    /// gitlab.comment_any、label_any：預設 ask；往 allow 放寬需 --yes，往 deny 不需；其他值拒絕
    #[test]
    fn comment_and_label_any_keys() {
        let cfg = Config::default();
        assert_eq!((&*cfg.gitlab.comment_any, &*cfg.gitlab.label_any), ("ask", "ask"));
        for key in ["gitlab.comment_any", "gitlab.label_any"] {
            let deny = apply_set(&cfg, key, Some("deny")).unwrap();
            assert!(!loosening(&cfg, &deny), "{key}");
            assert!(loosening(&deny, &cfg), "{key}");
            assert!(loosening(&cfg, &apply_set(&cfg, key, Some("allow")).unwrap()), "{key}");
            for bad in ["Allow", "auto", "", "yes"] {
                assert!(apply_set(&cfg, key, Some(bad)).is_err(), "{key}={bad}");
            }
        }
    }

    /// To-Do 觸發各自開關：關閉不需 --yes，開啟 (含 unset 恢復預設) 需要；名稱只接受該類型的固定值
    #[test]
    fn gitlab_todo_triggers() {
        let cfg = Config::default();
        assert_eq!(cfg.gitlab.mr.triggers, ["reviewer", "mention"]);
        assert_eq!(cfg.gitlab.issue.triggers, ["assignee", "mention"]);
        let only_label = apply_set(&cfg, "gitlab.mr.triggers", Some("")).unwrap();
        assert!(only_label.gitlab.mr.triggers.is_empty() && !loosening(&cfg, &only_label));
        let rev = apply_set(&only_label, "gitlab.mr.triggers", Some("reviewer")).unwrap();
        assert!(loosening(&only_label, &rev));
        assert!(loosening(&rev, &apply_set(&rev, "gitlab.mr.triggers", None).unwrap()));
        assert_eq!(
            apply_set(&cfg, "gitlab.issue.triggers", Some("mention,mention"))
                .unwrap()
                .gitlab
                .issue
                .triggers,
            ["mention"]
        );
        for (k, bad) in [
            ("gitlab.mr.triggers", "assignee"),
            ("gitlab.issue.triggers", "reviewer"),
            ("gitlab.mr.triggers", "Mention"),
            ("gitlab.mr.triggers", "label"),
            ("gitlab.mr.triggers", "review_requested"),
        ] {
            assert!(apply_set(&cfg, k, Some(bad)).is_err(), "{k} {bad}");
        }
        // 送給 oberon
        let init = only_label.gitlab.to_init();
        assert_eq!(init["mr"]["triggers"], serde_json::json!([]));
        assert_eq!(init["issue"]["triggers"], serde_json::json!(["assignee", "mention"]));
    }

    /// 狀態 label、排除 label、含 `,` 或控制字元拒絕
    #[test]
    fn gitlab_trigger_labels() {
        // 預設開啟 (ai-review、ai-task)；關閉不需 --yes，換名稱或重新開啟需要
        let cfg = Config::default();
        assert_eq!(
            (cfg.gitlab.mr.label.as_str(), cfg.gitlab.issue.label.as_str()),
            ("ai-review", "ai-task")
        );
        let off = apply_set(&cfg, "gitlab.mr.label", Some("")).unwrap();
        assert_eq!(off.gitlab.mr.label, "");
        assert!(!loosening(&cfg, &off));
        assert!(loosening(
            &off,
            &apply_set(&off, "gitlab.mr.label", Some("ai-review")).unwrap()
        ));
        // unset 恢復預設 (開啟)：需 --yes
        assert!(loosening(&off, &apply_set(&off, "gitlab.mr.label", None).unwrap()));
        assert!(
            !loosening(&cfg, &apply_set(&cfg, "gitlab.mr.label", Some("AI-Review")).unwrap()),
            "same label"
        );
        assert!(loosening(
            &cfg,
            &apply_set(&cfg, "gitlab.mr.label", Some("ai-check")).unwrap()
        ));
        assert!(loosening(
            &cfg,
            &apply_set(&cfg, "gitlab.issue.label", Some("todo")).unwrap()
        ));
        for bad in [
            "agent::queued",
            "Agent::x",
            "skip-ai",
            "SKIP-AI",
            "a,b",
            "a\u{1b}[2J",
            "a\u{202e}b",
        ] {
            assert!(apply_set(&cfg, "gitlab.mr.label", Some(bad)).is_err(), "{bad:?}");
        }
        // 空字串存檔後仍是關閉 (不會被預設值蓋掉)
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        off.save(&home).unwrap();
        assert_eq!(Config::load(&home).unwrap().gitlab.mr.label, "");
        // 狀態 label：預設開；關閉、開啟都不需 --yes
        assert!(cfg.gitlab.state_labels);
        let off = apply_set(&cfg, "gitlab.state_labels", Some("false")).unwrap();
        assert!(!off.gitlab.state_labels && !loosening(&cfg, &off));
        assert!(!loosening(
            &off,
            &apply_set(&off, "gitlab.state_labels", Some("true")).unwrap()
        ));
        assert!(apply_set(&cfg, "gitlab.state_labels", Some("yes")).is_err());
    }

    /// gitlab.allow.*：開啟需 --yes、關閉不需；只接受 true、false；create_mr 需要 push
    #[test]
    fn gitlab_allow_switches() {
        let cfg = Config::default();
        for (k, _) in cfg.gitlab.allow.entries() {
            let key = format!("gitlab.allow.{k}");
            assert!(apply_set(&cfg, &key, Some("yes")).is_err(), "{key}");
            let on = apply_set(&cfg, &key, Some("true")).unwrap();
            let off = apply_set(&cfg, &key, Some("false"));
            // create_mr 開著時不能關 push
            if k == "push" {
                assert!(off.unwrap_err().0.contains("create_mr needs allow.push"));
                continue;
            }
            let off = off.unwrap();
            assert!(!loosening(&on, &off), "{key} off");
            assert!(loosening(&off, &on), "{key} on");
        }
        let no_mr = apply_set(&cfg, "gitlab.allow.create_mr", Some("false")).unwrap();
        let no_push = apply_set(&no_mr, "gitlab.allow.push", Some("false")).unwrap();
        assert!(apply_set(&no_push, "gitlab.allow.create_mr", Some("true")).is_err());
    }

    /// 大 MR：上限 1..=1000；處理方式 skip／ask／review；改成 review 或提高上限需 --yes，其餘不需
    #[test]
    fn large_mr_keys() {
        let cfg = Config::default();
        for (v, ok) in [
            ("0", false),
            ("1", true),
            ("1000", true),
            ("1001", false),
            ("-1", false),
            ("x", false),
        ] {
            assert_eq!(
                apply_set(&cfg, "gitlab.mr.max_changed_files", Some(v)).is_ok(),
                ok,
                "{v}"
            );
        }
        for (v, ok) in [
            ("skip", true),
            ("ask", true),
            ("review", true),
            ("all", false),
            ("ASK", false),
        ] {
            assert_eq!(apply_set(&cfg, "gitlab.mr.large_mr", Some(v)).is_ok(), ok, "{v}");
        }
        let review = apply_set(&cfg, "gitlab.mr.large_mr", Some("review")).unwrap();
        assert!(loosening(&cfg, &review));
        assert!(!loosening(
            &review,
            &apply_set(&review, "gitlab.mr.large_mr", Some("ask")).unwrap()
        ));
        assert!(!loosening(
            &cfg,
            &apply_set(&cfg, "gitlab.mr.large_mr", Some("skip")).unwrap()
        ));
        assert!(loosening(
            &cfg,
            &apply_set(&cfg, "gitlab.mr.max_changed_files", Some("201")).unwrap()
        ));
        assert!(!loosening(
            &cfg,
            &apply_set(&cfg, "gitlab.mr.max_changed_files", Some("199")).unwrap()
        ));
    }

    /// gitlab.mr.max_related：1..=20 (預設 5)；提高為放寬 (需 --yes；WebUI 直接改並記 loosening)，降低、恢復預設 (5 以上時) 不是
    #[test]
    fn max_related_key() {
        let cfg = Config::default();
        assert_eq!(cfg.gitlab.mr.max_related, 5);
        for (v, ok) in [
            ("0", false),
            ("1", true),
            ("20", true),
            ("21", false),
            ("-1", false),
            ("５", false),
            ("x", false),
        ] {
            assert_eq!(apply_set(&cfg, "gitlab.mr.max_related", Some(v)).is_ok(), ok, "{v}");
        }
        let more = apply_set(&cfg, "gitlab.mr.max_related", Some("20")).unwrap();
        assert_eq!(more.gitlab.mr.max_related, 20);
        assert!(loosening(&cfg, &more), "raised");
        assert!(!loosening(&more, &cfg), "lowered");
        assert!(!loosening(
            &more,
            &apply_set(&more, "gitlab.mr.max_related", None).unwrap()
        ));
        let low = apply_set(&cfg, "gitlab.mr.max_related", Some("1")).unwrap();
        assert!(
            loosening(&low, &apply_set(&low, "gitlab.mr.max_related", None).unwrap()),
            "unset from 1 to 5"
        );
        assert!(!loosening(
            &cfg,
            &apply_set(&cfg, "gitlab.mr.max_related", Some("5")).unwrap()
        ));
        // WebUI：直接改 (級別 Direct)，範圍與 CLI 相同；鍵名的變形不在級別表
        assert_eq!(level("gitlab.mr.max_related"), Some(Level::Direct));
        assert_eq!(
            apply_web(&cfg, "gitlab.mr.max_related", Some("20"))
                .unwrap()
                .gitlab
                .mr
                .max_related,
            20
        );
        for bad in ["0", "21", "1000000000", "-1", "5.0", "5 "] {
            assert!(apply_web(&cfg, "gitlab.mr.max_related", Some(bad)).is_err(), "{bad}");
        }
        for key in [
            "gitlab.mr.MAX_RELATED",
            "gitlab.mr.max_related ",
            "gitlab.max_related",
            "gitlab.mr.max-related",
        ] {
            assert_eq!(level(key), None, "{key}");
            assert!(apply_web(&cfg, key, Some("20")).is_err(), "{key}");
        }
    }

    /// gitlab.mr.reviewed_note：預設 true；開關都不是放寬，WebUI 可以直接改；執行中的 daemon 立即套用
    #[test]
    fn reviewed_note_key() {
        let cfg = Config::default();
        assert!(cfg.gitlab.mr.reviewed_note);
        let off = apply_set(&cfg, "gitlab.mr.reviewed_note", Some("false")).unwrap();
        assert!(!off.gitlab.mr.reviewed_note);
        assert!(!loosening(&cfg, &off) && !loosening(&off, &cfg));
        assert!(!cfg.gitlab.stricter(&off.gitlab).mr.reviewed_note);
        assert!(off.gitlab.stricter(&cfg.gitlab).mr.reviewed_note);
        assert!(apply_set(&cfg, "gitlab.mr.reviewed_note", Some("no")).is_err());
        assert_eq!(level("gitlab.mr.reviewed_note"), Some(Level::Direct));
    }

    /// gitlab.mr.comment_draft：預設 false；開啟不是放寬，關閉 (留言改為直接發出) 是；只接受 true、false
    #[test]
    fn comment_draft_key() {
        let cfg = Config::default();
        assert!(!cfg.gitlab.mr.comment_draft);
        let on = apply_set(&cfg, "gitlab.mr.comment_draft", Some("true")).unwrap();
        assert!(on.gitlab.mr.comment_draft);
        assert!(!loosening(&cfg, &on), "turning drafts on tightens");
        assert!(loosening(&on, &cfg), "turning drafts off loosens");
        assert!(loosening(
            &on,
            &apply_set(&on, "gitlab.mr.comment_draft", None).unwrap()
        ));
        for bad in ["TRUE", "1", "yes", "true ", ""] {
            assert!(
                apply_set(&cfg, "gitlab.mr.comment_draft", Some(bad)).is_err(),
                "{bad:?}"
            );
        }
        assert_eq!(level("gitlab.mr.comment_draft"), Some(Level::Direct));
        assert!(
            apply_web(&cfg, "gitlab.mr.comment_draft", Some("true"))
                .unwrap()
                .gitlab
                .mr
                .comment_draft
        );
        for key in [
            "gitlab.mr.COMMENT_DRAFT",
            "gitlab.comment_draft",
            "gitlab.mr.comment-draft",
        ] {
            assert_eq!(level(key), None, "{key}");
        }
    }

    /// agent.audit_source：預設 otel；改為 hook 是放寬 (--yes)，改回 otel 不是；只接受 otel、hook (大小寫、空白不行)
    #[test]
    fn audit_source_key() {
        let cfg = Config::default();
        assert_eq!(cfg.agent.audit_source, "otel");
        let hook = apply_set(&cfg, "agent.audit_source", Some("hook")).unwrap();
        assert_eq!(hook.agent.audit_source, "hook");
        assert!(loosening(&cfg, &hook));
        let back = apply_set(&hook, "agent.audit_source", Some("otel")).unwrap();
        assert!(!loosening(&hook, &back));
        let unset = apply_set(&hook, "agent.audit_source", None).unwrap();
        assert_eq!(unset.agent.audit_source, "otel");
        assert!(!loosening(&hook, &unset) && !loosening(&hook, &hook));
        for bad in ["Hook", "HOOK", " hook", "hook ", "OTel", "none", "", "otel,hook"] {
            assert!(apply_set(&cfg, "agent.audit_source", Some(bad)).is_err(), "{bad:?}");
        }
    }

    /// agent.telemetry：開啟 (使用資料送到 Anthropic) 需 --yes；關閉、unset 不需；只接受 true、false
    #[test]
    fn telemetry_key() {
        let cfg = Config::default();
        assert!(!cfg.agent.telemetry, "off by default");
        let on = apply_set(&cfg, "agent.telemetry", Some("true")).unwrap();
        assert!(on.agent.telemetry);
        assert!(loosening(&cfg, &on));
        assert!(telemetry_enabled(&cfg, &on));
        let off = apply_set(&on, "agent.telemetry", Some("false")).unwrap();
        assert!(!off.agent.telemetry && !loosening(&on, &off));
        let unset = apply_set(&on, "agent.telemetry", None).unwrap();
        assert!(!unset.agent.telemetry && !loosening(&on, &unset));
        assert!(!loosening(&on, &on), "unchanged");
        for bad in ["1", "yes", "True", "TRUE", " true", "true ", "on", ""] {
            assert!(apply_set(&cfg, "agent.telemetry", Some(bad)).is_err(), "{bad:?}");
        }
    }

    /// agent.decoy_locations：預設全部；移除任一位置 (含 unset 以外的清空) 需 --yes，加入不需；不合法的名稱拒絕
    #[test]
    fn decoy_locations_key() {
        let cfg = Config::default();
        let fewer = apply_set(&cfg, "agent.decoy_locations", Some("system root")).unwrap();
        assert_eq!(fewer.agent.decoy_locations, ["system", "root"]);
        assert!(loosening(&cfg, &fewer));
        let none = apply_set(&cfg, "agent.decoy_locations", Some("")).unwrap();
        assert!(none.agent.decoy_location_list().is_empty() && loosening(&cfg, &none));
        let back = apply_set(&fewer, "agent.decoy_locations", Some("system,home,root")).unwrap();
        assert!(!loosening(&fewer, &back));
        assert!(!loosening(
            &fewer,
            &apply_set(&fewer, "agent.decoy_locations", None).unwrap()
        ));
        for bad in ["home,HOME", "Home", "etc", "../root"] {
            assert!(apply_set(&cfg, "agent.decoy_locations", Some(bad)).is_err(), "{bad}");
        }
    }

    /// 功能的開關：預設關閉；開啟是放寬，關閉 (含 unset) 不是
    #[test]
    fn turning_a_feature_on_is_a_loosening() {
        let cfg = Config::default();
        let keys = crate::features::Feature::ALL.map(crate::features::Feature::key);
        for key in keys.into_iter().chain(["agent.remote_control"]) {
            let value = |c: &Config| current_value(c, key).and_then(|v| v.as_bool());
            assert_eq!(value(&cfg), Some(false), "{key}");
            let on = apply_web(&cfg, key, Some("true")).unwrap();
            assert!(value(&on) == Some(true) && loosening(&cfg, &on), "{key}");
            assert_ne!(
                loosening_what(&cfg, &on),
                "allows agents to do more than before",
                "{key}"
            );
            for off in [Some("false"), None] {
                let off = apply_set(&on, key, off).unwrap();
                assert!(value(&off) == Some(false) && !loosening(&on, &off), "{key}");
            }
            for bad in ["1", "True", "yes"] {
                assert!(apply_web(&cfg, key, Some(bad)).is_err(), "{key} {bad}");
            }
        }
        for bad in ["1", "True", " true", "on", ""] {
            assert!(apply_set(&cfg, "agent.remote_control", Some(bad)).is_err(), "{bad:?}");
        }
        let quiet = apply_set(&cfg, "web.reply", Some("false")).unwrap();
        assert!(!quiet.web.reply && quiet.web.agent_reply && !quiet.web.marks_replies());
        assert!(
            !apply_set(&cfg, "web.agent_reply", Some("false"))
                .unwrap()
                .web
                .marks_replies()
        );
        let quiet = apply_set(&cfg, "web.suggest_replies", Some("false")).unwrap();
        assert!(!quiet.web.suggest_replies && !loosening(&cfg, &quiet) && !loosening(&quiet, &cfg));
        let hidden = apply_set(&cfg, "web.search", Some("false")).unwrap();
        assert!(cfg.web.search && !hidden.web.search && !loosening(&cfg, &hidden) && !loosening(&hidden, &cfg));
        let own = apply_set(&cfg, "web.relay_words", Some("false")).unwrap();
        assert!(cfg.web.relay_words && !own.web.relay_words && !loosening(&cfg, &own) && !loosening(&own, &cfg));
        assert_eq!(cfg.web.text_app, "default");
        let zed = apply_set(&cfg, "web.text_app", Some("zed")).unwrap();
        assert!(zed.web.text_app == "zed" && !loosening(&cfg, &zed));
        // 能指定任意的 App 時，Terminal 會執行 Agent 寫的腳本
        for bad in [
            "Terminal",
            "terminal",
            "ZED",
            "zed ",
            "/Applications/Utilities/Terminal.app",
            "../zed",
            "",
        ] {
            assert!(apply_set(&cfg, "web.text_app", Some(bad)).is_err(), "{bad:?}");
        }
        let no_images = apply_set(&cfg, "web.chat_images", Some("false")).unwrap();
        assert!(!no_images.web.chat_images);
    }

    /// lobby：預設關閉；開啟與提高接力次數是放寬，關著時改次數不是；超出範圍與變形都拒絕
    #[test]
    fn the_lobby_is_off_until_you_turn_it_on() {
        let cfg = Config::default();
        assert!(!cfg.lobby.enabled && cfg.lobby.mentions == 6);
        let set = |c: &Config, key: &str, v: &str| apply_set(c, key, Some(v)).unwrap();
        let on = set(&cfg, "lobby.enabled", "true");
        assert!(on.lobby.enabled && loosening(&cfg, &on) && !loosening(&on, &cfg));
        assert!(loosening_what(&cfg, &on).contains("mention"));
        let more = set(&on, "lobby.mentions", "7");
        assert!(loosening(&on, &more) && !loosening(&more, &on));
        assert!(
            !loosening(&cfg, &set(&cfg, "lobby.mentions", "20")),
            "off: nothing is relayed"
        );
        let none = set(&cfg, "lobby.mentions", "0");
        let quiet = set(&none, "lobby.enabled", "true");
        assert!(loosening(&none, &quiet) && !loosening_what(&none, &quiet).contains("mention"));
        for bad in ["21", "-1", "1.5", "", "all", "٣", "4294967296"] {
            assert!(apply_set(&cfg, "lobby.mentions", Some(bad)).is_err(), "{bad:?}");
        }
        for bad in ["1", "True", "on", ""] {
            assert!(apply_set(&cfg, "lobby.enabled", Some(bad)).is_err(), "{bad:?}");
        }
    }

    /// 預設開啟的開關：只有重新開啟瀏覽器畫面是放寬；只接受 true、false
    #[test]
    fn optional_parts_are_on_until_you_turn_them_off() {
        let cfg = Config::default();
        // 預設關閉，開啟才是放寬
        let on = apply_web(&cfg, "db.create_databases", Some("true")).unwrap();
        assert!(on.db.create_databases && loosening(&cfg, &on) && !loosening(&on, &cfg));
        assert!(loosening_what(&cfg, &on).contains("drop the ones that other agents created"));
        assert_eq!(
            current_value(&cfg, "db.create_databases"),
            Some(toml::Value::Boolean(false))
        );
        for key in [
            "backup.enabled",
            "backup.agent_files",
            "agent.browser_view",
            "agent.project_maps",
        ] {
            assert_eq!(current_value(&cfg, key), Some(toml::Value::Boolean(true)), "{key}");
            let off = apply_web(&cfg, key, Some("false")).unwrap();
            assert_eq!(current_value(&off, key), Some(toml::Value::Boolean(false)), "{key}");
            assert!(!loosening(&cfg, &off), "{key}");
            assert_eq!(loosening(&off, &cfg), key == "agent.browser_view", "{key}");
            assert_eq!(apply_set(&off, key, None).unwrap(), cfg, "{key}");
            for bad in ["no", "0", "True", " true", ""] {
                assert!(apply_set(&cfg, key, Some(bad)).is_err(), "{key} {bad:?}");
            }
        }
        let mut off = cfg.clone();
        off.agent.browser_view = false;
        assert!(loosening_what(&off, &cfg).contains("take over"));
    }

    /// agent.prevent_sleep：預設開啟；開關都不是放寬；只接受 true、false
    #[test]
    fn prevent_sleep_is_a_plain_switch() {
        let cfg = Config::default();
        assert!(cfg.agent.prevent_sleep, "on by default");
        let off = apply_set(&cfg, "agent.prevent_sleep", Some("false")).unwrap();
        assert!(!off.agent.prevent_sleep);
        assert!(!loosening(&cfg, &off) && !loosening(&off, &cfg));
        assert!(
            apply_set(&off, "agent.prevent_sleep", None)
                .unwrap()
                .agent
                .prevent_sleep
        );
        assert!(apply_set(&cfg, "agent.prevent_sleep", Some("no")).is_err());
    }

    /// agent.decoys：預設開啟；關閉需 --yes (放寬)，開啟不需
    #[test]
    fn decoys_key() {
        let cfg = Config::default();
        assert!(cfg.agent.decoys, "on by default");
        let off = apply_set(&cfg, "agent.decoys", Some("false")).unwrap();
        assert!(!off.agent.decoys && loosening(&cfg, &off));
        let on = apply_set(&off, "agent.decoys", Some("true")).unwrap();
        assert!(on.agent.decoys && !loosening(&off, &on));
        assert!(apply_set(&off, "agent.decoys", None).unwrap().agent.decoys);
        assert!(apply_set(&cfg, "agent.decoys", Some("no")).is_err());
    }

    /// agent.lsp：加入 csharp 需 --yes (放寬：MSBuild 執行 repo 的程式)；其他語言、移除、unset 不需；
    /// 名稱以位元組完全相等比對，變形一律拒絕；WebUI 可直接改 (加入 csharp 時稽核記 loosening)
    #[test]
    fn lsp_key() {
        let cfg = Config::default();
        let ts = apply_set(&cfg, "agent.lsp", Some("python, typescript python")).unwrap();
        assert_eq!(ts.agent.lsp, ["python", "typescript"]);
        assert_eq!(ts.agent.lsp_arg().unwrap(), "typescript python");
        assert!(!loosening(&cfg, &ts));
        let cs = apply_set(&ts, "agent.lsp", Some("typescript python csharp")).unwrap();
        assert!(loosening(&ts, &cs));
        assert!(loosening(&cfg, &apply_web(&cfg, "agent.lsp", Some("csharp")).unwrap()));
        for raw in [Some("typescript"), Some(""), None, Some("csharp python typescript")] {
            let n = apply_set(&cs, "agent.lsp", raw).unwrap();
            assert!(!loosening(&cs, &n), "{raw:?}");
        }
        assert!(apply_set(&cs, "agent.lsp", None).unwrap().agent.lsp.is_empty());
        for bad in [
            "CSharp",
            "c#",
            "python;id",
            "$(id)",
            "rust",
            "../csharp",
            "ｃsharp",
            "python\ncsharp",
        ] {
            assert!(apply_set(&cfg, "agent.lsp", Some(bad)).is_err(), "{bad:?}");
            assert!(apply_web(&cfg, "agent.lsp", Some(bad)).is_err(), "{bad:?}");
        }
        assert_eq!(level("agent.lsp"), Some(Level::Direct));
        for bad in ["agent.LSP", "agent.lsp ", "Agent.lsp"] {
            assert_eq!(level(bad), None, "{bad:?}");
        }
    }

    /// agent.apt_packages：加入套件需 --yes (放寬)；移除、清空、unset 不需；名稱與個數在 set 時檢查
    #[test]
    fn apt_packages_key() {
        let cfg = Config::default();
        let new = apply_set(&cfg, "agent.apt_packages", Some("ffmpeg imagemagick")).unwrap();
        assert_eq!(new.agent.apt_packages, ["ffmpeg", "imagemagick"]);
        assert!(loosening(&cfg, &new));
        // `,` 與多個空白也可分隔；重複只留一個
        let same = apply_set(&cfg, "agent.apt_packages", Some(" ffmpeg,imagemagick  ffmpeg ")).unwrap();
        assert_eq!(same.agent.apt_packages, new.agent.apt_packages);
        // 加入新的套件：放寬
        let more = apply_set(&new, "agent.apt_packages", Some("ffmpeg imagemagick jq")).unwrap();
        assert!(loosening(&new, &more));
        let swap = apply_set(&new, "agent.apt_packages", Some("ffmpeg jq")).unwrap();
        assert!(loosening(&new, &swap), "replacing a package adds one");
        // 縮小、清空、unset：不需 --yes
        for raw in [Some("ffmpeg"), Some(""), Some("imagemagick ffmpeg"), None] {
            let n = apply_set(&new, "agent.apt_packages", raw).unwrap();
            assert!(!loosening(&new, &n), "{raw:?}");
        }
        assert!(
            apply_set(&new, "agent.apt_packages", Some(""))
                .unwrap()
                .agent
                .apt_packages
                .is_empty()
        );
        assert!(
            apply_set(&new, "agent.apt_packages", None)
                .unwrap()
                .agent
                .apt_packages
                .is_empty()
        );
        // get 顯示清單
        let table = to_table(&new).unwrap();
        assert_eq!(
            get_path(&table, "agent.apt_packages").unwrap().to_string(),
            r#"["ffmpeg", "imagemagick"]"#
        );
        let many: Vec<String> = (0..33).map(|i| format!("pkg{i}")).collect();
        assert!(apply_set(&cfg, "agent.apt_packages", Some(&many[..32].join(" "))).is_ok());
        for bad in [
            "-oDpkg::Pre-Invoke::=id",
            "--allow-unauthenticated",
            "ffmpeg --allow-unauthenticated",
            "foo;rm",
            "foo\nbar",
            "$(id)",
            "pkg=1.0",
            "pkg:amd64",
            "FFmpeg",
            ".x",
            "+x",
            "a",
            &"a".repeat(65),
            &many.join(" "),
        ] {
            assert!(apply_set(&cfg, "agent.apt_packages", Some(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn web_changes_apply_in_any_order() {
        let cfg = Config::default();
        let all = |changes: &[(&'static str, &str)]| {
            let c: Vec<_> = changes.iter().map(|(k, v)| (*k, Some((*v).to_string()))).collect();
            super::apply_web_all(&cfg, &c)
        };
        let github = [
            ("github.enabled", "true"),
            ("github.app_id", "12345"),
            ("github.repos", "acme/app"),
        ];
        let steps = all(&github).unwrap();
        let on = &steps.last().unwrap().1;
        assert!(on.github.enabled && on.github.app_id == 12345 && on.github.repos == ["acme/app"]);
        // 每一步都合格，每個鍵只出現一次；啟用仍算放寬
        assert_eq!(
            steps.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
            ["github.app_id", "github.repos", "github.enabled"]
        );
        assert!(steps.iter().all(|(_, c)| c.check().is_ok()));
        assert!(loosening(&steps[1].1, on));
        let gitlab = [
            ("gitlab.enabled", "true"),
            ("gitlab.url", "https://gitlab.example.com"),
            ("gitlab.bot_username", "uran-bot"),
            ("gitlab.projects", "acme/app"),
        ];
        assert!(all(&gitlab).unwrap().last().unwrap().1.gitlab.enabled);
        // 停用 Push 與開 PR：不論先後
        let deny = [("github.allow.push", "false"), ("github.allow.create_pr", "false")];
        assert!(!all(&deny).unwrap().last().unwrap().1.github.allow.push);

        // 真的沒填、填錯的仍拒絕，錯誤指向該改的欄位
        let err = |c: &[(&'static str, &str)]| all(c).unwrap_err().0;
        assert_eq!(err(&github[..1]), "github: app_id is required when enabled");
        assert_eq!(err(&github[..2]), "github: set github.repos or github.owners");
        let bad = [github[0], github[1], ("github.repos", "https://github.com/acme/app")];
        assert!(err(&bad).starts_with("github: repos must be owner/repo"));
        // 唯讀、不認得的鍵不因排序而放行
        assert!(err(&[github[1], ("network.allow", "evil.example")]).contains("unknown key"));
        assert!(all(&[]).unwrap().is_empty());
    }

    #[test]
    fn github_keys_and_loosening() {
        let mut cfg = Config::default();
        for (k, v) in [
            ("github.owners", "acme"),
            ("github.repos", "other/app"),
            ("github.extra_branch_prefixes", "fix/"),
            ("github.public_repos", "allow"),
            ("github.approval.push_ci", "auto"),
        ] {
            let new = apply_set(&cfg, k, Some(v)).unwrap();
            assert!(loosening(&cfg, &new), "{k}");
            // 反方向是收緊
            assert!(!loosening(&new, &cfg), "{k}");
            cfg = new;
        }
        // 缺少 App ID 時不能啟用
        assert!(apply_set(&cfg, "github.enabled", Some("true")).is_err());
        cfg = apply_set(&cfg, "github.app_id", Some("12345")).unwrap();
        let on = apply_set(&cfg, "github.enabled", Some("true")).unwrap();
        assert!(loosening(&cfg, &on));
        for (k, v) in [
            ("github.exclude", "acme/secret"),
            ("github.owners", ""),
            ("github.public_repos", "ask"),
            ("github.allow.create_pr", "false"),
            ("github.approval.create_pr", "ask"),
        ] {
            let new = apply_set(&on, k, Some(v)).unwrap();
            assert!(!loosening(&on, &new), "{k}={v}");
            if k != "github.approval.create_pr" {
                assert!(loosening(&new, &on), "{k}: undoing it");
            }
        }
        let off = apply_set(&on, "github.enabled", Some("false")).unwrap();
        assert!(!loosening(&on, &off), "nothing else gives the agent access to GitHub");
        for (k, v) in [
            ("github.app_id", "-1"),
            ("github.app_id", "x"),
            ("github.repos", "acme"),
            ("github.repos", "acme/app/extra"),
            ("github.repos", "../app"),
            ("github.repos", "https://github.com/acme/app"),
            ("github.owners", "acme/app"),
            ("github.owners", "a--b/.."),
            ("github.public_repos", "ALLOW"),
            ("github.approval.push", "never"),
            ("github.url", "https://ghe.example"),
        ] {
            assert!(apply_set(&on, k, Some(v)).is_err(), "{k}={v}");
        }
    }

    #[test]
    fn gitlab_keys_and_loosening() {
        let mut cfg = Config::default();
        for (k, v) in [
            ("gitlab.url", "https://gitlab.example.com"),
            ("gitlab.projects", "7, team/app"),
            ("gitlab.groups", "team"),
            ("gitlab.trusted_users", "alice,bob"),
            ("gitlab.bot_username", "uran-bot"),
            ("gitlab.branch_prefix", "bot/"),
            ("gitlab.extra_branch_prefixes", "fix/, feat-"),
            ("gitlab.mr.allow_untrusted_creators", "true"),
            ("gitlab.issue.allow_untrusted_creators", "true"),
        ] {
            let new = apply_set(&cfg, k, Some(v)).unwrap();
            assert!(loosening(&cfg, &new), "{k}");
            cfg = new;
        }
        assert_eq!(cfg.gitlab.extra_branch_prefixes, ["fix/", "feat-"]);
        // 移除前綴是收緊；重複、與主要前綴相同、格式不對、超過上限都拒絕
        let fewer = apply_set(&cfg, "gitlab.extra_branch_prefixes", Some("fix/")).unwrap();
        assert!(!loosening(&cfg, &fewer));
        for bad in [
            "fix/,fix/",
            "bot/",
            "Fix/",
            "../",
            "main",
            &(0..11).map(|i| format!("p{i}/")).collect::<Vec<_>>().join(","),
        ] {
            assert!(
                apply_set(&cfg, "gitlab.extra_branch_prefixes", Some(bad)).is_err(),
                "{bad}"
            );
        }
        assert_eq!(cfg.gitlab.force_push_patterns(), ["bot/*", "fix/*", "feat-*"]);
        assert_eq!(
            cfg.gitlab.projects,
            [ProjectRef::Id(7), ProjectRef::Path("team/app".into())]
        );
        let on = apply_set(&cfg, "gitlab.enabled", Some("true")).unwrap();
        assert!(loosening(&cfg, &on));
        assert!(crate::time::parse_rfc3339(&on.gitlab.since).is_some(), "since recorded");
        // 縮小範圍不需 --yes
        for (k, v) in [
            ("gitlab.projects", "7"),
            ("gitlab.trusted_users", "alice"),
            ("gitlab.allow.process_issue", "false"),
            ("gitlab.mr.allow_untrusted_creators", "false"),
            ("gitlab.enabled", "false"),
            ("gitlab.poll_interval", "300"),
            ("gitlab.comment_visibility", "internal"),
        ] {
            assert!(!loosening(&on, &apply_set(&on, k, Some(v)).unwrap()), "{k}={v}");
        }
        assert!(loosening(
            &on,
            &apply_set(&on, "gitlab.comment_visibility", Some("public")).unwrap()
        ));
        assert!(loosening(
            &on,
            &apply_set(&on, "gitlab.trusted_users", Some("alice,Mallory")).unwrap()
        ));
        assert!(loosening(
            &on,
            &apply_set(&on, "gitlab.groups", Some("team,other")).unwrap()
        ));
        // 類型自己的信任名單：縮小不需 --yes；多了人 (含全域名單以外的人、unset 後回到較大的全域名單) 需要
        let narrowed = apply_set(&on, "gitlab.mr.trusted_users", Some("alice")).unwrap();
        assert!(!loosening(&on, &narrowed));
        assert_eq!(narrowed.gitlab.trusted_list("mr"), ["alice"]);
        let wide = apply_set(&on, "gitlab.trusted_users", Some("alice,bob")).unwrap();
        let narrowed = apply_set(&wide, "gitlab.mr.trusted_users", Some("alice")).unwrap();
        assert!(
            loosening(
                &narrowed,
                &apply_set(&narrowed, "gitlab.mr.trusted_users", None).unwrap()
            ),
            "unset widens back"
        );
        assert!(loosening(
            &on,
            &apply_set(&on, "gitlab.issue.trusted_users", Some("Mallory")).unwrap()
        ));
        assert!(
            !loosening(&on, &apply_set(&on, "gitlab.issue.trusted_users", Some("")).unwrap()),
            "empty = nobody"
        );
        assert!(apply_set(&on, "gitlab.issue.trusted_users", Some("a b")).is_err());
        // 觸發者：規則同信任的使用者 (加人需要 --yes；縮小、空字串、只差大小寫不需要)
        let trig = apply_set(&on, "gitlab.trigger_users", Some("alice")).unwrap();
        assert!(loosening(&on, &trig), "first trigger");
        assert!(trig.gitlab.can_trigger("mr", "Alice") && !trig.gitlab.can_trigger("mr", "bob"));
        for (k, v) in [
            ("gitlab.trigger_users", "ALICE"),
            ("gitlab.trigger_users", ""),
            ("gitlab.mr.trigger_users", "alice"),
            ("gitlab.mr.trigger_users", ""),
            ("gitlab.issue.trigger_users", ""),
        ] {
            assert!(!loosening(&trig, &apply_set(&trig, k, Some(v)).unwrap()), "{k}={v}");
        }
        for (k, v) in [
            ("gitlab.trigger_users", "alice,Mallory"),
            ("gitlab.mr.trigger_users", "mallory"),
            ("gitlab.issue.trigger_users", "\u{0430}lice"),
        ] {
            match apply_set(&trig, k, Some(v)) {
                Ok(c) => assert!(loosening(&trig, &c), "{k}={v}"),
                Err(_) => assert!(!v.is_ascii(), "{k}={v}: only non-ASCII names are refused"),
            }
        }
        let none = apply_set(&trig, "gitlab.mr.trigger_users", Some("")).unwrap();
        assert!(!none.gitlab.can_trigger("mr", "alice") && none.gitlab.can_trigger("issue", "alice"));
        assert!(
            loosening(&none, &apply_set(&none, "gitlab.mr.trigger_users", None).unwrap()),
            "unset widens back"
        );
        // 信任的使用者不是觸發者
        let only_trusted = apply_set(&on, "gitlab.trusted_users", Some("alice,carol")).unwrap();
        assert!(!only_trusted.gitlab.can_trigger("mr", "carol"));
        assert!(apply_set(&on, "gitlab.mr.trigger_users", Some("a b")).is_err());
        // 核准設定：auto 需要 --yes，改回 ask 不需要；只接受 ask／auto
        for k in ["gitlab.approval.push_ci", "gitlab.approval.approve"] {
            let auto = apply_set(&on, k, Some("auto")).unwrap();
            assert!(loosening(&on, &auto), "{k}");
            assert!(!loosening(&auto, &apply_set(&auto, k, Some("ask")).unwrap()), "{k}");
            for bad in ["AUTO", "yes", "", "auto "] {
                assert!(apply_set(&on, k, Some(bad)).is_err(), "{k}={bad:?}");
            }
        }
        // 舊的鍵已不存在
        for old in ["gitlab.mr.projects", "gitlab.issue.mode", "gitlab.mr.allow_approve"] {
            assert!(
                apply_set(&on, old, Some("1")).unwrap_err().0.contains("unknown key"),
                "{old}"
            );
        }
        // 啟用後 since 不會被重設
        let again = apply_set(&on, "gitlab.poll_interval", Some("120")).unwrap();
        assert_eq!(again.gitlab.since, on.gitlab.since);
        // 三層的鍵也讀得到
        let table = to_table(&on).unwrap();
        assert_eq!(get_path(&table, "gitlab.allow.push").unwrap().as_bool(), Some(true));
    }

    /// 級別表：KEYS 與 db.enabled 的每一個鍵都有級別；WebUI 顯示的每一個鍵 (proto) 都在表內；
    /// 待確認的鍵與提案的鍵一致；表外的鍵、變形的鍵名一律沒有級別
    #[test]
    fn every_key_has_a_level() {
        for k in KEYS.iter().chain(["db.enabled"].iter()) {
            assert!(level(k).is_some(), "{k}");
        }
        for (k, _) in LEVELS {
            assert!(KEYS.contains(k) || *k == "db.enabled", "{k} is not a setting");
        }
        let web: Vec<&str> = uran_web_proto::settings::SETTINGS.iter().map(|(k, _)| *k).collect();
        let mine: Vec<&str> = LEVELS.iter().map(|(k, _)| *k).collect();
        assert_eq!(
            web, mine,
            "proto SETTINGS and LEVELS list the same keys in the same order"
        );
        let confirm: Vec<&str> = LEVELS
            .iter()
            .filter(|(_, l)| *l == Level::Confirm)
            .map(|(k, _)| *k)
            .collect();
        assert_eq!(confirm, crate::proposals::KEYS);
        let ro: Vec<&str> = LEVELS
            .iter()
            .filter(|(_, l)| *l == Level::ReadOnly)
            .map(|(k, _)| *k)
            .collect();
        assert_eq!(
            ro,
            [
                "agent.apt_packages",
                "web.enabled",
                "web.port",
                "web.hostname",
                "web.user"
            ]
        );
        for bad in [
            "gitlab.URL",
            "Engine",
            " engine",
            "engine ",
            "gitlab..url",
            "gitlab.url.",
            "ｅngine",
            "network",
            "gitlab.since",
            "secret",
            "",
        ] {
            assert_eq!(level(bad), None, "{bad:?}");
        }
    }

    /// 規則群組：CLI 與 WebUI 同一套；放寬 (含從 deny 恢復預設) 要確認，`mixed` 不能設定
    #[test]
    fn rule_groups_are_set_like_other_keys() {
        let cfg = Config::default();
        let key = "permissions.package_source";
        assert_eq!(current_value(&cfg, key).unwrap().as_str(), Some("ask"));
        assert_eq!(
            current_value(&cfg, "permissions.redefine").unwrap().as_str(),
            Some("notify")
        );
        let deny = apply_web(&cfg, key, Some("deny")).unwrap();
        assert_eq!(deny, apply_set(&cfg, key, Some("deny")).unwrap());
        assert_eq!(current_value(&deny, key).unwrap().as_str(), Some("deny"));
        assert!(!loosening(&cfg, &deny));
        assert!(loosening(&deny, &apply_set(&deny, key, None).unwrap()));
        assert!(loosening(&cfg, &apply_set(&cfg, key, Some("notify")).unwrap()));
        for bad in ["mixed", "allow", "DENY", "", "ask\n"] {
            assert!(apply_set(&cfg, key, Some(bad)).is_err(), "{bad:?}");
        }
        for other in ["permissions.rules", "permissions.package", "permissions.PACKAGE_SOURCE"] {
            assert!(apply_set(&cfg, other, Some("ask")).is_err(), "{other}");
            assert!(apply_web(&cfg, other, Some("ask")).is_err(), "{other}");
        }
        let mut one = cfg.clone();
        one.permissions
            .rules
            .insert("Bash(uvx --index-url*)".into(), "silent".into());
        assert_eq!(current_value(&one, key).unwrap().as_str(), Some("mixed"));
    }

    /// `uran config set` 收到的都是文字：每個數字設定都要轉成數字才寫得進去
    #[test]
    fn every_number_can_be_set_from_text() {
        let cfg = Config::default();
        let numbers: Vec<_> = uran_web_proto::settings::SETTINGS
            .iter()
            .filter(|(_, k)| matches!(k, uran_web_proto::settings::Kind::Int))
            .map(|(k, _)| *k)
            .collect();
        assert!(numbers.contains(&"web.dev_port"));
        for key in numbers {
            let Some(now) = current_value(&cfg, key) else { continue };
            let new = apply_set(&cfg, key, Some(&now.to_string())).unwrap_or_else(|e| panic!("{key}: {e}"));
            assert_eq!(current_value(&new, key), Some(now), "{key}");
        }
    }

    #[test]
    fn web_writes_refuse_read_only_and_unknown_keys() {
        let cfg = Config::default();
        for (k, v) in [
            ("web.enabled", Some("true")),
            ("web.port", Some("2000")),
            ("web.hostname", Some("evil.example")),
            ("web.user", Some("admin")),
            ("agent.apt_packages", Some("curl")),
            // unset (恢復預設) 走同一張表
            ("web.enabled", None),
            ("agent.apt_packages", None),
            ("network", Some("x")),
            ("gitlab.URL", Some("https://gitlab.example.com")),
            ("gitlab.since", Some("2026-01-01T00:00:00Z")),
        ] {
            assert!(apply_web(&cfg, k, v).is_err(), "{k}={v:?}");
        }
        // 只開放 HTTPS 轉送的 port：變形的鍵名改不到其他 port，範圍外與不是數字的值拒絕
        assert_eq!(
            apply_web(&cfg, "web.dev_port", Some("1790")).unwrap().web.dev_port,
            1790
        );
        assert_eq!(
            apply_web(&cfg, "web.dev_port", Some("1790")).unwrap().web.port,
            cfg.web.port
        );
        for v in [
            "0",
            "80",
            "1023",
            "65536",
            "-1",
            "1782.0",
            "0x700",
            " 1782",
            "1782,1783",
            "１７８２",
            "",
        ] {
            assert!(apply_web(&cfg, "web.dev_port", Some(v)).is_err(), "{v:?}");
        }
        for k in [
            "web.Dev_port",
            "web.dev_port ",
            "web..dev_port",
            "web.dev_port.web.port",
            "web",
        ] {
            assert!(apply_web(&cfg, k, Some("1790")).is_err(), "{k:?}");
        }
        // 有 HTTPS 轉送時不能與 WebUI 或其他轉送的 port 相同
        let mut https = cfg.clone();
        https.environments.insert(
            "dev".into(),
            toml::from_str("slot = 1\nforwards = [3000, { port = 5173, host = \"app\" }]").unwrap(),
        );
        for v in [cfg.web.port.to_string().as_str(), "3000"] {
            let e = apply_web(&https, "web.dev_port", Some(v)).unwrap_err().0;
            assert!(e.contains("change web.dev_port"), "{v}: {e}");
        }
        apply_web(&https, "web.dev_port", Some("1790")).unwrap();
        assert!(apply_web(&cfg, "db.enabled", Some("true")).unwrap().db.enabled);
        assert!(!apply_web(&cfg, "db.enabled", None).unwrap().db.enabled);
        assert!(apply_web(&cfg, "db.enabled", Some("yes")).is_err());
        // 停用 db 時永久轉送一併移除；db.forward 不能由設定寫入 (只有 forward.db 與 forward.stop)
        let mut fwd = cfg.clone();
        fwd.db.enabled = true;
        fwd.db.forward = Some(15432);
        assert_eq!(apply_web(&fwd, "db.enabled", None).unwrap().db.forward, None);
        assert_eq!(
            apply_web(&fwd, "db.enabled", Some("true")).unwrap().db.forward,
            Some(15432)
        );
        for k in ["db.forward", "DB.forward", "db.forward ", "db..forward"] {
            assert!(apply_web(&fwd, k, Some("2222")).is_err(), "{k}");
        }
        assert_eq!(
            apply_web(&cfg, "engine", Some("podman")).unwrap().engine,
            crate::config::EnginePref::Podman
        );
        for bad in ["Podman", "nerdctl", " docker", ""] {
            assert!(apply_web(&cfg, "engine", Some(bad)).is_err(), "{bad:?}");
        }
        assert_eq!(
            current_value(&cfg, "agent.memory"),
            Some(toml::Value::String("8g".into()))
        );
        assert_eq!(current_value(&cfg, "gitlab.mr.trusted_users"), None);
        assert_eq!(current_value(&cfg, "db.enabled"), Some(toml::Value::Boolean(false)));
    }

    /// 移除與更換的說明不同；資料庫的密碼只在第一次建立 volume 時寫進資料庫
    #[test]
    fn secret_notices_match_what_happens() {
        for name in AGENT_SECRETS {
            assert!(set_notice(name, false).unwrap().contains("new value"));
            let u = unset_notice(name, true);
            assert!(u.starts_with("removed") && !u.contains("new value"), "{u}");
        }
        let u = unset_notice("gitlab-bot-token", true);
        assert!(u.contains("GitLab") && !u.contains("new token"), "{u}");
        assert!(unset_notice("web-password", true).contains("WebUI"));
        assert_eq!(unset_notice("github", false), "github was not set");
        for (name, role) in [("db-agent-password", "agent_db_user"), ("db-password", "postgres")] {
            assert_eq!(set_notice(name, false), None, "first value: nothing to warn about");
            let compose = include_str!("../../../runtime/compose.yml");
            assert!(compose.contains(&format!("_USER: {role}")), "{role}");
            for n in [set_notice(name, true).unwrap(), unset_notice(name, true)] {
                assert!(n.contains("ALTER ROLE") && n.contains(role), "{n}");
            }
        }
    }

    #[test]
    fn config_set_says_when_it_applies() {
        assert!(set_effect("web.chat_minutes").contains("next turn"));
        assert!(set_effect("agent.decoys").contains("20 s"));
        assert!(set_effect("agent.prevent_sleep").contains("10 s"));
        assert!(set_effect("agent.telemetry").contains("next session"));
        assert!(set_effect("gitlab.enabled").contains("applies now"));
        assert!(set_effect("agent.memory").contains("uran start"));
    }
}

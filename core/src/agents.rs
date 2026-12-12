//! Agent 與 Environment 的設定 (`settings.toml` 的 `[environments.<名稱>]`、`[agents.<名稱>]`)。
//!
//! - Environment：一個 agent 容器 (同一個 Environment 的 agent 共用)、對外網域與套件白名單 (各自選擇繼承全域、
//!   Append 或 Ignore)、套件請求的審核方式、容器的生命週期。`default` 一定存在 (沒有設定時全部繼承)。
//! - Agent：身分與設定 (名稱、所屬 Environment、Auto 規則與上限)。Tool 權限在 `~/.uran/agents/<名稱>/settings.json`
//!   ([`crate::claude::agent_settings`])；CLAUDE.md 就是 `/workspace/<名稱>/CLAUDE.md`。
//!
//! 容器的固定 IP：egress 與 portia 以來源 IP 對應 Environment ([`env_ip`])。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::{ProjectRef, valid_gitlab_path};
use crate::error::{Error, Result};

pub const DEFAULT_ENV: &str = "default";
/// Environment 的上限 (固定 IP 的數量：`.10` 起)
pub const MAX_ENVIRONMENTS: usize = 32;
/// Agent 的上限
pub const MAX_AGENTS: usize = 64;
/// 每個 Agent 的 Auto 規則上限
pub const MAX_RULES: usize = 20;
/// 每個 Environment 的網域、每個生態系的套件上限
pub const MAX_ENV_LIST: usize = 500;
/// Agent 同時執行的 Session 上限 (Auto 的並行數)
pub const MAX_CONCURRENCY: u32 = 4;
/// 每個任務的分鐘數上限
pub const MAX_TASK_MINUTES: u32 = 120;
/// Environment 閒置停止的分鐘數範圍
pub const IDLE_MINUTES: std::ops::RangeInclusive<u32> = 5..=1440;
/// 一律保留的網域 (Claude Code 本身)
pub const REQUIRED_DOMAINS: [&str; 2] = ["api.anthropic.com", "platform.claude.com"];
/// Auto 可以觸發的任務類型：GitLab 的 MR、Issue，與手動新增的任務 (`uran task add`、WebUI)
pub const TASK_KINDS: [&str; 3] = ["mr", "issue", "task"];

/// `*` 萬用字元比對 (套件白名單，與 portia 相同)
pub fn glob(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == b'*')
}

/// 不可作為 Environment 名稱 (容器名稱會與其他容器相撞)
pub const RESERVED_ENVIRONMENTS: &[&str] = &["edit"];

/// 名稱：`[a-z][a-z0-9-]{0,31}` (與 agent 名稱相同的規則)
pub fn valid_name(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// 清單的繼承方式
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Inherit {
    /// 只用全域清單
    #[default]
    Inherit,
    /// 全域清單加上 Environment 的清單
    Append,
    /// 只用 Environment 的清單
    Ignore,
}

impl Inherit {
    pub fn name(self) -> &'static str {
        match self {
            Inherit::Inherit => "inherit",
            Inherit::Append => "append",
            Inherit::Ignore => "ignore",
        }
    }

    /// 合併：`global` 與 `own` 依方式取用，去掉重複 (保留順序)
    pub fn merge(self, global: &[String], own: &[String]) -> Vec<String> {
        let parts: [&[String]; 2] = match self {
            Inherit::Inherit => [global, &[]],
            Inherit::Append => [global, own],
            Inherit::Ignore => [&[], own],
        };
        let mut out: Vec<String> = Vec::new();
        for d in parts.into_iter().flatten() {
            if !out.contains(d) {
                out.push(d.clone());
            }
        }
        out
    }
}

/// `[environments.<名稱>]`
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct EnvironmentConfig {
    /// 對外網域 (egress)
    pub domains_mode: Inherit,
    pub domains: Vec<String>,
    /// 套件白名單 (portia)
    pub packages_mode: Inherit,
    pub npm: Vec<String>,
    pub nuget: Vec<String>,
    pub pypi: Vec<String>,
    /// agent 以 `request_package` 請求白名單外的套件：`approve` 建立核准 (核准後加入白名單)、`deny` 直接拒絕
    pub package_requests: String,
    /// 容器的生命週期：`idle` 閒置 `idle_minutes` 分鐘後停止 (有 session 或 auto 任務時不停)、`always` 常駐
    pub lifecycle: String,
    pub idle_minutes: u32,
    /// 固定 IP 的編號 (`10.231.0.(10 + slot)`)：新增時由 uran 分配，之後不變 (`default` 為 0)。
    /// 依名稱排序分配的話，新增或刪除 Environment 會讓執行中的容器對應到別的 Environment 的白名單
    pub slot: u32,
    /// 永久轉送：容器內的這些 port 一直轉送到主機的 `127.0.0.1:<port>` (core daemon；重啟後恢復)。放寬
    pub forwards: Vec<u16>,
}

/// 每個 Environment 的永久轉送上限；只轉送 1024 以上的 port
pub const MAX_ENV_FORWARDS: usize = 8;
pub const MIN_FORWARD_PORT: u16 = 1024;

impl Default for EnvironmentConfig {
    fn default() -> Self {
        Self {
            domains_mode: Inherit::Inherit,
            domains: Vec::new(),
            packages_mode: Inherit::Inherit,
            npm: Vec::new(),
            nuget: Vec::new(),
            pypi: Vec::new(),
            package_requests: "approve".into(),
            lifecycle: "idle".into(),
            idle_minutes: 30,
            slot: 0,
            forwards: Vec::new(),
        }
    }
}

impl EnvironmentConfig {
    pub fn check(&self, name: &str) -> Result<()> {
        let bad = |why: String| Err(Error::new(format!("environments.{name}: {why}")));
        if self.domains.len() > MAX_ENV_LIST {
            return bad(format!("at most {MAX_ENV_LIST} domains"));
        }
        for d in &self.domains {
            match uran_web_proto::parse_domain(d) {
                Ok((canon, _)) if canon == *d => {}
                _ => return bad(format!("invalid domain {d:?}")),
            }
        }
        for (eco, list) in self.packages() {
            if list.len() > MAX_ENV_LIST {
                return bad(format!("at most {MAX_ENV_LIST} {} packages", eco.name()));
            }
            if let Some(p) = list.iter().find(|p| uran_web_proto::parse_package(eco, p).is_err()) {
                return bad(format!("invalid {} package {p:?}", eco.name()));
            }
        }
        if !matches!(self.package_requests.as_str(), "approve" | "deny") {
            return bad("package_requests must be approve or deny".into());
        }
        if !matches!(self.lifecycle.as_str(), "idle" | "always") {
            return bad("lifecycle must be idle or always".into());
        }
        if self.forwards.len() > MAX_ENV_FORWARDS {
            return bad(format!("at most {MAX_ENV_FORWARDS} forwards"));
        }
        for (i, p) in self.forwards.iter().enumerate() {
            if *p < MIN_FORWARD_PORT || self.forwards[..i].contains(p) {
                return bad(format!(
                    "forward port {p} must be {MIN_FORWARD_PORT}..=65535 and listed once"
                ));
            }
        }
        if !IDLE_MINUTES.contains(&self.idle_minutes) {
            return bad(format!(
                "idle_minutes must be {}..={}",
                IDLE_MINUTES.start(),
                IDLE_MINUTES.end()
            ));
        }
        Ok(())
    }

    pub fn packages(&self) -> [(uran_web_proto::Ecosystem, &Vec<String>); 3] {
        use uran_web_proto::Ecosystem;
        [
            (Ecosystem::Npm, &self.npm),
            (Ecosystem::Nuget, &self.nuget),
            (Ecosystem::Pypi, &self.pypi),
        ]
    }

    pub fn packages_mut(&mut self, eco: uran_web_proto::Ecosystem) -> &mut Vec<String> {
        use uran_web_proto::Ecosystem;
        match eco {
            Ecosystem::Npm => &mut self.npm,
            Ecosystem::Nuget => &mut self.nuget,
            Ecosystem::Pypi => &mut self.pypi,
        }
    }

    /// 實際的網域白名單 (一律含 [`REQUIRED_DOMAINS`])
    pub fn effective_domains(&self, global: &[String]) -> Vec<String> {
        let mut out = self.domains_mode.merge(global, &self.domains);
        for d in REQUIRED_DOMAINS {
            if !out.iter().any(|x| x == d) {
                out.push(d.to_string());
            }
        }
        out
    }
}

/// 一條 Auto 規則：任務類型，以及 MR、Issue 所在的專案或群組 (都空白時為 GitLab 範圍內的全部)
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct AutoRule {
    pub kinds: Vec<String>,
    pub projects: Vec<ProjectRef>,
    pub groups: Vec<String>,
}

impl AutoRule {
    fn check(&self, at: &str) -> Result<()> {
        let bad = |why: &str| Err(Error::new(format!("{at}: {why}")));
        if self.kinds.is_empty() || !self.kinds.iter().all(|k| TASK_KINDS.contains(&k.as_str())) {
            return bad("kinds must be mr, issue or task");
        }
        if self.projects.len() > 100 || self.groups.len() > 100 {
            return bad("at most 100 projects and 100 groups");
        }
        let project_ok = |p: &ProjectRef| match p {
            ProjectRef::Id(n) => *n > 0,
            ProjectRef::Path(s) => valid_gitlab_path(s, 2),
        };
        if !self.projects.iter().all(project_ok) || !self.groups.iter().all(|g| valid_gitlab_path(g, 1)) {
            return bad("projects must be ids or group/project paths; groups must be group paths");
        }
        Ok(())
    }

    /// 任務符合這條規則：類型相同；GitLab 任務另需專案符合 (沒有設定專案與群組時為全部)。
    /// `path` 為 oberon 回報的 `group/project`
    pub fn matches(&self, kind: &str, project_id: u64, path: &str) -> bool {
        if !self.kinds.iter().any(|k| k == kind) {
            return false;
        }
        if kind == "task" || (self.projects.is_empty() && self.groups.is_empty()) {
            return true;
        }
        self.projects.iter().any(|p| match p {
            ProjectRef::Id(n) => *n == project_id,
            ProjectRef::Path(s) => s.eq_ignore_ascii_case(path),
        }) || self.groups.iter().any(|g| {
            path.len() > g.len()
                && path.is_char_boundary(g.len())
                && path[..g.len()].eq_ignore_ascii_case(g)
                && path.as_bytes()[g.len()] == b'/'
        })
    }
}

/// `[agents.<名稱>.auto]`
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct AgentAuto {
    /// 同時執行的 Session 數 (互動 session 也佔一個名額)
    pub concurrency: u32,
    /// 每個任務的分鐘數上限：到了就停止，任務標為 failed
    pub task_minutes: u32,
    /// 依序比對 (任一條符合即可)
    pub rules: Vec<AutoRule>,
}

impl Default for AgentAuto {
    fn default() -> Self {
        Self {
            concurrency: 1,
            task_minutes: 15,
            rules: Vec::new(),
        }
    }
}

/// `[agents.<名稱>]`
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct AgentEntry {
    pub environment: String,
    pub auto: AgentAuto,
    /// claude 的 `--model` (session 與 Auto)；省略時用 Claude Code 的預設
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// session 與 Auto 的 `permissions.defaultMode` (寫進 `--settings` 的 session.json)；省略時用 settings.json 的值。
    /// 不可為 `bypassPermissions` ([`valid_permission_mode`])
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    /// 監督的 Agent (只觀察與給建議，見 docs/tasks.md)；被監督的 Agent 不能再監督別人 (兩層)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub supervises: Vec<String>,
    /// 這個 Agent 的對話能開 Thread 指揮的 Agent (docs/web/threads.md)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub coordinates: Vec<String>,
}

impl Default for AgentEntry {
    fn default() -> Self {
        Self {
            environment: DEFAULT_ENV.into(),
            auto: AgentAuto::default(),
            model: None,
            permission_mode: None,
            supervises: Vec::new(),
            coordinates: Vec::new(),
        }
    }
}

impl AgentEntry {
    /// 任務符合這個 Agent 的 Auto 規則
    pub fn accepts(&self, kind: &str, project_id: u64, path: &str) -> bool {
        self.auto.rules.iter().any(|r| r.matches(kind, project_id, path))
    }
}

/// 一個 supervisor 最多監督幾個 Agent
pub const MAX_SUPERVISES: usize = 16;
/// `coordinates` 的上限
pub const MAX_COORDINATES: usize = 16;

/// claude 的模型名稱或別名 (例：`opus`、`sonnet`、`claude-opus-5-5`、`opus[1m]`)：
/// 小寫英數開頭，之後為小寫英數與 `.-_[]`，1..=64 bytes (當成 `--model` 的值，不會被當成選項)
pub fn valid_model(m: &str) -> bool {
    uran_web_proto::admin::model_ok(m)
}

/// Agent 可選的 permission mode (`default`、`acceptEdits`、`plan`、`auto`、`dontAsk`；位元組完全相等)。
/// `bypassPermissions` 不在其中：會略過 managed 的 ask 規則，managed 設定也一律禁用
pub fn valid_permission_mode(m: &str) -> bool {
    uran_web_proto::admin::permission_mode_ok(m)
}

/// permission mode 的寬鬆程度 (稽核的 `loosening`)：plan、dontAsk < default < acceptEdits < auto。
/// 未設定 (沿用 settings.json) 以 default 計，改成 acceptEdits、auto 都算放寬
pub fn permission_mode_rank(m: Option<&str>) -> u8 {
    match m {
        Some("plan" | "dontAsk") => 0,
        Some("acceptEdits") => 2,
        Some("auto") => 3,
        _ => 1,
    }
}

/// 全部的 Environment 與 Agent 設定的檢查 (由 [`crate::config::Config::check`] 呼叫)。
pub fn check(
    environments: &BTreeMap<String, EnvironmentConfig>,
    agents: &BTreeMap<String, AgentEntry>,
    order: &[String],
) -> Result<()> {
    if environments.len() > MAX_ENVIRONMENTS {
        return Err(Error::new(format!("at most {MAX_ENVIRONMENTS} environments")));
    }
    if agents.len() > MAX_AGENTS {
        return Err(Error::new(format!("at most {MAX_AGENTS} agents")));
    }
    for (name, env) in environments {
        if !valid_name(name) {
            return Err(Error::new(format!("invalid environment name {name:?}")));
        }
        // 容器名稱 `uran-agent-<名稱>`：`edit` 會與編輯容器 `uran-agent-edit` 相撞
        if RESERVED_ENVIRONMENTS.contains(&name.as_str()) {
            return Err(Error::new(format!("environment name {name:?} is reserved")));
        }
        env.check(name)?;
        let slot_ok = if name == DEFAULT_ENV {
            env.slot == 0
        } else {
            (1..=MAX_ENVIRONMENTS as u32).contains(&env.slot)
        };
        if !slot_ok {
            return Err(Error::new(format!(
                "environments.{name}.slot must be 1..={MAX_ENVIRONMENTS} (0 for default)"
            )));
        }
        if let Some(p) = env
            .forwards
            .iter()
            .find(|p| environments.iter().any(|(n, e)| n < name && e.forwards.contains(p)))
        {
            return Err(Error::new(format!(
                "environments.{name}.forwards: port {p} is forwarded by another environment"
            )));
        }
        if let Some((other, _)) = environments.iter().find(|(n, e)| *n < name && e.slot == env.slot) {
            return Err(Error::new(format!("environments.{name}.slot is also used by {other}")));
        }
    }
    for (name, a) in agents {
        if !valid_name(name) {
            return Err(Error::new(format!("invalid agent name {name:?}")));
        }
        if a.environment != DEFAULT_ENV && !environments.contains_key(&a.environment) {
            return Err(Error::new(format!(
                "agents.{name}.environment: no environment {:?}",
                a.environment
            )));
        }
        if !(1..=MAX_CONCURRENCY).contains(&a.auto.concurrency) {
            return Err(Error::new(format!(
                "agents.{name}.auto.concurrency must be 1..={MAX_CONCURRENCY}"
            )));
        }
        if !(1..=MAX_TASK_MINUTES).contains(&a.auto.task_minutes) {
            return Err(Error::new(format!(
                "agents.{name}.auto.task_minutes must be 1..={MAX_TASK_MINUTES}"
            )));
        }
        if a.auto.rules.len() > MAX_RULES {
            return Err(Error::new(format!("agents.{name}.auto: at most {MAX_RULES} rules")));
        }
        for (i, r) in a.auto.rules.iter().enumerate() {
            r.check(&format!("agents.{name}.auto.rules[{i}]"))?;
        }
        if a.model.as_deref().is_some_and(|m| !valid_model(m)) {
            return Err(Error::new(format!(
                "agents.{name}.model must be a model name or alias (a-z, 0-9 and .-_[], at most 64)"
            )));
        }
        if a.permission_mode.as_deref().is_some_and(|m| !valid_permission_mode(m)) {
            return Err(Error::new(format!(
                "agents.{name}.permission_mode must be one of {}",
                uran_web_proto::admin::PERMISSION_MODES.join(", ")
            )));
        }
        if a.supervises.len() > MAX_SUPERVISES {
            return Err(Error::new(format!(
                "agents.{name}.supervises: at most {MAX_SUPERVISES} agents"
            )));
        }
        for (i, s) in a.supervises.iter().enumerate() {
            let target = agents
                .get(s)
                .ok_or_else(|| Error::new(format!("agents.{name}.supervises: no agent {s:?}")))?;
            if s == name || a.supervises[..i].contains(s) {
                return Err(Error::new(format!(
                    "agents.{name}.supervises: {s} is itself or listed twice"
                )));
            }
            if !target.supervises.is_empty() {
                return Err(Error::new(format!(
                    "agents.{name}.supervises: {s} supervises other agents (only two levels)"
                )));
            }
        }
        if a.coordinates.len() > MAX_COORDINATES {
            return Err(Error::new(format!(
                "agents.{name}.coordinates: at most {MAX_COORDINATES} agents"
            )));
        }
        for (i, c) in a.coordinates.iter().enumerate() {
            if !agents.contains_key(c) {
                return Err(Error::new(format!("agents.{name}.coordinates: no agent {c:?}")));
            }
            if c == name || a.coordinates[..i].contains(c) {
                return Err(Error::new(format!(
                    "agents.{name}.coordinates: {c} is itself or listed twice"
                )));
            }
        }
        if !a.supervises.is_empty()
            && let Some((other, _)) = agents.iter().find(|(_, o)| o.supervises.contains(name))
        {
            return Err(Error::new(format!(
                "agents.{name} is supervised by {other}, so it cannot supervise (only two levels)"
            )));
        }
    }
    let mut seen = Vec::new();
    for n in order {
        if !agents.contains_key(n) {
            return Err(Error::new(format!("auto.order: no agent {n:?}")));
        }
        if seen.contains(&n) {
            return Err(Error::new(format!("auto.order: {n} is listed twice")));
        }
        seen.push(n);
    }
    Ok(())
}

/// Environment 的設定 (`default` 沒有設定時為預設值)
pub fn environment<'a>(
    environments: &'a BTreeMap<String, EnvironmentConfig>,
    name: &str,
) -> Option<&'a EnvironmentConfig> {
    static DEFAULT: std::sync::OnceLock<EnvironmentConfig> = std::sync::OnceLock::new();
    environments
        .get(name)
        .or_else(|| (name == DEFAULT_ENV).then(|| DEFAULT.get_or_init(EnvironmentConfig::default)))
}

/// 所有 Environment 的名稱 (`default` 在前，其餘依名稱)
pub fn environment_names(environments: &BTreeMap<String, EnvironmentConfig>) -> Vec<String> {
    let mut out = vec![DEFAULT_ENV.to_string()];
    out.extend(environments.keys().filter(|k| *k != DEFAULT_ENV).cloned());
    out
}

/// Auto 的分派順序：`auto.order` 列出的在前，其餘依名稱
pub fn dispatch_order(agents: &BTreeMap<String, AgentEntry>, order: &[String]) -> Vec<String> {
    let mut out: Vec<String> = order.iter().filter(|n| agents.contains_key(*n)).cloned().collect();
    out.extend(agents.keys().filter(|k| !order.contains(k)).cloned());
    out
}

/// agent 網路 (`agents`) 的網段與固定 IP：`10.231.0.0/24`，Environment 依 [`environment_names`] 的順序
/// 為 `.10 + slot` ([`EnvironmentConfig::slot`])；動態分配 (其他服務、編輯容器) 只用 `.128/25`，不會與固定 IP 重疊
/// (`runtime/compose.yml` 的 `agents` 網路寫死同樣的值：由測試確認一致)
pub const AGENT_SUBNET: &str = "10.231.0.0/24";
/// 動態分配的範圍 (squid、portia 的 ACL：編輯容器等用全域白名單)
pub const AGENT_DYNAMIC: &str = "10.231.0.128/25";

pub fn env_ip(slot: u32) -> String {
    format!("10.231.0.{}", 10 + slot)
}

/// Environment 的固定 IP (沒有這個 Environment 時為 `None`)
pub fn ip_of(environments: &BTreeMap<String, EnvironmentConfig>, name: &str) -> Option<String> {
    environment(environments, name).map(|e| env_ip(e.slot))
}

/// 新 Environment 的 slot：最小的未使用編號
pub fn next_slot(environments: &BTreeMap<String, EnvironmentConfig>) -> Result<u32> {
    (1..=MAX_ENVIRONMENTS as u32)
        .find(|s| !environments.values().any(|e| e.slot == *s))
        .ok_or_else(|| Error::new(format!("at most {MAX_ENVIRONMENTS} environments")))
}

/// Environment 的容器名稱：`default` 為 `uran-agent`，其他為 `uran-agent-<名稱>`
pub fn container(env: &str) -> String {
    if env == DEFAULT_ENV {
        "uran-agent".into()
    } else {
        format!("uran-agent-{env}")
    }
}

/// compose 的服務名稱：`default` 為 `agent`，其他為 `agent-env-<名稱>`
pub fn service(env: &str) -> String {
    if env == DEFAULT_ENV {
        "agent".into()
    } else {
        format!("agent-env-{env}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(env: &str, rules: Vec<AutoRule>) -> AgentEntry {
        AgentEntry {
            environment: env.into(),
            auto: AgentAuto {
                rules,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// coordinates：自己、重複、不存在、超過 16 個都拒絕；互相指揮可以 (只有兩層由執行時擋)
    #[test]
    fn coordinates_are_checked() {
        let envs = BTreeMap::new();
        let with = |list: &[(&str, Vec<String>)]| {
            let agents: BTreeMap<String, AgentEntry> = list
                .iter()
                .map(|(n, c)| {
                    let a = AgentEntry {
                        coordinates: c.clone(),
                        ..Default::default()
                    };
                    (n.to_string(), a)
                })
                .collect();
            check(&envs, &agents, &[])
        };
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(with(&[("lead", v(&["a", "b"])), ("a", v(&[])), ("b", v(&[]))]).is_ok());
        assert!(with(&[("lead", v(&["a"])), ("a", v(&["lead"]))]).is_ok());
        assert!(with(&[("lead", v(&["lead"]))]).is_err(), "itself");
        assert!(with(&[("lead", v(&["a", "a"])), ("a", v(&[]))]).is_err(), "twice");
        assert!(with(&[("lead", v(&["ghost"]))]).is_err(), "no such agent");
        assert!(with(&[("lead", v(&["A"])), ("a", v(&[]))]).is_err(), "case");
        let many: Vec<(String, Vec<String>)> = (0..17).map(|i| (format!("a{i}"), Vec::new())).collect();
        let mut list: Vec<(&str, Vec<String>)> = many.iter().map(|(n, c)| (n.as_str(), c.clone())).collect();
        list.push(("lead", many.iter().map(|(n, _)| n.clone()).collect()));
        assert!(with(&list).is_err(), "17 agents");
        list.last_mut().unwrap().1.pop();
        assert!(with(&list).is_ok(), "16 agents");
    }

    /// 模型名稱與兩層的監督：自己、重複、不存在、被監督者再監督、supervisor 被監督都拒絕
    #[test]
    fn models_and_supervisors_are_checked() {
        for ok in ["opus", "sonnet", "claude-opus-5-5", "opus[1m]", "claude-haiku-5-5"] {
            assert!(valid_model(ok), "{ok}");
        }
        for bad in [
            "",
            "-p",
            "--dangerously-skip-permissions",
            "Opus",
            "a b",
            "a;b",
            "a\nb",
            &"a".repeat(65),
        ] {
            assert!(!valid_model(bad), "{bad}");
        }
        let envs = BTreeMap::new();
        let with = |list: &[(&str, &[&str])]| {
            let agents: BTreeMap<String, AgentEntry> = list
                .iter()
                .map(|(n, s)| {
                    let a = AgentEntry {
                        supervises: s.iter().map(|x| x.to_string()).collect(),
                        ..Default::default()
                    };
                    (n.to_string(), a)
                })
                .collect();
            check(&envs, &agents, &[])
        };
        assert!(with(&[("lead", &["a", "b"]), ("a", &[]), ("b", &[])]).is_ok());
        assert!(
            with(&[("lead", &["a"]), ("lead2", &["a"]), ("a", &[])]).is_ok(),
            "two supervisors"
        );
        assert!(with(&[("lead", &["lead"])]).is_err());
        assert!(with(&[("lead", &["a", "a"]), ("a", &[])]).is_err());
        assert!(with(&[("lead", &["ghost"])]).is_err());
        assert!(
            with(&[("top", &["lead"]), ("lead", &["a"]), ("a", &[])]).is_err(),
            "three levels"
        );
        assert!(with(&[("a", &["b"]), ("b", &["a"])]).is_err(), "cycle");
        let mut bad_model = BTreeMap::new();
        bad_model.insert(
            "a".to_string(),
            AgentEntry {
                model: Some("--help".into()),
                ..Default::default()
            },
        );
        assert!(check(&envs, &bad_model, &[]).is_err());
    }

    #[test]
    fn permission_mode_ranks() {
        let r = permission_mode_rank;
        assert!(r(Some("plan")) < r(None) && r(Some("dontAsk")) < r(Some("default")));
        assert_eq!(r(None), r(Some("default")));
        assert!(r(Some("default")) < r(Some("acceptEdits")) && r(Some("acceptEdits")) < r(Some("auto")));
    }

    /// permission mode：五個值可用；bypassPermissions 與其變形、未知值拒絕
    #[test]
    fn permission_modes_exclude_bypass() {
        let envs = BTreeMap::new();
        let with = |m: &str| {
            let mut agents = BTreeMap::new();
            agents.insert(
                "a".to_string(),
                AgentEntry {
                    permission_mode: Some(m.into()),
                    ..Default::default()
                },
            );
            check(&envs, &agents, &[])
        };
        for ok in ["default", "acceptEdits", "plan", "auto", "dontAsk"] {
            assert!(with(ok).is_ok(), "{ok}");
        }
        for bad in [
            "bypassPermissions",
            "BypassPermissions",
            "bypasspermissions",
            " bypassPermissions",
            "acceptedits",
            "ACCEPTEDITS",
            "plan\n",
            "",
            "--dangerously-skip-permissions",
        ] {
            assert!(with(bad).is_err(), "{bad:?}");
        }
        // TOML 讀入時同樣檢查
        let toml = "environment = \"default\"\npermission_mode = \"bypassPermissions\"\n";
        let entry: AgentEntry = toml::from_str(toml).unwrap();
        let mut agents = BTreeMap::new();
        agents.insert("a".to_string(), entry);
        assert!(check(&envs, &agents, &[]).is_err());
    }

    /// runtime/compose.yml 的 agents 網路與這裡的常數一致 (default 的固定 IP 為 slot 0)
    #[test]
    fn compose_network_matches_the_constants() {
        let compose = include_str!("../../runtime/compose.yml");
        assert!(compose.contains(&format!(
            "- subnet: {AGENT_SUBNET}\n          ip_range: {AGENT_DYNAMIC}\n"
        )));
        assert!(compose.contains(&format!("ipv4_address: {}\n", env_ip(0))));
    }

    #[test]
    fn glob_matches_like_portia() {
        assert!(glob("*", "x") && glob("@types/*", "@types/node") && glob("a*c", "abbc"));
        assert!(!glob("a*c", "abd") && !glob("react", "react-dom") && !glob("@types/*", "types/x"));
        assert!(glob("a**b", "ab") && glob("", ""));
    }

    #[test]
    fn names_follow_the_agent_rule() {
        for ok in ["a", "default", "web-1", &"a".repeat(32)] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in ["", "A", "1a", "-a", "a_b", "a.b", &"a".repeat(33), "é"] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn inheritance_merges_lists() {
        let g = vec!["a.com".to_string(), "b.com".to_string()];
        let own = vec!["b.com".to_string(), "c.com".to_string()];
        assert_eq!(Inherit::Inherit.merge(&g, &own), ["a.com", "b.com"]);
        assert_eq!(Inherit::Append.merge(&g, &own), ["a.com", "b.com", "c.com"]);
        assert_eq!(Inherit::Ignore.merge(&g, &own), ["b.com", "c.com"]);
        // Claude Code 的網域一律保留 (Ignore 且清單為空也一樣)
        let env = EnvironmentConfig {
            domains_mode: Inherit::Ignore,
            ..Default::default()
        };
        assert_eq!(env.effective_domains(&g), REQUIRED_DOMAINS);
    }

    #[test]
    fn environment_values_are_checked() {
        assert!(EnvironmentConfig::default().check("x").is_ok());
        let bad = [
            EnvironmentConfig {
                domains: vec!["Example.com".into()],
                ..Default::default()
            },
            EnvironmentConfig {
                domains: vec!["exa mple.com".into()],
                ..Default::default()
            },
            EnvironmentConfig {
                npm: vec!["Bad Name".into()],
                ..Default::default()
            },
            EnvironmentConfig {
                package_requests: "ask".into(),
                ..Default::default()
            },
            EnvironmentConfig {
                lifecycle: "never".into(),
                ..Default::default()
            },
            EnvironmentConfig {
                idle_minutes: 4,
                ..Default::default()
            },
            EnvironmentConfig {
                idle_minutes: 1441,
                ..Default::default()
            },
        ];
        for e in bad {
            assert!(e.check("x").is_err(), "{e:?}");
        }
        let ok = EnvironmentConfig {
            domains: vec![".github.com".into(), "crates.io".into()],
            npm: vec!["@types/*".into()],
            ..Default::default()
        };
        assert!(ok.check("x").is_ok());
    }

    #[test]
    fn rules_match_kinds_and_scope() {
        let r = AutoRule {
            kinds: vec!["mr".into()],
            projects: vec![ProjectRef::Id(7), ProjectRef::Path("g/app".into())],
            groups: vec!["team".into()],
        };
        assert!(r.matches("mr", 7, "x/y"));
        assert!(r.matches("mr", 1, "G/App"));
        assert!(r.matches("mr", 1, "team/sub/p"));
        assert!(!r.matches("mr", 1, "teams/p"), "group prefix only at /");
        assert!(!r.matches("mr", 1, "team"), "the group itself is not a project");
        assert!(!r.matches("issue", 7, "x/y"), "other kinds");
        let any = AutoRule {
            kinds: vec!["issue".into(), "task".into()],
            ..Default::default()
        };
        assert!(any.matches("issue", 99, "a/b") && any.matches("task", 0, ""));
        assert!(!any.matches("mr", 99, "a/b"));
        // 手動任務沒有專案：只看類型
        let tasks = AutoRule {
            kinds: vec!["task".into()],
            projects: vec![ProjectRef::Id(1)],
            ..Default::default()
        };
        assert!(tasks.matches("task", 0, ""));
    }

    #[test]
    fn everything_is_checked_together() {
        let mut envs = BTreeMap::new();
        let mut agents = BTreeMap::new();
        agents.insert("main".to_string(), agent(DEFAULT_ENV, vec![]));
        assert!(check(&envs, &agents, &[]).is_ok(), "default exists without a section");
        agents.insert("web".to_string(), agent("dev", vec![]));
        assert!(check(&envs, &agents, &[]).unwrap_err().0.contains("no environment"));
        envs.insert("dev".to_string(), EnvironmentConfig::default());
        assert!(
            check(&envs, &agents, &[]).unwrap_err().0.contains("slot"),
            "slot 0 is default's"
        );
        envs.get_mut("dev").unwrap().slot = 1;
        assert!(check(&envs, &agents, &["web".into(), "main".into()]).is_ok());
        // `edit` 的容器名稱會與編輯容器相撞
        let mut reserved = envs.clone();
        reserved.insert(
            "edit".into(),
            EnvironmentConfig {
                slot: 2,
                ..Default::default()
            },
        );
        assert!(check(&reserved, &agents, &[]).unwrap_err().0.contains("reserved"));
        // slot：default 固定 0、其他 1..=MAX 且不重複
        let mut more = envs.clone();
        more.insert(
            "ops".into(),
            EnvironmentConfig {
                slot: 1,
                ..Default::default()
            },
        );
        assert!(check(&more, &agents, &[]).unwrap_err().0.contains("also used by"));
        more.get_mut("ops").unwrap().slot = MAX_ENVIRONMENTS as u32 + 1;
        assert!(check(&more, &agents, &[]).is_err());
        assert_eq!(next_slot(&envs).unwrap(), 2);
        more.remove("ops");
        more.insert(
            DEFAULT_ENV.into(),
            EnvironmentConfig {
                slot: 3,
                ..Default::default()
            },
        );
        assert!(check(&more, &agents, &[]).is_err(), "default must stay on slot 0");
        // 永久轉送：1024 以上、同一個 Environment 不重複、不同 Environment 不共用同一個 port、最多 8 個
        let mut fw = envs.clone();
        fw.get_mut("dev").unwrap().forwards = vec![5173, 3000];
        assert!(check(&fw, &agents, &[]).is_ok());
        for bad in [
            vec![80],
            vec![1023],
            vec![5173, 5173],
            (2000..2009).collect::<Vec<u16>>(),
        ] {
            fw.get_mut("dev").unwrap().forwards = bad.clone();
            assert!(check(&fw, &agents, &[]).is_err(), "{bad:?}");
        }
        fw.get_mut("dev").unwrap().forwards = vec![5173];
        fw.insert(
            DEFAULT_ENV.into(),
            EnvironmentConfig {
                forwards: vec![5173],
                ..Default::default()
            },
        );
        assert!(check(&fw, &agents, &[]).unwrap_err().0.contains("another environment"));
        assert!(
            check(&envs, &agents, &["web".into(), "web".into()]).is_err(),
            "duplicated"
        );
        assert!(check(&envs, &agents, &["nobody".into()]).is_err(), "unknown agent");
        agents.insert("Bad".to_string(), AgentEntry::default());
        assert!(check(&envs, &agents, &[]).is_err());
        agents.remove("Bad");
        let mut a = agent(DEFAULT_ENV, vec![AutoRule::default()]);
        assert!(
            check(&envs, &BTreeMap::from([("x".into(), a.clone())]), &[]).is_err(),
            "rule without kinds"
        );
        a.auto.rules = vec![AutoRule {
            kinds: vec!["push".into()],
            ..Default::default()
        }];
        assert!(check(&envs, &BTreeMap::from([("x".into(), a.clone())]), &[]).is_err());
        for (c, m, ok) in [
            (0, 15, false),
            (5, 15, false),
            (4, 120, true),
            (1, 0, false),
            (1, 121, false),
        ] {
            let mut a = AgentEntry::default();
            a.auto.concurrency = c;
            a.auto.task_minutes = m;
            assert_eq!(
                check(&envs, &BTreeMap::from([("x".into(), a)]), &[]).is_ok(),
                ok,
                "{c} {m}"
            );
        }
    }

    #[test]
    fn dispatch_order_and_addresses() {
        let agents: BTreeMap<String, AgentEntry> = ["a", "b", "c"]
            .iter()
            .map(|n| (n.to_string(), AgentEntry::default()))
            .collect();
        assert_eq!(dispatch_order(&agents, &["c".into()]), ["c", "a", "b"]);
        assert_eq!(dispatch_order(&agents, &["x".into(), "b".into()]), ["b", "a", "c"]);
        let envs: BTreeMap<String, EnvironmentConfig> = [
            ("web", EnvironmentConfig::default()),
            ("api", EnvironmentConfig::default()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        assert_eq!(environment_names(&envs), ["default", "api", "web"]);
        assert_eq!(
            (env_ip(0), env_ip(32)),
            ("10.231.0.10".to_string(), "10.231.0.42".to_string())
        );
        assert!(environment(&envs, "default").is_some() && environment(&envs, "nope").is_none());
        assert_eq!(
            (container("default"), container("web")),
            ("uran-agent".into(), "uran-agent-web".into())
        );
        assert_eq!(
            (service("default"), service("web")),
            ("agent".into(), "agent-env-web".into())
        );
    }
}

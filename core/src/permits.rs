//! 權限模式 (`[permissions]`)：要核准的動作與 managed-settings 的規則，各自可設 `deny` / `ask` / `notify` / `silent`。
//!
//! - `ask`：詢問 (核准或 permission prompt)
//! - `notify`：直接執行，WebUI 通知 (`notices`)
//! - `silent`：直接執行，只留稽核
//! - `deny`：拒絕 (只用於規則；動作的拒絕由各自的設定負責)
//!
//! 規則的風險分類寫死在這裡 (設定不能改分類)：高風險 (讀秘密、改 credential 或 remote、外送、繞過規則) 預設 `deny`，
//! 編輯 `CLAUDE.md` 與 `.claude/`、指令臨時換套件來源預設 `ask`，背景執行與改變指令名稱的意義預設 `notify`，
//! 其他內嵌的 deny 預設 `notify`、ask 維持 `ask`。
//! force push 與丟棄變更的規則由 `gitlab.force_push`、`agent.git_discard` 管，不在這裡。

use crate::config::Config;
use crate::error::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mode {
    Deny,
    Ask,
    Notify,
    Silent,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        Some(match s {
            "deny" => Mode::Deny,
            "ask" => Mode::Ask,
            "notify" => Mode::Notify,
            "silent" => Mode::Silent,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Deny => "deny",
            Mode::Ask => "ask",
            Mode::Notify => "notify",
            Mode::Silent => "silent",
        }
    }

    /// 直接執行 (`notify`、`silent`)
    pub fn runs(self) -> bool {
        matches!(self, Mode::Notify | Mode::Silent)
    }
}

/// 可設定模式的核准動作 (`permissions.<動作>`，預設 `ask`)：`package`、`forward`、`transfer`
pub const ACTIONS: [&str; 3] = [
    crate::commands::daemon::PACKAGE_ACTION,
    crate::commands::daemon::FORWARD_ACTION,
    crate::commands::daemon::TRANSFER_ACTION,
];

/// 主對話可代核准的請求 (`agents.<名稱>.approves`)。其他 (套件、讀範圍外的 MR、對任意 MR 留言、MR 的 approve 與 review、
/// 以 bot 回覆、force push、推別人的分支、`request_approval`) 固定只能由你核准
pub const APPROVABLE: [&str; 9] = uran_web_proto::agents::APPROVABLE;

/// `approves` 省略時的預設
pub const DEFAULT_APPROVES: [&str; 3] = ["comment", "push", "create_mr"];

/// Agent 的主對話可以代核准的名稱
pub fn approves(cfg: &Config, agent: &str) -> Vec<String> {
    cfg.agents.get(agent).map(entry_approves).unwrap_or_default()
}

/// Agent 設定的代核准名稱 (省略時為 [`DEFAULT_APPROVES`])
pub fn entry_approves(a: &crate::agents::AgentEntry) -> Vec<String> {
    match &a.approves {
        Some(l) => l.clone(),
        None => DEFAULT_APPROVES.iter().map(|s| s.to_string()).collect(),
    }
}

/// 這個核准在 `names` (approves) 的範圍內：`push` 只限只因 CI 檔要核准的 push (原因只有 `ci`：沒有覆蓋 commit、
/// 不是別人的分支、不是空專案的第一次 push、不是大量 push)
pub fn parent_may_approve(names: &[String], a: &crate::tasks::Approval) -> bool {
    use crate::commands::daemon::{CLAIM_ACTION, FORWARD_ACTION, TRANSFER_ACTION};
    names.iter().any(|n| match n.as_str() {
        "comment" | "create_mr" | "issue_update" | "mr_update" | "clone" => a.action == format!("gitlab {n}"),
        "push" => a.action == "push ci" && !a.detail.contains(' ') && a.reasons.as_deref() == Some("ci"),
        "claim" => a.action == CLAIM_ACTION,
        "transfer" => a.action == TRANSFER_ACTION,
        "forward" => a.action == FORWARD_ACTION,
        _ => false,
    })
}

/// 規則的風險分類
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Risk {
    /// 讀秘密、改 credential、registry 或 remote、外送、繞過規則比對：預設 deny
    High,
    /// 編輯 workspace 的 `CLAUDE.md`、`.claude/`：預設 ask，可暫時允許
    ClaudeFiles,
    /// `uran-bg start`：預設 notify
    Background,
    /// 指令臨時換套件來源 (設定群組 `permissions.package_source`)：預設 ask
    Source,
    /// 讓之後的指令名稱或 git 設定代表別的 (alias、`hash -p`、`git -c include.path`；設定群組 `permissions.redefine`)：
    /// 預設 notify
    Redefine,
    /// 其他：內嵌在 deny 的預設 notify，在 ask 的維持 ask
    Other,
}

/// 一起設定的規則 (`uran config set <鍵>`、WebUI)：各條規則仍存在 `permissions.rules`，也能以 `uran permission` 分開設定
pub const GROUPS: [(&str, Risk); 2] = [
    ("permissions.redefine", Risk::Redefine),
    ("permissions.package_source", Risk::Source),
];

/// 指令臨時換套件來源的關鍵字。`npm --registry`、`pip --index-url`、`dotnet restore --source` 等不在這裡 (高風險)
const SOURCE: &[&str] = &[
    "Bash(npx --registry",
    "Bash(pnpx --registry",
    "Bash(yarn * --registry",
    "Bash(yarn --registry",
    "Bash(uvx --index-url",
    "Bash(dotnet build*--source",
    "UV_EXTRA_INDEX_URL",
    "find-links",
    "FIND_LINKS",
    "configfile",
    "config-file",
    "CONFIG_FILE",
    "userconfig",
    "USERCONFIG",
    "globalconfig",
    "GLOBALCONFIG",
];

/// 高風險的關鍵字 (規則字串含任一個即為高風險)。寧可多列：多列只是預設較嚴
const HIGH: &[&str] = &[
    // 外送與探測
    "curl",
    "wget",
    "nc ",
    "ncat",
    "netcat",
    "socat",
    "telnet",
    "ssh",
    "scp",
    "sftp",
    "rsync",
    "ftp",
    "dig ",
    "nslookup",
    "host ",
    "nmap",
    "publish",
    "nuget push",
    "twine",
    "WebSearch",
    "git push*://",
    "git push*@",
    // credential、remote、registry
    "git remote",
    "git config",
    "credential",
    "login",
    "adduser",
    "npm token",
    "pip config",
    "yarn config",
    "registry",
    "REGISTRY",
    "index-url",
    "INDEX",
    "--index",
    "-index",
    " -i ",
    "--source",
    "-s ",
    "add source",
    "update source",
    "enable source",
    "NUGET",
    "nuget.config",
    "NuGet.Config",
    ".nuget",
    "npmrc",
    "pip.conf",
    "pip/",
    "uv.toml",
    "uv/",
    "GITHUB_TOKEN",
    "environ",
    "Bash(env)",
    "printenv",
    ".git/config",
    ".git/info",
    // 繞過規則比對 (從 stdin 執行、絕對路徑、sparse-checkout、install script 與 binary 的旗標)、plugin
    "Bash(sh",
    "Bash(bash",
    "Bash(zsh",
    "Bash(python",
    "Bash(node -",
    "Bash(/",
    "parse",
    "PARSE",
    "skip-worktree",
    "ignore-scripts",
    "ignore_scripts",
    "IGNORE_SCRIPTS",
    "binary",
    "BINARY",
    "plugin",
    // workspace 在主機上：你在主機執行 git、開 VS Code、進入資料夾、用 Claude Code 時會執行的檔案
    ".git/hooks",
    ".vscode",
    ".envrc",
    ".husky",
    ".pre-commit-config",
    ".mcp.json",
];

pub fn risk(rule: &str) -> Risk {
    if rule.starts_with("Bash(") && SOURCE.iter().any(|k| rule.contains(k)) {
        Risk::Source
    } else if rule.starts_with("Read(") || HIGH.iter().any(|k| rule.contains(k)) {
        Risk::High
    } else if rule.starts_with("Edit(//workspace/") && (rule.ends_with("/CLAUDE.md)") || rule.contains("/.claude/")) {
        Risk::ClaudeFiles
    } else if rule.contains("uran-bg start") {
        Risk::Background
    } else if ["Bash(alias ", "Bash(hash -p", "Bash(git -c include"]
        .iter()
        .any(|p| rule.starts_with(p))
    {
        Risk::Redefine
    } else {
        Risk::Other
    }
}

/// 規則的預設模式：`embedded` 是內嵌 managed-settings 的位置 (`deny` 或 `ask`)
pub fn default_rule_mode(rule: &str, embedded: Mode) -> Mode {
    match risk(rule) {
        Risk::High => Mode::Deny,
        Risk::ClaudeFiles | Risk::Source => Mode::Ask,
        Risk::Background | Risk::Redefine => Mode::Notify,
        Risk::Other if embedded == Mode::Deny => Mode::Notify,
        Risk::Other => embedded,
    }
}

/// 規則實際的模式：設定值，沒有 (或不認得) 時為預設。不認得的值 fail closed 為內嵌的位置
pub fn rule_mode(cfg: &Config, rule: &str, embedded: Mode) -> Mode {
    match cfg.permissions.rules.get(rule) {
        Some(v) => Mode::parse(v).unwrap_or(embedded),
        None => default_rule_mode(rule, embedded),
    }
}

/// 設定群組 ([`GROUPS`]) 的規則與內嵌的位置；不是群組的鍵為 `None`
fn group_rules(key: &str) -> Option<Vec<(String, Mode)>> {
    let (_, kind) = GROUPS.iter().find(|(k, _)| *k == key)?;
    let rules = embedded_rules().unwrap_or_default();
    Some(rules.into_iter().filter(|(r, _)| risk(r) == *kind).collect())
}

/// 群組的規則各自設成不同的模式時 [`group_mode`] 的值 (只用於顯示，不能設定)
pub const MIXED: &str = "mixed";

/// 設定群組目前的模式；不是群組的鍵為 `None`
pub fn group_mode(cfg: &Config, key: &str) -> Option<&'static str> {
    let rules = group_rules(key)?;
    let mut modes = rules.iter().map(|(r, e)| rule_mode(cfg, r, *e));
    let first = modes.next()?;
    Some(if modes.all(|m| m == first) {
        first.as_str()
    } else {
        MIXED
    })
}

/// 把群組的每條規則設成 `mode` (`None` 為恢復預設)；與預設相同的不存。不是群組的鍵為 `None`
pub fn set_group(cfg: &Config, key: &str, mode: Option<&str>) -> Option<Result<Config>> {
    let rules = group_rules(key)?;
    let mode = match mode.map(|m| (m, Mode::parse(m))) {
        Some((_, None)) => return Some(Err(Error::new(format!("{key} must be deny, ask, notify or silent")))),
        Some((_, m)) => m,
        None => None,
    };
    let mut new = cfg.clone();
    for (r, e) in rules {
        match mode.filter(|m| *m != default_rule_mode(&r, e)) {
            Some(m) => new.permissions.rules.insert(r, m.as_str().into()),
            None => new.permissions.rules.remove(&r),
        };
    }
    Some(Ok(new))
}

/// 動作實際的模式 (預設 `ask`；不認得的值為 `ask`)
pub fn action_mode(cfg: &Config, action: &str) -> Mode {
    match cfg.permissions.actions.get(action).and_then(|v| Mode::parse(v)) {
        Some(m) if m != Mode::Deny => m,
        _ => Mode::Ask,
    }
}

/// 設定的檢查：動作只認 [`ACTIONS`] 與 `ask`/`notify`/`silent`；規則要是內嵌 managed-settings 的 (不含 force push、丟棄變更)
pub fn check(cfg: &Config) -> Result<()> {
    for (k, v) in &cfg.permissions.actions {
        if !ACTIONS.contains(&k.as_str()) {
            return Err(Error::new(format!(
                "permissions: unknown action {k} (expected {})",
                ACTIONS.join(", ")
            )));
        }
        if !matches!(Mode::parse(v), Some(Mode::Ask | Mode::Notify | Mode::Silent)) {
            return Err(Error::new(format!("permissions.{k} must be ask, notify or silent")));
        }
    }
    let known = embedded_rules()?;
    for (k, v) in &cfg.permissions.rules {
        if !known.iter().any(|(r, _)| r == k) {
            return Err(Error::new(format!(
                "permissions.rules: {k} is not a configurable rule (see `uran permission list`)"
            )));
        }
        if Mode::parse(v).is_none() {
            return Err(Error::new(format!(
                "permissions.rules.\"{k}\" must be deny, ask, notify or silent"
            )));
        }
    }
    Ok(())
}

/// 內嵌 managed-settings 中可設定的規則與它的位置 (force push、丟棄變更的規則除外)
pub fn embedded_rules() -> Result<Vec<(String, Mode)>> {
    let v: serde_json::Value = serde_json::from_str(crate::assets::MANAGED_TEMPLATE)
        .map_err(|_| Error::new("embedded managed-settings.json: unexpected format"))?;
    let fixed = |r: &str| crate::assets::FORCE_PUSH_RULES.contains(&r) || crate::assets::DISCARD_RULES.contains(&r);
    let mut out = Vec::new();
    for (key, mode) in [("deny", Mode::Deny), ("ask", Mode::Ask)] {
        for r in v["permissions"][key].as_array().into_iter().flatten() {
            if let Some(r) = r.as_str().filter(|r| !fixed(r)) {
                out.push((r.to_string(), mode));
            }
        }
    }
    Ok(out)
}

/// 放寬：任一動作或規則的模式變寬 (`deny` < `ask` < `notify` < `silent`)
pub fn loosened(old: &Config, new: &Config) -> bool {
    ACTIONS.iter().any(|a| action_mode(new, a) > action_mode(old, a))
        || embedded_rules()
            .unwrap_or_default()
            .iter()
            .any(|(r, e)| rule_mode(new, r, *e) > rule_mode(old, r, *e))
}

/// 規則比對 (只用於通知與暫時允許，不是安全的關卡)：`Tool(pattern)` 對 tool 名稱與目標 (Bash 的指令、檔案路徑)。
/// pattern 的 `*`、`**` 比對任意字元；`//x` 是絕對路徑 `/x`，`~/` 是 agent 的 home。Edit 規則也適用 Write、MultiEdit、NotebookEdit
pub fn matches(rule: &str, tool: &str, target: &str) -> bool {
    let Some((kind, pat)) = rule.strip_suffix(')').and_then(|r| r.split_once('(')) else {
        return rule == tool;
    };
    let tool_ok = match kind {
        "Edit" => matches!(tool, "Edit" | "Write" | "MultiEdit" | "NotebookEdit"),
        k => k == tool,
    };
    if !tool_ok {
        return false;
    }
    let pat = if kind == "Bash" {
        pat.to_string()
    } else if let Some(p) = pat.strip_prefix("//") {
        format!("/{p}")
    } else if let Some(p) = pat.strip_prefix("~/") {
        format!("{AGENT_HOME}/{p}")
    } else {
        pat.to_string()
    };
    glob(&pat.replace("**", "*"), target)
}

/// 執行後要通知時的比對：同 [`matches`]，另外認得改變指令名稱意義的寫法出現在指令中間、直接寫 `BASH_ALIASES`、
/// 以及 `git` 的其他選項在前 (hook 的規則解析也視為同一條規則)。多通知無妨
pub fn noticed(rule: &str, tool: &str, target: &str) -> bool {
    if matches(rule, tool, target) {
        return true;
    }
    if tool != "Bash" || risk(rule) != Risk::Redefine {
        return false;
    }
    // 控制字元 (含換行) 已由 hook 換成空白
    let words: Vec<&str> = target
        .split(|c: char| c.is_whitespace() || ";&|(){}'\"`".contains(c))
        .filter(|w| !w.is_empty())
        .collect();
    let has = |w: &str| words.contains(&w);
    if rule.starts_with("Bash(alias ") {
        has("alias") && target.contains('=') || target.contains("BASH_ALIASES")
    } else if rule.starts_with("Bash(hash ") {
        words
            .windows(2)
            .any(|w| w[0] == "hash" && w[1].starts_with('-') && w[1].contains('p'))
            || target.contains("BASH_CMDS")
    } else {
        let lower = target.to_ascii_lowercase();
        has("-c") && lower.contains("include") && lower.contains(".path=")
    }
}

/// agent 容器內的 home
pub const AGENT_HOME: &str = "/home/agent";

/// `*` 比對任意字元 (含空字串) 的 glob
fn glob(pat: &str, s: &str) -> bool {
    let (p, s): (Vec<char>, Vec<char>) = (pat.chars().collect(), s.chars().collect());
    let (mut i, mut j, mut star, mut mark) = (0, 0, None, 0);
    while j < s.len() {
        if i < p.len() && p[i] != '*' && p[i] == s[j] {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = Some(i);
            mark = j;
            i += 1;
        } else if let Some(st) = star {
            i = st + 1;
            mark += 1;
            j = mark;
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_parse_and_order_from_strict_to_loose() {
        for m in [Mode::Deny, Mode::Ask, Mode::Notify, Mode::Silent] {
            assert_eq!(Mode::parse(m.as_str()), Some(m));
        }
        for bad in ["", "Ask", "allow", "notify ", "NOTIFY"] {
            assert_eq!(Mode::parse(bad), None, "{bad}");
        }
        assert!(Mode::Deny < Mode::Ask && Mode::Ask < Mode::Notify && Mode::Notify < Mode::Silent);
    }

    /// 內嵌規則的分類：高風險的都預設 deny；預設 notify 的 (放寬的) 只有這份清單，有變動時要有意識地更新
    #[test]
    fn embedded_rules_are_classified() {
        let rules = embedded_rules().unwrap();
        let loose: Vec<&str> = rules
            .iter()
            .filter(|(r, e)| default_rule_mode(r, *e).runs())
            .map(|(r, _)| r.as_str())
            .collect();
        assert_eq!(
            loose,
            [
                "Bash(git push * :*)",
                "Bash(git push * -d *)",
                "Bash(git push *--delete *)",
                "Bash(git push *--mirror*)",
                "Bash(tmux kill-*)",
                "Bash(pkill *)",
                "Bash(killall *)",
                "Bash(kill -1)",
                "Bash(kill * -1)",
                "Bash(kill -- -1)",
                "Edit(~/.claude/CLAUDE.md)",
                "Edit(~/.claude/rules/**)",
                "Edit(//workspace/**/.gitlab-ci.yml)",
                "Edit(//workspace/**/.github/workflows/**)",
                "Edit(//workspace/**/Jenkinsfile)",
                "Edit(~/.claude/output-styles/**)",
                "Edit(~/.claude/statusline-command.sh)",
                "Bash(uran-bg start*)",
                "Bash(*/uran-bg start*)",
                "Bash(alias *=*)",
                "Bash(hash -p *)",
                "Bash(git -c include*.path=*)",
            ]
        );
        // 預設 ask 的：編輯 CLAUDE.md 等，與 0.5.0 之後新增的換套件來源 (原本就有的 `npm --registry` 等維持 deny)
        let source: Vec<&str> = rules
            .iter()
            .filter(|(r, _)| risk(r) == Risk::Source)
            .map(|(r, _)| r.as_str())
            .collect();
        assert_eq!(
            source,
            [
                "Bash(npm *--userconfig*)",
                "Bash(npm *--globalconfig*)",
                "Bash(npx --registry*)",
                "Bash(pnpm *--userconfig*)",
                "Bash(pnpm *--globalconfig*)",
                "Bash(pnpx --registry*)",
                "Bash(yarn * --registry*)",
                "Bash(yarn --registry*)",
                "Bash(pip * --find-links*://*)",
                "Bash(pip3 * --find-links*://*)",
                "Bash(uv * --find-links*://*)",
                "Bash(uv --config-file*)",
                "Bash(uvx --index-url*)",
                "Bash(dotnet restore*--configfile*)",
                "Bash(dotnet build*--source*)",
                "Bash(*PIP_FIND_LINKS*://*)",
                "Bash(*UV_EXTRA_INDEX_URL*)",
                "Bash(*UV_FIND_LINKS*://*)",
                "Bash(*NPM_CONFIG_USERCONFIG*)",
                "Bash(*npm_config_userconfig*)",
                "Bash(*NPM_CONFIG_GLOBALCONFIG*)",
                "Bash(*npm_config_globalconfig*)",
                "Bash(*PIP_CONFIG_FILE*)",
                "Bash(*UV_CONFIG_FILE*)",
            ]
        );
        for r in source {
            assert_eq!(default_rule_mode(r, Mode::Deny), Mode::Ask, "{r}");
        }
        for r in [
            "Bash(npm *--registry=*)",
            "Bash(pnpm * --registry*)",
            "Bash(pip * --extra-index-url*)",
            "Bash(uv * --index-url*)",
            "Bash(*UV_INDEX_URL*)",
            "Bash(*NUGET_*)",
            "Bash(dotnet restore*--source*)",
            "Bash(uv publish*)",
            "Bash(pnpm config set*registry*)",
        ] {
            assert!(rules.iter().any(|(x, _)| x == r), "{r}");
            assert_eq!(default_rule_mode(r, Mode::Deny), Mode::Deny, "{r}");
        }
        // 高風險的例子
        for r in [
            "Read(~/.claude/.credentials.json)",
            "Bash(curl*-d *)",
            "Bash(git config *)",
            "Bash(git remote set-url*)",
            "Bash(ssh *)",
            "Bash(printenv)",
            "Bash(env)",
            "Bash(npm * --registry*)",
            "Bash(*CORE.SPARSE*)",
            "Bash(*/bin/ssh *)",
            "Edit(//workspace/**/.npmrc)",
            "Bash(*GITHUB_TOKEN*)",
            "Bash(sh)",
            "Bash(/usr/*)",
            "WebSearch",
            "Edit(~/.claude/plugins/**)",
            "Edit(//workspace/*/gitlab/**/.git/config)",
            "Edit(//workspace/**/.git/hooks/**)",
            "Edit(//workspace/**/.vscode/**)",
            "Edit(//workspace/**/.envrc)",
            "Edit(//workspace/**/.husky/**)",
            "Edit(//workspace/**/.pre-commit-config.yaml)",
            "Edit(//workspace/**/.mcp.json)",
        ] {
            assert_eq!(risk(r), Risk::High, "{r}");
            assert_eq!(default_rule_mode(r, Mode::Deny), Mode::Deny, "{r}");
        }
        assert_eq!(risk("Edit(//workspace/**/CLAUDE.md)"), Risk::ClaudeFiles);
        assert_eq!(risk("Edit(//workspace/**/.claude/**)"), Risk::ClaudeFiles);
        assert_eq!(
            default_rule_mode("Edit(//workspace/**/CLAUDE.md)", Mode::Ask),
            Mode::Ask
        );
        // 內嵌在 ask 的其他規則維持 ask
        assert_eq!(default_rule_mode("Bash(claude mcp *)", Mode::Ask), Mode::Ask);
        // force push、丟棄變更不在可設定的規則內
        assert!(
            !rules
                .iter()
                .any(|(r, _)| r == "Bash(git push *--force*)" || r == "Bash(git reset --hard*)")
        );
    }

    #[test]
    fn settings_are_checked_and_unknown_values_fail_closed() {
        let mut c = Config::default();
        assert!(check(&c).is_ok());
        c.permissions.actions.insert("forward".into(), "notify".into());
        c.permissions.rules.insert("Bash(tmux kill-*)".into(), "ask".into());
        assert!(check(&c).is_ok());
        assert_eq!(action_mode(&c, "forward"), Mode::Notify);
        assert_eq!(rule_mode(&c, "Bash(tmux kill-*)", Mode::Deny), Mode::Ask);
        for (k, v) in [
            ("forward", "deny"),
            ("forward", "allow"),
            ("push", "ask"),
            ("Forward", "ask"),
        ] {
            let mut c = Config::default();
            c.permissions.actions.insert(k.into(), v.into());
            assert!(check(&c).is_err(), "{k} {v}");
        }
        for (k, v) in [
            ("Bash(tmux kill-*)", "allow"),
            ("Bash(git push *--force*)", "silent"),
            ("Bash(rm *)", "deny"),
            ("bash(tmux kill-*)", "ask"),
        ] {
            let mut c = Config::default();
            c.permissions.rules.insert(k.into(), v.into());
            assert!(check(&c).is_err(), "{k} {v}");
        }
        // 檢查之外 (手改檔案) 的不認得的值：規則回到內嵌的位置，動作為 ask
        let mut c = Config::default();
        c.permissions.rules.insert("Bash(tmux kill-*)".into(), "yes".into());
        c.permissions.actions.insert("forward".into(), "yes".into());
        assert_eq!(rule_mode(&c, "Bash(tmux kill-*)", Mode::Deny), Mode::Deny);
        assert_eq!(action_mode(&c, "forward"), Mode::Ask);
    }

    /// 群組只是一次設定多條規則：存在 `permissions.rules`，與預設相同的不存；不認得的值拒絕
    #[test]
    fn groups_set_every_rule_and_report_mixed_modes() {
        let base = Config::default();
        for (key, default, count) in [
            ("permissions.redefine", "notify", 3),
            ("permissions.package_source", "ask", 24),
        ] {
            assert_eq!(group_rules(key).unwrap().len(), count);
            assert_eq!(group_mode(&base, key), Some(default));
            for m in ["deny", "ask", "notify", "silent"] {
                let new = set_group(&base, key, Some(m)).unwrap().unwrap();
                check(&new).unwrap();
                assert_eq!(group_mode(&new, key), Some(m));
                assert_eq!(new.permissions.rules.len(), if m == default { 0 } else { count });
                assert_eq!(
                    loosened(&base, &new),
                    Mode::parse(m) > Mode::parse(default),
                    "{key} {m}"
                );
                // 恢復預設；deny → 預設也是放寬
                let back = set_group(&new, key, None).unwrap().unwrap();
                assert_eq!(back, base);
                assert_eq!(loosened(&new, &back), Mode::parse(m) < Mode::parse(default));
            }
            for bad in ["", "Deny", "allow", "mixed", "ask "] {
                assert!(set_group(&base, key, Some(bad)).unwrap().is_err(), "{key} {bad:?}");
            }
        }
        // 一條單獨改過：mixed，其他規則與其他群組不變；設定群組時蓋掉
        let mut one = base.clone();
        one.permissions
            .rules
            .insert("Bash(npx --registry*)".into(), "deny".into());
        one.permissions.rules.insert("Bash(curl*-d *)".into(), "ask".into());
        assert_eq!(group_mode(&one, "permissions.package_source"), Some(MIXED));
        let all = set_group(&one, "permissions.package_source", Some("ask"))
            .unwrap()
            .unwrap();
        assert_eq!(all.permissions.rules.len(), 1);
        for other in ["permissions.rules", "permissions.Redefine", "permissions", "agent.lsp"] {
            assert!(group_mode(&base, other).is_none() && set_group(&base, other, Some("ask")).is_none());
        }
    }

    /// alias、hash -p、include.path 在指令中間或以陣列寫入時也通知；一般的指令不通知
    #[test]
    fn redefinitions_are_noticed_anywhere_in_the_command() {
        let rules = ["Bash(alias *=*)", "Bash(hash -p *)", "Bash(git -c include*.path=*)"];
        let hit = |t: &str| rules.iter().position(|r| noticed(r, "Bash", t));
        for (t, n) in [
            ("alias g='git push'", 0),
            ("shopt -s expand_aliases; alias g='git push'", 0),
            ("cd a &&alias g=x", 0),
            ("eval \"alias g=x\"", 0),
            ("BASH_ALIASES[g]='git push' g --force", 0),
            ("true; hash -p /tmp/x ls", 1),
            ("hash -rp/tmp/x ls", 1),
            ("BASH_CMDS[ls]=/tmp/x", 1),
            ("git -C a -c Include.Path=/tmp/x log", 2),
            ("git -c includeIf.gitdir:/.path=/tmp/x log", 2),
        ] {
            assert_eq!(hit(t), Some(n), "{t}");
        }
        for t in [
            "ls -la",
            "alias",
            "hash -r",
            "git -c a.b=c log",
            "unalias -a",
            "cat include/a.path",
        ] {
            assert_eq!(hit(t), None, "{t}");
        }
        assert!(!noticed("Bash(alias *=*)", "Edit", "alias a=b"));
        assert!(!noticed("Bash(tmux kill-*)", "Bash", "true; tmux kill-server"));
    }

    #[test]
    fn loosening_is_detected() {
        let old = Config::default();
        let mut new = old.clone();
        assert!(!loosened(&old, &new));
        new.permissions.actions.insert("package".into(), "notify".into());
        assert!(loosened(&old, &new));
        let mut new = old.clone();
        new.permissions.rules.insert("Bash(curl*-d *)".into(), "notify".into());
        assert!(loosened(&old, &new));
        // 收緊不是放寬
        let mut new = old.clone();
        new.permissions.rules.insert("Bash(tmux kill-*)".into(), "deny".into());
        assert!(!loosened(&old, &new));
        assert!(loosened(&new, &old));
    }

    #[test]
    fn rules_match_tool_targets() {
        let yes = [
            ("Edit(//workspace/**/CLAUDE.md)", "Write", "/workspace/a/b/CLAUDE.md"),
            ("Edit(//workspace/**/CLAUDE.md)", "Edit", "/workspace/a/CLAUDE.md"),
            (
                "Edit(//workspace/**/.claude/**)",
                "MultiEdit",
                "/workspace/a/.claude/settings.json",
            ),
            ("Edit(~/.claude/CLAUDE.md)", "Edit", "/home/agent/.claude/CLAUDE.md"),
            ("Bash(uran-bg start*)", "Bash", "uran-bg start npm run dev"),
            ("Bash(tmux kill-*)", "Bash", "tmux kill-server"),
            ("WebSearch", "WebSearch", ""),
        ];
        for (r, t, s) in yes {
            assert!(matches(r, t, s), "{r} {t} {s}");
        }
        let no = [
            ("Edit(//workspace/**/CLAUDE.md)", "Bash", "/workspace/a/CLAUDE.md"),
            ("Edit(//workspace/**/CLAUDE.md)", "Edit", "/workspace/a/CLAUDE.md.bak"),
            ("Edit(//workspace/**/CLAUDE.md)", "Edit", "/tmp/workspace/a/CLAUDE.md"),
            ("Edit(~/.claude/CLAUDE.md)", "Edit", "/root/.claude/CLAUDE.md"),
            ("Bash(uran-bg start*)", "Bash", "echo uran-bg start"),
            ("Bash(tmux kill-*)", "bash", "tmux kill-server"),
            ("WebSearch", "WebFetch", ""),
        ];
        for (r, t, s) in no {
            assert!(!matches(r, t, s), "{r} {t} {s}");
        }
    }
}

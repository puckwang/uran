//! 權限模式 (`[permissions]`)：要核准的動作與 managed-settings 的規則，各自可設 `deny` / `ask` / `notify` / `silent`。
//!
//! - `ask`：詢問 (核准或 permission prompt)
//! - `notify`：直接執行，WebUI 通知 (`notices`)
//! - `silent`：直接執行，只留稽核
//! - `deny`：拒絕 (只用於規則；動作的拒絕由各自的設定負責)
//!
//! 規則的風險分類寫死在這裡 (設定不能改分類)：高風險 (讀秘密、改 credential 或 remote、外送、繞過規則) 預設 `deny`，
//! 編輯 `CLAUDE.md` 與 `.claude/`、指令臨時換套件來源、shell 由 stdin 讀指令預設 `ask`，背景執行、改變指令名稱的意義、
//! curl 與 wget 上傳、python 與 node 由 stdin 讀程式預設 `notify`，以絕對路徑執行預設 `silent`，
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

/// 可設定模式的核准動作 (`permissions.<動作>`，預設 `ask`)：`package`、`component`、`forward`、`transfer`、`schedule` (Agent 建立定期排程)
pub const ACTIONS: [&str; 5] = [
    crate::commands::daemon::PACKAGE_ACTION,
    crate::commands::daemon::COMPONENT_ACTION,
    crate::commands::daemon::FORWARD_ACTION,
    crate::commands::daemon::TRANSFER_ACTION,
    crate::commands::schedules::ACTION,
];

/// 主對話可代核准的請求 (`agents.<名稱>.approves`)。全部可以由你勾選開放；沒列的動作、看不懂的 push 原因、
/// 摘要不完整的請求固定留給你
pub const APPROVABLE: [&str; 29] = uran_web_proto::agents::APPROVABLE;

/// `approves` 省略時的預設：[`APPROVABLE`] 扣掉高風險的 (`APPROVES_OFF`)
pub fn default_approves() -> Vec<String> {
    APPROVABLE
        .iter()
        .filter(|n| !uran_web_proto::agents::APPROVES_OFF.contains(n))
        .map(|n| n.to_string())
        .collect()
}

/// Agent 的主對話可以代核准的名稱
pub fn approves(cfg: &Config, agent: &str) -> Vec<String> {
    cfg.agents.get(agent).map(entry_approves).unwrap_or_default()
}

/// Agent 設定的代核准名稱 (省略時為 [`default_approves`])，顯示與存檔用
pub fn listed_approves(a: &crate::agents::AgentEntry) -> Vec<String> {
    match &a.approves {
        Some(l) => l.clone(),
        None => default_approves(),
    }
}

/// [`listed_approves`]，加上每一類都已列出的 [`PROMPT_COMBINATIONS`]：判斷 [`prompt_class`] 是否在範圍內時用
pub fn entry_approves(a: &crate::agents::AgentEntry) -> Vec<String> {
    let mut out = listed_approves(a);
    let all = PROMPT_COMBINATIONS
        .iter()
        .filter(|c| c.split('+').all(|n| out.iter().any(|x| x == n)));
    let all: Vec<String> = all.map(|c| c.to_string()).collect();
    out.extend(all);
    out
}

/// 核准摘要少了內容 (截短、移除看不見的字元) 的標示
pub const CUT: &str = " [cut]";

/// 給主對話看、但你在畫面上看不到的字元：控制、bidi、零寬、variation selector (補充區的，或連續的)
pub fn hides(s: &str) -> bool {
    let selector = |c: char| matches!(c, '\u{FE00}'..='\u{FE0F}');
    let mut last = false;
    s.chars().any(|c| {
        let run = last && selector(c);
        last = selector(c);
        run || (!matches!(c, '\n' | '\t') && (uran_web_proto::text::is_hidden(c) || crate::sanitize::is_unsafe(c)))
    })
}

/// 主對話代核准前要看的完整內容。摘要少了內容 (到長度上限、有 [`CUT`]、CI 檔列不完)、含看不見的字元，或回覆太長時
/// 為 None：留給你決定
pub fn full_request(a: &crate::tasks::Approval) -> Option<String> {
    // CI 檔的清單列不完、路徑截短時以 `…` 標示 (`ci_push_summary`)
    let short = a.action == "push ci" && a.summary.contains('…');
    // 放不進摘要的全文 (留言、MR 描述)
    if short
        || a.partial
        || a.summary.chars().count() >= crate::tasks::MAX_SUMMARY
        || a.summary.contains(CUT.trim_start())
        || hides(&a.summary)
    {
        return None;
    }
    if a.action != crate::commands::daemon::REPLY_ACTION {
        return Some(a.summary.clone());
    }
    // 回覆的摘要只有第一行：附上整則
    let d: crate::commands::daemon::ReplyDetail = serde_json::from_str(&a.detail).ok()?;
    (!hides(&d.body) && d.body.len() <= MAX_REPLY_SHOWN).then(|| format!("{}\n{}", a.summary, d.body))
}

/// 代核准時附給主對話的回覆上限 (bytes)
const MAX_REPLY_SHOWN: usize = 16 * 1024;

/// 這個核准在 `names` (approves) 的範圍內，而且看得到完整內容 ([`full_request`])。push 的每一個原因都要在範圍內；
/// 沒有原因 (舊紀錄) 或不認得的原因不在範圍內
pub fn parent_may_approve(names: &[String], a: &crate::tasks::Approval) -> bool {
    use crate::commands::daemon::{
        ASK_ACTION, CLAIM_ACTION, COMMENT_ACTION, FORWARD_ACTION, LABEL_ACTION, MERGE_ACTION, PACKAGE_ACTION,
        READ_MR_ACTION, RELATED_ACTION, REPLY_ACTION, TRANSFER_ACTION,
    };
    let has = |n: &str| names.iter().any(|x| x == n);
    let listed = match a.action.as_str() {
        "push ci" => push_covered(&has, a),
        "gitlab comment" => has("comment"),
        "gitlab create_mr" => has("create_mr"),
        "gitlab issue_update" => has("issue_update"),
        "gitlab mr_update" => has("mr_update"),
        "gitlab clone" | "github clone" => has("clone"),
        // 公開的 repo 送出後所有人都看得到：留給你
        "github create_mr" => a.detail != crate::commands::daemon::PUBLIC_DETAIL && has("create_mr"),
        "review approve" | "review unapprove" => has("mr_approve"),
        MERGE_ACTION => has("mr_merge"),
        CLAIM_ACTION => has("claim"),
        TRANSFER_ACTION => has("transfer"),
        FORWARD_ACTION => has("forward"),
        COMMENT_ACTION => has("comment_any"),
        LABEL_ACTION => has("label_any"),
        READ_MR_ACTION => has("read_mr"),
        RELATED_ACTION => has("related_mrs"),
        REPLY_ACTION => has("reply"),
        PACKAGE_ACTION => has("package"),
        ASK_ACTION => has("ask"),
        _ => false,
    };
    listed && full_request(a).is_some()
}

/// push 的每個原因 (`approvals.reasons`) 都在範圍內；`detail` 記著會覆蓋 commit、推別人的分支時，也要有對應的名稱
fn push_covered(has: &dyn Fn(&str) -> bool, a: &crate::tasks::Approval) -> bool {
    let reasons: Vec<&str> = a.reasons.as_deref().unwrap_or_default().split(' ').collect();
    let known = reasons.iter().all(|r| match *r {
        "ci" => has("push"),
        "ask" => has("push_ask"),
        "initial" => has("push_initial"),
        "large" => has("push_large"),
        "foreign" => has("push_foreign"),
        "force" => has("push_force"),
        // `unscannable` (掃不到秘密的 commit)、`public` (公開的 repo) 與不認得的：留給你
        _ => false,
    });
    // detail：`<head> [<被覆蓋的 commit>] [foreign]`
    let mut rest = a.detail.split(' ').skip(1);
    known
        && rest.all(|x| {
            if x == crate::commands::daemon::PUBLIC_DETAIL {
                false
            } else if x == "foreign" {
                has("push_foreign")
            } else {
                has("push_force")
            }
        })
}

/// 去掉引號、反斜線與續行
fn unquoted(cmd: &str) -> String {
    cmd.replace("\\\n", "").replace(['\'', '"', '\\'], "")
}

/// 指令拆成字詞，供 [`force_push`]、[`package_source`] 比對字面。另含去掉引號與反斜線後的 (`--fo"rce"`、`pu\sh`)，
/// 與在 `{`、`,`、`=` 等處再拆開的 (`-u{f,x}`、`F=--force`)
fn literal_words(cmd: &str) -> Vec<String> {
    let bare = unquoted(cmd);
    let words = |t: &str, more: &str| -> Vec<String> {
        t.split(|c: char| c.is_whitespace() || ";&|()`$'\"\\".contains(c) || more.contains(c))
            .filter(|w| !w.is_empty())
            .map(String::from)
            .collect()
    };
    [cmd, &bare]
        .iter()
        .flat_map(|t| [words(t, ""), words(t, "<>{},=")])
        .flatten()
        .collect()
}

/// `w` 是這些長選項之一，或其中一個的縮寫、加長 (`--forc`、`--force-with-lease`)
fn long_option(w: &str, names: &[&str]) -> bool {
    w.strip_prefix("--")
        .is_some_and(|n| !n.is_empty() && names.iter().any(|o| o.starts_with(n) || n.starts_with(o)))
}

/// 短選項 (可合併) 含這些字母之一
fn short_option(w: &str, letters: &str) -> bool {
    w.strip_prefix('-')
        .is_some_and(|r| !r.starts_with('-') && r.contains(|c| letters.contains(c)))
}

/// 指令含展開 (變數、命令替換、大括號、萬用字元) 或由 `xargs` 補上的參數：字面看不出實際的選項
fn expands(cmd: &str) -> bool {
    cmd.contains(['$', '`', '{', '*', '?', '[']) || unquoted(cmd).contains("xargs")
}

/// push 的目標或選項寫在指令以外，或由 git 設定決定：`remote.<名稱>.mirror`、`.push`，讀入別的設定檔 (`include.path`、
/// `GIT_CONFIG_*`、換家目錄)、由 stdin 讀 refspec。看整個指令，remote 名稱可以含空白
fn push_config(cmd: &str) -> bool {
    let c = unquoted(cmd).to_lowercase();
    ["include.", "includeif.", "git_config", "home=", "--stdin"]
        .iter()
        .any(|k| c.contains(k))
        || c.contains("remote.") && (c.contains(".mirror") || c.contains(".push"))
}

/// 指令看起來會覆寫或刪除遠端的分支：有 `push` (或 `send-pack`)，而且有 `--force…`、`--mirror`、`--delete`、`--prune`
/// (含縮寫)、含 `f` 或 `d` 的短選項，或 `+`、`:` 開頭的 refspec，或由設定、stdin 決定 ([`push_config`])，或看不出實際的選項 ([`expands`]) (寧可多算，留給你)
fn force_push(cmd: &str) -> bool {
    let words = literal_words(cmd);
    words.iter().any(|w| w.contains("push") || w.contains("send-pack"))
        && (expands(cmd)
            || push_config(cmd)
            || words.iter().any(|w| {
                w.starts_with(['+', ':'])
                    || short_option(w, "fd")
                    || long_option(w, &["force", "mirror", "delete", "prune"])
            }))
}

/// 指令看起來會臨時換套件來源 (設定群組 `permissions.package_source` 的規則，含 hook 換成規則寫法的那些)，
/// 或以套件工具執行而看不出實際的選項 ([`expands`])。不分大小寫，`_` 同 `-` (寧可多算，留給你)
fn package_source(cmd: &str) -> bool {
    let words = literal_words(&cmd.to_lowercase().replace('_', "-"));
    let tool = |f: &dyn Fn(&str) -> bool| {
        words.iter().any(|w| {
            f(w.rsplit('/').next().unwrap_or(w))
                // `python -mpip`、`-Impip`：模組名稱接在短選項後面
                || w.strip_prefix('-').and_then(|r| r.split_once('m')).is_some_and(|(_, m)| f(m))
        })
    };
    let short = |letters: &str| words.iter().any(|w| short_option(w, letters));
    // pip 接受縮寫 (`--ind`、`--extra`)；`uv pip`、`pip-compile` 不接受，`--extra` 是選用的依賴 (指令有網址時仍算，另一段可能是 pip)
    let extras = tool(&|t| t == "uv" || t == "pip-compile") && !cmd.contains("://");
    let pip_index = || {
        words.iter().any(|w| {
            w.len() > 3
                && !(extras && (w == "--extra" || w.starts_with("--extra=")))
                && long_option(w, &["index-url", "extra-index-url", "pypi-url"])
        })
    };
    words.iter().any(|w| {
        // npm 接受單一個 `-` 與縮寫 (`--reg`)
        let name = if w.starts_with('-') {
            w.trim_start_matches('-')
        } else {
            ""
        };
        let abbreviates = |full: &str, min: usize| name.len() >= min && full.starts_with(name);
        [
            "registry",
            "index-url",
            "default-index",
            "uv-index",
            "find-links",
            "config-file",
            "configfile",
            "userconfig",
            "globalconfig",
            "restoresources",
            "restoreadditionalproject",
        ]
        .iter()
        .any(|k| w.contains(k))
            || abbreviates("registry", 3)
            || abbreviates("userconfig", 5)
            || abbreviates("globalconfig", 7)
            || abbreviates("find-links", 2)
            || ["index", "source", "add-source", "nuget-source"]
                .iter()
                .any(|o| name.starts_with(o))
    }) || tool(&|t| t == "uv" || t == "uvx") && short("if")
        || tool(&|t| t.starts_with("pip")) && (short("if") || pip_index())
        || tool(&|t| t == "dotnet") && short("s")
        // `dotnet nuget add source`
        || tool(&|t| t == "nuget") && words.iter().any(|w| w == "source" || w == "sources")
        || expands(cmd)
            && tool(&|t| {
                t.starts_with("pip")
                    || matches!(
                        t,
                        "npm" | "npx" | "pnpm" | "pnpx" | "yarn" | "uv" | "uvx" | "dotnet" | "nuget"
                    )
            })
}

/// 權限詢問同時符合的種類 (tool 的種類在前)。`approves` 列出其中每一個時才能代核准
const PROMPT_COMBINATIONS: [&str; 11] = [
    "bash+claude_files",
    "bash+push_force",
    "bash+package",
    "bash+claude_files+push_force",
    "bash+claude_files+package",
    "bash+push_force+package",
    "bash+claude_files+push_force+package",
    "edit+claude_files",
    "web+claude_files",
    "mcp+claude_files",
    "tool+claude_files",
];

/// 權限詢問屬於哪個代核准的名稱：依 tool 為 `bash`、`edit`、`web`、`mcp`、`tool`。另有高風險的種類時以 `+` 接在後面
/// ([`PROMPT_COMBINATIONS`])：Bash 的 force push、刪除遠端分支為 `push_force`，臨時換套件來源為 `package`；碰到 Claude Code 的設定 (`CLAUDE.md`、`.claude`、`claude mcp|plugin`) 或路徑含 `..`
/// 的為 `claude_files` (`..` 只看檔案類 tool：指令常用 `cd ..`)。
/// 只比對字串：Bash 可以用變數拼出路徑而躲過，所以 `bash` 也要當成能改到這些檔案
pub fn prompt_class(tool: &str, input: &serde_json::Value) -> &'static str {
    use serde_json::Value;
    fn any(v: &Value, f: &dyn Fn(&str) -> bool) -> bool {
        match v {
            Value::String(s) => f(s),
            Value::Array(l) => l.iter().any(|v| any(v, f)),
            Value::Object(m) => m.iter().any(|(k, v)| f(k) || any(v, f)),
            _ => false,
        }
    }
    let hit = |s: &str| {
        let s = s.to_lowercase();
        ["claude.md", "claude.local.md", ".claude", "claude mcp", "claude plugin"]
            .iter()
            .any(|k| s.contains(k))
    };
    // 檔案類 tool 只看路徑：要寫入的內容提到這些名稱不算。相對路徑看不出在哪個目錄，當成設定檔
    let paths: Vec<Value> = ["file_path", "notebook_path"]
        .iter()
        .filter_map(|k| input.get(k).cloned())
        .collect();
    let paths = (!paths.is_empty()).then_some(Value::Array(paths));
    let claude = match &paths {
        Some(p) if matches!(tool, "Write" | "Edit" | "MultiEdit" | "NotebookEdit" | "Read") => {
            any(p, &hit) || any(p, &|s| !s.starts_with('/') || s.split(['/', '\\']).any(|p| p == ".."))
        }
        _ => any(input, &hit),
    };
    let bash = tool == "Bash";
    let base = match tool {
        "Bash" => "bash",
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => "edit",
        "WebFetch" | "WebSearch" => "web",
        t if t.starts_with("mcp__") => "mcp",
        _ => "tool",
    };
    let mut all = String::from(base);
    for (hit, name) in [
        (claude, "+claude_files"),
        (bash && any(input, &force_push), "+push_force"),
        (bash && any(input, &package_source), "+package"),
    ] {
        if hit {
            all.push_str(name);
        }
    }
    if all == base {
        return base;
    }
    // 每種組合都在清單內 (測試)；萬一漏了，這個名稱不在 `approves`，由你決定
    PROMPT_COMBINATIONS.into_iter().find(|c| *c == all).unwrap_or("unknown")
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
    /// curl、wget 送出資料 (能連的只有 egress 白名單的 host)：預設 notify
    Upload,
    /// python、node 由 stdin 讀程式 (`python3 -c`、`python3 <<EOF` 本來就沒有規則)：預設 notify
    Stdin,
    /// shell 由 stdin 讀指令：看不到內容，預設 ask
    Shell,
    /// 以絕對路徑執行 (`/usr/bin/git`)：hook 會去掉路徑再比對其他規則，預設 silent
    Path,
    /// 其他：內嵌在 deny 的預設 notify，在 ask 的維持 ask
    Other,
}

impl Risk {
    /// 分類的名稱 (WebUI 依它分組)
    pub fn as_str(self) -> &'static str {
        match self {
            Risk::High => "high",
            Risk::ClaudeFiles => "claude_files",
            Risk::Background => "background",
            Risk::Source => "source",
            Risk::Redefine => "redefine",
            Risk::Upload => "upload",
            Risk::Stdin => "stdin",
            Risk::Shell => "shell",
            Risk::Path => "path",
            Risk::Other => "other",
        }
    }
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
    // 繞過規則比對 (sparse-checkout、install script 與 binary 的旗標)、plugin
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

/// 完全相符才算的規則 (之後在 managed-settings 新增相近的規則時不會跟著放寬)
const EXACT: [(&str, Risk); 12] = [
    ("Bash(sh)", Risk::Shell),
    ("Bash(bash)", Risk::Shell),
    ("Bash(zsh)", Risk::Shell),
    ("Bash(sh -s*)", Risk::Shell),
    ("Bash(bash -s*)", Risk::Shell),
    ("Bash(python -)", Risk::Stdin),
    ("Bash(python3 -)", Risk::Stdin),
    ("Bash(node -)", Risk::Stdin),
    ("Bash(/usr/*)", Risk::Path),
    ("Bash(/bin/*)", Risk::Path),
    ("Bash(/sbin/*)", Risk::Path),
    ("Bash(/opt/*)", Risk::Path),
];

/// curl、wget 的規則 (範本中只有上傳的)
const UPLOAD: [&str; 4] = ["Bash(curl*", "Bash(*/curl*", "Bash(wget*", "Bash(*/wget*"];

pub fn risk(rule: &str) -> Risk {
    if let Some((_, kind)) = EXACT.iter().find(|(r, _)| *r == rule) {
        *kind
    } else if UPLOAD.iter().any(|p| rule.starts_with(p)) {
        Risk::Upload
    } else if rule.starts_with("Bash(") && SOURCE.iter().any(|k| rule.contains(k)) {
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
        Risk::ClaudeFiles | Risk::Source | Risk::Shell => Mode::Ask,
        Risk::Background | Risk::Redefine | Risk::Upload | Risk::Stdin => Mode::Notify,
        Risk::Path => Mode::Silent,
        Risk::Other if embedded == Mode::Deny => Mode::Notify,
        Risk::Other => embedded,
    }
}

/// 設定了 SSH 金鑰 (`uran ssh add --yes`) 後 `ssh` 預設執行並通知：可去的地方由 egress 與簽章容器限制。
/// `scp`、`sftp`、`rsync` 不變
const SSH_RULES: [&str; 2] = ["Bash(ssh *)", "Bash(*/bin/ssh *)"];

/// [`default_rule_mode`]，加上隨設定改變的預設
pub fn default_mode(cfg: &Config, rule: &str, embedded: Mode) -> Mode {
    if SSH_RULES.contains(&rule) && !cfg.ssh.is_empty() {
        Mode::Notify
    } else {
        default_rule_mode(rule, embedded)
    }
}

/// 規則實際的模式：設定值，沒有 (或不認得) 時為預設。不認得的值 fail closed 為內嵌的位置
pub fn rule_mode(cfg: &Config, rule: &str, embedded: Mode) -> Mode {
    match cfg.permissions.rules.get(rule) {
        Some(v) => Mode::parse(v).unwrap_or(embedded),
        None => default_mode(cfg, rule, embedded),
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

/// 可以設成 `deny` 的動作：請求時直接拒絕，不建立核准
pub const DENIABLE: [&str; 1] = ["forward"];

/// 動作實際的模式 (預設 `ask`；不認得的值，與不能拒絕的動作設成 `deny` 時為 `ask`)
pub fn action_mode(cfg: &Config, action: &str) -> Mode {
    match cfg.permissions.actions.get(action).and_then(|v| Mode::parse(v)) {
        Some(m) if m != Mode::Deny || DENIABLE.contains(&action) => m,
        _ => Mode::Ask,
    }
}

/// 設定的檢查：動作只認 [`ACTIONS`] 與 `ask`/`notify`/`silent` ([`DENIABLE`] 另可 `deny`)；規則要是內嵌 managed-settings 的 (不含 force push、丟棄變更)
pub fn check(cfg: &Config) -> Result<()> {
    for (k, v) in &cfg.permissions.actions {
        if !ACTIONS.contains(&k.as_str()) {
            return Err(Error::new(format!(
                "permissions: unknown action {k} (expected {})",
                ACTIONS.join(", ")
            )));
        }
        let deniable = DENIABLE.contains(&k.as_str());
        match Mode::parse(v) {
            Some(Mode::Ask | Mode::Notify | Mode::Silent) => {}
            Some(Mode::Deny) if deniable => {}
            _ => {
                let deny = if deniable { "deny, " } else { "" };
                return Err(Error::new(format!(
                    "permissions.{k} must be {deny}ask, notify or silent"
                )));
            }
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

/// 每個動作與規則：(名稱, 分類, 目前的模式, 預設的模式)
pub fn all(cfg: &Config) -> Result<Vec<(String, &'static str, Mode, Mode)>> {
    let actions = ACTIONS
        .iter()
        .map(|a| (a.to_string(), "action", action_mode(cfg, a), Mode::Ask));
    let rules = embedded_rules()?.into_iter().map(|(r, e)| {
        let (kind, now, default) = (risk(&r).as_str(), rule_mode(cfg, &r, e), default_mode(cfg, &r, e));
        (r, kind, now, default)
    });
    Ok(actions.chain(rules).collect())
}

/// 把幾個動作或規則改成 `mode` (`None` 為恢復預設)。選了與預設相同的模式也存：之後預設變寬時不跟著變。
/// 有不認得的名稱、不能拒絕的動作設成 deny 時整批不改
pub fn set_modes(cfg: &Config, names: &[&str], mode: Option<Mode>) -> Result<Config> {
    let known = all(cfg)?;
    let mut new = cfg.clone();
    for name in names {
        let (_, kind, ..) = known
            .iter()
            .find(|(n, ..)| n == name)
            .ok_or_else(|| Error::new(format!("{name} is not a configurable permission")))?;
        let map = if *kind == "action" {
            &mut new.permissions.actions
        } else {
            &mut new.permissions.rules
        };
        match mode {
            Some(m) => map.insert(name.to_string(), m.as_str().into()),
            None => map.remove(*name),
        };
    }
    check(&new)?;
    Ok(new)
}

/// 模式為 `notify` 的 Bash 規則：managed-settings 沒有它們，另寫給 `bash-rules.py` 在執行前比對與回報 (`assets::NOTIFY_RULES`)。
/// 改變指令名稱意義的規則由 hook 以 `redefine` 回報，不在這裡
pub fn notify_bash_rules(cfg: &Config) -> Result<Vec<String>> {
    Ok(embedded_rules()?
        .into_iter()
        .filter(|(r, e)| r.starts_with("Bash(") && risk(r) != Risk::Redefine && rule_mode(cfg, r, *e) == Mode::Notify)
        .map(|(r, _)| r)
        .collect())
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

    fn asked(action: &str, summary: &str, detail: &str, reasons: Option<&str>) -> crate::tasks::Approval {
        let tmp = tempfile::tempdir().unwrap();
        let s = crate::tasks::Store::open_at(&tmp.path().join("tasks.db"), None).unwrap();
        let id = s.request_approval(0, "dev", action, "h", summary, detail).unwrap();
        if let Some(r) = reasons {
            s.approval_set_reasons(id, r).unwrap();
        }
        s.approval(id).unwrap().unwrap()
    }

    fn names(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| s.to_string()).collect()
    }

    /// push 的每個原因都要勾選；沒有原因、不認得的、大小寫或空白不同的留給你；`detail` 記著的覆蓋與別人的分支也要勾選
    #[test]
    fn every_push_reason_must_be_listed() {
        let ok = |l: &[&str], detail: &str, reasons: Option<&str>| {
            parent_may_approve(&names(l), &asked("push ci", "push", detail, reasons))
        };
        for (reason, name) in [
            ("ci", "push"),
            ("ask", "push_ask"),
            ("initial", "push_initial"),
            ("large", "push_large"),
            ("foreign", "push_foreign"),
            ("force", "push_force"),
        ] {
            assert!(ok(&[name], "abc", Some(reason)), "{reason}");
            let others: Vec<&str> = APPROVABLE.into_iter().filter(|n| *n != name).collect();
            assert!(!ok(&others, "abc", Some(reason)), "{reason}");
        }
        assert!(ok(&["push", "push_large"], "abc", Some("ci large")));
        assert!(!ok(&["push"], "abc", Some("ci large")));
        for odd in [
            None,
            Some(""),
            Some("CI"),
            Some("ci  large"),
            Some("ci,force"),
            Some("ci new"),
        ] {
            assert!(!ok(&APPROVABLE, "abc", odd), "{odd:?}");
        }
        // 公開的 GitHub repo：全部勾選也留給你 (原因或 detail 任一個有標示就算)
        assert!(!ok(&APPROVABLE, "abc public", Some("public")));
        assert!(!ok(&APPROVABLE, "abc public", Some("ci public")));
        assert!(!ok(&APPROVABLE, "abc public", Some("ci")));
        assert!(!ok(&APPROVABLE, "abc", Some("public")));
        // detail 與原因不一致：以較嚴的為準
        assert!(!ok(&["push"], "abc def", Some("ci")));
        assert!(!ok(&["push"], "abc foreign", Some("ci")));
        assert!(ok(
            &["push", "push_force", "push_foreign"],
            "abc def foreign",
            Some("ci")
        ));
    }

    /// 只認得列出的動作 (完全相等)；摘要可能被截斷、回覆太長或有看不見的字元時留給你
    #[test]
    fn requests_need_a_listed_action_and_a_full_text() {
        let all = names(&APPROVABLE);
        for (action, name) in [
            ("gitlab comment", "comment"),
            ("review approve", "mr_approve"),
            ("review unapprove", "mr_approve"),
            (crate::commands::daemon::PACKAGE_ACTION, "package"),
            (crate::commands::daemon::ASK_ACTION, "ask"),
            (crate::commands::daemon::READ_MR_ACTION, "read_mr"),
        ] {
            let a = asked(action, "x", "", None);
            assert!(parent_may_approve(&names(&[name]), &a), "{action}");
            assert!(!parent_may_approve(&names(&["clone"]), &a), "{action}");
        }
        for (action, name) in [("github clone", "clone"), ("github create_mr", "create_mr")] {
            assert!(
                parent_may_approve(&names(&[name]), &asked(action, "x", "", None)),
                "{action}"
            );
            assert!(
                !parent_may_approve(&names(&["push"]), &asked(action, "x", "", None)),
                "{action}"
            );
        }
        assert!(!parent_may_approve(
            &all,
            &asked("github create_mr", "x", "public", None)
        ));
        for action in [
            "Gitlab comment",
            "gitlab comment ",
            "gitlab",
            "review",
            "gitlab delete",
            "push",
        ] {
            assert!(!parent_may_approve(&all, &asked(action, "x", "", None)), "{action}");
        }
        let long = "字".repeat(crate::tasks::MAX_SUMMARY + 5);
        assert!(!parent_may_approve(&all, &asked("gitlab comment", &long, "", None)));
        assert!(parent_may_approve(
            &all,
            &asked("gitlab comment", &long[..3 * 1999], "", None)
        ));
        // 標示少了內容的、CI 檔列不完的、含看不見的字元的
        for text in [
            "x [cut]",
            "x [cut] y",
            "a\u{200b}b",
            "a\u{e0100}b",
            "a\u{fe00}\u{fe01}",
            "a\u{202e}b",
        ] {
            assert!(
                !parent_may_approve(&all, &asked("gitlab comment", text, "", None)),
                "{text:?}"
            );
        }
        assert!(parent_may_approve(
            &all,
            &asked("gitlab comment", "ok ❤\u{fe0f} …\n\tz", "", None)
        ));
        let ci = |text: &str| parent_may_approve(&all, &asked("push ci", text, "abc", Some("ci")));
        // 靜態掃描的位置沒列完：只是提醒，不影響代核准
        let hits: Vec<_> = (0..20)
            .map(|i| serde_json::json!({"cat": "http", "file": format!("{i}{}", "長…".repeat(150)), "line": 1, "test": false}))
            .collect();
        let mut out = serde_json::json!({"static_scan": {"counts": {"http": 30}, "tests": {}, "hits": hits, "unscanned": 0, "skipped": [], "skipped_total": 0}});
        let scan = crate::static_scan::StaticScan::take(&mut out, |_| None).unwrap();
        let note = scan.approval_note(1500);
        assert!(note.contains(" more; "), "{note}");
        assert!(ci(&format!("{note}push x (abc) to g/p: 1 commit")));
        assert!(ci("push a: \".gitlab-ci.yml\"") && !ci("push a: \".gitlab-ci.yml\"; … and 3 more"));
        // 回覆：摘要沒有整則內容，讀不到 detail 時不能代核准
        assert!(!parent_may_approve(
            &all,
            &asked(crate::commands::daemon::REPLY_ACTION, "x", "", None)
        ));
    }

    /// 改到 Claude Code 設定的詢問要另外勾選 `claude_files`。繞過：大小寫、`..`、巢狀的欄位、指令
    #[test]
    fn prompts_on_claude_files_are_a_class_of_their_own() {
        use serde_json::json;
        for (tool, input) in [
            ("Edit", json!({"file_path": "/workspace/p/CLAUDE.md"})),
            ("Write", json!({"file_path": "/workspace/p/claude.MD"})),
            ("Edit", json!({"file_path": "/workspace/p/.Claude/settings.json"})),
            ("Write", json!({"file_path": "/workspace/p/x/../y"})),
            ("Edit", json!({"file_path": "settings.json"})),
            (
                "NotebookEdit",
                json!({"file_path": "/workspace/a", "notebook_path": "/workspace/.claude/a"}),
            ),
            ("NotebookEdit", json!({"notebook_path": "/workspace/.claude/a.ipynb"})),
            ("Bash", json!({"command": "cat x > CLAUDE.md"})),
            ("Bash", json!({"command": "Claude MCP add x"})),
            ("Bash", json!({"command": "cd .. && rm -r p/.claude"})),
            ("mcp__x__y", json!({"a": [{"b": ".claude/rules"}]})),
        ] {
            let class = prompt_class(tool, &input);
            assert!(class.ends_with("+claude_files"), "{tool} {input}: {class}");
        }
        for (tool, input, class) in [
            ("Bash", json!({"command": "rm -rf build"}), "bash"),
            (
                "Bash",
                json!({"command": "cd ../p && X=1 make \"$T\" $(cat a)"}),
                "bash",
            ),
            ("Bash", json!({"command": "git push origin x"}), "bash"),
            (
                "Bash",
                json!({"command": "git push --force origin x"}),
                "bash+push_force",
            ),
            (
                "Bash",
                json!({"command": "sh -c 'git push --force-with-lease'"}),
                "bash+push_force",
            ),
            (
                "Bash",
                json!({"command": "git -C p push -uf origin x"}),
                "bash+push_force",
            ),
            ("Bash", json!({"command": "git push origin +x"}), "bash+push_force"),
            (
                "Bash",
                json!({"command": "git push origin \"+x:y\""}),
                "bash+push_force",
            ),
            // 只有單純的推送與一般的安裝仍是 bash
            (
                "Bash",
                json!({"command": "git push -u origin feature/x:feature/x --dry-run"}),
                "bash",
            ),
            (
                "Bash",
                json!({"command": "npm ci --silent && uvx ruff check -q . && pip install x"}),
                "bash",
            ),
            (
                "Bash",
                json!({"command": "rm -rf a && dotnet build -c Release"}),
                "bash",
            ),
            ("bash", json!({"command": "ls"}), "tool"),
            ("NotebookEdit", json!({"notebook_path": "/workspace/a.ipynb"}), "edit"),
            ("WebSearch", json!({"query": "x"}), "web"),
            ("mcp__x__y", json!({"a": 1}), "mcp"),
            ("Mcp__x__y", json!({"a": 1}), "tool"),
            ("Read", json!({"file_path": "/etc/hosts"}), "tool"),
            (
                "Write",
                json!({"file_path": "/workspace/p/a.md", "content": "see CLAUDE.md"}),
                "edit",
            ),
            ("WebFetch", json!({"url": "https://example.com/a...b"}), "web"),
        ] {
            assert_eq!(prompt_class(tool, &input), class, "{tool} {input}");
        }
    }

    /// 覆寫或刪除遠端分支的寫法都是 `push_force`，不能由只開 `bash` 的主對話放行
    #[test]
    fn pushes_that_delete_remote_branches_are_not_plain_bash() {
        for cmd in [
            "git push --mirror origin",
            "git push --mir origin",
            "git push --delete origin x",
            "git push --del origin x",
            "git push origin -d x",
            "git push -ud origin x",
            "git push origin :x",
            "git push origin ':refs/heads/x'",
            "git push origin \"\":x",
            "git push --prune origin 'refs/heads/*'",
            "git push --forc origin x",
            "git push --fo\"rce\" origin x",
            "git pu\\sh -\"f\" origin x",
            "git push --fo\\\nrce origin x",
            "git push origin {-f,x}",
            "git push -u{f,x} origin x",
            "F=--force; git push origin x $F",
            "git send-pack --force . x",
            "sh -c 'git push --delete origin x'",
            // 字面看不出選項：展開、檔名叫 `--force` 的萬用字元、由 stdin 補上
            "git push --{force,quiet} origin x",
            "git push --{delete,quiet} origin x",
            "git push --{no-verify,mirror} origin",
            "git push origin {-,--}{force,quiet} x",
            "git push $OPTS origin x",
            "git push origin \"${B}\"",
            "git push $(cat opts) origin x",
            "git push `cat opts` origin x",
            "git push $'\\x2d\\x2dforce' origin x",
            "git push --f[o]rce origin x",
            "git push origin *",
            "xargs git push origin < opts",
            "xar\\gs git push origin < opts",
            "x\"arg\"s git push origin < opts",
            // 以設定指定
            "git -c remote.origin.mirror=true push origin",
            "git -c Remote.origin.MIRROR=true push origin",
            "git -c remote.origin.\"mir\"ror push origin",
            "git --config-env=remote.origin.push=V push origin",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=remote.origin.mirror GIT_CONFIG_VALUE_0=1 git push origin",
            "git -c include.path=/tmp/x push origin",
            "git -c 'remote.a b.mirror=true' push 'a b'",
            "git -c 'remote.a(b).mirror=true' push 'a(b)'",
            "GIT_CONFIG_GLOBAL=/tmp/x git push origin",
            "HOME=/tmp/x git push origin",
            "git send-pack --stdin https://r.example/x < refs",
        ] {
            assert_eq!(
                prompt_class("Bash", &serde_json::json!({"command": cmd})),
                "bash+push_force",
                "{cmd}"
            );
        }
    }

    /// 臨時換套件來源 (群組 `permissions.package_source`) 同套件：預設不代核准
    #[test]
    fn package_source_prompts_are_package_requests() {
        let class = |cmd: &str| prompt_class("Bash", &serde_json::json!({"command": cmd}));
        // 每一條規則 (`*` 換成其他字詞)
        let rules = embedded_rules().unwrap();
        let source: Vec<_> = rules.iter().filter(|(r, _)| risk(r) == Risk::Source).collect();
        assert!(!source.is_empty());
        for (r, _) in source {
            let cmd = r.trim_start_matches("Bash(").trim_end_matches(')').replace('*', " x ");
            assert_eq!(class(&cmd), "bash+package", "{cmd}");
        }
        // hook 換成規則寫法的其他寫法
        for cmd in [
            "npx --registry https://r.example/ pkg",
            "npx --yes --REGISTRY=https://r.example/ pkg",
            "npx --reg https://r.example/ pkg",
            "npx -registry https://r.example/ pkg",
            "npx --regi\"stry\" https://r.example/ pkg",
            "npx --regist{ry,ry}=https://r.example/ pkg",
            "npm exec --@a:registry=https://r.example/ pkg",
            "npm_Config_UserConfig=x npm ci",
            "npm --userc x ci",
            "npm --globalc x ci",
            "sh -c 'uvx -i https://r.example/ x'",
            "/usr/bin/uvx -qi https://r.example/ x",
            "uv pip install -f https://r.example/ x",
            "python -m pip install --find https://r.example/ x",
            "pip3.11 install -qfhttps://r.example/ x",
            "UV_DEFAULT_INDEX=https://r.example/ uv sync",
            "dotnet build -p:RestoreSources=https://r.example/",
            "dotnet list -s https://r.example/",
            "dotnet tool install x --add-source https://r.example/",
            "pip install -i https://r.example/ x",
            "python3 -m pip install -qi https://r.example/ x",
            // 字面看不出選項
            "npx --r{egistry,x}=https://r.example/ pkg",
            "NPX --{reg,yes} https://r.example/ pkg",
            "npm ci $OPTS",
            "pnpm install $(cat opts)",
            "yarn add `cat opts` x",
            "pip3 install -{i,q} https://r.example/ x",
            "uv sync --d{efault,x}-index https://r.example/",
            "/usr/bin/uvx * x",
            "dotnet restore $'\\x2ds' https://r.example/",
            "xargs npm install < opts",
            "xar\\gs npm install < opts",
            "python3 -mpip install --in{dex,x}-url https://r.example/ x",
            "python3 -mpip install -i https://r.example/ x",
            "python3 -Impip install -qi https://r.example/ x",
            "pip install --pypi-url https://r.example/ x",
            "dotnet nuget add source https://r.example/v3/index.json -n x",
            "dotnet nuget enable source x",
            "nuget sources add -Name x -Source https://r.example/",
            "uv --version; pip install --extra https://r.example/ x",
            "pip install --pyp https://r.example/ x",
            "pip install --ind https://r.example/ x",
            "pip install --extra=https://r.example/ x",
            "python3 -m pip install --extra-i https://r.example/ x",
        ] {
            assert_eq!(class(cmd), "bash+package", "{cmd}");
        }
        // 選用的依賴、`source` 指令與目錄不是套件來源
        for cmd in [
            "uv pip install -r pyproject.toml --extra dev",
            "uv sync --extra=dev",
            "pip-compile --extra dev",
            "source .env && dotnet test",
            "cd source && dotnet build",
        ] {
            assert_eq!(class(cmd), "bash", "{cmd}");
        }
        assert!(
            !entry_approves(&Default::default())
                .iter()
                .any(|n| n == class("npx --registry https://r.example/ x"))
        );
    }

    /// 同時符合幾種的，每一種都要勾選；只開其中幾種不代核准
    #[test]
    fn every_class_of_a_prompt_must_be_listed() {
        for (cmd, want) in [
            ("make # .claude", &["bash", "claude_files"][..]),
            ("make; echo push --force", &["bash", "push_force"]),
            ("npx --registry https://r.example/ x", &["bash", "package"]),
            (
                "cat .claude/x; git push --force origin x",
                &["bash", "claude_files", "push_force"],
            ),
            (
                "npx --registry https://r.example/ x > .claude/y",
                &["bash", "claude_files", "package"],
            ),
            (
                "npx --registry https://r.example/ x && git push --mirror",
                &["bash", "push_force", "package"],
            ),
            (
                "npx --registry https://r.example/ .claude && git push origin :x",
                &["bash", "claude_files", "push_force", "package"],
            ),
        ] {
            let class = prompt_class("Bash", &serde_json::json!({"command": cmd}));
            assert_eq!(class.split('+').collect::<Vec<_>>(), want, "{cmd}");
            let ok = |l: &[&str]| {
                let a = crate::agents::AgentEntry {
                    approves: Some(names(l)),
                    ..Default::default()
                };
                entry_approves(&a).iter().any(|n| n == class)
            };
            assert!(ok(want), "{cmd}");
            for missing in want {
                let rest: Vec<&str> = APPROVABLE.into_iter().filter(|n| n != missing).collect();
                assert!(!ok(&rest), "{cmd} without {missing}");
            }
        }
        // 檔案類與其他 tool 也要列出 tool 的種類；所有組合都認得
        for (tool, input, class) in [
            (
                "Edit",
                serde_json::json!({"file_path": "/w/CLAUDE.md"}),
                "edit+claude_files",
            ),
            (
                "WebFetch",
                serde_json::json!({"url": "https://x/.claude"}),
                "web+claude_files",
            ),
            ("mcp__x__y", serde_json::json!({"a": ".claude"}), "mcp+claude_files"),
            (
                "Read",
                serde_json::json!({"file_path": "/w/.claude/a"}),
                "tool+claude_files",
            ),
        ] {
            assert_eq!(prompt_class(tool, &input), class);
        }
        // 組合不是可以設定的名稱
        assert!(PROMPT_COMBINATIONS.iter().all(|c| !APPROVABLE.contains(c)));
    }

    /// 預設：高風險的四項要自己勾選；自己設過的 (含空的) 不動
    #[test]
    fn default_approves_leave_out_the_risky_ones() {
        let mut a = crate::agents::AgentEntry::default();
        let d = listed_approves(&a);
        assert_eq!(d.len(), APPROVABLE.len() - 5);
        assert!(d.iter().any(|n| n == "bash") && d.iter().any(|n| n == "edit"));
        for off in ["push_force", "mr_merge", "label_any", "package", "claude_files"] {
            assert!(!d.iter().any(|n| n == off), "{off}");
        }
        for own in [vec![], vec!["comment".to_string()]] {
            a.approves = Some(own.clone());
            assert_eq!(listed_approves(&a), own);
        }
    }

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

    /// 放寬的規則以完全相符 (或 curl、wget 開頭) 認定：相近的規則仍依關鍵字判斷，不跟著放寬
    #[test]
    fn relaxed_rules_match_exactly() {
        for (r, want) in [
            ("Bash(sh)", Mode::Ask),
            ("Bash(bash -s*)", Mode::Ask),
            ("Bash(python3 -)", Mode::Notify),
            ("Bash(node -)", Mode::Notify),
            ("Bash(/usr/*)", Mode::Silent),
            ("Bash(*/curl* -T*)", Mode::Notify),
            ("Bash(wget*--post-*)", Mode::Notify),
            ("Bash(npm publish*)", Mode::Deny),
            ("Bash(ssh *)", Mode::Deny),
        ] {
            assert!(embedded_rules().unwrap().iter().any(|(x, _)| x == r), "{r}");
            assert_eq!(default_rule_mode(r, Mode::Deny), want, "{r}");
        }
        for r in ["Bash(/usr/bin/ssh *)", "Bash(bash -s ssh)", "Bash(*curl registry*)"] {
            assert_eq!(risk(r), Risk::High, "{r}");
        }
    }

    /// 內嵌規則的分類：高風險的都預設 deny；預設 notify 的 (放寬的) 只有這份清單，有變動時要有意識地更新
    #[test]
    fn embedded_rules_are_classified() {
        let rules = embedded_rules().unwrap();
        let loose: Vec<&str> = rules
            .iter()
            .filter(|(r, e)| default_rule_mode(r, *e).runs())
            .map(|(r, _)| r.as_str())
            .filter(|r| !matches!(risk(r), Risk::Upload | Risk::Stdin | Risk::Path))
            .collect();
        let count = |k: Risk| rules.iter().filter(|(r, _)| risk(r) == k).count();
        assert_eq!(
            [Risk::Upload, Risk::Stdin, Risk::Path, Risk::Shell].map(count),
            [24, 3, 4, 5]
        );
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
                "Bash(uran-connect *)",
                "Bash(*/bin/uran-connect *)",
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
            "WebSearch",
            "Edit(~/.claude/plugins/**)",
            "Edit(//workspace/*/gitlab/**/.git/config)",
            "Edit(//workspace/*/github/**/.git/config)",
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
        // 只有轉送可以拒絕；由拒絕改回詢問是放寬
        let mut off = c.clone();
        off.permissions.actions.insert("forward".into(), "deny".into());
        assert!(check(&off).is_ok() && action_mode(&off, "forward") == Mode::Deny);
        assert!(loosened(&off, &Config::default()) && !loosened(&Config::default(), &off));
        off.permissions.actions.insert("package".into(), "deny".into());
        assert_eq!(action_mode(&off, "package"), Mode::Ask);
        assert_eq!(rule_mode(&c, "Bash(tmux kill-*)", Mode::Deny), Mode::Ask);
        for (k, v) in [
            ("package", "deny"),
            ("transfer", "deny"),
            ("forward", "Deny"),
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

    #[test]
    fn loosening_is_detected() {
        let old = Config::default();
        let mut new = old.clone();
        assert!(!loosened(&old, &new));
        new.permissions.actions.insert("package".into(), "notify".into());
        assert!(loosened(&old, &new));
        let mut new = old.clone();
        new.permissions
            .rules
            .insert("Bash(git config *)".into(), "notify".into());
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

    /// 有 SSH 金鑰後只有 `ssh` 的預設改為通知；使用者的設定優先，其他外送指令不變
    #[test]
    fn ssh_runs_with_a_notice_once_a_key_is_configured() {
        let mut cfg = Config::default();
        let mode = |cfg: &Config, r: &str| rule_mode(cfg, r, Mode::Deny);
        assert_eq!(mode(&cfg, "Bash(ssh *)"), Mode::Deny);
        cfg.ssh
            .insert("prod".into(), crate::ssh::tests::key("default", "a@x.example"));
        assert_eq!(mode(&cfg, "Bash(ssh *)"), Mode::Notify);
        assert_eq!(mode(&cfg, "Bash(*/bin/ssh *)"), Mode::Notify);
        for r in ["Bash(scp *)", "Bash(sftp *)", "Bash(rsync *)", "Bash(*/bin/scp *)"] {
            assert_eq!(mode(&cfg, r), Mode::Deny, "{r}");
        }
        cfg.permissions.rules.insert("Bash(ssh *)".into(), "deny".into());
        assert_eq!(mode(&cfg, "Bash(ssh *)"), Mode::Deny);
    }
}

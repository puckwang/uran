//! core 在控制通道的 `init` 交付的設定 (含 bot token)。驗證失敗即拒絕 (fail closed)。

use serde::Deserialize;

use crate::time;

/// 白名單上限
pub const MAX_LIST: usize = 100;
pub const MIN_POLL_SECS: u64 = 60;
pub const MAX_POLL_SECS: u64 = 3600;

/// bot 管的專案與群組 (core 由 `gitlab.projects`、`gitlab.groups` 轉換)。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub project_ids: Vec<u64>,
    /// `group/project` (不分大小寫)
    pub project_paths: Vec<String>,
    /// 群組 (含子群組)
    pub groups: Vec<String>,
    /// 排除的專案 (id 或 `group/project`) 與群組 (含子群組)：優先於上面的範圍，所有能力都適用
    #[serde(default)]
    pub exclude_project_ids: Vec<u64>,
    #[serde(default)]
    pub exclude_project_paths: Vec<String>,
    #[serde(default)]
    pub exclude_groups: Vec<String>,
}

/// 各項能力的開關 (`[gitlab.allow]`)：關閉的能力由 oberon 再拒絕一次 (core 先檢查)。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Allow {
    /// 處理 MR 任務
    pub review_mr: bool,
    /// 處理 Issue 任務
    pub process_issue: bool,
    pub comment: bool,
    pub issue_update: bool,
    pub clone: bool,
    pub push: bool,
    pub create_mr: bool,
    /// approve／unapprove (仍需使用者在 core 核准)
    pub approve: bool,
    /// 設定或移除 MR 的 reviewer (只限信任名單內的人與 bot 自己)
    #[serde(default)]
    pub mr_update: bool,
    /// 重跑或觸發 MR 的 pipeline
    #[serde(default)]
    pub pipeline: bool,
    /// 合併 MR (core 依 `gitlab.approval.merge` 決定要不要使用者核准)
    #[serde(default)]
    pub merge: bool,
}

/// `[gitlab.mr]`、`[gitlab.issue]`：類型自己的設定。
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KindConfig {
    /// 建立者不是觸發者或信任的使用者也處理 (任務標為 untrusted)
    pub allow_untrusted_creators: bool,
    /// 觸發用的 label (例如 `ai-review`)：範圍內開啟中、帶有這個 label 的 MR 或 Issue 成為任務；空字串為不用
    pub label: String,
    /// 這個類型專用的觸發者：有設定時取代 `trigger_users` (空清單為這一類沒有人能觸發)
    #[serde(default)]
    pub trigger_users: Option<Vec<String>>,
    /// 這個類型專用的信任的使用者：有設定時取代 `trusted_users` (建立者、`CONTEXT.md` 用它)
    #[serde(default)]
    pub trusted_users: Option<Vec<String>>,
    /// 開啟的 To-Do 觸發 ([`TRIGGERS`])：MR 為 `reviewer`、`mention`，Issue 為 `assignee`、`mention`。
    /// 沒有這個欄位時全部開啟 (舊版 core)；label 觸發另以 `label` 開關
    #[serde(default = "all_triggers")]
    pub triggers: Vec<String>,
}

/// To-Do 觸發的名稱：`reviewer` (MR 指定 reviewer)、`assignee` (Issue 指派)、`mention` (@，含直接對 bot 說)
pub const TRIGGERS: [&str; 3] = ["reviewer", "assignee", "mention"];

fn all_triggers() -> Vec<String> {
    TRIGGERS.iter().map(|s| s.to_string()).collect()
}

impl Default for KindConfig {
    fn default() -> Self {
        Self {
            allow_untrusted_creators: false,
            label: String::new(),
            trigger_users: None,
            trusted_users: None,
            triggers: all_triggers(),
        }
    }
}

impl KindConfig {
    /// To-Do 的動作對應的觸發是否開啟
    pub fn trigger_on(&self, action: &str) -> bool {
        let name = match action {
            "review_requested" => "reviewer",
            "assigned" => "assignee",
            "mentioned" | "directly_addressed" => "mention",
            _ => return false,
        };
        self.triggers.iter().any(|t| t == name)
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Init {
    /// `https://host[:port]`：不含路徑、帳密、query
    pub url: String,
    pub token: String,
    /// 觸發者：他們的 To-Do 觸發與 label 會交給 core，@bot 的留言是對 agent 說的話 (不分大小寫比對)。
    /// 沒有這個欄位 (舊版 core) 時為空：沒有人能觸發 (fail closed)
    #[serde(default)]
    pub trigger_users: Vec<String>,
    /// 信任的使用者：寫的內容可信 (建立者、`CONTEXT.md`)，但只當參考；不能觸發
    pub trusted_users: Vec<String>,
    pub bot_username: String,
    /// 這個前綴的既有分支視為 uran 的，可直接推 (不限制新分支的名稱)
    pub branch_prefix: String,
    /// 另外視為 uran 的分支前綴 (規則同 `branch_prefix`，最多 [`MAX_BRANCH_PREFIXES`] 個)
    #[serde(default)]
    pub extra_branch_prefixes: Vec<String>,
    pub scope: Scope,
    pub allow: Allow,
    pub mr: KindConfig,
    pub issue: KindConfig,
    /// 保留的 repo Claude 設定層 (其餘以 sparse-checkout 排除)：`claude_md`、`claude_rules`、`claude_dir`、`mcp`
    pub keep_repo_claude: Vec<String>,
    pub poll_secs: u64,
    /// 輪詢 To-Do 與觸發 label (有 Agent 開了任務佇列時 core 才設 `true`；之後以 `set_poll` 切換)。
    /// 沒有這個欄位時為 `false`：不輪詢 (fail closed)
    #[serde(default)]
    pub poll: bool,
    /// 啟用時間 (RFC 3339)：之前建立的 To-Do 不處理
    pub since: String,
    /// 留言為 internal note (預設)
    pub internal_notes: bool,
    /// 以 `agent::queued`、`agent::working`、`agent::done`、`agent::needs-human` label 顯示處理狀態
    #[serde(default)]
    pub state_labels: bool,
    /// 可以 force push 的分支 pattern (`*` 萬用字元)。別人開的 MR 的分支一律不可 force push。空清單：一律不可 force push
    #[serde(default)]
    pub force_push_branches: Vec<String>,
    /// GitHub 的設定轉換來的 ([`crate::github_control`])
    #[serde(skip)]
    pub github: bool,
}

impl std::fmt::Debug for Init {
    // token 不可出現在任何輸出
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Init")
            .field("url", &self.url)
            .field("trigger_users", &self.trigger_users)
            .field("trusted_users", &self.trusted_users)
            .field("scope", &self.scope)
            .field("allow", &self.allow)
            .field("mr", &self.mr)
            .field("issue", &self.issue)
            .field("poll_secs", &self.poll_secs)
            .finish_non_exhaustive()
    }
}

/// GitLab username：英數與 `._-`，1..=255 字元。
pub fn valid_username(s: &str) -> bool {
    (1..=255).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// GitHub 的帳號也可以是 App (`<名稱>[bot]`)；其他同 [`valid_username`]
pub fn valid_login(s: &str) -> bool {
    valid_username(s.strip_suffix("[bot]").unwrap_or(s))
}

/// 名單：最多 [`MAX_LIST`] 個 GitLab username (可以是空的)
fn valid_names(list: &[String]) -> bool {
    list.len() <= MAX_LIST && list.iter().all(|a| valid_username(a))
}

/// GitLab 的 namespace 路徑 (`group/sub/project`)：每段為英數與 `._-`，不可為 `.`、`..`，1..=255 字元。
/// `min_segments`：專案至少 2 段，群組至少 1 段。
pub fn valid_path(s: &str, min_segments: usize) -> bool {
    let parts: Vec<&str> = s.split('/').collect();
    (1..=255).contains(&s.len())
        && parts.len() >= min_segments
        && parts.iter().all(|p| {
            // `.github` 可以；只有 `.` 的 (`.`、`..`) 與 `.git` (GitLab 也不接受 `.git` 結尾的名稱) 不行
            p.bytes().any(|b| b != b'.')
                && !p.starts_with('-')
                && !(p.starts_with('.') && p.to_ascii_lowercase().ends_with(".git"))
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
}

/// 專案路徑對應的本機資料夾 (與 core 相同的規則)：`.` 開頭的區段前面加 `-` (`g/.claude` → `g/-.claude`)，
/// workspace 內不會因此出現 `.git`、`.claude` 等有特殊意義的名稱。GitLab 的名稱不以 `-` 開頭，不會與其他專案撞名
pub fn local_project_path(path: &str) -> String {
    path.split('/')
        .map(|p| {
            if p.starts_with('.') {
                format!("-{p}")
            } else {
                p.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// `extra_branch_prefixes` 的上限 (與 core 相同)
pub const MAX_BRANCH_PREFIXES: usize = 10;

/// 分支前綴：`[a-z0-9._-]` 加上 `/`，以 `/` 或 `-` 結尾，1..=64 字元 (例：`uran/`)。
pub fn valid_branch_prefix(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.ends_with(['/', '-'])
        && crate::git::valid_branch(&format!("{s}x"))
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-' | b'/'))
}

/// 分支 pattern：把 `*` 換成字母後是合法的分支名稱，1..=255 bytes
pub fn valid_branch_pattern(s: &str) -> bool {
    (1..=255).contains(&s.len()) && crate::git::valid_branch(&s.replace('*', "x"))
}

/// `https://host[:port]` 的 host 部分 (已驗證時)；其他格式為 `None`。
pub fn https_host(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    if rest.is_empty() || rest.len() > 255 {
        return None;
    }
    let (host, port) = match rest.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (rest, None),
    };
    let host_ok = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
        && !host.starts_with(['.', '-'])
        && !host.ends_with(['.', '-'])
        && !host.contains("..");
    let port_ok = port.is_none_or(|p| {
        (1..=5).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok_and(|n| n > 0)
    });
    (host_ok && port_ok).then_some(host)
}

/// 排除用的 label：帶有它的 MR 或 Issue 不處理
pub const SKIP_LABEL: &str = "skip-ai";
/// 狀態 label 的前綴
pub const STATE_PREFIX: &str = "agent::";

/// 觸發 label：一般的 label，不可是狀態 label 或排除 label。
pub fn valid_trigger_label(l: &str) -> bool {
    crate::control::valid_label(l)
        && !l.to_ascii_lowercase().starts_with(STATE_PREFIX)
        && !l.eq_ignore_ascii_case(SKIP_LABEL)
}

impl Scope {
    fn validate(&self) -> Result<(), String> {
        let bad = |why: &str| Err(format!("scope: {why}"));
        if self.project_ids.len() + self.project_paths.len() > MAX_LIST || self.groups.len() > MAX_LIST {
            return bad("at most 100 projects and 100 groups");
        }
        if self.project_ids.contains(&0) || !self.project_paths.iter().all(|p| valid_path(p, 2)) {
            return bad("projects must be positive ids or group/project paths");
        }
        if !self.groups.iter().all(|g| valid_path(g, 1)) {
            return bad("groups must be group paths");
        }
        if self.project_ids.is_empty() && self.project_paths.is_empty() && self.groups.is_empty() {
            return bad("no projects or groups are set");
        }
        if self.exclude_project_ids.len() + self.exclude_project_paths.len() > MAX_LIST
            || self.exclude_groups.len() > MAX_LIST
            || self.exclude_project_ids.contains(&0)
            || !self.exclude_project_paths.iter().all(|p| valid_path(p, 2))
            || !self.exclude_groups.iter().all(|g| valid_path(g, 1))
        {
            return bad("exclusions must be at most 100 project ids or paths and 100 group paths");
        }
        Ok(())
    }

    /// 排除的專案：id 相同、路徑相同，或路徑在排除的群組底下 (不分大小寫)
    pub fn excluded(&self, id: u64, path: &str) -> bool {
        self.exclude_project_ids.contains(&id)
            || self.exclude_project_paths.iter().any(|p| p.eq_ignore_ascii_case(path))
            || self.exclude_groups.iter().any(|g| under(path, g))
    }

    /// 專案在範圍內：id 相同、路徑相同，或路徑在設定的群組底下 (不分大小寫)。
    pub fn contains(&self, id: u64, path: &str) -> bool {
        if !valid_path(path, 2) {
            return false;
        }
        if self.excluded(id, path) {
            return false;
        }
        self.project_ids.contains(&id)
            || self.project_paths.iter().any(|p| p.eq_ignore_ascii_case(path))
            || self.groups.iter().any(|g| under(path, g))
    }

    /// 群組 `g` (含子群組) 整個被排除
    pub fn excluded_group(&self, g: &str) -> bool {
        self.exclude_groups
            .iter()
            .any(|x| x.eq_ignore_ascii_case(g) || under(g, x))
    }

    /// 群組 `g` (含子群組) 與範圍有交集：在設定的群組內，或包含設定的群組或專案路徑。
    /// 以 id 設定的專案這裡不知道路徑，由 [`crate::listing`] 另外查
    pub fn overlaps_group(&self, g: &str) -> bool {
        self.project_paths.iter().any(|p| under(p, g))
            || self
                .groups
                .iter()
                .any(|s| s.eq_ignore_ascii_case(g) || under(g, s) || under(s, g))
    }
}

/// `path` 在群組 `g` (含子群組) 底下 (不分大小寫)
pub fn under(path: &str, g: &str) -> bool {
    path.len() > g.len()
        && path.is_char_boundary(g.len())
        && path[..g.len()].eq_ignore_ascii_case(g)
        && path.as_bytes()[g.len()] == b'/'
}

impl KindConfig {
    fn validate(&self, name: &str) -> Result<(), String> {
        if !self.label.is_empty() && !valid_trigger_label(&self.label) {
            return Err(format!(
                "{name}: label must be 1..=255 characters without ',' or control characters, and not agent::* or skip-ai"
            ));
        }
        if self.triggers.len() > TRIGGERS.len() || !self.triggers.iter().all(|t| TRIGGERS.contains(&t.as_str())) {
            return Err(format!("{name}: triggers must be a subset of {}", TRIGGERS.join(", ")));
        }
        for (field, list) in [
            ("trigger_users", &self.trigger_users),
            ("trusted_users", &self.trusted_users),
        ] {
            if list.as_ref().is_some_and(|l| !valid_names(l)) {
                return Err(format!("{name}: {field} must be at most {MAX_LIST} GitLab usernames"));
            }
        }
        Ok(())
    }
}

impl Init {
    pub fn validate(&self) -> Result<(), String> {
        self.validate_with(false)
    }

    /// `allow_http` 只給測試 (假 GitLab 為 http)。
    #[doc(hidden)]
    pub fn validate_with(&self, allow_http: bool) -> Result<(), String> {
        let url = match self.url.strip_prefix("http://") {
            Some(rest) if allow_http => format!("https://{rest}"),
            _ => self.url.clone(),
        };
        if https_host(&url).is_none() {
            return Err("url must be https://host[:port] (no path, credentials or query)".into());
        }
        let t = &self.token;
        if t.is_empty() || t.len() > 4095 || t.bytes().any(|b| !b.is_ascii_graphic()) {
            return Err("invalid token".into());
        }
        if !valid_names(&self.trigger_users) {
            return Err(format!("trigger_users must be at most {MAX_LIST} GitLab usernames"));
        }
        if !valid_names(&self.trusted_users) {
            return Err(format!("trusted_users must be at most {MAX_LIST} GitLab usernames"));
        }
        if !valid_login(&self.bot_username) {
            return Err("invalid bot_username".into());
        }
        if !valid_branch_prefix(&self.branch_prefix) {
            return Err("invalid branch_prefix".into());
        }
        if self.extra_branch_prefixes.len() > MAX_BRANCH_PREFIXES
            || !self.extra_branch_prefixes.iter().all(|p| valid_branch_prefix(p))
        {
            return Err(format!(
                "extra_branch_prefixes must be at most {MAX_BRANCH_PREFIXES} branch prefixes"
            ));
        }
        if self.force_push_branches.len() > MAX_LIST
            || !self.force_push_branches.iter().all(|p| valid_branch_pattern(p))
        {
            return Err(format!(
                "force_push_branches must be at most {MAX_LIST} branch patterns"
            ));
        }
        self.scope.validate()?;
        self.mr.validate("mr")?;
        self.issue.validate("issue")?;
        if !self
            .keep_repo_claude
            .iter()
            .all(|l| crate::checkout::LAYERS.contains(&l.as_str()))
            || (1..self.keep_repo_claude.len()).any(|i| self.keep_repo_claude[..i].contains(&self.keep_repo_claude[i]))
        {
            return Err("keep_repo_claude must be claude_md, claude_rules, claude_dir or mcp".into());
        }
        if self.allow.create_mr && !self.allow.push {
            return Err("allow.create_mr needs allow.push".into());
        }
        if !(MIN_POLL_SECS..=MAX_POLL_SECS).contains(&self.poll_secs) {
            return Err(format!("poll_secs must be {MIN_POLL_SECS}..={MAX_POLL_SECS}"));
        }
        if time::parse_rfc3339(&self.since).is_none() {
            return Err("since must be RFC 3339".into());
        }
        Ok(())
    }

    pub fn since_ms(&self) -> i64 {
        time::parse_rfc3339(&self.since).unwrap_or(i64::MAX)
    }

    /// 這個類型實際使用的觸發者 (類型自己的有設定時取代全域的)。
    pub fn trigger_list(&self, kind: crate::gitlab::Kind) -> &[String] {
        self.kind(kind).trigger_users.as_deref().unwrap_or(&self.trigger_users)
    }

    /// 這個類型實際使用的信任的使用者 (不含觸發者)。
    pub fn trusted_list(&self, kind: crate::gitlab::Kind) -> &[String] {
        self.kind(kind).trusted_users.as_deref().unwrap_or(&self.trusted_users)
    }

    /// 可以觸發這個類型的任務、@bot 的留言是指示 (只差 ASCII 大小寫視為同一人)。
    /// bot 自己也一樣：在名單內才算 (例如讓 agent 開的 MR 由另一個 agent 審查)。
    pub fn can_trigger(&self, kind: crate::gitlab::Kind, username: &str) -> bool {
        self.trigger_list(kind).iter().any(|a| a.eq_ignore_ascii_case(username))
    }

    /// 寫的內容可信 (觸發者或信任的使用者；不分大小寫)。
    pub fn trusted(&self, kind: crate::gitlab::Kind, username: &str) -> bool {
        self.can_trigger(kind, username) || self.trusted_list(kind).iter().any(|a| a.eq_ignore_ascii_case(username))
    }

    pub fn kind(&self, kind: crate::gitlab::Kind) -> &KindConfig {
        match kind {
            crate::gitlab::Kind::Mr => &self.mr,
            crate::gitlab::Kind::Issue => &self.issue,
        }
    }

    /// 這個類型的任務是否處理 (`allow.review_mr`、`allow.process_issue`)。
    pub fn handles(&self, kind: crate::gitlab::Kind) -> bool {
        match kind {
            crate::gitlab::Kind::Mr => self.allow.review_mr,
            crate::gitlab::Kind::Issue => self.allow.process_issue,
        }
    }

    /// 能力關閉時的錯誤 (oberon 再檢查一次；core 先拒絕)。
    pub fn require(&self, on: bool, name: &str) -> Result<(), String> {
        if on {
            Ok(())
        } else {
            let section = if self.github { "github" } else { "gitlab" };
            Err(format!("{section}.allow.{name} is off"))
        }
    }

    /// clone 用的 repo 網址必須在設定的 GitLab 之下 (token 不會送到其他 host)。
    pub fn repo_url_allowed(&self, repo: &str) -> bool {
        let prefix = format!("{}/", self.url.trim_end_matches('/'));
        repo.len() > prefix.len()
            && repo.is_char_boundary(prefix.len())
            && repo[..prefix.len()].eq_ignore_ascii_case(&prefix)
            && !repo[prefix.len()..].contains(['@', '?', '#', '\\', ' '])
            && !repo.contains("/../")
            && repo.ends_with(".git")
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::gitlab::Kind;

    pub fn sample() -> Init {
        Init {
            url: "https://gitlab.example.com".into(),
            token: "glpat-secret-token-value".into(),
            trigger_users: vec!["alice".into()],
            trusted_users: Vec::new(),
            bot_username: "uran-bot".into(),
            branch_prefix: "uran/".into(),
            extra_branch_prefixes: Vec::new(),
            scope: Scope {
                project_ids: vec![7],
                groups: vec!["team".into()],
                ..Default::default()
            },
            allow: Allow {
                review_mr: true,
                process_issue: true,
                comment: true,
                issue_update: true,
                clone: true,
                push: true,
                create_mr: true,
                approve: false,
                mr_update: false,
                pipeline: false,
                merge: false,
            },
            mr: KindConfig::default(),
            issue: KindConfig::default(),
            keep_repo_claude: vec!["claude_md".into()],
            poll_secs: 60,
            poll: true,
            since: "2026-11-01T00:00:00Z".into(),
            internal_notes: true,
            state_labels: false,
            force_push_branches: vec!["uran/*".into()],
            github: false,
        }
    }

    #[test]
    fn force_push_patterns_are_branch_names() {
        let mut c = sample();
        for ok in [
            vec![],
            vec!["uran/*".to_string()],
            vec!["*".to_string(), "uran/fix-1".to_string()],
        ] {
            c.force_push_branches = ok.clone();
            assert!(c.validate().is_ok(), "{ok:?}");
        }
        for bad in [
            "",
            "uran/..",
            "uran/x.lock",
            "-x",
            "a b",
            "a~1",
            "uran/\u{0}",
            &"a".repeat(256),
        ] {
            c.force_push_branches = vec![bad.to_string()];
            assert!(c.validate().is_err(), "{bad:?}");
        }
        c.force_push_branches = vec!["x".to_string(); 101];
        assert!(c.validate().is_err());
    }

    /// 觸發 label：一般的 label 可以；狀態 label、排除 label、含 `,` 或控制字元、過長的拒絕
    #[test]
    fn trigger_labels_are_validated() {
        for ok in ["ai-review", "AI Review", "需要審查", &"a".repeat(255)] {
            let mut c = sample();
            c.mr.label = ok.into();
            assert!(c.validate().is_ok(), "{ok}");
        }
        for bad in [
            "agent::queued",
            "Agent::done",
            "skip-ai",
            "SKIP-AI",
            "a,b",
            "a\nb",
            "a\u{1b}[2J",
            "a\u{202e}b",
            &"a".repeat(256),
        ] {
            let mut c = sample();
            c.issue.label = bad.into();
            assert!(c.validate().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn list_and_interval_bounds() {
        let names = |n: usize| (0..n).map(|i| format!("u{i}")).collect::<Vec<_>>();
        // 觸發者、信任的使用者：各 0..=100 (空的觸發者為沒有人能觸發)
        for (n, ok) in [(0, true), (1, true), (100, true), (101, false)] {
            let mut c = sample();
            c.trigger_users = names(n);
            assert_eq!(c.validate().is_ok(), ok, "trigger_users {n}");
            let mut c = sample();
            c.trusted_users = names(n);
            assert_eq!(c.validate().is_ok(), ok, "trusted_users {n}");
            let mut c = sample();
            c.mr.trusted_users = Some(names(n));
            assert_eq!(c.validate().is_ok(), ok, "mr.trusted_users {n}");
        }
        // 專案 id 與路徑合計 0..=100；群組 0..=100
        for (ids, paths, ok) in [(100, 0, true), (50, 50, true), (101, 0, false), (50, 51, false)] {
            let mut c = sample();
            c.scope.project_ids = (1..=ids as u64).collect();
            c.scope.project_paths = (0..paths).map(|i| format!("g/p{i}")).collect();
            assert_eq!(c.validate().is_ok(), ok, "{ids} ids + {paths} paths");
        }
        for (n, ok) in [(100, true), (101, false)] {
            let mut c = sample();
            c.scope.groups = names(n);
            assert_eq!(c.validate().is_ok(), ok, "groups {n}");
        }
        for (secs, ok) in [(0, false), (59, false), (60, true), (3600, true), (3601, false)] {
            let mut c = sample();
            c.poll_secs = secs;
            assert_eq!(c.validate().is_ok(), ok, "poll {secs}");
        }
        assert_eq!((MAX_LIST, MIN_POLL_SECS, MAX_POLL_SECS), (100, 60, 3600));
        // token：1..=4095 個可見 ASCII
        let mut c = sample();
        c.token = "a".repeat(4095);
        assert!(c.validate().is_ok());
        c.token = "a".repeat(4096);
        assert!(c.validate().is_err());
        c.token = String::new();
        assert!(c.validate().is_err());
        c.token = "a b".into();
        assert!(c.validate().is_err());
    }

    #[test]
    fn urls() {
        assert_eq!(https_host("https://gitlab.example.com"), Some("gitlab.example.com"));
        assert_eq!(https_host("https://gl.example:8443"), Some("gl.example"));
        for bad in [
            "http://gitlab.example.com",
            "https://",
            "https://user:pw@gitlab.example.com",
            "https://gitlab.example.com/path",
            "https://gitlab.example.com?x=1",
            "https://GitLab.example.com",
            "https://gitlab.example.com:0",
            "https://gitlab.example.com:99999",
            "https://-a.com",
            "https://a..com",
            "HTTPS://gitlab.example.com",
            "https://gitlab.example.com#x",
        ] {
            assert_eq!(https_host(bad), None, "{bad}");
        }
    }

    #[test]
    fn validation_fails_closed() {
        assert!(sample().validate().is_ok());
        let mut c = sample();
        c.url = "http://gitlab.example.com".into();
        assert!(c.validate().is_err());
        let mut c = sample();
        c.token = "has space".into();
        assert!(c.validate().is_err());
        let mut c = sample();
        c.scope = Scope::default();
        assert!(c.validate().is_err(), "no scope");
        // 保留的層：只能是四層之一，不可重複
        for bad in [
            vec!["claude"],
            vec!["CLAUDE_MD"],
            vec!["claude_md", "claude_md", "mcp", "claude_dir"],
            vec!["claude_rules", "claude_rules"],
            vec!["claude_rules/"],
        ] {
            let mut c = sample();
            c.keep_repo_claude = bad.iter().map(|s| s.to_string()).collect();
            assert!(c.validate().is_err(), "{bad:?}");
        }
        // create_mr 需要 push
        let mut c = sample();
        c.allow.push = false;
        assert!(c.validate().is_err(), "create_mr without push");
        c.allow.create_mr = false;
        assert!(c.validate().is_ok());
        assert!(
            c.require(c.allow.push, "push")
                .unwrap_err()
                .contains("gitlab.allow.push is off")
        );
        let mut c = sample();
        c.trigger_users = vec!["a b".into()];
        assert!(c.validate().is_err());
        let mut c = sample();
        c.scope.project_paths = vec!["../x".into()];
        assert!(c.validate().is_err());
        for bad in ["", "main", "uran", "-x/", "a..b/", "Uran/", "a b/"] {
            let mut c = sample();
            c.branch_prefix = bad.into();
            assert!(c.validate().is_err(), "{bad:?}");
        }
        for bad in [
            vec!["main"],
            vec!["Fix/"],
            vec!["../"],
            vec!["a b/"],
            vec!["x/"; MAX_BRANCH_PREFIXES + 1],
        ] {
            let mut c = sample();
            c.extra_branch_prefixes = bad.iter().map(|s| s.to_string()).collect();
            assert!(c.validate().is_err(), "{bad:?}");
        }
        let mut c = sample();
        c.extra_branch_prefixes = vec!["fix/".into()];
        assert!(c.validate().is_ok());
        let mut c = sample();
        c.poll_secs = 5;
        assert!(c.validate().is_err());
        let mut c = sample();
        c.since = "yesterday".into();
        assert!(c.validate().is_err());
        // token 不出現在 Debug 輸出
        assert!(!format!("{:?}", sample()).contains("glpat"));
        // 未知欄位
        let v = serde_json::json!({"url":"x","token":"t","trusted_users":[],"bot_username":"b","branch_prefix":"uran/",
            "scope":{"project_ids":[],"project_paths":[],"groups":[]},
            "allow":{"review_mr":true,"process_issue":true,"comment":true,"issue_update":true,"clone":true,"push":true,"create_mr":true,"approve":false},
            "mr":{"allow_untrusted_creators":false,"label":""},"issue":{"allow_untrusted_creators":false,"label":""},
            "keep_repo_claude":["claude_md"],
            "poll_secs":60,"since":"s","internal_notes":true});
        assert!(serde_json::from_value::<Init>(v.clone()).is_ok());
        // poll：省略為不輪詢；型別不符拒絕
        assert!(!serde_json::from_value::<Init>(v.clone()).unwrap().poll);
        let mut on = v.clone();
        on["poll"] = serde_json::json!(true);
        assert!(serde_json::from_value::<Init>(on).unwrap().poll);
        for bad in [serde_json::json!("true"), serde_json::json!(1), serde_json::Value::Null] {
            let mut b = v.clone();
            b["poll"] = bad.clone();
            assert!(serde_json::from_value::<Init>(b).is_err(), "{bad}");
        }
        // 未知欄位 (頂層、allow、類型設定)：拒絕
        for ptr in ["", "/allow", "/mr"] {
            let mut bad = v.clone();
            bad.pointer_mut(ptr).unwrap()["unknown"] = serde_json::json!(1);
            assert!(serde_json::from_value::<Init>(bad).is_err(), "{ptr}");
        }
        // 開關缺一個：拒絕 (不預設為開)
        let mut v2 = v.clone();
        v2["allow"].as_object_mut().unwrap().remove("push");
        assert!(serde_json::from_value::<Init>(v2).is_err(), "missing switch");
    }

    #[test]
    fn scope_matching() {
        let c = sample();
        assert!(c.scope.contains(7, "x/y"));
        assert!(c.scope.contains(99, "team/app"));
        assert!(c.scope.contains(99, "Team/sub/app"));
        for (id, path) in [
            (99, "teamx/app"),
            (99, "team"),
            (99, "other/team/app"),
            (7, "../x"),
            (99, "team/../x"),
        ] {
            assert!(!c.scope.contains(id, path), "{id} {path}");
        }
        // 排除優先於範圍 (id、路徑、群組；不分大小寫)
        let mut c = sample();
        c.scope.exclude_project_ids = vec![7];
        c.scope.exclude_project_paths = vec!["team/secret".into()];
        c.scope.exclude_groups = vec!["team/private".into()];
        assert!(!c.scope.contains(7, "x/y"), "excluded id");
        assert!(!c.scope.contains(99, "Team/Secret"), "excluded path");
        assert!(!c.scope.contains(99, "team/private/app"), "excluded group");
        assert!(!c.scope.contains(99, "TEAM/Private/sub/app"), "excluded subgroup");
        assert!(c.scope.contains(99, "team/private-not/app"), "group prefix only at /");
        assert!(c.scope.contains(98, "team/app"));
        assert!(c.validate().is_ok());
        for (ids, paths, groups) in [
            (vec![0], vec![], vec![]),
            (vec![], vec!["team".to_string()], vec![]),
            (vec![], vec![], vec!["../x".to_string()]),
            (vec![1; 101], vec![], vec![]),
        ] {
            let mut c = sample();
            (
                c.scope.exclude_project_ids,
                c.scope.exclude_project_paths,
                c.scope.exclude_groups,
            ) = (ids, paths, groups);
            assert!(c.validate().is_err());
        }
        for ok in [
            "a/b-c/d.e",
            "a/.b",
            ".g/.github",
            "g/.claude",
            "g/.gitlab",
            "g/..x",
            "g/x.git",
        ] {
            assert!(valid_path(ok, 2), "{ok}");
        }
        for bad in [
            "a",
            "a//b",
            "/a/b",
            "a/b/",
            "a/../b",
            "../a/b",
            "a/..",
            "a/.",
            "./a",
            "a/...",
            "a/b c",
            "a/-b",
            "a/.git",
            "a/.GIT",
            ".Git/a",
            "a/.x.git",
            "a/.b\0",
            "a/%2e%2e",
            "a/.\u{ff47}it",
            "a\\.b/c",
        ] {
            assert!(!valid_path(bad, 2), "{bad}");
        }
        // 本機的資料夾：`.` 開頭的區段加 `-`，不會是 `.git`、`.claude` 等；不同的專案不撞名
        assert_eq!(local_project_path("g/sub/app.x"), "g/sub/app.x");
        assert_eq!(local_project_path(".g/.Claude/..x"), "-.g/-.Claude/-..x");
    }

    #[test]
    fn repo_urls_stay_on_the_configured_host() {
        let mut c = sample();
        assert!(c.repo_url_allowed("https://gitlab.example.com/group/proj.git"));
        assert!(c.repo_url_allowed("https://GITLAB.example.com/group/proj.git"));
        for bad in [
            "https://evil.example.com/group/proj.git",
            "https://gitlab.example.com.evil.com/group/proj.git",
            "https://gitlab.example.com@evil.com/x.git",
            "http://gitlab.example.com/group/proj.git",
            "https://gitlab.example.com/",
            "https://gitlab.example.com/../x.git",
            "https://gitlab.example.com/a/proj",
            "https://gitlab.example.com/a?b=1.git",
        ] {
            assert!(!c.repo_url_allowed(bad), "{bad}");
        }
        assert!(c.can_trigger(Kind::Mr, "Alice") && c.trusted(Kind::Mr, "Alice"));
        assert!(!c.can_trigger(Kind::Mr, "mallory") && !c.trusted(Kind::Mr, "mallory"));
        // 類型自己的名單取代全域的 (另一類照用全域)；空名單表示這一類沒有人能觸發
        c.issue.trigger_users = Some(vec!["Mallory".into()]);
        assert!(c.can_trigger(Kind::Issue, "mallory") && !c.can_trigger(Kind::Issue, "alice"));
        assert!(c.can_trigger(Kind::Mr, "alice") && !c.can_trigger(Kind::Mr, "mallory"));
        c.mr.trigger_users = Some(vec![]);
        assert!(!c.can_trigger(Kind::Mr, "alice") && !c.trusted(Kind::Mr, "alice"));
        // bot 自己也只看名單
        assert!(!c.can_trigger(Kind::Issue, &c.bot_username.clone()));
        c.issue.trigger_users = Some(vec![c.bot_username.to_uppercase()]);
        assert!(c.can_trigger(Kind::Issue, &c.bot_username.clone()));
        // 名單的格式與上限
        c.issue.trigger_users = Some(vec!["a b".into()]);
        assert!(c.validate().is_err());
        c.issue.trigger_users = Some((0..=MAX_LIST).map(|i| format!("u{i}")).collect());
        assert!(c.validate().is_err());
        c.issue.trigger_users = Some((0..MAX_LIST).map(|i| format!("u{i}")).collect());
        c.mr.trigger_users = None;
        assert!(c.validate().is_ok());
    }

    /// 信任的使用者只讓內容可信，不能觸發；只差 ASCII 大小寫視為同一人，外觀相近的字元不是
    #[test]
    fn trusted_users_cannot_trigger() {
        let mut c = sample();
        c.trusted_users = vec!["carol".into()];
        c.mr.trusted_users = Some(vec!["dave".into()]);
        assert!(c.trusted(Kind::Issue, "CAROL") && !c.can_trigger(Kind::Issue, "carol"));
        assert!(c.trusted(Kind::Mr, "dave") && !c.can_trigger(Kind::Mr, "dave"));
        assert!(!c.trusted(Kind::Mr, "carol"), "the MR list replaces the global one");
        assert!(c.trusted(Kind::Mr, "alice"), "a trigger is trusted too");
        for other in ["\u{0430}lice", "alice ", "a1ice", "alice\u{200b}", ""] {
            assert!(
                !c.can_trigger(Kind::Mr, other) && !c.trusted(Kind::Mr, other),
                "{other:?}"
            );
        }
        // 舊版 core 沒送 trigger_users：沒有人能觸發 (fail closed)
        let v = serde_json::json!({"url":"https://gitlab.example.com","token":"t","trusted_users":["alice"],
            "bot_username":"b","branch_prefix":"uran/",
            "scope":{"project_ids":[1],"project_paths":[],"groups":[]},
            "allow":{"review_mr":true,"process_issue":true,"comment":true,"issue_update":true,"clone":true,"push":true,"create_mr":true,"approve":false},
            "mr":{"allow_untrusted_creators":false,"label":""},"issue":{"allow_untrusted_creators":false,"label":""},
            "keep_repo_claude":[],"poll_secs":60,"since":"2026-01-01T00:00:00Z","internal_notes":true});
        let old: Init = serde_json::from_value(v).unwrap();
        assert!(old.trigger_users.is_empty() && !old.can_trigger(Kind::Mr, "alice") && old.trusted(Kind::Mr, "alice"));
    }
}

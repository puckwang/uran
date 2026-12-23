//! 以 Claude 訂閱 (OAuth) 執行他人請求的條款風險：可觸發 GitLab 任務的人數與認證方式。
//!
//! 判斷只在這裡；CLI、WebUI 的警告與 oberon、claim、Auto 的阻擋共用同一個結果 ([`Terms`])。
//!
//! | 認證 | 可觸發的人 | 結果 |
//! |---|---|---|
//! | OAuth | 0、1 | 照常；觸發者每次 claim 前重查 |
//! | OAuth | 2 以上 | 不收新的 GitLab 任務、不併入、不 claim (執行中的不中斷) |
//! | API key | 2 以上 | GitLab 任務只在容器載入 `ANTHROPIC_API_KEY` 的 Environment 執行 |

use crate::config::GitlabConfig;
use crate::error::{Error, Result};
use crate::home::Home;
use crate::tasks::Task;

/// 設定了就以 API key 執行的 Secret
pub const API_KEY_SECRET: &str = "anthropic-api-key";
/// 警告連到的條款說明 (WebUI 只顯示連結，不自行連線)
pub const LEGAL_URL: &str = "https://code.claude.com/docs/en/legal-and-compliance";

/// Claude 的認證方式
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Auth {
    /// `anthropic-api-key` 已設定 (非空白)
    ApiKey,
    /// 其他：`claude-oauth-token`、容器內 `/login`，或不知道
    Oauth,
}

impl Auth {
    pub fn as_str(self) -> &'static str {
        match self {
            Auth::ApiKey => "api_key",
            Auth::Oauth => "oauth",
        }
    }
}

/// 容器有載入 API key 的檢查 (在容器內以 root 執行；值不離開容器)：daemon 的 MCP 與 WebUI 的開始共用
pub const KEY_PROBE: [&str; 3] = ["/bin/sh", "-c", "test -n \"$ANTHROPIC_API_KEY\" && echo y"];

/// [`KEY_PROBE`] 的輸出：只有 `y` 算載入 (沒有輸出、執行失敗都算沒有，fail closed)
pub fn key_probe_ok(out: Option<&[u8]>) -> bool {
    out.is_some_and(|o| o.trim_ascii() == b"y")
}

/// 目前的認證方式：讀不到 Secret 時視為 OAuth (fail closed)
pub fn auth(home: &Home) -> Auth {
    match crate::secrets::get(home, API_KEY_SECRET) {
        Ok(Some(v)) if !v.trim().is_empty() => Auth::ApiKey,
        _ => Auth::Oauth,
    }
}

/// 可觸發 GitLab 任務的人：處理中的類型 (`allow.review_mr`、`process_issue`) 實際使用的觸發者
/// ([`GitlabConfig::trigger_list`]：類型自己的名單有設定時取代全域的) 合併，去掉 bot。
/// 信任的使用者 (`trusted_users`) 不能觸發，不算在內。
/// 只有 ASCII 大小寫不同的視為同一人 (保留第一次出現的寫法)；其他字元 (含外觀相近的) 視為不同的人。
pub fn triggerers(g: &GitlabConfig) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let lists = ["mr", "issue"]
        .into_iter()
        .filter(|k| g.handles(k))
        .map(|k| g.trigger_list(k));
    for name in lists.flatten() {
        let bot = !g.bot_username.is_empty() && name.eq_ignore_ascii_case(&g.bot_username);
        if !bot && !out.iter().any(|x| x.eq_ignore_ascii_case(name)) {
            out.push(name.clone());
        }
    }
    out
}

/// 判斷的結果 (每次重讀設定與 Secret)
#[derive(Clone, Debug)]
pub struct Terms {
    pub auth: Auth,
    /// 可觸發的人 (不含 bot)
    pub people: Vec<String>,
    /// 讀不到設定：一律阻擋 (fail closed)
    pub unreadable: bool,
    gitlab: GitlabConfig,
}

impl Terms {
    pub fn new(auth: Auth, gitlab: &GitlabConfig) -> Self {
        Self {
            auth,
            people: triggerers(gitlab),
            unreadable: false,
            gitlab: gitlab.clone(),
        }
    }

    /// 現在的 `settings.toml` 與 Secret (daemon 啟動後改的也算)
    pub fn load(home: &Home) -> Self {
        let auth = auth(home);
        match crate::config::Config::load_readonly(home) {
            Ok(cfg) => Self::new(auth, &cfg.gitlab),
            Err(_) => Self {
                auth,
                people: Vec::new(),
                unreadable: true,
                gitlab: GitlabConfig::default(),
            },
        }
    }

    /// 有兩人以上可觸發
    pub fn many(&self) -> bool {
        self.unreadable || self.people.len() > 1
    }

    /// 停止處理 GitLab 任務 (警告 A)：OAuth 且兩人以上
    pub fn blocked(&self) -> bool {
        self.unreadable || (self.auth == Auth::Oauth && self.people.len() > 1)
    }

    /// 警告 A 的文字 (帳號只含 `[A-Za-z0-9._-]`，以純文字顯示)
    pub fn blocked_message(&self) -> String {
        if self.unreadable {
            return "已停止處理 GitLab 任務：讀不到 settings.toml，無法確認可觸發的人。".into();
        }
        format!(
            "已停止處理 GitLab 任務：目前使用 Claude 訂閱 (OAuth)，但有 {} 人可觸發：{}。以個人訂閱執行他人的請求，可能違反 Anthropic 條款。請只保留你自己，或設定 anthropic-api-key。",
            self.people.len(),
            self.people.join("、")
        )
    }

    /// 新的 GitLab 任務與併入 (oberon 的觸發、相關 MR、WebUI 與 CLI 指定的 MR 或 Issue)
    pub fn check_new(&self) -> Result<()> {
        if self.blocked() {
            return Err(Error::new(self.blocked_message()));
        }
        Ok(())
    }

    /// oberon 送來的觸發 (新的任務或併入)：OAuth 時觸發者也要在現在的名單 (daemon 啟動後縮減的名單立即生效)
    pub fn check_trigger(&self, kind: &str, author: &str) -> Result<()> {
        self.check_new()?;
        if self.auth == Auth::Oauth && !self.gitlab.can_trigger(kind, author) {
            return Err(Error::new(format!("觸發者 {author} 不在現在的觸發者名單")));
        }
        Ok(())
    }

    /// API key 且多人可觸發：GitLab 任務要在載入 API key 的容器執行 (呼叫端以 `key_loaded` 告知，只在這時才查容器)
    pub fn needs_key(&self, task: &Task) -> bool {
        let gitlab = task.ext.as_ref().is_some_and(|e| e.kind == "mr" || e.kind == "issue");
        gitlab && self.auth == Auth::ApiKey && self.many()
    }

    /// claim 或開始一筆任務之前。`key_loaded`：執行的 Environment 容器載入了 API key ([`Terms::needs_key`] 時才有意義)。
    /// GitLab 以外的任務 (含 agent `clone` 的 repo) 不受限制。
    pub fn check_run(&self, task: &Task, key_loaded: bool) -> Result<()> {
        let Some(ext) = task.ext.as_ref().filter(|e| e.kind == "mr" || e.kind == "issue") else {
            return Ok(());
        };
        self.check_new()?;
        if self.needs_key(task) && !key_loaded {
            return Err(Error::new(KEY_MESSAGE));
        }
        // OAuth：觸發者仍在觸發者名單 (主機上 `uran task add` 與 WebUI 建立的沒有觸發者，視為本人)
        if self.auth == Auth::Oauth
            && task.source == "gitlab"
            && !ext.author.is_empty()
            && !self.gitlab.can_trigger(&ext.kind, &ext.author)
        {
            return Err(Error::new(format!(
                "觸發者 {} 已不在觸發者名單：使用 Claude 訂閱 (OAuth) 時只執行名單內的人觸發的任務",
                ext.author
            )));
        }
        Ok(())
    }

    /// claim 之後的每個操作 (留言、push 等)：API key 且多人可觸發時，GitLab 任務只在載入 API key 的容器操作。
    /// OAuth 多人時執行中的任務不中斷。
    pub fn check_session(&self, task: &Task, key_loaded: bool) -> Result<()> {
        if self.needs_key(task) && !key_loaded {
            return Err(Error::new(KEY_MESSAGE));
        }
        Ok(())
    }

    /// 觸發者不在名單：任務不會再執行 (取消並記下原因)；其他的阻擋只是暫停
    pub fn author_refused(&self, task: &Task) -> bool {
        !self.blocked() && self.auth == Auth::Oauth && self.check_run(task, true).is_err()
    }
}

/// 介面的警告 (CLI、WebUI 共用)
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Level {
    None,
    /// C：OAuth 一人 (說明)
    Single,
    /// A：OAuth 多人 (停止)
    Blocked,
    /// D：API key 多人，這些 Environment 的容器沒有載入 key (停止)
    KeyMissing(Vec<String>),
}

#[derive(Clone, Debug)]
pub struct Status {
    pub terms: Terms,
    pub level: Level,
}

impl Status {
    /// `missing`：執行中、沒有載入 API key 的 Environment (只在 API key 多人時查)
    pub fn of(terms: Terms, missing: impl FnOnce() -> Vec<String>) -> Self {
        let level = if terms.blocked() {
            Level::Blocked
        } else if terms.auth == Auth::ApiKey && terms.many() {
            let m = missing();
            if m.is_empty() {
                Level::None
            } else {
                Level::KeyMissing(m)
            }
        } else if terms.auth == Auth::Oauth && terms.people.len() == 1 {
            Level::Single
        } else {
            Level::None
        };
        Self { terms, level }
    }

    pub fn level_str(&self) -> &'static str {
        match self.level {
            Level::None => "none",
            Level::Single => "single",
            Level::Blocked => "blocked",
            Level::KeyMissing(_) => "key_missing",
        }
    }

    pub fn message(&self) -> Option<String> {
        match &self.level {
            Level::None => None,
            Level::Single => Some(SINGLE_MESSAGE.into()),
            Level::Blocked => Some(self.terms.blocked_message()),
            Level::KeyMissing(envs) => Some(missing_key_message(&envs.join("、"))),
        }
    }

    /// 停止處理 GitLab 任務 (A、D：不可略過)
    pub fn stopped(&self) -> bool {
        matches!(self.level, Level::Blocked | Level::KeyMissing(_))
    }
}

/// 警告 D 的文字
pub fn missing_key_message(env: &str) -> String {
    format!("已停止處理 GitLab 任務：環境 {env} 尚未載入 API key，請重建容器。")
}

/// 警告 B：變更後會停止處理 GitLab 任務 (變更前沒有)
pub fn would_block(before: &Terms, after: &Terms) -> bool {
    after.blocked() && !before.blocked()
}

/// API key 多人時，容器沒有載入 API key 的拒絕訊息
const KEY_MESSAGE: &str = "有多人可觸發時，GitLab 任務只以 API key 執行：這個 Environment 的容器沒有載入 ANTHROPIC_API_KEY (設定 anthropic-api-key 後重新啟動容器)，或這是以訂閱執行的 `uran agent --remote`";

/// 警告 B 的文字
pub const WOULD_BLOCK_MESSAGE: &str = "變更後將停止處理 GitLab 任務：使用 Claude 訂閱 (OAuth) 時，只能有一人可觸發。";
/// 警告 C 的文字
pub const SINGLE_MESSAGE: &str = "使用 Claude 訂閱 (OAuth)：只能由你本人觸發，請勿用自動化代替他人觸發。";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::{External, Status as TaskStatus};

    fn gl(global: &[&str], mr: Option<&[&str]>, issue: Option<&[&str]>) -> GitlabConfig {
        let mut g = GitlabConfig {
            trigger_users: global.iter().map(|s| s.to_string()).collect(),
            bot_username: "uran-bot".into(),
            ..Default::default()
        };
        g.mr.trigger_users = mr.map(|l| l.iter().map(|s| s.to_string()).collect());
        g.issue.trigger_users = issue.map(|l| l.iter().map(|s| s.to_string()).collect());
        g
    }

    /// 信任的使用者 (內容只當參考) 不能觸發，不算人數；OAuth 時只有觸發者觸發的任務能執行
    #[test]
    fn trusted_users_do_not_count_as_triggers() {
        let mut g = gl(&["alice"], None, None);
        g.trusted_users = vec!["bob".into(), "carol".into()];
        g.mr.trusted_users = Some(vec!["dave".into()]);
        g.issue.trusted_users = Some(vec!["erin".into()]);
        assert_eq!(triggerers(&g), vec!["alice"]);
        let t = Terms::new(Auth::Oauth, &g);
        assert!(!t.blocked() && !t.many());
        assert!(t.check_trigger("mr", "ALICE").is_ok());
        for who in ["bob", "dave", "erin", "\u{0430}lice"] {
            assert!(t.check_trigger("mr", who).is_err(), "{who}");
            assert!(t.check_run(&task("gitlab", "mr", who), true).is_err(), "{who}");
        }
        // 觸發者為空：沒有人能觸發，也不阻擋
        let mut none = gl(&[], None, None);
        none.trusted_users = vec!["bob".into(), "carol".into()];
        assert!(triggerers(&none).is_empty() && !Terms::new(Auth::Oauth, &none).blocked());
        assert!(Terms::new(Auth::Oauth, &none).check_trigger("mr", "bob").is_err());
    }

    fn task(source: &str, kind: &str, author: &str) -> Task {
        Task {
            id: 1,
            title: "t".into(),
            body: String::new(),
            source: source.into(),
            status: TaskStatus::Queued,
            claimed_by: None,
            created: String::new(),
            updated: String::new(),
            result: None,
            untrusted: false,
            ext: (!kind.is_empty()).then(|| External {
                kind: kind.into(),
                project_id: 7,
                iid: 1,
                note_id: None,
                author: author.into(),
                web_url: String::new(),
                path: "g/p".into(),
                creator: author.into(),
            }),
            held: false,
            assignee: None,
            chat_id: None,
            parent_task: None,
        }
    }

    #[test]
    fn oauth_allows_one_person_and_the_bot() {
        for g in [
            gl(&["alice"], None, None),
            gl(&["alice", "uran-bot"], None, None),
            gl(&["alice", "URAN-BOT"], Some(&["Alice", "uran-bot"]), Some(&[])),
            gl(&["alice", "ALICE", "aLiCe"], Some(&["alice"]), Some(&["ALICE"])),
        ] {
            let t = Terms::new(Auth::Oauth, &g);
            assert!(!t.blocked(), "{:?}", t.people);
            assert!(t.check_new().is_ok());
            assert!(t.check_run(&task("gitlab", "mr", "alice"), true).is_ok());
            assert!(t.check_run(&task("gitlab", "mr", "alice"), false).is_ok());
        }
        assert_eq!(
            triggerers(&gl(&["alice", "ALICE", "uran-bot"], None, None)),
            vec!["alice"]
        );
        // 沒有人可觸發：不阻擋
        assert!(!Terms::new(Auth::Oauth, &gl(&[], None, None)).blocked());
    }

    /// 只算實際使用的名單：MR、Issue 都有自己的名單時全域的不算；關閉的類型不算
    #[test]
    fn only_lists_in_effect_count() {
        let both = gl(&["alice", "bob"], Some(&["alice"]), Some(&["ALICE"]));
        assert_eq!(triggerers(&both), vec!["alice"]);
        assert!(!Terms::new(Auth::Oauth, &both).blocked());
        // Issue 關閉：只算 MR 的名單 (這裡是全域的)
        let mut g = gl(&["alice"], None, Some(&["bob"]));
        assert!(Terms::new(Auth::Oauth, &g).blocked());
        g.allow.process_issue = false;
        assert_eq!(triggerers(&g), vec!["alice"]);
        // 兩種都關閉：沒有人可觸發
        g.allow.review_mr = false;
        assert!(triggerers(&g).is_empty());
        // MR 關閉、Issue 用全域的兩人：仍阻擋
        let mut g = gl(&["alice", "bob"], Some(&["alice"]), None);
        g.allow.review_mr = false;
        assert!(Terms::new(Auth::Oauth, &g).blocked());
    }

    #[test]
    fn oauth_refuses_two_people_in_any_list() {
        for g in [
            gl(&["alice", "bob"], None, None),
            // 全域一人，MR 與 Issue 各自是不同的人
            gl(&["alice"], Some(&["bob"]), Some(&["carol"])),
            gl(&["alice"], Some(&["alice"]), Some(&["bob"])),
            // 全域一人，MR 的名單取代全域 (Issue 仍用全域的)
            gl(&["alice"], Some(&["bob"]), None),
            // 外觀相近的字元是不同的人 (Cyrillic а)
            gl(&["alice", "\u{0430}lice"], None, None),
        ] {
            let t = Terms::new(Auth::Oauth, &g);
            assert!(t.blocked(), "{:?}", t.people);
            let e = t.check_new().unwrap_err().0;
            assert!(e.contains(&format!("有 {} 人可觸發", t.people.len())), "{e}");
            assert!(!e.contains("uran-bot"));
            // claim、Auto 都不可 (含主機上建立的 MR 任務)；不是 GitLab 的任務不受影響
            assert!(t.check_run(&task("gitlab", "mr", "alice"), true).is_err());
            assert!(t.check_run(&task("user", "issue", ""), true).is_err());
            assert!(t.check_run(&task("user", "", ""), false).is_ok());
            assert!(t.check_run(&task("agent", "repo", "alice"), false).is_ok());
        }
        let t = Terms::new(Auth::Oauth, &gl(&["alice", "bob", "uran-bot"], None, None));
        assert!(t.blocked_message().contains("有 2 人可觸發：alice、bob。"));
    }

    #[test]
    fn api_key_with_many_people_runs_only_from_auto() {
        let g = gl(&["alice", "bob"], None, None);
        let t = Terms::new(Auth::ApiKey, &g);
        assert!(!t.blocked() && t.many());
        assert!(t.check_new().is_ok());
        assert!(t.check_run(&task("gitlab", "mr", "bob"), true).is_ok());
        // 互動 session 的 claim 不可
        assert!(t.check_run(&task("gitlab", "mr", "bob"), false).is_err());
        assert!(t.check_run(&task("user", "", ""), false).is_ok());
        // 移除 API key：立即套用 OAuth 的限制
        assert!(
            Terms::new(Auth::Oauth, &g)
                .check_run(&task("gitlab", "mr", "bob"), true)
                .is_err()
        );
    }

    #[test]
    fn oauth_rechecks_the_trigger_author() {
        // 名單縮減前同事觸發、還在排隊的任務：不執行
        let t = Terms::new(Auth::Oauth, &gl(&["alice"], None, None));
        let colleague = task("gitlab", "issue", "bob");
        assert!(t.check_run(&colleague, true).is_err());
        assert!(t.author_refused(&colleague));
        // 大小寫不同視為同一人
        assert!(t.check_run(&task("gitlab", "issue", "ALICE"), true).is_ok());
        // 外觀相近的字元不是同一人
        assert!(t.check_run(&task("gitlab", "issue", "\u{0430}lice"), true).is_err());
        // 主機上或 WebUI 建立的：沒有觸發者，視為本人
        assert!(t.check_run(&task("user", "mr", ""), true).is_ok());
        // 類型自己的名單
        let t = Terms::new(Auth::Oauth, &gl(&["alice"], Some(&["alice"]), Some(&[])));
        assert!(t.check_run(&task("gitlab", "issue", "alice"), true).is_err());
        assert!(t.check_run(&task("gitlab", "mr", "alice"), true).is_ok());
        // API key：不重查觸發者
        let t = Terms::new(Auth::ApiKey, &gl(&["alice"], None, None));
        assert!(t.check_run(&colleague, true).is_ok());
        // 多人的阻擋只是暫停，不算觸發者被拒
        let t = Terms::new(Auth::Oauth, &gl(&["alice", "carol"], None, None));
        assert!(!t.author_refused(&colleague));
    }

    #[test]
    fn auth_mode_follows_the_api_key_secret() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::open_at(&dir.path().join("u")).unwrap();
        assert_eq!(auth(&home), Auth::Oauth);
        crate::secrets::set(&home, "claude-oauth-token", "sk-ant-oat01-x").unwrap();
        assert_eq!(auth(&home), Auth::Oauth);
        // 兩者都設定：API key
        crate::secrets::set(&home, API_KEY_SECRET, "sk-ant-api03-x").unwrap();
        assert_eq!(auth(&home), Auth::ApiKey);
        crate::secrets::unset(&home, API_KEY_SECRET).unwrap();
        assert_eq!(auth(&home), Auth::Oauth);
        // 讀不到設定：一律阻擋
        std::fs::write(home.path(crate::home::SETTINGS), "not = [valid").unwrap();
        let t = Terms::load(&home);
        assert!(t.blocked() && t.check_new().is_err());
    }

    #[test]
    fn status_levels() {
        let st = |auth, users: &[&str], missing: &[&str]| {
            let m: Vec<String> = missing.iter().map(|s| s.to_string()).collect();
            Status::of(Terms::new(auth, &gl(users, None, None)), move || m)
        };
        let a = st(Auth::Oauth, &["alice", "<b>bob</b>"], &[]);
        assert_eq!((a.level_str(), a.stopped()), ("blocked", true));
        // 帳號原樣放進文字 (介面以純文字顯示)
        assert!(a.message().unwrap().contains("alice、<b>bob</b>"));
        let c = st(Auth::Oauth, &["alice", "uran-bot"], &[]);
        assert_eq!((c.level_str(), c.stopped()), ("single", false));
        assert_eq!(c.message().unwrap(), SINGLE_MESSAGE);
        assert_eq!(st(Auth::Oauth, &[], &[]).level_str(), "none");
        // API key：一人不查容器
        let one = Status::of(Terms::new(Auth::ApiKey, &gl(&["alice"], None, None)), || {
            panic!("not checked")
        });
        assert_eq!(one.level_str(), "none");
        assert_eq!(st(Auth::ApiKey, &["alice", "bob"], &[]).level_str(), "none");
        let d = st(Auth::ApiKey, &["alice", "bob"], &["default", "web"]);
        assert_eq!((d.level_str(), d.stopped()), ("key_missing", true));
        assert_eq!(
            d.message().unwrap(),
            "已停止處理 GitLab 任務：環境 default、web 尚未載入 API key，請重建容器。"
        );
        // 沒有 token 或 key 的內容
        for s in [a, c, d] {
            assert!(!s.message().unwrap().contains("sk-ant"));
        }
    }

    #[test]
    fn would_block_compares_before_and_after() {
        let one = Terms::new(Auth::Oauth, &gl(&["alice"], None, None));
        let two = Terms::new(Auth::Oauth, &gl(&["alice", "bob"], None, None));
        let key = Terms::new(Auth::ApiKey, &gl(&["alice", "bob"], None, None));
        assert!(would_block(&one, &two));
        assert!(would_block(&key, &two));
        assert!(!would_block(&two, &two));
        assert!(!would_block(&one, &key));
    }
}
